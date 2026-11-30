//! The controller services over fake Wine (T1): the supervisor wired as `launch_driver` and
//! `prefix_processes` on a fake Sikarugir prefix (the same world as `sessions::tests`), and a
//! fake-wine script that prints a recorded `inputtest` run, so the test start, the concurrency
//! check, the marker, the tail that streams `InputEvent`s and the list's Wine view run for real
//! without a pad. The planner's half (the knobs in every plan, `ControllerSteps` over the
//! product's steps) runs on the library service's own inputs.

use super::inputtest::fixtures::{NO_PAD_RUN, PAD_RUN};
use super::*;
use crate::api::{AddLocalGame, InputEvent};
use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use std::sync::Mutex;
use wtm_model::{
    Deadlines, EnvSet, ErrorKind, Hive, InstalledPrefix, InstalledRuntime, LaunchOptions,
    LaunchPlan, Millis, PrefixProcesses as _, RegData, SyncMode,
};
use wtm_supervisor::os::{Os as _, SystemOs};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig, Timings};
use wtm_testkit::contract::harnesses::plan_for;
use wtm_testkit::fixtures;
use wtm_testkit::script::Script;

struct World {
    dir: tempfile::TempDir,
    s: Services,
    rt: InstalledRuntime,
    prefix: InstalledPrefix,
}

/// Ends every process this world started (their argv names its temp root).
impl Drop for World {
    fn drop(&mut self) {
        let root = self.dir.path().display().to_string();
        for p in SystemOs.processes().unwrap_or_default() {
            if !p.zombie && p.args.contains(&root) {
                SystemOs.signal(p.pid, wtm_supervisor::os::Sig::Kill);
            }
        }
    }
}

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let rt = fixtures::sikarugir(&root.join("data"));
    let bins = fixtures::FakeWineBins::locate().unwrap();
    fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
    let prefix =
        fixtures::scratch_prefix(&root.join("prefixes"), "core", &rt, SyncMode::Msync).unwrap();
    std::fs::create_dir_all(prefix.pfx.as_path()).unwrap();
    let data = DataRoot::custom(root.join("data"));
    let cfg = SupervisorConfig::new(
        fixtures::test_session(&root),
        &data.data,
        &data.logs,
        wtm_catalog::compiled()
            .unwrap()
            .catalog()
            .signatures
            .clone(),
    )
    .with_lock(DevLockPolicy::At(root.join("wine.lock")))
    .with_timings(Timings {
        quiet_after_exit: Duration::from_millis(300),
        quiet_poll: Duration::from_millis(100),
        drain_grace: Duration::from_millis(500),
        quiet_wait: Duration::from_secs(2),
        ..Timings::default()
    });
    let sup = Supervisor::with_displays(
        cfg,
        std::sync::Arc::new(wtm_supervisor::os::SystemOs),
        wtm_supervisor::displays::SetDisplays::fixed(),
    );
    sup.attach(&prefix, &rt).await.unwrap();
    let seams = Seams::new()
        .with_launch_driver(Arc::new(sup.clone()))
        .with_prefix_processes(Arc::new(sup));
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: data,
        seams,
    };
    World { dir, s, rt, prefix }
}

/// Steps whose plan runs a fake-wine script in the world's prefix; `start` records the ops the
/// controller steps added, then starts the plan with none left (the product's step 3 reconciles
/// them first).
struct ScriptSteps<'a> {
    w: &'a World,
    script: Script,
    seen_ops: Mutex<Vec<PrefixOp>>,
    /// When set, the shim step says it was reached (`entered`) and waits for this gate: a test
    /// that is still being composed.
    gate: Option<Arc<tokio::sync::Notify>>,
    entered: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl LaunchSteps for ScriptSteps<'_> {
    type Shim = ();
    type Plan = ComposedPlan;

    async fn ensure_shim(&self, _req: &LaunchRequest) -> Result<(), CoreError> {
        if let Some(gate) = &self.gate {
            self.entered.notify_one();
            gate.notified().await;
        }
        Ok(())
    }

    async fn plan(&self, _req: &LaunchRequest, _shim: &()) -> Result<ComposedPlan, CoreError> {
        let mut p = plan_for(
            &self.w.prefix.meta.id,
            EnvSet::new(),
            self.w.rt.spec.artifact.clone(),
            self.script.program(),
        );
        p.game = None;
        p.deadlines = Deadlines {
            first_window: Millis(30_000),
            exit_grace: Millis(1000),
            ..Deadlines::default()
        };
        Ok(ComposedPlan {
            plan: p,
            shim: None,
            inputs: None,
        })
    }

    async fn start(&self, req: &LaunchRequest, c: &ComposedPlan) -> Result<SessionId, CoreError> {
        *self.seen_ops.lock().unwrap() = c.plan.prefix_ops.clone();
        let plan = LaunchPlan {
            prefix_ops: Vec::new(),
            ..c.plan.clone()
        };
        crate::services::sessions::start_planned(&self.w.s, req, &plan).await
    }
}

fn script_steps(w: &World, script: Script) -> ScriptSteps<'_> {
    ScriptSteps {
        w,
        script,
        seen_ops: Mutex::new(Vec::new()),
        gate: None,
        entered: Arc::new(tokio::sync::Notify::new()),
    }
}

fn req() -> LaunchRequest {
    LaunchRequest {
        target: PlanTarget::Exe("/x/testapps/bin/inputtest.exe".into()),
        prefix: None,
        renderer: None,
        diagnostics: false,
        args: test_args(5),
        timeout_s: None,
    }
}

/// A script that prints a recorded run line by line.
fn printing(run: &str) -> Script {
    run.lines()
        .fold(Script::new(), |s, l| s.print(l.trim_end_matches('\r')))
}

type Events = Arc<Mutex<Vec<InputEvent>>>;

fn sink() -> (Events, Arc<dyn InputSink>) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let e2 = events.clone();
    (
        events,
        Arc::new(move |e: InputEvent| e2.lock().unwrap().push(e)),
    )
}

/// A sink whose receiver resolves (closed) once the core drops it: what `controllers test` in the
/// CLI waits for before it prints the events.
fn sink_with_done() -> (
    Events,
    Arc<dyn InputSink>,
    tokio::sync::oneshot::Receiver<()>,
) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let e2 = events.clone();
    let (done, dropped) = tokio::sync::oneshot::channel::<()>();
    (
        events,
        Arc::new(move |e: InputEvent| {
            let _held_until_the_sink_drops = &done;
            e2.lock().unwrap().push(e);
        }),
        dropped,
    )
}

/// One pad of each kind macOS can list: a DualSense with HID ids, a pad only the framework lists.
fn mac_pads_fixture() -> Vec<MacPad> {
    let pad = |name: &str, ids: Option<(u16, u16)>| MacPad {
        name: name.into(),
        vendor_id: ids.map(|i| i.0),
        product_id: ids.map(|i| i.1),
        category: None,
        battery_percent: None,
        charging: None,
        transport: Some("Bluetooth".into()),
        location_id: None,
        player_index: None,
        in_framework: true,
        in_registry: ids.is_some(),
    };
    vec![
        pad("DualSense Wireless Controller", Some((0x054c, 0x0ce6))),
        pad("MFi Pad", None),
    ]
}

fn winebus(ops: &[PrefixOp]) -> Vec<PrefixOp> {
    ops.iter()
        .filter(|op| is_winebus_device_op(op))
        .cloned()
        .collect()
}

fn others(ops: &[PrefixOp]) -> Vec<PrefixOp> {
    ops.iter()
        .filter(|op| !is_winebus_device_op(op))
        .cloned()
        .collect()
}

#[tokio::test]
async fn controllers_need_the_supervisor_wired_and_write_nothing_without_it() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Services::for_tests(Seams::new());
    s.root = DataRoot::custom(d.path().join("data"));
    let (_, sk) = sink();
    let e = controllers_test(&s, sk).await.unwrap_err();
    assert!(crate::is_not_implemented(&e), "{e:?}");
    assert!(
        e.detail.as_deref().unwrap_or("").contains("WP-1.5"),
        "{e:?}"
    );
    // The list needs no Wine: macOS's pads only, none seen by Wine before a test, no knob.
    let pads = controllers_list(&s).await.unwrap();
    assert!(
        pads.iter()
            .all(|p| p.seen_by_macos && !p.seen_by_wine && !p.duplicate && p.raw_hid.is_none()),
        "{pads:?}"
    );
    // A pad nobody lists is `not_found` (cli.md "controllers raw-hid").
    let e = controllers_set_raw_hid(&s, "ffff:fffe".into(), Some(true))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    // The live-path seams answer without a settings file.
    assert!(winebus_ops(&d.path().join("data")).unwrap().is_empty());
    // Nothing was claimed either: the supervisor check comes first.
    assert!(steam_config_edit().is_some());
    assert!(!d.path().join("data").exists(), "nothing was written");
}

#[test]
fn controllers_set_raw_hid_sets_a_listed_pads_model_and_refuses_the_rest() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let mac = mac_pads_fixture();
    // Nothing listed: `not_found`, and nothing is created.
    let e = set_raw_hid_in(&data, &[], "054c:0ce6", Some(true)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert!(!data.exists());

    let list = set_raw_hid_in(&data, &mac, "054c:0ce6", Some(true)).unwrap();
    let ds = list.iter().find(|p| p.id == "054c:0ce6").unwrap();
    assert_eq!(ds.raw_hid, Some(true), "{list:?}");
    assert_eq!(ds.raw_hid_key(), "on");
    let path = knobs::settings_path(&data);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"054c:0ce6\": true"), "{text}");
    // The plans carry it from now on.
    let ops = winebus_ops(&data).unwrap();
    assert_eq!(ops.len(), 1, "{ops:?}");

    // The same value again writes nothing.
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    set_raw_hid_in(&data, &mac, "054c:0ce6", Some(true)).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );

    // Off, then Wine's choice again.
    let list = set_raw_hid_in(&data, &mac, "054c:0ce6", Some(false)).unwrap();
    assert_eq!(list[0].raw_hid_key(), "off");
    let list = set_raw_hid_in(&data, &mac, "054c:0ce6", None).unwrap();
    assert_eq!(list[0].raw_hid, None);
    assert!(winebus_ops(&data).unwrap().is_empty());

    // A pad without HID ids has no model; a pad nobody lists is unknown. Neither writes.
    let text = std::fs::read_to_string(&path).unwrap();
    let e = set_raw_hid_in(&data, &mac, "gc:mfi-pad", Some(true)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput, "{e:?}");
    let e = set_raw_hid_in(&data, &mac, "045e:0b13", Some(true)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert!(e.message.contains("045e:0b13"), "{e:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

    // A damaged file is never replaced: the list and the setter report it. What plans goes on
    // with no knob (Wine's own choice at the next reconcile) instead of failing every launch,
    // the Steam prefix's AppDefaults floor and the launch option with it.
    std::fs::write(&path, b"{ nope").unwrap();
    let e = set_raw_hid_in(&data, &mac, "054c:0ce6", Some(true)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert_eq!(list_in(&data, &mac).unwrap_err().kind, ErrorKind::Integrity);
    assert!(winebus_ops(&data).unwrap().is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), b"{ nope");
    // So does a newer build's file, which is `unsupported`, not damaged.
    std::fs::write(
        &path,
        br#"{"schema": 2, "raw_hid": {"054c:0ce6": true}, "new": 1}"#,
    )
    .unwrap();
    let e = set_raw_hid_in(&data, &mac, "054c:0ce6", None).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported, "{e:?}");
    assert!(winebus_ops(&data).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn controllers_test_streams_a_recorded_pad_run_and_the_list_reads_it_back() {
    let w = world().await;
    let mut settings = knobs::load(&w.s.root.data).unwrap();
    settings.set_raw_hid(0x054c, 0x0ce6, Some(true));
    knobs::save(&w.s.root.data, &settings).unwrap();
    let steps = ControllerSteps {
        inner: script_steps(&w, printing(PAD_RUN)),
        ops: knobs::winebus_ops(&knobs::load(&w.s.root.data).unwrap()),
    };
    let (events, sk, sink_dropped) = sink_with_done();
    let id = start_test(&w.s, &steps, &req(), &settings, sk, Duration::from_secs(60))
        .await
        .unwrap();
    // The knob reached the plan's prefix ops, at the control set Wine keeps.
    let ops = steps.inner.seen_ops.lock().unwrap().clone();
    assert_eq!(ops.len(), 1, "{ops:?}");
    let PrefixOp::Registry(r) = &ops[0] else {
        panic!("{ops:?}")
    };
    assert_eq!(r.hive, Hive::System);
    assert_eq!(
        r.key,
        r"System\ControlSet001\Services\winebus\Devices\054c/0ce6"
    );
    assert_eq!(r.data, Some(RegData::Dword(1)));
    // The session is marked with the knobs it ran with.
    let rec = FileJournal::at_data_root(&w.s.root.data)
        .get(&id)
        .unwrap()
        .unwrap();
    let marker = std::fs::read_to_string(rec.dir.as_path().join(MARKER)).unwrap();
    assert!(marker.contains("\"054c:0ce6\": true"), "{marker}");

    let r = tokio::time::timeout(
        Duration::from_secs(60),
        crate::services::sessions::session_wait(&w.s, id.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(r.outcome, wtm_model::Outcome::CleanExit { code: 0 });
    // Every pad event of the run, in order, as the reader makes them from the recording.
    let mut want = Vec::new();
    let mut reader = InputTestReader::new();
    for l in PAD_RUN.lines() {
        if crate::services::sessions::is_program_line(l) {
            want.extend(reader.line(l));
        }
    }
    assert!(!want.is_empty());
    // The tail drops the sink only after its last read, so once it is dropped every event has
    // arrived (the recording's last lines come right before the program exits): what the CLI
    // waits for before it prints them.
    let dropped = tokio::time::timeout(Duration::from_secs(10), sink_dropped)
        .await
        .expect("the tail ends with the session");
    assert!(dropped.is_err(), "the sink is dropped, never sent to");
    assert_eq!(*events.lock().unwrap(), want);

    // The list reads Wine's view back from the marked session, with the knob.
    let (rec, view) = latest_test(&w.s.root.data).unwrap();
    assert_eq!(rec.id, id);
    assert_eq!(&view, reader.view());
    assert!(view.passed && !view.no_pads());
    let pads = list_in(&w.s.root.data, &[]).unwrap();
    let ds = pads
        .iter()
        .find(|p| p.id == "wine:054c:0ce6")
        .unwrap_or_else(|| panic!("{pads:?}"));
    assert!(ds.seen_by_wine && !ds.seen_by_macos, "{ds:?}");
    assert_eq!(ds.raw_hid, Some(true), "{ds:?}");
    let pads = controllers_list(&w.s).await.unwrap();
    assert!(
        pads.iter()
            .any(|p| p.seen_by_wine && p.id.contains("054c:0ce6")),
        "{pads:?}"
    );
    let _ = &w.dir;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn controllers_test_runs_one_at_a_time_and_a_no_pad_run_lists_nothing_from_wine() {
    let w = world().await;
    let settings = knobs::load(&w.s.root.data).unwrap();
    let hanging = ControllerSteps {
        inner: script_steps(&w, printing(NO_PAD_RUN).hang()),
        ops: Vec::new(),
    };
    let (events, sk) = sink();
    let id = start_test(
        &w.s,
        &hanging,
        &req(),
        &settings,
        sk.clone(),
        Duration::from_secs(60),
    )
    .await
    .unwrap();
    // While it runs, a second test is refused.
    let e = start_test(
        &w.s,
        &hanging,
        &req(),
        &settings,
        sk,
        Duration::from_secs(60),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(e.message.contains(id.as_str()), "{e:?}");
    // Wine's view is read while the test runs too: set-up done, no pad.
    let t0 = Instant::now();
    loop {
        let v = latest_test(&w.s.root.data).map(|(_, v)| v);
        if v.as_ref().is_some_and(|v| v.passed) {
            assert!(v.as_ref().is_some_and(WineView::no_pads), "{v:?}");
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "no view: {v:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    crate::services::sessions::session_stop(&w.s, id.clone(), crate::api::StopModeDto::Force)
        .await
        .unwrap();
    let r = crate::services::sessions::session_wait(&w.s, id)
        .await
        .unwrap();
    assert_eq!(r.outcome, wtm_model::Outcome::StoppedByUser);
    assert!(
        events.lock().unwrap().is_empty(),
        "{:?}",
        events.lock().unwrap()
    );
    let pads = controllers_list(&w.s).await.unwrap();
    assert!(
        pads.iter().all(|p| p.seen_by_macos && !p.seen_by_wine),
        "{pads:?}"
    );
    // The test has ended, so the next one may start.
    assert!(running_test(&w.s.root.data).is_none());
    let _ = &w.dir;
}

/// Kickoff WP-4.5 task 3: a controller test is a GUI session like any other, so a running game
/// gives the "Stop X and start Y?" prompt (`sessions::concurrency`) and nothing starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn controllers_test_while_a_game_runs_gives_the_concurrency_prompt() {
    let w = world().await;
    let game = script_steps(&w, Script::new().print("app=game").hang());
    let game_req = LaunchRequest {
        target: PlanTarget::Exe("/x/games/padgame.exe".into()),
        ..req()
    };
    let playing = compose(&game, &game_req).await.unwrap();
    let journal = FileJournal::at_data_root(&w.s.root.data);
    let rows = journal.list().unwrap().len();

    let settings = knobs::load(&w.s.root.data).unwrap();
    let steps = ControllerSteps {
        inner: script_steps(&w, printing(NO_PAD_RUN)),
        ops: Vec::new(),
    };
    let (events, sk) = sink();
    let e = start_test(&w.s, &steps, &req(), &settings, sk, Duration::from_secs(60))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(
        e.message.starts_with("Stop ") && e.message.ends_with(" and start inputtest?"),
        "{e:?}"
    );
    assert!(
        e.detail
            .as_deref()
            .is_some_and(|d| d.contains(&format!("running={playing}"))),
        "{e:?}"
    );
    assert_eq!(journal.list().unwrap().len(), rows, "nothing was started");
    assert!(steps.inner.seen_ops.lock().unwrap().is_empty());
    assert!(running_test(&w.s.root.data).is_none());

    crate::services::sessions::session_stop(&w.s, playing.clone(), crate::api::StopModeDto::Force)
        .await
        .unwrap();
    crate::services::sessions::session_wait(&w.s, playing)
        .await
        .unwrap();
    assert!(events.lock().unwrap().is_empty());
    let _ = &w.dir;
}

/// Kickoff WP-4.5 task 6: a library game's plan carries the knob ops (`launch_attempt` appends
/// `winebus_ops`, M4 contracts C1), a cleared knob leaves them, and `ControllerSteps` over the
/// product's steps never doubles them: the plan carries exactly its own knobs once, and every
/// other op as planned.
#[tokio::test]
async fn a_library_games_plan_carries_the_knobs_and_controller_steps_never_double_them() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(data.clone()),
        seams: Seams::new(),
    };
    let apps = d.path().join("apps");
    std::fs::create_dir_all(&apps).unwrap();
    let pe =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../wtm-pe/tests/fixtures/scanfix/scanfix.exe");
    let game_exe = apps.join("padgame.exe");
    std::fs::copy(&pe, &game_exe).unwrap();
    let test_exe = apps.join("inputtest.exe");
    std::fs::copy(&pe, &test_exe).unwrap();
    let game = crate::services::library::game_add_local(
        &s,
        AddLocalGame {
            exe: game_exe.display().to_string(),
            title: Some("Pad Game".into()),
        },
    )
    .await
    .unwrap()
    .id;

    let mut knobs = knobs::ControllerSettings::default();
    knobs.set_raw_hid(0x054c, 0x0ce6, Some(true));
    knobs.set_raw_hid(0x045e, 0x0b13, Some(false));
    knobs::save(&data, &knobs).unwrap();
    let want = knobs::winebus_ops(&knobs);
    assert_eq!(want.len(), 2);

    let plan_of = async |target: PlanTarget| {
        crate::services::library::launch_plan(
            &s,
            target,
            None,
            Vec::new(),
            None,
            LaunchOptions::default(),
        )
        .await
        .unwrap()
    };
    let p = plan_of(PlanTarget::Game(game.clone())).await;
    assert_eq!(winebus(&p.prefix_ops), want, "{:?}", p.prefix_ops);

    // `ControllerSteps` over the product's own steps (`--exe`, the controller test's target):
    // the planner already added the knobs, and the steps keep them once.
    let req = LaunchRequest {
        target: PlanTarget::Exe(test_exe.display().to_string()),
        ..req()
    };
    let product = ProductSteps {
        s: &s,
        shims: wtm_shim::ShimWriter::new(data.join("shims"))
            .with_namespace("io.github.dsgallups.wintomac.test")
            .without_registration(),
        gate: wtm_supervisor::steam::GatePolicy::default(),
    };
    let planned = product.plan(&req, &None).await.unwrap();
    assert_eq!(winebus(&planned.plan.prefix_ops), want);
    let steps = ControllerSteps {
        inner: product,
        ops: want.clone(),
    };
    let c = steps.plan(&req, &None).await.unwrap();
    assert_eq!(winebus(&c.plan.prefix_ops), want, "{:?}", c.plan.prefix_ops);
    assert_eq!(others(&c.plan.prefix_ops), others(&planned.plan.prefix_ops));

    // The steps' own knobs (the marker's) are the whole winebus state of the plan, whatever the
    // file says by then.
    let mut marker = knobs::ControllerSettings::default();
    marker.set_raw_hid(0x057e, 0x2009, Some(true));
    let steps = ControllerSteps {
        inner: steps.inner,
        ops: knobs::winebus_ops(&marker),
    };
    let c = steps.plan(&req, &None).await.unwrap();
    assert_eq!(winebus(&c.plan.prefix_ops), knobs::winebus_ops(&marker));

    // A cleared knob leaves the game's plan (reconcile then deletes its value).
    knobs.set_raw_hid(0x045e, 0x0b13, None);
    knobs::save(&data, &knobs).unwrap();
    let p = plan_of(PlanTarget::Game(game.clone())).await;
    assert_eq!(winebus(&p.prefix_ops), knobs::winebus_ops(&knobs));
    assert_eq!(winebus(&p.prefix_ops).len(), 1);

    // A damaged settings file stops no plan (a launch, the AppDefaults floor, the launch
    // option): the game still plans, with no knob, and every other op as before.
    std::fs::write(knobs::settings_path(&data), b"{ damaged").unwrap();
    let damaged = plan_of(PlanTarget::Game(game)).await;
    assert!(
        winebus(&damaged.prefix_ops).is_empty(),
        "{:?}",
        damaged.prefix_ops
    );
    assert_eq!(others(&damaged.prefix_ops), others(&p.prefix_ops));
}

/// One controller test at a time across processes. While the first is being composed (its shim
/// step waits on a gate here; a first run builds the template and the prefix for minutes), its
/// claim is a `flock` on `$DATA/locks/controllers-test.lock`: another process sees it held, and
/// a second start is refused at once, before anything is planned or journaled. Once the first is
/// marked the claim is free and the marked live session refuses the next start; a claim another
/// process holds refuses one too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_controller_test_is_refused_while_the_first_is_composed() {
    let w = world().await;
    let settings = knobs::load(&w.s.root.data).unwrap();
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut composing = script_steps(&w, printing(NO_PAD_RUN).hang());
    composing.gate = Some(gate.clone());
    let entered = composing.entered.clone();
    let first_steps = ControllerSteps {
        inner: composing,
        ops: Vec::new(),
    };
    let second_steps = ControllerSteps {
        inner: script_steps(&w, printing(NO_PAD_RUN)),
        ops: Vec::new(),
    };
    let locks = wtm_store::locks::Locks::new(wtm_store::Paths::custom(&w.s.root.data).locks());
    let journal = FileJournal::at_data_root(&w.s.root.data);
    let rows = || journal.list().map(|r| r.len()).unwrap_or(0);
    let (_, sk1) = sink();
    let (events2, sk2) = sink();
    let first_req = req();

    let first = start_test(
        &w.s,
        &first_steps,
        &first_req,
        &settings,
        sk1,
        Duration::from_secs(60),
    );
    let second = async {
        entered.notified().await;
        let held_elsewhere = locks.is_held(CLAIM).unwrap();
        let refused = tokio::time::timeout(
            Duration::from_secs(10),
            start_test(
                &w.s,
                &second_steps,
                &req(),
                &settings,
                sk2,
                Duration::from_secs(60),
            ),
        )
        .await;
        let rows_meanwhile = rows();
        gate.notify_one();
        (held_elsewhere, refused, rows_meanwhile)
    };
    let (first, (held_elsewhere, refused, rows_meanwhile)) = tokio::join!(first, second);
    let id = first.unwrap();
    assert!(held_elsewhere, "the claim is a flock another process sees");
    let e = refused
        .expect("refused at once, not after the first's compose")
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert_eq!(e.message, "a controller test is already starting");
    assert_eq!(rows_meanwhile, 0, "nothing was started for the second");
    assert!(second_steps.inner.seen_ops.lock().unwrap().is_empty());
    assert!(events2.lock().unwrap().is_empty());
    assert_eq!(rows(), 1);

    // Marked: the claim is free, and the running test refuses the next start by its session.
    assert!(!locks.is_held(CLAIM).unwrap());
    let (_, sk) = sink();
    let e = start_test(
        &w.s,
        &second_steps,
        &req(),
        &settings,
        sk,
        Duration::from_secs(60),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(e.message.contains(id.as_str()), "{e:?}");
    crate::services::sessions::session_stop(&w.s, id.clone(), crate::api::StopModeDto::Force)
        .await
        .unwrap();
    crate::services::sessions::session_wait(&w.s, id)
        .await
        .unwrap();

    // Another process mid-compose holds the claim: refused, nothing started.
    let elsewhere = locks
        .try_acquire(CLAIM, wtm_store::locks::LockMode::Exclusive)
        .unwrap()
        .expect("free once the first is marked");
    let (_, sk) = sink();
    let e = start_test(
        &w.s,
        &second_steps,
        &req(),
        &settings,
        sk,
        Duration::from_secs(60),
    )
    .await
    .unwrap_err();
    assert_eq!(e.message, "a controller test is already starting");
    drop(elsewhere);
    assert_eq!(rows(), 1);
    assert!(second_steps.inner.seen_ops.lock().unwrap().is_empty());
    let _ = &w.dir;
}

#[test]
fn controllers_tail_splits_complete_lines_only() {
    let mut pending = b"a=1\r\nb=2\npartial".to_vec();
    assert_eq!(take_lines(&mut pending), ["a=1", "b=2"]);
    assert_eq!(pending, b"partial");
    assert!(take_lines(&mut pending).is_empty());
    pending.extend(b" line\n");
    assert_eq!(take_lines(&mut pending), ["partial line"]);
    assert!(pending.is_empty());
    // A log cut back below the offset resumes at its new end.
    let d = tempfile::tempdir().unwrap();
    let log = d.path().join("wine.log");
    std::fs::write(&log, b"0123456789").unwrap();
    let mut off = 4;
    assert_eq!(read_new(&log, &mut off), b"456789");
    assert_eq!(off, 10);
    std::fs::write(&log, b"0123").unwrap();
    assert!(read_new(&log, &mut off).is_empty());
    assert_eq!(off, 4);
    assert!(read_new(&d.path().join("missing"), &mut off).is_empty());
}

#[test]
fn controllers_test_args_and_the_winebus_op_filter() {
    assert_eq!(
        test_args(60),
        ["--seconds", "60", "--rumble", "--quiet-mouse"]
    );
    let mine = PrefixOp::Registry(wtm_model::RegOp {
        hive: Hive::System,
        key: r"System\ControlSet001\Services\winebus\Devices\054c/0ce6".into(),
        value: "Hidraw".into(),
        data: Some(RegData::Dword(0)),
    });
    // An earlier build's spelling, through the link: replaced and undone like the others.
    let alias = PrefixOp::Registry(wtm_model::RegOp {
        hive: Hive::System,
        key: r"System\CurrentControlSet\Services\WineBus\Devices\054c/0ce6".into(),
        value: "Hidraw".into(),
        data: Some(RegData::Dword(1)),
    });
    assert!(is_winebus_device_op(&alias));
    let user_hive = PrefixOp::Registry(wtm_model::RegOp {
        hive: Hive::User,
        key: r"System\ControlSet001\Services\winebus\Devices\054c/0ce6".into(),
        value: "Hidraw".into(),
        data: Some(RegData::Dword(0)),
    });
    assert!(!is_winebus_device_op(&user_hive));
    let other = PrefixOp::Registry(wtm_model::RegOp {
        hive: Hive::User,
        key: r"Software\Wine\Mac Driver".into(),
        value: "LeftOptionIsAlt".into(),
        data: Some(RegData::Sz("y".into())),
    });
    assert!(is_winebus_device_op(&mine));
    assert!(!is_winebus_device_op(&other));
}

/// `inputtest`'s lines are the program's own (`sessions::is_program_line`, as M3's
/// `fix/m3-cli-stdout` left it), so the tail and the list see every one of them; Wine's own
/// lines are not.
#[test]
fn controllers_inputtest_lines_are_program_lines() {
    for run in [NO_PAD_RUN, PAD_RUN] {
        for l in run.lines().map(|l| l.trim_end_matches('\r')) {
            if l.is_empty() {
                continue;
            }
            let wine = l.starts_with("0024:");
            assert_eq!(
                crate::services::sessions::is_program_line(l),
                !wine,
                "{l:?}"
            );
        }
    }
}
