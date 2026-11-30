use super::*;
use crate::hive::OfflineHive;
use std::sync::Arc;
use wtm_model::{
    Bitness, CanaryId, CancellationToken, EnvSet, Hive, NullSink, PrefixEnv, PrefixProcesses,
    RegData, RendererId, WineExec as _,
};
use wtm_testkit::direct::{DirectWineExec, LockPolicy};
use wtm_testkit::fixtures::{self, FakeWineBins};

/// A fake-Wine Sikarugir (its `wine`/`wineserver` are testkit's fakes), a host for it, a data
/// root and dummy canary programs (fake Wine imitates them by file name).
struct World {
    d: tempfile::TempDir,
    rt: InstalledRuntime,
    host: DirectWineExec,
    bin: PathBuf,
    user: String,
}

fn world() -> World {
    world_as(None)
}

/// [`world`], with fake Wine running as `wine_user` while the Mac user (the builder's `Owner`)
/// stays the session's: what a runtime that names every Windows user the same does
/// (winecx-gptk 4.8.1's `crossover`).
fn world_as(wine_user: Option<&str>) -> World {
    let d = tempfile::tempdir().unwrap();
    let bins = FakeWineBins::locate().unwrap();
    let rt = fixtures::sikarugir(&d.path().join("data"));
    fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
    let mut session = fixtures::test_session(d.path());
    // fake Wine names the profile after `USER`, which the host sets from the session.
    let user = session.user.clone();
    if let Some(u) = wine_user {
        session.user = u.to_owned();
    }
    let host = DirectWineExec::unbound(session, d.path().join("logs")).with_lock(LockPolicy::None);
    let bin = d.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for app in [
        "hello64.exe",
        "hello32.exe",
        "d3d11tri.exe",
        "d3d9tri32.exe",
        "vktri32.exe",
    ] {
        std::fs::write(bin.join(app), b"MZ").unwrap();
    }
    World {
        d,
        rt,
        host,
        bin,
        user,
    }
}

fn canary(
    w: &World,
    app: &str,
    bitness: Bitness,
    renderer: Option<&str>,
    pass: &str,
    required: bool,
) -> CanarySpec {
    CanarySpec {
        id: CanaryId::new(app.trim_end_matches(".exe")).unwrap(),
        app: app.into(),
        exe: w.bin.join(app),
        args: vec!["--frames".into(), "30".into()],
        bitness,
        renderer: renderer.map(|r| RendererId::new(r).unwrap()),
        env: EnvSet::new(),
        pass_line: pass.into(),
        required,
        deadline: Duration::from_secs(20),
    }
}

fn canaries(w: &World) -> Vec<CanarySpec> {
    vec![
        canary(w, "hello64.exe", Bitness::X64, None, "PASS hello", true),
        canary(w, "hello32.exe", Bitness::X86, None, "PASS hello", true),
        canary(
            w,
            "d3d11tri.exe",
            Bitness::X64,
            Some("dxmt-0.80"),
            "PASS d3d11",
            false,
        ),
        canary(
            w,
            "d3d9tri32.exe",
            Bitness::X86,
            Some("wined3d-gl"),
            "PASS d3d9",
            false,
        ),
        canary(
            w,
            "vktri32.exe",
            Bitness::X86,
            Some("winevulkan"),
            "PASS vulkan",
            false,
        ),
    ]
}

fn builder<'a>(w: &'a World, canaries: Vec<CanarySpec>) -> Builder<'a> {
    Builder {
        data: w.rt.root.as_path().ancestors().nth(3).unwrap(),
        runtime: &w.rt,
        env: ProbeEnv {
            host: &w.host,
            runtime: &w.rt,
            scratch: w.d.path().to_path_buf(),
            logs: w.d.path().join("canary-logs"),
            events: Arc::new(NullSink),
            cancel: CancellationToken::new(),
        },
        owner: Owner {
            user: &w.user,
            home: w.d.path(),
        },
        canaries,
        skipped: Vec::new(),
    }
}

#[tokio::test]
async fn builds_profiles_validates_and_commits_a_template() {
    let w = world();
    let b = builder(&w, canaries(&w));
    let built = ensure(&b, false).await.unwrap();
    assert!(!built.reused);
    assert!(built.report.ready, "{:?}", built.report);
    assert_eq!(built.report.results.len(), 5);
    assert!(built.report.results.iter().all(|r| r.passed));
    assert!(built.report.disabled_renderers().is_empty());
    let dir = template_dir(b.data, &template_id(&w.rt.spec.artifact));
    assert_eq!(built.prefix.dir.as_path(), dir);
    assert_eq!(
        built.prefix.meta.id,
        template_id(&w.rt.spec.artifact).prefix_id()
    );
    assert_eq!(built.prefix.meta.role, PrefixRole::Template);
    assert_eq!(built.prefix.meta.profile_rev, TEMPLATE_REV);
    assert_eq!(read_report(&dir).unwrap().unwrap(), built.report);
    // The profile.
    let pfx = built.prefix.pfx.as_path();
    let sys = OfflineHive::load(&pfx.join("system.reg")).unwrap();
    // r4: Wine's own `Auto=1` in both views (with `Auto=0` a crash asks "Do you wish to debug
    // it?"), and no debugger.
    for key in [
        "Software\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug",
        "Software\\Wow6432Node\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug",
    ] {
        assert_eq!(sys.get(key, "Auto"), Some(RegData::Sz("1".into())), "{key}");
        assert_eq!(sys.get(key, "Debugger"), None, "{key}");
    }
    let user = OfflineHive::load(&pfx.join("user.reg")).unwrap();
    assert_eq!(
        user.get("Software\\Wine\\Mac Driver", "LeftOptionIsAlt"),
        Some(RegData::Sz("y".into()))
    );
    assert_eq!(
        user.get("Software\\Wine\\Mac Driver", "RetinaMode"),
        Some(RegData::Sz("n".into()))
    );
    assert_eq!(
        user.get("Control Panel\\Desktop", "LogPixels"),
        Some(RegData::Dword(96))
    );
    for dll in ["winemenubuilder.exe", "winedbg.exe"] {
        assert_eq!(
            user.get("Software\\Wine\\DllOverrides", dll),
            Some(RegData::Sz(String::new())),
            "{dll}"
        );
    }
    assert_eq!(
        crate::userdirs::state(pfx, &w.user, wtm_model::UserDir::Desktop),
        crate::userdirs::DirState::Real
    );
    // No server, no clone, no build dir left behind.
    assert!(!crate::server::server_running(pfx));
    let left: Vec<String> = std::fs::read_dir(templates_dir(b.data))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, [template_id(&w.rt.spec.artifact).to_string()]);
    assert!(
        std::fs::read_dir(w.d.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".probe")),
        "the canary clone is gone"
    );
    // Reused without --rebuild; replaced with it.
    let again = ensure(&b, false).await.unwrap();
    assert!(again.reused);
    assert_eq!(again.elapsed, Duration::ZERO);
    let rebuilt = ensure(&b, true).await.unwrap();
    assert!(!rebuilt.reused);
    assert!(rebuilt.report.ready);
    assert!(load_ready(b.data, &w.rt, &w.user).unwrap().is_some());
    assert!(load_ready(b.data, &w.rt, "someone-else").unwrap().is_none());
    w.host.drain().await.unwrap();
}

/// A runtime whose Wine names every Windows user `crossover` (winecx-gptk 4.8.1, [M WP-4.7 Q4]):
/// `wineboot -i` makes `drive_c/users/crossover` while the Mac user is someone else. The
/// template takes that profile (real folders, none made for the Mac user), is kept for any Mac
/// user (Wine runs as `crossover` for all of them), and a game prefix is cloned from it.
#[tokio::test]
async fn a_runtime_that_names_every_windows_user_the_same_gets_a_template() {
    let w = world_as(Some("crossover"));
    assert_ne!(w.user, "crossover");
    let b = builder(&w, canaries(&w)[..2].to_vec());
    let built = ensure(&b, false).await.unwrap();
    assert!(built.report.ready, "{:?}", built.report);
    let pfx = built.prefix.pfx.as_path();
    assert_eq!(
        userdirs::windows_user(pfx, &w.user).as_deref(),
        Some("crossover")
    );
    for d in userdirs::ALL {
        assert_eq!(
            userdirs::state(pfx, "crossover", d),
            userdirs::DirState::Real,
            "{d:?}"
        );
    }
    assert!(!userdirs::profile_dir(pfx, &w.user).exists());
    assert!(load_ready(b.data, &w.rt, &w.user).unwrap().is_some());
    assert!(load_ready(b.data, &w.rt, "someone-else").unwrap().is_some());
    assert!(ensure(&b, false).await.unwrap().reused);

    let req = crate::create::CreateRequest {
        id: wtm_model::PrefixId::game("cave-story", &w.rt.spec.artifact.sha8()).unwrap(),
        role: PrefixRole::Game {
            game: wtm_model::GameId::steam(200900),
        },
        drives: DrivePolicy::Open,
        user_dirs: UserDirPolicy::RealDirs,
    };
    let dir = b_data(&w).join("prefixes").join(req.id.as_str());
    let owner = Owner {
        user: &w.user,
        home: w.d.path(),
    };
    let p = crate::create::from_template(&built.prefix, &w.rt, &dir, &req, &owner)
        .unwrap()
        .prefix;
    assert_eq!(
        userdirs::state(p.pfx.as_path(), "crossover", wtm_model::UserDir::Documents),
        userdirs::DirState::Real
    );
    assert!(!userdirs::profile_dir(p.pfx.as_path(), &w.user).exists());
    w.host.drain().await.unwrap();
}

/// A kept template runs the canaries it has no result for (a renderer installed after it was
/// built) and stores them in its report; nothing is rebuilt.
#[tokio::test]
async fn a_kept_template_is_validated_against_canaries_it_has_not_run() {
    let w = world();
    let all = canaries(&w);
    let first = build(&builder(&w, all[..2].to_vec())).await.unwrap();
    assert_eq!(first.report.results.len(), 2);
    let marker = std::fs::metadata(first.prefix.dir.as_path().join(layout::MARKER))
        .unwrap()
        .modified()
        .unwrap();
    let b = builder(&w, all.clone());
    assert_eq!(unvalidated(&first.report, &b.canaries).len(), 3);
    let kept = ensure(&b, false).await.unwrap();
    assert!(kept.reused, "the template is kept, not rebuilt");
    assert!(kept.elapsed > Duration::ZERO);
    assert_eq!(kept.canaries.len(), 3);
    assert!(kept.report.ready);
    assert_eq!(kept.report.results.len(), 5);
    assert_eq!(
        read_report(kept.prefix.dir.as_path()).unwrap().unwrap(),
        kept.report
    );
    assert_eq!(
        std::fs::metadata(kept.prefix.dir.as_path().join(layout::MARKER))
            .unwrap()
            .modified()
            .unwrap(),
        marker
    );
    // Now complete: kept as it is.
    let again = ensure(&b, false).await.unwrap();
    assert!(again.reused);
    assert_eq!(again.elapsed, Duration::ZERO);
    assert!(again.canaries.is_empty());
    w.host.drain().await.unwrap();
}

/// One deadline bounds a probe run: a probe that passed but hangs in teardown is ended before the
/// next probe starts (one probe process at a time), and a probe whose turn comes after the
/// deadline fails as a timeout without running.
#[tokio::test]
async fn probes_run_one_at_a_time_under_one_deadline() {
    let w = world();
    let mut c = canaries(&w);
    let built = build(&builder(&w, c[..2].to_vec())).await.unwrap();
    // hello32 prints its PASS, then never exits.
    c[1].args = vec!["--fake".into(), "print:PASS hello;hang".into()];
    let b = builder(&w, c.clone());
    let started = Instant::now();
    let r = probe::run_in_clone_until(
        &b.env,
        &built.prefix,
        &c[..3],
        &[],
        Some(started + Duration::from_secs(5)),
    )
    .await
    .unwrap();
    let took = started.elapsed();
    assert!(r[0].result.passed, "{:?}", r[0]);
    // hello64 exited at once, so hello32 still had time to run.
    assert!(r[1].result.passed, "{:?}", r[1]);
    assert!(!r[2].result.passed);
    assert!(r[2].verdict.contains("deadline passed"), "{}", r[2].verdict);
    assert_eq!(
        r[2].result.signature.as_ref().unwrap().as_str(),
        "canary-timeout"
    );
    assert!(took >= Duration::from_secs(4), "{took:?}");
    assert!(
        took < probe::EXIT_GRACE + Duration::from_secs(5),
        "{took:?}"
    );
    w.host.drain().await.unwrap();
}

#[tokio::test]
async fn a_failed_renderer_canary_disables_the_renderer_not_the_template() {
    let w = world();
    let mut c = canaries(&w);
    c[2].args = vec![
        "--fake".into(),
        "print:FAIL d3d11 CreateDevice failed;exit:1".into(),
    ];
    let built = build(&builder(&w, c)).await.unwrap();
    assert!(built.report.ready);
    let disabled: Vec<String> = built
        .report
        .disabled_renderers()
        .into_iter()
        .map(|r| r.to_string())
        .collect();
    assert_eq!(disabled, ["dxmt-0.80"]);
    let bad = built.canaries.iter().find(|r| !r.result.passed).unwrap();
    assert_eq!(bad.verdict, "FAIL d3d11 CreateDevice failed");
    assert_eq!(
        bad.result.signature.as_ref().unwrap().as_str(),
        "canary-failed"
    );
    w.host.drain().await.unwrap();
}

#[tokio::test]
async fn a_failed_required_canary_leaves_the_template_not_ready() {
    let w = world();
    let mut c = canaries(&w);
    std::fs::remove_file(w.bin.join("hello32.exe")).unwrap();
    // A hung app is killed at its deadline.
    c[0].args = vec!["--fake".into(), "hang".into()];
    c[0].deadline = Duration::from_millis(800);
    let b = builder(&w, c);
    let built = build(&b).await.unwrap();
    assert!(!built.report.ready);
    let sig = |id: &str| {
        built
            .report
            .results
            .iter()
            .find(|r| r.canary.as_str() == id)
            .and_then(|r| r.signature.clone())
            .unwrap()
            .to_string()
    };
    assert_eq!(sig("hello64"), "canary-timeout");
    assert_eq!(sig("hello32"), "canary-not-built");
    // Not ready: `ensure` builds again instead of reusing it.
    assert!(load_ready(b.data, &w.rt, &w.user).unwrap().is_none());
    w.host.drain().await.unwrap();
}

/// §8.2/§9.1: `mscoree,mshtml` are disabled for `wineboot -i` only.
#[test]
fn the_init_env_disables_mscoree_and_mshtml_and_nothing_else_does() {
    let w = world();
    let p = fixtures::scratch_prefix(w.d.path(), "x", &w.rt, SyncMode::Msync).unwrap();
    let init = init_runtime(&w.rt).unwrap();
    let env = PrefixEnv::new(&p, &init, &init.requires).unwrap();
    let o = env.get("WINEDLLOVERRIDES").unwrap();
    assert_eq!(o, "mscoree,mshtml,winedbg.exe,winemenubuilder.exe=d");
    let normal = PrefixEnv::new(&p, &w.rt, &w.rt.requires).unwrap();
    assert!(!normal.get("WINEDLLOVERRIDES").unwrap().contains("mscoree"));
    // The msync keys are the prefix's either way.
    assert_eq!(env.get("WINEMSYNC"), normal.get("WINEMSYNC"));
}

#[tokio::test]
async fn media_prewarm_runs_only_when_the_registry_is_missing() {
    let mut w = world();
    let built = build(&builder(&w, canaries(&w)[..2].to_vec()))
        .await
        .unwrap();
    let b = builder(&w, Vec::new());
    assert_eq!(
        media_prewarm(&b.env, &built.prefix, None).await,
        Prewarm::NotNeeded
    );
    let reg = w.d.path().join("cache/gstreamer/x/registry.x86_64.bin");
    w.rt.base_env
        .set(
            "GST_REGISTRY",
            reg.to_str().unwrap(),
            EnvSource::Runtime {
                artifact: w.rt.spec.artifact.id.clone(),
            },
        )
        .unwrap();
    let b = builder(&w, Vec::new());
    assert_eq!(
        media_prewarm(&b.env, &built.prefix, None).await,
        Prewarm::NoProbe
    );
    let clip = w.d.path().join("clip.mp4");
    std::fs::write(&clip, b"").unwrap();
    std::fs::write(w.bin.join("mfplay.exe"), b"MZ").unwrap();
    let mut spec = canary(&w, "mfplay.exe", Bitness::X64, None, "PASS ", false);
    spec.args = vec!["--fake".into(), "print:PASS media;exit:0".into()];
    match media_prewarm(&b.env, &built.prefix, Some((spec.clone(), clip.clone()))).await {
        Prewarm::Ran {
            passed, verdict, ..
        } => {
            assert!(passed);
            assert_eq!(verdict, "PASS media");
        }
        other => panic!("{other:?}"),
    }
    std::fs::create_dir_all(reg.parent().unwrap()).unwrap();
    std::fs::write(&reg, b"").unwrap();
    assert_eq!(
        media_prewarm(&b.env, &built.prefix, Some((spec, clip))).await,
        Prewarm::Warm
    );
    w.host.drain().await.unwrap();
}

#[test]
fn leftovers_of_dead_builders_are_removed() {
    let d = tempfile::tempdir().unwrap();
    let base = templates_dir(d.path());
    let dead = {
        let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = c.id();
        c.wait().unwrap();
        pid
    };
    let gone = base.join(format!(".tmpl-67e29fb3-r1.build-{dead}-1"));
    let live = base.join(format!(".tmpl-67e29fb3-r1.build-{}-1", std::process::id()));
    std::fs::create_dir_all(&gone).unwrap();
    std::fs::create_dir_all(&live).unwrap();
    clean_leftovers(d.path());
    assert!(!gone.exists());
    assert!(live.exists());
}

#[test]
fn profile_ops_are_the_section_9_1_profile() {
    let ops = profile_ops();
    assert_eq!(ops.len(), 12);
    assert!(ops.iter().any(|o| o.value == "RightOptionIsAlt"));
    // r4: AeDebug `Auto=1` in both views with no debugger, `winedbg.exe` disabled.
    for key in crate::profile::AEDEBUG_KEYS {
        for (value, data) in [("Auto", Some(RegData::Sz("1".into()))), ("Debugger", None)] {
            assert!(
                ops.contains(&RegOp {
                    hive: Hive::System,
                    key: key.into(),
                    value: value.into(),
                    data,
                }),
                "{key} {value}"
            );
        }
    }
    assert!(ops.contains(&RegOp {
        hive: Hive::User,
        key: "Software\\Wine\\DllOverrides".into(),
        value: "winedbg.exe".into(),
        data: Some(RegData::Sz(String::new())),
    }));
    // §11.4's `Global` defaults, exactly as the planner writes them when a layer changes them.
    let want = |key: &str, value: &str, data: RegData| {
        assert!(
            ops.contains(&RegOp {
                hive: Hive::User,
                key: key.into(),
                value: value.into(),
                data: Some(data),
            }),
            "{key} {value}"
        );
    };
    let mac = "Software\\Wine\\Mac Driver";
    for side in ["Left", "Right"] {
        want(mac, &format!("{side}OptionIsAlt"), RegData::Sz("y".into()));
        want(
            mac,
            &format!("{side}CommandIsCtrl"),
            RegData::Sz("n".into()),
        );
    }
    want(mac, "RetinaMode", RegData::Sz("n".into()));
    want("Control Panel\\Desktop", "LogPixels", RegData::Dword(96));
    let _: &dyn PrefixProcesses = &world().host;
}

/// Step 2b (TEMPLATE_REV 3): with no `share/wine/mono` the step does not run; with one it runs
/// `regsvr32 mscoree.dll` in the build prefix (fake Wine installs nothing, so the key is missing)
/// and the template is ready either way; `has_mono_support` reads the .NET 4 setup key.
#[tokio::test]
async fn wine_mono_support_is_installed_when_the_runtime_ships_it() {
    let w = world();
    let built = build(&builder(&w, canaries(&w))).await.unwrap();
    assert_eq!(built.mono, MonoSupport::NotShipped);
    assert!(built.report.ready);
    let mono =
        w.rt.root
            .join(&w.rt.spec.layout.root)
            .as_path()
            .join("share/wine/mono/wine-mono-10.4.1/support");
    std::fs::create_dir_all(&mono).unwrap();
    assert!(ships_mono(&w.rt));
    let built = build(&builder(&w, canaries(&w))).await.unwrap();
    assert!(
        matches!(&built.mono, MonoSupport::Missing(why) if why.contains("setup key")),
        "{:?}",
        built.mono
    );
    assert!(built.report.ready, "a missing key never un-readies it");
    assert!(built.phases.iter().any(|(p, _)| *p == "mono"));
    let pfx = built.prefix.pfx.as_path();
    assert!(!has_mono_support(pfx));
    crate::hive::edit_offline(
        pfx,
        &[wtm_model::RegOp {
            hive: wtm_model::Hive::System,
            key: NDP4_FULL_KEY.into(),
            value: "Install".into(),
            data: Some(RegData::Dword(1)),
        }],
        1,
    )
    .unwrap();
    assert!(has_mono_support(pfx));
    // The step ran with the runtime's own environment: the tool log is fake Wine's.
    let logs: Vec<String> = walk_names(w.d.path());
    assert!(
        logs.iter().any(|n| n.contains("regsvr32")),
        "regsvr32 ran: {logs:?}"
    );
}

fn walk_names(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            out.push(e.file_name().to_string_lossy().into_owned());
            if p.is_dir() && !p.is_symlink() {
                out.extend(walk_names(&p));
            }
        }
    }
    out
}

fn dosdevices(pfx: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The M3 sitting (contract-changes "M3 sitting: host volume letters"): a disk image mounted
/// while the template is built. Fake Wine's mountmgr gives it `d:`/`d::` at each Wine start
/// (`wineboot -i`, then step 2b), yet the committed template holds only `c:` and `z:` and no
/// letter type. A Scoped clone then runs a program by `D:\` with its server start in front of
/// it (mountmgr again): `d:` stays the game, the volume gets no letter, and none either when a
/// second image is mounted while the server serves.
#[tokio::test]
async fn a_template_built_with_a_disk_image_mounted_bakes_no_letter_for_it() {
    use wtm_testkit::fakewine::{HOST_VOLUMES_FILE, HostVolume};
    let w = world();
    let volume = |n: u32| HostVolume {
        device: format!("/dev/rdisk-fake{n}s1").into(),
        mount: w.d.path().join(format!("Volumes/Bambu Connect {n}")),
        force: None,
    };
    let host = w.d.path().join(HOST_VOLUMES_FILE);
    std::fs::write(&host, format!("{}\n", volume(4).line())).unwrap();
    let share =
        w.rt.root
            .join(&w.rt.spec.layout.root)
            .as_path()
            .join("share/wine");
    std::fs::create_dir_all(share.join("mono/wine-mono-10.4.1/support")).unwrap();
    let built = build(&builder(&w, canaries(&w))).await.unwrap();
    assert!(built.report.ready, "{:?}", built.report);
    assert!(
        built.phases.iter().any(|(p, _)| *p == "mono"),
        "step 2b ran"
    );
    let tpfx = built.prefix.pfx.as_path();
    assert_eq!(dosdevices(tpfx), ["c:", "z:"]);
    let sys = OfflineHive::load(&tpfx.join("system.reg")).unwrap();
    assert!(
        sys.has_key(drives::TYPES_KEY),
        "fake mountmgr ran in the build"
    );
    assert!(sys.value_names(drives::TYPES_KEY).is_empty());

    // The fake mountmgr is live: a bare clone of the template gets the volume at `d:`.
    let bare = w.d.path().join("bare/pfx");
    crate::fsops::clone_tree(tpfx, &bare).unwrap();
    wtm_testkit::fakewine::mount_volume(&bare, &volume(4));
    assert_eq!(dosdevices(&bare), ["c:", "d:", "d::", "z:"]);

    let game = w.d.path().join("Red Eclipse");
    std::fs::create_dir_all(game.join("bin/amd64")).unwrap();
    std::fs::write(game.join("bin/amd64/redeclipse.exe"), b"MZ").unwrap();
    let req = crate::create::CreateRequest {
        id: wtm_model::PrefixId::game("red-eclipse", &w.rt.spec.artifact.sha8()).unwrap(),
        role: PrefixRole::Game {
            game: wtm_model::GameId::steam(967460),
        },
        drives: DrivePolicy::Scoped {
            map: vec![wtm_model::DriveMap {
                letter: wtm_model::DriveLetter::D,
                target: UnixPath::new(&game).unwrap(),
            }],
        },
        user_dirs: UserDirPolicy::RealDirs,
    };
    let dir = b_data(&w).join("prefixes").join(req.id.as_str());
    let owner = Owner {
        user: &w.user,
        home: w.d.path(),
    };
    let p = crate::create::from_template(&built.prefix, &w.rt, &dir, &req, &owner)
        .unwrap()
        .prefix;
    let pfx = p.pfx.as_path();
    let handle = w.host.attach(&p, &w.rt).await.unwrap();
    let out = w
        .host
        .run_tool(
            &handle,
            WineTool::Exe {
                program: wtm_model::DosPath::new("D:\\bin\\amd64\\redeclipse.exe").unwrap(),
                args: Vec::new(),
            },
            Duration::from_secs(20),
        )
        .await
        .unwrap();
    let log = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
    assert_eq!(out.code, 0, "{log}");
    assert!(!log.contains("failed to open"), "{log}");
    let letters = |pfx: &Path| -> Vec<char> {
        drives::mapped(pfx)
            .iter()
            .map(|(l, _)| l.as_char())
            .collect()
    };
    assert_eq!(letters(pfx), ['c', 'd']);
    assert_eq!(
        drives::target(pfx, wtm_model::DriveLetter::D),
        Some(game.clone())
    );
    // A second image mounted while the server serves (fake Wine polls every 25 ms).
    std::fs::write(
        &host,
        format!("{}\n{}\n", volume(4).line(), volume(5).line()),
    )
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(letters(pfx), ['c', 'd']);
    for d in dosdevices(pfx).iter().filter(|n| n.ends_with("::")) {
        assert_eq!(
            std::fs::read_link(pfx.join("dosdevices").join(d)).unwrap(),
            Path::new(drives::RESERVED_TARGET),
            "{d}"
        );
    }
    w.host
        .stop(&p.meta.id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    let sys = OfflineHive::load(&pfx.join("system.reg")).unwrap();
    assert!(sys.value_names(drives::TYPES_KEY).is_empty());
    w.host.drain().await.unwrap();
}

fn b_data(w: &World) -> PathBuf {
    w.rt.root
        .as_path()
        .ancestors()
        .nth(3)
        .unwrap()
        .to_path_buf()
}
