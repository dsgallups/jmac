//! `recipe share` and `recipe hint` (contracts E10) on the product core (WP-4.3).
//!
//! Owner: WP-4.3 (MILESTONES "M4 Wave 0", the G3 table). The `FakeCore` snapshots of the same
//! commands stay in Core's `commands.rs`. Nothing here reaches the network: a scratch root's
//! `protondb_online` is off, so `recipe hint` reads only the side-cars under `$DATA/compat`.

use std::path::Path;
use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn run(root: &Path, args: &[&str]) -> CliOutput {
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(root)));
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

fn get<'a>(out: &'a CliOutput, key: &str) -> Option<&'a Val> {
    out.report.get(key)
}

/// A title neither side-car knows prints nothing and exits 0, and the root stays empty.
#[tokio::test]
async fn recipe_hint_on_a_fresh_root_prints_nothing_and_writes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = run(tmp.path(), &["recipe", "hint", "588430"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.trim().is_empty(), "{}", out.stdout);
    assert_eq!(
        std::fs::read_dir(tmp.path()).expect("read_dir").count(),
        0,
        "recipe hint wrote into the data root"
    );
}

/// With the ProtonDB side-car `cargo xtask protondb` writes, the frozen keys come from it (the
/// anti-cheat side-car's half is the core's `compat::hints` tests: its MIT notice is long).
#[tokio::test]
async fn recipe_hint_reads_the_side_car() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let compat = tmp.path().join("compat");
    std::fs::create_dir_all(&compat).expect("mkdir");
    let sha = "0".repeat(64);
    let side = format!(
        r#"{{"schema":1,"kind":"protondb","snapshot":"202611","method":"wintomac-protondb-1",
"licence":"ODbL-1.0","attribution":"Contains information from the ProtonDB reports export.",
"label":"Linux/Proton hint","source":{{"component":"component/protondb-reports-20261101",
"url":"https://example.invalid/r.tar.gz","sha256":"{sha}"}},"newest_report":"2026-11-02",
"reports":3,"skipped":0,"apps":[
{{"appid":359550,"tier":"platinum","reports":3,"used":3,"score":4000,"oob":1000,"latest":"2026-11-02"}}]}}"#
    );
    std::fs::write(compat.join("protondb-202611.json"), side).expect("write");
    let out = run(tmp.path(), &["recipe", "hint", "359550"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(
        get(&out, "protondb.tier"),
        Some(&Val::Str("platinum".into()))
    );
    assert_eq!(get(&out, "protondb.reports"), Some(&Val::UInt(3)));
    assert_eq!(
        get(&out, "protondb.snapshot"),
        Some(&Val::Str("202611".into()))
    );
    assert_eq!(
        get(&out, "protondb.source"),
        Some(&Val::Str("sidecar".into()))
    );
    assert_eq!(
        get(&out, "anticheat.support"),
        None,
        "no anti-cheat side-car"
    );
    let out = run(tmp.path(), &["recipe", "hint", "10"]).await;
    assert_eq!(out.code, 0);
    assert_eq!(get(&out, "protondb.tier"), None);
}

/// Sharing needs the game in the library: `NotFound`, never "not implemented", and nothing
/// written.
#[tokio::test]
async fn recipe_share_needs_a_library_game() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = run(
        tmp.path(),
        &["recipe", "share", "steam:588430", "--rating", "gold"],
    )
    .await;
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_ne!(
        get(&out, "error"),
        Some(&Val::Str("not_implemented".into())),
        "{}",
        out.stdout
    );
}
