//! `SteamClientHost`: the Windows Steam client in the Steam prefix (ARCHITECTURE §9.6, §12.2
//! steps 9–12, §7.6). Never automates a login (hard rule 1): runs stop at Valve's login window,
//! and only `start --show` leaves that window up for the user.
//!
//! - [`SteamClient::provision`] (§12.2 step 9): pre-fetch the pinned build's packages, clone a
//!   fresh prefix, verify and run `SteamSetup.exe /S`, start the package server, run the first
//!   `steam.exe -overridepackageurl http://127.0.0.1:<port>/` with the catalog's CEF flags until
//!   Valve's login window (or a logged-on client), stop it, verify the three WP-0R.4 gates, then
//!   write `steam.cfg`. After the "wineserver died" signature (§7.6) the orphans are swept
//!   (`PrefixProcesses::stop(All, Kill)`, WP-1.5's PrefixHost) and the client is started once
//!   more with the same override and the same server (CCR-0R.4-1, CCR-0R.4-2).
//! - [`SteamClient::start`] / [`SteamClient::show`] / [`SteamClient::stop`] /
//!   [`SteamClient::status`]: later starts run **without** the override (`steam.cfg` holds the
//!   pin), `-silent` unless the window is wanted; the readiness gate is `ActiveProcess\ActiveUser
//!   != 0` (§7.4 step 4). Before each start the runtime is fast-verified ([`integrity`], §9.6).
//!   Each start also lists the library folder with the client ([`library`], §9.6).
//! - [`SteamClient::repair`] (re-run the pinned bootstrap over the prefix) and
//!   [`SteamClient::rebuild`] (fresh clone + one Valve login; game files untouched), §7.6.
//! - Valve's login window needs the user only when it stays up without a logon: the current
//!   client shows it while a remembered login logs on, for about a second or for 20 s and more
//!   (`run.rs`'s module docs, [`health::login_window_waiting`],
//!   [`health::login_in_progress`]). [`follow`] brings the settled state of a client a status
//!   read caught on its way (needs login, starting) to the UI.
//!
//! - A call that runs a client of its own (a start that found none running, and the runs of
//!   `provision`, `repair` and `rebuild`) holds the prefix's start lock ([`start_lock`]) until it
//!   returns, its own stop included, and [`SteamClient::show`] takes that lock before it looks at
//!   the client: a show never hands Valve's window to a client that such a call is about to stop.
//!   A show does not wait for another show's start whose client waits at Valve's sign-in window
//!   (it hands over, which raises that window), and `repair` and `rebuild` stop again the client
//!   that a start their stop cut short brought back, instead of waiting that start out.
//!   Every stop writes one `info` line that names the prefix and who asked ([`STOP_LOG`]).
//!
//! Every Wine process goes through [`PrefixProcesses`] (`spawn` for the client, `run_tool` for
//! `SteamSetup.exe`, `reg query` and `-shutdown`), with `ProcClass::Steam`; every wait is bounded.
//!
//! Owner: WP-1.8b (Team Steam B).

pub mod cfg;
pub mod config;
pub mod follow;
pub mod idle;
pub mod integrity;
pub mod library;
pub mod prefix;
pub mod probe;
mod run;

use crate::health::{self, ClientSignatures, PinEvidence, SteamFiles};
use crate::pkgserver::{
    ClientManifest, PackageServer, PkgCache, PrefetchReport, PrefetchSources, ServeOptions,
    ServerStats,
};
use cfg::ClientRecord;
use integrity::IntegrityPolicy;
use prefix::{ClientPrefix, SteamPrefixSource};
use probe::ServerProbe;
use run::{Goal, RunEnd};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::{
    CancellationToken, CoreError, CoreEvent, Digest, DosPath, JobCx, PrefixId, PrefixProcesses,
    STEAM_EXE_DOS, SteamClientHost, SteamClientState, SteamEvent, StopMode, StopTarget,
    WEBHELPER_IN_PROCESS_GPU, WineTool, async_trait,
};

pub use prefix::{ClonePrefixSource, FixedTemplate, TemplateSource};

/// What the host needs from the catalog (`steam.toml`, `steam-client/`, `signatures.toml`).
#[derive(Debug, Clone)]
pub struct ClientCatalog {
    /// `steam.toml` `client.build`.
    pub pinned: u32,
    /// Valve's manifest text per build.
    pub manifests: BTreeMap<u32, String>,
    /// `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`.
    pub cef_flags: Vec<String>,
    /// `LC_ALL = en_US.UTF-8`.
    pub env: BTreeMap<String, String>,
    pub signatures: ClientSignatures,
}

/// `SteamSetup.exe`, verified against its pin before every use (hard rule 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupSource {
    pub path: PathBuf,
    pub sha256: Digest,
    pub size: u64,
}

/// Every bound the host uses.
#[derive(Debug, Clone)]
pub struct ClientTimings {
    /// `SteamSetup.exe /S` (7 s measured [M WP-0R.4]).
    pub setup: Duration,
    /// After the login window: let `steamui_login.txt` record the client version (6 s, as
    /// `pin.sh`).
    pub login_grace: Duration,
    /// After the login window shows with no login step after it: how long a remembered login
    /// has to log on (`ActiveUser != 0`) or say it is on its way before the window counts as
    /// waiting for the user ([`AUTO_LOGIN_GRACE`]). A client that says it waits for credentials
    /// needs the user at once.
    pub auto_login: Duration,
    /// After the login window shows while the client says its login is on its way
    /// (`health::login_in_progress`): how long it has to log on before the window counts as
    /// waiting for the user ([`LOGIN_PROGRESS_LIMIT`]). A run's budget ends the wait first when
    /// it is shorter.
    pub login_progress: Duration,
    /// Waiting for the prefix to be empty after a stop.
    pub stop: Duration,
    /// `steam.exe -shutdown` before the kill.
    pub shutdown_grace: Duration,
    /// How often a run polls the logs.
    pub poll: Duration,
    /// How often a run asks the registry for `ActiveUser` (one `reg query` each).
    pub reg_poll: Duration,
    /// The readiness gate's timeout without a login (§7.4 step 4: 60 s).
    pub ready: Duration,
    /// How long `start --show` waits for the user's login.
    pub login_wait: Duration,
    /// One `reg query` or `steam.exe -shutdown` tool run.
    pub tool: Duration,
    /// How long a run that reached its goal waits for a webhelper to check for the switch.
    pub webhelper: Duration,
}

/// How long Valve's login window may stay up with no login step logged after it (the client says
/// neither that a login is on its way nor that it waits for credentials) before it counts as
/// waiting for the user ([`ClientTimings::auto_login`]). The current client shows the window
/// during an automatic login: on 2026-11-28 the window showed at 14:32:22 and the client logged
/// on at 14:32:23, while jmac reported that it needed a sign-in. A slow remembered login is not
/// timed by this: it logs its steps behind the window and gets [`LOGIN_PROGRESS_LIMIT`].
pub const AUTO_LOGIN_GRACE: Duration = Duration::from_secs(10);

/// How long Valve's login window may stay up while the client says its login is on its way
/// (`SetLoginState: WaitingForNetwork`, `WaitingForServerResponse` or `WaitingForLibraryReady`
/// in the window's second or later, `health::login_in_progress`) before it counts as waiting for
/// the user ([`ClientTimings::login_progress`]). In the dev prefix, four remembered logins in a
/// row on 2026-11-22 took 21-22 s from the window to `[Logged On`, 20 s of it waiting for the
/// network, and on 2026-11-28 a `-silent` start's window was visible from its `WaitingForNetwork`
/// second on. Ninety seconds is about four times the slowest of those; a start's budget
/// ([`ClientTimings::ready`], 60 s) ends first, and a client still on its way then has timed
/// out, not asked for a sign-in.
pub const LOGIN_PROGRESS_LIMIT: Duration = Duration::from_secs(90);

impl Default for ClientTimings {
    fn default() -> ClientTimings {
        ClientTimings {
            setup: Duration::from_secs(150),
            login_grace: Duration::from_secs(6),
            auto_login: AUTO_LOGIN_GRACE,
            login_progress: LOGIN_PROGRESS_LIMIT,
            stop: Duration::from_secs(30),
            shutdown_grace: Duration::from_secs(15),
            poll: Duration::from_millis(500),
            reg_poll: Duration::from_secs(2),
            ready: Duration::from_secs(60),
            login_wait: Duration::from_secs(600),
            tool: Duration::from_secs(30),
            webhelper: Duration::from_secs(10),
        }
    }
}

/// Everything a [`SteamClient`] is built from (the core wires it, §3.2).
#[derive(Clone)]
pub struct ClientDeps {
    pub procs: Arc<dyn PrefixProcesses>,
    pub prefixes: Arc<dyn SteamPrefixSource>,
    pub catalog: ClientCatalog,
    pub setup: SetupSource,
    /// `$DATA/steam/pkgcache` (one subdirectory per build).
    pub pkgcache: PathBuf,
    pub prefetch: PrefetchSources,
    /// Our logs of client runs and package-server requests (`<logs>/steam-client`).
    pub logs: PathBuf,
    pub probe: Arc<dyn ServerProbe>,
    pub integrity: IntegrityPolicy,
    /// What a fresh bootstrap declares for the §5 space preflight (`prefix::BOOTSTRAP_ESTIMATE`);
    /// `None` skips the preflight (tests whose prefixes take no real space).
    pub bootstrap_space: Option<u64>,
    pub timings: ClientTimings,
}

/// `provision`, `repair` and `rebuild` options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProvisionRequest {
    /// The client build; `None` = the catalog's pin.
    pub pin: Option<u32>,
    /// Bound on the Wine part (install + client runs); `None` = 150 s per run.
    pub timeout: Option<Duration>,
}

/// `start` options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartRequest {
    /// Show Valve's window and wait for the user's login (never automated).
    pub show: bool,
    pub timeout: Option<Duration>,
}

/// The client's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientStatus {
    pub state: SteamClientState,
    pub prefix: PrefixId,
    /// The installed client build.
    pub build: Option<u32>,
    /// Provisioning finished (`steam.cfg` written after a verified pin).
    pub provisioned: bool,
    /// A wineserver serves the Steam prefix.
    pub running: bool,
}

/// What `provision` (or `repair`/`rebuild`) did.
#[derive(Debug, Clone)]
pub struct ProvisionReport {
    /// The state the run reached (`NeedsLogin` on a fresh prefix); the client is stopped
    /// afterwards.
    pub reached: SteamClientState,
    pub status: ClientStatus,
    pub build: u32,
    /// A new prefix was created.
    pub fresh: bool,
    /// Client restarts after a "wineserver died" or broken-client signature.
    pub restarts: u32,
    pub elapsed: Duration,
    pub prefetch: PrefetchReport,
    pub server: ServerStats,
    pub evidence: PinEvidence,
    /// Our log of the (last) client run's Wine output.
    pub client_log: PathBuf,
}

/// The client host for one Steam prefix (the user's, or a scratch one).
pub struct SteamClient {
    deps: ClientDeps,
    /// Serialises operations on the prefix in this process.
    op: tokio::sync::Mutex<()>,
    /// The last state a run of this host observed, or ready once it found the client ready
    /// ([`SteamClient::found_ready`]); the saved registry lags a live client.
    last: Mutex<Option<SteamClientState>>,
    /// Runs on `config/config.vdf` before every client start ([`config`]).
    config_edit: Option<Arc<dyn config::ConfigEdit>>,
    /// What `s:` maps (`$DATA/steam/library`): the library is listed before every client start
    /// ([`library`]).
    library: Option<PathBuf>,
    /// Every other library folder (M4: `steam/libraries.toml`), as the Mac folder and the DOS
    /// path the client knows it by (`<L>:\<subdir>`), listed before every start too.
    folders: Vec<(PathBuf, String)>,
}

impl std::fmt::Debug for SteamClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamClient")
            .field("prefix", &self.deps.prefixes.id())
            .finish_non_exhaustive()
    }
}

fn io(what: &str, p: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", p.display()))
}

/// What `SteamClient::status_of` reads from files (blocking: it runs in `spawn_blocking`), given
/// whether a server serves the prefix, the state a run of this process last observed, and the
/// live registry's `ActiveUser` when it was asked.
fn files_status(
    id: PrefixId,
    pfx: &Path,
    prefix_dir: &Path,
    running: bool,
    last: Option<SteamClientState>,
    user: Option<u32>,
) -> ClientStatus {
    let files = SteamFiles::new(pfx);
    let record = ClientRecord::read(prefix_dir);
    let state = match (running, last) {
        (true, Some(s)) => s,
        (true, None) => {
            let mut active = files.saved_active_process();
            if user.is_some() {
                active.active_user = user;
            }
            // Without a run of our own: the login window's last visibility change says whether
            // it is up, unless a logon was logged after it. The current client shows the window
            // for about a second while a remembered login logs on, and never writes it hidden
            // again, so a stale `WasHidden 0` would read as needing a sign-in long after the
            // client logged on. `ActiveUser != 0` wins either way (`derive_state`); without it, a
            // logged-on client whose registry Wine has not saved yet is `Starting`, never
            // `NeedsLogin`. So is a client whose remembered login says it is on its way behind
            // the window (20 s and more waiting for the network, `health::login_in_progress`).
            // Only the logs' tails are read (`health::LOG_TAIL`).
            let signals = health::RunSignals {
                login_window: files.login_window_waiting_now(),
                ..health::RunSignals::default()
            };
            health::derive_state(true, true, &signals, active, false)
        }
        (false, _) => health::derive_state(
            files.installed(),
            false,
            &health::RunSignals::default(),
            health::ActiveProcess::default(),
            record.broken.is_some(),
        ),
    };
    ClientStatus {
        state,
        prefix: id,
        build: files.installed_build(),
        provisioned: record.provisioned && cfg::has_steam_cfg(&files.steam_cfg()),
        running,
    }
}

/// A unique, sortable stem for log file names (`<unix secs>-<pid>-<seq>`).
pub(crate) fn stamp() -> String {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{secs}-{}-{n}", std::process::id())
}

/// The start locks of this process, one per Steam prefix (its `pfx` path, so per data root too).
static START_LOCKS: std::sync::LazyLock<Mutex<std::collections::HashMap<PathBuf, Arc<StartLock>>>> =
    std::sync::LazyLock::new(Default::default);

/// One prefix's start lock ([`start_lock`]).
#[derive(Default)]
pub(crate) struct StartLock {
    held: Arc<tokio::sync::Mutex<()>>,
    /// Set while the call that holds the lock is a start that shows and its client waits at
    /// Valve's sign-in window for the user: that window stays up until the sign-in, so another
    /// show raises it at once instead of waiting for that call.
    window_waits: std::sync::atomic::AtomicBool,
}

impl StartLock {
    /// Said by the run of a start that shows, as it watches Valve's window; cleared when that
    /// run ends, before any stop, and whenever the lock is taken.
    pub(crate) fn set_window_waits(&self, waits: bool) {
        self.window_waits
            .store(waits, std::sync::atomic::Ordering::SeqCst);
    }

    fn window_waits(&self) -> bool {
        self.window_waits.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The start lock of the Steam prefix at `pfx`, shared by every [`SteamClient`] of this process
/// (the core builds one per call, so [`SteamClient`]'s own operation lock orders nothing between
/// two callers).
///
/// A call that runs a client of its own holds it from before it looks whether one runs until it
/// returns: [`SteamClient::start`] once it found no client to join (a `-silent` start's stop at
/// Valve's sign-in window is inside it), and `provision`, `repair` and `rebuild` for their runs.
/// [`SteamClient::show`], and a start that shows, take it before they look at the client, so the
/// client they hand Valve's window to is never one that such a call is about to stop (2026-11-29:
/// "the login page briefly appears and then disappears entirely"). A start that joins a running
/// client holds nothing, and neither does any stop.
///
/// One holder is not waited for by a show: a start that shows, while its client waits at Valve's
/// sign-in window ([`StartLock::window_waits`]). It never stops its client at that window, so a
/// second click gets the hand-over that raises the window, as it did before the lock.
///
/// It is the innermost lock: taken after the instance's operation lock, and nothing is waited for
/// under it but the client's own run and stop.
pub(crate) fn start_lock(pfx: &Path) -> Arc<StartLock> {
    let mut locks = START_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.entry(pfx.to_path_buf()).or_default().clone()
}

/// The one line every stop of the client writes, with `prefix`, `by` (who asked: [`stop_by`]),
/// `graceful` (`steam.exe -shutdown` first) and `running` (a server served the prefix).
pub const STOP_LOG: &str = "stopping the Steam client";

/// Who asks for a stop, as [`STOP_LOG`]'s `by` says it. Never an account or an id.
pub mod stop_by {
    /// `steam client stop`, the Steam page's Stop.
    pub const USER: &str = "user";
    /// The idle stop's watch.
    pub const IDLE: &str = "idle";
    /// A process's last act (the app's quit, the end of a CLI `run`).
    pub const QUIT: &str = "quit";
    /// The restart after a change of the main display.
    pub const DISPLAY_RESTART: &str = "display restart";
    /// The restart that shows the client a new acf.
    pub const ACF_RESTART: &str = "acf restart";
    /// The dependencies stage, which runs a title's redistributables with the client stopped.
    pub const DEPENDENCIES: &str = "dependencies";
    /// A provisioning run (`provision`, and `rebuild`'s): it always ends with a stop.
    pub const PROVISION: &str = "provision";
    pub const REPAIR: &str = "repair";
    pub const REBUILD: &str = "rebuild";
    /// Sign-out's "delete the Steam prefix".
    pub const DELETE_PREFIX: &str = "delete prefix";
    /// A `-silent` start whose client waits at Valve's sign-in window.
    pub const START_SIGN_IN_WINDOW: &str = "start: sign-in window";
    /// A start that was cancelled (a gate that gave up or timed out, the quit).
    pub const START_CANCELLED: &str = "start: cancelled";
    pub const START_TIMED_OUT: &str = "start: timed out";
    /// A start whose client crashed or exited.
    pub const START_CLIENT_FAILED: &str = "start: client failed";
    /// A start whose webhelper lacks `--in-process-gpu`.
    pub const START_NO_SWITCH: &str = "start: webhelper without the switch";
    /// A start whose run could not be made (a spawn that failed).
    pub const START_RUN_ERROR: &str = "start: run error";
}

impl SteamClient {
    pub fn new(deps: ClientDeps) -> SteamClient {
        SteamClient {
            deps,
            op: tokio::sync::Mutex::new(()),
            last: Mutex::new(None),
            config_edit: None,
            library: None,
            folders: Vec::new(),
        }
    }

    /// Runs `edit` on the client's `config/config.vdf` before every start, with the client
    /// stopped ([`config`]; WP-4.5's Steam Input off).
    pub fn with_config_edit(mut self, edit: Arc<dyn config::ConfigEdit>) -> SteamClient {
        self.config_edit = Some(edit);
        self
    }

    /// Lists the library under `letter_root` (what `s:` maps) with the client before every
    /// start, with the client stopped ([`library`]).
    pub fn with_library(mut self, letter_root: impl Into<PathBuf>) -> SteamClient {
        self.library = Some(letter_root.into());
        self
    }

    /// Lists another library folder, `folder` (the Mac directory holding its `steamapps`), as
    /// `dos` (`D:\SteamLibrary`, an adopted folder's own name) before every start, with the
    /// client stopped ([`library::register_folder`]; M4 WP-4.6 task 5).
    pub fn with_library_folder(
        mut self,
        folder: impl Into<PathBuf>,
        dos: impl Into<String>,
    ) -> SteamClient {
        self.folders.push((folder.into(), dos.into()));
        self
    }

    pub fn prefix_id(&self) -> PrefixId {
        self.deps.prefixes.id()
    }

    pub(crate) fn deps(&self) -> &ClientDeps {
        &self.deps
    }

    fn set_last(&self, s: Option<SteamClientState>, cx: Option<&JobCx>) {
        let mut l = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *l != s {
            *l = s;
            if let (Some(state), Some(cx)) = (s, cx) {
                cx.events
                    .emit(CoreEvent::Steam(SteamEvent::ClientState { state }));
            }
        }
    }

    fn last(&self) -> Option<SteamClientState> {
        *self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn logs_dir(&self) -> PathBuf {
        self.deps.logs.join(self.prefix_id().as_str())
    }

    fn running(&self, cp: &ClientPrefix) -> bool {
        self.deps.probe.server(cp.prefix.pfx.as_path()).is_some()
    }

    /// The state from files, the process probe and (with `ask_registry`, only while running) a
    /// bounded `reg query`.
    async fn status_of(
        &self,
        cp: Option<&ClientPrefix>,
        ask_registry: bool,
    ) -> Result<ClientStatus, CoreError> {
        let id = self.prefix_id();
        let Some(cp) = cp else {
            return Ok(ClientStatus {
                state: SteamClientState::Absent,
                prefix: id,
                build: None,
                provisioned: false,
                running: false,
            });
        };
        let running = self.running(cp);
        let last = if running { self.last() } else { None };
        let mut user = None;
        if running
            && last.is_none()
            && ask_registry
            && let Ok(Some(u)) = run::query_active_user(self, cp).await
        {
            user = Some(u);
        }
        // The files on a blocking thread: a follow looks every 2 s (`follow`).
        let (pfx, dir) = (
            cp.prefix.pfx.as_path().to_path_buf(),
            cp.prefix.dir.as_path().to_path_buf(),
        );
        tokio::task::spawn_blocking(move || files_status(id, &pfx, &dir, running, last, user))
            .await
            .map_err(|e| CoreError::internal(format!("client status task: {e}")))
    }

    /// The prefix's start lock ([`start_lock`]), waited for until `cx` is cancelled: a cancelled
    /// caller stops waiting at once and has started nothing.
    async fn starting(
        &self,
        cp: &ClientPrefix,
        cx: &JobCx,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, CoreError> {
        let lock = start_lock(cp.prefix.pfx.as_path());
        tokio::select! {
            biased;
            () = cx.cancel.cancelled() => Err(CoreError::cancelled()),
            held = lock.held.clone().lock_owned() => {
                // A new holder: whatever an earlier one's run said of its window is over.
                lock.set_window_waits(false);
                Ok(held)
            }
        }
    }

    /// [`Self::starting`] for a show. `None` once the call that holds the lock is a start that
    /// shows whose client waits at Valve's sign-in window: the caller hands over to that client
    /// (it looks again whether it runs) instead of waiting until the user signed in there.
    async fn starting_to_show(
        &self,
        cp: &ClientPrefix,
        cx: &JobCx,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, CoreError> {
        let lock = start_lock(cp.prefix.pfx.as_path());
        loop {
            if lock.window_waits() && self.running(cp) {
                return Ok(None);
            }
            tokio::select! {
                biased;
                () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                held = lock.held.clone().lock_owned() => {
                    lock.set_window_waits(false);
                    return Ok(Some(held));
                }
                () = tokio::time::sleep(self.deps.timings.poll) => {}
            }
        }
    }

    /// [`Self::starting`] for a call that has just stopped the client itself (`repair`, and
    /// `rebuild`, which gives the lock up again before its provisioning takes it). A start that
    /// stop cut short brings its client back once (§7.6) and, when it shows, would then hold the
    /// lock until the user signed in: such a client is stopped again, so that start gives up and
    /// the caller goes on within seconds. So is a client a start left running as it ended.
    async fn starting_stopped(
        &self,
        cp: &ClientPrefix,
        by: &'static str,
        cx: &JobCx,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, CoreError> {
        loop {
            let held = tokio::time::timeout(self.deps.timings.reg_poll, self.starting(cp, cx))
                .await
                .ok()
                .transpose()?;
            if self.running(cp) {
                self.stop_prefix(cp, true, by).await?;
            }
            if let Some(held) = held {
                return Ok(held);
            }
        }
    }

    /// Records that this process found the client ready and says so once (`ClientState { Ready }`
    /// through `cx`, unless this host reported it already): whatever found it, a run of its own,
    /// a start that joined a client someone else started, or a status read before a start. The UI
    /// reduces these events, so a "needs login" read earlier stays up until one comes (the review
    /// of fix/m45-steam-autologin, item 2).
    fn found_ready(&self, cx: &JobCx) {
        self.set_last(Some(SteamClientState::Ready), Some(cx));
    }

    /// `steam client status`.
    pub async fn status(&self) -> Result<ClientStatus, CoreError> {
        let cp = self.deps.prefixes.existing().await?;
        self.status_of(cp.as_ref(), true).await
    }

    fn manifest(&self, build: u32) -> Result<ClientManifest, CoreError> {
        let text = self.deps.catalog.manifests.get(&build).ok_or_else(|| {
            CoreError::invalid_input(format!(
                "the catalog has no manifest for client build {build} (catalog/steam-client/)"
            ))
        })?;
        let m = ClientManifest::parse(text)
            .map_err(|e| CoreError::integrity(format!("client build {build}: {e}")))?;
        if m.version != build {
            return Err(CoreError::integrity(format!(
                "catalog/steam-client/{build} holds a manifest for build {}",
                m.version
            )));
        }
        Ok(m)
    }

    /// Verifies `SteamSetup.exe` against its pin, copies it into the prefix and runs it with `/S`.
    async fn install(
        &self,
        cp: &ClientPrefix,
        budget: Duration,
        cx: &JobCx,
    ) -> Result<(), CoreError> {
        let setup = self.deps.setup.clone();
        let (digest, size) = {
            let p = setup.path.clone();
            tokio::task::spawn_blocking(move || crate::pkgserver::cache::sha256_file(&p))
                .await
                .map_err(|e| CoreError::internal(format!("hash task: {e}")))?
                .map_err(|e| io("hash", &setup.path, e))?
        };
        if digest != setup.sha256 || size != setup.size {
            return Err(CoreError::integrity(format!(
                "{}: sha256 {digest} ({size} B) does not match the pinned {} ({} B)",
                setup.path.display(),
                setup.sha256,
                setup.size
            )));
        }
        let temp = cp.prefix.pfx.as_path().join("drive_c/windows/temp");
        tokio::fs::create_dir_all(&temp)
            .await
            .map_err(|e| io("mkdir", &temp, e))?;
        let name = format!("wintomac-SteamSetup-{}.exe", std::process::id());
        let copy = temp.join(&name);
        tokio::fs::copy(&setup.path, &copy)
            .await
            .map_err(|e| io("copy", &setup.path, e))?;
        let handle = self.deps.procs.attach(&cp.prefix, &cp.runtime).await?;
        let program = DosPath::new(format!("C:\\windows\\temp\\{name}"))
            .map_err(|e| CoreError::internal(e.to_string()))?;
        cx.progress.step(2, 4, "SteamSetup.exe /S");
        let out = self
            .deps
            .procs
            .run_tool(
                &handle,
                WineTool::Exe {
                    program,
                    args: vec!["/S".into()],
                },
                budget.min(self.deps.timings.setup),
            )
            .await;
        let _ = tokio::fs::remove_file(&copy).await;
        let out = out?;
        if out.timed_out {
            return Err(CoreError::timeout(format!(
                "SteamSetup.exe /S did not finish (log: {})",
                out.log
            )));
        }
        if out.code != 0 {
            return Err(CoreError::internal(format!(
                "SteamSetup.exe /S exited {} (log: {})",
                out.code, out.log
            )));
        }
        // The NSIS installer may hand off to a child: give the files a moment to appear.
        let files = SteamFiles::new(cp.prefix.pfx.as_path());
        let t0 = Instant::now();
        while !files.installed() && t0.elapsed() < Duration::from_secs(20) {
            cx.check_cancelled()?;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if !files.installed() {
            return Err(CoreError::internal(format!(
                "SteamSetup.exe /S left no Steam.exe in {}",
                files.dir().display()
            )));
        }
        if files.log("bootstrap_log.txt").exists() {
            return Err(CoreError::internal(
                "SteamSetup.exe started Steam by itself (bootstrap_log.txt exists)",
            ));
        }
        Ok(())
    }

    /// Ends every process in the prefix and waits until its wineserver is gone. `graceful` first
    /// asks the client to quit (`steam.exe -shutdown`, §7.5 "Drain (Steam prefix)"). `by`: who
    /// asked ([`stop_by`]), for the stop's log line.
    pub(crate) async fn stop_prefix(
        &self,
        cp: &ClientPrefix,
        graceful: bool,
        by: &'static str,
    ) -> Result<(), CoreError> {
        self.stop_prefix_within(cp, graceful, None, by).await
    }

    /// [`Self::stop_prefix`]; `longer`: Steam gets this long to quit by itself instead of
    /// [`ClientTimings::shutdown_grace`], until the token is cancelled ([`Self::stop_with_grace`]).
    ///
    /// Every stop of the client goes through here, and each writes one line ([`STOP_LOG`]).
    async fn stop_prefix_within(
        &self,
        cp: &ClientPrefix,
        graceful: bool,
        longer: Option<(Duration, &CancellationToken)>,
        by: &'static str,
    ) -> Result<(), CoreError> {
        let id = &cp.prefix.meta.id;
        let pfx = cp.prefix.pfx.as_path();
        let t = &self.deps.timings;
        let running = self.deps.probe.server(pfx).is_some();
        // Only a client that runs is asked to quit; anything else is ended.
        let graceful = graceful && running;
        tracing::info!(prefix = %id, by, graceful, running, "{STOP_LOG}");
        let handle = self.deps.procs.attach(&cp.prefix, &cp.runtime).await?;
        if graceful {
            SteamFiles::new(pfx)
                .ensure_alias()
                .map_err(|e| CoreError::internal(format!("{}: {e}", health::STEAM_ALIAS)))?;
            let exe =
                DosPath::new(STEAM_EXE_DOS).map_err(|e| CoreError::internal(e.to_string()))?;
            let _ = self
                .deps
                .procs
                .run_tool(
                    &handle,
                    WineTool::Exe {
                        program: exe,
                        args: vec!["-shutdown".into()],
                    },
                    t.tool,
                )
                .await;
            // The server lingers 30 s after the client's exit, so its exit is no signal: Steam
            // zeroes `ActiveProcess\pid` when it quits cleanly [I]; otherwise the grace runs out.
            // Each query is bounded by the grace left, not by `tool`: a hung one cannot stretch
            // the grace (decision 25 (b): the worst stop is then about tool + grace + the kill +
            // `stop`, 75 s and the kill with the defaults), and Steam still gets all of it.
            // A longer grace never makes one query longer than the usual grace: a cut is then
            // seen within that.
            let grace = || match longer {
                Some((g, cut)) if !cut.is_cancelled() => g.max(t.shutdown_grace),
                _ => t.shutdown_grace,
            };
            let t0 = Instant::now();
            while self.deps.probe.server(pfx).is_some() && t0.elapsed() < grace() {
                let left = grace().saturating_sub(t0.elapsed()).min(t.shutdown_grace);
                if let Ok(Some(0)) = run::query_active_process(self, cp, "pid", left).await {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        self.deps
            .procs
            .stop(id, StopTarget::All, StopMode::Kill)
            .await?;
        let t0 = Instant::now();
        while self.deps.probe.server(pfx).is_some() {
            if t0.elapsed() >= t.stop {
                return Err(CoreError::busy(format!(
                    "the wineserver of {id} is still running {} s after the stop",
                    t.stop.as_secs()
                )));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }

    /// The bootstrap with the override: package server, run(s) to the login window, stop, gates,
    /// `steam.cfg`. Shared by `provision`, `repair` and `rebuild`.
    async fn bootstrap(
        &self,
        cp: &ClientPrefix,
        manifest: &ClientManifest,
        routes: crate::pkgserver::RouteTable,
        deadline: Instant,
        by: &'static str,
        cx: &JobCx,
    ) -> Result<(SteamClientState, u32, ServerStats, PathBuf), CoreError> {
        let build = manifest.version;
        let files = SteamFiles::new(cp.prefix.pfx.as_path());
        let left = || deadline.saturating_duration_since(Instant::now());
        let logs = self.logs_dir();
        let server = PackageServer::start(
            routes,
            ServeOptions {
                deadline: left() + Duration::from_secs(60),
                log_file: Some(logs.join(format!("{}-pkgserver.jsonl", stamp()))),
                ..ServeOptions::default()
            },
        )
        .await?;
        let result = async {
            server.preflight(manifest.bytes()).await?;
            let mut args = vec!["-overridepackageurl".to_owned(), server.url()];
            args.extend(self.deps.catalog.cef_flags.iter().cloned());
            let mut restarts = 0u32;
            loop {
                cx.check_cancelled()?;
                cx.progress.step(3, 4, "first client start (pinned)");
                let r =
                    run::run_client(self, cp, "provision", &args, Goal::LoginWindow, left(), cx)
                        .await;
                // Whatever happened, nothing of this run is left behind.
                let stopped = self.stop_prefix(cp, false, by).await;
                let r = r?;
                stopped?;
                if let Some(why) = r.end.failure() {
                    self.mark_broken(cp, Some(&why));
                    if restarts == 0 {
                        // §7.6: the orphans were swept by the stop above; restart once with the
                        // same override (the bootstrap completed before the crash [M WP-0R.4]).
                        restarts += 1;
                        continue;
                    }
                    return Err(CoreError::internal(format!(
                        "the Steam client failed twice ({why}; log: {}); try `steam client repair`",
                        r.log.display()
                    )));
                }
                match r.end {
                    RunEnd::LoginWindow => {
                        return Ok((SteamClientState::NeedsLogin, restarts, r.log));
                    }
                    RunEnd::Ready => return Ok((SteamClientState::Ready, restarts, r.log)),
                    RunEnd::TimedOut => {
                        return Err(CoreError::timeout(format!(
                            "the Steam client did not reach its login window in time (log: {})",
                            r.log.display()
                        )));
                    }
                    RunEnd::SwitchMissing(exe) => return Err(self.switch_missing(cp, &exe)),
                    RunEnd::ServerDied(_) | RunEnd::Broken(_) | RunEnd::Exited => {
                        return Err(CoreError::internal("unreachable: a failure end"));
                    }
                    RunEnd::Cancelled => return Err(CoreError::cancelled()),
                }
            }
        }
        .await;
        let stats = server.stop().await;
        let (reached, restarts, log) = result?;
        // The three WP-0R.4 gates, and the installed build.
        let evidence = files.evidence();
        let installed = files.installed_build();
        if installed != Some(build) || !evidence.holds(build) {
            let mut why = evidence.why_not(build);
            if installed != Some(build) {
                why.push(format!(
                    "package/steam_client_win64.manifest has build {installed:?}"
                ));
            }
            let why = why.join("; ");
            self.mark_broken(cp, Some(&why));
            return Err(CoreError::integrity(format!(
                "the client pin to {build} did not hold: {why}"
            )));
        }
        // §12.2 step 9.4: from now on, starts run without the override.
        cfg::write_steam_cfg(&files.steam_cfg())?;
        ClientRecord {
            schema: ClientRecord::SCHEMA,
            build: Some(build),
            provisioned: true,
            broken: None,
        }
        .write(cp.prefix.dir.as_path())?;
        Ok((reached, restarts, stats, log))
    }

    /// The failure of a run whose webhelper lacks the switch (§9.6), distinct from a crash: a
    /// restart would come up the same, and the client would draw a black window.
    fn switch_missing(&self, cp: &ClientPrefix, exe: &str) -> CoreError {
        self.mark_broken(cp, Some(run::NO_SWITCH));
        CoreError::integrity(format!(
            "{}: {exe} runs without {WEBHELPER_IN_PROCESS_GPU}, so Valve's window would be black: \
             the client must start as {STEAM_EXE_DOS} on a runtime that appends the switch",
            run::NO_SWITCH
        ))
    }

    fn mark_broken(&self, cp: &ClientPrefix, why: Option<&str>) {
        let mut r = ClientRecord::read(cp.prefix.dir.as_path());
        r.broken = why.map(str::to_owned);
        let _ = r.write(cp.prefix.dir.as_path());
    }

    /// Pre-fetch and route the packages of `build`.
    async fn packages(
        &self,
        manifest: &ClientManifest,
        cx: &JobCx,
    ) -> Result<(PrefetchReport, crate::pkgserver::RouteTable), CoreError> {
        let cache = PkgCache::new(&self.deps.pkgcache, manifest.version);
        cx.progress.step(1, 4, "client packages");
        let report = cache.prefetch(manifest, &self.deps.prefetch, cx).await?;
        let m = manifest.clone();
        let routes = tokio::task::spawn_blocking(move || cache.routes(&m))
            .await
            .map_err(|e| CoreError::internal(format!("routes task: {e}")))??;
        if !routes.missing.is_empty() {
            return Err(CoreError::integrity(format!(
                "client build {}: no verified file for {}",
                manifest.version,
                routes.missing.join(", ")
            )));
        }
        Ok((report, routes))
    }

    fn verify_runtime(&self, cp: &ClientPrefix) -> Result<(), CoreError> {
        let r = integrity::fast_verify(&cp.runtime, self.deps.integrity)?;
        if !r.intact() {
            return Err(CoreError::integrity(format!(
                "runtime {} was modified: {}",
                cp.runtime.spec.artifact.id,
                r.problems.join("; ")
            )));
        }
        Ok(())
    }

    /// `steam client provision [--pin B] [--timeout S]` (see the module docs). A prefix that is
    /// already provisioned with the same build gets a verification run (a start without the
    /// override, to the login window or a logged-on client); a different build is refused (the
    /// in-place bump is WP-6.4's; `rebuild --pin` starts over).
    pub async fn provision(
        &self,
        req: &ProvisionRequest,
        cx: &JobCx,
    ) -> Result<ProvisionReport, CoreError> {
        let _op = self.op.lock().await;
        cx.check_cancelled()?;
        self.provision_locked(req, cx).await
    }

    async fn provision_locked(
        &self,
        req: &ProvisionRequest,
        cx: &JobCx,
    ) -> Result<ProvisionReport, CoreError> {
        let t0 = Instant::now();
        let build = req.pin.unwrap_or(self.deps.catalog.pinned);
        let manifest = self.manifest(build)?;
        let budget = req.timeout.unwrap_or(Duration::from_secs(150));
        let (prefetch, routes) = self.packages(&manifest, cx).await?;
        let deadline = Instant::now() + budget;
        let (cp, fresh) = match self.deps.prefixes.existing().await? {
            Some(cp) => (cp, false),
            None => {
                // The pkgcache sits on $DATA's volume, with the prefixes (§5). Through the job's
                // space check when it has one (the store's, which also evicts unneeded kept
                // archives; M4 WP-4.10 R6), else the volume's free space alone.
                if let Some(estimate) = self.deps.bootstrap_space {
                    match (&cx.space, wtm_model::UnixPath::new(&self.deps.pkgcache)) {
                        (Some(_), Ok(at)) => {
                            cx.preflight_at(&at, wtm_model::Bytes(estimate)).await?;
                        }
                        _ => prefix::space_preflight(&self.deps.pkgcache, estimate)?,
                    }
                }
                (self.deps.prefixes.create(cx).await?, true)
            }
        };
        if self.running(&cp) {
            return Err(CoreError::busy(format!(
                "the Steam client in {} is running; stop it first",
                cp.prefix.meta.id
            )));
        }
        // The runs below start a client and stop it again: a show waits for them ([`start_lock`]).
        let _starting = self.starting(&cp, cx).await?;
        self.verify_runtime(&cp)?;
        let files = SteamFiles::new(cp.prefix.pfx.as_path());
        if files.bootstrapped() {
            match files.installed_build() {
                Some(b) if b == build => {}
                other => {
                    return Err(CoreError::conflict(format!(
                        "{} has client build {} installed, not {build}; `steam client rebuild \
                         --pin {build}` provisions it from scratch",
                        cp.prefix.meta.id,
                        other.map_or_else(|| "unknown".to_owned(), |b| b.to_string())
                    )));
                }
            }
        }
        let record = ClientRecord::read(cp.prefix.dir.as_path());
        let (reached, restarts, server, log) =
            if files.bootstrapped() && record.provisioned && cfg::has_steam_cfg(&files.steam_cfg())
            {
                // Already provisioned: verify it starts with the pin held by steam.cfg.
                let r = self
                    .verify_run(&cp, deadline.saturating_duration_since(Instant::now()), cx)
                    .await?;
                (r.0, r.1, ServerStats::default(), r.2)
            } else {
                if !files.installed() {
                    self.install(&cp, deadline.saturating_duration_since(Instant::now()), cx)
                        .await?;
                }
                cfg::remove_steam_cfg(&files.steam_cfg())?;
                self.bootstrap(&cp, &manifest, routes, deadline, stop_by::PROVISION, cx)
                    .await?
            };
        self.set_last(None, None);
        cx.events
            .emit(CoreEvent::Steam(SteamEvent::ClientState { state: reached }));
        let status = self.status_of(Some(&cp), false).await?;
        Ok(ProvisionReport {
            reached,
            status,
            build,
            fresh,
            restarts,
            elapsed: t0.elapsed(),
            prefetch,
            server,
            evidence: files.evidence(),
            client_log: log,
        })
    }

    /// A start without the override on a provisioned prefix, to the login window (or a logged-on
    /// client), then a stop. Checks the pin still holds.
    async fn verify_run(
        &self,
        cp: &ClientPrefix,
        budget: Duration,
        cx: &JobCx,
    ) -> Result<(SteamClientState, u32, PathBuf), CoreError> {
        let mut args: Vec<String> = self.deps.catalog.cef_flags.clone();
        args.push("-silent".into());
        let mut restarts = 0;
        loop {
            let r = run::run_client(self, cp, "verify", &args, Goal::LoginWindow, budget, cx).await;
            let stopped = self.stop_prefix(cp, false, stop_by::PROVISION).await;
            let r = r?;
            stopped?;
            if let Some(why) = r.end.failure() {
                self.mark_broken(cp, Some(&why));
                if restarts == 0 {
                    restarts += 1;
                    continue;
                }
            }
            let state = match r.end {
                RunEnd::LoginWindow => SteamClientState::NeedsLogin,
                RunEnd::Ready => SteamClientState::Ready,
                RunEnd::Cancelled => return Err(CoreError::cancelled()),
                RunEnd::SwitchMissing(exe) => return Err(self.switch_missing(cp, &exe)),
                other => {
                    return Err(CoreError::internal(format!(
                        "the provisioned client did not come up ({other:?}; log: {})",
                        r.log.display()
                    )));
                }
            };
            let files = SteamFiles::new(cp.prefix.pfx.as_path());
            let build = files.installed_build();
            let e = files.evidence();
            if let Some(b) = build
                && (e.client_version != Some(b) || e.cdn_win64_manifest_fetches > 0)
            {
                self.mark_broken(
                    cp,
                    Some("the pin did not hold on a start without the override"),
                );
                return Err(CoreError::integrity(format!(
                    "client build {b} did not hold: {}",
                    e.why_not(b).join("; ")
                )));
            }
            self.mark_broken(cp, None);
            return Ok((state, restarts, r.log));
        }
    }

    /// `steam client start [--show] [--timeout S]`: starts a provisioned client without the
    /// override (`-silent` unless `show`) and waits for `ActiveUser != 0`. A client that needs
    /// Valve's login is stopped again and the call fails `NeedsUserAction`, unless `show`, where
    /// the window stays up for the user until the timeout. A ready client stays running.
    ///
    /// A start that runs a client of its own holds the prefix's start lock until it returns
    /// ([`start_lock`]); one that joins a running client holds nothing. With `show`, the lock is
    /// taken before the look at the client, as [`Self::show`] does (and as there, the client of
    /// another start that shows, waiting at Valve's sign-in window, gets the hand-over at once).
    pub async fn start(&self, req: &StartRequest, cx: &JobCx) -> Result<ClientStatus, CoreError> {
        let _op = self.op.lock().await;
        cx.check_cancelled()?;
        let cp = self.deps.prefixes.existing().await?.ok_or_else(|| {
            CoreError::not_found("The Windows Steam client is not set up yet")
                .with_detail("no Steam prefix yet; run `jmac steam client provision`")
        })?;
        let files = SteamFiles::new(cp.prefix.pfx.as_path());
        let record = ClientRecord::read(cp.prefix.dir.as_path());
        if !files.bootstrapped() || !record.provisioned || !cfg::has_steam_cfg(&files.steam_cfg()) {
            return Err(CoreError::conflict(format!(
                "the Steam client in {} is not set up yet",
                cp.prefix.meta.id
            ))
            .with_detail("run `jmac steam client provision`"));
        }
        let t = &self.deps.timings;
        // Held from here until this call returns, its stops below included ([`start_lock`]).
        let _starting = loop {
            if !req.show && self.running(&cp) {
                // Someone else started it: wait for readiness without starting another instance,
                // and leave it running whatever happens (it is not ours to stop).
                let budget = req.timeout.unwrap_or(t.ready);
                let t0 = Instant::now();
                loop {
                    // The registry query watches the cancel (the app's quit, decision 25 (b)).
                    let s = run::unless_cancelled(cx, self.status_of(Some(&cp), true))
                        .await
                        .ok_or_else(CoreError::cancelled)??;
                    match s.state {
                        SteamClientState::Ready => {
                            self.found_ready(cx);
                            return Ok(s);
                        }
                        _ if !s.running => break,
                        _ => {}
                    }
                    if t0.elapsed() >= budget {
                        if s.state == SteamClientState::NeedsLogin {
                            return Err(CoreError::needs_user_action(
                                "Steam is waiting for you to sign in. Open the Steam page, press \
                                 Show Steam Window and sign in there",
                            )
                            .with_detail("`jmac steam client show` brings up Valve's window"));
                        }
                        return Err(CoreError::timeout(format!(
                            "the running Steam client was not ready within {} s",
                            budget.as_secs()
                        )));
                    }
                    tokio::select! {
                        () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                        () = tokio::time::sleep(t.reg_poll) => {}
                    }
                }
            }
            // No client to join: this call runs one, after any call that runs one now. A show
            // waits that call out, so it never looks at a client that is about to be stopped. A
            // `-silent` start looks again every `reg_poll` instead: a client that came up
            // meanwhile (a show's, whose call lasts until the user signed in) is joined above, as
            // it always was.
            let starting = if req.show {
                self.starting_to_show(&cp, cx).await?
            } else {
                match tokio::time::timeout(t.reg_poll, self.starting(&cp, cx)).await {
                    Ok(starting) => Some(starting?),
                    Err(_) => continue,
                }
            };
            if self.running(&cp) {
                if req.show {
                    return self.show_locked(&cp, cx).await;
                }
                // The call that held the lock left its client running: joined above.
                continue;
            }
            if let Some(starting) = starting {
                break starting;
            }
            // Another show's client went as this one was about to hand over: looked at again.
        };
        self.verify_runtime(&cp)?;
        if let Some(edit) = &self.config_edit
            && let Err(e) = config::apply(&files.config_vdf(), edit.as_ref())
        {
            // The client starts either way: its configuration is not worth a game.
            tracing::warn!(error = %e, "the Steam client's configuration was not edited");
        }
        if let Some(root) = &self.library
            && let Err(e) = library::register(&files, root)
        {
            // Nor is this: a game of ours still starts, and the client can be told by hand.
            tracing::warn!(error = %e, "the Steam library was not listed with the client");
        }
        for (folder, dos) in &self.folders {
            if let Err(e) = library::register_folder(&files, folder, dos) {
                tracing::warn!(error = %e, dos, "a Steam library folder was not listed with the client");
            }
        }
        let budget = req
            .timeout
            .unwrap_or(if req.show { t.login_wait } else { t.ready });
        let mut args: Vec<String> = self.deps.catalog.cef_flags.clone();
        if !req.show {
            args.push("-silent".into());
        }
        let mut restarts = 0;
        loop {
            let r = run::run_client(
                self,
                &cp,
                "start",
                &args,
                Goal::Ready {
                    wait_for_login: req.show,
                },
                budget,
                cx,
            )
            .await;
            // Whatever follows, a show no longer hands over to this run's client ([`start_lock`]).
            start_lock(cp.prefix.pfx.as_path()).set_window_waits(false);
            let end = match r {
                Ok(r) => r.end,
                Err(e) => {
                    let _ = self.stop_prefix(&cp, false, stop_by::START_RUN_ERROR).await;
                    return Err(e);
                }
            };
            match end {
                RunEnd::Ready => {
                    self.mark_broken(&cp, None);
                    self.found_ready(cx);
                    return self.status_of(Some(&cp), false).await;
                }
                RunEnd::LoginWindow => {
                    self.stop_prefix(&cp, false, stop_by::START_SIGN_IN_WINDOW)
                        .await?;
                    self.set_last(None, None);
                    return Err(CoreError::needs_user_action(
                        "The Windows Steam app needs you to sign in once. Open the Steam page, \
                         press Show Steam Window and sign in there",
                    )
                    .with_detail(
                        "run `jmac steam client start --show` and sign in in Valve's window",
                    ));
                }
                RunEnd::SwitchMissing(exe) => {
                    self.stop_prefix(&cp, false, stop_by::START_NO_SWITCH)
                        .await?;
                    self.set_last(None, None);
                    return Err(self.switch_missing(&cp, &exe));
                }
                RunEnd::ServerDied(_) | RunEnd::Broken(_) | RunEnd::Exited => {
                    let why = end.failure().unwrap_or_default();
                    self.stop_prefix(&cp, false, stop_by::START_CLIENT_FAILED)
                        .await?;
                    self.mark_broken(&cp, Some(&why));
                    if restarts == 0 {
                        // §7.6 "Steam client crash": one automatic restart.
                        restarts += 1;
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                    self.set_last(None, None);
                    return Err(CoreError::internal(format!(
                        "the Steam client failed twice ({why}); try `steam client repair`"
                    )));
                }
                RunEnd::TimedOut => {
                    self.stop_prefix(&cp, true, stop_by::START_TIMED_OUT)
                        .await?;
                    self.set_last(None, None);
                    return Err(CoreError::timeout(format!(
                        "the Steam client was not ready within {} s",
                        budget.as_secs()
                    )));
                }
                RunEnd::Cancelled => {
                    self.stop_prefix(&cp, false, stop_by::START_CANCELLED)
                        .await?;
                    self.set_last(None, None);
                    return Err(CoreError::cancelled());
                }
            }
        }
    }

    async fn show_locked(&self, cp: &ClientPrefix, cx: &JobCx) -> Result<ClientStatus, CoreError> {
        // A running client: `steam.exe` again brings its window up (Valve's single instance).
        SteamFiles::new(cp.prefix.pfx.as_path())
            .ensure_alias()
            .map_err(|e| CoreError::internal(format!("{}: {e}", health::STEAM_ALIAS)))?;
        let handle = self.deps.procs.attach(&cp.prefix, &cp.runtime).await?;
        let exe = DosPath::new(STEAM_EXE_DOS).map_err(|e| CoreError::internal(e.to_string()))?;
        let mut args = self.deps.catalog.cef_flags.clone();
        args.push("steam://open/main".into());
        let out = self
            .deps
            .procs
            .run_tool(
                &handle,
                WineTool::Exe { program: exe, args },
                self.deps.timings.tool,
            )
            .await?;
        if out.timed_out {
            return Err(CoreError::timeout(
                "steam.exe did not hand over to the running client",
            ));
        }
        let st = self.status_of(Some(cp), true).await?;
        if st.state == SteamClientState::Ready {
            self.found_ready(cx);
        }
        Ok(st)
    }

    /// `steam client show`: brings Valve's window up (starting the client with it if needed).
    ///
    /// It first waits for any call of this process that runs a client of its own in this prefix
    /// ([`start_lock`]; a cancel of `cx` ends the wait), then looks: a client that runs gets
    /// the hand-over, and with none it starts one with Valve's window, as its own call. It does
    /// not wait for another show's start once that start's client waits at Valve's sign-in
    /// window: that client gets the hand-over at once.
    pub async fn show(
        &self,
        timeout: Option<Duration>,
        cx: &JobCx,
    ) -> Result<ClientStatus, CoreError> {
        let req = StartRequest {
            show: true,
            timeout,
        };
        {
            let _op = self.op.lock().await;
            if let Some(cp) = self.deps.prefixes.existing().await? {
                let _starting = self.starting_to_show(&cp, cx).await?;
                if self.running(&cp) {
                    return self.show_locked(&cp, cx).await;
                }
            }
        }
        // Both locks are given back first: the start takes them itself, and looks again.
        self.start(&req, cx).await
    }

    /// `steam client stop`: `steam.exe -shutdown`, then everything in the prefix is ended
    /// (`wineserver -k` and the sweep, through `PrefixProcesses::stop`). Idempotent. The user's
    /// own stop ([`stop_by::USER`]); it never waits for a start in flight ([`start_lock`]).
    pub async fn stop(&self, cx: &JobCx) -> Result<ClientStatus, CoreError> {
        self.stop_by(stop_by::USER, cx).await
    }

    /// [`Self::stop`] for another asker, which the stop's log line names ([`stop_by`]).
    pub async fn stop_by(&self, by: &'static str, cx: &JobCx) -> Result<ClientStatus, CoreError> {
        self.stop_within(None, by, cx).await
    }

    /// [`Self::stop`] where Steam gets `grace` to quit by itself after `-shutdown` instead of
    /// [`ClientTimings::shutdown_grace`] (the wait ends as soon as it has quit, so a clean exit
    /// costs nothing). For a stop that may come seconds after a game's exit, while the client
    /// still uploads the game's saves to Steam Cloud: the restart for a display change
    /// (ARCHITECTURE §7.2 "Displays"). Once `cut` is cancelled (the process is quitting) the
    /// usual grace applies again, so the stop keeps the quit's bounds. Its log line says
    /// [`stop_by::DISPLAY_RESTART`].
    pub async fn stop_with_grace(
        &self,
        grace: Duration,
        cut: &CancellationToken,
        cx: &JobCx,
    ) -> Result<ClientStatus, CoreError> {
        self.stop_within(Some((grace, cut)), stop_by::DISPLAY_RESTART, cx)
            .await
    }

    async fn stop_within(
        &self,
        longer: Option<(Duration, &CancellationToken)>,
        by: &'static str,
        cx: &JobCx,
    ) -> Result<ClientStatus, CoreError> {
        let _op = self.op.lock().await;
        let _ = cx;
        let Some(cp) = self.deps.prefixes.existing().await? else {
            return self.status_of(None, false).await;
        };
        let graceful = self.running(&cp);
        self.stop_prefix_within(&cp, graceful, longer, by).await?;
        self.set_last(None, None);
        self.status_of(Some(&cp), false).await
    }

    /// `steam client repair` (§7.6): re-runs the pinned bootstrap over the prefix. `steam.cfg`
    /// and the install markers go, the client starts once with the override (it re-verifies its
    /// files and fetches what is missing from our server), and `steam.cfg` comes back after the
    /// gates pass. Game files and the login stay.
    pub async fn repair(
        &self,
        req: &ProvisionRequest,
        cx: &JobCx,
    ) -> Result<ProvisionReport, CoreError> {
        let _op = self.op.lock().await;
        cx.check_cancelled()?;
        let t0 = Instant::now();
        let cp = self.deps.prefixes.existing().await?.ok_or_else(|| {
            CoreError::not_found(
                "The Windows Steam client is not set up, so there is nothing to repair",
            )
            .with_detail("no Steam prefix to repair; run `jmac steam client provision`")
        })?;
        let files = SteamFiles::new(cp.prefix.pfx.as_path());
        let build = req
            .pin
            .or_else(|| ClientRecord::read(cp.prefix.dir.as_path()).build)
            .or_else(|| files.installed_build())
            .unwrap_or(self.deps.catalog.pinned);
        let manifest = self.manifest(build)?;
        let (prefetch, routes) = self.packages(&manifest, cx).await?;
        self.stop_prefix(&cp, self.running(&cp), stop_by::REPAIR)
            .await?;
        // The bootstrap below starts a client and stops it again: a show waits for it
        // ([`start_lock`]). The stop above waits for nothing, like every stop; a start it cut
        // short brings its client back once, and that client is stopped again.
        let _starting = self.starting_stopped(&cp, stop_by::REPAIR, cx).await?;
        // The budget is the Wine part's: the wait for a start in flight is not taken from it.
        let deadline = Instant::now() + req.timeout.unwrap_or(Duration::from_secs(150));
        self.verify_runtime(&cp)?;
        if !files.installed() {
            self.install(&cp, deadline.saturating_duration_since(Instant::now()), cx)
                .await?;
        }
        cfg::remove_steam_cfg(&files.steam_cfg())?;
        // A downgrade or a damaged install: the bootstrapper re-verifies only without these
        // (§12.2 step 11).
        cfg::remove_if_present(&files.installed_marker())?;
        cfg::remove_if_present(&files.installed_manifest())?;
        let mut r = ClientRecord::read(cp.prefix.dir.as_path());
        r.provisioned = false;
        r.write(cp.prefix.dir.as_path())?;
        let (reached, restarts, server, log) = self
            .bootstrap(&cp, &manifest, routes, deadline, stop_by::REPAIR, cx)
            .await?;
        self.set_last(None, None);
        let status = self.status_of(Some(&cp), false).await?;
        Ok(ProvisionReport {
            reached,
            status,
            build,
            fresh: false,
            restarts,
            elapsed: t0.elapsed(),
            prefetch,
            server,
            evidence: files.evidence(),
            client_log: log,
        })
    }

    /// `steam client rebuild` (§7.6): stops the client, deletes the Steam prefix and provisions a
    /// fresh one (one Valve login again; game files live outside the prefix and stay).
    pub async fn rebuild(
        &self,
        req: &ProvisionRequest,
        cx: &JobCx,
    ) -> Result<ProvisionReport, CoreError> {
        let _op = self.op.lock().await;
        cx.check_cancelled()?;
        if let Some(cp) = self.deps.prefixes.existing().await? {
            self.stop_prefix(&cp, self.running(&cp), stop_by::REBUILD)
                .await?;
            // A start that stop cut short has ended, with the client it brought back, before
            // the prefix goes; the provisioning below takes the lock itself.
            drop(self.starting_stopped(&cp, stop_by::REBUILD, cx).await?);
            self.deps.prefixes.remove(cx).await?;
        }
        self.set_last(None, None);
        self.provision_locked(req, cx).await
    }

    /// The Steam prefix with its runtime, if it exists (the dependencies stage runs a title's
    /// redistributables in it, §12.2 step 6).
    pub async fn existing_prefix(&self) -> Result<Option<ClientPrefix>, CoreError> {
        self.deps.prefixes.existing().await
    }

    /// The `PrefixProcesses` the client runs on.
    pub fn processes(&self) -> Arc<dyn PrefixProcesses> {
        self.deps.procs.clone()
    }

    /// Sign-out's "delete the Steam prefix" (§12.2 step 13): stops the client and deletes the
    /// prefix (the client's machine-bound login goes with it; game files live outside it and
    /// stay). `Ok(false)` when there was no prefix.
    pub async fn delete_prefix(&self, cx: &JobCx) -> Result<bool, CoreError> {
        let _op = self.op.lock().await;
        cx.check_cancelled()?;
        let Some(cp) = self.deps.prefixes.existing().await? else {
            return Ok(false);
        };
        self.stop_prefix(&cp, self.running(&cp), stop_by::DELETE_PREFIX)
            .await?;
        self.deps.prefixes.remove(cx).await?;
        self.set_last(None, None);
        Ok(true)
    }
}

#[async_trait]
impl SteamClientHost for SteamClient {
    async fn state(&self) -> SteamClientState {
        match self.deps.prefixes.existing().await {
            Ok(cp) => self
                .status_of(cp.as_ref(), false)
                .await
                .map_or(SteamClientState::Broken, |s| s.state),
            Err(_) => SteamClientState::Broken,
        }
    }

    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        cx.check_cancelled()?;
        let cp = self.deps.prefixes.existing().await?;
        if cp.is_none() {
            return Err(CoreError::not_found(
                "no Steam prefix yet; provision the client first",
            ));
        }
        let s = run::unless_cancelled(cx, self.status_of(cp.as_ref(), true))
            .await
            .ok_or_else(CoreError::cancelled)??;
        if s.state == SteamClientState::Ready {
            // Ready already (a client someone else started, or a remembered login that logged
            // on after a read said "needs login"): the UI hears it here, since no start follows.
            self.found_ready(cx);
            return Ok(());
        }
        let st = self
            .start(
                &StartRequest {
                    show: show_login,
                    timeout: None,
                },
                cx,
            )
            .await?;
        if st.state == SteamClientState::Ready {
            Ok(())
        } else {
            Err(CoreError::needs_user_action(
                "The Windows Steam app isn't ready. Open the Steam page, press Show Steam Window \
                 and sign in there",
            ))
        }
    }
}
