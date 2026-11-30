//! `game install-from <installer>` (ARCHITECTURE §9.4 "the `i:` map", M4 contracts C1, E7; M4
//! WP-4.7 tasks 1–4): runs a Windows installer (Inno, NSIS, MSI) in the game's new prefix with the
//! installer's folder on `i:`, picks the installed exe, and adds the game to the library with its
//! install root and arguments (`index::Record` schema 2, an id from `index::fresh_local_id`). The
//! job's steps are `prefix`, `installer`, `scan`; its result is `JobResult::GameInstalled` (E7).
//!
//! Before the job starts (so a bad pick never makes a job):
//! - the file must be an x86/x64 PE (`interim::scan_exe`) or an `.msi` (the OLE2 compound-file
//!   magic); its kind ([`InstallerKind`]) comes from its bytes ([`detect_kind`]);
//! - the title is `--title`, else the file name without `setup_`, its version and its build tag
//!   ([`title_from_file`]); the slug names the install folder `$DATA/library/<slug>/` and the
//!   prefix `g-<slug>-<rt8>`, and gets `-2`, `-3`, … while either is taken, a library game or an
//!   installed Steam title has it, or another install job holds it ([`free_slug`]: the job holds
//!   the slug's lock, `locks/install-<slug>.lock`, from its pick to its end, so two jobs never
//!   share a folder);
//! - the space preflight runs on the library's volume (M4 contracts A10): the installer and its
//!   `<stem>*.bin` parts twice over, plus a prefix clone.
//!
//! The job:
//! 1. **prefix**: the game id is assigned first (`fresh_local_id`, before any exe is known), then
//!    the game's prefix is created from the template with Scoped drives, `d:` → the install folder
//!    and `i:` → the installer's folder for this job only (`services::prefix::installer_prefix`).
//! 2. **installer**: a known kind runs silently (Inno `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART
//!    /SP- /DIR=D:\Game /LOG=C:\windows\temp\wintomac-installer.log`, NSIS `/S /D=D:\Game`, MSI
//!    `msiexec /i … TARGETDIR=D:\Game INSTALLDIR=D:\Game INSTALLFOLDER=D:\Game /qn /norestart`),
//!    an unknown one or `--interactive` with its own windows (`/DIR=`, `/D=` and the MSI folders
//!    still point at `D:\Game`, Inno still logs), under [`INSTALL_DEADLINE`]; the job's cancel
//!    ends it. The folder is [`INSTALL_DIR`], a fixed subfolder of `D:` and never the drive's
//!    root: Inno Setup refuses a root folder unless the installer's author set
//!    `AllowRootDirectory=yes` (its default is `no`; silently it ends with code 3, interactively it
//!    asks for "a full path with drive letter"), which GOG's offline installers do not. `D:` stays
//!    the game's folder (`library/<slug>/`, the record's `install_root`), so the installed game is
//!    at `library/<slug>/Game/` and plays with the same `D:` it was installed with (paths the
//!    installer wrote into the registry stay right). A non-zero exit fails the job, except
//!    msiexec's "reboot required" successes (3010, 1641; the reboot is ignored); the error names
//!    the command line, what `D:` is and Inno's own log, kept beside the run's tool log
//!    ([`keep_installer_log`]; logged at info, and named too when the run timed out or its
//!    prefix did not settle).
//! 3. **scan**: what the installer left running gets [`LEFTOVER_GRACE`], then the prefix's
//!    processes are ended and `i:` removed (`services::prefix::settle_after_installer`, on every
//!    outcome). The exe comes from the uninstall keys (read offline: an entry's `DisplayIcon`, else
//!    the one exe in an entry's `InstallLocation`), else from `goggame-*.info` `playTasks` (with its arguments), else
//!    from `wtm_pe::guess_entry`; `goggame-*.info` and the scan look in `D:\Game` first, then in
//!    `D:\` itself (where installs made before the subfolder, and installers that ignore the
//!    folder they are given, put the game). The record is written, `LibraryEvent::Changed`
//!    emitted. An install that left no program on `D:` fails by name. When it put one somewhere
//!    else (a new uninstall entry or a new folder on `C:`, as an unknown installer's default
//!    `C:\Program Files\…` or an MSI whose folder hangs off `ProgramFilesFolder`), the message
//!    names that place and says to choose `D:\Game`, and the prefix is kept with what was
//!    installed. Only an install that changed nothing loses its (empty) folder, an empty
//!    `Game` subfolder in it, and its prefix.
//!
//! Owner: WP-4.7 (Team Runtime). Pre-declared by Core in M4 Wave 0, so WP-4.7 edits only this
//! file: the library service (`game_run_installer`) delegates here.

use super::super::Services;
use super::index::{self, Record};
use super::{Entry, blocking, interim, world};
use crate::api::{InstallFromResult, InstallerKind, InstallerOptions, JobIdDto, JobResult};
use crate::services::prefix;
use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wtm_model::{CoreError, CoreEvent, DosPath, JobCx, JobKind, LibraryEvent, UnixPath};
use wtm_prefix::lock::PrefixLock;

/// How long an installer may run (a large GOG installer on a slow disk, or a user who reads the
/// licence in interactive mode).
pub(crate) const INSTALL_DEADLINE: Duration = Duration::from_secs(3 * 3600);

/// How long what an installer leaves running may take to end on its own.
pub(crate) const LEFTOVER_GRACE: Duration = Duration::from_secs(10);

/// msiexec's "success, reboot required" (`ERROR_SUCCESS_REBOOT_REQUIRED`, 3010) and "success,
/// reboot started" (`ERROR_SUCCESS_REBOOT_INITIATED`, 1641) exit codes, and what a Unix exit
/// status keeps of them (its low byte: 194 and 105), which is what a Wine process returns.
const MSI_REBOOT_CODES: [i32; 4] = [3010, 1641, 3010 & 0xFF, 1641 & 0xFF];

/// How long an install job waits for its installer and for what it leaves running.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    pub deadline: Duration,
    pub grace: Duration,
}

impl Timing {
    pub(crate) const PRODUCT: Timing = Timing {
        deadline: INSTALL_DEADLINE,
        grace: LEFTOVER_GRACE,
    };
}

/// The folder an installer is given ([`command`]): a fixed subfolder of `D:` (the game's folder),
/// never the drive's root (see the module docs).
pub(crate) const INSTALL_DIR: &str = "D:\\Game";

/// Where an Inno installer writes its own log (`/LOG=`): the prefix's `C:\windows\temp`, outside
/// the game's folder. [`INNO_LOG_REL`] is the same file under the prefix's `pfx/`.
pub(crate) const INNO_LOG: &str = "C:\\windows\\temp\\wintomac-installer.log";

/// [`INNO_LOG`] relative to the prefix's `pfx/`.
pub(crate) const INNO_LOG_REL: &str = "drive_c/windows/temp/wintomac-installer.log";

/// How far into the file [`detect_kind`] looks for an installer's markers.
const SNIFF: u64 = 32 << 20;

/// The OLE2 compound-file magic of an `.msi`.
const OLE2: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// The installer kind of `head` (the file's first bytes): an `.msi` by its compound-file magic;
/// Inno Setup by its name (the setup data marker, the version strings; ASCII or UTF-16); NSIS by
/// its first-header signature (`NullsoftInst`) or its name; anything else is `Unknown`.
pub(crate) fn kind_of(head: &[u8]) -> InstallerKind {
    if head.starts_with(&OLE2) {
        return InstallerKind::Msi;
    }
    if contains(head, b"Inno Setup") || contains(head, &utf16("Inno Setup")) {
        return InstallerKind::Inno;
    }
    if contains(head, b"NullsoftInst")
        || contains(head, b"Nullsoft Install System")
        || contains(head, &utf16("Nullsoft Install System"))
    {
        return InstallerKind::Nsis;
    }
    InstallerKind::Unknown
}

/// Refuses anything that is not an x86/x64 PE or an `.msi`, and reads the installer's kind
/// (blocking).
pub(crate) fn detect_kind(path: &Path) -> Result<InstallerKind, CoreError> {
    let f = std::fs::File::open(path)
        .map_err(|e| CoreError::not_found(format!("Cannot open {}: {e}", path.display())))?;
    let mut head = Vec::new();
    f.take(SNIFF)
        .read_to_end(&mut head)
        .map_err(|e| CoreError::internal(format!("read {}: {e}", path.display())))?;
    if head.starts_with(&OLE2) {
        return Ok(InstallerKind::Msi);
    }
    if !head.starts_with(b"MZ") {
        return Err(CoreError::invalid_input(format!(
            "{} is not a Windows installer (an .exe or .msi).",
            path.display()
        )));
    }
    // Only x86/x64 programs run here.
    interim::scan_exe(path)?;
    Ok(kind_of(&head))
}

/// The program and arguments that run an installer of `kind` named `file` (on `i:`) into
/// [`INSTALL_DIR`] (an Inno one logging to [`INNO_LOG`]).
pub(crate) fn command(
    kind: InstallerKind,
    file: &str,
    interactive: bool,
) -> Result<(DosPath, Vec<String>), CoreError> {
    let on_i = format!(
        "{}:\\{file}",
        prefix::INSTALLER_LETTER.as_char().to_ascii_uppercase()
    );
    let dos = |p: &str| DosPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()));
    let v = |a: &[&str]| a.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    // No spaces in either path, so neither needs quotes.
    let (dir, log) = (format!("/DIR={INSTALL_DIR}"), format!("/LOG={INNO_LOG}"));
    Ok(match (kind, interactive) {
        (InstallerKind::Inno, false) => (
            dos(&on_i)?,
            v(&[
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/SP-",
                &dir,
                &log,
            ]),
        ),
        (InstallerKind::Inno, true) => (dos(&on_i)?, v(&["/SP-", &dir, &log])),
        // NSIS: `/D=` must be last and unquoted.
        (InstallerKind::Nsis, false) => {
            (dos(&on_i)?, vec!["/S".into(), format!("/D={INSTALL_DIR}")])
        }
        (InstallerKind::Nsis, true) => (dos(&on_i)?, vec![format!("/D={INSTALL_DIR}")]),
        (InstallerKind::Msi, interactive) => {
            // TARGETDIR is the root of the package's folders; INSTALLDIR (InstallShield) and
            // INSTALLFOLDER (WiX) are the usual names of a product folder that hangs off
            // ProgramFilesFolder instead. A property the package does not have changes nothing.
            let mut a = vec![
                "/i".to_owned(),
                on_i,
                format!("TARGETDIR={INSTALL_DIR}"),
                format!("INSTALLDIR={INSTALL_DIR}"),
                format!("INSTALLFOLDER={INSTALL_DIR}"),
            ];
            if !interactive {
                a.push("/qn".into());
            }
            a.push("/norestart".into());
            (dos("C:\\windows\\system32\\msiexec.exe")?, a)
        }
        _ => (dos(&on_i)?, Vec::new()),
    })
}

fn is_version(w: &str) -> bool {
    let digits = w.strip_prefix(['v', 'V']).unwrap_or(w);
    w.starts_with('(') || digits.starts_with(|c: char| c.is_ascii_digit())
}

/// A title from an installer's file name: `setup_cave_story_1.0.0.6_(12345).exe` → `Cave Story`,
/// `SuperGame-Setup.exe` → `SuperGame`; the stem when nothing is left.
pub(crate) fn title_from_file(file: &str) -> String {
    let stem = Path::new(file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("game");
    let words: Vec<&str> = stem
        .split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .collect();
    let setup = |w: &str| {
        matches!(
            w.to_ascii_lowercase().as_str(),
            "setup" | "install" | "installer"
        )
    };
    let mut kept = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if (i == 0 || i + 1 == words.len()) && setup(w) {
            continue;
        }
        // A version or a build tag ends the name.
        if i > 0 && is_version(w) {
            break;
        }
        kept.push(*w);
    }
    if kept.is_empty() {
        return stem.to_owned();
    }
    kept.iter()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The first free slug for `title` (see the module docs), with its install lock held: no
/// non-empty `library/<slug>`, no `g-<slug>-*` prefix, no library game or installed Steam title
/// of that slug (they plan `g-<slug>-<rt8>` too), and no other install job holding it.
fn free_slug(data: &Path, title: &str) -> Result<(String, PrefixLock), CoreError> {
    let base = wtm_model::slug(title);
    let base = if base.is_empty() {
        "game".to_owned()
    } else {
        base
    };
    let prefixes = wtm_prefix::layout::prefixes_dir(data);
    let used = || -> Result<BTreeSet<String>, CoreError> {
        let mut used: BTreeSet<String> = index::list(data)?.into_iter().map(|r| r.slug).collect();
        // A Steam title's slug matters only for a DRM-free one in its own prefix; a library
        // whose folders cannot be read takes nothing away.
        used.extend(
            super::steam::installed_titles(data)
                .unwrap_or_default()
                .into_iter()
                .map(|t| wtm_model::slug(&t.name)),
        );
        Ok(used)
    };
    let on_disk = |slug: &str| {
        let folder = data.join("library").join(slug);
        let in_use = folder.exists()
            && std::fs::read_dir(&folder).map_or(true, |mut rd| rd.next().is_some());
        let prefix = std::fs::read_dir(&prefixes).is_ok_and(|rd| {
            rd.flatten().any(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_prefix("g-"))
                    .and_then(|n| n.rsplit_once('-'))
                    .is_some_and(|(s, _)| s == slug)
            })
        });
        in_use || prefix
    };
    let mut known = used()?;
    for n in 1..1000 {
        let slug = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        if known.contains(&slug) || on_disk(&slug) {
            continue;
        }
        let lock = match PrefixLock::acquire(data, &install_lock(&slug), Duration::ZERO) {
            Ok(l) => l,
            Err(e) if e.kind() == wtm_model::ErrorKind::Busy => continue,
            Err(e) => return Err(e.into()),
        };
        // Again under the lock: a job that held it may have finished with this slug meanwhile.
        known = used()?;
        if known.contains(&slug) || on_disk(&slug) {
            continue;
        }
        return Ok((slug, lock));
    }
    Err(CoreError::conflict(format!(
        "no free folder for {title} under {}",
        data.join("library").display()
    )))
}

/// The lock an install job holds on its slug (`locks/install-<slug>.lock`).
fn install_lock(slug: &str) -> String {
    format!("install-{slug}")
}

/// The installer and its parts beside it (`setup_x.exe`, `setup_x-1.bin`, …), in bytes.
fn installer_bytes(path: &Path) -> u64 {
    let own = std::fs::metadata(path).map_or(0, |m| m.len());
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let parts: u64 = path
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                    !stem.is_empty() && n.starts_with(&stem) && n.ends_with(".bin")
                })
                .filter_map(|e| e.metadata().ok().map(|m| m.len()))
                .sum()
        })
        .unwrap_or(0);
    own + parts
}

/// One uninstall entry of the prefix's registry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Uninstall {
    pub name: Option<String>,
    pub location: Option<String>,
    pub icon: Option<String>,
}

const UNINSTALL_KEYS: [(&str, wtm_model::Hive); 3] = [
    (
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        wtm_model::Hive::System,
    ),
    (
        "Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        wtm_model::Hive::System,
    ),
    (
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        wtm_model::Hive::User,
    ),
];

/// The uninstall entries in `pfx`'s hives (offline; no server may serve it).
pub(crate) fn uninstall_entries(pfx: &Path) -> Vec<Uninstall> {
    uninstall_entries_by_key(pfx)
        .into_iter()
        .map(|(_, u)| u)
        .collect()
}

/// `D:\a\b.exe` (or `d:/a/b`) under `root`, resolved case-insensitively to the names on disk;
/// `None` when it is not on `D:` or does not exist.
pub(crate) fn on_d(root: &Path, dos: &str) -> Option<PathBuf> {
    let d = dos.trim().trim_matches('"');
    let rest = d
        .strip_prefix("D:")
        .or_else(|| d.strip_prefix("d:"))?
        .trim_start_matches(['\\', '/']);
    let mut at = root.to_path_buf();
    for part in rest.split(['\\', '/']).filter(|p| !p.is_empty()) {
        if part == ".." {
            return None;
        }
        // The name as it is on disk (APFS is usually case-insensitive, so `exists` would keep the
        // registry's spelling).
        let names: Vec<String> = std::fs::read_dir(&at)
            .ok()?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        let name = names
            .iter()
            .find(|n| n.as_str() == part)
            .or_else(|| names.iter().find(|n| n.eq_ignore_ascii_case(part)))?;
        at = at.join(name);
    }
    at.exists().then_some(at)
}

fn is_uninstaller(p: &Path) -> bool {
    let n = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    n.starts_with("unins") || n.contains("uninstall")
}

fn is_exe(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

/// `"D:\Game.exe",0` → `D:\Game.exe`.
fn icon_path(icon: &str) -> &str {
    let path = icon.trim().trim_matches('"');
    match path.rsplit_once(',') {
        Some((p, idx))
            if idx
                .trim()
                .trim_start_matches('-')
                .chars()
                .all(|c| c.is_ascii_digit()) =>
        {
            p.trim().trim_matches('"')
        }
        _ => path,
    }
}

/// The program an uninstall entry's `DisplayIcon` names under `root`, when that is an exe and not
/// the uninstaller (Inno's default icon is `unins000.exe`).
fn icon_exe(root: &Path, u: &Uninstall) -> Option<PathBuf> {
    let p = on_d(root, icon_path(u.icon.as_deref()?))?;
    (is_exe(&p) && !is_uninstaller(&p)).then_some(p)
}

/// The one exe (not the uninstaller) in an uninstall entry's `InstallLocation` under `root`.
fn location_exe(root: &Path, u: &Uninstall) -> Option<PathBuf> {
    let dir = on_d(root, u.location.as_deref()?)?;
    let exes: Vec<PathBuf> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_exe(p) && !is_uninstaller(p))
        .collect();
    match exes.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// A `goggame-*.info` play task: the primary `FileTask` (else the first `game` one), relative to
/// the install root, with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlayTask {
    pub name: Option<String>,
    pub path: String,
    pub args: Vec<String>,
}

pub(crate) fn gog_play_task(root: &Path) -> Option<PlayTask> {
    let mut infos: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                let n = n.to_ascii_lowercase();
                n.starts_with("goggame-") && n.ends_with(".info")
            })
        })
        .collect();
    infos.sort();
    for info in infos {
        let Ok(text) = std::fs::read_to_string(&info) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(tasks) = v.get("playTasks").and_then(|t| t.as_array()) else {
            continue;
        };
        let file_task = |t: &&serde_json::Value| {
            t.get("type").and_then(|x| x.as_str()) == Some("FileTask")
                && t.get("path").and_then(|x| x.as_str()).is_some()
        };
        let pick = tasks
            .iter()
            .filter(file_task)
            .find(|t| t.get("isPrimary").and_then(|x| x.as_bool()) == Some(true))
            .or_else(|| {
                tasks
                    .iter()
                    .filter(file_task)
                    .find(|t| t.get("category").and_then(|x| x.as_str()) == Some("game"))
            });
        if let Some(t) = pick
            && let Some(path) = t.get("path").and_then(|x| x.as_str())
        {
            let args = t
                .get("arguments")
                .and_then(|x| x.as_str())
                .map(split_args)
                .unwrap_or_default();
            return Some(PlayTask {
                name: v.get("name").and_then(|x| x.as_str()).map(str::to_owned),
                path: path.replace('\\', "/"),
                args,
            });
        }
    }
    None
}

/// Splits a Windows command-line tail into arguments (double quotes group; no escapes).
pub(crate) fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// What the install left: the exe (absolute), its arguments, and a name for the game if one was
/// recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picked {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub name: Option<String>,
}

/// Picks the installed program under `root` (see the module docs); `pfx` is the prefix's `pfx/`.
pub(crate) fn pick_exe(root: &Path, pfx: &Path, names: &[&str]) -> Option<Picked> {
    let entries = uninstall_entries(pfx);
    let under_root = |u: &&Uninstall| {
        u.location.as_deref().and_then(|l| on_d(root, l)).is_some()
            || u.icon
                .as_deref()
                .and_then(|i| on_d(root, icon_path(i)))
                .is_some()
    };
    // Every entry's icon first, then every entry's install location.
    for find in [icon_exe, location_exe] {
        for u in entries.iter().filter(under_root) {
            if let Some(exe) = find(root, u) {
                return Some(Picked {
                    exe,
                    args: Vec::new(),
                    name: u.name.clone(),
                });
            }
        }
    }
    let name = entries
        .iter()
        .filter(under_root)
        .find_map(|u| u.name.clone());
    let dirs = install_dirs(root);
    for dir in &dirs {
        if let Some(t) = gog_play_task(dir)
            && let Some(exe) = on_d(dir, &format!("D:\\{}", t.path)).filter(|p| is_exe(p))
        {
            return Some(Picked {
                exe,
                args: t.args,
                name: t.name.or(name),
            });
        }
    }
    let (dir, rel) = dirs
        .iter()
        .find_map(|dir| wtm_pe::guess_entry(dir, names).map(|rel| (dir, rel)))?;
    Some(Picked {
        exe: dir.join(rel),
        args: Vec::new(),
        name,
    })
}

/// Where an install's files are under `root` (`D:`), in the order they are looked at:
/// [`INSTALL_DIR`] when it is there, then `D:\` itself (an install made before the subfolder, or
/// an installer that ignored the folder it was given).
pub(crate) fn install_dirs(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = on_d(root, INSTALL_DIR)
        .filter(|p| p.is_dir())
        .into_iter()
        .collect();
    out.push(root.to_path_buf());
    out
}

/// What [`run`] settled before the job starts.
#[derive(Debug, Clone)]
struct Plan {
    installer: UnixPath,
    kind: InstallerKind,
    title: Option<String>,
    provisional: String,
    slug: String,
    root: UnixPath,
    interactive: bool,
    timing: Timing,
    /// The slug's install lock ([`free_slug`]), taken by the job body and held to its end.
    reserved: Arc<Mutex<Option<PrefixLock>>>,
}

fn unix(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()))
}

/// Starts the install job of `path` (an installer the user picked).
pub(crate) async fn run(
    s: &Services,
    path: String,
    o: InstallerOptions,
) -> Result<JobIdDto, CoreError> {
    start(s, path, o, Timing::PRODUCT).await
}

/// [`run`] with the installer's deadline and the leftovers' grace (shorter in tests).
pub(crate) async fn start(
    s: &Services,
    path: String,
    o: InstallerOptions,
    timing: Timing,
) -> Result<JobIdDto, CoreError> {
    let data = s.root.data.clone();
    let plan = {
        let data = data.clone();
        blocking(move || -> Result<Plan, CoreError> {
            let installer = unix(Path::new(&path))?;
            if !installer.as_path().is_file() {
                return Err(CoreError::not_found(format!("No such installer: {path}")));
            }
            let kind = detect_kind(installer.as_path())?;
            let file = installer
                .as_path()
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("setup.exe");
            let title = o
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned);
            let provisional = title.clone().unwrap_or_else(|| title_from_file(file));
            let (slug, lock) = free_slug(&data, &provisional)?;
            let root = unix(&data.join("library").join(&slug))?;
            Ok(Plan {
                installer,
                kind,
                title,
                provisional,
                slug,
                root,
                interactive: o.interactive,
                timing,
                reserved: Arc::new(Mutex::new(Some(lock))),
            })
        })
        .await?
    };
    // The space for the install, before the job starts (A10).
    {
        let store = crate::services::artifacts::open_store(s).await?;
        let library = unix(&data)?;
        let need = installer_bytes(plan.installer.as_path())
            .saturating_mul(2)
            .saturating_add(wtm_store::space::CLONE.0);
        blocking(move || {
            store
                .preflight_at(&library, wtm_model::Bytes(need))
                .map_err(CoreError::from)
        })
        .await?;
    }
    let svc = s.clone();
    let kind = JobKind::RunInstaller(plan.installer.clone());
    let label = format!("Installing {}", plan.provisional);
    let job = s.jobs.start(&kind, label, move |cx| {
        let (s, plan) = (svc.clone(), plan.clone());
        async move { install(&s, plan, &cx).await }
    });
    Ok(JobIdDto { job })
}

/// What a prefix holds that an installer may add to when it does not install into `D:\`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Footprint {
    /// The uninstall entries' key paths (lowercase).
    uninstall: BTreeSet<String>,
    /// The folders under `C:\`, `C:\Program Files`, `C:\Program Files (x86)` and each user's
    /// `AppData\Local\Programs`, as `C:\…` paths (lowercase).
    folders: BTreeSet<String>,
}

/// The uninstall entries' key paths in `pfx`'s hives (offline), lowercase.
fn uninstall_keys(pfx: &Path) -> BTreeSet<String> {
    uninstall_entries_by_key(pfx)
        .into_iter()
        .map(|(k, _)| k)
        .collect()
}

/// The program folders of `pfx`'s `C:` (see [`Footprint`]): what an installer that ignores
/// `D:\` creates. Wine's own (`windows`, `users`, `ProgramData`, …) and links (the user's real
/// folders) are not followed.
fn program_folders(pfx: &Path) -> BTreeSet<String> {
    let c = pfx.join("drive_c");
    let dirs = |p: &Path| -> Vec<String> {
        std::fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = BTreeSet::new();
    for top in dirs(&c) {
        let l = top.to_ascii_lowercase();
        if matches!(
            l.as_str(),
            "windows" | "users" | "programdata" | "program files" | "program files (x86)"
        ) {
            continue;
        }
        out.insert(format!("c:\\{l}"));
    }
    for pf in ["Program Files", "Program Files (x86)"] {
        for d in dirs(&c.join(pf)) {
            let l = d.to_ascii_lowercase();
            // Wine's own (`Common Files`, `Internet Explorer`, `Windows NT`, …) are there in the
            // template too, so only a new folder counts.
            out.insert(format!("c:\\{}\\{l}", pf.to_ascii_lowercase()));
        }
    }
    for user in dirs(&c.join("users")) {
        for d in dirs(&c.join("users").join(&user).join("AppData/Local/Programs")) {
            out.insert(format!(
                "c:\\users\\{}\\appdata\\local\\programs\\{}",
                user.to_ascii_lowercase(),
                d.to_ascii_lowercase()
            ));
        }
    }
    out
}

impl Footprint {
    /// What `pfx` holds now (offline; no server may be writing its hives).
    pub(crate) fn of(pfx: &Path) -> Footprint {
        Footprint {
            uninstall: uninstall_keys(pfx),
            folders: program_folders(pfx),
        }
    }

    /// Where the install went instead of `D:\` when `after` gained an uninstall entry or a
    /// program folder: the new entry's `InstallLocation` (else its icon's folder, else its name),
    /// else the new folder. `None` when the installer added neither.
    pub(crate) fn elsewhere(&self, pfx: &Path) -> Option<String> {
        let after = Footprint::of(pfx);
        let new_keys = after.uninstall.difference(&self.uninstall).count();
        if new_keys > 0 {
            // The entries as they read now; the new ones are those whose key was not there.
            for (k, u) in uninstall_entries_by_key(pfx) {
                if self.uninstall.contains(&k) {
                    continue;
                }
                let place = u
                    .location
                    .clone()
                    .or_else(|| {
                        u.icon
                            .as_deref()
                            .map(icon_path)
                            .and_then(|p| p.rsplit_once('\\').map(|(dir, _)| dir.to_owned()))
                    })
                    .or_else(|| u.name.clone());
                if let Some(place) = place {
                    return Some(place);
                }
            }
        }
        after
            .folders
            .difference(&self.folders)
            .next()
            .map(|f| f.to_owned())
            .or_else(|| (new_keys > 0).then(|| "another folder".to_owned()))
    }
}

/// [`uninstall_entries`] with each entry's key path (lowercase, as [`uninstall_keys`] names it).
fn uninstall_entries_by_key(pfx: &Path) -> Vec<(String, Uninstall)> {
    let mut out = Vec::new();
    for (key, hive) in UNINSTALL_KEYS {
        let Ok(h) = wtm_prefix::OfflineHive::load(&wtm_prefix::hive::hive_path(pfx, hive)) else {
            continue;
        };
        let under = format!("{}\\", key.to_ascii_lowercase());
        let subs: Vec<String> = h
            .key_paths()
            .filter(|k| {
                let l = k.to_ascii_lowercase();
                l.starts_with(&under) && !l[under.len()..].contains('\\')
            })
            .map(str::to_owned)
            .collect();
        for k in subs {
            let sz = |v: &str| match h.get(&k, v) {
                Some(wtm_model::RegData::Sz(s) | wtm_model::RegData::ExpandSz(s))
                    if !s.trim().is_empty() =>
                {
                    Some(s.trim().to_owned())
                }
                _ => None,
            };
            out.push((
                format!("{hive:?}\\{}", k.to_ascii_lowercase()),
                Uninstall {
                    name: sz("DisplayName"),
                    location: sz("InstallLocation"),
                    icon: sz("DisplayIcon"),
                },
            ));
        }
    }
    out
}

/// Whether an installer of `kind` that exited with `code` succeeded.
pub(crate) fn exit_ok(kind: InstallerKind, code: i32) -> bool {
    code == 0 || (kind == InstallerKind::Msi && MSI_REBOOT_CODES.contains(&code))
}

/// The job body (see the module docs).
async fn install(s: &Services, plan: Plan, cx: &JobCx) -> Result<JobResult, CoreError> {
    // The slug stays this job's until it ends, whatever the outcome.
    let _reserved = plan.reserved.lock().ok().and_then(|mut r| r.take());
    let data = s.root.data.clone();
    // 1. prefix: the game id and its prefix exist before the installer runs.
    cx.progress.step(1, 3, "prefix");
    let game = index::fresh_local_id()?;
    let root = plan.root.clone();
    let made_root = {
        let root = root.clone();
        blocking(move || {
            let made = !root.as_path().exists();
            std::fs::create_dir_all(root.as_path())
                .map_err(|e| CoreError::internal(format!("mkdir {root}: {e}")))?;
            Ok(made)
        })
        .await?
    };
    let installer_dir = plan
        .installer
        .as_path()
        .parent()
        .map(unix)
        .transpose()?
        .ok_or_else(|| CoreError::invalid_input("the installer has no folder"))?;
    let made = prefix::installer_prefix(s, &game, &plan.slug, &root, &installer_dir, cx).await;
    let (p, rt) = match made {
        Ok(x) => x,
        Err(e) => {
            if made_root {
                remove_if_empty(&root).await;
            }
            return Err(e);
        }
    };
    // What the prefix holds before the installer, so a game it put elsewhere is told apart from
    // an install that did nothing. An Inno installer that cannot create its `/LOG=` file aborts,
    // so that file's folder is made first (the template has it; this is only a guard).
    let before = {
        let pfx = p.pfx.clone();
        let inno = plan.kind == InstallerKind::Inno;
        blocking(move || {
            if inno
                && let Some(dir) = pfx.as_path().join(INNO_LOG_REL).parent()
                && let Err(e) = std::fs::create_dir_all(dir)
            {
                tracing::warn!(target: "wintomac", "mkdir {}: {e}", dir.display());
            }
            Ok(Footprint::of(pfx.as_path()))
        })
        .await?
    };
    // 2. installer
    cx.progress.step(2, 3, "installer");
    let file = plan
        .installer
        .as_path()
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();
    let interactive = plan.interactive || plan.kind == InstallerKind::Unknown;
    let mut ran_as = String::new();
    let ran = match command(plan.kind, &file, interactive) {
        Ok((program, args)) => {
            ran_as = std::iter::once(program.as_str().to_owned())
                .chain(args.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ");
            prefix::run_installer_program(s, &p, &rt, program, args, plan.timing.deadline, cx).await
        }
        Err(e) => Err(e),
    };
    // 3. scan: whatever happened, nothing of the installer runs on and `i:` goes.
    cx.progress.step(3, 3, "scan");
    let settled = prefix::settle_after_installer(s, &p, plan.timing.grace).await;
    // The installer's own log, out of the prefix before anything may delete it.
    let own_log = match &ran {
        Ok(out) if plan.kind == InstallerKind::Inno => {
            let (pfx, tool_log) = (p.pfx.clone(), out.log.clone());
            blocking(move || Ok(keep_installer_log(pfx.as_path(), tool_log.as_path()))).await?
        }
        _ => None,
    };
    if let Some(l) = &own_log {
        tracing::info!(target: "wintomac", "{}: the installer's own log is kept at {}", plan.installer, l.display());
    }
    // `Its own log: <path>. ` when one was kept (with its trailing space), else nothing.
    let own_note = own_log
        .as_ref()
        .map(|l| format!("Its own log: {}. ", l.display()))
        .unwrap_or_default();
    let failed = match (&ran, &settled) {
        (Err(e), _) => Some(e.clone()),
        (Ok(out), _) if out.timed_out => Some(CoreError::timeout(format!(
            "the installer was still running after {}; it was stopped{}",
            hours_or_secs(plan.timing.deadline),
            own_log
                .as_ref()
                .map(|l| format!(". Its own log: {}", l.display()))
                .unwrap_or_default()
        ))),
        (Ok(out), _) if !exit_ok(plan.kind, out.code) => Some(CoreError::conflict(format!(
            "the installer ended with code {}. It ran as `{ran_as}`, with D: the game's folder \
             {root}. {}Wine's output: {}",
            out.code,
            match (&own_log, plan.kind) {
                (Some(_), _) => own_note.clone(),
                (None, InstallerKind::Inno) => "It wrote no log of its own. ".to_owned(),
                (None, _) => String::new(),
            },
            out.log
        ))),
        (Ok(_), Err(e)) => {
            let mut e = e.clone();
            if !own_note.is_empty() {
                e.message = format!("{} {}", e.message, own_note.trim_end());
            }
            Some(e)
        }
        _ => None,
    };
    if let Ok(out) = &ran
        && out.code != 0
        && failed.is_none()
    {
        tracing::info!(
            target: "wintomac",
            "{}: msiexec asked for a reboot (code {}); ignored",
            plan.installer,
            out.code
        );
    }
    let p = settled.unwrap_or(p);
    let picked = if failed.is_none() {
        let (root, pfx) = (root.clone(), p.pfx.clone());
        let names = [plan.provisional.clone(), plan.slug.clone()];
        blocking(move || {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            Ok(pick_exe(root.as_path(), pfx.as_path(), &names))
        })
        .await?
    } else {
        None
    };
    let Some(picked) = picked else {
        // Where the installer put things, when not in `D:\` (read only once its server is gone,
        // so its hives are on disk; a server still running reads as "nothing new").
        let elsewhere = {
            let pfx = p.pfx.clone();
            let before = before.clone();
            blocking(move || {
                Ok((!wtm_prefix::server::server_running(pfx.as_path()))
                    .then(|| before.elsewhere(pfx.as_path()))
                    .flatten())
            })
            .await?
        };
        let e = match (failed, &elsewhere) {
            (Some(e), _) => e,
            (None, Some(place)) => CoreError::conflict(format!(
                "the installer put the game in {place}, not on D: (the game's folder, {root}). \
                 {} Its prefix {} keeps what was installed.",
                if interactive {
                    format!("Run it again and choose {INSTALL_DIR} when it asks where to install.")
                } else {
                    format!(
                        "Run it again with --interactive and choose {INSTALL_DIR} as the folder."
                    )
                },
                p.meta.id
            )),
            (None, None) => CoreError::not_found(format!(
                "the installer finished but left no Windows program in {root}{}",
                if interactive {
                    format!("; if it asked for a folder, choose {INSTALL_DIR}")
                } else {
                    "; try again with --interactive".to_owned()
                }
            )),
        };
        let root_empty = if made_root {
            remove_if_empty(&root).await
        } else {
            is_empty(&root).await
        };
        // Only an install that changed nothing loses its prefix.
        if root_empty && elsewhere.is_none() {
            let _ = prefix::delete_installer_prefix(s, &p).await;
        }
        return Err(e);
    };
    let title = plan
        .title
        .clone()
        .or_else(|| picked.name.clone().filter(|n| !n.trim().is_empty()))
        .unwrap_or_else(|| plan.provisional.clone());
    let exe = unix(&picked.exe)?;
    let record = Record {
        id: game.clone(),
        title,
        slug: plan.slug.clone(),
        exe: exe.clone(),
        install_root: Some(root.clone()),
        args: picked.args.clone(),
    };
    let summary = {
        let data = data.clone();
        blocking(move || {
            interim::scan_exe(record.exe.as_path())?;
            index::put(&data, &record)?;
            let w = world(&data)?;
            Ok(Entry::load(&w, record).summary(&data))
        })
        .await?
    };
    s.bus.emit(CoreEvent::Library(LibraryEvent::Changed {
        ids: vec![game.clone()],
    }));
    Ok(JobResult::GameInstalled(InstallFromResult {
        game: summary,
        exe,
        prefix: p.meta.id.clone(),
        installer_kind: plan.kind,
    }))
}

/// `3 h`, or `2 s` for a deadline below an hour (tests).
fn hours_or_secs(d: Duration) -> String {
    if d.as_secs() >= 3600 {
        format!("{} h", d.as_secs() / 3600)
    } else {
        format!("{} s", d.as_secs())
    }
}

/// Copies an Inno installer's own log ([`INNO_LOG_REL`] in `pfx`) beside the run's tool log
/// (`<tool log stem>.installer.log`), so it outlives the prefix; the copy's path, else the log's
/// own when it cannot be copied, else `None` when the installer wrote none.
pub(crate) fn keep_installer_log(pfx: &Path, tool_log: &Path) -> Option<PathBuf> {
    let src = pfx.join(INNO_LOG_REL);
    if !src.is_file() {
        return None;
    }
    let dest = tool_log.with_extension("installer.log");
    match std::fs::copy(&src, &dest) {
        Ok(_) => Some(dest),
        Err(e) => {
            tracing::warn!(target: "wintomac", "copy {} to {}: {e}", src.display(), dest.display());
            Some(src)
        }
    }
}

/// Removes an empty [`INSTALL_DIR`] under `root` (one an installer made and then failed).
fn drop_empty_install_dir(root: &Path) {
    if let Some(dir) = on_d(root, INSTALL_DIR).filter(|p| p.is_dir())
        && std::fs::read_dir(&dir).is_ok_and(|mut rd| rd.next().is_none())
    {
        let _ = std::fs::remove_dir(&dir);
    }
}

/// Removes `root` when the installer left it empty (an empty [`INSTALL_DIR`] in it counts as
/// nothing); `true` when it did.
async fn remove_if_empty(root: &UnixPath) -> bool {
    let root = root.clone();
    tokio::task::spawn_blocking(move || {
        drop_empty_install_dir(root.as_path());
        let empty = std::fs::read_dir(root.as_path()).is_ok_and(|mut rd| rd.next().is_none());
        empty && std::fs::remove_dir(root.as_path()).is_ok()
    })
    .await
    .unwrap_or(false)
}

/// Whether `root` is empty (or gone), once an empty [`INSTALL_DIR`] in it is removed.
async fn is_empty(root: &UnixPath) -> bool {
    let root = root.clone();
    tokio::task::spawn_blocking(move || {
        drop_empty_install_dir(root.as_path());
        std::fs::read_dir(root.as_path()).map_or(true, |mut rd| rd.next().is_none())
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    //! `game install-from` on fake Wine (T1): the job through the product's prefix service and the
    //! supervisor over the fake binaries. Fake Wine runs no real installer, so a wrapping host plays
    //! the installer's part when the job runs `I:\…`: it writes the files into `d:` and the uninstall
    //! key into the hive (as an installer leaves them once its server has saved the registry), then
    //! runs a short scripted program through the real (fake) host, so a Wine process and a server do
    //! run and must be cleaned up.

    use super::*;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::wiring::{DataRoot, Seams};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};
    use wtm_model::{
        ErrorKind, Hive, InstalledPrefix, InstalledRuntime, Linger, MacVersion, PrefixHandle,
        PrefixId, PrefixOp, PrefixProcesses, ProcRef, ProcessSpec, RegData, RegOp, SessionIo,
        StartedProcess, StopMode, StopTarget, ToolOutput, WineExec, WineTool,
    };
    use wtm_testkit::fakes::{FakeRuntimeProvider, RecordingSink};
    use wtm_testkit::fixtures::FakeWineBins;

    use super::super::interim::test_pe::{X64, X86, importing};

    // ---- pure parts -----------------------------------------------------------------------------

    #[test]
    fn installer_kinds_come_from_the_bytes() {
        let pe = importing(X86, &["kernel32.dll"]);
        let with = |tail: &[u8]| {
            let mut b = pe.clone();
            b.extend_from_slice(tail);
            b
        };
        assert_eq!(
            kind_of(&with(b"Inno Setup Setup Data (6.2.2)")),
            InstallerKind::Inno
        );
        assert_eq!(kind_of(&with(&utf16("Inno Setup"))), InstallerKind::Inno);
        assert_eq!(
            kind_of(&with(b"\xEF\xBE\xAD\xDENullsoftInst")),
            InstallerKind::Nsis
        );
        assert_eq!(
            kind_of(&with(&utf16("Nullsoft Install System v3.08"))),
            InstallerKind::Nsis
        );
        assert_eq!(kind_of(&pe), InstallerKind::Unknown);
        let mut msi = OLE2.to_vec();
        msi.extend_from_slice(&[0; 504]);
        assert_eq!(kind_of(&msi), InstallerKind::Msi);

        let d = tempfile::tempdir().unwrap();
        let write = |name: &str, b: &[u8]| {
            let p = d.path().join(name);
            std::fs::write(&p, b).unwrap();
            p
        };
        assert_eq!(
            detect_kind(&write("setup.exe", &with(b"Inno Setup"))).unwrap(),
            InstallerKind::Inno
        );
        assert_eq!(
            detect_kind(&write("game.msi", &msi)).unwrap(),
            InstallerKind::Msi
        );
        let e = detect_kind(&write("readme.exe", b"not a program")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidInput);
        // An arm64 PE does not run here.
        let arm = importing(0xAA64, &["kernel32.dll"]);
        assert!(detect_kind(&write("arm.exe", &arm)).is_err());
    }

    #[test]
    fn installers_run_silently_into_d_unless_asked() {
        let argv = |k, i| {
            let (p, a) = command(k, "setup_x.exe", i).unwrap();
            format!("{} {}", p.as_str(), a.join(" "))
        };
        // Every kind gets `D:\Game`, never the drive's root (Inno refuses a root folder unless the
        // installer allows it); Inno also logs to the prefix's `C:\windows\temp`.
        assert_eq!(
            argv(InstallerKind::Inno, false),
            "I:\\setup_x.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=D:\\Game \
             /LOG=C:\\windows\\temp\\wintomac-installer.log"
        );
        assert_eq!(
            argv(InstallerKind::Inno, true),
            "I:\\setup_x.exe /SP- /DIR=D:\\Game /LOG=C:\\windows\\temp\\wintomac-installer.log"
        );
        assert_eq!(
            argv(InstallerKind::Nsis, false),
            "I:\\setup_x.exe /S /D=D:\\Game"
        );
        assert_eq!(
            argv(InstallerKind::Nsis, true),
            "I:\\setup_x.exe /D=D:\\Game"
        );
        assert_eq!(
            argv(InstallerKind::Msi, false),
            "C:\\windows\\system32\\msiexec.exe /i I:\\setup_x.exe TARGETDIR=D:\\Game \
             INSTALLDIR=D:\\Game INSTALLFOLDER=D:\\Game /qn /norestart"
        );
        assert_eq!(
            argv(InstallerKind::Msi, true),
            "C:\\windows\\system32\\msiexec.exe /i I:\\setup_x.exe TARGETDIR=D:\\Game \
             INSTALLDIR=D:\\Game INSTALLFOLDER=D:\\Game /norestart"
        );
        for k in [InstallerKind::Inno, InstallerKind::Nsis, InstallerKind::Msi] {
            for i in [false, true] {
                assert!(
                    command(k, "setup_x.exe", i)
                        .unwrap()
                        .1
                        .iter()
                        .all(|a| inno_refuses(std::slice::from_ref(a)).is_none()),
                    "{k:?} interactive={i}: no drive root"
                );
            }
        }
        // msiexec's "reboot required" codes are successes; nothing else's are.
        for (kind, code, ok) in [
            (InstallerKind::Msi, 0, true),
            (InstallerKind::Msi, 3010, true),
            (InstallerKind::Msi, 1641, true),
            // What Wine's Unix exit status keeps of 3010 and 1641.
            (InstallerKind::Msi, 194, true),
            (InstallerKind::Msi, 105, true),
            (InstallerKind::Msi, 1603, false),
            (InstallerKind::Msi, 1603 & 0xFF, false),
            (InstallerKind::Inno, 3010, false),
            (InstallerKind::Unknown, 1, false),
        ] {
            assert_eq!(exit_ok(kind, code), ok, "{kind:?} {code}");
        }
        assert_eq!(argv(InstallerKind::Unknown, true), "I:\\setup_x.exe ");
    }

    #[test]
    fn titles_come_from_the_file_name() {
        for (file, title) in [
            ("setup_cave_story_1.0.0.6_(12345).exe", "Cave Story"),
            ("SuperGame-Setup.exe", "SuperGame"),
            ("setup_the_witcher_v1.5.exe", "The Witcher"),
            ("install.exe", "install"),
            ("Game.msi", "Game"),
            (
                "2064_read_only_memories_setup.exe",
                "2064 Read Only Memories",
            ),
        ] {
            assert_eq!(title_from_file(file), title, "{file}");
        }
        assert_eq!(
            split_args(r#"-windowed "C:\a b\c" -x"#),
            ["-windowed", "C:\\a b\\c", "-x"]
        );
        assert_eq!(split_args("  "), Vec::<String>::new());
        assert_eq!(split_args(r#""""#), [""]);
        assert_eq!(icon_path(r#""D:\Game\x.exe",0"#), "D:\\Game\\x.exe");
        assert_eq!(icon_path("D:\\Game\\x,y.exe"), "D:\\Game\\x,y.exe");
    }

    /// The exe comes from the uninstall key, else from `goggame-*.info`, else from the scan; an
    /// uninstaller is never picked, and nothing outside `d:` counts.
    #[test]
    fn the_installed_exe_comes_from_the_uninstall_key_then_gog_then_the_scan() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        let pfx = d.path().join("pfx");
        std::fs::create_dir_all(root.join("Game/bin")).unwrap();
        std::fs::create_dir_all(&pfx).unwrap();
        for f in ["Game/bin/Game.exe", "Game/unins000.exe"] {
            std::fs::write(root.join(f), importing(X64, &["kernel32.dll"])).unwrap();
        }
        let hive = "WINE REGISTRY Version 2\n;; All keys relative to \\\\Machine\n\n#arch=win64\n";
        std::fs::write(pfx.join("system.reg"), hive).unwrap();
        std::fs::write(pfx.join("user.reg"), hive).unwrap();
        // 3. The scan alone.
        let p = pick_exe(&root, &pfx, &["game"]).unwrap();
        assert_eq!(p.exe, root.join("Game/bin/Game.exe"));
        assert!(p.args.is_empty());
        // 2. GOG's play task, with its arguments.
        std::fs::write(
            root.join("Game/Launcher.exe"),
            importing(X64, &["kernel32.dll"]),
        )
        .unwrap();
        std::fs::write(
            root.join("goggame-1207658924.info"),
            r#"{"name":"Super Game","playTasks":[
                {"category":"tool","type":"FileTask","path":"Game\\Launcher.exe"},
                {"category":"game","isPrimary":true,"type":"FileTask","path":"Game\\Launcher.exe","arguments":"-windowed -x"}]}"#,
        )
        .unwrap();
        let p = pick_exe(&root, &pfx, &["game"]).unwrap();
        assert_eq!(p.exe, root.join("Game/Launcher.exe"));
        assert_eq!(p.args, ["-windowed", "-x"]);
        assert_eq!(p.name.as_deref(), Some("Super Game"));
        // 1. The uninstall key (Inno's: the icon is the uninstaller, the location holds two exes, so
        // the next entry's icon decides); one outside d: is ignored.
        let key = |sub: &str| {
            format!("Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{sub}")
        };
        let sz = |s: &str| Some(RegData::Sz(s.into()));
        let ops = [
            RegOp {
                hive: Hive::System,
                key: key("Other_is1"),
                value: "DisplayIcon".into(),
                data: sz("C:\\Program Files\\Other\\other.exe"),
            },
            RegOp {
                hive: Hive::System,
                key: key("{GAME}_is1"),
                value: "DisplayIcon".into(),
                data: sz("D:\\Game\\unins000.exe"),
            },
            RegOp {
                hive: Hive::System,
                key: key("{GAME}_is1"),
                value: "InstallLocation".into(),
                data: sz("D:\\Game\\"),
            },
            RegOp {
                hive: Hive::System,
                key: key("{GAME}_is1"),
                value: "DisplayName".into(),
                data: sz("Super Game Deluxe"),
            },
            RegOp {
                hive: Hive::System,
                key: key("game2"),
                value: "DisplayIcon".into(),
                data: sz("\"d:\\GAME\\BIN\\game.exe\",0"),
            },
        ];
        wtm_prefix::hive::edit_offline(&pfx, &ops, 1).unwrap();
        assert_eq!(uninstall_entries(&pfx).len(), 3);
        let p = pick_exe(&root, &pfx, &["game"]).unwrap();
        assert_eq!(p.exe, root.join("Game/bin/Game.exe"));
        assert!(p.args.is_empty());
        assert_eq!(on_d(&root, "D:\\..\\x"), None);
        assert_eq!(on_d(&root, "C:\\Game"), None);
    }

    // ---- the job on fake Wine ---------------------------------------------------------------------

    /// What the wrapping host's installer does.
    #[derive(Clone)]
    enum Act {
        /// `Game/SuperGame.exe`, `Game/unins000.exe` and Inno's uninstall key.
        InnoKey,
        /// `bin/Game.exe` and a `goggame-*.info` whose play task has arguments; no key.
        Gog,
        /// Nothing at all.
        Nothing,
        /// Exits 2 after writing one file.
        Fails,
        /// As `InnoKey`, and it leaves a program running ("launch now"): a scripted child that hangs
        /// until it is killed, so the prefix's server stays up after the installer exits.
        LeavesRunning,
        /// Writes nothing but its `/LOG=` and never ends (until killed: the deadline or the job's
        /// cancel).
        Hangs,
        /// GOG's layout in `D:\Game` with no usable uninstall key: `goggame-1.info` whose play task
        /// is `bin\Play.exe -windowed`, a second exe beside it, and a key whose icon is a `.ico` and
        /// whose location holds more than one exe.
        GogInGame,
        /// Installs into `C:\Program Files\Super Game` with its uninstall key, ignoring `D:\`.
        ProgramFiles,
        /// An MSI that installs into `D:\` and asks for a reboot (exit 3010).
        MsiReboot,
        /// Inno Setup as a GOG offline installer behaves (no `AllowRootDirectory`): a `/DIR=` that
        /// is a drive's root is refused (code 3, with Inno's message in its `/LOG=`); any other
        /// folder gets `SuperGame.exe`, `unins000.exe` and the uninstall key there.
        InnoStrict,
        /// Makes `D:\Game` and leaves it empty (exit 0).
        EmptyFolder,
    }

    /// Inno's message when `/DIR=` names a drive's root and `AllowRootDirectory` is `no`.
    const INNO_ROOT_REFUSED: &str = "You must enter a full path with drive letter; for example: \
                                     C:\\APP or a UNC path in the form: \\\\server\\share";

    /// What [`Act::InnoStrict`] makes of its arguments: `Some(message)` when the `/DIR=` it is
    /// given is a drive's root (`X:`, `X:\`), `None` otherwise.
    fn inno_refuses(argv: &[String]) -> Option<&'static str> {
        let dir = argv.iter().find_map(|a| {
            a.get(..5)
                .filter(|p| p.eq_ignore_ascii_case("/DIR="))
                .map(|_| a[5..].trim_matches('"'))
        })?;
        let b = dir.as_bytes();
        let root = b.len() >= 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && dir[2..].chars().all(|c| c == '\\' || c == '/');
        root.then_some(INNO_ROOT_REFUSED)
    }

    /// The value of `/<flag>=` in `argv` (case-insensitive flag).
    fn flag<'a>(argv: &'a [String], flag: &str) -> Option<&'a str> {
        let f = format!("/{flag}=");
        argv.iter().find_map(|a| {
            a.get(..f.len())
                .filter(|p| p.eq_ignore_ascii_case(&f))
                .map(|_| a[f.len()..].trim_matches('"'))
        })
    }

    /// A `PrefixProcesses` that plays the installer (see the module docs) and passes everything else
    /// to `inner`.
    struct InstallerHost {
        inner: Arc<dyn PrefixProcesses>,
        data: PathBuf,
        act: Act,
        seen: Mutex<Vec<String>>,
    }

    impl InstallerHost {
        /// Does what the installer does to the prefix and returns the fake script it then runs.
        fn play(&self, prefix: &PrefixId, argv: &[String]) -> String {
            let pfx = wtm_prefix::layout::prefix_dir(&self.data, prefix).join("pfx");
            let d = std::fs::read_link(pfx.join("dosdevices/d:")).unwrap();
            let i = std::fs::read_link(pfx.join("dosdevices/i:")).ok();
            self.seen.lock().unwrap().push(format!(
                "{} i={}",
                argv.join(" "),
                i.map(|p| p.display().to_string()).unwrap_or_default()
            ));
            let pe = importing(X64, &["d3d11.dll"]);
            let put_in = |dir: &Path, rel: &str| {
                let p = dir.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, &pe).unwrap();
            };
            let put = |rel: &str| put_in(&d, rel);
            // `C:\…` and `D:\…` as the fake installer's Mac paths.
            let mac = |dos: &str| -> PathBuf {
                let (drive, rest) = (dos[..2].to_ascii_lowercase(), &dos[2..]);
                let base = if drive == "c:" {
                    pfx.join("drive_c")
                } else {
                    d.clone()
                };
                rest.split(['\\', '/'])
                    .filter(|p| !p.is_empty())
                    .fold(base, |at, part| at.join(part))
            };
            let log = |text: &str| {
                if let Some(l) = flag(argv, "LOG") {
                    let l = mac(l);
                    std::fs::create_dir_all(l.parent().unwrap()).unwrap();
                    std::fs::write(l, text).unwrap();
                }
            };
            let key = |location: &str, icon: &str| {
                let key = "Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{SUPER}_is1";
                let op = |v: &str, s: &str| RegOp {
                    hive: Hive::System,
                    key: key.into(),
                    value: v.into(),
                    data: Some(RegData::Sz(s.into())),
                };
                wtm_prefix::hive::edit_offline(
                    &pfx,
                    &[
                        op("DisplayName", "Super Game Deluxe"),
                        op("DisplayIcon", icon),
                        op("InstallLocation", location),
                    ],
                    1,
                )
                .unwrap();
            };
            let inno = || {
                put("Game/SuperGame.exe");
                put("Game/unins000.exe");
                key("D:\\Game\\", "\"D:\\Game\\SuperGame.exe\",0");
            };
            match self.act {
                Act::InnoKey => {
                    inno();
                    "print:installed;exit:0".into()
                }
                Act::Gog => {
                    put("bin/Game.exe");
                    std::fs::write(
                        d.join("goggame-1.info"),
                        r#"{"name":"Gog Game","playTasks":[{"isPrimary":true,"type":"FileTask","path":"bin\\Game.exe","arguments":"-windowed"}]}"#,
                    )
                    .unwrap();
                    "print:installed;exit:0".into()
                }
                Act::Nothing => "print:installed;exit:0".into(),
                Act::Fails => {
                    put("half.exe");
                    log("Log opened.\nFatal: could not write half.exe\n");
                    "print:installed;exit:2".into()
                }
                Act::LeavesRunning => {
                    inno();
                    "child:print:launched game,hang;print:installed;exit:0".into()
                }
                Act::Hangs => {
                    log("Log opened.\nExtracting files.\n");
                    "hang".into()
                }
                Act::ProgramFiles => {
                    put_in(
                        &pfx.join("drive_c/Program Files"),
                        "Super Game/SuperGame.exe",
                    );
                    key(
                        "C:\\Program Files\\Super Game\\",
                        "C:\\Program Files\\Super Game\\SuperGame.exe",
                    );
                    "print:installed;exit:0".into()
                }
                Act::MsiReboot => {
                    inno();
                    "print:installed;exit:3010".into()
                }
                Act::InnoStrict => {
                    if let Some(msg) = inno_refuses(argv) {
                        log(&format!("Log opened.\nMessage box (OK):\n{msg}\n"));
                        return "print:refused;exit:3".into();
                    }
                    let dir = flag(argv, "DIR").expect("a /DIR=").to_owned();
                    let at = mac(&dir);
                    put_in(&at, "SuperGame.exe");
                    put_in(&at, "unins000.exe");
                    let dir = dir.trim_end_matches('\\');
                    key(&format!("{dir}\\"), &format!("\"{dir}\\SuperGame.exe\",0"));
                    log("Log opened.\nInstallation process succeeded.\n");
                    "print:installed;exit:0".into()
                }
                Act::GogInGame => {
                    put("Game/bin/Play.exe");
                    put("Game/Launcher.exe");
                    put("Game/Tool.exe");
                    std::fs::write(
                        d.join("Game/goggame-7.info"),
                        r#"{"name":"Gog Sub Game","playTasks":[{"isPrimary":true,"type":"FileTask","path":"bin\\Play.exe","arguments":"-windowed"}]}"#,
                    )
                    .unwrap();
                    std::fs::write(d.join("Game/goggame-7.ico"), b"ico").unwrap();
                    key("D:\\Game\\", "D:\\Game\\goggame-7.ico");
                    "print:installed;exit:0".into()
                }
                Act::EmptyFolder => {
                    std::fs::create_dir_all(d.join("Game")).unwrap();
                    "print:installed;exit:0".into()
                }
            }
        }
    }

    #[async_trait]
    impl WineExec for InstallerHost {
        async fn run_tool(
            &self,
            prefix: &PrefixHandle,
            tool: WineTool,
            deadline: Duration,
        ) -> Result<ToolOutput, CoreError> {
            if let WineTool::Exe { program, args } = &tool
                && (program.as_str().starts_with("I:\\")
                    || args.iter().any(|a| a.starts_with("I:\\")))
            {
                let script = self.play(prefix.id(), &tool.argv());
                let script = WineTool::Exe {
                    program: DosPath::new("C:\\windows\\system32\\fake.exe").unwrap(),
                    args: vec!["--fake".into(), script],
                };
                return self.inner.run_tool(prefix, script, deadline).await;
            }
            self.inner.run_tool(prefix, tool, deadline).await
        }
    }

    #[async_trait]
    impl PrefixProcesses for InstallerHost {
        async fn attach(
            &self,
            prefix: &InstalledPrefix,
            runtime: &InstalledRuntime,
        ) -> Result<PrefixHandle, CoreError> {
            self.inner.attach(prefix, runtime).await
        }
        async fn ensure_server(
            &self,
            prefix: &PrefixId,
            linger: Linger,
        ) -> Result<PrefixHandle, CoreError> {
            self.inner.ensure_server(prefix, linger).await
        }
        async fn spawn(
            &self,
            spec: ProcessSpec,
            io: &SessionIo,
        ) -> Result<StartedProcess, CoreError> {
            self.inner.spawn(spec, io).await
        }
        async fn reg_import(&self, prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
            self.inner.reg_import(prefix, ops).await
        }
        async fn stop(
            &self,
            prefix: &PrefixId,
            target: StopTarget,
            mode: StopMode,
        ) -> Result<(), CoreError> {
            self.inner.stop(prefix, target, mode).await
        }
        async fn server(&self, prefix: &PrefixId) -> Result<Option<ProcRef>, CoreError> {
            self.inner.server(prefix).await
        }
    }

    /// The product's prefix service over fake Wine (the supervisor, a private Wine lock) with the
    /// wrapping host, and a ready Sikarugir template.
    async fn world_with(d: &Path, act: Act) -> (Services, Arc<InstallerHost>, Arc<RecordingSink>) {
        use wtm_supervisor::{DevLockPolicy, SupervisorConfig, Timings};
        let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let cfg = SupervisorConfig::new(
            wtm_supervisor::config::current_session().unwrap(),
            d,
            &d.join("logs"),
            catalog.signatures.clone(),
        )
        .with_lock(DevLockPolicy::At(d.join("wine.lock")))
        .with_timings(Timings {
            quiet_after_exit: Duration::from_millis(300),
            quiet_poll: Duration::from_millis(100),
            drain_grace: Duration::from_millis(500),
            quiet_wait: Duration::from_secs(2),
            ..Timings::default()
        });
        let sup: Arc<dyn PrefixProcesses> = Arc::new(wtm_supervisor::Supervisor::with_displays(
            cfg,
            std::sync::Arc::new(wtm_supervisor::os::SystemOs),
            wtm_supervisor::displays::SetDisplays::fixed(),
        ));
        let host = Arc::new(InstallerHost {
            inner: sup,
            data: d.to_path_buf(),
            act,
            seen: Mutex::new(Vec::new()),
        });
        let provider = FakeRuntimeProvider::with_catalog(catalog, d, MacVersion::new(26, 6, 0))
            .with_fake_binaries(FakeWineBins::locate().unwrap());
        let seams = Seams::new()
            .with_runtime_provider(Arc::new(provider))
            .with_prefix_processes(host.clone());
        let bus = EventBus::new();
        let rec = RecordingSink::new();
        bus.add(rec.clone());
        let s = Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(d.to_path_buf()),
            seams,
        };
        let job = crate::services::prefix::template_build(
            &s,
            wtm_model::ArtifactId::new("runtime/sikarugir-11.0_1").unwrap(),
            false,
        )
        .await
        .unwrap();
        let t = match s.jobs.wait(job.job).await.unwrap().result {
            JobResult::Template(t) => t,
            other => panic!("{other:?}"),
        };
        // Ready even when `cargo xtask testapps` has not built the canary programs.
        let tdir = wtm_runtime::template::template_dir(d, &t.template);
        let mut report = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
        (s, host, rec)
    }

    fn installer_file(d: &Path, name: &str) -> PathBuf {
        let dir = d.join("Downloads/gog");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        let mut b = importing(X86, &["kernel32.dll"]);
        b.extend_from_slice(b"Inno Setup Setup Data (6.2.2)");
        std::fs::write(&p, b).unwrap();
        std::fs::write(
            dir.join(format!("{}-1.bin", name.trim_end_matches(".exe"))),
            [0u8; 64],
        )
        .unwrap();
        p
    }

    /// Short waits for the fake installers (the product's are 3 h and 10 s).
    const FAST: Timing = Timing {
        deadline: Duration::from_secs(60),
        grace: Duration::from_secs(1),
    };

    async fn install_from(
        s: &Services,
        path: &Path,
        o: InstallerOptions,
    ) -> Result<InstallFromResult, CoreError> {
        install_with(s, path, o, FAST).await
    }

    async fn install_with(
        s: &Services,
        path: &Path,
        o: InstallerOptions,
        timing: Timing,
    ) -> Result<InstallFromResult, CoreError> {
        let job = start(s, path.to_string_lossy().into_owned(), o, timing).await?;
        match s.jobs.wait(job.job).await?.result {
            JobResult::GameInstalled(r) => Ok(r),
            other => panic!("{other:?}"),
        }
    }

    /// No Wine process of the prefix at `pfx` is left (the leak sweep's attribution: recorded pids,
    /// a cwd inside the prefix, its server).
    fn no_leaks(pfx: &Path) {
        let r = wtm_testkit::leaks::LeakSweep::new()
            .prefix(pfx)
            .settle(Duration::from_secs(5))
            .unwrap();
        assert!(r.is_clean(), "{r}");
    }

    fn letters(pfx: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.len() == 2)
            .collect();
        v.sort();
        v
    }

    /// Exit 7's path on fake Wine: an Inno installer runs silently in the game's new prefix with its
    /// folder on `i:`; the exe comes from the uninstall key; the record names the install root; `i:`
    /// is gone, there is no `z:`, and no Wine process is left.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_inno_installer_installs_a_game_into_its_own_prefix() {
        let d = tempfile::tempdir().unwrap();
        let (s, host, rec) = world_with(d.path(), Act::InnoKey).await;
        let setup = installer_file(d.path(), "setup_super_game_1.2_(345).exe");
        let r = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        assert_eq!(r.installer_kind, InstallerKind::Inno);
        assert_eq!(r.game.title, "Super Game Deluxe");
        let root = d.path().join("library/super-game");
        assert_eq!(r.exe.as_path(), root.join("Game/SuperGame.exe"));
        assert_eq!(r.prefix.as_str(), "g-super-game-67e29fb3");
        let seen = host.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(
            seen[0].starts_with(
                "I:\\setup_super_game_1.2_(345).exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- \
                 /DIR=D:\\Game /LOG=C:\\windows\\temp\\wintomac-installer.log i="
            ),
            "{seen:?}"
        );
        assert!(
            seen[0].ends_with("Downloads/gog"),
            "i: was the installer's folder: {seen:?}"
        );
        // The record: schema 2, the install root, the id from before the exe was known.
        let rec_on_disk = index::get(d.path(), &r.game.id).unwrap().unwrap();
        assert_eq!(rec_on_disk.install_root.as_ref().unwrap().as_path(), root);
        assert_eq!(rec_on_disk.slug, "super-game");
        assert!(r.game.id.as_str().starts_with("local:"));
        // The prefix: d: → the install root, no i:, no z:; role Game; no server.
        let dir = wtm_prefix::layout::prefix_dir(d.path(), &r.prefix);
        let p = wtm_prefix::layout::load(&dir).unwrap();
        assert_eq!(
            p.meta.role,
            wtm_model::PrefixRole::Game {
                game: r.game.id.clone()
            }
        );
        let pfx = p.pfx.as_path();
        assert_eq!(std::fs::read_link(pfx.join("dosdevices/d:")).unwrap(), root);
        let l = letters(pfx);
        assert!(
            l.contains(&"c:".to_owned())
                && !l.contains(&"i:".to_owned())
                && !l.contains(&"z:".to_owned()),
            "{l:?}"
        );
        assert!(
            matches!(&p.meta.drives, wtm_model::DrivePolicy::Scoped { map } if !map.iter().any(|m| m.letter == wtm_model::DriveLetter::I))
        );
        assert!(!wtm_prefix::server::server_running(pfx), "no Wine is left");
        assert!(rec.events().iter().any(|e| matches!(
            e,
            CoreEvent::Library(LibraryEvent::Changed { ids }) if ids == &vec![r.game.id.clone()]
        )));
        // It is a library game now; a second install of the same title gets its own folder.
        let again = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        assert_eq!(again.prefix.as_str(), "g-super-game-2-67e29fb3");
        assert_ne!(again.game.id, r.game.id);
    }

    /// GOG's play task gives the exe and its arguments; `--title` names the game.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_gog_play_task_gives_the_exe_and_its_arguments() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::Gog).await;
        let setup = installer_file(d.path(), "setup_gog_game_1.0.exe");
        let r = install_from(
            &s,
            &setup,
            InstallerOptions {
                title: Some("My Title".into()),
                interactive: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(r.game.title, "My Title");
        assert_eq!(r.prefix.as_str(), "g-my-title-67e29fb3");
        let rec = index::get(d.path(), &r.game.id).unwrap().unwrap();
        assert_eq!(rec.args, ["-windowed"]);
        assert_eq!(
            rec.exe.as_path(),
            d.path().join("library/my-title/bin/Game.exe")
        );
    }

    /// An installer that installs nothing fails by name and leaves no folder, prefix or record; one
    /// that fails keeps what it wrote, with `i:` removed all the same.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_or_empty_install_adds_no_game() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::Nothing).await;
        let setup = installer_file(d.path(), "setup_empty.exe");
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        assert!(e.message.contains("no Windows program"), "{}", e.message);
        assert!(!d.path().join("library/empty").exists());
        assert!(
            !wtm_prefix::layout::prefix_dir(
                d.path(),
                &PrefixId::game("empty", "67e29fb3").unwrap()
            )
            .exists()
        );
        assert!(index::list(d.path()).unwrap().is_empty());

        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::Fails).await;
        let setup = installer_file(d.path(), "setup_broken.exe");
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
        assert!(e.message.contains("code 2"), "{}", e.message);
        let id = PrefixId::game("broken", "67e29fb3").unwrap();
        let p = wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(d.path(), &id)).unwrap();
        assert!(!letters(p.pfx.as_path()).contains(&"i:".to_owned()));
        assert!(index::list(d.path()).unwrap().is_empty());
    }

    /// Refused before any job: a missing file, a non-program, a data root too short of space is
    /// WP-4.10's (stub: today's check).
    #[tokio::test]
    async fn bad_installers_are_refused_before_a_job_starts() {
        let d = tempfile::tempdir().unwrap();
        let s = Services::for_tests(Seams::new());
        let e = run(
            &s,
            d.path().join("nope.exe").to_string_lossy().into_owned(),
            InstallerOptions::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        let txt = d.path().join("readme.exe");
        std::fs::write(&txt, "hello").unwrap();
        let e = run(
            &s,
            txt.to_string_lossy().into_owned(),
            InstallerOptions::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidInput);
        let e = super::super::game_run_installer(
            &s,
            "relative.exe".into(),
            InstallerOptions::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidInput);
        assert!(s.jobs.snapshot().is_empty());
    }

    /// Task 4: an installer that leaves a program running ("launch now") does not hold the job: what
    /// it left gets the grace, then every process of the prefix is ended, its server is gone, `i:` is
    /// removed and the game is added; no Wine process is left.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_an_installer_leaves_running_is_stopped() {
        let d = tempfile::tempdir().unwrap();
        let (s, host, _) = world_with(d.path(), Act::LeavesRunning).await;
        let setup = installer_file(d.path(), "setup_super_game_1.2.exe");
        let r = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        assert_eq!(
            r.exe.as_path(),
            d.path().join("library/super-game/Game/SuperGame.exe")
        );
        assert_eq!(host.seen.lock().unwrap().len(), 1);
        let p =
            wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(d.path(), &r.prefix)).unwrap();
        assert!(!wtm_prefix::server::server_running(p.pfx.as_path()));
        assert!(!letters(p.pfx.as_path()).contains(&"i:".to_owned()));
        no_leaks(p.pfx.as_path());
    }

    /// The job's cancel ends the installer and every process of its prefix: `Cancelled`, no game,
    /// and an install that wrote nothing loses its folder and its prefix; nothing is left running.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancelled_install_ends_its_installer_and_adds_no_game() {
        let d = tempfile::tempdir().unwrap();
        let (s, host, _) = world_with(d.path(), Act::Hangs).await;
        let setup = installer_file(d.path(), "setup_slow.exe");
        let job = start(
            &s,
            setup.to_string_lossy().into_owned(),
            InstallerOptions::default(),
            FAST,
        )
        .await
        .unwrap();
        let t0 = std::time::Instant::now();
        while host.seen.lock().unwrap().is_empty() {
            assert!(
                t0.elapsed() < Duration::from_secs(60),
                "the installer started"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Let the fake installer get going before the cancel.
        tokio::time::sleep(Duration::from_millis(500)).await;
        s.jobs.cancel(job.job).unwrap();
        let e = s.jobs.wait(job.job).await.unwrap_err();
        assert!(e.is_cancellation(), "{e:?}");
        assert!(index::list(d.path()).unwrap().is_empty());
        assert!(!d.path().join("library/slow").exists());
        let id = PrefixId::game("slow", "67e29fb3").unwrap();
        let dir = wtm_prefix::layout::prefix_dir(d.path(), &id);
        assert!(
            !dir.exists(),
            "an install that wrote nothing keeps no prefix"
        );
        no_leaks(&dir.join("pfx"));
    }

    /// The deadline ends an installer that never finishes: `Timeout`, no game, nothing left running.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_installer_past_its_deadline_is_stopped() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::Hangs).await;
        let setup = installer_file(d.path(), "setup_forever.exe");
        let e = install_with(
            &s,
            &setup,
            InstallerOptions::default(),
            Timing {
                deadline: Duration::from_secs(2),
                grace: Duration::from_secs(1),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Timeout, "{e:?}");
        assert!(e.message.contains("after 2 s"), "{}", e.message);
        // The log the installer wrote before it hung is named, kept outside the prefix.
        let own = e
            .message
            .split("Its own log: ")
            .nth(1)
            .unwrap_or_else(|| panic!("no own log in {}", e.message));
        let own = PathBuf::from(own);
        assert!(own.starts_with(d.path().join("logs")), "{}", own.display());
        assert!(
            std::fs::read_to_string(&own)
                .unwrap()
                .contains("Extracting files.")
        );
        assert!(index::list(d.path()).unwrap().is_empty());
        let dir = wtm_prefix::layout::prefix_dir(
            d.path(),
            &PrefixId::game("forever", "67e29fb3").unwrap(),
        );
        assert!(!dir.exists());
        no_leaks(&dir.join("pfx"));
    }

    /// An installer that does not install on `D:` (an unknown one's default `C:\Program Files\…`):
    /// the job fails by naming where the game went and saying to choose `D:\Game`, and keeps the
    /// prefix with what was installed (only an install that changed nothing loses its prefix).
    /// `i:` is gone.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_install_outside_d_is_named_and_its_prefix_kept() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::ProgramFiles).await;
        // An unknown kind: no Inno or NSIS marker.
        let dir = d.path().join("Downloads");
        std::fs::create_dir_all(&dir).unwrap();
        let setup = dir.join("SuperGameSetup.exe");
        std::fs::write(&setup, importing(X86, &["kernel32.dll"])).unwrap();
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
        assert!(
            e.message.contains("C:\\Program Files\\Super Game"),
            "{}",
            e.message
        );
        assert!(
            e.message.contains("choose D:\\Game when it asks"),
            "an unknown installer already ran with its windows: {}",
            e.message
        );
        assert!(!e.message.contains("--interactive"), "{}", e.message);
        let id = PrefixId::game("supergamesetup", "67e29fb3").unwrap();
        assert!(e.message.contains(id.as_str()), "{}", e.message);
        let p = wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(d.path(), &id)).unwrap();
        assert!(
            p.pfx
                .as_path()
                .join("drive_c/Program Files/Super Game/SuperGame.exe")
                .is_file(),
            "what was installed is kept"
        );
        assert!(!letters(p.pfx.as_path()).contains(&"i:".to_owned()));
        assert!(index::list(d.path()).unwrap().is_empty());

        // A silent known kind says --interactive.
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::ProgramFiles).await;
        let setup = installer_file(d.path(), "setup_super_game_1.0.exe");
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert!(
            e.message
                .contains("--interactive and choose D:\\Game as the folder"),
            "{}",
            e.message
        );
    }

    /// msiexec's "reboot required" (3010) is a success: the game is added, the reboot ignored.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_msi_that_asks_for_a_reboot_installs() {
        let d = tempfile::tempdir().unwrap();
        let (s, host, _) = world_with(d.path(), Act::MsiReboot).await;
        let dir = d.path().join("Downloads");
        std::fs::create_dir_all(&dir).unwrap();
        let setup = dir.join("SuperGame.msi");
        let mut msi = OLE2.to_vec();
        msi.extend_from_slice(&[0; 504]);
        std::fs::write(&setup, msi).unwrap();
        let r = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        assert_eq!(r.installer_kind, InstallerKind::Msi);
        assert_eq!(
            r.exe.as_path(),
            d.path().join("library/supergame/Game/SuperGame.exe")
        );
        let seen = host.seen.lock().unwrap().clone();
        assert!(
            seen[0].starts_with("C:\\windows\\system32\\msiexec.exe /i I:\\SuperGame.msi "),
            "{seen:?}"
        );
        assert!(seen[0].contains("/qn /norestart"), "{seen:?}");
    }

    /// The slug is held from the pick to the job's end, so two installs of one title never share a
    /// folder; a library game (a `game add` record, its prefix not made yet) keeps its slug too.
    #[tokio::test(flavor = "multi_thread")]
    async fn slugs_are_reserved_and_library_games_keep_theirs() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::InnoKey).await;
        let setup = installer_file(d.path(), "setup_super_game_1.2.exe");
        // Two jobs started before either runs.
        let a = start(
            &s,
            setup.to_string_lossy().into_owned(),
            InstallerOptions::default(),
            FAST,
        )
        .await
        .unwrap();
        let b = start(
            &s,
            setup.to_string_lossy().into_owned(),
            InstallerOptions::default(),
            FAST,
        )
        .await
        .unwrap();
        let mut prefixes = Vec::new();
        for job in [a, b] {
            match s.jobs.wait(job.job).await.unwrap().result {
                JobResult::GameInstalled(r) => prefixes.push(r.prefix.as_str().to_owned()),
                other => panic!("{other:?}"),
            }
        }
        prefixes.sort();
        assert_eq!(
            prefixes,
            ["g-super-game-2-67e29fb3", "g-super-game-67e29fb3"]
        );
        // Both locks are released at the jobs' end.
        for slug in ["super-game", "super-game-2"] {
            wtm_prefix::lock::PrefixLock::acquire(d.path(), &install_lock(slug), Duration::ZERO)
                .unwrap();
        }
        // A `game add` record named "Other Game", never launched (no folder, no prefix).
        let exe = d.path().join("elsewhere/Other.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, importing(X64, &["kernel32.dll"])).unwrap();
        index::put(
            d.path(),
            &Record {
                id: index::fresh_local_id().unwrap(),
                title: "Other Game".into(),
                slug: "other-game".into(),
                exe: UnixPath::new(&exe).unwrap(),
                install_root: None,
                args: Vec::new(),
            },
        )
        .unwrap();
        let setup = installer_file(d.path(), "setup_other_game_1.0.exe");
        let r = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        assert_eq!(r.prefix.as_str(), "g-other-game-2-67e29fb3");
    }

    /// Finding W (row 67): an Inno installer that refuses a drive's root as its folder, as GOG's
    /// offline installers do (no `AllowRootDirectory`), installs silently: it is given `D:\Game`,
    /// the game lands in `library/<slug>/Game/`, `d:` is still the game's folder, and the record's
    /// install root is that folder. Given `D:\` (the folder before this fix) the same fake ends
    /// with code 3 and Inno's message, which is what the real one did.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_inno_installer_that_refuses_a_drive_root_installs_into_d_game() {
        let old: Vec<String> = ["I:\\setup.exe", "/VERYSILENT", "/DIR=D:\\"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(inno_refuses(&old), Some(INNO_ROOT_REFUSED));
        assert_eq!(
            inno_refuses(&["/dir=\"d:\"".to_owned()]),
            Some(INNO_ROOT_REFUSED)
        );
        assert_eq!(inno_refuses(&["/DIR=D:\\Game".to_owned()]), None);

        let d = tempfile::tempdir().unwrap();
        let (s, host, _) = world_with(d.path(), Act::InnoStrict).await;
        let setup = installer_file(d.path(), "setup_parallaxis_demo_0.1.0h_(94601).exe");
        let r = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        assert_eq!(r.installer_kind, InstallerKind::Inno);
        let root = d.path().join("library/parallaxis-demo");
        assert_eq!(r.exe.as_path(), root.join("Game/SuperGame.exe"));
        assert!(r.exe.as_path().starts_with(&root), "inside library/<slug>/");
        let seen = host.seen.lock().unwrap().clone();
        assert!(seen[0].contains(" /DIR=D:\\Game "), "{seen:?}");
        let rec = index::get(d.path(), &r.game.id).unwrap().unwrap();
        assert_eq!(rec.install_root.as_ref().unwrap().as_path(), root);
        let p =
            wtm_prefix::layout::load(&wtm_prefix::layout::prefix_dir(d.path(), &r.prefix)).unwrap();
        assert_eq!(
            std::fs::read_link(p.pfx.as_path().join("dosdevices/d:")).unwrap(),
            root,
            "d: is the game's folder, as before"
        );
        // It plays with that same d:, the entry under the subfolder.
        let target = crate::api::PlanTarget::Game(r.game.id.clone());
        assert_eq!(
            super::super::launch_drive_root(&s, &target)
                .await
                .unwrap()
                .as_path(),
            root
        );
        let subject =
            super::super::record_subject(&rec, interim::scan_exe(rec.exe.as_path()).unwrap())
                .unwrap();
        let install = subject.game.install.unwrap();
        assert_eq!(install.root.as_path(), root);
        assert_eq!(install.entry.exe.as_str(), "Game/SuperGame.exe");
        no_leaks(p.pfx.as_path());
    }

    /// `--interactive` gives the same folder: Inno's own windows open on `D:\Game` (and it logs).
    #[tokio::test(flavor = "multi_thread")]
    async fn an_interactive_inno_install_is_offered_d_game() {
        let d = tempfile::tempdir().unwrap();
        let (s, host, _) = world_with(d.path(), Act::InnoStrict).await;
        let setup = installer_file(d.path(), "setup_super_game_1.0.exe");
        let r = install_from(
            &s,
            &setup,
            InstallerOptions {
                title: None,
                interactive: true,
            },
        )
        .await
        .unwrap();
        let seen = host.seen.lock().unwrap().clone();
        assert!(
            seen[0].starts_with(
                "I:\\setup_super_game_1.0.exe /SP- /DIR=D:\\Game \
                 /LOG=C:\\windows\\temp\\wintomac-installer.log i="
            ),
            "{seen:?}"
        );
        assert!(!seen[0].contains("/VERYSILENT"), "{seen:?}");
        assert_eq!(
            r.exe.as_path(),
            d.path().join("library/super-game/Game/SuperGame.exe")
        );
    }

    /// A failing installer's error says how it was run, what `D:` is and where its own log is: the
    /// Inno log is copied out of the prefix beside the run's tool log, so it is still there when
    /// the install's clean-up deletes the prefix.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_installer_names_its_command_line_and_its_own_log() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::Fails).await;
        let setup = installer_file(d.path(), "setup_broken.exe");
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
        let m = &e.message;
        assert!(m.starts_with("the installer ended with code 2."), "{m}");
        assert!(
            m.contains(
                "It ran as `I:\\setup_broken.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- \
                 /DIR=D:\\Game /LOG=C:\\windows\\temp\\wintomac-installer.log`"
            ),
            "{m}"
        );
        let root = d.path().join("library/broken");
        assert!(
            m.contains(&format!("D: the game's folder {}", root.display())),
            "{m}"
        );
        let own = m
            .split("Its own log: ")
            .nth(1)
            .and_then(|r| r.split(". Wine's output: ").next())
            .unwrap_or_else(|| panic!("no own log in {m}"));
        let own = PathBuf::from(own);
        assert!(own.starts_with(d.path().join("logs")), "{}", own.display());
        assert!(
            own.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".installer.log")
        );
        assert!(
            std::fs::read_to_string(&own)
                .unwrap()
                .contains("could not write half.exe")
        );
        assert!(m.contains("Wine's output: "), "{m}");
        assert!(!m.contains("  "), "{m}");

        // An installer that writes no log says so.
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            keep_installer_log(&tmp.path().join("pfx"), &tmp.path().join("t.log")),
            None
        );
    }

    /// A GOG installer that put its game in `D:\Game` and left no usable uninstall key (its icon a
    /// `.ico`, its location holding more than one exe): the play task in `D:\Game\goggame-*.info`
    /// gives the exe and its arguments, found in the subfolder before `D:\` is scanned.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_gog_play_task_in_d_game_gives_the_exe_and_its_arguments() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::GogInGame).await;
        let setup = installer_file(d.path(), "setup_gog_sub_game_1.0.exe");
        let r = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap();
        let rec = index::get(d.path(), &r.game.id).unwrap().unwrap();
        let root = d.path().join("library").join(&rec.slug);
        assert_eq!(rec.install_root.unwrap().as_path(), root);
        assert_eq!(r.exe.as_path(), root.join("Game/bin/Play.exe"));
        assert_eq!(rec.exe.as_path(), root.join("Game/bin/Play.exe"));
        assert_eq!(rec.args, ["-windowed"]);
        assert_eq!(r.game.title, "Gog Sub Game");
    }

    /// An installer that made `D:\Game` and left it empty changed nothing: the folder, the
    /// subfolder and the prefix go, as for an install that wrote nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_empty_game_subfolder_is_cleaned_up_like_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::EmptyFolder).await;
        let setup = installer_file(d.path(), "setup_hollow.exe");
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        assert!(!d.path().join("library/hollow").exists());
        let id = PrefixId::game("hollow", "67e29fb3").unwrap();
        assert!(!wtm_prefix::layout::prefix_dir(d.path(), &id).exists());
        assert!(index::list(d.path()).unwrap().is_empty());
    }

    /// An install made before the `D:\Game` subfolder (its files right in `library/<slug>/`, which
    /// is also where an installer that ignores its folder puts them) keeps working: its exe is
    /// still picked there (the uninstall key, GOG's play task, the scan), its record still plans
    /// with `d:` its folder and the entry under it, and `game remove --delete-files` removes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_install_at_the_old_place_is_still_found() {
        let d = tempfile::tempdir().unwrap();
        let (s, _host, _) = world_with(d.path(), Act::Nothing).await;
        let root = d.path().join("library/old-game");
        let pfx = d.path().join("old-pfx");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(&pfx).unwrap();
        let hive = "WINE REGISTRY Version 2\n;; All keys relative to \\\\Machine\n\n#arch=win64\n";
        std::fs::write(pfx.join("system.reg"), hive).unwrap();
        std::fs::write(pfx.join("user.reg"), hive).unwrap();
        std::fs::write(root.join("OldGame.exe"), importing(X64, &["d3d11.dll"])).unwrap();
        // The scan, at the root.
        let p = pick_exe(&root, &pfx, &["old game"]).unwrap();
        assert_eq!(p.exe, root.join("OldGame.exe"));
        // GOG's play task at the root.
        std::fs::write(root.join("bin/Play.exe"), importing(X64, &["d3d11.dll"])).unwrap();
        std::fs::write(
            root.join("goggame-2.info"),
            r#"{"name":"Old Game","playTasks":[{"isPrimary":true,"type":"FileTask","path":"bin\\Play.exe"}]}"#,
        )
        .unwrap();
        assert_eq!(
            pick_exe(&root, &pfx, &["old game"]).unwrap().exe,
            root.join("bin/Play.exe")
        );
        // The uninstall key naming `D:\OldGame.exe`.
        wtm_prefix::hive::edit_offline(
            &pfx,
            &[RegOp {
                hive: Hive::System,
                key: "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Old_is1".into(),
                value: "DisplayIcon".into(),
                data: Some(RegData::Sz("D:\\OldGame.exe".into())),
            }],
            1,
        )
        .unwrap();
        assert_eq!(
            pick_exe(&root, &pfx, &["old game"]).unwrap().exe,
            root.join("OldGame.exe")
        );
        assert_eq!(install_dirs(&root), vec![root.clone()]);
        // A `Game` folder of the game's own does not hide the root's exe from the scan.
        let other = d.path().join("library/other");
        std::fs::create_dir_all(other.join("Game/data")).unwrap();
        std::fs::write(other.join("Other.exe"), importing(X64, &["d3d11.dll"])).unwrap();
        assert_eq!(
            pick_exe(&other, &pfx, &["other"]).unwrap().exe,
            other.join("Other.exe")
        );

        // The record an earlier install wrote: `d:` is its folder, the entry right under it.
        let rec = Record {
            id: index::fresh_local_id().unwrap(),
            title: "Old Game".into(),
            slug: "old-game".into(),
            exe: UnixPath::new(root.join("OldGame.exe")).unwrap(),
            install_root: Some(UnixPath::new(&root).unwrap()),
            args: Vec::new(),
        };
        index::put(d.path(), &rec).unwrap();
        let target = crate::api::PlanTarget::Game(rec.id.clone());
        assert_eq!(
            super::super::launch_drive_root(&s, &target)
                .await
                .unwrap()
                .as_path(),
            root
        );
        let subject =
            super::super::record_subject(&rec, interim::scan_exe(rec.exe.as_path()).unwrap())
                .unwrap();
        assert_eq!(
            subject.game.install.unwrap().entry.exe.as_str(),
            "OldGame.exe"
        );
        // A new install of the same title does not touch it (its folder is in use).
        let setup = installer_file(d.path(), "setup_old_game_2.0.exe");
        let e = install_from(&s, &setup, InstallerOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        let took = e
            .message
            .split("left no Windows program in ")
            .nth(1)
            .and_then(|r| r.split(';').next())
            .unwrap_or_else(|| panic!("no folder in {}", e.message));
        assert_ne!(PathBuf::from(took), root, "{}", e.message);
        assert!(
            PathBuf::from(took).starts_with(d.path().join("library")),
            "{}",
            e.message
        );
        assert!(root.join("OldGame.exe").is_file());
        // Uninstall removes the old folder whole.
        let job = super::super::game_remove(&s, rec.id.clone(), true)
            .await
            .unwrap();
        s.jobs.wait(job.job).await.unwrap();
        assert!(!root.exists());
        assert!(index::get(d.path(), &rec.id).unwrap().is_none());
    }
}
