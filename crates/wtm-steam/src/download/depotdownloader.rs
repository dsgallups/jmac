//! The DepotDownloader 3.4.0 wrapper (fallback downloader, ARCHITECTURE §12.2 step 6; spike 03
//! Q2), and the two files it leaves behind:
//!
//! - `manifest_<depot>_<gid>.txt` from a `-manifest-only` pass: a header (`Total bytes on disk`)
//!   then `Size Chunks SHA Flags Name` rows;
//! - `.DepotDownloader/depot.config`: raw-deflate protobuf, field 1 = `map<uint32 depot, uint64
//!   manifest>`, which proves a depot finished (the port of `spikes/steam/write_acf.py`).
//!
//! The binary runs as an arm64 subprocess with a cleared environment and
//! `HOME=steam/accounts/<acct8>/dd-home` (0700): DepotDownloader keeps its token in an
//! unencrypted IsolatedStorage `account.config` under `$HOME` [M S03 Q2], so the home is
//! wintomac's own, created only while DepotDownloader is the downloader and deleted at sign-out.
//! Its first run is `-qr -remember-password` (the user scans DepotDownloader's own QR: login (3)
//! of §12.1), later runs `-username <account> -remember-password`. "Access token was rejected"
//! means a re-scan. The account name is kept only in the 0700 home (`username`), and is
//! redacted from our log of its output. `account.config` is never read or printed.
//!
//! **Depot choice.** DepotDownloader has no DLC filter: on its own it installs every depot of the
//! app for the OS, arch and language, every owned DLC included. With a PICS source in its config
//! the wrapper computes the depots itself (`pics::select_depots`, the rules steamroom uses, so
//! `DepotRequest.dlc` is honoured) and passes them as `-depot <id>…`; DepotDownloader then skips
//! a listed DLC depot the account does not own. Without PICS (or when PICS fails) it runs with
//! its own choice, and the core sends such a request only for `--dlc all`.

use super::{DepotManifest, ManifestFile, safe_relative};
use crate::pics::{PicsSource, select_depots};
use async_trait::async_trait;
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::{
    Bytes, CoreError, Count, CpuArch, DepotRequest, DepotResult, DownloaderCaps, DownloaderKind,
    InstalledDepot, JobCx, Progress, ProgressUnit, SteamAccountRef, SteamDownloader,
};

/// A parsed `manifest_<depot>_<gid>.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdManifest {
    pub depot: u32,
    pub gid: String,
    /// `Total bytes on disk`.
    pub total_bytes: u64,
    pub files: Vec<ManifestFile>,
}

impl From<DdManifest> for DepotManifest {
    fn from(m: DdManifest) -> DepotManifest {
        DepotManifest {
            depot: m.depot,
            gid: m.gid,
            files: m.files,
        }
    }
}

/// `EDepotFileFlag.Directory`.
const FLAG_DIRECTORY: u32 = 0x40;

/// Parses a `-manifest-only` text manifest; `file_name` gives the depot and manifest ids.
pub fn parse_dd_manifest(file_name: &str, text: &str) -> Result<DdManifest, CoreError> {
    let bad = |what: &str| {
        CoreError::integrity("DepotDownloader wrote a manifest jmac cannot read")
            .with_detail(format!("{file_name}: {what}"))
    };
    let ids = file_name
        .strip_prefix("manifest_")
        .and_then(|s| s.strip_suffix(".txt"))
        .and_then(|s| s.split_once('_'))
        .ok_or_else(|| bad("not manifest_<depot>_<gid>.txt"))?;
    let depot: u32 = ids.0.parse().map_err(|_| bad("depot id"))?;
    if ids.1.is_empty() || !ids.1.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad("manifest id"));
    }
    let mut total = None;
    let mut files = Vec::new();
    let mut in_rows = false;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(v) = line
            .trim_start()
            .strip_prefix("Total bytes on disk")
            .and_then(|r| r.split_once(':'))
        {
            total = Some(
                v.1.trim()
                    .parse::<u64>()
                    .map_err(|_| bad("Total bytes on disk"))?,
            );
            continue;
        }
        if line.contains("File SHA") && line.contains("Name") {
            in_rows = true;
            continue;
        }
        if !in_rows || line.trim().is_empty() {
            continue;
        }
        files.push(parse_row(line).ok_or_else(|| bad("a file row"))?);
    }
    Ok(DdManifest {
        depot,
        gid: ids.1.to_owned(),
        total_bytes: total.ok_or_else(|| bad("no Total bytes on disk"))?,
        files,
    })
}

/// `<size> <chunks> <sha1> <flags hex> <name with spaces>`.
fn parse_row(line: &str) -> Option<ManifestFile> {
    fn token(s: &str) -> Option<(&str, &str)> {
        let s = s.trim_start();
        let end = s.find(char::is_whitespace)?;
        Some((&s[..end], &s[end..]))
    }
    let (size, rest) = token(line)?;
    let (_chunks, rest) = token(rest)?;
    let (sha, rest) = token(rest)?;
    let (flags, rest) = token(rest)?;
    let name = rest.trim_start();
    if name.is_empty() || sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let flags = u32::from_str_radix(flags, 16).ok()?;
    Some(ManifestFile {
        path: name.replace('\\', "/"),
        size: size.parse().ok()?,
        sha1: Some(sha.to_ascii_lowercase()),
        is_dir: flags & FLAG_DIRECTORY != 0,
    })
}

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    let mut shift = 0u32;
    loop {
        let c = *b.get(*i)?;
        *i += 1;
        if shift >= 64 {
            return None;
        }
        v |= u64::from(c & 0x7f) << shift;
        shift += 7;
        if c & 0x80 == 0 {
            return Some(v);
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// Reads `depot.config`: depot → manifest gid of every depot DepotDownloader finished.
pub fn read_depot_config(data: &[u8]) -> Result<BTreeMap<u32, u64>, CoreError> {
    let bad = |what: &str| {
        CoreError::integrity("DepotDownloader's depot.config cannot be read")
            .with_detail(what.to_owned())
    };
    let mut raw = Vec::new();
    DeflateDecoder::new(data)
        .take(1 << 20)
        .read_to_end(&mut raw)
        .map_err(|e| bad(&format!("inflate: {e}")))?;
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < raw.len() {
        let tag = varint(&raw, &mut i).ok_or_else(|| bad("tag"))?;
        if tag & 7 != 2 {
            return Err(bad("unexpected wire type"));
        }
        let len = usize::try_from(varint(&raw, &mut i).ok_or_else(|| bad("length"))?)
            .map_err(|_| bad("length"))?;
        let entry = raw.get(i..i + len).ok_or_else(|| bad("truncated entry"))?;
        i += len;
        if tag >> 3 != 1 {
            continue;
        }
        let (mut k, mut v, mut j) = (None, None, 0);
        while j < entry.len() {
            let t = varint(entry, &mut j).ok_or_else(|| bad("entry tag"))?;
            if t & 7 != 0 {
                return Err(bad("entry wire type"));
            }
            let val = varint(entry, &mut j).ok_or_else(|| bad("entry value"))?;
            match t >> 3 {
                1 => k = u32::try_from(val).ok(),
                2 => v = Some(val),
                _ => {}
            }
        }
        if let (Some(k), Some(v)) = (k, v) {
            out.insert(k, v);
        }
    }
    Ok(out)
}

/// Writes a `depot.config` (tests and fixtures).
pub fn write_depot_config(map: &BTreeMap<u32, u64>) -> Vec<u8> {
    let mut pb = Vec::new();
    for (k, v) in map {
        let mut e = Vec::new();
        put_varint(&mut e, 1 << 3);
        put_varint(&mut e, u64::from(*k));
        put_varint(&mut e, 2 << 3);
        put_varint(&mut e, *v);
        put_varint(&mut pb, (1 << 3) | 2);
        put_varint(&mut pb, e.len() as u64);
        pb.extend_from_slice(&e);
    }
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    let _ = enc.write_all(&pb);
    enc.finish().unwrap_or_default()
}

/// Removes `<install dir>/.DepotDownloader/` once the acf is written (§12.2 step 7), so the
/// client never sees extra files in the game's folder.
pub fn cleanup_dd_state(install_dir: &Path) -> Result<(), CoreError> {
    let d = install_dir.join(".DepotDownloader");
    match std::fs::remove_dir_all(&d) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(
            CoreError::internal("cannot remove DepotDownloader's state folder")
                .with_detail(e.to_string()),
        ),
    }
}

/// Receives DepotDownloader's QR lines.
pub type QrSink = Arc<dyn Fn(&str) + Send + Sync>;

/// How to run DepotDownloader for one account.
#[derive(Clone)]
pub struct DepotDownloaderConfig {
    /// The `DepotDownloader` binary of `component/depotdownloader-3.4.0`.
    pub exe: PathBuf,
    /// `steam/accounts/<acct8>/dd-home` (created 0700 on first use).
    pub home: PathBuf,
    /// Where `depotdownloader-<appid>-<ts>.log` goes (the account name redacted).
    pub logs: PathBuf,
    /// The whole run (a download may be long; cancellation stops it sooner).
    pub deadline: Duration,
    /// How long a `-qr` run may wait for the user's scan.
    pub qr_deadline: Duration,
    /// Receives DepotDownloader's QR lines (the CLI draws them); never any other output.
    pub on_qr: Option<QrSink>,
    /// Valve's anonymous logon (no account, no token: public depots such as the Steamworks SDK
    /// redistributable, app 1007 [M S03 Q2]); never `-qr` or `-username`.
    pub anonymous: bool,
    /// App info for the depot choice (`-depot <id>…`, so `DepotRequest.dlc` is honoured); `None`
    /// leaves the choice to DepotDownloader (every owned DLC).
    pub pics: Option<Arc<dyn PicsSource>>,
    /// The account PICS asks as.
    pub account: Option<SteamAccountRef>,
}

impl DepotDownloaderConfig {
    pub fn new(exe: PathBuf, home: PathBuf, logs: PathBuf) -> DepotDownloaderConfig {
        DepotDownloaderConfig {
            exe,
            home,
            logs,
            deadline: Duration::from_secs(6 * 3600),
            qr_deadline: Duration::from_secs(300),
            on_qr: None,
            anonymous: false,
            pics: None,
            account: None,
        }
    }
}

/// The DepotDownloader fallback downloader.
pub struct DepotDownloader {
    cfg: DepotDownloaderConfig,
}

/// What one run printed that matters.
#[derive(Debug, Default)]
struct RunSeen {
    rejected: bool,
    username: Option<String>,
    qr_shown: bool,
}

impl DepotDownloader {
    pub const CAPS: DownloaderCaps = DownloaderCaps {
        kind: DownloaderKind::DepotDownloader,
        delta_updates: true,
        resumable: true,
        manifest_only: true,
        dlc: true,
        branches: true,
        needs_client: false,
        extra_login: true,
    };

    pub fn new(cfg: DepotDownloaderConfig) -> DepotDownloader {
        DepotDownloader { cfg }
    }

    fn username_file(&self) -> PathBuf {
        self.cfg.home.join("username")
    }

    fn ensure_home(&self) -> Result<(), CoreError> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let io = |e: std::io::Error| {
            CoreError::internal("cannot prepare DepotDownloader's home").with_detail(e.to_string())
        };
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.cfg.home)
            .map_err(io)?;
        std::fs::set_permissions(&self.cfg.home, std::fs::Permissions::from_mode(0o700))
            .map_err(io)?;
        std::fs::create_dir_all(self.cfg.home.join("tmp")).map_err(io)?;
        Ok(())
    }

    fn login_args(&self) -> (Vec<String>, Option<String>) {
        match std::fs::read_to_string(self.username_file())
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
        {
            Some(u) => (
                vec!["-username".into(), u.clone(), "-remember-password".into()],
                Some(u),
            ),
            None => (vec!["-qr".into(), "-remember-password".into()], None),
        }
    }

    fn common_args(r: &DepotRequest) -> Vec<String> {
        let os = r.platform.as_str();
        let arch = match r.arch {
            CpuArch::X86 => "32",
            CpuArch::X86_64 | CpuArch::Arm64 => "64",
        };
        let mut a: Vec<String> = vec![
            "-app".into(),
            r.appid.to_string(),
            "-os".into(),
            os.into(),
            "-osarch".into(),
            arch.into(),
            "-language".into(),
            r.language.clone(),
        ];
        if let Some(b) = r
            .branch
            .as_ref()
            .filter(|b| !b.eq_ignore_ascii_case("public"))
        {
            a.push("-branch".into());
            a.push(b.clone());
        }
        a
    }

    /// Runs DepotDownloader once; output is logged (redacted), parsed and, for QR lines, passed
    /// to `on_qr`.
    async fn run(&self, args: Vec<String>, cx: &JobCx, label: &str) -> Result<RunSeen, CoreError> {
        if !self.cfg.exe.is_file() {
            return Err(CoreError::not_found(
                "DepotDownloader is not installed; install it on the Engines page",
            )
            .with_detail("run `jmac artifacts install component/depotdownloader-3.4.0`"));
        }
        let (login, known_user) = if self.cfg.anonymous {
            (Vec::new(), None)
        } else {
            self.login_args()
        };
        let qr = !self.cfg.anonymous && known_user.is_none();
        let mut all = args;
        all.extend(login);
        std::fs::create_dir_all(&self.cfg.logs).map_err(|e| {
            CoreError::internal("cannot create the log folder").with_detail(e.to_string())
        })?;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let log_path = self
            .cfg
            .logs
            .join(format!("depotdownloader-{label}-{ts}.log"));
        let log = Arc::new(Mutex::new(std::fs::File::create(&log_path).map_err(
            |e| {
                CoreError::internal("cannot create the DepotDownloader log")
                    .with_detail(e.to_string())
            },
        )?));
        let mut child = Command::new(&self.cfg.exe)
            .args(&all)
            .env_clear()
            .env("HOME", &self.cfg.home)
            .env("TMPDIR", self.cfg.home.join("tmp"))
            .env("PATH", "/usr/bin:/bin")
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .current_dir(&self.cfg.home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                CoreError::internal("cannot start DepotDownloader").with_detail(e.to_string())
            })?;
        let seen = Arc::new(Mutex::new(RunSeen::default()));
        let mut readers = Vec::new();
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let (seen, log, on_qr, progress) = (
                seen.clone(),
                log.clone(),
                self.cfg.on_qr.clone(),
                cx.progress.clone(),
            );
            let known = known_user.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    let mut s = seen.lock().unwrap_or_else(|p| p.into_inner());
                    if line.contains("Access token was rejected") {
                        s.rejected = true;
                    }
                    if let Some(u) = success_username(&line) {
                        s.username = Some(u);
                    }
                    let is_qr = is_qr_line(&line);
                    if is_qr {
                        s.qr_shown = true;
                    }
                    let redacted = redact(&line, known.as_deref().or(s.username.as_deref()));
                    drop(s);
                    if let Ok(mut f) = log.lock() {
                        let _ = writeln!(f, "{redacted}");
                    }
                    if is_qr && let Some(f) = &on_qr {
                        f(&line);
                    }
                    if let Some(pct) = percent(&line) {
                        progress.report(Progress {
                            done: Count(pct),
                            total: Some(Count(10_000)),
                            unit: ProgressUnit::Items,
                            phase: "download".into(),
                        });
                    }
                }
            }));
        }
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {}
                Err(e) => {
                    let _ = child.kill();
                    return Err(CoreError::internal("cannot wait for DepotDownloader")
                        .with_detail(e.to_string()));
                }
            }
            let waiting_for_scan = qr && seen.lock().map(|s| s.username.is_none()).unwrap_or(true);
            let limit = if waiting_for_scan {
                self.cfg.qr_deadline.min(self.cfg.deadline)
            } else {
                self.cfg.deadline
            };
            if cx.cancel.is_cancelled() || start.elapsed() >= limit {
                let _ = child.kill();
                let _ = child.wait();
                for r in readers {
                    let _ = r.join();
                }
                if cx.cancel.is_cancelled() {
                    return Err(CoreError::cancelled());
                }
                return Err(CoreError::timeout(format!(
                    "DepotDownloader did not finish within {} s",
                    limit.as_secs()
                )));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        for r in readers {
            let _ = r.join();
        }
        let seen = std::mem::take(&mut *seen.lock().unwrap_or_else(|p| p.into_inner()));
        if seen.rejected {
            let _ = std::fs::remove_file(self.username_file());
            return Err(CoreError::needs_user_action(
                "DepotDownloader's Steam sign-in was rejected; scan its QR code again",
            ));
        }
        if let Some(u) = &seen.username {
            write_private(&self.username_file(), u)?;
        }
        if !status.success() {
            return Err(CoreError::internal(format!(
                "DepotDownloader failed (exit {})",
                status.code().unwrap_or(-1)
            ))
            .with_detail(format!("log: {}", log_path.display())));
        }
        Ok(seen)
    }

    /// `-depot <id>…` from PICS (empty: DepotDownloader's own choice).
    async fn depot_args(&self, r: &DepotRequest) -> Result<Vec<String>, CoreError> {
        let Some(pics) = &self.cfg.pics else {
            return Ok(Vec::new());
        };
        let info = match pics.app_info(r.appid, self.cfg.account.as_ref()).await {
            Ok(i) => i,
            Err(e) if e.is_cancellation() => return Err(e),
            Err(e) => {
                tracing::warn!(
                    appid = r.appid,
                    kind = %e.kind,
                    "no PICS for the depot choice; DepotDownloader picks the depots"
                );
                return Ok(Vec::new());
            }
        };
        let sel = select_depots(
            &info,
            r.platform,
            r.arch,
            &r.language,
            r.branch.as_deref(),
            &r.dlc,
        )?;
        let mut a = vec!["-depot".to_owned()];
        a.extend(sel.depots.iter().map(|d| d.depot.to_string()));
        Ok(a)
    }

    async fn manifests(
        &self,
        r: &DepotRequest,
        depots: &[String],
        cx: &JobCx,
    ) -> Result<Vec<DdManifest>, CoreError> {
        let staging = self
            .cfg
            .home
            .join(format!("manifests-{}-{}", r.appid, std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| {
            CoreError::internal("cannot create a staging folder").with_detail(e.to_string())
        })?;
        let mut args = Self::common_args(r);
        args.extend(depots.iter().cloned());
        args.extend(["-manifest-only".into(), "-dir".into()]);
        args.push(staging.to_string_lossy().into_owned());
        let res = self.run(args, cx, &format!("{}-manifest", r.appid)).await;
        let parsed = res.and_then(|_| read_manifest_dir(&staging));
        let _ = std::fs::remove_dir_all(&staging);
        let m = parsed?;
        if m.is_empty() {
            return Err(CoreError::not_found(format!(
                "DepotDownloader found no {} depot of app {}",
                r.platform.as_str(),
                r.appid
            )));
        }
        Ok(m)
    }
}

/// Every `manifest_*_*.txt` in `dir`, sorted by depot.
fn read_manifest_dir(dir: &Path) -> Result<Vec<DdManifest>, CoreError> {
    let mut out = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| {
        CoreError::internal("cannot read DepotDownloader's manifests").with_detail(e.to_string())
    })?;
    for e in rd.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("manifest_") && name.ends_with(".txt")) {
            continue;
        }
        let text = std::fs::read_to_string(e.path()).map_err(|err| {
            CoreError::internal("cannot read a DepotDownloader manifest")
                .with_detail(err.to_string())
        })?;
        out.push(parse_dd_manifest(&name, &text)?);
    }
    out.sort_by_key(|m| m.depot);
    Ok(out)
}

fn write_private(path: &Path, text: &str) -> Result<(), CoreError> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| {
            CoreError::internal("cannot record DepotDownloader's sign-in")
                .with_detail(e.to_string())
        })?;
    f.write_all(text.as_bytes()).map_err(|e| {
        CoreError::internal("cannot record DepotDownloader's sign-in").with_detail(e.to_string())
    })
}

/// `Success! Next time you can login with -username <account> -remember-password instead of -qr.`
pub(crate) fn success_username(line: &str) -> Option<String> {
    let rest = line.split("login with -username ").nth(1)?;
    let u = rest.split_whitespace().next()?;
    (!u.is_empty() && u.len() <= 64).then(|| u.to_owned())
}

/// A line of DepotDownloader's QR block (or its heading).
pub(crate) fn is_qr_line(line: &str) -> bool {
    line.contains("sign in with this QR code")
        || (!line.trim().is_empty() && line.chars().all(|c| matches!(c, '█' | '▀' | '▄' | ' ')))
}

/// `" 12.34% path"` → 1234 (hundredths of a percent).
pub(crate) fn percent(line: &str) -> Option<u64> {
    let t = line.trim_start();
    let (num, _) = t.split_once('%')?;
    let (whole, frac) = num.split_once('.')?;
    let (w, f): (u64, u64) = (whole.parse().ok()?, frac.get(..2)?.parse().ok()?);
    (w <= 100).then_some(w * 100 + f)
}

/// Replaces the account name (and any `-username <x>` / `Logging '<x>'`) with `<redacted>`.
pub(crate) fn redact(line: &str, user: Option<&str>) -> String {
    let mut s = line.to_owned();
    if let Some(u) = user.filter(|u| !u.is_empty()) {
        s = s.replace(u, wtm_model::REDACTED);
    }
    if let Some((head, tail)) = s.split_once("-username ") {
        let rest = tail.split_once(' ').map_or("", |(_, r)| r);
        s = format!("{head}-username {} {rest}", wtm_model::REDACTED);
    }
    if let Some((head, tail)) = s.split_once("Logging '")
        && let Some((_, rest)) = tail.split_once('\'')
    {
        s = format!("{head}Logging '{}'{rest}", wtm_model::REDACTED);
    }
    s
}

#[async_trait]
impl SteamDownloader for DepotDownloader {
    fn caps(&self) -> DownloaderCaps {
        Self::CAPS
    }

    async fn install(&self, r: &DepotRequest, cx: &JobCx) -> Result<DepotResult, CoreError> {
        cx.check_cancelled()?;
        self.ensure_home()?;
        let depots = self.depot_args(r).await?;
        let manifests = self.manifests(r, &depots, cx).await?;
        for m in &manifests {
            for f in &m.files {
                safe_relative(&f.path)?;
            }
        }
        let installed_depots: Vec<InstalledDepot> = manifests
            .iter()
            .map(|m| InstalledDepot {
                depot: m.depot,
                manifest: m.gid.clone(),
                size: Bytes(m.total_bytes),
            })
            .collect();
        if r.manifest_only {
            let dm: Vec<DepotManifest> = manifests.into_iter().map(Into::into).collect();
            return Ok(DepotResult {
                appid: r.appid,
                buildid: None,
                installed_depots,
                bytes_downloaded: Bytes(0),
                files: Some(super::file_list(&dm)),
            });
        }
        cx.check_cancelled()?;
        let dest = r.dest.as_path();
        std::fs::create_dir_all(dest).map_err(|e| {
            CoreError::internal("cannot create the install folder").with_detail(e.to_string())
        })?;
        let mut args = Self::common_args(r);
        args.extend(depots);
        args.push("-dir".into());
        args.push(dest.to_string_lossy().into_owned());
        self.run(args, cx, &r.appid.to_string()).await?;
        // Every depot must be recorded in depot.config with the same manifest (write_acf.py).
        let cfg_path = dest.join(".DepotDownloader").join("depot.config");
        let data = std::fs::read(&cfg_path).map_err(|e| {
            CoreError::integrity("DepotDownloader left no depot.config").with_detail(e.to_string())
        })?;
        let done = read_depot_config(&data)?;
        let unfinished: Vec<u32> = manifests
            .iter()
            .filter(|m| done.get(&m.depot).map(u64::to_string).as_deref() != Some(m.gid.as_str()))
            .map(|m| m.depot)
            .collect();
        if !unfinished.is_empty() {
            return Err(CoreError::integrity(format!(
                "DepotDownloader did not finish depots {unfinished:?}"
            )));
        }
        let total: u64 = manifests.iter().map(|m| m.total_bytes).sum();
        Ok(DepotResult {
            appid: r.appid,
            buildid: None,
            installed_depots,
            bytes_downloaded: Bytes(total),
            files: None,
        })
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    pub(crate) use super::{is_qr_line, percent, redact, success_username};
}
