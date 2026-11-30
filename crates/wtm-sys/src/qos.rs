//! Quality-of-service classes for spawned processes and threads.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! Games are spawned at `QOS_CLASS_USER_INTERACTIVE` (ARCHITECTURE §7.3, §3.3 "Async": never from
//! a background-QoS worker without an explicit class). [`crate::spawn`] sets the class on the
//! spawn attributes; [`set_current_thread`] moves the calling thread (a blocking worker that is
//! about to wait on a game, for example).

use std::io;
use wtm_model::Qos;

/// The libpthread class for a model QoS.
pub(crate) fn class(q: Qos) -> libc::qos_class_t {
    match q {
        Qos::UserInteractive => libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
        Qos::UserInitiated => libc::qos_class_t::QOS_CLASS_USER_INITIATED,
        Qos::Utility => libc::qos_class_t::QOS_CLASS_UTILITY,
        Qos::Background => libc::qos_class_t::QOS_CLASS_BACKGROUND,
    }
}

/// The model QoS for a libpthread class (`DEFAULT` and `UNSPECIFIED` have none).
pub(crate) fn from_class(c: libc::qos_class_t) -> Option<Qos> {
    match c {
        libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE => Some(Qos::UserInteractive),
        libc::qos_class_t::QOS_CLASS_USER_INITIATED => Some(Qos::UserInitiated),
        libc::qos_class_t::QOS_CLASS_UTILITY => Some(Qos::Utility),
        libc::qos_class_t::QOS_CLASS_BACKGROUND => Some(Qos::Background),
        libc::qos_class_t::QOS_CLASS_DEFAULT | libc::qos_class_t::QOS_CLASS_UNSPECIFIED => None,
    }
}

/// The ceiling `posix_spawnattr_set_qos_class_np` puts on a spawned process for `q`, if any.
///
/// Measured on macOS 26.6 [M WP-1.4]: the call accepts only utility, background and maintenance
/// (it sets a clamp; user-interactive and user-initiated are `EINVAL`), and a child does not
/// inherit the spawning thread's class (it starts at base priority 31 whether the spawning thread
/// was background, utility or user-interactive). So the interactive classes mean "unclamped".
pub(crate) fn spawn_clamp(q: Qos) -> Option<libc::qos_class_t> {
    match q {
        Qos::UserInteractive | Qos::UserInitiated => None,
        Qos::Utility | Qos::Background => Some(class(q)),
    }
}

/// The raw `qos_class_t` value (`0x21` for user-interactive), for logs and diagnostics.
pub fn raw_class(q: Qos) -> u32 {
    class(q) as u32
}

/// Moves the calling thread to `q` (`pthread_set_qos_class_self_np`).
pub fn set_current_thread(q: Qos) -> io::Result<()> {
    // SAFETY: a plain libpthread call on the current thread with a valid class.
    let rc = unsafe { libc::pthread_set_qos_class_self_np(class(q), 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc))
    }
}

/// The calling thread's QoS, `None` for `DEFAULT`/`UNSPECIFIED`.
pub fn current_thread() -> Option<Qos> {
    let mut c = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
    let mut prio: libc::c_int = 0;
    // SAFETY: both out-pointers are valid for writes; `pthread_self()` is always valid.
    let rc = unsafe { libc::pthread_get_qos_class_np(libc::pthread_self(), &mut c, &mut prio) };
    if rc == 0 { from_class(c) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_round_trip() {
        for q in [
            Qos::UserInteractive,
            Qos::UserInitiated,
            Qos::Utility,
            Qos::Background,
        ] {
            assert_eq!(from_class(class(q)), Some(q));
        }
        assert_eq!(raw_class(Qos::UserInteractive), 0x21);
        assert_eq!(raw_class(Qos::Background), 0x09);
    }

    #[test]
    fn a_thread_can_move_between_classes() {
        std::thread::spawn(|| {
            set_current_thread(Qos::Utility).unwrap();
            assert_eq!(current_thread(), Some(Qos::Utility));
            set_current_thread(Qos::UserInitiated).unwrap();
            assert_eq!(current_thread(), Some(Qos::UserInitiated));
        })
        .join()
        .unwrap();
    }
}
