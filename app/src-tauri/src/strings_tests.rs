//! The string catalog covers every `ErrorKind` and every `NoticeCode` with copy and a next action
//! (ARCHITECTURE §16.3 "Error copy", WP-0.6 task 6). The lists come from the model's `ALL`
//! constants, so a kind or code added in Rust fails here until `en.json` has its copy.

use std::collections::BTreeSet;
use wintomac_core::model::{ErrorKind, NoticeCode};

const EN_JSON: &str = include_str!("../../src/lib/strings/en.json");

fn catalog() -> serde_json::Value {
    serde_json::from_str(EN_JSON).expect("en.json is valid JSON")
}

fn assert_copy(section: &str, key: &str, v: &serde_json::Value) {
    for field in ["title", "body", "action"] {
        let text = v[field].as_str().unwrap_or_default();
        assert!(
            !text.trim().is_empty(),
            "en.json {section}.{key}.{field} is missing or empty"
        );
    }
}

fn keys(v: &serde_json::Value) -> BTreeSet<String> {
    v.as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

#[test]
fn strings_cover_every_error_kind_and_notice_code() {
    let en = catalog();
    let kinds: BTreeSet<String> = ErrorKind::ALL
        .iter()
        .map(|k| k.as_str().to_owned())
        .collect();
    assert_eq!(kinds.len(), ErrorKind::ALL.len());
    assert_eq!(
        keys(&en["error"]),
        kinds,
        "en.json `error` keys != ErrorKind::ALL"
    );
    for k in &kinds {
        assert_copy("error", k, &en["error"][k]);
    }
    let codes: BTreeSet<String> = NoticeCode::ALL
        .iter()
        .map(|c| {
            serde_json::to_value(c)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .expect("a NoticeCode serialises as a string")
        })
        .collect();
    assert_eq!(codes.len(), NoticeCode::ALL.len());
    assert_eq!(
        keys(&en["notice"]),
        codes,
        "en.json `notice` keys != NoticeCode::ALL"
    );
    for c in &codes {
        assert_copy("notice", c, &en["notice"][c]);
    }
    assert_copy("notImplemented", "", &en["notImplemented"]);
}
