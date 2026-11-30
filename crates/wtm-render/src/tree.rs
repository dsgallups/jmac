//! Store-tree helpers for the trees this crate commits (derived artifacts, the D3DMetal import):
//! the `tree.sha256` manifest, read-only modes (§5 rule 10), the commit with `receipt.toml`
//! written last (§5 rule 3), and removal of a read-only tree.
//!
//! WP-1.1 owns the general install transaction in `wtm-store`; these are the same rules for the
//! two kinds of tree that do not come from a catalog archive. At integration (WP-1.10) the
//! commit step can move onto `wtm-store`'s receipt writer without changing the layout
//! (docs/design/contract-changes.md, WP-1.3a).

use sha2::{Digest as _, Sha256};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use wtm_model::Digest;

/// The manifest file name inside a committed tree.
pub const TREE_FILE: &str = "tree.sha256";
/// The commit marker (§5 rule 3).
pub const RECEIPT_FILE: &str = "receipt.toml";

/// One entry of a tree manifest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TreeItem {
    File {
        sha256: Digest,
        size: u64,
        exec: bool,
    },
    Link {
        target: String,
    },
    Dir,
}

/// Every entry under `root` (relative paths, sorted), symlinks not followed. `skip` names
/// top-level entries to leave out (`receipt.toml`, `tree.sha256`).
pub fn manifest(root: &Path, skip: &[&str]) -> io::Result<Vec<(String, TreeItem)>> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let name =
                e.file_name().to_str().map(str::to_owned).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 file name")
                })?;
            if prefix.is_empty() && skip.contains(&name.as_str()) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let ft = e.file_type()?;
            if ft.is_symlink() {
                let target = fs::read_link(e.path())?;
                out.push((
                    rel,
                    TreeItem::Link {
                        target: target.to_string_lossy().into_owned(),
                    },
                ));
            } else if ft.is_dir() {
                out.push((rel.clone(), TreeItem::Dir));
                stack.push((e.path(), rel));
            } else if ft.is_file() {
                let meta = e.metadata()?;
                out.push((
                    rel,
                    TreeItem::File {
                        sha256: sha256_file(&e.path())?,
                        size: meta.len(),
                        exec: meta.permissions().mode() & 0o111 != 0,
                    },
                ));
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{rel}: not a file, directory or symlink"),
                ));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// sha256 of a file, streamed.
pub fn sha256_file(path: &Path) -> io::Result<Digest> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(Digest(h.finalize().into()))
}

/// The `tree.sha256` text: `<sha256>  <path>` per file and `link <target>  <path>` per symlink,
/// sorted (directories are implied).
pub fn manifest_text(items: &[(String, TreeItem)]) -> String {
    let mut s = String::new();
    for (path, item) in items {
        match item {
            TreeItem::File { sha256, .. } => s.push_str(&format!("{sha256}  {path}\n")),
            TreeItem::Link { target } => s.push_str(&format!("link {target}  {path}\n")),
            TreeItem::Dir => {}
        }
    }
    s
}

/// Removes every write bit under `root`, `root` itself included unless `keep_root_writable`:
/// regular files `0444`, executables `0555`, directories `0555` (§5 rule 10). Symlinks are left
/// alone (their mode is not used).
pub fn make_read_only(root: &Path, keep_root_writable: bool) -> io::Result<()> {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let ft = e.file_type()?;
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
                dirs.push(e.path());
            } else {
                let mode = e.metadata()?.permissions().mode();
                let ro = if mode & 0o111 != 0 { 0o555 } else { 0o444 };
                fs::set_permissions(e.path(), fs::Permissions::from_mode(ro))?;
            }
        }
    }
    // Deepest first, so a directory is still writable while its children change.
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555))?;
    }
    if !keep_root_writable {
        fs::set_permissions(root, fs::Permissions::from_mode(0o555))?;
    }
    Ok(())
}

/// Any write bit under `root` (Verify treats one as damage, §5 rule 10).
pub fn writable_entries(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    if fs::symlink_metadata(root)?.permissions().mode() & 0o222 != 0 {
        out.push(root.to_path_buf());
    }
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let ft = e.file_type()?;
            if ft.is_symlink() {
                continue;
            }
            if e.metadata()?.permissions().mode() & 0o222 != 0 {
                out.push(e.path());
            }
            if ft.is_dir() {
                stack.push(e.path());
            }
        }
    }
    Ok(out)
}

/// Deletes a tree that may be read-only: restores `u+w` on its directories first (§5 rule 10).
/// A missing tree is not an error.
pub fn remove_tree(root: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return fs::remove_file(root);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mode = fs::symlink_metadata(&dir)?.permissions().mode();
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode | 0o700))?;
        for e in fs::read_dir(&dir)? {
            let e = e?;
            if e.file_type()?.is_dir() {
                stack.push(e.path());
            }
        }
    }
    fs::remove_dir_all(root)
}

/// Why a commit failed.
#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    #[error("{0} already exists and is committed")]
    Exists(PathBuf),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Commits a finished staging tree (§8.1 step 7): writes `tree.sha256`, removes write bits, renames
/// it to `dest` (whose parent is created), writes `receipt.toml` last, then makes `dest` itself
/// read-only. An uncommitted leftover at `dest` (no receipt: a crash) is removed first.
pub fn commit(staging: &Path, dest: &Path, receipt: &str) -> Result<(), CommitError> {
    if dest.join(RECEIPT_FILE).exists() {
        return Err(CommitError::Exists(dest.to_path_buf()));
    }
    remove_tree(dest)?;
    let items = manifest(staging, &[RECEIPT_FILE, TREE_FILE])?;
    fs::write(staging.join(TREE_FILE), manifest_text(&items))?;
    make_read_only(staging, true)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(staging, dest)?;
    let r = dest.join(RECEIPT_FILE);
    fs::write(&r, receipt)?;
    fs::set_permissions(&r, fs::Permissions::from_mode(0o444))?;
    fs::set_permissions(dest, fs::Permissions::from_mode(0o555))?;
    Ok(())
}

/// A fresh, unique staging directory under `staging_root` (`<label>-<pid>-<nanos>`).
///
/// It holds no `.lock`, so `wtm-store`'s start-up cleanup (run by every process that opens the
/// data root) deletes it if it sits directly in `$DATA/staging`. A product caller therefore passes
/// the root of a held `Store::staging_dir()` as `staging_root` (as `services::d3dmetal` does).
pub fn new_staging(staging_root: &Path, label: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(staging_root)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = staging_root.join(format!("{label}-{}-{nanos}", std::process::id()));
    fs::create_dir(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const RUN_SH_SHA: &str = "a8076d3d28d21e02012b20eaf7dbf75409a6277134439025f282e368e3305abf";

    #[test]
    fn commit_writes_manifest_modes_and_receipt_last() {
        let d = tempfile::tempdir().unwrap();
        let staging = new_staging(&d.path().join("staging"), "t").unwrap();
        fs::create_dir_all(staging.join("a/b")).unwrap();
        fs::write(staging.join("a/b/file.txt"), "hello").unwrap();
        fs::write(staging.join("a/run.sh"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(staging.join("a/run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink("b/file.txt", staging.join("a/link")).unwrap();
        let dest = d.path().join("artifacts/x/1-abcd");
        commit(&staging, &dest, "schema = 1\n").unwrap();
        assert!(!staging.exists());
        let mode = |p: &str| {
            fs::symlink_metadata(dest.join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("a/b/file.txt"), 0o444);
        assert_eq!(mode("a/run.sh"), 0o555);
        assert_eq!(mode("a"), 0o555);
        assert_eq!(mode(RECEIPT_FILE), 0o444);
        assert_eq!(mode(TREE_FILE), 0o444);
        assert_eq!(
            fs::symlink_metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o555
        );
        assert_eq!(
            fs::read_link(dest.join("a/link")).unwrap(),
            Path::new("b/file.txt")
        );
        assert!(writable_entries(&dest).unwrap().is_empty());
        let tree = fs::read_to_string(dest.join(TREE_FILE)).unwrap();
        // sha256("hello") and sha256("#!/bin/sh\n").
        assert_eq!(
            tree,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824  a/b/file.txt\n\
             link b/file.txt  a/link\n\
             SHA  a/run.sh\n"
                .replace("SHA", RUN_SH_SHA)
        );
        // A second commit to the same place is refused; removal restores u+w first.
        let again = new_staging(&d.path().join("staging"), "t").unwrap();
        assert!(matches!(
            commit(&again, &dest, "x"),
            Err(CommitError::Exists(_))
        ));
        remove_tree(&dest).unwrap();
        assert!(!dest.exists());
        remove_tree(&dest).unwrap();
    }

    #[test]
    fn an_uncommitted_leftover_is_replaced() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("dest");
        fs::create_dir_all(dest.join("junk")).unwrap();
        make_read_only(&dest, false).unwrap();
        let staging = new_staging(&d.path().join("staging"), "t").unwrap();
        fs::write(staging.join("f"), "1").unwrap();
        commit(&staging, &dest, "r").unwrap();
        assert!(!dest.join("junk").exists());
        assert_eq!(fs::read_to_string(dest.join("f")).unwrap(), "1");
    }
}
