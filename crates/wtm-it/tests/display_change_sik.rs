//! fix/m45-display-change on real Wine (Sikarugir 11.0_1), through the product composer
//! (`Core::run`, the code path of `jmac run --exe`): a launch never starts on a wineserver that
//! lived across a change of the macOS main display (ARCHITECTURE §7.2 "Displays").
//!
//! A case cannot unplug a monitor, so the supervisor reads its display topology from a seam
//! (`wtm_supervisor::displays::SetDisplays`), seeded with the Mac's real one; "the change" is
//! that seam naming another main display. What is real: the wineserver, the prefix, the journal,
//! the per-server record on disk, and the composer's step that ends the stale server and lets
//! the launch start a new one. That a new server is what repairs Wine's display state was
//! measured apart (the reproduction of 2026-11-29, E1 and E2: a virtual main display removed
//! under a live server, then a fresh server in the same prefix).
//!
//! The program is `crashtest.exe`: no window, a few seconds. No Steam client, no fullscreen.
#![cfg(feature = "wine-it")]

mod launch_support;

use launch_support::*;
use std::sync::Arc;
use std::time::Duration;
use wintomac_core::api::{PlanTarget, RunReport, RunRequest};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_it::CaseOptions;
use wtm_model::*;
use wtm_supervisor::displays::{DisplaySource, ServerDisplayRecords, SetDisplays, SystemDisplays};
use wtm_supervisor::journal::SessionJournal;
use wtm_testkit::fixtures;

async fn run(core: &Core, exe: &std::path::Path) -> RunReport {
    let s = core
        .run(RunRequest {
            target: PlanTarget::Exe(exe.display().to_string()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(30),
            args: Vec::new(),
        })
        .await
        .unwrap_or_else(|e| panic!("run {}: {e:?}", exe.display()));
    tokio::time::timeout(Duration::from_secs(90), core.session_wait(s.session))
        .await
        .expect("the session ended in time")
        .expect("session_wait")
}

fn served_by(sup: &wtm_supervisor::Supervisor, r: &RunReport) -> ProcRef {
    sup.journal()
        .get(&r.session)
        .unwrap()
        .unwrap()
        .wineserver
        .expect("the session's wineserver")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_change_a_launch_after_a_change_runs_on_a_new_wineserver_sik() {
    let mut case = start_case!(
        "display_change_a_launch_after_a_change_runs_on_a_new_wineserver_sik",
        CaseOptions::default()
    );
    let w = sik(&case).await;
    let crashtest = match wtm_it::testapp("crashtest.exe") {
        Ok(p) => p,
        Err(e) => panic!("{e} (run `cargo xtask testapps`)"),
    };
    let data = case.dir().join("data");

    // The runtime and its requirements at their canonical roots (as `launch_composer_sik`).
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

    // The displays as they are (the built-in panel alone on a headless-safe default), through
    // the seam the case changes later.
    let real: Vec<u32> = SystemDisplays.topology().map_or(vec![1], |t| t.ids());
    let displays = Arc::new(SetDisplays::new(&real));
    let source: Arc<dyn DisplaySource> = displays.clone();
    let sup = w.supervisor_with_displays(&case, case.dir(), Some(source));
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );
    let records = ServerDisplayRecords::at_data_root(&data);

    // The first run makes and attaches `s-exe-<rt8>`.
    let first = run(&core, &crashtest).await;
    let prefix = PrefixId::new(format!("s-exe-{}", rt.spec.artifact.sha8())).unwrap();
    let p = wtm_prefix::layout::load(&data.join("prefixes").join(prefix.as_str()))
        .unwrap_or_else(|e| panic!("s-exe: {e:?}"));
    case.wine_prefix(&p, &rt, &w.session);

    // Control: a warm server under the same displays serves the next launch.
    sup.ensure_server(&prefix, Linger::WARM).await.unwrap();
    let kept = sup.server(&prefix).expect("the warm server");
    let record = records.get(&prefix, kept).expect("its display record");
    assert_eq!(record.at_start.map(|t| t.ids()), Some(real.clone()));
    let same = run(&core, &crashtest).await;
    let same_server = served_by(&sup, &same);

    // The change: another display is the main one now (as after unplugging the external
    // monitor a server started under). The next launch ends the warm server and starts its own.
    sup.ensure_server(&prefix, Linger::WARM).await.unwrap();
    let stale = sup.server(&prefix).expect("the second warm server");
    let mut changed = vec![0x7fff_0001];
    changed.extend(&real);
    displays.set(&changed);
    assert_eq!(
        PrefixProcesses::server_displays(&sup, &prefix)
            .await
            .unwrap(),
        ServerDisplayState::Serving(ServerDisplays {
            server: stale,
            since_start: DisplaysSinceStart::Changed,
            in_use: false,
            steam_client: false,
        }),
        "an idle warm prefix: Wine's own system processes are not a program in it"
    );
    let after = run(&core, &crashtest).await;
    let new_server = served_by(&sup, &after);
    let stale_gone = !matches!(
        wtm_supervisor::os::Os::process(&wtm_supervisor::os::SystemOs, stale.pid),
        Ok(Some(i)) if !i.zombie && wtm_supervisor::os::same_start(i.start_time, stale.start_time)
    );
    let new_record = records.get(&prefix, new_server);
    eprintln!(
        "first={} same={} after={} warm={} same_server={} stale={} new_server={} stale_gone={stale_gone}",
        first.outcome.key(),
        same.outcome.key(),
        after.outcome.key(),
        kept.pid,
        same_server.pid,
        stale.pid,
        new_server.pid,
    );
    // The composer's shim (a product bundle id under the case's data root) is unregistered and
    // deleted before the case directory goes.
    let writer = wtm_shim::ShimWriter::new(data.join("shims"));
    let shim = data.join(format!("shims/crashtest-{}.app", rt.spec.artifact.sha8()));
    finish_after(case, &sup, &w.rt, || {
        if let Err(e) = writer.remove(&shim) {
            eprintln!("removing {}: {e}", shim.display());
        }
    })
    .await;

    for r in [&first, &same, &after] {
        assert!(
            matches!(r.outcome, Outcome::Crash { .. }),
            "{:?}",
            r.outcome
        );
    }
    assert_eq!(
        same_server, kept,
        "nothing changed: the warm server is used"
    );
    assert_ne!(new_server.pid, stale.pid, "a new server after the change");
    assert!(stale_gone, "the stale server was ended");
    assert_eq!(
        new_record.and_then(|r| r.at_start).and_then(|t| t.main()),
        Some(0x7fff_0001),
        "the new server's baseline is the displays as they are now"
    );
}
