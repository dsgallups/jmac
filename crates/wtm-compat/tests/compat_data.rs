//! The `compat-data` filter behind `cargo xtask protondb` and `cargo xtask recipes
//! import-protonfixes` (M4 contracts F3): stdin to stdout, no file and no socket. Built only with
//! the `tool` feature: `cargo nextest run -p wtm-compat --features tool`.
#![cfg(feature = "tool")]
#![forbid(unsafe_code)]

use std::io::Write as _;
use std::process::{Command, Stdio};

/// `compat-data <args>` with `input` on stdin: (exit code, stdout, stderr).
fn filter(args: &[&str], input: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_compat-data"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const SHA: &str = "0efecbb16b75f1c447039292d13099d07616b2e14ac3c9a3a987cffd2dbdf70f";

#[test]
fn the_anticheat_side_car_comes_out_checked() {
    let games = r#"[{"name":"Siege","status":"Denied","anticheats":["BattlEye"],"storeIds":{"steam":"359550"}},
                   {"name":"MCC","status":"Supported","anticheats":["Easy Anti-Cheat"],"storeIds":{"steam":976730}}]"#;
    let (code, out, err) = filter(
        &[
            "anticheat",
            "202610",
            "component/areweanticheatyet-20261024",
            "x",
            SHA,
        ],
        games,
    );
    assert_eq!(code, Some(0), "{err}");
    let s = wtm_compat::anticheat::Sidecar::parse(&out).unwrap();
    assert_eq!(s.snapshot, "202610");
    assert_eq!(s.apps.len(), 2);
    assert!(
        out.contains("MIT License"),
        "the notice travels with the data"
    );
}

#[test]
fn the_protondb_side_car_streams_the_dump() {
    let dump = r#"[{"app":{"steam":{"appId":"10"}},"timestamp":1,"responses":{"verdict":"yes"}},
                  {"app":{"steam":{"appId":10}},"timestamp":2,"responses":{"verdict":"no"}}]"#;
    let (code, out, err) = filter(
        &[
            "protondb",
            "202611",
            "component/protondb-reports-20261101",
            "x",
            SHA,
        ],
        dump,
    );
    assert_eq!(code, Some(0), "{err}");
    let s = wtm_compat::protondb::Sidecar::parse(&out).unwrap();
    assert_eq!((s.reports, s.apps.len()), (2, 1));
    assert!(out.contains("Open Database License"));
}

#[test]
fn bad_usage_and_bad_input_fail_without_output() {
    let (code, out, err) = filter(&["nonsense"], "");
    assert_eq!(code, Some(1));
    assert!(out.is_empty() && err.contains("usage"), "{err}");
    let (code, out, _) = filter(
        &["anticheat", "202610", "component/x", "x", SHA],
        "not json",
    );
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
}

#[test]
fn imported_fixes_come_out_as_drafts() {
    let req = r#"{"commit":"28a02c25e4b895131c9ebdeda411ec3646b38151","taken":[],"files":[
        {"appid":228260,"rel":"gamefixes-steam/228260.py","text":"\"\"\" Fallen Enchantress: Legendary Heroes\n\"\"\"\nfrom protonfixes import util\n\ndef main():\n    util.winedll_override('sdnxlfonts', '')\n"}]}"#;
    let (code, out, err) = filter(&["protonfixes"], req);
    assert_eq!(code, Some(0), "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v[0]["outcome"], "recipe", "{out}");
    let toml = v[0]["toml"].as_str().unwrap();
    assert!(toml.contains("\ndraft = true\n"), "{toml}");
}
