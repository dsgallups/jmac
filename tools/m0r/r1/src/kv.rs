//! Ordered `key=value` records, one per line (the format of `run.kv`, `gamelog.kv` and `summary.kv`).

use std::fmt::Write as _;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Kv {
    pairs: Vec<(String, String)>,
}

impl Kv {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses `key=value` lines. Blank lines and lines starting with `#` are skipped; a later
    /// duplicate key replaces the earlier value (so a shell script can append corrections).
    pub fn parse(text: &str) -> Self {
        let mut kv = Kv::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                kv.set(k.trim(), v);
            }
        }
        kv
    }

    /// Sets `key` (replacing any earlier value). Newlines in the value become spaces, so every
    /// record stays one line.
    pub fn set(&mut self, key: &str, value: impl AsRef<str>) {
        let v: String = value
            .as_ref()
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        if let Some(slot) = self.pairs.iter_mut().find(|(k, _)| k == key) {
            slot.1 = v;
        } else {
            self.pairs.push((key.to_string(), v));
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn get_u64(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(|v| v.trim().parse().ok())
    }

    pub fn is_true(&self, key: &str) -> bool {
        self.get(key) == Some("1")
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.pairs {
            let _ = writeln!(out, "{k}={v}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_set_render_round_trip() {
        let mut kv = Kv::parse("# comment\na=1\n\nb=x=y\r\na=2\n");
        assert_eq!(kv.get("a"), Some("2"));
        assert_eq!(kv.get("b"), Some("x=y"));
        kv.set("c", "line1\nline2");
        assert_eq!(kv.render(), "a=2\nb=x=y\nc=line1 line2\n");
        assert_eq!(Kv::parse(&kv.render()), kv);
    }

    #[test]
    fn typed_getters() {
        let kv = Kv::parse("n=42\nt=1\nf=0\nbad=x\n");
        assert_eq!(kv.get_u64("n"), Some(42));
        assert_eq!(kv.get_u64("bad"), None);
        assert!(kv.is_true("t"));
        assert!(!kv.is_true("f"));
        assert!(!kv.is_true("missing"));
    }
}
