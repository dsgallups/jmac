//! Process classes (ARCHITECTURE §7.4 step 9) and the attribution of processes to a prefix
//! (§7.5 sweep step 2), from what [`crate::os::Os`] reads.
//!
//! - **Class** comes from the executable name in the argv, which Wine rewrites to the Windows
//!   command line (`C:\windows\system32\services.exe`). Membership never comes from `WINEPREFIX`:
//!   a Wine client's environment is not readable (CC-0R1-3).
//! - **Membership** (in this order): a pid recorded at spawn with its start time; an executable
//!   inside one of the prefix's shim bundles; a cwd inside `<prefix>/` for a Wine process (a
//!   Windows exe in the argv, a wineserver or a mapped Wine image; Wine's helpers run in
//!   `drive_c/windows[/system32]`, a user's shell there is not attributed); a cwd equal to the prefix's server directory (the wineserver);
//!   a mapping of a file in the prefix's server directory (`tmpmap-*`, which every client of that
//!   server maps: the server connection, measured for CC-0R1-3).
//! - **Runtime-only candidates**: a process that maps the runtime's `ntdll.so` (or is its
//!   `wineserver`) but matches none of the above is reported, never killed (the CC-0R1-3
//!   decision, `docs/design/interfaces/wtm-supervisor.md`).

use crate::os::{ProcInfo, same_start};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use wtm_model::Linger;

/// The §7.4 step 9 classes. Session end and drain are decided by class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExeClass {
    /// wineserver, services, explorer, winedevice, plugplay, svchost, rpcss, conhost, and the
    /// supervisor's own tools (wineboot, winedbg, reg, taskkill).
    System,
    /// steam, steamwebhelper, steamservice, gameoverlayui.
    Steam,
    /// Everything else.
    Game,
}

impl ExeClass {
    pub fn key(self) -> &'static str {
        match self {
            ExeClass::System => "system",
            ExeClass::Steam => "steam",
            ExeClass::Game => "game",
        }
    }
}

const SYSTEM_EXES: [&str; 12] = [
    "services.exe",
    "explorer.exe",
    "winedevice.exe",
    "plugplay.exe",
    "svchost.exe",
    "rpcss.exe",
    "conhost.exe",
    "wineboot.exe",
    "winedbg.exe",
    "reg.exe",
    "taskkill.exe",
    "start.exe",
];
const STEAM_EXES: [&str; 5] = [
    "steam.exe",
    "steamwebhelper.exe",
    "steamservice.exe",
    "gameoverlayui.exe",
    "gameoverlayui64.exe",
];

/// The Windows executable path in an argument string: the first token that starts with a drive
/// letter (`C:\…`), up to and including the `.exe` that closes the path (case-insensitive; the
/// path may contain spaces, and a directory may end in `.exe`).
pub fn windows_exe(args: &str) -> Option<&str> {
    let b = args.as_bytes();
    let mut i = 0;
    while i + 2 < b.len() {
        let at_token = i == 0 || b[i - 1] == b' ' || b[i - 1] == b'"';
        if at_token && b[i].is_ascii_alphabetic() && b[i + 1] == b':' && b[i + 2] == b'\\' {
            let rest = &args[i..];
            let lower = rest.to_ascii_lowercase();
            let end = wtm_sys::procinfo::exe_end(&lower)
                .unwrap_or_else(|| rest.find(' ').unwrap_or(rest.len()));
            return Some(&rest[..end]);
        }
        i += 1;
    }
    None
}

/// The last component of a Windows or Unix path.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Whether a file name is a wineserver's.
fn wineserver_name(name: &str) -> bool {
    name == "wineserver" || name.ends_with("-wineserver") || name == "fake-wineserver"
}

/// Whether the argument string is a wineserver's (`…/wineserver -f -p3`).
///
/// The argv is joined with spaces, and the executable's path may hold spaces itself: every data
/// root lives under `~/Library/Application Support/` (WP-3.2: the first space-separated token
/// was taken as the executable, so a product wineserver's argv read as `…/Application`, the
/// server was game-class, and a session followed it as a launcher hand-off until it exited; in
/// the Steam prefix, as long as the client ran). So each prefix of the argv that ends before a
/// space (or at its end) is a candidate executable: one whose file name is a wineserver's
/// counts when it has no space (a plain path) or names an existing file.
pub fn is_wineserver(args: &str) -> bool {
    let ends = args
        .match_indices(' ')
        .map(|(i, _)| i)
        .chain(std::iter::once(args.len()));
    for end in ends {
        let exe = &args[..end];
        if wineserver_name(file_name(exe)) {
            return !exe.contains(' ') || Path::new(exe).is_file();
        }
    }
    false
}

/// The linger a wineserver was started with (`… -p30`): what a server another process started
/// (`game warm`, then a CLI `run`) was told, which only its argv still says. `None` for an argv
/// without one (`wineserver` alone lingers by Wine's default).
pub fn server_linger(args: &str) -> Option<Linger> {
    args.split(' ')
        .rev()
        .find_map(|a| a.strip_prefix("-p")?.parse().ok())
        .map(Linger)
}

/// The class of a process from its (rewritten) argv.
pub fn class_of(args: &str) -> ExeClass {
    if is_wineserver(args) {
        return ExeClass::System;
    }
    let Some(exe) = windows_exe(args) else {
        return ExeClass::Game;
    };
    let name = file_name(exe).to_ascii_lowercase();
    if SYSTEM_EXES.contains(&name.as_str()) {
        ExeClass::System
    } else if STEAM_EXES.contains(&name.as_str()) {
        ExeClass::Steam
    } else {
        ExeClass::Game
    }
}

/// The wineserver directory of a prefix: `/private/tmp/.wine-<uid>/server-<dev hex>-<ino hex>`,
/// from the `WINEPREFIX` directory's device and inode (as Wine computes it).
pub fn server_dir(pfx: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(pfx).ok()?;
    Some(PathBuf::from(format!(
        "/private/tmp/.wine-{}/server-{:x}-{:x}",
        m.uid(),
        m.dev(),
        m.ino()
    )))
}

/// Whether a mapped path is a Wine image (`…/ntdll.so` or `…/wineserver`).
pub fn is_wine_image(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.ends_with("/ntdll.so") || s.ends_with("/wineserver")
}

/// Whether a process is Wine's: a Windows executable in its (rewritten) argv, a wineserver, or a
/// mapped Wine image (`ntdll.so`, `wineserver`).
fn is_wine_process(p: &ProcInfo, maps: &[PathBuf]) -> bool {
    windows_exe(&p.args).is_some()
        || is_wineserver(&p.args)
        || maps.iter().any(|m| is_wine_image(m))
}

/// Why a process belongs to a prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    RecordedPid,
    ShimExe,
    CwdInPrefix,
    ServerDir,
    ServerMapping,
    /// Maps the runtime's `ntdll.so` or is its wineserver, and nothing else ties it to a prefix:
    /// reported, never killed (CC-0R1-3).
    RuntimeOnly,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Reason::RecordedPid => "recorded-pid",
            Reason::ShimExe => "shim-exe",
            Reason::CwdInPrefix => "cwd-in-prefix",
            Reason::ServerDir => "server-dir",
            Reason::ServerMapping => "server-mapping",
            Reason::RuntimeOnly => "runtime-only",
        }
    }
}

/// One process attributed to a prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attributed {
    pub pid: i32,
    pub pgid: i32,
    pub start_time: u64,
    pub reason: Reason,
    pub class: ExeClass,
    pub args: String,
}

/// What a prefix looks like to the sweep.
#[derive(Debug, Clone, Default)]
pub struct PrefixScope {
    /// The `WINEPREFIX` (canonical).
    pub pfx: PathBuf,
    pub server_dir: Option<PathBuf>,
    pub shim_bundles: Vec<PathBuf>,
    /// The runtime root (canonical), for runtime-only candidates.
    pub runtime_root: Option<PathBuf>,
    /// Pids recorded at spawn, with their start times.
    pub recorded: BTreeMap<i32, u64>,
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

impl PrefixScope {
    pub fn new(pfx: &Path) -> PrefixScope {
        PrefixScope {
            server_dir: server_dir(pfx),
            pfx: canonical(pfx),
            ..PrefixScope::default()
        }
    }

    pub fn with_runtime(mut self, root: &Path) -> PrefixScope {
        self.runtime_root = Some(canonical(root));
        self
    }

    pub fn with_shim(mut self, bundle: &Path) -> PrefixScope {
        self.shim_bundles.push(canonical(bundle));
        self
    }

    pub fn record(&mut self, pid: i32, start_time: u64) {
        self.recorded.insert(pid, start_time);
    }
}

/// A snapshot of the machine's processes for attribution.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub procs: BTreeMap<i32, ProcInfo>,
    pub cwds: BTreeMap<i32, PathBuf>,
    /// Every mapped file per pid (`txt`; the first is the executable).
    pub maps: BTreeMap<i32, Vec<PathBuf>>,
}

impl Snapshot {
    pub fn new(
        procs: Vec<ProcInfo>,
        cwds: Vec<(i32, PathBuf)>,
        maps: Vec<(i32, PathBuf)>,
    ) -> Snapshot {
        let mut m: BTreeMap<i32, Vec<PathBuf>> = BTreeMap::new();
        for (pid, p) in maps {
            m.entry(pid).or_default().push(p);
        }
        Snapshot {
            procs: procs.into_iter().map(|p| (p.pid, p)).collect(),
            cwds: cwds.into_iter().collect(),
            maps: m,
        }
    }

    /// The live (non-zombie) processes attributed to `scope`, `me` excluded.
    pub fn attribute(&self, scope: &PrefixScope, me: i32) -> Vec<Attributed> {
        let mut out = Vec::new();
        for (pid, p) in &self.procs {
            if *pid == me || p.zombie {
                continue;
            }
            if let Some(reason) = self.reason(scope, p) {
                out.push(Attributed {
                    pid: *pid,
                    pgid: p.pgid,
                    start_time: p.start_time,
                    reason,
                    class: class_of(&p.args),
                    args: p.args.clone(),
                });
            }
        }
        out
    }

    fn reason(&self, scope: &PrefixScope, p: &ProcInfo) -> Option<Reason> {
        if scope
            .recorded
            .get(&p.pid)
            .is_some_and(|t| same_start(*t, p.start_time))
        {
            return Some(Reason::RecordedPid);
        }
        let maps = self.maps.get(&p.pid).map(Vec::as_slice).unwrap_or(&[]);
        if let Some(exe) = maps.first()
            && scope.shim_bundles.iter().any(|b| exe.starts_with(b))
        {
            return Some(Reason::ShimExe);
        }
        if let Some(cwd) = self.cwds.get(&p.pid) {
            if scope.server_dir.as_deref() == Some(cwd.as_path()) {
                return Some(Reason::ServerDir);
            }
            // A cwd inside the prefix counts only for a Wine process (a Windows exe in its
            // rewritten argv, a wineserver, or a Wine image mapped): a user's shell `cd`'d into
            // `drive_c` is not the prefix's to sweep, and no session waits on it.
            if cwd.starts_with(&scope.pfx) && is_wine_process(p, maps) {
                return Some(Reason::CwdInPrefix);
            }
        }
        if let Some(sd) = &scope.server_dir
            && maps.iter().any(|m| m.starts_with(sd))
        {
            return Some(Reason::ServerMapping);
        }
        if let Some(root) = &scope.runtime_root
            && maps.iter().any(|m| m.starts_with(root) && is_wine_image(m))
        {
            return Some(Reason::RuntimeOnly);
        }
        None
    }

    /// Every process that maps a Wine image (`ntdll.so`, `wineserver`) under `scope` (the R27
    /// quiet check: no Wine image under the lock's directory), `me` excluded.
    pub fn wine_images_under(&self, scope: &Path, me: i32) -> BTreeSet<i32> {
        let scope = canonical(scope);
        self.maps
            .iter()
            .filter(|(pid, maps)| {
                **pid != me
                    && self.procs.get(pid).is_some_and(|p| !p.zombie)
                    && maps
                        .iter()
                        .any(|m| is_wine_image(m) && m.starts_with(&scope))
            })
            .map(|(pid, _)| *pid)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, args: &str) -> ProcInfo {
        ProcInfo {
            pid,
            ppid: 1,
            pgid: pid,
            start_time: 5_000_000,
            zombie: false,
            args: args.into(),
        }
    }

    #[test]
    fn classes_follow_the_rewritten_argv() {
        assert_eq!(
            class_of("C:\\windows\\system32\\services.exe"),
            ExeClass::System
        );
        assert_eq!(
            class_of("C:\\windows\\system32\\svchost.exe -k LocalServiceNetworkRestricted"),
            ExeClass::System
        );
        assert_eq!(
            class_of("C:\\windows\\explorer.exe /desktop"),
            ExeClass::System
        );
        assert_eq!(
            class_of("C:\\Program Files (x86)\\Steam\\steam.exe -silent"),
            ExeClass::Steam
        );
        assert_eq!(
            class_of(
                "C:\\Program Files (x86)\\Steam\\bin\\cef\\cef.win7x64\\steamwebhelper.exe --type=gpu"
            ),
            ExeClass::Steam
        );
        // The client's launch alias: a directory that ends in `.exe`.
        assert_eq!(
            class_of("C:\\Tools\\Launcher.exe\\steam.exe -silent"),
            ExeClass::Steam
        );
        assert_eq!(
            class_of("C:\\Tools\\Launcher.exe\\bin\\cef\\cef.win64\\steamwebhelper.exe --type=gpu"),
            ExeClass::Steam
        );
        assert_eq!(
            class_of("D:\\nowindow.exe --interval-ms 500"),
            ExeClass::Game
        );
        assert_eq!(
            class_of("S:\\SteamLibrary\\steamapps\\common\\Game\\Game.exe"),
            ExeClass::Game
        );
        assert_eq!(
            class_of("/x/wswine.bundle/bin/wineserver -f -p3"),
            ExeClass::System
        );
        assert_eq!(class_of("/t/fake-wineserver -f -p3"), ExeClass::System);
        // A data root under "Application Support" (every product root): the path has a space.
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("Application Support/rt/wswine.bundle/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("wineserver"), b"").unwrap();
        let server = format!("{} -f -p30", bin.join("wineserver").display());
        assert!(is_wineserver(&server), "{server}");
        assert_eq!(class_of(&server), ExeClass::System);
        assert!(is_wineserver(&bin.join("wineserver").display().to_string()));
        // A spaced path that is not a file is not taken on its name alone.
        assert!(!is_wineserver("/no such/dir/wineserver -k"));
        assert!(!is_wineserver("/bin/zsh -c wineserver -k"));
        assert_eq!(server_linger(&server), Some(Linger::WARM));
        assert_eq!(server_linger("/t/wineserver -f -p3"), Some(Linger::GAME));
        assert_eq!(server_linger("/t/wineserver -f"), None);
        assert_eq!(server_linger("/t/wineserver -persistent"), None);
        // fake-wine keeps its own argv0 and puts the Windows program second.
        assert_eq!(
            class_of("/t/fake-wine C:\\windows\\system32\\reg.exe query HKCU"),
            ExeClass::System
        );
        assert_eq!(
            class_of("/t/fake-wine C:\\windows\\system32\\fake.exe --fake hang"),
            ExeClass::Game
        );
        assert_eq!(
            windows_exe("x \"C:\\a b\\G.EXE\" -w"),
            Some("C:\\a b\\G.EXE")
        );
        assert_eq!(windows_exe("/bin/sleep 3"), None);
        assert_eq!(file_name("C:\\a\\b.exe"), "b.exe");
    }

    #[test]
    fn attribution_by_pid_cwd_server_dir_mapping_and_shim() {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        std::fs::create_dir_all(pfx.join("drive_c/windows")).unwrap();
        let bundle = d.path().join("shims/g-abc.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        let rt = d.path().join("rt");
        std::fs::create_dir_all(rt.join("lib")).unwrap();
        let mut scope = PrefixScope::new(&pfx).with_runtime(&rt).with_shim(&bundle);
        scope.record(10, 5_400_000);
        let sd = scope.server_dir.clone().unwrap();
        let cpfx = std::fs::canonicalize(&pfx).unwrap();
        let crt = std::fs::canonicalize(&rt).unwrap();
        let cbundle = std::fs::canonicalize(&bundle).unwrap();
        let snap = Snapshot::new(
            vec![
                p(10, "C:\\game.exe"),
                p(11, "C:\\windows\\system32\\services.exe"),
                p(12, "/rt/bin/wineserver -f -p3"),
                p(13, "D:\\launcher-child.exe"),
                p(14, "C:\\elsewhere.exe"),
                p(15, "C:\\shim-game.exe"),
                p(16, "/bin/zsh"),
                ProcInfo {
                    zombie: true,
                    ..p(17, "C:\\windows\\system32\\services.exe")
                },
                ProcInfo {
                    start_time: 99_000_000,
                    ..p(18, "C:\\reused-pid.exe")
                },
                p(19, "-zsh"),
                p(20, "/usr/bin/vim notes.txt"),
            ],
            vec![
                (11, cpfx.join("drive_c/windows")),
                (12, sd.clone()),
                (13, PathBuf::from("/Volumes/Games/Steam/common/X")),
                (14, PathBuf::from("/elsewhere")),
                (16, cpfx.clone()),
                (17, cpfx.join("drive_c/windows")),
                (19, cpfx.join("drive_c")),
                (20, cpfx.join("drive_c/users")),
            ],
            vec![
                (13, PathBuf::from("/x/wine")),
                (13, sd.join("tmpmap-39aef28f")),
                (14, crt.join("lib/ntdll.so")),
                (15, cbundle.join("Contents/MacOS/g")),
            ],
        );
        let mut got: Vec<(i32, Reason)> = snap
            .attribute(&scope, 16)
            .into_iter()
            .map(|a| (a.pid, a.reason))
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                (10, Reason::RecordedPid),
                (11, Reason::CwdInPrefix),
                (12, Reason::ServerDir),
                (13, Reason::ServerMapping),
                (14, Reason::RuntimeOnly),
                (15, Reason::ShimExe),
            ],
            "16 is the sweeper itself, 17 a zombie, 18 a reused pid with another start time, 19 \
             and 20 a user's shell and editor in drive_c (not Wine processes)"
        );
        assert!(snap.wine_images_under(d.path(), 0).contains(&14));
        assert!(
            snap.wine_images_under(Path::new("/nonexistent"), 0)
                .is_empty()
        );
    }
}
