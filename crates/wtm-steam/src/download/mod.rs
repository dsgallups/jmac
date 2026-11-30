//! Downloaders (`SteamDownloader`, ARCHITECTURE §12.2 step 6) and the per-app lock (step 7).
//!
//! - [`SteamroomDownloader`] (the default, `steam.toml` `downloader.default`): PICS, depot
//!   selection, manifests and chunk download as one cancellable, resumable job, with no second
//!   login (it uses our QR token). Its protocol work goes through the [`DepotBackend`] seam,
//!   implemented by [`SteamroomBackend`] (steamroom-client: a CM logon with our token or
//!   anonymous, depot keys, manifest request codes, the SteamPipe CDN, delta patching). The
//!   logon with our token is R4, first proven in M2 (WP-2.2 task 3); the anonymous path is proven
//!   against Valve (`wtm-it` `steam_web_steamroom_*`, app 1007). The depot choice, the result and
//!   the progress are ours and are tested here against fake backends, and the backend against a
//!   fake CM and CDN that serve real encrypted chunks.
//! - [`DepotDownloader`] (the fallback): the DepotDownloader 3.4.0 arm64 binary as a subprocess,
//!   with `HOME=steam/accounts/<acct8>/dd-home` (0700, created only while it is the downloader).
//!
//! Both write into `request.dest` (`<library>/steamapps/common/<installdir>`) and honour
//! `language` and `branch`. `DepotRequest.dlc` (the DLC appids to install; a depot of another DLC
//! is left out): steamroom applies it in [`select_depots`] and skips a requested DLC depot the
//! account has no licence for; DepotDownloader applies it through an explicit `-depot` list
//! computed from PICS when its config has a [`crate::pics::PicsSource`], and otherwise installs
//! its own choice, which is every owned DLC (the core sends such a request only for `--dlc all`).
//! A manifest-only request lists the files and writes nothing there (the pre-download scan,
//! §10.1).

mod depotdownloader;
mod steamroom;

pub use depotdownloader::{
    DdManifest, DepotDownloader, DepotDownloaderConfig, QrSink, cleanup_dd_state,
    parse_dd_manifest, read_depot_config, write_depot_config,
};
pub use steamroom::{DepotCdn, SteamCdn, SteamroomBackend};

use crate::pics::{AppInfo, SelectedDepot, select_depots};
use async_trait::async_trait;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use wtm_model::{
    Bytes, CoreError, DepotRequest, DepotResult, DownloaderCaps, DownloaderKind, InstalledDepot,
    JobCx, SteamDownloader,
};

/// One file of a depot manifest (paths relative to the install dir, `/`-separated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    /// Lowercase hex SHA-1 of the whole file, when known.
    pub sha1: Option<String>,
    pub is_dir: bool,
}

/// A depot manifest's file list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepotManifest {
    pub depot: u32,
    pub gid: String,
    pub files: Vec<ManifestFile>,
}

impl DepotManifest {
    /// Bytes on disk (files only).
    pub fn total_size(&self) -> u64 {
        self.files
            .iter()
            .filter(|f| !f.is_dir)
            .map(|f| f.size)
            .sum()
    }
}

/// The protocol side of steamroom: PICS, manifests, chunks.
#[async_trait]
pub trait DepotBackend: Send + Sync {
    /// PICS app info for `appid`.
    async fn app_info(&self, appid: u32) -> Result<AppInfo, CoreError>;
    /// The manifest of one selected depot; `None` when the account has no licence for the
    /// depot (an unowned DLC: its depot key is refused).
    async fn manifest(
        &self,
        appid: u32,
        depot: &SelectedDepot,
        branch: &str,
    ) -> Result<Option<DepotManifest>, CoreError>;
    /// Downloads one depot's files into `dest` (delta against what is there: a file that matches
    /// the manifest's SHA-1 is skipped, a file that does not keeps its good chunks), calling
    /// `on_bytes(n)` as bytes land (a file already right counts as landed). A cancel ends it
    /// promptly, also while the files already there are being hashed. Returns what was fetched
    /// from the network.
    async fn download(
        &self,
        appid: u32,
        manifest: &DepotManifest,
        dest: &Path,
        cx: &JobCx,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<Fetched, CoreError>;
}

/// What one depot download fetched from the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fetched {
    pub bytes: u64,
    /// Chunks fetched (a chunk already correct on disk is not fetched).
    pub chunks: u64,
}

/// steamroom-client with our QR token: the default downloader.
pub struct SteamroomDownloader {
    backend: Arc<dyn DepotBackend>,
}

impl SteamroomDownloader {
    pub fn new(backend: Arc<dyn DepotBackend>) -> SteamroomDownloader {
        SteamroomDownloader { backend }
    }

    pub const CAPS: DownloaderCaps = DownloaderCaps {
        kind: DownloaderKind::Steamroom,
        delta_updates: true,
        resumable: true,
        manifest_only: true,
        dlc: true,
        branches: true,
        needs_client: false,
        extra_login: false,
    };
}

/// Every file path of `manifests`, sorted, without directories.
pub fn file_list(manifests: &[DepotManifest]) -> Vec<String> {
    let mut v: Vec<String> = manifests
        .iter()
        .flat_map(|m| m.files.iter().filter(|f| !f.is_dir).map(|f| f.path.clone()))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Refuses a manifest path that would escape the install dir.
pub fn safe_relative(path: &str) -> Result<PathBuf, CoreError> {
    let p = Path::new(path);
    let ok = !path.is_empty()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !ok {
        return Err(CoreError::integrity(format!(
            "a depot manifest names an unsafe path {path:?}"
        )));
    }
    Ok(p.to_path_buf())
}

#[async_trait]
impl SteamDownloader for SteamroomDownloader {
    fn caps(&self) -> DownloaderCaps {
        Self::CAPS
    }

    async fn install(&self, r: &DepotRequest, cx: &JobCx) -> Result<DepotResult, CoreError> {
        cx.check_cancelled()?;
        let branch = r.branch.as_deref().unwrap_or("public");
        let info = self.backend.app_info(r.appid).await?;
        let sel = select_depots(
            &info,
            r.platform,
            r.arch,
            &r.language,
            r.branch.as_deref(),
            &r.dlc,
        )?;
        for (depot, why) in &sel.skipped {
            tracing::debug!(appid = r.appid, depot, ?why, "depot not selected");
        }
        let mut manifests = Vec::with_capacity(sel.depots.len());
        for d in &sel.depots {
            cx.check_cancelled()?;
            let Some(m) = self.backend.manifest(r.appid, d, branch).await? else {
                if let Some(dlc) = d.dlcappid {
                    // DLC "all by default" names every DLC of the app; only owned ones install.
                    tracing::info!(appid = r.appid, depot = d.depot, dlc, "DLC not owned");
                    continue;
                }
                return Err(CoreError::unsupported(format!(
                    "this Steam account has no licence for depot {} of app {}",
                    d.depot, r.appid
                )));
            };
            for f in &m.files {
                safe_relative(&f.path)?;
            }
            manifests.push(m);
        }
        let installed_depots: Vec<InstalledDepot> = manifests
            .iter()
            .map(|m| InstalledDepot {
                depot: m.depot,
                manifest: m.gid.clone(),
                size: Bytes(m.total_size()),
            })
            .collect();
        let buildid = info.buildid(r.branch.as_deref());
        if r.manifest_only {
            return Ok(DepotResult {
                appid: r.appid,
                buildid,
                installed_depots,
                bytes_downloaded: Bytes(0),
                files: Some(file_list(&manifests)),
            });
        }
        let dest = r.dest.as_path();
        std::fs::create_dir_all(dest).map_err(|e| {
            CoreError::internal("cannot create the install folder").with_detail(e.to_string())
        })?;
        let total: u64 = manifests.iter().map(DepotManifest::total_size).sum();
        let done = Arc::new(AtomicU64::new(0));
        cx.progress.bytes("download", 0, Some(total));
        let mut fetched = 0u64;
        for m in &manifests {
            cx.check_cancelled()?;
            let progress = cx.progress.clone();
            let d = done.clone();
            let on_bytes = move |n: u64| {
                let now = d.fetch_add(n, Ordering::Relaxed) + n;
                progress.bytes("download", now.min(total), Some(total));
            };
            fetched += self
                .backend
                .download(r.appid, m, dest, cx, &on_bytes)
                .await?
                .bytes;
        }
        cx.progress.bytes("download", total, Some(total));
        Ok(DepotResult {
            appid: r.appid,
            buildid,
            installed_depots,
            bytes_downloaded: Bytes(fetched),
            files: None,
        })
    }
}

/// What `SteamVerify` found and repaired (§12.2 step 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VerifyReport {
    pub depots: u32,
    /// Files the manifests list (directories left out).
    pub files: u64,
    /// Chunks that did not match their manifest hash (or were missing) and were fetched again.
    pub bad_chunks: u64,
    /// Bytes fetched to repair them.
    pub refetched: u64,
}

/// Re-hashes an installed app against its depot manifests and re-fetches only what is bad
/// (`SteamVerify`, §12.2 step 14). The caller holds the app's [`AppLock`].
#[async_trait]
pub trait SteamVerifier: Send + Sync {
    /// `depots` are the acf's `InstalledDepots` (the manifests that were installed, so an update
    /// published since is not applied by a verify); `dest` is the install folder.
    async fn verify(
        &self,
        appid: u32,
        depots: &[InstalledDepot],
        dest: &Path,
        branch: Option<&str>,
        cx: &JobCx,
    ) -> Result<VerifyReport, CoreError>;
}

#[async_trait]
impl SteamVerifier for SteamroomDownloader {
    async fn verify(
        &self,
        appid: u32,
        depots: &[InstalledDepot],
        dest: &Path,
        branch: Option<&str>,
        cx: &JobCx,
    ) -> Result<VerifyReport, CoreError> {
        cx.check_cancelled()?;
        if depots.is_empty() {
            return Err(CoreError::not_found(format!(
                "app {appid}'s app manifest lists no installed depot to verify"
            )));
        }
        if !dest.is_dir() {
            return Err(CoreError::not_found(format!(
                "app {appid}'s install folder {} is missing; install it again",
                dest.display()
            )));
        }
        let branch = branch.unwrap_or("public");
        let mut manifests = Vec::with_capacity(depots.len());
        for d in depots {
            cx.check_cancelled()?;
            let sel = SelectedDepot {
                depot: d.depot,
                manifest: d.manifest.clone(),
                size: Some(d.size.0),
                dlcappid: None,
            };
            let m = self
                .backend
                .manifest(appid, &sel, branch)
                .await?
                .ok_or_else(|| {
                    CoreError::unsupported(format!(
                        "this Steam account has no licence for depot {} of app {appid}",
                        d.depot
                    ))
                })?;
            for f in &m.files {
                safe_relative(&f.path)?;
            }
            manifests.push(m);
        }
        let total: u64 = manifests.iter().map(DepotManifest::total_size).sum();
        let done = Arc::new(AtomicU64::new(0));
        cx.progress.bytes("verify", 0, Some(total));
        let mut r = VerifyReport {
            depots: u32::try_from(manifests.len()).unwrap_or(u32::MAX),
            ..VerifyReport::default()
        };
        for m in &manifests {
            cx.check_cancelled()?;
            r.files += m.files.iter().filter(|f| !f.is_dir).count() as u64;
            let progress = cx.progress.clone();
            let d = done.clone();
            let on_bytes = move |n: u64| {
                let now = d.fetch_add(n, Ordering::Relaxed) + n;
                progress.bytes("verify", now.min(total), Some(total));
            };
            let f = self.backend.download(appid, m, dest, cx, &on_bytes).await?;
            r.bad_chunks += f.chunks;
            r.refetched += f.bytes;
        }
        cx.progress.bytes("verify", total, Some(total));
        Ok(r)
    }
}

/// `locks/steamapp-<appid>.lock`: every writer of an app's files holds it, so the Windows client
/// and a steamroom job never write the same game at once (§12.2 step 7). An exclusive `flock`,
/// released on drop (and by the kernel if the process dies).
#[derive(Debug)]
pub struct AppLock {
    _file: File,
    path: PathBuf,
}

impl AppLock {
    /// `$DATA/locks/steamapp-<appid>.lock`.
    pub fn path(data: &Path, appid: u32) -> PathBuf {
        data.join("locks").join(format!("steamapp-{appid}.lock"))
    }

    /// Takes the lock or fails `Busy` at once (another job or the client is writing the game).
    pub fn try_acquire(data: &Path, appid: u32) -> Result<AppLock, CoreError> {
        let path = Self::path(data, appid);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| {
                CoreError::internal("cannot create the locks folder").with_detail(e.to_string())
            })?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| {
                CoreError::internal("cannot open the app lock").with_detail(e.to_string())
            })?;
        match file.try_lock() {
            Ok(()) => Ok(AppLock { _file: file, path }),
            Err(std::fs::TryLockError::WouldBlock) => Err(CoreError::busy(format!(
                "app {appid} is being written by another job or the Steam client"
            ))),
            Err(std::fs::TryLockError::Error(e)) => {
                Err(CoreError::internal("cannot lock the app").with_detail(e.to_string()))
            }
        }
    }

    pub fn lock_path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests;
