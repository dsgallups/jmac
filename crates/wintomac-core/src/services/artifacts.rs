//! Artifact services: list, install, import-local, verify, uninstall, the experimental toggle
//! (ARCHITECTURE §8).
//!
//! Owner: WP-1.1 (Team Store); in M3, WP-3.6 (Team Quality), which adds the Onboard job
//! ([`onboard`], contract-changes "Core: int/m3 before wave B" item 3). The store (`wtm-store`)
//! and the install transaction (`wtm-fetch`) do the work; this file turns them into jobs and DTOs.
//!
//! - **Store per data root.** Each call opens `wtm_store::Store` at the data root (SQLite open
//!   plus migrations, a few ms). The first open in a process runs the startup cleanup (§5 rule 3):
//!   staging leftovers, unmarked trees, interrupted journal rows.
//! - **Catalog.** The compiled-in catalog (`wtm_catalog::compiled`); M6's remote catalog will come
//!   through the `CatalogSource` seam.
//! - **Step 8.** [`prepare_hooks`] gathers the `PrepareHook`s before a job starts (a job body
//!   cannot borrow `Services`): the runtimes' template hook (WP-1.2's
//!   `services::prefix::template_hook`, contract-changes WP-1.1 item 2).
//! - **Jobs** are journaled in `state.sqlite` with their steps (§7.6).
//! - **Onboarding** ("Install the game engine", §8.3) is the `Onboard` job of the `onboard`
//!   submodule (WP-3.6): the onboarding set through the same install transaction, then the
//!   template and its canaries.
//! - **Events.** Every job that changes what is installed says so on the bus before it ends
//!   ([`announce`]): `ArtifactEvent::Installed` per artifact an install, an import or the
//!   onboarding committed, `Removed` after an uninstall, and the onboarding template's
//!   `Validated` report. The UI's artifact lists (`/welcome`, `/engines`) refetch on them
//!   (`artifactsRev`); without them `/welcome` sat at "Installing… 100%" after a finished
//!   onboarding (row 38 of the M3 sitting, fix/m3-ui-events).

use super::Services;
use crate::api::{
    ArtifactInstallResult, ArtifactState, ArtifactView, ImportLocalResult, JobIdDto, JobResult,
    PreviewItem, PreviewItemKind, RemovalResult, UninstallPreview, VerifyResult,
};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer, PrepareHook};
use wtm_model::catalog::Catalog;
use wtm_model::{
    ArtifactEvent, ArtifactId, ArtifactKind, ArtifactRef, Bytes, CoreError, CoreEvent, JobCx,
    JobKind, Millis, Tier, UnixPath,
};
use wtm_store::{IndexState, Installed, Paths, Referent, Store};

/// Runs blocking store work off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("store task: {e}")))?
}

fn catalog() -> Result<&'static Catalog, CoreError> {
    Ok(wtm_catalog::compiled()?.catalog())
}

pub(crate) fn paths(s: &Services) -> Paths {
    paths_of(&s.root)
}

pub(crate) fn paths_of(root: &crate::wiring::DataRoot) -> Paths {
    let kind = match root.kind {
        crate::wiring::DataKind::Production => wtm_store::DataKind::Production,
        crate::wiring::DataKind::Dev => wtm_store::DataKind::Dev,
        crate::wiring::DataKind::Custom => wtm_store::DataKind::Custom,
    };
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    Paths::new(root.data.clone(), kind, home)
}

/// Opens the store; the first open of a data root in this process runs the startup cleanup.
pub(crate) async fn open_store(s: &Services) -> Result<Arc<Store>, CoreError> {
    let paths = paths(s);
    blocking(move || open_store_at(paths)).await
}

/// [`open_store`] on a blocking thread's stack: the jobs journal opens its own store.
pub(crate) fn open_store_at(paths: Paths) -> Result<Arc<Store>, CoreError> {
    static CLEANED: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    let store = Store::open(paths)?;
    let root = store.paths().data().to_path_buf();
    let first = CLEANED
        .get_or_init(|| Mutex::new(BTreeSet::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(root);
    if first {
        // The compiled catalog's pins for this root, so the preflight's eviction runs from the
        // first job (contract-changes "M4: WP-4.10" R1); without them it evicts nothing.
        if let Err(e) = super::storage::register_pins(store.paths()) {
            tracing::warn!(error = %e, "storage: the catalog's pins are not registered");
        }
        store.startup_cleanup()?;
    }
    Ok(Arc::new(store))
}

/// The install transaction's step-8 hooks (§8.1), taken from `s` before a job starts: the
/// runtimes' template build (WP-1.2's `services::prefix::template_hook`, when a
/// `PrefixProcesses` is wired), and a renderer's derived flavour (`wtm_render::derive::
/// prepare_hook`, WP-4.1's `Derived` DXVK flip; M4 contracts C5, `None` until then).
pub(crate) fn prepare_hooks(s: &Services) -> Vec<Arc<dyn PrepareHook>> {
    super::prefix::template_hook(s)
        .into_iter()
        .chain(wtm_render::derive::prepare_hook())
        .collect()
}

/// An installer with the step-8 `hooks` ([`prepare_hooks`]); also `services::prefix`'s
/// `ensure_runtime` installs through it (contract-changes "M4: WP-4.7" request 3).
pub(crate) fn installer(
    store: Arc<Store>,
    hooks: &[Arc<dyn PrepareHook>],
) -> Result<Installer, CoreError> {
    let mut inst = Installer::new(store, Fetcher::new(FetchOptions::default())?);
    for h in hooks {
        inst = inst.with_hook(h.clone());
    }
    Ok(inst)
}

fn spec_of(c: &Catalog, id: &ArtifactId) -> Result<InstallSpec, CoreError> {
    InstallSpec::from_catalog(c, id)
        .ok_or_else(|| CoreError::not_found(format!("{id} is not in the catalog.")))
}

fn ms(started: Instant) -> Millis {
    Millis(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
}

/// Tells the job's subscribers what changed in the store (see the module docs, "Events"). A job
/// emits it before it returns, so the UI's list is refetched before the job reads as done.
pub(crate) fn announce(cx: &JobCx, e: ArtifactEvent) {
    cx.events.emit(CoreEvent::Artifact(e));
}

// ---- list -------------------------------------------------------------------------------------

pub(crate) async fn artifacts_list(s: &Services) -> Result<Vec<ArtifactView>, CoreError> {
    let store = open_store(s).await?;
    let c = catalog()?;
    blocking(move || list(&store, c)).await
}

fn tier_of(c: &Catalog, id: &ArtifactId) -> Option<Tier> {
    c.renderers
        .renderers
        .iter()
        .find(|r| r.artifact.as_ref() == Some(id))
        .map(|r| r.tier)
}

fn list(store: &Store, c: &Catalog) -> Result<Vec<ArtifactView>, CoreError> {
    let installed = store.installed()?;
    let requires = wtm_fetch::spec::requires(c);
    let referents = |r: &ArtifactRef| -> Result<u32, CoreError> {
        Ok(u32::try_from(store.referents(r, &requires)?.len()).unwrap_or(u32::MAX))
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for spec in InstallSpec::all(c) {
        let build = installed.iter().find(|i| i.artifact() == &spec.artifact);
        seen.insert(spec.artifact.clone());
        let (state, size) = match build {
            Some(i) => (
                match i.state {
                    IndexState::Installed => ArtifactState::Installed,
                    IndexState::Broken => ArtifactState::Broken,
                },
                Bytes(i.receipt.tree.size),
            ),
            None if store.is_locked(spec.id())? => {
                (ArtifactState::Installing, Bytes(spec.archive.size))
            }
            None if spec.user_fetched => (ArtifactState::UserFetched, Bytes(spec.archive.size)),
            None => (ArtifactState::Available, Bytes(spec.archive.size)),
        };
        out.push(ArtifactView {
            id: spec.artifact.id.clone(),
            kind: spec.kind(),
            version: spec.artifact.version.clone(),
            state,
            sha256: Some(spec.artifact.sha256),
            size: Some(size),
            licence: spec.provenance.licence.clone(),
            redistributable: spec.provenance.redistributable,
            tier: tier_of(c, spec.id()),
            onboarding: spec.onboarding,
            referents: if build.is_some() {
                referents(&spec.artifact)?
            } else {
                0
            },
        });
    }
    // Installed builds the catalog no longer pins (superseded builds, imports).
    for i in installed.iter().filter(|i| !seen.contains(i.artifact())) {
        let r = &i.receipt;
        out.push(ArtifactView {
            id: r.artifact.id.clone(),
            kind: r.kind,
            version: r.artifact.version.clone(),
            state: match (i.state, r.kind) {
                (IndexState::Broken, _) => ArtifactState::Broken,
                (_, ArtifactKind::Imported) => ArtifactState::UserImported,
                _ => ArtifactState::Installed,
            },
            sha256: Some(r.artifact.sha256),
            size: Some(Bytes(r.tree.size)),
            licence: r.provenance.licence.clone(),
            redistributable: r.provenance.redistributable,
            tier: tier_of(c, &r.artifact.id),
            onboarding: false,
            referents: referents(&r.artifact)?,
        });
    }
    Ok(out)
}

// ---- install ----------------------------------------------------------------------------------

pub(crate) async fn artifact_install(
    s: &Services,
    id: ArtifactId,
    refetch: bool,
) -> Result<JobIdDto, CoreError> {
    let spec = spec_of(catalog()?, &id)?;
    install_job(s, spec, refetch).await
}

/// [`artifact_install`]'s job for one spec (a test's spec is not in the compiled catalog).
async fn install_job(
    s: &Services,
    spec: InstallSpec,
    refetch: bool,
) -> Result<JobIdDto, CoreError> {
    let store = open_store(s).await?;
    let id = spec.id().clone();
    let kind = JobKind::InstallArtifact(id.clone());
    let label = super::jobs::titles::label(&s.root.data, &kind, format!("Installing {id}"));
    let hooks = prepare_hooks(s);
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let hooks = hooks.clone();
        let (store, spec) = (store.clone(), spec.clone());
        async move {
            let started = Instant::now();
            let inst = installer(store.clone(), &hooks)?;
            let journal = cx.job.map(|id| store.journal_handle(id));
            let mut req = InstallRequest::new(&spec);
            req.refetch = refetch;
            req.journal = journal.as_ref();
            let outcome = inst.install(req, &cx).await?;
            announce(
                &cx,
                ArtifactEvent::Installed {
                    artifact: outcome.installed.receipt.artifact.clone(),
                },
            );
            Ok(JobResult::ArtifactInstall(ArtifactInstallResult {
                artifact: outcome.installed.receipt.artifact.clone(),
                fetched: outcome.fetched,
                already_installed: outcome.already_installed,
                elapsed: ms(started),
            }))
        }
    });
    Ok(JobIdDto { job })
}

// ---- onboard ----------------------------------------------------------------------------------

/// "Install the game engine" (§8.3, CCR-1.9-1): the `JobKind::Onboard` job (the onboarding set,
/// then the template and its canaries), in [`onboard`]'s module (WP-3.6).
pub(crate) mod onboard;
pub(crate) use onboard::onboard;

// ---- import-local -----------------------------------------------------------------------------

pub(crate) async fn artifacts_import_local(
    s: &Services,
    dir: String,
) -> Result<JobIdDto, CoreError> {
    import_job(s, dir, InstallSpec::all(catalog()?)).await
}

/// [`artifacts_import_local`]'s job, adopting the folder's files that match `specs` (the
/// compiled catalog's; a test's own).
async fn import_job(
    s: &Services,
    dir: String,
    specs: Vec<InstallSpec>,
) -> Result<JobIdDto, CoreError> {
    let path = UnixPath::new(dir.as_str()).map_err(|e| CoreError::invalid_input(e.to_string()))?;
    if !path.as_path().is_dir() {
        return Err(CoreError::not_found(format!("{dir} is not a folder.")));
    }
    let store = open_store(s).await?;
    let kind = JobKind::ImportLocal(path.clone());
    let label = super::jobs::titles::label(
        &s.root.data,
        &kind,
        format!("Importing archives from {dir}"),
    );
    let hooks = prepare_hooks(s);
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let hooks = hooks.clone();
        let (store, path, specs) = (store.clone(), path.clone(), specs.clone());
        async move {
            let started = Instant::now();
            let inst = installer(store.clone(), &hooks)?;
            let report = wtm_fetch::import_local(&inst, &specs, path.as_path(), &cx).await?;
            for a in &report.imported {
                announce(
                    &cx,
                    ArtifactEvent::Installed {
                        artifact: a.clone(),
                    },
                );
            }
            let st = store.clone();
            let installed = blocking(move || Ok(st.installed()?.len())).await?;
            Ok(JobResult::ImportLocal(ImportLocalResult {
                imported: report.imported,
                skipped: u32::try_from(report.skipped.len()).unwrap_or(u32::MAX),
                unknown: report.unknown,
                installed: u32::try_from(installed).unwrap_or(u32::MAX),
                elapsed: ms(started),
            }))
        }
    });
    Ok(JobIdDto { job })
}

// ---- verify -----------------------------------------------------------------------------------

async fn verify_job(
    s: &Services,
    kind: JobKind,
    label: String,
    targets: Vec<Installed>,
) -> Result<JobIdDto, CoreError> {
    let store = open_store(s).await?;
    let label = super::jobs::titles::label(&s.root.data, &kind, label);
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let (store, targets) = (store.clone(), targets.clone());
        async move {
            let n = u16::try_from(targets.len()).unwrap_or(u16::MAX);
            let mut bad = Vec::new();
            for (i, t) in targets.iter().enumerate() {
                cx.check_cancelled()?;
                let step = u16::try_from(i + 1).unwrap_or(u16::MAX);
                cx.progress.step(step, n, t.artifact().id.as_str());
                let (store, r, cancel) = (store.clone(), t.artifact().clone(), cx.cancel.clone());
                let damage =
                    blocking(move || Ok(store.verify(&r, &move || cancel.is_cancelled())?)).await?;
                if !damage.is_empty() && !bad.contains(&t.artifact().id) {
                    bad.push(t.artifact().id.clone());
                }
            }
            Ok(JobResult::Verify(VerifyResult {
                checked: u32::try_from(targets.len()).unwrap_or(u32::MAX),
                bad,
            }))
        }
    });
    Ok(JobIdDto { job })
}

pub(crate) async fn artifact_verify(s: &Services, id: ArtifactId) -> Result<JobIdDto, CoreError> {
    let store = open_store(s).await?;
    let id2 = id.clone();
    let targets = blocking(move || Ok(store.installed_builds(&id2)?)).await?;
    if targets.is_empty() {
        return Err(CoreError::not_found(format!("{id} is not installed.")));
    }
    verify_job(
        s,
        JobKind::VerifyArtifact(id.clone()),
        format!("Verifying {id}"),
        targets,
    )
    .await
}

pub(crate) async fn artifacts_verify_all(s: &Services) -> Result<JobIdDto, CoreError> {
    let store = open_store(s).await?;
    let targets = blocking(move || Ok(store.installed()?)).await?;
    if targets.is_empty() {
        return Err(CoreError::not_found("No artifact is installed."));
    }
    verify_job(
        s,
        JobKind::VerifyAll,
        "Verifying all artifacts".into(),
        targets,
    )
    .await
}

// ---- uninstall --------------------------------------------------------------------------------

fn referent_item(r: &Referent) -> PreviewItem {
    let kind = match r {
        Referent::Prefix(_) => PreviewItemKind::Prefix,
        Referent::Template(_) => PreviewItemKind::Template,
        Referent::Requirer(_) => PreviewItemKind::Artifact,
        Referent::Recorded(wtm_store::RefKind::Export, _) => PreviewItemKind::Export,
        Referent::Recorded(..) => PreviewItemKind::Data,
    };
    PreviewItem {
        kind,
        label: r.to_string(),
        size: Bytes::ZERO,
        keep: true,
    }
}

pub(crate) async fn artifact_uninstall_preview(
    s: &Services,
    id: ArtifactId,
) -> Result<UninstallPreview, CoreError> {
    let store = open_store(s).await?;
    let c = catalog()?;
    blocking(move || {
        let requires = wtm_fetch::spec::requires(c);
        let builds = store.installed_builds(&id)?;
        if builds.is_empty() {
            return Err(CoreError::not_found(format!("{id} is not installed.")));
        }
        let mut items = Vec::new();
        let mut blockers = Vec::new();
        let mut referents = BTreeSet::new();
        for b in &builds {
            let plan = store.uninstall_plan(b.artifact(), &requires)?;
            items.push(PreviewItem {
                kind: PreviewItemKind::Artifact,
                label: format!("{} ({})", b.artifact().id, b.artifact().sha8()),
                size: plan.tree_size,
                keep: false,
            });
            if let Some((_, size)) = plan.archive {
                items.push(PreviewItem {
                    kind: PreviewItemKind::Archive,
                    label: format!("downloaded archive of {}", b.artifact().id),
                    size,
                    keep: false,
                });
            }
            referents.extend(plan.referents);
        }
        if !referents.is_empty() {
            blockers.push(format!(
                "Used by {}",
                referents
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        items.extend(referents.iter().map(referent_item));
        let total = items
            .iter()
            .filter(|i| !i.keep)
            .fold(Bytes::ZERO, |t, i| t.saturating_add(i.size));
        Ok(UninstallPreview {
            items,
            total,
            blockers,
        })
    })
    .await
}

pub(crate) async fn artifact_uninstall(
    s: &Services,
    id: ArtifactId,
) -> Result<JobIdDto, CoreError> {
    let store = open_store(s).await?;
    let c = catalog()?;
    let check = {
        let (store, id) = (store.clone(), id.clone());
        blocking(move || {
            let requires = wtm_fetch::spec::requires(c);
            let builds = store.installed_builds(&id)?;
            if builds.is_empty() {
                return Err(CoreError::not_found(format!("{id} is not installed.")));
            }
            for b in &builds {
                let refs = store.referents(b.artifact(), &requires)?;
                if !refs.is_empty() {
                    return Err(CoreError::from(wtm_store::StoreError::Referenced {
                        artifact: id.to_string(),
                        referents: refs.iter().map(ToString::to_string).collect(),
                    }));
                }
            }
            Ok(builds)
        })
    };
    let builds = check.await?;
    let kind = JobKind::UninstallArtifact(id.clone());
    let label = super::jobs::titles::label(&s.root.data, &kind, format!("Removing {id}"));
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let (store, builds, id) = (store.clone(), builds.clone(), id.clone());
        async move {
            let requires = wtm_fetch::spec::requires(c);
            let cancel = cx.cancel.clone();
            let removal = blocking(move || {
                let mut freed = Bytes::ZERO;
                let mut removed = 0u32;
                for b in &builds {
                    let r = store.uninstall(b.artifact(), &requires, &|| cancel.is_cancelled())?;
                    freed = freed.saturating_add(r.freed);
                    removed += u32::try_from(r.removed.len()).unwrap_or(0);
                }
                Ok(RemovalResult { removed, freed })
            })
            .await?;
            announce(&cx, ArtifactEvent::Removed { artifact: id });
            Ok(JobResult::Removal(removal))
        }
    });
    Ok(JobIdDto { job })
}

// ---- settings ---------------------------------------------------------------------------------

pub(crate) async fn experimental_set(s: &Services, enabled: bool) -> Result<(), CoreError> {
    let store = open_store(s).await?;
    blocking(move || Ok(store.set_experimental(enabled)?)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiring::{DataRoot, Seams};
    use wtm_model::ErrorKind;

    fn services(data: &std::path::Path) -> Services {
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(data.to_path_buf());
        s
    }

    /// contract-changes "M4: WP-4.10" R1: the first store opened on a root registers the compiled
    /// catalog's pins there, so the preflight's eviction never takes a pinned archive.
    #[test]
    fn opening_a_store_registers_the_catalogs_pins() {
        let t = tempfile::tempdir().unwrap();
        let paths = Paths::custom(t.path());
        assert!(wtm_store::space::pinned(paths.data()).is_none());
        open_store_at(paths.clone()).unwrap();
        let pins = wtm_store::space::pinned(paths.data()).expect("registered");
        let sik = catalog()
            .unwrap()
            .artifact_ref(&ArtifactId::new("runtime/sikarugir-11.0_1").unwrap())
            .unwrap();
        assert!(pins.contains(&sik.sha256));
    }

    #[tokio::test]
    async fn an_empty_store_lists_the_catalog_as_available() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        let list = artifacts_list(&s).await.unwrap();
        let c = catalog().unwrap();
        assert_eq!(list.len(), InstallSpec::all(c).len());
        assert!(list.iter().all(|a| !a.state.is_installed()));
        let sik = list
            .iter()
            .find(|a| a.id.as_str() == "runtime/sikarugir-11.0_1")
            .unwrap();
        assert_eq!(sik.state, ArtifactState::Available);
        assert!(sik.onboarding);
        assert_eq!(sik.size, Some(Bytes(167_322_744)));
        let vkd3d = list
            .iter()
            .find(|a| a.id.as_str() == "renderer/vkd3d-proton-macos-4.8-x86_64")
            .unwrap();
        assert_eq!(vkd3d.state, ArtifactState::UserFetched);
        assert_eq!(vkd3d.tier, Some(Tier::Experimental));
        assert_eq!(list.iter().filter(|a| a.onboarding).count(), 9);
    }

    #[tokio::test]
    async fn unknown_or_uninstalled_ids_are_refused_up_front() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        let unknown = ArtifactId::new("component/nope-1").unwrap();
        assert_eq!(
            artifact_install(&s, unknown, false).await.unwrap_err().kind,
            ErrorKind::NotFound
        );
        let sik = ArtifactId::new("runtime/sikarugir-11.0_1").unwrap();
        for e in [
            artifact_verify(&s, sik.clone()).await.unwrap_err(),
            artifacts_verify_all(&s).await.unwrap_err(),
            artifact_uninstall(&s, sik.clone()).await.unwrap_err(),
            artifact_uninstall_preview(&s, sik).await.unwrap_err(),
            artifacts_import_local(&s, "/nonexistent/dir".into())
                .await
                .unwrap_err(),
        ] {
            assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        }
        assert_eq!(
            artifacts_import_local(&s, "relative/dir".into())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );
    }

    #[tokio::test]
    async fn import_of_a_folder_without_archives_is_a_journaled_no_op() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("notes.txt"), b"x").unwrap();
        let s = services(&data);
        let job = artifacts_import_local(&s, src.to_string_lossy().into_owned())
            .await
            .unwrap();
        let done = s.jobs.wait(job.job).await.unwrap();
        match done.result {
            JobResult::ImportLocal(r) => {
                assert!(r.imported.is_empty());
                assert_eq!((r.unknown, r.installed, r.skipped), (1, 0, 0));
            }
            other => panic!("{other:?}"),
        }
        let store = open_store(&s).await.unwrap();
        experimental_set(&s, true).await.unwrap();
        assert!(store.experimental().unwrap());
    }

    /// Every event the bus carries, in order.
    fn record(s: &Services) -> Arc<Mutex<Vec<CoreEvent>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        s.bus
            .add(Arc::new(move |e: CoreEvent| sink.lock().unwrap().push(e)));
        seen
    }

    /// Runs `job` to its end; `want` is its one artifact event, on the bus before its `Finished`.
    async fn announced_before_the_end(
        s: &Services,
        seen: &Mutex<Vec<CoreEvent>>,
        job: JobIdDto,
        want: &dyn Fn(&ArtifactEvent) -> bool,
    ) {
        let done = tokio::time::timeout(std::time::Duration::from_secs(30), s.jobs.wait(job.job))
            .await
            .expect("the job ended");
        assert!(done.is_ok(), "{done:?}");
        let events = std::mem::take(&mut *seen.lock().unwrap());
        let at = |pred: &dyn Fn(&CoreEvent) -> bool| events.iter().position(pred);
        let announced = at(&|e| matches!(e, CoreEvent::Artifact(a) if want(a)))
            .unwrap_or_else(|| panic!("announced: {events:?}"));
        let finished = at(&|e| {
            matches!(e, CoreEvent::Job(wtm_model::JobEvent::Finished { job: j, .. }) if *j == job.job)
        })
        .unwrap_or_else(|| panic!("finished: {events:?}"));
        assert!(announced < finished, "before the job's end: {events:?}");
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, CoreEvent::Artifact(_)))
                .count(),
            1,
            "one artifact event per job here: {events:?}"
        );
    }

    /// The jobs besides the onboarding that change the store say so before they end (review of
    /// fix/m3-ui-events): `/engines` and an adopted `installArtifact` job on `/welcome` refetch
    /// the artifact list on these events.
    #[tokio::test]
    async fn install_import_and_uninstall_announce_the_change_before_the_job_ends() {
        use super::onboard::tests::{file_spec, keep_archive};
        use wtm_fetch::CatalogFile;
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let s = services(&data);
        let seen = record(&s);

        let installed = file_spec(
            "renderer/fake-1",
            b"installed bytes",
            CatalogFile::Renderers,
        );
        keep_archive(&data, b"installed bytes");
        let job = install_job(&s, installed.clone(), false).await.unwrap();
        announced_before_the_end(&s, &seen, job, &|e| {
            matches!(e, ArtifactEvent::Installed { artifact } if *artifact == installed.artifact)
        })
        .await;

        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("archive.bin"), b"imported bytes").unwrap();
        let imported = file_spec("renderer/fake-2", b"imported bytes", CatalogFile::Renderers);
        let job = import_job(
            &s,
            src.to_string_lossy().into_owned(),
            vec![installed.clone(), imported.clone()],
        )
        .await
        .unwrap();
        announced_before_the_end(&s, &seen, job, &|e| {
            matches!(e, ArtifactEvent::Installed { artifact } if *artifact == imported.artifact)
        })
        .await;

        let job = artifact_uninstall(&s, installed.id().clone())
            .await
            .unwrap();
        announced_before_the_end(
            &s,
            &seen,
            job,
            &|e| matches!(e, ArtifactEvent::Removed { artifact } if artifact == installed.id()),
        )
        .await;
        let left: Vec<ArtifactId> = open_store(&s)
            .await
            .unwrap()
            .installed()
            .unwrap()
            .iter()
            .map(|i| i.artifact().id.clone())
            .collect();
        assert_eq!(left, [imported.id().clone()]);
    }
}
