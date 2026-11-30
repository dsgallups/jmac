//! WP-4.4 (kickoff task 4, Wine queue Q10): `game add` and play Xonotic 0.8.6
//! (`catalog/testgames.toml` `xonotic`), windowed, through the product: OpenGL → WineMetalGL
//! (the WineMetalGL row of M4 exit criterion 8). `cargo xtask it -- -E
//! 'test(e2e_xonotic_first_window)'`.
//!
//! The run is `wintomac run <game> --timeout 15 -- -nohome -window -width 1024 -height 640
//! +cl_maxfps 30`: DarkPlaces' `-window` keeps it windowed, and a `data/autoexec.cfg` the case
//! writes into the game directory says the same again (`vid_fullscreen 0`), so a flag the engine
//! ignored cannot take the display ([I]: both spellings are DarkPlaces', not measured here). At
//! most ~450 frames (§19 windowed budget), stopped by the timeout's stop ladder. The case asserts
//! what the product recorded: a WineMetalGL plan, a first window within 30 s, the engine's own
//! start lines in `wine.log` (the game data loaded), that it ran until it was stopped
//! (`stopped_by_user`), and 0 leaked processes (the case's sweep).
//!
//! **The plan first.** `xonotic.exe` also names `d3d9.dll` and `vulkan-1.dll`, and the planner
//! tries D3D9 before OpenGL, so without a recipe that puts OpenGL first it plans wined3d-GL
//! (contract-changes "M4: WP-4.4" R14). The case checks the plan's head after `game add` and
//! stops there, before any Wine runs, unless it is WineMetalGL.
#![cfg(feature = "wine-it")]

mod e2e_support;

use e2e_support::*;
use std::time::Instant;
use wintomac_core::CoreApi as _;
use wtm_model::Outcome;

/// How long Xonotic runs before the timeout stops it (its data packs load in a few seconds).
const RUN_S: u32 = 15;

/// Windowed, 1024x640, capped at 30 fps, set again after the configs load.
const AUTOEXEC: &str = "vid_fullscreen 0\nvid_width 1024\nvid_height 640\ncl_maxfps 30\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_xonotic_first_window() {
    let started = Instant::now();
    let mut case = start_case!("e2e_xonotic_first_window");
    let game = test_game("xonotic");
    let w = world(&mut case, &game).await;
    unregister_leftovers(&w);
    let dir = w.assemble(&game);
    assert!(
        dir.dir
            .join("Xonotic/data/xonotic-20230620-data.pk3")
            .is_file(),
        "the data packs beside the exe"
    );
    std::fs::write(dir.dir.join("Xonotic/data/autoexec.cfg"), AUTOEXEC).unwrap();
    let id = w.add(&dir.exe, &game.title).await;
    // Only an OpenGL plan on WineMetalGL is this row; anything else stops before Wine.
    let x = w.core.game_explain(id.clone()).await.unwrap();
    let head = x.chain.first().map(|c| c.renderer.as_str().to_owned());
    assert!(
        head.as_deref()
            .is_some_and(|r| r.starts_with("winemetalgl")),
        "not run: the plan heads with {head:?}, not WineMetalGL (xonotic.exe also names \
         d3d9.dll, so it plans D3D9 until a recipe puts OpenGL first: contract-changes \
         \"M4: WP-4.4\" R14)"
    );
    let space_at_launch = wait_for_desktop_space(&game.title, started).await;
    let (report, rec) = w
        .run(
            &id,
            None,
            args(
                &game,
                &[
                    "-window",
                    "-width",
                    "1024",
                    "-height",
                    "640",
                    "+cl_maxfps",
                    "30",
                ],
            ),
            RUN_S,
            started,
        )
        .await;
    w.register_prefix(&mut case, &rec.prefix);
    let space_owner = fullscreen_space_owner(&game.title).or(space_at_launch);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    let log = wine_log(&rec);
    let first_window_ms = rec
        .first_window_at_us
        .map(|t| t.saturating_sub(rec.started_at_us) / 1000);
    let renderer = rec.renderer.clone();
    let prefix = rec.prefix.clone();
    w.finish(case).await;

    let r = renderer.as_ref().map(|r| r.as_str()).unwrap_or("");
    assert!(
        r.starts_with("winemetalgl"),
        "the OpenGL row plans WineMetalGL (§10.2): {r}"
    );
    assert!(
        prefix.as_str().starts_with("g-xonotic-"),
        "a game prefix: {prefix}"
    );
    // DarkPlaces names the packs it adds only at `developer 1` (`Con_DPrintf`), so the first real
    // run (2026-11-09, Core at the WP-4.4 merge) had no pack name in `wine.log`. It does print
    // `execing data/campaign.cfg`, a file only `xonotic-20230620-data.pk3` holds.
    assert!(
        log.contains("execing data/campaign.cfg"),
        "DarkPlaces loaded Xonotic's data pack (data/campaign.cfg is inside \
         xonotic-20230620-data.pk3)"
    );
    assert_eq!(
        report.outcome,
        Outcome::StoppedByUser,
        "it ran until the {RUN_S} s timeout stopped it"
    );
    let fw = first_window_ms
        .unwrap_or_else(|| panic!("{}", no_first_window(&game.title, space_owner.as_deref())));
    assert!(fw <= 30_000, "first window after {fw} ms");
    eprintln!(
        "e2e_xonotic_first_window: PASS first_window_ms={fw} renderer={r} outcome={} \
         elapsed_ms={}",
        report.outcome.key(),
        report.elapsed.0
    );
}
