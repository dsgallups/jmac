//! The pure parts of the native-feel cases that run under `frontmost-host`
//! (`native_feel_sik.rs`): the helper's modes and bounds, what a run's line is written from, and
//! whether a run counts. Nothing here starts Wine, asks the window server or takes a lock.
//!
//! `native_feel_sik.rs` (feature `fullscreen`, attended-lite) uses them. Their tests are in
//! `native_feel_harness.rs` (feature `wine-it`), so the unattended Wine tier runs them, and so
//! does `cargo nextest run -p wtm-it --features wine-it -E 'binary(native_feel_harness)'`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use wtm_model::FocusState;
use wtm_testkit::frontmost::HostResult;

/// `frontmost-host`'s deadline for one run. When it passes, the host kills the helper's process
/// group and still writes its result (`error=deadline of …`, no `case_exit`). The game leads a
/// process group of its own (`wtm_sys::spawn`), so that kill does not reach it: such a run is
/// over for its case ([`unmeasured`]), and the case's teardown ends what is left.
pub const HOST_DEADLINE: Duration = Duration::from_secs(120);

/// How long the helper watches the game of a mode that is not an experiment (R1, R13, T4, T5,
/// T7, `pre`), from the session's start. Those cases make one run and assert it at once.
pub const RUN_BOUND: Duration = Duration::from_secs(100);

/// How long the helper lets an experiment's game run, from the session's start, before it stops
/// the session through the product's ladder (`Supervisor::stop_session`, graceful first). The
/// slowest run expected is 3600 frames at the panel's 120 Hz, 30 s. With the ladder, the outcome
/// and the drain after it ([`HELPER_END`]) the helper still ends before [`HOST_DEADLINE`], so a
/// game that hangs is ended by its own supervisor and the helper says so (`outcome=`,
/// `stopped_at_bound_s=`), instead of the host killing the helper over a live game.
pub const EXPERIMENT_RUN_BOUND: Duration = Duration::from_secs(80);

/// What the helper needs before the session starts: the window-server warm-up, the attach and
/// the start itself. T4's host run (row 51, 2026-11-11) took 23.2 s in all: 1800 frames at
/// 120 Hz are 15 s and the first window came 2.1 s into the session, so everything else, this
/// included, took about 6 s.
pub const HELPER_START: Duration = Duration::from_secs(10);

/// What an experiment's helper needs after [`EXPERIMENT_RUN_BOUND`]: the stop ladder
/// (`Deadlines::default()`: 5 s graceful, 3 s SIGTERM, then the kill), the outcome, and the drain
/// (the server's 3 s linger plus 5 s, else `wineserver -k`).
pub const HELPER_END: Duration = Duration::from_secs(25);

/// What one run costs its case around the host's own time: the prefix clone, the shim, its
/// pre-warm and the shim's removal. T4's whole case, `finish` included, took 33.6 s for a 23.2 s
/// host run (row 51, 2026-11-11).
pub const RUN_SETUP: Duration = Duration::from_secs(10);

/// `wtm_testkit::frontmost::launch` waits this much longer than the host's deadline for a host
/// that hangs itself, then ends it from its recorded pids and fails.
pub const LAUNCH_GRACE: Duration = Duration::from_secs(30);

/// The end of a case whose run was not measured: `CaptureGuard`'s 5 s for a display left
/// captured, then `WineCase`'s drop: `wineserver -k` in each prefix (at once where no server
/// runs, which is every run that drained; bounded at 15 s for the last run's), the 2 s settle,
/// and the kill of what is left.
pub const CASE_END: Duration = Duration::from_secs(30);

/// The longest a case of `runs` experiment runs takes on a warm template: every run at the
/// host's deadline (a measured run ends before it, and the first run that is not measured ends
/// the case), the last one with a host that hung itself, and the case's end. nextest's kill for
/// the case must not come before this (`.config/nextest.toml`, [`nextest_kill_after`]): its kill
/// skips `CaptureGuard::drop` and `WineCase::drop`.
pub fn case_bound(runs: u32) -> Duration {
    (HOST_DEADLINE + RUN_SETUP) * runs + LAUNCH_GRACE + CASE_END
}

/// nextest's kill time for `test` in the `wine` profile: `period` × `terminate-after` of the
/// `[[profile.wine.overrides]]` entry of `toml` whose filter names `test(=<test>)`. `None` when
/// no entry names it (the profile's own bound then applies) or its `slow-timeout` is not
/// `{ period = "<n>s", terminate-after = <m> }`.
pub fn nextest_kill_after(toml: &str, test: &str) -> Option<Duration> {
    let name = format!("test(={test})");
    let number = |line: &str, after: &str| -> Option<u64> {
        let digits: String = line
            .split_once(after)?
            .1
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    };
    toml.split("[[profile.wine.overrides]]")
        .skip(1)
        .find_map(|entry| {
            // The entry's own keys: up to the next table.
            let keys: Vec<&str> = entry
                .lines()
                .map(str::trim)
                .take_while(|l| !l.starts_with('['))
                .collect();
            keys.iter()
                .any(|l| l.starts_with("filter") && l.contains(&name))
                .then_some(keys)
        })?
        .into_iter()
        .find(|l| l.starts_with("slow-timeout"))
        .and_then(|l| {
            let period = number(l, "period = \"")?;
            l.contains(&format!("period = \"{period}s\""))
                .then_some(())?;
            Some(Duration::from_secs(
                period * number(l, "terminate-after = ")?,
            ))
        })
}

/// Set to `1` by an unattended run of T4/T5/T7 or of an experiment: a run where the shim is not
/// frontmost then passes on identity and `FullScreenGrant` alone (the experiments: on a clean
/// end alone). Without it such a run fails, so rows 51 and 52 never report green with nothing
/// measured.
pub const UNATTENDED: &str = "WTM_IT_UNATTENDED";

/// The host handed activation to the shim and saw it frontmost: an attended-lite run.
pub fn game_was_frontmost(host: &HostResult) -> bool {
    host.activated && host.focus == Some(FocusState::Frontmost)
}

/// Why an experiment's run under `frontmost-host` does not count, or `None` when it was
/// measured. In this order: the helper did not exit 0 (it panicked, or the host killed it at
/// [`HOST_DEADLINE`]: its game and wineserver may still be running); the game did not exit
/// cleanly (a crash, or the helper stopped it at [`EXPERIMENT_RUN_BOUND`]); the helper's drain
/// was not clean; the game was never frontmost and the run does not say it is unattended
/// ([`UNATTENDED`]). `outcome` is the helper's `key=value` file.
///
/// A case must not make another run after one that is not measured, and must not `finish`
/// (which deletes the case directory): the next run's prefix, shim and hand-off would share the
/// Mac with the last run's game (`frontmost-host` hands activation to the first running app
/// with the shim's bundle id, which could be the old game).
pub fn unmeasured(
    host: &HostResult,
    outcome: &BTreeMap<String, String>,
    unattended: bool,
) -> Option<String> {
    let get = |k: &str| outcome.get(k).map_or("none", String::as_str);
    if host.case_exit != Some(0) {
        return Some(format!(
            "the helper did not end cleanly (case_exit={}, host error: {}), so its game may \
             still be running",
            host.case_exit
                .map_or_else(|| "none".to_owned(), |c| c.to_string()),
            host.error.as_deref().unwrap_or("none"),
        ));
    }
    if get("outcome") != "clean_exit" {
        return Some(match outcome.get("stopped_at_bound_s") {
            Some(s) => format!(
                "outcome={}: the game was still running at the helper's {s} s bound and the \
                 helper stopped it",
                get("outcome")
            ),
            None => format!("outcome={}, not clean_exit", get("outcome")),
        });
    }
    if get("drain") != "clean" {
        return Some(format!("drain={}, not clean", get("drain")));
    }
    if !game_was_frontmost(host) && !unattended {
        return Some(format!(
            "the shim was not frontmost (focus={}, activated={}), so the run measured nothing; \
             an unattended run sets {UNATTENDED}=1",
            host.focus.map_or("unknown", |f| f.key()),
            host.activated
        ));
    }
    None
}

/// What `native_feel_activation_helper` (`native_feel_sik.rs`) runs in a
/// `WTM_IT_ACTIVATION_MODE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperMode {
    /// `d3d11tri.exe`'s arguments.
    pub args: &'static [&'static str],
    /// `HKCU\Software\Wine\Mac Driver` values, set by the supervisor's online writer before the
    /// game starts.
    pub mac_driver: &'static [(&'static str, &'static str)],
    /// The bench's HUD log (`hud.csv`), which the steady state and the engage hitch are read
    /// from (T4, T5).
    pub hud: bool,
    /// A display experiment of row 52: the helper watches the main display's capture state and
    /// the game's own windows while the game runs ([`Watch`]), stops a game that is still
    /// running at [`EXPERIMENT_RUN_BOUND`], and drains its supervisor before it exits, so the
    /// case's next run starts with this one's wineserver gone and the prefix's `user.reg`
    /// written.
    pub experiment: bool,
}

impl HelperMode {
    pub const fn plain(args: &'static [&'static str]) -> HelperMode {
        HelperMode {
            args,
            mac_driver: &[],
            hud: false,
            experiment: false,
        }
    }

    pub const fn experiment(
        args: &'static [&'static str],
        mac_driver: &'static [(&'static str, &'static str)],
    ) -> HelperMode {
        HelperMode {
            args,
            mac_driver,
            hud: true,
            experiment: true,
        }
    }

    /// How long the helper lets the game run, from the session's start.
    pub const fn run_bound(&self) -> Duration {
        if self.experiment {
            EXPERIMENT_RUN_BOUND
        } else {
            RUN_BOUND
        }
    }
}

/// The Mac Driver key and the capture experiment's value in it.
pub const MAC_DRIVER_KEY: &str = "Software\\Wine\\Mac Driver";
pub const CAPTURE_VALUE: &str = "CaptureDisplaysForFullscreen";
pub const CAPTURE_DISPLAYS: &[(&str, &str)] = &[(CAPTURE_VALUE, "y")];

/// The helper's modes: `gamemode` (R1, and any unknown mode), `activation` (R13, windowed),
/// WP-4.2's `t4`, `t5`, `t7`, `pre`, and row 52's display experiments (`borderless-v1`,
/// `capture-v1`, `borderless-v0`, `capture-v0`, `notch`; `v0` is `--vsync 0`). Every mode but
/// `activation` runs borderless (Wine's fullscreen window).
pub fn helper_mode(mode: &str) -> HelperMode {
    // T4 needs ≥ 600 frames from Game Mode on + 1 s, at up to 120 Hz.
    const TARGET: &[&str] = &["--borderless", "--frames", "1800"];
    // Unthrottled, DXMT presented a windowed triangle at 216 fps on this lane (spike 02,
    // `sik-d3d11-dxmt-nv`): about 17 s to watch for tearing, and 30 s if the panel's 120 Hz
    // holds the game back after all.
    const VSYNC_OFF: &[&str] = &["--borderless", "--frames", "3600", "--vsync", "0"];
    match mode {
        "t4" | "t5" | "pre" => HelperMode {
            hud: true,
            ..HelperMode::plain(TARGET)
        },
        "t7" => HelperMode::plain(&["--borderless", "--frames", "300"]),
        "activation" => {
            HelperMode::plain(&["--frames", "600", "--width", "640", "--height", "360"])
        }
        "borderless-v1" => HelperMode::experiment(TARGET, &[]),
        "capture-v1" => HelperMode::experiment(TARGET, CAPTURE_DISPLAYS),
        "borderless-v0" => HelperMode::experiment(VSYNC_OFF, &[]),
        "capture-v0" => HelperMode::experiment(VSYNC_OFF, CAPTURE_DISPLAYS),
        // Ten seconds at 120 Hz for the user's look at the notch.
        "notch" => HelperMode::experiment(&["--borderless", "--frames", "1200"], &[]),
        _ => HelperMode::plain(&["--borderless", "--frames", "600"]),
    }
}

/// The capture experiment's runs in order: the line's key and the helper's mode.
pub const CAPTURE_RUNS: [(&str, &str); 4] = [
    ("capture_displays.borderless.vsync_on", "borderless-v1"),
    ("capture_displays.capture.vsync_on", "capture-v1"),
    ("capture_displays.borderless.vsync_off", "borderless-v0"),
    ("capture_displays.capture.vsync_off", "capture-v0"),
];

/// What the helper saw while an experiment's game ran, one sample per 100 ms: whether the main
/// display was captured, and the largest visible window of the game's own processes
/// (`wtm_sys::windows::largest_visible_of`, never another app's window).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Watch {
    pub samples: u32,
    /// The samples at which the display was captured.
    pub captured: u32,
    /// The largest the game's window was.
    pub window: Option<wtm_sys::windows::Bounds>,
    /// The layer of the game's largest window, one entry per change. Wine's raised fullscreen
    /// window is on layer 27 (`wtm_sys::windows::WindowInfo::layer`); with the displays captured
    /// the Mac driver puts it above the shield (`CGShieldingWindowLevel() + 1` or one more,
    /// `CaptureGuard`'s docs in `native_feel_sik.rs`), so this is a second sign of a capture, read
    /// from the window list
    /// and not from `CGDisplayIsCaptured`.
    pub layers: Vec<i32>,
}

impl Watch {
    /// The most layer changes kept: a window flapping between two levels stops here.
    const LAYERS: usize = 16;

    pub fn observe(
        &mut self,
        captured: bool,
        windows: &[wtm_sys::windows::WindowInfo],
        pids: &[i32],
    ) {
        self.samples += 1;
        self.captured += u32::from(captured);
        let Some(w) = wtm_sys::windows::largest_visible_of(windows, pids) else {
            return;
        };
        if self.window.is_none_or(|b| w.bounds.area() > b.area()) {
            self.window = Some(w.bounds);
        }
        if self.layers.last() != Some(&w.layer) && self.layers.len() < Self::LAYERS {
            self.layers.push(w.layer);
        }
    }

    /// The outcome's lines: `captured`, `capture_samples` (captured/all), `window`,
    /// `window_layers`, `display` and `window_covers_display` (the window's bounds are exactly
    /// the display's frame, as the session's `fullscreen_ms` reads it).
    pub fn kv(&self, display: Option<wtm_sys::display::DisplayFrame>) -> String {
        let rect = |x: i32, y: i32, w: u32, h: u32| format!("{w}x{h}@{x},{y}");
        let window = self.window.map(|b| rect(b.x, b.y, b.width, b.height));
        let frame = display.map(|d| rect(d.x, d.y, d.width, d.height));
        let covers = match (&window, &frame) {
            (Some(w), Some(d)) if w == d => "yes",
            (Some(_), Some(_)) => "no",
            _ => "unknown",
        };
        let layers = self
            .layers
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "captured={}\ncapture_samples={}/{}\nwindow={}\nwindow_layers={}\ndisplay={}\n\
             window_covers_display={covers}\n",
            self.captured > 0,
            self.captured,
            self.samples,
            window.as_deref().unwrap_or("none"),
            if layers.is_empty() { "none" } else { &layers },
            frame.as_deref().unwrap_or("unknown"),
        )
    }
}

/// What one experiment run's line is written from.
pub struct LineFacts<'a> {
    /// The helper's outcome (`key=value`), [`Watch::kv`]'s keys included.
    pub outcome: &'a BTreeMap<String, String>,
    /// `d3d11tri`'s own `vsync=` and `fps=` (the session's `wine.log`).
    pub vsync: Option<&'a str>,
    pub fps: Option<&'a str>,
    /// `CaptureDisplaysForFullscreen` in the prefix's `user.reg` after the run.
    pub capture_value: &'a str,
    pub found_game: bool,
    pub full_screen_grant: bool,
    pub focus: &'a str,
    pub attended: bool,
}

/// One experiment run's line (`m4-native-feel.md`): which vsync the program ran with, whether the
/// display was captured and where the game's own window was, the session's Game Mode and pacing
/// measures, and whether the game was frontmost when they were taken (`focus=`,
/// `targets_asserted=`). A key the helper did not write reads `none`.
pub fn experiment_line(key: &str, f: &LineFacts<'_>) -> String {
    let get = |k: &str| f.outcome.get(k).map_or("none", String::as_str);
    let steady = match (
        f.outcome.get("steady_frames"),
        f.outcome.get("steady_p50_milli"),
        f.outcome.get("steady_p99_milli"),
    ) {
        (Some(n), Some(p50), Some(p99)) => format!("{n} frames p50={p50} p99={p99}"),
        _ => "none".to_owned(),
    };
    let yes_no = |b: bool| if b { "yes" } else { "no" };
    format!(
        "{key}: vsync={} fps={} capture_value={} captured={} capture_samples={} \
         window_layers={} raised_window={} display={} covers_display={} outcome={} game_mode={} \
         game_mode_on_ms={} steady={steady} hitch_ms={} found_game={} full_screen_grant={} \
         drain={} focus={} targets_asserted={}",
        f.vsync.unwrap_or("unknown"),
        f.fps.unwrap_or("unknown"),
        f.capture_value,
        get("captured"),
        get("capture_samples"),
        get("window_layers"),
        get("window"),
        get("display"),
        get("window_covers_display"),
        get("outcome"),
        get("game_mode"),
        get("game_mode_on_ms"),
        get("hitch_ms"),
        yes_no(f.found_game),
        yes_no(f.full_screen_grant),
        get("drain"),
        f.focus,
        yes_no(f.attended),
    )
}

/// Whether a process belongs to the case at `case_dir`: its arguments name the directory, or its
/// executable is in it (a DirectShim game runs the shim's loader, `<case>/shims/<slug>.app/…`,
/// whatever Wine rewrote its arguments to).
pub fn case_process(args: &str, exe: Option<&Path>, case_dir: &Path) -> bool {
    args.contains(&*case_dir.to_string_lossy()) || exe.is_some_and(|e| e.starts_with(case_dir))
}
