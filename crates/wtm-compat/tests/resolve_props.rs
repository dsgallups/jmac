//! Property tests of `resolve()` (MILESTONES WP-1.6 accept, ARCHITECTURE §14):
//! - a higher layer always wins;
//! - an unset key never masks a lower one;
//! - resolution is deterministic.
//!
//! Every layer gets a random `Overlay` drawn from small value domains (so layers collide on the
//! same keys often). The expected result of each key is computed independently from
//! `explain::overlay_values`: the value of the last layer, in precedence order, that sets it, or
//! the compiled-in default; `explain::values` of the resolved config must equal it.

use proptest::prelude::*;
use std::collections::BTreeMap;
use wtm_compat::explain::{is_composite, overlay_values, values};
use wtm_compat::{
    EngineProfile, Facts, GameKey, GlobalLayer, Keyed, Matcher, Overlay, Recipe, RecipeDb,
    ResolveInputs, Subject, UserLayer, Variant, When, resolve, resolve_explained,
};
use wtm_model::{
    ApiProfile, ArtifactId, Bitness, DllName, DrivePolicyPref, EffectiveConfig, ExportLaunch,
    FileEdit, FileFormat, GameId, GfxApi, Hive, LaneId, Layer, Millis, OverrideMode, Rating,
    RegData, RegOp, RendererId, SteamLaunch, SyncMode, UserDir, UserDirPolicy, VendorOverride,
    VulkanDriverPref,
};

fn opt<T: std::fmt::Debug + Clone + 'static>(
    s: impl Strategy<Value = T> + 'static,
) -> BoxedStrategy<Option<T>> {
    prop::option::weighted(0.4, s).boxed()
}

fn lane() -> impl Strategy<Value = LaneId> {
    prop_oneof![Just(LaneId::cx()), Just(LaneId::upstream())]
}

fn pin() -> impl Strategy<Value = ArtifactId> {
    prop_oneof![Just("runtime/a-1"), Just("runtime/b-2")].prop_map(|s| ArtifactId::new(s).unwrap())
}

fn renderer() -> impl Strategy<Value = RendererId> {
    prop_oneof![Just("dxmt-0.80"), Just("wined3d-gl"), Just("vkd3d-wine")]
        .prop_map(|s| RendererId::new(s).unwrap())
}

fn chains() -> impl Strategy<Value = BTreeMap<GfxApi, Vec<RendererId>>> {
    prop::collection::btree_map(
        prop_oneof![Just(GfxApi::D3d12), Just(GfxApi::D3d11), Just(GfxApi::D3d9)],
        prop::collection::vec(renderer(), 1..3),
        0..3,
    )
}

fn env() -> impl Strategy<Value = BTreeMap<String, Keyed<Option<String>>>> {
    prop::collection::btree_map(
        prop_oneof![Just("A"), Just("B"), Just("C")].prop_map(str::to_owned),
        opt(prop_oneof![Just("1"), Just("2")].prop_map(str::to_owned)),
        0..3,
    )
    .prop_map(|m| {
        m.into_iter()
            .map(|(k, v)| {
                let key = format!("env.{k}");
                (k, Keyed::new(v, key))
            })
            .collect()
    })
}

fn dlls() -> impl Strategy<Value = BTreeMap<DllName, OverrideMode>> {
    prop::collection::btree_map(
        prop_oneof![Just("d3d11"), Just("dxgi")].prop_map(|s| DllName::new(s).unwrap()),
        prop_oneof![
            Just(OverrideMode::Native),
            Just(OverrideMode::Builtin),
            Just(OverrideMode::NativeBuiltin)
        ],
        0..2,
    )
}

fn registry() -> impl Strategy<Value = Vec<Keyed<RegOp>>> {
    prop::collection::btree_map(
        prop_oneof![Just("VideoMemorySize"), Just("csmt")],
        opt(prop_oneof![Just(1u32), Just(2u32)]),
        0..2,
    )
    .prop_map(|m| {
        m.into_iter()
            .enumerate()
            .map(|(i, (name, data))| {
                Keyed::new(
                    RegOp {
                        hive: Hive::User,
                        key: "Software\\Wine\\Direct3D".into(),
                        value: name.into(),
                        data: data.map(RegData::Dword),
                    },
                    format!("registry[{i}]"),
                )
            })
            .collect()
    })
}

fn files() -> impl Strategy<Value = Vec<Keyed<FileEdit>>> {
    prop::collection::btree_map(
        prop_oneof![Just("Fullscreen"), Just("Width")],
        opt(prop_oneof![Just("0"), Just("1")].prop_map(str::to_owned)),
        0..2,
    )
    .prop_map(|m| {
        m.into_iter()
            .enumerate()
            .map(|(i, (key, value))| {
                Keyed::new(
                    FileEdit {
                        path: "%USERPROFILE%/settings.ini".into(),
                        format: FileFormat::Ini,
                        section: Some("Display".into()),
                        key: key.into(),
                        value,
                    },
                    format!("file_edit[{i}]"),
                )
            })
            .collect()
    })
}

fn strings() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(
        prop_oneof![Just("-dx11"), Just("-x")].prop_map(str::to_owned),
        0..3,
    )
}

prop_compose! {
    fn runtime_part()(
        lane in opt(lane()),
        runtime_pin in opt(pin()),
        sync in opt(prop_oneof![Just(SyncMode::Msync), Just(SyncMode::Server)]),
        retina in opt(any::<bool>()),
        dpi in opt(prop_oneof![Just(96u32), Just(144u32)]),
        advertise_avx in opt(any::<bool>()),
        needs_steam_client in opt(any::<bool>()),
        drives in opt(prop_oneof![Just(DrivePolicyPref::Scoped), Just(DrivePolicyPref::Open)]),
        user_dirs in opt(prop_oneof![
            Just(UserDirPolicy::RealDirs),
            Just(UserDirPolicy::LinkedToHome { which: vec![UserDir::Documents] }),
        ]),
    ) -> Overlay {
        Overlay {
            lane, runtime_pin, sync, retina, dpi, advertise_avx, needs_steam_client, drives,
            user_dirs, ..Overlay::default()
        }
    }
}

prop_compose! {
    fn graphics_part()(
        chains in chains(),
        api_switch in opt(strings()),
        vulkan_driver in opt(prop_oneof![
            Just(VulkanDriverPref::Moltenvk),
            Just(VulkanDriverPref::MoltenvkFork),
        ]),
        vendor_override in opt(Just(VendorOverride { vendor_id: "10de".into(), device_id: None })),
        experimental_ok in opt(any::<bool>()),
        metalfx in opt(any::<bool>()),
        max_fps in opt(0u32..3),
        hud in opt(any::<bool>()),
        option_is_alt in opt(any::<bool>()),
        command_is_ctrl in opt(any::<bool>()),
    ) -> Overlay {
        Overlay {
            chains, api_switch, vulkan_driver, vendor_override, experimental_ok, metalfx,
            max_fps, hud, option_is_alt, command_is_ctrl, ..Overlay::default()
        }
    }
}

prop_compose! {
    fn rest_part()(
        env in env(),
        dll_overrides in dlls(),
        registry in registry(),
        files in files(),
        winetricks in opt(strings()),
        args in opt(strings()),
        replace_exe in prop::collection::btree_map(
            prop_oneof![Just("launcher.exe"), Just("setup.exe")].prop_map(str::to_owned),
            prop_oneof![Just("Game.exe"), Just("bin/Game.exe")].prop_map(str::to_owned),
            0..2,
        ),
        working_dir in opt(prop_oneof![Just("bin"), Just("data")].prop_map(str::to_owned)),
        first_window_timeout in opt(prop_oneof![Just(30u64), Just(90u64)].prop_map(Millis::from_secs)),
        steam_launch in opt(prop_oneof![Just(SteamLaunch::Direct), Just(SteamLaunch::Applaunch)]),
        export_launch in opt(prop_oneof![Just(ExportLaunch::Exec), Just(ExportLaunch::Spawn)]),
    ) -> Overlay {
        Overlay {
            env, dll_overrides, registry, files, winetricks, args, replace_exe, working_dir,
            first_window_timeout, steam_launch, export_launch, ..Overlay::default()
        }
    }
}

prop_compose! {
    fn overlay()(a in runtime_part(), g in graphics_part(), r in rest_part()) -> Overlay {
        let mut o = g;
        o.lane = a.lane;
        o.runtime_pin = a.runtime_pin;
        o.sync = a.sync;
        o.retina = a.retina;
        o.dpi = a.dpi;
        o.advertise_avx = a.advertise_avx;
        o.needs_steam_client = a.needs_steam_client;
        o.drives = a.drives;
        o.user_dirs = a.user_dirs;
        o.env = r.env;
        o.dll_overrides = r.dll_overrides;
        o.registry = r.registry;
        o.files = r.files;
        o.winetricks = r.winetricks;
        o.args = r.args;
        o.replace_exe = r.replace_exe;
        o.working_dir = r.working_dir;
        o.first_window_timeout = r.first_window_timeout;
        o.steam_launch = r.steam_launch;
        o.export_launch = r.export_launch;
        o
    }
}

/// The layers of one case, in precedence order.
#[derive(Debug, Clone)]
struct Layers {
    global: Overlay,
    engine: Overlay,
    recipe: Overlay,
    /// Variant 0 matches (`export = false`), variant 1 matches (`bitness = x64`), variant 2 never
    /// does (`renderer = d3dmetal`, which the facts do not name).
    variants: [Overlay; 3],
    learned: Overlay,
    user: Overlay,
}

prop_compose! {
    fn layers()(
        global in overlay(), engine in overlay(), recipe in overlay(),
        v0 in overlay(), v1 in overlay(), v2 in overlay(),
        learned in overlay(), user in overlay(),
    ) -> Layers {
        Layers { global, engine, recipe, variants: [v0, v1, v2], learned, user }
    }
}

fn recipe(id: &str, appid: u32, body: Overlay, variants: Vec<Variant>) -> Recipe {
    Recipe {
        id: id.into(),
        title: id.into(),
        rev: 7,
        rating: Rating::Untested,
        file: format!("recipes/steam/{appid}.toml"),
        matcher: Matcher {
            steam_appids: vec![appid],
            ..Matcher::default()
        },
        body,
        variants,
        known_issues: Vec::new(),
        notes: None,
        tested: Vec::new(),
        sources: Default::default(),
        draft: false,
    }
}

fn variants(l: &Layers) -> Vec<Variant> {
    let whens = [
        When {
            export: Some(false),
            ..When::default()
        },
        When {
            bitness: Some(Bitness::X64),
            ..When::default()
        },
        When {
            renderer: Some(vec![RendererId::new("d3dmetal").unwrap()]),
            ..When::default()
        },
    ];
    whens
        .into_iter()
        .zip(l.variants.iter())
        .enumerate()
        .map(|(i, (when, body))| Variant {
            index: u16::try_from(i).unwrap(),
            when,
            body: body.clone(),
        })
        .collect()
}

fn db(l: &Layers, reversed: bool) -> RecipeDb {
    let mut recipes = vec![
        recipe("the-game", 1, l.recipe.clone(), variants(l)),
        recipe("another-game", 2, l.user.clone(), Vec::new()),
    ];
    if reversed {
        recipes.reverse();
    }
    RecipeDb::new(
        Some(GlobalLayer {
            file: "recipes/global.toml".into(),
            body: l.global.clone(),
        }),
        vec![EngineProfile {
            engine: "unity".into(),
            title: "Unity".into(),
            rev: 1,
            file: "recipes/engines/unity.toml".into(),
            body: l.engine.clone(),
        }],
        recipes,
    )
}

fn facts() -> Facts {
    Facts {
        scan: Some(ApiProfile {
            engine: Some("unity".into()),
            bitness: Some(Bitness::X64),
            ..ApiProfile::default()
        }),
        ..Facts::default()
    }
}

fn layer_rank_order(l: &Layers) -> Vec<(Layer, Overlay)> {
    vec![
        (Layer::Global, l.global.clone()),
        (Layer::Engine("unity".into()), l.engine.clone()),
        (
            Layer::Recipe {
                id: "the-game".into(),
                rev: "7".into(),
            },
            l.recipe.clone(),
        ),
        (Layer::Variant(0), l.variants[0].clone()),
        (Layer::Variant(1), l.variants[1].clone()),
        (Layer::Learned, l.learned.clone()),
        (Layer::User, l.user.clone()),
    ]
}

type Flat = BTreeMap<String, (String, Layer)>;

/// The expected flat config: the defaults, then each layer's keys in precedence order.
fn expected(l: &Layers) -> (Flat, Option<Layer>, Option<Layer>) {
    let mut out: Flat = values(&EffectiveConfig::builtin_defaults())
        .into_iter()
        .map(|r| (r.key, (r.value, r.layer)))
        .collect();
    let mut launch_layer = None;
    let mut lane_layer = None;
    for (layer, o) in layer_rank_order(l) {
        for (k, v) in overlay_values(&o) {
            if k.starts_with("launch.") {
                launch_layer = Some(layer.clone());
            }
            if k == "runtime.pin" {
                lane_layer = Some(layer.clone());
            }
            out.insert(k, (v, layer.clone()));
        }
    }
    (out, launch_layer, lane_layer)
}

fn actual(c: &EffectiveConfig) -> Flat {
    let mut out = Flat::new();
    for r in values(c) {
        assert!(
            out.insert(r.key.clone(), (r.value, r.layer)).is_none(),
            "{} listed twice",
            r.key
        );
    }
    out
}

fn inputs<'a>(
    db: &'a RecipeDb,
    key: &'a GameKey,
    l: &'a Layers,
    user: &'a UserLayer,
) -> ResolveInputs<'a> {
    ResolveInputs {
        db,
        subject: Subject::Key(key),
        facts: facts(),
        learned: Some(&l.learned),
        user: Some(user),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Every key holds the value of the highest layer that sets it (a later variant over an
    /// earlier one), with that layer; keys no layer sets keep the default.
    #[test]
    fn higher_layer_wins_and_unset_never_masks(l in layers()) {
        let db = db(&l, false);
        let key = GameKey::of_id(&GameId::steam(1));
        let user = UserLayer { file: "config.toml".into(), overlay: l.user.clone() };
        let got = actual(&resolve(&inputs(&db, &key, &l, &user)));
        let (want, launch_layer, lane_layer) = expected(&l);
        prop_assert_eq!(
            got.keys().collect::<Vec<_>>(),
            want.keys().collect::<Vec<_>>(),
            "the same keys"
        );
        for (k, (value, layer)) in &want {
            let (got_value, got_layer) = &got[k];
            prop_assert_eq!(got_value, value, "value of {}", k);
            if !is_composite(k) {
                prop_assert_eq!(got_layer, layer, "layer of {}", k);
            } else if k.starts_with("launch.") {
                prop_assert_eq!(got_layer, launch_layer.as_ref().unwrap_or(&Layer::Global), "{}", k);
            } else {
                prop_assert_eq!(got_layer, lane_layer.as_ref().unwrap_or(&Layer::Global), "{}", k);
            }
        }
    }

    /// Adding an empty layer on top changes nothing; removing a layer that sets nothing changes
    /// nothing.
    #[test]
    fn an_empty_layer_never_masks(l in layers()) {
        let db = db(&l, false);
        let key = GameKey::of_id(&GameId::steam(1));
        let empty = UserLayer { file: "config.toml".into(), overlay: Overlay::default() };
        let with_empty = resolve(&ResolveInputs {
            db: &db, subject: Subject::Key(&key), facts: facts(),
            learned: Some(&l.learned), user: Some(&empty),
        });
        let without = resolve(&ResolveInputs {
            db: &db, subject: Subject::Key(&key), facts: facts(),
            learned: Some(&l.learned), user: None,
        });
        prop_assert_eq!(with_empty, without);
    }

    /// Equal inputs give equal outputs, whatever order the recipe set was built in.
    #[test]
    fn resolution_is_deterministic(l in layers()) {
        let key = GameKey::of_id(&GameId::steam(1));
        let user = UserLayer { file: "config.toml".into(), overlay: l.user.clone() };
        let a_db = db(&l, false);
        let b_db = db(&l, true);
        let a = resolve_explained(&inputs(&a_db, &key, &l, &user));
        let b = resolve_explained(&inputs(&b_db, &key, &l, &user));
        let again = resolve_explained(&inputs(&a_db, &key, &l, &user));
        prop_assert_eq!(&a, &b);
        prop_assert_eq!(&a, &again);
        // The layers that applied, lowest first; variant 2 never matched.
        let ranks: Vec<u8> = a.layers.iter().map(Layer::rank).collect();
        let mut sorted = ranks.clone();
        sorted.sort_unstable();
        prop_assert_eq!(ranks, sorted);
        prop_assert_eq!(a.variants, vec![0, 1]);
        prop_assert_eq!(a.engine.as_deref(), Some("unity"));
        prop_assert_eq!(a.recipe.map(|r| r.rev_key()), Some("the-game@7".to_owned()));
    }

    /// A value set at two layers resolves to the higher one, whichever two layers they are.
    #[test]
    fn of_any_two_layers_the_higher_wins(lo in 0usize..7, hi in 0usize..7, a in any::<bool>()) {
        prop_assume!(lo < hi);
        let mut l = Layers {
            global: Overlay::default(), engine: Overlay::default(), recipe: Overlay::default(),
            variants: Default::default(), learned: Overlay::default(), user: Overlay::default(),
        };
        let (low_sync, high_sync) = if a {
            (SyncMode::Msync, SyncMode::Server)
        } else {
            (SyncMode::Server, SyncMode::Msync)
        };
        {
            let [v0, v1, _] = &mut l.variants;
            let slots: [&mut Overlay; 7] =
                [&mut l.global, &mut l.engine, &mut l.recipe, v0, v1, &mut l.learned, &mut l.user];
            slots[lo].sync = Some(low_sync);
            slots[hi].sync = Some(high_sync);
        }
        let db = db(&l, false);
        let key = GameKey::of_id(&GameId::steam(1));
        let user = UserLayer { file: "config.toml".into(), overlay: l.user.clone() };
        let c = resolve(&inputs(&db, &key, &l, &user));
        prop_assert_eq!(c.sync.value, high_sync);
        prop_assert_eq!(&c.sync.layer, &layer_rank_order(&l)[hi].0);
    }
}
