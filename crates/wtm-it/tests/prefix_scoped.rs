//! WP-3.3 Wine cases (T3, MILESTONES WP-3.3): Scoped prefixes on real games, the Scoped Steam
//! prefix (R20), the drive layouts launches rely on, and "Restore last good" / "Reset prefix
//! (keep saves)" on a real prefix.
//!
//! ```sh
//! cargo xtask it -- -E 'test(prefix_scoped_real_) | test(prefix_scoped_steam_)'   # the accept line
//! cargo xtask it -- -E 'test(prefix_drives_) | test(prefix_last_good_)'          # the rest
//! ```
//!
//! - **`prefix_scoped_real_*`** (R9, task 2): vkQuake, Godot and Red Eclipse 2 run **through the
//!   product** (`Core::game_add_local`, `Core::run`: the library's planner, the composer,
//!   `prefix::ensure_for_launch`, the supervisor) in their own game prefix, which must have no
//!   `z:`, `d:` → the game's folder and, after the session, no letter but `c:`, `d:` and `y:` (a
//!   mounted disk image's letter fails it; contract-changes "M3 sitting: host volume letters").
//!   Windowed, within §19's 300 frames: vkQuake at 30 fps until
//!   the case stops it after 10 s, Godot (its project imported first, `--headless`) one 5 s
//!   benchmark scene at 60 fps on its Vulkan driver, ending by itself and leaving
//!   `benchmark.json` in `D:\`. vkQuake and Godot are WP-3.6's `catalog/testgames.toml` games in
//!   `e2e_support`'s world, whose data root is kept, so a cold template and import are paid once
//!   and the case stays inside nextest's bound. Red Eclipse 2 (967460: the folder WP-3.1's install
//!   leaves, named by `WTM_IT_RE2_DIR`) is cloned into a Steam install in the case's data root
//!   and runs as `steam:967460`, so `d:` is the install folder and the game finds `config/` and
//!   `data/` above its `bin/amd64`. Verdict: the journal saw a window and the session ended as it
//!   should. Each prints `scoped_real: <game> PASS|FAIL …`.
//! - **`prefix_scoped_steam_client_sik`** (R20, task 3) is attended: it needs a Steam prefix whose
//!   client is signed in and has 588430 and 356670 installed. It never runs unless
//!   `WTM_IT_SCOPED_STEAM=1` and `WTM_IT_STEAM_DATA=<data root>` are set (docs/ATTENDED_QUEUE.md).
//!   It APFS-clones that data root's Steam prefix (`steam-local-<rt8>`, or the id in
//!   `WTM_IT_STEAM_PREFIX`) and library into the case dir (the user's own
//!   files are only read), scopes the clone (`c:`, one letter per library folder, `y:`, no `z:`),
//!   starts the client `-silent` through the product's `SteamClient` (already signed in: no login
//!   is automated), launches both titles from `S:\`, stops everything and deletes the clone.
//!   It prints the line WP-3.7 records: `scoped_steam_prefix: PASS|FAIL …`.
//! - **`prefix_drives_library_layouts_sik`** (tasks 1 and 3, unattended): a game prefix whose `d:`
//!   is an install folder in a second library folder (spaces, non-ASCII) runs `hello64` and the
//!   .NET `nethello` by `D:\…` (`y:` → wine-mono, R22); a Steam-shaped Scoped prefix (`s:`, `t:`,
//!   `y:`, no `z:`) runs `hello32` from `T:\steamapps\common\…`.
//! - **`prefix_drives_steam_install_sik`** (task 1, unattended): Red Eclipse 2's case on a stand-in
//!   with its layout, so the steps an attended run depends on run every time.
//! - **`prefix_last_good_at_the_next_launch_sik`** (task 6, unattended): a session stopped after
//!   30 s through the product, and the launch after it takes `last-good`.
//! - **`prefix_last_good_and_reset_sik`** (tasks 5 and 6, unattended): after a good run,
//!   `last-good`; a truncated hive is damage with the `last-good` offer; the rollback boots
//!   again; "Reset prefix (keep saves)" of a damaged prefix keeps the save and boots; its undo
//!   snapshot brings the old state back.
//!
//! Every Wine run goes through a `WineCase` (the dev Wine lock, the R27 quiet check, `wineserver
//! -k` and the leak sweep) and the product's `PrefixProcesses` (WP-1.5's supervisor, drained
//! before the case ends). Runtimes, renderers and test games are committed store trees: `$DEV/home`
//! (read through its receipts only), else WP-1.2's suite store `$DEV/it/cache/wp12`, into which a
//! missing build is installed from `$DEV/downloads` by WP-1.1's install transaction.
#![cfg(feature = "wine-it")]

mod e2e_support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wintomac_core::api::{AddLocalGame, PlanRequest, PlanTarget, RunReport, RunRequest};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_prefix::create::{CreateRequest, Owner};
use wtm_prefix::probe::ProbeEnv;
use wtm_prefix::template::{Builder, Built};
use wtm_prefix::{drives, health, layout, snapshot};
use wtm_runtime::canary::{self, TestApps};
use wtm_runtime::{ArtifactTrees, StoreTrees};
use wtm_supervisor::{DevLockPolicy, SessionJournal as _, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

const SIK: &str = "runtime/sikarugir-11.0_1";

fn catalog() -> Catalog {
    wtm_catalog::compiled().unwrap().catalog().clone()
}

fn dev() -> DevArtifacts {
    DevArtifacts::from_env(catalog()).unwrap()
}

fn session() -> UserSession {
    fixtures::current_session().unwrap()
}

/// WP-1.2's suite store and template cache (shared with `prefix_wine.rs`).
fn cache_data(d: &DevArtifacts) -> PathBuf {
    d.dev_dir().join("it/cache/wp12")
}

/// The committed store tree of `a`: `$DEV/home`'s, else the suite store's.
fn committed(d: &DevArtifacts, a: &ArtifactRef) -> Option<PathBuf> {
    [d.dev_dir().join("home"), cache_data(d)]
        .iter()
        .find_map(|data| StoreTrees::new(data).root(a))
        .map(|p| p.as_path().to_path_buf())
}

/// Installs every artifact of `ids` that no store under `$DEV` has into the suite store, from
/// its `$DEV/downloads` archive (WP-1.1's install transaction, `adopt`: no download). `Err` names
/// an artifact with no archive there.
async fn ensure_installed(d: &DevArtifacts, ids: &[ArtifactId]) -> Result<(), String> {
    let c = catalog();
    let mut missing = Vec::new();
    for id in ids {
        let a = c
            .artifact_ref(id)
            .ok_or_else(|| format!("{id} is not in the catalog"))?;
        if committed(d, &a).is_none() {
            missing.push(
                InstallSpec::from_catalog(&c, id)
                    .ok_or_else(|| format!("{id} has no install spec"))?,
            );
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let own = cache_data(d);
    let store =
        wtm_store::Store::open(wtm_store::Paths::custom(&own)).map_err(|e| e.to_string())?;
    let inst = Installer::new(
        Arc::new(store),
        Fetcher::new(FetchOptions::default()).map_err(|e| e.to_string())?,
    );
    for spec in &missing {
        let archive = d
            .archive(spec.id())
            .map_err(|e| format!("{}: {e}", spec.id()))?;
        eprintln!("installing {} from {}", spec.id(), archive.display());
        let mut req = InstallRequest::new(spec);
        req.adopt = Some(&archive);
        inst.install(req, &JobCx::detached())
            .await
            .map_err(|e| format!("install {}: {e:?}", spec.id()))?;
    }
    Ok(())
}

/// The trees of the store under `$DEV` (see [`committed`]).
fn trees(d: &DevArtifacts) -> Arc<dyn ArtifactTrees> {
    let d = d.clone();
    Arc::new(wtm_runtime::FnTrees(move |a: &ArtifactRef| {
        committed(&d, a).and_then(|p| UnixPath::new(p).ok())
    }))
}

fn runtime(t: &dyn ArtifactTrees, data: &Path) -> InstalledRuntime {
    let c = catalog();
    let spec = c
        .runtime_specs()
        .into_iter()
        .find(|s| s.artifact.id.as_str() == SIK)
        .unwrap();
    let rt = wtm_runtime::installed_runtime(&spec, &c, t, data).unwrap();
    wtm_runtime::facts::ensure_cache_dirs(&rt).unwrap();
    rt
}

/// Starts a case, or returns `None` after [`wtm_it::skipped`] (which fails it unless skips are
/// allowed).
fn start(name: &str) -> Option<WineCase> {
    match WineCase::start(name, CaseOptions::default()) {
        Ok(c) => Some(c),
        Err(CaseError::Skip(why)) => {
            wtm_it::skipped(&why);
            None
        }
        Err(e) => panic!("{e}"),
    }
}

/// The product's `PrefixProcesses`: a supervisor over `<case>/sup` holding the case's lock.
fn supervisor(case: &WineCase) -> Supervisor {
    supervisor_on(case, &case.dir().join("sup"))
}

/// A supervisor whose journal is the data root `data`'s, the one a product `Core` reads.
fn supervisor_on(case: &WineCase, data: &Path) -> Supervisor {
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    Supervisor::new(
        SupervisorConfig::new(
            session(),
            data,
            &case.dir().join("logs"),
            catalog().signatures.clone(),
        )
        .with_lock(lock),
    )
}

async fn drain(sup: &Supervisor) {
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(report.is_clean(), "{report:?}");
}

fn apps() -> TestApps {
    let repo = wtm_it::repo_root();
    TestApps::new(repo.join("testapps/bin"), Some(repo.join("testapps")))
}

fn testapp(name: &str) -> PathBuf {
    wtm_it::testapp(name).unwrap_or_else(|e| panic!("{e} (run `cargo xtask testapps`)"))
}

/// The product template for `rt` in the suite cache (built when missing).
async fn template(
    exec: &dyn PrefixProcesses,
    t: &dyn ArtifactTrees,
    rt: &InstalledRuntime,
    data: &Path,
) -> Built {
    let s = session();
    let (canaries, skipped) = canary::template_canaries(&catalog(), rt, t, &apps());
    let b = Builder {
        data,
        runtime: rt,
        env: ProbeEnv {
            host: exec,
            runtime: rt,
            scratch: wtm_runtime::template::templates_dir(data),
            logs: data.join("probe-logs"),
            events: Arc::new(NullSink),
            cancel: CancellationToken::new(),
        },
        owner: Owner {
            user: &s.user,
            home: s.home.as_path(),
        },
        canaries,
        skipped,
    };
    let built = wtm_prefix::template::ensure(&b, false).await.unwrap();
    assert!(built.report.ready, "{:?}", built.report);
    built
}

fn owner(s: &UserSession) -> Owner<'_> {
    Owner {
        user: &s.user,
        home: s.home.as_path(),
    }
}

/// A prefix cloned from the template into the case dir.
fn clone_prefix(
    case: &mut WineCase,
    t: &Built,
    rt: &InstalledRuntime,
    id: &str,
    role: PrefixRole,
    drives: DrivePolicy,
) -> InstalledPrefix {
    let s = session();
    let req = CreateRequest {
        id: PrefixId::new(id).unwrap(),
        role,
        drives,
        user_dirs: UserDirPolicy::RealDirs,
    };
    let p = wtm_prefix::create::from_template(
        &t.prefix,
        rt,
        &case.dir().join("prefixes").join(id),
        &req,
        &owner(&s),
    )
    .unwrap()
    .prefix;
    case.wine_prefix(&p, rt, &s);
    p
}

fn read_text(p: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).replace('\r', "")
}

/// Runs `exe` (a DOS path) in `p` until its `PASS <pass>` line (60 s), then stops the prefix.
async fn run_pass(
    case: &WineCase,
    exec: &Supervisor,
    p: &InstalledPrefix,
    exe: &str,
    args: &[&str],
    pass: &str,
) {
    // One log per run: child logs are appended to and the ready probe reads the whole file, so a
    // second run of the same program in the same prefix found the first run's PASS line at once
    // and the stop below raced the launch (the loader then started a server of its own, and a
    // reset right after it met `ServerRunning`; 12 of 12 alone on macOS 27).
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let log = case.dir().join(format!(
        "{}-{}-{}.log",
        p.meta.id,
        exe.rsplit('\\').next().unwrap(),
        RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let spec = ProcessSpec {
        prefix: p.meta.id.clone(),
        program: Program {
            exe: DosPath::new(exe).unwrap(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd: None,
        },
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Tool,
        qos: Qos::UserInitiated,
        log: UnixPath::new(&log).unwrap(),
        ready: ReadyProbe::LogLine {
            contains: format!("PASS {pass}"),
        },
        ready_deadline: Millis::from_secs(60),
    };
    let io = SessionIo {
        dir: UnixPath::new(case.dir()).unwrap(),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    let r = exec.spawn(spec, &io).await;
    assert!(
        r.is_ok(),
        "{exe} in {}: {r:?}\n{}",
        p.meta.id,
        read_text(&log)
    );
    exec.stop(&p.meta.id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    // A SIGKILL is not instant: a drain right after it reports a process still on its way out as
    // leaked (1 run of 10 here).
    let pid = r.unwrap().pid;
    let t0 = Instant::now();
    while wtm_sys::procinfo::exists(pid) && t0.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The letters a prefix maps (`c:`, `d:`, …), sorted.
fn letters(pfx: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.len() == 2 && n.ends_with(':'))
        .collect();
    v.sort();
    v
}

/// Copies `names` from the test apps into `dir`.
fn put_apps(dir: &Path, names: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    for n in names {
        std::fs::copy(testapp(n), dir.join(n)).unwrap();
    }
}

/// Tasks 1 and 3 (unattended): the drives a launch relies on, on real Wine.
#[tokio::test]
async fn prefix_drives_library_layouts_sik() {
    let d = dev();
    ensure_installed(&d, &catalog().onboarding_set())
        .await
        .unwrap();
    let Some(mut case) = start("prefix_drives_library_layouts_sik") else {
        return;
    };
    let t = trees(&d);
    let data = cache_data(&d);
    let rt = runtime(t.as_ref(), &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let built = template(&exec, t.as_ref(), &rt, &data).await;
    let y = drives::runtime_data(&rt).expect("Sikarugir ships share/wine");

    // A DRM-free title in a second library folder: d: → its install folder, by DOS path.
    let lib2 = case.dir().join("Steam Library ü 2");
    let install = lib2.join("steamapps/common/Game Dir");
    put_apps(&install.join("bin/amd64"), &["hello64.exe", "nethello.exe"]);
    let game = clone_prefix(
        &mut case,
        &built,
        &rt,
        "g-game-dir-67e29fb3",
        PrefixRole::Game {
            game: GameId::steam(967460),
        },
        DrivePolicy::Scoped {
            map: vec![
                DriveMap {
                    letter: DriveLetter::D,
                    target: UnixPath::new(&install).unwrap(),
                },
                y.clone(),
            ],
        },
    );
    assert_eq!(letters(game.pfx.as_path()), ["c:", "d:", "y:"]);
    exec.attach(&game, &rt).await.unwrap();
    run_pass(
        &case,
        &exec,
        &game,
        "D:\\bin\\amd64\\hello64.exe",
        &[],
        "hello",
    )
    .await;
    run_pass(
        &case,
        &exec,
        &game,
        "D:\\bin\\amd64\\nethello.exe",
        &["--timeout", "50"],
        "net",
    )
    .await;

    // A Steam-shaped Scoped prefix (R20's layout): c:, s:, t:, y: and nothing else.
    let lib1 = case.dir().join("library");
    let other = lib2.join("steamapps/common/Other");
    put_apps(&other, &["hello32.exe"]);
    std::fs::create_dir_all(lib1.join("steamapps/common")).unwrap();
    let libs =
        drives::library_letters(&[UnixPath::new(&lib1).unwrap(), UnixPath::new(&lib2).unwrap()])
            .unwrap();
    let policy = drives::steam_policy(DrivePolicyPref::Scoped, &libs, Some(&y));
    let steam = clone_prefix(
        &mut case,
        &built,
        &rt,
        "s-steamlayout-67e29fb3",
        PrefixRole::Scratch,
        policy,
    );
    assert_eq!(letters(steam.pfx.as_path()), ["c:", "s:", "t:", "y:"]);
    exec.attach(&steam, &rt).await.unwrap();
    run_pass(
        &case,
        &exec,
        &steam,
        "T:\\steamapps\\common\\Other\\hello32.exe",
        &[],
        "hello",
    )
    .await;
    for p in [&game, &steam] {
        assert!(
            std::fs::symlink_metadata(p.pfx.as_path().join("dosdevices/z:")).is_err(),
            "{}: no z:",
            p.meta.id
        );
    }
    eprintln!("drives_layouts: PASS game=d:,y: steam=s:,t:,y: (no z:)");
    drain(&exec).await;
    case.finish().unwrap();
}

/// Tasks 5 and 6 (unattended): `last-good`, the restore offer on a truncated hive, the rollback,
/// and "Reset prefix (keep saves)", each followed by a real boot of the prefix.
#[tokio::test]
async fn prefix_last_good_and_reset_sik() {
    let d = dev();
    ensure_installed(&d, &catalog().onboarding_set())
        .await
        .unwrap();
    let Some(mut case) = start("prefix_last_good_and_reset_sik") else {
        return;
    };
    let t = trees(&d);
    let data = cache_data(&d);
    let rt = runtime(t.as_ref(), &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let built = template(&exec, t.as_ref(), &rt, &data).await;
    let bin = testapp("hello64.exe").parent().unwrap().to_path_buf();
    let s = session();
    let p = clone_prefix(
        &mut case,
        &built,
        &rt,
        "g-hello-67e29fb3",
        PrefixRole::Game {
            game: GameId::local("0000").unwrap(),
        },
        DrivePolicy::Scoped {
            map: vec![DriveMap {
                letter: DriveLetter::D,
                target: UnixPath::new(&bin).unwrap(),
            }],
        },
    );
    let pfx = p.pfx.as_path().to_path_buf();
    exec.attach(&p, &rt).await.unwrap();
    run_pass(&case, &exec, &p, "D:\\hello64.exe", &[], "hello").await;
    assert!(!wtm_prefix::server::server_running(&pfx), "stopped");
    let now = wtm_prefix::hive::now_secs();
    assert_eq!(
        snapshot::refresh_last_good(&p, now).unwrap(),
        snapshot::LastGood::Taken
    );
    health::check(&pfx).unwrap();

    // Power loss: user.reg cut mid-line. The launch check refuses it and offers last-good.
    let user_reg = pfx.join("user.reg");
    let good = std::fs::read(&user_reg).unwrap();
    std::fs::write(&user_reg, &good[..good.len() / 2 + 3]).unwrap();
    let e = health::require_sound(&p).unwrap_err();
    let wtm_prefix::PrefixError::Damaged {
        offer: Some(offer), ..
    } = &e
    else {
        panic!("{e:?}")
    };
    assert!(offer.last_good, "{offer:?}");
    let core = CoreError::from(e.clone());
    eprintln!("damaged: {} ({:?})", core.message, core.detail);
    let (restored, _undo) = snapshot::rollback(&p, snapshot::LAST_GOOD, now + 1).unwrap();
    health::check(&pfx).unwrap();
    run_pass(&case, &exec, &restored, "D:\\hello64.exe", &[], "hello").await;

    // A save, then system.reg damaged: "Reset prefix (keep saves)" keeps the save and boots.
    let save = pfx.join(format!("drive_c/users/{}/Documents/slot.sav", s.user));
    std::fs::write(&save, "level 3").unwrap();
    let sys = pfx.join("system.reg");
    let sys_good = std::fs::read(&sys).unwrap();
    std::fs::write(&sys, &sys_good[..sys_good.len() - 9]).unwrap();
    assert!(health::require_sound(&restored).is_err());
    let r = wtm_prefix::reset::reset(
        &layout::load(p.dir.as_path()).unwrap(),
        &wtm_prefix::reset::ResetRequest {
            template: &built.prefix,
            runtime: &rt,
            owner: owner(&s),
            keep_saves: true,
            declared: &[],
            now: now + 2,
        },
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&save).unwrap(), "level 3");
    health::check(&pfx).unwrap();
    assert!(std::fs::symlink_metadata(pfx.join("dosdevices/z:")).is_err());
    assert_eq!(drives::target(&pfx, DriveLetter::D), Some(bin.clone()));
    run_pass(&case, &exec, &r.prefix, "D:\\hello64.exe", &[], "hello").await;
    eprintln!(
        "last_good_and_reset: PASS reset_ms={} kept_files={}",
        r.elapsed.as_millis(),
        r.copied.as_ref().map_or(0, |c| c.files)
    );
    // The undo snapshot brings the damaged state back (and the reset's own result stays a
    // snapshot in turn).
    snapshot::rollback(&r.prefix, &r.undo, now + 3).unwrap();
    assert!(health::quick_check(&pfx).is_err());
    drain(&exec).await;
    case.finish().unwrap();
}

/// The data root of a product `Core` for a case: every onboarding artifact (and the runtime's
/// requirements) symlinked at its canonical store root to a committed tree (WP-1.5's composer
/// case does the same), so the library, the composer and the prefix service find them where the
/// store puts them. The template is built there by the first launch.
fn product_data(case: &mut WineCase, d: &DevArtifacts) -> PathBuf {
    let c = catalog();
    let data = case.dir().join("data");
    for id in c.onboarding_set() {
        let a = c.artifact_ref(&id).unwrap();
        let tree = committed(d, &a).unwrap_or_else(|| panic!("{id} is installed"));
        let at = fixtures::artifact_root(&data, &a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if a.id.kind() == ArtifactKind::Runtime {
            case.sweep_runtime(&tree);
        }
        std::os::unix::fs::symlink(&tree, &at).unwrap();
    }
    data
}

/// Removes the per-game shims the product registered under `data/shims` (LaunchServices).
fn remove_shims(data: &Path) {
    let shims = data.join("shims");
    let writer = wtm_shim::ShimWriter::new(&shims);
    if let Ok(rd) = std::fs::read_dir(&shims) {
        for b in rd.flatten() {
            if b.path().extension().is_some_and(|e| e == "app") {
                let _ = writer.remove(&b.path());
            }
        }
    }
}

/// A product `Core` over `data` and the case's supervisor.
fn product_core(data: &Path, sup: &Supervisor) -> Core {
    Core::new(
        CoreConfig::at(data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    )
}

/// Ends a product case: its shims go, the prefix joins the sweep, the supervisor drains.
async fn finish_product(mut case: WineCase, sup: &Supervisor, data: &Path, prefix: &PrefixId) {
    remove_shims(data);
    let rt_id = ArtifactId::new(SIK).unwrap();
    let rt = fixtures::installed_runtime(&catalog(), rt_id.as_str(), &|r| {
        Some(fixtures::artifact_root(data, r))
    })
    .unwrap();
    if let Ok(p) = layout::load(&layout::prefix_dir(data, prefix)) {
        case.wine_prefix(&p, &rt, &session());
    }
    drain(sup).await;
    case.finish().unwrap();
}

/// One session of the game `id`, to its end; the case records its leader.
async fn play(
    core: &Core,
    sup: &Supervisor,
    case: &mut WineCase,
    id: &GameId,
    args: Vec<String>,
    timeout_s: u32,
) -> (RunReport, Option<wtm_supervisor::journal::SessionRecord>) {
    let started = core
        .run(RunRequest {
            target: PlanTarget::Game(id.clone()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(timeout_s),
            args,
        })
        .await
        .unwrap_or_else(|e| panic!("run {id}: {e:?}"));
    let report = tokio::time::timeout(
        Duration::from_secs(u64::from(timeout_s) + 90),
        core.session_wait(started.session.clone()),
    )
    .await
    .expect("the session ended in time")
    .expect("session_wait");
    let rec = sup.journal().get(&report.session).ok().flatten();
    if let Some(l) = rec.as_ref().and_then(|r| r.leader) {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    (report, rec)
}

/// A session's Scoped verdict (see the module docs): prints the `scoped_real:` line and says what
/// failed, for the caller to assert once the case has ended.
fn scoped_verdict(
    name: &str,
    data: &Path,
    folder: &Path,
    report: &RunReport,
    rec: &wtm_supervisor::journal::SessionRecord,
    ends: &Outcome,
    left: bool,
) -> Result<(), String> {
    let prefix = &rec.prefix;
    let first_window_ms = rec
        .first_window_at_us
        .map(|t| t.saturating_sub(rec.started_at_us) / 1000);
    let window = first_window_ms.is_some();
    let pfx = layout::prefix_dir(data, prefix).join(layout::PFX);
    let no_z = std::fs::symlink_metadata(pfx.join("dosdevices/z:")).is_err();
    let d = drives::target(&pfx, DriveLetter::D);
    let d_ok = d.as_deref() == Some(folder);
    // After the session, a Scoped game prefix maps `c:`, `d:` and the runtime's `y:` and nothing
    // else: a letter Wine's mountmgr gave a mounted volume is a FAIL (contract-changes "M3
    // sitting: host volume letters").
    let all = letters(&pfx);
    let extra: Vec<&String> = all
        .iter()
        .filter(|l| !["c:", "d:", "y:"].contains(&l.as_str()))
        .collect();
    let ran = &report.outcome == ends;
    let pass = ran && window && left && no_z && d_ok && extra.is_empty();
    eprintln!(
        "scoped_real: {name} {} outcome={} window={window} first_window_ms={} left={left} \
         renderer={} prefix={prefix} no_z={no_z} d={d:?} letters={all:?} extra={extra:?} \
         elapsed_ms={}",
        if pass { "PASS" } else { "FAIL" },
        report.outcome.key(),
        first_window_ms.map_or("none".to_owned(), |t| t.to_string()),
        report.renderer.as_ref().map_or("none", |r| r.as_str()),
        report.elapsed.0
    );
    if pass {
        Ok(())
    } else {
        Err(format!(
            "{name}: outcome {:?} (wanted {ends:?}), window {window}, left {left}, no z: {no_z}, \
             d: {d:?} (wanted {}), other letters {extra:?}",
            report.outcome,
            folder.display()
        ))
    }
}

/// R9 on vkQuake 1.37.0 + LibreQuake (Vulkan → MoltenVK 1.4.2; WP-3.6's pins): 30 fps for 10 s,
/// 300 frames (§19's windowed budget), then the stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_scoped_real_vkquake_sik() {
    const WINDOWED: [&str; 7] = [
        "-window",
        "-width",
        "1024",
        "-height",
        "640",
        "+host_maxfps",
        "30",
    ];
    let started = Instant::now();
    let Some(mut case) = start("prefix_scoped_real_vkquake_sik") else {
        return;
    };
    let game = e2e_support::test_game("vkquake-librequake");
    let w = e2e_support::world(&mut case, &game).await;
    e2e_support::unregister_leftovers(&w);
    let dir = w.assemble(&game);
    let id = w.add(&dir.exe, &game.title).await;
    e2e_support::wait_for_desktop_space(&game.title, started).await;
    let args = e2e_support::args(&game, &WINDOWED);
    let (report, rec) = w.run(&id, None, args, 10, started).await;
    w.register_prefix(&mut case, &rec.prefix);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    let ends = Outcome::StoppedByUser;
    let verdict = scoped_verdict("vkQuake", &w.data, &dir.dir, &report, &rec, &ends, true);
    w.finish(case).await;
    verdict.unwrap();
}

/// R9 on Godot 4.7.2 and godot-benchmarks (WP-3.6's pins, the Vulkan driver: on Wine's vkd3d
/// Godot's D3D12 driver draws nothing, contract-changes "WP-3.6"): the project imported once per
/// game directory (`e2e_godot`'s marker), then one 5 s scene at 60 fps, 300 frames, after which
/// it quits by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_scoped_real_godot_sik() {
    use wtm_diag::testgames::{GODOT_BASIC_CULL_5S, GODOT_IMPORT_ARGS, GODOT_IMPORTED_DIR};
    /// A cold import can reach the first-window deadline; the next run continues it.
    const IMPORT_RUNS: usize = 3;
    const IMPORT_TIMEOUT_S: u32 = 150;
    const WINDOWED: [&str; 5] = ["--windowed", "--resolution", "1024x640", "--max-fps", "60"];
    let started = Instant::now();
    let Some(mut case) = start("prefix_scoped_real_godot_sik") else {
        return;
    };
    let game = e2e_support::test_game("godot-benchmarks-vulkan");
    let bench = game.benchmark.clone().expect("a benchmark spec");
    let w = e2e_support::world(&mut case, &game).await;
    e2e_support::unregister_leftovers(&w);
    let dir = w.assemble(&game);
    let id = w.add(&dir.exe, &game.title).await;
    let marker = dir.dir.join(".wintomac-godot-imported");
    for n in 1..=IMPORT_RUNS {
        if marker.is_file() {
            break;
        }
        let import = GODOT_IMPORT_ARGS.iter().map(|s| (*s).to_owned()).collect();
        let (r, rec) = w.run(&id, None, import, IMPORT_TIMEOUT_S, started).await;
        w.register_prefix(&mut case, &rec.prefix);
        let done = dir.dir.join(GODOT_IMPORTED_DIR).is_dir();
        eprintln!(
            "import run {n}: outcome={} imported={done}",
            r.outcome.key()
        );
        if done && r.outcome == (Outcome::CleanExit { code: 0 }) {
            std::fs::write(&marker, b"imported by prefix_scoped\n").unwrap();
        } else if !matches!(r.outcome, Outcome::NoWindow | Outcome::CleanExit { .. }) {
            break;
        }
    }
    // The directory is kept across runs: only this run's results count.
    let results = dir.dir.join("benchmark.json");
    if let Err(e) = std::fs::remove_file(&results) {
        assert!(e.kind() == std::io::ErrorKind::NotFound, "{e}");
    }
    e2e_support::wait_for_desktop_space(&game.title, started).await;
    // The 5 s scene, not the suite case's 20 s `benchmark.args` (decision 15 (a)).
    let mut a: Vec<&str> = WINDOWED.to_vec();
    a.extend(GODOT_BASIC_CULL_5S);
    let args = e2e_support::args(&game, &a);
    let (report, rec) = w.run(&id, None, args, bench.timeout_s, started).await;
    w.register_prefix(&mut case, &rec.prefix);
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    let ends = Outcome::CleanExit { code: 0 };
    let left = results.is_file();
    let verdict = scoped_verdict("Godot", &w.data, &dir.dir, &report, &rec, &ends, left);
    w.finish(case).await;
    verdict.unwrap();
}

/// How long Red Eclipse 2 runs before the case stops it: a cold first start, then a few seconds.
const RE2_RUN_S: u32 = 20;
const RE2_APPID: u32 = 967_460;
const RE2_NAME: &str = "Red Eclipse 2";

/// `src` as WP-3.1's install leaves a title in the data root `data`: a clone in
/// `steam/library/SteamLibrary/steamapps/common/<name>`, beside its app manifest. Returns the install folder.
fn steam_install(data: &Path, appid: u32, name: &str, src: &Path) -> PathBuf {
    let steamapps = wtm_model::default_steamapps(data);
    let folder = steamapps.join("common").join(name);
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    wtm_sys::clonefile::clone_or_copy(src, &folder).unwrap();
    wtm_sys::clonefile::make_writable(&folder, true).unwrap();
    wtm_steam::acf::AppManifest {
        appid,
        name: name.to_owned(),
        state_flags: 4,
        installdir: name.to_owned(),
        last_updated: wtm_prefix::hive::now_secs(),
        size_on_disk: 1,
        buildid: 1,
        last_owner: "0".to_owned(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".to_owned(),
    }
    .write_to(&steamapps)
    .unwrap();
    folder
}

/// One session of `src` as `steam:967460`, for `run_s`, and its Scoped verdict. The library picks
/// the route. A Steam-prefix route ends the case before any launch: its gate would start a client
/// on this empty data root, which is no R9 verdict and could show Valve's login window.
async fn steam_install_verdict(
    mut case: WineCase,
    d: &DevArtifacts,
    src: &Path,
    args: Vec<String>,
    run_s: u32,
) -> Result<(), String> {
    let data = product_data(&mut case, d);
    let folder = steam_install(&data, RE2_APPID, RE2_NAME, src);
    let sup = supervisor_on(&case, &data);
    let core = product_core(&data, &sup);
    let id = GameId::steam(RE2_APPID);
    let plan = core
        .plan(PlanRequest {
            target: PlanTarget::Game(id.clone()),
            renderer: None,
        })
        .await
        .unwrap_or_else(|e| panic!("plan {id}: {e:?}"));
    let prefix = plan.prefix.expect("a plan names its prefix");
    if prefix.kind() != PrefixIdKind::Game {
        eprintln!("scoped_real: {RE2_NAME} FAIL routed={prefix} ran=false");
        case.finish().unwrap();
        return Err(format!(
            "{RE2_NAME} routes to {prefix}, not to a prefix of its own: the library found \
             Steamworks or a Steam DRM in the tree, so this is no R9 verdict"
        ));
    }
    let (report, rec) = play(&core, &sup, &mut case, &id, args, run_s).await;
    let rec = rec.expect("the session is journaled");
    let ends = Outcome::StoppedByUser;
    let verdict = scoped_verdict(RE2_NAME, &data, &folder, &report, &rec, &ends, true);
    finish_product(case, &sup, &data, &rec.prefix).await;
    verdict
}

/// R9 on Red Eclipse 2 (967460, DRM-free): the install folder WP-3.1 leaves
/// (`<steamapps>/common/Red Eclipse 2`), named by `WTM_IT_RE2_DIR` (it needs the user's
/// Steam account to download, so the queue sets it), cloned into a Steam install in the case's
/// data root ([`steam_install_verdict`]). It has no windowed arguments known to work, so the
/// queue runs it under the GUI lock too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_scoped_real_red_eclipse_2_sik() {
    let Some(src) = std::env::var_os("WTM_IT_RE2_DIR").map(PathBuf::from) else {
        return wtm_it::skipped(
            "pending: Red Eclipse 2 is not installed (WTM_IT_RE2_DIR; WP-3.1's install needs the \
             user's Steam account, docs/ATTENDED_QUEUE.md)",
        );
    };
    let d = dev();
    ensure_installed(&d, &catalog().onboarding_set())
        .await
        .unwrap();
    let Some(case) = start("prefix_scoped_real_red_eclipse_2_sik") else {
        return;
    };
    steam_install_verdict(case, &d, &src, Vec::new(), RE2_RUN_S)
        .await
        .unwrap();
}

/// `inputtest`'s arguments for a small window that stays up for `seconds`.
fn inputtest_args(seconds: &str) -> Vec<String> {
    [
        "--seconds",
        seconds,
        "--width",
        "320",
        "--height",
        "240",
        "--quiet-mouse",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Red Eclipse 2's case without the game (task 1, unattended): a stand-in with its layout runs
/// through [`steam_install_verdict`], `d:` → the install folder, no `z:`. The real case runs only
/// when the title is installed, so this is what keeps its steps honest between attended runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_drives_steam_install_sik() {
    let d = dev();
    ensure_installed(&d, &catalog().onboarding_set())
        .await
        .unwrap();
    let Some(case) = start("prefix_drives_steam_install_sik") else {
        return;
    };
    let src = case.dir().join("stand-in");
    let bin = src.join("bin/amd64");
    put_apps(&bin, &["inputtest.exe"]);
    std::fs::rename(bin.join("inputtest.exe"), bin.join("redeclipse.exe")).unwrap();
    std::fs::create_dir_all(src.join("config")).unwrap();
    std::fs::create_dir_all(src.join("data/maps")).unwrap();
    steam_install_verdict(case, &d, &src, inputtest_args("60"), 10)
        .await
        .unwrap();
}

/// Task 6 through the product: a session the user stops after 30 s earns `last-good`, which the
/// next launch takes (`prefix::ensure_for_launch`), once the first session's server has gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_last_good_at_the_next_launch_sik() {
    let d = dev();
    ensure_installed(&d, &catalog().onboarding_set())
        .await
        .unwrap();
    let Some(mut case) = start("prefix_last_good_at_the_next_launch_sik") else {
        return;
    };
    let data = product_data(&mut case, &d);
    let sup = supervisor_on(&case, &data);
    let core = product_core(&data, &sup);
    let folder = case.dir().join("game");
    put_apps(&folder, &["inputtest.exe"]);
    let g = core
        .game_add_local(AddLocalGame {
            exe: folder.join("inputtest.exe").display().to_string(),
            title: Some("last-good".to_owned()),
        })
        .await
        .unwrap();
    let (first, rec) = play(&core, &sup, &mut case, &g.id, inputtest_args("60"), 32).await;
    let prefix = rec.expect("the session is journaled").prefix;
    let dir = layout::prefix_dir(&data, &prefix);
    let pfx = dir.join(layout::PFX);
    let down = Duration::from_secs(u64::from(Linger::WARM.0) + 5);
    let t0 = Instant::now();
    while wtm_prefix::server::server_running(&pfx) && t0.elapsed() < down {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let before = snapshot::last_good_taken(&layout::load(&dir).unwrap());
    let (second, _) = play(&core, &sup, &mut case, &g.id, inputtest_args("1"), 30).await;
    let after = snapshot::last_good_taken(&layout::load(&dir).unwrap());
    let sound = dir.join(layout::SNAPSHOTS).join(snapshot::LAST_GOOD);
    let sound = health::quick_check(&sound.join(layout::PFX)).is_ok();
    eprintln!(
        "last_good_next_launch: first={} second={} before={before:?} after={after:?} sound={sound}",
        first.outcome.key(),
        second.outcome.key()
    );
    finish_product(case, &sup, &data, &prefix).await;
    assert_eq!(first.outcome, Outcome::StoppedByUser);
    assert_eq!(before, None, "the session's end takes no snapshot");
    assert!(after.is_some(), "the next launch took last-good");
    assert!(sound, "last-good's hives pass the launch check");
}

/// R20 (task 3, attended; see the module docs): the signed-in Steam client and two Steamworks
/// titles in a Scoped clone of the Steam prefix.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prefix_scoped_steam_client_sik() {
    let attended = std::env::var_os("WTM_IT_SCOPED_STEAM").is_some_and(|v| v == "1");
    let Some(steam_data) = std::env::var_os("WTM_IT_STEAM_DATA").map(PathBuf::from) else {
        return wtm_it::skipped(
            "pending: attended (R20 needs the signed-in Steam prefix; set WTM_IT_SCOPED_STEAM=1 \
             and WTM_IT_STEAM_DATA, docs/ATTENDED_QUEUE.md)",
        );
    };
    if !attended {
        return wtm_it::skipped("pending: attended (WTM_IT_SCOPED_STEAM=1 is not set)");
    }
    scoped_steam::run(&steam_data).await;
}

mod scoped_steam {
    //! The R20 case's body (only reached in an attended run).
    use super::*;
    use wtm_steam::client::integrity::IntegrityPolicy;
    use wtm_steam::client::prefix::{ClientPrefix, SteamPrefixSource};
    use wtm_steam::client::probe::WineServerProbe;
    use wtm_steam::client::{ClientCatalog, ClientDeps, ClientTimings, SetupSource, StartRequest};
    use wtm_steam::health::ClientSignatures;
    use wtm_steam::pkgserver::{HttpFetcher, PrefetchSources};

    /// The Scoped clone as the client's prefix (found, never created or removed by the client).
    struct ScopedClone(ClientPrefix);

    /// A directory removed when this is dropped, a panic included. [`run`] declares it before
    /// its case, so the case ends first (`wineserver -k` and the sweep need the prefix) and
    /// nothing of the user's sign-in stays in the case dir, however the case ended.
    struct RemovedAtTheEnd(Option<PathBuf>);

    impl Drop for RemovedAtTheEnd {
        fn drop(&mut self) {
            if let Some(dir) = self.0.take() {
                let _ = wtm_prefix::fsops::remove_tree(&dir);
            }
        }
    }

    #[wtm_model::async_trait]
    impl SteamPrefixSource for ScopedClone {
        fn id(&self) -> PrefixId {
            self.0.prefix.meta.id.clone()
        }
        async fn existing(&self) -> Result<Option<ClientPrefix>, CoreError> {
            Ok(Some(self.0.clone()))
        }
        async fn create(&self, _cx: &JobCx) -> Result<ClientPrefix, CoreError> {
            Err(CoreError::unsupported("the R20 clone is made by the case"))
        }
        async fn remove(&self, _cx: &JobCx) -> Result<(), CoreError> {
            Err(CoreError::unsupported(
                "the R20 clone is removed by the case",
            ))
        }
    }

    /// One title: its install folder in the clone's library, its program, a window and 30 s
    /// alive by `S:\` path, then stopped.
    async fn title(
        case: &WineCase,
        sup: &Supervisor,
        p: &InstalledPrefix,
        library: &Path,
        appid: u32,
    ) -> Result<String, String> {
        let steamapps = wtm_model::steamapps_on(library);
        let m = wtm_steam::acf::AppManifest::read_from(&steamapps, appid)
            .map_err(|e| format!("{appid}: {e:?}"))?
            .ok_or_else(|| format!("{appid} is not installed in {}", library.display()))?;
        let root = steamapps.join("common").join(&m.installdir);
        let rel = wtm_pe::guess_entry(&root, &[&m.installdir, &m.name])
            .ok_or_else(|| format!("{appid}: no program in {}", root.display()))?;
        let exe = format!(
            "{}\\{}",
            wtm_model::steam_install_dos(&m.installdir),
            rel.replace('/', "\\")
        );
        let log = case.dir().join(format!("{appid}.log"));
        let mut env = EnvSet::new();
        for k in ["SteamAppId", "SteamGameId"] {
            env.set(k, appid.to_string(), EnvSource::Plan).unwrap();
        }
        let spec = ProcessSpec {
            prefix: p.meta.id.clone(),
            program: Program {
                exe: DosPath::new(&exe).map_err(|e| e.to_string())?,
                args: Vec::new(),
                cwd: Some(UnixPath::new(&root).unwrap()),
            },
            extra_env: env,
            launch_model: LaunchModel::Plain,
            class: ProcClass::Game,
            qos: Qos::UserInteractive,
            log: UnixPath::new(&log).unwrap(),
            ready: ReadyProbe::Window,
            ready_deadline: Millis::from_secs(120),
        };
        let io = SessionIo {
            dir: UnixPath::new(case.dir()).unwrap(),
            events: Arc::new(NullSink),
            cancel: CancellationToken::new(),
        };
        let started = sup
            .spawn(spec, &io)
            .await
            .map_err(|e| format!("{appid} ({exe}): {e:?}\n{}", read_text(&log)))?;
        tokio::time::sleep(Duration::from_secs(30)).await;
        let alive = wtm_sys::procinfo::exists(started.pid);
        sup.stop(&p.meta.id, StopTarget::GameClass, StopMode::Graceful)
            .await
            .map_err(|e| format!("stop {appid}: {e:?}"))?;
        if !alive {
            return Err(format!(
                "{appid} exited within 30 s of its window\n{}",
                read_text(&log)
            ));
        }
        Ok(format!("{appid}=window+30s"))
    }

    pub(super) async fn run(steam_data: &Path) {
        let mut signed_in = RemovedAtTheEnd(None);
        let Some(mut case) = start("prefix_scoped_steam_client_sik") else {
            return;
        };
        let loaded = wtm_catalog::compiled().unwrap();
        let c = loaded.catalog().clone();
        let d = dev();
        let s = session();
        // The user's Steam prefix and library, cloned (APFS: no extra disk) and only read.
        let rt_ref = c.artifact_ref(&ArtifactId::new(SIK).unwrap()).unwrap();
        // `steam-local-<rt8>`, or the one `WTM_IT_STEAM_PREFIX` names (a `--scratch` client's
        // `s-steam-<rt8>`).
        let src_id = match std::env::var("WTM_IT_STEAM_PREFIX") {
            Ok(id) if !id.is_empty() => PrefixId::new(id).unwrap(),
            _ => PrefixId::steam_local(&rt_ref.sha8()).unwrap(),
        };
        let src_dir = layout::prefix_dir(steam_data, &src_id);
        if let Err(e) = layout::load(&src_dir) {
            panic!("{}: {e} (provision and sign in first)", src_dir.display());
        }
        let data = case.dir().join("data");
        signed_in.0 = Some(data.clone());
        let dir = layout::prefix_dir(&data, &src_id);
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        wtm_sys::clonefile::clone_or_copy(&src_dir, &dir).unwrap();
        let library = data.join("steam/library");
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        wtm_sys::clonefile::clone_or_copy(&steam_data.join("steam/library"), &library).unwrap();
        let _ = std::fs::remove_dir_all(dir.join(layout::SNAPSHOTS));
        // The runtime the prefix is bound to, from the store that holds it.
        let t = {
            let steam_data = steam_data.to_path_buf();
            let d = d.clone();
            Arc::new(wtm_runtime::FnTrees(move |a: &ArtifactRef| {
                StoreTrees::new(&steam_data)
                    .root(a)
                    .or_else(|| committed(&d, a).and_then(|p| UnixPath::new(p).ok()))
            })) as Arc<dyn ArtifactTrees>
        };
        let rt = runtime(t.as_ref(), &data);
        let mut p = layout::load(&dir).unwrap();
        if p.meta.runtime_path_at_fixup != rt.root {
            wtm_prefix::fixup::runtime_path(
                p.pfx.as_path(),
                p.meta.runtime_path_at_fixup.as_path(),
                rt.root.as_path(),
                wtm_prefix::hive::now_secs(),
            )
            .unwrap();
            p.meta.runtime_path_at_fixup = rt.root.clone();
        }
        // Scoped: c:, one letter per library folder, y:, no z:.
        let libs = drives::library_letters(&[UnixPath::new(&library).unwrap()]).unwrap();
        let policy = drives::steam_policy(
            DrivePolicyPref::Scoped,
            &libs,
            drives::runtime_data(&rt).as_ref(),
        );
        // The step the product's flip takes (`align_drives`): any other letter the user's prefix
        // had goes too.
        drives::apply_exact(p.pfx.as_path(), &policy).unwrap();
        p.meta.drives = policy;
        layout::write_meta(&p).unwrap();
        assert_eq!(letters(p.pfx.as_path()), ["c:", "s:", "y:"]);
        case.wine_prefix(&p, &rt, &s);
        case.sweep_runtime(rt.root.as_path());

        let sup = Arc::new(supervisor(&case));
        let client = wtm_steam::client::SteamClient::new(ClientDeps {
            procs: sup.clone(),
            prefixes: Arc::new(ScopedClone(ClientPrefix {
                prefix: p.clone(),
                runtime: rt.clone(),
            })),
            catalog: ClientCatalog {
                pinned: c.steam.client.build,
                manifests: c
                    .steam
                    .builds
                    .iter()
                    .filter_map(|b| {
                        loaded
                            .steam_manifest(b.build)
                            .map(|t| (b.build, t.to_owned()))
                    })
                    .collect(),
                cef_flags: c.steam.client.cef_flags.clone(),
                env: c.steam.client.env.clone(),
                signatures: ClientSignatures::from_catalog(&c.signatures),
            },
            // Never used: the clone is provisioned already.
            setup: SetupSource {
                path: d.dev_dir().join("downloads/steamsetup/SteamSetup.exe"),
                sha256: Digest::parse_hex(&"0".repeat(64)).unwrap(),
                size: 0,
            },
            pkgcache: case.dir().join("steam/pkgcache"),
            prefetch: PrefetchSources {
                seeds: Vec::new(),
                cdn: None,
                fetcher: Arc::new(HttpFetcher::new().unwrap()),
            },
            logs: case.dir().join("logs/steam-client"),
            probe: Arc::new(WineServerProbe),
            integrity: IntegrityPolicy::AllowUnreceipted,
            bootstrap_space: None,
            timings: ClientTimings::default(),
        });
        let cx = JobCx::detached();
        let mut lines = Vec::new();
        let started = client
            .start(
                &StartRequest {
                    show: false,
                    timeout: Some(Duration::from_secs(150)),
                },
                &cx,
            )
            .await;
        let mut pass = match &started {
            Ok(st) => {
                lines.push(format!("client={}", st.state.key()));
                st.state == SteamClientState::Ready
            }
            Err(e) => {
                lines.push(format!("client_error={:?}:{}", e.kind, e.message));
                false
            }
        };
        if pass {
            for appid in [588_430, 356_670] {
                match title(&case, &sup, &p, &library, appid).await {
                    Ok(l) => lines.push(l),
                    Err(e) => {
                        pass = false;
                        lines.push(format!("{appid}=FAIL"));
                        eprintln!("{e}");
                    }
                }
            }
        }
        let _ = client.stop(&cx).await;
        let drained = sup.drain().await.expect("drain");
        assert!(drained.is_clean(), "{drained:?}");
        // The letters after the client and the titles ran, not the ones the case set: a `z:` that
        // came back is a FAIL, and it is this verdict that flips `steam_prefix.drives`.
        let after = letters(p.pfx.as_path());
        let no_z = std::fs::symlink_metadata(p.pfx.as_path().join("dosdevices/z:")).is_err();
        pass = pass && no_z && after == ["c:", "s:", "y:"];
        eprintln!(
            "scoped_steam_prefix: {} {} drives={} no_z={no_z} date={}",
            if pass { "PASS" } else { "FAIL" },
            lines.join(" "),
            after.join(","),
            wtm_prefix::snapshot::stamp(wtm_prefix::hive::now_secs())
        );
        case.finish().unwrap();
        assert!(pass, "R20: {}", lines.join(" "));
    }
}
