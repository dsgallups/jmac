//! What a session measures besides its outcome (WP-4.2; M4 contracts A1, A2; ARCHITECTURE §11.6,
//! §19 T4/T5): the Game Mode edges, the launch stages (first window, fullscreen, frontmost), the
//! Steam overlay diagnostic and the end-of-session reading of gamepolicyd's log. Pure: the
//! session's watcher (`session.rs`) feeds it what its probes saw and when.
//!
//! **Game Mode, three meanings (A2).** [`GameModeTrack`] keeps them apart: every change of the
//! probed state is an edge (`SessionEvent::GameMode`), [`GameModeTrack::current`] is what
//! `SessionState::Running.game_mode` shows, and [`GameModeTrack::best`] is the highest state the
//! session reached (`OutcomeRecord.game_mode`, `game_mode=`). Once the shim's pid is identified, a
//! probe that cannot name it any more (LaunchServices forgets a quitting app) is not an edge back
//! to `not_eligible`.
//!
//! **Stages (A1).** Each is the time from the session's start (the supervisor's `start`, the same
//! origin as `elapsed_ms` and `spawn_ms`) to the probe that first saw it: `first_window_ms`,
//! `fullscreen_ms` (a window of the session whose bounds equal a display's), `frontmost_ms` (the
//! frontmost app is the session's), `game_mode_on_ms` (the first `on` edge); `activation_ms` is
//! first window → frontmost.
//!
//! **Overlay (U8, research 09 §2 item 1).** For a Steam title: `absent`, `loaded` (Steam's
//! `gameoverlayrenderer*.dll` is mapped in a process of the session) or `ui` (the overlay's
//! `gameoverlayui*.exe` runs on the session's wineserver). The best state seen at the first window,
//! while the game runs and at its exit is recorded.

use std::path::Path;
use std::time::Duration;
use wtm_model::{GameModeState, Millis, OutcomeMetrics};

/// The order of the Game Mode states, for "the highest state reached".
pub(crate) fn rank(g: GameModeState) -> u8 {
    match g {
        GameModeState::NotEligible => 0,
        GameModeState::Identified => 1,
        GameModeState::Paused => 2,
        GameModeState::On => 3,
    }
}

/// How many edges a session keeps (a session that flips more often keeps its first ones).
const MAX_EDGES: usize = 1_000;

/// A session's Game Mode over time (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameModeTrack {
    current: GameModeState,
    best: GameModeState,
    first_on: Option<Duration>,
    edges: Vec<(Duration, GameModeState)>,
}

impl Default for GameModeTrack {
    fn default() -> GameModeTrack {
        GameModeTrack {
            current: GameModeState::NotEligible,
            best: GameModeState::NotEligible,
            first_on: None,
            edges: Vec::new(),
        }
    }
}

impl GameModeTrack {
    pub fn new() -> GameModeTrack {
        GameModeTrack::default()
    }

    /// A probe at `at` (since the session's start) read `state`; `Some(state)` when that is an
    /// edge.
    pub fn observe(&mut self, at: Duration, state: GameModeState) -> Option<GameModeState> {
        if state == self.current
            || (state == GameModeState::NotEligible && self.current != GameModeState::NotEligible)
        {
            return None;
        }
        self.current = state;
        if rank(state) > rank(self.best) {
            self.best = state;
        }
        if state == GameModeState::On && self.first_on.is_none() {
            self.first_on = Some(at);
        }
        if self.edges.len() < MAX_EDGES {
            self.edges.push((at, state));
        }
        Some(state)
    }

    /// Raises the highest state reached without an edge (gamepolicyd's log, read at the end).
    pub fn raise_best(&mut self, state: GameModeState) {
        if rank(state) > rank(self.best) {
            self.best = state;
        }
    }

    /// The state now (`SessionState::Running.game_mode`).
    pub fn current(&self) -> GameModeState {
        self.current
    }

    /// The highest state reached (`OutcomeRecord.game_mode`).
    pub fn best(&self) -> GameModeState {
        self.best
    }

    /// When the first `on` edge came.
    pub fn first_on(&self) -> Option<Duration> {
        self.first_on
    }

    /// Every edge, in order.
    pub fn edges(&self) -> &[(Duration, GameModeState)] {
        &self.edges
    }
}

/// When the launch stages were first seen (see the module docs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stages {
    pub first_window: Option<Duration>,
    pub fullscreen: Option<Duration>,
    pub frontmost: Option<Duration>,
}

impl Stages {
    /// Records a stage once (the first sighting wins).
    pub fn see(slot: &mut Option<Duration>, at: Duration) {
        if slot.is_none() {
            *slot = Some(at);
        }
    }

    /// Whether the probes after the first window still have something to find.
    pub fn pending(&self) -> bool {
        self.fullscreen.is_none() || self.frontmost.is_none()
    }

    /// `activation_ms`: first window → frontmost; `None` unless both were seen, frontmost no
    /// earlier than the window.
    pub fn activation(&self) -> Option<Duration> {
        self.frontmost?.checked_sub(self.first_window?)
    }
}

/// What the Steam overlay diagnostic saw (`overlay=`), in increasing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OverlayState {
    Absent,
    Loaded,
    Ui,
}

impl OverlayState {
    /// `absent`, `loaded` or `ui` (`outcome.json`'s and `run`'s value).
    pub fn key(self) -> &'static str {
        match self {
            OverlayState::Absent => "absent",
            OverlayState::Loaded => "loaded",
            OverlayState::Ui => "ui",
        }
    }

    /// The state from the session's mapped files and whether the overlay UI runs.
    pub fn of(mapped: &[std::path::PathBuf], ui_running: bool) -> OverlayState {
        if ui_running {
            OverlayState::Ui
        } else if mapped.iter().any(|p| is_overlay_dll(p)) {
            OverlayState::Loaded
        } else {
            OverlayState::Absent
        }
    }
}

/// Steam's overlay renderer (`gameoverlayrenderer.dll`, `GameOverlayRenderer64.dll`), mapped
/// into a game that called `SteamAPI_Init` before its device (research 09 §2).
pub fn is_overlay_dll(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|n| n.starts_with("gameoverlayrenderer") && n.ends_with(".dll"))
}

/// The overlay's UI process (`GameOverlayUI.exe`, `gameoverlayui64.exe`), from its argv (Wine
/// rewrites it to the Windows command line).
pub fn is_overlay_ui(args: &str) -> bool {
    crate::procs::windows_exe(args)
        .map(|e| crate::procs::file_name(e).to_ascii_lowercase())
        .is_some_and(|n| n.starts_with("gameoverlayui") && n.ends_with(".exe"))
}

/// The renderer log Steam's overlay DLL rewrites at each attach (research 09 §2 item 1), relative
/// to the prefix's `pfx`. The session copies it beside its `wine.log`.
pub const OVERLAY_RENDERER_LOG: &str =
    "drive_c/Program Files (x86)/Steam/logs/gameoverlay_renderer.txt";

/// The name of the copy in the session dir.
pub const OVERLAY_RENDERER_COPY: &str = "gameoverlay_renderer.txt";

/// gamepolicyd's `Found game GameProcess(…, pid=<pid>, …)` line for `pid`.
fn found_game(line: &str, pid: i32) -> bool {
    line.contains("Found game") && line.contains(&format!("pid={pid},"))
}

/// gamepolicyd's `Acquired assertion: … pid=<pid> …> attributes=[… FrontmostGrant …]` for `pid`.
fn frontmost_grant(line: &str, pid: i32) -> bool {
    line.contains("Acquired assertion")
        && line.contains("FrontmostGrant")
        && line.contains(&format!("pid={pid} "))
}

/// The Game Mode state gamepolicyd's own log gives `pid` ("Attended run 2 fixes" item 3): `None`
/// when it never found the pid; else `identified`, raised to `paused` by a `paused` status after
/// the find, and to `on` by an `on` status after the find **and** a `FrontmostGrant` to the pid
/// (the status key is global, so `on` alone could be another app's). A `--style compact` or
/// default-style `log show` of gamepolicyd.
pub fn game_mode_from_log(log: &str, pid: i32) -> Option<GameModeState> {
    use crate::os::GameModeStatus;
    let mut found = false;
    let mut granted = false;
    let mut saw_on = false;
    let mut best = GameModeState::NotEligible;
    for line in log.lines() {
        if found_game(line, pid) {
            found = true;
            best = best.max_by_rank(GameModeState::Identified);
            continue;
        }
        if !found {
            continue;
        }
        if frontmost_grant(line, pid) {
            granted = true;
        }
        match GameModeStatus::from_log_line(line) {
            Some(GameModeStatus::On) => saw_on = true,
            Some(GameModeStatus::Paused) => best = best.max_by_rank(GameModeState::Paused),
            _ => {}
        }
    }
    if !found {
        return None;
    }
    if saw_on && granted {
        best = GameModeState::On;
    }
    Some(best)
}

trait ByRank {
    fn max_by_rank(self, other: GameModeState) -> GameModeState;
}

impl ByRank for GameModeState {
    fn max_by_rank(self, other: GameModeState) -> GameModeState {
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// Sessions longer than this get no gamepolicyd log reading at their end: the probes saw their
/// edges (the read is for short sessions whose `on` stretch fell between two probes), and a long
/// `log show` window costs seconds.
pub const GAMEPOLICYD_LOG_MAX_SESSION: Duration = Duration::from_secs(600);

/// The deadline of the `log show` run.
pub const GAMEPOLICYD_LOG_DEADLINE: Duration = Duration::from_secs(10);

/// How long the session's end waits for a `log show` still running after the drain (it started at
/// the leader's exit, so it has had the quiet period and the drain already).
pub const GAMEPOLICYD_LOG_JOIN: Duration = Duration::from_secs(3);

/// Everything A1 measures, gathered by the watcher.
#[derive(Debug, Clone, Default)]
pub struct Measured {
    pub stages: Stages,
    pub game_mode_on: Option<Duration>,
    pub hitch_ms: Option<u64>,
    pub hud_frames: u64,
    pub steady: Option<wtm_model::SteadyFrames>,
    pub overlay: Option<OverlayState>,
}

fn ms(d: Duration) -> Millis {
    Millis::from(d)
}

impl Measured {
    /// `OutcomeRecord.metrics`: each value only when it was measured.
    pub fn metrics(&self) -> OutcomeMetrics {
        OutcomeMetrics {
            first_window_ms: self.stages.first_window.map(ms),
            fullscreen_ms: self.stages.fullscreen.map(ms),
            frontmost_ms: self.stages.frontmost.map(ms),
            game_mode_on_ms: self.game_mode_on.map(ms),
            activation_ms: self.stages.activation().map(ms),
            hitch_ms: self.hitch_ms.map(Millis),
            hud_frames: (self.hud_frames > 0)
                .then(|| u32::try_from(self.hud_frames).unwrap_or(u32::MAX)),
            steady: self.steady,
            // The diagnostics service fills it from winecoreaudio's channel (not measured yet).
            audio_latency_ms: None,
            overlay: self.overlay.map(|o| o.key().to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GameModeState as G;
    use std::path::PathBuf;

    fn s(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A2: every change is an edge; the current state follows it; the best stays the highest.
    #[test]
    fn every_change_is_an_edge_and_the_best_is_kept() {
        let mut t = GameModeTrack::new();
        assert_eq!(t.observe(s(100), G::NotEligible), None);
        assert_eq!(t.observe(s(1_700), G::Identified), Some(G::Identified));
        assert_eq!(t.observe(s(1_800), G::Identified), None);
        assert_eq!(t.observe(s(2_400), G::On), Some(G::On));
        assert_eq!(t.observe(s(5_000), G::Paused), Some(G::Paused));
        assert_eq!(t.current(), G::Paused);
        assert_eq!(t.observe(s(7_000), G::On), Some(G::On));
        assert_eq!(t.observe(s(9_000), G::Identified), Some(G::Identified));
        assert_eq!(t.best(), G::On);
        assert_eq!(t.first_on(), Some(s(2_400)), "the first on edge");
        assert_eq!(
            t.edges().iter().map(|e| e.1).collect::<Vec<_>>(),
            [G::Identified, G::On, G::Paused, G::On, G::Identified]
        );
        // A quitting app that LaunchServices no longer names is no edge.
        assert_eq!(t.observe(s(9_500), G::NotEligible), None);
        assert_eq!(t.current(), G::Identified);
        // The log can raise the best without an edge.
        let mut t = GameModeTrack::new();
        t.observe(s(1), G::Identified);
        t.raise_best(G::Paused);
        t.raise_best(G::Identified);
        assert_eq!((t.current(), t.best()), (G::Identified, G::Paused));
    }

    #[test]
    fn stages_and_activation() {
        let mut st = Stages::default();
        assert!(st.pending() && st.activation().is_none());
        Stages::see(&mut st.first_window, s(2_000));
        Stages::see(&mut st.first_window, s(3_000));
        Stages::see(&mut st.frontmost, s(2_300));
        assert_eq!(st.first_window, Some(s(2_000)));
        assert_eq!(st.activation(), Some(s(300)));
        assert!(st.pending());
        Stages::see(&mut st.fullscreen, s(2_600));
        assert!(!st.pending());
        // Frontmost before the window (an app in front without one) is no activation.
        let st = Stages {
            first_window: Some(s(5)),
            frontmost: Some(s(1)),
            fullscreen: None,
        };
        assert_eq!(st.activation(), None);
    }

    #[test]
    fn the_overlay_states() {
        let dll =
            PathBuf::from("/p/pfx/drive_c/Program Files (x86)/Steam/GameOverlayRenderer64.dll");
        let other = PathBuf::from("/p/pfx/drive_c/windows/system32/d3d11.dll");
        assert!(is_overlay_dll(&dll));
        assert!(is_overlay_dll(std::path::Path::new(
            "gameoverlayrenderer.dll"
        )));
        assert!(!is_overlay_dll(&other));
        assert!(!is_overlay_dll(std::path::Path::new(
            "gameoverlayrenderer.log"
        )));
        assert_eq!(
            OverlayState::of(std::slice::from_ref(&other), false),
            OverlayState::Absent
        );
        assert_eq!(
            OverlayState::of(&[other.clone(), dll.clone()], false),
            OverlayState::Loaded
        );
        assert_eq!(OverlayState::of(&[], true), OverlayState::Ui);
        assert!(
            OverlayState::Ui > OverlayState::Loaded && OverlayState::Loaded > OverlayState::Absent
        );
        assert_eq!(
            [OverlayState::Absent, OverlayState::Loaded, OverlayState::Ui].map(OverlayState::key),
            ["absent", "loaded", "ui"]
        );
        assert!(is_overlay_ui(
            "C:\\Program Files (x86)\\Steam\\GameOverlayUI64.exe -pid 284 -steampid 120"
        ));
        assert!(is_overlay_ui(
            "C:\\Program Files (x86)\\Steam\\gameoverlayui.exe"
        ));
        assert!(!is_overlay_ui(
            "C:\\Program Files (x86)\\Steam\\steam.exe -silent"
        ));
        assert!(!is_overlay_ui("/usr/bin/gameoverlayui64.exe.sh"));
    }

    // gamepolicyd's own lines (attended run 1, `log stream --style compact`), with the shim pid.
    const FOUND: &str = "2026-11-02 20:54:55.069 Df gamepolicyd[762:4ced51] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional(\"d3d11tri-wp15\"), pid=65506, euid=501, labelReason=infoPlist)";
    const FOUND_OTHER: &str = "2026-11-02 20:54:55.069 Df gamepolicyd[762:4ced51] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional(\"other\"), pid=1234, euid=501, labelReason=infoPlist)";
    const GRANT: &str = "2026-11-02 20:47:57.340 Df gamepolicyd[762:4b6ddb] [com.apple.gamepolicyd:Policy] Acquired assertion: <GPAssertion …> <GPTarget euid=501 pid=65506 name=d3d11tri-wp15> attributes=[FullScreenGrant, FrontmostGrant]";
    const ON: &str = "2026-11-02 20:47:57.346 Df gamepolicyd[762:4b6ddb] [com.apple.gamepolicyd:Common] Game mode status is now on.";
    const PAUSED: &str = "2026-11-02 20:54:55.072 Df gamepolicyd[762:4d059c] [com.apple.gamepolicyd:Common] Game mode status is now paused.";
    const OFF: &str = "2026-11-02 20:54:55.906 Df gamepolicyd[762:4ced51] [com.apple.gamepolicyd:Common] Game mode status is now off.";

    #[test]
    fn gamepolicyds_log_gives_the_pid_its_state() {
        let log = |lines: &[&str]| lines.join("\n");
        // Never found: nothing to say.
        assert_eq!(game_mode_from_log(&log(&[ON, OFF]), 65506), None);
        assert_eq!(
            game_mode_from_log(&log(&[FOUND_OTHER, GRANT, ON]), 65506),
            None
        );
        // Found, then statuses.
        assert_eq!(
            game_mode_from_log(&log(&[FOUND, OFF]), 65506),
            Some(G::Identified)
        );
        assert_eq!(
            game_mode_from_log(&log(&[FOUND, PAUSED, OFF]), 65506),
            Some(G::Paused)
        );
        // `on` needs the frontmost grant to the pid (the key is global).
        assert_eq!(
            game_mode_from_log(&log(&[FOUND, ON, OFF]), 65506),
            Some(G::Identified)
        );
        assert_eq!(
            game_mode_from_log(&log(&[FOUND, GRANT, ON, PAUSED, OFF]), 65506),
            Some(G::On)
        );
        // A status before the find is not this game's.
        assert_eq!(
            game_mode_from_log(&log(&[GRANT, ON, FOUND, OFF]), 65506),
            Some(G::Identified)
        );
        // Another pid's grant is not ours.
        assert_eq!(
            game_mode_from_log(&log(&[FOUND, &GRANT.replace("65506", "1234"), ON]), 65506),
            Some(G::Identified)
        );
    }

    #[test]
    fn metrics_hold_only_what_was_measured() {
        assert!(Measured::default().metrics().is_empty());
        let m = Measured {
            stages: Stages {
                first_window: Some(s(2_063)),
                fullscreen: Some(s(2_300)),
                frontmost: Some(s(2_250)),
            },
            game_mode_on: Some(s(2_900)),
            hitch_ms: Some(120),
            hud_frames: 900,
            steady: Some(wtm_model::SteadyFrames {
                frames: 600,
                p50_milli: 8_330,
                p99_milli: 9_100,
            }),
            overlay: Some(OverlayState::Loaded),
        }
        .metrics();
        assert_eq!(m.first_window_ms, Some(Millis(2_063)));
        assert_eq!(m.fullscreen_ms, Some(Millis(2_300)));
        assert_eq!(m.frontmost_ms, Some(Millis(2_250)));
        assert_eq!(m.activation_ms, Some(Millis(187)));
        assert_eq!(m.game_mode_on_ms, Some(Millis(2_900)));
        assert_eq!(m.hitch_ms, Some(Millis(120)));
        assert_eq!(m.hud_frames, Some(900));
        assert_eq!(m.steady.map(|s| s.frames), Some(600));
        assert_eq!(m.overlay.as_deref(), Some("loaded"));
        assert_eq!(m.audio_latency_ms, None);
    }
}
