//! `DirectWineExec` beyond the shared contract (MILESTONES WP-0.4 task 4): the dev Wine lock is
//! held from the first Wine process until `drain()` has run `wineserver -k` and a clean sweep;
//! registry import and the `Registry` ready probe; launch models; leak handling.

use std::time::Duration;
use wtm_model::*;
use wtm_testkit::contract::harnesses::DirectHarness;
use wtm_testkit::contract::{PrefixProcessesHarness, WineExecHarness};
use wtm_testkit::fakewine::StateDir;
use wtm_testkit::leaks::LeakSweep;
use wtm_testkit::locks::{LockPath, LockState, SystemHost, inspect};
use wtm_testkit::script::Script;
use wtm_testkit::{FakeWineBins, fixtures};

fn bins() -> FakeWineBins {
    FakeWineBins::new(
        env!("CARGO_BIN_EXE_fake-wine"),
        env!("CARGO_BIN_EXE_fake-wineserver"),
    )
}

fn spec(h: &DirectHarness, program: Program, ready: ReadyProbe) -> ProcessSpec {
    ProcessSpec {
        prefix: h.prefix(),
        program,
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Game,
        qos: Qos::UserInteractive,
        log: h.log_path("direct"),
        ready,
        ready_deadline: Millis::from_secs(10),
    }
}

fn lock_state(h: &DirectHarness) -> &'static str {
    lock_state_in(h.root())
}

fn lock_state_in(root: &std::path::Path) -> &'static str {
    let p = LockPath::new("wine", root.join("wine.lock")).unwrap();
    match inspect(&p, &SystemHost::new()).unwrap() {
        LockState::Free => "free",
        LockState::Held { .. } => "held",
        LockState::Stale { .. } => "stale",
    }
}

/// A host dropped without `drain()` (a panicking or forgetful standalone user) still ends its
/// tree: the detached child a tool left and the lingering server. Like `drain()`, it releases the
/// lock only after its sweep of the touched prefix is clean.
#[tokio::test]
async fn dropping_a_host_without_drain_ends_its_tree_then_frees_the_lock() {
    use wtm_testkit::direct::LockPolicy;
    let root = tempfile::tempdir().unwrap();
    let rt = fixtures::sikarugir(&root.path().join("data"));
    fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins()).unwrap();
    let exec = wtm_testkit::DirectWineExec::new(
        rt.clone(),
        fixtures::test_session(root.path()),
        root.path().join("logs"),
    )
    .with_lock(LockPolicy::At(root.path().join("wine.lock")));
    let p = fixtures::scratch_prefix(&root.path().join("prefixes"), "drop", &rt, SyncMode::Msync)
        .unwrap();
    let pfx = p.pfx.as_path().to_path_buf();
    let handle = exec.register(p).unwrap();
    let out = exec
        .run_tool(
            &handle,
            Script::new().child(Script::hangs()).exit(0).tool(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    let st = StateDir::new(&pfx);
    assert!(!st.live_clients().is_empty());
    assert!(st.live_server().is_some());
    assert_eq!(lock_state_in(root.path()), "held");
    // A process in the prefix that no Wine server knows (so `wineserver -k` cannot end it): only
    // Drop's sweep finds it (cwd inside the prefix) and kills it before the lock goes.
    let mut stray = std::process::Command::new("/bin/sleep")
        .arg("600")
        .current_dir(pfx.join("drive_c"))
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Drop blocks (kill, `wineserver -k`, sweep), so it runs off the runtime's worker threads.
    tokio::task::spawn_blocking(move || drop(exec))
        .await
        .unwrap();
    let stray_gone = stray.try_wait().unwrap().is_some();
    if !stray_gone {
        let _ = stray.kill();
        let _ = stray.wait();
    }
    assert!(stray_gone, "Drop's sweep left a process in the prefix");
    assert!(st.live_clients().is_empty());
    assert!(st.live_server().is_none());
    let left = LeakSweep::new().prefix(&pfx).scan().unwrap();
    assert!(left.is_clean(), "{left}");
    assert_eq!(lock_state_in(root.path()), "free");
}

#[tokio::test]
async fn direct_holds_the_wine_lock_until_drain_sweeps_clean() {
    let h = DirectHarness::new(&bins());
    assert_eq!(lock_state(&h), "free");
    assert!(!h.exec.holds_lock());
    let handle = h.handle().await;
    assert_eq!(lock_state(&h), "held");
    // A tool that leaves a detached child behind: drain must find and end it.
    let out = h
        .exec
        .run_tool(
            &handle,
            Script::new().child(Script::hangs()).exit(0).tool(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    let st = StateDir::new(handle.pfx().as_path());
    assert!(!st.live_clients().is_empty());
    let p = h
        .exec
        .spawn(
            spec(&h, Script::hangs().program(), ReadyProbe::None),
            &h.session_io(),
        )
        .await
        .unwrap();
    assert!(h.exec.is_running(p.pid));
    let report = h.exec.drain().await.unwrap();
    assert!(report.is_clean(), "{report}");
    assert!(!h.exec.is_running(p.pid));
    assert!(st.live_clients().is_empty());
    assert!(st.live_server().is_none());
    assert!(
        LeakSweep::new()
            .prefix(handle.pfx().as_path())
            .scan()
            .unwrap()
            .is_clean()
    );
    assert_eq!(lock_state(&h), "free");
    assert!(!h.exec.holds_lock());
}

#[tokio::test]
async fn direct_reg_import_and_registry_probe() {
    let h = DirectHarness::new(&bins());
    let handle = h.handle().await;
    let op = RegOp {
        hive: Hive::User,
        key: "Software\\Wine\\Mac Driver".into(),
        value: "RetinaMode".into(),
        data: Some(RegData::Sz("y".into())),
    };
    h.exec
        .reg_import(&h.prefix(), &[PrefixOp::Registry(op)])
        .await
        .unwrap();
    let reg = StateDir::new(handle.pfx().as_path()).registry();
    assert_eq!(
        reg.get(
            "HKEY_CURRENT_USER\\Software\\Wine\\Mac Driver",
            "RetinaMode"
        ),
        Some(&RegData::Sz("y".into()))
    );
    // The temp .reg file is removed afterwards.
    let temp = handle.pfx().as_path().join("drive_c/windows/temp");
    assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0);
    // Steam's gate: ready once ActiveUser != 0.
    let active = |n: u32| {
        PrefixOp::Registry(RegOp {
            hive: Hive::User,
            key: "Software\\Valve\\Steam\\ActiveProcess".into(),
            value: "ActiveUser".into(),
            data: Some(RegData::Dword(n)),
        })
    };
    h.exec.reg_import(&h.prefix(), &[active(0)]).await.unwrap();
    let mut s = spec(
        &h,
        Script::hangs().program(),
        ReadyProbe::steam_active_user(),
    );
    s.ready_deadline = Millis(1200);
    let r = h.exec.spawn(s, &h.session_io()).await;
    assert_eq!(r.unwrap_err().kind, ErrorKind::Timeout);
    h.exec
        .reg_import(&h.prefix(), &[active(76561)])
        .await
        .unwrap();
    let s = spec(
        &h,
        Script::hangs().program(),
        ReadyProbe::steam_active_user(),
    );
    let p = h.exec.spawn(s, &h.session_io()).await.unwrap();
    assert!(h.exec.is_running(p.pid));
    assert!(h.exec.drain().await.unwrap().is_clean());
}

#[tokio::test]
async fn direct_unsupported_probes_targets_and_models() {
    let h = DirectHarness::new(&bins());
    let e = h
        .exec
        .spawn(
            spec(&h, Script::hangs().program(), ReadyProbe::Window),
            &h.session_io(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    let mut s = spec(&h, Script::hangs().program(), ReadyProbe::None);
    s.launch_model = LaunchModel::LaunchServicesStub {
        bundle: fixtures::path("/tmp/x.app"),
    };
    assert_eq!(
        h.exec.spawn(s, &h.session_io()).await.unwrap_err().kind,
        ErrorKind::Unsupported
    );
    // It starts no sessions, so it knows none.
    let session = SessionId::new("01JBX000000000000000000000").unwrap();
    let e = h
        .exec
        .stop(&h.prefix(), StopTarget::Session { session }, StopMode::Kill)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    let e = h
        .exec
        .run_tool(
            &h.handle().await,
            WineTool::Winetricks(vec!["corefonts".into()]),
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert!(h.exec.drain().await.unwrap().is_clean());
}

#[tokio::test]
async fn direct_shim_bundle_and_graceful_stop() {
    let h = DirectHarness::new(&bins());
    // A DirectShim bundle whose executable is (a link to) the loader, as wtm-shim writes it.
    let bundle = h.root().join("shims/game-67e29fb3.app");
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_fake-wine"),
        bundle.join("Contents/MacOS/game"),
    )
    .unwrap();
    let mut s = spec(
        &h,
        Script::new().print("shim-up").hang().program(),
        ReadyProbe::LogLine {
            contains: "shim-up".into(),
        },
    );
    s.launch_model = LaunchModel::DirectShim {
        bundle: fixtures::path(&bundle),
    };
    let p = h.exec.spawn(s, &h.session_io()).await.unwrap();
    assert!(h.exec.is_running(p.pid));
    // Graceful: `taskkill /im fake.exe` ends it within the rung.
    h.exec
        .stop(&h.prefix(), StopTarget::GameClass, StopMode::Graceful)
        .await
        .unwrap();
    assert!(!h.exec.is_running(p.pid));
    assert!(h.exec.drain().await.unwrap().is_clean());
}

/// A product shim's `Contents/MacOS` holds the loader clone and an `ntdll.so` link (§11.2); APFS
/// may list the link first, so the executable comes from `CFBundleExecutable` (contract-changes
/// "WP-1.4" item 4), and a bundle without an `Info.plist` never gets a shared library.
#[test]
fn direct_shim_executable_is_cfbundleexecutable_never_ntdll() {
    use wtm_testkit::direct::bundle_executable;
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("ntdll-target.so");
    std::fs::write(&target, b"\x7fELF").unwrap();
    let make = |name: &str, plist: Option<&str>| {
        let b = tmp.path().join(name);
        let macos = b.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::os::unix::fs::symlink(&target, macos.join("ntdll.so")).unwrap();
        std::fs::write(macos.join("a-helper"), b"#!").unwrap();
        std::fs::write(macos.join("wine"), b"\xcf\xfa\xed\xfe").unwrap();
        if let Some(exe) = plist {
            std::fs::write(
                b.join("Contents/Info.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                     <key>CFBundleIdentifier</key><string>io.github.dsgallups.wintomac.test.x</string>\
                     <key>CFBundleExecutable</key><string>{exe}</string></dict></plist>\n"
                ),
            )
            .unwrap();
        }
        b
    };
    let named = make("named.app", Some("wine"));
    assert_eq!(
        bundle_executable(&named).unwrap(),
        named.join("Contents/MacOS/wine")
    );
    // A CFBundleExecutable that is not there is an error, never a fallback.
    let missing = make("missing.app", Some("loader"));
    assert_eq!(
        bundle_executable(&missing).unwrap_err().kind,
        ErrorKind::NotFound
    );
    // No Info.plist: the first non-library file in name order, regular files before links.
    let bare = make("bare.app", None);
    assert_eq!(
        bundle_executable(&bare).unwrap(),
        bare.join("Contents/MacOS/a-helper")
    );
    let links = tmp.path().join("links.app/Contents/MacOS");
    std::fs::create_dir_all(&links).unwrap();
    std::os::unix::fs::symlink(&target, links.join("ntdll.so")).unwrap();
    std::os::unix::fs::symlink(&target, links.join("game")).unwrap();
    assert_eq!(
        bundle_executable(&tmp.path().join("links.app")).unwrap(),
        links.join("game")
    );
}

#[tokio::test]
async fn direct_extra_env_reaches_a_tool() {
    let h = DirectHarness::new(&bins());
    let handle = h.handle().await;
    let mut extra = EnvSet::new();
    // Merged onto the prefix's own overrides (winedbg.exe=d stays), not replacing them.
    extra
        .set("WINEDLLOVERRIDES", "mscoree,mshtml=d", EnvSource::Plan)
        .unwrap();
    let out = h
        .exec
        .run_tool_with_env(
            &handle,
            Script::new().env("WINEDLLOVERRIDES").tool(),
            Duration::from_secs(10),
            &extra,
        )
        .await
        .unwrap();
    let log = std::fs::read_to_string(out.log.as_path()).unwrap();
    assert!(
        log.contains("WINEDLLOVERRIDES=mscoree,mshtml,winedbg.exe,winemenubuilder.exe=d"),
        "{log}"
    );
    let mut locked = EnvSet::new();
    locked
        .set("WINEPREFIX", "/tmp/other", EnvSource::Plan)
        .unwrap();
    let e = h
        .exec
        .run_tool_with_env(
            &handle,
            Script::exits_with(0).tool(),
            Duration::from_secs(10),
            &locked,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    assert!(h.exec.drain().await.unwrap().is_clean());
}

#[tokio::test]
async fn direct_joins_a_shareable_holder_of_its_lock_in_this_process() {
    use wtm_testkit::locks::{self, AcquireOptions};
    let h = DirectHarness::new(&bins());
    // What `wtm_it::WineCase` does: hold the lock as a shareable holder.
    let path = LockPath::new("wine", h.root().join("wine.lock")).unwrap();
    let case = locks::acquire_shareable(
        &path,
        &AcquireOptions::default(),
        &SystemHost::new(),
        &mut |_| {},
    )
    .unwrap();
    // The exec re-enters it at once instead of waiting 30 minutes for itself.
    let handle = tokio::time::timeout(Duration::from_secs(60), h.handle())
        .await
        .expect("DirectWineExec waited on its own process's lock");
    assert!(h.exec.holds_lock());
    let out = h
        .exec
        .run_tool(
            &handle,
            Script::new().exit(0).tool(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    assert!(h.exec.drain().await.unwrap().is_clean());
    assert_eq!(
        lock_state(&h),
        "held",
        "drain leaves the holder's lock alone"
    );
    case.release().unwrap();
    assert_eq!(lock_state(&h), "free");
}

#[tokio::test]
async fn direct_spawn_adopts_the_server_a_tool_left_lingering() {
    let h = DirectHarness::new(&bins());
    // No ensure_server: the tool's `bin/wine` starts a server, which lingers after it exits.
    let handle = h.exec.handle(&h.prefix()).unwrap();
    let out = h
        .exec
        .run_tool(
            &handle,
            Script::new().exit(0).tool(),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    let st = StateDir::new(handle.pfx().as_path());
    let lingering = st.live_server().expect("a lingering server").pid;
    assert_eq!(
        wtm_testkit::direct::existing_server(handle.pfx().as_path()),
        Some(lingering)
    );
    // spawn() adopts it instead of starting a duplicate that would exit at once.
    let p = h
        .exec
        .spawn(
            spec(&h, Script::hangs().program(), ReadyProbe::None),
            &h.session_io(),
        )
        .await
        .unwrap();
    assert_eq!(u32::try_from(p.wineserver.pid).unwrap(), lingering);
    assert!(wtm_testkit::leaks::is_live(lingering));
    let again = h
        .exec
        .spawn(
            spec(&h, Script::hangs().program(), ReadyProbe::None),
            &h.session_io(),
        )
        .await
        .unwrap();
    assert_eq!(again.wineserver.pid, p.wineserver.pid);
    assert!(h.exec.drain().await.unwrap().is_clean());
    assert!(st.live_server().is_none());
    assert!(!wtm_testkit::leaks::is_live(lingering));
}

/// R27: a fresh Wine lock does not prove a quiet machine. With a Wine process alive under the
/// lock's directory (an orphaned tree behind a dead owner), the exec gives the lock back and
/// fails `Busy` instead of starting a second tree.
#[tokio::test]
async fn direct_refuses_to_start_beside_wine_processes_under_its_lock_dir() {
    use wtm_testkit::direct::{DirectOptions, LockPolicy};
    let root = tempfile::tempdir().unwrap();
    // A process whose image is `<root>/orphan/bin/wineserver` (a clone of the fake server).
    let bin = root.path().join("orphan/bin/wineserver");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_fake-wineserver"), &bin).unwrap();
    std::fs::create_dir_all(root.path().join("orphan/pfx")).unwrap();
    let mut orphan = std::process::Command::new(&bin)
        .args(["-f", "-p60"])
        .env("WINEPREFIX", root.path().join("orphan/pfx"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while wtm_testkit::leaks::quiet_under(root.path(), Duration::ZERO).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "never mapped");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let rt = fixtures::sikarugir(&root.path().join("data"));
    fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins()).unwrap();
    let exec = wtm_testkit::DirectWineExec::new(
        rt.clone(),
        fixtures::test_session(root.path()),
        root.path().join("logs"),
    )
    .with_lock(LockPolicy::At(root.path().join("wine.lock")))
    .with_options(DirectOptions {
        quiet_wait: Duration::from_secs(1),
        ..DirectOptions::default()
    });
    let p = fixtures::scratch_prefix(&root.path().join("prefixes"), "r27", &rt, SyncMode::Msync)
        .unwrap();
    let handle = exec.register(p).unwrap();
    let e = exec
        .run_tool(
            &handle,
            Script::exits_with(0).tool(),
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
    assert!(e.message.contains("still running"), "{}", e.message);
    assert!(!exec.holds_lock());
    assert_eq!(lock_state_in(root.path()), "free");
    let _ = orphan.kill();
    let _ = orphan.wait();
    assert!(exec.drain().await.unwrap().is_clean());
}
