//! Is a wineserver serving a prefix? Wine's own answer: the process holding the record lock on
//! `<server dir>/lock`, where the server dir is `/private/tmp/.wine-<uid>/server-<dev>-<inode>` of
//! the prefix directory (how `wineserver -k` finds the server it kills). Offline hive edits and
//! snapshots refuse while one does (§9.3, §9.5).

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// `/private/tmp/.wine-<uid>/server-<dev>-<inode>` of `pfx`, when `pfx` exists.
pub fn server_dir(pfx: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(pfx).ok()?;
    Some(PathBuf::from(format!(
        "/private/tmp/.wine-{}/server-{:x}-{:x}",
        m.uid(),
        m.dev(),
        m.ino()
    )))
}

/// The pid of the wineserver serving `pfx`, if one runs.
pub fn server_pid(pfx: &Path) -> Option<u32> {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    let lock = server_dir(pfx)?.join("lock");
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock)
        .ok()?;
    let mut fl = libc::flock {
        l_start: 0,
        l_len: 1,
        l_pid: 0,
        l_type: libc::F_WRLCK,
        l_whence: libc::c_short::try_from(libc::SEEK_SET).ok()?,
    };
    fcntl(&f, FcntlArg::F_GETLK(&mut fl)).ok()?;
    if fl.l_type == libc::F_UNLCK {
        return None;
    }
    u32::try_from(fl.l_pid).ok().filter(|p| *p > 0)
}

/// Whether a wineserver serves `pfx`.
pub fn server_running(pfx: &Path) -> bool {
    server_pid(pfx).is_some()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A child process that holds the record lock of `pfx`'s server dir, so [`server_running`]
    /// reads `true` until the guard drops (it kills the child and removes the dir).
    pub(crate) struct HeldServer {
        child: std::process::Child,
        dir: PathBuf,
    }

    impl Drop for HeldServer {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub(crate) fn hold_server_lock(pfx: &Path) -> HeldServer {
        let dir = server_dir(pfx).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("lock");
        std::fs::write(&lock, b"").unwrap();
        let mut child = std::process::Command::new("/usr/bin/perl")
            .arg("-e")
            .arg(
                r#"use Fcntl; open(my $f, "+<", $ARGV[0]) or die; my $l = pack("qqiss", 0, 1, 0, F_WRLCK, SEEK_SET); fcntl($f, F_SETLK, $l) or die "lock: $!"; print "locked\n"; $| = 1; sleep 60;"#,
            )
            .arg(&lock)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Read as _;
        let mut buf = [0u8; 7];
        child.stdout.as_mut().unwrap().read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"locked\n");
        HeldServer { child, dir }
    }

    #[test]
    fn a_prefix_without_a_server_reports_none() {
        let d = tempfile::tempdir().unwrap();
        assert!(!server_running(d.path()));
        assert!(
            server_dir(d.path())
                .unwrap()
                .to_string_lossy()
                .starts_with("/private/tmp/.wine-")
        );
        assert!(server_dir(&d.path().join("missing")).is_none());
    }

    /// Fake Wine's opt-in server lock (`wtm_testkit::fakewine::SERVER_LOCK_FILE`) is taken in
    /// the directory this module reads, so [`server_running`] sees a fake server that holds it.
    #[test]
    fn fake_wine_names_the_same_server_dir() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            wtm_testkit::fakewine::server_dir(d.path()),
            server_dir(d.path())
        );
        assert_eq!(
            wtm_testkit::fakewine::server_dir(&d.path().join("missing")),
            None
        );
    }

    /// A process holding the record lock of the prefix's server dir is its server.
    #[test]
    fn the_lock_holder_is_the_server() {
        let d = tempfile::tempdir().unwrap();
        let dir = server_dir(d.path()).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("lock");
        std::fs::write(&lock, b"").unwrap();
        // perl holds an F_SETLK write lock on byte 0 for a while (a child, so F_GETLK sees it).
        let mut child = std::process::Command::new("/usr/bin/perl")
            .arg("-e")
            .arg(
                r#"use Fcntl; open(my $f, "+<", $ARGV[0]) or die; my $l = pack("qqiss", 0, 1, 0, F_WRLCK, SEEK_SET); fcntl($f, F_SETLK, $l) or die "lock: $!"; print "locked\n"; $| = 1; sleep 30;"#,
            )
            .arg(&lock)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = String::new();
        use std::io::Read as _;
        let mut buf = [0u8; 7];
        child.stdout.as_mut().unwrap().read_exact(&mut buf).unwrap();
        out.push_str(std::str::from_utf8(&buf).unwrap());
        assert_eq!(out, "locked\n");
        let pid = server_pid(d.path());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(pid, Some(child.id()));
    }
}
