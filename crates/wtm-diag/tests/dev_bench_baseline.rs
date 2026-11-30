//! Opt-in check of `bench/baselines/m4.json` against the kept bench runs it was derived from
//! (`$DEV/it/m4-56b`, the suite run of 2026-11-14, and for Godot's two rows the suite run named
//! by [`GODOT_RUN`]):
//! `cargo nextest run -p wtm-diag --run-ignored only -E 'test(=baseline_m4_is_the_kept_run_replayed)'`.
//! Ignored by default because the runs exist only on the dev Mac; nothing here runs Wine, and
//! the runs are only read.
//!
//! **Godot (decision 15 (a), 2026-11-22).** Read with the lines' clock, each of m4-56b's Godot
//! runs has about 588 frames (each was written twice before), under the case's `min_frames` of
//! 600, so its rows are `invalid`; the test asserts that. Their rows in the baseline are to come
//! from a suite run of the 20 s case: Core names that run in [`GODOT_RUN`] in the commit that
//! writes the two rows, and the test then replays them from it. Until then the stored Godot rows
//! stand as they are and only vkQuake's and Xonotic's rows are proven here.
//!
//! The stored baseline is not that run's own `summary.json`: its `hud.csv` files had frames twice
//! (m4 follow-up "hud-twin-phase-rereports"), so the rows were computed again from the run's
//! `wine.log` files (`bench/README.md`). This repeats that: each run's `wine.log` goes through
//! the HUD parser line by line, as the session's watcher feeds it, and the run's figures are
//! taken from those rows with the run's own window and the case's `min_frames`, as `bench run`
//! takes them from `hud.csv`.
//!
//! The kept records also predate two fields (m4 follow-up "bench-fps-capped-at-refresh"): the
//! game's own FPS, which the summary now takes from each run's kept `results`, and the displays
//! each run's plan saw, which are read here from the session's `inputs.json` as `bench run`
//! reads them now.

use std::path::{Path, PathBuf};
use wtm_diag::bench::{self as wb, CaseRecord, Summary};
use wtm_supervisor::hud::{CSV_HEADER, HudParser};

/// The kept run, under `$DEV`.
const RUN: &str = "it/m4-56b/diag/bench/20261114T211602.634Z";

/// The Godot case.
const GODOT: &str = "godot-benchmarks-vulkan";

/// The suite run whose Godot rows the baseline holds (`it/<root>/diag/bench/<stamp>`, under
/// `$DEV`), once Core has written them (decision 15 (a)); `None` until then.
const GODOT_RUN: Option<&str> = Some("it/bench-q-1795403219/diag/bench/20261123T030928.804Z");

fn dev() -> PathBuf {
    let home = std::env::var_os("HOME").expect("HOME");
    PathBuf::from(home).join("Library/Application Support/wintomac-dev")
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The `hud.csv` a session would write for `wine_log`: its lines through [`HudParser`] (split at
/// `\n`, a trailing `\r` dropped, the held line flushed at the end).
fn hud_csv(wine_log: &Path) -> String {
    let bytes = std::fs::read(wine_log).unwrap_or_else(|e| panic!("{}: {e}", wine_log.display()));
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.split('\n').collect();
    lines.pop(); // what follows the last newline is not a line
    let mut parser = HudParser::new();
    let mut csv = String::from(CSV_HEADER);
    let mut rows = Vec::new();
    for l in lines {
        rows.extend(parser.push_line(l.trim_end_matches('\r')));
    }
    rows.extend(parser.finish());
    for r in rows {
        csv.push('\n');
        csv.push_str(&r.csv());
    }
    csv
}

/// The case's `min_frames` in `catalog/testgames.toml`.
fn min_frames(case: &str) -> Option<u32> {
    let doc: toml::Value =
        toml::from_str(&read(&repo().join("catalog/testgames.toml"))).expect("testgames.toml");
    let n = doc
        .get("game")?
        .as_array()?
        .iter()
        .find(|g| g.get("id").and_then(toml::Value::as_str) == Some(case))?
        .get("benchmark")?
        .get("min_frames")?
        .as_integer()?;
    u32::try_from(n).ok()
}

/// Whether a kept record predates the fields `bench run` has recorded since 2026-11-16 (the
/// window's start in HUD time, the displays): m4-56b's do, a run of today's does not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fields {
    Predated,
    Recorded,
}

/// The case's record with every run's figures computed again from its `wine.log`.
fn replayed(mut rec: CaseRecord, fields: Fields) -> CaseRecord {
    let min = min_frames(&rec.case);
    assert!(min.is_some(), "{}: no min_frames in the catalog", rec.case);
    for run in &mut rec.runs {
        let dir = Path::new(&run.log_dir);
        let outcome: serde_json::Value =
            serde_json::from_str(&read(&dir.join("outcome.json"))).expect("outcome.json");
        let ms = |k: &str| outcome.get(k).and_then(serde_json::Value::as_u64);
        let start = wb::Window::start(ms("first_window_ms"), ms("game_mode_on_ms"));
        assert_eq!(
            run.window_from.as_deref(),
            Some(start.from.key()),
            "{}: the window does not start where the run recorded",
            run.log_dir
        );
        let window = wb::Window {
            from_ms: start.from_ms,
            until_frame: run.window_until_frame,
        };
        // Where the window started in HUD time, as `bench run` records it since 2026-11-16 (m4
        // follow-up "bench-window-late-game-mode"), so the rows are also judged by how far
        // apart their valid runs' windows start.
        match fields {
            Fields::Predated => assert_eq!(
                run.window_from_ms, None,
                "{}: the kept record predates the field",
                run.log_dir
            ),
            Fields::Recorded => assert_eq!(
                run.window_from_ms,
                Some(window.from_ms),
                "{}: the window does not start where the run recorded",
                run.log_dir
            ),
        }
        run.window_from_ms = Some(window.from_ms);
        let csv = hud_csv(&dir.join("wine.log"));
        let stats = wb::run_stats_in(&wb::hud_intervals_us(&csv), &window);
        // The kept record has the game's own frame count for every run that needed one.
        let end = match run.window_until_frame {
            Some(n) => wb::WindowEnd::Needed(Some(n)),
            None => wb::WindowEnd::NotNeeded,
        };
        run.invalid = if run.warm_up {
            None
        } else {
            wb::run_problem(&run.outcome, stats.as_ref(), min, start, end)
        };
        run.stats = stats;
        // The displays the run's plan saw, as `bench run` records them since 2026-11-16.
        let displays = wb::display_refresh_milli_hz(&read(&dir.join("inputs.json")));
        match fields {
            Fields::Predated => assert!(
                run.display_refresh_milli_hz.is_empty(),
                "{}: the kept record predates the field",
                run.log_dir
            ),
            Fields::Recorded => assert_eq!(
                run.display_refresh_milli_hz, displays,
                "{}: not the displays the run recorded",
                run.log_dir
            ),
        }
        run.display_refresh_milli_hz = displays;
        assert!(
            !run.display_refresh_milli_hz.is_empty(),
            "{}: no display in the session's inputs.json",
            run.log_dir
        );
    }
    rec
}

/// Godot's rows of the baseline: those of [`GODOT_RUN`], replayed from its `wine.log` files by the
/// parser in this tree and equal to that run's own summary; the stored rows until it is named.
fn godot_rows(baseline: &Summary) -> Vec<wb::SummaryRow> {
    let Some(q) = GODOT_RUN else {
        return baseline
            .cases
            .iter()
            .filter(|c| c.id == GODOT)
            .cloned()
            .collect();
    };
    let run = dev().join(q);
    let own = Summary::parse(&read(&run.join("summary.json"))).unwrap();
    let rec: CaseRecord =
        serde_json::from_str(&read(&run.join(format!("{GODOT}.json")))).expect("case record");
    let as_run = wb::summarize(&rec);
    let rows = wb::summarize(&replayed(rec, Fields::Recorded));
    assert_eq!(
        rows, as_run,
        "{q}: the replay is not the run as it was recorded"
    );
    for row in &rows {
        assert!(
            own.cases.contains(row),
            "{q}: {row:?} is not in its summary"
        );
        assert!(row.invalid.is_none(), "{q}: {row:?}");
    }
    rows
}

/// `bench/baselines/m4.json` is the kept run's summary with its rows computed again from the
/// run's `wine.log` files by the parser in this tree, Godot's from [`GODOT_RUN`].
#[test]
#[ignore = "needs the kept bench run in $DEV/it/m4-56b"]
fn baseline_m4_is_the_kept_run_replayed() {
    let run = dev().join(RUN);
    let kept = Summary::parse(&read(&run.join("summary.json"))).unwrap();
    let baseline = Summary::parse(&read(&repo().join("bench/baselines/m4.json"))).unwrap();
    let mut ids: Vec<&str> = Vec::new();
    for c in &kept.cases {
        if !ids.contains(&c.id.as_str()) {
            ids.push(&c.id);
        }
    }
    let mut cases = Vec::new();
    for id in ids {
        let rec: CaseRecord =
            serde_json::from_str(&read(&run.join(format!("{id}.json")))).expect("case record");
        // The kept summary is the kept records' (so the replay starts from the run as stored),
        // but for the game's own FPS, which it predates; the kept records name no display, so
        // nothing in them is capped yet, and every row says that its cap could not be judged
        // (the last of its notes), which the kept summary predates too.
        let was = wb::summarize(&rec);
        for row in &was {
            assert_eq!(row.fps_capped_at_hz, None, "{id}: {row:?}");
            let note = row.note.as_deref().unwrap_or_default();
            let kept_note = note.strip_suffix(wb::CAP_UNKNOWN_NOTE).unwrap_or_else(|| {
                panic!("{id}: no display recorded, and the row is silent: {row:?}")
            });
            let kept_note = kept_note.strip_suffix("; ").unwrap_or(kept_note);
            let as_kept = wb::SummaryRow {
                own_fps_milli: None,
                note: (!kept_note.is_empty()).then(|| kept_note.to_owned()),
                ..row.clone()
            };
            assert!(
                kept.cases.contains(&as_kept),
                "{id}: {as_kept:?} is not in the kept summary"
            );
        }
        let rec = replayed(rec, Fields::Predated);
        if id == GODOT {
            // Read right, m4-56b's Godot runs are under the case's `min_frames` (decision 15):
            // the evidence for measuring its rows again with the 20 s scene.
            let min = min_frames(GODOT).expect("Godot's min_frames");
            let measured: Vec<_> = rec.runs.iter().filter(|r| !r.warm_up).collect();
            assert_eq!(measured.len(), 6, "{GODOT}: three cold and three warm runs");
            for r in &measured {
                let frames = r.stats.as_ref().map_or(0, |s| s.frames);
                assert!(frames < min, "{}: {frames} frames", r.log_dir);
                assert!(r.invalid.is_some(), "{}: not invalid", r.log_dir);
            }
            let rows = wb::summarize(&rec);
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert!(rows.iter().all(|r| r.invalid.is_some()), "{rows:?}");
            cases.extend(godot_rows(&baseline));
            continue;
        }
        cases.extend(wb::summarize(&rec));
    }
    let now = Summary {
        cases,
        ..kept.clone()
    };
    if let Some(out) = std::env::var_os("WTM_BASELINE_OUT") {
        // To store the replayed summary (after a change to what a row carries), name a file.
        std::fs::write(&out, serde_json::to_string_pretty(&now).unwrap()).expect("write");
    }
    for (stored, row) in baseline.cases.iter().zip(&now.cases) {
        assert_eq!(stored, row, "a stored row is not the replayed one");
    }
    assert_eq!(baseline, now);
    // What the gate sees in it: the games' own FPS where their readers gave results (Xonotic
    // renders about 300 fps behind a HUD median of 120; vkQuake's timedemo runs at the
    // refresh), and which rows sit at the panel's refresh.
    let row = |id: &str, cache: wb::Cache| {
        baseline
            .cases
            .iter()
            .find(|c| c.id == id && c.cache == cache)
            .unwrap_or_else(|| panic!("no {id} row"))
    };
    for cache in [wb::Cache::Cold, wb::Cache::Warm] {
        let (vk, godot, xon) = (
            row("vkquake-librequake", cache),
            row("godot-benchmarks-vulkan", cache),
            row("xonotic", cache),
        );
        assert!(baseline.cases.iter().all(|c| c.fps_median == 120));
        assert_eq!(vk.own_fps_milli, Some(119_900), "{vk:?}");
        assert_eq!(
            vk.fps_capped_at_hz,
            Some(120),
            "its own FPS is at the refresh"
        );
        assert_eq!(
            (godot.own_fps_milli, godot.fps_capped_at_hz),
            (None, Some(120))
        );
        let own = xon.own_fps_milli.expect("Xonotic's own FPS");
        assert!((295_000..=305_000).contains(&own), "{xon:?}");
        assert_eq!(xon.fps_capped_at_hz, None, "{xon:?}");
    }
    // The replayed run passes T6 against the baseline, and the gate names the capped warm rows.
    let deltas = wb::compare(&now, &baseline);
    assert!(deltas.iter().all(|d| !d.regressed), "{deltas:?}");
    let capped: Vec<&str> = deltas
        .iter()
        .filter(|d| d.cache == wb::Cache::Warm && d.note.is_some())
        .map(|d| d.id.as_str())
        .collect();
    assert_eq!(capped, ["vkquake-librequake", "godot-benchmarks-vulkan"]);
    // Against a baseline written before the two fields (this one without them) the run passes
    // too, on the HUD's median alone, and no warm row passes in silence: the capped ones say
    // so from their own markers, and Xonotic's says that its own FPS was not compared.
    let mut before = baseline.clone();
    for c in &mut before.cases {
        c.own_fps_milli = None;
        c.fps_capped_at_hz = None;
    }
    let deltas = wb::compare(&now, &before);
    assert!(deltas.iter().all(|d| !d.regressed), "{deltas:?}");
    let said = |id: &str| {
        deltas
            .iter()
            .find(|d| d.id == id && d.cache == wb::Cache::Warm)
            .and_then(|d| d.note.clone())
            .unwrap_or_else(|| panic!("{id}: a silent pass"))
    };
    let vk = said("vkquake-librequake");
    assert!(
        vk.contains("so the results' (119.9) was not compared")
            && vk.contains(
                "the game's own FPS is capped at the display's refresh (120 Hz) in the results"
            ),
        "{vk}"
    );
    let godot = said("godot-benchmarks-vulkan");
    assert!(
        godot.contains(
            "the HUD's median FPS is capped at the display's refresh (120 Hz) in the results"
        ),
        "{godot}"
    );
    let xon = said("xonotic");
    assert!(
        xon.contains("so the results' (298.9) was not compared") && !xon.contains("capped"),
        "{xon}"
    );
    // The kept summary itself predates the game's own FPS, so against this baseline its
    // vkQuake and Xonotic warm rows fail (the figure the baseline gates on is missing).
    let old = wb::compare(&kept, &baseline);
    let old: Vec<&str> = old
        .iter()
        .filter(|d| d.regressed)
        .map(|d| d.id.as_str())
        .collect();
    assert_eq!(old, ["vkquake-librequake", "xonotic"]);
}
