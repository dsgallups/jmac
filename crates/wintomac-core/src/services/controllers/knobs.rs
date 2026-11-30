//! The per-device "Use raw HID" knob (MILESTONES WP-4.5 task 5; ARCHITECTURE §11.4 "Controllers").
//!
//! **What it does in Wine.** winebus exposes each game pad either as a raw HID device (its IOHID
//! bus on macOS: reports passed through unchanged, so DualSense haptics, adaptive triggers and the
//! touchpad reach a game that speaks to the pad itself) or through SDL (`Map Controllers`: a
//! gamepad in the XInput layout, which XInput games see). Which one is a per-device choice,
//! read by winebus (which opens its service key through the `CurrentControlSet` link) from
//!
//! ```text
//! HKEY_LOCAL_MACHINE\System\CurrentControlSet\Services\WineBus\Devices\<vid>/<pid>   (lower-case hex)
//!     "Hidraw" = dword:1   raw HID (IOHID)
//!     "Hidraw" = dword:0   SDL
//! ```
//!
//! (research 06 §5 [V]; the key and the `%04x/%04x` spelling are in Sikarugir 11.0_1's
//! `winebus.sys` [M WP-4.5]). Without the value winebus decides by itself (it prefers raw HID for
//! DualShock 4 and DualSense pads [I]). winebus reads it per device as the device appears, so a
//! change reaches a pad when that prefix's Wine server next starts, or when the pad is plugged in
//! again while it runs [I]; never while the server already shows the pad.
//!
//! **The concrete path.** `CurrentControlSet` is a registry link (`#link`, `SymbolicLinkValue` =
//! `\Registry\Machine\System\ControlSet001`), and the key a booted prefix stores is
//! `[System\\ControlSet001\\Services\\winebus]`. The offline hive editor
//! (`wtm_prefix::hive::OfflineHive`, what `reconcile` uses while no server runs) follows no link,
//! so a value written through the alias would land in a block of its own under the link, where
//! winebus never looks and where a later delete would miss Wine's own copy. The knobs are
//! therefore written at [`WINEBUS_KEY`], the path Wine itself keeps; online (`reg_import`) that
//! path is the same key. [`ALIAS_KEY`] is matched only to replace and undo ops an earlier build
//! wrote through the alias.
//!
//! **Where it lives.** `$DATA/controllers/settings.json` (`{ "schema": 1, "raw_hid": {
//! "054c:0ce6": true } }`), keyed by model ([`super::pads::model_key`]); a missing file means no
//! knob is set. [`winebus_ops`] turns the settings into the prefix's desired registry state: one
//! `RegOp` per knob, or the deletion of the value when a knob is cleared (`None`). They are the
//! whole desired state of these values, so `reconcile` undoes a dropped one.
//!
//! **Where it applies.** Every Windows plan carries these ops (`services::library::launch_attempt`
//! appends `controllers::winebus_ops`, M4 contracts C1), so every prefix gets them at its next
//! reconcile: game prefixes, the Steam prefix (through a Steam title's plan) and
//! `controllers_test`'s scratch prefix alike. A pad sees the change once that prefix's server
//! restarts (for a Steam title, once the Steam client restarts) or the pad is plugged in again.

use super::pads::model_key;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, Hive, PrefixOp, RegData, RegOp};

/// winebus' service key, under `HKEY_LOCAL_MACHINE`, at the control set Wine stores
/// (`CurrentControlSet` links to `ControlSet001`), spelled as `wine.inf` makes it.
pub(crate) const WINEBUS_KEY: &str = r"System\ControlSet001\Services\winebus";
/// The same key through the `CurrentControlSet` link: never written, only recognised (module
/// doc, "The concrete path").
pub(crate) const ALIAS_KEY: &str = r"System\CurrentControlSet\Services\WineBus";
/// The per-device value.
pub(crate) const HIDRAW_VALUE: &str = "Hidraw";
/// The settings file's schema.
pub(crate) const SCHEMA: u32 = 1;

/// `$DATA/controllers/settings.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ControllerSettings {
    #[serde(default)]
    pub(crate) schema: u32,
    /// Model (`054c:0ce6`) → raw HID on (`true`) or SDL (`false`). A model that is absent is
    /// Wine's choice.
    #[serde(default)]
    pub(crate) raw_hid: BTreeMap<String, bool>,
}

impl ControllerSettings {
    /// The knob of a model: `Some(true)` raw HID, `Some(false)` SDL, `None` Wine's choice.
    pub(crate) fn raw_hid(&self, vendor_id: u16, product_id: u16) -> Option<bool> {
        self.raw_hid.get(&model_key(vendor_id, product_id)).copied()
    }

    /// Sets or clears (`None`) the knob of a model; whether that changed anything.
    pub(crate) fn set_raw_hid(
        &mut self,
        vendor_id: u16,
        product_id: u16,
        raw: Option<bool>,
    ) -> bool {
        let k = model_key(vendor_id, product_id);
        match raw {
            Some(on) => self.raw_hid.insert(k, on) != Some(on),
            None => self.raw_hid.remove(&k).is_some(),
        }
    }
}

/// `$DATA/controllers`.
pub(crate) fn dir(data: &Path) -> PathBuf {
    data.join("controllers")
}

/// `$DATA/controllers/settings.json`.
pub(crate) fn settings_path(data: &Path) -> PathBuf {
    dir(data).join("settings.json")
}

/// The settings; a missing file is the default (no knob set). The schema is read first, so a
/// newer build's file is `unsupported` (left for the build that wrote it) even when it adds
/// fields, which the strict parse (`deny_unknown_fields`) would report as damage. Anything else
/// that does not parse, a file that is not one JSON object included, is an integrity error.
/// Neither is ever silently replaced.
pub(crate) fn load(data: &Path) -> Result<ControllerSettings, CoreError> {
    let p = settings_path(data);
    match std::fs::read(&p) {
        Ok(b) => {
            let damaged = |why: String| {
                CoreError::integrity(format!(
                    "{} does not parse ({why}); fix or remove it",
                    p.display()
                ))
            };
            let v: serde_json::Value =
                serde_json::from_slice(&b).map_err(|e| damaged(e.to_string()))?;
            let Some(obj) = v.as_object() else {
                return Err(damaged("not a JSON object".into()));
            };
            let schema = match obj.get("schema") {
                None => 0,
                Some(n) => n
                    .as_u64()
                    .ok_or_else(|| damaged("`schema` is not a number".into()))?,
            };
            if schema > u64::from(SCHEMA) {
                return Err(CoreError::unsupported(format!(
                    "{} has schema {schema} from a newer jmac; this one reads {SCHEMA}",
                    p.display()
                )));
            }
            serde_json::from_value(v).map_err(|e| damaged(e.to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ControllerSettings {
            schema: SCHEMA,
            ..ControllerSettings::default()
        }),
        Err(e) => Err(CoreError::internal(format!("read {}: {e}", p.display()))),
    }
}

/// Writes the settings atomically.
pub(crate) fn save(data: &Path, s: &ControllerSettings) -> Result<(), CoreError> {
    let p = settings_path(data);
    wtm_store::fsutil::ensure_dir(&dir(data))
        .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", dir(data).display())))?;
    let s = ControllerSettings {
        schema: SCHEMA,
        ..s.clone()
    };
    let body = serde_json::to_vec_pretty(&s)
        .map_err(|e| CoreError::internal(format!("settings.json: {e}")))?;
    wtm_store::fsutil::atomic_write(&p, &body, 0o644)
        .map_err(|e| CoreError::internal(format!("write {}: {e}", p.display())))
}

/// The registry key of one model's knob (`…\winebus\Devices\054c/0ce6`).
pub(crate) fn device_key(vendor_id: u16, product_id: u16) -> String {
    format!(r"{WINEBUS_KEY}\Devices\{vendor_id:04x}/{product_id:04x}")
}

/// Whether a System-hive key is one of winebus' per-device keys, at the concrete control set or
/// through the `CurrentControlSet` link (ASCII case-insensitive, as the registry).
pub(crate) fn is_device_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [WINEBUS_KEY, ALIAS_KEY].iter().any(|k| {
        let prefix = format!(r"{k}\devices\").to_ascii_lowercase();
        key.starts_with(&prefix)
    })
}

/// The prefix ops of the settings: `Hidraw` = 1 or 0 per knob, in model order.
pub(crate) fn winebus_ops(s: &ControllerSettings) -> Vec<PrefixOp> {
    s.raw_hid
        .iter()
        .filter_map(|(model, &on)| {
            let (v, p) = super::pads::ids_of(model)?;
            Some(PrefixOp::Registry(RegOp {
                hive: Hive::System,
                key: device_key(v, p),
                value: HIDRAW_VALUE.to_owned(),
                data: Some(RegData::Dword(u32::from(on))),
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_knobs_round_trip_and_default_to_none() {
        let d = tempfile::tempdir().unwrap();
        let s = load(d.path()).unwrap();
        assert_eq!(s.schema, SCHEMA);
        assert!(s.raw_hid.is_empty());
        assert!(winebus_ops(&s).is_empty());
        let mut s = s;
        s.set_raw_hid(0x054c, 0x0ce6, Some(true));
        s.set_raw_hid(0x045e, 0x0b13, Some(false));
        save(d.path(), &s).unwrap();
        let back = load(d.path()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.raw_hid(0x054c, 0x0ce6), Some(true));
        assert_eq!(back.raw_hid(0x045e, 0x0b13), Some(false));
        assert_eq!(back.raw_hid(0x057e, 0x2009), None);
        let text = std::fs::read_to_string(settings_path(d.path())).unwrap();
        assert!(text.contains("\"054c:0ce6\": true"), "{text}");
        let mut cleared = back;
        assert!(cleared.set_raw_hid(0x054c, 0x0ce6, None));
        assert_eq!(cleared.raw_hid.len(), 1);
        // Setting what is already set, or clearing what is not, changes nothing.
        assert!(!cleared.set_raw_hid(0x054c, 0x0ce6, None));
        assert!(!cleared.set_raw_hid(0x045e, 0x0b13, Some(false)));
        assert!(cleared.set_raw_hid(0x045e, 0x0b13, Some(true)));
    }

    #[test]
    fn controllers_knobs_refuse_a_damaged_or_newer_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir(d.path())).unwrap();
        std::fs::write(settings_path(d.path()), b"{ nope").unwrap();
        let e = load(d.path()).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Integrity, "{e:?}");
        std::fs::write(settings_path(d.path()), br#"{"schema": 9, "raw_hid": {}}"#).unwrap();
        assert_eq!(
            load(d.path()).unwrap_err().kind,
            wtm_model::ErrorKind::Unsupported
        );
        // A newer build's file usually adds a field: still `unsupported`, never "damaged, fix or
        // remove it", which would invite deleting the newer build's knobs.
        std::fs::write(
            settings_path(d.path()),
            br#"{"schema": 2, "raw_hid": {"054c:0ce6": true}, "per_pad": {}}"#,
        )
        .unwrap();
        let e = load(d.path()).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
        assert!(!e.message.contains("remove"), "{e:?}");
        // This build's schema with a field it does not know is damage.
        std::fs::write(
            settings_path(d.path()),
            br#"{"schema": 1, "raw_hid": {}, "per_pad": {}}"#,
        )
        .unwrap();
        assert_eq!(
            load(d.path()).unwrap_err().kind,
            wtm_model::ErrorKind::Integrity
        );
        // A schema that is not a number is damage too, and a file the probe reads but the strict
        // parse does not.
        for bad in [
            &br#"{"schema": "x"}"#[..],
            br#"{"schema": 1, "raw_hid": []}"#,
            b"[]",
        ] {
            std::fs::write(settings_path(d.path()), bad).unwrap();
            assert_eq!(
                load(d.path()).unwrap_err().kind,
                wtm_model::ErrorKind::Integrity,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    /// The ops render as winebus reads them: `Devices\<vid>/<pid>` with lower-case hex under the
    /// service key, a DWORD `Hidraw`.
    #[test]
    fn controllers_knobs_become_winebus_registry_values() {
        let mut s = ControllerSettings::default();
        s.set_raw_hid(0x054c, 0x0CE6, Some(true));
        s.set_raw_hid(0x045e, 0x0b13, Some(false));
        s.raw_hid.insert("not-a-model".into(), true);
        let ops = winebus_ops(&s);
        assert_eq!(ops.len(), 2, "a bad key is skipped: {ops:?}");
        let PrefixOp::Registry(first) = &ops[0] else {
            panic!("{ops:?}")
        };
        assert_eq!(first.hive, Hive::System);
        assert_eq!(
            first.key,
            r"System\ControlSet001\Services\winebus\Devices\045e/0b13"
        );
        assert_eq!(first.value, "Hidraw");
        assert_eq!(first.data, Some(RegData::Dword(0)));
        assert!(
            ops.iter()
                .all(|op| matches!(op, PrefixOp::Registry(r) if is_device_key(&r.key)))
        );
        // Both spellings of winebus' device keys are recognised, nothing else.
        assert!(is_device_key(
            r"system\currentcontrolset\services\WINEBUS\Devices\054c/0ce6"
        ));
        assert!(is_device_key(
            r"System\ControlSet001\Services\winebus\Devices\054c/0ce6"
        ));
        assert!(!is_device_key(r"System\ControlSet001\Services\winebus"));
        assert!(!is_device_key(
            r"System\ControlSet002\Services\winebus\Devices\054c/0ce6"
        ));
        assert!(!is_device_key(r"Software\Wine\Mac Driver"));
    }

    /// The beginning of a booted prefix's `system.reg` as Wine writes it (Sikarugir 11.0_1's
    /// template): `CurrentControlSet` is a link to `ControlSet001`, which holds winebus' key.
    const LINKED_SYSTEM_REG: &str = "WINE REGISTRY Version 2
;; All keys relative to REGISTRY\\\\Machine

#arch=win64

[System\\\\ControlSet001\\\\Services\\\\winebus] 1793707402
#time=1dd6b8b52ed9a7c
\"Description\"=\"Wine HID bus driver\"
\"Start\"=dword:00000003

[System\\\\CurrentControlSet] 1793707380
#time=1dd6b8b4593174e
#link
\"SymbolicLinkValue\"=hex(6):5c,00,52,00,65,00,67,00,69,00,73,00,74,00,72,00,79,\\
  00,5c,00,4d,00,61,00,63,00,68,00,69,00,6e,00,65,00,5c,00,53,00,79,00,73,00,\\
  74,00,65,00,6d,00,5c,00,43,00,6f,00,6e,00,74,00,72,00,6f,00,6c,00,53,00,65,\\
  00,74,00,30,00,30,00,31,00

";

    /// Offline (the hive editor, which follows no link) the knob lands in winebus' own key at
    /// `ControlSet001`, the block Wine loads and saves, and no block appears under the link;
    /// clearing it deletes that same value.
    #[test]
    fn controllers_knobs_land_in_the_control_set_wine_keeps() {
        let mut s = ControllerSettings::default();
        s.set_raw_hid(0x054c, 0x0ce6, Some(true));
        let mut hive =
            wtm_prefix::hive::OfflineHive::parse("system.reg", LINKED_SYSTEM_REG).unwrap();
        for op in &winebus_ops(&s) {
            let PrefixOp::Registry(r) = op else { continue };
            hive.apply(r, 1_700_000_000);
        }
        let text = hive.render();
        assert!(
            text.contains(
                "[System\\\\ControlSet001\\\\Services\\\\winebus\\\\Devices\\\\054c/0ce6]"
            ),
            "{text}"
        );
        assert!(text.contains("\"Hidraw\"=dword:00000001"), "{text}");
        assert!(
            !text.contains("[System\\\\CurrentControlSet\\\\"),
            "nothing is written under the link: {text}"
        );
        // Wine's own spelling of the key (`Winebus`, any case) is the same key.
        assert_eq!(
            hive.get(
                r"SYSTEM\controlset001\services\WINEBUS\devices\054C/0CE6",
                "hidraw"
            ),
            Some(RegData::Dword(1))
        );
        // Cleared: reconcile's undo is the same op with no data.
        for op in &winebus_ops(&s) {
            let PrefixOp::Registry(r) = op else { continue };
            hive.apply(
                &RegOp {
                    data: None,
                    ..r.clone()
                },
                1_700_000_001,
            );
        }
        let back = wtm_prefix::hive::OfflineHive::parse("system.reg", &hive.render()).unwrap();
        assert_eq!(back.get(&device_key(0x054c, 0x0ce6), HIDRAW_VALUE), None);
    }

    /// Through `reconcile` on a prefix whose `system.reg` has the link, offline (no server):
    /// setting the knob writes it where winebus reads it, clearing it deletes that value, and an
    /// earlier build's op through the link is undone and replaced, leaving the value once, at
    /// `ControlSet001`.
    #[tokio::test]
    async fn controllers_knobs_reconcile_offline_on_a_linked_hive() {
        use wtm_model::{InstalledPrefix, PrefixId, PrefixRole, SyncMode, UnixPath};
        let d = tempfile::tempdir().unwrap();
        let rt = wtm_testkit::fixtures::sikarugir(d.path());
        let meta = wtm_testkit::fixtures::prefix_meta(
            PrefixId::scratch("exe", "67e29fb3").unwrap(),
            PrefixRole::Scratch,
            &rt,
            SyncMode::Msync,
        );
        let mut prefix = InstalledPrefix::at(meta, UnixPath::new(d.path().join("p")).unwrap());
        wtm_testkit::fakewine::init_prefix(prefix.pfx.as_path()).unwrap();
        let system = prefix.pfx.as_path().join("system.reg");
        std::fs::write(&system, LINKED_SYSTEM_REG).unwrap();
        wtm_prefix::layout::write_meta(&prefix).unwrap();
        let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
        let home = d.path().join("home");
        let owner = wtm_prefix::create::Owner {
            user: &user,
            home: &home,
        };
        let value = || {
            let h = wtm_prefix::hive::OfflineHive::load(&system).unwrap();
            let shadow = h
                .key_paths()
                .filter(|k| {
                    k.to_ascii_lowercase()
                        .starts_with(r"system\currentcontrolset\")
                })
                .map(str::to_owned)
                .collect::<Vec<_>>();
            (h.get(&device_key(0x054c, 0x0ce6), HIDRAW_VALUE), shadow)
        };

        let mut s = ControllerSettings::default();
        s.set_raw_hid(0x054c, 0x0ce6, Some(true));
        let r = wtm_prefix::reconcile::reconcile(&mut prefix, &winebus_ops(&s), &owner, None)
            .await
            .unwrap();
        assert!(!r.online && r.applied == 1, "{r:?}");
        assert_eq!(value(), (Some(RegData::Dword(1)), Vec::new()));

        // Cleared: the dropped op's value is deleted from the same key.
        let r = wtm_prefix::reconcile::reconcile(&mut prefix, &[], &owner, None)
            .await
            .unwrap();
        assert_eq!(r.undone, 1, "{r:?}");
        assert_eq!(value(), (None, Vec::new()));

        // A prefix an earlier build reconciled through the link: its op is undone (in the block
        // it wrote) and the concrete one applied; one value remains, where winebus reads it.
        let alias = RegOp {
            hive: Hive::System,
            key: format!(r"{ALIAS_KEY}\Devices\054c/0ce6"),
            value: HIDRAW_VALUE.to_owned(),
            data: Some(RegData::Dword(0)),
        };
        wtm_prefix::reconcile::reconcile(
            &mut prefix,
            &[PrefixOp::Registry(alias.clone())],
            &owner,
            None,
        )
        .await
        .unwrap();
        let (_, shadow) = value();
        assert_eq!(
            shadow.len(),
            1,
            "the old spelling made a block under the link"
        );
        let r = wtm_prefix::reconcile::reconcile(&mut prefix, &winebus_ops(&s), &owner, None)
            .await
            .unwrap();
        assert_eq!((r.undone, r.applied), (1, 1), "{r:?}");
        let h = wtm_prefix::hive::OfflineHive::load(&system).unwrap();
        assert_eq!(h.get(&alias.key, HIDRAW_VALUE), None);
        assert_eq!(
            h.get(&device_key(0x054c, 0x0ce6), HIDRAW_VALUE),
            Some(RegData::Dword(1))
        );
    }
}
