//! Leaked Wine processes for `wintomac doctor` (ARCHITECTURE §18 "processes", CC-0R1-2, CC-0R1-3).
//!
//! - **What is a Wine process:** a live process that maps an `ntdll.so` or is a `wineserver`
//!   whose image lies under one of the given roots (the data root's installed runtimes; in dev
//!   builds also `$DEV`, where the spike runtimes and `$DEV/it/<run>` live). A Wine client's
//!   `WINEPREFIX` cannot be read and its argv is its Windows command line, so the image is the
//!   evidence (`lsof -d txt`), never `pgrep -f`.
//! - **Attribution** (`leak[i].prefix`, §7.5 step 2 without the recorded pids): a process whose cwd
//!   lies inside a prefix (the directory holding `wintomac-prefix.toml`, found by walking up
//!   from the cwd: helpers run in `pfx/drive_c/windows`), or equals that prefix's wineserver
//!   directory `/private/tmp/.wine-<uid>/server-<dev>-<ino>` (the `wineserver`).
//! - **Live sessions** (§18 "while no session is live"): a process attributed to a prefix a live
//!   session holds, whose pid a live session recorded, or that is in a live session's process
//!   group (the supervisor spawns each game in its own group and journals its pgid: a game's
//!   child process whose cwd is the game's directory on `d:` is the session's too), is not a
//!   leak. Nor is one a live PrefixHost claims (its host claim, sessions or not: the Steam client
//!   host, a template build): by pid or group, or because its cwd lies under, or it maps a file
//!   under, one of the claimed directories (the host's `pfx` and its wineserver directory; a
//!   template being built has no `wintomac-prefix.toml` yet, Wine's helpers `setsid` into their own
//!   groups, and every client of a server maps its `tmpmap-*` files). Everything else is.
//!
//! Owner: WP-1.7 (Team Quality); M0 (Core) landed the first part so the safety rules could run
//! `doctor --leaks` before the full doctor.

use crate::probe::{Probe, SystemProbe};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{CoreError, PrefixId};

/// Deadline of each `lsof` / `ps` probe.
pub const PROBE_DEADLINE: Duration = crate::probe::QUICK;

/// One live Wine process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WineProcess {
    pub pid: u32,
    /// The process name (`ps -o comm`), never its environment.
    pub command: String,
    /// The Wine image that matched (`…/ntdll.so` or `…/wineserver`).
    pub image: String,
}

/// A Wine process no live session accounts for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leak {
    pub process: WineProcess,
    /// The prefix it belongs to, when its cwd says so.
    pub prefix: Option<PrefixId>,
}

/// What live sessions and hosts hold (from the supervisor's journal and host claims).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claims {
    pub prefixes: BTreeSet<PrefixId>,
    pub pids: BTreeSet<u32>,
    /// Live sessions' process groups (the journal's `pgid`).
    pub pgids: BTreeSet<i32>,
    /// Live hosts' `pfx` and wineserver directories: a Wine process whose cwd lies under one, or
    /// that maps a file under one, is claimed.
    pub dirs: Vec<PathBuf>,
}

impl Claims {
    pub fn none() -> Claims {
        Claims::default()
    }

    pub fn is_empty(&self) -> bool {
        self.prefixes.is_empty()
            && self.pids.is_empty()
            && self.pgids.is_empty()
            && self.dirs.is_empty()
    }
}

/// Whether an image path is Wine's (`…/ntdll.so` or `…/wineserver`).
pub fn is_wine_image(path: &str) -> bool {
    path.ends_with("/ntdll.so") || path.ends_with("/wineserver")
}

/// `p<pid>` / `n<path>` records of `lsof -F pn`.
pub fn parse_lsof_pn(out: &str) -> Vec<(u32, String)> {
    let mut v = Vec::new();
    let mut pid = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.trim().parse().ok();
        } else if let (Some(n), Some(p)) = (line.strip_prefix('n'), pid) {
            v.push((p, n.to_owned()));
        }
    }
    v
}

/// `ps -axo pid=,stat=,comm=` → the live (non-zombie) processes: pid → command name.
pub fn parse_ps_live(out: &str) -> BTreeMap<u32, String> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let stat = it.next()?;
            let comm = it.collect::<Vec<_>>().join(" ");
            (!stat.starts_with('Z')).then_some((pid, comm))
        })
        .collect()
}

/// `ps -axo pid=,pgid=` → pid → process group.
pub fn parse_ps_groups(out: &str) -> BTreeMap<u32, i32> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect()
}

/// Whether a process is a system tool that only maps a Wine image (its own executable, `ps`'s
/// `comm`, is a system binary): `ReportCrash` symbolicating a crashed `wineserver`, `spindump`,
/// `sample`. Wine's own processes run a loader or a shim under a data root or `$DEV`, never under
/// these (contract-changes "WP-1.8b", Core answer: a transient `ReportCrash` was counted).
pub fn is_system_tool(command: &str) -> bool {
    ["/System/", "/usr/", "/bin/", "/sbin/", "/Library/Apple/"]
        .iter()
        .any(|p| command.starts_with(p))
}

/// The Wine processes among `images` (from `lsof -d txt`) that are live, are not a system tool
/// ([`is_system_tool`]) and whose image lies under one of `roots` (all of them when `roots` is
/// empty), one entry per pid, sorted.
pub fn select(
    images: &[(u32, String)],
    live: &BTreeMap<u32, String>,
    roots: &[PathBuf],
    me: u32,
) -> Vec<WineProcess> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<WineProcess> = images
        .iter()
        .filter(|(pid, img)| {
            *pid != me
                && is_wine_image(img)
                && (roots.is_empty() || roots.iter().any(|r| Path::new(img).starts_with(r)))
        })
        .filter_map(|(pid, img)| {
            let command = live.get(pid).filter(|c| !is_system_tool(c))?;
            seen.insert(*pid).then(|| WineProcess {
                pid: *pid,
                command: command.clone(),
                image: img.clone(),
            })
        })
        .collect();
    out.sort_by_key(|p| p.pid);
    out
}

fn canonical_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .iter()
        .map(|r| std::fs::canonicalize(r).unwrap_or_else(|_| r.clone()))
        .collect()
}

/// The live Wine processes under `roots` (canonicalised; a root that does not exist matches its
/// literal path). Blocking.
pub fn wine_processes(roots: &[PathBuf]) -> Result<Vec<WineProcess>, CoreError> {
    wine_processes_with(&SystemProbe, roots).map_err(CoreError::internal)
}

/// [`wine_processes`] through a probe.
pub fn wine_processes_with(
    probe: &dyn Probe,
    roots: &[PathBuf],
) -> Result<Vec<WineProcess>, String> {
    let roots = canonical_roots(roots);
    let images = probe.images()?;
    let live = probe.processes()?;
    Ok(select(&images, &live, &roots, std::process::id()))
}

/// The wineserver directory of a prefix: `/private/tmp/.wine-<uid>/server-<dev>-<ino>`, from the
/// `pfx` directory's device and inode (as Wine computes it).
pub fn server_dir(pfx: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(pfx).ok()?;
    Some(PathBuf::from(format!(
        "/private/tmp/.wine-{}/server-{:x}-{:x}",
        m.uid(),
        m.dev(),
        m.ino()
    )))
}

/// The prefix a path lies in: the nearest ancestor holding `wintomac-prefix.toml`, with its id.
pub fn prefix_of(path: &Path) -> Option<(PrefixId, PathBuf)> {
    for a in path.ancestors() {
        let meta = a.join("wintomac-prefix.toml");
        if meta.is_file() {
            let text = std::fs::read_to_string(&meta).ok()?;
            let table: toml::Table = text.parse().ok()?;
            let id = table.get("id")?.as_str()?;
            return PrefixId::new(id).ok().map(|id| (id, a.to_path_buf()));
        }
    }
    None
}

/// Attributes processes to prefixes by cwd: inside a prefix, or equal to the server directory of
/// a prefix found that way or listed in `known` (prefix dirs, each holding `pfx/`).
pub fn attribute(
    procs: &[WineProcess],
    cwds: &[(u32, String)],
    known: &[PathBuf],
) -> BTreeMap<u32, PrefixId> {
    let cwd: BTreeMap<u32, &str> = cwds.iter().map(|(p, c)| (*p, c.as_str())).collect();
    let mut out = BTreeMap::new();
    let mut servers: BTreeMap<PathBuf, PrefixId> = BTreeMap::new();
    let add_server = |dir: &Path, id: &PrefixId, servers: &mut BTreeMap<PathBuf, PrefixId>| {
        if let Some(s) = server_dir(&dir.join("pfx")) {
            servers.insert(s, id.clone());
        }
    };
    for k in known {
        if let Some((id, dir)) = prefix_of(&k.join("pfx")) {
            add_server(&dir, &id, &mut servers);
        }
    }
    for p in procs {
        if let Some(c) = cwd.get(&p.pid)
            && let Some((id, dir)) = prefix_of(Path::new(c))
        {
            add_server(&dir, &id, &mut servers);
            out.insert(p.pid, id);
        }
    }
    for p in procs {
        if out.contains_key(&p.pid) {
            continue;
        }
        if let Some(c) = cwd.get(&p.pid) {
            let c = Path::new(c);
            if let Some((_, id)) = servers
                .iter()
                .find(|(s, _)| c == s.as_path() || c.starts_with(s))
            {
                out.insert(p.pid, id.clone());
            }
        }
    }
    out
}

/// The leaks: every Wine process under `roots` that no live session claims, attributed where its
/// cwd allows. `prefix_dirs` are the data root's prefix directories (`<data>/prefixes/*`).
pub fn find(
    probe: &dyn Probe,
    roots: &[PathBuf],
    prefix_dirs: &[PathBuf],
    claims: &Claims,
) -> Result<Vec<Leak>, String> {
    let images = probe.images()?;
    let live = probe.processes()?;
    let procs = select(&images, &live, &canonical_roots(roots), std::process::id());
    if procs.is_empty() {
        return Ok(Vec::new());
    }
    let cwds = probe.cwds()?;
    let owner = attribute(&procs, &cwds, prefix_dirs);
    // Processes whose cwd lies under, or that map a file under, a claimed directory.
    let dirs = canonical_roots(&claims.dirs);
    let under = |p: &str| dirs.iter().any(|d| Path::new(p).starts_with(d));
    let in_dirs: BTreeSet<u32> = if dirs.is_empty() {
        BTreeSet::new()
    } else {
        images
            .iter()
            .chain(cwds.iter())
            .filter(|(_, p)| under(p))
            .map(|(pid, _)| *pid)
            .collect()
    };
    let groups = if claims.pgids.is_empty() {
        BTreeMap::new()
    } else {
        probe.process_groups()?
    };
    Ok(procs
        .into_iter()
        .filter(|p| !claims.pids.contains(&p.pid) && !in_dirs.contains(&p.pid))
        .filter(|p| groups.get(&p.pid).is_none_or(|g| !claims.pgids.contains(g)))
        .map(|p| Leak {
            prefix: owner.get(&p.pid).cloned(),
            process: p,
        })
        .filter(|l| {
            l.prefix
                .as_ref()
                .is_none_or(|id| !claims.prefixes.contains(id))
        })
        .collect())
}

/// Ends leaked Wine processes without Wine's environment: SIGKILL to each pid that `roots` still
/// shows as the same Wine process (pid and image), then waits up to `settle` for them to go, and
/// returns what is left. This is what the safety rules' manual `wineserver -k` is for, without
/// the runtime's `DYLD_FALLBACK_LIBRARY_PATH` (which a SIP-protected wrapper strips, so Sikarugir's
/// `wineserver -k` aborts: contract-changes "WP-1.8b", Core answer). A live session's processes
/// are never in `leaks` ([`find`] leaves them out). Blocking.
pub fn kill(
    probe: &dyn Probe,
    roots: &[PathBuf],
    leaks: &[Leak],
    settle: Duration,
) -> Result<Vec<WineProcess>, String> {
    let wanted: BTreeSet<(u32, &str)> = leaks
        .iter()
        .map(|l| (l.process.pid, l.process.image.as_str()))
        .collect();
    let pids: BTreeSet<u32> = leaks.iter().map(|l| l.process.pid).collect();
    for p in wine_processes_with(probe, roots)? {
        if wanted.contains(&(p.pid, p.image.as_str()))
            && let Ok(pid) = i32::try_from(p.pid)
        {
            let _ = wtm_sys::spawn::kill(pid, wtm_sys::spawn::Signal::Kill);
        }
    }
    let t0 = std::time::Instant::now();
    loop {
        let left: Vec<WineProcess> = wine_processes_with(probe, roots)?
            .into_iter()
            .filter(|p| pids.contains(&p.pid))
            .collect();
        if left.is_empty() || t0.elapsed() >= settle {
            return Ok(left);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `<data>/prefixes/*` (directories only).
pub fn prefix_dirs(data: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(data.join("prefixes"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
