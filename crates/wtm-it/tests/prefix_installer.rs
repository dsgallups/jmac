//! WP-4.7 real-Wine case (T3, MILESTONES WP-4.7; kickoff §8 Q3): `game install-from` through the
//! product.
//!
//! ```sh
//! cargo xtask it -- -E 'test(=prefix_installer_flow)'
//! ```
//!
//! **`prefix_installer_flow`** installs WP-4.4a's `fakesetup.exe` (an Inno-style fake installer
//! with Inno's setup ID and its own payload, `fakegame.exe`: `/VERYSILENT /SUPPRESSMSGBOXES
//! /NORESTART /SP- /DIR=<dir>` writes `<dir>\FakeGame.exe`, `unins000.exe` and the
//! `WintomacFakeGame_is1` uninstall key) with `Core::game_run_installer`, on the onboarding
//! runtime, windowless, then asserts: the installer kind is `inno`; the exe is
//! `<install folder>/Game/FakeGame.exe` (the product gives every installer `/DIR=D:\Game`, never
//! the drive's root, which real Inno installers refuse: finding W of 2026-11-22); the game's prefix
//! maps `d:` to the install folder and has no `i:` and no `z:`; the case leaks nothing; and the
//! installed program then launches from the library (`Core::run`, a journaled leader, no crash and
//! no hang) and reports itself as `module=D:\Game\FakeGame.exe` and `PASS fakegame` in the
//! session's log. It prints one line for the orchestrator:
//! `installer_flow: kind=… exe=… prefix=… letters=… outcome=… module=…`.
//!
//! It needs `testapps/bin/fakesetup.exe` (WP-4.4a; `cargo xtask testapps`), so it runs after
//! WP-4.4a merges. Without it the case is skipped (and fails unless skips are allowed).
#![cfg(feature = "wine-it")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wintomac_core::api::{InstallerKind, InstallerOptions, JobResult, PlanTarget, RunRequest};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_prefix::layout;
use wtm_runtime::{ArtifactTrees as _, StoreTrees};
use wtm_supervisor::{DevLockPolicy, SessionJournal as _, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

const SIK: &str = "runtime/sikarugir-11.0_1";

fn catalog() -> Catalog {
    wtm_catalog::compiled().unwrap().catalog().clone()
}

/// WP-1.2's suite store under `$DEV` (shared with `prefix_wine.rs` and `prefix_scoped.rs`).
fn cache_data(d: &DevArtifacts) -> PathBuf {
    d.dev_dir().join("it/cache/wp12")
}

fn committed(d: &DevArtifacts, a: &ArtifactRef) -> Option<PathBuf> {
    [d.dev_dir().join("home"), cache_data(d)]
        .iter()
        .find_map(|data| StoreTrees::new(data).root(a))
        .map(|p| p.as_path().to_path_buf())
}

/// Installs what no store under `$DEV` has into the suite store, from `$DEV/downloads` (adopt:
/// no download).
async fn ensure_installed(d: &DevArtifacts, ids: &[ArtifactId]) -> Result<(), String> {
    let c = catalog();
    let own = cache_data(d);
    for id in ids {
        let a = c
            .artifact_ref(id)
            .ok_or_else(|| format!("{id} is not in the catalog"))?;
        if committed(d, &a).is_some() {
            continue;
        }
        let spec = InstallSpec::from_catalog(&c, id).ok_or_else(|| format!("{id}: no spec"))?;
        let store =
            wtm_store::Store::open(wtm_store::Paths::custom(&own)).map_err(|e| e.to_string())?;
        let inst = Installer::new(
            Arc::new(store),
            Fetcher::new(FetchOptions::default()).map_err(|e| e.to_string())?,
        );
        let archive = d.archive(id).map_err(|e| format!("{id}: {e}"))?;
        let mut req = InstallRequest::new(&spec);
        req.adopt = Some(&archive);
        inst.install(req, &JobCx::detached())
            .await
            .map_err(|e| format!("install {id}: {e:?}"))?;
    }
    Ok(())
}

fn start(name: &str) -> Option<WineCase> {
    match WineCase::start(name, CaseOptions::default()) {
        Ok(c) => Some(c),
        Err(CaseError::Skip(why)) => {
            wtm_it::skipped(&why);
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn session() -> UserSession {
    fixtures::current_session().unwrap()
}

/// The case's product data root: the onboarding set linked in from the store under `$DEV`.
fn product_data(case: &mut WineCase, d: &DevArtifacts) -> PathBuf {
    let c = catalog();
    let data = case.dir().join("data");
    for id in c.onboarding_set() {
        let a = c.artifact_ref(&id).unwrap();
        let tree = committed(d, &a).unwrap_or_else(|| panic!("{id} is installed"));
        let at = fixtures::artifact_root(&data, &a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if a.id.kind() == ArtifactKind::Runtime {
            case.sweep_runtime(&tree);
        }
        std::os::unix::fs::symlink(&tree, &at).unwrap();
    }
    data
}

fn supervisor_on(case: &WineCase, data: &Path) -> Supervisor {
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    Supervisor::new(
        SupervisorConfig::new(
            session(),
            data,
            &case.dir().join("logs"),
            catalog().signatures.clone(),
        )
        .with_lock(lock),
    )
}

fn product_core(data: &Path, sup: &Supervisor) -> Core {
    Core::new(
        CoreConfig::at(data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    )
}

fn letters(pfx: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.len() == 2 && n.ends_with(':'))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Removes the per-game shims the product registered under `data/shims` (LaunchServices).
fn remove_shims(data: &Path) {
    let shims = data.join("shims");
    let writer = wtm_shim::ShimWriter::new(&shims);
    if let Ok(rd) = std::fs::read_dir(&shims) {
        for b in rd.flatten() {
            if b.path().extension().is_some_and(|e| e == "app") {
                let _ = writer.remove(&b.path());
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_installer_flow() {
    let setup = match wtm_it::testapp("fakesetup.exe") {
        Ok(p) => p,
        Err(CaseError::Skip(why)) => {
            wtm_it::skipped(&format!("{why}; WP-4.4a builds it"));
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let d = DevArtifacts::from_env(catalog()).unwrap();
    ensure_installed(&d, &catalog().onboarding_set())
        .await
        .unwrap();
    let Some(mut case) = start("prefix_installer_flow") else {
        return;
    };
    let data = product_data(&mut case, &d);
    let sup = supervisor_on(&case, &data);
    let core = product_core(&data, &sup);
    // The installer's own folder (`i:` for the job): fakesetup carries its payload itself.
    let downloads = case.dir().join("Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let file = downloads.join("setup_fake_game_1.0_(1).exe");
    std::fs::copy(&setup, &file).unwrap();

    let job = core
        .game_run_installer(file.display().to_string(), InstallerOptions::default())
        .await
        .unwrap_or_else(|e| panic!("install-from: {e:?}"));
    let done = tokio::time::timeout(Duration::from_secs(600), core.job_wait(job.job))
        .await
        .expect("the install ended in time");
    let installed = match done {
        Ok(d) => match d.result {
            JobResult::GameInstalled(r) => Ok(r),
            other => Err(format!("{other:?}")),
        },
        Err(e) => Err(format!("{e:?}")),
    };
    let (kind, exe, prefix, game, pfx_letters, root) = match &installed {
        Ok(r) => {
            let dir = layout::prefix_dir(&data, &r.prefix);
            let root = data.join("library").join(
                r.prefix
                    .as_str()
                    .strip_prefix("g-")
                    .and_then(|s| s.rsplit_once('-'))
                    .map(|(s, _)| s.to_owned())
                    .unwrap_or_default(),
            );
            (
                Some(r.installer_kind),
                Some(r.exe.as_path().to_path_buf()),
                Some(r.prefix.clone()),
                Some(r.game.id.clone()),
                letters(&dir.join(layout::PFX)),
                root,
            )
        }
        Err(_) => (None, None, None, None, Vec::new(), PathBuf::new()),
    };
    if let Some(p) = &prefix
        && let Ok(ip) = layout::load(&layout::prefix_dir(&data, p))
    {
        let rt = fixtures::installed_runtime(&catalog(), SIK, &|r| {
            Some(fixtures::artifact_root(&data, r))
        })
        .unwrap();
        case.wine_prefix(&ip, &rt, &session());
    }
    let d_target = prefix.as_ref().and_then(|p| {
        std::fs::read_link(layout::prefix_dir(&data, p).join("pfx/dosdevices/d:")).ok()
    });
    // The installed program launches from the library.
    let mut outcome = None;
    let mut module = None;
    let mut passed = false;
    if let Some(g) = &game {
        let started = core
            .run(RunRequest {
                target: PlanTarget::Game(g.clone()),
                prefix: None,
                renderer: None,
                diagnostics: false,
                timeout_s: Some(30),
                args: Vec::new(),
            })
            .await;
        if let Ok(s) = started {
            let report = tokio::time::timeout(
                Duration::from_secs(120),
                core.session_wait(s.session.clone()),
            )
            .await
            .ok()
            .and_then(Result::ok);
            if let Some(r) = &report {
                let rec = sup.journal().get(&r.session).ok().flatten();
                if let Some(l) = rec.as_ref().and_then(|r| r.leader) {
                    case.record_pid(u32::try_from(l.pid).unwrap_or(0));
                }
                // fakegame's own report: the exe the library started, as Windows names it.
                if let Some(rec) = &rec {
                    let log = std::fs::read_to_string(rec.log.as_path()).unwrap_or_default();
                    module = log
                        .lines()
                        .find_map(|l| l.trim().strip_prefix("module="))
                        .map(str::to_owned);
                    passed = log.lines().any(|l| l.trim() == "PASS fakegame");
                }
                outcome = Some((r.outcome.clone(), rec.and_then(|r| r.leader).is_some()));
            }
        }
    }
    eprintln!(
        "installer_flow: kind={} exe={} prefix={} letters={} outcome={:?} module={} pass={passed}",
        kind.map_or("-", InstallerKind::key),
        exe.as_ref().map_or("-".into(), |p| p.display().to_string()),
        prefix.as_ref().map_or("-", PrefixId::as_str),
        pfx_letters.join(","),
        outcome,
        module.as_deref().unwrap_or("-")
    );
    remove_shims(&data);
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    let finished = case.finish();

    let r = installed.unwrap_or_else(|e| panic!("the install failed: {e}"));
    assert_eq!(
        r.installer_kind,
        InstallerKind::Inno,
        "fakesetup.exe must carry Inno's name (contract-changes WP-4.7's request to WP-4.4a)"
    );
    assert!(
        r.exe.as_path().starts_with(&root),
        "{} is inside {}",
        r.exe,
        root.display()
    );
    assert_eq!(
        r.exe.as_path(),
        root.join("Game/FakeGame.exe"),
        "the uninstall key's DisplayIcon names fakesetup's payload, in D:\\Game"
    );
    assert_eq!(
        d_target.as_deref(),
        Some(root.as_path()),
        "d: is the install folder"
    );
    assert!(pfx_letters.contains(&"c:".to_owned()), "{pfx_letters:?}");
    assert!(
        !pfx_letters.contains(&"i:".to_owned()),
        "i: went: {pfx_letters:?}"
    );
    assert!(
        !pfx_letters.contains(&"z:".to_owned()),
        "Scoped: {pfx_letters:?}"
    );
    assert!(report.is_clean(), "{report:?}");
    let swept = finished.unwrap_or_else(|e| panic!("{e}"));
    assert!(swept.sweep.is_clean(), "zero leaks: {:?}", swept.sweep);
    let (o, leader) = outcome.expect("the installed game ran from the library");
    assert!(leader, "the launch journaled a leader");
    assert!(
        !matches!(o, Outcome::Crash { .. } | Outcome::Hung),
        "the installed program launched: {o:?}"
    );
    assert!(
        module
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("D:\\Game\\FakeGame.exe")),
        "the library started the installed exe from d:: {module:?}"
    );
    assert!(passed, "fakegame reported PASS");
}
