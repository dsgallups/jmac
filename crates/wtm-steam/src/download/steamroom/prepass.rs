//! The pre-pass of a depot download: which manifest entries are already right on disk, decided
//! on a blocking thread that checks the job's token between reads, so steamroom-client is handed
//! only the entries it must write.
//!
//! steamroom-client 0.3.0's verify mode checks every existing file with a synchronous SHA-1
//! (`file_matches`) inside its async download loop, with no await between files that already
//! match. On an intact multi-GB game the download future never yields: a cancel is not seen until
//! the whole game is hashed, and a tokio worker of the core's runtime is blocked all that time.
//! [`check`] makes the same decisions here, reading at most [`READ_BUFFER`] bytes between two
//! looks at the token, so a verify, a resume or an update stops within one read of a cancel.
//!
//! The rules are steamroom-client's, with one addition: nothing is followed through a symlink.
//! - A directory entry is right when a real directory is there.
//! - A link entry always goes to steamroom-client: it recreates links, there is nothing to hash.
//! - An empty file (size 0, no chunks) is right when a regular empty file is there.
//! - Any other file is right when a regular file of the manifest's size is there, its SHA-1 is
//!   the manifest's, and reading it ends at that size: a file that grew after it was looked at
//!   is not right (steamroom-client hashes to the end of the file too). With no SHA-1 in the
//!   manifest it goes to steamroom-client, which rebuilds it from its chunks (reusing the ones
//!   already right) as it always has.
//! - A file whose own path is a symlink, or whose path passes a symlink inside the install
//!   folder, is not read: it goes to steamroom-client, which checks it in its verify mode as it
//!   always has ([`Checked::linked`]).
//! - The pass only reads (files are opened `O_NOFOLLOW` and must be the inode just looked at). A
//!   right file whose executable bit differs from the manifest is listed in [`Checked::exec`], and
//!   [`fix_exec`] sets the bit after the pass, the way steamroom-client's verify reconciles a file
//!   it skips (`sync_executable`: `+x` for an `EXECUTABLE` entry, no `x` bit otherwise).
//!
//! A manifest path that is absolute or leaves the install folder is refused before anything is
//! read ([`safe_relative`]); steamroom-client would join an absolute one as is.

use crate::download::safe_relative;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use steamroom::depot::manifest::ManifestFile as SrFile;
use steamroom::enums::DepotFileFlags;
use wtm_model::{CancellationToken, CoreError};

/// Bytes read between two looks at the job's token (steamroom-client hashes in 1 MiB reads too).
pub(super) const READ_BUFFER: usize = 1 << 20;

/// What [`check`] found for one depot.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Checked {
    /// Indices into the manifest's entries that steamroom-client must handle, in manifest order.
    pub redo: Vec<usize>,
    /// An entry in `redo` was not read because its path is or passes a symlink, so
    /// steamroom-client must check it itself (its verify mode).
    pub linked: bool,
    /// Right files whose executable bit differs from the manifest: the path and the bit wanted.
    pub exec: Vec<(PathBuf, bool)>,
}

enum Verdict {
    Right,
    Redo,
    Linked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dir {
    Real,
    Link,
    /// Missing, or something else is there.
    Absent,
}

/// Decides every entry of `files` against `dest`. `matched(n)` is called with the size of each
/// file that is already right (progress: it counts as done), `on_read(n)` after each read.
/// Fails `cancelled` at the first look at `cancel` after it fired.
pub(super) fn check(
    files: &[SrFile],
    dest: &Path,
    cancel: &CancellationToken,
    matched: &mut dyn FnMut(u64),
    on_read: &dyn Fn(u64),
) -> Result<Checked, CoreError> {
    let mut out = Checked::default();
    let mut dirs: HashMap<PathBuf, Dir> = HashMap::new();
    let mut buf = vec![0u8; READ_BUFFER];
    for (i, f) in files.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let normalized = f.normalized_path();
        let rel = safe_relative(normalized.trim_end_matches('/'))?;
        let verdict = match parents(dest, &rel, &mut dirs) {
            Dir::Link => Verdict::Linked,
            Dir::Absent => Verdict::Redo,
            Dir::Real => {
                let path = dest.join(&rel);
                entry(f, &path, cancel, &mut buf, on_read, &mut out.exec)?
            }
        };
        match verdict {
            Verdict::Right => {
                if f.size > 0 {
                    matched(f.size);
                }
            }
            Verdict::Redo => out.redo.push(i),
            Verdict::Linked => {
                out.redo.push(i);
                out.linked = true;
            }
        }
    }
    Ok(out)
}

/// The directories between `dest` and `rel`, from the top: the first that is not a real
/// directory decides.
fn parents(dest: &Path, rel: &Path, dirs: &mut HashMap<PathBuf, Dir>) -> Dir {
    let mut above: Vec<&Path> = rel
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    above.reverse();
    for p in above {
        let state = *dirs
            .entry(p.to_path_buf())
            .or_insert_with(|| dir_at(&dest.join(p)));
        if state != Dir::Real {
            return state;
        }
    }
    Dir::Real
}

fn dir_at(path: &Path) -> Dir {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Dir::Link,
        Ok(m) if m.is_dir() => Dir::Real,
        _ => Dir::Absent,
    }
}

/// One entry whose parent directories are real.
fn entry(
    f: &SrFile,
    path: &Path,
    cancel: &CancellationToken,
    buf: &mut [u8],
    on_read: &dyn Fn(u64),
    exec: &mut Vec<(PathBuf, bool)>,
) -> Result<Verdict, CoreError> {
    let flags = DepotFileFlags::from_bits_retain(f.flags);
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(Verdict::Redo);
    };
    if flags.is_directory() {
        return Ok(if meta.is_dir() {
            Verdict::Right
        } else {
            Verdict::Redo
        });
    }
    if flags.is_symlink() || f.link_target.is_some() {
        return Ok(Verdict::Redo);
    }
    if f.size == 0 && f.chunks.is_empty() {
        // steamroom-client's own test for an empty file (`symlink_metadata`, a regular file).
        if !(meta.is_file() && meta.len() == 0) {
            return Ok(Verdict::Redo);
        }
        note_exec(&meta, flags, path, exec);
        return Ok(Verdict::Right);
    }
    if meta.file_type().is_symlink() {
        return Ok(Verdict::Linked);
    }
    let Some(want) = f.sha_content.filter(|s| s.iter().any(|&b| b != 0)) else {
        return Ok(Verdict::Redo);
    };
    if !meta.is_file() || meta.len() != f.size {
        return Ok(Verdict::Redo);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)
    else {
        return Ok(Verdict::Redo);
    };
    // The inode looked at, still: nothing swapped in between.
    let same = file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.dev() == meta.dev() && m.ino() == meta.ino());
    if !same || !same_content(&mut file, f.size, &want, cancel, buf, on_read)? {
        return Ok(Verdict::Redo);
    }
    note_exec(&meta, flags, path, exec);
    Ok(Verdict::Right)
}

/// Whether `file` holds exactly `size` bytes and they hash to `want`. A read error, a short file
/// or a longer one (one more read after `size` bytes finds more: it grew since it was looked at)
/// is a mismatch; a cancel between reads fails `cancelled`.
fn same_content(
    file: &mut File,
    size: u64,
    want: &[u8; 20],
    cancel: &CancellationToken,
    buf: &mut [u8],
    on_read: &dyn Fn(u64),
) -> Result<bool, CoreError> {
    let mut hasher = Sha1::new();
    let mut left = size;
    while left > 0 {
        if cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let len = usize::try_from(left).map_or(buf.len(), |l| l.min(buf.len()));
        let n = match read_once(file, &mut buf[..len]) {
            Some(0) | None => return Ok(false),
            Some(n) => n,
        };
        hasher.update(&buf[..n]);
        left -= n as u64;
        on_read(n as u64);
    }
    if cancel.is_cancelled() {
        return Err(CoreError::cancelled());
    }
    // The file must end where the manifest says.
    if read_once(file, &mut [0u8; 1]) != Some(0) {
        return Ok(false);
    }
    Ok(hasher.finalize().as_slice() == want.as_slice())
}

/// One read into `buf`, again if a signal interrupted it; `None` on an error.
fn read_once(file: &mut File, buf: &mut [u8]) -> Option<usize> {
    loop {
        match file.read(buf) {
            Ok(n) => return Some(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// Lists `path` when its executable bit is not what the manifest's flags say.
fn note_exec(meta: &Metadata, flags: DepotFileFlags, path: &Path, exec: &mut Vec<(PathBuf, bool)>) {
    let want = flags.is_executable();
    if (meta.permissions().mode() & 0o111 != 0) != want {
        exec.push((path.to_path_buf(), want));
    }
}

/// Sets the executable bit of the files [`check`] listed (`+x` when wanted, no `x` bit
/// otherwise), as steamroom-client's verify does for a file it skips. A path that is no longer a
/// regular file is left alone.
pub(super) fn fix_exec(
    exec: &[(PathBuf, bool)],
    cancel: &CancellationToken,
) -> Result<(), CoreError> {
    for (path, want) in exec {
        if cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let io = |e: std::io::Error| {
            CoreError::internal("cannot set the executable bit of a game file")
                .with_detail(e.to_string())
        };
        let meta = std::fs::symlink_metadata(path).map_err(io)?;
        if !meta.is_file() {
            continue;
        }
        let mode = meta.permissions().mode();
        let mut perms = meta.permissions();
        perms.set_mode(if *want { mode | 0o111 } else { mode & !0o111 });
        std::fs::set_permissions(path, perms).map_err(io)?;
    }
    Ok(())
}
