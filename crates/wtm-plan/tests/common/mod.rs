//! Planner fixtures over the real `catalog/` (the selection table under test is the one the
//! product compiles in). Every artifact sits at its canonical store root under `DATA`
//! (`artifacts/<kind>/<name>-<sha8>`, ARCHITECTURE §5).
#![allow(dead_code)] // each test binary uses a different subset

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_testkit::fixtures;

pub const DATA: &str = "/Users/test/Library/Application Support/jmac";
pub const SIKARUGIR: &str = "runtime/sikarugir-11.0_1";
pub const GCENX: &str = "runtime/gcenx-wine-devel-11.21";
pub const DAPPERMINT: &str = "runtime/dappermint-winecx-gptk-4.8.1";

pub fn catalog() -> Catalog {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog");
    let rev_text = std::fs::read_to_string(dir.join("rev.toml")).unwrap();
    let rev = rev_text
        .lines()
        .find_map(|l| l.strip_prefix("rev = "))
        .unwrap()
        .trim_matches('"')
        .to_owned();
    let c = fixtures::catalog_from_dir(&dir, &rev).unwrap();
    assert!(c.validate().is_empty(), "{:?}", c.validate());
    c
}

pub fn data() -> PathBuf {
    PathBuf::from(DATA)
}

pub fn path(p: impl AsRef<Path>) -> UnixPath {
    UnixPath::new(p.as_ref()).unwrap()
}

pub fn root_of(r: &ArtifactRef) -> PathBuf {
    fixtures::artifact_root(&data(), r)
}

pub fn rid(s: &str) -> RendererId {
    RendererId::new(s).unwrap()
}

/// Every catalog runtime and every renderer archive except the user-fetched ones (as after
/// "Install the game engine" plus dappermint).
pub fn installed(c: &Catalog) -> InstalledSet {
    let runtimes = c
        .runtime_specs()
        .iter()
        .map(|s| {
            fixtures::installed_runtime(c, s.artifact.id.as_str(), &|r| Some(root_of(r))).unwrap()
        })
        .collect();
    let artifacts = c
        .renderers
        .artifacts
        .iter()
        .filter(|a| !a.provenance.user_fetched)
        .map(|a| InstalledArtifact {
            artifact: a.artifact_ref(),
            kind: a.id.kind(),
            root: path(root_of(&a.artifact_ref())),
        })
        .collect();
    InstalledSet {
        runtimes,
        artifacts,
    }
}

/// Adds the user-fetched (experimental) archives too.
pub fn install_user_fetched(c: &Catalog, set: &mut InstalledSet) {
    for a in c
        .renderers
        .artifacts
        .iter()
        .filter(|a| a.provenance.user_fetched)
    {
        set.artifacts.push(InstalledArtifact {
            artifact: a.artifact_ref(),
            kind: a.id.kind(),
            root: path(root_of(&a.artifact_ref())),
        });
    }
}

/// A GPTK import (§8.4) at `artifacts/imported/d3dmetal/3.0-<sha8>`.
pub fn import_d3dmetal(set: &mut InstalledSet) {
    let r = ArtifactRef {
        id: ArtifactId::new("imported/d3dmetal-3.0").unwrap(),
        version: "3.0".into(),
        sha256: Digest([0xd3; 32]),
    };
    set.artifacts.push(InstalledArtifact {
        root: path(format!("{DATA}/artifacts/imported/d3dmetal/3.0-d3d3d3d3")),
        kind: ArtifactKind::Imported,
        artifact: r,
    });
}

pub fn runtime_ref(c: &Catalog, id: &str) -> ArtifactRef {
    c.artifact_ref(&ArtifactId::new(id).unwrap()).unwrap()
}

pub fn host(macos: (u16, u16)) -> HostFacts {
    HostFacts {
        macos: MacVersion::new(macos.0, macos.1, 0),
        macos_build: "25G1009".into(),
        rosetta: true,
        cpu: CpuArch::Arm64,
        displays: vec![],
        session: fixtures::test_session(Path::new("/Users/test")),
        signing: SigningIdentity::AdHoc,
    }
}

pub fn scan(apis: &[GfxApi], bitness: Bitness) -> ApiProfile {
    ApiProfile {
        apis: apis.iter().copied().collect::<BTreeSet<_>>(),
        bitness: Some(bitness),
        ..ApiProfile::default()
    }
}

/// A DRM-free local game `app.exe` installed in `/Games/<slug>`.
pub fn game(slug: &str) -> GameView {
    GameView {
        id: GameId::local("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap(),
        slug: slug.into(),
        title: slug.into(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: path(format!("/Games/{slug}")),
            entry: EntryPoint {
                exe: RelPath::new("app.exe").unwrap(),
                args: vec![],
                cwd: None,
            },
            fingerprint: BuildFingerprint::default(),
            scan: None,
        }),
        drm: DrmKind::None,
        steam_appid: None,
    }
}

/// A game prefix `g-<slug>-<rt8>` bound to `runtime`, as `prefix create` makes it: scoped, `d:`
/// → the game's install root.
pub fn game_prefix(c: &Catalog, runtime: &str, game: &GameView, sync: SyncMode) -> InstalledPrefix {
    let rt = runtime_ref(c, runtime);
    let id = PrefixId::game(&game.slug, &rt.sha8()).unwrap();
    let mut map = vec![];
    if let Some(i) = &game.install {
        map.push(DriveMap {
            letter: DriveLetter::D,
            target: i.root.clone(),
        });
    }
    InstalledPrefix::at(
        PrefixMeta {
            schema: PrefixMeta::SCHEMA,
            id: id.clone(),
            role: PrefixRole::Game {
                game: game.id.clone(),
            },
            runtime: rt.clone(),
            sync,
            template: TemplateId::for_runtime(&rt, 1),
            drives: DrivePolicy::Scoped { map },
            user_dirs: UserDirPolicy::RealDirs,
            overlay: OverlayManifest::default(),
            applied: AppliedState::default(),
            runtime_path_at_fixup: path(root_of(&rt)),
            profile_rev: 1,
        },
        path(format!("{DATA}/prefixes/{id}")),
    )
}

/// Inputs for a DRM-free game rendering `apis` at `bitness`, on Sikarugir (its prefix already
/// exists), macOS 15.6, with the compiled-in default config.
pub fn inputs(apis: &[GfxApi], bitness: Bitness) -> PlanInputs {
    inputs_on(apis, bitness, SIKARUGIR)
}

pub fn inputs_on(apis: &[GfxApi], bitness: Bitness, runtime: &str) -> PlanInputs {
    let c = catalog();
    let g = game("app");
    let caps_msync = c
        .runtime_specs()
        .iter()
        .find(|r| r.artifact.id.as_str() == runtime)
        .unwrap()
        .caps
        .msync;
    let sync = if caps_msync {
        SyncMode::Msync
    } else {
        SyncMode::Server
    };
    let prefix = game_prefix(&c, runtime, &g, sync);
    PlanInputs {
        kind: SessionKind::Game,
        game: Some(g),
        scan: Some(scan(apis, bitness)),
        config: EffectiveConfig::builtin_defaults(),
        catalog: c.view().unwrap(),
        installed: installed(&c),
        prefix: Some(prefix),
        steam: None,
        template_report: None,
        host: host((15, 6)),
        learned: None,
        cursor: FallbackCursor::default(),
        shim: None,
        options: LaunchOptions::default(),
        learned_ran: vec![],
    }
}

pub fn chain_ids(p: &LaunchPlan) -> Vec<&str> {
    p.chain.iter().map(|c| c.renderer.as_str()).collect()
}

pub fn rejected(p: &LaunchPlan) -> Vec<(String, String)> {
    p.rejected
        .iter()
        .map(|r| (r.renderer.to_string(), r.reason.key().to_owned()))
        .collect()
}

pub fn recipe_layer() -> Layer {
    Layer::Recipe {
        id: "app".into(),
        rev: "3".into(),
    }
}

pub fn eff<T>(value: T, layer: Layer, key: &str) -> Effective<T> {
    Effective::new(value, layer, Origin::new("test.toml", key))
}

/// A compact, stable rendering of a plan for snapshots (paths shortened to `$DATA`).
pub fn render(p: &LaunchPlan) -> String {
    let short = |s: &str| s.replace(DATA, "$DATA");
    let mut out = vec![
        format!("runtime={} sync={}", p.runtime.id, p.sync.key()),
        format!(
            "launch_model={} program={} args={:?}",
            p.launch_model.key(),
            p.program.exe,
            p.program.args
        ),
    ];
    for (i, c) in p.chain.iter().enumerate() {
        let strategy = match &c.strategy {
            InstallStrategy::EnvPrepend { var, dir } => {
                format!("env-prepend {} {dir}", var.env_key())
            }
            InstallStrategy::AddOnlyPath { dir } => format!("add-only-path {dir}"),
            InstallStrategy::PrefixLink { links, overrides } => format!(
                "prefix-link {} links, {}",
                links.len(),
                overrides.to_wine_string()
            ),
            InstallStrategy::RuntimeClone { .. } => "runtime-clone".into(),
            InstallStrategy::EnvOnly {} => "env-only".into(),
        };
        out.push(format!(
            "chain[{i}]={} why={} driver={} switch={:?} {}{}",
            c.renderer,
            c.why,
            c.vulkan_driver.as_ref().map_or("-", |d| d.as_str()),
            c.api_switch,
            strategy,
            if usize::from(p.chosen) == i {
                " <- chosen"
            } else {
                ""
            }
        ));
    }
    for r in &p.rejected {
        out.push(format!("rejected {} {}", r.renderer, r.reason.key()));
    }
    for line in p.env.redacted_lines() {
        out.push(format!("env {}", short(&line)));
    }
    for op in &p.prefix_ops {
        out.push(format!("op {}", short(&serde_json::to_string(op).unwrap())));
    }
    out.push(format!(
        "probation={} wine_debug={} qos={:?}",
        p.telemetry.probation,
        p.telemetry.wine_debug.value(),
        p.qos
    ));
    out.join("\n")
}

// --- Steam fixtures (WP-3.9) ---------------------------------------------------------------------

/// The default Steam library folder (`$DATA/steam/library`, §5).
pub fn steam_library() -> UnixPath {
    path(format!("{DATA}/steam/library"))
}

/// A second library folder on an external volume (`T:`, §5 "Library folders").
pub fn external_library() -> UnixPath {
    path("/Volumes/Games/SteamLibrary")
}

/// One letter per library folder (`s:`, `t:`), as [`steam_view`] gives them and a Scoped Steam
/// prefix records them.
pub fn steam_library_drives() -> Vec<DriveMap> {
    vec![
        DriveMap {
            letter: DriveLetter::S,
            target: steam_library(),
        },
        DriveMap {
            letter: DriveLetter::new('t').unwrap(),
            target: external_library(),
        },
    ]
}

/// The Steam prefix's drives under the catalog's `[steam_prefix] drives` (`catalog/steam.toml`:
/// Scoped since 2026-11-08, R20), as the prefix records them once made
/// (`wtm_prefix::drives::steam_policy`): Scoped is the library letters and `y:` → the runtime's
/// `share/wine`, with no `z:`; `Open` is `z:` → `/`. A test whose subject is `Open` passes
/// `DrivePolicy::Open` itself.
pub fn steam_drives(c: &Catalog, runtime: &str) -> DrivePolicy {
    match c.steam.steam_prefix.drives {
        DrivePolicyPref::Open => DrivePolicy::Open,
        DrivePolicyPref::Scoped => {
            let rt = runtime_ref(c, runtime);
            let spec = c
                .runtime_specs()
                .into_iter()
                .find(|s| s.artifact == rt)
                .unwrap();
            let share = root_of(&rt)
                .join(spec.layout.root.as_str())
                .join("share/wine");
            let data = DriveMap {
                letter: DriveLetter::new('y').unwrap(),
                target: path(share),
            };
            DrivePolicy::Scoped {
                map: steam_library_drives().into_iter().chain([data]).collect(),
            }
        }
    }
}

/// v1's Steam prefix `steam-local-<rt8>` on `runtime` (§9.6), with `drives` ([`steam_drives`] for
/// the shipped policy).
pub fn steam_prefix(c: &Catalog, runtime: &str, drives: DrivePolicy) -> InstalledPrefix {
    let rt = runtime_ref(c, runtime);
    let id = PrefixId::steam_local(&rt.sha8()).unwrap();
    InstalledPrefix::at(
        PrefixMeta {
            schema: PrefixMeta::SCHEMA,
            id: id.clone(),
            role: PrefixRole::SteamClient { account: None },
            runtime: rt.clone(),
            sync: SyncMode::Msync,
            template: TemplateId::for_runtime(&rt, 1),
            drives,
            user_dirs: UserDirPolicy::RealDirs,
            overlay: OverlayManifest::default(),
            applied: AppliedState::default(),
            runtime_path_at_fixup: path(root_of(&rt)),
            profile_rev: 1,
        },
        path(format!("{DATA}/prefixes/{id}")),
    )
}

/// v1's Steam prefix on `runtime` with the shipped drive policy ([`steam_drives`]).
pub fn shipped_steam_prefix(c: &Catalog, runtime: &str) -> InstalledPrefix {
    steam_prefix(c, runtime, steam_drives(c, runtime))
}

/// The Steam side of the inputs: the Steam prefix and one letter per library folder (`s:`, `t:`).
pub fn steam_view(prefix: &InstalledPrefix) -> SteamPrefixView {
    SteamPrefixView {
        prefix: prefix.meta.id.clone(),
        client: SteamClientState::Ready,
        library_drives: steam_library_drives(),
    }
}

/// A Steam title installed at `<library>/steamapps/common/<installdir>` with `drm`.
pub fn steam_game(
    appid: u32,
    title: &str,
    library: &UnixPath,
    installdir: &str,
    exe: &str,
    drm: DrmKind,
) -> GameView {
    GameView {
        id: GameId::steam(appid),
        slug: slug(title),
        title: title.into(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: path(format!(
                "{library}/SteamLibrary/steamapps/common/{installdir}"
            )),
            entry: EntryPoint {
                exe: RelPath::new(exe).unwrap(),
                args: vec![],
                cwd: None,
            },
            fingerprint: BuildFingerprint {
                steam_buildid: Some(1_000),
                ..BuildFingerprint::default()
            },
            scan: None,
        }),
        drm,
        steam_appid: Some(appid),
    }
}

/// Inputs for a Steam title rendering D3D11 x64 that is not routed yet (`prefix: None`), with the
/// Steam prefix known (`steam: Some`).
pub fn steam_inputs(game: GameView) -> PlanInputs {
    let c = catalog();
    let sp = shipped_steam_prefix(&c, SIKARUGIR);
    let mut scan = scan(&[GfxApi::D3d11], Bitness::X64);
    scan.drm = Some(game.drm.clone());
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.game = Some(game);
    i.scan = Some(scan);
    i.prefix = None;
    i.steam = Some(steam_view(&sp));
    i
}
