//! Pre-case host checks (ARCHITECTURE §19): the screen-lock check, the memory check (≥ 20 % free
//! before each case) and the focus-state probe that every outcome records as `focus=`.
//!
//! They are the product's own wrappers in `wtm-sys` (WP-1.4: `screenlock`, `memory`,
//! `activation`), so a case's `focus=` and its attended-lite gate read the system exactly the way
//! the supervisor does (contract-changes "WP-1.4" item 3; until M1 they parsed `ioreg`,
//! `memory_pressure`, `vm_stat` and `lsappinfo`).

use wtm_model::FocusState;

/// The minimum free memory before a Wine case starts (§19).
pub const MIN_FREE_PERCENT: u8 = 20;

/// A host-check problem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("{tool}: {why}")]
    Tool { tool: &'static str, why: String },
    #[error("only {free}% of memory is free (a case needs {min}%)")]
    LowMemory { free: u8, min: u8 },
}

/// Whether the screen counts as locked: locked, switched away (fast user switching) or no
/// window-server session (`wtm_sys::screenlock::is_locked`).
pub fn screen_locked() -> Result<bool, HostError> {
    Ok(wtm_sys::screenlock::is_locked())
}

/// The share of physical memory that is free, in percent (`kern.memorystatus_level`, the number
/// `memory_pressure` prints).
pub fn memory_free_percent() -> Result<u8, HostError> {
    wtm_sys::memory::free_percent().map_err(|e| HostError::Tool {
        tool: "kern.memorystatus_level",
        why: e.to_string(),
    })
}

/// The memory check: `Ok(free%)` when at least `min` percent is free.
pub fn check_memory(min: u8) -> Result<u8, HostError> {
    let free = memory_free_percent()?;
    if free < min {
        return Err(HostError::LowMemory { free, min });
    }
    Ok(free)
}

/// The pid of the frontmost application (`GetFrontProcess`, live even without a main run loop).
pub fn frontmost_pid() -> Result<Option<i32>, HostError> {
    Ok(wtm_sys::activation::frontmost_pid())
}

/// The focus state to record (§19 `focus=`): `locked` when the screen is locked; `cli` when there
/// is no app to hand activation to (`target` = None: a CLI or test process); otherwise
/// `frontmost` when `target` is the frontmost app, else `user-active-elsewhere`.
pub fn decide_focus(locked: bool, target: Option<i32>, frontmost: Option<i32>) -> FocusState {
    wtm_sys::activation::decide_focus(locked, target, frontmost)
}

/// The focus-state probe (`wtm_sys::activation::focus_state`).
pub fn focus_state(target: Option<i32>) -> FocusState {
    wtm_sys::activation::focus_state(target)
}

/// Whether an attended-lite case may run now: unlocked screen and enough memory. Returns why not.
pub fn attended_lite_ready() -> Result<(), String> {
    match screen_locked() {
        Ok(false) => {}
        Ok(true) => return Err("the screen is locked".into()),
        Err(e) => return Err(e.to_string()),
    }
    check_memory(MIN_FREE_PERCENT)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_decisions() {
        assert_eq!(
            decide_focus(true, Some(1), Some(1)),
            FocusState::ScreenLocked
        );
        assert_eq!(decide_focus(false, None, Some(1)), FocusState::Cli);
        assert_eq!(decide_focus(false, Some(1), Some(1)), FocusState::Frontmost);
        assert_eq!(
            decide_focus(false, Some(1), Some(2)),
            FocusState::UserActiveElsewhere
        );
        assert_eq!(
            decide_focus(false, Some(1), None),
            FocusState::UserActiveElsewhere
        );
    }

    #[test]
    fn live_probes_answer() {
        // Values depend on the machine; the probes must answer.
        let locked = screen_locked().unwrap();
        let free = memory_free_percent().unwrap();
        assert!(free <= 100);
        assert!(check_memory(0).is_ok());
        assert!(matches!(
            check_memory(101),
            Err(HostError::LowMemory { min: 101, .. })
        ));
        let f = focus_state(None);
        assert_eq!(
            f,
            if locked {
                FocusState::ScreenLocked
            } else {
                FocusState::Cli
            }
        );
    }
}
