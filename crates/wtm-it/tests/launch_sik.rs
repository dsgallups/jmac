//! WP-1.5 Wine integration (T3, `cargo xtask it -- -E 'test(launch_)'`): the supervisor on
//! Sikarugir 11.0_1 through the product path (`LaunchModelDriver::start`, the watcher, the
//! classifier, the drain), with `DevArtifacts`' cached template cloned per case. Windowed and
//! console programs only, one case at a time under the case's Wine lock; every case ends with
//! `wineserver -k` and a leak sweep that must be clean.
//!
//! The DirectShim cases use WP-1.4's shim writer (`wtm_shim::ShimWriter::ensure`) in the
//! integration-test bundle-id namespace (`…wintomac.it.<slug>`, [`product_shim`]), pre-warm the
//! new bundle through the supervisor as the core's `sessions` service does, and unregister it
//! before the case ends.
#![cfg(feature = "wine-it")]

mod launch_support;

use launch_support::*;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use wtm_it::CaseOptions;
use wtm_model::*;
use wtm_supervisor::journal::{FileJournal, SessionJournal};
use wtm_supervisor::os::{Os, SystemOs};
use wtm_supervisor::procs::{PrefixScope, Reason, Snapshot};
use wtm_supervisor::{DevLockPolicy, Readopted, Supervisor, SupervisorConfig};
use wtm_testkit::{DevArtifacts, fixtures};

/// `crashtest.exe` (NULL dereference, WineDbg disabled) is classified as a crash with Wine's
/// exception record's NTSTATUS within T8's 4 s, through `LaunchModelDriver::start`.
///
/// Two shares are measured on every attempt: Wine's (spawn → its exception record, the last
/// write to `wine.log`) and the supervisor's (that record → the classification), which must stay
/// under 1 s every time. Wine's own share has been measured at 17–20 s in full IT runs while
/// other agents built and tested on this Mac (twice in a row, 35 s apart, at load ~3.5 and ~15),
/// and at ~1 s alone, with the supervisor's share ~30 ms in all of them. So an attempt over 4 s
/// is retried, 10 s later, up to three attempts in all; T8 holds when one of them is within 4 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_crashtest_classified_within_4s_sik() {
    let mut case = start_case!(
        "launch_crashtest_classified_within_4s_sik",
        CaseOptions::default()
    );
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "crash", &["crashtest.exe"]);
    let sup = w.supervisor(&case, case.dir());
    sup.attach(&p, &w.rt).await.unwrap();
    let mut elapsed = Vec::new();
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        let name = format!("crash-{attempt}");
        let started = sup
            .start(
                &plan(
                    &p,
                    &w.rt,
                    program("C:\\t\\crashtest.exe", &[]),
                    LaunchModel::Plain,
                    Deadlines::default(),
                ),
                &io(case.dir(), &name),
            )
            .await
            .unwrap_or_else(|e| panic!("start: {e:?}"));
        case.record_pid(u32::try_from(started.pid).unwrap());
        let id = sup.session_of(started.pid).unwrap();
        let o = wait(&sup, &id).await;
        let log = case.dir().join(format!("sessions/{name}/wine.log"));
        let rec = sup.journal().get(&id).unwrap().expect("journaled");
        let (wine_ms, ours_ms) = shares(&log, rec.started_at_us, o.elapsed_ms.0);
        eprintln!(
            "{name}: outcome={} exit_code={:?} elapsed_ms={} spawn_ms={} focus={} leaks={} \
             wine_share_ms={wine_ms} supervisor_share_ms={ours_ms} load_average={}",
            o.outcome.key(),
            o.outcome.exit_code(),
            o.elapsed_ms.0,
            o.spawn_ms.0,
            o.focus.key(),
            o.leaks,
            load_average()
        );
        assert_eq!(
            o.outcome,
            Outcome::Crash {
                code: -1_073_741_819,
                signature: Some(SignatureId::new("page-fault").unwrap()),
            }
        );
        assert_eq!(o.leaks, 0);
        assert!(
            ours_ms <= 1000,
            "{name}: the classification came {ours_ms} ms after Wine's record"
        );
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("crashtest: dereferencing NULL"), "{text}");
        elapsed.push(o.elapsed_ms.0);
        if o.elapsed_ms.0 <= 4000 {
            break;
        }
    }
    assert!(
        elapsed.last().is_some_and(|ms| *ms <= 4000),
        "T8: {elapsed:?} ms"
    );
    finish(case, &sup, &w.rt).await;
}

/// Wine's share (start → the last write to `wine.log`, which is its exception record) and the
/// supervisor's (that write → the classification at `elapsed_ms`), in ms.
fn shares(log: &std::path::Path, started_at_us: u64, elapsed_ms: u64) -> (u64, u64) {
    let written_us = std::fs::metadata(log)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or(started_at_us);
    let classified_us = started_at_us + elapsed_ms * 1000;
    (
        written_us.saturating_sub(started_at_us) / 1000,
        classified_us.saturating_sub(written_us) / 1000,
    )
}

/// `sysctl vm.loadavg` (`{ 1.23 2.34 3.45 }`), for the case log.
fn load_average() -> String {
    wtm_testkit::proc::run_captured(
        std::process::Command::new("/usr/sbin/sysctl").args(["-n", "vm.loadavg"]),
        Duration::from_secs(5),
    )
    .map(|c| c.stdout.trim().to_owned())
    .unwrap_or_default()
}

/// `nowindow.exe` never opens a window: `NoWindow` at `first_window` (shortened to 8 s here; the
/// CLI gate uses the default 60 s), then the stop ladder; nothing is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_nowindow_is_no_window_sik() {
    let mut case = start_case!("launch_nowindow_is_no_window_sik", CaseOptions::default());
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "nowin", &["nowindow.exe"]);
    let sup = w.supervisor(&case, case.dir());
    sup.attach(&p, &w.rt).await.unwrap();
    let d = Deadlines {
        first_window: Millis::from_secs(8),
        ..Deadlines::default()
    };
    let started = sup
        .start(
            &plan(
                &p,
                &w.rt,
                program("C:\\t\\nowindow.exe", &["--interval-ms", "500"]),
                LaunchModel::Plain,
                d,
            ),
            &io(case.dir(), "nowin"),
        )
        .await
        .unwrap();
    case.record_pid(u32::try_from(started.pid).unwrap());
    let id = sup.session_of(started.pid).unwrap();
    let o = wait(&sup, &id).await;
    eprintln!(
        "nowindow: outcome={} elapsed_ms={}",
        o.outcome.key(),
        o.elapsed_ms.0
    );
    assert_eq!(o.outcome, Outcome::NoWindow);
    assert!(o.elapsed_ms.0 >= 8000);
    assert!(!live(started.pid));
    assert_eq!(o.leaks, 0);
    finish(case, &sup, &w.rt).await;
}

/// The helper of the re-adoption case: a separate process (the test binary re-executes itself)
/// that starts a session and waits to be `kill -9`ed. Without its env it does nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_readopt_helper_process() {
    let Some(root) = std::env::var_os("WTM_IT_READOPT_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    // The prefix as the parent cloned it (its `wintomac-prefix.toml`), Sikarugir from `$DEV`.
    let dir = PathBuf::from(std::env::var_os("WTM_IT_READOPT_PREFIX").unwrap());
    let meta = fixtures::read_prefix_meta(&dir).unwrap();
    let p = InstalledPrefix::at(meta, fixtures::path(&dir));
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let id: ArtifactId = fixtures::SIKARUGIR.parse().unwrap();
    let rt = DevArtifacts::from_env(catalog)
        .unwrap()
        .installed_runtime(&id)
        .unwrap();
    let cfg = SupervisorConfig::new(
        fixtures::current_session().unwrap(),
        &root.join("data"),
        &root.join("logs"),
        wtm_catalog::compiled()
            .unwrap()
            .catalog()
            .signatures
            .clone(),
    )
    .with_lock(DevLockPolicy::FromEnv);
    let sup = Supervisor::new(cfg);
    sup.attach(&p, &rt).await.unwrap();
    let started = sup
        .start(
            &plan(
                &p,
                &rt,
                program("C:\\t\\nowindow.exe", &["--interval-ms", "500"]),
                LaunchModel::Plain,
                Deadlines::default(),
            ),
            &io(&root, "readopt"),
        )
        .await
        .unwrap();
    std::fs::write(root.join("helper.tmp"), started.pid.to_string()).unwrap();
    std::fs::rename(root.join("helper.tmp"), root.join("helper.pid")).unwrap();
    tokio::time::sleep(Duration::from_secs(90)).await;
    panic!("the helper was not killed");
}

/// `kill -9` of the host mid-session: the game keeps running (own process group, logs are
/// files), and the next supervisor re-adopts it from the journal (pid + start time), stops it
/// with the ladder and drains the prefix clean (M1 exit criterion 5).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_kill_9_of_the_host_mid_session_is_readopted_sik() {
    let mut case = start_case!(
        "launch_kill_9_of_the_host_mid_session_is_readopted_sik",
        CaseOptions::default()
    );
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "readopt", &["nowindow.exe"]);
    let root = case.dir().join("host");
    std::fs::create_dir_all(&root).unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut helper = Command::new(exe)
        .args([
            "--exact",
            "launch_readopt_helper_process",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("WTM_IT_READOPT_ROOT", &root)
        .env("WTM_IT_READOPT_PREFIX", p.dir.as_path())
        .envs(case.lock_env())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let marker = root.join("helper.pid");
    let start = Instant::now();
    while !marker.is_file() {
        assert!(
            start.elapsed() < Duration::from_secs(90),
            "the helper never started its session"
        );
        if let Ok(Some(st)) = helper.try_wait() {
            panic!("the helper exited early: {st}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let leader: i32 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    case.record_pid(u32::try_from(leader).unwrap());
    // Let it run a little, then kill -9 the host.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(SystemOs.signal(
        i32::try_from(helper.id()).unwrap(),
        wtm_supervisor::os::Sig::Kill
    ));
    let _ = helper.wait();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(live(leader), "the game survived its host");
    let journal = FileJournal::new(wtm_supervisor::journal::journal_dir(&root.join("data")));
    let rec = journal
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.is_live())
        .expect("the session is journaled live");
    // The restarted host: same data root, same lock (the case's).
    let sup = w.supervisor(&case, &root);
    let r = sup.readopt().await.unwrap();
    eprintln!("readopt: {r:?}");
    assert_eq!(r, [Readopted::Adopted(rec.id.clone())]);
    assert!(live(leader));
    sup.stop_session(&rec.id, StopMode::Graceful).await.unwrap();
    let o = wait(&sup, &rec.id).await;
    eprintln!(
        "re-adopted session: outcome={} elapsed_ms={}",
        o.outcome.key(),
        o.elapsed_ms.0
    );
    assert_eq!(o.outcome, Outcome::StoppedByUser);
    assert!(!live(leader));
    finish(case, &sup, &w.rt).await;
}

/// CC-0R1-3, measured through the product: two prefixes on one runtime, and in prefix A a game
/// whose cwd lies outside every prefix (a launcher in a Steam library: here `D:` maps a dir
/// outside). Neither its recorded pid nor its cwd ties it to A; its mapping of A's server
/// directory (`tmpmap-*`) does, and nothing ties it to B (at most a runtime-only candidate,
/// which is reported, never killed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_two_prefixes_one_runtime_attribution_sik() {
    let mut case = start_case!(
        "launch_two_prefixes_one_runtime_attribution_sik",
        CaseOptions::default()
    );
    let w = sik(&case).await;
    let a = w.prefix(&mut case, "attr-a", &[]);
    let b = w.prefix(&mut case, "attr-b", &["nowindow.exe"]);
    let outside = case.dir().join("outside-library");
    std::fs::create_dir_all(&outside).unwrap();
    cp_clone(
        &wtm_it::testapp("nowindow.exe").unwrap(),
        &outside.join("nowindow.exe"),
    );
    let d = a.pfx.as_path().join("dosdevices/d:");
    let _ = std::fs::remove_file(&d);
    std::os::unix::fs::symlink(&outside, &d).unwrap();
    let sup = w.supervisor(&case, case.dir());
    sup.attach(&a, &w.rt).await.unwrap();
    sup.attach(&b, &w.rt).await.unwrap();
    let spec = |p: &InstalledPrefix, program: Program, log: &str| ProcessSpec {
        prefix: p.meta.id.clone(),
        program,
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Game,
        qos: Qos::UserInteractive,
        log: fixtures::path(case.dir().join("logs").join(log)),
        ready: ReadyProbe::LogLine {
            contains: "nowindow: alive 1".into(),
        },
        ready_deadline: Millis::from_secs(60),
    };
    let pa = sup
        .spawn(
            spec(
                &a,
                Program {
                    exe: dos("D:\\nowindow.exe"),
                    args: vec!["--interval-ms".into(), "500".into()],
                    cwd: Some(fixtures::path(&outside)),
                },
                "a.log",
            ),
            &io(case.dir(), "a"),
        )
        .await
        .unwrap();
    let pb = sup
        .spawn(
            spec(
                &b,
                program("C:\\t\\nowindow.exe", &["--interval-ms", "500"]),
                "b.log",
            ),
            &io(case.dir(), "b"),
        )
        .await
        .unwrap();
    case.record_pid(u32::try_from(pa.pid).unwrap());
    case.record_pid(u32::try_from(pb.pid).unwrap());
    let snap = Snapshot::new(
        SystemOs.processes().unwrap(),
        SystemOs.cwds().unwrap(),
        SystemOs.mappings().unwrap(),
    );
    let cwd_a = snap.cwds.get(&pa.pid).cloned();
    let maps_a: Vec<String> = snap
        .maps
        .get(&pa.pid)
        .map(|m| m.iter().map(|p| p.display().to_string()).collect())
        .unwrap_or_default();
    eprintln!("CC-0R1-3: A's game pid {} cwd {cwd_a:?}", pa.pid);
    eprintln!("CC-0R1-3: A's game maps: {maps_a:?}");
    // Scopes without recorded pids: attribution only.
    let scope_a = PrefixScope::new(a.pfx.as_path()).with_runtime(w.rt.root.as_path());
    let scope_b = PrefixScope::new(b.pfx.as_path()).with_runtime(w.rt.root.as_path());
    let me = i32::try_from(std::process::id()).unwrap();
    let in_a = snap.attribute(&scope_a, me);
    let in_b = snap.attribute(&scope_b, me);
    let reason = |list: &[wtm_supervisor::procs::Attributed], pid| {
        list.iter().find(|x| x.pid == pid).map(|x| x.reason)
    };
    eprintln!(
        "CC-0R1-3: A's game in A: {:?}, in B: {:?}; B's game in B: {:?}, in A: {:?}",
        reason(&in_a, pa.pid),
        reason(&in_b, pa.pid),
        reason(&in_b, pb.pid),
        reason(&in_a, pb.pid)
    );
    assert!(
        !cwd_a
            .as_ref()
            .is_some_and(|c| c.starts_with(a.pfx.as_path()) || c.starts_with(b.pfx.as_path())),
        "the game's cwd is outside every prefix: {cwd_a:?}"
    );
    assert_eq!(reason(&in_a, pa.pid), Some(Reason::ServerMapping));
    assert!(matches!(
        reason(&in_b, pa.pid),
        None | Some(Reason::RuntimeOnly)
    ));
    assert!(
        matches!(
            reason(&in_b, pb.pid),
            Some(Reason::CwdInPrefix | Reason::ServerMapping)
        ),
        "B's game belongs to B"
    );
    assert!(matches!(
        reason(&in_a, pb.pid),
        None | Some(Reason::RuntimeOnly)
    ));
    // Every Wine process of each prefix (helpers included) is attributed to exactly that one.
    let a_pids: Vec<i32> = in_a
        .iter()
        .filter(|x| x.reason != Reason::RuntimeOnly)
        .map(|x| x.pid)
        .collect();
    assert!(
        in_b.iter()
            .filter(|x| x.reason != Reason::RuntimeOnly)
            .all(|x| !a_pids.contains(&x.pid)),
        "a process attributed to both prefixes"
    );
    sup.stop(&a.meta.id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    sup.stop(&b.meta.id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    finish(case, &sup, &w.rt).await;
}

/// The 15 s exit linger of S04 does not recur over 20 runs (MILESTONES WP-1.5 task 7): a windowed
/// `d3d11tri.exe` (60 frames, 320x180) through a DirectShim, 20 sessions in a row. The linger is
/// the time from the app's `PASS` line to the loader's exit; the wineserver (`-p3`) must be gone
/// ≤ 5 s after it (T7). Each run also records the shim's identity (R1, windowed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_exit_linger_does_not_recur_over_20_runs_sik() {
    let mut case = start_case!(
        "launch_exit_linger_does_not_recur_over_20_runs_sik",
        CaseOptions::default()
    );
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "linger", &["d3d11tri.exe"]);
    let (writer, ensured) = product_shim(case.dir(), &w.rt, "d3d11tri-wp15", "WP15 d3d11tri");
    let shim = ensured.shim.bundle.as_path().to_path_buf();
    let shim_id = format!("{IT_NAMESPACE}.d3d11tri-wp15");
    assert_eq!(ensured.shim.bundle_id, shim_id);
    let sup = w.supervisor(&case, case.dir());
    sup.attach(&p, &w.rt).await.unwrap();
    // §11.2: the new bundle's one `cmd /c exit` through the PrefixHost (WP-1.4 item 5).
    let took = prewarm(&sup, &writer, &ensured, &p, case.dir()).await;
    eprintln!("pre-warm through the supervisor: {took:?}");
    // DXMT v0.80 through Sikarugir's WINEDLLPATH_DXMT, as R1 ran it (wined3d gives FL 9_3,
    // where d3d11tri fails by design).
    let dxmt = w
        .dev
        .renderer_root(&RendererId::new("dxmt-0.80").unwrap())
        .unwrap()
        .expect("DXMT v0.80 in $DEV/renderers");
    let mut env = EnvSet::new();
    env.set(
        "WINEDLLPATH_DXMT",
        dxmt.as_path().join("v0.80").display().to_string(),
        EnvSource::Plan,
    )
    .unwrap();
    env.set(
        "WINEDLLOVERRIDES",
        "d3d11,dxgi,d3d10core=b",
        EnvSource::Plan,
    )
    .unwrap();
    let mut lingers = Vec::new();
    let mut server_gone = Vec::new();
    let mut identified = 0;
    for run in 0..20 {
        let name = format!("linger-{run:02}");
        let mut pl = plan(
            &p,
            &w.rt,
            program(
                "C:\\t\\d3d11tri.exe",
                &["--frames", "60", "--width", "320", "--height", "180"],
            ),
            LaunchModel::DirectShim {
                bundle: fixtures::path(&shim),
            },
            Deadlines::default(),
        );
        pl.env = env.clone();
        let started = sup
            .start(&pl, &io(case.dir(), &name))
            .await
            .unwrap_or_else(|e| panic!("run {run}: {e:?}"));
        case.record_pid(u32::try_from(started.pid).unwrap());
        let sdir = case.dir().join("sessions").join(&name);
        // Journaled before the spawn (§7.4 step 2), so it is there however fast the run ends.
        let id = sup
            .journal()
            .by_dir(&sdir)
            .unwrap()
            .unwrap_or_else(|| panic!("run {run}: no journal row for {}", sdir.display()))
            .id;
        let log = sdir.join("wine.log");
        let mut pass_at = None;
        let mut identity = None;
        let start = Instant::now();
        while sup.is_running(started.pid) {
            if pass_at.is_none()
                && std::fs::read_to_string(&log)
                    .is_ok_and(|t| t.contains("PASS d3d11") || t.contains("FAIL d3d11"))
            {
                pass_at = Some(Instant::now());
            }
            if identity.is_none() {
                identity = SystemOs.bundle_id(started.pid);
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "run {run} did not end"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let exited = Instant::now();
        let server = started.wineserver.pid;
        while live(server) && exited.elapsed() < Duration::from_secs(10) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let pass_at = pass_at.unwrap_or_else(|| panic!("run {run}: no PASS/FAIL line: {text}"));
        assert!(text.contains("PASS d3d11"), "run {run}: {text}");
        assert!(
            text.contains("feature_level=11_1"),
            "run {run}: DXMT gives FL 11_1: {text}"
        );
        lingers.push(exited.duration_since(pass_at));
        server_gone.push(exited.elapsed());
        if identity.as_deref() == Some(shim_id.as_str()) {
            identified += 1;
        }
        // The session itself ends cleanly (its outcome waits for the drain), every run.
        let o = wait(&sup, &id).await;
        assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "run {run}");
        assert_eq!(o.leaks, 0, "run {run}");
    }
    let ms: Vec<u128> = lingers.iter().map(Duration::as_millis).collect();
    let gone: Vec<u128> = server_gone.iter().map(Duration::as_millis).collect();
    eprintln!("linger ms (PASS → loader exit): {ms:?}");
    eprintln!("wineserver gone ms after exit: {gone:?}");
    eprintln!("identified (LaunchServices bundle id of the pid) in {identified}/20 runs");
    assert!(
        lingers.iter().all(|l| *l < Duration::from_secs(5)),
        "{ms:?}"
    );
    assert!(
        server_gone.iter().all(|g| *g <= Duration::from_secs(5)),
        "T7: {gone:?}"
    );
    assert_eq!(identified, 20, "the shim pid carries the shim's bundle id");
    finish_after(case, &sup, &w.rt, || remove_shim(&writer, &ensured.shim)).await;
}
