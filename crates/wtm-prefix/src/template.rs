//! `BuildTemplate` (ARCHITECTURE §9.1, MILESTONES WP-1.2 tasks 3 and 9) and the media pre-warm.
//!
//! 1. `wineboot -i` in a private build directory, through the host (`PrefixProcesses`), with
//!    `mscoree,mshtml` disabled for this step only (§8.2): the build prefix is attached with the
//!    runtime's facts plus `WINEDLLOVERRIDES=…;mscoree,mshtml=d` in its `PrefixEnv`, so the
//!    override reaches `wineboot` and the wineserver alike and nothing else ever sees it (the
//!    build prefix has its own scratch id, and the only attach after this one is step 2b's).
//! 2. The server is ended (`stop(All, Kill)`: `wineserver -k`, which saves the registry) and
//!    confirmed gone. **Host volumes** (contract-changes "M3 sitting: host volume letters"):
//!    at each Wine start, Wine's mountmgr gives every mounted removable volume a letter (`d:`,
//!    `d::` → a disk image), and every clone would inherit it. So after this step, and again in
//!    step 3, the template's `dosdevices` is held to exactly `c:` and `z:`
//!    ([`drives::normalise`]). In step 3 the letter types mountmgr recorded go too
//!    ([`drives::scrub_types`]). A template built before this change keeps its letters, but
//!    clones are held to their own policy ([`crate::create`]), so they never inherit them.
//!
//!    2b. **wine-mono's support package** ([`TEMPLATE_REV`] 3; contract-changes "WP-3.4" item 5):
//!    with `mscoree` disabled during `wineboot -i`, its `DllRegisterServer` never ran, so the
//!    prefix lacked the .NET Framework and XNA setup keys that launchers, installers and the
//!    redistributable checks read, although wine-mono runs .NET programs (R22). When the runtime
//!    ships `share/wine/mono`, the build prefix is attached with the runtime's own environment
//!    and `regsvr32 /s mscoree.dll` installs the support package from there (the build prefix
//!    still has `z:`, through which `mscoree` finds it); ≈ 2.8 s in a warm clone [M WP-3.3]. It
//!    runs inside [`BUILD_DEADLINE`]; a failure is a warning ([`MonoSupport::Missing`], which the
//!    prefix service logs as a diagnostic), never a template that is not ready: .NET programs still
//!    run, only the keys are missing. The server is ended and waited for whatever `regsvr32` did;
//!    only a server that outlives `wineserver -k` fails the build, at step 3, as after step 2.
//! 3. The template profile, offline (`OfflineHive`): AeDebug `Auto=1` (Wine's default) with no
//!    debugger (both registry views; [`TEMPLATE_REV`] 4: `Auto=0` made Wine ask "Do you wish to
//!    debug it?" in a crashing program, [`crate::profile`]), `winemenubuilder.exe` and
//!    `winedbg.exe` disabled, the `Global` native-feel defaults of §11.4
//!    (the Mac Driver's `Left/RightOptionIsAlt=y`, `Left/RightCommandIsCtrl=n`, `RetinaMode=n`,
//!    and `Control Panel\Desktop` `LogPixels=96`), user folders as real directories (§9.4) in the
//!    profile `wineboot -i` made: the Mac user's, or the fixed Windows user of a runtime that
//!    names everyone the same (winecx-gptk 4.8.1's `crossover`, [`userdirs::windows_user`]);
//!    `profile_rev` recorded.
//! 4. The canaries in a throwaway clone ([`crate::probe`]), each under its hard deadline.
//! 5. `ready` when every required canary passed; the `ValidationReport` is stored beside `pfx/`
//!    (`validation.toml`), then `wintomac-prefix.toml` last, then the build directory is renamed
//!    into `templates/tmpl-<rt8>-r<rev>/` (a rebuild replaces the old one only then).
//!
//! [`BUILD_DEADLINE`] (180 s) bounds the steps that run Wine together (§9.1: `wineboot -i` and
//! the canaries): each gets at most what is left of it, and a canary whose turn comes after it
//! fails as a timeout. Blocking file work (leftover cleanup, the offline profile, the rename into
//! place) runs on tokio's blocking pool.
//!
//! **Kept templates are validated against renderers installed since** ([`ensure`]): a ready
//! template whose report has no result for a canary that can run now (its renderer was not
//! installed when the template was built: `import-local` installs runtimes before renderers, so
//! step 8 can come first) runs just those canaries and adds their results to the report.
//!
//! The media pre-warm ([`media_prewarm`]) runs after a template is ready, in the same job, but
//! outside `BuildTemplate`'s timing and pass rule: one `mfplay.exe` probe in a throwaway clone
//! fills `GST_REGISTRY` and Rosetta's cache for the provider's GStreamer plugins; it is skipped
//! while the registry file exists and a failure is only a warning (CCR-0R.2-1 item 4).

use crate::create::Owner;
use crate::error::PrefixError;
use crate::layout::{self, PFX};
use crate::probe::{self, ProbeEnv, ProbeResult};
use crate::{drives, fsops, hive, server, userdirs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use wtm_model::{
    AppliedState, CanaryResult, DllName, DllOverrides, DrivePolicy, EnvSource, InstalledPrefix,
    InstalledRuntime, OverlayManifest, OverrideMode, PrefixMeta, PrefixRole, RegOp, StopMode,
    StopTarget, SyncMode, UnixPath, UserDirPolicy, ValidationReport, WineTool, WinebootMode,
};
use wtm_runtime::canary::SkippedCanary;
use wtm_runtime::template::{
    BUILD_DEADLINE, TEMPLATE_REV, VALIDATION_FILE, template_dir, template_id, templates_dir,
};
use wtm_runtime::{CanarySpec, facts};

/// How long the build waits for the wineserver to be gone after `wineserver -k`.
const SERVER_GONE: Duration = Duration::from_secs(15);

/// What a template build needs.
pub struct Builder<'a> {
    /// The data root (`templates/` lives under it).
    pub data: &'a Path,
    pub runtime: &'a InstalledRuntime,
    pub env: ProbeEnv<'a>,
    pub owner: Owner<'a>,
    pub canaries: Vec<CanarySpec>,
    /// Canaries that could not run here (reported, never failures).
    pub skipped: Vec<SkippedCanary>,
}

/// A settled template and how it came about.
#[derive(Debug, Clone)]
pub struct Built {
    pub prefix: InstalledPrefix,
    pub report: ValidationReport,
    /// An existing ready template was kept.
    pub reused: bool,
    /// `BuildTemplate`'s own time (0 when reused).
    pub elapsed: Duration,
    pub canaries: Vec<ProbeResult>,
    pub skipped: Vec<SkippedCanary>,
    /// How long each phase took (`wineboot`, `mono`, `profile`, `canaries`), for diagnostics.
    pub phases: Vec<(&'static str, Duration)>,
    /// Step 2b's result (`NotShipped` for a kept template or a runtime without wine-mono).
    pub mono: MonoSupport,
}

/// What step 2b (wine-mono's support package) did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonoSupport {
    /// The runtime ships no `share/wine/mono` (or the template was kept, not built).
    NotShipped,
    /// The .NET Framework 4 setup key is there (`NDP\v4\Full` `Install` = 1).
    Installed,
    /// The step ran but the key is missing, or the step failed (a warning).
    Missing(String),
}

/// The .NET Framework 4 setup key wine-mono's support package writes (what launchers, installers
/// and `catalog/redists.toml`'s `dotnet*` checks read).
pub const NDP4_FULL_KEY: &str = "Software\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full";

/// Whether `rt` ships wine-mono unpacked (`share/wine/mono/<version>/`).
pub fn ships_mono(rt: &InstalledRuntime) -> bool {
    crate::drives::runtime_data(rt).is_some_and(|d| {
        std::fs::read_dir(d.target.as_path().join("mono"))
            .map(|mut rd| rd.next().is_some())
            .unwrap_or(false)
    })
}

/// Whether the hives of `pfx` carry wine-mono's .NET 4 setup key.
pub fn has_mono_support(pfx: &Path) -> bool {
    hive::OfflineHive::load(&pfx.join("system.reg"))
        .ok()
        .and_then(|h| h.get(NDP4_FULL_KEY, "Install"))
        == Some(wtm_model::RegData::Dword(1))
}

/// What the media pre-warm did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prewarm {
    /// The runtime carries no GStreamer.
    NotNeeded,
    /// The registry file exists already.
    Warm,
    /// `mfplay.exe` or its clip is not available here.
    NoProbe,
    /// The probe ran; `passed` and how long it took.
    Ran {
        passed: bool,
        elapsed: Duration,
        verdict: String,
    },
    /// The probe could not run (a warning, never a failure).
    Failed(String),
}

/// The template profile's registry edits (§9.1 step 3) at [`TEMPLATE_REV`]; earlier revisions
/// and the deltas between them are [`crate::profile`]'s.
pub fn profile_ops() -> Vec<RegOp> {
    crate::profile::ops_at(TEMPLATE_REV)
}

/// The runtime's facts with `mscoree,mshtml` disabled on top of its `PrefixEnv` overrides: the
/// environment of the `wineboot -i` step only (§8.2, §9.1 step 1).
pub fn init_runtime(rt: &InstalledRuntime) -> Result<InstalledRuntime, PrefixError> {
    let mut o = DllOverrides::base();
    for n in ["mscoree", "mshtml"] {
        o.insert(
            DllName::new(n).map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
            OverrideMode::Disabled,
        );
    }
    let mut init = rt.clone();
    init.base_env
        .set(
            "WINEDLLOVERRIDES",
            o.to_wine_string(),
            EnvSource::Runtime {
                artifact: rt.spec.artifact.id.clone(),
            },
        )
        .map_err(|e| PrefixError::InvalidInput(e.to_string()))?;
    Ok(init)
}

/// The ready template for `rt`, if one is committed, has a profile the Mac user `user` runs as
/// ([`userdirs::windows_user`]), and has a ready report.
pub fn load_ready(
    data: &Path,
    rt: &InstalledRuntime,
    user: &str,
) -> Result<Option<(InstalledPrefix, ValidationReport)>, PrefixError> {
    let dir = template_dir(data, &template_id(&rt.spec.artifact));
    let Some(meta) = layout::read_meta(&dir)? else {
        return Ok(None);
    };
    if meta.runtime != rt.spec.artifact {
        return Ok(None);
    }
    let prefix = layout::load(&dir)?;
    if userdirs::windows_user(prefix.pfx.as_path(), user).is_none() {
        return Ok(None);
    }
    let report = read_report(&dir)?;
    Ok(report.filter(|r| r.ready).map(|r| (prefix, r)))
}

/// The stored `ValidationReport` of a template directory.
pub fn read_report(dir: &Path) -> Result<Option<ValidationReport>, PrefixError> {
    let p = dir.join(VALIDATION_FILE);
    match std::fs::read_to_string(&p) {
        Ok(t) => toml::from_str(&t)
            .map(Some)
            .map_err(|e| PrefixError::Integrity(format!("{} does not parse: {e}", p.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PrefixError::io("read", &p, e)),
    }
}

/// Stores a template's `ValidationReport` beside its `pfx/` (temp file + rename).
pub fn write_report(dir: &Path, report: &ValidationReport) -> Result<(), PrefixError> {
    let text = toml::to_string(report)
        .map_err(|e| PrefixError::Io(format!("serialise the validation report: {e}")))?;
    fsops::write_atomic(&dir.join(VALIDATION_FILE), text.as_bytes())
}

/// Removes build directories of builders that are gone (`.tmpl-…build-<pid>-…`) and probe clones
/// left by a crash.
pub fn clean_leftovers(data: &Path) {
    let base = templates_dir(data);
    let Ok(rd) = std::fs::read_dir(&base) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let pid = name
            .split_once(".build-")
            .or_else(|| name.split_once(".old-"))
            .or_else(|| name.strip_prefix(".probe-").map(|r| ("", r)))
            .and_then(|(_, rest)| rest.split('-').next())
            .and_then(|p| p.parse::<i32>().ok());
        if let Some(pid) = pid
            && !pid_alive(pid)
        {
            let _ = fsops::remove_tree(&e.path());
        }
    }
}

fn pid_alive(pid: i32) -> bool {
    matches!(
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None),
        Ok(()) | Err(nix::errno::Errno::EPERM)
    )
}

/// `BuildTemplate`, or the existing ready template when `rebuild` is false (validated first
/// against the canaries it has no result for; see the module docs).
pub async fn ensure(b: &Builder<'_>, rebuild: bool) -> Result<Built, PrefixError> {
    if !rebuild && let Some((prefix, report)) = load_ready(b.data, b.runtime, b.owner.user)? {
        let missing = unvalidated(&report, &b.canaries);
        if !missing.is_empty() {
            return revalidate(b, prefix, report, &missing).await;
        }
        return Ok(Built {
            prefix,
            report,
            reused: true,
            elapsed: Duration::ZERO,
            canaries: Vec::new(),
            skipped: b.skipped.clone(),
            phases: Vec::new(),
            mono: MonoSupport::NotShipped,
        });
    }
    build(b).await
}

/// The canaries of `canaries` that `report` has no result for.
pub fn unvalidated(report: &ValidationReport, canaries: &[CanarySpec]) -> Vec<CanarySpec> {
    canaries
        .iter()
        .filter(|c| !report.results.iter().any(|r| r.canary == c.id))
        .cloned()
        .collect()
}

/// Whether every required canary of `canaries` passed in `results`.
fn required_ok(canaries: &[CanarySpec], results: &[CanaryResult]) -> bool {
    canaries
        .iter()
        .filter(|c| c.required)
        .all(|c| results.iter().any(|r| r.canary == c.id && r.passed))
}

/// Runs `missing` on the kept template `prefix` (in a throwaway clone, under
/// [`BUILD_DEADLINE`]), adds their results to its report and stores it. The caller holds the
/// template's prefix lock.
async fn revalidate(
    b: &Builder<'_>,
    prefix: InstalledPrefix,
    mut report: ValidationReport,
    missing: &[CanarySpec],
) -> Result<Built, PrefixError> {
    let started = Instant::now();
    let canaries = probe::run_in_clone_until(
        &b.env,
        &prefix,
        missing,
        &[],
        Some(started + BUILD_DEADLINE),
    )
    .await?;
    report
        .results
        .extend(canaries.iter().map(|r| r.result.clone()));
    report.ready = required_ok(&b.canaries, &report.results);
    write_report(prefix.dir.as_path(), &report)?;
    let elapsed = started.elapsed();
    Ok(Built {
        prefix,
        report,
        reused: true,
        elapsed,
        canaries,
        skipped: b.skipped.clone(),
        phases: vec![("canaries", elapsed)],
        mono: MonoSupport::NotShipped,
    })
}

/// Builds the template (see the module docs) and commits it.
pub async fn build(b: &Builder<'_>) -> Result<Built, PrefixError> {
    let started = Instant::now();
    let rt = b.runtime;
    let id = template_id(&rt.spec.artifact);
    let base = templates_dir(b.data);
    std::fs::create_dir_all(&base).map_err(|e| PrefixError::io("mkdir", &base, e))?;
    let data = b.data.to_path_buf();
    blocking(move || {
        clean_leftovers(&data);
        Ok(())
    })
    .await?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let build_dir = base.join(format!(".{id}.build-{}-{nanos}", std::process::id()));
    let result = build_in(b, &build_dir, started).await;
    match result {
        Ok(mut built) => {
            let dir = template_dir(b.data, &id);
            built.prefix = blocking(move || {
                publish(&build_dir, &dir)?;
                layout::load(&dir)
            })
            .await?;
            Ok(built)
        }
        Err(e) => {
            let _ = blocking(move || fsops::remove_tree(&build_dir)).await;
            Err(e)
        }
    }
}

async fn build_in(b: &Builder<'_>, dir: &Path, started: Instant) -> Result<Built, PrefixError> {
    let rt = b.runtime;
    let id = template_id(&rt.spec.artifact);
    let sync = if rt.spec.caps.msync {
        SyncMode::Msync
    } else {
        SyncMode::Server
    };
    let pfx = dir.join(PFX);
    std::fs::create_dir_all(&pfx).map_err(|e| PrefixError::io("mkdir", &pfx, e))?;
    let unix = |p: &Path| UnixPath::new(p).map_err(|e| PrefixError::InvalidInput(e.to_string()));
    let mut meta = PrefixMeta {
        schema: PrefixMeta::SCHEMA,
        // The build has its own id: a host keys prefixes by id, and the template's own id is
        // never attached (templates are never launched into, §9.1).
        id: probe::unique_scratch_id("tmplbuild", &rt.spec.artifact.sha8())?,
        role: PrefixRole::Template,
        runtime: rt.spec.artifact.clone(),
        sync,
        template: id.clone(),
        drives: DrivePolicy::Open,
        user_dirs: UserDirPolicy::RealDirs,
        overlay: OverlayManifest::default(),
        applied: AppliedState::default(),
        runtime_path_at_fixup: rt.root.clone(),
        profile_rev: TEMPLATE_REV,
    };
    let building = InstalledPrefix::at(meta.clone(), unix(dir)?);
    // One deadline for the steps that run Wine (§9.1).
    let wine_deadline = started + BUILD_DEADLINE;

    // 1–2. wineboot -i with mscoree,mshtml disabled, then end the server.
    let init = init_runtime(rt)?;
    let handle = b.env.host.attach(&building, &init).await?;
    let out = b
        .env
        .host
        .run_tool(
            &handle,
            WineTool::Wineboot(WinebootMode::Init),
            wine_deadline.saturating_duration_since(Instant::now()),
        )
        .await;
    let stopped = b
        .env
        .host
        .stop(&building.meta.id, StopTarget::All, StopMode::Kill)
        .await;
    let out = out?;
    stopped?;
    if out.timed_out || out.code != 0 {
        let tail = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
        return Err(PrefixError::Core(wtm_model::CoreError::internal(format!(
            "wineboot -i failed (code {}, timed out: {}): {}",
            out.code,
            out.timed_out,
            tail.lines().rev().take(5).collect::<Vec<_>>().join(" | ")
        ))));
    }
    wait_server_gone(&pfx).await?;
    for must in ["system.reg", "user.reg", "drive_c/windows/system32"] {
        if !pfx.join(must).exists() {
            return Err(PrefixError::Integrity(format!(
                "wineboot -i left no {must} in {}",
                pfx.display()
            )));
        }
    }
    hive::check_hives(&pfx)?;
    // The letters Wine's mountmgr gave mounted removable volumes go (see the module docs).
    let letters = drives::Layout::fresh(&DrivePolicy::Open)?;
    drives::normalise(&pfx, &letters)?;
    let wineboot = started.elapsed();

    // 2b. wine-mono's support package (see the module docs).
    let mono = if ships_mono(rt) {
        mono_support(b, &building, rt, &pfx, wine_deadline).await
    } else {
        MonoSupport::NotShipped
    };
    let mono_time = started.elapsed() - wineboot;

    // 3. The profile.
    {
        let (pfx, user, home) = (
            pfx.clone(),
            b.owner.user.to_owned(),
            b.owner.home.to_path_buf(),
        );
        blocking(move || {
            // Step 2b started Wine again; and with the server gone, mountmgr's types go too.
            drives::normalise(&pfx, &letters)?;
            drives::scrub_types(&pfx, &letters, &[], hive::now_secs())?;
            hive::edit_offline(&pfx, &profile_ops(), hive::now_secs())?;
            userdirs::apply(&pfx, &user, &home, &UserDirPolicy::RealDirs)
        })
        .await?;
    }
    meta.id = id.prefix_id();
    let template = InstalledPrefix::at(meta, unix(dir)?);
    let profile = started.elapsed() - wineboot - mono_time;

    // 4. Canaries in a throwaway clone.
    let canaries = if b.canaries.is_empty() {
        Vec::new()
    } else {
        probe::run_in_clone_until(&b.env, &template, &b.canaries, &[], Some(wine_deadline)).await?
    };

    // 5. Readiness and the report.
    let results: Vec<CanaryResult> = canaries.iter().map(|r| r.result.clone()).collect();
    let report = ValidationReport {
        runtime: rt.spec.artifact.clone(),
        template: id.clone(),
        profile_rev: TEMPLATE_REV,
        ready: required_ok(&b.canaries, &results),
        results,
    };
    write_report(dir, &report)?;
    layout::write_meta(&template)?;
    let elapsed = started.elapsed();
    Ok(Built {
        prefix: template,
        report,
        reused: false,
        elapsed,
        canaries,
        skipped: b.skipped.clone(),
        phases: vec![
            ("wineboot", wineboot),
            ("mono", mono_time),
            ("profile", profile),
            (
                "canaries",
                elapsed.saturating_sub(wineboot + mono_time + profile),
            ),
        ],
        mono,
    })
}

/// Step 2b: `regsvr32 /s mscoree.dll` in the build prefix with the runtime's own environment, then
/// the server ended and gone (see the module docs). Never fails the build.
async fn mono_support(
    b: &Builder<'_>,
    building: &InstalledPrefix,
    rt: &InstalledRuntime,
    pfx: &Path,
    deadline: Instant,
) -> MonoSupport {
    let run = async {
        let handle = b.env.host.attach(building, rt).await?;
        let program = wtm_model::DosPath::new("C:\\windows\\system32\\regsvr32.exe")
            .map_err(|e| PrefixError::InvalidInput(e.to_string()))?;
        let out = b
            .env
            .host
            .run_tool(
                &handle,
                WineTool::Exe {
                    program,
                    args: vec!["/s".into(), "mscoree.dll".into()],
                },
                deadline.saturating_duration_since(Instant::now()),
            )
            .await;
        let stopped = b
            .env
            .host
            .stop(&building.meta.id, StopTarget::All, StopMode::Kill)
            .await;
        // Waited for whatever `regsvr32` did: the offline profile step needs the server gone.
        let gone = wait_server_gone(pfx).await;
        let out = out?;
        stopped?;
        gone?;
        Ok::<_, PrefixError>(out)
    };
    match run.await {
        Ok(out) if out.timed_out || out.code != 0 => MonoSupport::Missing(format!(
            "regsvr32 mscoree.dll: code {}, timed out: {}",
            out.code, out.timed_out
        )),
        Ok(_) if has_mono_support(pfx) => MonoSupport::Installed,
        Ok(_) => MonoSupport::Missing("no .NET Framework 4 setup key afterwards".into()),
        Err(e) => MonoSupport::Missing(e.to_string()),
    }
}

async fn wait_server_gone(pfx: &Path) -> Result<(), PrefixError> {
    let start = Instant::now();
    while server::server_running(pfx) {
        if start.elapsed() > SERVER_GONE {
            return Err(PrefixError::ServerRunning(pfx.display().to_string()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

/// Runs blocking file work on tokio's blocking pool.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, PrefixError> + Send + 'static,
) -> Result<T, PrefixError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| PrefixError::Io(format!("blocking task: {e}")))?
}

/// Moves the finished build into place, replacing an older template only now.
fn publish(build: &Path, dir: &Path) -> Result<(), PrefixError> {
    if dir.exists() {
        let mut name = dir
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(format!(".old-{}", std::process::id()));
        let old = dir.with_file_name(format!(".{}", name.to_string_lossy()));
        fsops::remove_tree(&old)?;
        std::fs::rename(dir, &old).map_err(|e| PrefixError::io("rename", dir, e))?;
        std::fs::rename(build, dir).map_err(|e| PrefixError::io("rename", build, e))?;
        fsops::remove_tree(&old)?;
    } else {
        std::fs::rename(build, dir).map_err(|e| PrefixError::io("rename", build, e))?;
    }
    Ok(())
}

/// The media pre-warm (see the module docs). Never fails: problems come back as
/// [`Prewarm::Failed`].
pub async fn media_prewarm(
    env: &ProbeEnv<'_>,
    template: &InstalledPrefix,
    probe_spec: Option<(CanarySpec, PathBuf)>,
) -> Prewarm {
    let Some(registry) = facts::registry_file(env.runtime) else {
        return Prewarm::NotNeeded;
    };
    if registry.is_file() {
        return Prewarm::Warm;
    }
    let Some((spec, clip)) = probe_spec else {
        return Prewarm::NoProbe;
    };
    let started = Instant::now();
    let extra = [(clip, "clip.mp4".to_owned())];
    match probe::run_in_clone(env, template, std::slice::from_ref(&spec), &extra).await {
        Ok(r) => {
            let first = r.into_iter().next();
            Prewarm::Ran {
                passed: first.as_ref().is_some_and(|r| r.result.passed),
                elapsed: started.elapsed(),
                verdict: first.map(|r| r.verdict).unwrap_or_default(),
            }
        }
        Err(e) => Prewarm::Failed(e.to_string()),
    }
}

#[cfg(test)]
mod tests;
