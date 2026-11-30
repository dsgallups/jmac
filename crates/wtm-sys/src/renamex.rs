//! `renamex_np` (`RENAME_SWAP`, `RENAME_EXCL`) for atomic swaps.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! A shim regeneration or a re-export builds the new bundle beside the old one and swaps them in
//! one step (§15.2: wintomac never writes into an existing bundle); PrefixLink rollback swaps
//! directories the same way (§9.2).

use std::io;
use std::path::Path;

fn renamex(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    let f = crate::procinfo::cpath(from)?;
    let t = crate::procinfo::cpath(to)?;
    // SAFETY: two valid NUL-terminated paths and a documented flag.
    if unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), flags) } < 0 {
        let e = io::Error::last_os_error();
        return Err(io::Error::new(
            e.kind(),
            format!("renamex_np {} -> {}: {e}", from.display(), to.display()),
        ));
    }
    Ok(())
}

/// Atomically exchanges `a` and `b` (both must exist, on one volume).
pub fn swap(a: &Path, b: &Path) -> io::Result<()> {
    renamex(a, b, libc::RENAME_SWAP)
}

/// Renames `from` to `to`, failing with `AlreadyExists` instead of replacing `to`.
pub fn rename_excl(from: &Path, to: &Path) -> io::Result<()> {
    renamex(from, to, libc::RENAME_EXCL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_exchanges_two_trees() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.app");
        let b = dir.path().join("b.app");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        std::fs::write(a.join("which"), "old").unwrap();
        std::fs::write(b.join("which"), "new").unwrap();
        swap(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("which")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(b.join("which")).unwrap(), "old");
        let missing = dir.path().join("missing");
        assert_eq!(
            swap(&a, &missing).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn rename_excl_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert_eq!(
            rename_excl(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        let c = dir.path().join("c");
        rename_excl(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "a");
    }
}
