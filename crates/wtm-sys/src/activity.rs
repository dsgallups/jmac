//! `NSProcessInfo` activities (no App Nap, no idle sleep while a game runs).
//!
//! Owner: WP-1.4 (Platform) in M1; WP-6.5 (Supervisor) from M6. Pre-declared empty by WP-0.1.
//!
//! wintomac holds an activity while it supervises a session or runs a job, so App Nap never
//! throttles the watcher threads and the Mac does not idle-sleep under a running install. The
//! game's own process is not affected by our activity; it is a separate app.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};

/// `NSActivityOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ActivityOptions(u64);

impl ActivityOptions {
    pub const IDLE_DISPLAY_SLEEP_DISABLED: ActivityOptions = ActivityOptions(1 << 40);
    pub const IDLE_SYSTEM_SLEEP_DISABLED: ActivityOptions = ActivityOptions(1 << 20);
    pub const SUDDEN_TERMINATION_DISABLED: ActivityOptions = ActivityOptions(1 << 14);
    pub const AUTOMATIC_TERMINATION_DISABLED: ActivityOptions = ActivityOptions(1 << 15);
    /// `NSActivityUserInitiated` (includes idle-system-sleep disabled).
    pub const USER_INITIATED: ActivityOptions = ActivityOptions(0x00FF_FFFF | (1 << 20));
    /// `NSActivityUserInitiatedAllowingIdleSystemSleep`.
    pub const USER_INITIATED_ALLOWING_IDLE_SLEEP: ActivityOptions = ActivityOptions(0x00FF_FFFF);
    pub const BACKGROUND: ActivityOptions = ActivityOptions(0x0000_00FF);
    pub const LATENCY_CRITICAL: ActivityOptions = ActivityOptions(0xFF_0000_0000);

    /// While a game session runs: user-initiated and latency-critical (no App Nap, no timer
    /// coalescing for the watchers), and no idle sleep.
    pub const GAME_SESSION: ActivityOptions =
        ActivityOptions(Self::USER_INITIATED.0 | Self::LATENCY_CRITICAL.0);
    /// While a job (download, install, template build) runs.
    pub const JOB: ActivityOptions = Self::USER_INITIATED;

    pub fn bits(self) -> u64 {
        self.0
    }
}

impl std::ops::BitOr for ActivityOptions {
    type Output = ActivityOptions;
    fn bitor(self, rhs: ActivityOptions) -> ActivityOptions {
        ActivityOptions(self.0 | rhs.0)
    }
}

/// A running activity; dropping it ends it.
pub struct Activity {
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    reason: String,
}

// SAFETY: NSProcessInfo is thread-safe and its activity tokens are immutable objects that
// `endActivity:` accepts from any thread; the token is only ever passed back to it.
unsafe impl Send for Activity {}
// SAFETY: as above; `&Activity` exposes only the reason string.
unsafe impl Sync for Activity {}

impl std::fmt::Debug for Activity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Activity")
            .field("reason", &self.reason)
            .finish()
    }
}

impl Activity {
    /// `-[NSProcessInfo beginActivityWithOptions:reason:]`.
    pub fn begin(options: ActivityOptions, reason: &str) -> Activity {
        let info = NSProcessInfo::processInfo();
        let token = info.beginActivityWithOptions_reason(
            NSActivityOptions(options.bits()),
            &NSString::from_str(reason),
        );
        Activity {
            token,
            reason: reason.to_owned(),
        }
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        // SAFETY: the token came from beginActivityWithOptions:reason: and is ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.token) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assertions() -> String {
        let out = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn an_activity_holds_a_power_assertion_until_dropped() {
        let reason = format!("wtm-sys activity test {}", std::process::id());
        let a = Activity::begin(ActivityOptions::JOB, &reason);
        assert_eq!(a.reason(), reason);
        let t0 = std::time::Instant::now();
        while !assertions().contains(&reason) {
            assert!(
                t0.elapsed() < std::time::Duration::from_secs(5),
                "no assertion named {reason:?} in pmset:\n{}",
                assertions()
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // An activity can move to another thread (the supervisor holds it across awaits).
        let a = std::thread::spawn(move || a).join().unwrap();
        drop(a);
        let t0 = std::time::Instant::now();
        while assertions().contains(&reason) {
            assert!(
                t0.elapsed() < std::time::Duration::from_secs(5),
                "the assertion outlived the activity"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            ActivityOptions::GAME_SESSION.bits() & ActivityOptions::LATENCY_CRITICAL.bits(),
            ActivityOptions::LATENCY_CRITICAL.bits()
        );
    }
}
