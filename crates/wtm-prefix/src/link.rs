//! PrefixLink (ARCHITECTURE §9.2, CCR-0R.3-2, CCR-0.5-2; MILESTONES WP-1.2 task 6).
//!
//! A link puts a store DLL into `system32`/`syswow64` as a symlink; Wine's original moves to
//! `pfx/.wintomac/displaced/<arch>/<name>.dll` (inside `pfx/`, so snapshots carry it), and every
//! swap is recorded in the prefix's `OverlayManifest` with the target's sha256. Revert renames the
//! original back, so Wine's files come back byte-identical.
//!
//! - **The stamped-target rule.** A builtin-stamped target (Wine's `Wine builtin DLL` or
//!   `Wine placeholder DLL` signature right after the DOS header) is refused unless neither the
//!   file nor its directory has a write bit: `wineboot -u` writes Wine's own builtin *through* a
//!   link whose target is stamped and writable, overwriting the store file; on a read-only target
//!   it fails harmlessly [M WP-0R.3]. Committed store trees are read-only (§5 rule 10), which is
//!   what allows WineMetalGL's stamped `winemetalgl.dll`. Unstamped targets are left alone by
//!   `wineboot -u` either way.
//! - **Crash safety.** Apply is (1) original → displaced, (2) a fresh symlink renamed over the
//!   slot, (3) the manifest written; each step is idempotent on retry.
//! - **Health** ([`check`]): a link is healthy when the slot is still a symlink to the recorded
//!   target and the target's sha256 still matches the manifest. A write-through keeps the link
//!   but changes the target, so the sha256 is part of the check (CCR-0R.3-2).

use crate::error::PrefixError;
use sha2::{Digest as _, Sha256};
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use wtm_model::{Bitness, Digest, DllLink, DllName, InstalledPrefix, OverlayLink, RelPath};

/// Where displaced originals go, relative to `pfx/`.
pub const DISPLACED: &str = ".wintomac/displaced";

/// The two PE stamps Wine writes at offset 0x40 (after `IMAGE_DOS_HEADER`).
const STAMPS: [&[u8]; 2] = [b"Wine builtin DLL\0", b"Wine placeholder DLL\0"];

/// The state of one recorded link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    Healthy,
    /// The slot is gone.
    Missing,
    /// The slot is a regular file again (Wine wrote its own DLL in place of the link).
    Replaced,
    /// The slot links somewhere else.
    Retargeted(PathBuf),
    /// The link is intact, but the store file behind it changed (a write-through).
    TargetChanged {
        now: Option<Digest>,
    },
}

/// `pfx/<system dir>/<name>.dll`.
pub fn slot(pfx: &Path, name: &DllName, arch: Bitness) -> PathBuf {
    pfx.join(link_rel(name, arch))
}

/// `drive_c/windows/system32/d3d11.dll` (the same rule as `DllLink::link_path`).
fn link_rel(name: &DllName, arch: Bitness) -> String {
    format!("{}/{}", arch.system_dir(), file_name(name))
}

/// `d3d11.dll` for `d3d11`; a name with an extension (`winedbg.exe`) is kept.
fn file_name(name: &DllName) -> String {
    let n = name.as_str();
    if n.contains('.') {
        n.to_owned()
    } else {
        format!("{n}.dll")
    }
}

fn displaced_rel(name: &DllName, arch: Bitness) -> String {
    format!("{DISPLACED}/{}/{}", arch.as_str(), file_name(name))
}

/// The sha256 of a file.
pub fn sha256_file(p: &Path) -> Result<Digest, PrefixError> {
    let mut f = std::fs::File::open(p).map_err(|e| PrefixError::io("open", p, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| PrefixError::io("read", p, e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(Digest(h.finalize().into()))
}

/// Whether a PE carries Wine's builtin or placeholder stamp.
pub fn is_wine_stamped(p: &Path) -> Result<bool, PrefixError> {
    let mut f = std::fs::File::open(p).map_err(|e| PrefixError::io("open", p, e))?;
    let mut head = [0u8; 0x40 + 21];
    let mut got = 0;
    while got < head.len() {
        let n = f
            .read(&mut head[got..])
            .map_err(|e| PrefixError::io("read", p, e))?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let tail = &head[0x40.min(got)..got];
    Ok(STAMPS.iter().any(|s| tail.starts_with(s)))
}

/// Whether the file or its directory has any write bit.
pub fn writable(p: &Path) -> bool {
    let bits = |q: &Path| {
        std::fs::metadata(q)
            .map(|m| m.permissions().mode() & 0o222)
            .unwrap_or(0o222)
    };
    bits(p) != 0 || p.parent().is_some_and(|d| bits(d) != 0)
}

/// Links `link` into the prefix, recording it in `prefix.meta.overlay` (the caller writes the
/// meta). Idempotent: a slot that already links to the target is only (re-)recorded.
pub fn apply(prefix: &mut InstalledPrefix, link: &DllLink) -> Result<OverlayLink, PrefixError> {
    let target = link.target.as_path();
    if !target.is_file() {
        return Err(PrefixError::NotFound(format!(
            "link target {} is missing",
            target.display()
        )));
    }
    let sha = sha256_file(target)?;
    if let Some(want) = link.target_sha256
        && want != sha
    {
        return Err(PrefixError::Integrity(format!(
            "{} hashes to {}, the plan pins {}",
            target.display(),
            sha.to_hex(),
            want.to_hex()
        )));
    }
    if is_wine_stamped(target)? && writable(target) {
        return Err(PrefixError::InvalidInput(format!(
            "{} is builtin-stamped and writable: `wineboot -u` would overwrite it through the link \
             (§9.2); link it only from a read-only store tree",
            target.display()
        )));
    }
    let pfx = prefix.pfx.as_path();
    let slot = slot(pfx, &link.name, link.arch);
    let disp_rel = displaced_rel(&link.name, link.arch);
    let disp = pfx.join(&disp_rel);
    let recorded = prefix
        .meta
        .overlay
        .links
        .iter()
        .find(|l| l.name == link.name && l.arch == link.arch)
        .cloned();
    let mut displaced = recorded.as_ref().and_then(|l| l.displaced.clone());
    match std::fs::symlink_metadata(&slot) {
        Ok(m) if m.file_type().is_symlink() => {
            // Ours from an earlier (possibly interrupted) apply, or a stale one: replace below.
            if disp.exists() {
                displaced = Some(rel(&disp_rel)?);
            }
        }
        Ok(m) if m.is_file() => {
            // Wine's original (or Wine's fresh copy after an update replaced our link): it is
            // the file a revert must restore.
            if let Some(dir) = disp.parent() {
                std::fs::create_dir_all(dir).map_err(|e| PrefixError::io("mkdir", dir, e))?;
            }
            std::fs::rename(&slot, &disp).map_err(|e| PrefixError::io("rename", &slot, e))?;
            displaced = Some(rel(&disp_rel)?);
        }
        Ok(_) => {
            return Err(PrefixError::Conflict(format!(
                "{} is neither a file nor a link",
                slot.display()
            )));
        }
        Err(_) => {
            if disp.exists() {
                displaced = Some(rel(&disp_rel)?);
            }
            if let Some(dir) = slot.parent() {
                std::fs::create_dir_all(dir).map_err(|e| PrefixError::io("mkdir", dir, e))?;
            }
        }
    }
    let healthy = std::fs::read_link(&slot).is_ok_and(|t| t == target);
    if !healthy {
        let tmp = slot.with_extension("dll.wtm-link");
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(target, &tmp)
            .map_err(|e| PrefixError::io("symlink", &tmp, e))?;
        std::fs::rename(&tmp, &slot).map_err(|e| PrefixError::io("rename", &tmp, e))?;
    }
    let entry = OverlayLink {
        name: link.name.clone(),
        arch: link.arch,
        target: link.target.clone(),
        target_sha256: sha,
        displaced,
    };
    let links = &mut prefix.meta.overlay.links;
    links.retain(|l| !(l.name == link.name && l.arch == link.arch));
    links.push(entry.clone());
    Ok(entry)
}

/// Removes the link for `name`/`arch` and puts Wine's original back (byte-identical: it is the
/// same file, renamed). The caller writes the meta.
pub fn revert(
    prefix: &mut InstalledPrefix,
    name: &DllName,
    arch: Bitness,
) -> Result<bool, PrefixError> {
    let pfx = prefix.pfx.as_path().to_path_buf();
    let Some(pos) = prefix
        .meta
        .overlay
        .links
        .iter()
        .position(|l| &l.name == name && l.arch == arch)
    else {
        return Ok(false);
    };
    let entry = prefix.meta.overlay.links[pos].clone();
    let slot = slot(&pfx, name, arch);
    match std::fs::symlink_metadata(&slot) {
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::remove_file(&slot).map_err(|e| PrefixError::io("unlink", &slot, e))?;
        }
        Ok(_) => {
            // Wine replaced our link with its own file: that file is already Wine's; drop the
            // older displaced copy instead of overwriting the newer one.
            if let Some(d) = &entry.displaced {
                let _ = std::fs::remove_file(pfx.join(d.as_str()));
            }
            prefix.meta.overlay.links.remove(pos);
            return Ok(true);
        }
        Err(_) => {}
    }
    if let Some(d) = &entry.displaced {
        let from = pfx.join(d.as_str());
        if from.exists() {
            std::fs::rename(&from, &slot).map_err(|e| PrefixError::io("rename", &from, e))?;
        }
    }
    prefix.meta.overlay.links.remove(pos);
    Ok(true)
}

/// The state of a recorded link.
pub fn check(pfx: &Path, l: &OverlayLink) -> LinkState {
    let slot = slot(pfx, &l.name, l.arch);
    match std::fs::symlink_metadata(&slot) {
        Err(_) => LinkState::Missing,
        Ok(m) if !m.file_type().is_symlink() => LinkState::Replaced,
        Ok(_) => match std::fs::read_link(&slot) {
            Ok(t) if t != l.target.as_path() => LinkState::Retargeted(t),
            Ok(_) => match sha256_file(l.target.as_path()) {
                Ok(d) if d == l.target_sha256 => LinkState::Healthy,
                Ok(d) => LinkState::TargetChanged { now: Some(d) },
                Err(_) => LinkState::TargetChanged { now: None },
            },
            Err(_) => LinkState::Missing,
        },
    }
}

fn rel(s: &str) -> Result<RelPath, PrefixError> {
    RelPath::new(s).map_err(|e| PrefixError::InvalidInput(e.to_string()))
}

#[cfg(test)]
mod tests;
