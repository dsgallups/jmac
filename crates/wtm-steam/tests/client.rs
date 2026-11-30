//! `SteamClientHost` on fake Wine (T1, ARCHITECTURE §19; MILESTONES WP-1.8b tasks 2–4): the real
//! host, `DirectWineExec` over `fake-wine`, and a fake Steam client that fetches from our package
//! server and writes the logs and markers the real one writes.
//!
//! What runs for real here: the pre-fetch and content routing, the HTTP/1.1 server and its
//! prompt 404, `SteamSetup.exe` verification, prefix cloning, every Wine process through
//! `PrefixProcesses`, the log watching, the restart after the "wineserver died" signature (the
//! fake server is SIGKILLed under its clients, and the orphans print Wine's line), `steam.cfg`,
//! the three pin gates, `reg query` readiness, the stop and the sweep.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use support::{Build, FakeSteam, FakeSteamOptions, Login};
use wtm_model::{
    Digest, ErrorKind, InstalledRuntime, JobCx, PrefixId, PrefixRole, SteamClientHost,
    SteamClientState, SyncMode,
};
use wtm_steam::client::cfg::{ClientRecord, STEAM_CFG};
use wtm_steam::client::integrity::IntegrityPolicy;
use wtm_steam::client::probe::ServerProbe;
use wtm_steam::client::{
    ClientCatalog, ClientDeps, ClientTimings, ClonePrefixSource, FixedTemplate, ProvisionRequest,
    SetupSource, StartRequest, SteamClient,
};
use wtm_steam::health::{ClientSignatures, SteamFiles};
use wtm_steam::pkgserver::{HttpFetcher, PrefetchSources};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::{DirectWineExec, FakeWineBins, fixtures};

const BUILD: u32 = 4_242_000;

/// The fake server's state, as `wineserver -k` would find the real one.
struct FakeProbe;

impl ServerProbe for FakeProbe {
    fn server(&self, pfx: &Path) -> Option<u32> {
        wtm_testkit::direct::existing_server(pfx)
    }
}

/// A probe that always reports a running server (a long-running client in the contract harness).
struct AlwaysRunning;

impl ServerProbe for AlwaysRunning {
    fn server(&self, _pfx: &Path) -> Option<u32> {
        Some(1)
    }
}

/// The fake server's state, with the webhelpers a real client would have by then.
struct Webhelpers(Vec<&'static str>);

impl ServerProbe for Webhelpers {
    fn server(&self, pfx: &Path) -> Option<u32> {
        wtm_testkit::direct::existing_server(pfx)
    }

    fn webhelpers(&self, _pfx: &Path) -> Option<Vec<String>> {
        Some(self.0.iter().map(|l| (*l).to_owned()).collect())
    }
}

const HELPER: &str = "C:\\Tools\\Launcher.exe\\bin\\cef\\cef.win64\\steamwebhelper.exe";

fn line(rest: &str) -> &'static str {
    Box::leak(format!("{HELPER} -steamid=76561190000000000 {rest}").into_boxed_str())
}

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    rt: InstalledRuntime,
    exec: Arc<DirectWineExec>,
    source: Arc<ClonePrefixSource>,
    client: Arc<SteamClient>,
    deps: ClientDeps,
    /// The future Steam prefix's `pfx`.
    pfx: PathBuf,
}

fn bins() -> FakeWineBins {
    FakeWineBins::locate().unwrap_or_else(|e| panic!("fake wine binaries: {e:?}"))
}

impl Rig {
    fn new() -> Rig {
        Rig::with(Arc::new(FakeProbe), |_| {})
    }

    fn with(probe: Arc<dyn ServerProbe>, tweak: impl FnOnce(&mut ClientDeps)) -> Rig {
        let mut dir = tempfile::tempdir().unwrap();
        // WTM_STEAM_KEEP=1 keeps every rig's files for a post-mortem.
        if std::env::var_os("WTM_STEAM_KEEP").is_some() {
            dir.disable_cleanup(true);
            eprintln!("rig: {}", dir.path().display());
        }
        let root = dir.path().to_path_buf();
        let rt = fixtures::sikarugir(&root.join("data"));
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins()).unwrap();
        let exec = Arc::new(
            DirectWineExec::new(
                rt.clone(),
                fixtures::test_session(&root),
                root.join("logs/direct"),
            )
            .with_lock(LockPolicy::At(root.join("wine.lock"))),
        );
        // The template: a fake-Wine prefix whose script makes the installer take a moment and
        // the client run until it is stopped. Clones inherit it.
        let tmpl = root.join("tmpl/pfx");
        wtm_testkit::fakewine::init_prefix(&tmpl).unwrap();
        std::fs::create_dir_all(tmpl.join(".fake-wine")).unwrap();
        std::fs::write(
            tmpl.join(".fake-wine/script"),
            format!(
                "wintomac-SteamSetup-{}.exe sleep:150\nsteam.exe hang\n",
                std::process::id()
            ),
        )
        .unwrap();
        let id = PrefixId::scratch("steam", &rt.spec.artifact.sha8()).unwrap();
        let meta = fixtures::prefix_meta(id.clone(), PrefixRole::Scratch, &rt, SyncMode::Msync);
        let source = Arc::new(
            ClonePrefixSource::new(
                meta,
                rt.clone(),
                &root.join("data/prefixes"),
                Arc::new(FixedTemplate(tmpl)),
            )
            .unwrap(),
        );
        let build = Build::new(BUILD);
        build.write_preferred(&root.join("seed"));
        let setup = root.join("SteamSetup.exe");
        std::fs::write(&setup, b"MZ fake SteamSetup").unwrap();
        let mut deps = ClientDeps {
            procs: exec.clone(),
            prefixes: source.clone(),
            catalog: ClientCatalog {
                pinned: BUILD,
                manifests: [(BUILD, build.text.clone())].into_iter().collect(),
                cef_flags: vec![
                    "-cef-disable-gpu".into(),
                    "-cef-disable-gpu-compositing".into(),
                    "-no-cef-sandbox".into(),
                ],
                env: [("LC_ALL".to_owned(), "en_US.UTF-8".to_owned())]
                    .into_iter()
                    .collect(),
                signatures: ClientSignatures::builtin(),
            },
            setup: SetupSource {
                sha256: support::sha(b"MZ fake SteamSetup"),
                size: 18,
                path: setup,
            },
            pkgcache: root.join("data/steam/pkgcache"),
            prefetch: PrefetchSources {
                seeds: vec![root.join("seed")],
                cdn: None,
                fetcher: Arc::new(HttpFetcher::new().unwrap()),
            },
            logs: root.join("data/logs/steam-client"),
            probe,
            integrity: IntegrityPolicy::AllowUnreceipted,
            bootstrap_space: None,
            timings: ClientTimings {
                setup: Duration::from_secs(30),
                login_grace: Duration::from_millis(400),
                // Well past the fake's auto-login (`support::AUTO_LOGIN_DELAY`), short of its slow
                // one (`support::SLOW_LOGIN_DELAY`), which `login_progress` waits out.
                auto_login: Duration::from_secs(3),
                login_progress: Duration::from_secs(8),
                stop: Duration::from_secs(15),
                shutdown_grace: Duration::from_secs(3),
                poll: Duration::from_millis(50),
                reg_poll: Duration::from_millis(250),
                ready: Duration::from_secs(10),
                login_wait: Duration::from_secs(10),
                tool: Duration::from_secs(10),
                webhelper: Duration::from_millis(500),
            },
        };
        tweak(&mut deps);
        let client = Arc::new(SteamClient::new(deps.clone()));
        let pfx = source.dir().join("pfx");
        Rig {
            _dir: dir,
            root,
            rt,
            exec,
            source,
            client,
            deps,
            pfx,
        }
    }

    fn steam(&self, opts: FakeSteamOptions) -> FakeSteam {
        FakeSteam::start(&self.pfx, opts)
    }

    fn files(&self) -> SteamFiles {
        SteamFiles::new(&self.pfx)
    }

    fn req(&self) -> ProvisionRequest {
        ProvisionRequest {
            pin: None,
            timeout: Some(Duration::from_secs(30)),
        }
    }

    /// Nothing of ours is left: no live fake client, no server, and the exec's sweep is clean.
    async fn assert_quiet(&self) {
        let state = wtm_testkit::fakewine::StateDir::new(&self.pfx);
        assert!(
            state.live_clients().is_empty(),
            "{:?}",
            state.live_clients()
        );
        assert!(state.live_server().is_none());
        assert_eq!(self.exec.live_processes(&self.client.prefix_id()), 0);
        self.exec.drain().await.expect("no leaked process");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_fresh_reaches_login_required_and_holds_the_pin() {
    let rig = Rig::new();
    assert_eq!(
        rig.client.status().await.unwrap().state,
        SteamClientState::Absent
    );
    let steam = rig.steam(FakeSteamOptions::default());
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert_eq!(r.reached.key(), "login_required");
    assert!(r.fresh);
    assert_eq!(r.restarts, 0);
    assert_eq!(r.build, BUILD);
    assert_eq!((r.prefetch.seeded, r.prefetch.downloaded), (3, 0));
    // The fake bootstrapper got its 404 for win32, the manifest, and every package from us.
    assert!(
        steam
            .events()
            .contains(&"override win32=404 packages=4/4".to_owned()),
        "{:?}",
        steam.events()
    );
    assert_eq!(steam.count("setup"), 1);
    assert!(
        r.server.not_found_paths.contains("/steam_client_win32"),
        "{:?}",
        r.server
    );
    assert_eq!(r.server.manifest_requests, 1);
    assert_eq!(
        r.server.packages_served.len(),
        4,
        "the alias name was requested too"
    );
    // The three WP-0R.4 gates, steam.cfg, and the record.
    assert!(r.evidence.holds(BUILD), "{:?}", r.evidence);
    let files = rig.files();
    assert_eq!(
        std::fs::read(files.steam_cfg()).unwrap(),
        STEAM_CFG.as_bytes()
    );
    assert_eq!(files.installed_build(), Some(BUILD));
    let rec = ClientRecord::read(rig.source.dir());
    assert!(rec.provisioned && rec.broken.is_none() && rec.build == Some(BUILD));
    // The client was stopped: status says stopped and provisioned.
    let s = rig.client.status().await.unwrap();
    assert_eq!(s.state, SteamClientState::Stopped);
    assert!(s.provisioned && !s.running);
    assert_eq!(s.build, Some(BUILD));
    assert_eq!(
        s.prefix.as_str(),
        format!("s-steam-{}", rig.rt.spec.artifact.sha8())
    );
    // The catalog env and the CEF flags reached the client; never -cef-enable-debugging.
    let log = std::fs::read_to_string(&r.client_log).unwrap_or_default();
    assert!(!log.contains("-cef-enable-debugging"));
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_restarts_once_after_the_wineserver_died() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions {
        kill_server_first_start: true,
        ..FakeSteamOptions::default()
    });
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(r.restarts, 1, "{:?}", steam.events());
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert_eq!(steam.count("killed-server"), 1);
    assert_eq!(steam.count("start"), 1, "one more start after the crash");
    // The restart used the same override and server: one manifest request in all.
    assert_eq!(r.server.manifest_requests, 1);
    assert!(
        ClientRecord::read(rig.source.dir()).broken.is_none(),
        "a good run clears it"
    );
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_restarts_once_after_a_silent_crash() {
    // The client and its wineserver vanish without a signature (WINEDEBUG=-all): one restart.
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions {
        kill_all_first_start: true,
        ..FakeSteamOptions::default()
    });
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(r.restarts, 1, "{:?}", steam.events());
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert_eq!(steam.count("killed-all"), 1);
    assert!(ClientRecord::read(rig.source.dir()).broken.is_none());
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_gives_up_after_a_second_failure() {
    let rig = Rig::new();
    // The first start loses its wineserver; the restart's webhelper hangs (§7.6 "Steam client
    // crash"). One restart only, then the client is broken.
    let steam = rig.steam(FakeSteamOptions {
        kill_server_first_start: true,
        login: Login::Nothing,
        ..FakeSteamOptions::default()
    });
    let pfx = rig.pfx.clone();
    let hang = std::thread::spawn(move || {
        let steam = pfx.join("drive_c/Program Files (x86)/Steam");
        let t0 = std::time::Instant::now();
        while t0.elapsed() < Duration::from_secs(20) {
            if steam.join("package/steam_client_win64.installed").exists() {
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(steam.join("logs/webhelper.txt"))
                    .unwrap();
                use std::io::Write as _;
                writeln!(f, "[2026-11-02 10:00:01] killing unresponsive browser").unwrap();
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    });
    let e = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(hang.join().unwrap(), "{:?}", steam.events());
    assert!(e.message.contains("failed twice"), "{e:?}");
    assert!(e.message.contains("steam-webhelper-unresponsive"), "{e:?}");
    assert_eq!(steam.count("killed-server"), 1);
    let s = rig.client.status().await.unwrap();
    assert_eq!(s.state, SteamClientState::Broken);
    assert!(!rig.files().steam_cfg().exists());
    let rec = ClientRecord::read(rig.source.dir());
    assert_eq!(rec.broken.as_deref(), Some("steam-webhelper-unresponsive"));
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_refuses_a_pin_that_fell_back_to_valve() {
    let rig = Rig::new();
    let _steam = rig.steam(FakeSteamOptions {
        honour_override: false,
        ..FakeSteamOptions::default()
    });
    let e = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(e.message.contains("did not hold"), "{e:?}");
    assert!(e.message.contains("live manifest from Valve"), "{e:?}");
    assert!(
        !rig.files().steam_cfg().exists(),
        "steam.cfg only after the gates pass"
    );
    assert_eq!(
        rig.client.status().await.unwrap().state,
        SteamClientState::Broken
    );
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_passes_when_the_webhelper_has_the_switch() {
    let rig = Rig::with(
        Arc::new(Webhelpers(vec![
            line("-cachedir=C:\\x --in-process-gpu"),
            line("--type=renderer"),
        ])),
        |_| {},
    );
    let steam = rig.steam(FakeSteamOptions::default());
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert_eq!(r.restarts, 0);
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_fails_loudly_when_the_switch_stops_reaching_the_webhelper() {
    // Near misses: the CEF flag and a child process's copy are not the switch on the browser.
    let rig = Rig::with(
        Arc::new(Webhelpers(vec![
            line("-cef-in-process-gpu"),
            line("--type=renderer --in-process-gpu"),
        ])),
        |_| {},
    );
    let steam = rig.steam(FakeSteamOptions::default());
    let e = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(
        e.message.contains("webhelper-without-in-process-gpu"),
        "{e:?}"
    );
    assert!(e.message.contains(HELPER), "names the exe: {e:?}");
    assert!(
        !e.message.contains("76561190000000000"),
        "never the arguments: {e:?}"
    );
    assert_eq!(
        ClientRecord::read(rig.source.dir()).broken.as_deref(),
        Some("webhelper-without-in-process-gpu")
    );
    assert_eq!(
        steam.count("start"),
        1,
        "no restart: it would come up the same"
    );
    assert!(!rig.files().steam_cfg().is_file(), "the bootstrap failed");
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_start_fails_loudly_and_stops_a_client_without_the_switch() {
    let good = Arc::new(Webhelpers(vec![line("--in-process-gpu")]));
    let rig = Rig::with(good, |_| {});
    let _steam = rig.steam(FakeSteamOptions {
        login: Login::LoggedOn,
        ..FakeSteamOptions::default()
    });
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    let mut deps = rig.deps.clone();
    deps.probe = Arc::new(Webhelpers(vec![line("-silent")]));
    let client = SteamClient::new(deps);
    let e = client
        .start(
            &StartRequest {
                show: false,
                timeout: Some(Duration::from_secs(10)),
            },
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(
        e.message.contains("webhelper-without-in-process-gpu"),
        "{e:?}"
    );
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_ready_is_held_until_a_webhelper_is_there_to_check() {
    // No browser process yet: the run reaches its goal, waits the bounded while, and passes.
    let rig = Rig::with(Arc::new(Webhelpers(vec![line("--type=renderer")])), |_| {});
    let steam = rig.steam(FakeSteamOptions::default());
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_refuses_a_tampered_installer_and_unknown_builds() {
    let rig = Rig::with(Arc::new(FakeProbe), |d| {
        d.setup.sha256 = Digest([7; 32]);
    });
    let _steam = rig.steam(FakeSteamOptions::default());
    let e = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(e.message.contains("does not match the pinned"), "{e:?}");
    assert!(!rig.files().installed(), "nothing ran");
    let e = rig
        .client
        .provision(
            &ProvisionRequest {
                pin: Some(1),
                timeout: None,
            },
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput, "{e:?}");
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_refuses_without_space_and_creates_nothing() {
    // §5 "Storage": a bootstrap declares its estimate; free space minus it must keep the reserve.
    let rig = Rig::with(Arc::new(FakeProbe), |d| {
        d.bootstrap_space = Some(u64::MAX / 4);
    });
    let e = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoSpace, "{e:?}");
    assert!(e.space.is_some(), "both numbers are reported: {e:?}");
    assert!(!rig.source.dir().exists(), "no prefix was created");
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_times_out_and_is_cancellable_leaving_nothing() {
    let rig = Rig::new();
    let _steam = rig.steam(FakeSteamOptions {
        login: Login::Nothing,
        ..FakeSteamOptions::default()
    });
    let e = rig
        .client
        .provision(
            &ProvisionRequest {
                pin: None,
                timeout: Some(Duration::from_secs(3)),
            },
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Timeout, "{e:?}");
    rig.assert_quiet().await;
    // Cancellation mid-run.
    let cx = JobCx::detached();
    let c = rig.client.clone();
    let cx2 = cx.clone();
    let req = rig.req();
    let task = tokio::spawn(async move { c.provision(&req, &cx2).await });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    cx.cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    rig.assert_quiet().await;
}

/// Makes every `reg` in the rig's prefix hang (fake Wine's per-program script), or stops that.
fn hang_reg(rig: &Rig, on: bool) {
    let path = rig.pfx.join(".fake-wine/script");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<&str> = text.lines().filter(|l| *l != "reg hang").collect();
    if on {
        lines.push("reg hang");
    }
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
}

/// Waits (bounded) until `f` holds.
async fn until(what: &str, bound: Duration, f: impl Fn() -> bool) {
    let t0 = std::time::Instant::now();
    while !f() {
        assert!(t0.elapsed() < bound, "{what}: not within {bound:?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A tool bound well above every bound the cancel must beat here.
fn slow_tools(d: &mut ClientDeps) {
    d.timings.tool = Duration::from_secs(20);
}

/// Decision 25 (b), finding 24 (review of the plan): the app's quit cancels a client start of its
/// own and waits a bounded while for it to stop the client it started. The start asks the registry
/// for `ActiveUser` with a `reg query` bounded by `tool` (30 s in the product, 20 s here), and a
/// hung one held the cancel up until its bound, longer than the quit waits. The start now sees the
/// cancel at once, kills the client it started (`RunEnd::Cancelled`: no restart, not marked
/// broken) and leaves nothing.
#[tokio::test(flavor = "multi_thread")]
async fn client_start_cancelled_in_a_hung_registry_query_stops_its_client_at_once() {
    let rig = Rig::with(Arc::new(FakeProbe), slow_tools);
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    // This run's client never logs on, and its readiness queries hang once it runs.
    steam.set_login(Login::Nothing);
    let cx = JobCx::detached();
    let (c, cx2) = (rig.client.clone(), cx.clone());
    let task = tokio::spawn(async move {
        let req = StartRequest {
            timeout: Some(Duration::from_secs(60)),
            ..Default::default()
        };
        c.start(&req, &cx2).await
    });
    until("the client started", Duration::from_secs(20), || {
        steam.count("start silent=true") == 1
    })
    .await;
    hang_reg(&rig, true);
    // A query is under way by now (one every 250 ms), and hangs.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let t0 = std::time::Instant::now();
    cx.cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(40), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    let took = t0.elapsed();
    assert!(e.is_cancellation(), "{e:?}");
    assert!(
        took < Duration::from_secs(8),
        "the cancel waited for the hung query: {took:?}"
    );
    hang_reg(&rig, false);
    assert_eq!(steam.count("start silent=true"), 1, "no restart");
    assert_eq!(ClientRecord::read(rig.source.dir()).broken, None);
    assert!(!rig.client.status().await.unwrap().running);
    rig.assert_quiet().await;
}

/// The same for a start that finds a client running that it did not start (`start`'s wait for
/// readiness, and `ensure_ready`'s look before it): a hung registry query no longer holds the
/// cancel up, and the client, not theirs to stop, keeps running.
#[tokio::test(flavor = "multi_thread")]
async fn client_starts_that_find_a_client_running_see_a_cancel_in_a_hung_registry_query() {
    let rig = Rig::with(Arc::new(FakeProbe), slow_tools);
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::Nothing);
    // The start that owns the client, still waiting for a logon.
    let owner = JobCx::detached();
    let (c, cx2) = (rig.client.clone(), owner.clone());
    let owning = tokio::spawn(async move {
        let req = StartRequest {
            timeout: Some(Duration::from_secs(90)),
            ..Default::default()
        };
        c.start(&req, &cx2).await
    });
    until("the client started", Duration::from_secs(20), || {
        steam.count("start silent=true") == 1
    })
    .await;
    hang_reg(&rig, true);
    for ensure in [false, true] {
        // Another instance (another `ProductHost`, as each gate host builds its own).
        let other = Arc::new(SteamClient::new(rig.deps.clone()));
        let cx = JobCx::detached();
        let cx2 = cx.clone();
        let task = tokio::spawn(async move {
            if ensure {
                other.ensure_ready(false, &cx2).await
            } else {
                other
                    .start(&StartRequest::default(), &cx2)
                    .await
                    .map(|_| ())
            }
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        let t0 = std::time::Instant::now();
        cx.cancel.cancel();
        let e = tokio::time::timeout(Duration::from_secs(40), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        let took = t0.elapsed();
        assert!(e.is_cancellation(), "ensure_ready={ensure}: {e:?}");
        assert!(
            took < Duration::from_secs(5),
            "ensure_ready={ensure}: the cancel waited for the hung query: {took:?}"
        );
        assert!(
            wtm_testkit::direct::existing_server(&rig.pfx).is_some(),
            "not theirs to stop"
        );
    }
    assert_eq!(steam.count("start silent=true"), 1, "no second instance");
    owner.cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(40), owning)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    hang_reg(&rig, false);
    // The hung queries of the starts that went end at their bound.
    until("the hung queries ended", Duration::from_secs(30), || {
        wtm_testkit::fakewine::StateDir::new(&rig.pfx)
            .live_clients()
            .is_empty()
    })
    .await;
    rig.assert_quiet().await;
}

/// Decision 25 (b), plan step 3: `steam.exe -shutdown` keeps its whole bound and Steam its whole
/// grace, but one registry query inside the grace no longer runs for `tool` (30 s) beyond it, so a
/// stop takes at most about tool + grace + the kill + `stop` (75 s and the kill in the product),
/// within what the app's quit waits.
#[tokio::test(flavor = "multi_thread")]
async fn client_stop_grace_query_is_bounded_by_the_grace_left() {
    let rig = Rig::with(Arc::new(FakeProbe), slow_tools);
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::LoggedOn);
    let s = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    hang_reg(&rig, true);
    let t0 = std::time::Instant::now();
    let s = rig.client.stop(&JobCx::detached()).await.unwrap();
    let took = t0.elapsed();
    assert_eq!(s.state, SteamClientState::Stopped);
    assert_eq!(steam.count("shutdown"), 1, "Steam was asked to quit first");
    // The grace is 3 s here and `tool` 20 s.
    assert!(
        took >= rig.deps.timings.shutdown_grace,
        "the grace was cut short: {took:?}"
    );
    assert!(
        took < Duration::from_secs(12),
        "a hung query stretched the grace: {took:?}"
    );
    hang_reg(&rig, false);
    rig.assert_quiet().await;
}

/// A stop for a display change (ARCHITECTURE §7.2 "Displays") gives Steam a longer grace to quit
/// by itself (it may still upload a game's saves), and falls back to the usual one once the
/// process's quit cuts it.
#[tokio::test(flavor = "multi_thread")]
async fn client_stop_with_grace_waits_longer_until_it_is_cut() {
    let rig = Rig::with(Arc::new(FakeProbe), slow_tools);
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::LoggedOn);
    let grace = rig.deps.timings.shutdown_grace;
    let longer = grace * 3;
    for cut_after in [None, Some(Duration::from_millis(500))] {
        let s = rig
            .client
            .start(&StartRequest::default(), &JobCx::detached())
            .await
            .unwrap();
        assert_eq!(s.state, SteamClientState::Ready);
        // Steam never says it quit: the whole grace runs.
        hang_reg(&rig, true);
        let cut = wtm_model::CancellationToken::new();
        if let Some(after) = cut_after {
            let c = cut.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                c.cancel();
            });
        }
        let t0 = std::time::Instant::now();
        let s = rig
            .client
            .stop_with_grace(longer, &cut, &JobCx::detached())
            .await
            .unwrap();
        let took = t0.elapsed();
        assert_eq!(s.state, SteamClientState::Stopped);
        match cut_after {
            None => assert!(took >= longer, "the longer grace was cut short: {took:?}"),
            Some(_) => {
                assert!(took >= grace, "the usual grace was cut short: {took:?}");
                assert!(
                    took < longer,
                    "a cut stop still ran the longer grace: {took:?}"
                );
            }
        }
        hang_reg(&rig, false);
    }
    rig.assert_quiet().await;
}

/// C2 of 2026-11-21: an unclean client exit left `ActiveProcess\ActiveUser` non-zero, and the next
/// cold start passed the readiness gate on that value 0.8 s after `steam.exe` started, before the
/// client had logged on. A start on a prefix no server serves clears it first, so readiness comes
/// only from this run's client.
#[tokio::test(flavor = "multi_thread")]
async fn client_start_ignores_an_active_user_left_by_an_unclean_exit() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::LoggedOn);
    let s = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    rig.client.stop(&JobCx::detached()).await.unwrap();
    // A kill that did not shut the client down cleanly: the value stays behind.
    support::set_active_user(&rig.pfx, 0x0a1b_2c3d);
    assert!(
        support::active_user(&rig.pfx).is_some_and(|v| v != 0),
        "precondition: a stale ActiveUser is in the registry"
    );
    // This run's client never logs on.
    steam.set_login(Login::Nothing);
    let e = rig
        .client
        .start(
            &StartRequest {
                timeout: Some(Duration::from_secs(3)),
                ..Default::default()
            },
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Timeout, "{e:?}");
    assert_eq!(
        support::active_user(&rig.pfx),
        Some(0),
        "the cold start cleared the stale value"
    );
    assert!(!rig.client.status().await.unwrap().running);
    rig.assert_quiet().await;
    // A real logon still gets through: the cleared value does not hold up the next start.
    steam.set_login(Login::LoggedOn);
    let s = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    rig.client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_start_after_provision_drops_the_override() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    // Without a login, a -silent start needs the user, and the client is stopped again.
    let e = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    assert!(steam.events().contains(&"start silent=true".to_owned()));
    assert!(
        steam.events().contains(&"no-override".to_owned()),
        "later starts run without -overridepackageurl: {:?}",
        steam.events()
    );
    let e = rig.files().evidence();
    assert!(
        e.last_session_suppressed,
        "steam.cfg suppressed the update: {e:?}"
    );
    assert!(e.holds(BUILD));
    assert!(!rig.client.status().await.unwrap().running);
    // A remembered login: ready, and the client keeps running until stopped.
    steam.set_login(Login::LoggedOn);
    let s = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    assert!(s.running);
    assert_eq!(rig.client.state().await, SteamClientState::Ready);
    rig.client
        .ensure_ready(false, &JobCx::detached())
        .await
        .unwrap();
    // Another process's view (no run of its own): the registry says ready, and `start` joins the
    // running client instead of starting a second one.
    let other = SteamClient::new(rig.deps.clone());
    assert_eq!(other.status().await.unwrap().state, SteamClientState::Ready);
    let starts = steam.count("start");
    let s = other
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    assert_eq!(steam.count("start"), starts, "no second instance");
    // `show` hands over to the running client.
    rig.client.show(None, &JobCx::detached()).await.unwrap();
    assert_eq!(steam.count("show"), 1);
    // `stop`: -shutdown first, then everything is gone.
    let s = rig.client.stop(&JobCx::detached()).await.unwrap();
    assert_eq!(s.state, SteamClientState::Stopped);
    assert_eq!(steam.count("shutdown"), 1);
    // Stopping a stopped client is fine.
    rig.client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// M4.5, 2026-11-28: the current client shows its login window for about a second while a
/// remembered login logs on (the dev prefix: `WasHidden 0` at 14:32:22, `[Logged On` at
/// 14:32:23). A `-silent` start ended at the window, and the game page said the Windows Steam app
/// needed a sign-in while Valve's window showed the user's library. The window now waits for the
/// user only once it stays up without a logon: the start is ready and keeps the client, another
/// view of it is not "needs login" though the window's last line still says shown, and a
/// verification run (provisioning again) reaches ready too.
#[tokio::test(flavor = "multi_thread")]
async fn client_start_is_ready_when_a_remembered_login_shows_the_login_window() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::Remembered);
    let t0 = std::time::Instant::now();
    let s = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("start: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(s.state, SteamClientState::Ready);
    assert!(s.running);
    assert!(
        t0.elapsed() >= support::AUTO_LOGIN_DELAY,
        "ready only once the client logged on"
    );
    assert_eq!(steam.count("start silent=true"), 1, "no restart");
    let web = std::fs::read_to_string(rig.files().log("webhelper.txt")).unwrap();
    assert!(
        wtm_steam::health::login_window_visible(&web),
        "precondition: the window's last line says shown"
    );
    // A view without a run of its own: the live registry says ready, and the files alone (Wine
    // has not saved `user.reg` here) say the client is on its way, not at Valve's window.
    let other = SteamClient::new(rig.deps.clone());
    assert_eq!(other.status().await.unwrap().state, SteamClientState::Ready);
    assert_eq!(other.state().await, SteamClientState::Starting);
    rig.client.stop(&JobCx::detached()).await.unwrap();
    // Provisioning a provisioned prefix runs to the window or a logged-on client.
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.reached, SteamClientState::Ready);
    assert!(!r.status.running, "a verification run stops its client");
    rig.assert_quiet().await;
}

/// A login window that stays up without a logon still needs the user: a client that says it
/// waits for credentials (a signed-out one) at once, and one that logs no login step after the
/// window once `auto_login` has run out. The start stops the client and asks for the sign-in
/// either way.
#[tokio::test(flavor = "multi_thread")]
async fn client_start_needs_the_user_when_the_login_window_stays_up() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::WindowStays);
    let t0 = std::time::Instant::now();
    let e = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    assert!(e.message.contains("sign in"), "{e:?}");
    assert!(
        t0.elapsed() >= rig.deps.timings.auto_login,
        "the grace was waited out: {:?}",
        t0.elapsed()
    );
    assert!(!rig.client.status().await.unwrap().running);
    // Signed out: the client says it waits for credentials.
    steam.set_login(Login::Window);
    let e = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    assert!(!rig.client.status().await.unwrap().running);
    assert_eq!(steam.count("start silent=true"), 2, "no restart");
    rig.assert_quiet().await;
}

/// Review fix, M4.5: a remembered login can stay behind a visible login window for longer than
/// `auto_login` (the dev prefix, 2026-11-22: 21-22 s from the window to `[Logged On`, 20 s of it
/// waiting for the network; 2026-11-28: a `-silent` start's window visible from the
/// `WaitingForNetwork` second). While the client's last login step says the login is on its way,
/// the window does not wait for the user: a `-silent` start is ready once the client logs on,
/// and so is a verification run (provisioning a provisioned prefix, `Goal::LoginWindow`).
#[tokio::test(flavor = "multi_thread")]
async fn client_start_is_ready_after_a_slow_remembered_login_behind_the_login_window() {
    let rig = Rig::new();
    let t = &rig.deps.timings;
    assert!(
        support::SLOW_LOGIN_DELAY > t.auto_login && support::SLOW_LOGIN_DELAY < t.login_progress,
        "precondition: the slow login outlasts the grace of a window with no login step"
    );
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::RememberedSlow);
    let t0 = std::time::Instant::now();
    let s = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("start: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(s.state, SteamClientState::Ready);
    assert!(s.running);
    assert!(
        t0.elapsed() >= support::SLOW_LOGIN_DELAY,
        "ready only once the client logged on: {:?}",
        t0.elapsed()
    );
    assert_eq!(steam.count("start silent=true"), 1, "no restart");
    rig.client.stop(&JobCx::detached()).await.unwrap();
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.reached, SteamClientState::Ready);
    assert!(!r.status.running, "a verification run stops its client");
    rig.assert_quiet().await;
}

/// The state of a running client this process did not start, from files (`state()`: no Wine):
/// Valve's window's last line says shown long after an auto-login, since the client never writes
/// it hidden again. With `ActiveUser != 0` saved the client is ready; without it, a logon logged
/// after the window means the client is on its way, not at the window; a window shown after the
/// last logon (signed out) still needs the user, unless a login step after it says a remembered
/// login is on its way.
#[tokio::test(flavor = "multi_thread")]
async fn client_state_of_a_running_client_reads_a_stale_login_window_as_gone() {
    let shown = "[2026-11-28 14:32:22] SP DesktopLoginWindow_uid0-'about:blan': WasHidden 1: (0, 0) 700x440\n\
                 [2026-11-28 14:32:22] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0) 700x440\n";
    let conn = "[2026-11-28 14:32:23] [Logged On, 0, 0] [U:1:1234] LogOnResponse() received OK\n";
    let ui = "[2026-11-28 14:32:22] Client version: 4242000\n\
              [2026-11-28 14:32:24] [ None ] SetLoginState: Success - OK\n";
    let logs = |rig: &Rig, web: &str| {
        let f = rig.files();
        std::fs::create_dir_all(f.logs()).unwrap();
        std::fs::write(f.log("webhelper.txt"), web).unwrap();
        std::fs::write(f.log("connection_log.txt"), conn).unwrap();
        std::fs::write(f.log("steamui_login.txt"), ui).unwrap();
    };
    let saved = Rig::with(Arc::new(AlwaysRunning), |_| {});
    provisioned_on_disk(&saved, true);
    logs(&saved, shown);
    assert_eq!(saved.client.state().await, SteamClientState::Ready);

    let unsaved = Rig::with(Arc::new(AlwaysRunning), |_| {});
    provisioned_on_disk(&unsaved, false);
    logs(&unsaved, shown);
    assert_eq!(unsaved.client.state().await, SteamClientState::Starting);
    // Signed out later: the window shows again after the logon.
    let again = format!(
        "{shown}[2026-11-28 14:40:00] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0) 700x440\n"
    );
    logs(&unsaved, &again);
    assert_eq!(unsaved.client.state().await, SteamClientState::NeedsLogin);
    // The next start's remembered login, waiting for the network behind that window.
    let ui_log = unsaved.files().log("steamui_login.txt");
    std::fs::write(
        &ui_log,
        format!(
            "{ui}[2026-11-28 14:40:00] Client version: 4242000\n\
             [2026-11-28 14:40:00] [ None ] SetLoginState: WaitingForNetwork - OK\n"
        ),
    )
    .unwrap();
    assert_eq!(unsaved.client.state().await, SteamClientState::Starting);
    // Its login failed: the client asks for credentials.
    std::fs::write(
        &ui_log,
        format!(
            "{ui}[2026-11-28 14:40:00] [ None ] SetLoginState: WaitingForNetwork - OK\n\
             [2026-11-28 14:40:20] [ None ] SetLoginState: WaitingForCredentials - OK\n"
        ),
    )
    .unwrap();
    assert_eq!(unsaved.client.state().await, SteamClientState::NeedsLogin);
}

/// The review of fix/m45-steam-autologin, item 2: the UI reduces `ClientState`, so a "needs
/// login" a status read earlier stayed up after a Play that found the client ready already
/// (`ensure_ready`'s read before a start) or joined a client someone else started (`start`), since
/// neither said so. Every path that finds the client ready now records it and says so, once per
/// host: a second look by the same host says nothing more.
#[tokio::test(flavor = "multi_thread")]
async fn client_ready_is_said_once_by_whatever_found_it() {
    use wtm_model::{CancellationToken, CoreEvent, ProgressSink, SteamEvent};
    // A running client that is logged on (as Wine last saved the registry), started elsewhere.
    let rig = Rig::with(Arc::new(AlwaysRunning), |_| {});
    provisioned_on_disk(&rig, true);
    let sink = wtm_testkit::fakes::RecordingSink::new();
    let cx = JobCx::new(CancellationToken::new(), ProgressSink::null(), sink.clone());
    let readies = || {
        sink.events()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    CoreEvent::Steam(SteamEvent::ClientState {
                        state: SteamClientState::Ready
                    })
                )
            })
            .count()
    };
    // A Play's gate: ready at its first read, no start.
    rig.client.ensure_ready(false, &cx).await.unwrap();
    assert_eq!(readies(), 1, "the read before a start says ready");
    rig.client.ensure_ready(false, &cx).await.unwrap();
    assert_eq!(readies(), 1, "once");
    // Another host's start joins the running client.
    let other = SteamClient::new(rig.deps.clone());
    let s = other.start(&StartRequest::default(), &cx).await.unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    assert_eq!(
        readies(),
        2,
        "a start that joins a running client says ready"
    );
    other.start(&StartRequest::default(), &cx).await.unwrap();
    other.ensure_ready(false, &cx).await.unwrap();
    assert_eq!(readies(), 2, "once");
    assert_eq!(other.state().await, SteamClientState::Ready);
    assert_eq!(sink.len(), readies(), "nothing else: {:?}", sink.events());
}

#[tokio::test(flavor = "multi_thread")]
async fn client_start_refuses_an_unprovisioned_prefix_and_a_damaged_runtime() {
    let rig = Rig::with(Arc::new(FakeProbe), |d| {
        d.integrity = IntegrityPolicy::RequireReceipt;
    });
    let e = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    let e = rig
        .client
        .ensure_ready(false, &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    // The fake runtime has no receipt: the product policy refuses to start Steam on it.
    let _steam = rig.steam(FakeSteamOptions::default());
    let e = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(e.message.contains("no receipt"), "{e:?}");
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_provision_again_verifies_and_rebuild_starts_fresh() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    // Provisioning a provisioned prefix: a verification start without the override.
    let r = rig
        .client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    assert!(!r.fresh);
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert_eq!(
        r.server.requests, 0,
        "no package server for a verification run"
    );
    assert_eq!(steam.count("setup"), 1);
    // A build the catalog has no manifest for is refused.
    let e = rig
        .client
        .provision(
            &ProvisionRequest {
                pin: Some(1),
                timeout: None,
            },
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    // Rebuild: a fresh prefix and a fresh install, game files elsewhere untouched.
    let marker = rig.pfx.join("drive_c/users/marker");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, b"x").unwrap();
    let library = rig
        .root
        .join("data/steam/library/SteamLibrary/steamapps/common/Game/game.exe");
    std::fs::create_dir_all(library.parent().unwrap()).unwrap();
    std::fs::write(&library, b"MZ").unwrap();
    let r = rig
        .client
        .rebuild(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    assert!(r.fresh);
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert!(!marker.exists(), "the prefix was rebuilt");
    assert!(library.exists(), "game files are never touched");
    assert_eq!(steam.count("setup"), 2);
    rig.assert_quiet().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_repair_reruns_the_pinned_bootstrap() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    let files = rig.files();
    // Damage: the client's install manifest is gone and steam.cfg was deleted.
    std::fs::remove_file(files.installed_marker()).unwrap();
    std::fs::remove_file(files.steam_cfg()).unwrap();
    assert!(!rig.client.status().await.unwrap().provisioned);
    let r = rig
        .client
        .repair(&rig.req(), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("repair: {e:?}\nfake steam: {:?}", steam.events()));
    assert!(!r.fresh);
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    assert_eq!(
        r.server.manifest_requests, 1,
        "re-bootstrapped from our server"
    );
    assert_eq!(steam.count("setup"), 1, "no reinstall");
    assert!(rig.client.status().await.unwrap().provisioned);
    assert_eq!(
        std::fs::read(files.steam_cfg()).unwrap(),
        STEAM_CFG.as_bytes()
    );
    // Repair without a prefix is NotFound.
    let empty = Rig::new();
    let e = empty
        .client
        .repair(&empty.req(), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    rig.assert_quiet().await;
}

// ---------------------------------------------------------------------------------------------
// the SteamClientHost contract suite (WP-0.4) on the real host

/// `ready()`: a provisioned prefix whose running client is logged on (as Wine last saved the
/// registry); `needs_login()`: a provisioned, stopped prefix whose user never logged in.
struct HostHarness {
    ready: Rig,
    needs: Rig,
    _steam: FakeSteam,
}

impl HostHarness {
    fn new() -> HostHarness {
        let ready = Rig::with(Arc::new(AlwaysRunning), |_| {});
        provisioned_on_disk(&ready, true);
        let needs = Rig::new();
        provisioned_on_disk(&needs, false);
        let steam = needs.steam(FakeSteamOptions::default());
        HostHarness {
            ready,
            needs,
            _steam: steam,
        }
    }
}

/// Lays out a provisioned Steam prefix without running anything.
fn provisioned_on_disk(rig: &Rig, logged_on: bool) {
    let source = rig.source.clone();
    let cp = futures_block(async move {
        use wtm_steam::client::prefix::SteamPrefixSource as _;
        source.create(&JobCx::detached()).await.unwrap()
    });
    let files = SteamFiles::new(cp.prefix.pfx.as_path());
    std::fs::create_dir_all(files.dir().join("package")).unwrap();
    std::fs::write(files.dir().join("Steam.exe"), b"MZ").unwrap();
    std::fs::write(
        files.installed_manifest(),
        format!("\"win64\"\n{{\n\t\"version\"\t\t\"{BUILD}\"\n}}\n"),
    )
    .unwrap();
    std::fs::write(files.installed_marker(), b"x").unwrap();
    std::fs::write(files.steam_cfg(), STEAM_CFG).unwrap();
    ClientRecord {
        schema: ClientRecord::SCHEMA,
        build: Some(BUILD),
        provisioned: true,
        broken: None,
    }
    .write(rig.source.dir())
    .unwrap();
    if logged_on {
        let reg = cp.prefix.pfx.as_path().join("user.reg");
        let mut text = std::fs::read_to_string(&reg).unwrap_or_default();
        text.push_str(
            "\n[Software\\\\Valve\\\\Steam\\\\ActiveProcess] 1793590622\n\"ActiveUser\"=dword:0a1b2c3d\n\"pid\"=dword:000001e4\n",
        );
        std::fs::write(&reg, text).unwrap();
    }
}

fn futures_block<F>(f: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    // The harness is built inside the suite's runtime; run the setup on a fresh one.
    std::thread::scope(|s| {
        s.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(f)
        })
        .join()
        .unwrap()
    })
}

impl wtm_testkit::contract::steam_client_host::SteamClientHostHarness for HostHarness {
    fn ready(&self) -> Arc<dyn SteamClientHost> {
        self.ready.client.clone()
    }
    fn needs_login(&self) -> Arc<dyn SteamClientHost> {
        self.needs.client.clone()
    }
}

wtm_testkit::contract_suite!(steam_client_host, client_host_contract, HostHarness::new());

/// The seam for WP-4.5's Steam Input off: an edit runs on `config/config.vdf` before a start,
/// never while a client runs, and writes only a change.
#[tokio::test(flavor = "multi_thread")]
async fn client_config_edit_runs_before_a_start_and_never_on_a_running_client() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use wtm_steam::client::config::ConfigEdit;
    use wtm_steam::vdf::Obj;

    #[derive(Default)]
    struct Mark(AtomicU32);

    impl ConfigEdit for Mark {
        fn edit(&self, tree: &mut Obj) -> bool {
            self.0.fetch_add(1, Ordering::Relaxed);
            let fresh = tree.get("Marked").is_none();
            if fresh {
                tree.push("Marked", "1");
            }
            fresh
        }
    }

    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::LoggedOn);
    let edit = Arc::new(Mark::default());
    let client = SteamClient::new(rig.deps.clone()).with_config_edit(edit.clone());

    let s = client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    assert_eq!(edit.0.load(Ordering::Relaxed), 1);
    let text = std::fs::read_to_string(rig.files().config_vdf()).unwrap();
    assert!(text.contains("\"Marked\""), "{text}");

    // Joining a running client leaves its files alone.
    client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(edit.0.load(Ordering::Relaxed), 1);

    client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// The library the client looks in (§9.6): listed before a start, never while it runs, and a
/// client that lists it already is not written (the user's `$DEV/home`).
#[tokio::test(flavor = "multi_thread")]
async fn client_start_lists_the_library_with_the_stopped_client() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::LoggedOn);
    let library = rig.root.join("data/steam/library");
    let client = SteamClient::new(rig.deps.clone()).with_library(&library);
    let list = rig.files().dir().join("steamapps/libraryfolders.vdf");
    assert!(!list.exists(), "a provisioned client has no list");

    client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    let text = std::fs::read_to_string(&list).unwrap();
    assert!(text.contains("S:\\\\SteamLibrary"), "{text}");
    assert!(text.contains("C:\\\\Tools\\\\Launcher.exe"), "{text}");
    assert_eq!(
        std::fs::read_to_string(rig.files().dir().join("config/libraryfolders.vdf")).unwrap(),
        text
    );
    assert!(wtm_model::steamapps_on(&library).is_dir());

    // The running client's list is its own: a join writes nothing, whatever it says.
    std::fs::write(&list, "\"libraryfolders\"\n{\n}\n").unwrap();
    client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&list).unwrap(),
        "\"libraryfolders\"\n{\n}\n"
    );
    client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// 2026-11-29, the first run of the downloaded 0.4.0: "the login page briefly appears and then
/// disappears entirely". A Play's Steam gate (and then the game page's warm) had a `-silent` start
/// in flight; the click on "Sign In to Steam" found that start's client running, handed
/// `steam://open/main` to it and returned, and the start then stopped the client at Valve's sign-in
/// window. The core builds a `SteamClient` per call, so the two calls are two instances here too.
///
/// A show now waits for a start in flight on the same prefix (the prefix's start lock), then looks:
/// that start stopped its client, so the show starts one of its own, without `-silent`, and
/// returns once the user has signed in there. The client it leaves is running and no stop follows.
#[tokio::test(flavor = "multi_thread")]
async fn client_show_waits_for_a_silent_start_in_flight_and_starts_its_own_window() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    // Provisioning's own run had no `-silent` either.
    let visible = steam.count("start silent=false");
    // Signed out: a `-silent` start ends at Valve's sign-in window and stops its client.
    let gate = SteamClient::new(rig.deps.clone());
    let silent = tokio::spawn(async move {
        gate.start(&StartRequest::default(), &JobCx::detached())
            .await
    });
    let pfx = rig.pfx.clone();
    until("the silent start's client", Duration::from_secs(20), || {
        steam.count("start silent=true") == 1
            && wtm_testkit::direct::existing_server(&pfx).is_some()
    })
    .await;
    // The click, while that start owns the client.
    let button = SteamClient::new(rig.deps.clone());
    let show = tokio::spawn(async move { button.show(None, &JobCx::detached()).await });
    let e = silent.await.unwrap().unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    until(
        "the show's own start, or its return",
        Duration::from_secs(20),
        || steam.count("start silent=false") == visible + 1 || show.is_finished(),
    )
    .await;
    assert_eq!(
        steam.count("show"),
        0,
        "the click was handed to the client the silent start then stopped: {:?}",
        steam.events()
    );
    assert_eq!(
        steam.count("start silent=false"),
        visible + 1,
        "{:?}",
        steam.events()
    );
    assert!(
        !show.is_finished(),
        "the show returned before its window had the user's sign-in"
    );
    // The user signs in in Valve's window, which is still up well after the silent start's stop.
    let web = rig.files().log("webhelper.txt");
    let windows = |text: &str| text.matches("'Sign in to': WasHidden 0").count();
    until("the show's sign-in window", Duration::from_secs(20), || {
        // Provisioning's window, the silent start's and now the show's.
        std::fs::read_to_string(&web).is_ok_and(|t| windows(&t) >= 3)
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!show.is_finished(), "Valve's window waits for the user");
    assert!(rig.client.status().await.unwrap().running);
    support::set_active_user(&rig.pfx, 0x0a1b_2c3d);
    let st = tokio::time::timeout(Duration::from_secs(20), show)
        .await
        .expect("the show returns once the user signed in")
        .unwrap()
        .unwrap_or_else(|e| panic!("show: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(st.state, SteamClientState::Ready);
    assert!(st.running);
    // No stop follows: the client the show left is still there, and it is the show's.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let now = rig.client.status().await.unwrap();
    assert!(now.running, "the client the show left was stopped");
    assert_eq!(now.state, SteamClientState::Ready);
    assert_eq!(steam.count("start"), 3, "{:?}", steam.events());
    assert_eq!(steam.count("shutdown"), 0, "{:?}", steam.events());
    rig.client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// With no start in flight a show decides as it always did: a stopped client is started with
/// Valve's window (no `-silent`) by the show's own call, and a running one gets the hand-over.
/// Two shows at once are one start and one hand-over, never two clients.
#[tokio::test(flavor = "multi_thread")]
async fn client_show_with_no_start_in_flight_starts_or_hands_over_as_before() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    steam.set_login(Login::LoggedOn);
    let visible = steam.count("start silent=false");
    let st = rig.client.show(None, &JobCx::detached()).await.unwrap();
    assert_eq!(st.state, SteamClientState::Ready);
    assert!(st.running);
    assert_eq!(steam.count("start silent=false"), visible + 1);
    assert_eq!(steam.count("show"), 0);
    // Running: the hand-over, and no second client.
    let other = SteamClient::new(rig.deps.clone());
    let st = other.show(None, &JobCx::detached()).await.unwrap();
    assert_eq!(st.state, SteamClientState::Ready);
    assert_eq!(steam.count("show"), 1);
    assert_eq!(steam.count("start silent=false"), visible + 1);
    rig.client.stop(&JobCx::detached()).await.unwrap();

    // Two clicks at once on a stopped client.
    let (a, b) = (
        SteamClient::new(rig.deps.clone()),
        SteamClient::new(rig.deps.clone()),
    );
    let (cx_a, cx_b) = (JobCx::detached(), JobCx::detached());
    let (ra, rb) = tokio::join!(a.show(None, &cx_a), b.show(None, &cx_b));
    assert_eq!(ra.unwrap().state, SteamClientState::Ready);
    assert_eq!(rb.unwrap().state, SteamClientState::Ready);
    assert_eq!(
        steam.count("start silent=false"),
        visible + 2,
        "one of the two started the client: {:?}",
        steam.events()
    );
    assert_eq!(steam.count("show"), 2, "the other handed over");
    assert!(rig.client.status().await.unwrap().running);
    rig.client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// A show that waits for a start in flight is cancellable: it returns at once, hands nothing
/// over and starts nothing, and the start in flight goes on.
#[tokio::test(flavor = "multi_thread")]
async fn client_show_waiting_for_a_start_in_flight_is_cancelled_at_once_and_starts_nothing() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    // A `-silent` start whose client never logs on and never shows a window: in flight until
    // its budget.
    steam.set_login(Login::Nothing);
    let visible = steam.count("start silent=false");
    let owner = JobCx::detached();
    let (gate, cx2) = (SteamClient::new(rig.deps.clone()), owner.clone());
    let silent = tokio::spawn(async move {
        let req = StartRequest {
            timeout: Some(Duration::from_secs(60)),
            ..Default::default()
        };
        gate.start(&req, &cx2).await
    });
    let pfx = rig.pfx.clone();
    until("the silent start's client", Duration::from_secs(20), || {
        steam.count("start silent=true") == 1
            && wtm_testkit::direct::existing_server(&pfx).is_some()
    })
    .await;
    let click = JobCx::detached();
    let (button, cx2) = (SteamClient::new(rig.deps.clone()), click.clone());
    let show = tokio::spawn(async move { button.show(None, &cx2).await });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        !show.is_finished(),
        "the show waits for the start in flight"
    );
    assert_eq!(steam.count("show"), 0, "nothing was handed over meanwhile");
    let t0 = std::time::Instant::now();
    click.cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(10), show)
        .await
        .expect("a cancelled show returns")
        .unwrap()
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "the cancelled show went on waiting: {:?}",
        t0.elapsed()
    );
    assert_eq!(steam.count("show"), 0);
    assert_eq!(
        steam.count("start silent=false"),
        visible,
        "it started nothing"
    );
    assert!(!silent.is_finished(), "the start in flight goes on");
    assert!(rig.client.status().await.unwrap().running);
    // That start's own cancel still stops the client it started.
    owner.cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(30), silent)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    assert_eq!(steam.count("start silent=true"), 1);
    rig.assert_quiet().await;
}

/// A `-silent` start (a Play's gate) while a show's client waits at Valve's sign-in window joins
/// that client, as it did before the start lock: it never waits for the show's call to end (which
/// lasts until the user signed in), it says the sign-in is needed once its own budget is up, and
/// the window stays.
#[tokio::test(flavor = "multi_thread")]
async fn client_silent_start_joins_a_shows_client_instead_of_waiting_for_its_call() {
    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    let visible = steam.count("start silent=false");
    let button = SteamClient::new(rig.deps.clone());
    let show = tokio::spawn(async move { button.show(None, &JobCx::detached()).await });
    let pfx = rig.pfx.clone();
    until("the show's client", Duration::from_secs(20), || {
        steam.count("start silent=false") == visible + 1
            && wtm_testkit::direct::existing_server(&pfx).is_some()
    })
    .await;
    let gate = SteamClient::new(rig.deps.clone());
    let t0 = std::time::Instant::now();
    let e = gate
        .start(
            &StartRequest {
                show: false,
                timeout: Some(Duration::from_secs(2)),
            },
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(e.kind, ErrorKind::NeedsUserAction | ErrorKind::Timeout),
        "{e:?}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(6),
        "the silent start waited for the show's call: {:?}",
        t0.elapsed()
    );
    assert_eq!(steam.count("start silent=true"), 0, "no second client");
    assert!(
        !show.is_finished(),
        "Valve's window still waits for the user"
    );
    assert!(rig.client.status().await.unwrap().running);
    support::set_active_user(&rig.pfx, 0x0a1b_2c3d);
    let st = tokio::time::timeout(Duration::from_secs(20), show)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(st.state, SteamClientState::Ready);
    // And now the gate passes on the running client.
    let s = gate
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(s.state, SteamClientState::Ready);
    assert_eq!(steam.count("start silent=true"), 0);
    rig.client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// A show's own start holds the start lock until the user signed in (or its 600 s are up), and
/// Valve's window can get buried meanwhile. A second click is not made to wait for that: once the
/// first show's client waits at the sign-in window, another show (the Steam page's Show Steam
/// Window, `start --show`) hands over to it at once, which raises the window, as it did before
/// the lock. It starts nothing and stops nothing, and the first show still returns when the user
/// signed in.
#[tokio::test(flavor = "multi_thread")]
async fn client_second_show_raises_the_window_a_show_in_flight_waits_at() {
    let rig = Rig::with(Arc::new(FakeProbe), |d| {
        d.timings.login_wait = Duration::from_secs(120);
    });
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    let visible = steam.count("start silent=false");
    let first = SteamClient::new(rig.deps.clone());
    let show = tokio::spawn(async move { first.show(None, &JobCx::detached()).await });
    let web = rig.files().log("webhelper.txt");
    let windows = |text: &str| text.matches("'Sign in to': WasHidden 0").count();
    until(
        "the first show's sign-in window",
        Duration::from_secs(20),
        || {
            // Provisioning's window and now the show's.
            steam.count("start silent=false") == visible + 1
                && std::fs::read_to_string(&web).is_ok_and(|t| windows(&t) >= 2)
        },
    )
    .await;
    // The second click, on another host as the core builds them, and `start --show`.
    let t0 = std::time::Instant::now();
    let second = SteamClient::new(rig.deps.clone());
    let st = tokio::time::timeout(
        Duration::from_secs(8),
        second.show(None, &JobCx::detached()),
    )
    .await
    .expect("a second show does not wait for the first show's call")
    .unwrap_or_else(|e| panic!("second show: {e:?}\nfake steam: {:?}", steam.events()));
    assert!(st.running);
    assert_eq!(st.state, SteamClientState::NeedsLogin);
    assert_eq!(steam.count("show"), 1, "{:?}", steam.events());
    let third = SteamClient::new(rig.deps.clone());
    let req = StartRequest {
        show: true,
        timeout: None,
    };
    let st = tokio::time::timeout(
        Duration::from_secs(8),
        third.start(&req, &JobCx::detached()),
    )
    .await
    .expect("nor does a start that shows")
    .unwrap_or_else(|e| panic!("start --show: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(st.state, SteamClientState::NeedsLogin);
    assert_eq!(steam.count("show"), 2, "{:?}", steam.events());
    assert!(
        t0.elapsed() < Duration::from_secs(8),
        "the hand-overs waited: {:?}",
        t0.elapsed()
    );
    // Nothing else was started or stopped, and the first show still waits for the user.
    assert_eq!(steam.count("start silent=false"), visible + 1);
    assert_eq!(steam.count("start silent=true"), 0);
    assert_eq!(steam.count("shutdown"), 0);
    assert!(!show.is_finished(), "Valve's window waits for the user");
    assert!(rig.client.status().await.unwrap().running);
    support::set_active_user(&rig.pfx, 0x0a1b_2c3d);
    let st = tokio::time::timeout(Duration::from_secs(20), show)
        .await
        .expect("the first show returns once the user signed in")
        .unwrap()
        .unwrap_or_else(|e| panic!("show: {e:?}\nfake steam: {:?}", steam.events()));
    assert_eq!(st.state, SteamClientState::Ready);
    // Its run is over: a show now takes the lock and hands over, as with no start in flight.
    let st = second.show(None, &JobCx::detached()).await.unwrap();
    assert_eq!(st.state, SteamClientState::Ready);
    assert_eq!(steam.count("show"), 3);
    assert_eq!(steam.count("start"), visible + 1, "{:?}", steam.events());
    rig.client.stop(&JobCx::detached()).await.unwrap();
    rig.assert_quiet().await;
}

/// Repair stops the client and then runs one of its own, for which it takes the start lock. A
/// start its stop cut short brings its client back once (the restart after a crash) and, when it
/// is a show's, would then hold the lock until the user signed in, with the repair behind it.
/// The repair stops that client again: the start gives up, and the repair goes on within seconds
/// and leaves a repaired, stopped client. Each of its stops writes its line.
#[tokio::test(flavor = "multi_thread")]
async fn client_repair_stops_again_the_client_a_start_it_cut_short_brought_back() {
    use tracing::instrument::WithSubscriber as _;
    use wtm_steam::client::{STOP_LOG, stop_by};

    let rig = Rig::with(Arc::new(FakeProbe), |d| {
        // Far longer than the test: a repair that waited the show's call out would fail it.
        d.timings.login_wait = Duration::from_secs(300);
    });
    let steam = rig.steam(FakeSteamOptions::default());
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .await
        .unwrap();
    let visible = steam.count("start silent=false");
    let first = SteamClient::new(rig.deps.clone());
    let show = tokio::spawn(async move { first.show(None, &JobCx::detached()).await });
    let web = rig.files().log("webhelper.txt");
    let windows = |text: &str| text.matches("'Sign in to': WasHidden 0").count();
    until("the show's sign-in window", Duration::from_secs(20), || {
        steam.count("start silent=false") == visible + 1
            && std::fs::read_to_string(&web).is_ok_and(|t| windows(&t) >= 2)
    })
    .await;
    let log = support::Logged::default();
    let t0 = std::time::Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(90),
        rig.client
            .repair(&rig.req(), &JobCx::detached())
            .with_subscriber(log.clone()),
    )
    .await
    .expect("the repair does not wait for the show's call to end")
    .unwrap_or_else(|e| panic!("repair: {e:?}\nfake steam: {:?}", steam.events()));
    eprintln!("repair behind a show's start: {:?}", t0.elapsed());
    assert_eq!(r.reached, SteamClientState::NeedsLogin);
    // The start it cut short has ended, and not well.
    let e = tokio::time::timeout(Duration::from_secs(10), show)
        .await
        .expect("the show the repair cut short has ended")
        .unwrap()
        .unwrap_err();
    assert!(!e.is_cancellation(), "{e:?}");
    // The first stop, one for the client that start brought back (a second one when the first
    // caught that client between its server and its process), and the bootstrap's own.
    let prefix = rig.client.prefix_id();
    let stops = log.lines(STOP_LOG);
    let repair = format!("prefix={prefix} by={:?}", stop_by::REPAIR);
    assert!(
        stops.iter().all(|l| l.starts_with(&repair)),
        "every stop of the repair's call names it: {stops:?}"
    );
    let running = stops.iter().filter(|l| l.ends_with("running=true")).count();
    assert!(
        running >= 3,
        "the first stop, the client brought back, the bootstrap's: {stops:?}"
    );
    assert!(
        steam.count("start silent=false") >= visible + 2,
        "the show's client and the repair's run: {:?}",
        steam.events()
    );
    let st = rig.client.status().await.unwrap();
    assert!(!st.running, "a repair leaves the client stopped");
    assert!(st.provisioned);
    rig.assert_quiet().await;
}

/// Every stop of the client writes one line that names the prefix, who asked and whether Steam
/// was asked to quit first (2026-11-29: two stops at Valve's sign-in window left nothing in
/// app.log). No account and no id is in it.
#[tokio::test(flavor = "multi_thread")]
async fn client_every_stop_writes_one_line_that_names_who_asked() {
    use tracing::instrument::WithSubscriber as _;
    use wtm_steam::client::idle::IdleTarget;
    use wtm_steam::client::{STOP_LOG, stop_by};

    let rig = Rig::new();
    let steam = rig.steam(FakeSteamOptions::default());
    let prefix = rig.client.prefix_id();
    let line = |by: &str, graceful: bool, running: bool| {
        format!("prefix={prefix} by={by:?} graceful={graceful} running={running}")
    };
    // Provisioning's run always ends with a stop.
    let log = support::Logged::default();
    rig.client
        .provision(&rig.req(), &JobCx::detached())
        .with_subscriber(log.clone())
        .await
        .unwrap();
    assert_eq!(log.lines(STOP_LOG), [line(stop_by::PROVISION, false, true)]);
    // A `-silent` start that ends at Valve's sign-in window.
    let log = support::Logged::default();
    let e = rig
        .client
        .start(&StartRequest::default(), &JobCx::detached())
        .with_subscriber(log.clone())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    assert_eq!(
        log.lines(STOP_LOG),
        [line(stop_by::START_SIGN_IN_WINDOW, false, true)]
    );
    // A start that gets the client ready stops nothing; the user's stop asks Steam to quit.
    steam.set_login(Login::LoggedOn);
    let log = support::Logged::default();
    rig.client
        .start(&StartRequest::default(), &JobCx::detached())
        .with_subscriber(log.clone())
        .await
        .unwrap();
    assert_eq!(log.lines(STOP_LOG), Vec::<String>::new());
    rig.client
        .stop(&JobCx::detached())
        .with_subscriber(log.clone())
        .await
        .unwrap();
    assert_eq!(log.lines(STOP_LOG), [line(stop_by::USER, true, true)]);
    // A stop of a stopped client says so.
    let log = support::Logged::default();
    rig.client
        .stop(&JobCx::detached())
        .with_subscriber(log.clone())
        .await
        .unwrap();
    assert_eq!(log.lines(STOP_LOG), [line(stop_by::USER, false, false)]);
    // The idle stop.
    rig.client
        .start(&StartRequest::default(), &JobCx::detached())
        .await
        .unwrap();
    let log = support::Logged::default();
    IdleTarget::stop(rig.client.as_ref())
        .with_subscriber(log.clone())
        .await
        .unwrap();
    assert_eq!(log.lines(STOP_LOG), [line(stop_by::IDLE, true, true)]);
    // A cancelled start (a gate that gave up, the quit) stops the client it started.
    steam.set_login(Login::Nothing);
    let starts = steam.count("start silent=true");
    let cx = JobCx::detached();
    let log = support::Logged::default();
    let (c, cx2, l2) = (rig.client.clone(), cx.clone(), log.clone());
    let task = tokio::spawn(
        async move {
            let req = StartRequest {
                timeout: Some(Duration::from_secs(60)),
                ..Default::default()
            };
            c.start(&req, &cx2).await
        }
        .with_subscriber(l2),
    );
    until("the client started", Duration::from_secs(20), || {
        steam.count("start silent=true") == starts + 1
    })
    .await;
    cx.cancel.cancel();
    let e = tokio::time::timeout(Duration::from_secs(30), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    assert_eq!(
        log.lines(STOP_LOG),
        [line(stop_by::START_CANCELLED, false, true)]
    );
    rig.assert_quiet().await;
}
