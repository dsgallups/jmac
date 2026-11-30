//! Engines: runtimes, renderers, components and test games as artifacts (ARCHITECTURE §8, §16.2
//! `/engines`).
//!
//! Owner: WP-1.1 (Team Store). Declared by WP-0.3; changing a DTO is a contract change. The
//! service is `services/artifacts.rs`; the store and the install transaction are documented in
//! `docs/design/interfaces/wtm-store.md` and `wtm-fetch.md`.

use serde::Serialize;
use wtm_model::{ArtifactId, ArtifactKind, ArtifactRef, Bytes, Digest, Millis, TemplateId, Tier};

/// One artifact as `/engines` and `artifacts list` show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ArtifactView {
    pub id: ArtifactId,
    pub kind: ArtifactKind,
    pub version: String,
    pub state: ArtifactState,
    /// The archive sha256 (the content address), when the catalog pins it.
    pub sha256: Option<Digest>,
    /// Installed size, or the archive size when not installed.
    pub size: Option<Bytes>,
    pub licence: String,
    pub redistributable: bool,
    /// Renderers only.
    pub tier: Option<Tier>,
    /// Part of the onboarding set (§8.3).
    pub onboarding: bool,
    /// Prefixes, templates and linked exports that reference it (GC refcount, §5 rule 5).
    pub referents: u32,
}

/// Where an artifact stands on this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ArtifactState {
    Installed,
    /// In the catalog, not installed.
    Available,
    Installing,
    /// A verify found a mismatch.
    Broken,
    /// Experimental tier: the user fetches it explicitly.
    UserFetched,
    /// D3DMetal from the user's GPTK DMG (§8.4).
    UserImported,
}

impl ArtifactState {
    /// The CLI value of `artifact[i].state=`.
    pub fn key(self) -> &'static str {
        match self {
            ArtifactState::Installed => "installed",
            ArtifactState::Available => "available",
            ArtifactState::Installing => "installing",
            ArtifactState::Broken => "broken",
            ArtifactState::UserFetched => "user_fetched",
            ArtifactState::UserImported => "user_imported",
        }
    }

    pub fn is_installed(self) -> bool {
        matches!(self, ArtifactState::Installed | ArtifactState::UserImported)
    }
}

/// `artifacts install`: what was installed. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactInstallResult {
    pub artifact: ArtifactRef,
    /// Bytes downloaded (0 when the archive came from `downloads/` or the artifact was installed).
    pub fetched: Bytes,
    /// Already installed with a matching receipt: nothing was done.
    pub already_installed: bool,
    pub elapsed: Millis,
}

/// `artifacts import-local <dir>`: archives adopted by sha256 (§8.1). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportLocalResult {
    pub imported: Vec<ArtifactRef>,
    /// Matching archives this import did not install: installed already, or kept in
    /// `downloads/` for a later offline `artifacts install` (runtimes and renderers the catalog
    /// installs on demand, and experimental user-fetched ones).
    pub skipped: u32,
    /// Files whose sha256 is in no catalog entry.
    pub unknown: u32,
    /// Installed artifacts after the import.
    pub installed: u32,
    pub elapsed: Millis,
}

/// `artifacts verify`: trees re-hashed against `tree.sha256`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyResult {
    pub checked: u32,
    pub bad: Vec<ArtifactId>,
}

/// What "Install the game engine" did (`onboard`, §8.3, T0). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardResult {
    /// The onboarding set, in the order it was installed.
    pub installed: Vec<ArtifactRef>,
    /// What came over the network; a kept archive adds nothing, so a resume fetches only the rest.
    pub fetched: Bytes,
    /// How long those downloads took, which T0's budget adds to its 3 minutes (§11.1).
    pub download: Millis,
    pub template: TemplateId,
    pub canaries_passed: u32,
    pub canaries_run: u32,
    pub elapsed: Millis,
}
