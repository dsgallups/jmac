//! wintomac-cli: the `wintomac` binary (ARCHITECTURE §16.5). Everything lives in the library, the
//! program itself in [`wintomac_cli::entry`], which the app's binary runs too (multi-call, §16.4).
//!
//! Owner: Core (WP-0.3).
#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    wintomac_cli::entry(std::env::args_os())
}
