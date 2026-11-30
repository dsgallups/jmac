//! `game explain`'s `steam_route=true` on the product core, through the CLI's own entry point
//! (kickoff §11a decision 3, Core's M4 follow-up; `docs/design/interfaces/cli.md` "game"): one
//! line once a learned route to the Steam prefix is recorded for a Steam title, none before.
//!
//! Owner: Core. The `FakeCore` snapshot of the same key is `m4_game_explain_attention` in
//! `commands.rs`. The title is a synthetic DRM-free Steam install in a scratch root, and the route
//! an M3 root's `.route` file, which the product reads until `doctor --reindex` imports it (the
//! loop's own writer is crate-private), so the test needs neither Wine nor a sign-in.

use std::path::Path;
use std::sync::Arc;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(core: &Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    let out = run_args(argv, core.clone(), RunOptions::default()).await;
    let problems = out.report.problems();
    assert!(problems.is_empty(), "{problems:?}\n{}", out.stdout);
    out
}

fn value(out: &CliOutput, key: &str) -> Option<String> {
    out.stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

/// `grep -c '^<line>$'`: how many stdout lines are exactly `line`.
fn count(out: &CliOutput, line: &str) -> usize {
    out.stdout.lines().filter(|l| *l == line).count()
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

/// A DRM-free Steam title in the default library, as an install leaves it: its exe and its acf.
fn steam_install(data: &Path, appid: u32, installdir: &str, exe: &str) {
    let steamapps = wintomac_core::model::default_steamapps(data);
    let root = steamapps.join("common").join(installdir);
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join(exe), pe(&["d3d11.dll"])).expect("write exe");
    let acf = format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{installdir}\"\n\t\
         \"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{installdir}\"\n}}\n"
    );
    std::fs::write(steamapps.join(format!("appmanifest_{appid}.acf")), acf).expect("write acf");
}

/// An M3 root's learned route (`library/.index/steam-<appid>.route`, schema 2).
fn m3_route(data: &Path, appid: u32) {
    let dir = data.join("library").join(".index");
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join(format!("steam-{appid}.route")),
        "schema=2\nneeds_steam_client=true\n",
    )
    .expect("write .route");
}

#[tokio::test]
async fn game_explain_prints_steam_route_once_a_route_is_recorded() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = tmp.path();
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(data)));
    steam_install(data, 4_000_002, "Route Test", "routetest.exe");
    steam_install(data, 4_000_003, "No Route", "noroute.exe");

    // No route: no `steam_route` key at all, and the title plans into its own prefix.
    let out = on(&core, &["game", "explain", "steam:4000002"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(count(&out, "steam_route=true"), 0, "{}", out.stdout);
    assert_eq!(value(&out, "steam_route"), None, "{}", out.stdout);
    let own = value(&out, "prefix").expect("prefix=");
    assert!(own.starts_with("g-route-test-"), "{own}");

    // Recorded: exactly one `steam_route=true`, after `runtime=`, and the Steam prefix.
    m3_route(data, 4_000_002);
    let out = on(&core, &["game", "explain", "steam:4000002"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(count(&out, "steam_route=true"), 1, "{}", out.stdout);
    let keys: Vec<&str> = out
        .stdout
        .lines()
        .take(4)
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    assert_eq!(
        keys,
        ["game", "prefix", "runtime", "steam_route"],
        "{}",
        out.stdout
    );
    let steam = value(&out, "prefix").expect("prefix=");
    assert!(steam.starts_with("steam-local-"), "{steam}");
    assert_eq!(
        value(&out, "runtime.needs_steam_client.layer").as_deref(),
        Some("learned"),
        "{}",
        out.stdout
    );
    let json = on(&core, &["game", "explain", "steam:4000002", "--json"]).await;
    assert!(
        json.stdout.contains("\"steam_route\":true"),
        "{}",
        json.stdout
    );

    // Another title's route is not this one's.
    let out = on(&core, &["game", "explain", "steam:4000003"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(count(&out, "steam_route=true"), 0, "{}", out.stdout);
}
