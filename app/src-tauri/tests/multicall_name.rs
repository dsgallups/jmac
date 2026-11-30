//! WP-4.5.10: the app is `jmac.app`, and `jmac` is also the Terminal command its multi-call
//! binary answers to (`wintomac_cli::CLI_NAMES`). The bundle's main executable must therefore
//! never be named `jmac` (or any CLI name), or opening the app would start the CLI instead.
//!
//! Tauri names `Contents/MacOS/<exe>` after the cargo binary (`[[bin]] name`) unless
//! `mainBinaryName` overrides it; it never uses `productName` for it. This checks the config
//! that decides the name; `cargo xtask release` checks the built bundle's `CFBundleExecutable`
//! too.
#![forbid(unsafe_code)]

use std::path::Path;

fn read(rel: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The `name` of the `[[bin]]` table of `Cargo.toml` (the file is small and flat).
fn bin_name(cargo_toml: &str) -> Option<String> {
    let mut in_bin = false;
    for line in cargo_toml.lines().map(str::trim) {
        if line.starts_with('[') {
            in_bin = line == "[[bin]]";
            continue;
        }
        if in_bin && let Some(v) = line.strip_prefix("name = ") {
            return Some(v.trim_matches('"').to_owned());
        }
    }
    None
}

#[test]
fn the_bundles_main_executable_is_not_a_cli_name() {
    let conf: serde_json::Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    assert_eq!(conf["productName"], "jmac");
    assert_eq!(conf["identifier"], "io.github.dsgallups.jmac");
    // No override: the executable is the cargo binary's name.
    assert!(
        conf.get("mainBinaryName").is_none(),
        "mainBinaryName would rename Contents/MacOS/{}: {}",
        wintomac_cli::APP_EXE,
        conf["mainBinaryName"]
    );
    let exe = bin_name(&read("Cargo.toml")).unwrap();
    assert_eq!(exe, wintomac_cli::APP_EXE);
    assert!(!wintomac_cli::CLI_NAMES.contains(&exe.as_str()), "{exe}");
    assert_ne!(Some(exe.as_str()), conf["productName"].as_str());
    // What LaunchServices starts: the bundle's executable, as the app.
    let started = format!("/Applications/jmac.app/Contents/MacOS/{exe}");
    assert_eq!(wintomac_cli::cli_args([started.into()]), None);
}

/// The deep-link scheme the bundle registers (`plugins.deep-link`) is the one the app parses
/// (`events::SCHEME`). WP-4.5.10 keeps it `wintomac://`: exported apps' stubs open it, and
/// renaming it is a contract change with the stub (M5).
#[test]
fn the_registered_deep_link_scheme_is_the_one_the_app_parses() {
    let conf: serde_json::Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    assert_eq!(
        conf["plugins"]["deep-link"]["desktop"]["schemes"],
        serde_json::json!([wintomac_app_lib::events::SCHEME])
    );
    assert_eq!(wintomac_app_lib::events::SCHEME, "wintomac");
}
