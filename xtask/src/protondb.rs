//! `cargo xtask protondb`: the compat side-cars (ARCHITECTURE §14 "ProtonDB", "Anti-cheat
//! data"). Owner: WP-4.3 (Compat).
//!
//! ```text
//! cargo xtask protondb [--check] [--fetch] [--out DIR]
//! ```
//!
//! - Reads the two inputs `catalog/components.toml` pins (hard rule 3) from `$DEV/downloads`:
//!   the ProtonDB reports export (`component/protondb-reports-*`, under `protondb/`) and
//!   AreWeAntiCheatYet's `games.json` (`component/areweanticheatyet-*`, under
//!   `areweanticheatyet/`). Each is checked against its size and sha256 before it is read;
//!   `--fetch` downloads a missing one from its pinned URL first (curl, into its own directory;
//!   both inputs are approved downloads, decision U1 of 2026-11-09).
//! - Builds `protondb-<yyyymm>.json` (ODbL-1.0, attributed) and `anticheat-<yyyymm>.json` (MIT
//!   notice) with `wtm_compat::{protondb, anticheat}` through wtm-compat's `compat-data` stdio
//!   filter (`cargo run -p wtm-compat --features tool`: xtask does not link wtm-compat,
//!   contract-changes "WP-1.6" item 4), and writes them into `--out` (default `$DEV/compat`),
//!   each atomically. Nothing from the inputs is executed: `reports_piiremoved.json` is streamed
//!   out of the verified tarball (flate2 + tar, in process) straight into the filter, which parses
//!   it as JSON.
//! - Each side-car is checked before it is written: its schema, licence and attribution (the
//!   filter's `Sidecar::check` and a parse round trip), its month (the pin's `yyyymm`), plausible
//!   counts and the size cap ([`MAX_PROTONDB_BYTES`], [`MAX_ANTICHEAT_BYTES`]: the app bundle's
//!   budget, kickoff R10).
//! - `--check` writes nothing: it verifies the pins, rebuilds both side-cars in memory, checks
//!   them as above and compares them with any copy already in `--out` (a different copy is stale
//!   and fails).
//!
//! Output: `key=value` lines (`protondb.snapshot=`, `protondb.apps=`, `protondb.reports=`,
//! `protondb.state=written|unchanged|current|not-built`, the same for `anticheat.`). Exit 0 ok,
//! 1 on any problem, 2 on bad usage.

use crate::util;
use anyhow::{Context, Result, bail};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// Building the filter (cold) plus streaming and indexing the dump (≈ 540 MB of JSON).
const DUMP_DEADLINE: Duration = Duration::from_secs(1500);
/// Building the filter (cold) plus a small input.
pub(crate) const FILTER_DEADLINE: Duration = Duration::from_secs(900);
/// One pinned download.
const FETCH_DEADLINE: Duration = Duration::from_secs(1200);
/// The dump's single member.
const DUMP_MEMBER: &str = "reports_piiremoved.json";
/// Below these the dump is not the export we pinned.
const MIN_APPS: usize = 10_000;
const MIN_REPORTS: u64 = 100_000;
/// The size caps of the side-cars (the Nov-2026 ones are 3.6 MB and 68 KB): a bigger one would
/// eat the app bundle's 40 MB budget (kickoff R10), so it fails rather than ship.
pub(crate) const MAX_PROTONDB_BYTES: usize = 8 << 20;
pub(crate) const MAX_ANTICHEAT_BYTES: usize = 1 << 20;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// `[--check] [--fetch] [--out DIR]`
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

#[derive(Debug, Default)]
struct Opts {
    check: bool,
    fetch: bool,
    out: Option<PathBuf>,
}

fn opts(args: &[String]) -> Result<Opts> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--check" => o.check = true,
            "--fetch" => o.fetch = true,
            "--out" => {
                let d = it.next().context("--out needs a directory")?;
                o.out = Some(std::path::absolute(d).with_context(|| format!("--out {d:?}"))?);
            }
            other => bail!(
                "unknown argument {other:?} (usage: cargo xtask protondb [--check] [--fetch] \
                 [--out DIR])"
            ),
        }
    }
    Ok(o)
}

pub fn run(args: Args) -> Result<ExitCode> {
    let o = match opts(&args.args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("cargo xtask protondb: {e:#}");
            return Ok(ExitCode::from(2));
        }
    };
    match build_all(&o) {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            eprintln!("cargo xtask protondb: {e:#}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn build_all(o: &Opts) -> Result<Vec<String>> {
    let root = util::repo_root();
    let dev = dev_dir()?;
    let out = o.out.clone().unwrap_or_else(|| dev.join("compat"));
    let mut lines = Vec::new();

    // ProtonDB.
    let pin = Pin::find(&root, "component/protondb-reports-")?;
    let dump = pin.local(&dev, "protondb");
    pin.ensure(&dump, o.fetch)?;
    let snapshot = pin.snapshot()?;
    let started = Instant::now();
    let text = compat_data(
        &["protondb", &snapshot, &pin.id, &pin.url, &pin.sha256],
        Input::TarMember {
            archive: dump.clone(),
            member: DUMP_MEMBER.to_owned(),
        },
        DUMP_DEADLINE,
    )?;
    let v: serde_json::Value =
        serde_json::from_str(&text).context("the protondb side-car is not JSON")?;
    let apps = v["apps"].as_array().map_or(0, Vec::len);
    let reports = v["reports"].as_u64().unwrap_or(0);
    let skipped = v["skipped"].as_u64().unwrap_or(u64::MAX);
    if v["snapshot"].as_str() != Some(snapshot.as_str()) {
        bail!(
            "protondb side-car: snapshot {} (want {snapshot})",
            v["snapshot"]
        );
    }
    if apps < MIN_APPS || reports < MIN_REPORTS {
        bail!("protondb side-car: only {apps} apps from {reports} reports: not the pinned export");
    }
    if skipped.saturating_mul(100) > reports {
        bail!("protondb side-car: {skipped} of {reports} reports skipped");
    }
    check_head(
        &v,
        "protondb",
        "ODbL-1.0",
        "attribution",
        "Open Database License",
    )?;
    if text.len() > MAX_PROTONDB_BYTES {
        bail!(
            "protondb side-car: {} bytes, above the {MAX_PROTONDB_BYTES}-byte cap",
            text.len()
        );
    }
    let name = format!("protondb-{snapshot}.json");
    let state = place(&out, &name, &text, o.check)?;
    lines.extend([
        format!("protondb.snapshot={snapshot}"),
        format!("protondb.apps={apps}"),
        format!("protondb.reports={reports}"),
        format!("protondb.skipped={skipped}"),
        format!(
            "protondb.newest_report={}",
            v["newest_report"].as_str().unwrap_or_default()
        ),
        format!("protondb.file={}", out.join(&name).display()),
        format!("protondb.bytes={}", text.len()),
        format!("protondb.state={state}"),
        format!("protondb.elapsed_ms={}", started.elapsed().as_millis()),
    ]);

    // AreWeAntiCheatYet.
    let pin = Pin::find(&root, "component/areweanticheatyet-")?;
    let games = pin.local(&dev, "areweanticheatyet");
    pin.ensure(&games, o.fetch)?;
    let snapshot = pin.snapshot()?;
    let json = std::fs::read(&games).with_context(|| format!("read {}", games.display()))?;
    let text = compat_data(
        &["anticheat", &snapshot, &pin.id, &pin.url, &pin.sha256],
        Input::Bytes(json),
        FILTER_DEADLINE,
    )?;
    let v: serde_json::Value =
        serde_json::from_str(&text).context("the anticheat side-car is not JSON")?;
    let entries = v["apps"].as_array().cloned().unwrap_or_default();
    let blocked = entries
        .iter()
        .filter(|a| a["support"].as_str() == Some("not-supported"))
        .count();
    if entries.len() < 100 {
        bail!("anticheat side-car: only {} apps", entries.len());
    }
    if v["snapshot"].as_str() != Some(snapshot.as_str()) {
        bail!(
            "anticheat side-car: snapshot {} (want {snapshot})",
            v["snapshot"]
        );
    }
    check_head(&v, "anticheat", "MIT", "notice", "MIT License")?;
    if text.len() > MAX_ANTICHEAT_BYTES {
        bail!(
            "anticheat side-car: {} bytes, above the {MAX_ANTICHEAT_BYTES}-byte cap",
            text.len()
        );
    }
    let name = format!("anticheat-{snapshot}.json");
    let state = place(&out, &name, &text, o.check)?;
    lines.extend([
        format!("anticheat.snapshot={snapshot}"),
        format!("anticheat.apps={}", entries.len()),
        format!("anticheat.not_supported={blocked}"),
        format!("anticheat.file={}", out.join(&name).display()),
        format!("anticheat.state={state}"),
    ]);
    lines.push(format!("mode={}", if o.check { "check" } else { "build" }));
    Ok(lines)
}

/// The header rules of a side-car as xtask reads it back: schema 1, its kind, its licence, and
/// the attribution or notice that names the licence (ODbL share-alike, MIT notice).
fn check_head(
    v: &serde_json::Value,
    kind: &str,
    licence: &str,
    notice_key: &str,
    notice_names: &str,
) -> Result<()> {
    if v["schema"].as_u64() != Some(1) || v["kind"].as_str() != Some(kind) {
        bail!("{kind} side-car: schema {} kind {}", v["schema"], v["kind"]);
    }
    if v["licence"].as_str() != Some(licence) {
        bail!("{kind} side-car: licence {} (want {licence})", v["licence"]);
    }
    if !v[notice_key]
        .as_str()
        .is_some_and(|n| n.contains(notice_names))
    {
        bail!("{kind} side-car: its {notice_key} does not name the {licence} licence");
    }
    Ok(())
}

/// Writes `text` to `out/name` (atomically; `unchanged` when it is already there), or with
/// `check` compares it with what is there (`current`, `not-built`; a different file fails).
fn place(out: &Path, name: &str, text: &str, check: bool) -> Result<&'static str> {
    let path = out.join(name);
    let existing = std::fs::read_to_string(&path).ok();
    if check {
        return match existing {
            None => Ok("not-built"),
            Some(e) if e == text => Ok("current"),
            Some(_) => bail!(
                "{} is stale: run `cargo xtask protondb` to rebuild it",
                path.display()
            ),
        };
    }
    if existing.as_deref() == Some(text) {
        return Ok("unchanged");
    }
    std::fs::create_dir_all(out).with_context(|| format!("create {}", out.display()))?;
    let tmp = out.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("rename to {}", path.display()))?;
    Ok("written")
}

/// What `compat-data` reads on stdin.
pub(crate) enum Input {
    /// One member of a `.tar.gz`, streamed (never unpacked to disk).
    TarMember {
        archive: PathBuf,
        member: String,
    },
    Bytes(Vec<u8>),
}

/// Copies `member` of the gzipped tarball `archive` into `w`; an archive without it fails.
fn copy_member(archive: &Path, member: &str, w: &mut dyn std::io::Write) -> Result<u64> {
    let f = std::fs::File::open(archive).with_context(|| format!("open {}", archive.display()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
    for e in tar
        .entries()
        .with_context(|| format!("read {}", archive.display()))?
    {
        let mut e = e.with_context(|| format!("read {}", archive.display()))?;
        let path = e.path()?.into_owned();
        if path.as_os_str() == member && e.header().entry_type().is_file() {
            return std::io::copy(&mut e, w)
                .with_context(|| format!("{member} of {}", archive.display()));
        }
    }
    bail!("{} has no member {member}", archive.display())
}

/// Runs wtm-compat's `compat-data` filter (built on first use) with `args`, feeding it `input`,
/// and returns its stdout; every process is killed at `deadline`.
pub(crate) fn compat_data(args: &[&str], input: Input, deadline: Duration) -> Result<String> {
    let mut cmd = util::cargo();
    cmd.args([
        "run",
        "--quiet",
        "-p",
        "wtm-compat",
        "--features",
        "tool",
        "--bin",
        "compat-data",
        "--",
    ])
    .args(args)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    cmd.stdin(Stdio::piped());
    let mut child = cmd
        .spawn()
        .context("start cargo run -p wtm-compat --bin compat-data")?;
    let pids: Vec<u32> = vec![child.id()];
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        if done_rx.recv_timeout(deadline).is_err() {
            for pid in pids {
                if let Ok(p) = i32::try_from(pid) {
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(p),
                        nix::sys::signal::Signal::SIGKILL,
                    );
                }
            }
            return true;
        }
        false
    });
    // Feeds stdin from its own thread (a closed pipe, when the filter fails early, ends it).
    let writer = child.stdin.take().map(|mut w| {
        std::thread::spawn(move || -> Result<()> {
            use std::io::Write as _;
            match input {
                Input::Bytes(b) => {
                    let _ = w.write_all(&b);
                    Ok(())
                }
                Input::TarMember { archive, member } => {
                    copy_member(&archive, &member, &mut w).map(|_| ())
                }
            }
        })
    });
    let mut stderr = child.stderr.take().context("the filter's stderr")?;
    let err_reader = std::thread::spawn(move || {
        let mut e = String::new();
        let _ = stderr.read_to_string(&mut e);
        e
    });
    let mut stdout = String::new();
    let read = child
        .stdout
        .take()
        .context("the filter's stdout")?
        .read_to_string(&mut stdout);
    let status = child.wait().context("wait for compat-data")?;
    let fed = writer.map(|w| w.join());
    let _ = done_tx.send(());
    let killed = watchdog.join().unwrap_or(false);
    let err = err_reader.join().unwrap_or_default();
    if killed {
        bail!("compat-data {} took more than {deadline:?}", args.join(" "));
    }
    match fed {
        Some(Ok(Err(e))) => return Err(e.context("compat-data's input")),
        Some(Err(_)) => bail!("compat-data's input thread panicked"),
        _ => {}
    }
    if !status.success() {
        bail!(
            "compat-data {}: {status}: {}",
            args.first().unwrap_or(&""),
            err.trim()
        );
    }
    read.context("read compat-data's output")?;
    Ok(stdout)
}

/// The sha256 of a file, in lowercase hex.
pub(crate) fn sha256_hex(path: &Path) -> Result<String> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f
            .read(&mut buf)
            .with_context(|| format!("hash {}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>())
}

/// `$WINTOMAC_DEV`, else `$HOME/Library/Application Support/wintomac-dev` (CLAUDE.md "Dev data
/// dir").
pub(crate) fn dev_dir() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("WINTOMAC_DEV").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .context("HOME is not set (set WINTOMAC_DEV or HOME)")?;
    Ok(PathBuf::from(home).join("Library/Application Support/wintomac-dev"))
}

/// A `catalog/components.toml` entry: what hard rule 3 pins.
#[derive(Debug, Clone)]
pub(crate) struct Pin {
    pub id: String,
    pub version: String,
    pub sha256: String,
    pub size: u64,
    pub url: String,
}

impl Pin {
    /// The one component whose id starts with `prefix`.
    pub fn find(root: &Path, prefix: &str) -> Result<Pin> {
        let path = root.join("catalog/components.toml");
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let doc: toml::Value =
            toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        let found: Vec<&toml::Value> = doc
            .get("component")
            .and_then(toml::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter(|c| {
                        c.get("id")
                            .and_then(toml::Value::as_str)
                            .is_some_and(|i| i.starts_with(prefix))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let [c] = found.as_slice() else {
            bail!(
                "catalog/components.toml: want exactly one `{prefix}*` component, found {}",
                found.len()
            );
        };
        let s = |v: Option<&toml::Value>, what: &str| -> Result<String> {
            v.and_then(toml::Value::as_str)
                .map(str::to_owned)
                .with_context(|| format!("{prefix}*: no {what}"))
        };
        let archive = c.get("archive");
        let size = archive
            .and_then(|a| a.get("size"))
            .and_then(toml::Value::as_integer)
            .and_then(|n| u64::try_from(n).ok())
            .with_context(|| format!("{prefix}*: no archive.size"))?;
        let url = archive
            .and_then(|a| a.get("urls"))
            .and_then(toml::Value::as_array)
            .and_then(|u| u.first())
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
            .with_context(|| format!("{prefix}*: no archive.urls"))?;
        if !url.starts_with("https://") {
            bail!("{prefix}*: {url} is not https");
        }
        Ok(Pin {
            id: s(c.get("id"), "id")?,
            version: s(c.get("version"), "version")?,
            sha256: s(archive.and_then(|a| a.get("sha256")), "archive.sha256")?,
            size,
            url,
        })
    }

    /// The URL's last path component.
    pub fn file_name(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or("download")
    }

    /// `$DEV/downloads/<dir>/<file name>`.
    pub fn local(&self, dev: &Path, dir: &str) -> PathBuf {
        dev.join("downloads").join(dir).join(self.file_name())
    }

    /// `yyyymm` from the version (`20261101` → `202611`).
    pub fn snapshot(&self) -> Result<String> {
        let s: String = self.version.chars().take(6).collect();
        let month = s.get(4..).and_then(|m| m.parse::<u8>().ok());
        if s.len() == 6
            && s.bytes().all(|b| b.is_ascii_digit())
            && month.is_some_and(|m| (1..=12).contains(&m))
        {
            Ok(s)
        } else {
            bail!(
                "{}: version {} does not start with yyyymm",
                self.id,
                self.version
            )
        }
    }

    /// Verifies `path` (size, then sha256), downloading it first when it is missing and `fetch`
    /// is set.
    pub fn ensure(&self, path: &Path, fetch: bool) -> Result<()> {
        if !path.exists() {
            if !fetch {
                bail!(
                    "{} is missing: run with --fetch to download {} ({} bytes) from {}",
                    path.display(),
                    self.id,
                    self.size,
                    self.url
                );
            }
            self.download(path)?;
        }
        self.verify(path)
    }

    pub fn verify(&self, path: &Path) -> Result<()> {
        let len = std::fs::metadata(path)
            .with_context(|| format!("stat {}", path.display()))?
            .len();
        if len != self.size {
            bail!(
                "{}: {len} bytes, the catalog pins {} for {}",
                path.display(),
                self.size,
                self.id
            );
        }
        let got = sha256_hex(path)?;
        if got != self.sha256 {
            bail!(
                "{}: sha256 {got}, the catalog pins {} for {}",
                path.display(),
                self.sha256,
                self.id
            );
        }
        Ok(())
    }

    /// Downloads into `<path>.part` with curl, verifies, then renames (never run, never extracted
    /// here).
    fn download(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("a download path has a parent")?;
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let mut part = path.as_os_str().to_owned();
        part.push(".part");
        let part = PathBuf::from(part);
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args(["--fail", "--location", "--silent", "--show-error"])
            .args(["--proto", "=https", "--proto-redir", "=https"])
            .args(["--max-time", "1100", "--output"])
            .arg(&part)
            .arg(&self.url);
        let out = util::run_capture(&mut cmd, FETCH_DEADLINE)?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&part);
            bail!("curl {}: {}: {}", self.url, out.status, out.stderr.trim());
        }
        if let Err(e) = self.verify(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        std::fs::rename(&part, path).with_context(|| format!("rename to {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let o = opts(&["--check".into(), "--out".into(), "/tmp/x".into()]).unwrap();
        assert!(o.check && !o.fetch);
        assert_eq!(o.out.as_deref(), Some(Path::new("/tmp/x")));
        assert!(opts(&["--bogus".into()]).is_err());
        assert!(opts(&["--out".into()]).is_err());
    }

    #[test]
    fn the_catalog_pins_both_inputs() {
        let root = util::repo_root();
        let p = Pin::find(&root, "component/protondb-reports-").unwrap();
        assert_eq!(p.snapshot().unwrap(), "202611");
        assert_eq!(p.file_name(), "reports_nov1_2026.tar.gz");
        let a = Pin::find(&root, "component/areweanticheatyet-").unwrap();
        assert_eq!(a.snapshot().unwrap(), "202610");
        assert_eq!(a.file_name(), "games.json");
        assert!(Pin::find(&root, "component/").is_err(), "ambiguous");
    }

    #[test]
    fn place_writes_once_and_check_compares() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("compat");
        assert_eq!(place(&d, "a.json", "x", true).unwrap(), "not-built");
        assert_eq!(place(&d, "a.json", "x", false).unwrap(), "written");
        assert_eq!(place(&d, "a.json", "x", false).unwrap(), "unchanged");
        assert_eq!(place(&d, "a.json", "x", true).unwrap(), "current");
        assert!(place(&d, "a.json", "y", true).is_err());
    }

    #[test]
    fn a_tar_member_streams_and_a_missing_one_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("r.tar.gz");
        {
            let f = std::fs::File::create(&path).unwrap();
            let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            let data = b"[1,2]";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, DUMP_MEMBER, &data[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let mut out = Vec::new();
        assert_eq!(copy_member(&path, DUMP_MEMBER, &mut out).unwrap(), 5);
        assert_eq!(out, b"[1,2]");
        assert!(copy_member(&path, "other.json", &mut Vec::new()).is_err());
        assert_eq!(sha256_hex(&tmp.path().join("r.tar.gz")).unwrap().len(), 64);
    }

    #[test]
    fn side_car_heads_name_their_licence() {
        let ok = serde_json::json!({"schema": 1, "kind": "anticheat", "licence": "MIT",
            "notice": "Data from … MIT License. …"});
        check_head(&ok, "anticheat", "MIT", "notice", "MIT License").unwrap();
        let mut bad = ok.clone();
        bad["notice"] = "".into();
        assert!(check_head(&bad, "anticheat", "MIT", "notice", "MIT License").is_err());
        let mut bad = ok;
        bad["licence"] = "CC0-1.0".into();
        assert!(check_head(&bad, "anticheat", "MIT", "notice", "MIT License").is_err());
    }

    #[test]
    fn a_wrong_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("games.json");
        std::fs::write(&f, b"[]").unwrap();
        let p = Pin {
            id: "component/x-20261024".into(),
            version: "20261024".into(),
            sha256: "0".repeat(64),
            size: 2,
            url: "https://example.invalid/games.json".into(),
        };
        let e = p.ensure(&f, false).unwrap_err().to_string();
        assert!(e.contains("sha256"), "{e}");
        let missing = tmp.path().join("nope.json");
        assert!(
            p.ensure(&missing, false)
                .unwrap_err()
                .to_string()
                .contains("--fetch")
        );
    }
}
