//! The online registry writer's file (`reg import`, ARCHITECTURE §9.3) and the `reg query`
//! reader behind the `Registry` ready probe (Steam's `ActiveUser != 0`, §7.4 step 4).

use std::fmt::Write as _;
use wtm_model::{PrefixOp, RegData, RegExpect, RegOp};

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

/// The registry ops among `ops`, or the first op that is not one.
pub fn registry_ops(ops: &[PrefixOp]) -> Result<Vec<RegOp>, &PrefixOp> {
    ops.iter()
        .map(|o| match o {
            PrefixOp::Registry(r) => Ok(r.clone()),
            other => Err(other),
        })
        .collect()
}

/// The text of a `.reg` file applying `ops`, keys in order of first appearance.
pub fn render_text(ops: &[RegOp]) -> String {
    let mut keys: Vec<(String, Vec<String>)> = Vec::new();
    for op in ops {
        let key = format!("{}\\{}", op.hive.root(), op.key);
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

/// The bytes of a `.reg` file for `ops`: UTF-16LE with a BOM, as `regedit` writes them.
pub fn render_file(ops: &[RegOp]) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(utf16le(&render_text(ops), false));
    bytes
}

/// The value `name` in `reg query` output (`    Name    REG_DWORD    0x1`).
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

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::Hive;

    #[test]
    fn reg_files_are_utf16_with_every_type() {
        let ops = vec![
            RegOp {
                hive: Hive::User,
                key: "Software\\Wine\\X".into(),
                value: "Name".into(),
                data: Some(RegData::Sz("a\"b\\c".into())),
            },
            RegOp {
                hive: Hive::User,
                key: "software\\wine\\x".into(),
                value: "Dw".into(),
                data: Some(RegData::Dword(42)),
            },
            RegOp {
                hive: Hive::System,
                key: "K".into(),
                value: String::new(),
                data: None,
            },
        ];
        let text = render_text(&ops);
        assert_eq!(
            text,
            "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\Wine\\X]\r\n\"Name\"=\"a\\\"b\\\\c\"\r\n\"Dw\"=dword:0000002a\r\n\r\n[HKEY_LOCAL_MACHINE\\K]\r\n@=-\r\n"
        );
        let bytes = render_file(&ops);
        assert_eq!(&bytes[..4], &[0xff, 0xfe, b'W', 0]);
        assert_eq!(
            value_line("Q", Some(&RegData::Qword(1))),
            "\"Q\"=hex(b):01,00,00,00,00,00,00,00"
        );
        assert_eq!(
            value_line("M", Some(&RegData::MultiSz(vec!["a".into()]))),
            "\"M\"=hex(7):61,00,00,00,00,00"
        );
        assert!(registry_ops(&[PrefixOp::Registry(ops[0].clone())]).is_ok());
    }

    #[test]
    fn query_output_is_read_back() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\\ActiveProcess\r\n    ActiveUser    REG_DWORD    0x1d2c3b\r\n    pid    REG_DWORD    0x0\r\n";
        let v = parse_query_value(out, "ActiveUser");
        assert_eq!(v, Some(RegData::Dword(0x1d_2c3b)));
        assert!(check_value(v.as_ref(), &RegExpect::NonZero));
        let pid = parse_query_value(out, "pid");
        assert!(!check_value(pid.as_ref(), &RegExpect::NonZero));
        assert!(check_value(None, &RegExpect::Absent));
        assert_eq!(parse_query_value(out, "Missing"), None);
    }
}
