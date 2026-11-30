//! WP-3.7's unattended target gates (ARCHITECTURE §11.1, MILESTONES WP-3.7 accept line 2): each
//! case asserts one budget through the product core on Sikarugir 11.0_1,
//! `cargo xtask it -- -E 'test(targets_t1) | test(targets_t2) | test(targets_t3) | test(targets_t7)
//! | test(targets_t8)'`.
//!
//! | Case | Target | Budget | What is timed |
//! |---|---|---|---|
//! | `targets_t1_*` | "Add game" to a ready prefix | ≤ 1 s | `game add`, then `prefix create` from the ready template (`hello64.exe`) |
//! | `targets_t2_*` | Play → Windows process running, warm server | ≤ 0.5 s | `game warm`, then `run` to the program's own first output |
//! | `targets_t3_*` | Play → Windows process running, cold server | ≤ 1.8 s | `run` on a prefix with no server, to the program's own first output |
//! | `targets_t7_*` | Quit | Dock gone ≤ 1 s, wineserver gone ≤ 5 s, 0 leaks | a windowed DirectShim game that ends by itself |
//! | `targets_t8_*` | Crash | classified ≤ 4 s, never a hang | `crashtest.exe` on a cold server (`elapsed_ms`) |
//!
//! **Why not `spawn_ms` alone for T2 and T3.** `spawn_ms` (§16.5) stops at the loader's spawn, which
//! takes tens of milliseconds whatever the server is doing (21 and 74 ms in WP-3.2's table), so a
//! cold start would pass T3 with Wine not yet started. The budget says "Windows process running",
//! so these cases read the clock when the program's first flushed line reaches `wine.log`
//! ([`FIRST_LINE`]: `nowindow.exe` flushes it early in `main`; `hello64.exe` is no use here,
//! because `_IOLBF` is full buffering on the Windows CRT and its first bytes leave at its exit),
//! and also assert `spawn_ms`, the frozen key.
//!
//! **The root:** `$DEV/it/cache/targets` (`WTM_TARGETS_DATA` overrides it), kept across runs for
//! its template only, like `e2e_support`'s: the first case builds the template once, which no
//! budget counts. Each case lays its own program down under its own title, so a rerun finds the
//! same game on the same prefix. Only `targets_t1_*` needs a new game per attempt, and it removes
//! what it made. A budget that fails stays a failure: rerun once before calling it a defect, as
//! WP-3.6 says of T3n, because a Rosetta AOT eviction (R25) or another process costs time here.
//! Each line goes to stderr and to `$DEV/it/<run>/targets.txt`.
#![cfg(feature = "wine-it")]

mod e2e_support;

use e2e_support::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use wintomac_core::CoreApi;
use wintomac_core::api::{
    AddLocalGame, PlanTarget, PrefixCreateRequest, PrefixCreateTarget, PrefixTarget, RunRequest,
};
use wtm_model::*;
use wtm_supervisor::journal::SessionJournal as _;
use wtm_supervisor::os::{Os, SystemOs};

const T1_BUDGET_MS: u128 = 1_000;
const T2_BUDGET_MS: u128 = 500;
const T3_BUDGET_MS: u128 = 1_800;
const T7_DOCK_BUDGET_MS: u128 = 1_000;
const T7_SERVER_BUDGET_MS: u128 = 5_000;
const T8_BUDGET_MS: u64 = 4_000;

/// `T1` attempts: a budget of one clone is asserted on each, not on an average.
const T1_ATTEMPTS: usize = 3;

/// The program T2 and T3 start, and its arguments: it ends by itself a second later.
const PROGRAM: &str = "nowindow.exe";
const PROGRAM_ARGS: [&str; 3] = ["--seconds", "1", "--quiet"];

/// The first line [`PROGRAM`] flushes, from `main`: the Windows process is running.
const FIRST_LINE: &str = "seconds=1";

fn live(pid: i32) -> bool {
    matches!(SystemOs.process(pid), Ok(Some(p)) if !p.zombie)
}

/// The kept data root, with a core over the case's supervisor.
async fn targets_world(case: &mut wtm_it::WineCase) -> World {
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let data = std::env::var_os("WTM_TARGETS_DATA")
        .filter(|v| !v.is_empty())
        .map_or_else(|| dev_dir().join("it/cache/targets"), PathBuf::from);
    let w = world_at(case, catalog, Vec::new(), data).await;
    unregister_leftovers(&w);
    w
}

/// Builds the runtime's template in the root, once; the budgets start at a ready prefix.
async fn ready_template(w: &World) {
    let t = Instant::now();
    let job = w
        .core
        .template_build(w.rt.spec.artifact.id.clone(), false)
        .await
        .expect("template build");
    tokio::time::timeout(Duration::from_secs(240), w.core.job_wait(job.job))
        .await
        .expect("the template ended in time")
        .expect("template");
    eprintln!("template ready in {:?}", t.elapsed());
}

/// A copy of the test app `name` at a path no worktree or run changes (`<root>/programs/<dir>/`):
/// the library keys a local game by its exe.
fn program(w: &World, dir: &str, name: &str) -> PathBuf {
    let src = wtm_it::testapp(name).unwrap_or_else(|e| panic!("{e} (run `cargo xtask testapps`)"));
    let to = w.data.join("programs").join(dir);
    std::fs::create_dir_all(&to).unwrap();
    let dst = to.join(name);
    std::fs::copy(&src, &dst).unwrap();
    dst
}

/// One line of the record (`$DEV/it/<run>/targets.txt`).
fn record(case: &wtm_it::WineCase, line: &str) {
    use std::io::Write as _;
    let line = format!("{line} focus={}", case.focus().key());
    eprintln!("{line}");
    let path = dev_dir()
        .join("it")
        .join(wtm_it::run_id())
        .join("targets.txt");
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// `run <game> -- <args>`, keeping the clock from before the call.
struct Played {
    session: SessionId,
    log: PathBuf,
    played_at: Instant,
    /// How long `Core::run` took: everything before the spawn, and the spawn.
    run_ms: u128,
    leader: Option<ProcRef>,
    wineserver: Option<ProcRef>,
}

async fn play(w: &World, game: &GameId, args: &[&str], timeout_s: u32) -> Played {
    let played_at = Instant::now();
    let s = w
        .core
        .run(RunRequest {
            target: PlanTarget::Game(game.clone()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(timeout_s),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        })
        .await
        .unwrap_or_else(|e| panic!("run {game}: {e:?}"));
    let run_ms = played_at.elapsed().as_millis();
    let rec = w
        .sup
        .journal()
        .get(&s.session)
        .ok()
        .flatten()
        .expect("the session is journaled");
    Played {
        session: s.session,
        log: rec.log.as_path().to_path_buf(),
        played_at,
        run_ms,
        leader: rec.leader,
        wineserver: rec.wineserver,
    }
}

/// When `needle` reached `log` (polled every 2 ms), at most `within` after `from`.
async fn line_at(log: &Path, needle: &str, from: Instant, within: Duration) -> Option<Instant> {
    while from.elapsed() < within {
        if std::fs::read_to_string(log).is_ok_and(|t| t.contains(needle)) {
            return Some(Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    None
}

async fn outcome_of(w: &World, p: &Played, timeout_s: u32) -> wintomac_core::api::RunReport {
    tokio::time::timeout(
        Duration::from_secs(u64::from(timeout_s) + 60),
        w.core.session_wait(p.session.clone()),
    )
    .await
    .expect("the session ended in time")
    .expect("session_wait")
}

/// Waits (at most 10 s) until the server of the last run has gone, so the next run starts cold.
async fn server_gone(p: &Played) {
    let Some(server) = &p.wineserver else {
        return;
    };
    let t = Instant::now();
    while live(server.pid) {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "the wineserver {} outlived its session by 10 s",
            server.pid
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The prefix a run made, for the case's sweep.
fn sweep_prefix_of(w: &World, case: &mut wtm_it::WineCase, session: &SessionId) {
    let rec = w
        .sup
        .journal()
        .get(session)
        .ok()
        .flatten()
        .expect("the session is journaled");
    w.register_prefix(case, &rec.prefix);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
}

/// T1: `game add`, then the game's prefix from the ready template.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn targets_t1_add_game_to_a_ready_prefix() {
    let mut case = start_case!("targets_t1_add_game_to_a_ready_prefix");
    let w = targets_world(&mut case).await;
    ready_template(&w).await;
    let run = wtm_it::run_id();
    let mut took = Vec::new();
    for attempt in 0..T1_ATTEMPTS {
        let exe = program(&w, &format!("t1-{attempt}"), "hello64.exe");
        let t = Instant::now();
        let g = w
            .core
            .game_add_local(AddLocalGame {
                exe: exe.display().to_string(),
                title: Some(format!("T1 {run} {attempt}")),
            })
            .await
            .unwrap_or_else(|e| panic!("game add: {e:?}"));
        let job = w
            .core
            .prefix_create(PrefixCreateRequest {
                target: PrefixCreateTarget::Game(g.id.clone()),
                runtime: None,
            })
            .await
            .unwrap_or_else(|e| panic!("prefix create: {e:?}"));
        w.core
            .job_wait(job.job)
            .await
            .unwrap_or_else(|e| panic!("prefix create: {e:?}"));
        took.push(t.elapsed().as_millis());
        let gone = w
            .core
            .prefix_delete(PrefixTarget::Game(g.id.clone()), false)
            .await
            .expect("prefix delete");
        w.core.job_wait(gone.job).await.expect("prefix delete");
        let gone = w.core.game_remove(g.id, false).await.expect("game remove");
        w.core.job_wait(gone.job).await.expect("game remove");
    }
    let worst = took.iter().copied().max().unwrap_or(u128::MAX);
    record(
        &case,
        &format!("T1: add_ms={took:?} worst_ms={worst} budget_ms={T1_BUDGET_MS}"),
    );
    w.finish(case).await;
    assert!(worst <= T1_BUDGET_MS, "T1: {took:?} ms");
}

/// T2: Play on a warmed prefix, to the program's own output.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn targets_t2_warm_play() {
    let mut case = start_case!("targets_t2_warm_play");
    let w = targets_world(&mut case).await;
    ready_template(&w).await;
    let exe = program(&w, "t2", PROGRAM);
    let id = w.add(&exe, "T2 play").await;
    // The first run makes the prefix and the shim, and pre-warms the bundle: not T2's cost.
    let first = play(&w, &id, &PROGRAM_ARGS, 60).await;
    let r = outcome_of(&w, &first, 60).await;
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 }, "{r:?}");
    sweep_prefix_of(&w, &mut case, &first.session);
    server_gone(&first).await;

    w.core.game_warm(id.clone()).await.expect("game warm");
    let warmed = play(&w, &id, &PROGRAM_ARGS, 60).await;
    let output = line_at(
        &warmed.log,
        FIRST_LINE,
        warmed.played_at,
        Duration::from_secs(30),
    )
    .await
    .map(|at| at.duration_since(warmed.played_at).as_millis());
    let r = outcome_of(&w, &warmed, 60).await;
    server_gone(&warmed).await;
    record(
        &case,
        &format!(
            "T2: play_to_output_ms={output:?} run_ms={} spawn_ms={} budget_ms={T2_BUDGET_MS} \
             outcome={}",
            warmed.run_ms,
            r.spawn.0,
            r.outcome.key()
        ),
    );
    w.finish(case).await;
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 }, "{r:?}");
    assert!(u128::from(r.spawn.0) <= T2_BUDGET_MS, "spawn_ms: {r:?}");
    let ms = output.expect("the program flushed its line");
    assert!(ms <= T2_BUDGET_MS, "T2: {ms} ms");
}

/// T3: Play on a prefix with no server, to the program's own output.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn targets_t3_cold_play() {
    let mut case = start_case!("targets_t3_cold_play");
    let w = targets_world(&mut case).await;
    ready_template(&w).await;
    let exe = program(&w, "t3", PROGRAM);
    let id = w.add(&exe, "T3 play").await;
    let first = play(&w, &id, &PROGRAM_ARGS, 60).await;
    let r = outcome_of(&w, &first, 60).await;
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 }, "{r:?}");
    sweep_prefix_of(&w, &mut case, &first.session);
    server_gone(&first).await;

    let cold = play(&w, &id, &PROGRAM_ARGS, 60).await;
    let output = line_at(
        &cold.log,
        FIRST_LINE,
        cold.played_at,
        Duration::from_secs(30),
    )
    .await
    .map(|at| at.duration_since(cold.played_at).as_millis());
    let r = outcome_of(&w, &cold, 60).await;
    server_gone(&cold).await;
    record(
        &case,
        &format!(
            "T3: play_to_output_ms={output:?} run_ms={} spawn_ms={} budget_ms={T3_BUDGET_MS} \
             outcome={}",
            cold.run_ms,
            r.spawn.0,
            r.outcome.key()
        ),
    );
    w.finish(case).await;
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 }, "{r:?}");
    assert!(u128::from(r.spawn.0) <= T3_BUDGET_MS, "spawn_ms: {r:?}");
    let ms = output.expect("the program flushed its line");
    assert!(ms <= T3_BUDGET_MS, "T3: {ms} ms");
}

/// The bundle id of the shim a session ran through (`shims/<slug>-<rt8>.app`, §11.2).
fn shim_bundle_id(w: &World, session: &SessionId) -> String {
    let rec = w.sup.journal().get(session).ok().flatten();
    let Some(LaunchModel::DirectShim { bundle }) = rec.map(|r| r.launch_model) else {
        panic!("the session did not run through a DirectShim");
    };
    let stem = bundle
        .as_path()
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("a bundle name")
        .to_owned();
    let (slug, _rt8) = stem.rsplit_once('-').expect("<slug>-<rt8>");
    format!("io.github.dsgallups.jmac.lib.{slug}")
}

/// Whether LaunchServices still lists an app with `bundle_id` (the Dock's tile): one system-tool
/// call (`lsappinfo find`, through `wtm-sys`'s reader, unit-tested on macOS 26's and 27's forms),
/// bounded.
fn listed(bundle_id: &str) -> bool {
    wtm_sys::activation::ls_find(&format!("bundleid={bundle_id}"), Duration::from_secs(5))
        .is_ok_and(|asns| !asns.is_empty())
}

/// T7: the game ends by itself; its Dock tile, its server and every process go in time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn targets_t7_quit() {
    let mut case = start_case!("targets_t7_quit");
    let w = targets_world(&mut case).await;
    ready_template(&w).await;
    let exe = program(&w, "t7", "d3d11tri.exe");
    let title = "T7 tri";
    let id = w.add(&exe, title).await;
    // Long enough to outlive Wine's check-in with LaunchServices (+1.65–1.9 s, "M2 sitting 1" item
    // 5): the tile has to exist before its going can be timed.
    let args = ["--frames", "480", "--width", "320", "--height", "180"];
    let first = play(&w, &id, &args, 60).await;
    let r = outcome_of(&w, &first, 60).await;
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 }, "{r:?}");
    sweep_prefix_of(&w, &mut case, &first.session);
    server_gone(&first).await;

    let bundle = shim_bundle_id(&w, &first.session);
    let run = play(&w, &id, &args, 60).await;
    let leader = run.leader.expect("a leader").pid;
    let server = run.wineserver.expect("a wineserver").pid;
    let mut seen_listed = false;
    let mut pass_at = None;
    let mut exited_at = None;
    let mut dock_gone = None;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        if pass_at.is_none()
            && std::fs::read_to_string(&run.log).is_ok_and(|t| t.contains("PASS d3d11"))
        {
            pass_at = Some(Instant::now());
        }
        let on = listed(&bundle);
        seen_listed |= on;
        if exited_at.is_none() && !live(leader) {
            exited_at = Some(Instant::now());
        }
        if exited_at.is_some() && !on {
            dock_gone = Some(Instant::now());
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let exited = exited_at.expect("the game ended");
    while live(server) && exited.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let server_ms = exited.elapsed().as_millis();
    let r = outcome_of(&w, &run, 60).await;
    let rec = w.sup.journal().get(&run.session).ok().flatten();
    let leaks = rec.and_then(|x| x.outcome).map(|o| o.leaks);
    let dock_ms = dock_gone
        .zip(pass_at)
        .map(|(d, p)| d.saturating_duration_since(p).as_millis());
    record(
        &case,
        &format!(
            "T7: dock_gone_ms={dock_ms:?} server_gone_ms={server_ms} leaks={leaks:?} \
             budget_dock_ms={T7_DOCK_BUDGET_MS} budget_server_ms={T7_SERVER_BUDGET_MS} outcome={}",
            r.outcome.key()
        ),
    );
    w.finish(case).await;
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 }, "{r:?}");
    assert!(seen_listed, "LaunchServices never listed {bundle}");
    let dock_ms = dock_ms.expect("the tile went after the game's last line");
    assert!(dock_ms <= T7_DOCK_BUDGET_MS, "T7 Dock: {dock_ms} ms");
    assert!(
        server_ms <= T7_SERVER_BUDGET_MS,
        "T7 server: {server_ms} ms"
    );
    assert_eq!(leaks, Some(0), "T7: leaked processes");
}

/// T8: a crash is classified in time, on the first run and on a cold server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn targets_t8_crash() {
    let mut case = start_case!("targets_t8_crash");
    let w = targets_world(&mut case).await;
    ready_template(&w).await;
    let exe = program(&w, "t8", "crashtest.exe");
    let id = w.add(&exe, "T8 crash").await;
    let first = play(&w, &id, &[], 30).await;
    let warmed = outcome_of(&w, &first, 30).await;
    assert!(
        matches!(warmed.outcome, Outcome::Crash { .. }),
        "{warmed:?}"
    );
    sweep_prefix_of(&w, &mut case, &first.session);
    server_gone(&first).await;

    let cold = play(&w, &id, &[], 30).await;
    let r = outcome_of(&w, &cold, 30).await;
    server_gone(&cold).await;
    record(
        &case,
        &format!(
            "T8: elapsed_ms={} first_run_ms={} budget_ms={T8_BUDGET_MS} outcome={}",
            r.elapsed.0,
            warmed.elapsed.0,
            r.outcome.key()
        ),
    );
    w.finish(case).await;
    assert!(matches!(r.outcome, Outcome::Crash { .. }), "{r:?}");
    assert!(warmed.elapsed.0 <= T8_BUDGET_MS, "T8: {warmed:?}");
    assert!(r.elapsed.0 <= T8_BUDGET_MS, "T8: {r:?}");
}
