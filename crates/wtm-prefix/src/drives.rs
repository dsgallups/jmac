//! Drive letters (`pfx/dosdevices/<x>:`, ARCHITECTURE §9.4).
//!
//! - `DrivePolicy::Scoped { map }` (game prefixes): no `z:`; each mapped letter is a symlink to its
//!   target (`d:` → the install root). This is accident and privacy prevention, not isolation
//!   (§17).
//! - `DrivePolicy::Open` (the Steam prefix for now, and `runtime.drives = "open"` recipes): `z:` →
//!   `/`.
//! - **The runtime's data drive** ([`runtime_data`]): a Scoped prefix that launches also maps
//!   `y:` → the runtime's `share/wine`, where Sikarugir and Gcenx ship wine-mono and wine-gecko
//!   unpacked (ARCHITECTURE §8.2). Wine's `mscoree` reaches the shared wine-mono only by a DOS
//!   path (`WINEDATADIR`, or the data directory through `wine_get_dos_file_name`) and refuses a
//!   `\\?\unix\…` one, so without `z:` every .NET program fails with "Wine Mono is not
//!   installed" (R22, contract-changes "WP-1.7" items 20 and 32). The directory is a committed
//!   store tree with no write bit (§5 rule 10), so this exposes nothing of the user's.
//!
//! - **The Steam prefix's library letters** ([`library_letters`], §9.6): one letter per library
//!   folder, `s:` first ([`LIBRARY_LETTERS`]), never `c:`, `d:` (a game prefix's install root),
//!   `i:` (an installer's folder), `y:` (the runtime's data) or `z:`. An `Open` Steam prefix maps
//!   them beside `z:`; a Scoped one (R20, WP-3.3 task 3) is exactly `c:`, the library letters and
//!   `y:` ([`steam_policy`]). The client host holds it to that with [`normalise`] (its
//!   `align_drives`); [`apply_exact`] is the same step with no applied ops, which R20's IT case
//!   takes.
//!
//! - **Host volumes** (contract-changes "M3 sitting: host volume letters"). At every wineserver
//!   start, Wine's mountmgr gives each removable DiskArbitration volume a letter. That covers a
//!   mounted disk image, a USB stick and a CD. It takes the letter whose raw device link `<x>::`
//!   names the volume's device, whatever that letter's `<x>:` maps. Otherwise it takes the lowest
//!   letter from `c:` (`d:` for a CD) that has neither `<x>:` nor `<x>::`. It then replaces
//!   `<x>:` with the mount point and records the letter's type in HKLM `Software\Wine\Drives`
//!   ([`TYPES_KEY`]). A disk image is recorded as `"floppy"`, which makes the drive
//!   `DRIVE_REMOVABLE`. Left alone, a template built while a disk image is mounted keeps `d:` and
//!   `d::` → the volume, and every clone of it loses its `d:` (the install root) at its first
//!   Wine start. A Scoped prefix whose `d:` is the game gets the volume as `e:` instead.
//!   [`normalise`] therefore holds a prefix's letters to its [`Layout`]. No letter of wintomac's
//!   keeps a `<x>::`. A template, a fresh clone and a Scoped prefix map exactly `c:` and their
//!   letters. A Scoped prefix also **reserves** every other letter `d:`–`z:` with a dangling
//!   `<x>::` → [`RESERVED_TARGET`]: mountmgr treats a dangling `<x>::` as a letter in use, so no
//!   volume gets a letter there, and Wine's drive code ignores a letter that has no `<x>:`. An
//!   `Open` prefix in use keeps the letters it does not own but holds no reservation, so a
//!   prefix that was Scoped gets volume letters again once it is `Open`. A letter wintomac maps
//!   always keeps one of its two links while it changes, so mountmgr never sees it free.
//!   [`scrub_types`] removes the recorded types offline.
//!
//! `c:` belongs to Wine (`../drive_c`) and is never touched.

use crate::error::PrefixError;
use crate::hive::{self, HiveError};
use std::path::{Path, PathBuf};
use wtm_model::{
    DriveLetter, DriveMap, DrivePolicy, DrivePolicyPref, Hive, InstalledRuntime, PrefixOp, RegOp,
    UnixPath,
};

/// The letter of the runtime's data drive in a Scoped prefix (`y:`; [`runtime_data`]). It is
/// past the letters the plan hands out (`d:`, `i:`, and the Steam prefix's `s:`, `t:`, …).
pub const RUNTIME_DATA_LETTER: char = 'y';

/// The Steam prefix's library letters, in the order folders get them (§9.6: `s:` → the default
/// folder, then `t:`, …): `s`–`x`, then `e`–`r` without `i`. 19 folders.
pub const LIBRARY_LETTERS: [char; 19] = [
    's', 't', 'u', 'v', 'w', 'x', 'e', 'f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r',
];

/// Where a reserved letter's `<x>::` points: a path that can never exist, because `/dev/null`
/// is not a directory. Wine's mountmgr treats a dangling `<x>::` as a letter in use, and a
/// letter with no `<x>:` is no drive for Wine (see the module docs).
pub const RESERVED_TARGET: &str = "/dev/null/wintomac-reserved";

/// The key (HKLM, `system.reg`) where Wine's mountmgr records the type of each letter it
/// assigns.
pub const TYPES_KEY: &str = "Software\\Wine\\Drives";

/// One letter per library folder, in order (see the module docs).
pub fn library_letters(folders: &[UnixPath]) -> Result<Vec<DriveMap>, PrefixError> {
    if folders.len() > LIBRARY_LETTERS.len() {
        return Err(PrefixError::InvalidInput(format!(
            "{} Steam library folders; a prefix has letters for {}",
            folders.len(),
            LIBRARY_LETTERS.len()
        )));
    }
    folders
        .iter()
        .zip(LIBRARY_LETTERS)
        .map(|(f, l)| {
            Ok(DriveMap {
                letter: DriveLetter::new(l)
                    .map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
                target: f.clone(),
            })
        })
        .collect()
}

/// Refuses library folder letters the Steam prefix cannot hand out (M4 contracts B3, C6): each
/// must be one of [`LIBRARY_LETTERS`] (never `c:`, `d:`, `i:`, `y:` or `z:`, which this module
/// keeps for other uses), no two folders may share one, and there are at most 19. The folders
/// come from `steam/libraries.toml`, which the user can edit.
pub fn check_library_letters(maps: &[DriveMap]) -> Result<(), PrefixError> {
    if maps.len() > LIBRARY_LETTERS.len() {
        return Err(PrefixError::InvalidInput(format!(
            "{} Steam library folders; a prefix has letters for {}",
            maps.len(),
            LIBRARY_LETTERS.len()
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for m in maps {
        let l = m.letter.as_char();
        if !LIBRARY_LETTERS.contains(&l) {
            return Err(PrefixError::InvalidInput(format!(
                "the library folder {} is on {l}:, which is not a library letter (s: to x:, then \
                 e: to r: without i:)",
                m.target
            )));
        }
        if !seen.insert(l) {
            return Err(PrefixError::InvalidInput(format!(
                "two library folders are on {l}:"
            )));
        }
    }
    Ok(())
}

/// The Steam prefix's drive policy (§9.6, §9.4): `Open` (`z:` → `/`; the library letters are
/// mapped beside it with [`ensure_letters`]), or Scoped with exactly the library letters and the
/// runtime's data drive.
pub fn steam_policy(
    pref: DrivePolicyPref,
    libraries: &[DriveMap],
    data: Option<&DriveMap>,
) -> DrivePolicy {
    match pref {
        DrivePolicyPref::Open => DrivePolicy::Open,
        DrivePolicyPref::Scoped => DrivePolicy::Scoped {
            map: libraries.iter().chain(data).cloned().collect(),
        },
    }
}

/// Maps every letter of `maps` that is missing, points elsewhere or has a raw device link (which
/// Wine's mountmgr would hand to that device's volume); how many changed.
pub fn ensure_letters(pfx: &Path, maps: &[DriveMap]) -> Result<usize, PrefixError> {
    let mut changed = 0;
    for m in maps {
        if target(pfx, m.letter).as_deref() != Some(m.target.as_path())
            || exists(&device_link(pfx, m.letter))
        {
            set(pfx, m.letter, Some(m.target.as_path()))?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// `y:` → `rt`'s `share/wine` (its wine-mono and wine-gecko), when the runtime has one.
pub fn runtime_data(rt: &InstalledRuntime) -> Option<DriveMap> {
    let dir = rt
        .root
        .join(&rt.spec.layout.root)
        .as_path()
        .join("share")
        .join("wine");
    if !dir.is_dir() {
        return None;
    }
    Some(DriveMap {
        letter: DriveLetter::new(RUNTIME_DATA_LETTER).ok()?,
        target: UnixPath::new(dir).ok()?,
    })
}

fn device(pfx: &Path, letter: DriveLetter) -> PathBuf {
    pfx.join("dosdevices").join(letter.dosdevice())
}

/// `dosdevices/<letter>::`, the letter's raw device link (Wine's mountmgr writes them).
fn device_link(pfx: &Path, letter: DriveLetter) -> PathBuf {
    pfx.join("dosdevices")
        .join(format!("{}::", letter.as_char()))
}

fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// Whether `p` is a reservation (a link to [`RESERVED_TARGET`]).
fn is_reservation(p: &Path) -> bool {
    std::fs::read_link(p).is_ok_and(|t| t == Path::new(RESERVED_TARGET))
}

/// Removes the link `p`; whether there was one.
fn remove_link(p: &Path) -> Result<bool, PrefixError> {
    match std::fs::symlink_metadata(p) {
        Ok(_) => std::fs::remove_file(p)
            .map(|()| true)
            .map_err(|e| PrefixError::io("unlink", p, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(PrefixError::io("stat", p, e)),
    }
}

/// `x:` → (`x`, false), `x::` → (`x`, true); anything else (`com1`) is no letter.
fn parse_entry(name: &str) -> Option<(DriveLetter, bool)> {
    let mut chars = name.chars();
    let c = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str();
    let device = match rest {
        ":" => false,
        "::" => true,
        _ => return None,
    };
    Some((DriveLetter::new(c).ok()?, device))
}

/// The target of a drive letter, if it is mapped.
pub fn target(pfx: &Path, letter: DriveLetter) -> Option<PathBuf> {
    std::fs::read_link(device(pfx, letter)).ok()
}

/// The letters `pfx` maps (`<x>:` links, never the `<x>::` device links) with their targets,
/// sorted.
pub fn mapped(pfx: &Path) -> Vec<(DriveLetter, PathBuf)> {
    let mut v: Vec<(DriveLetter, PathBuf)> = std::fs::read_dir(pfx.join("dosdevices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let (letter, false) = parse_entry(e.file_name().to_str()?)? else {
                return None;
            };
            Some((letter, std::fs::read_link(e.path()).ok()?))
        })
        .collect();
    v.sort_by_key(|(l, _)| l.as_char());
    v
}

/// Maps `letter` to `to`, or removes it (`None`). A mapped letter keeps no `<x>::` (Wine's
/// mountmgr would hand the letter to that device's volume); a removed one keeps only a
/// reservation.
pub fn set(pfx: &Path, letter: DriveLetter, to: Option<&Path>) -> Result<(), PrefixError> {
    if letter == DriveLetter::C {
        return Err(PrefixError::InvalidInput(
            "c: belongs to Wine and is never remapped".into(),
        ));
    }
    if let Some(to) = to {
        return map_letter(pfx, letter, to).map(|_| ());
    }
    let dev = device_link(pfx, letter);
    set_link(pfx, letter, None)?;
    if !is_reservation(&dev) {
        remove_link(&dev)?;
    }
    Ok(())
}

/// What a letter's `<x>::` was before [`map_letter`] removed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceLink {
    None,
    /// A reservation ([`RESERVED_TARGET`]).
    Reservation,
    /// A raw device link (Wine's mountmgr made it).
    Device,
}

/// Maps `letter` → `to` with no `<x>::`, and never leaves the letter with neither link, which
/// Wine's mountmgr would take as free (a volume mounted in that instant would get it). With
/// `<x>:` there, the device link goes first and `<x>:` is then swapped in by a rename. With no
/// `<x>:` (a letter newly mapped over its reservation), `<x>:` is made first and the device link
/// goes after; in between only the volume a real device link names could claim the letter, and
/// the next hold takes it back. Returns what the device link was.
fn map_letter(pfx: &Path, letter: DriveLetter, to: &Path) -> Result<DeviceLink, PrefixError> {
    let dev = device_link(pfx, letter);
    let was = match std::fs::symlink_metadata(&dev) {
        Ok(_) if is_reservation(&dev) => DeviceLink::Reservation,
        Ok(_) => DeviceLink::Device,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DeviceLink::None,
        Err(e) => return Err(PrefixError::io("stat", &dev, e)),
    };
    if exists(&device(pfx, letter)) {
        remove_link(&dev)?;
        set_link(pfx, letter, Some(to))?;
    } else {
        set_link(pfx, letter, Some(to))?;
        remove_link(&dev)?;
    }
    Ok(was)
}

/// `dosdevices/<letter>:` → `to` (swapped in with a rename, so the letter is never missing in
/// between), or gone.
fn set_link(pfx: &Path, letter: DriveLetter, to: Option<&Path>) -> Result<(), PrefixError> {
    let p = device(pfx, letter);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| PrefixError::io("mkdir", dir, e))?;
    }
    match (std::fs::read_link(&p).ok(), to) {
        (Some(cur), Some(to)) if cur == to => return Ok(()),
        (None, None) if !exists(&p) => return Ok(()),
        _ => {}
    }
    let Some(to) = to else {
        return remove_link(&p).map(|_| ());
    };
    let tmp = p.with_file_name(format!(".{}.wintomac", letter.dosdevice()));
    remove_link(&tmp)?;
    std::os::unix::fs::symlink(to, &tmp).map_err(|e| PrefixError::io("symlink", &tmp, e))?;
    std::fs::rename(&tmp, &p).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        PrefixError::io("rename", &p, e)
    })
}

/// Applies a whole policy: its letters are mapped and, in a Scoped prefix, `z:` goes. Other
/// letters stay; [`normalise`] is the strict form.
pub fn apply(pfx: &Path, policy: &DrivePolicy) -> Result<(), PrefixError> {
    match policy {
        DrivePolicy::Open => set(pfx, DriveLetter::Z, Some(Path::new("/"))),
        DrivePolicy::Scoped { map } => {
            if map.iter().any(|m| m.letter == DriveLetter::Z) {
                return Err(PrefixError::InvalidInput(
                    "a Scoped prefix has no z: drive".into(),
                ));
            }
            set(pfx, DriveLetter::Z, None)?;
            for m in map {
                set(pfx, m.letter, Some(m.target.as_path()))?;
            }
            Ok(())
        }
    }
}

/// [`normalise`] with the policy as the whole layout and no applied ops: a Scoped prefix keeps
/// exactly `c:` and the policy's letters, has no raw device links and reserves the rest; an
/// `Open` one gets `z:` (with no `z::`), keeps its other letters and gives up its reservations.
/// R20's IT case takes this step; the client host's `align_drives` holds the same layout with
/// the Steam prefix's applied ops (it has no drive ops).
pub fn apply_exact(pfx: &Path, policy: &DrivePolicy) -> Result<(), PrefixError> {
    normalise(pfx, &Layout::in_use(policy, &[])?).map(|_| ())
}

/// How strictly [`normalise`] holds a prefix to its letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strictness {
    /// Wintomac's letters are asserted and the others stay: an `Open` prefix in use, where `z:`
    /// reaches every volume anyway and the Steam prefix's library letters sit beside `z:`. Its
    /// reservations go (a prefix that was Scoped), so volumes get letters as Wine gives them.
    Assert,
    /// Exactly `c:` and wintomac's letters, and no raw device links: a template and a fresh
    /// `Open` clone.
    Exact,
    /// [`Strictness::Exact`], and every other letter `d:`–`z:` reserved: a Scoped prefix.
    Reserved,
}

/// The letters wintomac maps in a prefix besides `c:`, and how strictly it holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub letters: Vec<DriveMap>,
    pub strictness: Strictness,
}

impl Layout {
    /// A template, or a prefix just cloned from one (create, reset): exactly its policy's letters
    /// (`Open`: `z:` → `/`), whatever the template held.
    pub fn fresh(policy: &DrivePolicy) -> Result<Layout, PrefixError> {
        let mut l = Layout::in_use(policy, &[])?;
        if l.strictness == Strictness::Assert {
            l.strictness = Strictness::Exact;
        }
        Ok(l)
    }

    /// A prefix in use: its policy's letters with its applied `PrefixOp::Drive`s on top (the
    /// planner maps `d:` that way, §9.4). Scoped is [`Strictness::Reserved`], `Open`
    /// [`Strictness::Assert`].
    pub fn in_use(policy: &DrivePolicy, applied: &[PrefixOp]) -> Result<Layout, PrefixError> {
        let (mut letters, strictness) = match policy {
            DrivePolicy::Open => (
                vec![DriveMap {
                    letter: DriveLetter::Z,
                    target: UnixPath::new("/")
                        .map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
                }],
                Strictness::Assert,
            ),
            DrivePolicy::Scoped { map } => {
                if map.iter().any(|m| m.letter == DriveLetter::Z) {
                    return Err(PrefixError::InvalidInput(
                        "a Scoped prefix has no z: drive".into(),
                    ));
                }
                (map.clone(), Strictness::Reserved)
            }
        };
        for op in applied {
            let PrefixOp::Drive { letter, target } = op else {
                continue;
            };
            letters.retain(|m| m.letter != *letter);
            if let Some(t) = target {
                letters.push(DriveMap {
                    letter: *letter,
                    target: t.clone(),
                });
            }
        }
        if letters.iter().any(|m| m.letter == DriveLetter::C) {
            return Err(PrefixError::InvalidInput(
                "c: belongs to Wine and is never remapped".into(),
            ));
        }
        Ok(Layout {
            letters,
            strictness,
        })
    }

    fn owns(&self, letter: DriveLetter) -> bool {
        self.letters.iter().any(|m| m.letter == letter)
    }
}

/// What [`normalise`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Normalised {
    /// Wintomac's letters that were missing or pointed elsewhere, with what they pointed at.
    pub mapped: Vec<(DriveLetter, Option<PathBuf>)>,
    /// Letters that were not wintomac's, with what they pointed at (a host volume Wine's
    /// mountmgr added, or the `z:` of a template's clone).
    pub removed: Vec<(DriveLetter, Option<PathBuf>)>,
    /// Raw device links (`<x>::`, mountmgr's) removed, by letter.
    pub devices: Vec<DriveLetter>,
    /// Letters newly reserved.
    pub reserved: usize,
    /// Reservations removed: of letters wintomac now maps, or every one in a prefix that is no
    /// longer Scoped.
    pub released: usize,
}

impl Normalised {
    /// Nothing changed.
    pub fn is_noop(&self) -> bool {
        self.mapped.is_empty()
            && self.removed.is_empty()
            && self.devices.is_empty()
            && self.reserved == 0
            && self.released == 0
    }

    /// Whether Wine's mountmgr had been at the prefix: a device link, or a letter that was not
    /// wintomac's.
    pub fn found_volumes(&self) -> bool {
        !self.devices.is_empty() || !self.removed.is_empty()
    }

    /// One line for a diagnostic (`re-mapped d: (was /Volumes/X); removed e: (/Volumes/X);
    /// device links d:: e::`).
    pub fn summary(&self) -> String {
        let show = |v: &[(DriveLetter, Option<PathBuf>)], was: &str| {
            v.iter()
                .map(|(l, t)| match t {
                    Some(t) => format!("{}: ({was}{})", l.as_char(), t.display()),
                    None => format!("{}:", l.as_char()),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut parts = Vec::new();
        if !self.mapped.is_empty() {
            parts.push(format!("re-mapped {}", show(&self.mapped, "was ")));
        }
        if !self.removed.is_empty() {
            parts.push(format!("removed {}", show(&self.removed, "")));
        }
        if !self.devices.is_empty() {
            let d: Vec<String> = self
                .devices
                .iter()
                .map(|l| format!("{}::", l.as_char()))
                .collect();
            parts.push(format!("device links {}", d.join(" ")));
        }
        if self.reserved > 0 {
            parts.push(format!("{} letters reserved", self.reserved));
        }
        if self.released > 0 {
            parts.push(format!("{} reservations released", self.released));
        }
        parts.join("; ")
    }
}

/// Holds the letters of `pfx` to `layout` (see the module docs): each of its letters is mapped
/// and has no `<x>::` ([`map_letter`]); under [`Strictness::Assert`] the other letters and
/// device links stay and every reservation goes; under [`Strictness::Exact`] every other `<x>:`
/// but `c:` and every `<x>::` goes; under [`Strictness::Reserved`] every letter `d:`–`z:` it does
/// not own keeps (or gets) a reservation and nothing else. Other entries (`com1`) stay. Only
/// links change, so this is safe while a server runs (Wine resolves a drive through its link at
/// each open).
pub fn normalise(pfx: &Path, layout: &Layout) -> Result<Normalised, PrefixError> {
    let dir = pfx.join("dosdevices");
    std::fs::create_dir_all(&dir).map_err(|e| PrefixError::io("mkdir", &dir, e))?;
    let mut n = Normalised::default();
    for m in &layout.letters {
        let before = target(pfx, m.letter);
        match map_letter(pfx, m.letter, m.target.as_path())? {
            DeviceLink::Device => n.devices.push(m.letter),
            DeviceLink::Reservation => n.released += 1,
            DeviceLink::None => {}
        }
        if before.as_deref() != Some(m.target.as_path()) {
            n.mapped.push((m.letter, before));
        }
    }
    let entries = std::fs::read_dir(&dir).map_err(|e| PrefixError::io("read", &dir, e))?;
    let mut entries: Vec<(DriveLetter, bool, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let (letter, device) = parse_entry(e.file_name().to_str()?)?;
            Some((letter, device, e.path()))
        })
        .collect();
    entries.sort_by_key(|(l, device, _)| (l.as_char(), *device));
    for (letter, device, path) in entries {
        if device {
            let reservation = is_reservation(&path);
            let keep = match layout.strictness {
                // An `Open` prefix keeps mountmgr's device links (its volumes' letters stay).
                Strictness::Assert => !reservation,
                Strictness::Exact => false,
                Strictness::Reserved => {
                    letter != DriveLetter::C && !layout.owns(letter) && reservation
                }
            };
            if !keep && remove_link(&path)? {
                if reservation {
                    n.released += 1;
                } else {
                    n.devices.push(letter);
                }
            }
        } else if layout.strictness != Strictness::Assert
            && letter != DriveLetter::C
            && !layout.owns(letter)
        {
            let before = std::fs::read_link(&path).ok();
            if remove_link(&path)? {
                n.removed.push((letter, before));
            }
        }
    }
    if layout.strictness == Strictness::Reserved {
        for c in 'd'..='z' {
            let letter =
                DriveLetter::new(c).map_err(|e| PrefixError::InvalidInput(e.to_string()))?;
            if layout.owns(letter) {
                continue;
            }
            let p = device_link(pfx, letter);
            if !exists(&p) {
                match std::os::unix::fs::symlink(RESERVED_TARGET, &p) {
                    Ok(()) => n.reserved += 1,
                    // mountmgr took the letter in between (a volume mounted this instant): the
                    // next hold removes it.
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(PrefixError::io("symlink", &p, e)),
                }
            }
        }
    }
    Ok(n)
}

/// Deletes the letter types Wine's mountmgr recorded ([`TYPES_KEY`]) from `pfx`'s `system.reg`,
/// offline. Under [`Strictness::Exact`] and [`Strictness::Reserved`] every letter's value but
/// `c:`'s goes, under [`Strictness::Assert`] those of `layout`'s letters; a value that a
/// registry op in `applied` sets stays (a recipe's or the user's config's way to give a letter
/// a type). Returns the value names deleted. The hive is first only read line by line for the
/// key's value names ([`type_value_names`]); it is parsed and written only when one of them is
/// to go. `ServerRunning` while a server serves the prefix (the server would write its own copy
/// back when it ends).
pub fn scrub_types(
    pfx: &Path,
    layout: &Layout,
    applied: &[PrefixOp],
    now: u64,
) -> Result<Vec<String>, PrefixError> {
    let path = hive::hive_path(pfx, Hive::System);
    let names = match type_value_names(&path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(PrefixError::io("read", &path, e)),
    };
    let names: Vec<String> = names
        .into_iter()
        .filter(|name| scrubs(layout, applied, name))
        .collect();
    if names.is_empty() {
        return Ok(names);
    }
    if crate::server::server_running(pfx) {
        return Err(PrefixError::ServerRunning(pfx.display().to_string()));
    }
    let ops: Vec<RegOp> = names
        .iter()
        .map(|n| RegOp {
            hive: Hive::System,
            key: TYPES_KEY.into(),
            value: n.clone(),
            data: None,
        })
        .collect();
    match hive::edit_offline(pfx, &ops, now) {
        Ok(()) => Ok(names),
        Err(HiveError::ServerRunning { file }) => Err(PrefixError::ServerRunning(file)),
        Err(e) => Err(e.into()),
    }
}

/// Whether [`scrub_types`] deletes the [`TYPES_KEY`] value `name` (see there).
fn scrubs(layout: &Layout, applied: &[PrefixOp], name: &str) -> bool {
    let Some((letter, false)) = parse_entry(name) else {
        return false;
    };
    let kept = applied.iter().any(|op| {
        matches!(op, PrefixOp::Registry(r)
            if r.hive == Hive::System
                && r.key.eq_ignore_ascii_case(TYPES_KEY)
                && r.value.eq_ignore_ascii_case(name))
    });
    letter != DriveLetter::C
        && (layout.strictness != Strictness::Assert || layout.owns(letter))
        && !kept
}

/// The value names under `[Software\\Wine\\Drives]` in the hive file `path` (a cheap
/// streaming scan, so a launch never parses or holds the whole `system.reg` for this): `"x:"`
/// lines of that key, whatever the case of its header. A name with an escaped quote is cut at
/// it, which no drive letter's name has.
fn type_value_names(path: &Path) -> std::io::Result<Vec<String>> {
    use std::io::BufRead as _;
    const HEADER: &[u8] = b"[software\\\\wine\\\\drives]";
    let mut r = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut line = Vec::new();
    let mut inside = false;
    let mut names = Vec::new();
    loop {
        line.clear();
        if r.read_until(b'\n', &mut line)? == 0 {
            return Ok(names);
        }
        match line.first() {
            Some(b'[') => {
                inside =
                    line.len() >= HEADER.len() && line[..HEADER.len()].eq_ignore_ascii_case(HEADER);
            }
            Some(b'"') if inside => {
                let name = line[1..]
                    .iter()
                    .position(|b| *b == b'"')
                    .and_then(|end| std::str::from_utf8(&line[1..=end]).ok());
                if let Some(name) = name {
                    names.push(name.to_owned());
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive::OfflineHive;
    use wtm_model::{DriveMap, RegData, UnixPath};

    fn names(pfx: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn link(pfx: &Path, name: &str, to: &str) {
        let dev = pfx.join("dosdevices");
        std::fs::create_dir_all(&dev).unwrap();
        std::os::unix::fs::symlink(to, dev.join(name)).unwrap();
    }

    fn map(letter: char, target: &Path) -> DriveMap {
        DriveMap {
            letter: DriveLetter::new(letter).unwrap(),
            target: UnixPath::new(target).unwrap(),
        }
    }

    /// The letters `d:`–`z:` but `owned`, as `<x>::` names.
    fn reservations(owned: &str) -> Vec<String> {
        ('d'..='z')
            .filter(|c| !owned.contains(*c))
            .map(|c| format!("{c}::"))
            .collect()
    }

    fn assert_reserved(pfx: &Path, owned: &str) {
        for name in reservations(owned) {
            let p = pfx.join("dosdevices").join(&name);
            assert_eq!(
                std::fs::read_link(&p).unwrap(),
                Path::new(RESERVED_TARGET),
                "{name}"
            );
        }
        for c in owned.chars() {
            assert!(!exists(&pfx.join(format!("dosdevices/{c}::"))), "{c}::");
        }
    }

    /// What Wine's mountmgr leaves in a template built while a disk image is mounted (the M3
    /// sitting's `tmpl-67e29fb3-r3`): `d:` and `d::` → the volume, and its type.
    fn poisoned(pfx: &Path, volume: &Path) {
        link(pfx, "c:", "../drive_c");
        link(pfx, "z:", "/");
        link(pfx, "d:", volume.to_str().unwrap());
        link(pfx, "d::", "/dev/rdisk4s1");
        std::fs::write(
            pfx.join("system.reg"),
            "WINE REGISTRY Version 2\n;; All keys relative to \\\\Machine\n\n#arch=win64\n\n\
             [Software\\\\Wine] 1794162390\n#time=1dc50c1\n\"Version\"=\"win10\"\n\n\
             [Software\\\\Wine\\\\Drives] 1794162395\n#time=1dc50c2\n\"c:\"=\"hd\"\n\
             \"d:\"=\"floppy\"\n\"e:\"=\"cdrom\"\n\n\
             [Software\\\\Wine\\\\Ports] 1794162395\n",
        )
        .unwrap();
    }

    fn types(pfx: &Path) -> Vec<String> {
        OfflineHive::load(&pfx.join("system.reg"))
            .unwrap()
            .value_names(TYPES_KEY)
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// R20's step (the IT's; the client host's `align_drives` holds the same layout): whatever
    /// else the user's prefix mapped goes, and so do the raw device links; `c:` and `com1` stay
    /// and the free letters are reserved. An `Open` policy removes nothing of the user's but
    /// its reservations.
    #[test]
    fn apply_exact_leaves_only_the_policys_letters() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        link(&pfx, "c:", "../drive_c");
        link(&pfx, "z:", "/");
        link(&pfx, "q:", "/stray");
        link(&pfx, "i:", "/installer");
        link(&pfx, "com1", "/dev/null");
        link(&pfx, "d::", "/dev/null");
        apply_exact(&pfx, &DrivePolicy::Open).unwrap();
        assert_eq!(
            target(&pfx, DriveLetter::new('q').unwrap()),
            Some("/stray".into())
        );
        assert!(exists(&pfx.join("dosdevices/d::")), "Open keeps d::");
        let library = d.path().join("library");
        let policy = DrivePolicy::Scoped {
            map: vec![map('s', &library)],
        };
        apply_exact(&pfx, &policy).unwrap();
        let letters: Vec<char> = mapped(&pfx).iter().map(|(l, _)| l.as_char()).collect();
        assert_eq!(letters, ['c', 's']);
        assert!(names(&pfx).contains(&"com1".to_owned()));
        assert_reserved(&pfx, "s");
        assert_eq!(target(&pfx, DriveLetter::S), Some(library));
        let before = names(&pfx);
        apply_exact(&pfx, &policy).unwrap();
        assert_eq!(names(&pfx), before);
        apply_exact(&pfx, &DrivePolicy::Open).unwrap();
        assert_eq!(names(&pfx), ["c:", "com1", "s:", "z:"]);
    }

    #[test]
    fn scoped_removes_z_and_maps_d() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        link(&pfx, "c:", "../drive_c");
        link(&pfx, "z:", "/");
        let game = d.path().join("Game Dir");
        let policy = DrivePolicy::Scoped {
            map: vec![map('d', &game)],
        };
        apply(&pfx, &policy).unwrap();
        assert!(target(&pfx, DriveLetter::Z).is_none());
        assert_eq!(target(&pfx, DriveLetter::D), Some(game.clone()));
        assert_eq!(
            target(&pfx, DriveLetter::C),
            Some(PathBuf::from("../drive_c"))
        );
        apply(&pfx, &policy).unwrap();
        apply(&pfx, &DrivePolicy::Open).unwrap();
        assert_eq!(target(&pfx, DriveLetter::Z), Some(PathBuf::from("/")));
        set(&pfx, DriveLetter::D, None).unwrap();
        set(&pfx, DriveLetter::D, None).unwrap();
        assert!(target(&pfx, DriveLetter::D).is_none());
        assert!(set(&pfx, DriveLetter::C, None).is_err());
        let bad = DrivePolicy::Scoped {
            map: vec![map('z', Path::new("/"))],
        };
        assert!(apply(&pfx, &bad).is_err());
        assert!(Layout::in_use(&bad, &[]).is_err());
    }

    /// `set` never leaves a raw device link under a letter it maps, and an unmapped letter keeps
    /// only a reservation; `ensure_letters` re-maps a letter whose link is right but which has a
    /// device link.
    #[test]
    fn set_and_ensure_drop_the_device_links_of_mapped_letters() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        let game = d.path().join("game");
        link(&pfx, "c:", "../drive_c");
        link(&pfx, "d:", game.to_str().unwrap());
        link(&pfx, "d::", "/dev/rdisk4s1");
        set(&pfx, DriveLetter::D, Some(&game)).unwrap();
        assert!(!exists(&pfx.join("dosdevices/d::")));
        link(&pfx, "e::", RESERVED_TARGET);
        set(&pfx, DriveLetter::new('e').unwrap(), None).unwrap();
        assert!(is_reservation(&pfx.join("dosdevices/e::")));
        link(&pfx, "f::", "/dev/rdisk5s1");
        set(&pfx, DriveLetter::new('f').unwrap(), None).unwrap();
        assert!(!exists(&pfx.join("dosdevices/f::")));
        set(&pfx, DriveLetter::new('e').unwrap(), Some(&game)).unwrap();
        assert!(!exists(&pfx.join("dosdevices/e::")));

        let lib = d.path().join("library");
        let maps = [map('s', &lib)];
        assert_eq!(ensure_letters(&pfx, &maps).unwrap(), 1);
        assert_eq!(ensure_letters(&pfx, &maps).unwrap(), 0);
        link(&pfx, "s::", "/dev/rdisk4s1");
        assert_eq!(ensure_letters(&pfx, &maps).unwrap(), 1);
        assert!(!exists(&pfx.join("dosdevices/s::")));
        assert_eq!(target(&pfx, DriveLetter::S), Some(lib));
    }

    /// Wine's mountmgr may look at `dosdevices` at any instant while a server runs: a letter
    /// [`map_letter`] maps never has neither link, over its reservation (`<x>:` is made first)
    /// or over a device link with `<x>:` there (the device link goes first, then the rename).
    /// A watcher looks at `<x>::` and then `<x>:` during each call, as mountmgr's `add_drive`
    /// would; it can never see a free letter here, while the other order shows one.
    #[test]
    fn a_letter_being_mapped_never_looks_free() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        let game = d.path().join("game");
        link(&pfx, "c:", "../drive_c");
        let e = DriveLetter::new('e').unwrap();
        let (drive, dev) = (device(&pfx, e), device_link(&pfx, e));
        // Odd while a call runs.
        let call = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (call, stop, drive, dev) = (call.clone(), stop.clone(), drive.clone(), dev.clone());
            std::thread::spawn(move || {
                let mut free = 0u32;
                while !stop.load(Ordering::SeqCst) {
                    let before = call.load(Ordering::SeqCst);
                    if before % 2 == 0 {
                        std::hint::spin_loop();
                        continue;
                    }
                    let seen = !exists(&dev) && !exists(&drive);
                    if seen && call.load(Ordering::SeqCst) == before {
                        free += 1;
                    }
                }
                free
            })
        };
        for round in 0..400 {
            let _ = std::fs::remove_file(&drive);
            let _ = std::fs::remove_file(&dev);
            if round % 2 == 0 {
                std::os::unix::fs::symlink(RESERVED_TARGET, &dev).unwrap();
            } else {
                std::os::unix::fs::symlink("/Volumes/Bambu", &drive).unwrap();
                std::os::unix::fs::symlink("/dev/rdisk4s1", &dev).unwrap();
            }
            call.fetch_add(1, Ordering::SeqCst);
            map_letter(&pfx, e, &game).unwrap();
            call.fetch_add(1, Ordering::SeqCst);
        }
        stop.store(true, Ordering::SeqCst);
        assert_eq!(watcher.join().unwrap(), 0, "e: looked free during a call");
        assert_eq!(target(&pfx, e), Some(game));
        assert!(!exists(&dev));
    }

    /// A letter mapped over its reservation gives the reservation up (not a device link, so no
    /// volume was found); its `<x>:` is made before the reservation goes ([`map_letter`]), and
    /// with `<x>:` there a real device link goes first.
    #[test]
    fn a_letter_mapped_over_its_reservation_releases_it() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        let lib = d.path().join("library");
        link(&pfx, "c:", "../drive_c");
        let two = Layout::in_use(
            &DrivePolicy::Scoped {
                map: vec![map('s', &lib), map('y', &lib)],
            },
            &[],
        )
        .unwrap();
        normalise(&pfx, &two).unwrap();
        assert_reserved(&pfx, "sy");
        let three = Layout::in_use(
            &DrivePolicy::Scoped {
                map: vec![map('s', &lib), map('t', &lib), map('y', &lib)],
            },
            &[],
        )
        .unwrap();
        let n = normalise(&pfx, &three).unwrap();
        assert_eq!(n.released, 1);
        assert_eq!(n.mapped, [(DriveLetter::new('t').unwrap(), None)]);
        assert!(!n.found_volumes(), "{n:?}");
        assert!(
            n.summary().contains("1 reservations released"),
            "{}",
            n.summary()
        );
        assert_reserved(&pfx, "sty");
        let t = DriveLetter::new('t').unwrap();
        assert_eq!(
            map_letter(&pfx, t, &lib).unwrap(),
            DeviceLink::None,
            "already held"
        );
        link(&pfx, "t::", "/dev/rdisk4s1");
        assert_eq!(map_letter(&pfx, t, &lib).unwrap(), DeviceLink::Device);
        assert!(!exists(&pfx.join("dosdevices/t::")));
        assert_eq!(target(&pfx, t), Some(lib));
    }

    /// The M3 sitting's failure (Red Eclipse 2, exit 53): a clone of a template that Wine's
    /// mountmgr gave `d:`/`d::` → a mounted disk image. A fresh Scoped layout maps exactly `c:`
    /// and `d:` → the game, drops `z:` and `d::`, reserves `e:`–`z:` and the types go; a fresh
    /// `Open` one (the template itself, the Steam prefix) is exactly `c:` and `z:`.
    #[test]
    fn a_fresh_clone_of_a_poisoned_template_is_exactly_its_policy() {
        let d = tempfile::tempdir().unwrap();
        let volume = d.path().join("Volumes/Bambu Connect");
        let game = d.path().join("SteamLibrary/steamapps/common/Red Eclipse");
        let pfx = d.path().join("pfx");
        poisoned(&pfx, &volume);
        let layout = Layout::fresh(&DrivePolicy::Scoped {
            map: vec![map('d', &game)],
        })
        .unwrap();
        assert_eq!(layout.strictness, Strictness::Reserved);
        let n = normalise(&pfx, &layout).unwrap();
        assert_eq!(n.mapped, [(DriveLetter::D, Some(volume.clone()))]);
        assert_eq!(n.removed, [(DriveLetter::Z, Some(PathBuf::from("/")))]);
        assert_eq!(n.devices, [DriveLetter::D]);
        assert_eq!(n.reserved, 22);
        assert!(n.found_volumes());
        assert!(n.summary().contains("device links d::"), "{}", n.summary());
        assert_eq!(
            mapped(&pfx),
            [
                (DriveLetter::C, PathBuf::from("../drive_c")),
                (DriveLetter::D, game.clone())
            ]
        );
        assert_reserved(&pfx, "d");
        assert!(normalise(&pfx, &layout).unwrap().is_noop());

        assert_eq!(scrub_types(&pfx, &layout, &[], 1).unwrap(), ["d:", "e:"]);
        assert_eq!(types(&pfx), ["c:"], "c: is Wine's");
        let h = OfflineHive::load(&pfx.join("system.reg")).unwrap();
        assert!(h.has_key("Software\\Wine\\Ports"));
        assert_eq!(
            h.get("Software\\Wine", "Version"),
            Some(RegData::Sz("win10".into()))
        );
        assert!(scrub_types(&pfx, &layout, &[], 2).unwrap().is_empty());

        let t = d.path().join("tmpl");
        poisoned(&t, &volume);
        link(&t, "e:", volume.to_str().unwrap());
        link(&t, "e::", RESERVED_TARGET);
        let open = Layout::fresh(&DrivePolicy::Open).unwrap();
        assert_eq!(open.strictness, Strictness::Exact);
        normalise(&t, &open).unwrap();
        assert_eq!(names(&t), ["c:", "z:"]);
        assert_eq!(scrub_types(&t, &open, &[], 1).unwrap(), ["d:", "e:"]);
    }

    /// A Scoped prefix in use (`s-exe-67e29fb3` in the sitting): `d:` is the game, and the
    /// volume came in as `e:`/`e::` at a server start. Its letters are the policy's plus the
    /// applied drive ops (the planner's `d:`); the volume goes, a recipe's own type stays.
    #[test]
    fn a_scoped_prefix_in_use_loses_the_volume_and_keeps_its_ops_letters() {
        let d = tempfile::tempdir().unwrap();
        let volume = d.path().join("Volumes/Bambu Connect");
        let game = d.path().join("Fallout Shelter");
        let cd = d.path().join("cd");
        let data = d.path().join("rt/share/wine");
        let pfx = d.path().join("pfx");
        poisoned(&pfx, &volume);
        std::fs::remove_file(pfx.join("dosdevices/z:")).unwrap();
        std::fs::remove_file(pfx.join("dosdevices/d::")).unwrap();
        set(&pfx, DriveLetter::D, Some(&game)).unwrap();
        link(&pfx, "e:", volume.to_str().unwrap());
        link(&pfx, "e::", "/dev/rdisk4s1");
        link(&pfx, "y:", data.to_str().unwrap());
        link(&pfx, "q:", cd.to_str().unwrap());
        let policy = DrivePolicy::Scoped {
            map: vec![map('y', &data)],
        };
        let applied = [
            PrefixOp::Drive {
                letter: DriveLetter::D,
                target: Some(UnixPath::new(&game).unwrap()),
            },
            PrefixOp::Drive {
                letter: DriveLetter::new('q').unwrap(),
                target: Some(UnixPath::new(&cd).unwrap()),
            },
            PrefixOp::Registry(RegOp {
                hive: Hive::System,
                key: "software\\wine\\drives".into(),
                value: "Q:".into(),
                data: Some(RegData::Sz("cdrom".into())),
            }),
        ];
        let layout = Layout::in_use(&policy, &applied).unwrap();
        let n = normalise(&pfx, &layout).unwrap();
        assert!(n.mapped.is_empty(), "{n:?}");
        assert_eq!(
            n.removed,
            [(DriveLetter::new('e').unwrap(), Some(volume.clone()))]
        );
        assert_eq!(n.devices, [DriveLetter::new('e').unwrap()]);
        let letters: Vec<char> = mapped(&pfx).iter().map(|(l, _)| l.as_char()).collect();
        assert_eq!(letters, ['c', 'd', 'q', 'y']);
        assert_reserved(&pfx, "dqy");
        std::fs::write(
            pfx.join("system.reg"),
            "WINE REGISTRY Version 2\n\n[Software\\\\Wine\\\\Drives] 1\n\"d:\"=\"floppy\"\n\
             \"e:\"=\"floppy\"\n\"q:\"=\"cdrom\"\n",
        )
        .unwrap();
        assert_eq!(
            scrub_types(&pfx, &layout, &applied, 2).unwrap(),
            ["d:", "e:"]
        );
        assert_eq!(types(&pfx), ["q:"]);
    }

    /// An `Open` prefix in use (the Steam prefix) keeps the letters it does not own, the volume's
    /// included (`z:` reaches it anyway); only its own letters lose device links and types.
    #[test]
    fn an_open_prefix_in_use_keeps_what_is_not_its_own() {
        let d = tempfile::tempdir().unwrap();
        let volume = d.path().join("Volumes/Bambu Connect");
        let lib = d.path().join("library");
        let pfx = d.path().join("pfx");
        poisoned(&pfx, &volume);
        link(&pfx, "s:", lib.to_str().unwrap());
        link(&pfx, "z::", "/dev/rdisk9");
        let layout = Layout::in_use(&DrivePolicy::Open, &[]).unwrap();
        assert_eq!(layout.strictness, Strictness::Assert);
        let n = normalise(&pfx, &layout).unwrap();
        assert_eq!(n.devices, [DriveLetter::Z]);
        assert_eq!(names(&pfx), ["c:", "d:", "d::", "s:", "z:"]);
        assert!(scrub_types(&pfx, &layout, &[], 1).unwrap().is_empty());
        assert_eq!(types(&pfx), ["c:", "d:", "e:"]);

        // Its own letters' types go: `z:` and a letter an applied drive op maps (`s:`); the
        // volume's `d:` and a value a registry op sets stay.
        std::fs::write(
            pfx.join("system.reg"),
            "WINE REGISTRY Version 2\n\n[Software\\\\Wine\\\\Drives] 1\n\"c:\"=\"hd\"\n\
             \"d:\"=\"floppy\"\n\"s:\"=\"floppy\"\n\"t:\"=\"cdrom\"\n\"z:\"=\"floppy\"\n",
        )
        .unwrap();
        let t = DriveLetter::new('t').unwrap();
        let applied = [
            PrefixOp::Drive {
                letter: DriveLetter::S,
                target: Some(UnixPath::new(&lib).unwrap()),
            },
            PrefixOp::Drive {
                letter: t,
                target: Some(UnixPath::new(&lib).unwrap()),
            },
            PrefixOp::Registry(RegOp {
                hive: Hive::System,
                key: TYPES_KEY.into(),
                value: "t:".into(),
                data: Some(RegData::Sz("cdrom".into())),
            }),
        ];
        let layout = Layout::in_use(&DrivePolicy::Open, &applied).unwrap();
        assert_eq!(
            scrub_types(&pfx, &layout, &applied, 2).unwrap(),
            ["s:", "z:"]
        );
        assert_eq!(types(&pfx), ["c:", "d:", "t:"]);
    }

    /// A Scoped prefix that becomes `Open` (an `Open` plan, `runtime.drives = "open"`, or the
    /// Steam prefix's catalog flip back) gives up every reservation, so Wine's mountmgr gives a
    /// mounted volume a letter there as in a prefix made `Open`; while it was Scoped it gave none.
    #[test]
    fn a_prefix_that_was_scoped_gets_volume_letters_once_it_is_open() {
        use wtm_testkit::fakewine::{HostVolume, mount_volume};
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        let game = d.path().join("game");
        let image = HostVolume {
            device: "/dev/rdisk-fake4s1".into(),
            mount: d.path().join("Volumes/Bambu Connect"),
            force: None,
        };
        link(&pfx, "c:", "../drive_c");
        link(&pfx, "z:", "/");
        let scoped = DrivePolicy::Scoped {
            map: vec![map('d', &game)],
        };
        normalise(&pfx, &Layout::in_use(&scoped, &[]).unwrap()).unwrap();
        assert_reserved(&pfx, "d");
        assert_eq!(mount_volume(&pfx, &image), None, "the reservation holds");

        apply(&pfx, &DrivePolicy::Open).unwrap();
        let n = normalise(&pfx, &Layout::in_use(&DrivePolicy::Open, &[]).unwrap()).unwrap();
        assert_eq!(n.released, 21, "e: to y:; apply took z::");
        assert!(!n.found_volumes(), "{n:?}");
        assert_eq!(names(&pfx), ["c:", "d:", "z:"]);
        assert_eq!(mount_volume(&pfx, &image), Some('e'));
        assert_eq!(target(&pfx, DriveLetter::D), Some(game));
        // And the hold of an `Open` prefix in use keeps the volume's letter.
        let n = normalise(&pfx, &Layout::in_use(&DrivePolicy::Open, &[]).unwrap()).unwrap();
        assert!(n.is_noop(), "{n:?}");
        assert_eq!(names(&pfx), ["c:", "d:", "e:", "e::", "z:"]);
    }

    /// The scan reads the key's value names whatever the header's case, and only that key's.
    #[test]
    fn the_types_scan_sees_values_only() {
        let d = tempfile::tempdir().unwrap();
        let scan = |text: &str| {
            let p = d.path().join("system.reg");
            std::fs::write(&p, text).unwrap();
            type_value_names(&p).unwrap()
        };
        assert_eq!(
            scan("x\n[Software\\\\Wine\\\\Drives] 1\n#time=1\n\"d:\"=\"floppy\"\n@=\"x\"\n"),
            ["d:"]
        );
        assert_eq!(
            scan("[SOFTWARE\\\\WINE\\\\DRIVES] 1\r\n\"D:\"=\"floppy\"\r\n\"e:\"=\"cdrom\""),
            ["D:", "e:"]
        );
        assert!(
            scan("[Software\\\\Wine\\\\Drives] 1\n#time=1\n\n[A] 1\n\"d:\"=\"x\"\n").is_empty()
        );
        assert!(scan("[Software\\\\Wine\\\\DrivesX] 1\n\"d:\"=\"x\"\n").is_empty());
        assert!(scan("").is_empty());
        let layout = Layout::fresh(&DrivePolicy::Open).unwrap();
        let empty = d.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(scrub_types(&empty, &layout, &[], 1).unwrap().is_empty());
        // A hive with nothing to delete is never parsed: this one would not parse.
        let pfx = d.path().join("pfx");
        std::fs::create_dir_all(&pfx).unwrap();
        std::fs::write(
            pfx.join("system.reg"),
            "WINE REGISTRY Version 2\n\n[Software\\\\Wine\\\\Drives] 1\n\"c:\"=\"hd\"\nnot a value\n",
        )
        .unwrap();
        assert!(scrub_types(&pfx, &layout, &[], 1).unwrap().is_empty());
        std::fs::write(
            pfx.join("system.reg"),
            "WINE REGISTRY Version 2\n\n[Software\\\\Wine\\\\Drives] 1\n\"d:\"=\"floppy\"\nnot a value\n",
        )
        .unwrap();
        assert!(matches!(
            scrub_types(&pfx, &layout, &[], 1),
            Err(PrefixError::Hive(HiveError::Parse { .. }))
        ));
    }

    /// Library folders get `s:`, `t:`, … and never `y:` (the runtime's data) or `d:`/`i:`/`z:`;
    /// the Scoped Steam prefix is exactly `c:`, those letters and `y:` (R20).
    #[test]
    fn steam_library_letters_skip_the_reserved_ones() {
        let folders: Vec<UnixPath> = (0..LIBRARY_LETTERS.len())
            .map(|i| UnixPath::new(format!("/Volumes/Games{i}/SteamLibrary")).unwrap())
            .collect();
        let maps = library_letters(&folders).unwrap();
        let letters: String = maps.iter().map(|m| m.letter.as_char()).collect();
        assert_eq!(letters, "stuvwxefghjklmnopqr");
        for reserved in ['c', 'd', 'i', 'y', 'z', 'a', 'b'] {
            assert!(!letters.contains(reserved), "{reserved}");
        }
        assert_eq!(maps[0].target, folders[0]);
        let mut too_many = folders.clone();
        too_many.push(UnixPath::new("/x").unwrap());
        assert!(library_letters(&too_many).is_err());
        // `libraries.toml`'s letters (M4 contracts B3, C6): only these, once each, at most 19.
        check_library_letters(&maps).unwrap();
        for bad in ['c', 'd', 'i', 'y', 'z', 'a'] {
            let e = check_library_letters(&[map(bad, Path::new("/Volumes/Games"))]).unwrap_err();
            assert!(matches!(e, PrefixError::InvalidInput(_)), "{bad}: {e:?}");
        }
        let twice = [
            map('t', Path::new("/Volumes/A")),
            map('t', Path::new("/Volumes/B")),
        ];
        assert!(check_library_letters(&twice).is_err());
        let mut twenty = maps.clone();
        twenty.push(map('s', Path::new("/x")));
        assert!(check_library_letters(&twenty).is_err());

        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        link(&pfx, "c:", "../drive_c");
        link(&pfx, "z:", "/");
        let data = DriveMap {
            letter: DriveLetter::new('y').unwrap(),
            target: UnixPath::new("/rt/share/wine").unwrap(),
        };
        let two = &maps[..2];
        assert_eq!(
            steam_policy(DrivePolicyPref::Open, two, Some(&data)),
            DrivePolicy::Open
        );
        apply(&pfx, &DrivePolicy::Open).unwrap();
        assert_eq!(ensure_letters(&pfx, two).unwrap(), 2);
        assert_eq!(ensure_letters(&pfx, two).unwrap(), 0);
        assert_eq!(target(&pfx, DriveLetter::Z), Some(PathBuf::from("/")));
        assert_eq!(
            target(&pfx, DriveLetter::S),
            Some(PathBuf::from("/Volumes/Games0/SteamLibrary"))
        );
        let scoped = steam_policy(DrivePolicyPref::Scoped, two, Some(&data));
        apply(&pfx, &scoped).unwrap();
        assert_eq!(names(&pfx), ["c:", "s:", "t:", "y:"]);
        apply_exact(&pfx, &scoped).unwrap();
        let letters: Vec<char> = mapped(&pfx).iter().map(|(l, _)| l.as_char()).collect();
        assert_eq!(letters, ['c', 's', 't', 'y']);
        assert_reserved(&pfx, "sty");
    }

    /// `y:` names the runtime's `share/wine` (wine-mono, wine-gecko) only when the tree has one.
    #[test]
    fn runtime_data_is_the_runtimes_share_wine() {
        let d = tempfile::tempdir().unwrap();
        let rt = wtm_testkit::fixtures::sikarugir(d.path());
        assert_eq!(runtime_data(&rt), None, "no share/wine in the tree");
        let share = rt
            .root
            .join(&rt.spec.layout.root)
            .as_path()
            .join("share/wine");
        std::fs::create_dir_all(share.join("mono")).unwrap();
        let m = runtime_data(&rt).unwrap();
        assert_eq!(m.letter.as_char(), 'y');
        assert_eq!(m.target.as_path(), share);
        assert!(m.target.as_path().ends_with("wswine.bundle/share/wine"));
    }
}
