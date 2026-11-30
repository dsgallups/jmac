//! `crates/wtm-store/migrations/0030_library.sql` (owned by WP-1.3a) applies after 0001 on the
//! system SQLite, round-trips the model types the library stores as JSON (a real scan's
//! `ApiProfile` and fingerprint included) and enforces its constraints. wtm-store's runner
//! (WP-1.1) applies it in the product.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use wtm_model::{
    ApiProfile, BuildFingerprint, CpuArch, DrmKind, EntryPoint, GameBuild, GameId, LibrarySource,
    Platform, RelPath, SourcePreference, SteamAccountRef, SteamId, UnixPath,
};
use wtm_pe::{SCAN_VERSION, ScanCatalog, ScanOptions, fingerprint_key, scan};

const CORE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../wtm-store/migrations/0001_core.sql"
));
const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../wtm-store/migrations/0030_library.sql"
));

/// Runs `script` in a fresh in-memory database with `sqlite3 -bail`; (success, stdout, stderr).
fn sqlite(script: &str) -> (bool, String, String) {
    let mut child = Command::new("/usr/bin/sqlite3")
        .args(["-bail", ":memory:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("/usr/bin/sqlite3 ships with macOS");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn with_schema(rest: &str) -> String {
    format!(
        "PRAGMA foreign_keys = ON;\nBEGIN;\n{CORE}\nCOMMIT;\nBEGIN;\n{LIBRARY}\nCOMMIT;\n{rest}"
    )
}

/// A SQL string literal.
fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn json<T: serde::Serialize>(v: &T) -> String {
    q(&serde_json::to_string(v).unwrap())
}

#[test]
fn migration_0030_applies_and_round_trips() {
    // A real scan of the fixture, as the library service would store it.
    let d = tempfile::tempdir().unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scanfix/scanfix.exe"),
        d.path().join("Game.exe"),
    )
    .unwrap();
    let s = scan(
        d.path(),
        "Game.exe",
        &ScanCatalog::default(),
        &ScanOptions::default(),
    )
    .unwrap();
    let mut fp = s.fingerprint.clone();
    fp.steam_buildid = Some(1234);
    let key = fingerprint_key(&fp);
    let id = GameId::steam(588430);
    let source = LibrarySource::Steam {
        appid: 588430,
        account: SteamAccountRef {
            steam_id: SteamId::new("76561197960287930").unwrap(),
        },
    };
    let build = GameBuild {
        platform: Platform::Windows,
        arches: vec![CpuArch::X86_64],
        drm: DrmKind::Steamworks,
    };
    let entry = EntryPoint {
        exe: RelPath::new("Game.exe").unwrap(),
        args: vec!["-dx11".into()],
        cwd: None,
    };
    let root = UnixPath::new(
        "/Users/x/Library/Application Support/jmac/steam/library/steamapps/common/Game",
    )
    .unwrap();
    let script = with_schema(&format!(
        "INSERT INTO games VALUES ({id}, 'fallout-shelter', 'Fallout Shelter', {pref}, 100, 100);
INSERT INTO game_sources VALUES ({id}, 'steam', {source});
INSERT INTO game_builds VALUES ({id}, 'windows', {build});
INSERT INTO installations VALUES ({id}, 'windows', {root}, {entry}, {fp}, {key}, 101);
INSERT INTO scans VALUES ({key}, {fp}, {profile}, 0, 'x64', {SCAN_VERSION}, 102);
SELECT profile FROM scans JOIN installations USING (fingerprint_key) WHERE game_id = {id};
SELECT fingerprint FROM scans;
SELECT name FROM schema_migrations;
DELETE FROM games WHERE id = {id};
SELECT (SELECT count(*) FROM game_sources) + (SELECT count(*) FROM game_builds)
     + (SELECT count(*) FROM installations), (SELECT count(*) FROM scans);
SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name;",
        id = q(id.as_str()),
        pref = json(&SourcePreference::default()),
        source = json(&source),
        build = json(&build),
        root = q(root.as_str()),
        entry = json(&entry),
        fp = json(&fp),
        key = q(&key),
        profile = json(&s.profile),
    ));
    let (ok, out, err) = sqlite(&script);
    assert!(ok, "{err}");
    let mut lines = out.lines();
    let profile: ApiProfile = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(profile, s.profile, "the profile round-trips");
    let back: BuildFingerprint = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(back, fp);
    let rest: Vec<&str> = lines.collect();
    assert_eq!(
        rest,
        [
            // A game's rows cascade with it; its scan (keyed by build) stays.
            "0|1",
            "game_builds",
            "game_sources",
            "games",
            "installations",
            "job_steps",
            "jobs",
            "meta",
            "notices",
            "scans",
            "schema_migrations",
        ]
    );
}

#[test]
fn migration_0030_rejects_bad_rows() {
    let game = "INSERT INTO games VALUES ('local:abc', 'game', 'Game', '{}', 1, 1);";
    for bad in [
        // id without a store
        "INSERT INTO games VALUES ('588430', 's', 'T', '{}', 1, 1);".to_owned(),
        // not JSON
        "INSERT INTO games VALUES ('steam:1', 's', 'T', 'nope', 1, 1);".to_owned(),
        // updated before added
        "INSERT INTO games VALUES ('steam:1', 's', 'T', '{}', 5, 1);".to_owned(),
        // duplicate slug
        format!("{game} INSERT INTO games VALUES ('steam:2', 'game', 'Other', '{{}}', 1, 1);"),
        // a source for a game that does not exist
        "INSERT INTO game_sources VALUES ('steam:9', 'steam', '{}');".to_owned(),
        // unknown source kind / platform
        format!("{game} INSERT INTO game_sources VALUES ('local:abc', 'gog', '{{}}');"),
        format!("{game} INSERT INTO game_builds VALUES ('local:abc', 'android', '{{}}');"),
        // a relative install root
        format!(
            "{game} INSERT INTO installations VALUES ('local:abc', 'windows', 'games/x', '{{}}', '{{}}', 'k', 1);"
        ),
        // manifest_only is a boolean; scanner > 0; STRICT types
        "INSERT INTO scans VALUES ('k', '{}', '{}', 2, NULL, 1, 1);".to_owned(),
        "INSERT INTO scans VALUES ('k', '{}', '{}', 0, NULL, 0, 1);".to_owned(),
        "INSERT INTO scans VALUES ('k', '{}', '{}', 0, NULL, 1, 'now');".to_owned(),
        "INSERT INTO scans VALUES ('', '{}', '{}', 0, NULL, 1, 1);".to_owned(),
    ] {
        let (ok, _, _) = sqlite(&with_schema(&bad));
        assert!(!ok, "accepted: {bad}");
    }
    let (ok, _, err) = sqlite(&with_schema(game));
    assert!(ok, "{err}");
}
