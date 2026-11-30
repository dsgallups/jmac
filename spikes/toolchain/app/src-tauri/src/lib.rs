//! wintomac-app (toolchain spike): thin Tauri layer over wintomac-core.
//!
//! Proves: typed commands via tauri-specta, and a `Channel<CoreEvent>` that streams a core job's
//! progress into the webview.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tokio_util::sync::CancellationToken;
use wintomac_core::{CoreError, CoreEvent, EventSink, FakeJobSpec, JobEvent, JobId, JobManager};

/// Error type every command returns. Serialises to `{ kind, message }` so the UI can branch on `kind`.
#[derive(Debug, thiserror::Error, Serialize, specta::Type)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum IpcError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found: {0}")]
    NotFound(String),
}

impl From<CoreError> for IpcError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::InvalidSpec(m) => IpcError::InvalidInput(m),
        }
    }
}

#[derive(Default)]
pub struct AppState {
    jobs: Arc<JobManager>,
    cancels: Arc<Mutex<HashMap<JobId, CancellationToken>>>,
}

/// Forwards core events into a Tauri IPC channel (the `EventSink` seam).
struct ChannelSink {
    channel: Channel<CoreEvent>,
    cancels: Arc<Mutex<HashMap<JobId, CancellationToken>>>,
}

impl EventSink for ChannelSink {
    fn emit(&self, event: CoreEvent) {
        if let CoreEvent::Job(
            JobEvent::Finished { job, .. } | JobEvent::Cancelled { job, .. } | JobEvent::Failed { job, .. },
        ) = &event
        {
            self.cancels.lock().unwrap().remove(job);
        }
        // A closed webview just drops events; job state lives in Rust.
        let _ = self.channel.send(event);
    }
}

/// Versions of the app and the core.
#[tauri::command]
#[specta::specta]
async fn app_info() -> Result<AppInfo, IpcError> {
    Ok(AppInfo {
        app_version: env!("CARGO_PKG_VERSION").into(),
        core_version: wintomac_core::VERSION.into(),
        tauri_version: tauri::VERSION.into(),
    })
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub app_version: String,
    pub core_version: String,
    pub tauri_version: String,
}

/// Start the core's fake long job; its events stream over `on_event`. Returns at once.
#[tauri::command]
#[specta::specta]
async fn start_fake_job(
    state: State<'_, AppState>,
    spec: FakeJobSpec,
    on_event: Channel<CoreEvent>,
) -> Result<JobId, IpcError> {
    let cancel = CancellationToken::new();
    let sink = Arc::new(ChannelSink { channel: on_event, cancels: state.cancels.clone() });
    // Hold the lock across start so a very short job cannot finish before it is registered.
    let mut cancels = state.cancels.lock().unwrap();
    let (id, _handle) = state.jobs.start_fake(spec, sink, cancel.clone())?;
    cancels.insert(id, cancel);
    Ok(id)
}

/// Cancel a running job.
#[tauri::command]
#[specta::specta]
async fn cancel_job(state: State<'_, AppState>, job: JobId) -> Result<(), IpcError> {
    let token = state.cancels.lock().unwrap().remove(&job);
    match token {
        Some(t) => {
            t.cancel();
            Ok(())
        }
        None => Err(IpcError::NotFound(format!("job {}", job.0))),
    }
}

/// Self-test (CI smoke): set `WINTOMAC_SELFTEST=steps,step_ms,burst` and the UI runs a job plus a
/// channel burst, reports via `selftest_report`, and the app exits (code 0 = ok).
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelftestConfig {
    pub steps: u32,
    pub step_ms: u32,
    pub burst: u32,
}

#[derive(Debug, Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelftestReport {
    pub ok: bool,
    pub job_events: u32,
    pub progress_events: u32,
    pub final_kind: String,
    pub first_event_ms: f64,
    pub job_total_ms: f64,
    pub burst_received: u32,
    pub burst_js_ms: f64,
    pub burst_rust_ms: f64,
    /// Step at which the cancel probe job stopped (negative = cancel path failed).
    pub cancelled_at: i32,
    pub notes: Vec<String>,
}

fn selftest_env() -> Option<SelftestConfig> {
    let v = std::env::var("WINTOMAC_SELFTEST").ok()?;
    let n: Vec<u32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    Some(SelftestConfig {
        steps: *n.first().unwrap_or(&20),
        step_ms: *n.get(1).unwrap_or(&25),
        burst: *n.get(2).unwrap_or(&10_000),
    })
}

#[tauri::command]
#[specta::specta]
async fn selftest_config() -> Result<Option<SelftestConfig>, IpcError> {
    Ok(selftest_env())
}

#[tauri::command]
#[specta::specta]
async fn selftest_report(app: tauri::AppHandle, report: SelftestReport) -> Result<(), IpcError> {
    println!("SELFTEST {}", serde_json::to_string(&report).unwrap());
    app.exit(if report.ok { 0 } else { 1 });
    Ok(())
}

/// Send `n` events over a channel as fast as possible (throughput probe). Returns Rust-side ms.
#[tauri::command]
#[specta::specta]
async fn channel_burst(n: u32, on_event: Channel<CoreEvent>) -> Result<f64, IpcError> {
    let t = std::time::Instant::now();
    for i in 1..=n {
        on_event
            .send(CoreEvent::Job(JobEvent::Progress { job: JobId(0), done: i, total: n, message: String::new() }))
            .map_err(|e| IpcError::InvalidInput(e.to_string()))?;
    }
    Ok(t.elapsed().as_secs_f64() * 1000.0)
}

/// The single source of truth for commands and exported types.
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new().commands(tauri_specta::collect_commands![
        app_info,
        start_fake_job,
        cancel_job,
        selftest_config,
        selftest_report,
        channel_burst,
    ])
}

pub const BINDINGS_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/lib/bindings.ts");

pub fn export_bindings() -> Result<(), String> {
    specta_builder()
        .export(
            specta_typescript::Typescript::default(),
            BINDINGS_PATH,
        )
        .map_err(|e| e.to_string())
}

pub fn run() {
    let builder = specta_builder();
    #[cfg(debug_assertions)]
    export_bindings().expect("failed to export TypeScript bindings");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
        }))
        .manage(AppState::default())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            if selftest_env().is_some() {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    eprintln!("SELFTEST timeout");
                    handle.exit(2);
                });
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    #[test]
    fn export_typescript_bindings() {
        super::export_bindings().unwrap();
        let ts = std::fs::read_to_string(super::BINDINGS_PATH).unwrap();
        assert!(ts.contains("startFakeJob"), "{ts}");
        assert!(ts.contains("Channel<CoreEvent>"), "{ts}");
    }
}
