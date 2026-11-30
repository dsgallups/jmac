//! Shared helpers of WP-1.5's Wine cases (`launch_*.rs`, `native_feel_*.rs`): Sikarugir from
//! `$DEV` through `DevArtifacts`, a template clone per prefix, a supervisor sharing the case's
//! Wine lock, plans, and product shims from WP-1.4's writer (`wtm_shim::ShimWriter::ensure`) in
//! the integration-test bundle-id namespace (`…wintomac.it.<slug>`), unregistered when the case
//! ends.
#![allow(dead_code, unused_macros, unused_imports)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::*;
use wtm_runtime::ArtifactTrees as _;
use wtm_supervisor::os::{Os, SystemOs};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::{DevArtifacts, fixtures};

pub const WAIT: Duration = Duration::from_secs(120);

#[macro_export]
macro_rules! start_case {
    ($name:expr, $opts:expr) => {
        match wtm_it::WineCase::start($name, $opts) {
            Ok(c) => c,
            Err(wtm_it::CaseError::Skip(why)) => return wtm_it::skipped(&why),
            Err(e) => panic!("{e}"),
        }
    };
}

/// The world of one case: Sikarugir from `$DEV`, a clone of the cached template per prefix, a
/// supervisor sharing the case's Wine lock.
pub struct Sik {
    pub rt: InstalledRuntime,
    pub template: InstalledPrefix,
    pub dev: DevArtifacts,
    pub session: UserSession,
}

pub async fn sik(case: &WineCase) -> Sik {
    let catalog = wtm_catalog::compiled()
        .unwrap_or_else(|e| panic!("catalog: {e}"))
        .catalog()
        .clone();
    let dev = DevArtifacts::from_env(catalog)
        .unwrap_or_else(|e| panic!("DevArtifacts: {e}"))
        .with_lock(case.lock_policy());
    let id: ArtifactId = fixtures::SIKARUGIR.parse().unwrap();
    let rt = dev
        .installed_runtime(&id)
        .unwrap_or_else(|e| panic!("Sikarugir from $DEV: {e}"));
    let template = dev
        .cached_template(&rt)
        .await
        .unwrap_or_else(|e| panic!("template: {e:?}"));
    Sik {
        rt,
        template,
        dev,
        session: fixtures::current_session().unwrap(),
    }
}

impl Sik {
    /// A clone of the template with `apps` copied (APFS clones) into `drive_c/t`.
    pub fn prefix(&self, case: &mut WineCase, name: &str, apps: &[&str]) -> InstalledPrefix {
        let p = self
            .dev
            .clone_prefix(&self.template, &self.rt, &case.dir().join("prefixes"), name)
            .unwrap_or_else(|e| panic!("clone: {e:?}"));
        let t = p.pfx.as_path().join("drive_c/t");
        std::fs::create_dir_all(&t).unwrap();
        for app in apps {
            let src = match wtm_it::testapp(app) {
                Ok(s) => s,
                Err(e) => panic!("{e} (run `cargo xtask testapps`)"),
            };
            cp_clone(&src, &t.join(app));
        }
        case.wine_prefix(&p, &self.rt, &self.session);
        p
    }

    /// A supervisor sharing the case's Wine lock. This test process's WindowServer connection is
    /// open and its process-manager check-in made before it returns
    /// ([`wtm_it::warm_window_probe`], paid once per process). In Q8b run 1
    /// (`native_feel_shader_cache_sik`) the check-in, paid by the session's first frontmost query
    /// in the probe that had found the window, ended after the 4.25 s program had exited, and the
    /// session had no first window. A process that runs sessions on a supervisor of its own (the
    /// activation helper of `native_feel_sik`) calls it itself.
    pub fn supervisor(&self, case: &WineCase, root: &Path) -> Supervisor {
        self.supervisor_with_displays(case, root, None)
    }

    /// [`Sik::supervisor`] that reads the display topology from `displays` (the Mac's own when
    /// `None`): a case cannot unplug a monitor, so `display_change_sik` sets the topology.
    pub fn supervisor_with_displays(
        &self,
        case: &WineCase,
        root: &Path,
        displays: Option<Arc<dyn wtm_supervisor::displays::DisplaySource>>,
    ) -> Supervisor {
        wtm_it::warm_window_probe(wtm_it::WINDOW_SERVER_BOUND);
        let lock = match case.lock_policy() {
            LockPolicy::At(p) => DevLockPolicy::At(p),
            _ => DevLockPolicy::FromEnv,
        };
        let cfg = SupervisorConfig::new(
            self.session.clone(),
            &root.join("data"),
            &root.join("logs"),
            wtm_catalog::compiled()
                .unwrap()
                .catalog()
                .signatures
                .clone(),
        )
        .with_lock(lock);
        match displays {
            Some(d) => Supervisor::with_displays(cfg, Arc::new(SystemOs), d),
            None => Supervisor::new(cfg),
        }
    }
}

/// The committed store tree of `a` (read only): the scratch root in `$WINTOMAC_HOME` when it is
/// one (`wtm_it::cli_home`; `wintomac artifacts import-local "$DEV/downloads"` installs the
/// onboarding set there), else WP-1.2's Wine cases' own store (`$DEV/it/cache/wp12`, filled by
/// `cargo xtask it -- -E 'test(prefix_)'`), and only then the dev data root's (`$DEV/home`).
pub fn committed_tree(dev: &wtm_testkit::DevArtifacts, a: &ArtifactRef) -> std::path::PathBuf {
    let scratch = wtm_it::cli_home().ok();
    for data in scratch.into_iter().chain([
        dev.dev_dir().join("it/cache/wp12"),
        dev.dev_dir().join("home"),
    ]) {
        if let Some(root) = wtm_runtime::StoreTrees::new(&data).root(a) {
            return root.as_path().to_path_buf();
        }
    }
    panic!(
        "{} is not installed in a store under $DEV (run `wintomac artifacts import-local \
         \"$DEV/downloads\"` with WINTOMAC_HOME set to a scratch root under $DEV/it/)",
        a.id
    )
}

pub fn cp_clone(from: &Path, to: &Path) {
    let r = wtm_testkit::proc::run_captured(
        Command::new("/bin/cp").arg("-c").arg(from).arg(to),
        Duration::from_secs(30),
    )
    .unwrap();
    assert!(r.success(), "cp -c {}: {}", from.display(), r.stderr);
}

pub fn dos(s: &str) -> DosPath {
    DosPath::new(s).unwrap()
}

pub fn io(dir: &Path, name: &str) -> SessionIo {
    SessionIo {
        dir: fixtures::path(dir.join("sessions").join(name)),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    }
}

/// A hand-built plan with **no renderer** (an empty chain and env): what the supervisor's own
/// cases need (fake-free process control, windows, exits). A graphics case that needs a real
/// renderer plans with [`planned`] instead: on this plan `d3d11tri.exe` runs on Wine's builtin
/// wined3d at FL 9_3 and exits 1 (attended run 1, rows 5–7).
pub fn plan(
    p: &InstalledPrefix,
    rt: &InstalledRuntime,
    program: Program,
    model: LaunchModel,
    d: Deadlines,
) -> LaunchPlan {
    let mut plan = wtm_testkit::contract::harnesses::plan_for(
        &p.meta.id,
        EnvSet::new(),
        rt.spec.artifact.clone(),
        program,
    );
    plan.game = None;
    plan.launch_model = model;
    plan.deadlines = d;
    plan
}

pub fn program(exe: &str, args: &[&str]) -> Program {
    Program {
        exe: dos(exe),
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        cwd: None,
    }
}

/// This Mac's macOS version (`SystemVersion.plist`), for the planner's host facts.
fn host_macos() -> (MacVersion, String) {
    let text = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist")
        .unwrap_or_default();
    let value = |key: &str| {
        let rest = text.split(&format!("<key>{key}</key>")).nth(1)?;
        let v = rest.split("<string>").nth(1)?.split("</string>").next()?;
        Some(v.trim().to_owned())
    };
    let macos = value("ProductVersion")
        .and_then(|v| v.parse().ok())
        .unwrap_or(MacVersion::FLOOR);
    (macos, value("ProductBuildVersion").unwrap_or_default())
}

/// What a [`planned`] launch runs: a test app that [`Sik::prefix`] copied into `drive_c/t`.
pub struct PlannedApp<'a> {
    /// The file name in `drive_c/t` (`d3d11tri.exe`).
    pub exe: &'a str,
    /// The scan's facts (the planner's `ApiProfile`): the test apps load their API with
    /// `LoadLibrary`, so the case states it, as `select_plan` does.
    pub api: GfxApi,
    pub bitness: Bitness,
    /// The launch arguments (the user layer's `launch.args`).
    pub args: &'a [&'a str],
}

/// The **product's** plan for a test app in `p` (WP-1.3b's `wtm_plan::plan` over the compiled
/// catalog and `DevArtifacts`' installed set, as `select_plan` runs it): the planner picks the
/// renderer from the verified matrix and builds its env (for D3D11 on the Sikarugir lane: DXMT
/// through `WINEDLLPATH_DXMT` and its DLL overrides), the program (`Z:\…\drive_c\t\<exe>`: a
/// scratch prefix maps `z:` → `/`), the deadlines, and with `shim` the `DirectShim` launch model
/// (§7.4, §11.2). Only the scan facts and the arguments come from the case; the env is never
/// hand-built. Panics when the planner refuses, or plans prefix changes (the supervisor applies
/// none; the composer's reconcile would).
pub fn planned(
    dev: &DevArtifacts,
    p: &InstalledPrefix,
    session: &UserSession,
    app: &PlannedApp<'_>,
    shim: Option<&ShimRef>,
) -> LaunchPlan {
    planned_with(dev, p, session, app, shim, LaunchOptions::default())
}

/// [`planned`] with launch `options` (WP-4.2's T4/T5 cases plan with the bench's HUD log, so the
/// session writes `hud.csv` and measures the steady state and the engage hitch).
pub fn planned_with(
    dev: &DevArtifacts,
    p: &InstalledPrefix,
    session: &UserSession,
    app: &PlannedApp<'_>,
    shim: Option<&ShimRef>,
    options: LaunchOptions,
) -> LaunchPlan {
    let catalog = wtm_catalog::compiled()
        .unwrap_or_else(|e| panic!("catalog: {e}"))
        .catalog()
        .clone();
    let root = p.pfx.as_path().join("drive_c/t");
    let scan = ApiProfile {
        apis: [app.api].into_iter().collect(),
        bitness: Some(app.bitness),
        drm: Some(DrmKind::None),
        ..ApiProfile::default()
    };
    let game = GameView {
        id: GameId::local("5e1ec7ed-0000-4000-8000-0000000000f5").unwrap(),
        slug: wtm_model::slug(app.exe),
        title: app.exe.to_owned(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: fixtures::path(&root),
            entry: EntryPoint {
                exe: RelPath::new(app.exe).unwrap(),
                args: vec![],
                cwd: None,
            },
            fingerprint: BuildFingerprint::default(),
            scan: Some(scan.clone()),
        }),
        drm: DrmKind::None,
        steam_appid: None,
    };
    let mut config = EffectiveConfig::builtin_defaults();
    config.launch = Effective::new(
        LaunchArgs {
            args: app.args.iter().map(|s| (*s).to_owned()).collect(),
            ..LaunchArgs::default()
        },
        Layer::User,
        Origin::new("test", "launch.args"),
    );
    let (macos, macos_build) = host_macos();
    let inputs = PlanInputs {
        kind: SessionKind::Game,
        game: Some(game),
        scan: Some(scan),
        config,
        catalog: catalog
            .view()
            .unwrap_or_else(|e| panic!("catalog view: {e}")),
        installed: dev.installed_set(),
        prefix: Some(p.clone()),
        steam: None,
        template_report: None,
        host: HostFacts {
            macos,
            macos_build,
            rosetta: true,
            cpu: CpuArch::Arm64,
            displays: vec![],
            session: session.clone(),
            signing: SigningIdentity::AdHoc,
        },
        learned: None,
        cursor: FallbackCursor::default(),
        shim: shim.cloned(),
        options,
        learned_ran: vec![],
    };
    let plan = wtm_plan::plan(&inputs).unwrap_or_else(|e| panic!("plan {}: {e}", app.exe));
    assert!(
        plan.prefix_ops.is_empty(),
        "the supervisor applies no prefix ops: {:?}",
        plan.prefix_ops
    );
    eprintln!(
        "planned {}: {} with {} ({:?})",
        app.exe,
        plan.program.exe,
        plan.chosen_choice().map_or("-", |c| c.renderer.as_str()),
        plan.launch_model
    );
    plan
}

pub fn live(pid: i32) -> bool {
    matches!(SystemOs.process(pid), Ok(Some(p)) if !p.zombie)
}

pub async fn wait(sup: &Supervisor, id: &SessionId) -> OutcomeRecord {
    tokio::time::timeout(WAIT, sup.wait(id))
        .await
        .expect("the session ended in time")
        .expect("wait")
}

/// Drains the supervisor, then ends the case: `wineserver -k`, the leak sweep and, on a pass
/// without `WTM_IT_KEEP`, the deletion of the case directory.
pub async fn finish(case: WineCase, sup: &Supervisor, rt: &InstalledRuntime) {
    finish_after(case, sup, rt, || {}).await;
}

/// [`finish`] that runs `teardown` (removing the case's shims) after the drain and **before**
/// the case directory is deleted, then checks that LaunchServices lists no shim under the case
/// directory any more. A shim must be unregistered before its directory goes: attended run 2
/// (row 5) deleted the case directory first, and LaunchServices kept the deleted bundle
/// registered. The teardown blocks (`lsregister` runs), so it runs under `block_in_place`: call
/// this from a multi-thread runtime, as every launch case does.
pub async fn finish_after(
    case: WineCase,
    sup: &Supervisor,
    rt: &InstalledRuntime,
    teardown: impl FnOnce(),
) {
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(report.is_clean(), "{report:?}");
    tokio::task::block_in_place(teardown);
    // Where this case's shims live (WP-1.4's writer under `<dir>/shims`, the composer's under
    // `<dir>/data/shims`); a case without either wrote none, so it skips the 1.6 s dump.
    let shim_roots: Vec<PathBuf> = ["shims", "data/shims"]
        .iter()
        .map(|r| case.dir().join(r))
        .filter(|p| p.is_dir())
        .collect();
    let mut case = case;
    case.sweep_runtime(rt.root.as_path());
    let r = case.finish().unwrap_or_else(|e| panic!("{e}"));
    eprintln!("case {} finished: focus={}", r.name, r.focus.key());
    if !shim_roots.is_empty() {
        let left = tokio::task::spawn_blocking(move || wtm_shim::registrations(&shim_roots))
            .await
            .unwrap()
            .unwrap_or_else(|e| panic!("lsregister -dump: {e}"));
        assert!(
            left.is_empty(),
            "shims still registered with LaunchServices after the case: {left:?}"
        );
    }
}

/// The bundle-id namespace of shims written by integration cases (WP-1.4's convention). The one
/// exception is `launch_run_exe_through_the_composer_sik`, which runs the core's own writer
/// (`…wintomac.lib.<slug>` under the case's data root) and unregisters its bundles at the end.
pub const IT_NAMESPACE: &str = "io.github.dsgallups.wintomac.it";

/// A product shim (§11.2, WP-1.4's writer: loader clone, `ntdll.so` link, Info.plist with the
/// marker, ad hoc signed inside-out, registered) under `<dir>/shims`, bundle id
/// `IT_NAMESPACE.<slug>`. Remove it with [`remove_shim`] in [`finish_after`]'s teardown, before
/// the case directory is deleted.
pub fn product_shim(
    dir: &Path,
    rt: &InstalledRuntime,
    slug: &str,
    title: &str,
) -> (wtm_shim::ShimWriter, wtm_shim::Ensured) {
    let writer = wtm_shim::ShimWriter::new(dir.join("shims")).with_namespace(IT_NAMESPACE);
    let target = wtm_shim::ShimTarget::game(slug, title).unwrap();
    let t0 = Instant::now();
    let e = writer
        .ensure(&target, rt, None)
        .unwrap_or_else(|e| panic!("wtm_shim::ensure: {e}"));
    eprintln!(
        "shim {} ({:?}) in {:?}",
        e.shim.bundle,
        e.change,
        t0.elapsed()
    );
    (writer, e)
}

/// Unregisters, then deletes a shim [`product_shim`] wrote (`ShimWriter::remove`, which also
/// unregisters a bundle that is already gone).
pub fn remove_shim(writer: &wtm_shim::ShimWriter, shim: &ShimRef) {
    if let Err(e) = writer.remove(shim.bundle.as_path()) {
        eprintln!("removing {}: {e}", shim.bundle);
    }
}

/// The one-time pre-warm of a new shim (§11.2) through the supervisor's `PrefixProcesses::spawn`,
/// as the core's `sessions` service runs it: waits for the exit, then marks the bundle. Returns
/// how long it took.
pub async fn prewarm(
    sup: &Supervisor,
    writer: &wtm_shim::ShimWriter,
    e: &wtm_shim::Ensured,
    p: &InstalledPrefix,
    dir: &Path,
) -> Duration {
    let pw = e
        .prewarm
        .as_ref()
        .expect("a new shim has a pre-warm pending");
    let log = dir.join("logs/prewarm.log");
    let t0 = Instant::now();
    let started = sup
        .spawn(
            pw.process_spec(p.meta.id.clone(), fixtures::path(&log)),
            &io(dir, "prewarm"),
        )
        .await
        .unwrap_or_else(|e| panic!("pre-warm spawn: {e:?}"));
    let pid = started.pid;
    let deadline = pw.deadline;
    let exited = tokio::task::spawn_blocking(move || wtm_sys::kqueue::wait_exit(pid, deadline))
        .await
        .unwrap()
        .unwrap();
    assert!(exited, "the pre-warm ended within {deadline:?}");
    writer.mark_prewarmed(&pw.shim).unwrap();
    t0.elapsed()
}
