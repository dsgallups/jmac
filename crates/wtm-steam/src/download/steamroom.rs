//! steamroom-client as the [`DepotBackend`] and a [`PicsSource`] (ARCHITECTURE §12.2 steps 4
//! and 6).
//!
//! [`SteamroomBackend`] asks the account's CM session ([`CmApi`]: our refresh token, or
//! anonymous) for PICS app info, depot keys and manifest request codes, fetches manifests and
//! chunks through [`DepotCdn`] (Steam's SteamPipe CDN: [`SteamCdn`]), and downloads with
//! steamroom-client's `DepotJob`:
//! - **resume and delta:** a file that already matches the manifest's SHA-1 is skipped, and a
//!   file that is there but wrong keeps its unchanged chunks; a file the previous manifest of the
//!   depot had and the new one lacks is removed (the file list is kept in
//!   `steam/accounts/<acct8>/steamroom/depots/<depot>.json`, never a secret, and always lists the
//!   depot's whole manifest);
//! - **the pre-pass** ([`prepass`]): what is already right on disk is decided before
//!   steamroom-client runs, on a blocking thread that checks the job's token between 1 MiB reads,
//!   and steamroom-client is handed only the entries that are not (none: it is not run). Its own
//!   verify mode hashes every file synchronously inside the async download, so a Verify Files of
//!   an intact game could not be cancelled until the whole game was hashed. It runs for installs,
//!   updates and resumes too, where the files already there were hashed the same way;
//! - **staging:** files are assembled in `<dest>/.DepotDownloader/staging` and renamed into place
//!   (the install job removes `.DepotDownloader/` afterwards, `cleanup_dd_state`);
//! - **integrity:** every chunk's SHA-1 and Adler-32, then every file's SHA-1, are checked by
//!   steamroom-client; manifest paths that leave the install dir and symlinks that point out of
//!   it are refused before anything is written;
//! - **DLC:** a depot whose key the CM refuses (`DepotAccessDenied`) is not owned:
//!   [`DepotBackend::manifest`] answers `None` and the downloader skips it if it is a DLC's;
//! - **bounds:** each CM request, manifest and chunk has a deadline; cancellation drops the job
//!   between chunks, and the chunk fetches it already started stop at the token too, so nothing
//!   keeps downloading into the staging folder after the job has ended. Three things inside
//!   steamroom-client 0.3.0 still go on to the end of one file after a cancel (nothing of ours
//!   can stop them; only files that are wrong, or linked, get there):
//!   - **a linked path** (one the pre-pass left unread because it is or passes a symlink): the
//!     job then runs in steamroom-client's verify mode, whose `file_matches` hashes it, and each
//!     other file of the job that has the manifest's size, synchronously inside the download
//!     future, so the cancel is seen only after the file being hashed;
//!   - **`plan_reuse`**, for a file being repaired or updated: it reads and SHA-1s the file's old
//!     chunks (at their place, in the installed copy, anywhere in the old install) synchronously
//!     before the first await, so a cancel waits until that file's chunks are all checked;
//!   - **`CopyFrom`**: the reusable chunks of that file are copied into its staging file in one
//!     `spawn_blocking` pass, which dropping the job does not stop, so after the job has ended
//!     `cancelled` the copy goes on until that file's reusable chunks are all written.
//!
//! App info is cached for [`PICS_TTL`], so the install job's PICS lookup and the downloader's
//! share one CM round trip.

mod prepass;

use super::{DepotBackend, DepotManifest, Fetched, ManifestFile};
use crate::auth::cm::CmApi;
use crate::pics::{AppInfo, PicsSource, SelectedDepot, parse_pics_buffer};
use async_trait::async_trait;
use bytes::Bytes;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use steamroom::cdn::{CdnClient, CdnServerPool};
use steamroom::depot::manifest::DepotManifest as SrManifest;
use steamroom::depot::{ChunkId, DepotId, DepotKey, ManifestId};
use steamroom::enums::DepotFileFlags;
use steamroom_client::download::{BoxError, ChunkFetcher, DepotJob, DownloadError};
use steamroom_client::event::DownloadEvent;
use wtm_model::{Bytes as Size, CancellationToken, CoreError, JobCx, SteamAccountRef};

/// How long fetched app info is reused.
pub const PICS_TTL: Duration = Duration::from_secs(10 * 60);
/// One manifest download from the CDN.
pub const MANIFEST_DEADLINE: Duration = Duration::from_secs(120);
/// One chunk download (~1 MiB) from the CDN; steamroom-client retries a failed chunk 5 times.
pub const CHUNK_DEADLINE: Duration = Duration::from_secs(60);
/// Chunks in flight per depot.
pub const MAX_DOWNLOADS: usize = 8;
/// How long a cancelled download waits for the pre-pass to stop at its next read before it
/// returns anyway (the pre-pass only reads; a stalled disk read must not hold the job).
pub const PREPASS_STOP: Duration = Duration::from_secs(1);

/// Where manifests and chunks come from.
#[async_trait]
pub trait DepotCdn: Send + Sync {
    /// A depot manifest as Steam serves it (file names may still be encrypted).
    async fn manifest(
        &self,
        depot: u32,
        gid: u64,
        request_code: u64,
    ) -> Result<SrManifest, CoreError>;
    /// One chunk as the CDN serves it (encrypted and compressed).
    async fn chunk(&self, depot: u32, chunk: &ChunkId) -> Result<Bytes, CoreError>;
}

/// Steam's SteamPipe CDN: the servers the CM lists for our cell, rotated on failure.
pub struct SteamCdn {
    cm: Arc<dyn CmApi>,
    client: CdnClient,
    pool: tokio::sync::OnceCell<CdnServerPool>,
}

impl SteamCdn {
    pub fn new(cm: Arc<dyn CmApi>) -> Result<SteamCdn, CoreError> {
        let client = CdnClient::new().map_err(|e| {
            CoreError::internal("cannot set up the download client").with_detail(e.to_string())
        })?;
        Ok(SteamCdn {
            cm,
            client,
            pool: tokio::sync::OnceCell::new(),
        })
    }

    async fn pool(&self) -> Result<&CdnServerPool, CoreError> {
        self.pool
            .get_or_try_init(|| async { self.cm.cdn_servers().await.map(CdnServerPool::new) })
            .await
    }
}

fn cdn_error(what: &str, e: &steamroom::Error) -> CoreError {
    match e {
        steamroom::Error::Manifest(_) => {
            CoreError::integrity(format!("Steam sent a {what} jmac cannot read"))
                .with_detail(e.to_string())
        }
        _ => CoreError::network(format!("the {what} download failed; try again"))
            .with_detail(e.to_string()),
    }
}

#[async_trait]
impl DepotCdn for SteamCdn {
    async fn manifest(
        &self,
        depot: u32,
        gid: u64,
        request_code: u64,
    ) -> Result<SrManifest, CoreError> {
        let pool = self.pool().await?;
        let raw = tokio::time::timeout(
            MANIFEST_DEADLINE,
            self.client.download_manifest_pooled(
                pool,
                DepotId(depot),
                ManifestId(gid),
                request_code,
                None,
            ),
        )
        .await
        .map_err(|_| {
            CoreError::timeout(format!(
                "the manifest of depot {depot} did not arrive within {} s",
                MANIFEST_DEADLINE.as_secs()
            ))
        })?
        .map_err(|e| cdn_error("depot manifest", &e))?;
        steamroom_client::manifest::parse_cdn_manifest(&raw).map_err(|e| {
            CoreError::integrity(format!("the manifest of depot {depot} is not readable"))
                .with_detail(e.to_string())
        })
    }

    async fn chunk(&self, depot: u32, chunk: &ChunkId) -> Result<Bytes, CoreError> {
        let pool = self.pool().await?;
        let (server, wait) = pool.pick();
        if !wait.is_zero() {
            tokio::time::sleep(wait.min(Duration::from_secs(30))).await;
        }
        match tokio::time::timeout(
            CHUNK_DEADLINE,
            self.client
                .download_chunk(server, DepotId(depot), chunk, None),
        )
        .await
        {
            Ok(Ok(b)) => {
                pool.report_success(server);
                Ok(b)
            }
            Ok(Err(e)) => {
                let retry_after = match &e {
                    steamroom::Error::CdnStatus { retry_after, .. } => {
                        retry_after.map(Duration::from_secs)
                    }
                    _ => None,
                };
                pool.report_failure(server, retry_after);
                Err(cdn_error("chunk", &e))
            }
            Err(_) => {
                pool.report_failure(server, None);
                Err(CoreError::timeout(format!(
                    "a chunk of depot {depot} did not arrive within {} s",
                    CHUNK_DEADLINE.as_secs()
                )))
            }
        }
    }
}

/// steamroom-client's chunk fetcher over a [`DepotCdn`], counting the bytes and chunks fetched.
/// After a cancel it fails at once ([`cancelled_fetch`]): steamroom-client spawns a file's chunk
/// fetches as tasks of their own, which dropping the job does not stop, so they would otherwise
/// go on downloading the rest of the file into the staging folder. It stops the fetches only:
/// the work steamroom-client does on disk for the current file is not stopped by a cancel (its
/// verify-mode hash of a linked path, `plan_reuse` hashing the old chunks of a file being
/// repaired or updated, the `CopyFrom` pass copying them into the staging file) and runs to the
/// end of that file (the module's **bounds**).
struct Fetcher {
    cdn: Arc<dyn DepotCdn>,
    fetched: Arc<AtomicU64>,
    chunks: Arc<AtomicU64>,
    cancel: CancellationToken,
}

impl ChunkFetcher for Fetcher {
    fn fetch_chunk(
        &self,
        depot_id: DepotId,
        chunk_id: &ChunkId,
    ) -> impl Future<Output = Result<Bytes, BoxError>> + Send {
        let (cdn, fetched, chunks, id, cancel) = (
            self.cdn.clone(),
            self.fetched.clone(),
            self.chunks.clone(),
            chunk_id.clone(),
            self.cancel.clone(),
        );
        async move {
            let b = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(cancelled_fetch()),
                r = cdn.chunk(depot_id.0, &id) => r.map_err(|e| Box::new(e) as BoxError)?,
            };
            fetched.fetch_add(b.len() as u64, Ordering::Relaxed);
            chunks.fetch_add(1, Ordering::Relaxed);
            Ok(b)
        }
    }
}

/// The fetcher's answer once the job is cancelled. steamroom-client retries a failed fetch 5 times
/// with a back-off (7.5 s in all) but waits a 503's `Retry-After` instead, so with `0` the tasks
/// it left behind end at once rather than sleeping through their retries holding the staging
/// file open. Nobody reads the error: the job has already ended `cancelled`.
fn cancelled_fetch() -> BoxError {
    Box::new(steamroom::Error::CdnStatus {
        status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
        retry_after: Some(0),
    })
}

/// What the last download of a depot into a folder left there (for the next delta).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct InstalledFiles {
    dest: PathBuf,
    gid: String,
    files: Vec<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The steamroom [`DepotBackend`] and [`PicsSource`].
pub struct SteamroomBackend {
    cm: Arc<dyn CmApi>,
    cdn: Arc<dyn DepotCdn>,
    state: Option<PathBuf>,
    max_downloads: usize,
    info: Mutex<HashMap<u32, (Instant, AppInfo)>>,
    keys: Mutex<HashMap<(u32, u32), Option<DepotKey>>>,
    manifests: Mutex<HashMap<(u32, String), Arc<SrManifest>>>,
    /// Called on the pre-pass's thread after each read with the bytes read (tests pace and count
    /// the pre-pass with it).
    on_read: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    /// steamroom-client jobs run (tests: a depot already right runs none).
    #[cfg(test)]
    jobs: AtomicU64,
}

impl SteamroomBackend {
    pub fn new(cm: Arc<dyn CmApi>, cdn: Arc<dyn DepotCdn>) -> SteamroomBackend {
        SteamroomBackend {
            cm,
            cdn,
            state: None,
            max_downloads: MAX_DOWNLOADS,
            info: Mutex::new(HashMap::new()),
            keys: Mutex::new(HashMap::new()),
            manifests: Mutex::new(HashMap::new()),
            on_read: None,
            #[cfg(test)]
            jobs: AtomicU64::new(0),
        }
    }

    /// Tests: `f(n)` after each read of the pre-pass.
    #[cfg(test)]
    pub(crate) fn with_read_hook(mut self, f: Arc<dyn Fn(u64) + Send + Sync>) -> SteamroomBackend {
        self.on_read = Some(f);
        self
    }

    /// Tests: the steamroom-client jobs run so far.
    #[cfg(test)]
    pub(crate) fn jobs_run(&self) -> u64 {
        self.jobs.load(Ordering::Relaxed)
    }

    /// Steam's CDN over `cm`'s server list.
    pub fn steam(cm: Arc<dyn CmApi>) -> Result<SteamroomBackend, CoreError> {
        let cdn = Arc::new(SteamCdn::new(cm.clone())?);
        Ok(SteamroomBackend::new(cm, cdn))
    }

    /// `steam/accounts/<acct8>/steamroom`: the per-depot file lists of the last download (delta
    /// removal of files a new manifest dropped). Without it a delta never removes files.
    pub fn with_state_dir(mut self, dir: impl Into<PathBuf>) -> SteamroomBackend {
        self.state = Some(dir.into());
        self
    }

    async fn key(&self, appid: u32, depot: u32) -> Result<Option<DepotKey>, CoreError> {
        if let Some(k) = lock(&self.keys).get(&(appid, depot)) {
            return Ok(k.clone());
        }
        let k = self.cm.depot_key(appid, depot).await?;
        lock(&self.keys).insert((appid, depot), k.clone());
        Ok(k)
    }

    fn installed_path(&self, depot: u32) -> Option<PathBuf> {
        self.state
            .as_ref()
            .map(|d| d.join("depots").join(format!("{depot}.json")))
    }

    fn read_installed(&self, depot: u32, dest: &Path) -> Option<InstalledFiles> {
        let p = self.installed_path(depot)?;
        let rec: InstalledFiles = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
        (rec.dest == dest).then_some(rec)
    }

    fn write_installed(&self, depot: u32, rec: &InstalledFiles) -> Result<(), CoreError> {
        let Some(p) = self.installed_path(depot) else {
            return Ok(());
        };
        let io = |e: std::io::Error| {
            CoreError::internal("cannot record the downloaded depot").with_detail(e.to_string())
        };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = p.with_extension("json.tmp");
        let body = serde_json::to_vec_pretty(rec).map_err(|e| {
            CoreError::internal("cannot record the downloaded depot").with_detail(e.to_string())
        })?;
        std::fs::write(&tmp, body).map_err(io)?;
        std::fs::rename(&tmp, &p).map_err(io)
    }

    /// [`prepass::check`] and [`prepass::fix_exec`] on a blocking thread, reporting the files
    /// already right through `on_bytes` as it finds them. A cancel returns once the pass has
    /// stopped at its next read, or after [`PREPASS_STOP`].
    async fn prepass(
        &self,
        sr: &Arc<SrManifest>,
        dest: &Path,
        cx: &JobCx,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<prepass::Checked, CoreError> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<u64>();
        let (sr, dest, cancel, hook) = (
            sr.clone(),
            dest.to_path_buf(),
            cx.cancel.clone(),
            self.on_read.clone(),
        );
        let mut pass = tokio::task::spawn_blocking(move || {
            let on_read = |n: u64| {
                if let Some(h) = &hook {
                    h(n);
                }
            };
            let checked = prepass::check(
                &sr.files,
                &dest,
                &cancel,
                &mut |n| {
                    let _ = tx.send(n);
                },
                &on_read,
            )?;
            prepass::fix_exec(&checked.exec, &cancel)?;
            Ok::<_, CoreError>(checked)
        });
        let joined = loop {
            tokio::select! {
                biased;
                () = cx.cancel.cancelled() => {
                    let _ = tokio::time::timeout(PREPASS_STOP, &mut pass).await;
                    return Err(CoreError::cancelled());
                }
                Some(n) = rx.recv() => on_bytes(n),
                r = &mut pass => break r,
            }
        };
        while let Ok(n) = rx.try_recv() {
            on_bytes(n);
        }
        joined.map_err(|e| {
            CoreError::internal("the check of the installed files failed")
                .with_detail(e.to_string())
        })?
    }

    /// One steamroom-client job: `job.todo` (the entries the pre-pass left), removing
    /// `job.dropped`.
    async fn run_job(
        &self,
        job: Job,
        dest: &Path,
        fetcher: Arc<Fetcher>,
        cx: &JobCx,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<(), CoreError> {
        #[cfg(test)]
        self.jobs.fetch_add(1, Ordering::Relaxed);
        let Job {
            depot,
            key,
            todo,
            verify,
            dropped,
        } = job;
        let sizes: HashMap<String, u64> = todo
            .files
            .iter()
            .map(|f| (f.filename.clone(), f.size))
            .collect();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut builder = DepotJob::builder()
            .depot_id(DepotId(depot))
            .depot_key(key)
            .install_dir(dest.to_path_buf())
            .verify(verify)
            .max_downloads(self.max_downloads)
            .event_sender(tx);
        if let Some(dropped) = dropped {
            builder = builder.old_manifest_files(dropped);
        }
        let job = builder.build().map_err(|e| {
            CoreError::internal("cannot set up the depot download").with_detail(e.to_string())
        })?;
        let progress = |ev: DownloadEvent| match ev {
            DownloadEvent::ChunkCompleted { bytes } => on_bytes(bytes),
            // Already correct on disk (steamroom-client's own check of a linked path): done.
            DownloadEvent::FileSkipped { filename } => {
                on_bytes(sizes.get(&filename).copied().unwrap_or(0));
            }
            _ => {}
        };
        let run = job.download(&todo, fetcher);
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                biased;
                () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                r = &mut run => break r,
                Some(ev) = rx.recv() => progress(ev),
            }
        };
        while let Ok(ev) = rx.try_recv() {
            progress(ev);
        }
        result.map(|_| ()).map_err(|e| download_error(depot, &e))
    }
}

/// What steamroom-client is given for one depot after the pre-pass.
struct Job {
    depot: u32,
    key: DepotKey,
    /// The entries that are not right on disk (a manifest of part of the depot).
    todo: SrManifest,
    /// steamroom-client's own verify mode: only when the pre-pass left a linked path unread;
    /// every other entry in `todo` is known not to be right.
    verify: bool,
    /// Files of the previous manifest that the whole new one lacks.
    dropped: Option<Vec<String>>,
}

/// A symlink in a depot must stay inside the install dir.
fn check_link(path: &str, target: &str) -> Result<(), CoreError> {
    let t = target.replace('\\', "/");
    let escapes =
        t.starts_with('/') || t.split('/').any(|c| c == "..") || t.chars().nth(1) == Some(':');
    if escapes {
        return Err(CoreError::integrity(format!(
            "a depot manifest links {path:?} outside the install folder"
        )));
    }
    Ok(())
}

/// Our view of a steamroom manifest (paths `/`-separated).
fn to_ours(depot: u32, gid: &str, m: &SrManifest) -> Result<DepotManifest, CoreError> {
    let mut files = Vec::with_capacity(m.files.len());
    for f in &m.files {
        let path = f.normalized_path().trim_matches('/').to_owned();
        if let Some(t) = &f.link_target {
            check_link(&path, t)?;
        }
        let flags = DepotFileFlags::from_bits_retain(f.flags);
        files.push(ManifestFile {
            sha1: f
                .sha_content
                .filter(|s| s.iter().any(|&b| b != 0))
                .map(hex::encode),
            size: f.size,
            is_dir: flags.is_directory(),
            path,
        });
    }
    Ok(DepotManifest {
        depot,
        gid: gid.to_owned(),
        files,
    })
}

fn download_error(depot: u32, e: &steamroom_client::download::DownloadReport) -> CoreError {
    let detail = format!("{e}");
    match e.current_context() {
        DownloadError::Io(io) if io.kind() == std::io::ErrorKind::StorageFull => {
            CoreError::no_space(Size(0), Size(0)).with_detail(detail)
        }
        DownloadError::Sha1Mismatch { .. }
        | DownloadError::ChunkSha1Mismatch { .. }
        | DownloadError::Chunk(_) => CoreError::integrity(format!(
            "a downloaded file of depot {depot} failed its check"
        ))
        .with_detail(detail),
        DownloadError::Fetch { .. } => {
            CoreError::network(format!("the download of depot {depot} failed; try again"))
                .with_detail(detail)
        }
        _ => {
            CoreError::internal(format!("the download of depot {depot} failed")).with_detail(detail)
        }
    }
}

#[async_trait]
impl DepotBackend for SteamroomBackend {
    async fn app_info(&self, appid: u32) -> Result<AppInfo, CoreError> {
        if let Some((at, info)) = lock(&self.info).get(&appid)
            && at.elapsed() < PICS_TTL
        {
            return Ok(info.clone());
        }
        let buf = self.cm.app_info(appid).await?;
        let info = parse_pics_buffer(appid, &buf)?;
        lock(&self.info).insert(appid, (Instant::now(), info.clone()));
        Ok(info)
    }

    async fn manifest(
        &self,
        appid: u32,
        depot: &SelectedDepot,
        branch: &str,
    ) -> Result<Option<DepotManifest>, CoreError> {
        let Some(key) = self.key(appid, depot.depot).await? else {
            return Ok(None);
        };
        let gid: u64 = depot.manifest.parse().map_err(|_| {
            CoreError::integrity(format!(
                "PICS names manifest {:?} for depot {}",
                depot.manifest, depot.depot
            ))
        })?;
        if let Some(m) = lock(&self.manifests).get(&(depot.depot, depot.manifest.clone())) {
            return to_ours(depot.depot, &depot.manifest, m).map(Some);
        }
        let code = self
            .cm
            .manifest_request_code(appid, depot.depot, gid, branch)
            .await?;
        let mut m = self.cdn.manifest(depot.depot, gid, code).await?;
        m.decrypt_filenames(&key).map_err(|e| {
            CoreError::integrity(format!(
                "the file names of depot {} cannot be decrypted",
                depot.depot
            ))
            .with_detail(e.to_string())
        })?;
        if let Some(id) = m.manifest_id
            && id.0 != gid
        {
            return Err(CoreError::integrity(format!(
                "the CDN sent manifest {} for depot {} instead of {gid}",
                id.0, depot.depot
            )));
        }
        let ours = to_ours(depot.depot, &depot.manifest, &m)?;
        lock(&self.manifests).insert((depot.depot, depot.manifest.clone()), Arc::new(m));
        Ok(Some(ours))
    }

    async fn download(
        &self,
        appid: u32,
        manifest: &DepotManifest,
        dest: &Path,
        cx: &JobCx,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<Fetched, CoreError> {
        let depot = manifest.depot;
        let sr = lock(&self.manifests)
            .get(&(depot, manifest.gid.clone()))
            .cloned()
            .ok_or_else(|| {
                CoreError::internal(format!(
                    "depot {depot}'s manifest was not fetched before its download"
                ))
            })?;
        let key = self.key(appid, depot).await?.ok_or_else(|| {
            CoreError::unsupported(format!(
                "this Steam account has no licence for depot {depot} of app {appid}"
            ))
        })?;
        // What is already right on disk, decided off the async runtime (module docs).
        let checked = self.prepass(&sr, dest, cx, on_bytes).await?;
        // A file the previous manifest had and this one lacks is removed. steamroom-client
        // removes what is not in the manifest it is given, which is only part of this one now,
        // so it gets only the files the whole manifest lacks.
        let dropped: Option<Vec<String>> = self
            .read_installed(depot, dest)
            .filter(|o| o.gid != manifest.gid)
            .map(|o| {
                let now: HashSet<String> = sr.files.iter().map(|f| f.normalized_path()).collect();
                o.files.into_iter().filter(|f| !now.contains(f)).collect()
            })
            .filter(|v: &Vec<String>| !v.is_empty());
        let fetched = Arc::new(AtomicU64::new(0));
        let chunks = Arc::new(AtomicU64::new(0));
        if checked.redo.is_empty() && dropped.is_none() {
            tracing::debug!(depot, files = sr.files.len(), "every file already right");
        } else {
            let mut todo = SrManifest::new(
                checked
                    .redo
                    .iter()
                    .filter_map(|&i| sr.files.get(i).cloned())
                    .collect(),
            );
            todo.depot_id = sr.depot_id;
            todo.manifest_id = sr.manifest_id;
            tracing::debug!(
                depot,
                files = sr.files.len(),
                redo = todo.files.len(),
                dropped = dropped.as_ref().map_or(0, Vec::len),
                "steamroom-client job"
            );
            let fetcher = Arc::new(Fetcher {
                cdn: self.cdn.clone(),
                fetched: fetched.clone(),
                chunks: chunks.clone(),
                cancel: cx.cancel.clone(),
            });
            let job = Job {
                depot,
                key,
                todo,
                verify: checked.linked,
                dropped,
            };
            self.run_job(job, dest, fetcher, cx, on_bytes).await?;
        }
        self.write_installed(
            depot,
            &InstalledFiles {
                dest: dest.to_path_buf(),
                gid: manifest.gid.clone(),
                files: sr.files.iter().map(|f| f.normalized_path()).collect(),
            },
        )?;
        Ok(Fetched {
            bytes: fetched.load(Ordering::Relaxed),
            chunks: chunks.load(Ordering::Relaxed),
        })
    }
}

#[async_trait]
impl PicsSource for SteamroomBackend {
    async fn app_info(
        &self,
        appid: u32,
        _account: Option<&SteamAccountRef>,
    ) -> Result<AppInfo, CoreError> {
        DepotBackend::app_info(self, appid).await
    }

    /// One CM request per [`crate::pics::BATCH`] apps not in the 10-minute cache. An app the
    /// batch's answer lacks is asked again on its own ([`DepotBackend::app_info`]): steamroom
    /// 0.3.0 reads only the first `CMsgClientPICSProductInfoResponse` of a split answer, so a
    /// missing app may be one the CM sent later rather than one it does not know.
    async fn app_infos(
        &self,
        appids: &[u32],
        _account: Option<&SteamAccountRef>,
    ) -> Vec<(u32, Result<AppInfo, CoreError>)> {
        let mut got: HashMap<u32, Result<AppInfo, CoreError>> = HashMap::new();
        let mut ask = Vec::new();
        for &a in appids {
            match lock(&self.info).get(&a) {
                Some((at, info)) if at.elapsed() < PICS_TTL => {
                    got.insert(a, Ok(info.clone()));
                }
                _ => ask.push(a),
            }
        }
        'chunks: for chunk in ask.chunks(crate::pics::BATCH) {
            match self.cm.app_infos(chunk).await {
                Ok(bufs) => {
                    let answered = bufs.len();
                    for (a, buf) in bufs {
                        let r = parse_pics_buffer(a, &buf);
                        if let Ok(info) = &r {
                            lock(&self.info).insert(a, (Instant::now(), info.clone()));
                        }
                        got.insert(a, r);
                    }
                    let lost: Vec<u32> = chunk
                        .iter()
                        .copied()
                        .filter(|a| !got.contains_key(a))
                        .collect();
                    tracing::info!(
                        asked = chunk.len(),
                        answered,
                        again = lost.len(),
                        "PICS batch"
                    );
                    for a in lost {
                        let r = DepotBackend::app_info(self, a).await;
                        let stop = r.as_ref().err().is_some_and(CoreError::is_cancellation);
                        got.insert(a, r);
                        if stop {
                            break 'chunks;
                        }
                    }
                }
                Err(e) => {
                    let stop = e.is_cancellation();
                    for a in chunk {
                        got.insert(*a, Err(e.clone()));
                    }
                    if stop {
                        break;
                    }
                }
            }
        }
        appids
            .iter()
            .map(|a| {
                (
                    *a,
                    got.remove(a).unwrap_or_else(|| {
                        Err(CoreError::not_found(format!(
                            "Steam has no app info for app {a}"
                        )))
                    }),
                )
            })
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests;
