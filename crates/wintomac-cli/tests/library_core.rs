//! `game` and `plan` on the product core (WP-1.3b), through the CLI's own entry point: the frozen
//! keys of `docs/design/interfaces/cli.md` ("game", "plan", chain/value/rejection keys), read the
//! way MILESTONES' gates read them. The programs are synthetic PE files in a scratch directory,
//! so the test needs neither mingw nor Wine.

use std::path::Path;
use std::sync::Arc;
use wintomac_cli::output::Val;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(core: Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    let out = run_args(argv, core, RunOptions::default()).await;
    let problems = out.report.problems();
    assert!(problems.is_empty(), "{problems:?}\n{}", out.stdout);
    out
}

fn value(out: &CliOutput, key: &str) -> Option<String> {
    out.stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

/// A minimal PE image whose strings name `dlls` (what the test apps carry).
fn pe(machine: u16, dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&machine.to_le_bytes());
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

fn write_exe(dir: &Path, name: &str, machine: u16, dlls: &[&str]) -> String {
    let p = dir.join(name);
    std::fs::write(&p, pe(machine, dlls)).unwrap();
    p.to_str().unwrap().to_owned()
}

fn core(data: &Path) -> Arc<dyn CoreApi> {
    Arc::new(Core::new(CoreConfig::at(data)))
}

/// The WP-1.3b accept lines, on the product core: `chain[0]` per test app.
#[tokio::test]
async fn plan_exe_gate_keys() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let core = core(data.path());
    for (name, machine, dlls, head) in [
        ("d3d11tri.exe", 0x8664, &["d3d11.dll"][..], "dxmt-0.80"),
        ("d3d9tri32.exe", 0x014c, &["d3d9.dll"][..], "wined3d-gl"),
        (
            "gltri.exe",
            0x8664,
            &["OPENGL32.dll"][..],
            "winemetalgl-3.9.0",
        ),
        (
            "d3d12tri32.exe",
            0x014c,
            &["d3d12.dll", "dxgi.dll"][..],
            "vkd3d-wine",
        ),
    ] {
        let exe = write_exe(apps.path(), name, machine, dlls);
        let out = on(core.clone(), &["plan", "--exe", &exe]).await;
        assert_eq!(out.code, 0, "{name}: {}{}", out.stdout, out.stderr);
        assert_eq!(value(&out, "chain[0]").as_deref(), Some(head), "{name}");
        assert_eq!(value(&out, "chain[0].layer").as_deref(), Some("global"));
        assert_eq!(value(&out, "exe").as_deref(), Some(exe.as_str()));
        assert_eq!(
            value(&out, "runtime").as_deref(),
            Some("runtime/sikarugir-11.0_1")
        );
        assert_eq!(value(&out, "lane").as_deref(), Some("cx"));
        assert_eq!(value(&out, "sync").as_deref(), Some("msync"));
        assert_eq!(value(&out, "launch_model").as_deref(), Some("direct-shim"));
        assert_eq!(value(&out, "runtime.sync.layer").as_deref(), Some("global"));
        assert_eq!(value(&out, "inputs_hash").map(|h| h.len()), Some(64));
        // `--json` carries the same keys.
        let json = on(core.clone(), &["plan", "--exe", &exe, "--json"]).await;
        let v: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(v["chain[0]"], head);
    }
    let d3d9 = write_exe(apps.path(), "d3d9tri32.exe", 0x014c, &["d3d9.dll"]);
    let out = on(core.clone(), &["plan", "--exe", &d3d9]).await;
    assert_eq!(value(&out, "chain[1]").as_deref(), Some("wined3d-vk"));
    assert_eq!(
        value(&out, "chain[1].vulkan_driver").as_deref(),
        Some("moltenvk-1.4.2")
    );
    let d3d11 = write_exe(apps.path(), "d3d11tri.exe", 0x8664, &["d3d11.dll"]);
    let out = on(core.clone(), &["plan", "--exe", &d3d11]).await;
    assert_eq!(
        value(&out, "rejected[0].renderer").as_deref(),
        Some("d3dmetal")
    );
    assert_eq!(
        value(&out, "rejected[0].reason").as_deref(),
        Some("not_imported")
    );
    assert_eq!(
        std::fs::read_dir(data.path()).unwrap().count(),
        0,
        "a preview writes nothing"
    );
}

#[tokio::test]
async fn game_add_list_explain_scan_remove() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let core = core(data.path());
    let exe = write_exe(apps.path(), "gltri.exe", 0x8664, &["opengl32.dll"]);
    let out = on(
        core.clone(),
        &["game", "add", &exe, "--title", "GL Triangle"],
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let id = value(&out, "game").unwrap();
    assert!(id.starts_with("local:"), "{id}");
    assert_eq!(value(&out, "state").as_deref(), Some("installed"));

    let out = on(core.clone(), &["game", "list"]).await;
    assert_eq!(out.report.get("count"), Some(&Val::UInt(1)));
    assert_eq!(
        value(&out, "game[0].renderer").as_deref(),
        Some("winemetalgl-3.9.0")
    );
    assert_eq!(value(&out, "game[0].rating").as_deref(), Some("untested"));

    // `game explain`: `prefix=` and a `layer=` per value (§16.5).
    let out = on(core.clone(), &["game", "explain", &id]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(
        value(&out, "prefix").as_deref(),
        Some("g-gl-triangle-67e29fb3")
    );
    assert_eq!(
        value(&out, "chain[0]").as_deref(),
        Some("winemetalgl-3.9.0")
    );
    assert_eq!(
        value(&out, "graphics.chain.layer").as_deref(),
        Some("global")
    );
    assert_eq!(
        value(&out, "graphics.chain.origin").as_deref(),
        Some("catalog/selection.toml#opengl")
    );
    let layers = out.stdout.lines().filter(|l| l.contains(".layer=")).count();
    assert!(layers >= 10, "{}", out.stdout);

    let out = on(core.clone(), &["game", "scan", &id]).await;
    assert_eq!(value(&out, "api").as_deref(), Some("opengl"));
    assert_eq!(value(&out, "bitness").as_deref(), Some("x64"));
    assert_eq!(value(&out, "drm").as_deref(), Some("none"));
    assert_eq!(value(&out, "redists").as_deref(), Some(""));
    assert_eq!(value(&out, "manifest_only").as_deref(), Some("false"));

    let out = on(core.clone(), &["plan", &id]).await;
    assert_eq!(value(&out, "game").as_deref(), Some(id.as_str()));
    assert_eq!(
        value(&out, "prefix").as_deref(),
        Some("g-gl-triangle-67e29fb3")
    );

    let out = on(core.clone(), &["game", "remove", &id, "--delete-files"]).await;
    assert_eq!(out.code, 1, "picked files are the user's: {}", out.stdout);
    assert_eq!(value(&out, "error").as_deref(), Some("invalid_input"));
    let out = on(core.clone(), &["game", "remove", &id]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "removed").as_deref(), Some("true"));
    assert_eq!(value(&out, "deleted_files").as_deref(), Some("false"));
    let out = on(core.clone(), &["game", "list"]).await;
    assert_eq!(out.report.get("count"), Some(&Val::UInt(0)));
}

#[tokio::test]
async fn unknown_games_and_programs_exit_1() {
    let data = tempfile::tempdir().unwrap();
    let core = core(data.path());
    for args in [
        &["game", "explain", "steam:588430"][..],
        &["game", "scan", "steam:588430"][..],
        &["plan", "steam:588430", "--renderer", "wined3d-vk"][..],
        &["plan", "--exe", "/nonexistent/d3d11tri.exe"][..],
        &["game", "add", "/nonexistent/hello64.exe"][..],
        // WP-4.7 filled `install-from` (M4): a missing installer is `not_found`.
        &["game", "install-from", "/x/setup.exe"][..],
    ] {
        let out = on(core.clone(), args).await;
        assert_eq!(out.code, 1, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            value(&out, "error").as_deref(),
            Some("not_found"),
            "{args:?}"
        );
    }
    // Still stubs owned elsewhere: exit 3.
    for args in [&["game", "warm", "steam:1"][..]] {
        assert_eq!(on(core.clone(), args).await.code, 3, "{args:?}");
    }
}
