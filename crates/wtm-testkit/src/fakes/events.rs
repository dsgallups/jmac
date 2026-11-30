//! Recording `EventSink` and `ProgressObserver`, and contexts built on them.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use wtm_model::{
    CancellationToken, CoreEvent, EventSink, JobCx, Progress, ProgressObserver, ProgressSink,
    SessionIo, UnixPath,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// An `EventSink` that keeps every event.
#[derive(Debug, Default)]
pub struct RecordingSink {
    events: Mutex<Vec<CoreEvent>>,
}

impl RecordingSink {
    pub fn new() -> Arc<RecordingSink> {
        Arc::new(RecordingSink::default())
    }

    pub fn events(&self) -> Vec<CoreEvent> {
        lock(&self.events).clone()
    }

    pub fn len(&self) -> usize {
        lock(&self.events).len()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.events).is_empty()
    }

    pub fn clear(&self) {
        lock(&self.events).clear();
    }
}

impl EventSink for RecordingSink {
    fn emit(&self, event: CoreEvent) {
        lock(&self.events).push(event);
    }
}

/// A `ProgressObserver` that keeps every report and step.
#[derive(Debug, Default)]
pub struct RecordingProgress {
    reports: Mutex<Vec<Progress>>,
    steps: Mutex<Vec<(u16, u16, String)>>,
}

impl RecordingProgress {
    pub fn new() -> Arc<RecordingProgress> {
        Arc::new(RecordingProgress::default())
    }

    pub fn reports(&self) -> Vec<Progress> {
        lock(&self.reports).clone()
    }

    pub fn steps(&self) -> Vec<(u16, u16, String)> {
        lock(&self.steps).clone()
    }
}

impl ProgressObserver for RecordingProgress {
    fn progress(&self, p: &Progress) {
        lock(&self.reports).push(p.clone());
    }

    fn step(&self, step: u16, of: u16, label: &str) {
        lock(&self.steps).push((step, of, label.to_owned()));
    }
}

/// A job context that records its events and progress.
pub fn recording_job_cx() -> (JobCx, Arc<RecordingSink>, Arc<RecordingProgress>) {
    let sink = RecordingSink::new();
    let progress = RecordingProgress::new();
    let cx = JobCx::new(
        CancellationToken::new(),
        ProgressSink::new(progress.clone()),
        sink.clone(),
    );
    (cx, sink, progress)
}

/// Session I/O on `dir` that records its events.
pub fn recording_session_io(
    dir: &Path,
) -> Result<(SessionIo, Arc<RecordingSink>), wtm_model::CoreError> {
    let sink = RecordingSink::new();
    let io = SessionIo {
        dir: UnixPath::new(dir).map_err(|e| wtm_model::CoreError::invalid_input(e.to_string()))?,
        events: sink.clone(),
        cancel: CancellationToken::new(),
    };
    Ok((io, sink))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{SteamClientState, SteamEvent};

    #[test]
    fn records_events_and_progress() {
        let (cx, sink, progress) = recording_job_cx();
        cx.events.emit(CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::Ready,
        }));
        cx.progress.step(1, 2, "fetch");
        cx.progress.bytes("fetch", 5, Some(10));
        assert_eq!(sink.len(), 1);
        assert!(!sink.is_empty());
        assert_eq!(progress.steps(), [(1, 2, "fetch".to_owned())]);
        assert_eq!(progress.reports()[0].phase, "fetch");
        sink.clear();
        assert!(sink.is_empty());
        let d = tempfile::tempdir().unwrap();
        let (io, _) = recording_session_io(d.path()).unwrap();
        assert!(!io.cancel.is_cancelled());
    }
}
