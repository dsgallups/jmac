//! wintomac-core (toolchain spike): Tauri-free domain logic.
//!
//! Only what the toolchain spike needs: the event model, an `EventSink` seam that the CLI
//! (stdout) and the Tauri app (IPC Channel) both implement, and a fake long-running job with
//! progress coalescing and cancellation.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Identifier of a background job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct JobId(pub u32);

/// Everything the core reports to a UI. Internally tagged so TS gets a discriminated union.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CoreEvent {
    Job(JobEvent),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum JobEvent {
    Started { job: JobId, label: String, total: u32 },
    Progress { job: JobId, done: u32, total: u32, message: String },
    Finished { job: JobId, elapsed_ms: u32 },
    Cancelled { job: JobId, done: u32 },
    Failed { job: JobId, error: String },
}

/// Where core events go. The CLI prints them, the app forwards them over a Tauri Channel.
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: CoreEvent);
}

impl<F> EventSink for F
where
    F: Fn(CoreEvent) + Send + Sync + 'static,
{
    fn emit(&self, event: CoreEvent) {
        self(event)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct FakeJobSpec {
    pub label: String,
    /// Number of work units.
    pub steps: u32,
    /// Simulated time per unit.
    pub step_ms: u32,
    /// Fail after this many units (to exercise the error path).
    pub fail_at: Option<u32>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CoreError {
    #[error("invalid job spec: {0}")]
    InvalidSpec(String),
}

/// Minimum interval between two Progress events for one job (~10 Hz).
pub const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);

/// Starts jobs on the ambient tokio runtime and hands out ids.
#[derive(Default)]
pub struct JobManager {
    next: AtomicU64,
}

impl JobManager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Validate, spawn, and return immediately. Progress goes to `sink`.
    pub fn start_fake(
        &self,
        spec: FakeJobSpec,
        sink: Arc<dyn EventSink>,
        cancel: CancellationToken,
    ) -> Result<(JobId, tokio::task::JoinHandle<()>), CoreError> {
        if spec.steps == 0 {
            return Err(CoreError::InvalidSpec("steps must be > 0".into()));
        }
        if spec.step_ms > 60_000 {
            return Err(CoreError::InvalidSpec("step_ms must be <= 60000".into()));
        }
        let id = JobId(self.next.fetch_add(1, Ordering::Relaxed) as u32 + 1);
        let handle = tokio::spawn(run_fake_job(id, spec, sink, cancel));
        Ok((id, handle))
    }
}

/// A fake long job: sleeps `step_ms` per step, reports coalesced progress, honours cancellation.
pub async fn run_fake_job(
    id: JobId,
    spec: FakeJobSpec,
    sink: Arc<dyn EventSink>,
    cancel: CancellationToken,
) {
    let start = tokio::time::Instant::now();
    let total = spec.steps;
    sink.emit(CoreEvent::Job(JobEvent::Started {
        job: id,
        label: spec.label.clone(),
        total,
    }));
    let mut last_emit: Option<tokio::time::Instant> = None;
    for done in 1..=total {
        tokio::select! {
            _ = cancel.cancelled() => {
                sink.emit(CoreEvent::Job(JobEvent::Cancelled { job: id, done: done - 1 }));
                return;
            }
            _ = tokio::time::sleep(Duration::from_millis(spec.step_ms as u64)) => {}
        }
        if spec.fail_at == Some(done) {
            sink.emit(CoreEvent::Job(JobEvent::Failed {
                job: id,
                error: format!("simulated failure at step {done}"),
            }));
            return;
        }
        let now = tokio::time::Instant::now();
        let due = last_emit.is_none_or(|t| now.duration_since(t) >= PROGRESS_MIN_INTERVAL);
        if due || done == total {
            last_emit = Some(now);
            sink.emit(CoreEvent::Job(JobEvent::Progress {
                job: id,
                done,
                total,
                message: format!("{}: step {done}/{total}", spec.label),
            }));
        }
    }
    sink.emit(CoreEvent::Job(JobEvent::Finished {
        job: id,
        elapsed_ms: start.elapsed().as_millis() as u32,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn collector() -> (Arc<Mutex<Vec<CoreEvent>>>, Arc<dyn EventSink>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let e2 = events.clone();
        let sink: Arc<dyn EventSink> = Arc::new(move |e: CoreEvent| e2.lock().unwrap().push(e));
        (events, sink)
    }

    fn spec(steps: u32, step_ms: u32) -> FakeJobSpec {
        FakeJobSpec { label: "t".into(), steps, step_ms, fail_at: None }
    }

    #[tokio::test(start_paused = true)]
    async fn fake_job_reports_start_progress_finish_and_coalesces() {
        let (events, sink) = collector();
        let jm = JobManager::new();
        // 50 steps x 10 ms = 500 ms of virtual time -> progress at most every 100 ms + the last one.
        let (id, h) = jm.start_fake(spec(50, 10), sink, CancellationToken::new()).unwrap();
        h.await.unwrap();
        let ev = events.lock().unwrap();
        assert_eq!(ev.first(), Some(&CoreEvent::Job(JobEvent::Started { job: id, label: "t".into(), total: 50 })));
        assert!(matches!(ev.last(), Some(CoreEvent::Job(JobEvent::Finished { .. }))));
        let progress: Vec<u32> = ev
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Job(JobEvent::Progress { done, .. }) => Some(*done),
                _ => None,
            })
            .collect();
        assert_eq!(*progress.last().unwrap(), 50);
        assert!(progress.len() <= 7, "coalescing failed: {} progress events", progress.len());
        assert!(progress.windows(2).all(|w| w[0] < w[1]), "progress must be monotonic");
    }

    #[tokio::test(start_paused = true)]
    async fn fake_job_cancels() {
        let (events, sink) = collector();
        let cancel = CancellationToken::new();
        let (_, h) = JobManager::new().start_fake(spec(1000, 10), sink, cancel.clone()).unwrap();
        tokio::time::sleep(Duration::from_millis(55)).await;
        cancel.cancel();
        h.await.unwrap();
        let ev = events.lock().unwrap();
        assert!(matches!(ev.last(), Some(CoreEvent::Job(JobEvent::Cancelled { done, .. })) if *done < 1000));
    }

    #[tokio::test(start_paused = true)]
    async fn fake_job_fails_and_rejects_bad_spec() {
        let (events, sink) = collector();
        let mut s = spec(10, 1);
        s.fail_at = Some(3);
        let (_, h) = JobManager::new().start_fake(s, sink.clone(), CancellationToken::new()).unwrap();
        h.await.unwrap();
        assert!(matches!(events.lock().unwrap().last(), Some(CoreEvent::Job(JobEvent::Failed { .. }))));
        let err = JobManager::new().start_fake(spec(0, 1), sink, CancellationToken::new()).unwrap_err();
        assert_eq!(err, CoreError::InvalidSpec("steps must be > 0".into()));
    }

    #[test]
    fn event_json_shape_is_a_tagged_union() {
        let e = CoreEvent::Job(JobEvent::Progress { job: JobId(7), done: 1, total: 2, message: "m".into() });
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"job","kind":"progress","job":7,"done":1,"total":2,"message":"m"}"#
        );
        let f = CoreEvent::Job(JobEvent::Finished { job: JobId(7), elapsed_ms: 5 });
        assert_eq!(serde_json::to_string(&f).unwrap(), r#"{"type":"job","kind":"finished","job":7,"elapsedMs":5}"#);
    }
}
