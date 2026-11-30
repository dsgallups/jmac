//! Native-feel planning (WP-4.1 task 7, moved from WP-4.2; ARCHITECTURE §11.3, §11.4): Retina and
//! `LogPixels`, the modifier keys, the renderer-native frame cap (DXMT, DXVK, D3DMetal), MetalFX,
//! and the HUD, as environment keys and registry deltas. Each case is an insta snapshot of the
//! plan's native-feel environment (with the source of every key) and its prefix ops.

mod common;

use common::*;
use wtm_model::*;

/// The keys native-feel planning may set (§11.3), plus the renderer's own selectors.
const KEYS: [&str; 8] = [
    "DXMT_",
    "DXVK_",
    "D3DM_",
    "MTL_HUD_",
    "ROSETTA_ADVERTISE_AVX",
    "WINE_D3D_CONFIG",
    "WINEDLLPATH_",
    "WINEESYNC",
];

/// The chosen renderer, its native-feel environment and the registry delta, for a snapshot.
fn shown(p: &LaunchPlan) -> String {
    let short = |s: &str| s.replace(DATA, "$DATA");
    let mut out = vec![format!(
        "renderer={}",
        p.chosen_choice().map_or("-", |c| c.renderer.as_str())
    )];
    for e in p.env.iter() {
        if KEYS.iter().any(|k| e.key.starts_with(k)) {
            out.push(format!(
                "env {}={} ({})",
                e.key,
                short(&e.value),
                serde_json::to_string(&e.source).unwrap()
            ));
        }
    }
    for op in &p.prefix_ops {
        if let PrefixOp::Registry(r) = op {
            out.push(format!(
                "reg {:?} {}\\{} = {}",
                r.hive,
                r.key,
                r.value,
                serde_json::to_string(&r.data).unwrap()
            ));
        }
    }
    out.join("\n")
}

fn display(hz: u32) -> DisplayInfo {
    DisplayInfo {
        id: 1,
        width: 1728,
        height: 1117,
        refresh_milli_hz: hz * 1000,
        builtin: true,
        pixel_width: 3456,
        pixel_height: 2234,
    }
}

fn d3d11() -> PlanInputs {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.host.displays = vec![display(120)];
    i
}

fn force(i: &mut PlanInputs, api: GfxApi, renderer: &str) {
    i.config
        .graphics
        .chains
        .insert(api, eff(vec![rid(renderer)], Layer::User, "graphics.chain"));
}

#[test]
fn defaults_set_nothing() {
    let p = wtm_plan::plan(&d3d11()).unwrap();
    insta::assert_snapshot!("defaults_dxmt", shown(&p));
    assert!(
        p.prefix_ops.is_empty(),
        "the template profile holds the defaults"
    );
}

#[test]
fn retina_and_modifiers_are_registry_deltas() {
    let mut i = d3d11();
    i.config.native_feel.retina = eff(true, recipe_layer(), "native_feel.retina");
    i.config.native_feel.command_is_ctrl = eff(true, Layer::User, "input.command_is_ctrl");
    i.config.native_feel.option_is_alt = eff(false, Layer::User, "input.option_is_alt");
    let p = wtm_plan::plan(&i).unwrap();
    insta::assert_snapshot!("retina_and_modifiers", shown(&p));
    // An explicit LogPixels wins over Retina's 192.
    i.config.native_feel.log_pixels = eff(144, Layer::User, "native_feel.log_pixels");
    let p = wtm_plan::plan(&i).unwrap();
    insta::assert_snapshot!("retina_with_log_pixels_144", shown(&p));
}

#[test]
fn frame_cap_maps_to_each_renderer() {
    let mut i = d3d11();
    i.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    insta::assert_snapshot!("frame_cap_dxmt_60", shown(&wtm_plan::plan(&i).unwrap()));
    force(&mut i, GfxApi::D3d11, "dxvk-macos-1.10.3");
    insta::assert_snapshot!("frame_cap_dxvk_60", shown(&wtm_plan::plan(&i).unwrap()));

    // Upstream DXVK 3.1.1 (experimental, user-fetched, on the MoltenVK fork) reads DXVK_CONFIG.
    let mut x = d3d11();
    install_user_fetched(&catalog(), &mut x.installed);
    x.config.graphics.experimental_ok = eff(true, Layer::User, "graphics.experimental");
    x.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    force(&mut x, GfxApi::D3d11, "dxvk-3.1.1");
    insta::assert_snapshot!(
        "frame_cap_dxvk_3_1_1_60",
        shown(&wtm_plan::plan(&x).unwrap())
    );

    // D3DMetal (an import) for D3D12, with MetalFX ("DLSS → MetalFX").
    let mut d = inputs(&[GfxApi::D3d12], Bitness::X64);
    d.host.displays = vec![display(120)];
    import_d3dmetal(&mut d.installed);
    d.config.graphics.max_fps = eff(Some(60), recipe_layer(), "graphics.max_fps");
    d.config.graphics.metalfx = eff(true, Layer::User, "graphics.metalfx");
    insta::assert_snapshot!(
        "frame_cap_d3dmetal_60_metalfx",
        shown(&wtm_plan::plan(&d).unwrap())
    );

    // wined3d-GL has no cap of its own (it is Metal-paced through WineMetalGL, R30).
    let mut g = inputs(&[GfxApi::D3d9], Bitness::X86);
    g.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    insta::assert_snapshot!(
        "frame_cap_wined3d_gl_60",
        shown(&wtm_plan::plan(&g).unwrap())
    );
}

#[test]
fn frame_cap_is_a_divisor_of_the_refresh_rate() {
    let cap = |hz: u32, want: u32| {
        let mut i = d3d11();
        i.host.displays = vec![display(hz)];
        i.config.graphics.max_fps = eff(Some(want), Layer::User, "graphics.max_fps");
        wtm_plan::plan(&i)
            .unwrap()
            .env
            .get("DXMT_CONFIG")
            .unwrap()
            .to_owned()
    };
    assert_eq!(cap(120, 60), "d3d11.preferredMaxFrameRate=60");
    assert_eq!(
        cap(120, 50),
        "d3d11.preferredMaxFrameRate=40",
        "every third refresh"
    );
    assert_eq!(cap(120, 200), "d3d11.preferredMaxFrameRate=120");
    assert_eq!(cap(165, 60), "d3d11.preferredMaxFrameRate=55");
    assert_eq!(cap(60, 30), "d3d11.preferredMaxFrameRate=30");
    // No display facts: the value as asked.
    let mut i = d3d11();
    i.host.displays.clear();
    i.config.graphics.max_fps = eff(Some(50), Layer::User, "graphics.max_fps");
    assert_eq!(
        wtm_plan::plan(&i).unwrap().env.get("DXMT_CONFIG"),
        Some("d3d11.preferredMaxFrameRate=50")
    );
    // A recipe's own DXMT_CONFIG is merged with the cap, per option: its other options stay, and
    // the user's max_fps keeps the cap (the config's env comes last but never drops the cap).
    i.config.env.push(eff(
        EnvSetting {
            key: "DXMT_CONFIG".into(),
            value: Some("d3d11.metalSpatialUpscaleFactor=2.0".into()),
        },
        recipe_layer(),
        "env",
    ));
    assert_eq!(
        wtm_plan::plan(&i).unwrap().env.get("DXMT_CONFIG"),
        Some("d3d11.metalSpatialUpscaleFactor=2.0;d3d11.preferredMaxFrameRate=50")
    );
}

#[test]
fn metalfx_and_the_hud() {
    let mut i = d3d11();
    i.config.graphics.metalfx = eff(true, Layer::User, "graphics.metalfx");
    i.config.native_feel.hud = eff(true, Layer::User, "graphics.hud");
    insta::assert_snapshot!("metalfx_hud_dxmt", shown(&wtm_plan::plan(&i).unwrap()));
    // DXVK has no MetalFX path: nothing set for it.
    force(&mut i, GfxApi::D3d11, "dxvk-macos-1.10.3");
    let p = wtm_plan::plan(&i).unwrap();
    assert!(p.env.get("DXMT_METALFX_SPATIAL_SWAPCHAIN").is_none());
    assert!(p.env.get("D3DM_ENABLE_METALFX").is_none());
    assert_eq!(p.env.get("MTL_HUD_ENABLED"), Some("1"));
}

#[test]
fn the_steam_prefix_gets_the_same_deltas_per_launch() {
    // §9.6: in the shared Steam prefix the native-feel values are per-launch registry deltas;
    // the frame cap is environment and needs none.
    let c = catalog();
    let steam = steam_prefix(&c, SIKARUGIR, DrivePolicy::Open);
    let g = steam_game(
        588430,
        "Fallout Shelter",
        &steam_library(),
        "Fallout Shelter",
        "FalloutShelter.exe",
        DrmKind::Steamworks,
    );
    let mut i = steam_inputs(g);
    i.prefix = Some(steam);
    i.host.displays = vec![display(120)];
    i.config.native_feel.retina = eff(true, Layer::User, "native_feel.retina");
    i.config.graphics.max_fps = eff(Some(60), Layer::User, "graphics.max_fps");
    insta::assert_snapshot!(
        "steam_prefix_retina_cap",
        shown(&wtm_plan::plan(&i).unwrap())
    );
}

/// The mouse seam (M4 contracts A3, WP-4.1 task 10): `input.cursor_clipping` plans the Mac
/// Driver's `UseConfinementCursorClipping` only when a layer sets it; unset, no op at all.
#[test]
fn cursor_clipping_is_an_op_only_when_set() {
    let mut i = d3d11();
    let p = wtm_plan::plan(&i).unwrap();
    assert!(!format!("{:?}", p.prefix_ops).contains("UseConfinementCursorClipping"));
    i.config.native_feel.cursor_clipping = eff(Some(false), Layer::User, "input.cursor_clipping");
    let p = wtm_plan::plan(&i).unwrap();
    insta::assert_snapshot!("cursor_clipping_off", shown(&p));
    let ops = format!("{:?}", p.prefix_ops);
    assert!(ops.contains("UseConfinementCursorClipping"), "{ops}");
}
