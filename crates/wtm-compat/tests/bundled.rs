//! The recipes compiled into this build (`recipes/`): they lint clean against the real catalog,
//! `global.toml` mirrors the compiled-in defaults, and the engine profiles, the acceptance-title
//! recipes (the M3 slice's among them, WP-3.4) and the Steam client's recipe resolve as
//! ARCHITECTURE §10.2, §12.2 and §14 say.

use std::path::Path;
use wtm_compat::explain::values;
use wtm_compat::{
    Facts, GameKey, LaneFacts, Overlay, ResolveInputs, Scope, Subject, UserLayer, compiled,
    compiled_sources, lint, resolve, resolve_explained,
};
use wtm_model::catalog::Catalog;
use wtm_model::{
    ApiProfile, Bitness, DrivePolicyPref, EffectiveConfig, GameId, GfxApi, IssueFlag, Layer,
    Origin, Rating, SteamLaunch, SyncMode,
};

fn catalog() -> Catalog {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog");
    wtm_testkit::fixtures::catalog_from_dir(&dir, "2026-11-02.2").expect("catalog/ parses")
}

fn inputs<'a>(subject: Subject<'a>, facts: Facts) -> ResolveInputs<'a> {
    ResolveInputs {
        db: compiled().expect("compiled recipes"),
        subject,
        facts,
        learned: None,
        user: None,
    }
}

fn scan(engine: &str, api: GfxApi) -> Facts {
    Facts {
        scan: Some(ApiProfile {
            apis: [api].into_iter().collect(),
            bitness: Some(Bitness::X64),
            engine: Some(engine.into()),
            ..ApiProfile::default()
        }),
        ..Facts::default()
    }
}

#[test]
fn bundled_recipes_lint_clean_against_the_catalog() {
    let report = lint(&compiled_sources(), Some(&catalog()), Scope::Root);
    assert!(report.problems.is_empty(), "{:#?}", report.problems);
    assert_eq!(report.files as usize, compiled_sources().len());
}

/// A recipe's displayed rating is `untested` until a run on macOS adds a `[[tested]]` row (§14
/// "Staleness"); once rows exist, the rating is one of their verdicts. Recording a run
/// (`docs/ATTENDED_QUEUE.md`, WP-3.4 rows) therefore never needs this test changed.
fn untested_until_a_run(r: &wtm_compat::Recipe) {
    if r.tested.is_empty() {
        assert_eq!(r.rating, Rating::Untested, "{}: no run yet", r.file);
    } else {
        assert!(
            r.tested.iter().any(|t| t.rating == r.rating),
            "{}: the rating is a recorded verdict",
            r.file
        );
    }
}

#[test]
fn the_bundled_set() {
    let db = compiled().expect("compiled recipes");
    assert!(db.global().is_some());
    let engines: Vec<&str> = db.engines().map(|e| e.engine.as_str()).collect();
    assert_eq!(engines, ["godot", "source", "unity", "unreal4", "unreal5"]);
    let client = db.steam_client().expect("the Steam client's recipe");
    assert_eq!(client.file, "recipes/other/steam-client.toml");
    // Recipes for every Steam acceptance title of research 05 §4.1, untested until a run adds a row.
    for appid in [
        630, 356670, 588430, 1249200, 3132990, 1902490, 967460, 2738000,
    ] {
        let key = GameKey::of_id(&GameId::steam(appid));
        let r = db
            .find(&key)
            .unwrap_or_else(|| panic!("no recipe for {appid}"));
        assert_eq!(r.file, format!("recipes/steam/{appid}.toml"));
        untested_until_a_run(r);
    }
    // The no-account slice titles (research 05 §4.2) match by their exe name, any case and in any
    // folder; WP-3.6's runs gave both their rows.
    for (exe, id) in [
        ("C:/games/vkQuake/vkquake.exe", "vkquake"),
        ("/Users/x/Godot/Godot_v4.7.2-stable_win64.exe", "godot"),
        (
            "/Users/x/Godot/Godot_v4.7.2-stable_win64_console.exe",
            "godot",
        ),
    ] {
        let r = db
            .find(&GameKey::of_exe(exe))
            .unwrap_or_else(|| panic!("no recipe for {exe}"));
        assert_eq!(r.id, id, "{exe}");
        assert_eq!(r.file, format!("recipes/other/{id}.toml"));
        untested_until_a_run(r);
    }
}

/// `global.toml` restates `EffectiveConfig::builtin_defaults()`: every value is the same, and
/// every value now comes from the file except the D3D9 table chain (the Global chain is the
/// table), the absent vendor override (the schema has no "none" for it) and the deadlines (not a
/// recipe key). A change to one of them must change the other.
#[test]
fn global_toml_mirrors_the_builtin_defaults() {
    let c = resolve(&inputs(Subject::Nothing, Facts::default()));
    let builtin = EffectiveConfig::builtin_defaults();
    let got = values(&c);
    let want = values(&builtin);
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(&want) {
        assert_eq!((&g.key, &g.value), (&w.key, &w.value));
        assert_eq!(g.layer, Layer::Global, "{}", g.key);
        let expected_file = if g.key == "graphics.d3d9" || g.key == "graphics.vendor_override" {
            "builtin"
        } else {
            "recipes/global.toml"
        };
        assert_eq!(g.origin.file, expected_file, "{}", g.key);
    }
    assert_eq!(c.deadlines, builtin.deadlines);
    assert_eq!(
        c.sync.origin,
        Origin::new("recipes/global.toml", "runtime.sync")
    );
}

#[test]
fn engine_profiles_head_the_d3d12_chain_with_the_engine_switch() {
    for (engine, switch) in [
        ("unity", "-force-d3d11"),
        ("unreal4", "-dx11"),
        ("unreal5", "-dx11"),
    ] {
        let r = resolve_explained(&inputs(Subject::Nothing, scan(engine, GfxApi::D3d12)));
        assert_eq!(r.engine.as_deref(), Some(engine));
        let c = &r.config;
        let chain = &c.graphics.chains[&GfxApi::D3d12];
        let ids: Vec<&str> = chain.value.iter().map(|r| r.as_str()).collect();
        // §10.2: D3DMetal → engine DX11 switch → DXMT → vkd3d.
        assert_eq!(ids, ["d3dmetal", "dxmt-0.80", "vkd3d-wine"], "{engine}");
        assert_eq!(chain.layer, Layer::Engine(engine.into()));
        assert_eq!(
            chain.origin,
            Origin::new(format!("recipes/engines/{engine}.toml"), "graphics.d3d12")
        );
        assert_eq!(c.graphics.api_switch.value, [switch]);
        assert_eq!(c.graphics.api_switch.layer, Layer::Engine(engine.into()));
        // The D3D11 and D3D9 rows stay the table's.
        assert!(!c.graphics.chains.contains_key(&GfxApi::D3d11));
        assert_eq!(c.graphics.chains[&GfxApi::D3d9].layer, Layer::Global);
    }
    for engine in ["source", "godot"] {
        let c = resolve(&inputs(Subject::Nothing, scan(engine, GfxApi::D3d12)));
        assert!(c.graphics.api_switch.value.is_empty(), "{engine}");
        assert_eq!(c.graphics.api_switch.layer, Layer::Engine(engine.into()));
        assert!(!c.graphics.chains.contains_key(&GfxApi::D3d12));
    }
    // An engine without a profile adds no layer.
    let r = resolve_explained(&inputs(Subject::Nothing, scan("source2", GfxApi::D3d11)));
    assert_eq!(r.engine, None);
    assert_eq!(r.layers, [Layer::Global]);
}

#[test]
fn fallout_shelter_resolves_through_unity_and_its_recipe() {
    let key = GameKey::of_id(&GameId::steam(588430));
    let r = resolve_explained(&inputs(Subject::Key(&key), scan("unity", GfxApi::D3d11)));
    let recipe = r.recipe.as_ref().expect("a recipe");
    assert_eq!(recipe.id, "fallout-shelter");
    assert_eq!(recipe.rev_key(), "fallout-shelter@2");
    assert_eq!(
        r.layers.iter().map(Layer::key).collect::<Vec<_>>(),
        ["global", "engine:unity", "recipe:fallout-shelter@2"]
    );
    assert!(r.variants.is_empty());
    // Rev 2 states the Steamworks gate and the direct launch of Appendix A, each with its file and
    // key, so `game explain` shows `layer=recipe:fallout-shelter@2` for them.
    let rl = Layer::Recipe {
        id: "fallout-shelter".into(),
        rev: "2".into(),
    };
    let file = "recipes/steam/588430.toml";
    let c = &r.config;
    assert!(c.needs_steam_client.value);
    assert_eq!(c.needs_steam_client.layer, rl);
    assert_eq!(
        c.needs_steam_client.origin,
        Origin::new(file, "runtime.needs_steam_client")
    );
    assert_eq!(c.steam_launch.value, SteamLaunch::Direct);
    assert_eq!(c.steam_launch.layer, rl);
    assert_eq!(c.steam_launch.origin, Origin::new(file, "steam.launch"));
    let rows = values(c);
    assert!(
        rows.iter()
            .any(|v| v.key == "steam.launch" && v.layer.key() == "recipe:fallout-shelter@2"),
        "{rows:#?}"
    );
    // Rendering is not overridden: D3D11 stays the table's DXMT-first row.
    assert!(!c.graphics.chains.contains_key(&GfxApi::D3d11));
    assert_eq!(r.config.recipe.as_deref(), Some("fallout-shelter@2"));
    // Without a recipe the config names none.
    let none = resolve(&inputs(Subject::Nothing, scan("unity", GfxApi::D3d11)));
    assert_eq!(none.recipe, None);
}

/// The Steam slice titles (M3 exit criteria 2–4): the three Steamworks titles gate on the client
/// and launch directly; the two 32-bit ones carry `32bit-only`; Alien Swarm keeps the D3D9 row's
/// wined3d-GL-first chain (CCR-0R.2-2); Red Eclipse 2 (DRM-free) sets nothing on routing, so its
/// Scoped game prefix is the global default.
#[test]
fn the_steam_slice_titles() {
    for (appid, engine, api, flags) in [
        (588430, "unity", GfxApi::D3d11, &[][..]),
        (356670, "gamemaker", GfxApi::D3d8, &["32bit-only"][..]),
        (630, "source", GfxApi::D3d9, &["32bit-only"][..]),
    ] {
        let key = GameKey::of_id(&GameId::steam(appid));
        let r = resolve_explained(&inputs(Subject::Key(&key), scan(engine, api)));
        let rev = r.recipe.as_ref().map(|x| x.rev_key()).expect("a recipe");
        let c = &r.config;
        assert!(c.needs_steam_client.value, "{appid}");
        assert!(
            matches!(c.needs_steam_client.layer, Layer::Recipe { .. }),
            "{appid}"
        );
        assert_eq!(c.steam_launch.value, SteamLaunch::Direct, "{appid}");
        assert_eq!(
            c.known_issues
                .iter()
                .map(|f| f.as_str())
                .collect::<Vec<_>>(),
            flags,
            "{appid}"
        );
        // Alien Swarm is at rev 4 (rev 3's windowed launch args, M3 sitting 2026-11-08; rev 4
        // documents the borderless variant with the display placeholders, fix/m3-small); the
        // others at rev 2.
        let want = if appid == 630 { "@4" } else { "@2" };
        assert!(rev.ends_with(want), "{appid}: {rev}");
    }
    let key = GameKey::of_id(&GameId::steam(630));
    let c = resolve(&inputs(Subject::Key(&key), scan("source", GfxApi::D3d9)));
    let d3d9 = &c.graphics.chains[&GfxApi::D3d9];
    assert_eq!(d3d9.layer, Layer::Global);
    assert_eq!(
        d3d9.value.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        ["wined3d-gl", "wined3d-vk"]
    );
    // Source's fullscreen start fails under Wine's mac driver (M3 sitting 2026-11-08): windowed.
    // Rev 4 keeps the titled 1280x800 default; the borderless variant at the display's size is
    // only a comment until it has been checked on screen.
    assert_eq!(
        c.launch.value.args,
        ["-windowed", "-w", "1280", "-h", "800", "-novid"]
    );
    assert!(
        matches!(&c.launch.layer, Layer::Recipe { id, rev } if id == "alien-swarm" && rev == "4"),
        "{:?}",
        c.launch.layer
    );
    assert_eq!(c.recipe.as_deref(), Some("alien-swarm@4"));
    let key = GameKey::of_id(&GameId::steam(967460));
    let c = resolve(&inputs(
        Subject::Key(&key),
        scan("tesseract", GfxApi::OpenGl),
    ));
    assert!(!c.needs_steam_client.value);
    assert!(
        matches!(&c.needs_steam_client.layer, Layer::Recipe { id, .. } if id == "red-eclipse-2"),
        "{:?}",
        c.needs_steam_client.layer
    );
    assert_eq!(c.drives.value, DrivePolicyPref::Scoped);
    assert_eq!(c.drives.layer, Layer::Global);
    assert_eq!(c.recipe.as_deref(), Some("red-eclipse-2@2"));
}

/// The Godot binary has no `.pck` beside it, so the scan reports no engine: its recipe restates
/// the profile's empty switch at the recipe layer.
#[test]
fn the_godot_binary_takes_its_recipe_not_the_profile() {
    let key = GameKey::of_exe("Godot_v4.7.2-stable_win64_console.exe");
    let facts = Facts {
        scan: Some(ApiProfile {
            apis: [GfxApi::D3d12].into_iter().collect(),
            bitness: Some(Bitness::X64),
            ..ApiProfile::default()
        }),
        ..Facts::default()
    };
    let r = resolve_explained(&inputs(Subject::Key(&key), facts));
    assert_eq!(r.engine, None);
    assert_eq!(
        r.recipe.as_ref().map(|x| x.rev_key()).as_deref(),
        Some("godot@2")
    );
    let c = &r.config;
    assert!(c.graphics.api_switch.value.is_empty());
    assert_eq!(
        c.graphics.api_switch.origin,
        Origin::new("recipes/other/godot.toml", "graphics.api_switch")
    );
    assert!(!c.graphics.chains.contains_key(&GfxApi::D3d12));
}

#[test]
fn the_steam_client_recipe_carries_the_catalog_flags() {
    let cat = catalog();
    let r = resolve_explained(&inputs(Subject::SteamClient, Facts::default()));
    assert_eq!(
        r.recipe.map(|r| r.rev_key()).as_deref(),
        Some("steam-client@1")
    );
    let c = r.config;
    assert_eq!(c.launch.value.args, cat.steam.client.cef_flags);
    assert!(
        !c.launch
            .value
            .args
            .iter()
            .any(|a| a == "-cef-enable-debugging")
    );
    for (k, v) in &cat.steam.client.env {
        let e = c
            .env
            .iter()
            .find(|e| &e.value.key == k)
            .expect("catalog env");
        assert_eq!(e.value.value.as_deref(), Some(v.as_str()));
        assert_eq!(e.origin.file, "recipes/other/steam-client.toml");
    }
}

#[test]
fn wukong_carries_the_denuvo_flag() {
    let key = GameKey::of_id(&GameId::steam(3132990));
    let c = resolve(&inputs(Subject::Key(&key), scan("unreal5", GfxApi::D3d12)));
    assert_eq!(c.known_issues, [IssueFlag::new("drm-denuvo").unwrap()]);
}

#[test]
fn a_lane_without_msync_and_the_user_layer_above_it() {
    let cat = catalog();
    let upstream = cat
        .runtimes
        .runtimes
        .iter()
        .find(|r| r.id.as_str() == "runtime/gcenx-wine-devel-11.21")
        .expect("the upstream runtime");
    let facts = Facts {
        lane: Some(LaneFacts {
            lane: upstream.lane.clone(),
            runtime: upstream.id.clone(),
            msync: upstream.caps.msync,
        }),
        ..Facts::default()
    };
    let r = resolve_explained(&inputs(Subject::Nothing, facts.clone()));
    assert_eq!(r.config.sync.value, SyncMode::Server);
    assert_eq!(r.config.sync.layer, Layer::Lane);
    assert_eq!(
        r.config.sync.origin,
        Origin::new(
            "catalog/runtimes.toml",
            "runtime/gcenx-wine-devel-11.21.caps.msync"
        )
    );
    assert_eq!(r.layers, [Layer::Global, Layer::Lane]);

    let user = UserLayer {
        file: "config.toml".into(),
        overlay: Overlay {
            sync: Some(SyncMode::Msync),
            ..Overlay::default()
        },
    };
    let c = resolve(&ResolveInputs {
        user: Some(&user),
        ..inputs(Subject::Nothing, facts)
    });
    assert_eq!(c.sync.value, SyncMode::Msync);
    assert_eq!(c.sync.layer, Layer::User);
    assert_eq!(c.sync.origin, Origin::new("config.toml", "runtime.sync"));
}

#[test]
fn the_compiled_digest_names_the_set() {
    let d = wtm_compat::compiled_digest();
    assert_eq!(d.len(), 16);
    assert!(d.bytes().all(|c| c.is_ascii_hexdigit()));
}

/// The full example in `recipes/README.md` is a valid recipe: the documentation cannot drift
/// from the schema.
#[test]
fn the_readme_example_is_a_valid_recipe() {
    let readme = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes/README.md"),
    )
    .unwrap();
    let start = readme.find("```toml\n").expect("a toml block") + "```toml\n".len();
    let text = &readme[start..start + readme[start..].find("```").unwrap()];
    let file = wtm_compat::SourceFile::bundled("steam/588430.toml", text);
    let report = lint(&[file], Some(&catalog()), Scope::Part);
    assert!(report.problems.is_empty(), "{:#?}", report.problems);
    let Some(wtm_compat::recipe::Parsed::Recipe(r)) = report.parsed.first() else {
        panic!("not a recipe");
    };
    assert_eq!(r.variants.len(), 1);
    assert!(r.matcher.is_pinned());
}

/// Recipe 630 rev 4's comment names a borderless variant at the display's size (fix/m3-small):
/// it must stay a valid `[launch]` list (the placeholders are known) for whoever tries it, and
/// the planner fills it.
#[test]
fn alien_swarm_s_borderless_variant_is_valid() {
    let src = compiled_sources()
        .into_iter()
        .find(|s| s.rel == "steam/630.toml")
        .expect("steam/630.toml is compiled in");
    let line = src
        .text
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix('#'))
        .map(str::trim)
        .find(|l| l.starts_with("args = [") && l.contains("-noborder"))
        .expect("a commented borderless args line");
    let settings: wtm_compat::schema::Settings =
        toml::from_str(&format!("[launch]\n{line}\n")).expect("the line is TOML");
    let mut problems = Vec::new();
    let o = Overlay::from_settings(&settings, &mut problems);
    assert!(problems.is_empty(), "{problems:?}");
    let args = o.args.expect("args");
    assert!(
        args.iter().any(|a| a == "{display.width}") && args.iter().any(|a| a == "{display.height}"),
        "{args:?}"
    );
    let ps: Vec<_> = args
        .iter()
        .flat_map(|a| wtm_compat::placeholder::placeholders(a).unwrap())
        .collect();
    assert_eq!(
        ps,
        [
            wtm_compat::placeholder::Placeholder::DisplayWidth,
            wtm_compat::placeholder::Placeholder::DisplayHeight
        ]
    );
}
