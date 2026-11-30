//! The app's binary is the CLI too (§16.4): under one of its CLI names (`jmac`, as `$DATA/bin`'s
//! link and `~/.local/bin/jmac` start it, and the names from before the rename to jmac,
//! `wintomac` and `wintomac-cli`), or with `--cli` first. Anything else, the app bundle's main
//! executable above all, is the app (WP-4.5.10).

use std::ffi::OsString;
use wintomac_cli::{APP_EXE, CLI_NAMES, cli_args};

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn the_apps_binary_is_the_cli_under_that_name_or_with_cli_first() {
    let app = "/Applications/jmac.app/Contents/MacOS/wintomac-app";
    assert_eq!(cli_args(argv(&[app])), None);
    assert_eq!(cli_args(argv(&[app, "--some-tauri-flag"])), None);
    assert_eq!(
        cli_args(argv(&[app, "--cli", "doctor", "--leaks"])),
        Some(argv(&[app, "doctor", "--leaks"]))
    );
    let link = "/Users/u/Library/Application Support/jmac/bin/jmac";
    assert_eq!(
        cli_args(argv(&[link, "export-prepare"])),
        Some(argv(&[link, "export-prepare"]))
    );
    assert_eq!(cli_args(argv(&["jmac"])), Some(argv(&["jmac"])));
    assert_eq!(cli_args(Vec::new()), None);
}

/// WP-4.5.10: `jmac` is a CLI name, and the old names still are.
#[test]
fn jmac_and_the_names_from_before_the_rename_start_the_cli() {
    assert_eq!(CLI_NAMES, ["jmac", "wintomac", "wintomac-cli"]);
    for p in [
        "jmac",
        "/Users/u/.local/bin/jmac",
        "/Users/u/Library/Application Support/jmac/bin/jmac",
        "wintomac",
        "/repo/target/debug/wintomac",
        "wintomac-cli",
        "/Users/u/Library/Application Support/wintomac/bin/wintomac-cli",
    ] {
        assert_eq!(
            cli_args(argv(&[p, "doctor"])),
            Some(argv(&[p, "doctor"])),
            "{p}"
        );
    }
}

/// WP-4.5.10: the bundle's main executable can never start the CLI, whatever folder or bundle it
/// is in: it is not a CLI name, and no name close to one counts (only the exact file name does).
#[test]
fn the_bundles_main_executable_never_starts_the_cli() {
    assert_eq!(APP_EXE, "wintomac-app");
    assert!(!CLI_NAMES.contains(&APP_EXE));
    for app in [
        "/Applications/jmac.app/Contents/MacOS/wintomac-app",
        "/Users/u/Downloads/jmac.app/Contents/MacOS/wintomac-app",
        "/private/var/folders/zz/T/AppTranslocation/0D7C5E0A/d/jmac.app/Contents/MacOS/wintomac-app",
        "/Applications/jmac/Contents/MacOS/wintomac-app",
        "wintomac-app",
    ] {
        assert_eq!(cli_args(argv(&[app])), None, "{app}");
        assert_eq!(cli_args(argv(&[app, "-psn_0_12345"])), None, "{app}");
    }
    // A name that only contains or resembles a CLI name is the app.
    for near in [
        "jmac.app",
        "jmac-app",
        "JMAC",
        "Jmac",
        "jmac ",
        "/Applications/jmac.app",
        "wintomac-app-cli",
    ] {
        assert_eq!(cli_args(argv(&[near])), None, "{near}");
    }
}
