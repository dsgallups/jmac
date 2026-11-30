//! WP-4.2's windowed experiments (Wine queue Q8), never part of a tier; each is `#[ignore]`d and
//! prints `key: value` lines for `docs/design/experiments/m4-native-feel.md`:
//! - `native_feel_hud_log_only_sik` (kickoff WP-4.2 task 8, U6): does `MTL_HUD_LOG_ENABLED=1`
//!   without `MTL_HUD_ENABLED=1` still write `metal-HUD:` lines? Two windowed `d3d11tri.exe`
//!   runs on the planner's DXMT, the log variable alone and then both, counting the lines in each
//!   session's `wine.log`: `hud_log_without_overlay:`. Each run's `hud.csv` must have every frame
//!   once (`hud_csv.<run>:`: rows wherever the HUD logged pairs, as many as the session counted,
//!   no more than half the pairs logged, and numbers that only go up). Run:
//!   `cargo xtask it -- --run-ignored only -E 'test(=native_feel_hud_log_only_sik)'`.
//! - `native_feel_shader_cache_sik` (kickoff WP-4.2 task 18): the windowed half of the
//!   shader-cache experiment. Run:
//!   `cargo xtask it -- --run-ignored only -E 'test(=native_feel_shader_cache_sik)'`.
//!
//! **The shader cache.** One product shim runs a windowed `d3d11tri.exe` on the planner's DXMT
//! three times: twice as built, then after the shim is rebuilt (removed and written again with
//! the same slug, so the same bundle id). Metal keeps compiled shaders per app under the user's
//! cache directory (`getconf DARWIN_USER_CACHE_DIR`); the case lists the cache directories named
//! after the shim's bundle id after each run:
//! - `shader_cache_dir:` where the cache was found (none: the question stays open);
//! - `shader_cache_persists:` whether the first run's files are still there after the second;
//! - `shader_cache_reused:` whether the second run added no file of its own;
//! - `shim_cdhash_stable:` whether the rebuilt shim has the same cdhash;
//! - `shader_cache_survives_rebuild:` whether the first run's files are still there after the
//!   rebuilt shim's run.
//!
//! Before the first run, the case opens this test process's WindowServer connection
//! (`window_server_connection_ms:`) and makes its process-manager check-in
//! (`process_check_in_ms:`, the first frontmost query). In Q8b run 1 the connection took 0.48 s,
//! but the check-in, made by the probe that had found run 1's window, ended after the 4.25 s
//! program had exited, so run 1 had no `first_window_ms`.
#![cfg(feature = "wine-it")]

mod launch_support;

use launch_support::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use wtm_it::CaseOptions;
use wtm_model::*;

const SLUG: &str = "d3d11tri-wp42c";
const TITLE: &str = "WP42 shader cache";

/// The files under `dir` with their size and modification time.
fn listing(dir: &Path) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap_or(&p).to_path_buf();
                out.insert(rel, (m.len(), m.modified().ok()));
            }
        }
    }
    out
}

/// The candidate Metal cache directories of `bundle_id` under the user's cache directory.
fn cache_dirs(bundle_id: &str) -> Vec<PathBuf> {
    let base = wtm_sys::spawn::run_tool(
        "/usr/bin/getconf",
        &["DARWIN_USER_CACHE_DIR"],
        Duration::from_secs(10),
    )
    .map(|o| PathBuf::from(o.stdout.trim()))
    .unwrap_or_default();
    vec![
        base.join(bundle_id).join("com.apple.metal"),
        base.join("com.apple.metal").join(bundle_id),
    ]
}

fn snapshot(bundle_id: &str) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let mut all = BTreeMap::new();
    for d in cache_dirs(bundle_id) {
        for (k, v) in listing(&d) {
            all.insert(d.join(k), v);
        }
    }
    all
}

async fn run_once(
    case: &mut wtm_it::WineCase,
    w: &Sik,
    p: &InstalledPrefix,
    shim: &ShimRef,
    name: &str,
) -> OutcomeRecord {
    let sup = w.supervisor(case, &case.dir().join(name));
    sup.attach(p, &w.rt).await.unwrap();
    let plan = planned(
        &w.dev,
        p,
        &w.session,
        &PlannedApp {
            exe: "d3d11tri.exe",
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            args: &["--frames", "300", "--width", "640", "--height", "360"],
        },
        Some(shim),
    );
    let started = sup.start(&plan, &io(case.dir(), name)).await.unwrap();
    case.record_pid(u32::try_from(started.pid).unwrap());
    let id = sup.session_of(started.pid).unwrap();
    let o = wait(&sup, &id).await;
    let d = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(d.is_clean(), "{d:?}");
    o
}

/// The `<interval ms>,<GPU ms>` pairs of a `metal-HUD:` line (the fields after its first frame
/// and its two memory figures); `None` for any other line.
fn hud_pairs(line: &str) -> Option<usize> {
    let (_, fields) = line.split_once("metal-HUD:")?;
    Some(fields.split(',').count().saturating_sub(3) / 2)
}

/// `hud_log_without_overlay:` (see the module docs).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "experiment (Wine queue Q8)"]
async fn native_feel_hud_log_only_sik() {
    let mut case = start_case!("native_feel_hud_log_only_sik", CaseOptions::default());
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "hudlog", &["d3d11tri.exe"]);
    let mut counts = Vec::new();
    for (name, vars) in [
        ("log-only", &[("MTL_HUD_LOG_ENABLED", "1")][..]),
        (
            "log-and-overlay",
            &[("MTL_HUD_ENABLED", "1"), ("MTL_HUD_LOG_ENABLED", "1")][..],
        ),
    ] {
        let sup = w.supervisor(&case, &case.dir().join(name));
        sup.attach(&p, &w.rt).await.unwrap();
        let mut plan = planned(
            &w.dev,
            &p,
            &w.session,
            &PlannedApp {
                exe: "d3d11tri.exe",
                api: GfxApi::D3d11,
                bitness: Bitness::X64,
                args: &["--frames", "300", "--width", "640", "--height", "360"],
            },
            None,
        );
        for (k, v) in vars {
            plan.env.set(*k, *v, EnvSource::Plan).unwrap();
        }
        let started = sup.start(&plan, &io(case.dir(), name)).await.unwrap();
        case.record_pid(u32::try_from(started.pid).unwrap());
        let id = sup.session_of(started.pid).unwrap();
        let o = wait(&sup, &id).await;
        let log = std::fs::read_to_string(case.dir().join("sessions").join(name).join("wine.log"))
            .unwrap_or_default();
        let lines = log.lines().filter(|l| l.contains("metal-HUD:")).count();
        println!(
            "hud_log.{name}: metal_hud_lines={lines} outcome={} hud_frames={:?}",
            o.outcome.key(),
            o.metrics.hud_frames
        );
        counts.push(lines);
        // `hud.csv` has each frame once (m4 follow-up "hud-twin-phase-rereports": a line that
        // started on the second twin of the last line's frame was written whole, and the row
        // numbers restarted at each line). The measured HUD logs each frame's pair twice, so
        // the frames are half the pairs of the log's HUD lines, rounded up (the twin of the
        // last pair may not have come). A run without a HUD line has no `hud.csv` and no row.
        let pairs: usize = log.lines().filter_map(hud_pairs).sum();
        let csv = std::fs::read_to_string(case.dir().join("sessions").join(name).join("hud.csv"))
            .unwrap_or_default();
        let numbers: Vec<u64> = wtm_supervisor::hud::csv_rows(&csv).map(|r| r.0).collect();
        let rising = numbers.windows(2).all(|w| w[0] < w[1]);
        println!(
            "hud_csv.{name}: rows={} pairs={pairs} strictly_increasing={rising}",
            numbers.len()
        );
        assert!(
            pairs == 0 || !numbers.is_empty(),
            "{name}: the HUD logged {pairs} pairs and hud.csv has no row"
        );
        assert_eq!(
            numbers.len(),
            o.metrics.hud_frames.map_or(0, |n| n as usize),
            "{name}: hud.csv's rows are not the frames the session counted"
        );
        assert!(
            numbers.len() <= pairs.div_ceil(2),
            "{name}: hud.csv has {} rows for the {pairs} pairs the HUD logged (two a frame)",
            numbers.len()
        );
        assert!(rising, "{name}: a frame number in hud.csv does not go up");
        let d = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
        assert!(d.is_clean(), "{d:?}");
    }
    println!(
        "hud_log_without_overlay: {} (log only: {} lines; with the overlay: {} lines)",
        if counts[0] > 0 { "yes" } else { "no" },
        counts[0],
        counts[1]
    );
    assert!(
        counts[1] > 0,
        "the HUD with its overlay logged no frame: the run says nothing"
    );
    let sup = w.supervisor(&case, case.dir());
    finish(case, &sup, &w.rt).await;
}

/// The shader cache's windowed half (see the module docs).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "experiment (Wine queue Q8)"]
async fn native_feel_shader_cache_sik() {
    let mut case = start_case!("native_feel_shader_cache_sik", CaseOptions::default());
    let w = sik(&case).await;
    let p = w.prefix(&mut case, "cache", &["d3d11tri.exe"]);
    let (writer, ensured) = product_shim(case.dir(), &w.rt, SLUG, TITLE);
    let bundle_id = ensured.shim.bundle_id.clone();
    let cdhash = |s: &ShimRef| {
        wtm_sys::codesign::info(s.executable.as_path())
            .ok()
            .and_then(|i| i.cdhash)
    };
    let before_hash = cdhash(&ensured.shim);
    let warm = wtm_it::warm_window_probe(wtm_it::WINDOW_SERVER_BOUND);
    println!(
        "window_server_connection_ms: {}",
        warm.connection.as_millis()
    );
    println!("process_check_in_ms: {}", warm.check_in.as_millis());
    {
        let sup = w.supervisor(&case, &case.dir().join("prewarm"));
        sup.attach(&p, &w.rt).await.unwrap();
        prewarm(&sup, &writer, &ensured, &p, case.dir()).await;
        let _ = sup.drain().await;
    }
    let empty = snapshot(&bundle_id);
    let o1 = run_once(&mut case, &w, &p, &ensured.shim, "run1").await;
    let s1 = snapshot(&bundle_id);
    let o2 = run_once(&mut case, &w, &p, &ensured.shim, "run2").await;
    let s2 = snapshot(&bundle_id);
    // The rebuild: the same slug and title, so the same bundle id.
    remove_shim(&writer, &ensured.shim);
    let (writer, rebuilt) = product_shim(case.dir(), &w.rt, SLUG, TITLE);
    assert_eq!(rebuilt.shim.bundle_id, bundle_id);
    let after_hash = cdhash(&rebuilt.shim);
    {
        let sup = w.supervisor(&case, &case.dir().join("prewarm2"));
        sup.attach(&p, &w.rt).await.unwrap();
        prewarm(&sup, &writer, &rebuilt, &p, case.dir()).await;
        let _ = sup.drain().await;
    }
    let o3 = run_once(&mut case, &w, &p, &rebuilt.shim, "run3").await;
    let s3 = snapshot(&bundle_id);
    let first: Vec<&PathBuf> = s1.keys().filter(|k| !empty.contains_key(*k)).collect();
    let dirs: Vec<String> = cache_dirs(&bundle_id)
        .into_iter()
        .filter(|d| d.exists())
        .map(|d| d.display().to_string())
        .collect();
    println!(
        "shader_cache_dir: {dirs:?} (files before={} after run 1={})",
        empty.len(),
        s1.len()
    );
    println!(
        "shader_cache_persists: {}",
        !first.is_empty() && first.iter().all(|k| s2.contains_key(*k))
    );
    // Reuse means run 2 found run 1's cache and wrote nothing new; with no cache at all there is
    // nothing to say.
    let reused = if first.is_empty() {
        "unknown".to_owned()
    } else {
        s2.keys().all(|k| s1.contains_key(k)).to_string()
    };
    println!(
        "shader_cache_reused: {reused} (run 2 added {} file(s))",
        s2.keys().filter(|k| !s1.contains_key(*k)).count()
    );
    println!(
        "shim_cdhash_stable: {} ({before_hash:?} -> {after_hash:?})",
        before_hash.is_some() && before_hash == after_hash
    );
    println!(
        "shader_cache_survives_rebuild: {} (run 3 added {} file(s))",
        !first.is_empty() && first.iter().all(|k| s3.contains_key(*k)),
        s3.keys().filter(|k| !s2.contains_key(*k)).count()
    );
    for (n, o) in [("run1", &o1), ("run2", &o2), ("run3", &o3)] {
        println!(
            "shader_cache.{n}: outcome={} first_window_ms={:?} elapsed_ms={}",
            o.outcome.key(),
            o.metrics.first_window_ms.map(|m| m.0),
            o.elapsed_ms.0
        );
    }
    // Q8b passes only on three clean exits: a run that crashed says nothing about the cache.
    for (n, o) in [("run1", &o1), ("run2", &o2), ("run3", &o3)] {
        assert_eq!(o.outcome, Outcome::CleanExit { code: 0 }, "{n}: {o:?}");
    }
    let sup = w.supervisor(&case, case.dir());
    let shim = rebuilt.shim.clone();
    finish_after(case, &sup, &w.rt, move || remove_shim(&writer, &shim)).await;
}
