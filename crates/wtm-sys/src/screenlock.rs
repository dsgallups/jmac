//! Screen-lock state (`CGSSessionScreenIsLocked`), for attended-lite checks.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! `CGSessionCopyCurrentDictionary` describes the window-server session this process belongs to.
//! While the screen is locked it carries `CGSSessionScreenIsLocked = true` (the key is absent
//! when unlocked). A process with no window-server session (an SSH login, a launchd daemon) gets
//! no dictionary: that counts as locked, the conservative answer for an attended-lite check
//! (§19).

use crate::windows::cf;
use objc2_core_foundation::CFString;
use objc2_core_graphics::CGSessionCopyCurrentDictionary;

/// What the window server says about this process's login session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionState {
    /// The process has a window-server session at all.
    pub has_session: bool,
    /// The session owns the console (not switched away with fast user switching).
    pub on_console: bool,
    /// The screen is locked.
    pub locked: bool,
}

impl SessionState {
    /// Whether nobody can be looking at this session's screen: locked, switched away, or no
    /// session.
    pub fn unattended(&self) -> bool {
        !self.has_session || !self.on_console || self.locked
    }
}

/// Reads the session dictionary.
pub fn session_state() -> SessionState {
    let Some(dict) = CGSessionCopyCurrentDictionary() else {
        return SessionState {
            has_session: false,
            on_console: false,
            locked: true,
        };
    };
    let locked = cf::get_bool(
        &dict,
        &CFString::from_static_str("CGSSessionScreenIsLocked"),
    )
    .unwrap_or(false);
    let on_console =
        cf::get_bool(&dict, &CFString::from_static_str("kCGSSessionOnConsoleKey")).unwrap_or(true);
    SessionState {
        has_session: true,
        on_console,
        locked,
    }
}

/// Whether the screen counts as locked for an attended-lite check: locked, switched away, or no
/// window-server session.
pub fn is_locked() -> bool {
    session_state().unattended()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same fact from `ioreg`, the way `wtm_testkit::host` reads it today.
    fn ioreg_locked() -> bool {
        let out = std::process::Command::new("/usr/sbin/ioreg")
            .args(["-n", "Root", "-d1", "-k", "IOConsoleUsers"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let users = text
            .lines()
            .find(|l| l.contains("\"IOConsoleUsers\""))
            .unwrap_or("");
        let mut on_console = false;
        for s in users.split("},{") {
            if s.contains("\"kCGSSessionOnConsoleKey\"=Yes") {
                on_console = true;
                if s.contains("\"CGSSessionScreenIsLocked\"=Yes") {
                    return true;
                }
            }
        }
        !on_console
    }

    #[test]
    fn agrees_with_ioreg() {
        let s = session_state();
        assert!(
            s.has_session,
            "tests run inside the user's GUI login session"
        );
        assert_eq!(is_locked(), ioreg_locked(), "{s:?}");
    }
}
