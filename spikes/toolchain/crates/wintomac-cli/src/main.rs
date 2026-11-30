//! wintomac CLI (toolchain spike): runs the core's fake job and prints its events.
//! Usage: wintomac [fake-job [STEPS [STEP_MS]]]
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use wintomac_core::{CoreEvent, EventSink, FakeJobSpec, JobEvent, JobManager};

struct StdoutSink;
impl EventSink for StdoutSink {
    fn emit(&self, event: CoreEvent) {
        match event {
            CoreEvent::Job(JobEvent::Progress { done, total, .. }) => println!("progress {done}/{total}"),
            other => println!("{other:?}"),
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("fake-job") => {
            let steps = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20);
            let step_ms = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(50);
            let spec = FakeJobSpec { label: "cli".into(), steps, step_ms, fail_at: None };
            let jm = JobManager::new();
            let (_, handle) = jm
                .start_fake(spec, Arc::new(StdoutSink), CancellationToken::new())
                .unwrap_or_else(|e| {
                    eprintln!("error: {e}");
                    std::process::exit(2)
                });
            handle.await.expect("job panicked");
        }
        _ => println!("wintomac-cli {} (core {})", env!("CARGO_PKG_VERSION"), wintomac_core::VERSION),
    }
}
