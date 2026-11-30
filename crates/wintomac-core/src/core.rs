//! `Core`: the product implementation of `CoreApi`. Every method delegates to
//! `services::<domain>`, so a work package fills its service without touching this file.
//!
//! Owner: Core (WP-0.3).
//!
//! The composition root also wires two M4 seams (contracts C7, C9): every job's space check is the
//! store's preflight (`services::jobs::StoreSpace`), and a session that starts or ends calls
//! `storage::sessions_changed` (WP-4.10's "pause downloads while playing"), from one bus
//! subscriber ([`SessionsHook`]); a start that fails sends no end event, so
//! `sessions::start_spawn_with` calls it then (R10).

use crate::api::*;
use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::services::system::StartupReport;
use crate::services::{self, Services};
use crate::wiring::{CoreConfig, DataRoot};
use std::sync::{Arc, Weak};
use wtm_model::{
    ArtKind, ArtifactId, CancellationToken, CoreError, CoreEvent, EventSink, GameId, JobId,
    SessionEvent, SessionId, SessionState, async_trait,
};

/// The product core.
pub struct Core {
    s: Arc<Services>,
    idle: CancellationToken,
}

/// Whether `e` is a session starting or ending (the [`SessionsHook`]'s edges).
fn session_edge(e: &CoreEvent) -> bool {
    matches!(
        e,
        CoreEvent::Session(
            SessionEvent::State {
                state: SessionState::Starting,
                ..
            } | SessionEvent::Exited { .. }
        )
    )
}

/// The bus's call site of `storage::sessions_changed` (M4 contracts C9): on each session edge it
/// counts the live GUI sessions (the journal, across processes) and tells the storage service.
/// The other one is a failed start's end edge, which no event carries
/// (`sessions::start_spawn_with`, R10). It holds the services weakly, so the bus never keeps the
/// core alive.
struct SessionsHook(Weak<Services>);

impl EventSink for SessionsHook {
    fn emit(&self, e: CoreEvent) {
        if !session_edge(&e) {
            return;
        }
        let (Some(s), Ok(rt)) = (self.0.upgrade(), tokio::runtime::Handle::try_current()) else {
            return;
        };
        rt.spawn(async move {
            let j = services::sessions::journal(&s);
            let running = tokio::task::spawn_blocking(move || {
                services::sessions::live_gui_sessions(&j).len()
            })
            .await
            .unwrap_or(0);
            services::storage::sessions_changed(&s, running).await;
        });
    }
}

impl Core {
    /// Builds the core. Creates nothing on disk; services create what they need when they write.
    pub fn new(config: CoreConfig) -> Core {
        let bus = EventBus::new();
        // Sessions the driver takes over from a process that died (§7.6) report to the same bus
        // as the ones this core starts, so the UI sees them end.
        if let Some(driver) = &config.seams.launch_driver {
            driver.set_events(bus.clone());
        }
        let paths = services::artifacts::paths_of(&config.root);
        let journal = services::jobs::StoreJournal::new(paths.clone());
        let jobs = JobManager::journaled(bus.clone(), Arc::new(journal));
        jobs.set_space(Arc::new(services::jobs::StoreSpace::new(paths)));
        let s = Arc::new(Services {
            jobs,
            bus,
            root: config.root,
            seams: config.seams,
        });
        s.bus.add(Arc::new(SessionsHook(Arc::downgrade(&s))));
        Core {
            s,
            idle: CancellationToken::new(),
        }
    }

    pub fn from_env() -> Result<Core, CoreError> {
        Ok(Core::new(CoreConfig::from_env()?))
    }

    /// The start-up recovery (§5 rule 3, §7.6), once per process: the store's startup cleanup
    /// when the root has a store, and the re-adoption of journaled sessions whose owner died
    /// (a live leader is watched again, the rest close as `orphaned`). The CLI calls it before
    /// each command; the app's first `subscribe` runs it. It never fails (problems are in the
    /// report and the log) and touches nothing on a root without a store or a journal.
    pub async fn start(&self) -> StartupReport {
        services::system::startup(&self.s).await
    }

    /// The Windows Steam client's idle stop (§12.2 step 12, T10): runs until
    /// [`Core::stop_steam_idle_stop`]. The app runs it for its life; a CLI process is too
    /// short-lived, which is why it is not part of [`Core::start`].
    pub async fn steam_idle_stop(&self) {
        services::steam::manage::idle_stop(&self.s, self.idle.clone()).await;
    }

    /// Creates or refreshes `$DATA/bin/jmac`, a link to this binary, which is the CLI under
    /// that name (ARCHITECTURE §24; WP-4.5.2, G11). The app runs it at every start (not a CLI
    /// process, whose binary may be anything). A failure is only logged: the app works without it.
    pub async fn refresh_cli_link(&self) {
        match services::system::refresh_cli_link(&self.s).await {
            Ok(done) => tracing::info!(?done, "the CLI link"),
            Err(e) => tracing::warn!(error = %e, "could not refresh the CLI link"),
        }
    }

    /// Ends [`Core::steam_idle_stop`] (the app's shutdown).
    pub fn stop_steam_idle_stop(&self) {
        self.idle.cancel();
    }

    /// Whether the Windows Steam client runs now: a CLI `run` that finds it up leaves it up.
    pub async fn steam_client_running(&self) -> bool {
        services::steam::manage::client_running(&self.s).await
    }

    /// Stops a Windows Steam client nothing uses: no live session in the Steam prefix and no
    /// launch on its way there. The last act of the app and of a CLI `run` that started it,
    /// because nothing else stops it once they are gone (§12.2 step 12, T10). A failure is only
    /// logged: the process is ending, and the next start finds the client.
    pub async fn stop_idle_steam_client(&self) {
        if let Err(e) = services::steam::manage::stop_idle_client(&self.s).await {
            tracing::warn!(error = %e, "could not stop the idle Steam client");
        }
    }

    pub fn root(&self) -> &DataRoot {
        &self.s.root
    }

    /// WP-4.3's winetricks stage for the real-Wine harness only (kickoff Q5,
    /// `wtm-it` `compat_winetricks_vcrun2010_scratch`; contract-changes "M4: WP-4.3" §7 Core 3),
    /// never a product command: runs `verbs` in the existing prefix `prefix` exactly as a launch's
    /// prefix step does (the prefix lock, the hives' check, the supervisor's attach, the stage, the
    /// verbs that ran recorded in its `AppliedState.winetricks`), but with `catalog` in place of
    /// the compiled one, so the harness can mark the verb it settles as macOS-tested in memory.
    /// Returns the verbs that ran.
    #[doc(hidden)]
    pub async fn winetricks_with_catalog(
        &self,
        catalog: &wtm_model::catalog::Catalog,
        prefix: &wtm_model::PrefixId,
        verbs: &[String],
    ) -> Result<std::collections::BTreeSet<String>, CoreError> {
        services::prefix::winetricks_in(&self.s, catalog, prefix, verbs).await
    }

    /// The event bus, for in-process subscribers (the CLI's progress printer).
    pub fn bus(&self) -> &Arc<EventBus> {
        &self.s.bus
    }
}

#[async_trait]
impl CoreApi for Core {
    async fn subscribe(&self, sink: Arc<dyn EventSink>) -> Result<Snapshot, CoreError> {
        services::system::subscribe(&self.s, sink).await
    }
    async fn listen(&self, sink: Arc<dyn EventSink>) -> Result<(), CoreError> {
        services::system::listen(&self.s, sink).await;
        Ok(())
    }
    async fn app_info(&self) -> Result<AppInfo, CoreError> {
        services::system::app_info(&self.s).await
    }
    async fn doctor(&self, o: DoctorOptions) -> Result<DoctorReport, CoreError> {
        services::diag::doctor(&self.s, o).await
    }
    async fn settings_get(&self) -> Result<Settings, CoreError> {
        services::system::settings_get(&self.s).await
    }
    async fn settings_set(&self, p: SettingsPatch) -> Result<Settings, CoreError> {
        services::system::settings_set(&self.s, p).await
    }
    async fn reveal(&self, p: PathRef) -> Result<(), CoreError> {
        services::system::reveal(&self.s, p).await
    }
    async fn open_known_page(&self, page: KnownPage) -> Result<(), CoreError> {
        services::system::open_known_page(&self.s, page).await
    }
    async fn rosetta_install(&self) -> Result<(), CoreError> {
        services::system::rosetta_install(&self.s).await
    }
    async fn cli_link_status(&self) -> Result<CliLinkView, CoreError> {
        services::system::cli_link_status(&self.s).await
    }
    async fn cli_link_install(&self) -> Result<CliLinkView, CoreError> {
        services::system::cli_link_install(&self.s).await
    }

    async fn artifacts_list(&self) -> Result<Vec<ArtifactView>, CoreError> {
        services::artifacts::artifacts_list(&self.s).await
    }
    async fn artifact_install(&self, id: ArtifactId, refetch: bool) -> Result<JobIdDto, CoreError> {
        services::artifacts::artifact_install(&self.s, id, refetch).await
    }
    async fn onboard(&self) -> Result<JobIdDto, CoreError> {
        services::artifacts::onboard(&self.s).await
    }
    async fn artifact_verify(&self, id: ArtifactId) -> Result<JobIdDto, CoreError> {
        services::artifacts::artifact_verify(&self.s, id).await
    }
    async fn artifacts_verify_all(&self) -> Result<JobIdDto, CoreError> {
        services::artifacts::artifacts_verify_all(&self.s).await
    }
    async fn artifacts_import_local(&self, dir: String) -> Result<JobIdDto, CoreError> {
        services::artifacts::artifacts_import_local(&self.s, dir).await
    }
    async fn artifact_uninstall_preview(
        &self,
        id: ArtifactId,
    ) -> Result<UninstallPreview, CoreError> {
        services::artifacts::artifact_uninstall_preview(&self.s, id).await
    }
    async fn artifact_uninstall(&self, id: ArtifactId) -> Result<JobIdDto, CoreError> {
        services::artifacts::artifact_uninstall(&self.s, id).await
    }
    async fn experimental_set(&self, enabled: bool) -> Result<(), CoreError> {
        services::artifacts::experimental_set(&self.s, enabled).await
    }
    async fn d3dmetal_detect(&self) -> Result<Option<DmgCandidate>, CoreError> {
        services::d3dmetal::d3dmetal_detect(&self.s).await
    }
    async fn d3dmetal_import(&self, dmg: String) -> Result<JobIdDto, CoreError> {
        services::d3dmetal::d3dmetal_import(&self.s, dmg).await
    }
    async fn d3dmetal_status(&self) -> Result<D3dMetalStatus, CoreError> {
        services::d3dmetal::d3dmetal_status(&self.s).await
    }
    async fn template_build(
        &self,
        runtime: ArtifactId,
        rebuild: bool,
    ) -> Result<JobIdDto, CoreError> {
        services::prefix::template_build(&self.s, runtime, rebuild).await
    }

    async fn prefix_create(&self, r: PrefixCreateRequest) -> Result<JobIdDto, CoreError> {
        services::prefix::prefix_create(&self.s, r).await
    }
    async fn prefixes_list(&self) -> Result<Vec<PrefixView>, CoreError> {
        services::prefix::prefixes_list(&self.s).await
    }
    async fn prefix_snapshot(&self, t: PrefixTarget) -> Result<JobIdDto, CoreError> {
        services::prefix::prefix_snapshot(&self.s, t).await
    }
    async fn snapshots_list(&self, t: PrefixTarget) -> Result<Vec<SnapshotView>, CoreError> {
        services::prefix::snapshots_list(&self.s, t).await
    }
    async fn prefix_rollback(
        &self,
        t: PrefixTarget,
        snapshot: String,
    ) -> Result<JobIdDto, CoreError> {
        services::prefix::prefix_rollback(&self.s, t, snapshot).await
    }
    async fn prefix_reset(&self, t: PrefixTarget, keep_saves: bool) -> Result<JobIdDto, CoreError> {
        services::prefix::prefix_reset(&self.s, t, keep_saves).await
    }
    async fn prefix_delete(
        &self,
        t: PrefixTarget,
        keep_saves: bool,
    ) -> Result<JobIdDto, CoreError> {
        services::prefix::prefix_delete(&self.s, t, keep_saves).await
    }

    async fn games_list(&self, q: GameQuery) -> Result<GamePage, CoreError> {
        services::library::games_list(&self.s, q).await
    }
    async fn art_file(&self, game: GameId, kind: ArtKind) -> Result<Option<ArtFile>, CoreError> {
        services::library::art_file(&self.s, game, kind).await
    }
    async fn game_get(&self, id: GameId) -> Result<GameDetail, CoreError> {
        services::library::game_get(&self.s, id).await
    }
    async fn game_add_local(&self, r: AddLocalGame) -> Result<GameSummary, CoreError> {
        services::library::game_add_local(&self.s, r).await
    }
    async fn game_run_installer(
        &self,
        path: String,
        o: InstallerOptions,
    ) -> Result<JobIdDto, CoreError> {
        services::library::game_run_installer(&self.s, path, o).await
    }
    async fn game_scan(&self, id: GameId) -> Result<JobIdDto, CoreError> {
        services::library::game_scan(&self.s, id).await
    }
    async fn game_explain(&self, id: GameId) -> Result<EffectiveConfigView, CoreError> {
        services::library::game_explain(&self.s, id).await
    }
    async fn game_overrides_set(
        &self,
        id: GameId,
        o: UserOverridesDto,
    ) -> Result<EffectiveConfigView, CoreError> {
        services::library::game_overrides_set(&self.s, id, o).await
    }
    async fn game_overrides_get(&self, id: GameId) -> Result<UserOverridesView, CoreError> {
        services::library::game_overrides_get(&self.s, id).await
    }
    async fn game_reset_learned(&self, id: GameId) -> Result<(), CoreError> {
        services::library::game_reset_learned(&self.s, id).await
    }
    async fn game_warm(&self, id: GameId) -> Result<(), CoreError> {
        services::sessions::game_warm(&self.s, id).await
    }
    async fn game_remove(&self, id: GameId, delete_files: bool) -> Result<JobIdDto, CoreError> {
        services::library::game_remove(&self.s, id, delete_files).await
    }
    async fn plan(&self, r: PlanRequest) -> Result<PlanView, CoreError> {
        services::library::plan(&self.s, r).await
    }
    async fn game_play(&self, id: GameId, o: PlayOptions) -> Result<SessionIdDto, CoreError> {
        services::sessions::game_play(&self.s, id, o).await
    }
    async fn run(&self, r: RunRequest) -> Result<SessionIdDto, CoreError> {
        services::sessions::run(&self.s, r).await
    }
    async fn session_wait(&self, id: SessionId) -> Result<RunReport, CoreError> {
        services::sessions::session_wait(&self.s, id).await
    }
    async fn sessions_list(&self) -> Result<Vec<SessionView>, CoreError> {
        services::sessions::sessions_list(&self.s).await
    }
    async fn session_frames(
        &self,
        session: SessionId,
        max_points: u32,
    ) -> Result<FrameSeries, CoreError> {
        services::sessions::session_frames(&self.s, session, max_points).await
    }
    async fn session_stop(&self, id: SessionId, mode: StopModeDto) -> Result<(), CoreError> {
        services::sessions::session_stop(&self.s, id, mode).await
    }
    async fn session_log_tail(
        &self,
        id: SessionId,
        sink: Arc<dyn LogSink>,
    ) -> Result<(), CoreError> {
        services::sessions::session_log_tail(&self.s, id, sink).await
    }

    async fn steam_signin_begin(&self) -> Result<QrChallengeDto, CoreError> {
        services::steam::steam_signin_begin(&self.s).await
    }
    async fn steam_signin_cancel(&self) -> Result<(), CoreError> {
        services::steam::steam_signin_cancel(&self.s).await
    }
    async fn steam_signin_wait(&self, timeout_s: Option<u32>) -> Result<SteamStatus, CoreError> {
        services::steam::steam_signin_wait(&self.s, timeout_s).await
    }
    async fn steam_qr_probe(&self) -> Result<QrProbe, CoreError> {
        services::steam::steam_qr_probe(&self.s).await
    }
    async fn steam_signout(&self, delete_client_prefix: bool) -> Result<(), CoreError> {
        services::steam::steam_signout(&self.s, delete_client_prefix).await
    }
    async fn steam_status(&self) -> Result<SteamStatus, CoreError> {
        services::steam::steam_status(&self.s).await
    }
    async fn steam_library(&self, q: SteamLibraryQuery) -> Result<SteamLibraryView, CoreError> {
        services::steam::steam_library(&self.s, q).await
    }
    async fn steam_library_refresh(&self) -> Result<JobIdDto, CoreError> {
        services::steam::steam_library_refresh(&self.s).await
    }
    async fn steam_install(&self, appid: u32, o: InstallOptions) -> Result<JobIdDto, CoreError> {
        services::steam::steam_install(&self.s, appid, o).await
    }
    async fn steam_uninstall(&self, appid: u32, delete_files: bool) -> Result<JobIdDto, CoreError> {
        services::steam::steam_uninstall(&self.s, appid, delete_files).await
    }
    async fn steam_uninstall_copy(
        &self,
        appid: u32,
        folder: String,
        delete_files: bool,
    ) -> Result<JobIdDto, CoreError> {
        services::steam::steam_uninstall_copy(&self.s, appid, folder, delete_files).await
    }
    async fn steam_verify(&self, appid: u32) -> Result<JobIdDto, CoreError> {
        services::steam::steam_verify(&self.s, appid).await
    }
    async fn steam_adopt(&self, path: String) -> Result<JobIdDto, CoreError> {
        services::steam::steam_adopt(&self.s, path).await
    }
    async fn game_open_external(&self, id: GameId) -> Result<HandOffView, CoreError> {
        services::linux::game_open_external(&self.s, id).await
    }
    async fn steam_scan(&self, appid: u32, manifest_only: bool) -> Result<ScanView, CoreError> {
        services::steam::steam_scan(&self.s, appid, manifest_only).await
    }
    async fn steam_client_show(&self) -> Result<(), CoreError> {
        services::steam::steam_client_show(&self.s).await
    }
    async fn steam_client_stop(&self) -> Result<(), CoreError> {
        services::steam::steam_client_stop(&self.s).await
    }
    async fn steam_client_repair(&self, rebuild: bool) -> Result<JobIdDto, CoreError> {
        services::steam::steam_client_repair(&self.s, rebuild).await
    }
    async fn steam_client(
        &self,
        action: SteamClientAction,
        o: SteamClientOptions,
    ) -> Result<SteamClientView, CoreError> {
        services::steam::steam_client(&self.s, action, o).await
    }
    async fn library_folders_list(&self) -> Result<Vec<LibraryFolderView>, CoreError> {
        services::storage::library_folders_list(&self.s).await
    }
    async fn library_folder_add(&self, path: String) -> Result<LibraryFolderView, CoreError> {
        services::storage::library_folder_add(&self.s, path).await
    }
    async fn library_folder_remove(&self, id: String) -> Result<(), CoreError> {
        services::storage::library_folder_remove(&self.s, id).await
    }

    async fn storage_report(&self) -> Result<StorageReport, CoreError> {
        services::storage::storage_report(&self.s).await
    }
    async fn storage_purge(&self, p: PurgeSpecDto) -> Result<JobIdDto, CoreError> {
        services::storage::storage_purge(&self.s, p).await
    }
    async fn update_check_daily(&self) -> Result<(), CoreError> {
        services::update::daily_at_start(&self.s).await
    }
    async fn update_check(&self) -> Result<Option<ReleaseInfoDto>, CoreError> {
        services::update::update_check(&self.s).await
    }
    // Synchronous (contract-changes "WP-3.8" item 2): a path query.
    async fn app_location(&self) -> Result<AppLocation, CoreError> {
        services::update::app_location()
    }
    async fn uninstall_preview(
        &self,
        o: UninstallOptionsDto,
    ) -> Result<UninstallPreview, CoreError> {
        services::uninstall::uninstall_preview(&self.s, o).await
    }
    async fn uninstall(&self, o: UninstallOptionsDto) -> Result<JobIdDto, CoreError> {
        services::uninstall::uninstall(&self.s, o).await
    }

    async fn protondb_hint(&self, appid: u32) -> Result<Option<ProtonDbHint>, CoreError> {
        services::compat::protondb_hint(&self.s, appid).await
    }
    async fn anticheat_hint(&self, appid: u32) -> Result<Option<AnticheatHintDto>, CoreError> {
        services::compat::anticheat_hint(&self.s, appid).await
    }
    async fn game_share_result(
        &self,
        id: GameId,
        run: ShareRunDto,
    ) -> Result<ShareSnippetDto, CoreError> {
        services::compat::game_share_result(&self.s, id, run).await
    }
    async fn recipe_lint(&self, path: Option<String>) -> Result<RecipeLintReport, CoreError> {
        services::compat::recipe_lint(&self.s, path).await
    }
    async fn recipe_explain(&self, id: GameId) -> Result<RecipeExplainView, CoreError> {
        services::compat::recipe_explain(&self.s, id).await
    }
    async fn export_preview(
        &self,
        id: GameId,
        r: ExportRequestDto,
    ) -> Result<ExportPreview, CoreError> {
        services::export::export_preview(&self.s, id, r).await
    }
    async fn export_create(&self, id: GameId, r: ExportRequestDto) -> Result<JobIdDto, CoreError> {
        services::export::export_create(&self.s, id, r).await
    }
    async fn exports_list(&self) -> Result<Vec<ExportView>, CoreError> {
        services::export::exports_list(&self.s).await
    }
    async fn export_repair(&self, bundle_id: String) -> Result<JobIdDto, CoreError> {
        services::export::export_repair(&self.s, bundle_id).await
    }
    async fn export_prepare(
        &self,
        game: GameId,
        emit: String,
    ) -> Result<ExportPrepareReport, CoreError> {
        services::export_prepare::export_prepare(&self.s, game, emit).await
    }
    async fn controllers_list(&self) -> Result<Vec<Pad>, CoreError> {
        services::controllers::controllers_list(&self.s).await
    }
    async fn controllers_test(&self, sink: Arc<dyn InputSink>) -> Result<SessionIdDto, CoreError> {
        services::controllers::controllers_test(&self.s, sink).await
    }
    async fn controllers_set_raw_hid(
        &self,
        pad: String,
        raw_hid: Option<bool>,
    ) -> Result<Vec<Pad>, CoreError> {
        services::controllers::controllers_set_raw_hid(&self.s, pad, raw_hid).await
    }
    async fn canaries_run(&self, s: CanaryScopeDto) -> Result<JobIdDto, CoreError> {
        services::diag::canaries_run(&self.s, s).await
    }
    async fn diag_bundle(&self, s: DiagScopeDto) -> Result<JobIdDto, CoreError> {
        services::diag::diag_bundle(&self.s, s).await
    }
    async fn diag_redact(&self, text: String) -> Result<String, CoreError> {
        services::diag::diag_redact(&self.s, text).await
    }
    async fn canary_reports(&self) -> Result<Vec<CanaryRowView>, CoreError> {
        services::diag::canary_reports(&self.s).await
    }
    async fn bench_run(&self, r: BenchRequest) -> Result<JobIdDto, CoreError> {
        services::diag::bench_run(&self.s, r).await
    }
    async fn bench_compare(&self, baseline: String) -> Result<BenchComparison, CoreError> {
        services::diag::bench_compare(&self.s, baseline).await
    }
    async fn replay(&self, plan: String) -> Result<ReplayReport, CoreError> {
        services::diag::replay(&self.s, plan).await
    }

    async fn job_pause(&self, id: JobId) -> Result<(), CoreError> {
        services::jobs::job_pause(&self.s, id).await
    }
    async fn job_cancel(&self, id: JobId) -> Result<(), CoreError> {
        services::jobs::job_cancel(&self.s, id).await
    }
    async fn job_resume(&self, id: JobId) -> Result<(), CoreError> {
        services::jobs::job_resume(&self.s, id).await
    }
    async fn job_wait(&self, id: JobId) -> Result<JobDone, CoreError> {
        services::jobs::job_wait(&self.s, id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::CoreEvent;

    fn core() -> (tempfile::TempDir, Core) {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(CoreConfig::at(tmp.path()));
        (tmp, core)
    }

    #[tokio::test]
    async fn core_system_calls_work_in_m0() {
        let (tmp, core) = core();
        let info = core.app_info().await.unwrap();
        assert_eq!(info.contract_version, CONTRACT_VERSION);
        assert_eq!(info.data_kind, DataKindView::Custom);
        assert!(!info.fake_core);
        let snap = core.subscribe(Arc::new(|_e: CoreEvent| {})).await.unwrap();
        assert_eq!(snap.contract_version, CONTRACT_VERSION);
        assert!(snap.jobs.is_empty());
        // The Steam status the UI reduces its Steam events onto (fix/m3-ui-events): signed out
        // on a fresh root, read without writing anything.
        assert!(
            snap.steam.as_ref().is_some_and(|s| !s.signed_in),
            "{snap:?}"
        );
        // The UI's subscription and the sessions hook (C9).
        assert_eq!(core.bus().subscriber_count(), 2);
        // Building and querying the core creates nothing on disk.
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    /// C10: each domain's stubs are tested in its own `services/<domain>.rs` (so filling one edits
    /// only the owner's file); here only what the composition root itself decides: jobs are real.
    #[tokio::test]
    async fn core_jobs_are_real() {
        let (_tmp, core) = core();
        let e = core.job_wait(JobId(1)).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "jobs are real");
    }

    /// C9: a session's start and end reach the storage service; other events do not.
    #[test]
    fn the_sessions_hook_hears_starts_and_ends_only() {
        let session = SessionId::new("01JBX5ZQ8W3T9V6K2M4N7P0R1S").unwrap();
        let state = |state| {
            CoreEvent::Session(SessionEvent::State {
                session: session.clone(),
                game: None,
                state,
            })
        };
        assert!(session_edge(&state(SessionState::Starting)));
        assert!(session_edge(&CoreEvent::Session(SessionEvent::Exited {
            session: session.clone(),
            outcome: wtm_model::Outcome::StoppedByUser,
        })));
        assert!(!session_edge(&state(SessionState::WaitingWindow)));
        assert!(!session_edge(&CoreEvent::Session(SessionEvent::GameMode {
            session: session.clone(),
            game_mode: wtm_model::GameModeState::On,
        })));
    }

    /// A launch driver that only keeps the sink the core gives it.
    #[derive(Default)]
    struct SinkKeeper {
        sink: std::sync::Mutex<Option<Arc<dyn EventSink>>>,
    }

    #[async_trait]
    impl wtm_model::LaunchModelDriver for SinkKeeper {
        async fn start(
            &self,
            _plan: &wtm_model::LaunchPlan,
            _io: &wtm_model::SessionIo,
        ) -> Result<wtm_model::StartedProcess, CoreError> {
            Err(CoreError::unsupported("starts nothing"))
        }

        fn set_events(&self, sink: Arc<dyn EventSink>) {
            *self.sink.lock().unwrap() = Some(sink);
        }
    }

    #[tokio::test]
    async fn a_session_the_driver_took_over_reports_to_the_ui() {
        // fix/m3-app-quit: a re-adopted session reported to nobody, so the UI kept showing it
        // Running after it ended.
        let tmp = tempfile::tempdir().unwrap();
        let driver = Arc::new(SinkKeeper::default());
        let core = Core::new(
            CoreConfig::at(tmp.path())
                .with_seams(crate::wiring::Seams::new().with_launch_driver(driver.clone())),
        );
        let sink = driver
            .sink
            .lock()
            .unwrap()
            .clone()
            .expect("the core gave the driver its bus");
        let seen = Arc::new(std::sync::Mutex::new(Vec::<CoreEvent>::new()));
        let seen2 = seen.clone();
        core.subscribe(Arc::new(move |e: CoreEvent| seen2.lock().unwrap().push(e)))
            .await
            .unwrap();
        let ended = CoreEvent::Session(wtm_model::SessionEvent::Exited {
            session: SessionId::new("01JBX5ZQ8W3T9V6K2M4N7P0R1S").unwrap(),
            outcome: wtm_model::Outcome::StoppedByUser,
        });
        sink.emit(ended.clone());
        assert_eq!(
            *seen.lock().unwrap(),
            [ended],
            "the UI's subscription hears it"
        );
    }
}
