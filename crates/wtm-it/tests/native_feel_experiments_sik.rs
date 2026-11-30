//! WP-4.2's display experiments (MILESTONES WP-4.2 task 3; `ATTENDED_QUEUE.md` rows 52/53),
//! attended-lite only: `cargo xtask it --fullscreen -- --run-ignored only -E
//! 'test(native_feel_experiment_)'`. Each case is `#[ignore]` (never part of a tier), runs one
//! fullscreen `d3d11tri.exe` through the product's supervisor on the planner's DXMT,
//! and prints one `key: value` line per result, ready for
//! `docs/design/experiments/m4-native-feel.md`. What only the user's eyes can tell (the
//! picture in EDR, a mode restored on Cmd-Tab) is printed as a question the sitting answers.
//!
//! **The cases here start the game from the test process**, so the game is not the active app
//! (`focus=cli`). The experiments that need it active are in `native_feel_sik.rs`, beside the
//! `frontmost-host` helper they share: the capture and notch cases (moved there after row 52's
//! first run, 2026-11-14, where the display was never captured and the notch case recorded
//! another app's window) and the pre-activation case.
//!
//! **Restore guard.** A case that can leave the display changed restores it when it ends, a
//! failing case included: [`ModeGuard`] records the main display's mode before the case; on drop,
//! if it differs, `CGRestorePermanentDisplayConfiguration` and then the recorded mode by its
//! IOKit id. (The capture case's `CaptureGuard` moved with it.)
#![cfg(feature = "fullscreen")]

mod launch_support;

use launch_support::*;
use std::time::{Duration, Instant};
use wtm_it::CaseOptions;
use wtm_model::*;

const SLUG: &str = "d3d11tri-wp42x";
const TITLE: &str = "WP42 experiments";

fn options() -> CaseOptions {
    CaseOptions {
        fullscreen: true,
        ..CaseOptions::default()
    }
}

/// The main display's id and current mode.
fn main_mode() -> Option<(u32, wtm_sys::display::DisplayMode)> {
    let id = wtm_sys::display::active_ids().into_iter().next()?;
    Some((id, wtm_sys::display::current_mode(id)?))
}

fn mode_key(m: &wtm_sys::display::DisplayMode) -> String {
    format!("{}x{}@{}", m.width, m.height, m.refresh_milli_hz / 1000)
}

/// Restores the main display's mode on drop (see the module docs).
struct ModeGuard {
    id: u32,
    before: wtm_sys::display::DisplayMode,
}

impl ModeGuard {
    fn new() -> Option<ModeGuard> {
        let (id, before) = main_mode()?;
        Some(ModeGuard { id, before })
    }

    fn changed(&self) -> bool {
        wtm_sys::display::current_mode(self.id)
            .is_none_or(|m| m.io_mode_id != self.before.io_mode_id)
    }
}

impl Drop for ModeGuard {
    fn drop(&mut self) {
        if !self.changed() {
            return;
        }
        eprintln!(
            "restore guard: the display mode changed; restoring {}",
            mode_key(&self.before)
        );
        wtm_sys::display::restore_permanent_configuration();
        std::thread::sleep(Duration::from_secs(1));
        if self.changed() && !wtm_sys::display::set_mode(self.id, self.before.io_mode_id) {
            eprintln!("restore guard: could not set the mode back; set it in System Settings");
        }
    }
}

/// One `d3d11tri.exe` run through the case's product shim with `args`, started from this test
/// process (so the game is not the active app) and sampled every 100 ms by `sample` while it
/// runs; its outcome and `wine.log`.
async fn run_tri(
    case: &mut wtm_it::WineCase,
    name: &str,
    args: &[&str],
    mut sample: impl FnMut(),
) -> (OutcomeRecord, String) {
    let w = sik(case).await;
    let p = w.prefix(case, name, &["d3d11tri.exe"]);
    let (writer, ensured) = product_shim(case.dir(), &w.rt, SLUG, TITLE);
    let sup = w.supervisor(case, &case.dir().join(name));
    sup.attach(&p, &w.rt).await.unwrap();
    prewarm(&sup, &writer, &ensured, &p, case.dir()).await;
    let plan = planned_with(
        &w.dev,
        &p,
        &w.session,
        &PlannedApp {
            exe: "d3d11tri.exe",
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            args,
        },
        Some(&ensured.shim),
        LaunchOptions {
            bench_hud_log: true,
            ..LaunchOptions::default()
        },
    );
    let started = sup.start(&plan, &io(case.dir(), name)).await.unwrap();
    case.record_pid(u32::try_from(started.pid).unwrap());
    let id = sup.session_of(started.pid).unwrap();
    let t0 = Instant::now();
    while sup.is_running(started.pid) && t0.elapsed() < Duration::from_secs(90) {
        sample();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let o = wait(&sup, &id).await;
    let log = std::fs::read_to_string(case.dir().join("sessions").join(name).join("wine.log"))
        .unwrap_or_default();
    let d = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(d.is_clean(), "{d:?}");
    remove_shim(&writer, &ensured.shim);
    (o, log)
}

/// The test program's own mode report in its log (`d3d11tri --mode`, `testapps/src/common.c`
/// `tri_kv`, one `key=value` per line): `display_mode_before`/`_requested`/`_now`/`_restored`,
/// `display_mode_restore=ok|MISMATCH`, `desktop_now`, `dxgi_mode`, `dxgi_mode_exact`,
/// `dxgi_modes_offered` (ATTENDED_QUEUE row 52's inputs to `display_mode_change:`).
fn display_mode_lines(log: &str) -> Vec<&str> {
    log.lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| {
            ["display_mode_", "desktop_", "dxgi_mode"]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .collect()
}

/// Row 52's `display_mode_change:` reads the program's keys, `display_mode_restore` above all.
#[test]
fn display_mode_lines_are_the_programs_mode_keys() {
    let log = "hello=1\n\
               display_mode_before=1728x1117@120\r\n\
               display_mode_requested=640x480@0\n\
               0024:fixme:dxgi:something display_mode_x\n\
               dxgi_modes_offered=12\n\
               dxgi_mode=640x480@60/1\n\
               dxgi_mode_exact=1\n\
               display_mode_now=640x480@60\n\
               desktop_now=640x480\n\
               display_mode_restored=1728x1117@120\n\
               display_mode_restore=ok\n\
               PASS d3d11\n";
    assert_eq!(
        display_mode_lines(log),
        [
            "display_mode_before=1728x1117@120",
            "display_mode_requested=640x480@0",
            "dxgi_modes_offered=12",
            "dxgi_mode=640x480@60/1",
            "dxgi_mode_exact=1",
            "display_mode_now=640x480@60",
            "desktop_now=640x480",
            "display_mode_restored=1728x1117@120",
            "display_mode_restore=ok",
        ]
    );
}

/// The display-mode experiment ("Keep desktop resolution"): `d3d11tri --mode 640x480` and
/// `--mode 1920x1080` (DXGI's fullscreen with a mode change) on the main display. Does Wine change
/// the display's mode, and is it back after the game's exit? Cmd-Tab is the user's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite experiment (rows 52/53)"]
async fn native_feel_experiment_display_mode_sik() {
    let mut case = start_case!("native_feel_experiment_display_mode_sik", options());
    let guard = ModeGuard::new().expect("a display");
    let before = mode_key(&guard.before);
    let mut results = Vec::new();
    for req in ["640x480", "1920x1080"] {
        let mut during: Option<String> = None;
        let (o, log) = run_tri(
            &mut case,
            &format!("mode-{req}"),
            &["--mode", req, "--frames", "600"],
            || {
                if let Some((_, m)) = main_mode() {
                    let k = mode_key(&m);
                    if k != before {
                        during = Some(k);
                    }
                }
            },
        )
        .await;
        std::thread::sleep(Duration::from_millis(500));
        let after = main_mode().map_or("unknown".into(), |(_, m)| mode_key(&m));
        let app = display_mode_lines(&log);
        let restore = app
            .iter()
            .find_map(|l| l.strip_prefix("display_mode_restore="))
            .unwrap_or("none");
        results.push(format!(
            "{req}: before={before} during={} after={after} restored={} app_restore={restore} \
             outcome={} app={app:?}",
            during.as_deref().unwrap_or("unchanged"),
            after == before,
            o.outcome.key()
        ));
    }
    println!("display_mode_change: {}", results.join("; "));
    println!(
        "display_mode_cmd_tab: (by hand) is the desktop's mode back while the game is behind?"
    );
    drop(guard);
    let w = sik(&case).await;
    let sup = w.supervisor(&case, case.dir());
    finish(case, &sup, &w.rt).await;
}

/// DXMT with an HDR swap chain (`--hdr`, DXGI's HDR10): what the app says about the output and
/// its colour space. The picture in EDR on the XDR panel is the user's eyes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended-lite experiment (row 52)"]
async fn native_feel_experiment_hdr_sik() {
    let mut case = start_case!("native_feel_experiment_hdr_sik", options());
    let (o, log) = run_tri(&mut case, "hdr", &["--hdr", "--frames", "600"], || {}).await;
    let app: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("hdr") || l.contains("colour_space") || l.contains("color_space"))
        .collect();
    println!("hdr: outcome={} app={app:?}", o.outcome.key());
    println!("hdr_edr: (eyes) is the picture brighter than SDR white on the XDR panel?");
    let w = sik(&case).await;
    let sup = w.supervisor(&case, case.dir());
    finish(case, &sup, &w.rt).await;
}

/// Row 53 (external panel attached): the displays' rates and whether a second display exists for
/// the non-main and VRR checks, which the sitting runs by hand on the game.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attended experiment (row 53)"]
async fn native_feel_experiment_displays_sik() {
    let ds = wtm_sys::display::displays();
    for d in &ds {
        println!(
            "display.{}: {}x{} builtin={} refresh_milli_hz={} modes={}",
            d.id,
            d.width,
            d.height,
            d.builtin,
            d.refresh_milli_hz,
            wtm_sys::display::mode_list(d.id).len()
        );
    }
    println!(
        "vrr: (row 53) {} display(s); the VRR range needs the app's NSScreen view (main thread)",
        ds.len()
    );
}
