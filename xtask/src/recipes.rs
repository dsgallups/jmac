//! `cargo xtask recipes`: recipe tooling (ARCHITECTURE §14). `lint_hook` is what `cargo xtask check`
//! runs.
//!
//! Owner: WP-1.6 (Compat); `recipes import-protonfixes` is WP-4.3's.
//!
//! - `cargo xtask recipes lint [PATH]` lints `recipes/` (or `PATH`) exactly as `wintomac recipe
//!   lint` does, by running it: `wtm_compat::lint` against the compiled-in catalog. (xtask does
//!   not link `wtm-compat`/`wtm-catalog`, so it goes through the CLI; the in-process call is
//!   requested in `docs/design/contract-changes.md`, WP-1.6.) It prints the CLI's keys and exits
//!   with its code: 0 clean, 1 with errors.
//! - `lint_hook` runs the same over `recipes/` for `cargo xtask check` and fails the step on any
//!   error; warnings are printed.
//! - `cargo xtask recipes import-protonfixes [--dry-run] [--fetch] [--recipes DIR] <dir>`
//!   (ARCHITECTURE §14 "umu-protonfixes import"): converts the straight-line
//!   `gamefixes-steam/<appid>.py` files of a pinned umu-protonfixes checkout into
//!   `recipes/steam/<appid>.toml`, parsing only (wtm-compat's `compat-data protonfixes` filter;
//!   nothing is ever executed). `<dir>` must be what `--fetch` unpacked from the archive
//!   `catalog/components.toml` pins (`component/umu-protonfixes-*`): its `.wtm-source` marker
//!   lists every file's sha256 and is checked first. Symlinked files are protonfixes' aliases:
//!   their appids join the target's recipe. Every recipe it writes is a **draft** (`draft = true`,
//!   decision U4 of 2026-11-09): compiled in, linted, and changing nothing until a run on macOS
//!   promotes it (`recipes/README.md` "Drafts"). A recipe that is not a draft (hand-written, or a
//!   promoted import) is never replaced, and its appids are never claimed; an earlier draft is
//!   replaced, its `rev` bumped only when the text changes, and dropped when its fix no longer
//!   converts. The result is linted through `wintomac recipe lint` against the catalog;
//!   `--dry-run` does all of it on an APFS clone of `recipes/` and writes nothing.

use crate::protondb::{FILTER_DEADLINE, Input, Pin, compat_data, dev_dir, sha256_hex};
use crate::util;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

/// Building the CLI the first time (cold) plus linting.
const LINT_DEADLINE: Duration = Duration::from_secs(900);

#[derive(clap::Args, Debug)]
pub struct Args {
    /// `lint [PATH]` (default `recipes/`) | `import-protonfixes [--dry-run] [--fetch]
    /// [--recipes DIR] <dir>`
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

pub fn run(args: Args) -> Result<ExitCode> {
    let root = util::repo_root();
    match args.args.split_first() {
        Some((cmd, rest)) if cmd == "lint" && rest.len() <= 1 => {
            let path = match rest.first() {
                Some(p) => std::path::absolute(p).with_context(|| format!("path {p:?}"))?,
                None => root.join("recipes"),
            };
            let out = lint(&path)?;
            print!("{}", out.stdout);
            eprint!("{}", out.stderr);
            Ok(match out.status.code() {
                Some(0) => ExitCode::SUCCESS,
                Some(c) => ExitCode::from(u8::try_from(c).unwrap_or(1)),
                None => ExitCode::FAILURE,
            })
        }
        Some((cmd, rest)) if cmd == "import-protonfixes" => {
            let o = match import_opts(rest) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("cargo xtask recipes import-protonfixes: {e:#}");
                    return Ok(ExitCode::from(2));
                }
            };
            match import(&root, &o) {
                Ok((lines, ok)) => {
                    for l in lines {
                        println!("{l}");
                    }
                    Ok(if ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    })
                }
                Err(e) => {
                    eprintln!("cargo xtask recipes import-protonfixes: {e:#}");
                    Ok(ExitCode::FAILURE)
                }
            }
        }
        _ => {
            eprintln!(
                "usage: cargo xtask recipes lint [PATH] | import-protonfixes [--dry-run] [--fetch] \
                 [--recipes DIR] <dir>"
            );
            Ok(ExitCode::from(2))
        }
    }
}

/// The marker `--fetch` writes into a checkout: what it was unpacked from, and every file.
const MARKER: &str = ".wtm-source";
/// Unpacking the archive.
const UNPACK_DEADLINE: Duration = Duration::from_secs(300);

#[derive(Debug, Default)]
struct ImportOpts {
    dry_run: bool,
    fetch: bool,
    recipes: Option<PathBuf>,
    dir: PathBuf,
}

fn import_opts(args: &[String]) -> Result<ImportOpts> {
    let mut o = ImportOpts::default();
    let mut dir = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" => o.dry_run = true,
            "--fetch" => o.fetch = true,
            "--recipes" => {
                let d = it.next().context("--recipes needs a directory")?;
                o.recipes = Some(std::path::absolute(d)?);
            }
            s if s.starts_with('-') => bail!("unknown option {s:?}"),
            d if dir.is_none() => dir = Some(std::path::absolute(d)?),
            d => bail!("one checkout only (got {d:?} too)"),
        }
    }
    o.dir = dir.context("usage: import-protonfixes [--dry-run] [--fetch] [--recipes DIR] <dir>")?;
    Ok(o)
}

/// The checkout's file manifest: `<rel> <sha256>` for files, `<rel> -> <target>` for symlinks,
/// sorted, over `LICENSE` and `gamefixes-steam/`.
fn manifest(dir: &Path) -> Result<String> {
    let mut lines = Vec::new();
    let license = dir.join("LICENSE");
    let sha = |p: &Path| -> Result<String> { sha256_hex(p) };
    lines.push(format!("LICENSE {}", sha(&license)?));
    let fixes = dir.join("gamefixes-steam");
    let mut names: Vec<String> = std::fs::read_dir(&fixes)
        .with_context(|| format!("read {}", fixes.display()))?
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_>>()?;
    names.sort();
    for n in names {
        let p = fixes.join(&n);
        let meta = std::fs::symlink_metadata(&p)?;
        if meta.file_type().is_symlink() {
            let t = std::fs::read_link(&p)?;
            lines.push(format!("gamefixes-steam/{n} -> {}", t.display()));
        } else if meta.is_file() {
            lines.push(format!("gamefixes-steam/{n} {}", sha(&p)?));
        }
    }
    Ok(lines.join("\n") + "\n")
}

/// Unpacks the pinned archive into `dir` (which must not exist) and writes the marker.
fn fetch_checkout(pin: &Pin, archive: &Path, dir: &Path) -> Result<()> {
    pin.ensure(archive, true)?;
    if dir.exists() {
        bail!(
            "{} exists: --fetch unpacks into a new directory",
            dir.display()
        );
    }
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    unpack_stripped(archive, dir)?;
    let m = manifest(dir)?;
    std::fs::write(
        dir.join(MARKER),
        format!(
            "component={}\nsha256={}\ncommit={}\n{m}",
            pin.id, pin.sha256, pin.version
        ),
    )
    .context("write the marker")
}

/// Unpacks the gzipped tarball `archive` into `dir` with its first path component stripped (the
/// GitHub archive's `<repo>-<commit>/`), in process. Only plain files, directories and relative
/// symlinks whose target stays inside the tree are written (protonfixes' aliases are symlinks);
/// anything else, and any path with `..` or a root, fails the unpack. Nothing is ever written
/// through a symlink: an entry below a symlink the archive made, or one that would replace a path
/// already there (other than a directory declared again), fails it, and each entry's parent must
/// resolve inside `dir`. So a chain of symlinks that each look in-tree (`a/b -> ..`, then
/// `a/b/c -> ../..`) cannot carry a later entry out. Modes lose set-id bits.
fn unpack_stripped(archive: &Path, dir: &Path) -> Result<()> {
    use std::path::Component;
    let f = std::fs::File::open(archive).with_context(|| format!("open {}", archive.display()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
    tar.set_preserve_permissions(false);
    tar.set_unpack_xattrs(false);
    let root = dir
        .canonicalize()
        .with_context(|| format!("resolve {}", dir.display()))?;
    let mut links: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let plain = |p: &Path| p.components().all(|c| matches!(c, Component::Normal(_)));
    for e in tar
        .entries()
        .with_context(|| format!("read {}", archive.display()))?
    {
        let mut e = e.with_context(|| format!("read {}", archive.display()))?;
        let path = e.path()?.into_owned();
        let rel: PathBuf = path.components().skip(1).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        if !plain(&rel) {
            bail!("{}: {} leaves the tree", archive.display(), path.display());
        }
        let kind = e.header().entry_type();
        if kind.is_symlink() {
            let target = e
                .link_name()?
                .context("a symlink without a target")?
                .into_owned();
            let depth = rel.components().count() - 1;
            let ups = target
                .components()
                .take_while(|c| matches!(c, Component::ParentDir))
                .count();
            let rest_plain = target
                .components()
                .skip(ups)
                .all(|c| matches!(c, Component::Normal(_)));
            if target.is_absolute() || ups > depth || !rest_plain {
                bail!(
                    "{}: symlink {} -> {} leaves the tree",
                    archive.display(),
                    rel.display(),
                    target.display()
                );
            }
        } else if !(kind.is_file() || kind.is_dir() || kind.is_pax_global_extensions()) {
            bail!(
                "{}: {} is neither a file, a directory nor a symlink",
                archive.display(),
                path.display()
            );
        }
        if kind.is_pax_global_extensions() {
            continue;
        }
        if let Some(link) = rel.ancestors().skip(1).find(|a| links.contains(*a)) {
            bail!(
                "{}: {} lies below the symlink {}",
                archive.display(),
                path.display(),
                link.display()
            );
        }
        let dest = dir.join(&rel);
        match std::fs::symlink_metadata(&dest) {
            Ok(m) if kind.is_dir() && m.is_dir() => {}
            Ok(_) => bail!(
                "{}: {} is in the archive twice",
                archive.display(),
                rel.display()
            ),
            Err(_) => {}
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
            let real = parent
                .canonicalize()
                .with_context(|| format!("resolve {}", parent.display()))?;
            if !real.starts_with(&root) {
                bail!("{}: {} leaves the tree", archive.display(), path.display());
            }
        }
        e.unpack(&dest)
            .with_context(|| format!("unpack {}", dest.display()))?;
        if kind.is_symlink() {
            links.insert(rel.clone());
        }
        if kind.is_file() || kind.is_dir() {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = if kind.is_dir() || e.header().mode()? & 0o111 != 0 {
                0o755
            } else {
                0o644
            };
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

/// Checks that `dir` is the pinned checkout, unchanged since `--fetch` unpacked it.
fn verify_checkout(pin: &Pin, dir: &Path) -> Result<()> {
    let marker = dir.join(MARKER);
    let text = std::fs::read_to_string(&marker).with_context(|| {
        format!(
            "{} has no {MARKER}: unpack the pinned archive with `cargo xtask recipes \
             import-protonfixes --fetch <new dir>`",
            dir.display()
        )
    })?;
    let mut lines = text.splitn(4, '\n');
    let want = [
        format!("component={}", pin.id),
        format!("sha256={}", pin.sha256),
        format!("commit={}", pin.version),
    ];
    for w in &want {
        if lines.next() != Some(w.as_str()) {
            bail!("{}: not unpacked from {} ({w})", marker.display(), pin.id);
        }
    }
    if lines.next().unwrap_or_default() != manifest(dir)? {
        bail!(
            "{}: the files changed since they were unpacked from {}",
            dir.display(),
            pin.id
        );
    }
    Ok(())
}

/// `id = "…"` of a recipe text.
fn recipe_id(text: &str) -> Option<String> {
    let v: toml::Value = toml::from_str(text).ok()?;
    v.get("id")?.as_str().map(str::to_owned)
}

/// A draft written by this import (`wtm_compat::protonfixes::is_imported`): it may be replaced.
/// A promoted import (no `draft` line) counts as hand-written.
fn is_imported(text: &str) -> bool {
    let line = |prefix: &str| text.lines().any(|l| l.trim_start().starts_with(prefix));
    line("protonfixes = \"gamefixes-") && line("draft = true")
}

fn import(root: &Path, o: &ImportOpts) -> Result<(Vec<String>, bool)> {
    let pin = Pin::find(root, "component/umu-protonfixes-")?;
    let dev = dev_dir()?;
    if o.fetch && !o.dir.exists() {
        let archive = pin.local(&dev, "umu-protonfixes-archive");
        fetch_checkout(&pin, &archive, &o.dir)?;
    }
    verify_checkout(&pin, &o.dir)?;
    let recipes = o.recipes.clone().unwrap_or_else(|| root.join("recipes"));

    // The fixes: real files, and symlinks as aliases of their target.
    let fixes = o.dir.join("gamefixes-steam");
    let mut files: BTreeMap<u32, String> = BTreeMap::new();
    let mut aliases: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut seen = 0usize;
    for e in std::fs::read_dir(&fixes).with_context(|| format!("read {}", fixes.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(appid) = appid_of(&name) else {
            continue;
        };
        seen += 1;
        let p = e.path();
        if std::fs::symlink_metadata(&p)?.file_type().is_symlink() {
            let t = std::fs::read_link(&p)?;
            let local = t.parent().is_none_or(|d| d.as_os_str().is_empty());
            if let (true, Some(target)) = (
                local,
                t.file_name().and_then(|n| appid_of(&n.to_string_lossy())),
            ) {
                aliases.entry(target).or_default().push(appid);
            }
            continue;
        }
        files.insert(
            appid,
            std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?,
        );
    }

    // What `recipes/` holds: hand-written recipes (kept, their ids and appids taken) and earlier
    // imports (replaced).
    let steam = recipes.join("steam");
    let mut hand: BTreeSet<u32> = BTreeSet::new();
    let mut imported: BTreeMap<u32, String> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for f in util::toml_files(&recipes)? {
        let text = std::fs::read_to_string(&f)?;
        let in_steam = f.parent() == Some(steam.as_path());
        let appid = f
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|_| in_steam);
        match appid {
            Some(a) if is_imported(&text) => {
                imported.insert(a, text);
            }
            _ => {
                if let Some(a) = appid {
                    hand.insert(a);
                }
                if let Some(id) = recipe_id(&text) {
                    taken.insert(id);
                }
                // A hand-written recipe may claim more appids than its file name.
                if let Ok(v) = toml::from_str::<toml::Value>(&text)
                    && let Some(ids) = v
                        .get("match")
                        .and_then(|m| m.get("steam_appids"))
                        .and_then(toml::Value::as_array)
                {
                    hand.extend(
                        ids.iter()
                            .filter_map(toml::Value::as_integer)
                            .filter_map(|n| u32::try_from(n).ok()),
                    );
                }
            }
        }
    }
    let commit = pin.version.clone();
    let mut req_files = Vec::new();
    let mut kept = 0usize;
    for (appid, text) in &files {
        if hand.contains(appid) {
            kept += 1;
            continue;
        }
        let al: Vec<u32> = aliases
            .get(appid)
            .map(|v| v.iter().copied().filter(|a| !hand.contains(a)).collect())
            .unwrap_or_default();
        req_files.push(serde_json::json!({
            "appid": appid,
            "rel": format!("gamefixes-steam/{appid}.py"),
            "text": text,
            "aliases": al,
            "existing": imported.get(appid),
        }));
    }
    let req = serde_json::json!({
        "commit": commit,
        "taken": taken.iter().collect::<Vec<_>>(),
        "files": req_files,
    });
    let out = compat_data(
        &["protonfixes"],
        Input::Bytes(serde_json::to_vec(&req)?),
        FILTER_DEADLINE,
    )?;
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&out).context("compat-data protonfixes printed no results")?;

    // Apply to `recipes/`, or to an APFS clone of it for --dry-run (removed on every way out).
    let scratch = if o.dry_run {
        Some(Scratch(tempfile_dir()?))
    } else {
        None
    };
    let target = if let Some(Scratch(scratch)) = &scratch {
        let t = scratch.join("recipes");
        let mut cp = Command::new("/bin/cp");
        cp.arg("-c").arg("-R").arg(&recipes).arg(&t);
        let r = util::run_capture(&mut cp, UNPACK_DEADLINE)?;
        if !r.status.success() {
            bail!("cp -c -R {}: {}", recipes.display(), r.stderr.trim());
        }
        t
    } else {
        recipes.clone()
    };
    let tsteam = target.join("steam");
    std::fs::create_dir_all(&tsteam)?;
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut lines = vec![
        format!("source={}", pin.id),
        format!("commit={commit}"),
        format!("checkout={}", o.dir.display()),
    ];
    let (mut written, mut unchanged) = (0usize, 0usize);
    let mut produced = BTreeSet::new();
    let mut todo_lines = Vec::new();
    for r in &results {
        let outcome = r["outcome"].as_str().unwrap_or("?");
        *counts
            .entry(match outcome {
                "recipe" => "recipe",
                "todo" => "todo",
                "empty" => "empty",
                "rejected" => "rejected",
                _ => "unknown",
            })
            .or_default() += 1;
        let appid = r["appid"]
            .as_u64()
            .and_then(|a| u32::try_from(a).ok())
            .unwrap_or(0);
        let rel = r["rel"].as_str().unwrap_or_default();
        match (outcome, r["toml"].as_str()) {
            ("recipe", Some(toml)) => {
                produced.insert(appid);
                let path = tsteam.join(format!("{appid}.toml"));
                if std::fs::read_to_string(&path).ok().as_deref() == Some(toml) {
                    unchanged += 1;
                } else {
                    std::fs::write(&path, toml)
                        .with_context(|| format!("write {}", path.display()))?;
                    written += 1;
                }
            }
            ("todo" | "rejected", _) => {
                todo_lines.push(format!(
                    "{rel}: {}",
                    r["reason"].as_str().unwrap_or_default()
                ));
            }
            _ => {}
        }
    }
    // Earlier imports whose fix no longer converts.
    let mut removed = 0usize;
    for appid in imported.keys() {
        if !produced.contains(appid) {
            let p = tsteam.join(format!("{appid}.toml"));
            if p.exists() {
                std::fs::remove_file(&p).with_context(|| format!("remove {}", p.display()))?;
                removed += 1;
            }
        }
    }
    let lint_out = lint(&target)?;
    let lv = |k: &str| value(&lint_out.stdout, k).unwrap_or("?").to_owned();
    let lint_errors = lv("errors");
    let ok = lint_out.status.success() && lint_errors == "0";
    let n = |k: &str| counts.get(k).copied().unwrap_or(0);
    lines.extend([
        format!("files={seen}"),
        format!("aliases={}", aliases.values().map(Vec::len).sum::<usize>()),
        format!("recipes={}", n("recipe")),
        format!("written={written}"),
        format!("unchanged={unchanged}"),
        format!("removed={removed}"),
        format!("todo={}", n("todo")),
        format!("empty={}", n("empty")),
        format!("rejected={}", n("rejected")),
        format!("kept={kept}"),
        format!("lint.files={}", lv("files")),
        format!("lint.errors={lint_errors}"),
        format!("lint.warnings={}", lv("warnings")),
        format!("mode={}", if o.dry_run { "dry-run" } else { "write" }),
    ]);
    for (i, t) in todo_lines.iter().enumerate() {
        lines.push(format!("todo[{i}]={}", t.replace('\n', " ")));
    }
    if !ok {
        for l in lint_out
            .stdout
            .lines()
            .filter(|l| l.starts_with("problem["))
        {
            lines.push(format!("lint.{l}"));
        }
    }
    drop(scratch);
    Ok((lines, ok))
}

/// A scratch directory removed when it goes out of scope (also on an early error).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fresh scratch directory under the system temp dir.
fn tempfile_dir() -> Result<PathBuf> {
    let d = std::env::temp_dir().join(format!(
        "wtm-import-protonfixes-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&d).with_context(|| format!("create {}", d.display()))?;
    Ok(d)
}

/// `gamefixes-steam/<appid>.py`'s appid (not `default.py`, `__init__.py`, …).
fn appid_of(name: &str) -> Option<u32> {
    let stem = name.strip_suffix(".py")?;
    let n: u32 = stem.parse().ok()?;
    (n > 0 && n.to_string() == stem).then_some(n)
}

/// `wintomac recipe lint <path>`, from this workspace's CLI.
fn lint(path: &Path) -> Result<util::Captured> {
    let path = path
        .to_str()
        .with_context(|| format!("{} is not UTF-8", path.display()))?;
    let mut cmd: Command = util::cargo();
    cmd.args([
        "run",
        "--quiet",
        "-p",
        "wintomac-cli",
        "--bin",
        "wintomac",
        "--",
        "recipe",
        "lint",
        path,
    ])
    // The product core, never the scripted one.
    .env_remove("WINTOMAC_FAKE_CORE")
    // On a data root of its own, which stays empty: every CLI command starts the core, and on a
    // debug build's default root (`$DEV/home`, the user's signed-in Steam prefix) that start runs
    // the store's cleanup and session recovery for what is only a lint.
    .env(
        "WINTOMAC_HOME",
        util::repo_root().join("target").join("recipe-lint-home"),
    );
    util::run_capture(&mut cmd, LINT_DEADLINE)
}

/// The value of `key=` in CLI output.
fn value<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    stdout
        .lines()
        .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

/// `cargo xtask recipes lint`, as run by `cargo xtask check` (offline).
pub fn lint_hook(root: &Path) -> Result<util::Hook> {
    let out = lint(&root.join("recipes"))?;
    let errors: u32 = value(&out.stdout, "errors")
        .and_then(|v| v.parse().ok())
        .with_context(|| {
            format!(
                "`wintomac recipe lint` printed no errors= ({}):\n{}{}",
                out.status, out.stdout, out.stderr
            )
        })?;
    let warnings = value(&out.stdout, "warnings").unwrap_or("0");
    let problems: Vec<&str> = out
        .stdout
        .lines()
        .filter(|l| l.starts_with("problem["))
        .collect();
    if errors > 0 || !out.status.success() {
        bail!(
            "recipe lint: {errors} error(s), {warnings} warning(s):\n  {}",
            problems.join("\n  ")
        );
    }
    if !problems.is_empty() {
        println!(
            "check recipes: {warnings} warning(s):\n  {}",
            problems.join("\n  ")
        );
    }
    Ok(util::Hook::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_arguments() {
        let o = import_opts(&["--dry-run".into(), "/x/y".into()]).unwrap();
        assert!(o.dry_run && !o.fetch);
        assert_eq!(o.dir, Path::new("/x/y"));
        assert!(import_opts(&[]).is_err());
        assert!(import_opts(&["a".into(), "b".into()]).is_err());
        assert!(import_opts(&["--nope".into(), "a".into()]).is_err());
        assert_eq!(appid_of("1017900.py"), Some(1_017_900));
        assert_eq!(appid_of("default.py"), None);
    }

    fn targz(path: &Path, entries: &[(&str, Option<&str>, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (name, link, data) in entries {
            let mut h = tar::Header::new_gnu();
            match link {
                Some(t) => {
                    h.set_entry_type(tar::EntryType::Symlink);
                    h.set_size(0);
                    h.set_mode(0o777);
                    h.set_link_name(t).unwrap();
                    h.set_path(name).unwrap();
                    h.set_cksum();
                    b.append(&h, &[][..]).unwrap();
                }
                None => {
                    h.set_size(data.len() as u64);
                    h.set_mode(0o4755);
                    h.set_path(name).unwrap();
                    h.set_cksum();
                    b.append(&h, *data).unwrap();
                }
            }
        }
        b.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn the_archive_unpacks_stripped_and_stays_in_its_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a.tar.gz");
        targz(
            &a,
            &[
                ("repo-abc/LICENSE", None, b"BSD"),
                ("repo-abc/gamefixes-steam/10.py", None, b"x"),
                ("repo-abc/gamefixes-steam/20.py", Some("10.py"), b""),
            ],
        );
        let d = tmp.path().join("out");
        std::fs::create_dir_all(&d).unwrap();
        unpack_stripped(&a, &d).unwrap();
        assert_eq!(std::fs::read(d.join("LICENSE")).unwrap(), b"BSD");
        assert_eq!(
            std::fs::read_link(d.join("gamefixes-steam/20.py")).unwrap(),
            Path::new("10.py")
        );
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(d.join("LICENSE"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o755, "no set-id bit survives");
        for bad in [
            vec![("repo/../evil", None, &b"x"[..])],
            vec![("repo/x/link", Some("../../../etc/passwd"), &b""[..])],
            vec![("repo/link", Some("/etc/passwd"), &b""[..])],
            // Each symlink looks in-tree on its own, but the second sits below the first and
            // points two levels above `out`; the file would then land outside.
            vec![
                ("repo/a/b", Some(".."), &b""[..]),
                ("repo/a/b/c", Some("../.."), &b""[..]),
                ("repo/a/b/c/x", None, &b"x"[..]),
            ],
            // A file replacing a symlink the archive made, and a symlink replacing a directory.
            vec![("repo/l", Some("f"), &b""[..]), ("repo/l", None, &b"x"[..])],
            vec![
                ("repo/d/f", None, &b"x"[..]),
                ("repo/d", Some("e"), &b""[..]),
            ],
        ] {
            let p = tmp.path().join("bad.tar.gz");
            // `tar::Header::set_path` refuses `..` itself, so build that one by hand.
            if bad[0].0.contains("..") && bad[0].1.is_none() {
                let f = std::fs::File::create(&p).unwrap();
                let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
                let mut b = tar::Builder::new(gz);
                let mut h = tar::Header::new_old();
                let name = bad[0].0.as_bytes();
                h.as_old_mut().name[..name.len()].copy_from_slice(name);
                h.set_size(1);
                h.set_mode(0o644);
                h.set_cksum();
                b.append(&h, &b"x"[..]).unwrap();
                b.into_inner().unwrap().finish().unwrap();
            } else {
                targz(&p, &bad);
            }
            let out = tmp
                .path()
                .join("nest")
                .join(format!("o{}", bad.len() * 100 + bad[0].0.len()));
            std::fs::create_dir_all(&out).unwrap();
            let err = format!("{:#}", unpack_stripped(&p, &out).unwrap_err());
            let why = match bad.len() {
                3 => "below the symlink",
                2 => "in the archive twice",
                _ => "leaves the tree",
            };
            assert!(err.contains(why), "{bad:?}: {err}");
            assert!(
                !tmp.path().join("nest/x").exists() && !tmp.path().join("x").exists(),
                "nothing landed outside: {bad:?}"
            );
        }
    }

    #[test]
    fn a_checkout_is_verified_against_its_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::create_dir_all(d.join("gamefixes-steam")).unwrap();
        std::fs::write(d.join("LICENSE"), "BSD").unwrap();
        std::fs::write(d.join("gamefixes-steam/10.py"), "x").unwrap();
        std::os::unix::fs::symlink("10.py", d.join("gamefixes-steam/20.py")).unwrap();
        let pin = Pin {
            id: "component/umu-protonfixes-28a02c25".into(),
            version: "28a02c25".into(),
            sha256: "a".repeat(64),
            size: 1,
            url: "https://example.invalid/x.tar.gz".into(),
        };
        assert!(
            verify_checkout(&pin, d)
                .unwrap_err()
                .to_string()
                .contains("--fetch")
        );
        let m = manifest(d).unwrap();
        assert!(m.contains("gamefixes-steam/20.py -> 10.py"), "{m}");
        std::fs::write(
            d.join(MARKER),
            format!(
                "component={}\nsha256={}\ncommit={}\n{m}",
                pin.id, pin.sha256, pin.version
            ),
        )
        .unwrap();
        verify_checkout(&pin, d).unwrap();
        std::fs::write(d.join("gamefixes-steam/10.py"), "y").unwrap();
        assert!(
            verify_checkout(&pin, d)
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
        let other = Pin {
            version: "other".into(),
            ..pin
        };
        assert!(verify_checkout(&other, d).is_err());
    }

    #[test]
    fn reads_keys() {
        let out = "files=3\nerrors=0\nwarnings=1\nproblem[0].file=x\n";
        assert_eq!(value(out, "errors"), Some("0"));
        assert_eq!(value(out, "warnings"), Some("1"));
        assert_eq!(value(out, "problem[0].file"), Some("x"));
        assert_eq!(value(out, "error"), None);
    }
}
