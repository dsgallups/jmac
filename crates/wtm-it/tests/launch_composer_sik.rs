//! WP-1.5 T3 through the product composer: `Core::run` then `Core::session_wait`, the code path of
//! `wintomac run --exe … --timeout S` (`crates/wintomac-cli/src/cmd/run.rs`), on Sikarugir 11.0_1.
//! It is the in-process form of the CLI gates of MILESTONES WP-1.5, on a scratch data root (the
//! CLI itself runs them on the plain build: the supervisor is wired in `CoreConfig::product`,
//! and step 3 makes `s-exe-<rt8>`):
//!
//! - **Core's wiring** (contract-changes "WP-1.5" item 1, now `CoreConfig::product`) is injected
//!   the same way: one `Supervisor` in both `Seams::prefix_processes` and `Seams::launch_driver`
//!   (the case's own, with its lock and log dirs);
//! - **WP-1.1's part** (the runtime at its canonical store root, §5) is a symlink to a committed
//!   store tree (its `receipt.toml` names the build; [`committed_tree`]), so the library's
//!   planner, the composer and the prefix service, which reads runtimes through receipts, find it
//!   where the store puts it;
//! - **WP-1.2's part** is the product's: the first run's step 3 (`prefix::ensure_for_launch`)
//!   builds the runtime's template in the case's data root (on that committed tree, so Wine never
//!   updates the prefix at its first start), creates the shared scratch prefix `s-exe-<rt8>` from
//!   it (Scoped, `d:` → the program's directory) and attaches it.
//!
//! Everything else is the product's: `wtm_shim::ensure` (a product bundle id
//! `…wintomac.lib.<slug>` under the case's data root, unregistered when the case ends), the
//! planner through the library service, the shim's pre-warm through the PrefixHost, the
//! supervisor's launch, watcher, classifier and drain, and the outcome through the journal.
#![cfg(feature = "wine-it")]

mod launch_support;

use launch_support::*;
use std::sync::Arc;
use std::time::Duration;
use wintomac_core::api::{PlanTarget, RunReport, RunRequest};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_it::CaseOptions;
use wtm_model::*;
use wtm_supervisor::journal::SessionJournal;
use wtm_testkit::fixtures;

/// What `wintomac run` prints for a finished session (`print_outcome`), for the case log.
fn keys(r: &RunReport) -> String {
    let mut s = format!("outcome={}", r.outcome.key());
    match &r.outcome {
        Outcome::CleanExit { code } => s.push_str(&format!(" exit_code={code}")),
        Outcome::Crash { code, signature } => {
            s.push_str(&format!(" exit_code={code}"));
            if let Some(sig) = signature {
                s.push_str(&format!(" signature={sig}"));
            }
        }
        _ => {}
    }
    format!(
        "{s} focus={} game_mode={} elapsed_ms={} spawn_ms={}",
        r.focus.key(),
        r.game_mode.key(),
        r.elapsed.0,
        r.spawn.0
    )
}

async fn run(core: &Core, exe: &std::path::Path, timeout_s: u32) -> RunReport {
    let s = core
        .run(RunRequest {
            target: PlanTarget::Exe(exe.display().to_string()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(timeout_s),
            args: Vec::new(),
        })
        .await
        .unwrap_or_else(|e| panic!("run {}: {e:?}", exe.display()));
    tokio::time::timeout(
        Duration::from_secs(u64::from(timeout_s) + 60),
        core.session_wait(s.session),
    )
    .await
    .expect("the session ended in time")
    .expect("session_wait")
}

/// The composer registers product bundle ids (`…wintomac.lib.crashtest`, `.nowindow`) under the
/// case's data root and unregisters them when the case ends. A run that was killed first leaves
/// them registered at `$DEV/it/<run>/<this case>/data/shims/`; those are unregistered (and
/// deleted) here, before this run registers its own.
fn unregister_leftovers(case: &wtm_it::WineCase) {
    let Some(it) = case.dir().parent().and_then(std::path::Path::parent) else {
        return;
    };
    let Ok(runs) = std::fs::read_dir(it) else {
        return;
    };
    for run in runs.flatten() {
        let shims = run.path().join(case.name()).join("data/shims");
        if shims.starts_with(case.dir()) {
            continue;
        }
        let Ok(bundles) = std::fs::read_dir(&shims) else {
            continue;
        };
        let writer = wtm_shim::ShimWriter::new(&shims);
        for b in bundles.flatten() {
            let path = b.path();
            if path.extension().is_some_and(|e| e == "app") {
                match writer.remove(&path) {
                    Ok(()) => eprintln!("unregistered a leftover {}", path.display()),
                    Err(e) => eprintln!("leftover {}: {e}", path.display()),
                }
            }
        }
    }
}

/// `run --exe crashtest.exe --timeout 30` → `outcome=crash` within T8's 4 s, and
/// `run --exe nowindow.exe --timeout 90` → `outcome=no_window`, through the composer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_run_exe_through_the_composer_sik() {
    let mut case = start_case!(
        "launch_run_exe_through_the_composer_sik",
        CaseOptions::default()
    );
    unregister_leftovers(&case);
    let w = sik(&case).await;
    let crashtest = match wtm_it::testapp("crashtest.exe") {
        Ok(p) => p,
        Err(e) => panic!("{e} (run `cargo xtask testapps`)"),
    };
    let nowindow = wtm_it::testapp("nowindow.exe").unwrap();
    let bin = crashtest.parent().unwrap().to_path_buf();
    let data = case.dir().join("data");

    // WP-1.1's part: the runtime and its requirements at their canonical roots, committed.
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let mut refs = vec![w.rt.spec.artifact.clone()];
    for r in &w.rt.spec.requires {
        refs.push(catalog.artifact_ref(&r.artifact).unwrap());
    }
    for a in &refs {
        let at = fixtures::artifact_root(&data, a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        let tree = committed_tree(&w.dev, a);
        case.sweep_runtime(&tree);
        std::os::unix::fs::symlink(&tree, &at).unwrap();
    }
    let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
        Some(fixtures::artifact_root(&data, r))
    })
    .unwrap();

    // Core's wiring (contract-changes "WP-1.5" item 1).
    let sup = w.supervisor(&case, case.dir());
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );

    let crash = run(&core, &crashtest, 30).await;
    eprintln!("run --exe crashtest.exe --timeout 30: {}", keys(&crash));
    let nw = run(&core, &nowindow, 90).await;
    eprintln!("run --exe nowindow.exe --timeout 90: {}", keys(&nw));
    for r in [&crash, &nw] {
        if let Some(rec) = sup.journal().get(&r.session).ok().flatten()
            && let Some(l) = rec.leader
        {
            case.record_pid(u32::try_from(l.pid).unwrap_or(0));
        }
    }

    // The composer's shims: one product bundle per program, pre-warmed once.
    let rt8 = rt.spec.artifact.sha8();
    let writer = wtm_shim::ShimWriter::new(data.join("shims"));
    let mut shims = Vec::new();
    for slug in ["crashtest", "nowindow"] {
        let bundle = data.join(format!("shims/{slug}-{rt8}.app"));
        assert!(bundle.join("Contents/Info.plist").is_file(), "{slug}");
        let note =
            std::fs::read_to_string(data.join(format!("logs/shims/prewarm-{slug}-{rt8}.log")))
                .unwrap_or_default();
        eprintln!(
            "{slug} pre-warm: {}",
            note.lines().last().unwrap_or("(none)")
        );
        shims.push(bundle);
    }

    // Step 3 made `s-exe-<rt8>` from the template it built: `d:` → the test apps, no `z:`.
    let p = wtm_prefix::layout::load(
        &data
            .join("prefixes")
            .join(format!("s-exe-{}", rt.spec.artifact.sha8())),
    )
    .unwrap_or_else(|e| panic!("s-exe: {e:?}"));
    case.wine_prefix(&p, &rt, &w.session);
    assert_eq!(
        p.meta.template,
        wtm_runtime::template::template_id(&rt.spec.artifact)
    );
    let dosdevices = p.pfx.as_path().join("dosdevices");
    assert_eq!(std::fs::read_link(dosdevices.join("d:")).unwrap(), bin);
    assert!(std::fs::symlink_metadata(dosdevices.join("z:")).is_err());

    let crash_ok = matches!(crash.outcome, Outcome::Crash { .. });
    let t8 = crash.elapsed.0 <= 4000;
    let nw_ok = nw.outcome == Outcome::NoWindow;
    // The shims are unregistered and deleted before the case directory goes.
    finish_after(case, &sup, &w.rt, || {
        for b in &shims {
            if let Err(e) = writer.remove(b) {
                eprintln!("removing {}: {e}", b.display());
            }
        }
    })
    .await;
    assert!(crash_ok, "crashtest: {}", keys(&crash));
    assert!(t8, "T8: {}", keys(&crash));
    assert!(nw_ok, "nowindow: {}", keys(&nw));
}
