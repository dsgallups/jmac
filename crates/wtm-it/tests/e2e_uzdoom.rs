//! WP-4.4 (kickoff task 4, Wine queue Q10): `game add` and play UZDoom 5.0.3 on Freedoom: Phase 1
//! (`catalog/testgames.toml` `uzdoom-freedoom-vulkan` and `-opengl`), windowed, through the
//! product: Vulkan → winevulkan → MoltenVK 1.4.2, and OpenGL → WineMetalGL.
//! `cargo xtask it -- -E 'test(e2e_uzdoom_)'`.
//!
//! Each run is `wintomac run <game> --timeout 15 -- -iwad freedoom1.wad +vid_preferbackend N
//! -config wintomac-e2e.ini +vid_fullscreen 0 +vid_maxfps 30`: the case writes the ini into the
//! game directory with `vid_fullscreen=false`, so a cvar the engine ignored on the command line
//! cannot take the display ([I]: GZDoom's cvar names, not measured on UZDoom here). The case
//! asserts the plan's renderer, a first window within 30 s, that the engine loaded
//! `freedoom1.wad` (its own console line, which reaches `wine.log` through the games' `-stdout`
//! [I]), that it ran until the timeout stopped it, and 0 leaked processes.
//!
//! **The plan first.** `uzdoom.exe` names `opengl32.dll` and `vulkan-1.dll`, and the planner tries
//! OpenGL first, so both games plan WineMetalGL; no layer can put Vulkan first for one of two games
//! that share an exe (contract-changes "M4: WP-4.4" R15). Each case checks the plan's head after
//! `game add` and stops there, before any Wine runs, unless it is the renderer it is about; the
//! Vulkan case is ignored until R15.
#![cfg(feature = "wine-it")]

mod e2e_support;

use e2e_support::*;
use std::time::Instant;
use wintomac_core::CoreApi as _;
use wtm_model::Outcome;

/// How long UZDoom runs before the timeout stops it.
const RUN_S: u32 = 15;

/// A config for the e2e runs only: windowed, 1024x640, 30 fps.
const INI: &str = "[GlobalSettings]\nvid_fullscreen=false\nwin_w=1024\nwin_h=640\nvid_maxfps=30\n";

async fn first_window(id: &str, want_renderer: &str) {
    let started = Instant::now();
    let mut case = start_case!(&format!("e2e_{}", id.replace('-', "_")));
    let game = test_game(id);
    let w = world(&mut case, &game).await;
    unregister_leftovers(&w);
    let dir = w.assemble(&game);
    assert!(
        dir.dir.join("freedoom1.wad").is_file(),
        "Freedoom's IWAD beside the exe"
    );
    std::fs::write(dir.dir.join("wintomac-e2e.ini"), INI).unwrap();
    let gid = w.add(&dir.exe, &game.title).await;
    // Only a plan that heads with the renderer this case is about; anything else stops here.
    let x = w.core.game_explain(gid.clone()).await.unwrap();
    let head = x.chain.first().map(|c| c.renderer.as_str().to_owned());
    assert!(
        head.as_deref()
            .is_some_and(|r| r.starts_with(want_renderer)),
        "{id}: not run: the plan heads with {head:?}, not {want_renderer} (contract-changes \
         \"M4: WP-4.4\" R15)"
    );
    let space_at_launch = wait_for_desktop_space(&game.title, started).await;
    let (report, rec) = w
        .run(
            &gid,
            None,
            args(
                &game,
                &[
                    "-config",
                    "wintomac-e2e.ini",
                    "+vid_fullscreen",
                    "0",
                    "+vid_maxfps",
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
    w.finish(case).await;

    let r = renderer.as_ref().map(|r| r.as_str()).unwrap_or("");
    assert!(
        r.starts_with(want_renderer),
        "{id}: renderer {r}, want {want_renderer}"
    );
    if want_renderer == "winevulkan" {
        assert!(icd, "VK_DRIVER_FILES → the MoltenVK 1.4.2 ICD");
    }
    assert!(
        log.to_ascii_lowercase().contains("freedoom1.wad"),
        "UZDoom loaded freedoom1.wad"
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
        "e2e_{id}: PASS first_window_ms={fw} renderer={r} outcome={} elapsed_ms={}",
        report.outcome.key(),
        report.elapsed.0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the planner gives uzdoom.exe OpenGL first; no layer can pin Vulkan for this game yet \
            (contract-changes \"M4: WP-4.4\" R15)"]
async fn e2e_uzdoom_vulkan_first_window() {
    first_window("uzdoom-freedoom-vulkan", "winevulkan").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_uzdoom_opengl_first_window() {
    first_window("uzdoom-freedoom-opengl", "winemetalgl").await;
}
