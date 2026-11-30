//! The install side of Steam after the download (WP-3.1, ARCHITECTURE §12.2 steps 6–14):
//! uninstall, `SteamVerify`, the scan of an installed title, the dependencies stage, the launch
//! entry and flags the library reads, and the lazy client with its idle stop.
//!
//! - **Uninstall** (job `SteamUninstall`): under the app lock, `wtm_steam::installs::uninstall`
//!   (the acf, the install record, the account's steamroom delta state of the app's depots, and
//!   with `--delete-files` only `steamapps/common/<installdir>`). The game's prefix and saves
//!   stay (removing them is the prefix service's "delete prefix").
//! - **Verify** (job `SteamVerify`): under the app lock and with the record's write mark, the
//!   acf's installed manifests are re-hashed and only bad chunks are fetched again
//!   (`wtm_steam::download::SteamVerifier`: a cancellable SHA-1 pre-pass off the async runtime,
//!   then steamroom-client for what does not match). Offered after an interrupted Steam job or an
//!   unclean shutdown ([`verify_offered`]: a write mark with the app lock free) and from the game
//!   page. A cancelled verify ends `Cancelled` with the app lock released, its staging folder
//!   removed and the write mark kept, so Verify files is offered again.
//! - **Dependencies** ([`dependencies`]): the depot's `_CommonRedist/` installers and
//!   `installscript.vdf` processes, mapped through `catalog/redists.toml`, run silently in the
//!   title's target prefix by `wtm_steam::redist` (snapshot first, registry checks skip what is
//!   there, `AppliedState.redists` records what ran). The target is the library's routing: a
//!   DRM-free title's own prefix (created now from the template, `d:` → its install folder, as the
//!   first launch would), or the Steam prefix. Every step comes after a snapshot, and a served
//!   prefix refuses one, so the stage runs with no server there ([`steam_prep`]): at install it
//!   leaves the Steam prefix alone when that is absent or in use (*pending*), and
//!   [`ensure_dependencies`] finishes it before the launch's Steam gate: it provisions an absent
//!   client and stops an idle one first (the gate then starts it). What the prefix already holds
//!   needs no snapshot, so it never stops a client. The record alone proves nothing, because a
//!   prefix can lose what the record says ran: [`ensure_dependencies`] compares it with the
//!   target prefix's `AppliedState` first. Unknown or not-allowlisted entries whose checks fail
//!   become `needs-redist:<name>` flags ([`flags`]).
//! - **The lazy client** ([`client_host`]): `wtm_steam::client::idle::LazyClient` over the product
//!   client host, for the sessions' Steam gate (contract-changes "WP-3.2" item 2); [`warm_host`]
//!   for a warm, which never provisions; and [`idle_stop`], the 10-minute idle stop
//!   (`Settings.steam_client_idle_timeout_min`), which the app runs.
//! - **A process's last act** ([`stop_idle_client`]; decision 25 (b), finding 24): the client
//!   starts this process has at the Steam gate (a speculative warm's, a Play's) are cancelled, which
//!   stops a client one of them started, and waited for; then the idle rule runs once, waiting for
//!   an idle stop already under way rather than refusing it; then the dev Wine lock is given back,
//!   whatever happened before, within [`QUIT_CLIENT_BOUND`]. The app's quit also cancels those
//!   starts as soon as it begins (the end of [`idle_stop`]).

use super::web::{self, Layout};
use crate::api::{
    AppInstallState, ClientRestart, GameState, JobIdDto, JobResult, PlanTarget,
    STEAM_CLIENT_RESTART_NOTICE, ScanView, SteamUninstallResult, SteamVerifyResult,
};
use crate::jobs::JobLabel;
use crate::services::Services;
use std::collections::BTreeSet;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{
    Bytes, CancellationToken, CoreError, CoreEvent, DosPath, ErrorKind, GameId, InstalledDepot,
    IssueFlag, JobCx, JobKind, LaunchOptions, LibraryEvent, Notice, NoticeCode, NoticeLevel,
    PrefixId, ProcRef, SteamAccountRef, SteamClientHost, SteamClientState, StopMode, StopTarget,
    UnixPath,
};
use wtm_steam::acf::AppManifest;
use wtm_steam::client::StartRequest;
use wtm_steam::client::idle::{LazyClient, Provisioner};
use wtm_steam::download::{AppLock, SteamVerifier, SteamroomDownloader, cleanup_dd_state};
use wtm_steam::installs::{self, DepsState, InstallRecord};
use wtm_steam::redist::{self, Candidate, PrefixRedistHost, RedistReport};
use wtm_supervisor::journal::{FileJournal, SessionJournal as _};
use wtm_supervisor::os::same_start;

/// A copy of the services a job can own (every part is a handle).
pub(super) fn owned(s: &Services) -> Services {
    Services {
        bus: s.bus.clone(),
        jobs: s.jobs.clone(),
        root: s.root.clone(),
        seams: s.seams.clone(),
    }
}

async fn blocking<T, F>(f: F) -> Result<T, CoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("steam task failed: {e}")))?
}

/// The `steamapps` of the library folder `appid` is in (M4 task 5: the first connected folder
/// with its acf, else the folder its install record names, connected or not), else the default
/// folder's, where a new install would go.
pub(crate) fn title_steamapps(data: &Path, appid: u32) -> std::path::PathBuf {
    match super::titles::locate(data, appid) {
        super::titles::Located::Acf(_, s) => s,
        super::titles::Located::Recorded(f) => {
            super::titles::steamapps(&f).unwrap_or_else(|| wtm_model::default_steamapps(data))
        }
        super::titles::Located::Nowhere => wtm_model::default_steamapps(data),
    }
}

/// The library folder `appid` is in ([`title_steamapps`]'s), else the default folder.
fn title_folder(data: &Path, appid: u32) -> Option<wtm_model::LibraryFolder> {
    super::titles::locate(data, appid)
        .folder()
        .cloned()
        .or_else(|| wtm_model::LibraryFolder::default_of(data).ok())
}

/// Refuses to `what` a title whose library folder is not connected (review of WP-4.6): its acf
/// and files are on that disk, so nothing may act as if it were not installed. `Conflict`, with
/// the `DriveNotConnected` notice.
fn refuse_disconnected(s: &Services, appid: u32, what: &str) -> Result<(), CoreError> {
    let located = super::titles::locate(&s.root.data, appid);
    let Some(f) = located.disconnected() else {
        return Ok(());
    };
    super::drive_not_connected(s, f);
    Err(
        super::titles::not_connected(f, &format!("to {what}")).with_detail(format!(
            "steam:{appid} is in the library folder {} ({}), which is not connected",
            f.id, f.root
        )),
    )
}

fn not_installed(appid: u32) -> CoreError {
    CoreError::not_found(format!(
        "app {appid} is not installed; install it from the Steam page"
    ))
    .with_detail(format!("install it with `jmac steam install {appid}`"))
}

/// Holds a title's files for a launch: a job that writes them holds the same lock, so a launch is
/// refused while one runs (the acf says fully installed all through an update or a verify). The
/// launch keeps the lock until its session is journaled, and each job looks for a session again
/// under the lock ([`refuse_running`]), so the two cannot pass each other. It also holds the
/// idle stop off until the launch returns (finding 33): an idle stop already under way ends first
/// (for at most [`IDLE_STOP_WAIT`]), and none starts while the hold lives ([`IdleClient`]).
pub(crate) async fn hold_files(data: &Path, appid: u32) -> Result<LaunchHold, CoreError> {
    let owned_data = data.to_path_buf();
    let files = blocking(move || AppLock::try_acquire(&owned_data, appid))
        .await
        .map_err(|e| {
            if e.kind == ErrorKind::Busy {
                CoreError::busy(format!(
                    "Steam app {appid}'s files are being written: wait for that to finish, then \
                     play"
                ))
            } else {
                e
            }
        })?;
    let idle = idle_hold(data);
    // Counted before the wait on the stop lock: a stop reads the count under that lock, so it
    // either sees this launch and refuses, or it already runs and this launch waits for it.
    idle.launches
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let hold = LaunchHold {
        _files: files,
        idle,
    };
    // A stop already under way ends first; the gate then finds the client stopped and starts it.
    if tokio::time::timeout(IDLE_STOP_WAIT, hold.idle.stop.lock())
        .await
        .is_err()
    {
        tracing::warn!(
            appid,
            "an idle stop of the Steam client outlasted the launch's wait"
        );
    }
    Ok(hold)
}

/// Refuses while a session of `appid` runs: its files must not change under a running game.
/// The check of `steam install` (an update), `verify` and `uninstall`, before the job and again
/// in it, under the app lock.
pub(crate) async fn refuse_running(data: &Path, appid: u32, what: &str) -> Result<(), CoreError> {
    let (data, id) = (data.to_path_buf(), GameId::steam(appid));
    let running = blocking(move || {
        Ok(FileJournal::at_data_root(&data)
            .list()
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.is_live() && r.game.as_ref() == Some(&id)))
    })
    .await?;
    match running {
        Some(r) => Err(CoreError::conflict(format!(
            "{} is running: stop it before you {what}",
            r.title
        ))),
        None => Ok(()),
    }
}

/// Whether a session runs in `prefix` (the sessions journal). A journal that cannot be read counts
/// as one, and says so at `warn`, as `sessions::prefix_live` does: every caller ends a server, stops
/// a client or deletes the prefix only when no session runs there, so not knowing is "leave it".
async fn prefix_in_use(s: &Services, prefix: &PrefixId) -> Result<bool, CoreError> {
    let (journal, p) = (crate::services::sessions::journal(s), prefix.clone());
    let live = blocking(move || {
        Ok(journal
            .list()
            .map(|rows| rows.iter().any(|r| r.is_live() && r.prefix == p)))
    })
    .await?;
    Ok(live.unwrap_or_else(|e| {
        tracing::warn!(
            prefix = %prefix,
            error = %e,
            "the sessions journal could not be read: the prefix counts as in use"
        );
        true
    }))
}

// ---- uninstall ------------------------------------------------------------------------------

/// `steam uninstall <appid> [--delete-files]`: job `SteamUninstall`.
pub(crate) fn uninstall(
    s: &Services,
    appid: u32,
    delete_files: bool,
) -> Result<JobIdDto, CoreError> {
    let l = Layout::of(s);
    let data = s.root.data.clone();
    refuse_disconnected(s, appid, "uninstall it")?;
    if AppManifest::read_from(&title_steamapps(&data, appid), appid)?.is_none()
        && InstallRecord::read(&data, appid).ok().flatten().is_none()
    {
        return Err(not_installed(appid));
    }
    let state = web::read_account(&l)?.map(|r| l.steamroom_state(&r.steam_id));
    let bus = s.bus.clone();
    let services = Arc::new(owned(s));
    let label = if delete_files {
        format!("Uninstall Steam app {appid} and delete its files")
    } else {
        format!("Uninstall Steam app {appid}")
    };
    let kind = JobKind::SteamUninstall {
        appid,
        delete_files,
    };
    let label = crate::services::jobs::titles::label(&data, &kind, label);
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let (data, state, bus) = (data.clone(), state.clone(), bus.clone());
        let services = services.clone();
        async move {
            cx.check_cancelled()?;
            let _lock = AppLock::try_acquire(&data, appid)?;
            // Again under the lock: a launch holds it until its session is journaled.
            refuse_running(&data, appid, "uninstall it").await?;
            let (r, remaining) =
                blocking(move || uninstall_playing(&data, appid, delete_files, state.as_deref()))
                    .await?;
            tracing::info!(appid, ?r, remaining = ?remaining, "uninstalled");
            // Its exes leave the Steam prefix's AppDefaults floor (C15), or follow the copy
            // that plays now.
            floor_one(&services, appid).await;
            bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                ids: vec![GameId::steam(appid)],
            }));
            Ok(JobResult::SteamUninstall(SteamUninstallResult {
                appid,
                deleted_files: r.files,
                library: remaining,
            }))
        }
    });
    Ok(JobIdDto { job })
}

/// The uninstall of the copy that plays (the caller holds the app lock). With no other copy it
/// is `installs::uninstall` (the acf, the record, the steamroom state, the files when asked).
/// With an extra copy in another connected folder (decision 28) only the playing copy's acf (and
/// files when asked) goes; the install record then names the remaining copy's folder and build,
/// so that copy keeps its updates, scan and dependencies and plays. Its language comes from the
/// remaining acf, and its branch too when that acf names one (`BetaKey`, which Valve's client
/// writes and wintomac's own acf does not); otherwise the record keeps its branch and DLC. The
/// steamroom state goes with the files, as in the single-copy uninstall (it is matched to its
/// folder, so it never stands for the remaining copy). Returns the remaining copy's folder.
fn uninstall_playing(
    data: &Path,
    appid: u32,
    delete_files: bool,
    state: Option<&Path>,
) -> Result<(installs::UninstallReport, Option<String>), CoreError> {
    let steamapps = title_steamapps(data, appid);
    let next = super::titles::extra_copies(data, appid).into_iter().next();
    let (Some((f, s, m)), Some(mut record)) =
        (next, InstallRecord::read(data, appid).ok().flatten())
    else {
        let r = installs::uninstall(data, &steamapps, appid, delete_files, state)?;
        return Ok((r, None));
    };
    let gone = AppManifest::read_from(&steamapps, appid)?;
    let mut r = installs::uninstall_copy(&steamapps, appid, delete_files)?;
    if delete_files && let (Some(state), Some(gone)) = (state, &gone) {
        r.depot_state = installs::forget_depot_state(state, gone)?;
    }
    record.library = Some(f.id.clone());
    record.buildid = m.buildid;
    record.installdir = m.installdir.clone();
    if !m.language.is_empty() {
        record.language = m.language.clone();
    }
    if let Some(branch) = AppManifest::read_beta_key(&s, appid) {
        record.branch = Some(branch);
    }
    record.updated_at = web::now_unix();
    record.write(data)?;
    tracing::info!(appid, folder = %f.id, "the remaining copy plays now");
    Ok((r, Some(f.id)))
}

/// `steam uninstall <appid> --library <id> [--delete-files]` (decision 28): removes only the
/// copy in the library folder `folder`, an extra copy that does not play; the install record and
/// the copy that plays stay. Refused before the job for an unknown folder (`NotFound`), a folder
/// that is not connected (`Conflict` and the notice), a folder without a copy (`NotFound`) and
/// the copy that plays (`Conflict`: `steam uninstall <appid>` removes that one). Job
/// `SteamUninstall`.
pub(crate) fn uninstall_copy(
    s: &Services,
    appid: u32,
    folder: &str,
    delete_files: bool,
) -> Result<JobIdDto, CoreError> {
    let data = s.root.data.clone();
    let f = super::titles::folders(&data)
        .into_iter()
        .find(|f| f.id == folder)
        .ok_or_else(|| {
            CoreError::not_found(
                "there is no such library folder; Settings lists the library folders",
            )
            .with_detail(format!(
                "no library folder {folder:?}; `jmac library-folder list` lists them"
            ))
        })?;
    if !super::titles::connected(&f) {
        super::drive_not_connected(s, &f);
        return Err(super::titles::not_connected(&f, "to delete the copy there"));
    }
    copy_to_remove(&data, appid, &f.id)?;
    let services = Arc::new(owned(s));
    let bus = s.bus.clone();
    // The copy in plain words: which folder is in the label only (the app names folders by
    // their location, contract-changes "M4.5: polish" item 1).
    let name = crate::services::jobs::titles::steam(&data, appid);
    let label = if delete_files {
        JobLabel::new(
            format!(
                "Delete the copy of Steam app {appid} in the library folder {}",
                f.id
            ),
            format!("Deleting the extra copy of {name}"),
        )
    } else {
        JobLabel::new(
            format!(
                "Forget the copy of Steam app {appid} in the library folder {}",
                f.id
            ),
            format!("Forgetting the extra copy of {name}"),
        )
    };
    let job = s.jobs.start(
        &JobKind::SteamUninstall {
            appid,
            delete_files,
        },
        label,
        move |cx: JobCx| {
            let (data, bus, services, id) =
                (data.clone(), bus.clone(), services.clone(), f.id.clone());
            async move {
                cx.check_cancelled()?;
                let _lock = AppLock::try_acquire(&data, appid)?;
                // Again under the lock: a launch holds it until its session is journaled.
                refuse_running(&data, appid, "delete a copy of it").await?;
                let (r, playing) = blocking(move || {
                    let (steamapps, playing) = copy_to_remove(&data, appid, &id)?;
                    let r = installs::uninstall_copy(&steamapps, appid, delete_files)?;
                    Ok((r, playing))
                })
                .await?;
                tracing::info!(appid, ?r, playing = %playing, "an extra copy removed");
                floor_one(&services, appid).await;
                bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                    ids: vec![GameId::steam(appid)],
                }));
                Ok(JobResult::SteamUninstall(SteamUninstallResult {
                    appid,
                    deleted_files: r.files,
                    library: Some(playing),
                }))
            }
        },
    );
    Ok(JobIdDto { job })
}

/// The `steamapps` of `appid`'s extra copy in the folder `folder`, and the folder of the copy
/// that plays: `Conflict` when `folder` holds the copy that plays, `NotFound` when it holds none.
fn copy_to_remove(
    data: &Path,
    appid: u32,
    folder: &str,
) -> Result<(std::path::PathBuf, String), CoreError> {
    let copies = super::titles::installed_copies(data, appid);
    let Some((playing, _)) = copies.first() else {
        return Err(not_installed(appid));
    };
    // The app labels folders by their location, never by id: the id goes in `detail`.
    if playing.id == folder {
        return Err(CoreError::conflict(format!(
            "this copy of steam:{appid} is the one that plays: uninstall the game instead"
        ))
        .with_detail(format!(
            "the copy in the library folder {folder}; `jmac steam uninstall {appid}`"
        )));
    }
    copies
        .iter()
        .find(|(f, _)| f.id == folder)
        .map(|(_, s)| (s.clone(), playing.id.clone()))
        .ok_or_else(|| {
            CoreError::not_found(format!("steam:{appid} has no copy in this library folder"))
                .with_detail(format!("library folder {folder}"))
        })
}

// ---- verify ---------------------------------------------------------------------------------

/// A test's verifier per data root (injected cores have none otherwise).
#[cfg(test)]
pub(crate) static TEST_VERIFIER: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Arc<dyn SteamVerifier>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// The verifier: steamroom over the account's CM session in the product.
fn verifier(s: &Services, account: &SteamAccountRef) -> Result<Arc<dyn SteamVerifier>, CoreError> {
    #[cfg(test)]
    if let Some(v) = web::lock(&TEST_VERIFIER).get(&s.root.data) {
        return Ok(v.clone());
    }
    if web::injected(s) {
        return Err(crate::not_implemented(
            "steam verify in a core with injected Steam seams",
            "WP-3.1",
        ));
    }
    let backend = web::product(s)?.steamroom_backend(account)?;
    Ok(Arc::new(SteamroomDownloader::new(backend)))
}

/// `steam verify <appid>`: job `SteamVerify`.
pub(crate) fn verify(s: &Services, appid: u32) -> Result<JobIdDto, CoreError> {
    let l = Layout::of(s);
    let rec = web::need_account(&l)?;
    let account = SteamAccountRef {
        steam_id: rec.steam_id.clone(),
    };
    refuse_disconnected(s, appid, "verify its files")?;
    let steamapps = title_steamapps(&s.root.data, appid);
    let m = AppManifest::read_from(&steamapps, appid)?.ok_or_else(|| not_installed(appid))?;
    if !installs::safe_installdir(&m.installdir) {
        return Err(CoreError::integrity(format!(
            "app {appid}'s app manifest names the install folder {:?}",
            m.installdir
        )));
    }
    let v = verifier(s, &account)?;
    let data = s.root.data.clone();
    let bus = s.bus.clone();
    let label = crate::services::jobs::titles::label(
        &data,
        &JobKind::SteamVerify(appid),
        format!("Verify the files of Steam app {appid}"),
    );
    let job = s
        .jobs
        .start(&JobKind::SteamVerify(appid), label, move |cx: JobCx| {
            let (steamapps, data, v, bus, m) = (
                steamapps.clone(),
                data.clone(),
                v.clone(),
                bus.clone(),
                m.clone(),
            );
            async move {
                cx.check_cancelled()?;
                let _lock = AppLock::try_acquire(&data, appid)?;
                // Again under the lock: a launch holds it until its session is journaled.
                refuse_running(&data, appid, "verify its files").await?;
                let mut record = InstallRecord::read(&data, appid).ok().flatten();
                if let Some(r) = record.as_mut() {
                    r.mark_writing("verify", web::now_unix());
                    r.write(&data)?;
                }
                let depots: Vec<InstalledDepot> = m
                    .installed_depots
                    .iter()
                    .map(|d| InstalledDepot {
                        depot: d.depot,
                        manifest: d.manifest.clone(),
                        size: Bytes(d.size),
                    })
                    .collect();
                let dest = steamapps.join("common").join(&m.installdir);
                let branch = record.as_ref().and_then(|r| r.branch.clone());
                cx.progress.step(1, 1, "verify");
                let r = match v
                    .verify(appid, &depots, &dest, branch.as_deref(), &cx)
                    .await
                {
                    Ok(r) => r,
                    Err(e) if e.is_cancellation() => {
                        // A cancelled repair leaves no half-fetched file in the game's folder
                        // (steamroom-client replaces a file only once it is whole). The write
                        // mark stays, so the game page offers Verify files again.
                        let d = dest.clone();
                        if let Err(c) = blocking(move || cleanup_dd_state(&d)).await {
                            tracing::warn!(appid, error = %c, "staging left after a cancel");
                        }
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                };
                // steamroom-client stages what it fetches again inside the game's folder.
                blocking(move || cleanup_dd_state(&dest)).await?;
                if let Some(mut rec) = record {
                    rec.writing = None;
                    rec.updated_at = web::now_unix();
                    rec.write(&data)?;
                }
                tracing::info!(
                    appid,
                    bad_chunks = r.bad_chunks,
                    refetched = r.refetched,
                    "verified"
                );
                if r.bad_chunks > 0 {
                    bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                        ids: vec![GameId::steam(appid)],
                    }));
                }
                Ok(JobResult::SteamVerify(SteamVerifyResult {
                    appid,
                    bad_chunks: u32::try_from(r.bad_chunks).unwrap_or(u32::MAX),
                    refetched: Bytes(r.refetched),
                }))
            }
        });
    Ok(JobIdDto { job })
}

/// Whether the game page offers Verify files for `appid`: a Steam job writing its files died
/// (a crash or an unclean shutdown left the record's write mark, and the app lock is free).
pub(crate) fn verify_offered(data: &Path, appid: u32) -> bool {
    installs::interrupted(data, appid).unwrap_or(false)
}

// ---- the scan of an installed title -----------------------------------------------------------

/// `steam scan <appid>` (installed): the library's scan of the title's entry and tree.
pub(crate) async fn scan_installed(s: &Services, appid: u32) -> Result<ScanView, CoreError> {
    if AppManifest::read_from(&title_steamapps(&s.root.data, appid), appid)?.is_none() {
        return Err(not_installed(appid));
    }
    let d = crate::services::library::game_get(s, GameId::steam(appid)).await?;
    d.scan
        .ok_or_else(|| CoreError::not_found(format!("app {appid} has no Windows program to scan")))
}

// ---- the dependencies stage -----------------------------------------------------------------

/// What the depot ships, relative to the install folder: every file, and the parsed
/// `installscript.vdf` files (at most 1 MiB each). Bounded like the PE scan's walk.
pub(crate) fn shipped(root: &Path) -> (Vec<String>, Vec<redist::ScriptProcess>) {
    let Ok(ix) = wtm_pe::FileIndex::walk(root, wtm_pe::WalkLimits::default()) else {
        return (Vec::new(), Vec::new());
    };
    let files: Vec<String> = ix.files().map(|e| e.path.clone()).collect();
    let mut scripts = Vec::new();
    for e in ix.files() {
        if !e.lower.ends_with("installscript.vdf") {
            continue;
        }
        let p = root.join(&e.path);
        let small = std::fs::metadata(&p).is_ok_and(|m| m.len() <= 1 << 20);
        let Some(text) = small.then(|| std::fs::read(&p).ok()).flatten() else {
            continue;
        };
        match redist::parse_installscript(&String::from_utf8_lossy(&text)) {
            Ok(mut s) => scripts.append(&mut s),
            Err(err) => tracing::warn!(file = %e.path, error = %err, "installscript.vdf skipped"),
        }
    }
    (files, scripts)
}

/// The redistributables of an installed title, through the compiled catalog.
pub(crate) fn candidates_of(root: &Path) -> Result<Vec<Candidate>, CoreError> {
    let cat = wtm_catalog::compiled().map_err(|e| {
        CoreError::internal("the compiled catalog is broken").with_detail(e.to_string())
    })?;
    let (files, scripts) = shipped(root);
    Ok(redist::candidates(
        &files,
        &scripts,
        &cat.catalog().redists.redists,
    ))
}

/// When the dependencies stage runs: what it may do to the Steam client ([`steam_prep`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// In the install job: nothing starts or stops for it, and a game may be running.
    Install,
    /// Before a launch's Steam gate, which needs the stage done and starts the client itself.
    Launch,
}

/// The pending reason of a title waiting for the Steam prefix to exist.
const NO_STEAM_PREFIX: &str = "the Steam prefix is created at the first launch that needs it; \
                               the redistributables install then";
/// The pending reason of a title whose target prefix a client or a game is using.
const STEAM_PREFIX_IN_USE: &str = "the Steam prefix is in use; the redistributables install \
                                   before the next launch";
/// The pending reason of a DRM-free title whose own prefix runs a game.
const GAME_PREFIX_IN_USE: &str = "a game is running in this title's prefix; the redistributables \
                                  install before the next launch";
/// The pending reason of a title waiting for a client that is starting, updating or showing
/// Valve's login window.
const STEAM_CLIENT_BUSY: &str = "the Steam client is starting or waiting for a login; the \
                                 redistributables install before the next launch";

/// What the stage does about the Steam prefix before its snapshot (a served prefix refuses one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteamPrep {
    /// Go on: no server there, or nothing left that needs a snapshot.
    Ready,
    /// An absent client: provision it (it is stopped afterwards).
    Provision,
    /// An idle client: stop it (the launch's gate starts it again).
    StopClient,
    /// Leave everything as it is and stay pending, with this reason.
    Wait(&'static str),
}

/// What [`steam_prep`] looks at, all of it read without changing anything.
#[derive(Debug, Clone, Copy)]
struct SteamFacts {
    /// The prefix is on disk.
    exists: bool,
    /// A server serves it.
    running: bool,
    /// The client's state: only a `Ready` one is idle; a login window, or a client still
    /// starting, is never stopped (the idle stop's rule).
    state: SteamClientState,
    /// A session runs there, which nothing here may stop.
    in_use: bool,
    /// A step is missing from its `AppliedState`, so the stage must snapshot. Without one nothing
    /// is installed, only `reg query`s run, and those work beside a client or a game.
    snapshot: bool,
}

/// The Steam prefix's state decides ([`SteamPrep`]).
fn steam_prep(stage: Stage, f: SteamFacts) -> SteamPrep {
    match (f.exists, f.running, stage) {
        (false, _, Stage::Launch) if f.snapshot => SteamPrep::Provision,
        (false, _, _) => SteamPrep::Wait(NO_STEAM_PREFIX),
        (true, false, _) => SteamPrep::Ready,
        (true, true, _) if !f.snapshot => SteamPrep::Ready,
        (true, true, Stage::Install) => SteamPrep::Wait(STEAM_PREFIX_IN_USE),
        (true, true, Stage::Launch) if f.in_use => SteamPrep::Wait(STEAM_PREFIX_IN_USE),
        (true, true, Stage::Launch) if f.state == SteamClientState::Ready => SteamPrep::StopClient,
        (true, true, Stage::Launch) => SteamPrep::Wait(STEAM_CLIENT_BUSY),
    }
}

/// A stage that waited: what the record knew stays, with what the wait adds to it. Its checks
/// did not run, so an earlier flag is neither confirmed nor cleared.
fn waited(earlier: DepsState, d: DepsState) -> DepsState {
    let mut needs = earlier.needs;
    for flag in d.needs {
        if !needs.contains(&flag) {
            needs.push(flag);
        }
    }
    DepsState {
        prefix: earlier.prefix,
        steps: d.steps,
        needs,
        retry: d.retry,
        pending: d.pending,
    }
}

/// Runs the dependencies stage of `appid` and records it in the install record (best effort:
/// the caller's install or launch goes on either way). Returns the recorded state. A stage that
/// could not run keeps what the record knew, with its reason as `pending`.
///
/// A title with no record (installed before records existed, or the record was lost) gets none
/// here: a record claims update ownership, which a launch cannot know. Its flags then wait for
/// the next install or update, and its steps are still safe: `AppliedState` holds what ran.
pub(crate) async fn dependencies(s: &Services, appid: u32, stage: Stage, cx: &JobCx) -> DepsState {
    let data = s.root.data.clone();
    let earlier = blocking(move || InstallRecord::read(&data, appid))
        .await
        .ok()
        .flatten()
        .map(|r| r.deps)
        .unwrap_or_default();
    let state = match run_dependencies(s, appid, stage, cx).await {
        Ok(d) if d.pending.is_some() => waited(earlier, d),
        Ok(d) => d,
        Err(e) => {
            if !e.is_cancellation() {
                tracing::warn!(appid, error = %e, "the dependencies stage did not run");
            }
            let why = if e.is_cancellation() {
                "cancelled".to_owned()
            } else {
                e.to_string()
            };
            DepsState {
                pending: Some(why),
                ..earlier
            }
        }
    };
    let data = s.root.data.clone();
    let st = state.clone();
    let kept = blocking(move || match InstallRecord::read(&data, appid)? {
        Some(mut r) => {
            r.deps = st;
            r.write(&data).map(|()| true)
        }
        None => Ok(false),
    })
    .await;
    match kept {
        Ok(true) => {}
        Ok(false) => tracing::debug!(appid, "no install record keeps this dependencies stage"),
        Err(e) => tracing::warn!(appid, error = %e, "the dependencies stage was not recorded"),
    }
    state
}

/// The redistributables `id`'s `AppliedState` holds (a metadata read, no Wine): none for a prefix
/// that is not there.
fn applied_redists(data: &Path, id: &PrefixId) -> BTreeSet<String> {
    let dir = wtm_prefix::layout::prefix_dir(data, id);
    wtm_prefix::layout::read_meta(&dir)
        .ok()
        .flatten()
        .map(|m| m.applied.redists)
        .unwrap_or_default()
}

/// [`dependencies`] for a launch into `target` (the plan's prefix), before the Steam gate. It
/// returns at once, with no Wine, when the record says the stage is done and `target`'s
/// `AppliedState` agrees ([`DepsState::due_in`]): a `prefix reset`, a `steam client rebuild` or a
/// move to another prefix empties that, and the stage runs again. A title with no record has only
/// `AppliedState` to go by, so the stage looks at what its depot ships each time.
pub(crate) async fn ensure_dependencies(
    s: &Services,
    appid: u32,
    target: &PrefixId,
    cx: &JobCx,
) -> DepsState {
    let (data, id) = (s.root.data.clone(), target.clone());
    let facts = blocking(move || {
        let applied = applied_redists(&data, &id);
        Ok((InstallRecord::read(&data, appid)?, applied))
    })
    .await;
    match facts {
        Ok((Some(r), applied)) if !r.deps.due_in(target.as_str(), &applied) => r.deps,
        _ => dependencies(s, appid, Stage::Launch, cx).await,
    }
}

async fn run_dependencies(
    s: &Services,
    appid: u32,
    stage: Stage,
    cx: &JobCx,
) -> Result<DepsState, CoreError> {
    let steamapps = title_steamapps(&s.root.data, appid);
    let folder = title_folder(&s.root.data, appid);
    let m = AppManifest::read_from(&steamapps, appid)?.ok_or_else(|| not_installed(appid))?;
    if !installs::safe_installdir(&m.installdir) {
        return Err(CoreError::integrity(
            "unsafe install folder in the app manifest",
        ));
    }
    let root = steamapps.join("common").join(&m.installdir);
    let found = {
        let root = root.clone();
        blocking(move || candidates_of(&root)).await?
    };
    if found.is_empty() {
        return Ok(DepsState::default());
    }
    let cat = wtm_catalog::compiled().map_err(|e| {
        CoreError::internal("the compiled catalog is broken").with_detail(e.to_string())
    })?;
    let entries = &cat.catalog().redists.redists;
    let verbs = redist_verbs(&found, entries);
    let id = GameId::steam(appid);
    let detail = crate::services::library::game_get(s, id.clone()).await?;
    let steam = detail.summary.needs_steam_client;
    let dos_root = if steam {
        // On the title's own library letter (`<L>:\<subdir>\steamapps\common\<installdir>`).
        DosPath::new(folder.map_or_else(
            || wtm_model::steam_install_dos(&m.installdir),
            |f| f.install_dos(&m.installdir),
        ))
    } else {
        DosPath::new("D:\\")
    }
    .map_err(|e| CoreError::internal(e.to_string()))?;
    let plan = redist::plan(&found, entries, &dos_root)?;
    let steps: Vec<String> = plan.steps.iter().map(|st| st.id.clone()).collect();
    // Only unknown installers: nothing to run or check, no prefix needed.
    if plan.steps.is_empty()
        && plan.blocked.iter().all(|b| b.done_if.is_empty())
        && verbs.is_empty()
    {
        return Ok(DepsState {
            prefix: detail.prefix.map(|p| p.to_string()),
            needs: plan.blocked.iter().map(|b| b.flag.to_string()).collect(),
            ..DepsState::default()
        });
    }
    let target = if steam {
        steam_target(s, stage, &plan, cx).await?
    } else {
        game_target(s, &id, &plan).await?
    };
    let ready = match target {
        Target::Ready(ready) => ready,
        Target::Wait { why, retry } => {
            return Ok(DepsState {
                prefix: None,
                steps,
                // Checks that never ran say nothing: only what needs no check is flagged.
                needs: plan.needs_unchecked().map(IssueFlag::to_string).collect(),
                retry,
                pending: Some(why.to_owned()),
            });
        }
    };
    let Ready {
        procs,
        prefix,
        handle,
    } = *ready;
    let host = PrefixRedistHost::new(procs.clone(), prefix.clone(), handle.clone());
    let mut report = RedistReport::default();
    let ran = redist::run_into(&plan, &prefix.meta.applied.redists, &host, cx, &mut report).await;
    // The winetricks verbs `redists.toml` names for this title's redistributables, after the
    // installers, in the same prefix (WP-4.3's stage; M4 Wave 0 review). The stub runs none.
    let pending: BTreeSet<String> = verbs
        .difference(&prefix.meta.applied.winetricks)
        .cloned()
        .collect();
    let tricks = if ran.is_err() || pending.is_empty() {
        Ok(BTreeSet::new())
    } else {
        crate::services::compat::winetricks_stage(s, procs.as_ref(), &prefix, &handle, &pending, cx)
            .await
    };
    // What ran is recorded whatever stopped the stage, or it would run again next time.
    let tricked = tricks.as_ref().cloned().unwrap_or_default();
    let recorded = record_applied(s, &prefix.meta.id, &report.applied, &tricked).await;
    ran?;
    let tricked = tricks?;
    recorded?;
    // A redistributable a verb installed needs nothing more.
    let covered: BTreeSet<IssueFlag> = entries
        .iter()
        .filter(|e| {
            e.winetricks
                .as_ref()
                .is_some_and(|v| tricked.contains(v) || prefix.meta.applied.winetricks.contains(v))
        })
        .filter_map(|e| redist::needs_flag(Some(e.id.as_str()), "").ok())
        .collect();
    report.needs.retain(|f| !covered.contains(f));
    Ok(DepsState {
        prefix: Some(prefix.meta.id.to_string()),
        steps,
        needs: report.needs.iter().map(IssueFlag::to_string).collect(),
        // A verb that did not run is due again, like a failed step (`DepsState::due_in`).
        retry: report
            .failed()
            .map(|(id, _)| id.clone())
            .chain(pending.difference(&tricked).cloned())
            .collect(),
        pending: None,
    })
}

/// The prefix the stage runs in: attached to the supervisor with **no server started**, because
/// the runner's snapshot comes first and a served prefix refuses one (`run_tool` starts the
/// server when the first check needs it); or why the stage waits, with the steps it still owes.
enum Target {
    Ready(Box<Ready>),
    Wait {
        why: &'static str,
        retry: Vec<String>,
    },
}

/// [`Target::Ready`]'s prefix, attached.
struct Ready {
    procs: Arc<dyn wtm_model::PrefixProcesses>,
    prefix: wtm_model::InstalledPrefix,
    handle: wtm_model::PrefixHandle,
}

/// A DRM-free title's own prefix, as its first launch would have it (created from the template,
/// `d:` → the install folder, the plan's ops reconciled). A server there with no session is a
/// speculative warm's, or a game's that just ended: it would refuse the snapshot, so it goes
/// ([`end_idle_server`]). A running game is never stopped for the stage.
async fn game_target(
    s: &Services,
    id: &GameId,
    stage: &redist::RedistPlan,
) -> Result<Target, CoreError> {
    let procs = s.prefix_processes()?;
    let target = PlanTarget::Game(id.clone());
    let plan = crate::services::library::launch_plan(
        s,
        target.clone(),
        None,
        Vec::new(),
        None,
        LaunchOptions::default(),
    )
    .await?;
    let d = crate::services::library::launch_drive_root(s, &target).await?;
    let prefix = crate::services::prefix::ensure_for_launch(s, &plan, Some(&d)).await?;
    let runtime = crate::services::prefix::runtime(s, &plan.runtime.id).await?;
    let handle = procs.attach(&prefix, &runtime).await?;
    let missing: Vec<String> = stage
        .steps
        .iter()
        .filter(|st| !prefix.meta.applied.redists.contains(&st.id))
        .map(|st| st.id.clone())
        .collect();
    if !missing.is_empty()
        && let Some(server) = procs.server(&prefix.meta.id).await?
    {
        if prefix_in_use(s, &prefix.meta.id).await? {
            return Ok(Target::Wait {
                why: GAME_PREFIX_IN_USE,
                retry: missing,
            });
        }
        let why = "the dependencies stage";
        end_idle_server(s, procs.as_ref(), &prefix.meta.id, server, why).await?;
    }
    Ok(Target::Ready(Box::new(Ready {
        procs,
        prefix,
        handle,
    })))
}

/// How long a stopped prefix's server may take to go.
const SERVER_GONE: Duration = Duration::from_secs(10);

/// Ends the server of `id`, which runs no session, and waits until it is gone: a prefix's snapshot
/// (and a probe's clone, `sessions::run_probe`) refuses a server that is still going down. `why`
/// is what it is ended for, in the log line.
///
/// `server` is that server, as `PrefixProcesses::server` just answered, so the wait can tell it
/// from another one found in the prefix afterwards, which a program started there since the stop:
///
/// - With a live session in the prefix by then (the journal), that server is a game's, which
///   another process launched meanwhile. It will not go and is not this call's to end: `busy` at
///   once. The wait used to run its whole [`SERVER_GONE`] on it, so the caller's launch started
///   10 s late, and then blamed the server that had been ended.
/// - With none, it is waited for as before: a client that was starting when the stop came (a
///   warm's) brings up a server that goes by itself after its linger, and then the snapshot or
///   clone can go on.
pub(crate) async fn end_idle_server(
    s: &Services,
    procs: &dyn wtm_model::PrefixProcesses,
    id: &PrefixId,
    server: ProcRef,
    why: &str,
) -> Result<(), CoreError> {
    end_server(procs, id, server, why, || prefix_in_use(s, id)).await
}

/// [`end_idle_server`] with the journal's answer as `session_live` (asked only while another
/// server than `server` serves the prefix).
async fn end_server<F, Fut>(
    procs: &dyn wtm_model::PrefixProcesses,
    id: &PrefixId,
    server: ProcRef,
    why: &str,
    session_live: F,
) -> Result<(), CoreError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<bool, CoreError>>,
{
    tracing::info!(prefix = %id, why, "ending an idle server");
    procs.stop(id, StopTarget::All, StopMode::Kill).await?;
    let end = tokio::time::Instant::now() + SERVER_GONE;
    let ended = |p: ProcRef| p.pid == server.pid && same_start(p.start_time, server.start_time);
    loop {
        let other = match procs.server(id).await? {
            None => return Ok(()),
            Some(now) if ended(now) => None,
            Some(now) => Some(now.pid),
        };
        if let Some(pid) = other
            && session_live().await?
        {
            return Err(CoreError::busy(format!(
                "a session started in {id} since the stop: its wineserver (pid {pid}) serves \
                 the prefix now"
            )));
        }
        if tokio::time::Instant::now() >= end {
            return Err(CoreError::busy(match other {
                None => format!("the wineserver of {id} is still running after the stop"),
                Some(pid) => {
                    format!("another wineserver (pid {pid}) serves {id} since the stop")
                }
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The Steam prefix, once [`steam_prep`] allows the stage there. It looks at what the prefix
/// holds first: with every step in its `AppliedState`, no client is stopped for nothing.
async fn steam_target(
    s: &Services,
    stage: Stage,
    plan: &redist::RedistPlan,
    cx: &JobCx,
) -> Result<Target, CoreError> {
    let client = Arc::new(super::client::build(s, false).await?.client);
    let cp = client.existing_prefix().await?;
    let missing: Vec<String> = plan
        .steps
        .iter()
        .filter(|st| {
            !cp.as_ref()
                .is_some_and(|c| c.prefix.meta.applied.redists.contains(&st.id))
        })
        .map(|st| st.id.clone())
        .collect();
    let status = client.status().await?;
    let facts = SteamFacts {
        exists: cp.is_some(),
        running: status.running,
        state: status.state,
        in_use: status.running && prefix_in_use(s, &client.prefix_id()).await?,
        snapshot: !missing.is_empty(),
    };
    match steam_prep(stage, facts) {
        SteamPrep::Ready => {}
        SteamPrep::Wait(why) => {
            return Ok(Target::Wait {
                why,
                retry: missing,
            });
        }
        SteamPrep::Provision => {
            // Provisioning starts `steam.exe`: through its shim, like every other start.
            let starter = Arc::new(super::client::build_to_start(s, false).await?.client);
            job_provisioner(s, starter).provision(cx).await?;
        }
        SteamPrep::StopClient => {
            // Under the stop lock, and only a client that is still signed in ([`IdleHold`]):
            // one that a display restart stopped meanwhile needs no stop, and one a gate is
            // starting now is never stopped.
            let hold = idle_hold(&s.root.data);
            let _stopping = stop_lock(&hold, "the dependencies stage").await;
            let now = client.status().await?;
            if now.running && now.state != SteamClientState::Ready {
                return Ok(Target::Wait {
                    why: STEAM_CLIENT_BUSY,
                    retry: missing,
                });
            }
            if now.running {
                tracing::info!("stopping the idle Steam client for the dependencies stage");
                client
                    .stop_by(wtm_steam::client::stop_by::DEPENDENCIES, cx)
                    .await?;
            }
        }
    }
    let cp = client
        .existing_prefix()
        .await?
        .ok_or_else(|| CoreError::internal("the provisioned Steam prefix is not there"))?;
    let procs = client.processes();
    let handle = procs.attach(&cp.prefix, &cp.runtime).await?;
    Ok(Target::Ready(Box::new(Ready {
        procs,
        prefix: cp.prefix,
        handle,
    })))
}

/// Records `applied` as the prefix's `AppliedState.redists` (under the prefix lock).
async fn record_applied(
    s: &Services,
    id: &PrefixId,
    applied: &BTreeSet<String>,
    winetricks: &BTreeSet<String>,
) -> Result<(), CoreError> {
    let data = s.root.data.clone();
    let dir = wtm_prefix::layout::prefix_dir(&data, id);
    let _lock = wtm_prefix::lock::PrefixLock::acquire_blocking(
        &data,
        &format!("prefix-{id}"),
        Duration::from_secs(60),
    )
    .await?;
    let (applied, winetricks) = (applied.clone(), winetricks.clone());
    blocking(move || {
        let mut p = wtm_prefix::layout::load(&dir)?;
        if p.meta.applied.redists != applied || !winetricks.is_subset(&p.meta.applied.winetricks) {
            p.meta.applied.redists = applied;
            p.meta.applied.winetricks.extend(winetricks);
            wtm_prefix::layout::write_meta(&p)?;
        }
        Ok(())
    })
    .await
}

/// The winetricks verbs `catalog/redists.toml` names for the redistributables `found` lists
/// (`RedistEntry.winetricks`, M4 contracts A13): what WP-4.3's stage runs after the installers.
fn redist_verbs(
    found: &[Candidate],
    entries: &[wtm_model::catalog::RedistEntry],
) -> BTreeSet<String> {
    found
        .iter()
        .filter_map(|c| c.id.as_deref())
        .filter_map(|id| entries.iter().find(|e| e.id == id))
        .filter_map(|e| e.winetricks.clone())
        .collect()
}

// ---- the client and an acf it has not seen ------------------------------------------------

/// What [`after_acf`] does about a client that ran while the acf was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterAcf {
    Nothing,
    /// An idle client: stop it and start it again.
    Restart,
    /// Leave it running and tell the user.
    Tell,
}

/// What [`after_acf`] looks at.
#[derive(Debug, Clone, Copy)]
struct AcfFacts {
    /// The title runs through the client. A DRM-free one has no use for it.
    needs_client: bool,
    /// A server serves the Steam prefix.
    running: bool,
    /// Only a `Ready` client is idle: a login window or a client still starting is never stopped.
    state: SteamClientState,
    /// A session runs in the Steam prefix, which nothing here may stop.
    in_use: bool,
}

/// The client reads the library at its start: an acf written while it runs stays "Install" for at
/// least 137 s and shows as "Play" after a restart [M M2 sitting 2026-11-04].
fn after_acf(f: AcfFacts) -> AfterAcf {
    if !f.running || !f.needs_client {
        AfterAcf::Nothing
    } else if !f.in_use && f.state == SteamClientState::Ready {
        AfterAcf::Restart
    } else {
        AfterAcf::Tell
    }
}

/// A client host with no way to look at a client: no runtime or no prefix, so none runs.
async fn running_client(
    s: &Services,
) -> Option<(wtm_steam::client::SteamClient, SteamClientState)> {
    let client = super::client::build(s, false)
        .await
        .inspect_err(|e| tracing::debug!(error = %e, "no client host"))
        .ok()?
        .client;
    let status = client
        .status()
        .await
        .inspect_err(|e| tracing::debug!(error = %e, "no client status"))
        .ok()?;
    status.running.then_some((client, status.state))
}

async fn restart_for_acf(
    s: &Services,
    appid: u32,
    client: wtm_steam::client::SteamClient,
    state: SteamClientState,
    cx: &JobCx,
) -> Result<ClientRestart, CoreError> {
    let needs_client = crate::services::library::game_get(s, GameId::steam(appid))
        .await
        .map_or(true, |d| d.summary.needs_steam_client);
    // One stop-and-start of the client at a time ([`IdleHold`]): a display restart that stopped
    // the client meanwhile, or whose gate is starting it now, is not met by a second stop. So
    // the state is read again under the lock; a client that no longer runs sees the acf at its
    // next start.
    let hold = idle_hold(&s.root.data);
    let _stopping = stop_lock(&hold, "the restart for a new acf").await;
    let state = match client.status().await {
        Ok(st) if !st.running => return Ok(ClientRestart::None),
        Ok(st) => st.state,
        Err(_) => state,
    };
    // Not known to be free is in use: nothing here stops a game.
    let in_use = prefix_in_use(s, &client.prefix_id()).await.unwrap_or(true);
    let facts = AcfFacts {
        needs_client,
        running: true,
        state,
        in_use,
    };
    match after_acf(facts) {
        AfterAcf::Nothing => Ok(ClientRestart::None),
        AfterAcf::Tell => Ok(ClientRestart::Needed),
        AfterAcf::Restart => {
            tracing::info!(
                appid,
                "restarting the idle Steam client: it has not seen the acf"
            );
            client
                .stop_by(wtm_steam::client::stop_by::ACF_RESTART, cx)
                .await?;
            // The stop is what shows it the acf, so a start that fails leaves nothing to tell.
            let starter = super::client::build_to_start(s, false).await?.client;
            match starter.start(&StartRequest::default(), cx).await {
                Ok(_) => Ok(ClientRestart::Restarted),
                Err(e) => {
                    tracing::warn!(error = %e, "the Steam client did not start again");
                    Ok(ClientRestart::None)
                }
            }
        }
    }
}

/// Shows a new acf to a client that ran while it was written: an idle client restarts, and
/// otherwise the user is told ([`after_acf`]). Best effort: the install is done either way.
pub(crate) async fn show_to_client(
    s: &Services,
    appid: u32,
    title: &str,
    cx: &JobCx,
) -> ClientRestart {
    let Some((client, state)) = running_client(s).await else {
        return ClientRestart::None;
    };
    let done = match restart_for_acf(s, appid, client, state, cx).await {
        Ok(done) => done,
        Err(e) => {
            tracing::warn!(appid, error = %e, "could not restart the Steam client");
            ClientRestart::Needed
        }
    };
    if done == ClientRestart::Needed {
        s.bus.emit(CoreEvent::Notice(Notice {
            level: NoticeLevel::Warning,
            code: NoticeCode::SteamClientRestart,
            message: format!("{title}: {STEAM_CLIENT_RESTART_NOTICE}"),
        }));
    }
    done
}

/// The Windows client's folder in the Steam prefix, if there is one.
pub(crate) async fn client_steam_dir(s: &Services) -> Option<std::path::PathBuf> {
    let client = super::client::build(s, false).await.ok()?.client;
    let cp = client.existing_prefix().await.ok()??;
    Some(
        wtm_steam::health::SteamFiles::new(cp.prefix.pfx.as_path())
            .dir()
            .to_path_buf(),
    )
}

// ---- what the library reads ---------------------------------------------------------------

/// A launch entry of an installed title: its program and PICS's arguments for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchEntry {
    pub(crate) exe: UnixPath,
    pub(crate) args: Vec<String>,
}

/// The launch entry PICS names for an installed title (`config/launch`, Windows, default
/// first), if it is a file inside the install folder. For the library's `load_steam_subject`
/// in place of `wtm_pe::guess_entry` (contract-changes "WP-3.1").
///
/// **M4 (contracts C1, WP-4.6):** `variant` is the user's pick of PICS's entries
/// (`UserOverridesDto.launch_variant`, `LaunchVariantView.index`; an unknown pick is the
/// default), and `args` are that entry's arguments as Steam splits them, which the library puts
/// into `EntryPoint.args`. It reads the title's own library folder and the schema-2 PICS cache;
/// without one (or when the cached entry is not a file in the folder) it is the install record's
/// entry with no arguments, as before M4.
pub(crate) fn launch_entry(data: &Path, appid: u32, variant: Option<u32>) -> Option<LaunchEntry> {
    let r = InstallRecord::read(data, appid).ok().flatten()?;
    let root = title_steamapps(data, appid)
        .join("common")
        .join(&r.installdir);
    let file = |rel: &str| {
        let exe = root.join(rel);
        (exe.starts_with(&root) && exe.is_file())
            .then(|| UnixPath::new(&exe).ok())
            .flatten()
    };
    // M4 (contracts C1, WP-4.6): the user's pick of PICS's entries, else PICS's default, with
    // that entry's own arguments (what Valve's Play passes); a URL entry (`link2ea://`) is never
    // a file.
    let pics = wtm_steam::pics::PicsSummary::read(data, appid)
        .and_then(|p| super::titles::entry_of(&p, variant));
    if let Some(e) = pics
        && let Some(rel) = entry_from_pics(&root, &e.executable)
        && let Some(exe) = file(&rel)
    {
        return Some(LaunchEntry {
            exe,
            args: e
                .arguments
                .as_deref()
                .map(super::titles::split_args)
                .unwrap_or_default(),
        });
    }
    file(r.entry.as_deref()?).map(|exe| LaunchEntry {
        exe,
        args: Vec::new(),
    })
}

/// PICS's launch entries of `appid` for the game page's Launch options tab (M4 contracts C1, D3):
/// every cached Windows entry that starts a file, by PICS's index, default first.
pub(crate) fn launch_variants(data: &Path, appid: u32) -> Vec<crate::api::LaunchVariantView> {
    super::titles::variants(data, appid)
}

/// The issue flags WP-3.1 knows for a Steam title: `needs-redist:<name>` from the dependencies
/// stage (CCR-3.5-4), and `needs-launcher:<id>` (M4 task 10) when the install's scan, PICS's
/// launch entry or a session's hand-off names a third-party launcher. For `GameDetail.flags` (the
/// library's `game_get`, contract-changes "WP-3.1").
pub(crate) fn flags(data: &Path, appid: u32) -> Vec<IssueFlag> {
    let rec = InstallRecord::read(data, appid).ok().flatten();
    let mut v: Vec<IssueFlag> = rec
        .as_ref()
        .map(|r| {
            r.deps
                .needs
                .iter()
                .filter_map(|f| IssueFlag::new(f.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let launcher = super::titles::launcher_for(data, appid)
        .or_else(|| rec.as_ref().and_then(|r| r.handoff_launcher.clone()));
    if let Some(id) = launcher
        && let Ok(f) = IssueFlag::new(format!("needs-launcher:{id}"))
        && !v.contains(&f)
    {
        v.push(f);
    }
    v
}

/// Records what a session of `appid` learned about a third-party launcher (M4 task 10): a
/// `NeedsLauncher { launcher }` outcome names it, and a `LauncherHandoff` keeps the launcher the
/// title is already known to need (else the generic `launcher`). The game page then shows the
/// `needs-launcher:<id>` flag ([`flags`]). Any other outcome changes nothing. The sessions
/// service calls it when a Steam title's session ends (a contract request: WP-4.2's file).
pub(crate) fn record_launcher_outcome(
    data: &Path,
    appid: u32,
    outcome: &wtm_model::Outcome,
) -> Result<bool, CoreError> {
    let id = match outcome {
        wtm_model::Outcome::NeedsLauncher { launcher } => launcher.clone(),
        wtm_model::Outcome::LauncherHandoff => {
            super::titles::launcher_for(data, appid).unwrap_or_else(|| "launcher".to_owned())
        }
        _ => return Ok(false),
    };
    let Some(mut r) = InstallRecord::read(data, appid)? else {
        return Ok(false);
    };
    if r.handoff_launcher.as_deref() == Some(id.as_str()) {
        return Ok(false);
    }
    r.handoff_launcher = Some(id);
    r.write(data)?;
    Ok(true)
}

/// The "Update" badge of an installed title (§12.2 step 11): the cached PICS build of the
/// installed branch is newer than the acf's. For `GameSummary` (contract-changes "WP-3.1").
pub(crate) fn update_available(data: &Path, appid: u32) -> bool {
    let steamapps = title_steamapps(data, appid);
    let Ok(Some(m)) = AppManifest::read_from(&steamapps, appid) else {
        return false;
    };
    let branch = InstallRecord::read(data, appid)
        .ok()
        .flatten()
        .and_then(|r| r.branch);
    let pics =
        wtm_steam::pics::PicsSummary::read(data, appid).and_then(|p| p.buildid(branch.as_deref()));
    installs::update_available(m.buildid, pics)
}

/// One owned Steam title for the app's library (exit criterion 1: the UI's library matches
/// `steam library --count`): the owned list, the store's platforms and the Mac > Windows > Linux
/// pick, whether it is installed (ours, or a Mac title in native Steam). For `games_list`
/// (contract-changes "WP-3.1").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnedTitle {
    pub appid: u32,
    pub title: String,
    pub installed: bool,
    /// Its tile's state when the library has not found it installed (an installed title is the
    /// library's own entry): not installed, being written, or a Mac title in native Steam.
    pub state: GameState,
    pub mac_native: bool,
    pub linux_only: bool,
}

/// Every owned title of the signed-in account (empty when nobody is signed in). Local: no
/// network, no Keychain.
pub(crate) async fn owned_titles(s: &Services) -> Result<Vec<OwnedTitle>, CoreError> {
    let l = Layout::of(s);
    if web::read_account(&l)?.is_none() {
        return Ok(Vec::new());
    }
    let view = web::library(s, crate::api::SteamLibraryQuery::default()).await?;
    Ok(view
        .apps
        .into_iter()
        .map(|a| {
            // The library's own pick (PICS's depots and the per-game source included, M4 task 3).
            let mac_native = a.class == Some(wtm_model::Platform::MacOs);
            let linux_only = a.class == Some(wtm_model::Platform::Linux);
            OwnedTitle {
                appid: a.appid,
                title: a.title,
                installed: a.state != AppInstallState::Absent,
                state: match a.state {
                    AppInstallState::Updating => GameState::Installing,
                    AppInstallState::Installed if mac_native => GameState::Installed,
                    _ => GameState::NotInstalled,
                },
                mac_native,
                linux_only,
            }
        })
        .collect())
}

/// Rewrites the record's entry from a PICS launch executable (`\` or `/`) when it lies inside
/// the install folder.
pub(crate) fn entry_from_pics(root: &Path, exe: &str) -> Option<String> {
    let rel = exe.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    let ok = !rel.is_empty()
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..");
    (ok && root.join(rel).is_file()).then(|| rel.to_owned())
}

// ---- the lazy client and its idle stop ----------------------------------------------------

/// What holds the idle stop off, per data root, in this process (finding 33): the launches on
/// their way (from [`hold_files`], before the gate, until `start_composed` returns, by when the
/// launch slot or the session row counts them), and the stop itself, so a launch never passes its
/// gate while a stop runs.
///
/// The same lock orders every stop-and-start of the client in this process: the idle stop, the
/// restart for a display change ([`client_display_step`]), the restart that shows a new acf
/// ([`restart_for_acf`]) and the dependencies stage's stop ([`steam_target`]). A `SteamClient` is
/// built per call, so its own operation lock orders nothing between them. A warm's display step
/// ([`client_display_warm`]) takes it too, so a warm's gate never starts the client into a server
/// one of these stops is about to end.
#[derive(Default)]
struct IdleHold {
    launches: std::sync::atomic::AtomicUsize,
    stop: tokio::sync::Mutex<()>,
    /// The launches of this process that are past their display step and have not returned
    /// ([`DisplayPass`]): on their way to the gate, the slot and the spawn, where neither the
    /// launch slot nor a session row shows them yet. A display restart never takes the client
    /// from under one.
    past_displays: std::sync::atomic::AtomicUsize,
}

static IDLE_HOLDS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Arc<IdleHold>>>,
> = std::sync::LazyLock::new(Default::default);

fn idle_hold(data: &Path) -> Arc<IdleHold> {
    let mut holds = IDLE_HOLDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    holds.entry(data.to_path_buf()).or_default().clone()
}

/// How long a launch waits for an idle stop already under way: about tool 30 s + grace 15 s +
/// the kill + 30 s server wait (`SteamClient::stop`); a cap, not a bound. A launch that outlasts
/// it goes on, with a warning.
const IDLE_STOP_WAIT: Duration = Duration::from_secs(90);

/// A launch's hold on a title's files ([`hold_files`]), which also keeps the client from counting
/// as idle while it lives.
pub(crate) struct LaunchHold {
    _files: AppLock,
    idle: Arc<IdleHold>,
}

impl Drop for LaunchHold {
    fn drop(&mut self) {
        self.idle
            .launches
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The client the idle rule stops: the stop is refused while a launch is on its way. It runs under
/// the root's stop lock, which a launch waits for. The watch's stop refuses while another idle stop
/// of the same root runs (`wait: None`). A process's last act waits for that one instead
/// (`wait: Some(bound)`; finding 42's residual, decision 25 (b): Steam's own shutdown is never cut
/// short), then reads the state again and stops nothing when the client is no longer ready. The dev
/// lock give-back that review change A protected no longer depends on this: [`stop_idle_client`]
/// gives it back after [`QUIT_CLIENT_BOUND`] whatever this does.
struct IdleClient {
    client: Arc<dyn wtm_steam::client::idle::IdleTarget>,
    data: std::path::PathBuf,
    wait: Option<Duration>,
}

#[async_trait::async_trait]
impl wtm_steam::client::idle::IdleTarget for IdleClient {
    async fn state(&self) -> SteamClientState {
        self.client.state().await
    }

    async fn stop(&self) -> Result<(), CoreError> {
        let hold = idle_hold(&self.data);
        let _stopping = match self.wait {
            None => hold.stop.try_lock().map_err(|_| {
                CoreError::busy("an idle stop of the Steam client is already under way")
            })?,
            Some(bound) => match hold.stop.try_lock() {
                Ok(g) => g,
                Err(_) => {
                    let t0 = tokio::time::Instant::now();
                    let Ok(g) = tokio::time::timeout(bound, hold.stop.lock()).await else {
                        return Err(CoreError::busy(format!(
                            "an idle stop of the Steam client is still under way after {} s",
                            bound.as_secs()
                        )));
                    };
                    tracing::info!(
                        waited_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX),
                        "waited for the idle stop of the Steam client under way"
                    );
                    // That stop has ended the client, or it is no longer idle: look again.
                    if self.client.state().await != SteamClientState::Ready {
                        return Ok(());
                    }
                    g
                }
            },
        };
        if hold.launches.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return Err(CoreError::busy(
                "a launch is on its way to the Steam client",
            ));
        }
        self.client.stop().await
    }
}

/// The root's stop lock for one more stop (and start) of the client, waited for at most
/// [`IDLE_STOP_WAIT`] like a launch's wait; `None` after it (said at `warn`), and the caller goes
/// on without it, as before the lock ordered these.
async fn stop_lock<'a>(hold: &'a IdleHold, what: &str) -> Option<tokio::sync::MutexGuard<'a, ()>> {
    match tokio::time::timeout(IDLE_STOP_WAIT, hold.stop.lock()).await {
        Ok(g) => Some(g),
        Err(_) => {
            tracing::warn!(
                what,
                "another stop of the Steam client outlasted the wait for it"
            );
            None
        }
    }
}

// ---- a client whose wineserver lived across a change of the main display --------------------

/// How long Steam gets to quit by itself when it is restarted for a display change, instead of
/// the usual 15 s (`ClientTimings::shutdown_grace`). This stop can come seconds after a game's
/// exit ("unplug while playing, quit the game, press Play"), while the client still uploads the
/// game's saves to Steam Cloud, and the journal that says "idle" knows nothing of that. The wait
/// ends as soon as Steam has quit, so a clean exit costs nothing. The process's quit cuts it back
/// to the usual grace (`SteamClient::stop_with_grace`), which keeps [`QUIT_CLIENT_BOUND`]; a
/// stop that needs all of it and a hung tool on top outlasts [`IDLE_STOP_WAIT`], and a launch
/// waiting for it then goes on with a warning, as for any stop.
const DISPLAY_STOP_GRACE: Duration = Duration::from_secs(45);

/// The notice's fallback text (the app shows `notices.steamRestartForDisplays`; the CLI prints
/// this on stderr).
const STEAM_RESTART_FOR_DISPLAYS: &str = "The main display changed while Steam \
     (Windows) was running: restarting Steam so the game sees the current displays";

/// The display step's `app.log` lines. ATTENDED_QUEUE row 76 has the user search for the third
/// one as written, so they are constants a test reads ([`display_tests`]).
const DISPLAYS_LEFT_LOG: &str = "the Steam client's wineserver lived across a change of the main \
     display and is left for now: a game started on it may open as a small window";
const DISPLAYS_END_SERVER_LOG: &str = "ending the Steam prefix's wineserver (no client runs on \
     it): it lived across a change of the main display";
const DISPLAYS_RESTART_LOG: &str =
    "restarting the Steam client: its wineserver lived across a change of the main display";
const DISPLAYS_WARM_LOG: &str = "the Steam client's wineserver lived across a change of the main \
     display: the next Play restarts the client";

/// One launch's pass through the display step ([`client_display_step`]): once it is past it, it
/// counts in [`IdleHold::past_displays`] until it is dropped (when `start_composed` returns).
pub(crate) struct DisplayPass {
    hold: Arc<IdleHold>,
    counted: bool,
}

impl DisplayPass {
    pub(crate) fn new(data: &Path) -> DisplayPass {
        DisplayPass {
            hold: idle_hold(data),
            counted: false,
        }
    }

    /// Past the step from now on (under the stop lock, so the next launch's step sees it).
    fn count(&mut self) {
        if !self.counted {
            self.counted = true;
            self.hold
                .past_displays
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl Drop for DisplayPass {
    fn drop(&mut self) {
        if self.counted {
            self.hold
                .past_displays
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// What uses the Steam prefix besides its server, read under the stop lock.
#[derive(Debug, Clone, Copy)]
struct SteamUse {
    /// A session row is live there (the journal; unreadable counts).
    session_live: bool,
    /// A launch holds the prefix's launch slot.
    launching: bool,
    /// The client is signed in ([`SteamClientState::Ready`]): only such a client is ever stopped.
    ready: bool,
}

/// The Steam prefix as the display step sees it; the product's is [`ProductDisplays`], and the
/// lock and order tests use a fake.
#[async_trait::async_trait]
trait DisplayTarget: Send + Sync {
    /// The prefix's server and its displays (the prefix is attached first when this process has
    /// not attached it yet).
    async fn displays(&self) -> Result<wtm_model::ServerDisplayState, CoreError>;
    async fn usage(&self) -> SteamUse;
    /// Stops the signed-in client (the gate that follows starts it again).
    async fn stop_client(&self, server: ProcRef) -> Result<(), CoreError>;
    /// Ends a server no client runs on.
    async fn end_server(&self, server: ProcRef) -> Result<(), CoreError>;
}

struct ProductDisplays<'a> {
    s: &'a Services,
    prefix: &'a PrefixId,
}

const DISPLAYS_CHANGED: &str = "the main display changed while this wineserver ran";

#[async_trait::async_trait]
impl DisplayTarget for ProductDisplays<'_> {
    async fn displays(&self) -> Result<wtm_model::ServerDisplayState, CoreError> {
        let procs = self.s.prefix_processes()?;
        match procs.server_displays(self.prefix).await? {
            wtm_model::ServerDisplayState::NotAttached => {
                // Another process's client (the app's, for a CLI run): attached as the client
                // host attaches it.
                let client = super::client::build(self.s, false).await?.client;
                let Some(cp) = client.existing_prefix().await? else {
                    return Ok(wtm_model::ServerDisplayState::NoServer);
                };
                procs.attach(&cp.prefix, &cp.runtime).await?;
                procs.server_displays(self.prefix).await
            }
            known => Ok(known),
        }
    }

    async fn usage(&self) -> SteamUse {
        // Not known to be free is in use.
        let session_live = prefix_in_use(self.s, self.prefix).await.unwrap_or(true);
        let (data, prefix) = (self.s.root.data.clone(), self.prefix.clone());
        let launching = blocking(move || Ok(launching(&data, &prefix)))
            .await
            .unwrap_or(true);
        let state = match &self.s.seams.steam_client {
            Some(host) => host.state().await,
            None => match super::client::build(self.s, false).await {
                Ok(built) => built
                    .client
                    .status()
                    .await
                    .map_or(SteamClientState::Starting, |st| st.state),
                Err(_) => SteamClientState::Starting,
            },
        };
        SteamUse {
            session_live,
            launching,
            ready: state == SteamClientState::Ready,
        }
    }

    async fn stop_client(&self, server: ProcRef) -> Result<(), CoreError> {
        if self.s.seams.steam_client.is_some() {
            // An injected client host has no stop of its own: its server is ended, and its
            // `ensure_ready` at the gate starts it again.
            return self.end_server(server).await;
        }
        let client = super::client::build(self.s, false).await?.client;
        let cx = JobCx::new(
            CancellationToken::new(),
            wtm_model::ProgressSink::null(),
            self.s.bus.clone(),
        );
        let cut = client_starts(&self.s.root.data).cancel.clone();
        client
            .stop_with_grace(DISPLAY_STOP_GRACE, &cut, &cx)
            .await
            .map(|_| ())
    }

    async fn end_server(&self, server: ProcRef) -> Result<(), CoreError> {
        let procs = self.s.prefix_processes()?;
        end_idle_server(
            self.s,
            procs.as_ref(),
            self.prefix,
            server,
            DISPLAYS_CHANGED,
        )
        .await
    }
}

/// The display step of a launch into the Steam prefix (ARCHITECTURE §7.2 "Displays"), before
/// its Steam gate: a client whose wineserver lived across a change of the main display is
/// stopped while nothing uses the prefix, and the gate that follows starts it again through the
/// usual start (auto-login grace, sign-in handling, cancellation). `gate`: the plan has a Steam
/// gate; without one nothing would start the client again, so a running client is left.
///
/// It runs under the root's stop lock, which a launch's [`hold_files`] waits for: a Play that
/// arrives during the restart waits, then finds a fresh server or none. The pass counts as past
/// the step before the lock goes, so of two Plays at once the first one through restarts the
/// client and the second finds it fresh, and neither takes it from under the other. A step that
/// cannot tell, or whose stop fails, never fails the launch: the game then starts on the old
/// server, as before this step existed.
pub(crate) async fn client_display_step(
    s: &Services,
    prefix: &PrefixId,
    gate: bool,
    pass: &mut DisplayPass,
) -> crate::services::sessions::displays::DisplayRefresh {
    let hold = pass.hold.clone();
    let starts = client_starts(&s.root.data);
    let tell = || {
        s.bus.emit(CoreEvent::Notice(Notice {
            level: NoticeLevel::Info,
            code: NoticeCode::SteamRestartForDisplays,
            message: STEAM_RESTART_FOR_DISPLAYS.to_owned(),
        }));
    };
    let target = ProductDisplays { s, prefix };
    let by = StepBy::Launch { pass, gate };
    display_step_locked(&hold, &starts.cancel, by, &target, &tell).await
}

/// The display step of a warm of a Steam-prefix title, before its gate (`sessions::warm`). The
/// same step under the same stop lock, with two differences: a warm never stops a client (the
/// next Play does, and the log says so), and it is not a launch on its way, so it counts in
/// nothing. What it does do:
///
/// - it ends a stale server **no client runs on** (the client quit or was idle-stopped and its
///   `-p30` server lingers): the warm's own gate is about to start the client, and on that
///   server the next Play would restart it again, with a notice and a second sign-in;
/// - it **waits for a stop under way** (a display restart, 15 to 45 s while Play reads
///   "Starting"): a hover on another tile then no longer starts `steam.exe` into a server that
///   stop is about to kill. Bounded like a launch's wait ([`IDLE_STOP_WAIT`]); after it the warm
///   goes on as it did before it took the lock.
pub(crate) async fn client_display_warm(
    s: &Services,
    prefix: &PrefixId,
) -> crate::services::sessions::displays::DisplayRefresh {
    let hold = idle_hold(&s.root.data);
    let starts = client_starts(&s.root.data);
    let target = ProductDisplays { s, prefix };
    display_step_locked(&hold, &starts.cancel, StepBy::Warm, &target, &|| {}).await
}

/// Who runs the display step.
enum StepBy<'a> {
    /// A launch (`gate`: its plan has a Steam gate), which counts as past the step from then on.
    Launch {
        pass: &'a mut DisplayPass,
        gate: bool,
    },
    /// A warm: it stops no client and holds no other launch's restart off.
    Warm,
}

/// [`client_display_step`] and [`client_display_warm`] over any target.
async fn display_step_locked(
    hold: &IdleHold,
    quit: &CancellationToken,
    by: StepBy<'_>,
    target: &dyn DisplayTarget,
    tell: &(dyn Fn() + Send + Sync),
) -> crate::services::sessions::displays::DisplayRefresh {
    use crate::services::sessions::displays::{
        DisplayFacts, DisplayRefresh, DisplayStep, SteamSide, Why, display_step,
    };
    // This launch's own count, which is not "another launch".
    let (gate, warm, own) = match &by {
        StepBy::Launch { pass, gate } => (*gate, false, usize::from(pass.counted)),
        StepBy::Warm => (false, true, 0),
    };
    let stopping = stop_lock(hold, "the display step").await;
    let refresh = async {
        if stopping.is_none() {
            return DisplayRefresh::Deferred(Why::OtherStop);
        }
        // The process is quitting: nothing is stopped for a launch its gate will refuse.
        if quit.is_cancelled() {
            return DisplayRefresh::Fresh;
        }
        let d = match target.displays().await {
            Ok(wtm_model::ServerDisplayState::Serving(d)) => d,
            Ok(_) => return DisplayRefresh::Fresh,
            Err(e) => {
                tracing::debug!(error = %e, "the Steam prefix's displays could not be read");
                return DisplayRefresh::Fresh;
            }
        };
        if d.since_start != wtm_model::DisplaysSinceStart::Changed {
            return DisplayRefresh::Fresh;
        }
        let u = target.usage().await;
        let past = hold
            .past_displays
            .load(std::sync::atomic::Ordering::SeqCst);
        let facts = DisplayFacts {
            since_start: d.since_start,
            session_live: u.session_live,
            in_use: d.in_use,
            steam: Some(SteamSide {
                client_runs: d.steam_client,
                ready: u.ready,
                gate,
                warm,
                launching: u.launching,
                other_launch_past_step: past > own,
            }),
        };
        let done = match display_step(facts) {
            DisplayStep::Keep => return DisplayRefresh::Fresh,
            DisplayStep::Defer(Why::Warm) => {
                tracing::info!("{DISPLAYS_WARM_LOG}");
                return DisplayRefresh::Deferred(Why::Warm);
            }
            DisplayStep::Defer(why) => {
                tracing::info!(why = why.text(), "{DISPLAYS_LEFT_LOG}");
                return DisplayRefresh::Deferred(why);
            }
            DisplayStep::EndServer => {
                tracing::info!(pid = d.server.pid, "{DISPLAYS_END_SERVER_LOG}");
                target.end_server(d.server).await
            }
            DisplayStep::RestartClient => {
                tell();
                tracing::info!(pid = d.server.pid, "{DISPLAYS_RESTART_LOG}");
                target.stop_client(d.server).await
            }
        };
        match done {
            Ok(()) => DisplayRefresh::Replaced,
            Err(e) => {
                tracing::warn!(error = %e, "the Steam prefix's wineserver could not be replaced after a display change");
                DisplayRefresh::Deferred(Why::StopFailed)
            }
        }
    }
    .await;
    // Counted before the lock goes: the next launch's step sees this one on its way.
    if let StepBy::Launch { pass, .. } = by {
        pass.count();
    }
    drop(stopping);
    refresh
}

/// Provisioning as job `SteamProvisionClient` (§12.2 step 9), so the UI shows "Setting up
/// Steam" with its steps while a launch waits for it.
struct JobProvisioner {
    jobs: crate::jobs::JobManager,
    client: Arc<wtm_steam::client::SteamClient>,
    /// For the AppDefaults floor's hand-over once the Steam prefix exists ([`floor_all`]).
    services: Arc<Services>,
}

fn job_provisioner(s: &Services, client: Arc<wtm_steam::client::SteamClient>) -> JobProvisioner {
    JobProvisioner {
        jobs: s.jobs.clone(),
        client,
        services: Arc::new(owned(s)),
    }
}

/// The product client, as a job runs it.
#[cfg(test)]
pub(crate) async fn test_client(s: &Services) -> Arc<wtm_steam::client::SteamClient> {
    let built = super::client::build_to_start(s, false).await.unwrap();
    Arc::new(built.client)
}

#[async_trait::async_trait]
impl Provisioner for JobProvisioner {
    async fn provision(&self, cx: &JobCx) -> Result<SteamClientState, CoreError> {
        let client = self.client.clone();
        let services = self.services.clone();
        let id = self.jobs.start(
            &JobKind::SteamProvisionClient,
            JobLabel::new("Set up the Steam client", "Setting up Steam"),
            move |jcx: JobCx| {
                let (client, services) = (client.clone(), services.clone());
                async move {
                    let r = client
                        .provision(&wtm_steam::client::ProvisionRequest::default(), &jcx)
                        .await?;
                    // The Steam prefix exists now: every installed title joins its floor.
                    floor_all(&services).await;
                    Ok(JobResult::SteamClient(crate::api::SteamClientView {
                        client_state: r.reached,
                        prefix: Some(r.status.prefix.clone()),
                        build: Some(r.build),
                        scratch: false,
                        elapsed: Some(wtm_model::Millis::from(r.elapsed)),
                    }))
                }
            },
        );
        let done = tokio::select! {
            () = cx.cancel.cancelled() => {
                // Waits for the job: it stops what it ran, and a gate that gives up must not
                // report (and a CLI exit) with Wine still running.
                let _ = self.jobs.cancel(id);
                let _ = self.jobs.wait(id).await;
                return Err(CoreError::cancelled());
            }
            d = self.jobs.wait(id) => d?,
        };
        match done.result {
            JobResult::SteamClient(v) => Ok(v.client_state),
            other => Err(CoreError::internal(format!(
                "the provisioning job answered {}",
                other.name()
            ))),
        }
    }
}

/// The product client as the Steam gate takes it: built at its first use (from the catalog and
/// the store, through the client's shim). `lazy` provisions an absent client first, as job
/// `SteamProvisionClient`.
struct ProductHost {
    s: Services,
    lazy: bool,
    host: tokio::sync::OnceCell<Arc<dyn SteamClientHost>>,
}

/// `s`'s injected `steam_client` seam, else the product client; either way its starts count in
/// the data root's [`ClientStarts`], which a process's last act cancels.
fn gate_host(s: &Services, lazy: bool) -> Arc<dyn SteamClientHost> {
    let inner: Arc<dyn SteamClientHost> = match &s.seams.steam_client {
        Some(h) => h.clone(),
        None => Arc::new(ProductHost {
            s: owned(s),
            lazy,
            host: tokio::sync::OnceCell::new(),
        }),
    };
    Arc::new(CancellableHost {
        inner,
        starts: client_starts(&s.root.data),
    })
}

// ---- the process's own client starts, which its last act cancels (decision 25 (b)) ----------

/// The client starts of this process at the Steam gate, per data root: a speculative warm's
/// ([`warm_host`]) and a Play's ([`client_host`]). Finding 24: the app quit while a warm still
/// started the client, nothing cancelled that start, and the client stayed after the app was gone.
/// [`stop_idle_client`] (and, in the app, the end of [`idle_stop`]) cancels them; the cancel lasts
/// for the process's life, so a start that comes after it is cancelled at once.
#[derive(Default)]
struct ClientStarts {
    cancel: CancellationToken,
    in_flight: std::sync::atomic::AtomicUsize,
    ended: tokio::sync::Notify,
}

static CLIENT_STARTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Arc<ClientStarts>>>,
> = std::sync::LazyLock::new(Default::default);

fn client_starts(data: &Path) -> Arc<ClientStarts> {
    let mut all = CLIENT_STARTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    all.entry(data.to_path_buf()).or_default().clone()
}

/// One start in flight; it counts out when it returns.
struct InFlight(Arc<ClientStarts>);

impl InFlight {
    fn enter(starts: &Arc<ClientStarts>) -> InFlight {
        starts
            .in_flight
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        InFlight(starts.clone())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0
            .in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        self.0.ended.notify_waiters();
    }
}

/// The gate's host with its starts counted in, and cancelled by the root's cancel as well as by
/// the caller's. A cancelled start that launched the client kills it (`RunEnd::Cancelled`, no
/// `-shutdown`, no restart); one that found the client running leaves it running. A start that
/// got through as the cancel came is `cancelled` too: the process is ending, and a warm or a Play
/// going on past the gate then would leave a game or the client behind.
struct CancellableHost {
    inner: Arc<dyn SteamClientHost>,
    starts: Arc<ClientStarts>,
}

#[async_trait::async_trait]
impl SteamClientHost for CancellableHost {
    async fn state(&self) -> SteamClientState {
        self.inner.state().await
    }

    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        let _in = InFlight::enter(&self.starts);
        if self.starts.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let child = JobCx {
            cancel: cx.cancel.child_token(),
            ..cx.clone()
        };
        let attempt = self.inner.ensure_ready(show_login, &child);
        tokio::pin!(attempt);
        let r = tokio::select! {
            r = &mut attempt => r,
            () = self.starts.cancel.cancelled() => {
                // The start stops what it started; wait for it (the last act waits for this).
                child.cancel.cancel();
                attempt.await
            }
        };
        if self.starts.cancel.is_cancelled() && r.is_ok() {
            return Err(CoreError::cancelled());
        }
        r
    }
}

/// What a status's follow of the client (`steam::follow_client`) learns from the rest of this
/// process (the review of fix/m45-steam-autologin, items 3 and 4): the root's client starts, which
/// report their own outcome, and every `ClientState { Ready }` on the bus since it began (a start
/// that found or brought the client ready says so, `SteamClient::found_ready`). The follow's own
/// look, from files that lag the live client, must not say "starting" after that.
pub(crate) struct FollowWatch {
    starts: Arc<ClientStarts>,
    ready: Arc<std::sync::atomic::AtomicBool>,
    bus: Arc<crate::events::EventBus>,
    id: crate::events::SubscriberId,
}

impl FollowWatch {
    /// Watches from now on, until dropped.
    pub(crate) fn new(s: &Services) -> FollowWatch {
        let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = ready.clone();
        let id = s.bus.add(Arc::new(move |e: CoreEvent| {
            if matches!(
                e,
                CoreEvent::Steam(wtm_model::SteamEvent::ClientState {
                    state: SteamClientState::Ready
                })
            ) {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }));
        FollowWatch {
            starts: client_starts(&s.root.data),
            ready,
            bus: s.bus.clone(),
            id,
        }
    }

    /// The root's cancel of its client starts, which the app's quit cancels as soon as it begins
    /// ([`idle_stop`]) and every process's last act cancels ([`stop_idle_client`]), for the
    /// process's life: a follow on it ends when the quit begins, and one begun after it at once.
    pub(crate) fn quit(&self) -> CancellationToken {
        self.starts.cancel.clone()
    }
}

impl Drop for FollowWatch {
    fn drop(&mut self) {
        self.bus.remove(self.id);
    }
}

impl wtm_steam::client::follow::Reported for FollowWatch {
    fn ready(&self) -> bool {
        self.ready.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn starting(&self) -> bool {
        self.starts
            .in_flight
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
    }
}

/// How long a process's last act waits for its cancelled client starts to end: the 500 ms poll
/// (the start's registry queries see the cancel too), the kill, and `stop_prefix`'s 30 s wait for
/// the server (`ClientTimings::stop`), plus a margin.
const START_CANCEL_WAIT: Duration = Duration::from_secs(35);

/// Then, how long it waits for the launches on their way to unwind: their [`LaunchHold`] keeps the
/// client from counting as idle until they return, and the root's cancel ends each at the gate.
/// It waits whatever was in flight when it cancelled: the app's quit has usually cancelled them
/// already (in [`idle_stop`]), and a launch before the gate was never counted in flight (the review
/// of this change). A launch still on its way after this keeps the client (`busy`).
const LAUNCH_UNWIND_WAIT: Duration = Duration::from_secs(2);

/// Cancels the root's client starts (for the process's life); returns how many were in flight.
fn cancel_client_starts(data: &Path) -> usize {
    let starts = client_starts(data);
    let n = starts.in_flight.load(std::sync::atomic::Ordering::SeqCst);
    starts.cancel.cancel();
    n
}

/// [`cancel_client_starts`], then waits (bounded) until none is in flight and the launches among
/// them have unwound. Logged when there was one to cancel or the wait ran out, for app.log.
async fn cancel_and_settle_client_starts(data: &Path) {
    let cancelled = cancel_client_starts(data);
    let starts = client_starts(data);
    let hold = idle_hold(data);
    let t0 = tokio::time::Instant::now();
    let n = || starts.in_flight.load(std::sync::atomic::Ordering::SeqCst);
    let ended = tokio::time::timeout(START_CANCEL_WAIT, async {
        loop {
            let notified = starts.ended.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if n() == 0 {
                break;
            }
            notified.await;
        }
    })
    .await
    .is_ok();
    let launches = || hold.launches.load(std::sync::atomic::Ordering::SeqCst);
    let on_their_way = launches();
    if ended {
        let until = tokio::time::Instant::now() + LAUNCH_UNWIND_WAIT;
        while launches() > 0 && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let waited_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
    if !ended {
        tracing::warn!(
            cancelled,
            left = n(),
            waited_ms,
            "a cancelled Steam client start did not end in time"
        );
    } else if cancelled > 0 || on_their_way > 0 {
        tracing::info!(
            cancelled,
            launches = on_their_way,
            left = launches(),
            waited_ms,
            "cancelled this process's Steam client starts"
        );
    }
}

impl ProductHost {
    async fn host(&self) -> Result<&Arc<dyn SteamClientHost>, CoreError> {
        self.host
            .get_or_try_init(|| async {
                let client = Arc::new(super::client::build_to_start(&self.s, false).await?.client);
                let host: Arc<dyn SteamClientHost> = if self.lazy {
                    let provisioner = Arc::new(job_provisioner(&self.s, client.clone()));
                    Arc::new(LazyClient::new(client, provisioner))
                } else {
                    client
                };
                Ok::<_, CoreError>(host)
            })
            .await
    }
}

#[async_trait::async_trait]
impl SteamClientHost for ProductHost {
    async fn state(&self) -> SteamClientState {
        match self.host().await {
            Ok(h) => h.state().await,
            // No client can be built (its runtime or SteamSetup is not installed).
            Err(_) => SteamClientState::Absent,
        }
    }

    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        self.host().await?.ensure_ready(show_login, cx).await
    }
}

/// The Steam gate's host for launches (§7.4 step 4, contract-changes "WP-3.2" item 2): the
/// injected `steam_client` seam, else the lazy product client.
pub(crate) fn client_host(s: &Services) -> Arc<dyn SteamClientHost> {
    gate_host(s, true)
}

/// [`client_host`] for a speculative warm, which must never provision: an absent client is
/// `NotFound` from the client, so the warm stops there (§11.5 item 4).
pub(crate) fn warm_host(s: &Services) -> Arc<dyn SteamClientHost> {
    gate_host(s, false)
}

/// Whether a launch holds `prefix`'s launch slot: from before the prefix's journal row until the
/// game's first window. Before the slot, the launch's [`LaunchHold`] counts it.
fn launching(data: &Path, prefix: &PrefixId) -> bool {
    let locks = wtm_store::locks::Locks::new(wtm_store::Paths::custom(data).locks());
    let resource = wtm_supervisor::steam::slot_resource(prefix);
    matches!(
        locks.try_acquire(&resource, wtm_store::locks::LockMode::Exclusive),
        Ok(None)
    )
}

/// The idle stop (T10): watches the product client until `cancel`, stopping it after
/// `minutes` with no live session in the Steam prefix and no launch on its way there (`0` =
/// never). [`idle_stop`] runs it.
async fn idle_watch(
    s: &Services,
    minutes: u32,
    cancel: CancellationToken,
) -> Result<tokio::task::JoinHandle<u32>, CoreError> {
    let built = Arc::new(super::client::build(s, false).await?.client);
    let live = client_users(s, built.prefix_id());
    let policy = wtm_steam::client::idle::IdleStop::minutes(minutes);
    let target: Arc<dyn wtm_steam::client::idle::IdleTarget> = Arc::new(IdleClient {
        client: built,
        data: s.root.data.clone(),
        wait: None,
    });
    Ok(tokio::spawn(policy.watch(target, live, cancel)))
}

/// What keeps the client in `prefix` from being idle: the live sessions there, a launch in its
/// slot there, and a launch on its way in this process (its [`LaunchHold`], before the slot).
fn client_users(s: &Services, prefix: PrefixId) -> Arc<dyn Fn() -> usize + Send + Sync> {
    let journal = crate::services::sessions::journal(s);
    let data = s.root.data.clone();
    let hold = idle_hold(&data);
    Arc::new(move || {
        let sessions = journal
            .list()
            .map(|rows| {
                rows.iter()
                    .filter(|r| r.is_live() && r.prefix == prefix)
                    .count()
            })
            .unwrap_or(0);
        sessions
            + usize::from(launching(&data, &prefix))
            + hold.launches.load(std::sync::atomic::Ordering::SeqCst)
    })
}

/// Whether the client runs now: a CLI `run` that finds it up leaves it up.
pub(crate) async fn client_running(s: &Services) -> bool {
    match super::client::build(s, false).await {
        Ok(built) => built.client.status().await.is_ok_and(|st| st.running),
        Err(_) => false,
    }
}

/// Stops a client nothing uses, for a process about to end: the app's quit and the end of a CLI
/// `run` that started it, which would otherwise leave it running with nothing to stop it (§12.2
/// step 12, T10). An idle timeout of `0` means never, here too. Returns whether it stopped one.
///
/// First (decision 25 (b)) the client starts this process has in flight are cancelled and waited
/// for ([`cancel_and_settle_client_starts`], whatever the setting: such a start is this process's,
/// and it ends with it), and the rule waits for an idle stop already under way ([`IdleClient`]).
///
/// Whatever happened to the client, the dev Wine lock then goes at once if nothing of ours runs
/// any more (`PrefixProcesses::release_idle`): the app ends with AppKit's `exit`, which never drops
/// the supervisor, so the lock would be left with a dead owner (fix/m3-small item 4). The steps
/// before it are bounded by [`QUIT_CLIENT_BOUND`], so the app's own bound on this call (its quit's
/// `CLIENT_STOP_WAIT`) never drops the give-back with them (the review of plan 25b).
pub(crate) async fn stop_idle_client(s: &Services) -> Result<bool, CoreError> {
    then_release(s, QUIT_CLIENT_BOUND, stop_idle_client_only(s)).await
}

/// `steps` within `bound`, then the dev lock give-back, whatever `steps` did.
async fn then_release<T>(
    s: &Services,
    bound: Duration,
    steps: impl Future<Output = Result<T, CoreError>>,
) -> Result<T, CoreError> {
    let r = match tokio::time::timeout(bound, steps).await {
        Ok(r) => r,
        Err(_) => Err(CoreError::timeout(format!(
            "the Steam client did not stop within {} s",
            bound.as_secs()
        ))),
    };
    if let Ok(procs) = s.prefix_processes() {
        procs.release_idle().await;
    }
    r
}

/// The bound on [`stop_idle_client`]'s steps before the dev lock give-back: the longest of
/// [`START_CANCEL_WAIT`] (a cancelled start, about 31 s and the kill; nothing is left ready after
/// it), a ready client's graceful stop (`-shutdown` 30 s, the 15 s grace, the kill, the 30 s wait
/// for the server: about 75 s and the kill, `wtm_steam::client::ClientTimings`) and the wait for an
/// idle stop already under way (started before, so it ends sooner), with a margin. The app's quit
/// waits 5 s more for the call (`CLIENT_STOP_WAIT` = 85 s in `app/src-tauri/src/quit.rs`), for
/// `release_idle`'s sweep. That file mirrors this value as `CORE_CLIENT_BOUND`: change both (a test
/// pins it here).
pub(crate) const QUIT_CLIENT_BOUND: Duration = Duration::from_secs(80);

async fn stop_idle_client_only(s: &Services) -> Result<bool, CoreError> {
    // Before anything is built: a root whose client cannot be built still cancels its starts.
    cancel_and_settle_client_starts(&s.root.data).await;
    let settings = crate::services::system::settings_get(s).await?;
    if settings.steam_client_idle_timeout_min == 0 {
        return Ok(false);
    }
    let built = super::client::build(s, false).await?.client;
    let users = client_users(s, built.prefix_id());
    let target = IdleClient {
        client: Arc::new(LastAct(built)),
        data: s.root.data.clone(),
        wait: Some(IDLE_STOP_WAIT),
    };
    wtm_steam::client::idle::stop_if_idle(&target, users.as_ref()).await
}

/// The product client as a process's last act stops it: the idle rule, and the stop's log line
/// says `quit` where the watch's says `idle` (`wtm_steam::client::stop_by`).
struct LastAct(wtm_steam::client::SteamClient);

#[async_trait::async_trait]
impl wtm_steam::client::idle::IdleTarget for LastAct {
    async fn state(&self) -> SteamClientState {
        SteamClientHost::state(&self.0).await
    }

    async fn stop(&self) -> Result<(), CoreError> {
        self.0
            .stop_by(wtm_steam::client::stop_by::QUIT, &JobCx::detached())
            .await
            .map(|_| ())
    }
}

/// How often the app looks at `Settings.steam_client_idle_timeout_min`.
const IDLE_SETTING_TICK: Duration = Duration::from_secs(30);

/// The app's idle stop (§12.2 step 12), until `cancel`: [`idle_watch`] on the setting, started
/// again when the setting changes. A client that cannot be built yet (its runtime or `SteamSetup`
/// is not installed) is tried again at the next look. The app runs this and a CLI does not: a CLI
/// process is too short-lived (`Core::steam_idle_stop`); both apply the rule once on their way out
/// ([`stop_idle_client`]).
///
/// `cancel` is the app's quit beginning (`Core::stop_steam_idle_stop`): it also cancels the app's
/// client starts at the Steam gate then (decision 25 (b)), so neither a warm nor a Play waiting for
/// Steam goes on starting the client while the quit stops the games; [`stop_idle_client`] waits for
/// them afterwards.
pub(crate) async fn idle_stop(s: &Services, cancel: CancellationToken) {
    let setting = || async {
        crate::services::system::settings_get(s)
            .await
            .ok()
            .map(|set| set.steam_client_idle_timeout_min)
    };
    let start = |minutes, token| idle_watch(s, minutes, token);
    let quit = async {
        cancel.cancelled().await;
        let n = cancel_client_starts(&s.root.data);
        if n > 0 {
            tracing::info!(
                cancelled = n,
                "the quit cancels this process's Steam client starts"
            );
        }
    };
    tokio::join!(
        follow_setting(setting, start, IDLE_SETTING_TICK, cancel.clone()),
        quit
    );
}

/// Keeps one watch running on the setting's value (see [`idle_stop`]).
async fn follow_setting<T, Setting, Start>(
    setting: impl Fn() -> Setting,
    start: impl Fn(u32, CancellationToken) -> Start,
    tick: Duration,
    cancel: CancellationToken,
) where
    Setting: Future<Output = Option<u32>>,
    Start: Future<Output = Result<tokio::task::JoinHandle<T>, CoreError>>,
{
    let mut watch: Option<(u32, CancellationToken, tokio::task::JoinHandle<T>)> = None;
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(tick) => {}
        }
        let Some(minutes) = setting().await else {
            continue;
        };
        if watch
            .as_ref()
            .is_some_and(|(m, _, handle)| *m == minutes && !handle.is_finished())
        {
            continue;
        }
        if let Some((_, stop, handle)) = watch.take() {
            stop.cancel();
            let _ = handle.await;
        }
        let token = cancel.child_token();
        match start(minutes, token.clone()).await {
            Ok(handle) => watch = Some((minutes, token, handle)),
            Err(e) => tracing::debug!(error = %e, "no Steam client to watch yet"),
        }
    }
    if let Some((_, stop, handle)) = watch {
        stop.cancel();
        let _ = handle.await;
    }
}

// ---- the AppDefaults floor hand-over (U8; C15; WP-4.6 request 1, wired by Core) --------------

/// The per-exe keys `appid`'s launch plan gives the Steam prefix's AppDefaults floor
/// (`prefix::keys_from_plan`), or `None` when it does not plan. The hand-over then leaves the
/// title's keys as the floor has them (WP-4.5 request 7): a plan error (a damaged overrides
/// file, a runtime that left) must not strip its renderer and Mac Driver keys. A title the floor
/// has no keys for gets none (Wine's defaults beside Steam's pins). The error is a warning only
/// when [`floor_warns`] says so, since [`floor_all`] meets every title that never plans here at
/// each library refresh.
async fn floor_keys(s: &Services, appid: u32) -> Option<crate::services::prefix::ExeKeys> {
    let plan = crate::services::library::launch_plan(
        s,
        PlanTarget::Game(GameId::steam(appid)),
        None,
        Vec::new(),
        None,
        LaunchOptions::default(),
    )
    .await;
    match plan {
        Ok(p) => Some(crate::services::prefix::keys_from_plan(&p)),
        Err(e) if floor_warns(e.kind) => {
            tracing::warn!(
                appid,
                error = %e,
                "no plan for the AppDefaults floor: its keys are left as they are"
            );
            None
        }
        Err(e) => {
            tracing::debug!(
                appid,
                error = %e,
                "no plan for the AppDefaults floor: its keys are left as they are"
            );
            None
        }
    }
}

/// Whether a plan error of `kind` at the AppDefaults floor's hand-over is worth a warning: a
/// damaged file the user can fix (`integrity`: the game's overrides or recipe, the catalog, the
/// library index) or a failure nobody expects (`internal`). The reasons a title routinely does
/// not plan here (nothing on disk renders its API, its runtime is not installed yet, no Windows
/// program in its folder: `unsupported`, `not_found`, `invalid_input`) are only a debug line.
pub(crate) fn floor_warns(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Integrity | ErrorKind::Internal)
}

/// Hands every installed Steam title, in every connected library folder, to the Steam prefix's
/// per-exe AppDefaults floor at once (`prefix::app_defaults_replace`, C15): after a library
/// refresh, an adopt, and the client's provisioning, repair or rebuild. Every installed title,
/// not only those planned into the Steam prefix, because Valve's Play can start any of them
/// (kickoff 11a, Core decision 2). A title whose plan fails keeps the keys the floor has for it,
/// with its exes refreshed ([`floor_keys`]). Nothing while there is no Steam prefix: the
/// provisioning that makes it calls this again. Best effort: a failure is logged.
pub(crate) async fn floor_all(s: &Services) {
    use crate::services::prefix::{ExeKeys, TitleFloor};
    if !steam_prefix_on_disk(&s.root.data) {
        return;
    }
    let data = s.root.data.clone();
    let titles = match blocking(move || Ok(super::titles::floor_exes(&data))).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(error = %e, "the AppDefaults floor's titles were not listed");
            return;
        }
    };
    let mut floor = std::collections::BTreeMap::new();
    let mut keep = std::collections::BTreeSet::new();
    for (id, exes) in titles {
        let Some(appid) = id.steam_appid() else {
            continue;
        };
        let keys = match floor_keys(s, appid).await {
            Some(keys) => keys,
            None => {
                keep.insert(id.clone());
                ExeKeys::default()
            }
        };
        floor.insert(id, TitleFloor { exes, keys });
    }
    if let Err(e) = crate::services::prefix::app_defaults_replace(s, floor, keep).await {
        tracing::warn!(error = %e, "the AppDefaults floor was not updated");
    }
}

/// [`floor_all`] for one title (`prefix::app_defaults_set`): after its install or update, and
/// after its uninstall, which removes its keys (it is then installed in no connected folder). A
/// title whose plan fails gets its exes and keeps the keys the floor has for it
/// (`prefix::app_defaults_set_exes`).
pub(crate) async fn floor_one(s: &Services, appid: u32) {
    if !steam_prefix_on_disk(&s.root.data) {
        return;
    }
    let data = s.root.data.clone();
    let exes = blocking(move || Ok(super::titles::floor_exes_of(&data, appid)))
        .await
        .ok()
        .flatten()
        .filter(|e| !e.is_empty());
    let id = GameId::steam(appid);
    let done = match exes {
        None => crate::services::prefix::app_defaults_set(s, &id, None).await,
        Some(exes) => match floor_keys(s, appid).await {
            Some(keys) => {
                let floor = crate::services::prefix::TitleFloor { exes, keys };
                crate::services::prefix::app_defaults_set(s, &id, Some(floor)).await
            }
            None => crate::services::prefix::app_defaults_set_exes(s, &id, exes).await,
        },
    };
    if let Err(e) = done {
        tracing::warn!(appid, error = %e, "the AppDefaults floor was not updated");
    }
}

// ---- sign-out's Steam prefix ----------------------------------------------------------------

/// Whether any Steam prefix (`prefixes/steam-…`) is on disk.
pub(crate) fn steam_prefix_on_disk(data: &Path) -> bool {
    std::fs::read_dir(wtm_prefix::layout::prefixes_dir(data)).is_ok_and(|rd| {
        rd.flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("steam-"))
    })
}

/// Sign-out's "delete the Steam prefix" (§12.2 step 13): refused while a game runs in it;
/// otherwise the client is stopped and the prefix deleted (game files live outside it).
/// `Ok(false)` when there is none.
pub(crate) async fn delete_steam_prefix(s: &Services) -> Result<bool, CoreError> {
    if !steam_prefix_on_disk(&s.root.data) {
        return Ok(false);
    }
    let built = super::client::build(s, false).await?;
    let prefix = built.client.prefix_id();
    if prefix_in_use(s, &prefix).await? {
        return Err(CoreError::busy(
            "a game is running in the Steam prefix; quit it before deleting the prefix",
        ));
    }
    built.client.delete_prefix(&JobCx::detached()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: SteamFacts = SteamFacts {
        exists: true,
        running: false,
        state: SteamClientState::Stopped,
        in_use: false,
        snapshot: true,
    };

    #[test]
    fn steam_deps_stage_never_runs_beside_a_served_prefix() {
        use Stage::{Install, Launch};
        use SteamClientState as St;
        use SteamPrep::{Provision, Ready, StopClient, Wait};
        let absent = SteamFacts {
            exists: false,
            state: St::Absent,
            ..OFF
        };
        let idle = SteamFacts {
            running: true,
            state: St::Ready,
            ..OFF
        };
        // Provisioning and stopping belong to a launch: an install changes nothing.
        assert_eq!(steam_prep(Install, absent), Wait(NO_STEAM_PREFIX));
        assert_eq!(steam_prep(Install, idle), Wait(STEAM_PREFIX_IN_USE));
        assert_eq!(steam_prep(Install, OFF), Ready);
        assert_eq!(steam_prep(Launch, absent), Provision);
        assert_eq!(steam_prep(Launch, OFF), Ready);
        assert_eq!(steam_prep(Launch, idle), StopClient);
        // A running game is never stopped for it, at any stage.
        for stage in [Install, Launch] {
            let playing = SteamFacts {
                in_use: true,
                ..idle
            };
            assert_eq!(steam_prep(stage, playing), Wait(STEAM_PREFIX_IN_USE));
        }
    }

    /// Valve's login window, possibly with the user typing, is never stopped; nor is a client on
    /// its way there. Only a `Ready` client is idle (the rule of `IdleStop`).
    #[test]
    fn steam_acf_a_running_client_restarts_only_when_it_is_idle() {
        use super::{AcfFacts, AfterAcf, after_acf};
        const READY: AcfFacts = AcfFacts {
            needs_client: true,
            running: true,
            state: SteamClientState::Ready,
            in_use: false,
        };
        assert_eq!(after_acf(READY), AfterAcf::Restart);
        // A game runs in it: it stays, and the user is told.
        assert_eq!(
            after_acf(AcfFacts {
                in_use: true,
                ..READY
            }),
            AfterAcf::Tell
        );
        // A login window or a client still starting is never stopped.
        for state in [
            SteamClientState::NeedsLogin,
            SteamClientState::Starting,
            SteamClientState::Stopped,
        ] {
            assert_eq!(after_acf(AcfFacts { state, ..READY }), AfterAcf::Tell);
        }
        // No client running: it reads the acf at its next start.
        assert_eq!(
            after_acf(AcfFacts {
                running: false,
                state: SteamClientState::Stopped,
                ..READY
            }),
            AfterAcf::Nothing
        );
        // A DRM-free title has no use for the client: nobody's session is disturbed for it.
        assert_eq!(
            after_acf(AcfFacts {
                needs_client: false,
                ..READY
            }),
            AfterAcf::Nothing
        );
    }

    #[test]
    fn steam_deps_stage_never_stops_a_client_that_is_not_ready() {
        for state in [
            SteamClientState::NeedsLogin,
            SteamClientState::Starting,
            SteamClientState::Updating,
            SteamClientState::Broken,
        ] {
            let f = SteamFacts {
                running: true,
                state,
                ..OFF
            };
            assert_eq!(
                steam_prep(Stage::Launch, f),
                SteamPrep::Wait(STEAM_CLIENT_BUSY),
                "{state:?}"
            );
        }
    }

    /// With every step in `AppliedState` there is no snapshot, so no client is stopped or
    /// provisioned: `reg query`s work beside it.
    #[test]
    fn steam_deps_stage_stops_nothing_when_no_step_is_missing() {
        use Stage::{Install, Launch};
        for stage in [Install, Launch] {
            for in_use in [false, true] {
                let f = SteamFacts {
                    running: true,
                    state: SteamClientState::Ready,
                    in_use,
                    snapshot: false,
                    ..OFF
                };
                assert_eq!(steam_prep(stage, f), SteamPrep::Ready);
            }
            // Only checks left and no prefix: not worth a client; the gate provisions it anyway.
            let none = SteamFacts {
                exists: false,
                state: SteamClientState::Absent,
                snapshot: false,
                ..OFF
            };
            assert_eq!(steam_prep(stage, none), SteamPrep::Wait(NO_STEAM_PREFIX));
        }
    }

    #[test]
    fn steam_deps_a_wait_keeps_what_the_record_knew() {
        let earlier = DepsState {
            prefix: Some("g-x-67e29fb3".into()),
            steps: vec!["old".into()],
            needs: vec!["needs-redist:dotnet48".into()],
            ..DepsState::default()
        };
        let now = DepsState {
            prefix: None,
            steps: vec!["vcrun2022-x64".into()],
            needs: vec![
                "needs-redist:openal-2.0.7".into(),
                "needs-redist:dotnet48".into(),
            ],
            retry: vec!["vcrun2022-x64".into()],
            pending: Some("wait".into()),
        };
        assert_eq!(
            waited(earlier, now),
            DepsState {
                prefix: Some("g-x-67e29fb3".into()),
                steps: vec!["vcrun2022-x64".into()],
                needs: vec![
                    "needs-redist:dotnet48".into(),
                    "needs-redist:openal-2.0.7".into()
                ],
                retry: vec!["vcrun2022-x64".into()],
                pending: Some("wait".into()),
            }
        );
    }

    /// A launch between its gate and its first window keeps the client from counting as idle.
    #[tokio::test]
    async fn steam_idle_stop_sees_a_launch_in_the_slot() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        std::fs::create_dir_all(wtm_store::Paths::custom(data).locks()).unwrap();
        let rt = wtm_testkit::fixtures::sikarugir(data);
        let prefix = PrefixId::steam_local(&rt.spec.artifact.sha8()).unwrap();
        assert!(!launching(data, &prefix));
        let slot = wtm_supervisor::steam::LaunchSlot::acquire(
            data,
            &prefix,
            Duration::from_secs(1),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(launching(data, &prefix));
        drop(slot);
        assert!(!launching(data, &prefix));
    }
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    use std::sync::Mutex;

    /// The watch follows the setting: a change stops the old one and starts a new one, a start
    /// that fails is tried again, and `cancel` ends whatever runs.
    #[tokio::test(start_paused = true)]
    async fn the_idle_stop_follows_the_setting_until_it_is_cancelled() {
        let tick = Duration::from_secs(30);
        let cancel = CancellationToken::new();
        let wanted = Mutex::new(vec![10, 10, 10, 1, 1, 0]);
        let started: Mutex<Vec<(u32, CancellationToken)>> = Mutex::new(Vec::new());
        let failed = Mutex::new(false);
        let setting = || async {
            let mut w = wanted.lock().unwrap();
            if w.len() > 1 {
                Some(w.remove(0))
            } else {
                w.first().copied()
            }
        };
        let start = |minutes: u32, token: CancellationToken| {
            let (failed, started) = (&failed, &started);
            async move {
                if !std::mem::replace(&mut *failed.lock().unwrap(), true) {
                    return Err(CoreError::not_found("no client yet"));
                }
                started.lock().unwrap().push((minutes, token.clone()));
                Ok(tokio::spawn(async move { token.cancelled().await }))
            }
        };
        let stop = cancel.clone();
        let run = async {
            tokio::time::sleep(tick * 8).await;
            stop.cancel();
        };
        tokio::join!(follow_setting(setting, start, tick, cancel.clone()), run);
        let started = started.into_inner().unwrap();
        let minutes: Vec<u32> = started.iter().map(|(m, _)| *m).collect();
        assert_eq!(
            minutes,
            [10, 1, 0],
            "one watch per value, the failed start retried"
        );
        assert!(
            started.iter().all(|(_, t)| t.is_cancelled()),
            "none is left"
        );
    }
}

/// Finding 33: a launch on its way holds the idle stop off, and waits for one under way.
#[cfg(test)]
mod idle_hold_tests {
    use super::*;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::wiring::{DataRoot, Seams};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use wtm_steam::client::idle::{IdleTarget, stop_if_idle};

    /// How the fake client's stop behaves.
    enum Stop {
        AtOnce,
        Takes(Duration),
        Parks,
    }

    /// A ready client that counts its stops.
    struct FakeClient {
        how: Stop,
        stops: AtomicU32,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        done: AtomicBool,
    }

    impl FakeClient {
        fn new(how: Stop) -> Arc<FakeClient> {
            Arc::new(FakeClient {
                how,
                stops: AtomicU32::new(0),
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
                done: AtomicBool::new(false),
            })
        }
    }

    #[async_trait::async_trait]
    impl IdleTarget for FakeClient {
        async fn state(&self) -> SteamClientState {
            if self.done.load(Ordering::SeqCst) {
                SteamClientState::Stopped
            } else {
                SteamClientState::Ready
            }
        }

        async fn stop(&self) -> Result<(), CoreError> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            match self.how {
                Stop::AtOnce => {}
                Stop::Takes(d) => tokio::time::sleep(d).await,
                Stop::Parks => self.release.notified().await,
            }
            self.done.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    fn target(client: &Arc<FakeClient>, data: &Path) -> IdleClient {
        IdleClient {
            client: client.clone(),
            data: data.to_path_buf(),
            wait: None,
        }
    }

    fn root(tmp: &tempfile::TempDir) -> std::path::PathBuf {
        let data = tmp.path().join("data");
        std::fs::create_dir_all(wtm_store::Paths::custom(&data).locks()).unwrap();
        data
    }

    /// The behavioural proof of the finding: before the fix a launch holding its files (planning,
    /// dependencies, the gate, the saves move) was invisible to the idle watch.
    #[tokio::test]
    async fn a_launch_holding_its_files_keeps_the_client_from_counting_as_idle() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let bus = EventBus::new();
        let s = Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(data.clone()),
            seams: Seams::new(),
        };
        let rt = wtm_testkit::fixtures::sikarugir(&data);
        let prefix = PrefixId::steam_local(&rt.spec.artifact.sha8()).unwrap();
        let users = client_users(&s, prefix);
        assert_eq!(users(), 0);
        let hold = hold_files(&data, 588430).await.unwrap();
        assert_eq!(users(), 1, "a launch on its way is a user of the client");
        drop(hold);
        assert_eq!(users(), 0, "and stops being one when it returns");
    }

    #[tokio::test]
    async fn an_idle_stop_refuses_while_a_launch_is_on_its_way() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::AtOnce);
        let hold = hold_files(&data, 588430).await.unwrap();
        let err = stop_if_idle(&target(&client, &data), &|| 0)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Busy);
        assert_eq!(client.stops.load(Ordering::SeqCst), 0, "never reached");
        drop(hold);
        assert!(stop_if_idle(&target(&client, &data), &|| 0).await.unwrap());
        assert_eq!(client.stops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_launch_waits_for_an_idle_stop_already_under_way() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::Takes(Duration::from_secs(40)));
        let stopping = {
            let t = target(&client, &data);
            tokio::spawn(async move { stop_if_idle(&t, &|| 0).await })
        };
        client.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let hold = hold_files(&data, 588430).await.unwrap();
        assert!(
            client.done.load(Ordering::SeqCst),
            "the stop ended before the launch went on"
        );
        assert!(t0.elapsed() >= Duration::from_secs(39));
        assert!(stopping.await.unwrap().unwrap());
        drop(hold);
    }

    #[tokio::test(start_paused = true)]
    async fn a_launch_goes_on_when_an_idle_stop_outlasts_its_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::Parks);
        let stopping = {
            let t = target(&client, &data);
            tokio::spawn(async move { stop_if_idle(&t, &|| 0).await })
        };
        client.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let hold = hold_files(&data, 588430).await.unwrap();
        let waited = t0.elapsed();
        assert!(waited >= IDLE_STOP_WAIT, "{waited:?}");
        assert!(
            waited < IDLE_STOP_WAIT + Duration::from_secs(1),
            "{waited:?}"
        );
        assert!(!client.done.load(Ordering::SeqCst));
        stopping.abort();
        drop(hold);
    }

    /// Review change A, kept for the watch: its stop never waits for another. (A process's last
    /// act now waits instead, below; its dev lock give-back no longer depends on this.)
    #[tokio::test(start_paused = true)]
    async fn a_second_idle_stop_refuses_at_once_while_one_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::Parks);
        let stopping = {
            let t = target(&client, &data);
            tokio::spawn(async move { stop_if_idle(&t, &|| 0).await })
        };
        client.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let err = stop_if_idle(&target(&client, &data), &|| 0)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Busy);
        assert_eq!(t0.elapsed(), Duration::ZERO, "refused without waiting");
        assert_eq!(client.stops.load(Ordering::SeqCst), 1);
        client.release.notify_one();
        assert!(stopping.await.unwrap().unwrap());
    }

    fn last_act(client: &Arc<FakeClient>, data: &Path) -> IdleClient {
        IdleClient {
            wait: Some(IDLE_STOP_WAIT),
            ..target(client, data)
        }
    }

    /// Decision 25 (b), finding 42's residual: a process's last act that meets the watch's stop
    /// under way waits for it (Steam's own shutdown is never cut short), then finds the client
    /// stopped and stops nothing again. It used to refuse `busy` at once, and the process ended
    /// partway through that stop.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_waits_for_an_idle_stop_already_under_way() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::Takes(Duration::from_secs(60)));
        let watch = {
            let t = target(&client, &data);
            tokio::spawn(async move { stop_if_idle(&t, &|| 0).await })
        };
        client.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let r = stop_if_idle(&last_act(&client, &data), &|| 0).await;
        assert!(r.is_ok(), "{r:?}");
        assert!(
            client.done.load(Ordering::SeqCst),
            "returned after that stop"
        );
        assert!(
            t0.elapsed() >= Duration::from_secs(59),
            "{:?}",
            t0.elapsed()
        );
        assert!(t0.elapsed() < IDLE_STOP_WAIT, "{:?}", t0.elapsed());
        assert_eq!(client.stops.load(Ordering::SeqCst), 1, "no second stop");
        assert!(watch.await.unwrap().unwrap());
    }

    /// Its wait is bounded: a stop under way that outlasts it is `busy`, as before.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_waits_for_an_idle_stop_under_way_only_up_to_its_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::Parks);
        let watch = {
            let t = target(&client, &data);
            tokio::spawn(async move { stop_if_idle(&t, &|| 0).await })
        };
        client.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let err = stop_if_idle(&last_act(&client, &data), &|| 0)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Busy);
        assert_eq!(t0.elapsed(), IDLE_STOP_WAIT);
        assert_eq!(client.stops.load(Ordering::SeqCst), 1);
        client.release.notify_one();
        assert!(watch.await.unwrap().unwrap());
    }

    /// With no stop under way the last act stops a ready client at once, as before.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_stops_a_ready_idle_client_without_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::AtOnce);
        let t0 = tokio::time::Instant::now();
        assert!(
            stop_if_idle(&last_act(&client, &data), &|| 0)
                .await
                .unwrap()
        );
        assert_eq!(t0.elapsed(), Duration::ZERO);
        assert_eq!(client.stops.load(Ordering::SeqCst), 1);
    }

    /// The review of this change: the app's quit has cancelled the starts at its beginning, so by
    /// the last act none is in flight, but a Play still holds its files (before the gate, where the
    /// cancel ends it). The last act waits for that launch to unwind, then stops the ready client;
    /// before, it refused `busy` at once and the client outlived the app (hard rule 6).
    #[tokio::test(start_paused = true)]
    async fn the_last_act_waits_for_a_launch_on_its_way_after_the_quit_s_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::AtOnce);
        let hold = hold_files(&data, 588430).await.unwrap();
        assert_eq!(cancel_client_starts(&data), 0, "nothing at the gate yet");
        let unwinding = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            drop(hold);
        });
        let t0 = tokio::time::Instant::now();
        cancel_and_settle_client_starts(&data).await;
        let waited = t0.elapsed();
        assert!(waited >= Duration::from_secs(1), "{waited:?}");
        assert!(waited < LAUNCH_UNWIND_WAIT, "{waited:?}");
        unwinding.await.unwrap();
        assert!(
            stop_if_idle(&last_act(&client, &data), &|| 0)
                .await
                .unwrap()
        );
        assert_eq!(client.stops.load(Ordering::SeqCst), 1);
    }

    /// That wait is bounded: a launch still on its way after it keeps the client, as before.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_waits_for_a_launch_on_its_way_only_up_to_its_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let client = FakeClient::new(Stop::AtOnce);
        let hold = hold_files(&data, 588430).await.unwrap();
        let t0 = tokio::time::Instant::now();
        cancel_and_settle_client_starts(&data).await;
        let waited = t0.elapsed();
        assert!(waited >= LAUNCH_UNWIND_WAIT, "{waited:?}");
        assert!(
            waited < LAUNCH_UNWIND_WAIT + Duration::from_millis(100),
            "{waited:?}"
        );
        let err = stop_if_idle(&last_act(&client, &data), &|| 0)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Busy);
        assert_eq!(client.stops.load(Ordering::SeqCst), 0);
        drop(hold);
    }
}

/// Decision 25 (b), finding 24: a process's last act cancels the client starts it has at the
/// Steam gate (a speculative warm's, a Play's), waits a bounded while for them, and gives the dev
/// lock back within its bound whatever the stop does.
#[cfg(test)]
mod quit_cancel_tests {
    use super::*;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::wiring::{DataRoot, Seams};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use wtm_model::{
        InstalledPrefix, InstalledRuntime, Linger, PrefixHandle, PrefixProcesses, ProcessSpec,
        SessionIo, StartedProcess, ToolOutput, WineExec, WineTool,
    };

    /// What a start at the gate does once it is cancelled.
    #[derive(Clone, Copy)]
    enum OnCancel {
        /// Kills the client it started, which takes this long, and returns `cancelled`.
        Kills(Duration),
        /// Never returns (a start stuck past its own bounds).
        Ignores,
        /// Got through just as the cancel came.
        Ready,
    }

    /// A client still starting, whose start parks until it is cancelled.
    struct Starting {
        on_cancel: OnCancel,
        entered: tokio::sync::Notify,
        starts: AtomicU32,
        killed: AtomicBool,
    }

    impl Starting {
        fn new(on_cancel: OnCancel) -> Arc<Starting> {
            Arc::new(Starting {
                on_cancel,
                entered: tokio::sync::Notify::new(),
                starts: AtomicU32::new(0),
                killed: AtomicBool::new(false),
            })
        }
    }

    #[async_trait::async_trait]
    impl SteamClientHost for Starting {
        async fn state(&self) -> SteamClientState {
            SteamClientState::Starting
        }

        async fn ensure_ready(&self, _show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            cx.cancel.cancelled().await;
            match self.on_cancel {
                OnCancel::Kills(d) => {
                    tokio::time::sleep(d).await;
                    self.killed.store(true, Ordering::SeqCst);
                    Err(CoreError::cancelled())
                }
                OnCancel::Ignores => std::future::pending().await,
                OnCancel::Ready => Ok(()),
            }
        }
    }

    /// Counts the dev lock give-backs.
    #[derive(Default)]
    struct Releases(AtomicU32);

    #[async_trait::async_trait]
    impl WineExec for Releases {
        async fn run_tool(
            &self,
            _p: &PrefixHandle,
            _t: WineTool,
            _d: Duration,
        ) -> Result<ToolOutput, CoreError> {
            Err(CoreError::unsupported("releases"))
        }
    }

    #[async_trait::async_trait]
    impl PrefixProcesses for Releases {
        async fn attach(
            &self,
            _p: &InstalledPrefix,
            _r: &InstalledRuntime,
        ) -> Result<PrefixHandle, CoreError> {
            Err(CoreError::unsupported("releases"))
        }
        async fn ensure_server(
            &self,
            _p: &PrefixId,
            _l: Linger,
        ) -> Result<PrefixHandle, CoreError> {
            Err(CoreError::unsupported("releases"))
        }
        async fn spawn(
            &self,
            _s: ProcessSpec,
            _io: &SessionIo,
        ) -> Result<StartedProcess, CoreError> {
            Err(CoreError::unsupported("releases"))
        }
        async fn reg_import(
            &self,
            _p: &PrefixId,
            _o: &[wtm_model::PrefixOp],
        ) -> Result<(), CoreError> {
            Err(CoreError::unsupported("releases"))
        }
        async fn stop(&self, _p: &PrefixId, _t: StopTarget, _m: StopMode) -> Result<(), CoreError> {
            Ok(())
        }
        async fn release_idle(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A scratch root (no client can be built there) with `host` as its Steam gate's client.
    fn services(tmp: &tempfile::TempDir, host: Arc<Starting>, releases: Arc<Releases>) -> Services {
        let data = tmp.path().join("data");
        std::fs::create_dir_all(wtm_store::Paths::custom(&data).locks()).unwrap();
        let bus = EventBus::new();
        Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(data),
            seams: Seams::new()
                .with_steam_client(host)
                .with_prefix_processes(releases),
        }
    }

    fn start_on(host: Arc<dyn SteamClientHost>) -> tokio::task::JoinHandle<Result<(), CoreError>> {
        tokio::spawn(async move { host.ensure_ready(false, &JobCx::detached()).await })
    }

    /// The finding itself: a warm's start (whose own token nothing cancels, `sessions/warm.rs`)
    /// is cancelled by the last act, which returns only once that start has stopped its client.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_cancels_a_warm_client_start_and_waits_for_it() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Starting::new(OnCancel::Kills(Duration::from_secs(20)));
        let releases = Arc::new(Releases::default());
        let s = services(&tmp, host.clone(), releases.clone());
        let warm = start_on(warm_host(&s));
        host.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let _ = stop_idle_client(&s).await;
        assert!(
            host.killed.load(Ordering::SeqCst),
            "returned after the kill"
        );
        assert!(
            t0.elapsed() >= Duration::from_secs(20),
            "{:?}",
            t0.elapsed()
        );
        assert!(t0.elapsed() < START_CANCEL_WAIT, "{:?}", t0.elapsed());
        let e = warm.await.unwrap().unwrap_err();
        assert!(e.is_cancellation(), "{e:?}");
        assert_eq!(
            releases.0.load(Ordering::SeqCst),
            1,
            "the lock still goes back"
        );
    }

    /// Dialog 7, "Yes, cancel it too": a Play still waiting for Steam at the gate is cancelled the
    /// same way.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_cancels_a_play_waiting_at_the_steam_gate_too() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Starting::new(OnCancel::Kills(Duration::from_secs(1)));
        let s = services(&tmp, host.clone(), Arc::new(Releases::default()));
        let play = start_on(client_host(&s));
        host.entered.notified().await;
        let _ = stop_idle_client(&s).await;
        assert!(host.killed.load(Ordering::SeqCst));
        assert!(play.await.unwrap().unwrap_err().is_cancellation());
    }

    /// The cancel lasts for the process: a start after it never reaches the client.
    #[tokio::test(start_paused = true)]
    async fn a_client_start_after_the_last_act_is_cancelled_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Starting::new(OnCancel::Kills(Duration::ZERO));
        let s = services(&tmp, host.clone(), Arc::new(Releases::default()));
        let _ = stop_idle_client(&s).await;
        for h in [warm_host(&s), client_host(&s)] {
            let e = h.ensure_ready(false, &JobCx::detached()).await.unwrap_err();
            assert!(e.is_cancellation(), "{e:?}");
        }
        assert_eq!(host.starts.load(Ordering::SeqCst), 0);
    }

    /// A start that got through just as the cancel came goes no further: the process is ending.
    #[tokio::test(start_paused = true)]
    async fn a_client_start_that_got_through_as_the_cancel_came_is_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Starting::new(OnCancel::Ready);
        let s = services(&tmp, host.clone(), Arc::new(Releases::default()));
        let warm = start_on(warm_host(&s));
        host.entered.notified().await;
        let _ = stop_idle_client(&s).await;
        assert!(warm.await.unwrap().unwrap_err().is_cancellation());
    }

    /// A start that does not end after its cancel holds the last act up only to its bound; the dev
    /// lock still goes back.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_waits_for_a_stuck_start_only_up_to_its_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Starting::new(OnCancel::Ignores);
        let releases = Arc::new(Releases::default());
        let s = services(&tmp, host.clone(), releases.clone());
        let warm = start_on(warm_host(&s));
        host.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let _ = stop_idle_client(&s).await;
        let took = t0.elapsed();
        assert!(took >= START_CANCEL_WAIT, "{took:?}");
        assert!(
            took < START_CANCEL_WAIT + Duration::from_secs(1),
            "{took:?}"
        );
        assert_eq!(releases.0.load(Ordering::SeqCst), 1);
        assert!(!warm.is_finished());
        warm.abort();
    }

    /// Nothing in flight: the cancel costs the last act nothing.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_with_no_start_in_flight_does_not_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let s = services(
            &tmp,
            Starting::new(OnCancel::Ignores),
            Arc::new(Releases::default()),
        );
        let t0 = tokio::time::Instant::now();
        let _ = stop_idle_client(&s).await;
        assert_eq!(t0.elapsed(), Duration::ZERO);
    }

    /// The review of plan 25b: the app's quit bounds the whole call, and a bound that dropped the
    /// stop dropped the dev lock give-back with it (finding 41's owner-dead lock). The last act
    /// bounds its own steps and gives the lock back after them, whatever they do.
    #[tokio::test(start_paused = true)]
    async fn the_last_act_gives_the_dev_lock_back_after_its_bound_whatever_the_stop_does() {
        let tmp = tempfile::tempdir().unwrap();
        let releases = Arc::new(Releases::default());
        let s = services(&tmp, Starting::new(OnCancel::Ignores), releases.clone());
        let t0 = tokio::time::Instant::now();
        let e = then_release(
            &s,
            QUIT_CLIENT_BOUND,
            std::future::pending::<Result<bool, CoreError>>(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Timeout);
        assert_eq!(t0.elapsed(), QUIT_CLIENT_BOUND);
        assert_eq!(releases.0.load(Ordering::SeqCst), 1);
    }

    /// The bounds add up (see [`QUIT_CLIENT_BOUND`]): a cancelled start's wait, or a ready
    /// client's graceful stop with the product's timings, each fit inside it, with a margin.
    #[test]
    fn the_last_act_s_bound_covers_a_cancelled_start_and_a_graceful_stop() {
        let t = wtm_steam::client::ClientTimings::default();
        let graceful = t.tool + t.shutdown_grace + t.stop;
        assert!(START_CANCEL_WAIT > t.poll + t.stop, "{START_CANCEL_WAIT:?}");
        assert!(QUIT_CLIENT_BOUND >= START_CANCEL_WAIT + LAUNCH_UNWIND_WAIT);
        assert!(
            QUIT_CLIENT_BOUND >= graceful + Duration::from_secs(5),
            "{graceful:?}"
        );
        // No start in flight, a launch unwinding, then a graceful stop: still inside, with the
        // kill's margin.
        assert!(
            QUIT_CLIENT_BOUND >= LAUNCH_UNWIND_WAIT + graceful + Duration::from_secs(2),
            "{graceful:?}"
        );
    }

    /// `app/src-tauri/src/quit.rs` mirrors this bound as `CORE_CLIENT_BOUND` (not reachable from
    /// there) and keeps its `CLIENT_STOP_WAIT` 5 s above it. Raising it here without raising both
    /// there would let the app's outer bound drop the dev lock give-back again: change all three.
    #[test]
    fn the_last_act_s_bound_is_the_one_the_app_s_quit_mirrors() {
        assert_eq!(QUIT_CLIENT_BOUND, Duration::from_secs(80));
    }

    /// The app's quit cancels the starts as soon as it begins (the end of its idle stop), so they
    /// do not go on while it stops the games first.
    #[tokio::test(start_paused = true)]
    async fn the_quit_s_beginning_cancels_the_client_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Starting::new(OnCancel::Kills(Duration::ZERO));
        let s = services(&tmp, host.clone(), Arc::new(Releases::default()));
        let cancel = CancellationToken::new();
        let idle = {
            let (s, cancel) = (owned(&s), cancel.clone());
            tokio::spawn(async move { idle_stop(&s, cancel).await })
        };
        let warm = start_on(warm_host(&s));
        host.entered.notified().await;
        cancel.cancel();
        idle.await.unwrap();
        assert!(warm.await.unwrap().unwrap_err().is_cancellation());
        assert!(host.killed.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod quit_tests {
    use super::*;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::wiring::{DataRoot, Seams};
    use wtm_model::{
        EnvSet, LaunchModel, Millis, PrefixProcesses, ProcClass, ProcessSpec, Qos, ReadyProbe,
        SessionIo, SyncMode,
    };
    use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig, Timings};
    use wtm_testkit::fixtures;
    use wtm_testkit::script::Script;

    /// fix/m3-small item 4 and its review: the app's quit and the end of a CLI `run` end with
    /// `stop_idle_client` (`Core::stop_idle_steam_client`), and AppKit's `exit` never drops the
    /// supervisor. A stop no longer gives the dev Wine lock back by itself (an operation's next
    /// step may start Wine again), so this last act does, at once, whether or not there was a
    /// client to stop (here none: no Steam prefix), once nothing of ours runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_last_act_of_a_process_gives_the_dev_lock_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(dir.path().join("data"));
        let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
            Some(fixtures::artifact_root(&root.data, r))
        })
        .unwrap();
        let bins = fixtures::FakeWineBins::locate().unwrap();
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
        let lock = dir.path().join("wine.lock");
        let cfg = SupervisorConfig::new(
            wtm_supervisor::config::current_session().unwrap(),
            &root.data,
            &root.logs,
            catalog.signatures.clone(),
        )
        .with_lock(DevLockPolicy::At(lock.clone()))
        .with_timings(Timings {
            quiet_wait: Duration::from_secs(2),
            lock_idle_grace: Duration::from_secs(60),
            ..Timings::default()
        });
        let sup = Supervisor::with_displays(
            cfg,
            std::sync::Arc::new(wtm_supervisor::os::SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        );
        let prefix =
            fixtures::scratch_prefix(&dir.path().join("prefixes"), "quit", &rt, SyncMode::Msync)
                .unwrap();
        std::fs::create_dir_all(prefix.pfx.as_path()).unwrap();
        sup.attach(&prefix, &rt).await.unwrap();
        let bus = EventBus::new();
        let s = Services {
            jobs: JobManager::new(bus.clone()),
            bus: bus.clone(),
            root,
            seams: Seams::new().with_prefix_processes(Arc::new(sup.clone())),
        };
        let io = SessionIo {
            dir: fixtures::path(dir.path().join("session")),
            events: bus,
            cancel: CancellationToken::new(),
        };
        let spec = ProcessSpec {
            prefix: prefix.meta.id.clone(),
            program: Script::hangs().program(),
            extra_env: EnvSet::new(),
            launch_model: LaunchModel::Plain,
            class: ProcClass::Steam,
            qos: Qos::UserInitiated,
            log: fixtures::path(dir.path().join("logs/client.log")),
            ready: ReadyProbe::None,
            ready_deadline: Millis::from_secs(10),
        };
        let p = sup.spawn(spec.clone(), &io).await.unwrap();
        assert!(lock.is_dir(), "taken before the first wineserver");
        sup.stop(&prefix.meta.id, StopTarget::All, StopMode::Kill)
            .await
            .unwrap();
        assert!(!sup.is_running(p.pid));
        assert!(
            lock.is_dir(),
            "a stop keeps it for an operation's next step"
        );
        let _ = stop_idle_client(&s).await;
        assert!(
            !lock.is_dir(),
            "given back by the time the last act returned"
        );
        // Never while something of ours runs.
        let p = sup.spawn(spec, &io).await.unwrap();
        let _ = stop_idle_client(&s).await;
        assert!(lock.is_dir(), "kept while a process of ours runs");
        assert!(sup.is_running(p.pid));
        sup.shutdown().await.unwrap();
        assert!(!lock.is_dir());
    }

    /// The client's stop, as the idle watch runs it: a second, then the kill of the prefix.
    struct KillsTheClient {
        sup: Supervisor,
        prefix: PrefixId,
        entered: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl wtm_steam::client::idle::IdleTarget for KillsTheClient {
        async fn state(&self) -> SteamClientState {
            SteamClientState::Ready
        }

        async fn stop(&self) -> Result<(), CoreError> {
            self.entered.notify_one();
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.sup
                .stop(&self.prefix, StopTarget::All, StopMode::Kill)
                .await
        }
    }

    /// Finding 33 over fake Wine: a launch that meets an idle stop under way goes on only once
    /// the client's processes are gone, so its gate finds the client stopped (and starts it)
    /// instead of passing on one that is going away.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_idle_stop_under_way_ends_the_client_before_a_launch_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(dir.path().join("data"));
        let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
            Some(fixtures::artifact_root(&root.data, r))
        })
        .unwrap();
        let bins = fixtures::FakeWineBins::locate().unwrap();
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
        let cfg = SupervisorConfig::new(
            wtm_supervisor::config::current_session().unwrap(),
            &root.data,
            &root.logs,
            catalog.signatures.clone(),
        )
        .with_lock(DevLockPolicy::At(dir.path().join("wine.lock")))
        .with_timings(Timings {
            quiet_wait: Duration::from_secs(2),
            ..Timings::default()
        });
        let sup = Supervisor::with_displays(
            cfg,
            std::sync::Arc::new(wtm_supervisor::os::SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        );
        let prefix =
            fixtures::scratch_prefix(&dir.path().join("prefixes"), "idle", &rt, SyncMode::Msync)
                .unwrap();
        std::fs::create_dir_all(prefix.pfx.as_path()).unwrap();
        sup.attach(&prefix, &rt).await.unwrap();
        let io = SessionIo {
            dir: fixtures::path(dir.path().join("session")),
            events: EventBus::new(),
            cancel: CancellationToken::new(),
        };
        let spec = ProcessSpec {
            prefix: prefix.meta.id.clone(),
            program: Script::hangs().program(),
            extra_env: EnvSet::new(),
            launch_model: LaunchModel::Plain,
            class: ProcClass::Steam,
            qos: Qos::UserInitiated,
            log: fixtures::path(dir.path().join("logs/client.log")),
            ready: ReadyProbe::None,
            ready_deadline: Millis::from_secs(10),
        };
        let p = sup.spawn(spec, &io).await.unwrap();
        let client = Arc::new(KillsTheClient {
            sup: sup.clone(),
            prefix: prefix.meta.id.clone(),
            entered: tokio::sync::Notify::new(),
        });
        let stopping = {
            let t = IdleClient {
                client: client.clone(),
                data: root.data.clone(),
                wait: None,
            };
            tokio::spawn(async move { wtm_steam::client::idle::stop_if_idle(&t, &|| 0).await })
        };
        client.entered.notified().await;
        assert!(sup.is_running(p.pid), "the stop is under way, not done");
        let hold = hold_files(&root.data, 588430).await.unwrap();
        assert!(
            !sup.is_running(p.pid),
            "the launch went on only after the client was gone"
        );
        assert!(stopping.await.unwrap().unwrap());
        drop(hold);
        sup.shutdown().await.unwrap();
    }
}

#[cfg(test)]
mod end_idle_server_tests {
    use super::*;
    use std::sync::Mutex;
    use wtm_model::{
        InstalledPrefix, InstalledRuntime, Linger, PrefixHandle, PrefixProcesses, ProcessSpec,
        SessionIo, StartedProcess, ToolOutput, WineExec, WineTool,
    };

    /// A host whose prefix has `before` as its server until the stop, then what `after` lists,
    /// one answer per question, its last one from then on.
    struct Scripted {
        before: ProcRef,
        after: Mutex<Vec<Option<ProcRef>>>,
        stopped: Mutex<Vec<(PrefixId, StopTarget, StopMode)>>,
    }

    impl Scripted {
        fn new(before: ProcRef, after: &[Option<ProcRef>]) -> Scripted {
            Scripted {
                before,
                after: Mutex::new(after.to_vec()),
                stopped: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl WineExec for Scripted {
        async fn run_tool(
            &self,
            _p: &PrefixHandle,
            _t: WineTool,
            _d: Duration,
        ) -> Result<ToolOutput, CoreError> {
            Err(CoreError::unsupported("scripted"))
        }
    }

    #[async_trait::async_trait]
    impl PrefixProcesses for Scripted {
        async fn attach(
            &self,
            _p: &InstalledPrefix,
            _r: &InstalledRuntime,
        ) -> Result<PrefixHandle, CoreError> {
            Err(CoreError::unsupported("scripted"))
        }
        async fn ensure_server(
            &self,
            _p: &PrefixId,
            _l: Linger,
        ) -> Result<PrefixHandle, CoreError> {
            Err(CoreError::unsupported("scripted"))
        }
        async fn spawn(
            &self,
            _s: ProcessSpec,
            _io: &SessionIo,
        ) -> Result<StartedProcess, CoreError> {
            Err(CoreError::unsupported("scripted"))
        }
        async fn reg_import(
            &self,
            _p: &PrefixId,
            _o: &[wtm_model::PrefixOp],
        ) -> Result<(), CoreError> {
            Err(CoreError::unsupported("scripted"))
        }
        async fn stop(&self, p: &PrefixId, t: StopTarget, m: StopMode) -> Result<(), CoreError> {
            self.stopped.lock().unwrap().push((p.clone(), t, m));
            Ok(())
        }
        async fn server(&self, _p: &PrefixId) -> Result<Option<ProcRef>, CoreError> {
            if self.stopped.lock().unwrap().is_empty() {
                return Ok(Some(self.before));
            }
            let mut after = self.after.lock().unwrap();
            Ok(if after.len() > 1 {
                after.remove(0)
            } else {
                after.first().copied().flatten()
            })
        }
    }

    fn game_prefix() -> PrefixId {
        PrefixId::game("probed-game", "67e29fb3").unwrap()
    }

    const WARM: ProcRef = ProcRef {
        pid: 4_100,
        start_time: 1_794_700_000_000_000,
    };
    /// A server another process started in the prefix after the stop.
    const OTHER: ProcRef = ProcRef {
        pid: 4_207,
        start_time: WARM.start_time + 31_000_000,
    };

    /// The journal's answers, one per question, its last one from then on; `asked` counts them.
    struct Journal {
        live: Mutex<Vec<bool>>,
        asked: Mutex<u32>,
    }

    impl Journal {
        fn new(live: &[bool]) -> Journal {
            Journal {
                live: Mutex::new(live.to_vec()),
                asked: Mutex::new(0),
            }
        }

        async fn live(&self) -> Result<bool, CoreError> {
            *self.asked.lock().unwrap() += 1;
            let mut live = self.live.lock().unwrap();
            Ok(if live.len() > 1 {
                live.remove(0)
            } else {
                live.first().copied().unwrap_or(false)
            })
        }
    }

    async fn end(host: &Scripted, journal: &Journal) -> (Result<(), CoreError>, Duration) {
        let t0 = tokio::time::Instant::now();
        let r = end_server(host, &game_prefix(), WARM, "a test", || journal.live()).await;
        (r, t0.elapsed())
    }

    /// The server that was ended is the one waited for: it is still seen for a few polls (its
    /// start time as another reader of the process table rounds it), then the prefix has none.
    /// The journal is not asked: no other server was seen.
    #[tokio::test(start_paused = true)]
    async fn the_ended_server_is_waited_for_until_it_is_gone() {
        let dying = Some(ProcRef {
            start_time: WARM.start_time + 400_000,
            ..WARM
        });
        let host = Scripted::new(WARM, &[Some(WARM), dying, dying, None]);
        let journal = Journal::new(&[true]);
        let (r, took) = end(&host, &journal).await;
        r.unwrap();
        assert_eq!(took, Duration::from_millis(300), "three polls");
        assert_eq!(*journal.asked.lock().unwrap(), 0);
        assert_eq!(
            *host.stopped.lock().unwrap(),
            [(game_prefix(), StopTarget::All, StopMode::Kill)]
        );
    }

    /// The review's finding (2026-11-14): another process launches the game right after the
    /// stop, so the prefix has a server again, the game's. The wait was for "no server in the
    /// prefix": it ran its whole 10 s on a server that was never going to go, and then said the
    /// stopped one "is still running". Now a session in the journal ends the wait at once, and
    /// the message says what was seen.
    #[tokio::test(start_paused = true)]
    async fn another_server_with_a_session_after_the_stop_is_busy_at_once() {
        let host = Scripted::new(WARM, &[Some(OTHER)]);
        let (r, took) = end(&host, &Journal::new(&[true])).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
        assert!(
            e.message
                .contains("a session started in g-probed-game-67e29fb3 since the stop")
                && e.message.contains("(pid 4207)"),
            "{}",
            e.message
        );
        assert_eq!(took, Duration::ZERO, "not after the 10 s wait");

        // The stopped server is seen once more; then the other one, first without a session
        // (the launch's pre-warm starts a server before its row is written), then with it.
        let host = Scripted::new(WARM, &[Some(WARM), Some(OTHER)]);
        let journal = Journal::new(&[false, false, true]);
        let (r, took) = end(&host, &journal).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
        assert!(e.message.contains("a session started in"), "{}", e.message);
        assert_eq!(took, Duration::from_millis(300));
        assert_eq!(*journal.asked.lock().unwrap(), 3);
    }

    /// Another server with no session is waited for, as it always was: a client that was
    /// starting when the stop came brings one up, and it goes after its linger.
    #[tokio::test(start_paused = true)]
    async fn another_server_with_no_session_is_waited_for() {
        let straggler = Some(OTHER);
        let host = Scripted::new(
            WARM,
            &[Some(WARM), straggler, straggler, straggler, straggler, None],
        );
        let (r, took) = end(&host, &Journal::new(&[false])).await;
        r.unwrap();
        assert_eq!(took, Duration::from_millis(500));

        // One that stays is `busy` after the wait, and is not taken for the one that was ended.
        let host = Scripted::new(WARM, &[Some(OTHER)]);
        let (r, took) = end(&host, &Journal::new(&[false])).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
        assert!(
            e.message.contains("another wineserver (pid 4207) serves"),
            "{}",
            e.message
        );
        assert_eq!(took, SERVER_GONE);
    }

    /// A server that does not go is still `busy` after [`SERVER_GONE`], as before.
    #[tokio::test(start_paused = true)]
    async fn a_server_that_does_not_go_is_busy_after_the_wait() {
        let host = Scripted::new(WARM, &[Some(WARM)]);
        let (r, took) = end(&host, &Journal::new(&[true])).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
        assert!(
            e.message.contains("is still running after the stop"),
            "{}",
            e.message
        );
        assert_eq!(took, SERVER_GONE);
    }

    /// Services on a fresh scratch data root (no sessions journal dir yet).
    fn scratch_services() -> (tempfile::TempDir, Services) {
        use crate::events::EventBus;
        use crate::jobs::JobManager;
        use crate::wiring::{DataRoot, Seams};
        let dir = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(dir.path().join("data"));
        let bus = EventBus::new();
        let s = Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root,
            seams: Seams::new(),
        };
        (dir, s)
    }

    /// Services on a scratch data root whose sessions journal cannot be read (its dir is a file).
    fn unreadable_journal() -> (tempfile::TempDir, Services) {
        let (dir, s) = scratch_services();
        let j = crate::services::sessions::journal(&s);
        std::fs::create_dir_all(j.dir().parent().unwrap()).unwrap();
        std::fs::write(j.dir(), "not a directory").unwrap();
        assert!(j.list().is_err(), "the journal cannot be read");
        (dir, s)
    }

    /// Wave 5 "deps-stage-journal-fails-open": a sessions journal that cannot be read counts as
    /// a session in the prefix (it used to read as none, `unwrap_or_default`). This covers the
    /// decision `game_target` (the dependencies stage's DRM-free target) takes at
    /// `prefix_in_use` before it would call `end_idle_server`: `true` there returns
    /// `Wait(GAME_PREFIX_IN_USE)` and ends nothing, where `false` killed every process in the
    /// prefix, a running game's included. A journal that does not exist yet still reads "not in
    /// use". `game_target` itself is not driven here (it needs a full T1 fake-Wine world); a T1
    /// test of the whole stage is owed in a later wave.
    #[tokio::test]
    async fn an_unreadable_journal_counts_as_in_use() {
        let (_dir, s) = unreadable_journal();
        assert!(prefix_in_use(&s, &game_prefix()).await.unwrap());

        let (_fresh, s) = scratch_services();
        assert!(!prefix_in_use(&s, &game_prefix()).await.unwrap());
    }

    /// end_idle_server still ends the server it was given; an unreadable journal only makes
    /// another server found after the stop count as a session's (busy at once). The finding's
    /// own path, game_target, takes prefix_in_use's answer before end_idle_server (see
    /// an_unreadable_journal_counts_as_in_use); its message overstates 'a session started' when
    /// the journal cannot be read.
    #[tokio::test(start_paused = true)]
    async fn with_an_unreadable_journal_end_idle_server_is_busy_at_once() {
        let (_dir, s) = unreadable_journal();
        let host = Scripted::new(WARM, &[Some(OTHER)]);
        let t0 = tokio::time::Instant::now();
        let r = end_idle_server(&s, &host, &game_prefix(), WARM, "a test").await;
        let took = t0.elapsed();
        let e = r.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "{e:?}");
        assert!(e.message.contains("a session started in"), "{}", e.message);
        assert_eq!(took, Duration::ZERO, "not after the 10 s wait");
        assert_eq!(
            *host.stopped.lock().unwrap(),
            [(game_prefix(), StopTarget::All, StopMode::Kill)]
        );
    }
}

/// The display step's lock and order ([`display_step_locked`]) over a fake Steam prefix.
#[cfg(test)]
mod display_tests {
    use super::*;
    use crate::services::sessions::displays::{DisplayRefresh, Why};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use wtm_model::{DisplaysSinceStart, ServerDisplayState, ServerDisplays};
    use wtm_steam::client::idle::IdleTarget;

    /// How the fake's stop behaves.
    enum Stop {
        AtOnce,
        Takes(Duration),
        Parks,
        Fails,
    }

    /// The Steam prefix with a server that lived across a display change, until it is stopped.
    struct FakePrefix {
        how: Stop,
        /// A server serves the prefix (a stop or an end takes it away; the gate's start, which
        /// these tests leave out, would bring a fresh one).
        served: AtomicBool,
        client_runs: AtomicBool,
        ready: AtomicBool,
        session_live: AtomicBool,
        stops: AtomicU32,
        ends: AtomicU32,
        tells: AtomicU32,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    impl FakePrefix {
        fn new(how: Stop) -> Arc<FakePrefix> {
            Arc::new(FakePrefix {
                how,
                served: AtomicBool::new(true),
                client_runs: AtomicBool::new(true),
                ready: AtomicBool::new(true),
                session_live: AtomicBool::new(false),
                stops: AtomicU32::new(0),
                ends: AtomicU32::new(0),
                tells: AtomicU32::new(0),
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
            })
        }

        fn counts(&self) -> (u32, u32, u32) {
            (
                self.stops.load(Ordering::SeqCst),
                self.ends.load(Ordering::SeqCst),
                self.tells.load(Ordering::SeqCst),
            )
        }
    }

    #[async_trait::async_trait]
    impl DisplayTarget for FakePrefix {
        async fn displays(&self) -> Result<ServerDisplayState, CoreError> {
            if !self.served.load(Ordering::SeqCst) {
                return Ok(ServerDisplayState::NoServer);
            }
            Ok(ServerDisplayState::Serving(ServerDisplays {
                server: ProcRef {
                    pid: 4242,
                    start_time: 1,
                },
                since_start: DisplaysSinceStart::Changed,
                in_use: false,
                steam_client: self.client_runs.load(Ordering::SeqCst),
            }))
        }

        async fn usage(&self) -> SteamUse {
            SteamUse {
                session_live: self.session_live.load(Ordering::SeqCst),
                launching: false,
                ready: self.ready.load(Ordering::SeqCst),
            }
        }

        async fn stop_client(&self, _server: ProcRef) -> Result<(), CoreError> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            match self.how {
                Stop::AtOnce => {}
                Stop::Takes(d) => tokio::time::sleep(d).await,
                Stop::Parks => self.release.notified().await,
                Stop::Fails => return Err(CoreError::busy("the wineserver is still running")),
            }
            self.served.store(false, Ordering::SeqCst);
            Ok(())
        }

        async fn end_server(&self, _server: ProcRef) -> Result<(), CoreError> {
            self.ends.fetch_add(1, Ordering::SeqCst);
            self.served.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    fn root(tmp: &tempfile::TempDir) -> std::path::PathBuf {
        let data = tmp.path().join("data");
        std::fs::create_dir_all(wtm_store::Paths::custom(&data).locks()).unwrap();
        data
    }

    /// One launch's step at a gated launch.
    async fn step(data: &Path, prefix: &Arc<FakePrefix>, pass: &mut DisplayPass) -> DisplayRefresh {
        step_with(data, prefix, pass, &CancellationToken::new()).await
    }

    async fn step_with(
        data: &Path,
        prefix: &Arc<FakePrefix>,
        pass: &mut DisplayPass,
        quit: &CancellationToken,
    ) -> DisplayRefresh {
        let by = StepBy::Launch { pass, gate: true };
        step_by(data, prefix, by, quit).await
    }

    /// A warm's step.
    async fn warm_step(data: &Path, prefix: &Arc<FakePrefix>) -> DisplayRefresh {
        step_by(data, prefix, StepBy::Warm, &CancellationToken::new()).await
    }

    async fn step_by(
        data: &Path,
        prefix: &Arc<FakePrefix>,
        by: StepBy<'_>,
        quit: &CancellationToken,
    ) -> DisplayRefresh {
        let hold = idle_hold(data);
        let p = prefix.clone();
        let tell = move || {
            p.tells.fetch_add(1, Ordering::SeqCst);
        };
        display_step_locked(&hold, quit, by, &**prefix, &tell).await
    }

    fn past(data: &Path) -> usize {
        idle_hold(data).past_displays.load(Ordering::SeqCst)
    }

    #[tokio::test(start_paused = true)]
    async fn a_display_restart_stops_a_changed_idle_client_once_and_tells() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::AtOnce);
        let mut pass = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut pass).await,
            DisplayRefresh::Replaced
        );
        assert_eq!(prefix.counts(), (1, 0, 1), "one stop, one notice");
        assert_eq!(
            past(&data),
            1,
            "the launch is past its step until it returns"
        );
        // The launch's second round (after its gate) finds no stale server, and counts once.
        assert_eq!(step(&data, &prefix, &mut pass).await, DisplayRefresh::Fresh);
        assert_eq!(prefix.counts(), (1, 0, 1));
        assert_eq!(past(&data), 1);
        drop(pass);
        assert_eq!(past(&data), 0);
    }

    /// The twin of the test above: the same client while a session runs in the prefix is never
    /// stopped, and is handled once the session has ended.
    #[tokio::test(start_paused = true)]
    async fn a_display_restart_waits_for_the_last_session_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::AtOnce);
        prefix.session_live.store(true, Ordering::SeqCst);
        let mut second_title = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut second_title).await,
            DisplayRefresh::Deferred(Why::SessionLive)
        );
        assert_eq!(prefix.counts(), (0, 0, 0), "nothing is stopped or said");
        drop(second_title);
        prefix.session_live.store(false, Ordering::SeqCst);
        let mut next = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut next).await,
            DisplayRefresh::Replaced
        );
        assert_eq!(prefix.counts(), (1, 0, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_display_restart_is_left_while_another_launch_is_past_its_step() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::AtOnce);
        // Launch A passed its step while the server was fine (none served then), and is on its
        // way to the gate and the spawn.
        prefix.served.store(false, Ordering::SeqCst);
        let mut a = DisplayPass::new(&data);
        assert_eq!(step(&data, &prefix, &mut a).await, DisplayRefresh::Fresh);
        prefix.served.store(true, Ordering::SeqCst);
        let mut b = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut b).await,
            DisplayRefresh::Deferred(Why::OtherLaunch),
            "the client is not taken from under launch A"
        );
        assert_eq!(prefix.counts(), (0, 0, 0));
        // A's own second look is not held off by itself, nor by B once B returned.
        drop(b);
        assert_eq!(step(&data, &prefix, &mut a).await, DisplayRefresh::Replaced);
        assert_eq!(prefix.counts(), (1, 0, 1));
    }

    /// Two Plays arrive together after a change: the first through the lock restarts the
    /// client, the second finds no stale server. Neither defers to the other, and one restart
    /// serves both.
    #[tokio::test(start_paused = true)]
    async fn two_launches_at_once_restart_the_client_once() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::Takes(Duration::from_secs(20)));
        let (mut a, mut b) = (DisplayPass::new(&data), DisplayPass::new(&data));
        let (ra, rb) = tokio::join!(step(&data, &prefix, &mut a), step(&data, &prefix, &mut b));
        let mut both = [ra, rb];
        both.sort_by_key(|r| *r == DisplayRefresh::Fresh);
        assert_eq!(both, [DisplayRefresh::Replaced, DisplayRefresh::Fresh]);
        assert_eq!(prefix.counts(), (1, 0, 1));
        assert_eq!(past(&data), 2);
    }

    /// A Play that arrives during the restart waits for it at its file hold, as for an idle stop.
    #[tokio::test(start_paused = true)]
    async fn a_launch_waits_for_a_display_restart_under_way() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::Takes(Duration::from_secs(40)));
        let restarting = {
            let (data, prefix) = (data.clone(), prefix.clone());
            tokio::spawn(async move {
                let mut pass = DisplayPass::new(&data);
                step(&data, &prefix, &mut pass).await
            })
        };
        prefix.entered.notified().await;
        let t0 = tokio::time::Instant::now();
        let hold = hold_files(&data, 588430).await.unwrap();
        assert!(
            !prefix.served.load(Ordering::SeqCst),
            "the stop ended before the launch went on"
        );
        assert!(t0.elapsed() >= Duration::from_secs(39));
        assert_eq!(restarting.await.unwrap(), DisplayRefresh::Replaced);
        drop(hold);
    }

    /// The stop lock orders every stop of the client: the idle stop refuses while a display
    /// restart runs, and another stop (the restart for a new acf, the dependencies stage) waits.
    #[tokio::test(start_paused = true)]
    async fn other_stops_of_the_client_do_not_overlap_a_display_restart() {
        struct Ready;
        #[async_trait::async_trait]
        impl IdleTarget for Ready {
            async fn state(&self) -> SteamClientState {
                SteamClientState::Ready
            }
            async fn stop(&self) -> Result<(), CoreError> {
                panic!("an idle stop ran beside a display restart");
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::Parks);
        let restarting = {
            let (data, prefix) = (data.clone(), prefix.clone());
            tokio::spawn(async move {
                let mut pass = DisplayPass::new(&data);
                step(&data, &prefix, &mut pass).await
            })
        };
        prefix.entered.notified().await;
        let idle = IdleClient {
            client: Arc::new(Ready),
            data: data.clone(),
            wait: None,
        };
        assert_eq!(idle.stop().await.unwrap_err().kind, ErrorKind::Busy);
        let hold = idle_hold(&data);
        let waiting = tokio::time::timeout(Duration::from_secs(30), stop_lock(&hold, "a test"));
        assert!(waiting.await.is_err(), "the lock is held while it stops");
        prefix.release.notify_one();
        assert_eq!(restarting.await.unwrap(), DisplayRefresh::Replaced);
        assert!(stop_lock(&hold, "a test").await.is_some());
    }

    /// Cancellation: once the process's quit cancelled the client starts, nothing is stopped for
    /// a launch whose gate will refuse.
    #[tokio::test(start_paused = true)]
    async fn a_display_restart_is_not_begun_after_the_quit_cancelled_the_client_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::AtOnce);
        let quit = CancellationToken::new();
        quit.cancel();
        let mut pass = DisplayPass::new(&data);
        assert_eq!(
            step_with(&data, &prefix, &mut pass, &quit).await,
            DisplayRefresh::Fresh
        );
        assert_eq!(prefix.counts(), (0, 0, 0));
        // The twin: the same prefix without the cancel is restarted.
        let mut next = DisplayPass::new(&data);
        drop(pass);
        assert_eq!(
            step(&data, &prefix, &mut next).await,
            DisplayRefresh::Replaced
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_display_restart_whose_stop_fails_leaves_the_launch_to_go_on() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::Fails);
        let mut pass = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut pass).await,
            DisplayRefresh::Deferred(Why::StopFailed)
        );
        assert_eq!(prefix.counts(), (1, 0, 1));
        assert_eq!(past(&data), 1, "the launch still counts as on its way");
    }

    /// A client that is starting, or waits at Valve's login, is never stopped; one that quit and
    /// left its server lingering has the server ended, with nothing to tell.
    #[tokio::test(start_paused = true)]
    async fn only_a_signed_in_client_is_restarted() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::AtOnce);
        prefix.ready.store(false, Ordering::SeqCst);
        let mut pass = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut pass).await,
            DisplayRefresh::Deferred(Why::ClientNotReady)
        );
        assert_eq!(prefix.counts(), (0, 0, 0));
        prefix.client_runs.store(false, Ordering::SeqCst);
        assert_eq!(
            step(&data, &prefix, &mut pass).await,
            DisplayRefresh::Replaced
        );
        assert_eq!(
            prefix.counts(),
            (0, 1, 0),
            "ended, not stopped, and no notice"
        );
    }

    /// A warm (a page view, a hover) never restarts the client and is not a launch on its way;
    /// it ends a server no client runs on, because its own gate would start the client there.
    #[tokio::test(start_paused = true)]
    async fn a_warm_never_stops_a_client_and_ends_a_server_no_client_runs_on() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::AtOnce);
        assert_eq!(
            warm_step(&data, &prefix).await,
            DisplayRefresh::Deferred(Why::Warm)
        );
        assert_eq!(prefix.counts(), (0, 0, 0), "nothing is stopped or said");
        assert_eq!(past(&data), 0, "a warm holds no launch's restart off");
        // The twin: a Play on the same prefix restarts the client.
        let mut pass = DisplayPass::new(&data);
        assert_eq!(
            step(&data, &prefix, &mut pass).await,
            DisplayRefresh::Replaced
        );
        assert_eq!(prefix.counts(), (1, 0, 1));
        drop(pass);

        // The client quit and its stale server lingers: the warm ends it, with nothing to tell.
        let lingering = FakePrefix::new(Stop::AtOnce);
        lingering.client_runs.store(false, Ordering::SeqCst);
        assert_eq!(warm_step(&data, &lingering).await, DisplayRefresh::Replaced);
        assert_eq!(lingering.counts(), (0, 1, 0));
        assert_eq!(past(&data), 0);
        // And under a running session nothing is ended.
        let playing = FakePrefix::new(Stop::AtOnce);
        playing.client_runs.store(false, Ordering::SeqCst);
        playing.session_live.store(true, Ordering::SeqCst);
        assert_eq!(
            warm_step(&data, &playing).await,
            DisplayRefresh::Deferred(Why::SessionLive)
        );
        assert_eq!(playing.counts(), (0, 0, 0));
    }

    /// A warm that arrives during a display restart waits for the stop before it goes on to its
    /// gate, so it never starts the client into the server that stop is about to kill.
    #[tokio::test(start_paused = true)]
    async fn a_warm_waits_for_a_display_restart_under_way() {
        let tmp = tempfile::tempdir().unwrap();
        let data = root(&tmp);
        let prefix = FakePrefix::new(Stop::Parks);
        let restarting = {
            let (data, prefix) = (data.clone(), prefix.clone());
            tokio::spawn(async move {
                let mut pass = DisplayPass::new(&data);
                step(&data, &prefix, &mut pass).await
            })
        };
        prefix.entered.notified().await;
        let warming = {
            let (data, prefix) = (data.clone(), prefix.clone());
            tokio::spawn(async move { warm_step(&data, &prefix).await })
        };
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert!(!warming.is_finished(), "the warm waits while it stops");
        assert!(prefix.served.load(Ordering::SeqCst));
        prefix.release.notify_one();
        assert_eq!(restarting.await.unwrap(), DisplayRefresh::Replaced);
        assert_eq!(
            warming.await.unwrap(),
            DisplayRefresh::Fresh,
            "it then finds no stale server, and its gate joins the start"
        );
        assert_eq!(prefix.counts(), (1, 0, 1), "one stop, by the Play");
    }

    /// The step's texts as the user meets them: the notice's message is the one line the CLI
    /// prints for the longer wait (`[steam] …` on stderr, `docs/design/interfaces/cli.md`), and
    /// ATTENDED_QUEUE row 76 has the restart's `app.log` line searched for as written. A lost
    /// line continuation once put a run of spaces into each of them.
    #[test]
    fn the_display_steps_texts_are_the_documented_ones() {
        assert_eq!(
            STEAM_RESTART_FOR_DISPLAYS,
            "The main display changed while Steam (Windows) was running: restarting Steam so \
             the game sees the current displays"
        );
        assert_eq!(
            DISPLAYS_RESTART_LOG,
            "restarting the Steam client: its wineserver lived across a change of the main display"
        );
        for text in [
            STEAM_RESTART_FOR_DISPLAYS,
            DISPLAYS_LEFT_LOG,
            DISPLAYS_END_SERVER_LOG,
            DISPLAYS_RESTART_LOG,
            DISPLAYS_WARM_LOG,
            DISPLAYS_CHANGED,
        ] {
            assert!(!text.contains("  "), "a run of spaces in {text:?}");
            assert!(!text.contains('\n'), "a line break in {text:?}");
            assert_eq!(text.trim(), text);
        }
        // interfaces/cli.md quotes the line's beginning as the CLI prints it.
        let cli = include_str!("../../../../../docs/design/interfaces/cli.md");
        let (begins, _) = STEAM_RESTART_FOR_DISPLAYS
            .split_once(": ")
            .expect("the reason, then what is done about it");
        assert!(cli.contains(&format!("`[steam] {begins}: …`")), "{begins}");
    }
}
