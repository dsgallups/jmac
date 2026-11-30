//! Where installed artifact trees are.
//!
//! The product reads the store of ARCHITECTURE §5 through WP-1.1's `wtm-store` ([`StoreTrees`]):
//! a committed artifact is at `Paths::artifact_dir` (`$DATA/artifacts/<kind>/<name>-<sha8>/`)
//! once its `receipt.toml` (§5 rule 3, written last by the install transaction) parses and names
//! the same build, the rule `Store::installed()` applies. Tests and the dev tooling adapt anything
//! else (testkit's `DevArtifacts`, fixture trees) through [`FnTrees`].

use std::path::{Path, PathBuf};
use wtm_model::{ArtifactRef, UnixPath};
use wtm_store::{Paths, Receipt};

/// The commit marker of an installed artifact tree (§5 rule 3).
pub const RECEIPT: &str = wtm_store::receipt::RECEIPT;

/// Locates the committed tree of an artifact.
pub trait ArtifactTrees: Send + Sync {
    /// The root of `artifact`'s committed tree, if it is installed.
    fn root(&self, artifact: &ArtifactRef) -> Option<UnixPath>;

    /// Where the tree would be (for messages); `None` when the source has no fixed place.
    fn expected(&self, _artifact: &ArtifactRef) -> Option<PathBuf> {
        None
    }
}

/// The store's installed trees under one data root (WP-1.1's `wtm_store::Paths`).
#[derive(Debug, Clone)]
pub struct StoreTrees {
    paths: Paths,
}

impl StoreTrees {
    /// The store under the data root `data`.
    pub fn new(data: impl Into<PathBuf>) -> StoreTrees {
        StoreTrees {
            paths: Paths::custom(data),
        }
    }

    /// The store of `paths`.
    pub fn from_paths(paths: Paths) -> StoreTrees {
        StoreTrees { paths }
    }

    pub fn data(&self) -> &Path {
        self.paths.data()
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    /// `Paths::artifact_dir`: `<data>/artifacts/<kind>/<name>-<sha8>` (whether or not it exists).
    pub fn path_for(&self, a: &ArtifactRef) -> PathBuf {
        self.paths.artifact_dir(a)
    }
}

/// `<data>/artifacts/<kind>/<name>-<sha8>` (`Paths::artifact_dir`): the name already carries the
/// version (`sikarugir-11.0_1-67e29fb3`, ARCHITECTURE Appendix A).
pub fn store_path(data: &Path, a: &ArtifactRef) -> PathBuf {
    Paths::custom(data).artifact_dir(a)
}

/// Whether `dir` holds the committed tree of exactly `a`: its receipt parses and names the build.
pub fn is_committed(dir: &Path, a: &ArtifactRef) -> bool {
    matches!(
        Receipt::read(dir),
        Ok(Some(r)) if r.artifact.id == a.id && r.artifact.sha256 == a.sha256
    )
}

impl ArtifactTrees for StoreTrees {
    fn root(&self, a: &ArtifactRef) -> Option<UnixPath> {
        let p = self.path_for(a);
        if is_committed(&p, a) {
            UnixPath::new(p).ok()
        } else {
            None
        }
    }

    fn expected(&self, a: &ArtifactRef) -> Option<PathBuf> {
        Some(self.path_for(a))
    }
}

/// Trees from a closure (tests, `DevArtifacts`).
pub struct FnTrees<F>(pub F);

impl<F> ArtifactTrees for FnTrees<F>
where
    F: Fn(&ArtifactRef) -> Option<UnixPath> + Send + Sync,
{
    fn root(&self, a: &ArtifactRef) -> Option<UnixPath> {
        (self.0)(a)
    }
}

impl<F> std::fmt::Debug for FnTrees<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FnTrees")
    }
}

/// Test support: writes the `receipt.toml` of `a` into `dir`, as the store's commit does last.
#[cfg(test)]
pub(crate) fn mark_committed(dir: &Path, a: &ArtifactRef) {
    use wtm_model::{Digest, Provenance, SourceStatus, Verification};
    use wtm_store::{ReceiptSource, TreeSummary};
    std::fs::create_dir_all(dir).unwrap();
    Receipt {
        schema: Receipt::SCHEMA,
        artifact: a.clone(),
        kind: a.id.kind(),
        installed_at: 1_793_600_000,
        catalog_rev: None,
        source: ReceiptSource::ImportLocal,
        archive_size: 1,
        unix_arch: None,
        tree: TreeSummary {
            files: 0,
            dirs: 0,
            symlinks: 0,
            size: 0,
            manifest_sha256: Digest([0; 32]),
        },
        provenance: Provenance {
            urls: Vec::new(),
            verification: Verification::Tofu,
            first_seen: None,
            licence: "test".into(),
            source: SourceStatus::Missing {
                note: "test".into(),
            },
            redistributable: false,
        },
        transform: None,
    }
    .write(dir)
    .unwrap();
}

/// Test support: removes a receipt [`mark_committed`] wrote.
#[cfg(test)]
pub(crate) fn unmark(dir: &Path) {
    std::fs::remove_file(dir.join(RECEIPT)).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ArtifactId, Digest};

    fn r(id: &str) -> ArtifactRef {
        ArtifactRef {
            id: ArtifactId::new(id).unwrap(),
            version: "1".into(),
            sha256: Digest([0xab; 32]),
        }
    }

    #[test]
    fn store_trees_need_a_receipt_for_the_same_build() {
        let d = tempfile::tempdir().unwrap();
        let t = StoreTrees::new(d.path());
        let a = r("runtime/sikarugir-11.0_1");
        let p = t.path_for(&a);
        assert_eq!(
            p,
            d.path()
                .join("artifacts/runtimes/sikarugir-11.0_1-abababab")
        );
        assert_eq!(p, Paths::custom(d.path()).artifact_dir(&a));
        assert!(t.root(&a).is_none());
        std::fs::create_dir_all(&p).unwrap();
        assert!(t.root(&a).is_none(), "an unmarked tree is not committed");
        std::fs::write(p.join(RECEIPT), "").unwrap();
        assert!(t.root(&a).is_none(), "a receipt that does not parse");
        std::fs::remove_file(p.join(RECEIPT)).unwrap();
        let mut other = a.clone();
        other.sha256 = Digest([0xcd; 32]);
        mark_committed(&p, &other);
        assert!(t.root(&a).is_none(), "a receipt of another build");
        unmark(&p);
        mark_committed(&p, &a);
        assert_eq!(t.root(&a).unwrap().as_path(), p);
        assert_eq!(t.expected(&a), Some(p));
    }
}
