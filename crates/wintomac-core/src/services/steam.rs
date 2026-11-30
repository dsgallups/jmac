//! Steam services: sign-in, library, installs, verify, adopt, scans, the Windows client and
//! library folders' Steam side (ARCHITECTURE §12). Never automates a login (hard rule 1).
//!
//! Owner: WP-3.1 (Team Steam) in M3, after WP-1.8a (web side) and WP-1.8b (`steam client …`).
//! The web side (QR sign-in, sign-out, status, library and its enrichment, installs, the
//! manifest-only scan) lives in [`web`]; uninstall, verify, the installed scan, the dependencies
//! stage, the lazy client and its idle stop in [`manage`].
//!
//! M4 seams (contracts C3, C6), pre-declared by Core in Wave 0: the client builder takes
//! `controllers::steam_config_edit()` when WP-4.5 supplies one (Steam Input off); `steam adopt`
//! registers the folder in place (`wtm_store::libraries::register_in_place`, WP-4.10's half), then
//! runs the `SteamAdopt` job ([`adopt_job`], WP-4.6).
//!
//! M4 (WP-4.6): [`titles`] (class, launchers, launch variants, library folders, the AppDefaults
//! floor's exes, the Steam launch option), `--library` installs, the hand-off helpers
//! ([`native_steam_has`]) and the "Copy Steam launch option" data path ([`steam_launch_option`]).

pub(crate) mod manage;
pub(crate) mod titles;
mod web;

pub(crate) use manage::client_host;

use super::Services;
use crate::api::{
    InstallOptions, JobIdDto, JobResult, QrChallengeDto, QrProbe, ScanView, SteamClientAction,
    SteamClientOptions, SteamClientView, SteamLibraryQuery, SteamLibraryView, SteamStatus,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::{CoreError, JobKind};
use wtm_steam::client::{ProvisionRequest, StartRequest};

/// The Steam lane's runtime: the onboarding CX runtime whose kernelbase puts the switch on the
/// webhelper (Sikarugir 11.0_1 in v1, §9.6); on any other Valve's window is black.
fn lane_artifact(c: &wtm_model::catalog::Catalog) -> Option<wtm_model::ArtifactRef> {
    let onboarding = c.onboarding_set();
    c.runtime_specs()
        .into_iter()
        .find(|r| {
            r.lane.as_str() == "cx"
                && r.caps.webhelper_in_process_gpu
                && onboarding.contains(&r.artifact.id)
        })
        .map(|r| r.artifact)
}

pub(crate) fn lane_runtime(c: &wtm_model::catalog::Catalog) -> Option<wtm_model::ArtifactId> {
    lane_artifact(c).map(|a| a.id)
}

pub(crate) async fn steam_signin_begin(s: &Services) -> Result<QrChallengeDto, CoreError> {
    web::signin_begin(s).await
}

pub(crate) async fn steam_signin_cancel(s: &Services) -> Result<(), CoreError> {
    web::signin_cancel(s);
    Ok(())
}

pub(crate) async fn steam_signin_wait(
    s: &Services,
    timeout_s: Option<u32>,
) -> Result<SteamStatus, CoreError> {
    web::signin_wait(s, timeout_s).await
}

pub(crate) async fn steam_qr_probe(s: &Services) -> Result<QrProbe, CoreError> {
    web::qr_probe(s).await
}

pub(crate) async fn steam_signout(
    s: &Services,
    delete_client_prefix: bool,
) -> Result<(), CoreError> {
    web::signout(s, delete_client_prefix).await
}

/// `steam status`; a client it caught on its way is then followed until it settles
/// ([`follow_client`]).
pub(crate) async fn steam_status(s: &Services) -> Result<SteamStatus, CoreError> {
    let st = web::status(s).await?;
    follow_client(s, st.client_state);
    Ok(st)
}

/// The data roots whose client a [`follow_client`] follows now.
static FOLLOWING: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
> = std::sync::LazyLock::new(Default::default);

/// A status reads the client's state at one moment, and the UI keeps what it read until an event
/// says otherwise. Nothing raised one when a client that was at Valve's window logged on (the user
/// signed in there, or a remembered login finished after the read), so the game page's "needs you
/// to sign in" card stayed up after the client had logged on (M4.5, 2026-11-28). After a read that
/// caught the client on its way (needs login, starting, updating), this follows it until it
/// settles and emits each new state it sees as `SteamEvent::ClientState`, never "needs login"
/// (`wtm_steam::client::follow`): one follow per data root, for at most ten minutes, from files
/// and the process probe only (no Wine), so a short-lived process (a CLI `steam status`) that ends
/// with it leaves nothing behind.
///
/// It ends when the process's quit begins (the root's cancel of its client starts,
/// [`manage::FollowWatch::quit`]), and it never contradicts this process's own starts: it ends
/// once one reported the client ready, and says nothing on the way while one is in flight
/// ([`manage::FollowWatch`]; the review of fix/m45-steam-autologin, items 3 and 4).
fn follow_client(s: &Services, reported: wtm_model::SteamClientState) {
    use wtm_steam::client::follow::{self, FollowTimings};
    if !follow::unsettled(reported) || tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let data = s.root.data.clone();
    if !web::lock(&FOLLOWING).insert(data.clone()) {
        return;
    }
    // From the read on: a start's ready that comes before the follow's first look counts.
    let watch = manage::FollowWatch::new(s);
    let s = manage::owned(s);
    tokio::spawn(async move {
        let _following = Following(data);
        let quit = watch.quit();
        let target: Arc<dyn wtm_model::SteamClientHost> = match &s.seams.steam_client {
            Some(host) => host.clone(),
            None => match client::build(&s, false).await {
                Ok(b) => Arc::new(b.client),
                Err(e) => {
                    tracing::debug!(error = %e, "no Steam client host to follow");
                    return;
                }
            },
        };
        let settled = follow::follow(
            target.as_ref(),
            reported,
            s.bus.as_ref(),
            &watch,
            FollowTimings::default(),
            &quit,
        )
        .await;
        if let Some(state) = settled {
            tracing::debug!(
                from = reported.key(),
                to = state.key(),
                "the Steam client settled after a status"
            );
        }
    });
}

/// A [`follow_client`]'s hold on its data root, given back however the follow ends.
struct Following(std::path::PathBuf);

impl Drop for Following {
    fn drop(&mut self) {
        web::lock(&FOLLOWING).remove(&self.0);
    }
}

pub(crate) async fn steam_library(
    s: &Services,
    q: SteamLibraryQuery,
) -> Result<SteamLibraryView, CoreError> {
    web::library(s, q).await
}

/// The game page's "Copy Steam launch option" text for Steam title `id` (U8, 2026-11-09; research
/// 09 §1): the arguments wintomac's own Play adds after Steam's default launch entry (the
/// renderer's API switch, the recipe's and the user's `launch.args`), so the user can paste them
/// into Steam ▸ Properties ▸ Launch Options and Valve's Play passes them too. wintomac never
/// writes Steam's `localconfig.vdf` (kickoff rule 9). It cannot carry a renderer that needs
/// environment variables (DXMT, D3DMetal): those reach a game started by Valve's Play only
/// through the AppDefaults floor (WP-4.7) or, later, the launch relay.
///
/// The `CoreApi` command, its DTO and a CLI key are a contract request (WP-4.6's entry); this is
/// the data path they call.
#[allow(dead_code)] // reached from `CoreApi::steam_launch_option` once Core adds it
pub(crate) async fn steam_launch_option(
    s: &Services,
    id: wtm_model::GameId,
) -> Result<titles::SteamLaunchOption, CoreError> {
    let appid = id.steam_appid().ok_or_else(|| {
        CoreError::invalid_input(format!(
            "{id} is not a Steam title: it has no Steam launch option"
        ))
    })?;
    let plan = super::library::launch_plan(
        s,
        crate::api::PlanTarget::Game(id.clone()),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await?;
    let data = s.root.data.clone();
    let variant = super::compat::overrides_get(&data, &id)?.and_then(|o| o.launch_variant);
    let default = manage::launch_entry(&data, appid, None);
    let picked = manage::launch_entry(&data, appid, variant);
    let same_entry = default == picked;
    let program_name = plan
        .program
        .exe
        .as_str()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let default_name = default
        .as_ref()
        .and_then(|e| e.exe.as_path().file_name())
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase);
    let applaunch = plan.program.args.first().is_some_and(|a| a == "-applaunch");
    let other_program =
        !same_entry || (!applaunch && default_name.is_some_and(|d| d != program_name));
    let entry_args = if same_entry {
        default.map(|e| e.args).unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(titles::launch_option_of(
        &plan.program.args,
        &entry_args,
        appid,
        other_program,
    ))
}

/// Whether Valve's Steam for Mac has `appid` installed (its own library folders; read only on
/// the production root, or a folder `WINTOMAC_NATIVE_STEAM_DIR` names: `web::native_steam`).
pub(crate) fn native_steam_has(s: &Services, appid: u32) -> bool {
    web::native_steam(s).is_some_and(|n| n.installed().contains_key(&appid))
}

pub(crate) async fn steam_library_refresh(s: &Services) -> Result<JobIdDto, CoreError> {
    web::library_refresh(s)
}

/// `steam install <appid> [--library <id>]` (M4 tasks 3 and 5; contracts D6, E4): into the
/// folder `--library` names (the default folder without one), or, for an update, the folder the
/// title is in, which is also where an install that stopped before its acf goes on (its record's
/// `library`). A title whose only copy is in a folder that is not connected reads as not
/// installed (decision 28, as in Steam): it installs into the folder asked for, else the default
/// folder, repeating the recorded request (branch, language, DLC) where the caller leaves it
/// unset; `--library` naming the folder that is not connected is refused (`Conflict` and the
/// `DriveNotConnected` notice). Nothing is written to that folder: when its disk is back, the
/// copy installed last plays and the other stays as an extra copy. A Mac-native title is refused
/// only when its user chose the Mac build ([`titles::refuses_install`]): it plays in Steam for
/// Mac (`steam open`). A title whose copy is away has an install record, so it is wintomac's
/// Windows build already and that check does not apply.
pub(crate) async fn steam_install(
    s: &Services,
    appid: u32,
    o: InstallOptions,
) -> Result<JobIdDto, CoreError> {
    manage::refuse_running(&s.root.data, appid, "update it").await?;
    let data = s.root.data.clone();
    let (folder, refused, o) = tokio::task::spawn_blocking(move || {
        let located = titles::locate(&data, appid);
        let folder = install_folder(&data, appid, &located, o.library.as_deref());
        // The copy is away (decision 28): the install again keeps what was asked for it.
        let o = match (&folder, located.disconnected()) {
            (Ok(_), Some(_)) => web::repeat_recorded(&data, appid, o),
            _ => o,
        };
        let refused = folder.is_ok()
            && located == titles::Located::Nowhere
            && !titles::ours(&data, appid)
            && {
                let class = titles::class_of(&data, appid);
                if class == wtm_steam::library::store::Classification::MacNative {
                    tracing::info!(
                        appid,
                        "a title with a Mac version: its Windows build is installed as asked"
                    );
                }
                titles::refuses_install(class, titles::chosen_source(&data, appid))
            };
        (folder, refused, o)
    })
    .await
    .map_err(|e| CoreError::internal(format!("install task: {e}")))?;
    let folder = match folder {
        Ok(f) => f,
        Err(b) => {
            let (e, disconnected) = *b;
            if let Some(f) = disconnected {
                drive_not_connected(s, &f);
            }
            return Err(e);
        }
    };
    if refused {
        // The game page can set the source only while the title is installed (`game_overrides_set`
        // loads the subject), so the way back is the stored file itself.
        let file =
            wtm_store::Paths::custom(&s.root.data).game_overrides(&wtm_model::GameId::steam(appid));
        return Err(CoreError::conflict(format!(
            "steam:{appid} is set to play its Mac version, in Steam for Mac: open it from its \
             page. To install its Windows version here instead, choose the Windows version in its \
             settings"
        ))
        .with_detail(format!(
            "`jmac steam open {appid}`; or remove the line `source = \"macos\"` from {}",
            file.display()
        )));
    }
    web::install_into(s, appid, o, folder)
}

/// `Notice { DriveNotConnected }` for library folder `f` (§5, M4 contracts E11).
pub(crate) fn drive_not_connected(s: &Services, f: &wtm_model::LibraryFolder) {
    s.bus.emit(wtm_model::CoreEvent::Notice(wtm_model::Notice {
        level: wtm_model::NoticeLevel::Warning,
        code: wtm_model::NoticeCode::DriveNotConnected,
        message: format!(
            "The library folder {} ({}:, {}) is not connected",
            f.id,
            f.letter.as_char(),
            f.root
        ),
    }));
}

/// The folder an install writes to: the one the title is in (an update) or that its record names
/// (an interrupted install; `--library` naming another is `Conflict` either way), else the folder
/// `asked` names (`NotFound` for an unknown id, `Conflict` with the folder when it is not
/// connected), else the default folder. A recorded folder that is not connected holds the
/// title's only copy (decision 28): the title counts as not installed, so `asked` or the default
/// folder is chosen as for a new install, and `asked` naming that folder is `Conflict` with it.
/// An install cut off before its acf in the folder its record names while another folder holds
/// a copy ([`titles::interrupted_folder`]: a second install made while that disk was away) goes
/// on in the record's folder when `asked` names it or nothing, so the copy that came back is not
/// written to.
fn install_folder(
    data: &std::path::Path,
    appid: u32,
    located: &titles::Located,
    asked: Option<&str>,
) -> Result<wtm_model::LibraryFolder, Box<(CoreError, Option<wtm_model::LibraryFolder>)>> {
    if let Some(away) = located.disconnected() {
        if asked == Some(away.id.as_str()) {
            return check_connected(away.clone());
        }
        tracing::info!(appid, folder = %away.id, "its copy is in a folder that is not connected: installed again elsewhere");
    } else if let Some(f) = located.folder() {
        if let titles::Located::Acf(..) = located
            && let Some(g) = titles::interrupted_folder(data, appid)
            && g.id != f.id
            && asked.is_none_or(|id| id == g.id)
        {
            tracing::info!(appid, folder = %g.id, copy = %f.id, "an install cut off beside another copy goes on in its own folder");
            return check_connected(g);
        }
        if let Some(id) = asked
            && id != f.id
        {
            // The app labels folders by their location, never by id: the ids go in `detail`.
            return Err(Box::new((
                CoreError::conflict(format!(
                    "steam:{appid} is already in another library folder; uninstall it first to \
                     install it into the folder you picked"
                ))
                .with_detail(format!("it is in the library folder {}, not {id}", f.id)),
                None,
            )));
        }
        return check_connected(f.clone());
    }
    let all = titles::folders(data);
    let f = match asked {
        Some(id) => all.into_iter().find(|f| f.id == id).ok_or_else(|| {
            Box::new((
                CoreError::not_found(
                    "there is no such library folder; Settings lists the library folders",
                )
                .with_detail(format!(
                    "no library folder {id:?}; `jmac library-folder list` lists them"
                )),
                None,
            ))
        })?,
        None => all
            .into_iter()
            .find(wtm_model::LibraryFolder::is_default)
            .or_else(|| wtm_model::LibraryFolder::default_of(data).ok())
            .ok_or_else(|| Box::new((CoreError::internal("no default library folder"), None)))?,
    };
    check_connected(f)
}

/// A Steam title's name (the owned list's, else its acf's), for a job's title.
pub(crate) fn app_name(data: &std::path::Path, appid: u32) -> Option<String> {
    web::app_name(data, appid)
}

/// `f` when it is connected, else `Conflict` with the folder (for the notice).
fn check_connected(
    f: wtm_model::LibraryFolder,
) -> Result<wtm_model::LibraryFolder, Box<(CoreError, Option<wtm_model::LibraryFolder>)>> {
    if titles::connected(&f) {
        return Ok(f);
    }
    Err(Box::new((
        titles::not_connected(&f, "and try again"),
        Some(f),
    )))
}

/// An interrupted `steam_install` again, with the options it asked for.
pub(crate) async fn steam_resume_install(s: &Services, appid: u32) -> Result<JobIdDto, CoreError> {
    let o = web::resume_options(&s.root.data, appid);
    steam_install(s, appid, o).await
}

pub(crate) async fn steam_uninstall(
    s: &Services,
    appid: u32,
    delete_files: bool,
) -> Result<JobIdDto, CoreError> {
    manage::refuse_running(&s.root.data, appid, "uninstall it").await?;
    manage::uninstall(s, appid, delete_files)
}

/// `steam uninstall <appid> --library <id> [--delete-files]` (decision 28): the extra copy in
/// that folder only ([`manage::uninstall_copy`]).
pub(crate) async fn steam_uninstall_copy(
    s: &Services,
    appid: u32,
    folder: String,
    delete_files: bool,
) -> Result<JobIdDto, CoreError> {
    manage::refuse_running(&s.root.data, appid, "delete a copy of it").await?;
    manage::uninstall_copy(s, appid, &folder, delete_files)
}

pub(crate) async fn steam_verify(s: &Services, appid: u32) -> Result<JobIdDto, CoreError> {
    manage::refuse_running(&s.root.data, appid, "verify its files").await?;
    manage::verify(s, appid)
}

/// `steam adopt <dir>` (ARCHITECTURE §5 "Adopting existing installs", M4 contracts C6, task 6):
/// the folder is registered in place in `steam/libraries.toml` (WP-4.10's
/// `register_in_place`), then the `SteamAdopt` job matches its titles (`appmanifest_*.acf`, or a
/// `common/<installdir>` of an owned title with no acf, whose acf it writes from PICS) and starts
/// a `SteamVerify` per title ([`adopt_job`]). It needs a signed-in account (the matching and the
/// verification read PICS), checked before anything is registered.
pub(crate) async fn steam_adopt(s: &Services, path: String) -> Result<JobIdDto, CoreError> {
    let dir = wtm_model::UnixPath::new(&path)
        .map_err(|e| CoreError::invalid_input(format!("{path}: {e}")))?;
    adopt_ready(s)?;
    let paths = super::artifacts::paths(s);
    let d = dir.clone();
    let folder = tokio::task::spawn_blocking(move || {
        wtm_store::libraries::register_in_place(&paths, &d).map_err(CoreError::from)
    })
    .await
    .map_err(|e| CoreError::internal(format!("adopt task: {e}")))??;
    adopt_job(s, dir, folder).await
}

/// Whether `steam adopt` can run its job: a signed-in account (the job reads PICS and starts
/// verifications), checked before `register_in_place` writes anything.
fn adopt_ready(s: &Services) -> Result<(), CoreError> {
    web::need_account_of(s).map(|_| ())
}

/// The `SteamAdopt` job over the registered `folder` (task 6): every title with an acf in its
/// `steamapps` is adopted as it is; a `common/<installdir>` folder with no acf is matched to an
/// owned title by PICS's `installdir` (the cached PICS facts), and its acf is written from PICS's
/// public Windows depots, so the verification that follows re-hashes it against them. Each title
/// gets an install record (steamroom owns its updates from now on, in this folder), then a
/// `SteamVerify` job of its own, which the adopt job waits for. The result lists the adopted app
/// ids.
async fn adopt_job(
    s: &Services,
    dir: wtm_model::UnixPath,
    folder: wtm_model::LibraryFolder,
) -> Result<JobIdDto, CoreError> {
    let services = Arc::new(manage::owned(s));
    let kind = JobKind::SteamAdopt(dir.clone());
    let label = super::jobs::titles::label(
        &s.root.data,
        &kind,
        format!("Adopt the Steam library at {dir}"),
    );
    let job = s.jobs.start(
        &kind,
        label,
        move |cx: wtm_model::JobCx| {
            let (services, folder) = (services.clone(), folder.clone());
            async move {
                cx.check_cancelled()?;
                cx.progress.step(1, 2, "match");
                let apps = web::adopt_titles(&services, &folder, &cx).await?;
                cx.progress.step(2, 2, "verify");
                let mut verifying = Vec::new();
                for appid in &apps {
                    match manage::verify(&services, *appid) {
                        Ok(j) => verifying.push((*appid, j.job)),
                        Err(e) => {
                            tracing::warn!(appid, error = %e, "no verification for an adopted title");
                        }
                    }
                }
                // The adopt ends with its verifications, so `wintomac steam adopt` does not exit
                // (and drop them) while they run; each is still a job of its own.
                for (appid, job) in verifying {
                    tokio::select! {
                        r = services.jobs.wait(job) => {
                            if let Err(e) = r {
                                tracing::warn!(appid, error = %e, "an adopted title's verification failed");
                            }
                        }
                        () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                    }
                }
                // The adopted titles join the Steam prefix's AppDefaults floor (C15).
                manage::floor_all(&services).await;
                services.bus.emit(wtm_model::CoreEvent::Library(
                    wtm_model::LibraryEvent::Changed {
                        ids: apps.iter().map(|a| wtm_model::GameId::steam(*a)).collect(),
                    },
                ));
                Ok(JobResult::SteamAdopt(crate::api::SteamAdoptResult {
                    library_folder: folder.id.clone(),
                    apps,
                }))
            }
        },
    );
    Ok(JobIdDto { job })
}

pub(crate) async fn steam_scan(
    s: &Services,
    appid: u32,
    manifest_only: bool,
) -> Result<ScanView, CoreError> {
    if !manifest_only {
        return manage::scan_installed(s, appid).await;
    }
    web::scan_manifest_only(s, appid).await
}

// ---------------------------------------------------------------------------------------------
// The Windows Steam client (WP-1.8b): `steam client provision|start|show|stop|status|repair|
// rebuild` and the IPC `steam_client_show|stop|repair`, over `wtm_steam::client::SteamClient`.

pub(crate) async fn steam_client_show(s: &Services) -> Result<(), CoreError> {
    let c = client::build_to_start(s, false).await?;
    c.client.show(None, &client::cx(s)).await.map(|_| ())
}

pub(crate) async fn steam_client_stop(s: &Services) -> Result<(), CoreError> {
    let c = client::build(s, false).await?;
    c.client.stop(&client::cx(s)).await.map(|_| ())
}

pub(crate) async fn steam_client_repair(
    s: &Services,
    rebuild: bool,
) -> Result<JobIdDto, CoreError> {
    let c = Arc::new(client::build_to_start(s, false).await?);
    let services = Arc::new(manage::owned(s));
    let label = if rebuild {
        "Rebuilding the Steam client"
    } else {
        "Repairing the Steam client"
    };
    let id = s
        .jobs
        .start(&JobKind::SteamRepairClient { rebuild }, label, move |cx| {
            let (c, services) = (c.clone(), services.clone());
            async move {
                let t0 = Instant::now();
                let req = ProvisionRequest::default();
                let r = if rebuild {
                    c.client.rebuild(&req, &cx).await?
                } else {
                    c.client.repair(&req, &cx).await?
                };
                // A rebuilt or repaired Steam prefix gets every installed title's floor again.
                manage::floor_all(&services).await;
                Ok(JobResult::SteamClient(client::view(
                    &c, &r.status, r.reached, t0,
                )))
            }
        });
    Ok(JobIdDto { job: id })
}

pub(crate) async fn steam_client(
    s: &Services,
    action: SteamClientAction,
    o: SteamClientOptions,
) -> Result<SteamClientView, CoreError> {
    let c = if matches!(action, SteamClientAction::Status | SteamClientAction::Stop) {
        client::build(s, o.scratch).await?
    } else {
        client::build_to_start(s, o.scratch).await?
    };
    let cx = client::cx(s);
    let t0 = Instant::now();
    let timeout = o.timeout_s.map(|t| Duration::from_secs(u64::from(t)));
    let req = ProvisionRequest {
        pin: o.pin,
        timeout,
    };
    let (status, reached) = match action {
        SteamClientAction::Provision => {
            let r = c.client.provision(&req, &cx).await?;
            (r.status, r.reached)
        }
        SteamClientAction::Repair => {
            let r = c.client.repair(&req, &cx).await?;
            (r.status, r.reached)
        }
        SteamClientAction::Rebuild => {
            let r = c.client.rebuild(&req, &cx).await?;
            (r.status, r.reached)
        }
        SteamClientAction::Start => {
            let st = c
                .client
                .start(
                    &StartRequest {
                        show: o.show,
                        timeout,
                    },
                    &cx,
                )
                .await?;
            (st.clone(), st.state)
        }
        SteamClientAction::Show => {
            let st = c.client.show(timeout, &cx).await?;
            (st.clone(), st.state)
        }
        SteamClientAction::Stop => {
            let st = c.client.stop(&cx).await?;
            (st.clone(), st.state)
        }
        SteamClientAction::Status => {
            let st = c.client.status().await?;
            let mut v = client::view(&c, &st, st.state, t0);
            v.elapsed = None;
            return Ok(v);
        }
    };
    // A provisioned, repaired or rebuilt Steam prefix gets every installed title's AppDefaults
    // floor (C15); a scratch client's prefix is not the Steam prefix the floor keeps.
    if !o.scratch
        && matches!(
            action,
            SteamClientAction::Provision | SteamClientAction::Repair | SteamClientAction::Rebuild
        )
    {
        manage::floor_all(s).await;
    }
    Ok(client::view(&c, &status, reached, t0))
}

/// Builds the client host from the catalog, the data root and the injected seams.
mod client {
    use super::Services;
    use crate::api::SteamClientView;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;
    use wtm_model::catalog::Catalog;
    use wtm_model::{
        ArtifactRef, CancellationToken, CoreError, JobCx, Millis, PrefixProcesses, ProgressSink,
        SteamClientState,
    };
    use wtm_steam::client::integrity::IntegrityPolicy;
    use wtm_steam::client::prefix::SteamPrefixSource;
    use wtm_steam::client::probe::WineServerProbe;
    use wtm_steam::client::{
        ClientCatalog, ClientDeps, ClientStatus, ClientTimings, SetupSource, SteamClient,
    };
    use wtm_steam::health::ClientSignatures;
    use wtm_steam::pkgserver::{HttpFetcher, PrefetchSources, VALVE_CDN};

    pub(super) struct Built {
        pub(super) client: SteamClient,
        pub(super) scratch: bool,
    }

    pub(super) fn cx(s: &Services) -> JobCx {
        JobCx::new(
            CancellationToken::new(),
            ProgressSink::null(),
            s.bus.clone(),
        )
    }

    pub(super) fn view(
        b: &Built,
        st: &ClientStatus,
        reached: SteamClientState,
        t0: Instant,
    ) -> SteamClientView {
        SteamClientView {
            client_state: reached,
            prefix: Some(st.prefix.clone()),
            build: st.build,
            scratch: b.scratch,
            elapsed: Some(Millis::from(t0.elapsed())),
        }
    }

    fn catalog() -> Result<&'static wtm_catalog::LoadedCatalog, CoreError> {
        wtm_catalog::compiled()
            .map_err(|e| CoreError::internal(format!("the compiled catalog: {e}")))
    }

    /// The Steam lane's runtime (`lane_runtime`), or why there is none.
    fn steam_runtime(c: &Catalog) -> Result<ArtifactRef, CoreError> {
        super::lane_artifact(c).ok_or_else(|| {
            CoreError::not_found(
                "the catalog has no onboarding CX runtime that draws Valve's window \
                 (webhelper_in_process_gpu)",
            )
        })
    }

    /// `$DEV` for a non-production data root (where the spike downloads are), else `None`. Never
    /// in this crate's tests: a world there has what its fixture wrote, so a lazy client cannot
    /// reach this Mac's seeds and start provisioning from them.
    fn dev_dir(s: &Services) -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        (s.root.kind != crate::wiring::DataKind::Production)
            .then(crate::wiring::dev_dir_from_env)
            .flatten()
    }

    /// `SteamSetup.exe`: the store copy (`artifacts/components/<name>-<sha8>/`, WP-1.1), else, on
    /// a non-production root, the spike download (`$DEV/downloads/steamsetup/`). Verified against
    /// the catalog pin before every use either way.
    pub(super) fn setup_source(s: &Services, c: &Catalog) -> Result<SetupSource, CoreError> {
        let id = &c.steam.components.setup;
        let entry = c
            .components
            .components
            .iter()
            .find(|a| &a.id == id)
            .ok_or_else(|| CoreError::not_found(format!("{id} is not in components.toml")))?;
        let file = entry
            .entry
            .as_ref()
            .map_or_else(|| "SteamSetup.exe".to_owned(), |e| e.as_str().to_owned());
        let store = s
            .root
            .data
            .join("artifacts/components")
            .join(format!("{}-{}", id.name(), entry.archive.sha256.sha8()))
            .join(&file);
        let dev = dev_dir(s).map(|d| d.join("downloads/steamsetup").join(&file));
        let path = std::iter::once(store.clone())
            .chain(dev)
            .find(|p| p.is_file())
            .ok_or_else(|| {
                // The step in plain words; the component's id (`steamsetup-<date>`, which the
                // app's guard reads as an internal id, `errorwords.ts`) stays in `detail`.
                CoreError::not_found(
                    "Valve's Steam installer is not installed; install it on the Engines page",
                )
                .with_detail(format!(
                    "{id} is not installed ({}); run `jmac artifacts install {id}`",
                    store.display()
                ))
            })?;
        Ok(SetupSource {
            path,
            sha256: entry.archive.sha256,
            size: entry.archive.size,
        })
    }

    /// A client for what does not start it (status, stop, the prefix's facts): nothing is written.
    pub(super) async fn build(s: &Services, scratch: bool) -> Result<Built, CoreError> {
        with_procs(s, scratch, s.prefix_processes()?).await
    }

    /// A client that may start `steam.exe`: through its "Steam (Windows)" shim, so the Dock never
    /// says wine (`sessions::steam::client_processes`, contract-changes "WP-3.2" item 3).
    pub(super) async fn build_to_start(s: &Services, scratch: bool) -> Result<Built, CoreError> {
        let runtime = steam_runtime(catalog()?.catalog())?;
        let procs = crate::services::sessions::steam::client_processes(s, &runtime).await?;
        with_procs(s, scratch, procs).await
    }

    async fn with_procs(
        s: &Services,
        scratch: bool,
        procs: Arc<dyn PrefixProcesses>,
    ) -> Result<Built, CoreError> {
        let loaded = catalog()?;
        let c = loaded.catalog();
        let runtime = steam_runtime(c)?;
        let (prefixes, integrity) = prefix_source(s, &runtime.id, scratch).await?;
        let manifests = c
            .steam
            .builds
            .iter()
            .filter_map(|b| {
                loaded
                    .steam_manifest(b.build)
                    .map(|t| (b.build, t.to_owned()))
            })
            .collect();
        let seeds = dev_dir(s)
            .map(|d| {
                c.steam
                    .builds
                    .iter()
                    .map(|b| {
                        d.join("downloads/steam-client-pinned")
                            .join(b.build.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let deps = ClientDeps {
            procs,
            prefixes,
            catalog: ClientCatalog {
                pinned: c.steam.client.build,
                manifests,
                cef_flags: c.steam.client.cef_flags.clone(),
                env: c.steam.client.env.clone(),
                signatures: ClientSignatures::from_catalog(&c.signatures),
            },
            setup: setup_source(s, c)?,
            pkgcache: s.root.data.join("steam/pkgcache"),
            prefetch: PrefetchSources {
                seeds,
                cdn: Some(VALVE_CDN.to_owned()),
                fetcher: Arc::new(HttpFetcher::new()?),
            },
            logs: s.root.logs.join("steam-client"),
            probe: Arc::new(WineServerProbe),
            integrity,
            // §5's estimate for the client's bootstrap (M4 contracts B4).
            bootstrap_space: Some(wtm_store::space::STEAM_BOOTSTRAP.0),
            timings: ClientTimings::default(),
        };
        let mut client =
            SteamClient::new(deps).with_library(wtm_model::default_library_root(&s.root.data));
        // One `libraryfolders.vdf` entry per other connected folder (M4 task 5), as
        // `<L>:\<subdir>` on the letter the Steam prefix maps to its root.
        for (dir, dos) in super::titles::client_library_folders(&s.root.data) {
            client = client.with_library_folder(dir, dos);
        }
        // Steam Input off in the client's `config.vdf` (WP-4.5, M4 contracts C3): one edit.
        if let Some(edit) = crate::services::controllers::steam_config_edit() {
            client = client.with_config_edit(edit);
        }
        Ok(Built { client, scratch })
    }

    /// Where the Steam prefix comes from: WP-1.2's prefix service (`services::prefix::
    /// steam_prefix_source`): the runtime's facts from `wtm-runtime`'s providers over the store's
    /// committed trees (WP-1.1, receipts), the template from the prefix service (built when
    /// missing), the prefix created through `wtm_prefix::create` (role per contract-changes
    /// "WP-1.8b" item 1, the catalog's `[steam_prefix]` drives). The client's fast-verify checks
    /// the runtime with `IntegrityPolicy::RequireReceipt` (§9.6).
    async fn prefix_source(
        s: &Services,
        runtime: &wtm_model::ArtifactId,
        scratch: bool,
    ) -> Result<(Arc<dyn SteamPrefixSource>, IntegrityPolicy), CoreError> {
        let src = crate::services::prefix::steam_prefix_source(s, runtime, scratch).await?;
        Ok((src, IntegrityPolicy::RequireReceipt))
    }
}

#[cfg(test)]
mod tests {
    use super::client::setup_source;
    use super::lane_runtime;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::services::Services;
    use crate::wiring::{DataRoot, Seams};
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
    use wtm_model::{ErrorKind, JobCx};
    use wtm_testkit::fixtures::SIKARUGIR;

    /// Answers every request with `body`, counting the GETs. Ends with the test process.
    fn serve(body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let gets = Arc::new(AtomicUsize::new(0));
        let seen = gets.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    if first.is_empty() {
                        first.clone_from(&line);
                    }
                    line.clear();
                }
                if first.starts_with("GET ") {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (base, gets)
    }

    /// Exit 7: what onboarding installs is what provisioning opens. The catalog's own entry, with
    /// its pin moved onto test bytes (Valve's file is not in the tree): a clean root has no
    /// setup, one install fetches it once, a second fetches nothing, and `setup_source` finds it
    /// in the store.
    #[tokio::test]
    async fn a_clean_root_fetches_the_setup_once_and_provisioning_finds_it_in_the_store() {
        let bytes = b"MZ, standing in for SteamSetup.exe".to_vec();
        let sha256 = wtm_store::tree::sha256_bytes(&bytes);
        let (base, gets) = serve(bytes.clone());
        let mut c = wtm_catalog::compiled().unwrap().catalog().clone();
        let id = c.steam.components.setup.clone();
        assert!(c.onboarding_set().contains(&id), "{id}");
        let entry = c
            .components
            .components
            .iter_mut()
            .find(|a| a.id == id)
            .unwrap();
        entry.archive.sha256 = sha256;
        entry.archive.size = bytes.len() as u64;
        entry.archive.unpacked_size = Some(bytes.len() as u64);
        entry.archive.urls = vec![format!("{base}/client/installer/SteamSetup.exe")];

        let t = tempfile::tempdir().unwrap();
        let bus = EventBus::new();
        let s = Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(t.path().to_path_buf()),
            seams: Seams::new(),
        };
        let none = setup_source(&s, &c).err().unwrap();
        assert_eq!(none.kind, ErrorKind::NotFound, "a clean root has none");

        let spec = InstallSpec::from_catalog(&c, &id).unwrap();
        let store = Arc::new(wtm_store::Store::open(wtm_store::Paths::custom(t.path())).unwrap());
        let fetcher = Fetcher::new(FetchOptions::default()).unwrap();
        let installer = Installer::new(store, fetcher);
        for _ in 0..2 {
            installer
                .install(InstallRequest::new(&spec), &JobCx::detached())
                .await
                .unwrap();
        }
        assert_eq!(gets.load(Ordering::SeqCst), 1, "fetched once");

        let found = setup_source(&s, &c).unwrap();
        assert_eq!(found.sha256, sha256);
        assert_eq!(found.size, bytes.len() as u64);
        assert_eq!(std::fs::read(&found.path).unwrap(), bytes);
    }

    #[test]
    fn the_steam_lane_needs_the_runtime_that_appends_the_switch() {
        let mut c = wtm_catalog::compiled().unwrap().catalog().clone();
        assert_eq!(lane_runtime(&c).unwrap().as_str(), SIKARUGIR);
        let declared: Vec<_> = c
            .runtimes
            .runtimes
            .iter()
            .filter(|r| r.caps.webhelper_in_process_gpu)
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(declared, [SIKARUGIR], "the alias works on Sikarugir only");
        for r in &mut c.runtimes.runtimes {
            r.caps.webhelper_in_process_gpu = false;
        }
        assert_eq!(lane_runtime(&c), None);
    }

    /// `steam adopt` and `steam install --library` refuse before anything is written or started:
    /// no sign-in (adopt), a relative path, an unknown folder.
    #[tokio::test]
    async fn steam_adopt_and_library_installs_refuse_before_writing() {
        let d = tempfile::tempdir().unwrap();
        let s = Services {
            jobs: JobManager::new(EventBus::new()),
            bus: EventBus::new(),
            root: DataRoot::custom(d.path().to_path_buf()),
            seams: Seams::new(),
        };
        let e = super::steam_adopt(&s, "/Volumes/Games/SteamLibrary".into())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
        assert_eq!(
            super::steam_adopt(&s, "relative".into())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );
        let o = crate::api::InstallOptions {
            library: Some("lf-2".into()),
            ..crate::api::InstallOptions::default()
        };
        let e = super::steam_install(&s, 588430, o).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        assert!(s.jobs.snapshot().is_empty());
    }
}
