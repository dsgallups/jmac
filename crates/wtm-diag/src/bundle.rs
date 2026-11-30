//! The diagnostics bundle (ARCHITECTURE §18; M4 exit criterion 5; kickoff WP-4.4 tasks 8–9):
//! `$DATA/diag/bundles/<stamp>.zip` and its `<stamp>-ISSUE.md`, sent nowhere.
//!
//! - **An allowlist, not a sweep.** A bundle holds only what [`plan`] names:
//!   - `doctor.txt`: the doctor report the core rendered;
//!   - `canary/last.toml` and `canary/report.json`: the last canary run;
//!   - per session (the last [`SESSIONS`], or a game's), the files of [`SESSION_FILES`]: `plan.json`,
//!     `inputs.json`, `env.redacted`, `outcome.json`, the loop's markers (`attempt.txt`,
//!     `play.txt`), the Game Mode timeline (WP-4.2's `game_mode.csv` and `gamepolicyd.log`), the
//!     fallback history (`fallback.json`, reserved), `hud.csv` (its first [`HUD_CAP`] bytes) and
//!     `wine.log` (its last [`WINE_LOG_CAP`] bytes). Each attempt of the self-healing loop is its
//!     own session (M4 contracts E8), so the attempts are the fallback history too.
//!   - `crash/<name>.log`: the newest [`CRASH_LOGS`] crash reports;
//!   - `app.log`: its last [`APP_LOG_CAP`] bytes.
//! - **Refused by construction** ([`refused`]): Steam's config and account files
//!   (`config.vdf`, `loginusers.vdf`, `localconfig.vdf`, `sharedconfig.vdf`, every `*.vdf`,
//!   `account.config`, `ssfn*`), anything under a `userdata` or `config` folder of a Steam
//!   install, Keychain files and anything named like a token. A symlink, a file outside its root
//!   and a non-regular file are skipped too, so a planted `wine.log → account.config` link
//!   cannot smuggle one in.
//! - **Redacted**: every entry passes through [`crate::redact::Redactor`] on its way into the zip
//!   (binary entries are never added: the allowlist holds text files only).
//! - **`ISSUE.md`** ([`issue`]): a pre-filled title and body (versions, the failed checks, the
//!   last sessions' outcomes), redacted, inside the zip and beside it.

use crate::redact::Redactor;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

/// Sessions a bundle covers.
pub const SESSIONS: usize = 5;
/// Crash reports a bundle covers.
pub const CRASH_LOGS: usize = 5;
/// `wine.log`: its last 2 MiB.
pub const WINE_LOG_CAP: u64 = 2 << 20;
/// `hud.csv`: its first 1 MiB (about 25 000 frames).
pub const HUD_CAP: u64 = 1 << 20;
/// `app.log`: its last 256 KiB.
pub const APP_LOG_CAP: u64 = 256 << 10;
/// Any other allowlisted file: its first 1 MiB.
pub const FILE_CAP: u64 = 1 << 20;

/// How much of a file goes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    Head(u64),
    Tail(u64),
}

/// The files of a session directory a bundle takes, with their caps. The loop's markers and the
/// Game Mode timeline carry WP-4.2's names (ARCHITECTURE §7.7; contract-changes "M4: WP-4.4"
/// request R5, applied by Core at the merge); `fallback.json` stays reserved for a fallback
/// history beside `outcome.json`. A missing file is skipped.
pub const SESSION_FILES: [(&str, Cap); 11] = [
    ("plan.json", Cap::Head(FILE_CAP)),
    ("inputs.json", Cap::Head(FILE_CAP)),
    ("env.redacted", Cap::Head(FILE_CAP)),
    ("outcome.json", Cap::Head(FILE_CAP)),
    ("attempt.txt", Cap::Head(FILE_CAP)),
    ("play.txt", Cap::Head(FILE_CAP)),
    ("game_mode.csv", Cap::Head(FILE_CAP)),
    ("gamepolicyd.log", Cap::Tail(FILE_CAP)),
    ("fallback.json", Cap::Head(FILE_CAP)),
    ("hud.csv", Cap::Head(HUD_CAP)),
    ("wine.log", Cap::Tail(WINE_LOG_CAP)),
];

/// One entry of a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// `path` (under `root`), capped, as `zip_name`.
    File {
        zip_name: String,
        path: PathBuf,
        root: PathBuf,
        cap: Cap,
    },
    /// Text the core made (the doctor report).
    Text { zip_name: String, text: String },
}

impl Entry {
    pub fn zip_name(&self) -> &str {
        match self {
            Entry::File { zip_name, .. } | Entry::Text { zip_name, .. } => zip_name,
        }
    }
}

/// What a bundle is built from (the core gathers it).
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// The doctor report, as `key=value` lines.
    pub doctor: String,
    /// `$DATA` (the canary store lives under `diag/canaries`).
    pub data: PathBuf,
    /// The log root (`<logs>/sessions`, `<logs>/crash`, `<logs>/app.log`).
    pub logs: PathBuf,
    /// The session directories to include, newest first ([`recent_sessions`]).
    pub sessions: Vec<PathBuf>,
}

/// Whether a path must never reach a bundle, whatever named it (module docs).
pub fn refused(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".vdf")
        || name == "account.config"
        || name.starts_with("ssfn")
        || name.contains("keychain")
        || name.contains("token")
        || name.contains("cookie")
        || name.ends_with(".sqlite")
        || name.ends_with(".db")
    {
        return true;
    }
    let comps: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    comps.windows(2).any(|w| {
        (w[0] == "steam" || w[0] == "steamlibrary" || w[0].starts_with("steam-"))
            && (w[1] == "userdata" || w[1] == "config")
    }) || comps.iter().any(|c| c == "userdata" || c == "keychains")
}

/// A regular file (not a symlink) inside `root`, and not refused.
fn admissible(path: &Path, root: &Path) -> bool {
    if refused(path) {
        return false;
    }
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !m.file_type().is_file() {
        return false;
    }
    match (std::fs::canonicalize(path), std::fs::canonicalize(root)) {
        (Ok(p), Ok(r)) => p.starts_with(r),
        _ => false,
    }
}

/// The session directories under `<logs>/sessions/<game>/<ts>/` (those with a `plan.json`),
/// newest first by their `<ts>` name and then modification time, at most `n`, only `game`'s
/// when given (the `game` field of their `plan.json`).
pub fn recent_sessions(logs: &Path, game: Option<&str>, n: usize) -> Vec<PathBuf> {
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let root = logs.join("sessions");
    for g in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        if !g.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        for s in std::fs::read_dir(g.path()).into_iter().flatten().flatten() {
            let p = s.path();
            let plan = p.join("plan.json");
            if !plan.is_file() {
                continue;
            }
            if let Some(want) = game {
                let ok = std::fs::read_to_string(&plan)
                    .ok()
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .and_then(|v| v.get("game").and_then(|g| g.as_str()).map(str::to_owned))
                    .is_some_and(|g| g == want);
                if !ok {
                    continue;
                }
            }
            let t = std::fs::metadata(&plan)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            all.push((t, p));
        }
    }
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    all.into_iter().take(n).map(|(_, p)| p).collect()
}

/// The entries of a bundle (the allowlist of the module docs), in zip order.
pub fn plan(s: &Sources) -> Vec<Entry> {
    let mut out = vec![Entry::Text {
        zip_name: "doctor.txt".into(),
        text: s.doctor.clone(),
    }];
    let canaries = s.data.join("diag/canaries");
    let last = canaries.join("last.toml");
    if admissible(&last, &canaries) {
        out.push(Entry::File {
            zip_name: "canary/last.toml".into(),
            path: last.clone(),
            root: canaries.clone(),
            cap: Cap::Head(FILE_CAP),
        });
        if let Some(report) = crate::canary_store::last(&s.data).map(|l| PathBuf::from(l.report))
            && admissible(&report, &canaries)
        {
            out.push(Entry::File {
                zip_name: "canary/report.json".into(),
                path: report,
                root: canaries.clone(),
                cap: Cap::Head(FILE_CAP),
            });
        }
    }
    let sessions_root = s.logs.join("sessions");
    for dir in &s.sessions {
        let rel = dir
            .strip_prefix(&sessions_root)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_else(|_| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        for (name, cap) in SESSION_FILES {
            let p = dir.join(name);
            if admissible(&p, &sessions_root) {
                out.push(Entry::File {
                    zip_name: format!("sessions/{rel}/{name}"),
                    path: p,
                    root: sessions_root.clone(),
                    cap,
                });
            }
        }
    }
    let crash = s.logs.join("crash");
    let mut crashes: Vec<PathBuf> = std::fs::read_dir(&crash)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log"))
        .collect();
    crashes.sort();
    for p in crashes.into_iter().rev().take(CRASH_LOGS) {
        if admissible(&p, &crash) {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(Entry::File {
                zip_name: format!("crash/{n}"),
                path: p,
                root: crash.clone(),
                cap: Cap::Head(FILE_CAP),
            });
        }
    }
    let app = s.logs.join("app.log");
    if admissible(&app, &s.logs) {
        out.push(Entry::File {
            zip_name: "app.log".into(),
            path: app,
            root: s.logs.clone(),
            cap: Cap::Tail(APP_LOG_CAP),
        });
    }
    out
}

/// The bytes of a capped file (a tail starts at the next line).
fn read_capped(p: &Path, cap: Cap) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    let mut buf = Vec::new();
    match cap {
        Cap::Head(n) => {
            f.take(n).read_to_end(&mut buf)?;
        }
        Cap::Tail(n) if len > n => {
            f.seek(SeekFrom::Start(len - n))?;
            f.read_to_end(&mut buf)?;
            if let Some(i) = buf.iter().position(|b| *b == b'\n') {
                buf.drain(..=i);
            }
            let note = format!("[jmac: the first {} bytes were left out]\n", len - n);
            buf.splice(0..0, note.into_bytes());
        }
        Cap::Tail(_) => {
            f.read_to_end(&mut buf)?;
        }
    }
    Ok(buf)
}

/// The pre-filled issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub title: String,
    pub body: String,
}

/// Facts the issue text names.
#[derive(Debug, Clone, Default)]
pub struct IssueFacts {
    pub wintomac_version: String,
    pub macos: String,
    /// `<id>: <message>` of each failed or warning check.
    pub problems: Vec<String>,
    /// `<game or exe>: <outcome>` of the bundled sessions, newest first.
    pub sessions: Vec<String>,
    /// The game a `--game` bundle is about.
    pub game: Option<String>,
}

/// The issue's title and body (redacted by [`write`] like every entry).
pub fn issue(f: &IssueFacts, zip_name: &str) -> Issue {
    let what = f
        .game
        .clone()
        .or_else(|| f.sessions.first().cloned())
        .unwrap_or_else(|| "diagnostics".into());
    let title = format!("jmac {}: {what} (macOS {})", f.wintomac_version, f.macos);
    let mut body = String::new();
    body.push_str(&format!("# {title}\n\n"));
    body.push_str(
        "## What happened\n\n<!-- What did you do, what did you expect, what did you see? -->\n\n",
    );
    body.push_str(&format!(
        "## System\n\n- jmac {}\n- macOS {}\n\n",
        f.wintomac_version, f.macos
    ));
    body.push_str("## Doctor\n\n");
    if f.problems.is_empty() {
        body.push_str("Every check passed.\n\n");
    } else {
        for p in &f.problems {
            body.push_str(&format!("- {p}\n"));
        }
        body.push('\n');
    }
    body.push_str("## Last sessions\n\n");
    if f.sessions.is_empty() {
        body.push_str("None.\n\n");
    } else {
        for s in &f.sessions {
            body.push_str(&format!("- {s}\n"));
        }
        body.push('\n');
    }
    body.push_str(&format!(
        "## Attachment\n\nAttach `{zip_name}`. It was redacted on this Mac (home folder, account \
         and host names, Steam IDs, personas and tokens) and holds no Steam configuration; read \
         it before you share it. jmac sent nothing anywhere.\n"
    ));
    body.push_str(&format!(
        "\n## Where to send it\n\nOpen a new issue at {ISSUES_URL}, paste this text into it and \
         attach the zip.\n"
    ));
    Issue { title, body }
}

/// Where a bug report goes (WP-4.5.2, G21): the issue tracker of the repository releases come
/// from (DECISIONS "Release location", 2026-11-04; `dsgallups/jmac` since 2026-11-27). The report
/// names it; jmac sends nothing.
pub const ISSUES_URL: &str = "https://github.com/dsgallups/jmac/issues";

/// Why a bundle could not be written.
#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("zip {path}: {message}")]
    Zip { path: PathBuf, message: String },
}

/// What [`write`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub zip: PathBuf,
    pub size: u64,
    pub issue_path: PathBuf,
    pub issue_title: String,
    /// The zip's entry names, in order.
    pub names: Vec<String>,
}

/// The bytes the entries take before compression (the space preflight's estimate).
pub fn estimate(entries: &[Entry]) -> u64 {
    entries
        .iter()
        .map(|e| match e {
            Entry::Text { text, .. } => text.len() as u64,
            Entry::File { path, cap, .. } => {
                let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                match cap {
                    Cap::Head(n) | Cap::Tail(n) => len.min(*n),
                }
            }
        })
        .sum::<u64>()
        .saturating_add(64 << 10)
}

/// A temp file that is removed when dropped unless it was kept: a write that fails half-way
/// (a full disk, a zip error, a failed rename) leaves no `<stamp>.zip.part-<pid>` behind.
struct PartFile {
    path: PathBuf,
    keep: bool,
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Writes `zip` (through a temp file, then a rename) with every entry redacted, plus
/// `ISSUE.md` inside and `<zip stem>-ISSUE.md` beside it. An entry that cannot be read is left
/// out and named in `MISSING.txt`. On any error the temp file is removed.
pub fn write(
    zip: &Path,
    entries: &[Entry],
    r: &Redactor,
    issue: &Issue,
) -> Result<Written, BundleError> {
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| BundleError::Io { path, source }
    };
    let zerr = |e: zip::result::ZipError| BundleError::Zip {
        path: zip.to_path_buf(),
        message: e.to_string(),
    };
    let parent = zip.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(io(parent))?;
    let tmp = zip.with_extension(format!("zip.part-{}", std::process::id()));
    let file = std::fs::File::create(&tmp).map_err(io(&tmp))?;
    let mut part = PartFile {
        path: tmp.clone(),
        keep: false,
    };
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut names = Vec::new();
    let mut missing = Vec::new();
    let mut add = |w: &mut zip::ZipWriter<std::fs::File>, name: &str, text: &str| {
        w.start_file(name, opts).map_err(zerr)?;
        w.write_all(text.as_bytes()).map_err(io(&tmp))?;
        names.push(name.to_owned());
        Ok::<(), BundleError>(())
    };
    let issue_text = r.redact(&issue.body);
    add(&mut w, "ISSUE.md", &issue_text)?;
    for e in entries {
        match e {
            Entry::Text { zip_name, text } => add(&mut w, zip_name, &r.redact(text))?,
            Entry::File {
                zip_name,
                path,
                root,
                cap,
            } => {
                // Checked again at write time: the allowlist's files may have changed since.
                if !admissible(path, root) {
                    missing.push(format!("{zip_name}: refused or gone"));
                    continue;
                }
                match read_capped(path, *cap) {
                    Ok(bytes) => add(&mut w, zip_name, &r.redact_bytes(&bytes))?,
                    Err(e) => missing.push(format!("{zip_name}: {e}")),
                }
            }
        }
    }
    if !missing.is_empty() {
        let text = r.redact(&missing.join("\n"));
        add(&mut w, "MISSING.txt", &text)?;
    }
    w.finish().map_err(zerr)?;
    std::fs::rename(&tmp, zip).map_err(io(zip))?;
    part.keep = true;
    let size = std::fs::metadata(zip).map_err(io(zip))?.len();
    let stem = zip
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "bundle".into());
    let issue_path = parent.join(format!("{stem}-ISSUE.md"));
    std::fs::write(&issue_path, &issue_text).map_err(io(&issue_path))?;
    Ok(Written {
        zip: zip.to_path_buf(),
        size,
        issue_path,
        issue_title: r.redact(&issue.title),
        names,
    })
}

/// The entries of a bundle as `(name, text)`, in zip order (for a preview, and for tests that
/// check what a bundle holds).
pub fn read_entries(zip: &Path) -> Result<Vec<(String, String)>, BundleError> {
    let zerr = |e: zip::result::ZipError| BundleError::Zip {
        path: zip.to_path_buf(),
        message: e.to_string(),
    };
    let f = std::fs::File::open(zip).map_err(|source| BundleError::Io {
        path: zip.to_path_buf(),
        source,
    })?;
    let mut z = zip::ZipArchive::new(f).map_err(zerr)?;
    let mut out = Vec::with_capacity(z.len());
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(zerr)?;
        let name = e.name().map_err(zerr)?.into_owned();
        let mut text = String::new();
        e.read_to_string(&mut text)
            .map_err(|source| BundleError::Io {
                path: zip.join(&name),
                source,
            })?;
        out.push((name, text));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
