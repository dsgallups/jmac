//! Free space on a volume (`statfs`), for `ErrorKind::NoSpace` pre-flight checks.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! The Storage preflight (§5 "Storage") compares free space minus a job's estimate against the
//! 5 GB reserve; onboarding refuses a data root that is not on APFS (§5 rule 7); clones need the
//! source and destination on one volume. WP-1.4 confirms this module (contract-changes "WP-0.1"
//! item 5).

use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What `statfs` says about the volume holding a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeSpace {
    /// Bytes available to an unprivileged user (`f_bavail × f_bsize`).
    pub available: u64,
    /// The volume's size in bytes.
    pub total: u64,
    /// `apfs`, `hfs`, `msdos`, …
    pub fs_type: String,
    /// Where the volume is mounted.
    pub mount_point: PathBuf,
}

impl VolumeSpace {
    pub fn is_apfs(&self) -> bool {
        self.fs_type == "apfs"
    }
}

fn cbuf_to_string(chars: &[libc::c_char]) -> Vec<u8> {
    chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect()
}

/// The nearest existing ancestor of `path` (itself if it exists): a preflight for a directory
/// that is about to be created asks about its parent's volume.
pub fn nearest_existing(path: &Path) -> io::Result<PathBuf> {
    let mut p = path;
    loop {
        if std::fs::symlink_metadata(p).is_ok() {
            return Ok(p.to_path_buf());
        }
        p = p.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no existing ancestor of {}", path.display()),
            )
        })?;
    }
}

/// `statfs` on the volume holding `path` (or its nearest existing ancestor).
pub fn volume(path: &Path) -> io::Result<VolumeSpace> {
    let p = nearest_existing(path)?;
    let c = crate::procinfo::cpath(&p)?;
    // SAFETY: statfs is plain data; all-zero is valid.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid path and a valid out-pointer.
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let bsize = u64::from(st.f_bsize);
    Ok(VolumeSpace {
        available: st.f_bavail.saturating_mul(bsize),
        total: st.f_blocks.saturating_mul(bsize),
        fs_type: String::from_utf8_lossy(&cbuf_to_string(&st.f_fstypename)).into_owned(),
        mount_point: PathBuf::from(OsStr::from_bytes(&cbuf_to_string(&st.f_mntonname))),
    })
}

/// Bytes available on the volume holding `path`.
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    volume(path).map(|v| v.available)
}

/// Whether `path`'s volume is APFS (clones work there).
pub fn is_apfs(path: &Path) -> io::Result<bool> {
    volume(path).map(|v| v.is_apfs())
}

/// Whether two existing paths are on the same volume (`st_dev`), so a clone between them works.
pub fn same_volume(a: &Path, b: &Path) -> io::Result<bool> {
    let da = std::fs::metadata(nearest_existing(a)?)?.dev();
    let db = std::fs::metadata(nearest_existing(b)?)?.dev();
    Ok(da == db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temp_volume_is_described() {
        let dir = tempfile::tempdir().unwrap();
        let v = volume(dir.path()).unwrap();
        assert!(
            v.total > 0 && v.available > 0 && v.available <= v.total,
            "{v:?}"
        );
        assert!(v.is_apfs(), "the dev Mac's volumes are APFS: {v:?}");
        assert!(v.mount_point.is_absolute());
        // A path that does not exist yet is answered for its parent.
        let later = dir.path().join("a/b/c");
        assert_eq!(volume(&later).unwrap().mount_point, v.mount_point);
        assert!(same_volume(dir.path(), &later).unwrap());
        // The df(1) view agrees within a small margin (both read statfs).
        let out = std::process::Command::new("/bin/df")
            .args(["-k"])
            .arg(dir.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let avail_k: u64 = text
            .lines()
            .nth(1)
            .and_then(|l| l.split_whitespace().nth(3))
            .and_then(|s| s.parse().ok())
            .unwrap();
        let diff = (avail_k * 1024).abs_diff(v.available);
        assert!(
            diff < 512 * 1024 * 1024,
            "df {avail_k} KiB vs {}",
            v.available
        );
    }

    #[test]
    fn devfs_is_another_volume() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!same_volume(dir.path(), Path::new("/dev")).unwrap());
        assert_eq!(volume(Path::new("/dev")).unwrap().fs_type, "devfs");
    }
}
