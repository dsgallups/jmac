//! Job services: pause, cancel, resume, wait, and the journal behind them (§7.6, §8.1).
//!
//! Owner: Core (WP-0.3; the journal, WP-3.7).
//!
//! - [`StoreJournal`] is the product's [`JobJournal`]: rows in `state.sqlite`, with the liveness
//!   lock `locks/job-<id>.lock` held while this process runs the job. The store opens at a job's
//!   first write, so a root that never ran one has none.
//! - [`StoreSpace`] is every job's `JobCx::space` (M4 contracts A10, C7): the store's
//!   `preflight_at` on a blocking thread. The store opens at the first preflight.
//! - [`job_resume`]: a job this process knows runs again; a row of an earlier run is re-created
//!   through the same service that first started it ([`restart`]), which takes over the row and
//!   its id. Each kind's steps are idempotent, and kept `.part` files and finished steps count.

use super::Services;
use crate::api::{JobDone, JobIdDto};
use crate::jobs::{JobJournal, JournaledJob, Resumed};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use wtm_model::{
    Bytes, CoreError, JobId, JobKind, JobState, SpaceCheck, SpaceShortfall, UnixPath, async_trait,
};
use wtm_store::{JournalJob, Paths, Store, StoreError};

/// The jobs journal in the data root's `state.sqlite`.
pub(crate) struct StoreJournal {
    paths: Paths,
    store: OnceLock<Arc<Store>>,
    /// The liveness locks of the jobs this process runs.
    held: Mutex<BTreeMap<JobId, JournalJob>>,
}

impl StoreJournal {
    pub(crate) fn new(paths: Paths) -> StoreJournal {
        StoreJournal {
            paths,
            store: OnceLock::new(),
            held: Mutex::new(BTreeMap::new()),
        }
    }

    fn store(&self) -> Result<&Arc<Store>, CoreError> {
        if let Some(s) = self.store.get() {
            return Ok(s);
        }
        let s = super::artifacts::open_store_at(self.paths.clone())?;
        Ok(self.store.get_or_init(|| s))
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<JobId, JournalJob>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl JobJournal for StoreJournal {
    fn begin(&self, kind: &JobKind, label: &str) -> Result<JobId, CoreError> {
        let job = self.store()?.journal_begin(kind, label, 0, None)?;
        let id = job.id;
        self.held().insert(id, job);
        Ok(id)
    }

    fn reopen(&self, id: JobId) -> Result<(), CoreError> {
        let job = self.store()?.journal_reopen(id)?;
        self.held().insert(id, job);
        Ok(())
    }

    fn running(&self, id: JobId, state: &JobState) {
        let r = self.store().and_then(|s| Ok(s.journal_running(id, state)?));
        if let Err(e) = r {
            tracing::warn!(error = %e, job = %id, "journal: a running state");
        }
    }

    fn finish(&self, id: JobId, state: &JobState) {
        let held = self.held().remove(&id);
        let r = self.store().and_then(|s| {
            let job = held.unwrap_or_else(|| s.journal_handle(id));
            Ok(s.journal_finish(job, state)?)
        });
        if let Err(e) = r {
            tracing::warn!(error = %e, job = %id, "journal: a job's last state");
        }
    }

    fn read_only(&self) -> bool {
        if let Some(s) = self.store.get() {
            return s.read_only();
        }
        // No store of its own yet (its open failed on the full disk, or no job ran): another
        // `Store` of this root may have seen `SQLITE_FULL` (no I/O to ask). Only then is the
        // store opened, so its recheck can turn the core writable again once space is free
        // (contract-changes "M4: WP-4.10" R3).
        wtm_store::Store::read_only_root(self.paths.data())
            && self.store().map_or(true, |s| s.read_only())
    }

    fn interrupted(&self) -> Vec<JournaledJob> {
        if !self.paths.state_db().is_file() {
            return Vec::new();
        }
        let rows = self
            .store()
            .and_then(|s| Ok(s.journal_interrupted()?))
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "journal: the interrupted rows");
                Vec::new()
            });
        rows.into_iter()
            .map(|r| JournaledJob {
                id: r.id,
                kind: r.kind,
                label: r.label,
                state: r.state,
            })
            .collect()
    }
}

/// The store's space preflight as a job's `SpaceCheck` (M4 contracts A10, C7): `preflight_at` of
/// WP-4.10's store on a blocking thread. A check that cannot run (the store does not open) does
/// not stop the job: it is logged and the job goes on, as before M4.
pub(crate) struct StoreSpace {
    paths: Paths,
}

impl StoreSpace {
    pub(crate) fn new(paths: Paths) -> StoreSpace {
        StoreSpace { paths }
    }
}

#[async_trait]
impl SpaceCheck for StoreSpace {
    async fn preflight_at(&self, path: &UnixPath, estimate: Bytes) -> Result<(), SpaceShortfall> {
        let (paths, at) = (self.paths.clone(), path.clone());
        let r = tokio::task::spawn_blocking(move || {
            let store = super::artifacts::open_store_at(paths).map_err(|e| e.message)?;
            match store.preflight_at(&at, estimate) {
                Ok(()) => Ok(Ok(())),
                Err(StoreError::NoSpace {
                    required,
                    available,
                }) => Ok(Err(SpaceShortfall {
                    required,
                    available,
                })),
                Err(e) => Err(e.to_string()),
            }
        })
        .await;
        match r {
            Ok(Ok(verdict)) => verdict,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, at = %path, "space preflight could not run");
                Ok(())
            }
            Err(e) => {
                tracing::warn!(error = %e, at = %path, "space preflight task failed");
                Ok(())
            }
        }
    }
}

/// Whether [`restart`] can re-create `kind` from what its row holds: the kinds whose service takes
/// no more than the row says. Anything else is the user's to start again, where they started it.
pub(crate) fn restartable(kind: &JobKind) -> bool {
    matches!(
        kind,
        JobKind::InstallArtifact(_)
            | JobKind::VerifyArtifact(_)
            | JobKind::VerifyAll
            | JobKind::ImportLocal(_)
            | JobKind::ImportGptk(_)
            | JobKind::BuildTemplate(_)
            | JobKind::Onboard
            | JobKind::SteamRefreshLibrary
            | JobKind::SteamInstall(_)
            | JobKind::SteamUpdate(_)
            | JobKind::SteamVerify(_)
    )
}

/// Starts `kind` again through its service. The job takes over the row claimed for it.
async fn restart(s: &Services, kind: JobKind) -> Result<JobIdDto, CoreError> {
    use super::{artifacts, d3dmetal, prefix, steam};
    match kind {
        JobKind::InstallArtifact(id) => artifacts::artifact_install(s, id, false).await,
        JobKind::VerifyArtifact(id) => artifacts::artifact_verify(s, id).await,
        JobKind::VerifyAll => artifacts::artifacts_verify_all(s).await,
        JobKind::ImportLocal(dir) => artifacts::artifacts_import_local(s, dir.to_string()).await,
        JobKind::ImportGptk(dmg) => d3dmetal::d3dmetal_import(s, dmg.to_string()).await,
        JobKind::BuildTemplate(runtime) => prefix::template_build(s, runtime.id, false).await,
        JobKind::Onboard => artifacts::onboard(s).await,
        JobKind::SteamRefreshLibrary => steam::steam_library_refresh(s).await,
        // The options are not in the row: the install record has them from the job's start.
        JobKind::SteamInstall(appid) | JobKind::SteamUpdate(appid) => {
            steam::steam_resume_install(s, appid).await
        }
        JobKind::SteamVerify(appid) => steam::steam_verify(s, appid).await,
        other => Err(CoreError::unsupported(format!(
            "{:?} can't be resumed here; start it again",
            other.tag()
        ))),
    }
}

pub(crate) async fn job_cancel(s: &Services, id: JobId) -> Result<(), CoreError> {
    s.jobs.cancel(id)
}

pub(crate) async fn job_pause(s: &Services, id: JobId) -> Result<(), CoreError> {
    s.jobs.pause(id)
}

pub(crate) async fn job_resume(s: &Services, id: JobId) -> Result<(), CoreError> {
    match s.jobs.resume(id)? {
        Resumed::Running => Ok(()),
        Resumed::FromRow(kind) => {
            let _claim = s.jobs.claim(kind.clone(), id);
            let job = restart(s, kind).await?;
            if job.job != id {
                // Another process took the row in between: the work runs, under its new id.
                tracing::warn!(job = %id, new = %job.job, "a resumed job did not keep its row");
            }
            Ok(())
        }
    }
}

pub(crate) async fn job_wait(s: &Services, id: JobId) -> Result<JobDone, CoreError> {
    s.jobs.wait(id).await
}

pub(crate) mod titles;

#[cfg(test)]
mod tests;
