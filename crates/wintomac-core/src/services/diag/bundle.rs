//! `diag bundle [--game <id>]`: the `BuildDiagBundle` job (M4 contracts D10, E12; kickoff WP-4.4
//! tasks 8–9; exit criterion 5).
//!
//! The job runs a full `doctor`, picks the last [`wtm_diag::bundle::SESSIONS`] session
//! directories (only the game's with `--game`), plans the allowlisted entries
//! ([`wtm_diag::bundle::plan`]), checks the space on the bundle's volume (`JobCx.space`, the
//! store's preflight), then writes `$DATA/diag/bundles/<stamp>.zip` with every entry redacted for
//! this Mac's home, account, full and host names and the signed-in persona
//! ([`wtm_diag::redact`]), plus `<stamp>-ISSUE.md` beside it. Nothing is sent anywhere.

use super::{detached, doctor, store_paths};
use crate::api::{
    CheckStatus, DiagBundleResult, DiagScopeDto, DoctorOptions, DoctorReport, JobIdDto, JobResult,
};
use crate::services::Services;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use wtm_diag::bundle::{self, IssueFacts, Sources};
use wtm_diag::redact::{HostSecrets, Redactor};
use wtm_model::{Bytes, CoreError, DiagScope, GameId, JobCx, JobKind, UnixPath};

/// This Mac's facts for redaction ([`HostSecrets::of_this_mac`]: `$HOME`, the account, full and
/// host names), gathered once per process: they run bounded tools, and a Copy Diagnostics click
/// should not wait for them each time.
fn this_mac() -> &'static HostSecrets {
    static MAC: OnceLock<HostSecrets> = OnceLock::new();
    MAC.get_or_init(HostSecrets::of_this_mac)
}

/// What a bundle must not carry on this root: this Mac's facts plus the signed-in account
/// (wintomac's own record: SteamID and persona, no token), so its SteamID64, 32-bit account id
/// and persona are redacted wherever a text names them. Blocking (one small file).
fn secrets_of(account_file: &Path) -> HostSecrets {
    let mut secrets = this_mac().clone();
    if let Ok(Some(a)) = wtm_steam::auth::account::AccountRecord::read(account_file) {
        secrets
            .steam_ids
            .extend(a.steam_id.as_str().parse::<u64>().ok());
        secrets.personas.extend(a.persona);
    }
    secrets
}

/// `diag_redact` (the app's Copy Diagnostics, contract-changes "M4.5: polish" item 2): `text` as
/// a diagnostics bundle would carry it ([`wtm_diag::redact`]: the home folder as `~`, other
/// accounts' `/Users/<name>`, the account, full and host names, Steam ids, tokens, secret keys'
/// values). Nothing is written or sent.
pub(crate) async fn diag_redact(s: &Services, text: String) -> Result<String, CoreError> {
    let account_file = store_paths(s).steam().join("account.json");
    tokio::task::spawn_blocking(move || Redactor::new(&secrets_of(&account_file)).redact(&text))
        .await
        .map_err(|e| CoreError::internal(format!("redaction task: {e}")))
}

pub(crate) async fn diag_bundle(s: &Services, sc: DiagScopeDto) -> Result<JobIdDto, CoreError> {
    let (scope, game) = match sc {
        DiagScopeDto::All => (DiagScope::All, None),
        DiagScopeDto::Game { game } => {
            // A game's bundle names a library game: refused before a job exists.
            crate::services::library::game_get(s, game.clone()).await?;
            (DiagScope::Game { game: game.clone() }, Some(game))
        }
    };
    let label = match &game {
        Some(g) => format!("diagnostics bundle for {g}"),
        None => "diagnostics bundle".to_owned(),
    };
    let ds = detached(s);
    let kind = JobKind::BuildDiagBundle(scope);
    let label = crate::services::jobs::titles::label(&s.root.data, &kind, label);
    let job = s.jobs.start(&kind, label, move |cx| {
        let (ds, game) = (ds.clone(), game.clone());
        async move { build(&ds, game, &cx).await }
    });
    Ok(JobIdDto { job })
}

/// The doctor report as `key=value` lines, as `wintomac doctor` prints them.
pub(crate) fn doctor_text(d: &DoctorReport) -> String {
    let mut t = format!(
        "ok={}\ninstalled={}\nleaks={}\nstaging_leftovers={}\n",
        d.ok(),
        d.installed,
        d.leaks.len(),
        d.staging_leftovers
    );
    for (k, v) in [
        ("shim_registrations", d.shim_registrations),
        ("stale_shim_registrations", d.stale_shim_registrations),
    ] {
        if let Some(v) = v {
            t.push_str(&format!("{k}={v}\n"));
        }
    }
    for (i, c) in d.checks.iter().enumerate() {
        t.push_str(&format!(
            "check[{i}].id={}\ncheck[{i}].status={}\ncheck[{i}].message={}\n",
            c.id,
            c.status.key(),
            c.cli_text().replace('\n', " ")
        ));
    }
    for (i, l) in d.leaks.iter().enumerate() {
        t.push_str(&format!(
            "leak[{i}].pid={}\nleak[{i}].command={}\n",
            l.pid, l.command
        ));
    }
    t
}

/// `<game or exe>: <outcome>` of a session dir, from its `outcome.json` and `plan.json`.
fn session_line(dir: &std::path::Path) -> Option<String> {
    let read = |n: &str| {
        std::fs::read_to_string(dir.join(n))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    };
    let plan = read("plan.json")?;
    let what = plan
        .get("game")
        .and_then(|g| g.as_str())
        .map(str::to_owned)
        .or_else(|| {
            dir.parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
        })?;
    let outcome = read("outcome.json")
        .and_then(|o| o.get("outcome").and_then(|v| v.as_str()).map(str::to_owned))
        .unwrap_or_else(|| "no outcome recorded".into());
    Some(format!("{what}: {outcome}"))
}

async fn build(s: &Services, game: Option<GameId>, cx: &JobCx) -> Result<JobResult, CoreError> {
    cx.progress.step(1, 3, "doctor");
    let report = doctor(s, DoctorOptions::default()).await?;
    if cx.cancel.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    cx.progress.step(2, 3, "collect");
    let persona = crate::services::steam::steam_status(s)
        .await
        .ok()
        .and_then(|st| st.persona);
    let data = s.root.data.clone();
    let logs = s.root.logs.clone();
    let doctor = doctor_text(&report);
    let problems: Vec<String> = report
        .checks
        .iter()
        .filter(|c| c.status != CheckStatus::Ok)
        .map(|c| format!("{} ({}): {}", c.id, c.status.key(), c.message))
        .collect();
    let game_key = game.as_ref().map(ToString::to_string);
    let account_file = store_paths(s).steam().join("account.json");
    let planned = tokio::task::spawn_blocking(move || {
        let mut secrets = secrets_of(&account_file);
        secrets.personas.extend(persona);
        let sessions = bundle::recent_sessions(&logs, game_key.as_deref(), bundle::SESSIONS);
        let lines: Vec<String> = sessions.iter().filter_map(|d| session_line(d)).collect();
        let sources = Sources {
            doctor,
            data,
            logs,
            sessions,
        };
        let entries = bundle::plan(&sources);
        let macos = {
            use wtm_diag::probe::Probe as _;
            wtm_diag::probe::SystemProbe
                .macos()
                .map(|m| format!("{} ({})", m.version, m.build))
                .unwrap_or_else(|_| "unknown".into())
        };
        (secrets, entries, lines, macos)
    })
    .await
    .map_err(|e| CoreError::internal(format!("bundle task: {e}")))?;
    let (secrets, entries, sessions, macos) = planned;
    let stamp = wtm_diag::timefmt::file_stamp(wtm_diag::timefmt::now_ms());
    let dir = store_paths(s).diag_bundles();
    let zip = dir.join(format!("{stamp}.zip"));
    if let Some(space) = &cx.space {
        let at =
            UnixPath::new(&s.root.data).map_err(|e| CoreError::invalid_input(e.to_string()))?;
        // The zip is at most the entries' size; the ISSUE.md is small.
        let estimate = Bytes(bundle::estimate(&entries).saturating_mul(2));
        space
            .preflight_at(&at, estimate)
            .await
            .map_err(|sh| CoreError::no_space(sh.required, sh.available))?;
    }
    if cx.cancel.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    cx.progress.step(3, 3, "write");
    let issue = bundle::issue(
        &IssueFacts {
            wintomac_version: crate::VERSION.to_owned(),
            macos,
            problems,
            sessions,
            game: game.as_ref().map(ToString::to_string),
        },
        &format!("{stamp}.zip"),
    );
    let written = tokio::task::spawn_blocking(move || {
        let r = Redactor::new(&secrets);
        bundle::write(&zip, &entries, &r, &issue)
    })
    .await
    .map_err(|e| CoreError::internal(format!("bundle task: {e}")))?
    .map_err(|e| CoreError::internal(format!("diagnostics bundle: {e}")))?;
    tracing::info!(
        bundle = %written.zip.display(),
        size = written.size,
        entries = written.names.len(),
        "diagnostics bundle written"
    );
    let path = |p: PathBuf| p.display().to_string();
    Ok(JobResult::DiagBundle(DiagBundleResult {
        bundle: path(written.zip),
        size: Bytes(written.size),
        issue_title: written.issue_title,
        issue: path(written.issue_path),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiring::{DataRoot, Seams};

    /// M4.5 polish item 2: Copy Diagnostics' text goes through the bundle's rules, so the home
    /// folder, the account name, the signed-in account's ids and persona and a token never
    /// reach the clipboard.
    #[tokio::test]
    async fn diag_redact_applies_the_bundles_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(tmp.path().join("data"));
        let home = std::env::var("HOME").unwrap();
        let user = home.rsplit('/').next().unwrap().to_owned();
        wtm_steam::auth::account::AccountRecord {
            schema: wtm_steam::auth::account::AccountRecord::SCHEMA,
            steam_id: wtm_model::SteamId::new("76561198099999902").unwrap(),
            persona: Some("OwlOfTheNight".into()),
            signed_in_at: 0,
        }
        .write(&store_paths(&s).steam().join("account.json"))
        .unwrap();
        let jwt =
            "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiI3NjU2MTE5ODA5OTk5OTkwMSJ9.c2lnbmF0dXJlc2lnbmF0dXJl";
        let text = format!(
            "kind: notFound\nmessage: no such file: {home}/Library/Application Support/x.dmg\n\
             detail: C:\\users\\{user}\\Documents /Users/someone-else/y 76561198099999902 \
             userdata/139734174 OwlOfTheNight refresh_token={jwt}"
        );
        let out = diag_redact(&s, text).await.unwrap();
        assert!(
            out.contains("no such file: ~/Library/Application Support/x.dmg"),
            "{out}"
        );
        for secret in [
            home.as_str(),
            "/Users/someone-else",
            "76561198099999902",
            "139734174",
            "OwlOfTheNight",
            "eyJhbGciOiJFZERTQSJ9",
        ] {
            assert!(!out.contains(secret), "{secret:?} in {out}");
        }
        assert!(out.starts_with("kind: notFound\nmessage: "), "{out}");
    }

    /// Exit criterion 5 through the core: a bundle of a root whose logs carry this Mac's home and
    /// account name, a SteamID and a token holds none of them, and holds no Steam file.
    #[tokio::test]
    async fn diag_bundle_job_writes_a_redacted_zip_and_its_issue() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(tmp.path().join("data"));
        let home = std::env::var("HOME").unwrap();
        let user = home.rsplit('/').next().unwrap().to_owned();
        let sess = s.root.logs.join("sessions/hello64/20261109T210000.000Z");
        std::fs::create_dir_all(&sess).unwrap();
        let jwt =
            "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiI3NjU2MTE5ODA5OTk5OTkwMSJ9.c2lnbmF0dXJlc2lnbmF0dXJl";
        std::fs::write(
            sess.join("plan.json"),
            format!("{{\"game\":\"local:x\",\"env\":\"{home}/Library\"}}"),
        )
        .unwrap();
        std::fs::write(sess.join("outcome.json"), "{\"outcome\":\"crashed\"}").unwrap();
        // The signed-in account (wintomac's own record): its SteamID64 76561198099999902 is
        // account id 139734174; a log names it in a Steam path and alone.
        wtm_steam::auth::account::AccountRecord {
            schema: wtm_steam::auth::account::AccountRecord::SCHEMA,
            steam_id: wtm_model::SteamId::new("76561198099999902").unwrap(),
            persona: Some("OwlOfTheNight".into()),
            signed_in_at: 0,
        }
        .write(&store_paths(&s).steam().join("account.json"))
        .unwrap();
        std::fs::write(
            sess.join("wine.log"),
            format!(
                "{home}/x C:\\users\\{user}\\y 76561198099999901 refresh {jwt}\n\
                 Steam/userdata/139734174/config, account 139734174, OwlOfTheNight\n"
            ),
        )
        .unwrap();
        std::fs::write(sess.join("loginusers.vdf"), "\"AccountName\" \"secret\"").unwrap();
        let job = diag_bundle(&s, DiagScopeDto::All).await.unwrap();
        let done = s.jobs.wait(job.job).await.unwrap();
        let JobResult::DiagBundle(r) = done.result else {
            panic!("{:?}", done.result)
        };
        assert!(r.bundle.ends_with(".zip"), "{r:?}");
        assert!(
            r.bundle
                .starts_with(&s.root.data.join("diag/bundles").display().to_string())
        );
        assert!(r.issue.ends_with("-ISSUE.md"), "{r:?}");
        assert!(r.size.0 > 0);
        assert!(
            r.issue_title.contains("local:x: crashed"),
            "{}",
            r.issue_title
        );
        let entries = wtm_diag::bundle::read_entries(std::path::Path::new(&r.bundle)).unwrap();
        let mut names = Vec::new();
        for (name, text) in entries {
            for secret in [
                home.as_str(),
                "76561198099999901",
                "eyJhbGciOiJFZERTQSJ9",
                "139734174",
                "OwlOfTheNight",
            ] {
                assert!(!text.contains(secret), "{secret} in {name}:\n{text}");
            }
            if user.len() >= 3 {
                assert!(
                    !text.contains(&format!("\\{user}\\")),
                    "{user} in {name}:\n{text}"
                );
            }
            names.push(name);
        }
        for want in ["ISSUE.md", "doctor.txt"] {
            assert!(names.iter().any(|n| n == want), "{want}: {names:?}");
        }
        assert!(
            names
                .iter()
                .any(|n| n.ends_with("hello64/20261109T210000.000Z/wine.log"))
        );
        assert!(names.iter().all(|n| !n.ends_with(".vdf")), "{names:?}");
        let issue = std::fs::read_to_string(&r.issue).unwrap();
        assert!(issue.contains("local:x: crashed"), "{issue}");
        assert!(!issue.contains(&home), "{issue}");
    }

    /// A game's bundle names a library game.
    #[tokio::test]
    async fn diag_bundle_of_an_unknown_game_is_refused_before_a_job() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(tmp.path().join("data"));
        let e = diag_bundle(
            &s,
            DiagScopeDto::Game {
                game: GameId::steam(1),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
        assert!(s.jobs.snapshot().is_empty());
    }

    #[test]
    fn doctor_text_has_the_cli_keys() {
        let d = DoctorReport {
            checks: vec![crate::api::DoctorCheck {
                id: "rosetta".into(),
                status: CheckStatus::Fail,
                message: "missing\nnow".into(),
                hint: None,
            }],
            installed: 2,
            leaks: Vec::new(),
            staging_leftovers: 0,
            reindexed: None,
            killed: None,
            shim_registrations: Some(3),
            stale_shim_registrations: Some(1),
        };
        let t = doctor_text(&d);
        assert!(t.starts_with("ok=false\ninstalled=2\nleaks=0\n"), "{t}");
        assert!(
            t.contains("shim_registrations=3\nstale_shim_registrations=1\n"),
            "{t}"
        );
        assert!(t.contains("check[0].message=missing now\n"), "{t}");
    }
}
