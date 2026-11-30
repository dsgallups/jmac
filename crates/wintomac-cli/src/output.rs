//! The CLI output contract (ARCHITECTURE §16.5, `docs/design/interfaces/cli.md`).
//!
//! Owner: Core (WP-0.3).
//!
//! - stdout carries stable `key=value` lines, one fact per line, keys in `snake_case` (with
//!   `[i]` list indexes and `.` between parts); `--json` prints one JSON object with exactly the
//!   same keys, in the same order, values typed (numbers, booleans, strings).
//! - a program's own stdout (`run --exe`) follows the keys verbatim; in JSON it is the
//!   `program_output` array.
//! - values never contain a newline; a key never appears twice.
//! - logs and progress go to stderr.

use serde_json::Value;

/// One value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val {
    Int(i64),
    UInt(u64),
    Bool(bool),
    Str(String),
}

impl From<u64> for Val {
    fn from(v: u64) -> Val {
        Val::UInt(v)
    }
}

impl From<u32> for Val {
    fn from(v: u32) -> Val {
        Val::UInt(u64::from(v))
    }
}

impl From<u16> for Val {
    fn from(v: u16) -> Val {
        Val::UInt(u64::from(v))
    }
}

impl From<u8> for Val {
    fn from(v: u8) -> Val {
        Val::UInt(u64::from(v))
    }
}

impl From<i32> for Val {
    fn from(v: i32) -> Val {
        Val::Int(i64::from(v))
    }
}

impl From<bool> for Val {
    fn from(v: bool) -> Val {
        Val::Bool(v)
    }
}

impl From<&str> for Val {
    fn from(v: &str) -> Val {
        Val::Str(v.to_owned())
    }
}

impl From<String> for Val {
    fn from(v: String) -> Val {
        Val::Str(v)
    }
}

impl From<&String> for Val {
    fn from(v: &String) -> Val {
        Val::Str(v.clone())
    }
}

impl Val {
    fn text(&self) -> String {
        match self {
            Val::Int(v) => v.to_string(),
            Val::UInt(v) => v.to_string(),
            Val::Bool(v) => v.to_string(),
            Val::Str(s) => s.replace(['\n', '\r'], " "),
        }
    }

    fn json(&self) -> Value {
        match self {
            Val::Int(v) => Value::from(*v),
            Val::UInt(v) => Value::from(*v),
            Val::Bool(v) => Value::from(*v),
            Val::Str(s) => Value::from(s.replace(['\n', '\r'], " ")),
        }
    }
}

/// What a command prints.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    items: Vec<(String, Val)>,
    program_output: Vec<String>,
}

impl Report {
    pub fn new() -> Report {
        Report::default()
    }

    /// Adds `key=value`.
    pub fn kv(&mut self, key: impl Into<String>, v: impl Into<Val>) -> &mut Report {
        self.items.push((key.into(), v.into()));
        self
    }

    /// Adds `key=value` only when there is a value (absent facts are omitted, never printed
    /// empty).
    pub fn opt<V: Into<Val>>(&mut self, key: impl Into<String>, v: Option<V>) -> &mut Report {
        if let Some(v) = v {
            self.kv(key, v);
        }
        self
    }

    /// The program's own stdout lines (`run --exe`).
    pub fn program_output(&mut self, lines: Vec<String>) -> &mut Report {
        self.program_output = lines;
        self
    }

    pub fn items(&self) -> &[(String, Val)] {
        &self.items
    }

    pub fn get(&self, key: &str) -> Option<&Val> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The text form: `key=value` lines, then the program's lines.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for (k, v) in &self.items {
            s.push_str(k);
            s.push('=');
            s.push_str(&v.text());
            s.push('\n');
        }
        for l in &self.program_output {
            s.push_str(l);
            s.push('\n');
        }
        s
    }

    /// The `--json` form: one compact object, keys in order (`"leaks":0`).
    pub fn json(&self) -> String {
        let mut parts: Vec<String> = self
            .items
            .iter()
            .map(|(k, v)| format!("{}:{}", Value::from(k.as_str()), v.json()))
            .collect();
        if !self.program_output.is_empty() {
            parts.push(format!(
                "\"program_output\":{}",
                Value::from(self.program_output.clone())
            ));
        }
        format!("{{{}}}\n", parts.join(","))
    }

    pub fn render(&self, json: bool) -> String {
        if json { self.json() } else { self.text() }
    }

    /// Contract violations: a malformed key or a key printed twice. Tests assert this is empty
    /// for every command.
    pub fn problems(&self) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for (k, _) in &self.items {
            if !valid_key(k) {
                out.push(format!("malformed key {k:?}"));
            }
            if !seen.insert(k.as_str()) {
                out.push(format!("key {k:?} printed twice"));
            }
        }
        out
    }
}

/// The value keys whose tail is a name as the recipe file spells it (`game explain`/`plan`, M4
/// contracts E9): an environment variable (`env.DXVK_HUD`), a DLL (`dll_overrides.d3d11`), a
/// registry value (`registry.HKCU\Software\Wine\…`), a file edit
/// (`file_edit.<path>#<section>#<key>`) or an exe (`launch.replace_exe.<from>`).
pub const VERBATIM_KEYS: [&str; 5] = [
    "env.",
    "dll_overrides.",
    "registry.",
    "file_edit.",
    "launch.replace_exe.",
];

/// `snake_case` parts joined by `.`, each optionally indexed: `chain[0].layer`, `app_588430`.
/// After a [`VERBATIM_KEYS`] prefix the rest is the name as written (any characters but `=` and
/// control characters), optionally followed by `.layer` or `.origin`.
pub fn valid_key(k: &str) -> bool {
    if let Some(name) = VERBATIM_KEYS.iter().find_map(|p| k.strip_prefix(p)) {
        return !name.is_empty() && !name.contains('=') && !name.chars().any(char::is_control);
    }
    !k.is_empty()
        && k.split('.').all(|part| {
            let (name, index) = match part.split_once('[') {
                Some((n, rest)) => (n, Some(rest)),
                None => (part, None),
            };
            let name_ok = !name.is_empty()
                && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            let index_ok = index.is_none_or(|i| {
                i.strip_suffix(']')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            });
            name_ok && index_ok
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_text_and_json_carry_the_same_keys() {
        let mut r = Report::new();
        r.kv("leaks", 0u32)
            .kv("ok", true)
            .kv("chain[0]", "dxmt-0.80")
            .kv("code", -5i32)
            .kv("message", "two\nlines")
            .opt::<u32>("absent", None)
            .program_output(vec!["frames=300".into()]);
        assert_eq!(
            r.text(),
            "leaks=0\nok=true\nchain[0]=dxmt-0.80\ncode=-5\nmessage=two lines\nframes=300\n"
        );
        assert_eq!(
            r.json(),
            "{\"leaks\":0,\"ok\":true,\"chain[0]\":\"dxmt-0.80\",\"code\":-5,\"message\":\"two lines\",\"program_output\":[\"frames=300\"]}\n"
        );
        assert!(r.problems().is_empty());
    }

    #[test]
    fn output_keys_are_checked() {
        for good in [
            "leaks",
            "chain[0].layer",
            "app_588430",
            "graphics.chain.origin",
        ] {
            assert!(valid_key(good), "{good}");
        }
        for bad in [
            "", "Leaks", "chain[]", "chain[x]", "a..b", "a-b", "0x", "a b",
        ] {
            assert!(!valid_key(bad), "{bad}");
        }
        // E9: names as the recipe spells them.
        for good in [
            "env.DXVK_HUD",
            "env.DXVK_HUD.layer",
            "dll_overrides.d3dcompiler_47.origin",
            "dll_overrides.api-ms-win-crt-runtime-l1-1-0",
            "registry.HKCU\\Software\\Wine\\X11 Driver\\UseTakeFocus",
            "file_edit.drive_c/users/me/Game.ini#Display#Fullscreen.origin",
            "launch.replace_exe.Launcher.exe",
        ] {
            assert!(valid_key(good), "{good}");
        }
        for bad in [
            "env.",
            "env.A=B",
            "dll_overrides.x\nlayer",
            "Env.X",
            "envs.X",
        ] {
            assert!(!valid_key(bad), "{bad}");
        }
        let mut r = Report::new();
        r.kv("a", 1u32).kv("a", 2u32).kv("B", 3u32);
        assert_eq!(r.problems().len(), 2);
    }
}
