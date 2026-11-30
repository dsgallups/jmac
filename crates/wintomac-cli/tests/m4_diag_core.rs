//! `bench run|compare`, `replay`, `diag bundle` and `canary --game` (contracts E2, E12) on the
//! product core (M4 contracts C10, H5), filled by WP-4.4: `bench run` and `canary --game` need the
//! launch path (exit 3, naming it), and `bench run` refuses a bad request first (exit 1);
//! `bench compare` and `replay` of missing files are `not_found`
//! (exit 1) and create nothing; `diag bundle` writes the redacted zip and its `ISSUE.md`.
//!
//! Owner: WP-4.4 (MILESTONES "M4 Wave 0", the G3 table). The `FakeCore` snapshots of the same
//! commands stay in Core's `commands.rs`.

use std::sync::Arc;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

/// `wintomac <args>` on the product core rooted in a new scratch dir: exit 3, `not_implemented`,
/// `owner <wp>` on stderr, and nothing created there.
async fn exits_3_naming(args: &[&str], wp: &str) -> CliOutput {
    let tmp = tempfile::tempdir().expect("tempdir");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(tmp.path())));
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    let out = run_args(argv, core, RunOptions::default()).await;
    assert_eq!(out.code, 3, "{args:?}: {}{}", out.stdout, out.stderr);
    assert_eq!(
        out.report.get("error"),
        Some(&wintomac_cli::output::Val::Str("not_implemented".into())),
        "{args:?}: {}",
        out.stdout
    );
    assert!(
        out.stderr.contains(&format!("owner {wp}")),
        "{args:?} should name {wp}: {}",
        out.stderr
    );
    assert_eq!(
        std::fs::read_dir(tmp.path()).expect("read_dir").count(),
        0,
        "{args:?} wrote into the data root"
    );
    out
}

/// `bench run` needs the launch path (the CLI's own core wires it; a bare `Core` does not): the
/// filled command names it, where the Wave 0 stub only said "not implemented".
#[tokio::test]
async fn bench_run_needs_the_launch_path() {
    let out = exits_3_naming(
        &["bench", "run", "--suite", "no-account", "--runs", "3"],
        "WP-4.4",
    )
    .await;
    assert!(
        out.stderr.contains("the launch path"),
        "names the launch path: {}",
        out.stderr
    );
}

/// `bench run` checks its own request before the launch path: no runs, or a suite the catalog
/// does not have, are `invalid_input` (exit 1), and nothing is written.
#[tokio::test]
async fn bench_run_refuses_a_bad_request_before_the_launch_path() {
    for args in [
        &["bench", "run", "--suite", "no-account", "--runs", "0"][..],
        &["bench", "run", "--suite", "no-such-suite"],
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = run_in(tmp.path(), args).await;
        assert_eq!(out.code, 1, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            out.report.get("error"),
            Some(&wintomac_cli::output::Val::Str("invalid_input".into())),
            "{args:?}: {}",
            out.stdout
        );
        assert_eq!(
            std::fs::read_dir(tmp.path()).expect("read_dir").count(),
            0,
            "{args:?} wrote into the data root"
        );
    }
}

/// `wintomac <args>` on the product core rooted in `root`.
async fn run_in(root: &std::path::Path, args: &[&str]) -> CliOutput {
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(root)));
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

/// `bench compare` and `replay` of files that are not there: `not_found`, exit 1, nothing
/// written into the data root.
#[tokio::test]
async fn bench_compare_and_replay_of_missing_files_are_not_found() {
    for args in [
        &["bench", "compare", "/Users/fake/bench/baselines/m4.json"][..],
        &["replay", "/Users/fake/plan.json"],
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = run_in(tmp.path(), args).await;
        assert_eq!(out.code, 1, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            out.report.get("error"),
            Some(&wintomac_cli::output::Val::Str("not_found".into())),
            "{args:?}: {}",
            out.stdout
        );
        assert_eq!(
            std::fs::read_dir(tmp.path()).expect("read_dir").count(),
            0,
            "{args:?} wrote into the data root"
        );
    }
}

/// `diag bundle` on an empty root: the zip and its `ISSUE.md` under `diag/bundles`, with the
/// frozen keys (`docs/design/interfaces/cli.md` "diag").
#[tokio::test]
async fn diag_bundle_writes_the_zip_and_its_issue() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = run_in(tmp.path(), &["diag", "bundle"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let get = |k: &str| match out.report.get(k) {
        Some(wintomac_cli::output::Val::Str(s)) => s.clone(),
        other => panic!("{k}: {other:?}\n{}", out.stdout),
    };
    let bundle = get("bundle");
    let issue = get("issue");
    assert!(get("issue_title").starts_with("jmac "), "{}", out.stdout);
    let bundles = tmp.path().join("diag/bundles");
    assert!(
        bundle.starts_with(&bundles.display().to_string()),
        "{bundle}"
    );
    assert!(std::path::Path::new(&bundle).is_file(), "{bundle}");
    assert!(std::path::Path::new(&issue).is_file(), "{issue}");
    assert!(out.report.get("size_bytes").is_some(), "{}", out.stdout);
    // A game's bundle names a library game.
    let out = run_in(tmp.path(), &["diag", "bundle", "--game", "steam:588430"]).await;
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
}

/// `canary --game` on a core with no launch path: refused before WP-4.1's probe seam, naming
/// the canary's own not-wired path (WP-1.7, as every canary scope). The probe job itself is
/// covered over a wired launch path in `services/diag.rs`.
#[tokio::test]
async fn canary_game_needs_the_launch_path() {
    for args in [
        &["canary", "--game", "steam:588430"][..],
        &[
            "canary",
            "--game",
            "steam:588430",
            "--renderer",
            "dxvk-macos-1.10.3",
        ],
    ] {
        exits_3_naming(args, "WP-1.7").await;
    }
}
