//! `OfflineHive`: a parser and writer for Wine's text registry hives (`system.reg`, `user.reg`,
//! `userdef.reg`), ARCHITECTURE §9.3, MILESTONES WP-1.2 tasks 4 and 10.
//!
//! - **Format** (Wine's `server/registry.c` `save_branch`/`dump_value`, `server/unicode.c`
//!   `dump_strW`): a `WINE REGISTRY Version 2` header and preamble (`;; All keys relative to …`,
//!   `#arch=…`), then one block per key: `[escaped\\path] <unix secs>`, optional `#time=`,
//!   `#class=` and `#link` lines, then values, `"name"=<data>` or `@=<data>` (the default value),
//!   where data is `"string"`, `str(<type hex>):"…"` (expand-sz, multi-sz), `dword:xxxxxxxx`,
//!   `hex:…` or `hex(<type hex>):…` with `\`-continued lines.
//! - **Fidelity.** Untouched text is kept byte for byte: a hive that is parsed and written again
//!   without edits is identical, and an edit rewrites only the values (and key headers) it touches.
//!   Names compare case-insensitively, as Windows does.
//! - **Errors are typed** ([`HiveError::Parse`] with file and line), never a panic or a silent
//!   skip: an unreadable hive after a power loss must reach the "Restore last good" path
//!   (§7.6; the restore itself lands in WP-3.3).
//! - **Writes** go to a temp file in the prefix and are renamed over the hive. Edits happen only
//!   while no wineserver serves the prefix ([`crate::server::server_running`]): a running server
//!   holds the registry in memory and would overwrite the file on exit (§9.3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use wtm_model::{Hive, RegData, RegOp};

/// The first line of every Wine hive.
pub const HEADER: &str = "WINE REGISTRY Version 2";

/// A hive problem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HiveError {
    #[error("{file}:{line}: {reason}")]
    Parse {
        file: String,
        line: usize,
        reason: String,
    },
    #[error("{0}")]
    Io(String),
    /// ENOSPC while writing a hive.
    #[error("{0}")]
    NoSpace(String),
    #[error("cannot edit {file} while a wineserver serves the prefix")]
    ServerRunning { file: String },
}

/// One value line (or `\`-continued lines) of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Value {
    /// Unescaped; empty = the default value (`@`).
    name: String,
    /// The physical lines, each with its `\n`.
    raw: String,
}

/// One key block.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    /// Unescaped path (`Software\Wine\Mac Driver`).
    path: String,
    /// The `[…] <secs>` line, with its `\n`.
    header: String,
    /// `#time=`, `#class=`, `#link` lines.
    meta: Vec<String>,
    values: Vec<Value>,
    /// Blank and comment lines after the values (kept verbatim).
    trailer: Vec<String>,
    /// The key's modification time was re-stamped by an edit.
    touched: bool,
}

/// A parsed hive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineHive {
    file: String,
    preamble: String,
    keys: Vec<Key>,
    index: HashMap<String, usize>,
}

fn fold(s: &str) -> String {
    s.to_lowercase()
}

impl OfflineHive {
    /// Parses hive text; `file` names it in errors.
    pub fn parse(file: &str, text: &str) -> Result<OfflineHive, HiveError> {
        let err = |line: usize, reason: &str| HiveError::Parse {
            file: file.to_owned(),
            line,
            reason: reason.to_owned(),
        };
        let mut lines = text.split_inclusive('\n').enumerate().peekable();
        match lines.peek() {
            Some((_, l)) if l.trim_end() == HEADER => {}
            Some(_) => return Err(err(1, "not a Wine registry file (bad header)")),
            None => return Err(err(1, "empty file")),
        }
        if !text.ends_with('\n') {
            return Err(err(
                text.lines().count().max(1),
                "truncated (no final newline)",
            ));
        }
        let mut preamble = String::new();
        let mut keys: Vec<Key> = Vec::new();
        while let Some((i, line)) = lines.next() {
            let n = i + 1;
            let body = line.trim_end_matches(['\n', '\r']);
            if body.starts_with('[') {
                let path = parse_key_header(body).map_err(|r| err(n, &r))?;
                keys.push(Key {
                    path,
                    header: line.to_owned(),
                    meta: Vec::new(),
                    values: Vec::new(),
                    trailer: Vec::new(),
                    touched: false,
                });
                continue;
            }
            let Some(key) = keys.last_mut() else {
                preamble.push_str(line);
                continue;
            };
            if body.is_empty() || body.starts_with(';') {
                key.trailer.push(line.to_owned());
                continue;
            }
            if body.starts_with('#') {
                if !key.values.is_empty() || !key.trailer.is_empty() {
                    return Err(err(n, "key option after the key's values"));
                }
                key.meta.push(line.to_owned());
                continue;
            }
            if body.starts_with('"') || body.starts_with('@') {
                if !key.trailer.is_empty() {
                    // A blank line inside a key: Wine never writes one, but keep it verbatim
                    // by folding it into the previous value's text.
                    let gap: String = key.trailer.drain(..).collect();
                    match key.values.last_mut() {
                        Some(v) => v.raw.push_str(&gap),
                        None => key.meta.push(gap),
                    }
                }
                let mut raw = line.to_owned();
                let mut logical = body.to_owned();
                while logical.ends_with('\\') && is_hex_data(&logical) {
                    let Some((_, next)) = lines.next() else {
                        return Err(err(n, "a continued value runs past the end of the file"));
                    };
                    raw.push_str(next);
                    logical.pop();
                    logical.push_str(next.trim_end_matches(['\n', '\r']).trim_start());
                }
                let (name, data) = split_value(&logical).map_err(|r| err(n, &r))?;
                parse_data(data).map_err(|r| err(n, &r))?;
                key.values.push(Value { name, raw });
                continue;
            }
            return Err(err(n, "unrecognised line"));
        }
        if keys.is_empty() && !preamble.lines().any(|l| l.starts_with(";;")) {
            return Err(err(1, "no keys and no preamble"));
        }
        let index = keys
            .iter()
            .enumerate()
            .map(|(i, k)| (fold(&k.path), i))
            .collect();
        Ok(OfflineHive {
            file: file.to_owned(),
            preamble,
            keys,
            index,
        })
    }

    /// Reads and parses a hive file.
    pub fn load(path: &Path) -> Result<OfflineHive, HiveError> {
        let bytes = std::fs::read(path).map_err(|e| hive_io("read", path, &e))?;
        let name = path.display().to_string();
        let text = String::from_utf8(bytes).map_err(|e| HiveError::Parse {
            file: name.clone(),
            line: 0,
            reason: format!("not UTF-8 at byte {}", e.utf8_error().valid_up_to()),
        })?;
        OfflineHive::parse(&name, &text)
    }

    /// The hive as text.
    pub fn render(&self) -> String {
        let mut out = self.preamble.clone();
        for k in &self.keys {
            out.push_str(&k.header);
            for m in &k.meta {
                out.push_str(m);
            }
            for v in &k.values {
                out.push_str(&v.raw);
            }
            for t in &k.trailer {
                out.push_str(t);
            }
        }
        out
    }

    /// Writes the hive to `path` (temp file + rename).
    pub fn save(&self, path: &Path) -> Result<(), HiveError> {
        let tmp = tmp_path(path);
        std::fs::write(&tmp, self.render())
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                hive_io("write", path, &e)
            })
    }

    /// Whether `key` exists.
    pub fn has_key(&self, key: &str) -> bool {
        self.index.contains_key(&fold(key))
    }

    /// The keys, in file order.
    pub fn key_paths(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().map(|k| k.path.as_str())
    }

    /// The value names of `key` (empty = the default value).
    pub fn value_names(&self, key: &str) -> Vec<&str> {
        self.key(key)
            .map(|k| k.values.iter().map(|v| v.name.as_str()).collect())
            .unwrap_or_default()
    }

    fn key(&self, key: &str) -> Option<&Key> {
        self.index.get(&fold(key)).map(|&i| &self.keys[i])
    }

    /// The data of `key`\\`name` (`""` = the default value).
    pub fn get(&self, key: &str, name: &str) -> Option<RegData> {
        let k = self.key(key)?;
        let want = fold(name);
        let v = k.values.iter().find(|v| fold(&v.name) == want)?;
        let logical = logical_line(&v.raw);
        let (_, data) = split_value(&logical).ok()?;
        parse_data(data).ok()
    }

    /// Sets `key`\\`name` to `data`, creating the key if needed. `now` is the key's modification
    /// time (unix seconds) when the key is created or changed.
    pub fn set(&mut self, key: &str, name: &str, data: &RegData, now: u64) {
        let i = self.ensure_key(key, now);
        let k = &mut self.keys[i];
        let want = fold(name);
        match k.values.iter_mut().find(|v| fold(&v.name) == want) {
            Some(v) => {
                // Case-preserving: the value keeps the name it was written with.
                let raw = render_value(&v.name, data);
                if v.raw == raw {
                    return;
                }
                v.raw = raw;
            }
            None => k.values.push(Value {
                name: name.to_owned(),
                raw: render_value(name, data),
            }),
        }
        touch(k, now);
    }

    /// Deletes `key`\\`name`; returns whether it existed.
    pub fn delete(&mut self, key: &str, name: &str, now: u64) -> bool {
        let Some(&i) = self.index.get(&fold(key)) else {
            return false;
        };
        let k = &mut self.keys[i];
        let want = fold(name);
        let before = k.values.len();
        k.values.retain(|v| fold(&v.name) != want);
        let gone = k.values.len() != before;
        if gone {
            touch(k, now);
        }
        gone
    }

    /// Applies one op (`data: None` deletes the value).
    pub fn apply(&mut self, op: &RegOp, now: u64) {
        match &op.data {
            Some(d) => self.set(&op.key, &op.value, d, now),
            None => {
                self.delete(&op.key, &op.value, now);
            }
        }
    }

    /// Replaces `from` with `to` inside every string value (for the runtime-path fixup, §9.2).
    /// Returns how many values changed.
    pub fn replace_in_strings(&mut self, from: &str, to: &str, now: u64) -> usize {
        if from.is_empty() || from == to {
            return 0;
        }
        let mut changed = 0;
        for k in &mut self.keys {
            let mut any = false;
            for v in &mut k.values {
                let logical = logical_line(&v.raw);
                let Ok((_, data)) = split_value(&logical) else {
                    continue;
                };
                let new = match parse_data(data) {
                    Ok(RegData::Sz(s)) if s.contains(from) => RegData::Sz(s.replace(from, to)),
                    Ok(RegData::ExpandSz(s)) if s.contains(from) => {
                        RegData::ExpandSz(s.replace(from, to))
                    }
                    Ok(RegData::MultiSz(l)) if l.iter().any(|s| s.contains(from)) => {
                        RegData::MultiSz(l.iter().map(|s| s.replace(from, to)).collect())
                    }
                    _ => continue,
                };
                v.raw = render_value(&v.name, &new);
                changed += 1;
                any = true;
            }
            if any {
                touch(k, now);
            }
        }
        changed
    }

    /// Every string value containing `needle` (key, name, value).
    pub fn find_strings(&self, needle: &str) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for k in &self.keys {
            for v in &k.values {
                let logical = logical_line(&v.raw);
                let Ok((_, data)) = split_value(&logical) else {
                    continue;
                };
                match parse_data(data) {
                    Ok(RegData::Sz(s) | RegData::ExpandSz(s)) if s.contains(needle) => {
                        out.push((k.path.clone(), v.name.clone(), s));
                    }
                    Ok(RegData::MultiSz(l)) => {
                        for s in l.into_iter().filter(|s| s.contains(needle)) {
                            out.push((k.path.clone(), v.name.clone(), s));
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Removes `key` when it holds no value and no other key lies under it (what deleting a
    /// floor's values leaves, `crate::appdefaults`); returns whether it went. A key with a value
    /// or a subkey stays, so a value or key someone else wrote there is never lost.
    pub fn remove_key_if_empty(&mut self, key: &str) -> bool {
        let folded = fold(key.trim_end_matches('\\'));
        let Some(&i) = self.index.get(&folded) else {
            return false;
        };
        if !self.keys[i].values.is_empty() {
            return false;
        }
        let sub = format!("{folded}\\");
        if self.index.keys().any(|k| k.starts_with(&sub)) {
            return false;
        }
        self.keys.remove(i);
        self.index = self
            .keys
            .iter()
            .enumerate()
            .map(|(i, k)| (fold(&k.path), i))
            .collect();
        true
    }

    fn ensure_key(&mut self, key: &str, now: u64) -> usize {
        if let Some(&i) = self.index.get(&fold(key)) {
            return i;
        }
        // Wine separates key blocks with a blank line; make sure the previous block ends with one.
        if let Some(last) = self.keys.last_mut()
            && last.trailer.last().is_none_or(|t| t.trim() != "")
        {
            last.trailer.push("\n".into());
        }
        let k = Key {
            path: key.to_owned(),
            header: format!("[{}] {now}\n", escape(key, "[]")),
            meta: vec![format!("#time={:x}\n", filetime(now))],
            values: Vec::new(),
            trailer: vec!["\n".into()],
            touched: true,
        };
        self.keys.push(k);
        let i = self.keys.len() - 1;
        self.index.insert(fold(key), i);
        i
    }
}

/// Re-stamps a changed key's modification time (header seconds and `#time=`).
fn touch(k: &mut Key, now: u64) {
    if k.touched {
        return;
    }
    k.touched = true;
    if let Some(end) = k.header.rfind(']') {
        let nl = if k.header.ends_with('\n') { "\n" } else { "" };
        k.header = format!("{} {now}{nl}", &k.header[..=end]);
    }
    for m in &mut k.meta {
        if m.starts_with("#time=") {
            *m = format!("#time={:x}\n", filetime(now));
        }
    }
}

/// Unix seconds → Windows FILETIME (100 ns since 1601).
fn filetime(secs: u64) -> u64 {
    (secs + 11_644_473_600) * 10_000_000
}

/// An I/O error on a hive file; "no space left on device" is [`HiveError::NoSpace`].
fn hive_io(what: &str, path: &Path, e: &std::io::Error) -> HiveError {
    let msg = format!("{what} {}: {e}", path.display());
    if wtm_store::error::is_enospc(e) {
        HiveError::NoSpace(msg)
    } else {
        HiveError::Io(msg)
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".wtm-tmp");
    path.with_file_name(name)
}

/// The value's text as one line (`\`-continued hex lines joined).
fn logical_line(raw: &str) -> String {
    let mut out = String::new();
    for (i, l) in raw.split_inclusive('\n').enumerate() {
        let l = l.trim_end_matches(['\n', '\r']);
        let l = if i == 0 { l } else { l.trim_start() };
        if l.is_empty() {
            continue;
        }
        out.push_str(l);
        if out.ends_with('\\') && is_hex_data(&out) {
            out.pop();
        } else {
            break;
        }
    }
    out
}

/// Whether a value line's data is `hex…` (only those continue across lines).
fn is_hex_data(line: &str) -> bool {
    split_value(line).is_ok_and(|(_, d)| d.starts_with("hex"))
}

/// `[path] secs` → the unescaped path.
fn parse_key_header(line: &str) -> Result<String, String> {
    let inner = &line[1..];
    let mut out = String::new();
    let mut chars = inner.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some((_, e)) => out.push(e),
                None => return Err("key name ends in an escape".into()),
            },
            ']' => return Ok(out),
            c => out.push(c),
        }
    }
    Err("key name without a closing ]".into())
}

/// `"name"=data` / `@=data` → (unescaped name, data text).
fn split_value(line: &str) -> Result<(String, &str), String> {
    if let Some(rest) = line.strip_prefix("@=") {
        return Ok((String::new(), rest));
    }
    let rest = line
        .strip_prefix('"')
        .ok_or_else(|| "a value must start with \" or @".to_owned())?;
    let (name, used) = unescape_quoted(rest)?;
    let after = &rest[used..];
    let data = after
        .strip_prefix('=')
        .ok_or_else(|| "expected = after the value name".to_owned())?;
    Ok((name, data))
}

/// Parses a value's data text.
fn parse_data(data: &str) -> Result<RegData, String> {
    if let Some(rest) = data.strip_prefix('"') {
        let (s, used) = unescape_quoted(rest)?;
        if !rest[used..].is_empty() {
            return Err("text after a string value".into());
        }
        return Ok(RegData::Sz(s));
    }
    if let Some(rest) = data.strip_prefix("str(") {
        let (ty, rest) = rest
            .split_once("):")
            .ok_or_else(|| "bad str( type".to_owned())?;
        let ty = u32::from_str_radix(ty, 16).map_err(|_| "bad str( type".to_owned())?;
        let rest = rest
            .strip_prefix('"')
            .ok_or_else(|| "str() data must be quoted".to_owned())?;
        let (s, used) = unescape_quoted(rest)?;
        if !rest[used..].is_empty() {
            return Err("text after a string value".into());
        }
        return Ok(match ty {
            1 => RegData::Sz(s),
            2 => RegData::ExpandSz(s),
            7 => {
                let mut parts: Vec<String> = s.split('\0').map(str::to_owned).collect();
                // "a\0b\0" (the final NUL is not written) → ["a", "b", ""]: drop the empty tail.
                if parts.last().is_some_and(String::is_empty) {
                    parts.pop();
                }
                RegData::MultiSz(parts)
            }
            // Another string type Wine wrote as text: keep its UTF-16LE bytes and terminator.
            _ => RegData::Binary(utf16le(&s).into_iter().chain([0, 0]).collect()),
        });
    }
    if let Some(hex) = data.strip_prefix("dword:") {
        if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("dword: needs 8 hex digits".into());
        }
        return u32::from_str_radix(hex, 16)
            .map(RegData::Dword)
            .map_err(|e| e.to_string());
    }
    let (ty, bytes) = if let Some(rest) = data.strip_prefix("hex:") {
        (3u32, rest)
    } else if let Some(rest) = data.strip_prefix("hex(") {
        let (ty, rest) = rest
            .split_once("):")
            .ok_or_else(|| "bad hex( type".to_owned())?;
        (
            u32::from_str_radix(ty, 16).map_err(|_| "bad hex( type".to_owned())?,
            rest,
        )
    } else {
        return Err(format!(
            "unknown value data {:?}",
            data.chars().take(16).collect::<String>()
        ));
    };
    let mut out = Vec::new();
    for b in bytes.split(',').map(str::trim).filter(|b| !b.is_empty()) {
        if b.len() > 2 {
            return Err(format!("bad hex byte {b:?}"));
        }
        out.push(u8::from_str_radix(b, 16).map_err(|_| format!("bad hex byte {b:?}"))?);
    }
    Ok(match ty {
        4 if out.len() == 4 => RegData::Dword(u32::from_le_bytes([out[0], out[1], out[2], out[3]])),
        0xb if out.len() == 8 => RegData::Qword(u64::from_le_bytes([
            out[0], out[1], out[2], out[3], out[4], out[5], out[6], out[7],
        ])),
        2 | 7 | 1 if out.len() % 2 == 0 => {
            let units: Vec<u16> = out
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let s = String::from_utf16_lossy(&units);
            let s = s.strip_suffix('\0').unwrap_or(&s).to_owned();
            match ty {
                1 => RegData::Sz(s),
                2 => RegData::ExpandSz(s),
                _ => {
                    let mut parts: Vec<String> = s.split('\0').map(str::to_owned).collect();
                    if parts.last().is_some_and(String::is_empty) {
                        parts.pop();
                    }
                    RegData::MultiSz(parts)
                }
            }
        }
        _ => RegData::Binary(out),
    })
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Unescapes a quoted string body (after the opening `"`); returns the text and the bytes used
/// including the closing `"` (Wine's `parse_strW`).
fn unescape_quoted(s: &str) -> Result<(String, usize), String> {
    let b = s.as_bytes();
    let mut units: Vec<u16> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            return Ok((String::from_utf16_lossy(&units), i + 1));
        }
        if c != b'\\' {
            // ASCII only in Wine's files; anything else is taken as UTF-8.
            let ch = s[i..].chars().next().ok_or("bad character")?;
            let mut buf = [0u16; 2];
            units.extend_from_slice(ch.encode_utf16(&mut buf));
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        let e = *b.get(i).ok_or("string ends in an escape")?;
        i += 1;
        let simple = match e {
            b'a' => Some(7),
            b'b' => Some(8),
            b'e' => Some(27),
            b'f' => Some(12),
            b'n' => Some(10),
            b'r' => Some(13),
            b't' => Some(9),
            b'v' => Some(11),
            _ => None,
        };
        if let Some(u) = simple {
            units.push(u);
            continue;
        }
        match e {
            b'x' => {
                let start = i;
                while i < b.len() && i - start < 4 && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                if i == start {
                    return Err("\\x without hex digits".into());
                }
                units.push(u16::from_str_radix(&s[start..i], 16).map_err(|_| "bad \\x escape")?);
            }
            b'0'..=b'7' => {
                let start = i - 1;
                while i < b.len() && i - start < 3 && (b'0'..=b'7').contains(&b[i]) {
                    i += 1;
                }
                units.push(u16::from_str_radix(&s[start..i], 8).map_err(|_| "bad octal escape")?);
            }
            other => units.push(u16::from(other)),
        }
    }
    Err("unterminated string".into())
}

/// Wine's `dump_strW` on UTF-16 code units, escaping `\`, the two `delims` and control chars.
fn escape(s: &str, delims: &str) -> String {
    const ESC: &[u8; 32] = b".......abtnvfr.............e....";
    let units: Vec<u16> = s.encode_utf16().collect();
    let d: Vec<u16> = delims.encode_utf16().collect();
    let mut out = String::new();
    for (i, &u) in units.iter().enumerate() {
        let next = units.get(i + 1).copied();
        if u > 127 {
            if next.is_some_and(|n| n < 128 && u8::try_from(n).is_ok_and(|b| b.is_ascii_hexdigit()))
            {
                out.push_str(&format!("\\x{u:04x}"));
            } else {
                out.push_str(&format!("\\x{u:x}"));
            }
            continue;
        }
        if u < 32 {
            let e = ESC[usize::from(u)];
            if e != b'.' {
                out.push('\\');
                out.push(char::from(e));
            } else if next.is_some_and(|n| (u16::from(b'0')..=u16::from(b'7')).contains(&n)) {
                out.push_str(&format!("\\{u:03o}"));
            } else {
                out.push_str(&format!("\\{u:o}"));
            }
            continue;
        }
        if u == u16::from(b'\\') || d.contains(&u) {
            out.push('\\');
        }
        out.push(char::from_u32(u32::from(u)).unwrap_or('?'));
    }
    out
}

/// One value as Wine writes it (with its `\n`).
pub fn render_value(name: &str, data: &RegData) -> String {
    let mut out = if name.is_empty() {
        "@=".to_owned()
    } else {
        format!("\"{}\"=", escape(name, "\"\""))
    };
    let mut count = out.len();
    let mut hex = |ty: Option<u32>, bytes: &[u8], out: &mut String| {
        let head = match ty {
            None => "hex:".to_owned(),
            Some(t) => format!("hex({t:x}):"),
        };
        count += head.len();
        out.push_str(&head);
        for (i, b) in bytes.iter().enumerate() {
            out.push_str(&format!("{b:02x}"));
            count += 2;
            if i + 1 < bytes.len() {
                out.push(',');
                count += 1;
                if count > 76 {
                    out.push_str("\\\n  ");
                    count = 2;
                }
            }
        }
    };
    match data {
        RegData::Sz(s) => out.push_str(&format!("\"{}\"", escape(s, "\"\""))),
        RegData::ExpandSz(s) => out.push_str(&format!("str(2):\"{}\"", escape(s, "\"\""))),
        RegData::MultiSz(l) => {
            let mut joined = String::new();
            for s in l {
                joined.push_str(s);
                joined.push('\0');
            }
            out.push_str(&format!("str(7):\"{}\"", escape(&joined, "\"\"")));
        }
        RegData::Dword(d) => out.push_str(&format!("dword:{d:08x}")),
        RegData::Qword(q) => hex(Some(0xb), &q.to_le_bytes(), &mut out),
        RegData::Binary(b) => hex(None, b, &mut out),
    }
    out.push('\n');
    out
}

/// The hive file of `hive` in `pfx`.
pub fn hive_path(pfx: &Path, hive: Hive) -> PathBuf {
    pfx.join(hive.file_name())
}

/// Applies `ops` to the prefix's hives offline (temp file + rename per hive), refusing while a
/// wineserver serves the prefix. Hives no op touches are not read.
pub fn edit_offline(pfx: &Path, ops: &[RegOp], now: u64) -> Result<(), HiveError> {
    let mut by_hive: Vec<(Hive, Vec<&RegOp>)> = Vec::new();
    for op in ops {
        match by_hive.iter_mut().find(|(h, _)| *h == op.hive) {
            Some((_, v)) => v.push(op),
            None => by_hive.push((op.hive, vec![op])),
        }
    }
    if by_hive.is_empty() {
        return Ok(());
    }
    if crate::server::server_running(pfx) {
        return Err(HiveError::ServerRunning {
            file: pfx.display().to_string(),
        });
    }
    for (hive, ops) in by_hive {
        let path = hive_path(pfx, hive);
        let mut h = OfflineHive::load(&path)?;
        for op in ops {
            h.apply(op, now);
        }
        h.save(&path)?;
    }
    Ok(())
}

/// Parses every hive of a prefix (a typed error names the first bad one).
pub fn check_hives(pfx: &Path) -> Result<(), HiveError> {
    for hive in [Hive::System, Hive::User, Hive::UserDefault] {
        let p = hive_path(pfx, hive);
        if p.exists() {
            OfflineHive::load(&p)?;
        }
    }
    Ok(())
}

/// Unix seconds now.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
