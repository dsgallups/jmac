//! `crates/wtm-store/migrations/0100_steam.sql` on the system SQLite (`/usr/bin/sqlite3`), after
//! `0001_core.sql`, the way WP-1.1's runner applies them (one transaction each, foreign keys on).

use std::io::Write;
use std::process::{Command, Stdio};

const CORE: &str = include_str!("../../../wtm-store/migrations/0001_core.sql");
const STEAM: &str = include_str!("../../../wtm-store/migrations/0100_steam.sql");

/// Runs `sql` against `db`; Ok(stdout) or Err(stderr).
fn sqlite(db: &std::path::Path, sql: &str) -> Result<String, String> {
    let mut child = Command::new("/usr/bin/sqlite3")
        .arg("-bail")
        .arg(db)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("stdin")?;
    stdin
        .write_all(format!("PRAGMA foreign_keys = ON;\n{sql}\n").as_bytes())
        .map_err(|e| e.to_string())?;
    drop(stdin);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn migrated() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("state.sqlite");
    sqlite(&db, &format!("BEGIN;\n{CORE}\nCOMMIT;")).unwrap();
    sqlite(&db, &format!("BEGIN;\n{STEAM}\nCOMMIT;")).unwrap();
    (tmp, db)
}

const ID: &str = "76561197960287930";

#[test]
fn library_migration_0100_applies_after_0001_and_holds_rows() {
    let (_tmp, db) = migrated();
    let acct8 = crate::auth::acct8(&wtm_model::SteamId::new(ID).unwrap());
    let ok = format!(
        "INSERT INTO steam_accounts VALUES ('{ID}', '{acct8}', 'Fake Player', 1790000000);
         INSERT INTO steam_owned_apps VALUES ('{ID}', 588430, 'Fallout Shelter', 12, 1790000000, 1790000001);
         INSERT INTO steam_app_info (appid, change_number, name, oslist, installdir, buildid, auto_cloud, vdf, fetched_at)
             VALUES (588430, 77, 'Fallout Shelter', 'windows', 'Fallout Shelter', 20123456, 1, '\"appinfo\" {{}}', 1);
         INSERT INTO steam_installs (appid, steamapps, installdir, buildid, downloader, state, size_bytes, installed_at, updated_at)
             VALUES (588430, 'steam/library/steamapps', 'Fallout Shelter', 20123456, 'steamroom', 'installed', 1024, 5, 5);
         INSERT INTO steam_installed_depots VALUES (588430, 588431, '7604377918839582995', 1024, NULL);
         SELECT count(*) FROM steam_installed_depots;"
    );
    assert_eq!(sqlite(&db, &ok).unwrap().trim(), "1");
    // Deleting the install removes its depots; deleting the account its owned-games cache.
    let out = sqlite(
        &db,
        &format!(
            "DELETE FROM steam_installs WHERE appid = 588430;
             DELETE FROM steam_accounts WHERE steam_id = '{ID}';
             SELECT (SELECT count(*) FROM steam_installed_depots) + (SELECT count(*) FROM steam_owned_apps);"
        ),
    )
    .unwrap();
    assert_eq!(out.trim(), "0");
}

#[test]
fn library_migration_0100_refuses_bad_rows() {
    let (_tmp, db) = migrated();
    sqlite(
        &db,
        &format!("INSERT INTO steam_accounts VALUES ('{ID}', 'abcdef01', NULL, 1);"),
    )
    .unwrap();
    for bad in [
        // Not a SteamID64.
        "INSERT INTO steam_accounts VALUES ('7656x', 'abcdef02', NULL, 1);".to_owned(),
        // acct8 must be 8 characters.
        "INSERT INTO steam_accounts VALUES ('1', 'abc', NULL, 1);".to_owned(),
        // An owned app of an unknown account.
        "INSERT INTO steam_owned_apps VALUES ('42', 10, 'x', 0, NULL, 1);".to_owned(),
        // appid 0.
        format!("INSERT INTO steam_owned_apps VALUES ('{ID}', 0, 'x', 0, NULL, 1);"),
        // An unknown downloader.
        "INSERT INTO steam_installs (appid, steamapps, installdir, downloader, state, installed_at, updated_at) VALUES (1, 's', 'd', 'torrent', 'installed', 1, 1);".to_owned(),
        // An install dir that escapes steamapps/common.
        "INSERT INTO steam_installs (appid, steamapps, installdir, downloader, state, installed_at, updated_at) VALUES (1, 's', '../x', 'client', 'installed', 1, 1);".to_owned(),
        // A manifest gid that is not a number.
        "INSERT INTO steam_installed_depots VALUES (1, 2, 'abc', 0, NULL);".to_owned(),
        // STRICT tables refuse a text playtime.
        format!("INSERT INTO steam_owned_apps VALUES ('{ID}', 11, 'x', 'lots', NULL, 1);"),
    ] {
        assert!(sqlite(&db, &bad).is_err(), "accepted: {bad}");
    }
}

#[test]
fn library_migration_0100_has_no_secret_column() {
    let lower = STEAM.to_ascii_lowercase();
    for word in ["token", "password", "account_name", "secret"] {
        assert!(
            !lower
                .lines()
                .filter(|l| !l.trim_start().starts_with("--"))
                .any(|l| l.contains(word)),
            "0100_steam.sql must not store a {word}"
        );
    }
}

const LIBRARY: &str = include_str!("../../../wtm-store/migrations/0110_steam_library.sql");

fn migrated_0110() -> (tempfile::TempDir, std::path::PathBuf) {
    let (tmp, db) = migrated();
    sqlite(&db, &format!("BEGIN;\n{LIBRARY}\nCOMMIT;")).unwrap();
    (tmp, db)
}

#[test]
fn library_migration_0110_applies_after_0100_and_holds_rows() {
    let (_tmp, db) = migrated_0110();
    let ok = "INSERT INTO steam_store_items VALUES (588430, 'Fallout Shelter', 'windows', 3, 'windows', 1);
         INSERT INTO steam_store_items (appid, platforms, fetched_at) VALUES (967460, 'macos,windows,linux', 1);
         INSERT INTO steam_art VALUES (588430, 'capsule', 'https://shared.cloudflare.steamstatic.com/x.jpg', '0000000000000000000000000000000000000000000000000000000000000000', 'jpg', 1);
         INSERT INTO steam_installs (appid, steamapps, installdir, buildid, downloader, state, size_bytes, installed_at, updated_at)
             VALUES (588430, 'steam/library/steamapps', 'Fallout Shelter', 1, 'steamroom', 'installed', 1, 5, 5);
         INSERT INTO steam_install_state (appid, scan_drm, scan_redists, needs_steam_client, cloud_enabled, deps_needs, entry, writing_job, writing_since)
             VALUES (588430, 'steamworks', 'vcrun2022-x64', 1, 1, 'needs-redist:openal-2.0.7', 'FalloutShelter.exe', 'install', 9);
         SELECT count(*) FROM steam_install_state;";
    assert_eq!(sqlite(&db, ok).unwrap().trim(), "1");
    let out = sqlite(
        &db,
        "DELETE FROM steam_installs WHERE appid = 588430; SELECT count(*) FROM steam_install_state;",
    )
    .unwrap();
    assert_eq!(out.trim(), "0", "the state goes with its install");
}

#[test]
fn library_migration_0110_refuses_bad_rows() {
    let (_tmp, db) = migrated_0110();
    sqlite(
        &db,
        "INSERT INTO steam_installs (appid, steamapps, installdir, downloader, state, installed_at, updated_at) VALUES (1, 's', 'd', 'steamroom', 'installed', 1, 1);",
    )
    .unwrap();
    for bad in [
        "INSERT INTO steam_store_items (appid, platforms, fetched_at) VALUES (2, 'Windows', 1);",
        "INSERT INTO steam_store_items (appid, class, fetched_at) VALUES (2, 'dos', 1);",
        "INSERT INTO steam_store_items (appid, deck, fetched_at) VALUES (2, 7, 1);",
        "INSERT INTO steam_art VALUES (2, 'capsule', 'http://x/y.jpg', '0000000000000000000000000000000000000000000000000000000000000000', 'jpg', 1);",
        "INSERT INTO steam_art VALUES (2, 'poster', 'https://x/y.jpg', '0000000000000000000000000000000000000000000000000000000000000000', 'jpg', 1);",
        "INSERT INTO steam_art VALUES (2, 'capsule', 'https://x/y.svg', 'abc', 'svg', 1);",
        "INSERT INTO steam_install_state (appid) VALUES (99);",
        "INSERT INTO steam_install_state (appid, entry) VALUES (1, '../../x.exe');",
        "INSERT INTO steam_install_state (appid, entry) VALUES (1, '/abs.exe');",
        "INSERT INTO steam_install_state (appid, writing_job) VALUES (1, 'install');",
        "INSERT INTO steam_install_state (appid, writing_job, writing_since) VALUES (1, 'delete', 1);",
    ] {
        assert!(sqlite(&db, bad).is_err(), "accepted: {bad}");
    }
}

#[test]
fn library_migration_0110_has_no_secret_column_and_applies_through_the_store() {
    let lower = LIBRARY.to_ascii_lowercase();
    for word in ["token", "password", "account_name", "secret", "login"] {
        assert!(
            !lower
                .lines()
                .filter(|l| !l.trim_start().starts_with("--"))
                .any(|l| l.contains(word)),
            "0110_steam_library.sql must not store a {word}"
        );
    }
    // wtm-store's runner embeds it after 0100 and applies the whole set.
    let names: Vec<&str> = wtm_store::db::migrations().iter().map(|m| m.1).collect();
    let at = |n: &str| names.iter().position(|x| x.contains(n)).unwrap();
    assert!(at("0100_steam") < at("0110_steam_library"), "{names:?}");
    let db = wtm_store::db::StateDb::in_memory().unwrap();
    assert!(
        db.applied_migrations()
            .unwrap()
            .iter()
            .any(|m| m.contains("0110_steam_library"))
    );
}
