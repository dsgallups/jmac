//! Real-Wine smoke test of `DevArtifacts` and `DirectWineExec` on Sikarugir 11.0_1 (MILESTONES
//! WP-0.4 tasks 4 and 5). Console programs only (no window, no GPU): the template's
//! `wineboot -i`, `hello64.exe`, `nowindow.exe` killed at a deadline, `crashtest.exe` exiting
//! (WineDbg disabled), a spawned process with a log-line probe, `reg import` and the Registry
//! probe, then `drain()` and the leak sweep.
//!
//! Both tests are `#[ignore]`d, so a normal run lists them as skipped rather than passed. Run
//! explicitly, each asserts its gate and fails if it is missing:
//!
//! ```sh
//! WTM_TESTKIT_REAL_WINE=1 cargo xtask with-lock wine --timeout 900 -- \
//!   cargo test -p wtm-testkit --test real_wine real_wine_sikarugir_smoke -- --ignored --nocapture
//! WTM_TESTKIT_REAL_DEV=1 cargo test -p wtm-testkit --test real_wine real_dev_trees -- --ignored
//! ```
//!
//! The Wine test takes the dev Wine lock like the product (`WINTOMAC_DEV_WINE_LOCK`), reuses the
//! extracted trees in `$DEV` (nothing is downloaded) and builds the template once under
//! `$DEV/it/cache/templates/`.

use std::time::Duration;
use wtm_model::*;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::leaks::{LeakSweep, is_live, wine_process_count};
use wtm_testkit::{DevArtifacts, DirectWineExec, fixtures, host};

/// Fails (instead of silently passing) when an explicitly run gated test lacks its gate.
fn require_gate(var: &str) {
    assert!(
        std::env::var(var).is_ok_and(|v| v == "1"),
        "set {var}=1 to run this test (see the module docs for the full command)"
    );
}

fn dos(s: &str) -> DosPath {
    DosPath::new(s).unwrap()
}

#[tokio::test]
#[ignore = "real Wine: WTM_TESTKIT_REAL_WINE=1 under `cargo xtask with-lock wine` (module docs)"]
async fn real_wine_sikarugir_smoke() {
    require_gate("WTM_TESTKIT_REAL_WINE");
    assert!(
        std::env::var_os("WINTOMAC_DEV_WINE_LOCK").is_some(),
        "WINTOMAC_DEV_WINE_LOCK must be set: real Wine runs only under the dev Wine lock"
    );
    let free = host::check_memory(host::MIN_FREE_PERCENT).unwrap();
    eprintln!("free memory: {free}%");
    let dev = DevArtifacts::from_env(fixtures::fixture_catalog())
        .unwrap()
        .verify_archives(true)
        .with_lock(LockPolicy::FromEnv);
    let sik: ArtifactId = fixtures::SIKARUGIR.parse().unwrap();
    let rt = dev.installed_runtime(&sik).unwrap();
    eprintln!("runtime root: {}", rt.root);
    let started = std::time::Instant::now();
    let template = dev.cached_template(&rt).await.unwrap();
    eprintln!("template: {} ({:?})", template.dir, started.elapsed());

    let run = dev.run_dir("testkit-real-wine").unwrap();
    let prefix = dev
        .clone_prefix(&template, &rt, &run.join("prefixes"), "smoke")
        .unwrap();
    let apps = prefix.pfx.as_path().join("drive_c/testapps");
    std::fs::create_dir_all(&apps).unwrap();
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testapps/bin");
    for app in ["hello64.exe", "nowindow.exe", "crashtest.exe"] {
        std::fs::copy(bin.join(app), apps.join(app))
            .unwrap_or_else(|e| panic!("{app}: {e} (run `cargo xtask testapps` first)"));
    }

    let exec = DirectWineExec::new(
        rt.clone(),
        fixtures::current_session().unwrap(),
        run.join("logs"),
    )
    .with_lock(LockPolicy::FromEnv);
    let handle = exec.register(prefix.clone()).unwrap();
    let exe = |name: &str, args: &[&str]| WineTool::Exe {
        program: dos(&format!("C:\\testapps\\{name}")),
        args: args.iter().map(|s| s.to_string()).collect(),
    };
    let read = |out: &ToolOutput| std::fs::read_to_string(out.log.as_path()).unwrap_or_default();

    // 1. hello64.exe passes.
    let out = exec
        .run_tool(&handle, exe("hello64.exe", &[]), Duration::from_secs(120))
        .await
        .unwrap();
    let log = read(&out);
    eprintln!(
        "hello64: code {} timed_out {} ({:?})",
        out.code, out.timed_out, out.elapsed
    );
    assert!(!out.timed_out && log.contains("PASS hello"), "{log}");
    assert!(exec.holds_lock() || std::env::var_os("WINTOMAC_DEV_WINE_LOCK_HELD").is_some());

    // 2. A windowless program that never exits is killed at its deadline.
    let out = exec
        .run_tool(&handle, exe("nowindow.exe", &[]), Duration::from_secs(8))
        .await
        .unwrap();
    eprintln!(
        "nowindow: code {} timed_out {} ({:?})",
        out.code, out.timed_out, out.elapsed
    );
    assert!(out.timed_out, "{}", read(&out));

    // 3. A crash exits (winedbg.exe=d), it does not hang in WineDbg.
    let out = exec
        .run_tool(&handle, exe("crashtest.exe", &[]), Duration::from_secs(60))
        .await
        .unwrap();
    let log = read(&out);
    eprintln!(
        "crashtest: code {} timed_out {} ({:?})",
        out.code, out.timed_out, out.elapsed
    );
    assert!(!out.timed_out, "the crash hung: {log}");
    assert_ne!(out.code, 0, "{log}");
    assert!(log.contains("dereferencing NULL"), "{log}");

    // 4. A long-lived process with a log-line probe, stopped with Kill.
    let io = SessionIo {
        dir: fixtures::path(run.join("session")),
        events: std::sync::Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    let spec = ProcessSpec {
        prefix: handle.id().clone(),
        program: Program {
            exe: dos("C:\\testapps\\nowindow.exe"),
            args: vec!["--interval-ms".into(), "200".into()],
            cwd: None,
        },
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Game,
        qos: Qos::UserInteractive,
        log: fixtures::path(run.join("session/wine.log")),
        ready: ReadyProbe::LogLine {
            contains: "nowindow: alive 1".into(),
        },
        ready_deadline: Millis::from_secs(60),
    };
    let p = exec.spawn(spec, &io).await.unwrap();
    eprintln!(
        "spawned nowindow pid {} (server pid {})",
        p.pid, p.wineserver.pid
    );
    assert!(exec.is_running(p.pid));
    // The server it reports is the live one serving the prefix (adopted if `bin/wine` had
    // started it for the tools above), found through Wine's server-dir lock.
    let server = u32::try_from(p.wineserver.pid).unwrap();
    assert!(is_live(server), "wineserver pid {server} is not alive");
    assert_eq!(
        wtm_testkit::direct::existing_server(prefix.pfx.as_path()),
        Some(server)
    );

    // 5. reg import, then the Registry probe reads it back through `reg query`.
    let op = RegOp {
        hive: Hive::User,
        key: "Software\\wintomac\\testkit".into(),
        value: "Smoke".into(),
        data: Some(RegData::Dword(42)),
    };
    exec.reg_import(handle.id(), &[PrefixOp::Registry(op)])
        .await
        .unwrap();
    let q = WineTool::Reg(RegCmd::Query {
        hive: Hive::User,
        key: "Software\\wintomac\\testkit".into(),
        value: Some("Smoke".into()),
    });
    let out = exec
        .run_tool(&handle, q, Duration::from_secs(60))
        .await
        .unwrap();
    let log = read(&out);
    assert_eq!(
        wtm_testkit::registry::parse_query_value(&log, "Smoke"),
        Some(RegData::Dword(42)),
        "{log}"
    );

    exec.stop(handle.id(), StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    assert!(!exec.is_running(p.pid));

    // 6. Drain: wineserver -k, sweep, release; nothing of this runtime is left.
    let report = exec.drain().await.unwrap();
    assert!(report.is_clean(), "{report}");
    let left = LeakSweep::new()
        .prefix(prefix.pfx.as_path())
        .runtime_root(rt.root.as_path())
        .settle(Duration::from_secs(10))
        .unwrap();
    assert!(left.is_clean(), "{left}");
    eprintln!(
        "machine-wide Wine processes after drain: {}",
        wine_process_count().unwrap()
    );
    std::fs::remove_dir_all(&run).unwrap();
}

/// Every runtime and renderer artifact of the catalog (`catalog/` when present, else the
/// fixture) has its tree under the real `$DEV`, and its archive matches the catalog pin. No Wine
/// runs; enabled with `WTM_TESTKIT_REAL_DEV=1`.
#[test]
#[ignore = "reads the real $DEV: WTM_TESTKIT_REAL_DEV=1 (module docs)"]
fn real_dev_trees_match_the_catalog_pins() {
    require_gate("WTM_TESTKIT_REAL_DEV");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let catalog = if root.join("catalog/selection.toml").is_file() {
        fixtures::catalog_from_dir(&root.join("catalog"), fixtures::FIXTURE_REV).unwrap()
    } else {
        fixtures::fixture_catalog()
    };
    let dev = DevArtifacts::from_env(catalog.clone())
        .unwrap()
        .verify_archives(true);
    let mut problems = Vec::new();
    for r in catalog.runtime_specs() {
        match dev.installed_runtime(&r.artifact.id) {
            Ok(rt) => eprintln!("ok {} -> {}", r.artifact.id, rt.root),
            Err(e) => problems.push(e.to_string()),
        }
    }
    for a in &catalog.renderers.artifacts {
        match dev.artifact_root(&a.id) {
            Ok(p) => eprintln!("ok {} -> {p}", a.id),
            Err(e) => problems.push(e.to_string()),
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
    assert_eq!(dev.offers(&catalog).len(), catalog.runtime_specs().len());
}
