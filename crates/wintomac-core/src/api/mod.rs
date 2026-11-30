//! The IPC contract (ARCHITECTURE §16.3): [`CoreApi`], every DTO and [`CONTRACT_VERSION`].
//!
//! Owner: Core (WP-0.3). This root is pre-declared in M0 and no work package edits it: each
//! domain owns its `api/<domain>.rs` (owner named at the top of each file), and a new method or a
//! changed signature here is a contract change through `docs/design/contract-changes.md`.
//!
//! Rules (ARCHITECTURE §3.3 "IPC typing", CLAUDE.md):
//! - every method is `async` and returns `Result<T, CoreError>`; the Tauri layer turns the error
//!   into [`IpcError`] and is otherwise a one-line call;
//! - outputs derive `Serialize` only, inputs `Deserialize` only, both `camelCase`; ids and units
//!   are the `wtm_model` types (strings and numbers in TypeScript; no `u64`/`f64`);
//! - paths never leave the core except as [`PathRef`] (paths the user picked come in as strings);
//! - "CLI only" types and methods serve `wintomac-cli` and do not cross IPC: they carry no serde
//!   derives and are not exported to `bindings.ts`.

mod artifacts;
mod catalog;
mod common;
mod compat;
mod controllers;
mod d3dmetal;
mod diag;
mod export;
mod jobs;
mod learned;
mod library;
mod linux;
mod prefix;
mod sessions;
mod steam;
mod storage;
mod system;
mod uninstall;
mod update;

pub use artifacts::*;
pub use common::*;
pub use compat::*;
pub use controllers::*;
pub use d3dmetal::*;
pub use diag::*;
pub use export::*;
pub use jobs::*;
pub use learned::*;
pub use library::*;
pub use linux::*;
pub use prefix::*;
pub use sessions::*;
pub use steam::*;
pub use storage::*;
pub use system::*;
pub use uninstall::*;
pub use update::*;

use std::sync::Arc;
use wtm_model::{ArtKind, ArtifactId, CoreError, EventSink, GameId, JobId, SessionId, async_trait};

/// The IPC contract version. The UI checks it in `app_info()`; any breaking DTO or signature
/// change bumps it (and is logged in `docs/design/contract-changes.md`). 2: M4.5's WP-4.5.1 and
/// WP-4.5.2 (contract-changes "M4.5: WP-4.5.1" and "M4.5: WP-4.5.2"); each bumped 1 -> 2 for
/// changes no release has shipped, so the one bump covers both. 3: WP-4.5.8 removed the
/// self-move (`app_move_to_applications`, `AppMoved`, `DragReasonView`, the `moveToApplications`
/// prompt kind and `dragInFinder`'s `reason`; contract-changes "M4.5: WP-4.5.8").
pub const CONTRACT_VERSION: u32 = 3;

/// The core facade. `Core` is the product; `FakeCore` is scripted. The app and the CLI use
/// nothing else of the core.
///
/// Job-starting methods return a [`JobIdDto`] at once; progress arrives as `JobEvent`s and the
/// CLI waits with [`CoreApi::job_wait`]. Session-starting methods return a [`SessionIdDto`]; the
/// CLI waits with [`CoreApi::session_wait`].
///
/// M4 Wave 0 (contracts D1–D13) added eight IPC commands: `open_known_page`,
/// `game_overrides_get`, `session_frames`, `game_open_external`, `anticheat_hint`,
/// `game_share_result`, `controllers_set_raw_hid` and `canary_reports`. On `Core`, each one a work
/// package fills fails `not_implemented` naming it (exit 3 in the CLI); `FakeCore` answers with
/// the frozen shape.
#[async_trait]
pub trait CoreApi: Send + Sync + 'static {
    // ---- system -------------------------------------------------------------------------

    /// Registers the UI's event channel (a re-subscribe replaces the previous one) and returns
    /// the snapshot to reduce later events onto.
    async fn subscribe(&self, sink: Arc<dyn EventSink>) -> Result<Snapshot, CoreError>;
    /// [`CoreApi::subscribe`] for a client that reduces nothing (the CLI's progress and QR
    /// printers): the same registration and start-up work, but no snapshot is built, so a
    /// command pays no session or Steam status read for it (fix/m3-ui-events review).
    async fn listen(&self, sink: Arc<dyn EventSink>) -> Result<(), CoreError> {
        self.subscribe(sink).await.map(drop)
    }
    async fn app_info(&self) -> Result<AppInfo, CoreError>;
    /// IPC `doctor()` passes `DoctorOptions::default()`.
    async fn doctor(&self, o: DoctorOptions) -> Result<DoctorReport, CoreError>;
    async fn settings_get(&self) -> Result<Settings, CoreError>;
    async fn settings_set(&self, p: SettingsPatch) -> Result<Settings, CoreError>;
    /// Shows the location in Finder.
    async fn reveal(&self, p: PathRef) -> Result<(), CoreError>;
    /// Opens one of a closed set of fixed web pages in the default browser (M4 contracts C13,
    /// D12): the app names the page, never a URL.
    async fn open_known_page(&self, page: KnownPage) -> Result<(), CoreError>;
    /// "Install Rosetta" (CCR-1.9-2; WP-4.5.2, G5): opens the app bundle's x86_64-only helper
    /// (`Contents/Helpers/jmac-rosetta.app`) through LaunchServices, so that macOS offers its
    /// own Rosetta install and licence, which the user accepts. It never installs Rosetta itself
    /// and never agrees to Apple's licence; the UI checks again when the app is active again.
    /// `NotFound` when this copy carries no helper (a dev build).
    async fn rosetta_install(&self) -> Result<(), CoreError>;
    /// "Use jmac in Terminal" (WP-4.5.2, G11): the `$DATA/bin/jmac` command and the
    /// `~/.local/bin/jmac` link. Reads only.
    async fn cli_link_status(&self) -> Result<CliLinkView, CoreError>;
    /// Creates `~/.local/bin/jmac` (and `~/.local/bin`), a link to `$DATA/bin/jmac`;
    /// never replaces anything else there (`Conflict`). Then answers as `cli_link_status`.
    async fn cli_link_install(&self) -> Result<CliLinkView, CoreError>;

    // ---- engines ------------------------------------------------------------------------

    async fn artifacts_list(&self) -> Result<Vec<ArtifactView>, CoreError>;
    /// `refetch`: download again even if the archive is kept (CLI `--refetch`).
    async fn artifact_install(&self, id: ArtifactId, refetch: bool) -> Result<JobIdDto, CoreError>;
    /// "Install the game engine" (§8.3, §16.2; CCR-1.9-1): one resumable `JobKind::Onboard` job
    /// whose steps are the artifacts of `Catalog::onboarding_set()`, then the template and its
    /// canaries, failing with `InstallArtifact`'s `ErrorKind`s. Additive (`CONTRACT_VERSION`
    /// unchanged). The job body is WP-3.6's (`services::artifacts::onboard`); the IPC command is
    /// UI's.
    async fn onboard(&self) -> Result<JobIdDto, CoreError>;
    async fn artifact_verify(&self, id: ArtifactId) -> Result<JobIdDto, CoreError>;
    /// CLI `artifacts verify --all`.
    async fn artifacts_verify_all(&self) -> Result<JobIdDto, CoreError>;
    /// CLI `artifacts import-local <dir>`: adopt archives by sha256 (§8.1).
    async fn artifacts_import_local(&self, dir: String) -> Result<JobIdDto, CoreError>;
    async fn artifact_uninstall_preview(
        &self,
        id: ArtifactId,
    ) -> Result<UninstallPreview, CoreError>;
    async fn artifact_uninstall(&self, id: ArtifactId) -> Result<JobIdDto, CoreError>;
    async fn experimental_set(&self, enabled: bool) -> Result<(), CoreError>;
    async fn d3dmetal_detect(&self) -> Result<Option<DmgCandidate>, CoreError>;
    async fn d3dmetal_import(&self, dmg: String) -> Result<JobIdDto, CoreError>;
    /// CLI `d3dmetal status`.
    async fn d3dmetal_status(&self) -> Result<D3dMetalStatus, CoreError>;
    /// CLI `template build <runtime-id> [--rebuild]`.
    async fn template_build(
        &self,
        runtime: ArtifactId,
        rebuild: bool,
    ) -> Result<JobIdDto, CoreError>;

    // ---- prefixes -----------------------------------------------------------------------

    /// CLI `prefix create`.
    async fn prefix_create(&self, r: PrefixCreateRequest) -> Result<JobIdDto, CoreError>;
    /// CLI `prefix list`.
    async fn prefixes_list(&self) -> Result<Vec<PrefixView>, CoreError>;
    /// CLI `prefix snapshot <id>`.
    async fn prefix_snapshot(&self, t: PrefixTarget) -> Result<JobIdDto, CoreError>;
    async fn snapshots_list(&self, t: PrefixTarget) -> Result<Vec<SnapshotView>, CoreError>;
    async fn prefix_rollback(
        &self,
        t: PrefixTarget,
        snapshot: String,
    ) -> Result<JobIdDto, CoreError>;
    async fn prefix_reset(&self, t: PrefixTarget, keep_saves: bool) -> Result<JobIdDto, CoreError>;
    /// CLI `prefix delete <id> [--keep-saves]`.
    async fn prefix_delete(&self, t: PrefixTarget, keep_saves: bool)
    -> Result<JobIdDto, CoreError>;

    // ---- library and play ---------------------------------------------------------------

    async fn games_list(&self, q: GameQuery) -> Result<GamePage, CoreError>;
    async fn game_get(&self, id: GameId) -> Result<GameDetail, CoreError>;
    /// The cached picture of `game`, if there is one. Rust only, not an IPC command: for the
    /// app's `wtm://art` handler.
    async fn art_file(&self, game: GameId, kind: ArtKind) -> Result<Option<ArtFile>, CoreError>;
    async fn game_add_local(&self, r: AddLocalGame) -> Result<GameSummary, CoreError>;
    /// Runs an installer the user picked in a new prefix and adds what it installs
    /// (`JobResult::GameInstalled`; WP-4.7). Rust only in this shape (M4 contracts E7): the Tauri
    /// command `game_run_installer(path)` passes `InstallerOptions::default()`.
    async fn game_run_installer(
        &self,
        path: String,
        o: InstallerOptions,
    ) -> Result<JobIdDto, CoreError>;
    /// CLI `game scan <id>`.
    async fn game_scan(&self, id: GameId) -> Result<JobIdDto, CoreError>;
    async fn game_explain(&self, id: GameId) -> Result<EffectiveConfigView, CoreError>;
    async fn game_overrides_set(
        &self,
        id: GameId,
        o: UserOverridesDto,
    ) -> Result<EffectiveConfigView, CoreError>;
    /// The stored user layer of a game (M4 contracts D1), every field `None` when nothing is
    /// stored, so the UI can send the whole DTO back to `game_overrides_set`. `NotFound` for a
    /// game that is not in the library.
    async fn game_overrides_get(&self, id: GameId) -> Result<UserOverridesView, CoreError>;
    async fn game_reset_learned(&self, id: GameId) -> Result<(), CoreError>;
    /// Speculative warm: start the game's prefix host so the next Play is fast (§11.5).
    async fn game_warm(&self, id: GameId) -> Result<(), CoreError>;
    async fn game_remove(&self, id: GameId, delete_files: bool) -> Result<JobIdDto, CoreError>;
    /// CLI `plan`.
    async fn plan(&self, r: PlanRequest) -> Result<PlanView, CoreError>;
    async fn game_play(&self, id: GameId, o: PlayOptions) -> Result<SessionIdDto, CoreError>;
    /// CLI `run`.
    async fn run(&self, r: RunRequest) -> Result<SessionIdDto, CoreError>;
    /// CLI: waits for the session's outcome (`run` and after `sessions stop`).
    async fn session_wait(&self, id: SessionId) -> Result<RunReport, CoreError>;
    async fn sessions_list(&self) -> Result<Vec<SessionView>, CoreError>;
    /// A session's frame times for the chart, downsampled from its `hud.csv` to at most
    /// `max_points` points (M4 contracts D9; WP-4.2). `max_points = 0` is `InvalidInput`;
    /// `NotFound` for an unknown session.
    async fn session_frames(
        &self,
        session: SessionId,
        max_points: u32,
    ) -> Result<FrameSeries, CoreError>;
    async fn session_stop(&self, id: SessionId, mode: StopModeDto) -> Result<(), CoreError>;
    /// Streams the session's log (a 2,000-line ring) to `sink` until the session ends.
    async fn session_log_tail(
        &self,
        id: SessionId,
        sink: Arc<dyn LogSink>,
    ) -> Result<(), CoreError>;

    // ---- steam --------------------------------------------------------------------------

    async fn steam_signin_begin(&self) -> Result<QrChallengeDto, CoreError>;
    async fn steam_signin_cancel(&self) -> Result<(), CoreError>;
    /// CLI `steam signin [--timeout S]`: begins a QR session, prints it, waits for the scan.
    async fn steam_signin_wait(&self, timeout_s: Option<u32>) -> Result<SteamStatus, CoreError>;
    /// CLI `steam qr-probe`.
    async fn steam_qr_probe(&self) -> Result<QrProbe, CoreError>;
    async fn steam_signout(&self, delete_client_prefix: bool) -> Result<(), CoreError>;
    async fn steam_status(&self) -> Result<SteamStatus, CoreError>;
    /// CLI `steam library [--filter]`.
    async fn steam_library(&self, q: SteamLibraryQuery) -> Result<SteamLibraryView, CoreError>;
    async fn steam_library_refresh(&self) -> Result<JobIdDto, CoreError>;
    async fn steam_install(&self, appid: u32, o: InstallOptions) -> Result<JobIdDto, CoreError>;
    async fn steam_uninstall(&self, appid: u32, delete_files: bool) -> Result<JobIdDto, CoreError>;
    /// Removes only the extra copy of `appid` in the library folder `folder` (decision 28: a copy
    /// that does not play; the game page's "Delete that copy…"). CLI `steam uninstall <appid>
    /// --library <id> [--delete-files]`. Job `SteamUninstall`.
    async fn steam_uninstall_copy(
        &self,
        appid: u32,
        folder: String,
        delete_files: bool,
    ) -> Result<JobIdDto, CoreError>;
    async fn steam_verify(&self, appid: u32) -> Result<JobIdDto, CoreError>;
    async fn steam_adopt(&self, path: String) -> Result<JobIdDto, CoreError>;
    /// Hands a Mac-native or Linux-only library title to the Mac app that plays it (M4 contracts
    /// D7; WP-4.6): Valve's Steam or steamac, or the handler's download page when it is missing.
    /// CLI `steam open <appid>` (E6). `Unsupported` for a title that runs in Wine.
    async fn game_open_external(&self, id: GameId) -> Result<HandOffView, CoreError>;
    /// CLI `steam scan <appid> [--manifest-only]`.
    async fn steam_scan(&self, appid: u32, manifest_only: bool) -> Result<ScanView, CoreError>;
    async fn steam_client_show(&self) -> Result<(), CoreError>;
    async fn steam_client_stop(&self) -> Result<(), CoreError>;
    async fn steam_client_repair(&self, rebuild: bool) -> Result<JobIdDto, CoreError>;
    /// CLI `steam client provision|start|show|stop|status|repair|rebuild`.
    async fn steam_client(
        &self,
        action: SteamClientAction,
        o: SteamClientOptions,
    ) -> Result<SteamClientView, CoreError>;
    async fn library_folders_list(&self) -> Result<Vec<LibraryFolderView>, CoreError>;
    async fn library_folder_add(&self, path: String) -> Result<LibraryFolderView, CoreError>;
    async fn library_folder_remove(&self, id: String) -> Result<(), CoreError>;

    // ---- storage and app lifecycle ------------------------------------------------------

    async fn storage_report(&self) -> Result<StorageReport, CoreError>;
    async fn storage_purge(&self, p: PurgeSpecDto) -> Result<JobIdDto, CoreError>;
    async fn update_check(&self) -> Result<Option<ReleaseInfoDto>, CoreError>;
    /// The daily check of a running app (§24): nothing when Settings switched it off or no
    /// release location is set, at most one request per day, and an `UpdateAvailable` notice
    /// while a newer release exists. Rust only, not an IPC command: the app's `subscribe` starts
    /// it, so the notice has a subscriber. A failure (offline) is only logged.
    async fn update_check_daily(&self) -> Result<(), CoreError>;
    /// Where the running app is and what to show at start (§24 "Translocation").
    async fn app_location(&self) -> Result<AppLocation, CoreError>;
    async fn uninstall_preview(
        &self,
        o: UninstallOptionsDto,
    ) -> Result<UninstallPreview, CoreError>;
    async fn uninstall(&self, o: UninstallOptionsDto) -> Result<JobIdDto, CoreError>;

    // ---- compat, export, controllers, diagnostics ---------------------------------------

    async fn protondb_hint(&self, appid: u32) -> Result<Option<ProtonDbHint>, CoreError>;
    /// The anti-cheat hint of a Steam title (M4 contracts D4; WP-4.3); `None` without a
    /// side-car.
    async fn anticheat_hint(&self, appid: u32) -> Result<Option<AnticheatHintDto>, CoreError>;
    /// "Share this result": the recipe snippet for a run the user rated (M4 contracts D4; WP-4.3).
    /// CLI `recipe share <game> --rating <r>` (E10).
    async fn game_share_result(
        &self,
        id: GameId,
        run: ShareRunDto,
    ) -> Result<ShareSnippetDto, CoreError>;
    /// CLI `recipe lint [path]` (`None` = the bundled recipes).
    async fn recipe_lint(&self, path: Option<String>) -> Result<RecipeLintReport, CoreError>;
    /// CLI `recipe explain <game-id>`.
    async fn recipe_explain(&self, id: GameId) -> Result<RecipeExplainView, CoreError>;
    async fn export_preview(
        &self,
        id: GameId,
        r: ExportRequestDto,
    ) -> Result<ExportPreview, CoreError>;
    async fn export_create(&self, id: GameId, r: ExportRequestDto) -> Result<JobIdDto, CoreError>;
    async fn exports_list(&self) -> Result<Vec<ExportView>, CoreError>;
    /// Re-export a stale export (`bundle_id`).
    async fn export_repair(&self, bundle_id: String) -> Result<JobIdDto, CoreError>;
    /// CLI `export-prepare --game <id> --emit <path>` (internal, used by linked stubs).
    async fn export_prepare(
        &self,
        game: GameId,
        emit: String,
    ) -> Result<ExportPrepareReport, CoreError>;
    async fn controllers_list(&self) -> Result<Vec<Pad>, CoreError>;
    async fn controllers_test(&self, sink: Arc<dyn InputSink>) -> Result<SessionIdDto, CoreError>;
    /// Sets a pad's raw HID knob (`None`: Wine's choice) and returns the new list (M4 contracts
    /// D5; WP-4.5). CLI `controllers raw-hid <pad> on|off|auto` (E3). `NotFound` for an unknown
    /// pad.
    async fn controllers_set_raw_hid(
        &self,
        pad: String,
        raw_hid: Option<bool>,
    ) -> Result<Vec<Pad>, CoreError>;
    async fn canaries_run(&self, s: CanaryScopeDto) -> Result<JobIdDto, CoreError>;
    async fn diag_bundle(&self, s: DiagScopeDto) -> Result<JobIdDto, CoreError>;
    /// `text` with what a diagnostics bundle redacts replaced (the home folder as `~`, account
    /// and host names, Steam ids, tokens; `wtm_diag::redact`): the app's Copy Diagnostics runs
    /// its text through it before the clipboard (contract-changes "M4.5: polish" item 2). App
    /// only (no CLI command); nothing is written.
    async fn diag_redact(&self, text: String) -> Result<String, CoreError>;
    /// The last run of each canary case on this macOS build and artifact set (M4 contracts D10;
    /// WP-4.4): the `/diagnostics` matrix.
    async fn canary_reports(&self) -> Result<Vec<CanaryRowView>, CoreError>;
    /// CLI `bench run`.
    async fn bench_run(&self, r: BenchRequest) -> Result<JobIdDto, CoreError>;
    /// CLI `bench compare <baseline>`.
    async fn bench_compare(&self, baseline: String) -> Result<BenchComparison, CoreError>;
    /// CLI `replay <plan.json>`.
    async fn replay(&self, plan: String) -> Result<ReplayReport, CoreError>;

    // ---- jobs ---------------------------------------------------------------------------

    async fn job_cancel(&self, id: JobId) -> Result<(), CoreError>;
    /// Stops a download keeping what it fetched: `Interrupted { error: None }`, and `job_resume`
    /// continues it. `Unsupported` for a job that isn't one (`jobs::pausable`).
    async fn job_pause(&self, id: JobId) -> Result<(), CoreError>;
    async fn job_resume(&self, id: JobId) -> Result<(), CoreError>;
    /// CLI: waits for a job; its typed result on success, its error otherwise.
    async fn job_wait(&self, id: JobId) -> Result<JobDone, CoreError>;
}
