use super::*;
use wtm_model::{PrefixRole, SyncMode, UnixPath};
use wtm_testkit::fakes::FakePrefixProcesses;
use wtm_testkit::fixtures;

struct World {
    d: tempfile::TempDir,
    prefix: InstalledPrefix,
    rt: InstalledRuntime,
}

fn world() -> World {
    let d = tempfile::tempdir().unwrap();
    let rt = fixtures::sikarugir(d.path());
    let meta = fixtures::prefix_meta(
        wtm_model::PrefixId::steam_local("67e29fb3").unwrap(),
        PrefixRole::SteamClient { account: None },
        &rt,
        SyncMode::Msync,
    );
    let prefix = InstalledPrefix::at(meta, UnixPath::new(d.path().join("p")).unwrap());
    wtm_testkit::fakewine::init_prefix(prefix.pfx.as_path()).unwrap();
    std::fs::write(
        prefix.pfx.as_path().join("user.reg"),
        include_str!("../../fixtures/hives/user.reg"),
    )
    .unwrap();
    World { d, prefix, rt }
}

fn dll(n: &str) -> DllName {
    DllName::new(n).unwrap()
}

fn pins() -> Vec<DllName> {
    ["d3d11", "dxgi", "opengl32"].map(dll).to_vec()
}

fn linked(exes: &[&str], dlls: &[&str]) -> TitleFloor {
    TitleFloor {
        exes: exes.iter().map(|s| (*s).to_owned()).collect(),
        keys: ExeKeys {
            dll_overrides: dlls
                .iter()
                .map(|d| (dll(d), OverrideMode::NativeBuiltin))
                .collect(),
            ..ExeKeys::default()
        },
    }
}

fn get(w: &World, exe: &str, sub: &str, value: &str) -> Option<RegData> {
    OfflineHive::load(&w.prefix.pfx.as_path().join("user.reg"))
        .unwrap()
        .get(&format!("{APP_DEFAULTS}\\{exe}\\{sub}"), value)
}

fn has_key(w: &World, key: &str) -> bool {
    OfflineHive::load(&w.prefix.pfx.as_path().join("user.reg"))
        .unwrap()
        .has_key(key)
}

#[test]
fn steam_executables_are_recognised() {
    for n in STEAM_EXES {
        assert!(is_steam_exe(n), "{n}");
        assert!(is_steam_exe(&n.to_ascii_uppercase()), "{n}");
    }
    assert!(is_steam_exe("GameOverlayUI_x64.exe"));
    assert!(is_steam_exe("steamerrorreporter32.exe"));
    assert!(!is_steam_exe("steam_api64.dll"));
    assert!(!is_steam_exe("Game.exe"));
    assert_eq!(exe_name("bin/win64/Game.exe"), Some("Game.exe"));
    assert_eq!(exe_name("C:\\Games\\X\\Launcher.EXE"), Some("Launcher.EXE"));
    assert_eq!(exe_name("readme.txt"), None);
    assert_eq!(exe_name(".exe"), None);
}

#[test]
fn the_plan_pins_steam_and_skips_collisions() {
    let mut titles = BTreeMap::new();
    titles.insert(
        "steam:588430".to_owned(),
        linked(
            &["FalloutShelter.exe", "UnityCrashHandler64.exe"],
            &["d3d11"],
        ),
    );
    titles.insert(
        "steam:967460".to_owned(),
        linked(
            &["bin/redeclipse.exe", "UnityCrashHandler64.exe", "steam.exe"],
            &["opengl32"],
        ),
    );
    // Same keys under one name: written once, no collision.
    titles.insert("steam:1".to_owned(), linked(&["Shared.exe"], &["ddraw"]));
    titles.insert("steam:2".to_owned(), linked(&["shared.exe"], &["ddraw"]));
    let p = plan(&titles, &pins());
    assert_eq!(
        p.collisions,
        [
            Collision {
                exe: "steam.exe".into(),
                owners: vec!["steam-client".into(), "steam:967460".into()],
            },
            Collision {
                exe: "UnityCrashHandler64.exe".into(),
                owners: vec!["steam:588430".into(), "steam:967460".into()],
            },
        ]
    );
    let keys: Vec<String> = p
        .ops
        .iter()
        .map(|o| format!("{}|{}={:?}", o.key, o.value, o.data))
        .collect();
    // 7 Steam exes × 3 pinned DLLs, then one value each for the three titles' own names.
    assert_eq!(keys.len(), 7 * 3 + 3, "{keys:#?}");
    assert!(keys.contains(
        &"Software\\Wine\\AppDefaults\\steamwebhelper.exe\\DllOverrides|d3d11=Some(Sz(\"builtin\"))"
            .to_owned()
    ));
    assert!(keys.contains(
        &"Software\\Wine\\AppDefaults\\FalloutShelter.exe\\DllOverrides|d3d11=Some(Sz(\"native,builtin\"))"
            .to_owned()
    ));
    assert!(keys.contains(
        &"Software\\Wine\\AppDefaults\\redeclipse.exe\\DllOverrides|opengl32=Some(Sz(\"native,builtin\"))"
            .to_owned()
    ));
    assert!(keys.contains(
        &"Software\\Wine\\AppDefaults\\Shared.exe\\DllOverrides|ddraw=Some(Sz(\"native,builtin\"))"
            .to_owned()
    ));
    assert!(!keys.iter().any(|k| k.contains("UnityCrashHandler64")));
    assert!(
        !keys
            .iter()
            .any(|k| k.contains("steam.exe") && k.contains("native")),
        "a pin wins over a title"
    );
    // Deterministic.
    assert_eq!(plan(&titles, &pins()), p);
    // No pins, no titles: nothing.
    assert_eq!(plan(&BTreeMap::new(), &[]), FloorPlan::default());
}

/// Offline: a title's keys and the pins are written into `user.reg`, its Mac Driver and Direct3D
/// keys too; removing the title (an uninstall) deletes its values and its empty keys, and the
/// pins stay.
#[tokio::test]
async fn titles_are_written_offline_and_removed_on_uninstall() {
    let w = world();
    let mut t = linked(&["bin/win64/FalloutShelter.exe"], &["d3d11", "dxgi"]);
    t.keys
        .mac_driver
        .insert("LeftCommandIsCtrl".into(), RegData::Sz("y".into()));
    t.keys
        .direct3d
        .insert("renderer".into(), RegData::Sz("vulkan".into()));
    let r = update(
        &w.prefix,
        &w.rt,
        Change::Set("steam:588430".into(), Some(t)),
        &pins(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        (r.written, r.removed, r.online, r.owners),
        (7 * 3 + 4, 0, false, 1)
    );
    assert_eq!(
        get(&w, "FalloutShelter.exe", "DllOverrides", "dxgi"),
        Some(RegData::Sz("native,builtin".into()))
    );
    assert_eq!(
        get(&w, "FalloutShelter.exe", "Mac Driver", "LeftCommandIsCtrl"),
        Some(RegData::Sz("y".into()))
    );
    assert_eq!(
        get(&w, "FalloutShelter.exe", "Direct3D", "renderer"),
        Some(RegData::Sz("vulkan".into()))
    );
    assert_eq!(
        get(&w, "gameoverlayui64.exe", "DllOverrides", "opengl32"),
        Some(RegData::Sz("builtin".into()))
    );
    // Applying the same again changes nothing.
    let again = update(&w.prefix, &w.rt, Change::Keep, &pins(), None)
        .await
        .unwrap();
    assert_eq!((again.written, again.removed), (0, 0));
    // A value lost to a rollback comes back (the hive is checked, not only the ledger).
    let path = w.prefix.pfx.as_path().join("user.reg");
    let mut h = OfflineHive::load(&path).unwrap();
    h.delete(
        &format!("{APP_DEFAULTS}\\steam.exe\\DllOverrides"),
        "d3d11",
        1,
    );
    h.save(&path).unwrap();
    let healed = update(&w.prefix, &w.rt, Change::Keep, &pins(), None)
        .await
        .unwrap();
    assert_eq!(healed.written, 1);
    // Uninstall.
    let gone = update(
        &w.prefix,
        &w.rt,
        Change::Set("steam:588430".into(), None),
        &pins(),
        None,
    )
    .await
    .unwrap();
    assert_eq!((gone.written, gone.removed, gone.owners), (0, 4, 0));
    assert!(!has_key(
        &w,
        "Software\\Wine\\AppDefaults\\FalloutShelter.exe\\DllOverrides"
    ));
    assert!(!has_key(
        &w,
        "Software\\Wine\\AppDefaults\\FalloutShelter.exe"
    ));
    assert!(has_key(&w, APP_DEFAULTS), "the parent key stays");
    assert_eq!(
        get(&w, "steam.exe", "DllOverrides", "d3d11"),
        Some(RegData::Sz("builtin".into()))
    );
    let ledger = load(w.prefix.pfx.as_path()).unwrap();
    assert!(ledger.titles.is_empty());
    assert_eq!(ledger.applied.len(), 7 * 3);
}

/// WP-4.5 request 7: a title whose keys could not be worked out this time (its plan failed) keeps
/// the keys the ledger has for it, with its exes refreshed, through `Replace`'s `keep` and through
/// `SetKeepingKeys`. One the ledger has no floor for gets the keys given (none, or the floor's),
/// and an owner `set` lacks is removed even when `keep` names it.
#[tokio::test]
async fn a_kept_title_keeps_its_keys_with_its_new_exes() {
    let w = world();
    let none = |exes: &[&str]| TitleFloor {
        exes: exes.iter().map(|s| (*s).to_owned()).collect(),
        keys: ExeKeys::default(),
    };
    let mut ctrl = linked(&["Game.exe"], &["d3d11"]);
    ctrl.keys
        .mac_driver
        .insert("LeftCommandIsCtrl".into(), RegData::Sz("y".into()));
    let mut set = BTreeMap::new();
    set.insert("steam:1".to_owned(), ctrl.clone());
    set.insert("steam:2".to_owned(), linked(&["Other.exe"], &["opengl32"]));
    let keep = BTreeSet::new();
    update(
        &w.prefix,
        &w.rt,
        Change::Replace { set, keep },
        &pins(),
        None,
    )
    .await
    .unwrap();

    // steam:1's plan fails and an update brought it a second exe; steam:3 is new and fails too;
    // steam:2 was uninstalled.
    let mut set = BTreeMap::new();
    set.insert("steam:1".to_owned(), none(&["Game.exe", "bin/Tool.exe"]));
    set.insert("steam:3".to_owned(), none(&["Third.exe"]));
    let keep: BTreeSet<String> = ["steam:1", "steam:2", "steam:3"].map(String::from).into();
    let r = update(
        &w.prefix,
        &w.rt,
        Change::Replace { set, keep },
        &pins(),
        None,
    )
    .await
    .unwrap();
    assert_eq!((r.written, r.removed, r.owners), (2, 1, 2));
    let l = load(w.prefix.pfx.as_path()).unwrap();
    assert_eq!(l.titles["steam:1"].keys, ctrl.keys, "kept");
    assert_eq!(l.titles["steam:1"].exes, ["Game.exe", "bin/Tool.exe"]);
    assert_eq!(l.titles["steam:3"], none(&["Third.exe"]), "nothing to keep");
    assert!(!l.titles.contains_key("steam:2"));
    for exe in ["Game.exe", "Tool.exe"] {
        assert_eq!(
            get(&w, exe, "DllOverrides", "d3d11"),
            Some(RegData::Sz("native,builtin".into())),
            "{exe}"
        );
        assert_eq!(
            get(&w, exe, "Mac Driver", "LeftCommandIsCtrl"),
            Some(RegData::Sz("y".into())),
            "{exe}"
        );
    }
    assert!(!has_key(&w, &format!("{APP_DEFAULTS}\\Other.exe")));

    // One title: its exes are set, its keys kept; a new owner gets the floor's own keys.
    let r = update(
        &w.prefix,
        &w.rt,
        Change::SetKeepingKeys("steam:1".into(), none(&["Game.exe"])),
        &pins(),
        None,
    )
    .await
    .unwrap();
    assert_eq!((r.written, r.removed), (0, 2));
    assert_eq!(
        load(w.prefix.pfx.as_path()).unwrap().titles["steam:1"],
        TitleFloor {
            exes: vec!["Game.exe".into()],
            keys: ctrl.keys.clone(),
        }
    );
    assert!(!has_key(&w, &format!("{APP_DEFAULTS}\\Tool.exe")));
    assert_eq!(
        get(&w, "Game.exe", "Mac Driver", "LeftCommandIsCtrl"),
        Some(RegData::Sz("y".into()))
    );
    let four = linked(&["Four.exe"], &["ddraw"]);
    let r = update(
        &w.prefix,
        &w.rt,
        Change::SetKeepingKeys("steam:4".into(), four.clone()),
        &pins(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.written, 1);
    assert_eq!(
        load(w.prefix.pfx.as_path()).unwrap().titles["steam:4"],
        four
    );
    assert!(matches!(
        update(
            &w.prefix,
            &w.rt,
            Change::SetKeepingKeys(STEAM_CLIENT.into(), none(&["x.exe"])),
            &pins(),
            None
        )
        .await,
        Err(PrefixError::InvalidInput(_))
    ));
}

/// A collision that appears later deletes what the first title had written for that name.
#[tokio::test]
async fn a_new_collision_takes_the_name_back() {
    let w = world();
    update(
        &w.prefix,
        &w.rt,
        Change::Set(
            "steam:1".into(),
            Some(linked(&["Launcher.exe"], &["d3d11"])),
        ),
        &[],
        None,
    )
    .await
    .unwrap();
    assert!(get(&w, "Launcher.exe", "DllOverrides", "d3d11").is_some());
    let r = update(
        &w.prefix,
        &w.rt,
        Change::Set(
            "steam:2".into(),
            Some(linked(&["launcher.exe"], &["opengl32"])),
        ),
        &[],
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.removed, 1);
    assert_eq!(r.collisions.len(), 1);
    assert!(get(&w, "Launcher.exe", "DllOverrides", "d3d11").is_none());
    assert!(matches!(
        update(
            &w.prefix,
            &w.rt,
            Change::Set(STEAM_CLIENT.into(), None),
            &[],
            None
        )
        .await,
        Err(PrefixError::InvalidInput(_))
    ));
}

/// While the client's server runs, the changes go through `reg_import` (`OnlineRegExe`) and the
/// hive file is not touched; without a host that is refused.
#[tokio::test]
async fn a_running_server_takes_the_floor_through_reg_import() {
    let w = world();
    let _server = crate::server::tests::hold_server_lock(w.prefix.pfx.as_path());
    let before = std::fs::read(w.prefix.pfx.as_path().join("user.reg")).unwrap();
    let floor = Some(linked(&["Game.exe"], &["d3d9"]));
    assert!(matches!(
        update(
            &w.prefix,
            &w.rt,
            Change::Set("steam:3".into(), floor.clone()),
            &pins(),
            None
        )
        .await,
        Err(PrefixError::ServerRunning(_))
    ));
    let h = FakePrefixProcesses::new(w.d.path().join("logs"), fixtures::test_session(w.d.path()));
    let r = update(
        &w.prefix,
        &w.rt,
        Change::Set("steam:3".into(), floor),
        &pins(),
        Some(&h),
    )
    .await
    .unwrap();
    assert!(r.online);
    assert_eq!(r.written, 7 * 3 + 1);
    assert!(
        h.calls()
            .contains(&format!("reg_import {} {}", w.prefix.meta.id, 7 * 3 + 1)),
        "{:?}",
        h.calls()
    );
    let reg = h.registry(&w.prefix.meta.id).unwrap();
    assert_eq!(
        reg.get(
            &wtm_testkit::registry::hive_key(
                Hive::User,
                "Software\\Wine\\AppDefaults\\Game.exe\\DllOverrides"
            ),
            "d3d9"
        ),
        Some(&RegData::Sz("native,builtin".into()))
    );
    assert_eq!(
        std::fs::read(w.prefix.pfx.as_path().join("user.reg")).unwrap(),
        before
    );
    // Online, the ledger decides: the same floor again sends nothing.
    let again = update(&w.prefix, &w.rt, Change::Keep, &pins(), Some(&h))
        .await
        .unwrap();
    assert_eq!((again.written, again.removed), (0, 0));
}

#[test]
fn the_ledger_round_trips_and_refuses_another_schema() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(load(d.path()).unwrap().schema, Ledger::SCHEMA);
    let mut l = Ledger {
        schema: Ledger::SCHEMA,
        ..Ledger::default()
    };
    let mut t = linked(&["Game.exe"], &["d3d11"]);
    t.keys.direct3d.insert("csmt".into(), RegData::Dword(0));
    l.titles.insert("steam:9".into(), t);
    l.applied = plan(&l.titles, &pins()).ops;
    save(d.path(), &l).unwrap();
    assert_eq!(load(d.path()).unwrap(), l);
    std::fs::write(d.path().join(LEDGER), "schema = 9\n").unwrap();
    assert!(matches!(load(d.path()), Err(PrefixError::Unsupported(_))));
}

/// A title with no keys (an environment-only renderer, or plain wined3d) wants Wine's defaults
/// for its names: another title's keys for the same name are a collision, not a write, so Play
/// never gives that title's `Game.exe` the other's renderer or modifier keys. Two titles that both
/// want nothing write nothing and do not collide.
#[test]
fn a_title_without_keys_still_collides() {
    let mut titles = BTreeMap::new();
    let mut gl = linked(&["Game.exe", "Launcher.exe"], &["opengl32"]);
    gl.keys
        .direct3d
        .insert("renderer".into(), RegData::Sz("gl".into()));
    titles.insert("steam:10".to_owned(), gl);
    titles.insert(
        "steam:11".to_owned(),
        TitleFloor {
            exes: vec!["bin/game.exe".into(), "Other.exe".into()],
            keys: ExeKeys::default(),
        },
    );
    titles.insert(
        "steam:12".to_owned(),
        TitleFloor {
            exes: vec!["other.EXE".into()],
            keys: ExeKeys::default(),
        },
    );
    let p = plan(&titles, &[]);
    assert_eq!(
        p.collisions,
        [Collision {
            exe: "Game.exe".into(),
            owners: vec!["steam:10".into(), "steam:11".into()],
        }]
    );
    let names: Vec<&str> = p.ops.iter().map(|o| o.key.as_str()).collect();
    assert!(
        names.iter().all(|k| k.contains("\\Launcher.exe\\")),
        "only the unshared name gets keys: {names:#?}"
    );
    assert_eq!(p.ops.len(), 2, "{names:#?}");
}

/// Offline, an update removes only the keys its own deletions emptied: an empty AppDefaults key
/// wintomac never wrote, and an exe key that holds a value of the user's (winecfg's `Version`),
/// stay through a re-apply and through an uninstall.
#[tokio::test]
async fn only_the_keys_the_floor_emptied_are_removed() {
    let w = world();
    let path = w.prefix.pfx.as_path().join("user.reg");
    let mut h = OfflineHive::load(&path).unwrap();
    // The user's: an empty per-app key (winecfg leaves them) and a Version under a title's exe.
    h.set(
        &format!("{APP_DEFAULTS}\\winecfg.exe\\X11 Driver"),
        "Managed",
        &RegData::Sz("y".into()),
        1,
    );
    h.delete(
        &format!("{APP_DEFAULTS}\\winecfg.exe\\X11 Driver"),
        "Managed",
        1,
    );
    h.set(
        &format!("{APP_DEFAULTS}\\Game.exe"),
        "Version",
        &RegData::Sz("win10".into()),
        1,
    );
    h.save(&path).unwrap();
    let empty_user_key = format!("{APP_DEFAULTS}\\winecfg.exe\\X11 Driver");
    assert!(has_key(&w, &empty_user_key));
    update(&w.prefix, &w.rt, Change::Keep, &pins(), None)
        .await
        .unwrap();
    assert!(has_key(&w, &empty_user_key), "a re-apply removes nothing");
    update(
        &w.prefix,
        &w.rt,
        Change::Set("steam:20".into(), Some(linked(&["Game.exe"], &["d3d11"]))),
        &pins(),
        None,
    )
    .await
    .unwrap();
    let r = update(
        &w.prefix,
        &w.rt,
        Change::Set("steam:20".into(), None),
        &pins(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.removed, 1);
    assert!(!has_key(
        &w,
        &format!("{APP_DEFAULTS}\\Game.exe\\DllOverrides")
    ));
    assert_eq!(
        OfflineHive::load(&path)
            .unwrap()
            .get(&format!("{APP_DEFAULTS}\\Game.exe"), "Version"),
        Some(RegData::Sz("win10".into())),
        "the exe key keeps the user's value"
    );
    assert!(
        has_key(&w, &empty_user_key),
        "an uninstall removes only its own keys"
    );
    assert_eq!(
        emptied_keys(&[RegOp {
            hive: Hive::User,
            key: format!("{APP_DEFAULTS}\\A.exe\\Mac Driver"),
            value: "x".into(),
            data: None,
        }]),
        [
            format!("{APP_DEFAULTS}\\A.exe\\Mac Driver"),
            format!("{APP_DEFAULTS}\\A.exe")
        ]
    );
}
