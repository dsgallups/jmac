//! Filesystem steps: APFS tree clones, directory swaps, atomic writes, read-only trees.
//!
//! - **Clones** are one `clonefile(2)` of the whole directory (WP-1.4's
//!   `wtm_sys::clonefile::clone_or_copy`): copy-on-write, symlinks kept as links, modes and
//!   mtimes kept, so Wine's `.update-timestamp` stays valid [M S01 Q6]. Across volumes, or on a
//!   filesystem without clones, it falls back to a plain copy (§5 rule 7).
//! - **Swaps** ([`swap_dirs`]) are `renamex_np(RENAME_SWAP)` (WP-1.4's `wtm_sys::renamex::swap`):
//!   one atomic exchange, so a crash leaves either the old or the new tree live. [`recover_swap`]
//!   still repairs the three-rename swap of builds before the integration (a `.swap` sibling with
//!   the live directory missing).

use crate::error::PrefixError;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

/// Clones the tree `src` to `dst` (which must not exist) with an APFS clone.
pub fn clone_tree(src: &Path, dst: &Path) -> Result<(), PrefixError> {
    if std::fs::symlink_metadata(dst).is_ok() {
        return Err(PrefixError::Conflict(format!(
            "{} already exists",
            dst.display()
        )));
    }
    if !src.is_dir() {
        return Err(PrefixError::NotFound(format!(
            "{} is not a directory",
            src.display()
        )));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| PrefixError::io("mkdir", parent, e))?;
    }
    match wtm_sys::clonefile::clone_or_copy(src, dst) {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = remove_tree(dst);
            Err(PrefixError::io("clone", src, e))
        }
    }
}

/// Writes `bytes` to `path` through a temp file and a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), PrefixError> {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| PrefixError::io("mkdir", parent, e))?;
    }
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            PrefixError::io("write", path, e)
        })
}

fn swap_sibling(live: &Path) -> PathBuf {
    let mut name = live
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".swap");
    live.with_file_name(name)
}

/// Exchanges the directories `a` and `b` (same volume) in one atomic step.
pub fn swap_dirs(a: &Path, b: &Path) -> Result<(), PrefixError> {
    let parked = swap_sibling(a);
    if std::fs::symlink_metadata(&parked).is_ok() {
        return Err(PrefixError::Conflict(format!(
            "an interrupted swap left {}; load the prefix to recover it",
            parked.display()
        )));
    }
    wtm_sys::renamex::swap(a, b).map_err(|e| PrefixError::io("swap", a, e))
}

/// Repairs a swap that stopped after its first rename: the live directory comes back.
pub fn recover_swap(live: &Path) -> Result<(), PrefixError> {
    let parked = swap_sibling(live);
    if std::fs::symlink_metadata(live).is_err() && parked.is_dir() {
        std::fs::rename(&parked, live).map_err(|e| PrefixError::io("rename", &parked, e))?;
    }
    Ok(())
}

/// Removes a tree, first giving its directories `u+w` back (store trees are read-only, §5
/// rule 10). A missing tree is fine.
pub fn remove_tree(p: &Path) -> Result<(), PrefixError> {
    match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(PrefixError::io("stat", p, e)),
        Ok(m) if !m.is_dir() => {
            return std::fs::remove_file(p).map_err(|e| PrefixError::io("remove", p, e));
        }
        Ok(_) => {}
    }
    match std::fs::remove_dir_all(p) {
        Ok(()) => Ok(()),
        Err(_) => {
            set_dirs_writable(p);
            std::fs::remove_dir_all(p).map_err(|e| PrefixError::io("remove", p, e))
        }
    }
}

fn set_dirs_writable(p: &Path) {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return;
    };
    if !m.is_dir() {
        return;
    }
    let mut perm = m.permissions();
    perm.set_mode(perm.mode() | 0o700);
    let _ = std::fs::set_permissions(p, perm);
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            set_dirs_writable(&e.path());
        }
    }
}

/// Clears every write bit under `p` (a read-only tree like a committed store tree, §5 rule 10).
pub fn make_read_only(p: &Path) -> Result<(), PrefixError> {
    let m = std::fs::symlink_metadata(p).map_err(|e| PrefixError::io("stat", p, e))?;
    if m.file_type().is_symlink() {
        return Ok(());
    }
    if m.is_dir() {
        for e in std::fs::read_dir(p).map_err(|e| PrefixError::io("read", p, e))? {
            let e = e.map_err(|e| PrefixError::io("read", p, e))?;
            make_read_only(&e.path())?;
        }
    }
    let mut perm = m.permissions();
    perm.set_mode(perm.mode() & !0o222);
    std::fs::set_permissions(p, perm).map_err(|e| PrefixError::io("chmod", p, e))
}

/// The logical size of a tree (APFS clones share blocks, so this overstates the disk used).
pub fn tree_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if m.is_dir() {
        std::fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else if m.is_file() {
        m.len()
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn clone_keeps_content_links_and_mtimes() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        std::fs::create_dir_all(src.join("a/b")).unwrap();
        std::fs::write(src.join("a/b/f"), b"hello").unwrap();
        std::os::unix::fs::symlink("../drive_c", src.join("c:")).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_790_817_845);
        std::fs::File::options()
            .write(true)
            .open(src.join("a/b/f"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let dst = d.path().join("x/dst");
        clone_tree(&src, &dst).unwrap();
        assert_eq!(std::fs::read(dst.join("a/b/f")).unwrap(), b"hello");
        assert_eq!(
            std::fs::read_link(dst.join("c:")).unwrap(),
            Path::new("../drive_c")
        );
        assert_eq!(
            std::fs::metadata(dst.join("a/b/f"))
                .unwrap()
                .modified()
                .unwrap(),
            old
        );
        assert!(matches!(
            clone_tree(&src, &dst),
            Err(PrefixError::Conflict(_))
        ));
        assert!(matches!(
            clone_tree(&d.path().join("none"), &d.path().join("y")),
            Err(PrefixError::NotFound(_))
        ));
        assert_eq!(tree_size(&dst), 5);
    }

    #[test]
    fn swaps_exchange_and_an_interrupted_one_recovers() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("pfx");
        let b = d.path().join("snap");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("who"), "a").unwrap();
        std::fs::write(b.join("who"), "b").unwrap();
        swap_dirs(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("who")).unwrap(), "b");
        assert_eq!(std::fs::read_to_string(b.join("who")).unwrap(), "a");
        // Stopped after the first rename.
        std::fs::rename(&a, d.path().join("pfx.swap")).unwrap();
        assert!(swap_dirs(&b, &a).is_err());
        recover_swap(&a).unwrap();
        assert_eq!(std::fs::read_to_string(a.join("who")).unwrap(), "b");
        recover_swap(&a).unwrap();
    }

    #[test]
    fn read_only_trees_can_still_be_removed() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("t");
        std::fs::create_dir_all(t.join("x")).unwrap();
        std::fs::write(t.join("x/f.dll"), b"MZ").unwrap();
        make_read_only(&t).unwrap();
        assert_eq!(
            std::fs::metadata(t.join("x/f.dll"))
                .unwrap()
                .permissions()
                .mode()
                & 0o222,
            0
        );
        assert!(std::fs::write(t.join("x/g"), b"").is_err());
        remove_tree(&t).unwrap();
        assert!(!t.exists());
        remove_tree(&t).unwrap();
        write_atomic(&d.path().join("m/f.toml"), b"x").unwrap();
        assert_eq!(std::fs::read(d.path().join("m/f.toml")).unwrap(), b"x");
    }
}
