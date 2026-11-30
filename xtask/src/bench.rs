//! `cargo xtask bench compare <baseline> [--results <summary.json>]`: the T6 gate (ARCHITECTURE
//! §19; MILESTONES WP-4.4 task 3; kickoff WP-4.4 task 6) over the newest `wintomac bench run`.
//!
//! Owner: WP-4.4 (Quality). The benchmark itself is the product's `wintomac bench run --suite
//! no-account` (attended-lite: an unlocked screen, the game frontmost); this command only
//! compares its `summary.json` with a stored baseline (`bench/baselines/m4.json`), so a CI step or
//! a person can gate on it without the app.
//!
//! - **Results:** `--results <summary.json>`, else the newest `diag/bench/<stamp>/summary.json`
//!   of the data root whose `target` is the baseline's (`$WINTOMAC_HOME`, else the debug default
//!   `$DEV/home`; read only), so a later one-game run never stands in for the suite.
//! - **The gate** is `wtm_diag::bench::compare`'s, mirrored here because xtask does not depend on
//!   `wtm-diag` (contract-changes "M4: WP-4.4" request R7 asks Core to add the dependency, which
//!   removes the copy): warm rows gate; a median FPS drop of 7 % or more fails (exactly −7 %
//!   fails); a stutter rise of 25 % or more fails (a zero-stutter baseline: more than 1000
//!   stutters per 1000 minutes); a baseline row the results lack, or have without a valid run
//!   (`invalid`), fails; new rows pass; a baseline row without a valid run never gates. Where
//!   the baseline row has the game's own FPS (`own_fps_milli`), that figure gates too, by the
//!   same 7 %, beside the HUD's median: a present rate stops at the display's refresh. A
//!   results row without it then fails; a baseline without it gates on the HUD's median alone.
//!   A warm row that passes says what its pass does not show: that either row is capped
//!   (`fps_capped_at_hz`: the baseline row's marker, else the results row's), and that the
//!   results' own FPS was not compared (a baseline row without it).
//! - **Output:** the keys of `wintomac bench compare` (`docs/design/interfaces/cli.md` "bench"),
//!   plus `results=`. Exit 0 when nothing regressed, 1 on a regression or an unreadable input,
//!   2 on usage.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Compare the newest `wintomac bench run` with a baseline (T6: exit 1 on a regression)
    Compare {
        /// The baseline summary (`bench/baselines/m4.json`)
        baseline: PathBuf,
        /// The results summary (default: the newest `diag/bench/*/summary.json` of the data root)
        #[arg(long)]
        results: Option<PathBuf>,
    },
}

/// T6 thresholds (`wtm_diag::bench`).
const FPS_DROP_PCT: u64 = 7;
const STUTTER_RISE_PCT: u64 = 25;
const STUTTER_FLOOR_MILLI: u64 = 1000;

pub fn run(args: Args) -> Result<ExitCode> {
    match args.cmd {
        Cmd::Compare { baseline, results } => {
            let base = read(&baseline)?;
            let target = base
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let results = match results {
                Some(r) => r,
                None => {
                    let bench = data_root()?.join("diag/bench");
                    latest_summary_for(&bench, &target).with_context(|| {
                        format!(
                            "no bench results for {target} under {}: run `wintomac bench run \
                             --suite no-account` first, or name a summary with --results",
                            bench.display()
                        )
                    })?
                }
            };
            let res = read(&results)?;
            let rows = compare(&res, &base)?;
            println!("baseline={}", baseline.display());
            println!("results={}", results.display());
            let regressions = rows.iter().filter(|r| r.regressed).count();
            println!("regressions={regressions}");
            for (i, r) in rows.iter().enumerate() {
                println!("case[{i}].id={}", r.id);
                println!("case[{i}].fps_median={}", r.fps);
                println!("case[{i}].baseline_fps_median={}", r.base_fps);
                println!(
                    "case[{i}].verdict={}",
                    if r.regressed { "regressed" } else { "ok" }
                );
                println!("case[{i}].cache={}", r.cache);
                if let Some(x) = &r.renderer {
                    println!("case[{i}].renderer={x}");
                }
                if let Some(x) = r.stutter {
                    println!("case[{i}].stutter_per_min_milli={x}");
                }
                if let Some(x) = r.base_stutter {
                    println!("case[{i}].baseline_stutter_per_min_milli={x}");
                }
                if let Some(x) = r.own_fps {
                    println!("case[{i}].own_fps_milli={x}");
                }
                if let Some(x) = r.base_own_fps {
                    println!("case[{i}].baseline_own_fps_milli={x}");
                }
                if let Some(x) = r.capped_at_hz {
                    println!("case[{i}].fps_capped_at_hz={x}");
                }
                if let Some(x) = r.base_capped_at_hz {
                    println!("case[{i}].baseline_fps_capped_at_hz={x}");
                }
                if let Some(n) = &r.note {
                    eprintln!("bench compare: {} ({}): {n}", r.id, r.cache);
                }
            }
            Ok(if regressions == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
    }
}

/// `$WINTOMAC_HOME`, else `$DEV/home` (`$WINTOMAC_DEV`, else the dev data dir under `$HOME`).
fn data_root() -> Result<PathBuf> {
    if let Some(h) = std::env::var_os("WINTOMAC_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(h));
    }
    let dev = match std::env::var_os("WINTOMAC_DEV").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
            .join("Library/Application Support/wintomac-dev"),
    };
    Ok(dev.join("home"))
}

/// The newest `summary.json` under `bench` whose `target` is `target` (`wtm_diag::bench::
/// latest_summary_for`); unreadable summaries are skipped.
fn latest_summary_for(bench: &Path, target: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(bench)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("summary.json").is_file())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .rev()
        .map(|d| d.join("summary.json"))
        .find(|p| {
            read(p)
                .ok()
                .is_some_and(|v| v.get("target").and_then(Value::as_str) == Some(target))
        })
}

fn read(p: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
    let v: Value = serde_json::from_str(&text).with_context(|| format!("parse {}", p.display()))?;
    match v.get("schema").and_then(Value::as_u64) {
        Some(1) => Ok(v),
        Some(n) => bail!(
            "{}: schema {n} is not one this build reads (1)",
            p.display()
        ),
        None => bail!("{}: not a bench summary (no `schema`)", p.display()),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: String,
    cache: String,
    renderer: Option<String>,
    fps: u64,
    base_fps: u64,
    stutter: Option<u64>,
    base_stutter: Option<u64>,
    /// The game's own FPS in thousandths (`own_fps_milli`), here and in the baseline.
    own_fps: Option<u64>,
    base_own_fps: Option<u64>,
    /// The display refresh (Hz) the row's best FPS figure sits at (`fps_capped_at_hz`), here
    /// and in the baseline.
    capped_at_hz: Option<u64>,
    base_capped_at_hz: Option<u64>,
    regressed: bool,
    note: Option<String>,
}

fn cases(v: &Value) -> Result<Vec<&Value>> {
    Ok(v.get("cases")
        .and_then(Value::as_array)
        .context("no `cases` array")?
        .iter()
        .collect())
}

fn key(c: &Value) -> (String, String) {
    let s = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    (s("id"), s("cache"))
}

fn num(c: &Value, k: &str) -> Option<u64> {
    c.get(k).and_then(Value::as_u64)
}

/// T6's FPS rule (`wtm_diag::bench`): `f` is 7 % or more below a baseline `b` above zero.
fn fps_dropped(f: u64, b: u64) -> bool {
    b > 0 && f * 100 <= b * (100 - FPS_DROP_PCT)
}

/// `119900` → `119.9`: an FPS in thousandths with one decimal (rounded), as `wtm_diag::bench`
/// writes it.
fn fps_text(milli: u64) -> String {
    let tenths = (milli + 50) / 100;
    format!("{}.{}", tenths / 10, tenths % 10)
}

fn regression(cur: &Value, base: &Value) -> Option<String> {
    let f = num(cur, "fps_median").unwrap_or(0);
    let b = num(base, "fps_median").unwrap_or(0);
    if fps_dropped(f, b) {
        return Some(format!(
            "median FPS {f} is {FPS_DROP_PCT} % or more below the baseline's {b}"
        ));
    }
    // The game's own FPS, where the baseline has it (the HUD's median is a present rate).
    match (num(cur, "own_fps_milli"), num(base, "own_fps_milli")) {
        (Some(f), Some(b)) if fps_dropped(f, b) => {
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
    match (
        num(cur, "stutter_per_min_milli"),
        num(base, "stutter_per_min_milli"),
    ) {
        (Some(s), Some(0)) if s > STUTTER_FLOOR_MILLI => Some(format!(
            "{s} stutters per 1000 minutes against none in the baseline"
        )),
        (Some(s), Some(bs)) if bs > 0 && s * 100 >= bs * (100 + STUTTER_RISE_PCT) => Some(format!(
            "stutter {s}/1000 min is {STUTTER_RISE_PCT} % or more above the baseline's {bs}"
        )),
        _ => None,
    }
}

/// What a warm row's pass against `base` does not show (`wtm_diag::bench`'s `unseen`): the
/// results' own FPS was not compared (a baseline row without one), and a row's best FPS figure
/// is capped at a display's refresh (the baseline row's marker, else the results row's).
fn unseen(cur: &Value, base: &Value) -> Option<String> {
    let figure = |r: &Value| match num(r, "own_fps_milli") {
        Some(_) => "the game's own FPS",
        None => "the HUD's median FPS",
    };
    let mut parts = Vec::new();
    if let (Some(own), None) = (num(cur, "own_fps_milli"), num(base, "own_fps_milli")) {
        parts.push(format!(
            "the baseline row has no own FPS of the game, so the results' ({}) was not \
             compared: T6 saw the HUD's median alone",
            fps_text(own)
        ));
    }
    match (num(base, "fps_capped_at_hz"), num(cur, "fps_capped_at_hz")) {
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

fn compare(results: &Value, baseline: &Value) -> Result<Vec<Row>> {
    let res = cases(results).context("results")?;
    let base = cases(baseline).context("baseline")?;
    let mut out = Vec::new();
    for b in &base {
        let k = key(b);
        let cur = res.iter().find(|r| key(r) == k);
        let warm = k.1 == "warm";
        let invalid = |v: &Value| v.get("invalid").and_then(Value::as_str).map(str::to_owned);
        let (regressed, note) = match cur {
            _ if invalid(b).is_some() => (
                false,
                Some(format!(
                    "the baseline row has no valid run ({}); it does not gate",
                    invalid(b).unwrap_or_default()
                )),
            ),
            Some(c) if invalid(c).is_some() => {
                let why = format!("no valid run: {}", invalid(c).unwrap_or_default());
                if warm {
                    (true, Some(why))
                } else {
                    (false, Some(format!("{why} (cold rows do not gate)")))
                }
            }
            None if warm => (true, Some("missing from the results".to_owned())),
            None => (
                false,
                Some("missing from the results (cold rows do not gate)".to_owned()),
            ),
            Some(c) => match (regression(c, b), warm) {
                (Some(n), true) => (true, Some(n)),
                (None, true) => (false, unseen(c, b)),
                (n, false) => (false, n.map(|n| format!("{n} (cold rows do not gate)"))),
            },
        };
        let renderer = cur
            .and_then(|c| c.get("renderer"))
            .or_else(|| b.get("renderer"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        out.push(Row {
            id: k.0,
            cache: k.1,
            renderer,
            fps: cur.and_then(|c| num(c, "fps_median")).unwrap_or(0),
            base_fps: num(b, "fps_median").unwrap_or(0),
            stutter: cur.and_then(|c| num(c, "stutter_per_min_milli")),
            base_stutter: num(b, "stutter_per_min_milli"),
            own_fps: cur.and_then(|c| num(c, "own_fps_milli")),
            base_own_fps: num(b, "own_fps_milli"),
            capped_at_hz: cur.and_then(|c| num(c, "fps_capped_at_hz")),
            base_capped_at_hz: num(b, "fps_capped_at_hz"),
            regressed,
            note,
        });
    }
    for c in &res {
        if base.iter().any(|b| key(b) == key(c)) {
            continue;
        }
        let (id, cache) = key(c);
        out.push(Row {
            id,
            cache,
            renderer: c.get("renderer").and_then(Value::as_str).map(str::to_owned),
            fps: num(c, "fps_median").unwrap_or(0),
            base_fps: 0,
            stutter: num(c, "stutter_per_min_milli"),
            base_stutter: None,
            own_fps: num(c, "own_fps_milli"),
            base_own_fps: None,
            capped_at_hz: num(c, "fps_capped_at_hz"),
            base_capped_at_hz: None,
            regressed: false,
            note: Some("not in the baseline".into()),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str, cache: &str, fps: u64, st: Option<u64>) -> Value {
        let mut v =
            json!({"id": id, "cache": cache, "fps_median": fps, "fps_p1_low": fps / 2, "runs": 3});
        if let Some(s) = st {
            v["stutter_per_min_milli"] = json!(s);
        }
        v
    }

    fn summary(cases: Vec<Value>) -> Value {
        json!({"schema": 1, "target": "suite:no-account", "at": "x", "macos_build": "25G83", "focus": "frontmost", "cases": cases})
    }

    /// The same edges as `wtm_diag::bench`'s `bench_t6_gate_edges`, so the two gates agree.
    #[test]
    fn bench_compare_gate_edges_match_wtm_diag() {
        let base = summary(vec![
            row("a", "warm", 100, Some(4000)),
            row("b", "warm", 100, Some(4000)),
            row("c", "warm", 100, Some(0)),
            row("d", "warm", 100, Some(4000)),
            row("e", "cold", 100, None),
            row("gone", "warm", 100, None),
        ]);
        let res = summary(vec![
            row("a", "warm", 93, Some(4000)),
            row("b", "warm", 94, Some(5000)),
            row("c", "warm", 100, Some(1000)),
            row("d", "warm", 100, Some(4960)),
            row("e", "cold", 50, None),
            row("new", "warm", 10, None),
        ]);
        let d = compare(&res, &base).unwrap();
        let by = |id: &str| d.iter().find(|r| r.id == id).unwrap();
        assert!(by("a").regressed);
        assert!(by("b").regressed);
        assert!(!by("c").regressed);
        assert!(!by("d").regressed);
        assert!(!by("e").regressed);
        assert!(by("gone").regressed);
        assert_eq!(by("gone").fps, 0);
        assert!(!by("new").regressed);
        assert_eq!(d.last().unwrap().id, "new");
        assert_eq!(d.len(), 7);
        let c2 = summary(vec![row("c", "warm", 100, Some(1001))]);
        let b2 = summary(vec![row("c", "warm", 100, Some(0))]);
        assert!(compare(&c2, &b2).unwrap()[0].regressed);
        // Both HUD medians at the panel's refresh, the game's own FPS 300 → 270: fails.
        let mut c3 = row("x", "warm", 120, Some(0));
        let mut b3 = c3.clone();
        c3["own_fps_milli"] = json!(270_000);
        b3["own_fps_milli"] = json!(300_000);
        assert!(compare(&summary(vec![c3]), &summary(vec![b3])).unwrap()[0].regressed);
    }

    /// `r` with the game's own FPS (thousandths).
    fn own(mut r: Value, milli: u64) -> Value {
        r["own_fps_milli"] = json!(milli);
        r
    }

    /// The one row of `cur` against `base`.
    fn delta(cur: Value, base: Value) -> Row {
        let mut d = compare(&summary(vec![cur]), &summary(vec![base])).unwrap();
        assert_eq!(d.len(), 1, "{d:?}");
        d.remove(0)
    }

    /// The same cases as `wtm_diag::bench`'s
    /// `bench_t6_gates_on_the_games_own_fps_where_the_hud_is_capped`, so the two gates agree.
    #[test]
    fn bench_compare_gates_on_the_games_own_fps_as_wtm_diag_does() {
        let warm = |fps: u64| row("x", "warm", fps, Some(0));
        // Both HUD medians at the refresh, the game's own FPS 10 % down.
        let d = delta(own(warm(120), 270_000), own(warm(120), 300_000));
        assert!(d.regressed, "{d:?}");
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains("the game's own FPS 270.0") && note.contains("300.0"),
            "{note}"
        );
        assert_eq!((d.own_fps, d.base_own_fps), (Some(270_000), Some(300_000)));
        assert_eq!((d.fps, d.base_fps), (120, 120));
        // Exactly −7 % fails, a thousandth above it passes.
        assert!(delta(own(warm(120), 279_000), own(warm(120), 300_000)).regressed);
        let d = delta(own(warm(120), 279_001), own(warm(120), 300_000));
        assert!(!d.regressed, "{d:?}");
        assert_eq!(d.note, None);
        // The HUD's median still gates beside it, and so does the stutter rule.
        let d = delta(own(warm(60), 300_000), own(warm(120), 300_000));
        assert!(d.regressed, "{d:?}");
        assert!(d.note.as_deref().unwrap().contains("median FPS 60"));
        let mut cur = own(warm(120), 300_000);
        cur["stutter_per_min_milli"] = json!(1001);
        assert!(delta(cur, own(warm(120), 300_000)).regressed);
        // The baseline has it and the results do not: the row fails.
        let d = delta(warm(120), own(warm(120), 300_000));
        assert!(d.regressed, "{d:?}");
        let note = d.note.as_deref().unwrap();
        assert!(note.contains("the results have none"), "{note}");
        assert_eq!(d.own_fps, None);
        // An older baseline: the HUD's median alone.
        let d = delta(own(warm(120), 100_000), warm(120));
        assert!(!d.regressed, "{d:?}");
        assert_eq!((d.own_fps, d.base_own_fps), (Some(100_000), None));
        assert!(delta(own(warm(111), 300_000), warm(120)).regressed);
        // Cold rows never gate on it.
        let cold = |fps: u64| row("x", "cold", fps, Some(0));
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
        )
        .unwrap();
        assert_eq!((d[0].own_fps, d[0].base_own_fps), (Some(300_000), None));
    }

    /// The same cases as `wtm_diag::bench`'s
    /// `bench_t6_says_when_a_row_passed_on_a_capped_figure`.
    #[test]
    fn bench_compare_says_when_a_row_passed_on_a_capped_figure() {
        let warm = |fps: u64| row("x", "warm", fps, Some(0));
        let capped = |mut r: Value, hz: u64| {
            r["fps_capped_at_hz"] = json!(hz);
            r
        };
        let caps = |d: &Row| (d.capped_at_hz, d.base_capped_at_hz);
        // Capped in the baseline: each side's cap is its own field.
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
        let vsynced = || capped(own(warm(120), 119_900), 120);
        let d = delta(vsynced(), vsynced());
        assert!(!d.regressed);
        assert_eq!(caps(&d), (Some(120), Some(120)));
        let note = d.note.as_deref().unwrap();
        assert!(
            note.contains("the game's own FPS is capped") && note.contains("in the baseline"),
            "{note}"
        );
        let d = delta(capped(warm(60), 60), capped(warm(120), 120));
        assert!(d.regressed);
        assert!(d.note.as_deref().unwrap().contains("median FPS 60"));
        assert_eq!(caps(&d), (Some(60), Some(120)));
        // A baseline row that does not say, and a capped results row: the pass says so.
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
        // A baseline row without the game's own FPS and a results row with it.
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
        // Nothing said on either side, or an own FPS above the refresh on both: no note.
        let d = delta(warm(120), warm(120));
        assert_eq!(
            (d.regressed, d.note.clone(), caps(&d)),
            (false, None, (None, None))
        );
        let d = delta(own(warm(120), 298_861), own(warm(120), 298_861));
        assert_eq!((d.regressed, d.note), (false, None));
        // A cold row is only listed when it would have failed.
        let cold = |fps: u64| row("x", "cold", fps, Some(0));
        let d = delta(capped(cold(120), 120), capped(cold(120), 120));
        assert_eq!((d.regressed, d.note.clone()), (false, None));
        assert_eq!(caps(&d), (Some(120), Some(120)));
        let d = delta(capped(own(cold(120), 119_900), 120), cold(120));
        assert_eq!((d.regressed, d.note), (false, None));
        // A new row carries its own cap, a row the results lack the baseline's.
        let d = compare(&summary(vec![capped(warm(120), 120)]), &summary(Vec::new())).unwrap();
        assert_eq!(caps(&d[0]), (Some(120), None));
        let d = compare(&summary(Vec::new()), &summary(vec![capped(warm(120), 120)])).unwrap();
        assert_eq!(caps(&d[0]), (None, Some(120)));
    }

    /// The same rule as `wtm_diag::bench`'s invalid-row test.
    #[test]
    fn bench_compare_fails_an_invalid_warm_row_and_never_gates_on_an_invalid_baseline() {
        let mut bad = row("a", "warm", 0, None);
        bad["invalid"] = json!("no measured run");
        let d = compare(
            &summary(vec![bad.clone()]),
            &summary(vec![row("a", "warm", 100, Some(0))]),
        )
        .unwrap();
        assert!(d[0].regressed);
        assert!(d[0].note.as_deref().unwrap().contains("no valid run"));
        let mut bad_cold = bad.clone();
        bad_cold["cache"] = json!("cold");
        let d = compare(
            &summary(vec![bad_cold]),
            &summary(vec![row("a", "cold", 100, Some(0))]),
        )
        .unwrap();
        assert!(!d[0].regressed);
        let d = compare(
            &summary(vec![row("a", "warm", 1, Some(0))]),
            &summary(vec![bad]),
        )
        .unwrap();
        assert!(!d[0].regressed);
        assert!(d[0].note.as_deref().unwrap().contains("does not gate"));
    }

    #[test]
    fn bench_compare_reads_the_example_baseline_and_finds_the_newest_results() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/wtm-diag/tests/fixtures/bench/baseline-example.json");
        let b = read(&p).unwrap();
        assert!(compare(&b, &b).unwrap().iter().all(|r| !r.regressed));
        let t = tempfile::tempdir().unwrap();
        assert_eq!(latest_summary_for(t.path(), "suite:no-account"), None);
        let write = |stamp: &str, target: &str| {
            std::fs::create_dir_all(t.path().join(stamp)).unwrap();
            let mut s = summary(Vec::new());
            s["target"] = json!(target);
            std::fs::write(t.path().join(stamp).join("summary.json"), s.to_string()).unwrap();
        };
        write("20261109T200000.000Z", "suite:no-account");
        write("20261109T210000.000Z", "suite:no-account");
        // A later one-game run, and a run that never finished (no summary).
        write("20261109T215000.000Z", "local:abc");
        std::fs::create_dir_all(t.path().join("20261109T220000.000Z")).unwrap();
        assert_eq!(
            latest_summary_for(t.path(), "suite:no-account").unwrap(),
            t.path().join("20261109T210000.000Z/summary.json")
        );
        assert_eq!(
            latest_summary_for(t.path(), "local:abc").unwrap(),
            t.path().join("20261109T215000.000Z/summary.json")
        );
        let newer = t.path().join("newer.json");
        std::fs::write(&newer, "{\"schema\": 2, \"cases\": []}").unwrap();
        assert!(read(&newer).unwrap_err().to_string().contains("schema 2"));
    }
}
