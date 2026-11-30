//! `controllers list|test|raw-hid` (contracts E3) on the product core, rooted in a new scratch dir
//! with no seams wired (no supervisor, so no Wine can start).
//!
//! Owner: WP-4.5 (MILESTONES "M4 Wave 0", the G3 table). Core wrote it in Wave 0 as WP-4.5's
//! exit-3 rows; WP-4.5 filled `services/controllers.rs` and replaced each row with its command's
//! product-core test. The `FakeCore` snapshots of the same commands stay in Core's `commands.rs`.
//! The service's own T1 tests (fake Wine, a recorded pad run) are in
//! `crates/wintomac-core/src/services/controllers/tests.rs`.

use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

/// `wintomac <args>` on the product core rooted at `data`.
async fn run(data: &std::path::Path, args: &[&str]) -> CliOutput {
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(data)));
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

fn entries(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

fn str_of<'a>(out: &'a CliOutput, key: &str) -> Option<&'a str> {
    match out.report.get(key) {
        Some(Val::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

/// `controllers list` lists what macOS sees (none in an unattended run; row 61 attaches pads),
/// each pad seen by macOS, not yet by Wine (no test ran on this root), with no knob; it starts no
/// Wine and writes nothing.
#[tokio::test]
async fn controllers_list_on_the_product_core_reads_macos_and_writes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = run(tmp.path(), &["controllers", "list"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let n = match out.report.get("count") {
        Some(Val::UInt(n)) => usize::try_from(*n).unwrap_or(usize::MAX),
        other => panic!("count: {other:?}\n{}", out.stdout),
    };
    for i in 0..n {
        assert!(
            out.report.get(&format!("pad[{i}].id")).is_some(),
            "{}",
            out.stdout
        );
        assert_eq!(
            out.report.get(&format!("pad[{i}].seen_by_macos")),
            Some(&Val::Bool(true))
        );
        assert_eq!(
            out.report.get(&format!("pad[{i}].seen_by_wine")),
            Some(&Val::Bool(false))
        );
        assert_eq!(str_of(&out, &format!("pad[{i}].raw_hid")), Some("auto"));
    }
    assert!(
        out.report.get(&format!("pad[{n}].id")).is_none(),
        "{}",
        out.stdout
    );
    assert_eq!(entries(tmp.path()), 0, "list wrote into the data root");
}

/// `controllers raw-hid` for a pad nobody lists is `error=not_found` (cli.md), exit 1, and writes
/// no `controllers/settings.json`.
#[tokio::test]
async fn controllers_raw_hid_for_an_unknown_pad_is_not_found() {
    for pad in ["ffff:fffe", "gc:no-such-pad", "wine:ffff:fffe#2"] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = run(tmp.path(), &["controllers", "raw-hid", pad, "on"]).await;
        assert_eq!(out.code, 1, "{pad}: {}{}", out.stdout, out.stderr);
        assert_eq!(str_of(&out, "error"), Some("not_found"), "{}", out.stdout);
        assert_eq!(
            entries(tmp.path()),
            0,
            "{pad}: raw-hid wrote into the data root"
        );
    }
}

/// `controllers test` needs the supervisor (the launch driver, WP-1.5's seam): without it the
/// command exits 3 naming the supervisor's owner, before anything is looked up or written.
#[tokio::test]
async fn controllers_test_without_the_supervisor_exits_3_and_writes_nothing() {
    for args in [
        &["controllers", "test"][..],
        &["controllers", "test", "--seconds", "5"],
    ] {
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = run(tmp.path(), args).await;
        assert_eq!(out.code, 3, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            str_of(&out, "error"),
            Some("not_implemented"),
            "{}",
            out.stdout
        );
        assert!(
            out.stderr.contains("owner WP-1.5"),
            "{args:?} should name the supervisor's owner: {}",
            out.stderr
        );
        assert!(
            !out.stderr.contains("WP-4.5"),
            "{args:?} is no stub any more: {}",
            out.stderr
        );
        assert_eq!(entries(tmp.path()), 0, "{args:?} wrote into the data root");
    }
}
