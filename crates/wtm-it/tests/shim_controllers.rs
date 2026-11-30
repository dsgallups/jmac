//! WP-4.5 T3: the controller test through the product (`Core::controllers_test`, the code path of
//! the app's `/controllers` "Test in Wine"), on Sikarugir 11.0_1:
//!
//! - `shim_controllers_test_no_pad` (the WP-4.5 accept gate, unattended): macOS lists no pad
//!   (`GCController` and the IORegistry, `wtm_sys::gamecontroller`); `controllers_test` runs the
//!   windowed GDI `inputtest.exe` through the single composer (product shim `…lib.inputtest`,
//!   the planner, the scratch prefix `s-exe-<rt8>` built from the runtime's template, the
//!   supervisor) with a raw HID knob in the plan's prefix ops; the case waits for the program's
//!   set-up, stops it gracefully (WM_CLOSE through `taskkill`, so it prints its summary), and
//!   asserts that Wine showed 0 pads (no HID game device, `xinput_pads_seen=0`,
//!   `dinput_devices=0`, with XInput and DirectInput 8 loaded), that no pad event was streamed,
//!   that `controllers_list` is still empty, that the knob is in the prefix's `system.reg` at
//!   `ControlSet001` (the control set Wine keeps) and nowhere under the `CurrentControlSet` link,
//!   read after the drain ended the prefix's Wine server (so Wine has saved the hive), and that
//!   the composer's shim is M3's (marker schema 2 with its localized display name, kept and
//!   registered: `ShimWriter::verify`).
//! - `shim_controllers_test_pad` (attended, `#[ignore]`d: docs/ATTENDED_QUEUE.md row 62): one
//!   pad attached; the user presses A, pushes the left stick fully left and presses D-pad left;
//!   the case asserts those events arrive from Wine and that the list shows the pad seen by Wine
//!   and not duplicated, and prints what Wine saw. `WTM_RAW_HID=1|0` sets the pad's raw HID knob
//!   first.
//!
//! No GPU (GDI window, 900x600), no fullscreen, no account, no Input Monitoring: nothing opens a
//! HID device in this process, and Wine's winebus opens only game controllers. The test goes
//! through `sessions::concurrency` like a Play, so nothing else may run a GUI session on the case's
//! data root (none does: the root is the case's own).
//!
//! Ported to M4 (`wp/4.5-controllers`) from the parked `wp/4.5-controllers-input`: the runtime's
//! store trees are looked up as `launch_composer_sik.rs` does (a scratch `$WINTOMAC_HOME` first,
//! `$DEV/home`'s store last) and only read through a symlink; the case's data root is its own
//! scratch directory under `$DEV/it/<run>`.
//!
//! Run (from the repo root, after `cargo xtask testapps`):
//!
//! ```sh
//! cargo xtask it -- -E 'test(shim_controllers_test_no_pad)'
//! cargo xtask it -- --run-ignored only -E 'test(shim_controllers_test_pad)'   # attended
//! ```
//!
//! Each case takes `$DEV/wine.lock` through `WineCase`, runs `wineserver -k` and the leak sweep
//! afterwards, and fails on any leak. Like `launch_run_exe_through_the_composer_sik`, the core's
//! own writer registers the product bundle id `io.github.dsgallups.jmac.lib.inputtest` under
//! the case's data root; it is unregistered (and leftovers of killed runs too) before the case
//! ends. The runtime is a symlink to a committed store tree under `$DEV` (read only).
#![cfg(feature = "wine-it")]

mod launch_support;

use launch_support::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wintomac_core::api::{InputEvent, Pad, RunReport, StopModeDto};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_it::{CaseOptions, WineCase};
use wtm_model::*;
use wtm_runtime::ArtifactTrees as _;
use wtm_supervisor::Supervisor;
use wtm_supervisor::journal::{FileJournal, SessionJournal as _};
use wtm_testkit::fixtures;

/// The committed store tree of `a` (read only), in `launch_composer_sik.rs`' order: the scratch
/// root in `$WINTOMAC_HOME` when it is one (`wtm_it::cli_home`; `wintomac artifacts import-local
/// "$DEV/downloads"` installs the onboarding set there), else WP-1.2's Wine cases' own store
/// (`$DEV/it/cache/wp12`), and only then the dev data root's (`$DEV/home`). The case's own data
/// root is always its scratch directory.
fn committed_tree(dev: &wtm_testkit::DevArtifacts, a: &ArtifactRef) -> PathBuf {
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

/// Unregisters and deletes the shims an earlier, killed run of this case left registered under
/// `$DEV/it/<run>/<this case>/data/shims/`.
fn unregister_leftovers(case: &WineCase) {
    let Some(it) = case.dir().parent().and_then(Path::parent) else {
        return;
    };
    let Ok(runs) = std::fs::read_dir(it) else {
        return;
    };
    for run in runs.flatten() {
        let shims = run.path().join(case.name()).join("data/shims");
        if shims.starts_with(case.dir()) {
            continue;
        }
        let Ok(bundles) = std::fs::read_dir(&shims) else {
            continue;
        };
        let writer = wtm_shim::ShimWriter::new(&shims);
        for b in bundles.flatten() {
            let path = b.path();
            if path.extension().is_some_and(|e| e == "app") {
                match writer.remove(&path) {
                    Ok(()) => eprintln!("unregistered a leftover {}", path.display()),
                    Err(e) => eprintln!("leftover {}: {e}", path.display()),
                }
            }
        }
    }
}

/// One case's product core: Sikarugir at its canonical store root under the case's data root,
/// the case's supervisor in both seams, `inputtest.exe` where the core looks for it.
struct World {
    w: Sik,
    data: PathBuf,
    /// The runtime as installed under `data`.
    rt: InstalledRuntime,
    /// `testapps/bin`, canonical.
    bin: PathBuf,
    sup: Supervisor,
    core: Core,
}

/// `settings` (the controllers' `settings.json`) is written before the core starts.
async fn world(case: &mut WineCase, settings: Option<&str>) -> World {
    unregister_leftovers(case);
    let w = sik(case).await;
    let inputtest = match wtm_it::testapp("inputtest.exe") {
        Ok(p) => p,
        Err(e) => panic!("{e} (run `cargo xtask testapps`)"),
    };
    // The core finds the program where `wtm_diag` says the app ships it (in development the
    // repo's `testapps/bin`: the same file).
    assert_eq!(
        std::fs::canonicalize(wtm_diag::canary::testapps_dir().join("inputtest.exe")).unwrap(),
        std::fs::canonicalize(&inputtest).unwrap()
    );
    let bin = std::fs::canonicalize(inputtest.parent().unwrap()).unwrap();
    let data = case.dir().join("data");
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let mut refs = vec![w.rt.spec.artifact.clone()];
    for r in &w.rt.spec.requires {
        refs.push(catalog.artifact_ref(&r.artifact).unwrap());
    }
    for a in &refs {
        let at = fixtures::artifact_root(&data, a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        let tree = committed_tree(&w.dev, a);
        case.sweep_runtime(&tree);
        std::os::unix::fs::symlink(&tree, &at).unwrap();
    }
    let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
        Some(fixtures::artifact_root(&data, r))
    })
    .unwrap();
    if let Some(s) = settings {
        std::fs::create_dir_all(data.join("controllers")).unwrap();
        std::fs::write(data.join("controllers/settings.json"), s).unwrap();
    }
    let sup = w.supervisor(case, case.dir());
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );
    World {
        w,
        data,
        rt,
        bin,
        sup,
        core,
    }
}

impl World {
    /// `s-exe-<rt8>` as step 3 made it, registered for the case's `wineserver -k`.
    fn scratch_prefix(&self, case: &mut WineCase) -> InstalledPrefix {
        let p = wtm_prefix::layout::load(
            &self
                .data
                .join("prefixes")
                .join(format!("s-exe-{}", self.rt.spec.artifact.sha8())),
        )
        .unwrap_or_else(|e| panic!("s-exe: {e:?}"));
        case.wine_prefix(&p, &self.rt, &self.w.session);
        p
    }

    /// Whether the composer's `inputtest` shim is intact as this build writes it (marker schema
    /// 2, the title as its localized display name, signed, registered): `ShimWriter::verify`, the
    /// check `ensure` keeps a bundle by.
    fn shim_verdict(&self) -> Result<(), String> {
        let target =
            wtm_shim::ShimTarget::game("inputtest", "inputtest").map_err(|e| e.to_string())?;
        wtm_shim::ShimWriter::new(self.data.join("shims")).verify(&target, &self.rt)
    }

    /// Ends the case: the drain (which ends the prefix's Wine server, after its linger or with
    /// `wineserver -k`, so Wine has saved its hives), then `after_drain` (it reads the prefix
    /// before the case dir goes), then the product shim is unregistered and removed, and only
    /// then the case's `wineserver -k`, leak sweep and the deletion of its dir, which checks that
    /// LaunchServices lists no shim under it any more (`finish_after`).
    async fn finish(self, case: WineCase, after_drain: impl FnOnce()) {
        let shim = self.data.join(format!(
            "shims/inputtest-{}.app",
            self.rt.spec.artifact.sha8()
        ));
        let writer = wtm_shim::ShimWriter::new(self.data.join("shims"));
        finish_after(case, &self.sup, &self.w.rt, || {
            after_drain();
            if shim.exists()
                && let Err(e) = writer.remove(&shim)
            {
                eprintln!("removing {}: {e}", shim.display());
            }
        })
        .await;
    }
}

/// What one controller test gave.
struct TestRun {
    set_up: bool,
    report: RunReport,
    events: Vec<InputEvent>,
    after: Vec<Pad>,
}

impl TestRun {
    fn out(&self) -> &[String] {
        &self.report.program_output
    }

    fn key(&self, k: &str) -> Option<&str> {
        self.out()
            .iter()
            .rev()
            .find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')))
    }

    /// `raw_device=` lines of HID game controllers.
    fn game_hid(&self) -> Vec<&String> {
        self.out()
            .iter()
            .filter(|l| {
                l.starts_with("raw_device=")
                    && l.contains(" hid ")
                    && l.contains("usage_page=0x01")
                    && ["usage=0x04", "usage=0x05", "usage=0x08"]
                        .iter()
                        .any(|u| l.contains(u))
            })
            .collect()
    }
}

/// Waits until `log` holds a line starting with `needle` (bounded).
async fn wait_for_line(log: &Path, needle: &str, within: Duration) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < within {
        if std::fs::read_to_string(log).is_ok_and(|t| t.lines().any(|l| l.starts_with(needle))) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Starts a controller test, waits for inputtest's set-up, lets `during` run (it sees the events
/// so far), stops the test gracefully and waits for its outcome and the tail's last read.
async fn run_test<F>(case: &mut WineCase, world: &World, during: F) -> TestRun
where
    F: AsyncFnOnce(&Mutex<Vec<InputEvent>>),
{
    let events: Arc<Mutex<Vec<InputEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let e2 = events.clone();
    let t0 = Instant::now();
    let started = world
        .core
        .controllers_test(Arc::new(move |e: InputEvent| e2.lock().unwrap().push(e)))
        .await
        .unwrap_or_else(|e| panic!("controllers_test: {e:?}"));
    let id = started.session;
    eprintln!("controllers_test started {id} in {:?}", t0.elapsed());
    let journal = FileJournal::at_data_root(&world.data);
    let rec = journal.get(&id).unwrap().expect("journaled");
    if let Some(l) = rec.leader {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    assert!(
        rec.dir.as_path().join("controllers-test.json").is_file(),
        "the session is marked"
    );
    let set_up = wait_for_line(
        rec.log.as_path(),
        "dinput_devices_at_start=",
        Duration::from_secs(60),
    )
    .await;
    if set_up {
        during(&events).await;
    }
    world
        .core
        .session_stop(id.clone(), StopModeDto::Graceful)
        .await
        .expect("session_stop");
    let report = tokio::time::timeout(
        Duration::from_secs(120),
        world.core.session_wait(id.clone()),
    )
    .await
    .expect("the session ended in time")
    .expect("session_wait");
    if let Some(rec) = journal.get(&id).ok().flatten()
        && let Some(l) = rec.leader
    {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    eprintln!(
        "outcome={} focus={} elapsed_ms={}\n{}",
        report.outcome.key(),
        report.focus.key(),
        report.elapsed.0,
        report.program_output.join("\n")
    );
    // The tail reads the log every 100 ms and once more after the end.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let events = events.lock().unwrap().clone();
    let after = world
        .core
        .controllers_list()
        .await
        .expect("controllers_list");
    TestRun {
        set_up,
        report,
        events,
        after,
    }
}

/// The checks every graceful run passes, pad or not.
fn assert_ran_cleanly(r: &TestRun) {
    assert!(
        r.set_up,
        "inputtest never finished its set-up:\n{}",
        r.out().join("\n")
    );
    assert!(
        matches!(
            r.report.outcome,
            Outcome::StoppedByUser | Outcome::CleanExit { code: 0 }
        ),
        "outcome {:?}",
        r.report.outcome
    );
    assert!(
        r.out().iter().any(|l| l == "PASS input"),
        "the graceful stop let inputtest print its summary:\n{}",
        r.out().join("\n")
    );
    assert_eq!(r.key("dinput8"), Some("ok"), "{:?}", r.out());
    assert!(
        r.key("xinput_dll").is_some_and(|d| d.starts_with("xinput")),
        "{:?}",
        r.out()
    );
}

/// Where the prefix's `system.reg` holds the knob of a model.
#[derive(Debug, PartialEq, Eq)]
struct KnobInHive {
    /// `"Hidraw"=dword:<value>` in
    /// `[System\\ControlSet001\\Services\\winebus\\Devices\\<vid>/<pid>]` (case-insensitive:
    /// Wine keeps `wine.inf`'s `winebus`), where winebus finds it through `CurrentControlSet`.
    control_set: Option<u32>,
    /// A block under the `CurrentControlSet` link (`#link` to `ControlSet001`): a value there is
    /// one winebus never reads (the offline hive editor follows no link).
    under_link: bool,
}

fn knob_in_hive(pfx: &Path, model: &str) -> KnobInHive {
    let system = std::fs::read_to_string(pfx.join("system.reg"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let want = format!(
        "system\\\\controlset001\\\\services\\\\winebus\\\\devices\\\\{}",
        model.replace(':', "/")
    );
    let mut found = KnobInHive {
        control_set: None,
        under_link: false,
    };
    for section in system.split("\n[").skip(1) {
        let (header, body) = section.split_once('\n').unwrap_or((section, ""));
        let path = header.split(']').next().unwrap_or("");
        if path.starts_with("system\\\\currentcontrolset\\\\") {
            found.under_link = true;
        }
        if path == want {
            found.control_set = body.lines().find_map(|l| {
                let v = l.trim().strip_prefix("\"hidraw\"=dword:")?;
                u32::from_str_radix(v, 16).ok()
            });
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shim_controllers_test_no_pad() {
    // The precondition of this case: macOS sees no pad (row 62 of the attended queue has one).
    let mac = wtm_sys::gamecontroller::list().expect("listing macOS's pads");
    assert!(
        mac.is_empty(),
        "this case needs no pad attached; macOS lists {mac:?}"
    );
    let mut case = start_case!("shim_controllers_test_no_pad", CaseOptions::default());
    // A raw HID knob for a pad that is not attached: it must still reach the prefix.
    let world = world(
        &mut case,
        Some(r#"{ "schema": 1, "raw_hid": { "054c:0ce6": true } }"#),
    )
    .await;
    let before = world
        .core
        .controllers_list()
        .await
        .expect("controllers_list");
    assert!(before.is_empty(), "no pad anywhere yet: {before:?}");

    // Room for a DirectInput re-scan and a few polls, then the graceful stop (WM_CLOSE).
    let r = run_test(&mut case, &world, async |_| {
        tokio::time::sleep(Duration::from_secs(4)).await;
    })
    .await;

    let p = world.scratch_prefix(&mut case);
    let d_is_testapps = std::fs::read_link(p.pfx.as_path().join("dosdevices/d:"))
        .is_ok_and(|t| std::fs::canonicalize(t).is_ok_and(|t| t == world.bin));
    let shim = world.shim_verdict();
    let mut knob = None;
    world
        .finish(case, || {
            knob = Some(knob_in_hive(p.pfx.as_path(), "054c:0ce6"))
        })
        .await;

    assert_ran_cleanly(&r);
    assert_eq!(r.key("dinput_devices_at_start"), Some("0"), "{:?}", r.out());
    assert_eq!(r.key("xinput_pads_seen"), Some("0"), "{:?}", r.out());
    assert_eq!(r.key("dinput_devices"), Some("0"), "{:?}", r.out());
    let hid = r.game_hid();
    assert!(hid.is_empty(), "Wine lists HID game devices: {hid:?}");
    assert!(
        r.events.is_empty(),
        "pad events without a pad: {:?}",
        r.events
    );
    assert!(r.after.is_empty(), "0 pads after the test: {:?}", r.after);
    assert!(d_is_testapps, "d: maps the test apps in s-exe");
    assert_eq!(
        knob,
        Some(KnobInHive {
            control_set: Some(1),
            under_link: false
        }),
        "the raw HID knob is in the prefix's saved system.reg at ControlSet001, and only there"
    );
    assert_eq!(
        shim,
        Ok(()),
        "the composer's inputtest shim is M3's schema 2 shim"
    );
}

/// Attended (docs/ATTENDED_QUEUE.md row 62): one pad attached, the user's hands on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "attended: needs one pad and the user's hands (docs/ATTENDED_QUEUE.md row 62)"]
async fn shim_controllers_test_pad() {
    let mac = wtm_sys::gamecontroller::list().expect("listing macOS's pads");
    eprintln!("macOS lists {mac:?}");
    let pad = mac
        .iter()
        .find(|p| p.vendor_id.is_some() && p.product_id.is_some())
        .unwrap_or_else(|| panic!("attach one pad (macOS lists {mac:?})"))
        .clone();
    let model = format!(
        "{:04x}:{:04x}",
        pad.vendor_id.unwrap_or(0),
        pad.product_id.unwrap_or(0)
    );
    let raw = std::env::var("WTM_RAW_HID").ok();
    let settings = raw.as_deref().map(|v| {
        format!(
            r#"{{ "schema": 1, "raw_hid": {{ "{model}": {} }} }}"#,
            v == "1"
        )
    });
    let mut case = start_case!("shim_controllers_test_pad", CaseOptions::default());
    let world = world(&mut case, settings.as_deref()).await;
    let r = run_test(&mut case, &world, async |events| {
        eprintln!("press now: A (it rumbles), the left stick fully left, D-pad left (30 s)");
        let t0 = Instant::now();
        let done = |ev: &[InputEvent]| {
            ev.iter().any(|e| e.control == "a" && e.value_milli == 1000)
                && ev
                    .iter()
                    .any(|e| e.control == "left_x" && e.value_milli <= -900)
                && ev
                    .iter()
                    .any(|e| e.control == "dpad_left" && e.value_milli == 1000)
        };
        while t0.elapsed() < Duration::from_secs(30) && !done(&events.lock().unwrap()) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    })
    .await;
    let p = world.scratch_prefix(&mut case);
    let mut knob = None;
    world
        .finish(case, || knob = Some(knob_in_hive(p.pfx.as_path(), &model)))
        .await;
    let knob_ok = raw.as_deref().is_none_or(|v| {
        knob == Some(KnobInHive {
            control_set: Some(u32::from(v == "1")),
            under_link: false,
        })
    });

    eprintln!(
        "pad {model} raw_hid={raw:?}: hid {:?}; xinput_pads_seen={:?}; dinput_devices={:?}; \
         events {:?}; list {:?}",
        r.game_hid(),
        r.key("xinput_pads_seen"),
        r.key("dinput_devices"),
        r.events,
        r.after
    );
    assert_ran_cleanly(&r);
    let has = |control: &str, f: &dyn Fn(i32) -> bool| {
        r.events
            .iter()
            .any(|e| e.control == control && f(e.value_milli))
    };
    assert!(
        has("a", &|v| v == 1000) && has("a", &|v| v == 0),
        "A: {:?}",
        r.events
    );
    assert!(has("left_x", &|v| v <= -900), "left stick: {:?}", r.events);
    assert!(has("dpad_left", &|v| v == 1000), "D-pad: {:?}", r.events);
    let listed = r
        .after
        .iter()
        .find(|p| p.id.starts_with(&model))
        .unwrap_or_else(|| panic!("{model} in {:?}", r.after));
    assert!(listed.seen_by_macos && listed.seen_by_wine, "{listed:?}");
    assert!(!listed.duplicate, "Wine shows the pad twice: {:?}", r.after);
    assert!(
        knob_ok,
        "the raw HID knob is in the prefix's saved system.reg at ControlSet001 only: {knob:?}"
    );
}
