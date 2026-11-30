//! The bundle's redaction test (M4 exit criterion 5): seeded secrets never reach the zip.

use super::*;
use crate::redact::{HostSecrets, Redactor};
use std::collections::BTreeMap;

const HOME: &str = "/Users/zoe.q.tester";
const USER: &str = "zoe.q.tester";
const FULL: &str = "Zoe Quintessa Tester";
const HOST: &str = "Zoes-Secret-MacBook";
const PERSONA: &str = "NightOwlZoe";
const STEAMID: &str = "76561198099999901";
const JWT: &str = "eyAidHlwIjogIkpXVCIsICJhbGciOiAiRWREU0EiIH0.eyAiaXNzIjogInI6MDAwMDAwMDAiLCAic3ViIjogIjc2NTYxMTk4MDk5OTk5OTAxIiB9.ZmFrZXNpZ25hdHVyZWZha2VzaWduYXR1cmU";
const PASSWORD: &str = "pw-hunter2-zoe";
const SERIAL: &str = "C02ZOESERIAL9";
/// `STEAMID`'s 32-bit account id (76561198099999901 − 76561197960265728).
const ACCOUNT_ID: &str = "139734173";

/// Every secret the fixtures carry (each must be gone from every entry).
const SEEDED: [&str; 11] = [
    HOME,
    USER,
    FULL,
    "Quintessa",
    HOST,
    PERSONA,
    STEAMID,
    "eyAidHlwIjogIkpXVCIs",
    PASSWORD,
    SERIAL,
    ACCOUNT_ID,
];

fn secrets() -> HostSecrets {
    HostSecrets {
        home: Some(HOME.into()),
        user: Some(USER.into()),
        full_name: Some(FULL.into()),
        hosts: vec![HOST.into(), format!("{HOST}.local")],
        personas: vec![PERSONA.into()],
        steam_ids: vec![STEAMID.parse().unwrap()],
    }
}

/// A data root with a session that mentions every secret in every allowlisted file, a crash
/// log, `app.log`, a canary run, and the Steam files a bundle must refuse.
fn world() -> (tempfile::TempDir, Sources) {
    let t = tempfile::tempdir().unwrap();
    let data = t.path().join("data");
    let logs = data.join("logs");
    let s = logs.join("sessions/fallout-shelter/20261109T210000.000Z");
    std::fs::create_dir_all(&s).unwrap();
    let mention = format!(
        "home {HOME}/Library/Application Support/jmac\n\
         wine C:\\users\\{USER}\\AppData and {HOME}/Library/x/drive_c/users/{USER}/Saved Games\n\
         user {USER} ({FULL}) on {HOST}.local, persona={PERSONA} steamid {STEAMID}\n\
         token={JWT}\nrefresh {JWT}\n\"password\": \"{PASSWORD}\"\n\
         Display Serial Number: {SERIAL}\n\
         steam C:\\Program Files (x86)\\Steam\\userdata\\{ACCOUNT_ID}\\config and [U:1:{ACCOUNT_ID}] \
         accountid={ACCOUNT_ID} account {ACCOUNT_ID}\n"
    );
    for (name, text) in [
        (
            "plan.json",
            format!(
                "{{\"game\":\"steam:588430\",\"env\":{{\"HOME\":\"{HOME}\",\"note\":\"{}\"}}}}",
                mention
                    .replace('\n', " ")
                    .replace('\\', "\\\\")
                    .replace('"', "'")
            ),
        ),
        ("inputs.json", format!("{{\"schema\":1,\"x\":\"{HOME}\"}}")),
        ("env.redacted", format!("HOME={HOME}\nUSER={USER}\n")),
        ("outcome.json", "{\"outcome\":\"clean_exit\"}".to_owned()),
        (
            "hud.csv",
            "frame,interval_ms,gpu_ms,gfx_mem_mb,proc_mem_mb\n0,8.33,1.00,1.00,1.00\n".into(),
        ),
        ("wine.log", format!("{}{mention}", "x\n".repeat(10))),
    ] {
        std::fs::write(s.join(name), text).unwrap();
    }
    // Planted beside the allowlisted files: never taken, even under allowlisted names.
    std::fs::write(s.join("account.config"), format!("{USER} {PASSWORD}")).unwrap();
    std::fs::write(
        s.join("loginusers.vdf"),
        format!("\"AccountName\" \"{USER}\""),
    )
    .unwrap();
    std::fs::write(s.join("game_mode.csv"), "1200,on\n5000,paused\n").unwrap();
    std::fs::write(
        s.join("gamepolicyd.log"),
        format!("gamepolicyd: {USER} game mode on\n"),
    )
    .unwrap();
    std::fs::write(s.join("attempt.txt"), "0\n").unwrap();
    let secret = t.path().join("config.vdf");
    std::fs::write(&secret, format!("\"ConnectCache\" \"{JWT}\"")).unwrap();
    std::os::unix::fs::symlink(&secret, s.join("fallback.json")).unwrap();
    // An older session of another game.
    let s2 = logs.join("sessions/vkquake/20261108T100000.000Z");
    std::fs::create_dir_all(&s2).unwrap();
    std::fs::write(s2.join("plan.json"), "{\"game\":\"local:abc\"}").unwrap();
    std::fs::create_dir_all(logs.join("crash")).unwrap();
    std::fs::write(
        logs.join("crash/20261109T200000.000Z.log"),
        format!("panic at {HOME}/src\n"),
    )
    .unwrap();
    std::fs::write(
        logs.join("app.log"),
        format!("{}last {PERSONA}\n", "y\n".repeat(1000)),
    )
    .unwrap();
    crate::canary_store::record(
        &data,
        &crate::canary_store::StoredReport {
            schema: 1,
            macos_build: "25G83".into(),
            artifact_set: "ab".repeat(32),
            runtime: "runtime/sikarugir-11.0_1".into(),
            unix_ms: 1_793_600_000_000,
            cases: vec![crate::canary_store::StoredCase {
                id: "d3d11tri-dxmt".into(),
                renderer: Some("dxmt-0.80".into()),
                verdict: "pass".into(),
                expected: "pass".into(),
                reason: format!("PASS in {HOME}"),
                elapsed_ms: 1,
                leaks: 0,
                measured: BTreeMap::new(),
            }],
        },
    )
    .unwrap();
    let sources = Sources {
        doctor: format!("ok=true\ncheck[0].id=space\ncheck[0].message=free on {HOME}\n"),
        sessions: recent_sessions(&logs, None, SESSIONS),
        data,
        logs,
    };
    (t, sources)
}

fn unzip(p: &Path) -> BTreeMap<String, String> {
    let f = std::fs::File::open(p).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let mut e = z.by_index(i).unwrap();
        let mut s = String::new();
        e.read_to_string(&mut s).unwrap();
        out.insert(e.name().unwrap().into_owned(), s);
    }
    out
}

#[test]
fn bundle_redaction_leaves_no_seeded_secret_in_the_zip() {
    let (t, s) = world();
    let r = Redactor::new(&secrets());
    let entries = plan(&s);
    let names: Vec<&str> = entries.iter().map(Entry::zip_name).collect();
    assert!(names.contains(&"doctor.txt"));
    assert!(names.contains(&"canary/last.toml"));
    assert!(names.contains(&"canary/report.json"));
    assert!(names.contains(&"app.log"));
    assert!(names.contains(&"crash/20261109T200000.000Z.log"));
    let sess = "sessions/fallout-shelter/20261109T210000.000Z";
    for f in [
        "plan.json",
        "inputs.json",
        "env.redacted",
        "outcome.json",
        "hud.csv",
        "wine.log",
        "game_mode.csv",
        "gamepolicyd.log",
        "attempt.txt",
    ] {
        assert!(
            names.contains(&format!("{sess}/{f}").as_str()),
            "{f}: {names:?}"
        );
    }
    // Refused by construction: Steam's account files and a symlink under an allowlisted name.
    for n in &names {
        assert!(!n.contains("account.config") && !n.contains(".vdf"), "{n}");
    }
    assert!(
        !names.contains(&format!("{sess}/fallback.json").as_str()),
        "a symlink is never taken"
    );
    let issue = issue(
        &IssueFacts {
            wintomac_version: "0.4.0".into(),
            macos: "26.6.2 (25G83)".into(),
            problems: vec![format!("space: low on {HOME}")],
            sessions: vec![format!("Fallout Shelter by {PERSONA}: crashed")],
            game: None,
        },
        "20261109T210500.000Z.zip",
    );
    let zip = s.data.join("diag/bundles/20261109T210500.000Z.zip");
    let w = write(&zip, &entries, &r, &issue).unwrap();
    assert!(w.size > 0);
    assert_eq!(
        w.issue_path,
        s.data.join("diag/bundles/20261109T210500.000Z-ISSUE.md")
    );
    let files = unzip(&zip);
    assert!(files.contains_key("ISSUE.md"));
    let issue_beside = std::fs::read_to_string(&w.issue_path).unwrap();
    for (name, text) in files
        .iter()
        .chain([(&"ISSUE.md (beside)".to_owned(), &issue_beside)])
    {
        for secret in SEEDED {
            assert!(
                !text.to_lowercase().contains(&secret.to_lowercase()),
                "{secret} survived in {name}:\n{text}"
            );
        }
    }
    assert!(!w.issue_title.contains(PERSONA), "{}", w.issue_title);
    // WP-4.5.2 (G21): the report names where it goes; nothing is sent.
    for text in [&issue_beside, &files["ISSUE.md"]] {
        assert!(
            text.contains(&format!("Open a new issue at {ISSUES_URL}")),
            "{text}"
        );
    }
    // What redaction leaves is still useful.
    let wine = &files[&format!("{sess}/wine.log")];
    assert!(
        wine.contains("home ~/Library/Application Support/jmac"),
        "{wine}"
    );
    assert!(wine.contains("C:\\users\\<user>\\AppData"), "{wine}");
    assert!(
        wine.contains("<steamid>") && wine.contains("<token>"),
        "{wine}"
    );
    assert!(files[&format!("{sess}/hud.csv")].contains("0,8.33"));
    // No temp file is left beside the zip.
    let left: Vec<_> = std::fs::read_dir(s.data.join("diag/bundles"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    drop(t);
}

#[test]
fn bundle_takes_one_games_sessions_and_caps_the_logs() {
    let (_t, s) = world();
    let only = recent_sessions(&s.logs, Some("local:abc"), SESSIONS);
    assert_eq!(only.len(), 1);
    assert!(only[0].ends_with("vkquake/20261108T100000.000Z"));
    assert_eq!(recent_sessions(&s.logs, None, 1).len(), 1);
    assert!(recent_sessions(&s.logs, Some("steam:1"), SESSIONS).is_empty());
    // A tail starts at a line and says what it left out; a head is cut at its cap.
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("big.log");
    std::fs::write(&p, "first line\nsecond line\nthird\n").unwrap();
    let tail = String::from_utf8(read_capped(&p, Cap::Tail(12)).unwrap()).unwrap();
    assert!(tail.starts_with("[jmac: the first"), "{tail}");
    assert!(tail.ends_with("third\n"), "{tail}");
    assert!(!tail.contains("second"), "{tail}");
    assert_eq!(read_capped(&p, Cap::Head(5)).unwrap(), b"first");
    assert_eq!(read_capped(&p, Cap::Tail(1000)).unwrap().len(), 29);
}

#[test]
fn bundle_refuses_steam_config_account_and_keychain_files() {
    for p in [
        "/x/steam/config/config.vdf",
        "/x/Steam/userdata/123/7/remote/save.dat",
        "/x/drive_c/Program Files (x86)/Steam/config/loginusers.vdf",
        "/x/steam-12345678-67e29fb3/pfx/drive_c/Program Files (x86)/Steam/config/x.json",
        "/x/account.config",
        "/x/ssfn1234",
        "/x/localconfig.vdf",
        "/x/Library/Keychains/login.keychain-db",
        "/x/refresh_token.txt",
        "/x/state.sqlite",
    ] {
        assert!(refused(Path::new(p)), "{p}");
    }
    for p in [
        "/x/logs/sessions/steam-client/20261109T210000.000Z/wine.log",
        "/x/logs/sessions/fallout-shelter/1/plan.json",
        "/x/diag/canaries/last.toml",
    ] {
        assert!(!refused(Path::new(p)), "{p}");
    }
}

#[test]
fn bundle_write_leaves_no_temp_file_when_it_fails() {
    let d = tempfile::tempdir().unwrap();
    // The final rename cannot replace a non-empty directory: the write fails after the temp zip
    // was written in full.
    let zip = d.path().join("bundles/20261109T210000.000Z.zip");
    std::fs::create_dir_all(zip.join("occupied")).unwrap();
    let entries = vec![Entry::Text {
        zip_name: "doctor.txt".into(),
        text: "ok".into(),
    }];
    let issue = Issue {
        title: "t".into(),
        body: "b".into(),
    };
    let r = Redactor::new(&HostSecrets::default());
    assert!(write(&zip, &entries, &r, &issue).is_err());
    let left: Vec<String> = std::fs::read_dir(d.path().join("bundles"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        left,
        ["20261109T210000.000Z.zip"],
        "no .zip.part-<pid> left"
    );
    // A write that succeeds keeps its zip.
    let ok = d.path().join("bundles/ok.zip");
    write(&ok, &entries, &r, &issue).unwrap();
    assert!(ok.is_file());
}
