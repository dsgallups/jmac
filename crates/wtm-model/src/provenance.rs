//! Where an artifact came from and what its licence allows (ARCHITECTURE §4 `provenance.rs`,
//! §8.6 "Licence obligations as data", §15.6 "Licence guard").

use serde::{Deserialize, Serialize};

/// Provenance of one artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    /// Upstream first, then mirrors (a mirror only where the corresponding source is mirrored
    /// beside it, §8.6).
    pub urls: Vec<String>,
    pub verification: Verification,
    /// For `Verification::Tofu`: the date (`YYYY-MM-DD`) the digest was first recorded.
    pub first_seen: Option<String>,
    /// SPDX expression, or `Apple-GPTK-EA18380` for D3DMetal.
    pub licence: String,
    pub source: SourceStatus,
    /// May wintomac embed this artifact in a *shareable* export? `true` requires
    /// `SourceStatus::Published` (checked by `catalog::Catalog::validate`).
    pub redistributable: bool,
}

impl Provenance {
    /// Whether a shareable (not "this Mac only") export may embed the artifact (§15.6).
    pub fn shareable(&self) -> bool {
        self.redistributable && matches!(self.source, SourceStatus::Published { .. })
    }
}

/// How the pinned digest was established (§6 "Artifact rules").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verification {
    /// Matches the digest the upstream release publishes for the asset.
    UpstreamDigest,
    /// Matches a checksum file the project publishes beside the asset.
    PublishedChecksumFile,
    /// Upstream publishes no digest; the first digest seen while authoring the catalog (allowed
    /// only then, and recorded with `first_seen`).
    Tofu,
    /// A user import verified by `codesign --verify --strict -R '=anchor apple'` (D3DMetal, §8.4).
    CodesignAnchorApple,
}

/// Whether the corresponding source of the artifact is available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SourceStatus {
    Published { urls: Vec<String> },
    Missing { note: String },
    UserImported {},
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shareable_needs_published_source() {
        let mut p = Provenance {
            urls: vec!["https://github.com/Gcenx/macOS_Wine_builds/releases/download/11.21/wine-devel-11.21-osx64.tar.xz".into()],
            verification: Verification::UpstreamDigest,
            first_seen: None,
            licence: "LGPL-2.1-or-later".into(),
            source: SourceStatus::Published { urls: vec!["https://gitlab.winehq.org/wine/wine".into()] },
            redistributable: true,
        };
        assert!(p.shareable());
        p.source = SourceStatus::Missing {
            note: "not located".into(),
        };
        assert!(!p.shareable());
    }
}
