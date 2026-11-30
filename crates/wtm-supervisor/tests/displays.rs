//! T1 (fake Wine): what the supervisor knows about a wineserver's displays (ARCHITECTURE §7.2
//! "Displays"; fix/m45-display-change). It records the topology read before a server starts,
//! keeps it for the processes that come later, and reports whether the main display is still the
//! same one. It never ends a server for it: that is the core's decision.

mod common;

use common::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use wtm_model::*;
use wtm_supervisor::Supervisor;
use wtm_supervisor::displays::{
    DisplaySource, DisplayTopology, ServerDisplayRecord, ServerDisplayRecords, SetDisplays,
};
use wtm_supervisor::os::{Os, Sig, SystemOs};
use wtm_testkit::script::Script;

const WAIT: Duration = Duration::from_secs(20);
/// The built-in panel and an external monitor.
const BUILTIN: u32 = 1;
const EXTERNAL: u32 = 5;

fn topology(main_first: &[u32]) -> DisplayTopology {
    let pairs: Vec<(u32, u32)> = main_first.iter().map(|id| (*id, 0)).collect();
    DisplayTopology::from_main_first(&pairs).unwrap()
}

fn records(w: &World) -> ServerDisplayRecords {
    ServerDisplayRecords::at_data_root(&w.root().join("data"))
}

fn record(w: &World) -> Option<ServerDisplayRecord> {
    records(w).read(&w.id())
}

/// What the seam answers (the same as [`Supervisor::server_displays`], off the async workers).
async fn state(sup: &Supervisor, id: &PrefixId) -> ServerDisplayState {
    PrefixProcesses::server_displays(sup, id).await.unwrap()
}

async fn serving(sup: &Supervisor, id: &PrefixId) -> ServerDisplays {
    match state(sup, id).await {
        ServerDisplayState::Serving(s) => s,
        other => panic!("a server serves {id}: {other:?}"),
    }
}

async fn warm(w: &World) -> ProcRef {
    w.sup.ensure_server(&w.id(), Linger::WARM).await.unwrap();
    w.sup.server(&w.id()).expect("the warm server")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_a_server_records_the_displays_read_before_it_started() {
    let displays = Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]));
    let w = World::with_displays(displays).await;
    assert_eq!(
        state(&w.sup, &w.id()).await,
        ServerDisplayState::NoServer,
        "an attached prefix with no server"
    );
    let server = warm(&w).await;
    let r = record(&w).expect("the record is on disk");
    assert_eq!(r.server, server);
    assert_eq!(r.at_start, Some(topology(&[EXTERNAL, BUILTIN])));
    assert!(r.seen.is_empty() && !r.adopted, "{r:?}");
    assert_eq!(
        serving(&w.sup, &w.id()).await,
        ServerDisplays {
            server,
            since_start: DisplaysSinceStart::Same,
            in_use: false,
            steam_client: false,
        }
    );
    w.sup.shutdown().await.unwrap();
}

/// The first read answers the external monitor as main and every later one the built-in panel:
/// the monitor is unplugged while the server starts (the session of 17:09 on 2026-11-28: the
/// unplug came 6.5 s after the server's start, during the Steam client's start-up).
struct UnpluggedAfterTheFirstRead(AtomicUsize);

impl DisplaySource for UnpluggedAfterTheFirstRead {
    fn topology(&self) -> Option<DisplayTopology> {
        Some(if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            topology(&[EXTERNAL, BUILTIN])
        } else {
            topology(&[BUILTIN])
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_a_change_during_the_servers_start_up_counts() {
    let w = World::with_displays(Arc::new(UnpluggedAfterTheFirstRead(AtomicUsize::new(0)))).await;
    let server = warm(&w).await;
    assert_eq!(
        record(&w).unwrap().at_start,
        Some(topology(&[EXTERNAL, BUILTIN])),
        "the baseline is what stood before the server was spawned"
    );
    let s = serving(&w.sup, &w.id()).await;
    assert_eq!(
        (s.server, s.since_start),
        (server, DisplaysSinceStart::Changed)
    );
    w.sup.shutdown().await.unwrap();
}

/// The external monitor is main until a wineserver runs in the prefix, and the built-in panel
/// from then on: the unplug comes once the server exists. What it answers depends on the moment
/// of the read, not on its number, so it tells a baseline read before the spawn from one read
/// after the server came up.
struct UnpluggedOnceTheServerRuns {
    pfx: OnceLock<PathBuf>,
}

impl UnpluggedOnceTheServerRuns {
    fn server_runs(&self) -> bool {
        self.pfx.get().is_some_and(|pfx| {
            wtm_testkit::fakewine::StateDir::new(pfx)
                .live_server()
                .is_some()
        })
    }
}

impl DisplaySource for UnpluggedOnceTheServerRuns {
    fn topology(&self) -> Option<DisplayTopology> {
        Some(if self.server_runs() {
            topology(&[BUILTIN])
        } else {
            topology(&[EXTERNAL, BUILTIN])
        })
    }
}

/// Constraint 1 of the fix, held by a test and not only by reading `start_server`: the baseline
/// is the display state from **before** the server exists. A read moved to after the spawn's
/// readiness wait would record the built-in panel here and call this server fine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_the_baseline_is_read_before_the_server_exists() {
    let source = Arc::new(UnpluggedOnceTheServerRuns {
        pfx: OnceLock::new(),
    });
    let w = World::with_displays(source.clone()).await;
    source
        .pfx
        .set(w.prefix.pfx.as_path().to_path_buf())
        .unwrap();
    assert!(!source.server_runs(), "no server before the warm");
    let server = warm(&w).await;
    assert!(source.server_runs(), "the source sees the fake server");
    assert_eq!(
        record(&w).unwrap().at_start,
        Some(topology(&[EXTERNAL, BUILTIN])),
        "read while no server ran"
    );
    let s = serving(&w.sup, &w.id()).await;
    assert_eq!(
        (s.server, s.since_start),
        (server, DisplaysSinceStart::Changed)
    );
    w.sup.shutdown().await.unwrap();
}

/// A display source that panics once, then answers again.
struct PanicsOnce {
    inner: SetDisplays,
    armed: AtomicBool,
}

impl DisplaySource for PanicsOnce {
    fn topology(&self) -> Option<DisplayTopology> {
        if self.armed.swap(false, Ordering::SeqCst) {
            panic!("the display source panics once (this test's own panic)");
        }
        self.inner.topology()
    }

    fn poll(&self) -> Duration {
        self.inner.poll()
    }
}

/// The monitor's poll goes on after a read that panicked: the histories it writes are the
/// evidence the rule is tuned from, and nothing else restarts the poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_the_poll_survives_a_read_that_panics() {
    let source = Arc::new(PanicsOnce {
        inner: SetDisplays::new(&[EXTERNAL, BUILTIN]),
        armed: AtomicBool::new(false),
    });
    let w = World::with_displays(source.clone()).await;
    warm(&w).await;
    // Nothing but the poll reads from here on (the record is read from disk).
    source.armed.store(true, Ordering::SeqCst);
    eventually("a poll's read panics", WAIT, || {
        !source.armed.load(Ordering::SeqCst)
    })
    .await;
    source.inner.set(&[BUILTIN]);
    eventually("a later poll records the new topology", WAIT, || {
        record(&w).is_some_and(|r| r.seen.contains(&topology(&[BUILTIN])))
    })
    .await;
    w.sup.shutdown().await.unwrap();
}

/// Only another main display makes a server stale, and one that comes back makes it right again
/// (the reproduction's E3, E4, E5 and E5b); the history on disk keeps what was seen meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_a_server_is_stale_only_while_another_display_is_main() {
    let displays = Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]));
    let w = World::with_displays(displays.clone()).await;
    let id = w.id();
    warm(&w).await;
    // A third display that is not main comes: followed by a live server.
    displays.set(&[EXTERNAL, BUILTIN, 9]);
    assert_eq!(
        serving(&w.sup, &id).await.since_start,
        DisplaysSinceStart::Same
    );
    // The main display is unplugged. The monitor's poll notes it without being asked.
    displays.set(&[BUILTIN]);
    eventually("the poll records the new topology", WAIT, || {
        record(&w).is_some_and(|r| r.seen.contains(&topology(&[BUILTIN])))
    })
    .await;
    assert_eq!(
        serving(&w.sup, &id).await.since_start,
        DisplaysSinceStart::Changed
    );
    // It is plugged in again and is main again: the server is right again.
    displays.set(&[EXTERNAL, BUILTIN]);
    assert_eq!(
        serving(&w.sup, &id).await.since_start,
        DisplaysSinceStart::Same
    );
    let r = record(&w).unwrap();
    assert_eq!(r.at_start, Some(topology(&[EXTERNAL, BUILTIN])));
    assert_eq!(
        r.seen,
        vec![topology(&[EXTERNAL, BUILTIN, 9]), topology(&[BUILTIN])],
        "what the server lived through stays on record"
    );
    w.sup.shutdown().await.unwrap();
}

/// A process that did not start the server (a CLI run after the app's warm) measures from the
/// starter's baseline, not from its own first look.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_an_adopted_server_takes_the_record_of_the_process_that_started_it() {
    let w = World::with_displays(Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]))).await;
    let id = w.id();
    let server = warm(&w).await;
    // Another process, after the unplug.
    let later = supervisor_with_displays(w.root(), Arc::new(SetDisplays::new(&[BUILTIN])));
    assert_eq!(
        state(&later, &id).await,
        ServerDisplayState::NotAttached,
        "a recorded server that changed: attach and ask again"
    );
    later.attach(&w.prefix, &w.rt).await.unwrap();
    let s = serving(&later, &id).await;
    assert_eq!(
        (s.server, s.since_start),
        (server, DisplaysSinceStart::Changed)
    );
    // And one that looks while the displays are as at the start answers without an attach.
    let same = supervisor_with_displays(w.root(), Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN])));
    assert_eq!(
        state(&same, &id).await,
        ServerDisplayState::Serving(ServerDisplays {
            server,
            since_start: DisplaysSinceStart::Same,
            in_use: false,
            steam_client: false,
        })
    );
    assert!(!record(&w).unwrap().adopted);
    w.sup.shutdown().await.unwrap();
}

/// A server nobody recorded (a jmac before this fix started it, or Wine itself) is vouched for
/// from its first sighting: never taken for stale, and every later change still counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_an_adopted_server_without_a_record_counts_from_its_adoption() {
    let w = World::with_displays(Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]))).await;
    let id = w.id();
    let server = warm(&w).await;
    records(&w).remove(&id).unwrap();
    let displays = Arc::new(SetDisplays::new(&[BUILTIN]));
    let later = supervisor_with_displays(w.root(), displays.clone());
    assert_eq!(
        state(&later, &id).await,
        ServerDisplayState::NoServer,
        "no record: nothing to tell before the attach"
    );
    later.attach(&w.prefix, &w.rt).await.unwrap();
    let s = serving(&later, &id).await;
    assert_eq!(
        (s.server, s.since_start),
        (server, DisplaysSinceStart::Same)
    );
    let r = record(&w).expect("the first sighting is recorded");
    assert!(r.adopted, "{r:?}");
    assert_eq!((r.server, r.at_start), (server, Some(topology(&[BUILTIN]))));
    displays.set(&[EXTERNAL, BUILTIN]);
    assert_eq!(
        serving(&later, &id).await.since_start,
        DisplaysSinceStart::Changed
    );
    w.sup.shutdown().await.unwrap();
}

/// The policy stays in the core: a changed server serves whatever comes, and is reported.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_the_supervisor_never_ends_a_changed_server_itself() {
    let displays = Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]));
    let w = World::with_displays(displays.clone()).await;
    let id = w.id();
    let server = warm(&w).await;
    displays.set(&[BUILTIN]);
    assert_eq!(
        serving(&w.sup, &id).await.since_start,
        DisplaysSinceStart::Changed
    );
    let handle = w.sup.ensure_server(&id, Linger::GAME).await.unwrap();
    assert_eq!(w.sup.server(&id), Some(server), "ensure_server reuses it");
    w.sup
        .run_tool(
            &handle,
            WineTool::Cmd(vec!["exit".into()]),
            Duration::from_secs(20),
        )
        .await
        .unwrap();
    assert_eq!(w.sup.server(&id), Some(server), "a tool runs on it");
    let plan = w.plan(
        Script::new().window().sleep_ms(200).exit(0).program(),
        quick_deadlines(),
    );
    let started = w.sup.start(&plan, &w.io()).await.unwrap();
    assert_eq!(started.wineserver, server, "a session starts on it");
    let sid = w.sup.session_of(started.pid).unwrap();
    tokio::time::timeout(Duration::from_secs(60), w.sup.wait(&sid))
        .await
        .unwrap()
        .unwrap();
    w.sup.shutdown().await.unwrap();
}

/// A reader that cannot see the displays (no window-server session, a session switched away)
/// never reads as a change, at the start or later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_a_reader_that_cannot_tell_is_unknown() {
    let displays = Arc::new(SetDisplays::new(&[]));
    let w = World::with_displays(displays.clone()).await;
    let id = w.id();
    warm(&w).await;
    assert_eq!(record(&w).unwrap().at_start, None);
    assert_eq!(
        serving(&w.sup, &id).await.since_start,
        DisplaysSinceStart::Unknown
    );
    displays.set(&[BUILTIN]);
    assert_eq!(
        serving(&w.sup, &id).await.since_start,
        DisplaysSinceStart::Unknown,
        "no baseline: nothing to compare with"
    );
    w.sup.shutdown().await.unwrap();

    let displays = Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]));
    let w = World::with_displays(displays.clone()).await;
    warm(&w).await;
    displays.set(&[]);
    assert_eq!(
        serving(&w.sup, &w.id()).await.since_start,
        DisplaysSinceStart::Unknown
    );
    assert!(record(&w).unwrap().seen.is_empty(), "and nothing is noted");
    w.sup.shutdown().await.unwrap();
}

/// What keeps the core from ending a changed server: a program in the prefix that no session
/// row shows (a tool another process runs, a game started from Valve's own window). The
/// prefix's own system processes and the server do not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn displays_a_program_in_the_prefix_reads_as_in_use_once_the_displays_changed() {
    let displays = Arc::new(SetDisplays::new(&[EXTERNAL, BUILTIN]));
    let w = World::with_displays(displays.clone()).await;
    let id = w.id();
    warm(&w).await;
    let program = w
        .sup
        .spawn(
            ProcessSpec {
                prefix: id.clone(),
                program: Script::hangs().program(),
                extra_env: EnvSet::new(),
                launch_model: LaunchModel::Plain,
                class: ProcClass::Game,
                qos: Qos::UserInitiated,
                log: wtm_testkit::fixtures::path(w.root().join("logs/program.log")),
                ready: ReadyProbe::None,
                ready_deadline: Millis::from_secs(10),
            },
            &w.io(),
        )
        .await
        .unwrap();
    assert!(
        !serving(&w.sup, &id).await.in_use,
        "not read while the displays are the same"
    );
    displays.set(&[BUILTIN]);
    let s = serving(&w.sup, &id).await;
    assert_eq!(s.since_start, DisplaysSinceStart::Changed);
    assert!(s.in_use, "a program runs in the prefix");
    assert!(!s.steam_client, "and it is not Steam's");
    SystemOs.signal_group(program.pid, Sig::Kill);
    SystemOs.signal(program.pid, Sig::Kill);
    eventually("the program is gone", WAIT, || !live(program.pid)).await;
    let s = serving(&w.sup, &id).await;
    assert_eq!(s.since_start, DisplaysSinceStart::Changed);
    assert!(!s.in_use, "the server alone is not a program");
    w.sup.shutdown().await.unwrap();
}
