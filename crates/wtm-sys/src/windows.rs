//! `CGWindowListCopyWindowInfo`: window owner pid and bounds.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! The supervisor's 1 Hz "first window" poll (§7.4 step 7) and the `Window` ready probe read the
//! on-screen windows with their owner pid, layer and bounds. Neither needs a Screen Recording
//! grant [M S04]; window *titles* would, so they are never read.

use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};

/// Small typed accessors over untyped CoreFoundation containers (shared with `screenlock`,
/// `display` and `lsregister`).
pub(crate) mod cf {
    use super::*;
    use objc2_core_foundation::CFArray;

    /// The elements of an untyped array that are dictionaries.
    pub(crate) fn dicts(arr: &CFArray) -> Vec<CFRetained<CFDictionary>> {
        // SAFETY: a CFArray holds CF objects; viewing them as CFType is always valid.
        let typed: &CFArray<CFType> = unsafe { arr.cast_unchecked() };
        typed
            .iter()
            .filter_map(|v| v.downcast::<CFDictionary>().ok())
            .collect()
    }

    /// `dict[key]` for a dictionary with string keys.
    pub(crate) fn get(dict: &CFDictionary, key: &CFString) -> Option<CFRetained<CFType>> {
        // SAFETY: the dictionaries read here have CFString keys and CF object values; viewing
        // them as <CFString, CFType> is valid, and `get` checks nothing else.
        let typed: &CFDictionary<CFString, CFType> = unsafe { dict.cast_unchecked() };
        typed.get(key)
    }

    pub(crate) fn get_i64(dict: &CFDictionary, key: &CFString) -> Option<i64> {
        get(dict, key)?.downcast::<CFNumber>().ok()?.as_i64()
    }

    pub(crate) fn get_f64(dict: &CFDictionary, key: &CFString) -> Option<f64> {
        get(dict, key)?.downcast::<CFNumber>().ok()?.as_f64()
    }

    pub(crate) fn get_bool(dict: &CFDictionary, key: &CFString) -> Option<bool> {
        let v = get(dict, key)?;
        match v.downcast::<CFBoolean>() {
            Ok(b) => Some(b.as_bool()),
            Err(v) => v.downcast::<CFNumber>().ok()?.as_i64().map(|n| n != 0),
        }
    }

    pub(crate) fn get_string(dict: &CFDictionary, key: &CFString) -> Option<String> {
        Some(get(dict, key)?.downcast::<CFString>().ok()?.to_string())
    }

    pub(crate) fn get_dict(
        dict: &CFDictionary,
        key: &CFString,
    ) -> Option<CFRetained<CFDictionary>> {
        get(dict, key)?.downcast::<CFDictionary>().ok()
    }
}

/// A rectangle in global display points (origin top-left of the main display).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Bounds {
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// One window as the window server describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: u32,
    pub owner_pid: i32,
    /// The owning app's name (no Screen Recording grant needed).
    pub owner_name: Option<String>,
    /// 0 for normal windows; Wine's fullscreen window sits at 27 (§11.4).
    pub layer: i32,
    pub bounds: Bounds,
    /// Opacity in thousandths (1000 = opaque).
    pub alpha_milli: u32,
    pub on_screen: bool,
}

impl WindowInfo {
    /// A window a user could see: on screen, not fully transparent, larger than 1x1.
    pub fn is_visible(&self) -> bool {
        self.on_screen && self.alpha_milli > 0 && self.bounds.width > 1 && self.bounds.height > 1
    }
}

fn rect(dict: &CFDictionary) -> Option<Bounds> {
    let mut r = CGRect::default();
    // SAFETY: `r` is a valid out-pointer; `dict` is a live dictionary.
    let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(dict), &mut r) };
    if !ok {
        return None;
    }
    let clamp_u = |v: f64| -> u32 {
        if v.is_finite() && v > 0.0 {
            v.round().min(f64::from(u32::MAX)) as u32
        } else {
            0
        }
    };
    let clamp_i = |v: f64| -> i32 {
        if v.is_finite() {
            v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        } else {
            0
        }
    };
    Some(Bounds {
        x: clamp_i(r.origin.x),
        y: clamp_i(r.origin.y),
        width: clamp_u(r.size.width),
        height: clamp_u(r.size.height),
    })
}

fn parse(dict: &CFDictionary) -> Option<WindowInfo> {
    // SAFETY: the kCGWindow* keys are immutable CFString constants exported by CoreGraphics.
    let (num, pid, name, layer, bounds, alpha, onscreen) = unsafe {
        (
            kCGWindowNumber,
            kCGWindowOwnerPID,
            kCGWindowOwnerName,
            kCGWindowLayer,
            kCGWindowBounds,
            kCGWindowAlpha,
            kCGWindowIsOnscreen,
        )
    };
    Some(WindowInfo {
        id: u32::try_from(cf::get_i64(dict, num)?).ok()?,
        owner_pid: i32::try_from(cf::get_i64(dict, pid)?).ok()?,
        owner_name: cf::get_string(dict, name),
        layer: cf::get_i64(dict, layer)
            .and_then(|l| i32::try_from(l).ok())
            .unwrap_or(0),
        bounds: cf::get_dict(dict, bounds)
            .and_then(|d| rect(&d))
            .unwrap_or_default(),
        alpha_milli: cf::get_f64(dict, alpha)
            .map(|a| (a.clamp(0.0, 1.0) * 1000.0).round() as u32)
            .unwrap_or(1000),
        on_screen: cf::get_bool(dict, onscreen).unwrap_or(false),
    })
}

fn list(option: CGWindowListOption) -> Vec<WindowInfo> {
    let Some(arr) = CGWindowListCopyWindowInfo(option, kCGNullWindowID) else {
        return Vec::new();
    };
    cf::dicts(&arr).iter().filter_map(|d| parse(d)).collect()
}

/// Every on-screen window, front to back (desktop elements excluded). Empty when there is no
/// window server session.
pub fn on_screen() -> Vec<WindowInfo> {
    list(CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements)
}

/// Every window, on screen or not.
pub fn all() -> Vec<WindowInfo> {
    list(CGWindowListOption::OptionAll)
}

/// The on-screen, visible windows owned by any of `pids`, front to back.
pub fn visible_windows_of(pids: &[i32]) -> Vec<WindowInfo> {
    on_screen()
        .into_iter()
        .filter(|w| pids.contains(&w.owner_pid) && w.is_visible())
        .collect()
}

/// Whether any of `pids` owns a visible on-screen window: the "first window" signal (§7.4
/// step 7) and the `Window` ready probe.
pub fn has_visible_window(pids: &[i32]) -> bool {
    !visible_windows_of(pids).is_empty()
}

/// The largest of `windows` that is visible and owned by one of `pids`: a game's own main window.
/// Of equally large ones the first, which in the window server's front-to-back order is the
/// frontmost. `None` when `pids` own no visible window: another app's window never stands in for
/// the game's. (Row 52's notch case, 2026-11-14, took the first visible window above layer 0 of
/// any app and recorded another app's 40x33 window at the top edge as the game's fullscreen
/// window.)
pub fn largest_visible_of<'a>(windows: &'a [WindowInfo], pids: &[i32]) -> Option<&'a WindowInfo> {
    windows
        .iter()
        .filter(|w| pids.contains(&w.owner_pid) && w.is_visible())
        .fold(None, |best: Option<&WindowInfo>, w| match best {
            Some(b) if b.bounds.area() >= w.bounds.area() => Some(b),
            _ => Some(w),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_server_lists_windows_with_owners() {
        // A login session always has some window (Dock, menu bar, loginwindow while locked).
        let all = all();
        assert!(!all.is_empty(), "no windows: no window server session?");
        assert!(all.iter().all(|w| w.owner_pid > 0));
        assert!(all.iter().any(|w| w.bounds.area() > 0), "{all:?}");
        for w in on_screen() {
            assert!(w.on_screen, "{w:?}");
        }
        // Our test process owns no window.
        let me = i32::try_from(std::process::id()).unwrap();
        assert!(!has_visible_window(&[me]));
    }

    fn win(id: u32, owner_pid: i32, layer: i32, b: (i32, i32, u32, u32)) -> WindowInfo {
        WindowInfo {
            id,
            owner_pid,
            owner_name: None,
            layer,
            bounds: Bounds {
                x: b.0,
                y: b.1,
                width: b.2,
                height: b.3,
            },
            alpha_milli: 1000,
            on_screen: true,
        }
    }

    /// Row 52 (2026-11-14): `raised_window=Some(Bounds { x: 1304, y: 0, width: 40, height: 33 })`
    /// on a 1728x1117 display, another app's window above layer 0 (its layer was not recorded;
    /// 25, the menu bar's status level, stands for it here).
    #[test]
    fn the_games_largest_window_is_picked_not_another_apps() {
        let other_app = win(1, 501, 25, (1304, 0, 40, 33));
        let game = win(2, 777, 27, (0, 0, 1728, 1117));
        // In either order: the window server lists front to back, and the other window is in
        // front.
        let list = [other_app.clone(), game.clone()];
        assert_eq!(largest_visible_of(&list, &[777]), Some(&game));
        let list = [game.clone(), other_app.clone()];
        assert_eq!(largest_visible_of(&list, &[777]), Some(&game));
        // No window of the game's on screen: nothing, never the other app's.
        assert_eq!(
            largest_visible_of(std::slice::from_ref(&other_app), &[777]),
            None
        );
        assert_eq!(largest_visible_of(&list, &[]), None);
    }

    #[test]
    fn the_largest_visible_window_of_several_pids_and_layers() {
        // A windowed game sits on layer 0, and its window is the game's all the same.
        let windowed = win(3, 777, 0, (100, 80, 640, 360));
        assert_eq!(
            largest_visible_of(std::slice::from_ref(&windowed), &[777]),
            Some(&windowed)
        );
        // Of the game's processes' windows the largest that can be seen: not a 1x1 placeholder,
        // a transparent or an off-screen window, however large.
        let placeholder = win(4, 777, 27, (0, 0, 1, 1));
        let mut transparent = win(5, 778, 27, (0, 0, 3456, 2234));
        transparent.alpha_milli = 0;
        let mut hidden = win(6, 778, 27, (0, 0, 3456, 2234));
        hidden.on_screen = false;
        let child = win(7, 778, 27, (0, 0, 1728, 1117));
        let list = [
            placeholder,
            transparent,
            hidden,
            windowed.clone(),
            child.clone(),
        ];
        assert_eq!(largest_visible_of(&list, &[777, 778]), Some(&child));
        assert_eq!(largest_visible_of(&list, &[777]), Some(&windowed));
        // Equally large: the first, the frontmost.
        let twin = win(8, 777, 27, (0, 0, 1728, 1117));
        let list = [twin.clone(), child];
        assert_eq!(largest_visible_of(&list, &[777, 778]), Some(&twin));
    }

    #[test]
    fn visibility_rule() {
        let mut w = WindowInfo {
            id: 1,
            owner_pid: 2,
            owner_name: None,
            layer: 27,
            bounds: Bounds {
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            },
            alpha_milli: 1000,
            on_screen: true,
        };
        assert!(w.is_visible());
        w.alpha_milli = 0;
        assert!(!w.is_visible());
        w.alpha_milli = 1000;
        w.bounds.width = 1;
        assert!(!w.is_visible());
    }
}
