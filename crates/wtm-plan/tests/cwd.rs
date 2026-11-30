//! A game's working directory is on a drive its prefix maps (fix/m3-small item 5; contract-changes
//! "M3 overnight: small" item 5). A Scoped prefix has no `z:`, so a working directory outside
//! every drive makes Wine print "could not open working directory" and start the program in
//! `C:\windows` instead (M3 sitting row 46a). The planner starts a game in its own folder: on the
//! drive that maps its install root (`d:`, or the drive op the plan adds), or on a Steam library
//! letter (`s:`) in the Steam prefix. A program without one (`-applaunch`) gets the supervisor's
//! `C:` (`wtm_supervisor`'s `prefix_cwd`).
//!
//! Regression guards: the planner already did this before fix/m3-small, whose change is the
//! supervisor's tool cwd. They pin it so a later change cannot move a game off its drive.

mod common;

use common::*;
use wtm_model::*;

/// Every host directory the launch's prefix maps to a drive: `c:` (its `drive_c`), the Scoped map
/// (or `/` for an `Open` prefix), the Steam library letters in the Steam prefix, and a drive the
/// plan maps for this launch.
fn mapped(i: &PlanInputs, p: &LaunchPlan) -> Vec<UnixPath> {
    let prefix = i.prefix.as_ref().unwrap();
    let mut out = vec![path(prefix.pfx.as_path().join("drive_c"))];
    match &prefix.meta.drives {
        DrivePolicy::Scoped { map } => out.extend(map.iter().map(|d| d.target.clone())),
        DrivePolicy::Open => out.push(path("/")),
    }
    if let (Some(s), true) = (&i.steam, p.steam.is_some()) {
        out.extend(s.library_drives.iter().map(|d| d.target.clone()));
    }
    for op in &p.prefix_ops {
        if let PrefixOp::Drive {
            target: Some(t), ..
        } = op
        {
            out.push(t.clone());
        }
    }
    out
}

fn assert_cwd_on_a_drive(i: &PlanInputs, p: &LaunchPlan) -> UnixPath {
    let cwd = p
        .program
        .cwd
        .clone()
        .expect("a game names its working directory");
    let drives = mapped(i, p);
    assert!(
        drives.iter().any(|d| cwd.starts_with(d)),
        "{cwd:?} is on none of {drives:?}"
    );
    cwd
}

#[test]
fn cwd_a_game_starts_in_its_folder_on_the_drive_that_maps_it() {
    let i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(assert_cwd_on_a_drive(&i, &p), path("/Games/app"));
    // The entry's own working directory, inside the install root.
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.game.as_mut().unwrap().install.as_mut().unwrap().entry.cwd =
        Some(RelPath::new("data").unwrap());
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(assert_cwd_on_a_drive(&i, &p), path("/Games/app/data"));
    // A Scoped prefix without the install drive gets one, and the game starts on it.
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.prefix.as_mut().unwrap().meta.drives = DrivePolicy::Scoped { map: vec![] };
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(assert_cwd_on_a_drive(&i, &p), path("/Games/app"));
}

#[test]
fn cwd_a_steam_title_starts_on_its_library_letter() {
    let mut i = steam_inputs(steam_game(
        588430,
        "Fallout Shelter",
        &steam_library(),
        "Fallout Shelter",
        "FalloutShelter.exe",
        DrmKind::Steamworks,
    ));
    i.prefix = Some(shipped_steam_prefix(&catalog(), SIKARUGIR));
    assert!(matches!(
        i.prefix.as_ref().unwrap().meta.drives,
        DrivePolicy::Scoped { .. }
    ));
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(p.program.exe.as_str().get(..2), Some("S:"));
    let cwd = assert_cwd_on_a_drive(&i, &p);
    assert!(cwd.starts_with(&steam_library()), "{cwd:?}");
    // `-applaunch` hands off to the client: no working directory of its own, so the supervisor
    // starts it on `C:`.
    i.config.steam_launch = eff(SteamLaunch::Applaunch, recipe_layer(), "steam.launch");
    let p = wtm_plan::plan(&i).unwrap();
    assert_eq!(p.program.cwd, None);
}
