//! Jobs: kinds, states, progress, and the context every job step gets (ARCHITECTURE §4 `job.rs`,
//! §3.3 "Async", §8.1).
//!
//! Every multi-step operation is a journaled job of idempotent steps (crash-only, §1.4). Progress
//! goes through a [`ProgressSink`]; the core's `JobManager` coalesces it to ≤ 10 Hz per job.

use crate::{
    ArtifactId, ArtifactRef, CancellationToken, CoreError, Count, EventSink, ExportMode, GameId,
    MigrationKind, PrefixId, RendererId, ResetKind, TemplateId, UnixPath,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// What a job does. Persisted in the jobs journal (`state.sqlite`), so variants are only added.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "args", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum JobKind {
    InstallArtifact(ArtifactId),
    VerifyArtifact(ArtifactId),
    UninstallArtifact(ArtifactId),
    /// `artifacts import-local <dir>`: adopt archives by sha256 (§8.1).
    ImportLocal(UnixPath),
    /// The user's GPTK DMG (§8.4).
    ImportGptk(UnixPath),
    BuildTemplate(ArtifactRef),
    CreatePrefix(GameId),
    MigratePrefix(PrefixId, MigrationKind),
    ScanGame(GameId),
    SteamRefreshLibrary,
    SteamInstall(u32),
    SteamUpdate(u32),
    SteamVerify(u32),
    /// `steam adopt <dir>`: register an existing library folder, then verify (§5).
    SteamAdopt(UnixPath),
    InstallRedists(GameId),
    SteamProvisionClient,
    SteamRepairClient {
        rebuild: bool,
    },
    ResetPrefix(PrefixId, ResetKind),
    MigrateSaves {
        from: PrefixId,
        to: PrefixId,
    },
    Export(GameId, ExportRequest),
    /// "Install the game engine" (§8.3 onboarding set, template, canaries).
    Onboard,
    CompatRefresh,
    RunCanaries(CanaryScope),
    BuildDiagBundle(DiagScope),
    Bench(BenchSpec),
    StoragePurge(PurgeSpec),
    Uninstall(UninstallSpec),
    // Added at the WP-0.3 merge (contract-changes WP-0.3 item 12): the job-starting commands that
    // had no kind. Each carries what a resumed job needs, as the request gave it.
    /// `prefix snapshot`: an APFS clone of the prefix (§9.2).
    SnapshotPrefix(PrefixId),
    /// `prefix rollback <id> <snap>`: the snapshot id as `snapshots_list` names it.
    RollbackPrefix(PrefixId, String),
    /// `prefix delete [--keep-saves]`.
    DeletePrefix {
        prefix: PrefixId,
        keep_saves: bool,
    },
    /// `prefix create --scratch <name> [--runtime <id>]` (`None` = the default runtime).
    CreateScratchPrefix {
        name: String,
        runtime: Option<ArtifactId>,
    },
    /// `game remove [--delete-files]`.
    RemoveGame {
        game: GameId,
        delete_files: bool,
    },
    /// `game install-from <installer.exe>`: run a Windows installer in a new prefix, then scan.
    RunInstaller(UnixPath),
    /// `steam uninstall <appid> [--delete-files]`.
    SteamUninstall {
        appid: u32,
        delete_files: bool,
    },
    /// `export_repair`: re-create a stale export from its bundle id (`CFBundleIdentifier`, §15).
    RepairExport(String),
    /// `artifacts verify --all`: every installed artifact (added at the WP-1.1 merge,
    /// contract-changes WP-1.1 item 4).
    VerifyAll,
}

impl JobKind {
    /// The kind without its arguments, for IPC and the CLI.
    pub fn tag(&self) -> JobKindTag {
        match self {
            JobKind::InstallArtifact(_) => JobKindTag::InstallArtifact,
            JobKind::VerifyArtifact(_) => JobKindTag::VerifyArtifact,
            JobKind::UninstallArtifact(_) => JobKindTag::UninstallArtifact,
            JobKind::ImportLocal(_) => JobKindTag::ImportLocal,
            JobKind::ImportGptk(_) => JobKindTag::ImportGptk,
            JobKind::BuildTemplate(_) => JobKindTag::BuildTemplate,
            JobKind::CreatePrefix(_) => JobKindTag::CreatePrefix,
            JobKind::MigratePrefix(..) => JobKindTag::MigratePrefix,
            JobKind::ScanGame(_) => JobKindTag::ScanGame,
            JobKind::SteamRefreshLibrary => JobKindTag::SteamRefreshLibrary,
            JobKind::SteamInstall(_) => JobKindTag::SteamInstall,
            JobKind::SteamUpdate(_) => JobKindTag::SteamUpdate,
            JobKind::SteamVerify(_) => JobKindTag::SteamVerify,
            JobKind::SteamAdopt(_) => JobKindTag::SteamAdopt,
            JobKind::InstallRedists(_) => JobKindTag::InstallRedists,
            JobKind::SteamProvisionClient => JobKindTag::SteamProvisionClient,
            JobKind::SteamRepairClient { .. } => JobKindTag::SteamRepairClient,
            JobKind::ResetPrefix(..) => JobKindTag::ResetPrefix,
            JobKind::MigrateSaves { .. } => JobKindTag::MigrateSaves,
            JobKind::Export(..) => JobKindTag::Export,
            JobKind::Onboard => JobKindTag::Onboard,
            JobKind::CompatRefresh => JobKindTag::CompatRefresh,
            JobKind::RunCanaries(_) => JobKindTag::RunCanaries,
            JobKind::BuildDiagBundle(_) => JobKindTag::BuildDiagBundle,
            JobKind::Bench(_) => JobKindTag::Bench,
            JobKind::StoragePurge(_) => JobKindTag::StoragePurge,
            JobKind::Uninstall(_) => JobKindTag::Uninstall,
            JobKind::SnapshotPrefix(_) => JobKindTag::SnapshotPrefix,
            JobKind::RollbackPrefix(..) => JobKindTag::RollbackPrefix,
            JobKind::DeletePrefix { .. } => JobKindTag::DeletePrefix,
            JobKind::CreateScratchPrefix { .. } => JobKindTag::CreateScratchPrefix,
            JobKind::RemoveGame { .. } => JobKindTag::RemoveGame,
            JobKind::RunInstaller(_) => JobKindTag::RunInstaller,
            JobKind::SteamUninstall { .. } => JobKindTag::SteamUninstall,
            JobKind::RepairExport(_) => JobKindTag::RepairExport,
            JobKind::VerifyAll => JobKindTag::VerifyAll,
        }
    }

    /// The game the job works on, when its arguments name one (`JobEvent::Started.game`,
    /// `JobView.game`; contract-changes WP-3.5 CCR-3.5-2). Steam jobs name the title by appid.
    /// Prefix jobs name a prefix, not a game, and so answer `None`, like every job without a game.
    pub fn game(&self) -> Option<GameId> {
        match self {
            JobKind::CreatePrefix(g)
            | JobKind::ScanGame(g)
            | JobKind::InstallRedists(g)
            | JobKind::Export(g, _)
            | JobKind::RemoveGame { game: g, .. } => Some(g.clone()),
            JobKind::SteamInstall(appid)
            | JobKind::SteamUpdate(appid)
            | JobKind::SteamVerify(appid)
            | JobKind::SteamUninstall { appid, .. } => Some(GameId::steam(*appid)),
            _ => None,
        }
    }

    /// Whether the job writes to disk and so declares a space estimate first (§5 "Storage").
    pub fn writes(&self) -> bool {
        !matches!(
            self,
            JobKind::VerifyArtifact(_)
                | JobKind::VerifyAll
                | JobKind::ScanGame(_)
                | JobKind::SteamRefreshLibrary
                | JobKind::CompatRefresh
                | JobKind::UninstallArtifact(_)
                | JobKind::StoragePurge(_)
                | JobKind::Uninstall(_)
                | JobKind::DeletePrefix { .. }
                | JobKind::RemoveGame { .. }
                | JobKind::SteamUninstall { .. }
        )
    }
}

/// `JobKind` without arguments (IPC: `JobEvent::Started`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum JobKindTag {
    InstallArtifact,
    VerifyArtifact,
    UninstallArtifact,
    ImportLocal,
    ImportGptk,
    BuildTemplate,
    CreatePrefix,
    MigratePrefix,
    ScanGame,
    SteamRefreshLibrary,
    SteamInstall,
    SteamUpdate,
    SteamVerify,
    SteamAdopt,
    InstallRedists,
    SteamProvisionClient,
    SteamRepairClient,
    ResetPrefix,
    MigrateSaves,
    Export,
    Onboard,
    CompatRefresh,
    RunCanaries,
    BuildDiagBundle,
    Bench,
    StoragePurge,
    Uninstall,
    SnapshotPrefix,
    RollbackPrefix,
    DeletePrefix,
    CreateScratchPrefix,
    RemoveGame,
    RunInstaller,
    SteamUninstall,
    RepairExport,
    VerifyAll,
}

/// An export request (§15).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// `None` = the resolved default (DRM-free → standalone, Steamworks → linked).
    pub mode: Option<ExportMode>,
    /// Embed the game files (standalone, DRM-free only; on by default).
    pub include_game_files: bool,
    /// Default `~/Applications/jmac Games/`.
    pub dest: Option<UnixPath>,
    /// "Use my imported D3DMetal on this Mac only": a path reference, never a copy.
    pub d3dmetal_this_mac: bool,
}

/// Which canaries to run.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CanaryScope {
    /// A template's validation set (§9.1 step 4).
    Template { template: TemplateId },
    /// `canary --matrix`, optionally narrowed.
    Matrix {
        runtime: Option<ArtifactId>,
        renderer: Option<RendererId>,
    },
    /// The probe before a game's first launch on an unvalidated renderer (§10.6).
    Game { game: GameId, renderer: RendererId },
}

/// What a diagnostics bundle covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum DiagScope {
    All,
    Game { game: GameId },
}

/// A benchmark run (§19 T4/T6).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchSpec {
    pub target: BenchTarget,
    /// Measured runs after one warm-up (default 3).
    pub runs: u8,
}

/// What a benchmark runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum BenchTarget {
    Game {
        game: GameId,
    },
    /// A `catalog/testgames.toml` suite (`no-account`).
    Suite {
        suite: String,
    },
}

/// What `storage purge` removes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgeSpec {
    pub targets: Vec<PurgeTarget>,
}

/// One purge category (§5 "Storage").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PurgeTarget {
    /// Kept archives (30 days, or until space is low).
    Archives,
    /// Snapshots except `last-good`.
    Snapshots,
    Caches,
    Logs,
}

/// "Uninstall jmac" (§8.5, §24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallSpec {
    pub keep_games: bool,
    pub keep_exports: bool,
}

/// A job's lifecycle (IPC and the jobs journal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum JobState {
    Queued,
    Running {
        step: u16,
        of: u16,
        progress: Progress,
    },
    Succeeded,
    Failed {
        error: CoreError,
        retryable: bool,
    },
    Cancelled,
    /// wintomac crashed mid-job, or a step hit ENOSPC (`error` then carries `NoSpace` and the
    /// numbers). "Resume" restarts from the last completed step.
    Interrupted {
        error: Option<CoreError>,
    },
}

impl JobState {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobState::Succeeded | JobState::Failed { .. } | JobState::Cancelled
        )
    }
}

/// Progress within the current step.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Progress {
    pub done: Count,
    pub total: Option<Count>,
    pub unit: ProgressUnit,
    /// A short phase label (`fetch`, `verify`, `extract`, `wineboot`).
    pub phase: String,
}

/// What `Progress` counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ProgressUnit {
    Bytes,
    Items,
}

/// Receives a job's progress. The core's implementation coalesces to ≤ 10 Hz and turns it into
/// `JobEvent`s.
pub trait ProgressObserver: Send + Sync + 'static {
    fn progress(&self, p: &Progress);
    fn step(&self, step: u16, of: u16, label: &str);
}

/// A cheap, clonable handle to a job's progress observer.
#[derive(Clone)]
pub struct ProgressSink {
    inner: Option<Arc<dyn ProgressObserver>>,
}

impl ProgressSink {
    pub fn new(observer: Arc<dyn ProgressObserver>) -> ProgressSink {
        ProgressSink {
            inner: Some(observer),
        }
    }

    /// Drops everything (tests, nested helpers that do not report).
    pub fn null() -> ProgressSink {
        ProgressSink { inner: None }
    }

    pub fn report(&self, p: Progress) {
        if let Some(o) = &self.inner {
            o.progress(&p);
        }
    }

    pub fn bytes(&self, phase: &str, done: u64, total: Option<u64>) {
        self.report(Progress {
            done: Count(done),
            total: total.map(Count),
            unit: ProgressUnit::Bytes,
            phase: phase.to_owned(),
        });
    }

    pub fn step(&self, step: u16, of: u16, label: &str) {
        if let Some(o) = &self.inner {
            o.step(step, of, label);
        }
    }
}

impl fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgressSink")
            .field("connected", &self.inner.is_some())
            .finish()
    }
}

/// The context of one job: cancellation, progress and the event bus.
#[derive(Clone)]
pub struct JobCx {
    pub cancel: CancellationToken,
    pub progress: ProgressSink,
    pub events: Arc<dyn EventSink>,
    /// The job's journal row, when it has one (it is the job's id): for step records.
    pub job: Option<crate::JobId>,
    /// The space preflight on a target volume (M4 contracts A10). `None` where no store backs
    /// the job (tests, fakes); a step that needs the check then skips it.
    pub space: Option<Arc<dyn crate::SpaceCheck>>,
}

impl JobCx {
    pub fn new(
        cancel: CancellationToken,
        progress: ProgressSink,
        events: Arc<dyn EventSink>,
    ) -> JobCx {
        JobCx {
            cancel,
            progress,
            events,
            job: None,
            space: None,
        }
    }

    /// The same context, with the job's journal row.
    pub fn with_job(mut self, job: Option<crate::JobId>) -> JobCx {
        self.job = job;
        self
    }

    /// The same context, with the store's space preflight.
    pub fn with_space(mut self, space: Option<Arc<dyn crate::SpaceCheck>>) -> JobCx {
        self.space = space;
        self
    }

    /// `preflight_at` through [`JobCx::space`]: `Ok` when no check is attached, otherwise
    /// `CoreError::no_space` with both numbers when the estimate does not fit.
    pub async fn preflight_at(
        &self,
        path: &UnixPath,
        estimate: crate::Bytes,
    ) -> Result<(), CoreError> {
        match &self.space {
            None => Ok(()),
            Some(s) => s
                .preflight_at(path, estimate)
                .await
                .map_err(|short| CoreError::no_space(short.required, short.available)),
        }
    }

    /// A context that is never cancelled and reports nowhere.
    pub fn detached() -> JobCx {
        JobCx::new(
            CancellationToken::new(),
            ProgressSink::null(),
            Arc::new(crate::NullSink),
        )
    }

    /// `Err(CoreError::cancelled())` once the job was cancelled; call it between steps.
    pub fn check_cancelled(&self) -> Result<(), CoreError> {
        if self.cancel.is_cancelled() {
            Err(CoreError::cancelled())
        } else {
            Ok(())
        }
    }
}

impl fmt::Debug for JobCx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobCx")
            .field("cancelled", &self.cancel.is_cancelled())
            .field("progress", &self.progress)
            .field("space", &self.space.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Rec(Mutex<Vec<String>>);

    impl ProgressObserver for Rec {
        fn progress(&self, p: &Progress) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{}:{}", p.phase, p.done.0));
        }
        fn step(&self, step: u16, of: u16, label: &str) {
            self.0
                .lock()
                .unwrap()
                .push(format!("step {step}/{of} {label}"));
        }
    }

    #[test]
    fn progress_and_cancellation() {
        let rec = Arc::new(Rec::default());
        let cx = JobCx::new(
            CancellationToken::new(),
            ProgressSink::new(rec.clone()),
            Arc::new(crate::NullSink),
        );
        cx.progress.step(2, 8, "fetch");
        cx.progress.bytes("fetch", 512, Some(1024));
        assert_eq!(*rec.0.lock().unwrap(), ["step 2/8 fetch", "fetch:512"]);
        assert!(cx.check_cancelled().is_ok());
        cx.cancel.cancel();
        assert!(cx.check_cancelled().unwrap_err().is_cancellation());
        ProgressSink::null().bytes("x", 1, None);
    }

    /// A `SpaceCheck` that has `free` bytes everywhere.
    struct Free(u64);

    #[async_trait::async_trait]
    impl crate::SpaceCheck for Free {
        async fn preflight_at(
            &self,
            _path: &UnixPath,
            estimate: crate::Bytes,
        ) -> Result<(), crate::SpaceShortfall> {
            if estimate.0 > self.0 {
                Err(crate::SpaceShortfall {
                    required: estimate,
                    available: crate::Bytes(self.0),
                })
            } else {
                Ok(())
            }
        }
    }

    /// Polls a future that never waits (the fakes above resolve at once).
    fn ready<T>(f: impl std::future::Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match f.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(v) => v,
            std::task::Poll::Pending => panic!("the fake never waits"),
        }
    }

    #[test]
    fn job_cx_space_check_refuses_a_short_volume() {
        let path = UnixPath::new("/Volumes/Games/SteamLibrary").unwrap();
        let est = crate::Bytes::from_gib(3);
        assert!(ready(JobCx::detached().preflight_at(&path, est)).is_ok());
        let cx = JobCx::detached().with_space(Some(Arc::new(Free(crate::Bytes::GIB))));
        let e = ready(cx.preflight_at(&path, est)).unwrap_err();
        assert_eq!(e.kind, crate::ErrorKind::NoSpace);
        assert_eq!(
            e.space,
            Some(crate::SpaceShortfall {
                required: est,
                available: crate::Bytes::from_gib(1),
            })
        );
        let roomy = JobCx::detached().with_space(Some(Arc::new(Free(u64::MAX))));
        assert!(ready(roomy.preflight_at(&path, est)).is_ok());
    }

    #[test]
    fn tags_and_terminal_states() {
        assert_eq!(
            JobKind::SteamInstall(588430).tag(),
            JobKindTag::SteamInstall
        );
        assert!(JobKind::SteamInstall(1).writes());
        assert!(!JobKind::SteamRefreshLibrary.writes());
        assert!(JobState::Cancelled.is_terminal());
        assert!(!JobState::Interrupted { error: None }.is_terminal());
    }

    #[test]
    fn job_kind_names_its_game_when_its_arguments_do() {
        let local = GameId::local("0b5e6f3a-2c1d-4e8f-9a7b-1c2d3e4f5a6b").unwrap();
        assert_eq!(
            JobKind::SteamInstall(588430).game(),
            Some(GameId::steam(588430))
        );
        assert_eq!(
            JobKind::SteamUninstall {
                appid: 630,
                delete_files: true
            }
            .game(),
            Some(GameId::steam(630))
        );
        assert_eq!(JobKind::ScanGame(local.clone()).game(), Some(local.clone()));
        assert_eq!(
            JobKind::RemoveGame {
                game: local.clone(),
                delete_files: false
            }
            .game(),
            Some(local)
        );
        assert_eq!(JobKind::SteamRefreshLibrary.game(), None);
        assert_eq!(JobKind::Onboard.game(), None);
    }
}
