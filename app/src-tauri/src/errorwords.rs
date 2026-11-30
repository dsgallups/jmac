//! Which core messages a native notification may carry: the Rust mirror of `withheld()` in
//! `src/lib/errorwords.ts` (WP-4.5.2, G12). The window's `ErrorNotice` shows a core message only
//! when it is plain words: no command or flag, no Wine vocabulary (ARCHITECTURE §16.1) and no
//! internal id or path. A failed job's note ([`crate::notify`]) follows the same rule, so a
//! message the window withholds never reaches Notification Center either; the note then carries
//! the kind's plain copy (`en.json` `error.<kind>.body`).
//!
//! The patterns are the TypeScript ones, with two changes:
//! - Rust's `regex` has no look-ahead, so the bare-sha rule (8 or more hex digits with a letter
//!   and a digit) is a match plus a check.
//! - JavaScript's `\b`, `\w` and `\d` (without the `u` flag) and its case-insensitive matching
//!   are ASCII-only, while `regex`'s are Unicode by default. Each pattern is therefore ASCII
//!   (`(?-u)`: `\b`, `\w`, `\d` and `(?i)` work on ASCII, as in the TypeScript), except `\s`,
//!   which is Unicode in both (`(?u:\s)`). So "éprefix" is Wine vocabulary on both sides and
//!   "café-abcdefab" is no id on either.
//!
//! `src/lib/__fixtures__/withheld.json` holds the cases both sides must answer alike.

use regex::Regex;
use std::sync::OnceLock;

/// The CLI's top-level commands (`crates/wintomac-cli/tests/snapshots/tree__clap_tree.snap`), as
/// `errorwords.ts`'s `DEVELOPER` lists them.
const DEVELOPER: &str = r"(?i-u)`|(^|(?u:\s))--?[a-z]|\b(jmac|wintomac) (artifacts|bench|canary|controllers|d3dmetal|diag|doctor|export|export-prepare|game|library-folder|onboard|plan|prefix|recipe|replay|run|sessions|steam|storage|template|uninstall|update)\b|\$[A-Z][A-Z_]+\b|\bcargo\b|\bxtask\b";
const WINE: &str = r"(?i-u)\bprefix(es)?\b|\bwine\w*|\bdll overrides?\b";
/// `INTERNAL_ID` without its last alternative, which [`HEX_RUN`] and [`is_sha`] replace.
const INTERNAL_ID: &str = r"(?i-u)\btmpl-|\bcx-[\w.]|\blf-\d+\b|\b[\w.]+-[0-9a-f]{8}\b";
const HEX_RUN: &str = r"(?i-u)\b[0-9a-f]{8,}\b";
const ULID: &str = r"(?-u)\b[0-9A-HJKMNP-TV-Z]{26}\b";
/// `[\s("'=]` of the TypeScript as an alternation, so its `\s` stays Unicode.
const PATH: &str = r#"(?i-u)(^|(?u:\s)|[("'=])(~|\.{1,2})?/[\w.~-]|\b[a-z][\w-]*/[\w.-]*[\d._-]"#;

struct Rules {
    developer: Regex,
    wine: Regex,
    id: Regex,
    hex: Regex,
    ulid: Regex,
    path: Regex,
}

fn rules() -> Option<&'static Rules> {
    static RULES: OnceLock<Option<Rules>> = OnceLock::new();
    RULES
        .get_or_init(|| {
            Some(Rules {
                developer: Regex::new(DEVELOPER).ok()?,
                wine: Regex::new(WINE).ok()?,
                id: Regex::new(INTERNAL_ID).ok()?,
                hex: Regex::new(HEX_RUN).ok()?,
                ulid: Regex::new(ULID).ok()?,
                path: Regex::new(PATH).ok()?,
            })
        })
        .as_ref()
}

/// A hex run that is a sha, not a word: it has a letter and a digit.
fn is_sha(run: &str) -> bool {
    run.bytes().any(|b| b.is_ascii_digit()) && run.bytes().any(|b| b.is_ascii_alphabetic())
}

/// What keeps `message` from being shown in the core's words (`"empty"`, `"command"`, `"wine"`,
/// `"id"` or `"path"`, as `withheld()` answers), or `None` when it is plain words. Fails closed:
/// if a pattern did not compile, every message is withheld.
pub fn withheld(message: &str) -> Option<&'static str> {
    if message.trim().is_empty() {
        return Some("empty");
    }
    let Some(r) = rules() else {
        return Some("command");
    };
    if r.developer.is_match(message) {
        Some("command")
    } else if r.wine.is_match(message) {
        Some("wine")
    } else if r.id.is_match(message)
        || r.hex.find_iter(message).any(|m| is_sha(m.as_str()))
        || r.ulid.is_match(message)
    {
        Some("id")
    } else if r.path.is_match(message) {
        Some("path")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../src/lib/__fixtures__/withheld.json");

    /// Every case of the fixture `recovery.test.ts` checks `withheld()` against.
    #[test]
    fn withheld_answers_as_the_window_does() {
        assert!(rules().is_some(), "the patterns compile");
        let v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        let cases = v["cases"].as_array().unwrap();
        assert!(cases.len() >= 30, "{} cases", cases.len());
        for c in cases {
            let message = c[0].as_str().unwrap();
            let want = c[1].as_str();
            assert_eq!(withheld(message), want, "{message:?}");
        }
    }
}
