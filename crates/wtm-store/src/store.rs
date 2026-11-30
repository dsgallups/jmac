//! `Store`: the artifact store of one data root (ARCHITECTURE §5, §8.1 steps 1, 5 and 7, §8.5).
//!
//! The store is synchronous (blocking file and SQLite I/O); async callers run it in
//! `spawn_blocking`. It is `Send + Sync`: the database connection sits behind a mutex.

use crate::db::{ArtifactRow, IndexState, RefKind, StateDb};
use crate::error::{IoContext as _, Result, StoreError};
use crate::fsutil::{self, RO_EXEC};
use crate::journal::JournalRow;
use crate::locks::{self, LockMode, Locks, ResourceLock};
use crate::paths::Paths;
use crate::receipt::{RECEIPT, Receipt};
use crate::tree::{Damage, TreeManifest};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wtm_model::{
    ArtifactId, ArtifactKind, ArtifactRef, Bytes, Digest, InstalledArtifact, JobId, JobKind,
    JobState, UnixPath,
};

/// §5 "Storage": a writing job refuses when free space minus its estimate falls below this.
pub const RESERVE: Bytes = Bytes::from_gib(5);

/// How long an artifact mutation waits for another job's lock.
pub const ARTIFACT_LOCK_WAIT: Duration = Duration::from_secs(30 * 60);

/// The meta key of the experimental-renderers toggle.
const EXPERIMENTAL_KEY: &str = "experimental_renderers";

/// The lock over `staging/` itself: shared while a staging directory is being created (until its
/// `.lock` is held), exclusive while the startup cleanup looks for leftovers. Without it, a
/// cleanup in another process could delete a directory created a moment before its `.lock`.
const STAGING_RESOURCE: &str = "staging";

/// How long either side waits for the other (both hold it for a few syscalls).
const STAGING_LOCK_WAIT: Duration = Duration::from_secs(10);

type FreeSpace = Box<dyn Fn(&Path) -> Result<u64> + Send + Sync>;

/// Excludes directories from Time Machine ([`Store::apply_exclusions`]).
type ExcludeTool = Box<dyn Fn(&[PathBuf]) -> Result<()> + Send + Sync>;

/// The large roots kept out of Time Machine and Spotlight (§5 "Backups and indexing"), relative
/// to the data root. `prefixes/` (the saves) is never one of them.
pub const EXCLUDED_ROOTS: [&str; 7] = [
    "steam/library",
    "artifacts",
    "downloads",
    "cache",
    "shims",
    "templates",
    "staging",
];

/// The Spotlight marker [`Store::apply_exclusions`] puts in each excluded root.
pub const NEVER_INDEX: &str = ".metadata_never_index";

/// The meta key that lists the excluded roots done (comma-separated), so start-up pays nothing
/// once every root is done.
const EXCLUSIONS_KEY: &str = "storage_exclusions";

/// The deadline of one `tmutil addexclusion` run (it takes about a second per path).
pub const TMUTIL_DEADLINE: Duration = Duration::from_secs(120);

/// How often a read-only store checks whether it can write again.
pub const READ_ONLY_RECHECK: Duration = Duration::from_secs(10);

/// The meta key a read-only store writes to see whether SQLite has room again.
const WRITABLE_PROBE_KEY: &str = "storage_writable_probe";

/// The data roots whose `state.sqlite` reported `SQLITE_FULL` in this process, with when each was
/// last checked (§5 "ENOSPC mid-job"): every `Store` of the root sees it.
fn read_only_roots() -> MutexGuard<'static, BTreeMap<PathBuf, Instant>> {
    static ROOTS: OnceLock<Mutex<BTreeMap<PathBuf, Instant>>> = OnceLock::new();
    ROOTS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Whether `e` is SQLite's "database or disk is full".
fn is_sqlite_full(e: &StoreError) -> bool {
    matches!(e, StoreError::Db(rusqlite::Error::SqliteFailure(f, _))
        if f.code == rusqlite::ErrorCode::DiskFull)
}

/// Places an injected failure (T2 chaos tests); compiled out without `--features failpoints`.
macro_rules! failpoint {
    ($name:literal) => {
        #[cfg(feature = "failpoints")]
        fail::fail_point!($name, |_| Err(StoreError::Injected($name)));
    };
}

/// The artifact store of one data root.
pub struct Store {
    paths: Paths,
    locks: Locks,
    db: Mutex<StateDb>,
    free_space: FreeSpace,
    reserve: Bytes,
    exclude: ExcludeTool,
    read_only_recheck: Duration,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("data", &self.paths.data())
            .field("reserve", &self.reserve)
            .finish_non_exhaustive()
    }
}

/// An installed tree, as its receipt describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub receipt: Receipt,
    pub dir: PathBuf,
    /// `Broken` when the last verify found damage.
    pub state: IndexState,
}

impl Installed {
    pub fn artifact(&self) -> &ArtifactRef {
        &self.receipt.artifact
    }

    /// The planner's view (`InstalledSet.artifacts`).
    pub fn installed_artifact(&self) -> Result<InstalledArtifact> {
        Ok(InstalledArtifact {
            artifact: self.receipt.artifact.clone(),
            kind: self.receipt.kind,
            root: UnixPath::new(&self.dir)
                .map_err(|e| StoreError::invalid("artifact root", e.to_string()))?,
        })
    }
}

/// Something that keeps an artifact from being collected or uninstalled (§5 rule 5).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Referent {
    /// A game, Steam, export or scratch prefix (`prefixes/<id>/wintomac-prefix.toml`).
    Prefix(String),
    /// A settled template (`templates/<id>/wintomac-prefix.toml`).
    Template(String),
    /// An installed runtime whose catalog entry requires this artifact (its dylib provider).
    Requirer(ArtifactId),
    /// A row of `artifact_refs` (a linked export, a pending job, a pin).
    Recorded(RefKind, String),
}

impl std::fmt::Display for Referent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Referent::Prefix(p) => write!(f, "prefix {p}"),
            Referent::Template(t) => write!(f, "template {t}"),
            Referent::Requirer(r) => write!(f, "{r} (requires it)"),
            Referent::Recorded(k, r) => write!(f, "{} {r}", k.as_str()),
        }
    }
}

/// Which artifacts each runtime requires (from the catalog: `runtime.requires[].artifact`).
pub type Requires = BTreeMap<ArtifactId, Vec<ArtifactId>>;

/// What [`Store::startup_cleanup`] removed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CleanupReport {
    /// `staging/*` entries no live job holds.
    pub staging: u32,
    /// Directories under `artifacts/` without a receipt (an interrupted commit).
    pub unmarked: u32,
    /// Temporary files left by an interrupted atomic write.
    pub temp_files: u32,
    /// Journal rows turned `interrupted`.
    pub interrupted: Vec<JobId>,
    /// Leftovers left in place: a `staging/*` entry that is not a directory or holds a mount
    /// point (a crashed D3DMetal import's DMG mount), and anything whose removal failed. None of
    /// them stops the rest of the cleanup; `doctor` still reports the staging ones.
    pub kept: u32,
}

/// What [`Store::uninstall`] or [`Store::gc`] freed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Removal {
    pub removed: Vec<ArtifactRef>,
    pub archives: u32,
    pub freed: Bytes,
}

/// What uninstalling one build would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallPlan {
    pub installed: Installed,
    pub tree_size: Bytes,
    /// The kept archive, if any (removed too).
    pub archive: Option<(PathBuf, Bytes)>,
    /// Empty: removable.
    pub referents: Vec<Referent>,
}

/// A staging directory `staging/<ulid>/`: the extraction root is [`StagingDir::tree`]. While the
/// value lives, `flock` on `<dir>/.lock` marks it as in use, so a concurrent startup cleanup
/// leaves it alone. Dropping it removes the directory; a crash leaves it for the next startup.
#[derive(Debug)]
pub struct StagingDir {
    root: PathBuf,
    lock: Option<File>,
}

impl StagingDir {
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `staging/<ulid>/tree`: what is renamed into `artifacts/` at commit.
    pub fn tree(&self) -> PathBuf {
        self.root.join("tree")
    }

    /// Removes the directory now.
    pub fn discard(mut self) -> Result<()> {
        self.remove()
    }

    fn remove(&mut self) -> Result<()> {
        let r = fsutil::remove_tree(&self.root).map(|_| ());
        if let Some(l) = self.lock.take() {
            let _ = l.unlock();
        }
        r
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        if self.lock.is_some() {
            let _ = self.remove();
        }
    }
}

/// A journaled job: holds `locks/job-<id>.lock` while it runs.
#[derive(Debug)]
pub struct JournalJob {
    pub id: JobId,
    lock: Option<ResourceLock>,
}

impl Store {
    /// Opens the store at `paths` (creating the data root and `state.sqlite`, applying migrations).
    pub fn open(paths: Paths) -> Result<Store> {
        fsutil::ensure_dir(paths.data())?;
        let db = StateDb::open(&paths.state_db())?;
        Ok(Store {
            locks: Locks::new(paths.locks()),
            paths,
            db: Mutex::new(db),
            free_space: Box::new(volume_free),
            reserve: RESERVE,
            exclude: Box::new(tmutil_exclude),
            read_only_recheck: READ_ONLY_RECHECK,
        })
    }

    /// Replaces the free-space probe (tests simulate a full disk).
    pub fn with_free_space(
        mut self,
        f: impl Fn(&Path) -> Result<u64> + Send + Sync + 'static,
    ) -> Store {
        self.free_space = Box::new(f);
        self
    }

    /// Replaces the 5 GB reserve (tests).
    pub fn with_reserve(mut self, reserve: Bytes) -> Store {
        self.reserve = reserve;
        self
    }

    /// Replaces `tmutil addexclusion` (tests).
    pub fn with_exclusion_tool(
        mut self,
        f: impl Fn(&[PathBuf]) -> Result<()> + Send + Sync + 'static,
    ) -> Store {
        self.exclude = Box::new(f);
        self
    }

    /// Replaces how often a read-only store checks whether it can write again (tests).
    pub fn with_read_only_recheck(mut self, every: Duration) -> Store {
        self.read_only_recheck = every;
        self
    }

    /// The reserve every writing job keeps free (§5 "Storage": 5 GB).
    pub fn reserve(&self) -> Bytes {
        self.reserve
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn locks(&self) -> &Locks {
        &self.locks
    }

    /// Runs `f` with the database.
    pub fn with_db<T>(&self, f: impl FnOnce(&StateDb) -> Result<T>) -> Result<T> {
        self.sql(f)
    }

    fn db(&self) -> MutexGuard<'_, StateDb> {
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Runs `f` with the database. `SQLITE_FULL` turns the data root read-only for this process
    /// (§5 "ENOSPC mid-job"; [`Store::read_only`]).
    fn sql<T>(&self, f: impl FnOnce(&StateDb) -> Result<T>) -> Result<T> {
        let r = f(&self.db());
        if let Err(e) = &r
            && is_sqlite_full(e)
        {
            read_only_roots()
                .entry(self.paths.data().to_path_buf())
                .or_insert_with(Instant::now);
        }
        r
    }

    // ---- space (§5 "Storage") ---------------------------------------------------------------

    /// Free bytes on the data root's volume.
    pub fn free_space(&self) -> Result<Bytes> {
        self.free_at(self.paths.data())
    }

    /// Free bytes on the volume that holds `path` (or its nearest existing ancestor).
    pub fn free_at(&self, path: &Path) -> Result<Bytes> {
        (self.free_space)(path).map(Bytes)
    }

    /// Refuses a job whose estimate would leave less than the reserve free on the data root's
    /// volume, after evicting kept archives that no current pin needs ([`Store::preflight_at`],
    /// [`Store::evict_archives`]).
    pub fn preflight(&self, estimate: Bytes) -> Result<()> {
        self.room_at(self.paths.data(), estimate)
    }

    /// Refuses a job whose estimate would leave less than the reserve free on the volume that
    /// holds `path` (a library folder on an external volume, an installer's target; M4 contracts
    /// B4, estimates in [`crate::space`]): `NoSpace { required: estimate + reserve, available }`.
    ///
    /// Before refusing, when `path` is on the data root's volume, it evicts kept archives
    /// ([`Store::evict_archives`]: oldest `last_used_at` first, never one a current pin needs or
    /// a job holds, and nothing until the root's pins are registered) until the shortfall is
    /// covered, then checks again.
    pub fn preflight_at(&self, path: &UnixPath, estimate: Bytes) -> Result<()> {
        self.room_at(path.as_path(), estimate)
    }

    fn room_at(&self, at: &Path, estimate: Bytes) -> Result<()> {
        let required = estimate.saturating_add(self.reserve);
        let free = self.free_at(at)?;
        if free.0 >= required.0 {
            return Ok(());
        }
        let on_data = wtm_sys::diskspace::same_volume(at, self.paths.data()).unwrap_or(false);
        // An eviction that fails (a full database cannot drop a row) leaves the refusal as it is.
        let evicted = on_data
            && self
                .evict_archives(Bytes(required.0 - free.0))
                .is_ok_and(|r| r.archives > 0);
        if evicted {
            let free = self.free_at(at)?;
            if free.0 >= required.0 {
                return Ok(());
            }
            return Err(StoreError::NoSpace {
                required,
                available: free,
            });
        }
        Err(StoreError::NoSpace {
            required,
            available: free,
        })
    }

    /// Deletes kept archives (`downloads/<sha256>.archive`, the reinstall cache), least recently
    /// used first, until the data root's volume has gained `need` bytes.
    ///
    /// - **Only with pins.** It evicts only once the current catalog's pins are registered for
    ///   the root ([`crate::space::set_pinned`]), and never a pinned one. Until then it evicts
    ///   nothing: any kept archive could be one a pinned build needs, or one the asking job's
    ///   estimate already counted on (onboarding subtracts the archives it keeps).
    /// - **Never one a job holds** (its artifact lock: an install reading it).
    /// - **What the volume gained, not the archives' sizes.** An archive `import-local` adopted is
    ///   an APFS clone of its source, and a local snapshot can hold any file's blocks, so deleting
    ///   one may free nothing. Eviction stops at the first archive that did not free at least half
    ///   its size, rather than empty the cache for nothing.
    ///
    /// Each eviction is logged in `purge_log` as `evict`, with what the volume gained.
    pub fn evict_archives(&self, need: Bytes) -> Result<Removal> {
        let Some(pinned) = crate::space::pinned(self.paths.data()) else {
            return Ok(Removal::default());
        };
        let data = self.paths.data();
        let start = self.free_at(data)?;
        let mut out = Removal::default();
        for row in self.sql(|db| db.archive_uses())? {
            if pinned.contains(&row.sha256) {
                continue;
            }
            let before = self.free_at(data)?;
            let Some(size) = self.drop_archive(&row)? else {
                continue;
            };
            let after = self.free_at(data)?;
            out.archives += 1;
            out.freed = Bytes(after.0.saturating_sub(start.0));
            if out.freed.0 >= need.0 || after.0.saturating_sub(before.0) < size.0 / 2 {
                break;
            }
        }
        if out.archives > 0 {
            self.log_purge("evict", out.archives, out.freed);
        }
        Ok(out)
    }

    /// Deletes the kept archives `pinned` does not name, and the pinned ones last used before
    /// `unused_since` (unix seconds): `storage purge archives` (§5: kept 30 days, unpinned).
    /// Never one whose artifact a job holds.
    pub fn purge_archives(&self, pinned: &BTreeSet<Digest>, unused_since: i64) -> Result<Removal> {
        let mut out = Removal::default();
        for row in self.sql(|db| db.archive_uses())? {
            if pinned.contains(&row.sha256) && row.last_used_at >= unused_since {
                continue;
            }
            if let Some(freed) = self.drop_archive(&row)? {
                out.archives += 1;
                out.freed = out.freed.saturating_add(freed);
            }
        }
        Ok(out)
    }

    /// Deletes one kept archive and its row, unless a job holds its artifact (`None`).
    fn drop_archive(&self, row: &crate::db::ArchiveUse) -> Result<Option<Bytes>> {
        let held = match row.id.parse::<ArtifactId>() {
            Ok(id) => self
                .locks
                .try_acquire(&locks::artifact_resource(&id), LockMode::Exclusive)?
                .map(Some)
                .ok_or(()),
            Err(_) => Ok(None),
        };
        let Ok(_lock) = held else {
            return Ok(None);
        };
        let path = self.paths.download_archive(&row.sha256.to_hex());
        let freed = fsutil::remove_tree(&path)?;
        // The file is what frees the space. A full database may not drop the row; it stays until
        // the next eviction or purge drops it (its file is gone, so that frees nothing).
        match self.sql(|db| db.archive_delete(&row.sha256)) {
            Ok(_) => {}
            Err(e) if is_sqlite_full(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(Some(Bytes(freed)))
    }

    /// Appends a purge to `purge_log` (best effort: a full database must not fail the purge).
    pub fn log_purge(&self, what: &str, removed: u32, freed: Bytes) {
        let row = crate::storage_rows::PurgeLogRow {
            what: what.to_owned(),
            removed,
            freed,
            at: fsutil::unix_now(),
        };
        if let Err(e) = self.sql(|db| db.purge_log_put(&row)) {
            let _ = e;
        }
    }

    /// Whether the core is read-only after `SQLITE_FULL` (§5 "ENOSPC mid-job"; M4 contracts B4,
    /// C9): the job manager then refuses writing jobs. Every `Store` of this data root in this
    /// process sees it. It costs no I/O while the store is writable. While it is read-only, at
    /// most every [`READ_ONLY_RECHECK`] it checks whether the data root's volume has the reserve
    /// free again and SQLite takes a write, and then turns writable again.
    pub fn read_only(&self) -> bool {
        let key = self.paths.data().to_path_buf();
        {
            let mut roots = read_only_roots();
            let Some(checked) = roots.get_mut(&key) else {
                return false;
            };
            if checked.elapsed() < self.read_only_recheck {
                return true;
            }
            *checked = Instant::now();
        }
        let room = self.free_space().is_ok_and(|free| free.0 >= self.reserve.0);
        // A write that needs fresh pages (64 KiB), then a small one in its place.
        let writes = room && {
            let db = self.db();
            db.meta_set(WRITABLE_PROBE_KEY, &"0".repeat(64 * 1024))
                .is_ok()
                && db
                    .meta_set(WRITABLE_PROBE_KEY, &fsutil::unix_now().to_string())
                    .is_ok()
        };
        if writes {
            read_only_roots().remove(&key);
        }
        !writes
    }

    /// Whether some `Store` of the data root `data` in this process saw `SQLITE_FULL` and has not
    /// written since (no I/O, no recheck: [`Store::read_only`] rechecks).
    pub fn read_only_root(data: &Path) -> bool {
        read_only_roots().contains_key(data)
    }

    /// Excludes the large roots ([`EXCLUDED_ROOTS`]) from Time Machine (`tmutil addexclusion`,
    /// the sticky exclusion: no root needed, it travels with the folder) and Spotlight
    /// ([`NEVER_INDEX`]), never `prefixes/`, which hold the saves (§5 "Backups and indexing"; M4
    /// contracts B4, WP-4.10 task 10). A root that does not exist yet is left for a later start;
    /// the roots done are recorded in `meta`, so once every root is done this reads one row and
    /// runs nothing. `tmutil` runs once for all the roots to do, under [`TMUTIL_DEADLINE`].
    pub fn apply_exclusions(&self) -> Result<()> {
        let done: BTreeSet<String> = self
            .sql(|db| db.meta_get(EXCLUSIONS_KEY))?
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let todo: Vec<&str> = EXCLUDED_ROOTS
            .iter()
            .copied()
            .filter(|r| !done.contains(*r))
            .filter(|r| self.paths.data().join(r).is_dir())
            .collect();
        if todo.is_empty() {
            return Ok(());
        }
        let dirs: Vec<PathBuf> = todo.iter().map(|r| self.paths.data().join(r)).collect();
        for d in &dirs {
            let marker = d.join(NEVER_INDEX);
            if !marker.exists() {
                OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .mode(0o644)
                    .open(&marker)
                    .at(&marker)?;
            }
        }
        (self.exclude)(&dirs)?;
        let all: BTreeSet<String> = done
            .into_iter()
            .chain(todo.iter().map(|r| (*r).to_owned()))
            .collect();
        let value = all.into_iter().collect::<Vec<_>>().join(",");
        self.sql(|db| db.meta_set(EXCLUSIONS_KEY, &value))
    }

    // ---- locks ------------------------------------------------------------------------------

    /// The exclusive lock of artifact `id` (every build of it), waiting up to `wait`.
    pub fn lock_artifact(
        &self,
        id: &ArtifactId,
        wait: Duration,
        cancel: &dyn Fn() -> bool,
    ) -> Result<ResourceLock> {
        self.locks.acquire(
            &locks::artifact_resource(id),
            LockMode::Exclusive,
            wait,
            cancel,
        )
    }

    /// Whether some job holds artifact `id` right now.
    pub fn is_locked(&self, id: &ArtifactId) -> Result<bool> {
        self.locks.is_held(&locks::artifact_resource(id))
    }

    // ---- staging and commit (§8.1 steps 5 and 7) ------------------------------------------

    /// A new `staging/<ulid>/` (with its `tree/` created), marked in use. It is created and its
    /// `.lock` taken under the shared `staging` lock, so no cleanup sees it unmarked.
    pub fn staging_dir(&self) -> Result<StagingDir> {
        let _creating = self.locks.acquire(
            STAGING_RESOURCE,
            LockMode::Shared,
            STAGING_LOCK_WAIT,
            &|| false,
        )?;
        let staging = self.paths.staging();
        fsutil::ensure_dir(&staging)?;
        let root = staging.join(ulid());
        fs::create_dir(&root).at(&root)?;
        let lock_path = root.join(".lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&lock_path)
            .at(&lock_path)?;
        lock.try_lock()
            .map_err(|e| StoreError::invalid("staging lock", format!("{e:?}")))?;
        let dir = StagingDir {
            root,
            lock: Some(lock),
        };
        fs::create_dir(dir.tree()).at(dir.tree())?;
        Ok(dir)
    }

    /// Step 7: renames the staging tree into `artifacts/<kind>/<name>-<sha8>`, removes every
    /// write bit (§5 rule 10), writes `receipt.toml` last, then makes the root `0555` and records
    /// the index row. A crash before the receipt leaves an unmarked directory, which
    /// [`Store::startup_cleanup`] deletes. The caller holds the artifact's lock.
    pub fn commit(&self, staging: &StagingDir, receipt: &Receipt) -> Result<Installed> {
        let r = &receipt.artifact;
        if r.id.kind() != receipt.kind {
            return Err(StoreError::invalid(
                "receipt",
                format!("{} is not a {} artifact", r.id, receipt.kind.as_str()),
            ));
        }
        let dest = self.paths.artifact_dir(r);
        let parent = self.paths.artifact_kind_dir(receipt.kind);
        fsutil::ensure_dir(&parent)?;
        if dest.exists() {
            if Receipt::read(&dest)?.is_some() {
                return Err(StoreError::invalid(
                    "commit",
                    format!("{} is already installed", r.id),
                ));
            }
            fsutil::remove_tree(&dest)?;
        }
        failpoint!("store::commit::before_rename");
        fs::rename(staging.tree(), &dest).at(&dest)?;
        fsutil::fsync_dir(&parent)?;
        failpoint!("store::commit::renamed");
        fsutil::make_read_only(&dest, false)?;
        failpoint!("store::commit::read_only");
        receipt.write(&dest)?;
        fs::set_permissions(&dest, Permissions::from_mode(RO_EXEC)).at(&dest)?;
        fsutil::fsync_dir(&parent)?;
        let installed = Installed {
            receipt: receipt.clone(),
            dir: dest,
            state: IndexState::Installed,
        };
        self.index(&installed)?;
        Ok(installed)
    }

    fn index(&self, i: &Installed) -> Result<()> {
        let row = ArtifactRow {
            artifact: i.receipt.artifact.clone(),
            kind: i.receipt.kind,
            dir: self.rel(&i.dir),
            state: i.state,
            size: i.receipt.tree.size,
            installed_at: i.receipt.installed_at,
            verified_at: None,
        };
        self.sql(|db| db.artifact_upsert(&row))
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(self.paths.data())
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    }

    // ---- what is installed ------------------------------------------------------------------

    /// Every committed tree under `artifacts/` (directories with a receipt, one or two levels
    /// below the kind directory), with the index's verify state. Filesystem first: a tree the
    /// index does not know is added to it.
    pub fn installed(&self) -> Result<Vec<Installed>> {
        let rows: BTreeMap<(ArtifactId, Digest), ArtifactRow> = self
            .sql(|db| db.artifact_rows())?
            .into_iter()
            .map(|r| ((r.artifact.id.clone(), r.artifact.sha256), r))
            .collect();
        let mut out = Vec::new();
        for dir in self.receipt_dirs()? {
            let receipt = match Receipt::read(&dir) {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                // A receipt this build cannot read is not ours to judge; skip it.
                Err(StoreError::SchemaTooNew { .. }) | Err(StoreError::Corrupt { .. }) => continue,
                Err(e) => return Err(e),
            };
            let key = (receipt.artifact.id.clone(), receipt.artifact.sha256);
            let state = rows.get(&key).map_or(IndexState::Installed, |r| r.state);
            let i = Installed {
                receipt,
                dir,
                state,
            };
            if !rows.contains_key(&key) {
                self.index(&i)?;
            }
            out.push(i);
        }
        out.sort_by(|a, b| a.receipt.artifact.cmp(&b.receipt.artifact));
        Ok(out)
    }

    /// The installed build `r`, if any.
    pub fn installed_build(&self, r: &ArtifactRef) -> Result<Option<Installed>> {
        let dir = self.paths.artifact_dir(r);
        let Some(receipt) = Receipt::read(&dir)? else {
            return Ok(None);
        };
        if &receipt.artifact != r {
            return Err(StoreError::corrupt(
                Receipt::path(&dir),
                format!("names {}, expected {}", receipt.artifact.id, r.id),
            ));
        }
        let state = self
            .sql(|db| db.artifact_rows())?
            .into_iter()
            .find(|row| &row.artifact == r)
            .map_or(IndexState::Installed, |row| row.state);
        Ok(Some(Installed {
            receipt,
            dir,
            state,
        }))
    }

    /// Every installed build of `id`.
    pub fn installed_builds(&self, id: &ArtifactId) -> Result<Vec<Installed>> {
        Ok(self
            .installed()?
            .into_iter()
            .filter(|i| &i.receipt.artifact.id == id)
            .collect())
    }

    /// Directories under `artifacts/<kind>/` that hold a receipt (depth 1 or 2).
    fn receipt_dirs(&self) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for kind in ArtifactKind::ALL {
            let kdir = self.paths.artifact_kind_dir(kind);
            for d in subdirs(&kdir)? {
                if d.join(RECEIPT).exists() {
                    out.push(d);
                } else {
                    out.extend(
                        subdirs(&d)?
                            .into_iter()
                            .filter(|d2| d2.join(RECEIPT).exists()),
                    );
                }
            }
        }
        Ok(out)
    }

    /// Rebuilds the `artifacts` index rows from the receipts (§5 rule 1). Returns the row count.
    pub fn reindex_artifacts(&self) -> Result<u32> {
        let previous = self.sql(|db| db.artifact_rows())?;
        self.sql(|db| db.artifacts_clear())?;
        let installed = self.installed()?;
        for i in &installed {
            // Keep a known verify verdict for a tree that is still there.
            if let Some(p) = previous.iter().find(|p| p.artifact == i.receipt.artifact) {
                self.sql(|db| db.artifact_set_state(&p.artifact, p.state))?;
            }
        }
        Ok(u32::try_from(installed.len()).unwrap_or(u32::MAX))
    }

    // ---- verify and repair (§8.1 "Integrity", §5 rule 10) ----------------------------------

    /// Re-hashes the tree against its `tree.sha256` and checks that no write bit is set. Records
    /// the verdict in the index (`broken` on any damage).
    pub fn verify(
        &self,
        r: &ArtifactRef,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Damage>> {
        let installed = self
            .installed_build(r)?
            .ok_or_else(|| StoreError::NotInstalled(r.id.to_string()))?;
        let damage = self.verify_installed(&installed, cancel)?;
        let state = if damage.is_empty() {
            IndexState::Installed
        } else {
            IndexState::Broken
        };
        self.index(&Installed { state, ..installed })?;
        self.sql(|db| db.artifact_set_state(r, state))?;
        Ok(damage)
    }

    fn verify_installed(
        &self,
        i: &Installed,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Damage>> {
        let manifest = match TreeManifest::read(&i.dir) {
            Ok(m) => m,
            Err(StoreError::Io { .. }) | Err(StoreError::Corrupt { .. }) => {
                return Ok(vec![Damage::Missing(crate::tree::MANIFEST.into())]);
            }
            Err(e) => return Err(e),
        };
        if manifest.digest() != i.receipt.tree.manifest_sha256 {
            return Ok(vec![Damage::Changed(crate::tree::MANIFEST.into())]);
        }
        let mut damage = manifest.verify(&i.dir, true, cancel)?;
        for f in [RECEIPT, crate::tree::MANIFEST] {
            let p = i.dir.join(f);
            if let Ok(m) = fs::symlink_metadata(&p)
                && std::os::unix::fs::MetadataExt::mode(&m) & 0o222 != 0
            {
                damage.push(Damage::WriteBit(f.into()));
            }
        }
        damage.sort();
        Ok(damage)
    }

    /// Repairs a tree whose only damage is modes (a write bit, a changed executable bit): the
    /// content is intact, so the read-only modes are re-applied. Returns `false` (nothing done)
    /// when the content is damaged; the caller then reinstalls from the kept archive.
    pub fn repair_modes(
        &self,
        r: &ArtifactRef,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool> {
        let installed = self
            .installed_build(r)?
            .ok_or_else(|| StoreError::NotInstalled(r.id.to_string()))?;
        let damage = self.verify_installed(&installed, cancel)?;
        if !damage.iter().all(Damage::is_mode_only) {
            return Ok(false);
        }
        if !damage.is_empty() {
            let manifest = TreeManifest::read(&installed.dir)?;
            fs::set_permissions(&installed.dir, Permissions::from_mode(0o755)).at(&installed.dir)?;
            for e in manifest.entries() {
                let p = installed.dir.join(&e.path);
                let mode = match &e.kind {
                    crate::tree::EntryKind::Dir => RO_EXEC,
                    crate::tree::EntryKind::File { exec, .. } => {
                        fsutil::read_only_mode(false, if *exec { 0o111 } else { 0 })
                    }
                    crate::tree::EntryKind::Symlink { .. } => continue,
                };
                fs::set_permissions(&p, Permissions::from_mode(mode)).at(&p)?;
            }
            for f in [RECEIPT, crate::tree::MANIFEST] {
                let p = installed.dir.join(f);
                fs::set_permissions(&p, Permissions::from_mode(fsutil::RO_FILE)).at(&p)?;
            }
            fs::set_permissions(&installed.dir, Permissions::from_mode(RO_EXEC))
                .at(&installed.dir)?;
        }
        self.sql(|db| db.artifact_set_state(r, IndexState::Installed))?;
        Ok(true)
    }

    /// Removes an installed tree so it can be reinstalled (Repair). The receipt goes first, so a
    /// crash leaves an unmarked directory for the startup cleanup.
    pub fn remove_build(&self, r: &ArtifactRef) -> Result<Bytes> {
        let dir = self.paths.artifact_dir(r);
        if !dir.exists() {
            return Ok(Bytes::ZERO);
        }
        fsutil::restore_writable(&dir)?;
        match fs::remove_file(Receipt::path(&dir)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(StoreError::io(Receipt::path(&dir), e)),
        }
        fsutil::fsync_dir(&dir)?;
        let freed = fsutil::remove_tree(&dir)?;
        self.sql(|db| db.artifact_delete(r))?;
        Ok(Bytes(freed))
    }

    // ---- referents (§5 rule 5) --------------------------------------------------------------

    /// Everything that keeps `r` from being collected or uninstalled: prefixes and templates
    /// bound to it (their `wintomac-prefix.toml` names the runtime, and PrefixLink targets name
    /// trees), installed runtimes that require it, and recorded references.
    pub fn referents(&self, r: &ArtifactRef, requires: &Requires) -> Result<Vec<Referent>> {
        let mut out = BTreeSet::new();
        let dir = self.paths.artifact_dir(r);
        for (referent, meta) in self.prefix_metas()? {
            if meta.binds(r, &dir, requires) {
                out.insert(referent);
            }
        }
        for i in self.installed()? {
            let other = &i.receipt.artifact;
            if other.id != r.id
                && requires
                    .get(&other.id)
                    .is_some_and(|req| req.contains(&r.id))
            {
                out.insert(Referent::Requirer(other.id.clone()));
            }
        }
        let recorded = self.sql(|db| db.refs_of(r))?;
        for (k, v) in recorded {
            out.insert(Referent::Recorded(k, v));
        }
        Ok(out.into_iter().collect())
    }

    /// Records a referent that has no marker file (a linked export, a pending job, a pin).
    pub fn add_ref(&self, r: &ArtifactRef, kind: RefKind, referent: &str) -> Result<()> {
        self.sql(|db| db.ref_add(r, kind, referent))
    }

    pub fn remove_ref(&self, r: &ArtifactRef, kind: RefKind, referent: &str) -> Result<()> {
        self.sql(|db| db.ref_remove(r, kind, referent))
    }

    /// Every committed prefix and template, with what its meta binds.
    fn prefix_metas(&self) -> Result<Vec<(Referent, MetaRefs)>> {
        let mut out = Vec::new();
        for (base, is_template) in [
            (self.paths.templates(), true),
            (self.paths.prefixes(), false),
        ] {
            for d in subdirs(&base)? {
                let p = d.join("wintomac-prefix.toml");
                let Ok(text) = fs::read_to_string(&p) else {
                    continue;
                };
                let name = d
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let referent = if is_template {
                    Referent::Template(name)
                } else {
                    Referent::Prefix(name)
                };
                out.push((referent, MetaRefs::parse(&text)));
            }
        }
        Ok(out)
    }

    // ---- uninstall (§8.5) and GC (§5 rule 5) -----------------------------------------------

    /// What uninstalling `r` would remove, and what blocks it.
    pub fn uninstall_plan(&self, r: &ArtifactRef, requires: &Requires) -> Result<UninstallPlan> {
        let installed = self
            .installed_build(r)?
            .ok_or_else(|| StoreError::NotInstalled(r.id.to_string()))?;
        let tree_size = Bytes(fsutil::tree_size(&installed.dir)?);
        let archive = self.paths.download_archive(&r.sha256.to_hex());
        let archive = fs::metadata(&archive)
            .ok()
            .map(|m| (archive, Bytes(m.len())));
        Ok(UninstallPlan {
            installed,
            tree_size,
            archive,
            referents: self.referents(r, requires)?,
        })
    }

    /// Uninstalls build `r` and its kept archive; refused (`Referenced`) while anything uses it.
    pub fn uninstall(
        &self,
        r: &ArtifactRef,
        requires: &Requires,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Removal> {
        let _lock = self.lock_artifact(&r.id, Duration::from_secs(30), cancel)?;
        let plan = self.uninstall_plan(r, requires)?;
        if !plan.referents.is_empty() {
            return Err(StoreError::Referenced {
                artifact: r.id.to_string(),
                referents: plan.referents.iter().map(ToString::to_string).collect(),
            });
        }
        let mut removal = Removal {
            freed: self.remove_build(r)?,
            removed: vec![r.clone()],
            archives: 0,
        };
        if let Some((path, size)) = plan.archive {
            fsutil::remove_tree(&path)?;
            self.sql(|db| db.archive_delete(&r.sha256))?;
            removal.archives += 1;
            removal.freed = removal.freed.saturating_add(size);
        }
        Ok(removal)
    }

    /// Collects every installed build that is not one of `pins` (the current catalog pins) and
    /// that nothing references, and every download (`.archive`, `.part`) whose digest is neither
    /// pinned nor installed. Never touches a build some job has locked.
    pub fn gc(
        &self,
        pins: &BTreeSet<(ArtifactId, Digest)>,
        requires: &Requires,
    ) -> Result<Removal> {
        let mut removal = Removal::default();
        let installed = self.installed()?;
        for i in &installed {
            let r = &i.receipt.artifact;
            if pins.contains(&(r.id.clone(), r.sha256)) || !self.referents(r, requires)?.is_empty()
            {
                continue;
            }
            let Some(_lock) = self
                .locks
                .try_acquire(&locks::artifact_resource(&r.id), LockMode::Exclusive)?
            else {
                continue;
            };
            removal.freed = removal.freed.saturating_add(self.remove_build(r)?);
            removal.removed.push(r.clone());
        }
        let kept: BTreeSet<Digest> = self
            .installed()?
            .into_iter()
            .map(|i| i.receipt.artifact.sha256)
            .chain(pins.iter().map(|(_, sha)| *sha))
            .collect();
        let kept_sha = |sha: &Digest| kept.contains(sha);
        for f in files_in(&self.paths.downloads())? {
            let name = f
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let Some(hex) = name.split('.').next() else {
                continue;
            };
            let Ok(sha) = Digest::parse_hex(hex) else {
                continue;
            };
            if kept_sha(&sha) {
                continue;
            }
            let size = fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            fsutil::remove_tree(&f)?;
            if name.ends_with(".archive") {
                removal.archives += 1;
                self.sql(|db| db.archive_delete(&sha))?;
            }
            removal.freed = removal.freed.saturating_add(Bytes(size));
        }
        Ok(removal)
    }

    // ---- startup cleanup (§5 rule 3) --------------------------------------------------------

    /// Run when a process opens the data root: deletes `staging/*` directories that no live job
    /// holds (by their `.lock`, [`Store::staging_dir`]), unmarked trees under `artifacts/` whose
    /// artifact is not locked, and temporary files of interrupted atomic writes; turns journal
    /// rows of dead processes `interrupted`. A staging entry that is not a directory or holds a
    /// mount point is never descended into, and an entry that cannot be removed is kept
    /// ([`CleanupReport::kept`]): neither stops the rest of the cleanup.
    pub fn startup_cleanup(&self) -> Result<CleanupReport> {
        let mut report = CleanupReport::default();
        {
            // No staging directory is half-created (dir made, `.lock` not yet held) meanwhile.
            let _scan = self.locks.acquire(
                STAGING_RESOURCE,
                LockMode::Exclusive,
                STAGING_LOCK_WAIT,
                &|| false,
            )?;
            let staging = self.paths.staging();
            for d in entries_in(&staging)? {
                if staging_in_use(&d) {
                    continue;
                }
                // A file is no staging directory of ours, and a directory with a mount inside
                // (an attached DMG) must not be walked: removal would descend into the volume.
                if !is_dir_on_volume_of(&d, &staging) || holds_mount(&d) {
                    report.kept += 1;
                    continue;
                }
                match fsutil::remove_tree(&d) {
                    Ok(_) => report.staging += 1,
                    Err(_) => report.kept += 1,
                }
            }
        }
        for kind in ArtifactKind::ALL {
            let kdir = self.paths.artifact_kind_dir(kind);
            for d in subdirs(&kdir)? {
                if d.join(RECEIPT).exists() {
                    continue;
                }
                let name = d
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                // Only `<name>-<sha8>` directories are trees of ours; a grouping directory
                // (`imported/d3dmetal/`) is left alone.
                let Some(id) = id_of_dir(kind, &name) else {
                    continue;
                };
                if self.is_locked(&id)? {
                    continue;
                }
                match fsutil::remove_tree(&d) {
                    Ok(_) => report.unmarked += 1,
                    Err(_) => report.kept += 1,
                }
            }
        }
        for dir in [self.paths.downloads(), self.paths.data().to_path_buf()]
            .into_iter()
            .chain(ArtifactKind::ALL.map(|k| self.paths.artifact_kind_dir(k)))
        {
            for f in files_in(&dir)? {
                let name = f
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name.starts_with('.') && name.contains(".tmp-") {
                    match fsutil::remove_tree(&f) {
                        Ok(_) => report.temp_files += 1,
                        Err(_) => report.kept += 1,
                    }
                }
            }
        }
        report.interrupted = self.recover_jobs()?;
        Ok(report)
    }

    /// `staging/*` entries right now (what `doctor` reports as `staging_leftovers`).
    pub fn staging_entries(&self) -> Result<u32> {
        Ok(u32::try_from(entries_in(&self.paths.staging())?.len()).unwrap_or(u32::MAX))
    }

    // ---- downloads --------------------------------------------------------------------------

    /// Records a verified archive in `downloads/` (the reinstall cache).
    pub fn register_archive(&self, r: &ArtifactRef, size: u64, source: &str) -> Result<()> {
        self.sql(|db| db.archive_upsert(&r.sha256, r.id.as_str(), size, source))
    }

    // ---- settings ---------------------------------------------------------------------------

    /// The experimental-renderers toggle (`experimental_set`, §10.2).
    pub fn experimental(&self) -> Result<bool> {
        Ok(self.sql(|db| db.meta_get(EXPERIMENTAL_KEY))?.as_deref() == Some("true"))
    }

    pub fn set_experimental(&self, on: bool) -> Result<()> {
        self.sql(|db| db.meta_set(EXPERIMENTAL_KEY, if on { "true" } else { "false" }))
    }

    // ---- the jobs journal -------------------------------------------------------------------

    /// Journals a new job and holds its liveness lock (taken before the row becomes visible).
    pub fn journal_begin(
        &self,
        kind: &JobKind,
        label: &str,
        steps: u16,
        estimate: Option<Bytes>,
    ) -> Result<JournalJob> {
        self.sql(|db| {
            db.conn.execute_batch("BEGIN IMMEDIATE")?;
            let res = (|| {
                let id = db.job_insert(kind, label, steps, estimate)?;
                let lock = self
                    .locks
                    .try_acquire(&job_resource(id), LockMode::Exclusive)?
                    .ok_or_else(|| StoreError::Busy {
                        resource: job_resource(id),
                    })?;
                Ok(JournalJob {
                    id,
                    lock: Some(lock),
                })
            })();
            match res {
                Ok(job) => {
                    db.conn.execute_batch("COMMIT")?;
                    Ok(job)
                }
                Err(e) => {
                    let _ = db.conn.execute_batch("ROLLBACK");
                    Err(e)
                }
            }
        })
    }

    /// A handle on row `id` for its step records, without its liveness lock: the job that holds
    /// that lock passes this to the steps it runs.
    pub fn journal_handle(&self, id: JobId) -> JournalJob {
        JournalJob { id, lock: None }
    }

    /// Takes over an `interrupted` row: its liveness lock, and `queued` again ("Resume"). `Busy`
    /// when a live process runs it, and an error when it is not interrupted: a row is resumed
    /// once.
    pub fn journal_reopen(&self, id: JobId) -> Result<JournalJob> {
        let lock = self
            .locks
            .try_acquire(&job_resource(id), LockMode::Exclusive)?
            .ok_or_else(|| StoreError::Busy {
                resource: job_resource(id),
            })?;
        let row = self.sql(|db| db.job_get(id))?;
        match row {
            Some(row) if matches!(row.state, JobState::Interrupted { .. }) => {
                self.sql(|db| db.job_set_state(id, &JobState::Queued))?;
                Ok(JournalJob {
                    id,
                    lock: Some(lock),
                })
            }
            Some(_) => Err(StoreError::invalid(
                "job",
                format!("{id} is not interrupted"),
            )),
            None => Err(StoreError::NotInstalled(format!("job {id}"))),
        }
    }

    pub fn journal_state(&self, job: &JournalJob, state: &JobState) -> Result<()> {
        self.sql(|db| db.job_set_state(job.id, state))
    }

    /// A `Running` report of job `id`, ignored once the job has finished.
    pub fn journal_running(&self, id: JobId, state: &JobState) -> Result<()> {
        self.sql(|db| db.job_set_running(id, state))
    }

    pub fn journal_step_done(&self, job: &JournalJob, step: u16, label: &str) -> Result<()> {
        self.sql(|db| db.job_step_done(job.id, step, label))
    }

    /// Records the final state and lets the job's lock go.
    pub fn journal_finish(&self, mut job: JournalJob, state: &JobState) -> Result<()> {
        let r = self.sql(|db| db.job_set_state(job.id, state));
        drop(job.lock.take());
        let _ = fs::remove_file(self.locks.path(&job_resource(job.id)));
        r
    }

    pub fn journal_row(&self, id: JobId) -> Result<Option<JournalRow>> {
        self.sql(|db| db.job_get(id))
    }

    /// The `interrupted` rows, oldest first.
    pub fn journal_interrupted(&self) -> Result<Vec<JournalRow>> {
        let mut rows = self.sql(|db| db.jobs_unfinished())?;
        rows.retain(|r| matches!(r.state, JobState::Interrupted { .. }));
        Ok(rows)
    }

    /// Turns `queued`/`running` rows whose process is gone into `interrupted`.
    pub fn recover_jobs(&self) -> Result<Vec<JobId>> {
        let mut out = Vec::new();
        let rows = self.sql(|db| db.jobs_unfinished())?;
        for row in rows {
            if matches!(row.state, JobState::Interrupted { .. }) {
                continue;
            }
            let res = job_resource(row.id);
            let Some(_probe) = self.locks.try_acquire(&res, LockMode::Exclusive)? else {
                continue;
            };
            // The row was read before the probe: a job that finished in between (it records
            // its final state, then drops its lock) keeps that state.
            if !self.sql(|db| db.job_interrupt_unfinished(row.id))? {
                continue;
            }
            let _ = fs::remove_file(self.locks.path(&res));
            out.push(row.id);
        }
        Ok(out)
    }
}

/// `job-<id>`.
fn job_resource(id: JobId) -> String {
    format!("job-{}", id.0)
}

/// What a `wintomac-prefix.toml` binds, read leniently (any schema): the runtime and every
/// PrefixLink target.
#[derive(Debug, Default)]
struct MetaRefs {
    runtime: Option<(String, String)>,
    link_targets: Vec<String>,
}

impl MetaRefs {
    fn parse(text: &str) -> MetaRefs {
        let Ok(v) = text.parse::<toml::Table>() else {
            return MetaRefs::default();
        };
        let runtime = v.get("runtime").and_then(|r| {
            Some((
                r.get("id")?.as_str()?.to_owned(),
                r.get("sha256")?.as_str()?.to_owned(),
            ))
        });
        let link_targets = v
            .get("overlay")
            .and_then(|o| o.get("links"))
            .and_then(|l| l.as_array())
            .map(|links| {
                links
                    .iter()
                    .filter_map(|l| l.get("target")?.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        MetaRefs {
            runtime,
            link_targets,
        }
    }

    fn binds(&self, r: &ArtifactRef, dir: &Path, requires: &Requires) -> bool {
        if let Some((id, sha)) = &self.runtime {
            if id == r.id.as_str() && sha == &r.sha256.to_hex() {
                return true;
            }
            // A prefix of a runtime keeps that runtime's providers (any build of them).
            if let Ok(rt) = id.parse::<ArtifactId>()
                && requires.get(&rt).is_some_and(|req| req.contains(&r.id))
            {
                return true;
            }
        }
        self.link_targets
            .iter()
            .any(|t| Path::new(t).starts_with(dir))
    }
}

/// The artifact id a `<name>-<sha8>` directory under `artifacts/<kind>/` belongs to.
pub fn id_of_dir(kind: ArtifactKind, dir_name: &str) -> Option<ArtifactId> {
    let (name, sha8) = dir_name.rsplit_once('-')?;
    if sha8.len() != 8
        || !sha8
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    ArtifactId::new(format!("{}/{name}", kind.as_str())).ok()
}

fn staging_in_use(dir: &Path) -> bool {
    let Ok(f) = File::open(dir.join(".lock")) else {
        return false;
    };
    matches!(f.try_lock(), Err(TryLockError::WouldBlock))
}

/// Whether `path` is a directory (not a link) on the same volume as `parent`: not a mount point.
fn is_dir_on_volume_of(path: &Path, parent: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (fs::symlink_metadata(path), fs::symlink_metadata(parent)) {
        (Ok(m), Ok(p)) => m.file_type().is_dir() && m.dev() == p.dev(),
        _ => false,
    }
}

/// Whether any directory below `dir` is a mount point (another volume's `st_dev`), without
/// following links or descending into one. An unreadable directory counts as holding one.
fn holds_mount(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else {
            return true;
        };
        for e in rd {
            let Ok(e) = e else {
                return true;
            };
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if !is_dir_on_volume_of(&p, &d) {
                    return true;
                }
                stack.push(p);
            }
        }
    }
    false
}

/// The entries of `dir`, sorted, without the Spotlight marker ([`NEVER_INDEX`]) that
/// [`Store::apply_exclusions`] leaves in `staging/` and `downloads/`.
fn entries_in(dir: &Path) -> Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(rd) => {
            let mut out = Vec::new();
            for e in rd {
                let e = e.at(dir)?;
                if e.file_name() != NEVER_INDEX {
                    out.push(e.path());
                }
            }
            out.sort();
            Ok(out)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(StoreError::io(dir, e)),
    }
}

fn subdirs(dir: &Path) -> Result<Vec<PathBuf>> {
    Ok(entries_in(dir)?
        .into_iter()
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir()))
        .collect())
}

fn files_in(dir: &Path) -> Result<Vec<PathBuf>> {
    Ok(entries_in(dir)?
        .into_iter()
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_dir()))
        .collect())
}

/// Free bytes for unprivileged users on the volume of `path` (or its nearest existing ancestor:
/// a folder about to be made is answered for its parent), through `wtm_sys::diskspace`.
fn volume_free(path: &Path) -> Result<u64> {
    wtm_sys::diskspace::available_bytes(path).map_err(|e| StoreError::io(path, e))
}

/// `tmutil addexclusion <dirs…>` under [`TMUTIL_DEADLINE`].
fn tmutil_exclude(dirs: &[PathBuf]) -> Result<()> {
    let mut args = vec!["addexclusion".to_owned()];
    args.extend(dirs.iter().map(|d| d.to_string_lossy().into_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    wtm_sys::spawn::run_tool("/usr/bin/tmutil", &args, TMUTIL_DEADLINE)
        .map(|_| ())
        .map_err(|e| StoreError::io("/usr/bin/tmutil", std::io::Error::other(e.to_string())))
}

/// A ULID-shaped name (26 Crockford base32 characters: 48 bits of milliseconds, 80 bits of
/// per-process entropy), so staging directories sort by creation time.
pub fn ulid() -> String {
    use std::hash::{BuildHasher as _, Hasher as _};
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ms = u128::from(u64::try_from(now.as_millis()).unwrap_or(u64::MAX) & 0xFFFF_FFFF_FFFF);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    h.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
    h.write_u128(now.as_nanos());
    let r1 = h.finish();
    h.write_u64(r1);
    let r2 = h.finish() & 0xFFFF;
    let value = (ms << 80) | (u128::from(r1) << 16) | u128::from(r2);
    (0..26)
        .rev()
        .map(|i| ALPHABET[((value >> (i * 5)) & 31) as usize] as char)
        .collect()
}

#[cfg(test)]
mod tests;
