//! The per-exe AppDefaults floor (research 09 §1 "Layer 1"; M4 WP-4.7 task 13, U8).
//!
//! A game that Valve's Play button starts gets the Steam client's Unix environment, so no
//! `WINEDLLOVERRIDES` or `WINEDLLPATH_*` of wintomac's plan reaches it. What still reaches it is
//! the registry: Wine reads `HKCU\Software\Wine\AppDefaults\<exe>\DllOverrides` after the
//! environment and before the prefix-wide setting (`loadorder.c`), winemac reads
//! `AppDefaults\<exe>\Mac Driver` (modifier keys, `CaptureDisplaysForFullscreen`, confinement;
//! RetinaMode is prefix-wide only), and wined3d reads `AppDefaults\<exe>\Direct3D`. This module
//! keeps those keys for a prefix (the Steam prefix):
//!
//! - **Titles.** Each owner (`steam:<appid>`; WP-4.6 enumerates every `.exe` under each installed
//!   Steam title's install folder, in every connected library folder: Valve's Play can start any
//!   of them, kickoff 11a) gives its exe file names and one
//!   [`ExeKeys`] for them ([`TitleFloor`]).
//! - **Steam's own executables are pinned to builtin** ([`STEAM_EXES`], as frankea/Whisky does):
//!   every renderer DLL the catalog can link or override is `builtin` for them, so a prefix-wide
//!   native link never reaches the client's windows (the black Valve window). A pin always wins:
//!   a title that ships an exe of that name is a collision and gets nothing for it.
//! - **Basename collisions** (`Launcher.exe`, `Game.exe`, `UnityCrashHandler64.exe`): AppDefaults
//!   keys go by file name, so two titles that want different keys for one name get none for it
//!   (Wine's defaults), and the collision is reported. Equal keys are written once. A title with
//!   no keys (an environment-only renderer such as DXMT, or plain wined3d) wants Wine's defaults
//!   for its names, which is a want of its own: another title's keys for the same name would
//!   reach it from Play, so that name is a collision too.
//! - **The ledger** (`pfx/`[`LEDGER`], beside the hives, so snapshots, rollbacks and clones carry
//!   it with them) records each owner's floor and the values written. Removing an owner (an
//!   uninstall) deletes the values only it caused; offline, the keys those deletions left empty
//!   (`AppDefaults\<exe>\<sub>`, then `AppDefaults\<exe>`) are removed too, and no other key. A
//!   key emptied online stays (an empty key sets nothing).
//! - **Writes** go offline while no wineserver serves the prefix (each value checked against the
//!   hive, so a rollback that lost one gets it back), else through the host's `reg_import`
//!   (`OnlineRegExe`, §9.3) against the ledger.
//!
//! The keys are not `PrefixOp`s: the plan's ops are a launch's desired state and reconcile undoes
//! any applied op the next plan lacks, while the floor must hold across every launch.

use crate::error::PrefixError;
use crate::hive::{self, OfflineHive};
use crate::{fsops, server};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use wtm_model::{
    DllName, Hive, InstalledPrefix, InstalledRuntime, OverrideMode, PrefixOp, PrefixProcesses,
    RegData, RegOp,
};

/// `HKCU\Software\Wine\AppDefaults`.
pub const APP_DEFAULTS: &str = "Software\\Wine\\AppDefaults";

/// The ledger's file name inside the prefix's `pfx/`.
pub const LEDGER: &str = "wintomac-appdefaults.toml";

/// The owner of the Steam executables' pins.
pub const STEAM_CLIENT: &str = "steam-client";

/// Steam's own executables (research 09 §1 Layer 1 step 3): `steam.exe`, `steamwebhelper.exe`,
/// `gameoverlayui*.exe`, `steamerrorreporter*.exe` and `steamservice.exe`, as the client ships
/// them. [`is_steam_exe`] also matches other names of the two `*` families.
pub const STEAM_EXES: [&str; 7] = [
    "steam.exe",
    "steamwebhelper.exe",
    "gameoverlayui.exe",
    "gameoverlayui64.exe",
    "steamerrorreporter.exe",
    "steamerrorreporter64.exe",
    "steamservice.exe",
];

/// Whether `file_name` is one of Steam's own executables (case-insensitive).
pub fn is_steam_exe(file_name: &str) -> bool {
    let n = file_name.to_ascii_lowercase();
    let Some(stem) = n.strip_suffix(".exe") else {
        return false;
    };
    STEAM_EXES.contains(&n.as_str())
        || stem.starts_with("gameoverlayui")
        || stem.starts_with("steamerrorreporter")
}

/// The keys one exe gets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExeKeys {
    /// `AppDefaults\<exe>\DllOverrides` (the PrefixLink renderers' `n,b`, the pins' `b`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dll_overrides: BTreeMap<DllName, OverrideMode>,
    /// `AppDefaults\<exe>\Mac Driver` (`LeftCommandIsCtrl`, `CaptureDisplaysForFullscreen`, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mac_driver: BTreeMap<String, RegData>,
    /// `AppDefaults\<exe>\Direct3D` (wined3d's `renderer`, `csmt`, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub direct3d: BTreeMap<String, RegData>,
}

impl ExeKeys {
    pub fn is_empty(&self) -> bool {
        self.dll_overrides.is_empty() && self.mac_driver.is_empty() && self.direct3d.is_empty()
    }

    /// Every DLL of `dlls` pinned to `builtin` (Steam's executables).
    pub fn builtin(dlls: impl IntoIterator<Item = DllName>) -> ExeKeys {
        ExeKeys {
            dll_overrides: dlls
                .into_iter()
                .map(|d| (d, OverrideMode::Builtin))
                .collect(),
            ..ExeKeys::default()
        }
    }

    /// The registry values for exe `name`.
    fn ops(&self, name: &str) -> Vec<RegOp> {
        let key = |sub: &str| format!("{APP_DEFAULTS}\\{name}\\{sub}");
        let mut out = Vec::new();
        for (dll, mode) in &self.dll_overrides {
            out.push(RegOp {
                hive: Hive::User,
                key: key("DllOverrides"),
                value: dll.as_str().to_owned(),
                data: Some(RegData::Sz(winecfg_spelling(*mode).to_owned())),
            });
        }
        for (sub, values) in [
            ("Mac Driver", &self.mac_driver),
            ("Direct3D", &self.direct3d),
        ] {
            for (v, d) in values {
                out.push(RegOp {
                    hive: Hive::User,
                    key: key(sub),
                    value: v.clone(),
                    data: Some(d.clone()),
                });
            }
        }
        out
    }
}

/// How winecfg writes a load order in `DllOverrides` (Wine's `parse_load_order` reads it).
pub fn winecfg_spelling(mode: OverrideMode) -> &'static str {
    match mode {
        OverrideMode::Native => "native",
        OverrideMode::Builtin => "builtin",
        OverrideMode::NativeBuiltin => "native,builtin",
        OverrideMode::BuiltinNative => "builtin,native",
        OverrideMode::Disabled => "",
    }
}

/// One owner's floor: its exe file names (a path keeps only its file name) and their keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleFloor {
    pub exes: Vec<String>,
    #[serde(default)]
    pub keys: ExeKeys,
}

/// An exe name that more than one owner asked for with different keys, or a title's exe that
/// shares a name with one of Steam's: it gets no title keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collision {
    /// The file name, as the first owner spelled it.
    pub exe: String,
    /// The owners that asked, sorted ([`STEAM_CLIENT`] for a pinned name).
    pub owners: Vec<String>,
}

/// The values a set of floors comes to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FloorPlan {
    pub ops: Vec<RegOp>,
    pub collisions: Vec<Collision>,
}

/// The file name of an exe path (`bin/Game.exe` → `Game.exe`), or `None` for a name that is not
/// an `.exe` file name.
pub fn exe_name(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next()?.trim();
    let ok = name.len() > 4
        && name.to_ascii_lowercase().ends_with(".exe")
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '[' | ']'));
    ok.then_some(name)
}

/// The values `titles` and the Steam pins (`pins`: the DLLs Steam's executables keep builtin)
/// come to, with the collisions (see the module docs). Deterministic: by exe name, then key.
pub fn plan(titles: &BTreeMap<String, TitleFloor>, pins: &[DllName]) -> FloorPlan {
    // lowercase name → (spelling, [(owner, keys)])
    type Wants<'a> = (String, Vec<(&'a str, &'a ExeKeys)>);
    let mut by_name: BTreeMap<String, Wants<'_>> = BTreeMap::new();
    for (owner, t) in titles {
        // Every title that names an exe counts, also one with no keys: it wants Wine's defaults
        // for that name, and another title's keys must not reach it.
        if owner == STEAM_CLIENT {
            continue;
        }
        for exe in &t.exes {
            let Some(name) = exe_name(exe) else { continue };
            let e = by_name
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| (name.to_owned(), Vec::new()));
            if !e.1.iter().any(|(o, _)| o == owner) {
                e.1.push((owner.as_str(), &t.keys));
            }
        }
    }
    let mut out = FloorPlan::default();
    let pinned = ExeKeys::builtin(pins.iter().cloned());
    if !pinned.is_empty() {
        for exe in STEAM_EXES {
            out.ops.extend(pinned.ops(exe));
        }
    }
    for (lower, (name, wants)) in by_name {
        if is_steam_exe(&lower) {
            let mut owners: Vec<String> = wants.iter().map(|(o, _)| (*o).to_owned()).collect();
            owners.push(STEAM_CLIENT.to_owned());
            owners.sort();
            out.collisions.push(Collision { exe: name, owners });
            continue;
        }
        let first = wants[0].1;
        if wants.iter().any(|(_, k)| *k != first) {
            let mut owners: Vec<String> = wants.iter().map(|(o, _)| (*o).to_owned()).collect();
            owners.sort();
            out.collisions.push(Collision { exe: name, owners });
            continue;
        }
        out.ops.extend(first.ops(&name));
    }
    out
}

/// The ledger (`pfx/`[`LEDGER`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    pub schema: u32,
    /// Each owner's floor.
    #[serde(default)]
    pub titles: BTreeMap<String, TitleFloor>,
    /// The values written last time (what a removed owner's values are deleted from).
    #[serde(default)]
    pub applied: Vec<RegOp>,
}

impl Ledger {
    pub const SCHEMA: u32 = 1;
}

fn ledger_path(pfx: &Path) -> PathBuf {
    pfx.join(LEDGER)
}

/// The ledger of the prefix at `pfx` (empty when there is none).
pub fn load(pfx: &Path) -> Result<Ledger, PrefixError> {
    let path = ledger_path(pfx);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Ledger {
                schema: Ledger::SCHEMA,
                ..Ledger::default()
            });
        }
        Err(e) => return Err(PrefixError::io("read", &path, e)),
    };
    let l: Ledger = toml::from_str(&text)
        .map_err(|e| PrefixError::Integrity(format!("{}: {e}", path.display())))?;
    if l.schema != Ledger::SCHEMA {
        return Err(PrefixError::Unsupported(format!(
            "{} has schema {} (this build reads {})",
            path.display(),
            l.schema,
            Ledger::SCHEMA
        )));
    }
    Ok(l)
}

fn save(pfx: &Path, l: &Ledger) -> Result<(), PrefixError> {
    let text = toml::to_string(l)
        .map_err(|e| PrefixError::InvalidInput(format!("the AppDefaults ledger: {e}")))?;
    fsops::write_atomic(&ledger_path(pfx), text.as_bytes())
}

/// What a floor update changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FloorReport {
    /// Values written (new or changed).
    pub written: usize,
    /// Values deleted (their owner went, or a collision appeared).
    pub removed: usize,
    /// Through the running server (`reg_import`).
    pub online: bool,
    /// The exes per owner the floor now covers.
    pub owners: usize,
    pub collisions: Vec<Collision>,
}

/// What [`update`] does to the ledger's titles.
///
/// A title whose keys could not be worked out this time (its plan failed: a damaged overrides
/// file, a runtime that left) keeps the keys the ledger has for it, with its exes refreshed
/// ([`Change::SetKeepingKeys`], `Replace`'s `keep`), so a plan error never strips a title's
/// renderer and Mac Driver keys (WP-4.5 request 7). One the ledger has no floor for gets the keys
/// given (none: Wine's defaults, still a want of its own).
#[derive(Debug, Clone)]
pub enum Change {
    /// Sets one owner's floor (`None` removes it: an uninstall).
    Set(String, Option<TitleFloor>),
    /// Sets one owner's floor as `Set` does, but with the keys the ledger has for it (the
    /// floor's own when the ledger has no floor for it): the floor's exes, the last keys known.
    SetKeepingKeys(String, TitleFloor),
    /// Replaces every owner's floor with `set`'s. An owner of `set` that `keep` names keeps the
    /// keys the ledger has for it, as [`Change::SetKeepingKeys`] does; an owner `set` lacks is
    /// removed whether or not `keep` names it.
    Replace {
        set: BTreeMap<String, TitleFloor>,
        keep: BTreeSet<String>,
    },
    /// Only re-applies the ledger (and the pins).
    Keep,
}

/// `floor` with the keys of `last` (the ledger's floor for its owner) when there is one.
fn keeping_keys(floor: TitleFloor, last: Option<&TitleFloor>) -> TitleFloor {
    match last {
        Some(l) => TitleFloor {
            exes: floor.exes,
            keys: l.keys.clone(),
        },
        None => floor,
    }
}

/// Applies `change` to the ledger of `prefix` and brings its AppDefaults keys to the result,
/// with Steam's executables pinned to builtin for `pins`. `host` is needed only while a server
/// serves the prefix; it is attached to `rt` first. The caller holds the prefix lock.
pub async fn update(
    prefix: &InstalledPrefix,
    rt: &InstalledRuntime,
    change: Change,
    pins: &[DllName],
    host: Option<&dyn PrefixProcesses>,
) -> Result<FloorReport, PrefixError> {
    let pfx = prefix.pfx.as_path().to_path_buf();
    let mut ledger = load(&pfx)?;
    let not_pins = |owner: &str| {
        if owner == STEAM_CLIENT {
            Err(PrefixError::InvalidInput(format!(
                "{STEAM_CLIENT} is the pins' owner, not a title"
            )))
        } else {
            Ok(())
        }
    };
    match change {
        Change::Set(owner, floor) => {
            not_pins(&owner)?;
            match floor {
                Some(f) => {
                    ledger.titles.insert(owner, f);
                }
                None => {
                    ledger.titles.remove(&owner);
                }
            }
        }
        Change::SetKeepingKeys(owner, floor) => {
            not_pins(&owner)?;
            let f = keeping_keys(floor, ledger.titles.get(&owner));
            ledger.titles.insert(owner, f);
        }
        Change::Replace { set, keep } => {
            let last = std::mem::take(&mut ledger.titles);
            ledger.titles = set
                .into_iter()
                .map(|(owner, f)| {
                    let f = if keep.contains(&owner) {
                        keeping_keys(f, last.get(&owner))
                    } else {
                        f
                    };
                    (owner, f)
                })
                .collect();
        }
        Change::Keep => {}
    }
    let p = plan(&ledger.titles, pins);
    let same = |a: &RegOp, b: &RegOp| {
        a.hive == b.hive
            && a.key.eq_ignore_ascii_case(&b.key)
            && a.value.eq_ignore_ascii_case(&b.value)
    };
    let gone: Vec<RegOp> = ledger
        .applied
        .iter()
        .filter(|o| !p.ops.iter().any(|n| same(o, n)))
        .map(|o| RegOp {
            data: None,
            ..o.clone()
        })
        .collect();
    let online = server::server_running(&pfx);
    let (written, removed) = if online {
        let host = host.ok_or_else(|| PrefixError::ServerRunning(prefix.meta.id.to_string()))?;
        let fresh: Vec<RegOp> = p
            .ops
            .iter()
            .filter(|n| !ledger.applied.contains(n))
            .cloned()
            .collect();
        let ops: Vec<PrefixOp> = fresh
            .iter()
            .chain(&gone)
            .cloned()
            .map(PrefixOp::Registry)
            .collect();
        if !ops.is_empty() {
            host.attach(prefix, rt).await?;
            host.reg_import(&prefix.meta.id, &ops).await?;
        }
        (fresh.len(), gone.len())
    } else {
        offline(&pfx, &p.ops, &gone)?
    };
    ledger.schema = Ledger::SCHEMA;
    ledger.applied = p.ops;
    save(&pfx, &ledger)?;
    Ok(FloorReport {
        written,
        removed,
        online,
        owners: ledger.titles.len(),
        collisions: p.collisions,
    })
}

/// Writes the values of `want` that the hive lacks and deletes `gone`, then removes the keys
/// those deletions left with no value and no subkey: each `gone` value's key, then its
/// `AppDefaults\<exe>` parent. No other key is touched. Returns (written, removed).
fn offline(pfx: &Path, want: &[RegOp], gone: &[RegOp]) -> Result<(usize, usize), PrefixError> {
    let path = hive::hive_path(pfx, Hive::User);
    let mut h = OfflineHive::load(&path)?;
    let now = hive::now_secs();
    let mut written = 0;
    for op in want {
        if h.get(&op.key, &op.value) != op.data {
            h.apply(op, now);
            written += 1;
        }
    }
    let mut removed = 0;
    for op in gone {
        if h.delete(&op.key, &op.value, now) {
            removed += 1;
        }
    }
    let mut pruned = 0;
    for key in emptied_keys(gone) {
        if h.remove_key_if_empty(&key) {
            pruned += 1;
        }
    }
    if written > 0 || removed > 0 || pruned > 0 {
        h.save(&path)?;
    }
    Ok((written, removed))
}

/// The keys `gone`'s deletions may have emptied, deepest first: each value's key, then its
/// parent while that is still under `AppDefaults\` (the `<exe>` key; never `AppDefaults` itself).
fn emptied_keys(gone: &[RegOp]) -> Vec<String> {
    let under = format!("{}\\", APP_DEFAULTS.to_ascii_lowercase());
    let mut keys: Vec<String> = Vec::new();
    for op in gone {
        let mut key = op.key.trim_end_matches('\\').to_owned();
        while key.to_ascii_lowercase().starts_with(&under) {
            if !keys.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
                keys.push(key.clone());
            }
            match key.rsplit_once('\\') {
                Some((parent, _)) => key = parent.to_owned(),
                None => break,
            }
        }
    }
    // Deepest first, so a parent is looked at once its subkeys are gone.
    keys.sort_by_key(|k| std::cmp::Reverse(k.matches('\\').count()));
    keys
}

#[cfg(test)]
mod tests;
