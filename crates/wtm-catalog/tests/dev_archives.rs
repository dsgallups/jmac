//! Checks the catalog against the real archives in `$DEV/downloads` (opt-in: it needs the spike
//! downloads on this Mac and hashes ~1.5 GB):
//!
//! ```sh
//! cargo nextest run -p wtm-catalog --run-ignored only
//! ```
//!
//! For every artifact whose archive is there (found by its URL's file name and size): the sha256,
//! and every path the catalog names inside it (runtime layouts, requirement subpaths, strategy
//! dirs, link targets, PE flavour dirs, ICDs, `{root}/…` env values, component entries). It also
//! checks the Wine builtin stamp (offset 0x40) the install modes rely on: every DLL a
//! `WINEDLLPATH_<VAR>` overlay serves is stamped, every PrefixLink target is not (except
//! WineMetalGL's `winemetalgl.dll`, CCR-0.5-2).
//!
//! External tools (`shasum`, `bsdtar`) run with a deadline and only read the archives.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wtm_model::catalog::ArchiveFormat;
use wtm_model::{ArtifactId, InstallStrategy, SourceStatus};

const STAMP: &[u8] = b"Wine builtin DLL";
/// Stamped PrefixLink targets that are expected (docs/design/contract-changes.md CCR-0.5-2).
const STAMPED_LINKS_ALLOWED: [&str; 2] = [
    "winemetalgl-3.9.0-x86_64/module/x86_64-windows/winemetalgl.dll",
    "winemetalgl-3.9.0-x86_64/module/i386-windows/winemetalgl.dll",
];

fn dev() -> PathBuf {
    std::env::var_os("WTM_DEV")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join("Library/Application Support/wintomac-dev")
        })
}

/// Runs a read-only tool with a deadline; returns stdout.
fn run(program: &str, args: &[&str], secs: u64) -> Result<Vec<u8>, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(secs);
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{program} {args:?}: killed after {secs} s"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = reader.join().map_err(|_| "reader thread panicked")?;
    if status.success() {
        Ok(out)
    } else {
        Err(format!("{program} {args:?}: {status}"))
    }
}

/// Every file at most four levels below `dir`, by file name (an installer's unpacked tree is not
/// descended into).
fn index(dir: &Path, depth: usize, out: &mut BTreeMap<String, Vec<PathBuf>>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with(".app") {
            continue;
        }
        if p.is_dir() {
            if depth < 4 {
                index(&p, depth + 1, out);
            }
        } else {
            out.entry(name).or_default().push(p);
        }
    }
}

struct Archive {
    path: PathBuf,
    format: ArchiveFormat,
    entries: BTreeSet<String>,
}

impl Archive {
    fn has(&self, rel: &str) -> bool {
        let dir = format!("{rel}/");
        self.entries.contains(rel) || self.entries.iter().any(|e| e.starts_with(&dir))
    }

    fn files_under(&self, dir: &str) -> Vec<String> {
        let prefix = format!("{dir}/");
        self.entries
            .iter()
            .filter(|e| e.starts_with(&prefix) && e.ends_with(".dll"))
            .cloned()
            .collect()
    }

    fn stamped(&self, rel: &str) -> Result<bool, String> {
        Ok(self.read(rel)?.get(0x40..0x40 + STAMP.len()) == Some(STAMP))
    }

    /// One file of the archive, read with `bsdtar -xOf` (nothing is extracted to disk).
    fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        run(
            "/usr/bin/bsdtar",
            &["-xOf", &self.path.to_string_lossy(), rel],
            120,
        )
    }
}

/// The keys of the first `[section]` of an INI text (comments left out).
fn section_keys(text: &str, section: &str) -> Vec<String> {
    let mut inside = false;
    let mut seen = false;
    let mut keys = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix('[').and_then(|r| r.split_once(']')) {
            inside = !seen && name.0.trim().eq_ignore_ascii_case(section);
            seen |= inside;
            continue;
        }
        if inside
            && !t.starts_with([';', '#'])
            && let Some((k, _)) = t.split_once('=')
        {
            keys.push(k.trim().to_owned());
        }
    }
    keys
}

#[test]
#[ignore = "needs the spike downloads in $DEV/downloads; run with --run-ignored only"]
fn dev_archives_match_catalog() {
    let downloads = dev().join("downloads");
    assert!(downloads.is_dir(), "{} does not exist", downloads.display());
    let mut files = BTreeMap::new();
    index(&downloads, 0, &mut files);

    let c = common::compiled().catalog();
    // `(id, archive, fetched only on a user's Mac)`: a vendor payload that is not redistributable
    // and has no published source (the winetricks verb payloads, WP-4.3) is never under
    // `$DEV/downloads` unless the user approved its download, so its absence is reported apart.
    let mut specs = Vec::new();
    for r in &c.runtimes.runtimes {
        specs.push((r.id.clone(), r.archive.clone(), false));
    }
    for a in c.renderers.artifacts.iter().chain(&c.components.components) {
        let user_mac_only = !a.provenance.redistributable
            && matches!(a.provenance.source, SourceStatus::Missing { .. });
        specs.push((a.id.clone(), a.archive.clone(), user_mac_only));
    }

    let mut problems = Vec::new();
    let mut not_here = Vec::new();
    let mut archives: BTreeMap<ArtifactId, Archive> = BTreeMap::new();
    for (id, spec, user_mac_only) in &specs {
        let name = spec.urls[0].rsplit('/').next().unwrap_or_default();
        let found = files.get(name).and_then(|ps| {
            ps.iter()
                .find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() == spec.size))
        });
        let Some(path) = found else {
            if *user_mac_only {
                not_here.push(id.to_string());
                continue;
            }
            problems.push(format!(
                "{id}: no {name} of {} bytes under {}",
                spec.size,
                downloads.display()
            ));
            continue;
        };
        match run(
            "/usr/bin/shasum",
            &["-a", "256", &path.to_string_lossy()],
            300,
        ) {
            Ok(out) => {
                let hex = String::from_utf8_lossy(&out)
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                if hex != spec.sha256.to_hex() {
                    problems.push(format!(
                        "{id}: sha256 {hex}, catalog {}",
                        spec.sha256.to_hex()
                    ));
                }
            }
            Err(e) => problems.push(format!("{id}: {e}")),
        }
        let entries = if spec.format == ArchiveFormat::File {
            BTreeSet::from([name.to_owned()])
        } else {
            match run("/usr/bin/bsdtar", &["-tf", &path.to_string_lossy()], 300) {
                Ok(out) => String::from_utf8_lossy(&out)
                    .lines()
                    .map(|l| l.trim_start_matches("./").trim_end_matches('/').to_owned())
                    .filter(|l| !l.is_empty())
                    .collect(),
                Err(e) => {
                    problems.push(format!("{id}: {e}"));
                    continue;
                }
            }
        };
        archives.insert(
            id.clone(),
            Archive {
                path: path.clone(),
                format: spec.format,
                entries,
            },
        );
    }

    let need = |id: &ArtifactId, rel: String, what: &str, problems: &mut Vec<String>| {
        if let Some(a) = archives.get(id)
            && !a.has(&rel)
        {
            problems.push(format!("{id}: {what} {rel} is not in the archive"));
        }
    };
    for r in &c.runtimes.runtimes {
        let l = &r.layout;
        for (what, p) in [
            ("bin", &l.bin),
            ("loader", &l.loader),
            ("ntdll", &l.ntdll),
            ("wineserver", &l.wineserver),
            ("lib_wine", &l.lib_wine),
        ] {
            need(&r.id, format!("{}/{}", l.root, p), what, &mut problems);
        }
        for req in &r.requires {
            for sub in std::iter::once(&req.subpath).chain(&req.extra_subpaths) {
                need(
                    &req.artifact,
                    sub.to_string(),
                    "requirement subpath",
                    &mut problems,
                );
            }
        }
    }
    let mut stamp_checks = Vec::new();
    let mut config_checks = Vec::new();
    for r in &c.renderers.renderers {
        let Some(a) = &r.artifact else { continue };
        for rule in &r.strategies {
            match &rule.strategy {
                InstallStrategy::EnvPrepend { dir, .. } => {
                    need(a, dir.to_string(), "env-prepend dir", &mut problems);
                    if let Some(arch) = archives.get(a) {
                        for sub in ["x86_64-windows", "i386-windows"] {
                            for dll in arch.files_under(&format!("{dir}/{sub}")) {
                                stamp_checks.push((a.clone(), dll, true));
                            }
                        }
                    }
                }
                InstallStrategy::AddOnlyPath { dir } => {
                    need(a, dir.to_string(), "add-only dir", &mut problems)
                }
                InstallStrategy::PrefixLink { links, .. } => {
                    for l in links {
                        need(a, l.file.to_string(), "link target", &mut problems);
                        let allowed = STAMPED_LINKS_ALLOWED.contains(&l.file.as_str());
                        if !allowed {
                            stamp_checks.push((a.clone(), l.file.to_string(), false));
                        }
                        if let Some(cfg) = &l.config {
                            need(a, cfg.file.to_string(), "link config", &mut problems);
                            config_checks.push((a.clone(), cfg.clone()));
                        }
                    }
                }
                InstallStrategy::RuntimeClone { .. } | InstallStrategy::EnvOnly {} => {}
            }
        }
        for dirs in [&r.pe_flavours.builtin, &r.pe_flavours.native]
            .into_iter()
            .flatten()
        {
            for d in [&dirs.x64, &dirs.x86].into_iter().flatten() {
                need(a, d.to_string(), "PE flavour dir", &mut problems);
            }
        }
        if let Some(icd) = &r.icd {
            need(a, icd.to_string(), "icd", &mut problems);
        }
        for e in &r.env {
            for part in e.value.split(':') {
                if let Some(rel) = part.strip_prefix("{root}/") {
                    need(a, rel.to_owned(), "env path", &mut problems);
                }
            }
        }
    }
    for comp in &c.components.components {
        if let Some(entry) = &comp.entry {
            need(&comp.id, entry.to_string(), "entry", &mut problems);
        }
    }
    for (id, rel, want_stamp) in &stamp_checks {
        let Some(a) = archives.get(id) else { continue };
        if a.format == ArchiveFormat::File {
            continue;
        }
        match a.stamped(rel) {
            Ok(s) if s == *want_stamp => {}
            Ok(s) => problems.push(format!(
                "{id}: {rel} is {} but its install mode needs it {}",
                if s { "builtin-stamped" } else { "unstamped" },
                if *want_stamp { "stamped" } else { "unstamped" }
            )),
            Err(e) => problems.push(format!("{id}: {e}")),
        }
    }

    // A link config sets only keys its template documents: each has a `key=` line in the
    // template's own `[section]` (cnc-ddraw's `ddraw.ini`), so no key is invented.
    for (id, cfg) in &config_checks {
        let Some(a) = archives.get(id) else { continue };
        match a.read(cfg.file.as_str()) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let keys = section_keys(&text, &cfg.section);
                for k in cfg.set.keys() {
                    if !keys.iter().any(|have| have.eq_ignore_ascii_case(k)) {
                        problems.push(format!(
                            "{id}: {} [{}] has no `{k}=` line: the config sets an undocumented key",
                            cfg.file, cfg.section
                        ));
                    }
                }
            }
            Err(e) => problems.push(format!("{id}: {e}")),
        }
    }

    eprintln!(
        "checked {} of {} archives, {} stamp checks, {} link configs",
        archives.len(),
        specs.len(),
        stamp_checks.len(),
        config_checks.len()
    );
    if !not_here.is_empty() {
        eprintln!(
            "not under $DEV/downloads (fetched only on a user's Mac): {}",
            not_here.join(", ")
        );
    }
    assert!(
        problems.is_empty(),
        "{} problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
    assert_eq!(
        archives.len() + not_here.len(),
        specs.len(),
        "every catalog archive is in $DEV/downloads"
    );
}

#[test]
fn section_keys_reads_the_first_section_only() {
    let ini = "; c\r\n[DDraw]\r\n; Note: windowed=true\r\nwindowed=false\r\n fullscreen = false\r\n\
               [Game]\r\nmaintas=false\r\n[ddraw]\r\nmaintas=false\r\n";
    assert_eq!(section_keys(ini, "ddraw"), ["windowed", "fullscreen"]);
    assert!(section_keys(ini, "none").is_empty());
}
