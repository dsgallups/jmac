//! `wintomac artifacts …` on the product core (WP-1.1), against a scratch data root. Hermetic:
//! no network and no archive from `$DEV`; the real imports and installs run in the WP-1.1
//! acceptance gates and in `wtm-it`'s `store_` cases.

use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(core: Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

fn core(data: &std::path::Path) -> Arc<dyn CoreApi> {
    Arc::new(Core::new(CoreConfig::at(data)))
}

fn num(out: &CliOutput, key: &str) -> u64 {
    match out.report.get(key) {
        Some(Val::UInt(n)) => *n,
        other => panic!("{key}: {other:?}\n{}", out.stdout),
    }
}

#[tokio::test]
async fn list_and_import_on_an_empty_root() {
    let t = tempfile::tempdir().unwrap();
    let data = t.path().join("data");
    let c = core(&data);
    let out = on(c.clone(), &["artifacts", "list"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(num(&out, "installed"), 0);
    assert_eq!(num(&out, "staging_leftovers"), 0);
    assert!(num(&out, "count") >= 18, "every catalog archive is listed");
    assert!(
        out.stdout
            .contains("artifact[0].id=runtime/sikarugir-11.0_1\n"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("artifact[0].state=available\n"));

    let src = t.path().join("downloads");
    std::fs::create_dir_all(src.join("nested")).unwrap();
    std::fs::write(src.join("nested/notes.txt"), b"not an archive").unwrap();
    let out = on(
        c.clone(),
        &["artifacts", "import-local", src.to_str().unwrap()],
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(
        (
            num(&out, "imported"),
            num(&out, "unknown"),
            num(&out, "installed")
        ),
        (0, 1, 0)
    );
    let out = on(c, &["doctor", "--json"]).await;
    assert!(
        out.stdout.contains("\"staging_leftovers\":0"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn commands_on_what_is_not_installed_fail_not_found() {
    let t = tempfile::tempdir().unwrap();
    let c = core(&t.path().join("data"));
    for args in [
        &["artifacts", "verify", "--all"][..],
        &["artifacts", "verify", "runtime/sikarugir-11.0_1"][..],
        &["artifacts", "uninstall", "renderer/dxmt-0.80", "--preview"][..],
        &["artifacts", "uninstall", "renderer/dxmt-0.80"][..],
        &["artifacts", "install", "component/not-in-the-catalog-1"][..],
        &["artifacts", "import-local", "/nonexistent/folder"][..],
    ] {
        let out = on(c.clone(), args).await;
        assert_eq!(out.code, 1, "{args:?}: {}", out.stdout);
        assert_eq!(
            out.report.get("error"),
            Some(&Val::Str("not_found".into())),
            "{args:?}"
        );
    }
}
