//! Crash handling for the web content (ARCHITECTURE §16.4 "The app reloads the window when the
//! WebView content process terminates").
//!
//! WebKit runs the page in a separate WebContent process. When it dies (a WebKit crash, memory
//! pressure, a GPU reset), the window goes blank. The app reloads the page; the reloaded UI
//! re-subscribes and rebuilds its state from the core's `Snapshot`, because truth lives in Rust.
//! A page that keeps crashing is not reloaded forever: after [`MAX_RELOADS`] within
//! [`WINDOW`] the app shows a native alert instead.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::Manager;

/// Reloads allowed within [`WINDOW`].
pub const MAX_RELOADS: usize = 3;
/// The sliding window for [`MAX_RELOADS`].
pub const WINDOW: Duration = Duration::from_secs(60);

/// What to do after a content-process termination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnTerminate {
    Reload,
    /// Too many terminations in a row: tell the user instead of looping.
    GiveUp,
}

/// Counts terminations in a sliding window.
#[derive(Debug, Default)]
pub struct ReloadPolicy {
    recent: Mutex<VecDeque<Instant>>,
}

impl ReloadPolicy {
    pub fn on_terminate(&self, now: Instant) -> OnTerminate {
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        while recent
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= WINDOW)
        {
            recent.pop_front();
        }
        if recent.len() >= MAX_RELOADS {
            return OnTerminate::GiveUp;
        }
        recent.push_back(now);
        OnTerminate::Reload
    }
}

/// The handler installed with `tauri::Builder::on_web_content_process_terminate`.
pub fn handle_terminate<R: tauri::Runtime>(policy: &ReloadPolicy, webview: &tauri::Webview<R>) {
    match policy.on_terminate(Instant::now()) {
        OnTerminate::Reload => {
            log::warn!(
                "web content process of `{}` terminated; reloading",
                webview.label()
            );
            if let Err(e) = webview.reload() {
                log::error!("reloading `{}` failed: {e}", webview.label());
            }
        }
        OnTerminate::GiveUp => {
            log::error!(
                "web content process of `{}` terminated {MAX_RELOADS} times within {} s; not reloading again",
                webview.label(),
                WINDOW.as_secs()
            );
            crate::alert::keeps_crashing(webview.app_handle());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_policy_reloads_then_gives_up_then_recovers() {
        let p = ReloadPolicy::default();
        let t0 = Instant::now();
        for i in 0..MAX_RELOADS {
            assert_eq!(
                p.on_terminate(t0 + Duration::from_secs(i as u64)),
                OnTerminate::Reload
            );
        }
        assert_eq!(
            p.on_terminate(t0 + Duration::from_secs(10)),
            OnTerminate::GiveUp
        );
        // Once the first termination leaves the window, one more reload is allowed.
        assert_eq!(p.on_terminate(t0 + WINDOW), OnTerminate::Reload);
        assert_eq!(
            p.on_terminate(t0 + WINDOW + Duration::from_millis(1)),
            OnTerminate::GiveUp
        );
    }
}
