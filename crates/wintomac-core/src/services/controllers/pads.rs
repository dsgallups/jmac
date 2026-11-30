//! The `/controllers` list: pads seen by macOS next to pads seen by Wine, with duplicate
//! warnings (ARCHITECTURE §11.4, §16.2).
//!
//! **Ids.** A pad macOS lists with HID ids is `<vid>:<pid>` in lower-case hex (`054c:0ce6`), the
//! second of the same model `054c:0ce6#2`; a pad only the framework lists (no ids) is
//! `gc:<slug of its name>`; a pad only Wine shows is `wine:<vid>:<pid>`. The ids are what the
//! per-device raw HID knob is keyed by (`knobs`), so they stay the same across runs.
//!
//! **Matching.** Wine's winebus names each device by the same vendor and product ids macOS
//! reports, so the k-th macOS pad of a model is seen by Wine when Wine lists at least k devices
//! of that model. A pad with no ids (framework only) is matched by its DirectInput product name.
//!
//! **Duplicates** (MILESTONES WP-4.5 task 3), each a warning on the pads concerned:
//! - **SDL + IOHID.** Wine lists more devices of a model than macOS has pads of it: winebus
//!   exposed one pad through both its SDL and its IOHID bus (the per-device raw HID knob picks
//!   one).
//! - **Steam Input.** Wine shows Valve's Steam Virtual Gamepad (28DE:11FF) next to real pads, or
//!   more XInput pads than macOS has pads: a Steam client's virtual pad doubles a real one. Steam
//!   Input is turned off in the Wine client (`steam_input`, the Steam client's config edit).
//!
//! **Raw HID.** Each pad with vendor and product ids shows its model's knob (`knobs`): `Some(true)`
//! raw HID, `Some(false)` SDL, `None` Wine's choice. A pad only the framework lists has no model,
//! so no knob.

use super::inputtest::WineView;
use super::knobs::ControllerSettings;
use crate::api::Pad;
use std::collections::BTreeMap;
use wtm_sys::gamecontroller::{MacPad, STEAM_VIRTUAL_GAMEPAD, category_of};

/// `054c:0ce6`.
pub(crate) fn model_key(vendor_id: u16, product_id: u16) -> String {
    format!("{vendor_id:04x}:{product_id:04x}")
}

/// The vendor and product ids of a pad id (`054c:0ce6`, `054c:0ce6#2`, `wine:054c:0ce6`).
pub(crate) fn ids_of(pad_id: &str) -> Option<(u16, u16)> {
    let s = pad_id.strip_prefix("wine:").unwrap_or(pad_id);
    let s = s.split_once('#').map_or(s, |(m, _)| m);
    let (v, p) = s.split_once(':')?;
    if v.len() != 4 || p.len() != 4 {
        return None;
    }
    Some((
        u16::from_str_radix(v, 16).ok()?,
        u16::from_str_radix(p, 16).ok()?,
    ))
}

fn numbered(base: String, n: usize) -> String {
    if n == 0 {
        base
    } else {
        format!("{base}#{}", n + 1)
    }
}

fn norm(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

/// The list: every macOS pad (in macOS's order), then the pads only Wine shows, each with its
/// model's raw HID knob from `knobs`. `wine` is the last `controllers_test` run's view, if any (a
/// run that never finished its set-up counts as none).
pub(crate) fn build(
    mac: &[MacPad],
    wine: Option<&WineView>,
    knobs: &ControllerSettings,
) -> Vec<Pad> {
    let wine = wine.filter(|w| w.started);
    let mut wine_models: BTreeMap<(u16, u16), usize> = BTreeMap::new();
    for h in wine.map(|w| w.hid.as_slice()).unwrap_or_default() {
        *wine_models.entry((h.vendor_id, h.product_id)).or_default() += 1;
    }
    let mut mac_models: BTreeMap<(u16, u16), usize> = BTreeMap::new();
    for m in mac {
        if let (Some(v), Some(p)) = (m.vendor_id, m.product_id) {
            *mac_models.entry((v, p)).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    let mut nth: BTreeMap<String, usize> = BTreeMap::new();
    for m in mac {
        let (base, seen_by_wine, duplicate, raw_hid) = match (m.vendor_id, m.product_id) {
            (Some(v), Some(p)) => {
                let key = (v, p);
                let k = *nth.get(&model_key(v, p)).unwrap_or(&0);
                let in_wine = wine_models.get(&key).copied().unwrap_or(0);
                let on_mac = mac_models.get(&key).copied().unwrap_or(0);
                (
                    model_key(v, p),
                    k < in_wine,
                    in_wine > on_mac,
                    knobs.raw_hid(v, p),
                )
            }
            _ => {
                let by_name =
                    wine.is_some_and(|w| w.dinput.values().any(|n| norm(n) == norm(&m.name)));
                (
                    format!("gc:{}", wtm_model::slug(&m.name)),
                    by_name,
                    false,
                    None,
                )
            }
        };
        let n = nth.entry(base.clone()).or_default();
        let id = numbered(base, *n);
        *n += 1;
        out.push(Pad {
            id,
            name: m.name.clone(),
            seen_by_macos: true,
            seen_by_wine,
            battery_percent: m.battery_percent,
            duplicate,
            raw_hid,
        });
    }
    let Some(w) = wine else {
        return out;
    };
    // Steam Input: a virtual pad next to real ones, or more XInput pads than real pads.
    let steam_virtual = wine_models.contains_key(&STEAM_VIRTUAL_GAMEPAD);
    let xinput_surplus = usize::try_from(w.xinput_pads()).unwrap_or(usize::MAX) > mac.len();
    if (steam_virtual || xinput_surplus) && !mac.is_empty() {
        for p in out.iter_mut().filter(|p| p.seen_by_wine) {
            p.duplicate = true;
        }
    }
    // The models only Wine shows.
    for (&(v, p), &count) in &wine_models {
        if mac_models.contains_key(&(v, p)) {
            continue;
        }
        let name = category_of(v, p)
            .map(str::to_owned)
            .or_else(|| {
                (w.dinput.len() == 1)
                    .then(|| w.dinput.values().next().cloned())
                    .flatten()
            })
            .unwrap_or_else(|| "Game controller".to_owned());
        let virtual_pad = (v, p) == STEAM_VIRTUAL_GAMEPAD;
        for k in 0..count {
            out.push(Pad {
                id: numbered(format!("wine:{}", model_key(v, p)), k),
                name: name.clone(),
                seen_by_macos: false,
                seen_by_wine: true,
                battery_percent: None,
                duplicate: virtual_pad && !mac.is_empty(),
                raw_hid: knobs.raw_hid(v, p),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::inputtest::{InputTestReader, WineHid};
    use super::*;

    fn mac(name: &str, ids: Option<(u16, u16)>) -> MacPad {
        MacPad {
            name: name.into(),
            vendor_id: ids.map(|i| i.0),
            product_id: ids.map(|i| i.1),
            category: None,
            battery_percent: Some(55),
            charging: None,
            transport: None,
            location_id: None,
            player_index: None,
            in_framework: true,
            in_registry: ids.is_some(),
        }
    }

    fn whid(v: u16, p: u16) -> WineHid {
        WineHid {
            vendor_id: v,
            product_id: p,
            usage: 5,
            name: format!("\\\\?\\HID#VID_{v:04X}&PID_{p:04X}"),
            xinput: true,
        }
    }

    fn view(hid: Vec<WineHid>, xinput: u32) -> WineView {
        WineView {
            hid,
            xinput_pads_seen: Some(xinput),
            started: true,
            passed: true,
            ..WineView::default()
        }
    }

    const DS: (u16, u16) = (0x054c, 0x0ce6);

    /// The list with no knob set.
    fn b(mac: &[MacPad], wine: Option<&WineView>) -> Vec<Pad> {
        build(mac, wine, &ControllerSettings::default())
    }

    #[test]
    fn controllers_no_pads_anywhere_is_an_empty_list() {
        let none =
            InputTestReader::read_all(super::super::inputtest::fixtures::NO_PAD_RUN).into_view();
        assert!(b(&[], Some(&none)).is_empty());
        assert!(b(&[], None).is_empty());
    }

    #[test]
    fn controllers_a_pad_seen_by_both_sides_once_is_not_a_duplicate() {
        let p = b(
            &[mac("DualSense", Some(DS))],
            Some(&view(vec![whid(DS.0, DS.1)], 1)),
        );
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].id, "054c:0ce6");
        assert!(
            p[0].seen_by_macos && p[0].seen_by_wine && !p[0].duplicate,
            "{p:?}"
        );
        assert_eq!(p[0].battery_percent, Some(55));
        // Before any test run, Wine has not seen it.
        let p = b(&[mac("DualSense", Some(DS))], None);
        assert!(!p[0].seen_by_wine && !p[0].duplicate);
        // A run that never finished its set-up is no view.
        let mut v = view(vec![whid(DS.0, DS.1)], 1);
        v.started = false;
        assert!(!b(&[mac("DualSense", Some(DS))], Some(&v))[0].seen_by_wine);
    }

    #[test]
    fn controllers_sdl_and_iohid_both_exposing_a_pad_is_a_duplicate() {
        let w = view(vec![whid(DS.0, DS.1), whid(DS.0, DS.1)], 1);
        let p = b(&[mac("DualSense", Some(DS))], Some(&w));
        assert_eq!(
            p.len(),
            1,
            "no Wine-only entry for a model macOS has: {p:?}"
        );
        assert!(p[0].duplicate && p[0].seen_by_wine);
        // Two real pads of one model, two Wine devices: no duplicate; ids are numbered.
        let p = b(
            &[mac("DualSense", Some(DS)), mac("DualSense", Some(DS))],
            Some(&view(vec![whid(DS.0, DS.1), whid(DS.0, DS.1)], 2)),
        );
        assert_eq!(p[0].id, "054c:0ce6");
        assert_eq!(p[1].id, "054c:0ce6#2");
        assert!(p.iter().all(|x| x.seen_by_wine && !x.duplicate), "{p:?}");
        // Two real pads, one Wine device: the second is not seen by Wine.
        let p = b(
            &[mac("DualSense", Some(DS)), mac("DualSense", Some(DS))],
            Some(&view(vec![whid(DS.0, DS.1)], 1)),
        );
        assert!(p[0].seen_by_wine && !p[1].seen_by_wine, "{p:?}");
    }

    #[test]
    fn controllers_steam_input_virtual_pads_are_duplicates() {
        let (sv, sp) = STEAM_VIRTUAL_GAMEPAD;
        let w = view(vec![whid(DS.0, DS.1), whid(sv, sp)], 2);
        let p = b(&[mac("DualSense", Some(DS))], Some(&w));
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].duplicate, "the real pad is doubled: {p:?}");
        assert_eq!(p[1].id, "wine:28de:11ff");
        assert_eq!(p[1].name, "Steam Virtual Gamepad");
        assert!(!p[1].seen_by_macos && p[1].seen_by_wine && p[1].duplicate);
        // More XInput pads than real pads, without a HID trace: still a duplicate.
        let p = b(
            &[mac("Xbox", Some((0x045e, 0x0b13)))],
            Some(&view(vec![whid(0x045e, 0x0b13)], 2)),
        );
        assert!(p[0].duplicate, "{p:?}");
    }

    #[test]
    fn controllers_framework_only_and_wine_only_pads() {
        let mut w = view(vec![whid(0x2dc8, 0x6012)], 1);
        w.dinput.insert(0, "8BitDo Ultimate 2C".into());
        let p = b(&[mac("MFi Pad", None)], Some(&w));
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p[0].id, "gc:mfi-pad");
        assert!(p[0].seen_by_macos && !p[0].seen_by_wine);
        assert_eq!(p[1].id, "wine:2dc8:6012");
        assert_eq!(p[1].name, "8BitDo Ultimate 2C");
        assert!(!p[1].seen_by_macos && p[1].seen_by_wine && !p[1].duplicate);
        // A framework-only pad Wine lists by its DirectInput name.
        let mut w = view(Vec::new(), 0);
        w.dinput.insert(0, "MFi Pad".into());
        let p = b(&[mac("MFi Pad", None), mac("MFi Pad", None)], Some(&w));
        assert!(p[0].seen_by_wine);
        assert_eq!(p[1].id, "gc:mfi-pad#2");
    }

    #[test]
    fn controllers_pad_ids_round_trip_to_model_ids() {
        assert_eq!(ids_of("054c:0ce6"), Some(DS));
        assert_eq!(ids_of("054c:0ce6#2"), Some(DS));
        assert_eq!(ids_of("wine:28de:11ff"), Some(STEAM_VIRTUAL_GAMEPAD));
        assert_eq!(ids_of("gc:mfi-pad"), None);
        assert_eq!(ids_of("54c:ce6"), None);
        assert_eq!(ids_of("zzzz:0001"), None);
        assert_eq!(model_key(DS.0, DS.1), "054c:0ce6");
    }

    #[test]
    fn controllers_pads_show_their_models_raw_hid_knob() {
        let mut knobs = ControllerSettings::default();
        knobs.set_raw_hid(DS.0, DS.1, Some(true));
        knobs.set_raw_hid(0x2dc8, 0x6012, Some(false));
        let mut w = view(vec![whid(DS.0, DS.1), whid(0x2dc8, 0x6012)], 2);
        w.dinput.insert(0, "8BitDo Ultimate 2C".into());
        let p = build(
            &[
                mac("DualSense", Some(DS)),
                mac("DualSense", Some(DS)),
                mac("MFi Pad", None),
                mac("Xbox", Some((0x045e, 0x0b13))),
            ],
            Some(&w),
            &knobs,
        );
        let knob = |id: &str| p.iter().find(|x| x.id == id).map(|x| x.raw_hid);
        // Per model: both DualSense pads carry it; a model without a knob is Wine's choice.
        assert_eq!(knob("054c:0ce6"), Some(Some(true)), "{p:?}");
        assert_eq!(knob("054c:0ce6#2"), Some(Some(true)), "{p:?}");
        assert_eq!(knob("045e:0b13"), Some(None), "{p:?}");
        // A framework-only pad has no model, so no knob; a Wine-only pad shows its model's.
        assert_eq!(knob("gc:mfi-pad"), Some(None), "{p:?}");
        assert_eq!(knob("wine:2dc8:6012"), Some(Some(false)), "{p:?}");
        assert_eq!(
            p.iter()
                .find(|x| x.id == "045e:0b13")
                .map(|x| x.raw_hid_key()),
            Some("auto")
        );
    }
}
