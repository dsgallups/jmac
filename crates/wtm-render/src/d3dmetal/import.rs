//! The D3DMetal import job (§8.4): mount read-only → check Apple's signature → validate the
//! layout → `ditto` into staging → check the copy is unmodified → commit to
//! `artifacts/imported/d3dmetal/<ver>-<sha8>/` with `License.rtf` → detach.

use super::dmg::{self, MountError, Mounted};
use super::layout::{self, Layout, LayoutError};
use super::signature::AppleSignature;
use crate::proc::{self, ToolError};
use crate::tree::{self, CommitError, RECEIPT_FILE, TREE_FILE};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{
    ArtifactId, ArtifactKind, ArtifactRef, CancellationToken, CoreError, Digest, ErrorKind,
    InstalledArtifact, Provenance, RendererId, SourceStatus, UnixPath, Verification,
};

/// `ditto` copies `redist/` and the notices unmodified (symlinks, modes and extended attributes
/// kept), as Apple's Read Me tells users to.
pub const DITTO: &str = "/usr/bin/ditto";
pub const DITTO_DEADLINE: Duration = Duration::from_secs(300);
/// The licence id the receipt records (`Provenance::licence`, §8.6).
pub const GPTK_LICENCE: &str = "LicenseRef-Apple-GPTK-EA18380";
/// `artifacts/imported/d3dmetal/`.
pub const IMPORT_DIR: &str = "d3dmetal";

/// Where an import goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPaths {
    /// `$DATA/artifacts`.
    pub artifacts: PathBuf,
    /// Scratch for the copy and the mount point. [`ImportPaths::under`] gives `$DATA/staging`;
    /// the product passes a held `Store::staging_dir()` root instead, so another process's
    /// start-up cleanup leaves a running import alone ([`crate::tree::new_staging`]).
    pub staging: PathBuf,
}

impl ImportPaths {
    /// The standard layout under a data root (§5).
    pub fn under(data_root: &Path) -> ImportPaths {
        ImportPaths {
            artifacts: data_root.join("artifacts"),
            staging: data_root.join("staging"),
        }
    }

    /// `artifacts/imported/d3dmetal`.
    pub fn imports(&self) -> PathBuf {
        self.artifacts
            .join(ArtifactKind::Imported.dir())
            .join(IMPORT_DIR)
    }
}

/// `receipt.toml` of an import (the commit marker, written last).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportReceipt {
    pub schema: u32,
    /// `imported/d3dmetal-<ver>`.
    pub id: ArtifactId,
    pub kind: ArtifactKind,
    /// The GPTK version (from the framework, else the DMG's name).
    pub version: String,
    /// `d3dmetal-<ver>`: the catalog's `d3dmetal` renderer on this import.
    pub renderer: RendererId,
    pub dmg_name: String,
    pub dmg_sha256: Digest,
    /// Unix seconds.
    pub imported_at: u64,
    pub framework_version: Option<String>,
    pub pe_dlls: Vec<String>,
    pub unix_links: Vec<String>,
    pub notices: Vec<String>,
    /// `UserImported`, `redistributable = false`, verified `codesign-anchor-apple` (§8.4).
    pub provenance: Provenance,
}

/// A committed import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledImport {
    pub root: PathBuf,
    pub receipt: ImportReceipt,
}

impl InstalledImport {
    /// The import as the planner's `InstalledSet` lists it (kind `Imported`; the content address
    /// is the DMG's sha256).
    pub fn installed_artifact(&self) -> Option<InstalledArtifact> {
        Some(InstalledArtifact {
            artifact: ArtifactRef {
                id: self.receipt.id.clone(),
                version: self.receipt.version.clone(),
                sha256: self.receipt.dmg_sha256,
            },
            kind: ArtifactKind::Imported,
            root: UnixPath::new(&self.root).ok()?,
        })
    }
}

/// The result of an import job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub import: InstalledImport,
    /// The same DMG was already imported; nothing was copied.
    pub already: bool,
}

/// Why an import failed. Nothing is committed on any error; staging and the mount are cleaned up.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0}: no such file")]
    NotFound(PathBuf),
    #[error(transparent)]
    Mount(#[from] MountError),
    #[error("{path} is not signed by Apple: {detail}")]
    Signature { path: PathBuf, detail: String },
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error("ditto failed: {0}")]
    Copy(String),
    #[error("the copy differs from the DMG: {0}")]
    Modified(String),
    #[error(transparent)]
    Tool(#[from] ToolError),
    #[error(transparent)]
    Commit(#[from] CommitError),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("receipt: {0}")]
    Receipt(String),
    #[error("cancelled")]
    Cancelled,
}

impl From<ImportError> for CoreError {
    fn from(e: ImportError) -> CoreError {
        let (kind, msg) = match &e {
            ImportError::NotFound(_) => (ErrorKind::NotFound, "The GPTK disk image was not found."),
            ImportError::Mount(_) => (
                ErrorKind::InvalidInput,
                "The disk image could not be opened. Is it Apple's GPTK DMG?",
            ),
            ImportError::Signature { .. } => (
                ErrorKind::Integrity,
                "This D3DMetal is not signed by Apple, so jmac will not use it.",
            ),
            ImportError::Layout(_) => (
                ErrorKind::InvalidInput,
                "This GPTK has an unrecognised layout.",
            ),
            ImportError::Modified(_) | ImportError::Copy(_) => {
                (ErrorKind::Integrity, "Copying D3DMetal failed.")
            }
            ImportError::Tool(ToolError::Timeout { .. }) => {
                (ErrorKind::Timeout, "Importing D3DMetal took too long.")
            }
            ImportError::Cancelled => return CoreError::cancelled(),
            ImportError::Tool(_)
            | ImportError::Commit(_)
            | ImportError::Io { .. }
            | ImportError::Receipt(_) => (ErrorKind::Internal, "Importing D3DMetal failed."),
        };
        CoreError::new(kind, msg).with_detail(e.to_string())
    }
}

fn io_at(path: &Path) -> impl FnOnce(std::io::Error) -> ImportError + '_ {
    move |source| ImportError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// A version usable in ids and directory names: lowercase `[a-z0-9._+-]`, other runs → `-`.
pub fn sanitize_version(v: &str) -> String {
    let mut out = String::new();
    for c in v.trim().chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-') {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_owned();
    if out.is_empty() {
        "unknown".into()
    } else {
        out
    }
}

/// The steps an import reports (`step(n, of, label)`).
pub const STEPS: [&str; 5] = ["hash", "mount", "check", "copy", "commit"];

/// Imports `dmg` (§8.4). Blocking (minutes at most, every tool bounded); the core runs it in
/// `spawn_blocking`. Re-importing the same DMG returns the committed import with `already`.
pub fn import(
    dmg: &Path,
    paths: &ImportPaths,
    verifier: &dyn AppleSignature,
    cancel: Option<&CancellationToken>,
) -> Result<Imported, ImportError> {
    import_reporting(dmg, paths, verifier, cancel, &|_, _, _| {})
}

/// [`import`], reporting each of [`STEPS`] as it starts.
pub fn import_reporting(
    dmg: &Path,
    paths: &ImportPaths,
    verifier: &dyn AppleSignature,
    cancel: Option<&CancellationToken>,
    step: &(dyn Fn(u16, u16, &str) + Sync),
) -> Result<Imported, ImportError> {
    let of = STEPS.len() as u16;
    let report = |i: usize| step(i as u16 + 1, of, STEPS[i]);
    let check = || {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            Err(ImportError::Cancelled)
        } else {
            Ok(())
        }
    };
    if !dmg.is_file() {
        return Err(ImportError::NotFound(dmg.to_path_buf()));
    }
    let dmg_name = dmg
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("gptk.dmg")
        .to_owned();
    report(0);
    let dmg_sha256 = tree::sha256_file(dmg).map_err(io_at(dmg))?;
    // Already imported? (Idempotent: a resumed job finds its own result.)
    if let Some(found) = installed(paths)
        .into_iter()
        .find(|i| i.receipt.dmg_sha256 == dmg_sha256)
    {
        return Ok(Imported {
            import: found,
            already: true,
        });
    }
    check()?;

    fs::create_dir_all(&paths.staging).map_err(io_at(&paths.staging))?;
    let label = format!("d3dmetal-{}", dmg_sha256.sha8());
    let staging = tree::new_staging(&paths.staging, &label).map_err(io_at(&paths.staging))?;
    let mount_point = staging.with_extension("mnt");
    let result = (|| {
        report(1);
        let mounted = Mounted::attach(dmg, &mount_point)?;
        let vol = mounted.point().to_path_buf();
        check()?;
        // Structure first (cheap, and names what is missing), then Apple's signature.
        report(2);
        let layout = layout::validate(&vol)?;
        for rel in [layout::LIBD3DSHARED, layout::FRAMEWORK] {
            let p = vol.join(rel);
            verifier
                .verify(&p)
                .map_err(|detail| ImportError::Signature {
                    path: PathBuf::from(rel),
                    detail,
                })?;
        }
        check()?;
        report(3);
        ditto(&vol.join(layout::REDIST), &staging.join(layout::REDIST))?;
        for notice in
            std::iter::once(layout::LICENSE).chain(layout.notices.iter().map(String::as_str))
        {
            ditto(&vol.join(notice), &staging.join(notice))?;
        }
        // The copy must be the DMG's content, unmodified: same files, bytes and links.
        let want = tree::manifest(&vol.join(layout::REDIST), &[]).map_err(io_at(&vol))?;
        let got = tree::manifest(&staging.join(layout::REDIST), &[]).map_err(io_at(&staging))?;
        if want != got {
            let diff = want.iter().zip(&got).find(|(a, b)| a != b).map_or_else(
                || "a different number of entries".to_owned(),
                |(a, _)| a.0.clone(),
            );
            return Err(ImportError::Modified(diff));
        }
        let copied = layout::validate(&staging)?;
        mounted.detach()?;
        check()?;
        let version = sanitize_version(
            &layout
                .framework_version
                .clone()
                .or_else(|| dmg::version_from_name(&dmg_name))
                .unwrap_or_default(),
        );
        report(4);
        let receipt = make_receipt(&version, &dmg_name, dmg_sha256, &copied)?;
        let dest = paths
            .imports()
            .join(format!("{version}-{}", dmg_sha256.sha8()));
        let text = toml::to_string(&receipt).map_err(|e| ImportError::Receipt(e.to_string()))?;
        match tree::commit(&staging, &dest, &text) {
            // Another job imported the same DMG meanwhile: its commit stands.
            Err(CommitError::Exists(_)) => {
                if let Some(found) = installed(paths)
                    .into_iter()
                    .find(|i| i.receipt.dmg_sha256 == dmg_sha256)
                {
                    return Ok(Imported {
                        import: found,
                        already: true,
                    });
                }
                return Err(CommitError::Exists(dest).into());
            }
            other => other?,
        }
        Ok(Imported {
            import: InstalledImport {
                root: dest,
                receipt,
            },
            already: false,
        })
    })();
    // The mount (if still attached) was detached when `mounted` dropped; staging is gone on
    // success (renamed) and removed otherwise.
    let _ = tree::remove_tree(&staging);
    let _ = fs::remove_dir(&mount_point);
    result
}

fn ditto(from: &Path, to: &Path) -> Result<(), ImportError> {
    let out = proc::run(
        Path::new(DITTO),
        &[from.as_os_str(), to.as_os_str()],
        DITTO_DEADLINE,
    )?;
    if out.success {
        Ok(())
    } else {
        Err(ImportError::Copy(out.stderr.trim().to_owned()))
    }
}

fn make_receipt(
    version: &str,
    dmg_name: &str,
    dmg_sha256: Digest,
    layout: &Layout,
) -> Result<ImportReceipt, ImportError> {
    let bad = |e: wtm_model::IdError| ImportError::Receipt(e.to_string());
    Ok(ImportReceipt {
        schema: 1,
        id: ArtifactId::new(format!("imported/d3dmetal-{version}")).map_err(bad)?,
        kind: ArtifactKind::Imported,
        version: version.to_owned(),
        renderer: RendererId::new(format!("d3dmetal-{version}")).map_err(bad)?,
        dmg_name: dmg_name.to_owned(),
        dmg_sha256,
        imported_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        framework_version: layout.framework_version.clone(),
        pe_dlls: layout.pe_dlls.clone(),
        unix_links: layout.unix_links.clone(),
        notices: layout.notices.clone(),
        provenance: Provenance {
            urls: vec![],
            verification: Verification::CodesignAnchorApple,
            first_seen: None,
            licence: GPTK_LICENCE.into(),
            source: SourceStatus::UserImported {},
            redistributable: false,
        },
    })
}

/// Every committed import (a directory with a readable receipt), newest first.
pub fn installed(paths: &ImportPaths) -> Vec<InstalledImport> {
    let Ok(rd) = fs::read_dir(paths.imports()) else {
        return Vec::new();
    };
    let mut out: Vec<InstalledImport> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let text = fs::read_to_string(e.path().join(RECEIPT_FILE)).ok()?;
            let receipt: ImportReceipt = toml::from_str(&text).ok()?;
            // A receipt without its tree manifest is not a finished commit.
            e.path()
                .join(TREE_FILE)
                .is_file()
                .then_some(InstalledImport {
                    root: e.path(),
                    receipt,
                })
        })
        .collect();
    out.sort_by(|a, b| {
        b.receipt
            .imported_at
            .cmp(&a.receipt.imported_at)
            .then(a.root.cmp(&b.root))
    });
    out
}

/// The import in use: the newest.
pub fn current(paths: &ImportPaths) -> Option<InstalledImport> {
    installed(paths).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_sanitised() {
        assert_eq!(sanitize_version("3.0"), "3.0");
        assert_eq!(sanitize_version("4.0 beta 2"), "4.0-beta-2");
        assert_eq!(sanitize_version("4.0_Beta_3"), "4.0_beta_3");
        assert_eq!(sanitize_version("  (x) "), "x");
        assert_eq!(sanitize_version(""), "unknown");
        assert!(RendererId::new(format!("d3dmetal-{}", sanitize_version("4.0 beta 2"))).is_ok());
    }

    #[test]
    fn errors_map_to_core_kinds() {
        let k = |e: ImportError| CoreError::from(e).kind;
        assert_eq!(k(ImportError::NotFound("/x".into())), ErrorKind::NotFound);
        assert_eq!(
            k(ImportError::Signature {
                path: "a".into(),
                detail: "b".into()
            }),
            ErrorKind::Integrity
        );
        assert_eq!(
            k(ImportError::Layout(LayoutError { problems: vec![] })),
            ErrorKind::InvalidInput
        );
        assert!(CoreError::from(ImportError::Cancelled).is_cancellation());
    }

    #[test]
    fn a_missing_dmg_is_not_found() {
        let d = tempfile::tempdir().unwrap();
        let paths = ImportPaths::under(d.path());
        let e = import(
            &d.path().join("nope.dmg"),
            &paths,
            &super::super::Codesign::default(),
            None,
        )
        .unwrap_err();
        assert!(matches!(e, ImportError::NotFound(_)));
        assert!(installed(&paths).is_empty() && current(&paths).is_none());
    }
}
