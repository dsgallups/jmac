use super::*;
use crate::wiring::{DataRoot, Seams};
use std::fs;
use std::sync::Arc;
use wtm_model::{CancellationToken, ErrorKind, JobKindTag};

/// Services over a new data root, and an "external" place beside it.
struct World {
    _t: tempfile::TempDir,
    s: Services,
    ext: PathBuf,
}

fn world() -> World {
    let t = tempfile::tempdir().unwrap();
    let real = fs::canonicalize(t.path()).unwrap();
    let data = real.join("data");
    let ext = real.join("Volumes");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&ext).unwrap();
    let mut s = Services::for_tests(Seams::new());
    s.root = DataRoot::custom(data);
    World { _t: t, s, ext }
}

fn write(p: &Path, bytes: usize) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, vec![0u8; bytes]).unwrap();
}

#[test]
fn library_letters_are_the_steam_prefixes() {
    assert_eq!(libraries::LETTERS, wtm_prefix::drives::LIBRARY_LETTERS);
}

#[tokio::test]
async fn library_folder_service_adds_lists_and_removes() {
    let w = world();
    let list = library_folders_list(&w.s).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, LibraryFolder::DEFAULT_ID);
    assert!(list[0].connected);
    assert!(
        !w.s.root.data.join("steam").exists(),
        "listing creates nothing"
    );

    let games = w.ext.join("Games");
    fs::create_dir_all(&games).unwrap();
    let f = library_folder_add(&w.s, games.display().to_string())
        .await
        .unwrap();
    assert_eq!(f.id, "lf-2");
    assert_eq!(f.drive.as_char(), 't');
    assert_eq!(f.path, PathRef("library-folder:lf-2".into()));
    assert!(f.connected && f.free.is_some());
    assert_eq!(f.apps, 0);
    write(
        &games.join("SteamLibrary/steamapps/appmanifest_356670.acf"),
        10,
    );
    let list = library_folders_list(&w.s).await.unwrap();
    assert_eq!(list[1].apps, 1, "an installed app is counted");
    assert_eq!(
        reveal_path(&w.s, "library-folder:lf-2").unwrap(),
        Some(games.join("SteamLibrary"))
    );
    assert_eq!(reveal_path(&w.s, "library-folder:lf-9").unwrap(), None);
    assert_eq!(reveal_path(&w.s, "logs").unwrap(), None);
    assert_eq!(
        reveal_path(&w.s, "volume:/").unwrap(),
        Some(PathBuf::from("/"))
    );
    assert_eq!(
        reveal_path(&w.s, "volume:/usr").unwrap(),
        None,
        "not a mount point"
    );

    let e = library_folder_add(&w.s, "Games".into()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let e = library_folder_add(&w.s, games.display().to_string())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    let e = library_folder_remove(&w.s, LibraryFolder::DEFAULT_ID.into())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict);
    let e = library_folder_remove(&w.s, "lf-2".into())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "installed apps: {e:?}");
    // The app labels folders by their location only: the id is in `detail`, not the message.
    assert_eq!(
        e.message,
        "This library folder still has 1 installed game. Uninstall it first."
    );
    assert_eq!(e.detail.as_deref(), Some("library folder lf-2"));
    let e = library_folder_remove(&w.s, "lf-7".into())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    assert!(!e.message.contains("lf-7"), "{e:?}");
    assert_eq!(e.detail.as_deref(), Some("library folder lf-7"));
    fs::remove_file(games.join("SteamLibrary/steamapps/appmanifest_356670.acf")).unwrap();
    library_folder_remove(&w.s, "lf-2".into()).await.unwrap();
    assert_eq!(library_folders_list(&w.s).await.unwrap().len(), 1);
}

#[tokio::test]
async fn library_folder_disconnected_shows_no_free_space() {
    let w = world();
    let games = w.ext.join("Ext");
    fs::create_dir_all(&games).unwrap();
    library_folder_add(&w.s, games.display().to_string())
        .await
        .unwrap();
    assert!(w.s.jobs.notices().is_empty());
    fs::rename(&games, w.ext.join("Ext-detached")).unwrap();
    let list = library_folders_list(&w.s).await.unwrap();
    assert!(!list[1].connected);
    assert_eq!((list[1].apps, list[1].free), (0, None));
    let notices = w.s.jobs.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].code, wtm_model::NoticeCode::DriveNotConnected);
    assert!(
        notices[0].message.contains("lf-2"),
        "{}",
        notices[0].message
    );
    let report = storage_report(&w.s).await.unwrap();
    assert!(
        report
            .volumes
            .iter()
            .all(|v| !v.folders.iter().any(|f| f == "lf-2")),
        "a disconnected folder has no volume: {:?}",
        report.volumes
    );
    assert_eq!(report.volumes[0].folders, [LibraryFolder::DEFAULT_ID]);
}

/// A session record `n` in a prefix of `role` that maps `d:` to `d` (when given), owned by
/// pid 1 (not live) until [`live_session`] journals it as this process's.
fn session(
    w: &World,
    n: u32,
    role: wtm_model::PrefixRole,
    d: Option<PathBuf>,
) -> wtm_supervisor::journal::SessionRecord {
    use wtm_model::{DriveLetter, DriveMap, DrivePolicy, SyncMode};
    use wtm_testkit::fixtures;
    let rt = fixtures::sikarugir(&w.s.root.data);
    let id = wtm_model::PrefixId::scratch("t", &rt.spec.artifact.sha8()).unwrap();
    let dir = w.s.root.data.join("prefixes").join(id.as_str());
    let mut meta = fixtures::prefix_meta(id.clone(), role, &rt, SyncMode::Msync);
    meta.drives = DrivePolicy::Scoped {
        map: d
            .map(|t| DriveMap {
                letter: DriveLetter::D,
                target: fixtures::path(t),
            })
            .into_iter()
            .collect(),
    };
    wtm_supervisor::journal::SessionRecord {
        schema: wtm_supervisor::journal::SessionRecord::SCHEMA,
        id: wtm_model::SessionId::new(format!("01JC{n:022}")).unwrap(),
        state: wtm_model::SessionState::Starting,
        kind: wtm_model::SessionKind::Game,
        game: None,
        title: "Spooky's".into(),
        exe: "C:\\t.exe".into(),
        prefix: id.clone(),
        renderer: None,
        launch_model: wtm_model::LaunchModel::Plain,
        log: fixtures::path(dir.join("wine.log")),
        dir: fixtures::path(&dir),
        leader: None,
        pgid: None,
        wineserver: None,
        owner: wtm_supervisor::journal::Owner {
            pid: 1,
            start_time: 2,
        },
        plan_inputs_hash: wtm_model::Digest([3; 32]),
        started_at_us: 1,
        spawned_at_us: None,
        first_window_at_us: None,
        ended_at_us: None,
        installed_prefix: wtm_model::InstalledPrefix::at(meta, fixtures::path(&dir)),
        runtime: rt.clone(),
        outcome: None,
    }
}

/// A live GUI session `n` in the data root's journal, owned by this process (what C9 counts).
fn live_session(w: &World, n: u32) -> wtm_model::SessionId {
    use wtm_supervisor::journal::SessionJournal as _;
    let mut r = session(w, n, wtm_model::PrefixRole::Scratch, None);
    r.owner = wtm_supervisor::journal::Owner::current();
    wtm_supervisor::journal::FileJournal::at_data_root(&w.s.root.data)
        .put(&r)
        .unwrap();
    r.id
}

/// The session `id` is gone from the journal (as a launch that fails after `Starting` leaves it).
fn end_session(w: &World, id: &wtm_model::SessionId) {
    use wtm_supervisor::journal::SessionJournal as _;
    wtm_supervisor::journal::FileJournal::at_data_root(&w.s.root.data)
        .remove(id)
        .unwrap();
}

/// A live session uses a folder when it runs in the Steam prefix (every folder is mapped there),
/// or when its prefix maps a drive inside the folder (a DRM-free title's `d:`).
#[test]
fn library_folder_in_use_by_a_session() {
    use wtm_model::PrefixRole;
    use wtm_testkit::fixtures;
    let w = world();
    let root = w.ext.join("Games");
    fs::create_dir_all(&root).unwrap();
    let folder = libraries::add(&paths(&w.s), &fixtures::path(&root)).unwrap();
    let record = |role: PrefixRole, d: Option<PathBuf>| session(&w, 1, role, d);
    let install = root.join("SteamLibrary/steamapps/common/Spooky");
    assert!(uses(&record(PrefixRole::Scratch, Some(install)), &folder));
    assert!(!uses(
        &record(PrefixRole::Scratch, Some(w.ext.join("Other"))),
        &folder
    ));
    assert!(!uses(&record(PrefixRole::Scratch, None), &folder));
    assert!(uses(
        &record(PrefixRole::SteamClient { account: None }, None),
        &folder
    ));
}

/// Removing a folder a running game uses is refused in words that name no folder id (the app
/// labels folders only by their location); the id is in `detail`.
#[tokio::test]
async fn library_folder_remove_is_refused_while_a_running_game_uses_it() {
    use wtm_supervisor::journal::SessionJournal as _;
    let w = world();
    let root = w.ext.join("Games");
    fs::create_dir_all(&root).unwrap();
    library_folder_add(&w.s, root.display().to_string())
        .await
        .unwrap();
    let mut r = session(
        &w,
        1,
        wtm_model::PrefixRole::SteamClient { account: None },
        None,
    );
    r.owner = wtm_supervisor::journal::Owner::current();
    wtm_supervisor::journal::FileJournal::at_data_root(&w.s.root.data)
        .put(&r)
        .unwrap();
    let e = library_folder_remove(&w.s, "lf-2".into())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert_eq!(
        e.message,
        "Spooky's is running and uses this library folder. Quit it first."
    );
    assert_eq!(e.detail.as_deref(), Some("library folder lf-2"));
    end_session(&w, &r.id);
    library_folder_remove(&w.s, "lf-2".into()).await.unwrap();
}

#[tokio::test]
async fn storage_report_measures_the_roots_and_the_volumes() {
    let w = world();
    let data = w.s.root.data.clone();
    let p = paths(&w.s);
    write(&data.join("artifacts/runtimes/x-12345678/bin/wine"), 1_000);
    write(&p.download_archive(&"a".repeat(64)), 300);
    write(&p.download_part(&"b".repeat(64)), 70);
    write(&data.join("cache/art/by-hash/x.png"), 40);
    write(&data.join("logs/sessions/g/1/wine.log"), 5);
    let r = storage_report(&w.s).await.unwrap();
    assert_eq!(r.reserve, wtm_store::store::RESERVE);
    assert!(r.free.0 > 0);
    assert_eq!(r.artifacts, Bytes(1_000));
    assert_eq!(r.archives, Bytes(300), "kept archives only, not a .part");
    assert_eq!((r.caches, r.logs), (Bytes(40), Bytes(5)));
    assert!(r.games.is_empty());
    assert_eq!(r.volumes.len(), 1);
    assert!(r.volumes[0].data_root);
    assert!(
        r.volumes[0].mount.0.starts_with("volume:/"),
        "{:?}",
        r.volumes[0].mount
    );
    assert!(r.volumes[0].total.0 >= r.volumes[0].free.0);
    assert!(!p.state_db().exists(), "a report creates no store");

    // With a store, complete walks are cached and a cut-short walk shows the last full figure.
    let store = Store::open(p.clone()).unwrap();
    let m = Meter {
        store: Some(&store),
        deadline: Instant::now() + Duration::from_secs(60),
        writes: true,
    };
    assert_eq!(m.du("artifacts", &p.artifacts(), &[]), Bytes(1_000));
    let late = Meter {
        store: Some(&store),
        deadline: Instant::now(),
        writes: true,
    };
    assert_eq!(late.record("artifacts", 10, 1, false), Bytes(1_000));
    // Read-only (or nearly full): a complete figure is shown but not recorded.
    let quiet = Meter {
        store: Some(&store),
        deadline: Instant::now() + Duration::from_secs(60),
        writes: false,
    };
    assert_eq!(quiet.record("caches", 7, 1, true), Bytes(7));
    assert!(store.with_db(|db| db.size_get("caches")).unwrap().is_none());
    assert_eq!(
        store
            .with_db(|db| db.size_get("artifacts"))
            .unwrap()
            .unwrap()
            .bytes,
        Bytes(1_000)
    );
}

/// A minimal x64 PE image whose `.rdata` names `dlls` (as the library service's tests build one):
/// what an installed title needs for the library to find its entry.
fn pe(dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&0x8664u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0x6000_0000u32.to_le_bytes());
    b.extend_from_slice(&[0u8; 8]);
    b.extend_from_slice(&240u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 2]);
    b.extend_from_slice(&[0u8; 240]);
    for d in dlls {
        b.push(0);
        b.extend_from_slice(d.as_bytes());
    }
    b.push(0);
    b
}

/// An app manifest in `steamapps` (`state_flags` 4: fully installed).
fn steam_acf(steamapps: &Path, appid: u32, name: &str, installdir: &str, state_flags: u32) {
    wtm_steam::acf::AppManifest {
        appid,
        name: name.into(),
        state_flags,
        installdir: installdir.into(),
        last_updated: 1_793_000_000,
        size_on_disk: 1,
        buildid: 1_234,
        last_owner: "0".into(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".into(),
    }
    .write_to(steamapps)
    .unwrap();
}

/// Per-game rows: a Steam title's files are its install folder from its app manifest, whether it
/// launches into the Steam prefix (a Steamworks title, which the launch-drive seam refuses) or
/// not, on the default library folder or an added one. A folder whose drive is gone raises
/// `DriveNotConnected`.
#[tokio::test]
async fn storage_report_measures_each_steam_titles_files() {
    let w = world();
    let data = w.s.root.data.clone();
    let steamapps = wtm_model::default_steamapps(&data);
    let shelter = steamapps.join("common/Fallout Shelter");
    let exe = pe(&["d3d11.dll"]);
    write(
        &shelter.join("FalloutShelter_Data/Plugins/x86_64/steam_api64.dll"),
        24,
    );
    fs::write(shelter.join("FalloutShelter.exe"), &exe).unwrap();
    steam_acf(&steamapps, 588_430, "Fallout Shelter", "Fallout Shelter", 4);
    let ext = w.ext.join("Games");
    fs::create_dir_all(&ext).unwrap();
    library_folder_add(&w.s, ext.display().to_string())
        .await
        .unwrap();
    let ext_apps = ext.join("SteamLibrary/steamapps");
    let red = ext_apps.join("common/Red Eclipse 2/bin/redeclipse.exe");
    write(&red, 0);
    fs::write(&red, pe(&["opengl32.dll"])).unwrap();
    steam_acf(&ext_apps, 967_460, "Red Eclipse 2", "Red Eclipse 2", 4);
    let files = |r: &StorageReport, appid: u32| {
        r.games
            .iter()
            .find(|g| g.game == GameId::steam(appid))
            .map(|g| g.files)
    };
    // The Steamworks title is routed into the Steam prefix: the launch-drive seam refuses it.
    let routed =
        super::super::library::launch_drive_root(&w.s, &PlanTarget::Game(GameId::steam(588_430)))
            .await
            .unwrap_err();
    assert_eq!(routed.kind, ErrorKind::Unsupported, "{routed:?}");
    let r = storage_report(&w.s).await.unwrap();
    let len = |dlls: &[&str]| Bytes(pe(dlls).len() as u64);
    assert_eq!(
        files(&r, 588_430),
        Some(Bytes(len(&["d3d11.dll"]).0 + 24)),
        "{:?}",
        r.games
    );
    assert_eq!(
        files(&r, 967_460),
        Some(len(&["opengl32.dll"])),
        "{:?}",
        r.games
    );
    assert!(w.s.jobs.notices().is_empty());
    // The folder's drive is gone: its title is not installed here, and the notice is raised.
    fs::rename(&ext, w.ext.join("Games-detached")).unwrap();
    let r = storage_report(&w.s).await.unwrap();
    assert_eq!(files(&r, 967_460), None);
    let notices = w.s.jobs.notices();
    assert!(
        notices
            .iter()
            .any(|n| n.code == wtm_model::NoticeCode::DriveNotConnected
                && n.message.contains("lf-2")),
        "{notices:?}"
    );
}

#[test]
fn steam_files_need_an_installed_manifest_and_a_plain_installdir() {
    let w = world();
    let p = paths(&w.s);
    let folders = libraries::load(&p).unwrap().folders;
    let steamapps = wtm_model::default_steamapps(&w.s.root.data);
    write(&steamapps.join("common/G/g.exe"), 1);
    steam_acf(&steamapps, 10, "G", "G", 4);
    assert_eq!(steam_files(&folders, 10), Some(steamapps.join("common/G")));
    steam_acf(&steamapps, 11, "Half", "G", 2);
    assert_eq!(steam_files(&folders, 11), None, "not fully installed");
    steam_acf(&steamapps, 12, "Up", "..", 4);
    assert_eq!(
        steam_files(&folders, 12),
        None,
        "installdir names no parent"
    );
    assert_eq!(steam_files(&folders, 13), None, "no manifest");
}

#[test]
fn snapshot_divergence_counts_what_the_live_prefix_does_not_share() {
    let t = tempfile::tempdir().unwrap();
    let prefix = t.path().join("g-1");
    write(&prefix.join("pfx/drive_c/same.bin"), 100);
    write(&prefix.join("pfx/drive_c/changed.bin"), 100);
    let snap = prefix.join(".snapshots/20261109T120000Z/pfx/drive_c");
    fs::create_dir_all(&snap).unwrap();
    // A clone keeps the size and mtime of an unchanged file.
    for f in ["same.bin", "changed.bin"] {
        wtm_sys::clonefile::clone_or_copy(&prefix.join("pfx/drive_c").join(f), &snap.join(f))
            .unwrap();
    }
    write(&snap.join("gone.bin"), 30);
    write(&prefix.join("pfx/drive_c/changed.bin"), 101);
    let m = Meter {
        store: None,
        deadline: Instant::now() + Duration::from_secs(60),
        writes: false,
    };
    assert_eq!(m.divergence("x", &prefix), Bytes(130));
    assert_eq!(m.divergence("x", &t.path().join("none")), Bytes::ZERO);
}

/// `dir`'s modification time, an hour ago (an ended session's dir is not fresh).
fn age(dir: &Path) {
    let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3_600);
    fs::File::open(dir).unwrap().set_modified(hour_ago).unwrap();
}

#[test]
fn purge_logs_keeps_live_sessions_and_the_current_log() {
    let t = tempfile::tempdir().unwrap();
    let logs = t.path().join("logs");
    for (dir, bytes) in [
        ("sessions/steam-630/20261101T000000Z", 10),
        ("sessions/steam-630/20261109T000000Z", 20),
        ("sessions/hello/20261102T000000Z", 30),
    ] {
        write(&logs.join(dir).join("wine.log"), bytes);
        age(&logs.join(dir));
    }
    // A session dir made a moment ago may be a launch the journal does not show yet.
    write(
        &logs.join("sessions/steam-630/20261109T235959Z/wine.log"),
        8,
    );
    write(&logs.join("crash/1.log"), 4);
    write(&logs.join("app.log"), 5);
    write(&logs.join("app.log.1"), 6);
    write(&logs.join("app.log.old"), 7);
    let live = Live {
        dirs: vec![logs.join("sessions/steam-630/20261109T000000Z")],
        prefixes: BTreeSet::new(),
    };
    let (removed, freed) = purge_logs(&logs, &live).unwrap();
    assert_eq!((removed, freed), (4, Bytes(10 + 30 + 4 + 6)));
    assert!(
        logs.join("sessions/steam-630/20261109T000000Z/wine.log")
            .is_file()
    );
    assert!(
        logs.join("sessions/steam-630/20261109T235959Z/wine.log")
            .is_file(),
        "a fresh dir stays"
    );
    assert!(
        !logs.join("sessions/hello").exists(),
        "an emptied game folder goes"
    );
    assert!(logs.join("app.log").is_file() && logs.join("app.log.old").is_file());
    assert_eq!(purge_logs(&t.path().join("none"), &live).unwrap().0, 0);
}

/// The caches purge keeps the pinned winetricks payloads; everything else in `cache/` goes.
#[tokio::test]
async fn purge_caches_keep_the_pinned_winetricks_payloads() {
    let w = world();
    let cache = paths(&w.s).cache();
    write(&cache.join("art/by-hash/a.png"), 10);
    write(&cache.join("gstreamer/r/registry.x86_64.bin"), 20);
    write(&cache.join("update-check.json"), 3);
    write(&cache.join("winetricks/vcrun2022/vc_redist.x64.exe"), 30);
    write(&cache.join(wtm_store::store::NEVER_INDEX), 0);
    let (removed, freed) = purge_one(&paths(&w.s), &w.s.root.logs, PurgeTarget::Caches).unwrap();
    assert_eq!((removed, freed), (3, Bytes(33)));
    assert!(
        cache
            .join("winetricks/vcrun2022/vc_redist.x64.exe")
            .is_file()
    );
    assert!(cache.join(wtm_store::store::NEVER_INDEX).is_file());
}

/// The live sessions are read when a category runs, not when the purge was submitted: a game
/// started since keeps its session dir.
#[tokio::test]
async fn purge_logs_reads_the_live_sessions_when_it_runs() {
    let w = world();
    let moved = w.s.root.logs.join("sessions/spooky/20261109T120000Z");
    write(&moved.join("wine.log"), 5);
    age(&moved);
    let mut r = session(&w, 7, wtm_model::PrefixRole::Scratch, None);
    r.dir = wtm_testkit::fixtures::path(&moved);
    r.owner = wtm_supervisor::journal::Owner::current();
    {
        use wtm_supervisor::journal::SessionJournal as _;
        wtm_supervisor::journal::FileJournal::at_data_root(&w.s.root.data)
            .put(&r)
            .unwrap();
    }
    let (removed, _) = purge_one(&paths(&w.s), &w.s.root.logs, PurgeTarget::Logs).unwrap();
    assert_eq!(removed, 0);
    assert!(
        moved.join("wine.log").is_file(),
        "a live session's dir stays"
    );
    end_session(&w, &r.id);
    let (removed, _) = purge_one(&paths(&w.s), &w.s.root.logs, PurgeTarget::Logs).unwrap();
    assert_eq!(removed, 1, "once it ended, it goes");
}

#[tokio::test]
async fn storage_purge_runs_as_a_job_and_logs_each_category() {
    let w = world();
    let p = paths(&w.s);
    let store = Store::open(p.clone()).unwrap();
    write(&w.s.root.data.join("cache/art/x.png"), 40);
    write(&w.s.root.logs.join("crash/1.log"), 4);
    let e = storage_purge(&w.s, PurgeSpecDto { targets: vec![] })
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let job = storage_purge(
        &w.s,
        PurgeSpecDto {
            targets: vec![
                PurgeTargetDto::Logs,
                PurgeTargetDto::Caches,
                PurgeTargetDto::Logs,
                PurgeTargetDto::Archives,
            ],
        },
    )
    .await
    .unwrap()
    .job;
    let done = w.s.jobs.wait(job).await.unwrap();
    assert_eq!(done.kind, JobKindTag::StoragePurge);
    let JobResult::Removal(r) = done.result else {
        panic!("{:?}", done.result)
    };
    assert_eq!((r.removed, r.freed), (2, Bytes(44)));
    let log = store.with_db(|db| db.purge_log_recent(10)).unwrap();
    let mut whats: Vec<&str> = log.iter().map(|r| r.what.as_str()).collect();
    whats.sort_unstable();
    assert_eq!(whats, ["archives", "caches", "logs"], "each category once");
}

/// Purging snapshots skips a prefix a live session uses, and otherwise removes every snapshot
/// but `last-good` (C14, `wtm_prefix::snapshot::remove`, filled by WP-4.7).
#[tokio::test]
async fn purge_snapshots_keeps_last_good_and_skips_live_prefixes() {
    use wtm_model::{PrefixRole, SyncMode};
    use wtm_testkit::fixtures;
    let w = world();
    let p = paths(&w.s);
    let rt = fixtures::sikarugir(&w.s.root.data);
    let id = wtm_model::PrefixId::scratch("t", &rt.spec.artifact.sha8()).unwrap();
    let meta = fixtures::prefix_meta(id.clone(), PrefixRole::Scratch, &rt, SyncMode::Msync);
    let dir = p.prefix_dir(&id);
    fs::create_dir_all(dir.join("pfx")).unwrap();
    wtm_prefix::layout::write_meta_at(&dir, &meta).unwrap();
    let snap = dir.join(".snapshots/20261109T120000Z");
    fs::create_dir_all(snap.join("pfx")).unwrap();
    wtm_prefix::layout::write_meta_at(&snap, &meta).unwrap();
    let live = Live {
        dirs: Vec::new(),
        prefixes: [id.to_string()].into(),
    };
    let last_good = dir.join(".snapshots").join(wtm_prefix::snapshot::LAST_GOOD);
    fs::create_dir_all(last_good.join("pfx")).unwrap();
    wtm_prefix::layout::write_meta_at(&last_good, &meta).unwrap();
    assert_eq!(purge_snapshots(&p, &live).unwrap(), (0, Bytes::ZERO));
    assert!(snap.is_dir(), "a live prefix keeps its snapshots");
    let (removed, _) = purge_snapshots(&p, &Live::default()).unwrap();
    assert_eq!(removed, 1);
    assert!(!snap.exists(), "the dated snapshot is purged");
    assert!(last_good.is_dir(), "last-good stays");
    assert_eq!(
        purge_snapshots(&p, &Live::default()).unwrap(),
        (0, Bytes::ZERO)
    );
}

/// A download job whose body waits for its cancel, then takes `stop` to stop; `runs` counts
/// how often its body started.
fn download(w: &World, runs: &Arc<std::sync::atomic::AtomicU32>, stop: Duration) -> JobId {
    let runs = runs.clone();
    w.s.jobs.start(
        &JobKind::InstallArtifact(wtm_model::ArtifactId::new("renderer/dxmt-0.80").unwrap()),
        "Installing",
        move |cx: JobCx| {
            let runs = runs.clone();
            async move {
                runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let token: CancellationToken = cx.cancel.clone();
                token.cancelled().await;
                tokio::time::sleep(stop).await;
                Err::<JobResult, _>(CoreError::cancelled())
            }
        },
    )
}

/// A download job like [`download`]'s whose body, once cancelled, stops only when the test adds
/// a permit to `stop`: how long a cancel or a pause takes to settle is the test's to decide.
fn download_stopping_when_told(
    w: &World,
    runs: &Arc<std::sync::atomic::AtomicU32>,
    stop: &Arc<tokio::sync::Semaphore>,
) -> JobId {
    let (runs, stop) = (runs.clone(), stop.clone());
    w.s.jobs.start(
        &JobKind::InstallArtifact(wtm_model::ArtifactId::new("renderer/dxmt-0.80").unwrap()),
        "Installing",
        move |cx: JobCx| {
            let (runs, stop) = (runs.clone(), stop.clone());
            async move {
                runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                cx.cancel.cancelled().await;
                if let Ok(permit) = stop.acquire().await {
                    permit.forget();
                }
                Err::<JobResult, _>(CoreError::cancelled())
            }
        },
    )
}

fn runs(n: &Arc<std::sync::atomic::AtomicU32>) -> u32 {
    n.load(std::sync::atomic::Ordering::SeqCst)
}

/// Waits (up to 5 s) until `f` holds.
async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting until {what}");
}

fn interrupted(w: &World, id: JobId) -> bool {
    matches!(
        w.s.jobs.state(id),
        Some(JobState::Interrupted { error: None })
    )
}

fn running(w: &World, id: JobId) -> bool {
    matches!(
        w.s.jobs.state(id),
        Some(JobState::Running { .. } | JobState::Queued)
    )
}

/// C9: with the setting on, the first running game pauses the running download jobs, a second
/// game changes nothing, and the last one to end resumes them; other jobs are left alone.
#[tokio::test]
async fn sessions_changed_pauses_downloads_while_a_game_runs() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    let other =
        w.s.jobs
            .start(&JobKind::VerifyAll, "Verifying", |cx: JobCx| async move {
                cx.cancel.cancelled().await;
                Err::<JobResult, _>(CoreError::cancelled())
            });
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    until("the download is paused", || interrupted(&w, job)).await;
    assert!(running(&w, other), "a verify is not a download");
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    end_session(&w, &a);
    sessions_changed(&w.s, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(interrupted(&w, job), "a game still runs");
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    until("it ran again", || runs(&n) == 2).await;
    assert!(running(&w, job));
    w.s.jobs.cancel(job).unwrap();
    w.s.jobs.cancel(other).unwrap();
}

#[tokio::test]
async fn sessions_changed_leaves_downloads_alone_when_the_setting_is_off() {
    let w = world();
    super::super::system::settings_set(
        &w.s,
        crate::api::SettingsPatch {
            pause_downloads_while_playing: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(running(&w, job));
    end_session(&w, &a);
    w.s.jobs.cancel(job).unwrap();
}

/// What the user does by hand wins: a download resumed during play is not paused again by the
/// next session edge, and one paused again by hand is not resumed when the games end.
#[tokio::test]
async fn sessions_changed_leaves_a_download_the_user_touched() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    until("the download is paused", || interrupted(&w, job)).await;
    w.s.jobs.resume(job).unwrap();
    until("the user's resume runs", || runs(&n) == 2).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(running(&w, job), "not paused again for the second game");
    w.s.jobs.pause(job).unwrap();
    until("the user's pause settles", || interrupted(&w, job)).await;
    end_session(&w, &a);
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(interrupted(&w, job), "the user's own pause stays");
    assert_eq!(runs(&n), 2);
    w.s.jobs.cancel(job).unwrap();
}

/// A game that ends before the pause has settled (a crash on launch): the download resumes once
/// its pause settles.
#[tokio::test]
async fn sessions_changed_resumes_a_download_whose_pause_settles_after_the_game() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::from_millis(400));
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    assert!(running(&w, job), "still stopping");
    until("it ran again", || runs(&n) == 2).await;
    assert!(running(&w, job));
    w.s.jobs.cancel(job).unwrap();
}

/// The latest state wins: a missing end edge (another process's game ends, and no event of it
/// reaches this core) is caught by the watcher's count, and an edge whose count went stale (the
/// game already ended) pauses nothing.
#[tokio::test]
async fn sessions_changed_counts_again_when_an_edge_goes_missing_or_stale() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    until("the download is paused", || interrupted(&w, job)).await;
    end_session(&w, &a);
    until("the watcher resumed it", || runs(&n) == 2).await;
    // The hook counted one session, but it ended before this turn: nothing is paused.
    sessions_changed(&w.s, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(running(&w, job));
    w.s.jobs.cancel(job).unwrap();
}

/// Switches `Settings.pause_downloads_while_playing`.
async fn set_pause(w: &World, on: bool) {
    super::super::system::settings_set(
        &w.s,
        crate::api::SettingsPatch {
            pause_downloads_while_playing: Some(on),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

/// The snapshot says the job is paused for a game ("Paused while you play").
fn held_for_play(w: &World, id: JobId) -> bool {
    w.s.jobs.snapshot().iter().any(|v| v.id == id && v.held)
}

fn playing(w: &World) -> bool {
    holds().get(&w.s.root.data).is_some_and(|h| h.playing)
}

fn watching(w: &World) -> bool {
    holds().get(&w.s.root.data).is_some_and(|h| h.watching)
}

/// Decision 17, by hand runs: a download the user starts while a game runs (none ran at the
/// game's start) is paused by no later edge, a second game's start or the first one's end, and
/// the end of play leaves it alone. The 2026-11-10 gap: the second game's edge paused it.
#[tokio::test]
async fn sessions_changed_lets_a_download_started_during_play_run() {
    let w = world();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(running(&w, job), "a second game does not pause it");
    end_session(&w, &a);
    sessions_changed(&w.s, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        running(&w, job),
        "one of two games ending does not pause it"
    );
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(running(&w, job));
    assert_eq!(runs(&n), 1, "never paused, never resumed");
    w.s.jobs.cancel(job).unwrap();
}

/// Dialog 7's label: a download the first game paused says so in the snapshot until the user
/// resumes it; the user's own pause then is not one for the game.
#[tokio::test]
async fn sessions_changed_labels_a_download_paused_for_a_game() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    until("the download is paused", || interrupted(&w, job)).await;
    assert!(held_for_play(&w, job));
    w.s.jobs.resume(job).unwrap();
    until("the user's resume runs", || runs(&n) == 2).await;
    assert!(!held_for_play(&w, job));
    w.s.jobs.pause(job).unwrap();
    until("the user's pause settles", || interrupted(&w, job)).await;
    assert!(!held_for_play(&w, job), "the user's own pause");
    end_session(&w, &a);
    w.s.jobs.cancel(job).unwrap();
}

/// Decision 17, automatic waits: a job the core starts by itself during play
/// ([`defer_while_playing`]) is paused for the game and held through a second game and the first
/// one's end, and resumes when the last game ends.
#[tokio::test]
async fn sessions_changed_holds_an_automatic_start_until_the_last_game_ends() {
    let w = world();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    assert!(defer_while_playing(&w.s, job).await);
    until("the automatic download waits", || interrupted(&w, job)).await;
    assert!(held_for_play(&w, job));
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    end_session(&w, &a);
    sessions_changed(&w.s, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(interrupted(&w, job), "a game still runs");
    assert!(held_for_play(&w, job));
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    until("it ran again", || runs(&n) == 2).await;
    assert!(running(&w, job));
    assert!(!held_for_play(&w, job));
    w.s.jobs.cancel(job).unwrap();
}

/// The user's Resume of a held automatic download wins: it runs, no later edge pauses it, and
/// the end of play does not resume it a second time.
#[tokio::test]
async fn sessions_changed_lets_the_user_resume_a_held_automatic_download() {
    let w = world();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    assert!(defer_while_playing(&w.s, job).await);
    until("the automatic download waits", || interrupted(&w, job)).await;
    w.s.jobs.resume(job).unwrap();
    until("the user's resume runs", || runs(&n) == 2).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(running(&w, job), "not paused again for the second game");
    end_session(&w, &a);
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(running(&w, job));
    assert_eq!(runs(&n), 2, "no second resume");
    w.s.jobs.cancel(job).unwrap();
}

/// Guards today's behaviour (not the watcher's race, which a fake cannot hit reliably): a held
/// download whose pause is still settling when the last game ends and a new one starts stays
/// held through the new game, and resumes when that one ends.
#[tokio::test]
async fn sessions_changed_does_not_resume_into_a_new_game() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = Arc::new(tokio::sync::Semaphore::new(0));
    let job = download_stopping_when_told(&w, &n, &stop);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 1).await;
    assert!(running(&w, job), "its pause is still settling");
    stop.add_permits(1);
    until("the pause settles", || interrupted(&w, job)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(interrupted(&w, job), "held for the new game");
    assert_eq!(runs(&n), 1);
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    until("it ran again", || runs(&n) == 2).await;
    w.s.jobs.cancel(job).unwrap();
}

/// Dialog 7, "Resume right away": switching the setting off while a game runs resumes what it
/// paused within about [`RECOUNT`]; switching it back on during the same game pauses nothing
/// that runs.
#[tokio::test]
async fn sessions_changed_releases_held_downloads_when_the_setting_is_turned_off() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    until("the download is paused", || interrupted(&w, job)).await;
    tokio::time::sleep(RECOUNT).await;
    assert!(interrupted(&w, job), "held while the setting is on");
    set_pause(&w, false).await;
    let off = Instant::now();
    until("it ran again", || runs(&n) == 2).await;
    assert!(
        off.elapsed() < RECOUNT + Duration::from_millis(700),
        "{:?}",
        off.elapsed()
    );
    assert!(running(&w, job));
    assert!(playing(&w), "the game still runs");
    set_pause(&w, true).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    tokio::time::sleep(RECOUNT * 2).await;
    assert!(
        running(&w, job),
        "switching it on again pauses nothing that runs"
    );
    assert_eq!(runs(&n), 2);
    end_session(&w, &a);
    end_session(&w, &b);
    w.s.jobs.cancel(job).unwrap();
}

/// Core's reading of dialog 7: with the setting off at the first game, switching it on during
/// play pauses no download that runs, through a later game's start and the first one's end; an
/// automatic start from then on waits.
#[tokio::test]
async fn sessions_changed_turning_the_setting_on_during_play_pauses_nothing_running() {
    let w = world();
    set_pause(&w, false).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    set_pause(&w, true).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 2).await;
    end_session(&w, &a);
    sessions_changed(&w.s, 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(running(&w, job));
    let m = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let auto = download(&w, &m, Duration::ZERO);
    until("the automatic download runs", || runs(&m) == 1).await;
    assert!(defer_while_playing(&w.s, auto).await);
    until("the automatic download waits", || interrupted(&w, auto)).await;
    end_session(&w, &b);
    sessions_changed(&w.s, 0).await;
    until("the automatic one ran again", || runs(&m) == 2).await;
    assert!(running(&w, job));
    assert_eq!(runs(&n), 1);
    w.s.jobs.cancel(job).unwrap();
    w.s.jobs.cancel(auto).unwrap();
}

/// A first game with the setting off holds nothing: downloads a game that just ended paused,
/// still stopping, resume once their pause settles although the new game runs.
#[tokio::test]
async fn sessions_changed_with_the_setting_off_lets_go_of_holds_left_from_an_earlier_game() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = Arc::new(tokio::sync::Semaphore::new(0));
    let job = download_stopping_when_told(&w, &n, &stop);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    set_pause(&w, false).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 1).await;
    assert!(playing(&w));
    assert!(running(&w, job), "its pause is still settling");
    assert_eq!(runs(&n), 1);
    stop.add_permits(1);
    until("it ran again", || runs(&n) == 2).await;
    assert!(running(&w, job));
    assert!(playing(&w), "the new game still runs");
    end_session(&w, &b);
    w.s.jobs.cancel(job).unwrap();
}

/// A missing end edge with nothing held: the watcher's count ends the play, so the next first
/// game pauses again.
#[tokio::test]
async fn sessions_changed_clears_playing_when_an_end_edge_goes_missing_with_nothing_held() {
    let w = world();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    assert!(playing(&w));
    end_session(&w, &a);
    until("the watcher ended the play", || !playing(&w)).await;
    until("the watcher stopped", || !watching(&w)).await;
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 1).await;
    until("the next first game pauses it", || interrupted(&w, job)).await;
    end_session(&w, &b);
    w.s.jobs.cancel(job).unwrap();
}

/// The watcher runs for the whole game, with nothing held, and ends after the last game.
#[tokio::test]
async fn sessions_changed_watches_the_whole_game_and_stops_after_it() {
    let w = world();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    assert!(playing(&w) && watching(&w));
    tokio::time::sleep(RECOUNT * 2).await;
    assert!(watching(&w), "still watching while the game runs");
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    until("the watcher stopped", || !watching(&w)).await;
    assert!(!playing(&w));
}

/// Kept from C9 and stated with decision 17 (Core's reading): "Stop X and start Y" is the last
/// game's end and then a first game's start, so a download the user resumed during X is paused
/// again for Y, and resumes when Y ends.
#[tokio::test]
async fn sessions_changed_stop_and_start_pauses_again_for_the_new_game() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let x = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    until("the download is paused", || interrupted(&w, job)).await;
    w.s.jobs.resume(job).unwrap();
    until("the user's resume runs", || runs(&n) == 2).await;
    end_session(&w, &x);
    sessions_changed(&w.s, 0).await;
    let y = live_session(&w, 2);
    sessions_changed(&w.s, 1).await;
    until("paused for the new game", || interrupted(&w, job)).await;
    assert!(held_for_play(&w, job));
    end_session(&w, &y);
    sessions_changed(&w.s, 0).await;
    until("it ran again", || runs(&n) == 3).await;
    w.s.jobs.cancel(job).unwrap();
}

/// The seam holds nothing when no game runs, or with the setting off.
#[tokio::test]
async fn defer_while_playing_holds_nothing_without_a_game_or_with_the_setting_off() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    assert!(!defer_while_playing(&w.s, job).await, "no game runs");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(running(&w, job));
    let a = live_session(&w, 1);
    set_pause(&w, false).await;
    assert!(!defer_while_playing(&w.s, job).await, "the setting is off");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(running(&w, job));
    assert_eq!(runs(&n), 1);
    end_session(&w, &a);
    w.s.jobs.cancel(job).unwrap();
}

/// The user's Pause, clicked while the game's pause is still stopping the download, wins: the
/// row reads plain "Interrupted", and neither the setting switched off nor the last game's end
/// resumes it.
#[tokio::test]
async fn sessions_changed_never_resumes_a_download_paused_by_hand_while_the_game_pause_settles() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = Arc::new(tokio::sync::Semaphore::new(0));
    let job = download_stopping_when_told(&w, &n, &stop);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    assert!(running(&w, job), "still stopping");
    w.s.jobs.pause(job).unwrap();
    stop.add_permits(1);
    until("the pause settles", || interrupted(&w, job)).await;
    assert!(!held_for_play(&w, job), "the user's own pause");
    set_pause(&w, false).await;
    tokio::time::sleep(RECOUNT + Duration::from_millis(400)).await;
    assert!(
        interrupted(&w, job),
        "not resumed when the setting goes off"
    );
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(interrupted(&w, job), "not resumed when the game ends");
    assert_eq!(runs(&n), 1);
    until("the watcher stopped", || !watching(&w)).await;
    w.s.jobs.cancel(job).unwrap();
}

/// The reverse: a download the user paused by hand that is still stopping when the first game
/// starts is not taken over by the game's pause, so it does not resume when the game ends.
#[tokio::test]
async fn sessions_changed_leaves_a_settling_pause_by_hand_to_the_user() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = Arc::new(tokio::sync::Semaphore::new(0));
    let job = download_stopping_when_told(&w, &n, &stop);
    until("the download runs", || runs(&n) == 1).await;
    w.s.jobs.pause(job).unwrap();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    assert!(running(&w, job), "the user's pause is still stopping it");
    assert!(
        holds()
            .get(&w.s.root.data)
            .is_none_or(|h| !h.jobs.contains_key(&job)),
        "not held for the game"
    );
    stop.add_permits(1);
    until("the pause settles", || interrupted(&w, job)).await;
    assert!(!held_for_play(&w, job));
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(interrupted(&w, job), "not resumed when the game ends");
    assert_eq!(runs(&n), 1);
    w.s.jobs.cancel(job).unwrap();
}

fn cancelled(w: &World, id: JobId) -> bool {
    matches!(w.s.jobs.state(id), Some(JobState::Cancelled))
}

/// A cancel is final: a download the user cancelled that is still stopping when the first game
/// starts is not taken over by the game's pause. It ends cancelled, never reads "Paused while
/// you play", and the last game's end does not start it again.
#[tokio::test]
async fn sessions_changed_never_brings_back_a_download_the_user_cancelled() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = Arc::new(tokio::sync::Semaphore::new(0));
    let job = download_stopping_when_told(&w, &n, &stop);
    until("the download runs", || runs(&n) == 1).await;
    w.s.jobs.cancel(job).unwrap();
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    assert!(playing(&w));
    assert!(running(&w, job), "the cancelled download is still stopping");
    assert!(
        holds()
            .get(&w.s.root.data)
            .is_none_or(|h| !h.jobs.contains_key(&job)),
        "not held for the game"
    );
    stop.add_permits(1);
    until("the cancel settles", || !running(&w, job)).await;
    assert!(cancelled(&w, job), "a cancel is not a pause");
    assert!(!held_for_play(&w, job));
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(cancelled(&w, job), "not resumed when the game ends");
    assert_eq!(runs(&n), 1);
    until("the watcher stopped", || !watching(&w)).await;
}

/// The other order: the user cancels a download that the game's pause is still stopping. It
/// ends cancelled, not "Paused while you play", and the last game's end does not start it again.
#[tokio::test]
async fn sessions_changed_lets_the_user_cancel_a_download_it_is_pausing() {
    let w = world();
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let stop = Arc::new(tokio::sync::Semaphore::new(0));
    let job = download_stopping_when_told(&w, &n, &stop);
    until("the download runs", || runs(&n) == 1).await;
    let a = live_session(&w, 1);
    sessions_changed(&w.s, 1).await;
    assert!(running(&w, job), "the game's pause is still stopping it");
    assert!(
        holds()
            .get(&w.s.root.data)
            .is_some_and(|h| h.jobs.contains_key(&job)),
        "held for the game"
    );
    w.s.jobs.cancel(job).unwrap();
    stop.add_permits(1);
    until("the cancel settles", || !running(&w, job)).await;
    assert!(cancelled(&w, job), "the user's cancel wins");
    assert!(!held_for_play(&w, job));
    end_session(&w, &a);
    sessions_changed(&w.s, 0).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(cancelled(&w, job), "not resumed when the game ends");
    assert_eq!(runs(&n), 1);
    until("the watcher stopped", || !watching(&w)).await;
}

/// A Play of session row `n`'s prefix and runtime: the request and a minimal plan.
fn play(
    w: &World,
    n: u32,
) -> (
    wtm_supervisor::journal::SessionRecord,
    super::super::sessions::LaunchRequest,
    wtm_model::LaunchPlan,
) {
    let mut row = session(w, n, wtm_model::PrefixRole::Scratch, None);
    row.owner = wtm_supervisor::journal::Owner::current();
    let req = super::super::sessions::LaunchRequest {
        target: crate::api::PlanTarget::Game(wtm_model::GameId::steam(588430)),
        prefix: None,
        renderer: None,
        diagnostics: false,
        args: Vec::new(),
        timeout_s: None,
    };
    let plan = wtm_testkit::contract::harnesses::plan_for(
        &row.prefix,
        wtm_model::EnvSet::new(),
        row.runtime.spec.artifact.clone(),
        wtm_testkit::script::Script::new().exit(0).program(),
    );
    (row, req, plan)
}

/// A launch that fails after `Starting`, as the supervisor's does (§7.4): it journals its live
/// GUI row and sends `Starting`, then, once `go` is notified, removes the row and fails, with no
/// await in between. Without `row` it fails at once, before `Starting` (the GUI slot another
/// process took, a session dir it cannot write).
struct FailingStart {
    data: PathBuf,
    row: Option<wtm_supervisor::journal::SessionRecord>,
    started: Arc<tokio::sync::Notify>,
    go: Arc<tokio::sync::Notify>,
}

#[wtm_model::async_trait]
impl wtm_model::LaunchModelDriver for FailingStart {
    async fn start(
        &self,
        plan: &wtm_model::LaunchPlan,
        io: &wtm_model::SessionIo,
    ) -> Result<wtm_model::StartedProcess, CoreError> {
        use wtm_supervisor::journal::SessionJournal as _;
        let Some(row) = &self.row else {
            return Err(CoreError::conflict("Stop Spooky's and start it?"));
        };
        let j = wtm_supervisor::journal::FileJournal::at_data_root(&self.data);
        j.put(row).unwrap();
        io.events.emit(wtm_model::CoreEvent::Session(
            wtm_model::SessionEvent::State {
                session: row.id.clone(),
                game: plan.game.clone(),
                state: wtm_model::SessionState::Starting,
            },
        ));
        self.started.notify_one();
        self.go.notified().await;
        j.remove(&row.id).unwrap();
        Err(CoreError::internal("the game's process did not start"))
    }
}

/// R10: a launch that fails after `Starting` sends no `Exited`, so its failed start is the end
/// edge: the downloads its `Starting` paused resume as soon as the start returns, not at the
/// watcher's next count.
#[tokio::test]
async fn a_failed_start_resumes_held_downloads_at_once() {
    use wtm_supervisor::journal::SessionJournal as _;
    let mut w = world();
    let (row, req, plan) = play(&w, 1);
    let id = row.id.clone();
    let started = Arc::new(tokio::sync::Notify::new());
    let go = Arc::new(tokio::sync::Notify::new());
    w.s.seams.launch_driver = Some(Arc::new(FailingStart {
        data: w.s.root.data.clone(),
        row: Some(row),
        started: started.clone(),
        go: go.clone(),
    }));
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    // What the core's `SessionsHook` does on `Starting`: counts the live sessions and pauses.
    let hook = async {
        started.notified().await;
        sessions_changed(&w.s, 1).await;
        until("the download is paused", || interrupted(&w, job)).await;
        go.notify_one();
    };
    let (r, ()) = tokio::join!(super::super::sessions::start_spawn(&w.s, &req, &plan), hook);
    // Without the failed start's own edge nothing resumes the job before these checks: on one
    // thread, with no await between the row's removal and `start`'s return, the watcher cannot
    // count meanwhile.
    assert!(r.is_err(), "{r:?}");
    assert!(
        wtm_supervisor::journal::FileJournal::at_data_root(&w.s.root.data)
            .get(&id)
            .unwrap()
            .is_none(),
        "the failed start left no row"
    );
    assert!(
        running(&w, job),
        "resumed when the start failed, not at the watcher's count"
    );
    w.s.jobs.cancel(job).unwrap();
}

/// A failed start's end edge never pauses: one refused before `Starting` while a game runs
/// leaves alone a download the user started during that game.
#[tokio::test]
async fn a_failed_start_while_a_game_runs_pauses_nothing() {
    let mut w = world();
    let (_, req, plan) = play(&w, 2);
    w.s.seams.launch_driver = Some(Arc::new(FailingStart {
        data: w.s.root.data.clone(),
        row: None,
        started: Arc::default(),
        go: Arc::default(),
    }));
    let a = live_session(&w, 1);
    // The game's `Starting`, with no download to pause.
    sessions_changed(&w.s, 1).await;
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let r = super::super::sessions::start_spawn(&w.s, &req, &plan).await;
    assert!(r.is_err(), "{r:?}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(running(&w, job), "the user's download keeps running");
    assert_eq!(runs(&n), 1);
    end_session(&w, &a);
    w.s.jobs.cancel(job).unwrap();
}

/// A failed first start with nothing held: its `Starting` marked the root playing, and its own
/// end edge ends the play at once, so the next real first game pauses the downloads.
#[tokio::test]
async fn a_failed_first_start_with_nothing_held_ends_the_play_at_once() {
    let mut w = world();
    let (row, req, plan) = play(&w, 1);
    let started = Arc::new(tokio::sync::Notify::new());
    let go = Arc::new(tokio::sync::Notify::new());
    w.s.seams.launch_driver = Some(Arc::new(FailingStart {
        data: w.s.root.data.clone(),
        row: Some(row),
        started: started.clone(),
        go: go.clone(),
    }));
    let hook = async {
        started.notified().await;
        sessions_changed(&w.s, 1).await;
        assert!(playing(&w), "the first game marks the root playing");
        go.notify_one();
    };
    let (r, ()) = tokio::join!(super::super::sessions::start_spawn(&w.s, &req, &plan), hook);
    assert!(r.is_err(), "{r:?}");
    assert!(
        !playing(&w),
        "ended by the failed start, not at the watcher's count"
    );
    let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let job = download(&w, &n, Duration::ZERO);
    until("the download runs", || runs(&n) == 1).await;
    let b = live_session(&w, 2);
    sessions_changed(&w.s, 1).await;
    until("the next first game pauses it", || interrupted(&w, job)).await;
    end_session(&w, &b);
    w.s.jobs.cancel(job).unwrap();
}

#[test]
fn the_compiled_catalogs_pins_are_registered_per_root() {
    let w = world();
    let p = paths(&w.s);
    assert!(wtm_store::space::pinned(p.data()).is_none());
    register_pins(&p).unwrap();
    let pins = wtm_store::space::pinned(p.data()).unwrap();
    let c = wtm_catalog::compiled().unwrap().catalog();
    let sik = c
        .artifact_ref(&wtm_model::ArtifactId::new("runtime/sikarugir-11.0_1").unwrap())
        .unwrap();
    assert!(
        pins.contains(&sik.sha256),
        "the onboarding runtime is pinned"
    );
}
