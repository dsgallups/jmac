//! Binary KeyValues and the `appinfo.vdf` container (spike 03 Q4).
//!
//! A binary object is a run of `type byte, key, value` records closed by `0x08`. Keys are
//! NUL-terminated strings, or (appinfo v41) `u32` indices into a string table stored at the end
//! of the file. Numbers keep their binary type (`I32` for `buildid`, `osarch`, `appid`), which
//! is why [`super::Obj`]'s accessors accept both `Str` and `I32`.
//!
//! `appinfo.vdf` (little-endian): `magic u32` (`0x07564427` v39, `…28` v40 adds the binary-data
//! SHA-1, `…29` v41 adds the string table), `universe u32`, v41 only `string_table_offset i64`;
//! then entries `appid u32` (0 ends the list), `size u32` (bytes that follow), `info_state u32`,
//! `last_updated u32`, `pics_token u64`, `sha1 [20]`, `change_number u32`, v40+ `binary_sha1 [20]`,
//! and the app's binary KeyValues.

use super::{Obj, Value, VdfError};

const T_OBJ: u8 = 0x00;
const T_STR: u8 = 0x01;
const T_I32: u8 = 0x02;
const T_FLOAT: u8 = 0x03;
const T_PTR: u8 = 0x04;
const T_COLOR: u8 = 0x06;
const T_U64: u8 = 0x07;
const T_END: u8 = 0x08;
const T_I64: u8 = 0x0A;
/// Some writers close an object with this instead of `T_END`.
const T_END_ALT: u8 = 0x0B;

/// `appinfo.vdf` magics.
pub const APPINFO_V39: u32 = 0x0756_4427;
pub const APPINFO_V40: u32 = 0x0756_4428;
pub const APPINFO_V41: u32 = 0x0756_4429;

const MAX_DEPTH: usize = 64;

/// Parses one binary KeyValues object (the records up to its `0x08`, or the end of `data`).
/// `strings` is the v41 key table; `None` means NUL-terminated keys.
pub fn parse_binary(data: &[u8], strings: Option<&[String]>) -> Result<Obj, VdfError> {
    let mut r = Reader { d: data, i: 0 };
    read_obj(&mut r, strings, 0)
}

/// Writes `o` as binary KeyValues with NUL-terminated keys (tests and fixtures; Steam never needs
/// a file from us in this form).
pub fn write_binary(o: &Obj) -> Vec<u8> {
    let mut out = Vec::new();
    write_obj(&mut out, o);
    out
}

fn write_obj(out: &mut Vec<u8>, o: &Obj) {
    for (k, v) in &o.0 {
        let t = match v {
            Value::Obj(_) => T_OBJ,
            Value::Str(_) => T_STR,
            Value::I32(_) => T_I32,
            Value::Float(_) => T_FLOAT,
            Value::U64(_) => T_U64,
            Value::I64(_) => T_I64,
        };
        out.push(t);
        out.extend_from_slice(k.as_bytes());
        out.push(0);
        match v {
            Value::Obj(child) => write_obj(out, child),
            Value::Str(s) => {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            Value::I32(n) => out.extend_from_slice(&n.to_le_bytes()),
            Value::Float(f) => out.extend_from_slice(&f.to_le_bytes()),
            Value::U64(n) => out.extend_from_slice(&n.to_le_bytes()),
            Value::I64(n) => out.extend_from_slice(&n.to_le_bytes()),
        }
    }
    out.push(T_END);
}

struct Reader<'a> {
    d: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], VdfError> {
        let end = self
            .i
            .checked_add(n)
            .filter(|&e| e <= self.d.len())
            .ok_or_else(|| VdfError::at(self.i, format!("truncated (wanted {n} bytes)")))?;
        let s = &self.d[self.i..end];
        self.i = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, VdfError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, VdfError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, VdfError> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, VdfError> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }

    fn cstr(&mut self) -> Result<String, VdfError> {
        let start = self.i;
        let len = self.d[self.i..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| VdfError::at(start, "unterminated string"))?;
        let s = String::from_utf8_lossy(&self.d[start..start + len]).into_owned();
        self.i = start + len + 1;
        Ok(s)
    }
}

fn read_obj(r: &mut Reader<'_>, strings: Option<&[String]>, depth: usize) -> Result<Obj, VdfError> {
    if depth > MAX_DEPTH {
        return Err(VdfError::at(r.i, "nesting too deep"));
    }
    let mut o = Obj::new();
    loop {
        if r.i >= r.d.len() {
            return Ok(o);
        }
        let at = r.i;
        let t = r.u8()?;
        if t == T_END || t == T_END_ALT {
            return Ok(o);
        }
        let key = match strings {
            None => r.cstr()?,
            Some(table) => {
                let idx = r.u32()? as usize;
                table.get(idx).cloned().ok_or_else(|| {
                    VdfError::at(at, format!("key index {idx} outside the string table"))
                })?
            }
        };
        let v = match t {
            T_OBJ => Value::Obj(read_obj(r, strings, depth + 1)?),
            T_STR => Value::Str(r.cstr()?),
            T_I32 | T_PTR | T_COLOR => Value::I32(r.i32()?),
            T_FLOAT => Value::Float(f32::from_bits(r.u32()?)),
            T_U64 => Value::U64(r.u64()?),
            T_I64 => Value::I64(i64::from_le_bytes(r.u64()?.to_le_bytes())),
            other => {
                return Err(VdfError::at(
                    at,
                    format!("unknown binary type 0x{other:02x}"),
                ));
            }
        };
        o.push(key, v);
    }
}

/// One `appinfo.vdf` entry. The KeyValues root holds `appinfo` (`appid`, `common`, `config`,
/// `depots`, `extended`, …).
#[derive(Debug, Clone, PartialEq)]
pub struct AppInfoEntry {
    pub appid: u32,
    pub info_state: u32,
    pub last_updated: u32,
    pub change_number: u32,
    pub kv: Obj,
}

impl AppInfoEntry {
    /// The `appinfo` object (where `common/oslist`, `config/installdir`, `depots` live).
    pub fn appinfo(&self) -> Option<&Obj> {
        self.kv.obj("appinfo")
    }
}

/// A parsed `appinfo.vdf`.
#[derive(Debug, Clone, PartialEq)]
pub struct AppInfoFile {
    pub magic: u32,
    pub universe: u32,
    pub apps: Vec<AppInfoEntry>,
}

/// Parses an `appinfo.vdf` (v39, v40 or v41) from bytes. Callers read the file; this only ever
/// sees what they hand it (offline hints, §12.2 step 1).
pub fn parse_appinfo(data: &[u8]) -> Result<AppInfoFile, VdfError> {
    let mut r = Reader { d: data, i: 0 };
    let magic = r.u32()?;
    if !matches!(magic, APPINFO_V39 | APPINFO_V40 | APPINFO_V41) {
        return Err(VdfError::at(
            0,
            format!("not an appinfo.vdf (magic 0x{magic:08x})"),
        ));
    }
    let universe = r.u32()?;
    let strings = if magic == APPINFO_V41 {
        let off = r.u64()?;
        let off = usize::try_from(off)
            .ok()
            .filter(|&o| o <= data.len())
            .ok_or_else(|| VdfError::at(8, "string table offset outside the file"))?;
        Some(string_table(data, off)?)
    } else {
        None
    };
    let mut apps = Vec::new();
    loop {
        let appid = r.u32()?;
        if appid == 0 {
            break;
        }
        let size = r.u32()? as usize;
        let body = r.take(size)?;
        let mut e = Reader { d: body, i: 0 };
        let info_state = e.u32()?;
        let last_updated = e.u32()?;
        let _pics_token = e.u64()?;
        let _sha1 = e.take(20)?;
        let change_number = e.u32()?;
        if magic != APPINFO_V39 {
            let _binary_sha1 = e.take(20)?;
        }
        let kv = read_obj(&mut e, strings.as_deref(), 0).map_err(|err| {
            VdfError::at(
                r.i - size + err.offset,
                format!("app {appid}: {}", err.what),
            )
        })?;
        apps.push(AppInfoEntry {
            appid,
            info_state,
            last_updated,
            change_number,
            kv,
        });
    }
    Ok(AppInfoFile {
        magic,
        universe,
        apps,
    })
}

fn string_table(data: &[u8], off: usize) -> Result<Vec<String>, VdfError> {
    let mut r = Reader { d: data, i: off };
    let n = r.u32()? as usize;
    // Each string takes at least its NUL byte, so a count beyond the remaining bytes is corrupt.
    if n > data.len().saturating_sub(r.i) {
        return Err(VdfError::at(
            off,
            format!("string table claims {n} strings"),
        ));
    }
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(r.cstr()?);
    }
    Ok(v)
}

/// Builds an `appinfo.vdf` image (tests and fixtures only: never written to disk by the product).
#[cfg(test)]
pub(crate) fn build_appinfo(magic: u32, apps: &[(u32, u32, Obj)]) -> Vec<u8> {
    use std::collections::BTreeMap;
    // v41 interns every key into one table.
    fn collect(o: &Obj, table: &mut BTreeMap<String, u32>, order: &mut Vec<String>) {
        for (k, v) in &o.0 {
            if !table.contains_key(k) {
                table.insert(k.clone(), u32::try_from(order.len()).unwrap_or(u32::MAX));
                order.push(k.clone());
            }
            if let Value::Obj(c) = v {
                collect(c, table, order);
            }
        }
    }
    fn write_indexed(out: &mut Vec<u8>, o: &Obj, table: &BTreeMap<String, u32>) {
        for (k, v) in &o.0 {
            let t = match v {
                Value::Obj(_) => T_OBJ,
                Value::Str(_) => T_STR,
                Value::I32(_) => T_I32,
                Value::Float(_) => T_FLOAT,
                Value::U64(_) => T_U64,
                Value::I64(_) => T_I64,
            };
            out.push(t);
            out.extend_from_slice(&table[k].to_le_bytes());
            match v {
                Value::Obj(c) => write_indexed(out, c, table),
                Value::Str(s) => {
                    out.extend_from_slice(s.as_bytes());
                    out.push(0);
                }
                Value::I32(n) => out.extend_from_slice(&n.to_le_bytes()),
                Value::Float(f) => out.extend_from_slice(&f.to_le_bytes()),
                Value::U64(n) => out.extend_from_slice(&n.to_le_bytes()),
                Value::I64(n) => out.extend_from_slice(&n.to_le_bytes()),
            }
        }
        out.push(T_END);
    }
    let mut table = BTreeMap::new();
    let mut order = Vec::new();
    for (_, _, kv) in apps {
        collect(kv, &mut table, &mut order);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&magic.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    let table_off_at = out.len();
    if magic == APPINFO_V41 {
        out.extend_from_slice(&0u64.to_le_bytes());
    }
    for (appid, change, kv) in apps {
        let mut body = Vec::new();
        body.extend_from_slice(&2u32.to_le_bytes()); // info_state
        body.extend_from_slice(&1_790_000_000u32.to_le_bytes());
        body.extend_from_slice(&0u64.to_le_bytes());
        body.extend_from_slice(&[0xAB; 20]);
        body.extend_from_slice(&change.to_le_bytes());
        if magic != APPINFO_V39 {
            body.extend_from_slice(&[0xCD; 20]);
        }
        if magic == APPINFO_V41 {
            write_indexed(&mut body, kv, &table);
        } else {
            write_obj(&mut body, kv);
        }
        out.extend_from_slice(&appid.to_le_bytes());
        out.extend_from_slice(&u32::try_from(body.len()).unwrap_or(u32::MAX).to_le_bytes());
        out.extend_from_slice(&body);
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    if magic == APPINFO_V41 {
        let off = out.len() as u64;
        out[table_off_at..table_off_at + 8].copy_from_slice(&off.to_le_bytes());
        out.extend_from_slice(&u32::try_from(order.len()).unwrap_or(u32::MAX).to_le_bytes());
        for k in &order {
            out.extend_from_slice(k.as_bytes());
            out.push(0);
        }
    }
    out
}
