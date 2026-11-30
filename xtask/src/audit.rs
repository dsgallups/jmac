//! `cargo xtask audit`: the network-dependent supply-chain gate (ARCHITECTURE §17), run before
//! every merge into main and every release: `cargo deny check advisories` (RustSec) and, once the
//! app has a lockfile, `npm --prefix app audit --omit=dev`. Owner: Core (WP-0.1).

use crate::util;
use anyhow::Result;
use std::process::{Command, ExitCode};
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(10 * 60);

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Skip the npm audit even if app/package-lock.json exists
    #[arg(long)]
    pub no_npm: bool,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let root = util::repo_root();
    let mut ok = true;
    println!("audit: cargo deny check advisories");
    let status = util::run_inherit(
        util::cargo().args(["deny", "--locked", "check", "advisories"]),
        DEADLINE,
    )?;
    ok &= status.success();
    if !args.no_npm && root.join("app/package-lock.json").is_file() {
        println!("audit: npm --prefix app audit --omit=dev");
        let status = util::run_inherit(
            Command::new("npm")
                .args(["--prefix", "app", "audit", "--omit=dev"])
                .current_dir(&root),
            DEADLINE,
        )?;
        ok &= status.success();
    } else {
        println!("audit: npm audit skipped (no app/package-lock.json)");
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
