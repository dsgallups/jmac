//! `game reset-learned` (contracts E1) on the product core, filled by WP-4.1 (M4 contracts C10,
//! H5): the frozen keys `game=` and `reset=true` for a game in the library, `error=not_found` for
//! one that is not, and a reset of a game with nothing learned writes nothing into the data root.
//!
//! Owner: WP-4.1 (MILESTONES "M4 Wave 0", the G3 table). Core wrote the Wave 0 stub row here; the
//! `FakeCore` snapshot of the same command stays in Core's `commands.rs`. The programs are
//! synthetic PE files in a scratch directory, so the test needs neither mingw nor Wine.

use std::path::Path;
use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(core: Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

fn value(out: &CliOutput, key: &str) -> Option<String> {
    out.stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

/// A minimal x64 PE image whose strings name `dlls`.
fn pe(dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&0x8664u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 14]);
    b.extend_from_slice(&240u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 2]);
    b.extend_from_slice(&[0u8; 240]);
    for d in dlls {
        b.push(0);
        b.extend_from_slice(d.as_bytes());
    }
    b.push(0);
    b
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[tokio::test]
async fn game_reset_learned_on_the_product_core() {
    let apps = tempfile::tempdir().expect("tempdir");
    let data = tempfile::tempdir().expect("tempdir");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(data.path())));

    // Not in the library: `not_found`, exit 1, nothing written.
    let out = on(core.clone(), &["game", "reset-learned", "steam:588430"]).await;
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(
        out.report.get("error"),
        Some(&Val::Str("not_found".into())),
        "{}",
        out.stdout
    );
    assert!(names(data.path()).is_empty(), "{:?}", names(data.path()));

    // A local game: `game=<id>`, `reset=true`.
    let exe = apps.path().join("game.exe");
    std::fs::write(&exe, pe(&["d3d11.dll"])).expect("write exe");
    let exe = exe.to_str().expect("utf-8").to_owned();
    let out = on(core.clone(), &["game", "add", &exe, "--title", "Reset Me"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let id = value(&out, "game").expect("game=");
    let before = names(data.path());
    let out = on(core.clone(), &["game", "reset-learned", &id]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "game").as_deref(), Some(id.as_str()));
    assert_eq!(value(&out, "reset").as_deref(), Some("true"));
    assert!(
        out.report.problems().is_empty(),
        "{:?}",
        out.report.problems()
    );
    // Nothing was learned, so nothing is written: no `state.sqlite` appears for a reset.
    assert_eq!(names(data.path()), before);
}
