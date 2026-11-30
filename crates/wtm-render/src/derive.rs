//! Derived artifacts (ARCHITECTURE §5 `derived/<transform>-<in8>/`, §8.3): deterministic
//! transforms of a verified, installed artifact. The one transform today is `builtin-stamp`:
//! the renderer's native DLLs that it loads as builtin (its `b` overrides), with Wine's builtin
//! stamp written in, laid out as its builtin flavour declares (`<dir>/x86_64-windows`,
//! `<dir>/i386-windows`) for a `WINEDLLPATH*` variable. The receipt records
//! `(transform, version, input sha, output sha)` per file.

use crate::resolve::{BUILTIN_STAMP, builtin_dlls, derived_dir_name, derived_id, dirs_for};
use crate::stamp::{StampError, stamp_in_place};
use crate::tree::{self, CommitError, RECEIPT_FILE};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use wtm_model::{ArtifactId, ArtifactRef, Bitness, Digest, RelPath, RendererId, RendererSpec};

/// Bumped whenever the transform's output for the same input changes.
pub const BUILTIN_STAMP_VERSION: u32 = 1;

/// One file of a derived tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedFile {
    /// Inside the input artifact.
    pub from: RelPath,
    /// Inside the derived artifact.
    pub to: RelPath,
    pub input_sha256: Option<Digest>,
    pub output_sha256: Option<Digest>,
}

/// What a transform will produce, before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedPlan {
    pub id: ArtifactId,
    pub transform: String,
    pub input: ArtifactRef,
    /// `derived/<dir_name>` under the artifacts root.
    pub dir_name: String,
    pub files: Vec<DerivedFile>,
}

/// `receipt.toml` of a derived artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedReceipt {
    pub schema: u32,
    pub id: ArtifactId,
    pub kind: String,
    pub transform: String,
    pub transform_version: u32,
    pub input: ArtifactRef,
    /// The renderer whose flavour this is.
    pub renderer: RendererId,
    #[serde(rename = "file")]
    pub files: Vec<DerivedFile>,
}

/// Why a derived artifact cannot be planned or built.
#[derive(Debug, thiserror::Error)]
pub enum DeriveError {
    #[error("{renderer}: {problem}")]
    Plan {
        renderer: RendererId,
        problem: String,
    },
    #[error("{path}: {source}")]
    Stamp {
        path: PathBuf,
        #[source]
        source: StampError,
    },
    #[error("{path}: missing from the input artifact")]
    MissingInput { path: PathBuf },
    #[error("{dest} holds a different derived tree ({detail})")]
    Conflict { dest: PathBuf, detail: String },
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
}

fn io_at(path: &Path) -> impl FnOnce(std::io::Error) -> DeriveError + '_ {
    move |source| DeriveError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Plans the `builtin-stamp` flavour of a renderer: for each bitness its builtin flavour declares,
/// each DLL it overrides `b`, from the native directory to the builtin one.
pub fn plan_builtin_stamp(spec: &RendererSpec) -> Result<DerivedPlan, DeriveError> {
    let plan_err = |problem: &str| DeriveError::Plan {
        renderer: spec.id.clone(),
        problem: problem.to_owned(),
    };
    let input = spec
        .artifact
        .clone()
        .ok_or_else(|| plan_err("no artifact to derive from"))?;
    let builtin = spec
        .pe_flavours
        .builtin
        .as_ref()
        .ok_or_else(|| plan_err("no builtin flavour"))?;
    if builtin.transform.as_deref() != Some(BUILTIN_STAMP) {
        return Err(plan_err(
            "the builtin flavour is not a builtin-stamp transform",
        ));
    }
    let native = spec
        .pe_flavours
        .native
        .as_ref()
        .ok_or_else(|| plan_err("no native flavour to stamp"))?;
    let dlls = builtin_dlls(spec);
    if dlls.is_empty() {
        return Err(plan_err("no `b` overrides name the DLLs to carry"));
    }
    let mut files = Vec::new();
    for b in [Bitness::X64, Bitness::X86] {
        let (Some(to_dir), Some(from_dir)) = (dirs_for(builtin, b), dirs_for(native, b)) else {
            continue;
        };
        for dll in &dlls {
            let file = if dll.contains('.') {
                dll.clone()
            } else {
                format!("{dll}.dll")
            };
            let rel = RelPath::new(file).map_err(|e| plan_err(&e.to_string()))?;
            files.push(DerivedFile {
                from: from_dir.join(&rel),
                to: to_dir.join(&rel),
                input_sha256: None,
                output_sha256: None,
            });
        }
    }
    if files.is_empty() {
        return Err(plan_err(
            "no bitness has both a native and a builtin directory",
        ));
    }
    let id = derived_id(&input.id, BUILTIN_STAMP).ok_or_else(|| plan_err("bad derived id"))?;
    Ok(DerivedPlan {
        id,
        transform: BUILTIN_STAMP.to_owned(),
        dir_name: derived_dir_name(&input, BUILTIN_STAMP),
        input,
        files,
    })
}

/// Builds and commits a planned derived artifact into `derived_root/<dir_name>` from the input
/// artifact installed at `input_root`, staging under `staging_root` (in the product, a held
/// `Store::staging_dir()` root: [`tree::new_staging`]). Idempotent: an existing
/// committed tree with the same receipt is returned as is; one with a different receipt is a
/// [`DeriveError::Conflict`].
pub fn build_derived(
    plan: &DerivedPlan,
    renderer: &RendererId,
    input_root: &Path,
    derived_root: &Path,
    staging_root: &Path,
) -> Result<DerivedReceipt, DeriveError> {
    let dest = derived_root.join(&plan.dir_name);
    let staging = tree::new_staging(staging_root, &plan.dir_name).map_err(io_at(staging_root))?;
    let result = (|| {
        let mut files = Vec::new();
        for f in &plan.files {
            let src = input_root.join(f.from.as_str());
            let mut bytes = match fs::read(&src) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(DeriveError::MissingInput { path: src });
                }
                Err(e) => return Err(io_at(&src)(e)),
            };
            let input_sha256 = Some(sha(&bytes));
            stamp_in_place(&mut bytes).map_err(|source| DeriveError::Stamp {
                path: src.clone(),
                source,
            })?;
            let out = staging.join(f.to.as_str());
            if let Some(p) = out.parent() {
                fs::create_dir_all(p).map_err(io_at(p))?;
            }
            fs::write(&out, &bytes).map_err(io_at(&out))?;
            files.push(DerivedFile {
                from: f.from.clone(),
                to: f.to.clone(),
                input_sha256,
                output_sha256: Some(sha(&bytes)),
            });
        }
        let receipt = DerivedReceipt {
            schema: 1,
            id: plan.id.clone(),
            kind: "derived".into(),
            transform: plan.transform.clone(),
            transform_version: BUILTIN_STAMP_VERSION,
            input: plan.input.clone(),
            renderer: renderer.clone(),
            files,
        };
        if let Some(existing) = read_receipt(&dest)? {
            if existing == receipt {
                return Ok(existing);
            }
            return Err(DeriveError::Conflict {
                dest: dest.clone(),
                detail: format!(
                    "committed for {} (transform v{}), now {} (v{})",
                    existing.renderer,
                    existing.transform_version,
                    receipt.renderer,
                    receipt.transform_version
                ),
            });
        }
        let text = toml::to_string(&receipt).map_err(|e| DeriveError::Receipt(e.to_string()))?;
        tree::commit(&staging, &dest, &text)?;
        Ok(receipt)
    })();
    // On success the staging dir was renamed away; on any other outcome it is removed.
    let _ = tree::remove_tree(&staging);
    result
}

/// The receipt of a committed derived tree, if `dir` holds one.
pub fn read_receipt(dir: &Path) -> Result<Option<DerivedReceipt>, DeriveError> {
    let p = dir.join(RECEIPT_FILE);
    match fs::read_to_string(&p) {
        Ok(t) => toml::from_str(&t)
            .map(Some)
            .map_err(|e| DeriveError::Receipt(format!("{}: {e}", p.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_at(&p)(e)),
    }
}

/// The install transaction's step-8 hook that builds a renderer's derived flavour (the
/// `Derived` DXVK flip, WP-1.3a item 1, CCR-0.5-1; M4 contracts C5): `services::artifacts`
/// registers whatever this returns with every install.
///
/// Stub, pre-declared by Core in M4 Wave 0: `None` (no hook, today's behaviour) until WP-4.1 lands
/// the flip together with its planner rule and catalog data.
pub fn prepare_hook() -> Option<std::sync::Arc<dyn wtm_fetch::PrepareHook>> {
    None
}

fn sha(bytes: &[u8]) -> Digest {
    use sha2::Digest as _;
    Digest(sha2::Sha256::digest(bytes).into())
}

#[cfg(test)]
mod tests;
