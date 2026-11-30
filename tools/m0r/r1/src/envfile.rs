//! The plan env file: the complete environment of a Wine process, one `KEY=VALUE` per line.
//!
//! The child's `envp` is exactly this list (ARCHITECTURE §7.3, §11.3). Keeping it in a file means
//! `DYLD_*` never passes through a SIP-protected shell, perl or `env`, which would strip it.

use std::path::Path;

pub type EnvList = Vec<(String, String)>;

fn valid_key(k: &str) -> bool {
    let mut chars = k.chars();
    match chars.next() {
        Some(c) if c == '_' || c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Parses an env file. Blank lines and `#` comments are skipped. Duplicate keys and malformed
/// lines are errors: the env must be unambiguous.
pub fn parse(text: &str) -> Result<EnvList, String> {
    let mut out: EnvList = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("env line {}: missing '='", i + 1))?;
        if !valid_key(k) {
            return Err(format!("env line {}: invalid key {k:?}", i + 1));
        }
        if out.iter().any(|(e, _)| e == k) {
            return Err(format!("env line {}: duplicate key {k}", i + 1));
        }
        out.push((k.to_string(), v.to_string()));
    }
    Ok(out)
}

pub fn get<'a>(env: &'a EnvList, key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// The SIP guard of ARCHITECTURE §7.3: refuse to exec a SIP-protected path while `DYLD_*` keys are
/// present, because dyld would silently drop them.
pub fn sip_guard(program: &Path, env: &EnvList) -> Result<(), String> {
    if !env.iter().any(|(k, _)| k.starts_with("DYLD_")) {
        return Ok(());
    }
    let p = program.to_string_lossy();
    let protected = ["/bin/", "/sbin/", "/usr/", "/System/"]
        .iter()
        .any(|pre| p.starts_with(pre))
        && !p.starts_with("/usr/local/");
    if protected {
        return Err(format!(
            "refusing to exec SIP-protected {p} with DYLD_* set (dyld would strip it)"
        ));
    }
    Ok(())
}

/// The env with values of keys that may carry secrets replaced, for `env.redacted`.
pub fn redacted(env: &EnvList) -> String {
    let mut out = String::new();
    for (k, v) in env {
        let secret = ["TOKEN", "SECRET", "PASSWORD", "KEY"]
            .iter()
            .any(|s| k.to_ascii_uppercase().contains(s));
        out.push_str(k);
        out.push('=');
        out.push_str(if secret { "<redacted>" } else { v });
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_keeps_order() {
        let env = parse("# plan\nWINEPREFIX=/p\n\nWINEDLLOVERRIDES=a=b;c=d\n").unwrap();
        assert_eq!(
            env,
            vec![
                ("WINEPREFIX".into(), "/p".into()),
                ("WINEDLLOVERRIDES".into(), "a=b;c=d".into())
            ]
        );
        assert_eq!(get(&env, "WINEPREFIX"), Some("/p"));
        assert_eq!(get(&env, "NOPE"), None);
    }

    #[test]
    fn rejects_duplicates_and_bad_lines() {
        assert!(parse("A=1\nA=2\n").unwrap_err().contains("duplicate"));
        assert!(parse("no equals\n").unwrap_err().contains("missing"));
        assert!(parse("1BAD=x\n").unwrap_err().contains("invalid key"));
        assert!(parse("BAD-KEY=x\n").unwrap_err().contains("invalid key"));
    }

    #[test]
    fn sip_guard_blocks_protected_paths_only_with_dyld() {
        let with = parse("DYLD_FALLBACK_LIBRARY_PATH=/x:/usr/lib\n").unwrap();
        let without = parse("WINEDEBUG=-all\n").unwrap();
        for p in [
            "/bin/sh",
            "/usr/bin/env",
            "/usr/bin/perl",
            "/System/x",
            "/sbin/y",
        ] {
            assert!(sip_guard(Path::new(p), &with).is_err(), "{p}");
            assert!(sip_guard(Path::new(p), &without).is_ok(), "{p}");
        }
        for p in ["/usr/local/bin/x", "/Users/u/shim.app/Contents/MacOS/game"] {
            assert!(sip_guard(Path::new(p), &with).is_ok(), "{p}");
        }
    }

    #[test]
    fn redacts_secret_looking_keys() {
        let env = parse("STEAM_TOKEN=abc\nWINEPREFIX=/p\n").unwrap();
        assert_eq!(redacted(&env), "STEAM_TOKEN=<redacted>\nWINEPREFIX=/p\n");
    }
}
