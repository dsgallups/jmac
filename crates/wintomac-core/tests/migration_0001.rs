//! `crates/wtm-store/migrations/0001_core.sql` (owned by WP-0.3) applies cleanly on the system
//! SQLite and enforces its constraints. wtm-store's runner (WP-1.1) applies it in the product.

use std::io::Write;
use std::process::{Command, Stdio};

const SQL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../wtm-store/migrations/0001_core.sql"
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
    format!("PRAGMA foreign_keys = ON;\nBEGIN;\n{SQL}\nCOMMIT;\n{rest}")
}

const JOB: &str = r#"INSERT INTO jobs (id, kind_tag, kind, label, state_tag, state, step, steps, created_at, updated_at)
VALUES (1, 'steamInstall', '{"kind":"steam-install","args":588430}', 'Installing', 'running',
        '{"state":"running","step":1,"of":3,"progress":{"done":0,"total":null,"unit":"bytes","phase":"fetch"}}',
        1, 3, 100, 100);"#;

#[test]
fn migration_0001_applies_and_round_trips() {
    let script = with_schema(&format!(
        "{JOB}
INSERT INTO job_steps VALUES (1, 1, 'manifest', 101);
INSERT INTO notices (level, code, message, created_at) VALUES ('warning', 'crashedLastRun', 'x', 5);
INSERT INTO meta VALUES ('created_at', '100');
SELECT count(*) FROM jobs WHERE state_tag IN ('queued','running','interrupted');
DELETE FROM jobs WHERE id = 1;
SELECT count(*) FROM job_steps;
SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name;"
    ));
    let (ok, out, err) = sqlite(&script);
    assert!(ok, "{err}");
    assert_eq!(
        out, "1\n0\njob_steps\njobs\nmeta\nnotices\nschema_migrations\n",
        "steps cascade with their job"
    );
}

#[test]
fn migration_0001_rejects_bad_rows() {
    for bad in [
        // not JSON
        r#"INSERT INTO jobs (id, kind_tag, kind, label, state_tag, state, created_at, updated_at) VALUES (2, 'x', 'nope', 'l', 'queued', '{}', 1, 1);"#,
        // unknown state
        r#"INSERT INTO jobs (id, kind_tag, kind, label, state_tag, state, created_at, updated_at) VALUES (2, 'x', '{}', 'l', 'paused', '{}', 1, 1);"#,
        // step beyond steps
        r#"INSERT INTO jobs (id, kind_tag, kind, label, state_tag, state, step, steps, created_at, updated_at) VALUES (2, 'x', '{}', 'l', 'running', '{}', 4, 3, 1, 1);"#,
        // a step for a job that does not exist
        "INSERT INTO job_steps VALUES (99, 1, 'x', 1);",
        // STRICT: a string where an integer belongs
        r#"INSERT INTO jobs (id, kind_tag, kind, label, state_tag, state, created_at, updated_at) VALUES (2, 'x', '{}', 'l', 'queued', '{}', 'soon', 1);"#,
        "INSERT INTO notices (level, code, message, created_at) VALUES ('fatal', 'x', 'y', 1);",
    ] {
        let (ok, _, err) = sqlite(&with_schema(bad));
        assert!(!ok, "accepted: {bad}");
        assert!(
            err.contains("constraint") || err.contains("cannot store"),
            "{bad}: {err}"
        );
    }
}

#[test]
fn migration_0001_tolerates_a_runner_that_created_schema_migrations() {
    let script = format!(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, applied_at INTEGER NOT NULL) STRICT;\n{}",
        with_schema("SELECT 'ok';")
    );
    let (ok, out, err) = sqlite(&script);
    assert!(ok, "{err}");
    assert_eq!(out, "ok\n");
}
