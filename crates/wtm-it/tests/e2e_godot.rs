//! WP-3.6 task 3: Godot 4.7.2 runs one godot-benchmarks scene with `--rendering-driver d3d12` and
//! `vulkan`, `-- --run-benchmarks --save-json` (`catalog/testgames.toml` `godot-benchmarks-*`),
//! windowed, through the product (`game add`, then `wintomac run <game> --renderer R -- <args>`).
//! `cargo xtask it -- -E 'test(e2e_godot_d3d12_benchmarks) | test(e2e_godot_vulkan_benchmarks)'`.
//!
//! - **Import.** The project is imported first (`--headless --import --path .`: no window, no
//!   GPU; Godot exits when it is done), once per game directory (a marker records a clean
//!   import; the directory is kept in `$DEV/it/cache/e2e`, see `e2e_support`). A cold import took
//!   10–55 s under Wine here, close to the first-window deadline (60 s), so a run the supervisor
//!   stopped as `no_window` is run again (the import continues where it stopped), at most
//!   [`IMPORT_RUNS`] times.
//! - **Benchmark.** `--windowed --resolution 1024x640 --max-fps 60` and one 5 s scene
//!   (`rendering/culling/basic_cull`, [`GODOT_BASIC_CULL_5S`]; the suite case's 20 s scene of
//!   decision 15 (a) is not this case's): 300 frames (§19 windowed budget). Godot exits when the
//!   scene is done; `--save-json=benchmark.json` lands in the game directory (the working
//!   directory). Each run stops at what is left of the case's bound (`World::run`), so a hung
//!   Godot is stopped by the supervisor, not by nextest's kill, which would orphan its Wine tree.
//!   A cold root that leaves too little for the scene fails, and the message says so.
//! - **What is asserted:** a clean exit with a first window (the case waits for a desktop Space
//!   before it launches, `e2e_support`); the results file with the scene's
//!   result; the driver Godot reports (`D3D12 11_0 - Forward+ - Using Device …` /
//!   `Vulkan 1.2… - Forward+ - Using Device …`); `VK_DRIVER_FILES` → the MoltenVK 1.4.2 ICD
//!   (D3D12 is Wine's vkd3d over Vulkan, Vulkan is winevulkan). On Vulkan Godot draws, and the GPU
//!   time is a real frame time. On D3D12 it does not: Wine's vkd3d on Sikarugir 11.0 fails
//!   Godot's pipelines (`Create(Graphics|Compute)PipelineState failed`), and Godot's log says it
//!   refused the draws (`wtm_diag::testgames::godot_refused_draws`, never zero in the runs
//!   checked, and not a fixed count: 613 in most, 611 in a cold one). The
//!   case asserts that recorded state ([`D3D12_VKD3D_WINE_DRAWS`]) and fails on a change either
//!   way, as the canary matrix does with an unexpected PASS. The D3D12 GPU time is printed, not
//!   asserted: it was 6.1e10–4.8e12 ms in five runs and 0.13–0.21 ms in two, so it says
//!   nothing.
//!   **So a green D3D12 case says the route runs and the state is unchanged, not that D3D12
//!   works:** Godot D3D12 titles draw nothing on Wine vkd3d.
//! - **The renderer the plan records.** `--renderer vkd3d-wine|winevulkan` is passed, and the
//!   case reports what the plan chose. Until the scan read past 64 MiB it found no API in
//!   Godot (whose names sit at ~117 MB), so `--renderer` had no effect (contract-changes "WP-3.6"
//!   CCR-3.6-3). It now reads every section of the exe and takes a Godot 4 build's API from its
//!   `--rendering-driver`, so the plan keeps the forced renderer (`vkd3d-wine` on D3D12,
//!   `winevulkan` on Vulkan), and the case asserts it ([`PLANNER_SEES_GODOT_APIS`]). Both are
//!   env-only builtins whose one effect, `VK_DRIVER_FILES`, is the lane's default driver, so
//!   Godot's launch is the one it was; a renderer not yet validated on this Mac may first run its
//!   §10.6 canary probe in a throwaway clone (the import run, with no driver, plans no renderer).
#![cfg(feature = "wine-it")]

mod e2e_support;

use e2e_support::*;
use std::time::Instant;
use wtm_diag::testgames::{
    GODOT_BASIC_CULL_5S, GODOT_IMPORT_ARGS, GODOT_IMPORTED_DIR, godot_device, godot_refused_draws,
    godot_results,
};
use wtm_model::Outcome;

/// How many import runs a cold project may take.
const IMPORT_RUNS: usize = 3;
/// The deadline of one import run.
const IMPORT_TIMEOUT_S: u32 = 150;
/// The windowed benchmark's own arguments (§19 windowed budget: 60 fps × 5 s = 300 frames).
const WINDOWED: [&str; 5] = ["--windowed", "--resolution", "1024x640", "--max-fps", "60"];

/// Whether Godot's D3D12 driver draws on Wine's vkd3d (Sikarugir 11.0_1, MoltenVK 1.4.2):
/// measured 2026-11-03, no (Godot refuses every draw: its pipelines fail to build). Flip it, and
/// record the godot recipe's `[[tested]]` row, when it does.
const D3D12_VKD3D_WINE_DRAWS: bool = false;
/// Whether the library's scan finds Godot's graphics APIs, so that `--renderer` selects a chain:
/// measured 2026-11-03, no (CCR-3.6-3); yes since the streamed scan, which takes a Godot 4
/// build's API from its `--rendering-driver` (fix/m4-godot-planner-flip, WP-4.1 tasks 12–13).
const PLANNER_SEES_GODOT_APIS: bool = true;

async fn bench(game_id: &str, renderer: &str, driver: &str) {
    let started = Instant::now();
    let name = format!("e2e_godot_{driver}_benchmarks");
    let mut case = start_case!(&name);
    let game = test_game(game_id);
    let bench = game.benchmark.clone().expect("a benchmark spec");
    let w = world(&mut case, &game).await;
    unregister_leftovers(&w);
    let dir = w.assemble(&game);
    assert!(
        dir.dir.join("project.godot").is_file(),
        "the project beside the exe"
    );
    let id = w.add(&dir.exe, &game.title).await;

    // The import (no window; see the module docs), once per game directory: a clean import
    // leaves a marker, so a kept directory is not imported again.
    let marker = dir.dir.join(".wintomac-godot-imported");
    let mut imported = marker.is_file().then_some(0);
    for n in 1..=IMPORT_RUNS {
        if imported.is_some() {
            break;
        }
        if run_deadline_s(IMPORT_TIMEOUT_S, started.elapsed()) == 0 {
            break;
        }
        let (r, rec) = w
            .run(
                &id,
                None,
                GODOT_IMPORT_ARGS.iter().map(|s| (*s).to_owned()).collect(),
                IMPORT_TIMEOUT_S,
                started,
            )
            .await;
        w.register_prefix(&mut case, &rec.prefix);
        let done = dir.dir.join(GODOT_IMPORTED_DIR).is_dir();
        eprintln!(
            "import run {n}: outcome={} imported={done}",
            r.outcome.key()
        );
        if done && r.outcome == (Outcome::CleanExit { code: 0 }) {
            std::fs::write(&marker, b"imported by e2e_godot\n").unwrap();
            imported = Some(n);
            break;
        }
        if !matches!(r.outcome, Outcome::NoWindow | Outcome::CleanExit { .. }) {
            break;
        }
    }

    // The benchmark. The directory is kept across runs: only this run's results count.
    let results_file = dir.dir.join("benchmark.json");
    if let Err(e) = std::fs::remove_file(&results_file) {
        assert!(e.kind() == std::io::ErrorKind::NotFound, "{e}");
    }
    let space_at_launch = wait_for_desktop_space(&game.title, started).await;
    // The 5 s scene of its own, not the suite case's 20 s `benchmark.args` (decision 15 (a)).
    let mut a: Vec<&str> = WINDOWED.to_vec();
    a.extend(GODOT_BASIC_CULL_5S);
    assert!(
        run_deadline_s(bench.timeout_s, started.elapsed()) > 0,
        "{name}: nothing of the {CASE_BOUND:?} bound is left for the benchmark"
    );
    let (report, rec) = w
        .run(
            &id,
            Some(renderer),
            args(&game, &a),
            bench.timeout_s,
            started,
        )
        .await;
    w.register_prefix(&mut case, &rec.prefix);
    let space_owner = fullscreen_space_owner(&game.title).or(space_at_launch);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    let log = wine_log(&rec);
    let results = std::fs::read_to_string(&results_file);
    let icd = moltenvk_icd_ok(&rec);
    let planned = rec.renderer.clone();
    w.finish(case).await;

    assert_ne!(
        report.outcome,
        Outcome::StoppedByUser,
        "{name}: Godot was stopped at the run's deadline, before the scene ended (see `run \
         deadline` above): a hung game, or a cold root that left too little of the case's bound"
    );
    let n = imported.expect("the project was imported");
    let device = godot_device(&log).expect("Godot reported its rendering driver");
    eprintln!("{}", device.line);
    let results = godot_results(&results.expect("--save-json wrote benchmark.json"))
        .expect("benchmark.json parses");
    let scene = results
        .benchmarks
        .iter()
        .find(|b| b.name == "Basic Cull")
        .expect("the Basic Cull result");
    let refused = godot_refused_draws(&log);
    eprintln!(
        "{name}: engine={} driver={} planner_renderer={} render_cpu_ms={:?} render_gpu_ms={:?} \
         time_ms={:?} refused_draws={refused} import_runs={n} \
         outcome={} elapsed_ms={}",
        results.engine_version,
        device.driver,
        planned.as_ref().map_or("none", |r| r.as_str()),
        scene.render_cpu_ms,
        scene.render_gpu_ms,
        scene.time_ms,
        report.outcome.key(),
        report.elapsed.0
    );
    assert_eq!(
        report.outcome,
        Outcome::CleanExit { code: 0 },
        "Godot ran the scene and quit"
    );
    assert_eq!(device.driver, driver, "{}", device.line);
    assert!(icd, "VK_DRIVER_FILES → the MoltenVK 1.4.2 ICD");
    assert_eq!(results.engine_version, "v4.7.2.stable.official");
    assert!(scene.time_ms.is_some_and(|t| t > 0.0), "{scene:?}");
    assert_eq!(
        planned.is_some(),
        PLANNER_SEES_GODOT_APIS,
        "the plan's renderer chain for Godot changed (CCR-3.6-3): update PLANNER_SEES_GODOT_APIS"
    );
    if let Some(r) = &planned {
        assert_eq!(r.as_str(), renderer, "the forced renderer");
    }
    if driver == "d3d12" {
        assert_eq!(
            refused == 0,
            D3D12_VKD3D_WINE_DRAWS,
            "Godot D3D12 on Wine vkd3d changed ({refused} draws refused): update \
             D3D12_VKD3D_WINE_DRAWS and the godot recipe's [[tested]] row"
        );
    } else {
        assert_eq!(refused, 0, "Godot refused draws on Vulkan");
        assert!(scene.gpu_time_plausible(), "{scene:?}");
        assert!(scene.render_cpu_ms.is_some_and(|c| c > 0.0), "{scene:?}");
    }
    // Last: on another app's fullscreen Space this is the one thing that cannot pass.
    assert!(
        rec.first_window_at_us.is_some(),
        "{}",
        no_first_window(&game.title, space_owner.as_deref())
    );
}

/// A cold case spawns Godot late in its 10 min bound, where the catalog's 240 s would pass it.
#[test]
fn run_deadlines_fire_inside_the_case_bound() {
    use std::time::Duration;
    let at = |s| Duration::from_secs(s);
    assert_eq!(run_deadline_s(240, at(10)), 240);
    assert_eq!(run_deadline_s(240, at(415)), 140);
    let elapsed = at(415);
    let fires = elapsed + at(u64::from(run_deadline_s(240, elapsed)));
    assert!(fires + AFTER_DEADLINE <= CASE_BOUND);
    assert!(STOP_WAIT < AFTER_DEADLINE, "the stop has to fit behind it");
    assert!(
        AFTER_DEADLINE < AFTER_SPACE_WAIT,
        "and the run in front of it"
    );
    assert_eq!(run_deadline_s(240, at(560)), 0);
    assert_eq!(run_deadline_s(240, at(700)), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_godot_d3d12_benchmarks() {
    bench("godot-benchmarks-d3d12", "vkd3d-wine", "d3d12").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_godot_vulkan_benchmarks() {
    bench("godot-benchmarks-vulkan", "winevulkan", "vulkan").await;
}
