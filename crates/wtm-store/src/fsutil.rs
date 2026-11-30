//! Filesystem helpers shared by the store and `wtm-fetch`: atomic writes, tree walks, and the
//! read-only store modes of ARCHITECTURE §5 rule 10.
//!
//! - A committed tree has no write bit anywhere: regular files `0444`, executables `0555`,
//!   directories `0555` ([`make_read_only`]).
//! - Deleting a tree first restores `u+w` on its directories ([`restore_writable`], used by
//!   [`remove_tree`]); file modes do not matter for `unlink`.
//! - Symlinks are never followed: modes are set only on real files and directories.

use crate::error::{IoContext as _, Result, StoreError};
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Mode of a committed regular file.
pub const RO_FILE: u32 = 0o444;
/// Mode of a committed executable or directory.
pub const RO_EXEC: u32 = 0o555;
/// Extraction modes (§8.1 step 5: "modes masked to 0755/0644").
pub const RW_FILE: u32 = 0o644;
pub const RW_EXEC: u32 = 0o755;

/// Seconds since the Unix epoch.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// `secs` (Unix seconds) as UTC RFC 3339, to the second (`2026-11-09T12:00:00Z`).
pub fn rfc3339_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

/// A process-unique temporary name beside `path`.
pub fn temp_sibling(path: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Writes `bytes` to `path` atomically: a temporary sibling, `fsync`, `mode`, `rename`, and an
/// `fsync` of the directory. A reader sees the old file or the new one, never half of it.
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let tmp = temp_sibling(path);
    let res = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .at(&tmp)?;
        f.write_all(bytes).at(&tmp)?;
        f.sync_all().at(&tmp)?;
        fs::set_permissions(&tmp, Permissions::from_mode(mode)).at(&tmp)?;
        fs::rename(&tmp, path).at(path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res?;
    if let Some(dir) = path.parent() {
        fsync_dir(dir)?;
    }
    Ok(())
}

/// `fsync` on a directory, so a rename or create inside it is durable.
pub fn fsync_dir(dir: &Path) -> Result<()> {
    File::open(dir).and_then(|d| d.sync_all()).at(dir)
}

/// One entry below a walked root.
#[derive(Debug, Clone)]
pub struct WalkEntry {
    /// `/`-separated path relative to the root.
    pub rel: String,
    pub path: PathBuf,
    /// `symlink_metadata`: a symlink is reported as a symlink, never followed.
    pub meta: Metadata,
}

impl WalkEntry {
    pub fn is_dir(&self) -> bool {
        self.meta.file_type().is_dir()
    }
    pub fn is_symlink(&self) -> bool {
        self.meta.file_type().is_symlink()
    }
    pub fn is_file(&self) -> bool {
        self.meta.file_type().is_file()
    }
    pub fn mode(&self) -> u32 {
        self.meta.mode() & 0o7777
    }
}

/// Every entry below `root` (not `root` itself), sorted by relative path, without following
/// symlinks. Names that are not UTF-8 are reported as an error: the store never holds them.
pub fn walk(root: &Path) -> Result<Vec<WalkEntry>> {
    let mut out = Vec::new();
    walk_into(root, "", &mut out)?;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn walk_into(dir: &Path, prefix: &str, out: &mut Vec<WalkEntry>) -> Result<()> {
    for entry in fs::read_dir(dir).at(dir)? {
        let entry = entry.at(dir)?;
        let path = entry.path();
        let name = entry
            .file_name()
            .into_string()
            .map_err(|n| StoreError::corrupt(&path, format!("name {n:?} is not UTF-8")))?;
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let meta = fs::symlink_metadata(&path).at(&path)?;
        let is_dir = meta.file_type().is_dir();
        out.push(WalkEntry {
            rel: rel.clone(),
            path: path.clone(),
            meta,
        });
        if is_dir {
            walk_into(&path, &rel, out)?;
        }
    }
    Ok(())
}

/// What [`du`] measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// Sum of the regular-file sizes (logical: an APFS clone counts in full).
    pub bytes: u64,
    pub files: u64,
    /// False when the deadline or `stop` cut the walk short (`bytes` is then a lower bound).
    pub complete: bool,
}

/// The size of everything below `root` for the storage report: never follows links, never
/// crosses into another volume (a mount inside), skips what it cannot read, and stops at
/// `deadline` or when `stop()` says so. A missing `root` is 0 bytes, complete. `skip` names
/// top-level entries of `root` to leave out (`.snapshots` of a prefix).
pub fn du(
    root: &Path,
    skip: &[&str],
    deadline: std::time::Instant,
    stop: &dyn Fn() -> bool,
) -> Usage {
    let mut u = Usage {
        complete: true,
        ..Usage::default()
    };
    let Ok(top) = fs::symlink_metadata(root) else {
        return u;
    };
    if !top.file_type().is_dir() {
        if top.file_type().is_file() {
            u.bytes = top.len();
            u.files = 1;
        }
        return u;
    }
    let dev = top.dev();
    let mut stack = vec![(root.to_path_buf(), true)];
    let mut seen = 0u32;
    while let Some((dir, is_top)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            seen = seen.wrapping_add(1);
            if seen.is_multiple_of(256) && (std::time::Instant::now() >= deadline || stop()) {
                u.complete = false;
                return u;
            }
            if is_top && skip.iter().any(|s| e.file_name() == *s) {
                continue;
            }
            let Ok(m) = fs::symlink_metadata(e.path()) else {
                continue;
            };
            let t = m.file_type();
            if t.is_file() {
                u.bytes = u.bytes.saturating_add(m.len());
                u.files += 1;
            } else if t.is_dir() && m.dev() == dev {
                stack.push((e.path(), false));
            }
        }
    }
    if std::time::Instant::now() >= deadline || stop() {
        u.complete = false;
    }
    u
}

/// The read-only mode for an entry: `0555` for directories and anything executable, else `0444`.
pub fn read_only_mode(is_dir: bool, mode: u32) -> u32 {
    if is_dir || mode & 0o111 != 0 {
        RO_EXEC
    } else {
        RO_FILE
    }
}

/// Removes every write bit below `root` (§5 rule 10). With `include_root`, `root` itself becomes
/// `0555` too; the commit leaves it writable until `receipt.toml` is written.
pub fn make_read_only(root: &Path, include_root: bool) -> Result<()> {
    for e in walk(root)? {
        if e.is_symlink() {
            continue;
        }
        let want = read_only_mode(e.is_dir(), e.mode());
        if e.mode() != want {
            fs::set_permissions(&e.path, Permissions::from_mode(want)).at(&e.path)?;
        }
    }
    if include_root {
        fs::set_permissions(root, Permissions::from_mode(RO_EXEC)).at(root)?;
    }
    Ok(())
}

/// Restores `u+w` on `root` and every directory below it, so the tree can be deleted.
pub fn restore_writable(root: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::io(root, e)),
    };
    if !meta.file_type().is_dir() {
        return Ok(());
    }
    fs::set_permissions(root, Permissions::from_mode((meta.mode() & 0o7777) | 0o700)).at(root)?;
    for e in walk(root)? {
        if e.is_dir() {
            fs::set_permissions(&e.path, Permissions::from_mode(e.mode() | 0o700)).at(&e.path)?;
        }
    }
    Ok(())
}

/// Deletes `path` (a tree, a file or a symlink), restoring `u+w` on directories first. Returns
/// the bytes of regular files removed. A missing path is not an error.
pub fn remove_tree(path: &Path) -> Result<u64> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(StoreError::io(path, e)),
    };
    if !meta.file_type().is_dir() {
        fs::remove_file(path).at(path)?;
        return Ok(if meta.file_type().is_file() {
            meta.len()
        } else {
            0
        });
    }
    let size = tree_size(path)?;
    restore_writable(path)?;
    fs::remove_dir_all(path).at(path)?;
    Ok(size)
}

/// Sum of the regular-file sizes below `root`.
pub fn tree_size(root: &Path) -> Result<u64> {
    Ok(walk(root)?
        .iter()
        .filter(|e| e.is_file())
        .map(|e| e.meta.len())
        .sum())
}

/// Relative paths below `root` (and `.` for `root` itself) that carry a write bit.
pub fn write_bits(root: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let m = fs::symlink_metadata(root).at(root)?;
    if m.mode() & 0o222 != 0 {
        out.push(".".to_owned());
    }
    for e in walk(root)? {
        if !e.is_symlink() && e.mode() & 0o222 != 0 {
            out.push(e.rel);
        }
    }
    Ok(out)
}

/// Creates `dir` and its parents.
pub fn ensure_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).at(dir)
}

/// Removes every entry of `dir` whose file name `keep` does not accept, each with
/// [`remove_tree`] (links are removed, never followed): `(entries removed, bytes freed)`. A
/// missing `dir` removes nothing. The core's `storage purge caches` (§5) runs it on `cache/`.
pub fn purge_children(dir: &Path, keep: &dyn Fn(&str) -> bool) -> Result<(u32, u64)> {
    let (mut removed, mut freed) = (0u32, 0u64);
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(e) => return Err(StoreError::io(dir, e)),
    };
    for e in rd {
        let e = e.at(dir)?;
        if keep(&e.file_name().to_string_lossy()) {
            continue;
        }
        freed = freed.saturating_add(remove_tree(&e.path())?);
        removed = removed.saturating_add(1);
    }
    Ok((removed, freed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_modes_and_restore() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("tree");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/tool"), b"x").unwrap();
        fs::set_permissions(root.join("bin/tool"), Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("data.txt"), b"y").unwrap();
        std::os::unix::fs::symlink("data.txt", root.join("link")).unwrap();

        make_read_only(&root, false).unwrap();
        let mode = |p: &str| fs::symlink_metadata(root.join(p)).unwrap().mode() & 0o7777;
        assert_eq!(mode("bin"), 0o555);
        assert_eq!(mode("bin/tool"), 0o555);
        assert_eq!(mode("data.txt"), 0o444);
        assert_eq!(
            write_bits(&root).unwrap(),
            ["."],
            "root stays writable until the receipt"
        );
        make_read_only(&root, true).unwrap();
        assert!(write_bits(&root).unwrap().is_empty());

        // A read-only tree cannot be deleted as is, but remove_tree restores u+w first.
        assert!(fs::remove_dir_all(&root).is_err());
        assert_eq!(remove_tree(&root).unwrap(), 2);
        assert!(!root.exists());
        assert_eq!(remove_tree(&root).unwrap(), 0, "missing is fine");
    }

    #[test]
    fn atomic_write_replaces_and_sets_the_mode() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("receipt.toml");
        atomic_write(&p, b"one", 0o444).unwrap();
        atomic_write(&p, b"two", 0o444).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o444);
        assert_eq!(
            fs::read_dir(t.path()).unwrap().count(),
            1,
            "no temporary left"
        );
    }

    #[test]
    fn walk_is_sorted_and_does_not_follow_links() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("b/c")).unwrap();
        fs::write(t.path().join("a"), b"").unwrap();
        std::os::unix::fs::symlink("/", t.path().join("b/root")).unwrap();
        let rels: Vec<_> = walk(t.path()).unwrap().into_iter().map(|e| e.rel).collect();
        assert_eq!(rels, ["a", "b", "b/c", "b/root"]);
    }

    #[test]
    fn purge_children_removes_all_but_the_kept_names() {
        let t = tempfile::tempdir().unwrap();
        let cache = t.path().join("cache");
        let outside = t.path().join("outside");
        fs::create_dir_all(cache.join("winetricks/x")).unwrap();
        fs::write(cache.join("winetricks/x/payload"), [0u8; 7]).unwrap();
        fs::write(cache.join("kept.json"), b"{}").unwrap();
        fs::create_dir_all(cache.join("art/by-hash")).unwrap();
        fs::write(cache.join("art/by-hash/a.jpg"), [0u8; 30]).unwrap();
        make_read_only(&cache.join("art"), true).unwrap();
        fs::write(cache.join("update-check.json"), [0u8; 5]).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.me"), [0u8; 100]).unwrap();
        std::os::unix::fs::symlink(&outside, cache.join("link")).unwrap();
        let keep = |n: &str| n == "winetricks" || n == "kept.json";
        assert_eq!(purge_children(&cache, &keep).unwrap(), (3, 35));
        let mut left: Vec<_> = fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["kept.json", "winetricks"]);
        assert!(cache.join("winetricks/x/payload").is_file());
        assert!(outside.join("keep.me").is_file(), "a link is not followed");
        assert_eq!(
            purge_children(&t.path().join("missing"), &keep).unwrap(),
            (0, 0)
        );
    }

    #[test]
    fn rfc3339_is_utc_to_the_second() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc(1_762_689_600), "2025-11-09T12:00:00Z");
        assert_eq!(rfc3339_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339_utc(1_798_761_599), "2026-12-31T23:59:59Z");
    }

    #[test]
    fn du_sums_files_skips_links_and_stops_at_its_deadline() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("a/b")).unwrap();
        fs::create_dir_all(t.path().join(".snapshots/x")).unwrap();
        fs::write(t.path().join("a/one"), [0u8; 10]).unwrap();
        fs::write(t.path().join("a/b/two"), [0u8; 5]).unwrap();
        fs::write(t.path().join(".snapshots/x/big"), [0u8; 100]).unwrap();
        std::os::unix::fs::symlink("/", t.path().join("a/root")).unwrap();
        let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let u = du(t.path(), &[".snapshots"], later, &|| false);
        assert_eq!((u.bytes, u.files, u.complete), (15, 2, true));
        assert_eq!(du(t.path(), &[], later, &|| false).bytes, 115);
        assert_eq!(
            du(&t.path().join("missing"), &[], later, &|| false).bytes,
            0
        );
        let past = std::time::Instant::now();
        assert!(!du(t.path(), &[], past, &|| false).complete);
    }
}
