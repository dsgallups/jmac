//! Is a wineserver serving the Steam prefix? (The client is "running" exactly while its prefix's
//! server lives: the Steam prefix runs nothing else, and the server lingers 30 s, §7.2.)
//!
//! Wine's server holds a write record lock on `<server dir>/lock` for its whole life, where the
//! server dir is `/private/tmp/.wine-<uid>/server-<st_dev hex>-<st_ino hex>` of the `WINEPREFIX`.
//! `wineserver -k` finds its target the same way (`fcntl(F_GETLK)`), so this probe never starts or
//! touches a Wine process, and needs no process listing (WP-1.4's `procinfo`).
//!
//! The webhelpers' live command lines do need the listing: only there can the client host see
//! that `--in-process-gpu` reached them (§9.6). Wine rewrites a client's argv to its Windows
//! command line, and a webhelper belongs to a prefix by its cwd or its server mapping, never by
//! its environment (`wtm_supervisor::procs`' membership rules, which this crate cannot depend on).

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use wtm_sys::procinfo;

/// The client's CEF host process.
const WEBHELPER_EXE: &str = "steamwebhelper.exe";

/// Finds the wineserver of a prefix and what runs in it.
pub trait ServerProbe: Send + Sync {
    /// The pid of the wineserver serving `pfx` (the `WINEPREFIX`), if one runs.
    fn server(&self, pfx: &Path) -> Option<u32>;

    /// The live command lines of the `steamwebhelper.exe` processes in `pfx`, or `None` from a
    /// probe that cannot see processes (a fake client has none to check).
    fn webhelpers(&self, _pfx: &Path) -> Option<Vec<String>> {
        None
    }
}

/// The product probe (see the module docs).
#[derive(Debug, Clone, Copy, Default)]
pub struct WineServerProbe;

/// `/private/tmp/.wine-<uid>/server-<dev>-<ino>` of a prefix (as Wine computes it).
pub fn server_dir(pfx: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(pfx).ok()?;
    Some(PathBuf::from(format!(
        "/private/tmp/.wine-{}/server-{:x}-{:x}",
        m.uid(),
        m.dev(),
        m.ino()
    )))
}

/// The pid holding a write lock on the first byte of `file` (`fcntl(F_GETLK)`).
pub fn lock_owner(file: &Path) -> Option<u32> {
    use nix::fcntl::{FcntlArg, fcntl};
    use nix::libc;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(file)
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
    u32::try_from(fl.l_pid)
        .ok()
        .filter(|p| *p > 0 && wtm_store::devlock::pid_alive(*p))
}

/// Whether a webhelper belongs to the prefix at `root` (canonical) served from `server`.
fn in_prefix(p: &procinfo::ProcSnapshot, root: &Path, server: Option<&Path>) -> bool {
    p.cwd.as_deref().is_some_and(|c| c.starts_with(root))
        || server.is_some_and(|sd| {
            procinfo::mapped_files(p.info.pid).is_ok_and(|m| m.iter().any(|f| f.starts_with(sd)))
        })
}

impl ServerProbe for WineServerProbe {
    fn server(&self, pfx: &Path) -> Option<u32> {
        lock_owner(&server_dir(pfx)?.join("lock"))
    }

    fn webhelpers(&self, pfx: &Path) -> Option<Vec<String>> {
        let root = std::fs::canonicalize(pfx).ok()?;
        let server = server_dir(pfx);
        let procs = procinfo::snapshot_user(procinfo::current_uid()).ok()?;
        let lines = procs
            .iter()
            .filter(|p| p.exe_name().eq_ignore_ascii_case(WEBHELPER_EXE))
            .filter(|p| in_prefix(p, &root, server.as_deref()))
            .filter_map(|p| Some(p.args.as_ref()?.argv.join(" ")))
            .collect();
        Some(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_probe_finds_no_server_for_an_idle_prefix() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(WineServerProbe.server(t.path()), None);
        assert_eq!(WineServerProbe.server(&t.path().join("missing")), None);
        assert_eq!(WineServerProbe.webhelpers(t.path()), Some(Vec::new()));
        assert_eq!(WineServerProbe.webhelpers(&t.path().join("missing")), None);
        let d = server_dir(t.path()).unwrap();
        assert!(d.starts_with("/private/tmp"));
        assert!(
            d.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("server-")
        );
    }

    #[test]
    fn client_probe_reports_the_holder_of_a_record_lock() {
        // A lock held by a child process (record locks are per process, so our own lock would
        // not show up in F_GETLK).
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("lock");
        std::fs::write(&file, b"").unwrap();
        let ready = t.path().join("ready");
        let script = format!(
            "use Fcntl; open(my $f, '+<', '{}') or die; \
             my $fl = pack('qqiss', 0, 1, 0, F_WRLCK, 0); \
             fcntl($f, F_SETLK, $fl) or die \"lock: $!\"; open(my $r, '>', '{}'); close $r; sleep 20;",
            file.display(),
            ready.display()
        );
        let mut child = std::process::Command::new("/usr/bin/perl")
            .args(["-e", &script])
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while !ready.exists() && start.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let owner = lock_owner(&file);
        let _ = child.kill();
        let _ = child.wait();
        assert!(ready.exists(), "perl did not take the lock");
        assert_eq!(owner, Some(child.id()));
        assert_eq!(lock_owner(&file), None, "released when the holder died");
    }
}
