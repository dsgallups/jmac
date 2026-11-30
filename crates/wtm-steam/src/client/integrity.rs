//! The runtime fast-verify before each client start (ARCHITECTURE §9.6 "Runtime integrity"):
//! games in the Steam prefix run as the user and could write into the runtime, so before the
//! client starts, the runtime tree is checked against its install record.
//!
//! **Fast** means: the store's `receipt.toml` must name this runtime and the digest of its
//! `tree.sha256`; every manifest entry is `lstat`ed (type, size, link target, and no file newer
//! than `receipt.toml`, which the install transaction writes last); only the loader,
//! `wineserver` and `ntdll.so` are hashed. The full re-hash (every file, write bits, extra
//! entries) is `VerifyArtifact`'s, `wtm_store::TreeManifest::verify` (WP-1.1).
//!
//! The receipt and the manifest are WP-1.1's (`wtm_store::Receipt`, `wtm_store::TreeManifest`).
//! A runtime without a receipt (the `DevArtifacts` trees of development) cannot be verified;
//! [`IntegrityPolicy`] decides whether that is an error.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, InstalledRuntime};
use wtm_store::receipt::RECEIPT;
use wtm_store::{EntryKind, Receipt, TreeManifest};

/// Clock slack for "no file newer than the receipt" (APFS keeps nanoseconds; extraction may set
/// archive times, which are older anyway).
const MTIME_SLACK_S: i64 = 2;

/// What to do with a runtime that has no receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrityPolicy {
    /// A store runtime must have `receipt.toml` and `tree.sha256` (product).
    RequireReceipt,
    /// Unreceipted trees (development) are checked for presence only.
    AllowUnreceipted,
}

/// The fast-verify's result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IntegrityReport {
    /// The runtime had a receipt and manifest to verify against.
    pub receipt: bool,
    /// Manifest entries checked.
    pub entries: u32,
    /// Binaries hashed (loader, wineserver, ntdll).
    pub hashed: u32,
    /// Every difference found (empty = intact).
    pub problems: Vec<String>,
}

impl IntegrityReport {
    pub fn intact(&self) -> bool {
        self.problems.is_empty()
    }
}

/// `path` relative to `root`, after resolving symlinks inside the tree.
fn rel_resolved(root: &Path, path: &Path) -> Option<String> {
    let root = std::fs::canonicalize(root).ok()?;
    let p = std::fs::canonicalize(path).ok()?;
    p.strip_prefix(&root)
        .ok()
        .map(|r| r.to_string_lossy().into_owned())
}

fn store_err(rt: &InstalledRuntime, e: wtm_store::StoreError) -> CoreError {
    CoreError::integrity(format!("runtime {}: {e}", rt.spec.artifact.id))
}

/// Fast-verifies `rt` (blocking; see the module docs).
pub fn fast_verify(
    rt: &InstalledRuntime,
    policy: IntegrityPolicy,
) -> Result<IntegrityReport, CoreError> {
    let root = rt.root.as_path();
    let critical: Vec<PathBuf> = [&rt.loader, &rt.wineserver, &rt.ntdll]
        .iter()
        .map(|p| p.as_path().to_path_buf())
        .collect();
    let mut r = IntegrityReport::default();
    let receipt = Receipt::read(root).map_err(|e| store_err(rt, e))?;
    let receipt_meta = std::fs::metadata(root.join(RECEIPT));
    let (Some(receipt), Ok(receipt_meta)) = (receipt, receipt_meta) else {
        if policy == IntegrityPolicy::RequireReceipt {
            return Err(CoreError::integrity(format!(
                "runtime {} has no receipt to verify against ({})",
                rt.spec.artifact.id,
                root.display()
            )));
        }
        for c in &critical {
            if !c.is_file() {
                r.problems.push(format!("{}: missing", c.display()));
            }
        }
        return Ok(r);
    };
    r.receipt = true;
    if receipt.artifact != rt.spec.artifact {
        r.problems.push(format!(
            "{RECEIPT}: names {} ({}), not {} ({})",
            receipt.artifact.id,
            receipt.artifact.sha8(),
            rt.spec.artifact.id,
            rt.spec.artifact.sha8()
        ));
    }
    let manifest = TreeManifest::read(root).map_err(|e| store_err(rt, e))?;
    if manifest.digest() != receipt.tree.manifest_sha256 {
        r.problems.push(format!(
            "{}: not the manifest the receipt names",
            wtm_store::tree::MANIFEST
        ));
    }
    let newest_ok = receipt_meta.mtime() + MTIME_SLACK_S;
    for e in manifest.entries() {
        r.entries += 1;
        let rel = e.path.as_str();
        let p = root.join(rel);
        let meta = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => {
                r.problems.push(format!("{rel}: missing"));
                continue;
            }
        };
        match &e.kind {
            EntryKind::Dir if !meta.is_dir() => {
                r.problems.push(format!("{rel}: not a directory"));
            }
            EntryKind::Dir => {}
            EntryKind::File { size, .. } => {
                if !meta.file_type().is_file() {
                    r.problems.push(format!("{rel}: not a file"));
                } else if meta.len() != *size {
                    r.problems
                        .push(format!("{rel}: size {} (expected {size})", meta.len()));
                } else if meta.mtime() > newest_ok {
                    r.problems.push(format!("{rel}: modified after install"));
                }
            }
            EntryKind::Symlink { target } => match std::fs::read_link(&p) {
                Ok(t) if t.as_os_str() == target.as_str() => {}
                _ => r.problems.push(format!("{rel}: link changed")),
            },
        }
    }
    for c in &critical {
        let Some(rel) = rel_resolved(root, c) else {
            r.problems
                .push(format!("{}: missing or outside the runtime", c.display()));
            continue;
        };
        let Some(EntryKind::File { sha256, .. }) = manifest.get(&rel).map(|e| &e.kind) else {
            r.problems.push(format!("{rel}: not in tree.sha256"));
            continue;
        };
        let (got, _) = wtm_store::tree::sha256_file(c).map_err(|e| store_err(rt, e))?;
        r.hashed += 1;
        if got != *sha256 {
            r.problems.push(format!("{rel}: sha256 changed"));
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::ArtifactKind;
    use wtm_store::ReceiptSource;
    use wtm_testkit::fixtures;

    /// A runtime tree committed the way WP-1.1's installer commits one: files, then
    /// `tree.sha256`, then `receipt.toml` (last).
    fn receipted(t: &Path) -> InstalledRuntime {
        let rt = fixtures::sikarugir(&t.join("data"));
        let root = rt.root.as_path();
        for p in [&rt.loader, &rt.wineserver, &rt.ntdll] {
            std::fs::create_dir_all(p.as_path().parent().unwrap()).unwrap();
            std::fs::write(p.as_path(), format!("bin {}", p.as_str())).unwrap();
        }
        let manifest = TreeManifest::hash_tree(root, &|| false).unwrap();
        manifest.write(root).unwrap();
        receipt_for(&rt, &manifest).write(root).unwrap();
        rt
    }

    fn receipt_for(rt: &InstalledRuntime, manifest: &TreeManifest) -> Receipt {
        Receipt {
            schema: Receipt::SCHEMA,
            artifact: rt.spec.artifact.clone(),
            kind: ArtifactKind::Runtime,
            installed_at: 1_793_600_000,
            catalog_rev: None,
            source: ReceiptSource::ImportLocal,
            archive_size: 1,
            unix_arch: None,
            tree: manifest.summary(),
            provenance: rt.spec.provenance.clone(),
            transform: None,
        }
    }

    #[test]
    fn client_integrity_passes_an_intact_tree_and_names_damage() {
        let t = tempfile::tempdir().unwrap();
        let rt = receipted(t.path());
        let r = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(r.receipt && r.intact(), "{:?}", r.problems);
        assert_eq!(r.hashed, 3);
        assert!(r.entries >= 3);

        // Same size, different bytes: only the hash of a critical binary catches it.
        let ws = rt.wineserver.as_path();
        let len = std::fs::metadata(ws).unwrap().len() as usize;
        std::fs::write(ws, "x".repeat(len)).unwrap();
        let r = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(
            r.problems.iter().any(|p| p.contains("sha256 changed")),
            "{:?}",
            r.problems
        );
        // A grown file is caught by size.
        std::fs::write(rt.ntdll.as_path(), "longer than before, by far").unwrap();
        let r = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(
            r.problems.iter().any(|p| p.contains("size")),
            "{:?}",
            r.problems
        );
        // A removed file is missing.
        std::fs::remove_file(rt.loader.as_path()).unwrap();
        let r = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(
            r.problems.iter().any(|p| p.contains("missing")),
            "{:?}",
            r.problems
        );
    }

    #[test]
    fn client_integrity_catches_a_file_written_after_install() {
        let t = tempfile::tempdir().unwrap();
        let rt = receipted(t.path());
        // Backdate the receipt: every file now looks newer than the install.
        let receipt = rt.root.as_path().join(RECEIPT);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::open(&receipt)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let r = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(
            r.problems
                .iter()
                .any(|p| p.contains("modified after install")),
            "{:?}",
            r.problems
        );
    }

    /// The receipt binds the tree: a receipt of another artifact, or a `tree.sha256` rewritten
    /// to match tampered files, is named.
    #[test]
    fn client_integrity_checks_the_receipt_against_the_runtime_and_its_manifest() {
        let t = tempfile::tempdir().unwrap();
        let rt = receipted(t.path());
        let root = rt.root.as_path();

        let mut other = rt.clone();
        other.spec.artifact.sha256 = wtm_model::Digest([9; 32]);
        let r = fast_verify(&other, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(
            r.problems.iter().any(|p| p.contains("receipt.toml: names")),
            "{:?}",
            r.problems
        );

        // Tamper a binary, then rewrite the manifest over the tampered tree.
        std::fs::write(rt.wineserver.as_path(), b"patched").unwrap();
        let path = root.join(wtm_store::tree::MANIFEST);
        let mut perm = std::fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&path, perm).unwrap();
        std::fs::remove_file(&path).unwrap();
        TreeManifest::hash_tree(root, &|| false)
            .unwrap()
            .write(root)
            .unwrap();
        let r = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap();
        assert!(
            r.problems
                .iter()
                .any(|p| p.contains("not the manifest the receipt names")),
            "{:?}",
            r.problems
        );
    }

    #[test]
    fn client_integrity_policy_for_unreceipted_trees() {
        let t = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(&t.path().join("data"));
        let e = fast_verify(&rt, IntegrityPolicy::RequireReceipt).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Integrity);
        let r = fast_verify(&rt, IntegrityPolicy::AllowUnreceipted).unwrap();
        assert!(!r.receipt);
        assert_eq!(
            r.problems.len(),
            3,
            "binaries are missing: {:?}",
            r.problems
        );
        for p in [&rt.loader, &rt.wineserver, &rt.ntdll] {
            std::fs::create_dir_all(p.as_path().parent().unwrap()).unwrap();
            std::fs::write(p.as_path(), b"x").unwrap();
        }
        assert!(
            fast_verify(&rt, IntegrityPolicy::AllowUnreceipted)
                .unwrap()
                .intact()
        );
        // A corrupt receipt is an integrity error under either policy.
        std::fs::write(rt.root.as_path().join(RECEIPT), "schema = \"x\"").unwrap();
        for policy in [
            IntegrityPolicy::RequireReceipt,
            IntegrityPolicy::AllowUnreceipted,
        ] {
            let e = fast_verify(&rt, policy).unwrap_err();
            assert_eq!(e.kind, wtm_model::ErrorKind::Integrity, "{policy:?}");
        }
    }
}
