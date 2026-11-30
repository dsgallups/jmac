use super::*;
use crate::create::Owner;
use crate::hive::OfflineHive;
use wtm_model::{PrefixRole, SyncMode, UnixPath};
use wtm_testkit::fakes::FakePrefixProcesses;
use wtm_testkit::fixtures;

struct World {
    d: tempfile::TempDir,
    prefix: InstalledPrefix,
    rt: InstalledRuntime,
}

/// A prefix on the fixture runtime at profile `rev`, with the fixture `user.reg` and the profile
/// values of that revision written into its hives (as its template left them).
fn world(rev: u32) -> World {
    let d = tempfile::tempdir().unwrap();
    let rt = fixtures::sikarugir(d.path());
    let mut meta = fixtures::prefix_meta(
        wtm_model::PrefixId::scratch("p", "67e29fb3").unwrap(),
        PrefixRole::Scratch,
        &rt,
        SyncMode::Msync,
    );
    meta.profile_rev = rev;
    let prefix = InstalledPrefix::at(meta, UnixPath::new(d.path().join("p")).unwrap());
    wtm_testkit::fakewine::init_prefix(prefix.pfx.as_path()).unwrap();
    std::fs::write(
        prefix.pfx.as_path().join("user.reg"),
        include_str!("../../fixtures/hives/user.reg"),
    )
    .unwrap();
    hive::edit_offline(prefix.pfx.as_path(), &ops_at(rev), 1_793_000_000).unwrap();
    layout::write_meta(&prefix).unwrap();
    World { d, prefix, rt }
}

fn host(w: &World) -> FakePrefixProcesses {
    FakePrefixProcesses::new(w.d.path().join("logs"), fixtures::test_session(w.d.path()))
}

fn user_value(w: &World, key: &str, value: &str) -> Option<RegData> {
    OfflineHive::load(&w.prefix.pfx.as_path().join("user.reg"))
        .unwrap()
        .get(key, value)
}

const MAC: &str = "Software\\Wine\\Mac Driver";

fn names(d: &ProfileDelta) -> Vec<String> {
    d.ops
        .iter()
        .map(|o| {
            format!(
                "{}={}",
                o.value,
                o.data.as_ref().map_or("-".into(), |d| format!("{d:?}"))
            )
        })
        .collect()
}

#[test]
fn profile_deltas_name_what_each_revision_adds() {
    assert_eq!(ops_at(TEMPLATE_REV), template::profile_ops());
    assert_eq!(ops_at(0), ops_at(1), "below the first revision reads as r1");
    assert_eq!(ops_at(TEMPLATE_REV + 5), ops_at(TEMPLATE_REV));

    let r1 = delta(1, 3).unwrap();
    assert_eq!(
        names(&r1),
        [
            "LeftCommandIsCtrl=Sz(\"n\")",
            "RightCommandIsCtrl=Sz(\"n\")",
            "RetinaMode=Sz(\"n\")",
            "LogPixels=Dword(96)",
        ]
    );
    assert_eq!(r1.steps, [ProfileStep::MonoSupport]);

    let r2 = delta(2, 3).unwrap();
    assert!(r2.ops.is_empty(), "r3 adds no registry value");
    assert_eq!(r2.steps, [ProfileStep::MonoSupport]);
    assert!(!r2.is_noop());

    let r3 = delta(3, 4).unwrap();
    assert_eq!(
        names(&r3),
        ["Auto=Sz(\"1\")", "Auto=Sz(\"1\")", "winedbg.exe=Sz(\"\")"]
    );
    assert!(r3.steps.is_empty(), "r4 adds no step");

    let all = delta(1, 4).unwrap();
    assert_eq!(
        names(&all),
        [
            "Auto=Sz(\"1\")",
            "Auto=Sz(\"1\")",
            "winedbg.exe=Sz(\"\")",
            "LeftCommandIsCtrl=Sz(\"n\")",
            "RightCommandIsCtrl=Sz(\"n\")",
            "RetinaMode=Sz(\"n\")",
            "LogPixels=Dword(96)",
        ]
    );
    assert_eq!(all.steps, [ProfileStep::MonoSupport]);

    for rev in [3, 4] {
        assert!(delta(rev, rev).unwrap().is_noop());
    }
    assert!(matches!(delta(4, 3), Err(PrefixError::InvalidInput(_))));
    assert_eq!(steps_added_by(2), []);
    assert_eq!(steps_added_by(4), []);
}

fn aedebug(key: &str, value: &str, data: Option<RegData>) -> RegOp {
    RegOp {
        hive: Hive::System,
        key: key.into(),
        value: value.into(),
        data,
    }
}

fn dll_override(dll: &str) -> RegOp {
    RegOp {
        hive: Hive::User,
        key: DLL_OVERRIDES.into(),
        value: dll.into(),
        data: Some(RegData::Sz(String::new())),
    }
}

/// r4 (Wine's crash prompt): both AeDebug views get Wine's own `Auto=1`, `Debugger` stays
/// deleted, and `winedbg.exe` is disabled beside `winemenubuilder.exe`; r1-r3 keep what they
/// wrote (`Auto=0`, no `winedbg.exe` value), so reconcile and the upgrade still know an older
/// prefix's values.
#[test]
fn r4_turns_aedebug_auto_on_in_both_views_and_disables_winedbg() {
    let one = |d: &str| Some(RegData::Sz(d.into()));
    let r4 = ops_at(4);
    for key in AEDEBUG_KEYS {
        assert!(r4.contains(&aedebug(key, "Auto", one("1"))), "{key}");
        assert!(r4.contains(&aedebug(key, "Debugger", None)), "{key}");
        assert!(!r4.contains(&aedebug(key, "Auto", one("0"))), "{key}");
    }
    assert!(r4.contains(&dll_override("winemenubuilder.exe")));
    assert!(r4.contains(&dll_override("winedbg.exe")));
    for rev in 1..=3 {
        let old = ops_at(rev);
        for key in AEDEBUG_KEYS {
            assert!(
                old.contains(&aedebug(key, "Auto", one("0"))),
                "r{rev} {key}"
            );
            assert!(
                old.contains(&aedebug(key, "Debugger", None)),
                "r{rev} {key}"
            );
        }
        assert!(old.contains(&dll_override("winemenubuilder.exe")), "r{rev}");
        assert!(
            !old.iter().any(|o| o.value == "winedbg.exe"),
            "r{rev} wrote no winedbg.exe value"
        );
    }
    // Exactly the three values, with their hives and keys.
    let d = delta(3, 4).unwrap();
    assert_eq!(
        d.ops,
        [
            aedebug(AEDEBUG_KEYS[0], "Auto", one("1")),
            aedebug(AEDEBUG_KEYS[1], "Auto", one("1")),
            dll_override("winedbg.exe"),
        ]
    );
    // What reconcile puts back for a dropped op: the prefix's own revision's value.
    for key in AEDEBUG_KEYS {
        let auto = aedebug(key, "Auto", None);
        assert_eq!(value_at(3, &auto), one("0"));
        assert_eq!(value_at(4, &auto), one("1"));
        assert_eq!(value_at(4, &aedebug(key, "Debugger", None)), None);
    }
    let dbg = RegOp {
        data: None,
        ..dll_override("winedbg.exe")
    };
    assert_eq!(value_at(3, &dbg), None);
    assert_eq!(value_at(4, &dbg), Some(RegData::Sz(String::new())));
}

fn system_value(w: &World, key: &str, value: &str) -> Option<RegData> {
    OfflineHive::load(&w.prefix.pfx.as_path().join("system.reg"))
        .unwrap()
        .get(key, value)
}

/// r3 → r4 offline (a prefix cloned from an r3 template, which holds `Auto="0"` in both views):
/// both views read `Auto="1"`, no `Debugger` appears, `winedbg.exe` is disabled beside
/// `winemenubuilder.exe`, no Wine runs and the meta records r4.
#[tokio::test]
async fn upgrade_r3_to_r4_offline_turns_aedebug_auto_on_in_both_views() {
    let mut w = world(3);
    for key in AEDEBUG_KEYS {
        assert_eq!(
            system_value(&w, key, "Auto"),
            Some(RegData::Sz("0".into())),
            "{key}"
        );
    }
    assert_eq!(user_value(&w, DLL_OVERRIDES, "winedbg.exe"), None);
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(
        up,
        Upgrade::Applied {
            from: 3,
            to: 4,
            values: 3,
            kept: 0,
            own: 0,
            online: false,
            steps: vec![],
        }
    );
    for key in AEDEBUG_KEYS {
        assert_eq!(
            system_value(&w, key, "Auto"),
            Some(RegData::Sz("1".into())),
            "{key}"
        );
        assert_eq!(system_value(&w, key, "Debugger"), None, "{key}");
    }
    for dll in ["winemenubuilder.exe", "winedbg.exe"] {
        assert_eq!(
            user_value(&w, DLL_OVERRIDES, dll),
            Some(RegData::Sz(String::new())),
            "{dll}"
        );
    }
    assert!(h.calls().is_empty(), "offline: no Wine: {:?}", h.calls());
    let meta = layout::read_meta(w.prefix.dir.as_path()).unwrap().unwrap();
    assert_eq!(meta.profile_rev, 4);
    assert_eq!(
        upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
            .await
            .unwrap(),
        Upgrade::Current
    );
}

/// r3 → r4 on the Steam prefix while its client runs: the three values go through `reg_import`
/// (the system hive's AeDebug keys included) and the hive files are not touched.
#[tokio::test]
async fn upgrade_r3_to_r4_while_a_server_runs_goes_through_reg_import() {
    let mut w = world(3);
    let _server = crate::server::tests::hold_server_lock(w.prefix.pfx.as_path());
    let before: Vec<Vec<u8>> = ["system.reg", "user.reg"]
        .iter()
        .map(|f| std::fs::read(w.prefix.pfx.as_path().join(f)).unwrap())
        .collect();
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(
        matches!(
            up,
            Upgrade::Applied {
                from: 3,
                to: 4,
                online: true,
                values: 3,
                ..
            }
        ),
        "{up:?}"
    );
    let calls = h.calls();
    assert!(
        calls
            .iter()
            .any(|c| c == &format!("reg_import {} 3", w.prefix.meta.id)),
        "{calls:?}"
    );
    let reg = h.registry(&w.prefix.meta.id).unwrap();
    for key in AEDEBUG_KEYS {
        assert_eq!(
            reg.get(&wtm_testkit::registry::hive_key(Hive::System, key), "Auto"),
            Some(&RegData::Sz("1".into())),
            "{key}"
        );
    }
    assert_eq!(
        reg.get(
            &wtm_testkit::registry::hive_key(Hive::User, DLL_OVERRIDES),
            "winedbg.exe"
        ),
        Some(&RegData::Sz(String::new()))
    );
    let after: Vec<Vec<u8>> = ["system.reg", "user.reg"]
        .iter()
        .map(|f| std::fs::read(w.prefix.pfx.as_path().join(f)).unwrap())
        .collect();
    assert_eq!(
        after, before,
        "the hive files are the server's while it runs"
    );
    assert_eq!(w.prefix.meta.profile_rev, 4);
}

/// A `winedbg.exe` override the user set themselves (r3 wrote none) is theirs and stays; the two
/// AeDebug values, which still hold r3's `"0"`, are turned on.
#[tokio::test]
async fn upgrade_r3_to_r4_keeps_the_users_own_winedbg_override() {
    let mut w = world(3);
    let theirs = RegOp {
        data: Some(RegData::Sz("builtin".into())),
        ..dll_override("winedbg.exe")
    };
    hive::edit_offline(
        w.prefix.pfx.as_path(),
        std::slice::from_ref(&theirs),
        1_793_000_001,
    )
    .unwrap();
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(
        matches!(
            up,
            Upgrade::Applied {
                values: 2,
                kept: 0,
                own: 1,
                ..
            }
        ),
        "{up:?}"
    );
    assert_eq!(
        user_value(&w, DLL_OVERRIDES, "winedbg.exe"),
        Some(RegData::Sz("builtin".into()))
    );
    for key in AEDEBUG_KEYS {
        assert_eq!(
            system_value(&w, key, "Auto"),
            Some(RegData::Sz("1".into())),
            "{key}"
        );
    }
}

/// r1 → r4 offline: the r2 and r4 values are written, a value the prefix's applied ops set keeps
/// the plan's data, the r3 step is not needed (the fixture runtime ships no wine-mono), and the
/// meta records r4.
#[tokio::test]
async fn upgrade_r1_to_r4_offline_keeps_what_the_plan_set() {
    let mut w = world(1);
    let plan = RegOp {
        hive: Hive::User,
        key: MAC.into(),
        value: "LeftCommandIsCtrl".into(),
        data: Some(RegData::Sz("y".into())),
    };
    hive::edit_offline(
        w.prefix.pfx.as_path(),
        std::slice::from_ref(&plan),
        1_793_000_001,
    )
    .unwrap();
    w.prefix.meta.applied.ops = vec![PrefixOp::Registry(plan)];
    assert_eq!(user_value(&w, MAC, "RetinaMode"), None);
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(
        up,
        Upgrade::Applied {
            from: 1,
            to: 4,
            values: 6,
            kept: 1,
            own: 0,
            online: false,
            steps: vec![(ProfileStep::MonoSupport, StepOutcome::NotNeeded)],
        }
    );
    for key in AEDEBUG_KEYS {
        assert_eq!(
            system_value(&w, key, "Auto"),
            Some(RegData::Sz("1".into())),
            "{key}"
        );
    }
    assert_eq!(
        user_value(&w, DLL_OVERRIDES, "winedbg.exe"),
        Some(RegData::Sz(String::new()))
    );
    assert_eq!(
        user_value(&w, MAC, "RetinaMode"),
        Some(RegData::Sz("n".into()))
    );
    assert_eq!(
        user_value(&w, MAC, "RightCommandIsCtrl"),
        Some(RegData::Sz("n".into()))
    );
    assert_eq!(
        user_value(&w, MAC, "LeftCommandIsCtrl"),
        Some(RegData::Sz("y".into())),
        "the plan's value stays"
    );
    assert_eq!(
        user_value(&w, "Control Panel\\Desktop", "LogPixels"),
        Some(RegData::Dword(96))
    );
    assert!(h.calls().is_empty(), "offline: no Wine: {:?}", h.calls());
    let meta = layout::read_meta(w.prefix.dir.as_path()).unwrap().unwrap();
    assert_eq!(meta.profile_rev, 4);
    // Once current, nothing more.
    let again = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(again, Upgrade::Current);
}

/// r2 → r4 runs r3's step through the host when the runtime ships wine-mono; the fake `regsvr32`
/// writes no key, so the step is a warning and the revision is still bumped (as `BuildTemplate`
/// treats step 2b).
#[tokio::test]
async fn upgrade_r2_to_r4_runs_the_mono_step_through_the_host() {
    let mut w = world(2);
    let share = drives_share(&w.rt);
    std::fs::create_dir_all(share.join("mono/wine-mono-10.0.0")).unwrap();
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    let Upgrade::Applied {
        from, to, steps, ..
    } = up
    else {
        panic!("{up:?}")
    };
    assert_eq!((from, to), (2, 4));
    assert!(
        matches!(steps.as_slice(), [(ProfileStep::MonoSupport, StepOutcome::Failed(why))] if why.contains("setup key")),
        "{steps:?}"
    );
    let calls = h.calls();
    assert!(
        calls
            .iter()
            .any(|c| c.contains("run_tool") && c.contains("regsvr32")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.starts_with("stop ")),
        "a server the step started is ended: {calls:?}"
    );
    assert_eq!(w.prefix.meta.profile_rev, 4);
}

fn drives_share(rt: &InstalledRuntime) -> std::path::PathBuf {
    rt.root
        .join(&rt.spec.layout.root)
        .as_path()
        .join("share/wine")
}

/// The Steam prefix while its client runs: the registry part goes through `reg_import`
/// (`OnlineRegExe`), the hive files are not touched, and no server is stopped.
#[tokio::test]
async fn upgrade_while_a_server_runs_goes_through_reg_import() {
    let mut w = world(1);
    let _server = crate::server::tests::hold_server_lock(w.prefix.pfx.as_path());
    assert!(server::server_running(w.prefix.pfx.as_path()));
    let before = std::fs::read(w.prefix.pfx.as_path().join("user.reg")).unwrap();
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(
        matches!(
            up,
            Upgrade::Applied {
                online: true,
                values: 7,
                ..
            }
        ),
        "{up:?}"
    );
    let calls = h.calls();
    assert!(
        calls
            .iter()
            .any(|c| c == &format!("reg_import {} 7", w.prefix.meta.id)),
        "{calls:?}"
    );
    assert!(!calls.iter().any(|c| c.starts_with("stop ")), "{calls:?}");
    let reg = h.registry(&w.prefix.meta.id).unwrap();
    assert_eq!(
        reg.get(
            &wtm_testkit::registry::hive_key(Hive::User, MAC),
            "RetinaMode"
        ),
        Some(&RegData::Sz("n".into()))
    );
    assert_eq!(
        std::fs::read(w.prefix.pfx.as_path().join("user.reg")).unwrap(),
        before
    );
}

/// A prefix of a newer build keeps its profile.
#[tokio::test]
async fn a_newer_profile_is_left_alone() {
    let mut w = world(TEMPLATE_REV + 1);
    let h = host(&w);
    let rt = w.rt.clone();
    assert_eq!(
        upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
            .await
            .unwrap(),
        Upgrade::Current
    );
    assert_eq!(w.prefix.meta.profile_rev, TEMPLATE_REV + 1);
}

/// Reconcile puts back the value of the prefix's own revision: a dropped `RetinaMode` op returns
/// a r3 prefix to `n` and deletes it in a r1 prefix (r1 never wrote it).
#[tokio::test]
async fn reconcile_restores_the_value_of_the_prefix_revision() {
    for (rev, want) in [(3, Some(RegData::Sz("n".into()))), (1, None)] {
        let mut w = world(rev);
        let user = "user".to_owned();
        let home = w.d.path().join("home");
        let owner = Owner {
            user: &user,
            home: &home,
        };
        let on = PrefixOp::Registry(RegOp {
            hive: Hive::User,
            key: MAC.into(),
            value: "RetinaMode".into(),
            data: Some(RegData::Sz("y".into())),
        });
        crate::reconcile::reconcile(&mut w.prefix, std::slice::from_ref(&on), &owner, None)
            .await
            .unwrap();
        assert_eq!(
            user_value(&w, MAC, "RetinaMode"),
            Some(RegData::Sz("y".into()))
        );
        crate::reconcile::reconcile(&mut w.prefix, &[], &owner, None)
            .await
            .unwrap();
        assert_eq!(user_value(&w, MAC, "RetinaMode"), want, "r{rev}");
    }
}

/// The user's own values survive an upgrade: a value the old revision never wrote but the prefix
/// holds (winecfg's `LeftCommandIsCtrl=y`, a Retina `LogPixels`) is left alone and counted as
/// `own`; the rest of the delta is written. A delete only takes a value that still holds the
/// old revision's data.
#[tokio::test]
async fn upgrade_leaves_the_users_own_values_alone() {
    let mut w = world(1);
    let users = [
        RegOp {
            hive: Hive::User,
            key: MAC.into(),
            value: "LeftCommandIsCtrl".into(),
            data: Some(RegData::Sz("y".into())),
        },
        RegOp {
            hive: Hive::User,
            key: "Control Panel\\Desktop".into(),
            value: "LogPixels".into(),
            data: Some(RegData::Dword(144)),
        },
    ];
    hive::edit_offline(w.prefix.pfx.as_path(), &users, 1_793_000_001).unwrap();
    let h = host(&w);
    let rt = w.rt.clone();
    let up = upgrade(&mut w.prefix, &rt, &h, Duration::from_secs(5))
        .await
        .unwrap();
    // The two r2 values the user did not set, and r4's three.
    assert!(
        matches!(
            up,
            Upgrade::Applied {
                values: 5,
                kept: 0,
                own: 2,
                ..
            }
        ),
        "{up:?}"
    );
    assert_eq!(
        user_value(&w, MAC, "LeftCommandIsCtrl"),
        Some(RegData::Sz("y".into()))
    );
    assert_eq!(
        user_value(&w, "Control Panel\\Desktop", "LogPixels"),
        Some(RegData::Dword(144))
    );
    assert_eq!(
        user_value(&w, MAC, "RetinaMode"),
        Some(RegData::Sz("n".into()))
    );
    assert_eq!(
        user_value(&w, MAC, "RightCommandIsCtrl"),
        Some(RegData::Sz("n".into()))
    );
    // A delete (a value r1 wrote that a later revision dropped) takes only r1's own data.
    let del = RegOp {
        hive: Hive::User,
        key: MAC.into(),
        value: "LeftOptionIsAlt".into(),
        data: None,
    };
    let (ops, own) = not_the_users(w.prefix.pfx.as_path(), 1, vec![del.clone()], false).unwrap();
    assert_eq!(
        (ops, own),
        (vec![del.clone()], 0),
        "r1's \"y\" is still there"
    );
    hive::edit_offline(
        w.prefix.pfx.as_path(),
        &[RegOp {
            data: Some(RegData::Sz("n".into())),
            ..del.clone()
        }],
        1_793_000_002,
    )
    .unwrap();
    let (ops, own) = not_the_users(w.prefix.pfx.as_path(), 1, vec![del], false).unwrap();
    assert_eq!((ops.len(), own), (0, 1), "the user's \"n\" stays");
}
