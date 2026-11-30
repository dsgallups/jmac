//! `cargo xtask release [--out <dir>] | --archive-stub [--force] | --bundle-resources`: the
//! release archive (ARCHITECTURE §24 "Release artifact", MILESTONES M4.5 exit 1).
//! **Humans run it; agents never do unless the user asks** (`--bundle-resources` excepted: every
//! bundle build runs it). The steps around it (version, tag, upload) are in
//! `docs/design/release-runbook.md`.
//!
//! Owner: WP-3.8 (Export); the M4.5 pipeline (G23-G25, G28, G29, G38, G39): WP-4.5.3.
//!
//! `cargo xtask release`:
//! 1. **Preflight.** `app/src-tauri/tauri.conf.json` bundles `app` only (never a DMG: its Finder
//!    "drag to Applications" window, CLAUDE.md hard rule 7); the stub reader that ships is
//!    archived (`crates/wtm-launchspec/tests/fixtures/stubs/<ver>/reader.rs`, §15.5); every build
//!    tool is installed ([`missing_tools`]: each missing one is named with its install hint, then
//!    the command exits non-zero before anything is built, G24); mingw-w64's runtime notices
//!    (`COPYING.MinGW-w64-runtime.txt`, with gdtoa's notice, which every canary needs) are on
//!    this machine ([`release_runtime_notice`]: beside mingw-w64's `COPYING`, else the
//!    sha256-pinned single file or source tarball under `$DEV/downloads/mingw-w64-<version>/`,
//!    [`MINGW_SOURCES`]), else it refuses, naming what to fetch; `$HOME` is known.
//! 2. **Build.** `cargo xtask testapps` (the canaries, so a fresh clone can release), the stub/CLI
//!    compatibility harness (`launchspec_compat_`), `npm --prefix app ci`, then
//!    `npm --prefix app run tauri build -- --bundles app` (the `release` profile, which Tauri
//!    builds by default) with `CARGO_TARGET_DIR` set to cargo's own target directory, so a custom
//!    one is honoured end to end. That build runs `app/scripts/build-sidecars.mjs`, which builds
//!    the sidecars and runs `--bundle-resources`, and builds the app binary through
//!    `app/scripts/tauri-cargo.sh`, which adds the release path remaps (G28).
//! 3. **Package** ([`package`]): the built bundle is checked ([`check_app_identity`]: `jmac.app`
//!    is `io.github.dsgallups.jmac`, named jmac, and its main executable is `wintomac-app`, which
//!    is no CLI name, WP-4.5.10; [`check_bundle_contents`]: the
//!    licence, the generated notices, the complete canary set, no developer leftovers;
//!    [`check_rosetta_helper`]: `Contents/Helpers/jmac-rosetta.app` is there and x86_64 only,
//!    WP-4.5.2; [`check_notices_hold`]: the notices hold the runtime notices of the preflight),
//!    copied to the output directory, refused when any Mach-O file in it (the helper's program
//!    too) still holds the builder's `$HOME` ([`home_hits`], G28), signed ad hoc **inside-out**
//!    (every nested Mach-O and nested bundle, the helper among them, deepest first, each with a
//!    fixed identifier, then the app), checked with
//!    `codesign --verify --deep --strict`, packed with
//!    `ditto -c -k --norsrc --noextattr --noacl --keepParent` into `jmac-<ver>-arm64.zip`
//!    (no AppleDouble `._*` entries, G23: see [`ZIP_FLAGS`]), the zip checked again the way a
//!    user may open it (`/usr/bin/unzip`, then the strict verify), and hashed into `SHA256SUMS`
//!    (checked with `shasum -c`).
//!
//! The output (`<target dir>/release-dist/<ver>/` unless `--out`) is not uploaded anywhere: the
//! runbook's `gh release create` does that, on the user's word.
//!
//! `--archive-stub` copies `src/reader.rs` and the golden `launch.toml` files into
//! `tests/fixtures/stubs/<workspace version>/` (refusing to replace an archive with different
//! content unless `--force`, which is only right before that version first ships).
//!
//! `--bundle-resources` ([`bundle_resources`]) fills `app/src-tauri/resources` for a bundle build:
//! it clears `resources/testapps` and copies the complete canary set of `testapps/Makefile` into
//! it (stopping, with the command to run, when `testapps/bin` lacks one, G25), only the clips and
//! their licence from `testapps/media` (G39), and writes `resources/THIRD-PARTY-NOTICES.txt`
//! ([`render_notices`], G29): the Rust crates compiled into the shipped binaries and the npm
//! packages of the app's window, each with its licence expression and repository, and the licence
//! and notice texts they ship, or, for a package that ships none, the standard text of the licence
//! it declares ([`supply_standard_texts`]); then the compilers' runtime libraries in the shipped
//! programs: the Rust standard library ([`rust_std`]) and mingw-w64's runtime, winpthreads and
//! libgcc in the canaries ([`mingw_entries`]). Every text comes from a file on the build machine
//! (the cargo registry, `app/node_modules`, the Rust toolchain, the mingw-w64 install, and the
//! pinned copy of mingw-w64's runtime notices under `$DEV/downloads`). Without the
//! runtime notices it still writes the notices, for dev bundles, and says so in them
//! ([`MISSING_RUNTIME_NOTICE`]); only `cargo xtask release` refuses.
//!
//! Output (stdout, `key=value`): `app` (the signed copy), `release=<zip>`, `sha256`, `sums`,
//! `version`, `size_bytes`;
//! or `archived=<dir>`, `reader_sha256`;
//! or `testapps=<n>`, `notices=<file>`, `rust_crates=<n>`, `npm_packages=<n>`, `licence_texts=<n>`.

#[path = "../../app/src-tauri/bundle_contents.rs"]
mod bundle_contents;

use crate::util;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// `--out <dir>` (default `<target dir>/release-dist/<version>`), `--archive-stub [--force]`,
    /// or `--bundle-resources`
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "ARGS"
    )]
    pub args: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Opts {
    out: Option<PathBuf>,
    archive_stub: bool,
    force: bool,
    bundle_resources: bool,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => {
                let v = it.next().context("--out needs a directory")?;
                o.out = Some(PathBuf::from(v));
            }
            "--archive-stub" => o.archive_stub = true,
            "--force" => o.force = true,
            "--bundle-resources" => o.bundle_resources = true,
            other => {
                bail!(
                    "unknown argument {other:?} (expected --out <dir>, --archive-stub, --force, --bundle-resources)"
                )
            }
        }
    }
    if o.force && !o.archive_stub {
        bail!("--force only applies to --archive-stub");
    }
    if o.archive_stub && o.out.is_some() {
        bail!("--archive-stub takes no --out");
    }
    if o.bundle_resources && (o.archive_stub || o.out.is_some()) {
        bail!("--bundle-resources takes no other argument");
    }
    Ok(o)
}

/// The app's bundle id (`identifier` in `tauri.conf.json`, WP-4.5.10), and the prefix of every
/// nested code identifier.
const ID_PREFIX: &str = "io.github.dsgallups.jmac";
/// The app's name (`productName`): the bundle is `<APP_NAME>.app`.
const APP_NAME: &str = "jmac";
/// The bundle's main executable (`wintomac_cli::APP_EXE`): the cargo binary's name, which the
/// multi-call binary never takes for the CLI.
const APP_EXE: &str = "wintomac-app";
/// The names under which that binary is the CLI (`wintomac_cli::CLI_NAMES`).
const CLI_NAMES: [&str; 3] = ["jmac", "wintomac", "wintomac-cli"];

const BUILD_DEADLINE: Duration = Duration::from_secs(60 * 60);
const TEST_DEADLINE: Duration = Duration::from_secs(20 * 60);
const TOOL_DEADLINE: Duration = Duration::from_secs(10 * 60);
/// A version query (`node --version`, `brew --prefix …`) answers in well under a second.
const PROBE_DEADLINE: Duration = Duration::from_secs(60);

/// The app's source directory, relative to the repository.
const SRC_TAURI: &str = "app/src-tauri";

pub fn run(args: Args) -> Result<ExitCode> {
    let o = parse(&args.args)?;
    let root = util::repo_root();
    let version = workspace_version(&root)?;
    if o.archive_stub {
        let (dir, sha) = archive_stub(&root, &version, o.force)?;
        println!("archived={}", dir.display());
        println!("reader_sha256={sha}");
        eprintln!(
            "release: register {} in crates/wtm-launchspec/tests/launchspec_compat.rs (one #[path] module, one ARCHIVED row)",
            dir.display()
        );
        return Ok(ExitCode::SUCCESS);
    }
    if o.bundle_resources {
        let r = bundle_resources(&root, &version)?;
        println!("testapps={}", r.testapps);
        println!("notices={}", r.notices.display());
        println!("rust_crates={}", r.rust_crates);
        println!("npm_packages={}", r.npm_packages);
        println!("licence_texts={}", r.licence_texts);
        return Ok(ExitCode::SUCCESS);
    }
    check_bundle_targets(&std::fs::read_to_string(
        root.join(SRC_TAURI).join("tauri.conf.json"),
    )?)?;
    check_stub_archived(&root)?;
    let missing = missing_tools(&SystemProbe);
    if !missing.is_empty() {
        for m in &missing {
            eprintln!("release: missing {}: {}", m.tool, m.hint);
        }
        bail!(
            "{} build tool(s) missing (listed above); install them, then run `cargo xtask release` again",
            missing.len()
        );
    }
    let runtime_notice = release_runtime_notice()?;
    let home = home_needles()?;
    let target = target_dir()?;
    let canaries = canary_set(&root)?;
    let xtask = std::env::current_exe().context("the path of this xtask binary")?;
    step(
        "canary programs (cargo xtask testapps)",
        Command::new(xtask).arg("testapps").current_dir(&root),
        BUILD_DEADLINE,
    )?;
    step(
        "stub/CLI compatibility harness",
        util::cargo().args([
            "nextest",
            "run",
            "-p",
            "wtm-launchspec",
            "-E",
            "test(launchspec_compat_)",
        ]),
        TEST_DEADLINE,
    )?;
    step(
        "npm ci",
        Command::new("npm")
            .args(["--prefix", "app", "ci"])
            .current_dir(&root),
        BUILD_DEADLINE,
    )?;
    step(
        "tauri build (app bundle, release profile)",
        Command::new("npm")
            .args([
                "--prefix",
                "app",
                "run",
                "tauri",
                "build",
                "--",
                "--bundles",
                "app",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .current_dir(&root),
        BUILD_DEADLINE,
    )?;
    let built = target.join(format!("release/bundle/macos/{APP_NAME}.app"));
    if !built.is_dir() {
        bail!("{} was not built", built.display());
    }
    check_app_identity(&built)?;
    check_bundle_contents(&built, &std::fs::read(root.join("LICENSE"))?, &canaries)?;
    check_rosetta_helper(&built)?;
    check_notices_hold(&built, &runtime_notice)?;
    let out = o
        .out
        .unwrap_or_else(|| target.join("release-dist").join(&version));
    let p = package(&built, &out, &version, &home)?;
    println!("app={}", p.app.display());
    println!("release={}", p.zip.display());
    println!("sha256={}", p.sha256);
    println!("sums={}", p.sums.display());
    println!("version={version}");
    println!("size_bytes={}", p.size);
    Ok(ExitCode::SUCCESS)
}

fn step(what: &str, cmd: &mut Command, deadline: Duration) -> Result<()> {
    eprintln!("release: {what}: {}", util::describe(cmd));
    let status = util::run_inherit(cmd, deadline)?;
    if !status.success() {
        bail!("{what} failed ({status})");
    }
    Ok(())
}

/// `[workspace.package] version`.
fn workspace_version(root: &Path) -> Result<String> {
    let text = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let doc: toml::Table = toml::from_str(&text)?;
    doc.get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("version"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .context("Cargo.toml has no [workspace.package] version")
}

/// cargo's target directory (`CARGO_TARGET_DIR`, `build.target-dir`, or `<repo>/target`), from
/// `cargo metadata`, which resolves all three the way the build will.
fn target_dir() -> Result<PathBuf> {
    let c = util::run_capture(
        util::cargo().args(["metadata", "--format-version", "1", "--no-deps"]),
        TOOL_DEADLINE,
    )?;
    if !c.status.success() {
        bail!("cargo metadata failed: {}", c.stderr.trim());
    }
    target_dir_of(&c.stdout)
}

fn target_dir_of(metadata: &str) -> Result<PathBuf> {
    let v: Value = serde_json::from_str(metadata).context("cargo metadata output")?;
    v["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .context("cargo metadata has no target_directory")
}

/// The Tauri config bundles `app` only (no `dmg`, no `all`).
fn check_bundle_targets(conf: &str) -> Result<()> {
    let v: Value = serde_json::from_str(conf).context("tauri.conf.json")?;
    let list: Vec<&str> = match &v["bundle"]["targets"] {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(|t| t.as_str()).collect(),
        _ => bail!("tauri.conf.json: bundle.targets must list \"app\""),
    };
    if list != ["app"] {
        bail!(
            "tauri.conf.json: bundle.targets is {list:?}; a release bundles [\"app\"] only (never a DMG)"
        );
    }
    Ok(())
}

fn launchspec(root: &Path) -> PathBuf {
    root.join("crates/wtm-launchspec")
}

/// The shipping `src/reader.rs` equals an archived `tests/fixtures/stubs/<ver>/reader.rs`.
fn check_stub_archived(root: &Path) -> Result<PathBuf> {
    let ls = launchspec(root);
    let current = std::fs::read(ls.join("src/reader.rs")).context("src/reader.rs")?;
    let stubs = ls.join("tests/fixtures/stubs");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&stubs)
        .with_context(|| stubs.display().to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs {
        if std::fs::read(d.join("reader.rs")).ok().as_deref() == Some(&current[..]) {
            return Ok(d);
        }
    }
    bail!(
        "the stub reader that would ship (crates/wtm-launchspec/src/reader.rs) is not archived: run `cargo xtask release --archive-stub` and register it in tests/launchspec_compat.rs"
    )
}

/// Copies the reader and the golden `launch.toml` files into `stubs/<version>/`.
fn archive_stub(root: &Path, version: &str, force: bool) -> Result<(PathBuf, String)> {
    let ls = launchspec(root);
    let dir = ls.join("tests/fixtures/stubs").join(version);
    let files = [
        (ls.join("src/reader.rs"), "reader.rs"),
        (
            ls.join("tests/fixtures/current/launch-linked.toml"),
            "launch-linked.toml",
        ),
        (
            ls.join("tests/fixtures/current/launch-frozen.toml"),
            "launch-frozen.toml",
        ),
    ];
    if dir.exists() {
        let same = files.iter().all(|(src, name)| {
            std::fs::read(src)
                .ok()
                .is_some_and(|a| std::fs::read(dir.join(name)).ok() == Some(a))
        });
        if same {
            return Ok((dir.clone(), sha256(&dir.join("reader.rs"))?));
        }
        if !force {
            bail!(
                "{} already holds a different stub; a shipped archive never changes (use --force only before {version} first ships)",
                dir.display()
            );
        }
    }
    std::fs::create_dir_all(&dir)?;
    for (src, name) in &files {
        std::fs::copy(src, dir.join(name)).with_context(|| src.display().to_string())?;
    }
    Ok((dir.clone(), sha256(&dir.join("reader.rs"))?))
}

// ---------------------------------------------------------------------------------------------
// Tool preflight (G24)

/// A build tool that is not installed, and how to install it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Missing {
    pub(crate) tool: String,
    pub(crate) hint: String,
}

/// What the preflight asks of the machine (a fake in the tests).
pub(crate) trait Probe {
    /// Whether `prog` is an executable file on `PATH`.
    fn on_path(&self, prog: &str) -> bool;
    fn is_file(&self, path: &Path) -> bool;
    fn env(&self, key: &str) -> Option<String>;
    /// Whether the Xcode Command Line Tools are installed (`xcode-select -p`).
    fn command_line_tools(&self) -> bool;
    /// `node --version`.
    fn node_version(&self) -> Option<String>;
    /// Whether `cargo nextest --version` runs.
    fn nextest(&self) -> bool;
    /// `brew --prefix <formula>`.
    fn brew_prefix(&self, formula: &str) -> Option<PathBuf>;
}

/// The mingw-w64 programs `testapps/Makefile` runs (`CC64`, `CC32`, `OBJDUMP`, `WINDRES64/32`).
const MINGW: [&str; 5] = [
    "x86_64-w64-mingw32-gcc",
    "i686-w64-mingw32-gcc",
    "x86_64-w64-mingw32-objdump",
    "x86_64-w64-mingw32-windres",
    "i686-w64-mingw32-windres",
];

/// The macOS tools packaging runs (all part of macOS; `lipo` checks the Rosetta helper's
/// architecture, [`check_rosetta_helper`]).
const SYSTEM_TOOLS: [&str; 7] = [
    "/usr/bin/ditto",
    "/usr/bin/codesign",
    "/usr/bin/shasum",
    "/usr/bin/plutil",
    "/usr/bin/unzip",
    "/usr/bin/zipinfo",
    "/usr/bin/lipo",
];

/// `app/package.json`'s `engines.node`.
const NODE_MAJOR: u32 = 22;

const NODE_HINT: &str = "install Node.js 22 or later (`brew install node`, or https://nodejs.org)";

/// Every build tool a release needs that is not installed, each with its install hint.
pub(crate) fn missing_tools(p: &dyn Probe) -> Vec<Missing> {
    let mut out = Vec::new();
    let mut miss = |tool: &str, hint: &str| {
        out.push(Missing {
            tool: tool.to_owned(),
            hint: hint.to_owned(),
        })
    };
    if !p.command_line_tools() {
        miss(
            "the Xcode Command Line Tools (make, clang, the linker)",
            "`xcode-select --install`",
        );
    }
    for t in MINGW {
        if !p.on_path(t) {
            miss(t, "`brew install mingw-w64`");
        }
    }
    let vulkan = match p.env("VULKAN_INC").filter(|v| !v.is_empty()) {
        Some(inc) => Some(PathBuf::from(inc)),
        None => p.brew_prefix("vulkan-headers").map(|d| d.join("include")),
    };
    if !vulkan.is_some_and(|inc| p.is_file(&inc.join("vulkan/vulkan.h"))) {
        miss(
            "the Vulkan headers (vulkan/vulkan.h, for vktri.exe and vktri32.exe)",
            "`brew install vulkan-headers`",
        );
    }
    if !p.on_path("mcs") {
        miss(
            "mcs (Mono's C# compiler, for nethello.exe)",
            "`brew install mono`",
        );
    }
    if !p.on_path("perl") {
        miss(
            "perl (testapps/check-fakesetup.pl)",
            "perl ships with macOS at /usr/bin/perl",
        );
    }
    if !p.nextest() {
        miss(
            "cargo-nextest",
            "`cargo install --locked cargo-nextest` (or `brew install cargo-nextest`)",
        );
    }
    match p.node_version().as_deref().and_then(node_major) {
        Some(m) if m >= NODE_MAJOR => {}
        Some(m) => miss(
            &format!("Node.js {NODE_MAJOR} or later (found {m})"),
            NODE_HINT,
        ),
        None => miss("node (Node.js 22 or later)", NODE_HINT),
    }
    if !p.on_path("npm") {
        miss("npm (comes with Node.js)", NODE_HINT);
    }
    for t in SYSTEM_TOOLS {
        if !p.is_file(Path::new(t)) {
            miss(t, "part of macOS; this Mac's copy is missing");
        }
    }
    if out.iter().any(|m| m.hint.contains("brew ")) && !p.on_path("brew") {
        out.push(Missing {
            tool: "Homebrew (for the `brew install` hints above)".into(),
            hint: "see https://brew.sh".into(),
        });
    }
    out
}

/// `v24.15.0` → 24.
fn node_major(version: &str) -> Option<u32> {
    version
        .trim()
        .strip_prefix('v')?
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// The real machine.
struct SystemProbe;

impl SystemProbe {
    /// `cmd`'s stdout when it exits 0 within [`PROBE_DEADLINE`].
    fn stdout(cmd: &mut Command) -> Option<String> {
        let c = util::run_capture(cmd, PROBE_DEADLINE).ok()?;
        c.status.success().then_some(c.stdout)
    }
}

impl Probe for SystemProbe {
    fn on_path(&self, prog: &str) -> bool {
        which(prog).is_some()
    }
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }
    fn env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
    fn command_line_tools(&self) -> bool {
        Path::new("/usr/bin/xcode-select").is_file()
            && Self::stdout(Command::new("/usr/bin/xcode-select").arg("-p")).is_some()
    }
    fn node_version(&self) -> Option<String> {
        which("node")?;
        Self::stdout(Command::new("node").arg("--version"))
    }
    fn nextest(&self) -> bool {
        Self::stdout(util::cargo().args(["nextest", "--version"])).is_some()
    }
    fn brew_prefix(&self, formula: &str) -> Option<PathBuf> {
        which("brew")?;
        let out = Self::stdout(Command::new("brew").args(["--prefix", formula]))?;
        let p = out.trim();
        (!p.is_empty()).then(|| PathBuf::from(p))
    }
}

fn which(prog: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(prog))
            .find(|p| p.is_file())
    })
}

// ---------------------------------------------------------------------------------------------
// Bundle contents (G25, G29, G38, G39)

/// The canary set of the repository's `testapps/Makefile`.
fn canary_set(root: &Path) -> Result<bundle_contents::Canaries> {
    let mk = root.join("testapps/Makefile");
    let text = std::fs::read_to_string(&mk).with_context(|| mk.display().to_string())?;
    bundle_contents::canaries(&text).map_err(anyhow::Error::msg)
}

/// What [`bundle_resources`] did.
#[derive(Debug)]
pub(crate) struct BundleResources {
    pub(crate) testapps: usize,
    pub(crate) notices: PathBuf,
    pub(crate) rust_crates: usize,
    pub(crate) npm_packages: usize,
    pub(crate) licence_texts: usize,
}

/// Fills `app/src-tauri/resources` for a bundle build: the canaries and the notices.
fn bundle_resources(root: &Path, version: &str) -> Result<BundleResources> {
    let set = canary_set(root)?;
    let shipped = root.join(SRC_TAURI).join(bundle_contents::TESTAPPS);
    let testapps = copy_canaries(&root.join("testapps"), &shipped, &set)?;
    let meta = cargo_metadata()?;
    let conf: Value = serde_json::from_str(&std::fs::read_to_string(
        root.join(SRC_TAURI).join("tauri.conf.json"),
    )?)
    .context("tauri.conf.json")?;
    let roots = shipped_packages(&conf);
    let mut rust = rust_crates(&meta, &roots)?;
    let app = root.join("app");
    let lock: Value = serde_json::from_str(
        &std::fs::read_to_string(app.join("package-lock.json")).context("app/package-lock.json")?,
    )
    .context("app/package-lock.json")?;
    let mut npm = npm_packages(&app, &lock)?;
    let (sysroot, rustc) = rust_toolchain(root)?;
    let licences = sysroot.join(RUST_LICENCES);
    supply_standard_texts(&mut rust, &mut npm, &licences)?;
    let mut runtimes = vec![rust_std(&licences, &rustc)?];
    let mingw = mingw_toolchain()?;
    if mingw.runtime.is_none() {
        eprintln!(
            "release: warning: {}. These notices say so; this bundle is not a release",
            missing_runtime_notice(&mingw, mingw_downloads().as_deref(), &MINGW_SOURCES)
        );
    }
    runtimes.extend(mingw_entries(&mingw, &licences)?);
    let (text, licence_texts) = render_notices(version, &roots, &rust, &npm, &runtimes);
    let notices = root.join(SRC_TAURI).join(bundle_contents::NOTICES);
    if let Some(dir) = notices.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&notices, text)?;
    Ok(BundleResources {
        testapps,
        notices,
        rust_crates: rust.len(),
        npm_packages: npm.len(),
        licence_texts,
    })
}

/// Clears `shipped` and copies `set` into it from `testapps` (`bin/*.exe` and `media/*`).
/// Nothing else is copied: no stale program, no `mkclip.sh`, no note. Returns the file count.
fn copy_canaries(
    testapps: &Path,
    shipped: &Path,
    set: &bundle_contents::Canaries,
) -> Result<usize> {
    let missing = bundle_contents::missing(testapps, set);
    if !missing.is_empty() {
        bail!(
            "{} lacks canary programs a release ships: {}. Run `cargo xtask testapps` (it needs \
             `brew install mingw-w64 vulkan-headers mono`): a bundle without the Vulkan canary \
             would disable winevulkan and MoltenVK for every user",
            testapps.display(),
            missing.join(", ")
        );
    }
    if shipped.exists() {
        std::fs::remove_dir_all(shipped).with_context(|| shipped.display().to_string())?;
    }
    let mut n = 0;
    for (dir, files) in bundle_contents::TESTAPPS_DIRS
        .iter()
        .zip([&set.exes, &set.media])
    {
        std::fs::create_dir_all(shipped.join(dir))?;
        for f in files {
            let from = testapps.join(dir).join(f);
            std::fs::copy(&from, shipped.join(dir).join(f))
                .with_context(|| from.display().to_string())?;
            n += 1;
        }
    }
    Ok(n)
}

/// One `Info.plist` value of `bundle` (`plutil -extract <key> raw`), `None` when it has none.
fn plist_value(bundle: &Path, key: &str) -> Result<Option<String>> {
    let c = util::run_capture(
        Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(bundle.join("Contents/Info.plist")),
        TOOL_DEADLINE,
    )?;
    Ok(c.status.success().then(|| c.stdout.trim().to_owned()))
}

/// The built bundle is jmac (WP-4.5.10): `CFBundleIdentifier` is [`ID_PREFIX`], `CFBundleName`
/// and `CFBundleDisplayName` (when set) are [`APP_NAME`], and `CFBundleExecutable` is [`APP_EXE`],
/// which is none of [`CLI_NAMES`], so opening the app never starts the CLI.
pub(crate) fn check_app_identity(app: &Path) -> Result<()> {
    let mut problems = Vec::new();
    let id = plist_value(app, "CFBundleIdentifier")?;
    if id.as_deref() != Some(ID_PREFIX) {
        problems.push(format!("CFBundleIdentifier is {id:?}, not {ID_PREFIX}"));
    }
    let name = plist_value(app, "CFBundleName")?;
    if name.as_deref() != Some(APP_NAME) {
        problems.push(format!("CFBundleName is {name:?}, not {APP_NAME}"));
    }
    if let Some(shown) = plist_value(app, "CFBundleDisplayName")?
        && shown != APP_NAME
    {
        problems.push(format!("CFBundleDisplayName is {shown:?}, not {APP_NAME}"));
    }
    match plist_value(app, "CFBundleExecutable")? {
        Some(exe) if CLI_NAMES.contains(&exe.as_str()) => problems.push(format!(
            "CFBundleExecutable is {exe:?}, a name under which the app's binary is the CLI"
        )),
        Some(exe) if exe == APP_EXE => {}
        other => problems.push(format!("CFBundleExecutable is {other:?}, not {APP_EXE}")),
    }
    if !problems.is_empty() {
        bail!(
            "{} is not jmac's bundle: {}",
            app.display(),
            problems.join("; ")
        );
    }
    Ok(())
}

/// The built bundle holds what a release ships and nothing a developer left: the licence
/// (`Contents/Resources/LICENSE`, equal to the repository's), generated notices, the complete
/// canary set, no `wtm-keyhelper` (G38), no `testapps/README.txt` and no `media/mkclip.sh` (G39).
pub(crate) fn check_bundle_contents(
    app: &Path,
    licence: &[u8],
    set: &bundle_contents::Canaries,
) -> Result<()> {
    let res = app.join("Contents/Resources");
    let mut problems = Vec::new();
    if std::fs::read(res.join("LICENSE")).ok().as_deref() != Some(licence) {
        problems.push(
            "Contents/Resources/LICENSE is missing or is not the repository's LICENSE".into(),
        );
    }
    if bundle_contents::notices_missing(&res.join("THIRD-PARTY-NOTICES.txt")) {
        problems.push(
            "Contents/Resources/THIRD-PARTY-NOTICES.txt is missing or a placeholder".to_owned(),
        );
    }
    let missing = bundle_contents::missing(&res.join("testapps"), set);
    if !missing.is_empty() {
        problems.push(format!(
            "Contents/Resources/testapps lacks {}",
            missing.join(", ")
        ));
    }
    for leftover in [
        "Contents/MacOS/wtm-keyhelper",
        "Contents/Resources/testapps/README.txt",
        "Contents/Resources/testapps/media/mkclip.sh",
    ] {
        if app.join(leftover).exists() {
            problems.push(format!("{leftover} is a developer file and must not ship"));
        }
    }
    if !problems.is_empty() {
        bail!(
            "{} is not a release bundle: {}",
            app.display(),
            problems.join("; ")
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Build-machine paths (G28)

/// The byte strings no shipped Mach-O file may hold: `$HOME` and its real path.
fn home_needles() -> Result<Vec<Vec<u8>>> {
    use std::os::unix::ffi::OsStrExt as _;
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let home = PathBuf::from(home);
    let trimmed = home.as_os_str().as_bytes();
    let trimmed = trimmed.strip_suffix(b"/").unwrap_or(trimmed);
    if !home.is_absolute() || trimmed.is_empty() {
        bail!(
            "HOME is not an absolute path below /, so the shipped binaries cannot be checked for it"
        );
    }
    let mut out = vec![trimmed.to_vec()];
    if let Ok(real) = std::fs::canonicalize(&home) {
        let r = real.as_os_str().as_bytes().to_vec();
        if !out.contains(&r) {
            out.push(r);
        }
    }
    Ok(out)
}

/// Every Mach-O file under `app` that holds one of `needles`, with its number of hits.
pub(crate) fn home_hits(app: &Path, needles: &[Vec<u8>]) -> Result<Vec<(PathBuf, usize)>> {
    let mut hits = Vec::new();
    let mut stack = vec![app.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).with_context(|| dir.display().to_string())? {
            let e = e?;
            let p = e.path();
            let ty = e.file_type()?;
            if ty.is_dir() {
                stack.push(p);
            } else if ty.is_file() && is_macho(&p) {
                let bytes = std::fs::read(&p).with_context(|| p.display().to_string())?;
                let n: usize = needles.iter().map(|n| count(&bytes, n)).sum();
                if n > 0 {
                    hits.push((p, n));
                }
            }
        }
    }
    hits.sort();
    Ok(hits)
}

/// Non-overlapping occurrences of `needle` in `hay`.
fn count(hay: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || hay.len() < needle.len() {
        return 0;
    }
    let (mut i, mut n) = (0, 0);
    while i + needle.len() <= hay.len() {
        if hay[i] == needle[0] && &hay[i..i + needle.len()] == needle {
            n += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    n
}

// ---------------------------------------------------------------------------------------------
// Packaging

/// What [`package`] produced.
#[derive(Debug)]
pub(crate) struct Package {
    pub(crate) app: PathBuf,
    pub(crate) zip: PathBuf,
    pub(crate) sums: PathBuf,
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

/// The release file name.
pub(crate) fn zip_name(version: &str) -> String {
    format!("{APP_NAME}-{version}-arm64.zip")
}

/// How the release zip is made (after `-c -k`, before `--keepParent`). Without these flags ditto
/// stores every extended attribute as an AppleDouble `._<name>` entry beside its file (51 of them
/// in the M4 bundle, all `com.apple.provenance`). Archive Utility and `ditto -x` fold those back
/// into attributes, but `/usr/bin/unzip` and other archivers extract them as files inside the
/// bundle, which breaks its seal ("a sealed resource is missing or invalid"). `--sequesterRsrc`
/// would move them into a top-level `__MACOSX/` folder instead, which unzip leaves beside the
/// app. Dropping them is better: the signature needs none of them (nested code carries embedded
/// signatures and `_CodeSignature/CodeResources` seals the rest; only a signed non-Mach-O file
/// keeps its signature in attributes, and the bundle signs none), the zip carries no per-machine
/// provenance data, and every extraction gives the same clean bundle. Quarantine is not ours to
/// add: a browser puts it on the downloaded zip and Archive Utility carries it to the app.
pub(crate) const ZIP_FLAGS: [&str; 3] = ["--norsrc", "--noextattr", "--noacl"];

/// Stages `app` in `out`, refuses it when a Mach-O file holds one of `home` (the builder's home
/// folder), signs it inside-out, verifies it strictly, zips it, checks the zip as `/usr/bin/unzip`
/// extracts it, and writes `SHA256SUMS`.
pub(crate) fn package(app: &Path, out: &Path, version: &str, home: &[Vec<u8>]) -> Result<Package> {
    let name = app.file_name().context("the app path has no name")?;
    std::fs::create_dir_all(out)?;
    let staged = out.join(name);
    if staged.exists() {
        std::fs::remove_dir_all(&staged)?;
    }
    tool("/usr/bin/ditto", &[app.as_os_str(), staged.as_os_str()])?;
    let hits = home_hits(&staged, home)?;
    if !hits.is_empty() {
        let list: Vec<String> = hits
            .iter()
            .map(|(p, n)| {
                let rel = p.strip_prefix(&staged).unwrap_or(p);
                format!("{} ({n})", rel.display())
            })
            .collect();
        bail!(
            "Mach-O files in the bundle hold the builder's home folder ($HOME), which names the \
             account: {}. Build the bundle with `npm --prefix app run tauri build -- --bundles app` \
             or `cargo xtask release`, whose release builds remap those paths \
             (app/scripts/release-env.mjs), not with a plain `cargo build --release`",
            list.join(", ")
        );
    }
    let sign: [&OsStr; 4] = [
        "--force".as_ref(),
        "--sign".as_ref(),
        "-".as_ref(),
        "--timestamp=none".as_ref(),
    ];
    for (path, id) in signing_order(&staged)? {
        let mut args: Vec<&OsStr> = sign.to_vec();
        if let Some(id) = &id {
            args.push("--identifier".as_ref());
            args.push(id.as_ref());
        }
        args.push(path.as_os_str());
        tool("/usr/bin/codesign", &args)?;
    }
    let mut args: Vec<&OsStr> = sign.to_vec();
    args.push(staged.as_os_str());
    tool("/usr/bin/codesign", &args)?;
    verify_strict(&staged)?;
    let zip = out.join(zip_name(version));
    if zip.exists() {
        std::fs::remove_file(&zip)?;
    }
    let mut args: Vec<&OsStr> = vec!["-c".as_ref(), "-k".as_ref()];
    args.extend(ZIP_FLAGS.iter().map(|f| OsStr::new(*f)));
    args.extend([
        OsStr::new("--keepParent"),
        staged.as_os_str(),
        zip.as_os_str(),
    ]);
    tool("/usr/bin/ditto", &args)?;
    check_zip(&zip, out, &name.to_string_lossy())?;
    let sha = sha256(&zip)?;
    let sums = out.join("SHA256SUMS");
    std::fs::write(&sums, format!("{sha}  {}\n", zip_name(version)))?;
    let check = util::run_capture(
        Command::new("/usr/bin/shasum")
            .args(["-a", "256", "-c", "SHA256SUMS"])
            .current_dir(out),
        TOOL_DEADLINE,
    )?;
    if !check.status.success() {
        bail!(
            "shasum -c SHA256SUMS failed: {}{}",
            check.stdout,
            check.stderr
        );
    }
    Ok(Package {
        app: staged,
        size: std::fs::metadata(&zip)?.len(),
        zip,
        sums,
        sha256: sha,
    })
}

fn verify_strict(app: &Path) -> Result<()> {
    tool(
        "/usr/bin/codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            "--verbose=2".as_ref(),
            app.as_os_str(),
        ],
    )
}

/// The entry names of `zip` (`zipinfo -1`).
pub(crate) fn zip_entries(zip: &Path) -> Result<Vec<String>> {
    let c = util::run_capture(
        Command::new("/usr/bin/zipinfo").arg("-1").arg(zip),
        TOOL_DEADLINE,
    )?;
    if !c.status.success() {
        bail!("zipinfo -1 {}: {}", zip.display(), c.stderr.trim());
    }
    Ok(c.stdout.lines().map(str::to_owned).collect())
}

/// Entries that are AppleDouble files (`._<name>`) or the `__MACOSX/` folder.
pub(crate) fn appledouble_entries(entries: &[String]) -> Vec<&str> {
    entries
        .iter()
        .map(String::as_str)
        .filter(|e| e.split('/').any(|c| c.starts_with("._") || c == "__MACOSX"))
        .collect()
}

/// The zip has no AppleDouble entry, and the app `/usr/bin/unzip` extracts from it passes
/// `codesign --verify --deep --strict` (G23). Extracts into a scratch folder in `out`.
fn check_zip(zip: &Path, out: &Path, app_name: &str) -> Result<()> {
    let entries = zip_entries(zip)?;
    let bad = appledouble_entries(&entries);
    if !bad.is_empty() {
        bail!(
            "{} holds {} AppleDouble entries (first: {}); unzip would put them inside the bundle",
            zip.display(),
            bad.len(),
            bad[0]
        );
    }
    let scratch = out.join(".unzip-check");
    if scratch.exists() {
        std::fs::remove_dir_all(&scratch)?;
    }
    std::fs::create_dir_all(&scratch)?;
    let result = tool(
        "/usr/bin/unzip",
        &[
            "-q".as_ref(),
            zip.as_os_str(),
            "-d".as_ref(),
            scratch.as_os_str(),
        ],
    )
    .and_then(|()| verify_strict(&scratch.join(app_name)))
    .context("the app /usr/bin/unzip extracts from the zip does not verify");
    std::fs::remove_dir_all(&scratch)?;
    result
}

fn tool(program: &str, args: &[&OsStr]) -> Result<()> {
    let c = util::run_capture(Command::new(program).args(args), TOOL_DEADLINE)?;
    if !c.status.success() {
        let shown: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        bail!(
            "{program} {} failed ({}): {}{}",
            shown.join(" "),
            c.status,
            c.stdout,
            c.stderr
        );
    }
    Ok(())
}

/// `shasum -a 256 <file>` (hex).
fn sha256(file: &Path) -> Result<String> {
    let c = util::run_capture(
        Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(file),
        TOOL_DEADLINE,
    )?;
    if !c.status.success() {
        bail!("shasum {}: {}", file.display(), c.stderr);
    }
    let hex = c.stdout.split_whitespace().next().unwrap_or("").to_owned();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(
            "shasum {}: unexpected output {:?}",
            file.display(),
            c.stdout
        );
    }
    Ok(hex)
}

/// Whether `path` starts like a Mach-O file (thin or fat; a Java class file is not fat).
fn is_macho(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 8];
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    if f.read_exact(&mut head).is_err() {
        return false;
    }
    let magic = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    match magic {
        0xfeed_face | 0xfeed_facf | 0xcefa_edfe | 0xcffa_edfe => true,
        // FAT_MAGIC / FAT_MAGIC_64: the next word is the arch count (a class file's is ≥ 45).
        0xcafe_babe | 0xcafe_babf => u32::from_be_bytes([head[4], head[5], head[6], head[7]]) < 45,
        _ => false,
    }
}

const NESTED_BUNDLES: [&str; 5] = ["app", "framework", "bundle", "xpc", "appex"];

/// `CFBundleExecutable` of a bundle (read with `plutil`, which handles binary plists too).
fn main_executable(bundle: &Path) -> Result<Option<String>> {
    let plist = bundle.join("Contents/Info.plist");
    if !plist.is_file() {
        return Ok(None);
    }
    let c = util::run_capture(
        Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleExecutable", "raw", "-o", "-"])
            .arg(&plist),
        TOOL_DEADLINE,
    )?;
    Ok(c.status.success().then(|| c.stdout.trim().to_owned()))
}

/// The Rosetta helper every release carries (WP-4.5.2, G5; `wtm_diag::rosetta::HELPER_APP`, built
/// by `app/scripts/build-rosetta-helper.mjs`). [`signing_order`] signs it, a nested bundle, before
/// the app with its own `CFBundleIdentifier`.
const ROSETTA_HELPER: &str = "Contents/Helpers/jmac-rosetta.app";

/// The built app carries the Rosetta helper, and its program is x86_64 only (`lipo -archs`), or
/// macOS would never offer Rosetta for it.
fn check_rosetta_helper(app: &Path) -> Result<()> {
    let helper = app.join(ROSETTA_HELPER);
    let exe = helper.join("Contents/MacOS/jmac-rosetta");
    if !exe.is_file() {
        bail!(
            "{} is missing: `npm --prefix app run build:sidecars` builds it",
            exe.display()
        );
    }
    let c = util::run_capture(
        Command::new("/usr/bin/lipo").arg("-archs").arg(&exe),
        TOOL_DEADLINE,
    )?;
    if !c.status.success() || c.stdout.trim() != "x86_64" {
        bail!(
            "{} must be x86_64 only, not {:?}",
            exe.display(),
            c.stdout.trim()
        );
    }
    Ok(())
}

/// The identifier a nested Mach-O file is signed with.
fn identifier(file: &Path) -> String {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{ID_PREFIX}.{name}")
}

/// What to sign before the app itself, deepest first: every Mach-O file with a fixed identifier
/// (except the main executables of the app and of nested bundles, which their bundle's
/// signature covers), and every nested bundle (`None`: its `CFBundleIdentifier` is used).
pub(crate) fn signing_order(app: &Path) -> Result<Vec<(PathBuf, Option<String>)>> {
    let mut items: Vec<(usize, PathBuf, Option<String>)> = Vec::new();
    let mut mains: Vec<PathBuf> = Vec::new();
    if let Some(m) = main_executable(app)? {
        mains.push(app.join("Contents/MacOS").join(m));
    }
    let mut stack = vec![app.join("Contents")];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).with_context(|| dir.display().to_string())? {
            let e = e?;
            let p = e.path();
            let ty = e.file_type()?;
            if ty.is_symlink() {
                continue;
            }
            let depth = p.components().count();
            if ty.is_dir() {
                let nested = p
                    .extension()
                    .is_some_and(|x| NESTED_BUNDLES.iter().any(|b| x == *b));
                if nested {
                    if let Some(m) = main_executable(&p)? {
                        mains.push(p.join("Contents/MacOS").join(m));
                    }
                    items.push((depth, p.clone(), None));
                }
                stack.push(p);
            } else if ty.is_file() && is_macho(&p) {
                let id = identifier(&p);
                items.push((depth, p, Some(id)));
            }
        }
    }
    items.retain(|(_, p, _)| !mains.contains(p));
    // Deepest first; at one depth, files before bundles, then by path (a stable order).
    items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.2.is_none().cmp(&b.2.is_none()))
            .then_with(|| a.1.cmp(&b.1))
    });
    Ok(items.into_iter().map(|(_, p, id)| (p, id)).collect())
}

// ---------------------------------------------------------------------------------------------
// Third-party notices (G29)

/// The npm packages compiled into the app's window although `package.json` lists them as
/// development dependencies: Svelte's and SvelteKit's client runtimes are bundled into the built
/// frontend. They are listed with their dependencies (a superset of what the bundle uses).
const FRONTEND_RUNTIME: [&str; 2] = ["svelte", "@sveltejs/kit"];

/// The files a package ships its licence or notices in (upper-cased name prefixes).
const LICENCE_FILES: [&str; 5] = ["LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"];

/// One third-party package as the notices list it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ThirdParty {
    pub(crate) name: String,
    pub(crate) version: String,
    /// The licence expression the package declares, or `None`.
    pub(crate) licence: Option<String>,
    pub(crate) repository: Option<String>,
    /// The authors the package declares (Cargo.toml `authors`, npm `author`), without e-mail
    /// addresses or URLs: the copyright holder of a supplied licence text.
    pub(crate) authors: Vec<String>,
    /// Lines printed as they are below the repository (`copyright: …`, `note: …`).
    pub(crate) notes: Vec<String>,
    /// `(file name, text)` of each licence or notice file the package ships, or, when
    /// [`ThirdParty::supplied`], `(SPDX id, standard text)`.
    pub(crate) texts: Vec<(String, String)>,
    /// The package ships no licence file, so `texts` is the standard text of the licence it
    /// declares ([`supply_standard_texts`]).
    pub(crate) supplied: bool,
}

/// The packages whose code ships: the app binary's package and every `externalBin`'s.
fn shipped_packages(conf: &Value) -> Vec<String> {
    let mut out = vec!["wintomac-app".to_owned()];
    if let Some(bins) = conf["bundle"]["externalBin"].as_array() {
        for b in bins.iter().filter_map(Value::as_str) {
            let name = b.rsplit('/').next().unwrap_or(b);
            out.push(name.to_owned());
        }
    }
    out
}

/// `cargo metadata` for the shipping platform (dependencies resolved, as the build resolves them).
fn cargo_metadata() -> Result<Value> {
    let c = util::run_capture(
        util::cargo().args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            "aarch64-apple-darwin",
        ]),
        TOOL_DEADLINE,
    )?;
    if !c.status.success() {
        bail!("cargo metadata failed: {}", c.stderr.trim());
    }
    serde_json::from_str(&c.stdout).context("cargo metadata output")
}

/// The third-party crates in the normal-dependency closure of the workspace packages named
/// `roots` (build and dev dependencies do not ship), sorted by name and version.
pub(crate) fn rust_crates(meta: &Value, roots: &[String]) -> Result<Vec<ThirdParty>> {
    let packages: HashMap<&str, &Value> = meta["packages"]
        .as_array()
        .context("cargo metadata has no packages")?
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let workspace: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .context("cargo metadata has no workspace_members")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut deps: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in meta["resolve"]["nodes"]
        .as_array()
        .context("cargo metadata has no resolve graph")?
    {
        let Some(id) = n["id"].as_str() else { continue };
        let normal = n["deps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| {
                d["dep_kinds"]
                    .as_array()
                    .is_some_and(|ks| ks.iter().any(|k| k["kind"].is_null()))
            })
            .filter_map(|d| d["pkg"].as_str());
        deps.insert(id, normal.collect());
    }
    let mut stack: Vec<&str> = workspace
        .iter()
        .copied()
        .filter(|id| {
            packages
                .get(id)
                .and_then(|p| p["name"].as_str())
                .is_some_and(|n| roots.iter().any(|r| r == n))
        })
        .collect();
    if stack.is_empty() {
        bail!("cargo metadata has none of the shipped packages {roots:?}");
    }
    let mut seen: BTreeSet<&str> = stack.iter().copied().collect();
    while let Some(id) = stack.pop() {
        for d in deps.get(id).into_iter().flatten() {
            if seen.insert(d) {
                stack.push(d);
            }
        }
    }
    let mut out = Vec::new();
    for id in seen.into_iter().filter(|id| !workspace.contains(id)) {
        let p = packages
            .get(id)
            .with_context(|| format!("cargo metadata lists no package {id}"))?;
        let manifest = PathBuf::from(p["manifest_path"].as_str().context("manifest_path")?);
        let dir = manifest.parent().context("a manifest path has no parent")?;
        let mut texts = licence_files(dir)?;
        if let Some(f) = p["license_file"].as_str() {
            let name = f.to_owned();
            if !texts.iter().any(|(n, _)| *n == name) {
                let path = dir.join(f);
                let text = std::fs::read(&path).with_context(|| path.display().to_string())?;
                texts.push((name, String::from_utf8_lossy(&text).into_owned()));
            }
        }
        out.push(ThirdParty {
            name: p["name"].as_str().unwrap_or_default().to_owned(),
            version: p["version"].as_str().unwrap_or_default().to_owned(),
            licence: p["license"].as_str().map(str::to_owned),
            repository: p["repository"].as_str().map(str::to_owned),
            authors: p["authors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(author_name)
                .collect(),
            texts,
            ..ThirdParty::default()
        });
    }
    out.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(out)
}

/// The licence and notice files at the top of `dir`, and in its `LICENSES/` folder.
fn licence_files(dir: &Path) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let is_licence = |name: &str| {
        let up = name.to_ascii_uppercase();
        LICENCE_FILES.iter().any(|p| up.starts_with(p))
    };
    for (sub, all) in [("", false), ("LICENSES", true)] {
        let d = dir.join(sub);
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !e.file_type()?.is_file() || !(all || is_licence(&name)) {
                continue;
            }
            let text = std::fs::read(e.path())?;
            let shown = if sub.is_empty() {
                name
            } else {
                format!("{sub}/{name}")
            };
            out.push((shown, String::from_utf8_lossy(&text).into_owned()));
        }
    }
    out.sort();
    Ok(out)
}

/// The npm packages that ship in the app's window: the production dependencies of
/// `app/package.json` and [`FRONTEND_RUNTIME`], with their dependencies, as `package-lock.json`
/// resolves them; licence texts from `app/node_modules`.
pub(crate) fn npm_packages(app: &Path, lock: &Value) -> Result<Vec<ThirdParty>> {
    let packages = lock["packages"]
        .as_object()
        .context("package-lock.json has no packages (lockfile v2 or later)")?;
    if !app.join("node_modules").is_dir() {
        bail!(
            "{} has no node_modules: run `npm --prefix app ci` first",
            app.display()
        );
    }
    let mut stack: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let roots = lock["packages"][""]["dependencies"]
        .as_object()
        .into_iter()
        .flat_map(|d| d.keys().cloned())
        .chain(FRONTEND_RUNTIME.iter().map(|s| (*s).to_owned()));
    for name in roots {
        let path = npm_resolve(packages, "", &name)
            .with_context(|| format!("package-lock.json does not resolve {name}"))?;
        if seen.insert(path.clone()) {
            stack.push(path);
        }
    }
    while let Some(path) = stack.pop() {
        let entry = &packages[&path];
        for key in ["dependencies", "optionalDependencies"] {
            for name in entry[key].as_object().into_iter().flat_map(|d| d.keys()) {
                // An optional dependency for another platform is not in the lock: nothing ships.
                if let Some(dep) = npm_resolve(packages, &path, name)
                    && seen.insert(dep.clone())
                {
                    stack.push(dep);
                }
            }
        }
    }
    let mut out = Vec::new();
    for path in seen {
        let entry = &packages[&path];
        let dir = app.join(&path);
        let manifest: Value = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let name = manifest["name"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| npm_name(&path).to_owned());
        let repository = match &manifest["repository"] {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => o.get("url").and_then(Value::as_str).map(str::to_owned),
            _ => None,
        };
        let author = match &manifest["author"] {
            Value::String(s) => author_name(s),
            Value::Object(o) => o.get("name").and_then(Value::as_str).and_then(author_name),
            _ => None,
        };
        out.push(ThirdParty {
            name,
            version: entry["version"].as_str().unwrap_or_default().to_owned(),
            licence: entry["license"]
                .as_str()
                .or_else(|| manifest["license"].as_str())
                .map(str::to_owned),
            repository,
            authors: author.into_iter().collect(),
            texts: if dir.is_dir() {
                licence_files(&dir)?
            } else {
                Vec::new()
            },
            ..ThirdParty::default()
        });
    }
    out.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    out.dedup_by(|a, b| a.name == b.name && a.version == b.version);
    Ok(out)
}

/// Node's resolution in a lockfile: `<from>/node_modules/<name>`, then each enclosing
/// `node_modules`, up to the top-level `node_modules/<name>`.
fn npm_resolve(
    packages: &serde_json::Map<String, Value>,
    from: &str,
    name: &str,
) -> Option<String> {
    let mut base = from.to_owned();
    loop {
        let candidate = if base.is_empty() {
            format!("node_modules/{name}")
        } else {
            format!("{base}/node_modules/{name}")
        };
        if packages.contains_key(&candidate) {
            return Some(candidate);
        }
        if base.is_empty() {
            return None;
        }
        base = match base.rfind("/node_modules/") {
            Some(i) => base[..i].to_owned(),
            None => String::new(),
        };
    }
}

/// `node_modules/a/node_modules/@s/b` → `@s/b`.
fn npm_name(path: &str) -> &str {
    path.rsplit_once("node_modules/").map_or(path, |(_, n)| n)
}

/// `Name <mail@example.org> (https://example.org)` → `Name`: an author's name only.
fn author_name(author: &str) -> Option<String> {
    let name = author.split(['<', '(']).next().unwrap_or_default().trim();
    (!name.is_empty()).then(|| name.to_owned())
}

// ---------------------------------------------------------------------------------------------
// Standard licence texts for packages that ship none (cargo-about's fallback)

/// The Rust toolchain's SPDX licence texts, relative to its sysroot (the `rustc` component
/// installs them, so every toolchain has them).
const RUST_LICENCES: &str = "share/doc/rust/licenses";

/// The marker of a supplied text in the notices.
const SUPPLIED: &str = "licence text supplied from the SPDX identifier; the package ships none";

/// Where the standard text of an SPDX licence comes from. Every source is a file on the build
/// machine; nothing is downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextSource {
    /// `<sysroot>/`[`RUST_LICENCES`]`/<file>`, the SPDX template, with `placeholder` (its
    /// copyright line) replaced by `Copyright (c) <the package's authors>`.
    Toolchain {
        file: &'static str,
        placeholder: &'static str,
    },
    /// The file `file` of the crate `name` in the same closure, byte for byte.
    Crate {
        name: &'static str,
        file: &'static str,
    },
    /// The file `file` of the crate `name`, with its one `Copyright` line replaced by
    /// `Copyright (c) <the package's authors>`.
    CrateTemplate {
        name: &'static str,
        file: &'static str,
    },
}

/// The SPDX licences whose standard text a package that ships none gets, in the order an `OR`
/// choice prefers them: canonical texts that name no copyright holder first, then the templates
/// that name the package's authors.
const STANDARD_TEXTS: [(&str, TextSource); 6] = [
    // `log` (rust-lang/log) ships the Apache-2.0 text most crates of the closure ship (sha256
    // a60eea81…), with the appendix's `Copyright [yyyy] [name of copyright owner]` left blank.
    (
        "Apache-2.0",
        TextSource::Crate {
            name: "log",
            file: "LICENSE-APACHE",
        },
    ),
    // `cssparser` (servo) ships Mozilla's MPL-2.0 text with its Exhibits A and B.
    (
        "MPL-2.0",
        TextSource::Crate {
            name: "cssparser",
            file: "LICENSE",
        },
    ),
    (
        "MIT",
        TextSource::Toolchain {
            file: "MIT.txt",
            placeholder: "Copyright (c) <year> <copyright holders>",
        },
    ),
    (
        "BSD-2-Clause",
        TextSource::Toolchain {
            file: "BSD-2-Clause.txt",
            placeholder: "Copyright (c) <year> <owner>",
        },
    ),
    // `zstd` ships the SPDX BSD-3-Clause text with one `Copyright (c) <year>, <holder>` line (the
    // toolchain has no BSD-3-Clause text).
    (
        "BSD-3-Clause",
        TextSource::CrateTemplate {
            name: "zstd",
            file: "LICENSE",
        },
    ),
    (
        "ISC",
        TextSource::Toolchain {
            file: "ISC.txt",
            placeholder: "<copyright notice>",
        },
    ),
];

/// The licence of `expr` whose standard text a package gets: of the alternatives of an `OR`
/// choice (or of the old `/` form) that are one licence, the first of [`STANDARD_TEXTS`], as
/// cargo-about picks one licence that satisfies the expression. An alternative with `AND` or
/// `WITH` (which bind tighter than `OR`) is never picked, and an expression with parentheses is
/// not read: `None`, like an expression that offers none of [`STANDARD_TEXTS`].
fn standard_choice(expr: &str) -> Option<(&'static str, TextSource)> {
    if expr.contains(['(', ')']) {
        return None;
    }
    let offered: Vec<&str> = expr
        .split(" OR ")
        .flat_map(|a| a.split('/'))
        .map(str::trim)
        .filter(|a| !a.contains(char::is_whitespace))
        .collect();
    STANDARD_TEXTS
        .iter()
        .copied()
        .find(|(id, _)| offered.contains(id))
}

/// The source [`STANDARD_TEXTS`] names for the SPDX licence `id`.
fn source_of(id: &str) -> Option<TextSource> {
    STANDARD_TEXTS
        .iter()
        .find(|(i, _)| *i == id)
        .map(|(_, s)| *s)
}

/// The copyright holder a supplied template names: the package's authors, or `the <name>
/// authors` when it declares none.
fn holders(p: &ThirdParty) -> String {
    if p.authors.is_empty() {
        format!("the {} authors", p.name)
    } else {
        p.authors.join(", ")
    }
}

/// The text `source` gives, for a package whose copyright holder is `holder`.
fn standard_text(
    source: TextSource,
    holder: &str,
    licences: &Path,
    rust: &[ThirdParty],
) -> Result<String> {
    let copyright = format!("Copyright (c) {holder}");
    let shipped = |name: &str, file: &str| {
        rust.iter()
            .filter(|p| p.name == name)
            .flat_map(|p| &p.texts)
            .find(|(f, _)| f == file)
            .map(|(_, t)| t.clone())
            .with_context(|| {
                format!("no crate {name} with a {file} in the closure, the source of a standard licence text")
            })
    };
    match source {
        TextSource::Toolchain { file, placeholder } => {
            let path = licences.join(file);
            let text =
                std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
            if text.matches(placeholder).count() != 1 {
                bail!("{} does not hold {placeholder:?} once", path.display());
            }
            Ok(text.replacen(placeholder, &copyright, 1))
        }
        TextSource::Crate { name, file } => shipped(name, file),
        TextSource::CrateTemplate { name, file } => {
            let text = shipped(name, file)?;
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            let at: Vec<usize> = (0..lines.len())
                .filter(|&i| lines[i].starts_with("Copyright"))
                .collect();
            let [i] = at[..] else {
                bail!(
                    "{name}'s {file} has {} `Copyright` lines, not one",
                    at.len()
                );
            };
            let end = if lines[i].ends_with('\n') { "\n" } else { "" };
            let mut out = String::new();
            for (j, l) in lines.iter().enumerate() {
                if j == i {
                    out.push_str(&copyright);
                    out.push_str(end);
                } else {
                    out.push_str(l);
                }
            }
            Ok(out)
        }
    }
}

/// Gives every package of `rust` and `npm` that ships no licence file the standard text of the
/// licence it declares ([`standard_choice`], [`STANDARD_TEXTS`]), marked [`ThirdParty::supplied`].
/// Stops naming a package whose licence has no source here: a release never ships an entry
/// without a licence text.
pub(crate) fn supply_standard_texts(
    rust: &mut [ThirdParty],
    npm: &mut [ThirdParty],
    licences: &Path,
) -> Result<()> {
    let mut fills = Vec::new();
    for (is_rust, list) in [(true, &*rust), (false, &*npm)] {
        for (i, p) in list.iter().enumerate().filter(|(_, p)| p.texts.is_empty()) {
            let expr = p.licence.as_deref().unwrap_or("not declared");
            let (id, source) = standard_choice(expr).with_context(|| {
                format!(
                    "{} {} ships no licence file and its licence ({expr}) has no standard text \
                     source in xtask/src/release.rs (STANDARD_TEXTS)",
                    p.name, p.version
                )
            })?;
            let text = standard_text(source, &holders(p), licences, rust)?;
            fills.push((is_rust, i, id, text));
        }
    }
    for (is_rust, i, id, text) in fills {
        let p = if is_rust { &mut rust[i] } else { &mut npm[i] };
        p.texts = vec![(id.to_owned(), text)];
        p.supplied = true;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The compilers' runtime libraries in the shipped programs

/// The Rust standard library's copyright line (the toolchain's `share/doc/rust/COPYRIGHT.html`).
const RUST_COPYRIGHT: &str = "The Rust Project Developers (see https://thanks.rust-lang.org)";

/// The pinned Rust toolchain (rust-toolchain.toml, read by rustup in `root`): its sysroot and
/// release (`1.99.1`).
fn rust_toolchain(root: &Path) -> Result<(PathBuf, String)> {
    let run = |args: &[&str]| -> Result<String> {
        let c = util::run_capture(
            Command::new("rustc").args(args).current_dir(root),
            PROBE_DEADLINE,
        )?;
        if !c.status.success() {
            bail!("rustc {} failed: {}", args.join(" "), c.stderr.trim());
        }
        Ok(c.stdout)
    };
    let sysroot = PathBuf::from(run(&["--print", "sysroot"])?.trim());
    let vv = run(&["-vV"])?;
    let release = vv
        .lines()
        .find_map(|l| l.strip_prefix("release: "))
        .context("rustc -vV prints no release")?;
    Ok((sysroot, release.trim().to_owned()))
}

/// The Rust standard library (std, core, alloc and the rest of the sysroot), compiled into every
/// Rust binary that ships: its MIT and Apache-2.0 texts and copyright line, and the Unicode-3.0
/// text of core's Unicode tables, from the toolchain's [`RUST_LICENCES`].
pub(crate) fn rust_std(licences: &Path, release: &str) -> Result<ThirdParty> {
    let read = |file: &str| {
        let path = licences.join(file);
        std::fs::read_to_string(&path).with_context(|| path.display().to_string())
    };
    let mit = standard_text(
        source_of("MIT").context("STANDARD_TEXTS has no MIT")?,
        "The Rust Project Developers",
        licences,
        &[],
    )?;
    Ok(ThirdParty {
        name: "Rust standard library (std, core, alloc)".into(),
        version: release.to_owned(),
        licence: Some("(MIT OR Apache-2.0) AND Unicode-3.0".into()),
        repository: Some("https://github.com/rust-lang/rust".into()),
        notes: vec![
            format!("copyright: {RUST_COPYRIGHT}"),
            "note: compiled into every Rust binary above; core's Unicode tables \
             (library/core/src/unicode) are under Unicode-3.0"
                .into(),
        ],
        texts: vec![
            (format!("{RUST_LICENCES}/MIT.txt"), mit),
            (
                format!("{RUST_LICENCES}/Apache-2.0.txt"),
                read("Apache-2.0.txt")?,
            ),
            (
                format!("{RUST_LICENCES}/Unicode-3.0.txt"),
                read("Unicode-3.0.txt")?,
            ),
        ],
        ..ThirdParty::default()
    })
}

/// The mingw-w64 compiler `testapps/Makefile` builds the x86_64 canaries with (`CC64`); the
/// i686 one comes from the same mingw-w64 release.
const MINGW_GCC: &str = "x86_64-w64-mingw32-gcc";

/// mingw-w64's file of the runtime's per-component notices (getopt, gdtoa and the rest). A
/// release never ships without it ([`release_runtime_notice`]). Homebrew's mingw-w64 installs
/// only the project's `COPYING`, so [`runtime_notice`] also reads it from a pinned local copy
/// ([`MINGW_SOURCES`]): the single file, or the source tarball.
pub(crate) const RUNTIME_NOTICE: &str = "COPYING.MinGW-w64-runtime.txt";

/// A line of gdtoa's notice. Every canary links libmingwex's gdtoa through mingw's `printf`
/// (`-D__USE_MINGW_ANSI_STDIO=1` in testapps/Makefile), and gdtoa's licence asks for its
/// copyright and permission notice in the supporting documentation, so a [`RUNTIME_NOTICE`]
/// without it is refused.
const GDTOA_NOTICE: &str = "David M. Gay";

/// An upstream file: its URL and sha256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MingwPin {
    pub(crate) url: &'static str,
    pub(crate) sha256: &'static str,
}

/// The pinned upstream files of a mingw-w64 release that hold [`RUNTIME_NOTICE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MingwSource {
    pub(crate) version: &'static str,
    /// [`RUNTIME_NOTICE`] on its own, as the project's GitHub mirror serves it at the release's
    /// tag (`COPYING.MinGW-w64-runtime/` in the tag's tree). Kept at
    /// [`MingwSource::notice_path`]; what this Mac uses.
    pub(crate) notice: MingwPin,
    /// The release's source tarball, pinned as Homebrew's formula pins it (`.brew/mingw-w64.rb`
    /// and `sbom.spdx.json` in the keg). Kept at [`MingwSource::tarball_path`]; read only when
    /// the single file is not kept.
    pub(crate) tarball: Option<MingwPin>,
}

/// The files [`runtime_notice`] may read [`RUNTIME_NOTICE`] from, per mingw-w64 version.
/// Nothing here downloads them: a person puts one under `$DEV/downloads`, on the user's word
/// (docs/design/release-runbook.md section 0; the user approved the 14.0.0 single file's one
/// download on 2026-11-27). A new mingw-w64 needs its row before it can cut a release.
pub(crate) const MINGW_SOURCES: [MingwSource; 1] = [MingwSource {
    version: "14.0.0",
    // 12155 bytes; git blob 776d5f1034240f6dae0ce59d592f9c6f4ad29e7d, as in the tag's tree.
    notice: MingwPin {
        url: "https://raw.githubusercontent.com/mingw-w64/mingw-w64/v14.0.0/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt",
        sha256: "1db8da07b436c68833c0673ffee3d9fcb2526047f3820b81661865dfedc79a1f",
    },
    tarball: Some(MingwPin {
        url: "https://downloads.sourceforge.net/project/mingw-w64/mingw-w64/mingw-w64-release/mingw-w64-v14.0.0.tar.bz2",
        sha256: "6eaf921d9eb987d3820b364ea9775bc19b965ec81490b6fdd716526c28e1995c",
    }),
}];

impl MingwSource {
    /// `<downloads>/mingw-w64-<version>`, where this release's pinned files are kept.
    fn dir(&self, downloads: &Path) -> PathBuf {
        downloads.join(format!("mingw-w64-{}", self.version))
    }

    /// `<downloads>/mingw-w64-<version>/COPYING.MinGW-w64-runtime.txt`: the single file.
    pub(crate) fn notice_path(&self, downloads: &Path) -> PathBuf {
        self.dir(downloads).join(RUNTIME_NOTICE)
    }

    /// `<downloads>/mingw-w64-<version>/<the tarball URL's file name>`, when a tarball is pinned.
    pub(crate) fn tarball_path(&self, downloads: &Path) -> Option<PathBuf> {
        let url = self.tarball?.url;
        Some(
            self.dir(downloads)
                .join(url.rsplit('/').next().unwrap_or(url)),
        )
    }
}

/// `$DEV/downloads`, where the [`MINGW_SOURCES`] files are kept (CLAUDE.md: every download goes
/// under `$DEV`).
fn mingw_downloads() -> Option<PathBuf> {
    crate::protondb::dev_dir().ok().map(|d| d.join("downloads"))
}

/// mingw-w64's runtime notices ([`RUNTIME_NOTICE`]) and the file name the notices give them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeNotice {
    pub(crate) file: String,
    pub(crate) text: String,
}

/// Where the mingw-w64 toolchain that built the canaries keeps its licence texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mingw {
    /// mingw-w64's `COPYING` (Homebrew: `<Cellar>/mingw-w64/<version>/COPYING`).
    pub(crate) copying: PathBuf,
    /// The target's `include` folder (`_mingw_mac.h`, winpthreads' `pthread.h`).
    pub(crate) include: PathBuf,
    /// mingw-w64's version ([`mingw_version`]).
    pub(crate) version: String,
    /// GCC's version (`-dumpfullversion`), for libgcc.
    pub(crate) gcc: String,
    /// The runtime's per-component notices, when this machine has them ([`runtime_notice`]).
    pub(crate) runtime: Option<RuntimeNotice>,
}

/// Finds [`Mingw`] from [`MINGW_GCC`]: its `libwinpthread.a` lies in `<target>/lib`, next to
/// `<target>/include`, and the nearest folder above it with mingw-w64's `COPYING` is the
/// toolchain's (Homebrew installs no other licence file of mingw-w64). The runtime notices come
/// from [`runtime_notice`].
fn mingw_toolchain() -> Result<Mingw> {
    let run = |arg: &str| -> Result<String> {
        let c = util::run_capture(Command::new(MINGW_GCC).arg(arg), PROBE_DEADLINE)?;
        if !c.status.success() {
            bail!("{MINGW_GCC} {arg} failed: {}", c.stderr.trim());
        }
        Ok(c.stdout.trim().to_owned())
    };
    let lib = PathBuf::from(run("-print-file-name=libwinpthread.a")?);
    if !lib.is_absolute() {
        bail!("{MINGW_GCC} finds no libwinpthread.a: install `brew install mingw-w64`");
    }
    let lib = std::fs::canonicalize(&lib).with_context(|| lib.display().to_string())?;
    let target = lib
        .parent()
        .and_then(Path::parent)
        .context("libwinpthread.a has no <target>/lib parent")?;
    let copying = lib
        .ancestors()
        .map(|d| d.join("COPYING"))
        .find(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("by the mingw-w64 project")))
        .with_context(|| {
            format!(
                "no mingw-w64 COPYING above {}: the notices need the runtime's licence",
                lib.display()
            )
        })?;
    let include = target.join("include");
    let version = mingw_version(&include)?;
    let runtime = runtime_notice(
        &copying,
        &version,
        mingw_downloads().as_deref(),
        &MINGW_SOURCES,
    )?;
    Ok(Mingw {
        copying,
        include,
        version,
        gcc: run("-dumpfullversion")?,
        runtime,
    })
}

/// mingw-w64's version (`14.0.0`), from `__MINGW64_VERSION_*` in `<include>/_mingw_mac.h`.
pub(crate) fn mingw_version(include: &Path) -> Result<String> {
    let path = include.join("_mingw_mac.h");
    let mac = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    let part = |name: &str| {
        mac.lines().find_map(|l| {
            let rest = l
                .strip_prefix("#define __MINGW64_VERSION_")?
                .strip_prefix(name)?;
            rest.trim().parse::<u32>().ok()
        })
    };
    let (Some(major), Some(minor), Some(bugfix)) = (part("MAJOR"), part("MINOR"), part("BUGFIX"))
    else {
        bail!("{} has no __MINGW64_VERSION_*", path.display());
    };
    Ok(format!("{major}.{minor}.{bugfix}"))
}

/// Finds [`RUNTIME_NOTICE`] for mingw-w64 `version`:
/// 1. beside the toolchain's `COPYING`, as `COPYING.MinGW-w64-runtime.txt` or (the source
///    tree's layout) `COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt`;
/// 2. else that version's pinned single file of `pins` (what this Mac uses), at
///    [`MingwSource::notice_path`] under `downloads`, read to memory and used only if the sha256
///    of those bytes matches the pin;
/// 3. else that version's pinned source tarball, at [`MingwSource::tarball_path`], read (with
///    `/usr/bin/tar`, to memory) only after its sha256 matches the pin.
///
/// `None` when none is there. An error when a pinned file's sha256 differs (naming its path, URL
/// and the pinned sha256), the tarball holds no single file of that name, or a text found lacks
/// gdtoa's notice ([`GDTOA_NOTICE`]). Both pinned copies are labelled with their path in the
/// release's source tree, so the notices read the same from either.
pub(crate) fn runtime_notice(
    copying: &Path,
    version: &str,
    downloads: Option<&Path>,
    pins: &[MingwSource],
) -> Result<Option<RuntimeNotice>> {
    let checked = |file: String, text: String, from: &Path| {
        if !text.contains(GDTOA_NOTICE) {
            bail!(
                "{} ({file}) holds no gdtoa notice ({GDTOA_NOTICE:?}), so it is not mingw-w64's \
                 {RUNTIME_NOTICE}",
                from.display()
            );
        }
        Ok(Some(RuntimeNotice { file, text }))
    };
    let folder = RUNTIME_NOTICE.trim_end_matches(".txt");
    if let Some(dir) = copying.parent() {
        for f in [
            dir.join(RUNTIME_NOTICE),
            dir.join(folder).join(RUNTIME_NOTICE),
        ] {
            if f.is_file() {
                let text = std::fs::read_to_string(&f).with_context(|| f.display().to_string())?;
                return checked(RUNTIME_NOTICE.to_owned(), text, &f);
            }
        }
    }
    let (Some(downloads), Some(pin)) = (downloads, pins.iter().find(|p| p.version == version))
    else {
        return Ok(None);
    };
    let mismatch = |path: &Path, sha: &str, want: &MingwPin| {
        anyhow::anyhow!(
            "{} has sha256 {sha}, not the pinned {} of {}: delete it, then download it again \
             (on the user's word)",
            path.display(),
            want.sha256,
            want.url
        )
    };
    let in_tree = format!("mingw-w64-v{version}/{folder}/{RUNTIME_NOTICE}");
    // The single file: its bytes are hashed, then (when they match) read, so what ships is what
    // was checked.
    let single = pin.notice_path(downloads);
    if single.is_file() {
        use sha2::Digest as _;
        let bytes = std::fs::read(&single).with_context(|| single.display().to_string())?;
        let sha: String = sha2::Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if sha != pin.notice.sha256 {
            return Err(mismatch(&single, &sha, &pin.notice));
        }
        let text = String::from_utf8(bytes)
            .with_context(|| format!("{} is not UTF-8", single.display()))?;
        return checked(in_tree, text, &single);
    }
    let (Some(tarball_pin), Some(tarball)) = (pin.tarball, pin.tarball_path(downloads)) else {
        return Ok(None);
    };
    if !tarball.is_file() {
        return Ok(None);
    }
    let sha = sha256(&tarball)?;
    if sha != tarball_pin.sha256 {
        return Err(mismatch(&tarball, &sha, &tarball_pin));
    }
    // `tar -tf <tarball>` lists it; `tar -xOf <tarball> <member>` writes one member to stdout,
    // so nothing of the archive reaches the disk.
    let tar = |mode: &str, member: Option<&str>| -> Result<String> {
        let mut cmd = Command::new("/usr/bin/tar");
        cmd.arg(mode).arg(&tarball).args(member);
        let c = util::run_capture(&mut cmd, TOOL_DEADLINE)?;
        if !c.status.success() {
            bail!("tar {mode} {}: {}", tarball.display(), c.stderr.trim());
        }
        Ok(c.stdout)
    };
    let list = tar("-tf", None)?;
    let members: Vec<&str> = list
        .lines()
        .filter(|l| Path::new(l).file_name() == Some(OsStr::new(RUNTIME_NOTICE)))
        .collect();
    let [member] = members[..] else {
        bail!(
            "{} holds {} files named {RUNTIME_NOTICE}, not one",
            tarball.display(),
            members.len()
        );
    };
    // tar reads a member name as a pattern.
    if member.contains(['*', '?', '[', '\\']) {
        bail!("{}: unexpected member name {member:?}", tarball.display());
    }
    let text = tar("-xOf", Some(member))?;
    checked(member.to_owned(), text, &tarball)
}

/// The release preflight's notice check: mingw-w64's runtime notices are on this machine
/// ([`runtime_notice`]). A release never ships without them; `--bundle-resources` (every dev
/// bundle) writes notices without them and says so in the runtime's entry instead.
fn release_runtime_notice() -> Result<RuntimeNotice> {
    let m = mingw_toolchain()?;
    match m.runtime {
        Some(r) => Ok(r),
        None => bail!(
            "{}",
            missing_runtime_notice(&m, mingw_downloads().as_deref(), &MINGW_SOURCES)
        ),
    }
}

/// Why a release refuses a machine without [`RUNTIME_NOTICE`], and what fixes it.
pub(crate) fn missing_runtime_notice(
    m: &Mingw,
    downloads: Option<&Path>,
    pins: &[MingwSource],
) -> String {
    let mut s = format!(
        "mingw-w64 {}'s runtime notices ({RUNTIME_NOTICE}) are not on this machine, and a release \
         never ships without them: every canary links the runtime's gdtoa through mingw's printf \
         (-D__USE_MINGW_ANSI_STDIO=1 in testapps/Makefile), and gdtoa's licence asks for its \
         notice. The file is not beside {}",
        m.version,
        m.copying.display()
    );
    match (pins.iter().find(|p| p.version == m.version), downloads) {
        (Some(pin), Some(d)) => {
            let _ = write!(
                s,
                ", and the pinned single file {} does not exist. On the user's word (no agent \
                 downloads it on its own), download {} to that path; its sha256 must be {}",
                pin.notice_path(d).display(),
                pin.notice.url,
                pin.notice.sha256
            );
            if let (Some(t), Some(at)) = (pin.tarball, pin.tarball_path(d)) {
                let _ = write!(
                    s,
                    ". The pinned source tarball is also accepted at {} ({}, sha256 {})",
                    at.display(),
                    t.url,
                    t.sha256
                );
            }
        }
        (Some(pin), None) => {
            let _ = write!(
                s,
                ", and HOME is not set, so $DEV/downloads/mingw-w64-{}/ (where the pinned single \
                 file {RUNTIME_NOTICE}, sha256 {}, goes) is unknown",
                pin.version, pin.notice.sha256
            );
        }
        (None, _) => {
            let _ = write!(
                s,
                ", and xtask/src/release.rs pins no source of mingw-w64 {} (add its row to \
                 MINGW_SOURCES: the URL of {RUNTIME_NOTICE} at the project's tag v{} on its \
                 GitHub mirror, with the sha256 of a copy fetched on the user's word)",
                m.version, m.version
            );
        }
    }
    s.push_str(" (docs/design/release-runbook.md section 0)");
    s
}

/// The built bundle's notices hold the runtime notices the preflight found (the bundle build
/// wrote them in another process, from the same machine).
pub(crate) fn check_notices_hold(app: &Path, r: &RuntimeNotice) -> Result<()> {
    let path = app.join("Contents/Resources/THIRD-PARTY-NOTICES.txt");
    let notices = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    if !notices.contains(r.text.trim_end()) {
        bail!(
            "{} lacks mingw-w64's runtime notices ({}), which a release never ships without",
            path.display(),
            r.file
        );
    }
    Ok(())
}

/// The runtime libraries mingw-w64 links statically into the canary programs (`-static
/// -static-libgcc` in testapps/Makefile): its runtime (CRT), with [`RUNTIME_NOTICE`] when the
/// machine has it, winpthreads and libgcc.
pub(crate) fn mingw_entries(m: &Mingw, licences: &Path) -> Result<Vec<ThirdParty>> {
    let read =
        |path: &Path| std::fs::read_to_string(path).with_context(|| path.display().to_string());
    // winpthreads' COPYING is not installed; its licence (MIT, and the BSD notice of the code
    // it derives from) heads its pthread.h, up to the first preprocessor line.
    let pthread = read(&m.include.join("pthread.h"))?;
    let header: String = pthread
        .split_inclusive('\n')
        .take_while(|l| !l.starts_with('#'))
        .collect();
    if !header.contains("Permission is hereby granted") {
        bail!(
            "{} does not start with its licence",
            m.include.join("pthread.h").display()
        );
    }
    let canaries = "the canary programs in Contents/Resources/testapps/bin";
    let repository = Some("https://sourceforge.net/projects/mingw-w64/".to_owned());
    let mut crt_notes = vec![format!("note: linked statically into {canaries}")];
    let mut crt_texts = vec![("COPYING".to_owned(), read(&m.copying)?)];
    match &m.runtime {
        Some(r) => crt_texts.push((r.file.clone(), r.text.clone())),
        None => crt_notes.push(format!("note: {MISSING_RUNTIME_NOTICE}")),
    }
    Ok(vec![
        ThirdParty {
            name: "mingw-w64 runtime (CRT)".into(),
            version: m.version.clone(),
            licence: Some(
                "ZPL-2.1 (parts public domain, BSD or LGPL; see COPYING and \
                 COPYING.MinGW-w64-runtime.txt)"
                    .into(),
            ),
            repository: repository.clone(),
            notes: crt_notes,
            texts: crt_texts,
            ..ThirdParty::default()
        },
        ThirdParty {
            name: "winpthreads (mingw-w64)".into(),
            version: m.version.clone(),
            licence: Some("MIT AND BSD-3-Clause".into()),
            repository,
            notes: vec![format!(
                "note: linked statically into those of {canaries} that use POSIX threads; the \
                 text is the licence that heads its pthread.h"
            )],
            texts: vec![("include/pthread.h".into(), header)],
            ..ThirdParty::default()
        },
        ThirdParty {
            name: "libgcc (the GCC runtime library)".into(),
            version: m.gcc.clone(),
            licence: Some("GPL-3.0-or-later WITH GCC-exception-3.1".into()),
            repository: Some("https://gcc.gnu.org".into()),
            notes: vec![
                format!("note: linked statically (-static-libgcc) into {canaries}"),
                "note: for information only. The GCC Runtime Library Exception lets programs \
                 compiled with GCC be distributed on their own terms, with no notice required; \
                 the GPL-3.0 text is LICENSE"
                    .into(),
            ],
            texts: vec![(
                format!("{RUST_LICENCES}/GCC-exception-3.1.txt (the Rust toolchain's copy)"),
                read(&licences.join("GCC-exception-3.1.txt"))?,
            )],
            ..ThirdParty::default()
        },
    ])
}

/// The runtime entry's note in notices written without [`RUNTIME_NOTICE`] (a dev bundle's).
pub(crate) const MISSING_RUNTIME_NOTICE: &str = "COPYING.MinGW-w64-runtime.txt, the runtime's \
     per-component notices (gdtoa's among them), was not on the machine that built this bundle, \
     so this is not a release: `cargo xtask release` refuses to ship without it";

/// The notices file, and the number of distinct licence texts in it. Each text is printed once,
/// numbered, and every package names the numbers of the texts it ships.
pub(crate) fn render_notices(
    version: &str,
    shipped: &[String],
    rust: &[ThirdParty],
    npm: &[ThirdParty],
    runtimes: &[ThirdParty],
) -> (String, usize) {
    // Text → its number, and each numbered text with the packages that ship it.
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut order: Vec<(&str, Vec<String>)> = Vec::new();
    let mut s = String::new();
    let heading = format!("{APP_NAME} third-party notices");
    let _ = writeln!(s, "{heading}\n{}", "=".repeat(heading.len()));
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "jmac {version} is free software, licensed under GPL-3.0-or-later. LICENSE, in the \
         same folder as this file (jmac.app/Contents/Resources), holds the licence text."
    );
    let _ = writeln!(s);
    let _ = writeln!(
        s,
        "jmac includes the third-party software listed below. Each entry gives the package's \
         name and version, the licence it declares (an SPDX expression), its repository, and the \
         licence and notice files it ships, by file name and text number. Where a package ships \
         no licence file, the entry gives the standard text of the licence it declares instead, \
         naming its declared authors as the copyright holder where that text names one, and says \
         so. Each distinct text is printed once, under its number, after the lists."
    );
    let sections = [
        (
            format!("Rust crates compiled into {}", shipped.join(", ")),
            rust,
        ),
        ("npm packages in the app's window".to_owned(), npm),
        (
            "Compiler runtime libraries in the shipped programs".to_owned(),
            runtimes,
        ),
    ];
    for (title, list) in &sections {
        let heading = format!("{title} ({})", list.len());
        let _ = writeln!(s);
        let _ = writeln!(s, "{heading}");
        let _ = writeln!(s, "{}", "-".repeat(heading.chars().count()));
        for p in list.iter() {
            let _ = writeln!(s);
            let _ = writeln!(s, "{} {}", p.name, p.version);
            let _ = writeln!(
                s,
                "  licence: {}",
                p.licence.as_deref().unwrap_or("not declared")
            );
            if let Some(r) = &p.repository {
                let _ = writeln!(s, "  repository: {r}");
            }
            for note in &p.notes {
                let _ = writeln!(s, "  {note}");
            }
            if p.texts.is_empty() {
                let _ = writeln!(s, "  files: none in the published package");
                continue;
            }
            let mut files = Vec::new();
            for (file, text) in &p.texts {
                let n = *ids.entry(text.as_str()).or_insert_with(|| {
                    order.push((text.as_str(), Vec::new()));
                    order.len()
                });
                order[n - 1].1.push(format!("{} {}", p.name, p.version));
                files.push(format!("{file} [{n}]"));
            }
            if p.supplied {
                let _ = writeln!(s, "  files: {} ({SUPPLIED})", files.join(", "));
            } else {
                let _ = writeln!(s, "  files: {}", files.join(", "));
            }
        }
    }
    let _ = writeln!(s);
    let _ = writeln!(s, "Texts");
    let _ = writeln!(s, "-----");
    for (i, (text, by)) in order.iter().enumerate() {
        let _ = writeln!(s);
        let _ = writeln!(s, "[{}] shipped by {}", i + 1, by.join(", "));
        let _ = writeln!(s);
        let _ = writeln!(s, "{}", text.trim_end());
    }
    (s, order.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn plist(id: &str, exe: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleExecutable</key><string>{exe}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleName</key><string>wintomac release test</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>"#
        )
    }

    /// A small app shaped like Tauri's: main executable, two sidecars, a nested helper app,
    /// resources (with a file that carries an extended attribute, as every file of a built bundle
    /// does). The executables are copies of `/usr/bin/true` (nothing ever launches them).
    fn fake_app(dir: &Path) -> PathBuf {
        let app = dir.join("jmac.app");
        let macos = app.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            plist("io.github.dsgallups.wintomac.release-test", "wintomac-app"),
        )
        .unwrap();
        for exe in ["wintomac-app", "wintomac-stub", "wtm-dyld-exec"] {
            std::fs::copy("/usr/bin/true", macos.join(exe)).unwrap();
        }
        let helper = app.join("Contents/Resources/Helper.app");
        std::fs::create_dir_all(helper.join("Contents/MacOS")).unwrap();
        std::fs::write(
            helper.join("Contents/Info.plist"),
            plist("io.github.dsgallups.wintomac.release-test.helper", "helper"),
        )
        .unwrap();
        std::fs::copy("/usr/bin/true", helper.join("Contents/MacOS/helper")).unwrap();
        let notes = app.join("Contents/Resources/notes.txt");
        std::fs::write(&notes, "not code").unwrap();
        // An attribute ditto would store as `._notes.txt` without ZIP_FLAGS.
        let x = util::run_capture(
            Command::new("/usr/bin/xattr")
                .args(["-w", "org.example.release-test", "x"])
                .arg(&notes),
            TOOL_DEADLINE,
        )
        .unwrap();
        assert!(x.status.success(), "{}", x.stderr);
        app
    }

    /// A home folder no binary holds.
    fn fake_home() -> Vec<Vec<u8>> {
        vec![b"/Users/wintomac-release-test-home".to_vec()]
    }

    #[test]
    fn release_args_parse() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&a(&[])).unwrap(), Opts::default());
        assert_eq!(
            parse(&a(&["--out", "/tmp/x"])).unwrap().out,
            Some(PathBuf::from("/tmp/x"))
        );
        let o = parse(&a(&["--archive-stub", "--force"])).unwrap();
        assert!(o.archive_stub && o.force);
        assert!(parse(&a(&["--bundle-resources"])).unwrap().bundle_resources);
        for bad in [
            &["--force"][..],
            &["--out"],
            &["--dmg"],
            &["--archive-stub", "--out", "x"],
            &["--bundle-resources", "--out", "x"],
            &["--bundle-resources", "--archive-stub"],
        ] {
            assert!(parse(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn release_never_bundles_a_dmg() {
        assert!(check_bundle_targets(r#"{"bundle":{"targets":["app"]}}"#).is_ok());
        for bad in [
            r#"{"bundle":{"targets":["app","dmg"]}}"#,
            r#"{"bundle":{"targets":"all"}}"#,
            r#"{"bundle":{"targets":["dmg"]}}"#,
            r#"{"bundle":{}}"#,
        ] {
            assert!(check_bundle_targets(bad).is_err(), "{bad}");
        }
        // The repository's own config passes.
        let conf = std::fs::read_to_string(util::repo_root().join("app/src-tauri/tauri.conf.json"))
            .unwrap();
        check_bundle_targets(&conf).unwrap();
    }

    /// The repository's config ships the licence and the notices, builds release binaries
    /// through the remapping runner, and does not ship the dev Keychain helper (G38).
    #[test]
    fn release_config_ships_the_legal_files_and_no_keyhelper() {
        let root = util::repo_root();
        let conf: Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("app/src-tauri/tauri.conf.json")).unwrap(),
        )
        .unwrap();
        let res = &conf["bundle"]["resources"];
        assert_eq!(res["../../LICENSE"], "LICENSE");
        assert_eq!(
            res["resources/THIRD-PARTY-NOTICES.txt"],
            "THIRD-PARTY-NOTICES.txt"
        );
        // Only the canary folders of resources/testapps ship, so nothing a debug build or a
        // developer leaves beside them can reach a bundle (G39).
        assert!(res["resources/testapps/"].is_null());
        for dir in bundle_contents::TESTAPPS_DIRS {
            assert_eq!(
                res[format!("resources/testapps/{dir}/")],
                format!("testapps/{dir}/")
            );
        }
        let testapps_keys = res
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.contains("testapps"))
            .count();
        assert_eq!(testapps_keys, bundle_contents::TESTAPPS_DIRS.len());
        let runner = conf["build"]["runner"].as_str().unwrap();
        assert!(
            root.join("app/src-tauri").join(runner).is_file(),
            "{runner}"
        );
        let shipped = shipped_packages(&conf);
        assert_eq!(shipped, ["wintomac-app", "wintomac-stub", "wtm-dyld-exec"]);
        assert!(!shipped.iter().any(|s| s == "wtm-keyhelper"));
        // The licence is the unmodified FSF text of the GPL, version 3.
        let licence = std::fs::read(root.join("LICENSE")).unwrap();
        assert_eq!(licence.len(), 35149);
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("l"), &licence).unwrap();
        assert_eq!(
            sha256(&tmp.path().join("l")).unwrap(),
            "3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986"
        );
    }

    #[test]
    fn release_names_and_version() {
        assert_eq!(zip_name("0.1.0"), "jmac-0.1.0-arm64.zip");
        let v = workspace_version(&util::repo_root()).unwrap();
        assert_eq!(v.split('.').count(), 3, "{v}");
    }

    #[test]
    fn release_reads_the_target_dir_cargo_resolves() {
        assert_eq!(
            target_dir_of(r#"{"target_directory":"/elsewhere/t","packages":[]}"#).unwrap(),
            PathBuf::from("/elsewhere/t")
        );
        assert!(target_dir_of("{}").is_err());
    }

    /// A machine as the tests describe it.
    #[derive(Default)]
    struct FakeProbe {
        path: BTreeSet<&'static str>,
        files: BTreeSet<PathBuf>,
        env: BTreeMap<&'static str, String>,
        clt: bool,
        node: Option<&'static str>,
        nextest: bool,
        brew: BTreeMap<&'static str, PathBuf>,
    }

    impl Probe for FakeProbe {
        fn on_path(&self, prog: &str) -> bool {
            self.path.contains(prog)
        }
        fn is_file(&self, path: &Path) -> bool {
            self.files.contains(path)
        }
        fn env(&self, key: &str) -> Option<String> {
            self.env.get(key).cloned()
        }
        fn command_line_tools(&self) -> bool {
            self.clt
        }
        fn node_version(&self) -> Option<String> {
            self.node.map(str::to_owned)
        }
        fn nextest(&self) -> bool {
            self.nextest
        }
        fn brew_prefix(&self, formula: &str) -> Option<PathBuf> {
            self.brew.get(formula).cloned()
        }
    }

    fn complete_machine() -> FakeProbe {
        let mut p = FakeProbe {
            clt: true,
            node: Some("v24.15.0\n"),
            nextest: true,
            ..FakeProbe::default()
        };
        p.path.extend(MINGW);
        p.path.extend(["mcs", "perl", "npm", "brew"]);
        p.files.extend(SYSTEM_TOOLS.iter().map(PathBuf::from));
        p.brew
            .insert("vulkan-headers", PathBuf::from("/opt/brew/vulkan"));
        p.files
            .insert(PathBuf::from("/opt/brew/vulkan/include/vulkan/vulkan.h"));
        p
    }

    #[test]
    fn release_preflight_passes_on_a_complete_machine() {
        assert_eq!(missing_tools(&complete_machine()), Vec::new());
        // VULKAN_INC (the Makefile's override) is honoured instead of Homebrew's prefix.
        let mut p = complete_machine();
        p.brew.clear();
        p.env.insert("VULKAN_INC", "/sdk/include".into());
        p.files
            .insert(PathBuf::from("/sdk/include/vulkan/vulkan.h"));
        assert_eq!(missing_tools(&p), Vec::new());
    }

    #[test]
    fn release_preflight_names_every_missing_tool_with_its_hint() {
        let mut p = complete_machine();
        p.path.remove("i686-w64-mingw32-gcc");
        p.path.remove("mcs");
        p.files
            .remove(Path::new("/opt/brew/vulkan/include/vulkan/vulkan.h"));
        p.nextest = false;
        p.node = Some("v20.11.1");
        let m = missing_tools(&p);
        let shown: Vec<(&str, &str)> = m
            .iter()
            .map(|m| (m.tool.as_str(), m.hint.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("i686-w64-mingw32-gcc", "`brew install mingw-w64`"),
                (
                    "the Vulkan headers (vulkan/vulkan.h, for vktri.exe and vktri32.exe)",
                    "`brew install vulkan-headers`"
                ),
                (
                    "mcs (Mono's C# compiler, for nethello.exe)",
                    "`brew install mono`"
                ),
                (
                    "cargo-nextest",
                    "`cargo install --locked cargo-nextest` (or `brew install cargo-nextest`)"
                ),
                ("Node.js 22 or later (found 20)", NODE_HINT),
            ]
        );
        // A bare machine: every tool, and Homebrew for the brew hints.
        let m = missing_tools(&FakeProbe::default());
        assert!(
            m.iter()
                .any(|m| m.tool.starts_with("the Xcode Command Line Tools"))
        );
        assert!(m.iter().any(|m| m.tool == "node (Node.js 22 or later)"));
        assert!(m.iter().any(|m| m.tool == "/usr/bin/unzip"));
        assert_eq!(m.last().unwrap().hint, "see https://brew.sh");
        assert_eq!(
            m.iter()
                .filter(|m| m.hint == "`brew install mingw-w64`")
                .count(),
            5
        );
    }

    /// The preflight on this Mac, as `cargo xtask release` runs it. By hand only, on a machine
    /// meant to cut releases:
    /// `cargo nextest run -p xtask --run-ignored only -E 'test(release_preflight_on_this_mac)'`.
    #[test]
    #[ignore = "depends on the tools and the mingw-w64 runtime notices on this Mac"]
    fn release_preflight_on_this_mac() {
        let missing = missing_tools(&SystemProbe);
        for m in &missing {
            eprintln!("missing {}: {}", m.tool, m.hint);
        }
        assert_eq!(missing, Vec::new());
        // The runtime notices, as the release's preflight asks for them.
        let r = release_runtime_notice().unwrap();
        eprintln!("runtime notices: {}", r.file);
    }

    #[test]
    fn release_reads_node_s_major_version() {
        assert_eq!(node_major("v24.15.0\n"), Some(24));
        assert_eq!(node_major("v22.0.0"), Some(22));
        assert_eq!(node_major("24.1"), None);
        assert_eq!(node_major(""), None);
    }

    #[test]
    fn release_detects_macho_files() {
        let tmp = tempfile::tempdir().unwrap();
        let text = tmp.path().join("t.txt");
        std::fs::write(&text, "#!/bin/sh\necho hi\n").unwrap();
        let class = tmp.path().join("A.class");
        std::fs::write(&class, [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52]).unwrap();
        assert!(is_macho(Path::new("/usr/bin/true")));
        assert!(!is_macho(&text));
        assert!(!is_macho(&class));
        assert!(!is_macho(&tmp.path().join("missing")));
    }

    #[test]
    fn release_counts_home_in_mach_o_files_only() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path());
        let needle = fake_home();
        assert_eq!(home_hits(&app, &needle).unwrap(), Vec::new());
        // A Mach-O header, then two panic locations under the fake home.
        let mut leaky = std::fs::read("/usr/bin/true").unwrap();
        leaky.extend_from_slice(b"\0/Users/wintomac-release-test-home/.cargo/registry/src/a.rs\0");
        leaky.extend_from_slice(b"/Users/wintomac-release-test-home/.rustup/x.rs\0");
        std::fs::write(app.join("Contents/MacOS/wtm-dyld-exec"), &leaky).unwrap();
        // A text resource with the same path is not code, and is not counted.
        std::fs::write(
            app.join("Contents/Resources/notes.txt"),
            "/Users/wintomac-release-test-home",
        )
        .unwrap();
        let hits = home_hits(&app, &needle).unwrap();
        assert_eq!(hits, [(app.join("Contents/MacOS/wtm-dyld-exec"), 2)]);
        assert_eq!(count(b"aaaa", b"aa"), 2);
        assert_eq!(count(b"a", b"aa"), 0);
        assert_eq!(count(b"abc", b""), 0);
    }

    #[test]
    fn release_signs_inside_out() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path());
        let order = signing_order(&app).unwrap();
        let rel: Vec<(String, Option<String>)> = order
            .iter()
            .map(|(p, id)| {
                (
                    p.strip_prefix(&app).unwrap().display().to_string(),
                    id.clone(),
                )
            })
            .collect();
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(
            rel,
            vec![
                (
                    "Contents/MacOS/wintomac-stub".into(),
                    s("io.github.dsgallups.jmac.wintomac-stub")
                ),
                (
                    "Contents/MacOS/wtm-dyld-exec".into(),
                    s("io.github.dsgallups.jmac.wtm-dyld-exec")
                ),
                // The helper's executable is covered by the helper bundle's signature, and the
                // app's own executable by the app's (signed last, outside this list).
                ("Contents/Resources/Helper.app".into(), None),
            ]
        );
    }

    #[test]
    fn release_recognises_appledouble_entries() {
        let e = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let clean = e(&[
            "jmac.app/",
            "jmac.app/Contents/MacOS/wintomac-app",
            "jmac.app/Contents/Resources/testapps/media/clip.mp4",
            "jmac.app/Contents/Resources/a._b",
        ]);
        assert!(appledouble_entries(&clean).is_empty());
        let dirty = e(&[
            "jmac.app/Contents/MacOS/._wintomac-app",
            "__MACOSX/jmac.app/._Contents",
            "._jmac.app",
        ]);
        assert_eq!(appledouble_entries(&dirty).len(), 3);
    }

    /// WP-4.5.10: a release bundle is jmac (`io.github.dsgallups.jmac`, named jmac) and its main
    /// executable is `wintomac-app`; an executable named like the CLI (`jmac`, `wintomac`,
    /// `wintomac-cli`) is refused, since opening the app would then start the CLI.
    #[test]
    fn release_checks_the_app_is_jmac_and_its_executable_is_no_cli_name() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = |id: &str, name: &str, shown: Option<&str>, exe: &str| {
            let app = tmp.path().join(format!("{id}-{name}-{exe}/jmac.app"));
            std::fs::create_dir_all(app.join("Contents")).unwrap();
            let shown = shown
                .map(|d| format!("<key>CFBundleDisplayName</key><string>{d}</string>"))
                .unwrap_or_default();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>{name}</string>{shown}
<key>CFBundleExecutable</key><string>{exe}</string>
</dict></plist>"#
                ),
            )
            .unwrap();
            app
        };
        assert_eq!(APP_EXE, "wintomac-app");
        assert!(!CLI_NAMES.contains(&APP_EXE));
        check_app_identity(&bundle(ID_PREFIX, "jmac", None, "wintomac-app")).unwrap();
        check_app_identity(&bundle(ID_PREFIX, "jmac", Some("jmac"), "wintomac-app")).unwrap();
        for exe in CLI_NAMES {
            let e = check_app_identity(&bundle(ID_PREFIX, "jmac", None, exe)).unwrap_err();
            assert!(format!("{e:#}").contains("is the CLI"), "{exe}: {e:#}");
        }
        let old = bundle(
            "io.github.dsgallups.wintomac",
            "wintomac",
            None,
            "wintomac-app",
        );
        let e = format!("{:#}", check_app_identity(&old).unwrap_err());
        assert!(e.contains("CFBundleIdentifier"), "{e}");
        assert!(e.contains("CFBundleName"), "{e}");
        let e = check_app_identity(&bundle(ID_PREFIX, "jmac", Some("wintomac"), "wintomac-app"))
            .unwrap_err();
        assert!(format!("{e:#}").contains("CFBundleDisplayName"), "{e:#}");
        let e = check_app_identity(&bundle(ID_PREFIX, "jmac", None, "other")).unwrap_err();
        assert!(format!("{e:#}").contains("not wintomac-app"), "{e:#}");
    }

    /// WP-4.5.2: the Rosetta helper in `Contents/Helpers` is signed as a nested bundle before the
    /// app (its program by the helper's own signature), and the release checks it is x86_64 only.
    #[test]
    fn release_signs_the_rosetta_helper_and_checks_its_architecture() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("jmac.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            plist("io.github.dsgallups.wintomac.release-test", "wintomac-app"),
        )
        .unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/wintomac-app")).unwrap();
        assert!(check_rosetta_helper(&app).is_err(), "no helper");
        let helper = app.join(ROSETTA_HELPER);
        std::fs::create_dir_all(helper.join("Contents/MacOS")).unwrap();
        std::fs::write(
            helper.join("Contents/Info.plist"),
            plist("io.github.dsgallups.jmac.rosetta-helper", "jmac-rosetta"),
        )
        .unwrap();
        let exe = helper.join("Contents/MacOS/jmac-rosetta");
        // `/usr/bin/true` is not x86_64 only (universal today, arm64e only once macOS drops its
        // Intel slices): refused.
        std::fs::copy("/usr/bin/true", &exe).unwrap();
        assert!(check_rosetta_helper(&app).is_err(), "a universal helper");
        let order = signing_order(&app).unwrap();
        assert_eq!(order, vec![(helper.clone(), None)], "{order:?}");
        // A thin x86_64 program passes: built as `build-rosetta-helper.mjs` builds the helper
        // (`cc -arch x86_64`), not cut from a system program, which may lose its x86_64 slice.
        let main_c = tmp.path().join("main.c");
        std::fs::write(&main_c, "int main(void) { return 0; }\n").unwrap();
        let thin = tmp.path().join("thin");
        let c = util::run_capture(
            Command::new("/usr/bin/cc")
                .args(["-arch", "x86_64", "-mmacosx-version-min=15.0", "-Os", "-o"])
                .arg(&thin)
                .arg(&main_c),
            TOOL_DEADLINE,
        );
        match c {
            Ok(c) if c.status.success() => {}
            other => {
                eprintln!(
                    "skipped: no x86_64 program could be built here (`cc -arch x86_64`: \
                     {other:?}); the helper's x86_64 check and signing are not covered"
                );
                return;
            }
        }
        std::fs::copy(&thin, &exe).unwrap();
        check_rosetta_helper(&app).unwrap();
        // The `$HOME` scan covers the helper's program: one that holds the builder's home folder
        // gets no zip.
        let mut leaky = std::fs::read(&thin).unwrap();
        leaky.extend_from_slice(b"\0/Users/wintomac-release-test-home/helper.c\0");
        std::fs::write(&exe, &leaky).unwrap();
        assert_eq!(
            home_hits(&app, &fake_home()).unwrap(),
            [(exe.clone(), 1)],
            "the helper's program is scanned"
        );
        let e = package(&app, &tmp.path().join("leaky"), "0.1.0", &fake_home()).unwrap_err();
        let msg = format!("{e:#}");
        assert!(
            msg.contains("Contents/Helpers/jmac-rosetta.app/Contents/MacOS/jmac-rosetta (1)"),
            "{msg}"
        );
        std::fs::copy(&thin, &exe).unwrap();
        // Signed inside-out with it, the app passes `codesign --verify --deep --strict`.
        let p = package(&app, &tmp.path().join("dist"), "0.1.0", &fake_home()).unwrap();
        check_rosetta_helper(&p.app).unwrap();
        let id = util::run_capture(
            Command::new("/usr/bin/codesign")
                .args(["-d", "--verbose=2"])
                .arg(p.app.join(ROSETTA_HELPER)),
            TOOL_DEADLINE,
        )
        .unwrap();
        assert!(
            id.stderr
                .contains("Identifier=io.github.dsgallups.jmac.rosetta-helper"),
            "{}",
            id.stderr
        );
    }

    /// The whole packaging on a fake app: signed inside-out, `--deep --strict` clean, zipped
    /// without AppleDouble entries, `SHA256SUMS` checks, and the copy that `/usr/bin/unzip` and
    /// that `ditto -x -k` extract both verify strictly (G23).
    #[test]
    fn release_package_signs_verifies_zips_and_sums() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(&tmp.path().join("built"));
        let out = tmp.path().join("dist");
        let p = package(&app, &out, "0.1.0", &fake_home()).unwrap();
        assert_eq!(p.zip, out.join("jmac-0.1.0-arm64.zip"));
        assert!(p.size > 0);
        assert!(!out.join(".unzip-check").exists());
        let sums = std::fs::read_to_string(&p.sums).unwrap();
        assert_eq!(sums, format!("{}  jmac-0.1.0-arm64.zip\n", p.sha256));
        assert_eq!(sha256(&p.zip).unwrap(), p.sha256);
        let id = util::run_capture(
            Command::new("/usr/bin/codesign")
                .args(["-d", "--verbose=2"])
                .arg(p.app.join("Contents/MacOS/wtm-dyld-exec")),
            TOOL_DEADLINE,
        )
        .unwrap();
        assert!(
            id.stderr
                .contains("Identifier=io.github.dsgallups.jmac.wtm-dyld-exec"),
            "{}",
            id.stderr
        );
        // No `._*` entry and no `__MACOSX/`, though the staged notes.txt has an attribute.
        let entries = zip_entries(&p.zip).unwrap();
        assert!(
            entries
                .iter()
                .any(|e| e.ends_with("Contents/Resources/notes.txt"))
        );
        assert_eq!(appledouble_entries(&entries), Vec::<&str>::new());
        for (how, extract) in [
            ("unzip", &["/usr/bin/unzip", "-q", "ZIP", "-d", "DIR"][..]),
            ("ditto", &["/usr/bin/ditto", "-x", "-k", "ZIP", "DIR"][..]),
        ] {
            let dir = tmp.path().join(format!("unpacked-{how}"));
            std::fs::create_dir_all(&dir).unwrap();
            let args: Vec<&OsStr> = extract[1..]
                .iter()
                .map(|a| match *a {
                    "ZIP" => p.zip.as_os_str(),
                    "DIR" => dir.as_os_str(),
                    a => OsStr::new(a),
                })
                .collect();
            tool(extract[0], &args).unwrap();
            let copy = dir.join("jmac.app");
            assert!(
                copy.join("Contents/Resources/Helper.app/Contents/MacOS/helper")
                    .is_file(),
                "{how}"
            );
            assert!(!dir.join("__MACOSX").exists(), "{how}");
            tool(
                "/usr/bin/codesign",
                &[
                    "--verify".as_ref(),
                    "--deep".as_ref(),
                    "--strict".as_ref(),
                    copy.as_os_str(),
                ],
            )
            .unwrap_or_else(|e| panic!("{how}: {e:#}"));
        }
        // Packaging again replaces the staged copy and the zip.
        let again = package(&app, &out, "0.1.0", &fake_home()).unwrap();
        assert_eq!(again.zip, p.zip);
    }

    /// `cargo xtask release`'s checks and packaging on the bundle a plain
    /// `npm --prefix app run tauri build -- --bundles app` left, into a temporary folder (nothing
    /// is published, and the release steps before packaging do not run). By hand only:
    /// `cargo nextest run -p xtask --run-ignored only -E 'test(release_package_the_built_bundle)'`.
    #[test]
    #[ignore = "needs a bundle built with `npm --prefix app run tauri build -- --bundles app`"]
    fn release_package_the_built_bundle() {
        let root = util::repo_root();
        let built = target_dir().unwrap().join("release/bundle/macos/jmac.app");
        assert!(built.is_dir(), "{} is not built", built.display());
        check_app_identity(&built).unwrap();
        let licence = std::fs::read(root.join("LICENSE")).unwrap();
        check_bundle_contents(&built, &licence, &canary_set(&root).unwrap()).unwrap();
        check_rosetta_helper(&built).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let version = workspace_version(&root).unwrap();
        let p = package(&built, tmp.path(), &version, &home_needles().unwrap()).unwrap();
        check_app_identity(&p.app).unwrap();
        check_rosetta_helper(&p.app).unwrap();
        assert_eq!(
            p.zip.file_name().and_then(OsStr::to_str),
            Some(format!("jmac-{version}-arm64.zip").as_str())
        );
        let entries = zip_entries(&p.zip).unwrap();
        assert_eq!(appledouble_entries(&entries), Vec::<&str>::new());
        eprintln!(
            "packaged: {} entries, {} bytes, sha256 {}",
            entries.len(),
            p.size,
            p.sha256
        );
    }

    /// A bundle whose Mach-O files still hold the builder's home folder never gets a zip (G28).
    #[test]
    fn release_package_refuses_a_bundle_that_holds_home() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(&tmp.path().join("built"));
        let mut leaky = std::fs::read("/usr/bin/true").unwrap();
        leaky.extend_from_slice(b"/Users/wintomac-release-test-home/.cargo/registry/src/x.rs");
        std::fs::write(app.join("Contents/MacOS/wintomac-app"), &leaky).unwrap();
        let out = tmp.path().join("dist");
        let e = package(&app, &out, "0.1.0", &fake_home()).unwrap_err();
        let msg = format!("{e:#}");
        assert!(msg.contains("Contents/MacOS/wintomac-app (1)"), "{msg}");
        assert!(!msg.contains("wintomac-release-test-home"), "{msg}");
        assert!(!out.join("jmac-0.1.0-arm64.zip").exists());
    }

    fn canary_fixture() -> bundle_contents::Canaries {
        bundle_contents::Canaries {
            exes: vec!["hello64.exe".into(), "vktri32.exe".into()],
            media: vec!["clip.mp4".into(), "COPYING".into()],
        }
    }

    fn fill_testapps(dir: &Path, set: &bundle_contents::Canaries) {
        for (sub, files) in [("bin", &set.exes), ("media", &set.media)] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            for f in files {
                std::fs::write(dir.join(sub).join(f), f).unwrap();
            }
        }
    }

    #[test]
    fn release_copies_exactly_the_canary_set() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("testapps");
        let set = canary_fixture();
        fill_testapps(&src, &set);
        std::fs::write(src.join("bin/stale.exe"), "old").unwrap();
        std::fs::write(src.join("media/mkclip.sh"), "#!/bin/sh").unwrap();
        let shipped = tmp.path().join("resources/testapps");
        std::fs::create_dir_all(&shipped).unwrap();
        std::fs::write(shipped.join("README.txt"), "a debug build's note").unwrap();
        assert_eq!(copy_canaries(&src, &shipped, &set).unwrap(), 4);
        let mut found: Vec<String> = Vec::new();
        for sub in ["bin", "media"] {
            for e in std::fs::read_dir(shipped.join(sub)).unwrap() {
                found.push(format!(
                    "{sub}/{}",
                    e.unwrap().file_name().to_string_lossy()
                ));
            }
        }
        found.sort();
        assert_eq!(
            found,
            [
                "bin/hello64.exe",
                "bin/vktri32.exe",
                "media/COPYING",
                "media/clip.mp4"
            ]
        );
        assert!(!shipped.join("README.txt").exists());
        // A missing canary stops the copy and leaves what was there.
        std::fs::remove_file(src.join("bin/vktri32.exe")).unwrap();
        let e = copy_canaries(&src, &shipped, &set).unwrap_err();
        assert!(format!("{e:#}").contains("bin/vktri32.exe"), "{e:#}");
        assert!(shipped.join("bin/vktri32.exe").is_file());
    }

    #[test]
    fn release_checks_what_the_bundle_ships() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path());
        let res = app.join("Contents/Resources");
        let set = canary_fixture();
        let licence = b"GNU GENERAL PUBLIC LICENSE".as_slice();
        let e = check_bundle_contents(&app, licence, &set).unwrap_err();
        let msg = format!("{e:#}");
        assert!(msg.contains("LICENSE is missing"), "{msg}");
        assert!(msg.contains("THIRD-PARTY-NOTICES.txt is missing"), "{msg}");
        assert!(msg.contains("testapps lacks bin/hello64.exe"), "{msg}");
        std::fs::write(res.join("LICENSE"), licence).unwrap();
        std::fs::write(
            res.join("THIRD-PARTY-NOTICES.txt"),
            "jmac third-party notices\n",
        )
        .unwrap();
        fill_testapps(&res.join("testapps"), &set);
        check_bundle_contents(&app, licence, &set).unwrap();
        // The Rosetta helper (WP-4.5.2) is part of a release, not a leftover.
        let helper = app.join(ROSETTA_HELPER).join("Contents/MacOS");
        std::fs::create_dir_all(&helper).unwrap();
        std::fs::copy("/usr/bin/true", helper.join("jmac-rosetta")).unwrap();
        check_bundle_contents(&app, licence, &set).unwrap();
        for leftover in [
            "Contents/MacOS/wtm-keyhelper",
            "Contents/Resources/testapps/README.txt",
            "Contents/Resources/testapps/media/mkclip.sh",
        ] {
            std::fs::write(app.join(leftover), "x").unwrap();
            let e = check_bundle_contents(&app, licence, &set).unwrap_err();
            assert!(format!("{e:#}").contains(leftover), "{e:#}");
            std::fs::remove_file(app.join(leftover)).unwrap();
        }
        std::fs::write(
            res.join("THIRD-PARTY-NOTICES.txt"),
            format!("{}\n", bundle_contents::NOTICES_PLACEHOLDER),
        )
        .unwrap();
        assert!(check_bundle_contents(&app, licence, &set).is_err());
    }

    /// A small dependency graph: the app needs alpha, alpha needs beta; gamma is only a build
    /// dependency and delta only a dev dependency, so neither ships.
    #[test]
    fn release_lists_the_crates_that_ship_with_their_texts() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg_dir = |name: &str, files: &[(&str, &str)]| {
            let d = tmp.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("Cargo.toml"), "").unwrap();
            for (f, t) in files {
                if let Some(parent) = Path::new(f).parent() {
                    std::fs::create_dir_all(d.join(parent)).unwrap();
                }
                std::fs::write(d.join(f), t).unwrap();
            }
            d.join("Cargo.toml").display().to_string()
        };
        let app = pkg_dir("app", &[]);
        let alpha = pkg_dir("alpha", &[("LICENSE-MIT", "MIT text"), ("README.md", "no")]);
        let beta = pkg_dir(
            "beta",
            &[
                ("LICENSE-APACHE", "Apache text"),
                ("LICENSES/Unicode-3.0.txt", "U"),
            ],
        );
        let gamma = pkg_dir("gamma", &[]);
        let delta = pkg_dir("delta", &[]);
        let node = |id: &str, deps: &[(&str, &str)]| {
            serde_json::json!({
                "id": id,
                "deps": deps.iter().map(|(pkg, kind)| serde_json::json!({
                    "pkg": pkg,
                    "dep_kinds": [{"kind": if *kind == "normal" { Value::Null } else { Value::from(*kind) }, "target": null}]
                })).collect::<Vec<_>>()
            })
        };
        let meta = serde_json::json!({
            "packages": [
                {"id": "app", "name": "wintomac-app", "version": "0.1.0", "license": "GPL-3.0-or-later", "manifest_path": app},
                {"id": "a", "name": "alpha", "version": "1.0.0", "license": "MIT", "repository": "https://example.invalid/alpha", "manifest_path": alpha},
                {"id": "b", "name": "beta", "version": "2.0.0", "license": "Apache-2.0", "manifest_path": beta},
                {"id": "c", "name": "gamma", "version": "1.0.0", "license": "MIT", "manifest_path": gamma},
                {"id": "d", "name": "delta", "version": "1.0.0", "license": "MIT", "manifest_path": delta},
            ],
            "workspace_members": ["app"],
            "resolve": {"nodes": [
                node("app", &[("a", "normal"), ("c", "build"), ("d", "dev")]),
                node("a", &[("b", "normal")]),
                node("b", &[]),
                node("c", &[]),
                node("d", &[]),
            ]},
        });
        let crates = rust_crates(&meta, &["wintomac-app".to_owned()]).unwrap();
        let names: Vec<&str> = crates.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["alpha", "beta"]);
        assert_eq!(
            crates[0].texts,
            [("LICENSE-MIT".to_owned(), "MIT text".to_owned())]
        );
        assert_eq!(
            crates[1].texts,
            [
                ("LICENSE-APACHE".to_owned(), "Apache text".to_owned()),
                ("LICENSES/Unicode-3.0.txt".to_owned(), "U".to_owned())
            ]
        );
        assert!(rust_crates(&meta, &["nothing".to_owned()]).is_err());
    }

    /// The production dependencies and the frontend runtime, resolved the way Node resolves
    /// them (a nested copy wins over the top-level one); development tools do not ship.
    #[test]
    fn release_lists_the_npm_packages_that_ship() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path();
        let lock = serde_json::json!({
            "lockfileVersion": 3,
            "packages": {
                "": {"dependencies": {"@tauri-apps/api": "2"}, "devDependencies": {"svelte": "5", "vite": "8"}},
                "node_modules/@tauri-apps/api": {"version": "2.12.4", "license": "Apache-2.0 OR MIT"},
                "node_modules/svelte": {"version": "5.57.3", "license": "MIT", "dev": true, "dependencies": {"clsx": "^2"}},
                "node_modules/svelte/node_modules/clsx": {"version": "2.1.1", "license": "MIT", "dev": true},
                "node_modules/clsx": {"version": "1.0.0", "license": "MIT", "dev": true},
                "node_modules/@sveltejs/kit": {"version": "3.1.1", "license": "MIT", "dev": true, "peerDependencies": {"vite": "8"}},
                "node_modules/vite": {"version": "8.3.5", "license": "MIT", "dev": true},
            }
        });
        assert!(npm_packages(app, &lock).is_err(), "no node_modules yet");
        let module = |path: &str, files: &[(&str, &str)], manifest: &str| {
            let d = app.join(path);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("package.json"), manifest).unwrap();
            for (f, t) in files {
                std::fs::write(d.join(f), t).unwrap();
            }
        };
        module(
            "node_modules/@tauri-apps/api",
            &[("LICENSE_MIT", "mit"), ("LICENSE_APACHE-2.0", "apache")],
            r#"{"name":"@tauri-apps/api","repository":{"type":"git","url":"https://example.invalid/tauri"}}"#,
        );
        module(
            "node_modules/svelte",
            &[("LICENSE.md", "svelte mit")],
            r#"{"name":"svelte"}"#,
        );
        module(
            "node_modules/svelte/node_modules/clsx",
            &[("license", "clsx mit")],
            r#"{"name":"clsx"}"#,
        );
        module(
            "node_modules/@sveltejs/kit",
            &[],
            r#"{"name":"@sveltejs/kit","repository":"https://example.invalid/kit"}"#,
        );
        let list = npm_packages(app, &lock).unwrap();
        let shown: Vec<(&str, &str)> = list
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("@sveltejs/kit", "3.1.1"),
                ("@tauri-apps/api", "2.12.4"),
                ("clsx", "2.1.1"),
                ("svelte", "5.57.3")
            ]
        );
        assert_eq!(
            list[1].repository.as_deref(),
            Some("https://example.invalid/tauri")
        );
        assert_eq!(list[1].texts.len(), 2);
        assert_eq!(
            list[0].repository.as_deref(),
            Some("https://example.invalid/kit")
        );
        assert_eq!(npm_name("node_modules/a/node_modules/@s/b"), "@s/b");
    }

    #[test]
    fn release_notices_print_each_text_once() {
        let tp = |name: &str, licence: Option<&str>, texts: &[(&str, &str)]| ThirdParty {
            name: name.into(),
            version: "1.0.0".into(),
            licence: licence.map(str::to_owned),
            repository: Some(format!("https://example.invalid/{name}")),
            texts: texts
                .iter()
                .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
                .collect(),
            ..ThirdParty::default()
        };
        let apache = "Apache License\nVersion 2.0\n";
        let rust = [
            tp(
                "alpha",
                Some("MIT OR Apache-2.0"),
                &[
                    ("LICENSE-APACHE", apache),
                    ("LICENSE-MIT", "Copyright alpha"),
                ],
            ),
            tp("beta", Some("Apache-2.0"), &[("LICENSE", apache)]),
            tp("gamma", None, &[]),
        ];
        let npm = [tp(
            "svelte",
            Some("MIT"),
            &[("LICENSE.md", "Copyright svelte")],
        )];
        let runtime = ThirdParty {
            notes: vec!["copyright: The Rust Project Developers".into()],
            ..tp(
                "std",
                Some("MIT OR Apache-2.0"),
                &[("Apache-2.0.txt", apache)],
            )
        };
        let supplied = ThirdParty {
            supplied: true,
            ..tp("delta", Some("MIT"), &[("MIT", "Copyright (c) Delta")])
        };
        let npm = [npm[0].clone(), supplied];
        let shipped = ["wintomac-app".to_owned(), "wintomac-stub".to_owned()];
        let (text, n) = render_notices("0.4.0", &shipped, &rust, &npm, &[runtime]);
        assert_eq!(n, 4);
        assert!(text.starts_with("jmac third-party notices\n========================\n"));
        assert!(!text.starts_with(bundle_contents::NOTICES_PLACEHOLDER));
        assert!(text.contains("jmac 0.4.0 is free software, licensed under GPL-3.0-or-later"));
        assert!(text.contains("Rust crates compiled into wintomac-app, wintomac-stub (3)"));
        assert!(text.contains("npm packages in the app's window (2)"));
        assert!(text.contains("Compiler runtime libraries in the shipped programs (1)"));
        assert!(text.contains("std 1.0.0\n  licence: MIT OR Apache-2.0\n  repository: https://example.invalid/std\n  copyright: The Rust Project Developers\n  files: Apache-2.0.txt [1]\n"));
        assert!(text.contains(&format!("delta 1.0.0\n  licence: MIT\n  repository: https://example.invalid/delta\n  files: MIT [4] ({SUPPLIED})\n")));
        assert!(text.contains("alpha 1.0.0\n  licence: MIT OR Apache-2.0\n  repository: https://example.invalid/alpha\n  files: LICENSE-APACHE [1], LICENSE-MIT [2]\n"));
        assert!(text.contains("beta 1.0.0\n  licence: Apache-2.0\n  repository: https://example.invalid/beta\n  files: LICENSE [1]\n"));
        assert!(text.contains("gamma 1.0.0\n  licence: not declared\n  repository: https://example.invalid/gamma\n  files: none in the published package\n"));
        assert!(text.contains(
            "[1] shipped by alpha 1.0.0, beta 1.0.0, std 1.0.0\n\nApache License\nVersion 2.0\n"
        ));
        assert!(text.contains("[3] shipped by svelte 1.0.0\n\nCopyright svelte\n"));
        assert!(text.contains("[4] shipped by delta 1.0.0\n\nCopyright (c) Delta\n"));
        assert_eq!(text.matches("Apache License").count(), 1);
    }

    /// The Rust toolchain's SPDX texts, as `share/doc/rust/licenses` holds them (shortened).
    fn fake_licences(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        for (file, text) in [
            (
                "MIT.txt",
                "MIT License\n\nCopyright (c) <year> <copyright holders>\n\nPermission is hereby granted\n",
            ),
            (
                "BSD-2-Clause.txt",
                "Copyright (c) <year> <owner> \n\nRedistribution and use\n",
            ),
            (
                "ISC.txt",
                "ISC License\n\n<copyright notice>\n\nPermission to use\n",
            ),
            (
                "Apache-2.0.txt",
                "Apache License\nVersion 2.0, January 2004\n",
            ),
            ("Unicode-3.0.txt", "UNICODE LICENSE V3\n"),
            ("GCC-exception-3.1.txt", "GCC RUNTIME LIBRARY EXCEPTION\n"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
    }

    /// A package that ships no licence file gets the standard text of the licence it declares:
    /// an `OR` choice prefers Apache-2.0, copied byte for byte from `log`; MIT and BSD templates
    /// name the declared authors; a licence with no source stops the notices.
    #[test]
    fn release_supplies_the_standard_text_of_a_package_that_ships_none() {
        let tmp = tempfile::tempdir().unwrap();
        let licences = tmp.path().join("licenses");
        fake_licences(&licences);
        let tp = |name: &str, licence: &str, authors: &[&str], texts: &[(&str, &str)]| ThirdParty {
            name: name.into(),
            version: "1.0.0".into(),
            licence: Some(licence.into()),
            authors: authors.iter().map(|a| (*a).to_owned()).collect(),
            texts: texts
                .iter()
                .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
                .collect(),
            ..ThirdParty::default()
        };
        let apache = "                                 Apache License\n";
        let mpl = "Mozilla Public License Version 2.0\n";
        let bsd3 =
            "BSD 3-Clause License\n\nCopyright (c) 2026, Someone Else\n\n3. Neither the name\n";
        let mut rust = vec![
            tp(
                "log",
                "MIT OR Apache-2.0",
                &[],
                &[("LICENSE-APACHE", apache), ("LICENSE-MIT", "m")],
            ),
            tp("cssparser", "MPL-2.0", &[], &[("LICENSE", mpl)]),
            tp("zstd", "BSD-3-Clause", &[], &[("LICENSE", bsd3)]),
            tp("objc2", "MIT", &["Mads Marquart"], &[]),
            tp("objc2-app-kit", "Zlib OR Apache-2.0 OR MIT", &[], &[]),
            tp("mac-notification-sys", "MIT/Apache-2.0", &["A", "B"], &[]),
            tp("objc2-foundation", "MIT", &[], &[]),
            tp("Inflector", "BSD-2-Clause", &["Josh Teeter"], &[]),
            tp("alloc-stdlib", "BSD-3-Clause", &["Daniel Reiter Horn"], &[]),
            tp(
                "selectors",
                "MPL-2.0",
                &["The Servo Project Developers"],
                &[],
            ),
        ];
        let mut npm = vec![tp("sirv", "MIT", &["Luke Edwards"], &[])];
        supply_standard_texts(&mut rust, &mut npm, &licences).unwrap();
        let get = |list: &[ThirdParty], name: &str| {
            let p = list.iter().find(|p| p.name == name).unwrap().clone();
            assert_eq!(p.texts.len(), 1, "{name}");
            (p.supplied, p.texts[0].0.clone(), p.texts[0].1.clone())
        };
        assert!(!rust[0].supplied, "a package with a licence file keeps it");
        assert_eq!(rust[0].texts.len(), 2);
        let mit = |holder: &str| {
            format!("MIT License\n\nCopyright (c) {holder}\n\nPermission is hereby granted\n")
        };
        assert_eq!(
            get(&rust, "objc2"),
            (true, "MIT".into(), mit("Mads Marquart"))
        );
        assert_eq!(
            get(&rust, "objc2-foundation"),
            (true, "MIT".into(), mit("the objc2-foundation authors"))
        );
        for name in ["objc2-app-kit", "mac-notification-sys"] {
            assert_eq!(get(&rust, name), (true, "Apache-2.0".into(), apache.into()));
        }
        assert_eq!(
            get(&rust, "Inflector"),
            (
                true,
                "BSD-2-Clause".into(),
                "Copyright (c) Josh Teeter \n\nRedistribution and use\n".into()
            )
        );
        assert_eq!(
            get(&rust, "alloc-stdlib"),
            (
                true,
                "BSD-3-Clause".into(),
                "BSD 3-Clause License\n\nCopyright (c) Daniel Reiter Horn\n\n3. Neither the name\n"
                    .into()
            )
        );
        assert_eq!(
            get(&rust, "selectors"),
            (true, "MPL-2.0".into(), mpl.into())
        );
        assert_eq!(get(&npm, "sirv"), (true, "MIT".into(), mit("Luke Edwards")));
        // The choice, alone.
        assert_eq!(standard_choice("ISC").map(|c| c.0), Some("ISC"));
        assert_eq!(
            standard_choice("Apache-2.0 / MIT").map(|c| c.0),
            Some("Apache-2.0")
        );
        assert_eq!(
            standard_choice("Apache-2.0 WITH LLVM-exception OR MIT").map(|c| c.0),
            Some("MIT")
        );
        assert_eq!(
            standard_choice("MIT AND ISC OR BSD-2-Clause").map(|c| c.0),
            Some("BSD-2-Clause")
        );
        for none in [
            "Zlib",
            "MIT AND BSD-3-Clause",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "Apache-2.0 WITH LLVM-exception",
            "",
        ] {
            assert_eq!(standard_choice(none), None, "{none}");
        }
        // No source: the notices stop, naming the package and its licence.
        for licence in ["Zlib", "CC0-1.0"] {
            let mut bad = vec![tp("zlibbed", licence, &[], &[])];
            let e = supply_standard_texts(&mut bad, &mut [], &licences).unwrap_err();
            let msg = format!("{e:#}");
            assert!(
                msg.contains("zlibbed 1.0.0") && msg.contains(licence),
                "{msg}"
            );
        }
        // A source crate that left the closure stops them too.
        let mut orphan = vec![tp("x", "Apache-2.0", &[], &[])];
        let e = supply_standard_texts(&mut orphan, &mut [], &licences).unwrap_err();
        assert!(format!("{e:#}").contains("no crate log"), "{e:#}");
        assert_eq!(
            author_name("Josh Teeter<j@example.invalid>").as_deref(),
            Some("Josh Teeter")
        );
        assert_eq!(
            author_name("Luke Edwards <l@example.invalid> (https://example.invalid)").as_deref(),
            Some("Luke Edwards")
        );
        assert_eq!(author_name(" <only@example.invalid>"), None);
    }

    /// The fixed entries: the Rust standard library from the toolchain's texts, and mingw-w64's
    /// runtime, winpthreads and libgcc from a mingw-w64 install laid out as Homebrew's.
    #[test]
    fn release_lists_the_compiler_runtimes_with_their_texts() {
        let tmp = tempfile::tempdir().unwrap();
        let licences = tmp.path().join("licenses");
        fake_licences(&licences);
        let std_entry = rust_std(&licences, "1.99.1").unwrap();
        assert_eq!(std_entry.version, "1.99.1");
        assert_eq!(
            std_entry.licence.as_deref(),
            Some("(MIT OR Apache-2.0) AND Unicode-3.0")
        );
        assert_eq!(std_entry.notes[0], format!("copyright: {RUST_COPYRIGHT}"));
        let files: Vec<&str> = std_entry.texts.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(
            files,
            [
                "share/doc/rust/licenses/MIT.txt",
                "share/doc/rust/licenses/Apache-2.0.txt",
                "share/doc/rust/licenses/Unicode-3.0.txt"
            ]
        );
        assert!(
            std_entry.texts[0]
                .1
                .contains("Copyright (c) The Rust Project Developers\n")
        );
        assert!(!std_entry.supplied);

        let cellar = tmp.path().join("Cellar/mingw-w64/14.0.0_3");
        let include = cellar.join("toolchain-x86_64/x86_64-w64-mingw32/include");
        std::fs::create_dir_all(&include).unwrap();
        let copying = "this Software is provided under the Zope Public License (ZPL) Version 2.1.\n\nCopyright (c) 2009 - 2013 by the mingw-w64 project\n";
        std::fs::write(cellar.join("COPYING"), copying).unwrap();
        std::fs::write(
            include.join("_mingw_mac.h"),
            "#define __MINGW64_VERSION_MAJOR 14\n#define __MINGW64_VERSION_MINOR 0\n#define __MINGW64_VERSION_BUGFIX 0\n",
        )
        .unwrap();
        let licence = "/*\n   Copyright (c) 2011-2016 mingw-w64 project\n\n   Permission is hereby granted\n*/\n\n/*\n * (C) 2010 Lockless Inc.\n */\n";
        std::fs::write(
            include.join("pthread.h"),
            format!("{licence}#ifndef WIN_PTHREADS_H\n#define WIN_PTHREADS_H\n"),
        )
        .unwrap();
        let mut m = Mingw {
            copying: cellar.join("COPYING"),
            include: include.clone(),
            version: mingw_version(&include).unwrap(),
            gcc: "16.2.0".into(),
            runtime: Some(RuntimeNotice {
                file: RUNTIME_NOTICE.into(),
                text: RUNTIME_FIXTURE.into(),
            }),
        };
        let list = mingw_entries(&m, &licences).unwrap();
        let shown: Vec<(&str, &str, &str)> = list
            .iter()
            .map(|p| {
                (
                    p.name.as_str(),
                    p.version.as_str(),
                    p.licence.as_deref().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "mingw-w64 runtime (CRT)",
                    "14.0.0",
                    "ZPL-2.1 (parts public domain, BSD or LGPL; see COPYING and \
                     COPYING.MinGW-w64-runtime.txt)"
                ),
                ("winpthreads (mingw-w64)", "14.0.0", "MIT AND BSD-3-Clause"),
                (
                    "libgcc (the GCC runtime library)",
                    "16.2.0",
                    "GPL-3.0-or-later WITH GCC-exception-3.1"
                ),
            ]
        );
        assert_eq!(
            list[0].texts,
            [
                ("COPYING".to_owned(), copying.to_owned()),
                (RUNTIME_NOTICE.to_owned(), RUNTIME_FIXTURE.to_owned())
            ]
        );
        assert_eq!(list[0].notes.len(), 1);
        assert_eq!(
            list[1].texts,
            [("include/pthread.h".to_owned(), licence.to_owned())]
        );
        assert_eq!(list[2].texts[0].1, "GCC RUNTIME LIBRARY EXCEPTION\n");
        assert!(list.iter().all(|p| p.notes[0].contains("testapps/bin")));
        // Without the runtime notices (a dev bundle), the entry says so and ships COPYING only.
        m.runtime = None;
        let dev = mingw_entries(&m, &licences).unwrap();
        assert_eq!(dev[0].texts, [("COPYING".to_owned(), copying.to_owned())]);
        assert_eq!(dev[0].notes[1], format!("note: {MISSING_RUNTIME_NOTICE}"));
        // A pthread.h that does not start with its licence stops the notices.
        std::fs::write(include.join("pthread.h"), "#ifndef WIN_PTHREADS_H\n").unwrap();
        assert!(mingw_entries(&m, &licences).is_err());
        // So does a _mingw_mac.h without the version.
        std::fs::write(
            include.join("_mingw_mac.h"),
            "#define __MINGW64_VERSION_MAJOR 14\n",
        )
        .unwrap();
        assert!(mingw_version(&include).is_err());
    }

    /// A stand-in for mingw-w64's COPYING.MinGW-w64-runtime.txt, with gdtoa's notice.
    const RUNTIME_FIXTURE: &str = "MinGW-w64 runtime licensing\n\ngdtoa: Converting between IEEE \
         floating point numbers and ASCII\n\nThe author of this software is David M. Gay.\n";

    /// A mingw-w64 install laid out as Homebrew's: `<keg>/COPYING`.
    fn fake_keg(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let copying = dir.join("COPYING");
        std::fs::write(
            &copying,
            "Copyright (c) 2009 - 2013 by the mingw-w64 project\n",
        )
        .unwrap();
        copying
    }

    /// `<tmp>/src/mingw-w64-v14.0.0/COPYING.MinGW-w64-runtime/<notice>` (and the project's
    /// COPYING) packed with `tar -cjf` into `out`, as the upstream tarball lays it out.
    fn fake_source_tarball(tmp: &Path, out: &Path, notice: &str) {
        let tree = tmp.join("src/mingw-w64-v14.0.0");
        let dir = tree.join("COPYING.MinGW-w64-runtime");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(RUNTIME_NOTICE), notice).unwrap();
        std::fs::write(tree.join("COPYING"), "the project's COPYING\n").unwrap();
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let c = util::run_capture(
            Command::new("/usr/bin/tar")
                .arg("-cjf")
                .arg(out)
                .arg("-C")
                .arg(tmp.join("src"))
                .arg("mingw-w64-v14.0.0"),
            TOOL_DEADLINE,
        )
        .unwrap();
        assert!(c.status.success(), "{}", c.stderr);
    }

    /// The sha256 of `text`, in lowercase hex.
    fn sha_of(text: &str) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// A mingw-w64 14.0.0 row with stand-in URLs: the single file pinned at `notice`, and the
    /// source tarball at `tarball` when given.
    fn test_pins(notice: String, tarball: Option<String>) -> [MingwSource; 1] {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        [MingwSource {
            version: "14.0.0",
            notice: MingwPin {
                url: "https://example.invalid/mingw-w64/v14.0.0/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt",
                sha256: leak(notice),
            },
            tarball: tarball.map(|sha| MingwPin {
                url: "https://example.invalid/mingw-w64/mingw-w64-v14.0.0.tar.bz2",
                sha256: leak(sha),
            }),
        }]
    }

    /// The label both pinned copies give the runtime notices: their path in the source tree.
    const IN_TREE: &str =
        "mingw-w64-v14.0.0/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt";

    /// The runtime notices are taken beside mingw-w64's COPYING, or (when the pinned single file
    /// is not kept) from the pinned source tarball under `$DEV/downloads` once its sha256
    /// matches; nothing else is accepted.
    #[test]
    fn release_finds_the_runtime_notice_beside_copying_or_in_the_pinned_tarball() {
        let tmp = tempfile::tempdir().unwrap();
        let copying = fake_keg(&tmp.path().join("Cellar/mingw-w64/14.0.0_3"));
        let downloads = tmp.path().join("dev/downloads");
        // None of them: nothing found (the release refuses; a dev bundle notes it).
        assert_eq!(
            runtime_notice(&copying, "14.0.0", Some(&downloads), &MINGW_SOURCES).unwrap(),
            None
        );
        assert_eq!(
            runtime_notice(&copying, "14.0.0", None, &MINGW_SOURCES).unwrap(),
            None
        );

        // The source tarball, at the documented path, with the pin's sha256.
        let probe = tmp.path().join("probe.tar.bz2");
        fake_source_tarball(&tmp.path().join("a"), &probe, RUNTIME_FIXTURE);
        let pins = test_pins(sha_of("unused"), Some(sha256(&probe).unwrap()));
        let at = pins[0].tarball_path(&downloads).unwrap();
        assert_eq!(
            at,
            downloads.join("mingw-w64-14.0.0/mingw-w64-v14.0.0.tar.bz2")
        );
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::rename(&probe, &at).unwrap();
        let found = runtime_notice(&copying, "14.0.0", Some(&downloads), &pins)
            .unwrap()
            .unwrap();
        assert_eq!(
            found,
            RuntimeNotice {
                file: IN_TREE.into(),
                text: RUNTIME_FIXTURE.into(),
            }
        );
        // Another mingw-w64 version has no pin, so its tarball is never looked for.
        assert_eq!(
            runtime_notice(&copying, "14.0.1", Some(&downloads), &pins).unwrap(),
            None
        );
        // Nor is a tarball the row does not pin.
        assert_eq!(
            runtime_notice(
                &copying,
                "14.0.0",
                Some(&downloads),
                &test_pins(sha_of("unused"), None)
            )
            .unwrap(),
            None
        );
        // A tarball whose sha256 differs from the pin is refused, not read.
        let err = runtime_notice(&copying, "14.0.0", Some(&downloads), &MINGW_SOURCES)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not the pinned"), "{err}");

        // A pinned tarball whose notice lacks gdtoa's is refused.
        let probe = tmp.path().join("probe2.tar.bz2");
        fake_source_tarball(
            &tmp.path().join("b"),
            &probe,
            "MinGW-w64 runtime licensing\n",
        );
        let pins = test_pins(sha_of("unused"), Some(sha256(&probe).unwrap()));
        std::fs::rename(&probe, &at).unwrap();
        let err = runtime_notice(&copying, "14.0.0", Some(&downloads), &pins)
            .unwrap_err()
            .to_string();
        assert!(err.contains("holds no gdtoa notice"), "{err}");

        // Beside COPYING (flat, looked at first, or in the source tree's folder) needs no pin
        // and wins over the tarball.
        let keg = copying.parent().unwrap();
        let folder = keg.join("COPYING.MinGW-w64-runtime");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(RUNTIME_NOTICE), RUNTIME_FIXTURE).unwrap();
        let beside = RuntimeNotice {
            file: RUNTIME_NOTICE.into(),
            text: RUNTIME_FIXTURE.into(),
        };
        assert_eq!(
            runtime_notice(&copying, "15.0.0", None, &[]).unwrap(),
            Some(beside.clone())
        );
        std::fs::write(keg.join(RUNTIME_NOTICE), "not the notices\n").unwrap();
        let err = runtime_notice(&copying, "15.0.0", None, &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("holds no gdtoa notice"), "{err}");
    }

    /// The pinned single file, `$DEV/downloads/mingw-w64-<version>/COPYING.MinGW-w64-runtime.txt`
    /// (what this Mac uses), is read only when its sha256 matches the pin, wins over the tarball,
    /// and still needs gdtoa's notice. A copy whose sha256 differs is refused, naming its path,
    /// the URL and the pinned sha256.
    #[test]
    fn release_reads_the_pinned_single_file_only_when_its_sha256_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let copying = fake_keg(&tmp.path().join("Cellar/mingw-w64/14.0.0_3"));
        let downloads = tmp.path().join("dev/downloads");
        // The 14.0.0 row pins the file at the project's tag, kept where the runbook says.
        let row = MINGW_SOURCES[0];
        assert_eq!(row.version, "14.0.0");
        let suffix = format!(
            "/v{}/COPYING.MinGW-w64-runtime/{RUNTIME_NOTICE}",
            row.version
        );
        assert!(row.notice.url.ends_with(&suffix), "{}", row.notice.url);
        for sha in [row.notice.sha256, row.tarball.unwrap().sha256] {
            assert!(
                sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "{sha}"
            );
        }
        let at = row.notice_path(&downloads);
        assert_eq!(
            at,
            downloads.join("mingw-w64-14.0.0/COPYING.MinGW-w64-runtime.txt")
        );
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();

        // The pinned file is accepted, labelled as the tarball's copy is.
        std::fs::write(&at, RUNTIME_FIXTURE).unwrap();
        let want = Some(RuntimeNotice {
            file: IN_TREE.into(),
            text: RUNTIME_FIXTURE.into(),
        });
        let pins = test_pins(sha_of(RUNTIME_FIXTURE), None);
        assert_eq!(
            runtime_notice(&copying, "14.0.0", Some(&downloads), &pins).unwrap(),
            want
        );
        // It wins over a pinned tarball kept beside it (which is then never opened: these bytes
        // are no tarball).
        let pins = test_pins(sha_of(RUNTIME_FIXTURE), Some(sha_of("no tarball")));
        std::fs::write(pins[0].tarball_path(&downloads).unwrap(), "no tarball").unwrap();
        assert_eq!(
            runtime_notice(&copying, "14.0.0", Some(&downloads), &pins).unwrap(),
            want
        );

        // A copy whose sha256 differs from the pin is refused, not read, and no tarball is
        // tried instead: here the stand-in text against the real 14.0.0 pin.
        let err = runtime_notice(&copying, "14.0.0", Some(&downloads), &MINGW_SOURCES)
            .unwrap_err()
            .to_string();
        for part in [
            &at.display().to_string(),
            &sha_of(RUNTIME_FIXTURE),
            "not the pinned",
            row.notice.sha256,
            row.notice.url,
            "on the user's word",
        ] {
            assert!(err.contains(part), "{part:?} not in {err}");
        }

        // A matching copy without gdtoa's notice is refused.
        let bare = "MinGW-w64 runtime licensing\n";
        std::fs::write(&at, bare).unwrap();
        let err = runtime_notice(
            &copying,
            "14.0.0",
            Some(&downloads),
            &test_pins(sha_of(bare), None),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("holds no gdtoa notice"), "{err}");
    }

    /// Without the runtime notices the release names what to fetch, where and its sha256; and
    /// a built bundle whose notices lack them is refused.
    #[test]
    fn release_refuses_to_ship_without_the_runtime_notice() {
        let tmp = tempfile::tempdir().unwrap();
        let copying = fake_keg(&tmp.path().join("keg"));
        let mut m = Mingw {
            copying: copying.clone(),
            include: tmp.path().join("include"),
            version: "14.0.0".into(),
            gcc: "16.2.0".into(),
            runtime: None,
        };
        let downloads = tmp.path().join("downloads");
        let msg = missing_runtime_notice(&m, Some(&downloads), &MINGW_SOURCES);
        for part in [
            "mingw-w64 14.0.0's runtime notices (COPYING.MinGW-w64-runtime.txt)",
            "gdtoa",
            &copying.display().to_string(),
            &MINGW_SOURCES[0]
                .notice_path(&downloads)
                .display()
                .to_string(),
            MINGW_SOURCES[0].notice.url,
            MINGW_SOURCES[0].notice.sha256,
            &MINGW_SOURCES[0]
                .tarball_path(&downloads)
                .unwrap()
                .display()
                .to_string(),
            MINGW_SOURCES[0].tarball.unwrap().url,
            MINGW_SOURCES[0].tarball.unwrap().sha256,
            "On the user's word",
            "release-runbook.md section 0",
        ] {
            assert!(msg.contains(part), "{part:?} not in {msg}");
        }
        let msg = missing_runtime_notice(&m, None, &MINGW_SOURCES);
        for part in ["HOME is not set", MINGW_SOURCES[0].notice.sha256] {
            assert!(msg.contains(part), "{part:?} not in {msg}");
        }
        m.version = "15.0.0".into();
        let msg = missing_runtime_notice(&m, Some(&downloads), &MINGW_SOURCES);
        assert!(msg.contains("pins no source of mingw-w64 15.0.0"), "{msg}");

        let res = tmp.path().join("jmac.app/Contents/Resources");
        std::fs::create_dir_all(&res).unwrap();
        let r = RuntimeNotice {
            file: RUNTIME_NOTICE.into(),
            text: RUNTIME_FIXTURE.into(),
        };
        let app = tmp.path().join("jmac.app");
        assert!(check_notices_hold(&app, &r).is_err());
        std::fs::write(
            res.join("THIRD-PARTY-NOTICES.txt"),
            format!("notices\n  note: {MISSING_RUNTIME_NOTICE}\n"),
        )
        .unwrap();
        assert!(check_notices_hold(&app, &r).is_err());
        std::fs::write(
            res.join("THIRD-PARTY-NOTICES.txt"),
            format!(
                "notices\n\n[7] shipped by mingw-w64 runtime (CRT) 14.0.0\n\n{}\n",
                RUNTIME_FIXTURE.trim_end()
            ),
        )
        .unwrap();
        check_notices_hold(&app, &r).unwrap();
    }

    /// The runtime entries on this Mac: the pinned toolchain's texts and the mingw-w64 that
    /// builds the canaries are found. By hand only, on a machine meant to cut releases:
    /// `cargo nextest run -p xtask --run-ignored only -E 'test(release_finds_the_compiler_runtimes_on_this_mac)'`.
    #[test]
    #[ignore = "depends on the toolchains installed on this Mac"]
    fn release_finds_the_compiler_runtimes_on_this_mac() {
        let (sysroot, rustc) = rust_toolchain(&util::repo_root()).unwrap();
        let licences = sysroot.join(RUST_LICENCES);
        rust_std(&licences, &rustc).unwrap();
        assert_eq!(
            mingw_entries(&mingw_toolchain().unwrap(), &licences)
                .unwrap()
                .len(),
            3
        );
    }

    fn launchspec_tree(root: &Path, reader: &str, archived: &[(&str, &str)]) {
        let ls = launchspec(root);
        std::fs::create_dir_all(ls.join("src")).unwrap();
        std::fs::create_dir_all(ls.join("tests/fixtures/current")).unwrap();
        std::fs::create_dir_all(ls.join("tests/fixtures/stubs")).unwrap();
        std::fs::write(ls.join("src/reader.rs"), reader).unwrap();
        for f in ["launch-linked.toml", "launch-frozen.toml"] {
            std::fs::write(ls.join("tests/fixtures/current").join(f), f).unwrap();
        }
        for (ver, text) in archived {
            let d = ls.join("tests/fixtures/stubs").join(ver);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("reader.rs"), text).unwrap();
        }
    }

    #[test]
    fn release_refuses_a_stub_reader_that_is_not_archived() {
        let tmp = tempfile::tempdir().unwrap();
        launchspec_tree(tmp.path(), "v2", &[("0.1.0", "v1")]);
        assert!(check_stub_archived(tmp.path()).is_err());
        let tmp = tempfile::tempdir().unwrap();
        launchspec_tree(tmp.path(), "v1", &[("0.1.0", "v1")]);
        assert!(check_stub_archived(tmp.path()).unwrap().ends_with("0.1.0"));
        // The repository's current reader is archived.
        check_stub_archived(&util::repo_root()).unwrap();
    }

    #[test]
    fn release_archive_stub_copies_and_never_silently_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        launchspec_tree(tmp.path(), "v1", &[]);
        let (dir, sha) = archive_stub(tmp.path(), "0.2.0", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("reader.rs")).unwrap(),
            "v1"
        );
        assert!(dir.join("launch-frozen.toml").is_file());
        assert_eq!(sha.len(), 64);
        // Idempotent for the same content.
        archive_stub(tmp.path(), "0.2.0", false).unwrap();
        // A different reader under the same version needs --force.
        std::fs::write(launchspec(tmp.path()).join("src/reader.rs"), "v2").unwrap();
        assert!(archive_stub(tmp.path(), "0.2.0", false).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("reader.rs")).unwrap(),
            "v1"
        );
        archive_stub(tmp.path(), "0.2.0", true).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("reader.rs")).unwrap(),
            "v2"
        );
        assert!(check_stub_archived(tmp.path()).is_ok());
    }
}
