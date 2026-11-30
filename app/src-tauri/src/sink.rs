//! `ChannelSink`: the core's sink seams (`EventSink`, `LogSink`, `InputSink`) over a Tauri IPC
//! `Channel<T>` (ARCHITECTURE §16.3 "One event bus", S05 §3).
//!
//! The core never sees Tauri: it calls `emit`/`line`/`input`, and this adapter serialises the value
//! into the webview's channel. A closed or reloaded webview just drops values; state lives in Rust,
//! and the reloaded page re-subscribes and gets a fresh `Snapshot`.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::ipc::{Channel, IpcResponse};
use wintomac_core::api::{InputEvent, InputSink, LogSink};
use wintomac_core::model::{CoreEvent, EventSink, LogLine};

/// Forwards values of type `T` into one webview channel.
pub struct ChannelSink<T: IpcResponse> {
    channel: Channel<T>,
    /// Set after the first failed send, so a dead channel logs once instead of per event.
    failed: AtomicBool,
}

impl<T: IpcResponse> ChannelSink<T> {
    pub fn new(channel: Channel<T>) -> ChannelSink<T> {
        ChannelSink {
            channel,
            failed: AtomicBool::new(false),
        }
    }

    fn send(&self, value: T) {
        if let Err(e) = self.channel.send(value)
            && !self.failed.swap(true, Ordering::Relaxed)
        {
            log::debug!(
                "IPC channel {} is gone ({e}); dropping its values",
                self.channel.id()
            );
        }
    }

    /// Whether a send has failed (the webview went away).
    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

impl EventSink for ChannelSink<CoreEvent> {
    fn emit(&self, event: CoreEvent) {
        self.send(event);
    }
}

impl LogSink for ChannelSink<LogLine> {
    fn line(&self, line: LogLine) {
        self.send(line);
    }
}

impl InputSink for ChannelSink<InputEvent> {
    fn input(&self, event: InputEvent) {
        self.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tauri::ipc::InvokeResponseBody;
    use wintomac_core::model::{JobEvent, JobId, LogStream, SteamEvent};

    fn recording<T: IpcResponse>() -> (ChannelSink<T>, Arc<Mutex<Vec<serde_json::Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let channel = Channel::new(move |body| {
            if let InvokeResponseBody::Json(json) = body {
                s2.lock()
                    .map_err(|_| tauri::Error::FailedToReceiveMessage)?
                    .push(serde_json::from_str(&json).map_err(tauri::Error::from)?);
            }
            Ok(())
        });
        (ChannelSink::new(channel), seen)
    }

    #[test]
    fn channel_sink_forwards_core_events_in_order_with_the_ipc_shape() {
        let (sink, seen) = recording::<CoreEvent>();
        let sink: Arc<dyn EventSink> = Arc::new(sink);
        sink.emit(CoreEvent::Job(JobEvent::Cancelled { job: JobId(7) }));
        sink.emit(CoreEvent::Steam(SteamEvent::QrRotated));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(
            seen[0],
            serde_json::json!({"type": "job", "kind": "cancelled", "job": 7})
        );
        assert_eq!(seen[1]["type"], "steam");
        assert_eq!(seen[1]["kind"], "qrRotated");
    }

    #[test]
    fn channel_sink_serves_log_and_input_streams() {
        let (logs, seen_logs) = recording::<LogLine>();
        logs.line(LogLine {
            seq: 1,
            stream: LogStream::Wine,
            text: "fixme:x".into(),
        });
        assert_eq!(seen_logs.lock().unwrap()[0]["stream"], "wine");
        let (inputs, seen_inputs) = recording::<InputEvent>();
        inputs.input(InputEvent {
            pad: "xinput-0".into(),
            control: "a".into(),
            value_milli: 1000,
        });
        assert_eq!(seen_inputs.lock().unwrap()[0]["valueMilli"], 1000);
    }

    #[test]
    fn channel_sink_swallows_a_dead_channel() {
        let sink = ChannelSink::<CoreEvent>::new(Channel::new(|_| {
            Err(tauri::Error::FailedToReceiveMessage)
        }));
        sink.emit(CoreEvent::Steam(SteamEvent::QrRotated));
        sink.emit(CoreEvent::Steam(SteamEvent::QrRotated));
        assert!(sink.has_failed());
    }
}
