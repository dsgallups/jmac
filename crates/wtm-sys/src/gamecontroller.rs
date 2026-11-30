//! GameController.framework and the IORegistry's HID game pads: the controllers macOS sees
//! (ARCHITECTURE §11.4, §16.2 `/controllers`).
//!
//! Owner: WP-4.5 (Platform). Pre-declared empty by WP-0.1; ported to M4 from the parked
//! `wp/4.5-controllers-input` (863eab8). Interface: `docs/design/interfaces/wtm-sys.md`.
//!
//! [`list`] answers "which pads does macOS see?" from two sources and merges them ([`merge`]):
//!
//! - **`GCController.controllers`** ([`gc_controllers`]): what a game using Apple's framework
//!   sees: the name (`vendorName`), the product category (`DualSense`, `Xbox One`, `MFi`, `HID`,
//!   …), the battery and the player index. It carries no vendor or product id.
//! - **The IORegistry** ([`hid_gamepads`]): every `IOHIDDevice` service whose usage is a Generic
//!   Desktop joystick (0x04), game pad (0x05) or multi-axis controller (0x08), with its vendor and
//!   product ids, product name and transport. Wine's winebus names its devices by the same ids
//!   (`VID_054C&PID_0CE6`), so they are how a macOS pad is matched to the pads Wine sees.
//!
//! **No permission prompt.** Neither source opens a device. The registry is read with
//! `IOServiceGetMatchingServices` and `IORegistryEntryCreateCFProperty` (what `ioreg` reads), never
//! `IOHIDManagerOpen` or `IOHIDDeviceOpen`; the framework is asked only for `GCController` (game
//! pads, served by `gamecontrollerd`), never for `GCKeyboard` or `GCMouse`. Input Monitoring (TCC
//! `ListenEvent`) guards keyboard and pointer input, and §17 lists it as never needed.
//!
//! **Discovery and the run loop [I].** The framework fills `GCController.controllers` as
//! `gamecontrollerd` reports connections. In the app the main run loop always runs; in a CLI or a
//! test whose main queue never runs, the list may stay empty. The registry needs no run loop, so
//! a pad is still listed there, with its HID facts and without a battery.
//!
//! The merge is pure ([`merge`], [`category_of`]), so it is tested with recorded devices; the two
//! readers are tested on this Mac, whatever is attached.

use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_game_controller::{GCController, GCDevice as _, GCDeviceBatteryState};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;

/// HID usage page Generic Desktop.
pub const USAGE_PAGE_GENERIC_DESKTOP: u16 = 0x01;
/// Generic Desktop usages that are game controllers: joystick, game pad, multi-axis controller.
pub const GAME_USAGES: [u16; 3] = [0x04, 0x05, 0x08];

/// Whether a (usage page, usage) pair is a game controller's.
pub fn is_game_usage(page: u16, usage: u16) -> bool {
    page == USAGE_PAGE_GENERIC_DESKTOP && GAME_USAGES.contains(&usage)
}

/// A controller as `GCController.controllers` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcController {
    /// `vendorName` (e.g. "DualSense Wireless Controller"); `None` when the framework has none.
    pub vendor_name: Option<String>,
    /// `productCategory` (`GCProductCategory*`: "DualSense", "DualShock 4", "Xbox One", "MFi",
    /// "HID", "Switch Pro Controller", …).
    pub category: String,
    /// `battery.batteryLevel` as a percentage, when the battery state is known.
    pub battery_percent: Option<u8>,
    /// `battery.batteryState`: charging or full. `None` when unknown.
    pub charging: Option<bool>,
    /// `playerIndex` 0–3; `None` when unset.
    pub player_index: Option<u8>,
    /// `isAttachedToDevice` (a controller built into the device, not a pad).
    pub attached_to_device: bool,
}

/// An `IOHIDDevice` service in the IORegistry whose usage is a game controller's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidGamepad {
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    /// `Product` (e.g. "DualSense Wireless Controller").
    pub product: Option<String>,
    /// `Manufacturer` (e.g. "Sony Interactive Entertainment").
    pub manufacturer: Option<String>,
    /// `Transport` ("USB", "Bluetooth", "Bluetooth Low Energy", …).
    pub transport: Option<String>,
    /// `LocationID`: stable while the pad stays on its port or pairing.
    pub location_id: Option<u32>,
    /// The game usage it matched on (0x04, 0x05 or 0x08).
    pub usage: u16,
    /// `BatteryPercent`, which some Bluetooth devices publish.
    pub battery_percent: Option<u8>,
}

/// One pad as macOS sees it: a `GCController`, an `IOHIDDevice`, or both merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacPad {
    /// What to show: the framework's `vendorName`, else the HID `Product`, else the family
    /// ([`category_of`]), else "Game controller".
    pub name: String,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    /// The framework's product category, else one derived from the ids ([`category_of`]).
    pub category: Option<String>,
    pub battery_percent: Option<u8>,
    pub charging: Option<bool>,
    pub transport: Option<String>,
    pub location_id: Option<u32>,
    pub player_index: Option<u8>,
    /// Listed by `GCController.controllers`.
    pub in_framework: bool,
    /// Listed in the IORegistry as a HID game controller.
    pub in_registry: bool,
}

/// What can fail while listing.
#[derive(Debug, thiserror::Error)]
pub enum GameControllerError {
    #[error("IOServiceMatching(\"IOHIDDevice\") returned no dictionary")]
    NoMatching,
    #[error("IOServiceGetMatchingServices failed: kern_return 0x{0:x}")]
    Registry(i32),
}

/// Vendor ids with known pads.
pub mod vendor {
    pub const SONY: u16 = 0x054c;
    pub const MICROSOFT: u16 = 0x045e;
    pub const NINTENDO: u16 = 0x057e;
    pub const VALVE: u16 = 0x28de;
}

/// The Steam Virtual Gamepad (Valve's Steam Input pad, 28DE:11FF).
pub const STEAM_VIRTUAL_GAMEPAD: (u16, u16) = (vendor::VALVE, 0x11ff);

/// The `GCProductCategory*` a pad with these ids belongs to, for the families the framework
/// names (and Valve's, which it does not).
pub fn category_of(vendor_id: u16, product_id: u16) -> Option<&'static str> {
    match (vendor_id, product_id) {
        (vendor::SONY, 0x0ce6 | 0x0df2) => Some("DualSense"),
        (vendor::SONY, 0x05c4 | 0x09cc | 0x0ba0) => Some("DualShock 4"),
        (vendor::MICROSOFT, 0x028e | 0x028f | 0x0719) => Some("Xbox 360"),
        (vendor::MICROSOFT, _) => Some("Xbox One"),
        (vendor::NINTENDO, 0x2009) => Some("Switch Pro Controller"),
        (vendor::NINTENDO, 0x2006) => Some("Nintendo Switch Joy-Con (L)"),
        (vendor::NINTENDO, 0x2007) => Some("Nintendo Switch Joy-Con (R)"),
        (vendor::VALVE, 0x11ff) => Some("Steam Virtual Gamepad"),
        (vendor::VALVE, 0x1102 | 0x1142) => Some("Steam Controller"),
        (vendor::VALVE, 0x1205) => Some("Steam Deck"),
        _ => None,
    }
}

fn norm(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

fn named(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.trim().is_empty())
}

/// Whether a framework controller and a registry device have the same name.
fn same_name(gc: &GcController, hid: &HidGamepad) -> bool {
    matches!((named(&gc.vendor_name), named(&hid.product)), (Some(a), Some(b)) if norm(a) == norm(b))
}

/// Whether a framework controller's category is the family of a registry device's ids ("Xbox
/// One" for any Microsoft pad but the 360 family).
fn same_family(gc: &GcController, hid: &HidGamepad) -> bool {
    match (hid.vendor_id, hid.product_id) {
        (Some(v), Some(p)) => category_of(v, p).is_some_and(|c| norm(c) == norm(&gc.category)),
        _ => false,
    }
}

/// Merges the two views into one list of pads: every registry device in registry order, enriched
/// with the framework controller it matches (by name first, then by family), then the framework
/// controllers that matched no device. Controllers built into the device are dropped.
pub fn merge(gc: &[GcController], hid: &[HidGamepad]) -> Vec<MacPad> {
    let gc: Vec<&GcController> = gc.iter().filter(|c| !c.attached_to_device).collect();
    let mut used = vec![false; gc.len()];
    let mut out = Vec::with_capacity(hid.len() + gc.len());
    for h in hid {
        // Name matches win over family matches, so two pads of one family pair up by name.
        let pick = (0..gc.len())
            .find(|&i| !used[i] && same_name(gc[i], h))
            .or_else(|| (0..gc.len()).find(|&i| !used[i] && same_family(gc[i], h)));
        let ids_category = match (h.vendor_id, h.product_id) {
            (Some(v), Some(p)) => category_of(v, p).map(str::to_owned),
            _ => None,
        };
        let hid_name = named(&h.product)
            .map(str::to_owned)
            .or_else(|| ids_category.clone())
            .unwrap_or_else(|| "Game controller".to_owned());
        let pad = match pick {
            Some(i) => {
                used[i] = true;
                let c = gc[i];
                MacPad {
                    name: named(&c.vendor_name).map(str::to_owned).unwrap_or(hid_name),
                    vendor_id: h.vendor_id,
                    product_id: h.product_id,
                    category: Some(c.category.clone())
                        .filter(|s| !s.is_empty())
                        .or(ids_category),
                    battery_percent: c.battery_percent.or(h.battery_percent),
                    charging: c.charging,
                    transport: h.transport.clone(),
                    location_id: h.location_id,
                    player_index: c.player_index,
                    in_framework: true,
                    in_registry: true,
                }
            }
            None => MacPad {
                name: hid_name,
                vendor_id: h.vendor_id,
                product_id: h.product_id,
                category: ids_category,
                battery_percent: h.battery_percent,
                charging: None,
                transport: h.transport.clone(),
                location_id: h.location_id,
                player_index: None,
                in_framework: false,
                in_registry: true,
            },
        };
        out.push(pad);
    }
    for (i, c) in gc.iter().enumerate() {
        if used[i] {
            continue;
        }
        let category = Some(c.category.clone()).filter(|s| !s.is_empty());
        out.push(MacPad {
            name: named(&c.vendor_name)
                .map(str::to_owned)
                .or_else(|| category.clone())
                .unwrap_or_else(|| "Game controller".to_owned()),
            vendor_id: None,
            product_id: None,
            category,
            battery_percent: c.battery_percent,
            charging: c.charging,
            transport: None,
            location_id: None,
            player_index: c.player_index,
            in_framework: true,
            in_registry: false,
        });
    }
    out
}

/// The pads macOS sees: [`gc_controllers`] merged with [`hid_gamepads`]. Opens nothing and asks
/// for no permission (module docs).
pub fn list() -> Result<Vec<MacPad>, GameControllerError> {
    let hid = hid_gamepads()?;
    let gc = gc_controllers();
    Ok(merge(&gc, &hid))
}

/// `+[GCController controllers]`, read inside an autorelease pool. Never `GCKeyboard` or
/// `GCMouse`.
pub fn gc_controllers() -> Vec<GcController> {
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: a class method without arguments that takes no main-thread marker; it returns
        // a retained array.
        let all = unsafe { GCController::controllers() };
        let mut out = Vec::new();
        for i in 0..all.count() {
            let c = all.objectAtIndex(i);
            // SAFETY: property getters on a live controller.
            let (vendor_name, category, battery, player, attached) = unsafe {
                (
                    c.vendorName().map(|s| s.to_string()),
                    c.productCategory().to_string(),
                    c.battery(),
                    c.playerIndex(),
                    c.isAttachedToDevice(),
                )
            };
            let (battery_percent, charging) = match battery {
                // SAFETY: property getters on a live battery object.
                Some(b) => unsafe {
                    let state = b.batteryState();
                    if state == GCDeviceBatteryState::Unknown {
                        (None, None)
                    } else {
                        let level = b.batteryLevel();
                        let pct = level
                            .is_finite()
                            .then(|| (level.clamp(0.0, 1.0) * 100.0).round() as u8);
                        let charging = state == GCDeviceBatteryState::Charging
                            || state == GCDeviceBatteryState::Full;
                        (pct, Some(charging))
                    }
                },
                None => (None, None),
            };
            out.push(GcController {
                vendor_name,
                category,
                battery_percent,
                charging,
                player_index: u8::try_from(player.0).ok().filter(|&p| p < 4),
                attached_to_device: attached,
            });
        }
        out
    })
}

// ---- the IORegistry ------------------------------------------------------------------------

type IoObject = u32;
type KernReturn = i32;
const KERN_SUCCESS: KernReturn = 0;
/// `kIOMainPortDefault` (`MACH_PORT_NULL`).
const MAIN_PORT_DEFAULT: u32 = 0;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    // IOKit/IOKitLib.h. Returns a retained CFMutableDictionary (or NULL).
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    // Consumes one reference to `matching`, whatever it returns.
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: *mut c_void,
        existing: *mut IoObject,
    ) -> KernReturn;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IOObjectRelease(object: IoObject) -> KernReturn;
    // Create rule: a retained CFType, or NULL.
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> Option<NonNull<CFType>>;
}

/// An IOKit object released on drop.
struct Io(IoObject);

impl Drop for Io {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: we own one reference to this object.
            unsafe { IOObjectRelease(self.0) };
        }
    }
}

fn property(entry: &Io, key: &str) -> Option<CFRetained<CFType>> {
    let k = CFString::from_str(key);
    // SAFETY: a live registry entry and a valid key; NULL allocator = the default one.
    let raw = unsafe { IORegistryEntryCreateCFProperty(entry.0, &k, std::ptr::null(), 0) }?;
    // SAFETY: the Create rule: we own one reference.
    Some(unsafe { CFRetained::from_raw(raw) })
}

fn number(v: &CFType) -> Option<i64> {
    v.downcast_ref::<CFNumber>()?.as_i64()
}

fn property_i64(entry: &Io, key: &str) -> Option<i64> {
    let v = property(entry, key)?;
    number(&v)
}

fn property_string(entry: &Io, key: &str) -> Option<String> {
    let v = property(entry, key)?;
    v.downcast_ref::<CFString>().map(|s| s.to_string())
}

/// `DeviceUsagePairs`: every (usage page, usage) the device reports.
fn usage_pairs(entry: &Io) -> Vec<(u16, u16)> {
    let Some(v) = property(entry, "DeviceUsagePairs") else {
        return Vec::new();
    };
    let Some(arr) = v.downcast_ref::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: every element of a CFArray is a CFType.
    let arr: &CFArray<CFType> = unsafe { arr.cast_unchecked() };
    let page_key = CFString::from_str("DeviceUsagePage");
    let usage_key = CFString::from_str("DeviceUsage");
    arr.iter()
        .filter_map(|item| {
            let d = item.downcast_ref::<CFDictionary>()?;
            // SAFETY: IOKit property dictionaries have CFString keys and CFType values.
            let d: &CFDictionary<CFString, CFType> = unsafe { d.cast_unchecked() };
            let page = u16::try_from(number(&*d.get(&page_key)?)?).ok()?;
            let usage = u16::try_from(number(&*d.get(&usage_key)?)?).ok()?;
            Some((page, usage))
        })
        .collect()
}

/// The game usage of a device: its primary usage when that is one, else the first matching
/// `DeviceUsagePairs` entry.
fn game_usage(primary: Option<(u16, u16)>, pairs: &[(u16, u16)]) -> Option<u16> {
    primary
        .into_iter()
        .chain(pairs.iter().copied())
        .find(|&(p, u)| is_game_usage(p, u))
        .map(|(_, u)| u)
}

/// One `IOHIDDevice` service's properties, as the registry holds them (no device opened).
#[derive(Debug, Clone, PartialEq, Eq)]
struct HidEntry {
    vendor_id: Option<u16>,
    product_id: Option<u16>,
    product: Option<String>,
    manufacturer: Option<String>,
    transport: Option<String>,
    location_id: Option<u32>,
    /// `PrimaryUsagePage` and `PrimaryUsage`.
    primary: Option<(u16, u16)>,
    /// `DeviceUsagePairs`.
    pairs: Vec<(u16, u16)>,
    battery_percent: Option<u8>,
}

/// Every `IOHIDDevice` service in the IORegistry whose usage is a game controller's, in registry
/// order. Reads properties only: no device is opened.
pub fn hid_gamepads() -> Result<Vec<HidGamepad>, GameControllerError> {
    Ok(hid_entries()?
        .into_iter()
        .filter_map(|e| {
            let usage = game_usage(e.primary, &e.pairs)?;
            Some(HidGamepad {
                vendor_id: e.vendor_id,
                product_id: e.product_id,
                product: e.product,
                manufacturer: e.manufacturer,
                transport: e.transport,
                location_id: e.location_id,
                usage,
                battery_percent: e.battery_percent,
            })
        })
        .collect())
}

/// Every `IOHIDDevice` service in the IORegistry, whatever its usage, in registry order (what
/// `ioreg -r -c IOHIDDevice -d 1 -l` lists). Reads properties only: no device is opened.
fn hid_entries() -> Result<Vec<HidEntry>, GameControllerError> {
    const CLASS: &CStr = c"IOHIDDevice";
    // SAFETY: a NUL-terminated class name; the result is retained (or NULL).
    let matching = unsafe { IOServiceMatching(CLASS.as_ptr()) };
    if matching.is_null() {
        return Err(GameControllerError::NoMatching);
    }
    let mut iter: IoObject = 0;
    // SAFETY: the call consumes `matching`; `iter` is a valid out-pointer.
    let kr = unsafe { IOServiceGetMatchingServices(MAIN_PORT_DEFAULT, matching, &mut iter) };
    if kr != KERN_SUCCESS {
        return Err(GameControllerError::Registry(kr));
    }
    let iter = Io(iter);
    let mut out = Vec::new();
    loop {
        // SAFETY: a live iterator; each returned object is ours to release.
        let entry = Io(unsafe { IOIteratorNext(iter.0) });
        if entry.0 == 0 {
            break;
        }
        let u16_of = |k: &str| property_i64(&entry, k).and_then(|v| u16::try_from(v).ok());
        out.push(HidEntry {
            vendor_id: u16_of("VendorID"),
            product_id: u16_of("ProductID"),
            product: property_string(&entry, "Product"),
            manufacturer: property_string(&entry, "Manufacturer"),
            transport: property_string(&entry, "Transport"),
            location_id: property_i64(&entry, "LocationID").and_then(|v| u32::try_from(v).ok()),
            primary: u16_of("PrimaryUsagePage").zip(u16_of("PrimaryUsage")),
            pairs: usage_pairs(&entry),
            battery_percent: property_i64(&entry, "BatteryPercent")
                .and_then(|v| u8::try_from(v).ok())
                .filter(|&p| p <= 100),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gc(name: Option<&str>, category: &str) -> GcController {
        GcController {
            vendor_name: name.map(str::to_owned),
            category: category.to_owned(),
            battery_percent: Some(80),
            charging: Some(false),
            player_index: Some(0),
            attached_to_device: false,
        }
    }

    fn hid(vid: u16, pid: u16, product: Option<&str>, location: u32) -> HidGamepad {
        HidGamepad {
            vendor_id: Some(vid),
            product_id: Some(pid),
            product: product.map(str::to_owned),
            manufacturer: None,
            transport: Some("Bluetooth".into()),
            location_id: Some(location),
            usage: 0x05,
            battery_percent: None,
        }
    }

    /// The two readers on this Mac, whatever is attached: they succeed, every registry entry is a
    /// game controller, and the merged list accounts for every source entry.
    #[test]
    fn gamecontroller_listing_on_this_mac_is_consistent() {
        let hid = hid_gamepads().expect("the IORegistry can be read");
        let gc = gc_controllers();
        let all = list().expect("list");
        for h in &hid {
            assert!(GAME_USAGES.contains(&h.usage), "{h:?}");
            assert!(h.battery_percent.is_none_or(|p| p <= 100), "{h:?}");
        }
        for c in &gc {
            assert!(c.battery_percent.is_none_or(|p| p <= 100), "{c:?}");
            assert!(c.player_index.is_none_or(|p| p < 4), "{c:?}");
        }
        assert_eq!(
            all.iter().filter(|p| p.in_registry).count(),
            hid.len(),
            "{all:?}"
        );
        let framework = gc.iter().filter(|c| !c.attached_to_device).count();
        assert_eq!(
            all.iter().filter(|p| p.in_framework).count(),
            framework,
            "{all:?}"
        );
        assert!(all.iter().all(|p| !p.name.trim().is_empty()), "{all:?}");
        eprintln!(
            "gamecontroller: {} registry pad(s), {} framework controller(s): {all:?}",
            hid.len(),
            gc.len()
        );
    }

    /// The pad sitting (`docs/ATTENDED_QUEUE.md` row 61) sets `WTM_EXPECT_PADS=<n>` to the number
    /// of pads it attached, and the list must count them. Without the variable (every unattended
    /// run) it only prints the list: a pad left paired, or a SpaceMouse (Generic Desktop 0x08),
    /// must not fail the gates.
    #[test]
    fn gamecontroller_listing_counts_the_attached_pads() {
        let all = list().unwrap();
        let Some(want) = std::env::var("WTM_EXPECT_PADS").ok() else {
            eprintln!("gamecontroller: macOS lists {} pad(s): {all:?}", all.len());
            return;
        };
        let want: usize = want
            .parse()
            .unwrap_or_else(|e| panic!("WTM_EXPECT_PADS={want:?}: {e}"));
        assert_eq!(
            all.len(),
            want,
            "macOS lists {all:?}; set WTM_EXPECT_PADS to the number of attached pads"
        );
    }

    /// One `IOHIDDevice` block of `ioreg -r -c IOHIDDevice -d 1 -l`, as an [`HidEntry`]: the same
    /// properties, read by `ioreg` instead of our FFI.
    fn ioreg_entries(text: &str) -> Vec<HidEntry> {
        let mut out: Vec<HidEntry> = Vec::new();
        let mut block: Vec<(String, String)> = Vec::new();
        let flush = |block: &mut Vec<(String, String)>, out: &mut Vec<HidEntry>| {
            if block.is_empty() {
                return;
            }
            let get = |k: &str| block.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
            let num = |k: &str| get(k).and_then(|v| v.parse::<i64>().ok());
            let u16_of = |k: &str| num(k).and_then(|v| u16::try_from(v).ok());
            let string = |k: &str| {
                get(k).and_then(|v| v.strip_prefix('"')?.strip_suffix('"').map(str::to_owned))
            };
            let pairs = get("DeviceUsagePairs")
                .map(|v| {
                    v.split('{')
                        .skip(1)
                        .filter_map(|d| {
                            let field = |name: &str| {
                                let rest = d.split(&format!("\"{name}\"=")).nth(1)?;
                                let digits: String =
                                    rest.chars().take_while(char::is_ascii_digit).collect();
                                digits.parse::<u16>().ok()
                            };
                            Some((field("DeviceUsagePage")?, field("DeviceUsage")?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.push(HidEntry {
                vendor_id: u16_of("VendorID"),
                product_id: u16_of("ProductID"),
                product: string("Product"),
                manufacturer: string("Manufacturer"),
                transport: string("Transport"),
                location_id: num("LocationID").and_then(|v| u32::try_from(v).ok()),
                primary: u16_of("PrimaryUsagePage").zip(u16_of("PrimaryUsage")),
                pairs,
                battery_percent: num("BatteryPercent")
                    .and_then(|v| u8::try_from(v).ok())
                    .filter(|&p| p <= 100),
            });
            block.clear();
        };
        for line in text.lines() {
            if line.starts_with("+-o ") {
                flush(&mut block, &mut out);
                continue;
            }
            // Top-level properties only: `"Key" = value` (nested dictionaries print inline as
            // `{"Key"=value,…}`, without the spaces).
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix('"')
                && let Some((key, value)) = rest.split_once("\" = ")
            {
                block.push((key.to_owned(), value.trim().to_owned()));
            }
        }
        flush(&mut block, &mut out);
        out
    }

    fn ioreg() -> Option<String> {
        let out = std::process::Command::new("/usr/sbin/ioreg")
            .args(["-r", "-c", "IOHIDDevice", "-d", "1", "-l"])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn sorted(mut v: Vec<HidEntry>) -> Vec<HidEntry> {
        v.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
        v
    }

    /// The IORegistry reader against `ioreg` on this Mac, pad or not: every `IOHIDDevice` service
    /// (keyboards, trackpads, sensors) with the same ids, names, transport, primary usage and
    /// usage pairs. This proves the FFI's keys and CF downcasts without a pad; a Mac always has
    /// some HID service (a MacBook's "Apple Internal Keyboard / Trackpad", Apple's SPU sensors).
    #[test]
    fn gamecontroller_registry_reader_matches_ioreg() {
        let before = ioreg().expect("ioreg runs");
        let ours = hid_entries().expect("the IORegistry can be read");
        let after = ioreg().expect("ioreg runs");
        let theirs = ioreg_entries(&before);
        if theirs != ioreg_entries(&after) {
            eprintln!("gamecontroller: the HID devices changed while reading; not compared");
            return;
        }
        assert!(
            !theirs.is_empty(),
            "ioreg lists no IOHIDDevice service:\n{before}"
        );
        assert!(
            theirs
                .iter()
                .any(|e| e.primary.is_some() && !e.pairs.is_empty()),
            "ioreg's usages were not parsed: {theirs:?}"
        );
        assert_eq!(
            sorted(ours.clone()),
            sorted(theirs),
            "the FFI reader and ioreg differ"
        );
        eprintln!(
            "gamecontroller: {} IOHIDDevice service(s), {} with a product name, {} with a vendor id",
            ours.len(),
            ours.iter().filter(|e| e.product.is_some()).count(),
            ours.iter().filter(|e| e.vendor_id.is_some()).count()
        );
    }

    #[test]
    fn gamecontroller_ioreg_blocks_parse() {
        let text = r#"+-o AppleHIDTransportHIDDevice  <class AppleHIDTransportHIDDevice, id 0x1, registered>
    {
      "PrimaryUsagePage" = 1
      "Product" = "Apple Internal Keyboard / Trackpad"
      "Transport" = "FIFO"
      "HIDEventServiceProperties" = {"VendorID"=99,"Product"="nested"}
      "DeviceUsagePairs" = ({"DeviceUsagePage"=1,"DeviceUsage"=6},{"DeviceUsagePage"=65280,"DeviceUsage"=6})
      "PrimaryUsage" = 6
    }
+-o AppleSPUHIDDevice  <class AppleSPUHIDDevice, id 0x2, registered>
    {
      "VendorID" = 1452
      "ProductID" = 33028
      "Transport" = "SPU"
    }
"#;
        let e = ioreg_entries(text);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(e[0].primary, Some((1, 6)));
        assert_eq!(e[0].pairs, [(1, 6), (65280, 6)]);
        assert_eq!(
            e[0].product.as_deref(),
            Some("Apple Internal Keyboard / Trackpad")
        );
        assert_eq!(
            e[0].vendor_id, None,
            "a nested dictionary's key is not the device's"
        );
        assert_eq!((e[1].vendor_id, e[1].product_id), (Some(1452), Some(33028)));
        assert_eq!(e[1].transport.as_deref(), Some("SPU"));
        assert_eq!(e[1].primary, None);
    }

    #[test]
    fn gamecontroller_merge_pairs_by_name_then_family() {
        let hid = [
            hid(0x054c, 0x0ce6, Some("DualSense Wireless Controller"), 1),
            hid(0x045e, 0x0b13, Some("Xbox Wireless Controller"), 2),
            hid(0x2dc8, 0x6012, Some("8BitDo Ultimate 2C"), 3),
        ];
        let gc = [
            gc(Some("Xbox Wireless Controller"), "Xbox One"),
            gc(None, "DualSense"),
        ];
        let m = merge(&gc, &hid);
        assert_eq!(m.len(), 3, "{m:?}");
        // DualSense: no framework name, matched by family; the HID name is kept.
        assert_eq!(m[0].name, "DualSense Wireless Controller");
        assert_eq!(m[0].category.as_deref(), Some("DualSense"));
        assert!(m[0].in_framework && m[0].in_registry);
        assert_eq!(m[0].battery_percent, Some(80));
        // Xbox: matched by name.
        assert_eq!(m[1].name, "Xbox Wireless Controller");
        assert_eq!(
            (m[1].vendor_id, m[1].product_id),
            (Some(0x045e), Some(0x0b13))
        );
        assert!(m[1].in_framework);
        // A pad the framework does not list: registry only, no family.
        assert_eq!(m[2].name, "8BitDo Ultimate 2C");
        assert_eq!(m[2].category, None);
        assert!(!m[2].in_framework && m[2].in_registry);
        assert_eq!(m[2].battery_percent, None);
    }

    #[test]
    fn gamecontroller_merge_keeps_framework_only_pads_and_drops_built_in_ones() {
        let mut built_in = gc(Some("Siri Remote"), "Siri Remote (2nd Generation)");
        built_in.attached_to_device = true;
        let m = merge(&[gc(Some("MFi Pad"), "MFi"), built_in], &[]);
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!(m[0].name, "MFi Pad");
        assert_eq!((m[0].vendor_id, m[0].product_id), (None, None));
        assert!(m[0].in_framework && !m[0].in_registry);
        // A framework pad without a name shows its category.
        let m = merge(&[gc(None, "HID")], &[]);
        assert_eq!(m[0].name, "HID");
        // A registry pad without a product name shows its family, else a generic name.
        let m = merge(
            &[],
            &[hid(0x054c, 0x09cc, None, 1), hid(0x1234, 0x0001, None, 2)],
        );
        assert_eq!(m[0].name, "DualShock 4");
        assert_eq!(m[1].name, "Game controller");
    }

    #[test]
    fn gamecontroller_merge_pairs_two_pads_of_one_family_one_to_one() {
        let hid = [
            hid(0x054c, 0x0ce6, Some("DualSense Wireless Controller"), 1),
            hid(0x054c, 0x0ce6, Some("DualSense Wireless Controller"), 2),
        ];
        let mut second = gc(Some("DualSense Wireless Controller"), "DualSense");
        second.player_index = Some(1);
        let m = merge(
            &[
                gc(Some("DualSense Wireless Controller"), "DualSense"),
                second,
            ],
            &hid,
        );
        assert_eq!(m.len(), 2, "{m:?}");
        assert_eq!(m[0].player_index, Some(0));
        assert_eq!(m[1].player_index, Some(1));
        assert!(m.iter().all(|p| p.in_framework && p.in_registry));
        assert_eq!(m[0].location_id, Some(1));
        assert_eq!(m[1].location_id, Some(2));
    }

    #[test]
    fn gamecontroller_families_and_usages() {
        assert_eq!(category_of(0x054c, 0x0ce6), Some("DualSense"));
        assert_eq!(category_of(0x054c, 0x09cc), Some("DualShock 4"));
        assert_eq!(category_of(0x045e, 0x0b13), Some("Xbox One"));
        assert_eq!(category_of(0x045e, 0x028e), Some("Xbox 360"));
        assert_eq!(category_of(0x057e, 0x2009), Some("Switch Pro Controller"));
        assert_eq!(
            category_of(STEAM_VIRTUAL_GAMEPAD.0, STEAM_VIRTUAL_GAMEPAD.1),
            Some("Steam Virtual Gamepad")
        );
        assert_eq!(category_of(0x2dc8, 0x6012), None);
        assert!(is_game_usage(0x01, 0x05) && is_game_usage(0x01, 0x04));
        assert!(is_game_usage(0x01, 0x08));
        // Keyboards, mice and Apple's vendor sensor pages are not game controllers.
        assert!(!is_game_usage(0x01, 0x06) && !is_game_usage(0x01, 0x02));
        assert!(!is_game_usage(0xff00, 0x05));
        assert_eq!(game_usage(Some((0x01, 0x02)), &[(0x01, 0x05)]), Some(0x05));
        assert_eq!(game_usage(Some((0xff0c, 0x01)), &[]), None);
        assert_eq!(game_usage(None, &[]), None);
    }
}
