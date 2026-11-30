//! `steam_client_*`: the Windows Steam client provisioned through the product on real Wine
//! (Sikarugir 11.0_1), regression of WP-0R.4 (MILESTONES WP-1.8b, M1 exit criterion 7).
//!
//! Windowed and bounded: the client stops at Valve's login window, nobody logs in, no
//! `-cef-enable-debugging` (CLAUDE.md hard rule 1). The prefix is a `DevArtifacts` template
//! clone under the case dir; Wine runs through the product's `PrefixProcesses`, WP-1.5's
//! `wtm_supervisor::Supervisor` (its PrefixHost, server linger and orphan sweep), sharing the
//! case's `$DEV/wine.lock`. The client's packages come from the spike's downloads
//! (`$DEV/downloads/steam-client-pinned/1791918634`, cloned and re-verified), and
//! `SteamSetup.exe` from `$DEV/downloads/steamsetup`, verified against the catalog pin.
//!
//! The provision also proves the alias (§9.6), which only ever draws on Sikarugir 11.0_1: every
//! launch in `bootstrap_log.txt`, the bootstrapper's `Steam.exe` relaunch included, stays under
//! `C:\Tools\Launcher.exe`, and the live webhelper's argv carries `--in-process-gpu`, read by a
//! watcher of its own as well as by the client host's check.
//!
//! ```sh
//! cargo xtask it -- -E 'test(steam_client_)'
//! ```
#![cfg(feature = "wine-it")]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::{
    ArtifactId, ErrorKind, JobCx, PrefixId, PrefixRole, SteamClientState, SyncMode,
    WEBHELPER_IN_PROCESS_GPU,
};
use wtm_steam::client::integrity::IntegrityPolicy;
use wtm_steam::client::prefix::SteamPrefixSource as _;
use wtm_steam::client::probe::{ServerProbe as _, WineServerProbe};
use wtm_steam::client::{
    ClientCatalog, ClientDeps, ClientTimings, ClonePrefixSource, FixedTemplate, ProvisionRequest,
    SetupSource, StartRequest, SteamClient,
};
use wtm_steam::health::{ClientSignatures, SteamFiles};
use wtm_steam::pkgserver::{HttpFetcher, PrefetchSources};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::direct::LockPolicy;

/// The non-live build that proves the pin (WP-0R.4).
const PIN: u32 = 1_791_918_634;

/// Collects the webhelpers' live command lines while a run goes on: they are gone once it stops.
struct WebhelperWatch {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<BTreeSet<String>>,
}

impl WebhelperWatch {
    fn start(pfx: PathBuf) -> WebhelperWatch {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut seen = BTreeSet::new();
            while !flag.load(Ordering::Relaxed) {
                seen.extend(WineServerProbe.webhelpers(&pfx).unwrap_or_default());
                std::thread::sleep(Duration::from_millis(250));
            }
            seen
        });
        WebhelperWatch { stop, thread }
    }

    fn finish(self) -> BTreeSet<String> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

#[tokio::test]
async fn steam_client_provision_pin_sik() {
    let mut case = match WineCase::start("steam_client_provision_pin_sik", CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let loaded = wtm_catalog::compiled().unwrap();
    let catalog = loaded.catalog().clone();
    let dev = DevArtifacts::from_env(catalog.clone()).unwrap();
    let rt = dev
        .installed_runtime(&ArtifactId::new(wtm_testkit::fixtures::SIKARUGIR).unwrap())
        .unwrap_or_else(|e| panic!("Sikarugir dev tree: {e}"));
    let template = dev.cached_template(&rt).await.unwrap();
    let session = wtm_testkit::fixtures::current_session().unwrap();
    // The product's PrefixProcesses: one supervisor over the case dir, joining the case's lock.
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let sup = Arc::new(Supervisor::new(
        SupervisorConfig::new(
            session.clone(),
            &case.dir().join("data"),
            &case.dir().join("logs"),
            catalog.signatures.clone(),
        )
        .with_lock(lock),
    ));

    let devdir = dev.dev_dir().to_path_buf();
    let seed = devdir
        .join("downloads/steam-client-pinned")
        .join(PIN.to_string());
    let setup = devdir.join("downloads/steamsetup/SteamSetup.exe");
    for p in [&seed, &setup] {
        if !p.exists() {
            return wtm_it::skipped(&format!("{} is missing (spike downloads)", p.display()));
        }
    }
    let setup_entry = catalog
        .components
        .components
        .iter()
        .find(|a| a.id == catalog.steam.components.setup)
        .unwrap();
    let id = PrefixId::scratch("steam", &rt.spec.artifact.sha8()).unwrap();
    let meta =
        wtm_testkit::fixtures::prefix_meta(id.clone(), PrefixRole::Scratch, &rt, SyncMode::Msync);
    let source = Arc::new(
        ClonePrefixSource::new(
            meta,
            rt.clone(),
            &case.dir().join("prefixes"),
            Arc::new(FixedTemplate(template.pfx.as_path().to_path_buf())),
        )
        .unwrap(),
    );
    let client = SteamClient::new(ClientDeps {
        procs: sup.clone(),
        prefixes: source.clone(),
        catalog: ClientCatalog {
            pinned: catalog.steam.client.build,
            manifests: catalog
                .steam
                .builds
                .iter()
                .filter_map(|b| {
                    loaded
                        .steam_manifest(b.build)
                        .map(|t| (b.build, t.to_owned()))
                })
                .collect(),
            cef_flags: catalog.steam.client.cef_flags.clone(),
            env: catalog.steam.client.env.clone(),
            signatures: ClientSignatures::from_catalog(&catalog.signatures),
        },
        setup: SetupSource {
            path: setup,
            sha256: setup_entry.archive.sha256,
            size: setup_entry.archive.size,
        },
        pkgcache: case.dir().join("steam/pkgcache"),
        prefetch: PrefetchSources {
            seeds: vec![seed],
            // Offline: every package must come from the verified seed.
            cdn: None,
            fetcher: Arc::new(HttpFetcher::new().unwrap()),
        },
        logs: case.dir().join("logs/steam-client"),
        probe: Arc::new(WineServerProbe),
        integrity: IntegrityPolicy::AllowUnreceipted,
        // The §5 preflight (2.5 GB + 5 GB reserve) is T1's (`client_provision_refuses_without_
        // space_and_creates_nothing`); here it would fail the case on a busy dev disk although
        // the clone takes ~1.4 GB.
        bootstrap_space: None,
        timings: ClientTimings::default(),
    })
    .with_library(case.dir().join("steam/library"));
    let cx = JobCx::detached();

    // The clone first, so the case's `wineserver -k` and sweep cover it even if a step panics
    // (the supervisor, unlike `DirectWineExec`, has no link to the case).
    let made = source.create(&cx).await.unwrap();
    case.wine_prefix(&made.prefix, &rt, &session);

    // Provision: SteamSetup /S into the unprovisioned clone, the pinned bootstrap, the login
    // window, stop.
    let t0 = Instant::now();
    let watch = WebhelperWatch::start(source.dir().join("pfx"));
    let r = client
        .provision(
            &ProvisionRequest {
                pin: Some(PIN),
                timeout: Some(Duration::from_secs(150)),
            },
            &cx,
        )
        .await;
    let helpers = watch.finish();
    let r = r.unwrap_or_else(|e| panic!("provision: {e:?}"));
    eprintln!(
        "provision: reached={} restarts={} elapsed_ms={} prefetch={:?} server={:?}",
        r.reached.key(),
        r.restarts,
        t0.elapsed().as_millis(),
        r.prefetch,
        r.server
    );
    assert_eq!(r.reached, SteamClientState::NeedsLogin, "{r:?}");
    assert_eq!(r.prefetch.downloaded, 0, "offline, from the seed");
    // Stage 1 asked us for /steam_client_win32 and took the 404; stage 2 took the manifest.
    assert!(
        r.server.not_found_paths.contains("/steam_client_win32"),
        "{:?}",
        r.server
    );
    assert!(r.server.manifest_requests >= 1, "{:?}", r.server);
    assert!(!r.server.packages_served.is_empty(), "{:?}", r.server);

    // The three WP-0R.4 gates, as MILESTONES greps them.
    let pfx = source.dir().join("pfx");
    let files = SteamFiles::new(&pfx);
    let logs = files.logs();
    let login = std::fs::read_to_string(logs.join("steamui_login.txt")).unwrap();
    let boot = std::fs::read_to_string(logs.join("bootstrap_log.txt")).unwrap();
    assert!(login.contains(&format!("Client version: {PIN}")), "{login}");
    assert!(boot.contains("source = '-overridepackageurl'"));
    assert_eq!(
        boot.lines()
            .filter(|l| l.contains("client-update.steamstatic.com/steam_client_win64"))
            .count(),
        0
    );
    assert!(r.evidence.holds(PIN), "{:?}", r.evidence);
    // The alias (§9.6): every launch stays under it, the `Steam.exe` relaunch too, and the live
    // browser process has the switch that makes Valve's window draw.
    let launches: Vec<&str> = boot
        .lines()
        .filter(|l| l.contains("launched with"))
        .collect();
    eprintln!("bootstrap launches: {launches:#?}");
    assert!(!launches.is_empty(), "{boot}");
    for l in &launches {
        // The first is quoted and the relaunches are not [M core-m3 provision, 2026-11-04].
        let exe = l.split("launched with: ").nth(1).unwrap_or(l);
        assert!(
            exe.trim_start_matches('"')
                .to_ascii_lowercase()
                .starts_with("c:\\tools\\launcher.exe\\"),
            "left the alias: {l}"
        );
    }
    let browsers: Vec<&String> = helpers.iter().filter(|l| !l.contains("--type=")).collect();
    eprintln!("webhelpers: {} seen, browser: {browsers:#?}", helpers.len());
    assert!(!browsers.is_empty(), "no webhelper seen: {helpers:#?}");
    for l in browsers {
        assert!(
            l.to_ascii_lowercase()
                .starts_with("c:\\tools\\launcher.exe\\"),
            "the webhelper left the alias: {l}"
        );
        assert!(
            l.split(' ').any(|a| a == WEBHELPER_IN_PROCESS_GPU),
            "the webhelper has no {WEBHELPER_IN_PROCESS_GPU}: {l}"
        );
    }
    assert!(
        files.steam_cfg().is_file(),
        "steam.cfg written after the gates"
    );
    assert_eq!(files.installed_build(), Some(PIN));
    let s = client.status().await.unwrap();
    assert_eq!(
        s.state,
        SteamClientState::Stopped,
        "provision stops the client"
    );
    assert!(s.provisioned && !s.running);
    assert_eq!(s.prefix, id);

    // `s:` as the product maps it, so the library entry names a folder the client can reach.
    std::os::unix::fs::symlink(case.dir().join("steam/library"), pfx.join("dosdevices/s:"))
        .unwrap();

    // A later start runs without the override: steam.cfg suppresses the update, the pin holds,
    // and with nobody logged in the client needs the user (it is stopped again).
    let e = client
        .start(
            &StartRequest {
                show: false,
                timeout: Some(Duration::from_secs(90)),
            },
            &cx,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
    let ev = files.evidence();
    assert!(ev.last_session_suppressed, "{ev:?}");
    assert!(ev.holds(PIN), "{ev:?}");
    assert_eq!(
        client.stop(&cx).await.unwrap().state,
        SteamClientState::Stopped
    );

    // The library the start listed (§9.6): the real client ran over the entry and left it there.
    // Whether it mounts the folder needs a login: ATTENDED_QUEUE row 35.
    for list in ["config/libraryfolders.vdf", "steamapps/libraryfolders.vdf"] {
        let text = std::fs::read_to_string(files.dir().join(list))
            .unwrap_or_else(|e| panic!("{list}: {e}"));
        // A real `totalsize` would mean the client reached the folder (no secret in this file).
        eprintln!("{list}:\n{text}");
        assert!(text.contains("S:\\\\SteamLibrary"), "{list}: {text}");
    }
    let folder = case.dir().join("steam/library/SteamLibrary");
    eprintln!(
        "library folder: {:?}\n{}",
        std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect::<Vec<_>>(),
        std::fs::read_to_string(folder.join("libraryfolder.vdf")).unwrap()
    );
    assert!(wtm_model::steamapps_on(&case.dir().join("steam/library")).is_dir());

    let drained = sup.drain().await.expect("drain");
    assert!(drained.is_clean(), "{drained:?}");
    case.sweep_runtime(rt.root.as_path());
    let report = case.finish().expect("no leaked Wine process");
    eprintln!("case: {report:?}");
}
