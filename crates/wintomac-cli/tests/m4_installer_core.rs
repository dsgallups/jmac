//! `game install-from` (contracts C1, E7) on the product core (M4 WP-4.7; MILESTONES "M4 Wave 0",
//! the G3 table). Owner: WP-4.7.
//!
//! The install itself runs Wine, so it is the real-Wine case `prefix_installer_flow` (wtm-it, the
//! orchestrator's Wine queue) and, on fake Wine, `services::library::installer::tests`. Here: a
//! pick that is not an installer is refused before any job starts, with the frozen `error=` key
//! and nothing written into the data root.

use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(data: &std::path::Path, args: &[&str]) -> CliOutput {
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(data)));
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

fn error(out: &CliOutput) -> Option<String> {
    match out.report.get("error") {
        Some(Val::Str(s)) => Some(s.clone()),
        _ => None,
    }
}

#[tokio::test]
async fn install_from_refuses_what_is_not_an_installer_and_writes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).expect("mkdir");
    let picks = tmp.path().join("picks");
    std::fs::create_dir_all(&picks).expect("mkdir");
    let text = picks.join("readme.exe");
    std::fs::write(&text, "not a program").expect("write");
    let missing = picks.join("missing_setup.exe");
    let (text, missing) = (
        text.to_string_lossy().into_owned(),
        missing.to_string_lossy().into_owned(),
    );
    for (args, want) in [
        (vec!["game", "install-from", missing.as_str()], "not_found"),
        (
            vec![
                "game",
                "install-from",
                text.as_str(),
                "--title",
                "X",
                "--interactive",
            ],
            "invalid_input",
        ),
    ] {
        let out = on(&data, &args).await;
        assert_eq!(out.code, 1, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            error(&out).as_deref(),
            Some(want),
            "{args:?}: {}",
            out.stdout
        );
        assert!(out.report.get("game").is_none(), "{args:?}: {}", out.stdout);
        assert_eq!(
            std::fs::read_dir(&data).expect("read_dir").count(),
            0,
            "{args:?} wrote into the data root"
        );
    }
}
