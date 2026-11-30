//! Launch-argument placeholders (fix/m3-small item 1): `{display.width}` and `{display.height}`
//! are filled from `host.displays[0]` in the units `RetinaMode` gives the game, in every program
//! that takes `launch.args` (a direct launch, `-applaunch`, the Steam client).

mod common;

use common::*;
use wtm_model::*;
use wtm_plan::Error;

/// The built-in panel as `wtm_sys::display` reports it: 1728x1117 points, 3456x2234 pixels.
fn builtin() -> DisplayInfo {
    DisplayInfo {
        id: 1,
        width: 1728,
        height: 1117,
        refresh_milli_hz: 120_000,
        builtin: true,
        pixel_width: 3456,
        pixel_height: 2234,
    }
}

/// An external 1x display (points = pixels).
fn external() -> DisplayInfo {
    DisplayInfo {
        id: 2,
        width: 2560,
        height: 1440,
        refresh_milli_hz: 165_000,
        builtin: false,
        pixel_width: 2560,
        pixel_height: 1440,
    }
}

fn borderless(i: &mut PlanInputs) {
    i.config.launch = eff(
        LaunchArgs {
            args: [
                "-windowed",
                "-noborder",
                "-w",
                "{display.width}",
                "-h",
                "{display.height}",
            ]
            .map(String::from)
            .to_vec(),
            ..LaunchArgs::default()
        },
        recipe_layer(),
        "launch.args",
    );
}

fn tail(p: &LaunchPlan, n: usize) -> Vec<&str> {
    let a = &p.program.args;
    a[a.len() - n..].iter().map(String::as_str).collect()
}

#[test]
fn display_placeholders_take_the_main_display_in_points() {
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X86);
    borderless(&mut i);
    // The main display comes first (`wtm_sys::display::displays`).
    i.host.displays = vec![builtin(), external()];
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(
        tail(&p, 6),
        ["-windowed", "-noborder", "-w", "1728", "-h", "1117"]
    );
    assert_eq!(wtm_plan::display_size(&i), Some((1728, 1117)));
    assert!(wtm_plan::uses_display(&i.config));
    assert_eq!(
        wtm_plan::launch_args(&i).unwrap(),
        ["-windowed", "-noborder", "-w", "1728", "-h", "1117"]
    );
    // The external display as the main one.
    i.host.displays = vec![external(), builtin()];
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(tail(&p, 4), ["-w", "2560", "-h", "1440"]);
}

#[test]
fn display_placeholders_follow_retina_mode() {
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X86);
    borderless(&mut i);
    i.host.displays = vec![builtin()];
    i.config.native_feel.retina = eff(true, Layer::User, "runtime.retina");
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(tail(&p, 4), ["-w", "3456", "-h", "2234"]);
    // A 1x display is the same size either way.
    i.host.displays = vec![external()];
    assert_eq!(wtm_plan::display_size(&i), Some((2560, 1440)));
    // A display recorded without a pixel size reads as its point size.
    i.host.displays = vec![DisplayInfo {
        pixel_width: 0,
        pixel_height: 0,
        ..builtin()
    }];
    assert_eq!(wtm_plan::display_size(&i), Some((1728, 1117)));
}

#[test]
fn display_placeholders_need_a_display_and_a_known_name() {
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X86);
    borderless(&mut i);
    assert!(i.host.displays.is_empty());
    let e = wtm_plan::plan(&i).unwrap_err();
    assert!(matches!(e, Error::NoDisplay { .. }), "{e:?}");
    let core: CoreError = e.into();
    assert_eq!(core.kind, ErrorKind::NotFound);
    assert!(core.message.contains("{display.width}"), "{}", core.message);
    // Without a placeholder nothing needs the display.
    i.config.launch.value.args = vec!["-windowed".into(), "{\"a\":1}".into()];
    assert!(!wtm_plan::uses_display(&i.config));
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(tail(&p, 2), ["-windowed", "{\"a\":1}"]);
    // A typo (the command line's: a recipe's is refused at lint time).
    i.host.displays = vec![builtin()];
    i.config.launch.value.args = vec!["{display.size}".into()];
    let e = wtm_plan::plan(&i).unwrap_err();
    assert!(matches!(e, Error::Placeholder { .. }), "{e:?}");
    assert_eq!(CoreError::from(e).kind, ErrorKind::InvalidInput);
}

#[test]
fn display_placeholders_reach_applaunch_and_the_steam_client() {
    let mut i = steam_inputs(steam_game(
        630,
        "Alien Swarm",
        &steam_library(),
        "Alien Swarm",
        "swarm.exe",
        DrmKind::Steamworks,
    ));
    i.prefix = Some(shipped_steam_prefix(&catalog(), SIKARUGIR));
    i.host.displays = vec![builtin()];
    borderless(&mut i);
    i.config.steam_launch = eff(SteamLaunch::Applaunch, recipe_layer(), "steam.launch");
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(p.program.args[..2], ["-applaunch", "630"]);
    assert_eq!(tail(&p, 4), ["-w", "1728", "-h", "1117"]);
    i.kind = SessionKind::SteamClient;
    i.config.launch.value.args = vec!["-silent".into(), "-w={display.width}".into()];
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(p.program.args, ["-silent", "-w=1728"]);
}
