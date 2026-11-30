//! The bench's math (ARCHITECTURE §19 T4/T6; MILESTONES WP-4.4 tasks 2–3; kickoff WP-4.4 tasks
//! 3, 5, 6): frame statistics from a session's `hud.csv`, the games' own results files, the
//! per-run records, and the T6 gate against a stored baseline.
//!
//! - **The measured window** ([`Window`]): T4 measures "from Game Mode on + 1 s". In HUD time
//!   (0 at the first presented frame, which is the first window [I]) that is
//!   `game_mode_on_ms − first_window_ms + 1000`, both from the session's outcome metrics. A run
//!   without both (windowed, so no Game Mode; or a build that does not measure them yet) starts
//!   at the first frame + [`WARM_IN_MS`], and its record says so (`window_from`). Game Mode
//!   starts the window only when it came on within [`GAME_MODE_EDGE_MS`] of the first window
//!   ([`Window::start`]): a later edge is in mid-benchmark, a window from it would cover only
//!   the benchmark's rest, and the frames before it ran outside Game Mode. Such a run is
//!   measured from the first frame + [`WARM_IN_MS`], as a run without the edge, and does not
//!   count ([`WindowStart::late_game_mode_ms`], [`run_problem`]). The bound can be longer than a
//!   short benchmark (Godot's 5 s scene ran about 4.9 s from its first window; the suite's is 20 s
//!   since decision 15 (a)), so an edge inside it can still be in mid-benchmark: each run records
//!   where its window started
//!   (`window_from_ms`), and a row whose runs start apart says so ([`summarize`]). A benchmark
//!   that leaves the game idling afterwards (vkQuake's console after `timedemo`) ends the
//!   window at the game's own frame count ([`Window::until_frame`]): the benchmark's frames end
//!   no later than that index, so the idle frames are never measured.
//! - **Per run** ([`run_stats_in`]): the present intervals inside the window, in microseconds.
//!   `fps_median` is 1 s over the median interval; `fps_p1_low` ("1 % low") is 1 s over the
//!   99th-percentile interval; `stutter_per_min_milli` counts the frames longer than twice the
//!   median, per minute of measured time, in thousandths. Nearest-rank percentiles, integers
//!   throughout (§3.3: no floats in the reports).
//! - **Valid runs** ([`run_problem`]): a run counts only when it ended as a benchmark ends (it
//!   exited, or the stop ladder ended it at its timeout), Game Mode did not come on in
//!   mid-benchmark, its window has an end where it needs one, and it measured at least the
//!   case's `min_frames` (T4: 600). Any other run is kept in the record with its reason
//!   (`invalid`) and left out of the figures. A run short of frames whose window Game Mode
//!   started says where it started: the missing frames may be before it.
//! - **Per case** ([`aggregate`], [`summarize`]): the median of the valid runs' figures (with 3
//!   runs, the middle one), and their frames summed. A row without a valid run is `invalid`. A
//!   row whose valid runs do not share one window start (`window_from`: Game Mode came on at
//!   the start of some and not of others) says so (`note`), and so does a row whose valid runs'
//!   windows start more than [`WINDOW_SPREAD_MS`] apart (`window_from_ms`: Game Mode came on at
//!   different times inside the bound).
//! - **Cold and warm** ([`Cache`]): a cold run starts with the game's known shader caches
//!   emptied ([`cold_cache_paths`]; each run records what it emptied); warm runs follow one
//!   warm-up run that is not measured. A cold row whose runs emptied nothing says so (`note`).
//! - **The game's own FPS** ([`own_fps_milli`], [`SummaryRow::own_fps_milli`]): the HUD's
//!   figures are present rates, and under vsync a present rate stops at the display's refresh
//!   (the stored baseline: 120 on every row, whatever the game renders). A game whose reader
//!   gives results (a timedemo line, DarkPlaces' `benchmark.log`) also has the rate it measured
//!   itself: a run's own FPS is the median of its results' FPS, a row's the median over its
//!   valid runs, in thousandths.
//! - **Capped** ([`fps_capped_at_hz`], [`SummaryRow::fps_capped_at_hz`]): a row whose best FPS
//!   figure (its own FPS, else the HUD's median) is within [`CAP_WITHIN_PCT`] % of the refresh
//!   rate of a display its valid runs saw ([`display_refresh_milli_hz`], from each session's
//!   recorded plan inputs) sits at that refresh. Such a row names the rate and says so (`note`):
//!   a change above the refresh does not show in it. A row none of whose valid runs recorded
//!   a display names no rate and says that its cap could not be judged ([`CAP_UNKNOWN_NOTE`]).
//! - **T6** ([`compare`]): only warm rows gate. A warm case fails at a median FPS drop of 7 % or
//!   more (exactly −7 % fails) or a stutter rise of 25 % or more (with a zero baseline, more than
//!   [`STUTTER_FLOOR_MILLI`]); a baseline case the results lack, or have only invalid runs of,
//!   fails; a case the baseline lacks is listed and passes; a baseline row without a valid run
//!   never gates. Where the baseline row has the game's own FPS, that figure gates too, by the
//!   same 7 %, beside the HUD's median (which still sees the presents themselves fall): the
//!   capped present rate alone would pass whatever the game renders above the refresh. A
//!   results row without it then fails (the figure the baseline gates on is missing: the game's
//!   results were not read, or the summary was written before the field). A baseline without
//!   it gates on the HUD's median alone, as before. A warm row that passes says what its pass
//!   does not show: that a row is capped (the baseline row's marker, else the results row's:
//!   a baseline written before the field carries none), and that the results' own FPS was not
//!   compared (a baseline row without one). A [`Delta`] carries each side's cap
//!   (`fps_capped_at_hz` is the results row's, `baseline_fps_capped_at_hz` the baseline's).
//! - **Files**: `$DATA/diag/bench/<stamp>/<case>.json` per case ([`CaseRecord`]) and
//!   `summary.json` ([`Summary`]); a baseline (`bench/baselines/m4.json`) is a stored summary,
//!   compared with the newest summary of the same target ([`latest_summary_for`]).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Frames in the first this many milliseconds of a run are not measured.
pub const WARM_IN_MS: u64 = 1000;
/// Game Mode starts a run's window only when it came on at most this many milliseconds after
/// the first window. T5 has it on within 1 s of fullscreen and frontmost (0.56 s measured), and
/// a benchmark that gets Game Mode starts fullscreen, so 10 s is generous; an edge later than
/// that is in mid-benchmark ([`Window::start`]).
pub const GAME_MODE_EDGE_MS: u64 = 10_000;
/// A row's valid runs whose windows start more than this many milliseconds apart are noted
/// ([`summarize`]). T5's budget again: runs that got Game Mode at their start begin within
/// about 1 s of each other; with a wider spread (edges at different times inside
/// [`GAME_MODE_EDGE_MS`]) the runs do not cover the same part of the benchmark.
pub const WINDOW_SPREAD_MS: u64 = 1000;
/// T6: a median FPS drop of this many percent or more fails.
pub const FPS_DROP_PCT: u64 = 7;
/// T6: a stutter rise of this many percent or more fails.
pub const STUTTER_RISE_PCT: u64 = 25;
/// T6 with a zero-stutter baseline: more than one stutter per minute fails.
pub const STUTTER_FLOOR_MILLI: u32 = 1000;
/// An FPS figure within this many percent of a display's refresh rate sits at it
/// ([`fps_capped_at_hz`]): 118.8 to 121.2 at 120 Hz, well inside T6's [`FPS_DROP_PCT`].
pub const CAP_WITHIN_PCT: u64 = 1;
/// The schema of [`Summary`] and [`CaseRecord`].
pub const SCHEMA: u32 = 1;
/// The summary's file name in a bench directory.
pub const SUMMARY: &str = "summary.json";

/// Cold or warm shader caches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cache {
    Cold,
    Warm,
}

impl Cache {
    pub fn key(self) -> &'static str {
        match self {
            Cache::Cold => "cold",
            Cache::Warm => "warm",
        }
    }
}

/// The present intervals (µs) of a `hud.csv` (`frame,interval_ms,…`; the header and any other
/// line are skipped).
pub fn hud_intervals_us(csv: &str) -> Vec<u64> {
    csv.lines()
        .filter_map(|l| {
            let f = l.split(',').nth(1)?.trim();
            let ms: f64 = f.parse().ok()?;
            (ms.is_finite() && ms > 0.0).then(|| (ms * 1000.0).round() as u64)
        })
        .collect()
}

/// One run's figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStats {
    /// Frames measured (after the warm-in).
    pub frames: u32,
    pub fps_median: u32,
    pub fps_p1_low: u32,
    pub stutter_per_min_milli: u32,
    /// Measured time, ms.
    pub measured_ms: u64,
}

/// The nearest-rank `q` (0–1) of sorted `v`.
fn rank(v: &[u64], q_milli: u64) -> u64 {
    let n = v.len() as u64;
    if n == 0 {
        return 0;
    }
    // round((n - 1) * q)
    let i = ((n - 1) * q_milli + 500) / 1000;
    v[usize::try_from(i).unwrap_or(usize::MAX).min(v.len() - 1)]
}

fn fps_of(interval_us: u64) -> u32 {
    if interval_us == 0 {
        return 0;
    }
    u32::try_from((1_000_000 + interval_us / 2) / interval_us).unwrap_or(u32::MAX)
}

/// The part of a run's HUD log that is measured (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// HUD time (ms after the first frame) where measuring starts.
    pub from_ms: u64,
    /// Frames from this index on (0-based, in HUD order) are not measured: the game's own count
    /// of its benchmark frames, when it idles afterwards.
    pub until_frame: Option<u64>,
}

/// Where a [`Window`] starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowFrom {
    /// Game Mode on + 1 s (T4).
    GameMode,
    /// The first frame + [`WARM_IN_MS`]: no Game Mode edge was measured, or none that can start
    /// a window ([`Window::start`]).
    FirstFrame,
}

impl WindowFrom {
    pub fn key(self) -> &'static str {
        match self {
            WindowFrom::GameMode => "game-mode+1s",
            WindowFrom::FirstFrame => "first-frame+1s",
        }
    }
}

/// The start of a run's [`Window`] from its session's metrics ([`Window::start`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowStart {
    /// HUD time (ms after the first frame) where measuring starts.
    pub from_ms: u64,
    pub from: WindowFrom,
    /// Game Mode came on this many milliseconds after the first window, which is more than
    /// [`GAME_MODE_EDGE_MS`]: in mid-benchmark. The window then starts at the first frame +
    /// [`WARM_IN_MS`] and the run does not count ([`run_problem`]).
    pub late_game_mode_ms: Option<u64>,
}

impl Window {
    /// From the first frame + [`WARM_IN_MS`], to the end of the log.
    pub const FIRST_FRAME: Window = Window {
        from_ms: WARM_IN_MS,
        until_frame: None,
    };

    /// T4's start from a session's metrics (both measured from Play): Game Mode on + 1 s in HUD
    /// time when both are known and Game Mode came on after the first window, by at most
    /// [`GAME_MODE_EDGE_MS`]; else the first frame + [`WARM_IN_MS`]. A Game Mode edge later than
    /// that never starts a window (it would start in mid-benchmark): the start is the first
    /// frame's, and it carries how late the edge was ([`WindowStart::late_game_mode_ms`]).
    pub fn start(first_window_ms: Option<u64>, game_mode_on_ms: Option<u64>) -> WindowStart {
        let first_frame = WindowStart {
            from_ms: WARM_IN_MS,
            from: WindowFrom::FirstFrame,
            late_game_mode_ms: None,
        };
        // How long after the first window Game Mode came on (`None`: not both, or before it).
        let after = first_window_ms
            .zip(game_mode_on_ms)
            .and_then(|(fw, gm)| gm.checked_sub(fw));
        match after {
            Some(after) if after <= GAME_MODE_EDGE_MS => WindowStart {
                from_ms: after + 1000,
                from: WindowFrom::GameMode,
                late_game_mode_ms: None,
            },
            Some(late) => WindowStart {
                late_game_mode_ms: Some(late),
                ..first_frame
            },
            None => first_frame,
        }
    }
}

/// [`run_stats_in`] over [`Window::FIRST_FRAME`].
pub fn run_stats(intervals_us: &[u64]) -> Option<RunStats> {
    run_stats_in(intervals_us, &Window::FIRST_FRAME)
}

/// A run's figures from its intervals (µs, in frame order) inside `w`; `None` when nothing is
/// inside.
pub fn run_stats_in(intervals_us: &[u64], w: &Window) -> Option<RunStats> {
    let mut t = 0u64;
    let from_us = w.from_ms.saturating_mul(1000);
    let measured: Vec<u64> = intervals_us
        .iter()
        .copied()
        .enumerate()
        .filter(|(i, iv)| {
            let before_end = w.until_frame.is_none_or(|u| (*i as u64) < u);
            let keep = t >= from_us && before_end;
            t = t.saturating_add(*iv);
            keep
        })
        .map(|(_, iv)| iv)
        .collect();
    if measured.is_empty() {
        return None;
    }
    let mut sorted = measured.clone();
    sorted.sort_unstable();
    let p50 = rank(&sorted, 500);
    let p99 = rank(&sorted, 990);
    let total_us: u64 = measured.iter().sum();
    let stutters = measured
        .iter()
        .filter(|i| **i > p50.saturating_mul(2))
        .count() as u64;
    // stutters / (total_us / 60e6) * 1000, rounded; 0 without measured time.
    let per_min_milli = (stutters.saturating_mul(60_000_000_000) + total_us / 2)
        .checked_div(total_us)
        .unwrap_or(0);
    Some(RunStats {
        frames: u32::try_from(measured.len()).unwrap_or(u32::MAX),
        fps_median: fps_of(p50),
        fps_p1_low: fps_of(p99),
        stutter_per_min_milli: u32::try_from(per_min_milli).unwrap_or(u32::MAX),
        measured_ms: total_us / 1000,
    })
}

/// The lower median.
fn median(mut v: Vec<u32>) -> u32 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[(v.len() - 1) / 2]
}

/// A case's figures over its measured runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseStats {
    pub runs: u32,
    pub frames: u32,
    pub fps_median: u32,
    pub fps_p1_low: u32,
    pub stutter_per_min_milli: u32,
}

/// The medians of `runs`' figures (see the module docs); `None` without a run.
pub fn aggregate(runs: &[RunStats]) -> Option<CaseStats> {
    if runs.is_empty() {
        return None;
    }
    Some(CaseStats {
        runs: u32::try_from(runs.len()).unwrap_or(u32::MAX),
        frames: runs.iter().fold(0u32, |a, r| a.saturating_add(r.frames)),
        fps_median: median(runs.iter().map(|r| r.fps_median).collect()),
        fps_p1_low: median(runs.iter().map(|r| r.fps_p1_low).collect()),
        stutter_per_min_milli: median(runs.iter().map(|r| r.stutter_per_min_milli).collect()),
    })
}

// ---- the games' own results -----------------------------------------------------------------

/// One timedemo result as the game printed it: frames, time and average FPS (milli-units).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timedemo {
    pub frames: u64,
    pub seconds_milli: u64,
    pub fps_milli: u64,
    /// DarkPlaces' one-second FPS min/avg/max, when printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_second_min_avg_max: Option<(u32, u32, u32)>,
    /// DarkPlaces' `run N` (1-based), when printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u32>,
}

/// `12.345` → 12345 (milli-units; at most 3 decimals kept, rounded).
fn milli(s: &str) -> Option<u64> {
    let v: f64 = s.trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| (v * 1000.0).round() as u64)
}

/// The words of `line` after the first occurrence of `marker`.
fn words_after<'a>(line: &'a str, marker: &str) -> Option<Vec<&'a str>> {
    let i = line.find(marker)?;
    Some(line[i + marker.len()..].split_whitespace().collect())
}

/// A Quake-family timedemo line: `<n> frames <s> seconds <f> fps` (vkQuake, DarkPlaces), with
/// DarkPlaces' `, one-second fps min/avg/max: a b c` when present.
pub fn quake_timedemo(line: &str) -> Option<Timedemo> {
    let w: Vec<&str> = line.split_whitespace().collect();
    let at = w.windows(6).position(|x| {
        x[1] == "frames" && x[3] == "seconds" && x[5].trim_end_matches(',') == "fps"
    })?;
    let frames: u64 = w[at].parse().ok()?;
    let seconds_milli = milli(w[at + 2])?;
    let fps_milli = milli(w[at + 4])?;
    let one_second_min_avg_max = words_after(line, "min/avg/max:").and_then(|v| {
        let n = |i: usize| {
            v.get(i)
                .and_then(|s| s.parse::<f64>().ok())
                .map(|f| f.round() as u32)
        };
        Some((n(0)?, n(1)?, n(2)?))
    });
    let run = words_after(line, "| run ").and_then(|v| v.first()?.parse().ok());
    Some(Timedemo {
        frames,
        seconds_milli,
        fps_milli,
        one_second_min_avg_max,
        run,
    })
}

/// A ZDoom-family timedemo line: `<n> gametics in <m> realtics (<f> fps)` (UZDoom; the tics are
/// 1/35 s).
pub fn zdoom_timedemo(line: &str) -> Option<Timedemo> {
    let w: Vec<&str> = line.split_whitespace().collect();
    let at = w
        .windows(5)
        .position(|x| x[1] == "gametics" && x[2] == "in" && x[4] == "realtics")?;
    let frames: u64 = w[at].parse().ok()?;
    let realtics: u64 = w[at + 3].parse().ok()?;
    let fps = w.get(at + 5)?.trim_start_matches('(');
    let fps_milli = milli(fps)?;
    Some(Timedemo {
        frames,
        seconds_milli: (realtics * 1000 + 17) / 35,
        fps_milli,
        one_second_min_avg_max: None,
        run: None,
    })
}

/// The timedemo results in a game's console output (`wine.log` lines), Quake or ZDoom style.
pub fn timedemo_console(log: &str) -> Vec<Timedemo> {
    log.lines()
        .filter_map(|l| quake_timedemo(l).or_else(|| zdoom_timedemo(l)))
        .collect()
}

/// DarkPlaces' `benchmark.log` (Xonotic `-benchmark … -benchmarkruns N`): one line per run,
/// `date … | enginedate … | demo … | commandline … | run N | result <timedemo line>`.
pub fn darkplaces_log(text: &str) -> Vec<Timedemo> {
    text.lines().filter_map(quake_timedemo).collect()
}

/// A run's own FPS in thousandths: the (lower) median of the rates its results give, one per
/// timedemo (vkQuake prints one; DarkPlaces one per `-benchmarkruns` pass, and the median
/// leaves a pass that stands apart out). `None` without a result.
pub fn own_fps_milli(results: &[Timedemo]) -> Option<u32> {
    if results.is_empty() {
        return None;
    }
    Some(median(
        results
            .iter()
            .map(|r| u32::try_from(r.fps_milli).unwrap_or(u32::MAX))
            .collect(),
    ))
}

/// The refresh rates (mHz) of the displays in a session's recorded plan inputs (`inputs.json`,
/// `wtm_model::RecordedInputs`: `inputs.host.displays`, the main display first). A display whose
/// mode reports no rate (0) is left out, and a text that is not such a record gives none. Read
/// by key, not through the record's type, so a record of another schema still gives its displays.
pub fn display_refresh_milli_hz(inputs_json: &str) -> Vec<u32> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(inputs_json) else {
        return Vec::new();
    };
    v.pointer("/inputs/host/displays")
        .and_then(serde_json::Value::as_array)
        .map(|displays| {
            displays
                .iter()
                .filter_map(|d| d.get("refresh_milli_hz")?.as_u64())
                .filter_map(|hz| u32::try_from(hz).ok())
                .filter(|hz| *hz > 0)
                .collect()
        })
        .unwrap_or_default()
}

/// The refresh rate (Hz, rounded) of the first of `refresh_milli_hz` that `fps_milli` is within
/// [`CAP_WITHIN_PCT`] % of: the figure sits at that display's refresh, where vsync holds it.
/// `None` when it sits at none of them (or no display is known).
pub fn fps_capped_at_hz(fps_milli: u32, refresh_milli_hz: &[u32]) -> Option<u32> {
    let f = u64::from(fps_milli);
    refresh_milli_hz
        .iter()
        .copied()
        .find(|hz| {
            let hz = u64::from(*hz);
            hz > 0 && f.abs_diff(hz) * 100 <= hz * CAP_WITHIN_PCT
        })
        .map(|hz| hz.saturating_add(500) / 1000)
}

/// `119900` → `119.9`: an FPS in thousandths with one decimal (rounded), for notes.
fn fps_text(milli: u32) -> String {
    let tenths = (u64::from(milli) + 50) / 100;
    format!("{}.{}", tenths / 10, tenths % 10)
}

// ---- records --------------------------------------------------------------------------------

/// One measured (or warm-up) run of a case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub session: String,
    /// The session dir (`hud.csv`, `wine.log`).
    pub log_dir: String,
    pub cache: Cache,
    /// Not measured: the warm run before the measured warm runs.
    #[serde(default)]
    pub warm_up: bool,
    pub outcome: String,
    pub focus: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// `None` when the HUD wrote no frame after the warm-in.
    pub stats: Option<RunStats>,
    /// The game's own results, when its reader found any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Timedemo>,
    /// The game's results file (DarkPlaces' `benchmark.log`, Godot's JSON), copied beside the
    /// records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results_file: Option<String>,
    /// Where the measured window started ([`WindowFrom::key`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_from: Option<String>,
    /// The same in HUD time, ms after the first frame ([`WindowStart::from_ms`]); `None` in a
    /// record written before the field (2026-11-16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_from_ms: Option<u64>,
    /// Where it ended: the game's own frame count ([`Window::until_frame`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_until_frame: Option<u64>,
    /// What a cold run emptied first ([`cold_cache_paths`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emptied: Vec<String>,
    /// The refresh rates (mHz) of the displays the run's plan saw, the main one first
    /// ([`display_refresh_milli_hz`]); empty in a record written before the field (2026-11-16)
    /// and for a session that recorded no inputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub display_refresh_milli_hz: Vec<u32>,
    /// Why this run's figures do not count ([`run_problem`]); `None`: they do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<String>,
}

/// `$DATA/diag/bench/<stamp>/<case>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseRecord {
    pub schema: u32,
    pub case: String,
    /// The head of the game's plan before its runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_renderer: Option<String>,
    /// Why the case was not run (its plan would not measure the path the case is about).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub runs: Vec<RunRecord>,
}

/// The outcomes a benchmark run ends with: it exited, or the stop ladder ended it at its
/// timeout (a game that idles after its benchmark). `outcome.json`'s keys.
pub const RUN_ENDS: [&str; 2] = ["clean_exit", "stopped_by_user"];

/// Whether a run's window needs an end from the game's own results, and whether it got one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEnd {
    /// The game ends itself after its benchmark: the log's end is the window's.
    NotNeeded,
    /// The game idles afterwards: its own frame count (`Some`) ends the window.
    Needed(Option<u64>),
}

/// Why a run's figures do not count (module docs), or `None`.
pub fn run_problem(
    outcome: &str,
    stats: Option<&RunStats>,
    min_frames: Option<u32>,
    start: WindowStart,
    end: WindowEnd,
) -> Option<String> {
    if !RUN_ENDS.contains(&outcome) {
        return Some(format!(
            "it ended `{outcome}`, not as a benchmark ends ({})",
            RUN_ENDS.join(" or ")
        ));
    }
    if let Some(late) = start.late_game_mode_ms {
        return Some(format!(
            "Game Mode came on {late} ms into the run (more than {GAME_MODE_EDGE_MS} ms after \
             the first window): its figures mix two states"
        ));
    }
    if end == WindowEnd::Needed(None) {
        return Some(
            "the game printed no result, so the measured window has no end (it idles after \
             its benchmark)"
                .into(),
        );
    }
    // A window that Game Mode started can start anywhere in the first `GAME_MODE_EDGE_MS`: a
    // run short of frames says where, since the missing ones may be before it.
    let window = match start.from {
        WindowFrom::GameMode => format!(
            " (measured from Game Mode on + 1 s, {} ms after the first frame)",
            start.from_ms
        ),
        WindowFrom::FirstFrame => String::new(),
    };
    let Some(s) = stats else {
        return Some(format!(
            "the HUD log has no frame inside the measured window{window}"
        ));
    };
    match min_frames {
        Some(m) if s.frames < m => Some(format!(
            "{} frames measured, under the case's min_frames {m}{window}",
            s.frames
        )),
        _ => None,
    }
}

/// The case's two rows (cold, then warm) from its record (module docs).
pub fn summarize(rec: &CaseRecord) -> Vec<SummaryRow> {
    [Cache::Cold, Cache::Warm]
        .into_iter()
        .map(|cache| {
            let measured: Vec<&RunRecord> = rec
                .runs
                .iter()
                .filter(|r| r.cache == cache && !r.warm_up)
                .collect();
            let valid: Vec<&RunRecord> = measured
                .iter()
                .copied()
                .filter(|r| r.invalid.is_none())
                .collect();
            let stats: Vec<RunStats> = valid.iter().filter_map(|r| r.stats).collect();
            let agg = aggregate(&stats);
            let first_problem = measured.iter().find_map(|r| r.invalid.clone());
            let invalid = match (&rec.skipped, valid.is_empty()) {
                (Some(s), _) => Some(s.clone()),
                (None, true) => Some(
                    first_problem
                        .clone()
                        .unwrap_or_else(|| "no measured run".into()),
                ),
                (None, false) => None,
            };
            let mut notes = Vec::new();
            let left = measured.len() - valid.len();
            if invalid.is_none() && left > 0 {
                notes.push(format!(
                    "{left} of {} runs left out: {}",
                    measured.len(),
                    first_problem.unwrap_or_default()
                ));
            }
            let mut starts: std::collections::BTreeMap<&str, usize> = Default::default();
            for from in valid.iter().filter_map(|r| r.window_from.as_deref()) {
                *starts.entry(from).or_default() += 1;
            }
            if starts.len() > 1 {
                let each: Vec<String> = starts.iter().map(|(k, n)| format!("{n} {k}")).collect();
                notes.push(format!(
                    "the valid runs do not share one window start: {}",
                    each.join(", ")
                ));
            }
            let from_ms = || valid.iter().filter_map(|r| r.window_from_ms);
            if let (Some(first), Some(last)) = (from_ms().min(), from_ms().max())
                && last - first > WINDOW_SPREAD_MS
            {
                notes.push(format!(
                    "the valid runs' windows start up to {} ms apart ({first} to {last} ms after \
                     the first frame): they do not cover the same part of the run",
                    last - first
                ));
            }
            if cache == Cache::Cold
                && rec.skipped.is_none()
                && !measured.is_empty()
                && measured.iter().all(|r| r.emptied.is_empty())
            {
                notes.push(
                    "nothing was emptied before the cold runs: no known cache of this game \
                     (the Metal shader cache waits on WP-4.2, contract-changes \"M4: WP-4.4\" R6)"
                        .into(),
                );
            }
            let sight = fps_sight(&valid, agg.map(|a| a.fps_median));
            notes.extend(sight.notes);
            SummaryRow {
                id: rec.case.clone(),
                cache,
                renderer: measured
                    .iter()
                    .find_map(|r| r.renderer.clone())
                    .or_else(|| rec.planned_renderer.clone()),
                fps_median: agg.map_or(0, |a| a.fps_median),
                fps_p1_low: agg.map_or(0, |a| a.fps_p1_low),
                own_fps_milli: sight.own_fps_milli,
                fps_capped_at_hz: sight.capped_at_hz,
                stutter_per_min_milli: agg.map(|a| a.stutter_per_min_milli),
                frames: Some(agg.map_or(0, |a| a.frames)),
                runs: u32::try_from(valid.len()).unwrap_or(u32::MAX),
                invalid,
                note: (!notes.is_empty()).then(|| notes.join("; ")),
            }
        })
        .collect()
}

/// The note of a row whose valid runs recorded no display: its figure may sit at a refresh, and
/// nothing in the record can tell ([`fps_sight`]).
pub const CAP_UNKNOWN_NOTE: &str = "no display recorded: whether the FPS figure is capped at a \
                                    display's refresh is not known";

/// What a row's FPS figures can show ([`fps_sight`]).
struct FpsSight {
    own_fps_milli: Option<u32>,
    capped_at_hz: Option<u32>,
    notes: Vec<String>,
}

/// A row's own FPS and its cap from its valid runs (module docs): the median own FPS of the
/// runs that have results, and the display refresh its best figure (that one, else the HUD's
/// median `hud_fps_median`) sits at, with what a reader should know about either.
fn fps_sight(valid: &[&RunRecord], hud_fps_median: Option<u32>) -> FpsSight {
    let own: Vec<u32> = valid
        .iter()
        .filter_map(|r| own_fps_milli(&r.results))
        .collect();
    let mut notes = Vec::new();
    if !own.is_empty() && own.len() < valid.len() {
        notes.push(format!(
            "the game's own FPS is from {} of {} valid runs (the others gave no result)",
            own.len(),
            valid.len()
        ));
    }
    let own_fps_milli = (!own.is_empty()).then(|| median(own));
    let mut refresh: Vec<u32> = Vec::new();
    for hz in valid.iter().flat_map(|r| &r.display_refresh_milli_hz) {
        if !refresh.contains(hz) {
            refresh.push(*hz);
        }
    }
    let best = own_fps_milli.or_else(|| hud_fps_median.map(|f| f.saturating_mul(1000)));
    let capped_at_hz = best.and_then(|f| fps_capped_at_hz(f, &refresh));
    if best.is_some() && refresh.is_empty() {
        // No valid run named a display (a record written before the field, or a session whose
        // inputs.json was not written): the figure may sit at a refresh, and the row must not
        // read as if it had been checked.
        notes.push(CAP_UNKNOWN_NOTE.to_owned());
    }
    if let Some(hz) = capped_at_hz {
        notes.push(match (own_fps_milli, hud_fps_median) {
            (Some(own), _) => format!(
                "FPS capped: the game's own FPS ({}) is at the display's refresh ({hz} Hz); a \
                 change above the refresh does not show",
                fps_text(own)
            ),
            (None, hud) => format!(
                "FPS capped: the HUD's median ({}) is the display's refresh ({hz} Hz) and the \
                 game gives no FPS of its own; a change above the refresh does not show",
                hud.unwrap_or(0)
            ),
        });
    }
    FpsSight {
        own_fps_milli,
        capped_at_hz,
        notes,
    }
}

/// One row of a summary or a baseline: a case at one cache state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryRow {
    pub id: String,
    pub cache: Cache,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    pub fps_median: u32,
    pub fps_p1_low: u32,
    /// The game's own FPS in thousandths ([`own_fps_milli`]), the median over the valid runs
    /// that have results. `None` when no valid run has one, and in a summary or baseline
    /// written before the field (2026-11-16). T6 compares it too when the baseline has it
    /// ([`compare`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_fps_milli: Option<u32>,
    /// The display refresh (Hz) the row's best FPS figure sits at ([`fps_capped_at_hz`] of its
    /// own FPS, else of `fps_median`): vsync holds the figure there, so a change above the
    /// refresh does not show in it. `None`: not at a refresh, or the runs recorded no display
    /// (`note` then ends with [`CAP_UNKNOWN_NOTE`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_capped_at_hz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stutter_per_min_milli: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<u32>,
    /// The measured runs that count (valid ones).
    pub runs: u32,
    /// Why the row has no valid run (or why its case was not run); such a row fails T6 in the
    /// results and never gates in a baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<String>,
    /// What else a reader should know (runs left out, valid runs that do not share one window
    /// start or whose windows start far apart, nothing emptied before the cold runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `$DATA/diag/bench/<stamp>/summary.json`, and a baseline (`bench/baselines/m4.json` is a
/// summary the user chose to keep).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub schema: u32,
    /// `suite:no-account` or a game id.
    pub target: String,
    /// UTC RFC 3339.
    pub at: String,
    pub macos_build: String,
    /// `frontmost` when every measured run was frontmost, else the first other state.
    pub focus: String,
    pub cases: Vec<SummaryRow>,
}

impl Summary {
    /// Parses a summary or baseline, refusing a newer schema.
    pub fn parse(text: &str) -> Result<Summary, String> {
        let s: Summary = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if s.schema > SCHEMA {
            return Err(format!(
                "schema {} is newer than this build reads ({SCHEMA})",
                s.schema
            ));
        }
        Ok(s)
    }
}

/// The newest `summary.json` under `bench_dir` (`$DATA/diag/bench`), by its directory's stamp.
pub fn latest_summary(bench_dir: &Path) -> Option<PathBuf> {
    summaries_newest_first(bench_dir).into_iter().next()
}

/// The newest `summary.json` under `bench_dir` whose `target` is `target` (a suite's baseline
/// is compared with the suite's newest run, not with a later one-game run); unreadable
/// summaries are skipped.
pub fn latest_summary_for(bench_dir: &Path, target: &str) -> Option<PathBuf> {
    summaries_newest_first(bench_dir).into_iter().find(|p| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| Summary::parse(&t).ok())
            .is_some_and(|s| s.target == target)
    })
}

fn summaries_newest_first(bench_dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(bench_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join(SUMMARY).is_file())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs.into_iter().rev().map(|d| d.join(SUMMARY)).collect()
}

/// A benchmark `setup` entry (A13: an argv, run in the game's prefix) as the arguments of a run
/// of the game's own exe, the one program a setup step can run so far: `argv[0]` must name the
/// game's exe (`entry`, or its file name; any case, either slash). Any other program is refused:
/// running it in the prefix needs a tool-run seam (contract-changes "M4: WP-4.4" R17).
pub fn setup_args(argv: &[String], entry: &str) -> Result<Vec<String>, String> {
    let norm = |s: &str| s.replace('\\', "/").to_ascii_lowercase();
    let file = |s: &str| norm(s).rsplit('/').next().unwrap_or_default().to_owned();
    let Some(program) = argv.first() else {
        return Err("an empty setup command".into());
    };
    if norm(program) == norm(entry) || file(program) == file(entry) {
        Ok(argv[1..].to_vec())
    } else {
        Err(format!(
            "setup program `{program}`: only the game's own exe (`{entry}`) can run as a setup \
             step so far"
        ))
    }
}

// ---- T6 ---------------------------------------------------------------------------------------

/// One row against its baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub id: String,
    pub cache: Cache,
    pub renderer: Option<String>,
    /// 0 when the results lack the case.
    pub fps_median: u32,
    /// 0 when the baseline lacks the case.
    pub baseline_fps_median: u32,
    pub stutter_per_min_milli: Option<u32>,
    pub baseline_stutter_per_min_milli: Option<u32>,
    /// The game's own FPS in thousandths ([`SummaryRow::own_fps_milli`]), here and in the
    /// baseline.
    pub own_fps_milli: Option<u32>,
    pub baseline_own_fps_milli: Option<u32>,
    /// The display refresh (Hz) the row's best FPS figure sits at
    /// ([`SummaryRow::fps_capped_at_hz`]), here and in the baseline: a row that passed with
    /// either set shows only that its FPS did not drop below that refresh. `None` where the
    /// side's row does not say so (not at a refresh, no display recorded, written before the
    /// field) or the side lacks the row.
    pub fps_capped_at_hz: Option<u32>,
    pub baseline_fps_capped_at_hz: Option<u32>,
    pub regressed: bool,
    /// Why it regressed (or why it is only listed, or what its pass does not show), for stderr.
    pub note: Option<String>,
}

/// T6's FPS rule: `f` is [`FPS_DROP_PCT`] % or more below a baseline `b` above zero (any unit).
fn fps_dropped(f: u64, b: u64) -> bool {
    b > 0 && f * 100 <= b * (100 - FPS_DROP_PCT)
}

/// Whether `cur` is a T6 regression against `base` (warm rows).
fn regression(cur: &SummaryRow, base: &SummaryRow) -> Option<String> {
    let (f, b) = (u64::from(cur.fps_median), u64::from(base.fps_median));
    if fps_dropped(f, b) {
        return Some(format!(
            "median FPS {f} is {FPS_DROP_PCT} % or more below the baseline's {b}"
        ));
    }
    // The game's own FPS, where the baseline has it: the HUD's median is a present rate, which
    // vsync holds at the display's refresh whatever the game renders above it.
    match (cur.own_fps_milli, base.own_fps_milli) {
        (Some(f), Some(b)) if fps_dropped(f.into(), b.into()) => {
            return Some(format!(
                "the game's own FPS {} is {FPS_DROP_PCT} % or more below the baseline's {}",
                fps_text(f),
                fps_text(b)
            ));
        }
        (None, Some(b)) => {
            return Some(format!(
                "the baseline has the game's own FPS ({}) and the results have none (the \
                 game's results were not read, or the summary was written before the field): \
                 there is nothing to compare it with",
                fps_text(b)
            ));
        }
        _ => {}
    }
    match (cur.stutter_per_min_milli, base.stutter_per_min_milli) {
        (Some(s), Some(0)) if s > STUTTER_FLOOR_MILLI => Some(format!(
            "{s} stutters per 1000 minutes against none in the baseline"
        )),
        (Some(s), Some(bs))
            if bs > 0 && u64::from(s) * 100 >= u64::from(bs) * (100 + STUTTER_RISE_PCT) =>
        {
            Some(format!(
                "stutter {s}/1000 min is {STUTTER_RISE_PCT} % or more above the baseline's {bs}"
            ))
        }
        _ => None,
    }
}

/// What a warm row's pass against `base` does not show, from what either row says of itself:
///
/// - `base` has no own FPS of the game and `cur` has one: that figure was not compared, so the
///   pass rests on the HUD's median alone (a baseline written before the field);
/// - a row's best FPS figure is capped at a display's refresh
///   ([`SummaryRow::fps_capped_at_hz`]), so only a drop below it would have failed: `base`'s
///   marker, else `cur`'s (a baseline row written before the field, or whose runs recorded no
///   display, carries none; a capped results row must not pass against it in silence).
fn unseen(cur: &SummaryRow, base: &SummaryRow) -> Option<String> {
    let figure = |r: &SummaryRow| match r.own_fps_milli {
        Some(_) => "the game's own FPS",
        None => "the HUD's median FPS",
    };
    let mut parts = Vec::new();
    if let (Some(own), None) = (cur.own_fps_milli, base.own_fps_milli) {
        parts.push(format!(
            "the baseline row has no own FPS of the game, so the results' ({}) was not \
             compared: T6 saw the HUD's median alone",
            fps_text(own)
        ));
    }
    match (base.fps_capped_at_hz, cur.fps_capped_at_hz) {
        (Some(hz), _) => parts.push(format!(
            "{} is capped at the display's refresh ({hz} Hz) in the baseline: T6 sees only a \
             drop below it",
            figure(base)
        )),
        (None, Some(hz)) => parts.push(format!(
            "{} is capped at the display's refresh ({hz} Hz) in the results (the baseline row \
             does not say whether its figure is): T6 sees only a drop below it",
            figure(cur)
        )),
        (None, None) => {}
    }
    (!parts.is_empty()).then(|| format!("ok, but {}", parts.join("; ")))
}

/// T6: every baseline row against the results, then the results' new rows (module docs).
pub fn compare(results: &Summary, baseline: &Summary) -> Vec<Delta> {
    let key = |r: &SummaryRow| (r.id.clone(), r.cache);
    let mut out = Vec::new();
    for b in &baseline.cases {
        let cur = results.cases.iter().find(|r| key(r) == key(b));
        let (regressed, note) = match (cur, b.cache) {
            _ if b.invalid.is_some() => (
                false,
                Some(format!(
                    "the baseline row has no valid run ({}); it does not gate",
                    b.invalid.as_deref().unwrap_or_default()
                )),
            ),
            (Some(c), cache) if c.invalid.is_some() => {
                let why = format!("no valid run: {}", c.invalid.as_deref().unwrap_or_default());
                match cache {
                    Cache::Warm => (true, Some(why)),
                    Cache::Cold => (false, Some(format!("{why} (cold rows do not gate)"))),
                }
            }
            (None, Cache::Warm) => (true, Some("missing from the results".to_owned())),
            (None, Cache::Cold) => (
                false,
                Some("missing from the results (cold rows do not gate)".to_owned()),
            ),
            (Some(c), Cache::Warm) => match regression(c, b) {
                Some(n) => (true, Some(n)),
                None => (false, unseen(c, b)),
            },
            (Some(c), Cache::Cold) => (
                false,
                regression(c, b).map(|n| format!("{n} (cold rows do not gate)")),
            ),
        };
        out.push(Delta {
            id: b.id.clone(),
            cache: b.cache,
            renderer: cur
                .and_then(|c| c.renderer.clone())
                .or_else(|| b.renderer.clone()),
            fps_median: cur.map_or(0, |c| c.fps_median),
            baseline_fps_median: b.fps_median,
            stutter_per_min_milli: cur.and_then(|c| c.stutter_per_min_milli),
            baseline_stutter_per_min_milli: b.stutter_per_min_milli,
            own_fps_milli: cur.and_then(|c| c.own_fps_milli),
            baseline_own_fps_milli: b.own_fps_milli,
            fps_capped_at_hz: cur.and_then(|c| c.fps_capped_at_hz),
            baseline_fps_capped_at_hz: b.fps_capped_at_hz,
            regressed,
            note,
        });
    }
    for c in &results.cases {
        if baseline.cases.iter().any(|b| key(b) == key(c)) {
            continue;
        }
        out.push(Delta {
            id: c.id.clone(),
            cache: c.cache,
            renderer: c.renderer.clone(),
            fps_median: c.fps_median,
            baseline_fps_median: 0,
            stutter_per_min_milli: c.stutter_per_min_milli,
            baseline_stutter_per_min_milli: None,
            own_fps_milli: c.own_fps_milli,
            baseline_own_fps_milli: None,
            fps_capped_at_hz: c.fps_capped_at_hz,
            baseline_fps_capped_at_hz: None,
            regressed: false,
            note: Some("not in the baseline".to_owned()),
        });
    }
    out
}

/// The files and directories a cold run empties: DXVK's state caches beside the game's exe,
/// and, in the game's prefix, Godot's shader and pipeline caches under each Wine user's
/// `AppData/Roaming/Godot/app_userdata/*/` (`shader_cache`, `vulkan`). The Metal shader cache
/// of the shim's bundle id is not among them yet: where it lives and whether it persists is WP-4.2's
/// shader-cache experiment (contract-changes "M4: WP-4.4" request R6).
pub fn cold_cache_paths(game_dir: Option<&Path>, pfx: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut walk: Vec<(PathBuf, u8)> = game_dir
        .map(|d| (d.to_path_buf(), 0u8))
        .into_iter()
        .collect();
    while let Some((d, depth)) = walk.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && depth < 3 {
                walk.push((p, depth + 1));
            } else if ft.is_file() && p.extension().is_some_and(|x| x == "dxvk-cache") {
                out.push(p);
            }
        }
    }
    if let Some(pfx) = pfx
        && let Ok(users) = std::fs::read_dir(pfx.join("drive_c/users"))
    {
        for u in users.flatten() {
            let apps = u.path().join("AppData/Roaming/Godot/app_userdata");
            for a in std::fs::read_dir(&apps).into_iter().flatten().flatten() {
                for c in ["shader_cache", "vulkan"] {
                    let p = a.path().join(c);
                    if p.is_dir() {
                        out.push(p);
                    }
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csv(intervals_ms: &[&str]) -> String {
        let mut s = String::from("frame,interval_ms,gpu_ms,gfx_mem_mb,proc_mem_mb\n");
        for (i, ms) in intervals_ms.iter().enumerate() {
            s.push_str(&format!("{i},{ms},1.00,100.00,500.00\n"));
        }
        s
    }

    #[test]
    fn bench_run_stats_from_a_hud_csv_fixture() {
        // 1 s of warm-in (two 500 ms frames: loading), then 120 frames at 16.67 ms with three
        // 50 ms stutters, and one 100 ms hitch.
        let mut v = vec!["500.00", "500.00"];
        v.extend(std::iter::repeat_n("16.67", 116));
        v.extend(["50.00", "50.00", "50.00", "100.00"]);
        let i = hud_intervals_us(&csv(&v));
        assert_eq!(i.len(), 122);
        let s = run_stats(&i).unwrap();
        assert_eq!(s.frames, 120, "the warm-in frames are not measured");
        assert_eq!(s.fps_median, 60);
        // p99 of 120 sorted intervals is rank round(119 * 0.99) = 118: a 50 ms frame.
        assert_eq!(s.fps_p1_low, 20);
        // 4 stutters in 116 * 16.67 + 250 = 2183.72 ms → 4 / 0.0363953 min = 109.90 per minute.
        assert_eq!(s.measured_ms, 2183);
        assert_eq!(s.stutter_per_min_milli, 109_904);
        // Nothing after the warm-in, or nothing at all.
        assert_eq!(run_stats(&hud_intervals_us(&csv(&["1000.00"]))), None);
        assert_eq!(run_stats(&[]), None);
        // A malformed line is skipped, as the header is.
        assert_eq!(
            hud_intervals_us("frame,interval_ms\n1,x\n2,8.33\n3\n"),
            vec![8330]
        );
    }

    #[test]
    fn bench_aggregate_takes_the_median_run() {
        let r = |fps: u32, low: u32, st: u32| RunStats {
            frames: 600,
            fps_median: fps,
            fps_p1_low: low,
            stutter_per_min_milli: st,
            measured_ms: 10_000,
        };
        let a = aggregate(&[r(118, 80, 2000), r(120, 70, 0), r(121, 90, 500)]).unwrap();
        assert_eq!(
            (
                a.runs,
                a.frames,
                a.fps_median,
                a.fps_p1_low,
                a.stutter_per_min_milli
            ),
            (3, 1800, 120, 80, 500)
        );
        assert_eq!(aggregate(&[]), None);
        // An even count takes the lower median.
        assert_eq!(
            aggregate(&[r(100, 1, 1), r(200, 2, 2)]).unwrap().fps_median,
            100
        );
    }

    #[test]
    fn bench_readers_parse_the_games_results() {
        // vkQuake's console (Quake's `CL_FinishTimeDemo`).
        let q = timedemo_console("wine: something\n1100 frames 6.3 seconds 174.6 fps\nexit\n");
        assert_eq!(
            q,
            vec![Timedemo {
                frames: 1100,
                seconds_milli: 6300,
                fps_milli: 174_600,
                one_second_min_avg_max: None,
                run: None,
            }]
        );
        // UZDoom (ZDoom's `G_CheckDemoStatus`): tics are 1/35 s.
        let z = timedemo_console("2134 gametics in 1820 realtics (41.0 fps)\n");
        assert_eq!(z[0].frames, 2134);
        assert_eq!(z[0].seconds_milli, 52_000);
        assert_eq!(z[0].fps_milli, 41_000);
        // DarkPlaces' benchmark.log (Xonotic -benchmark … -benchmarkruns 4).
        let log = include_str!("../tests/fixtures/bench/darkplaces-benchmark.log");
        let d = darkplaces_log(log);
        assert_eq!(d.len(), 4);
        assert_eq!(d[0].run, Some(1));
        assert_eq!(d[3].frames, 4627);
        assert_eq!(d[3].fps_milli, 226_839);
        assert_eq!(d[3].one_second_min_avg_max, Some((51, 238, 419)));
        // Lines without a result are skipped.
        assert!(timedemo_console("frames fps seconds\n12 frames\n").is_empty());
    }

    fn row(id: &str, cache: Cache, fps: u32, st: Option<u32>) -> SummaryRow {
        SummaryRow {
            id: id.into(),
            cache,
            renderer: Some("winevulkan".into()),
            fps_median: fps,
            fps_p1_low: fps / 2,
            own_fps_milli: None,
            fps_capped_at_hz: None,
            stutter_per_min_milli: st,
            frames: Some(1800),
            runs: 3,
            invalid: None,
            note: None,
        }
    }

    fn summary(cases: Vec<SummaryRow>) -> Summary {
        Summary {
            schema: SCHEMA,
            target: "suite:no-account".into(),
            at: "2026-11-09T21:00:00.000Z".into(),
            macos_build: "25G83".into(),
            focus: "frontmost".into(),
            cases,
        }
    }

    #[test]
    fn bench_t6_gate_edges() {
        let base = summary(vec![
            row("a", Cache::Warm, 100, Some(4000)),
            row("b", Cache::Warm, 100, Some(4000)),
            row("c", Cache::Warm, 100, Some(0)),
            row("d", Cache::Warm, 100, Some(4000)),
            row("e", Cache::Cold, 100, None),
            row("gone", Cache::Warm, 100, None),
        ]);
        let res = summary(vec![
            // Exactly −7 %: fails.
            row("a", Cache::Warm, 93, Some(4000)),
            // −6 %: passes; stutter exactly +25 %: fails.
            row("b", Cache::Warm, 94, Some(5000)),
            // Zero-stutter baseline: one per minute passes, more fails.
            row("c", Cache::Warm, 100, Some(1000)),
            // +24 % stutter passes.
            row("d", Cache::Warm, 100, Some(4960)),
            // A cold row never gates, even at −50 %.
            row("e", Cache::Cold, 50, None),
            row("new", Cache::Warm, 10, None),
        ]);
        let d = compare(&res, &base);
        let by = |id: &str| d.iter().find(|x| x.id == id).unwrap();
        assert!(by("a").regressed, "{:?}", by("a"));
        assert!(by("b").regressed, "{:?}", by("b"));
        assert!(by("b").note.as_deref().unwrap().contains("stutter"));
        assert!(!by("c").regressed);
        assert!(!by("d").regressed);
        assert!(!by("e").regressed);
        assert!(by("e").note.as_deref().unwrap().contains("do not gate"));
        assert!(
            by("gone").regressed,
            "a baseline case the results lack fails"
        );
        assert_eq!(by("gone").fps_median, 0);
        assert!(!by("new").regressed, "a new case is listed and passes");
        assert_eq!(by("new").baseline_fps_median, 0);
        assert_eq!(d.len(), 7);
        assert_eq!(d.last().unwrap().id, "new", "new cases come last");
        let c2 = summary(vec![row("c", Cache::Warm, 100, Some(1001))]);
        assert!(compare(&c2, &summary(vec![row("c", Cache::Warm, 100, Some(0))]))[0].regressed);
        // Both HUD medians at the panel's refresh, the game's own FPS 300 → 270: fails (xtask's
        // mirror has the same case).
        let mut c3 = row("x", Cache::Warm, 120, Some(0));
        let mut b3 = c3.clone();
        c3.own_fps_milli = Some(270_000);
        b3.own_fps_milli = Some(300_000);
        assert!(compare(&summary(vec![c3]), &summary(vec![b3]))[0].regressed);
    }

    /// `r` with the game's own FPS.
    fn own(mut r: SummaryRow, milli: u32) -> SummaryRow {
        r.own_fps_milli = Some(milli);
        r
    }

    /// The one delta of `cur` against `base`.
    fn delta(cur: SummaryRow, base: SummaryRow) -> Delta {
        let d = compare(&summary(vec![cur]), &summary(vec![base]));
        assert_eq!(d.len(), 1, "{d:?}");
        d[0].clone()
    }

    #[test]
    fn bench_t6_gates_on_the_games_own_fps_where_the_hud_is_capped() {
        let warm = |fps: u32| row("x", Cache::Warm, fps, Some(0));
        // The HUD's median is the panel's refresh on both sides, and the game rendered 10 %
        // slower by its own count: a regression the present rate cannot show.
        let d = delta(own(warm(120), 270_000), own(warm(120), 300_000));
        assert!(d.regressed, "{d:?}");
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains("the game's own FPS 270.0") && note.contains("300.0"),
            "{note}"
        );
        assert_eq!(
            (d.own_fps_milli, d.baseline_own_fps_milli),
            (Some(270_000), Some(300_000))
        );
        assert_eq!((d.fps_median, d.baseline_fps_median), (120, 120));
        // The same edge as the HUD's: exactly −7 % fails, a thousandth above it passes.
        assert!(delta(own(warm(120), 279_000), own(warm(120), 300_000)).regressed);
        let d = delta(own(warm(120), 279_001), own(warm(120), 300_000));
        assert!(!d.regressed, "{d:?}");
        assert_eq!(d.note, None);
        // The HUD's median still gates beside it: the game counts what it did, and the
        // presents halved.
        let d = delta(own(warm(60), 300_000), own(warm(120), 300_000));
        assert!(d.regressed, "{d:?}");
        assert!(d.note.as_deref().unwrap().contains("median FPS 60"));
        // And the stutter rule is as before.
        let mut cur = own(warm(120), 300_000);
        cur.stutter_per_min_milli = Some(1001);
        assert!(delta(cur, own(warm(120), 300_000)).regressed);
        // A baseline with the game's own FPS and results without it: the figure the baseline
        // gates on is missing, so the row fails rather than pass on the capped one.
        let d = delta(warm(120), own(warm(120), 300_000));
        assert!(d.regressed, "{d:?}");
        let note = d.note.as_deref().unwrap();
        assert!(note.contains("the results have none"), "{note}");
        assert_eq!(d.own_fps_milli, None);
        // An older baseline (no own FPS): the HUD's median alone, as before the field.
        let d = delta(own(warm(120), 100_000), warm(120));
        assert!(!d.regressed, "{d:?}");
        assert_eq!(
            (d.own_fps_milli, d.baseline_own_fps_milli),
            (Some(100_000), None)
        );
        assert!(delta(own(warm(111), 300_000), warm(120)).regressed);
        // Cold rows never gate on it either, and say what they saw.
        let cold = |fps: u32| row("x", Cache::Cold, fps, Some(0));
        let d = delta(own(cold(120), 150_000), own(cold(120), 300_000));
        assert!(!d.regressed);
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains("own FPS 150.0") && note.contains("cold rows do not gate"),
            "{note}"
        );
        let d = delta(cold(120), own(cold(120), 300_000));
        assert!(!d.regressed);
        assert!(d.note.as_deref().unwrap().contains("do not gate"));
        // A new row carries its own FPS and no baseline's.
        let d = compare(
            &summary(vec![own(warm(120), 300_000)]),
            &summary(Vec::new()),
        );
        assert_eq!(
            (d[0].own_fps_milli, d[0].baseline_own_fps_milli),
            (Some(300_000), None)
        );
    }

    #[test]
    fn bench_t6_says_when_a_row_passed_on_a_capped_figure() {
        let warm = |fps: u32| row("x", Cache::Warm, fps, Some(0));
        let capped = |mut r: SummaryRow, hz: u32| {
            r.fps_capped_at_hz = Some(hz);
            r
        };
        let caps = |d: &Delta| (d.fps_capped_at_hz, d.baseline_fps_capped_at_hz);
        // HUD only, at the refresh in the baseline: the pass says what it does not show. Each
        // side's cap is its own field, the results row's and the baseline row's.
        let d = delta(warm(120), capped(warm(120), 120));
        assert!(!d.regressed);
        assert_eq!(caps(&d), (None, Some(120)));
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains(
                "ok, but the HUD's median FPS is capped at the display's refresh (120 Hz) in \
                 the baseline: T6 sees only a drop below it"
            ),
            "{note}"
        );
        // The game's own FPS at the refresh (a vsynced timedemo): the same, of that figure.
        let vsynced = || capped(own(warm(120), 119_900), 120);
        let d = delta(vsynced(), vsynced());
        assert!(!d.regressed);
        assert_eq!(caps(&d), (Some(120), Some(120)));
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains("the game's own FPS is capped") && note.contains("in the baseline"),
            "{note}"
        );
        // A drop below the refresh is seen (the results on a 60 Hz display), and its note is
        // the regression's.
        let d = delta(capped(warm(60), 60), capped(warm(120), 120));
        assert!(d.regressed);
        assert!(d.note.as_deref().unwrap().contains("median FPS 60"));
        assert_eq!(caps(&d), (Some(60), Some(120)));
        // A baseline row that does not say (written before the field, or its runs recorded
        // no display) and a results row that is capped: the pass says so from the results
        // row's marker, of the figure that marker is about.
        let d = delta(capped(warm(120), 120), warm(120));
        assert!(!d.regressed);
        assert_eq!(caps(&d), (Some(120), None));
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains(
                "ok, but the HUD's median FPS is capped at the display's refresh (120 Hz) in \
                 the results"
            ) && note.contains("T6 sees only a drop below it"),
            "{note}"
        );
        assert!(!note.contains("in the baseline"), "{note}");
        let d = delta(vsynced(), own(warm(120), 119_900));
        assert!(!d.regressed);
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains(
                "ok, but the game's own FPS is capped at the display's refresh (120 Hz) in \
                 the results"
            ),
            "{note}"
        );
        // A baseline row without the game's own FPS and a results row with it: the figure was
        // not compared, so the pass rests on the HUD's median alone and says so, capped or not.
        let d = delta(own(warm(120), 298_861), warm(120));
        assert!(!d.regressed);
        assert_eq!(caps(&d), (None, None));
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains(
                "ok, but the baseline row has no own FPS of the game, so the results' (298.9) \
                 was not compared: T6 saw the HUD's median alone"
            ),
            "{note}"
        );
        assert!(!note.contains("capped"), "{note}");
        let d = delta(vsynced(), warm(120));
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains("so the results' (119.9) was not compared")
                && note.contains("; the game's own FPS is capped")
                && note.contains("in the results"),
            "{note}"
        );
        // Neither row says anything, or both have an own FPS above the refresh: a pass
        // without a note.
        let d = delta(warm(120), warm(120));
        assert_eq!(
            (d.regressed, d.note.clone(), caps(&d)),
            (false, None, (None, None))
        );
        let d = delta(own(warm(120), 298_861), own(warm(120), 298_861));
        assert_eq!((d.regressed, d.note), (false, None));
        // A cold row is only listed when it would have failed.
        let cold = |fps: u32| row("x", Cache::Cold, fps, Some(0));
        let d = delta(capped(cold(120), 120), capped(cold(120), 120));
        assert_eq!((d.regressed, d.note.clone()), (false, None));
        assert_eq!(caps(&d), (Some(120), Some(120)));
        let d = delta(capped(own(cold(120), 119_900), 120), cold(120));
        assert_eq!((d.regressed, d.note), (false, None));
        // A new row carries its own cap, a row the results lack the baseline's.
        let d = compare(&summary(vec![capped(warm(120), 120)]), &summary(Vec::new()));
        assert_eq!(caps(&d[0]), (Some(120), None));
        let d = compare(&summary(Vec::new()), &summary(vec![capped(warm(120), 120)]));
        assert_eq!(caps(&d[0]), (None, Some(120)));
    }

    #[test]
    fn bench_own_fps_is_the_median_of_a_runs_results_and_of_the_valid_runs() {
        assert_eq!(own_fps_milli(&[]), None);
        // DarkPlaces' four passes: the lower median leaves a pass that stands apart (the
        // first) out.
        let log = include_str!("../tests/fixtures/bench/darkplaces-benchmark.log");
        let d = darkplaces_log(log);
        let mut sorted: Vec<u64> = d.iter().map(|t| t.fps_milli).collect();
        sorted.sort_unstable();
        assert_eq!(own_fps_milli(&d), Some(u32::try_from(sorted[1]).unwrap()));
        let td = |fps_milli: u64| Timedemo {
            frames: 4527,
            seconds_milli: 37_700,
            fps_milli,
            one_second_min_avg_max: None,
            run: None,
        };
        assert_eq!(own_fps_milli(&[td(119_900)]), Some(119_900));
        assert_eq!(
            own_fps_milli(&[td(307_066), td(300_983), td(300_743), td(300_207)]),
            Some(300_743)
        );
        // A row: the median over the valid runs' own figures; an invalid run and the warm-up
        // are left out, as for the HUD's figures.
        let with = |mut r: RunRecord, fps: &[u64]| {
            r.results = fps.iter().map(|f| td(*f)).collect();
            r
        };
        let mut rec = CaseRecord {
            schema: SCHEMA,
            case: "g".into(),
            planned_renderer: None,
            skipped: None,
            runs: vec![
                with(run_rec(Cache::Cold, false, 120, None, &["c"]), &[250_000]),
                with(run_rec(Cache::Warm, true, 120, None, &[]), &[999_000]),
                with(run_rec(Cache::Warm, false, 120, None, &[]), &[300_743]),
                with(run_rec(Cache::Warm, false, 120, None, &[]), &[298_129]),
                with(run_rec(Cache::Warm, false, 120, None, &[]), &[298_861]),
                with(
                    run_rec(Cache::Warm, false, 120, Some("it ended `crash`"), &[]),
                    &[1_000],
                ),
            ],
        };
        let rows = summarize(&rec);
        assert_eq!(rows[0].own_fps_milli, Some(250_000));
        assert_eq!(rows[1].own_fps_milli, Some(298_861));
        assert_eq!(rows[1].fps_median, 120, "the HUD's figure is as before");
        assert_eq!(rows[1].fps_capped_at_hz, None, "no display recorded");
        // A valid run without a result does not count for it, and the row says so.
        rec.runs[3].results.clear();
        let rows = summarize(&rec);
        assert_eq!(rows[1].own_fps_milli, Some(298_861), "the lower of two");
        let note = rows[1].note.as_deref().unwrap();
        assert!(note.contains("own FPS is from 2 of 3 valid runs"), "{note}");
        // No result in any valid run (a HUD-only game), or no valid run: none.
        for r in &mut rec.runs {
            r.results.clear();
        }
        assert!(summarize(&rec).iter().all(|r| r.own_fps_milli.is_none()));
        // A summary written before the field reads as none, and none is not written.
        let old = r#"{"id":"g","cache":"warm","fps_median":120,"fps_p1_low":120,"runs":3}"#;
        let r: SummaryRow = serde_json::from_str(old).unwrap();
        assert_eq!((r.own_fps_milli, r.fps_capped_at_hz), (None, None));
        let back = serde_json::to_string(&r).unwrap();
        assert!(
            !back.contains("own_fps") && !back.contains("capped"),
            "{back}"
        );
        let new = serde_json::to_string(&own(r, 298_861)).unwrap();
        assert!(new.contains("\"own_fps_milli\":298861"), "{new}");
    }

    #[test]
    fn bench_marks_a_row_whose_fps_sits_at_the_display_refresh() {
        // Within 1 % of a known display's rate, the main one first.
        assert_eq!(fps_capped_at_hz(120_000, &[120_000]), Some(120));
        assert_eq!(fps_capped_at_hz(119_900, &[120_000]), Some(120));
        assert_eq!(fps_capped_at_hz(118_800, &[120_000]), Some(120));
        assert_eq!(fps_capped_at_hz(118_799, &[120_000]), None);
        assert_eq!(fps_capped_at_hz(121_201, &[120_000]), None);
        assert_eq!(fps_capped_at_hz(60_000, &[120_000, 59_940]), Some(60));
        assert_eq!(fps_capped_at_hz(298_861, &[120_000, 60_000]), None);
        assert_eq!(fps_capped_at_hz(120_000, &[]), None);
        assert_eq!(fps_capped_at_hz(0, &[0]), None);
        // The displays of a session's recorded inputs; a mode without a rate is left out.
        let inputs = include_str!("../tests/fixtures/replay/recorded-inputs.json");
        assert_eq!(display_refresh_milli_hz(inputs), vec![120_000]);
        let two = r#"{"schema":1,"inputs":{"host":{"displays":[
            {"id":1,"refresh_milli_hz":120000},{"id":2,"refresh_milli_hz":0},
            {"id":3,"refresh_milli_hz":59940},{"id":4}]}}}"#;
        assert_eq!(display_refresh_milli_hz(two), vec![120_000, 59_940]);
        assert!(display_refresh_milli_hz("{}").is_empty());
        assert!(display_refresh_milli_hz("not json").is_empty());
        // A HUD-only row at the refresh says that it is capped; so does a row whose own FPS
        // sits there (a vsynced timedemo); a row whose own FPS is above it does not, whatever
        // the HUD reads.
        let on = |mut r: RunRecord, fps: &[u64]| {
            r.display_refresh_milli_hz = vec![120_000];
            r.results = fps
                .iter()
                .map(|f| Timedemo {
                    frames: 600,
                    seconds_milli: 5000,
                    fps_milli: *f,
                    one_second_min_avg_max: None,
                    run: None,
                })
                .collect();
            r
        };
        let case = |own: &[u64], hud: u32| CaseRecord {
            schema: SCHEMA,
            case: "g".into(),
            planned_renderer: None,
            skipped: None,
            runs: vec![
                on(run_rec(Cache::Cold, false, hud, None, &["c"]), own),
                on(run_rec(Cache::Warm, false, hud, None, &[]), own),
            ],
        };
        for row in summarize(&case(&[], 120)) {
            assert_eq!((row.own_fps_milli, row.fps_capped_at_hz), (None, Some(120)));
            let note = row.note.as_deref().unwrap();
            assert!(
                note.contains(
                    "FPS capped: the HUD's median (120) is the display's refresh (120 Hz)"
                ) && note.contains("no FPS of its own"),
                "{note}"
            );
        }
        let vsynced = &summarize(&case(&[119_900], 120))[1];
        assert_eq!(vsynced.fps_capped_at_hz, Some(120));
        let note = vsynced.note.as_deref().unwrap();
        assert!(
            note.contains("FPS capped: the game's own FPS (119.9) is at the display's refresh"),
            "{note}"
        );
        let free = &summarize(&case(&[298_861], 120))[1];
        assert_eq!(
            (free.own_fps_milli, free.fps_capped_at_hz, free.note.clone()),
            (Some(298_861), None, None)
        );
        // Below the refresh: not marked, and nothing to say.
        let below = &summarize(&case(&[], 100))[1];
        assert_eq!((below.fps_capped_at_hz, below.note.clone()), (None, None));
        // No display recorded by any valid run (a record written before the field, a session
        // whose inputs.json was not written): not marked either, and the row says that the
        // cap could not be judged, with the HUD's median at 120 or with an own FPS.
        let mut unknown = case(&[], 120);
        for r in &mut unknown.runs {
            r.display_refresh_milli_hz.clear();
        }
        let mut unknown_own = case(&[298_861], 120);
        for r in &mut unknown_own.runs {
            r.display_refresh_milli_hz.clear();
        }
        for rec in [&unknown, &unknown_own] {
            for row in summarize(rec) {
                assert_eq!(row.fps_capped_at_hz, None);
                let note = row.note.as_deref().unwrap();
                assert!(note.ends_with(CAP_UNKNOWN_NOTE), "{note}");
                assert!(!note.contains("FPS capped"), "{note}");
            }
        }
        assert_eq!(
            CAP_UNKNOWN_NOTE,
            "no display recorded: whether the FPS figure is capped at a display's refresh is \
             not known"
        );
        // One valid run with a display is enough to judge by.
        let mut one = case(&[], 120);
        one.runs.push(one.runs[1].clone());
        one.runs[1].display_refresh_milli_hz.clear();
        let row = &summarize(&one)[1];
        assert_eq!((row.runs, row.fps_capped_at_hz), (2, Some(120)));
        assert!(!row.note.as_deref().unwrap().contains("no display recorded"));
        // A row without a valid run has no figure to cap, and no cap to be unsure of.
        let mut none = case(&[], 120);
        for r in &mut none.runs {
            r.invalid = Some("it ended `crash`".into());
            r.display_refresh_milli_hz.clear();
        }
        for row in summarize(&none) {
            assert_eq!(row.fps_capped_at_hz, None);
            assert!(row.invalid.is_some());
            assert!(
                !row.note.unwrap_or_default().contains("no display recorded"),
                "an invalid row"
            );
        }
        // The record keeps the displays, and an older record reads as none.
        let json = serde_json::to_string(&case(&[], 120)).unwrap();
        assert!(
            json.contains("\"display_refresh_milli_hz\":[120000]"),
            "{json}"
        );
        let back: CaseRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(back.runs[0].display_refresh_milli_hz, vec![120_000]);
        let old = serde_json::to_string(&unknown).unwrap();
        assert!(!old.contains("display_refresh"), "{old}");
    }

    #[test]
    fn bench_baseline_fixture_parses_and_newer_schemas_are_refused() {
        let text = include_str!("../tests/fixtures/bench/baseline-example.json");
        let b = Summary::parse(text).unwrap();
        assert_eq!(b.target, "suite:no-account");
        assert!(b.cases.iter().any(|c| c.cache == Cache::Warm));
        let back = Summary::parse(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(back, b);
        let newer = text.replacen("\"schema\": 1", "\"schema\": 2", 1);
        assert!(Summary::parse(&newer).unwrap_err().contains("newer"));
        assert!(Summary::parse("{\"schema\":1}").is_err());
    }

    #[test]
    fn bench_latest_summary_and_cold_caches() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(latest_summary(d.path()), None);
        for s in [
            "20261109T200000.000Z",
            "20261109T210000.000Z",
            "20261109T220000.000Z",
        ] {
            std::fs::create_dir_all(d.path().join(s)).unwrap();
        }
        std::fs::write(d.path().join("20261109T200000.000Z").join(SUMMARY), "{}").unwrap();
        std::fs::write(d.path().join("20261109T210000.000Z").join(SUMMARY), "{}").unwrap();
        assert_eq!(
            latest_summary(d.path()).unwrap(),
            d.path().join("20261109T210000.000Z").join(SUMMARY),
            "the newest dir with a summary (an interrupted run has none)"
        );
        let game = d.path().join("game");
        std::fs::create_dir_all(game.join("bin")).unwrap();
        std::fs::write(game.join("bin/x.dxvk-cache"), "c").unwrap();
        std::fs::write(game.join("x.exe"), "e").unwrap();
        let pfx = d.path().join("pfx");
        let sc = pfx.join("drive_c/users/u/AppData/Roaming/Godot/app_userdata/P/shader_cache");
        std::fs::create_dir_all(&sc).unwrap();
        let c = cold_cache_paths(Some(&game), Some(&pfx));
        assert_eq!(cold_cache_paths(None, Some(&pfx)), vec![sc.clone()]);
        assert!(cold_cache_paths(None, None).is_empty());
        assert_eq!(c, vec![game.join("bin/x.dxvk-cache"), sc]);
    }

    /// A start without a late Game Mode edge.
    fn starts(from_ms: u64, from: WindowFrom) -> WindowStart {
        WindowStart {
            from_ms,
            from,
            late_game_mode_ms: None,
        }
    }

    #[test]
    fn bench_window_starts_at_game_mode_and_ends_at_the_games_own_count() {
        // T4's start: Game Mode on 2.5 s after Play, 1 s after a first window at 1.5 s → HUD
        // time 2 s.
        assert_eq!(
            Window::start(Some(1500), Some(2500)),
            starts(2000, WindowFrom::GameMode)
        );
        // Without both (windowed, or not measured), or Game Mode before the window: the first
        // frame + 1 s.
        let first_frame = starts(1000, WindowFrom::FirstFrame);
        assert_eq!(Window::start(None, Some(2500)), first_frame);
        assert_eq!(Window::start(Some(1500), None), first_frame);
        assert_eq!(Window::start(Some(3000), Some(2500)), first_frame);
        assert_eq!(Window::start(None, None), first_frame);
        // A timedemo of 600 frames at 5 ms after a 500 ms load frame, then the idle console at
        // 20 ms: ended at the game's count, the console is never measured.
        let mut v = vec!["500.00"];
        v.extend(std::iter::repeat_n("5.00", 600));
        v.extend(std::iter::repeat_n("20.00", 3000));
        let i = hud_intervals_us(&csv(&v));
        let open = run_stats_in(&i, &Window::FIRST_FRAME).unwrap();
        assert_eq!(open.fps_median, 50, "the console dominates an open window");
        let w = Window {
            from_ms: WARM_IN_MS,
            until_frame: Some(600),
        };
        let s = run_stats_in(&i, &w).unwrap();
        assert_eq!(s.fps_median, 200, "{s:?}");
        // 1 s of HUD time = the load frame + 100 frames at 5 ms; frames 101..600 are measured.
        assert_eq!(s.frames, 499);
        // A window that starts later (Game Mode) measures fewer frames.
        let later = Window {
            from_ms: 2000,
            until_frame: Some(600),
        };
        assert_eq!(run_stats_in(&i, &later).unwrap().frames, 299);
        // An end before the start: nothing measured.
        let none = Window {
            from_ms: WARM_IN_MS,
            until_frame: Some(50),
        };
        assert_eq!(run_stats_in(&i, &none), None);
    }

    #[test]
    fn bench_runs_count_only_when_they_ended_as_benchmarks_with_enough_frames() {
        let st = |frames: u32| RunStats {
            frames,
            fps_median: 100,
            fps_p1_low: 50,
            stutter_per_min_milli: 0,
            measured_ms: 10_000,
        };
        let ok = st(600);
        // Either start counts: the first frame's, or Game Mode's at the run's start.
        let ff = Window::start(None, None);
        let gm = Window::start(Some(1500), Some(2500));
        for start in [ff, gm] {
            assert_eq!(
                run_problem(
                    "clean_exit",
                    Some(&ok),
                    Some(600),
                    start,
                    WindowEnd::NotNeeded
                ),
                None
            );
        }
        assert_eq!(
            run_problem(
                "stopped_by_user",
                Some(&ok),
                None,
                ff,
                WindowEnd::Needed(Some(1100))
            ),
            None
        );
        let crash = run_problem("crash", Some(&ok), Some(600), ff, WindowEnd::NotNeeded).unwrap();
        assert!(crash.contains("`crash`"), "{crash}");
        let open = run_problem(
            "stopped_by_user",
            Some(&ok),
            None,
            ff,
            WindowEnd::Needed(None),
        );
        assert!(open.unwrap().contains("no end"));
        let few = run_problem(
            "clean_exit",
            Some(&st(599)),
            Some(600),
            ff,
            WindowEnd::NotNeeded,
        );
        assert!(few.unwrap().contains("599 frames"));
        assert!(
            run_problem("clean_exit", None, Some(600), ff, WindowEnd::NotNeeded)
                .unwrap()
                .contains("no frame")
        );
    }

    fn run_rec(
        cache: Cache,
        warm_up: bool,
        fps: u32,
        invalid: Option<&str>,
        emptied: &[&str],
    ) -> RunRecord {
        RunRecord {
            session: "s".into(),
            log_dir: "/l".into(),
            cache,
            warm_up,
            outcome: "clean_exit".into(),
            focus: "frontmost".into(),
            renderer: Some("winevulkan".into()),
            stats: Some(RunStats {
                frames: 600,
                fps_median: fps,
                fps_p1_low: fps / 2,
                stutter_per_min_milli: 0,
                measured_ms: 5000,
            }),
            results: Vec::new(),
            results_file: None,
            window_from: Some(WindowFrom::FirstFrame.key().into()),
            window_from_ms: Some(WARM_IN_MS),
            window_until_frame: None,
            emptied: emptied.iter().map(|e| (*e).to_owned()).collect(),
            display_refresh_milli_hz: Vec::new(),
            invalid: invalid.map(str::to_owned),
        }
    }

    /// [`run_rec`] with a display its HUD figure (120) is not capped at, for the tests of the
    /// window notes: a row whose runs recorded no display also says that its cap could not be
    /// judged ([`CAP_UNKNOWN_NOTE`]), and a row at its display's refresh that it is capped.
    fn run_rec_at_240_hz(
        cache: Cache,
        warm_up: bool,
        fps: u32,
        invalid: Option<&str>,
        emptied: &[&str],
    ) -> RunRecord {
        RunRecord {
            display_refresh_milli_hz: vec![240_000],
            ..run_rec(cache, warm_up, fps, invalid, emptied)
        }
    }

    #[test]
    fn bench_summarize_leaves_invalid_runs_out_and_says_so() {
        let rec = CaseRecord {
            schema: SCHEMA,
            case: "g".into(),
            planned_renderer: Some("winevulkan".into()),
            skipped: None,
            runs: vec![
                run_rec(Cache::Cold, false, 90, None, &[]),
                run_rec(Cache::Cold, false, 10, Some("it ended `crash`"), &[]),
                run_rec(Cache::Cold, false, 80, None, &[]),
                run_rec(Cache::Warm, true, 1, None, &[]),
                run_rec(Cache::Warm, false, 120, Some("299 frames measured"), &[]),
                run_rec(Cache::Warm, false, 120, Some("299 frames measured"), &[]),
            ],
        };
        let rows = summarize(&rec);
        assert_eq!(rows.len(), 2);
        let (cold, warm) = (&rows[0], &rows[1]);
        assert_eq!(
            (cold.cache, cold.runs, cold.fps_median),
            (Cache::Cold, 2, 80)
        );
        assert!(cold.invalid.is_none());
        let note = cold.note.as_deref().unwrap();
        assert!(
            note.contains("1 of 3 runs left out: it ended `crash`"),
            "{note}"
        );
        assert!(note.contains("nothing was emptied"), "{note}");
        assert_eq!((warm.runs, warm.fps_median, warm.frames), (0, 0, Some(0)));
        assert_eq!(warm.invalid.as_deref(), Some("299 frames measured"));
        // Something emptied before a cold run: no such note.
        let mut r2 = rec.clone();
        r2.runs[1].emptied = vec!["/p/shader_cache".into()];
        assert!(
            !summarize(&r2)[0]
                .note
                .as_deref()
                .unwrap_or("")
                .contains("nothing")
        );
        // A skipped case: both rows invalid with its reason, the planned head as renderer.
        let skipped = CaseRecord {
            skipped: Some("not run: the planner chose d3d9".into()),
            runs: Vec::new(),
            ..rec
        };
        for r in summarize(&skipped) {
            assert_eq!(
                r.invalid.as_deref(),
                Some("not run: the planner chose d3d9")
            );
            assert_eq!(r.renderer.as_deref(), Some("winevulkan"));
            assert_eq!(r.note, None);
        }
    }

    #[test]
    fn bench_window_takes_game_mode_only_near_the_first_window() {
        // T5's edge: Game Mode on 0.56 s after a fullscreen first window starts the window.
        assert_eq!(
            Window::start(Some(3300), Some(3860)),
            starts(1560, WindowFrom::GameMode)
        );
        // The bound: exactly GAME_MODE_EDGE_MS after the first window still does, 1 ms more
        // does not.
        assert_eq!(
            Window::start(Some(2200), Some(2200 + GAME_MODE_EDGE_MS)),
            starts(GAME_MODE_EDGE_MS + 1000, WindowFrom::GameMode)
        );
        let just_late = Window::start(Some(2200), Some(2201 + GAME_MODE_EDGE_MS));
        assert_eq!(just_late.from, WindowFrom::FirstFrame);
        assert_eq!(just_late.late_game_mode_ms, Some(GAME_MODE_EDGE_MS + 1));
        // Game Mode on in mid-benchmark is not a Game Mode window: the run is measured from its
        // first frame and carries how late the edge was.
        let late = Window::start(Some(2200), Some(192_060));
        assert_ne!(late.from, WindowFrom::GameMode, "190 s into the run");
        assert_eq!(
            late,
            WindowStart {
                from_ms: WARM_IN_MS,
                from: WindowFrom::FirstFrame,
                late_game_mode_ms: Some(189_860),
            }
        );
        // Such a run does not count, whatever it measured, and its reason names the edge.
        let measured = RunStats {
            frames: 87_299,
            fps_median: 200,
            fps_p1_low: 66,
            stutter_per_min_milli: 2_367_310,
            measured_ms: 516_966,
        };
        let why = run_problem(
            "clean_exit",
            Some(&measured),
            Some(600),
            late,
            WindowEnd::NotNeeded,
        )
        .unwrap();
        assert!(
            why.contains("Game Mode came on 189860 ms into the run"),
            "{why}"
        );
        assert!(why.contains("mix two states"), "{why}");
        // A run that did not end as a benchmark ends says that first.
        let crash =
            run_problem("crash", Some(&measured), None, late, WindowEnd::NotNeeded).unwrap();
        assert!(crash.contains("`crash`"), "{crash}");
        // The two Xonotic sessions of 2026-11-11 whose Game Mode came on in mid-run (the first
        // window and the Game Mode edge after Play, from their outcome records).
        for (fw, gm, into) in [(3304, 192_060, 188_756), (3301, 454_577, 451_276)] {
            let s = Window::start(Some(fw), Some(gm));
            assert_eq!(
                (s.from_ms, s.from, s.late_game_mode_ms),
                (WARM_IN_MS, WindowFrom::FirstFrame, Some(into))
            );
            assert!(
                run_problem("clean_exit", Some(&measured), None, s, WindowEnd::NotNeeded).is_some()
            );
        }
    }

    #[test]
    fn bench_summarize_notes_valid_runs_that_do_not_share_one_window() {
        // Game Mode came on at the start of one run and not of the two others: all three count,
        // and the row says that their windows start differently.
        let mut gm = run_rec_at_240_hz(Cache::Warm, false, 120, None, &[]);
        gm.window_from = Some(WindowFrom::GameMode.key().into());
        let mut rec = CaseRecord {
            schema: SCHEMA,
            case: "g".into(),
            planned_renderer: None,
            skipped: None,
            runs: vec![
                run_rec_at_240_hz(Cache::Warm, false, 120, None, &[]),
                gm.clone(),
                run_rec_at_240_hz(Cache::Warm, false, 120, None, &[]),
            ],
        };
        let warm = &summarize(&rec)[1];
        assert_eq!(warm.runs, 3);
        assert_eq!(
            warm.note.as_deref(),
            Some("the valid runs do not share one window start: 2 first-frame+1s, 1 game-mode+1s")
        );
        // The warm-up's window is not the row's, and neither is a left-out run's.
        rec.runs[1].warm_up = true;
        assert_eq!(summarize(&rec)[1].note, None);
        rec.runs[1].warm_up = false;
        rec.runs[1].invalid = Some("it ended `crash`".into());
        let note = summarize(&rec)[1].note.clone().unwrap();
        assert_eq!(note, "1 of 3 runs left out: it ended `crash`");
        // One start for every valid run: no note, whichever start it is.
        rec.runs = vec![gm.clone(), gm.clone(), gm];
        assert_eq!(summarize(&rec)[1].note, None);
    }

    #[test]
    fn bench_a_benchmark_shorter_than_the_bound_says_where_its_window_starts() {
        // A benchmark shorter than the bound: 1176 frames at 8.33 ms, 9.8 s from the first window
        // (3244 ms after Play) to the exit. (The figures of Godot's 5 s scene's warm run of
        // 2026-11-14 as `hud.csv` had it, each frame twice until decision 15 (a): read right it
        // was 588 frames, 4.9 s, so shorter still.) GAME_MODE_EDGE_MS is longer than the whole
        // run, so any Game Mode edge in it starts a window.
        let v: Vec<&str> = std::iter::repeat_n("8.33", 1176).collect();
        let iv = hud_intervals_us(&csv(&v));
        let run = |edge: u64| {
            let s = Window::start(Some(3244), Some(3244 + edge));
            assert_eq!(
                (s.from, s.late_game_mode_ms),
                (WindowFrom::GameMode, None),
                "an edge {edge} ms after the first window"
            );
            let w = Window {
                from_ms: s.from_ms,
                until_frame: None,
            };
            let st = run_stats_in(&iv, &w);
            let why = run_problem(
                "clean_exit",
                st.as_ref(),
                Some(600),
                s,
                WindowEnd::NotNeeded,
            );
            (s.from_ms, st.map(|s| s.frames), why)
        };
        // T5's edge, and an edge in the middle of the scene: both runs count, with windows 2.9 s
        // apart and a third fewer frames in the second.
        assert_eq!(run(560), (1560, Some(988), None));
        assert_eq!(run(3500), (4500, Some(635), None));
        // An edge that leaves too little or nothing: the reason says where the window started,
        // so a reader does not look for the missing frames in the game.
        let (from_ms, frames, why) = run(3800);
        assert_eq!((from_ms, frames), (4800, Some(599)));
        assert_eq!(
            why.as_deref(),
            Some(
                "599 frames measured, under the case's min_frames 600 (measured from Game Mode \
                 on + 1 s, 4800 ms after the first frame)"
            )
        );
        let (from_ms, frames, why) = run(9000);
        assert_eq!((from_ms, frames), (10_000, None));
        assert_eq!(
            why.as_deref(),
            Some(
                "the HUD log has no frame inside the measured window (measured from Game Mode \
                 on + 1 s, 10000 ms after the first frame)"
            )
        );
        // A first-frame window starts where every such window does: its reasons say no more.
        let ff = Window::start(Some(3244), None);
        let few = run_stats_in(&iv[..700], &Window::FIRST_FRAME);
        assert_eq!(
            run_problem(
                "clean_exit",
                few.as_ref(),
                Some(600),
                ff,
                WindowEnd::NotNeeded
            )
            .as_deref(),
            Some("579 frames measured, under the case's min_frames 600")
        );
        assert_eq!(
            run_problem("clean_exit", None, Some(600), ff, WindowEnd::NotNeeded).as_deref(),
            Some("the HUD log has no frame inside the measured window")
        );
    }

    #[test]
    fn bench_summarize_notes_valid_runs_whose_windows_start_apart() {
        // The two runs of the short benchmark above that count: Game Mode started both windows,
        // one 1560 ms and one 4500 ms after the first frame. `window_from` is the same, so only
        // the start itself tells them apart.
        let at = |from_ms: u64| {
            let mut r = run_rec_at_240_hz(Cache::Warm, false, 120, None, &[]);
            r.window_from = Some(WindowFrom::GameMode.key().into());
            r.window_from_ms = Some(from_ms);
            r
        };
        let mut rec = CaseRecord {
            schema: SCHEMA,
            case: "g".into(),
            planned_renderer: None,
            skipped: None,
            runs: vec![at(1560), at(4500), at(1700)],
        };
        let warm = &summarize(&rec)[1];
        assert_eq!(warm.runs, 3, "all three count");
        assert_eq!(
            warm.note.as_deref(),
            Some(
                "the valid runs' windows start up to 2940 ms apart (1560 to 4500 ms after the \
                 first frame): they do not cover the same part of the run"
            )
        );
        // The tolerance: WINDOW_SPREAD_MS apart is not noted, 1 ms more is.
        rec.runs[1].window_from_ms = Some(1560 + WINDOW_SPREAD_MS);
        assert_eq!(summarize(&rec)[1].note, None);
        rec.runs[1].window_from_ms = Some(1561 + WINDOW_SPREAD_MS);
        let note = summarize(&rec)[1].note.clone().unwrap_or_default();
        assert!(
            note.contains("up to 1001 ms apart (1560 to 2561 ms"),
            "{note}"
        );
        // The warm-up's window is not the row's, and neither is a left-out run's.
        rec.runs[1].window_from_ms = Some(4500);
        rec.runs[1].warm_up = true;
        assert_eq!(summarize(&rec)[1].note, None);
        rec.runs[1].warm_up = false;
        rec.runs[1].invalid = Some("it ended `crash`".into());
        let note = summarize(&rec)[1].note.clone().unwrap();
        assert_eq!(note, "1 of 3 runs left out: it ended `crash`");
        // A first-frame run beside a run that got Game Mode 3.5 s in: both notes.
        rec.runs[1].invalid = None;
        rec.runs[0] = run_rec_at_240_hz(Cache::Warm, false, 120, None, &[]);
        rec.runs.truncate(2);
        assert_eq!(
            summarize(&rec)[1].note.as_deref(),
            Some(
                "the valid runs do not share one window start: 1 first-frame+1s, 1 \
                 game-mode+1s; the valid runs' windows start up to 3500 ms apart (1000 to 4500 \
                 ms after the first frame): they do not cover the same part of the run"
            )
        );
        // A record written before `window_from_ms` (the field is absent, and stays absent when
        // written again): nothing to compare, so no such note.
        let old = serde_json::to_value(at(4500)).unwrap();
        assert_eq!(old["window_from_ms"], 4500);
        let mut old = old;
        old.as_object_mut().unwrap().remove("window_from_ms");
        let old: RunRecord = serde_json::from_value(old).unwrap();
        assert_eq!(old.window_from_ms, None);
        assert!(
            serde_json::to_value(&old)
                .unwrap()
                .get("window_from_ms")
                .is_none()
        );
        rec.runs = vec![at(1560), old];
        assert_eq!(summarize(&rec)[1].note, None);
    }

    #[test]
    fn bench_t6_fails_an_invalid_warm_row_and_never_gates_on_an_invalid_baseline() {
        let mut bad = row("a", Cache::Warm, 0, None);
        bad.invalid = Some("no measured run".into());
        let d = compare(
            &summary(vec![bad.clone()]),
            &summary(vec![row("a", Cache::Warm, 100, Some(0))]),
        );
        assert!(d[0].regressed);
        assert!(d[0].note.as_deref().unwrap().contains("no valid run"));
        let mut bad_cold = bad.clone();
        bad_cold.cache = Cache::Cold;
        let d = compare(
            &summary(vec![bad_cold]),
            &summary(vec![row("a", Cache::Cold, 100, Some(0))]),
        );
        assert!(!d[0].regressed);
        // A baseline row without a valid run does not gate, whatever the results.
        let d = compare(
            &summary(vec![row("a", Cache::Warm, 1, Some(0))]),
            &summary(vec![bad]),
        );
        assert!(!d[0].regressed);
        assert!(d[0].note.as_deref().unwrap().contains("does not gate"));
    }

    #[test]
    fn bench_compare_takes_the_newest_summary_of_the_baselines_target() {
        let d = tempfile::tempdir().unwrap();
        let write = |stamp: &str, target: &str| {
            let dir = d.path().join(stamp);
            std::fs::create_dir_all(&dir).unwrap();
            let mut s = summary(Vec::new());
            s.target = target.into();
            std::fs::write(dir.join(SUMMARY), serde_json::to_string(&s).unwrap()).unwrap();
        };
        write("20261109T200000.000Z", "suite:no-account");
        write("20261109T210000.000Z", "suite:no-account");
        write("20261109T220000.000Z", "local:abc");
        std::fs::create_dir_all(d.path().join("20261109T230000.000Z")).unwrap();
        std::fs::write(d.path().join("20261109T230000.000Z").join(SUMMARY), "{").unwrap();
        assert_eq!(
            latest_summary_for(d.path(), "suite:no-account").unwrap(),
            d.path().join("20261109T210000.000Z").join(SUMMARY)
        );
        assert_eq!(
            latest_summary_for(d.path(), "local:abc").unwrap(),
            d.path().join("20261109T220000.000Z").join(SUMMARY)
        );
        assert_eq!(latest_summary_for(d.path(), "suite:other"), None);
    }

    #[test]
    fn bench_setup_runs_only_the_games_own_exe() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let entry = "Godot_v4.7.2-stable_win64.exe";
        assert_eq!(
            setup_args(&a(&[entry, "--headless", "--import"]), entry).unwrap(),
            a(&["--headless", "--import"])
        );
        assert_eq!(
            setup_args(&a(&["godot_v4.7.2-stable_win64.EXE"]), entry).unwrap(),
            Vec::<String>::new()
        );
        assert!(setup_args(&a(&["Xonotic\\xonotic.exe", "-x"]), "Xonotic/xonotic.exe").is_ok());
        let e = setup_args(&a(&["cmd", "/c", "copy"]), entry).unwrap_err();
        assert!(e.contains("only the game's own exe"), "{e}");
        assert!(setup_args(&[], entry).is_err());
    }
}
