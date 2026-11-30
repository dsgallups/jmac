//! Reading `inputtest.exe` (testapps/src/inputtest.c): its controller lines become `InputEvent`s
//! and its key lines a [`WineView`], the pads Wine shows a Windows program.
//!
//! The lines it prints (one event per line, `[%8.3f] %-6s <body>`, then `key=value` lines):
//!
//! ```text
//! raw_device=2 hid vid=0x054c pid=0x0ce6 usage_page=0x01 usage=0x05 name=\\?\HID#VID_054C&PID_0CE6&IG_00#…
//! xinput_dll=xinput1_4.dll
//! dinput8=ok
//! dinput_devices_at_start=1
//! [   0.512] xinput pad 0 connected type=1 subtype=1 flags=0x4 vibration=65535/65535
//! [   1.204] xinput pad 0 A down
//! [   1.410] xinput pad 0 LX=-32768 LY=0 RX=0 RY=0 LT=0 RT=255
//! [   0.498] dinput device 0 attached: "DualSense Wireless Controller" type=0x10215 acquire=0x00000000
//! [   2.031] dinput dev 0 button 3 down
//! [   2.250] dinput dev 0 pov 0 90.00 deg
//! [   2.300] dinput dev 0 X=0 Y=32767 Z=0 Rx=0 Ry=0 Rz=0 S0=0 S1=0
//! xinput_pads_seen=1
//! dinput_devices=1
//! dinput_device=0 DualSense Wireless Controller
//! PASS input
//! ```
//!
//! **Events** (`InputEvent { pad, control, value_milli }`): `pad` names the Windows API and its
//! slot (`xinput-0`…`xinput-3`, `dinput-<n>`), because XInput has no device identity to match a
//! macOS pad by. Controls, in thousandths:
//! - `connected`: 1000 when the slot connects, 0 when it disconnects;
//! - XInput buttons `a`, `b`, `x`, `y`, `lb`, `rb`, `back`, `start`, `left_stick`, `right_stick`,
//!   `dpad_up`, `dpad_down`, `dpad_left`, `dpad_right`: 1000 down, 0 up;
//! - XInput sticks `left_x`, `left_y`, `right_x`, `right_y`: −1000..1000; triggers
//!   `left_trigger`, `right_trigger`: 0..1000;
//! - DirectInput `button_<n>` (1000/0), `pov_<n>` (the angle in thousandths of a degree,
//!   0..359_990, or −1 when centred), axes `x`, `y`, `z`, `rx`, `ry`, `rz`, `slider_0`,
//!   `slider_1` (−1000..1000; inputtest sets the range to −32768..32767).
//!
//! An analog line carries every axis; only the axes that moved since the last line of that slot
//! (from rest, 0, at its first) become events. Keyboard, mouse, focus and Wine's own lines are ignored.

use crate::api::InputEvent;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One HID game device as Wine lists it (`raw_device=… hid …` with a game usage).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WineHid {
    pub(crate) vendor_id: u16,
    pub(crate) product_id: u16,
    pub(crate) usage: u16,
    /// The device interface path (`\\?\HID#VID_054C&PID_0CE6&…`).
    pub(crate) name: String,
    /// The path carries `IG_`: hidclass marked it XInput-compatible, so XInput sees it too
    /// (winebus' mapped gamepad, `WINEBUS\WINE_COMP_XINPUT`) [I].
    pub(crate) xinput: bool,
}

/// What one `inputtest` run saw: the pads Wine shows a Windows program.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WineView {
    /// `xinput_dll=` (`xinput1_4.dll`, …, or `none`).
    pub(crate) xinput_dll: Option<String>,
    /// `dinput8=ok|failed`.
    pub(crate) dinput8: Option<bool>,
    /// HID game devices (`raw_device=` lines with usage page 1 and usage 4, 5 or 8).
    pub(crate) hid: Vec<WineHid>,
    /// XInput slots that connected during the run.
    pub(crate) xinput_slots: BTreeSet<u8>,
    /// `xinput_pads_seen=` (the summary).
    pub(crate) xinput_pads_seen: Option<u32>,
    /// DirectInput game controllers by index, with their product names.
    pub(crate) dinput: BTreeMap<u32, String>,
    /// `dinput_devices_at_start=`: the program finished its set-up.
    pub(crate) started: bool,
    /// `PASS input`: the program reached its summary.
    pub(crate) passed: bool,
}

impl WineView {
    /// How many XInput pads Wine showed (the summary, else the slots that connected).
    pub(crate) fn xinput_pads(&self) -> u32 {
        let slots = u32::try_from(self.xinput_slots.len()).unwrap_or(u32::MAX);
        self.xinput_pads_seen.unwrap_or(0).max(slots)
    }

    /// Whether Wine showed no pad through any of the three APIs.
    #[cfg(test)]
    pub(crate) fn no_pads(&self) -> bool {
        self.hid.is_empty() && self.xinput_pads() == 0 && self.dinput.is_empty()
    }
}

/// The axes of one slot, to report only what changed; an axis starts at rest (0).
#[derive(Debug, Clone, Default)]
struct Axes(BTreeMap<&'static str, i32>);

impl Axes {
    fn update(&mut self, pad: &str, control: &'static str, value: i32, out: &mut Vec<InputEvent>) {
        if self.0.get(control).copied().unwrap_or(0) != value {
            self.0.insert(control, value);
            out.push(event(pad, control, value));
        }
    }
}

fn event(pad: &str, control: &str, value_milli: i32) -> InputEvent {
    InputEvent {
        pad: pad.to_owned(),
        control: control.to_owned(),
        value_milli,
    }
}

/// A stick or a DirectInput axis (−32768..32767) in thousandths.
fn stick(v: i64) -> i32 {
    let v = v.clamp(-32768, 32767) * 1000 / 32767;
    i32::try_from(v.clamp(-1000, 1000)).unwrap_or(0)
}

/// A trigger (0..255) in thousandths.
fn trigger(v: i64) -> i32 {
    i32::try_from(v.clamp(0, 255) * 1000 / 255).unwrap_or(0)
}

/// inputtest's XInput button names → controls.
fn xinput_button(name: &str) -> Option<&'static str> {
    Some(match name {
        "A" => "a",
        "B" => "b",
        "X" => "x",
        "Y" => "y",
        "LB" => "lb",
        "RB" => "rb",
        "Back" => "back",
        "Start" => "start",
        "LThumb" => "left_stick",
        "RThumb" => "right_stick",
        "DPadUp" => "dpad_up",
        "DPadDown" => "dpad_down",
        "DPadLeft" => "dpad_left",
        "DPadRight" => "dpad_right",
        _ => return None,
    })
}

const XINPUT_AXES: [(&str, &str); 6] = [
    ("LX", "left_x"),
    ("LY", "left_y"),
    ("RX", "right_x"),
    ("RY", "right_y"),
    ("LT", "left_trigger"),
    ("RT", "right_trigger"),
];

const DINPUT_AXES: [(&str, &str); 8] = [
    ("X", "x"),
    ("Y", "y"),
    ("Z", "z"),
    ("Rx", "rx"),
    ("Ry", "ry"),
    ("Rz", "rz"),
    ("S0", "slider_0"),
    ("S1", "slider_1"),
];

const POV: [&str; 4] = ["pov_0", "pov_1", "pov_2", "pov_3"];

fn button_control(n: u32) -> String {
    format!("button_{n}")
}

/// `KEY=value` pairs of an analog line.
fn pairs(body: &str) -> BTreeMap<&str, i64> {
    body.split_whitespace()
        .filter_map(|t| {
            let (k, v) = t.split_once('=')?;
            Some((k, v.parse().ok()?))
        })
        .collect()
}

fn hex(v: &str) -> Option<u16> {
    u16::from_str_radix(v.trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
}

/// `raw_device=<i> hid vid=0x… pid=0x… usage_page=0x… usage=0x… name=<path>`.
fn raw_hid(rest: &str) -> Option<WineHid> {
    let (_, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("hid ")?;
    let (fields, name) = rest.split_once(" name=").unwrap_or((rest, ""));
    let f: BTreeMap<&str, &str> = fields
        .split_whitespace()
        .filter_map(|t| t.split_once('='))
        .collect();
    let page = hex(f.get("usage_page")?)?;
    let usage = hex(f.get("usage")?)?;
    if !wtm_sys::gamecontroller::is_game_usage(page, usage) {
        return None;
    }
    let upper = name.to_ascii_uppercase();
    Some(WineHid {
        vendor_id: hex(f.get("vid")?)?,
        product_id: hex(f.get("pid")?)?,
        usage,
        name: name.to_owned(),
        xinput: upper.contains("&IG_") || upper.contains("#IG_"),
    })
}

/// Reads an `inputtest` run line by line.
#[derive(Debug, Default)]
pub(crate) struct InputTestReader {
    view: WineView,
    xinput: BTreeMap<u8, Axes>,
    dinput: BTreeMap<u32, Axes>,
}

impl InputTestReader {
    pub(crate) fn new() -> InputTestReader {
        InputTestReader::default()
    }

    #[cfg(test)]
    pub(crate) fn view(&self) -> &WineView {
        &self.view
    }

    pub(crate) fn into_view(self) -> WineView {
        self.view
    }

    /// Reads every line of a whole run.
    #[cfg(test)]
    pub(crate) fn read_all(text: &str) -> InputTestReader {
        let mut r = InputTestReader::new();
        for l in text.lines() {
            r.line(l);
        }
        r
    }

    /// One line of the program's output (a `\r` is ignored); the controller events it carries.
    pub(crate) fn line(&mut self, line: &str) -> Vec<InputEvent> {
        let line = line.trim_end_matches(['\r', '\n']);
        let mut out = Vec::new();
        if let Some(rest) = line.strip_prefix('[') {
            if let Some((_, tail)) = rest.split_once(']') {
                let tail = tail.trim_start();
                if let Some(body) = tail.strip_prefix("xinput ") {
                    self.xinput_line(body.trim_start(), &mut out);
                } else if let Some(body) = tail.strip_prefix("dinput ") {
                    self.dinput_line(body.trim_start(), &mut out);
                }
            }
            return out;
        }
        self.key_line(line);
        out
    }

    fn key_line(&mut self, line: &str) {
        let Some((k, v)) = line.split_once('=') else {
            if line.trim() == "PASS input" {
                self.view.passed = true;
            }
            return;
        };
        let v = v.trim();
        match k {
            "xinput_dll" => self.view.xinput_dll = Some(v.to_owned()),
            "dinput8" => self.view.dinput8 = Some(v == "ok"),
            "dinput_devices_at_start" => self.view.started = true,
            "xinput_pads_seen" => self.view.xinput_pads_seen = v.parse().ok(),
            "raw_device" => {
                if let Some(h) = raw_hid(v)
                    && !self
                        .view
                        .hid
                        .iter()
                        .any(|x| x.name == h.name && !h.name.is_empty())
                {
                    self.view.hid.push(h);
                }
            }
            "dinput_device" => {
                if let Some((i, name)) = v.split_once(' ')
                    && let Ok(i) = i.parse::<u32>()
                {
                    self.view.dinput.insert(i, name.trim().to_owned());
                }
            }
            _ => {}
        }
    }

    fn xinput_line(&mut self, body: &str, out: &mut Vec<InputEvent>) {
        let Some(rest) = body.strip_prefix("pad ") else {
            return;
        };
        let Some((slot, rest)) = rest.split_once(' ') else {
            return;
        };
        let Ok(slot) = slot.parse::<u8>() else {
            return;
        };
        if slot > 3 {
            return;
        }
        let pad = format!("xinput-{slot}");
        let mut words = rest.split_whitespace();
        match words.next() {
            Some("connected") => {
                self.view.xinput_slots.insert(slot);
                self.xinput.insert(slot, Axes::default());
                out.push(event(&pad, "connected", 1000));
            }
            Some("disconnected") => {
                self.xinput.remove(&slot);
                out.push(event(&pad, "connected", 0));
            }
            Some(first) if first.contains('=') => {
                let p = pairs(rest);
                let axes = self.xinput.entry(slot).or_default();
                for (key, control) in XINPUT_AXES {
                    if let Some(&v) = p.get(key) {
                        let milli = if key.ends_with('T') {
                            trigger(v)
                        } else {
                            stick(v)
                        };
                        axes.update(&pad, control, milli, out);
                    }
                }
            }
            Some(name) => {
                if let (Some(control), Some(state)) = (xinput_button(name), words.next()) {
                    match state {
                        "down" => out.push(event(&pad, control, 1000)),
                        "up" => out.push(event(&pad, control, 0)),
                        _ => {}
                    }
                }
            }
            None => {}
        }
    }

    fn dinput_line(&mut self, body: &str, out: &mut Vec<InputEvent>) {
        if let Some(rest) = body.strip_prefix("device ") {
            // `device 0 attached: "Name" type=0x… acquire=0x…`
            let Some((i, rest)) = rest.split_once(' ') else {
                return;
            };
            let Ok(i) = i.parse::<u32>() else {
                return;
            };
            let Some(rest) = rest.strip_prefix("attached: \"") else {
                return;
            };
            let name = rest.split_once('"').map_or(rest, |(n, _)| n);
            self.view.dinput.insert(i, name.to_owned());
            self.dinput.insert(i, Axes::default());
            out.push(event(&format!("dinput-{i}"), "connected", 1000));
            return;
        }
        let Some(rest) = body.strip_prefix("dev ") else {
            return;
        };
        let Some((i, rest)) = rest.split_once(' ') else {
            return;
        };
        let Ok(i) = i.parse::<u32>() else {
            return;
        };
        let pad = format!("dinput-{i}");
        let mut words = rest.split_whitespace();
        match words.next() {
            Some("button") => {
                let n = words.next().and_then(|n| n.parse::<u32>().ok());
                let value = match words.next() {
                    Some("down") => Some(1000),
                    Some("up") => Some(0),
                    _ => None,
                };
                if let (Some(n), Some(v)) = (n, value) {
                    out.push(event(&pad, &button_control(n), v));
                }
            }
            Some("pov") => {
                let Some(n) = words.next().and_then(|n| n.parse::<usize>().ok()) else {
                    return;
                };
                let Some(control) = POV.get(n) else {
                    return;
                };
                let value = match words.next() {
                    Some("centered") => Some(-1),
                    Some(deg) => {
                        // `%lu.%02lu`: hundredths of a degree, 0..=359.99.
                        let (whole, frac) = deg.split_once('.').unwrap_or((deg, "0"));
                        let frac: String =
                            frac.chars().chain(std::iter::repeat('0')).take(2).collect();
                        match (whole.parse::<i32>(), frac.parse::<i32>()) {
                            (Ok(w), Ok(f)) if (0..360).contains(&w) => Some(w * 1000 + f * 10),
                            _ => None,
                        }
                    }
                    None => None,
                };
                if let Some(v) = value {
                    out.push(event(&pad, control, v));
                }
            }
            Some(first) if first.contains('=') => {
                let p = pairs(rest);
                let axes = self.dinput.entry(i).or_default();
                for (key, control) in DINPUT_AXES {
                    if let Some(&v) = p.get(key) {
                        axes.update(&pad, control, stick(v), out);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    /// A no-pad run as Sikarugir 11.0_1 prints it (testapps/README.md: 2 raw devices, Wine's
    /// virtual HID mouse and keyboard, xinput1_4.dll, dinput8 ok, no controllers).
    pub(crate) const NO_PAD_RUN: &str = "program=inputtest\r
pointer_size=8\r
seconds=60\r
capture=0\r
mouse_mode=0\r
keyboard_layout=04090409\r
raw_devices=2\r
raw_device=0 mouse name=\\\\?\\HID#VID_845E&PID_0001#1&2d595ca7&0&0000#{378de44c-56ef-11d1-bc8c-00a0c91405dd}\r
raw_device=1 keyboard name=\\\\?\\HID#VID_845E&PID_0002#1&2d595ca7&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}\r
raw_input_registered=mouse,keyboard,joystick,gamepad\r
xinput_dll=xinput1_4.dll\r
dinput8=ok\r
dinput_devices_at_start=0\r
[   0.731] info   logging for 60 s\r
[   0.802] focus  gained\r
[   3.120] key    down vk=0x41 name=\"A\" scan=0x1e ext=0 repeat=0 mods=none\r
[   3.402] mouse  move to 10,10 (1 moves) mods=none\r
[   4.950] info   window closed by user\r
summary_seconds=5.0\r
xinput_dll=xinput1_4.dll\r
xinput_pads_seen=0\r
xinput_events=0\r
xinput_button_presses=0\r
dinput_devices=0\r
dinput_events=0\r
dinput_button_presses=0\r
PASS input\r
";

    /// A recorded-style run with a DualSense: XInput through winebus' mapped gamepad and
    /// DirectInput, with Wine's own lines mixed in.
    pub(crate) const PAD_RUN: &str = r#"raw_devices=3
raw_device=0 mouse name=\\?\HID#VID_845E&PID_0001#1&2d595ca7&0&0000#{378de44c}
raw_device=1 keyboard name=\\?\HID#VID_845E&PID_0002#1&2d595ca7&0&0000#{884b96c3}
raw_device=2 hid vid=0x054c pid=0x0ce6 usage_page=0x01 usage=0x05 name=\\?\HID#VID_054C&PID_0CE6&MI_03&IG_00#1&3a8b&0&0000#{4d1e55b2}
xinput_dll=xinput1_4.dll
dinput8=ok
[   0.498] dinput device 0 attached: "DualSense Wireless Controller" type=0x10215 acquire=0x00000000
dinput_devices_at_start=1
[   0.512] xinput pad 0 connected type=1 subtype=1 flags=0x4 vibration=65535/65535
0024:fixme:hid:handle_IRP_MN_QUERY_ID Unhandled type 00000005
[   1.204] xinput pad 0 A down
[   1.330] xinput pad 0 A up
[   1.410] xinput pad 0 LX=-32768 LY=0 RX=0 RY=0 LT=0 RT=255
[   1.470] xinput pad 0 LX=-32768 LY=16384 RX=0 RY=0 LT=0 RT=255
[   1.500] xinput pad 0 DPadLeft down
[   2.031] dinput dev 0 button 3 down
[   2.120] dinput dev 0 button 3 up
[   2.250] dinput dev 0 pov 0 90.00 deg
[   2.260] dinput dev 0 pov 0 centered
[   2.300] dinput dev 0 X=0 Y=32767 Z=0 Rx=0 Ry=0 Rz=0 S0=0 S1=0
[   2.410] raw    hid dev=0000000000012340 report_size=64 count=1 (+40 reports since last line)
[   3.000] xinput pad 0 disconnected
summary_seconds=3.5
xinput_dll=xinput1_4.dll
xinput_pads_seen=1
dinput_devices=1
dinput_device=0 DualSense Wireless Controller
PASS input
"#;
}

#[cfg(test)]
mod tests {
    use super::fixtures::{NO_PAD_RUN, PAD_RUN};
    use super::*;

    fn ev(pad: &str, control: &str, v: i32) -> InputEvent {
        event(pad, control, v)
    }

    #[test]
    fn controllers_a_no_pad_run_reports_no_pads_and_no_events() {
        let mut r = InputTestReader::new();
        let mut events = Vec::new();
        for l in NO_PAD_RUN.lines() {
            events.extend(r.line(l));
        }
        assert!(events.is_empty(), "{events:?}");
        let v = r.into_view();
        assert!(v.started && v.passed, "{v:?}");
        assert!(v.no_pads(), "{v:?}");
        assert_eq!(v.xinput_dll.as_deref(), Some("xinput1_4.dll"));
        assert_eq!(v.dinput8, Some(true));
        assert_eq!(v.xinput_pads_seen, Some(0));
        assert_eq!(v.xinput_pads(), 0);
    }

    #[test]
    fn controllers_a_pad_run_streams_buttons_sticks_and_hats() {
        let mut r = InputTestReader::new();
        let mut events = Vec::new();
        for l in PAD_RUN.lines() {
            events.extend(r.line(l));
        }
        let want = vec![
            ev("dinput-0", "connected", 1000),
            ev("xinput-0", "connected", 1000),
            ev("xinput-0", "a", 1000),
            ev("xinput-0", "a", 0),
            // The first analog line: only what moved off rest.
            ev("xinput-0", "left_x", -1000),
            ev("xinput-0", "right_trigger", 1000),
            // The second: only LY changed.
            ev("xinput-0", "left_y", 500),
            ev("xinput-0", "dpad_left", 1000),
            ev("dinput-0", "button_3", 1000),
            ev("dinput-0", "button_3", 0),
            ev("dinput-0", "pov_0", 90_000),
            ev("dinput-0", "pov_0", -1),
            ev("dinput-0", "y", 1000),
            ev("xinput-0", "connected", 0),
        ];
        assert_eq!(events, want);
        let v = r.view();
        assert!(!v.no_pads());
        assert_eq!(v.hid.len(), 1, "{v:?}");
        let h = &v.hid[0];
        assert_eq!((h.vendor_id, h.product_id, h.usage), (0x054c, 0x0ce6, 0x05));
        assert!(h.xinput, "{h:?}");
        assert_eq!(v.xinput_pads(), 1);
        assert_eq!(
            v.dinput.get(&0).map(String::as_str),
            Some("DualSense Wireless Controller")
        );
        assert!(v.passed);
    }

    #[test]
    fn controllers_values_scale_to_thousandths() {
        assert_eq!(stick(-32768), -1000);
        assert_eq!(stick(32767), 1000);
        assert_eq!(stick(0), 0);
        assert_eq!(stick(16384), 500);
        assert_eq!(stick(i64::MAX), 1000);
        assert_eq!(trigger(0), 0);
        assert_eq!(trigger(255), 1000);
        assert_eq!(trigger(128), 501);
        assert_eq!(trigger(-5), 0);
    }

    #[test]
    fn controllers_reader_ignores_noise_and_malformed_lines() {
        let mut r = InputTestReader::new();
        for l in [
            "",
            "[   1.0] xinput pad 9 A down",
            "[   1.0] xinput pad x A down",
            "[   1.0] xinput pad 0 Turbo down",
            "[   1.0] xinput",
            "[   1.0] dinput dev 0 pov 7 90.00 deg",
            "[   1.0] dinput dev 0 pov 0 99999999.00 deg",
            "[   1.0] dinput dev 0 pov 0 90.é deg",
            "[   1.0] dinput dev 0 pov 0 -5.00 deg",
            "[   1.0] dinput dev q button 1 down",
            "[   1.0] dinput CreateDevice(Pad) failed hr=0x80004005",
            "[   1.0] key    down vk=0x41",
            "0024:err:xinput:x pad 0 A down",
            "raw_device=3 hid vid=0x046d pid=0xc52b usage_page=0x01 usage=0x02 name=mouse",
            "raw_device=4 hid vid=zz pid=0x0001 usage_page=0x01 usage=0x05 name=x",
            "dinput_device=x name",
        ] {
            assert!(r.line(l).is_empty(), "{l:?}");
        }
        let v = r.view();
        // A HID mouse is not a game device; a bad id is skipped.
        assert!(v.hid.is_empty(), "{v:?}");
        assert!(v.dinput.is_empty());
        assert!(v.no_pads());
        assert!(!v.started && !v.passed);
        // A raw device listed twice (a second listing) is kept once.
        let line = "raw_device=0 hid vid=0x045e pid=0x0b13 usage_page=0x01 usage=0x05 name=\\\\?\\HID#VID_045E&PID_0B13#a";
        r.line(line);
        r.line(line);
        assert_eq!(r.view().hid.len(), 1);
        assert!(!r.view().hid[0].xinput);
    }
}
