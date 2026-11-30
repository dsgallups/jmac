//! The install transaction (ARCHITECTURE §8.1, job `InstallArtifact`).
//!
//! | Step | Action | A crash here leaves |
//! |---|---|---|
//! | 1 reserve | the artifact's lock; free space ≥ archive + 1.2 × unpacked + the 5 GB reserve | nothing |
//! | 2 fetch | `downloads/<sha256>.part` (resumable), or a clone of the archive `import-local` found | a resumable `.part` |
//! | 3 verify | size and sha256 equal the catalog | `.archive` |
//! | 4 pre-scan | [`crate::archive::scan`] | `.archive` |
//! | 5 extract | into `staging/<ulid>/tree`, modes masked | staging (wiped at start) |
//! | 6 post-verify | catalog paths exist, Mach-O arch, `tree.sha256` | staging |
//! | 7 commit | rename, no write bit anywhere, `receipt.toml` last | a complete artifact |
//! | 8 prepare | the registered [`PrepareHook`]s (runtimes: `BuildTemplate`) | an artifact without a template |
//!
//! Every step is idempotent, so "Resume" (and a rerun after a crash) simply runs the transaction
//! again: a kept `.archive` skips the download, a `.part` resumes it, a committed tree skips to
//! step 8. Each step ends with a failpoint (`install::<step>`) for the T2 chaos tests, and is
//! recorded in the jobs journal when the caller passes a journal row.
//!
//! The artifact's lock is held from step 1 through step 8, so an uninstall (or another install)
//! of the same artifact never removes the tree while a hook is using it. Store and file work runs
//! in `spawn_blocking`.

use crate::archive::{self, Source};
use crate::download::{Fetcher, sha256_blocking};
use crate::error::{FetchError, Result};
use crate::macho;
use crate::spec::InstallSpec;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_model::catalog::ArchiveFormat;
use wtm_model::{Bytes, CoreError, InstalledArtifact, JobCx, async_trait};
use wtm_store::locks::ResourceLock;
use wtm_store::receipt::ReceiptSource;
use wtm_store::{IndexState, Installed, JournalJob, Receipt, Store};

/// The number of steps of the transaction.
pub const STEPS: u16 = 8;

/// Step 8: work a domain registers for freshly installed artifacts (WP-1.2: `BuildTemplate` for
/// runtimes). It also runs when the artifact was already installed, so a crash between step 7
/// and step 8 is repaired by the next install or import. It must be idempotent.
///
/// It runs while the install holds the artifact's lock (`Store::lock_artifact`), so the tree
/// cannot be uninstalled under it; a hook must not take that lock itself (it would wait for its
/// own install).
#[async_trait]
pub trait PrepareHook: Send + Sync {
    /// A short name for logs and errors (`build-template`).
    fn name(&self) -> &str;
    /// Whether this hook prepares `artifact`.
    fn applies(&self, artifact: &InstalledArtifact) -> bool;
    async fn prepare(&self, artifact: &InstalledArtifact, cx: &JobCx) -> Result<(), CoreError>;
}

/// One install.
#[derive(Debug, Clone, Copy)]
pub struct InstallRequest<'a> {
    pub spec: &'a InstallSpec,
    /// Download the archive again even if `downloads/` keeps it (`artifacts install --refetch`).
    pub refetch: bool,
    /// An archive on disk to adopt instead of downloading (`import-local`); it is cloned into
    /// `downloads/` and verified like a download.
    pub adopt: Option<&'a Path>,
    /// Record each completed step in this journal row.
    pub journal: Option<&'a JournalJob>,
}

impl<'a> InstallRequest<'a> {
    pub fn new(spec: &'a InstallSpec) -> InstallRequest<'a> {
        InstallRequest {
            spec,
            refetch: false,
            adopt: None,
            journal: None,
        }
    }
}

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub installed: Installed,
    /// Bytes downloaded (0 when the archive was kept or adopted).
    pub fetched: Bytes,
    /// The build was installed already (steps 2–7 skipped).
    pub already_installed: bool,
    /// The build was broken and was repaired (modes re-applied, or reinstalled).
    pub repaired: bool,
}

/// Runs install transactions against one store.
#[derive(Clone)]
pub struct Installer {
    store: Arc<Store>,
    fetcher: Fetcher,
    hooks: Vec<Arc<dyn PrepareHook>>,
    lock_wait: Duration,
}

impl std::fmt::Debug for Installer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Installer")
            .field("store", &self.store)
            .field(
                "hooks",
                &self
                    .hooks
                    .iter()
                    .map(|h| h.name().to_owned())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// Runs blocking store work off the async threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| FetchError::io("install task", std::io::Error::other(e.to_string())))?
}

impl Installer {
    pub fn new(store: Arc<Store>, fetcher: Fetcher) -> Installer {
        Installer {
            store,
            fetcher,
            hooks: Vec::new(),
            lock_wait: wtm_store::store::ARTIFACT_LOCK_WAIT,
        }
    }

    /// Registers a step-8 hook.
    pub fn with_hook(mut self, hook: Arc<dyn PrepareHook>) -> Installer {
        self.hooks.push(hook);
        self
    }

    /// How long step 1 waits for another job holding the artifact (default 30 min).
    pub fn with_lock_wait(mut self, wait: Duration) -> Installer {
        self.lock_wait = wait;
        self
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn fetcher(&self) -> &Fetcher {
        &self.fetcher
    }

    /// Runs the transaction for `req.spec`.
    pub async fn install(&self, req: InstallRequest<'_>, cx: &JobCx) -> Result<InstallOutcome> {
        let spec = req.spec.clone();
        let store = self.store.clone();
        let paths = store.paths().clone();
        let hex = spec.sha256().to_hex();
        let archive_path = paths.download_archive(&hex);
        let step = |n: u16, label: &str| cx.progress.step(n, STEPS, label);
        let journal_id = req.journal.map(|j| j.id);
        let done = |n: u16, label: &'static str| {
            let store = store.clone();
            async move {
                match journal_id {
                    Some(id) => {
                        blocking(move || Ok(store.with_db(|db| db.job_step_done(id, n, label))?))
                            .await
                    }
                    None => Ok(()),
                }
            }
        };

        // ---- 1 reserve -------------------------------------------------------------------
        step(1, "reserve");
        let lock = {
            let (store, id, wait, cancel) = (
                store.clone(),
                spec.id().clone(),
                self.lock_wait,
                cx.cancel.clone(),
            );
            blocking(move || Ok(store.lock_artifact(&id, wait, &|| cancel.is_cancelled())?)).await?
        };
        let existing = {
            let (store, r) = (store.clone(), spec.artifact.clone());
            blocking(move || Ok(store.installed_build(&r)?)).await?
        };
        let mut repaired = false;
        // An intact tree that `--refetch` keeps: the archive is fetched and verified again, and
        // steps 4–7 are skipped.
        let mut intact = None;
        if let Some(i) = existing {
            match i.state {
                IndexState::Installed if !req.refetch => {
                    return self.finish(lock, i, Bytes::ZERO, true, false, cx).await;
                }
                IndexState::Installed => intact = Some(i),
                IndexState::Broken => {
                    let (s2, r, cancel) = (store.clone(), spec.artifact.clone(), cx.cancel.clone());
                    let fixed =
                        blocking(move || Ok(s2.repair_modes(&r, &move || cancel.is_cancelled())?))
                            .await?;
                    if fixed {
                        let (s2, r) = (store.clone(), spec.artifact.clone());
                        let i = blocking(move || {
                            s2.installed_build(&r)?.ok_or_else(|| {
                                FetchError::from(wtm_store::StoreError::NotInstalled(
                                    r.id.to_string(),
                                ))
                            })
                        })
                        .await?;
                        if !req.refetch {
                            return self.finish(lock, i, Bytes::ZERO, true, true, cx).await;
                        }
                        repaired = true;
                        intact = Some(i);
                    } else {
                        let (store, r) = (store.clone(), spec.artifact.clone());
                        blocking(move || Ok(store.remove_build(&r)?)).await?;
                        repaired = true;
                    }
                }
            }
        }
        let have_archive = {
            let (store, spec, refetch) = (store.clone(), spec.clone(), req.refetch);
            let (archive, part, meta) = (
                archive_path.clone(),
                paths.download_part(&hex),
                paths.download_part_meta(&hex),
            );
            blocking(move || {
                if refetch {
                    for p in [&archive, &part, &meta] {
                        wtm_store::fsutil::remove_tree(p)?;
                    }
                }
                let have_archive = archive.exists();
                let estimate = if have_archive {
                    Bytes(spec.estimate().0.saturating_sub(spec.archive.size))
                } else {
                    spec.estimate()
                };
                store.preflight(estimate)?;
                Ok(have_archive)
            })
            .await?
        };
        failpoint!("install::reserve");
        done(1, "reserve").await?;

        // ---- 2 fetch (or adopt) --------------------------------------------------------
        step(2, "fetch");
        let mut fetched = Bytes::ZERO;
        let mut source = ReceiptSource::Fetch;
        if let Some(src) = req.adopt {
            source = ReceiptSource::ImportLocal;
            if !have_archive {
                let (src, dst) = (src.to_path_buf(), archive_path.clone());
                blocking(move || clone_file(&src, &dst)).await?;
            }
        } else if !have_archive {
            let progress = cx.progress.clone();
            let f = self
                .fetcher
                .fetch(&spec.archive, &paths, &cx.cancel, &move |d, t| {
                    progress.bytes("fetch", d, Some(t))
                })
                .await?;
            fetched = Bytes(f.bytes);
        }
        failpoint!("install::fetch");
        done(2, "fetch").await?;

        // ---- 3 verify -------------------------------------------------------------------
        step(3, "verify");
        let (digest, size) = sha256_blocking(archive_path.clone()).await?;
        if size != spec.archive.size || digest != spec.archive.sha256 {
            let p = archive_path.clone();
            blocking(move || Ok(wtm_store::fsutil::remove_tree(&p)?)).await?;
            return Err(if size != spec.archive.size {
                FetchError::Size {
                    url: archive_path.display().to_string(),
                    got: size,
                    want: spec.archive.size,
                }
            } else {
                FetchError::Digest {
                    url: archive_path.display().to_string(),
                    got: digest.to_hex(),
                    want: spec.archive.sha256.to_hex(),
                }
            });
        }
        {
            let (store, r, key) = (store.clone(), spec.artifact.clone(), source.key());
            blocking(move || Ok(store.register_archive(&r, size, key)?)).await?;
        }
        failpoint!("install::verify");
        done(3, "verify").await?;
        if let Some(i) = intact {
            return self.finish(lock, i, fetched, true, repaired, cx).await;
        }

        // ---- 4–7 in one blocking task ---------------------------------------------------
        let (store2, spec2, cancel, progress) = (
            store.clone(),
            spec.clone(),
            cx.cancel.clone(),
            cx.progress.clone(),
        );
        let journal_steps: Arc<dyn Fn(u16, &'static str) -> Result<()> + Send + Sync> = match req
            .journal
        {
            Some(j) => {
                let (store, id) = (store.clone(), j.id);
                Arc::new(move |n, label| Ok(store.with_db(|db| db.job_step_done(id, n, label))?))
            }
            None => Arc::new(|_, _| Ok(())),
        };
        let archive_for_task = archive_path.clone();
        let installed = blocking(move || {
            let is_cancelled = || cancel.is_cancelled();
            let file_name = spec2.file_name();
            let src = Source {
                path: &archive_for_task,
                format: spec2.archive.format,
                file_name: &file_name,
                single_file_exec: spec2.unix_arch.is_some(),
                limits: spec2.limits(),
            };
            // 4 pre-scan
            progress.step(4, STEPS, "pre-scan");
            archive::scan(src, &is_cancelled)?;
            failpoint!("install::prescan");
            journal_steps(4, "pre-scan")?;

            // 5 extract
            progress.step(5, STEPS, "extract");
            let staging = store2.staging_dir()?;
            let total = spec2.archive.unpacked_size;
            let manifest = archive::extract(src, &staging.tree(), &is_cancelled, &mut |n| {
                progress.bytes("extract", n, total)
            })?;
            failpoint!("install::extract");
            journal_steps(5, "extract")?;

            // 6 post-verify
            progress.step(6, STEPS, "post-verify");
            post_verify(&spec2, &staging.tree())?;
            manifest.write(&staging.tree())?;
            failpoint!("install::post_verify");
            journal_steps(6, "post-verify")?;

            // 7 commit
            progress.step(7, STEPS, "commit");
            let receipt = Receipt {
                schema: Receipt::SCHEMA,
                artifact: spec2.artifact.clone(),
                kind: spec2.kind(),
                installed_at: wtm_store::fsutil::unix_now(),
                catalog_rev: spec2.catalog_rev.clone(),
                source,
                archive_size: spec2.archive.size,
                unix_arch: spec2.unix_arch,
                tree: manifest.summary(),
                provenance: spec2.provenance.clone(),
                transform: None,
            };
            let installed = store2.commit(&staging, &receipt)?;
            staging.discard()?;
            failpoint!("install::commit");
            journal_steps(7, "commit")?;
            Ok(installed)
        })
        .await?;
        self.finish(lock, installed, fetched, false, repaired, cx)
            .await
    }

    /// Step 8, then the outcome. The artifact's lock (`_lock`) is held until the hooks are done.
    async fn finish(
        &self,
        _lock: ResourceLock,
        installed: Installed,
        fetched: Bytes,
        already_installed: bool,
        repaired: bool,
        cx: &JobCx,
    ) -> Result<InstallOutcome> {
        cx.progress.step(8, STEPS, "prepare");
        let artifact = installed.installed_artifact()?;
        for h in &self.hooks {
            if h.applies(&artifact) {
                h.prepare(&artifact, cx)
                    .await
                    .map_err(|error| FetchError::Prepare {
                        hook: h.name().to_owned(),
                        error,
                    })?;
            }
        }
        failpoint!("install::prepare");
        Ok(InstallOutcome {
            installed,
            fetched,
            already_installed,
            repaired,
        })
    }
}

/// Step 6: every path the catalog names exists, and the Mach-O binaries are built for the
/// catalog's `unix_arch`.
pub fn post_verify(spec: &InstallSpec, tree: &Path) -> Result<()> {
    for (what, rel) in &spec.required {
        if fs::metadata(tree.join(rel.as_str())).is_err() {
            return Err(FetchError::Layout {
                what: what.clone(),
                path: rel.to_string(),
            });
        }
    }
    for (rel, want) in &spec.macho {
        let p = tree.join(rel.as_str());
        let found = macho::file_arches(&p).map_err(|e| FetchError::io(&p, e))?;
        match found {
            Some(a) if a.contains(want) => {}
            other => {
                return Err(FetchError::Arch {
                    path: rel.to_string(),
                    found: other.map_or_else(
                        || "not Mach-O".to_owned(),
                        |a| a.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(","),
                    ),
                    want: want.as_str().to_owned(),
                });
            }
        }
    }
    if spec.archive.format == ArchiveFormat::File {
        let p = tree.join(spec.file_name());
        if !p.is_file() {
            return Err(FetchError::Layout {
                what: "file".into(),
                path: spec.file_name(),
            });
        }
    }
    Ok(())
}

/// Copies (APFS-clones, where the volume allows) `src` to `dst` through a temporary sibling.
pub fn clone_file(src: &Path, dst: &Path) -> Result<()> {
    if let Some(dir) = dst.parent() {
        wtm_store::fsutil::ensure_dir(dir)?;
    }
    let tmp: PathBuf = wtm_store::fsutil::temp_sibling(dst);
    // std::fs::copy uses fclonefileat on macOS: a clone on the same APFS volume costs no space.
    if let Err(e) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(FetchError::io(src, e));
    }
    fs::rename(&tmp, dst).map_err(|e| FetchError::io(dst, e))?;
    Ok(())
}

#[cfg(test)]
mod tests;
