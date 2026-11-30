//! `JobManager`: background jobs with cancellation, resume and ≤ 10 Hz progress coalescing
//! (ARCHITECTURE §3.3 "Async", §8.1, §16.3), ported from `spikes/toolchain`.
//!
//! A job is a re-runnable body (`Fn(JobCx) -> Future`): steps are idempotent (crash-only, §1.4),
//! so "Resume" simply runs the body again. Mapping of a body's result:
//! - `Ok(result)` → `Succeeded`, `JobEvent::Finished`;
//! - an error after cancellation (or `CoreError::cancelled()`) → `Cancelled`;
//! - after [`JobManager::pause`] → `Interrupted { error: None }`, resumable;
//! - a `NoSpace` error → `Interrupted { error }` (§5 "ENOSPC mid-job"), resumable;
//! - any other error → `Failed { error, retryable: kind.is_transient() }`.
//!
//! **Cancellation is cooperative.** A cancel or a pause fires the job's token and the body stops
//! itself: it ends the Wine it started, records what ran and returns, and only then does the job
//! leave `Running`. A body is never dropped at the token, because a dropped future runs none of
//! that (hard rule 6). [`STOP_GRACE`] bounds a body that hangs. A body that finishes its work
//! anyway has succeeded: what it did is done.
//!
//! **The journal.** With a [`JobJournal`] (the product core's: `state.sqlite`, §7.6, §8.1) a job's
//! id is its row's, its states and steps are recorded there, and a process that dies leaves the
//! row for the next start. [`JobManager::adopt`] lists those rows as `Interrupted` jobs with no
//! body; "Resume" on one returns its [`JobKind`] ([`Resumed::FromRow`]), and the service re-creates
//! the job, which takes over the row and keeps its id ([`JobManager::claim`]). FakeCore and the
//! unit tests run without a journal, on ids from 1.
//!
//! Progress reported through the job's `ProgressSink` updates the job's state at full rate but
//! reaches the bus at most every [`PROGRESS_MIN_INTERVAL`] per job; the last value is flushed
//! before the terminal event, so subscribers always see the final count.
//!
//! **Read-only core** (§5 "ENOSPC mid-job", M4 contracts C9). While the store is read-only after
//! `SQLITE_FULL` ([`JobJournal::read_only`], WP-4.10's `Store::read_only`), a job that [`writes`]
//! is refused: it starts and ends at once `Interrupted` with a `NoSpace` error, without running
//! its body, so "Resume" runs it once space is free. The first refusal raises
//! `NoticeCode::CoreReadOnly`, which the manager keeps in memory for `Snapshot.notices` (the
//! `notices` table cannot be written on a full disk) until the store turns writable again. A
//! storage purge only deletes, so it runs while read-only.
//!
//! **Labels and titles** (contract-changes "M4.5: polish" item 1). A job has a [`JobLabel`]: its
//! `label` names it as the core does (ids, paths), for the CLI's progress lines, the journal and
//! the logs; its `title` says it in plain words for the app's job rows and notifications (the
//! game's title, an artifact's catalog name, never an id). A step's title comes from
//! [`titles::step`]. A row adopted from an earlier run gets its title from the caller of
//! [`JobManager::adopt`].
//!
//! **Space** (M4 contracts A10, C7). Each job's `JobCx` carries the manager's
//! [`SpaceCheck`] (the store's preflight, `services::jobs::StoreSpace`), so a writing job asks
//! `cx.preflight_at(target, estimate)` before it writes.

use crate::api::{JobDone, JobResult, JobView};
use crate::events::EventBus;

pub(crate) mod titles;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;
use wtm_model::{
    CancellationToken, CoreError, CoreEvent, Count, ErrorKind, EventSink, GameId, JobCx, JobEvent,
    JobId, JobKind, JobKindTag, JobState, Millis, Notice, NoticeCode, NoticeLevel, Progress,
    ProgressObserver, ProgressSink, ProgressUnit, SpaceCheck,
};

/// Minimum interval between two `JobEvent::Progress` events of one job (~10 Hz).
pub const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);

/// Finished jobs kept for `snapshot()` and `wait()`; older ones are pruned.
pub const KEEP_FINISHED: usize = 200;

/// How long a cancelled or paused job's body gets to stop what it started. It outlasts the longest
/// step no body abandons, a redistributable's installer (`RedistHost::run`, at most 30 min in
/// `catalog/redists.toml`), plus the stop after it. Past it a hung body is dropped.
pub const STOP_GRACE: Duration = Duration::from_secs(35 * 60);

/// Ids of jobs the journal could not take: far above any row's, so they never meet one.
const UNJOURNALED_IDS: u32 = 0x8000_0000;

/// What a job is called: `label` as the core names it (the CLI's progress lines, the journal, the
/// logs), `title` in plain words (the app's job rows and notifications). A `&str` or `String` is a
/// label that is plain words already, used for both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLabel {
    pub label: String,
    pub title: String,
}

impl JobLabel {
    pub fn new(label: impl Into<String>, title: impl Into<String>) -> JobLabel {
        JobLabel {
            label: label.into(),
            title: title.into(),
        }
    }
}

impl From<String> for JobLabel {
    fn from(label: String) -> JobLabel {
        JobLabel {
            title: label.clone(),
            label,
        }
    }
}

impl From<&str> for JobLabel {
    fn from(label: &str) -> JobLabel {
        JobLabel::from(label.to_owned())
    }
}

/// One journal row as the manager needs it: what to list, and what to re-create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournaledJob {
    pub id: JobId,
    pub kind: JobKind,
    pub label: String,
    pub state: JobState,
}

/// Where jobs are recorded. The methods block: the manager calls them off the async workers.
pub trait JobJournal: Send + Sync + 'static {
    /// A new row for a job, held by this process until [`JobJournal::finish`]: its id is the job's.
    fn begin(&self, kind: &JobKind, label: &str) -> Result<JobId, CoreError>;
    /// Takes over an interrupted row, for a Resume; `Busy` when a live process runs it.
    fn reopen(&self, id: JobId) -> Result<(), CoreError>;
    /// The job's current `Running` state (its step); never overwrites a final state.
    fn running(&self, id: JobId, state: &JobState);
    /// The job's last state in this run (a final one, or `Interrupted`), letting the row go.
    fn finish(&self, id: JobId, state: &JobState);
    /// The rows interrupted by a pause, a full disk or a process that died. Reading never creates
    /// a store.
    fn interrupted(&self) -> Vec<JournaledJob>;
    /// Whether the store is read-only (after `SQLITE_FULL`): writing jobs are refused then (see
    /// the module docs). Cheap: no I/O. A journal without a store is never read-only.
    fn read_only(&self) -> bool {
        false
    }
}

/// Whether a job of `kind` writes (installs, prefixes, Steam files, exports, bundles): the kinds a
/// read-only core refuses. Scans and verifications only read, and a storage purge only deletes.
pub fn writes(kind: JobKindTag) -> bool {
    // A purge only deletes: it is how the user frees space from inside wintomac, so a read-only
    // core runs it (contract-changes "M4: WP-4.10" R3).
    !matches!(
        kind,
        JobKindTag::ScanGame
            | JobKindTag::VerifyArtifact
            | JobKindTag::VerifyAll
            | JobKindTag::StoragePurge
    )
}

/// The error a refused writing job ends with (`NoSpace`, so the job is `Interrupted` and
/// resumable).
pub fn read_only_error() -> CoreError {
    CoreError::new(
        ErrorKind::NoSpace,
        "jmac is read-only because the disk is full. Free some space, then resume.",
    )
}

/// A read-only probe that is not the journal's (FakeCore's `m4-readonly` scenario, tests).
pub type ReadOnlyProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// Whether a re-created job of kind `b` continues a row of kind `a`: the same kind, or the same
/// title's install, which comes back as an update once its files are there.
fn same_work(a: &JobKind, b: &JobKind) -> bool {
    use JobKind::{SteamInstall, SteamUpdate};
    match (a, b) {
        (SteamInstall(x) | SteamUpdate(x), SteamInstall(y) | SteamUpdate(y)) => x == y,
        _ => a == b,
    }
}

/// What [`JobManager::resume`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resumed {
    /// This process has the body: it is running again.
    Running,
    /// A row from an earlier run: the service re-creates it ([`JobManager::claim`]).
    FromRow(JobKind),
}

/// The job kinds [`JobManager::pause`] takes: a body that keeps what it fetched (`.part` files,
/// the depot state) and picks it up when it runs again. Anything else is cancelled, not paused.
pub fn pausable(kind: JobKindTag) -> bool {
    matches!(
        kind,
        JobKindTag::InstallArtifact
            | JobKindTag::Onboard
            | JobKindTag::SteamInstall
            | JobKindTag::SteamUpdate
    )
}

/// Runs a blocking journal call so it does not hold up the async workers around it (`start` and
/// `resume` are synchronous, and their callers are async).
fn off_the_workers<T>(f: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
        _ => f(),
    }
}

/// What a job body returns.
pub type JobFuture = Pin<Box<dyn Future<Output = Result<JobResult, CoreError>> + Send + 'static>>;
/// A job body. It may run more than once (resume), so it is `Fn`.
pub type JobBody = Arc<dyn Fn(JobCx) -> JobFuture + Send + Sync + 'static>;

type Outcome = Option<Result<JobDone, CoreError>>;

struct Entry {
    kind: JobKindTag,
    game: Option<GameId>,
    label: String,
    /// `JobLabel::title`.
    title: String,
    state: JobState,
    cancel: CancellationToken,
    /// `None` for a row of an earlier run ([`JobManager::adopt`]).
    body: Option<JobBody>,
    /// What to re-create; `Some` only for such a row.
    row: Option<JobKind>,
    pausing: bool,
    /// Paused for a running game ([`JobManager::pause_held`]): its `Interrupted` says so, until
    /// a resume, a cancel, a pause by hand or [`JobManager::unhold`].
    held: bool,
    outcome: watch::Sender<Outcome>,
}

struct Shared {
    bus: Arc<EventBus>,
    next: AtomicU32,
    jobs: Mutex<BTreeMap<JobId, Entry>>,
    journal: Option<Arc<dyn JobJournal>>,
    /// Rows waiting for the job a Resume re-creates: the next start of that kind takes the id.
    claims: Mutex<Vec<(JobKind, JobId)>>,
    /// Overrides the journal's [`JobJournal::read_only`].
    read_only: Mutex<Option<ReadOnlyProbe>>,
    /// Each job's `JobCx::space`.
    space: Mutex<Option<Arc<dyn SpaceCheck>>>,
    /// Notices kept in memory for `Snapshot.notices` (`CoreReadOnly`).
    notices: Mutex<Vec<Notice>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<JobId, Entry>> {
        self.jobs.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The journal, for a job that has a row.
    fn journal_of(&self, id: JobId) -> Option<Arc<dyn JobJournal>> {
        self.journal.clone().filter(|_| id.0 < UNJOURNALED_IDS)
    }

    fn set_state(&self, id: JobId, state: JobState) {
        if let Some(e) = self.lock().get_mut(&id) {
            e.state = state;
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A row waiting for its job ([`JobManager::claim`]).
pub struct Claim {
    shared: Arc<Shared>,
    id: JobId,
}

impl Drop for Claim {
    fn drop(&mut self) {
        lock(&self.shared.claims).retain(|(_, id)| *id != self.id);
    }
}

/// Starts and tracks jobs on the ambient tokio runtime.
#[derive(Clone)]
pub struct JobManager {
    shared: Arc<Shared>,
}

impl JobManager {
    pub fn new(bus: Arc<EventBus>) -> JobManager {
        JobManager::on(bus, None)
    }

    /// A manager whose jobs are recorded in `journal` (see the module docs).
    pub fn journaled(bus: Arc<EventBus>, journal: Arc<dyn JobJournal>) -> JobManager {
        JobManager::on(bus, Some(journal))
    }

    fn on(bus: Arc<EventBus>, journal: Option<Arc<dyn JobJournal>>) -> JobManager {
        JobManager {
            shared: Arc::new(Shared {
                bus,
                next: AtomicU32::new(1),
                jobs: Mutex::new(BTreeMap::new()),
                journal,
                claims: Mutex::new(Vec::new()),
                read_only: Mutex::new(None),
                space: Mutex::new(None),
                notices: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Every job's `JobCx` from now on carries `space` (the store's preflight).
    pub fn set_space(&self, space: Arc<dyn SpaceCheck>) {
        *lock(&self.shared.space) = Some(space);
    }

    /// Replaces the journal's read-only answer (FakeCore's `m4-readonly`, tests).
    pub fn set_read_only(&self, probe: ReadOnlyProbe) {
        *lock(&self.shared.read_only) = Some(probe);
    }

    /// Whether writing jobs are refused now (see the module docs). Once it answers `false`, a kept
    /// `CoreReadOnly` notice is dropped, so the banner goes with the state.
    pub fn read_only(&self) -> bool {
        let probe = lock(&self.shared.read_only).clone();
        let ro = match probe {
            Some(p) => p(),
            None => self.shared.journal.as_ref().is_some_and(|j| j.read_only()),
        };
        if !ro {
            lock(&self.shared.notices).retain(|n| n.code != NoticeCode::CoreReadOnly);
        }
        ro
    }

    /// Keeps `notice` for `Snapshot.notices` (once per code) and emits it the first time.
    pub fn raise(&self, notice: Notice) {
        let first = {
            let mut n = lock(&self.shared.notices);
            if n.iter().any(|x| x.code == notice.code) {
                false
            } else {
                n.push(notice.clone());
                true
            }
        };
        if first {
            self.shared.bus.emit(CoreEvent::Notice(notice));
        }
    }

    /// The notices kept in memory (`Snapshot.notices`). A kept `CoreReadOnly` is checked against
    /// the state first (a recheck at most every few seconds while read-only).
    pub fn notices(&self) -> Vec<Notice> {
        let read_only_kept = lock(&self.shared.notices)
            .iter()
            .any(|n| n.code == NoticeCode::CoreReadOnly);
        if read_only_kept {
            let _ = self.read_only();
        }
        lock(&self.shared.notices).clone()
    }

    /// The id of a new job: the row a Resume claimed for this kind, or a new row. A journal that
    /// fails costs the record, not the job: its id then comes from outside the rows' range.
    fn new_id(&self, kind: &JobKind, label: &str) -> JobId {
        let local = |n: u32| JobId(n);
        let Some(journal) = &self.shared.journal else {
            return local(self.shared.next.fetch_add(1, Ordering::Relaxed));
        };
        let claimed = {
            let mut claims = lock(&self.shared.claims);
            claims
                .iter()
                .position(|(k, _)| same_work(k, kind))
                .map(|i| claims.remove(i).1)
        };
        let r = off_the_workers(|| match claimed {
            Some(id) => journal.reopen(id).map(|()| id),
            None => journal.begin(kind, label),
        });
        r.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "a job runs without its journal row");
            local(UNJOURNALED_IDS + self.shared.next.fetch_add(1, Ordering::Relaxed))
        })
    }

    /// Registers and spawns a job; returns at once. Must be called inside a tokio runtime.
    pub fn start<F, Fut>(&self, kind: &JobKind, label: impl Into<JobLabel>, body: F) -> JobId
    where
        F: Fn(JobCx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<JobResult, CoreError>> + Send + 'static,
    {
        let body: JobBody = Arc::new(move |cx| Box::pin(body(cx)) as JobFuture);
        let JobLabel { label, title } = label.into();
        let id = self.new_id(kind, &label);
        let cancel = CancellationToken::new();
        let (outcome, _) = watch::channel(None);
        {
            let mut jobs = self.shared.lock();
            jobs.insert(
                id,
                Entry {
                    kind: kind.tag(),
                    game: kind.game(),
                    label: label.clone(),
                    title: title.clone(),
                    state: JobState::Queued,
                    cancel: cancel.clone(),
                    body: Some(body.clone()),
                    row: None,
                    pausing: false,
                    held: false,
                    outcome,
                },
            );
            prune(&mut jobs);
        }
        self.shared.bus.emit(CoreEvent::Job(JobEvent::Started {
            job: id,
            job_kind: kind.tag(),
            label,
            title,
            game: kind.game(),
        }));
        // A read-only core runs no writing body (the module docs): the job ends `Interrupted`,
        // keeping its body for the Resume.
        if writes(kind.tag()) && self.read_only() {
            self.raise(Notice {
                level: NoticeLevel::Error,
                code: NoticeCode::CoreReadOnly,
                message: read_only_error().message,
            });
            let refused: JobBody =
                Arc::new(|_cx| Box::pin(async { Err(read_only_error()) }) as JobFuture);
            self.spawn_run(id, refused, cancel);
            return id;
        }
        self.spawn_run(id, body, cancel);
        id
    }

    fn spawn_run(&self, id: JobId, body: JobBody, cancel: CancellationToken) {
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let observer = Arc::new(Coalescer::new(id, shared.clone()));
            let events: Arc<dyn EventSink> = shared.bus.clone();
            let space = lock(&shared.space).clone();
            let cx = JobCx::new(cancel.clone(), ProgressSink::new(observer.clone()), events)
                .with_job(shared.journal_of(id).map(|_| id))
                .with_space(space);
            let running = JobState::Running {
                step: 0,
                of: 0,
                progress: idle_progress(),
            };
            shared.set_state(id, running.clone());
            if let Some(journal) = shared.journal_of(id) {
                let _ = tokio::task::spawn_blocking(move || journal.running(id, &running)).await;
            }
            let mut fut = body(cx);
            let result = tokio::select! {
                r = &mut fut => r,
                () = cancel.cancelled() => {
                    match tokio::time::timeout(STOP_GRACE, &mut fut).await {
                        Ok(r) => r,
                        Err(_) => {
                            tracing::warn!(job = %id, "a cancelled job's body did not stop in time");
                            Err(CoreError::cancelled())
                        }
                    }
                }
            };
            observer.flush();
            let elapsed = Millis(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            finish(&shared, id, result, elapsed, cancel.is_cancelled()).await;
        });
    }

    /// Requests cancellation: the job ends once its body has stopped (the module docs). `NotFound`
    /// for an unknown id, `Conflict` once it has finished. An interrupted job is closed: `Cancelled`
    /// at once, with what it kept left for the next try.
    pub fn cancel(&self, id: JobId) -> Result<(), CoreError> {
        let closed = {
            let mut jobs = self.shared.lock();
            let e = jobs
                .get_mut(&id)
                .ok_or_else(|| CoreError::not_found(format!("No job {id}")))?;
            match e.state {
                JobState::Interrupted { .. } => {
                    e.state = JobState::Cancelled;
                    e.row = None;
                    e.held = false;
                    e.outcome.send_replace(Some(Err(CoreError::cancelled())));
                    true
                }
                _ if e.state.is_terminal() => {
                    return Err(CoreError::conflict(format!("Job {id} is not running")));
                }
                _ => {
                    e.pausing = false;
                    e.held = false;
                    e.cancel.cancel();
                    false
                }
            }
        };
        if closed {
            if let Some(journal) = self.shared.journal_of(id) {
                off_the_workers(|| journal.finish(id, &JobState::Cancelled));
            }
            self.shared
                .bus
                .emit(CoreEvent::Job(JobEvent::Cancelled { job: id }));
        }
        Ok(())
    }

    /// Stops a running job, keeping what it did: once its body has stopped it ends
    /// `Interrupted { error: None }` and [`JobManager::resume`] continues it (CCR-1.9-3). `Unsupported` for a kind that is not
    /// [`pausable`], `Conflict` when it is not running. A pause by hand: the job is not
    /// [`JobManager::pause_held`]'s any more.
    pub fn pause(&self, id: JobId) -> Result<(), CoreError> {
        self.pause_as(id, false)
    }

    /// [`JobManager::pause`] for a running game (storage's "Pause downloads while playing",
    /// decision 17): the job's `Interrupted` carries `held`, and so does its snapshot row, until
    /// it is resumed, cancelled, paused by hand or [`JobManager::unhold`]s it. `Conflict` while a
    /// cancel or a pause by hand is still settling: the user's own command wins, so a cancelled
    /// job ends `Cancelled` and is never held.
    pub fn pause_held(&self, id: JobId) -> Result<(), CoreError> {
        self.pause_as(id, true)
    }

    /// Lets go of a [`JobManager::pause_held`] job that nothing will resume by itself (its
    /// resume was refused): an interrupted one says so again, `Interrupted` without `held`.
    pub fn unhold(&self, id: JobId) {
        let restate = {
            let mut jobs = self.shared.lock();
            let Some(e) = jobs.get_mut(&id) else { return };
            let was = std::mem::replace(&mut e.held, false);
            match &e.state {
                JobState::Interrupted { error } if was => Some(error.clone()),
                _ => None,
            }
        };
        if let Some(error) = restate {
            self.shared.bus.emit(CoreEvent::Job(JobEvent::Interrupted {
                job: id,
                error,
                held: false,
            }));
        }
    }

    fn pause_as(&self, id: JobId, held: bool) -> Result<(), CoreError> {
        let mut jobs = self.shared.lock();
        let e = jobs
            .get_mut(&id)
            .ok_or_else(|| CoreError::not_found(format!("No job {id}")))?;
        if e.state.is_terminal() || matches!(e.state, JobState::Interrupted { .. }) {
            return Err(CoreError::conflict(format!("Job {id} is not running")));
        }
        if !pausable(e.kind) {
            return Err(CoreError::unsupported(format!(
                "{} can't be paused",
                e.title
            )));
        }
        if held {
            // The user's own command, still settling, wins over a pause for a game. A cancel in
            // flight (the token is cancelled and no pause asked for it) stays a cancel: the job
            // ends `Cancelled`, never held, so nothing brings it back by itself.
            if e.cancel.is_cancelled() && !e.pausing {
                return Err(CoreError::conflict(format!("Job {id} is being cancelled")));
            }
            // And nothing may resume the user's own pause by itself.
            if e.pausing && !e.held {
                return Err(CoreError::conflict(format!("Job {id} is already pausing")));
            }
        }
        e.pausing = true;
        e.held = held;
        e.cancel.cancel();
        Ok(())
    }

    /// Re-runs an `Interrupted` job from the start (its steps are idempotent), or says which job
    /// to re-create for a row of an earlier run. The row comes first: when it cannot be taken
    /// over, the job stays as it was.
    pub fn resume(&self, id: JobId) -> Result<Resumed, CoreError> {
        let kind = {
            let jobs = self.shared.lock();
            let e = jobs
                .get(&id)
                .ok_or_else(|| CoreError::not_found(format!("No job {id}")))?;
            if !matches!(e.state, JobState::Interrupted { .. }) {
                return Err(CoreError::conflict(format!("Job {id} is not interrupted")));
            }
            match (&e.body, &e.row) {
                (Some(_), _) => {}
                // The re-created job goes through `start`, which has the read-only guard.
                (None, Some(kind)) => return Ok(Resumed::FromRow(kind.clone())),
                (None, None) => {
                    return Err(CoreError::internal(format!("Job {id} has nothing to run")));
                }
            }
            e.kind
        };
        // A read-only core runs no writing body, a resumed one included (M4 contracts C9): the
        // job stays `Interrupted`, with its body, for a Resume once space is back.
        if writes(kind) && self.read_only() {
            self.raise(Notice {
                level: NoticeLevel::Error,
                code: NoticeCode::CoreReadOnly,
                message: read_only_error().message,
            });
            return Err(read_only_error());
        }
        if let Some(journal) = self.shared.journal_of(id) {
            off_the_workers(|| journal.reopen(id))?;
        }
        let run = {
            let mut jobs = self.shared.lock();
            jobs.get_mut(&id).and_then(|e| {
                let body = e.body.clone()?;
                e.cancel = CancellationToken::new();
                e.state = JobState::Queued;
                e.pausing = false;
                e.held = false;
                e.outcome.send_replace(None);
                Some((body, e.cancel.clone()))
            })
        };
        let (body, cancel) =
            run.ok_or_else(|| CoreError::internal(format!("Job {id} has nothing to run")))?;
        self.spawn_run(id, body, cancel);
        Ok(Resumed::Running)
    }

    /// Lists the rows earlier runs left interrupted that `restartable` can re-create; the rest are
    /// closed `Cancelled`, because nothing can ever resume them. `title` gives a row its plain
    /// words from its kind and label (the journal keeps only the label). Idempotent: the app runs
    /// it at each `subscribe`.
    pub fn adopt(
        &self,
        restartable: impl Fn(&JobKind) -> bool,
        title: impl Fn(&JobKind, &str) -> String,
    ) {
        let Some(journal) = self.shared.journal.clone() else {
            return;
        };
        for row in off_the_workers(|| journal.interrupted()) {
            // This process's own interrupted jobs have their bodies: `resume` runs those.
            if self.shared.lock().contains_key(&row.id) {
                continue;
            }
            if !restartable(&row.kind) {
                off_the_workers(|| journal.finish(row.id, &JobState::Cancelled));
                continue;
            }
            let title = title(&row.kind, &row.label);
            let mut jobs = self.shared.lock();
            jobs.entry(row.id).or_insert_with(|| Entry {
                kind: row.kind.tag(),
                game: row.kind.game(),
                title,
                label: row.label,
                state: row.state,
                cancel: CancellationToken::new(),
                body: None,
                row: Some(row.kind),
                pausing: false,
                held: false,
                outcome: watch::channel(None).0,
            });
        }
    }

    /// The next job of `kind` takes over row `id` (a Resume of a row of an earlier run). The
    /// returned guard drops the claim, so a re-creation that fails before its job starts leaves
    /// no claim behind for an unrelated job of that kind.
    pub fn claim(&self, kind: JobKind, id: JobId) -> Claim {
        lock(&self.shared.claims).push((kind, id));
        Claim {
            shared: self.shared.clone(),
            id,
        }
    }

    /// Waits until the job succeeds (its result), fails (its error), is cancelled
    /// (`CoreError::cancelled()`) or is interrupted (the interrupting error).
    pub async fn wait(&self, id: JobId) -> Result<JobDone, CoreError> {
        let mut rx = {
            let jobs = self.shared.lock();
            jobs.get(&id)
                .ok_or_else(|| CoreError::not_found(format!("No job {id}")))?
                .outcome
                .subscribe()
        };
        let outcome = rx
            .wait_for(Option::is_some)
            .await
            .map_err(|_| CoreError::internal(format!("Job {id} vanished")))?;
        match outcome.as_ref() {
            Some(r) => r.clone(),
            None => Err(CoreError::internal(format!("Job {id} has no outcome"))),
        }
    }

    /// The state of one job.
    pub fn state(&self, id: JobId) -> Option<JobState> {
        self.shared.lock().get(&id).map(|e| e.state.clone())
    }

    /// Every tracked job, oldest first (the snapshot a subscriber starts from).
    pub fn snapshot(&self) -> Vec<JobView> {
        self.shared
            .lock()
            .iter()
            .map(|(id, e)| JobView {
                id: *id,
                kind: e.kind,
                label: e.label.clone(),
                title: e.title.clone(),
                state: e.state.clone(),
                game: e.game.clone(),
                held: e.held && matches!(e.state, JobState::Interrupted { error: None }),
            })
            .collect()
    }
}

fn idle_progress() -> Progress {
    Progress {
        done: Count(0),
        total: None,
        unit: ProgressUnit::Items,
        phase: String::new(),
    }
}

fn prune(jobs: &mut BTreeMap<JobId, Entry>) {
    let finished: Vec<JobId> = jobs
        .iter()
        .filter(|(_, e)| e.state.is_terminal())
        .map(|(id, _)| *id)
        .collect();
    if finished.len() > KEEP_FINISHED {
        for id in &finished[..finished.len() - KEEP_FINISHED] {
            jobs.remove(id);
        }
    }
}

async fn finish(
    shared: &Shared,
    id: JobId,
    result: Result<JobResult, CoreError>,
    elapsed: Millis,
    was_cancelled: bool,
) {
    let (state, event, outcome) = {
        let jobs = shared.lock();
        let Some(e) = jobs.get(&id) else { return };
        match result {
            Err(_) if was_cancelled && e.pausing => (
                JobState::Interrupted { error: None },
                JobEvent::Interrupted {
                    job: id,
                    error: None,
                    held: e.held,
                },
                Err(CoreError::cancelled()),
            ),
            Ok(result) => (
                JobState::Succeeded,
                JobEvent::Finished { job: id, elapsed },
                Ok(JobDone {
                    job: id,
                    kind: e.kind,
                    elapsed,
                    result,
                }),
            ),
            Err(err) if was_cancelled || err.is_cancellation() => (
                JobState::Cancelled,
                JobEvent::Cancelled { job: id },
                Err(CoreError::cancelled()),
            ),
            Err(err) if err.kind == ErrorKind::NoSpace => (
                JobState::Interrupted {
                    error: Some(err.clone()),
                },
                JobEvent::Interrupted {
                    job: id,
                    error: Some(err.clone()),
                    held: false,
                },
                Err(err),
            ),
            Err(err) => {
                let retryable = err.kind.is_transient();
                (
                    JobState::Failed {
                        error: err.clone(),
                        retryable,
                    },
                    JobEvent::Failed {
                        job: id,
                        error: err.clone(),
                        retryable,
                    },
                    Err(err),
                )
            }
        }
    };
    if let Some(journal) = shared.journal_of(id) {
        let last = state.clone();
        let _ = tokio::task::spawn_blocking(move || journal.finish(id, &last)).await;
    }
    let mut event = event;
    {
        let mut jobs = shared.lock();
        if let Some(e) = jobs.get_mut(&id) {
            // `held` as it is now: a cancel or a pause by hand that came while the row was being
            // written let go of it, so the event must not say that the job waits for a game
            // (storage would resume it by itself).
            if let JobEvent::Interrupted { held, .. } = &mut event {
                *held &= e.held;
            }
            // Only a pause for a game keeps `held`; any other ending lets go of it.
            e.held &= matches!(event, JobEvent::Interrupted { held: true, .. });
            e.state = state;
            e.outcome.send_replace(Some(outcome));
        }
    }
    shared.bus.emit(CoreEvent::Job(event));
}

/// One job's `ProgressObserver`: records every report in the job's state and forwards at most
/// one `Progress` event per [`PROGRESS_MIN_INTERVAL`] to the bus.
struct Coalescer {
    job: JobId,
    shared: Arc<Shared>,
    st: Mutex<CoalesceState>,
}

#[derive(Default)]
struct CoalesceState {
    last_emit: Option<Instant>,
    pending: Option<Progress>,
    step: u16,
    of: u16,
}

impl Coalescer {
    fn new(job: JobId, shared: Arc<Shared>) -> Coalescer {
        Coalescer {
            job,
            shared,
            st: Mutex::new(CoalesceState::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, CoalesceState> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn emit_progress(&self, p: &Progress) {
        self.shared.bus.emit(CoreEvent::Job(JobEvent::Progress {
            job: self.job,
            done: p.done,
            total: p.total,
            unit: p.unit,
            phase: p.phase.clone(),
        }));
    }

    /// Emits the last report that coalescing held back.
    fn flush(&self) {
        let pending = {
            let mut st = self.lock();
            let p = st.pending.take();
            if p.is_some() {
                st.last_emit = Some(Instant::now());
            }
            p
        };
        if let Some(p) = pending {
            self.emit_progress(&p);
        }
    }
}

impl ProgressObserver for Coalescer {
    fn progress(&self, p: &Progress) {
        let now = Instant::now();
        let (emit, step, of) = {
            let mut st = self.lock();
            let complete = p.total.is_some_and(|t| p.done >= t);
            let due = st
                .last_emit
                .is_none_or(|t| now.duration_since(t) >= PROGRESS_MIN_INTERVAL);
            if due || complete {
                st.last_emit = Some(now);
                st.pending = None;
                (true, st.step, st.of)
            } else {
                st.pending = Some(p.clone());
                (false, st.step, st.of)
            }
        };
        self.shared.set_state(
            self.job,
            JobState::Running {
                step,
                of,
                progress: p.clone(),
            },
        );
        if emit {
            self.emit_progress(p);
        }
    }

    fn step(&self, step: u16, of: u16, label: &str) {
        self.flush();
        {
            let mut st = self.lock();
            st.step = step;
            st.of = of;
        }
        let running = JobState::Running {
            step,
            of,
            progress: idle_progress(),
        };
        self.shared.set_state(self.job, running.clone());
        if let Some(journal) = self.shared.journal_of(self.job) {
            let id = self.job;
            // Late is fine (`JobJournal::running` never overwrites a final state); blocking the
            // reporter is not, and this may run on an async worker.
            if tokio::runtime::Handle::try_current().is_ok() {
                drop(tokio::task::spawn_blocking(move || {
                    journal.running(id, &running);
                }));
            }
        }
        let kind = self.shared.lock().get(&self.job).map(|e| e.kind);
        self.shared.bus.emit(CoreEvent::Job(JobEvent::Step {
            job: self.job,
            step,
            of,
            label: label.to_owned(),
            title: titles::step(kind, label),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ArtifactId, Bytes};

    fn collector(bus: &EventBus) -> Arc<Mutex<Vec<CoreEvent>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        bus.add(Arc::new(move |e: CoreEvent| s2.lock().unwrap().push(e)));
        seen
    }

    fn job_events(seen: &Mutex<Vec<CoreEvent>>) -> Vec<JobEvent> {
        seen.lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Job(j) => Some(j.clone()),
                _ => None,
            })
            .collect()
    }

    fn kind() -> JobKind {
        JobKind::SteamRefreshLibrary
    }

    /// 1000 reports over one virtual second: about 10 progress events, monotonic, last = 1000.
    #[tokio::test(start_paused = true)]
    async fn jobs_progress_is_coalesced_to_10hz_and_flushed() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        let id = jm.start(&kind(), "t", |cx: JobCx| async move {
            for done in 1..=1000u64 {
                tokio::time::sleep(Duration::from_millis(1)).await;
                // total unknown, so only the time rule (and the final flush) emits
                cx.progress.report(Progress {
                    done: Count(done),
                    total: None,
                    unit: ProgressUnit::Items,
                    phase: "fetch".into(),
                });
            }
            Ok(JobResult::None)
        });
        let done = jm.wait(id).await.unwrap();
        assert_eq!(done.result, JobResult::None);
        let ev = job_events(&seen);
        assert!(matches!(ev.first(), Some(JobEvent::Started { job, .. }) if *job == id));
        assert!(matches!(ev.last(), Some(JobEvent::Finished { job, .. }) if *job == id));
        let progress: Vec<u64> = ev
            .iter()
            .filter_map(|e| match e {
                JobEvent::Progress { done, .. } => Some(done.0),
                _ => None,
            })
            .collect();
        assert!(
            (9..=12).contains(&progress.len()),
            "expected ~10 Hz over 1 s, got {} events: {progress:?}",
            progress.len()
        );
        assert!(progress.windows(2).all(|w| w[0] < w[1]), "{progress:?}");
        assert_eq!(*progress.last().unwrap(), 1000, "final value flushed");
        assert_eq!(jm.state(id), Some(JobState::Succeeded));
    }

    #[tokio::test(start_paused = true)]
    async fn jobs_complete_progress_is_emitted_at_once() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        let id = jm.start(&kind(), "t", |cx: JobCx| async move {
            cx.progress.step(1, 2, "fetch");
            cx.progress.bytes("fetch", 10, Some(100));
            cx.progress.bytes("fetch", 100, Some(100)); // complete: not held back
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(JobResult::None)
        });
        tokio::time::sleep(Duration::from_millis(1)).await;
        let ev = job_events(&seen);
        assert!(
            matches!(ev[1], JobEvent::Step { step: 1, of: 2, .. }),
            "{ev:?}"
        );
        assert!(
            matches!(ev.last(), Some(JobEvent::Progress { done, .. }) if done.0 == 100),
            "{ev:?}"
        );
        match jm.state(id) {
            Some(JobState::Running { step, of, progress }) => {
                assert_eq!((step, of, progress.done.0), (1, 2, 100));
            }
            other => panic!("{other:?}"),
        }
        jm.wait(id).await.unwrap();
    }

    /// A body that ignores the token ends at the grace, and the job is cancelled all the same.
    #[tokio::test(start_paused = true)]
    async fn jobs_cancel_stops_the_body_and_reports_cancelled() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        let id = jm.start(&kind(), "t", |_cx: JobCx| async move {
            tokio::time::sleep(Duration::from_secs(3600)).await;
            Ok(JobResult::None)
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        jm.cancel(id).unwrap();
        let err = jm.wait(id).await.unwrap_err();
        assert!(err.is_cancellation());
        assert_eq!(jm.state(id), Some(JobState::Cancelled));
        assert!(matches!(
            job_events(&seen).last(),
            Some(JobEvent::Cancelled { .. })
        ));
        assert_eq!(jm.cancel(id).unwrap_err().kind, ErrorKind::Conflict);
        assert_eq!(jm.cancel(JobId(999)).unwrap_err().kind, ErrorKind::NotFound);
    }

    /// What a body does after the token fires runs before the job ends: this is how a job stops
    /// the Wine it started. A cancel or a pause leaves `Running` only with the body.
    #[tokio::test(start_paused = true)]
    async fn jobs_a_stopping_body_runs_to_its_end_before_the_job_does() {
        for pause in [false, true] {
            let jm = JobManager::new(EventBus::new());
            let stopped = Arc::new(AtomicU32::new(0));
            let s = stopped.clone();
            let id = jm.start(&install(), "t", move |cx: JobCx| {
                let s = s.clone();
                async move {
                    cx.cancel.cancelled().await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    s.fetch_add(1, Ordering::Relaxed);
                    Err(CoreError::cancelled())
                }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            if pause {
                jm.pause(id).unwrap();
            } else {
                jm.cancel(id).unwrap();
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
            assert!(
                matches!(jm.state(id), Some(JobState::Running { .. })),
                "still stopping: {:?}",
                jm.state(id)
            );
            assert!(jm.wait(id).await.unwrap_err().is_cancellation());
            assert_eq!(
                stopped.load(Ordering::Relaxed),
                1,
                "the stop was not cut off"
            );
            let end = if pause {
                JobState::Interrupted { error: None }
            } else {
                JobState::Cancelled
            };
            assert_eq!(jm.state(id), Some(end));
        }
    }

    /// A body that was past the point of stopping finishes: the job says what happened.
    #[tokio::test(start_paused = true)]
    async fn jobs_a_body_that_finishes_after_a_cancel_succeeded() {
        let jm = JobManager::new(EventBus::new());
        let id = jm.start(&kind(), "t", |cx: JobCx| async move {
            cx.cancel.cancelled().await;
            Ok(JobResult::None)
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        jm.cancel(id).unwrap();
        jm.wait(id).await.unwrap();
        assert_eq!(jm.state(id), Some(JobState::Succeeded));
    }

    #[tokio::test(start_paused = true)]
    async fn jobs_failure_is_failed_with_retryable_from_the_kind() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        let id = jm.start(&kind(), "t", |_cx: JobCx| async move {
            Err(CoreError::network("offline"))
        });
        let err = jm.wait(id).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(matches!(
            job_events(&seen).last(),
            Some(JobEvent::Failed {
                retryable: true,
                ..
            })
        ));
        assert!(matches!(
            jm.state(id),
            Some(JobState::Failed {
                retryable: true,
                ..
            })
        ));
    }

    /// ENOSPC → Interrupted (keeps the numbers) → resume re-runs the body → Succeeded.
    #[tokio::test(start_paused = true)]
    async fn jobs_no_space_interrupts_and_resume_reruns() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        let runs = Arc::new(AtomicU32::new(0));
        let r2 = runs.clone();
        let id = jm.start(
            &JobKind::InstallArtifact(ArtifactId::new("runtime/sikarugir-11.0_1").unwrap()),
            "install",
            move |_cx: JobCx| {
                let n = r2.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Err(CoreError::no_space(Bytes::from_gib(7), Bytes::from_gib(2)))
                    } else {
                        Ok(JobResult::None)
                    }
                }
            },
        );
        let err = jm.wait(id).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::NoSpace);
        assert!(matches!(
            jm.state(id),
            Some(JobState::Interrupted { error: Some(e) }) if e.space.is_some()
        ));
        assert!(matches!(
            job_events(&seen).last(),
            Some(JobEvent::Interrupted { .. })
        ));
        jm.resume(id).unwrap();
        let done = jm.wait(id).await.unwrap();
        assert_eq!(done.kind, JobKindTag::InstallArtifact);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        assert_eq!(jm.resume(id).unwrap_err().kind, ErrorKind::Conflict);
    }

    #[tokio::test(start_paused = true)]
    async fn jobs_snapshot_lists_jobs_and_ids_are_sequential() {
        let jm = JobManager::new(EventBus::new());
        let a = jm.start(&kind(), "a", |_cx: JobCx| async { Ok(JobResult::None) });
        let b = jm.start(
            &kind(),
            JobLabel::new("b steam:5", "Refreshing B"),
            |_cx: JobCx| async { Ok(JobResult::None) },
        );
        assert_eq!(b.0, a.0 + 1);
        jm.wait(a).await.unwrap();
        jm.wait(b).await.unwrap();
        let snap = jm.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].label, "a");
        assert_eq!(snap[0].title, "a", "a plain label is its own title");
        assert_eq!(
            (snap[1].label.as_str(), snap[1].title.as_str()),
            ("b steam:5", "Refreshing B")
        );
        assert_eq!(snap[1].state, JobState::Succeeded);
        assert_eq!(snap[0].kind, JobKindTag::SteamRefreshLibrary);
    }

    /// `JobEvent::Started` and the snapshot name the job's game (contract-changes WP-3.5
    /// CCR-3.5-2); a job without one names none.
    #[tokio::test]
    async fn jobs_name_their_game_in_started_and_the_snapshot() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        let with = jm.start(
            &JobKind::SteamInstall(588430),
            "i",
            |_cx: JobCx| async move { Ok(JobResult::None) },
        );
        let without = jm.start(
            &kind(),
            "r",
            |_cx: JobCx| async move { Ok(JobResult::None) },
        );
        jm.wait(with).await.unwrap();
        jm.wait(without).await.unwrap();
        let games: Vec<(JobId, Option<GameId>)> = job_events(&seen)
            .into_iter()
            .filter_map(|e| match e {
                JobEvent::Started { job, game, .. } => Some((job, game)),
                _ => None,
            })
            .collect();
        assert_eq!(
            games,
            vec![(with, Some(GameId::steam(588430))), (without, None)]
        );
        let snap = jm.snapshot();
        assert_eq!(snap[0].game, Some(GameId::steam(588430)));
        assert_eq!(snap[1].game, None);
    }

    /// A journal in memory: what the manager tells it, in order.
    #[derive(Default)]
    struct Memory {
        next: Mutex<u32>,
        log: Mutex<Vec<(JobId, String)>>,
        rows: Mutex<Vec<JournaledJob>>,
        refuse: std::sync::atomic::AtomicBool,
        /// When set, `finish` says it was entered (`in_finish`) and waits for the test's go
        /// before it returns: the instant between a job's ending being decided and being set.
        gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        in_finish: std::sync::atomic::AtomicBool,
    }

    impl Memory {
        fn lines(&self) -> Vec<(JobId, String)> {
            self.log.lock().unwrap().clone()
        }
        fn say(&self, id: JobId, what: &str) {
            self.log.lock().unwrap().push((id, what.to_owned()));
        }
    }

    impl JobJournal for Memory {
        fn begin(&self, _k: &JobKind, _l: &str) -> Result<JobId, CoreError> {
            if self.refuse.load(Ordering::Relaxed) {
                return Err(CoreError::internal("no store"));
            }
            let mut n = self.next.lock().unwrap();
            *n += 10;
            self.say(JobId(*n), "begin");
            Ok(JobId(*n))
        }
        fn reopen(&self, id: JobId) -> Result<(), CoreError> {
            if self.refuse.load(Ordering::Relaxed) {
                return Err(CoreError::busy("another process runs it"));
            }
            self.say(id, "reopen");
            Ok(())
        }
        fn running(&self, id: JobId, state: &JobState) {
            if let JobState::Running { step, .. } = state {
                self.say(id, &format!("running {step}"));
            }
        }
        fn finish(&self, id: JobId, state: &JobState) {
            let gate = self.gate.lock().unwrap().take();
            if let Some(gate) = gate {
                self.in_finish.store(true, Ordering::SeqCst);
                let _ = gate.recv_timeout(Duration::from_secs(60));
            }
            self.say(id, wtm_store::journal::state_tag(state));
        }
        fn interrupted(&self) -> Vec<JournaledJob> {
            self.rows.lock().unwrap().clone()
        }
    }

    fn journaled(memory: &Arc<Memory>) -> JobManager {
        JobManager::journaled(EventBus::new(), memory.clone())
    }

    fn install() -> JobKind {
        JobKind::InstallArtifact("renderer/dxmt-0.80".parse().unwrap())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_take_their_ids_from_the_journal_and_end_their_row() {
        let memory = Arc::new(Memory::default());
        let jm = journaled(&memory);
        let id = jm.start(&kind(), "x", |cx: JobCx| async move {
            cx.progress.step(1, 2, "one");
            Ok(JobResult::None)
        });
        assert_eq!(id, JobId(10), "the row's id");
        jm.wait(id).await.unwrap();
        let lines = memory.lines();
        assert_eq!(lines.first(), Some(&(id, "begin".to_owned())));
        // The row is final by the time `wait` returns; a step report may still land after it,
        // which `JobJournal::running` ignores.
        assert!(lines.contains(&(id, "succeeded".to_owned())), "{lines:?}");
        assert!(lines.contains(&(id, "running 0".to_owned())), "{lines:?}");
    }

    /// A journal that refuses costs the record, not the job, and the id stays out of the rows'.
    #[tokio::test]
    async fn jobs_run_without_a_row_when_the_journal_fails() {
        let memory = Arc::new(Memory::default());
        memory.refuse.store(true, Ordering::Relaxed);
        let jm = journaled(&memory);
        let id = jm.start(&kind(), "x", |_cx: JobCx| async { Ok(JobResult::None) });
        assert!(id.0 > UNJOURNALED_IDS, "{id}");
        jm.wait(id).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_pause_keeps_the_job_for_resume() {
        let memory = Arc::new(Memory::default());
        let jm = journaled(&memory);
        let bus = jm.shared.bus.clone();
        let seen = collector(&bus);
        let runs = Arc::new(AtomicU32::new(0));
        let r = runs.clone();
        let id = jm.start(&install(), "x", move |cx: JobCx| {
            let n = r.fetch_add(1, Ordering::Relaxed);
            async move {
                if n == 0 {
                    cx.cancel.cancelled().await;
                    return Err(CoreError::cancelled());
                }
                Ok(JobResult::None)
            }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        jm.pause(id).unwrap();
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert_eq!(jm.state(id), Some(JobState::Interrupted { error: None }));
        // The event reaches the bus just after the outcome does.
        eventually("its Interrupted is said", || {
            quiet_interrupts(&seen, id, false) == 1
        })
        .await;
        assert!(
            !job_events(&seen)
                .iter()
                .any(|e| matches!(e, JobEvent::Cancelled { .. })),
            "a pause is not a cancel"
        );
        assert_eq!(jm.pause(id).unwrap_err().kind, ErrorKind::Conflict);

        assert_eq!(jm.resume(id).unwrap(), Resumed::Running);
        jm.wait(id).await.unwrap();
        let lines = memory.lines();
        for want in ["interrupted", "reopen", "succeeded"] {
            assert!(lines.contains(&(id, want.to_owned())), "{want}: {lines:?}");
        }
    }

    /// Waits (up to 60 s) until `f` holds. A job's event reaches the bus just after its outcome
    /// does, and a loaded machine takes its time: tests wait for what they count.
    async fn eventually(what: &str, f: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !f() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting until {what}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// A download whose body waits for its cancel and then stops only when the test adds a
    /// permit to `stop`: what happens while a pause or a cancel settles is the test's to decide,
    /// not a timer's.
    fn stops_when_told(jm: &JobManager, stop: &Arc<tokio::sync::Semaphore>) -> JobId {
        let stop = stop.clone();
        jm.start(&install(), "x", move |cx: JobCx| {
            let stop = stop.clone();
            async move {
                cx.cancel.cancelled().await;
                if let Ok(permit) = stop.acquire().await {
                    permit.forget();
                }
                Err(CoreError::cancelled())
            }
        })
    }

    /// How many quiet `Interrupted` events of `id` the bus saw with this `held`.
    fn quiet_interrupts(seen: &Mutex<Vec<CoreEvent>>, id: JobId, held: bool) -> usize {
        job_events(seen)
            .iter()
            .filter(|e| {
                matches!(e, JobEvent::Interrupted { job, error: None, held: h }
                    if *job == id && *h == held)
            })
            .count()
    }

    async fn until_running(jm: &JobManager, id: JobId) {
        eventually("the job runs", || {
            matches!(jm.state(id), Some(JobState::Running { .. }))
        })
        .await;
    }

    /// Decision 17's label: a pause for a game says `held` on its `Interrupted` and in the
    /// snapshot; a resume, a pause by hand, a cancel and `unhold` each let go of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_pause_held_says_so_until_the_job_is_touched() {
        let jm = JobManager::new(EventBus::new());
        let seen = collector(&jm.shared.bus);
        // It stops when told, so a pause by hand can come before the first one settles.
        let stop = Arc::new(tokio::sync::Semaphore::new(0));
        let id = stops_when_told(&jm, &stop);
        let held = |jm: &JobManager| jm.snapshot().iter().any(|v| v.id == id && v.held);
        let interrupted = |held: bool| quiet_interrupts(&seen, id, held);
        until_running(&jm, id).await;
        jm.pause_held(id).unwrap();
        assert!(!held(&jm), "not while its pause settles");
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert!(held(&jm));
        eventually("its Interrupted says held", || interrupted(true) == 1).await;
        assert_eq!(interrupted(false), 0);
        let json = serde_json::to_value(jm.snapshot()).unwrap();
        assert_eq!(json[0]["held"], serde_json::Value::Bool(true));

        // A resume lets go; the user's own pause then says nothing of a game.
        assert_eq!(jm.resume(id).unwrap(), Resumed::Running);
        assert!(!held(&jm));
        until_running(&jm, id).await;
        jm.pause(id).unwrap();
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert!(!held(&jm));
        eventually("the pause by hand is said", || interrupted(false) == 1).await;
        assert!(
            serde_json::to_value(jm.snapshot()).unwrap()[0]
                .get("held")
                .is_none(),
            "sent only while true"
        );

        // A pause for a game, then a pause by hand before it settles: the user's wins.
        jm.resume(id).unwrap();
        until_running(&jm, id).await;
        jm.pause_held(id).unwrap();
        jm.pause(id).unwrap();
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert!(!held(&jm));
        eventually("the user's pause is said", || interrupted(false) == 2).await;

        // A pause by hand still settling: a pause for a game does not take it over.
        jm.resume(id).unwrap();
        until_running(&jm, id).await;
        jm.pause(id).unwrap();
        assert_eq!(jm.pause_held(id).unwrap_err().kind, ErrorKind::Conflict);
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert!(!held(&jm));
        eventually("the user's pause is said again", || interrupted(false) == 3).await;
        assert_eq!(interrupted(true), 1, "none of these was for a game");

        // `unhold` restates it without `held`; a second one sends nothing.
        jm.resume(id).unwrap();
        until_running(&jm, id).await;
        jm.pause_held(id).unwrap();
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert!(held(&jm));
        eventually("its Interrupted says held again", || interrupted(true) == 2).await;
        assert_eq!(interrupted(false), 3);
        jm.unhold(id);
        jm.unhold(id);
        assert!(!held(&jm));
        assert_eq!(interrupted(false), 4);

        // A cancel lets go too.
        jm.resume(id).unwrap();
        until_running(&jm, id).await;
        jm.pause_held(id).unwrap();
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert!(held(&jm));
        eventually("its Interrupted says held a third time", || {
            interrupted(true) == 3
        })
        .await;
        jm.cancel(id).unwrap();
        assert!(!held(&jm));
        assert_eq!(jm.state(id), Some(JobState::Cancelled));
        assert_eq!(
            (interrupted(true), interrupted(false)),
            (3, 4),
            "one event per pause and one for the unhold"
        );
    }

    /// A cancel is final. A download the user cancelled is still `Running` until its body has
    /// stopped; a pause for a game that comes meanwhile (the first game starts) is refused, so the
    /// job ends `Cancelled`, never "Paused while you play", and nothing can resume it.
    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_pause_held_never_takes_over_a_cancel() {
        let jm = JobManager::new(EventBus::new());
        let seen = collector(&jm.shared.bus);
        let stop = Arc::new(tokio::sync::Semaphore::new(0));
        let id = stops_when_told(&jm, &stop);
        until_running(&jm, id).await;
        jm.cancel(id).unwrap();
        assert!(
            matches!(jm.state(id), Some(JobState::Running { .. })),
            "still stopping"
        );
        assert_eq!(jm.pause_held(id).unwrap_err().kind, ErrorKind::Conflict);
        stop.add_permits(1);
        assert!(jm.wait(id).await.unwrap_err().is_cancellation());
        assert_eq!(jm.state(id), Some(JobState::Cancelled));
        assert!(!jm.snapshot().iter().any(|v| v.id == id && v.held));
        eventually("its Cancelled is said", || {
            job_events(&seen)
                .iter()
                .any(|e| matches!(e, JobEvent::Cancelled { job } if *job == id))
        })
        .await;
        assert!(
            !job_events(&seen)
                .iter()
                .any(|e| matches!(e, JobEvent::Interrupted { .. })),
            "a cancel is not a pause"
        );
        assert_eq!(jm.resume(id).unwrap_err().kind, ErrorKind::Conflict);
    }

    /// The same promise in the last instant of a pause for a game: a cancel, or a pause by hand,
    /// that comes while the job's row is being written lets go of `held`, and the `Interrupted`
    /// that follows does not say the job waits for a game (storage resumes only those that do).
    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_a_held_pause_touched_while_its_row_is_written_does_not_say_held() {
        for by_hand in [false, true] {
            let memory = Arc::new(Memory::default());
            let jm = journaled(&memory);
            let seen = collector(&jm.shared.bus);
            let stop = Arc::new(tokio::sync::Semaphore::new(0));
            let id = stops_when_told(&jm, &stop);
            until_running(&jm, id).await;
            let (go, gate) = std::sync::mpsc::channel();
            *memory.gate.lock().unwrap() = Some(gate);
            jm.pause_held(id).unwrap();
            stop.add_permits(1);
            eventually("the row is being written", || {
                memory.in_finish.load(Ordering::SeqCst)
            })
            .await;
            assert!(
                matches!(jm.state(id), Some(JobState::Running { .. })),
                "not settled yet"
            );
            if by_hand {
                jm.pause(id).unwrap();
            } else {
                jm.cancel(id).unwrap();
            }
            go.send(()).unwrap();
            assert!(jm.wait(id).await.unwrap_err().is_cancellation());
            assert!(
                !jm.snapshot().iter().any(|v| v.id == id && v.held),
                "by_hand={by_hand}"
            );
            eventually("the job's ending is said", || {
                job_events(&seen).iter().any(|e| {
                    matches!(e, JobEvent::Interrupted { job, .. } | JobEvent::Cancelled { job }
                        if *job == id)
                })
            })
            .await;
            assert_eq!(
                quiet_interrupts(&seen, id, true),
                0,
                "by_hand={by_hand}: {:?}",
                job_events(&seen)
            );
        }
    }

    #[tokio::test]
    async fn jobs_pause_refuses_what_cannot_continue() {
        let jm = JobManager::new(EventBus::new());
        let id = jm.start(&kind(), "x", |cx: JobCx| async move {
            cx.cancel.cancelled().await;
            Ok(JobResult::None)
        });
        assert_eq!(jm.pause(id).unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(jm.pause(JobId(999)).unwrap_err().kind, ErrorKind::NotFound);
        jm.cancel(id).unwrap();
    }

    /// A row of an earlier run: listed, closed when nothing can re-create it, and its id taken by
    /// the job a Resume re-creates; a re-creation that fails leaves no claim for the next job.
    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_a_row_of_an_earlier_run_is_listed_and_taken_over() {
        let memory = Arc::new(Memory::default());
        let interrupted = JobState::Interrupted { error: None };
        *memory.rows.lock().unwrap() = vec![
            JournaledJob {
                id: JobId(3),
                kind: install(),
                label: "Installing".into(),
                state: interrupted.clone(),
            },
            JournaledJob {
                id: JobId(4),
                kind: kind(),
                label: "Other".into(),
                state: interrupted.clone(),
            },
        ];
        let jm = journaled(&memory);
        let only_install = |k: &JobKind| matches!(k, JobKind::InstallArtifact(_));
        let plain = |k: &JobKind, l: &str| format!("{:?} ({l})", k.tag());
        jm.adopt(only_install, plain);
        jm.adopt(only_install, plain);
        let snap = jm.snapshot();
        assert_eq!(snap.len(), 1, "{snap:?}");
        assert_eq!((snap[0].id, snap[0].state.clone()), (JobId(3), interrupted));
        // The journal keeps the label; the title comes from the adopter.
        assert_eq!(snap[0].label, "Installing");
        assert_eq!(snap[0].title, "InstallArtifact (Installing)");
        assert!(
            memory.lines().contains(&(JobId(4), "cancelled".to_owned())),
            "nothing can resume it"
        );

        let Resumed::FromRow(k) = jm.resume(JobId(3)).unwrap() else {
            panic!("no body in this process");
        };
        assert_eq!(k, install());
        drop(jm.claim(k.clone(), JobId(3)));
        let other = jm.start(&install(), "x", |_cx: JobCx| async { Ok(JobResult::None) });
        assert_ne!(other, JobId(3), "the dropped claim took nothing");

        let claim = jm.claim(k, JobId(3));
        let id = jm.start(&install(), "x", |_cx: JobCx| async { Ok(JobResult::None) });
        drop(claim);
        assert_eq!(id, JobId(3));
        jm.wait(id).await.unwrap();
        assert_eq!(jm.state(id), Some(JobState::Succeeded));
        assert!(memory.lines().contains(&(JobId(3), "reopen".to_owned())));
    }

    /// A row is taken over before anything changes, and an install comes back as an update.
    #[test]
    fn jobs_same_work_spans_a_titles_install_and_update() {
        assert!(same_work(
            &JobKind::SteamInstall(7),
            &JobKind::SteamUpdate(7)
        ));
        assert!(same_work(
            &JobKind::SteamUpdate(7),
            &JobKind::SteamInstall(7)
        ));
        assert!(!same_work(
            &JobKind::SteamInstall(7),
            &JobKind::SteamInstall(8)
        ));
        assert!(same_work(&install(), &install()));
        assert!(!same_work(&install(), &JobKind::Onboard));
    }

    /// An interrupted job can be closed: the row stops asking for a Resume.
    #[tokio::test]
    async fn jobs_cancel_closes_an_interrupted_job() {
        let memory = Arc::new(Memory::default());
        *memory.rows.lock().unwrap() = vec![JournaledJob {
            id: JobId(3),
            kind: install(),
            label: "Installing".into(),
            state: JobState::Interrupted { error: None },
        }];
        let jm = journaled(&memory);
        jm.adopt(|_| true, |_, l| format!("plain {l}"));
        jm.cancel(JobId(3)).unwrap();
        assert_eq!(jm.state(JobId(3)), Some(JobState::Cancelled));
        assert!(memory.lines().contains(&(JobId(3), "cancelled".to_owned())));
        assert_eq!(jm.cancel(JobId(3)).unwrap_err().kind, ErrorKind::Conflict);
    }

    /// The row comes first: a Resume that cannot take it leaves the job interrupted.
    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_a_resume_refused_by_the_journal_changes_nothing() {
        let memory = Arc::new(Memory::default());
        let jm = journaled(&memory);
        let id = jm.start(&install(), "x", |cx: JobCx| async move {
            cx.cancel.cancelled().await;
            Err(CoreError::cancelled())
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        jm.pause(id).unwrap();
        assert!(jm.wait(id).await.is_err());
        memory.refuse.store(true, Ordering::Relaxed);
        assert_eq!(jm.resume(id).unwrap_err().kind, ErrorKind::Busy);
        assert_eq!(jm.state(id), Some(JobState::Interrupted { error: None }));
    }

    /// A job this process interrupted keeps its body and its row, whatever kind it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_adopt_leaves_this_process_s_own_jobs_alone() {
        let memory = Arc::new(Memory::default());
        let jm = journaled(&memory);
        let id = jm.start(&install(), "x", |cx: JobCx| async move {
            cx.cancel.cancelled().await;
            Err(CoreError::cancelled())
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        jm.pause(id).unwrap();
        assert!(jm.wait(id).await.is_err());
        *memory.rows.lock().unwrap() = vec![JournaledJob {
            id,
            kind: install(),
            label: "x".into(),
            state: JobState::Interrupted { error: None },
        }];
        jm.adopt(|_| false, |_, l| l.to_owned());
        assert!(!memory.lines().contains(&(id, "cancelled".to_owned())));
        assert_eq!(jm.resume(id).unwrap(), Resumed::Running);
    }

    /// M4 contracts C9: a read-only core refuses writing jobs without running their bodies, keeps
    /// `CoreReadOnly` in memory (raised once), still runs a scan, and a Resume once space is free
    /// runs the real body.
    #[tokio::test(start_paused = true)]
    async fn jobs_a_read_only_core_refuses_writing_jobs() {
        let bus = EventBus::new();
        let seen = collector(&bus);
        let jm = JobManager::new(bus);
        assert!(!jm.read_only(), "no journal, no probe: writable");
        let full = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let f2 = full.clone();
        jm.set_read_only(Arc::new(move || f2.load(Ordering::SeqCst)));
        let runs = Arc::new(AtomicU32::new(0));
        let r2 = runs.clone();
        let id = jm.start(&kind(), "refresh", move |_cx: JobCx| {
            r2.fetch_add(1, Ordering::SeqCst);
            async { Ok(JobResult::None) }
        });
        let err = jm.wait(id).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::NoSpace);
        assert_eq!(runs.load(Ordering::SeqCst), 0, "the body never ran");
        assert!(matches!(
            jm.state(id),
            Some(JobState::Interrupted { error: Some(_) })
        ));
        let again = jm.start(&kind(), "refresh", |_cx: JobCx| async {
            Ok(JobResult::None)
        });
        assert!(jm.wait(again).await.is_err());
        let codes: Vec<NoticeCode> = jm.notices().iter().map(|n| n.code).collect();
        assert_eq!(codes, [NoticeCode::CoreReadOnly]);
        let raised = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, CoreEvent::Notice(n) if n.code == NoticeCode::CoreReadOnly))
            .count();
        assert_eq!(raised, 1, "raised once");
        // A scan only reads.
        let scan = jm.start(
            &JobKind::ScanGame(GameId::steam(588_430)),
            "scan",
            |_cx: JobCx| async { Ok(JobResult::None) },
        );
        assert!(jm.wait(scan).await.is_ok());
        // Still full: a Resume is refused too, and the job keeps waiting with its body.
        let e = jm.resume(id).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NoSpace);
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 0, "the body never ran");
        assert!(matches!(
            jm.state(id),
            Some(JobState::Interrupted { error: Some(_) })
        ));
        // Space is back: the Resume runs the real body.
        full.store(false, Ordering::SeqCst);
        jm.resume(id).unwrap();
        jm.wait(id).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(jm.notices().is_empty(), "the banner goes with the state");
        assert!(writes(JobKindTag::SteamInstall) && !writes(JobKindTag::VerifyAll));
        assert!(
            !writes(JobKindTag::StoragePurge),
            "a purge frees space on a full disk"
        );
    }

    /// A job's `JobCx` carries the manager's space check (M4 contracts A10, C7).
    #[tokio::test(start_paused = true)]
    async fn jobs_carry_the_space_check() {
        struct Tight;
        #[wtm_model::async_trait]
        impl SpaceCheck for Tight {
            async fn preflight_at(
                &self,
                _path: &wtm_model::UnixPath,
                estimate: Bytes,
            ) -> Result<(), wtm_model::SpaceShortfall> {
                Err(wtm_model::SpaceShortfall {
                    required: estimate,
                    available: Bytes(0),
                })
            }
        }
        let jm = JobManager::new(EventBus::new());
        jm.set_space(Arc::new(Tight));
        let id = jm.start(&install(), "x", |cx: JobCx| async move {
            let at = wtm_model::UnixPath::new("/Volumes/Games").unwrap();
            cx.preflight_at(&at, Bytes::from_mib(64)).await?;
            Ok(JobResult::None)
        });
        assert_eq!(jm.wait(id).await.unwrap_err().kind, ErrorKind::NoSpace);
    }
}
