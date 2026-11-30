//! Storage services: report, purge, Steam library folders, and pausing downloads while a game
//! runs (ARCHITECTURE §5 "Storage"; WP-4.10, Team Store).
//!
//! - **`storage_report`.** Free space and the reserve; the sizes of artifacts, kept archives
//!   (`downloads/*.archive`), caches and logs; per installed game its files (a Steam title's
//!   install folder from its app manifest, wherever it launches; a local game's install root),
//!   its prefixes and their snapshots' divergence; and every volume that holds the data root or
//!   a connected library folder (contracts D8). The walks run on a blocking thread under one
//!   time bound ([`REPORT_BOUND`]); an item whose walk is cut short shows its last complete
//!   figure from `storage_sizes` (0090), and each complete one is recorded there, except while
//!   the root is read-only or its volume is nearly full ([`CACHE_FLOOR`]), so opening the report
//!   never fills the database. A root without a `state.sqlite` is measured without that cache,
//!   and nothing is created.
//! - **`storage_purge`** (job `StoragePurge`): archives (unpinned, or unused for 30 days; never one
//!   a job holds), caches (`cache/*`, except the pinned winetricks payloads), logs (session dirs of ended sessions, crash logs, rotated app logs;
//!   never a live session's dir, one made in the last [`FRESH_SESSION_DIR`], or the current
//!   `app.log`), then snapshots (every one but `last-good`, under the prefix lock, skipped while
//!   a session or a wineserver runs in that prefix). The live sessions are read again before
//!   each category, on every run of the job (a Resume too). Each category is logged in
//!   `purge_log`.
//! - **Library folders** over `wtm_store::libraries`: `list` (connected or not, apps by
//!   `appmanifest_*.acf`, free space), `add`, `remove` (`Conflict` for the default folder, a folder
//!   with installed apps, or one a running session uses: the Steam prefix maps every folder).
//!   A listed folder that is not connected raises `NoticeCode::DriveNotConnected` (from the list
//!   and the report).
//! - **[`sessions_changed`]** (contracts C9, decision 17): with
//!   `Settings.pause_downloads_while_playing`, the first running GUI session pauses the running
//!   download jobs (artifact installs, onboarding, Steam installs and updates: `jobs::pausable`),
//!   and when none runs any more the ones it paused resume, unless they were touched meanwhile.
//!   A download the user starts or resumes during play runs; one the core starts by itself
//!   waits ([`defer_while_playing`]); switching the setting off during play lets the held ones
//!   go.

use super::Services;
use crate::api::{
    GameQuery, GameStorage, JobIdDto, JobResult, LibraryFilter, LibraryFolderView, PathRef,
    PlanTarget, PurgeSpecDto, PurgeTargetDto, RemovalResult, StorageReport, VolumeView,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wtm_model::{
    Bytes, CoreError, GameId, JobCx, JobId, JobKind, JobState, LibraryFolder, PrefixRole,
    PurgeSpec, PurgeTarget, UnixPath,
};
use wtm_store::libraries;
use wtm_store::storage_rows::SizeRow;
use wtm_store::{Paths, Store};

/// How long `storage_report` walks before it shows the last measured figures.
pub(crate) const REPORT_BOUND: Duration = Duration::from_secs(20);

/// Kept archives a current pin needs stay this long after their last use (§5: 30 days).
pub(crate) const ARCHIVE_DAYS: i64 = 30;

/// How long a snapshot purge waits for a prefix's lock before it skips that prefix.
const PREFIX_LOCK_WAIT: Duration = Duration::from_secs(5);

/// `cache/` entries a caches purge keeps: the winetricks payloads are pinned downloads.
const KEPT_CACHES: [&str; 1] = ["winetricks"];

/// A session dir this new may belong to a launch the journal does not show yet
/// (`sessions::new_session_dir` runs before the supervisor journals the session).
pub(crate) const FRESH_SESSION_DIR: Duration = Duration::from_secs(120);

/// Below this much free space the report records no sizes (a write could hit `SQLITE_FULL` and
/// turn the root read-only).
pub(crate) const CACHE_FLOOR: Bytes = Bytes::from_mib(256);

/// The `PathRef` of a library folder (`reveal`).
const FOLDER_REF: &str = "library-folder:";

/// The `PathRef` of a volume: its mount point, readable in `volume[i].mount=` (contracts E11).
const VOLUME_REF: &str = "volume:";

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("storage task: {e}")))?
}

fn paths(s: &Services) -> Paths {
    super::artifacts::paths(s)
}

/// The store, when the root has one (a report never creates it).
fn existing_store(paths: &Paths) -> Option<std::sync::Arc<Store>> {
    if !paths.state_db().is_file() {
        return None;
    }
    super::artifacts::open_store_at(paths.clone()).ok()
}

/// `path` with the home directory as `~`, for display.
fn display(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

// ---- the report ------------------------------------------------------------------------------

/// One installed game to measure.
struct GameDirs {
    game: GameId,
    title: String,
    /// A local game's install root (`library::launch_drive_root`); a Steam title's is found from
    /// its app manifest ([`steam_files`]).
    files: Option<PathBuf>,
    prefixes: Vec<PathBuf>,
}

/// `installdir` as one plain path component (an acf from elsewhere could name `..`).
fn plain_dir(installdir: &str) -> bool {
    !installdir.is_empty()
        && installdir != "."
        && installdir != ".."
        && !installdir.contains('/')
        && !installdir.contains('\0')
}

/// A Steam title's files: `<folder>/steamapps/common/<installdir>` of the first connected library
/// folder whose app manifest says it is installed. This holds wherever the title launches: the
/// launch-drive seam refuses titles routed into the Steam prefix, which maps no `d:`.
fn steam_files(folders: &[LibraryFolder], appid: u32) -> Option<PathBuf> {
    folders
        .iter()
        .filter(|f| libraries::connected(f))
        .filter_map(|f| wtm_model::steamapps_of(f).ok())
        .find_map(|steamapps| {
            let m = wtm_steam::acf::AppManifest::read_from(steamapps.as_path(), appid)
                .ok()
                .flatten()?;
            let root = steamapps.as_path().join("common").join(&m.installdir);
            (m.is_installed() && plain_dir(&m.installdir) && root.is_dir()).then_some(root)
        })
}

/// Raises `DriveNotConnected` when a listed folder's volume is not connected (§5 "Library
/// folders"; kept once per code, as every notice).
fn drive_notice(s: &Services, folders: &[LibraryFolder]) {
    let missing: Vec<&LibraryFolder> = folders
        .iter()
        .filter(|f| !f.is_default() && !libraries::connected(f))
        .collect();
    let Some(first) = missing.first() else {
        return;
    };
    let message = if missing.len() == 1 {
        format!(
            "The drive of library folder {} ({}:, {}) is not connected. Connect it to play or \
             install the games on it.",
            first.id,
            first.letter.as_char(),
            display(first.root.as_path())
        )
    } else {
        format!(
            "The drives of {} library folders are not connected ({}). Connect them to play or \
             install the games on them.",
            missing.len(),
            missing
                .iter()
                .map(|f| f.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    s.jobs.raise(wtm_model::Notice {
        level: wtm_model::NoticeLevel::Warning,
        code: wtm_model::NoticeCode::DriveNotConnected,
        message,
    });
}

/// Measures items under one deadline, falling back to (and recording) `storage_sizes`.
struct Meter<'a> {
    store: Option<&'a Store>,
    deadline: Instant,
    /// Complete figures are recorded (not while read-only or below [`CACHE_FLOOR`]).
    writes: bool,
}

impl Meter<'_> {
    fn record(&self, item: &str, bytes: u64, files: u64, complete: bool) -> Bytes {
        let Some(store) = self.store else {
            return Bytes(bytes);
        };
        if complete {
            if !self.writes {
                return Bytes(bytes);
            }
            let row = SizeRow {
                item: item.to_owned(),
                bytes: Bytes(bytes),
                files,
                complete,
                measured_at: wtm_store::fsutil::unix_now(),
            };
            if let Err(e) = store.with_db(|db| db.size_put(&row)) {
                tracing::debug!(error = %e, item, "storage report: size not cached");
            }
            return Bytes(bytes);
        }
        // Cut short: the last complete figure, if it is more than what was seen this time.
        let cached = store
            .with_db(|db| db.size_get(item))
            .ok()
            .flatten()
            .filter(|r| r.complete)
            .map_or(0, |r| r.bytes.0);
        Bytes(bytes.max(cached))
    }

    fn du(&self, item: &str, root: &Path, skip: &[&str]) -> Bytes {
        let u = wtm_store::fsutil::du(root, skip, self.deadline, &|| false);
        self.record(item, u.bytes, u.files, u.complete)
    }

    /// The kept archives: `downloads/*.archive`.
    fn archives(&self, downloads: &Path) -> Bytes {
        let (mut bytes, mut files) = (0u64, 0u64);
        if let Ok(rd) = std::fs::read_dir(downloads) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(".archive")
                    && let Ok(m) = e.metadata()
                {
                    bytes = bytes.saturating_add(m.len());
                    files += 1;
                }
            }
        }
        self.record("archives", bytes, files, true)
    }

    /// What a prefix's snapshots hold that its live `pfx/` does not share: every snapshot file
    /// that is missing from `pfx/` or differs in size or modification time (an APFS clone shares
    /// the blocks of an unchanged file).
    fn divergence(&self, item: &str, prefix: &Path) -> Bytes {
        let (mut bytes, mut files, mut complete) = (0u64, 0u64, true);
        let live = prefix.join("pfx");
        let snaps = prefix.join(".snapshots");
        let Ok(rd) = std::fs::read_dir(&snaps) else {
            return self.record(item, 0, 0, true);
        };
        'snapshots: for snap in rd.flatten() {
            let pfx = snap.path().join("pfx");
            let mut stack = vec![PathBuf::new()];
            let mut seen = 0u32;
            while let Some(rel) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(pfx.join(&rel)) else {
                    continue;
                };
                for e in entries.flatten() {
                    seen = seen.wrapping_add(1);
                    if seen.is_multiple_of(256) && Instant::now() >= self.deadline {
                        complete = false;
                        break 'snapshots;
                    }
                    let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                        continue;
                    };
                    let r = rel.join(e.file_name());
                    if m.is_dir() {
                        stack.push(r);
                    } else if m.is_file() {
                        let same = std::fs::symlink_metadata(live.join(&r)).is_ok_and(|l| {
                            use std::os::unix::fs::MetadataExt as _;
                            l.is_file() && l.len() == m.len() && l.mtime() == m.mtime()
                        });
                        if !same {
                            bytes = bytes.saturating_add(m.len());
                            files += 1;
                        }
                    }
                }
            }
        }
        self.record(item, bytes, files, complete)
    }
}

/// Every volume that holds the data root or a connected library folder, the data root's first.
fn volumes(data: &Path, folders: &[LibraryFolder]) -> Vec<VolumeView> {
    let mut out: Vec<(PathBuf, VolumeView)> = Vec::new();
    let mut add = |at: &Path, folder: Option<&str>, data_root: bool| {
        let Ok(v) = wtm_sys::diskspace::volume(at) else {
            return;
        };
        let i = match out.iter().position(|(m, _)| *m == v.mount_point) {
            Some(i) => i,
            None => {
                out.push((
                    v.mount_point.clone(),
                    VolumeView {
                        mount: PathRef(format!("{VOLUME_REF}{}", v.mount_point.display())),
                        free: Bytes(v.available),
                        total: Bytes(v.total),
                        data_root: false,
                        folders: Vec::new(),
                    },
                ));
                out.len() - 1
            }
        };
        let view = &mut out[i].1;
        view.data_root |= data_root;
        if let Some(id) = folder {
            view.folders.push(id.to_owned());
        }
    };
    add(data, None, true);
    for f in folders.iter().filter(|f| libraries::connected(f)) {
        add(&libraries::folder_dir(f), Some(&f.id), false);
    }
    out.into_iter().map(|(_, v)| v).collect()
}

/// The prefixes of each game (role `Game`), by game.
fn game_prefixes(paths: &Paths) -> BTreeMap<GameId, Vec<PathBuf>> {
    let mut out: BTreeMap<GameId, Vec<PathBuf>> = BTreeMap::new();
    if let Ok(scan) = wtm_prefix::layout::scan(&paths.prefixes()) {
        for p in scan.prefixes {
            if let PrefixRole::Game { game } = &p.meta.role {
                out.entry(game.clone())
                    .or_default()
                    .push(p.dir.as_path().to_path_buf());
            }
        }
    }
    out
}

pub(crate) async fn storage_report(s: &Services) -> Result<StorageReport, CoreError> {
    let installed = super::library::games_list(
        s,
        GameQuery {
            filters: vec![LibraryFilter::Installed],
            ..GameQuery::default()
        },
    )
    .await?
    .games;
    let mut games = Vec::new();
    for g in installed {
        let files = match g.id.steam_appid() {
            Some(_) => None,
            None => super::library::launch_drive_root(s, &PlanTarget::Game(g.id.clone()))
                .await
                .ok()
                .map(UnixPath::into_path_buf),
        };
        games.push(GameDirs {
            game: g.id,
            title: g.title,
            files,
            prefixes: Vec::new(),
        });
    }
    let (paths, logs) = (paths(s), s.root.logs.clone());
    let folders = {
        let paths = paths.clone();
        blocking(move || Ok(libraries::load(&paths)?.folders)).await?
    };
    drive_notice(s, &folders);
    blocking(move || {
        let store = existing_store(&paths);
        let data = paths.data().to_path_buf();
        let mut by_game = game_prefixes(&paths);
        for g in &mut games {
            g.prefixes = by_game.remove(&g.game).unwrap_or_default();
            if let Some(appid) = g.game.steam_appid() {
                g.files = steam_files(&folders, appid);
            }
        }
        let free = match &store {
            Some(st) => st.free_space()?,
            None => Bytes(
                wtm_sys::diskspace::available_bytes(&data)
                    .map_err(|e| CoreError::internal(format!("free space: {e}")))?,
            ),
        };
        let meter = Meter {
            store: store.as_deref(),
            deadline: Instant::now() + REPORT_BOUND,
            writes: !Store::read_only_root(&data) && free.0 >= CACHE_FLOOR.0,
        };
        let mut report = StorageReport {
            free,
            reserve: store
                .as_ref()
                .map_or(wtm_store::store::RESERVE, |st| st.reserve()),
            games: Vec::new(),
            artifacts: meter.du("artifacts", &paths.artifacts(), &[]),
            archives: meter.archives(&paths.downloads()),
            caches: meter.du("caches", &paths.cache(), &[]),
            logs: meter.du("logs", &logs, &[]),
            volumes: volumes(&data, &folders),
        };
        for g in games {
            let key = format!("game:{}", g.game);
            let files = g
                .files
                .map_or(Bytes::ZERO, |f| meter.du(&format!("{key}/files"), &f, &[]));
            let (mut prefix, mut snapshots) = (Bytes::ZERO, Bytes::ZERO);
            for (i, p) in g.prefixes.iter().enumerate() {
                prefix = prefix.saturating_add(meter.du(
                    &format!("{key}/prefix/{i}"),
                    p,
                    &[".snapshots"],
                ));
                snapshots =
                    snapshots.saturating_add(meter.divergence(&format!("{key}/snapshots/{i}"), p));
            }
            report.games.push(GameStorage {
                game: g.game,
                title: g.title,
                files,
                prefix,
                snapshots,
            });
        }
        Ok(report)
    })
    .await
}

// ---- the purge -------------------------------------------------------------------------------

fn target(t: PurgeTargetDto) -> PurgeTarget {
    match t {
        PurgeTargetDto::Archives => PurgeTarget::Archives,
        PurgeTargetDto::Snapshots => PurgeTarget::Snapshots,
        PurgeTargetDto::Caches => PurgeTarget::Caches,
        PurgeTargetDto::Logs => PurgeTarget::Logs,
    }
}

fn key(t: PurgeTarget) -> &'static str {
    match t {
        PurgeTarget::Archives => "archives",
        PurgeTarget::Snapshots => "snapshots",
        PurgeTarget::Caches => "caches",
        PurgeTarget::Logs => "logs",
    }
}

/// What the live sessions hold: their session dirs and their prefixes.
#[derive(Default)]
struct Live {
    dirs: Vec<PathBuf>,
    prefixes: BTreeSet<String>,
}

/// The live GUI sessions of the data root `data`, read now (blocking: the journal).
fn live(data: &Path) -> Live {
    let mut out = Live::default();
    let j = wtm_supervisor::journal::FileJournal::at_data_root(data);
    for r in super::sessions::live_gui_sessions(&j) {
        out.dirs.push(r.dir.as_path().to_path_buf());
        out.prefixes.insert(r.prefix.to_string());
    }
    out
}

pub(crate) async fn storage_purge(s: &Services, p: PurgeSpecDto) -> Result<JobIdDto, CoreError> {
    let mut targets: Vec<PurgeTarget> = p.targets.into_iter().map(target).collect();
    targets.sort();
    targets.dedup();
    if targets.is_empty() {
        return Err(CoreError::invalid_input(
            "Pick what to purge: archives, snapshots, caches or logs.",
        ));
    }
    // Snapshots last: their removal can be refused (WP-4.7's `snapshot::remove`) after the
    // others have run.
    targets.sort_by_key(|t| matches!(t, PurgeTarget::Snapshots));
    let kind = JobKind::StoragePurge(PurgeSpec {
        targets: targets.clone(),
    });
    let (paths, logs) = (paths(s), s.root.logs.clone());
    // The live sessions are read inside the body, before each category: a game started after
    // the purge was submitted, or before a Resume, keeps its session dir and its prefix.
    let job = s.jobs.start(&kind, "Freeing space", move |cx: JobCx| {
        let (paths, logs, targets) = (paths.clone(), logs.clone(), targets.clone());
        async move {
            let steps = u16::try_from(targets.len()).unwrap_or(u16::MAX);
            let mut total = RemovalResult {
                removed: 0,
                freed: Bytes::ZERO,
            };
            for (i, t) in targets.iter().copied().enumerate() {
                if cx.cancel.is_cancelled() {
                    return Err(CoreError::cancelled());
                }
                cx.progress
                    .step(u16::try_from(i + 1).unwrap_or(steps), steps, key(t));
                let (paths, logs) = (paths.clone(), logs.clone());
                let (removed, freed) = blocking(move || purge_one(&paths, &logs, t)).await?;
                total.removed = total.removed.saturating_add(removed);
                total.freed = total.freed.saturating_add(freed);
            }
            Ok(JobResult::Removal(total))
        }
    });
    Ok(JobIdDto { job })
}

/// One category: `(items removed, bytes freed)`, logged in `purge_log` when the root has a store.
/// The live sessions are read here, just before the category runs.
fn purge_one(paths: &Paths, logs: &Path, t: PurgeTarget) -> Result<(u32, Bytes), CoreError> {
    let store = existing_store(paths);
    let (removed, freed) = match t {
        PurgeTarget::Archives => match &store {
            Some(st) => {
                register_pins(paths)?;
                let pins = wtm_store::space::pinned(paths.data()).unwrap_or_default();
                let since = wtm_store::fsutil::unix_now() - ARCHIVE_DAYS * 86_400;
                let r = st.purge_archives(&pins, since)?;
                (r.archives, r.freed)
            }
            None => (0, Bytes::ZERO),
        },
        PurgeTarget::Caches => {
            let (n, freed) = wtm_store::fsutil::purge_children(&paths.cache(), &|name| {
                KEPT_CACHES.contains(&name) || name == wtm_store::store::NEVER_INDEX
            })?;
            (n, Bytes(freed))
        }
        PurgeTarget::Logs => purge_logs(logs, &live(paths.data()))?,
        PurgeTarget::Snapshots => purge_snapshots(paths, &live(paths.data()))?,
    };
    if let Some(st) = &store {
        st.log_purge(key(t), removed, freed);
    }
    Ok((removed, freed))
}

/// Whether `dir` was modified within [`FRESH_SESSION_DIR`] (a launch the journal may not show yet).
fn fresh(dir: &Path) -> bool {
    std::fs::metadata(dir)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().map_or(true, |age| age < FRESH_SESSION_DIR))
}

/// Logs: the session dirs of ended sessions (`sessions/<game>/<ts>/`), crash logs and rotated
/// app logs (`app.log.<n>`); never a live session's dir, a fresh one ([`FRESH_SESSION_DIR`]),
/// the current `app.log` or anything else.
fn purge_logs(logs: &Path, live: &Live) -> Result<(u32, Bytes), CoreError> {
    let (mut removed, mut freed) = (0u32, Bytes::ZERO);
    let mut drop = |p: &Path| -> Result<(), CoreError> {
        freed = freed.saturating_add(Bytes(wtm_store::fsutil::remove_tree(p)?));
        removed += 1;
        Ok(())
    };
    let sessions = logs.join("sessions");
    for game in std::fs::read_dir(&sessions).into_iter().flatten().flatten() {
        let gdir = game.path();
        if !gdir.is_dir() {
            continue;
        }
        for ts in std::fs::read_dir(&gdir).into_iter().flatten().flatten() {
            let d = ts.path();
            let is_live = live.dirs.iter().any(|l| {
                l == &d || std::fs::canonicalize(l).ok() == std::fs::canonicalize(&d).ok()
            });
            if d.is_dir() && !is_live && !fresh(&d) {
                drop(&d)?;
            }
        }
        // An emptied game folder goes too.
        if std::fs::read_dir(&gdir).is_ok_and(|mut r| r.next().is_none()) {
            let _ = std::fs::remove_dir(&gdir);
        }
    }
    for e in std::fs::read_dir(logs.join("crash"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if e.path().is_file() {
            drop(&e.path())?;
        }
    }
    for e in std::fs::read_dir(logs).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let rotated = name
            .strip_prefix("app.log.")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if rotated && e.path().is_file() {
            drop(&e.path())?;
        }
    }
    Ok((removed, freed))
}

/// Snapshots: every one but `last-good` of each prefix, under the prefix's lock; a prefix a live
/// session or a running wineserver uses, or whose lock another job holds, is skipped.
fn purge_snapshots(paths: &Paths, live: &Live) -> Result<(u32, Bytes), CoreError> {
    let (mut removed, mut freed) = (0u32, Bytes::ZERO);
    let scan = wtm_prefix::layout::scan(&paths.prefixes())?;
    for p in scan.prefixes {
        let id = p.meta.id.to_string();
        if live.prefixes.contains(&id) || wtm_prefix::server::server_running(p.pfx.as_path()) {
            continue;
        }
        let snaps = wtm_prefix::snapshot::list(&p)?;
        if snaps.iter().all(|x| x.last_good) {
            continue;
        }
        let Ok(_lock) = wtm_prefix::lock::PrefixLock::acquire(
            paths.data(),
            &format!("prefix-{id}"),
            PREFIX_LOCK_WAIT,
        ) else {
            continue;
        };
        for snap in snaps.into_iter().filter(|x| !x.last_good) {
            match wtm_prefix::snapshot::remove(&p, &snap.id) {
                Ok(()) => {
                    removed += 1;
                    freed = freed.saturating_add(Bytes(snap.size));
                }
                Err(wtm_prefix::PrefixError::Unsupported(why)) => {
                    return Err(crate::not_implemented(
                        format!("purging snapshots ({why})"),
                        "WP-4.7",
                    ));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok((removed, freed))
}

// ---- library folders -------------------------------------------------------------------------

fn view(f: &LibraryFolder) -> LibraryFolderView {
    let connected = libraries::connected(f);
    let dir = libraries::folder_dir(f);
    LibraryFolderView {
        id: f.id.clone(),
        display: display(f.root.as_path()),
        path: PathRef(format!("{FOLDER_REF}{}", f.id)),
        drive: f.letter,
        connected,
        apps: if connected { libraries::apps(f) } else { 0 },
        free: connected
            .then(|| wtm_sys::diskspace::available_bytes(&dir).ok().map(Bytes))
            .flatten(),
    }
}

pub(crate) async fn library_folders_list(
    s: &Services,
) -> Result<Vec<LibraryFolderView>, CoreError> {
    let paths = paths(s);
    let folders = blocking(move || Ok(libraries::load(&paths)?.folders)).await?;
    drive_notice(s, &folders);
    blocking(move || Ok(folders.iter().map(view).collect())).await
}

pub(crate) async fn library_folder_add(
    s: &Services,
    path: String,
) -> Result<LibraryFolderView, CoreError> {
    let dir = UnixPath::new(&path).map_err(|_| {
        CoreError::invalid_input(format!("{path} is not an absolute path. Pick a folder."))
    })?;
    let paths = paths(s);
    blocking(move || Ok(view(&libraries::add(&paths, &dir)?))).await
}

/// Removes the added folder `id`. Refused while a running game uses it (checked here), and while
/// it still has installed games (the store's check, under its lock). Both refusals say "this
/// library folder": the user has just picked it, and the app labels folders only by their
/// location, never by `id`, which goes in `detail`.
pub(crate) async fn library_folder_remove(s: &Services, id: String) -> Result<(), CoreError> {
    let paths = paths(s);
    let sessions = super::sessions::live_gui_sessions(&super::sessions::journal(s));
    blocking(move || {
        let file = libraries::load(&paths)?;
        if let Some(f) = file.folder(&id).filter(|f| !f.is_default())
            && let Some(r) = sessions.iter().find(|r| uses(r, f))
        {
            return Err(CoreError::conflict(format!(
                "{} is running and uses this library folder. Quit it first.",
                r.title
            ))
            .with_detail(format!("library folder {id}")));
        }
        // The store refuses a folder that still has installed games (and the default folder, and
        // an unknown id) under its lock, in words that name no folder id; the id goes in `detail`.
        libraries::remove(&paths, &id).map_err(|e| {
            let e = CoreError::from(e);
            // A refusal's detail is its message again; a disk error's names what failed.
            let detail = match e.detail.as_deref() {
                Some(d) if d != e.message => format!("library folder {id}: {d}"),
                _ => format!("library folder {id}"),
            };
            e.with_detail(detail)
        })?;
        Ok(())
    })
    .await
}

/// Whether a live session uses `folder`: a session in the Steam prefix (it maps every folder), or
/// one whose prefix maps a drive inside the folder (a DRM-free title's `d:`).
fn uses(r: &wtm_supervisor::journal::SessionRecord, folder: &LibraryFolder) -> bool {
    let meta = &r.installed_prefix.meta;
    if matches!(meta.role, PrefixRole::SteamClient { .. }) {
        return true;
    }
    match &meta.drives {
        wtm_model::DrivePolicy::Scoped { map } => map
            .iter()
            .any(|m| libraries::contains(folder, m.target.as_path())),
        wtm_model::DrivePolicy::Open => false,
    }
}

/// The path behind a `PathRef` this service hands out (`library-folder:<id>`, `volume:<mount>`),
/// for `reveal`; `None` for any other.
pub(crate) fn reveal_path(s: &Services, r: &str) -> Result<Option<PathBuf>, CoreError> {
    if let Some(id) = r.strip_prefix(FOLDER_REF) {
        let file = libraries::load(&paths(s))?;
        return Ok(file.folder(id).map(libraries::folder_dir));
    }
    if let Some(mount) = r.strip_prefix(VOLUME_REF) {
        let p = PathBuf::from(mount);
        let ok =
            p.is_absolute() && wtm_sys::diskspace::volume(&p).is_ok_and(|v| v.mount_point == p);
        return Ok(ok.then_some(p));
    }
    Ok(None)
}

/// Registers the compiled catalog's pins for `paths`' data root (`wtm_store::space::set_pinned`):
/// the store's eviction before a refused job never evicts a pinned archive, and evicts nothing
/// at all for a root without pins. `storage purge archives` registers them; Core's
/// `artifacts::open_store_at` calls this once per root (contract-changes "M4: WP-4.10" R1), so the
/// preflight's eviction runs from the first job.
pub(crate) fn register_pins(paths: &Paths) -> Result<(), CoreError> {
    let pins = wtm_fetch::spec::pins(wtm_catalog::compiled()?.catalog())
        .into_iter()
        .map(|(_, sha)| sha)
        .collect();
    wtm_store::space::set_pinned(paths.data(), pins);
    Ok(())
}

// ---- pausing downloads while playing (contracts C9, decision 17) ----------------------------

/// How often the watcher resumes held downloads whose pause settled after the last game ended.
const WATCH_TICK: Duration = Duration::from_millis(250);

/// How often, while a game runs, the watcher counts the live sessions again: an edge can go
/// missing (a game another process started ends, and no event of it reaches this core). While it
/// holds downloads it also reads the setting again then, so switching it off lets them go. A
/// launch that fails after `Starting` sends its own end edge (`sessions::start_spawn_with`, R10).
#[cfg(not(test))]
const RECOUNT: Duration = Duration::from_secs(5);
#[cfg(test)]
const RECOUNT: Duration = Duration::from_millis(300);

/// A download this process paused for a running game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Held {
    /// Its pause took effect (`Interrupted { error: None }`).
    settled: bool,
    /// It ran or ended since its pause settled (resumed, paused again, cancelled, finished): it
    /// is no longer this process's to resume.
    touched: bool,
}

/// What this process paused on one data root.
#[derive(Debug, Default)]
struct Hold {
    /// A game runs: set by the first game's edge whatever the setting says (and by an automatic
    /// start that finds a game), cleared when none runs. Until then no edge pauses again, so a
    /// download the user starts or resumes meanwhile keeps running.
    playing: bool,
    /// The setting was on when last read during this play: held downloads stay held. Off lets
    /// them go while games still run (dialog 7, "Resume right away").
    keep: bool,
    jobs: BTreeMap<JobId, Held>,
    /// A watcher runs for the root.
    watching: bool,
}

fn holds() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Hold>> {
    static HOLDS: Mutex<BTreeMap<PathBuf, Hold>> = Mutex::new(BTreeMap::new());
    HOLDS.lock().unwrap_or_else(|p| p.into_inner())
}

/// One turn at a time: the hook spawns one task per edge, the watcher counts and resumes, and an
/// automatic start holds its job, so the count taken last is the one acted on last, and no
/// resume runs into a game whose edge is being handled. Every write of `Hold.playing` is under it.
fn turn() -> &'static tokio::sync::Mutex<()> {
    static TURN: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    TURN.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// The live GUI sessions of the data root `root` now (the journal, across processes).
async fn count_live(root: &Path) -> usize {
    let j = wtm_supervisor::journal::FileJournal::at_data_root(root);
    tokio::task::spawn_blocking(move || super::sessions::live_gui_sessions(&j).len())
        .await
        .unwrap_or(0)
}

/// `Settings.pause_downloads_while_playing`, on when it cannot be read (its default).
async fn pause_setting(s: &Services) -> bool {
    super::system::settings_get(s)
        .await
        .map_or(true, |x| x.pause_downloads_while_playing)
}

/// A session started or ended (M4 contracts C9; the core's `SessionsHook` calls it on each
/// `Starting` and `Exited` edge). The rule, decided on 2026-11-22 (decision 17, "By hand runs,
/// automatic waits", and dialog 7), with `Settings.pause_downloads_while_playing` (on by default):
///
/// - **The first game pauses the downloads that run.** When a GUI session runs and none did,
///   every running download job (`jobs::pausable`: they keep what they fetched) is paused for the
///   game (`JobManager::pause_held`, so it reads "Paused while you play"). The root is marked
///   playing even when nothing runs, or the setting is off, so later edges while games run
///   pause nothing: a download the user starts or resumes during play runs (by hand runs).
///   A download the user cancelled or paused by hand that is still stopping is left to them:
///   `pause_held` refuses it, so a cancel stays a cancel and nothing brings it back by itself.
/// - **What starts by itself waits.** A job the core starts or resumes without a user command
///   calls [`defer_while_playing`]: while the setting is on and a game runs, it is held too.
/// - **The last game resumes them**, each once its pause has settled (`Interrupted`), unless it
///   ran or ended since (the user resumed or paused it by hand, cancelled it, or it finished).
///   One still stopping when a new first game starts stays held for that game too.
/// - **The setting switched off during play** lets the held downloads go within [`RECOUNT`]
///   (resumed as at the last game's end); a first game with the setting off lets go of holds
///   left from a game that just ended. **Switched on during play**, it pauses nothing that
///   runs; automatic starts from then on wait (Core's reading of dialog 7).
/// - **The latest state wins.** Each call counts the live sessions again under one turn (the
///   hook's own count, `_running`, was taken before), and while a game runs a watcher counts
///   again every [`RECOUNT`], so a missing end edge still ends the play.
///
/// Known limits (Core's readings, contract-changes "M4: follow-up downloads-during-play"): "Stop
/// X and start Y" is a last-game edge then a first-game edge, so a download the user resumed
/// during X is paused again when Y starts. A game another process (the CLI) started sends this
/// core no edge, but it is counted: the next edge here, or an automatic start, sees it. Holds do
/// not survive a quit: the rows are left `Interrupted` for a Resume by hand. Downloads the Steam
/// client makes by itself are not jobs, and nothing here pauses them.
pub(crate) async fn sessions_changed(s: &Services, _running: usize) {
    let _turn = turn().lock().await;
    let on = pause_setting(s).await;
    let running = count_live(&s.root.data).await;
    if running == 0 {
        if let Some(h) = holds().get_mut(&s.root.data) {
            h.playing = false;
        }
        resume_settled(&s.jobs, &s.root.data);
        return;
    }
    mark_playing(s, on);
}

/// The first running game's edge: marks the root playing, starts the watcher, and, with the
/// setting `on`, pauses the running download jobs and holds them. With it off, holds left from
/// a game that just ended are let go. Under the turn.
fn mark_playing(s: &Services, on: bool) {
    let root = s.root.data.clone();
    let start_watcher = {
        let mut holds = holds();
        let h = holds.entry(root.clone()).or_default();
        if h.playing {
            return;
        }
        h.playing = true;
        h.keep = on;
        !std::mem::replace(&mut h.watching, true)
    };
    // The watcher's sink is on the bus before any pause can settle.
    if start_watcher {
        watch(s.clone(), root.clone());
    }
    if !on {
        resume_settled(&s.jobs, &root);
        return;
    }
    let candidates: Vec<JobId> = s
        .jobs
        .snapshot()
        .into_iter()
        .filter(|j| matches!(j.state, JobState::Queued | JobState::Running { .. }))
        .filter(|j| crate::jobs::pausable(j.kind))
        .map(|j| j.id)
        .collect();
    // Downloads still held from a game that just ended stay held for this one too.
    if let Some(h) = holds().get_mut(&root) {
        for id in &candidates {
            h.jobs.insert(*id, Held::default());
        }
    }
    for id in candidates {
        match s.jobs.pause_held(id) {
            Ok(()) => tracing::info!(job = %id, "paused a download while a game runs"),
            // Refused: the user's own cancel or pause is still stopping it (theirs wins: it is
            // never held, so nothing resumes it by itself), or it ended meanwhile.
            Err(_) => {
                if let Some(h) = holds().get_mut(&root) {
                    h.jobs.remove(&id);
                }
            }
        }
    }
}

/// The seam for every job the core starts or resumes **without a user command** (decision 17:
/// "one that starts by itself waits until the last game ends"). Call it right after
/// `JobManager::start` or `resume`. While the setting is on and a game runs (counted across
/// processes), it pauses the job for the game and holds it until the last game ends, or until
/// the user resumes it, and answers `true`; otherwise the job runs and it answers `false`. A job
/// the user started (`artifact_install`, `onboard`, `steam_install`, `job_resume`, from the app
/// or the CLI) never calls it: by hand runs.
///
/// No caller in M4: every download the core runs today starts from a user command. A future
/// automatic starter (an update scheduler, a resume at start-up) that does not call it runs
/// during play.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn defer_while_playing(s: &Services, job: JobId) -> bool {
    let _turn = turn().lock().await;
    if !pause_setting(s).await || count_live(&s.root.data).await == 0 {
        return false;
    }
    let root = s.root.data.clone();
    let start_watcher = {
        let mut holds = holds();
        let h = holds.entry(root.clone()).or_default();
        h.playing = true;
        h.keep = true;
        h.jobs.insert(job, Held::default());
        !std::mem::replace(&mut h.watching, true)
    };
    if start_watcher {
        watch(s.clone(), root.clone());
    }
    match s.jobs.pause_held(job) {
        Ok(()) => {
            tracing::info!(job = %job, "an automatic download waits for the running game");
            true
        }
        Err(_) => {
            if let Some(h) = holds().get_mut(&root) {
                h.jobs.remove(&job);
            }
            false
        }
    }
}

/// When no game runs, or the setting was switched off: resumes each held download whose pause
/// settled and that nobody touched since, and lets go of the touched ones and of any that is
/// gone. One still stopping stays held until its pause settles (the watcher calls this again).
/// Under the turn, so no game's first edge comes between the check and the resume.
fn resume_settled(jobs: &crate::jobs::JobManager, root: &Path) {
    let (held, why): (Vec<(JobId, Held)>, &str) = {
        let holds = holds();
        match holds.get(root) {
            Some(h) if !h.playing || !h.keep => (
                h.jobs.iter().map(|(id, x)| (*id, *x)).collect(),
                if h.playing {
                    "the setting was switched off"
                } else {
                    "the last game ended"
                },
            ),
            _ => return,
        }
    };
    let mut done = Vec::new();
    let mut refused = Vec::new();
    for (id, x) in held {
        let state = jobs.state(id);
        let gone = state.as_ref().is_none_or(JobState::is_terminal);
        if x.touched || gone {
            done.push((id, x));
        } else if x.settled {
            if matches!(state, Some(JobState::Interrupted { error: None })) {
                match jobs.resume(id) {
                    Ok(_) => tracing::info!(job = %id, why, "resumed a download held for a game"),
                    Err(e) => {
                        tracing::warn!(job = %id, error = %e, "a paused download did not resume");
                        refused.push(id);
                    }
                }
            }
            done.push((id, x));
        }
    }
    // An entry that changed meanwhile (an event, or a new game holding the job again) stays for
    // the next call.
    if let Some(h) = holds().get_mut(root) {
        for (id, x) in done {
            if h.jobs.get(&id) == Some(&x) {
                h.jobs.remove(&id);
            }
        }
    }
    // Nothing resumes these by themselves now: they read "Interrupted" again.
    for id in refused {
        jobs.unhold(id);
    }
}

/// Follows what becomes of the held downloads of one data root (job events on the bus).
struct HoldSink {
    root: PathBuf,
}

impl wtm_model::EventSink for HoldSink {
    fn emit(&self, e: wtm_model::CoreEvent) {
        use wtm_model::JobEvent as J;
        let wtm_model::CoreEvent::Job(e) = e else {
            return;
        };
        let (job, settles, runs) = match &e {
            // A pause for a game settled. Without `held` it is the user's own pause (clicked
            // while the game's was still stopping) or an `unhold`: not ours to resume.
            J::Interrupted {
                job,
                error: None,
                held,
            } => (*job, *held, false),
            J::Step { job, .. } | J::Progress { job, .. } => (*job, false, true),
            J::Interrupted { job, .. }
            | J::Finished { job, .. }
            | J::Failed { job, .. }
            | J::Cancelled { job } => (*job, false, false),
            _ => return,
        };
        let mut holds = holds();
        let Some(x) = holds.get_mut(&self.root).and_then(|h| h.jobs.get_mut(&job)) else {
            return;
        };
        if settles && !x.settled {
            x.settled = true;
        } else if x.settled || !runs {
            // Paused again after a resume, running again, or ended: not ours any more. A step
            // before the pause settled is the body still running down.
            x.touched = true;
        }
    }
}

/// While a game runs on the root, or it holds paused downloads: counts the live sessions again
/// every [`RECOUNT`] while a game runs (reading the setting again then while it holds any), and
/// resumes the held ones once their pause settles after the last game ended or the setting was
/// switched off. It ends, and leaves the bus, once no game runs and it holds nothing.
fn watch(s: Services, root: PathBuf) {
    let sink = s
        .bus
        .add(std::sync::Arc::new(HoldSink { root: root.clone() }));
    tokio::spawn(async move {
        let mut counted = Instant::now();
        loop {
            tokio::time::sleep(WATCH_TICK).await;
            let (playing, holding) = holds()
                .get(&root)
                .map_or((false, false), |h| (h.playing, !h.jobs.is_empty()));
            let recount = playing && counted.elapsed() >= RECOUNT;
            if recount || holding {
                let _turn = turn().lock().await;
                if recount {
                    counted = Instant::now();
                    let ended = count_live(&root).await == 0;
                    // The setting matters only for what is held; an automatic start reads it
                    // itself.
                    let keep = if !ended && holding {
                        Some(pause_setting(&s).await)
                    } else {
                        None
                    };
                    if let Some(h) = holds().get_mut(&root) {
                        if ended {
                            h.playing = false;
                        } else if let Some(keep) = keep {
                            h.keep = keep;
                        }
                    }
                }
                resume_settled(&s.jobs, &root);
            }
            let idle = {
                let mut holds = holds();
                let h = holds.entry(root.clone()).or_default();
                let idle = h.jobs.is_empty() && !h.playing;
                if idle {
                    h.watching = false;
                }
                idle
            };
            if idle {
                s.bus.remove(sink);
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests;
