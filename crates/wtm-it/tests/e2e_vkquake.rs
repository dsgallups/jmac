//! WP-3.6 task 2: `game add` and play vkQuake 1.37.0 on LibreQuake (`catalog/testgames.toml`
//! `vkquake-librequake`), windowed, through the product: native Vulkan → winevulkan → MoltenVK
//! 1.4.2 on Sikarugir 11.0_1. `cargo xtask it -- -E 'test(e2e_vkquake_first_window)'`.
//!
//! The run is `wintomac run <game> --timeout 10 -- -window -width 1024 -height 640 +host_maxfps
//! 30`: at most ~300 frames (§19 windowed budget), stopped by the timeout's stop ladder. The case
//! asserts what the product recorded: the plan's renderer (`winevulkan`) and Vulkan driver
//! (`VK_DRIVER_FILES` → the MoltenVK 1.4.2 ICD), a first window within the first-window
//! deadline, the game's own report of the device it drew on (`Driver: MoltenVK 1.4.2`), that it
//! loaded LibreQuake's start map and kept running until it was stopped (`stopped_by_user`, not a
//! crash or `no_window`), and 0 leaked processes (the case's sweep). The first window needs a
//! desktop Space, so the case waits for one before it launches (`e2e_support`).
#![cfg(feature = "wine-it")]

mod e2e_support;

use e2e_support::*;
use std::time::Instant;
use wtm_model::Outcome;

/// How long vkQuake runs before the timeout stops it.
const RUN_S: u32 = 10;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_vkquake_first_window() {
    let started = Instant::now();
    let mut case = start_case!("e2e_vkquake_first_window");
    let game = test_game("vkquake-librequake");
    let w = world(&mut case, &game).await;
    unregister_leftovers(&w);
    let dir = w.assemble(&game);
    assert!(
        dir.dir.join("id1/pak0.pak").is_file(),
        "LibreQuake's id1/ beside the exe"
    );
    let id = w.add(&dir.exe, &game.title).await;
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
                    "+host_maxfps",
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
    let icd = moltenvk_icd_ok(&rec);
    let prefix = rec.prefix.clone();
    w.finish(case).await;

    assert_eq!(
        renderer.as_ref().map(|r| r.as_str()),
        Some("winevulkan"),
        "the Vulkan row (§10.2)"
    );
    assert!(icd, "VK_DRIVER_FILES → the MoltenVK 1.4.2 ICD");
    assert!(
        prefix.as_str().starts_with("g-vkquake-"),
        "a game prefix: {prefix}"
    );
    assert!(
        log.contains("Driver: MoltenVK 1.4.2"),
        "vkQuake drew on MoltenVK 1.4.2"
    );
    assert!(
        log.contains("LibreQuake Version"),
        "vkQuake loaded LibreQuake's start map"
    );
    assert_eq!(
        report.outcome,
        Outcome::StoppedByUser,
        "it ran until the {RUN_S} s timeout stopped it"
    );
    // Last: on another app's fullscreen Space this is the one thing that cannot pass.
    let fw = first_window_ms
        .unwrap_or_else(|| panic!("{}", no_first_window(&game.title, space_owner.as_deref())));
    assert!(fw <= 30_000, "first window after {fw} ms");
    eprintln!(
        "e2e_vkquake_first_window: PASS first_window_ms={fw} renderer=winevulkan \
         vulkan_driver=moltenvk-1.4.2 outcome={} elapsed_ms={}",
        report.outcome.key(),
        report.elapsed.0
    );
}
