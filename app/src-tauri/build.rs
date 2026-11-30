//! Build script: sidecar placeholders, then `tauri_build` (ARCHITECTURE §3.2 "The app's `build.rs`
//! keeps the sidecar placeholder for debug builds", S05 §2).
//!
//! `tauri-build` refuses to compile the app when an `externalBin` is missing, so a fresh clone could
//! not run `cargo build --workspace` or `cargo test -p wintomac-app` without Node and release
//! sidecars. In **debug** builds this script writes an executable placeholder for each missing
//! sidecar (it prints what to run and exits 127). In **release** builds a missing or placeholder
//! sidecar is an error: `npm run tauri build` builds the real ones first (`beforeBuildCommand` →
//! `scripts/build-sidecars.mjs`). The canary programs and the third-party notices of
//! `bundle.resources` follow the same rule ([`bundle_contents`]): in release, the complete canary
//! set of `testapps/Makefile` and generated notices, or an error; in debug builds, empty canary
//! folders and a placeholder notices file, which a debug build never writes over real notices.
//!
//! **A placeholder never leaves `binaries/`, and the binary cargo built stays.** tauri-build also
//! copies every `externalBin` beside the app's binary, over the binary cargo built there under
//! the same name, and the core runs `wtm-dyld-exec` from beside its own binary. So a debug build
//! runs tauri-build inside `sidecar_placeholder::around`, which keeps the binary that is there
//! and puts it back, whether tauri-build succeeds or not.

mod bundle_contents;
mod sidecar_placeholder;

use sidecar_placeholder::{MARKER, Sidecar, around, beside_the_binary, is_placeholder};
use std::error::Error;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// `bundle.externalBin` in tauri.conf.json, without the `-<target triple>` suffix. The list in
/// `scripts/build-sidecars.mjs` is the same (`cargo xtask check`'s `sidecars` step): the three
/// change together. `wtm-keyhelper` is not one: only debug builds use it, from `$DEV/bin`
/// (`cargo xtask keyhelper`), and release builds use the Keychain in-process (G38).
const SIDECARS: [&str; 2] = ["wintomac-stub", "wtm-dyld-exec"];

/// The source of the canary list (`cargo xtask testapps` builds what it names).
const MAKEFILE: &str = "../../testapps/Makefile";

const BUILD_RESOURCES: &str = "run `cargo xtask testapps`, then `npm --prefix app run build:sidecars` \
     (or `npm --prefix app run tauri build -- --bundles app`)";

/// `bundle.resources` in tauri.conf.json: `Contents/Resources/testapps/bin` and `…/media`
/// ([`bundle_contents::TESTAPPS_DIRS`]). A release build needs every canary of the Makefile's
/// full build there (G25). A debug build only makes sure both folders exist (tauri-build stops on
/// a resource path that does not, and skips an empty folder): it never writes a file there, so a
/// debug build that runs while a bundle is being made (rust-analyzer, `cargo test`, `cargo xtask
/// check`) cannot put anything into it (G39).
fn testapps(release: bool) -> Result<(), Box<dyn Error>> {
    let dir = Path::new(bundle_contents::TESTAPPS);
    for sub in bundle_contents::TESTAPPS_DIRS {
        println!("cargo:rerun-if-changed={}", dir.join(sub).display());
    }
    println!("cargo:rerun-if-changed={MAKEFILE}");
    if release {
        let set = bundle_contents::canaries(&fs::read_to_string(MAKEFILE)?)?;
        let missing = bundle_contents::missing(dir, &set);
        if !missing.is_empty() {
            return Err(format!(
                "{} lacks canary programs a release ships ({}): {BUILD_RESOURCES}",
                dir.display(),
                missing.join(", ")
            )
            .into());
        }
        return Ok(());
    }
    for sub in bundle_contents::TESTAPPS_DIRS {
        fs::create_dir_all(dir.join(sub))?;
    }
    Ok(())
}

/// `bundle.resources` in tauri.conf.json: `Contents/Resources/THIRD-PARTY-NOTICES.txt` (G29). A
/// release build needs the generated file. A debug build writes a placeholder only where there is
/// no file yet, and never over one (`create_new`), so it cannot replace the generated notices
/// even when it runs at the moment `--bundle-resources` writes them.
fn notices(release: bool) -> Result<(), Box<dyn Error>> {
    let path = Path::new(bundle_contents::NOTICES);
    println!("cargo:rerun-if-changed={}", path.display());
    if release {
        if bundle_contents::notices_missing(path) {
            return Err(format!(
                "{} is missing or a placeholder: {BUILD_RESOURCES}",
                path.display()
            )
            .into());
        }
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => write!(
            f,
            "{}\n`cargo xtask release --bundle-resources` (run by scripts/build-sidecars.mjs) \
             writes the real notices for a bundle.\n",
            bundle_contents::NOTICES_PLACEHOLDER
        )?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let triple = std::env::var("TARGET")?;
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    testapps(release)?;
    notices(release)?;
    for name in SIDECARS {
        let path = format!("binaries/{name}-{triple}");
        println!("cargo:rerun-if-changed={path}");
        let p = Path::new(&path);
        let placeholder = is_placeholder(p);
        if release && (!p.exists() || placeholder) {
            return Err(format!(
                "{path} is missing or a placeholder: run `npm --prefix app run build:sidecars` \
                 (or `npm --prefix app run tauri build -- --bundles app`) first"
            )
            .into());
        }
        if !p.exists() {
            fs::create_dir_all("binaries")?;
            fs::write(
                p,
                format!(
                    "{MARKER} (app/src-tauri/build.rs)\n\
                     echo 'placeholder {name}: run npm --prefix app run build:sidecars' >&2\n\
                     exit 127\n"
                ),
            )?;
            fs::set_permissions(p, fs::Permissions::from_mode(0o755))?;
            println!(
                "cargo:warning=wrote placeholder {path}; `npm --prefix app run build:sidecars` builds the real one"
            );
        }
    }
    // A debug build: every sidecar tauri-build is about to copy beside the app's binary, where
    // cargo may have built a binary of that name. A release build's sidecars are the binaries
    // cargo built there (`build:sidecars`), so nothing is kept.
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    let sidecars: Vec<Sidecar> = match beside_the_binary(&out_dir) {
        Some(dir) if !release => SIDECARS
            .iter()
            .map(|name| Sidecar::new(name, format!("binaries/{name}-{triple}").into(), dir))
            .collect(),
        _ => Vec::new(),
    };
    // `try_build`, not `tauri_build::build()`: that one exits the process on an error, after it
    // has copied the sidecars and before anything could be put back.
    around(&sidecars, || {
        tauri_build::try_build(tauri_build::Attributes::default())
    })?;
    Ok(())
}
