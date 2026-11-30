//! Steam-aware planning (WP-3.9): Steam-prefix routing and `SteamNeeds` (§10.3 rule 1, §12.2
//! steps 8 and 10, §12.3), DOS-path programs on every drive kind (§9.4, §9.6), per-launch
//! registry deltas in the shared prefix (§9.6, §11.4), the reroute after `SteamNotReady` (§7.6,
//! §10.5), and the wined3d-GL frame cap (R30).
//!
//! The acceptance filter of MILESTONES WP-3.9 selects these by name: `steam_`, `dos_path_`,
//! `reg_delta_`, `reroute_`, `frame_cap_wined3d_gl`.

mod common;

use common::*;
use std::collections::BTreeMap;
use wtm_model::*;
use wtm_plan::{FrameCap, OutcomeFacts, Placement};

fn plan(i: &PlanInputs) -> LaunchPlan {
    wtm_plan::plan(i).unwrap()
}

fn fallout_shelter() -> GameView {
    steam_game(
        588430,
        "Fallout Shelter",
        &steam_library(),
        "Fallout Shelter",
        "FalloutShelter.exe",
        DrmKind::Steamworks,
    )
}

fn red_eclipse() -> GameView {
    steam_game(
        967460,
        "Red Eclipse 2",
        &steam_library(),
        "Red Eclipse 2",
        "bin/amd64/redeclipse.exe",
        DrmKind::None,
    )
}

/// Routes `i` and puts the prefix the route names in place (the Steam prefix, or the game's own
/// `g-<slug>-<rt8>` as `prefix create` lays it out), as the library service does.
fn routed(mut i: PlanInputs) -> (wtm_plan::Route, PlanInputs) {
    let c = catalog();
    let r = wtm_plan::route(&i).unwrap();
    let game = i.game.clone().unwrap();
    let prefix = match &r.steam_prefix {
        Some(id) => {
            let p = shipped_steam_prefix(&c, SIKARUGIR);
            assert_eq!(&p.meta.id, id);
            p
        }
        None => game_prefix(&c, r.runtime.id.as_str(), &game, r.sync),
    };
    i.prefix = Some(prefix);
    (r, i)
}

fn regs(p: &LaunchPlan) -> Vec<&RegOp> {
    p.prefix_ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Registry(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn links(p: &LaunchPlan) -> Vec<&DllLink> {
    p.prefix_ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Link(l) => Some(l),
            _ => None,
        })
        .collect()
}

// --- steam_: routing and Steam needs -------------------------------------------------------------

#[test]
fn steam_steamworks_title_routes_to_the_steam_prefix_on_its_lane() {
    let i = steam_inputs(fallout_shelter());
    assert_eq!(wtm_plan::placement(&i), Placement::SteamPrefix);
    let r = wtm_plan::route(&i).unwrap();
    let sp = shipped_steam_prefix(&catalog(), SIKARUGIR);
    assert_eq!(r.steam_prefix.as_ref(), Some(&sp.meta.id));
    assert_eq!(r.runtime.id.as_str(), SIKARUGIR);
    assert_eq!(r.lane.as_str(), "cx");
    assert_eq!(r.sync, SyncMode::Msync);

    let (_, i) = routed(i);
    let p = plan(&i);
    assert_eq!(p.prefix, sp.meta.id);
    assert_eq!(
        p.steam,
        Some(SteamNeeds {
            appid: 588430,
            gate: true,
            launch: SteamLaunch::Direct,
            cloud: CloudPolicy::ViaApi,
        })
    );
    assert_eq!(p.env.get("SteamAppId"), Some("588430"));
    assert_eq!(p.env.get("SteamGameId"), Some("588430"));
    assert_eq!(wtm_plan::cloud_policy(&i), Some(CloudPolicy::ViaApi));
}

#[test]
fn steam_lane_is_fixed_for_steam_prefix_titles() {
    // A recipe that pins another lane conflicts with the Steam prefix's (§10.3 rule 1).
    let mut i = steam_inputs(fallout_shelter());
    i.config.lane = eff(
        LanePreference {
            lane: LaneId::new("upstream").unwrap(),
            runtime: None,
        },
        recipe_layer(),
        "runtime.lane",
    );
    assert!(matches!(
        wtm_plan::route(&i),
        Err(wtm_plan::Error::Plan(PlanError::LaneConflict { .. }))
    ));
    // The same pin for a DRM-free title just routes it there (D3D9: viable on upstream).
    let mut j = steam_inputs(red_eclipse());
    j.scan = Some(scan(&[GfxApi::D3d9], Bitness::X64));
    j.config.lane = i.config.lane.clone();
    let r = wtm_plan::route(&j).unwrap();
    assert_eq!(r.lane.as_str(), "upstream");
    assert_eq!(r.steam_prefix, None);
}

#[test]
fn steam_drm_free_title_gets_its_own_scoped_prefix() {
    let i = steam_inputs(red_eclipse());
    assert_eq!(wtm_plan::placement(&i), Placement::OwnPrefix);
    let (r, i) = routed(i);
    assert_eq!(r.steam_prefix, None);
    let p = plan(&i);
    assert!(
        p.prefix.as_str().starts_with("g-red-eclipse-2-"),
        "{}",
        p.prefix
    );
    assert_eq!(p.steam, None, "no client, no gate");
    assert_eq!(p.env.get("SteamAppId"), None);
    assert_eq!(
        p.program.exe.as_str(),
        "D:\\bin\\amd64\\redeclipse.exe",
        "a Scoped prefix starts the game from d:"
    );
    assert_eq!(wtm_plan::cloud_policy(&i), Some(CloudPolicy::NotSynced));
}

/// A Steamworks title a recipe runs without the client: no gate, but `SteamAppId`, or
/// `SteamAPI_RestartAppIfNecessary` would hand it to Steam.
#[test]
fn steam_steamworks_title_run_without_the_client_keeps_its_app_id() {
    let mut g = red_eclipse();
    g.drm = DrmKind::Steamworks;
    let mut i = steam_inputs(g);
    assert_eq!(wtm_plan::placement(&i), Placement::SteamPrefix);
    i.config.needs_steam_client = eff(false, recipe_layer(), "runtime.needs_steam_client");
    assert_eq!(wtm_plan::placement(&i), Placement::OwnPrefix);
    let (r, i) = routed(i);
    assert_eq!(r.steam_prefix, None);
    let p = plan(&i);
    assert!(
        p.prefix.as_str().starts_with("g-red-eclipse-2-"),
        "{}",
        p.prefix
    );
    assert_eq!(p.steam, None, "no client, no gate");
    assert_eq!(p.env.get("SteamAppId"), Some("967460"));
    assert_eq!(p.env.get("SteamGameId"), Some("967460"));
    assert_eq!(wtm_plan::cloud_policy(&i), Some(CloudPolicy::NotSynced));
    // A tool in that prefix is not the game.
    let mut tool = i.clone();
    tool.kind = SessionKind::Tool(WineTool::Cmd(vec!["exit".into()]));
    assert_eq!(wtm_plan::plan(&tool).unwrap().env.get("SteamAppId"), None);
}

#[test]
fn steam_steamstub_in_the_scan_routes_to_the_steam_prefix() {
    // The pre-download scan could not tell (`unknown`); the installed scan found `.bind`.
    let mut g = red_eclipse();
    g.drm = DrmKind::Unknown;
    let mut i = steam_inputs(g);
    i.scan.as_mut().unwrap().drm = Some(DrmKind::SteamStub);
    assert_eq!(wtm_plan::placement(&i), Placement::SteamPrefix);
    let n = wtm_plan::needs_steam_client(&i);
    assert!(n.value);
    assert_eq!(n.layer, Layer::Global);
    assert_eq!(n.origin, Origin::new("scan", "drm"));
}

#[test]
fn steam_api_in_a_local_game_never_routes_to_the_steam_prefix() {
    // A program the user picked that ships `steam_api.dll` has no app id: no client launch.
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.game.as_mut().unwrap().drm = DrmKind::Steamworks;
    i.scan.as_mut().unwrap().drm = Some(DrmKind::Steamworks);
    i.steam = Some(steam_view(&shipped_steam_prefix(&catalog(), SIKARUGIR)));
    assert_eq!(wtm_plan::placement(&i), Placement::OwnPrefix);
    assert_eq!(wtm_plan::cloud_policy(&i), None, "not a Steam title");
    let p = plan(&i);
    assert_eq!(p.steam, None);
    assert!(p.prefix.as_str().starts_with("g-app-"));
}

#[test]
fn steam_needs_client_from_a_recipe_wins_over_the_drm_either_way() {
    // A Steamworks title whose recipe says it runs without the client (steam_api only for
    // achievements): its own prefix.
    let mut i = steam_inputs(fallout_shelter());
    i.config.needs_steam_client = eff(false, recipe_layer(), "runtime.needs_steam_client");
    assert_eq!(wtm_plan::placement(&i), Placement::OwnPrefix);
    assert_eq!(wtm_plan::route(&i).unwrap().steam_prefix, None);
    // A DRM-free title whose recipe says it needs the client: the Steam prefix.
    let mut j = steam_inputs(red_eclipse());
    j.config.needs_steam_client = eff(true, recipe_layer(), "runtime.needs_steam_client");
    assert_eq!(wtm_plan::placement(&j), Placement::SteamPrefix);
    let (_, j) = routed(j);
    let p = plan(&j);
    assert!(p.steam.as_ref().is_some_and(|s| s.gate));
    assert_eq!(
        p.program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Red Eclipse 2\\bin\\amd64\\redeclipse.exe"
    );
}

#[test]
fn steam_applaunch_hands_the_game_to_the_client() {
    let mut i = steam_inputs(fallout_shelter());
    i.config.steam_launch = eff(SteamLaunch::Applaunch, recipe_layer(), "steam.launch");
    i.config.launch = eff(
        LaunchArgs {
            args: vec!["-popupwindow".into()],
            ..LaunchArgs::default()
        },
        recipe_layer(),
        "launch",
    );
    let (_, mut i) = routed(i);
    i.shim = Some(ShimRef {
        bundle: path(format!("{DATA}/shims/fallout-shelter-67e29fb3.app")),
        executable: path(format!(
            "{DATA}/shims/fallout-shelter-67e29fb3.app/Contents/MacOS/fallout-shelter"
        )),
        bundle_id: "io.github.dsgallups.jmac.lib.fallout-shelter".into(),
    });
    let p = plan(&i);
    let s = p.steam.as_ref().unwrap();
    assert_eq!(s.launch, SteamLaunch::Applaunch);
    assert_eq!(s.cloud, CloudPolicy::ViaApplaunch);
    assert!(
        s.gate,
        "the client must be signed in before it can launch the game"
    );
    assert_eq!(p.program.exe.as_str(), wtm_model::STEAM_EXE_DOS);
    assert_eq!(p.program.args, ["-applaunch", "588430", "-popupwindow"]);
    assert_eq!(p.program.cwd, None);
    assert_eq!(
        p.launch_model,
        LaunchModel::Plain,
        "the hand-off process carries no game identity"
    );
    assert_eq!(wtm_plan::cloud_policy(&i), Some(CloudPolicy::ViaApplaunch));
    // The same title with a direct spawn keeps its shim.
    i.config.steam_launch = eff(SteamLaunch::Direct, recipe_layer(), "steam.launch");
    let p = plan(&i);
    assert!(matches!(p.launch_model, LaunchModel::DirectShim { .. }));
    assert_eq!(p.program.args, ["-popupwindow"]);
}

#[test]
fn steam_title_without_a_steam_prefix_view_cannot_route() {
    let mut i = steam_inputs(fallout_shelter());
    i.steam = None;
    assert!(matches!(
        wtm_plan::route(&i),
        Err(wtm_plan::Error::Plan(PlanError::PrefixMissing))
    ));
}

#[test]
fn steam_needs_only_for_games_in_the_steam_prefix() {
    // A Steamworks title planned in a game prefix (the caller's choice) has no Steam needs: the
    // gate belongs to the Steam prefix (§7.4 step 4).
    let i = steam_inputs(fallout_shelter());
    let c = catalog();
    let mut j = i.clone();
    j.prefix = Some(game_prefix(
        &c,
        SIKARUGIR,
        j.game.as_ref().unwrap(),
        SyncMode::Msync,
    ));
    assert_eq!(plan(&j).steam, None);
    // A tool in the Steam prefix has none either.
    let (_, mut k) = routed(i);
    k.kind = SessionKind::Tool(WineTool::Wineboot(WinebootMode::Update));
    assert_eq!(plan(&k).steam, None);
}

// --- dos_path_: programs by DOS path ------------------------------------------------------------

#[test]
fn dos_path_scoped_game_prefix_starts_from_d() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let g = i.game.as_mut().unwrap();
    g.install.as_mut().unwrap().entry.exe = RelPath::new("bin/x64/Game.exe").unwrap();
    let p = plan(&i);
    assert_eq!(p.program.exe.as_str(), "D:\\bin\\x64\\Game.exe");
    assert_eq!(p.program.cwd, Some(path("/Games/app/bin/x64")));
    assert!(p.prefix_ops.is_empty(), "d: already maps the install root");
}

#[test]
fn dos_path_moves_d_when_the_install_root_moved() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.prefix.as_mut().unwrap().meta.drives = DrivePolicy::Scoped {
        map: vec![DriveMap {
            letter: DriveLetter::D,
            target: path("/Games/old-place"),
        }],
    };
    let p = plan(&i);
    assert_eq!(p.program.exe.as_str(), "D:\\app.exe");
    assert_eq!(
        p.prefix_ops,
        [PrefixOp::Drive {
            letter: DriveLetter::D,
            target: Some(path("/Games/app")),
        }]
    );
    // A sibling whose name only starts like the root is not "inside" it.
    i.prefix.as_mut().unwrap().meta.drives = DrivePolicy::Scoped {
        map: vec![DriveMap {
            letter: DriveLetter::D,
            target: path("/Games/ap"),
        }],
    };
    assert_eq!(plan(&i).prefix_ops.len(), 1);
}

#[test]
fn dos_path_on_each_steam_library_letter() {
    // In an Open Steam prefix the library letter wins over `z:`. In a Scoped one (the shipped
    // policy, R20) it is the only drive the game is on, whether the library plans a prefix not
    // made yet (`Scoped { map: [] }`, the letters from `SteamPrefixView`) or a made one.
    let c = catalog();
    let unmade = DrivePolicy::Scoped { map: vec![] };
    for drives in [DrivePolicy::Open, unmade, steam_drives(&c, SIKARUGIR)] {
        let sp = steam_prefix(&c, SIKARUGIR, drives.clone());
        for (library, letter) in [(steam_library(), 'S'), (external_library(), 'T')] {
            let g = steam_game(
                356670,
                "Spooky's Jump Scare Mansion",
                &library,
                "Spooky's Jump Scare Mansion",
                "Spooky's Jump Scare Mansion.exe",
                DrmKind::Steamworks,
            );
            let mut i = steam_inputs(g);
            i.prefix = Some(sp.clone());
            let p = plan(&i);
            assert_eq!(
                p.program.exe.as_str(),
                format!(
                    "{letter}:\\SteamLibrary\\steamapps\\common\\Spooky's Jump Scare Mansion\\Spooky's Jump Scare Mansion.exe"
                ),
                "the library letter, with {drives:?}"
            );
            assert!(
                !p.prefix_ops
                    .iter()
                    .any(|o| matches!(o, PrefixOp::Drive { .. })),
                "the shared prefix never gets a per-launch drive"
            );
        }
    }
}

#[test]
fn dos_path_open_steam_prefix_falls_back_to_z() {
    let c = catalog();
    let g = steam_game(
        588430,
        "Fallout Shelter",
        &path("/Users/test/Games"),
        "Fallout Shelter",
        "FalloutShelter.exe",
        DrmKind::Steamworks,
    );
    let mut i = steam_inputs(g);
    i.prefix = Some(steam_prefix(&c, SIKARUGIR, DrivePolicy::Open));
    let p = plan(&i);
    assert_eq!(
        p.program.exe.as_str(),
        "Z:\\Users\\test\\Games\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"
    );
}

#[test]
fn dos_path_scoped_steam_prefix_refuses_a_game_outside_its_libraries() {
    // R20's Scoped Steam prefix: `c:` and the library letters only, no `z:`.
    let c = catalog();
    let scoped = DrivePolicy::Scoped { map: vec![] };
    let inside = {
        let mut i = steam_inputs(fallout_shelter());
        i.prefix = Some(steam_prefix(&c, SIKARUGIR, scoped.clone()));
        i
    };
    assert_eq!(
        plan(&inside).program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"
    );
    let g = steam_game(
        588430,
        "Fallout Shelter",
        &path("/Users/test/Elsewhere"),
        "Fallout Shelter",
        "FalloutShelter.exe",
        DrmKind::Steamworks,
    );
    let mut i = steam_inputs(g);
    i.prefix = Some(steam_prefix(&c, SIKARUGIR, scoped));
    match wtm_plan::plan(&i) {
        Err(wtm_plan::Error::NotOnADrive { prefix, exe }) => {
            assert!(prefix.as_str().starts_with("steam-local-"));
            assert!(exe.as_str().ends_with("FalloutShelter.exe"));
        }
        other => panic!("expected NotOnADrive, got {other:?}"),
    }
    let e: CoreError = wtm_plan::plan(&i).unwrap_err().into();
    assert_eq!(e.kind, ErrorKind::NotFound);
}

#[test]
fn dos_path_most_specific_drive_wins() {
    // A library folder inside another mapped directory: its own letter, not the outer one.
    let c = catalog();
    let mut sp = steam_prefix(&c, SIKARUGIR, DrivePolicy::Open);
    sp.meta.drives = DrivePolicy::Scoped {
        map: vec![DriveMap {
            letter: DriveLetter::new('e').unwrap(),
            target: path("/Volumes/Games"),
        }],
    };
    let g = steam_game(
        630,
        "Alien Swarm",
        &external_library(),
        "Alien Swarm",
        "swarm.exe",
        DrmKind::Steamworks,
    );
    let mut i = steam_inputs(g);
    i.prefix = Some(sp);
    assert_eq!(
        plan(&i).program.exe.as_str(),
        "T:\\SteamLibrary\\steamapps\\common\\Alien Swarm\\swarm.exe"
    );
}

#[test]
fn dos_path_keeps_spaces_unicode_and_the_replaced_exe_directory() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let g = i.game.as_mut().unwrap();
    let inst = g.install.as_mut().unwrap();
    inst.root = path("/Games/Ōkami HD");
    inst.entry.exe = RelPath::new("Launcher/Start Game.exe").unwrap();
    let pre = i.prefix.as_mut().unwrap();
    pre.meta.drives = DrivePolicy::Scoped {
        map: vec![DriveMap {
            letter: DriveLetter::D,
            target: path("/Games/Ōkami HD"),
        }],
    };
    i.config.launch = eff(
        LaunchArgs {
            replace_exe: [("start game.exe".to_owned(), "okami.exe".to_owned())]
                .into_iter()
                .collect(),
            ..LaunchArgs::default()
        },
        recipe_layer(),
        "launch.replace_exe",
    );
    let p = plan(&i);
    assert_eq!(p.program.exe.as_str(), "D:\\Launcher\\okami.exe");
    assert_eq!(p.program.cwd, Some(path("/Games/Ōkami HD/Launcher")));
}

// --- reg_delta_: per-launch registry deltas -----------------------------------------------------

type Registry = BTreeMap<(String, String), RegData>;

/// A per-title change to the config (recipe or user layer).
type Tweak = Box<dyn Fn(&mut EffectiveConfig)>;

/// The template profile's `Global` native-feel values (§9.1 step 3, §11.4).
fn template_registry() -> Registry {
    let mut r = Registry::new();
    for (v, d) in [
        ("LeftOptionIsAlt", "y"),
        ("RightOptionIsAlt", "y"),
        ("LeftCommandIsCtrl", "n"),
        ("RightCommandIsCtrl", "n"),
        ("RetinaMode", "n"),
    ] {
        r.insert(
            ("Software\\Wine\\Mac Driver".into(), v.into()),
            RegData::Sz(d.into()),
        );
    }
    r.insert(
        ("Control Panel\\Desktop".into(), "LogPixels".into()),
        RegData::Dword(96),
    );
    r
}

/// What `wtm_prefix::reconcile` leaves (ARCHITECTURE §9.2, WP-1.2): registry ops the new list
/// drops go back to the template profile's value, the list's ops are applied, and the list
/// becomes the prefix's `AppliedState`.
fn reconcile(prefix: &mut InstalledPrefix, reg: &mut Registry, desired: &[PrefixOp]) {
    let profile = template_registry();
    for op in &prefix.meta.applied.ops {
        if let PrefixOp::Registry(r) = op
            && !desired.contains(op)
        {
            let k = (r.key.clone(), r.value.clone());
            match profile.get(&k) {
                Some(v) => reg.insert(k, v.clone()),
                None => reg.remove(&k),
            };
        }
    }
    for op in desired {
        if let PrefixOp::Registry(r) = op {
            let k = (r.key.clone(), r.value.clone());
            match &r.data {
                Some(d) => reg.insert(k, d.clone()),
                None => reg.remove(&k),
            };
        }
    }
    prefix.meta.applied.ops = desired.to_vec();
}

fn mac_driver(reg: &Registry, v: &str) -> String {
    match reg.get(&("Software\\Wine\\Mac Driver".to_owned(), v.to_owned())) {
        Some(RegData::Sz(s)) => s.clone(),
        other => format!("{other:?}"),
    }
}

fn log_pixels(reg: &Registry) -> Option<u32> {
    match reg.get(&("Control Panel\\Desktop".to_owned(), "LogPixels".to_owned())) {
        Some(RegData::Dword(d)) => Some(*d),
        _ => None,
    }
}

#[test]
fn reg_delta_default_path_has_none() {
    let p = plan(&inputs(&[GfxApi::D3d11], Bitness::X64));
    assert!(regs(&p).is_empty());
    let (_, i) = routed(steam_inputs(fallout_shelter()));
    assert!(plan(&i).prefix_ops.is_empty(), "nor in the Steam prefix");
}

#[test]
fn reg_delta_retina_sets_retina_and_192_dpi_and_stays_desired() {
    let mut i = inputs(&[GfxApi::D3d11], Bitness::X64);
    i.config.native_feel.retina = eff(true, Layer::User, "runtime.retina");
    let mut reg = template_registry();
    for launch in 0..3 {
        let p = plan(&i);
        let r = regs(&p);
        assert_eq!(r.len(), 2, "launch {launch}: {r:?}");
        assert_eq!(r[0].value, "RetinaMode");
        assert_eq!(r[0].data, Some(RegData::Sz("y".into())));
        assert_eq!(r[1].value, "LogPixels");
        assert_eq!(
            r[1].data,
            Some(RegData::Dword(192)),
            "Retina implies 192 dpi"
        );
        // Applied values stay in the list: a dropped one would be undone by the next reconcile.
        let ops = p.prefix_ops.clone();
        reconcile(i.prefix.as_mut().unwrap(), &mut reg, &ops);
        assert_eq!(mac_driver(&reg, "RetinaMode"), "y", "launch {launch}");
        assert_eq!(log_pixels(&reg), Some(192), "launch {launch}");
    }
    // Back to the defaults: nothing is desired, and reconcile returns the template's values.
    i.config.native_feel.retina = EffectiveConfig::builtin_defaults().native_feel.retina;
    let p = plan(&i);
    assert!(regs(&p).is_empty());
    let ops = p.prefix_ops.clone();
    reconcile(i.prefix.as_mut().unwrap(), &mut reg, &ops);
    assert_eq!(reg, template_registry());
}

#[test]
fn reg_delta_follows_each_launch_in_the_shared_steam_prefix() {
    // Three titles launch one after the other into the Steam prefix, whose server stays up with
    // the client (§9.6): each process must read its own values, so each plan states them and the
    // previous title's are undone.
    let c = catalog();
    let mut sp = shipped_steam_prefix(&c, SIKARUGIR);
    let mut reg = template_registry();
    let spooky = steam_game(
        356670,
        "Spooky's Jump Scare Mansion",
        &steam_library(),
        "Spooky's Jump Scare Mansion",
        "Spooky's Jump Scare Mansion.exe",
        DrmKind::Steamworks,
    );
    let swarm = steam_game(
        630,
        "Alien Swarm",
        &steam_library(),
        "Alien Swarm",
        "swarm.exe",
        DrmKind::Steamworks,
    );
    let sequence: Vec<(GameView, Tweak)> = vec![
        (
            fallout_shelter(),
            Box::new(|c: &mut EffectiveConfig| {
                c.native_feel.retina = eff(true, recipe_layer(), "runtime.retina");
            }),
        ),
        (spooky, Box::new(|_: &mut EffectiveConfig| {})),
        (
            swarm,
            Box::new(|c: &mut EffectiveConfig| {
                c.native_feel.command_is_ctrl = eff(true, Layer::User, "input.command_is_ctrl");
                c.native_feel.option_is_alt = eff(false, Layer::User, "input.option_is_alt");
                c.native_feel.log_pixels = eff(120, Layer::User, "runtime.dpi");
            }),
        ),
    ];
    let expect = [
        // (RetinaMode, LogPixels, OptionIsAlt, CommandIsCtrl)
        ("y", 192, "y", "n"),
        ("n", 96, "y", "n"),
        ("n", 120, "n", "y"),
    ];
    for ((game, tweak), want) in sequence.into_iter().zip(expect) {
        let mut i = steam_inputs(game);
        tweak(&mut i.config);
        i.prefix = Some(sp.clone());
        let p = plan(&i);
        assert!(
            p.prefix_ops
                .iter()
                .all(|o| matches!(o, PrefixOp::Registry(_))),
            "only registry deltas in the shared prefix: {:?}",
            p.prefix_ops
        );
        let ops = p.prefix_ops.clone();
        reconcile(&mut sp, &mut reg, &ops);
        let title = &i.game.as_ref().unwrap().title;
        assert_eq!(mac_driver(&reg, "RetinaMode"), want.0, "{title}");
        assert_eq!(log_pixels(&reg), Some(want.1), "{title}");
        assert_eq!(mac_driver(&reg, "LeftOptionIsAlt"), want.2, "{title}");
        assert_eq!(mac_driver(&reg, "RightOptionIsAlt"), want.2, "{title}");
        assert_eq!(mac_driver(&reg, "LeftCommandIsCtrl"), want.3, "{title}");
        assert_eq!(mac_driver(&reg, "RightCommandIsCtrl"), want.3, "{title}");
    }
}

#[test]
fn reg_delta_ops_are_user_hive_mac_driver_and_desktop_keys() {
    let mut i = steam_inputs(fallout_shelter());
    i.config.native_feel.retina = eff(true, recipe_layer(), "runtime.retina");
    i.config.native_feel.command_is_ctrl = eff(true, Layer::User, "input.command_is_ctrl");
    let (_, i) = routed(i);
    let p = plan(&i);
    let r = regs(&p);
    assert_eq!(
        r.iter()
            .map(|r| format!("{}\\{}", r.key, r.value))
            .collect::<Vec<_>>(),
        [
            "Software\\Wine\\Mac Driver\\RetinaMode",
            "Control Panel\\Desktop\\LogPixels",
            "Software\\Wine\\Mac Driver\\LeftCommandIsCtrl",
            "Software\\Wine\\Mac Driver\\RightCommandIsCtrl",
        ]
    );
    assert!(r.iter().all(|r| r.hive == Hive::User));
}

// --- reroute_: after SteamNotReady --------------------------------------------------------------

fn sigs() -> wtm_model::catalog::SignaturesFile {
    catalog().signatures
}

/// The launch of a DRM-free routed Steam title that then ended `SteamNotReady`.
fn failed_drm_free_launch() -> (PlanInputs, LaunchPlan) {
    let (_, i) = routed(steam_inputs(red_eclipse()));
    let p = plan(&i);
    assert!(p.prefix.as_str().starts_with("g-"));
    (i, p)
}

#[test]
fn reroute_after_steam_not_ready_plans_the_steam_prefix() {
    let (mut i, from) = failed_drm_free_launch();
    // One attempt already ran in the game's own prefix.
    i.cursor.attempts.push(Attempt {
        chosen: 0,
        renderer: from.chain[0].renderer.clone(),
        outcome: Outcome::SteamNotReady,
    });
    let s = sigs();
    let a = wtm_plan::advance(
        &from,
        &FallbackCursor::default(),
        &OutcomeFacts {
            outcome: &Outcome::SteamNotReady,
            elapsed: Millis::from_secs(2),
            signatures: &s,
        },
    );
    assert_eq!(a, Advance::RerouteToSteam);
    let sp = shipped_steam_prefix(&catalog(), SIKARUGIR);
    let r = wtm_plan::reroute_to_steam(&i, &from, &sp).unwrap();
    assert_eq!(r.from, from.prefix);
    assert_eq!(r.to, sp.meta.id);
    assert_eq!(
        r.migrate_saves(),
        JobKind::MigrateSaves {
            from: from.prefix.clone(),
            to: sp.meta.id.clone(),
        }
    );
    let p = &r.plan;
    assert_eq!(p.prefix, sp.meta.id);
    assert!(
        p.steam
            .as_ref()
            .is_some_and(|s| s.gate && s.appid == 967460)
    );
    assert_eq!(
        p.program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Red Eclipse 2\\bin\\amd64\\redeclipse.exe"
    );
    assert_eq!(
        p.chosen, 0,
        "the renderer chain does not advance on a reroute"
    );
    assert_eq!(p.chain[0].renderer, from.chain[0].renderer);
    assert!(r.inputs.cursor.attempts.is_empty());
    let n = &r.inputs.config.needs_steam_client;
    assert!(n.value);
    assert_eq!(n.layer, Layer::Learned);
    assert_eq!(
        n.origin,
        Origin::new("learned", "runtime.needs_steam_client")
    );
    // Later launches with the learned value route there by themselves.
    assert_eq!(wtm_plan::placement(&r.inputs), Placement::SteamPrefix);
    let mut later = r.inputs.clone();
    later.prefix = None;
    assert_eq!(
        wtm_plan::route(&later).unwrap().steam_prefix,
        Some(sp.meta.id.clone())
    );
    // The rerouted plan is a plan of its own inputs.
    assert_eq!(p.provenance.inputs_hash, wtm_plan::inputs_hash(&r.inputs));
    // And a SteamNotReady there keeps the plan (the client was not ready).
    let again = wtm_plan::advance(
        p,
        &FallbackCursor::default(),
        &OutcomeFacts {
            outcome: &Outcome::SteamNotReady,
            elapsed: Millis::from_secs(2),
            signatures: &s,
        },
    );
    assert_eq!(again, Advance::Keep);
}

#[test]
fn reroute_refuses_what_is_not_a_reroute() {
    let sp = shipped_steam_prefix(&catalog(), SIKARUGIR);
    // Not a Steam title.
    let i = inputs(&[GfxApi::D3d11], Bitness::X64);
    let from = plan(&i);
    let mut with_steam = i.clone();
    with_steam.steam = Some(steam_view(&sp));
    assert!(matches!(
        wtm_plan::reroute_to_steam(&with_steam, &from, &sp),
        Err(wtm_plan::Error::NotASteamTitle(_))
    ));
    // Already in the Steam prefix.
    let (_, j) = routed(steam_inputs(fallout_shelter()));
    let in_steam = plan(&j);
    assert!(matches!(
        wtm_plan::reroute_to_steam(&j, &in_steam, &sp),
        Err(wtm_plan::Error::RerouteRefused(_))
    ));
    // A Steam prefix that is not the one the inputs name.
    let (k, from) = failed_drm_free_launch();
    let other = shipped_steam_prefix(&catalog(), GCENX);
    assert!(matches!(
        wtm_plan::reroute_to_steam(&k, &from, &other),
        Err(wtm_plan::Error::Plan(PlanError::PrefixMissing))
    ));
    // No Steam prefix known.
    let mut none = k.clone();
    none.steam = None;
    assert!(matches!(
        wtm_plan::reroute_to_steam(&none, &from, &sp),
        Err(wtm_plan::Error::Plan(PlanError::PrefixMissing))
    ));
}

#[test]
fn reroute_respects_the_users_own_choice() {
    let (mut i, from) = failed_drm_free_launch();
    i.config.needs_steam_client = eff(false, Layer::User, "runtime.needs_steam_client");
    let sp = shipped_steam_prefix(&catalog(), SIKARUGIR);
    let e = wtm_plan::reroute_to_steam(&i, &from, &sp).unwrap_err();
    assert!(matches!(e, wtm_plan::Error::RerouteRefused(_)), "{e:?}");
    assert_eq!(CoreError::from(e).kind, ErrorKind::Conflict);
    // A user layer that already says "needs the client" stays the user's.
    i.config.needs_steam_client = eff(true, Layer::User, "runtime.needs_steam_client");
    let r = wtm_plan::reroute_to_steam(&i, &from, &sp).unwrap();
    assert_eq!(r.inputs.config.needs_steam_client.layer, Layer::User);
}

/// `Learned` outranks a recipe for other values; for this one a recipe's `false` holds, so one
/// DRM line in a log cannot move a title its author tested without the client.
#[test]
fn reroute_respects_a_recipe_that_runs_the_title_without_the_client() {
    let (mut i, from) = failed_drm_free_launch();
    i.config.needs_steam_client = eff(false, recipe_layer(), "runtime.needs_steam_client");
    let sp = shipped_steam_prefix(&catalog(), SIKARUGIR);
    let e = wtm_plan::reroute_to_steam(&i, &from, &sp).unwrap_err();
    assert!(matches!(e, wtm_plan::Error::RerouteRefused(_)), "{e:?}");
    assert_eq!(CoreError::from(e).kind, ErrorKind::Conflict);
    // A recipe that says "needs the client" is no reason to refuse.
    i.config.needs_steam_client = eff(true, recipe_layer(), "runtime.needs_steam_client");
    assert!(wtm_plan::reroute_to_steam(&i, &from, &sp).is_ok());
}

// --- frame_cap_wined3d_gl: R30 ------------------------------------------------------------------

fn wmgl_root() -> String {
    format!("{DATA}/artifacts/renderers/winemetalgl-3.9.0-1c17a7f4/winemetalgl-3.9.0-x86_64/module")
}

fn assert_metal_paced(i: &PlanInputs) {
    let p = plan(i);
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "wined3d-gl");
    assert_eq!(
        wtm_plan::frame_cap(i, &p),
        FrameCap::MetalPaced {
            via: rid("winemetalgl-3.9.0"),
            layer: Layer::Global,
        }
    );
    let l = links(&p);
    assert_eq!(
        l.iter()
            .map(|l| format!("{}/{}", l.arch.as_str(), l.name))
            .collect::<Vec<_>>(),
        [
            "x64/opengl32",
            "x64/winemetalgl",
            "x86/opengl32",
            "x86/winemetalgl"
        ],
        "both arches: a 32-bit game's wined3d loads syswow64's opengl32"
    );
    assert!(
        l.iter()
            .all(|l| l.target.as_str().starts_with(&wmgl_root()))
    );
    assert_eq!(
        p.env.get("WINEDLLOVERRIDES"),
        Some("opengl32=n;winedbg.exe,winemenubuilder.exe=d")
    );
    assert_eq!(p.env.get("WINEDLLPATH"), Some(wmgl_root().as_str()));
    assert_eq!(p.env.get("WINE_D3D_CONFIG"), Some("renderer=gl"));
    let src = p.env.entry("WINEDLLPATH").unwrap().source.clone();
    assert_eq!(
        src,
        EnvSource::Renderer {
            renderer: rid("winemetalgl-3.9.0")
        }
    );
}

#[test]
fn frame_cap_wined3d_gl_draws_through_metal_paced_gl() {
    for (api, bitness) in [
        (GfxApi::D3d9, Bitness::X86),
        (GfxApi::D3d9, Bitness::X64),
        (GfxApi::D3d8, Bitness::X86),
        (GfxApi::D3d7, Bitness::X86),
    ] {
        assert_metal_paced(&inputs(&[api], bitness));
    }
    // The cap is part of the artifact set: a canary verdict for wined3d-GL on Apple GL does not
    // stand for it (§10.6).
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X86);
    let capped = plan(&i).provenance.artifact_set_hash;
    i.config.graphics.chains.insert(
        GfxApi::OpenGl,
        eff(vec![rid("apple-gl")], recipe_layer(), "graphics.opengl"),
    );
    assert_ne!(plan(&i).provenance.artifact_set_hash, capped);
}

#[test]
fn frame_cap_wined3d_gl_only_for_wined3d_gl() {
    // wined3d-VK presents through MoltenVK itself; DXMT through Metal.
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X64);
    i.config.graphics.chains.insert(
        GfxApi::D3d9,
        eff(vec![rid("wined3d-vk")], Layer::User, "--renderer"),
    );
    let p = plan(&i);
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "wined3d-vk");
    assert_eq!(
        wtm_plan::frame_cap(&i, &p),
        FrameCap::Renderer { max_fps: None }
    );
    assert!(links(&p).is_empty());
    assert_eq!(p.env.get("WINEDLLPATH"), None);
    let j = inputs(&[GfxApi::D3d11], Bitness::X64);
    let p = plan(&j);
    assert_eq!(
        wtm_plan::frame_cap(&j, &p),
        FrameCap::Renderer { max_fps: None }
    );
    assert!(p.prefix_ops.is_empty());
    // A console program has no renderer.
    let k = inputs(&[], Bitness::X64);
    assert_eq!(wtm_plan::frame_cap(&k, &plan(&k)), FrameCap::NotApplicable);
}

#[test]
fn frame_cap_wined3d_gl_opt_out_and_missing_module() {
    // A recipe that keeps wined3d on Apple GL: no cap, said so.
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X86);
    i.config.graphics.chains.insert(
        GfxApi::OpenGl,
        eff(vec![rid("apple-gl")], recipe_layer(), "graphics.opengl"),
    );
    let p = plan(&i);
    assert!(links(&p).is_empty());
    assert_eq!(p.env.get("WINEDLLPATH"), None);
    match wtm_plan::frame_cap(&i, &p) {
        FrameCap::Uncapped { reason } => assert!(reason.contains("apple-gl"), "{reason}"),
        other => panic!("{other:?}"),
    }
    // WineMetalGL not installed: wined3d-GL still plays, uncapped.
    let mut j = inputs(&[GfxApi::D3d9], Bitness::X86);
    j.installed
        .artifacts
        .retain(|a| a.artifact.id.as_str() != "renderer/winemetalgl-3.9.0");
    let p = plan(&j);
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "wined3d-gl");
    assert!(links(&p).is_empty());
    match wtm_plan::frame_cap(&j, &p) {
        FrameCap::Uncapped { reason } => {
            assert!(
                reason.contains("apple-gl"),
                "the next OpenGL step: {reason}"
            )
        }
        other => panic!("{other:?}"),
    }
    // A recipe chain naming only WineMetalGL while it is missing: no module is viable.
    j.config.graphics.chains.insert(
        GfxApi::OpenGl,
        eff(
            vec![rid("winemetalgl-3.9.0")],
            recipe_layer(),
            "graphics.opengl",
        ),
    );
    let p = plan(&j);
    let cap = wtm_plan::frame_cap(&j, &p);
    assert_eq!(cap.key(), "none");
}

#[test]
fn frame_cap_wined3d_gl_follows_renderer_switches_and_exports() {
    // The links a capped D3D9 launch applied are the reconcile's to revert when the next launch
    // in the same prefix does not want them: no explicit unlinks, nothing linked.
    let mut i = inputs(&[GfxApi::D3d9], Bitness::X64);
    let capped = plan(&i);
    let prefix = i.prefix.as_mut().unwrap();
    prefix.meta.applied.ops = capped.prefix_ops.clone();
    prefix.meta.overlay.links = links(&capped)
        .into_iter()
        .map(|l| OverlayLink {
            name: l.name.clone(),
            arch: l.arch,
            target: l.target.clone(),
            target_sha256: Digest([7; 32]),
            displaced: None,
        })
        .collect();
    // The same game again: the same desired links (none dropped).
    assert_eq!(plan(&i).prefix_ops, capped.prefix_ops);
    // A D3D11 game in that prefix: nothing desired; reconcile undoes the applied links.
    i.scan = Some(scan(&[GfxApi::D3d11], Bitness::X64));
    assert!(plan(&i).prefix_ops.is_empty());
    // An OpenGL game there wants the same four links, once.
    i.scan = Some(scan(&[GfxApi::OpenGl], Bitness::X64));
    let p = plan(&i);
    assert_eq!(links(&p).len(), 4);
    assert_eq!(
        wtm_plan::frame_cap(&i, &p),
        FrameCap::Renderer { max_fps: None }
    );
    // An export keeps the cap: WineMetalGL is redistributable (LGPL-3.0).
    let mut e = inputs(&[GfxApi::D3d9], Bitness::X86);
    e.kind = SessionKind::Export(ExportMode::Standalone);
    let p = plan(&e);
    assert_eq!(links(&p).len(), 4);
}
