//! `cargo xtask`: repo automation (ARCHITECTURE §3.1, MILESTONES WP-0.1).
//!
//! One file per subcommand (`xtask/src/<cmd>.rs`), each owned by exactly one WP. Subcommands
//! that are not implemented yet exit 3 and name their owner. `util.rs` holds shared helpers.
#![forbid(unsafe_code)]

mod audit;
mod bench;
mod bindings;
mod catalog;
mod check;
mod expectations;
mod it;
mod keyhelper;
mod locks;
mod protondb;
mod recipes;
mod release;
mod testapps;
mod util;
mod with_lock;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "cargo xtask",
    bin_name = "cargo xtask",
    about = "wintomac repo automation",
    disable_version_flag = true
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Offline gate: fmt, clippy -D warnings, dependency graph, tauri-free crates, unsafe policy,
    /// no tokio in pure crates, cargo deny (licences, bans), catalog/recipes, bindings snapshot
    Check(check::Args),
    /// Needs the network: cargo deny advisories + npm audit --omit=dev (before every merge)
    Audit(audit::Args),
    /// Build testapps/bin/*.exe with mingw-w64
    Testapps(testapps::Args),
    /// Generate (or --check) tests/wine/expectations.toml from the spike summary
    Expectations(expectations::Args),
    /// Wine integration tests (serial; takes wine.lock / gui.lock per case)
    It(it::Args),
    /// Hold $DEV/gui.lock or $DEV/wine.lock for a command's lifetime
    WithLock(with_lock::Args),
    /// Show the state of gui.lock and wine.lock (and optionally clear stale ones)
    Locks(locks::Args),
    /// Regenerate app/src/lib/bindings.ts (or --check that it is current)
    Bindings(bindings::Args),
    /// Benchmarks and baseline comparison
    Bench(bench::Args),
    /// Catalog tooling (signing and publishing the remote catalog)
    Catalog(catalog::Args),
    /// Recipe tooling (lint)
    Recipes(recipes::Args),
    /// ProtonDB index tooling
    Protondb(protondb::Args),
    /// Build the frozen-source Keychain helper
    Keyhelper(keyhelper::Args),
    /// Release archive (zip + SHA256SUMS); run only when the user asks
    Release(release::Args),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.cmd {
        Cmd::Check(a) => check::run(a),
        Cmd::Audit(a) => audit::run(a),
        Cmd::Testapps(a) => testapps::run(a),
        Cmd::Expectations(a) => expectations::run(a),
        Cmd::It(a) => it::run(a),
        Cmd::WithLock(a) => with_lock::run(a),
        Cmd::Locks(a) => locks::run(a),
        Cmd::Bindings(a) => bindings::run(a),
        Cmd::Bench(a) => bench::run(a),
        Cmd::Catalog(a) => catalog::run(a),
        Cmd::Recipes(a) => recipes::run(a),
        Cmd::Protondb(a) => protondb::run(a),
        Cmd::Keyhelper(a) => keyhelper::run(a),
        Cmd::Release(a) => release::run(a),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("xtask: {e:#}");
            ExitCode::FAILURE
        }
    }
}
