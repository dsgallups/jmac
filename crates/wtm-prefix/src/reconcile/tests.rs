use super::*;
use crate::hive::OfflineHive;
use wtm_model::{
    Bitness, DllLink, DllName, FileEdit, FileFormat, Hive, PrefixRole, RegData, SyncMode,
};
use wtm_testkit::fixtures;

struct World {
    d: tempfile::TempDir,
    prefix: InstalledPrefix,
}

fn world() -> World {
    let d = tempfile::tempdir().unwrap();
    let rt = fixtures::sikarugir(d.path());
    let mut meta = fixtures::prefix_meta(
        wtm_model::PrefixId::scratch("r", "67e29fb3").unwrap(),
        PrefixRole::Scratch,
        &rt,
        SyncMode::Msync,
    );
    // Cloned from today's template: a dropped op returns to the current profile's value (a
    // prefix of an older revision gets its own revision's, `profile::tests`).
    meta.profile_rev = wtm_runtime::template::TEMPLATE_REV;
    let prefix = InstalledPrefix::at(meta, UnixPath::new(d.path().join("p")).unwrap());
    wtm_testkit::fakewine::init_prefix(prefix.pfx.as_path()).unwrap();
    std::fs::write(
        prefix.pfx.as_path().join("user.reg"),
        include_str!("../../fixtures/hives/user.reg"),
    )
    .unwrap();
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    let profile = prefix.pfx.as_path().join("drive_c/users").join(&user);
    for dir in crate::userdirs::ALL {
        std::fs::create_dir_all(profile.join(crate::userdirs::windows_name(dir))).unwrap();
    }
    std::fs::write(
        prefix
            .pfx
            .as_path()
            .join("drive_c/windows/syswow64/ddraw.dll"),
        b"wine ddraw",
    )
    .unwrap();
    std::fs::create_dir_all(d.path().join("store")).unwrap();
    std::fs::write(d.path().join("store/ddraw.dll"), b"cnc-ddraw").unwrap();
    layout::write_meta(&prefix).unwrap();
    World { d, prefix }
}

fn user() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".into())
}

fn ddraw(w: &World) -> PrefixOp {
    PrefixOp::Link(DllLink {
        name: DllName::new("ddraw").unwrap(),
        arch: Bitness::X86,
        target: UnixPath::new(w.d.path().join("store/ddraw.dll")).unwrap(),
        target_sha256: None,
    })
}

fn retina(on: bool) -> PrefixOp {
    PrefixOp::Registry(RegOp {
        hive: Hive::User,
        key: "Software\\Wine\\Mac Driver".into(),
        value: "RetinaMode".into(),
        data: Some(RegData::Sz(if on { "y" } else { "n" }.into())),
    })
}

fn retina_value(w: &World) -> Option<RegData> {
    OfflineHive::load(&w.prefix.pfx.as_path().join("user.reg"))
        .unwrap()
        .get("Software\\Wine\\Mac Driver", "RetinaMode")
}

#[tokio::test]
async fn applies_the_difference_only() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ops = vec![ddraw(&w), retina(true)];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.applied, 2);
    assert!(!r.online);
    assert_eq!(retina_value(&w), Some(RegData::Sz("y".into())));
    let slot = w
        .prefix
        .pfx
        .as_path()
        .join("drive_c/windows/syswow64/ddraw.dll");
    assert_eq!(std::fs::read(&slot).unwrap(), b"cnc-ddraw");
    let on_disk = layout::load(w.prefix.dir.as_path()).unwrap();
    assert_eq!(on_disk.meta.applied.ops, ops);
    assert_eq!(on_disk.meta.overlay.links.len(), 1);
    // The same ops again: no work at all.
    let user_reg = std::fs::read(w.prefix.pfx.as_path().join("user.reg")).unwrap();
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(
        std::fs::read(w.prefix.pfx.as_path().join("user.reg")).unwrap(),
        user_reg
    );
    // A changed value replaces the old one; a dropped link is reverted.
    let r = reconcile(&mut w.prefix, &[retina(false)], &owner, None)
        .await
        .unwrap();
    assert_eq!((r.applied, r.undone), (1, 2));
    assert_eq!(retina_value(&w), Some(RegData::Sz("n".into())));
    assert_eq!(std::fs::read(&slot).unwrap(), b"wine ddraw");
    // Everything dropped: a value the template profile writes goes back to the profile's (the
    // §11.4 `Global` default), any other is deleted (Wine's default comes back).
    let csmt = PrefixOp::Registry(RegOp {
        hive: Hive::User,
        key: "Software\\Wine\\Direct3D".into(),
        value: "csmt".into(),
        data: Some(RegData::Dword(0)),
    });
    reconcile(&mut w.prefix, &[retina(true), csmt], &owner, None)
        .await
        .unwrap();
    let direct3d = |w: &World| {
        OfflineHive::load(&w.prefix.pfx.as_path().join("user.reg"))
            .unwrap()
            .get("Software\\Wine\\Direct3D", "csmt")
    };
    assert_eq!(direct3d(&w), Some(RegData::Dword(0)));
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(retina_value(&w), Some(RegData::Sz("n".into())));
    assert_eq!(direct3d(&w), None);
    assert!(w.prefix.meta.applied.ops.is_empty());
}

/// `wineboot -u` replaced the link with Wine's file: reconcile re-links it (CCR-0R.3-2), even with
/// an unchanged op list.
#[tokio::test]
async fn relinks_what_an_update_replaced_and_refuses_a_rewritten_store_file() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ops = vec![ddraw(&w)];
    reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    let slot = w
        .prefix
        .pfx
        .as_path()
        .join("drive_c/windows/syswow64/ddraw.dll");
    std::fs::remove_file(&slot).unwrap();
    std::fs::write(&slot, b"wine ddraw, newer").unwrap();
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.relinked, ["x86/ddraw"]);
    assert_eq!((r.applied, r.undone), (0, 0));
    assert!(
        std::fs::symlink_metadata(&slot)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    // The store file was written through the link: an integrity error, nothing re-linked.
    std::fs::write(w.d.path().join("store/ddraw.dll"), b"overwritten").unwrap();
    let e = reconcile(&mut w.prefix, &ops, &owner, None)
        .await
        .unwrap_err();
    assert!(matches!(e, PrefixError::Integrity(_)), "{e}");
    assert!(e.to_string().contains("store/ddraw.dll"), "{e}");
}

#[tokio::test]
async fn drives_and_user_dirs_fall_back_to_the_prefix_policy() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let pfx = w.prefix.pfx.as_path().to_path_buf();
    let game = w.d.path().join("game");
    let ops = vec![
        PrefixOp::Drive {
            letter: DriveLetter::D,
            target: Some(UnixPath::new(&game).unwrap()),
        },
        PrefixOp::Drive {
            letter: DriveLetter::Z,
            target: None,
        },
        PrefixOp::UserDirs {
            policy: wtm_model::UserDirPolicy::LinkedToHome {
                which: vec![wtm_model::UserDir::Documents],
            },
        },
    ];
    reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(drives::target(&pfx, DriveLetter::D), Some(game));
    assert!(drives::target(&pfx, DriveLetter::Z).is_none());
    assert!(matches!(
        userdirs::state(&pfx, &u, wtm_model::UserDir::Documents),
        userdirs::DirState::Link(_)
    ));
    // The fixture prefix's own policy is Open + RealDirs.
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert!(drives::target(&pfx, DriveLetter::D).is_none());
    assert_eq!(
        drives::target(&pfx, DriveLetter::Z),
        Some(std::path::PathBuf::from("/"))
    );
    assert_eq!(
        userdirs::state(&pfx, &u, wtm_model::UserDir::Documents),
        userdirs::DirState::Real
    );
}

#[tokio::test]
async fn ops_owned_by_later_work_packages_are_refused_up_front() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let file = PrefixOp::File(FileEdit {
        path: "C:/x.ini".into(),
        format: FileFormat::Ini,
        section: None,
        key: "k".into(),
        value: Some("v".into()),
    });
    let e = reconcile(&mut w.prefix, &[retina(true), file], &owner, None)
        .await
        .unwrap_err();
    assert!(matches!(e, PrefixError::Unsupported(_)));
    assert_eq!(retina_value(&w), None, "nothing was applied");
}

/// cnc-ddraw's `ddraw.ini` shape: CRLF, its `[ddraw]` section with exclusive fullscreen.
const DDRAW_INI: &[u8] = b"; cnc-ddraw\r\n[ddraw]\r\nfullscreen=false\r\nwindowed=false\r\n\
maintas=false\r\n\r\n[Barney]\r\nmaintas=false\r\n";

/// The seed cnc-ddraw's link declares in the catalog, from the store's `<store>/ddraw.ini`.
fn ddraw_ini(w: &World, store: &str) -> PrefixOp {
    let dir = w.d.path().join(store);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ddraw.ini"), DDRAW_INI).unwrap();
    PrefixOp::Seed(wtm_model::SeedFile {
        path: wtm_model::RelPath::new("drive_c/windows/syswow64/ddraw.ini").unwrap(),
        template: UnixPath::new(dir.join("ddraw.ini")).unwrap(),
        section: "ddraw".into(),
        set: ["windowed", "fullscreen", "maintas"]
            .into_iter()
            .map(|k| (k.to_owned(), "true".to_owned()))
            .collect(),
    })
}

fn borderless() -> Vec<u8> {
    b"; cnc-ddraw\r\n[ddraw]\r\nfullscreen=true\r\nwindowed=true\r\nmaintas=true\r\n\r\n\
[Barney]\r\nmaintas=false\r\n"
        .to_vec()
}

const INI: &str = "drive_c/windows/syswow64/ddraw.ini";

#[tokio::test]
async fn seeds_a_links_config_beside_it_and_keeps_the_users_file() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.applied, 2);
    assert_eq!(r.seeded, [INI]);
    assert!(r.kept.is_empty());
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(
        layout::load(w.prefix.dir.as_path())
            .unwrap()
            .meta
            .applied
            .ops,
        ops
    );
    // Idempotent: the same ops do no work and leave the file alone.
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert!(r.is_noop(), "{r:?}");
    // Deleted since: it comes back before the next launch.
    std::fs::remove_file(&ini).unwrap();
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.applied, 0);
    assert_eq!(r.seeded, [INI]);
    assert!(!r.is_noop());
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    // The user's edit is never overwritten, and is reported.
    let edited = b"[ddraw]\r\nwindowed=true\r\nfullscreen=false\r\n";
    std::fs::write(&ini, edited).unwrap();
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.kept, [INI]);
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), edited);
    // Dropped (the next step is wined3d): the link goes, the user's file stays.
    let r = reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(r.undone, 2);
    assert_eq!(std::fs::read(&ini).unwrap(), edited);
    assert_eq!(
        std::fs::read(
            w.prefix
                .pfx
                .as_path()
                .join("drive_c/windows/syswow64/ddraw.dll")
        )
        .unwrap(),
        b"wine ddraw"
    );
}

#[tokio::test]
async fn a_dropped_seed_removes_the_products_file_and_cnc_ddraws_default_is_replaced() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    // cnc-ddraw ran here before the seed existed and wrote its own default.
    std::fs::write(&ini, DDRAW_INI).unwrap();
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert!(!ini.exists(), "the product's file goes with its op");
}

#[tokio::test]
async fn a_new_artifact_version_rewrites_the_products_file() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let PrefixOp::Seed(old) = ddraw_ini(&w, "store/v1") else {
        unreachable!()
    };
    let old = wtm_model::SeedFile {
        set: [("windowed".to_owned(), "true".to_owned())].into(),
        ..old
    };
    reconcile(&mut w.prefix, &[PrefixOp::Seed(old)], &owner, None)
        .await
        .unwrap();
    assert_ne!(std::fs::read(&ini).unwrap(), borderless());
    let new = ddraw_ini(&w, "store/v2");
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!((r.applied, r.undone), (1, 1));
    assert_eq!(
        std::fs::read(&ini).unwrap(),
        borderless(),
        "the replaced op's undo leaves the new file"
    );
}

#[tokio::test]
async fn the_stock_values_the_user_set_back_are_kept() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    // The user opts out of borderless: the three keys back to `false`, which is cnc-ddraw's own
    // ini byte for byte.
    let reverted = String::from_utf8(borderless())
        .unwrap()
        .replacen("\nfullscreen=true\r", "\nfullscreen=false\r", 1)
        .replacen("\nwindowed=true\r", "\nwindowed=false\r", 1)
        .replacen("\nmaintas=true\r", "\nmaintas=false\r", 1);
    assert_eq!(reverted.as_bytes(), DDRAW_INI);
    std::fs::write(&ini, &reverted).unwrap();
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.kept, [INI]);
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
}

#[tokio::test]
async fn a_new_artifact_version_with_the_same_ini_keeps_the_products_file() {
    // Only the template's path changes (same bytes, same keys), so both ops render the same
    // file: the old op's undo must not remove what the new one just confirmed (cnc-ddraw would
    // then write its exclusive-fullscreen default on its next load).
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let old = ddraw_ini(&w, "store/v1");
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&old), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.seeded, [INI]);
    let new = ddraw_ini(&w, "store/v2");
    assert_ne!(old, new);
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!((r.applied, r.undone), (1, 1));
    assert!(r.seeded.is_empty(), "already the rendering: {r:?}");
    assert!(r.kept.is_empty(), "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(
        layout::load(w.prefix.dir.as_path())
            .unwrap()
            .meta
            .applied
            .ops,
        [new]
    );
}

// The seed record (`pfx/.wintomac/seeds.toml`): what the product last wrote outlives a dropped
// seed ("M4: Core, cnc-ddraw borderless default" §7).

fn sha(bytes: &[u8]) -> wtm_model::Digest {
    use sha2::{Digest as _, Sha256};
    wtm_model::Digest(Sha256::digest(bytes).into())
}

/// What the prefix's record on disk says the product last wrote at [`INI`].
fn recorded(w: &World) -> Option<wtm_model::Digest> {
    seed::Record::load(w.prefix.pfx.as_path())
        .unwrap()
        .last_written(&wtm_model::RelPath::new(INI).unwrap())
        .copied()
}

/// The user opts out of borderless: `fullscreen`, `windowed` and `maintas` back to `false` in
/// the product's file, which is cnc-ddraw's own ini byte for byte.
fn set_stock_values_by_hand(ini: &std::path::Path) {
    let reverted = String::from_utf8(std::fs::read(ini).unwrap())
        .unwrap()
        .replacen("\nfullscreen=true\r", "\nfullscreen=false\r", 1)
        .replacen("\nwindowed=true\r", "\nwindowed=false\r", 1)
        .replacen("\nmaintas=true\r", "\nmaintas=false\r", 1);
    assert_eq!(reverted.as_bytes(), DDRAW_INI);
    std::fs::write(ini, &reverted).unwrap();
}

#[tokio::test]
async fn a_dropped_and_re_added_seed_keeps_the_stock_values_the_user_set() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(recorded(&w), Some(sha(&borderless())));
    set_stock_values_by_hand(&ini);
    // The renderer changes away (wined3d): the link and the seed are dropped.
    let r = reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(r.undone, 2);
    assert_eq!(
        std::fs::read(&ini).unwrap(),
        DDRAW_INI,
        "the user's file stays"
    );
    assert_eq!(
        recorded(&w),
        Some(sha(&borderless())),
        "the record outlives the op"
    );
    // Back to cnc-ddraw: no seed of the path is applied, and the stock values stay the user's.
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.applied, 2);
    assert!(r.seeded.is_empty(), "{r:?}");
    assert_eq!(r.kept, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
    // And on every launch after.
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.kept, [INI]);
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
}

#[tokio::test]
async fn a_dropped_and_re_added_seed_rewrites_the_products_untouched_file() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    // Dropped and re-added: the product's file goes with its op and comes back identical.
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert!(!ini.exists(), "the product's file goes with its op");
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(recorded(&w), Some(sha(&borderless())));
    // Dropped after its artifact left the store: the dropped op's rendering cannot be computed
    // any more, and the record still says the file is the product's.
    std::fs::remove_file(w.d.path().join("store/ddraw.ini")).unwrap();
    let r = reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(r.undone, 2);
    assert!(!ini.exists(), "the record knows the product's file");
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
}

#[tokio::test]
async fn a_new_artifact_version_rewrites_the_products_file_after_the_old_one_left_the_store() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let PrefixOp::Seed(old) = ddraw_ini(&w, "store/v1") else {
        unreachable!()
    };
    let old = wtm_model::SeedFile {
        set: [("windowed".to_owned(), "true".to_owned())].into(),
        ..old
    };
    reconcile(&mut w.prefix, &[PrefixOp::Seed(old)], &owner, None)
        .await
        .unwrap();
    let windowed = std::fs::read(&ini).unwrap();
    assert_ne!(windowed, borderless());
    assert_eq!(recorded(&w), Some(sha(&windowed)));
    // v1 is gone from the store before the launch that brings v2.
    std::fs::remove_file(w.d.path().join("store/v1/ddraw.ini")).unwrap();
    let new = ddraw_ini(&w, "store/v2");
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.seeded, [INI], "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(recorded(&w), Some(sha(&borderless())));
}

#[tokio::test]
async fn a_dropped_and_re_added_seed_keeps_the_users_edit() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    let mut edited = borderless();
    edited.extend_from_slice(b"posX=10\r\n");
    std::fs::write(&ini, &edited).unwrap();
    let r = reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(r.undone, 2);
    assert_eq!(std::fs::read(&ini).unwrap(), edited, "kept at the drop");
    assert_eq!(recorded(&w), Some(sha(&borderless())), "the entry stays");
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.kept, [INI]);
    assert!(r.seeded.is_empty(), "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), edited, "kept at the re-add");
}

#[tokio::test]
async fn an_absent_file_is_written_and_recorded_and_a_prefix_without_seeds_has_no_record() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let record = w.prefix.pfx.as_path().join(seed::RECORD);
    // Ops without a seed never read or write the record.
    let no_seed = vec![ddraw(&w), retina(true)];
    let r = reconcile(&mut w.prefix, &no_seed, &owner, None)
        .await
        .unwrap();
    assert_eq!(r.applied, 2);
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert!(!record.exists(), "no seed, no record");
    // Absent: written, and recorded.
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(recorded(&w), Some(sha(&borderless())));
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(text.starts_with("schema = 1\n"), "{text}");
    // The seed alone is dropped (the link stays) and the product's file goes; absent when the
    // seed comes back, so written again.
    let link_only = vec![ddraw(&w)];
    let r = reconcile(&mut w.prefix, &link_only, &owner, None)
        .await
        .unwrap();
    assert_eq!(r.undone, 1);
    assert!(!ini.exists());
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
}

/// The state `5dc85d3` (the seed before its record) leaves: the seed op applied, the product's
/// file written, and no record.
fn seeded_before_the_record(prefix: &mut InstalledPrefix, op: &PrefixOp) {
    std::fs::write(prefix.pfx.as_path().join(INI), borderless()).unwrap();
    prefix.meta.applied.ops = vec![op.clone()];
    layout::write_meta(prefix).unwrap();
    assert!(!prefix.pfx.as_path().join(seed::RECORD).exists());
}

#[tokio::test]
async fn a_prefix_seeded_before_the_record_adopts_its_applied_seed() {
    let u = user();
    // The user set the stock values back by hand under that build, and this build's first
    // reconcile drops the seed (the renderer changed away), then cnc-ddraw comes back.
    let mut w = world();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let op = ddraw_ini(&w, "store");
    seeded_before_the_record(&mut w.prefix, &op);
    set_stock_values_by_hand(&ini);
    let r = reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(r.undone, 1);
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
    assert_eq!(
        recorded(&w),
        Some(sha(&borderless())),
        "migrated: the applied seed's rendering is what the product wrote"
    );
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&op), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.kept, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI, "still the user's");

    // Untouched under that build: this build's first reconcile with the same plan records it,
    // and a drop then removes it.
    let mut w = world();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let op = ddraw_ini(&w, "store");
    seeded_before_the_record(&mut w.prefix, &op);
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&op), &owner, None)
        .await
        .unwrap();
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(recorded(&w), Some(sha(&borderless())));
    set_stock_values_by_hand(&ini);
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&op), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.kept, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);

    let mut w = world();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let op = ddraw_ini(&w, "store");
    seeded_before_the_record(&mut w.prefix, &op);
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert!(
        !ini.exists(),
        "the product's untouched file goes with its op"
    );
}

#[tokio::test]
async fn a_prefix_never_seeded_still_gets_cnc_ddraws_own_default_replaced() {
    // A prefix that ran cnc-ddraw before the seed existed has no seed applied and no record.
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    std::fs::write(&ini, DDRAW_INI).unwrap();
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert_eq!(r.seeded, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(recorded(&w), Some(sha(&borderless())));
}

// Review of 9cc52bb (the seed record).

/// The seed of [`INI`] that sets only `windowed`, from `<store>/ddraw.ini`: a rendering other
/// than [`borderless`].
fn windowed_only(w: &World, store: &str) -> PrefixOp {
    let PrefixOp::Seed(s) = ddraw_ini(w, store) else {
        unreachable!()
    };
    PrefixOp::Seed(wtm_model::SeedFile {
        set: [("windowed".to_owned(), "true".to_owned())].into(),
        ..s
    })
}

/// Finding 1: a crash between the ini's write and the record's (and the meta's) leaves the
/// record and the applied ops of the version before; the next reconcile finds the file current
/// and records it, so a later drop removes the product's file.
#[tokio::test]
async fn a_record_left_stale_by_a_crash_is_made_right_by_the_next_check() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let record = w.prefix.pfx.as_path().join(seed::RECORD);
    let old = windowed_only(&w, "store/v1");
    reconcile(&mut w.prefix, std::slice::from_ref(&old), &owner, None)
        .await
        .unwrap();
    let windowed = std::fs::read(&ini).unwrap();
    assert_eq!(recorded(&w), Some(sha(&windowed)));
    let stale = std::fs::read(&record).unwrap();
    let new = ddraw_ini(&w, "store/v2");
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.seeded, [INI]);
    // The crash: the ini is v2's, the record and the applied ops are still v1's.
    std::fs::write(&record, &stale).unwrap();
    w.prefix.meta.applied.ops = vec![old];
    layout::write_meta(&w.prefix).unwrap();
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert!(r.seeded.is_empty() && r.kept.is_empty(), "current: {r:?}");
    assert_eq!(
        recorded(&w),
        Some(sha(&borderless())),
        "the file found current is recorded"
    );
    // The renderer changes away: the product's file goes with its op.
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert!(!ini.exists(), "the product's file goes with its op");
}

/// Finding 2: a prefix seeded before the record whose applied seed's template has left the
/// store (so nothing can be adopted) keeps the stock values the user set back by hand when a new
/// version comes, and across a later drop and re-add.
#[tokio::test]
async fn a_prefix_seeded_before_the_record_keeps_the_stock_values_after_its_template_left() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let old = ddraw_ini(&w, "store/v1");
    seeded_before_the_record(&mut w.prefix, &old);
    set_stock_values_by_hand(&ini);
    std::fs::remove_file(w.d.path().join("store/v1/ddraw.ini")).unwrap();
    let new = ddraw_ini(&w, "store/v2");
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.kept, [INI], "{r:?}");
    assert!(r.seeded.is_empty(), "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI, "the user's");
    assert_eq!(recorded(&w), None, "nothing known, nothing recorded");
    // The next launch adopts the applied new op; still the user's, also after a drop and a re-add.
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.kept, [INI]);
    assert_eq!(recorded(&w), Some(sha(&borderless())));
    reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.kept, [INI]);
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
}

/// Finding 3: a seed that fails (its template is missing) still leaves the record of a seed
/// written before it, so the stock values the user sets before the next launch stay the user's
/// although the failed reconcile applied no op.
#[tokio::test]
async fn a_seed_that_fails_still_saves_the_record_of_one_written_before_it() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let first = ddraw_ini(&w, "store");
    let PrefixOp::Seed(other) = ddraw_ini(&w, "store/gone") else {
        unreachable!()
    };
    std::fs::remove_file(w.d.path().join("store/gone/ddraw.ini")).unwrap();
    let other = PrefixOp::Seed(wtm_model::SeedFile {
        path: wtm_model::RelPath::new("drive_c/windows/system32/ddraw.ini").unwrap(),
        ..other
    });
    let e = reconcile(&mut w.prefix, &[first.clone(), other], &owner, None)
        .await
        .unwrap_err();
    assert!(matches!(e, PrefixError::NotFound(_)), "{e:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(
        recorded(&w),
        Some(sha(&borderless())),
        "the first seed's write is recorded"
    );
    assert!(
        layout::load(w.prefix.dir.as_path())
            .unwrap()
            .meta
            .applied
            .ops
            .is_empty(),
        "no op applied"
    );
    set_stock_values_by_hand(&ini);
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&first), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.kept, [INI], "{r:?}");
    assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
}

/// Finding 4: a record that cannot be read (a power-loss truncation, a cut-off entry, a newer
/// build's schema) never stops the reconcile, so the launch and a renderer switch go on; nothing
/// found is the product's, the bad record is left as it is, and once it is removed the next
/// reconcile rebuilds it from the applied seeds.
#[tokio::test]
async fn an_unreadable_seed_record_never_stops_the_reconcile() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let record = w.prefix.pfx.as_path().join(seed::RECORD);
    let ops = vec![ddraw(&w), ddraw_ini(&w, "store")];
    reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    let bad_records: [&[u8]; 3] = [
        b"",
        b"schema = 1\n[written]\n\"drive_c/windows/syswow64/ddraw.ini\" = \"ab",
        b"schema = 2\n",
    ];
    for bad in bad_records {
        std::fs::write(&record, bad).unwrap();
        // The launch: the user's stock values are kept, and the record is reported.
        set_stock_values_by_hand(&ini);
        let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
        assert_eq!(r.kept, [INI], "{r:?}");
        assert!(r.seeded.is_empty(), "{r:?}");
        let note = r.seed_record.as_deref().unwrap_or_default();
        assert!(
            note.contains("cannot be read") && note.contains(&record.display().to_string()),
            "{note}"
        );
        assert_eq!(std::fs::read(&ini).unwrap(), DDRAW_INI);
        // The renderer changes away: the drop goes on, and no file is taken for the product's,
        // not even one that holds the rendering.
        std::fs::write(&ini, borderless()).unwrap();
        let r = reconcile(&mut w.prefix, &[], &owner, None).await.unwrap();
        assert_eq!(r.undone, 2);
        assert!(r.seed_record.is_some(), "{r:?}");
        assert_eq!(std::fs::read(&ini).unwrap(), borderless(), "it stays");
        // Back to cnc-ddraw: an absent file is still written.
        std::fs::remove_file(&ini).unwrap();
        let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
        assert_eq!(r.seeded, [INI]);
        assert_eq!(std::fs::read(&ini).unwrap(), borderless());
        assert_eq!(std::fs::read(&record).unwrap(), bad, "never written over");
    }
    // Removed: the next reconcile rebuilds the record from the applied seeds.
    std::fs::remove_file(&record).unwrap();
    let r = reconcile(&mut w.prefix, &ops, &owner, None).await.unwrap();
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(r.seed_record, None);
    assert_eq!(recorded(&w), Some(sha(&borderless())));
}

/// Finding 4, the other way round: a record that cannot be saved does not fail the reconcile
/// either; the record on disk stays as it was, and a later reconcile that finds the product's
/// file unchanged records it.
#[tokio::test]
async fn a_seed_record_that_cannot_be_saved_never_stops_the_reconcile() {
    let mut w = world();
    let u = user();
    let owner = Owner {
        user: &u,
        home: w.d.path(),
    };
    let ini = w.prefix.pfx.as_path().join(INI);
    let old = windowed_only(&w, "store/v1");
    reconcile(&mut w.prefix, std::slice::from_ref(&old), &owner, None)
        .await
        .unwrap();
    let windowed = std::fs::read(&ini).unwrap();
    // The record's temp file name is taken by a directory, so it cannot be replaced.
    let blocker = w.prefix.pfx.as_path().join(format!("{}.tmp", seed::RECORD));
    std::fs::create_dir_all(&blocker).unwrap();
    let new = ddraw_ini(&w, "store/v2");
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert_eq!(r.seeded, [INI]);
    let note = r.seed_record.as_deref().unwrap_or_default();
    assert!(note.contains("could not be saved"), "{note}");
    assert_eq!(std::fs::read(&ini).unwrap(), borderless());
    assert_eq!(recorded(&w), Some(sha(&windowed)), "as it was");
    std::fs::remove_dir(&blocker).unwrap();
    let r = reconcile(&mut w.prefix, std::slice::from_ref(&new), &owner, None)
        .await
        .unwrap();
    assert!(r.is_noop(), "{r:?}");
    assert_eq!(r.seed_record, None);
    assert_eq!(recorded(&w), Some(sha(&borderless())));
}
