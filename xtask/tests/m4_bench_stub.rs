//! `cargo xtask bench compare` (WP-4.4): the T6 gate over a results summary and a baseline, on
//! the command line (exit codes and keys). The gate's edges are unit-tested in
//! `xtask/src/bench.rs` and `wtm_diag::bench`.
//!
//! Owner: WP-4.4 (MILESTONES "M4 Wave 0", the G3 table). The file keeps the name Core gave the stub
//! test in Wave 0.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// `xtask <args>` with an isolated dev dir and data root, no inherited dev lock, and a hard
/// deadline.
fn xtask(dev: &Path, args: &[&str], deadline_secs: u64) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xtask"));
    cmd.args(args)
        .env("WINTOMAC_DEV", dev)
        .env("WINTOMAC_HOME", dev.join("home"));
    for v in [
        "WINTOMAC_DEV_WINE_LOCK",
        "WINTOMAC_DEV_GUI_LOCK",
        "WINTOMAC_DEV_WINE_LOCK_HELD",
        "WINTOMAC_DEV_GUI_LOCK_HELD",
    ] {
        cmd.env_remove(v);
    }
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xtask");
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > Duration::from_secs(deadline_secs) {
            let _ = child.kill();
            panic!("xtask {args:?} exceeded {deadline_secs}s");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().expect("output")
}

fn summary(fps: u64) -> String {
    format!(
        "{{\"schema\":1,\"target\":\"suite:no-account\",\"at\":\"2026-11-09T21:00:00.000Z\",\
         \"macos_build\":\"25G83\",\"focus\":\"frontmost\",\"cases\":[{{\"id\":\"xonotic\",\
         \"cache\":\"warm\",\"renderer\":\"winemetalgl-3.7.0\",\"fps_median\":{fps},\
         \"fps_p1_low\":100,\"stutter_per_min_milli\":1000,\"frames\":9000,\"runs\":3}}]}}"
    )
}

#[test]
fn bench_compare_gates_the_newest_results_on_t6() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let base = tmp.path().join("m4.json");
    std::fs::write(&base, summary(200)).expect("write");
    let base_s = base.to_str().expect("utf8");
    // No results yet: exit 1, saying how to make them.
    let out = xtask(tmp.path(), &["bench", "compare", base_s], 30);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("bench run"), "{err}");
    // The newest summary of the data root: −5 % passes.
    let run = tmp.path().join("home/diag/bench/20261109T210000.000Z");
    std::fs::create_dir_all(&run).expect("mkdir");
    std::fs::write(run.join("summary.json"), summary(190)).expect("write");
    let out = xtask(tmp.path(), &["bench", "compare", base_s], 30);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("regressions=0\n"), "{stdout}");
    assert!(stdout.contains("case[0].verdict=ok\n"), "{stdout}");
    // A newer run at −7 %: regressed, exit 1.
    let run2 = tmp.path().join("home/diag/bench/20261109T220000.000Z");
    std::fs::create_dir_all(&run2).expect("mkdir");
    std::fs::write(run2.join("summary.json"), summary(186)).expect("write");
    let out = xtask(tmp.path(), &["bench", "compare", base_s], 30);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("regressions=1\n"), "{stdout}");
    assert!(stdout.contains("case[0].verdict=regressed\n"), "{stdout}");
    // `--results` names one; a bad baseline is an error; no subcommand is usage.
    let first = run.join("summary.json");
    let out = xtask(
        tmp.path(),
        &[
            "bench",
            "compare",
            base_s,
            "--results",
            first.to_str().expect("utf8"),
        ],
        30,
    );
    assert_eq!(out.status.code(), Some(0));
    let out = xtask(tmp.path(), &["bench", "compare", "/nowhere/m4.json"], 30);
    assert_eq!(out.status.code(), Some(1));
    let out = xtask(tmp.path(), &["bench"], 30);
    assert_eq!(out.status.code(), Some(2));
}

/// A summary of two warm rows whose HUD medians are the panel's refresh: Xonotic with its own
/// FPS, and a HUD-only row the summary marks as capped.
fn capped_summary(own_fps_milli: u64) -> String {
    format!(
        "{{\"schema\":1,\"target\":\"suite:no-account\",\"at\":\"2026-11-14T22:26:51.700Z\",\
         \"macos_build\":\"25G83\",\"focus\":\"cli\",\"cases\":[{{\"id\":\"xonotic\",\
         \"cache\":\"warm\",\"fps_median\":120,\"fps_p1_low\":120,\
         \"own_fps_milli\":{own_fps_milli},\"stutter_per_min_milli\":0,\"runs\":3}},\
         {{\"id\":\"godot-benchmarks-vulkan\",\"cache\":\"warm\",\"fps_median\":120,\
         \"fps_p1_low\":120,\"fps_capped_at_hz\":120,\"stutter_per_min_milli\":0,\
         \"runs\":3}}]}}"
    )
}

#[test]
fn bench_compare_gates_on_the_games_own_fps_and_names_a_capped_row() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let base = tmp.path().join("m4.json");
    std::fs::write(&base, capped_summary(300_000)).expect("write");
    let base_s = base.to_str().expect("utf8");
    let compare = |results: &str| {
        let r = tmp.path().join("results.json");
        std::fs::write(&r, results).expect("write");
        let out = xtask(
            tmp.path(),
            &[
                "bench",
                "compare",
                base_s,
                "--results",
                r.to_str().expect("utf8"),
            ],
            30,
        );
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // Both HUD medians are 120; the game's own FPS is 10 % down: regressed, exit 1.
    let (code, stdout, stderr) = compare(&capped_summary(270_000));
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("regressions=1\n"), "{stdout}");
    assert!(stdout.contains("case[0].verdict=regressed\n"), "{stdout}");
    assert!(stdout.contains("case[0].fps_median=120\n"), "{stdout}");
    assert!(
        stdout.contains("case[0].baseline_fps_median=120\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("case[0].own_fps_milli=270000\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("case[0].baseline_own_fps_milli=300000\n"),
        "{stdout}"
    );
    assert!(stderr.contains("the game's own FPS 270.0"), "{stderr}");
    // The HUD-only row passes, and the gate says that it is capped.
    assert!(stdout.contains("case[1].verdict=ok\n"), "{stdout}");
    assert!(
        stdout.contains("case[1].fps_capped_at_hz=120\n"),
        "{stdout}"
    );
    assert!(!stdout.contains("case[1].own_fps_milli"), "{stdout}");
    assert!(
        stderr.contains("godot-benchmarks-vulkan (warm): ok, but the HUD's median FPS is capped"),
        "{stderr}"
    );
    // −3 %: passes.
    let (code, stdout, stderr) = compare(&capped_summary(291_000));
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("regressions=0\n"), "{stdout}");
    // Results written before the field (no own FPS) against this baseline: the row fails.
    let old = capped_summary(0).replace("\"own_fps_milli\":0,", "");
    assert!(!old.contains("own_fps_milli"), "{old}");
    let (code, stdout, stderr) = compare(&old);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("case[0].verdict=regressed\n"), "{stdout}");
    assert!(stderr.contains("the results have none"), "{stderr}");
}

/// A summary of one warm HUD-only row at `fps`, with the row's own FPS and its cap marker
/// where given (a summary written before either field has neither).
fn one_row_summary(fps: u64, own_fps_milli: Option<u64>, capped_at_hz: Option<u64>) -> String {
    let own = own_fps_milli.map_or(String::new(), |f| format!("\"own_fps_milli\":{f},"));
    let cap = capped_at_hz.map_or(String::new(), |hz| format!("\"fps_capped_at_hz\":{hz},"));
    format!(
        "{{\"schema\":1,\"target\":\"suite:no-account\",\"at\":\"2026-11-14T22:26:51.700Z\",\
         \"macos_build\":\"25G83\",\"focus\":\"cli\",\"cases\":[{{\"id\":\"g\",\
         \"cache\":\"warm\",\"fps_median\":{fps},\"fps_p1_low\":{fps},{own}{cap}\
         \"stutter_per_min_milli\":0,\"runs\":3}}]}}"
    )
}

/// The review round of bench-fps-capped-at-refresh: each side's cap has its own key (the
/// results row's unprefixed, the baseline row's `baseline_`, as every other pair of the
/// command), and a pass says what it does not show when only the results say so.
#[test]
fn bench_compare_names_each_sides_cap_and_says_what_a_pass_against_an_older_baseline_hides() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let compare = |baseline: &str, results: &str| {
        let (b, r) = (tmp.path().join("b.json"), tmp.path().join("r.json"));
        std::fs::write(&b, baseline).expect("write");
        std::fs::write(&r, results).expect("write");
        let out = xtask(
            tmp.path(),
            &[
                "bench",
                "compare",
                b.to_str().expect("utf8"),
                "--results",
                r.to_str().expect("utf8"),
            ],
            30,
        );
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // The baseline at 120 on a 120 Hz panel, the results at 60 on a 60 Hz display: each
    // side's cap under its own key.
    let (code, stdout, stderr) = compare(
        &one_row_summary(120, None, Some(120)),
        &one_row_summary(60, None, Some(60)),
    );
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("case[0].fps_capped_at_hz=60\n"), "{stdout}");
    assert!(
        stdout.contains("case[0].baseline_fps_capped_at_hz=120\n"),
        "{stdout}"
    );
    // A baseline written before the field, and results that are capped: the pass says so,
    // and the key is the results row's alone.
    let (code, stdout, stderr) = compare(
        &one_row_summary(120, None, None),
        &one_row_summary(120, None, Some(120)),
    );
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("regressions=0\n"), "{stdout}");
    assert!(
        stdout.contains("case[0].fps_capped_at_hz=120\n"),
        "{stdout}"
    );
    assert!(!stdout.contains("baseline_fps_capped_at_hz"), "{stdout}");
    assert!(
        stderr.contains(
            "g (warm): ok, but the HUD's median FPS is capped at the display's refresh \
             (120 Hz) in the results"
        ),
        "{stderr}"
    );
    // The same baseline, and results with the game's own FPS above the refresh: nothing is
    // marked capped, and the pass says that the figure was not compared.
    let (code, stdout, stderr) = compare(
        &one_row_summary(120, None, None),
        &one_row_summary(120, Some(298_861), None),
    );
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(!stdout.contains("fps_capped_at_hz"), "{stdout}");
    assert!(
        stderr.contains("the baseline row has no own FPS of the game")
            && stderr.contains("(298.9)"),
        "{stderr}"
    );
    // Both sides capped: both keys, and the note is the baseline's, as before.
    let (code, stdout, stderr) = compare(
        &one_row_summary(120, None, Some(120)),
        &one_row_summary(120, None, Some(120)),
    );
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(
        stdout.contains("case[0].fps_capped_at_hz=120\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("case[0].baseline_fps_capped_at_hz=120\n"),
        "{stdout}"
    );
    assert!(
        stderr.contains("capped at the display's refresh (120 Hz) in the baseline"),
        "{stderr}"
    );
    // Neither side says anything: a silent pass, as before the fields.
    let (code, _, stderr) = compare(
        &one_row_summary(120, None, None),
        &one_row_summary(120, None, None),
    );
    assert_eq!((code, stderr.as_str()), (Some(0), ""));
}
