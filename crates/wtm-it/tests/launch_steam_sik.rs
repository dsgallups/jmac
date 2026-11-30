//! WP-3.2 Wine integration (T3, `cargo xtask it -- -E 'test(launch_steam_)'`): Steam-aware
//! launching on Sikarugir 11.0_1 (ARCHITECTURE §7.4 steps 4 and 9, §7.5 "Drain (Steam prefix)",
//! §9.6, §12.2 step 10).
//!
//! - [`launch_steam_shared_prefix_standin_sik`] runs **unattended**, with no Steam account: a
//!   clone of the template is the shared Steam prefix (role `SteamClient`), and a stand-in
//!   client (`inputtest.exe` installed as `C:\Program Files (x86)\Steam\steam.exe` and started
//!   as `C:\Tools\Launcher.exe\steam.exe`, the path the product uses, Steam-class by its name, a
//!   GDI window, no GPU work) holds its wineserver as the real client does (`spawn`, `-p30`),
//!   started through the "Steam (Windows)" shim as `ClientShimProcs` starts it. On Sikarugir the
//!   runtime appends `--in-process-gpu` to it, which `inputtest` takes and ignores. On real Wine:
//!   LaunchServices names the client by the shim; the per-launch registry
//!   deltas go through `OnlineRegExe` (`wtm_prefix::reconcile` with the server up, as the
//!   composer's step 4 runs it) and the next launch's list undoes them; a game session ends by
//!   process class while the client runs, the client's window is not the game's first window,
//!   and neither its drain nor its kill rung ends the client or its server; an `-applaunch`
//!   session outlives its hand-off and follows the game the client starts later, by real
//!   attribution; "everything" (`steam client stop`) does end the client; 0 leaks.
//! - [`launch_steam_signed_in_slice_sik`] needs the user's signed-in Windows client and the
//!   installed slice titles (M2 sitting, WP-3.1's installs): it runs only with
//!   `WTM_STEAM_HOME=<data root>` and is queued in `docs/ATTENDED_QUEUE.md` (an unattended run
//!   skips it, which fails the case: run the unattended filter `test(launch_steam_) -
//!   test(launch_steam_signed_in_)`).
#![cfg(feature = "wine-it")]

mod launch_support;

use launch_support::*;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wintomac_core::api::{PlanTarget, RunRequest, SteamClientAction, SteamClientOptions};
use wintomac_core::{Core, CoreApi, CoreConfig, DataRoot, Seams};
use wtm_it::CaseOptions;
use wtm_model::*;
use wtm_supervisor::SessionJournal as _;
use wtm_supervisor::os::{Os, SystemOs};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

const MAC_DRIVER: &str = "Software\\Wine\\Mac Driver";

fn reg(value: &str, data: RegData) -> PrefixOp {
    PrefixOp::Registry(RegOp {
        hive: Hive::User,
        key: MAC_DRIVER.into(),
        value: value.into(),
        data: Some(data),
    })
}

/// `reg query HKCU\Software\Wine\Mac Driver /v <value>` through the host.
async fn query(sup: &Supervisor, handle: &PrefixHandle, value: &str) -> Option<RegData> {
    let out = sup
        .run_tool(
            handle,
            WineTool::Reg(RegCmd::Query {
                hive: Hive::User,
                key: MAC_DRIVER.into(),
                value: Some(value.into()),
            }),
            Duration::from_secs(60),
        )
        .await
        .unwrap_or_else(|e| panic!("reg query {value}: {e:?}"));
    assert!(!out.timed_out, "reg query {value} timed out");
    let text = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
    wtm_supervisor::regfile::parse_query_value(&text, value)
}

/// What the sweep attributes to `pfx` now, one process per line (pid, class, reason, argv).
fn attributed(pfx: &std::path::Path) -> String {
    use wtm_supervisor::procs::{PrefixScope, Snapshot};
    let snap = Snapshot::new(
        SystemOs.processes().unwrap_or_default(),
        SystemOs.cwds().unwrap_or_default(),
        SystemOs.mappings().unwrap_or_default(),
    );
    snap.attribute(&PrefixScope::new(pfx), 0)
        .iter()
        .map(|a| format!("{} {:?} {:?} {}", a.pid, a.class, a.reason, a.args))
        .collect::<Vec<_>>()
        .join("\n")
}

fn owner_names() -> (String, std::path::PathBuf) {
    let home = std::env::var("HOME").unwrap();
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    (user, home.into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_steam_shared_prefix_standin_sik() {
    let mut case = start_case!(
        "launch_steam_shared_prefix_standin_sik",
        CaseOptions::default()
    );
    let w = sik(&case).await;
    let mut p = w.prefix(&mut case, "steam", &["nowindow.exe", "inputtest.exe"]);
    // The shared Steam prefix (§9.6): its role is what the supervisor keys the Steam-prefix rules
    // on (no `wineserver -k` from a session, game-class drain).
    p.meta.role = PrefixRole::SteamClient { account: None };
    wtm_prefix::layout::write_meta(&p).unwrap();
    // Installed at the real path and started through the alias, as the product does.
    let files = wtm_steam::health::SteamFiles::new(p.pfx.as_path());
    std::fs::create_dir_all(files.dir()).unwrap();
    cp_clone(
        &wtm_it::testapp("inputtest.exe").unwrap(),
        &files.dir().join("steam.exe"),
    );
    files.ensure_alias().unwrap();
    let sup = w.supervisor(&case, case.dir());
    let handle = sup.attach(&p, &w.rt).await.unwrap();
    let id = p.meta.id.clone();
    assert!(sup.is_steam_prefix(&id));

    // The "Steam (Windows)" shim (§11.2, WP-3.2 task 3), in the cases' bundle-id namespace.
    let shims = wtm_shim::ShimWriter::new(case.dir().join("shims")).with_namespace(IT_NAMESPACE);
    let shim = shims
        .ensure(&wtm_shim::ShimTarget::steam_client(), &w.rt, None)
        .unwrap_or_else(|e| panic!("the client's shim: {e}"))
        .shim;

    // The client, as `ClientShimProcs` turns wtm-steam's start: `spawn`, Steam-class, through its
    // shim, its server lingering 30 s.
    let t0 = Instant::now();
    let client = sup
        .spawn(
            ProcessSpec {
                prefix: id.clone(),
                program: program(
                    STEAM_EXE_DOS,
                    &[
                        "--seconds",
                        "280",
                        "--width",
                        "400",
                        "--height",
                        "300",
                        "--quiet-mouse",
                    ],
                ),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::DirectShim {
                    bundle: shim.bundle.clone(),
                },
                class: ProcClass::Steam,
                qos: Qos::UserInitiated,
                log: fixtures::path(case.dir().join("logs/steam-client.log")),
                // Its own log, not `ReadyProbe::Window`: a run where the window is not on screen
                // must still reach the checks below (see the print after the identity).
                ready: ReadyProbe::LogLine {
                    contains: "logging for".into(),
                },
                ready_deadline: Millis::from_secs(60),
            },
            &io(case.dir(), "client"),
        )
        .await
        .unwrap_or_else(|e| panic!("the stand-in client: {e:?}"));
    case.record_pid(u32::try_from(client.pid).unwrap());
    let server = sup.server(&id).expect("the client's server");
    eprintln!(
        "stand-in client pid {} up in {} ms, wineserver {}",
        client.pid,
        t0.elapsed().as_millis(),
        server.pid
    );
    let args = SystemOs.process(client.pid).unwrap().unwrap().args;
    assert_eq!(
        wtm_supervisor::procs::class_of(&args),
        wtm_supervisor::procs::ExeClass::Steam,
        "{args}"
    );
    // The path the product uses (§9.6). Its switch is the runtime's to add to what a Windows
    // parent starts, so it is in a webhelper's Unix argv and not in this one's.
    assert!(args.contains(STEAM_EXE_DOS), "{args}");
    // LaunchServices names the client by its shim (T6's identity holds with the screen locked).
    let t0 = Instant::now();
    let mut identity = None;
    while identity.is_none() && t0.elapsed() < Duration::from_secs(30) {
        identity = SystemOs
            .app_identity(client.pid)
            .filter(|i| i.bundle_id.is_some() && i.name.is_some());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let identity = identity.expect("LaunchServices names the client");
    eprintln!("client identity: {identity:?}");
    assert_eq!(
        identity.bundle_id.as_deref(),
        Some(shim.bundle_id.as_str()),
        "{identity:?}"
    );
    assert_eq!(
        identity.name.as_deref(),
        Some(wtm_shim::STEAM_CLIENT_TITLE),
        "{identity:?}"
    );
    // Launch A's first-window check below proves something only with this window on screen; T1
    // (`a_clients_window_is_not_the_games_first_window`) holds whether or not it is.
    let on_screen = SystemOs
        .windows()
        .unwrap_or_default()
        .iter()
        .any(|w| w.pid == client.pid);
    let all: Vec<_> = wtm_sys::windows::all()
        .into_iter()
        .filter(|w| w.owner_pid == client.pid)
        .collect();
    eprintln!(
        "client window on screen: {on_screen} (screen locked: {:?}, frontmost pid {:?}, client \
         pid {}); its windows: {all:?}",
        SystemOs.screen_locked(),
        SystemOs.frontmost_pid(),
        client.pid
    );
    assert!(
        wtm_prefix::server::server_running(p.pfx.as_path()),
        "the client's server holds the prefix's server lock: reconcile writes online"
    );

    // Per-launch registry deltas (§9.6, WP-3.2 task 2): launch A wants Retina; reconcile, as the
    // composer's step 4 runs it, goes through `PrefixProcesses::reg_import` (`OnlineRegExe`).
    let (user, home) = owner_names();
    let owner = wtm_prefix::create::Owner {
        user: &user,
        home: &home,
    };
    let a = [
        reg("RetinaMode", RegData::Sz("y".into())),
        PrefixOp::Registry(RegOp {
            hive: Hive::User,
            key: "Control Panel\\Desktop".into(),
            value: "LogPixels".into(),
            data: Some(RegData::Dword(192)),
        }),
    ];
    let t0 = Instant::now();
    let rep = wtm_prefix::reconcile::reconcile(&mut p, &a, &owner, Some(&sup))
        .await
        .unwrap_or_else(|e| panic!("reconcile A: {e:?}"));
    eprintln!(
        "launch A's deltas: {rep:?} in {} ms",
        t0.elapsed().as_millis()
    );
    assert!(
        rep.online,
        "through OnlineRegExe while the client's server runs"
    );
    assert_eq!(
        query(&sup, &handle, "RetinaMode").await,
        Some(RegData::Sz("y".into()))
    );

    // Launch A in the shared prefix: it ends by process class while the client runs. It has no
    // window of its own and lives through several window probes, so a first window here could
    // only be the client's.
    let sa = sup
        .start(
            &plan(
                &p,
                &w.rt,
                program("C:\\t\\nowindow.exe", &["--seconds", "4", "--quiet"]),
                LaunchModel::Plain,
                Deadlines::default(),
            ),
            &io(case.dir(), "a"),
        )
        .await
        .unwrap();
    case.record_pid(u32::try_from(sa.pid).unwrap());
    let ida = sup.session_of(sa.pid).unwrap();
    let oa = match tokio::time::timeout(Duration::from_secs(45), sup.wait(&ida)).await {
        Ok(o) => o.unwrap(),
        Err(_) => {
            let rec = sup.journal().get(&ida).ok().flatten();
            panic!(
                "launch A did not end in 45 s ({:?}); attributed to the prefix:\n{}",
                rec.map(|r| (r.state, r.first_window_at_us)),
                attributed(p.pfx.as_path())
            );
        }
    };
    eprintln!(
        "launch A: outcome={} elapsed_ms={} spawn_ms={} leaks={}",
        oa.outcome.key(),
        oa.elapsed_ms.0,
        oa.spawn_ms.0,
        oa.leaks
    );
    assert_eq!(oa.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(oa.leaks, 0);
    assert_eq!(
        sup.journal().get(&ida).unwrap().unwrap().first_window_at_us,
        None,
        "the client's window is not the game's first window"
    );
    assert!(live(client.pid), "the client outlives launch A");
    assert_eq!(sup.server(&id), Some(server), "and so does its server");

    // Launch B wants no Retina: its list drops A's values, which reconcile puts back (online).
    let rep = wtm_prefix::reconcile::reconcile(&mut p, &[], &owner, Some(&sup))
        .await
        .unwrap_or_else(|e| panic!("reconcile B: {e:?}"));
    eprintln!("launch B's deltas: {rep:?}");
    assert!(rep.online);
    assert_ne!(
        query(&sup, &handle, "RetinaMode").await,
        Some(RegData::Sz("y".into())),
        "launch A's delta is undone for launch B"
    );

    // A game stopped by the user in the shared prefix: the kill rung spares the client.
    let sb = sup
        .start(
            &plan(
                &p,
                &w.rt,
                program("C:\\t\\nowindow.exe", &["--quiet"]),
                LaunchModel::Plain,
                Deadlines::default(),
            ),
            &io(case.dir(), "b"),
        )
        .await
        .unwrap();
    case.record_pid(u32::try_from(sb.pid).unwrap());
    let idb = sup.session_of(sb.pid).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    sup.stop(
        &id,
        StopTarget::Session {
            session: idb.clone(),
        },
        StopMode::Kill,
    )
    .await
    .unwrap();
    let ob = wait(&sup, &idb).await;
    eprintln!(
        "launch B stopped: outcome={} leaks={}",
        ob.outcome.key(),
        ob.leaks
    );
    assert_eq!(ob.outcome, Outcome::StoppedByUser);
    assert!(!live(sb.pid));
    assert!(live(client.pid), "a session's kill rung spares the client");
    assert_eq!(sup.server(&id), Some(server));

    // An `-applaunch` session (§12.2 step 10): the hand-off (the stand-in again, Steam-class by
    // its name) exits, and "the client" starts the game well after `quiet_after_exit`.
    let mut handoff = plan(
        &p,
        &w.rt,
        program(
            STEAM_EXE_DOS,
            &[
                "--seconds",
                "1",
                "--width",
                "320",
                "--height",
                "240",
                "--quiet-mouse",
            ],
        ),
        LaunchModel::Plain,
        Deadlines {
            first_window: Millis::from_secs(30),
            ..Deadlines::default()
        },
    );
    handoff.steam = Some(SteamNeeds {
        appid: 588_430,
        gate: false,
        launch: SteamLaunch::Applaunch,
        cloud: CloudPolicy::ViaApplaunch,
    });
    let sc = sup
        .start(&handoff, &io(case.dir(), "applaunch"))
        .await
        .unwrap();
    case.record_pid(u32::try_from(sc.pid).unwrap());
    let idc = sup.session_of(sc.pid).unwrap();
    let t0 = Instant::now();
    while live(sc.pid) && t0.elapsed() < Duration::from_secs(20) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!live(sc.pid), "the hand-off exits");
    tokio::time::sleep(Duration::from_secs(4)).await;
    let rec = sup.journal().get(&idc).unwrap().unwrap();
    assert!(
        rec.is_live(),
        "the hand-off's exit ended it: {:?}",
        rec.state
    );
    let game = sup
        .spawn(
            ProcessSpec {
                prefix: id.clone(),
                program: program(
                    "C:\\t\\inputtest.exe",
                    &[
                        "--seconds",
                        "5",
                        "--width",
                        "320",
                        "--height",
                        "240",
                        "--quiet-mouse",
                    ],
                ),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Game,
                qos: Qos::UserInitiated,
                log: fixtures::path(case.dir().join("logs/applaunch-game.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(30),
            },
            &io(case.dir(), "applaunch-game"),
        )
        .await
        .unwrap_or_else(|e| panic!("the game the client starts: {e:?}"));
    case.record_pid(u32::try_from(game.pid).unwrap());
    // Adopted by its class, whether or not its window is on screen.
    let t0 = Instant::now();
    while sup.session_of(game.pid).is_none() && t0.elapsed() < Duration::from_secs(4) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        sup.session_of(game.pid),
        Some(idc.clone()),
        "the session follows the game the client started"
    );
    let oc = wait(&sup, &idc).await;
    let windowed = sup
        .journal()
        .get(&idc)
        .unwrap()
        .unwrap()
        .first_window_at_us
        .is_some();
    eprintln!(
        "applaunch: outcome={} elapsed_ms={} first_window={windowed} leaks={}",
        oc.outcome.key(),
        oc.elapsed_ms.0,
        oc.leaks
    );
    // Without a window on screen (a locked screen shows none) the deadline ends it instead.
    assert_eq!(
        oc.outcome,
        if windowed {
            Outcome::LauncherHandoff
        } else {
            Outcome::NoWindow
        }
    );
    assert!(
        oc.elapsed_ms.0 >= 9_000,
        "it followed the game to its end: {oc:?}"
    );
    assert_eq!(oc.leaks, 0);
    assert!(!live(game.pid));
    assert!(
        live(client.pid),
        "the client outlives the `-applaunch` game"
    );
    assert_eq!(sup.server(&id), Some(server));

    // `steam client stop`: everything in the prefix.
    sup.stop(&id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let t0 = Instant::now();
    while live(client.pid) && t0.elapsed() < Duration::from_secs(15) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!live(client.pid), "everything ends the client");
    finish_after(case, &sup, &w.rt, || remove_shim(&shims, &shim)).await;
}

/// The slice titles on the user's signed-in Windows client (M3 exit criterion 3, T6 for the
/// Dock title; queued: `docs/ATTENDED_QUEUE.md`). `WTM_STEAM_HOME` names a data root with the
/// provisioned, signed-in Steam prefix (`steam-local-<rt8>`, Valve's one login done) and 588430
/// and 356670 installed (WP-3.1). For each title, `run steam:<id> --timeout 60` through the
/// product core: the gate passes (`-silent`, `ActiveUser != 0`, no window shown by us), the game
/// shows its window, LaunchServices names its pid by the title (the shim's `CFBundleName`), the
/// timeout's stop ladder ends it as `stopped_by_user` with 0 leaks, and the client is still
/// running afterwards. Then a real `steam.exe -applaunch 588430` (§12.2 step 10, the recipe
/// fallback): the hand-off exits, the client starts the game, and the session follows it by
/// process class until it is stopped. At the end the client is stopped (`steam client stop`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_steam_signed_in_slice_sik() {
    let Some(home) = std::env::var_os("WTM_STEAM_HOME").filter(|v| !v.is_empty()) else {
        return wtm_it::skipped(
            "needs the user's signed-in Steam client: set WTM_STEAM_HOME (docs/ATTENDED_QUEUE.md)",
        );
    };
    let mut case = start_case!("launch_steam_signed_in_slice_sik", CaseOptions::default());
    let w = sik(&case).await;
    let data = std::path::PathBuf::from(home);
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let root = DataRoot::custom(data.clone());
    let sup = Supervisor::new(
        SupervisorConfig::new(
            w.session.clone(),
            &root.data,
            &root.logs,
            wtm_catalog::compiled()
                .unwrap()
                .catalog()
                .signatures
                .clone(),
        )
        .with_lock(lock),
    );
    let core = Core::new(
        CoreConfig::new(root).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );
    let mut failures = Vec::new();
    let mut last = None;
    for (appid, title) in [
        (588_430, "Fallout Shelter"),
        (356_670, "Spooky's Jump Scare Mansion"),
    ] {
        let game = GameId::steam(appid);
        let s = core
            .run(RunRequest {
                target: PlanTarget::Game(game.clone()),
                prefix: None,
                renderer: None,
                diagnostics: false,
                timeout_s: Some(60),
                args: Vec::new(),
            })
            .await
            .unwrap_or_else(|e| panic!("run {game}: {e:?}"));
        // The Dock title while it runs (T6, the shim's identity).
        let mut dock = None;
        let t0 = Instant::now();
        while dock.is_none() && t0.elapsed() < Duration::from_secs(55) {
            let leader = sup
                .journal()
                .get(&s.session)
                .ok()
                .flatten()
                .and_then(|r| r.leader);
            if let Some(l) = leader
                && let Some(name) = SystemOs.app_identity(l.pid).and_then(|i| i.name)
            {
                dock = Some(name);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let r = tokio::time::timeout(
            Duration::from_secs(180),
            core.session_wait(s.session.clone()),
        )
        .await
        .expect("the session ended in time")
        .expect("session_wait");
        let rec = sup.journal().get(&s.session).unwrap().unwrap();
        if let Some(l) = rec.leader {
            case.record_pid(u32::try_from(l.pid).unwrap_or(0));
        }
        eprintln!(
            "{game}: outcome={} focus={} game_mode={} elapsed_ms={} spawn_ms={} dock={dock:?} \
             first_window={}",
            r.outcome.key(),
            r.focus.key(),
            r.game_mode.key(),
            r.elapsed.0,
            r.spawn.0,
            rec.first_window_at_us.is_some()
        );
        if r.outcome != Outcome::StoppedByUser {
            failures.push(format!("{game}: outcome {}", r.outcome.key()));
        }
        if rec.first_window_at_us.is_none() {
            failures.push(format!("{game}: no window"));
        }
        if !dock.as_deref().is_some_and(|d| d.starts_with(&title[..7])) {
            failures.push(format!("{game}: Dock name {dock:?}, wanted {title}"));
        }
        if sup.server(&rec.prefix).is_none() {
            failures.push(format!(
                "{game}: the client's server did not outlive the game"
            ));
        }
        last = Some(rec);
    }
    // Only after both direct launches passed: without `-silent`, `-applaunch` can open Valve's
    // login window, and a client that was not ready is what a failure above may mean.
    if let Some(rec) = last.filter(|_| failures.is_empty()) {
        wtm_steam::health::SteamFiles::new(rec.installed_prefix.pfx.as_path())
            .ensure_alias()
            .unwrap();
        let mut p = plan(
            &rec.installed_prefix,
            &rec.runtime,
            program(STEAM_EXE_DOS, &["-applaunch", "588430"]),
            LaunchModel::Plain,
            Deadlines::default(),
        );
        p.game = Some(GameId::steam(588_430));
        p.steam = Some(SteamNeeds {
            appid: 588_430,
            gate: true,
            launch: SteamLaunch::Applaunch,
            cloud: CloudPolicy::ViaApplaunch,
        });
        let started = sup
            .start(&p, &io(case.dir(), "applaunch"))
            .await
            .unwrap_or_else(|e| panic!("-applaunch: {e:?}"));
        let id = sup.session_of(started.pid).unwrap();
        let t0 = Instant::now();
        let mut windowed = false;
        while !windowed && t0.elapsed() < Duration::from_secs(70) {
            let row = sup.journal().get(&id).ok().flatten();
            windowed = row.as_ref().is_some_and(|r| r.first_window_at_us.is_some());
            if row.is_none_or(|r| !r.is_live()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        eprintln!(
            "-applaunch: first window after {} ms: {windowed}",
            t0.elapsed().as_millis()
        );
        if windowed {
            // The game plays on past the hand-off; a stop reaches what the client started.
            tokio::time::sleep(Duration::from_secs(10)).await;
            // Recorded, not asserted: whether a game the client starts gets the switch has never
            // been measured with a logged-in client (§9.6, `docs/ATTENDED_QUEUE.md` row 29). Only
            // the exe is printed: the client's own argv carries the account's id.
            for line in attributed(rec.installed_prefix.pfx.as_path()).lines() {
                if wtm_supervisor::procs::class_of(line) == wtm_supervisor::procs::ExeClass::Game {
                    eprintln!(
                        "-applaunch: game process {:?} has {WEBHELPER_IN_PROCESS_GPU}: {}",
                        wtm_supervisor::procs::windows_exe(line),
                        line.split(' ').any(|a| a == WEBHELPER_IN_PROCESS_GPU)
                    );
                }
            }
            let _ = sup.stop_session(&id, StopMode::Graceful).await;
        }
        let o = wait(&sup, &id).await;
        eprintln!(
            "-applaunch: outcome={} leaks={} elapsed_ms={}",
            o.outcome.key(),
            o.leaks,
            o.elapsed_ms.0
        );
        if !windowed {
            failures.push("-applaunch: no window".to_owned());
        }
        if o.outcome != Outcome::StoppedByUser {
            failures.push(format!("-applaunch: outcome {}", o.outcome.key()));
        }
        if o.leaks != 0 {
            failures.push(format!("-applaunch: {} leaks", o.leaks));
        }
        if sup.server(&rec.prefix).is_none() {
            failures.push("-applaunch: the client's server did not outlive the game".to_owned());
        }
    }
    let _ = core
        .steam_client(
            SteamClientAction::Stop,
            SteamClientOptions {
                timeout_s: Some(60),
                ..SteamClientOptions::default()
            },
        )
        .await;
    finish(case, &sup, &w.rt).await;
    assert!(failures.is_empty(), "{failures:#?}");
}
