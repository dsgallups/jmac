//! `crates/wtm-store/migrations/0040_sessions.sql` (owned by WP-1.5) applies on top of
//! `0001_core.sql` on the system SQLite, enforces its constraints, and holds a real
//! `SessionRecord` (the JSON `FileJournal` writes is the `record` column). wtm-store's runner
//! (WP-1.1) applies both in the product.

use std::io::Write;
use std::process::{Command, Stdio};
use wtm_model::*;
use wtm_supervisor::journal::{Owner, SessionRecord};
use wtm_testkit::fixtures;

const CORE: &str = include_str!("../../wtm-store/migrations/0001_core.sql");
const SESSIONS: &str = include_str!("../../wtm-store/migrations/0040_sessions.sql");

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
        "PRAGMA foreign_keys = ON;\nBEGIN;\n{CORE}\nCOMMIT;\nBEGIN;\n{SESSIONS}\nCOMMIT;\n{rest}"
    )
}

fn record() -> (tempfile::TempDir, SessionRecord) {
    let d = tempfile::tempdir().unwrap();
    let rt = fixtures::sikarugir(&d.path().join("data"));
    let prefix =
        fixtures::scratch_prefix(&d.path().join("prefixes"), "m", &rt, SyncMode::Msync).unwrap();
    let dir = d.path().join("sessions/hello64/0001");
    let r = SessionRecord {
        schema: SessionRecord::SCHEMA,
        id: SessionId::new("01JC0000000000000000000001").unwrap(),
        state: SessionState::Running {
            game_mode: GameModeState::Paused,
        },
        kind: SessionKind::Game,
        game: Some(GameId::steam(588430)),
        title: "Fallout Shelter".into(),
        exe: "S:\\steamapps\\common\\FalloutShelter\\FalloutShelter.exe".into(),
        prefix: prefix.meta.id.clone(),
        renderer: Some(RendererId::new("dxmt-0.80").unwrap()),
        launch_model: LaunchModel::Plain,
        log: fixtures::path(dir.join("wine.log")),
        dir: fixtures::path(&dir),
        leader: Some(ProcRef {
            pid: 4242,
            start_time: 1_793_610_901_000_000,
        }),
        pgid: Some(4242),
        wineserver: Some(ProcRef {
            pid: 4240,
            start_time: 1_793_610_900_000_000,
        }),
        owner: Owner {
            pid: 4000,
            start_time: 1_793_600_000_000_000,
        },
        plan_inputs_hash: Digest([7; 32]),
        started_at_us: 1_793_610_900_500_000,
        spawned_at_us: Some(1_793_610_901_000_000),
        first_window_at_us: None,
        ended_at_us: None,
        installed_prefix: prefix,
        runtime: rt,
        outcome: None,
    };
    (d, r)
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The row the journal writes for `r` (the shape a `SqliteJournal` binds).
fn insert(r: &SessionRecord) -> String {
    let json = serde_json::to_string(r).unwrap();
    let opt = |v: Option<String>| v.unwrap_or_else(|| "NULL".into());
    format!(
        "INSERT INTO sessions (id, state_tag, record, game, prefix, dir, leader_pid, leader_start_us, \
         pgid, server_pid, server_start_us, owner_pid, owner_start_us, outcome, started_at_us, updated_at) \
         VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 0);",
        quote(r.id.as_str()),
        quote(r.state.key()),
        quote(&json),
        opt(r.game.as_ref().map(|g| quote(g.as_ref()))),
        quote(r.prefix.as_str()),
        quote(r.dir.as_str()),
        opt(r.leader.map(|l| l.pid.to_string())),
        opt(r.leader.map(|l| l.start_time.to_string())),
        opt(r.pgid.map(|p| p.to_string())),
        opt(r.wineserver.map(|l| l.pid.to_string())),
        opt(r.wineserver.map(|l| l.start_time.to_string())),
        r.owner.pid,
        r.owner.start_time,
        opt(r.outcome.as_ref().map(|o| quote(o.outcome.key()))),
        r.started_at_us,
    )
}

#[test]
fn migration_0040_applies_and_holds_a_journal_record() {
    let (_d, r) = record();
    let (ok, out, err) = sqlite(&with_schema(&format!(
        "{}\nSELECT state_tag, json_extract(record, '$.leader.pid'), leader_start_us FROM sessions;\n\
         SELECT count(*) FROM sessions WHERE state_tag <> 'exited';",
        insert(&r)
    )));
    assert!(ok, "{err}");
    assert_eq!(out, "running|4242|1793610901000000\n1\n");
}

#[test]
fn migration_0040_enforces_its_constraints() {
    let (_d, r) = record();
    let base = insert(&r);
    let cases = [
        // An outcome on a live session.
        base.replace("NULL, 1793610900500000", "'crash', 1793610900500000"),
        // A pid without its start time.
        base.replace(", 1793610901000000, 4242,", ", NULL, 4242,"),
        // Not a ULID.
        base.replace("'01JC0000000000000000000001'", "'short'"),
        // An unknown state.
        base.replace("'running'", "'paused'"),
        // A record that is not JSON.
        base.replacen("'{", "'not json {", 1),
    ];
    for bad in cases {
        assert_ne!(bad, base, "the case must change the row");
        let (ok, _, err) = sqlite(&with_schema(&bad));
        assert!(!ok, "accepted: {bad}");
        assert!(err.contains("constraint failed"), "{err}");
    }
    // An ended session carries its outcome.
    let mut ended = r.clone();
    ended.state = SessionState::Exited {
        outcome: Outcome::StoppedByUser,
    };
    ended.outcome = Some(OutcomeRecord {
        schema: OutcomeRecord::SCHEMA,
        session: ended.id.clone(),
        game: ended.game.clone(),
        prefix: ended.prefix.clone(),
        renderer: ended.renderer.clone(),
        plan_inputs_hash: ended.plan_inputs_hash,
        outcome: Outcome::StoppedByUser,
        focus: FocusState::Cli,
        game_mode: GameModeState::Paused,
        elapsed_ms: Millis(1000),
        spawn_ms: Millis(300),
        leaks: 0,
        attempt: None,
        metrics: Default::default(),
    });
    let (ok, out, err) = sqlite(&with_schema(&format!(
        "{}\nSELECT outcome FROM sessions;",
        insert(&ended)
    )));
    assert!(ok, "{err}");
    assert_eq!(out, "stopped_by_user\n");
}
