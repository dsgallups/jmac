//! Controllers: pads seen by macOS next to pads seen by Wine (ARCHITECTURE §11.4, §16.2
//! `/controllers`).
//!
//! Owner: WP-4.5 (Team Platform). Declared by WP-0.3; changing a DTO is a contract change.

use serde::Serialize;

/// One game controller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Pad {
    /// Per HID model: `<vid>:<pid>` (`054c:0ce6`), `#2` appended for a second pad of that model,
    /// `gc:<slug>` for one only `GCController` lists, `wine:<vid>:<pid>` for one only Wine showed.
    pub id: String,
    pub name: String,
    pub seen_by_macos: bool,
    pub seen_by_wine: bool,
    pub battery_percent: Option<u8>,
    /// Wine sees it twice (HID and SDL); the UI warns.
    pub duplicate: bool,
    /// The per-device raw HID knob (M4 contracts D5; WP-4.5): `true` raw HID through IOHID,
    /// `false` SDL, absent: Wine's own choice (`controllers_set_raw_hid`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub raw_hid: Option<bool>,
}

impl Pad {
    /// The CLI value of `pad[i].raw_hid=` and `raw_hid=` (E3): `on`, `off` or `auto`.
    pub fn raw_hid_key(&self) -> &'static str {
        raw_hid_key(self.raw_hid)
    }
}

/// `on`, `off` or `auto` (Wine's choice) for a raw HID knob (E3).
pub fn raw_hid_key(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "on",
        Some(false) => "off",
        None => "auto",
    }
}

/// One input from `controllers_test` (buttons 0/1000, sticks −1000..1000, thousandths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct InputEvent {
    /// The Windows API and slot the input came through: `xinput-<n>` (0–3) or `dinput-<n>`. Not a
    /// `Pad.id`: XInput has no device identity to join a pad by.
    pub pad: String,
    /// `inputtest.exe`'s control name: `connected`, the XInput buttons (`a`, `dpad_left`, …),
    /// sticks (`left_x`, …) and triggers (`right_trigger`), DirectInput's `button_<n>`, `pov_<n>`,
    /// axes (`x`, …, `rz`) and `slider_<n>`.
    pub control: String,
    /// Thousandths: buttons 0/1000; XInput sticks and DirectInput axes and sliders −1000..1000;
    /// triggers 0..1000; `pov_<n>` the hat's angle in thousandths of a degree (0..359 990), −1
    /// when centred; `connected` 1000 when the slot connects, 0 when it goes (hot-plug).
    pub value_milli: i32,
}

impl InputEvent {
    /// The CLI value of `event[i]=` (`controllers test`, M4 contracts E3): `connect` or
    /// `disconnect` for the `connected` control (1000 / 0), `axis` for a stick, trigger, slider,
    /// hat or DirectInput axis, `button` otherwise. The control names are `inputtest.exe`'s
    /// (WP-4.5): XInput pads are `xinput-<n>` (whose `x`/`y` are buttons), DirectInput pads
    /// `dinput-<n>` (whose `x`/`y`/`z`/`rx`/`ry`/`rz` are axes).
    pub fn kind_key(&self) -> &'static str {
        let c = self.control.as_str();
        if c == "connected" {
            return if self.value_milli != 0 {
                "connect"
            } else {
                "disconnect"
            };
        }
        let dinput_axis =
            self.pad.starts_with("dinput-") && matches!(c, "x" | "y" | "z" | "rx" | "ry" | "rz");
        let axis = dinput_axis
            || c.ends_with("_x")
            || c.ends_with("_y")
            || c.ends_with("_trigger")
            || c.starts_with("slider_")
            || c.starts_with("pov_");
        if axis { "axis" } else { "button" }
    }
}

/// Receives controller input (the app forwards it over a `Channel<InputEvent>`).
pub trait InputSink: Send + Sync + 'static {
    fn input(&self, event: InputEvent);
}

impl<F> InputSink for F
where
    F: Fn(InputEvent) + Send + Sync + 'static,
{
    fn input(&self, event: InputEvent) {
        self(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(pad: &str, control: &str, value_milli: i32) -> InputEvent {
        InputEvent {
            pad: pad.into(),
            control: control.into(),
            value_milli,
        }
    }

    #[test]
    fn input_event_kinds_follow_the_inputtest_vocabulary() {
        for (pad, control, value, kind) in [
            ("xinput-0", "connected", 1000, "connect"),
            ("xinput-0", "connected", 0, "disconnect"),
            ("xinput-0", "a", 1000, "button"),
            ("xinput-0", "x", 1000, "button"),
            ("xinput-0", "dpad_up", 1000, "button"),
            ("xinput-0", "left_stick", 1000, "button"),
            ("xinput-0", "left_x", -500, "axis"),
            ("xinput-1", "right_y", 250, "axis"),
            ("xinput-0", "right_trigger", 750, "axis"),
            ("dinput-0", "x", 120, "axis"),
            ("dinput-0", "rz", -40, "axis"),
            ("dinput-0", "slider_1", 900, "axis"),
            // A hat's angle in thousandths of a degree (90°), or -1 when centred.
            ("dinput-0", "pov_0", 90_000, "axis"),
            ("dinput-0", "pov_0", -1, "axis"),
            ("dinput-0", "button_7", 1000, "button"),
        ] {
            assert_eq!(ev(pad, control, value).kind_key(), kind, "{pad} {control}");
        }
        assert_eq!(raw_hid_key(Some(true)), "on");
        assert_eq!(raw_hid_key(Some(false)), "off");
        assert_eq!(raw_hid_key(None), "auto");
    }
}
