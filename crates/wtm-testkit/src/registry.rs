//! Registry text formats shared by the fakes and `DirectWineExec`:
//!
//! - [`render_reg_file`] writes the `.reg` file `DirectWineExec::reg_import` hands to
//!   `reg import` (UTF-16LE with a BOM and the `Windows Registry Editor Version 5.00` header, the
//!   form Windows' regedit exports and Wine's `reg.exe` accepts);
//! - [`RegStore`] is the registry the fakes keep (in memory for `FakePrefixProcesses`, as JSON
//!   under the prefix for `fake-wine`), with `reg add/delete/query/import` semantics;
//! - [`parse_query_value`] reads a value back from `reg query` output, for the `Registry` ready
//!   probe (`HKCU\Software\Valve\Steam\ActiveProcess` `ActiveUser != 0`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use wtm_model::{Hive, PrefixOp, RegCheck, RegCmd, RegData, RegExpect, RegOp};

/// A `.reg` problem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegError {
    #[error("line {line}: {why}")]
    Parse { line: usize, why: String },
    #[error("not a .reg file: {0}")]
    Header(String),
    #[error("unknown registry root in {0:?}")]
    Root(String),
}

/// Canonical root names, as `reg.exe` prints them.
fn canonical_root(root: &str) -> Option<&'static str> {
    Some(match root.to_ascii_uppercase().as_str() {
        "HKEY_CURRENT_USER" | "HKCU" => "HKEY_CURRENT_USER",
        "HKEY_LOCAL_MACHINE" | "HKLM" => "HKEY_LOCAL_MACHINE",
        "HKEY_USERS" | "HKU" => "HKEY_USERS",
        "HKEY_CLASSES_ROOT" | "HKCR" => "HKEY_CLASSES_ROOT",
        "HKEY_CURRENT_CONFIG" | "HKCC" => "HKEY_CURRENT_CONFIG",
        _ => return None,
    })
}

/// `HKCU\Software\X` → `HKEY_CURRENT_USER\Software\X` (trailing backslashes dropped).
pub fn canonical_key(full: &str) -> Result<String, RegError> {
    let full = full.trim().trim_end_matches('\\');
    let (root, rest) = match full.split_once('\\') {
        Some((r, rest)) => (r, Some(rest)),
        None => (full, None),
    };
    let root = canonical_root(root).ok_or_else(|| RegError::Root(full.to_owned()))?;
    Ok(match rest {
        Some(r) if !r.is_empty() => format!("{root}\\{r}"),
        _ => root.to_owned(),
    })
}

/// The full key of a hive-relative key (`Hive::User` + `Software\X`).
pub fn hive_key(hive: Hive, key: &str) -> String {
    let key = key.trim_matches('\\');
    if key.is_empty() {
        hive.root().to_owned()
    } else {
        format!("{}\\{key}", hive.root())
    }
}

fn utf16le(s: &str, nul: bool) -> Vec<u8> {
    let mut v: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    if nul {
        v.extend([0, 0]);
    }
    v
}

fn hex_list(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn reg_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The `.reg` line for one value (`"name"=…`), `data: None` deleting it.
fn value_line(name: &str, data: Option<&RegData>) -> String {
    let lhs = if name.is_empty() {
        "@".to_owned()
    } else {
        reg_string(name)
    };
    let rhs = match data {
        None => "-".to_owned(),
        Some(RegData::Sz(s)) => reg_string(s),
        Some(RegData::Dword(n)) => format!("dword:{n:08x}"),
        Some(RegData::Qword(n)) => format!("hex(b):{}", hex_list(&n.to_le_bytes())),
        Some(RegData::Binary(b)) => format!("hex:{}", hex_list(b)),
        Some(RegData::ExpandSz(s)) => format!("hex(2):{}", hex_list(&utf16le(s, true))),
        Some(RegData::MultiSz(v)) => {
            let mut bytes = Vec::new();
            for s in v {
                bytes.extend(utf16le(s, true));
            }
            bytes.extend([0, 0]);
            format!("hex(7):{}", hex_list(&bytes))
        }
    };
    format!("{lhs}={rhs}")
}

/// The text of a `.reg` file applying `ops` (registry ops only; others are skipped and counted
/// by the caller). Keys keep the order of first appearance.
pub fn render_reg_text(ops: &[RegOp]) -> String {
    let mut keys: Vec<(String, Vec<String>)> = Vec::new();
    for op in ops {
        let key = hive_key(op.hive, &op.key);
        let line = value_line(&op.value, op.data.as_ref());
        match keys.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&key)) {
            Some((_, lines)) => lines.push(line),
            None => keys.push((key, vec![line])),
        }
    }
    let mut out = String::from("Windows Registry Editor Version 5.00\r\n");
    for (key, lines) in keys {
        let _ = write!(out, "\r\n[{key}]\r\n");
        for l in lines {
            out.push_str(&l);
            out.push_str("\r\n");
        }
    }
    out
}

/// The bytes of a `.reg` file for `ops`: UTF-16LE with a BOM.
pub fn render_reg_file(ops: &[RegOp]) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(utf16le(&render_reg_text(ops), false));
    bytes
}

/// The registry ops among `ops`, or the first op that is not one.
pub fn registry_ops(ops: &[PrefixOp]) -> Result<Vec<RegOp>, &PrefixOp> {
    ops.iter()
        .map(|o| match o {
            PrefixOp::Registry(r) => Ok(r.clone()),
            other => Err(other),
        })
        .collect()
}

/// Decodes a `.reg` file: UTF-16LE with a BOM, or UTF-8 (with or without a BOM).
pub fn decode_reg_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        let b = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        String::from_utf8_lossy(b).into_owned()
    }
}

/// One stored value: its data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegValue {
    pub name: String,
    pub data: RegData,
}

/// One stored key.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RegKey {
    /// The key as first written (`HKEY_CURRENT_USER\Software\Wine`).
    pub path: String,
    /// By lowercase value name.
    pub values: BTreeMap<String, RegValue>,
}

/// A registry with Windows' case-insensitive keys and value names.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RegStore {
    /// By lowercase canonical key path.
    pub keys: BTreeMap<String, RegKey>,
}

impl RegStore {
    pub fn new() -> RegStore {
        RegStore::default()
    }

    fn key_mut(&mut self, key: &str) -> &mut RegKey {
        self.keys
            .entry(key.to_ascii_lowercase())
            .or_insert_with(|| RegKey {
                path: key.to_owned(),
                values: BTreeMap::new(),
            })
    }

    /// Creates the key (and sets the value when `value` is `Some`; `data: None` writes an empty
    /// string, as `reg add /v x` does).
    pub fn add(&mut self, key: &str, value: Option<&str>, data: Option<RegData>) {
        let k = self.key_mut(key);
        if let Some(name) = value {
            k.values.insert(
                name.to_ascii_lowercase(),
                RegValue {
                    name: name.to_owned(),
                    data: data.unwrap_or(RegData::Sz(String::new())),
                },
            );
        }
    }

    /// Deletes a value, or the key with all its subkeys. Returns whether anything existed.
    pub fn delete(&mut self, key: &str, value: Option<&str>) -> bool {
        let lk = key.to_ascii_lowercase();
        match value {
            Some(name) => self
                .keys
                .get_mut(&lk)
                .is_some_and(|k| k.values.remove(&name.to_ascii_lowercase()).is_some()),
            None => {
                let prefix = format!("{lk}\\");
                let before = self.keys.len();
                self.keys.retain(|k, _| k != &lk && !k.starts_with(&prefix));
                self.keys.len() != before
            }
        }
    }

    pub fn has_key(&self, key: &str) -> bool {
        self.keys.contains_key(&key.to_ascii_lowercase())
    }

    pub fn get(&self, key: &str, value: &str) -> Option<&RegData> {
        self.keys
            .get(&key.to_ascii_lowercase())?
            .values
            .get(&value.to_ascii_lowercase())
            .map(|v| &v.data)
    }

    /// Applies a model `RegOp` (`data: None` deletes the value).
    pub fn apply(&mut self, op: &RegOp) {
        let key = hive_key(op.hive, &op.key);
        match &op.data {
            Some(d) => self.add(&key, Some(&op.value), Some(d.clone())),
            None => {
                self.delete(&key, Some(&op.value));
            }
        }
    }

    /// Whether a `RegCheck` holds.
    pub fn check(&self, c: &RegCheck) -> bool {
        check_value(self.get(&hive_key(c.hive, &c.key), &c.value), &c.expect)
    }

    /// Imports a `.reg` text (`REGEDIT4` or version 5.00).
    pub fn import(&mut self, text: &str) -> Result<(), RegError> {
        let mut lines = logical_lines(text).into_iter();
        let header = lines
            .next()
            .map(|(_, l)| l)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if header != "Windows Registry Editor Version 5.00" && header != "REGEDIT4" {
            return Err(RegError::Header(header));
        }
        let mut current: Option<String> = None;
        for (n, line) in lines {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                if let Some(del) = inner.strip_prefix('-') {
                    let key = canonical_key(del)?;
                    self.delete(&key, None);
                    current = None;
                } else {
                    let key = canonical_key(inner)?;
                    self.add(&key, None, None);
                    current = Some(key);
                }
                continue;
            }
            let Some(key) = current.clone() else {
                return Err(RegError::Parse {
                    line: n,
                    why: "value outside a key".into(),
                });
            };
            let (name, rhs) =
                parse_value_line(line).map_err(|why| RegError::Parse { line: n, why })?;
            match rhs {
                None => {
                    self.delete(&key, Some(&name));
                }
                Some(data) => self.add(&key, Some(&name), Some(data)),
            }
        }
        Ok(())
    }

    /// Runs a `reg.exe` command against the store, returning `(exit code, stdout)` the way
    /// `reg.exe` would (`reg query` of a missing key or value exits 1).
    pub fn run(
        &mut self,
        cmd: &RegCmd,
        read_file: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> (i32, String) {
        match cmd {
            RegCmd::Add { op } => {
                self.add(
                    &hive_key(op.hive, &op.key),
                    Some(&op.value),
                    op.data.clone(),
                );
                (0, "The operation completed successfully.\n".into())
            }
            RegCmd::Delete { hive, key, value } => {
                if self.delete(&hive_key(*hive, key), value.as_deref()) {
                    (0, "The operation completed successfully.\n".into())
                } else {
                    (1, NOT_FOUND.into())
                }
            }
            RegCmd::Query { hive, key, value } => {
                self.query(&hive_key(*hive, key), value.as_deref())
            }
            RegCmd::Import { file } => match read_file(file.as_str()) {
                None => (1, format!("reg: Unable to open the file {file}\n")),
                Some(bytes) => match self.import(&decode_reg_bytes(&bytes)) {
                    Ok(()) => (0, "The operation completed successfully.\n".into()),
                    Err(e) => (1, format!("reg: {e}\n")),
                },
            },
        }
    }

    /// `reg query` output.
    pub fn query(&self, key: &str, value: Option<&str>) -> (i32, String) {
        let Some(k) = self.keys.get(&key.to_ascii_lowercase()) else {
            return (1, NOT_FOUND.into());
        };
        let mut out = format!("\n{}\n", k.path);
        match value {
            Some(name) => match k.values.get(&name.to_ascii_lowercase()) {
                Some(v) => out.push_str(&query_line(v)),
                None => return (1, NOT_FOUND.into()),
            },
            None => {
                for v in k.values.values() {
                    out.push_str(&query_line(v));
                }
            }
        }
        out.push('\n');
        (0, out)
    }
}

/// What `reg.exe` prints for a missing key or value.
pub const NOT_FOUND: &str = "reg: Unable to find the specified registry key or value\n";

fn query_line(v: &RegValue) -> String {
    let name = if v.name.is_empty() {
        "(Default)"
    } else {
        &v.name
    };
    let (ty, text) = match &v.data {
        RegData::Sz(s) => ("REG_SZ", s.clone()),
        RegData::ExpandSz(s) => ("REG_EXPAND_SZ", s.clone()),
        RegData::MultiSz(v) => ("REG_MULTI_SZ", v.join("\\0")),
        RegData::Dword(n) => ("REG_DWORD", format!("0x{n:x}")),
        RegData::Qword(n) => ("REG_QWORD", format!("0x{n:x}")),
        RegData::Binary(b) => (
            "REG_BINARY",
            b.iter().map(|x| format!("{x:02X}")).collect::<String>(),
        ),
    };
    format!("    {name}    {ty}    {text}\n")
}

/// Reads one value from `reg query <key> /v <name>` output (`    name    REG_DWORD    0x1`).
pub fn parse_query_value(output: &str, name: &str) -> Option<RegData> {
    for line in output.lines() {
        let t = line.trim_start();
        let mut parts = t.splitn(3, "    ");
        let (Some(n), Some(ty)) = (parts.next(), parts.next()) else {
            continue;
        };
        let want = if name.is_empty() { "(Default)" } else { name };
        if !n.eq_ignore_ascii_case(want) {
            continue;
        }
        let text = parts.next().unwrap_or("").trim_end();
        let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok();
        return Some(match ty.trim() {
            "REG_SZ" => RegData::Sz(text.to_owned()),
            "REG_EXPAND_SZ" => RegData::ExpandSz(text.to_owned()),
            "REG_MULTI_SZ" => RegData::MultiSz(text.split("\\0").map(str::to_owned).collect()),
            "REG_DWORD" => RegData::Dword(u32::try_from(hex(text)?).ok()?),
            "REG_QWORD" => RegData::Qword(hex(text)?),
            "REG_BINARY" => RegData::Binary(
                (0..text.len() / 2)
                    .filter_map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
                    .collect(),
            ),
            _ => continue,
        });
    }
    None
}

/// Whether `value` satisfies `expect`.
pub fn check_value(value: Option<&RegData>, expect: &RegExpect) -> bool {
    match (expect, value) {
        (RegExpect::Exists, v) => v.is_some(),
        (RegExpect::Absent, v) => v.is_none(),
        (RegExpect::Equals(want), Some(have)) => want == have,
        (RegExpect::Equals(_), None) => false,
        (RegExpect::NonZero, Some(RegData::Dword(n))) => *n != 0,
        (RegExpect::NonZero, Some(RegData::Qword(n))) => *n != 0,
        (RegExpect::NonZero, _) => false,
    }
}

/// Joins `\`-continued hex lines; returns (1-based line number, logical line).
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        let (n, mut acc) = match pending.take() {
            Some((n, acc)) => (n, acc + line.trim_start()),
            None => (i + 1, line.to_owned()),
        };
        if acc.ends_with('\\') && !acc.trim_start().starts_with('[') {
            acc.pop();
            pending = Some((n, acc));
        } else {
            out.push((n, acc));
        }
    }
    if let Some(p) = pending {
        out.push(p);
    }
    out
}

/// Parses a quoted `.reg` string at the start of `s`; returns (value, rest).
fn parse_quoted(s: &str) -> Result<(String, &str), String> {
    let mut chars = s.char_indices();
    match chars.next() {
        Some((_, '"')) => {}
        _ => return Err("expected `\"`".into()),
    }
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some((_, n)) => out.push(n),
                None => return Err("dangling `\\`".into()),
            },
            '"' => return Ok((out, &s[i + 1..])),
            c => out.push(c),
        }
    }
    Err("unterminated string".into())
}

fn parse_hex_bytes(s: &str) -> Result<Vec<u8>, String> {
    s.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| u8::from_str_radix(t, 16).map_err(|_| format!("bad hex byte {t:?}")))
        .collect()
}

fn utf16_strings(bytes: &[u8]) -> Vec<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    units
        .split(|u| *u == 0)
        .map(String::from_utf16_lossy)
        .collect()
}

/// `"name"=rhs` or `@=rhs`; `rhs` of `-` deletes (returns `None`).
fn parse_value_line(line: &str) -> Result<(String, Option<RegData>), String> {
    let (name, rest) = if let Some(r) = line.strip_prefix('@') {
        (String::new(), r)
    } else {
        parse_quoted(line)?
    };
    let rhs = rest
        .trim_start()
        .strip_prefix('=')
        .ok_or("expected `=`")?
        .trim();
    if rhs == "-" {
        return Ok((name, None));
    }
    let data = if rhs.starts_with('"') {
        RegData::Sz(parse_quoted(rhs)?.0)
    } else if let Some(h) = rhs.strip_prefix("dword:") {
        RegData::Dword(u32::from_str_radix(h.trim(), 16).map_err(|_| format!("bad dword {h:?}"))?)
    } else if let Some(h) = rhs.strip_prefix("hex(b):") {
        let b = parse_hex_bytes(h)?;
        let arr: [u8; 8] = b
            .try_into()
            .map_err(|_| "a qword needs 8 bytes".to_owned())?;
        RegData::Qword(u64::from_le_bytes(arr))
    } else if let Some(h) = rhs.strip_prefix("hex(2):") {
        RegData::ExpandSz(
            utf16_strings(&parse_hex_bytes(h)?)
                .into_iter()
                .next()
                .unwrap_or_default(),
        )
    } else if let Some(h) = rhs.strip_prefix("hex(7):") {
        let mut v = utf16_strings(&parse_hex_bytes(h)?);
        while v.last().is_some_and(String::is_empty) {
            v.pop();
        }
        RegData::MultiSz(v)
    } else if let Some(h) = rhs.strip_prefix("hex:") {
        RegData::Binary(parse_hex_bytes(h)?)
    } else {
        return Err(format!("unsupported value {rhs:?}"));
    };
    Ok((name, Some(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(key: &str, value: &str, data: Option<RegData>) -> RegOp {
        RegOp {
            hive: Hive::User,
            key: key.into(),
            value: value.into(),
            data,
        }
    }

    #[test]
    fn reg_file_round_trips_every_type() {
        let ops = vec![
            op(
                "Software\\Wine\\Mac Driver",
                "RetinaMode",
                Some(RegData::Sz("y \"q\" \\".into())),
            ),
            op(
                "Software\\Wine\\Mac Driver",
                "",
                Some(RegData::Sz("default".into())),
            ),
            op("Software\\T", "D", Some(RegData::Dword(0x2a))),
            op("Software\\T", "Q", Some(RegData::Qword(0x1_0000_0001))),
            op("Software\\T", "B", Some(RegData::Binary(vec![1, 0xab]))),
            op(
                "Software\\T",
                "E",
                Some(RegData::ExpandSz("%SystemRoot%\\x".into())),
            ),
            op(
                "Software\\T",
                "M",
                Some(RegData::MultiSz(vec!["a".into(), "bc".into()])),
            ),
        ];
        let bytes = render_reg_file(&ops);
        assert_eq!(&bytes[..2], &[0xff, 0xfe]);
        let mut s = RegStore::new();
        s.import(&decode_reg_bytes(&bytes)).unwrap();
        for o in &ops {
            assert_eq!(
                s.get(&hive_key(o.hive, &o.key), &o.value),
                o.data.as_ref(),
                "{o:?}"
            );
        }
        // Deleting a value through the file.
        let del = render_reg_text(&[op("Software\\T", "D", None)]);
        s.import(&del).unwrap();
        assert_eq!(s.get("HKEY_CURRENT_USER\\Software\\T", "D"), None);
        assert!(s.get("HKEY_CURRENT_USER\\Software\\T", "Q").is_some());
    }

    #[test]
    fn import_handles_regedit4_continuations_and_key_deletes() {
        let text = "REGEDIT4\n\n[HKCU\\Software\\A]\n\"Bin\"=hex:01,02,\\\n  03\n\n[HKEY_CURRENT_USER\\Software\\A\\Sub]\n\"x\"=\"1\"\n\n[-HKEY_CURRENT_USER\\Software\\A]\n";
        let mut s = RegStore::new();
        s.import(text).unwrap();
        assert!(!s.has_key("HKEY_CURRENT_USER\\Software\\A"));
        assert!(!s.has_key("HKEY_CURRENT_USER\\Software\\A\\Sub"));
        let mut s = RegStore::new();
        s.import("REGEDIT4\n[HKCU\\Software\\A]\n\"Bin\"=hex:01,02,\\\n  03\n")
            .unwrap();
        assert_eq!(
            s.get("HKEY_CURRENT_USER\\Software\\A", "bin"),
            Some(&RegData::Binary(vec![1, 2, 3]))
        );
        assert!(s.import("garbage\n").is_err());
        assert!(s.import("REGEDIT4\n\"x\"=\"y\"\n").is_err());
        assert!(s.import("REGEDIT4\n[HKXX\\A]\n").is_err());
    }

    #[test]
    fn query_output_parses_back_and_checks_work() {
        let mut s = RegStore::new();
        let key = "HKEY_CURRENT_USER\\Software\\Valve\\Steam\\ActiveProcess";
        let check = RegCheck {
            hive: Hive::User,
            key: "Software\\Valve\\Steam\\ActiveProcess".into(),
            value: "ActiveUser".into(),
            expect: RegExpect::NonZero,
        };
        assert!(!s.check(&check));
        s.add(key, Some("ActiveUser"), Some(RegData::Dword(0)));
        assert!(!s.check(&check));
        s.add(key, Some("ActiveUser"), Some(RegData::Dword(12345)));
        assert!(s.check(&check));
        let (code, out) = s.query(key, Some("activeuser"));
        assert_eq!(code, 0);
        assert_eq!(
            parse_query_value(&out, "ActiveUser"),
            Some(RegData::Dword(12345))
        );
        let (code, _) = s.query(key, Some("nope"));
        assert_eq!(code, 1);
        assert_eq!(s.query("HKEY_CURRENT_USER\\Nope", None).0, 1);
        // Wine's own output shape.
        let wine = "\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\\ActiveProcess\n    ActiveUser    REG_DWORD    0x0\n\n";
        assert_eq!(
            parse_query_value(wine, "ActiveUser"),
            Some(RegData::Dword(0))
        );
        assert_eq!(
            parse_query_value("    pid    REG_SZ    a b c\n", "pid"),
            Some(RegData::Sz("a b c".into()))
        );
    }

    #[test]
    fn reg_commands_run_against_the_store() {
        let mut s = RegStore::new();
        let none = |_: &str| None;
        let add = RegCmd::Add {
            op: op("Software\\Wine", "X", Some(RegData::Dword(1))),
        };
        assert_eq!(s.run(&add, &none).0, 0);
        let q = RegCmd::Query {
            hive: Hive::User,
            key: "Software\\Wine".into(),
            value: Some("X".into()),
        };
        assert!(s.run(&q, &none).1.contains("REG_DWORD    0x1"));
        let del = RegCmd::Delete {
            hive: Hive::User,
            key: "Software\\Wine".into(),
            value: Some("X".into()),
        };
        assert_eq!(s.run(&del, &none).0, 0);
        assert_eq!(s.run(&del, &none).0, 1);
        let file = render_reg_file(&[op("Software\\Imp", "v", Some(RegData::Sz("1".into())))]);
        let imp = RegCmd::Import {
            file: crate::script::dos("C:\\windows\\temp\\a.reg"),
        };
        let reader = move |p: &str| (p == "C:\\windows\\temp\\a.reg").then(|| file.clone());
        assert_eq!(s.run(&imp, &reader).0, 0);
        assert_eq!(
            s.get(
                "HKCU\\Software\\Imp"
                    .replace("HKCU", "HKEY_CURRENT_USER")
                    .as_str(),
                "v"
            ),
            Some(&RegData::Sz("1".into()))
        );
        assert_eq!(s.run(&imp, &none).0, 1);
    }

    #[test]
    fn registry_ops_filter() {
        let ops = vec![PrefixOp::Registry(op("A", "b", None))];
        assert_eq!(registry_ops(&ops).unwrap().len(), 1);
        let bad = vec![PrefixOp::Drive {
            letter: wtm_model::DriveLetter::Z,
            target: None,
        }];
        assert!(registry_ops(&bad).is_err());
    }
}
