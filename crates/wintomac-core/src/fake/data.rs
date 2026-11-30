//! FakeCore's script: a small, deterministic world (library, artifacts, prefixes, Steam).
//!
//! Every id here is a constant checked by the `FakeCore` tests, so the `expect`s below can only
//! fire if someone edits a constant into an invalid id (and then the tests fail at once).

use crate::api::*;
use std::collections::BTreeMap;
use wtm_model::{
    ArtifactId, ArtifactKind, ArtifactRef, Bitness, Bytes, CloudPolicy, CpuArch, Digest,
    DriveLetter, DrmKind, GameBuild, GameId, GfxApi, IssueFlag, Layer, Origin, Platform, PrefixId,
    Rating, RejectReason, Rejection, RendererId, SteamClientState, SteamLaunch, SyncMode,
    TemplateId, Tier, slug,
};

/// Sikarugir 11.0_1's archive digest (spikes/INVENTORY.md); its first 8 digits name prefixes.
pub(crate) const SIK_SHA: &str = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e";
pub(crate) const RT8: &str = "67e29fb3";
pub(crate) const SIKARUGIR: &str = "runtime/sikarugir-11.0_1";
/// The Steam account's `<acct8>` in prefix ids (not a real account).
pub(crate) const ACCT8: &str = "5f3c2a10";
pub(crate) const PERSONA: &str = "Fake Player";
pub(crate) const KEYCHAIN_SERVICE: &str = "io.github.dsgallups.wintomac.steam.dev-fakecore";
pub(crate) const STEAM_CLIENT_BUILD: u32 = 1_792_618_285;
/// Where the fake world pretends to live (never touched).
pub(crate) const FAKE_HOME: &str = "/Users/fake";

pub(crate) fn rid(s: &str) -> RendererId {
    RendererId::new(s).expect("FakeCore renderer ids are constants")
}

pub(crate) fn aid(s: &str) -> ArtifactId {
    ArtifactId::new(s).expect("FakeCore artifact ids are constants")
}

pub(crate) fn digest(hex: &str) -> Digest {
    Digest::parse_hex(hex).expect("FakeCore digests are constants")
}

pub(crate) fn flag(s: &str) -> IssueFlag {
    IssueFlag::new(s).expect("FakeCore issue flags are constants")
}

pub(crate) fn template() -> TemplateId {
    TemplateId::new(RT8, 1).expect("FakeCore template id is a constant")
}

pub(crate) fn game_prefix(title: &str) -> PrefixId {
    PrefixId::game(&slug(title), RT8).expect("slug() output is a valid prefix id part")
}

pub(crate) fn steam_prefix() -> PrefixId {
    PrefixId::steam(ACCT8, RT8).expect("FakeCore Steam prefix id is a constant")
}

/// A deterministic local game id (`local:00000000-0000-4000-8000-<n>`).
pub(crate) fn local_id(n: u32) -> GameId {
    GameId::local(&format!("00000000-0000-4000-8000-{n:012x}"))
        .expect("a formatted uuid is a valid local id")
}

/// FNV-1a, for stable fake hashes (`inputs_hash`).
pub(crate) fn fake_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}").repeat(4)
}

/// One game in the fake library.
#[derive(Debug, Clone)]
pub(crate) struct FakeGame {
    pub(crate) id: GameId,
    pub(crate) title: String,
    pub(crate) state: GameState,
    pub(crate) rating: Rating,
    pub(crate) chain: Vec<(RendererId, Layer)>,
    pub(crate) drm: DrmKind,
    pub(crate) api: GfxApi,
    pub(crate) bitness: Bitness,
    pub(crate) engine: Option<String>,
    pub(crate) prefix: PrefixId,
    pub(crate) platforms: Vec<Platform>,
    pub(crate) flags: Vec<IssueFlag>,
    pub(crate) launcher: Option<String>,
    pub(crate) redists: Vec<String>,
    pub(crate) recipe: Option<(String, String)>,
}

impl FakeGame {
    pub(crate) fn summary(&self) -> GameSummary {
        GameSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            state: self.state,
            rating: self.rating,
            renderer: self.chain.first().map(|(r, _)| r.clone()),
            needs_steam_client: self.drm.needs_steam_client(),
            mac_native: self.platforms.contains(&Platform::MacOs),
            linux_only: self.platforms == [Platform::Linux],
            update_available: false,
            // The M4 fields stay unset in the default world (contracts C11): `fake::m4::summary`
            // fills them in the `m4` scenario.
            stale: false,
            anticheat_support: None,
            launcher: None,
            handler: None,
        }
    }

    /// Its files are on disk (a game that needs attention is installed too).
    pub(crate) fn installed(&self) -> bool {
        matches!(
            self.state,
            GameState::Installed | GameState::Running | GameState::NeedsAttention
        )
    }

    pub(crate) fn scan(&self, manifest_only: bool) -> ScanView {
        ScanView {
            game: self.id.clone(),
            api: Some(self.api),
            bitness: Some(self.bitness),
            engine: self.engine.clone(),
            drm: self.drm.clone(),
            anticheat: None,
            launcher: self.launcher.clone(),
            redists: self.redists.clone(),
            manifest_only,
        }
    }

    pub(crate) fn cloud(&self) -> Option<CloudPolicy> {
        self.id.steam_appid().map(|_| {
            if self.drm.needs_steam_client() {
                CloudPolicy::ViaApi
            } else {
                CloudPolicy::NotSynced
            }
        })
    }

    /// The effective values with their layers ("Why?").
    pub(crate) fn explained(&self) -> Vec<ExplainedValue> {
        let chain_layer = self.chain.first().map_or(Layer::Global, |(_, l)| l.clone());
        let chain_origin = match &chain_layer {
            Layer::Recipe { id, .. } => Origin::new(format!("recipes/steam/{id}.toml"), "graphics"),
            Layer::User => Origin::new("config.toml", "games.overrides.chain"),
            // `m4`'s learned winner (the product's `learned#<api>`).
            Layer::Learned => Origin::new("learned", self.api.as_str()),
            _ => Origin::new("catalog/selection.toml", self.api.as_str()),
        };
        let mut v = vec![
            ExplainedValue {
                key: "graphics.chain".into(),
                value: self
                    .chain
                    .iter()
                    .map(|(r, _)| r.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
                layer: chain_layer,
                origin: chain_origin,
            },
            ExplainedValue {
                key: "runtime.id".into(),
                value: SIKARUGIR.into(),
                layer: Layer::Global,
                origin: Origin::new("catalog/runtimes.toml", "runtime.onboarding"),
            },
            ExplainedValue {
                key: "runtime.sync".into(),
                value: "msync".into(),
                layer: Layer::Lane,
                origin: Origin::new("catalog/runtimes.toml", "runtime.caps.msync"),
            },
        ];
        if let Some(engine) = &self.engine {
            v.push(ExplainedValue {
                key: "runtime.retina".into(),
                value: "true".into(),
                layer: Layer::Engine(engine.clone()),
                origin: Origin::new(format!("recipes/engines/{engine}.toml"), "runtime.retina"),
            });
        }
        if let Some((id, rev)) = &self.recipe {
            v.push(ExplainedValue {
                key: "steam.launch".into(),
                value: "direct".into(),
                layer: Layer::Recipe {
                    id: id.clone(),
                    rev: rev.clone(),
                },
                origin: Origin::new(format!("recipes/steam/{id}.toml"), "steam.launch"),
            });
        }
        v
    }

    pub(crate) fn rejections(&self) -> Vec<Rejection> {
        if self.api == GfxApi::D3d11 {
            vec![Rejection {
                renderer: rid("d3dmetal"),
                reason: RejectReason::NotImported,
            }]
        } else {
            Vec::new()
        }
    }
}

fn layer_recipe(id: &str, rev: &str) -> Layer {
    Layer::Recipe {
        id: id.into(),
        rev: rev.into(),
    }
}

fn chain(ids: &[&str], layer: &Layer) -> Vec<(RendererId, Layer)> {
    ids.iter().map(|r| (rid(r), layer.clone())).collect()
}

/// The fake library: three real free titles from research 05 (by appid), two clearly fake ones
/// for the Linux-only and launcher filters, and one local test program.
pub(crate) fn games() -> Vec<FakeGame> {
    let shelter_recipe = layer_recipe("588430", "3");
    vec![
        FakeGame {
            id: GameId::steam(588_430),
            title: "Fallout Shelter".into(),
            state: GameState::Installed,
            rating: Rating::Gold,
            chain: chain(
                &["dxmt-0.80", "dxvk-macos-1.10.3", "wined3d-vk"],
                &shelter_recipe,
            ),
            drm: DrmKind::Steamworks,
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            engine: Some("unity".into()),
            prefix: steam_prefix(),
            platforms: vec![Platform::Windows],
            flags: Vec::new(),
            launcher: None,
            redists: vec!["vcredist-2015-x64".into()],
            recipe: Some(("588430".into(), "3".into())),
        },
        FakeGame {
            id: GameId::steam(356_670),
            title: "Spooky's Jump Scare Mansion".into(),
            state: GameState::NotInstalled,
            rating: Rating::Silver,
            chain: chain(&["wined3d-vk", "wined3d-gl"], &Layer::Global),
            drm: DrmKind::None,
            api: GfxApi::D3d8,
            bitness: Bitness::X86,
            engine: Some("gamemaker".into()),
            prefix: game_prefix("Spooky's Jump Scare Mansion"),
            platforms: vec![Platform::Windows],
            flags: Vec::new(),
            launcher: None,
            redists: Vec::new(),
            recipe: None,
        },
        FakeGame {
            id: GameId::steam(967_460),
            title: "Red Eclipse 2".into(),
            state: GameState::Installed,
            rating: Rating::Platinum,
            chain: chain(&["winemetalgl-3.9.0", "wined3d-gl"], &Layer::Global),
            drm: DrmKind::None,
            api: GfxApi::OpenGl,
            bitness: Bitness::X64,
            engine: Some("tesseract".into()),
            prefix: game_prefix("Red Eclipse 2"),
            platforms: vec![Platform::Windows, Platform::Linux],
            flags: Vec::new(),
            launcher: None,
            redists: Vec::new(),
            recipe: None,
        },
        FakeGame {
            id: GameId::steam(3_000_001),
            title: "Fake Linux-only Game".into(),
            state: GameState::NotInstalled,
            rating: Rating::Untested,
            chain: Vec::new(),
            drm: DrmKind::None,
            api: GfxApi::Vulkan,
            bitness: Bitness::X64,
            engine: None,
            prefix: game_prefix("Fake Linux-only Game"),
            platforms: vec![Platform::Linux],
            flags: Vec::new(),
            launcher: None,
            redists: Vec::new(),
            recipe: None,
        },
        FakeGame {
            id: GameId::steam(3_000_002),
            title: "Fake Launcher Game".into(),
            state: GameState::NeedsAttention,
            rating: Rating::Bronze,
            chain: chain(&["dxmt-0.80"], &Layer::Global),
            drm: DrmKind::ThirdPartyLauncher("ea-app".into()),
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            engine: None,
            prefix: game_prefix("Fake Launcher Game"),
            platforms: vec![Platform::Windows],
            flags: vec![flag("needs-launcher:ea-app")],
            launcher: Some("ea-app".into()),
            redists: Vec::new(),
            recipe: None,
        },
        FakeGame {
            id: local_id(1),
            title: "hello64".into(),
            state: GameState::Installed,
            rating: Rating::Untested,
            chain: chain(&["dxmt-0.80"], &Layer::Global),
            drm: DrmKind::None,
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            engine: None,
            prefix: game_prefix("hello64"),
            platforms: vec![Platform::Windows],
            flags: Vec::new(),
            launcher: None,
            redists: Vec::new(),
            recipe: None,
        },
    ]
}

/// The game builds `/game/[id]` lists.
pub(crate) fn builds(g: &FakeGame) -> Vec<GameBuild> {
    g.platforms
        .iter()
        .map(|p| GameBuild {
            platform: *p,
            arches: vec![match g.bitness {
                Bitness::X64 => CpuArch::X86_64,
                Bitness::X86 => CpuArch::X86,
            }],
            drm: g.drm.clone(),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn artifact(
    id: &str,
    kind: ArtifactKind,
    version: &str,
    state: ArtifactState,
    sha: Option<&str>,
    size: u64,
    licence: &str,
    tier: Option<Tier>,
    onboarding: bool,
) -> ArtifactView {
    ArtifactView {
        id: aid(id),
        kind,
        version: version.into(),
        state,
        sha256: sha.map(digest),
        size: Some(Bytes(size)),
        licence: licence.into(),
        redistributable: true,
        tier,
        onboarding,
        referents: 0,
    }
}

/// The fake engines (sizes and digests from the WP-0.2 fixture catalog / INVENTORY).
pub(crate) fn artifacts() -> Vec<ArtifactView> {
    use ArtifactKind::{Component, Renderer, Runtime};
    use ArtifactState::{Available, Installed};
    let mut v = vec![
        artifact(
            SIKARUGIR,
            Runtime,
            "11.0_1",
            Installed,
            Some(SIK_SHA),
            167_322_744,
            "LGPL-2.1-or-later",
            None,
            true,
        ),
        artifact(
            "runtime/gcenx-wine-devel-11.21",
            Runtime,
            "11.21",
            Available,
            Some("9909b486657e10ab66c7279371ae1f990345b596b3b1b3a0cf21f28af24fa0ce"),
            225_612_636,
            "LGPL-2.1-or-later",
            None,
            false,
        ),
        artifact(
            "renderer/dxmt-0.80",
            Renderer,
            "0.80",
            Installed,
            Some("8f260e36b5739e68f3bad613381441385c4dc7b85b78ba8de653d5a6a264529d"),
            18_681_669,
            "MIT",
            Some(Tier::Stable),
            true,
        ),
        artifact(
            "renderer/dxvk-macos-1.10.3-20230507",
            Renderer,
            "1.10.3-20230507",
            Installed,
            Some("f67d99d0a8eeedd7d406b283a3df9f939b5965acb00efcb33d0c6235c195a516"),
            7_077_450,
            "Zlib",
            Some(Tier::Stable),
            true,
        ),
        artifact(
            "renderer/moltenvk-1.4.2",
            Renderer,
            "1.4.2",
            Installed,
            Some("f95765a6229cb7b915990a2890ce12ebe36a730b021545d3d52ae69ce4c4024e"),
            59_563_008,
            "Apache-2.0",
            Some(Tier::Stable),
            true,
        ),
        artifact(
            "renderer/winemetalgl-3.9.0",
            Renderer,
            "3.9.0",
            Installed,
            Some("1c17a7f412977250e22c2c36a003809350dee66be33679213a3cee1847d72513"),
            9_345_471,
            "MIT",
            Some(Tier::Stable),
            true,
        ),
        artifact(
            "renderer/vkd3d-proton-macos-4.8-x86_64",
            Renderer,
            "4.8",
            ArtifactState::UserFetched,
            Some("f4370bbb5017c65e3a9df8717725ee3d6a6b43afd32a8ab300bd34388713d3b2"),
            3_378_247,
            "LGPL-2.1-or-later",
            Some(Tier::Experimental),
            false,
        ),
        artifact(
            "component/steamsetup-20240520",
            Component,
            "20240520",
            Installed,
            Some("7d3654531c32d941b8cae81c4137fc542172bfa9635f169cb392f245a0a12bcb"),
            2_380_800,
            "Valve (redistribution not permitted)",
            None,
            true,
        ),
        artifact(
            "component/depotdownloader-3.4.0",
            Component,
            "3.4.0",
            Available,
            Some("60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5"),
            32_245_964,
            "GPL-2.0-only",
            None,
            false,
        ),
    ];
    // Sikarugir backs the template and three prefixes.
    if let Some(sik) = v.iter_mut().find(|a| a.id.as_str() == SIKARUGIR) {
        sik.referents = 4;
    }
    // Valve's SteamSetup may not be redistributed (it is fetched from Valve, §8.6).
    if let Some(steam) = v
        .iter_mut()
        .find(|a| a.id.as_str() == "component/steamsetup-20240520")
    {
        steam.redistributable = false;
    }
    v
}

/// The `ArtifactRef` of an artifact view (fake digest when the catalog has none).
pub(crate) fn artifact_ref(a: &ArtifactView) -> ArtifactRef {
    ArtifactRef {
        id: a.id.clone(),
        version: a.version.clone(),
        sha256: a.sha256.unwrap_or(Digest([0; 32])),
    }
}

pub(crate) fn prefixes() -> Vec<PrefixView> {
    let sik = aid(SIKARUGIR);
    let mut v = vec![
        PrefixView {
            id: template().prefix_id(),
            role: PrefixRoleView::Template,
            game: None,
            runtime: sik.clone(),
            template: None,
            sync: SyncMode::Msync,
            size: Bytes::from_mib(612),
        },
        PrefixView {
            id: steam_prefix(),
            role: PrefixRoleView::Steam,
            game: None,
            runtime: sik.clone(),
            template: Some(template()),
            sync: SyncMode::Msync,
            size: Bytes::from_mib(1_830),
        },
    ];
    for (title, game) in [
        ("Red Eclipse 2", GameId::steam(967_460)),
        ("hello64", local_id(1)),
    ] {
        v.push(PrefixView {
            id: game_prefix(title),
            role: PrefixRoleView::Game,
            game: Some(game),
            runtime: sik.clone(),
            template: Some(template()),
            sync: SyncMode::Msync,
            size: Bytes::from_mib(41),
        });
    }
    v
}

pub(crate) fn snapshots() -> BTreeMap<PrefixId, Vec<SnapshotView>> {
    let mut m = BTreeMap::new();
    m.insert(
        game_prefix("Red Eclipse 2"),
        vec![
            SnapshotView {
                id: "20261101T120000Z".into(),
                created: "2026-11-01T12:00:00Z".into(),
                size: Bytes::from_mib(3),
                last_good: false,
            },
            SnapshotView {
                id: "last-good".into(),
                created: "2026-11-01T18:30:00Z".into(),
                size: Bytes::from_mib(1),
                last_good: true,
            },
        ],
    );
    m
}

pub(crate) fn library_folder(
    id: &str,
    display: &str,
    drive: DriveLetter,
    apps: u32,
) -> LibraryFolderView {
    LibraryFolderView {
        id: id.into(),
        display: display.into(),
        path: PathRef(format!("fake:library-folder/{id}")),
        drive,
        connected: true,
        apps,
        free: None,
    }
}

pub(crate) fn steam_client_state() -> SteamClientState {
    SteamClientState::Stopped
}

pub(crate) fn steam_launch(g: &FakeGame) -> Option<SteamLaunch> {
    g.drm.needs_steam_client().then_some(SteamLaunch::Direct)
}

/// Canary cases (spike-02 style ids) with their expectations.
pub(crate) fn canary_cases() -> Vec<(&'static str, &'static str, bool, Expectation)> {
    vec![
        (
            "d3d11tri-x64-dxmt-0.80",
            "dxmt-0.80",
            true,
            Expectation::Pass,
        ),
        (
            "d3d11tri-x64-dxvk-macos-1.10.3",
            "dxvk-macos-1.10.3",
            true,
            Expectation::Pass,
        ),
        (
            "d3d9tri32-x86-wined3d-vk",
            "wined3d-vk",
            true,
            Expectation::Pass,
        ),
        (
            "gltri-x64-winemetalgl-3.9.0",
            "winemetalgl-3.9.0",
            true,
            Expectation::Pass,
        ),
        (
            "d3d12tri32-x86-vkd3d-wine",
            "vkd3d-wine",
            false,
            Expectation::Fail,
        ),
    ]
}

/// What `plan`/`run --exe` pick for a test program (by file name, like the M1 gates).
pub(crate) fn exe_profile(exe: &str) -> (Vec<&'static str>, GfxApi, Bitness) {
    let name = exe.rsplit('/').next().unwrap_or(exe).to_ascii_lowercase();
    if name.contains("d3d9tri32") {
        (vec!["wined3d-vk", "wined3d-gl"], GfxApi::D3d9, Bitness::X86)
    } else if name.contains("gltri") {
        (
            vec!["winemetalgl-3.9.0", "apple-gl"],
            GfxApi::OpenGl,
            Bitness::X64,
        )
    } else if name.contains("d3d12tri32") {
        (vec!["vkd3d-wine"], GfxApi::D3d12, Bitness::X86)
    } else if name.contains("d3d11tri") {
        (
            vec!["dxmt-0.80", "dxvk-macos-1.10.3", "wined3d-vk"],
            GfxApi::D3d11,
            Bitness::X64,
        )
    } else {
        (vec!["dxmt-0.80", "wined3d-vk"], GfxApi::D3d11, Bitness::X64)
    }
}

/// The stdout lines a test program prints (`run --exe` echoes them after its keys).
pub(crate) fn exe_output(exe: &str) -> Vec<String> {
    let name = exe.rsplit('/').next().unwrap_or(exe).to_ascii_lowercase();
    let lines: &[&str] = if name.contains("d3d11tri") {
        &["frames=300", "feature_level=11_1"]
    } else if name.contains("hello") {
        &["hello=world"]
    } else if name.contains("audiotest") {
        &["underruns=0"]
    } else if name.contains("inputtest") {
        &["mouse_dx_sum=0", "xinput_pads_seen=0"]
    } else {
        &[]
    };
    lines.iter().map(|s| (*s).to_owned()).collect()
}
