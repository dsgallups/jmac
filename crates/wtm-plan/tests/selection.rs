//! Insta plan snapshots for every row of ARCHITECTURE §10.2 (on the real `catalog/`), plus the
//! assertions the MILESTONES WP-1.3b accept lines make through the CLI.

mod common;

use common::*;
use wtm_model::*;

fn planned(apis: &[GfxApi], bitness: Bitness) -> LaunchPlan {
    wtm_plan::plan(&inputs(apis, bitness)).unwrap()
}

macro_rules! row {
    ($name:ident, [$($api:ident),*], $bitness:ident) => {
        #[test]
        fn $name() {
            let p = planned(&[$(GfxApi::$api),*], Bitness::$bitness);
            insta::assert_snapshot!(stringify!($name), render(&p));
        }
    };
}

// §10.2, one snapshot per row (and per bitness where the row differs).
row!(row_d3d12_x64, [D3d12], X64);
row!(row_d3d12_x86, [D3d12], X86);
row!(row_d3d11_x64, [D3d11], X64);
row!(row_d3d11_x86, [D3d11], X86);
row!(row_d3d10_x64, [D3d10], X64);
row!(row_d3d10_x86, [D3d10], X86);
row!(row_d3d9_x64, [D3d9], X64);
row!(row_d3d9_x86, [D3d9], X86);
row!(row_d3d8_x86, [D3d8], X86);
row!(row_d3d7_x86, [D3d7], X86);
row!(row_ddraw_x86, [Ddraw], X86);
row!(row_opengl_x64, [OpenGl], X64);
row!(row_opengl_x86, [OpenGl], X86);
row!(row_vulkan_x64, [Vulkan], X64);
row!(row_vulkan_x86, [Vulkan], X86);
row!(row_console_tool, [], X64);

/// D3D12 x64 with the user's GPTK import: D3DMetal heads the chain (§10.2, §8.4).
#[test]
fn row_d3d12_x64_with_d3dmetal() {
    let mut i = inputs(&[GfxApi::D3d12], Bitness::X64);
    import_d3dmetal(&mut i.installed);
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&p)[0], "d3dmetal");
    assert_eq!(
        p.env.get("WINEESYNC"),
        Some("1"),
        "D3DMetal checks for esync"
    );
    let dyld = p.env.get("DYLD_FALLBACK_LIBRARY_PATH").unwrap();
    assert!(
        dyld.starts_with(&format!(
            "{DATA}/artifacts/imported/d3dmetal/3.0-d3d3d3d3/redist/lib/external:"
        )),
        "prepended to the provider's path: {dyld}"
    );
    insta::assert_snapshot!("row_d3d12_x64_with_d3dmetal", render(&p));
}

/// The engine profile row of §10.2: D3DMetal → the engine's DX11 switch → DXMT → vkd3d.
#[test]
fn row_d3d12_x64_unreal_engine_profile() {
    let mut i = inputs(&[GfxApi::D3d12], Bitness::X64);
    let engine = Layer::Engine("unreal5".into());
    i.config.graphics.chains.insert(
        GfxApi::D3d12,
        eff(
            vec![rid("d3dmetal"), rid("dxmt-0.80"), rid("vkd3d-wine")],
            engine.clone(),
            "graphics.d3d12",
        ),
    );
    i.config.graphics.api_switch = eff(vec!["-dx11".into()], engine, "graphics.api_switch");
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(
        chain_ids(&p),
        ["dxmt-0.80", "vkd3d-wine", "dxvk-macos-1.10.3"]
    );
    assert_eq!(p.chain[0].api_switch, ["-dx11"]);
    assert_eq!(
        p.program.args,
        ["-dx11"],
        "the switch reaches the command line"
    );
    assert!(
        p.chain[1].api_switch.is_empty(),
        "vkd3d renders D3D12 itself"
    );
    insta::assert_snapshot!("row_d3d12_x64_unreal_engine_profile", render(&p));
}

// --- the accept lines (MILESTONES WP-1.3b), at the planner level ------------------------------

#[test]
fn accept_d3d11_x64_heads_with_dxmt() {
    let p = planned(&[GfxApi::D3d11], Bitness::X64);
    assert_eq!(chain_ids(&p), ["dxmt-0.80", "dxvk-macos-1.10.3"]);
    assert_eq!(rejected(&p), [("d3dmetal".into(), "not_imported".into())]);
    assert_eq!(
        p.env.get("WINEDLLPATH_DXMT"),
        Some(format!("{DATA}/artifacts/renderers/dxmt-0.80-8f260e36/v0.80").as_str())
    );
    assert_eq!(p.chain[1].vulkan_driver, Some(rid("moltenvk-1.4.2")));
}

/// CCR-0R.2-2: D3D8/D3D9 are GL-first; wined3d-VK stays reachable as step 2.
#[test]
fn accept_d3d9_x86_is_gl_first() {
    let p = planned(&[GfxApi::D3d9], Bitness::X86);
    assert_eq!(chain_ids(&p), ["wined3d-gl", "wined3d-vk"]);
    assert_eq!(p.env.get("WINE_D3D_CONFIG"), Some("renderer=gl"));
    for api in [GfxApi::D3d8, GfxApi::D3d7] {
        let p = planned(&[api], Bitness::X86);
        assert_eq!(chain_ids(&p), ["wined3d-gl", "wined3d-vk"], "{api:?}");
    }
}

#[test]
fn accept_opengl_heads_with_winemetalgl() {
    let p = planned(&[GfxApi::OpenGl], Bitness::X64);
    assert_eq!(chain_ids(&p), ["winemetalgl-3.9.0", "apple-gl"]);
    // WINEDLLPATH to the module plus the four links (CCR-0.5-2).
    assert!(p.env.get("WINEDLLPATH").unwrap().ends_with("/module"));
    let links = p
        .prefix_ops
        .iter()
        .filter(|o| matches!(o, PrefixOp::Link(_)))
        .count();
    assert_eq!(links, 4);
}

#[test]
fn accept_d3d12_x86_heads_with_vkd3d() {
    let p = planned(&[GfxApi::D3d12], Bitness::X86);
    assert_eq!(chain_ids(&p), ["vkd3d-wine"]);
    assert_eq!(p.chain[0].vulkan_driver, Some(rid("moltenvk-1.4.2")));
    assert!(
        p.rejected.is_empty(),
        "D3DMetal is in the row's never list, not offered: {:?}",
        p.rejected
    );
}

/// A game that ships both D3D12 and D3D11 uses D3D11 unless D3DMetal is ready (§10.2).
#[test]
fn several_apis_prefer_d3d11_without_d3dmetal() {
    let p = planned(&[GfxApi::D3d12, GfxApi::D3d11], Bitness::X64);
    assert_eq!(chain_ids(&p)[0], "dxmt-0.80");
    let mut i = inputs(&[GfxApi::D3d12, GfxApi::D3d11], Bitness::X64);
    import_d3dmetal(&mut i.installed);
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&p)[0], "d3dmetal");
    // A recipe chain for D3D11 decides first.
    let mut i = inputs(&[GfxApi::D3d12, GfxApi::D3d11], Bitness::X64);
    import_d3dmetal(&mut i.installed);
    i.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(
            vec![rid("dxvk-macos-1.10.3")],
            recipe_layer(),
            "graphics.d3d11",
        ),
    );
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&p)[0], "dxvk-macos-1.10.3");
}

/// An experimental renderer is never auto-picked, even when experimental renderers are allowed
/// and installed: it must be named by a recipe or the user (§10.2). d9vk has no catalog renderer
/// yet (CCR-0.5-1), so naming it is a `not_installed` rejection.
#[test]
fn experimental_renderers_are_never_auto() {
    let c = catalog();
    let experimental: Vec<&str> = c
        .renderers
        .renderers
        .iter()
        .filter(|r| r.tier == Tier::Experimental)
        .map(|r| r.id.as_str())
        .collect();
    assert!(experimental.contains(&"dxvk-3.1.1"));
    for api in GfxApi::ALL {
        for bitness in [Bitness::X64, Bitness::X86] {
            for ok in [false, true] {
                let mut i = inputs(&[api], bitness);
                install_user_fetched(&c, &mut i.installed);
                i.config.graphics.experimental_ok =
                    eff(ok, Layer::User, "graphics.experimental_ok");
                let Ok(p) = wtm_plan::plan(&i) else { continue };
                for r in chain_ids(&p) {
                    assert!(
                        !experimental.contains(&r) && r != "d9vk",
                        "{api:?} {bitness:?} experimental_ok={ok}: {r} picked automatically"
                    );
                }
            }
        }
    }
    // Named by a recipe: refused while experimental renderers are off…
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X64);
    install_user_fetched(&c, &mut i.installed);
    i.config.graphics.chains.insert(
        GfxApi::D3d9,
        eff(
            vec![rid("d9vk"), rid("dxvk-3.1.1")],
            recipe_layer(),
            "graphics.d3d9",
        ),
    );
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&p), ["wined3d-gl", "wined3d-vk"]);
    assert_eq!(
        rejected(&p),
        [
            ("d9vk".into(), "not_installed".into()),
            ("dxvk-3.1.1".into(), "experimental".into())
        ]
    );
    // …and used, on its MoltenVK fork, once the user opts in.
    i.config.graphics.experimental_ok = eff(true, Layer::User, "graphics.experimental_ok");
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&p)[0], "dxvk-3.1.1");
    assert_eq!(p.chain[0].vulkan_driver, Some(rid("moltenvk-fork-1.4.3")));
}

/// The upstream lane (Gcenx 11.21): no CX prepend variables and no 32-bit wined3d (§10.3).
#[test]
fn upstream_lane_filters() {
    let i = inputs_on(&[GfxApi::D3d9], Bitness::X86, GCENX);
    let e = wtm_plan::plan(&i).unwrap_err();
    let wtm_plan::Error::Plan(PlanError::NoViableRenderer {
        api,
        rejected: dropped,
    }) = e
    else {
        panic!("{e:?}")
    };
    assert_eq!(api, GfxApi::D3d9);
    assert!(
        dropped
            .iter()
            .all(|r| matches!(&r.reason, RejectReason::LaneCaps { missing, .. } if missing == "wow64_wined3d_stable")),
        "{dropped:?}"
    );
    // x64 wined3d is fine there, and the prefix is a Server one.
    let p = wtm_plan::plan(&inputs_on(&[GfxApi::D3d9], Bitness::X64, GCENX)).unwrap();
    assert_eq!(chain_ids(&p), ["wined3d-gl", "wined3d-vk"]);
    assert_eq!(p.sync, SyncMode::Server);
    assert_eq!(p.env.get("WINEMSYNC"), None);
    // D3D11 on upstream: DXMT and D3DMetal lack macdrv_functions, the builtin DXVK lacks
    // WINEDLLPATH_DXVK;
    // a recipe that names the native DXVK makes it work (CCR-0.5-1).
    let mut i = inputs_on(&[GfxApi::D3d11], Bitness::X64, GCENX);
    let e = wtm_plan::plan(&i).unwrap_err();
    assert!(
        matches!(e, wtm_plan::Error::Plan(PlanError::NoViableRenderer { .. })),
        "{e:?}"
    );
    i.config.graphics.chains.insert(
        GfxApi::D3d11,
        eff(
            vec![rid("dxvk-macos-1.10.3-native")],
            recipe_layer(),
            "graphics.d3d11",
        ),
    );
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&p), ["dxvk-macos-1.10.3-native"]);
    assert_eq!(
        rejected(&p),
        [
            ("dxmt-0.80".into(), "lane_caps".into()),
            ("dxvk-macos-1.10.3".into(), "no_strategy".into()),
            // D3DMetal needs macdrv_functions before it needs an import.
            ("d3dmetal".into(), "lane_caps".into()),
        ]
    );
    insta::assert_snapshot!("upstream_d3d11_native_dxvk", render(&p));
}
