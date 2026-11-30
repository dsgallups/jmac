//! The Dock tile while jobs run (ARCHITECTURE §16.1 "Dock badge for download progress
//! (`NSDockTile`)"), and while the app's quit waits for the Steam client (decision 25 (b)).
//!
//! The badge shows how many jobs are queued or running (the same number as the sidebar's Downloads
//! badge), and the tile's progress bar their combined progress; while the quit waits
//! ([`DockBadge::set_quitting`]) the bar is indeterminate whatever the jobs say. Truth lives in Rust: the counts come
//! from the core's own event bus. `subscribe` puts a [`DockTee`] in front of the UI's channel, so
//! the tile follows exactly the events the UI reduces, and it is rebuilt from the same `Snapshot`
//! (events that race the snapshot are buffered and replayed on top of it, as the UI does).
//!
//! [`DockState`] is pure and unit-tested; [`DockBadge`] owns it and hands every *change* of the
//! [`DockView`] to an applier, which `lib.rs` points at the main window's `set_badge_label` and
//! `set_progress_bar` (tests record it instead).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use wintomac_core::api::JobView;
use wintomac_core::model::{CoreEvent, EventSink, JobEvent, JobState};

/// Events kept while waiting for the snapshot (a stuck subscribe cannot grow memory).
const MAX_PENDING: usize = 4096;

/// What the Dock tile shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockView {
    /// The badge: the number of active jobs, `None` when nothing runs.
    pub badge: Option<String>,
    /// The progress bar: `None` hides it; `Some(None)` is indeterminate (no job knows its total).
    pub progress: Option<Option<u8>>,
}

/// One queued or running job.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Active {
    done: u64,
    total: Option<u64>,
}

/// The active jobs, reduced from a snapshot and `JobEvent`s. Pure.
#[derive(Debug, Default)]
pub struct DockState {
    active: BTreeMap<u32, Active>,
    /// `Some` between `begin` and `snapshot`: events that raced the snapshot.
    pending: Option<Vec<JobEvent>>,
    /// The app's quit waits ([`DockBadge::set_quitting`]).
    quitting: bool,
}

impl DockState {
    /// A subscribe is starting: buffer events until its snapshot arrives.
    pub fn begin(&mut self) {
        self.pending = Some(Vec::new());
    }

    /// Rebuilds from the snapshot's jobs, then replays the buffered events.
    pub fn snapshot(&mut self, jobs: &[JobView]) {
        self.active.clear();
        for j in jobs {
            match &j.state {
                JobState::Queued => {
                    self.active.insert(j.id.0, Active::default());
                }
                JobState::Running { progress, .. } => {
                    self.active.insert(
                        j.id.0,
                        Active {
                            done: progress.done.0,
                            total: progress.total.map(|t| t.0),
                        },
                    );
                }
                _ => {}
            }
        }
        self.flush();
    }

    /// The subscribe failed: apply what was buffered and stop buffering.
    pub fn abort(&mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        for e in self.pending.take().unwrap_or_default() {
            self.apply(&e);
        }
    }

    /// One job event (buffered while a subscribe waits for its snapshot).
    pub fn event(&mut self, e: &JobEvent) {
        match &mut self.pending {
            Some(p) if p.len() < MAX_PENDING => p.push(e.clone()),
            Some(_) => {}
            None => self.apply(e),
        }
    }

    fn apply(&mut self, e: &JobEvent) {
        match e {
            JobEvent::Started { job, .. } => {
                self.active.insert(job.0, Active::default());
            }
            // A progress or step report also revives an interrupted job after `job_resume`, which
            // emits no new `Started`.
            JobEvent::Progress {
                job, done, total, ..
            } => {
                let a = self.active.entry(job.0).or_default();
                a.done = done.0;
                a.total = total.map(|t| t.0);
            }
            JobEvent::Step { job, .. } => {
                self.active.entry(job.0).or_default();
            }
            JobEvent::Finished { job, .. }
            | JobEvent::Failed { job, .. }
            | JobEvent::Cancelled { job }
            | JobEvent::Interrupted { job, .. } => {
                self.active.remove(&job.0);
            }
            _ => {}
        }
    }

    /// Active jobs.
    pub fn active(&self) -> usize {
        self.active.len()
    }

    /// The quit waits (or no longer does): the bar is indeterminate meanwhile.
    pub fn set_quitting(&mut self, on: bool) {
        self.quitting = on;
    }

    /// The tile for the current state.
    pub fn view(&self) -> DockView {
        let mut v = self.jobs_view();
        if self.quitting {
            v.progress = Some(None);
        }
        v
    }

    fn jobs_view(&self) -> DockView {
        if self.active.is_empty() {
            return DockView::default();
        }
        let (done, total) = self
            .active
            .values()
            .filter_map(|a| a.total.filter(|t| *t > 0).map(|t| (a.done.min(t), t)))
            .fold((0u128, 0u128), |(d, t), (ad, at)| {
                (d + u128::from(ad), t + u128::from(at))
            });
        let percent = (total > 0).then(|| u8::try_from(done * 100 / total).unwrap_or(100));
        DockView {
            badge: Some(self.active.len().to_string()),
            progress: Some(percent),
        }
    }
}

/// Shows a [`DockView`] (the main window's Dock tile in the app).
pub type DockApplier = Arc<dyn Fn(&DockView) + Send + Sync>;

struct Inner {
    state: DockState,
    shown: DockView,
}

/// The Dock tile: [`DockState`] plus the applier, called only when the view changes.
pub struct DockBadge {
    inner: Mutex<Inner>,
    applier: OnceLock<DockApplier>,
}

impl Default for DockBadge {
    fn default() -> DockBadge {
        DockBadge {
            inner: Mutex::new(Inner {
                state: DockState::default(),
                shown: DockView::default(),
            }),
            applier: OnceLock::new(),
        }
    }
}

impl DockBadge {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Where views go. Set once, in `setup` (the window exists only then); later calls are ignored.
    pub fn set_applier(&self, applier: DockApplier) {
        let _ = self.applier.set(applier);
        let shown = self.lock().shown.clone();
        if shown != DockView::default()
            && let Some(a) = self.applier.get()
        {
            a(&shown);
        }
    }

    pub fn begin(&self) {
        self.lock().state.begin();
    }

    pub fn snapshot(&self, jobs: &[JobView]) {
        self.update(|s| s.snapshot(jobs));
    }

    pub fn abort(&self) {
        self.update(DockState::abort);
    }

    /// One core event; only job events matter.
    pub fn observe(&self, e: &CoreEvent) {
        if let CoreEvent::Job(j) = e {
            self.update(|s| s.event(j));
        }
    }

    /// The app's quit waits for the Steam client: an indeterminate bar until the process ends.
    pub fn set_quitting(&self, on: bool) {
        self.update(|s| s.set_quitting(on));
    }

    /// What the tile shows now (the `ui` self-test reads it back).
    pub fn shown(&self) -> DockView {
        self.lock().shown.clone()
    }

    /// Applies `f`, then shows the new view if it changed. The applier only posts to the main
    /// thread (Tauri's window setters do not wait), so it runs under the lock: views are shown in
    /// the order they were computed.
    fn update(&self, f: impl FnOnce(&mut DockState)) {
        let mut inner = self.lock();
        f(&mut inner.state);
        let view = inner.state.view();
        if view != inner.shown {
            inner.shown = view.clone();
            if let Some(a) = self.applier.get() {
                a(&view);
            }
        }
    }
}

/// The UI's event sink with the Dock tile in front of it.
pub struct DockTee {
    inner: Arc<dyn EventSink>,
    dock: Arc<DockBadge>,
}

impl DockTee {
    pub fn new(inner: Arc<dyn EventSink>, dock: Arc<DockBadge>) -> DockTee {
        DockTee { inner, dock }
    }
}

impl EventSink for DockTee {
    fn emit(&self, event: CoreEvent) {
        self.dock.observe(&event);
        self.inner.emit(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wintomac_core::model::{
        CoreError, Count, JobId, JobKindTag, Millis, Progress, ProgressUnit,
    };

    fn started(id: u32) -> JobEvent {
        JobEvent::Started {
            job: JobId(id),
            job_kind: JobKindTag::InstallArtifact,
            label: format!("job {id}"),
            title: format!("Job {id}"),
            game: None,
        }
    }

    fn progress(id: u32, done: u64, total: Option<u64>) -> JobEvent {
        JobEvent::Progress {
            job: JobId(id),
            done: Count(done),
            total: total.map(Count),
            unit: ProgressUnit::Bytes,
            phase: "fetch".into(),
        }
    }

    fn finished(id: u32) -> JobEvent {
        JobEvent::Finished {
            job: JobId(id),
            elapsed: Millis(1),
        }
    }

    fn view(badge: Option<&str>, progress: Option<Option<u8>>) -> DockView {
        DockView {
            badge: badge.map(str::to_owned),
            progress,
        }
    }

    #[test]
    fn dock_counts_active_jobs_and_combines_their_progress() {
        let mut s = DockState::default();
        assert_eq!(s.view(), DockView::default());
        s.event(&started(1));
        assert_eq!(s.view(), view(Some("1"), Some(None)), "no total yet");
        s.event(&progress(1, 25, Some(100)));
        s.event(&started(2));
        s.event(&progress(2, 300, Some(300)));
        // (25 + 300) / (100 + 300) = 81 %.
        assert_eq!(s.view(), view(Some("2"), Some(Some(81))));
        s.event(&finished(2));
        assert_eq!(s.view(), view(Some("1"), Some(Some(25))));
        s.event(&JobEvent::Failed {
            job: JobId(1),
            error: CoreError::internal("x"),
            retryable: false,
        });
        assert_eq!(s.view(), DockView::default());
    }

    #[test]
    fn dock_drops_interrupted_jobs_and_revives_them_on_resume() {
        let mut s = DockState::default();
        s.event(&started(4));
        s.event(&JobEvent::Interrupted {
            job: JobId(4),
            error: None,
            held: false,
        });
        assert_eq!(s.active(), 0, "an interrupted job waits for the user");
        // `job_resume` emits no `Started`: the next step or progress report brings it back.
        s.event(&JobEvent::Step {
            job: JobId(4),
            step: 1,
            of: 2,
            label: "fetch".into(),
            title: "Downloading".into(),
        });
        assert_eq!(s.active(), 1);
        s.event(&JobEvent::Cancelled { job: JobId(4) });
        assert_eq!(s.active(), 0);
    }

    #[test]
    fn dock_starts_from_the_snapshot_and_replays_events_that_raced_it() {
        let mut s = DockState::default();
        s.event(&started(9)); // a stale job from before the re-subscribe
        s.begin();
        s.event(&finished(1)); // raced the snapshot, which still lists job 1 as running
        s.event(&started(3));
        assert_eq!(s.active(), 1, "buffered, not applied yet");
        let jobs = vec![
            JobView {
                id: JobId(1),
                kind: JobKindTag::SteamInstall,
                label: "a".into(),
                title: "A".into(),
                state: JobState::Running {
                    step: 1,
                    of: 2,
                    progress: Progress {
                        done: Count(5),
                        total: Some(Count(10)),
                        unit: ProgressUnit::Bytes,
                        phase: "fetch".into(),
                    },
                },
                game: None,
                held: false,
            },
            JobView {
                id: JobId(2),
                kind: JobKindTag::ScanGame,
                label: "b".into(),
                title: "B".into(),
                state: JobState::Queued,
                game: None,
                held: false,
            },
            JobView {
                id: JobId(5),
                kind: JobKindTag::Export,
                label: "c".into(),
                title: "C".into(),
                state: JobState::Succeeded,
                game: None,
                held: false,
            },
        ];
        s.snapshot(&jobs);
        // Job 9 is gone (not in the snapshot), job 1 finished in the replay, 2 and 3 are active.
        assert_eq!(s.view(), view(Some("2"), Some(None)));
        s.event(&progress(3, 1, Some(4)));
        assert_eq!(s.view(), view(Some("2"), Some(Some(25))));
    }

    #[test]
    fn dock_badge_applies_only_changes_and_in_order() {
        let dock = Arc::new(DockBadge::default());
        let seen = Arc::new(Mutex::new(Vec::<DockView>::new()));
        let s2 = seen.clone();
        dock.set_applier(Arc::new(move |v: &DockView| {
            s2.lock().unwrap().push(v.clone())
        }));
        let tee = DockTee::new(Arc::new(NullSink), dock.clone());
        tee.emit(CoreEvent::Job(started(1)));
        tee.emit(CoreEvent::Job(JobEvent::Step {
            job: JobId(1),
            step: 1,
            of: 1,
            label: "x".into(),
            title: String::new(),
        }));
        tee.emit(CoreEvent::Job(progress(1, 50, Some(100))));
        tee.emit(CoreEvent::Job(progress(1, 50, Some(100))));
        tee.emit(CoreEvent::Job(finished(1)));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                view(Some("1"), Some(None)),
                view(Some("1"), Some(Some(50))),
                DockView::default()
            ]
        );
        assert_eq!(dock.shown(), DockView::default());
    }

    #[test]
    fn dock_badge_shows_the_current_view_when_the_applier_arrives_late() {
        let dock = DockBadge::default();
        dock.observe(&CoreEvent::Job(started(7)));
        let seen = Arc::new(Mutex::new(Vec::<DockView>::new()));
        let s2 = seen.clone();
        dock.set_applier(Arc::new(move |v: &DockView| {
            s2.lock().unwrap().push(v.clone())
        }));
        assert_eq!(*seen.lock().unwrap(), vec![view(Some("1"), Some(None))]);
    }

    #[test]
    fn dock_shows_an_indeterminate_bar_while_the_quit_waits() {
        let dock = DockBadge::default();
        let seen = Arc::new(Mutex::new(Vec::<DockView>::new()));
        let s2 = seen.clone();
        dock.set_applier(Arc::new(move |v: &DockView| {
            s2.lock().unwrap().push(v.clone())
        }));
        dock.set_quitting(true);
        assert_eq!(
            dock.shown(),
            view(None, Some(None)),
            "no job: the bar alone"
        );
        dock.observe(&CoreEvent::Job(started(1)));
        dock.observe(&CoreEvent::Job(progress(1, 50, Some(100))));
        assert_eq!(
            dock.shown(),
            view(Some("1"), Some(None)),
            "the badge still counts jobs; the bar stays indeterminate"
        );
        dock.set_quitting(false);
        assert_eq!(dock.shown(), view(Some("1"), Some(Some(50))));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                view(None, Some(None)),
                view(Some("1"), Some(None)),
                view(Some("1"), Some(Some(50)))
            ]
        );
    }

    struct NullSink;
    impl EventSink for NullSink {
        fn emit(&self, _event: CoreEvent) {}
    }
}
