//! Shared helpers of WP-3.6's no-account end-to-end cases (`e2e_*.rs`, ARCHITECTURE §19; MILESTONES
//! WP-3.6 tasks 2–3): a test game of `catalog/testgames.toml` added with `game add` and played
//! with `run`, through the product core (`Core::game_add_local`, `Core::run`, `Core::session_wait`:
//! the code path of `wintomac game add` and `wintomac run <game> --timeout S -- <args>`).
//!
//! - **Data root:** `$DEV/it/cache/e2e` (`WTM_E2E_DATA` overrides it), kept across runs like
//!   WP-1.2's `$DEV/it/cache/wp12`: the template is built there once (by the first run's
//!   `prefix::ensure_for_launch`), and each game keeps its prefix and its directory (an imported
//!   Godot project), so a case pays for a cold template and import only once. The runtime, its
//!   dylib provider, the renderer archives of the onboarding set and the game's archives are
//!   committed store trees linked at their canonical roots (§5), as WP-1.5's composer case does:
//!   they come from the first store under `$WINTOMAC_HOME` (the acceptance preamble's root, where
//!   `wintomac artifacts install component/…` put the games), `$DEV/it/cache/testgames`,
//!   `$DEV/it/cache/wp12` or `$DEV/home` that has them (only read). A test-game archive that none
//!   has is installed into `$DEV/it/cache/testgames` through the product's install transaction
//!   first, from its archive in `$DEV/downloads`. Only `--network` (T3n) may fetch one from the
//!   pinned upstream URL instead; T3 fails and says how to get it. The sessions' logs stay under
//!   the root's `logs/sessions/` (the last 10 per game, §7.7).
//! - **The game directory** is `wtm_diag::testgames::assemble`'s writable clone under
//!   `<data>/library/<game id>/`.
//! - **Everything else is the product's:** the library (`game add`), the planner, the shim, the
//!   prefix service (the first run builds the template in the data root and creates the game's
//!   Scoped prefix, `d:` → the game directory), the supervisor (the case's own, sharing its Wine
//!   lock, wired as `PrefixProcesses` and `LaunchModelDriver`) and the outcome.
//! - **After the case:** the supervisor drains, the game prefix and the runtime are swept by the
//!   case, and the product shims the run registered under the data root are unregistered (the
//!   next run registers them again).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wintomac_core::api::{AddLocalGame, PlanTarget, RunReport, RunRequest, StopModeDto};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_it::WineCase;
use wtm_model::catalog::{Catalog, TestGame};
use wtm_model::*;
use wtm_runtime::ArtifactTrees as _;
use wtm_supervisor::journal::{SessionJournal as _, SessionRecord};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

#[macro_export]
macro_rules! start_case {
    ($name:expr) => {
        match wtm_it::WineCase::start($name, wtm_it::CaseOptions::default()) {
            Ok(c) => c,
            Err(wtm_it::CaseError::Skip(why)) => return wtm_it::skipped(&why),
            Err(e) => panic!("{e}"),
        }
    };
}

/// `$DEV`.
pub fn dev_dir() -> PathBuf {
    std::env::var_os("WTM_DEV").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join("Library/Application Support/wintomac-dev")
        },
        PathBuf::from,
    )
}

/// The stores committed trees are taken from, in order.
fn source_stores() -> Vec<PathBuf> {
    let dev = dev_dir();
    let mut v: Vec<PathBuf> = std::env::var_os("WINTOMAC_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect();
    v.extend([
        dev.join("it/cache/testgames"),
        dev.join("it/cache/wp12"),
        dev.join("home"),
    ]);
    v
}

/// The committed tree of `a` in the first source store that has it.
fn committed_tree(a: &ArtifactRef) -> Option<PathBuf> {
    source_stores().into_iter().find_map(|data| {
        wtm_runtime::StoreTrees::new(&data)
            .root(a)
            .map(|r| r.as_path().to_path_buf())
    })
}

/// The archive of `spec` in `$DEV/downloads` (its URL's file name and its size, at most two
/// folders down), as the spikes and the catalog's authoring left them.
fn dev_download(spec: &wtm_fetch::InstallSpec) -> Option<PathBuf> {
    let name = spec.archive.urls.first()?.rsplit('/').next()?.to_owned();
    let size = spec.archive.size;
    let mut dirs = vec![(dev_dir().join("downloads"), 0)];
    while let Some((d, depth)) = dirs.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 2 {
                dirs.push((p, depth + 1));
            } else if e.file_name().to_str() == Some(name.as_str())
                && std::fs::metadata(&p).is_ok_and(|m| m.len() == size)
            {
                return Some(p);
            }
        }
    }
    None
}

/// Installs the test-game archives `refs` that no source store has into
/// `$DEV/it/cache/testgames`, through the product's install transaction (no Wine): an archive
/// already in `$DEV/downloads` is cloned into that root's `downloads/` first (the transaction then
/// only verifies it). With `--network` a missing one comes from the pinned upstream URL; without
/// it the case fails, because T3 stays off the network (§19).
async fn provision_testgames(refs: &[ArtifactRef]) {
    let missing: Vec<&ArtifactRef> = refs
        .iter()
        .filter(|r| committed_tree(r).is_none())
        .collect();
    if missing.is_empty() {
        return;
    }
    let data = dev_dir().join("it/cache/testgames");
    std::fs::create_dir_all(&data).unwrap();
    let catalog = wtm_catalog::compiled().unwrap().catalog();
    let paths = wtm_store::Paths::custom(&data);
    std::fs::create_dir_all(paths.downloads()).unwrap();
    let core = Core::new(CoreConfig::at(&data));
    for r in missing {
        let spec = wtm_fetch::InstallSpec::from_catalog(catalog, &r.id).unwrap();
        let kept = paths.download_archive(&r.sha256.to_hex());
        if !kept.exists()
            && let Some(src) = dev_download(&spec)
        {
            wtm_sys::clonefile::clone_or_copy(&src, &kept).unwrap();
        }
        #[cfg(not(feature = "network"))]
        assert!(
            kept.exists(),
            "{} is in no store and not in \"$DEV/downloads\", and T3 does not download: run \
             `wintomac artifacts install {}` with WINTOMAC_HOME set, or `cargo xtask it --network`",
            r.id,
            r.id
        );
        let job = core
            .artifact_install(r.id.clone(), false)
            .await
            .unwrap_or_else(|e| panic!("install {}: {e:?}", r.id));
        let done = tokio::time::timeout(Duration::from_secs(600), core.job_wait(job.job))
            .await
            .expect("the install ended in time");
        done.unwrap_or_else(|e| panic!("install {}: {e:?}", r.id));
        eprintln!("installed {} into {}", r.id, data.display());
    }
}

/// One case's product world.
pub struct World {
    pub data: PathBuf,
    pub catalog: Catalog,
    pub core: Core,
    pub sup: Supervisor,
    pub rt: InstalledRuntime,
    pub session: UserSession,
    /// Every event the core emitted, with when it arrived.
    pub events: Arc<Mutex<Vec<(Instant, CoreEvent)>>>,
}

/// The case's data root with the runtime, the onboarding renderers and `game`'s archives linked
/// in, and a core over the case's supervisor.
pub async fn world(case: &mut WineCase, game: &TestGame) -> World {
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let game_refs = wtm_diag::testgames::artifacts(&catalog, game).unwrap();
    provision_testgames(&game_refs).await;
    let data = std::env::var_os("WTM_E2E_DATA")
        .filter(|v| !v.is_empty())
        .map_or_else(|| dev_dir().join("it/cache/e2e"), PathBuf::from);
    world_at(case, catalog, game_refs, data).await
}

/// [`world`] on the data root `data`, with `extra` linked in beside the onboarding set.
pub async fn world_at(
    case: &mut WineCase,
    catalog: Catalog,
    extra: Vec<ArtifactRef>,
    data: PathBuf,
) -> World {
    std::fs::create_dir_all(&data).unwrap();
    let mut refs: Vec<ArtifactRef> = catalog
        .onboarding_set()
        .iter()
        .filter_map(|id| catalog.artifact_ref(id))
        .collect();
    refs.extend(extra);
    for a in &refs {
        let tree = committed_tree(a).unwrap_or_else(|| {
            panic!(
                "{} is not installed in any of {:?} (run `wintomac artifacts import-local \
                 \"$DEV/downloads\"` and `wintomac artifacts install {}` with WINTOMAC_HOME set)",
                a.id,
                source_stores(),
                a.id
            )
        });
        let at = fixtures::artifact_root(&data, a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if a.id.kind() == ArtifactKind::Runtime {
            case.sweep_runtime(&tree);
        }
        if std::fs::read_link(&at).ok().as_deref() != Some(tree.as_path()) {
            // A link from an earlier run to a store that is gone is replaced; a real tree there
            // (never made by these cases) is an error.
            if at
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                std::fs::remove_file(&at).unwrap();
            }
            std::os::unix::fs::symlink(&tree, &at)
                .unwrap_or_else(|e| panic!("link {} → {}: {e}", at.display(), tree.display()));
        }
    }
    let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
        Some(fixtures::artifact_root(&data, r))
    })
    .unwrap();
    case.sweep_runtime(rt.root.as_path());
    let session = fixtures::current_session().unwrap();
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let sup = Supervisor::new(
        SupervisorConfig::new(
            session.clone(),
            &data,
            &case.dir().join("logs"),
            catalog.signatures.clone(),
        )
        .with_lock(lock),
    );
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    core.subscribe(Arc::new(move |e: CoreEvent| {
        sink.lock().unwrap().push((Instant::now(), e));
    }))
    .await
    .unwrap();
    World {
        data,
        catalog,
        core,
        sup,
        rt,
        session,
        events,
    }
}

impl World {
    /// `game`'s directory, assembled from the linked trees.
    pub fn assemble(&self, game: &TestGame) -> wtm_diag::testgames::Assembled {
        let data = self.data.clone();
        let tree_of = move |r: &ArtifactRef| {
            let p = fixtures::artifact_root(&data, r);
            p.exists().then_some(p)
        };
        let dest = wtm_diag::testgames::library_dir(&self.data, game);
        let a = wtm_diag::testgames::assemble(&self.catalog, game, &tree_of, &dest)
            .unwrap_or_else(|e| panic!("assemble {}: {e}", game.id));
        eprintln!("game directory {} (reused: {})", a.dir.display(), a.reused);
        a
    }

    /// `wintomac game add <exe> --title <title>`.
    pub async fn add(&self, exe: &Path, title: &str) -> GameId {
        let g = self
            .core
            .game_add_local(AddLocalGame {
                exe: exe.display().to_string(),
                title: Some(title.to_owned()),
            })
            .await
            .unwrap_or_else(|e| panic!("game add {}: {e:?}", exe.display()));
        eprintln!("game add: game={} title={}", g.id, g.title);
        g.id
    }

    /// `wintomac run <game> [--renderer R] --timeout S -- <args>`, then the session's outcome and
    /// its journal record, for a case that started at `case_started` ([`World::wait_for`]).
    pub async fn run(
        &self,
        game: &GameId,
        renderer: Option<&str>,
        args: Vec<String>,
        timeout_s: u32,
        case_started: Instant,
    ) -> (RunReport, SessionRecord) {
        let s = self
            .core
            .run(RunRequest {
                target: PlanTarget::Game(game.clone()),
                prefix: None,
                renderer: renderer.map(|r| RendererId::new(r).unwrap()),
                diagnostics: false,
                timeout_s: Some(timeout_s),
                args: args.clone(),
            })
            .await
            .unwrap_or_else(|e| panic!("run {game} {args:?}: {e:?}"));
        let report = self.wait_for(&s.session, timeout_s, case_started).await;
        let rec = self
            .sup
            .journal()
            .get(&s.session)
            .ok()
            .flatten()
            .expect("the session is journaled");
        eprintln!("run {game} {args:?}: {}", keys(&report, &rec));
        (report, rec)
    }

    /// The outcome of a run that was just spawned with `--timeout timeout_s`, stopped through the
    /// product's ladder when the case's bound comes first.
    ///
    /// A hung game has to be stopped by the supervisor. If nextest's bound comes first it kills
    /// the test process, the supervisor dies with it, and the Wine tree (its own process groups)
    /// outlives the case and blocks the next holder of the Wine lock. The budget is taken here,
    /// not before the run: a run's timeout counts from the spawn, and the steps before it took
    /// about 80 s on Godot's 180 MB exe in a debug build.
    async fn wait_for(
        &self,
        session: &SessionId,
        timeout_s: u32,
        case_started: Instant,
    ) -> RunReport {
        let secs = |s| Duration::from_secs(u64::from(s));
        let elapsed = case_started.elapsed();
        let deadline = run_deadline_s(timeout_s, elapsed);
        eprintln!("spawned {elapsed:?} into the case: run deadline {deadline} s of {timeout_s} s");
        let report = if deadline == timeout_s {
            tokio::time::timeout(
                secs(timeout_s) + STOP_WAIT,
                self.core.session_wait(session.clone()),
            )
            .await
            .expect("the session ended in time")
        } else if let Ok(r) =
            tokio::time::timeout(secs(deadline), self.core.session_wait(session.clone())).await
        {
            r
        } else {
            eprintln!("the run reached its deadline: stopping it");
            tokio::time::timeout(STOP_WAIT, async {
                let stop = self
                    .core
                    .session_stop(session.clone(), StopModeDto::Graceful)
                    .await;
                eprintln!("session_stop: {stop:?}");
                self.core.session_wait(session.clone()).await
            })
            .await
            .expect("the session ended in time")
        };
        report.expect("session_wait")
    }

    /// The game's prefix (for the case's sweep) once a run created it.
    pub fn register_prefix(&self, case: &mut WineCase, id: &PrefixId) {
        let p = wtm_prefix::layout::load(&self.data.join("prefixes").join(id.as_str()))
            .unwrap_or_else(|e| panic!("prefix {id}: {e:?}"));
        case.wine_prefix(&p, &self.rt, &self.session);
    }

    /// Drains the supervisor, unregisters the product shims of this root and ends the case.
    pub async fn finish(self, mut case: WineCase) {
        let report = self
            .sup
            .drain()
            .await
            .unwrap_or_else(|e| panic!("drain: {e:?}"));
        unregister_shims(&self.data.join("shims"));
        case.sweep_runtime(self.rt.root.as_path());
        let r = case.finish().unwrap_or_else(|e| panic!("{e}"));
        assert!(report.is_clean(), "{report:?}");
        eprintln!("case {} finished: focus={}", r.name, r.focus.key());
    }
}

/// What `wintomac run` prints for a finished session, plus the first window.
pub fn keys(r: &RunReport, rec: &SessionRecord) -> String {
    let code = match &r.outcome {
        Outcome::CleanExit { code } | Outcome::Crash { code, .. } => format!(" exit_code={code}"),
        _ => String::new(),
    };
    let window = match (rec.first_window_at_us, rec.started_at_us) {
        (Some(w), s) => format!(" first_window_ms={}", w.saturating_sub(s) / 1000),
        (None, _) => " first_window=none".into(),
    };
    format!(
        "outcome={}{code} renderer={} focus={} game_mode={} elapsed_ms={} spawn_ms={}{window}",
        r.outcome.key(),
        rec.renderer.as_ref().map_or("none", |r| r.as_str()),
        r.focus.key(),
        r.game_mode.key(),
        r.elapsed.0,
        r.spawn.0
    )
}

/// How long a windowed case waits for a desktop Space, at most ([`wait_for_desktop_space`]).
pub const DESKTOP_SPACE_WAIT: Duration = Duration::from_secs(60);
/// nextest's bound on an `e2e_` case (`.config/nextest.toml`, profile `wine`, its override).
pub const CASE_BOUND: Duration = Duration::from_secs(600);
/// What a case keeps of that bound for its launch, its run and its drain: about 80 s before the
/// spawn on Godot's exe in a debug build (measured 2026-11-04), the scene, and [`AFTER_DEADLINE`].
pub const AFTER_SPACE_WAIT: Duration = Duration::from_secs(145);
/// How long a session gets to end after its run deadline: `services::sessions::ladder` takes at
/// most about 26 s on a game that ignores every rung (WM_CLOSE 10 s, SIGTERM 6 s, kill 10 s;
/// contract-changes "WP-3.2" item 10f).
pub const STOP_WAIT: Duration = Duration::from_secs(30);
/// What a case keeps of [`CASE_BOUND`] behind a run's deadline: [`STOP_WAIT`], then the drain and
/// the sweep.
pub const AFTER_DEADLINE: Duration = Duration::from_secs(45);

/// How long a case that has run for `elapsed` may wait for a desktop Space: a cold root leaves
/// little of [`CASE_BOUND`], and a case nextest kills reports nothing.
fn space_wait(elapsed: Duration) -> Duration {
    CASE_BOUND
        .saturating_sub(elapsed)
        .saturating_sub(AFTER_SPACE_WAIT)
        .min(DESKTOP_SPACE_WAIT)
}

/// The deadline of a run spawned `elapsed` into its case: `wanted` seconds, capped at what is left
/// of [`CASE_BOUND`] behind [`AFTER_DEADLINE`], and 0 when nothing is left.
pub fn run_deadline_s(wanted: u32, elapsed: Duration) -> u32 {
    let left = CASE_BOUND
        .saturating_sub(elapsed)
        .saturating_sub(AFTER_DEADLINE);
    u32::try_from(left.as_secs()).map_or(wanted, |s| s.min(wanted))
}

/// The app filling the main display on the active Space, if it is another app's fullscreen Space.
///
/// While one is active, a CLI launch has nothing to bring the game forward (no activator,
/// `focus=cli`): the game's window opens on another Space, never reaches the on-screen window list
/// and the supervisor records no first window, although the game runs (measured 2026-11-03:
/// contract-changes "WP-3.6" CCR-3.6-4). The cases still require a first window; this names the
/// reason when there is none. Read right after the run: the active Space can change.
pub fn fullscreen_space_owner(game_title: &str) -> Option<String> {
    let main = wtm_sys::display::displays().into_iter().next()?;
    wtm_sys::windows::on_screen().into_iter().find_map(|w| {
        let owner = w.owner_name?;
        (w.layer == 0
            && owner != game_title
            && w.bounds.width == main.width
            && w.bounds.height + 80 > main.height)
            .then_some(owner)
    })
}

/// Waits for a desktop Space (no other app's fullscreen Space for 1.5 s, as a Space change
/// animates), right before a windowed launch, for at most what [`space_wait`] allows a case that
/// started at `case_started`. It only moves the launch: the case then runs and asserts its first
/// window whatever the Space is, because a maximised window looks like a fullscreen Space here.
/// Returns the app whose fullscreen Space is still active, for [`no_first_window`].
pub async fn wait_for_desktop_space(game_title: &str, case_started: Instant) -> Option<String> {
    let end = Instant::now() + space_wait(case_started.elapsed());
    let mut clear = 0;
    loop {
        let owner = fullscreen_space_owner(game_title);
        clear = if owner.is_some() { 0 } else { clear + 1 };
        if clear >= 3 {
            return None;
        }
        if Instant::now() >= end {
            if let Some(o) = &owner {
                eprintln!("{game_title}: launching with {o}'s fullscreen Space still active");
            }
            return owner;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// The failure text of a case without a first window.
pub fn no_first_window(game_title: &str, space_owner: Option<&str>) -> String {
    match space_owner {
        Some(o) => format!(
            "{game_title}: no first window on screen, and {o}'s fullscreen Space was active: the \
             window opened on another Space. Not a game failure; run the case on a desktop Space"
        ),
        None => format!("{game_title}: no first window on screen"),
    }
}

/// The session's `wine.log`.
pub fn wine_log(rec: &SessionRecord) -> String {
    std::fs::read_to_string(rec.log.as_path()).unwrap_or_default()
}

/// A key of the session's `env.redacted` (`KEY=value` lines).
pub fn session_env(rec: &SessionRecord, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(rec.dir.as_path().join("env.redacted")).ok()?;
    let prefix = format!("{key}=");
    text.lines()
        .find_map(|l| l.strip_prefix(&prefix).map(str::to_owned))
}

/// The MoltenVK 1.4.2 ICD the plan must point `VK_DRIVER_FILES` at.
pub fn moltenvk_icd_ok(rec: &SessionRecord) -> bool {
    session_env(rec, "VK_DRIVER_FILES")
        .is_some_and(|v| v.contains("/moltenvk-1.4.2-") && v.ends_with("MoltenVK_icd.json"))
}

/// Unregisters (and deletes) every bundle under `shims`.
pub fn unregister_shims(shims: &Path) {
    let Ok(rd) = std::fs::read_dir(shims) else {
        return;
    };
    let writer = wtm_shim::ShimWriter::new(shims);
    for b in rd.flatten() {
        let p = b.path();
        if p.extension().is_some_and(|e| e == "app") {
            match writer.remove(&p) {
                Ok(()) => eprintln!("unregistered {}", p.display()),
                Err(e) => eprintln!("removing {}: {e}", p.display()),
            }
        }
    }
}

/// Unregisters the shims a killed earlier run left registered under the data root.
pub fn unregister_leftovers(w: &World) {
    unregister_shims(&w.data.join("shims"));
}

/// The catalog's test game `id`.
pub fn test_game(id: &str) -> TestGame {
    let c = wtm_catalog::compiled().unwrap().catalog();
    wtm_diag::testgames::game(c, id).unwrap().clone()
}

/// `game`'s own arguments followed by `more`.
pub fn args(game: &TestGame, more: &[&str]) -> Vec<String> {
    game.args
        .iter()
        .cloned()
        .chain(more.iter().map(|s| (*s).to_owned()))
        .collect()
}
