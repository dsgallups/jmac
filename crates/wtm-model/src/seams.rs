//! The seam traits (ARCHITECTURE §4 `seams.rs`, §23). Each has a fake in `wtm-testkit` from M0,
//! and real and fake implementations run the same contract suite (WP-0.4).
//!
//! Traits used as `dyn` are `#[async_trait]` and `Send + Sync`, so the core can hold them as
//! `Arc<dyn …>` across tokio tasks.

use crate::catalog::{Catalog, CatalogBlob};
use crate::{
    AuthPoll, Bytes, CoreError, DepotRequest, DepotResult, DownloaderCaps, EventSink,
    InstalledPrefix, InstalledRuntime, JobCx, LaunchPlan, Linger, LinuxLaunch, LinuxRunnerStatus,
    OwnedApp, PrefixHandle, PrefixId, PrefixOp, ProcRef, ProcessSpec, QrChallenge,
    RecoveredSessions, ReleaseChannel, ReleaseInfo, RuntimeSpec, Secret, SecretKey,
    ServerDisplayState, SessionIo, SpaceShortfall, StartedProcess, SteamAccountRef,
    SteamClientState, StopMode, StopTarget, ToolOutput, UnixPath, WineTool,
};
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;

/// Offers and provisions runtimes (one implementation per lane family; the self-built lane drops
/// in here, §23).
#[async_trait]
pub trait RuntimeProvider: Send + Sync {
    /// The runtimes this provider can install from the catalog, on this Mac.
    fn offers(&self, catalog: &Catalog) -> Vec<RuntimeSpec>;
    async fn provision(
        &self,
        spec: &RuntimeSpec,
        cx: &JobCx,
    ) -> Result<InstalledRuntime, CoreError>;
}

/// Bounded tool runs in a prefix. testkit's `DirectWineExec` implements just this before the
/// supervisor lands.
#[async_trait]
pub trait WineExec: Send + Sync {
    /// Runs `tool` with the handle's environment; kills it at `deadline` and reports
    /// `timed_out = true` (a hang is a failure, never a wait).
    async fn run_tool(
        &self,
        prefix: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
    ) -> Result<ToolOutput, CoreError>;
}

/// The supervisor's `PrefixHost`s behind a model trait (§7.2). `wtm-steam` starts and keeps the
/// Steam client with `spawn()`; `wtm-prefix` and core services run tools through it. Neither
/// depends on `wtm-supervisor`; the core injects the implementation.
#[async_trait]
pub trait PrefixProcesses: WineExec {
    /// Makes `prefix` known to the host, bound to `runtime`, and returns its handle; nothing
    /// starts. The other methods answer `NotFound` for a prefix the host does not know. It takes
    /// the prefix as built so far, so `BuildTemplate` (§9.1) can run `wineboot -i` in a scratch
    /// prefix before its commit marker (`wintomac-prefix.toml`) is written, and `wtm-prefix`
    /// can create prefixes against `dyn PrefixProcesses` alone. Attaching a prefix again returns
    /// an equal handle; a runtime the prefix is not bound to is `InvalidInput` (`PrefixEnv::new`).
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError>;
    /// Starts (or reuses) the prefix's wineserver with `-f -p<linger>` and returns its handle.
    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<PrefixHandle, CoreError>;
    /// Starts a long-lived process and waits for its ready probe (bounded by `ready_deadline`).
    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError>;
    /// Applies registry ops with `wine reg import` while the server is up (`OnlineRegExe`, §9.3).
    async fn reg_import(&self, prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError>;
    async fn stop(
        &self,
        prefix: &PrefixId,
        target: StopTarget,
        mode: StopMode,
    ) -> Result<(), CoreError>;
    /// The live wineserver serving `prefix` (pid and start time), whoever started it; nothing
    /// starts. A liveness query, so a prefix the host does not know has none (`Ok(None)`), and
    /// so does a host that tracks no server (the default).
    async fn server(&self, _prefix: &PrefixId) -> Result<Option<ProcRef>, CoreError> {
        Ok(None)
    }
    /// The live wineserver serving `prefix` and whether the macOS displays changed under it in a
    /// way a live server does not follow (ARCHITECTURE §7.2 "Displays"), measured from the
    /// displays read before the server started, or at its first sighting for a server nobody
    /// recorded. Starts and stops nothing: the caller decides what a `Changed` server means. The
    /// default is for hosts that keep no display state.
    async fn server_displays(&self, _prefix: &PrefixId) -> Result<ServerDisplayState, CoreError> {
        Ok(ServerDisplayState::NoServer)
    }
    /// For a process about to end (the app's quit, the end of a CLI `run`): gives back at once
    /// what the host keeps only while Wine processes of its own run (the dev Wine lock, §7.2),
    /// if none runs any more, instead of after the host's idle grace. A process that ends without
    /// dropping the host (AppKit ends the app with `exit`) would otherwise leave it held by a dead
    /// owner. Starts and stops nothing. The default is for hosts that keep nothing.
    async fn release_idle(&self) {}
}

/// Starts a planned launch with its launch model (DirectShim, SpawnEmbedded, …).
#[async_trait]
pub trait LaunchModelDriver: Send + Sync {
    async fn start(&self, plan: &LaunchPlan, io: &SessionIo) -> Result<StartedProcess, CoreError>;

    /// The `max_gui_sessions` of Settings (§7.5 "Concurrency"), which can change while the core
    /// runs: the composer passes it at each Play, and a driver that limits GUI sessions holds
    /// the next `start`s to it. The default is for drivers without a limit.
    fn set_max_gui_sessions(&self, _limit: u8) {}

    /// Where the events of sessions no `SessionIo` started go: the ones [`Self::recover`] (or a
    /// later re-adoption) takes over from a process that died. The core passes its event bus once,
    /// when it is built, so the UI hears a re-adopted session stop, end or change state like any
    /// other. The default is for drivers that re-adopt nothing.
    fn set_events(&self, _sink: Arc<dyn EventSink>) {}

    /// Re-adopts the journal's live sessions whose owner process died (§7.6 "wintomac crash
    /// mid-session"): a leader that still runs (pid and start time match) is watched again, the
    /// rest are closed as `Orphaned` and swept. The core calls it once at start (WP-1.10). The
    /// default is for drivers without a journal: nothing to recover.
    async fn recover(&self) -> Result<RecoveredSessions, CoreError> {
        Ok(RecoveredSessions::default())
    }
}

/// QR sign-in and access tokens (§12.2 step 2). Never a password.
#[async_trait]
pub trait SteamAuth: Send + Sync {
    async fn begin_qr(&self) -> Result<QrChallenge, CoreError>;
    async fn poll(&self, challenge: &QrChallenge) -> Result<AuthPoll, CoreError>;
    /// The short-lived access token an approval left in this process, kept in memory only. Never
    /// minted from the refresh token; without one, `Unsupported`, which asks nothing of the user.
    async fn access_token(&self, account: &SteamAccountRef) -> Result<Secret<String>, CoreError>;
}

/// The owned-games list (Web API, then CM, then installed-only).
#[async_trait]
pub trait LibraryProvider: Send + Sync {
    async fn owned(&self, account: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError>;
}

/// A Steam depot downloader (steamroom, DepotDownloader, the Windows client).
#[async_trait]
pub trait SteamDownloader: Send + Sync {
    fn caps(&self) -> DownloaderCaps;
    async fn install(&self, request: &DepotRequest, cx: &JobCx) -> Result<DepotResult, CoreError>;
}

/// The Windows Steam client in the Steam prefix (§12.2 steps 9–12).
#[async_trait]
pub trait SteamClientHost: Send + Sync {
    async fn state(&self) -> SteamClientState;
    /// Starts the client with `-silent` and waits for `ActiveUser != 0`; with `show_login` it
    /// shows Valve's window for the user's one login (never automated).
    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError>;
}

/// Secret storage (§23): the Keychain in-process, or through `wtm-keyhelper` (dev builds).
pub trait SecretStore: Send + Sync {
    fn put(&self, key: &SecretKey, value: &Secret<String>) -> Result<(), CoreError>;
    fn get(&self, key: &SecretKey) -> Result<Option<Secret<String>>, CoreError>;
    fn delete(&self, key: &SecretKey) -> Result<(), CoreError>;
}

/// Where the catalog comes from: compiled in (v1), remote and signed (M6).
#[async_trait]
pub trait CatalogSource: Send + Sync {
    async fn latest(&self) -> Result<CatalogBlob, CoreError>;
}

/// The update check (§24). `None` = no newer release (or no release location configured).
#[async_trait]
pub trait UpdateSource: Send + Sync {
    async fn latest(&self, channel: ReleaseChannel) -> Result<Option<ReleaseInfo>, CoreError>;
}

/// Linux-only games (§13).
#[async_trait]
pub trait LinuxRunner: Send + Sync {
    fn availability(&self) -> LinuxRunnerStatus;
    async fn launch(&self, request: &LinuxLaunch) -> Result<StartedProcess, CoreError>;
}

/// The space preflight on a target volume (§5 "Storage", M4 contracts A10): a writing job asks it
/// before it writes `estimate` bytes under `path` (a Steam install on its library folder's
/// volume, a clone, an installer's target). The store implements it (WP-4.10) and the core puts
/// it in `JobCx::space`; `Err` carries both numbers for `CoreError::no_space`.
#[async_trait]
pub trait SpaceCheck: Send + Sync {
    async fn preflight_at(&self, path: &UnixPath, estimate: Bytes) -> Result<(), SpaceShortfall>;
}
