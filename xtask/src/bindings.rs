//! `cargo xtask bindings [--check]`: regenerates `app/src/lib/bindings.ts` through the app's
//! `export_typescript_bindings` test (CLAUDE.md "Generated files"), or checks that the committed
//! file is current. `cargo xtask check` runs the check. Owner: Core (WP-0.1).

use crate::util::{self, StepOutcome};
use anyhow::{Context, Result};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

const BINDINGS: &str = "app/src/lib/bindings.ts";
const APP_MANIFEST: &str = "app/src-tauri/Cargo.toml";
const DEADLINE: Duration = Duration::from_secs(20 * 60);

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Compare instead of writing: fail if the committed file is stale (leaves it untouched)
    #[arg(long)]
    pub check: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let root = util::repo_root();
    if args.check {
        return Ok(match check(&root)? {
            StepOutcome::Ok => {
                println!("{BINDINGS} is current");
                ExitCode::SUCCESS
            }
            StepOutcome::Skipped(why) => {
                println!("skipped: {why}");
                ExitCode::SUCCESS
            }
            StepOutcome::Failed(problems) => {
                for p in problems {
                    eprintln!("{p}");
                }
                ExitCode::FAILURE
            }
        });
    }
    if !root.join(APP_MANIFEST).is_file() {
        eprintln!("cargo xtask bindings: {APP_MANIFEST} does not exist");
        return Ok(ExitCode::FAILURE);
    }
    Ok(if export()? {
        println!("wrote {BINDINGS}");
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Runs the export test, which writes the bindings file. Returns whether it passed.
fn export() -> Result<bool> {
    let status = util::run_inherit(
        util::cargo().args([
            "test",
            "--locked",
            "-p",
            "wintomac-app",
            "export_typescript_bindings",
        ]),
        DEADLINE,
    )?;
    Ok(status.success())
}

/// The bindings snapshot step of `cargo xtask check`. Restores the committed file afterwards, so
/// the check never changes the tree.
pub fn check(root: &Path) -> Result<StepOutcome> {
    let file = root.join(BINDINGS);
    if !root.join(APP_MANIFEST).is_file() || !file.is_file() {
        return Ok(StepOutcome::Skipped(format!(
            "{BINDINGS} does not exist yet (WP-0.6 generates it)"
        )));
    }
    let committed = std::fs::read(&file).with_context(|| format!("read {BINDINGS}"))?;
    let passed = export()?;
    let fresh = std::fs::read(&file).with_context(|| format!("read {BINDINGS}"))?;
    if fresh != committed {
        std::fs::write(&file, &committed).with_context(|| format!("restore {BINDINGS}"))?;
    }
    let mut problems = Vec::new();
    if !passed {
        problems.push("the export_typescript_bindings test failed".to_string());
    }
    if fresh != committed {
        problems.push(format!(
            "{BINDINGS} is out of date: run `cargo xtask bindings` and commit the result"
        ));
    }
    Ok(if problems.is_empty() {
        StepOutcome::Ok
    } else {
        StepOutcome::Failed(problems)
    })
}
