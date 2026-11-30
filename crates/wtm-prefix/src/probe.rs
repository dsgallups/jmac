//! Short Wine probes in a throwaway clone: the template canaries (§9.1 step 4), the media
//! pre-warm (§9.1) and the migration's canary probe (§8.5 step 4).
//!
//! The clone gets its own scratch id, is attached to the host with the runtime, receives the
//! probe programs in `C:\wintomac-canary\`, and each probe runs through `PrefixProcesses::spawn`
//! with its renderer environment, a `LogLine` ready probe on its PASS verdict and its hard
//! deadline: the apps print exactly one verdict line and exit (1 on FAIL), so "ready" is PASS and
//! an exit or the deadline is FAIL. Afterwards everything in the clone is killed (`stop(All,
//! Kill)`: `wineserver -k`) and the clone is deleted, whatever happened.
//!
//! - **One probe process at a time.** After a PASS the probe gets [`EXIT_GRACE`] to exit before
//!   the next one starts; one that hangs in teardown is killed with everything in the clone
//!   (`stop(All, Kill)`; the next probe starts a fresh server). So two GPU canaries never overlap
//!   (MILESTONES "Safety rules"). A FAIL needs nothing: the host has already ended that process.
//! - **One deadline for a run** ([`run_in_clone_until`]): `BuildTemplate` bounds its Wine steps
//!   together (§9.1), so each probe gets at most what is left of it, and a probe whose turn comes
//!   after it fails as a timeout without running.

use crate::error::PrefixError;
use crate::fsops;
use crate::layout::PFX;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::{
    AppliedState, CanaryResult, CancellationToken, DosPath, EventSink, InstalledPrefix,
    InstalledRuntime, LaunchModel, Millis, OverlayManifest, PrefixId, PrefixMeta, PrefixProcesses,
    PrefixRole, ProcClass, ProcessSpec, Program, Qos, ReadyProbe, SessionIo, SignatureId, StopMode,
    StopTarget, UnixPath,
};
use wtm_runtime::CanarySpec;
use wtm_runtime::canary::{CANARY_DIR, CANARY_DOS_DIR};

/// How long a probe that printed PASS gets to exit before the next probe starts.
pub const EXIT_GRACE: Duration = Duration::from_secs(10);

/// The verdict of a probe whose turn came after the run's deadline.
const DEADLINE_PASSED: &str = "not run: the run's deadline passed (timeout)";

/// Where and as what a probe clone runs.
pub struct ProbeEnv<'a> {
    pub host: &'a dyn PrefixProcesses,
    pub runtime: &'a InstalledRuntime,
    /// Where the throwaway clone goes (a hidden directory under it).
    pub scratch: PathBuf,
    /// Probe logs (`<canary id>.log`).
    pub logs: PathBuf,
    pub events: Arc<dyn EventSink>,
    pub cancel: CancellationToken,
}

/// One probe's verdict and its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub result: CanaryResult,
    pub log: PathBuf,
    /// The verdict line (`PASS d3d11`, `FAIL d3d11 CreateDevice …`), or why there was none.
    pub verdict: String,
}

/// A scratch prefix id no other prefix of this process uses: `s-<tag>-<rt8>-<pid><seq><nanos>`.
pub fn unique_scratch_id(tag: &str, rt8: &str) -> Result<PrefixId, PrefixError> {
    PrefixId::new(format!("s-{tag}-{rt8}-{}", unique("").replace('-', "")))
        .map_err(|e| PrefixError::InvalidInput(e.to_string()))
}

fn unique(tag: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!(
        "{tag}-{}-{nanos}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// The verdict line of a probe log, if it printed one (CRLF-tolerant).
pub fn verdict_line(log: &Path) -> Option<String> {
    let bytes = std::fs::read(log).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    text.lines()
        .map(|l| l.trim_end_matches('\r'))
        .rfind(|l| l.starts_with("PASS ") || l.starts_with("FAIL "))
        .map(str::to_owned)
}

/// Runs `probes` in a throwaway clone of `source` (its `pfx/`), copying `extra` files (host path,
/// file name) into `C:\wintomac-canary\` beside the programs. Returns one result per probe, in
/// order; a host error on one probe fails that probe, not the run. Errors are about the clone
/// itself (copy, attach).
pub async fn run_in_clone(
    env: &ProbeEnv<'_>,
    source: &InstalledPrefix,
    probes: &[CanarySpec],
    extra: &[(PathBuf, String)],
) -> Result<Vec<ProbeResult>, PrefixError> {
    run_in_clone_until(env, source, probes, extra, None).await
}

/// [`run_in_clone`] with one deadline for the whole run (`until`; see the module docs).
pub async fn run_in_clone_until(
    env: &ProbeEnv<'_>,
    source: &InstalledPrefix,
    probes: &[CanarySpec],
    extra: &[(PathBuf, String)],
    until: Option<Instant>,
) -> Result<Vec<ProbeResult>, PrefixError> {
    let dir = env.scratch.join(format!(".{}", unique("probe")));
    let clone_id = unique_scratch_id("probe", &env.runtime.spec.artifact.sha8())?;
    let result = run(env, source, probes, extra, &dir, &clone_id, until).await;
    // Whatever happened: end the clone's processes, then delete it.
    let _ = env
        .host
        .stop(&clone_id, StopTarget::All, StopMode::Kill)
        .await;
    let _ = tokio::task::spawn_blocking(move || fsops::remove_tree(&dir)).await;
    result
}

/// Waits up to `grace` for a probe that passed to exit; past it (or if its exit cannot be
/// watched), ends everything in the clone so the next probe runs alone.
async fn settle(env: &ProbeEnv<'_>, clone_id: &PrefixId, pid: i32, grace: Duration) {
    let exited = tokio::task::spawn_blocking(move || wtm_sys::kqueue::wait_exit(pid, grace))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false);
    if !exited {
        let _ = env
            .host
            .stop(clone_id, StopTarget::All, StopMode::Kill)
            .await;
    }
}

async fn run(
    env: &ProbeEnv<'_>,
    source: &InstalledPrefix,
    probes: &[CanarySpec],
    extra: &[(PathBuf, String)],
    dir: &Path,
    clone_id: &PrefixId,
    until: Option<Instant>,
) -> Result<Vec<ProbeResult>, PrefixError> {
    std::fs::create_dir_all(dir).map_err(|e| PrefixError::io("mkdir", dir, e))?;
    let pfx = dir.join(PFX);
    {
        let (src, dst) = (source.pfx.as_path().to_path_buf(), pfx.clone());
        tokio::task::spawn_blocking(move || fsops::clone_tree(&src, &dst))
            .await
            .map_err(|e| PrefixError::Io(format!("clone task: {e}")))??;
    }
    let canary_dir = pfx.join(CANARY_DIR);
    std::fs::create_dir_all(&canary_dir).map_err(|e| PrefixError::io("mkdir", &canary_dir, e))?;
    let mut missing = Vec::new();
    for p in probes {
        if p.exe.is_file() {
            std::fs::copy(&p.exe, canary_dir.join(&p.app))
                .map_err(|e| PrefixError::io("copy", &p.exe, e))?;
        } else {
            missing.push(p.app.clone());
        }
    }
    for (from, name) in extra {
        std::fs::copy(from, canary_dir.join(name)).map_err(|e| PrefixError::io("copy", from, e))?;
    }
    let meta = PrefixMeta {
        schema: PrefixMeta::SCHEMA,
        id: clone_id.clone(),
        role: PrefixRole::Scratch,
        runtime: env.runtime.spec.artifact.clone(),
        sync: source.meta.sync,
        template: source.meta.template.clone(),
        drives: source.meta.drives.clone(),
        user_dirs: source.meta.user_dirs.clone(),
        overlay: OverlayManifest::default(),
        applied: AppliedState::default(),
        runtime_path_at_fixup: env.runtime.root.clone(),
        profile_rev: source.meta.profile_rev,
    };
    let clone = InstalledPrefix::at(
        meta,
        UnixPath::new(dir).map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
    );
    env.host.attach(&clone, env.runtime).await?;
    std::fs::create_dir_all(&env.logs).map_err(|e| PrefixError::io("mkdir", &env.logs, e))?;
    let io = SessionIo {
        dir: UnixPath::new(&env.logs).map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
        events: env.events.clone(),
        cancel: env.cancel.clone(),
    };
    let mut out = Vec::new();
    for p in probes {
        if env.cancel.is_cancelled() {
            return Err(PrefixError::Core(wtm_model::CoreError::cancelled()));
        }
        let log = env.logs.join(format!("{}.log", p.id));
        let _ = std::fs::remove_file(&log);
        let started = Instant::now();
        let left = until.map(|u| u.saturating_duration_since(started));
        let (passed, verdict) = if missing.contains(&p.app) {
            (false, format!("{} is not built", p.exe.display()))
        } else if left.is_some_and(|l| l.is_zero()) {
            (false, DEADLINE_PASSED.to_owned())
        } else {
            let deadline = left.map_or(p.deadline, |l| l.min(p.deadline));
            let spec = ProcessSpec {
                prefix: clone_id.clone(),
                program: Program {
                    exe: DosPath::new(format!("{CANARY_DOS_DIR}\\{}", p.app))
                        .map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
                    args: p.args.clone(),
                    cwd: None,
                },
                extra_env: p.env.clone(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Tool,
                qos: Qos::UserInitiated,
                log: UnixPath::new(&log).map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
                ready: ReadyProbe::LogLine {
                    contains: p.pass_line.clone(),
                },
                ready_deadline: Millis::from(deadline),
            };
            match env.host.spawn(spec, &io).await {
                Ok(child) => {
                    let left = until.map(|u| u.saturating_duration_since(Instant::now()));
                    let grace = left.map_or(EXIT_GRACE, |l| l.min(EXIT_GRACE));
                    settle(env, clone_id, child.pid, grace).await;
                    (
                        true,
                        verdict_line(&log).unwrap_or_else(|| p.pass_line.clone()),
                    )
                }
                Err(e) if e.is_cancellation() => return Err(PrefixError::Core(e)),
                Err(e) => (
                    false,
                    verdict_line(&log).unwrap_or_else(|| format!("no verdict: {}", e.message)),
                ),
            }
        };
        let signature = (!passed).then(|| failure_signature(&verdict)).flatten();
        out.push(ProbeResult {
            result: CanaryResult {
                canary: p.id.clone(),
                app: p.app.clone(),
                renderer: p.renderer.clone(),
                bitness: p.bitness,
                passed,
                elapsed: Millis::from(started.elapsed()),
                signature,
            },
            log,
            verdict,
        });
    }
    Ok(out)
}

/// A coarse signature for a failed probe: `canary-timeout`, `canary-not-built`, else
/// `canary-failed` (the classifier proper is WP-1.5's).
fn failure_signature(verdict: &str) -> Option<SignatureId> {
    let s = if verdict.contains("not ready within") || verdict.contains("timeout") {
        "canary-timeout"
    } else if verdict.contains("is not built") {
        "canary-not-built"
    } else {
        "canary-failed"
    };
    SignatureId::new(s).ok()
}
