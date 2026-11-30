//! The experimental tier toggle (WP-4.1 task 6, ARCHITECTURE §10.2, §10.4, §15.4): the
//! user-fetched VKD3D-Proton-MacOS 4.8 package and upstream DXVK 3.1.1, both on the MoltenVK fork.
//! Off by default; with the toggle a renderer the user names runs (with its fork driver), but none
//! is ever picked automatically; an export never takes one; a user-fetched archive counts only
//! once it is fetched.

mod common;

use common::*;
use wtm_model::*;

fn named(apis: &[GfxApi], api: GfxApi, renderer: &str, toggle: bool, fetched: bool) -> PlanInputs {
    let mut i = inputs(apis, Bitness::X64);
    if fetched {
        install_user_fetched(&catalog(), &mut i.installed);
    }
    if toggle {
        i.config.graphics.experimental_ok = eff(true, Layer::User, "graphics.experimental");
    }
    i.config
        .graphics
        .chains
        .insert(api, eff(vec![rid(renderer)], Layer::User, "graphics.chain"));
    i
}

fn reason(p: &LaunchPlan, renderer: &str) -> Option<String> {
    p.rejected
        .iter()
        .find(|r| r.renderer.as_str() == renderer)
        .map(|r| r.reason.key().to_owned())
}

#[test]
fn vkd3d_proton_runs_as_its_whole_package_on_the_fork_when_named_and_allowed() {
    let p = wtm_plan::plan(&named(
        &[GfxApi::D3d12],
        GfxApi::D3d12,
        "vkd3d-proton-macos-4.8",
        true,
        true,
    ))
    .unwrap();
    let head = p.chosen_choice().unwrap();
    assert_eq!(head.renderer.as_str(), "vkd3d-proton-macos-4.8");
    assert_eq!(head.why, Layer::User);
    assert_eq!(
        head.vulkan_driver.as_ref().map(RendererId::as_str),
        Some("moltenvk-fork-1.4.3")
    );
    assert!(
        p.env
            .get("VK_DRIVER_FILES")
            .unwrap()
            .ends_with("moltenvk-v4.8-universal/MoltenVK_icd.json"),
        "{:?}",
        p.env.get("VK_DRIVER_FILES")
    );
    // Its own dxgi, d3d11 and d3d10core with d3d12 and d3d12core (never Wine's dxgi, §10.2).
    let mut links: Vec<&str> = p
        .prefix_ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Link(l) => Some(l.name.as_str()),
            _ => None,
        })
        .collect();
    links.sort_unstable();
    assert_eq!(links, ["d3d10core", "d3d11", "d3d12", "d3d12core", "dxgi"]);
    let overrides = p.env.get("WINEDLLOVERRIDES").unwrap();
    assert!(
        overrides
            .split(';')
            .any(|e| e == "d3d10core,d3d11,d3d12,d3d12core,dxgi=n,b"),
        "{overrides}"
    );
    // The table's stable steps stay behind it.
    assert!(chain_ids(&p).contains(&"vkd3d-wine"));
}

#[test]
fn dxvk_3_1_1_runs_on_the_fork_for_d3d11_and_d3d9_when_named_and_allowed() {
    for (api, apis) in [
        (GfxApi::D3d11, [GfxApi::D3d11]),
        (GfxApi::D3d9, [GfxApi::D3d9]),
    ] {
        let p = wtm_plan::plan(&named(&apis, api, "dxvk-3.1.1", true, true)).unwrap();
        let head = p.chosen_choice().unwrap();
        assert_eq!(head.renderer.as_str(), "dxvk-3.1.1", "{api:?}");
        assert_eq!(
            head.vulkan_driver.as_ref().map(RendererId::as_str),
            Some("moltenvk-fork-1.4.3")
        );
        assert!(p.env.get("DXVK_STATE_CACHE_PATH").is_some());
    }
}

#[test]
fn the_toggle_is_off_by_default_and_never_auto_picks() {
    // Named but not allowed: rejected `experimental`, the stable chain runs.
    let p = wtm_plan::plan(&named(
        &[GfxApi::D3d12],
        GfxApi::D3d12,
        "vkd3d-proton-macos-4.8",
        false,
        true,
    ))
    .unwrap();
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "vkd3d-wine");
    assert_eq!(
        reason(&p, "vkd3d-proton-macos-4.8").as_deref(),
        Some("experimental")
    );
    assert!(
        !EffectiveConfig::builtin_defaults()
            .graphics
            .experimental_ok
            .value
    );
    // Allowed but not named: the table's chain, untouched.
    let mut i = inputs(&[GfxApi::D3d12], Bitness::X64);
    install_user_fetched(&catalog(), &mut i.installed);
    let plain = wtm_plan::plan(&i).unwrap();
    i.config.graphics.experimental_ok = eff(true, Layer::User, "graphics.experimental");
    let allowed = wtm_plan::plan(&i).unwrap();
    assert_eq!(chain_ids(&plain), chain_ids(&allowed));
    // Allowed and named, but never fetched: `not_installed` (user-fetched, never auto-downloaded).
    let p = wtm_plan::plan(&named(
        &[GfxApi::D3d11],
        GfxApi::D3d11,
        "dxvk-3.1.1",
        true,
        false,
    ))
    .unwrap();
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert_eq!(reason(&p, "dxvk-3.1.1").as_deref(), Some("not_installed"));
}

#[test]
fn exports_never_take_an_experimental_renderer() {
    for mode in [ExportMode::Standalone, ExportMode::Linked] {
        let mut i = named(
            &[GfxApi::D3d12],
            GfxApi::D3d12,
            "vkd3d-proton-macos-4.8",
            true,
            true,
        );
        i.kind = SessionKind::Export(mode);
        let p = wtm_plan::plan(&i).unwrap();
        assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "vkd3d-wine");
        assert_eq!(
            reason(&p, "vkd3d-proton-macos-4.8").as_deref(),
            Some("licence"),
            "{mode:?}"
        );
        // Nor the fork driver for a stable renderer.
        assert!(
            !p.env
                .get("VK_DRIVER_FILES")
                .unwrap_or_default()
                .contains("moltenvk-v4.8"),
            "{mode:?}"
        );
    }
}
