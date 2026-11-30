//! `cargo xtask check`: the offline, deterministic gate (MILESTONES WP-0.1 task 5). Owner: Core.
//!
//! Steps, in order (each can be picked with `--only` or dropped with `--skip`):
//! - `workspace`: default-members = all members minus `wintomac-app` and `wtm-it`; every package
//!   on edition 2024 and GPL-3.0-or-later; the toolchain pin and `MACOSX_DEPLOYMENT_TARGET`.
//! - `deps`: the dependency-graph allow-list of ARCHITECTURE §3.2 (corrected), std-only crates
//!   without external dependencies, and `anyhow` only in `xtask` and `wintomac-cli`.
//! - `unsafe`: `forbid(unsafe_code)` everywhere except `wtm-sys`, `wintomac-stub` and
//!   `wtm-keyhelper`; the last two deny it and allow it in exactly one module each.
//! - `fmt`: `cargo fmt --all -- --check`.
//! - `clippy`: `-D warnings` on every target, with default features and with all features.
//! - `tauri`: no crate except `wintomac-app` reaches `tauri*` through normal dependencies.
//! - `pure`: `wtm-plan`, `wtm-compat`, `wtm-pe` have no tokio dependency of their own, and the
//!   tokio any pure crate reaches (through `wtm-model`'s `CancellationToken`) has only `sync`.
//! - `deny`: `cargo deny check licenses bans` (offline).
//! - `catalog`, `recipes`: every file parses as TOML, every `sha256` is 64 lowercase hex, then the
//!   owners' hooks (`catalog::check_hook`, `recipes::lint_hook`).
//! - `bindings`: `app/src/lib/bindings.ts` matches a fresh export.
//! - `sidecars`: the app's three sidecar lists (`externalBin`, `build.rs`, `build-sidecars.mjs`)
//!   name the same binaries, each one a workspace binary, and among them every binary the core
//!   runs from beside its own (`wiring::DYLD_EXEC`); and no debug build of the app has left a
//!   sidecar placeholder beside its binary (`target/debug/<name>`). The step is the last one, so
//!   it sees what the app's build script did when `clippy` and `bindings` compiled the app.

use crate::util::{self, Hook, StepOutcome};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// The app's build-script module (std-only), compiled here as well: the `sidecars` step tells a
/// placeholder with the build script's own [`sidecar_placeholder::is_placeholder`], and the
/// module's tests run with xtask's, which `cargo nextest run` runs (`wintomac-app` is not a
/// default member). The step uses only that function.
#[allow(dead_code)]
#[path = "../../app/src-tauri/sidecar_placeholder.rs"]
mod sidecar_placeholder;

const FMT_DEADLINE: Duration = Duration::from_secs(5 * 60);
const CLIPPY_DEADLINE: Duration = Duration::from_secs(40 * 60);
const TREE_DEADLINE: Duration = Duration::from_secs(5 * 60);
const DENY_DEADLINE: Duration = Duration::from_secs(10 * 60);

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Run only these steps (comma-separated)
    #[arg(long, value_enum, value_delimiter = ',')]
    pub only: Vec<Step>,
    /// Skip these steps (comma-separated)
    #[arg(long, value_enum, value_delimiter = ',')]
    pub skip: Vec<Step>,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Workspace,
    Deps,
    Unsafe,
    Fmt,
    Clippy,
    Tauri,
    Pure,
    Deny,
    Catalog,
    Recipes,
    Bindings,
    Sidecars,
}

const ALL_STEPS: [Step; 12] = [
    Step::Workspace,
    Step::Deps,
    Step::Unsafe,
    Step::Fmt,
    Step::Clippy,
    Step::Tauri,
    Step::Pure,
    Step::Deny,
    Step::Catalog,
    Step::Recipes,
    Step::Bindings,
    Step::Sidecars,
];

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Workspace => "workspace",
            Step::Deps => "deps",
            Step::Unsafe => "unsafe",
            Step::Fmt => "fmt",
            Step::Clippy => "clippy",
            Step::Tauri => "tauri",
            Step::Pure => "pure",
            Step::Deny => "deny",
            Step::Catalog => "catalog",
            Step::Recipes => "recipes",
            Step::Bindings => "bindings",
            Step::Sidecars => "sidecars",
        }
    }
}

pub fn run(args: Args) -> Result<ExitCode> {
    let root = util::repo_root();
    let meta = Metadata::load()?;
    let (mut ok, mut skipped, mut failed) = (0, 0, 0);
    for step in ALL_STEPS {
        if (!args.only.is_empty() && !args.only.contains(&step)) || args.skip.contains(&step) {
            continue;
        }
        let started = Instant::now();
        println!("check {}: running", step.name());
        let outcome = match step {
            Step::Workspace => step_workspace(&root, &meta),
            Step::Deps => Ok(step_deps(&meta)),
            Step::Unsafe => step_unsafe(&root, &meta),
            Step::Fmt => step_command(
                util::cargo().args(["fmt", "--all", "--", "--check"]),
                FMT_DEADLINE,
            ),
            Step::Clippy => step_clippy(&meta),
            Step::Tauri => step_tauri(&meta),
            Step::Pure => step_pure(&meta),
            Step::Deny => step_deny(),
            Step::Catalog => step_catalog(&root),
            Step::Recipes => step_recipes(&root),
            Step::Bindings => crate::bindings::check(&root),
            Step::Sidecars => step_sidecars(&root, &meta),
        };
        let secs = started.elapsed().as_secs_f32();
        match outcome {
            Ok(StepOutcome::Ok) => {
                ok += 1;
                println!("check {}: ok ({secs:.1} s)", step.name());
            }
            Ok(StepOutcome::Skipped(why)) => {
                skipped += 1;
                println!("check {}: skipped: {why}", step.name());
            }
            Ok(StepOutcome::Failed(problems)) => {
                failed += 1;
                println!("check {}: FAILED ({secs:.1} s)", step.name());
                for p in problems {
                    println!("  - {p}");
                }
            }
            Err(e) => {
                failed += 1;
                println!("check {}: FAILED ({secs:.1} s)\n  - {e:#}", step.name());
            }
        }
    }
    println!("check: {ok} ok, {skipped} skipped, {failed} failed");
    Ok(if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn step_command(cmd: &mut std::process::Command, deadline: Duration) -> Result<StepOutcome> {
    let what = util::describe(cmd);
    let status = util::run_inherit(cmd, deadline)?;
    Ok(if status.success() {
        StepOutcome::Ok
    } else {
        StepOutcome::Failed(vec![format!("`{what}` failed ({status})")])
    })
}

// ---------------------------------------------------------------------------------------------
// cargo metadata (--no-deps: workspace members only, offline, no resolution)

#[derive(Debug, Clone)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    edition: String,
    license: Option<String>,
    deps: Vec<Dep>,
    targets: Vec<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Dep {
    name: String,
    kind: DepKind,
    /// Set for path dependencies (workspace crates).
    path: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DepKind {
    Normal,
    Build,
    Dev,
}

#[derive(Debug, Clone)]
struct Target {
    name: String,
    kinds: Vec<String>,
    src_path: PathBuf,
}

#[derive(Debug)]
struct Metadata {
    packages: Vec<Package>,
    default_members: BTreeSet<String>,
    /// Where cargo builds (`target`, or `CARGO_TARGET_DIR`).
    target_directory: PathBuf,
}

impl Metadata {
    fn load() -> Result<Metadata> {
        let out = util::run_capture(
            util::cargo().args(["metadata", "--format-version", "1", "--no-deps"]),
            TREE_DEADLINE,
        )?;
        if !out.status.success() {
            bail!("cargo metadata failed: {}", out.stderr.trim());
        }
        let v: Value = serde_json::from_str(&out.stdout).context("parse cargo metadata")?;
        Metadata::from_json(&v)
    }

    fn from_json(v: &Value) -> Result<Metadata> {
        let mut by_id = BTreeMap::new();
        let mut packages = Vec::new();
        for p in v["packages"].as_array().context("metadata.packages")? {
            let name = p["name"].as_str().context("package.name")?.to_string();
            by_id.insert(
                p["id"].as_str().unwrap_or_default().to_string(),
                name.clone(),
            );
            let deps = p["dependencies"]
                .as_array()
                .map(|ds| {
                    ds.iter()
                        .map(|d| Dep {
                            name: d["name"].as_str().unwrap_or_default().to_string(),
                            kind: match d["kind"].as_str() {
                                Some("dev") => DepKind::Dev,
                                Some("build") => DepKind::Build,
                                _ => DepKind::Normal,
                            },
                            path: d["path"].as_str().map(PathBuf::from),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let targets = p["targets"]
                .as_array()
                .map(|ts| {
                    ts.iter()
                        .map(|t| Target {
                            name: t["name"].as_str().unwrap_or_default().to_string(),
                            kinds: t["kind"]
                                .as_array()
                                .map(|k| {
                                    k.iter()
                                        .filter_map(|s| s.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_default(),
                            src_path: PathBuf::from(t["src_path"].as_str().unwrap_or_default()),
                        })
                        .collect()
                })
                .unwrap_or_default();
            packages.push(Package {
                name,
                manifest_path: PathBuf::from(p["manifest_path"].as_str().unwrap_or_default()),
                edition: p["edition"].as_str().unwrap_or_default().to_string(),
                license: p["license"].as_str().map(str::to_string),
                deps,
                targets,
            });
        }
        let default_members = v["workspace_default_members"]
            .as_array()
            .context("metadata.workspace_default_members (needs cargo >= 1.71)")?
            .iter()
            .filter_map(|id| id.as_str().and_then(|id| by_id.get(id).cloned()))
            .collect();
        let target_directory = PathBuf::from(
            v["target_directory"]
                .as_str()
                .context("metadata.target_directory")?,
        );
        Ok(Metadata {
            packages,
            default_members,
            target_directory,
        })
    }

    fn names(&self) -> BTreeSet<String> {
        self.packages.iter().map(|p| p.name.clone()).collect()
    }

    fn has(&self, name: &str) -> bool {
        self.packages.iter().any(|p| p.name == name)
    }
}

// ---------------------------------------------------------------------------------------------
// workspace

/// Members that are not default members (ARCHITECTURE §3.2).
const NON_DEFAULT: [&str; 2] = ["wintomac-app", "wtm-it"];

fn step_workspace(root: &Path, meta: &Metadata) -> Result<StepOutcome> {
    let mut problems = Vec::new();
    let expected: BTreeSet<String> = meta
        .names()
        .into_iter()
        .filter(|n| !NON_DEFAULT.contains(&n.as_str()))
        .collect();
    for missing in expected.difference(&meta.default_members) {
        problems.push(format!("{missing} is a member but not in default-members"));
    }
    for extra in meta.default_members.difference(&expected) {
        problems.push(format!("{extra} must not be a default member"));
    }
    for p in &meta.packages {
        if p.edition != "2024" {
            problems.push(format!("{}: edition {} (want 2024)", p.name, p.edition));
        }
        if p.license.as_deref() != Some("GPL-3.0-or-later") {
            problems.push(format!(
                "{}: license {:?} (want GPL-3.0-or-later)",
                p.name, p.license
            ));
        }
    }
    let toolchain = read_toml(&root.join("rust-toolchain.toml"))?;
    if toolchain
        .get("toolchain")
        .and_then(|t| t.get("channel"))
        .and_then(|c| c.as_str())
        .is_none()
    {
        problems.push("rust-toolchain.toml has no [toolchain] channel".into());
    }
    let config = read_toml(&root.join(".cargo/config.toml"))?;
    let target = config
        .get("env")
        .and_then(|e| e.get("MACOSX_DEPLOYMENT_TARGET"))
        .and_then(|v| {
            v.as_str()
                .or_else(|| v.get("value").and_then(|v| v.as_str()))
        });
    if target != Some("15.0") {
        problems.push(format!(
            ".cargo/config.toml [env] MACOSX_DEPLOYMENT_TARGET is {target:?} (want \"15.0\")"
        ));
    }
    Ok(outcome(problems))
}

fn read_toml(path: &Path) -> Result<toml::Table> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    text.parse::<toml::Table>()
        .with_context(|| format!("parse {}", path.display()))
}

fn outcome(problems: Vec<String>) -> StepOutcome {
    if problems.is_empty() {
        StepOutcome::Ok
    } else {
        StepOutcome::Failed(problems)
    }
}

// ---------------------------------------------------------------------------------------------
// deps: the allow-list (ARCHITECTURE §3.2, corrected)

enum Allowed {
    Only(&'static [&'static str]),
    /// Any workspace crate except these (integration tests and repo tooling).
    AnyExcept(&'static [&'static str]),
}

const CORE_DEPS: &[&str] = &[
    "wtm-model",
    "wtm-sys",
    "wtm-store",
    "wtm-fetch",
    "wtm-catalog",
    "wtm-pe",
    "wtm-compat",
    "wtm-plan",
    "wtm-runtime",
    "wtm-render",
    "wtm-prefix",
    "wtm-supervisor",
    "wtm-shim",
    "wtm-steam",
    "wtm-export",
    "wtm-launchspec",
    "wtm-diag",
    "wtm-linux",
];

/// Which workspace crates each crate may depend on (normal and build dependencies). A crate that
/// is not listed fails the check: adding a crate is a contract change.
fn allowed(name: &str) -> Option<Allowed> {
    use Allowed::{AnyExcept, Only};
    Some(match name {
        "wtm-model" => Only(&[]),
        "wtm-sys" => Only(&["wtm-model"]),
        "wtm-store" => Only(&["wtm-model", "wtm-sys"]),
        "wtm-fetch" => Only(&["wtm-model", "wtm-store"]),
        "wtm-catalog" => Only(&["wtm-model", "wtm-store"]),
        "wtm-pe" | "wtm-compat" => Only(&["wtm-model"]),
        "wtm-plan" => Only(&["wtm-model", "wtm-compat"]),
        "wtm-runtime" | "wtm-render" => Only(&[
            "wtm-model",
            "wtm-store",
            "wtm-fetch",
            "wtm-catalog",
            "wtm-sys",
        ]),
        "wtm-prefix" => Only(&["wtm-model", "wtm-runtime", "wtm-store", "wtm-sys"]),
        "wtm-supervisor" => Only(&[
            "wtm-model",
            "wtm-prefix",
            "wtm-runtime",
            "wtm-store",
            "wtm-sys",
        ]),
        "wtm-shim" => Only(&["wtm-model", "wtm-runtime", "wtm-sys"]),
        "wtm-steam" => Only(&[
            "wtm-model",
            "wtm-fetch",
            "wtm-store",
            "wtm-prefix",
            "wtm-sys",
        ]),
        "wtm-export" => Only(&[
            "wtm-model",
            "wtm-shim",
            "wtm-plan",
            "wtm-launchspec",
            "wtm-prefix",
            "wtm-runtime",
            "wtm-store",
        ]),
        "wtm-launchspec" => Only(&[]),
        "wtm-diag" => Only(&[
            "wtm-model",
            "wtm-store",
            "wtm-catalog",
            "wtm-sys",
            "wtm-supervisor",
        ]),
        "wtm-linux" => Only(&["wtm-model", "wtm-sys"]),
        "wintomac-core" => Only(CORE_DEPS),
        "wintomac-cli" => Only(&["wintomac-core"]),
        // Multi-call (§16.4): the app's binary is the CLI too, so a shipped app links the core once.
        "wintomac-app" => Only(&["wintomac-core", "wintomac-cli"]),
        "wintomac-stub" => Only(&["wtm-launchspec"]),
        "wtm-keyhelper" => Only(&[]),
        // The std-only exec wrapper for winetricks (M4 contracts C12).
        "wtm-dyld-exec" => Only(&[]),
        "wtm-testkit" => Only(&[
            "wtm-model",
            "wtm-sys",
            "wtm-store",
            "wtm-catalog",
            "wtm-fetch",
        ]),
        "wtm-it" => AnyExcept(&["wintomac-app", "xtask"]),
        "xtask" => AnyExcept(&["wintomac-app", "wtm-it"]),
        _ => return None,
    })
}

/// Std-only crates: no external (non-workspace) normal or build dependencies at all.
const STD_ONLY: [&str; 4] = [
    "wtm-launchspec",
    "wintomac-stub",
    "wtm-keyhelper",
    "wtm-dyld-exec",
];
/// The only crates that may depend on `anyhow` (CLAUDE.md "Errors").
const ANYHOW_OK: [&str; 2] = ["xtask", "wintomac-cli"];

fn step_deps(meta: &Metadata) -> StepOutcome {
    outcome(dep_problems(meta))
}

fn dep_problems(meta: &Metadata) -> Vec<String> {
    let members = meta.names();
    let mut problems = Vec::new();
    for p in &meta.packages {
        let Some(rule) = allowed(&p.name) else {
            problems.push(format!(
                "{} is not in the dependency allow-list (xtask/src/check.rs); adding a crate is a contract change",
                p.name
            ));
            continue;
        };
        for d in &p.deps {
            let internal = d.path.is_some() && members.contains(&d.name);
            if internal {
                let ok = match (&rule, d.kind) {
                    (Allowed::AnyExcept(no), _) => !no.contains(&d.name.as_str()),
                    (Allowed::Only(yes), DepKind::Dev) => {
                        yes.contains(&d.name.as_str()) || d.name == "wtm-testkit"
                    }
                    (Allowed::Only(yes), _) => yes.contains(&d.name.as_str()),
                };
                if !ok {
                    problems.push(format!(
                        "{} -> {} ({:?}) is not allowed by ARCHITECTURE §3.2",
                        p.name, d.name, d.kind
                    ));
                }
            } else if d.kind != DepKind::Dev {
                if STD_ONLY.contains(&p.name.as_str()) {
                    problems.push(format!(
                        "{} is std-only but depends on the external crate {}",
                        p.name, d.name
                    ));
                }
                if d.name == "anyhow" && !ANYHOW_OK.contains(&p.name.as_str()) {
                    problems.push(format!(
                        "{} depends on anyhow (allowed only in xtask and wintomac-cli)",
                        p.name
                    ));
                }
            }
        }
    }
    problems
}

// ---------------------------------------------------------------------------------------------
// unsafe policy

/// May use `unsafe` freely (the FFI crate).
const UNSAFE_CRATE: &str = "wtm-sys";
/// Std-only binaries: `deny(unsafe_code)` plus exactly one `#[allow(unsafe_code)]` module.
const ONE_FFI_MODULE: [&str; 2] = ["wintomac-stub", "wtm-keyhelper"];

fn step_unsafe(root: &Path, meta: &Metadata) -> Result<StepOutcome> {
    let mut problems = Vec::new();
    let ws = read_toml(&root.join("Cargo.toml"))?;
    let ws_forbid = ws
        .get("workspace")
        .and_then(|w| w.get("lints"))
        .and_then(|l| l.get("rust"))
        .and_then(|r| r.get("unsafe_code"))
        .and_then(lint_level);
    if ws_forbid.as_deref() != Some("forbid") {
        problems.push("Cargo.toml: [workspace.lints.rust] unsafe_code must be \"forbid\"".into());
    }
    for p in &meta.packages {
        if p.name == UNSAFE_CRATE {
            continue;
        }
        let manifest = read_toml(&p.manifest_path)?;
        let lints = manifest.get("lints");
        let inherits = lints
            .and_then(|l| l.get("workspace"))
            .and_then(|w| w.as_bool())
            == Some(true);
        let crate_dir = p.manifest_path.parent().unwrap_or(root);
        if ONE_FFI_MODULE.contains(&p.name.as_str()) {
            let level = lints
                .and_then(|l| l.get("rust"))
                .and_then(|r| r.get("unsafe_code"))
                .and_then(lint_level);
            if inherits || level.as_deref() != Some("deny") {
                problems.push(format!(
                    "{}: Cargo.toml must set [lints.rust] unsafe_code = \"deny\" (not workspace lints)",
                    p.name
                ));
            }
            for t in roots(p) {
                if !has_attr(&read(&t.src_path)?, "#![deny(unsafe_code)]") {
                    problems.push(format!(
                        "{}: {} lacks #![deny(unsafe_code)]",
                        p.name,
                        t.src_path.display()
                    ));
                }
            }
            let (allows, inner) = count_allows(crate_dir)?;
            if allows != 1 {
                problems.push(format!(
                    "{}: found {allows} `#[allow(unsafe_code)]`; exactly one FFI module may have it",
                    p.name
                ));
            }
            if inner > 0 {
                problems.push(format!(
                    "{}: `#![allow(unsafe_code)]` is not allowed",
                    p.name
                ));
            }
            continue;
        }
        if !inherits {
            problems.push(format!(
                "{}: Cargo.toml must set [lints] workspace = true (forbids unsafe_code)",
                p.name
            ));
        }
        for t in roots(p) {
            if !has_attr(&read(&t.src_path)?, "#![forbid(unsafe_code)]") {
                problems.push(format!(
                    "{}: {} lacks #![forbid(unsafe_code)]",
                    p.name,
                    t.src_path.display()
                ));
            }
        }
    }
    Ok(outcome(problems))
}

/// `"forbid"` or `{ level = "forbid", priority = … }`.
fn lint_level(v: &toml::Value) -> Option<String> {
    v.as_str()
        .map(str::to_string)
        .or_else(|| v.get("level").and_then(|l| l.as_str()).map(str::to_string))
}

/// The crate roots that ship: lib, bin and proc-macro targets.
fn roots(p: &Package) -> impl Iterator<Item = &Target> {
    p.targets.iter().filter(|t| {
        t.kinds.iter().any(|k| {
            matches!(
                k.as_str(),
                "lib" | "rlib" | "bin" | "proc-macro" | "staticlib" | "cdylib" | "dylib"
            )
        })
    })
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

/// Whether `src` contains `attr`, ignoring whitespace.
fn has_attr(src: &str, attr: &str) -> bool {
    let squeezed: String = src.chars().filter(|c| !c.is_whitespace()).collect();
    squeezed.contains(attr)
}

/// (`#[allow(unsafe_code)]` count, `#![allow(unsafe_code)]` count) over every `.rs` file.
fn count_allows(dir: &Path) -> Result<(usize, usize)> {
    let (mut outer, mut inner) = (0, 0);
    for f in util::rust_files(dir)? {
        let (o, i) = count_allows_in(&read(&f)?);
        outer += o;
        inner += i;
    }
    Ok((outer, inner))
}

fn count_allows_in(src: &str) -> (usize, usize) {
    let squeezed: String = src.chars().filter(|c| !c.is_whitespace()).collect();
    (
        squeezed.matches("#[allow(unsafe_code)]").count(),
        squeezed.matches("#![allow(unsafe_code)]").count(),
    )
}

// ---------------------------------------------------------------------------------------------
// clippy

fn step_clippy(meta: &Metadata) -> Result<StepOutcome> {
    let mut problems = Vec::new();
    let mut default = util::cargo();
    default.args([
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]);
    if let StepOutcome::Failed(mut p) = step_command(&mut default, CLIPPY_DEADLINE)? {
        problems.append(&mut p);
    }
    // All features too (specta, failpoints, wine-it…), except the app: its production feature
    // needs the built frontend.
    let mut all = util::cargo();
    all.args([
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--all-features",
    ]);
    if meta.has("wintomac-app") {
        all.args(["--exclude", "wintomac-app"]);
    }
    all.args(["--", "-D", "warnings"]);
    if let StepOutcome::Failed(mut p) = step_command(&mut all, CLIPPY_DEADLINE)? {
        problems.append(&mut p);
    }
    Ok(outcome(problems))
}

// ---------------------------------------------------------------------------------------------
// tauri-free crates

fn step_tauri(meta: &Metadata) -> Result<StepOutcome> {
    let mut cmd = util::cargo();
    cmd.args([
        "tree",
        "--locked",
        "-e",
        "normal",
        "--workspace",
        "--no-dedupe",
        "--prefix",
        "depth",
        "-f",
        "{p}",
    ]);
    if meta.has("wintomac-app") {
        cmd.args(["--exclude", "wintomac-app"]);
    }
    let out = util::run_capture(&mut cmd, TREE_DEADLINE)?;
    if !out.status.success() {
        bail!("cargo tree failed: {}", out.stderr.trim());
    }
    Ok(outcome(tauri_problems(&out.stdout)))
}

/// Parses `cargo tree --prefix depth -f {p}` output (one tree per root, depth 0 = the root) and
/// reports every root that reaches a `tauri` or `tauri-*` package.
fn tauri_problems(tree: &str) -> Vec<String> {
    let mut problems = BTreeSet::new();
    let mut root = String::new();
    for line in tree.lines() {
        let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
        let Ok(depth) = digits.parse::<u32>() else {
            continue;
        };
        let pkg = line[digits.len()..]
            .split_whitespace()
            .next()
            .unwrap_or_default();
        if depth == 0 {
            root = pkg.to_string();
        } else if pkg == "tauri" || pkg.starts_with("tauri-") {
            problems.insert(format!(
                "{root} reaches {pkg} (only wintomac-app may depend on Tauri)"
            ));
        }
    }
    problems.into_iter().collect()
}

// ---------------------------------------------------------------------------------------------
// no tokio runtime in pure crates

/// Pure crates with no tokio of their own: no direct dependency on tokio or a tokio-* crate.
const NO_TOKIO: [&str; 3] = ["wtm-plan", "wtm-compat", "wtm-pe"];
/// The only tokio features any pure crate may end up with: `wtm-model` may use tokio-util's
/// `CancellationToken` (tokio `sync`), which the other pure crates then reach through it.
const PURE_TOKIO_FEATURES: [&str; 1] = ["sync"];

fn step_pure(meta: &Metadata) -> Result<StepOutcome> {
    let mut problems = direct_tokio_problems(meta);
    for name in NO_TOKIO.iter().chain(["wtm-model"].iter()) {
        if !meta.has(name) {
            problems.push(format!("{name} is missing from the workspace"));
            continue;
        }
        let out = util::run_capture(
            util::cargo().args([
                "tree", "--locked", "-e", "normal", "-p", name, "--prefix", "none", "-f", "{p}|{f}",
            ]),
            TREE_DEADLINE,
        )?;
        if !out.status.success() {
            bail!("cargo tree -p {name} failed: {}", out.stderr.trim());
        }
        problems.extend(tokio_problems(name, &out.stdout, &PURE_TOKIO_FEATURES));
    }
    Ok(outcome(problems))
}

/// `wtm-plan`, `wtm-compat`, `wtm-pe` must not depend on tokio or any `tokio-*` crate directly.
fn direct_tokio_problems(meta: &Metadata) -> Vec<String> {
    let mut problems = Vec::new();
    for p in meta
        .packages
        .iter()
        .filter(|p| NO_TOKIO.contains(&p.name.as_str()))
    {
        for d in p.deps.iter().filter(|d| d.kind != DepKind::Dev) {
            if d.name == "tokio" || d.name.starts_with("tokio-") {
                problems.push(format!(
                    "{} depends on {} directly (pure crates have no tokio of their own)",
                    p.name, d.name
                ));
            }
        }
    }
    problems
}

/// Checks `cargo tree --prefix none -f "{p}|{f}"` output: tokio, if present at all, may only
/// have features from `allowed` (no runtime, timers, I/O or macros).
fn tokio_problems(krate: &str, tree: &str, allowed: &[&str]) -> Vec<String> {
    let mut problems = BTreeSet::new();
    for line in tree.lines() {
        let (pkg, features) = line.split_once('|').unwrap_or((line, ""));
        if pkg.split_whitespace().next() != Some("tokio") {
            continue;
        }
        for f in features
            .trim()
            .trim_end_matches("(*)")
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty() && *f != "default")
        {
            if !allowed.contains(&f) {
                problems.insert(format!(
                    "{krate} enables tokio feature `{f}` (only {allowed:?} is allowed: no runtime in pure crates)"
                ));
            }
        }
    }
    problems.into_iter().collect()
}

// ---------------------------------------------------------------------------------------------
// cargo deny

fn step_deny() -> Result<StepOutcome> {
    let probe = util::run_capture(util::cargo().args(["deny", "--version"]), TREE_DEADLINE)?;
    if !probe.status.success() {
        return Ok(StepOutcome::Failed(vec![
            "cargo-deny is not installed: `cargo install --locked cargo-deny`".into(),
        ]));
    }
    step_command(
        // Errors only: duplicate-version warnings are informational and would bury the gate.
        util::cargo().args([
            "deny",
            "--log-level",
            "error",
            "--offline",
            "--locked",
            "check",
            "licenses",
            "bans",
        ]),
        DENY_DEADLINE,
    )
}

// ---------------------------------------------------------------------------------------------
// catalog and recipes

fn step_catalog(root: &Path) -> Result<StepOutcome> {
    let dir = root.join("catalog");
    if !dir.is_dir() {
        return Ok(StepOutcome::Skipped(
            "catalog/ does not exist yet (WP-0.5)".into(),
        ));
    }
    let mut problems = toml_problems(root, &dir)?;
    let hook = crate::catalog::check_hook(root)?;
    finish_data_step(&mut problems, hook, "catalog")
}

fn step_recipes(root: &Path) -> Result<StepOutcome> {
    let dir = root.join("recipes");
    if !dir.is_dir() {
        return Ok(StepOutcome::Skipped(
            "recipes/ does not exist yet (WP-1.6)".into(),
        ));
    }
    let mut problems = toml_problems(root, &dir)?;
    let hook = crate::recipes::lint_hook(root)?;
    finish_data_step(&mut problems, hook, "recipes")
}

fn finish_data_step(problems: &mut Vec<String>, hook: Hook, what: &str) -> Result<StepOutcome> {
    if !problems.is_empty() {
        return Ok(StepOutcome::Failed(std::mem::take(problems)));
    }
    Ok(match hook {
        Hook::Done => StepOutcome::Ok,
        Hook::NotYet(owner) => {
            println!(
                "check {what}: generic TOML/sha256 validation passed; the {what} hook is not implemented yet ({owner})"
            );
            StepOutcome::Ok
        }
    })
}

/// Every `*.toml` under `dir` must parse, and every string under a `sha256` key must be 64
/// lowercase hex digits.
fn toml_problems(root: &Path, dir: &Path) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    for f in util::toml_files(dir)? {
        let rel = f.strip_prefix(root).unwrap_or(&f).display().to_string();
        match read(&f)?.parse::<toml::Table>() {
            Err(e) => problems.push(format!("{rel}: {}", e.message())),
            Ok(t) => sha256_problems(&toml::Value::Table(t), &rel, "", &mut problems),
        }
    }
    Ok(problems)
}

fn sha256_problems(v: &toml::Value, file: &str, at: &str, out: &mut Vec<String>) {
    match v {
        toml::Value::Table(t) => {
            for (k, v) in t {
                let path = if at.is_empty() {
                    k.clone()
                } else {
                    format!("{at}.{k}")
                };
                if k == "sha256" {
                    match v.as_str() {
                        Some(s) if is_sha256(s) => {}
                        _ => out.push(format!(
                            "{file}: {path} is not 64 lowercase hex digits: {v}"
                        )),
                    }
                } else {
                    sha256_problems(v, file, &path, out);
                }
            }
        }
        toml::Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                sha256_problems(v, file, &format!("{at}[{i}]"), out);
            }
        }
        _ => {}
    }
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ---------------------------------------------------------------------------------------------
// sidecars

/// `bundle.externalBin`: each `binaries/<name>`; Tauri puts `<name>` in the app's
/// `Contents/MacOS`, and tauri-build refuses to compile the app when one is missing.
const TAURI_CONF: &str = "app/src-tauri/tauri.conf.json";
/// `SIDECARS`: what a debug build gets placeholders for and a release build refuses to miss.
const APP_BUILD_RS: &str = "app/src-tauri/build.rs";
/// `SIDECARS`: `[cargo package, built binary, sidecar]`, what a bundle build builds in release.
const BUILD_SIDECARS: &str = "app/scripts/build-sidecars.mjs";
/// `DYLD_EXEC`: the binary the core runs from beside its own (`dyld_exec_path`).
const CORE_WIRING: &str = "crates/wintomac-core/src/wiring.rs";

/// The four files the step reads.
struct SidecarSources {
    tauri_conf: String,
    build_rs: String,
    build_sidecars: String,
    wiring: String,
}

fn step_sidecars(root: &Path, meta: &Metadata) -> Result<StepOutcome> {
    let src = SidecarSources {
        tauri_conf: read(&root.join(TAURI_CONF))?,
        build_rs: read(&root.join(APP_BUILD_RS))?,
        build_sidecars: read(&root.join(BUILD_SIDECARS))?,
        wiring: read(&root.join(CORE_WIRING))?,
    };
    let mut problems = sidecar_problems(&src, Some(meta));
    // An unreadable `externalBin` is a problem already.
    let shipped = external_bins(&src.tauri_conf).unwrap_or_default();
    problems.extend(placeholders_beside(
        &shipped,
        &meta.target_directory.join("debug"),
    ));
    Ok(outcome(problems))
}

/// What a debug build of the app left in `debug_dir` (`target/debug`), where tauri-build copies
/// every `externalBin` and the core looks for `wtm-dyld-exec`: never a sidecar placeholder
/// (`app/src-tauri/sidecar_placeholder.rs`). Read from disk, with no build: the step runs after
/// `clippy` and `bindings`, which compile the app in debug and so run its build script.
fn placeholders_beside(sidecars: &[String], debug_dir: &Path) -> Vec<String> {
    let found: Vec<&str> = sidecars
        .iter()
        .filter(|name| sidecar_placeholder::is_placeholder(&debug_dir.join(name)))
        .map(String::as_str)
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "{} holds a sidecar placeholder (a script that exits 127) as {}. A debug build of the \
         app must not leave one beside its binary, where the core looks for the binaries it \
         runs: {APP_BUILD_RS} runs tauri-build inside `sidecar_placeholder::around`. Remove the \
         file if a build from before that rule left it",
        debug_dir.display(),
        found.join(", ")
    )]
}

/// The three lists change together (M4 contracts C12): `externalBin` decides what the bundle
/// carries, `build.rs` what a debug build may lack, `build-sidecars.mjs` what a bundle build
/// builds. With `meta`, each sidecar must also be a workspace binary.
fn sidecar_problems(src: &SidecarSources, meta: Option<&Metadata>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut need = |what: &str, found: Option<Vec<String>>| {
        if found.is_none() {
            problems.push(format!("cannot read {what}"));
        }
        found
    };
    let external = need(
        &format!("bundle.externalBin (each `binaries/<name>`) in {TAURI_CONF}"),
        external_bins(&src.tauri_conf),
    );
    let placeholders = need(
        &format!("`const SIDECARS: [&str; N]` (once, with N entries) in {APP_BUILD_RS}"),
        rust_str_array(&src.build_rs, "const SIDECARS"),
    );
    let built = need(
        &format!("`const SIDECARS` (once, [package, binary, sidecar] rows) in {BUILD_SIDECARS}"),
        sidecar_rows(&src.build_sidecars),
    );
    let beside = need(
        &format!("`const DYLD_EXEC: &str` in {CORE_WIRING}"),
        const_str(&src.wiring, "DYLD_EXEC").map(|s| vec![s]),
    );
    let (Some(external), Some(placeholders), Some(built), Some(beside)) =
        (external, placeholders, built, beside)
    else {
        return problems;
    };
    let rows: Vec<&[String]> = built.chunks(3).collect();
    let names = |l: &[String]| l.iter().cloned().collect::<BTreeSet<_>>();
    let shipped = names(&external);
    let in_build_rs = names(&placeholders);
    let in_script: BTreeSet<String> = rows.iter().map(|r| r[2].clone()).collect();
    if shipped != in_build_rs || shipped != in_script {
        problems.push(format!(
            "the sidecar lists differ: {TAURI_CONF} externalBin {shipped:?}, {APP_BUILD_RS} \
             SIDECARS {in_build_rs:?}, {BUILD_SIDECARS} SIDECARS {in_script:?} (they change \
             together: tauri-build refuses a missing externalBin)"
        ));
    }
    for (file, listed, unique) in [
        (TAURI_CONF, external.len(), shipped.len()),
        (APP_BUILD_RS, placeholders.len(), in_build_rs.len()),
        (BUILD_SIDECARS, rows.len(), in_script.len()),
    ] {
        if unique != listed {
            problems.push(format!("{file} names a sidecar twice"));
        }
    }
    for name in &beside {
        if !shipped.contains(name) {
            problems.push(format!(
                "the core runs {name} from beside its own binary ({CORE_WIRING}) but \
                 {TAURI_CONF} externalBin does not ship it: the app would leave every \
                 winetricks verb pending"
            ));
        }
    }
    if let Some(meta) = meta {
        for r in &rows {
            let (package, bin) = (&r[0], &r[1]);
            let has_bin = meta.packages.iter().any(|p| {
                &p.name == package
                    && p.targets
                        .iter()
                        .any(|t| &t.name == bin && t.kinds.iter().any(|k| k == "bin"))
            });
            if !has_bin {
                problems.push(format!(
                    "{BUILD_SIDECARS}: the workspace has no package {package} with a binary {bin}"
                ));
            }
        }
    }
    problems
}

/// `bundle.externalBin` without the `binaries/` each entry must start with.
fn external_bins(tauri_conf: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(tauri_conf).ok()?;
    v["bundle"]["externalBin"]
        .as_array()?
        .iter()
        .map(|b| b.as_str()?.strip_prefix("binaries/").map(str::to_string))
        .collect()
}

/// The declaration `decl … = [ … ]` of a Rust or JavaScript source without its comments: what is
/// between `decl` and its `=` (a Rust type), and the array, brackets included. A commented-out
/// entry is therefore not in the array, as it is not for rustc or node. Literals in the array are
/// copied whole, so a `//`, a bracket or the other quote inside one is not read as anything
/// else. `None` when `decl` is not in `src` exactly once (a second one, commented out or not,
/// is not told from the first) or the array does not close.
fn array_after(src: &str, decl: &str) -> Option<(String, String)> {
    let mut found = src.match_indices(decl);
    let (at, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let mut chars = src[at + decl.len()..].chars().peekable();
    let (mut header, mut array) = (String::new(), String::new());
    let mut assigned = false;
    let mut depth = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|&c| c == '\n');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                // Rust's block comments nest. JavaScript's do not, but one with a `/*` inside
                // that hides a row here leaves node a `*/` it cannot parse.
                let (mut open, mut prev) = (1usize, ' ');
                while open > 0 {
                    let c = chars.next()?;
                    (open, prev) = match (prev, c) {
                        ('/', '*') => (open + 1, ' '),
                        ('*', '/') => (open - 1, ' '),
                        _ => (open, c),
                    };
                }
            }
            '"' | '\'' if depth > 0 => {
                array.push(c);
                loop {
                    let inside = chars.next()?;
                    array.push(inside);
                    if inside == '\\' {
                        array.push(chars.next()?);
                    } else if inside == c {
                        break;
                    }
                }
            }
            '=' if !assigned => assigned = true,
            '[' if assigned => {
                depth += 1;
                array.push(c);
            }
            ']' if depth > 0 => {
                depth -= 1;
                array.push(c);
                if depth == 0 {
                    return Some((header, array));
                }
            }
            _ if depth > 0 => array.push(c),
            _ if !assigned => header.push(c),
            _ => {}
        }
    }
    None
}

/// The literals of `const <NAME>: [&str; N] = [ … ];` in a Rust source. `None` unless the list
/// read here has the `N` entries rustc counts, so a list this reader gets wrong is not compared.
fn rust_str_array(src: &str, decl: &str) -> Option<Vec<String>> {
    let (header, array) = array_after(src, decl)?;
    let declared: usize = header
        .rsplit_once(';')?
        .1
        .trim()
        .strip_suffix(']')?
        .trim()
        .parse()
        .ok()?;
    let literals = quoted(&array);
    (literals.len() == declared).then_some(literals)
}

/// The contents of every `"…"` and `'…'` literal in `src`, in order.
fn quoted(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(at) = rest.find(['"', '\'']) {
        let quote = rest[at..].chars().next().unwrap_or('"');
        let body = &rest[at + 1..];
        let Some(end) = body.find(quote) else { break };
        out.push(body[..end].to_string());
        rest = &body[end + 1..];
    }
    out
}

/// `build-sidecars.mjs`'s `SIDECARS`, flattened: three literals per row, or `None`.
fn sidecar_rows(script: &str) -> Option<Vec<String>> {
    let (_, all) = array_after(script, "const SIDECARS")?;
    let inner = &all[1..all.len() - 1];
    let mut out = Vec::new();
    let mut rest = inner;
    while let Some(at) = rest.find('[') {
        let row = &rest[at..];
        let end = row.find(']')?;
        let cells = quoted(&row[..end]);
        if cells.len() != 3 {
            return None;
        }
        out.extend(cells);
        rest = &row[end + 1..];
    }
    (!out.is_empty()).then_some(out)
}

/// The value of `const <name>: &str = "…";` in a Rust source.
fn const_str(src: &str, name: &str) -> Option<String> {
    let decl = format!("const {name}: &str");
    let rest = &src[src.find(&decl)? + decl.len()..];
    let end = rest.find(';')?;
    quoted(&rest[..end]).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, deps: &[(&str, DepKind, bool)]) -> Package {
        Package {
            name: name.into(),
            manifest_path: PathBuf::from(format!("/ws/{name}/Cargo.toml")),
            edition: "2024".into(),
            license: Some("GPL-3.0-or-later".into()),
            deps: deps
                .iter()
                .map(|(n, k, internal)| Dep {
                    name: (*n).into(),
                    kind: *k,
                    path: internal.then(|| PathBuf::from(format!("/ws/{n}"))),
                })
                .collect(),
            targets: vec![],
        }
    }

    /// The M0 dev-only edge (`wintomac-core -> wtm-testkit` behind `dev-direct-exec`) is gone
    /// (WP-1.10): no normal edge to the test kit is allowed, optional or not.
    #[test]
    fn deps_refuse_a_normal_edge_to_the_test_kit() {
        for krate in ["wintomac-core", "wintomac-cli"] {
            let p = pkg(krate, &[("wtm-testkit", DepKind::Normal, true)]);
            let m = meta(vec![p, pkg("wtm-testkit", &[])]);
            assert!(
                dep_problems(&m)
                    .iter()
                    .any(|s| s.starts_with(&format!("{krate} -> wtm-testkit"))),
                "{krate}: {:?}",
                dep_problems(&m)
            );
        }
        // As a dev-dependency it stays fine.
        let core = pkg("wintomac-core", &[("wtm-testkit", DepKind::Dev, true)]);
        let m = meta(vec![core, pkg("wtm-testkit", &[])]);
        assert_eq!(dep_problems(&m), Vec::<String>::new());
    }

    fn meta(pkgs: Vec<Package>) -> Metadata {
        Metadata {
            default_members: pkgs.iter().map(|p| p.name.clone()).collect(),
            packages: pkgs,
            target_directory: PathBuf::from("/ws/target"),
        }
    }

    #[test]
    fn deps_allow_list_accepts_the_architecture_graph() {
        let m = meta(vec![
            pkg("wtm-model", &[("serde", DepKind::Normal, false)]),
            pkg("wtm-compat", &[("wtm-model", DepKind::Normal, true)]),
            pkg(
                "wtm-plan",
                &[
                    ("wtm-model", DepKind::Normal, true),
                    ("wtm-compat", DepKind::Normal, true),
                    ("wtm-testkit", DepKind::Dev, true),
                ],
            ),
            pkg("wtm-testkit", &[("wtm-model", DepKind::Normal, true)]),
            pkg(
                "xtask",
                &[
                    ("anyhow", DepKind::Normal, false),
                    ("wtm-testkit", DepKind::Normal, true),
                ],
            ),
        ]);
        assert_eq!(dep_problems(&m), Vec::<String>::new());
    }

    #[test]
    fn deps_allow_list_rejects_sideways_edges_unknown_crates_and_misplaced_anyhow() {
        let m = meta(vec![
            pkg("wtm-model", &[]),
            pkg("wtm-compat", &[]),
            pkg("wtm-store", &[]),
            pkg("wtm-supervisor", &[]),
            pkg("wtm-launchspec", &[]),
            // the pure planner must not reach the store, even as a build dependency
            pkg("wtm-plan", &[("wtm-store", DepKind::Build, true)]),
            // domain crates talk to Wine through model traits, never the supervisor
            pkg("wtm-steam", &[("wtm-supervisor", DepKind::Normal, true)]),
            pkg("wintomac-stub", &[("libc", DepKind::Normal, false)]),
            pkg("wtm-store-extra", &[]),
            pkg("wtm-fetch", &[("anyhow", DepKind::Normal, false)]),
            pkg("wtm-it", &[("wintomac-app", DepKind::Normal, true)]),
            pkg("wintomac-app", &[]),
        ]);
        let p = dep_problems(&m);
        assert!(
            p.iter().any(|s| s.starts_with("wtm-plan -> wtm-store")),
            "{p:?}"
        );
        assert!(
            p.iter()
                .any(|s| s.starts_with("wtm-steam -> wtm-supervisor")),
            "{p:?}"
        );
        assert!(
            p.iter().any(|s| s.contains("wintomac-stub is std-only")),
            "{p:?}"
        );
        assert!(
            p.iter()
                .any(|s| s.starts_with("wtm-store-extra is not in the dependency allow-list")),
            "{p:?}"
        );
        assert!(
            p.iter().any(|s| s.contains("wtm-fetch depends on anyhow")),
            "{p:?}"
        );
        assert!(
            p.iter().any(|s| s.starts_with("wtm-it -> wintomac-app")),
            "{p:?}"
        );
        assert_eq!(p.len(), 6, "{p:?}");
    }

    #[test]
    fn deps_dev_dependency_on_testkit_is_allowed_but_not_as_a_normal_dependency() {
        let m = meta(vec![
            pkg("wtm-testkit", &[]),
            pkg("wtm-model", &[("wtm-testkit", DepKind::Dev, true)]),
            pkg("wtm-pe", &[("wtm-testkit", DepKind::Normal, true)]),
        ]);
        let p = dep_problems(&m);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].starts_with("wtm-pe -> wtm-testkit"), "{p:?}");
    }

    #[test]
    fn deps_every_architecture_crate_is_in_the_allow_list() {
        for name in CORE_DEPS.iter().chain(&[
            "wintomac-core",
            "wintomac-cli",
            "wintomac-app",
            "wintomac-stub",
            "wtm-keyhelper",
            "wtm-dyld-exec",
            "wtm-testkit",
            "wtm-it",
            "xtask",
        ]) {
            assert!(allowed(name).is_some(), "{name}");
        }
    }

    #[test]
    fn tauri_tree_parser_finds_offending_roots() {
        let tree = "\
0wintomac-core v0.1.0 (/ws/crates/wintomac-core)
1wtm-model v0.1.0 (/ws/crates/wtm-model)
2serde v1.0.229
0wtm-plan v0.1.0 (/ws/crates/wtm-plan)
1tauri-utils v2.10.2
2serde v1.0.229
0wtm-pe v0.1.0 (/ws/crates/wtm-pe)
1tauri v2.12.5
";
        assert_eq!(
            tauri_problems(tree),
            vec![
                "wtm-pe reaches tauri (only wintomac-app may depend on Tauri)".to_string(),
                "wtm-plan reaches tauri-utils (only wintomac-app may depend on Tauri)".to_string(),
            ]
        );
        assert!(tauri_problems("0wintomac-core v0.1.0\n1serde v1\n1tauritis v1\n").is_empty());
    }

    #[test]
    fn pure_tokio_parser() {
        let model_ok =
            "wtm-model v0.1.0 (/ws)|specta\ntokio-util v0.7.20|default\ntokio v1.54.1|sync\n";
        assert!(tokio_problems("wtm-model", model_ok, &PURE_TOKIO_FEATURES).is_empty());
        // wtm-plan reaching tokio (sync) through wtm-model is fine…
        let via_model = "wtm-plan v0.1.0 (/ws)|\nwtm-model v0.1.0|\ntokio v1.54.1|sync (*)\n";
        assert!(tokio_problems("wtm-plan", via_model, &PURE_TOKIO_FEATURES).is_empty());
        // …a runtime, timers or macros are not.
        let model_rt = "wtm-model v0.1.0 (/ws)|\ntokio v1.54.1|rt,sync,time\n";
        let p = tokio_problems("wtm-model", model_rt, &PURE_TOKIO_FEATURES);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(tokio_problems("wtm-pe", "wtm-pe v0.1.0|\n", &PURE_TOKIO_FEATURES).is_empty());
    }

    #[test]
    fn pure_crates_must_not_depend_on_tokio_directly() {
        let m = meta(vec![
            pkg("wtm-model", &[("tokio-util", DepKind::Normal, false)]),
            pkg("wtm-plan", &[("tokio", DepKind::Normal, false)]),
            pkg(
                "wtm-pe",
                &[
                    ("tokio-util", DepKind::Normal, false),
                    ("tokio", DepKind::Dev, false),
                ],
            ),
            pkg("wtm-compat", &[("serde", DepKind::Normal, false)]),
        ]);
        let p = direct_tokio_problems(&m);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(
            p[0].starts_with("wtm-plan depends on tokio directly"),
            "{p:?}"
        );
        assert!(
            p[1].starts_with("wtm-pe depends on tokio-util directly"),
            "{p:?}"
        );
    }

    #[test]
    fn unsafe_attribute_scanner() {
        assert!(has_attr(
            "//! doc\n#![ forbid( unsafe_code ) ]\nfn f(){}",
            "#![forbid(unsafe_code)]"
        ));
        assert!(!has_attr(
            "#![deny(unsafe_code)]",
            "#![forbid(unsafe_code)]"
        ));
        assert_eq!(
            count_allows_in("#[allow(unsafe_code)]\nmod ffi;\n#![allow(unsafe_code)]"),
            (1, 1)
        );
        assert_eq!(
            count_allows_in("#[allow( unsafe_code )] mod a; #[allow(unsafe_code)] mod b;"),
            (2, 0)
        );
    }

    #[test]
    fn sha256_validation_walks_tables_and_arrays() {
        let good = "a".repeat(64);
        let src = format!(
            "[[runtime]]\nid = \"x\"\nsha256 = \"{good}\"\n[[runtime]]\nsha256 = \"ABC\"\n[nested.deep]\nsha256 = 5\n"
        );
        let t: toml::Table = src.parse().expect("toml");
        let mut out = Vec::new();
        sha256_problems(&toml::Value::Table(t), "catalog/x.toml", "", &mut out);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(
            out.iter().any(|p| p.contains("runtime[1].sha256")),
            "{out:?}"
        );
        assert!(
            out.iter().any(|p| p.contains("nested.deep.sha256")),
            "{out:?}"
        );
        assert!(is_sha256(&good));
        assert!(!is_sha256(&"A".repeat(64)));
        assert!(!is_sha256(&"a".repeat(63)));
    }

    #[test]
    fn metadata_parser_reads_members_deps_and_targets() {
        let v: Value = serde_json::from_str(
            r#"{
              "packages": [{
                "id": "path+file:///ws/crates/wtm-plan#0.1.0", "name": "wtm-plan",
                "manifest_path": "/ws/crates/wtm-plan/Cargo.toml", "edition": "2024",
                "license": "GPL-3.0-or-later",
                "dependencies": [
                  {"name": "wtm-model", "kind": null, "path": "/ws/crates/wtm-model"},
                  {"name": "proptest", "kind": "dev"}
                ],
                "targets": [{"kind": ["lib"], "src_path": "/ws/crates/wtm-plan/src/lib.rs"}]
              }],
              "workspace_default_members": ["path+file:///ws/crates/wtm-plan#0.1.0"],
              "target_directory": "/ws/target"
            }"#,
        )
        .expect("json");
        let m = Metadata::from_json(&v).expect("parse");
        assert_eq!(m.packages.len(), 1);
        let p = &m.packages[0];
        assert_eq!(p.deps[0].kind, DepKind::Normal);
        assert!(p.deps[0].path.is_some());
        assert_eq!(p.deps[1].kind, DepKind::Dev);
        assert_eq!(roots(p).count(), 1);
        assert!(m.default_members.contains("wtm-plan"));
        assert_eq!(m.target_directory, Path::new("/ws/target"));
    }

    fn sidecar_sources(external: &[&str], build_rs: &[&str], script: &[&str]) -> SidecarSources {
        let bins: Vec<String> = external
            .iter()
            .map(|n| format!("\"binaries/{n}\""))
            .collect();
        let lits: Vec<String> = build_rs.iter().map(|n| format!("\"{n}\"")).collect();
        let rows: Vec<String> = script
            .iter()
            .map(|n| format!("  ['{n}', '{n}', '{n}']"))
            .collect();
        SidecarSources {
            tauri_conf: format!(
                "{{\"bundle\": {{\"targets\": [\"app\"], \"externalBin\": [{}]}}}}",
                bins.join(", ")
            ),
            build_rs: format!(
                "/// `bundle.externalBin`\nconst SIDECARS: [&str; {}] = [{}];\nconst MARKER: &str = \"#!/bin/sh\";\n",
                lits.len(),
                lits.join(", ")
            ),
            build_sidecars: format!(
                "/** [cargo package, built binary name, sidecar name] */\nconst SIDECARS = [\n{}\n];\nconst DEADLINE_MS = [1][0];\n",
                rows.join(",\n")
            ),
            wiring: "/// The wrapper.\npub const DYLD_EXEC: &str = \"wtm-dyld-exec\";\npub const OTHER: &str = \"x\";\n"
                .into(),
        }
    }

    const THREE: [&str; 3] = ["wintomac-stub", "wtm-keyhelper", "wtm-dyld-exec"];

    #[test]
    fn sidecars_three_equal_lists_with_the_core_s_wrapper_pass() {
        let src = sidecar_sources(&THREE, &THREE, &THREE);
        assert_eq!(sidecar_problems(&src, None), Vec::<String>::new());
        // The order is free; the names are what Tauri, the build script and the bundle share.
        let src = sidecar_sources(
            &THREE,
            &["wtm-dyld-exec", "wintomac-stub", "wtm-keyhelper"],
            &THREE,
        );
        assert_eq!(sidecar_problems(&src, None), Vec::<String>::new());
    }

    /// K1-23 as it stood: all three lists agree, and none ships the wrapper the core looks for
    /// beside its binary, so the app left every winetricks verb pending.
    #[test]
    fn sidecars_refuse_lists_that_agree_but_do_not_ship_the_core_s_wrapper() {
        let two = &THREE[..2];
        let p = sidecar_problems(&sidecar_sources(two, two, two), None);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(
            p[0].starts_with("the core runs wtm-dyld-exec from beside its own binary"),
            "{p:?}"
        );
    }

    #[test]
    fn sidecars_refuse_a_list_that_lags_the_others() {
        let two = &THREE[..2];
        for (external, build_rs, script) in [
            (two, &THREE[..], &THREE[..]),
            (&THREE[..], two, &THREE[..]),
            (&THREE[..], &THREE[..], two),
        ] {
            let p = sidecar_problems(&sidecar_sources(external, build_rs, script), None);
            assert!(
                p.iter().any(|s| s.starts_with("the sidecar lists differ")),
                "{p:?}"
            );
            // Only a list Tauri bundles from can lose the wrapper for the shipped app.
            assert_eq!(
                p.iter().any(|s| s.starts_with("the core runs")),
                external.len() == 2,
                "{p:?}"
            );
        }
        let twice = [
            "wintomac-stub",
            "wtm-keyhelper",
            "wtm-dyld-exec",
            "wtm-dyld-exec",
        ];
        let p = sidecar_problems(&sidecar_sources(&THREE, &twice, &THREE), None);
        assert_eq!(p, vec![format!("{APP_BUILD_RS} names a sidecar twice")]);
    }

    #[test]
    fn sidecars_must_be_workspace_binaries_and_unreadable_lists_are_named() {
        let bin = |name: &str| {
            let mut p = pkg(name, &[]);
            p.targets = vec![Target {
                name: name.into(),
                kinds: vec!["bin".into()],
                src_path: PathBuf::from("/ws/src/main.rs"),
            }];
            p
        };
        let src = sidecar_sources(&THREE, &THREE, &THREE);
        let all = meta(THREE.iter().map(|n| bin(n)).collect());
        assert_eq!(sidecar_problems(&src, Some(&all)), Vec::<String>::new());
        // A library of that name is not a sidecar to build.
        let m = meta(vec![
            bin("wintomac-stub"),
            bin("wtm-keyhelper"),
            pkg("wtm-dyld-exec", &[]),
        ]);
        let p = sidecar_problems(&src, Some(&m));
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(
            p[0].contains("no package wtm-dyld-exec with a binary wtm-dyld-exec"),
            "{p:?}"
        );

        let mut broken = sidecar_sources(&THREE, &THREE, &THREE);
        broken.tauri_conf = "{\"bundle\": {\"externalBin\": [\"elsewhere/wintomac-stub\"]}}".into();
        broken.build_rs = "const OTHER: [&str; 1] = [\"x\"];".into();
        broken.build_sidecars = "const SIDECARS = [['a', 'b']];".into();
        broken.wiring = "pub const DYLD_EXEC: usize = 3;".into();
        let p = sidecar_problems(&broken, None);
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(p.iter().all(|s| s.starts_with("cannot read ")), "{p:?}");
    }

    /// A commented-out entry is not in the list: node and rustc do not see it, so the step must
    /// not count it (the natural way to switch a sidecar off for a while).
    #[test]
    fn sidecars_do_not_count_commented_out_entries() {
        let differ = |src: &SidecarSources| {
            let p = sidecar_problems(src, None);
            assert!(
                p.iter().any(|s| s.starts_with("the sidecar lists differ")),
                "{p:?}"
            );
        };
        // build-sidecars.mjs with the wrapper's row behind `//`, then behind `/* */`: node builds
        // two sidecars.
        for row in [
            "  // ['wtm-dyld-exec', 'wtm-dyld-exec', 'wtm-dyld-exec']",
            "  /* ['wtm-dyld-exec', 'wtm-dyld-exec', 'wtm-dyld-exec'] */",
        ] {
            let mut src = sidecar_sources(&THREE, &THREE, &THREE);
            src.build_sidecars = format!(
                "const SIDECARS = [\n  ['wintomac-stub', 'wintomac-stub', 'wintomac-stub'],\n  \
                 ['wtm-keyhelper', 'wtm-keyhelper', 'wtm-keyhelper']\n{row}\n];\n"
            );
            differ(&src);
        }
        // build.rs with the wrapper behind `/* */` (nested too), then behind `//`: rustc sees two.
        for list in [
            "[\"wintomac-stub\", \"wtm-keyhelper\" /* , \"wtm-dyld-exec\" */]",
            "[\"wintomac-stub\", \"wtm-keyhelper\" /* /* , */ \"wtm-dyld-exec\" */]",
            "[\n    \"wintomac-stub\",\n    \"wtm-keyhelper\",\n    // \"wtm-dyld-exec\",\n]",
        ] {
            let mut src = sidecar_sources(&THREE, &THREE, &THREE);
            src.build_rs = format!("const SIDECARS: [&str; 2] = {list};\n");
            differ(&src);
        }
    }

    /// Comments around and inside a list do not hide or add anything, whatever is in them.
    #[test]
    fn sidecars_read_lists_through_their_comments() {
        let mut src = sidecar_sources(&THREE, &THREE, &THREE);
        src.build_rs = "/// `bundle.externalBin` = [\"not-this\"]\n\
             const SIDECARS: [&str; 3] /* = [\"x\"] */ = [\n    \
             \"wintomac-stub\", // the exporter's launcher ]\n    \
             \"wtm-keyhelper\", /* \"it's\" [frozen */\n    \
             \"wtm-dyld-exec\",\n];\n"
            .into();
        src.build_sidecars = "// SIDECARS = [['a', 'a', 'a']];\n\
             const SIDECARS = [\n  \
             ['wintomac-stub', 'wintomac-stub', 'wintomac-stub'], // don't [\n  \
             ['wtm-keyhelper', /* 'x', */ 'wtm-keyhelper', 'wtm-keyhelper'],\n  \
             ['wtm-dyld-exec', 'wtm-dyld-exec', 'wtm-dyld-exec']\n];\n"
            .into();
        assert_eq!(sidecar_problems(&src, None), Vec::<String>::new());
        // A literal is copied whole: what looks like a comment or a bracket inside one is not.
        assert_eq!(
            array_after("const A: [&str; 2] = [\"a//b\", 'c]d\\'e'];", "const A"),
            Some((": [&str; 2] ".into(), "[\"a//b\", 'c]d\\'e']".into()))
        );
    }

    /// A list the step cannot be sure of is unreadable, which fails the step: a declaration
    /// that is there twice (one of them commented out, say), and a `build.rs` list whose
    /// entries are not as many as its type says.
    #[test]
    fn sidecars_refuse_a_list_they_cannot_be_sure_of() {
        let unreadable = |src: &SidecarSources, what: &str| {
            let p = sidecar_problems(src, None);
            assert_eq!(p.len(), 1, "{p:?}");
            assert!(
                p[0].starts_with("cannot read ") && p[0].contains(what),
                "{p:?}"
            );
        };
        let good = sidecar_sources(&THREE, &THREE, &THREE);

        let mut src = sidecar_sources(&THREE, &THREE, &THREE);
        src.build_sidecars = format!(
            "// const SIDECARS = [['a', 'a', 'a']];\n{}",
            good.build_sidecars
        );
        unreadable(&src, BUILD_SIDECARS);

        let mut src = sidecar_sources(&THREE, &THREE, &THREE);
        src.build_rs = format!(
            "/* const SIDECARS: [&str; 1] = [\"a\"]; */\n{}",
            good.build_rs
        );
        unreadable(&src, APP_BUILD_RS);

        for decl in [
            // rustc would refuse these two; the reader and the type disagree.
            "const SIDECARS: [&str; 3] = [\"wintomac-stub\", \"wtm-keyhelper\"];",
            "const SIDECARS: [&str; 2] = [\"wintomac-stub\", \"wtm-keyhelper\", \"wtm-dyld-exec\"];",
            // No length to compare with.
            "const SIDECARS: &[&str] = &[\"wintomac-stub\", \"wtm-keyhelper\", \"wtm-dyld-exec\"];",
            // The array does not close.
            "const SIDECARS: [&str; 3] = [\"wintomac-stub\", \"wtm-keyhelper\", \"wtm-dyld-exec\"",
        ] {
            let mut src = sidecar_sources(&THREE, &THREE, &THREE);
            src.build_rs = decl.into();
            unreadable(&src, APP_BUILD_RS);
        }
    }

    /// What the app's build script must never leave: a placeholder where the core looks for
    /// the wrapper. A binary there, or nothing, is fine.
    #[test]
    fn sidecars_refuse_a_placeholder_beside_the_app_s_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let debug = tmp.path().join("debug");
        std::fs::create_dir(&debug).unwrap();
        let shipped: Vec<String> = THREE.iter().map(|n| n.to_string()).collect();
        assert_eq!(placeholders_beside(&shipped, &debug), Vec::<String>::new());

        std::fs::write(debug.join("wintomac-stub"), b"\xcf\xfa\xed\xfe a binary").unwrap();
        std::fs::write(
            debug.join("wtm-dyld-exec"),
            format!(
                "{} (app/src-tauri/build.rs)\necho 'placeholder' >&2\nexit 127\n",
                sidecar_placeholder::MARKER
            ),
        )
        .unwrap();
        let p = placeholders_beside(&shipped, &debug);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(
            p[0].starts_with(&format!(
                "{} holds a sidecar placeholder (a script that exits 127) as wtm-dyld-exec. ",
                debug.display()
            )),
            "{p:?}"
        );
        // Every one is named, in one problem.
        std::fs::copy(debug.join("wtm-dyld-exec"), debug.join("wtm-keyhelper")).unwrap();
        let p = placeholders_beside(&shipped, &debug);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains(" as wtm-keyhelper, wtm-dyld-exec. "), "{p:?}");
        std::fs::remove_file(debug.join("wtm-keyhelper")).unwrap();
        // Only what the app ships is looked at.
        assert_eq!(
            placeholders_beside(&shipped[..2], &debug),
            Vec::<String>::new()
        );
    }

    /// The lists of this tree (no cargo call: the step itself adds the workspace's binaries).
    #[test]
    fn sidecars_of_this_tree_agree_and_ship_what_the_core_runs_beside_itself() {
        let root = util::repo_root();
        let src = SidecarSources {
            tauri_conf: read(&root.join(TAURI_CONF)).unwrap(),
            build_rs: read(&root.join(APP_BUILD_RS)).unwrap(),
            build_sidecars: read(&root.join(BUILD_SIDECARS)).unwrap(),
            wiring: read(&root.join(CORE_WIRING)).unwrap(),
        };
        assert_eq!(sidecar_problems(&src, None), Vec::<String>::new());
        assert_eq!(
            const_str(&src.wiring, "DYLD_EXEC").as_deref(),
            Some("wtm-dyld-exec")
        );
    }
}
