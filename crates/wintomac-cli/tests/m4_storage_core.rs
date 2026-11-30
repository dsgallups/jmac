//! `storage report|purge` and `library-folder add|list|remove` (contracts E11) on the product core,
//! through the CLI's own entry point: the frozen keys of `docs/design/interfaces/cli.md`
//! ("storage", "library-folder"), read the way MILESTONES' gates read them.
//!
//! Owner: WP-4.10 (MILESTONES "M4 Wave 0", the G3 table). The `FakeCore` snapshots of the same
//! commands stay in Core's `commands.rs`.

use std::sync::Arc;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(core: &Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    let out = run_args(argv, core.clone(), RunOptions::default()).await;
    let problems = out.report.problems();
    assert!(problems.is_empty(), "{problems:?}\n{}", out.stdout);
    out
}

fn value(out: &CliOutput, key: &str) -> Option<String> {
    out.stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

fn count(out: &CliOutput, prefix: &str) -> usize {
    out.stdout.lines().filter(|l| l.starts_with(prefix)).count()
}

#[tokio::test]
async fn library_folder_commands_on_the_product_core() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let real = std::fs::canonicalize(tmp.path()).expect("canonicalize");
    let data = real.join("data");
    let ext = real.join("Games");
    std::fs::create_dir_all(&ext).expect("mkdir");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&data)));

    let out = on(&core, &["library-folder", "list"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "count").as_deref(), Some("1"));
    assert_eq!(
        value(&out, "library_folder[0].id").as_deref(),
        Some("default")
    );
    assert_eq!(value(&out, "library_folder[0].drive").as_deref(), Some("s"));
    assert_eq!(
        value(&out, "library_folder[0].connected").as_deref(),
        Some("true")
    );

    let ext_s = ext.to_str().expect("utf-8");
    let out = on(&core, &["library-folder", "add", ext_s]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "library_folder").as_deref(), Some("lf-2"));
    assert_eq!(value(&out, "drive").as_deref(), Some("t"));
    assert!(ext.join("SteamLibrary/steamapps").is_dir());

    let out = on(&core, &["library-folder", "list"]).await;
    assert_eq!(value(&out, "count").as_deref(), Some("2"));
    assert_eq!(value(&out, "library_folder[1].apps").as_deref(), Some("0"));
    let free: u64 = value(&out, "library_folder[1].free_bytes")
        .expect("a connected folder shows its free space")
        .parse()
        .expect("bytes");
    assert!(free > 0);

    // The refusals of contracts E11: exit 1, `error=conflict`, no key change.
    let out = on(&core, &["library-folder", "remove", "default"]).await;
    assert_eq!(out.code, 1);
    assert_eq!(value(&out, "error").as_deref(), Some("conflict"));
    let out = on(&core, &["library-folder", "add", ext_s]).await;
    assert_eq!(value(&out, "error").as_deref(), Some("conflict"));
    let inside = data.join("steam");
    std::fs::create_dir_all(&inside).expect("mkdir");
    let out = on(
        &core,
        &["library-folder", "add", inside.to_str().expect("utf-8")],
    )
    .await;
    assert_eq!(value(&out, "error").as_deref(), Some("invalid_input"));

    let out = on(&core, &["library-folder", "remove", "lf-2"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "removed").as_deref(), Some("true"));
    let out = on(&core, &["library-folder", "list"]).await;
    assert_eq!(value(&out, "count").as_deref(), Some("1"));
}

#[tokio::test]
async fn storage_commands_on_the_product_core() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(data.join("logs/crash")).expect("mkdir");
    std::fs::write(data.join("logs/crash/1.log"), [0u8; 7]).expect("write");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&data)));

    let out = on(&core, &["storage", "report"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "reserve_bytes").as_deref(), Some("5368709120"));
    assert_eq!(value(&out, "logs_bytes").as_deref(), Some("7"));
    assert_eq!(value(&out, "games").as_deref(), Some("0"));
    assert_eq!(count(&out, "volume[0].mount=volume:/"), 1);
    assert_eq!(value(&out, "volume[0].data_root").as_deref(), Some("true"));
    let free: u64 = value(&out, "free_bytes")
        .expect("free")
        .parse()
        .expect("bytes");
    let vol: u64 = value(&out, "volume[0].free_bytes")
        .expect("free")
        .parse()
        .expect("bytes");
    assert!(free > 0 && vol > 0);

    let out = on(&core, &["storage", "purge", "logs", "caches"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "purged").as_deref(), Some("caches,logs"));
    assert_eq!(value(&out, "removed").as_deref(), Some("1"));
    assert_eq!(value(&out, "freed_bytes").as_deref(), Some("7"));
    assert!(!data.join("logs/crash/1.log").exists());
}
