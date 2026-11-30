//! How a [`crate::Supervisor`] is set up: where it writes, which signatures it classifies with,
//! which dev Wine lock it takes, and its deadlines.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_model::UserSession;
use wtm_model::catalog::SignaturesFile;

/// Which dev Wine lock the supervisor takes before its first wineserver (ARCHITECTURE §7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevLockPolicy {
    /// `$WINTOMAC_DEV_WINE_LOCK` when set (the product; release builds never set it), else none.
    FromEnv,
    /// This lock directory (tests).
    At(PathBuf),
    /// No lock.
    None,
}

/// The supervisor's timings. The session deadlines themselves come from the plan (`Deadlines`).
#[derive(Debug, Clone)]
pub struct Timings {
    /// How long an explicitly started wineserver may take to come up.
    pub server_start: Duration,
    /// Deadline of `wineserver -k`.
    pub kill_deadline: Duration,
    /// How often a session's leader is polled for its exit (T8: classified ≤ 4 s).
    pub exit_poll: Duration,
    /// How often `wine.log` is read.
    pub tail_poll: Duration,
    /// How often the window list is read until the first window.
    pub window_poll: Duration,
    /// After the leader's exit: how long the prefix must hold no game-class process (§7.4 step
    /// 9: 2 s).
    pub quiet_after_exit: Duration,
    /// How often the prefix is scanned while waiting for that quiet.
    pub quiet_poll: Duration,
    /// A crash record with the process still alive this long afterwards is a WineDbg-style hang.
    pub hung_after_crash: Duration,
    /// Drain: the server gets its linger plus this long to exit before `wineserver -k` (§7.5).
    pub drain_grace: Duration,
    /// Sweep: SIGTERM, then SIGKILL after this (§7.5 step 3: 2 s).
    pub sweep_term_grace: Duration,
    /// R27: how long a fresh holder of the Wine lock waits for a quiet machine (30 s).
    pub quiet_wait: Duration,
    /// How long nothing of ours must run, with the dev Wine lock held and no op in flight, before
    /// the monitor gives the lock back although it saw no end itself (5 s; `lock.rs` "Level, not
    /// edge"). Longer than the gap between two steps of one operation (a stop, then the next
    /// start), so an operation keeps the lock between its steps.
    pub lock_idle_grace: Duration,
    /// How often Game Mode is probed during a shim session.
    pub game_mode_poll: Duration,
    /// How often the log-cap watchdog runs.
    pub log_cap_poll: Duration,
}

impl Default for Timings {
    fn default() -> Timings {
        Timings {
            server_start: Duration::from_secs(15),
            kill_deadline: Duration::from_secs(15),
            exit_poll: Duration::from_millis(25),
            tail_poll: Duration::from_millis(100),
            window_poll: Duration::from_secs(1),
            quiet_after_exit: Duration::from_secs(2),
            quiet_poll: Duration::from_millis(500),
            hung_after_crash: Duration::from_secs(5),
            drain_grace: Duration::from_secs(5),
            sweep_term_grace: Duration::from_secs(2),
            quiet_wait: Duration::from_secs(30),
            lock_idle_grace: Duration::from_secs(5),
            game_mode_poll: Duration::from_secs(5),
            log_cap_poll: Duration::from_secs(1),
        }
    }
}

/// The app's activation hand-off (§7.4 step 8): `NSApp.yieldActivation(to:)` then
/// `NSRunningApplication.activate()` for the game's pid; returns whether it was handed over. The
/// app passes one built on `wtm-sys::activation` (WP-1.4); a CLI or test process has none and
/// records `focus=cli`.
pub type Activator = Arc<dyn Fn(i32) -> bool + Send + Sync>;

/// Where `WineTool::Winetricks` gets the pinned winetricks: called at each run, so a script the
/// core installs while it runs is used by its next run (contract-changes "M4: WP-4.3" §7 Core 4).
/// `None`: not installed, or no `wtm-dyld-exec` wrapper beside the binary; the run is then
/// `Unsupported`, refused before it takes the lock or starts the prefix's server. The core passes
/// `wiring::winetricks_provider`.
pub type WinetricksProvider =
    Arc<dyn Fn() -> Option<crate::winetricks::WinetricksTool> + Send + Sync>;

/// Everything a supervisor needs.
#[derive(Clone)]
pub struct SupervisorConfig {
    pub session: UserSession,
    /// Host logs: `tools/<seq>-<pid>-<label>.log`, `wineserver-<prefix>.log`.
    pub logs: PathBuf,
    /// The sessions journal (`$DATA/journal/sessions`).
    pub journal: PathBuf,
    /// `catalog/signatures.toml`.
    pub signatures: SignaturesFile,
    pub lock: DevLockPolicy,
    pub timings: Timings,
    /// `wine.log` of a session (§7.7: 50 MB).
    pub session_log_cap: u64,
    /// Every other child log.
    pub child_log_cap: u64,
    /// §7.5 "Concurrency": 1 by default (the Steam client does not count); Advanced settings
    /// allow 2.
    pub max_gui_sessions: usize,
    /// The pinned winetricks for `WineTool::Winetricks`, asked for at each run: the script, the
    /// `wtm-dyld-exec` wrapper, the cache and the allowlist with its pinned payloads (M4 contracts
    /// C8; none, or a provider that yields none: `Unsupported`, before anything starts).
    pub winetricks: Option<WinetricksProvider>,
    /// The app's activation hand-off; `None` in a CLI or test process (`focus=cli`).
    pub activator: Option<Activator>,
}

impl std::fmt::Debug for SupervisorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupervisorConfig")
            .field("logs", &self.logs)
            .field("journal", &self.journal)
            .field("lock", &self.lock)
            .field("max_gui_sessions", &self.max_gui_sessions)
            .field("winetricks", &self.winetricks.is_some())
            .field("activator", &self.activator.is_some())
            .finish_non_exhaustive()
    }
}

/// The user session of this process (`HOME`, `USER`/`LOGNAME`, `TMPDIR`, a UTF-8 `LANG`), which
/// `PrefixEnv` passes to Wine (§7.3). `HOME` must be set and absolute; the rest has defaults
/// (`TMPDIR` → `/tmp`, `LANG` → `en_US.UTF-8` when it is not a UTF-8 locale, §11.3).
pub fn current_session() -> Result<UserSession, wtm_model::CoreError> {
    session_from(|k| std::env::var(k).ok())
}

fn session_from(var: impl Fn(&str) -> Option<String>) -> Result<UserSession, wtm_model::CoreError> {
    use wtm_model::{CoreError, UnixPath};
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    let path = |what: &str, v: &str| {
        UnixPath::new(v).map_err(|e| CoreError::invalid_input(format!("{what}: {e}")))
    };
    let home = var("HOME").ok_or_else(|| CoreError::internal("HOME is not set"))?;
    let user = var("USER")
        .or_else(|| var("LOGNAME"))
        .unwrap_or_else(|| "user".into());
    let tmp = var("TMPDIR").unwrap_or_else(|| "/tmp".into());
    let tmp = match tmp.trim_end_matches('/') {
        "" => "/".to_owned(),
        t => t.to_owned(),
    };
    let lang = var("LANG")
        .filter(|l| l.contains("UTF-8"))
        .unwrap_or_else(|| "en_US.UTF-8".into());
    Ok(UserSession {
        home: path("HOME", &home)?,
        logname: var("LOGNAME").unwrap_or_else(|| user.clone()),
        user,
        tmpdir: path("TMPDIR", &tmp)?,
        lang,
    })
}

impl SupervisorConfig {
    /// The product layout: host logs under `<logs>/supervisor`, the journal under
    /// `<data>/journal/sessions`, the lock from the environment.
    pub fn new(
        session: UserSession,
        data: &Path,
        logs: &Path,
        signatures: SignaturesFile,
    ) -> SupervisorConfig {
        SupervisorConfig {
            session,
            logs: logs.join("supervisor"),
            journal: crate::journal::journal_dir(data),
            signatures,
            lock: DevLockPolicy::FromEnv,
            timings: Timings::default(),
            session_log_cap: crate::logcap::SESSION_LOG_CAP,
            child_log_cap: crate::logcap::CHILD_LOG_CAP,
            max_gui_sessions: 1,
            winetricks: None,
            activator: None,
        }
    }

    pub fn with_lock(mut self, lock: DevLockPolicy) -> SupervisorConfig {
        self.lock = lock;
        self
    }

    pub fn with_timings(mut self, t: Timings) -> SupervisorConfig {
        self.timings = t;
        self
    }

    pub fn with_activator(mut self, a: Activator) -> SupervisorConfig {
        self.activator = Some(a);
        self
    }

    /// A fixed winetricks (tests, harnesses): every run gets `w`.
    pub fn with_winetricks(self, w: crate::winetricks::WinetricksTool) -> SupervisorConfig {
        self.with_winetricks_provider(Arc::new(move || Some(w.clone())))
    }

    /// A winetricks asked for at each run (the core's: the script once it is installed).
    pub fn with_winetricks_provider(mut self, p: WinetricksProvider) -> SupervisorConfig {
        self.winetricks = Some(p);
        self
    }

    /// The winetricks of a run now: the provider's answer, `None` without a provider.
    pub(crate) fn winetricks_now(&self) -> Option<crate::winetricks::WinetricksTool> {
        self.winetricks.as_ref().and_then(|p| p())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn the_session_comes_from_the_environment_with_section_11_3_defaults() {
        let s = session_from(env(&[
            ("HOME", "/Users/u"),
            ("USER", "u"),
            ("TMPDIR", "/var/folders/x/T/"),
            ("LANG", "de_DE.UTF-8"),
        ]))
        .unwrap();
        assert_eq!(s.home.as_str(), "/Users/u");
        assert_eq!((s.user.as_str(), s.logname.as_str()), ("u", "u"));
        assert_eq!(s.tmpdir.as_str(), "/var/folders/x/T");
        assert_eq!(s.lang, "de_DE.UTF-8");

        let s = session_from(env(&[("HOME", "/Users/u"), ("LANG", "C")])).unwrap();
        assert_eq!(s.tmpdir.as_str(), "/tmp");
        assert_eq!(s.lang, "en_US.UTF-8");
        assert_eq!(s.user, "user");

        assert!(session_from(env(&[])).is_err());
        assert!(session_from(env(&[("HOME", "~/x")])).is_err());
    }
}
