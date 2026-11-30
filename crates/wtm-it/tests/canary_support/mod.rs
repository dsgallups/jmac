//! Shared body of WP-1.7's canary cases (`canary_*.rs`): one matrix case per test, each in its
//! own `WineCase` (wine lock, memory floor, `wineserver -k` and a leak sweep that fails the case),
//! judged by `wtm_diag::canary` from the test app's own lines (CCR-0R.2-3) and its readback
//! (CCR-0R.2-2), and compared with `tests/wine/expectations.toml` / `risk.toml`.
//!
//! Two launchers (`WTM_CANARY_LAUNCHER`):
//! - `product` (the default, and the acceptance gate): the `wintomac` CLI's `run --exe <app>
//!   --renderer <r> --timeout <s> -- <args>`, so the case goes through the real shim, planner and
//!   supervisor, then `wintomac doctor --leaks`. The CLI is `$WINTOMAC_CLI`, else this checkout's
//!   `target/debug/wintomac`; it re-enters the case's lock through `case.lock_env()`. It runs
//!   only on the scratch root in `$WINTOMAC_HOME` (`WineCase::cli_command` sets it explicitly):
//!   the case fails before taking a lock when that is unset or resolves to the signed-in
//!   `$DEV/home`, which a debug CLI would otherwise use and migrate.
//! - `direct`: M0's tools, for recording verdicts before WP-1.3b and WP-1.5 merge: a clone of the
//!   `DevArtifacts` template per case, the renderer applied from the catalog's own install
//!   strategy (env-only, `WINEDLLPATH_<VAR>` prepends, PrefixLink files cloned into the throwaway
//!   prefix, the renderer's env and DLL overrides, `VK_DRIVER_FILES` for its Vulkan driver), and
//!   the app run through `DirectWineExec`. It is a stand-in for the planner, not a second one: it
//!   only reads what `catalog/renderers.toml` says.
//!
//! A case with `requires_env` (the R7 `mfplay` cases need `GST_REGISTRY`) passes
//! `--require-env <KEY>` to its app, which checks the environment it really got and stops before
//! Media Foundation (so before GStreamer could scan into `$HOME/.cache`) with `FAIL mf not run:
//! …` when a key is missing. No plan can answer this: the runtime's `base_env` (where WP-1.2 puts
//! `GST_REGISTRY`) reaches the process through the prefix's `PrefixEnv`, not the plan's `env`. Such
//! a case, like a launch step the product lacks, is a skip naming why (which fails unless
//! `WTM_IT_ALLOW_SKIP=1`), after the case's own cleanup. The direct launcher sets `GST_REGISTRY`
//! itself.
//!
//! A case that forces a renderer must run on it: `--renderer` only heads the chain, so a rejected
//! renderer (not installed, say) falls back, and that verdict is about another renderer
//! (`canary::wrong_renderer`). The case then fails whatever its verdict and expectation.
//!
//! Every case appends a line to `$DEV/it/<run>/canary-results.tsv` and keeps the program's
//! output in `$DEV/it/<run>/canary-logs/<id>.out` (the evidence of tests/wine/README.md).
#![allow(dead_code)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use wtm_diag::canary::{self, Case, CaseKind, Judgement, Matrix, Mode};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::*;
use wtm_testkit::{DevArtifacts, fixtures};

/// Which launcher runs the cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Product,
    Direct,
}

pub fn launcher() -> Launcher {
    match std::env::var("WTM_CANARY_LAUNCHER").as_deref() {
        Ok("direct") => Launcher::Direct,
        _ => Launcher::Product,
    }
}

/// The matrix the runner uses: the repo's files (the same text `wtm-diag` compiles in).
pub fn matrix() -> Matrix {
    let root = wtm_it::repo_root();
    let read =
        |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_else(|e| panic!("read {p}: {e}"));
    Matrix::parse(
        &read("tests/wine/expectations.toml"),
        &read("tests/wine/risk.toml"),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// What a launcher brings back.
pub struct Ran {
    pub lines: Vec<String>,
    pub elapsed_ms: u64,
    /// The renderer that actually ran (the plan's choice for the product launcher).
    pub renderer: Option<String>,
    /// `game_mode=` from the product (`None` for the direct launcher, which has no shim).
    pub game_mode: Option<String>,
}

/// Runs case `id` and asserts its verdict matches the expectation and nothing leaked.
pub async fn run_case(id: &str) {
    let m = matrix();
    let case = m
        .case(id)
        .unwrap_or_else(|| panic!("{id} is not in the canary matrix"))
        .clone();
    assert!(case.runnable(), "{id} is not-planned: it is never run");
    let exe = match wtm_it::testapp(&case.app) {
        Ok(p) => p,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    // The product launcher runs the CLI on `$WINTOMAC_HOME` only: refused (a failure, never a
    // skip) before any lock is taken when that is unset or the signed-in `$DEV/home`.
    if launcher() == Launcher::Product
        && let Err(e) = wtm_it::cli_home()
    {
        panic!("{id}: {e}");
    }
    let opts = CaseOptions {
        fullscreen: case.mode == Mode::Fullscreen,
        ..CaseOptions::default()
    };
    let mut wc = match WineCase::start(&format!("canary_{id}"), opts) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let ran = match launcher() {
        Launcher::Product => match product(&mut wc, &case, &exe) {
            Ok(r) => r,
            // A launch step this build lacks: the case ran nothing (a skip, which fails unless
            // skips are allowed), after the case's own cleanup.
            Err(why) => {
                wc.finish().unwrap_or_else(|e| {
                    panic!("{id}: the case left Wine processes (leaks must be 0): {e}")
                });
                return wtm_it::skipped(&why);
            }
        },
        Launcher::Direct => direct(&mut wc, &case, &exe).await,
    };
    let mut j = canary::judge(&case, &ran.lines);
    let wrong = canary::wrong_renderer(&case, ran.renderer.as_deref());
    if let Some(why) = &wrong {
        j.reason = format!("{} (does not count: {why})", j.reason);
    }
    let focus = wc.focus();
    record(&wc, &case, &j, &ran, focus);
    let report = wc
        .finish()
        .unwrap_or_else(|e| panic!("{id}: the case left Wine processes (leaks must be 0): {e}"));
    if let Some(why) = wrong {
        panic!("{why}");
    }
    // The app refused a precondition (`--require-env`): the case did not run.
    if let Some(why) = j.not_run() {
        return wtm_it::skipped(&format!(
            "{id}: not run: {why}; WTM_CANARY_LAUNCHER=direct measures the case now"
        ));
    }
    eprintln!(
        "{id}: {} ({}) expected {} focus={} leaks={}",
        if j.passed { "pass" } else { "fail" },
        j.reason,
        case.expect.key(),
        focus.key(),
        report.sweep.pids().len()
    );
    assert!(
        case.expect.matches(j.passed),
        "{id}: verdict {} ({}) but expected {}; if this is a new measured verdict, record it in \
         tests/wine/risk.toml [[verdict]] and run `cargo xtask expectations`",
        if j.passed { "pass" } else { "fail" },
        j.reason,
        case.expect.key()
    );
}

/// Appends the case to `<run>/canary-results.tsv` and keeps its output.
fn record(wc: &WineCase, case: &Case, j: &Judgement, ran: &Ran, focus: FocusState) {
    let Some(run_dir) = wc.dir().parent() else {
        return;
    };
    let logs = run_dir.join("canary-logs");
    let _ = std::fs::create_dir_all(&logs);
    let _ = std::fs::write(logs.join(format!("{}.out", case.id)), ran.lines.join("\n"));
    let measured: Vec<String> = case
        .measure
        .iter()
        .filter_map(|k| j.key(k).map(|v| format!("{k}={v}")))
        .collect();
    let line = format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\tfocus={}\t{}\n",
        case.id,
        ran.renderer.as_deref().unwrap_or("-"),
        if j.passed { "pass" } else { "fail" },
        case.expect.key(),
        ran.elapsed_ms,
        j.readback
            .checks
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into()),
        measured.join(" "),
        focus.key(),
        j.reason.replace('\t', " ")
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run_dir.join("canary-results.tsv"))
    {
        let _ = f.write_all(line.as_bytes());
    }
}

// ---------------------------------------------------------------------------------------------
// product

fn cli() -> PathBuf {
    std::env::var_os("WINTOMAC_CLI")
        .map(PathBuf::from)
        .unwrap_or_else(|| wtm_it::repo_root().join("target/debug/wintomac"))
}

/// `Err(why)` when the product does not implement a step the case needs yet (`run` exits 3
/// naming the owner, e.g. WineMetalGL's PrefixLink DLLs before WP-1.2's `wtm_prefix::reconcile`).
fn product(wc: &mut WineCase, case: &Case, exe: &Path) -> Result<Ran, String> {
    let cli = cli();
    assert!(
        cli.is_file(),
        "{} is not built (cargo build -p wintomac-cli)",
        cli.display()
    );
    let mut cmd = wc
        .cli_command(&cli)
        .unwrap_or_else(|e| panic!("{}: {e}", case.id));
    cmd.arg("run")
        .arg("--exe")
        .arg(exe)
        .arg("--timeout")
        .arg(case.timeout_s.to_string());
    if let Some(r) = case.renderer() {
        cmd.arg("--renderer").arg(r.as_str());
    }
    cmd.arg("--").args(&case.args);
    let deadline = Duration::from_secs(u64::from(case.timeout_s) + 120);
    let out = wtm_testkit::proc::run_captured(&mut cmd, deadline)
        .unwrap_or_else(|e| panic!("{}: wintomac run: {e}", case.id));
    // `run --exe` prints its keys, then the program's own lines (§16.5); the verdict rules only
    // look at the PASS/FAIL line and the readback keys, which `run`'s keys never use.
    let lines: Vec<String> = out.stdout.lines().map(str::to_owned).collect();
    let key = |k: &str| {
        lines
            .iter()
            .find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')))
            .map(str::to_owned)
    };
    if key("error").as_deref() == Some("not_implemented") {
        let owner = out
            .stderr
            .lines()
            .find_map(|l| l.strip_prefix("jmac: detail: "))
            .unwrap_or("no owner named")
            .to_owned();
        return Err(format!(
            "{}: the product does not implement a step of this launch yet: {} ({owner}); \
             WTM_CANARY_LAUNCHER=direct measures the case now",
            case.id,
            key("message").unwrap_or_default()
        ));
    }
    assert!(
        key("outcome").is_some(),
        "{}: wintomac run printed no outcome; exit {:?}\n{}\n{}",
        case.id,
        out.status,
        out.stdout,
        out.stderr
    );
    // The product's own leak gate after the session, once the prefix's linger is over (§7.2;
    // the case's own sweep in `finish()` runs after this too).
    let t0 = std::time::Instant::now();
    loop {
        let mut doctor = wc
            .cli_command(&cli)
            .unwrap_or_else(|e| panic!("{}: {e}", case.id));
        doctor.args(["doctor", "--leaks"]);
        let d = wtm_testkit::proc::run_captured(&mut doctor, Duration::from_secs(120))
            .unwrap_or_else(|e| panic!("{}: wintomac doctor --leaks: {e}", case.id));
        if d.stdout.lines().any(|l| l == "leaks=0") {
            break;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "{}: wintomac doctor --leaks 30 s after the case: {}",
            case.id,
            d.stdout
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    // A fullscreen row through the product also proves the shim's identity (R1, unattended
    // part): Game Mode at least identified it. FullScreenGrant is WP-1.5's native-feel case.
    let game_mode = key("game_mode");
    if case.mode == Mode::Fullscreen {
        assert!(
            matches!(game_mode.as_deref(), Some("identified" | "paused" | "on")),
            "{}: game_mode={:?}: the shim was not identified",
            case.id,
            game_mode
        );
    }
    Ok(Ran {
        elapsed_ms: key("elapsed_ms").and_then(|v| v.parse().ok()).unwrap_or(0),
        renderer: key("renderer"),
        game_mode,
        lines,
    })
}

// ---------------------------------------------------------------------------------------------
// direct (M0 tools)

fn cp_clone(from: &Path, to: &Path) {
    let r = wtm_testkit::proc::run_captured(
        Command::new("/bin/cp")
            .arg("-c")
            .arg("-f")
            .arg(from)
            .arg(to),
        Duration::from_secs(30),
    )
    .unwrap_or_else(|e| panic!("cp -c {}: {e}", from.display()));
    assert!(r.success(), "cp -c {}: {}", from.display(), r.stderr);
}

/// The renderer of a case applied the way the catalog says (see the module docs): extra env and
/// files cloned into the prefix.
fn apply_renderer(
    dev: &DevArtifacts,
    rt: &InstalledRuntime,
    pfx: &Path,
    renderer: &RendererId,
    driver: Option<&RendererId>,
    env: &mut EnvSet,
) {
    let catalog = dev.catalog();
    let specs = catalog
        .renderer_specs()
        .unwrap_or_else(|e| panic!("catalog renderers: {e:?}"));
    let spec = specs
        .iter()
        .find(|s| &s.id == renderer)
        .unwrap_or_else(|| panic!("renderer {renderer} is not in the catalog"));
    let src = EnvSource::Renderer {
        renderer: renderer.clone(),
    };
    let root = dev
        .renderer_root(renderer)
        .unwrap_or_else(|e| panic!("{renderer} from $DEV: {e}"));
    let root_str = root
        .as_ref()
        .map(|r| r.as_str().to_owned())
        .unwrap_or_default();
    let strategy = spec
        .strategy_for(&rt.spec.lane, &rt.spec.caps)
        .unwrap_or_else(|| {
            panic!(
                "{renderer} has no install strategy on {}",
                rt.spec.artifact.id
            )
        });
    let mut overrides = spec.dll_overrides.clone();
    match strategy {
        InstallStrategy::EnvOnly {} => {}
        InstallStrategy::EnvPrepend { var, dir } => {
            let p = format!("{root_str}/{}", dir.as_str());
            env.prepend_path(var.env_key(), &p, src.clone()).unwrap();
        }
        InstallStrategy::AddOnlyPath { dir } => {
            let p = format!("{root_str}/{}", dir.as_str());
            env.prepend_path("WINEDLLPATH", &p, src.clone()).unwrap();
        }
        InstallStrategy::PrefixLink {
            links,
            overrides: o,
        } => {
            // A throwaway clone: the files are cloned in (APFS), never linked to $DEV's trees.
            for l in links {
                let sys = match l.arch {
                    Bitness::X64 => "system32",
                    Bitness::X86 => "syswow64",
                };
                let from = PathBuf::from(&root_str).join(l.file.as_str());
                let to = pfx
                    .join("drive_c/windows")
                    .join(sys)
                    .join(format!("{}.dll", l.name.as_str()));
                cp_clone(&from, &to);
            }
            overrides.merge(o);
        }
        other => {
            panic!("{renderer}: strategy {other:?} needs the product (WTM_CANARY_LAUNCHER=product)")
        }
    }
    for q in &spec.env {
        let v = q.value.replace("{root}", &root_str);
        match q.op {
            EnvOp::Set => {
                env.set(q.key.clone(), v, src.clone()).unwrap();
            }
            EnvOp::PrependPath => {
                env.prepend_path(&q.key, &v, src.clone()).unwrap();
            }
            EnvOp::AppendPath => {
                env.append_path(&q.key, &v, src.clone()).unwrap();
            }
        }
    }
    if !overrides.is_empty() {
        env.set("WINEDLLOVERRIDES", overrides.to_wine_string(), src.clone())
            .unwrap();
    }
    if let Some(d) = driver {
        let ds = specs
            .iter()
            .find(|s| &s.id == d)
            .unwrap_or_else(|| panic!("driver {d} is not in the catalog"));
        let icd = ds
            .icd
            .as_ref()
            .unwrap_or_else(|| panic!("driver {d} has no ICD"));
        let droot = dev
            .renderer_root(d)
            .unwrap_or_else(|e| panic!("{d} from $DEV: {e}"))
            .unwrap_or_else(|| panic!("{d} has no artifact"));
        env.set(
            "VK_DRIVER_FILES",
            format!("{}/{}", droot.as_str(), icd.as_str()),
            EnvSource::Renderer {
                renderer: d.clone(),
            },
        )
        .unwrap();
    }
}

async fn direct(wc: &mut WineCase, case: &Case, exe: &Path) -> Ran {
    let catalog = wtm_catalog::compiled()
        .unwrap_or_else(|e| panic!("catalog: {e}"))
        .catalog()
        .clone();
    let dev = DevArtifacts::from_env(catalog)
        .unwrap_or_else(|e| panic!("DevArtifacts: {e}"))
        .with_lock(wc.lock_policy());
    let m = matrix();
    let rt = dev
        .installed_runtime(&m.runtime)
        .unwrap_or_else(|e| panic!("{} from $DEV: {e}", m.runtime));
    let template = dev
        .cached_template(&rt)
        .await
        .unwrap_or_else(|e| panic!("template: {e:?}"));
    let session = fixtures::current_session().unwrap();
    let prefix = dev
        .clone_prefix(&template, &rt, &wc.dir().join("prefixes"), "canary")
        .unwrap_or_else(|e| panic!("clone: {e:?}"));
    wc.wine_prefix(&prefix, &rt, &session);
    wc.sweep_runtime(rt.root.as_path());
    let pfx = prefix.pfx.as_path().to_path_buf();
    let t = pfx.join("drive_c/t");
    std::fs::create_dir_all(&t).unwrap();
    cp_clone(exe, &t.join(&case.app));
    if case.app.starts_with("mfplay") {
        for clip in ["clip.mp4", "clip.wmv"] {
            let from = exe.with_file_name(clip);
            assert!(from.is_file(), "{} (cargo xtask testapps)", from.display());
            cp_clone(&from, &t.join(clip));
        }
    }
    let mut env = EnvSet::new();
    let (renderer, driver) = match &case.kind {
        CaseKind::Graphics {
            renderer,
            vulkan_driver,
            ..
        } => (Some(renderer.clone()), vulkan_driver.clone()),
        CaseKind::Program { renderer } => (renderer.clone(), None),
    };
    if let Some(r) = &renderer {
        apply_renderer(&dev, &rt, &pfx, r, driver.as_ref(), &mut env);
    }
    // GStreamer's registry under $DEV, never $HOME/.cache (CCR-0R.2-1 item 3); the product puts it
    // under the data root. `WTM_CANARY_GST_REGISTRY` points a run at a fresh one (a cold scan).
    let registry = std::env::var_os("WTM_CANARY_GST_REGISTRY")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dev.dev_dir().join(format!(
                "it/cache/gstreamer/{}-{}/registry.x86_64.bin",
                rt.spec.artifact.id.name(),
                rt.spec.artifact.sha8()
            ))
        });
    if let Some(d) = registry.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    env.set(
        "GST_REGISTRY",
        registry.display().to_string(),
        EnvSource::Plan,
    )
    .unwrap();
    // DXVK writes `<exe>.dxvk-cache` into the process's cwd (the test's crate dir); keep it in
    // the case dir (the product's plan points it at the shader cache, §11.3).
    env.set(
        "DXVK_STATE_CACHE_PATH",
        wc.dir().display().to_string(),
        EnvSource::Plan,
    )
    .unwrap();
    let exec = wc.direct_exec(rt.clone(), session);
    let handle = exec.register(prefix.clone()).unwrap();
    let program = DosPath::new(format!("C:\\t\\{}", case.app)).unwrap();
    let out = exec
        .run_tool_with_env(
            &handle,
            WineTool::Exe {
                program,
                args: case.args.clone(),
            },
            Duration::from_secs(u64::from(case.timeout_s)),
            &env,
        )
        .await
        .unwrap_or_else(|e| panic!("{}: run: {e:?}", case.id));
    let drained = exec.drain().await;
    let log = std::fs::read(out.log.as_path()).unwrap_or_default();
    let text = String::from_utf8_lossy(&log);
    if let Err(e) = drained {
        panic!("{}: drain: {e:?}", case.id);
    }
    let mut lines = canary::program_lines(&text);
    if out.timed_out {
        lines.push(format!(
            "FAIL runner killed at the {} s deadline",
            case.timeout_s
        ));
    }
    Ran {
        lines,
        elapsed_ms: out.elapsed.0,
        renderer: renderer.map(|r| r.to_string()),
        game_mode: None,
    }
}
