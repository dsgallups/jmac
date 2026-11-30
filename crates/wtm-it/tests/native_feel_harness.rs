//! The pure tests of the native-feel harness (`native_feel_support`, which `native_feel_sik.rs`
//! runs its `frontmost-host` cases on): the helper's modes and bounds, what the helper watches,
//! a run's line, whether a run counts, and nextest's bound for the capture case. They start no
//! Wine, ask the window server nothing and take no lock.
//!
//! They are under `wine-it` and not under `fullscreen`, where the cases are, so the unattended
//! Wine tier (`cargo xtask it`) runs them. Alone, without a lock or a window:
//! `cargo nextest run -p wtm-it --features wine-it -E 'binary(native_feel_harness)'`.
#![cfg(feature = "wine-it")]

mod native_feel_support;

use native_feel_support::*;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use wtm_model::FocusState;
use wtm_testkit::frontmost::HostResult;

/// A helper's `outcome` file as the case reads it.
fn outcome(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// A run that was not measured ends its case: the verdict `run_experiment` panics on.
#[test]
fn a_run_that_did_not_end_cleanly_or_was_not_frontmost_is_not_measured() {
    let frontmost_host = HostResult {
        host_pid: 10,
        case_pid: Some(11),
        target_pid: Some(12),
        yielded: true,
        activated: true,
        focus: Some(FocusState::Frontmost),
        case_exit: Some(0),
        elapsed_ms: 23_238,
        error: None,
    };
    let clean = outcome("outcome=clean_exit\nexit_code=0\ngame_mode=on\ndrain=clean\n");
    assert_eq!(unmeasured(&frontmost_host, &clean, false), None);

    // The host's deadline passed: it killed the helper's process group (not the game, which
    // leads its own) and still wrote a result, with no exit code. The helper wrote no outcome.
    let killed = HostResult {
        case_exit: None,
        error: Some("deadline of 120s passed; the case was killed".into()),
        ..frontmost_host.clone()
    };
    let why = unmeasured(&killed, &BTreeMap::new(), false).expect("not measured");
    assert!(
        why.contains("case_exit=none") && why.contains("deadline of 120s passed"),
        "{why}"
    );
    // Whatever the helper had written before, and in an unattended run too.
    assert!(unmeasured(&killed, &clean, true).is_some());
    // The helper panicked (no window in 60 s, say): its session may still be live.
    let panicked = HostResult {
        case_exit: Some(101),
        ..frontmost_host.clone()
    };
    let why = unmeasured(&panicked, &BTreeMap::new(), true).expect("not measured");
    assert!(why.contains("case_exit=101"), "{why}");

    // The helper stopped a game that was still running at its bound: it exits 0 and drains.
    let stopped = outcome("outcome=stopped_by_user\nstopped_at_bound_s=80\ndrain=clean\n");
    let why = unmeasured(&frontmost_host, &stopped, false).expect("not measured");
    assert!(
        why.contains("outcome=stopped_by_user") && why.contains("80 s bound"),
        "{why}"
    );
    // The game crashed, or the helper wrote no outcome at all.
    let crashed = outcome("outcome=crash\nexit_code=1\ndrain=clean\n");
    assert_eq!(
        unmeasured(&frontmost_host, &crashed, false).as_deref(),
        Some("outcome=crash, not clean_exit")
    );
    assert_eq!(
        unmeasured(&frontmost_host, &BTreeMap::new(), false).as_deref(),
        Some("outcome=none, not clean_exit")
    );
    // A drain that left something, or none (the helper died between the outcome and the drain).
    let dirty = outcome("outcome=clean_exit\ndrain=DrainReport { survivors: [4242] }\n");
    let why = unmeasured(&frontmost_host, &dirty, false).expect("not measured");
    assert!(why.starts_with("drain=DrainReport"), "{why}");
    let undrained = outcome("outcome=clean_exit\n");
    assert_eq!(
        unmeasured(&frontmost_host, &undrained, false).as_deref(),
        Some("drain=none, not clean")
    );

    // A clean run whose game was never frontmost measured nothing (row 52's first run), unless
    // the run says it is unattended.
    for elsewhere in [
        HostResult {
            activated: false,
            focus: Some(FocusState::UserActiveElsewhere),
            ..frontmost_host.clone()
        },
        HostResult {
            activated: false,
            focus: Some(FocusState::ScreenLocked),
            ..frontmost_host.clone()
        },
        // Never handed off: the host's own `cli`.
        HostResult {
            yielded: false,
            activated: false,
            focus: Some(FocusState::Cli),
            target_pid: None,
            ..frontmost_host.clone()
        },
    ] {
        assert!(!game_was_frontmost(&elsewhere));
        let why = unmeasured(&elsewhere, &clean, false).expect("not measured");
        assert!(
            why.contains("not frontmost") && why.contains("WTM_IT_UNATTENDED=1"),
            "{why}"
        );
        assert_eq!(unmeasured(&elsewhere, &clean, true), None);
    }
    assert!(game_was_frontmost(&frontmost_host));
}

/// An experiment's helper stops its game early enough to end by itself, with its prefix
/// drained, before `frontmost-host`'s deadline kills it over a game that is still running.
#[test]
fn an_experiments_helper_ends_before_the_hosts_deadline() {
    for (_, mode) in CAPTURE_RUNS.into_iter().chain([("notch", "notch")]) {
        assert_eq!(
            helper_mode(mode).run_bound(),
            EXPERIMENT_RUN_BOUND,
            "{mode}"
        );
    }
    // The cases that make one run and assert it at once keep their bound.
    for mode in ["gamemode", "activation", "t4", "t5", "t7", "pre", ""] {
        assert_eq!(helper_mode(mode).run_bound(), RUN_BOUND, "{mode:?}");
    }
    // After the bound: the stop ladder's waits, then the drain (the server's 3 s linger + 5 s).
    let d = wtm_model::Deadlines::default();
    let ladder = d.stop_graceful.as_duration() + d.stop_term.as_duration();
    let drain = Duration::from_secs(3 + 5);
    assert!(ladder + drain < HELPER_END, "{ladder:?} + {drain:?}");
    assert!(HELPER_START + EXPERIMENT_RUN_BOUND + HELPER_END <= HOST_DEADLINE);
    // The other modes' bound would not do for a run of several: the helper would still be
    // stopping or draining when the host kills it.
    assert!(HELPER_START + RUN_BOUND + HELPER_END > HOST_DEADLINE);
    // And the bound is well over the slowest run expected, 3600 frames at the panel's 120 Hz.
    assert!(EXPERIMENT_RUN_BOUND >= 2 * Duration::from_secs(3600 / 120));
}

/// nextest's kill skips `CaptureGuard::drop` and `WineCase::drop`, so it must come after the
/// longest the capture case can take by its own bounds: four runs at the host's deadline.
#[test]
fn nextest_kills_the_capture_case_only_after_its_own_bounds() {
    let runs = u32::try_from(CAPTURE_RUNS.len()).unwrap();
    assert_eq!(runs, 4);
    // 4 × (120 s + 10 s) + 30 s for a host that hung + 30 s for the case's end.
    assert_eq!(case_bound(runs), Duration::from_secs(580));
    let toml = include_str!("../../../.config/nextest.toml");
    let kill = nextest_kill_after(toml, "native_feel_experiment_capture_displays_sik")
        .expect("the wine profile bounds the capture case");
    assert!(
        kill >= case_bound(runs),
        "nextest kills the capture case at {kill:?}, and its own bounds need up to {:?}",
        case_bound(runs)
    );
    // Under the 30 min a waiter gives a held `wine.lock` before it gives up.
    assert!(kill < Duration::from_secs(30 * 60), "{kill:?}");
    // The notch case makes one run: the profile's own 5 min covers it, with no override.
    assert_eq!(
        nextest_kill_after(toml, "native_feel_experiment_notch_sik"),
        None
    );
    assert!(case_bound(1) <= Duration::from_secs(5 * 60));

    // The reader itself: the entry that names the test, and only that entry's own keys.
    let sample = "[profile.wine]\n\
        slow-timeout = { period = \"60s\", terminate-after = 5 }\n\
        \n\
        # a comment that names test(=a_case) and slow-timeout\n\
        [[profile.wine.overrides]]\n\
        filter = \"package(wtm-it) & test(/^bench_/)\"\n\
        slow-timeout = { period = \"60s\", terminate-after = 20 }\n\
        \n\
        [[profile.wine.overrides]]\n\
        filter = \"package(wtm-it) & test(=a_case)\"\n\
        slow-timeout = { period = \"60s\", terminate-after = 8 }\n\
        \n\
        [[profile.wine.overrides]]\n\
        filter = \"test(=no_bound)\"\n\
        test-group = \"wine\"\n\
        \n\
        [profile.other]\n\
        slow-timeout = { period = \"30s\", terminate-after = 4 }\n";
    assert_eq!(
        nextest_kill_after(sample, "a_case"),
        Some(Duration::from_secs(480))
    );
    // The bound this case had before: under four runs at the deadline.
    assert!(Duration::from_secs(480) < case_bound(4));
    assert_eq!(nextest_kill_after(sample, "no_bound"), None);
    assert_eq!(nextest_kill_after(sample, "bench_x"), None);
    assert_eq!(nextest_kill_after(sample, "a_cas"), None);
    assert_eq!(nextest_kill_after("", "a_case"), None);
}

/// The modes T4, T5, T7, R1 and R13 run are what they were before the experiments joined the
/// helper, and each experiment mode asks for what its line says it ran.
#[test]
fn helper_modes_keep_the_target_cases_and_add_the_experiments() {
    let target = HelperMode {
        args: &["--borderless", "--frames", "1800"],
        mac_driver: &[],
        hud: true,
        experiment: false,
    };
    for mode in ["t4", "t5", "pre"] {
        assert_eq!(helper_mode(mode), target, "{mode}");
    }
    assert_eq!(
        helper_mode("t7"),
        HelperMode::plain(&["--borderless", "--frames", "300"])
    );
    assert_eq!(
        helper_mode("activation"),
        HelperMode::plain(&["--frames", "600", "--width", "640", "--height", "360"])
    );
    for mode in ["gamemode", ""] {
        assert_eq!(
            helper_mode(mode),
            HelperMode::plain(&["--borderless", "--frames", "600"]),
            "{mode:?}"
        );
    }
    let vsync_off = |m: &HelperMode| m.args.windows(2).any(|a| a == ["--vsync", "0"]);
    for (key, mode) in CAPTURE_RUNS.into_iter().chain([("notch", "notch")]) {
        let m = helper_mode(mode);
        assert!(m.experiment && m.hud, "{mode}");
        assert!(m.args.contains(&"--borderless"), "{mode}");
        // The line's key says which vsync and which knob the run had.
        assert_eq!(vsync_off(&m), key.ends_with(".vsync_off"), "{key}");
        assert_eq!(
            m.mac_driver,
            if key.starts_with("capture_displays.capture.") {
                CAPTURE_DISPLAYS
            } else {
                &[]
            },
            "{key}"
        );
    }
    // Both vsync pairs differ in the knob alone.
    assert_eq!(
        helper_mode("borderless-v0").args,
        helper_mode("capture-v0").args
    );
    assert_eq!(
        helper_mode("borderless-v1").args,
        helper_mode("capture-v1").args
    );
}

#[test]
fn watch_reads_the_games_own_window_and_the_capture() {
    use wtm_sys::windows::{Bounds, WindowInfo};
    let win = |owner_pid: i32, layer: i32, b: (i32, i32, u32, u32)| WindowInfo {
        id: 1,
        owner_pid,
        owner_name: None,
        layer,
        bounds: Bounds {
            x: b.0,
            y: b.1,
            width: b.2,
            height: b.3,
        },
        alpha_milli: 1000,
        on_screen: true,
    };
    let display = wtm_sys::display::DisplayFrame {
        id: 1,
        x: 0,
        y: 0,
        width: 1728,
        height: 1117,
    };
    // Row 52's first run took this window of another app for the game's.
    let other_app = win(501, 25, (1304, 0, 40, 33));
    let mut w = Watch::default();
    // Before the game's window: nothing of its own on screen.
    w.observe(false, std::slice::from_ref(&other_app), &[777]);
    assert_eq!((w.window, w.layers.len()), (None, 0));
    assert_eq!(
        w.kv(Some(display)),
        "captured=false\ncapture_samples=0/1\nwindow=none\nwindow_layers=none\n\
         display=1728x1117@0,0\nwindow_covers_display=unknown\n"
    );
    // Raised borderless on layer 27, then above the shield while the display is captured.
    let raised = [other_app.clone(), win(777, 27, (0, 0, 1728, 1117))];
    w.observe(false, &raised, &[777]);
    w.observe(false, &raised, &[777]);
    let shielded = [other_app, win(777, 2_147_483_631, (0, 0, 1728, 1117))];
    w.observe(true, &shielded, &[777]);
    w.observe(true, &shielded, &[777]);
    assert_eq!(
        w.kv(Some(display)),
        "captured=true\ncapture_samples=2/5\nwindow=1728x1117@0,0\n\
         window_layers=27,2147483631\ndisplay=1728x1117@0,0\nwindow_covers_display=yes\n"
    );
    // A window that leaves the notch's band free does not cover the display.
    let mut below = Watch::default();
    below.observe(false, &[win(777, 27, (0, 37, 1728, 1080))], &[777]);
    assert!(below.kv(Some(display)).ends_with(
        "window=1728x1080@0,37\nwindow_layers=27\ndisplay=1728x1117@0,0\nwindow_covers_display=no\n"
    ));
    assert!(
        below
            .kv(None)
            .ends_with("display=unknown\nwindow_covers_display=unknown\n")
    );
}

#[test]
fn experiment_line_says_which_vsync_and_whether_the_game_was_frontmost() {
    let outcome: BTreeMap<String, String> = "outcome=clean_exit\nexit_code=0\ngame_mode=on\n\
         focus=frontmost\nleaks=0\ngame_mode_on_ms=1797\nhitch_ms=41\nsteady_frames=2006\n\
         steady_p50_milli=8330\nsteady_p99_milli=16670\ncaptured=true\ncapture_samples=131/150\n\
         window=1728x1117@0,0\nwindow_layers=27,2147483631\ndisplay=1728x1117@0,0\n\
         window_covers_display=yes\ndrain=clean\n"
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let line = experiment_line(
        "capture_displays.capture.vsync_off",
        &LineFacts {
            outcome: &outcome,
            vsync: Some("0"),
            fps: Some("216.4"),
            capture_value: "y",
            found_game: true,
            full_screen_grant: false,
            focus: "frontmost",
            attended: true,
        },
    );
    assert_eq!(
        line,
        "capture_displays.capture.vsync_off: vsync=0 fps=216.4 capture_value=y captured=true \
         capture_samples=131/150 window_layers=27,2147483631 raised_window=1728x1117@0,0 \
         display=1728x1117@0,0 covers_display=yes outcome=clean_exit game_mode=on \
         game_mode_on_ms=1797 steady=2006 frames p50=8330 p99=16670 hitch_ms=41 found_game=yes \
         full_screen_grant=no drain=clean focus=frontmost targets_asserted=yes"
    );
    // A run whose game was never frontmost (row 52's first run) says so, and has no figures.
    let cli: BTreeMap<String, String> = [("outcome", "clean_exit"), ("game_mode", "identified")]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let line = experiment_line(
        "notch",
        &LineFacts {
            outcome: &cli,
            vsync: None,
            fps: None,
            capture_value: "unset",
            found_game: true,
            full_screen_grant: true,
            focus: "user-active-elsewhere",
            attended: false,
        },
    );
    assert_eq!(
        line,
        "notch: vsync=unknown fps=unknown capture_value=unset captured=none capture_samples=none \
         window_layers=none raised_window=none display=none covers_display=none \
         outcome=clean_exit game_mode=identified game_mode_on_ms=none steady=none hitch_ms=none \
         found_game=yes full_screen_grant=yes drain=none focus=user-active-elsewhere \
         targets_asserted=no"
    );
}

#[test]
fn a_case_process_is_named_by_its_arguments_or_its_executable() {
    let case = Path::new("/dev/it/run/native_feel_experiment_capture_displays_sik");
    // The game: the shim's loader, with the Windows command line as its arguments.
    assert!(case_process(
        "Z:\\dev\\it\\run\\prefixes\\x\\drive_c\\t\\d3d11tri.exe --borderless",
        Some(&case.join("shims/d3d11tri-wp15.app/Contents/MacOS/d3d11tri-wp15")),
        case
    ));
    // A process that names the case directory in its arguments.
    assert!(case_process(
        &format!("wineserver {}/prefixes/x", case.display()),
        Some(Path::new("/dev/runtimes/sik/bin/wineserver")),
        case
    ));
    // Another case's game, and a process whose executable cannot be read.
    assert!(!case_process(
        "d3d11tri.exe",
        Some(Path::new(
            "/dev/it/run/native_feel_t4_steady_pacing_sik/shims/a.app/Contents/MacOS/a"
        )),
        case
    ));
    assert!(!case_process("d3d11tri.exe", None, case));
}
