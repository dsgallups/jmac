//! `cargo xtask catalog`: catalog tooling: signing and publishing the remote catalog (ARCHITECTURE §6). `check_hook` is the extra validation `cargo xtask check` runs.
//!
//! Stub created by WP-0.1; exits 3 until its owner implements it. Owner: WP-6.2 (Compat).

use crate::util;
use anyhow::Result;
use std::process::ExitCode;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Arguments for the implementation (none are defined yet)
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

pub fn run(args: Args) -> Result<ExitCode> {
    Ok(util::not_implemented(
        "catalog",
        "WP-6.2 (Compat)",
        &args.args,
    ))
}

/// Extra offline catalog validation for `cargo xtask check`, on top of the generic TOML and
/// sha256 checks in `check.rs` (the compiled-in validation runs in `wtm-catalog`'s build.rs).
pub fn check_hook(_root: &std::path::Path) -> Result<util::Hook> {
    Ok(util::Hook::NotYet("WP-6.2"))
}
