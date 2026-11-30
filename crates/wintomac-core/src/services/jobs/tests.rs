//! The journal over a real store: a job's id is its row's, and a row a dead process left comes
//! back through `subscribe` and resumes under its own id.

use crate::api::{CoreApi, JobResult};
use crate::wiring::{CoreConfig, DataRoot};
use crate::{Core, services};
use std::sync::Arc;
use wtm_model::{Count, ErrorKind, JobKind, JobState, NullSink, Progress, ProgressUnit, UnixPath};
use wtm_store::Store;

fn store_at(root: &std::path::Path) -> Arc<Store> {
    services::artifacts::open_store_at(services::artifacts::paths_of(&DataRoot::custom(
        root.to_path_buf(),
    )))
    .unwrap()
}

/// An empty folder to import from: a job that needs no network and no Wine.
fn empty_import(root: &std::path::Path) -> (String, JobKind) {
    let dir = root.join("nothing-here");
    std::fs::create_dir_all(&dir).unwrap();
    (
        dir.display().to_string(),
        JobKind::ImportLocal(UnixPath::new(&dir).unwrap()),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jobs_id_is_its_journal_row_and_the_row_ends_with_the_job() {
    let d = tempfile::tempdir().unwrap();
    let (dir, kind) = empty_import(d.path());
    let core = Core::new(CoreConfig::at(d.path()));
    let job = core.artifacts_import_local(dir).await.unwrap();
    core.job_wait(job.job).await.unwrap();
    let store = store_at(d.path());
    let row = store.journal_row(job.job).unwrap().expect("the job's row");
    assert_eq!(row.kind, kind);
    assert_eq!(row.state, JobState::Succeeded);
    assert!(store.journal_interrupted().unwrap().is_empty());
}

/// §7.6: the process died mid-job. The next start's cleanup turns the row `interrupted` (its
/// liveness lock is gone); `subscribe` lists it under the row's id; Resume re-creates the job from
/// the row, keeps the id, and the row ends `succeeded`.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_left_by_a_dead_process_resumes_under_its_own_id() {
    let d = tempfile::tempdir().unwrap();
    let (_, kind) = empty_import(d.path());
    // What `kill -9` leaves: a row still `running`, and its lock released by the kernel.
    // (`Store::open`, not `store_at`: a process cleans a root once, and this one is yet to.)
    let id = {
        let paths = services::artifacts::paths_of(&DataRoot::custom(d.path().to_path_buf()));
        let store = Store::open(paths).unwrap();
        let job = store.journal_begin(&kind, "Importing", 1, None).unwrap();
        let running = JobState::Running {
            step: 1,
            of: 1,
            progress: Progress {
                done: Count(0),
                total: None,
                unit: ProgressUnit::Items,
                phase: "import".into(),
            },
        };
        store.journal_state(&job, &running).unwrap();
        job.id
    };
    let core = Core::new(CoreConfig::at(d.path()));
    let snap = core.subscribe(Arc::new(NullSink)).await.unwrap();
    assert_eq!(snap.jobs.len(), 1, "{:?}", snap.jobs);
    assert_eq!(snap.jobs[0].id, id);
    assert_eq!(snap.jobs[0].label, "Importing");
    assert!(matches!(snap.jobs[0].state, JobState::Interrupted { .. }));

    core.job_resume(id).await.unwrap();
    let done = core.job_wait(id).await.unwrap();
    assert!(matches!(done.result, JobResult::ImportLocal(_)));
    assert_eq!(done.job, id);
    let store = store_at(d.path());
    assert_eq!(
        store.journal_row(id).unwrap().unwrap().state,
        JobState::Succeeded
    );
    assert_eq!(
        core.job_resume(id).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
}

/// A row nothing can re-create is closed, so it never asks for a Resume that cannot work.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_no_service_can_recreate_is_closed() {
    let d = tempfile::tempdir().unwrap();
    let kind = JobKind::SnapshotPrefix("g-x-67e29fb3".parse().unwrap());
    let store = store_at(d.path());
    let job = store.journal_begin(&kind, "Snapshot", 1, None).unwrap();
    let id = job.id;
    store
        .journal_finish(job, &JobState::Interrupted { error: None })
        .unwrap();
    let core = Core::new(CoreConfig::at(d.path()));
    let snap = core.subscribe(Arc::new(NullSink)).await.unwrap();
    assert!(snap.jobs.is_empty(), "{:?}", snap.jobs);
    assert_eq!(
        store.journal_row(id).unwrap().unwrap().state,
        JobState::Cancelled
    );
}

/// A root that never ran a job has no store, and a `subscribe` does not make one.
#[tokio::test(flavor = "multi_thread")]
async fn subscribing_to_an_empty_root_creates_nothing() {
    let d = tempfile::tempdir().unwrap();
    let core = Core::new(CoreConfig::at(d.path()));
    core.subscribe(Arc::new(NullSink)).await.unwrap();
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}

/// M4 contracts C7: every job's space check is the store's (`StoreSpace`); a shortfall carries
/// both numbers. (Only the shortfall: whether 1 MiB fits depends on the test volume's free
/// space, which the store's own tests inject.)
#[tokio::test(flavor = "multi_thread")]
async fn the_store_space_check_maps_a_shortfall() {
    use wtm_model::{Bytes, SpaceCheck};
    let d = tempfile::tempdir().unwrap();
    let space = services::jobs::StoreSpace::new(services::artifacts::paths_of(&DataRoot::custom(
        d.path().to_path_buf(),
    )));
    let at = UnixPath::new(d.path()).unwrap();
    let short = space
        .preflight_at(&at, Bytes::from_gib(1 << 20))
        .await
        .unwrap_err();
    assert!(short.required > short.available, "{short:?}");
}

/// M4 contracts C9: the product journal is never read-only on a fresh root, and the snapshot's
/// notices are the manager's.
#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_root_is_writable_and_has_no_notices() {
    let d = tempfile::tempdir().unwrap();
    let core = Core::new(CoreConfig::at(d.path()));
    let snap = core.subscribe(Arc::new(NullSink)).await.unwrap();
    assert!(snap.notices.is_empty());
}

/// M4 contracts C9 on the product's services: once the store is read-only, a writing job is
/// refused and `subscribe`'s snapshot carries the job manager's `CoreReadOnly` notice.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_only_core_shows_its_notice_in_the_snapshot() {
    use crate::wiring::Seams;
    let d = tempfile::tempdir().unwrap();
    let mut s = services::Services::for_tests(Seams::new());
    s.root = DataRoot::custom(d.path().to_path_buf());
    s.jobs.set_read_only(Arc::new(|| true));
    let (dir, _) = empty_import(d.path());
    let job = services::artifacts::artifacts_import_local(&s, dir)
        .await
        .unwrap();
    let e = s.jobs.wait(job.job).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoSpace);
    let snap = services::system::subscribe(&s, Arc::new(NullSink))
        .await
        .unwrap();
    let codes: Vec<_> = snap.notices.iter().map(|n| n.code).collect();
    assert_eq!(codes, [wtm_model::NoticeCode::CoreReadOnly]);
}
