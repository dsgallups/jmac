//! `artifacts import-local <dir>` (ARCHITECTURE §8.1 "Import from the spikes", MILESTONES
//! WP-1.1 task 5): walk a directory and adopt every file whose sha256 matches a catalog archive,
//! so development and tests never re-download.
//!
//! - Only files whose size equals some catalog archive's size are hashed (the rest are counted as
//!   `unknown` without reading them); the hashing runs on a few threads.
//! - A matching archive is cloned into `downloads/<sha256>.archive` (an APFS clone: no extra
//!   space) and goes through steps 3–8 of the install transaction.
//! - What is installed: the onboarding set (§8.3) and the components. Runtimes and renderers that
//!   the catalog installs on demand (dappermint, the native DXVK repack) and experimental,
//!   user-fetched archives (§10.2) are only kept in `downloads/`, so a later
//!   `artifacts install <id>` needs no network; they count as `skipped`.
//! - An archive whose build is installed already (of any kind) still goes through
//!   [`Installer::install`], which skips to step 8: the registered `PrepareHook`s run again, so a
//!   crash between steps 7 and 8 is repaired by the next import (a runtime gets its template).
//!   It counts as `skipped`.
//! - One artifact failing does not stop the others; the import then fails naming every failure.

use crate::error::{FetchError, Result};
use crate::install::{InstallRequest, Installer, clone_file};
use crate::spec::InstallSpec;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use wtm_model::{ArtifactRef, JobCx};
use wtm_store::IndexState;

/// How many installs an import runs at once.
pub const CONCURRENCY: usize = 3;

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportReport {
    /// Installed by this import.
    pub imported: Vec<ArtifactRef>,
    /// Matching archives that needed no install: installed already, or kept for later.
    pub skipped: Vec<ArtifactRef>,
    /// Of `skipped`: kept in `downloads/` only (on-demand or experimental).
    pub cached: Vec<ArtifactRef>,
    /// Files whose sha256 is in no catalog entry.
    pub unknown: u32,
}

/// Regular files under `dir` (symlinks are not followed), with their sizes.
pub fn walk_files(dir: &Path) -> Result<Vec<(PathBuf, u64)>> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0u32)];
    while let Some((d, depth)) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| FetchError::io(&d, e))?;
        for e in rd {
            let e = e.map_err(|e| FetchError::io(&d, e))?;
            let p = e.path();
            let m = std::fs::symlink_metadata(&p).map_err(|e| FetchError::io(&p, e))?;
            if m.is_dir() {
                if depth < 16 {
                    stack.push((p, depth + 1));
                }
            } else if m.is_file() {
                out.push((p, m.len()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Hashes `files` on a few threads; `None` for a file that could not be read.
fn hash_all(
    files: Vec<PathBuf>,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Vec<Option<wtm_model::Digest>> {
    let n = files.len();
    let out = std::sync::Mutex::new(vec![None; n]);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 6)
        .min(n.max(1));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(p) = files.get(i) else { return };
                    if cancel() {
                        return;
                    }
                    if let Ok((d, _)) = wtm_store::tree::sha256_file(p) {
                        out.lock().unwrap_or_else(|p| p.into_inner())[i] = Some(d);
                    }
                }
            });
        }
    });
    out.into_inner().unwrap_or_else(|p| p.into_inner())
}

/// Adopts every catalog archive found under `dir`.
pub async fn import_local(
    installer: &Installer,
    specs: &[InstallSpec],
    dir: &Path,
    cx: &JobCx,
) -> Result<ImportReport> {
    let dir_owned = dir.to_path_buf();
    let files = tokio::task::spawn_blocking(move || walk_files(&dir_owned))
        .await
        .map_err(|e| FetchError::io(dir, std::io::Error::other(e.to_string())))??;
    let sizes: HashMap<u64, ()> = specs.iter().map(|s| (s.archive.size, ())).collect();
    let (candidates, others): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|(_, len)| sizes.contains_key(len));
    let mut report = ImportReport {
        unknown: u32::try_from(others.len()).unwrap_or(u32::MAX),
        ..ImportReport::default()
    };
    let paths: Vec<PathBuf> = candidates.into_iter().map(|(p, _)| p).collect();
    let cancel = cx.cancel.clone();
    let paths2 = paths.clone();
    let digests =
        tokio::task::spawn_blocking(move || hash_all(paths2, &move || cancel.is_cancelled()))
            .await
            .map_err(|e| FetchError::io(dir, std::io::Error::other(e.to_string())))?;
    cx.check_cancelled().map_err(|_| FetchError::Cancelled)?;

    // The first file per matching digest, in catalog order.
    let mut found: BTreeMap<usize, PathBuf> = BTreeMap::new();
    for (p, d) in paths.into_iter().zip(digests) {
        match d.and_then(|d| specs.iter().position(|s| s.archive.sha256 == d)) {
            Some(i) => {
                found.entry(i).or_insert(p);
            }
            None => report.unknown += 1,
        }
    }
    let mut to_install = std::collections::VecDeque::new();
    for (i, path) in found {
        cx.check_cancelled().map_err(|_| FetchError::Cancelled)?;
        let spec = &specs[i];
        let store = installer.store().clone();
        let r = spec.artifact.clone();
        let existing = tokio::task::spawn_blocking(move || store.installed_build(&r))
            .await
            .map_err(|e| FetchError::io(dir, std::io::Error::other(e.to_string())))??;
        // Installed already: the transaction skips to step 8 (the hooks), see the module docs.
        let installed = existing
            .as_ref()
            .is_some_and(|i| i.state == IndexState::Installed);
        if !installed && !spec.installed_by_import() {
            let store = installer.store().clone();
            let (src, r, size) = (path.clone(), spec.artifact.clone(), spec.archive.size);
            let hex = spec.sha256().to_hex();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let archive = store.paths().download_archive(&hex);
                if !archive.exists() {
                    clone_file(&src, &archive)?;
                }
                Ok(store.register_archive(&r, size, "import-local")?)
            })
            .await
            .map_err(|e| FetchError::io(dir, std::io::Error::other(e.to_string())))??;
            report.skipped.push(spec.artifact.clone());
            report.cached.push(spec.artifact.clone());
            continue;
        }
        to_install.push_back((i, path));
    }

    // Install a few at a time: the big runtimes decompress on one core each.
    let mut set = tokio::task::JoinSet::new();
    let mut failures = Vec::new();
    let mut imported = Vec::new();
    while !to_install.is_empty() || !set.is_empty() {
        while set.len() < CONCURRENCY
            && let Some((i, path)) = to_install.pop_front()
        {
            let (inst, spec, cx) = (installer.clone(), specs[i].clone(), cx.clone());
            set.spawn(async move {
                let mut req = InstallRequest::new(&spec);
                req.adopt = Some(&path);
                let r = inst.install(req, &cx).await;
                (i, r)
            });
        }
        let Some(joined) = set.join_next().await else {
            break;
        };
        let (i, r) =
            joined.map_err(|e| FetchError::io(dir, std::io::Error::other(e.to_string())))?;
        let spec = &specs[i];
        match r {
            Ok(o) if o.already_installed => report.skipped.push(spec.artifact.clone()),
            Ok(_) => imported.push(i),
            Err(FetchError::Cancelled) => return Err(FetchError::Cancelled),
            Err(e) if e.is_disk_full() => return Err(e),
            Err(e) => failures.push(format!("{}: {e}", spec.id())),
        }
    }
    imported.sort_unstable();
    report.imported = imported
        .into_iter()
        .map(|i| specs[i].artifact.clone())
        .collect();
    if !failures.is_empty() {
        return Err(FetchError::Archive {
            path: dir.to_path_buf(),
            why: format!(
                "{} imported, {} failed: {}",
                report.imported.len(),
                failures.len(),
                failures.join("; ")
            ),
        });
    }
    Ok(report)
}
