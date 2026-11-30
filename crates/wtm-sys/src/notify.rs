//! `notify(3)` key reader (Game Mode state).
//!
//! Owner: WP-1.4 (Platform) in M1; WP-4.2 (Supervisor) from M4. Pre-declared empty by WP-0.1.
//!
//! gamepolicyd publishes the Game Mode state as the state of the notify key
//! `com.apple.system.game_mode_status_changed`: 0 = off, 1 = on, 2 = paused [M S04]. The key is
//! global (not per game), so it is a best-effort signal (§11.6, §15.6 step 4). The UI chip, the
//! A-lite Game Mode case and the stub's bounded wait read it through [`game_mode`] or a
//! [`NotifyKey`].

use std::ffi::CString;
use std::io;
use std::time::{Duration, Instant};
use wtm_model::GameModeState;

/// The Game Mode state key [M S04].
pub const GAME_MODE_KEY: &str = "com.apple.system.game_mode_status_changed";

const NOTIFY_STATUS_OK: u32 = 0;

unsafe extern "C" {
    // <notify.h>, in libSystem.
    fn notify_register_check(name: *const libc::c_char, out_token: *mut libc::c_int) -> u32;
    fn notify_check(token: libc::c_int, check: *mut libc::c_int) -> u32;
    fn notify_get_state(token: libc::c_int, state64: *mut u64) -> u32;
    fn notify_set_state(token: libc::c_int, state64: u64) -> u32;
    fn notify_post(name: *const libc::c_char) -> u32;
    fn notify_cancel(token: libc::c_int) -> u32;
}

fn status(what: &str, rc: u32) -> io::Result<()> {
    if rc == NOTIFY_STATUS_OK {
        Ok(())
    } else {
        Err(io::Error::other(format!("{what}: notify status {rc}")))
    }
}

fn cname(name: &str) -> io::Result<CString> {
    CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "notify name contains NUL"))
}

/// A registration for one notify key (cancelled on drop).
#[derive(Debug)]
pub struct NotifyKey {
    token: libc::c_int,
    name: String,
}

impl NotifyKey {
    /// `notify_register_check`.
    pub fn register(name: &str) -> io::Result<NotifyKey> {
        let c = cname(name)?;
        let mut token: libc::c_int = 0;
        // SAFETY: `c` is a valid C string; `token` is a valid out-pointer.
        status("notify_register_check", unsafe {
            notify_register_check(c.as_ptr(), &mut token)
        })?;
        Ok(NotifyKey {
            token,
            name: name.to_owned(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The key's current 64-bit state.
    pub fn state(&self) -> io::Result<u64> {
        let mut v: u64 = 0;
        // SAFETY: a registered token and a valid out-pointer.
        status("notify_get_state", unsafe {
            notify_get_state(self.token, &mut v)
        })?;
        Ok(v)
    }

    /// Sets the key's state (only for keys this process may write; tests use private keys).
    pub fn set_state(&self, v: u64) -> io::Result<()> {
        // SAFETY: a registered token.
        status("notify_set_state", unsafe {
            notify_set_state(self.token, v)
        })
    }

    /// Whether the key was posted since the last call (the first call after registering is
    /// always `true`).
    pub fn changed(&self) -> io::Result<bool> {
        let mut c: libc::c_int = 0;
        // SAFETY: a registered token and a valid out-pointer.
        status("notify_check", unsafe { notify_check(self.token, &mut c) })?;
        Ok(c != 0)
    }

    /// Polls the state every 10 ms until `pred` holds or `timeout` passes; returns the last state
    /// and whether `pred` held. Bounded by construction (the stub's ≤ 1.5 s wait, §15.6).
    pub fn wait_until(
        &self,
        timeout: Duration,
        pred: impl Fn(u64) -> bool,
    ) -> io::Result<(u64, bool)> {
        let deadline = Instant::now() + timeout;
        loop {
            let v = self.state()?;
            if pred(v) {
                return Ok((v, true));
            }
            if Instant::now() >= deadline {
                return Ok((v, false));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for NotifyKey {
    fn drop(&mut self) {
        // SAFETY: the token was returned by notify_register_check and is cancelled once.
        unsafe {
            notify_cancel(self.token);
        }
    }
}

/// Posts `name` (wakes every registration for it).
pub fn post(name: &str) -> io::Result<()> {
    let c = cname(name)?;
    // SAFETY: `c` is a valid C string.
    status("notify_post", unsafe { notify_post(c.as_ptr()) })
}

/// The value of the Game Mode key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameModeNotify {
    Off,
    On,
    Paused,
    Other(u64),
}

impl GameModeNotify {
    pub fn from_state(v: u64) -> GameModeNotify {
        match v {
            0 => GameModeNotify::Off,
            1 => GameModeNotify::On,
            2 => GameModeNotify::Paused,
            n => GameModeNotify::Other(n),
        }
    }

    /// The model state the UI chip shows (§11.6). "Identified" needs gamepolicyd's log or a
    /// running identified game; the key alone says off, on or paused.
    pub fn to_model(self) -> GameModeState {
        match self {
            GameModeNotify::On => GameModeState::On,
            GameModeNotify::Paused => GameModeState::Paused,
            GameModeNotify::Off | GameModeNotify::Other(_) => GameModeState::NotEligible,
        }
    }
}

/// The current Game Mode state (one-shot read).
pub fn game_mode() -> io::Result<GameModeNotify> {
    Ok(GameModeNotify::from_state(
        NotifyKey::register(GAME_MODE_KEY)?.state()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private_key() -> String {
        format!(
            "io.github.dsgallups.wintomac.test.notify.{}.{}",
            std::process::id(),
            crate::procinfo::now_micros()
        )
    }

    #[test]
    fn state_and_posts_round_trip_on_a_private_key() {
        let name = private_key();
        let writer = NotifyKey::register(&name).unwrap();
        let reader = NotifyKey::register(&name).unwrap();
        assert_eq!(reader.name(), name);
        let _ = reader.changed().unwrap(); // the first check after registering
        assert!(!reader.changed().unwrap());
        writer.set_state(2).unwrap();
        post(&name).unwrap();
        // Delivery goes through notifyd, so it is not instant.
        let t0 = Instant::now();
        while !reader.changed().unwrap() {
            assert!(
                t0.elapsed() < Duration::from_secs(5),
                "the post never arrived"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(reader.state().unwrap(), 2);
        let (v, ok) = reader
            .wait_until(Duration::from_millis(200), |v| v == 2)
            .unwrap();
        assert!(ok && v == 2);
        let t0 = Instant::now();
        let (_, ok) = reader
            .wait_until(Duration::from_millis(100), |v| v == 1)
            .unwrap();
        assert!(!ok);
        assert!(t0.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn game_mode_key_is_readable() {
        // Whatever the state is right now, it parses and maps.
        let g = game_mode().unwrap();
        let _ = g.to_model();
        assert_eq!(GameModeNotify::from_state(1), GameModeNotify::On);
        assert_eq!(
            GameModeNotify::from_state(2).to_model(),
            GameModeState::Paused
        );
        assert_eq!(
            GameModeNotify::from_state(0).to_model(),
            GameModeState::NotEligible
        );
    }
}
