//! Shared fixtures for the wtm-model integration tests: the fixture catalog under
//! `tests/fixtures/catalog/` and a consistent set of installed facts built from it (a test data
//! root, Sikarugir with its Gcenx provider, a DRM-free game prefix, the Appendix A plan).
#![allow(dead_code)]

use std::path::Path;
use wtm_model::catalog::*;
use wtm_model::*;

pub const RT8: &str = "67e29fb3";

pub fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/catalog")
        .join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

pub fn parse<T: serde::de::DeserializeOwned>(name: &str) -> T {
    toml::from_str(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

pub fn catalog() -> Catalog {
    Catalog {
        rev: CatalogRev::new("2026-11-01.1").unwrap(),
        runtimes: parse("runtimes.toml"),
        renderers: parse("renderers.toml"),
        selection: parse("selection.toml"),
        signatures: parse("signatures.toml"),
        steam: parse("steam.toml"),
        components: parse("components.toml"),
        testgames: parse("testgames.toml"),
        macos: parse("macos.toml"),
        launchers: parse("launchers.toml"),
        redists: parse("redists.toml"),
        winetricks: parse("winetricks.toml"),
    }
}

pub fn path(s: &str) -> UnixPath {
    UnixPath::new(s).unwrap()
}

pub fn rel(s: &str) -> RelPath {
    RelPath::new(s).unwrap()
}

/// `$DATA` of these tests (a non-production root).
pub fn data() -> UnixPath {
    path("/Users/test/Library/Application Support/wintomac-dev/home")
}

pub fn artifact_root(r: &ArtifactRef) -> UnixPath {
    let kind = r.id.kind().dir();
    path(&format!(
        "{}/artifacts/{kind}/{}-{}",
        data(),
        r.id.name(),
        r.sha8()
    ))
}

pub fn runtime_spec(id: &str) -> RuntimeSpec {
    catalog()
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str() == id)
        .unwrap()
}

pub fn gcenx() -> InstalledRuntime {
    let spec = runtime_spec("runtime/gcenx-wine-devel-11.21");
    let root = artifact_root(&spec.artifact);
    InstalledRuntime::from_root(spec, root, ResolvedRequirements::default()).unwrap()
}

pub fn sikarugir() -> InstalledRuntime {
    let spec = runtime_spec("runtime/sikarugir-11.0_1");
    let provider = gcenx();
    let requires = ResolvedRequirements(
        spec.requires
            .iter()
            .map(|r| r.resolve(&provider.root))
            .collect(),
    );
    let root = artifact_root(&spec.artifact);
    InstalledRuntime::from_root(spec, root, requires).unwrap()
}

pub fn game_id() -> GameId {
    GameId::local("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap()
}

pub fn prefix_meta(rt: &InstalledRuntime, sync: SyncMode) -> PrefixMeta {
    let id = PrefixId::game("xonotic", &rt.spec.artifact.sha8()).unwrap();
    PrefixMeta {
        schema: PrefixMeta::SCHEMA,
        id,
        role: PrefixRole::Game { game: game_id() },
        runtime: rt.spec.artifact.clone(),
        sync,
        template: TemplateId::for_runtime(&rt.spec.artifact, 1),
        drives: DrivePolicy::Scoped {
            map: vec![DriveMap {
                letter: DriveLetter::D,
                target: path(&format!("{}/library/xonotic", data())),
            }],
        },
        user_dirs: UserDirPolicy::RealDirs,
        overlay: OverlayManifest::default(),
        applied: AppliedState::default(),
        runtime_path_at_fixup: rt.root.clone(),
        profile_rev: 1,
    }
}

pub fn game_prefix() -> InstalledPrefix {
    let rt = sikarugir();
    let meta = prefix_meta(&rt, SyncMode::Msync);
    let dir = path(&format!("{}/prefixes/{}", data(), meta.id));
    InstalledPrefix::at(meta, dir)
}

pub fn session() -> UserSession {
    UserSession {
        home: path("/Users/test"),
        user: "test".into(),
        logname: "test".into(),
        tmpdir: path("/var/folders/xy/T"),
        lang: "en_US.UTF-8".into(),
    }
}

pub fn host() -> HostFacts {
    HostFacts {
        macos: "26.6".parse().unwrap(),
        macos_build: "25G1009".into(),
        rosetta: true,
        cpu: CpuArch::Arm64,
        displays: vec![DisplayInfo {
            id: 1,
            width: 1728,
            height: 1117,
            refresh_milli_hz: 120_000,
            builtin: true,
            pixel_width: 3456,
            pixel_height: 2234,
        }],
        session: session(),
        signing: SigningIdentity::AdHoc,
    }
}

pub fn digest(byte: u8) -> Digest {
    Digest([byte; 32])
}

/// The Appendix A plan (Fallout Shelter, Steamworks, D3D11 x64, Unity), built by hand.
pub fn appendix_a_plan() -> LaunchPlan {
    let rt = sikarugir();
    let steam_prefix = PrefixId::steam("1a2b3c4d", RT8).unwrap();
    let shim = path(&format!("{}/shims/fallout-shelter-{RT8}.app", data()));
    let dxmt = RendererId::new("dxmt-0.80").unwrap();
    let mut env = EnvSet::new();
    let s = EnvSource::Session;
    env.set("HOME", "/Users/test", s.clone()).unwrap();
    env.set("USER", "test", s.clone()).unwrap();
    env.set("LOGNAME", "test", s.clone()).unwrap();
    env.set("TMPDIR", "/var/folders/xy/T", s.clone()).unwrap();
    env.set("LANG", "en_US.UTF-8", s).unwrap();
    let rts = EnvSource::Runtime {
        artifact: rt.spec.artifact.id.clone(),
    };
    env.set(
        "PATH",
        format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", rt.bin_dir()),
        rts.clone(),
    )
    .unwrap();
    env.set(
        "WINEPREFIX",
        format!("{}/prefixes/{steam_prefix}/pfx", data()),
        EnvSource::Prefix {
            prefix: steam_prefix.clone(),
        },
    )
    .unwrap();
    env.set("WINESERVER", rt.wineserver.as_str(), rts.clone())
        .unwrap();
    env.set("WINEDEBUG", "-all", EnvSource::Plan).unwrap();
    env.set(
        "WINEDLLOVERRIDES",
        "winemenubuilder.exe=d;winedbg.exe=d;d3d11,dxgi,d3d10core=b",
        EnvSource::Renderer {
            renderer: dxmt.clone(),
        },
    )
    .unwrap();
    env.set(
        "WINEMSYNC",
        "1",
        EnvSource::Prefix {
            prefix: steam_prefix.clone(),
        },
    )
    .unwrap();
    env.set("SikarugirAppWine11", "1", rts).unwrap();
    env.set(
        "WINEDLLPATH_DXMT",
        format!("{}/artifacts/renderers/dxmt-0.80-8f260e36/v0.80", data()),
        EnvSource::Renderer {
            renderer: dxmt.clone(),
        },
    )
    .unwrap();
    env.set(
        "DYLD_FALLBACK_LIBRARY_PATH",
        rt.requires.0[0].value.clone(),
        EnvSource::Requirement {
            artifact: rt.requires.0[0].artifact.clone(),
        },
    )
    .unwrap();
    env.set(
        "VK_DRIVER_FILES",
        format!(
            "{}/artifacts/renderers/moltenvk-1.4.2-f95765a6/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json",
            data()
        ),
        EnvSource::Renderer { renderer: RendererId::new("moltenvk-1.4.2").unwrap() },
    )
    .unwrap();
    env.set("SteamAppId", "588430", EnvSource::Steam).unwrap();
    env.set("SteamGameId", "588430", EnvSource::Steam).unwrap();

    LaunchPlan {
        plan_version: LaunchPlan::VERSION,
        kind: SessionKind::Game,
        game: Some(GameId::steam(588430)),
        runtime: rt.spec.artifact.clone(),
        translator: Translator::Rosetta2 {},
        prefix: steam_prefix,
        sync: SyncMode::Msync,
        chain: vec![
            RendererChoice {
                renderer: dxmt,
                vulkan_driver: None,
                strategy: InstallStrategy::EnvPrepend {
                    var: CxVar::Dxmt,
                    dir: rel("v0.80"),
                },
                api_switch: vec![],
                why: Layer::Global,
            },
            RendererChoice {
                renderer: RendererId::new("dxvk-macos-1.10.3").unwrap(),
                vulkan_driver: Some(RendererId::new("moltenvk-1.4.2").unwrap()),
                strategy: InstallStrategy::EnvPrepend {
                    var: CxVar::Dxvk,
                    dir: rel("dxvk-macOS-async-v1.10.3-20230507-repack-builtin"),
                },
                api_switch: vec![],
                why: Layer::Global,
            },
        ],
        chosen: 0,
        rejected: vec![Rejection {
            renderer: RendererId::new("d3dmetal").unwrap(),
            reason: RejectReason::NotImported,
        }],
        launch_model: LaunchModel::DirectShim { bundle: shim },
        program: Program {
            exe: DosPath::new("S:\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe")
                .unwrap(),
            args: vec![],
            cwd: Some(path(&format!(
                "{}/steam/library/steamapps/common/Fallout Shelter",
                data()
            ))),
        },
        env,
        prefix_ops: vec![],
        winetricks: vec![],
        deadlines: Deadlines::default(),
        steam: Some(SteamNeeds {
            appid: 588430,
            gate: true,
            launch: SteamLaunch::Direct,
            cloud: CloudPolicy::ViaApi,
        }),
        qos: Qos::UserInteractive,
        telemetry: Telemetry {
            hud: false,
            hud_log: false,
            wine_debug: WineDebug::Quiet,
            probation: false,
        },
        provenance: PlanProvenance {
            catalog_rev: CatalogRev::new("2026-11-01.1").unwrap(),
            recipe_rev: Some("fallout-shelter@1".into()),
            artifact_set_hash: digest(0xa5),
            inputs_hash: digest(0x5a),
        },
    }
}

/// Polls a future to completion on this thread (the fakes in these tests never pend).
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Waker};
    let mut cx = Context::from_waker(Waker::noop());
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}
