//! `steam_deps_*`: the dependencies stage (ARCHITECTURE §12.2 step 6, WP-3.1 task 5) on real
//! Wine (Sikarugir 11.0_1), without Steam: a depot-shaped install folder whose
//! `_CommonRedist/` installers are test programs, mapped as `d:` in a template clone, run
//! through the product's runner (`wtm_steam::redist::PrefixRedistHost` over WP-1.5's
//! `Supervisor`).
//!
//! What it proves on real Wine: `reg query` output parses into the catalog's checks (Wine
//! registers the v14 Visual C++ runtime, so `vcrun2022-x64` is skipped, WP-3.4's measurement);
//! a step whose check fails takes one snapshot first and runs the depot's own installer on
//! `D:\…` under its deadline (`hello64.exe` stands in for `DXSETUP.exe`, so its check still fails
//! afterwards and the step is recorded once); an unknown installer becomes
//! `needs-redist:<name>`; a second run over the recorded state runs nothing. Windowless, bounded,
//! under the case's `$DEV/wine.lock`; the case's `wineserver -k` and sweep run at the end.
//!
//! The second case is the product's own path: `steam install` of a DRM-free title on the real
//! core, library, planner, prefix service and supervisor, with only Steam's side faked (a fake
//! sign-in and a depot of test programs). It proves the stage reaches its snapshot in a prefix the
//! install job created (no server is started before it), records `AppliedState` and the install
//! record, leaves nothing to do on an update, that a real `prefix reset` makes the stage due
//! again, and that a speculative warm's server does not keep the stage out. Its data root `$DEV/it/cache/wp31` is kept for the template; everything else in it is
//! replaced at the start of a run.
//!
//! ```sh
//! cargo xtask it -- -E 'test(steam_deps_)'
//! ```
#![cfg(feature = "wine-it")]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wintomac_core::api::{DlcSelection, InstallOptions, PrefixTarget};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::{
    ArtifactId, ArtifactKind, ArtifactRef, Bytes, CoreError, DepotRequest, DepotResult, DosPath,
    DownloaderCaps, DownloaderKind, GameId, InstalledDepot, JobCx, OwnedApp, PrefixId,
    PrefixProcesses as _, PrefixRole, SteamDownloader, SyncMode, async_trait,
};
use wtm_runtime::ArtifactTrees as _;
use wtm_steam::client::prefix::SteamPrefixSource as _;
use wtm_steam::client::{ClonePrefixSource, FixedTemplate};
use wtm_steam::installs::InstallRecord;
use wtm_steam::redist::{self, PrefixRedistHost, StepOutcome};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::contract::harnesses::test_account;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fakes::{FakeLibraryProvider, FakeSecretStore, FakeSteamAuth};
use wtm_testkit::fixtures;

#[tokio::test]
async fn steam_deps_redists_run_once_in_a_real_prefix_sik() {
    let mut case = match WineCase::start("steam_deps_redists_sik", CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let hello = match wtm_it::testapp("hello64.exe") {
        Ok(p) => p,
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

    // The install folder, shaped like a depot's.
    let game = case.dir().join("library/steamapps/common/Deps Game");
    for rel in [
        "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
        "_CommonRedist/DirectX/Jun2010/DXSETUP.exe",
        "_CommonRedist/OpenAL/2.0.7/oalinst.exe",
    ] {
        let p = game.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::copy(&hello, &p).unwrap();
    }
    std::fs::copy(&hello, game.join("Game.exe")).unwrap();

    // A template clone with `d:` → the install folder, as a game prefix has it.
    let id = PrefixId::scratch("deps", &rt.spec.artifact.sha8()).unwrap();
    let meta =
        wtm_testkit::fixtures::prefix_meta(id.clone(), PrefixRole::Scratch, &rt, SyncMode::Msync);
    let source = ClonePrefixSource::new(
        meta,
        rt.clone(),
        &case.dir().join("prefixes"),
        Arc::new(FixedTemplate(template.pfx.as_path().to_path_buf())),
    )
    .unwrap();
    let cx = JobCx::detached();
    let made = source.create(&cx).await.unwrap();
    case.wine_prefix(&made.prefix, &rt, &session);
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    let d = pfx.join("dosdevices/d:");
    let _ = std::fs::remove_file(&d);
    std::os::unix::fs::symlink(&game, &d).unwrap();

    // The plan through the compiled catalog.
    let (files, scripts) = {
        let ix = wtm_pe::FileIndex::walk(&game, wtm_pe::WalkLimits::default()).unwrap();
        let files: Vec<String> = ix.files().map(|e| e.path.clone()).collect();
        (files, Vec::new())
    };
    let found = redist::candidates(&files, &scripts, &catalog.redists.redists);
    let plan = redist::plan(
        &found,
        &catalog.redists.redists,
        &DosPath::new("D:\\").unwrap(),
    )
    .unwrap();
    let ids: Vec<&str> = plan.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["vcrun2022-x64", "directx-jun2010"], "{plan:?}");

    let handle = sup.attach(&made.prefix, &rt).await.unwrap();
    let host = PrefixRedistHost::new(sup.clone(), made.prefix.clone(), handle);
    let r = redist::run(&plan, &BTreeSet::new(), &host, &cx)
        .await
        .unwrap_or_else(|e| panic!("dependencies stage: {e:?}"));
    eprintln!("deps: {r:?}");
    let outcome = |id: &str| {
        r.steps
            .iter()
            .find(|(s, _)| s == id)
            .map(|(_, o)| o.clone())
            .unwrap()
    };
    assert_eq!(
        outcome("vcrun2022-x64"),
        StepOutcome::Present,
        "Wine registers the v14 runtime: real `reg query` output read as passing"
    );
    assert!(
        matches!(
            outcome("directx-jun2010"),
            StepOutcome::RanChecksFail { .. }
        ),
        "the stand-in ran on D: and wrote no DirectX key: {r:?}"
    );
    assert!(
        r.snapshot.is_some(),
        "one snapshot before the first installer"
    );
    assert_eq!(
        wtm_prefix::snapshot::list(&made.prefix).unwrap().len(),
        1,
        "exactly one snapshot"
    );
    assert_eq!(
        r.needs.iter().map(|f| f.as_str()).collect::<Vec<_>>(),
        ["needs-redist:openal-2.0.7"]
    );
    assert_eq!(
        r.applied.iter().map(String::as_str).collect::<Vec<_>>(),
        ["directx-jun2010", "vcrun2022-x64"]
    );

    // Recorded: a second run does nothing and takes no snapshot.
    let again = redist::run(&plan, &r.applied, &host, &cx).await.unwrap();
    assert!(again.steps.iter().all(|(_, o)| *o == StepOutcome::Applied));
    assert!(again.snapshot.is_none());

    let drained = sup.drain().await.expect("drain");
    assert!(drained.is_clean(), "{drained:?}");
    case.sweep_runtime(rt.root.as_path());
    let report = case.finish().expect("no leaked Wine process");
    eprintln!("case: {report:?}");
}

/// A title of the fake library: nothing in its depot needs Steam, so it routes to its own prefix.
const APP: u32 = 4_242_000;

/// A depot of test programs, copied into the install folder.
struct TestDepot {
    exe: PathBuf,
    files: Vec<&'static str>,
}

#[async_trait]
impl SteamDownloader for TestDepot {
    fn caps(&self) -> DownloaderCaps {
        DownloaderCaps {
            kind: DownloaderKind::Steamroom,
            delta_updates: true,
            resumable: true,
            manifest_only: true,
            dlc: true,
            branches: true,
            needs_client: false,
            extra_login: false,
        }
    }

    async fn install(&self, request: &DepotRequest, _cx: &JobCx) -> Result<DepotResult, CoreError> {
        if !request.manifest_only {
            for rel in &self.files {
                let p = request.dest.as_path().join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::copy(&self.exe, &p).unwrap();
            }
        }
        Ok(DepotResult {
            appid: request.appid,
            buildid: Some(100),
            installed_depots: vec![InstalledDepot {
                depot: request.appid + 1,
                manifest: "1234567890".into(),
                size: Bytes(1024),
            }],
            bytes_downloaded: Bytes(1024),
            files: request
                .manifest_only
                .then(|| self.files.iter().map(|f| (*f).to_owned()).collect()),
        })
    }
}

/// `$DEV`.
fn dev_dir() -> PathBuf {
    std::env::var_os("WTM_DEV").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join("Library/Application Support/wintomac-dev")
        },
        PathBuf::from,
    )
}

/// The committed tree of `a` in the first kept store that has it (only read).
fn committed_tree(a: &ArtifactRef) -> Option<PathBuf> {
    let dev = dev_dir();
    [
        dev.join("it/cache/testgames"),
        dev.join("it/cache/wp12"),
        dev.join("home"),
    ]
    .iter()
    .find_map(|data| {
        wtm_runtime::StoreTrees::new(data)
            .root(a)
            .map(|r| r.as_path().to_path_buf())
    })
}

/// Links the onboarding set into `data` at its canonical roots (as `e2e_support` does).
fn link_store(case: &mut WineCase, data: &Path, catalog: &wtm_model::catalog::Catalog) {
    for id in catalog.onboarding_set().iter() {
        let a = catalog.artifact_ref(id).unwrap();
        let tree = committed_tree(&a).unwrap_or_else(|| panic!("{id} is in no kept store"));
        let at = fixtures::artifact_root(data, &a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if a.id.kind() == ArtifactKind::Runtime {
            case.sweep_runtime(&tree);
        }
        if std::fs::read_link(&at).ok().as_deref() != Some(tree.as_path()) {
            let _ = std::fs::remove_file(&at);
            std::os::unix::fs::symlink(&tree, &at).unwrap();
        }
    }
}

#[tokio::test]
async fn steam_deps_install_job_runs_in_the_titles_own_prefix_sik() {
    let mut case = match WineCase::start("steam_deps_install_job_sik", CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let hello = match wtm_it::testapp("hello64.exe") {
        Ok(p) => p,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let data = dev_dir().join("it/cache/wp31");
    std::fs::create_dir_all(data.join("prefixes")).unwrap();
    // Kept for the template; what an earlier run installed goes.
    let _ = std::fs::remove_dir_all(data.join("steam"));
    for e in std::fs::read_dir(data.join("prefixes")).unwrap().flatten() {
        std::fs::remove_dir_all(e.path()).unwrap();
    }
    link_store(&mut case, &data, &catalog);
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
    let library = FakeLibraryProvider::new().with(
        test_account(0),
        vec![OwnedApp {
            appid: APP,
            name: "Deps Game".into(),
            playtime_minutes: 0,
            last_played: None,
        }],
    );
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone()))
                .with_steam_auth(Arc::new(FakeSteamAuth::approving(test_account(0))))
                .with_secrets(Arc::new(FakeSecretStore::new()))
                .with_library(Arc::new(library))
                .with_downloader(Arc::new(TestDepot {
                    exe: hello,
                    files: vec![
                        "Game.exe",
                        "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
                        "_CommonRedist/DirectX/Jun2010/DXSETUP.exe",
                        "_CommonRedist/OpenAL/2.0.7/oalinst.exe",
                    ],
                })),
        ),
    );
    core.steam_signin_wait(Some(30)).await.unwrap();
    let options = InstallOptions {
        dlc: Some(DlcSelection::None),
        ..InstallOptions::default()
    };
    // A cold template is built inside this job, once per kept root.
    let bound = Duration::from_secs(240);
    let job = core.steam_install(APP, options.clone()).await.unwrap();
    tokio::time::timeout(bound, core.job_wait(job.job))
        .await
        .expect("the install ended in time")
        .unwrap_or_else(|e| panic!("install: {e:?}"));

    let rec = InstallRecord::read(&data, APP).unwrap().expect("a record");
    eprintln!("deps: {:?}", rec.deps);
    let id = rec.deps.prefix.clone().unwrap_or_else(|| {
        panic!("the stage ran in no prefix: {:?}", rec.deps);
    });
    let dir = data.join("prefixes").join(&id);
    let prefix = wtm_prefix::layout::load(&dir).unwrap_or_else(|e| panic!("{id}: {e:?}"));
    case.wine_prefix(&prefix, &rt, &session);
    assert_eq!(rec.deps.pending, None, "the stage ran: {:?}", rec.deps);
    assert!(id.starts_with("g-"), "the title's own prefix: {id}");
    assert!(rec.deps.retry.is_empty(), "{:?}", rec.deps);
    assert_eq!(rec.deps.needs, ["needs-redist:openal-2.0.7"]);
    assert_eq!(
        prefix
            .meta
            .applied
            .redists
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["directx-jun2010", "vcrun2022-x64"],
        "AppliedState records the stage"
    );
    assert_eq!(
        wtm_prefix::snapshot::list(&prefix).unwrap().len(),
        1,
        "one snapshot, before the stage's first Wine call"
    );
    let x = core.game_explain(GameId::steam(APP)).await.unwrap();
    assert_eq!(
        x.prefix.map(|p| p.to_string()).as_deref(),
        Some(id.as_str())
    );

    // An update finds everything recorded: no new snapshot, no installer.
    let job = core.steam_install(APP, options.clone()).await.unwrap();
    tokio::time::timeout(bound, core.job_wait(job.job))
        .await
        .expect("the update ended in time")
        .unwrap_or_else(|e| panic!("update: {e:?}"));
    let again = InstallRecord::read(&data, APP).unwrap().expect("a record");
    assert_eq!(again.deps.pending, None, "{:?}", again.deps);
    assert_eq!(wtm_prefix::snapshot::list(&prefix).unwrap().len(), 1);

    // What a launch's `ensure_dependencies` reads, here from a real stage and a real prefix: the
    // record and `AppliedState` agree, so a launch takes no Wine for the stage.
    assert!(
        !again.deps.due_in(&id, &prefix.meta.applied.redists),
        "{:?} against {:?}",
        again.deps,
        prefix.meta.applied
    );
    let drained = sup.drain().await.expect("drain");
    assert!(drained.is_clean(), "{drained:?}");

    // A real `prefix reset` loses the installers while the record still says done: due again.
    let target = PrefixTarget::Prefix(prefix.meta.id.clone());
    let job = core.prefix_reset(target, true).await.unwrap();
    tokio::time::timeout(bound, core.job_wait(job.job))
        .await
        .expect("the reset ended in time")
        .unwrap_or_else(|e| panic!("reset: {e:?}"));
    let reset = wtm_prefix::layout::load(&dir).unwrap_or_else(|e| panic!("{id}: {e:?}"));
    assert!(reset.meta.applied.redists.is_empty(), "{:?}", reset.meta);
    assert!(again.deps.due_in(&id, &reset.meta.applied.redists));

    // A page view's warm leaves a real server up for 30 s, and a real snapshot refuses a served
    // prefix: the stage ends that server first and runs.
    let snapshots = wtm_prefix::snapshot::list(&reset).unwrap().len();
    core.game_warm(GameId::steam(APP)).await.unwrap();
    assert!(
        wtm_prefix::server::server_running(reset.pfx.as_path()),
        "the warm's server"
    );
    let job = core.steam_install(APP, options).await.unwrap();
    tokio::time::timeout(bound, core.job_wait(job.job))
        .await
        .expect("the stage after a warm ended in time")
        .unwrap_or_else(|e| panic!("stage after a warm: {e:?}"));
    let warmed = InstallRecord::read(&data, APP).unwrap().expect("a record");
    assert_eq!(warmed.deps.pending, None, "{:?}", warmed.deps);
    assert_eq!(
        wtm_prefix::snapshot::list(&reset).unwrap().len(),
        snapshots + 1,
        "the stage took its snapshot"
    );
    let drained = sup.drain().await.expect("drain");
    assert!(drained.is_clean(), "{drained:?}");

    case.sweep_runtime(rt.root.as_path());
    let report = case.finish().expect("no leaked Wine process");
    eprintln!("case: {report:?}");
}
