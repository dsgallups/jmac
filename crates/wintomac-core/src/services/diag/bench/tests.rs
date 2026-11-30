//! The bench job on a fake launcher: refusals, the plan check, the run plan, cold caches, the
//! measured window, valid runs (a late Game Mode edge among them, and windows that start
//! apart), cancel, the figures and files, and T6.

use super::*;
use crate::api::JobDone;
use crate::wiring::{DataRoot, Seams};
use std::collections::HashMap;
use std::sync::Mutex;
use wtm_model::{Millis, Outcome, OutcomeMetrics};

/// What the fake HUD writes per run: a 1 s first frame, then `frames` at `interval` ms, then
/// `tail` frames at `tail_interval` ms (a game idling after its benchmark).
#[derive(Clone)]
struct Hud {
    interval: &'static str,
    frames: usize,
    tail: usize,
    tail_interval: &'static str,
    /// The timedemo line in `wine.log`.
    timedemo: &'static str,
}

impl Hud {
    fn steady(interval: &'static str, frames: usize) -> Hud {
        Hud {
            interval,
            frames,
            tail: 0,
            tail_interval: "20.00",
            timedemo: "1100 frames 6.3 seconds 174.6 fps\n",
        }
    }
}

/// The fake's knobs.
#[derive(Clone)]
struct Script {
    hud: Hud,
    focus: FocusState,
    /// The planner's API per test game id (default: the game's own `api`).
    plan_api: HashMap<&'static str, GfxApi>,
    /// The outcome of launch number n (1-based); `StoppedByUser` otherwise.
    outcomes: HashMap<usize, Outcome>,
    metrics: OutcomeMetrics,
    /// The metrics of launch number n (1-based); `metrics` otherwise.
    metrics_at: HashMap<usize, OutcomeMetrics>,
    /// Launches wait until `stop`.
    hang: bool,
    /// The main display's refresh rate (mHz) in each session's `inputs.json`; `None`: the
    /// session records no inputs.
    refresh_milli_hz: Option<u32>,
    /// What a game with a results file (`reader.file`, DarkPlaces' `benchmark.log`) writes there
    /// on each launch.
    results_file: Option<&'static str>,
}

impl Script {
    fn new(hud: Hud) -> Script {
        Script {
            hud,
            focus: FocusState::Frontmost,
            plan_api: HashMap::new(),
            outcomes: HashMap::new(),
            metrics: OutcomeMetrics::default(),
            metrics_at: HashMap::new(),
            hang: false,
            refresh_milli_hz: None,
            results_file: None,
        }
    }
}

/// A planted cache's presence at one launch: (`.dxvk-cache` beside the exe, Godot's
/// `shader_cache` in the prefix).
type Seen = (bool, bool);

struct FakeBench {
    root: PathBuf,
    script: Script,
    /// Test game ids by library id.
    games: Mutex<HashMap<String, TestGame>>,
    /// (game, args) of each launch.
    launched: Mutex<Vec<(String, Vec<String>)>>,
    /// The planted caches at each launch (they are written again after each, as a game does).
    caches: Mutex<Vec<Seen>>,
    stops: Mutex<u32>,
    release: tokio::sync::Notify,
}

impl FakeBench {
    fn game_dir(&self, game: &GameId) -> PathBuf {
        match self.games.lock().unwrap().get(&game.to_string()) {
            Some(t) => self.root.join("library").join(&t.id),
            None => self.root.join("gamedir"),
        }
    }

    fn pfx(&self, game: &GameId) -> PathBuf {
        self.root
            .join("prefixes")
            .join(game.to_string())
            .join("pfx")
    }

    fn dxvk(&self, game: &GameId) -> PathBuf {
        self.game_dir(game).join("bin/x.dxvk-cache")
    }

    fn shader_cache(&self, game: &GameId) -> PathBuf {
        self.pfx(game)
            .join("drive_c/users/u/AppData/Roaming/Godot/app_userdata/P/shader_cache")
    }

    fn plant(&self, game: &GameId) {
        std::fs::create_dir_all(self.dxvk(game).parent().unwrap()).unwrap();
        std::fs::write(self.dxvk(game), "c").unwrap();
        std::fs::create_dir_all(self.shader_cache(game)).unwrap();
    }
}

#[async_trait]
impl BenchLauncher for FakeBench {
    async fn prepare(&self, game: &TestGame) -> Result<(GameId, PathBuf), CoreError> {
        let d = self.root.join("library").join(&game.id);
        std::fs::create_dir_all(&d).unwrap();
        let hex: String = game.id.bytes().map(|b| format!("{b:02x}")).collect();
        let id = GameId::local(&hex).unwrap();
        self.games
            .lock()
            .unwrap()
            .insert(id.to_string(), game.clone());
        Ok((id, d))
    }

    async fn preview(&self, game: &GameId) -> Result<Preview, CoreError> {
        let t = self.games.lock().unwrap().get(&game.to_string()).cloned();
        let api = t.as_ref().map(|t| {
            self.script
                .plan_api
                .get(t.id.as_str())
                .copied()
                .unwrap_or(t.api)
        });
        Ok(Preview {
            api,
            renderer: Some("winevulkan".into()),
            pfx: Some(self.pfx(game)),
            game_dir: t.is_none().then(|| self.game_dir(game)),
        })
    }

    async fn launch(
        &self,
        game: &GameId,
        args: Vec<String>,
        _t: u32,
    ) -> Result<Launched, CoreError> {
        let n = {
            let mut l = self.launched.lock().unwrap();
            l.push((game.to_string(), args));
            l.len()
        };
        self.caches
            .lock()
            .unwrap()
            .push((self.dxvk(game).is_file(), self.shader_cache(game).is_dir()));
        self.plant(game);
        if self.script.hang {
            self.release.notified().await;
        }
        let h = &self.script.hud;
        let dir = self.root.join(format!("logs/sessions/g/{n:04}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut csv =
            String::from("frame,interval_ms,gpu_ms,gfx_mem_mb,proc_mem_mb\n0,1000.00,1,1,1\n");
        for i in 0..h.frames + h.tail {
            let iv = if i < h.frames {
                h.interval
            } else {
                h.tail_interval
            };
            csv.push_str(&format!("{},{iv},1.00,1.00,1.00\n", i + 1));
        }
        std::fs::write(dir.join("hud.csv"), csv).unwrap();
        std::fs::write(dir.join("wine.log"), h.timedemo).unwrap();
        if let Some(hz) = self.script.refresh_milli_hz {
            // As `inputs.json` has them (A12): the main display first, one without a rate.
            let inputs = serde_json::json!({"schema": 1, "inputs": {"host": {"displays": [
                {"id": 1, "width": 1728, "height": 1117, "refresh_milli_hz": hz, "builtin": true},
                {"id": 2, "width": 1920, "height": 1080, "refresh_milli_hz": 0, "builtin": false},
            ]}}});
            std::fs::write(dir.join("inputs.json"), inputs.to_string()).unwrap();
        }
        let results_file = self
            .games
            .lock()
            .unwrap()
            .get(&game.to_string())
            .and_then(|t| t.benchmark.as_ref()?.reader.as_ref()?.file.clone());
        if let (Some(text), Some(file)) = (self.script.results_file, results_file) {
            let f = self.game_dir(game).join(file);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        Ok(Launched {
            session: format!("01JC00000000000000000000{n:02}"),
            log_dir: dir,
            outcome: OutcomeRecord {
                schema: OutcomeRecord::SCHEMA,
                session: wtm_model::SessionId::new("01JC0000000000000000000001").unwrap(),
                game: Some(game.clone()),
                prefix: wtm_model::PrefixId::new("g-x-67e29fb3").unwrap(),
                renderer: Some(RendererId::new("winevulkan").unwrap()),
                plan_inputs_hash: wtm_model::Digest([3; 32]),
                outcome: self
                    .script
                    .outcomes
                    .get(&n)
                    .cloned()
                    .unwrap_or(Outcome::StoppedByUser),
                focus: self.script.focus,
                game_mode: wtm_model::GameModeState::On,
                elapsed_ms: Millis(30_000),
                spawn_ms: Millis(500),
                leaks: 0,
                attempt: None,
                metrics: self
                    .script
                    .metrics_at
                    .get(&n)
                    .unwrap_or(&self.script.metrics)
                    .clone(),
            },
        })
    }

    async fn stop(&self, _game: &GameId) {
        *self.stops.lock().unwrap() += 1;
        self.release.notify_one();
    }
}

struct Unlocked(bool);

impl wtm_diag::probe::Probe for Unlocked {
    fn macos(&self) -> Result<wtm_diag::probe::MacInfo, String> {
        Err("n/a".into())
    }
    fn rosetta(&self) -> wtm_diag::rosetta::Verdict {
        wtm_diag::rosetta::Verdict {
            state: wtm_diag::rosetta::State::Installed,
            detail: String::new(),
        }
    }
    fn fs_type(&self, _: &Path) -> Result<String, String> {
        Ok("apfs".into())
    }
    fn free_bytes(&self, _: &Path) -> Result<u64, String> {
        Ok(u64::MAX)
    }
    fn screen_locked(&self) -> Result<bool, String> {
        Ok(!self.0)
    }
    fn displays(&self) -> Result<Vec<wtm_diag::probe::DisplayInfo>, String> {
        Ok(Vec::new())
    }
    fn images(&self) -> Result<Vec<(u32, String)>, String> {
        Ok(Vec::new())
    }
    fn cwds(&self) -> Result<Vec<(u32, String)>, String> {
        Ok(Vec::new())
    }
    fn processes(&self) -> Result<std::collections::BTreeMap<u32, String>, String> {
        Ok(Default::default())
    }
    fn process_groups(&self) -> Result<std::collections::BTreeMap<u32, i32>, String> {
        Ok(Default::default())
    }
    fn floods(&self, _: std::time::Duration) -> Result<Vec<wtm_diag::flood::Flood>, String> {
        Ok(Vec::new())
    }
}

struct World {
    tmp: tempfile::TempDir,
    s: Services,
    fake: Arc<FakeBench>,
}

fn world(script: Script) -> World {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = Services::for_tests(Seams::new());
    s.root = DataRoot::custom(tmp.path().join("data"));
    let fake = Arc::new(FakeBench {
        root: tmp.path().join("fake"),
        script,
        games: Mutex::new(HashMap::new()),
        launched: Mutex::new(Vec::new()),
        caches: Mutex::new(Vec::new()),
        stops: Mutex::new(0),
        release: tokio::sync::Notify::new(),
    });
    World { tmp, s, fake }
}

fn start(w: &World, target: BenchTargetDto, runs: u8) -> JobIdDto {
    bench_run_with(
        &w.s,
        BenchRequest { target, runs },
        &Unlocked(true),
        w.fake.clone(),
    )
    .unwrap()
}

async fn run(w: &World, target: BenchTargetDto, runs: u8) -> Result<JobDone, CoreError> {
    let job = start(w, target, runs);
    w.s.jobs.wait(job.job).await
}

fn report(done: JobDone) -> BenchReport {
    match done.result {
        JobResult::Bench(r) => r,
        other => panic!("{other:?}"),
    }
}

fn suite() -> BenchTargetDto {
    BenchTargetDto::Suite("no-account".into())
}

fn suite_games() -> Vec<&'static TestGame> {
    wtm_catalog::compiled()
        .unwrap()
        .catalog()
        .testgames
        .games
        .iter()
        .filter(|g| g.suites.iter().any(|s| s == "no-account") && g.benchmark.is_some())
        .collect()
}

fn record_of(c: &BenchCase) -> CaseRecord {
    serde_json::from_str(&std::fs::read_to_string(c.results.as_ref().unwrap()).unwrap()).unwrap()
}

fn latest_summary(w: &World) -> Summary {
    let p = wb::latest_summary(&store_paths(&w.s).diag_bench()).unwrap();
    Summary::parse(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[tokio::test]
async fn bench_refuses_a_locked_screen_and_bad_requests_before_a_job() {
    let w = world(Script::new(Hud::steady("16.67", 600)));
    let req = |target: BenchTargetDto, runs: u8| BenchRequest { target, runs };
    let e = bench_run_with(&w.s, req(suite(), 3), &Unlocked(false), w.fake.clone()).unwrap_err();
    assert_eq!(
        e.kind,
        wtm_model::ErrorKind::NeedsUserAction,
        "exit 4: {e:?}"
    );
    assert!(e.message.contains("locked"), "{}", e.message);
    for bad in [
        req(BenchTargetDto::Suite("nope".into()), 3),
        req(suite(), 0),
    ] {
        let e = bench_run_with(&w.s, bad.clone(), &Unlocked(true), w.fake.clone()).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput, "{e:?}");
        // The product command refuses them as such too, before it looks at the launch path.
        let e = bench_run(&w.s, bad).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput, "{e:?}");
    }
    assert!(w.s.jobs.snapshot().is_empty(), "no job was started");
    assert!(w.fake.launched.lock().unwrap().is_empty());
    // Without the launch path the product command names it (exit 3).
    let e = bench_run(&w.s, req(suite(), 3)).await.unwrap_err();
    assert!(crate::is_not_implemented(&e));
    assert!(e.message.contains("launch path"), "{}", e.message);
    assert_eq!(e.detail.as_deref(), Some("not-implemented; owner WP-4.4"));
}

#[tokio::test]
async fn bench_suite_runs_setup_then_cold_then_warm_up_then_warm_and_writes_its_records() {
    let w = world(Script::new(Hud::steady("8.33", 600)));
    let r = report(run(&w, suite(), 3).await.unwrap());
    assert_eq!(r.target, "suite:no-account");
    assert_eq!(r.focus, FocusState::Frontmost);
    let games = suite_games();
    assert!(
        // vkQuake, Godot on Vulkan and Xonotic (wtm-diag's testgames test pins the list).
        games.len() >= 3,
        "the suite: {:?}",
        games.iter().map(|g| &g.id).collect::<Vec<_>>()
    );
    assert_eq!(
        r.cases.len(),
        2 * games.len(),
        "a cold and a warm row per game"
    );
    // Per game: its setup runs, 3 cold, 1 warm-up, 3 warm.
    let setups: usize = games
        .iter()
        .map(|g| g.benchmark.as_ref().unwrap().setup.len())
        .sum();
    let launched = w.fake.launched.lock().unwrap().clone();
    assert_eq!(launched.len(), 7 * games.len() + setups);
    // Godot's setup is its own exe's argv: the launch gets the arguments after the exe.
    let godot = games
        .iter()
        .find(|g| !g.benchmark.as_ref().unwrap().setup.is_empty())
        .expect("a game with a setup step");
    let setup = &godot.benchmark.as_ref().unwrap().setup[0];
    assert!(
        launched.iter().any(|(_, a)| a.as_slice() == &setup[1..]),
        "{launched:?}"
    );
    for c in &r.cases {
        assert_eq!(c.fps_median, 120, "{c:?}");
        assert_eq!(c.fps_p1_low, 120);
        assert_eq!(c.stutter_per_min_milli, Some(0));
        assert_eq!(c.frames, Some(1800), "3 valid runs of 600 frames: {c:?}");
        assert_eq!(c.renderer.as_ref().map(|r| r.as_str()), Some("winevulkan"));
        let rec = record_of(c);
        assert_eq!(rec.runs.len(), 7, "the setup runs are not recorded");
        assert_eq!(rec.runs.iter().filter(|r| r.warm_up).count(), 1);
        assert!(rec.runs.iter().all(|r| r.invalid.is_none()), "{rec:?}");
        assert_eq!(rec.skipped, None);
    }
    // vkQuake's reader read its timedemo line from wine.log, which also ends its window.
    let vk = r
        .cases
        .iter()
        .find(|c| c.id == "vkquake-librequake")
        .unwrap();
    let rec = record_of(vk);
    assert_eq!(rec.runs[0].results[0].fps_milli, 174_600);
    assert_eq!(rec.runs[0].window_until_frame, Some(1100));
    assert_eq!(rec.runs[0].window_from.as_deref(), Some("first-frame+1s"));
    // The summary is the newest, and comparing it with itself passes.
    let bench = store_paths(&w.s).diag_bench();
    let latest = wb::latest_summary(&bench).unwrap();
    let cmp = bench_compare(&w.s, latest.display().to_string())
        .await
        .unwrap();
    assert_eq!(cmp.regressions(), 0);
    assert_eq!(cmp.cases.len(), r.cases.len());
}

#[tokio::test]
async fn bench_skips_a_case_whose_plan_picks_another_api_and_t6_fails_it() {
    let mut script = Script::new(Hud::steady("8.33", 600));
    script.plan_api.insert("xonotic", GfxApi::D3d9);
    let w = world(script);
    let r = report(run(&w, suite(), 1).await.unwrap());
    let xon: Vec<&BenchCase> = r.cases.iter().filter(|c| c.id == "xonotic").collect();
    assert_eq!(xon.len(), 2, "a cold and a warm row");
    for c in &xon {
        assert_eq!((c.fps_median, c.frames), (0, Some(0)), "{c:?}");
        let rec = record_of(c);
        assert!(rec.runs.is_empty(), "nothing ran: {rec:?}");
        let why = rec.skipped.unwrap();
        assert!(
            why.contains("chose d3d9") && why.contains("opengl"),
            "{why}"
        );
    }
    let xon_hex: String = "xonotic".bytes().map(|b| format!("{b:02x}")).collect();
    assert!(
        !w.fake
            .launched
            .lock()
            .unwrap()
            .iter()
            .any(|(g, _)| g.ends_with(&xon_hex)),
        "Xonotic never launched"
    );
    let s = latest_summary(&w);
    let row = s
        .cases
        .iter()
        .find(|c| c.id == "xonotic" && c.cache == Cache::Warm)
        .unwrap();
    assert!(row.invalid.as_deref().unwrap().contains("not run"));
    // Against a baseline where Xonotic ran, its warm row fails T6.
    let mut base = s.clone();
    for c in &mut base.cases {
        c.invalid = None;
        c.fps_median = 100;
    }
    let p = w.tmp.path().join("base.json");
    std::fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
    let cmp = bench_compare(&w.s, p.display().to_string()).await.unwrap();
    assert!(
        cmp.cases
            .iter()
            .any(|c| c.id == "xonotic" && c.cache == BenchCache::Warm && c.regressed)
    );
}

#[tokio::test]
async fn bench_empties_the_caches_before_every_cold_run_and_keeps_them_for_warm_runs() {
    let w = world(Script::new(Hud::steady("16.67", 300)));
    let g = GameId::local("abc123").unwrap();
    // Caches from an earlier bench of the same game, in its directory and in its prefix.
    w.fake.plant(&g);
    let r = report(run(&w, BenchTargetDto::Game(g.clone()), 2).await.unwrap());
    // cold, cold, warm-up, warm, warm: the first cold run already finds both caches gone.
    assert_eq!(
        *w.fake.caches.lock().unwrap(),
        vec![
            (false, false),
            (false, false),
            (true, true),
            (true, true),
            (true, true)
        ]
    );
    let rec = record_of(&r.cases[0]);
    for run in &rec.runs {
        let n = if run.cache == Cache::Cold { 2 } else { 0 };
        assert_eq!(run.emptied.len(), n, "{run:?}");
    }
    // The cold runs emptied something, so the cold row does not say that nothing was. (Its
    // sessions recorded no display, which is all its note is about.)
    assert_eq!(
        latest_summary(&w).cases[0].note.as_deref(),
        Some(wb::CAP_UNKNOWN_NOTE)
    );
}

#[tokio::test]
async fn bench_leaves_out_runs_that_crashed_or_measured_too_few_frames() {
    // 300 frames are under the suite's min_frames (600): no row of the suite is valid.
    let w = world(Script::new(Hud::steady("8.33", 300)));
    let r = report(run(&w, suite(), 1).await.unwrap());
    for c in &r.cases {
        assert_eq!((c.fps_median, c.frames), (0, Some(0)), "{c:?}");
    }
    for row in &latest_summary(&w).cases {
        let why = row.invalid.as_deref().unwrap();
        assert!(
            why.contains("300 frames measured, under the case's min_frames 600"),
            "{why}"
        );
    }
    // A crash: that run is left out and the row says so.
    let mut script = Script::new(Hud::steady("16.67", 300));
    script.outcomes.insert(
        2,
        Outcome::Crash {
            code: 139,
            signature: None,
        },
    );
    let w = world(script);
    let g = GameId::local("abc123").unwrap();
    let r = report(run(&w, BenchTargetDto::Game(g), 2).await.unwrap());
    let rec = record_of(&r.cases[0]);
    assert!(rec.runs[1].invalid.as_deref().unwrap().contains("`crash`"));
    let s = latest_summary(&w);
    assert_eq!(s.cases[0].runs, 1, "one valid cold run");
    assert!(
        s.cases[0]
            .note
            .as_deref()
            .unwrap()
            .contains("1 of 2 runs left out")
    );
    assert_eq!(s.cases[1].runs, 2);
}

#[tokio::test]
async fn bench_measures_from_game_mode_and_ends_a_timedemo_at_its_own_count() {
    // A timedemo of 1100 frames at 5 ms, then 2000 idle console frames at 20 ms; Game Mode came
    // on 2 s after the first window.
    let mut script = Script::new(Hud {
        interval: "5.00",
        frames: 1100,
        tail: 2000,
        tail_interval: "20.00",
        timedemo: "1100 frames 5.5 seconds 200.0 fps\n",
    });
    script.metrics.first_window_ms = Some(Millis(1500));
    script.metrics.game_mode_on_ms = Some(Millis(3500));
    let w = world(script);
    let r = report(run(&w, suite(), 1).await.unwrap());
    let warm = |id: &str| {
        r.cases
            .iter()
            .find(|c| c.id == id && c.cache == BenchCache::Warm)
            .unwrap()
            .clone()
    };
    let vk = warm("vkquake-librequake");
    assert_eq!(vk.fps_median, 200, "only the timedemo's frames: {vk:?}");
    // From HUD time 3 s (Game Mode + 1 s): frames 401..1099.
    assert_eq!(vk.frames, Some(699));
    let rec = record_of(&vk);
    assert_eq!(rec.runs[2].window_from.as_deref(), Some("game-mode+1s"));
    assert_eq!(rec.runs[2].window_until_frame, Some(1100));
    // Godot exits after its scene (no end from its results): its whole log is measured.
    let godot = warm("godot-benchmarks-vulkan");
    assert_eq!(godot.fps_median, 50, "{godot:?}");
    // A timedemo game that printed no result has no window end: left out, never measured open.
    let mut script = Script::new(Hud::steady("5.00", 1100));
    script.hud.timedemo = "nothing here\n";
    let w = world(script);
    report(run(&w, suite(), 1).await.unwrap());
    let s = latest_summary(&w);
    let row = s
        .cases
        .iter()
        .find(|c| c.id == "vkquake-librequake")
        .unwrap();
    assert!(
        row.invalid.as_deref().unwrap().contains("no end"),
        "{row:?}"
    );
}

#[tokio::test]
async fn bench_leaves_out_a_run_whose_game_mode_came_on_in_mid_benchmark() {
    // A 240 s benchmark at 20 ms a frame. In one warm run Game Mode came on in mid-benchmark, as
    // in a Xonotic session of 2026-11-11: the first window 3304 ms and Game Mode 192060 ms after
    // Play, so 188756 ms into the run. The other runs never had Game Mode. A window from that
    // edge would hold the benchmark's last 2562 frames, beside two whole runs of 12000.
    let mut script = Script::new(Hud::steady("20.00", 12_000));
    let late = OutcomeMetrics {
        first_window_ms: Some(Millis(3304)),
        game_mode_on_ms: Some(Millis(192_060)),
        ..OutcomeMetrics::default()
    };
    // 3 cold, 1 warm-up, 3 warm: launch 6 is the second warm run.
    script.metrics_at.insert(6, late);
    let w = world(script);
    let g = GameId::local("abc123").unwrap();
    let r = report(run(&w, BenchTargetDto::Game(g), 3).await.unwrap());
    let s = latest_summary(&w);
    let (cold, warm) = (&s.cases[0], &s.cases[1]);
    assert_eq!((cold.runs, cold.invalid.as_deref()), (3, None));
    assert_eq!(warm.runs, 2, "the late run does not count: {warm:?}");
    assert_eq!(warm.invalid, None);
    assert_eq!(warm.frames, Some(24_000), "two whole benchmarks");
    let note = warm.note.as_deref().unwrap_or_default();
    assert!(
        note.contains("1 of 3 runs left out: Game Mode came on 188756 ms"),
        "{note:?}"
    );
    // The run's record: measured as the others are, from its first frame, with its reason.
    let rec = record_of(&r.cases[1]);
    let late = &rec.runs[5];
    let why = late.invalid.as_deref().unwrap_or_default();
    assert!(
        why.contains("Game Mode came on 188756 ms into the run") && why.contains("two states"),
        "{why:?}"
    );
    assert_eq!(late.window_from.as_deref(), Some("first-frame+1s"));
    assert_eq!(late.stats.map(|s| s.frames), Some(12_000));
    for (i, run) in rec.runs.iter().enumerate().filter(|(i, _)| *i != 5) {
        assert_eq!(run.invalid, None, "run {i}");
        assert_eq!(
            run.window_from.as_deref(),
            Some("first-frame+1s"),
            "run {i}"
        );
    }
}

#[tokio::test]
async fn bench_notes_runs_whose_game_mode_windows_start_apart() {
    // A benchmark shorter than the 10 s bound on the Game Mode edge, as Godot's suite scene: a
    // 1 s first frame, then 1100 frames at 8.33 ms. Game Mode came on 560 ms after the first
    // window in every run but one warm run, where it came on 3500 ms after it: inside the
    // bound, so that run counts too, measured from the middle of the scene.
    let mut script = Script::new(Hud::steady("8.33", 1100));
    script.metrics.first_window_ms = Some(Millis(3244));
    script.metrics.game_mode_on_ms = Some(Millis(3804));
    let mid = OutcomeMetrics {
        first_window_ms: Some(Millis(3244)),
        game_mode_on_ms: Some(Millis(6744)),
        ..OutcomeMetrics::default()
    };
    // 3 cold, 1 warm-up, 3 warm: launch 6 is the second warm run.
    script.metrics_at.insert(6, mid);
    let w = world(script);
    let g = GameId::local("abc123").unwrap();
    let r = report(run(&w, BenchTargetDto::Game(g), 3).await.unwrap());
    let s = latest_summary(&w);
    let (cold, warm) = (&s.cases[0], &s.cases[1]);
    assert_eq!((warm.runs, warm.invalid.as_deref()), (3, None), "{warm:?}");
    // The row says that its runs do not cover the same part: 1032 + 679 + 1032 frames.
    assert_eq!(warm.frames, Some(2743));
    let note = warm.note.as_deref().unwrap_or_default();
    assert!(
        note.contains(
            "the valid runs' windows start up to 2940 ms apart (1560 to 4500 ms after the \
             first frame)"
        ),
        "{note:?}"
    );
    // The cold runs all got Game Mode 560 ms in: no such note.
    assert_eq!(cold.runs, 3);
    assert!(
        !cold.note.as_deref().unwrap_or_default().contains("apart"),
        "{cold:?}"
    );
    // Every run records where its window started.
    let rec = record_of(&r.cases[1]);
    for (i, run) in rec.runs.iter().enumerate() {
        let (from_ms, frames) = if i == 5 { (4500, 679) } else { (1560, 1032) };
        assert_eq!(run.window_from.as_deref(), Some("game-mode+1s"), "run {i}");
        assert_eq!(run.window_from_ms, Some(from_ms), "run {i}");
        assert_eq!(run.stats.map(|s| s.frames), Some(frames), "run {i}");
        assert_eq!(run.invalid, None, "run {i}");
    }
}

#[tokio::test]
async fn bench_cancel_stops_the_running_game() {
    let mut script = Script::new(Hud::steady("16.67", 300));
    script.hang = true;
    let w = world(script);
    let job = start(
        &w,
        BenchTargetDto::Game(GameId::local("abc123").unwrap()),
        1,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while w.fake.launched.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    w.s.jobs.cancel(job.job).unwrap();
    let done = tokio::time::timeout(Duration::from_secs(10), w.s.jobs.wait(job.job))
        .await
        .unwrap();
    assert!(done.is_err(), "{done:?}");
    assert_eq!(
        w.s.jobs.state(job.job),
        Some(wtm_model::JobState::Cancelled)
    );
    assert!(*w.fake.stops.lock().unwrap() >= 1, "the game was stopped");
    assert_eq!(
        w.fake.launched.lock().unwrap().len(),
        1,
        "nothing launched after the cancel"
    );
}

#[tokio::test]
async fn bench_records_a_run_that_was_not_frontmost_and_compare_flags_a_drop() {
    let mut script = Script::new(Hud::steady("16.67", 300));
    script.focus = FocusState::UserActiveElsewhere;
    let w = world(script);
    let g = GameId::local("abc123").unwrap();
    let r = report(run(&w, BenchTargetDto::Game(g.clone()), 1).await.unwrap());
    assert_eq!(r.focus, FocusState::UserActiveElsewhere);
    assert_eq!(r.cases.len(), 2);
    assert_eq!(r.cases[1].fps_median, 60);
    assert_eq!(
        w.fake.launched.lock().unwrap().len(),
        3,
        "1 cold, 1 warm-up, 1 warm"
    );
    // A baseline 10 % faster than this run: the warm row regressed, the cold one never gates.
    let p = w.tmp.path().join("base.json");
    let row = |cache: Cache| SummaryRow {
        id: g.to_string(),
        cache,
        renderer: None,
        fps_median: 66,
        fps_p1_low: 60,
        own_fps_milli: None,
        fps_capped_at_hz: None,
        stutter_per_min_milli: Some(0),
        frames: Some(300),
        runs: 1,
        invalid: None,
        note: None,
    };
    let mut base = Summary {
        schema: wb::SCHEMA,
        target: g.to_string(),
        at: "2026-11-09T00:00:00.000Z".into(),
        macos_build: "25G83".into(),
        focus: "frontmost".into(),
        cases: vec![row(Cache::Cold), row(Cache::Warm)],
    };
    std::fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
    let cmp = bench_compare(&w.s, p.display().to_string()).await.unwrap();
    assert_eq!(cmp.regressions(), 1, "{cmp:?}");
    assert!(
        cmp.cases
            .iter()
            .any(|c| c.cache == BenchCache::Warm && c.regressed)
    );
    // A suite baseline is compared with the suite's own newest run, never with this game's.
    base.target = "suite:no-account".into();
    std::fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
    let e = bench_compare(&w.s, p.display().to_string())
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
    assert!(e.message.contains("suite:no-account"), "{}", e.message);
    // A missing baseline and a root without results are not found.
    let e = bench_compare(&w.s, "/nowhere/base.json".into())
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
    let empty = world(Script::new(Hud::steady("16.67", 1)));
    let e = bench_compare(&empty.s, p.display().to_string())
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
    assert!(e.message.contains("bench run"), "{}", e.message);
}

#[tokio::test]
async fn bench_carries_the_games_own_fps_and_t6_sees_it_fall_behind_a_capped_hud() {
    // Every game presents at the panel's 120 Hz (8.33 ms), whatever it renders: vkQuake's
    // timedemo says 174.6 fps, DarkPlaces' four passes say 216.8 to 226.8, Godot gives no rate.
    let mut script = Script::new(Hud::steady("8.33", 600));
    script.refresh_milli_hz = Some(120_000);
    script.results_file = Some(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../wtm-diag/tests/fixtures/bench/darkplaces-benchmark.log"
    )));
    let w = world(script);
    let r = report(run(&w, suite(), 1).await.unwrap());
    let warm = |id: &str| {
        r.cases
            .iter()
            .find(|c| c.id == id && c.cache == BenchCache::Warm)
            .unwrap()
            .clone()
    };
    assert!(r.cases.iter().all(|c| c.fps_median == 120), "{r:?}");
    let (vk, xon, godot) = (
        warm("vkquake-librequake"),
        warm("xonotic"),
        warm("godot-benchmarks-vulkan"),
    );
    // The games' own figures, above the refresh: not capped.
    assert_eq!(
        (vk.own_fps_milli, vk.fps_capped_at_hz),
        (Some(174_600), None)
    );
    assert_eq!(
        (xon.own_fps_milli, xon.fps_capped_at_hz),
        (Some(225_694), None),
        "the lower median of the four passes"
    );
    // Godot's JSON has no rate: HUD-only, at the display's refresh, and the row says so.
    assert_eq!(
        (godot.own_fps_milli, godot.fps_capped_at_hz),
        (None, Some(120))
    );
    let s = latest_summary(&w);
    let row = |id: &str| {
        s.cases
            .iter()
            .find(|c| c.id == id && c.cache == Cache::Warm)
            .unwrap()
    };
    let note = row("godot-benchmarks-vulkan").note.as_deref().unwrap();
    assert!(
        note.contains("FPS capped: the HUD's median (120) is the display's refresh (120 Hz)"),
        "{note}"
    );
    assert_eq!(row("xonotic").note, None);
    assert_eq!(row("xonotic").own_fps_milli, Some(225_694));
    // Each run recorded the displays its plan saw (the one without a rate is left out), and
    // DarkPlaces' log was read and copied.
    let rec = record_of(&xon);
    assert!(
        rec.runs
            .iter()
            .all(|r| r.display_refresh_milli_hz == vec![120_000]),
        "{rec:?}"
    );
    assert_eq!(rec.runs[0].results.len(), 4);
    assert!(rec.runs[0].results_file.is_some());
    // Against itself: no regression; the capped row is named, the others carry both figures.
    let bench = store_paths(&w.s).diag_bench();
    let latest = wb::latest_summary(&bench).unwrap();
    let cmp = bench_compare(&w.s, latest.display().to_string())
        .await
        .unwrap();
    assert_eq!(cmp.regressions(), 0, "{cmp:?}");
    let delta = |cmp: &BenchComparison, id: &str| {
        cmp.cases
            .iter()
            .find(|c| c.id == id && c.cache == BenchCache::Warm)
            .unwrap()
            .clone()
    };
    let d = delta(&cmp, "godot-benchmarks-vulkan");
    assert_eq!(
        (d.fps_capped_at_hz, d.baseline_fps_capped_at_hz),
        (Some(120), Some(120))
    );
    let d = delta(&cmp, "xonotic");
    assert_eq!(
        (
            d.own_fps_milli,
            d.baseline_own_fps_milli,
            d.fps_capped_at_hz,
            d.baseline_fps_capped_at_hz
        ),
        (Some(225_694), Some(225_694), None, None)
    );
    // A baseline in which Xonotic rendered 10 % faster by its own count, with the same HUD
    // median (both at the refresh): its warm row regressed, and only that one.
    let mut base = s.clone();
    for c in base.cases.iter_mut().filter(|c| c.id == "xonotic") {
        c.own_fps_milli = Some(250_771);
    }
    let p = w.tmp.path().join("base.json");
    std::fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
    let cmp = bench_compare(&w.s, p.display().to_string()).await.unwrap();
    assert_eq!(cmp.regressions(), 1, "{cmp:?}");
    let d = delta(&cmp, "xonotic");
    assert!(d.regressed, "{d:?}");
    assert_eq!((d.fps_median, d.baseline_fps_median), (120, 120));
    assert_eq!(d.baseline_own_fps_milli, Some(250_771));
    // A baseline written before the two fields: the run passes on the HUD's median alone,
    // and each case carries its own cap and none of the baseline's.
    let mut base = s.clone();
    for c in &mut base.cases {
        c.own_fps_milli = None;
        c.fps_capped_at_hz = None;
    }
    std::fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
    let cmp = bench_compare(&w.s, p.display().to_string()).await.unwrap();
    assert_eq!(cmp.regressions(), 0, "{cmp:?}");
    let d = delta(&cmp, "godot-benchmarks-vulkan");
    assert_eq!(
        (d.fps_capped_at_hz, d.baseline_fps_capped_at_hz),
        (Some(120), None)
    );
    let d = delta(&cmp, "xonotic");
    assert_eq!(
        (d.own_fps_milli, d.baseline_own_fps_milli),
        (Some(225_694), None)
    );
    // A session without recorded inputs (no display known): nothing is marked capped, and
    // every row says that its cap could not be judged.
    let w = world(Script::new(Hud::steady("8.33", 600)));
    let r = report(run(&w, suite(), 1).await.unwrap());
    assert!(
        r.cases.iter().all(|c| c.fps_capped_at_hz.is_none()),
        "{r:?}"
    );
    for row in &latest_summary(&w).cases {
        let note = row.note.as_deref().unwrap_or_default();
        assert!(note.ends_with(wb::CAP_UNKNOWN_NOTE), "{row:?}");
    }
    // And Xonotic without its log has no own FPS, where vkQuake's console still gives one.
    assert!(
        r.cases
            .iter()
            .all(|c| c.own_fps_milli.is_some() == (c.id == "vkquake-librequake")),
        "{r:?}"
    );
}
