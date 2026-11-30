//! Display modes, refresh rate/VRR, notch and capture-display queries (CoreGraphics).
//!
//! Owner: WP-1.4 (Platform) in M1; WP-4.2 (Supervisor) from M4. Pre-declared empty by WP-0.1.
//!
//! M1 needs only `HostFacts.displays` (§10, the planner's view): each active display's id, size in
//! points (the built-in panel reads 1728x1117 without Retina mode, §11.4), refresh rate and
//! whether it is built in. The backing size in pixels (3456x2234, what a program sees under
//! `RetinaMode=y`) came with the launch-argument placeholders (fix/m3-small).
//!
//! **WP-4.2's probes** (the M4 experiments and the session's fullscreen stage):
//! - [`frames`]: each active display's frame in global points (`CGDisplayBounds`), which a
//!   fullscreen window's bounds equal (the session's `fullscreen_ms`, T5);
//! - [`current_mode`] and [`mode_list`]: the current and the available display modes
//!   (`CGDisplayCopyDisplayMode`, `CGDisplayCopyAllDisplayModes`), for the display-mode
//!   experiment and its restore guard ("Keep desktop resolution");
//! - [`is_captured`]: `CGDisplayIsCaptured` (deprecated by Apple, still answering), for the
//!   `CaptureDisplaysForFullscreen` experiment and its restore guard;
//! - [`screens`]: from `NSScreen` (main thread only): the VRR refresh range
//!   (`minimum`/`maximumRefreshInterval`), the EDR headroom
//!   (`maximum(Potential)ExtendedDynamicRangeColorComponentValue`) and the notch's safe-area
//!   insets (`safeAreaInsets`, `auxiliaryTopLeft`/`RightArea`).
//!
//! **The display topology** ([`online_topology`], fix/m45-display-change): the online displays, the
//! main one first, each with the display it mirrors. What the supervisor compares to tell whether
//! a wineserver lived across a change of the main display (ARCHITECTURE §7.2 "Displays"): no
//! mode, no size, no name.
//!
//! Each works, and answers empty or `None`, without a display or a window-server session; the
//! unit tests check that and the pure conversions.

use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyAllDisplayModes, CGDisplayCopyDisplayMode,
    CGDisplayIsBuiltin, CGDisplayMirrorsDisplay, CGDisplayMode, CGError, CGGetActiveDisplayList,
    CGGetOnlineDisplayList, CGMainDisplayID,
};
use wtm_model::DisplayInfo;

type ListFn = unsafe extern "C-unwind" fn(u32, *mut CGDirectDisplayID, *mut u32) -> CGError;

/// The list `f` gives, the main display first; `None` when CoreGraphics reports an error.
fn try_list(f: ListFn) -> Option<Vec<u32>> {
    let mut ids = [0 as CGDirectDisplayID; 32];
    let mut n: u32 = 0;
    // SAFETY: the buffer holds 32 ids, which is what we pass; `n` is a valid out-pointer.
    let err = unsafe { f(32, ids.as_mut_ptr(), &mut n) };
    if err.0 != 0 {
        return None;
    }
    let mut v: Vec<u32> = ids[..usize::try_from(n).unwrap_or(0).min(32)].to_vec();
    let main = CGMainDisplayID();
    v.sort_by_key(|&id| id != main);
    Some(v)
}

fn list(f: ListFn) -> Vec<u32> {
    try_list(f).unwrap_or_default()
}

/// The ids of the active (drawable) displays, the main display first. A sleeping display (the
/// screen locked and dark) is online but not active.
pub fn active_ids() -> Vec<u32> {
    list(CGGetActiveDisplayList)
}

/// The ids of the online displays (connected, awake or asleep), the main display first.
pub fn online_ids() -> Vec<u32> {
    list(CGGetOnlineDisplayList)
}

/// The online displays as `(id, the id of the display it mirrors or 0)`, the main display first
/// (`CGGetOnlineDisplayList`, `CGMainDisplayID`, `CGDisplayMirrorsDisplay`). Display ids only: no
/// mode, size, name or serial, so a mode switch or a sleeping display changes nothing here.
///
/// `None` when this process cannot tell: no window-server session (an SSH login, a launchd job),
/// a session that does not own the console (switched away with fast user switching), an error
/// from CoreGraphics, or an empty list. A reader that cannot see the displays must never read as
/// "every display is gone".
pub fn online_topology() -> Option<Vec<(u32, u32)>> {
    let session = crate::screenlock::session_state();
    if !session.has_session || !session.on_console {
        return None;
    }
    let ids = try_list(CGGetOnlineDisplayList)?;
    if ids.is_empty() {
        return None;
    }
    Some(
        ids.into_iter()
            .map(|id| (id, CGDisplayMirrorsDisplay(id)))
            .collect(),
    )
}

/// A rate in hertz as milli-hertz (`120.0` → `120000`); 0 for none, a negative or a non-finite
/// value (a mode that reports no rate says 0).
pub fn milli_hz(hz: f64) -> u32 {
    if hz.is_finite() && hz > 0.0 {
        (hz * 1000.0).round().min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// One display mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayMode {
    /// Size in points.
    pub width: u32,
    pub height: u32,
    /// Size of the backing store in pixels (twice the points in a HiDPI mode).
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// 0 when the mode reports no rate.
    pub refresh_milli_hz: u32,
    /// Whether the mode is one the Displays settings offer (`CGDisplayModeIsUsableForDesktopGUI`).
    pub desktop: bool,
    /// IOKit's id of the mode (`CGDisplayModeGetIODisplayModeID`), to name it in a restore.
    pub io_mode_id: i32,
}

fn mode_of(mode: &CGDisplayMode) -> DisplayMode {
    let m = Some(mode);
    DisplayMode {
        width: u32::try_from(CGDisplayMode::width(m)).unwrap_or(0),
        height: u32::try_from(CGDisplayMode::height(m)).unwrap_or(0),
        pixel_width: u32::try_from(CGDisplayMode::pixel_width(m)).unwrap_or(0),
        pixel_height: u32::try_from(CGDisplayMode::pixel_height(m)).unwrap_or(0),
        refresh_milli_hz: milli_hz(CGDisplayMode::refresh_rate(m)),
        desktop: CGDisplayMode::is_usable_for_desktop_gui(m),
        io_mode_id: CGDisplayMode::io_display_mode_id(m),
    }
}

/// The display's current mode; `None` for an unknown display.
pub fn current_mode(id: u32) -> Option<DisplayMode> {
    CGDisplayCopyDisplayMode(id).map(|m| mode_of(&m))
}

/// Every mode of the display, the HiDPI ones included
/// (`kCGDisplayShowDuplicateLowResolutionModes`: without it the built-in panel's own 1728x1117
/// HiDPI mode is not listed); empty for an unknown display.
pub fn modes(id: u32) -> Vec<CFRetained<CGDisplayMode>> {
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
    // SAFETY: an immutable CFString constant exported by CoreGraphics.
    let key: &CFString = unsafe { objc2_core_graphics::kCGDisplayShowDuplicateLowResolutionModes };
    let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[key], &[CFBoolean::new(true)]);
    // SAFETY: the options dictionary has CFString keys and CFBoolean values, as documented.
    let Some(arr) = (unsafe { CGDisplayCopyAllDisplayModes(id, Some(options.as_opaque())) }) else {
        return Vec::new();
    };
    // SAFETY: the array holds CGDisplayMode objects (CoreGraphics' contract for this call).
    let typed: &objc2_core_foundation::CFArray<CGDisplayMode> = unsafe { arr.cast_unchecked() };
    typed.iter().collect()
}

/// [`modes`] described.
pub fn mode_list(id: u32) -> Vec<DisplayMode> {
    modes(id).iter().map(|m| mode_of(m)).collect()
}

/// Switches the display to its mode with IOKit id `io_mode_id` (one of [`modes`]); whether the
/// display took it. For the display-mode experiment's restore guard only: wintomac never changes
/// a display's mode itself.
pub fn set_mode(id: u32, io_mode_id: i32) -> bool {
    let Some(mode) = modes(id)
        .into_iter()
        .find(|m| CGDisplayMode::io_display_mode_id(Some(m)) == io_mode_id)
    else {
        return false;
    };
    // SAFETY: a live display mode of this display and no options.
    let err = unsafe { objc2_core_graphics::CGDisplaySetDisplayMode(id, Some(&mode), None) };
    err.0 == 0
}

/// Puts every display back in the user's own configuration
/// (`CGRestorePermanentDisplayConfiguration`): the display-mode experiment's first restore step.
pub fn restore_permanent_configuration() {
    objc2_core_graphics::CGRestorePermanentDisplayConfiguration();
}

/// Whether the display is captured (`CGDisplayIsCaptured`: by Wine's
/// `CaptureDisplaysForFullscreen`, or any app); `false` for an unknown display.
pub fn is_captured(id: u32) -> bool {
    // It answers `true` for an id no display has (measured on macOS 26.6).
    if !online_ids().contains(&id) {
        return false;
    }
    // Deprecated since macOS 10.9 without a replacement that reports another app's capture; it
    // still answers, and the experiment's restore guard needs exactly this.
    #[allow(deprecated)]
    objc2_core_graphics::CGDisplayIsCaptured(id)
}

/// A display's frame in global display points: the origin is the main display's top-left corner,
/// y grows down, as window bounds are given (`CGDisplayBounds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayFrame {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn rounded_i32(v: f64) -> i32 {
    if v.is_finite() {
        v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    } else {
        0
    }
}

fn rounded_u32(v: f64) -> u32 {
    if v.is_finite() && v > 0.0 {
        v.round().min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// One display's frame; `None` for an unknown display (an empty rectangle).
pub fn frame(id: u32) -> Option<DisplayFrame> {
    let r = CGDisplayBounds(id);
    let f = DisplayFrame {
        id,
        x: rounded_i32(r.origin.x),
        y: rounded_i32(r.origin.y),
        width: rounded_u32(r.size.width),
        height: rounded_u32(r.size.height),
    };
    (f.width > 0 && f.height > 0).then_some(f)
}

/// The active displays' frames, the main display first (empty without a window-server session).
pub fn frames() -> Vec<DisplayFrame> {
    active_ids().into_iter().filter_map(frame).collect()
}

/// One display's facts; `None` if it has no current mode.
pub fn info(id: u32) -> Option<DisplayInfo> {
    let mode = current_mode(id)?;
    Some(DisplayInfo {
        id,
        width: mode.width,
        height: mode.height,
        refresh_milli_hz: mode.refresh_milli_hz,
        builtin: CGDisplayIsBuiltin(id),
        pixel_width: mode.pixel_width,
        pixel_height: mode.pixel_height,
    })
}

/// A variable refresh range (ProMotion, an adaptive-sync external panel), from `NSScreen`'s
/// minimum and maximum refresh intervals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RefreshRange {
    pub min_milli_hz: u32,
    pub max_milli_hz: u32,
}

impl RefreshRange {
    /// From the shortest and the longest refresh interval in seconds; `None` when they are equal
    /// (a fixed rate) or either is not a positive finite interval.
    pub fn from_intervals(min_interval_s: f64, max_interval_s: f64) -> Option<RefreshRange> {
        let ok = |v: f64| v.is_finite() && v > 0.0;
        if !ok(min_interval_s) || !ok(max_interval_s) {
            return None;
        }
        let max_milli_hz = milli_hz(1.0 / min_interval_s);
        let min_milli_hz = milli_hz(1.0 / max_interval_s);
        (max_milli_hz > min_milli_hz).then_some(RefreshRange {
            min_milli_hz,
            max_milli_hz,
        })
    }

    /// Whether the panel varies its rate (VRR).
    pub fn variable(&self) -> bool {
        self.max_milli_hz > self.min_milli_hz
    }
}

/// Insets in points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Insets {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

impl Insets {
    pub fn from_points(top: f64, left: f64, bottom: f64, right: f64) -> Insets {
        Insets {
            top: rounded_u32(top),
            left: rounded_u32(left),
            bottom: rounded_u32(bottom),
            right: rounded_u32(right),
        }
    }

    /// Whether the screen has an area a fullscreen window should keep out of (the notch: a top
    /// inset).
    pub fn any(&self) -> bool {
        *self != Insets::default()
    }
}

/// A screen as AppKit describes it (main thread only, [`screens`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFacts {
    /// The CoreGraphics display this screen is, matched by frame ([`display_of`]).
    pub display: Option<u32>,
    pub name: String,
    /// The frame in global display points (top-left origin, as [`DisplayFrame`]).
    pub frame: (i32, i32, u32, u32),
    /// `None` for a fixed-rate panel.
    pub refresh: Option<RefreshRange>,
    /// The highest frame rate the screen can do (`maximumFramesPerSecond`).
    pub max_fps: u32,
    /// EDR headroom in thousandths: the potential (the panel's) and the current one (1000 = SDR
    /// only).
    pub edr_potential_milli: u32,
    pub edr_now_milli: u32,
    /// The safe-area insets (the notch's top inset on the built-in panel).
    pub safe_area: Insets,
    /// The menu-bar areas left and right of the notch (width × height in points), if any.
    pub notch_sides: Option<((u32, u32), (u32, u32))>,
}

/// Thousandths of a ratio (`1.0` → `1000`, an SDR screen's EDR headroom).
pub fn milli_ratio(v: f64) -> u32 {
    if v.is_finite() && v > 0.0 {
        (v * 1000.0).round().min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// AppKit's frame (bottom-left origin at the primary screen, y up) in global display points
/// (top-left origin, y down), given the primary screen's height.
pub fn flip_frame(x: f64, y: f64, w: f64, h: f64, primary_height: f64) -> (i32, i32, u32, u32) {
    (
        rounded_i32(x),
        rounded_i32(primary_height - (y + h)),
        rounded_u32(w),
        rounded_u32(h),
    )
}

/// The display whose frame is `frame` (`NSScreen` names no CoreGraphics id on every macOS this
/// supports without more AppKit features, and both frames come from the same layout).
pub fn display_of(frame: (i32, i32, u32, u32), displays: &[DisplayFrame]) -> Option<u32> {
    displays
        .iter()
        .find(|d| (d.x, d.y, d.width, d.height) == frame)
        .map(|d| d.id)
}

/// Every screen AppKit knows, the primary first. AppKit's `NSScreen` is main-thread-only, so the
/// caller proves it is on the main thread ([`objc2::MainThreadMarker`]): an attended experiment's
/// helper or the app, never the supervisor's watcher.
pub fn screens(mtm: objc2::MainThreadMarker) -> Vec<ScreenFacts> {
    use objc2::msg_send;
    use objc2_app_kit::NSScreen;
    let list = NSScreen::screens(mtm);
    let all: Vec<objc2::rc::Retained<NSScreen>> =
        (0..list.count()).map(|i| list.objectAtIndex(i)).collect();
    let displays = frames();
    let primary_height = all.first().map_or(0.0, |s| s.frame().size.height);
    all.iter()
        .map(|s| {
            let f = s.frame();
            let frame = flip_frame(
                f.origin.x,
                f.origin.y,
                f.size.width,
                f.size.height,
                primary_height,
            );
            let i = s.safeAreaInsets();
            let left = s.auxiliaryTopLeftArea();
            let right = s.auxiliaryTopRightArea();
            let area = |r: objc2_foundation::NSRect| {
                (rounded_u32(r.size.width), rounded_u32(r.size.height))
            };
            let notch_sides = (left.size.width > 0.0 || right.size.width > 0.0)
                .then(|| (area(left), area(right)));
            // CGFloat getters behind an AppKit feature this crate does not enable; the selectors
            // are public API (macOS 10.15+).
            // SAFETY: both selectors exist on NSScreen and return a CGFloat (f64 on 64-bit).
            let (edr_potential, edr_now): (f64, f64) = unsafe {
                (
                    msg_send![
                        &**s,
                        maximumPotentialExtendedDynamicRangeColorComponentValue
                    ],
                    msg_send![&**s, maximumExtendedDynamicRangeColorComponentValue],
                )
            };
            ScreenFacts {
                display: display_of(frame, &displays),
                name: s.localizedName().to_string(),
                frame,
                refresh: RefreshRange::from_intervals(
                    s.minimumRefreshInterval(),
                    s.maximumRefreshInterval(),
                ),
                max_fps: u32::try_from(s.maximumFramesPerSecond()).unwrap_or(0),
                edr_potential_milli: milli_ratio(edr_potential),
                edr_now_milli: milli_ratio(edr_now),
                safe_area: Insets::from_points(i.top, i.left, i.bottom, i.right),
                notch_sides,
            }
        })
        .collect()
}

/// Every display, the main one first: the active ones, or the online ones while every display
/// sleeps (empty without a window-server session).
pub fn displays() -> Vec<DisplayInfo> {
    let active: Vec<DisplayInfo> = active_ids().into_iter().filter_map(info).collect();
    if !active.is_empty() {
        return active;
    }
    online_ids().into_iter().filter_map(info).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No display behind an id: every probe answers empty, `None` or `false` (the probes never
    /// assume a display exists; a headless CI session has none).
    #[test]
    fn an_unknown_display_has_no_mode_frame_or_capture() {
        let none = 0x7fff_fff0;
        assert_eq!(current_mode(none), None);
        assert!(mode_list(none).is_empty());
        assert!(!set_mode(none, 1), "no mode to switch to");
        assert!(!is_captured(none));
        assert_eq!(frame(none), None);
        assert_eq!(info(none), None);
    }

    #[test]
    fn rates_ratios_and_insets_convert() {
        assert_eq!(milli_hz(120.0), 120_000);
        assert_eq!(milli_hz(59.94), 59_940);
        assert_eq!(milli_hz(0.0), 0);
        assert_eq!(milli_hz(f64::NAN), 0);
        // ProMotion: 1/120 s to 1/24 s.
        let r = RefreshRange::from_intervals(1.0 / 120.0, 1.0 / 24.0).unwrap();
        assert_eq!((r.min_milli_hz, r.max_milli_hz), (24_000, 120_000));
        assert!(r.variable());
        // A fixed 60 Hz panel reports equal intervals: no range.
        assert_eq!(RefreshRange::from_intervals(1.0 / 60.0, 1.0 / 60.0), None);
        assert_eq!(RefreshRange::from_intervals(0.0, 1.0 / 60.0), None);
        assert_eq!(RefreshRange::from_intervals(f64::INFINITY, 1.0), None);
        assert_eq!(milli_ratio(1.0), 1_000);
        assert_eq!(milli_ratio(16.0), 16_000);
        assert_eq!(milli_ratio(-1.0), 0);
        let notch = Insets::from_points(32.0, 0.0, 0.0, 0.0);
        assert!(notch.any() && notch.top == 32);
        assert!(!Insets::from_points(0.0, 0.0, 0.0, 0.0).any());
    }

    /// AppKit's frames flip into window-bounds coordinates and find their display.
    #[test]
    fn appkit_frames_flip_and_match_their_display() {
        // The primary panel, 1728x1117 points, and an external 2560x1440 panel above it,
        // left-aligned (AppKit: origin y = 1117).
        let primary = flip_frame(0.0, 0.0, 1728.0, 1117.0, 1117.0);
        assert_eq!(primary, (0, 0, 1728, 1117));
        let above = flip_frame(0.0, 1117.0, 2560.0, 1440.0, 1117.0);
        assert_eq!(above, (0, -1440, 2560, 1440));
        let displays = [
            DisplayFrame {
                id: 1,
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            },
            DisplayFrame {
                id: 7,
                x: 0,
                y: -1440,
                width: 2560,
                height: 1440,
            },
        ];
        assert_eq!(display_of(primary, &displays), Some(1));
        assert_eq!(display_of(above, &displays), Some(7));
        assert_eq!(display_of((5, 5, 10, 10), &displays), None);
    }

    /// With a window-server session, the main display's frame starts at the origin and matches
    /// its mode's size, and its current mode is one of its modes.
    #[test]
    fn the_main_display_has_a_frame_and_its_mode_is_listed() {
        let Some(main) = frames().into_iter().next() else {
            return; // no window-server session (a headless runner)
        };
        assert_eq!((main.x, main.y), (0, 0), "{main:?}");
        let mode = current_mode(main.id).expect("an active display has a mode");
        assert_eq!((main.width, main.height), (mode.width, mode.height));
        let all = mode_list(main.id);
        assert!(
            all.iter().any(|m| m.io_mode_id == mode.io_mode_id
                || (m.width, m.height) == (mode.width, mode.height)),
            "{mode:?} not in {all:?}"
        );
        let _ = is_captured(main.id);
    }

    /// The topology is the online list, main first, and a display never mirrors itself. A real
    /// read: without a console session it answers `None` and there is nothing to compare.
    #[test]
    fn online_topology_lists_the_online_ids_main_first() {
        let Some(t) = online_topology() else {
            let s = crate::screenlock::session_state();
            assert!(
                !s.has_session || !s.on_console || online_ids().is_empty(),
                "a console session with displays has a topology"
            );
            return;
        };
        assert!(!t.is_empty(), "an empty list is `None`");
        let ids: Vec<u32> = t.iter().map(|(id, _)| *id).collect();
        // A display coming or going between the two reads fails this once: read again.
        assert_eq!(ids, online_ids());
        assert_eq!(ids[0], CGMainDisplayID());
        for (id, mirrors) in &t {
            assert_ne!(id, mirrors, "{t:?}");
            assert!(*mirrors == 0 || ids.contains(mirrors), "{t:?}");
        }
    }

    #[test]
    fn the_active_displays_are_described() {
        let ds = displays();
        assert!(
            !ds.is_empty(),
            "a GUI login session has a display (active {:?}, online {:?})",
            active_ids(),
            online_ids()
        );
        let main = &ds[0];
        assert_eq!(main.id, CGMainDisplayID());
        for d in &ds {
            assert!(d.width >= 640 && d.height >= 480, "{d:?}");
            // A HiDPI mode's backing store is twice its points; a 1x mode's is the same size.
            assert!(
                d.pixel_width >= d.width && d.pixel_height >= d.height,
                "{d:?}"
            );
            // 0 = the mode does not report a rate; otherwise a plausible one.
            assert!(
                d.refresh_milli_hz == 0 || (23_000..=500_000).contains(&d.refresh_milli_hz),
                "{d:?}"
            );
        }
    }
}
