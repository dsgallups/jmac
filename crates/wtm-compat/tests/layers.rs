//! Resolution details over small recipe sets written as TOML: variants (and the two-pass
//! renderer rule), origins, keyed merges, the env sugar, `graphics.d3dmetal.esync_hint`,
//! `graphics.dxmt_conf` across layers, the lane/pin pair, and matching by exe.

use wtm_compat::{
    Facts, GameKey, Overlay, RecipeDb, ResolveInputs, Scope, SourceFile, Subject, UserLayer,
    resolve, resolve_explained, tested_row,
};
use wtm_model::{
    ApiProfile, ArtifactId, Bitness, BuildFingerprint, EffectiveConfig, EntryPoint, GameId,
    GameView, Installation, LaneId, Layer, MacVersion, Millis, Origin, Platform, RelPath,
    RendererId, UnixPath,
};

const GLOBAL: &str = r#"
schema = 1
license = "CC0-1.0"
[runtime]
sync = "msync"
[graphics]
dxmt_conf = { "d3d11.preferredMaxFrameRate" = 120, "dxgi.customVendorId" = "10de" }
"#;

const ENGINE: &str = r#"
schema = 1
engine = "unity"
title = "Unity"
license = "CC0-1.0"
rev = 1
[graphics]
api_switch = ["-force-d3d11"]
d3d12 = ["d3dmetal", "dxmt-0.80", "vkd3d-wine"]
"#;

const GAME: &str = r#"
schema = 1
id = "the-game"
title = "The Game"
license = "CC0-1.0"
rev = 3
rating = "gold"

[match]
steam_appids = [4242]
exe = ["TheGame.exe"]

[runtime]
windows_version = "win7"
retina = true

[graphics]
d3d11 = ["dxvk-macos-1.10.3"]
dxr = true
dxmt_conf = { "d3d11.preferredMaxFrameRate" = 60 }
d3dmetal = { esync_hint = false }

[env]
DXVK_ASYNC = "1"
env_unset = ["DXVK_HUD"]

[dll_overrides]
d3dcompiler_47 = "native,builtin"

[launch]
args = ["-screen-fullscreen", "0"]
replace_exe = { "Launcher.exe" = "TheGame.exe" }

[[variant]]
when = { renderer = "dxvk-macos-1.10.3" }
env = { DXVK_HUD = "compiler" }

[[variant]]
when = { bitness = "x86", macos = { min = "26.0" } }
launch = { first_window_timeout_s = 120 }

[[variant]]
when = { export = true }
export = { launch = "spawn" }

[[tested]]
date = 2026-10-30
wintomac = "0.1.0"
wine = "sikarugir-11.0_1"
backend = "dxvk-macos-1.10.3"
macos = "26.6"
hw = "M4 Max"
rating = "gold"
fps_median = 118

[[tested]]
date = "2026-11-01"
wintomac = "0.1.0"
wine = "sikarugir-11.0_1"
backend = "dxvk-macos-1.10.3"
macos = "26.1"
hw = "M4 Max"
rating = "silver"
"#;

fn db() -> RecipeDb {
    RecipeDb::from_sources(
        &[
            SourceFile::bundled("global.toml", GLOBAL),
            SourceFile::bundled("engines/unity.toml", ENGINE),
            SourceFile::bundled("steam/4242.toml", GAME),
        ],
        Scope::Part,
    )
    .unwrap_or_else(|e| panic!("{e:#?}"))
}

fn game() -> GameView {
    GameView {
        id: GameId::steam(4242),
        slug: "the-game".into(),
        title: "The Game".into(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: UnixPath::new("/games/the-game").unwrap(),
            entry: EntryPoint {
                exe: RelPath::new("TheGame.exe").unwrap(),
                args: Vec::new(),
                cwd: None,
            },
            fingerprint: BuildFingerprint::default(),
            scan: Some(ApiProfile {
                bitness: Some(Bitness::X64),
                engine: Some("unity".into()),
                ..ApiProfile::default()
            }),
        }),
        drm: wtm_model::DrmKind::Steamworks,
        steam_appid: Some(4242),
    }
}

fn run(db: &RecipeDb, g: &GameView, facts: Facts) -> wtm_compat::Resolution {
    resolve_explained(&ResolveInputs {
        db,
        subject: Subject::Game(g),
        facts,
        learned: None,
        user: None,
    })
}

fn env<'a>(
    c: &'a EffectiveConfig,
    k: &str,
) -> Option<&'a wtm_model::Effective<wtm_model::EnvSetting>> {
    c.env.iter().find(|e| e.value.key == k)
}

#[test]
fn recipe_values_carry_file_and_key() {
    let db = db();
    let g = game();
    let r = run(&db, &g, Facts::default());
    let rl = Layer::Recipe {
        id: "the-game".into(),
        rev: "3".into(),
    };
    let file = "recipes/steam/4242.toml";
    let c = &r.config;
    assert_eq!(
        r.layers,
        [Layer::Global, Layer::Engine("unity".into()), rl.clone()]
    );
    assert_eq!(c.native_feel.retina.layer, rl);
    assert_eq!(
        c.native_feel.retina.origin,
        Origin::new(file, "runtime.retina")
    );
    let d3d11 = &c.graphics.chains[&wtm_model::GfxApi::D3d11];
    assert_eq!(d3d11.origin, Origin::new(file, "graphics.d3d11"));
    // The engine's d3d12 head stays (the recipe sets only d3d11): per-API chains merge per API.
    assert_eq!(
        c.graphics.chains[&wtm_model::GfxApi::D3d12].layer,
        Layer::Engine("unity".into())
    );
    // Sugar keys become what they mean and keep their own key.
    let dxr = env(c, "D3DM_SUPPORT_DXR").unwrap();
    assert_eq!(dxr.value.value.as_deref(), Some("1"));
    assert_eq!(dxr.origin, Origin::new(file, "graphics.dxr"));
    let version = c
        .registry
        .iter()
        .find(|r| r.value.value == "Version")
        .unwrap();
    assert_eq!(version.origin.key, "runtime.windows_version");
    assert_eq!(version.value.key, "Software\\Wine");
    // env and env_unset.
    assert_eq!(env(c, "DXVK_ASYNC").unwrap().origin.key, "env.DXVK_ASYNC");
    let hud = env(c, "DXVK_HUD").unwrap();
    assert_eq!(hud.value.value, None);
    assert_eq!(hud.origin.key, "env.env_unset");
    assert_eq!(c.dll_overrides[0].value.name.as_str(), "d3dcompiler_47");
    assert_eq!(c.launch.value.args, ["-screen-fullscreen", "0"]);
    assert_eq!(c.launch.value.replace_exe["launcher.exe"], "TheGame.exe");
    assert_eq!(c.launch.layer, rl);
    assert_eq!(c.tested.len(), 2);
    assert_eq!(r.rating, wtm_model::Rating::Gold);
}

#[test]
fn dxmt_conf_merges_per_option_across_layers() {
    let db = db();
    let g = game();
    let c = run(&db, &g, Facts::default()).config;
    let dxmt = env(&c, "DXMT_CONFIG").unwrap();
    // The recipe's frame rate over the global one; the global vendor id stays.
    assert_eq!(
        dxmt.value.value.as_deref(),
        Some("d3d11.preferredMaxFrameRate=60;dxgi.customVendorId=10de;")
    );
    assert_eq!(dxmt.layer.key(), "recipe:the-game@3");
    assert_eq!(
        dxmt.origin.key,
        "graphics.dxmt_conf.d3d11.preferredMaxFrameRate"
    );
}

/// A `when.renderer` variant applies only once the renderer is known: the composer resolves,
/// plans, and resolves again with the chosen renderer.
#[test]
fn renderer_variants_apply_on_the_second_pass() {
    let db = db();
    let g = game();
    let first = run(&db, &g, Facts::default());
    assert!(first.variants.is_empty());
    assert_eq!(env(&first.config, "DXVK_HUD").unwrap().value.value, None);
    let second = run(
        &db,
        &g,
        Facts {
            renderer: Some(RendererId::new("dxvk-macos-1.10.3").unwrap()),
            ..Facts::default()
        },
    );
    assert_eq!(second.variants, [0]);
    let hud = env(&second.config, "DXVK_HUD").unwrap();
    assert_eq!(hud.value.value.as_deref(), Some("compiler"));
    assert_eq!(hud.layer, Layer::Variant(0));
    assert_eq!(
        hud.origin,
        Origin::new("recipes/steam/4242.toml", "variant[0].env.DXVK_HUD")
    );
    // The variant set nothing the chain depends on, so the chain is unchanged.
    assert_eq!(first.config.graphics, second.config.graphics);
}

#[test]
fn every_condition_must_hold() {
    let db = db();
    let mut g = game();
    let facts = |macos: &str, export: bool| Facts {
        macos: Some(macos.parse::<MacVersion>().unwrap()),
        export,
        ..Facts::default()
    };
    // bitness x64: variant 1 (x86 and macOS ≥ 26) does not apply.
    assert!(run(&db, &g, facts("26.1", false)).variants.is_empty());
    if let Some(i) = g.install.as_mut() {
        i.scan.as_mut().unwrap().bitness = Some(Bitness::X86);
    }
    assert!(run(&db, &g, facts("15.6", false)).variants.is_empty());
    let r = run(&db, &g, facts("26.0", false));
    assert_eq!(r.variants, [1]);
    assert_eq!(
        r.config.launch.value.first_window_timeout,
        Some(Millis::from_secs(120))
    );
    // The launch args come from the recipe, the timeout from the variant: one value, the layer
    // of its highest field.
    assert_eq!(r.config.launch.value.args, ["-screen-fullscreen", "0"]);
    assert_eq!(r.config.launch.layer, Layer::Variant(1));
    let r = run(&db, &g, facts("26.0", true));
    assert_eq!(r.variants, [1, 2]);
    assert_eq!(r.config.export_launch.value, wtm_model::ExportLaunch::Spawn);
}

#[test]
fn esync_hint_applies_only_to_d3dmetal() {
    let db = db();
    let g = game();
    let c = run(&db, &g, Facts::default()).config;
    assert!(env(&c, "WINEESYNC").is_none());
    let c = run(
        &db,
        &g,
        Facts {
            renderer: Some(RendererId::new("d3dmetal").unwrap()),
            ..Facts::default()
        },
    )
    .config;
    let e = env(&c, "WINEESYNC").unwrap();
    assert_eq!(
        e.value.value, None,
        "esync_hint = false removes the renderer's WINEESYNC=1"
    );
    assert_eq!(e.origin.key, "graphics.d3dmetal.esync_hint");
}

#[test]
fn a_lane_without_a_pin_drops_a_lower_pin() {
    let db = db();
    let g = game();
    let pin = Overlay {
        runtime_pin: Some(ArtifactId::new("runtime/sikarugir-11.0_1").unwrap()),
        ..Overlay::default()
    };
    let user = UserLayer {
        file: "config.toml".into(),
        overlay: Overlay {
            lane: Some(LaneId::upstream()),
            ..Overlay::default()
        },
    };
    let c = resolve(&ResolveInputs {
        db: &db,
        subject: Subject::Game(&g),
        facts: Facts::default(),
        learned: Some(&pin),
        user: None,
    });
    assert_eq!(c.lane.value.runtime, pin.runtime_pin);
    assert_eq!(c.lane.layer, Layer::Learned);
    let c = resolve(&ResolveInputs {
        db: &db,
        subject: Subject::Game(&g),
        facts: Facts::default(),
        learned: Some(&pin),
        user: Some(&user),
    });
    assert_eq!(c.lane.value.lane, LaneId::upstream());
    assert_eq!(c.lane.value.runtime, None);
    assert_eq!(c.lane.origin, Origin::new("config.toml", "runtime.lane"));
}

#[test]
fn a_game_without_a_store_id_matches_by_exe() {
    let db = db();
    let key = GameKey::of_exe("TheGame.exe");
    let r = resolve_explained(&ResolveInputs {
        db: &db,
        subject: Subject::Key(&key),
        facts: Facts::default(),
        learned: None,
        user: None,
    });
    assert_eq!(r.recipe.map(|r| r.id).as_deref(), Some("the-game"));
    // No scan: no engine layer.
    assert_eq!(r.engine, None);
    let none = GameKey::of_id(&GameId::steam(1));
    let r = resolve_explained(&ResolveInputs {
        db: &db,
        subject: Subject::Key(&none),
        facts: Facts::default(),
        learned: None,
        user: None,
    });
    assert!(r.recipe.is_none());
    assert_eq!(r.layers, [Layer::Global]);
}

#[test]
fn the_tested_row_for_this_build() {
    let db = db();
    let r = db.recipe("the-game").unwrap();
    let rt = ArtifactId::new("runtime/sikarugir-11.0_1").unwrap();
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    let row = tested_row(&r.tested, &rt, &dxvk, "26.3".parse().unwrap()).unwrap();
    assert_eq!(row.date, "2026-11-01", "the latest row of that build wins");
    assert!(tested_row(&r.tested, &rt, &dxvk, "15.7".parse().unwrap()).is_none());
    let dxmt = RendererId::new("dxmt-0.80").unwrap();
    assert!(tested_row(&r.tested, &rt, &dxmt, "26.3".parse().unwrap()).is_none());
}
