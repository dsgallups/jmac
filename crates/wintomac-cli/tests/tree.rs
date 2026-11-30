//! `wintomac --help` lists every subcommand and flag of ARCHITECTURE §16.5 (M0 exit criterion 2),
//! including the later ones MILESTONES pre-declares. The whole tree is also snapshotted, so any
//! change to the clap root (a contract change) shows up in review.

use clap::CommandFactory;
use wintomac_cli::Cli;

/// `<path> <args…>` per command, depth first; positionals as `<id>`, flags as `--long`, value
/// enums with their values.
fn dump(cmd: &clap::Command, path: &str, out: &mut Vec<String>) {
    let mut parts = vec![path.to_owned()];
    for a in cmd.get_arguments() {
        let id = a.get_id().as_str();
        if id == "help" || id == "version" {
            continue;
        }
        let mut s = match a.get_long() {
            Some(l) => format!("--{l}"),
            None => format!("<{id}>"),
        };
        let values: Vec<String> = if !a.get_action().takes_values() {
            Vec::new() // a plain flag
        } else {
            a.get_possible_values()
                .iter()
                .map(|v| v.get_name().to_owned())
                .collect()
        };
        if !values.is_empty() {
            s.push_str(&format!("={}", values.join("|")));
        }
        parts.push(s);
    }
    out.push(parts.join(" "));
    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" {
            continue;
        }
        dump(sub, &format!("{path} {}", sub.get_name()), out);
    }
}

fn tree() -> Vec<String> {
    let mut out = Vec::new();
    dump(&Cli::command(), "jmac", &mut out);
    out
}

fn line<'a>(tree: &'a [String], path: &str) -> &'a str {
    tree.iter()
        .find(|l| {
            *l == path
                || l.starts_with(&format!("{path} "))
                    && !l[path.len() + 1..].starts_with(|c: char| c.is_ascii_lowercase())
        })
        .map(String::as_str)
        .unwrap_or_else(|| panic!("no command `{path}` in:\n{}", tree.join("\n")))
}

#[test]
fn tree_has_every_section_16_5_command_and_flag() {
    let t = tree();
    let want: &[(&str, &[&str])] = &[
        ("jmac", &["--json"]),
        ("jmac doctor", &["--leaks", "--reindex"]),
        ("jmac artifacts list", &[]),
        ("jmac artifacts install", &["<id>", "--refetch"]),
        ("jmac artifacts import-local", &["<dir>"]),
        ("jmac artifacts verify", &["<id>", "--all"]),
        ("jmac artifacts uninstall", &["<id>", "--preview"]),
        ("jmac template build", &["<runtime>", "--rebuild"]),
        ("jmac prefix create", &["<game>", "--scratch", "--runtime"]),
        ("jmac prefix list", &[]),
        ("jmac prefix snapshot", &["<id>"]),
        ("jmac prefix snapshots", &["<id>"]),
        ("jmac prefix rollback", &["<id>", "<snap>"]),
        ("jmac prefix reset", &["<id>", "--keep-saves"]),
        ("jmac prefix delete", &["<id>", "--keep-saves"]),
        ("jmac game add", &["<exe>", "--title"]),
        (
            "jmac game install-from",
            &["<installer>", "--title", "--interactive"],
        ),
        ("jmac game list", &[]),
        ("jmac game scan", &["<id>"]),
        ("jmac game explain", &["<id>"]),
        ("jmac game remove", &["<id>", "--delete-files"]),
        ("jmac game warm", &["<id>"]),
        ("jmac game reset-learned", &["<id>"]),
        ("jmac plan", &["<game>", "--exe", "--renderer"]),
        (
            "jmac run",
            &[
                "<game>",
                "--exe",
                "--prefix",
                "--renderer",
                "--diagnostics",
                "--timeout",
                "<args>",
            ],
        ),
        ("jmac sessions", &[]),
        ("jmac sessions stop", &["<session>", "--force"]),
        (
            "jmac canary",
            &[
                "--matrix",
                "--runtime",
                "--renderer",
                "--fullscreen",
                "--game",
            ],
        ),
        ("jmac controllers list", &[]),
        ("jmac controllers test", &["--seconds"]),
        (
            "jmac controllers raw-hid",
            &["<pad>", "<value>=on|off|auto"],
        ),
        ("jmac steam qr-probe", &[]),
        ("jmac steam signin", &["--timeout"]),
        ("jmac steam signout", &["--delete-client-prefix"]),
        ("jmac steam status", &[]),
        ("jmac steam library", &["--refresh", "--count", "--filter="]),
        (
            "jmac steam install",
            &[
                "<appid>",
                "--downloader=steamroom|depotdownloader|client",
                "--dlc",
                "--language",
                "--branch",
                "--library",
            ],
        ),
        ("jmac steam uninstall", &["<appid>", "--delete-files"]),
        ("jmac steam verify", &["<appid>"]),
        ("jmac steam adopt", &["<dir>"]),
        ("jmac steam open", &["<appid>"]),
        ("jmac steam scan", &["<appid>", "--manifest-only"]),
        (
            "jmac steam client",
            &[
                "<action>=provision|start|show|stop|status|repair|rebuild",
                "--timeout",
                "--pin",
                "--scratch",
                "--show",
            ],
        ),
        ("jmac storage report", &[]),
        (
            "jmac storage purge",
            &["<targets>=archives|snapshots|caches|logs"],
        ),
        ("jmac library-folder add", &["<dir>"]),
        ("jmac library-folder list", &[]),
        ("jmac library-folder remove", &["<id>"]),
        ("jmac update check", &[]),
        (
            "jmac uninstall",
            &["--keep-games", "--keep-exports", "--yes"],
        ),
        ("jmac d3dmetal import", &["<dmg>"]),
        ("jmac d3dmetal status", &[]),
        ("jmac recipe lint", &["<path>"]),
        ("jmac recipe explain", &["<id>"]),
        (
            "jmac recipe share",
            &["<game>", "--rating=platinum|gold|silver|bronze|borked"],
        ),
        ("jmac recipe hint", &["<appid>"]),
        (
            "jmac export",
            &[
                "<game>",
                "--mode=standalone|linked",
                "--dest",
                "--no-game-files",
            ],
        ),
        ("jmac export-prepare", &["--game", "--emit"]),
        ("jmac bench run", &["<game>", "--suite", "--runs"]),
        ("jmac bench compare", &["<baseline>"]),
        ("jmac replay", &["<plan>"]),
        ("jmac diag bundle", &["--game"]),
    ];
    for (path, flags) in want {
        let l = line(&t, path);
        for f in *flags {
            assert!(
                l.split(' ').any(|p| p == *f || p.starts_with(f)),
                "`{path}` lacks {f}: {l}"
            );
        }
    }
    // The filter values MILESTONES' gates use.
    let lib = line(&t, "jmac steam library");
    assert!(
        lib.contains("linux-only") && lib.contains("needs-launcher"),
        "{lib}"
    );
}

#[test]
fn tree_snapshot() {
    insta::assert_snapshot!("clap_tree", tree().join("\n"));
}

#[test]
fn tree_is_consistent() {
    Cli::command().debug_assert();
}
