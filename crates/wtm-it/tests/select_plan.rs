//! `select_`: the planner's choice actually runs (WP-1.3b, ARCHITECTURE §10.2, §11.3). Real Wine
//! on Sikarugir 11.0_1 from `$DEV`'s extracted trees (`DevArtifacts`), windowed test apps for a
//! few seconds, one case at a time under `$DEV/wine.lock`, each followed by `wineserver -k` and
//! the leak sweep (`WineCase`).
//!
//! Each case plans with the real `catalog/`, then starts the planned program with the plan's own
//! environment (built from nothing by `wtm-plan`, composed through `PrefixEnv`) through
//! `DirectWineExec` (the supervisor's `PrefixProcesses` replaces it in WP-1.10). What the test
//! app reports proves which renderer Wine loaded:
//!
//! - `d3d11tri.exe` on DXMT (`WINEDLLPATH_DXMT`) reports `feature_level=11_1`; wined3d would stop
//!   at 9_3 and DXVK at 11_0 [M S02 §8];
//! - `d3d9tri32.exe` on the GL-first default (CCR-0R.2-2) reports wined3d-GL's fake NVIDIA
//!   adapter (vendor `0x10de`), and draws through the frame cap's GL module (R30, WP-3.9):
//!   `+loaddll` shows the native `opengl32` forwarder and the builtin `winemetalgl` loaded,
//!   linked from a read-only copy of the dev tree (PrefixLink targets come from read-only store
//!   trees, §5 rule 10) by `wtm_prefix::reconcile`, offline as at a launch with no server;
//!   forced to `wined3d-vk` at the user layer it reports the real Apple GPU (`0x106b`) through
//!   MoltenVK 1.4.2 (`VK_DRIVER_FILES`) and links nothing.
//!
//! `cargo xtask it -- -E 'test(select_plan)'` (needs `cargo xtask testapps`).
#![cfg(feature = "wine-it")]

use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_it::{CaseError, CaseOptions, WineCase, repo_root, skipped, testapp};
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_testkit::{DevArtifacts, fixtures};

const SIKARUGIR: &str = "runtime/sikarugir-11.0_1";
const RUN_DEADLINE: Duration = Duration::from_secs(90);

fn catalog() -> Catalog {
    let dir = repo_root().join("catalog");
    let rev = std::fs::read_to_string(dir.join("rev.toml"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("rev = "))
                .map(|r| r.trim_matches('"').to_owned())
        })
        .unwrap_or_else(|| fixtures::FIXTURE_REV.to_owned());
    fixtures::catalog_from_dir(&dir, &rev).unwrap()
}

fn host(session: UserSession) -> HostFacts {
    HostFacts {
        macos: MacVersion::new(26, 0, 0),
        macos_build: String::new(),
        rosetta: true,
        cpu: CpuArch::Arm64,
        displays: vec![],
        session,
        signing: SigningIdentity::AdHoc,
    }
}

/// The planner's view of a test app in `testapps/bin`.
fn game(app: &Path, api: GfxApi, bitness: Bitness) -> (GameView, ApiProfile) {
    let name = app.file_name().unwrap().to_str().unwrap();
    let scan = ApiProfile {
        apis: [api].into_iter().collect(),
        bitness: Some(bitness),
        drm: Some(DrmKind::None),
        ..ApiProfile::default()
    };
    let game = GameView {
        id: GameId::local("5e1ec7ed-0000-4000-8000-000000000001").unwrap(),
        slug: wtm_model::slug(name),
        title: name.into(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: fixtures::path(app.parent().unwrap()),
            entry: EntryPoint {
                exe: RelPath::new(name).unwrap(),
                args: vec![],
                cwd: None,
            },
            fingerprint: BuildFingerprint::default(),
            scan: Some(scan.clone()),
        }),
        drm: DrmKind::None,
        steam_appid: None,
    };
    (game, scan)
}

/// Sets or clears the write bits of every file and directory under `root`.
fn set_writable(root: &Path, on: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let Ok(meta) = std::fs::symlink_metadata(root) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let mode = meta.permissions().mode();
    let mode = if on { mode | 0o200 } else { mode & !0o222 };
    if meta.is_dir() {
        // Writable first so the children can be reached and changed, read-only last.
        if on {
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode));
        }
        if let Ok(rd) = std::fs::read_dir(root) {
            for e in rd.flatten() {
                set_writable(&e.path(), on);
            }
        }
        if !on {
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode));
        }
    } else {
        let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode));
    }
}

/// Points every `PrefixLink` renderer of `installed` at a read-only clone of its dev tree under
/// `store` (the dev trees are writable; a committed store tree is not, and `wtm-prefix` links a
/// builtin-stamped DLL only from a read-only one). Returns the roots it made, for clean-up.
fn read_only_link_trees(c: &Catalog, installed: &mut InstalledSet, store: &Path) -> Vec<PathBuf> {
    let mut made = Vec::new();
    for spec in &c.renderers.renderers {
        let linked = spec
            .strategies
            .iter()
            .any(|r| matches!(r.strategy, InstallStrategy::PrefixLink { .. }));
        let Some(artifact) = &spec.artifact else {
            continue;
        };
        if !linked {
            continue;
        }
        let Some(a) = installed
            .artifacts
            .iter_mut()
            .find(|a| &a.artifact.id == artifact)
        else {
            continue;
        };
        let dst = store.join(a.artifact.id.name());
        if !dst.exists() {
            std::fs::create_dir_all(store).unwrap();
            let st = std::process::Command::new("/bin/cp")
                .arg("-c")
                .arg("-R")
                .arg(a.root.as_path())
                .arg(&dst)
                .status()
                .unwrap();
            assert!(st.success(), "clone {} → {}", a.root, dst.display());
            set_writable(&dst, false);
            made.push(dst.clone());
        }
        a.root = fixtures::path(&dst);
    }
    made
}

/// Plans `app` (with `user_chain` as the user's renderer order, if any), brings the cloned dev
/// template to the plan's `prefix_ops` (`wtm_prefix::reconcile`, offline), runs it with the plan's
/// environment and `+loaddll`, and returns the plan and the program's log.
async fn plan_and_run(
    case_name: &str,
    app: &str,
    api: GfxApi,
    bitness: Bitness,
    user_chain: Option<&str>,
) -> Option<(LaunchPlan, String)> {
    let mut case = match WineCase::start(case_name, CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => {
            skipped(&why);
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let app = match testapp(app) {
        Ok(p) => p,
        Err(CaseError::Skip(why)) => {
            skipped(&why);
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let c = catalog();
    let session = fixtures::current_session().unwrap();
    let dev = DevArtifacts::from_env(c.clone())
        .unwrap()
        .with_lock(case.lock_policy());
    let rt = dev
        .installed_runtime(&ArtifactId::new(SIKARUGIR).unwrap())
        .unwrap();
    let template = dev.cached_template(&rt).await.unwrap();
    let mut prefix = dev
        .clone_prefix(&template, &rt, &case.dir().join("prefixes"), "select")
        .unwrap();
    case.wine_prefix(&prefix, &rt, &session);
    let mut installed = dev.installed_set();
    let trees = read_only_link_trees(&c, &mut installed, &case.dir().join("store"));

    let (game, scan) = game(&app, api, bitness);
    let mut config = EffectiveConfig::builtin_defaults();
    config.launch = Effective::new(
        LaunchArgs {
            args: vec!["--frames".into(), "120".into()],
            ..LaunchArgs::default()
        },
        Layer::User,
        Origin::new("test", "launch.args"),
    );
    if let Some(r) = user_chain {
        config.graphics.chains.insert(
            api,
            Effective::new(
                vec![RendererId::new(r).unwrap()],
                Layer::User,
                Origin::new("test", "graphics"),
            ),
        );
    }
    let inputs = PlanInputs {
        kind: SessionKind::Game,
        game: Some(game),
        scan: Some(scan),
        config,
        catalog: c.view().unwrap(),
        installed,
        prefix: Some(prefix.clone()),
        steam: None,
        template_report: None,
        host: host(session.clone()),
        learned: None,
        cursor: FallbackCursor::default(),
        shim: None,
        // `+loaddll`: which `opengl32` wined3d-GL loaded (R30).
        options: LaunchOptions {
            diagnostics: true,
            loaddll: true,
            bench_hud_log: false,
            frame_stats: false,
        },
        learned_ran: vec![],
    };
    let plan = wtm_plan::plan(&inputs).unwrap();
    assert!(
        plan.prefix_ops
            .iter()
            .all(|o| matches!(o, PrefixOp::Drive { .. } | PrefixOp::Link(_))),
        "only the GL module's links and the drive: {:?}",
        plan.prefix_ops
    );
    let home = PathBuf::from(session.home.as_str());
    let owner = wtm_prefix::create::Owner {
        user: &session.user,
        home: &home,
    };
    wtm_prefix::reconcile::reconcile(&mut prefix, &plan.prefix_ops, &owner, None)
        .await
        .unwrap();
    eprintln!(
        "{case_name}: {} with {}",
        plan.program.exe,
        plan.chosen_choice().map_or("-", |c| c.renderer.as_str())
    );

    let exec = case.direct_exec(rt.clone(), session);
    let handle = exec.register(prefix.clone()).unwrap();
    let tool = WineTool::Exe {
        program: plan.program.exe.clone(),
        args: plan.program.args.clone(),
    };
    let out = exec
        .run_tool_with_env(&handle, tool, RUN_DEADLINE, &plan.env)
        .await
        .unwrap();
    let log = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
    let drained = exec.drain().await.unwrap();
    assert!(drained.is_clean(), "{drained}");
    for t in &trees {
        set_writable(t, true);
    }
    case.finish().unwrap();
    assert!(!out.timed_out, "{case_name} hit its deadline: {log}");
    Some((plan, log))
}

fn kv<'a>(log: &'a str, key: &str) -> Option<&'a str> {
    log.lines()
        .find_map(|l| l.trim().strip_prefix(&format!("{key}=")))
}

#[tokio::test]
async fn select_plan_d3d11tri_runs_on_dxmt() {
    let Some((plan, log)) = plan_and_run(
        "select_plan_d3d11tri",
        "d3d11tri.exe",
        GfxApi::D3d11,
        Bitness::X64,
        None,
    )
    .await
    else {
        return;
    };
    assert_eq!(plan.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert!(
        plan.env
            .get("WINEDLLPATH_DXMT")
            .unwrap()
            .ends_with("/v0.80")
    );
    assert_eq!(
        kv(&log, "feature_level"),
        Some("11_1"),
        "DXMT's FL 11_1:\n{log}"
    );
    assert!(log.contains("PASS"), "{log}");
}

#[tokio::test]
async fn select_plan_d3d9tri32_is_gl_first() {
    let Some((plan, log)) = plan_and_run(
        "select_plan_d3d9tri32_gl",
        "d3d9tri32.exe",
        GfxApi::D3d9,
        Bitness::X86,
        None,
    )
    .await
    else {
        return;
    };
    assert_eq!(
        plan.chosen_choice().unwrap().renderer.as_str(),
        "wined3d-gl"
    );
    assert_eq!(plan.env.get("WINE_D3D_CONFIG"), Some("renderer=gl"));
    assert_eq!(
        kv(&log, "adapter_vendor_id"),
        Some("0x10de"),
        "wined3d-GL's adapter:\n{log}"
    );
    assert!(log.contains("PASS"), "{log}");
    // R30: wined3d-GL drew through WineMetalGL's Metal-paced opengl32 (WP-3.9).
    assert_eq!(
        plan.prefix_ops
            .iter()
            .filter(|o| matches!(o, PrefixOp::Link(_)))
            .count(),
        4
    );
    // `trace:loaddll:build_module Loaded L"C:\\windows\\system32\\opengl32.dll" at …: native`
    // (a 32-bit process under new WoW64 names its `syswow64` files by the `system32` path).
    let loaded = |dll: &str, how: &str| {
        log.lines().any(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("loaddll")
                && l.contains(&format!("\\{dll}.dll\""))
                && l.trim_end().ends_with(how)
        })
    };
    assert!(
        loaded("opengl32", "native"),
        "the native opengl32 forwarder:\n{log}"
    );
    assert!(loaded("winemetalgl", "builtin"), "winemetalgl:\n{log}");
}

#[tokio::test]
async fn select_plan_d3d9tri32_user_forces_wined3d_vk() {
    let Some((plan, log)) = plan_and_run(
        "select_plan_d3d9tri32_vk",
        "d3d9tri32.exe",
        GfxApi::D3d9,
        Bitness::X86,
        Some("wined3d-vk"),
    )
    .await
    else {
        return;
    };
    let head = plan.chosen_choice().unwrap();
    assert_eq!(head.renderer.as_str(), "wined3d-vk");
    assert_eq!(head.why, Layer::User);
    assert!(
        plan.env
            .get("VK_DRIVER_FILES")
            .unwrap()
            .ends_with("MoltenVK_icd.json")
    );
    assert_eq!(
        kv(&log, "adapter_vendor_id"),
        Some("0x106b"),
        "the real GPU through MoltenVK:\n{log}"
    );
}
