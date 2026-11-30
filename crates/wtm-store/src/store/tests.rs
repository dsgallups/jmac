use super::*;
use crate::receipt::{ReceiptSource, TreeSummary};
use std::os::unix::fs::MetadataExt as _;
use wtm_model::{CatalogRev, Provenance, SourceStatus, Verification};

fn never() -> bool {
    false
}

fn aref(id: &str, byte: u8) -> ArtifactRef {
    ArtifactRef {
        id: ArtifactId::new(id).unwrap(),
        version: "1".into(),
        sha256: Digest([byte; 32]),
    }
}

fn store(t: &tempfile::TempDir) -> Store {
    Store::open(Paths::custom(t.path().join("data"))).unwrap()
}

/// Stages a small tree, writes its manifest and commits it as `r`.
fn install(s: &Store, r: &ArtifactRef) -> Installed {
    let staging = s.staging_dir().unwrap();
    let tree = staging.tree();
    fs::create_dir_all(tree.join("bin")).unwrap();
    fs::write(tree.join("bin/tool"), b"#!/bin/sh\n").unwrap();
    fs::set_permissions(tree.join("bin/tool"), Permissions::from_mode(0o755)).unwrap();
    fs::write(tree.join("data.txt"), r.id.as_str()).unwrap();
    std::os::unix::fs::symlink("data.txt", tree.join("link")).unwrap();
    let m = TreeManifest::hash_tree(&tree, &never).unwrap();
    m.write(&tree).unwrap();
    let receipt = receipt(r, m.summary());
    let i = s.commit(&staging, &receipt).unwrap();
    staging.discard().unwrap();
    i
}

fn receipt(r: &ArtifactRef, tree: TreeSummary) -> Receipt {
    Receipt {
        schema: Receipt::SCHEMA,
        artifact: r.clone(),
        kind: r.id.kind(),
        installed_at: 1,
        catalog_rev: Some(CatalogRev::new("2026-11-02.2").unwrap()),
        source: ReceiptSource::Fetch,
        archive_size: 10,
        unix_arch: None,
        tree,
        provenance: Provenance {
            urls: vec!["https://example.invalid/a.tar.gz".into()],
            verification: Verification::UpstreamDigest,
            first_seen: None,
            licence: "MIT".into(),
            source: SourceStatus::Missing {
                note: "test".into(),
            },
            redistributable: false,
        },
        transform: None,
    }
}

#[test]
fn commit_makes_a_read_only_tree_with_its_receipt_last() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let r = aref("renderer/dxmt-0.80", 0x8f);
    let i = install(&s, &r);
    assert_eq!(i.dir, s.paths().artifact_dir(&r));
    assert!(i.dir.ends_with("artifacts/renderers/dxmt-0.80-8f8f8f8f"));
    assert!(
        fsutil::write_bits(&i.dir).unwrap().is_empty(),
        "no write bit anywhere"
    );
    let mode = |p: &str| fs::symlink_metadata(i.dir.join(p)).unwrap().mode() & 0o7777;
    assert_eq!(mode("bin/tool"), 0o555);
    assert_eq!(mode("data.txt"), 0o444);
    assert_eq!(mode("bin"), 0o555);
    assert_eq!(mode("receipt.toml"), 0o444);
    assert_eq!(mode("tree.sha256"), 0o444);
    assert_eq!(fs::symlink_metadata(&i.dir).unwrap().mode() & 0o7777, 0o555);
    assert_eq!(s.installed().unwrap(), std::slice::from_ref(&i));
    assert_eq!(s.installed_build(&r).unwrap(), Some(i.clone()));
    assert!(s.verify(&r, &never).unwrap().is_empty());
    assert_eq!(
        s.staging_entries().unwrap(),
        0,
        "the staging dir went with discard"
    );
    let a = i.installed_artifact().unwrap();
    assert_eq!(a.kind, ArtifactKind::Renderer);
    // A second commit of the same build is refused rather than overwriting it.
    let staging = s.staging_dir().unwrap();
    assert!(s.commit(&staging, &i.receipt).is_err());
}

#[test]
fn verify_finds_content_and_mode_damage_and_repair_fixes_modes() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let r = aref("component/tool-1", 1);
    let i = install(&s, &r);
    // A write bit on one file only: mode damage, content intact.
    fs::set_permissions(i.dir.join("data.txt"), Permissions::from_mode(0o644)).unwrap();
    let d = s.verify(&r, &never).unwrap();
    assert_eq!(d, [Damage::WriteBit("data.txt".into())]);
    assert_eq!(
        s.installed_build(&r).unwrap().unwrap().state,
        IndexState::Broken
    );
    assert!(s.repair_modes(&r, &never).unwrap());
    assert!(s.verify(&r, &never).unwrap().is_empty());
    assert_eq!(
        s.installed_build(&r).unwrap().unwrap().state,
        IndexState::Installed
    );

    // Content damage: repair_modes declines; the caller reinstalls.
    fs::set_permissions(&i.dir, Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(i.dir.join("data.txt"), Permissions::from_mode(0o644)).unwrap();
    fs::write(i.dir.join("data.txt"), b"tampered").unwrap();
    fs::write(i.dir.join("planted"), b"x").unwrap();
    let d = s.verify(&r, &never).unwrap();
    assert!(d.contains(&Damage::Changed("data.txt".into())), "{d:?}");
    assert!(d.contains(&Damage::Extra("planted".into())), "{d:?}");
    assert!(d.contains(&Damage::WriteBit(".".into())), "{d:?}");
    assert!(!s.repair_modes(&r, &never).unwrap());
    assert!(s.remove_build(&r).unwrap().0 > 0);
    assert!(!i.dir.exists());
    assert!(s.installed().unwrap().is_empty());
}

#[test]
fn a_tampered_manifest_is_damage() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let r = aref("component/tool-1", 1);
    let i = install(&s, &r);
    fs::set_permissions(&i.dir, Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(i.dir.join("tree.sha256"), Permissions::from_mode(0o644)).unwrap();
    let text = fs::read_to_string(i.dir.join("tree.sha256")).unwrap();
    fs::write(
        i.dir.join("tree.sha256"),
        text.replace("data.txt", "data.TXT"),
    )
    .unwrap();
    assert_eq!(
        s.verify(&r, &never).unwrap(),
        [Damage::Changed("tree.sha256".into())]
    );
}

#[test]
fn startup_cleanup_removes_what_no_live_job_holds() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    // A crashed extraction: staging dir whose lock nobody holds.
    let crashed = s.paths().staging().join("01JCRASHED0000000000000000");
    fs::create_dir_all(crashed.join("tree/sub")).unwrap();
    fs::write(crashed.join(".lock"), b"").unwrap();
    fs::set_permissions(crashed.join("tree/sub"), Permissions::from_mode(0o555)).unwrap();
    // A live one (this process holds it).
    let live = s.staging_dir().unwrap();
    // An interrupted commit: renamed, read-only, no receipt.
    let unmarked = s
        .paths()
        .artifact_kind_dir(ArtifactKind::Runtime)
        .join("sikarugir-11.0_1-67e29fb3");
    fs::create_dir_all(unmarked.join("bin")).unwrap();
    fsutil::make_read_only(&unmarked, true).unwrap();
    // Unmarked, but its artifact is being installed right now.
    let busy = s
        .paths()
        .artifact_kind_dir(ArtifactKind::Renderer)
        .join("dxmt-0.80-8f260e36");
    fs::create_dir_all(&busy).unwrap();
    let busy_lock = s
        .lock_artifact(
            &ArtifactId::new("renderer/dxmt-0.80").unwrap(),
            Duration::ZERO,
            &never,
        )
        .unwrap();
    // A grouping directory (the D3DMetal import layout) is not an artifact tree.
    let group = s
        .paths()
        .artifact_kind_dir(ArtifactKind::Imported)
        .join("d3dmetal");
    fs::create_dir_all(&group).unwrap();
    // A temporary file of an interrupted atomic write.
    fsutil::ensure_dir(&s.paths().downloads()).unwrap();
    fs::write(s.paths().downloads().join(".x.part.json.tmp-1-2"), b"{").unwrap();
    let committed = install(&s, &aref("component/tool-1", 1));

    let rep = s.startup_cleanup().unwrap();
    assert_eq!(
        (rep.staging, rep.unmarked, rep.temp_files),
        (1, 1, 1),
        "{rep:?}"
    );
    assert!(!crashed.exists() && !unmarked.exists());
    assert!(live.root().exists() && busy.exists() && group.exists() && committed.dir.exists());
    assert_eq!(s.staging_entries().unwrap(), 1);
    drop((live, busy_lock));
    let rep = s.startup_cleanup().unwrap();
    assert_eq!((rep.staging, rep.unmarked), (0, 1), "{rep:?}");
    assert_eq!(s.staging_entries().unwrap(), 0);
}

#[test]
fn startup_cleanup_keeps_what_it_must_not_walk_and_still_finishes() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    fsutil::ensure_dir(&s.paths().staging()).unwrap();
    // Not a directory: no staging entry of ours, kept (and still counted by `doctor`).
    fs::write(s.paths().staging().join("stray"), b"x").unwrap();
    // An ordinary crashed staging directory: removed.
    let crashed = s.paths().staging().join("01JCRASHED0000000000000000");
    fs::create_dir_all(crashed.join("tree")).unwrap();
    // An interrupted commit: the kept staging entry does not stop its removal (review).
    let unmarked = s
        .paths()
        .artifact_kind_dir(ArtifactKind::Runtime)
        .join("sikarugir-11.0_1-67e29fb3");
    fs::create_dir_all(&unmarked).unwrap();
    let rep = s.startup_cleanup().unwrap();
    assert_eq!((rep.staging, rep.unmarked, rep.kept), (1, 1, 1), "{rep:?}");
    assert!(s.paths().staging().join("stray").is_file());
    assert!(!crashed.exists() && !unmarked.exists());
    assert_eq!(s.staging_entries().unwrap(), 1);
    // Mount points are found by their volume (devfs is never the root's), links not followed.
    assert!(!is_dir_on_volume_of(Path::new("/dev"), Path::new("/")));
    let d = t.path().join("plain");
    fs::create_dir_all(d.join("sub")).unwrap();
    std::os::unix::fs::symlink("/dev", d.join("sub/dev")).unwrap();
    assert!(is_dir_on_volume_of(&d.join("sub"), &d) && !holds_mount(&d));
}

#[test]
fn preflight_refuses_below_the_reserve() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t)
        .with_free_space(|_| Ok(Bytes::from_gib(6).0))
        .with_reserve(RESERVE);
    s.preflight(Bytes::from_mib(512)).unwrap();
    match s.preflight(Bytes::from_gib(2)) {
        Err(StoreError::NoSpace {
            required,
            available,
        }) => {
            assert_eq!(required, Bytes::from_gib(7));
            assert_eq!(available, Bytes::from_gib(6));
        }
        other => panic!("{other:?}"),
    }
    assert!(store(&t).free_space().unwrap().0 > 0, "statvfs works");
}

/// A free-space probe over a pretend volume of `cap` bytes, of which `downloads/` and `extra`
/// are used: deleting an archive frees its bytes, as on a real disk.
fn pretend_volume(
    downloads: PathBuf,
    cap: u64,
    extra: std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> impl Fn(&Path) -> Result<u64> + Send + Sync + 'static {
    move |_| {
        let used: u64 = fs::read_dir(&downloads)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.metadata().ok())
                    .map(|m| m.len())
                    .sum()
            })
            .unwrap_or(0);
        Ok(cap.saturating_sub(used + extra.load(std::sync::atomic::Ordering::SeqCst)))
    }
}

/// A kept archive of `r` with `size` bytes, last used at `used` (unix seconds).
fn keep_archive(s: &Store, r: &ArtifactRef, size: u64, used: i64) {
    let p = s.paths().download_archive(&r.sha256.to_hex());
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::File::create(&p).unwrap().set_len(size).unwrap();
    s.register_archive(r, size, "fetch").unwrap();
    s.with_db(|db| {
        db.conn.execute(
            "UPDATE archives SET last_used_at = ?1 WHERE sha256 = ?2",
            rusqlite::params![used, r.sha256.to_hex()],
        )?;
        Ok(())
    })
    .unwrap();
}

fn kept(s: &Store, r: &ArtifactRef) -> bool {
    s.paths().download_archive(&r.sha256.to_hex()).exists()
}

#[test]
fn preflight_at_asks_the_volume_of_its_target() {
    let t = tempfile::tempdir().unwrap();
    let probed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = probed.clone();
    let s = store(&t)
        .with_free_space(move |p| {
            seen.lock().unwrap().push(p.to_path_buf());
            Ok(Bytes::from_gib(6).0)
        })
        .with_reserve(RESERVE);
    let external = UnixPath::new("/Volumes/Games/SteamLibrary/steamapps/common/X").unwrap();
    s.preflight_at(&external, crate::space::CLONE).unwrap();
    match s.preflight_at(&external, crate::space::STEAM_BOOTSTRAP) {
        Err(StoreError::NoSpace {
            required,
            available,
        }) => {
            assert_eq!(
                required,
                Bytes::from_gib(5).saturating_add(crate::space::STEAM_BOOTSTRAP)
            );
            assert_eq!(available, Bytes::from_gib(6));
        }
        other => panic!("{other:?}"),
    }
    assert!(
        probed
            .lock()
            .unwrap()
            .iter()
            .all(|p| p == external.as_path()),
        "the target's volume is asked, not the data root's"
    );
    // The default probe answers for the nearest existing ancestor (a folder about to be made).
    let real = store(&t);
    let later = UnixPath::new(t.path().join("data/not/yet/made")).unwrap();
    assert!(real.free_at(later.as_path()).unwrap().0 > 0);
    assert_eq!(real.reserve(), RESERVE);
}

#[test]
fn preflight_evicts_unpinned_archives_oldest_first_then_checks_again() {
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path().join("data"));
    let extra = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let s = Store::open(paths.clone())
        .unwrap()
        .with_free_space(pretend_volume(paths.downloads(), 20_000, extra))
        .with_reserve(Bytes(1_000));
    let (old_pinned, old, mid, new) = (
        aref("renderer/dxmt-0.80", 1),
        aref("renderer/dxmt-0.70", 2),
        aref("component/winetricks-20250102", 3),
        aref("runtime/old-1", 4),
    );
    keep_archive(&s, &old_pinned, 4_000, 10);
    keep_archive(&s, &old, 4_000, 20);
    keep_archive(&s, &mid, 4_000, 30);
    keep_archive(&s, &new, 4_000, 40);
    crate::space::set_pinned(paths.data(), [old_pinned.sha256].into());
    // 4 000 free; 11 000 needed (10 000 + the reserve): the two oldest unpinned archives go.
    s.preflight(Bytes(10_000)).unwrap();
    assert!(kept(&s, &old_pinned), "a current pin keeps its archive");
    assert!(!kept(&s, &old) && !kept(&s, &mid), "oldest first");
    assert!(kept(&s, &new), "no more than the shortfall");
    let rows = s.with_db(|db| db.archive_uses()).unwrap();
    assert_eq!(rows.len(), 2, "their rows go with them");
    let log = s.with_db(|db| db.purge_log_recent(5)).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!((log[0].what.as_str(), log[0].removed), ("evict", 2));
    assert_eq!(log[0].freed, Bytes(8_000));
    // Too much even with everything unpinned gone: refused, with the numbers after eviction.
    match s.preflight(Bytes(30_000)) {
        Err(StoreError::NoSpace {
            required,
            available,
        }) => {
            assert_eq!(required, Bytes(31_000));
            assert_eq!(available, Bytes(16_000));
        }
        other => panic!("{other:?}"),
    }
    assert!(kept(&s, &old_pinned) && !kept(&s, &new));
}

/// Onboarding's preflight subtracts the archives it keeps from its estimate, then asks the store:
/// eviction must not delete the very archives that estimate counted on. Until the root's pins are
/// registered (Core's R1), nothing is evicted; once they are, a pinned archive stays.
#[test]
fn preflight_evicts_nothing_until_the_pins_are_registered() {
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path().join("data"));
    let s = Store::open(paths.clone())
        .unwrap()
        .with_free_space(pretend_volume(
            paths.downloads(),
            20_000,
            std::sync::Arc::new(0.into()),
        ))
        .with_reserve(Bytes(1_000));
    let (onboarding, stale) = (
        aref("runtime/sikarugir-11.0_1", 5),
        aref("runtime/sikarugir-10.0_1", 6),
    );
    keep_archive(&s, &onboarding, 8_000, 1);
    // 12 000 free; the onboarding build needs 19 500 with its archive, 11 500 without it.
    assert!(crate::space::pinned(paths.data()).is_none());
    match s.preflight(Bytes(11_500)) {
        Err(StoreError::NoSpace {
            required,
            available,
        }) => assert_eq!((required, available), (Bytes(12_500), Bytes(12_000))),
        other => panic!("{other:?}"),
    }
    assert!(
        kept(&s, &onboarding),
        "no pins registered: nothing is evicted"
    );
    assert!(s.with_db(|db| db.purge_log_recent(5)).unwrap().is_empty());
    // With the catalog's pins, the onboarding build's archive stays and an unpinned one goes.
    keep_archive(&s, &stale, 4_000, 0);
    crate::space::set_pinned(paths.data(), [onboarding.sha256].into());
    // 8 000 free, 8 500 needed: the unpinned archive goes.
    s.preflight(Bytes(7_500)).unwrap();
    assert!(kept(&s, &onboarding) && !kept(&s, &stale));
    assert!(matches!(
        s.preflight(Bytes(12_000)),
        Err(StoreError::NoSpace { .. })
    ));
    assert!(kept(&s, &onboarding), "a pinned archive is never evicted");
}

#[test]
fn preflight_never_evicts_an_archive_a_job_holds() {
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path().join("data"));
    let s = Store::open(paths.clone())
        .unwrap()
        .with_free_space(pretend_volume(
            paths.downloads(),
            10_000,
            std::sync::Arc::new(0.into()),
        ))
        .with_reserve(Bytes(1_000));
    let (held, installed, loose) = (
        aref("runtime/sikarugir-11.0_1", 7),
        aref("renderer/dxvk-1.10.3", 8),
        aref("renderer/dxvk-1.10.1", 9),
    );
    keep_archive(&s, &held, 3_000, 1);
    keep_archive(&s, &installed, 3_000, 2);
    keep_archive(&s, &loose, 3_000, 3);
    install(&s, &installed);
    crate::space::set_pinned(paths.data(), BTreeSet::new());
    // An install of `held` holds its artifact (step 1 runs the preflight under that lock).
    let _job = s
        .lock_artifact(&held.id, Duration::from_secs(1), &never)
        .unwrap();
    assert!(matches!(
        s.preflight(Bytes(8_500)),
        Err(StoreError::NoSpace { .. })
    ));
    assert!(kept(&s, &held), "a job holds it");
    assert!(
        !kept(&s, &installed) && !kept(&s, &loose),
        "unpinned archives go, an installed build's too (its tree stays)"
    );
    // Another volume's shortfall is never paid with this volume's archives.
    let s2 = store(&t).with_free_space(|_| Ok(0)).with_reserve(Bytes(1));
    let other = UnixPath::new("/dev").unwrap();
    drop(_job);
    assert!(matches!(
        s2.preflight_at(&other, Bytes(1)),
        Err(StoreError::NoSpace { .. })
    ));
    assert!(kept(&s, &held), "nothing evicted for /dev");
}

/// An archive `import-local` adopted is a clone of its source (and a local snapshot can hold any
/// file's blocks): deleting it frees nothing. Eviction measures what the volume gained and stops
/// at the first archive that did not free at least half its size.
#[test]
fn preflight_stops_evicting_when_the_volume_gains_nothing() {
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path().join("data"));
    let s = Store::open(paths.clone())
        .unwrap()
        .with_free_space(|_| Ok(4_000))
        .with_reserve(Bytes(1_000));
    let (a, b, c) = (
        aref("renderer/dxmt-0.70", 12),
        aref("renderer/dxmt-0.60", 13),
        aref("runtime/old-1", 14),
    );
    keep_archive(&s, &a, 4_000, 1);
    keep_archive(&s, &b, 4_000, 2);
    keep_archive(&s, &c, 4_000, 3);
    crate::space::set_pinned(paths.data(), BTreeSet::new());
    match s.preflight(Bytes(10_000)) {
        Err(StoreError::NoSpace { available, .. }) => assert_eq!(available, Bytes(4_000)),
        other => panic!("{other:?}"),
    }
    assert!(!kept(&s, &a), "the oldest went");
    assert!(kept(&s, &b) && kept(&s, &c), "and nothing more for nothing");
    let log = s.with_db(|db| db.purge_log_recent(5)).unwrap();
    assert_eq!((log[0].what.as_str(), log[0].removed), ("evict", 1));
    assert_eq!(log[0].freed, Bytes::ZERO, "what the volume gained");
}

#[test]
fn purge_archives_drops_unpinned_and_stale_ones() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let now = crate::fsutil::unix_now();
    let day = 86_400;
    let (pinned_recent, pinned_stale, unpinned) = (
        aref("runtime/sikarugir-11.0_1", 8),
        aref("renderer/dxmt-0.80", 9),
        aref("renderer/dxmt-0.70", 10),
    );
    keep_archive(&s, &pinned_recent, 100, now - day);
    keep_archive(&s, &pinned_stale, 200, now - 31 * day);
    keep_archive(&s, &unpinned, 300, now);
    let pins: BTreeSet<Digest> = [pinned_recent.sha256, pinned_stale.sha256].into();
    let r = s.purge_archives(&pins, now - 30 * day).unwrap();
    assert_eq!((r.archives, r.freed), (2, Bytes(500)));
    assert!(kept(&s, &pinned_recent));
    assert!(!kept(&s, &pinned_stale) && !kept(&s, &unpinned));
    assert_eq!(s.with_db(|db| db.archive_uses()).unwrap().len(), 1);
}

#[test]
fn purge_archives_spares_one_a_job_holds() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let a = aref("renderer/dxmt-0.70", 11);
    keep_archive(&s, &a, 100, 1);
    let lock = s
        .lock_artifact(&a.id, Duration::from_secs(1), &never)
        .unwrap();
    let r = s.purge_archives(&BTreeSet::new(), i64::MAX).unwrap();
    assert_eq!(r.archives, 0);
    assert!(kept(&s, &a));
    drop(lock);
    assert_eq!(
        s.purge_archives(&BTreeSet::new(), i64::MAX)
            .unwrap()
            .archives,
        1
    );
    s.log_purge("archives", 1, Bytes(100));
    let log = s.with_db(|db| db.purge_log_recent(1)).unwrap();
    assert_eq!(log[0].what, "archives");
}

/// §5 "ENOSPC mid-job": the first `SQLITE_FULL` turns the root read-only for every store of it in
/// this process, it stays so while the volume is short of the reserve or SQLite takes no write,
/// and it turns writable again once both hold. `PRAGMA max_page_count` stands in for a full disk.
#[test]
fn enospc_sqlite_full_turns_read_only() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path().join("data"));
    let free = std::sync::Arc::new(AtomicU64::new(500));
    let f2 = free.clone();
    let s = Store::open(paths.clone())
        .unwrap()
        .with_free_space(move |_| Ok(f2.load(Ordering::SeqCst)))
        .with_reserve(Bytes(1_000))
        .with_read_only_recheck(Duration::ZERO);
    assert!(!s.read_only(), "a fresh root is writable");
    s.with_db(|db| {
        let pages: i64 = db
            .conn
            .pragma_query_value(None, "page_count", |r| r.get(0))?;
        db.conn.pragma_update(None, "max_page_count", pages)?;
        Ok(())
    })
    .unwrap();
    let kind = JobKind::VerifyAll;
    let mut full = None;
    for _ in 0..10_000 {
        match s.journal_begin(&kind, &"x".repeat(2_000), 1, None) {
            Ok(job) => s.journal_finish(job, &JobState::Cancelled).unwrap(),
            Err(e) => {
                full = Some(e);
                break;
            }
        }
    }
    let e = full.expect("the database filled up");
    assert!(e.is_disk_full(), "{e:?}");
    assert_eq!(
        wtm_model::CoreError::from(e).kind,
        wtm_model::ErrorKind::NoSpace
    );
    assert!(s.read_only());
    assert!(
        Store::read_only_root(paths.data()),
        "every store of the root sees it"
    );
    let other = Store::open(paths.clone())
        .unwrap()
        .with_read_only_recheck(Duration::from_secs(3_600));
    assert!(other.read_only());
    // Space back on the volume, but SQLite still takes no write: still read-only.
    free.store(1 << 40, Ordering::SeqCst);
    assert!(s.read_only());
    // SQLite has room again too: writable, and jobs journal again.
    s.with_db(|db| {
        db.conn.pragma_update(None, "max_page_count", 1_000_000)?;
        Ok(())
    })
    .unwrap();
    assert!(!s.read_only());
    assert!(!Store::read_only_root(paths.data()));
    assert!(!other.read_only());
    let job = s.journal_begin(&kind, "again", 1, None).unwrap();
    s.journal_finish(job, &JobState::Cancelled).unwrap();
}

#[test]
fn exclusions_cover_the_large_roots_once_and_never_the_prefixes() {
    let t = tempfile::tempdir().unwrap();
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<PathBuf>>::new()));
    let c2 = calls.clone();
    let s = store(&t).with_exclusion_tool(move |dirs| {
        c2.lock().unwrap().push(dirs.to_vec());
        Ok(())
    });
    let data = s.paths().data().to_path_buf();
    for d in [
        "artifacts",
        "downloads",
        "staging",
        "prefixes/g-1",
        "steam/library",
    ] {
        fs::create_dir_all(data.join(d)).unwrap();
    }
    s.apply_exclusions().unwrap();
    let first: Vec<PathBuf> = calls.lock().unwrap()[0].clone();
    let want: Vec<PathBuf> = ["steam/library", "artifacts", "downloads", "staging"]
        .iter()
        .map(|d| data.join(d))
        .collect();
    assert_eq!(first, want);
    for d in &want {
        assert!(d.join(NEVER_INDEX).is_file(), "{}", d.display());
    }
    assert!(!data.join("prefixes").join(NEVER_INDEX).exists());
    assert!(!data.join("prefixes/g-1").join(NEVER_INDEX).exists());
    // The Spotlight marker is no staging leftover, and the cleanup leaves it.
    assert_eq!(s.staging_entries().unwrap(), 0);
    assert_eq!(s.startup_cleanup().unwrap().kept, 0);
    assert!(data.join("staging").join(NEVER_INDEX).is_file());
    // Once done, a start-up runs nothing; a root made later is done at the next start.
    s.apply_exclusions().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    fs::create_dir_all(data.join("templates")).unwrap();
    s.apply_exclusions().unwrap();
    assert_eq!(calls.lock().unwrap()[1], [data.join("templates")]);
    // A failing tool records nothing, so the next start tries again.
    let t2 = tempfile::tempdir().unwrap();
    let failing = store(&t2).with_exclusion_tool(|_| {
        Err(StoreError::io(
            "/usr/bin/tmutil",
            std::io::Error::other("timed out"),
        ))
    });
    fs::create_dir_all(failing.paths().data().join("cache")).unwrap();
    assert!(failing.apply_exclusions().is_err());
    assert!(
        failing
            .with_db(|db| db.meta_get(EXCLUSIONS_KEY))
            .unwrap()
            .is_none()
    );
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|p| !p.starts_with(data.join("prefixes")))
    );
}

/// The real `tmutil addexclusion` sets the sticky backup exclusion (the xattr `tmutil
/// isexcluded` reads) on the large roots and not on `prefixes/`.
#[test]
fn exclusions_set_the_sticky_backup_exclusion_with_tmutil() {
    const XATTR: &str = "com.apple.metadata:com_apple_backup_excludeItem";
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let data = s.paths().data().to_path_buf();
    fs::create_dir_all(data.join("artifacts")).unwrap();
    fs::create_dir_all(data.join("prefixes")).unwrap();
    s.apply_exclusions().unwrap();
    let has = |p: &Path| {
        wtm_sys::spawn::run_tool(
            "/usr/bin/xattr",
            &["-p", XATTR, p.to_str().unwrap()],
            Duration::from_secs(10),
        )
        .is_ok()
    };
    assert!(has(&data.join("artifacts")));
    assert!(!has(&data.join("prefixes")));
}

fn requires() -> Requires {
    let mut m = Requires::new();
    m.insert(
        ArtifactId::new("runtime/sikarugir-11.0_1").unwrap(),
        vec![ArtifactId::new("runtime/gcenx-wine-devel-11.21").unwrap()],
    );
    m
}

fn write_meta(dir: &Path, runtime: &ArtifactRef, link: Option<&Path>) {
    fs::create_dir_all(dir).unwrap();
    let mut text = format!(
        "schema = 1\n[runtime]\nid = \"{}\"\nversion = \"1\"\nsha256 = \"{}\"\n",
        runtime.id, runtime.sha256
    );
    if let Some(l) = link {
        text.push_str(&format!(
            "[[overlay.links]]\nname = \"ddraw\"\narch = \"x86\"\ntarget = \"{}\"\n",
            l.display()
        ));
    }
    fs::write(dir.join("wintomac-prefix.toml"), text).unwrap();
}

#[test]
fn referents_block_uninstall_and_gc() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let sik = aref("runtime/sikarugir-11.0_1", 0x67);
    let gcenx = aref("runtime/gcenx-wine-devel-11.21", 0x99);
    let cnc = aref("renderer/cnc-ddraw-7.1.0.0", 0x0b);
    let old = aref("renderer/dxmt-0.80", 0x01);
    for r in [&sik, &gcenx, &cnc, &old] {
        install(&s, r);
    }
    // gcenx is required by the installed sikarugir.
    assert_eq!(
        s.referents(&gcenx, &requires()).unwrap(),
        [Referent::Requirer(sik.id.clone())]
    );
    assert!(s.referents(&sik, &requires()).unwrap().is_empty());
    // A template of sikarugir, a prefix that links cnc-ddraw's file.
    write_meta(&s.paths().templates().join("tmpl-67676767-r1"), &sik, None);
    let target = s.paths().artifact_dir(&cnc).join("data.txt");
    write_meta(
        &s.paths().prefixes().join("g-x-67676767"),
        &sik,
        Some(&target),
    );
    assert_eq!(
        s.referents(&sik, &requires()).unwrap(),
        [
            Referent::Prefix("g-x-67676767".into()),
            Referent::Template("tmpl-67676767-r1".into())
        ]
    );
    assert!(
        s.referents(&gcenx, &requires())
            .unwrap()
            .contains(&Referent::Prefix("g-x-67676767".into()))
    );
    assert_eq!(
        s.referents(&cnc, &requires()).unwrap(),
        [Referent::Prefix("g-x-67676767".into())]
    );
    s.add_ref(&old, RefKind::Export, "io.github.dsgallups.jmac.lib.x")
        .unwrap();
    assert_eq!(
        s.referents(&old, &requires()).unwrap(),
        [Referent::Recorded(
            RefKind::Export,
            "io.github.dsgallups.jmac.lib.x".into()
        )]
    );

    // Uninstall is refused while referenced, and the plan says why.
    let e = s.uninstall(&cnc, &requires(), &never).unwrap_err();
    assert!(matches!(e, StoreError::Referenced { .. }), "{e}");
    assert!(e.to_string().contains("prefix g-x-67676767"), "{e}");
    // GC keeps pinned and referenced builds.
    let pins: BTreeSet<_> = [&sik, &gcenx, &cnc]
        .iter()
        .map(|r| (r.id.clone(), r.sha256))
        .collect();
    assert!(s.gc(&pins, &requires()).unwrap().removed.is_empty());
    s.remove_ref(&old, RefKind::Export, "io.github.dsgallups.jmac.lib.x")
        .unwrap();
    // A kept archive of `old` and an orphan .part of an unknown digest.
    fsutil::ensure_dir(&s.paths().downloads()).unwrap();
    fs::write(s.paths().download_archive(&old.sha256.to_hex()), b"archive").unwrap();
    fs::write(
        s.paths().download_part(&Digest([0x42; 32]).to_hex()),
        b"part",
    )
    .unwrap();
    fs::write(s.paths().download_archive(&cnc.sha256.to_hex()), b"kept").unwrap();
    let g = s.gc(&pins, &requires()).unwrap();
    assert_eq!(g.removed, std::slice::from_ref(&old));
    assert_eq!(g.archives, 1);
    assert!(!s.paths().artifact_dir(&old).exists());
    assert!(
        !s.paths()
            .download_part(&Digest([0x42; 32]).to_hex())
            .exists()
    );
    assert!(
        s.paths().download_archive(&cnc.sha256.to_hex()).exists(),
        "pinned archive kept"
    );

    // Once the prefix is gone, cnc-ddraw uninstalls, archive included.
    fs::remove_dir_all(s.paths().prefixes().join("g-x-67676767")).unwrap();
    let plan = s.uninstall_plan(&cnc, &requires()).unwrap();
    assert!(plan.referents.is_empty());
    assert_eq!(plan.archive.as_ref().map(|a| a.1), Some(Bytes(4)));
    let rm = s.uninstall(&cnc, &requires(), &never).unwrap();
    assert_eq!((rm.removed.len(), rm.archives), (1, 1));
    assert!(rm.freed.0 > 4);
    assert!(!s.paths().artifact_dir(&cnc).exists());
    assert!(!s.paths().download_archive(&cnc.sha256.to_hex()).exists());
    assert!(matches!(
        s.uninstall(&cnc, &requires(), &never),
        Err(StoreError::NotInstalled(_))
    ));
}

#[test]
fn journal_rows_of_dead_jobs_become_interrupted() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let k = JobKind::InstallArtifact(ArtifactId::new("component/tool-1").unwrap());
    let live = s
        .journal_begin(&k, "Install tool", 8, Some(Bytes(1)))
        .unwrap();
    s.journal_step_done(&live, 1, "reserve").unwrap();
    let dead = s.journal_begin(&k, "Install tool", 8, None).unwrap();
    let dead_id = dead.id;
    // A crash: the process (here: the guard) goes away without finishing the row.
    drop(dead);
    assert_eq!(
        s.recover_jobs().unwrap(),
        [dead_id],
        "the live job is left alone"
    );
    assert!(matches!(
        s.journal_row(dead_id).unwrap().unwrap().state,
        JobState::Interrupted { error: None }
    ));
    assert!(s.recover_jobs().unwrap().is_empty(), "already interrupted");
    let live_id = live.id;
    s.journal_finish(live, &JobState::Succeeded).unwrap();
    assert_eq!(
        s.journal_row(live_id).unwrap().unwrap().state,
        JobState::Succeeded
    );
    assert!(!s.locks().path(&format!("job-{}", live_id.0)).exists());
    assert_eq!(
        s.startup_cleanup().unwrap().interrupted,
        Vec::<JobId>::new()
    );
}

#[test]
fn a_staging_dir_being_created_is_never_cleaned_up() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    // Another process is between creating its staging directory and locking it: it holds the
    // shared `staging` lock for that moment.
    let creating = s
        .locks()
        .try_acquire(STAGING_RESOURCE, LockMode::Shared)
        .unwrap()
        .unwrap();
    let half = s.paths().staging().join("01JHALFCREATED000000000000");
    fs::create_dir_all(half.join("tree")).unwrap();
    std::thread::scope(|sc| {
        let cleanup = sc.spawn(|| store(&t).startup_cleanup());
        std::thread::sleep(Duration::from_millis(300));
        assert!(half.exists(), "the cleanup waits for the creator");
        // The creator locks its directory, then lets the staging lock go.
        let lock = File::create(half.join(".lock")).unwrap();
        lock.try_lock().unwrap();
        drop(creating);
        let rep = cleanup.join().unwrap().unwrap();
        assert_eq!(rep.staging, 0, "{rep:?}");
        assert!(half.exists());
        drop(lock);
    });
    // Once nobody holds it, it is a leftover like any other.
    assert_eq!(s.startup_cleanup().unwrap().staging, 1);
    assert!(!half.exists());
    // staging_dir itself works while another creator holds the shared lock.
    let _other = s
        .locks()
        .try_acquire(STAGING_RESOURCE, LockMode::Shared)
        .unwrap()
        .unwrap();
    s.staging_dir().unwrap().discard().unwrap();
}

#[test]
fn recovery_never_overwrites_a_job_that_finished_meanwhile() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let k = JobKind::InstallArtifact(ArtifactId::new("component/tool-1").unwrap());
    let job = s.journal_begin(&k, "Install tool", 8, None).unwrap();
    let id = job.id;
    // Recovery read the row while it was running ...
    let rows = s.with_db(|db| db.jobs_unfinished()).unwrap();
    assert_eq!(rows.len(), 1);
    // ... then the job (in another process) recorded success and dropped its lock ...
    s.journal_finish(job, &JobState::Succeeded).unwrap();
    // ... and recovery's write for that row changes nothing.
    assert!(!s.with_db(|db| db.job_interrupt_unfinished(id)).unwrap());
    assert_eq!(
        s.journal_row(id).unwrap().unwrap().state,
        JobState::Succeeded
    );
    // A row that is still running is interrupted.
    let dead = s.journal_begin(&k, "Install tool", 8, None).unwrap();
    let dead_id = dead.id;
    drop(dead);
    assert!(
        s.with_db(|db| db.job_interrupt_unfinished(dead_id))
            .unwrap()
    );
    assert!(
        !s.with_db(|db| db.job_interrupt_unfinished(dead_id))
            .unwrap()
    );
}

#[test]
fn the_index_is_rebuilt_from_receipts() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let a = aref("component/tool-1", 1);
    let b = aref("renderer/dxmt-0.80", 2);
    install(&s, &a);
    install(&s, &b);
    fs::set_permissions(
        s.paths().artifact_dir(&b).join("data.txt"),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    s.verify(&b, &never).unwrap();
    // Lose the index entirely: a fresh state.sqlite.
    drop(s);
    fs::remove_file(t.path().join("data/state.sqlite")).unwrap();
    let s = store(&t);
    assert_eq!(s.reindex_artifacts().unwrap(), 2);
    let states: Vec<_> = s
        .installed()
        .unwrap()
        .into_iter()
        .map(|i| i.state)
        .collect();
    assert_eq!(states, [IndexState::Installed, IndexState::Installed]);
    assert_eq!(s.with_db(|db| db.artifact_rows()).unwrap().len(), 2);
}

#[test]
fn experimental_toggle_persists() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    assert!(!s.experimental().unwrap());
    s.set_experimental(true).unwrap();
    drop(s);
    assert!(store(&t).experimental().unwrap());
}

#[test]
fn dir_names_map_back_to_ids_and_ulids_sort() {
    assert_eq!(
        id_of_dir(ArtifactKind::Runtime, "sikarugir-11.0_1-67e29fb3")
            .unwrap()
            .as_str(),
        "runtime/sikarugir-11.0_1"
    );
    assert!(id_of_dir(ArtifactKind::Imported, "d3dmetal").is_none());
    assert!(id_of_dir(ArtifactKind::Runtime, "x-67E29FB3").is_none());
    let a = ulid();
    std::thread::sleep(Duration::from_millis(2));
    let b = ulid();
    assert_eq!(a.len(), 26);
    assert!(a < b, "{a} {b}");
    assert!(
        a.bytes()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
    );
}

/// A step report that lands after the job's final state changes nothing, and a row is resumed
/// once: from `interrupted`, with its liveness lock taken again.
#[test]
fn journal_reports_after_the_end_are_ignored_and_a_row_reopens_once() {
    let t = tempfile::tempdir().unwrap();
    let s = store(&t);
    let kind = JobKind::Onboard;
    let job = s.journal_begin(&kind, "x", 0, None).unwrap();
    let id = job.id;
    let running = JobState::Running {
        step: 2,
        of: 3,
        progress: wtm_model::Progress {
            done: wtm_model::Count(0),
            total: None,
            unit: wtm_model::ProgressUnit::Items,
            phase: String::new(),
        },
    };
    s.journal_running(id, &running).unwrap();
    let row = s.journal_row(id).unwrap().unwrap();
    assert_eq!((row.step, row.steps), (2, 3));
    s.journal_finish(job, &JobState::Interrupted { error: None })
        .unwrap();
    s.journal_running(id, &running).unwrap();
    assert!(matches!(
        s.journal_row(id).unwrap().unwrap().state,
        JobState::Interrupted { .. }
    ));
    assert_eq!(s.journal_interrupted().unwrap().len(), 1);

    let job = s.journal_reopen(id).unwrap();
    assert_eq!(s.journal_row(id).unwrap().unwrap().state, JobState::Queued);
    assert!(s.journal_interrupted().unwrap().is_empty());
    assert!(s.journal_reopen(id).is_err(), "a live process holds it");
    s.journal_finish(job, &JobState::Succeeded).unwrap();
    assert!(s.journal_reopen(id).is_err(), "not interrupted");
}
