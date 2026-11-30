//! Job DTOs: the snapshot view and, for the CLI, the typed result of a finished job.
//!
//! Owner: Core (WP-0.3). A domain that needs a new [`JobResult`] variant files it through
//! `docs/design/contract-changes.md`.

use crate::api::{
    ArtifactInstallResult, BenchReport, CanaryReport, D3dMetalImportResult, DiagBundleResult,
    ExportResult, GameSummary, ImportLocalResult, InstallFromResult, OnboardResult, PrefixChanged,
    PrefixCreated, RemovalResult, ScanView, SteamAdoptResult, SteamClientView, SteamInstallResult,
    SteamLibraryResult, SteamUninstallResult, SteamVerifyResult, TemplateResult, VerifyResult,
};
use serde::Serialize;
use wtm_model::{GameId, JobId, JobKindTag, JobState, Millis};

/// One job as the snapshot lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct JobView {
    pub id: JobId,
    pub kind: JobKindTag,
    /// As `JobEvent::Started.label`: the job as the core names it (the CLI, the logs).
    pub label: String,
    /// As `JobEvent::Started.title`: the job in plain words, which the app shows.
    pub title: String,
    pub state: JobState,
    /// The game the job works on (`JobKind::game`); absent for a job with no game
    /// (contract-changes WP-3.5 CCR-3.5-2).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub game: Option<GameId>,
    /// An interrupted job paused for a running game ("Pause downloads while playing", decision
    /// 17): it continues by itself when the last game ends. Sent only while true, as
    /// `JobEvent::Interrupted.held`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub held: bool,
}

/// A job that succeeded, with its typed result (`CoreApi::job_wait`; CLI only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDone {
    pub job: JobId,
    pub kind: JobKindTag,
    pub elapsed: Millis,
    pub result: JobResult,
}

/// What a finished job produced, for the CLI's output keys (`docs/design/interfaces/cli.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobResult {
    /// The job has nothing to report beyond success.
    None,
    ArtifactInstall(ArtifactInstallResult),
    Onboard(OnboardResult),
    ImportLocal(ImportLocalResult),
    Verify(VerifyResult),
    Removal(RemovalResult),
    D3dMetalImport(D3dMetalImportResult),
    Template(TemplateResult),
    PrefixCreated(PrefixCreated),
    PrefixChanged(PrefixChanged),
    GameAdded(GameSummary),
    /// `game install-from` (M4 contracts E7).
    GameInstalled(InstallFromResult),
    Scan(ScanView),
    SteamLibrary(SteamLibraryResult),
    SteamInstall(SteamInstallResult),
    SteamUninstall(SteamUninstallResult),
    SteamVerify(SteamVerifyResult),
    SteamAdopt(SteamAdoptResult),
    SteamClient(SteamClientView),
    Canaries(CanaryReport),
    DiagBundle(DiagBundleResult),
    Bench(BenchReport),
    Export(ExportResult),
}

impl JobResult {
    /// The variant name, for "expected X, got Y" errors.
    pub fn name(&self) -> &'static str {
        match self {
            JobResult::None => "none",
            JobResult::Onboard(_) => "onboard",
            JobResult::ArtifactInstall(_) => "artifact-install",
            JobResult::ImportLocal(_) => "import-local",
            JobResult::Verify(_) => "verify",
            JobResult::Removal(_) => "removal",
            JobResult::D3dMetalImport(_) => "d3dmetal-import",
            JobResult::Template(_) => "template",
            JobResult::PrefixCreated(_) => "prefix-created",
            JobResult::PrefixChanged(_) => "prefix-changed",
            JobResult::GameAdded(_) => "game-added",
            JobResult::GameInstalled(_) => "game-installed",
            JobResult::Scan(_) => "scan",
            JobResult::SteamLibrary(_) => "steam-library",
            JobResult::SteamInstall(_) => "steam-install",
            JobResult::SteamUninstall(_) => "steam-uninstall",
            JobResult::SteamVerify(_) => "steam-verify",
            JobResult::SteamAdopt(_) => "steam-adopt",
            JobResult::SteamClient(_) => "steam-client",
            JobResult::Canaries(_) => "canaries",
            JobResult::DiagBundle(_) => "diag-bundle",
            JobResult::Bench(_) => "bench",
            JobResult::Export(_) => "export",
        }
    }
}
