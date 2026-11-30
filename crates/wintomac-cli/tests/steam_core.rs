//! WP-1.8a: the Steam web commands on the product core over a scratch data root, without an
//! account. Every command here is local: none reaches Steam or the Keychain (an unattended test
//! must never raise a Keychain dialog). `steam qr-probe` and `steam signin` reach Steam and are
//! covered by the acceptance gate and the attended queue instead.

use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn run(core: Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

fn core() -> (tempfile::TempDir, Arc<dyn CoreApi>) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&tmp.path().join("data"))));
    (tmp, core)
}

fn s(v: &str) -> Val {
    Val::Str(v.into())
}

#[tokio::test]
async fn steam_status_on_the_product_core_without_an_account() {
    let (tmp, core) = core();
    let out = run(core, &["steam", "status"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(out.report.get("signed_in"), Some(&Val::Bool(false)));
    assert_eq!(out.report.get("client_state"), Some(&s("absent")));
    assert_eq!(out.report.get("downloader"), Some(&s("steamroom")));
    let Some(Val::Str(svc)) = out.report.get("keychain_service") else {
        panic!("{}", out.stdout)
    };
    assert!(
        svc.starts_with("io.github.dsgallups.wintomac.steam.dev-") && svc.len() == 47,
        "a scratch root has its own Keychain service: {svc}"
    );
    assert!(!tmp.path().join("data").exists(), "status creates nothing");
}

#[tokio::test]
async fn steam_library_and_installs_ask_for_a_sign_in_first() {
    let (_tmp, core) = core();
    for args in [
        &["steam", "library"][..],
        &["steam", "library", "--refresh", "--count"],
        &["steam", "install", "356670", "--dlc", "none"],
        &["steam", "install", "588430", "--downloader", "steamroom"],
        &["steam", "scan", "588430", "--manifest-only"],
    ] {
        let out = run(core.clone(), args).await;
        assert_eq!(out.code, 4, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            out.report.get("error"),
            Some(&s("needs_user_action")),
            "{args:?}"
        );
    }
}

#[tokio::test]
async fn steam_signout_without_an_account_is_a_no_op_and_wp31_commands_answer_locally() {
    let (tmp, core) = core();
    let out = run(core.clone(), &["steam", "signout"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(out.report.get("signed_in"), Some(&Val::Bool(false)));
    assert_eq!(
        out.report.get("client_prefix_deleted"),
        Some(&Val::Bool(false))
    );
    // WP-3.1: no Steam prefix on this root, so there is nothing to stop or delete.
    let out = run(
        core.clone(),
        &["steam", "signout", "--delete-client-prefix"],
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.contains("Authorized devices"), "{}", out.stderr);
    // Verify needs the account; uninstall and the installed scan need an install. None of them
    // reaches Steam or the Keychain.
    for (args, code, error) in [
        (&["steam", "verify", "588430"][..], 4, "needs_user_action"),
        (&["steam", "uninstall", "967460"], 1, "not_found"),
        (
            &["steam", "uninstall", "967460", "--delete-files"],
            1,
            "not_found",
        ),
        (&["steam", "scan", "588430"], 1, "not_found"),
    ] {
        let out = run(core.clone(), args).await;
        assert_eq!(out.code, code, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(out.report.get("error"), Some(&s(error)), "{args:?}");
    }
    assert!(!tmp.path().join("data").exists());
}
