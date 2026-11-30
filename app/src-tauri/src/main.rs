//! wintomac-app: the desktop app's entry point. Everything lives in the library
//! (`wintomac_app_lib`), so the commands, the bindings export and the self-test plumbing are
//! testable without a window.
//!
//! The binary is multi-call (§16.4, contract-changes "WP-1.10" item 11): under one of
//! `wintomac_cli::CLI_NAMES` (`jmac`, the Terminal command since WP-4.5.10, or the old `wintomac`
//! and `wintomac-cli`), or with `--cli` first, it is the CLI, so a shipped app links the core
//! once and stays inside its 40 MiB. Its own name in the bundle, `wintomac-app`, is none of them
//! (`tests/multicall_name.rs`).
#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    match wintomac_cli::cli_args(std::env::args_os()) {
        Some(args) => wintomac_cli::entry(args),
        None => wintomac_app_lib::run(),
    }
}
