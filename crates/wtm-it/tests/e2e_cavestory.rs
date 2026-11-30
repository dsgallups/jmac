//! WP-4.4 (M4 exit criterion 8, the cnc-ddraw row; attended-lite row 59): Cave Story 1.0.0.6
//! (`catalog/testgames.toml` `cavestory`), the 32-bit DirectDraw freeware, through the product on
//! cnc-ddraw. `cargo xtask it -- --run-ignored only -E 'test(e2e_cavestory_first_window)'` in an
//! approved window, after WP-4.1's cnc-ddraw planning merges.
//!
//! Ignored by default (attended-lite): without `Config.dat` the game asks DirectDraw for 640x480
//! at 16 bpp in exclusive fullscreen. On cnc-ddraw with `windowed=true` that is a window; on any
//! other DirectDraw (wined3d's) it is a real display mode change. So the case first checks that the
//! plan heads with cnc-ddraw, warms the game (`game warm`: its prefix is created and cnc-ddraw's
//! DLL linked, nothing loads it), and writes cnc-ddraw's `ddraw.ini` beside the linked DLL in the
//! prefix (`syswow64` and `system32`): cnc-ddraw 7.1 reads its ini there, not in the game's folder,
//! and writes a fullscreen default there on its first load when none exists (contract-changes "M4:
//! WP-4.4a" W1 on `int/m4`). The case asserts a cnc-ddraw plan, a first window within 30 s, that
//! the game ran until the timeout stopped it, and 0 leaked processes.
//!
//! Since 2026-11-10 the warm itself writes the product's `ddraw.ini` there (`PrefixOp::Seed`: the
//! archive's own ini, borderless fullscreen with the aspect ratio kept, the user's default). The
//! windowed case then replaces it with its own, which the product keeps as the user's.
//! `e2e_cavestory_borderless` runs the product's default instead (attended-lite too: the game
//! covers the main display): `cargo xtask it -- --run-ignored only -E
//! 'test(=e2e_cavestory_borderless)'`.
#![cfg(feature = "wine-it")]

mod e2e_support;

use e2e_support::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wintomac_core::CoreApi as _;
use wtm_model::Outcome;

/// How long Cave Story runs before the timeout stops it.
const RUN_S: u32 = 10;

/// cnc-ddraw: a window at twice the game's size, no mode change (W1's keys plus the size).
const DDRAW_INI: &str = "[ddraw]\nwindowed=true\nfullscreen=false\nwidth=1280\nheight=960\n\
                         maintas=true\nrenderer=gdi\nmaxfps=60\nno_compat_warning=true\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite (row 59): cnc-ddraw may present fullscreen if it does not read the ini"]
async fn e2e_cavestory_first_window() {
    let started = Instant::now();
    let mut case = start_case!("e2e_cavestory_first_window");
    let game = test_game("cavestory");
    let w = world(&mut case, &game).await;
    unregister_leftovers(&w);
    let dir = w.assemble(&game);
    assert!(
        dir.dir.join("doukutsu/data/npc.tbl").is_file(),
        "the game's data beside the exe"
    );
    let id = w.add(&dir.exe, &game.title).await;
    // Only cnc-ddraw keeps the game's exclusive-fullscreen request in a window.
    let x = w.core.game_explain(id.clone()).await.unwrap();
    let head = x.chain.first().map(|c| c.renderer.as_str().to_owned());
    assert!(
        head.as_deref().is_some_and(|r| r.starts_with("cnc-ddraw")),
        "not run: the plan heads with {head:?}, not cnc-ddraw (a mode change on another \
         DirectDraw)"
    );
    let prefix = x.prefix.clone().expect("a game prefix");
    w.core.game_warm(id.clone()).await.unwrap();
    let pfx = wtm_prefix::layout::prefix_dir(&w.data, &prefix).join(wtm_prefix::layout::PFX);
    for sys in ["syswow64", "system32"] {
        let d = pfx.join("drive_c/windows").join(sys);
        if d.is_dir() {
            std::fs::write(d.join("ddraw.ini"), DDRAW_INI).unwrap();
        }
    }
    assert!(
        pfx.join("drive_c/windows/syswow64/ddraw.ini").is_file()
            || pfx.join("drive_c/windows/system32/ddraw.ini").is_file(),
        "cnc-ddraw's ini beside its DLL in {}",
        pfx.display()
    );
    let space_at_launch = wait_for_desktop_space(&game.title, started).await;
    let (report, rec) = w.run(&id, None, args(&game, &[]), RUN_S, started).await;
    w.register_prefix(&mut case, &rec.prefix);
    let space_owner = fullscreen_space_owner(&game.title).or(space_at_launch);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    let first_window_ms = rec
        .first_window_at_us
        .map(|t| t.saturating_sub(rec.started_at_us) / 1000);
    let renderer = rec.renderer.clone();
    w.finish(case).await;

    let r = renderer.as_ref().map(|r| r.as_str()).unwrap_or("");
    assert!(
        r.starts_with("cnc-ddraw"),
        "the DirectDraw row plans cnc-ddraw: {r}"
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
        "e2e_cavestory_first_window: PASS first_window_ms={fw} renderer={r} outcome={} \
         elapsed_ms={}",
        report.outcome.key(),
        report.elapsed.0
    );
}

/// What the screen showed while the game ran ([`watch_screen`]).
#[derive(Debug, Default)]
struct Seen {
    /// The largest window of the game's (its owner is the game's title, the shim's name).
    game_window: Option<wtm_sys::windows::Bounds>,
    /// A sample where the main display's mode differed from the one before the launch.
    mode_change: Option<wtm_sys::display::DisplayMode>,
    /// The main display was captured (exclusive fullscreen).
    captured: bool,
    samples: u32,
}

/// Samples the on-screen windows and the main display's mode every 250 ms until `stop`.
fn watch_screen(
    title: String,
    main: u32,
    before: Option<wtm_sys::display::DisplayMode>,
    stop: Arc<AtomicBool>,
) -> Seen {
    let mut seen = Seen::default();
    while !stop.load(Ordering::Relaxed) {
        seen.samples += 1;
        for w in wtm_sys::windows::on_screen() {
            if w.owner_name.as_deref() == Some(title.as_str())
                && w.is_visible()
                && seen.game_window.is_none_or(|b| w.bounds.area() > b.area())
            {
                seen.game_window = Some(w.bounds);
            }
        }
        let now = wtm_sys::display::current_mode(main);
        if now != before && seen.mode_change.is_none() {
            seen.mode_change = now;
        }
        seen.captured |= wtm_sys::display::is_captured(main);
        std::thread::sleep(Duration::from_millis(250));
    }
    seen
}

/// The value of `key` in the first `[section]` of an INI text.
fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some((name, _)) = t.strip_prefix('[').and_then(|r| r.split_once(']')) {
            if inside {
                return None;
            }
            inside = name.trim().eq_ignore_ascii_case(section);
            continue;
        }
        if inside
            && !t.starts_with([';', '#'])
            && let Some((k, v)) = t.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

/// The product's default for cnc-ddraw (the user's choice, 2026-11-10): borderless fullscreen
/// with the aspect ratio kept. The case writes no ini: it removes one a windowed run of
/// `e2e_cavestory_first_window` left in the shared e2e prefix (the product keeps that one as the
/// user's), warms the game, and checks the product's `ddraw.ini` beside cnc-ddraw's DLL in
/// `syswow64` (`windowed`, `fullscreen` and `maintas` all `true`). Then it runs the game for
/// [`RUN_S`] s while sampling the screen.
///
/// Passing means: a cnc-ddraw plan; a first window within 30 s; a window of the game that fills
/// the main display (its width, and its height give or take the menu bar); the main display's
/// mode never changed and it was never captured (no exclusive fullscreen); the run ended by the
/// timeout; 0 leaked processes. The PASS line records the window's bounds and the display.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite: the game covers the main display (borderless fullscreen) for 10 s"]
async fn e2e_cavestory_borderless() {
    let started = Instant::now();
    let mut case = start_case!("e2e_cavestory_borderless");
    let game = test_game("cavestory");
    let w = world(&mut case, &game).await;
    unregister_leftovers(&w);
    let dir = w.assemble(&game);
    let id = w.add(&dir.exe, &game.title).await;
    let x = w.core.game_explain(id.clone()).await.unwrap();
    let head = x.chain.first().map(|c| c.renderer.as_str().to_owned());
    assert!(
        head.as_deref().is_some_and(|r| r.starts_with("cnc-ddraw")),
        "not run: the plan heads with {head:?}, not cnc-ddraw (a mode change on another \
         DirectDraw)"
    );
    let prefix = x.prefix.clone().expect("a game prefix");
    let pfx = wtm_prefix::layout::prefix_dir(&w.data, &prefix).join(wtm_prefix::layout::PFX);
    for sys in ["syswow64", "system32"] {
        let ini = pfx.join("drive_c/windows").join(sys).join("ddraw.ini");
        if ini.is_file() {
            std::fs::remove_file(&ini).unwrap();
            eprintln!("removed {} (an earlier case's)", ini.display());
        }
    }
    w.core.game_warm(id.clone()).await.unwrap();
    let ini_path = pfx.join("drive_c/windows/syswow64/ddraw.ini");
    let ini = std::fs::read_to_string(&ini_path)
        .unwrap_or_else(|e| panic!("the product's ddraw.ini at {}: {e}", ini_path.display()));
    for key in ["windowed", "fullscreen", "maintas"] {
        assert_eq!(
            ini_value(&ini, "ddraw", key).as_deref(),
            Some("true"),
            "[ddraw] {key} in {}",
            ini_path.display()
        );
    }
    let main = wtm_sys::display::displays()
        .into_iter()
        .next()
        .expect("a main display");
    let frame = wtm_sys::display::frame(main.id).expect("the main display's frame");
    let before = wtm_sys::display::current_mode(main.id);
    let space_at_launch = wait_for_desktop_space(&game.title, started).await;
    let stop = Arc::new(AtomicBool::new(false));
    let watcher = {
        let (title, stop) = (game.title.clone(), stop.clone());
        tokio::task::spawn_blocking(move || watch_screen(title, main.id, before, stop))
    };
    let (report, rec) = w.run(&id, None, args(&game, &[]), RUN_S, started).await;
    stop.store(true, Ordering::Relaxed);
    let seen = watcher.await.unwrap();
    w.register_prefix(&mut case, &rec.prefix);
    let space_owner = fullscreen_space_owner(&game.title).or(space_at_launch);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    let first_window_ms = rec
        .first_window_at_us
        .map(|t| t.saturating_sub(rec.started_at_us) / 1000);
    let renderer = rec.renderer.clone();
    w.finish(case).await;
    // The display is checked once more after the game has gone.
    let after = wtm_sys::display::current_mode(main.id);

    let r = renderer.as_ref().map(|r| r.as_str()).unwrap_or("");
    assert!(
        r.starts_with("cnc-ddraw"),
        "the DirectDraw row plans cnc-ddraw: {r}"
    );
    assert_eq!(
        report.outcome,
        Outcome::StoppedByUser,
        "it ran until the {RUN_S} s timeout stopped it"
    );
    let fw = first_window_ms
        .unwrap_or_else(|| panic!("{}", no_first_window(&game.title, space_owner.as_deref())));
    assert!(fw <= 30_000, "first window after {fw} ms");
    assert_eq!(
        seen.mode_change, None,
        "the main display's mode changed ({before:?} before)"
    );
    assert_eq!(after, before, "the main display's mode after the run");
    assert!(
        !seen.captured,
        "the main display was captured (exclusive fullscreen)"
    );
    let b = seen.game_window.unwrap_or_else(|| {
        panic!(
            "no window owned by {:?} in {} samples of the screen",
            game.title, seen.samples
        )
    });
    assert!(
        b.x == frame.x && b.width == frame.width && b.height + 80 > frame.height,
        "the game's largest window {b:?} does not fill the main display {frame:?}"
    );
    eprintln!(
        "e2e_cavestory_borderless: PASS first_window_ms={fw} renderer={r} outcome={} \
         window={}x{}+{}+{} display={}x{} mode_changed=false captured=false elapsed_ms={}",
        report.outcome.key(),
        b.width,
        b.height,
        b.x,
        b.y,
        frame.width,
        frame.height,
        report.elapsed.0
    );
}
