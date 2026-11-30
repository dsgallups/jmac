//! WP-1.5 native-feel cases (T3f, `cargo xtask it --fullscreen`): the R1 and R13 regressions of
//! M0-R through the product's supervisor on Sikarugir 11.0_1 (MILESTONES WP-1.5 task 7, M1 exit
//! criterion 4).
//!
//! - `native_feel_shim_identity_sik` (unattended assertions): a DirectShim is identified
//!   (`lsappinfo` bundle id and name, gamepolicyd `Found game` with the Info.plist label reason) and
//!   `FullScreenGrant` goes to the shim pid; `paused` is accepted.
//! - `native_feel_game_mode_on_sik` (A-lite): `frontmost-host` hands activation to the shim (as
//!   the R13 case does), and gamepolicyd then logs `Game mode status is now on`; the hand-off must
//!   end with `focus=frontmost`.
//! - `native_feel_activation_sik` (A-lite, R13): `frontmost-host` hands activation to the shim
//!   without `open -b` (§7.4 step 8).
//! - **WP-4.2's T4, T5 and T7 cases** (M4 exit 3, `ATTENDED_QUEUE.md` row 51), each under
//!   `frontmost-host` as `native_feel_game_mode_on_sik` is, on the product's measures
//!   (`OutcomeRecord.metrics`, M4 contracts A1). With the shim frontmost (the host's
//!   `activated` and `focus=frontmost`) they assert the targets; otherwise (an unattended run)
//!   only identity (gamepolicyd's `Found game` for the shim pid) and `FullScreenGrant`, and they
//!   print `focus=`:
//!   - `native_feel_t4_steady_pacing_sik`: ≥ 600 frames from Game Mode on + 1 s, p50 one refresh
//!     (±0.5 ms), p99 ≤ 2 refreshes of the main display;
//!   - `native_feel_t5_game_mode_sik`: Game Mode on ≤ 1 s after fullscreen and frontmost, the
//!     engage hitch ≤ 350 ms;
//!   - `native_feel_t7_quit_sik`: the shim's app gone from LaunchServices (the Dock) ≤ 1 s after
//!     the game's exit, its wineserver gone ≤ 5 s, no leaked process.
//! - **Row 52's experiments that need the game active** (`#[ignore]`, attended-lite only; the
//!   other experiments are in `native_feel_experiments_sik.rs`), each run under `frontmost-host`
//!   too, because the helper they share is this binary's:
//!   - `native_feel_experiment_pre_activation_sik`: T5 with the hand-off before the first frame;
//!   - `native_feel_experiment_capture_displays_sik`: `CaptureDisplaysForFullscreen` against
//!     Wine's raised borderless window, with vsync on and with vsync off (four runs);
//!   - `native_feel_experiment_notch_sik`: the game's own window against the display's frame.
//!
//!   The Mac driver captures the displays only while its app is active (the shipped
//!   `winemac.so`, [`CaptureGuard`]'s docs), and the session measures the steady state and the
//!   engage hitch from Game Mode's `on` edge, which only a frontmost game gets. Row 52's first
//!   run (2026-11-14) started these games from the test process (`focus=cli`): the display was
//!   never captured and no run had a pacing or hitch figure. Each run prints one line with its
//!   `focus=` and `targets_asserted=`, and a run whose game never became frontmost fails unless
//!   `WTM_IT_UNATTENDED=1`.
//!
//!   **A run that is not measured ends its case at once** (`native_feel_support::unmeasured`:
//!   the helper did not exit 0, the game did not exit cleanly, the drain was not clean, or the
//!   game was never frontmost). The case panics after that run's line is printed, before its
//!   next run and before `finish`: the host's deadline kills only the helper's process group,
//!   so a game the helper left may still be running, and the next run would share the Mac (and
//!   the shim's bundle id) with it. The panic drops [`CaptureGuard`] and the `WineCase`, which
//!   end what is left, and the case directory is kept (`finish` would delete it). The helper
//!   itself stops an experiment's game that is still running at its bound
//!   (`EXPERIMENT_RUN_BOUND`), so a hung game normally ends through the product's ladder and the
//!   helper says so. The pure parts (the helper's modes and bounds, the line, the verdict) are
//!   in `native_feel_support`, tested by `native_feel_harness.rs`.
//!
//! **The renderer is the planner's** ([`launch_support::planned`]: `wtm_plan::plan` over the
//! compiled catalog and `DevArtifacts`' installed set), so `d3d11tri.exe` runs on DXMT, the
//! verified D3D11 renderer of the Sikarugir lane, at FL 11_1. Attended run 1 ran these cases on a
//! hand-built plan with no renderer: Wine's builtin wined3d gave FL 9_3, `CreateVertexShader`
//! failed and the game exited 1 within 2 s (rows 5–7).
//!
//! **Game Mode `on` is gamepolicyd's own `on`** (`wtm_supervisor::os::GameModeStatus`): its log
//! line after it found the shim pid. `paused` is never read as `on` (run 1, row 6, where the old
//! "key on or paused" reading called a `paused` → `off` session on).
//!
//! They take `$DEV/gui.lock` (`CaseOptions::fullscreen`) and run only in an approved
//! attended-lite window: outside one `WineCase::start` skips, which fails the case unless
//! `WTM_IT_ALLOW_SKIP=1`. They are queued in `docs/ATTENDED_QUEUE.md` (rows 5–7). The shim is
//! WP-1.4's product writer's (`launch_support::product_shim`, bundle id `…wintomac.it.<slug>`),
//! unregistered before the case directory is deleted (`finish_after`), a failing case included
//! ([`ShimGuard`]); `finish_after` then checks that LaunchServices lists no shim of the case.
#![cfg(feature = "fullscreen")]

mod launch_support;
mod native_feel_support;

use launch_support::*;
use native_feel_support::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use wtm_it::CaseOptions;
use wtm_model::*;
use wtm_supervisor::os::{GameModeStatus, Os, SystemOs};
use wtm_testkit::fixtures;
use wtm_testkit::frontmost::{self, HostArgs, HostResult, LaunchOptions, Target, Trigger};

const SHIM_SLUG: &str = "d3d11tri-wp15";
const SHIM_TITLE: &str = "WP15 d3d11tri";
const SHIM_ID: &str = "io.github.dsgallups.wintomac.it.d3d11tri-wp15";

/// gamepolicyd's log while a case runs (bounded: killed in [`stop_stream`]).
fn gamepolicyd_stream(out: &Path) -> Child {
    let f = std::fs::File::create(out).unwrap();
    Command::new("/usr/bin/log")
        .args([
            "stream",
            "--level",
            "debug",
            "--style",
            "compact",
            "--predicate",
            "process == \"gamepolicyd\"",
        ])
        .stdin(Stdio::null())
        .stdout(f)
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn stop_stream(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}

fn options() -> CaseOptions {
    CaseOptions {
        fullscreen: true,
        ..CaseOptions::default()
    }
}

/// Unregisters and deletes the case's shim when dropped, so a failing case does not leave its
/// bundle id registered for the next one (attended run 1 removed such registrations by hand).
/// A passing case drops it in `finish_after`'s teardown, before the case directory is deleted
/// (attended run 2, row 5: dropped after it, the shim stayed registered at a deleted path).
struct ShimGuard {
    writer: wtm_shim::ShimWriter,
    shim: ShimRef,
}

impl Drop for ShimGuard {
    fn drop(&mut self) {
        remove_shim(&self.writer, &self.shim);
    }
}

/// The product shim of these cases.
fn shim(case: &wtm_it::WineCase, w: &Sik) -> (ShimGuard, wtm_shim::Ensured) {
    let (writer, ensured) = product_shim(case.dir(), &w.rt, SHIM_SLUG, SHIM_TITLE);
    assert_eq!(ensured.shim.bundle_id, SHIM_ID);
    let guard = ShimGuard {
        writer,
        shim: ensured.shim.clone(),
    };
    (guard, ensured)
}

/// The `ShimRef` of the case's shim at `bundle` (what `wtm_shim::ensure` returned to the case).
fn shim_ref(bundle: &Path) -> ShimRef {
    ShimRef {
        bundle: fixtures::path(bundle),
        executable: fixtures::path(bundle.join("Contents/MacOS").join(SHIM_SLUG)),
        bundle_id: SHIM_ID.to_owned(),
    }
}

/// The product's plan for `d3d11tri.exe` through the shim: the planner's renderer, which on the
/// Sikarugir lane is DXMT (`WINEDLLPATH_DXMT`), never wined3d's FL 9_3.
fn d3d11tri_plan(
    dev: &wtm_testkit::DevArtifacts,
    p: &InstalledPrefix,
    session: &UserSession,
    args: &[&str],
    shim: &ShimRef,
) -> LaunchPlan {
    d3d11tri_plan_with(
        dev,
        p,
        session,
        args,
        shim,
        wtm_model::LaunchOptions::default(),
    )
}

/// [`d3d11tri_plan`] with launch `options` (the T4/T5 cases' HUD log).
fn d3d11tri_plan_with(
    dev: &wtm_testkit::DevArtifacts,
    p: &InstalledPrefix,
    session: &UserSession,
    args: &[&str],
    shim: &ShimRef,
    options: wtm_model::LaunchOptions,
) -> LaunchPlan {
    let plan = planned_with(
        dev,
        p,
        session,
        &PlannedApp {
            exe: "d3d11tri.exe",
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            args,
        },
        Some(shim),
        options,
    );
    let renderer = plan.chosen_choice().map(|c| c.renderer.as_str().to_owned());
    assert!(
        renderer.as_deref().is_some_and(|r| r.starts_with("dxmt-")),
        "the planner picks DXMT for D3D11 on Sikarugir, not {renderer:?}"
    );
    assert!(
        plan.env.get("WINEDLLPATH_DXMT").is_some(),
        "DXMT's env comes from the plan: {:?}",
        plan.env
    );
    assert!(
        matches!(plan.launch_model, LaunchModel::DirectShim { .. }),
        "{:?}",
        plan.launch_model
    );
    plan
}

/// A `key=value` word `d3d11tri.exe` wrote to the session's `wine.log`.
fn app_kv(log: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    log.lines()
        .find_map(|l| l.split_whitespace().find_map(|w| w.strip_prefix(&prefix)))
        .map(str::to_owned)
}

/// The Game Mode key's statuses as the case saw them, one entry per change (`off,paused,on,…`).
/// Evidence only: the `on` assertion reads gamepolicyd's log.
#[derive(Debug, Default)]
struct KeyTrace(Vec<GameModeStatus>);

impl KeyTrace {
    fn sample(&mut self) {
        if let Some(s) = SystemOs.game_mode_status()
            && self.0.last() != Some(&s)
        {
            self.0.push(s);
        }
    }

    fn text(&self) -> String {
        self.0.iter().map(|s| s.key()).collect::<Vec<_>>().join(",")
    }
}

struct Run {
    pid: i32,
    outcome: OutcomeRecord,
    identity: Option<wtm_supervisor::os::AppIdentity>,
    key: KeyTrace,
    gamepolicyd: String,
    wine_log: String,
}

/// One borderless (Wine's level-raised fullscreen window) `d3d11tri` through a DirectShim, on the
/// planner's renderer.
async fn run_borderless(
    case: &mut wtm_it::WineCase,
    name: &str,
    frames: &str,
) -> (
    Run,
    ShimGuard,
    launch_support::Sik,
    wtm_supervisor::Supervisor,
) {
    let w = sik(case).await;
    let p = w.prefix(case, name, &["d3d11tri.exe"]);
    let (guard, ensured) = shim(case, &w);
    let sup = w.supervisor(case, case.dir());
    sup.attach(&p, &w.rt).await.unwrap();
    prewarm(&sup, &guard.writer, &ensured, &p, case.dir()).await;
    let plan = d3d11tri_plan(
        &w.dev,
        &p,
        &w.session,
        &["--borderless", "--frames", frames],
        &ensured.shim,
    );
    let gp_log = case.dir().join(format!("{name}-gamepolicyd.log"));
    let stream = gamepolicyd_stream(&gp_log);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = sup.start(&plan, &io(case.dir(), name)).await.unwrap();
    case.record_pid(u32::try_from(started.pid).unwrap());
    let id = sup.session_of(started.pid).unwrap();
    let mut identity = None;
    let mut key = KeyTrace::default();
    let start = Instant::now();
    while sup.is_running(started.pid) && start.elapsed() < Duration::from_secs(90) {
        if identity.is_none() {
            identity = SystemOs.app_identity(started.pid);
        }
        key.sample();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let focus = case.probe_focus(Some(started.pid));
    let outcome = wait(&sup, &id).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    stop_stream(stream);
    let gamepolicyd = std::fs::read_to_string(&gp_log).unwrap_or_default();
    let wine_log = std::fs::read_to_string(case.dir().join("sessions").join(name).join("wine.log"))
        .unwrap_or_default();
    eprintln!(
        "{name}: pid={} outcome={} game_mode={} focus={} (case focus={}) identity={identity:?} key={} gamepolicyd={:?} feature_level={:?}",
        started.pid,
        outcome.outcome.key(),
        outcome.game_mode.key(),
        outcome.focus.key(),
        focus.key(),
        key.text(),
        GameModeStatus::from_log(&gamepolicyd),
        app_kv(&wine_log, "feature_level"),
    );
    (
        Run {
            pid: started.pid,
            outcome,
            identity,
            key,
            gamepolicyd,
            wine_log,
        },
        guard,
        w,
        sup,
    )
}

/// gamepolicyd's `Found game GameProcess(…, pid=<pid>, …, labelReason=…)` with the Info.plist as
/// the reason: `infoPlist` through macOS 26, `LSSupportsGameMode (Info.plist)` from macOS 27 (seen
/// on 27.2.1; the five cases that read it failed there on the old spelling alone).
fn found_game_line(l: &str, pid: i32) -> bool {
    l.contains("Found game")
        && l.contains(&format!("pid={pid},"))
        && (l.contains("labelReason=infoPlist")
            || l.contains("labelReason=LSSupportsGameMode (Info.plist)"))
}

fn found_game(log: &str, pid: i32) -> bool {
    log.lines().any(|l| found_game_line(l, pid))
}

/// gamepolicyd's `Acquired assertion: … <GPTarget euid=… pid=<pid> …> attributes=[<grant>]`.
fn granted(log: &str, pid: i32, grant: &str) -> bool {
    log.lines().any(|l| {
        l.contains("Acquired assertion") && l.contains(grant) && l.contains(&format!("pid={pid} "))
    })
}

/// gamepolicyd's statuses after it found `pid`, in order.
fn statuses_after_found(log: &str, pid: i32) -> Vec<GameModeStatus> {
    let mut found = false;
    let mut out = Vec::new();
    for l in log.lines() {
        if !found {
            found = found_game_line(l, pid);
        } else if let Some(s) = GameModeStatus::from_log_line(l) {
            out.push(s);
        }
    }
    out
}

/// R1, unattended assertions: identity and FullScreenGrant to the shim pid, and the game runs to
/// a clean exit on the planner's DXMT.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_feel_shim_identity_sik() {
    let mut case = start_case!("native_feel_shim_identity_sik", options());
    let (r, guard, w, sup) = run_borderless(&mut case, "identity", "300").await;
    let id = r.identity.clone().expect("lsappinfo knows the shim pid");
    assert_eq!(id.bundle_id.as_deref(), Some(SHIM_ID));
    assert_eq!(id.name.as_deref(), Some(SHIM_TITLE));
    assert!(
        found_game(&r.gamepolicyd, r.pid),
        "gamepolicyd log:\n{}",
        r.gamepolicyd
    );
    assert!(
        granted(&r.gamepolicyd, r.pid, "FullScreenGrant"),
        "no FullScreenGrant for the shim pid:\n{}",
        r.gamepolicyd
    );
    assert_eq!(
        app_kv(&r.wine_log, "feature_level").as_deref(),
        Some("11_1"),
        "DXMT's FL 11_1 (wined3d stops at 9_3):\n{}",
        r.wine_log
    );
    assert_eq!(
        r.outcome.outcome,
        Outcome::CleanExit { code: 0 },
        "{}",
        r.wine_log
    );
    // Unattended the shim is not frontmost, so `paused` (or `identified`) is expected; the
    // product reports `on` only after gamepolicyd said on.
    if r.outcome.game_mode == GameModeState::On {
        assert!(
            statuses_after_found(&r.gamepolicyd, r.pid).contains(&GameModeStatus::On),
            "game_mode=on without gamepolicyd's on (key {}):\n{}",
            r.key.text(),
            r.gamepolicyd
        );
    }
    // Unregister and delete the shim before the case directory goes (attended run 2, row 5).
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// What a `frontmost-host` case left: the host's result and the helper's `game.pid`, `outcome`
/// (`key=value`) and Game Mode key trace.
struct HostedRun {
    host: HostResult,
    root: PathBuf,
    game_pid: Option<i32>,
    outcome: BTreeMap<String, String>,
    key: String,
}

/// Runs [`native_feel_activation_helper`] in `mode` as `frontmost-host`'s case. The host is
/// launched through LaunchServices and is frontmost like the real app; at the session's first
/// window it yields activation to the shim's bundle id (§7.4 step 8, R13).
fn run_in_frontmost_host(
    case: &mut wtm_it::WineCase,
    p: &InstalledPrefix,
    shim: &Path,
    mode: &str,
) -> HostedRun {
    run_in_frontmost_host_as(case, p, shim, mode, HOST)
}

/// The helper's root of a case with one run under `frontmost-host`.
const HOST: &str = "host";

/// [`run_in_frontmost_host`] with the helper's root named `tag`: [`HOST`] for a case with one
/// run (the host's result and the helper's log are then `frontmost-result.txt` and
/// `frontmost-case.log` in the case directory, as before), `host-<mode>` for one run of several
/// (both files in that root). A run of several must not find the last run's `first-window` (the
/// host would hand off at once), `game.pid` or `outcome`.
fn run_in_frontmost_host_as(
    case: &mut wtm_it::WineCase,
    p: &InstalledPrefix,
    shim: &Path,
    mode: &str,
    tag: &str,
) -> HostedRun {
    let root = case.dir().join(tag);
    std::fs::create_dir_all(&root).unwrap();
    let files = if tag == HOST {
        case.dir().to_path_buf()
    } else {
        root.clone()
    };
    let host_exe = frontmost::locate_binary().unwrap_or_else(|e| panic!("{e}"));
    let bundle = frontmost::write_bundle(case.dir(), &host_exe).unwrap_or_else(|e| panic!("{e}"));
    let mut cmd = vec!["/usr/bin/env".to_owned()];
    for (k, v) in case.lock_env() {
        cmd.push(format!("{k}={}", v.to_string_lossy()));
    }
    for (k, v) in [
        ("WTM_IT_ACTIVATION_ROOT", root.display().to_string()),
        ("WTM_IT_ACTIVATION_PREFIX", p.dir.as_str().to_owned()),
        ("WTM_IT_ACTIVATION_SHIM", shim.display().to_string()),
        ("WTM_IT_ACTIVATION_MODE", mode.to_owned()),
        ("HOME", std::env::var("HOME").unwrap_or_default()),
    ] {
        cmd.push(format!("{k}={v}"));
    }
    cmd.push(std::env::current_exe().unwrap().display().to_string());
    cmd.extend(
        [
            "--exact",
            "native_feel_activation_helper",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(str::to_owned),
    );
    let args = HostArgs {
        result: files.join("frontmost-result.txt"),
        case_log: files.join("frontmost-case.log"),
        deadline: HOST_DEADLINE,
        target: Target::BundleId(SHIM_ID.to_owned()),
        trigger: Trigger::File(root.join("first-window")),
        case: cmd,
    };
    let launched = frontmost::launch(&bundle, &args, &LaunchOptions::default());
    // `open` registered the host's bundle; it goes with the case, whatever the result.
    if let Err(e) = wtm_sys::lsregister::unregister(&bundle) {
        eprintln!("unregistering {}: {e}", bundle.display());
    }
    let host = launched.unwrap_or_else(|e| panic!("frontmost-host: {e}"));
    eprintln!("frontmost-host: {}", host.to_kv());
    let game_pid = std::fs::read_to_string(root.join("game.pid"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok());
    if let Some(pid) = game_pid {
        case.record_pid(u32::try_from(pid).unwrap_or(0));
    }
    let outcome = std::fs::read_to_string(root.join("outcome"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let key = std::fs::read_to_string(root.join("game-mode-key.txt")).unwrap_or_default();
    HostedRun {
        host,
        root,
        game_pid,
        outcome,
        key,
    }
}

/// R1, A-lite: with the shim made frontmost by `frontmost-host` (the R13 hand-off), gamepolicyd
/// says Game Mode is `on`: `Game mode status is now on` after `Found game` for the shim pid.
/// `paused` does not count, and neither does a run without `focus=frontmost`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_feel_game_mode_on_sik() {
    let mut case = start_case!("native_feel_game_mode_on_sik", options());
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "gamemode", &["d3d11tri.exe"]);
    let (guard, ensured) = shim(&case, &w);
    // §11.2's one-time pre-warm, through a supervisor of this process that is drained before the
    // helper's supervisor attaches the prefix.
    {
        let sup = w.supervisor(&case, &case.dir().join("prewarm"));
        sup.attach(&p, &w.rt).await.unwrap();
        prewarm(&sup, &guard.writer, &ensured, &p, case.dir()).await;
        let d = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
        assert!(d.is_clean(), "{d:?}");
    }
    let gp_log = case.dir().join("gamemode-gamepolicyd.log");
    let stream = gamepolicyd_stream(&gp_log);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shim = ensured.shim.bundle.as_path().to_path_buf();
    let h = run_in_frontmost_host(&mut case, &p, &shim, "gamemode");
    tokio::time::sleep(Duration::from_millis(500)).await;
    stop_stream(stream);
    let log = std::fs::read_to_string(&gp_log).unwrap_or_default();
    let pid = h.game_pid.expect("the helper wrote game.pid");
    let statuses = statuses_after_found(&log, pid);
    eprintln!(
        "gamemode: pid={pid} helper={:?} key={} gamepolicyd after Found game={statuses:?}",
        h.outcome, h.key
    );
    // The A-lite precondition: the shim was handed activation and became frontmost.
    assert!(h.host.yielded, "{:?}", h.host);
    assert!(
        h.host.activated && h.host.focus == Some(FocusState::Frontmost),
        "an A-lite case needs the game frontmost: {:?}",
        h.host
    );
    assert!(found_game(&log, pid), "gamepolicyd log:\n{log}");
    assert!(
        statuses.contains(&GameModeStatus::On),
        "gamepolicyd never said Game Mode is on for pid {pid} (statuses {statuses:?}, key {}):\n{log}",
        h.key
    );
    // The game ran its 600 frames on DXMT (the helper asserts the plan) to a clean exit, and the
    // product's outcome kept the shim identified (`on` there only after gamepolicyd's on).
    assert_eq!(h.host.case_exit, Some(0), "{:?}", h.host);
    assert_eq!(
        h.outcome.get("outcome").map(String::as_str),
        Some("clean_exit"),
        "{:?}",
        h.outcome
    );
    assert_eq!(
        h.outcome.get("exit_code").map(String::as_str),
        Some("0"),
        "{:?}",
        h.outcome
    );
    assert!(
        matches!(
            h.outcome.get("game_mode").map(String::as_str),
            Some("identified" | "paused" | "on")
        ),
        "{:?}",
        h.outcome
    );
    let sup = w.supervisor(&case, &h.root);
    // Unregister and delete the shim before the case directory goes (attended run 2, row 5).
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// The game's own processes: its leader (the shim's pid, which owns the game's windows) and what
/// shares its process group.
fn game_pids(leader: i32) -> Vec<i32> {
    let mut pids = vec![leader];
    pids.extend(
        SystemOs
            .processes()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.pgid == leader && p.pid != leader && !p.zombie)
            .map(|p| p.pid),
    );
    pids
}

/// The helper of the `frontmost-host` cases, run by `frontmost-host` as its case (so it has no
/// inherited env: the lock and the paths arrive as arguments through `/usr/bin/env`). It plans
/// `d3d11tri.exe` through the product's planner (DXMT), starts the DirectShim session, signals
/// the first window, samples the Game Mode key, and writes `game.pid`, `outcome` and
/// `game-mode-key.txt`. `WTM_IT_ACTIVATION_MODE=activation` runs the game windowed (R13); every
/// other mode ([`helper_mode`]: `gamemode`, WP-4.2's `t4`, `t5`, `t7`, `pre`, row 52's display
/// experiments) borderless (Wine's fullscreen window, which gamepolicyd's `on` needs), and the
/// outcome carries A1's measures (and T7's quit times).
/// `pre` is T5 with the hand-off signalled as soon as LaunchServices names the shim's pid, before
/// its window and so before its first frame (the engage-hitch experiment, row 52).
/// An experiment mode sets its Mac Driver values, adds what [`Watch`] saw to the outcome, stops a
/// game that is still running at its bound (`HelperMode::run_bound`; `stopped_at_bound_s=` in the
/// outcome, whose `outcome=` is then the stop's and not `clean_exit`), and drains the supervisor
/// after the outcome is written (`drain=clean` or the report).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_feel_activation_helper() {
    let Some(root) = std::env::var_os("WTM_IT_ACTIVATION_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let dir = PathBuf::from(std::env::var_os("WTM_IT_ACTIVATION_PREFIX").unwrap());
    let shim = PathBuf::from(std::env::var_os("WTM_IT_ACTIVATION_SHIM").unwrap());
    // `gamemode` (R1), `activation` (R13, windowed) or WP-4.2's `t4`, `t5`, `t7`, `pre`; every
    // mode but `activation` runs borderless (Wine's fullscreen window).
    let mode = std::env::var("WTM_IT_ACTIVATION_MODE").unwrap_or_default();
    let meta = fixtures::read_prefix_meta(&dir).unwrap();
    let p = InstalledPrefix::at(meta, fixtures::path(&dir));
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let rid: ArtifactId = fixtures::SIKARUGIR.parse().unwrap();
    let dev = wtm_testkit::DevArtifacts::from_env(catalog).unwrap();
    let rt = dev.installed_runtime(&rid).unwrap();
    let session = fixtures::current_session().unwrap();
    let cfg = wtm_supervisor::SupervisorConfig::new(
        session.clone(),
        &root.join("data"),
        &root.join("logs"),
        wtm_catalog::compiled()
            .unwrap()
            .catalog()
            .signatures
            .clone(),
    )
    .with_lock(wtm_supervisor::DevLockPolicy::FromEnv);
    // This helper is a process of its own: the parent's warm-up (`Sik::supervisor`) does not
    // reach it, and its session measures the first window, the stages and the activation.
    wtm_it::warm_window_probe(wtm_it::WINDOW_SERVER_BOUND);
    let sup = wtm_supervisor::Supervisor::new(cfg);
    sup.attach(&p, &rt).await.unwrap();
    let spec = helper_mode(&mode);
    // T4 and T5 read the session's HUD log (`hud.csv`): the bench's HUD log.
    let options = wtm_model::LaunchOptions {
        bench_hud_log: spec.hud,
        ..wtm_model::LaunchOptions::default()
    };
    let mut plan = d3d11tri_plan_with(&dev, &p, &session, spec.args, &shim_ref(&shim), options);
    // An experiment's Mac Driver values, applied by the supervisor's online writer at the start.
    if !spec.mac_driver.is_empty() {
        plan.prefix_ops = spec
            .mac_driver
            .iter()
            .map(|(value, data)| {
                PrefixOp::Registry(RegOp {
                    hive: Hive::User,
                    key: MAC_DRIVER_KEY.into(),
                    value: (*value).into(),
                    data: Some(RegData::Sz((*data).into())),
                })
            })
            .collect();
    }
    let name = if mode.is_empty() {
        "gamemode"
    } else {
        mode.as_str()
    };
    let started = sup.start(&plan, &io(&root, name)).await.unwrap();
    std::fs::write(root.join("game.pid"), started.pid.to_string()).unwrap();
    let id = sup.session_of(started.pid).unwrap();
    let mut key = KeyTrace::default();
    let start = Instant::now();
    // `pre`: the hand-off's signal once LaunchServices names the shim's pid (before the window).
    let mut handed_off: Option<Duration> = None;
    loop {
        key.sample();
        if mode == "pre"
            && handed_off.is_none()
            && wtm_sys::activation::bundle_id_of(started.pid).as_deref() == Some(SHIM_ID)
        {
            std::fs::write(root.join("first-window"), "1").unwrap();
            handed_off = Some(start.elapsed());
        }
        let rec = sup.journal().get(&id).ok().flatten();
        if rec.is_some_and(|r| r.first_window_at_us.is_some()) {
            if handed_off.is_none() {
                std::fs::write(root.join("first-window"), "1").unwrap();
            }
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "no window");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // An experiment: the display's capture state and the game's own windows while it runs.
    let mut watch = spec.experiment.then(Watch::default);
    let display = watch
        .as_ref()
        .and_then(|_| wtm_sys::display::frames().into_iter().next());
    let mut pids = vec![started.pid];
    let bound = spec.run_bound();
    while sup.is_running(started.pid) && start.elapsed() < bound {
        key.sample();
        if let Some(w) = watch.as_mut() {
            // The process list costs more than the window list: once a second is enough.
            if w.samples.is_multiple_of(10) {
                pids = game_pids(started.pid);
            }
            w.observe(
                display.is_some_and(|d| wtm_sys::display::is_captured(d.id)),
                &wtm_sys::windows::on_screen(),
                &pids,
            );
        }
        tokio::time::sleep(Duration::from_millis(if mode == "t7" { 10 } else { 100 })).await;
    }
    // An experiment's game that is still running at its bound is stopped here, through the
    // product's ladder, so this helper ends with its session over and its prefix drained, before
    // the host's deadline. (The host's kill reaches this helper's process group only: the game
    // leads its own, and would be left running for the case's next run to meet.) The outcome
    // says it, and the case ends at this run (`unmeasured`).
    let mut stopped_at_bound = None;
    if spec.experiment && sup.is_running(started.pid) {
        stopped_at_bound = Some(bound);
        if let Err(e) = sup.stop_session(&id, StopMode::Graceful).await {
            eprintln!("{name}: stopping the session at its {bound:?} bound: {e:?}");
        }
    }
    // T7: from the game's exit, when LaunchServices drops the shim's app (its Dock tile) and when
    // its wineserver is gone (the session's drain), each bounded at 10 s.
    let exited = Instant::now();
    let (mut dock_gone, mut server_gone) = (None, None);
    if mode == "t7" {
        let server = started.wineserver.pid;
        while exited.elapsed() < Duration::from_secs(10)
            && (dock_gone.is_none() || server_gone.is_none())
        {
            if dock_gone.is_none() && wtm_sys::activation::bundle_id_of(started.pid).is_none() {
                dock_gone = Some(exited.elapsed());
            }
            if server_gone.is_none() && !SystemOs.alive(server) {
                server_gone = Some(exited.elapsed());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let _ = std::fs::write(root.join("game-mode-key.txt"), key.text());
    let o = wait(&sup, &id).await;
    let mut kv = format!("outcome={}\n", o.outcome.key());
    if let Outcome::CleanExit { code } | Outcome::Crash { code, .. } = &o.outcome {
        kv.push_str(&format!("exit_code={code}\n"));
    }
    kv.push_str(&format!(
        "game_mode={}\nfocus={}\nleaks={}\n",
        o.game_mode.key(),
        o.focus.key(),
        o.leaks
    ));
    // A1's measures, as `run` prints them.
    let m = &o.metrics;
    for (k, v) in [
        ("first_window_ms", m.first_window_ms.map(|v| v.0)),
        ("fullscreen_ms", m.fullscreen_ms.map(|v| v.0)),
        ("frontmost_ms", m.frontmost_ms.map(|v| v.0)),
        ("game_mode_on_ms", m.game_mode_on_ms.map(|v| v.0)),
        ("activation_ms", m.activation_ms.map(|v| v.0)),
        ("hitch_ms", m.hitch_ms.map(|v| v.0)),
        ("hud_frames", m.hud_frames.map(u64::from)),
        ("steady_frames", m.steady.map(|s| u64::from(s.frames))),
        ("steady_p50_milli", m.steady.map(|s| u64::from(s.p50_milli))),
        ("steady_p99_milli", m.steady.map(|s| u64::from(s.p99_milli))),
        (
            "refresh_milli_hz",
            wtm_sys::display::displays()
                .first()
                .map(|d| u64::from(d.refresh_milli_hz)),
        ),
        ("t7_dock_gone_ms", dock_gone.map(|d| d.as_millis() as u64)),
        ("pre_handoff_ms", handed_off.map(|d| d.as_millis() as u64)),
        ("stopped_at_bound_s", stopped_at_bound.map(|d| d.as_secs())),
        (
            "t7_server_gone_ms",
            server_gone.map(|d| d.as_millis() as u64),
        ),
    ] {
        if let Some(v) = v {
            kv.push_str(&format!("{k}={v}\n"));
        }
    }
    if let Some(w) = &watch {
        kv.push_str(&w.kv(display));
    }
    std::fs::write(root.join("outcome"), &kv).unwrap();
    if spec.experiment {
        // After the outcome is written, so a drain that fails still leaves the run's measures.
        let drain = match sup.drain().await {
            Ok(d) if d.is_clean() => "clean".to_owned(),
            Ok(d) => format!("{d:?}"),
            Err(e) => format!("{e:?}"),
        };
        kv.push_str(&format!("drain={}\n", drain.replace('\n', " ")));
        std::fs::write(root.join("outcome"), kv).unwrap();
    }
}

use wtm_supervisor::journal::SessionJournal;

/// R13, A-lite: from `frontmost-host` (frontmost like the real app), activation is handed to the
/// shim without `open -b`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_feel_activation_sik() {
    let mut case = start_case!("native_feel_activation_sik", options());
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "activation", &["d3d11tri.exe"]);
    let (guard, ensured) = shim(&case, &w);
    let shim = ensured.shim.bundle.as_path().to_path_buf();
    let h = run_in_frontmost_host(&mut case, &p, &shim, "activation");
    let r = &h.host;
    eprintln!("activation: helper={:?} key={}", h.outcome, h.key);
    assert!(r.yielded, "{r:?}");
    assert!(r.activated, "the shim did not become frontmost: {r:?}");
    assert_eq!(r.focus, Some(FocusState::Frontmost), "{r:?}");
    let sup = w.supervisor(&case, &h.root);
    // Unregister and delete the shim before the case directory goes (attended run 2, row 5).
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// Whether the run says it is unattended ([`UNATTENDED`]).
fn unattended() -> bool {
    std::env::var(UNATTENDED).is_ok_and(|v| v == "1")
}

/// What one of WP-4.2's T4/T5/T7 cases ran: the host's result, gamepolicyd's log and the helper's
/// outcome keys, with the unattended assertions (identity and `FullScreenGrant`) already made.
struct TargetRun {
    host: HostResult,
    pid: i32,
    outcome: BTreeMap<String, String>,
    /// The shim was frontmost: an attended-lite run, so the target is asserted.
    attended: bool,
}

impl TargetRun {
    fn num(&self, key: &str) -> Option<u64> {
        self.outcome.get(key).and_then(|v| v.parse().ok())
    }

    fn need(&self, key: &str) -> u64 {
        self.num(key)
            .unwrap_or_else(|| panic!("no {key}= in the helper's outcome: {:?}", self.outcome))
    }
}

/// What one run under `frontmost-host` left, before any assertion.
struct Hosted {
    host: HostResult,
    /// The helper's root: `<case>/host`, or `<case>/host-<mode>` for one run of several.
    root: PathBuf,
    /// The run's `WINEPREFIX`.
    pfx: PathBuf,
    pid: i32,
    outcome: BTreeMap<String, String>,
    /// The shim was frontmost: an attended-lite run.
    attended: bool,
    /// The host's `focus=` (`unknown` when it wrote none).
    focus: &'static str,
    /// gamepolicyd's `Found game` for the shim pid.
    found_game: bool,
    /// gamepolicyd's `FullScreenGrant` for the shim pid.
    full_screen_grant: bool,
    gamepolicyd: String,
}

/// Runs the helper in `mode` under `frontmost-host` with its root named `tag`
/// ([`run_in_frontmost_host_as`]), on a prefix and a pre-warmed product shim of its own, with
/// gamepolicyd's log beside it. Asserts nothing about the run: it prints `focus=` and writes
/// `<mode>-targets.txt`, and the caller decides what the run must show.
async fn run_hosted(
    case: &mut wtm_it::WineCase,
    w: &Sik,
    mode: &str,
    tag: &str,
) -> (Hosted, ShimGuard) {
    let p = w.prefix(case, mode, &["d3d11tri.exe"]);
    let (guard, ensured) = shim(case, w);
    {
        // A case with one run keeps `<case>/prewarm`; a run of several has a root of its own.
        let root = if tag == HOST {
            case.dir().join("prewarm")
        } else {
            case.dir().join(format!("prewarm-{mode}"))
        };
        let sup = w.supervisor(case, &root);
        sup.attach(&p, &w.rt).await.unwrap();
        prewarm(&sup, &guard.writer, &ensured, &p, case.dir()).await;
        let d = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
        assert!(d.is_clean(), "{d:?}");
    }
    let gp_log = case.dir().join(format!("{mode}-gamepolicyd.log"));
    let stream = gamepolicyd_stream(&gp_log);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let shim = ensured.shim.bundle.as_path().to_path_buf();
    let h = run_in_frontmost_host_as(case, &p, &shim, mode, tag);
    tokio::time::sleep(Duration::from_millis(500)).await;
    stop_stream(stream);
    let log = std::fs::read_to_string(&gp_log).unwrap_or_default();
    let pid = h.game_pid.expect("the helper wrote game.pid");
    let attended = game_was_frontmost(&h.host);
    let focus = h.host.focus.map_or("unknown", |f| f.key());
    eprintln!(
        "{mode}: pid={pid} focus={focus} attended={attended} helper={:?} key={}",
        h.outcome, h.key
    );
    // Shown on a pass too (nextest shows a passing case's stdout only on request, so row 51 reads
    // it from the case's own file).
    let line = format!(
        "{mode}: targets_asserted={} focus={focus}\n",
        if attended { "yes" } else { "no" }
    );
    let _ = std::fs::write(case.dir().join(format!("{mode}-targets.txt")), &line);
    println!("{}", line.trim_end());
    (
        Hosted {
            found_game: found_game(&log, pid),
            full_screen_grant: granted(&log, pid, "FullScreenGrant"),
            gamepolicyd: log,
            host: h.host,
            root: h.root,
            pfx: p.pfx.as_path().to_path_buf(),
            pid,
            outcome: h.outcome,
            attended,
            focus,
        },
        guard,
    )
}

/// Runs the helper in `mode` under `frontmost-host`, with gamepolicyd's log beside it; asserts what
/// holds unattended too (gamepolicyd found the shim pid and granted it `FullScreenGrant`; the game
/// ran to a clean exit) and prints `focus=`.
async fn run_target(case: &mut wtm_it::WineCase, mode: &str) -> (TargetRun, Sik, ShimGuard) {
    let w = sik(case).await;
    let (h, guard) = run_hosted(case, &w, mode, HOST).await;
    assert!(h.found_game, "gamepolicyd log:\n{}", h.gamepolicyd);
    assert!(
        h.full_screen_grant,
        "no FullScreenGrant for the shim pid:\n{}",
        h.gamepolicyd
    );
    assert_eq!(h.host.case_exit, Some(0), "{:?}", h.host);
    assert_eq!(
        h.outcome.get("outcome").map(String::as_str),
        Some("clean_exit"),
        "{:?}",
        h.outcome
    );
    // A run where the shim never became frontmost measured none of T4/T5/T7's targets: it fails,
    // unless the run says it is unattended (CLAUDE.md rule 10: identity and FullScreenGrant only,
    // both asserted above).
    assert!(
        h.attended || unattended(),
        "{mode}: the shim was not frontmost (focus={}, activated={}), so its targets were \
         not measured; an unattended run sets {UNATTENDED}=1",
        h.focus,
        h.host.activated
    );
    (
        TargetRun {
            host: h.host,
            pid: h.pid,
            outcome: h.outcome,
            attended: h.attended,
        },
        w,
        guard,
    )
}

/// T4 (M4 exit 3, row 51): from Game Mode on + 1 s, at least 600 frames, p50 one refresh of the
/// main display (±0.5 ms), p99 at most two.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_feel_t4_steady_pacing_sik() {
    let mut case = start_case!("native_feel_t4_steady_pacing_sik", options());
    let (r, w, guard) = run_target(&mut case, "t4").await;
    if r.attended {
        let refresh = r.need("refresh_milli_hz");
        assert!(
            refresh > 0,
            "the main display reports no rate: {:?}",
            r.outcome
        );
        // One refresh in thousandths of a millisecond.
        let one = 1_000_000_000 / refresh;
        let frames = r.need("steady_frames");
        let p50 = r.need("steady_p50_milli");
        let p99 = r.need("steady_p99_milli");
        eprintln!("t4: refresh={refresh} one={one} steady_frames={frames} p50={p50} p99={p99}");
        assert!(frames >= 600, "T4 needs 600 steady frames, got {frames}");
        assert!(
            p50.abs_diff(one) <= 500,
            "p50 {p50} is not one refresh ({one})"
        );
        assert!(p99 <= 2 * one + 500, "p99 {p99} over two refreshes ({one})");
    } else {
        println!(
            "t4: unattended ({UNATTENDED}=1, focus not frontmost): identity and FullScreenGrant only"
        );
    }
    let sup = w.supervisor(&case, &case.dir().join("host"));
    let _ = (r.pid, &r.host);
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// T5 (M4 exit 3, row 51): Game Mode on at most 1 s after the window is fullscreen and frontmost,
/// and the engage hitch at most 350 ms.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_feel_t5_game_mode_sik() {
    let mut case = start_case!("native_feel_t5_game_mode_sik", options());
    let (r, w, guard) = run_target(&mut case, "t5").await;
    if r.attended {
        let on = r.need("game_mode_on_ms");
        let ready = r.need("fullscreen_ms").max(r.need("frontmost_ms"));
        let hitch = r.need("hitch_ms");
        eprintln!("t5: game_mode_on_ms={on} ready_ms={ready} hitch_ms={hitch}");
        assert_eq!(
            r.outcome.get("game_mode").map(String::as_str),
            Some("on"),
            "{:?}",
            r.outcome
        );
        assert!(
            on.saturating_sub(ready) <= 1_000,
            "Game Mode on {on} ms, more than 1 s after fullscreen and frontmost ({ready} ms)"
        );
        assert!(hitch <= 350, "the engage hitch is {hitch} ms");
    } else {
        println!(
            "t5: unattended ({UNATTENDED}=1, focus not frontmost): identity and FullScreenGrant only"
        );
    }
    let sup = w.supervisor(&case, &case.dir().join("host"));
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// The engage-hitch experiment (MILESTONES WP-4.2 task 3, row 52; `m4-native-feel.md`
/// `engage_hitch_pre_activation:`): T5's run with the activation handed to the shim before its
/// first frame (as soon as LaunchServices names its pid, before its window). Prints the hitch
/// beside when the hand-off and the window came; the sitting compares it with T5's `hitch_ms`
/// from row 51 (same Mac, same sitting). `before_first_frame: yes` needs the hand-off before the
/// first window (a borderless window presents at once).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite experiment (row 52)"]
async fn native_feel_experiment_pre_activation_sik() {
    let mut case = start_case!("native_feel_experiment_pre_activation_sik", options());
    let (r, w, guard) = run_target(&mut case, "pre").await;
    let handoff = r.num("pre_handoff_ms");
    let window = r.num("first_window_ms");
    println!(
        "engage_hitch_pre_activation: hitch_ms={:?} game_mode_on_ms={:?} handoff_ms={handoff:?} \
         first_window_ms={window:?} before_first_frame={} attended={}",
        r.num("hitch_ms"),
        r.num("game_mode_on_ms"),
        match (handoff, window) {
            (Some(h), Some(w)) if h < w => "yes",
            (Some(_), Some(_)) => "no",
            _ => "unknown",
        },
        r.attended
    );
    let sup = w.supervisor(&case, &case.dir().join("host"));
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// T7 (M4 exit 3, row 51): after the game's own exit, its app leaves LaunchServices (the Dock
/// tile) within 1 s and its wineserver within 5 s, and nothing leaks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_feel_t7_quit_sik() {
    let mut case = start_case!("native_feel_t7_quit_sik", options());
    let (r, w, guard) = run_target(&mut case, "t7").await;
    if r.attended {
        let dock = r.need("t7_dock_gone_ms");
        let server = r.need("t7_server_gone_ms");
        eprintln!("t7: dock_gone_ms={dock} server_gone_ms={server}");
        assert!(dock <= 1_000, "the Dock tile stayed {dock} ms");
        assert!(server <= 5_000, "the wineserver stayed {server} ms");
        assert_eq!(r.num("leaks"), Some(0), "{:?}", r.outcome);
    } else {
        println!(
            "t7: unattended ({UNATTENDED}=1, focus not frontmost): identity and FullScreenGrant only"
        );
    }
    let sup = w.supervisor(&case, &case.dir().join("host"));
    finish_after(case, &sup, &w.rt, move || drop(guard)).await;
}

/// Ends a display capture a case left behind: on drop, if the main display is still captured
/// after 5 s, every process of the case is killed (a capture ends with the process that holds
/// it), and the case says so.
///
/// **Why the capture experiment runs under `frontmost-host`.** The Mac driver captures the
/// displays only while its app is active. In the shipped Sikarugir 11.0_1 `winemac.so` (sha256
/// `24b1744b…cf1e97be`), the method that calls `CGCaptureAllDisplays` for a fullscreen window
/// (at 0x6890) returns at once unless the `CaptureDisplaysForFullscreen` flag is set (0x68ab) and
/// `[NSApp isActive]` answers yes (0x68c1–0x68d0); and a fullscreen window's level is
/// `CGShieldingWindowLevel() + 1` while `areDisplaysCaptured` and 26 otherwise (0x1723c–0x17259),
/// plus one for a `floating` window (0x17269–0x17277). Nothing makes a game started from the
/// test process the active app (`focus=cli`), so row 52's first run did not capture.
struct CaptureGuard {
    id: u32,
    case_dir: PathBuf,
}

impl CaptureGuard {
    /// Whether the display is free of a capture within `wait` (blocks: 100 ms polls).
    fn released(&self, wait: Duration) -> bool {
        let t0 = Instant::now();
        while wtm_sys::display::is_captured(self.id) && t0.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(100));
        }
        !wtm_sys::display::is_captured(self.id)
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        if self.released(Duration::from_secs(5)) {
            return;
        }
        eprintln!("restore guard: the display is still captured; ending the case's processes");
        for p in SystemOs.processes().unwrap_or_default() {
            let exe = wtm_sys::procinfo::path(p.pid).ok();
            if !p.zombie && case_process(&p.args, exe.as_deref(), &self.case_dir) {
                SystemOs.signal(p.pid, wtm_supervisor::os::Sig::Kill);
            }
        }
    }
}

/// `CaptureDisplaysForFullscreen` in a `user.reg`: its string, `unset`, or `unread` (no hive to
/// read). The wineserver writes the hive when it exits, which the helper's drain has waited for.
fn capture_value_in(user_reg: &Path) -> String {
    match wtm_prefix::OfflineHive::load(user_reg) {
        Ok(h) => match h.get(MAC_DRIVER_KEY, CAPTURE_VALUE) {
            Some(RegData::Sz(v)) => v,
            Some(other) => format!("{other:?}"),
            None => "unset".to_owned(),
        },
        Err(_) => "unread".to_owned(),
    }
}

/// Runs the helper in an experiment `mode` under `frontmost-host` (a prefix, a shim and a helper
/// root of its own, so a case can make several runs), prints the run's line under `key`, and
/// **panics if the run was not measured** ([`unmeasured`]: the helper did not exit 0, the game
/// did not exit cleanly, the drain was not clean, or the game was never frontmost and the run
/// does not say it is unattended).
///
/// The panic comes after the line is printed and kept, and before the case can make another run
/// or `finish`. So a case never runs a game beside one an earlier run left (the host's deadline
/// kills the helper's process group only, and the next hand-off would go to the first running
/// app with the shim's bundle id), and a case that failed keeps its directory: the helper's log,
/// the session's `wine.log`, gamepolicyd's log and the lines (`WineCase::finish` deletes it on a
/// clean sweep; its drop deletes nothing). The panic unwinds through the case's [`CaptureGuard`]
/// and its `WineCase`, which end what the run left.
///
/// gamepolicyd's `Found game` and `FullScreenGrant` are in the line and not asserted: what they
/// are with the displays captured is one of the experiment's answers.
async fn run_experiment(case: &mut wtm_it::WineCase, w: &Sik, key: &str, mode: &str) {
    let (h, guard) = run_hosted(case, w, mode, &format!("host-{mode}")).await;
    // The case's next run writes its own shim under the same slug: this one goes first
    // (unregistered, then deleted; `lsregister` blocks).
    tokio::task::block_in_place(move || drop(guard));
    let wine_log = std::fs::read_to_string(h.root.join("sessions").join(mode).join("wine.log"))
        .unwrap_or_default();
    let line = experiment_line(
        key,
        &LineFacts {
            outcome: &h.outcome,
            vsync: app_kv(&wine_log, "vsync").as_deref(),
            fps: app_kv(&wine_log, "fps").as_deref(),
            capture_value: &capture_value_in(&h.pfx.join("user.reg")),
            found_game: h.found_game,
            full_screen_grant: h.full_screen_grant,
            focus: h.focus,
            attended: h.attended,
        },
    );
    // Kept beside the run's `<mode>-targets.txt` (a passing case's stdout is shown only on
    // request).
    let _ = std::fs::write(
        case.dir().join(format!("{mode}-line.txt")),
        format!("{line}\n"),
    );
    println!("{line}");
    if let Some(why) = unmeasured(&h.host, &h.outcome, unattended()) {
        panic!(
            "{mode}: {why}. The case ends at this run, before its next run and before `finish`, \
             and keeps its directory {}: host {:?}, outcome {:?}",
            case.dir().display(),
            h.host,
            h.outcome
        );
    }
}

/// `CaptureDisplaysForFullscreen` against Wine's raised borderless window (MILESTONES WP-4.2
/// task 3, row 52; `m4-native-feel.md` `capture_displays`): four runs of `d3d11tri --borderless`
/// under `frontmost-host`, without and with the Mac Driver value, first with the program's vsync
/// on and then with `--vsync 0`. Each line says whether the display was captured, where the
/// game's own window was and on which layer, and the session's Game Mode, steady state and engage
/// hitch. Tearing is the user's eyes, asked for each pair once all four runs were measured.
///
/// The first run that is not measured ends the case ([`run_experiment`]), and so does a display
/// still captured after a run's clean end. nextest's bound for this case
/// (`.config/nextest.toml`) is sized for four runs at the host's deadline (`case_bound`), so the
/// case's own teardown always comes before nextest's kill, which would skip it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite experiment (row 52)"]
async fn native_feel_experiment_capture_displays_sik() {
    let mut case = start_case!("native_feel_experiment_capture_displays_sik", options());
    let id = wtm_sys::display::active_ids()
        .into_iter()
        .next()
        .expect("a display");
    let guard = CaptureGuard {
        id,
        case_dir: case.dir().to_path_buf(),
    };
    let w = sik(&case).await;
    let order: Vec<String> = CAPTURE_RUNS
        .iter()
        .enumerate()
        .map(|(i, (key, _))| format!("{} {key}", i + 1))
        .collect();
    println!("capture_displays_runs: {}", order.join("; "));
    for (key, mode) in CAPTURE_RUNS {
        run_experiment(&mut case, &w, key, mode).await;
        // The run's helper drained its prefix, so the game that could hold a capture is gone. A
        // display still captured now would be in the next run's answer.
        assert!(
            tokio::task::block_in_place(|| guard.released(Duration::from_secs(5))),
            "{mode}: the main display is still captured 5 s after the run's clean end; the case \
             ends here and keeps its directory {}",
            case.dir().display()
        );
    }
    println!("capture_displays_tearing_vsync_on: (eyes) did run 1 or run 2 tear? (vsync on)");
    println!("capture_displays_tearing_vsync_off: (eyes) did run 3 or run 4 tear? (vsync off)");
    let sup = w.supervisor(&case, case.dir());
    finish(case, &sup, &w.rt).await;
}

/// Fullscreen on the built-in panel (row 52; `m4-native-feel.md` `notch`): the bounds of the
/// game's own window against the display's frame, with the game frontmost (does Wine's raised
/// window cover the notch's band?). What the notch hides is the user's eyes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite experiment (row 52)"]
async fn native_feel_experiment_notch_sik() {
    let mut case = start_case!("native_feel_experiment_notch_sik", options());
    let w = sik(&case).await;
    run_experiment(&mut case, &w, "notch", "notch").await;
    println!("notch_hidden: (eyes) does the notch hide part of the picture?");
    let sup = w.supervisor(&case, case.dir());
    finish(case, &sup, &w.rt).await;
}
