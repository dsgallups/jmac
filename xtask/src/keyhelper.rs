//! `cargo xtask keyhelper [--check-stable] [--force]`: builds the frozen-source `wtm-keyhelper`
//! and checks its cdhash (ARCHITECTURE §12.1 "Keychain access in development").
//!
//! Owner: WP-1.8a (Steam).
//!
//! The Keychain item's ACL trusts the helper by its cdhash (it is ad-hoc signed), so the helper
//! must come out bit-identical from the same source, and must be rebuilt only when that source
//! changes; then the user answers "Always Allow" once per source change, never per `cargo build`.
//!
//! - **Source hash.** sha256 over `crates/wtm-keyhelper/src/**/*.rs` (path and content of each
//!   file, sorted) and the standalone manifest below. Nothing else: a toolchain bump does not
//!   rebuild an installed helper (its cdhash, and the ACL, stay).
//! - **Build.** The sources are copied to `$DEV/keyhelper/src-<hash8>/pkg`, a standalone package
//!   (no workspace, std only, `panic = "abort"`, no debug info, stripped), built with the pinned
//!   toolchain (`rust-toolchain.toml` copied beside it), `--offline`, a cleared `RUSTFLAGS`, and
//!   `--remap-path-prefix` for the package path. The package and target paths depend only on
//!   the hash (ld64's `LC_UUID` hashes the object paths), so every worktree builds the same
//!   bytes. The result is re-signed ad hoc with the fixed identifier
//!   `io.github.dsgallups.wintomac.keyhelper`, so its cdhash depends on its code alone.
//! - **Install.** `$DEV/bin/wtm-keyhelper` (atomic rename) plus `$DEV/bin/wtm-keyhelper.srchash`;
//!   skipped when the installed hash matches (unless `--force`).
//! - **`--check-stable`.** Two clean builds (the target dir wiped before each) of the package; exit 0 when
//!   their cdhashes are equal, 1 otherwise. It also says whether the installed helper matches.
//!
//! Output (stdout, `key=value`): `keyhelper=up-to-date|built|checked`, `source_hash`, `path`,
//! `cdhash`, and for `--check-stable` `cdhash_a`, `cdhash_b`, `stable`, `installed_matches`.

use crate::util;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// `--check-stable` (two clean builds must give the same cdhash) and/or `--force` (rebuild
    /// and reinstall even when the installed source hash matches)
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Opts {
    check_stable: bool,
    force: bool,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts::default();
    for a in args {
        match a.as_str() {
            "--check-stable" => o.check_stable = true,
            "--force" => o.force = true,
            other => bail!("unknown argument {other:?} (expected --check-stable, --force)"),
        }
    }
    Ok(o)
}

/// The code signing identifier of every helper build.
pub const IDENTIFIER: &str = "io.github.dsgallups.wintomac.keyhelper";

/// The standalone manifest the helper is built from (part of the source hash).
const MANIFEST: &str = r#"[package]
name = "wtm-keyhelper"
version = "0.1.0"
edition = "2024"
license = "GPL-3.0-or-later"
publish = false

[lints.rust]
unsafe_code = "deny"

[[bin]]
name = "wtm-keyhelper"
path = "src/main.rs"

[dependencies]

[profile.release]
opt-level = 3
lto = true
codegen-units = 1
panic = "abort"
debug = false
strip = true
incremental = false

[workspace]
"#;

/// A release build of a std-only binary takes seconds; this bounds a hang.
const BUILD_DEADLINE: Duration = Duration::from_secs(15 * 60);
const TOOL_DEADLINE: Duration = Duration::from_secs(60);

pub fn run(args: Args) -> Result<ExitCode> {
    let o = parse(&args.args)?;
    let root = util::repo_root();
    let host = wtm_testkit::locks::SystemHost::new();
    let dev = wtm_testkit::locks::dev_dir(&host).context("the dev data dir ($DEV)")?;
    let src = root.join("crates/wtm-keyhelper/src");
    let files = sources(&src)?;
    let hash = source_hash(&src, &files, &dev)?;
    let h8 = &hash[..8];
    let bin_dir = dev.join("bin");
    let installed = bin_dir.join("wtm-keyhelper");
    let stamp = bin_dir.join("wtm-keyhelper.srchash");
    let installed_hash = std::fs::read_to_string(&stamp)
        .ok()
        .map(|s| s.trim().to_owned());
    let up_to_date = installed.is_file() && installed_hash.as_deref() == Some(hash.as_str());

    if o.check_stable {
        let (pkg, target) = build_paths(&dev, h8);
        let out = dev.join("keyhelper").join(format!("check-{h8}"));
        reset_dir(&out)?;
        write_package(&root, &src, &files, &pkg)?;
        // Two clean builds: the target dir is wiped before each (`build_once`).
        let a = build_once(&pkg, &target, &out.join("a"))?;
        let b = build_once(&pkg, &target, &out.join("b"))?;
        let ca = cdhash(&a)?;
        let cb = cdhash(&b)?;
        let _ = std::fs::remove_dir_all(&target);
        let work = out;
        let installed_matches = if up_to_date {
            cdhash(&installed).map(|c| c == ca).unwrap_or(false)
        } else {
            false
        };
        // The check's builds are not kept (disk is tight); the package sources are.
        let _ = std::fs::remove_dir_all(&work);
        println!("keyhelper=checked");
        println!("source_hash={hash}");
        println!("cdhash_a={ca}");
        println!("cdhash_b={cb}");
        println!("stable={}", ca == cb);
        println!("installed_matches={installed_matches}");
        if ca != cb {
            eprintln!("cargo xtask keyhelper: two clean builds gave different cdhashes");
            return Ok(ExitCode::from(1));
        }
        return Ok(ExitCode::SUCCESS);
    }

    if up_to_date && !o.force {
        println!("keyhelper=up-to-date");
        println!("source_hash={hash}");
        println!("path={}", installed.display());
        println!("cdhash={}", cdhash(&installed)?);
        return Ok(ExitCode::SUCCESS);
    }
    let (pkg, target) = build_paths(&dev, h8);
    let work = dev.join("keyhelper").join(format!("out-{h8}"));
    reset_dir(&work)?;
    write_package(&root, &src, &files, &pkg)?;
    let built = build_once(&pkg, &target, &work)?;
    let _ = std::fs::remove_dir_all(&target);
    let c = cdhash(&built)?;
    std::fs::create_dir_all(&bin_dir).with_context(|| format!("mkdir {}", bin_dir.display()))?;
    let tmp = bin_dir.join(format!(".wtm-keyhelper.tmp-{}", std::process::id()));
    std::fs::copy(&built, &tmp).with_context(|| format!("copy to {}", tmp.display()))?;
    std::fs::rename(&tmp, &installed)
        .with_context(|| format!("install {}", installed.display()))?;
    std::fs::write(&stamp, format!("{hash}\n"))
        .with_context(|| format!("write {}", stamp.display()))?;
    let _ = std::fs::remove_dir_all(&work);
    if cdhash(&installed)? != c {
        bail!("the installed helper's cdhash differs from the build's");
    }
    println!("keyhelper=built");
    println!("source_hash={hash}");
    println!("path={}", installed.display());
    println!("cdhash={c}");
    eprintln!(
        "cargo xtask keyhelper: installed; the first Keychain write or read asks once (\"Always Allow\" is the user's answer)"
    );
    Ok(ExitCode::SUCCESS)
}

/// The package and target dirs of a source hash. Both paths are fixed per hash: ld64 derives
/// `LC_UUID` from its inputs, object paths included, so a build in another target dir gives
/// another cdhash. Every build of one source (`--check-stable` and the install) uses these.
fn build_paths(dev: &Path, h8: &str) -> (PathBuf, PathBuf) {
    let base = dev.join("keyhelper").join(format!("src-{h8}"));
    (base.join("pkg"), base.join("target"))
}

/// Every `*.rs` under `src`, relative, sorted.
fn sources(src: &Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = util::rust_files(src)?
        .into_iter()
        .map(|p| p.strip_prefix(src).map(Path::to_path_buf).unwrap_or(p))
        .collect();
    out.sort();
    if out.is_empty() {
        bail!("no sources under {}", src.display());
    }
    Ok(out)
}

/// sha256 over the manifest and every source file (relative path, NUL, length, content).
fn source_hash(src: &Path, files: &[PathBuf], dev: &Path) -> Result<String> {
    let mut blob = Vec::new();
    blob.extend_from_slice(MANIFEST.as_bytes());
    for f in files {
        let data = std::fs::read(src.join(f)).with_context(|| format!("read {}", f.display()))?;
        blob.push(0);
        blob.extend_from_slice(f.to_string_lossy().as_bytes());
        blob.push(0);
        blob.extend_from_slice(data.len().to_string().as_bytes());
        blob.push(0);
        blob.extend_from_slice(&data);
    }
    // wtm-testkit hashes files; hash the blob through a private scratch file under $DEV.
    let scratch = dev.join("keyhelper");
    std::fs::create_dir_all(&scratch).with_context(|| format!("mkdir {}", scratch.display()))?;
    let tmp = scratch.join(format!(".srchash-{}", std::process::id()));
    std::fs::write(&tmp, &blob).with_context(|| format!("write {}", tmp.display()))?;
    let d = wtm_testkit::dev_artifacts::sha256_file(&tmp);
    let _ = std::fs::remove_file(&tmp);
    Ok(
        d.map_err(|e| anyhow::anyhow!("hash the helper sources: {e}"))?
            .to_hex(),
    )
}

fn reset_dir(d: &Path) -> Result<()> {
    if d.exists() {
        std::fs::remove_dir_all(d).with_context(|| format!("remove {}", d.display()))?;
    }
    std::fs::create_dir_all(d).with_context(|| format!("mkdir {}", d.display()))
}

/// Writes the standalone package (manifest, toolchain pin, sources) at `pkg`.
fn write_package(root: &Path, src: &Path, files: &[PathBuf], pkg: &Path) -> Result<()> {
    reset_dir(pkg)?;
    std::fs::write(pkg.join("Cargo.toml"), MANIFEST)?;
    std::fs::copy(
        root.join("rust-toolchain.toml"),
        pkg.join("rust-toolchain.toml"),
    )
    .context("copy rust-toolchain.toml")?;
    for f in files {
        let to = pkg.join("src").join(f);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(src.join(f), &to).with_context(|| format!("copy {}", f.display()))?;
    }
    Ok(())
}

/// One clean release build of `pkg` into `target`; the signed binary lands in `out/`.
fn build_once(pkg: &Path, target: &Path, out: &Path) -> Result<PathBuf> {
    reset_dir(target)?;
    reset_dir(out)?;
    let remap = format!("--remap-path-prefix={}=/wtm-keyhelper", pkg.display());
    // `cargo` from PATH (rustup's proxy), so the copied rust-toolchain.toml picks the pinned
    // toolchain; the variables an outer cargo or the user's shell set are cleared.
    let mut c = Command::new("cargo");
    c.current_dir(pkg)
        .args(["build", "--release", "--offline", "--bin", "wtm-keyhelper"])
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_ENCODED_RUSTFLAGS", remap)
        .env("CARGO_INCREMENTAL", "0");
    for v in [
        "RUSTFLAGS",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_PROFILE_RELEASE_LTO",
        "CARGO_PROFILE_RELEASE_DEBUG",
        "CARGO_PROFILE_RELEASE_STRIP",
        "RUSTUP_TOOLCHAIN",
        "CARGO",
        "RUSTC",
        "CARGO_MANIFEST_DIR",
    ] {
        c.env_remove(v);
    }
    let st = util::run_inherit(&mut c, BUILD_DEADLINE)?;
    if !st.success() {
        bail!("building wtm-keyhelper failed ({st})");
    }
    let bin = out.join("wtm-keyhelper");
    std::fs::copy(target.join("release/wtm-keyhelper"), &bin).context("copy the built helper")?;
    let mut sign = Command::new("/usr/bin/codesign");
    sign.args(["--force", "--sign", "-", "--identifier", IDENTIFIER])
        .arg(&bin);
    let cap = util::run_capture(&mut sign, TOOL_DEADLINE)?;
    if !cap.status.success() {
        bail!("codesign failed: {}", cap.stderr.trim());
    }
    Ok(bin)
}

/// The `CDHash=` of a signed binary.
fn cdhash(bin: &Path) -> Result<String> {
    let mut c = Command::new("/usr/bin/codesign");
    c.arg("-dvvv").arg(bin);
    let cap = util::run_capture(&mut c, TOOL_DEADLINE)?;
    let text = format!("{}\n{}", cap.stdout, cap.stderr);
    text.lines()
        .find_map(|l| l.strip_prefix("CDHash="))
        .map(|s| s.trim().to_owned())
        .with_context(|| format!("no CDHash for {}: {}", bin.display(), cap.stderr.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyhelper_args() {
        assert_eq!(parse(&[]).unwrap(), Opts::default());
        let o = parse(&["--check-stable".into(), "--force".into()]).unwrap();
        assert!(o.check_stable && o.force);
        assert!(parse(&["--nope".into()]).is_err());
    }

    #[test]
    fn keyhelper_manifest_is_std_only_and_standalone() {
        let m: toml::Value = toml::from_str(MANIFEST).unwrap();
        assert!(m["dependencies"].as_table().unwrap().is_empty());
        assert!(
            m.get("workspace").is_some(),
            "never part of an outer workspace"
        );
        assert_eq!(m["profile"]["release"]["panic"].as_str(), Some("abort"));
        assert_eq!(m["lints"]["rust"]["unsafe_code"].as_str(), Some("deny"));
    }

    #[test]
    fn keyhelper_source_hash_changes_with_the_source_only() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("main.rs"), "fn main() {}").unwrap();
        std::fs::write(src.join("ffi.rs"), "").unwrap();
        let dev = tmp.path().join("dev");
        let files = sources(&src).unwrap();
        assert_eq!(
            files,
            vec![PathBuf::from("ffi.rs"), PathBuf::from("main.rs")]
        );
        let h1 = source_hash(&src, &files, &dev).unwrap();
        assert_eq!(h1, source_hash(&src, &files, &dev).unwrap());
        assert_eq!(h1.len(), 64);
        std::fs::write(src.join("main.rs"), "fn main() { }").unwrap();
        assert_ne!(h1, source_hash(&src, &files, &dev).unwrap());
        // Moving content between files changes the hash too.
        std::fs::write(src.join("main.rs"), "").unwrap();
        std::fs::write(src.join("ffi.rs"), "fn main() {}").unwrap();
        let h2 = source_hash(&src, &files, &dev).unwrap();
        std::fs::write(src.join("main.rs"), "fn main() {}").unwrap();
        std::fs::write(src.join("ffi.rs"), "").unwrap();
        assert_ne!(h2, source_hash(&src, &files, &dev).unwrap());
    }
}
