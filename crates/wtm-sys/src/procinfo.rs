//! `proc_pidinfo`, `KERN_PROCARGS2`, process listing and `kern.boottime`.
//!
//! Owner: WP-1.4 (Platform). Pre-declared empty by WP-0.1.
//!
//! What the §7.5 sweep and the §7.4 session end read about a process [M WP-0R.1, CC-0R1-3]:
//!
//! - [`info`]: parent, process group, user, start time (`PROC_PIDTBSDINFO`). A [`ProcRef`]
//!   (pid + start time) is what re-adoption compares, so a reused pid never matches.
//! - [`path`]: the executable (`proc_pidpath`); a DirectShim game's lies inside its shim bundle.
//! - [`cwd`]: the working directory (`PROC_PIDVNODEPATHINFO`); Wine's helpers run inside the
//!   prefix, the wineserver in `/private/tmp/.wine-<uid>/server-<dev>-<ino>`.
//! - [`args`]: argv and env (`KERN_PROCARGS2`). Wine rewrites a client's argv to its Windows
//!   command line and the env strings are lost with it, so the env is readable only for processes
//!   that keep their argv area (an explicitly started wineserver); never attribute by `WINEPREFIX`.
//! - [`mapped_files`]: the files a process maps (`PROC_PIDREGIONPATHINFO`), so "maps that
//!   runtime's `ntdll.so`" needs no `lsof`.
//!
//! Host facts that come from `sysctl` live here too: [`boot_time`] (the dev lock's staleness
//! rule, §19), [`os_version`]/[`os_build`] (`HostFacts.macos`, `macos_build`) and
//! [`is_translated`].

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wtm_model::{MacVersion, ProcRef};

pub(crate) fn cpath(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))
}

fn last_err() -> io::Error {
    io::Error::last_os_error()
}

fn c_chars_to_string(chars: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Microseconds since the epoch, now.
pub fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// What `PROC_PIDTBSDINFO` says about a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub uid: u32,
    /// Microseconds since the epoch.
    pub start_time: u64,
    /// The kernel's short name (up to 32 bytes of the executable's file name).
    pub name: String,
    /// Exited but not yet reaped.
    pub zombie: bool,
}

impl ProcInfo {
    pub fn proc_ref(&self) -> ProcRef {
        ProcRef {
            pid: self.pid,
            start_time: self.start_time,
        }
    }
}

/// `proc_pidinfo(PROC_PIDTBSDINFO)`. `ESRCH` when there is no such process; `EPERM` for another
/// user's process.
pub fn info(pid: i32) -> io::Result<ProcInfo> {
    // SAFETY: proc_bsdinfo is plain old data; all-zero is a valid value.
    let mut bi: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is exactly `size` bytes and writable.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut bi as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if n <= 0 {
        let e = last_err();
        return Err(if e.raw_os_error() == Some(0) {
            io::Error::from_raw_os_error(libc::ESRCH)
        } else {
            e
        });
    }
    if n < size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short proc_bsdinfo",
        ));
    }
    let name = {
        let long = c_chars_to_string(&bi.pbi_name);
        if long.is_empty() {
            c_chars_to_string(&bi.pbi_comm)
        } else {
            long
        }
    };
    Ok(ProcInfo {
        pid: i32::try_from(bi.pbi_pid).unwrap_or(pid),
        ppid: i32::try_from(bi.pbi_ppid).unwrap_or(0),
        pgid: i32::try_from(bi.pbi_pgid).unwrap_or(0),
        uid: bi.pbi_uid,
        start_time: bi
            .pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(bi.pbi_start_tvusec),
        name,
        zombie: bi.pbi_status == libc::SZOMB,
    })
}

/// The pid with its start time (§7.4 step 6).
pub fn proc_ref(pid: i32) -> io::Result<ProcRef> {
    info(pid).map(|i| i.proc_ref())
}

/// Whether the process `r` names is still the same, live (not zombie) process: a reused pid has
/// another start time.
pub fn is_same_process(r: &ProcRef) -> bool {
    info(r.pid).is_ok_and(|i| !i.zombie && i.start_time == r.start_time)
}

/// Whether `pid` exists (zombies included).
pub fn exists(pid: i32) -> bool {
    match info(pid) {
        Ok(_) => true,
        Err(e) => e.raw_os_error() == Some(libc::EPERM),
    }
}

/// The executable's path (`proc_pidpath`).
pub fn path(pid: i32) -> io::Result<PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` is writable for its full length, which is passed.
    let n = unsafe {
        libc::proc_pidpath(
            pid,
            buf.as_mut_ptr().cast(),
            u32::try_from(buf.len()).unwrap_or(4096),
        )
    };
    if n <= 0 {
        return Err(last_err());
    }
    buf.truncate(usize::try_from(n).unwrap_or(0));
    Ok(PathBuf::from(OsStr::from_bytes(&buf)))
}

/// The working directory (`PROC_PIDVNODEPATHINFO`, `pvi_cdir`).
pub fn cwd(pid: i32) -> io::Result<PathBuf> {
    // SAFETY: plain old data; all-zero is valid.
    let mut vi: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: the buffer is exactly `size` bytes and writable.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut vi as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if n <= 0 {
        return Err(last_err());
    }
    let flat: Vec<libc::c_char> = vi.pvi_cdir.vip_path.iter().flatten().copied().collect();
    let bytes: Vec<u8> = flat
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    if bytes.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no cwd"));
    }
    Ok(PathBuf::from(OsStr::from_bytes(&bytes)))
}

/// A process's argument area (`KERN_PROCARGS2`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcArgs {
    /// The path the process was exec'd with.
    pub exec_path: String,
    /// argv, as the process now shows it (Wine: the Windows command line).
    pub argv: Vec<String>,
    /// `KEY=value` strings; empty for Wine clients (CC-0R1-3).
    pub env: Vec<String>,
}

impl ProcArgs {
    /// The value of `key` in the readable env.
    pub fn env_var(&self, key: &str) -> Option<&str> {
        self.env.iter().find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == key).then_some(v)
        })
    }
}

/// Parses a `KERN_PROCARGS2` buffer: `int argc`, the exec path, NUL padding, `argc` strings, then
/// env strings up to the first empty string.
pub fn parse_procargs2(buf: &[u8]) -> Option<ProcArgs> {
    let (argc_bytes, rest) = buf.split_at_checked(4)?;
    let argc = i32::from_ne_bytes(argc_bytes.try_into().ok()?);
    let argc = usize::try_from(argc).ok()?;
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let exec_path = lossy(&rest[..end]);
    let mut i = end;
    while i < rest.len() && rest[i] == 0 {
        i += 1;
    }
    let mut strings = rest[i.min(rest.len())..].split(|&b| b == 0);
    let mut argv = Vec::with_capacity(argc);
    for _ in 0..argc {
        match strings.next() {
            Some(s) => argv.push(lossy(s)),
            None => break,
        }
    }
    let mut env = Vec::new();
    for s in strings {
        if s.is_empty() {
            break;
        }
        env.push(lossy(s));
    }
    Some(ProcArgs {
        exec_path,
        argv,
        env,
    })
}

/// `sysctl(KERN_PROCARGS2)` for `pid`.
pub fn args(pid: i32) -> io::Result<ProcArgs> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: a size query (null buffer) on a valid mib.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc < 0 {
        return Err(last_err());
    }
    let mut buf = vec![0u8; size.max(4)];
    let mut len: libc::size_t = buf.len();
    // SAFETY: `buf` is writable for `len` bytes.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc < 0 {
        return Err(last_err());
    }
    buf.truncate(len);
    parse_procargs2(&buf).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed KERN_PROCARGS2 buffer",
        )
    })
}

/// Where the exe ends in a lowercased Windows command line: just past the first `.exe` that closes
/// a path (end of string, a space or a quote). A directory may end in `.exe` too: the Steam
/// client runs from `C:\Tools\Launcher.exe\`.
pub fn exe_end(lower: &str) -> Option<usize> {
    lower
        .match_indices(".exe")
        .map(|(i, _)| i + 4)
        .find(|&e| matches!(lower.as_bytes().get(e), None | Some(b' ' | b'"')))
}

/// The last component of an argv\[0\], Unix or Windows (`C:\windows\system32\services.exe` →
/// `services.exe`): the name a process class is decided by (§7.4 step 9).
pub fn exe_name(argv0: &str) -> &str {
    if argv0.contains('\\') {
        // A Windows path, possibly a whole command line in one string: arguments after the exe
        // may hold `\` or `/` of their own.
        let lower = argv0.to_ascii_lowercase();
        let head = match exe_end(&lower) {
            Some(e) => &argv0[..e],
            None => argv0.split(' ').next().unwrap_or(argv0),
        };
        head.rsplit('\\').next().unwrap_or(head)
    } else {
        argv0.rsplit('/').next().unwrap_or(argv0)
    }
}

/// Every pid on the machine (`proc_listallpids`).
pub fn all_pids() -> io::Result<Vec<i32>> {
    // SAFETY: a count query with a null buffer.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n < 0 {
        return Err(last_err());
    }
    let mut cap = usize::try_from(n).unwrap_or(0) + 64;
    loop {
        let mut buf = vec![0i32; cap];
        let bytes =
            libc::c_int::try_from(cap * std::mem::size_of::<i32>()).unwrap_or(libc::c_int::MAX);
        // SAFETY: `buf` holds `cap` pids, i.e. `bytes` bytes.
        let got = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast(), bytes) };
        if got < 0 {
            return Err(last_err());
        }
        let got = usize::try_from(got).unwrap_or(0);
        if got < cap {
            buf.truncate(got);
            buf.retain(|&p| p > 0);
            buf.sort_unstable();
            return Ok(buf);
        }
        cap *= 2;
    }
}

// `struct proc_regioninfo` and `struct proc_regionwithpathinfo` (sys/proc_info.h); libc does not
// bind them.
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcRegionInfo {
    pri_protection: u32,
    pri_max_protection: u32,
    pri_inheritance: u32,
    pri_flags: u32,
    pri_offset: u64,
    pri_behavior: u32,
    pri_user_wired_count: u32,
    pri_user_tag: u32,
    pri_pages_resident: u32,
    pri_pages_shared_now_private: u32,
    pri_pages_swapped_out: u32,
    pri_pages_dirtied: u32,
    pri_ref_count: u32,
    pri_shadow_depth: u32,
    pri_share_mode: u32,
    pri_private_pages_resident: u32,
    pri_shared_pages_resident: u32,
    pri_obj_id: u32,
    pri_depth: u32,
    pri_address: u64,
    pri_size: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcRegionWithPathInfo {
    prp_prinfo: ProcRegionInfo,
    prp_vip: libc::vnode_info_path,
}

const PROC_PIDREGIONPATHINFO: libc::c_int = 8;
/// Like `PROC_PIDREGIONPATHINFO`, but skips regions not backed by a vnode (what `lsof` uses).
const PROC_PIDREGIONPATHINFO2: libc::c_int = 22;

fn region_at(pid: i32, flavor: libc::c_int, addr: u64) -> io::Result<Option<(u64, u64, PathBuf)>> {
    // SAFETY: plain old data; all-zero is valid.
    let mut r: ProcRegionWithPathInfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<ProcRegionWithPathInfo>() as libc::c_int;
    // SAFETY: the buffer is exactly `size` bytes and writable.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            flavor,
            addr,
            (&mut r as *mut ProcRegionWithPathInfo).cast(),
            size,
        )
    };
    if n <= 0 {
        let e = last_err();
        if addr == 0 {
            // The first lookup decides whether the process (and the flavor) can be read at all.
            return Err(match e.raw_os_error() {
                Some(0) | None => io::Error::from_raw_os_error(libc::ESRCH),
                _ => e,
            });
        }
        // No region at or above `addr` (or the process exited mid-walk): the end of the walk.
        return match e.raw_os_error() {
            Some(libc::EPERM) => Err(e),
            _ => Ok(None),
        };
    }
    let flat: Vec<libc::c_char> = r.prp_vip.vip_path.iter().flatten().copied().collect();
    let bytes: Vec<u8> = flat
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    Ok(Some((
        r.prp_prinfo.pri_address,
        r.prp_prinfo.pri_size,
        PathBuf::from(OsStr::from_bytes(&bytes)),
    )))
}

/// The files `pid` maps (its executable, dylibs, `dlopen`ed `.so`s such as Wine's `ntdll.so`).
/// Files inside the dyld shared cache show as the cache itself.
pub fn mapped_files(pid: i32) -> io::Result<BTreeSet<PathBuf>> {
    let mut out = BTreeSet::new();
    let mut flavor = PROC_PIDREGIONPATHINFO2;
    let mut addr: u64 = 0;
    // A bounded walk: no process has a million regions.
    for _ in 0..1_000_000 {
        let r = match region_at(pid, flavor, addr) {
            // A kernel without the vnode-only flavor: walk every region instead.
            Err(e)
                if flavor == PROC_PIDREGIONPATHINFO2
                    && matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP)) =>
            {
                flavor = PROC_PIDREGIONPATHINFO;
                continue;
            }
            r => r?,
        };
        let Some((start, size, path)) = r else {
            break;
        };
        if !path.as_os_str().is_empty() {
            out.insert(path);
        }
        let next = start.saturating_add(size.max(1));
        if next <= addr {
            break;
        }
        addr = next;
    }
    Ok(out)
}

/// Whether `pid` maps `file` (compared by path; pass the canonical path of the file).
pub fn maps_file(pid: i32, file: &Path) -> io::Result<bool> {
    Ok(mapped_files(pid)?.iter().any(|p| p == file))
}

/// Everything the sweep reads about one process, best effort: a field the kernel refuses is
/// `None` (another user's process, or one that exited between the calls).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcSnapshot {
    pub info: ProcInfo,
    pub path: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub args: Option<ProcArgs>,
}

impl ProcSnapshot {
    /// The name a process class is decided by: argv\[0\]'s last component, else the kernel name.
    pub fn exe_name(&self) -> &str {
        self.args
            .as_ref()
            .and_then(|a| a.argv.first())
            .map(|a0| exe_name(a0))
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.info.name)
    }
}

/// A [`ProcSnapshot`] of `pid`; `None` if it is gone.
pub fn snapshot(pid: i32) -> Option<ProcSnapshot> {
    let info = info(pid).ok()?;
    Some(ProcSnapshot {
        path: path(pid).ok(),
        cwd: cwd(pid).ok(),
        args: args(pid).ok(),
        info,
    })
}

/// Snapshots of every live process of `uid` (the sweep only ever looks at our own user's).
pub fn snapshot_user(uid: u32) -> io::Result<Vec<ProcSnapshot>> {
    Ok(all_pids()?
        .into_iter()
        .filter_map(|pid| {
            let i = info(pid).ok()?;
            (i.uid == uid && !i.zombie).then(|| snapshot(pid)).flatten()
        })
        .collect())
}

/// The calling process's real uid.
pub fn current_uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

fn sysctl_raw(name: &str) -> io::Result<Vec<u8>> {
    let c = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "sysctl name contains NUL"))?;
    let mut size: libc::size_t = 0;
    // SAFETY: a size query with a null buffer.
    let rc = unsafe {
        libc::sysctlbyname(
            c.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc < 0 {
        return Err(last_err());
    }
    let mut buf = vec![0u8; size];
    let mut len = size;
    // SAFETY: `buf` is writable for `len` bytes.
    let rc = unsafe {
        libc::sysctlbyname(
            c.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc < 0 {
        return Err(last_err());
    }
    buf.truncate(len);
    Ok(buf)
}

pub(crate) fn sysctl_string(name: &str) -> io::Result<String> {
    let b = sysctl_raw(name)?;
    let s = CStr::from_bytes_until_nul(&b)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(&b).into_owned());
    Ok(s)
}

pub(crate) fn sysctl_int(name: &str) -> io::Result<i64> {
    let b = sysctl_raw(name)?;
    match b.len() {
        4 => Ok(i64::from(i32::from_ne_bytes(
            b[..4].try_into().unwrap_or([0; 4]),
        ))),
        8 => Ok(i64::from_ne_bytes(b[..8].try_into().unwrap_or([0; 8]))),
        n => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("sysctl {name}: {n} bytes"),
        )),
    }
}

/// `kern.boottime` (the `struct timeval`, never its text form: CCR-0R.3-1).
pub fn boot_time() -> io::Result<SystemTime> {
    let b = sysctl_raw("kern.boottime")?;
    if b.len() < std::mem::size_of::<libc::timeval>() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "short timeval"));
    }
    // SAFETY: `b` holds at least one timeval; read_unaligned copes with the Vec's alignment.
    let tv: libc::timeval = unsafe { std::ptr::read_unaligned(b.as_ptr().cast()) };
    let secs = u64::try_from(tv.tv_sec).unwrap_or(0);
    let micros = u64::try_from(tv.tv_usec).unwrap_or(0);
    Ok(UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_micros(micros))
}

/// `kern.boottime`'s `tv_sec`: the boot token the dev lock's owner file carries (§19).
pub fn boot_time_secs() -> io::Result<u64> {
    boot_time().map(|t| {
        t.duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    })
}

/// The macOS version (`kern.osproductversion`, e.g. `26.6.2`).
pub fn os_version() -> io::Result<MacVersion> {
    let s = sysctl_string("kern.osproductversion")?;
    s.trim()
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{s:?}: {e:?}")))
}

/// The macOS build (`kern.osversion`, e.g. `25G83`), matched against `catalog/macos.toml`.
pub fn os_build() -> io::Result<String> {
    sysctl_string("kern.osversion").map(|s| s.trim().to_owned())
}

/// Whether this process runs under Rosetta (`sysctl.proc_translated`).
pub fn is_translated() -> bool {
    sysctl_int("sysctl.proc_translated").is_ok_and(|v| v == 1)
}

/// Whether Rosetta 2 is installed (its runtime is present).
pub fn rosetta_installed() -> bool {
    Path::new("/Library/Apple/usr/libexec/oah/libRosettaRuntime").exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn me() -> i32 {
        i32::try_from(std::process::id()).unwrap()
    }

    #[test]
    fn own_process_info() {
        let i = info(me()).unwrap();
        assert_eq!(i.pid, me());
        assert_eq!(i.uid, current_uid());
        assert!(!i.zombie);
        let now = now_micros();
        assert!(i.start_time > 0 && i.start_time <= now, "{i:?}");
        assert!(
            now - i.start_time < 3_600_000_000,
            "started within the hour"
        );
        let r = proc_ref(me()).unwrap();
        assert!(is_same_process(&r));
        let reused = ProcRef {
            pid: r.pid,
            start_time: r.start_time - 1,
        };
        assert!(
            !is_same_process(&reused),
            "another start time is another process"
        );
        assert!(exists(me()));
    }

    /// An ad-hoc signed copy of `/bin/sleep`: the kernel hides the environment of platform
    /// binaries from `KERN_PROCARGS2` (`ps -E` shows none for `/bin/sleep`), not of ad-hoc ones
    /// such as Wine's.
    fn adhoc_sleep(dir: &Path) -> PathBuf {
        let p = dir.join("sleep");
        std::fs::copy("/bin/sleep", &p).unwrap();
        let ok = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&p)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
        std::fs::canonicalize(p).unwrap()
    }

    #[test]
    fn a_child_is_described_completely() {
        let dir = tempfile::tempdir().unwrap();
        let cwd_want = std::fs::canonicalize(dir.path()).unwrap();
        let sleep = adhoc_sleep(&cwd_want);
        let mut child = Command::new(&sleep)
            .arg("5")
            .current_dir(&cwd_want)
            .env_clear()
            .env("WTM_PROBE", "value one")
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        // Give exec a moment (Command::spawn returns once the child has exec'd).
        let i = info(pid).unwrap();
        assert_eq!(i.ppid, me());
        assert_eq!(i.name, "sleep");
        assert_eq!(path(pid).unwrap(), sleep);
        assert_eq!(cwd(pid).unwrap(), cwd_want);
        let a = args(pid).unwrap();
        let s = sleep.to_str().unwrap().to_owned();
        assert_eq!(a.exec_path, s);
        assert_eq!(a.argv, vec![s.clone(), "5".to_owned()]);
        assert_eq!(a.env_var("WTM_PROBE"), Some("value one"));
        let s = snapshot(pid).unwrap();
        assert_eq!(s.exe_name(), "sleep");
        assert!(all_pids().unwrap().contains(&pid));
        let mine = snapshot_user(current_uid()).unwrap();
        assert!(mine.iter().any(|s| s.info.pid == pid));
        let maps = mapped_files(pid).unwrap();
        assert!(maps.contains(&sleep), "{maps:?}");
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(info(pid).is_err());
        assert!(!exists(pid));
    }

    #[test]
    fn own_mappings_include_the_test_binary() {
        let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let maps = mapped_files(me()).unwrap();
        assert!(maps.contains(&exe), "{exe:?} not in {maps:?}");
        assert!(maps_file(me(), &exe).unwrap());
    }

    #[test]
    fn procargs2_parsing() {
        let mut b = Vec::new();
        b.extend_from_slice(&2i32.to_ne_bytes());
        b.extend_from_slice(b"/path/to/wine\0\0\0\0");
        b.extend_from_slice(b"/path/to/wine\0C:\\game.exe\0WINEPREFIX=/p\0HOME=/h\0\0junk\0");
        let a = parse_procargs2(&b).unwrap();
        assert_eq!(a.exec_path, "/path/to/wine");
        assert_eq!(a.argv, vec!["/path/to/wine", "C:\\game.exe"]);
        assert_eq!(a.env, vec!["WINEPREFIX=/p", "HOME=/h"]);
        assert_eq!(a.env_var("WINEPREFIX"), Some("/p"));
        // Wine's rewritten area: one string, no env.
        let mut w = Vec::new();
        w.extend_from_slice(&1i32.to_ne_bytes());
        w.extend_from_slice(
            b"/shim.app/Contents/MacOS/game\0C:\\windows\\system32\\services.exe\0",
        );
        let a = parse_procargs2(&w).unwrap();
        assert_eq!(a.argv, vec!["C:\\windows\\system32\\services.exe"]);
        assert!(a.env.is_empty());
        assert!(parse_procargs2(&[1, 0]).is_none());
    }

    #[test]
    fn exe_names() {
        assert_eq!(
            exe_name("C:\\windows\\system32\\services.exe"),
            "services.exe"
        );
        assert_eq!(
            exe_name("C:\\Program Files (x86)\\Steam\\steam.exe -silent"),
            "steam.exe"
        );
        assert_eq!(
            exe_name("C:\\Tools\\Launcher.exe\\steam.exe -silent"),
            "steam.exe"
        );
        assert_eq!(
            exe_name("C:\\windows\\explorer.exe /desktop"),
            "explorer.exe"
        );
        assert_eq!(exe_name("C:\\Game\\Game.EXE C:\\saves\\a"), "Game.EXE");
        assert_eq!(exe_name("/usr/bin/true"), "true");
        assert_eq!(
            exe_name("/Users/u/Library/Application Support/x/wine"),
            "wine"
        );
        assert_eq!(exe_name("wineserver"), "wineserver");
    }

    #[test]
    fn host_facts() {
        let boot = boot_time_secs().unwrap();
        let out = Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.boottime"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.starts_with(&format!("{{ sec = {boot},")),
            "{text} vs {boot}"
        );
        let v = os_version().unwrap();
        assert!(v >= MacVersion::FLOOR, "{v:?}");
        let sw = Command::new("/usr/bin/sw_vers")
            .arg("-buildVersion")
            .output()
            .unwrap();
        assert_eq!(
            os_build().unwrap(),
            String::from_utf8_lossy(&sw.stdout).trim()
        );
        assert!(!is_translated(), "the test binary is arm64");
    }
}
