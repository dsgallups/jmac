//! Config files a linked DLL reads beside itself (`PrefixOp::Seed`, ARCHITECTURE §9.2).
//!
//! cnc-ddraw 7.1 reads `ddraw.ini` beside its own DLL (the prefix's `syswow64` for its 32-bit
//! link), never the game's folder, and a load that finds none writes its own default there
//! (`windowed=false`: exclusive fullscreen; contract-changes "M4: WP-4.4a" W1). So reconcile writes
//! the artifact's own copy with the catalog's keys set (`render`) before a launch that links it.
//!
//! **Whose file it is.** The product records what it writes: [`Record`], `pfx/`[`RECORD`], holds
//! per path the sha256 of the bytes it last wrote there. The record is beside the file it
//! describes, so a snapshot, a rollback, a reset and a probe clone carry or drop both together,
//! and it outlives the op: a seed that is dropped (the renderer changed) and comes back still knows
//! what the product wrote. The file is the product's to (re)write while it is:
//! - absent;
//! - byte-identical to what the product last wrote at that path (the record), or to this op's
//!   rendering;
//! - with no record of that path, the template itself, byte for byte, while no seed op of that
//!   path is applied either: what cnc-ddraw writes when it finds none, so a prefix that ran
//!   cnc-ddraw before the seed existed gets the product's default too.
//!
//! Anything else is the user's (an edit; cnc-ddraw saving a changed window state on exit, its
//! `savesettings`; once the product wrote the file, cnc-ddraw's stock values, exclusive
//! fullscreen, set back by hand, even after the seed was dropped and re-added), and so is a
//! symlink or a directory in its place: it is never written or removed, and reconcile reports it
//! as kept. Dropping the op removes the file only while it still holds what the product last
//! wrote; the record keeps its entry. Every reconcile checks the desired seeds (a stat and two
//! reads of a few KB), so a deleted file comes back before the next launch, as a replaced link
//! does.
//!
//! **Migration.** A prefix seeded before the record existed (`5dc85d3`) has seed ops applied and
//! no record of their paths. [`Record::adopt`] then takes each applied seed's rendering as what
//! the product last wrote there, which is what that build wrote (or found already there), so the
//! stock values a user set back by hand stay the user's across a later drop. One whose template is
//! gone is skipped: with no record and a seed of its path applied, only this op's rendering is
//! the product's, as before.
//!
//! **A record that cannot be read** (a power-loss truncation, a newer build's schema, an I/O
//! error) never stops a reconcile: it is bookkeeping, and the launch must not depend on it.
//! Reconcile goes on with [`Record::unreadable`], which knows nothing the product wrote, so nothing
//! found is taken for the product's: an absent file is still written and a file that already holds
//! the rendering is current, every other file is the user's and kept, and a dropped seed's file
//! stays. That stand-in is never saved, so the file on disk stays as it is (a newer build's record
//! is not downgraded) until it is removed, after which the next reconcile rebuilds it from the
//! applied seeds ([`Record::adopt`]), or the prefix is reset. Reconcile reports it
//! (`ReconcileReport.seed_record`), as it does a record that could not be saved.

use crate::error::PrefixError;
use crate::fsops;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use wtm_model::{Digest, RelPath, SeedFile};

/// A file larger than this is not one the product wrote (cnc-ddraw 7.1's `ddraw.ini` is 30 KB).
pub const MAX_SEED_BYTES: u64 = 1 << 20;

/// The record's path inside `pfx/` (beside the link overlay's `.wintomac/displaced`; outside
/// `drive_c`, so no Windows program sees it).
pub const RECORD: &str = ".wintomac/seeds.toml";

/// What the product last wrote at each seeded path (`pfx/`[`RECORD`], module docs). It is
/// written only when an entry changes, so a prefix that was never seeded has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: u32,
    /// Path inside `pfx/` (`drive_c/windows/syswow64/ddraw.ini`) → the sha256 of the bytes the
    /// product last wrote there. An entry stays when its seed is dropped.
    #[serde(default)]
    pub written: BTreeMap<RelPath, Digest>,
    /// This is [`Record::unreadable`]'s stand-in, not a record read from disk; never stored.
    #[serde(skip)]
    unreadable: bool,
}

impl Default for Record {
    fn default() -> Record {
        Record {
            schema: Record::SCHEMA,
            written: BTreeMap::new(),
            unreadable: false,
        }
    }
}

impl Record {
    /// The schema this build reads and writes.
    pub const SCHEMA: u32 = 1;

    fn path(pfx: &Path) -> PathBuf {
        pfx.join(RECORD)
    }

    /// The record of the prefix at `pfx`; empty when it has none (never seeded, or seeded before
    /// the record existed: [`Record::adopt`]). One that does not parse is `Integrity`, one of
    /// another schema `Unsupported`; reconcile then goes on with [`Record::unreadable`] (module
    /// docs) rather than fail.
    pub fn load(pfx: &Path) -> Result<Record, PrefixError> {
        let path = Record::path(pfx);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
            Err(e) => return Err(PrefixError::io("read", &path, e)),
        };
        let r: Record = toml::from_str(&text)
            .map_err(|e| PrefixError::Integrity(format!("{}: {e}", path.display())))?;
        if r.schema != Record::SCHEMA {
            return Err(PrefixError::Unsupported(format!(
                "{} has schema {} (this build reads {})",
                path.display(),
                r.schema,
                Record::SCHEMA
            )));
        }
        Ok(r)
    }

    /// The stand-in for a record [`Record::load`] could not read (module docs): it knows nothing
    /// the product wrote, so [`ensure`] keeps every file that is there and not already the
    /// rendering, [`undo`] removes nothing, and [`Record::save`] never writes it.
    pub fn unreadable() -> Record {
        Record {
            unreadable: true,
            ..Record::default()
        }
    }

    /// Whether this is [`Record::unreadable`]'s stand-in.
    pub fn is_unreadable(&self) -> bool {
        self.unreadable
    }

    /// Writes the record (atomically) into `pfx`. [`Record::unreadable`]'s stand-in is never
    /// written, so the file it stands in for stays as it is.
    pub fn save(&self, pfx: &Path) -> Result<(), PrefixError> {
        if self.unreadable {
            return Ok(());
        }
        let text = toml::to_string(self)
            .map_err(|e| PrefixError::InvalidInput(format!("the seed record: {e}")))?;
        fsops::write_atomic(&Record::path(pfx), text.as_bytes())
    }

    /// The sha256 the product last wrote at `path`, if it is recorded.
    pub fn last_written(&self, path: &RelPath) -> Option<&Digest> {
        self.written.get(path)
    }

    /// Records that the product wrote `bytes` at `path` (or found them there as its rendering).
    pub fn wrote(&mut self, path: &RelPath, bytes: &[u8]) {
        self.written.insert(path.clone(), sha256(bytes));
    }

    /// The migration of a prefix seeded before the record existed (module docs): each applied
    /// seed op whose path has no entry gets that op's rendering as what the product last wrote
    /// there (of several of one path, the last, which that build wrote last). One whose template
    /// is gone is skipped. Returns whether an entry was added.
    pub fn adopt(&mut self, applied: &[&SeedFile]) -> bool {
        let missing: BTreeSet<&RelPath> = applied
            .iter()
            .map(|e| &e.path)
            .filter(|p| !self.written.contains_key(*p))
            .collect();
        let mut added = false;
        for e in applied.iter().filter(|e| missing.contains(&e.path)) {
            if let Ok((_, r)) = rendering(e) {
                self.written.insert(e.path.clone(), sha256(&r));
                added = true;
            }
        }
        added
    }
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest(Sha256::digest(bytes).into())
}

/// What [`ensure`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seeded {
    /// Written: it was absent, what the product last wrote, or cnc-ddraw's own default.
    Wrote,
    /// It already held the rendering.
    Current,
    /// It is the user's: left as it is.
    Kept,
}

/// `template` with `set` in its `[section]`. Only the first `[section]` (by name, any case) is
/// read, as Wine's `GetPrivateProfileString` reads only that one: each line there whose key (any
/// case, not a `;`/`#` comment) is in `set` gets the value, keeping its own key spelling and line
/// ending; a key it lacks goes right after the section header, and a missing section is appended
/// with its keys. Every other byte is kept, and the line ending is the template's (CRLF when it
/// has one).
pub fn render(template: &[u8], section: &str, set: &BTreeMap<String, String>) -> Vec<u8> {
    let eol: &[u8] = if template.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut out = Vec::with_capacity(template.len() + 64);
    let mut seen = false;
    let mut inside = false;
    let mut header_end = None;
    let mut done: BTreeSet<&str> = BTreeSet::new();
    for line in template.split_inclusive(|&b| b == b'\n') {
        let body = line
            .strip_suffix(b"\r\n")
            .or_else(|| line.strip_suffix(b"\n"))
            .unwrap_or(line);
        let ending = &line[body.len()..];
        let trimmed = body.trim_ascii();
        if let Some(rest) = trimmed.strip_prefix(b"[")
            && let Some(close) = rest.iter().position(|&b| b == b']')
        {
            let name = rest[..close].trim_ascii();
            inside = !seen && name.eq_ignore_ascii_case(section.as_bytes());
            out.extend_from_slice(line);
            if inside {
                seen = true;
                if ending.is_empty() {
                    out.extend_from_slice(eol);
                }
                header_end = Some(out.len());
            }
            continue;
        }
        if inside
            && !trimmed.starts_with(b";")
            && !trimmed.starts_with(b"#")
            && let Some(eq) = body.iter().position(|&b| b == b'=')
        {
            let key = body[..eq].trim_ascii();
            if let Some((k, v)) = set
                .iter()
                .find(|(k, _)| k.as_bytes().eq_ignore_ascii_case(key))
            {
                out.extend_from_slice(&body[..=eq]);
                out.extend_from_slice(v.as_bytes());
                out.extend_from_slice(ending);
                done.insert(k.as_str());
                continue;
            }
        }
        out.extend_from_slice(line);
    }
    let missing: Vec<u8> = set
        .iter()
        .filter(|(k, _)| !done.contains(k.as_str()))
        .flat_map(|(k, v)| [k.as_bytes(), b"=", v.as_bytes(), eol].concat())
        .collect();
    if missing.is_empty() {
        return out;
    }
    match header_end {
        Some(at) => {
            out.splice(at..at, missing);
        }
        None => {
            if !out.is_empty() && !out.ends_with(b"\n") {
                out.extend_from_slice(eol);
            }
            out.extend_from_slice(format!("[{section}]").as_bytes());
            out.extend_from_slice(eol);
            out.extend_from_slice(&missing);
        }
    }
    out
}

/// The template of `seed` in the store, and its rendering.
fn rendering(seed: &SeedFile) -> Result<(Vec<u8>, Vec<u8>), PrefixError> {
    let t = seed.template.as_path();
    match std::fs::metadata(t) {
        Ok(m) if m.is_file() && m.len() <= MAX_SEED_BYTES => {}
        Ok(_) => {
            return Err(PrefixError::Integrity(format!(
                "the config template {} is not a file of at most {MAX_SEED_BYTES} bytes",
                t.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(PrefixError::NotFound(format!(
                "the config template {} is missing; repair its artifact",
                t.display()
            )));
        }
        Err(e) => return Err(PrefixError::io("stat", t, e)),
    }
    let template = std::fs::read(t).map_err(|e| PrefixError::io("read", t, e))?;
    let want = render(&template, &seed.section, &seed.set);
    Ok((template, want))
}

/// What is at a seed's path.
enum OnDisk {
    Absent,
    /// A regular file of at most [`MAX_SEED_BYTES`].
    File(Vec<u8>),
    /// A symlink, a directory, or a large file: the user's.
    Other,
}

fn on_disk(dest: &Path) -> Result<OnDisk, PrefixError> {
    match std::fs::symlink_metadata(dest) {
        Ok(m) if m.is_file() && m.len() <= MAX_SEED_BYTES => std::fs::read(dest)
            .map(OnDisk::File)
            .map_err(|e| PrefixError::io("read", dest, e)),
        Ok(_) => Ok(OnDisk::Other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(OnDisk::Absent),
        Err(e) => Err(PrefixError::io("stat", dest, e)),
    }
}

/// Brings `pfx/<seed.path>` to `seed`'s rendering unless the file is the user's (module docs),
/// and records what it wrote in `record` (the caller saves it). `applied`: the prefix's applied
/// seed ops, `seed` itself included when it is applied (those of another path are ignored); the
/// ones the record lacks are adopted first ([`Record::adopt`]). With no record of the path and no
/// seed of it applied, a file identical to the template is cnc-ddraw's own default; with one, the
/// file is the product's only while it holds what the record says the product last wrote. With
/// [`Record::unreadable`], no file that is there is the product's.
pub fn ensure(
    pfx: &Path,
    seed: &SeedFile,
    applied: &[&SeedFile],
    record: &mut Record,
) -> Result<Seeded, PrefixError> {
    let (template, want) = rendering(seed)?;
    record.adopt(applied);
    let dest = pfx.join(seed.path.as_str());
    let have = match on_disk(&dest)? {
        OnDisk::Absent => {
            fsops::write_atomic(&dest, &want)?;
            record.wrote(&seed.path, &want);
            return Ok(Seeded::Wrote);
        }
        OnDisk::Other => return Ok(Seeded::Kept),
        OnDisk::File(b) => b,
    };
    if have == want {
        // Also what makes the record right after a crash between the file's write and the
        // record's, and for a file a build before the record wrote.
        record.wrote(&seed.path, &want);
        return Ok(Seeded::Current);
    }
    let ours = match record.last_written(&seed.path) {
        // What the product wrote is unknown, so the file is the user's.
        _ if record.is_unreadable() => false,
        Some(last) => sha256(&have) == *last,
        // Nothing the product wrote here is known (after `adopt`, a seed of this path that is
        // applied has lost its template): only cnc-ddraw's own default, and only while no seed
        // of the path was ever applied.
        None => !applied.iter().any(|e| e.path == seed.path) && have == template,
    };
    if ours {
        fsops::write_atomic(&dest, &want)?;
        record.wrote(&seed.path, &want);
        Ok(Seeded::Wrote)
    } else {
        Ok(Seeded::Kept)
    }
}

/// Removes `pfx/<seed.path>` when it still holds what the product last wrote there (the op was
/// dropped); returns whether it did. `record`'s entry stays, so a file the user puts there later
/// is still not the product's. With no entry (a prefix seeded before the record, whose template
/// [`Record::adopt`] could not read), the file goes only while it holds `seed`'s rendering. A
/// file the user changed stays, and so does every file with [`Record::unreadable`].
pub fn undo(pfx: &Path, seed: &SeedFile, record: &Record) -> Result<bool, PrefixError> {
    if record.is_unreadable() {
        return Ok(false);
    }
    let dest = pfx.join(seed.path.as_str());
    let OnDisk::File(have) = on_disk(&dest)? else {
        return Ok(false);
    };
    let ours = match record.last_written(&seed.path) {
        Some(last) => sha256(&have) == *last,
        None => rendering(seed).is_ok_and(|(_, want)| have == want),
    };
    if !ours {
        return Ok(false);
    }
    match std::fs::remove_file(&dest) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(PrefixError::io("remove", &dest, e)),
    }
}

#[cfg(test)]
mod tests;
