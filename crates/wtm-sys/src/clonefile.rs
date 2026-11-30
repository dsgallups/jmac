//! `clonefile(2)`: APFS clones for templates, prefixes and standalone exports.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! [`clone`] clones a file or a whole directory tree in one call (copy-on-write, ≈0 bytes on the
//! same APFS volume; a 0.27 s prefix clone [M S01 Q6]). It keeps modes: a clone of a read-only
//! store tree is read-only too (§5 rule 10), so callers that write to a clone first restore
//! `u+w` ([`make_writable`]). [`clone_or_copy`] falls back to a plain copy across volumes
//! (`EXDEV`) or on a filesystem without clones (`ENOTSUP`), as §5 rule 7 asks.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// `CLONE_NOFOLLOW`: clone a symlink itself, not its target.
const CLONE_NOFOLLOW: u32 = 0x0001;
/// `CLONE_NOOWNERCOPY`: the clone belongs to the caller, not the source's owner.
const CLONE_NOOWNERCOPY: u32 = 0x0002;

/// Clones `src` (a file, symlink or directory tree) to `dst`, which must not exist.
pub fn clone(src: &Path, dst: &Path) -> io::Result<()> {
    let s = crate::procinfo::cpath(src)?;
    let d = crate::procinfo::cpath(dst)?;
    // SAFETY: two valid NUL-terminated paths; plain flags.
    let rc = unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), CLONE_NOFOLLOW | CLONE_NOOWNERCOPY) };
    if rc < 0 {
        let e = io::Error::last_os_error();
        return Err(io::Error::new(
            e.kind(),
            format!("clonefile {} -> {}: {e}", src.display(), dst.display()),
        ));
    }
    Ok(())
}

/// How [`clone_or_copy`] produced the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneOutcome {
    Cloned,
    /// Another volume or a filesystem without clones: a full copy (callers warn and have checked
    /// the space first, §5 rule 7).
    Copied,
}

fn is_no_clone(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EXDEV | libc::ENOTSUP | libc::EOPNOTSUPP)
    )
}

/// Clones `src` to `dst`, or copies it where a clone is impossible.
pub fn clone_or_copy(src: &Path, dst: &Path) -> io::Result<CloneOutcome> {
    match clone(src, dst) {
        Ok(()) => Ok(CloneOutcome::Cloned),
        Err(e) if is_no_clone(&e) => {
            copy_tree(src, dst)?;
            Ok(CloneOutcome::Copied)
        }
        Err(e) => Err(e),
    }
}

/// A recursive copy that keeps symlinks as symlinks and keeps modes (the fallback of
/// [`clone_or_copy`]).
pub fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    let md = std::fs::symlink_metadata(src)?;
    let ft = md.file_type();
    if ft.is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(src)?, dst)
    } else if ft.is_dir() {
        // Created writable, so children can be added; the source mode is applied last.
        std::fs::create_dir(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()))?;
        }
        std::fs::set_permissions(dst, md.permissions())
    } else if ft.is_file() {
        if dst.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} exists", dst.display()),
            ));
        }
        std::fs::copy(src, dst)?;
        std::fs::set_permissions(dst, md.permissions())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{} is not a file, directory or symlink", src.display()),
        ))
    }
}

/// Adds `u+w` to `path` and, with `recursive`, to everything below it (symlinks untouched):
/// what a clone out of the read-only store needs before anything writes to it (§5 rule 10).
pub fn make_writable(path: &Path, recursive: bool) -> io::Result<()> {
    let md = std::fs::symlink_metadata(path)?;
    if md.file_type().is_symlink() {
        return Ok(());
    }
    let mode = md.permissions().mode();
    if mode & 0o200 == 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o200))?;
    }
    if recursive && md.is_dir() {
        for entry in std::fs::read_dir(path)? {
            make_writable(&entry?.path(), true)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn a_file_clone_is_a_separate_copy_on_write_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, b"loader bytes").unwrap();
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o555)).unwrap();
        clone(&a, &b).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"loader bytes");
        assert_ne!(
            std::fs::metadata(&a).unwrap().ino(),
            std::fs::metadata(&b).unwrap().ino()
        );
        // Modes come along: a clone of a read-only store file is read-only.
        assert_eq!(std::fs::metadata(&b).unwrap().mode() & 0o777, 0o555);
        make_writable(&b, false).unwrap();
        assert_eq!(std::fs::metadata(&b).unwrap().mode() & 0o777, 0o755);
        std::fs::write(&b, b"changed").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"loader bytes");
        // The destination must not exist.
        let e = clone(&a, &b).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_tree_clone_keeps_links_and_modes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tree");
        std::fs::create_dir_all(src.join("lib/wine")).unwrap();
        std::fs::write(src.join("lib/wine/ntdll.so"), b"ntdll").unwrap();
        std::os::unix::fs::symlink("lib/wine/ntdll.so", src.join("link")).unwrap();
        std::fs::set_permissions(src.join("lib"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let dst = dir.path().join("clone");
        assert_eq!(clone_or_copy(&src, &dst).unwrap(), CloneOutcome::Cloned);
        assert_eq!(
            std::fs::read_link(dst.join("link")).unwrap(),
            Path::new("lib/wine/ntdll.so")
        );
        assert_eq!(std::fs::read(dst.join("link")).unwrap(), b"ntdll");
        assert_eq!(
            std::fs::metadata(dst.join("lib")).unwrap().mode() & 0o777,
            0o555
        );
        make_writable(&dst, true).unwrap();
        std::fs::write(dst.join("lib/new"), b"x").unwrap();
        // The copy fallback produces the same tree.
        let copied = dir.path().join("copied");
        copy_tree(&src, &copied).unwrap();
        assert_eq!(std::fs::read(copied.join("link")).unwrap(), b"ntdll");
        assert!(
            std::fs::symlink_metadata(copied.join("link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::metadata(copied.join("lib")).unwrap().mode() & 0o777,
            0o555
        );
        for d in [&src, &dst, &copied] {
            make_writable(d, true).unwrap();
        }
    }
}
