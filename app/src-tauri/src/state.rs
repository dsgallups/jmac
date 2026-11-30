//! How the app was started (`WINTOMAC_FAKE_CORE`, `WINTOMAC_SELFTEST`) and the state every
//! command reaches through `tauri::State<AppState>`.

use crate::dock::DockBadge;
use crate::events::AppEventHub;
use crate::notify::Notifier;
use crate::quit::QuitGate;
use std::ffi::OsString;
use std::sync::{Arc, Mutex};
use wintomac_core::CoreApi;

/// Start-up switches, read once from the environment (ARCHITECTURE §16.3 "Parallel UI work",
/// S05 §3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mode {
    /// `WINTOMAC_FAKE_CORE=1`: serve every command from the scripted `FakeCore`.
    pub fake_core: bool,
    /// `WINTOMAC_SELFTEST=<suite>`: the UI runs that suite inside the real WKWebView, reports
    /// through `selftest_report`, and the app exits 0 (pass) or 1 (fail); 2 on the watchdog.
    pub selftest: Option<String>,
}

impl Mode {
    pub fn from_env() -> Mode {
        Mode::from_vars(|k| std::env::var_os(k))
    }

    /// `env` returns a variable's value. `WINTOMAC_FAKE_CORE` must be exactly `1` (as in the CLI);
    /// a suite name is lowercase ASCII letters, digits and `-` (anything else is kept verbatim so
    /// the UI can report it as unknown).
    pub fn from_vars(env: impl Fn(&str) -> Option<OsString>) -> Mode {
        let fake_core = env("WINTOMAC_FAKE_CORE").is_some_and(|v| v == "1");
        let selftest = env("WINTOMAC_SELFTEST")
            .map(|v| v.to_string_lossy().trim().to_owned())
            .filter(|v| !v.is_empty());
        Mode {
            fake_core,
            selftest,
        }
    }

    /// Whether this process is a self-test run (no single-instance hand-off, no saved window
    /// geometry, a watchdog).
    pub fn is_selftest(&self) -> bool {
        self.selftest.is_some()
    }

    /// Whether this is the `quit` self-test ([`crate::selftest::QUIT_SUITE`]).
    pub fn is_quit_suite(&self) -> bool {
        self.selftest.as_deref() == Some(crate::selftest::QUIT_SUITE)
    }

    /// Whether the app's exit stops live games: the product, and the suite that tests it. No other
    /// self-test: it must not stop a game the user is playing on the same machine.
    pub fn stops_games_at_exit(&self) -> bool {
        !self.is_selftest() || self.is_quit_suite()
    }
}

/// What every command can reach.
pub struct AppState {
    pub core: Arc<dyn CoreApi>,
    pub mode: Mode,
    /// App-level pushes to the UI (deep links, menu clicks), separate from the core's event bus.
    pub app_events: AppEventHub,
    /// The Dock tile's badge and progress bar, following the core's jobs (§16.1).
    pub dock: Arc<DockBadge>,
    /// Native notifications, following the same events (§16.1 "Feedback", [`crate::notify`]).
    pub notifier: Arc<Notifier>,
    /// The release page of the last `update_check` that found a newer wintomac: the only URL
    /// `open_release_page` opens (§24 "Open download page").
    pub release_url: Mutex<Option<String>>,
    /// Where the app's quit stands ([`crate::quit`]).
    pub quit: Arc<QuitGate>,
}

impl AppState {
    pub fn new(core: Arc<dyn CoreApi>, mode: Mode) -> AppState {
        let policy = Notifier::policy_for(mode.selftest.as_deref());
        AppState {
            core,
            mode,
            app_events: AppEventHub::default(),
            dock: Arc::new(DockBadge::default()),
            notifier: Arc::new(Notifier::new(policy)),
            release_url: Mutex::new(None),
            quit: Arc::new(QuitGate::default()),
        }
    }

    /// Records the release page `update_check` found (`None` clears it).
    pub fn set_release_page(&self, url: Option<String>) {
        *self.release_url.lock().unwrap_or_else(|p| p.into_inner()) = url;
    }

    /// The recorded release page, if it is an `https://` URL.
    pub fn release_page(&self) -> Option<String> {
        self.release_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .filter(|u| is_release_url(u))
    }
}

/// An `https://` URL with a host and no whitespace or control characters: what "Open download
/// page" may hand to the system browser.
pub fn is_release_url(u: &str) -> bool {
    u.len() <= 2048
        && u.strip_prefix("https://")
            .and_then(|rest| rest.split(['/', '?', '#']).next())
            .is_some_and(|host| !host.is_empty() && !host.contains('@'))
        && !u.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn only_the_product_and_the_quit_suite_stop_games_at_exit() {
        let suite = |s: &str| Mode {
            selftest: Some(s.into()),
            ..Mode::default()
        };
        assert!(Mode::default().stops_games_at_exit());
        assert!(suite("quit").stops_games_at_exit());
        assert!(!suite("ui").stops_games_at_exit());
        assert!(!suite("smoke-real").stops_games_at_exit());
    }

    #[test]
    fn mode_reads_fake_core_and_selftest() {
        assert_eq!(Mode::from_vars(env(&[])), Mode::default());
        let m = Mode::from_vars(env(&[
            ("WINTOMAC_FAKE_CORE", "1"),
            ("WINTOMAC_SELFTEST", " ui "),
        ]));
        assert!(m.fake_core);
        assert_eq!(m.selftest.as_deref(), Some("ui"));
        assert!(m.is_selftest());
    }

    #[test]
    fn release_page_is_https_only() {
        let st = AppState::new(Arc::new(wintomac_core::FakeCore::new()), Mode::default());
        assert_eq!(st.release_page(), None);
        st.set_release_page(Some("https://github.com/o/r/releases/tag/v0.2.0".into()));
        assert_eq!(
            st.release_page().as_deref(),
            Some("https://github.com/o/r/releases/tag/v0.2.0")
        );
        for bad in [
            "http://example.com/",
            "file:///etc/passwd",
            "https://",
            "https://user@host/",
            "https://host/a b",
            "javascript:alert(1)",
        ] {
            st.set_release_page(Some(bad.into()));
            assert_eq!(st.release_page(), None, "{bad}");
        }
    }

    #[test]
    fn mode_fake_core_must_be_exactly_one() {
        for v in ["0", "true", "yes", ""] {
            assert!(
                !Mode::from_vars(env(&[("WINTOMAC_FAKE_CORE", v)])).fake_core,
                "{v}"
            );
        }
        assert!(
            Mode::from_vars(env(&[("WINTOMAC_SELFTEST", "  ")]))
                .selftest
                .is_none()
        );
    }
}
