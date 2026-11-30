//! `receipt.toml`: an installed artifact's commit marker and self-description (ARCHITECTURE §5
//! rules 1 and 3, §8.1 step 7, §8.3 "Derived artifacts").
//!
//! A tree under `artifacts/` counts only once its receipt exists; it is always written last. The
//! receipt names the artifact (id, version, archive sha256), where it came from, its provenance
//! and the digest of its `tree.sha256`, so `doctor --reindex` can rebuild the index from disk.

use crate::error::{Result, StoreError};
use crate::fsutil;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use wtm_model::{ArtifactKind, ArtifactRef, CatalogRev, CpuArch, Digest, Provenance};

/// The receipt file name.
pub const RECEIPT: &str = "receipt.toml";

/// How the artifact reached this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptSource {
    /// Downloaded from the catalog's URLs (§8.1 step 2).
    Fetch,
    /// Adopted from an archive already on disk (`artifacts import-local`, §8.1).
    ImportLocal,
    /// The user's own import (D3DMetal from the GPTK DMG, §8.4).
    UserImport,
    /// A deterministic transform of verified inputs (§8.3).
    Derived,
}

impl ReceiptSource {
    pub fn key(self) -> &'static str {
        match self {
            ReceiptSource::Fetch => "fetch",
            ReceiptSource::ImportLocal => "import-local",
            ReceiptSource::UserImport => "user-import",
            ReceiptSource::Derived => "derived",
        }
    }
}

/// What the tree holds, and the digest of its manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeSummary {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    /// Sum of the regular-file sizes.
    pub size: u64,
    /// sha256 of `tree.sha256` itself.
    pub manifest_sha256: Digest,
}

/// The receipt of a derived artifact: `(transform, version, input sha, output sha)` (§8.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformRecord {
    pub name: String,
    pub version: String,
    pub input_sha256: Digest,
    pub output_sha256: Digest,
}

/// `receipt.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema: u32,
    pub artifact: ArtifactRef,
    pub kind: ArtifactKind,
    /// Unix seconds.
    pub installed_at: i64,
    /// The catalog revision that pinned it (absent for user imports).
    pub catalog_rev: Option<CatalogRev>,
    pub source: ReceiptSource,
    /// The archive's size in bytes (what step 3 verified).
    pub archive_size: u64,
    pub unix_arch: Option<CpuArch>,
    pub tree: TreeSummary,
    pub provenance: Provenance,
    pub transform: Option<TransformRecord>,
}

#[derive(Deserialize)]
struct SchemaOnly {
    schema: u32,
}

impl Receipt {
    /// The schema this build writes.
    pub const SCHEMA: u32 = 1;

    /// Readers accept N and N−1 (§5 rule 6).
    pub fn readable_schema(schema: u32) -> bool {
        schema == Self::SCHEMA || schema.saturating_add(1) == Self::SCHEMA
    }

    /// The receipt path inside an artifact directory.
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(RECEIPT)
    }

    /// Reads `<dir>/receipt.toml`; `Ok(None)` when the directory has none (it is not committed).
    pub fn read(dir: &Path) -> Result<Option<Receipt>> {
        let path = Receipt::path(dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StoreError::io(&path, e)),
        };
        Receipt::parse(&path, &text).map(Some)
    }

    /// Parses a receipt's text (`path` is for messages).
    pub fn parse(path: &Path, text: &str) -> Result<Receipt> {
        let schema: SchemaOnly =
            toml::from_str(text).map_err(|e| StoreError::corrupt(path, e.to_string()))?;
        if !Receipt::readable_schema(schema.schema) {
            return Err(StoreError::SchemaTooNew {
                what: path.display().to_string(),
                found: schema.schema,
                reads: Receipt::SCHEMA,
                reads_prev: Receipt::SCHEMA.saturating_sub(1),
            });
        }
        toml::from_str(text).map_err(|e| StoreError::corrupt(path, e.to_string()))
    }

    /// The TOML text.
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string(self).map_err(|e| StoreError::invalid("receipt", e.to_string()))
    }

    /// Writes `<dir>/receipt.toml` atomically, read-only (`0444`).
    pub fn write(&self, dir: &Path) -> Result<()> {
        let text = self.to_toml()?;
        fsutil::atomic_write(&Receipt::path(dir), text.as_bytes(), fsutil::RO_FILE)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use wtm_model::{ArtifactId, SourceStatus, Verification};

    pub(crate) fn sample() -> Receipt {
        Receipt {
            schema: Receipt::SCHEMA,
            artifact: ArtifactRef {
                id: ArtifactId::new("component/depotdownloader-3.4.0").unwrap(),
                version: "3.4.0".into(),
                sha256: Digest::parse_hex(
                    "60e80c7c496f3f9a079cd3c62036b35d088c27bc0149baf38f009eb57a52f6a5",
                )
                .unwrap(),
            },
            kind: ArtifactKind::Component,
            installed_at: 1_793_600_000,
            catalog_rev: Some(CatalogRev::new("2026-11-02.2").unwrap()),
            source: ReceiptSource::ImportLocal,
            archive_size: 32_245_964,
            unix_arch: Some(CpuArch::Arm64),
            tree: TreeSummary {
                files: 1,
                dirs: 0,
                symlinks: 0,
                size: 85_803_916,
                manifest_sha256: Digest([7; 32]),
            },
            provenance: Provenance {
                urls: vec!["https://github.com/SteamRE/DepotDownloader/releases/download/DepotDownloader_3.4.0/DepotDownloader-macos-arm64.zip".into()],
                verification: Verification::Tofu,
                first_seen: Some("2026-11-01".into()),
                licence: "GPL-2.0-only".into(),
                source: SourceStatus::Published {
                    urls: vec!["https://github.com/SteamRE/DepotDownloader/tree/DepotDownloader_3.4.0".into()],
                },
                redistributable: true,
            },
            transform: None,
        }
    }

    #[test]
    fn round_trips_and_is_written_read_only() {
        let t = tempfile::tempdir().unwrap();
        let r = sample();
        assert_eq!(Receipt::read(t.path()).unwrap(), None, "not committed yet");
        r.write(t.path()).unwrap();
        assert_eq!(Receipt::read(t.path()).unwrap(), Some(r.clone()));
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(
            std::fs::metadata(Receipt::path(t.path())).unwrap().mode() & 0o777,
            0o444
        );
        let text = r.to_toml().unwrap();
        assert!(text.starts_with("schema = 1\n"), "{text}");
        assert!(text.contains("source = \"import-local\""), "{text}");
    }

    #[test]
    fn readers_accept_n_and_n_minus_1_only() {
        let text = sample().to_toml().unwrap();
        let newer = text.replacen("schema = 1", "schema = 2", 1);
        assert!(matches!(
            Receipt::parse(Path::new("r"), &newer),
            Err(StoreError::SchemaTooNew { found: 2, .. })
        ));
        let older = text.replacen("schema = 1", "schema = 0", 1);
        assert_eq!(Receipt::parse(Path::new("r"), &older).unwrap().schema, 0);
        assert!(matches!(
            Receipt::parse(Path::new("r"), "schema = 1\nartifact = 3"),
            Err(StoreError::Corrupt { .. })
        ));
    }
}
