//! The prefix service on fake Wine: the testkit's fake runtime provider and `DirectWineExec`
//! over the fake binaries, a throwaway data root, the compiled catalog.

use super::*;
use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use wtm_model::{ErrorKind, MacVersion, PrefixRole, ValidationReport};
use wtm_testkit::direct::{DirectWineExec, LockPolicy};
use wtm_testkit::fakes::FakeRuntimeProvider;
use wtm_testkit::fixtures::{self, FakeWineBins};

const SIK: &str = "runtime/sikarugir-11.0_1";

fn services(data: &Path) -> (Services, Arc<DirectWineExec>) {
    let session = fixtures::current_session().unwrap();
    let host = Arc::new(
        DirectWineExec::unbound(session, data.join("logs/direct-exec")).with_lock(LockPolicy::None),
    );
    (services_on(data, host.clone()), host)
}

/// The fake runtime provider over the fake binaries, and `host` as `PrefixProcesses`.
fn services_on(data: &Path, host: Arc<dyn PrefixProcesses>) -> Services {
    let bins = FakeWineBins::locate().unwrap();
    let provider =
        FakeRuntimeProvider::with_catalog(catalog().unwrap(), data, MacVersion::new(26, 6, 0))
            .with_fake_binaries(bins);
    let seams = Seams::new()
        .with_runtime_provider(Arc::new(provider))
        .with_prefix_processes(host);
    let bus = EventBus::new();
    Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(data.to_path_buf()),
        seams,
    }
}

/// The product's `PrefixProcesses` since WP-1.5 (`CoreConfig::product`): the supervisor, here over
/// fake Wine, with the product's session, a private Wine lock and short quiet timings.
fn supervisor(data: &Path) -> wtm_supervisor::Supervisor {
    use wtm_supervisor::{DevLockPolicy, SupervisorConfig, Timings};
    let cfg = SupervisorConfig::new(
        wtm_supervisor::config::current_session().unwrap(),
        data,
        &data.join("logs"),
        catalog().unwrap().signatures.clone(),
    )
    .with_lock(DevLockPolicy::At(data.join("wine.lock")))
    .with_timings(Timings {
        quiet_after_exit: Duration::from_millis(300),
        quiet_poll: Duration::from_millis(100),
        drain_grace: Duration::from_millis(500),
        quiet_wait: Duration::from_secs(2),
        ..Timings::default()
    });
    wtm_supervisor::Supervisor::with_displays(
        cfg,
        std::sync::Arc::new(wtm_supervisor::os::SystemOs),
        wtm_supervisor::displays::SetDisplays::fixed(),
    )
}

/// Marks the template ready when `cargo xtask testapps` has not built the canary programs (fake
/// Wine imitates them by name, but the template copies the real files into its clone).
fn force_ready(data: &Path, t: &wtm_model::TemplateId) {
    let tdir = tmpl::template_dir(data, t);
    let mut report: ValidationReport = wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
    if !report.ready {
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
    }
}

async fn done(s: &Services, job: Result<JobIdDto, CoreError>) -> Result<JobResult, CoreError> {
    let job = job?;
    s.jobs.wait(job.job).await.map(|d| d.result)
}

fn sik() -> ArtifactId {
    ArtifactId::new(SIK).unwrap()
}

/// A minimal x64 PE whose `.rdata` names `dlls` (as the library's tests build them).
fn pe(dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&0x8664u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0x6000_0000u32.to_le_bytes());
    b.extend_from_slice(&[0u8; 8]);
    b.extend_from_slice(&240u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 2]);
    b.extend_from_slice(&[0u8; 240]);
    for d in dlls {
        b.push(0);
        b.extend_from_slice(d.as_bytes());
    }
    b.push(0);
    b
}

/// A Steam title as the install job leaves it (`steam/library/SteamLibrary/steamapps`: the files and the acf).
fn steam_install(data: &Path, appid: u32, name: &str, files: &[(&str, Vec<u8>)]) {
    let steamapps = wtm_model::default_steamapps(data);
    let root = steamapps.join("common").join(name);
    for (rel, bytes) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    wtm_steam::acf::AppManifest {
        appid,
        name: name.into(),
        state_flags: 4,
        installdir: name.into(),
        last_updated: 1_793_000_000,
        size_on_disk: 1,
        buildid: 1_234,
        last_owner: "0".into(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".into(),
    }
    .write_to(&steamapps)
    .unwrap();
}

/// Red Eclipse 2 (DRM-free: its own game prefix) and Fallout Shelter (Steamworks: the Steam
/// prefix), installed in `data`'s default Steam library.
fn two_steam_titles(data: &Path) {
    steam_install(
        data,
        967460,
        "Red Eclipse 2",
        &[("bin/amd64/redeclipse.exe", pe(&["opengl32.dll"]))],
    );
    steam_install(
        data,
        588430,
        "Fallout Shelter",
        &[
            ("FalloutShelter.exe", pe(&["d3d11.dll"])),
            (
                "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                b"MZ".to_vec(),
            ),
        ],
    );
}

/// Whether `cargo xtask testapps` has built the canary programs (fake Wine imitates them by name,
/// but the template copies the real files into its clone).
fn testapps_built() -> bool {
    TestApps::from_env().exe("hello64.exe").is_file()
        && TestApps::from_env().exe("hello32.exe").is_file()
}

#[tokio::test(flavor = "multi_thread")]
async fn template_build_reports_the_canaries_and_prefixes_clone_a_ready_template() {
    let d = tempfile::tempdir().unwrap();
    let (s, host) = services(d.path());
    let r = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap();
    let JobResult::Template(t) = r else {
        panic!("{r:?}")
    };
    assert_eq!(t.runtime, sik());
    assert!(!t.reused);
    assert_eq!(
        t.template.to_string(),
        format!("tmpl-67e29fb3-r{}", tmpl::TEMPLATE_REV)
    );
    let built = testapps_built();
    assert_eq!(t.ready, built, "{t:?}");
    // hello64 and hello32 always run; the renderer canaries need installed renderer artifacts.
    assert_eq!(t.canaries_passed + t.canaries_failed, 3, "{t:?}");
    let tdir = tmpl::template_dir(d.path(), &t.template);
    assert!(tdir.join("wintomac-prefix.toml").is_file());
    if !built {
        // Not ready: creating a prefix from it is refused.
        let e = done(
            &s,
            prefix_create(
                &s,
                PrefixCreateRequest {
                    target: PrefixCreateTarget::Scratch("m1-clone".into()),
                    runtime: None,
                },
            )
            .await,
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
        // Pretend the canaries passed, so the rest of the flow can run.
        let mut report: ValidationReport =
            wtm_prefix::template::read_report(&tdir).unwrap().unwrap();
        report.ready = true;
        wtm_prefix::template::write_report(&tdir, &report).unwrap();
    }
    // Reused without --rebuild.
    let JobResult::Template(again) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(again.reused);
    assert_eq!(again.elapsed, Millis(0));

    // A scratch prefix: an Open clone of the template.
    let r = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Scratch("M1 clone".into()),
                runtime: None,
            },
        )
        .await,
    )
    .await
    .unwrap();
    let JobResult::PrefixCreated(c) = r else {
        panic!("{r:?}")
    };
    assert_eq!(c.prefix.as_str(), "s-m1-clone-67e29fb3");
    assert_eq!(c.runtime, sik());
    assert!(c.elapsed.0 < 5_000, "{c:?}");
    // A game prefix: named after the library's slug (WP-1.2 item 10), Scoped (no z:). A game
    // that runs in the Steam prefix has none, and one the library lacks is not found.
    two_steam_titles(d.path());
    let game = GameId::steam(967460);
    let e = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Game(GameId::steam(588430)),
                runtime: None,
            },
        )
        .await,
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
    let e = prefix_create(
        &s,
        PrefixCreateRequest {
            target: PrefixCreateTarget::Game(GameId::steam(1)),
            runtime: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
    let JobResult::PrefixCreated(g) = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Game(game.clone()),
                runtime: Some(sik()),
            },
        )
        .await,
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert_eq!(g.prefix.as_str(), "g-red-eclipse-2-67e29fb3");
    let gdir = layout::prefix_dir(d.path(), &g.prefix);
    assert!(std::fs::symlink_metadata(gdir.join("pfx/dosdevices/z:")).is_err());
    let meta = layout::read_meta(&gdir).unwrap().unwrap();
    assert_eq!(meta.role, PrefixRole::Game { game: game.clone() });
    // Creating the same prefix again is a conflict.
    let e = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Game(game.clone()),
                runtime: None,
            },
        )
        .await,
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Conflict);

    // list: the template and both prefixes.
    let list = prefixes_list(&s).await.unwrap();
    let roles: Vec<(&str, PrefixRoleView)> = list.iter().map(|p| (p.id.as_str(), p.role)).collect();
    assert_eq!(roles.len(), 3, "{roles:?}");
    assert_eq!(list[0].role, PrefixRoleView::Template);
    assert!(list[0].template.is_none());
    let gview = list
        .iter()
        .find(|p| p.game.as_ref() == Some(&game))
        .unwrap();
    assert_eq!(gview.template.as_ref(), Some(&t.template));
    assert!(gview.size.0 > 0);
    // A prefix whose marker is damaged is skipped by the list, and naming it reports why.
    let broken = PrefixId::scratch("broken", "67e29fb3").unwrap();
    let bdir = layout::prefix_dir(d.path(), &broken);
    std::fs::create_dir_all(bdir.join("pfx")).unwrap();
    std::fs::write(bdir.join(layout::MARKER), "schema = ").unwrap();
    assert_eq!(prefixes_list(&s).await.unwrap().len(), 3);
    let e = snapshots_list(&s, PrefixTarget::Prefix(broken))
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Integrity, "{e:?}");
    std::fs::remove_dir_all(&bdir).unwrap();

    // snapshot → snapshots → rollback → delete, addressed by game id.
    let target = PrefixTarget::Game(game.clone());
    std::fs::write(gdir.join("pfx/drive_c/save.dat"), "v1").unwrap();
    let snapshot_job = prefix_snapshot(&s, target.clone()).await;
    // The label names the prefix for the CLI; the title names the game (M4.5 polish item 1).
    let title = |job: wtm_model::JobId| {
        let v = s.jobs.snapshot().into_iter().find(|v| v.id == job).unwrap();
        (v.label, v.title)
    };
    let (label, shown) = title(snapshot_job.as_ref().unwrap().job);
    assert_eq!(label, format!("Snapshotting {}", g.prefix));
    assert_eq!(shown, "Saving a restore point of Red Eclipse 2");
    let JobResult::PrefixChanged(snap) = done(&s, snapshot_job).await.unwrap() else {
        panic!()
    };
    assert_eq!(snap.action, PrefixAction::Snapshot);
    let snap_id = snap.snapshot.unwrap();
    std::fs::write(gdir.join("pfx/drive_c/save.dat"), "v2").unwrap();
    let snaps = snapshots_list(&s, target.clone()).await.unwrap();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].id, snap_id);
    assert!(snaps[0].created.ends_with('Z'));
    done(
        &s,
        prefix_rollback(&s, target.clone(), snap_id.clone()).await,
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(gdir.join("pfx/drive_c/save.dat")).unwrap(),
        "v1"
    );
    // Templates are not snapshot, rolled back or deleted through `prefix`.
    let tid = PrefixTarget::Prefix(t.template.prefix_id());
    let e = done(&s, prefix_delete(&s, tid, false).await)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
    // The message says what the job would have done: a delete deletes, it does not restore.
    assert!(
        e.message.ends_with("rebuilt rather than deleted"),
        "{}",
        e.message
    );
    // The CLI's way names the template's runtime, which `template build` needs.
    assert_eq!(
        e.detail.as_deref(),
        Some(
            format!(
                "rebuild it with `jmac template build {} --rebuild`",
                t.runtime
            )
            .as_str()
        ),
        "{e:?}"
    );
    let JobResult::PrefixChanged(del) = done(&s, prefix_delete(&s, target.clone(), true).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(del.kept_saves);
    assert!(!gdir.exists());
    let e = prefix_snapshot(&s, target).await.unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
    // "Reset prefix (keep saves)": the saves stay, the rest is the template again, and the
    // state before it is a snapshot that undoes it.
    let sdir = layout::prefix_dir(d.path(), &c.prefix);
    let (user, _) = owner_names().unwrap();
    let save = sdir.join(format!("pfx/drive_c/users/{user}/Documents/slot.sav"));
    std::fs::write(&save, "kept").unwrap();
    std::fs::write(sdir.join("pfx/drive_c/stray.txt"), "gone").unwrap();
    let reset_job = prefix_reset(&s, PrefixTarget::Prefix(c.prefix.clone()), true).await;
    let (label, shown) = title(reset_job.as_ref().unwrap().job);
    assert_eq!(label, format!("Resetting {} (keeping saves)", c.prefix));
    assert_eq!(
        shown,
        "Resetting the settings of a test setup (keeping saves)"
    );
    let JobResult::PrefixChanged(r) = done(&s, reset_job).await.unwrap() else {
        panic!()
    };
    assert_eq!(r.action, PrefixAction::Reset);
    assert!(r.kept_saves);
    assert_eq!(std::fs::read_to_string(&save).unwrap(), "kept");
    assert!(!sdir.join("pfx/drive_c/stray.txt").exists());
    let undo = r.snapshot.unwrap();
    let snaps = snapshots_list(&s, PrefixTarget::Prefix(c.prefix.clone()))
        .await
        .unwrap();
    assert_eq!(
        snaps.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
        [undo.as_str()]
    );
    // The full reset drops the saves; a missing prefix is not found before any job starts.
    done(
        &s,
        prefix_reset(&s, PrefixTarget::Prefix(c.prefix.clone()), false).await,
    )
    .await
    .unwrap();
    assert!(!save.exists());
    let e = prefix_reset(&s, PrefixTarget::Game(game), true)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
    host.drain().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_runtimes_are_refused_before_a_job_starts() {
    let d = tempfile::tempdir().unwrap();
    let (s, _host) = services(d.path());
    let e = template_build(&s, ArtifactId::new("renderer/dxmt-0.80").unwrap(), false)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
    let e = template_build(&s, ArtifactId::new("runtime/nope-1").unwrap(), false)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
    // No PrefixProcesses wired: the slot's owner is named.
    let bus = EventBus::new();
    let bare = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(d.path().to_path_buf()),
        seams: Seams::new(),
    };
    let e = template_build(&bare, sik(), false).await.unwrap_err();
    assert!(crate::is_not_implemented(&e));
}

/// A prefix job loads the prefix again once it holds the lock, so it acts on a change another
/// process made while it waited (here: the snapshot records the newer meta).
#[tokio::test(flavor = "multi_thread")]
async fn a_prefix_job_acts_on_the_prefix_as_it_is_once_locked() {
    let d = tempfile::tempdir().unwrap();
    let (s, _host) = services(d.path());
    let rt = fixtures::sikarugir(&d.path().join("elsewhere"));
    let id = PrefixId::scratch("locked", &rt.spec.artifact.sha8()).unwrap();
    let meta = fixtures::prefix_meta(
        id.clone(),
        PrefixRole::Scratch,
        &rt,
        wtm_model::SyncMode::Msync,
    );
    let mut p = InstalledPrefix::at(
        meta,
        wtm_model::UnixPath::new(layout::prefix_dir(d.path(), &id)).unwrap(),
    );
    std::fs::create_dir_all(p.pfx.as_path().join("drive_c")).unwrap();
    layout::write_meta(&p).unwrap();
    let held = PrefixLock::acquire(d.path(), &format!("prefix-{id}"), LOCK_WAIT).unwrap();
    let job = prefix_snapshot(&s, PrefixTarget::Prefix(id.clone()))
        .await
        .unwrap();
    // While the job waits for the lock, "another process" changes the prefix.
    tokio::time::sleep(Duration::from_millis(300)).await;
    p.meta.profile_rev = 42;
    layout::write_meta(&p).unwrap();
    drop(held);
    let JobResult::PrefixChanged(c) = s.jobs.wait(job.job).await.unwrap().result else {
        panic!()
    };
    let snap = p
        .dir
        .as_path()
        .join(wtm_prefix::layout::SNAPSHOTS)
        .join(c.snapshot.unwrap());
    assert_eq!(layout::load(&snap).unwrap().meta.profile_rev, 42);
}

fn installed(id: &str, kind: ArtifactKind, data: &Path) -> InstalledArtifact {
    let c = catalog().unwrap();
    let artifact = c.artifact_ref(&ArtifactId::new(id).unwrap()).unwrap();
    InstalledArtifact {
        root: wtm_model::UnixPath::new(wtm_store::Paths::custom(data).artifact_dir(&artifact))
            .unwrap(),
        artifact,
        kind,
    }
}

/// Step 8 (§8.1): the hook builds the runtime's template, applies to runtimes and renderers (a
/// renderer validates the kept templates), and is not registered without a `PrefixProcesses`.
#[tokio::test(flavor = "multi_thread")]
async fn the_step_8_hook_builds_the_template_of_a_runtime() {
    let d = tempfile::tempdir().unwrap();
    let (s, host) = services(d.path());
    let hook = template_hook(&s).expect("a hook with PrefixProcesses wired");
    assert_eq!(hook.name(), "build-template");
    let rt = installed(SIK, ArtifactKind::Runtime, d.path());
    assert!(hook.applies(&rt));
    let renderer = installed("renderer/dxmt-0.80", ArtifactKind::Renderer, d.path());
    assert!(hook.applies(&renderer));
    assert!(!hook.applies(&installed(
        "component/steamsetup-20240520",
        ArtifactKind::Component,
        d.path()
    )));
    // No template yet: a renderer's step 8 builds none.
    hook.prepare(&renderer, &JobCx::detached()).await.unwrap();
    assert!(!tmpl::templates_dir(d.path()).exists());
    let r = hook.prepare(&rt, &JobCx::detached()).await;
    let id = tmpl::template_id(&rt.artifact);
    assert!(
        tmpl::template_dir(d.path(), &id)
            .join("wintomac-prefix.toml")
            .is_file()
    );
    if testapps_built() {
        r.unwrap();
        // A ready template is kept: the second run (an import of an installed build) is quick.
        hook.prepare(&rt, &JobCx::detached()).await.unwrap();
        // A renderer's step 8 keeps it too (nothing is left to validate here).
        hook.prepare(&renderer, &JobCx::detached()).await.unwrap();
    } else {
        // Not ready (no canary programs): the step fails and the next install retries it.
        assert_eq!(r.unwrap_err().kind, wtm_model::ErrorKind::Conflict);
    }
    host.drain().await.unwrap();
    let bus = EventBus::new();
    let bare = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(d.path().to_path_buf()),
        seams: Seams::new(),
    };
    assert!(template_hook(&bare).is_none());
}

/// A runtime reaching step 8 while its dylib provider is still being installed (an import runs
/// a few installs at once) waits for that install's artifact lock.
#[tokio::test(flavor = "multi_thread")]
async fn the_step_8_hook_waits_for_a_running_provider_install() {
    let d = tempfile::tempdir().unwrap();
    let (s, host) = services(d.path());
    let hook = template_hook(&s).unwrap();
    let c = catalog().unwrap();
    let spec = c
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str() == SIK)
        .unwrap();
    let provider = &spec.requires[0].artifact;
    let locks = Locks::new(wtm_store::Paths::custom(d.path()).locks());
    let held = locks
        .try_acquire(
            &artifact_resource(provider),
            wtm_store::locks::LockMode::Exclusive,
        )
        .unwrap()
        .unwrap();
    let rt = installed(SIK, ArtifactKind::Runtime, d.path());
    let task = tokio::spawn({
        let hook = hook.clone();
        let rt = rt.clone();
        async move { hook.prepare(&rt, &JobCx::detached()).await }
    });
    tokio::time::sleep(Duration::from_millis(600)).await;
    let id = tmpl::template_id(&rt.artifact);
    assert!(!task.is_finished(), "waits while {provider} is installing");
    assert!(!tmpl::template_dir(d.path(), &id).exists());
    drop(held);
    let r = task.await.unwrap();
    assert!(
        tmpl::template_dir(d.path(), &id)
            .join("wintomac-prefix.toml")
            .is_file(),
        "{r:?}"
    );
    host.drain().await.unwrap();
}

/// The same jobs on the product's `PrefixProcesses` (the supervisor, over fake Wine): the template
/// build attaches its build and probe prefixes, runs `wineboot -i` and the canaries through the
/// supervisor's hosts and stops them; prefixes then clone the template. Nothing is left running.
#[tokio::test(flavor = "multi_thread")]
async fn template_build_and_prefix_create_run_on_the_supervisor() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), true).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(t.canaries_passed + t.canaries_failed, 3, "{t:?}");
    assert_eq!(t.ready, testapps_built(), "{t:?}");
    let tdir = tmpl::template_dir(d.path(), &t.template);
    assert!(tdir.join("wintomac-prefix.toml").is_file());
    // The build's and the probes' scratch prefixes are gone; only the template is left.
    let left: Vec<String> = std::fs::read_dir(tmpl::templates_dir(d.path()))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    assert_eq!(left, vec![t.template.to_string()], "{left:?}");
    force_ready(d.path(), &t.template);
    let JobResult::PrefixCreated(c) = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Scratch("on-sup".into()),
                runtime: None,
            },
        )
        .await,
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert_eq!(c.template, t.template);
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// A launch plan for `prefix` on Sikarugir (the testkit's contract plan; `D:\hello64.exe`).
fn launch_plan_for(prefix: &PrefixId, ops: Vec<wtm_model::PrefixOp>) -> LaunchPlan {
    let c = catalog().unwrap();
    let rt = c.artifact_ref(&sik()).unwrap();
    let mut plan = wtm_testkit::contract::harnesses::plan_for(
        prefix,
        wtm_model::EnvSet::new(),
        rt,
        wtm_model::Program {
            exe: wtm_model::DosPath::new("D:\\hello64.exe").unwrap(),
            args: Vec::new(),
            cwd: None,
        },
    );
    plan.prefix_ops = ops;
    plan
}

fn drive(pfx: &Path, letter: &str) -> Option<PathBuf> {
    std::fs::read_link(pfx.join("dosdevices").join(letter)).ok()
}

/// The `<x>::` names in `pfx`'s `dosdevices` (raw device links and reservations), sorted.
fn device_links(pfx: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with("::"))
        .collect();
    v.sort();
    v
}

/// The composer's step 3 on the supervisor: a missing launch prefix is cloned from the ready
/// template (Scoped, `d:` → the program's directory) and attached; a later launch moves `d:`,
/// reconciles the plan's ops (a dropped one is undone), and refuses ops it cannot apply before
/// changing anything; a prefix on another runtime and a template id are refused.
#[tokio::test(flavor = "multi_thread")]
async fn ensure_for_launch_creates_maps_reconciles_and_attaches() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let id = PrefixId::scratch("exe", "67e29fb3").unwrap();
    let one = UnixPath::new(d.path().join("games/one")).unwrap();
    let two = UnixPath::new(d.path().join("games/two")).unwrap();
    let i_dir = UnixPath::new(d.path().join("games/extra-i")).unwrap();

    // 1. Missing: created from the template and attached (the supervisor can start its server).
    let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap();
    assert_eq!(p.meta.template, t.template);
    assert_eq!(p.meta.role, PrefixRole::Scratch);
    let pfx = p.pfx.as_path().to_path_buf();
    assert_eq!(drive(&pfx, "d:"), Some(one.as_path().to_path_buf()));
    assert_eq!(drive(&pfx, "z:"), None, "Scoped: no z:");
    assert!(p.meta.applied.ops.is_empty());
    sup.ensure_server(&id, wtm_model::Linger::GAME)
        .await
        .unwrap();
    sup.stop(&id, wtm_model::StopTarget::All, wtm_model::StopMode::Kill)
        .await
        .unwrap();

    // 2. Another program directory and an op: d: moves, the op is applied and recorded.
    let extra = wtm_model::PrefixOp::Drive {
        letter: DriveLetter::I,
        target: Some(i_dir.clone()),
    };
    // The plan's winetricks verbs go to WP-4.3's stage first; its stub runs none, so nothing
    // is recorded.
    let mut plan = launch_plan_for(&id, vec![extra.clone()]);
    plan.winetricks = vec!["vcrun2019".into()];
    let p = ensure_for_launch(&s, &plan, Some(&two)).await.unwrap();
    assert_eq!(drive(&pfx, "d:"), Some(two.as_path().to_path_buf()));
    assert_eq!(drive(&pfx, "i:"), Some(i_dir.as_path().to_path_buf()));
    assert_eq!(p.meta.applied.ops, vec![extra.clone()]);
    assert!(p.meta.applied.winetricks.is_empty());
    let on_disk = layout::load(p.dir.as_path()).unwrap();
    assert_eq!(on_disk.meta.applied.ops, vec![extra]);
    assert!(matches!(&on_disk.meta.drives, DrivePolicy::Scoped { map } if map.len() == 1));

    // 3. The op is dropped from the plan: undone.
    let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&two))
        .await
        .unwrap();
    assert_eq!(drive(&pfx, "i:"), None);
    assert!(p.meta.applied.ops.is_empty());

    // 3b. A runtime that ships `share/wine` (wine-mono, wine-gecko): the next launch maps `y:` to
    // it, still with no `z:` (R22, contract-changes "WP-1.7" item 32).
    let rt = ctx(&s)
        .unwrap()
        .runtime(&sik(), &JobCx::detached())
        .await
        .unwrap();
    let share = rt
        .root
        .join(&rt.spec.layout.root)
        .as_path()
        .join("share/wine");
    std::fs::create_dir_all(share.join("mono")).unwrap();
    let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&two))
        .await
        .unwrap();
    assert_eq!(drive(&pfx, "y:"), Some(share.clone()));
    assert_eq!(drive(&pfx, "d:"), Some(two.as_path().to_path_buf()));
    assert_eq!(drive(&pfx, "z:"), None, "Scoped: no z:");
    assert!(
        matches!(&p.meta.drives, DrivePolicy::Scoped { map } if map.len() == 2),
        "{:?}",
        p.meta.drives
    );

    // 4. An op reconcile cannot apply yet: refused, nothing changed.
    let file = wtm_model::PrefixOp::File(wtm_model::FileEdit {
        path: "C:/x.ini".into(),
        format: wtm_model::FileFormat::Ini,
        section: Some("s".into()),
        key: "k".into(),
        value: Some("v".into()),
    });
    let e = ensure_for_launch(&s, &launch_plan_for(&id, vec![file]), Some(&one))
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");

    // 5. A prefix bound to another runtime than the plan's, and a template id, are refused.
    let mut moved = layout::load(p.dir.as_path()).unwrap();
    moved.meta.runtime = catalog()
        .unwrap()
        .artifact_ref(&ArtifactId::new("runtime/gcenx-wine-devel-11.21").unwrap())
        .unwrap();
    layout::write_meta(&moved).unwrap();
    let e = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
    let e = ensure_for_launch(
        &s,
        &launch_plan_for(&t.template.prefix_id(), Vec::new()),
        Some(&one),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// `d:` moves to the program's directory, `y:` names the runtime's `share/wine` (R22), other
/// letters stay, and an `Open` prefix becomes Scoped.
#[test]
fn launch_drives_move_d_add_y_keep_other_letters_and_scope_an_open_prefix() {
    let root = UnixPath::new("/games/one").unwrap();
    let map = |l: char, t: &str| DriveMap {
        letter: DriveLetter::new(l).unwrap(),
        target: UnixPath::new(t).unwrap(),
    };
    let y = map('y', "/rt/wswine.bundle/share/wine");
    assert_eq!(
        launch_drives(&DrivePolicy::Open, &root, None),
        Some(DrivePolicy::Scoped {
            map: vec![map('d', "/games/one")]
        })
    );
    assert_eq!(
        launch_drives(&DrivePolicy::Open, &root, Some(&y)),
        Some(DrivePolicy::Scoped {
            map: vec![map('d', "/games/one"), y.clone()]
        })
    );
    let have = DrivePolicy::Scoped {
        map: vec![map('i', "/e"), map('d', "/old")],
    };
    assert_eq!(
        launch_drives(&have, &root, None),
        Some(DrivePolicy::Scoped {
            map: vec![map('i', "/e"), map('d', "/games/one")]
        })
    );
    // A prefix WP-1.2 scoped before `y:` existed (d: right, no y:) gains it; an old y: moves.
    let same = DrivePolicy::Scoped {
        map: vec![map('d', "/games/one")],
    };
    assert_eq!(launch_drives(&same, &root, None), None);
    assert_eq!(
        launch_drives(&same, &root, Some(&y)),
        Some(DrivePolicy::Scoped {
            map: vec![map('d', "/games/one"), y.clone()]
        })
    );
    let moved = DrivePolicy::Scoped {
        map: vec![map('y', "/old-rt/share/wine"), map('d', "/games/one")],
    };
    assert_eq!(
        launch_drives(&moved, &root, Some(&y)),
        Some(DrivePolicy::Scoped {
            map: vec![map('d', "/games/one"), y.clone()]
        })
    );
    let both = DrivePolicy::Scoped {
        map: vec![y.clone(), map('d', "/games/one")],
    };
    assert_eq!(launch_drives(&both, &root, Some(&y)), None);
}

/// The Steam client host's prefix source (§9.6, contract-changes "WP-1.8b" item 6): the user's
/// `steam-local-<rt8>` (role `SteamClient` with no account) or `--scratch`'s `s-steam-<rt8>`,
/// cloned from the ready template with the catalog's drives, Scoped since R20's verdict
/// (contract-changes "M3 sitting edits" item 1): `c:` and the library letter, no `z:` (this
/// runtime has no `share/wine`, so no `y:`); created once, then found; removed on `rebuild`.
#[tokio::test(flavor = "multi_thread")]
async fn the_steam_prefix_source_creates_finds_and_removes_the_steam_prefix() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let cx = JobCx::detached();
    for (scratch, id, role) in [
        (
            false,
            "steam-local-67e29fb3",
            PrefixRole::SteamClient { account: None },
        ),
        (true, "s-steam-67e29fb3", PrefixRole::Scratch),
    ] {
        let src = steam_prefix_source(&s, &sik(), scratch).await.unwrap();
        assert_eq!(src.id().as_str(), id);
        assert!(src.existing().await.unwrap().is_none());
        let made = src.create(&cx).await.unwrap();
        let library = d.path().join("steam/library");
        assert_eq!(made.prefix.meta.role, role);
        assert_eq!(
            made.prefix.meta.drives,
            DrivePolicy::Scoped {
                map: vec![DriveMap {
                    letter: DriveLetter::S,
                    target: UnixPath::new(&library).unwrap(),
                }]
            }
        );
        assert_eq!(made.prefix.meta.template, t.template);
        assert_eq!(made.runtime.spec.artifact.id, sik());
        assert_eq!(drive(made.prefix.pfx.as_path(), "z:"), None);
        // One letter per library folder (§9.6), and the folder exists.
        assert_eq!(
            drive(made.prefix.pfx.as_path(), "s:"),
            Some(library.clone())
        );
        assert!(library.is_dir());
        assert_eq!(src.existing().await.unwrap(), Some(made.clone()));
        // A lost letter comes back when the prefix is found again.
        std::fs::remove_file(made.prefix.pfx.as_path().join("dosdevices/s:")).unwrap();
        src.existing().await.unwrap();
        assert_eq!(
            drive(made.prefix.pfx.as_path(), "s:"),
            Some(library.clone())
        );
        let e = src.create(&cx).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
        src.remove(&cx).await.unwrap();
        assert!(!made.prefix.dir.as_path().exists());
        assert!(src.existing().await.unwrap().is_none());
        src.remove(&cx).await.unwrap();
    }
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// R20 (WP-3.3 task 3): with `steam_prefix.drives = "scoped"` the Steam prefix is exactly `c:`,
/// one letter per library folder and the runtime's `y:`, with no `z:`; an existing `Open` Steam
/// prefix is brought to it when it is found with no server running, and the library letter
/// never takes `y:`.
#[tokio::test(flavor = "multi_thread")]
async fn a_scoped_steam_prefix_has_c_the_library_letters_and_y_only() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let c = ctx(&s).unwrap();
    let cx = JobCx::detached();
    let rt = c.runtime(&sik(), &cx).await.unwrap();
    let share = rt
        .root
        .join(&rt.spec.layout.root)
        .as_path()
        .join("share/wine");
    std::fs::create_dir_all(share.join("mono")).unwrap();
    use wtm_model::DrivePolicyPref;
    use wtm_steam::client::prefix::SteamPrefixSource as _;
    let open = steam_prefix_for(c.clone(), rt.clone(), false, DrivePolicyPref::Open).unwrap();
    let made = open.create(&cx).await.unwrap();
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    assert_eq!(drive(&pfx, "z:"), Some(PathBuf::from("/")));
    let scoped = steam_prefix_for(c, rt, false, DrivePolicyPref::Scoped).unwrap();
    let found = scoped.existing().await.unwrap().unwrap();
    let library = d.path().join("steam/library");
    let mut entries: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    let letters: Vec<&String> = entries.iter().filter(|n| !n.ends_with("::")).collect();
    assert_eq!(letters, ["c:", "s:", "y:"]);
    // Every other letter Wine's mountmgr could hand a mounted volume is reserved
    // (contract-changes "M3 sitting: host volume letters").
    let reserved: Vec<String> = ('d'..='z')
        .filter(|c| !"sy".contains(*c))
        .map(|c| format!("{c}::"))
        .collect();
    let devices: Vec<&String> = entries.iter().filter(|n| n.ends_with("::")).collect();
    assert_eq!(devices, reserved.iter().collect::<Vec<_>>());
    assert_eq!(
        drive(&pfx, "e::"),
        Some(PathBuf::from(wtm_prefix::drives::RESERVED_TARGET))
    );
    assert_eq!(drive(&pfx, "s:"), Some(library.clone()));
    assert_eq!(drive(&pfx, "y:"), Some(share.clone()));
    assert_eq!(
        found.prefix.meta.drives,
        DrivePolicy::Scoped {
            map: vec![
                DriveMap {
                    letter: DriveLetter::S,
                    target: UnixPath::new(&library).unwrap(),
                },
                DriveMap {
                    letter: DriveLetter::new('y').unwrap(),
                    target: UnixPath::new(&share).unwrap(),
                },
            ]
        }
    );
    assert_eq!(
        layout::load(found.prefix.dir.as_path()).unwrap(),
        found.prefix
    );
    // And back to Open (`steam_prefix.drives = "open"` reverts the R20 flip).
    let open_again = steam_prefix_for(
        ctx(&s).unwrap(),
        found.runtime.clone(),
        false,
        DrivePolicyPref::Open,
    )
    .unwrap();
    let back = open_again.existing().await.unwrap().unwrap();
    assert_eq!(back.prefix.meta.drives, DrivePolicy::Open);
    assert_eq!(drive(&pfx, "z:"), Some(PathBuf::from("/")));
    assert_eq!(drive(&pfx, "s:"), Some(library));
    assert_eq!(
        device_links(&pfx),
        Vec::<String>::new(),
        "the Scoped reservations go with the flip"
    );
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// The launch check (§7.6): a truncated hive refuses the launch with `Integrity` and the command
/// that fixes it (the reset while the prefix has no snapshot, then the snapshot to roll back to);
/// after the rollback it launches again. An `Open` plan (`Z:\…`, `runtime.drives = "open"`)
/// makes the prefix `Open`, with none of its Scoped reservations left (so Wine's mountmgr gives
/// a mounted volume a letter as in any `Open` prefix), and a Scoped plan scopes it again with its
/// `d:` and reservations (R9, WP-3.3 task 4). A `system.reg` that passes the launch check but
/// does not parse leaves mountmgr's letter types in place and the launch goes on (contract-
/// changes "M3 sitting: host volume letters").
#[tokio::test(flavor = "multi_thread")]
async fn ensure_for_launch_offers_a_restore_and_follows_open_plans() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let id = PrefixId::scratch("exe", "67e29fb3").unwrap();
    let one = UnixPath::new(d.path().join("games/one")).unwrap();
    let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap();
    let pfx = p.pfx.as_path().to_path_buf();
    let user_reg = pfx.join("user.reg");
    let good = std::fs::read(&user_reg).unwrap();
    std::fs::write(&user_reg, &good[..good.len() - 3]).unwrap();
    let e = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Integrity, "{e:?}");
    let detail = e.detail.clone().unwrap();
    assert!(
        detail.contains(&format!("jmac prefix reset {id} --keep-saves")),
        "{detail}"
    );
    // With a snapshot taken before the damage, the offer is to roll back to it.
    std::fs::write(&user_reg, &good).unwrap();
    let JobResult::PrefixChanged(snap) = done(
        &s,
        prefix_snapshot(&s, PrefixTarget::Prefix(id.clone())).await,
    )
    .await
    .unwrap() else {
        panic!()
    };
    let snap = snap.snapshot.unwrap();
    std::fs::write(&user_reg, &good[..good.len() - 3]).unwrap();
    let e = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap_err();
    assert!(
        e.detail
            .as_deref()
            .unwrap()
            .contains(&format!("jmac prefix rollback {id} {snap}")),
        "{e:?}"
    );
    done(
        &s,
        prefix_rollback(&s, PrefixTarget::Prefix(id.clone()), snap).await,
    )
    .await
    .unwrap();
    ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap();

    // An Open plan: z: → /, d: kept; a Scoped plan again: no z:, d: as planned.
    let mut open_plan = launch_plan_for(&id, Vec::new());
    open_plan.program.exe = wtm_model::DosPath::new(format!(
        "Z:{}\\hello64.exe",
        one.as_str().replace('/', "\\")
    ))
    .unwrap();
    assert_eq!(
        drive(&pfx, "e::"),
        Some(PathBuf::from(wtm_prefix::drives::RESERVED_TARGET)),
        "Scoped: reserved"
    );
    let p = ensure_for_launch(&s, &open_plan, Some(&one)).await.unwrap();
    assert_eq!(p.meta.drives, DrivePolicy::Open);
    assert_eq!(drive(&pfx, "z:"), Some(PathBuf::from("/")));
    assert_eq!(drive(&pfx, "d:"), Some(one.as_path().to_path_buf()));
    assert_eq!(device_links(&pfx), Vec::<String>::new(), "no reservation");
    let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap();
    assert!(matches!(p.meta.drives, DrivePolicy::Scoped { .. }));
    assert_eq!(drive(&pfx, "z:"), None);
    assert_eq!(
        drive(&pfx, "e::"),
        Some(PathBuf::from(wtm_prefix::drives::RESERVED_TARGET))
    );
    // mountmgr's types in a hive the launch check passes but that does not parse: they stay.
    let sys = pfx.join("system.reg");
    let good = std::fs::read(&sys).unwrap();
    let mut bad = good.clone();
    bad.extend_from_slice(b"\n[Software\\\\Wine\\\\Drives] 1\n\"e:\"=\"floppy\"\nnot a value\n");
    std::fs::write(&sys, &bad).unwrap();
    std::os::unix::fs::symlink("/Volumes/Bambu", pfx.join("dosdevices/e:")).unwrap();
    ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&one))
        .await
        .unwrap();
    assert_eq!(drive(&pfx, "e:"), None, "the links are held");
    assert_eq!(
        std::fs::read(&sys).unwrap(),
        bad,
        "the hive is left as it is"
    );
    std::fs::write(&sys, &good).unwrap();
    // A prefix an Open plan creates is Open from the start.
    let fresh = PrefixId::scratch("open", "67e29fb3").unwrap();
    let mut plan = open_plan.clone();
    plan.prefix = fresh.clone();
    let p = ensure_for_launch(&s, &plan, Some(&one)).await.unwrap();
    assert_eq!(p.meta.drives, DrivePolicy::Open);
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// §10.5 "Success": a window and 120 s alive, or, after 30 s, a user stop or the game's own
/// exit 0 (quitting from its menu), window or not.
#[test]
fn a_good_session_is_a_window_and_two_minutes_or_a_stop_or_exit_0_after_thirty_seconds() {
    use wtm_model::Outcome;
    let secs = Duration::from_secs;
    assert!(good_session(&Outcome::StoppedByUser, false, secs(30)));
    assert!(!good_session(&Outcome::StoppedByUser, true, secs(29)));
    assert!(good_session(
        &Outcome::CleanExit { code: 0 },
        true,
        secs(120)
    ));
    // The game's own exit 0 after 30 s, window or not (d3d11tri's 36.7 s menu quit).
    assert!(good_session(
        &Outcome::CleanExit { code: 0 },
        false,
        secs(600)
    ));
    assert!(good_session(
        &Outcome::CleanExit { code: 0 },
        true,
        Duration::from_millis(36_728)
    ));
    assert!(good_session(
        &Outcome::CleanExit { code: 0 },
        false,
        secs(30)
    ));
    assert!(!good_session(
        &Outcome::CleanExit { code: 0 },
        false,
        secs(29)
    ));
    // Any other exit code still needs a window and 120 s.
    assert!(!good_session(
        &Outcome::CleanExit { code: 1 },
        false,
        secs(600)
    ));
    assert!(!good_session(
        &Outcome::CleanExit { code: 1 },
        true,
        secs(119)
    ));
    assert!(good_session(
        &Outcome::CleanExit { code: 1 },
        true,
        secs(120)
    ));
    assert!(good_session(&Outcome::LauncherHandoff, true, secs(300)));
    for bad in [
        Outcome::Crash {
            code: 5,
            signature: None,
        },
        Outcome::NoWindow,
        Outcome::Hung,
        Outcome::SteamNotReady,
        Outcome::Orphaned,
        Outcome::NeedsLauncher {
            launcher: "ea".into(),
        },
    ] {
        assert!(!good_session(&bad, true, secs(3_600)), "{bad:?}");
    }
}

/// A journaled, ended session in `p`, `alive_ms` long, that started at `n` (`n` orders them).
fn ended_session(
    data: &Path,
    p: &InstalledPrefix,
    rt: &InstalledRuntime,
    n: u64,
    outcome: wtm_model::Outcome,
    window: bool,
    alive_ms: u64,
) {
    use wtm_model::SessionKind;
    use wtm_supervisor::journal::{FileJournal, Owner, SessionRecord};
    let id = wtm_model::SessionId::new(format!("01JC00000000000000000000{n:02}")).unwrap();
    let dir = data.join("sessions/t").join(id.as_str());
    let record = wtm_model::OutcomeRecord {
        schema: wtm_model::OutcomeRecord::SCHEMA,
        session: id.clone(),
        game: None,
        prefix: p.meta.id.clone(),
        renderer: None,
        plan_inputs_hash: wtm_model::Digest([3; 32]),
        outcome: outcome.clone(),
        focus: wtm_model::FocusState::Cli,
        game_mode: wtm_model::GameModeState::NotEligible,
        elapsed_ms: Millis(alive_ms + 500),
        spawn_ms: Millis(500),
        leaks: 0,
        attempt: None,
        metrics: Default::default(),
    };
    let rec = SessionRecord {
        schema: SessionRecord::SCHEMA,
        id,
        state: wtm_model::SessionState::Exited { outcome },
        kind: SessionKind::Game,
        game: None,
        title: "t".into(),
        exe: "C:\\t.exe".into(),
        prefix: p.meta.id.clone(),
        renderer: None,
        launch_model: wtm_model::LaunchModel::Plain,
        log: fixtures::path(dir.join("wine.log")),
        dir: fixtures::path(&dir),
        leader: None,
        pgid: None,
        wineserver: None,
        owner: Owner {
            pid: 1,
            start_time: 2,
        },
        plan_inputs_hash: wtm_model::Digest([3; 32]),
        started_at_us: n,
        spawned_at_us: Some(n),
        first_window_at_us: window.then_some(n),
        ended_at_us: Some(n + 1),
        installed_prefix: p.clone(),
        runtime: rt.clone(),
        outcome: Some(record),
    };
    FileJournal::at_data_root(data).put(&rec).unwrap();
}

/// `last-good` (§9.5): the launch after a game's first good session takes it, it stays while
/// younger than a week, and neither a bad newest session nor a scratch prefix ever gets one;
/// then `MigrateSaves` moves the game's saves into the Steam prefix (newer files only).
#[tokio::test(flavor = "multi_thread")]
async fn last_good_after_a_good_session_and_migrate_saves() {
    use wtm_model::Outcome;
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let game = GameId::steam(967460);
    let id = PrefixId::game("red-eclipse-2", "67e29fb3").unwrap();
    let mut plan = launch_plan_for(&id, Vec::new());
    plan.game = Some(game.clone());
    let root = UnixPath::new(
        d.path()
            .join("steam/library/SteamLibrary/steamapps/common/Red Eclipse 2"),
    )
    .unwrap();
    let rt = runtime(&s, &sik()).await.unwrap();
    let p = ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    let data = d.path();
    let now = wtm_prefix::hive::now_secs();
    // Nothing ran yet, then a bad session, then a good one that a bad one followed.
    assert_eq!(note_last_session(data, &p, now), LastGoodNote::NotNeeded);
    ended_session(data, &p, &rt, 1, Outcome::NoWindow, false, 60_000);
    assert_eq!(note_last_session(data, &p, now), LastGoodNote::NotNeeded);
    ended_session(data, &p, &rt, 2, Outcome::StoppedByUser, true, 45_000);
    ended_session(
        data,
        &p,
        &rt,
        3,
        Outcome::CleanExit { code: 0 },
        true,
        5_000,
    );
    ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    assert!(
        snapshots_list(&s, PrefixTarget::Game(game.clone()))
            .await
            .unwrap()
            .is_empty()
    );
    // The launch after a good session takes it, the next one finds it fresh.
    ended_session(data, &p, &rt, 4, Outcome::StoppedByUser, true, 45_000);
    ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    let snaps = snapshots_list(&s, PrefixTarget::Game(game.clone()))
        .await
        .unwrap();
    assert!(
        snaps.iter().any(|x| x.last_good && x.id == "last-good"),
        "{snaps:?}"
    );
    assert_eq!(note_last_session(data, &p, now), LastGoodNote::Fresh);
    // A week on, another good session refreshes it.
    let week = wtm_prefix::snapshot::LAST_GOOD_REFRESH;
    assert_eq!(
        note_last_session(data, &p, now + week + 3_600),
        LastGoodNote::Taken
    );
    // Never in a scratch prefix.
    let mut scratch = p.clone();
    scratch.meta.role = PrefixRole::Scratch;
    assert_eq!(
        note_last_session(data, &scratch, now),
        LastGoodNote::NotNeeded
    );

    // MigrateSaves into the Steam prefix.
    let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
    let steam = src.create(&JobCx::detached()).await.unwrap();
    let (user, _) = owner_names().unwrap();
    let rel = format!("drive_c/users/{user}/Documents/My Games/re2/profile.cfg");
    let save = p.pfx.as_path().join(&rel);
    std::fs::create_dir_all(save.parent().unwrap()).unwrap();
    std::fs::write(&save, "name=me").unwrap();
    let JobResult::PrefixChanged(m) = done(
        &s,
        migrate_saves(&s, id.clone(), steam.prefix.meta.id.clone()).await,
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert_eq!(m.action, PrefixAction::MigrateSaves);
    assert_eq!(m.prefix, steam.prefix.meta.id);
    assert_eq!(
        std::fs::read_to_string(steam.prefix.pfx.as_path().join(&rel)).unwrap(),
        "name=me"
    );
    assert!(save.is_file(), "the old prefix keeps its saves");
    let e = migrate_saves(&s, id.clone(), id.clone()).await.unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// `last-good` after a menu quit (§10.5): the game's own exit 0 counts once it ran 30 s, window or
/// not; the launch after a 29 s exit 0 takes nothing, the launch after a 36 s one takes it.
#[tokio::test(flavor = "multi_thread")]
async fn last_good_after_a_menu_quit_with_exit_0_after_thirty_seconds() {
    use wtm_model::Outcome;
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let game = GameId::steam(967460);
    let id = PrefixId::game("red-eclipse-2", "67e29fb3").unwrap();
    let mut plan = launch_plan_for(&id, Vec::new());
    plan.game = Some(game.clone());
    let root = UnixPath::new(
        d.path()
            .join("steam/library/SteamLibrary/steamapps/common/Red Eclipse 2"),
    )
    .unwrap();
    let rt = runtime(&s, &sik()).await.unwrap();
    let p = ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    let data = d.path();
    // An exit 0 under 30 s without a window is not a good run.
    ended_session(
        data,
        &p,
        &rt,
        1,
        Outcome::CleanExit { code: 0 },
        false,
        29_000,
    );
    ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    assert!(
        snapshots_list(&s, PrefixTarget::Game(game.clone()))
            .await
            .unwrap()
            .is_empty()
    );
    // A 36 s menu quit with exit 0 is: the next launch takes last-good.
    ended_session(
        data,
        &p,
        &rt,
        2,
        Outcome::CleanExit { code: 0 },
        true,
        36_000,
    );
    ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    let snaps = snapshots_list(&s, PrefixTarget::Game(game.clone()))
        .await
        .unwrap();
    assert!(
        snaps.iter().any(|x| x.last_good && x.id == "last-good"),
        "{snaps:?}"
    );
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

fn gcenx() -> ArtifactId {
    ArtifactId::new("runtime/gcenx-wine-devel-11.21").unwrap()
}

fn runtime_ref(id: &ArtifactId) -> wtm_model::ArtifactRef {
    catalog().unwrap().artifact_ref(id).unwrap()
}

/// The ready template of `id`.
async fn ready_template(s: &Services, data: &Path, id: ArtifactId) {
    let JobResult::Template(t) = done(s, template_build(s, id, false).await).await.unwrap() else {
        panic!()
    };
    force_ready(data, &t.template);
}

/// The directories under `$DATA/prefixes`.
fn prefix_dirs(data: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(layout::prefixes_dir(data))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// A prefix `id` with `role` on `runtime`: only its marker (what the lookup reads).
fn marked_prefix(data: &Path, id: &str, role: PrefixRole, runtime: wtm_model::ArtifactRef) {
    let id = PrefixId::new(id).unwrap();
    let dir = layout::prefix_dir(data, &id);
    std::fs::create_dir_all(dir.join(layout::PFX)).unwrap();
    let rt = fixtures::sikarugir(data);
    let mut meta = fixtures::prefix_meta(id, role, &rt, wtm_model::SyncMode::Msync);
    meta.runtime = runtime;
    layout::write_meta_at(&dir, &meta).unwrap();
}

/// `prefix create <game> --runtime X` with no prefix yet: the game's prefix is on `X`, and every
/// later plan follows it (§8.5, contract-changes "WP-3.3" item 15): the prefix, the runtime and
/// the shim's `<rt8>` are the bound build's, whatever today's route says, and the prefix service
/// takes that plan with nothing new made.
#[tokio::test(flavor = "multi_thread")]
async fn a_game_plans_on_the_runtime_its_prefix_is_bound_to() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), sik()).await;
    ready_template(&s, d.path(), gcenx()).await;
    two_steam_titles(d.path());
    let game = GameId::steam(967460);
    let target = crate::api::PlanTarget::Game(game.clone());

    // Before there is a prefix the route decides.
    let routed = crate::services::library::plan(
        &s,
        crate::api::PlanRequest {
            target: target.clone(),
            renderer: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(routed.runtime, sik());

    let JobResult::PrefixCreated(made) = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Game(game.clone()),
                runtime: Some(gcenx()),
            },
        )
        .await,
    )
    .await
    .unwrap() else {
        panic!()
    };
    let rt8 = runtime_ref(&gcenx()).sha8();
    assert_eq!(made.prefix.as_str(), format!("g-red-eclipse-2-{rt8}"));
    let before = prefix_dirs(d.path());

    let bound = crate::services::library::plan(
        &s,
        crate::api::PlanRequest {
            target: target.clone(),
            renderer: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(bound.runtime, gcenx());
    assert_eq!(bound.prefix.as_ref(), Some(&made.prefix));
    let plan = crate::services::library::launch_plan(
        &s,
        target.clone(),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(plan.prefix, made.prefix);
    assert_eq!(plan.runtime, runtime_ref(&gcenx()));
    let explained = crate::services::library::game_explain(&s, game.clone())
        .await
        .unwrap();
    assert_eq!(explained.prefix.as_ref(), Some(&made.prefix));
    assert_eq!(explained.runtime.as_ref(), Some(&gcenx()));

    let root = crate::services::library::launch_drive_root(&s, &target)
        .await
        .unwrap();
    let p = ensure_for_launch(&s, &plan, Some(&root)).await.unwrap();
    assert_eq!(p.meta.id, made.prefix);
    assert_eq!(prefix_dirs(d.path()), before, "no second prefix");
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// A game's prefix on a build that is no longer installed: the plan stays on the route, and the
/// launch is refused at the prefix service, naming the prefix that holds the saves.
#[tokio::test(flavor = "multi_thread")]
async fn a_found_prefix_on_a_build_that_left_is_refused_not_replaced() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), sik()).await;
    two_steam_titles(d.path());
    let game = GameId::steam(967460);
    let mut gone = runtime_ref(&gcenx());
    gone.id = "runtime/left-the-catalog-1".parse().unwrap();
    gone.sha256 = "a".repeat(64).parse().unwrap();
    let id = "g-red-eclipse-2-aaaaaaaa";
    marked_prefix(d.path(), id, PrefixRole::Game { game: game.clone() }, gone);
    let target = crate::api::PlanTarget::Game(game.clone());
    let plan = crate::services::library::launch_plan(
        &s,
        target.clone(),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(plan.runtime, runtime_ref(&sik()), "the route's");
    let root = crate::services::library::launch_drive_root(&s, &target)
        .await
        .unwrap();
    let e = ensure_for_launch(&s, &plan, Some(&root)).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(e.message.contains(id), "{e:?}");
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// WP-3.3 task 8 (contract-changes "WP-1.10" item 17): a game's prefix is the one with its role.
/// A plan that names another (a route change, a re-pin) and `prefix create --runtime` are refused
/// `Conflict` with nothing created, so the saves stay where they are; the same prefix launches as
/// before; a directory of the family whose marker does not read and two prefixes for one game
/// are refused too; another game is free.
#[tokio::test(flavor = "multi_thread")]
async fn a_game_keeps_its_prefix_and_a_second_one_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), sik()).await;
    two_steam_titles(d.path());
    let game = GameId::steam(967460);
    let JobResult::PrefixCreated(made) = done(
        &s,
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Game(game.clone()),
                runtime: None,
            },
        )
        .await,
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert_eq!(made.prefix.as_str(), "g-red-eclipse-2-67e29fb3");
    let before = prefix_dirs(d.path());
    let conflict = |e: CoreError| assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");

    // `prefix create <game> --runtime X`: not a second prefix.
    let other = PrefixId::game("red-eclipse-2", &runtime_ref(&gcenx()).sha8()).unwrap();
    conflict(
        prefix_create(
            &s,
            PrefixCreateRequest {
                target: PrefixCreateTarget::Game(game.clone()),
                runtime: Some(gcenx()),
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(prefix_dirs(d.path()), before);

    // The route moved to another runtime: refused, and the message names the prefix that stays.
    let root = UnixPath::new(d.path().join("games/re2")).unwrap();
    let mut moved = launch_plan_for(&other, Vec::new());
    moved.game = Some(game.clone());
    moved.runtime = runtime_ref(&gcenx());
    let e = ensure_for_launch(&s, &moved, Some(&root))
        .await
        .unwrap_err();
    assert!(e.message.contains(made.prefix.as_str()), "{e:?}");
    // M4 WP-4.7 task 9: a route change (`cutscenes-mf-missing` → another runtime) says what to
    // do: migrate first (`MigratePrefix`, WP-6.3).
    assert!(
        e.message.contains(&format!(
            "migrate prefix {} to {} first",
            made.prefix,
            gcenx()
        )),
        "{e:?}"
    );
    conflict(e);
    assert_eq!(prefix_dirs(d.path()), before);

    // The same plan for another game, and the game's own prefix, go through.
    let free = GameId::steam(356670);
    assert_eq!(
        game_prefix(d.path(), &free, &other).unwrap(),
        None,
        "one game's prefix is not another's"
    );
    let mut same = launch_plan_for(&made.prefix, Vec::new());
    same.game = Some(game.clone());
    let p = ensure_for_launch(&s, &same, Some(&root)).await.unwrap();
    assert_eq!(p.meta.id, made.prefix);

    // A marker that does not read may be the game's: an error, not "none", and only for its
    // own family (one damaged prefix never blocks the other games).
    let damaged = layout::prefix_dir(
        d.path(),
        &PrefixId::new("g-red-eclipse-2-aaaaaaaa").unwrap(),
    );
    std::fs::create_dir_all(&damaged).unwrap();
    std::fs::write(damaged.join(layout::MARKER), "schema = ").unwrap();
    let e = ensure_for_launch(&s, &same, Some(&root)).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    let unrelated = PrefixId::game("alien-swarm", "67e29fb3").unwrap();
    assert_eq!(game_prefix(d.path(), &free, &unrelated).unwrap(), None);
    std::fs::remove_dir_all(&damaged).unwrap();

    // Two prefixes for one game (made before this check): the user's call, never a guess.
    marked_prefix(
        d.path(),
        other.as_str(),
        PrefixRole::Game { game: game.clone() },
        runtime_ref(&gcenx()),
    );
    let e = ensure_for_launch(&s, &same, Some(&root)).await.unwrap_err();
    assert!(e.message.contains(other.as_str()), "{e:?}");
    conflict(e);
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// WP-3.3 task 8 (contract-changes "WP-1.10" item 17, §8.5, §9.6): the Steam prefix is the one
/// with the role `SteamClient`, whatever the lane's runtime is today. It keeps its id and runs on
/// its bound build; a launch plan or a client on today's lane never gets a second prefix (a second
/// Valve login). A bound build that left the catalog, one the catalog re-pinned, and two
/// prefixes with the role are `Conflict` on every source call, with nothing created or removed.
#[tokio::test(flavor = "multi_thread")]
async fn the_steam_prefix_is_found_by_its_role_and_runs_on_its_bound_build() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), gcenx()).await;
    let cx = JobCx::detached();

    // Provisioned while the lane was Gcenx, then the catalog's lane moved to Sikarugir.
    let old = steam_prefix_source(&s, &gcenx(), false)
        .await
        .unwrap()
        .create(&cx)
        .await
        .unwrap();
    let id = old.prefix.meta.id.clone();
    assert_eq!(
        id.as_str(),
        format!("steam-local-{}", runtime_ref(&gcenx()).sha8())
    );
    let before = prefix_dirs(d.path());
    let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
    assert_eq!(src.id(), id, "the id was fixed when it was provisioned");
    let found = src.existing().await.unwrap().unwrap();
    assert_eq!(found.prefix.meta.id, id);
    assert_eq!(found.runtime.spec.artifact, runtime_ref(&gcenx()));
    assert_eq!(found.prefix.dir, old.prefix.dir);
    assert_eq!(prefix_dirs(d.path()), before);

    // A launch plan on the lane's new runtime is refused, not sent to a new Steam prefix.
    let planned = PrefixId::steam_local("67e29fb3").unwrap();
    let e = ensure_for_launch(&s, &launch_plan_for(&planned, Vec::new()), None)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(e.message.contains(id.as_str()), "{e:?}");

    // `--scratch` is not the user's prefix and does not go through the lookup.
    let scratch = steam_prefix_source(&s, &sik(), true).await.unwrap();
    assert_eq!(scratch.id().as_str(), "s-steam-67e29fb3");

    // A bound build the provider cannot give any more: the re-pinned id, then one that left.
    let mut repinned = runtime_ref(&gcenx());
    repinned.sha256 = wtm_model::Digest::parse_hex(&"a".repeat(64)).unwrap();
    let mut left = repinned.clone();
    left.id = ArtifactId::new("runtime/old-wine-1.0").unwrap();
    for bound in [repinned, left] {
        let mut p = layout::load(old.prefix.dir.as_path()).unwrap();
        p.meta.runtime = bound.clone();
        layout::write_meta(&p).unwrap();
        let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
        let e = src.existing().await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
        assert!(e.message.contains(id.as_str()), "{e:?}");
        let e = src.create(&cx).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
        let e = src.remove(&cx).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
        assert_eq!(prefix_dirs(d.path()), before);
    }

    // Two Steam prefixes: refused the same way.
    let mut p = layout::load(old.prefix.dir.as_path()).unwrap();
    p.meta.runtime = runtime_ref(&gcenx());
    layout::write_meta(&p).unwrap();
    marked_prefix(
        d.path(),
        planned.as_str(),
        PrefixRole::SteamClient { account: None },
        runtime_ref(&sik()),
    );
    let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
    let e = src.existing().await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// A process holding `pfx`'s wineserver lock (what `server_running` reads), until dropped.
struct ServerLock {
    child: std::process::Child,
    dir: PathBuf,
}

impl ServerLock {
    fn hold(pfx: &Path) -> ServerLock {
        let dir = wtm_prefix::server::server_dir(pfx).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("lock");
        std::fs::write(&lock, b"").unwrap();
        let mut child = std::process::Command::new("/usr/bin/perl")
            .arg("-e")
            .arg(
                r#"use Fcntl; open(my $f, "+<", $ARGV[0]) or die; my $l = pack("qqiss", 0, 1, 0, F_WRLCK, SEEK_SET); fcntl($f, F_SETLK, $l) or die "lock: $!"; $| = 1; print "locked\n"; sleep 60;"#,
            )
            .arg(&lock)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut buf = [0u8; 7];
        use std::io::Read as _;
        child.stdout.as_mut().unwrap().read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"locked\n");
        ServerLock { child, dir }
    }
}

impl Drop for ServerLock {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The `Open` Steam prefix after Wine's mountmgr gave a mounted disk image `d:` and once took
/// the library's `s:` by its device link (contract-changes "M3 sitting: host volume letters"):
/// the next find maps `s:` again with no device link, while it keeps `z:` and the image's `d:`
/// (an `Open` prefix reaches every volume through `z:` anyway). The Scoped one drops the image
/// and reserves its free letters, also when its policy did not change.
#[tokio::test(flavor = "multi_thread")]
async fn the_steam_prefix_keeps_its_library_letters_from_a_mounted_volume() {
    use wtm_model::DrivePolicyPref;
    use wtm_steam::client::prefix::SteamPrefixSource as _;
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), sik()).await;
    let c = ctx(&s).unwrap();
    let cx = JobCx::detached();
    let rt = c.runtime(&sik(), &cx).await.unwrap();
    let open = steam_prefix_for(c.clone(), rt.clone(), false, DrivePolicyPref::Open).unwrap();
    let pfx = open
        .create(&cx)
        .await
        .unwrap()
        .prefix
        .pfx
        .as_path()
        .to_path_buf();
    let library = d.path().join("steam/library");
    let image = d.path().join("Volumes/Bambu Connect");
    let dev = pfx.join("dosdevices");
    std::os::unix::fs::symlink(&image, dev.join("d:")).unwrap();
    std::os::unix::fs::symlink("/dev/rdisk4s1", dev.join("d::")).unwrap();
    std::fs::remove_file(dev.join("s:")).unwrap();
    std::os::unix::fs::symlink(&image, dev.join("s:")).unwrap();
    std::os::unix::fs::symlink("/dev/rdisk5s1", dev.join("s::")).unwrap();
    open.existing().await.unwrap().unwrap();
    assert_eq!(drive(&pfx, "s:"), Some(library.clone()));
    assert_eq!(drive(&pfx, "s::"), None);
    assert_eq!(drive(&pfx, "z:"), Some(PathBuf::from("/")));
    assert_eq!(drive(&pfx, "d:"), Some(image.clone()));
    assert_eq!(drive(&pfx, "d::"), Some(PathBuf::from("/dev/rdisk4s1")));

    let scoped = steam_prefix_for(c, rt, false, DrivePolicyPref::Scoped).unwrap();
    scoped.existing().await.unwrap().unwrap();
    assert_eq!(drive(&pfx, "d:"), None);
    assert_eq!(
        drive(&pfx, "d::"),
        Some(PathBuf::from(wtm_prefix::drives::RESERVED_TARGET))
    );
    // A later client start added the image again (a runtime whose mountmgr ignores the
    // reservation): the next find with no server drops it although the policy is unchanged.
    std::os::unix::fs::symlink(&image, dev.join("e:")).unwrap();
    std::fs::remove_file(dev.join("e::")).unwrap();
    std::os::unix::fs::symlink("/dev/rdisk4s1", dev.join("e::")).unwrap();
    scoped.existing().await.unwrap().unwrap();
    assert_eq!(drive(&pfx, "e:"), None);
    assert_eq!(
        drive(&pfx, "e::"),
        Some(PathBuf::from(wtm_prefix::drives::RESERVED_TARGET))
    );
    assert_eq!(drive(&pfx, "s:"), Some(library));
    assert!(drive(&pfx, "z:").is_none());
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// `align_drives` (§9.6): while a server serves the Steam prefix a library letter is still
/// mapped (only a link), but the policy waits, so a running client never loses a drive (`z:`
/// stays, the marker keeps `Open`); once the server is gone the next find applies it.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_client_keeps_its_drive_policy_until_its_server_stops() {
    use wtm_model::DrivePolicyPref;
    use wtm_steam::client::prefix::SteamPrefixSource as _;
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), sik()).await;
    let c = ctx(&s).unwrap();
    let cx = JobCx::detached();
    let rt = c.runtime(&sik(), &cx).await.unwrap();
    let open = steam_prefix_for(c.clone(), rt.clone(), false, DrivePolicyPref::Open).unwrap();
    let made = open.create(&cx).await.unwrap();
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    let scoped = steam_prefix_for(c, rt, false, DrivePolicyPref::Scoped).unwrap();
    let library = d.path().join("steam/library");

    std::os::unix::fs::symlink("/stray", pfx.join("dosdevices/q:")).unwrap();
    let server = ServerLock::hold(&pfx);
    assert!(wtm_prefix::server::server_running(&pfx));
    std::fs::remove_file(pfx.join("dosdevices/s:")).unwrap();
    let found = scoped.existing().await.unwrap().unwrap();
    assert_eq!(found.prefix.meta.drives, DrivePolicy::Open);
    assert_eq!(
        layout::load(found.prefix.dir.as_path())
            .unwrap()
            .meta
            .drives,
        DrivePolicy::Open,
        "the marker keeps the policy the client runs under"
    );
    assert_eq!(drive(&pfx, "z:"), Some(PathBuf::from("/")));
    assert_eq!(drive(&pfx, "q:"), Some(PathBuf::from("/stray")));
    assert_eq!(
        drive(&pfx, "s:"),
        Some(library.clone()),
        "the letter is back"
    );

    drop(server);
    assert!(!wtm_prefix::server::server_running(&pfx));
    let found = scoped.existing().await.unwrap().unwrap();
    assert!(
        matches!(&found.prefix.meta.drives, DrivePolicy::Scoped { .. }),
        "{:?}",
        found.prefix.meta.drives
    );
    assert_eq!(drive(&pfx, "z:"), None);
    assert_eq!(
        drive(&pfx, "q:"),
        None,
        "the flip leaves exactly the policy's"
    );
    assert_eq!(drive(&pfx, "s:"), Some(library));
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// `align_drives` writes the marker back, so it starts from the one under the prefix lock: what
/// a launch recorded after the caller read the prefix stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_policy_flip_keeps_what_a_launch_recorded_after_the_prefix_was_read() {
    use wtm_model::DrivePolicyPref;
    use wtm_steam::client::prefix::SteamPrefixSource as _;
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let s = services_on(d.path(), Arc::new(sup.clone()));
    ready_template(&s, d.path(), sik()).await;
    let c = ctx(&s).unwrap();
    let cx = JobCx::detached();
    let rt = c.runtime(&sik(), &cx).await.unwrap();
    let open = steam_prefix_for(c.clone(), rt.clone(), false, DrivePolicyPref::Open).unwrap();
    let scoped = steam_prefix_for(c, rt, false, DrivePolicyPref::Scoped).unwrap();
    let mut stale = open.create(&cx).await.unwrap().prefix;
    let dir = stale.dir.as_path().to_path_buf();

    let mut newer = layout::load(&dir).unwrap();
    newer
        .meta
        .applied
        .redists
        .insert("vcrun2022-x64".to_owned());
    layout::write_meta(&newer).unwrap();

    assert!(scoped.align_drives(&mut stale).unwrap(), "the policy flips");
    let meta = layout::load(&dir).unwrap().meta;
    assert!(
        matches!(meta.drives, DrivePolicy::Scoped { .. }),
        "{meta:?}"
    );
    assert_eq!(meta.applied, newer.meta.applied);
    assert_eq!(stale.meta, meta, "the caller holds what is on disk");
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// C10: the prefix service's M4 seams name WP-4.7 and keep today's library letters.
/// The supervisor-backed services with a ready Sikarugir template (`force_ready` when the
/// canary programs are not built).
async fn ready_sik(d: &Path) -> (Services, wtm_supervisor::Supervisor) {
    let sup = supervisor(d);
    let s = services_on(d, Arc::new(sup.clone()));
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d, &t.template);
    (s, sup)
}

fn user_reg(pfx: &Path) -> wtm_prefix::OfflineHive {
    wtm_prefix::OfflineHive::load(&pfx.join("user.reg")).unwrap()
}

fn system_reg(pfx: &Path) -> wtm_prefix::OfflineHive {
    wtm_prefix::OfflineHive::load(&pfx.join("system.reg")).unwrap()
}

/// C2: a throwaway clone of a game's prefix is a scratch copy under `s-probe-<rt8>-<n>` with the
/// same drives and applied ops; discarding it removes it; the game's prefix itself, or a prefix
/// that does not exist, is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_throwaway_clone_copies_a_prefix_and_is_discarded() {
    let d = tempfile::tempdir().unwrap();
    let (s, _sup) = ready_sik(d.path()).await;
    let id = PrefixId::scratch("exe", "67e29fb3").unwrap();
    let root = UnixPath::new(d.path().join("games/one")).unwrap();
    let extra = wtm_model::PrefixOp::Drive {
        letter: DriveLetter::I,
        target: Some(UnixPath::new(d.path().join("games/i")).unwrap()),
    };
    let src = ensure_for_launch(&s, &launch_plan_for(&id, vec![extra.clone()]), Some(&root))
        .await
        .unwrap();
    let clone = throwaway_clone(&s, &id).await.unwrap();
    assert!(
        clone.meta.id.as_str().starts_with("s-probe-67e29fb3-"),
        "{}",
        clone.meta.id
    );
    assert_eq!(clone.meta.role, PrefixRole::Scratch);
    assert_eq!(clone.meta.drives, src.meta.drives);
    assert_eq!(clone.meta.applied.ops, vec![extra]);
    assert_eq!(
        drive(clone.pfx.as_path(), "d:"),
        Some(root.as_path().to_path_buf())
    );
    assert!(
        layout::prefix_dir(d.path(), &clone.meta.id)
            .join(layout::MARKER)
            .is_file()
    );
    discard_clone(&s, &clone).await.unwrap();
    assert!(!clone.dir.as_path().exists());
    assert_eq!(
        discard_clone(&s, &src).await.unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert!(src.dir.as_path().join(layout::MARKER).is_file());
    let missing = PrefixId::game("nope", "67e29fb3").unwrap();
    assert_eq!(
        throwaway_clone(&s, &missing).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
}

fn cx_with(events: Arc<dyn wtm_model::EventSink>) -> JobCx {
    JobCx::new(
        wtm_model::CancellationToken::new(),
        wtm_model::ProgressSink::null(),
        events,
    )
}

/// A8: a runtime that is not installed is installed on demand with `InstallingRuntime` raised,
/// then its template; an installed one only gets its template; one this Mac cannot run
/// (dappermint below macOS 26) is `Unsupported` before anything starts.
#[tokio::test(flavor = "multi_thread")]
async fn ensure_runtime_installs_on_demand_and_refuses_what_cannot_run() {
    let d = tempfile::tempdir().unwrap();
    let bins = FakeWineBins::locate().unwrap();
    let provider = Arc::new(
        FakeRuntimeProvider::with_catalog(catalog().unwrap(), d.path(), MacVersion::new(26, 6, 0))
            .with_fake_binaries(bins.clone()),
    );
    let sup = supervisor(d.path());
    let seams = Seams::new()
        .with_runtime_provider(provider.clone())
        .with_prefix_processes(Arc::new(sup.clone()));
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus: bus.clone(),
        root: DataRoot::custom(d.path().to_path_buf()),
        seams,
    };
    let rec = wtm_testkit::fakes::RecordingSink::new();
    bus.add(rec.clone());
    let installing = |rec: &wtm_testkit::fakes::RecordingSink| {
        rec.events().iter().any(|e| {
            matches!(e, wtm_model::CoreEvent::Notice(n) if n.code == wtm_model::NoticeCode::InstallingRuntime)
        })
    };
    // Not installed: the provider answers NotFound once (as the store does before an install).
    provider.fail_next(
        sik(),
        CoreError::not_found("runtime/sikarugir-11.0_1 is not installed"),
    );
    let cx = cx_with(Arc::new(wtm_model::NullSink));
    ensure_runtime(&s, &sik(), &cx).await.unwrap();
    assert!(
        installing(&rec),
        "InstallingRuntime is raised while it installs"
    );
    assert!(s.jobs.notices().is_empty(), "the notice is not kept");
    let rt = ctx(&s).unwrap().runtime(&sik(), &cx).await.unwrap();
    let tdir = tmpl::template_dir(d.path(), &tmpl::template_id(&rt.spec.artifact));
    assert!(tdir.join(layout::MARKER).is_file(), "the template is built");
    // Installed: only the template (kept), no notice.
    rec.clear();
    ensure_runtime(&s, &sik(), &cx).await.unwrap();
    assert!(!installing(&rec));
    // dappermint on macOS 15: Unsupported, nothing provisioned.
    let old = Arc::new(
        FakeRuntimeProvider::with_catalog(catalog().unwrap(), d.path(), MacVersion::new(15, 7, 0))
            .with_fake_binaries(bins),
    );
    let s15 = Services::for_tests(
        Seams::new()
            .with_runtime_provider(old.clone())
            .with_prefix_processes(Arc::new(sup)),
    );
    let dm = catalog()
        .unwrap()
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str().contains("dappermint"))
        .expect("dappermint is in the catalog")
        .artifact
        .id;
    let e = ensure_runtime(&s15, &dm, &cx).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported, "{e:?}");
    assert!(old.provisioned().is_empty());
    // Not a runtime at all.
    let r = ArtifactId::new("renderer/dxmt-0.80").unwrap();
    assert_eq!(
        ensure_runtime(&s, &r, &cx).await.unwrap_err().kind,
        ErrorKind::InvalidInput
    );
}

/// CCR-3.6-5: a data root too deep for Wine fails doctor's check and `template build`, by name;
/// a short one adds no doctor line.
#[tokio::test]
async fn a_data_root_too_deep_for_wine_is_refused_by_doctor_and_template_build() {
    let d = tempfile::tempdir().unwrap();
    assert!(data_root_depth_check(d.path()).is_none());
    let deep = d.path().join("x".repeat(200));
    std::fs::create_dir_all(&deep).unwrap();
    let c = data_root_depth_check(&deep).expect("a check line");
    assert_eq!(c.id, "data_root_depth");
    assert_eq!(c.status, crate::api::CheckStatus::Fail);
    assert!(c.message.contains("too deep for Wine"), "{}", c.message);
    let (s, _) = services(&deep);
    let e = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    assert!(e.message.contains("too deep for Wine"), "{}", e.message);
    assert!(
        !deep
            .join("templates")
            .join(tmpl::template_id(&runtime_ref(&sik())).to_string())
            .exists()
    );
}

/// A delta's values as the older revision `from` left them: its own data where it wrote one
/// (r1-r3's AeDebug `Auto="0"`), else deleted.
fn as_left_by(from: u32) -> Vec<wtm_model::RegOp> {
    wtm_prefix::profile::delta(from, tmpl::TEMPLATE_REV)
        .unwrap()
        .ops
        .into_iter()
        .map(|o| wtm_model::RegOp {
            data: wtm_prefix::profile::value_at(from, &o),
            ..o
        })
        .collect()
}

/// Task 10: a prefix of profile r1, r2 or r3 gets the current one at its next launch, offline; a
/// value the plan sets keeps the plan's data; the meta records it; a dropped op returns to the
/// value of the prefix's own revision. r4 (Wine's crash prompt): both AeDebug views read
/// `Auto="1"` afterwards, no debugger, and `winedbg.exe` is disabled.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_profile_is_brought_up_at_launch() {
    let d = tempfile::tempdir().unwrap();
    let (s, _sup) = ready_sik(d.path()).await;
    let root = UnixPath::new(d.path().join("games/one")).unwrap();
    for (n, from) in [(1, 1u32), (2, 2u32), (3, 3u32)] {
        let id = PrefixId::scratch(&format!("old{n}"), "67e29fb3").unwrap();
        let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&root))
            .await
            .unwrap();
        assert_eq!(p.meta.profile_rev, tmpl::TEMPLATE_REV);
        // As an older build left it: its own revision's profile and number.
        let mut old = p.clone();
        old.meta.profile_rev = from;
        let mac = "Software\\Wine\\Mac Driver";
        let back = as_left_by(from);
        wtm_prefix::hive::edit_offline(old.pfx.as_path(), &back, 1).unwrap();
        layout::write_meta(&old).unwrap();
        for key in wtm_prefix::profile::AEDEBUG_KEYS {
            assert_eq!(
                system_reg(old.pfx.as_path()).get(key, "Auto"),
                Some(wtm_model::RegData::Sz("0".into())),
                "r{from} {key}"
            );
        }
        let plan_op = wtm_model::PrefixOp::Registry(wtm_model::RegOp {
            hive: wtm_model::Hive::User,
            key: mac.into(),
            value: "RightCommandIsCtrl".into(),
            data: Some(wtm_model::RegData::Sz("y".into())),
        });
        let p = ensure_for_launch(&s, &launch_plan_for(&id, vec![plan_op]), Some(&root))
            .await
            .unwrap();
        assert_eq!(p.meta.profile_rev, tmpl::TEMPLATE_REV, "r{from}");
        let h = user_reg(p.pfx.as_path());
        assert_eq!(
            h.get("Control Panel\\Desktop", "LogPixels"),
            Some(wtm_model::RegData::Dword(96)),
            "r{from}"
        );
        assert_eq!(
            h.get(mac, "RightCommandIsCtrl"),
            Some(wtm_model::RegData::Sz("y".into())),
            "the plan's value wins (r{from})"
        );
        assert_eq!(
            h.get(wtm_prefix::profile::DLL_OVERRIDES, "winedbg.exe"),
            Some(wtm_model::RegData::Sz(String::new())),
            "r{from}"
        );
        let sys = system_reg(p.pfx.as_path());
        for key in wtm_prefix::profile::AEDEBUG_KEYS {
            assert_eq!(
                sys.get(key, "Auto"),
                Some(wtm_model::RegData::Sz("1".into())),
                "r{from} {key}"
            );
            assert_eq!(sys.get(key, "Debugger"), None, "r{from} {key}");
        }
        assert_eq!(
            layout::load(p.dir.as_path()).unwrap().meta.profile_rev,
            tmpl::TEMPLATE_REV
        );
        // Dropped: back to the current revision's value, which the prefix now has.
        let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&root))
            .await
            .unwrap();
        assert_eq!(
            user_reg(p.pfx.as_path()).get(mac, "RightCommandIsCtrl"),
            Some(wtm_model::RegData::Sz("n".into()))
        );
    }
}

/// Task 13: the Steam prefix gets Steam's executables pinned to builtin when it is created;
/// a title's floor is written and removed through the service (offline), and a plan's keys come
/// from its links, Mac Driver and Direct3D values.
#[tokio::test(flavor = "multi_thread")]
async fn the_steam_prefix_keeps_the_appdefaults_floor() {
    let d = tempfile::tempdir().unwrap();
    let (s, _sup) = ready_sik(d.path()).await;
    let game = GameId::steam(588_430);
    // No Steam prefix yet: nothing to do.
    assert!(
        app_defaults_set(&s, &game, Some(TitleFloor::default()))
            .await
            .unwrap()
            .is_none()
    );
    let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
    let made = src.create(&JobCx::detached()).await.unwrap();
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    let key = |exe: &str| format!("Software\\Wine\\AppDefaults\\{exe}\\DllOverrides");
    let builtin = Some(wtm_model::RegData::Sz("builtin".into()));
    for exe in wtm_prefix::appdefaults::STEAM_EXES {
        for dll in ["d3d11", "dxgi", "opengl32", "ddraw", "d3d9"] {
            assert_eq!(user_reg(&pfx).get(&key(exe), dll), builtin, "{exe} {dll}");
        }
    }
    let mut plan = launch_plan_for(&made.prefix.meta.id, Vec::new());
    plan.prefix_ops = vec![
        wtm_model::PrefixOp::Link(wtm_model::DllLink {
            name: wtm_model::DllName::new("opengl32").unwrap(),
            arch: wtm_model::Bitness::X64,
            target: UnixPath::new("/store/opengl32.dll").unwrap(),
            target_sha256: None,
        }),
        wtm_model::PrefixOp::Registry(wtm_model::RegOp {
            hive: wtm_model::Hive::User,
            key: "Software\\Wine\\Mac Driver".into(),
            value: "LeftCommandIsCtrl".into(),
            data: Some(wtm_model::RegData::Sz("y".into())),
        }),
        wtm_model::PrefixOp::Registry(wtm_model::RegOp {
            hive: wtm_model::Hive::User,
            key: "Software\\Wine\\Mac Driver".into(),
            value: "RetinaMode".into(),
            data: Some(wtm_model::RegData::Sz("y".into())),
        }),
    ];
    plan.env
        .set(
            "WINE_D3D_CONFIG",
            "renderer=vulkan",
            wtm_model::EnvSource::Plan,
        )
        .unwrap();
    let keys = keys_from_plan(&plan);
    assert_eq!(
        keys.dll_overrides.values().collect::<Vec<_>>(),
        [&wtm_model::OverrideMode::NativeBuiltin]
    );
    assert_eq!(keys.mac_driver.len(), 1, "RetinaMode is prefix-wide only");
    assert_eq!(
        keys.direct3d.get("renderer"),
        Some(&wtm_model::RegData::Sz("vulkan".into()))
    );
    let floor = TitleFloor {
        exes: vec!["RedEclipse/bin/redeclipse.exe".into()],
        keys,
    };
    let r = app_defaults_set(&s, &game, Some(floor))
        .await
        .unwrap()
        .expect("the Steam prefix exists");
    assert!(!r.online);
    assert_eq!(r.owners, 1);
    let h = user_reg(&pfx);
    assert_eq!(
        h.get(&key("redeclipse.exe"), "opengl32"),
        Some(wtm_model::RegData::Sz("native,builtin".into()))
    );
    assert_eq!(
        h.get(
            "Software\\Wine\\AppDefaults\\redeclipse.exe\\Direct3D",
            "renderer"
        ),
        Some(wtm_model::RegData::Sz("vulkan".into()))
    );
    // Uninstall: the title's keys go, the pins stay.
    let r = app_defaults_set(&s, &game, None).await.unwrap().unwrap();
    assert_eq!(r.removed, 3);
    let h = user_reg(&pfx);
    assert!(!h.has_key("Software\\Wine\\AppDefaults\\redeclipse.exe"));
    assert_eq!(h.get(&key("steam.exe"), "d3d11"), builtin);
    // Replace with none: the same.
    let r = app_defaults_replace(
        &s,
        std::collections::BTreeMap::new(),
        std::collections::BTreeSet::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!((r.written, r.removed, r.owners), (0, 0, 0));

    // As a build before the floor, a reset or a rollback leaves it: no pins and no ledger. The
    // next find of the Steam prefix (`existing()`, the client's start) puts the pins back, and so
    // does the next Steam-prefix launch (`ensure_for_launch`).
    let strip = |pfx: &Path| {
        let ops: Vec<wtm_model::RegOp> = wtm_prefix::appdefaults::STEAM_EXES
            .into_iter()
            .flat_map(|exe| {
                ["d3d11", "dxgi", "opengl32", "ddraw", "d3d9"].map(|dll| wtm_model::RegOp {
                    hive: wtm_model::Hive::User,
                    key: key(exe),
                    value: dll.into(),
                    data: None,
                })
            })
            .collect();
        wtm_prefix::hive::edit_offline(pfx, &ops, 1).unwrap();
        std::fs::remove_file(pfx.join(wtm_prefix::appdefaults::LEDGER)).unwrap();
        assert_eq!(user_reg(pfx).get(&key("steam.exe"), "d3d11"), None);
    };
    strip(&pfx);
    let found = src.existing().await.unwrap().expect("the Steam prefix");
    assert_eq!(found.prefix.meta.id, made.prefix.meta.id);
    for exe in wtm_prefix::appdefaults::STEAM_EXES {
        assert_eq!(
            user_reg(&pfx).get(&key(exe), "d3d9"),
            builtin,
            "existing(): {exe}"
        );
    }
    assert!(pfx.join(wtm_prefix::appdefaults::LEDGER).is_file());
    strip(&pfx);
    let p = ensure_for_launch(&s, &launch_plan_for(&made.prefix.meta.id, Vec::new()), None)
        .await
        .unwrap();
    assert_eq!(p.meta.id, made.prefix.meta.id);
    for exe in wtm_prefix::appdefaults::STEAM_EXES {
        assert_eq!(
            user_reg(&pfx).get(&key(exe), "opengl32"),
            builtin,
            "ensure_for_launch: {exe}"
        );
    }
}

/// C15 wired by Core (WP-4.6 request 1; kickoff 11a, Core decision 2): the Steam service hands
/// every installed Steam title (not only one planned into the Steam prefix) to the floor once the
/// Steam prefix exists, and an uninstall's hand-over takes the title out again. A title that never
/// planned gets no keys, which is a want of its own (Wine's defaults for its names).
#[tokio::test(flavor = "multi_thread")]
async fn the_steam_service_hands_every_installed_title_to_the_floor() {
    use crate::services::steam::manage::{floor_all, floor_one, floor_warns, steam_prefix_on_disk};
    let d = tempfile::tempdir().unwrap();
    let (s, _sup) = ready_sik(d.path()).await;
    let data = s.root.data.clone();
    let steamapps = wtm_model::default_steamapps(&data);
    std::fs::create_dir_all(steamapps.join("common/Ten/bin")).unwrap();
    std::fs::write(
        steamapps.join(wtm_steam::acf::AppManifest::file_name(10)),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"10\"\n\t\"name\"\t\t\"Ten\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Ten\"\n}\n",
    )
    .unwrap();
    std::fs::write(steamapps.join("common/Ten/Ten.exe"), b"MZ").unwrap();
    std::fs::write(steamapps.join("common/Ten/bin/Helper.exe"), b"MZ").unwrap();
    let owner = GameId::steam(10).as_str().to_owned();
    // No Steam prefix: nothing happens, and none is made.
    floor_all(&s).await;
    floor_one(&s, 10).await;
    assert!(!steam_prefix_on_disk(&data));
    let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
    let made = src.create(&JobCx::detached()).await.unwrap();
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    floor_all(&s).await;
    let ledger = wtm_prefix::appdefaults::load(&pfx).unwrap();
    assert_eq!(ledger.titles[&owner].exes, ["Ten.exe", "bin/Helper.exe"]);
    assert!(
        ledger.titles[&owner].keys.is_empty(),
        "a title with no plan"
    );
    let no_plan = crate::services::library::launch_plan(
        &s,
        crate::api::PlanTarget::Game(GameId::steam(10)),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(
        !floor_warns(no_plan.kind),
        "a routine plan error: {no_plan:?}"
    );
    // Uninstalled (the acf gone): its hand-over removes it, Steam's pins stay.
    std::fs::remove_file(steamapps.join(wtm_steam::acf::AppManifest::file_name(10))).unwrap();
    floor_one(&s, 10).await;
    assert!(
        !wtm_prefix::appdefaults::load(&pfx)
            .unwrap()
            .titles
            .contains_key(&owner)
    );
    assert_eq!(
        user_reg(&pfx).get(
            "Software\\Wine\\AppDefaults\\steam.exe\\DllOverrides",
            "d3d11"
        ),
        Some(wtm_model::RegData::Sz("builtin".into()))
    );
    // Installed again: one title's hand-over brings it back.
    std::fs::write(
        steamapps.join(wtm_steam::acf::AppManifest::file_name(10)),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"10\"\n\t\"name\"\t\t\"Ten\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Ten\"\n}\n",
    )
    .unwrap();
    floor_one(&s, 10).await;
    let again = &wtm_prefix::appdefaults::load(&pfx).unwrap().titles[&owner];
    assert_eq!(again.exes, ["Ten.exe", "bin/Helper.exe"]);
    assert!(again.keys.is_empty(), "still a title with no plan");
}

/// Whether `user.reg` of `pfx` holds every value `keys` gives exe `exe`.
fn holds_floor(pfx: &Path, exe: &str, keys: &ExeKeys) -> bool {
    let h = user_reg(pfx);
    let key = |sub: &str| format!("Software\\Wine\\AppDefaults\\{exe}\\{sub}");
    keys.dll_overrides.iter().all(|(dll, mode)| {
        h.get(&key("DllOverrides"), dll.as_str())
            == Some(wtm_model::RegData::Sz(
                wtm_prefix::appdefaults::winecfg_spelling(*mode).to_owned(),
            ))
    }) && [
        ("Mac Driver", &keys.mac_driver),
        ("Direct3D", &keys.direct3d),
    ]
    .into_iter()
    .all(|(sub, values)| {
        values
            .iter()
            .all(|(v, data)| h.get(&key(sub), v).as_ref() == Some(data))
    })
}

/// WP-4.5 request 7 (kickoff 11a, Core decision 2's follow-up): a title whose plan fails (here
/// its damaged `games/<id>/overrides.toml`) keeps the floor it had through both hand-overs, its
/// keys in the ledger and in `user.reg`, with its exes refreshed; it is not wiped to Wine's
/// defaults. A title that never planned still gets no keys, and once the plan works again the
/// keys follow it.
#[tokio::test(flavor = "multi_thread")]
async fn a_title_whose_plan_fails_keeps_its_appdefaults_floor() {
    use crate::services::steam::manage::{floor_all, floor_one, floor_warns};
    let d = tempfile::tempdir().unwrap();
    let (s, _sup) = ready_sik(d.path()).await;
    let data = s.root.data.clone();
    two_steam_titles(&data);
    let src = steam_prefix_source(&s, &sik(), false).await.unwrap();
    let made = src.create(&JobCx::detached()).await.unwrap();
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    // Red Eclipse 2 plans; its own layer gives it Mac Driver keys (Command as Ctrl).
    let game = GameId::steam(967_460);
    let owner = game.as_str().to_owned();
    let ctrl = |on| crate::api::UserOverridesDto {
        command_is_ctrl: Some(on),
        ..crate::api::UserOverridesDto::default()
    };
    crate::services::compat::overrides_set(&data, &game, &ctrl(true)).unwrap();
    // Fallout Shelter never plans here (no renderer for d3d11 is on disk).
    let never = GameId::steam(588_430).as_str().to_owned();
    let plan_of = |id: &GameId| {
        crate::services::library::launch_plan(
            &s,
            crate::api::PlanTarget::Game(id.clone()),
            None,
            Vec::new(),
            None,
            wtm_model::LaunchOptions::default(),
        )
    };

    floor_all(&s).await;
    let ledger = wtm_prefix::appdefaults::load(&pfx).unwrap();
    let before = ledger.titles[&owner].clone();
    assert_eq!(before.exes, ["bin/amd64/redeclipse.exe"]);
    assert_eq!(
        before.keys,
        keys_from_plan(&plan_of(&game).await.unwrap()),
        "the floor is the plan's"
    );
    assert!(!before.keys.mac_driver.is_empty(), "{before:?}");
    assert!(holds_floor(&pfx, "redeclipse.exe", &before.keys));
    assert!(ledger.titles[&never].keys.is_empty(), "it never planned");
    // A title that routinely does not plan here is no warning: floor_all meets it at every
    // library refresh.
    let routine = plan_of(&GameId::steam(588_430)).await.unwrap_err();
    assert!(!floor_warns(routine.kind), "{routine:?}");

    // The title's plan fails from now on, and an update brought a second exe.
    let overrides = wtm_store::Paths::custom(&data).game_overrides(&game);
    std::fs::write(&overrides, "schema = [damaged").unwrap();
    let damaged = plan_of(&game).await.unwrap_err();
    assert!(
        floor_warns(damaged.kind),
        "a damaged file is a warning: {damaged:?}"
    );
    let root = wtm_model::default_steamapps(&data).join("common/Red Eclipse 2");
    std::fs::create_dir_all(root.join("Tools")).unwrap();
    std::fs::write(root.join("Tools/Editor.exe"), b"MZ").unwrap();
    let exes = ["Tools/Editor.exe", "bin/amd64/redeclipse.exe"];

    floor_all(&s).await;
    let ledger = wtm_prefix::appdefaults::load(&pfx).unwrap();
    assert_eq!(
        ledger.titles[&owner].keys, before.keys,
        "floor_all kept them"
    );
    assert_eq!(
        ledger.titles[&owner].exes, exes,
        "floor_all refreshed the exes"
    );
    assert!(
        ledger.titles[&never].keys.is_empty(),
        "it still never planned"
    );
    for exe in ["redeclipse.exe", "Editor.exe"] {
        assert!(holds_floor(&pfx, exe, &before.keys), "floor_all: {exe}");
    }
    std::fs::remove_file(root.join("Tools/Editor.exe")).unwrap();
    floor_one(&s, 967_460).await;
    let ledger = wtm_prefix::appdefaults::load(&pfx).unwrap();
    assert_eq!(
        ledger.titles[&owner].keys, before.keys,
        "floor_one kept them"
    );
    assert_eq!(ledger.titles[&owner].exes, ["bin/amd64/redeclipse.exe"]);
    assert!(holds_floor(&pfx, "redeclipse.exe", &before.keys));
    assert!(
        !user_reg(&pfx).has_key("Software\\Wine\\AppDefaults\\Editor.exe"),
        "floor_one refreshed the exes"
    );

    // Repaired: the keys follow the plan again.
    crate::services::compat::overrides_set(&data, &game, &ctrl(false)).unwrap();
    floor_one(&s, 967_460).await;
    let after = keys_from_plan(&plan_of(&game).await.unwrap());
    assert_ne!(after, before.keys);
    let ledger = wtm_prefix::appdefaults::load(&pfx).unwrap();
    assert_eq!(ledger.titles[&owner].keys, after);
    assert!(holds_floor(&pfx, "redeclipse.exe", &after));
}

/// `WINE_D3D_CONFIG`'s settings reach `AppDefaults\<exe>\Direct3D` typed as wined3d reads them
/// from the registry: the DWORD ones (`csmt`, `MaxVersionGL`, …) as `REG_DWORD` with `strtoul`'s
/// parse, the rest as strings. An env setting replaces a registry op of its name and type (wined3d
/// prefers the environment) but never one of another type.
#[test]
fn plan_keys_type_the_wined3d_settings() {
    let id = PrefixId::steam_local("67e29fb3").unwrap();
    let mut plan = launch_plan_for(
        &id,
        vec![
            wtm_model::PrefixOp::Registry(wtm_model::RegOp {
                hive: wtm_model::Hive::User,
                key: "Software\\Wine\\Direct3D".into(),
                value: "MaxVersionGL".into(),
                data: Some(wtm_model::RegData::Dword(0x0003_0002)),
            }),
            wtm_model::PrefixOp::Registry(wtm_model::RegOp {
                hive: wtm_model::Hive::User,
                key: "Software\\Wine\\Direct3D".into(),
                value: "VideoMemorySize".into(),
                data: Some(wtm_model::RegData::Dword(2048)),
            }),
        ],
    );
    plan.env
        .set(
            "WINE_D3D_CONFIG",
            "renderer=gl,csmt=0,MaxVersionGL=0x40006;SampleCount=010,VideoMemorySize=4096,\
             VideoPciVendorID=4318x,=x,junk",
            wtm_model::EnvSource::Plan,
        )
        .unwrap();
    let k = keys_from_plan(&plan);
    let want: Vec<(&str, wtm_model::RegData)> = vec![
        ("MaxVersionGL", wtm_model::RegData::Dword(0x0004_0006)),
        ("SampleCount", wtm_model::RegData::Dword(8)),
        ("VideoMemorySize", wtm_model::RegData::Dword(2048)),
        ("VideoPciVendorID", wtm_model::RegData::Dword(4318)),
        ("csmt", wtm_model::RegData::Dword(0)),
        ("renderer", wtm_model::RegData::Sz("gl".into())),
    ];
    let got: Vec<(&str, wtm_model::RegData)> = k
        .direct3d
        .iter()
        .map(|(n, d)| (n.as_str(), d.clone()))
        .collect();
    assert_eq!(got, want);
    for (v, n) in [
        ("0", 0),
        ("12", 12),
        ("0x1F", 31),
        ("017", 15),
        ("-1", u32::MAX),
        ("", 0),
    ] {
        assert_eq!(strtoul(v), n, "{v:?}");
    }
}

/// A host that records `reg_import` instead of running it (the client's server is a held lock
/// here, not a Wine process) and hands everything else to `inner`.
struct RegRecorder {
    inner: Arc<dyn PrefixProcesses>,
    imports: std::sync::Mutex<Vec<(PrefixId, Vec<wtm_model::PrefixOp>)>>,
}

#[async_trait]
impl wtm_model::WineExec for RegRecorder {
    async fn run_tool(
        &self,
        prefix: &wtm_model::PrefixHandle,
        tool: wtm_model::WineTool,
        deadline: Duration,
    ) -> Result<wtm_model::ToolOutput, CoreError> {
        self.inner.run_tool(prefix, tool, deadline).await
    }
}

#[async_trait]
impl PrefixProcesses for RegRecorder {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<wtm_model::PrefixHandle, CoreError> {
        self.inner.attach(prefix, runtime).await
    }
    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<wtm_model::PrefixHandle, CoreError> {
        self.inner.ensure_server(prefix, linger).await
    }
    async fn spawn(
        &self,
        spec: wtm_model::ProcessSpec,
        io: &wtm_model::SessionIo,
    ) -> Result<wtm_model::StartedProcess, CoreError> {
        self.inner.spawn(spec, io).await
    }
    async fn reg_import(
        &self,
        prefix: &PrefixId,
        ops: &[wtm_model::PrefixOp],
    ) -> Result<(), CoreError> {
        self.imports
            .lock()
            .unwrap()
            .push((prefix.clone(), ops.to_vec()));
        Ok(())
    }
    async fn stop(
        &self,
        prefix: &PrefixId,
        target: wtm_model::StopTarget,
        mode: wtm_model::StopMode,
    ) -> Result<(), CoreError> {
        self.inner.stop(prefix, target, mode).await
    }
    async fn server(&self, prefix: &PrefixId) -> Result<Option<wtm_model::ProcRef>, CoreError> {
        self.inner.server(prefix).await
    }
}

/// Task 10 on the Steam prefix: a r1 Steam prefix whose client runs (its server lock held) gets
/// the current profile (r4) at its next Steam-prefix launch through the host's `reg_import`
/// (`OnlineRegExe`), the hive files untouched and no server stopped; the meta records r4. r4's
/// AeDebug `Auto="1"` (both views) and `winedbg.exe` go the same way.
#[tokio::test(flavor = "multi_thread")]
async fn the_steam_prefix_takes_a_profile_upgrade_through_its_running_client() {
    let d = tempfile::tempdir().unwrap();
    let sup = supervisor(d.path());
    let host = Arc::new(RegRecorder {
        inner: Arc::new(sup.clone()),
        imports: std::sync::Mutex::new(Vec::new()),
    });
    let s = services_on(d.path(), host.clone());
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    force_ready(d.path(), &t.template);
    let made = steam_prefix_source(&s, &sik(), false)
        .await
        .unwrap()
        .create(&JobCx::detached())
        .await
        .unwrap();
    let id = made.prefix.meta.id.clone();
    let pfx = made.prefix.pfx.as_path().to_path_buf();
    // As a build of profile r1 left it.
    let mut old = layout::load(made.prefix.dir.as_path()).unwrap();
    old.meta.profile_rev = 1;
    wtm_prefix::hive::edit_offline(&pfx, &as_left_by(1), 1).unwrap();
    layout::write_meta(&old).unwrap();
    host.imports.lock().unwrap().clear();
    let before = std::fs::read(pfx.join("user.reg")).unwrap();
    let before_sys = std::fs::read(pfx.join("system.reg")).unwrap();
    let _client = ServerLock::hold(&pfx);
    assert!(wtm_prefix::server::server_running(&pfx));
    let p = ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), None)
        .await
        .unwrap();
    assert_eq!(p.meta.profile_rev, tmpl::TEMPLATE_REV);
    assert_eq!(
        layout::load(p.dir.as_path()).unwrap().meta.profile_rev,
        tmpl::TEMPLATE_REV
    );
    let imports = host.imports.lock().unwrap().clone();
    let values: Vec<String> = imports
        .iter()
        .filter(|(p, _)| *p == id)
        .flat_map(|(_, ops)| ops.iter())
        .filter_map(|o| match o {
            wtm_model::PrefixOp::Registry(r) => Some(format!("{}={:?}", r.value, r.data)),
            _ => None,
        })
        .collect();
    assert_eq!(
        values,
        [
            "Auto=Some(Sz(\"1\"))",
            "Auto=Some(Sz(\"1\"))",
            "winedbg.exe=Some(Sz(\"\"))",
            "LeftCommandIsCtrl=Some(Sz(\"n\"))",
            "RightCommandIsCtrl=Some(Sz(\"n\"))",
            "RetinaMode=Some(Sz(\"n\"))",
            "LogPixels=Some(Dword(96))",
        ],
        "the r1 -> r4 delta through the running server: {imports:?}"
    );
    assert_eq!(
        std::fs::read(pfx.join("system.reg")).unwrap(),
        before_sys,
        "the system hive file is the server's too"
    );
    assert_eq!(
        std::fs::read(pfx.join("user.reg")).unwrap(),
        before,
        "the hive file is the server's while it runs"
    );
}

/// A8's install path without injected providers ([`install_specs`]): an archive in the downloads
/// folder is adopted (verified, nothing fetched), one the store keeps is installed from there, an
/// installed one is left alone; the step-8 hooks run for each new artifact, the job's journal and
/// bus see them (`ArtifactEvent::Installed`, so `/engines` and `/welcome` refetch). The selection
/// ([`runtime_install_specs`]) is the runtime and its required providers, less what is installed.
#[tokio::test(flavor = "multi_thread")]
async fn ensure_runtimes_install_adopts_installs_and_announces() {
    use wtm_fetch::{CatalogFile, InstallSpec};
    use wtm_model::catalog::{ArchiveFormat, ArchiveSpec};
    let t = tempfile::tempdir().unwrap();
    let data = t.path().join("data");
    let spec = |id: &str, bytes: &[u8]| {
        let sha256 = wtm_store::tree::sha256_bytes(bytes);
        let urls = vec!["http://127.0.0.1:9/payload.bin".to_owned()];
        InstallSpec {
            artifact: wtm_model::ArtifactRef {
                id: id.parse().unwrap(),
                version: "1".into(),
                sha256,
            },
            archive: ArchiveSpec {
                format: ArchiveFormat::File,
                size: bytes.len() as u64,
                unpacked_size: Some(bytes.len() as u64),
                sha256,
                urls: urls.clone(),
                verification: wtm_model::Verification::UpstreamDigest,
                first_seen: None,
            },
            provenance: wtm_model::Provenance {
                urls,
                verification: wtm_model::Verification::UpstreamDigest,
                first_seen: None,
                licence: "MIT".into(),
                source: wtm_model::SourceStatus::Missing {
                    note: "test fixture".into(),
                },
                redistributable: false,
            },
            file: CatalogFile::Runtimes,
            unix_arch: None,
            entry: None,
            onboarding: false,
            user_fetched: false,
            min_macos: None,
            catalog_rev: None,
            required: Vec::new(),
            macho: Vec::new(),
        }
    };
    let adopted = spec("runtime/fake-adopted-1", b"adopted runtime bytes");
    let kept = spec("runtime/fake-kept-1", b"kept runtime bytes");
    let paths = wtm_store::Paths::custom(&data);
    std::fs::create_dir_all(paths.downloads()).unwrap();
    std::fs::write(
        paths.download_archive(&kept.archive.sha256.to_hex()),
        b"kept runtime bytes",
    )
    .unwrap();
    let downloads = t.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join("adopted.tar.xz"), b"adopted runtime bytes").unwrap();
    std::fs::write(downloads.join("notes.txt"), b"x").unwrap();
    let store = Arc::new(wtm_store::Store::open(paths).unwrap());
    let hook = Arc::new(StepEight::default());
    let hooks: Vec<Arc<dyn PrepareHook>> = vec![hook.clone()];
    let rec = wtm_testkit::fakes::RecordingSink::new();
    let cx = cx_with(rec.clone());
    let specs = [adopted.clone(), kept.clone()];
    let got = install_specs(store.clone(), &hooks, &specs, Some(&downloads), &cx)
        .await
        .unwrap();
    assert_eq!(got, [adopted.artifact.clone(), kept.artifact.clone()]);
    for a in [&adopted, &kept] {
        assert!(
            store
                .installed_build(&a.artifact)
                .unwrap()
                .is_some_and(|i| i.state == wtm_store::IndexState::Installed),
            "{}",
            a.id()
        );
    }
    let announced: Vec<wtm_model::ArtifactRef> = rec
        .events()
        .into_iter()
        .filter_map(|e| match e {
            wtm_model::CoreEvent::Artifact(wtm_model::ArtifactEvent::Installed { artifact }) => {
                Some(artifact)
            }
            _ => None,
        })
        .collect();
    assert_eq!(announced, got, "each install is announced once");
    assert_eq!(
        *hook.0.lock().unwrap(),
        [adopted.id().clone(), kept.id().clone()],
        "the step-8 hooks ran"
    );
    // Again: installed, nothing to do, nothing announced.
    rec.clear();
    let again = install_specs(store.clone(), &hooks, &specs, Some(&downloads), &cx)
        .await
        .unwrap();
    assert!(again.is_empty());
    assert!(
        !rec.events()
            .iter()
            .any(|e| matches!(e, wtm_model::CoreEvent::Artifact(_))),
        "{:?}",
        rec.events()
    );

    // The selection: the dappermint lane's runtime and the providers it requires, less what is
    // installed.
    let c = catalog().unwrap();
    let dm = c
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str().contains("dappermint"))
        .expect("dappermint is in the catalog");
    let nothing = wtm_runtime::FnTrees(|_: &wtm_model::ArtifactRef| None);
    let all: Vec<ArtifactId> = runtime_install_specs(&c, &nothing, &dm)
        .unwrap()
        .iter()
        .map(|s| s.id().clone())
        .collect();
    let mut want: Vec<ArtifactId> = dm.requires.iter().map(|r| r.artifact.clone()).collect();
    want.push(dm.artifact.id.clone());
    assert_eq!(all, want);
    let runtime_only = runtime_install_specs(
        &c,
        &wtm_runtime::FnTrees(|a: &wtm_model::ArtifactRef| {
            (a.id.kind() != ArtifactKind::Runtime).then(|| UnixPath::new("/installed").unwrap())
        }),
        &dm,
    )
    .unwrap();
    let ids: Vec<&ArtifactId> = runtime_only.iter().map(|s| s.id()).collect();
    assert_eq!(ids, [&dm.artifact.id]);
}

/// A step-8 hook that records what it prepared.
#[derive(Default)]
struct StepEight(std::sync::Mutex<Vec<ArtifactId>>);

#[async_trait]
impl PrepareHook for StepEight {
    fn name(&self) -> &str {
        "build-template"
    }

    fn applies(&self, _a: &InstalledArtifact) -> bool {
        true
    }

    async fn prepare(&self, a: &InstalledArtifact, _cx: &JobCx) -> Result<(), CoreError> {
        self.0.lock().unwrap().push(a.artifact.id.clone());
        Ok(())
    }
}

#[tokio::test]
async fn library_folders_follow_libraries_toml() {
    let d = tempfile::tempdir().unwrap();
    // libraries.toml's stub is the default folder: `s:` → `$DATA/steam/library`, as before M4.
    assert_eq!(
        steam_library_drives(d.path()).unwrap(),
        wtm_prefix::drives::library_letters(&[UnixPath::new(wtm_model::default_library_root(
            d.path()
        ))
        .unwrap()])
        .unwrap()
    );
}

/// A minimal 32-bit (i386) PE whose `.rdata` names `dlls`.
fn pe32(dlls: &[&str]) -> Vec<u8> {
    let mut b = pe(dlls);
    b[0x84..0x86].copy_from_slice(&0x014cu16.to_le_bytes());
    b
}

/// cnc-ddraw's `ddraw.ini`, as its archive ships it (CRLF; `[ddraw]` says exclusive fullscreen; a
/// per-game section).
const CNC_DDRAW_INI: &str = "; cnc-ddraw\r\n[ddraw]\r\nfullscreen=false\r\nwindowed=false\r\n\
                             maintas=false\r\nrenderer=auto\r\n\r\n[Barney]\r\nmaintas=false\r\n";

/// The user's default for cnc-ddraw (2026-11-10, borderless fullscreen with the aspect ratio
/// kept), end to end on fake Wine: the launch composer's step 3 for a 32-bit DirectDraw game
/// links cnc-ddraw and writes the archive's own `ddraw.ini` beside the link (`syswow64`, where
/// cnc-ddraw reads it), with `windowed`, `fullscreen` and `maintas` on; the next launch leaves an
/// ini the user changed alone, and puts back one that was deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_directdraw_launch_writes_cnc_ddraws_ini_beside_its_link_and_keeps_the_users() {
    let d = tempfile::tempdir().unwrap();
    let (s, sup) = ready_sik(d.path()).await;
    // The cnc-ddraw archive as an install leaves it: its DLL (unstamped) and its own ini.
    let r = runtime_ref(&ArtifactId::new("renderer/cnc-ddraw-7.1.0.0").unwrap());
    let store = d
        .path()
        .join("artifacts")
        .join(r.id.kind().dir())
        .join(format!("{}-{}", r.id.name(), r.sha8()));
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("ddraw.dll"), b"MZ cnc-ddraw").unwrap();
    std::fs::write(store.join("ddraw.ini"), CNC_DDRAW_INI).unwrap();
    // A 32-bit game that imports ddraw.dll.
    let exe = d.path().join("games/cave/Doukutsu.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, pe32(&["ddraw.dll"])).unwrap();
    let game = crate::services::library::game_add_local(
        &s,
        crate::api::AddLocalGame {
            exe: exe.display().to_string(),
            title: Some("Cave".into()),
        },
    )
    .await
    .unwrap()
    .id;
    let target = crate::api::PlanTarget::Game(game);
    let launch = || async {
        let plan = crate::services::library::launch_plan(
            &s,
            target.clone(),
            None,
            Vec::new(),
            None,
            wtm_model::LaunchOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            plan.chosen_choice().map(|c| c.renderer.as_str().to_owned()),
            Some("cnc-ddraw-7.1.0.0".to_owned())
        );
        let root = crate::services::library::launch_drive_root(&s, &target)
            .await
            .unwrap();
        ensure_for_launch(&s, &plan, Some(&root)).await.unwrap()
    };

    let p = launch().await;
    let sys = p.pfx.as_path().join("drive_c/windows/syswow64");
    assert_eq!(
        std::fs::read_link(sys.join("ddraw.dll")).unwrap(),
        store.join("ddraw.dll")
    );
    let ini = sys.join("ddraw.ini");
    let borderless = "; cnc-ddraw\r\n[ddraw]\r\nfullscreen=true\r\nwindowed=true\r\n\
                      maintas=true\r\nrenderer=auto\r\n\r\n[Barney]\r\nmaintas=false\r\n";
    assert_eq!(std::fs::read_to_string(&ini).unwrap(), borderless);
    assert!(
        std::fs::symlink_metadata(&ini).unwrap().is_file(),
        "a copy in the prefix, never a link into the read-only store"
    );
    assert!(
        p.meta
            .applied
            .ops
            .iter()
            .any(|o| matches!(o, wtm_model::PrefixOp::Seed(s) if s.path.as_str() == "drive_c/windows/syswow64/ddraw.ini")),
        "{:?}",
        p.meta.applied.ops
    );

    // The user's own ini (windowed) survives the next launch.
    let windowed = "[ddraw]\r\nwindowed=true\r\nfullscreen=false\r\n";
    std::fs::write(&ini, windowed).unwrap();
    launch().await;
    assert_eq!(std::fs::read_to_string(&ini).unwrap(), windowed);
    // Deleted: the next launch writes the default again (cnc-ddraw would write its exclusive
    // fullscreen one).
    std::fs::remove_file(&ini).unwrap();
    launch().await;
    assert_eq!(std::fs::read_to_string(&ini).unwrap(), borderless);
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}

/// The pre-warm memo: a pre-warm that ran (or failed) and left no registry is remembered for
/// [`PREWARM_MEMO`], then dropped; one that found nothing to do, or that wrote the registry, is
/// not. (A cancelled pre-warm is never noted: `ensure_template` skips the note for a cancelled
/// job, so the next launch retries it.)
#[test]
fn a_prewarm_that_left_no_registry_is_not_repeated_for_a_while() {
    let d = tempfile::tempdir().unwrap();
    let reg = d.path().join("cache/r.bin");
    let t0 = Instant::now();
    let s1 = Duration::from_secs(1);
    assert_eq!(prewarm_repeat(&reg, t0), None);
    let ran = Prewarm::Ran {
        passed: false,
        elapsed: s1,
        verdict: "no verdict".into(),
    };
    prewarm_note(&reg, &ran, t0);
    assert_eq!(prewarm_repeat(&reg, t0 + s1), Some(ran.clone()));
    // After the window the entry is dropped, so even an earlier time no longer finds it.
    assert_eq!(prewarm_repeat(&reg, t0 + PREWARM_MEMO), None);
    assert_eq!(prewarm_repeat(&reg, t0 + s1), None);
    // A failed pre-warm is remembered too.
    let failed = Prewarm::Failed("x".into());
    prewarm_note(&reg, &failed, t0);
    assert_eq!(prewarm_repeat(&reg, t0 + s1), Some(failed));
    // Nothing to do: not remembered (and it clears an earlier entry).
    prewarm_note(&reg, &Prewarm::NoProbe, t0);
    assert_eq!(prewarm_repeat(&reg, t0 + s1), None);
    prewarm_note(&reg, &Prewarm::NotNeeded, t0);
    assert_eq!(prewarm_repeat(&reg, t0 + s1), None);
    // Once the registry exists the entry no longer counts.
    prewarm_note(&reg, &ran, t0);
    std::fs::create_dir_all(reg.parent().unwrap()).unwrap();
    std::fs::write(&reg, b"registry").unwrap();
    assert_eq!(prewarm_repeat(&reg, t0 + s1), None);
    // A run that wrote it clears the entry.
    std::fs::remove_file(&reg).unwrap();
    prewarm_note(&reg, &ran, t0);
    std::fs::write(&reg, b"registry").unwrap();
    prewarm_note(
        &reg,
        &Prewarm::Ran {
            passed: true,
            elapsed: s1,
            verdict: "ok".into(),
        },
        t0,
    );
    std::fs::remove_file(&reg).unwrap();
    assert_eq!(prewarm_repeat(&reg, t0 + s1), None);
}

/// The fake runtime provider whose runtimes carry GStreamer: `GST_REGISTRY` names `registry`.
struct GstProvider {
    inner: Arc<FakeRuntimeProvider>,
    registry: PathBuf,
}

#[async_trait]
impl RuntimeProvider for GstProvider {
    fn offers(&self, catalog: &Catalog) -> Vec<RuntimeSpec> {
        self.inner.offers(catalog)
    }
    async fn provision(
        &self,
        spec: &RuntimeSpec,
        cx: &JobCx,
    ) -> Result<InstalledRuntime, CoreError> {
        let mut rt = self.inner.provision(spec, cx).await?;
        let artifact = rt.spec.artifact.id.clone();
        rt.base_env
            .set(
                "GST_REGISTRY",
                self.registry.to_string_lossy(),
                wtm_model::EnvSource::Runtime { artifact },
            )
            .map_err(|e| CoreError::internal(format!("GST_REGISTRY: {e}")))?;
        Ok(rt)
    }
}

/// A host that counts `mfplay.exe` starts and fails each one without running anything (a probe
/// that never writes the registry); everything else goes to `inner`.
struct MfplayCounter {
    inner: Arc<dyn PrefixProcesses>,
    starts: std::sync::atomic::AtomicUsize,
}

impl MfplayCounter {
    fn starts(&self) -> usize {
        self.starts.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl wtm_model::WineExec for MfplayCounter {
    async fn run_tool(
        &self,
        prefix: &wtm_model::PrefixHandle,
        tool: wtm_model::WineTool,
        deadline: Duration,
    ) -> Result<wtm_model::ToolOutput, CoreError> {
        self.inner.run_tool(prefix, tool, deadline).await
    }
}

#[async_trait]
impl PrefixProcesses for MfplayCounter {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<wtm_model::PrefixHandle, CoreError> {
        self.inner.attach(prefix, runtime).await
    }
    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<wtm_model::PrefixHandle, CoreError> {
        self.inner.ensure_server(prefix, linger).await
    }
    async fn spawn(
        &self,
        spec: wtm_model::ProcessSpec,
        io: &wtm_model::SessionIo,
    ) -> Result<wtm_model::StartedProcess, CoreError> {
        if spec
            .program
            .exe
            .as_str()
            .to_ascii_lowercase()
            .ends_with("mfplay.exe")
        {
            self.starts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Err(CoreError::internal("fake mfplay: no registry written"));
        }
        self.inner.spawn(spec, io).await
    }
    async fn reg_import(
        &self,
        prefix: &PrefixId,
        ops: &[wtm_model::PrefixOp],
    ) -> Result<(), CoreError> {
        self.inner.reg_import(prefix, ops).await
    }
    async fn stop(
        &self,
        prefix: &PrefixId,
        target: wtm_model::StopTarget,
        mode: wtm_model::StopMode,
    ) -> Result<(), CoreError> {
        self.inner.stop(prefix, target, mode).await
    }
    async fn server(&self, prefix: &PrefixId) -> Result<Option<wtm_model::ProcRef>, CoreError> {
        self.inner.server(prefix).await
    }
}

/// One A8 launch (the template build, `ensure_runtime`, then `ensure_for_launch` with a new
/// prefix) on a runtime with GStreamer whose pre-warm never writes the registry: `mfplay` starts
/// once, at the template build; the later ready-template calls do not repeat it.
#[tokio::test(flavor = "multi_thread")]
async fn one_launch_runs_the_media_prewarm_once() {
    if !testapps_built() || TestApps::from_env().media_probe().is_none() {
        eprintln!("skipped: cargo xtask testapps has not built mfplay.exe");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let bins = FakeWineBins::locate().unwrap();
    let provider = GstProvider {
        inner: Arc::new(
            FakeRuntimeProvider::with_catalog(
                catalog().unwrap(),
                d.path(),
                MacVersion::new(26, 6, 0),
            )
            .with_fake_binaries(bins),
        ),
        registry: d.path().join("cache/gstreamer/t/registry.x86_64.bin"),
    };
    let sup = supervisor(d.path());
    let host = Arc::new(MfplayCounter {
        inner: Arc::new(sup.clone()),
        starts: std::sync::atomic::AtomicUsize::new(0),
    });
    let seams = Seams::new()
        .with_runtime_provider(Arc::new(provider))
        .with_prefix_processes(host.clone());
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(d.path().to_path_buf()),
        seams,
    };
    let JobResult::Template(t) = done(&s, template_build(&s, sik(), false).await)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        t.ready,
        "testapps are built, so the template is ready: {t:?}"
    );
    force_ready(d.path(), &t.template);
    assert_eq!(host.starts(), 1, "the template build pre-warms once");
    let cx = cx_with(Arc::new(wtm_model::NullSink));
    ensure_runtime(&s, &sik(), &cx).await.unwrap();
    let id = PrefixId::scratch("exe", "67e29fb3").unwrap();
    let dir = UnixPath::new(d.path().join("games/one")).unwrap();
    ensure_for_launch(&s, &launch_plan_for(&id, Vec::new()), Some(&dir))
        .await
        .unwrap();
    assert!(
        !d.path()
            .join("cache/gstreamer/t/registry.x86_64.bin")
            .exists(),
        "the fake mfplay writes no registry"
    );
    assert_eq!(host.starts(), 1, "one mfplay start for the whole launch");
    let report = sup.drain().await.unwrap();
    assert!(report.is_clean(), "{report:?}");
}
