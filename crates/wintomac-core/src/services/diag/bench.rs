//! `bench run <game-id> | --suite no-account [--runs N]` and `bench compare <baseline>`
//! (ARCHITECTURE §19 T4/T6; MILESTONES WP-4.4 tasks 2–3; kickoff WP-4.4 tasks 5–6).
//!
//! - **Attended-lite.** A locked screen refuses the run before anything starts
//!   (`NeedsUserAction`, exit 4); every run records its focus, and the report's `focus=` is
//!   `frontmost` only when every measured run was.
//! - **Cases.** `--suite <s>`: the `catalog/testgames.toml` games whose `suites` name `s` and that
//!   have a `benchmark`; each game's directory is assembled from its installed artifacts under
//!   `$DATA/library/<id>/` (`wtm_diag::testgames::assemble`, a clone of the store's trees: about
//!   1.4 GB for Xonotic) and **added to that root's library** (`game add`, idempotent), so a suite
//!   run leaves its games in the root it ran on. A game id: that library game with its own
//!   arguments, HUD only.
//! - **The plan first.** Before its runs, each case asks the planner what it would launch
//!   (`library::plan`): a test game whose plan picks another graphics API than the one the case
//!   is about (Xonotic's exe also names `d3d9.dll`, so without a recipe it plans D3D9) is not run
//!   and its rows say why (`invalid`), rather than measuring the wrong path. The plan also gives
//!   the game's prefix and install root, so even the first cold run empties the prefix's caches.
//! - **Runs** (through `sessions::run_for_bench`, the launch with the HUD log): the benchmark's
//!   `setup` commands first (each an argv whose program is the game's own exe,
//!   `wtm_diag::bench::setup_args`; not measured: Godot's project import), then `runs` cold runs
//!   (each after emptying the game's known shader caches, `wtm_diag::bench::cold_cache_paths`,
//!   and recording what it emptied), then one warm-up run and `runs` warm runs.
//! - **Figures** from each run's `hud.csv` inside T4's window (`wtm_diag::bench::Window`: from
//!   Game Mode on + 1 s when the session measured it at the run's start, ended at the game's own
//!   frame count when it idles after a timedemo); a run that did not end as a benchmark ends,
//!   whose Game Mode came on in mid-benchmark, that has no window end, or that measured fewer
//!   than the case's `min_frames` is recorded and left out of the figures
//!   (`wtm_diag::bench::run_problem`). Each run records where its window started
//!   (`window_from`, `window_from_ms`), and a row whose valid runs start apart says so
//!   (`wtm_diag::bench::summarize`). The game's own results come through its reader
//!   (DarkPlaces' `benchmark.log` and Godot's JSON are copied beside the records, the timedemo
//!   lines are read from `wine.log`).
//! - **The game's own FPS and the cap.** A present rate stops at the display's refresh, so a
//!   row also carries the rate the game measured itself where its reader gives results
//!   (`own_fps_milli`: the timedemo lines; Godot's JSON has frame times and no rate, so its
//!   rows are HUD-only), and each run records the refresh rates of the displays its plan saw
//!   (from the session's `inputs.json`). A row whose best figure sits at one of them is marked
//!   (`fps_capped_at_hz`, and its `note`), and a row whose runs recorded no display says that
//!   its cap could not be judged; `bench compare` gates on the own FPS too where the baseline
//!   has it, and says what a pass does not show: a figure capped on either side, or an own
//!   FPS the baseline has nothing to compare with (`wtm_diag::bench::compare`).
//! - **Cancel.** A cancelled job stops the game's session and lets its launch end, so no game
//!   is left running until its timeout.
//! - **Files.** `$DATA/diag/bench/<stamp>/<case>.json` per case and `summary.json`; a summary
//!   kept as `bench/baselines/m4.json` is the T6 baseline. `bench compare` reads the newest
//!   summary of the baseline's target. All file work runs on the blocking pool.

use super::{BENCH_OWNER, detached, store_paths};
use crate::api::{
    AddLocalGame, BenchCache, BenchCase, BenchComparison, BenchDelta, BenchReport, BenchRequest,
    BenchTargetDto, JobIdDto, JobResult, PlanRequest, PlanTarget, StopModeDto,
};
use crate::services::Services;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_diag::bench::{self as wb, Cache, CaseRecord, RunRecord, Summary, SummaryRow};
use wtm_model::catalog::{ResultsReader, ResultsReaderKind, TestGame};
use wtm_model::{
    BenchSpec, BenchTarget, CoreError, FocusState, GameId, GfxApi, JobCx, JobKind, OutcomeRecord,
    RendererId, async_trait,
};

/// The stop ladder of a library game's bench run (no `benchmark` of its own).
const GAME_TIMEOUT_S: u32 = 60;

/// How often a cancelled bench asks the game's session to stop while its launch ends.
const STOP_RETRY: Duration = Duration::from_secs(2);

/// One finished bench launch.
#[derive(Debug, Clone)]
pub(crate) struct Launched {
    pub(crate) session: String,
    pub(crate) log_dir: PathBuf,
    pub(crate) outcome: OutcomeRecord,
}

/// What the planner would launch for a game now, before its runs.
#[derive(Debug, Clone, Default)]
pub(crate) struct Preview {
    /// The plan's `graphics.api` (`None`: the scan found no API, as for Godot today).
    pub(crate) api: Option<GfxApi>,
    /// The head of its chain.
    pub(crate) renderer: Option<String>,
    /// The game's prefix (`…/prefixes/<id>/pfx`).
    pub(crate) pfx: Option<PathBuf>,
    /// The game's install root (`d:`).
    pub(crate) game_dir: Option<PathBuf>,
}

/// How the bench prepares and launches: the product goes through the library and
/// `sessions::run_for_bench`; tests inject a fake.
#[async_trait]
pub(crate) trait BenchLauncher: Send + Sync {
    /// The library game of a test game, with its directory (assembled from the store).
    async fn prepare(&self, game: &TestGame) -> Result<(GameId, PathBuf), CoreError>;
    /// What the planner would launch for `game` now.
    async fn preview(&self, game: &GameId) -> Result<Preview, CoreError>;
    async fn launch(
        &self,
        game: &GameId,
        args: Vec<String>,
        timeout_s: u32,
    ) -> Result<Launched, CoreError>;
    /// Stops `game`'s live session, if one runs (a cancelled bench).
    async fn stop(&self, game: &GameId);
}

struct ProductBench {
    s: Services,
}

#[async_trait]
impl BenchLauncher for ProductBench {
    async fn prepare(&self, game: &TestGame) -> Result<(GameId, PathBuf), CoreError> {
        let paths = store_paths(&self.s);
        let data = self.s.root.data.clone();
        let g = game.clone();
        let dir = blocking(move || {
            let catalog = wtm_catalog::compiled()?.catalog().clone();
            let store = wtm_store::Store::open(paths)
                .map_err(|e| CoreError::internal(format!("the artifact store: {e}")))?;
            let installed = store
                .installed()
                .map_err(|e| CoreError::internal(format!("the artifact store: {e}")))?;
            let tree_of = |r: &wtm_model::ArtifactRef| {
                installed
                    .iter()
                    .find(|i| i.artifact().id == r.id && i.artifact().sha256 == r.sha256)
                    .map(|i| i.dir.clone())
            };
            let dest = wtm_diag::testgames::library_dir(&data, &g);
            wtm_diag::testgames::assemble(&catalog, &g, &tree_of, &dest).map_err(|e| match e {
                wtm_diag::testgames::TestGameError::NotInstalled(_) => {
                    CoreError::not_found(e.to_string())
                }
                e => CoreError::internal(e.to_string()),
            })
        })
        .await??;
        let added = crate::services::library::game_add_local(
            &self.s,
            AddLocalGame {
                exe: dir.exe.display().to_string(),
                title: Some(game.title.clone()),
            },
        )
        .await?;
        Ok((added.id, dir.dir))
    }

    async fn preview(&self, game: &GameId) -> Result<Preview, CoreError> {
        let target = PlanTarget::Game(game.clone());
        let p = crate::services::library::plan(
            &self.s,
            PlanRequest {
                target: target.clone(),
                renderer: None,
            },
        )
        .await?;
        let api = p
            .values
            .iter()
            .find(|v| v.key == "graphics.api")
            .and_then(|v| serde_json::from_value(serde_json::Value::from(v.value.clone())).ok());
        let game_dir = crate::services::library::launch_drive_root(&self.s, &target)
            .await
            .ok()
            .map(|d| d.as_path().to_path_buf());
        Ok(Preview {
            api,
            renderer: p.chain.first().map(|c| c.renderer.to_string()),
            pfx: p.prefix.as_ref().map(|id| {
                wtm_prefix::layout::prefix_dir(&self.s.root.data, id).join(wtm_prefix::layout::PFX)
            }),
            game_dir,
        })
    }

    async fn launch(
        &self,
        game: &GameId,
        args: Vec<String>,
        timeout_s: u32,
    ) -> Result<Launched, CoreError> {
        let b = crate::services::sessions::run_for_bench(
            &self.s,
            crate::services::sessions::BenchLaunch {
                target: PlanTarget::Game(game.clone()),
                renderer: None,
                args,
                timeout_s: Some(timeout_s),
            },
        )
        .await?;
        Ok(Launched {
            session: b.session.to_string(),
            log_dir: b.log_dir.as_path().to_path_buf(),
            outcome: b.outcome,
        })
    }

    async fn stop(&self, game: &GameId) {
        let j = crate::services::sessions::journal(&self.s);
        let live = blocking(move || crate::services::sessions::live_gui_sessions(&j))
            .await
            .unwrap_or_default();
        for r in live.into_iter().filter(|r| r.game.as_ref() == Some(game)) {
            if let Err(e) = crate::services::sessions::session_stop(
                &self.s,
                r.id.clone(),
                StopModeDto::Graceful,
            )
            .await
            {
                tracing::warn!(session = %r.id, error = %e, "bench: could not stop a cancelled run");
            }
        }
    }
}

/// `f` on the blocking pool.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("bench task: {e}")))
}

pub(crate) async fn bench_run(s: &Services, r: BenchRequest) -> Result<JobIdDto, CoreError> {
    // A bad request is refused as such before the launch path is looked at.
    check(&r)?;
    if s.launch_driver().is_err() {
        return Err(crate::not_implemented(
            "bench: the launch path (WP-1.4 shim, WP-1.3b planner, WP-1.5 supervisor) is not wired",
            BENCH_OWNER,
        ));
    }
    let launcher: Arc<dyn BenchLauncher> = Arc::new(ProductBench { s: detached(s) });
    bench_run_with(s, r, &wtm_diag::probe::SystemProbe, launcher)
}

/// The request's own checks: at least one run, and a target with cases.
fn check(r: &BenchRequest) -> Result<Vec<Planned>, CoreError> {
    if r.runs == 0 {
        return Err(CoreError::invalid_input("--runs must be at least 1"));
    }
    plan_cases(&r.target)
}

/// One case to run.
#[derive(Debug, Clone)]
struct Planned {
    id: String,
    test_game: Option<TestGame>,
    game: Option<GameId>,
    /// The API the case is about (a test game's `api`).
    api: Option<GfxApi>,
    args: Vec<String>,
    /// Each setup command as arguments of the game's exe (`wb::setup_args`).
    setup: Vec<Vec<String>>,
    timeout_s: u32,
    min_frames: Option<u32>,
    reader: Option<ResultsReader>,
}

fn plan_cases(target: &BenchTargetDto) -> Result<Vec<Planned>, CoreError> {
    match target {
        BenchTargetDto::Game(g) => Ok(vec![Planned {
            id: g.to_string(),
            test_game: None,
            game: Some(g.clone()),
            api: None,
            args: Vec::new(),
            setup: Vec::new(),
            timeout_s: GAME_TIMEOUT_S,
            min_frames: None,
            reader: None,
        }]),
        BenchTargetDto::Suite(suite) => {
            let catalog = wtm_catalog::compiled()?.catalog();
            let mut cases = Vec::new();
            for g in catalog
                .testgames
                .games
                .iter()
                .filter(|g| g.suites.iter().any(|s| s == suite))
            {
                let Some(b) = g.benchmark.as_ref() else {
                    continue;
                };
                let setup = b
                    .setup
                    .iter()
                    .map(|argv| wb::setup_args(argv, g.entry.as_str()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        CoreError::invalid_input(format!("{}: {e} (catalog/testgames.toml)", g.id))
                    })?;
                cases.push(Planned {
                    id: g.id.clone(),
                    test_game: Some(g.clone()),
                    game: None,
                    api: Some(g.api),
                    args: g.args.iter().chain(&b.args).cloned().collect(),
                    setup,
                    timeout_s: b.timeout_s,
                    min_frames: Some(b.min_frames),
                    reader: b.reader.clone(),
                });
            }
            if cases.is_empty() {
                return Err(CoreError::invalid_input(format!(
                    "no benchmark in the suite {suite:?} (catalog/testgames.toml `suites`)"
                )));
            }
            Ok(cases)
        }
    }
}

/// [`bench_run`] with its probe (the screen lock) and launcher.
pub(crate) fn bench_run_with(
    s: &Services,
    r: BenchRequest,
    probe: &dyn wtm_diag::probe::Probe,
    launcher: Arc<dyn BenchLauncher>,
) -> Result<JobIdDto, CoreError> {
    let cases = check(&r)?;
    if probe.screen_locked().unwrap_or(false) {
        return Err(CoreError::needs_user_action(
            "The screen is locked. A bench run needs an unlocked screen and the game frontmost \
             (attended-lite): unlock the Mac, then run it again.",
        ));
    }
    let (target, kind) = match &r.target {
        BenchTargetDto::Game(g) => (g.to_string(), BenchTarget::Game { game: g.clone() }),
        BenchTargetDto::Suite(su) => (
            format!("suite:{su}"),
            BenchTarget::Suite { suite: su.clone() },
        ),
    };
    let macos_build = {
        use wtm_diag::probe::Probe as _;
        wtm_diag::probe::SystemProbe
            .macos()
            .map(|m| m.build)
            .unwrap_or_else(|_| "unknown".into())
    };
    let run = Arc::new(BenchRun {
        target: target.clone(),
        runs: r.runs,
        cases,
        launcher,
        bench_dir: store_paths(s).diag_bench(),
        macos_build,
    });
    let kind = JobKind::Bench(BenchSpec {
        target: kind,
        runs: r.runs,
    });
    let label =
        crate::services::jobs::titles::label(&s.root.data, &kind, format!("bench {target}"));
    let job = s.jobs.start(&kind, label, move |cx| {
        let run = run.clone();
        async move { run.go(&cx).await }
    });
    Ok(JobIdDto { job })
}

/// Where a run sits in a case's plan.
#[derive(Debug, Clone, Copy)]
struct Slot {
    index: usize,
    cache: Cache,
    warm_up: bool,
}

/// The job's progress steps.
struct Steps {
    at: u16,
    total: u16,
}

impl Steps {
    fn next(&mut self, cx: &JobCx, what: &str) {
        self.at = self.at.saturating_add(1);
        cx.progress.step(self.at, self.total, what);
    }

    fn skip(&mut self, n: usize) {
        self.at = self.at.saturating_add(u16::try_from(n).unwrap_or(u16::MAX));
    }
}

struct BenchRun {
    target: String,
    runs: u8,
    cases: Vec<Planned>,
    launcher: Arc<dyn BenchLauncher>,
    bench_dir: PathBuf,
    macos_build: String,
}

/// Removes `p`; whether it is gone.
fn remove_path(p: &Path) -> bool {
    let r = if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    };
    match r {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(path = %p.display(), error = %e, "bench: a shader cache was not emptied");
            false
        }
    }
}

/// Empties the known shader caches of a game (beside its exe and in its prefix); returns what
/// it emptied.
fn empty_cold_caches(game_dir: Option<&Path>, pfx: Option<&Path>) -> Vec<String> {
    wb::cold_cache_paths(game_dir, pfx)
        .into_iter()
        .filter(|p| remove_path(p))
        .map(|p| p.display().to_string())
        .collect()
}

impl BenchRun {
    fn per_case(&self) -> usize {
        2 * usize::from(self.runs) + 1
    }

    fn steps(&self) -> u16 {
        let setup: usize = self.cases.iter().map(|c| c.setup.len()).sum();
        let n = self.per_case() * self.cases.len() + setup;
        u16::try_from(n).unwrap_or(u16::MAX)
    }

    async fn go(&self, cx: &JobCx) -> Result<JobResult, CoreError> {
        let stamp = wtm_diag::timefmt::file_stamp(wtm_diag::timefmt::now_ms());
        let dir = self.bench_dir.join(&stamp);
        let d = dir.clone();
        blocking(move || {
            std::fs::create_dir_all(&d)
                .map_err(|e| CoreError::internal(format!("create {}: {e}", d.display())))
        })
        .await??;
        let mut steps = Steps {
            at: 0,
            total: self.steps(),
        };
        let mut rows: Vec<SummaryRow> = Vec::new();
        let mut cases: Vec<BenchCase> = Vec::new();
        let mut focus = FocusState::Frontmost;
        for c in &self.cases {
            let (record, case_focus) = self.run_case(cx, c, &dir, &mut steps).await?;
            if focus == FocusState::Frontmost {
                focus = case_focus;
            }
            let file = dir.join(format!("{}.json", c.id));
            let json = serde_json::to_string_pretty(&record)
                .map_err(|e| CoreError::internal(format!("bench record: {e}")))?;
            let f = file.clone();
            blocking(move || {
                std::fs::write(&f, json)
                    .map_err(|e| CoreError::internal(format!("write {}: {e}", f.display())))
            })
            .await??;
            for row in wb::summarize(&record) {
                if let Some(why) = row.invalid.as_deref().or(row.note.as_deref()) {
                    tracing::warn!(case = %row.id, cache = row.cache.key(), note = why, "bench");
                }
                cases.push(BenchCase {
                    id: row.id.clone(),
                    fps_median: row.fps_median,
                    fps_p1_low: row.fps_p1_low,
                    cache: match row.cache {
                        Cache::Cold => BenchCache::Cold,
                        Cache::Warm => BenchCache::Warm,
                    },
                    stutter_per_min_milli: row.stutter_per_min_milli,
                    frames: row.frames,
                    renderer: row.renderer.clone().and_then(|r| RendererId::new(r).ok()),
                    results: Some(file.display().to_string()),
                    own_fps_milli: row.own_fps_milli,
                    fps_capped_at_hz: row.fps_capped_at_hz,
                });
                rows.push(row);
            }
        }
        let summary = Summary {
            schema: wb::SCHEMA,
            target: self.target.clone(),
            at: wtm_diag::timefmt::rfc3339(wtm_diag::timefmt::now_ms()),
            macos_build: self.macos_build.clone(),
            focus: focus.key().to_owned(),
            cases: rows,
        };
        let file = dir.join(wb::SUMMARY);
        let json = serde_json::to_string_pretty(&summary)
            .map_err(|e| CoreError::internal(format!("bench summary: {e}")))?;
        blocking(move || {
            std::fs::write(&file, json)
                .map_err(|e| CoreError::internal(format!("write {}: {e}", file.display())))
        })
        .await??;
        Ok(JobResult::Bench(BenchReport {
            target: self.target.clone(),
            runs: self.runs,
            focus,
            cases,
        }))
    }

    /// One case: its plan check, setup, cold, warm-up and warm runs. Returns its record and the
    /// first focus state of a measured run that was not frontmost.
    async fn run_case(
        &self,
        cx: &JobCx,
        c: &Planned,
        dir: &Path,
        steps: &mut Steps,
    ) -> Result<(CaseRecord, FocusState), CoreError> {
        let named = |mut e: CoreError| {
            e.message = format!("{}: {}", c.id, e.message);
            e
        };
        let (game, test_dir) = match (&c.game, &c.test_game) {
            (Some(g), _) => (g.clone(), None),
            (None, Some(t)) => {
                let (g, d) = self.launcher.prepare(t).await.map_err(named)?;
                (g, Some(d))
            }
            (None, None) => return Err(CoreError::internal(format!("{}: no game", c.id))),
        };
        let preview = self.launcher.preview(&game).await.map_err(named)?;
        let mut record = CaseRecord {
            schema: wb::SCHEMA,
            case: c.id.clone(),
            planned_renderer: preview.renderer.clone(),
            skipped: None,
            runs: Vec::new(),
        };
        if let (Some(want), Some(got)) = (c.api, preview.api)
            && want != got
        {
            let (want, got) = (want.as_str(), got.as_str());
            record.skipped = Some(format!(
                "not run: the planner chose {got} ({}) for this {want} game, so the case would \
                 not measure its {want} path; a recipe or a per-game layer must put {want} \
                 first (contract-changes \"M4: WP-4.4\" R14, R15)",
                preview.renderer.as_deref().unwrap_or("no renderer"),
            ));
            steps.skip(self.per_case() + c.setup.len());
            return Ok((record, FocusState::Frontmost));
        }
        let game_dir = test_dir.or(preview.game_dir);
        let pfx = preview.pfx;
        for args in &c.setup {
            steps.next(cx, &format!("{} setup", c.id));
            self.launch(cx, &game, args.clone(), c.timeout_s).await?;
        }
        let mut focus = FocusState::Frontmost;
        let plan: Vec<(Cache, bool)> =
            std::iter::repeat_n((Cache::Cold, false), usize::from(self.runs))
                .chain(std::iter::once((Cache::Warm, true)))
                .chain(std::iter::repeat_n(
                    (Cache::Warm, false),
                    usize::from(self.runs),
                ))
                .collect();
        for (i, (cache, warm_up)) in plan.into_iter().enumerate() {
            let what = if warm_up {
                "warm-up".to_owned()
            } else {
                format!("{} run", cache.key())
            };
            steps.next(cx, &format!("{} {what}", c.id));
            let results_file = c
                .reader
                .as_ref()
                .and_then(|r| r.file.as_ref())
                .zip(game_dir.as_ref())
                .map(|(f, d)| d.join(f));
            let (gd, pf, rf) = (game_dir.clone(), pfx.clone(), results_file.clone());
            let emptied = blocking(move || {
                if let Some(f) = &rf {
                    let _ = std::fs::remove_file(f);
                }
                if cache == Cache::Cold {
                    empty_cold_caches(gd.as_deref(), pf.as_deref())
                } else {
                    Vec::new()
                }
            })
            .await?;
            let l = self.launch(cx, &game, c.args.clone(), c.timeout_s).await?;
            if !warm_up
                && l.outcome.focus != FocusState::Frontmost
                && focus == FocusState::Frontmost
            {
                focus = l.outcome.focus;
            }
            let slot = Slot {
                index: i,
                cache,
                warm_up,
            };
            let (d, case) = (dir.to_path_buf(), c.clone());
            let rec =
                blocking(move || run_record(&d, &case, slot, &l, results_file.as_deref(), emptied))
                    .await?;
            record.runs.push(rec);
        }
        Ok((record, focus))
    }

    /// One launch; a cancel stops the game's session and waits for the launch to end with it
    /// (the launch is never dropped half-way).
    async fn launch(
        &self,
        cx: &JobCx,
        game: &GameId,
        args: Vec<String>,
        timeout_s: u32,
    ) -> Result<Launched, CoreError> {
        if cx.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        let fut = self.launcher.launch(game, args, timeout_s);
        tokio::pin!(fut);
        tokio::select! {
            r = &mut fut => r,
            () = cx.cancel.cancelled() => {
                loop {
                    self.launcher.stop(game).await;
                    if tokio::time::timeout(STOP_RETRY, &mut fut).await.is_ok() {
                        break;
                    }
                }
                Err(CoreError::cancelled())
            }
        }
    }
}

/// One run's record: its window, HUD figures, validity, focus and outcome, and the game's own
/// results (blocking: it reads the session's files and copies the results file).
fn run_record(
    dir: &Path,
    c: &Planned,
    slot: Slot,
    l: &Launched,
    results_file: Option<&Path>,
    emptied: Vec<String>,
) -> RunRecord {
    let kind = c.reader.as_ref().map(|r| r.kind);
    let mut results = Vec::new();
    let mut copied = None;
    match kind {
        Some(ResultsReaderKind::TimedemoConsole) => {
            let log = std::fs::read_to_string(l.log_dir.join("wine.log")).unwrap_or_default();
            results = wb::timedemo_console(&log);
        }
        Some(ResultsReaderKind::DarkplacesLog | ResultsReaderKind::GodotJson) => {
            if let Some(f) = results_file
                && let Ok(text) = std::fs::read_to_string(f)
            {
                if kind == Some(ResultsReaderKind::DarkplacesLog) {
                    results = wb::darkplaces_log(&text);
                }
                let name = f
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "results".into());
                let to = dir.join(format!("{}-{}-{name}", c.id, slot.index));
                if std::fs::write(&to, &text).is_ok() {
                    copied = Some(to.display().to_string());
                }
            }
        }
        Some(ResultsReaderKind::HudOnly) | None => {}
    }
    // A timedemo leaves the game idling at its console: its own frame count ends the window.
    let end = match kind {
        Some(ResultsReaderKind::TimedemoConsole) => {
            wb::WindowEnd::Needed(results.first().map(|r| r.frames))
        }
        _ => wb::WindowEnd::NotNeeded,
    };
    let m = &l.outcome.metrics;
    let start = wb::Window::start(
        m.first_window_ms.map(|x| x.0),
        m.game_mode_on_ms.map(|x| x.0),
    );
    let window = wb::Window {
        from_ms: start.from_ms,
        until_frame: match end {
            wb::WindowEnd::Needed(n) => n,
            wb::WindowEnd::NotNeeded => None,
        },
    };
    let hud = std::fs::read_to_string(l.log_dir.join("hud.csv")).unwrap_or_default();
    let stats = wb::run_stats_in(&wb::hud_intervals_us(&hud), &window);
    // The displays the run's plan saw (A12's record beside the plan): a figure at one of their
    // refresh rates is capped by it.
    let inputs = std::fs::read_to_string(l.log_dir.join(wtm_model::RecordedInputs::FILE))
        .unwrap_or_default();
    let display_refresh_milli_hz = wb::display_refresh_milli_hz(&inputs);
    let outcome = l.outcome.outcome.key();
    let invalid = if slot.warm_up {
        None
    } else {
        wb::run_problem(outcome, stats.as_ref(), c.min_frames, start, end)
    };
    RunRecord {
        session: l.session.clone(),
        log_dir: l.log_dir.display().to_string(),
        cache: slot.cache,
        warm_up: slot.warm_up,
        outcome: outcome.to_owned(),
        focus: l.outcome.focus.key().to_owned(),
        renderer: l.outcome.renderer.as_ref().map(ToString::to_string),
        stats,
        results,
        results_file: copied,
        window_from: Some(start.from.key().to_owned()),
        window_from_ms: Some(window.from_ms),
        window_until_frame: window.until_frame,
        emptied,
        display_refresh_milli_hz,
        invalid,
    }
}

pub(crate) async fn bench_compare(
    s: &Services,
    baseline: String,
) -> Result<BenchComparison, CoreError> {
    let bench_dir = store_paths(s).diag_bench();
    let base = baseline.clone();
    let deltas = blocking(move || {
        let text = std::fs::read_to_string(&base)
            .map_err(|e| CoreError::not_found(format!("baseline {base}: {e}")))?;
        let b = Summary::parse(&text)
            .map_err(|e| CoreError::invalid_input(format!("baseline {base}: {e}")))?;
        let latest = wb::latest_summary_for(&bench_dir, &b.target).ok_or_else(|| {
            CoreError::not_found(format!(
                "no bench results for {} under {}: run `jmac bench run` first",
                b.target,
                bench_dir.display()
            ))
        })?;
        let r = Summary::parse(
            &std::fs::read_to_string(&latest)
                .map_err(|e| CoreError::internal(format!("{}: {e}", latest.display())))?,
        )
        .map_err(|e| CoreError::integrity(format!("{}: {e}", latest.display())))?;
        Ok::<_, CoreError>(wb::compare(&r, &b))
    })
    .await??;
    for d in deltas.iter().filter(|d| d.note.is_some()) {
        tracing::warn!(case = %d.id, cache = d.cache.key(), note = d.note.as_deref().unwrap_or(""), "bench compare");
    }
    Ok(BenchComparison {
        baseline,
        cases: deltas
            .into_iter()
            .map(|d| BenchDelta {
                id: d.id,
                fps_median: d.fps_median,
                baseline_fps_median: d.baseline_fps_median,
                regressed: d.regressed,
                cache: match d.cache {
                    Cache::Cold => BenchCache::Cold,
                    Cache::Warm => BenchCache::Warm,
                },
                renderer: d.renderer.and_then(|r| RendererId::new(r).ok()),
                stutter_per_min_milli: d.stutter_per_min_milli,
                baseline_stutter_per_min_milli: d.baseline_stutter_per_min_milli,
                own_fps_milli: d.own_fps_milli,
                baseline_own_fps_milli: d.baseline_own_fps_milli,
                fps_capped_at_hz: d.fps_capped_at_hz,
                baseline_fps_capped_at_hz: d.baseline_fps_capped_at_hz,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests;
