//! The library service on the product core's own inputs (the compiled catalog, the projected
//! store, this Mac), over synthetic PE files in a scratch data root.

use super::*;
use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use std::path::Path;
use wtm_model::{ErrorKind, RejectReason};

fn services(data: &Path) -> Services {
    let bus = EventBus::new();
    Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(data.to_path_buf()),
        seams: Seams::new(),
    }
}

/// A minimal PE image for `machine` whose `.rdata` names `dlls` (what the test apps carry).
fn pe(machine: u16, dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&machine.to_le_bytes());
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

const X64: u16 = 0x8664;
const X86: u16 = 0x014c;

/// Writes `<dir>/bin/<name>` and returns its absolute path.
fn exe(dir: &Path, name: &str, machine: u16, dlls: &[&str]) -> String {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let p = bin.join(name);
    std::fs::write(&p, pe(machine, dlls)).unwrap();
    p.to_str().unwrap().to_owned()
}

/// Creates the store root of catalog artifact `id` (`artifacts/<kind>/<name>-<sha8>`), as an
/// install leaves it, empty.
fn put_artifact(data: &Path, id: &str) {
    let c = interim::catalog().unwrap().catalog();
    let r = c
        .artifact_ref(&wtm_model::ArtifactId::new(id).unwrap())
        .unwrap();
    std::fs::create_dir_all(interim::artifact_root(data, &r)).unwrap();
}

fn head(v: &PlanView) -> &str {
    v.chain[0].renderer.as_str()
}

#[tokio::test]
async fn plan_exe_follows_the_selection_table_and_writes_nothing() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let cases = [
        (
            "d3d11tri.exe",
            X64,
            &["d3d11.dll", "d3dcompiler_47.dll"][..],
            "dxmt-0.80",
        ),
        ("d3d9tri32.exe", X86, &["d3d9.dll"][..], "wined3d-gl"),
        ("gltri.exe", X64, &["OPENGL32.dll"][..], "winemetalgl-3.9.0"),
        (
            "d3d12tri32.exe",
            X86,
            &["d3d12.dll", "dxgi.dll"][..],
            "vkd3d-wine",
        ),
    ];
    for (name, machine, dlls, want) in cases {
        let path = exe(apps.path(), name, machine, dlls);
        let v = plan(
            &s,
            PlanRequest {
                target: PlanTarget::Exe(path.clone()),
                renderer: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(head(&v), want, "{name}");
        assert_eq!(v.exe.as_deref(), Some(path.as_str()));
        assert_eq!(v.runtime.as_str(), "runtime/sikarugir-11.0_1");
        assert_eq!(v.lane, "cx");
        assert_eq!(v.prefix.as_ref().unwrap().as_str(), "s-exe-67e29fb3");
        assert_eq!(v.launch_model, "direct-shim");
        assert_eq!(v.sync, SyncMode::Msync);
        assert_eq!(v.inputs_hash.len(), 64);
        let keys: Vec<&str> = v.values.iter().map(|x| x.key.as_str()).collect();
        for k in [
            "runtime.id",
            "runtime.lane",
            "runtime.sync",
            "graphics.api",
            "graphics.chain",
        ] {
            assert!(keys.contains(&k), "{name}: no {k} in {keys:?}");
        }
    }
    // D3D9: wined3d-VK is the second step (CCR-0R.2-2).
    let v = plan(
        &s,
        PlanRequest {
            target: PlanTarget::Exe(exe(apps.path(), "d3d9tri32.exe", X86, &["d3d9.dll"])),
            renderer: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(v.chain[1].renderer.as_str(), "wined3d-vk");
    // `--renderer` forces the head, at the user layer, and keeps the table behind it.
    let v = plan(
        &s,
        PlanRequest {
            target: PlanTarget::Exe(exe(apps.path(), "d3d9tri.exe", X64, &["d3d9.dll"])),
            renderer: Some(RendererId::new("wined3d-vk").unwrap()),
        },
    )
    .await
    .unwrap();
    assert_eq!(head(&v), "wined3d-vk");
    assert_eq!(v.chain[0].layer, Layer::User);
    assert_eq!(v.chain[1].renderer.as_str(), "wined3d-gl");
    // A preview never writes into the data root.
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

/// M4 contracts C1: the product plans through the second resolve pass, which gets the first
/// plan's routed facts (the lane of its runtime, the chosen renderer, the API and the host's
/// macOS). With WP-4.3's stub the second pass changes nothing, so the plan is the one-pass plan.
#[tokio::test]
async fn the_second_pass_gets_the_routed_facts_and_keeps_the_plan() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let path = exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"]);
    let subject = load_subject(data.path(), &PlanTarget::Exe(path)).unwrap();
    let w = world(data.path()).unwrap();
    let one = make_plan(
        &w,
        &subject,
        config_for(data.path(), &subject, None, &[]).unwrap(),
        None,
    )
    .unwrap();
    let two = plan_resolved(
        &w,
        &subject,
        Asked::default(),
        None,
        LaunchOptions::default(),
        FallbackCursor::default(),
    )
    .unwrap();
    assert_eq!(two.plan, one.plan);
    assert_eq!(two.config, one.config);
    let f = &two.facts;
    assert_eq!(f.scan.as_ref(), Some(&subject.scan.profile));
    assert_eq!(
        f.lane.as_ref().map(|l| &l.runtime),
        Some(&two.plan.runtime.id)
    );
    assert_eq!(
        f.renderer.as_ref(),
        two.plan.chosen_choice().map(|c| &c.renderer)
    );
    assert_eq!(f.api, Some(GfxApi::D3d11));
    assert_eq!(f.macos, Some(w.host.macos));
    assert!(!f.export);
}

/// §8.2 step 5 on the product path: a renderer that failed its canary on this Mac is out of the
/// plan on that runtime, and the rejection says so. The report is the one onboarding stored.
#[tokio::test]
async fn a_failed_canary_disables_its_renderer_in_the_plan() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let path = exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"]);
    let target = PlanTarget::Exe(path);
    let subject = load_subject(data.path(), &target).unwrap();
    let c = config_for(data.path(), &subject, None, &[]).unwrap();
    let w = world(data.path()).unwrap();
    let before = make_plan(&w, &subject, c.clone(), None).unwrap();
    let chosen = before.plan.chosen_choice().unwrap().renderer.clone();
    let runtime = before.plan.runtime.clone();

    let id = wtm_runtime::template::template_id(&runtime);
    let dir = wtm_runtime::template::template_dir(data.path(), &id);
    std::fs::create_dir_all(&dir).unwrap();
    let report = ValidationReport {
        runtime: runtime.clone(),
        template: id,
        profile_rev: 1,
        ready: false,
        results: vec![wtm_model::CanaryResult {
            canary: "d3d11tri-x64".parse().unwrap(),
            app: "d3d11tri.exe".into(),
            renderer: Some(chosen.clone()),
            bitness: wtm_model::Bitness::X64,
            passed: false,
            elapsed: wtm_model::Millis(1000),
            signature: None,
        }],
    };
    wtm_prefix::template::write_report(&dir, &report).unwrap();

    let w = world(data.path()).unwrap();
    let after = make_plan(&w, &subject, c, None).unwrap();
    assert_eq!(after.plan.runtime, runtime);
    assert_ne!(after.plan.chosen_choice().unwrap().renderer, chosen);
    assert!(
        after
            .plan
            .rejected
            .iter()
            .any(|r| r.renderer == chosen && r.reason.key() == "validation_failed"),
        "{:?}",
        after.plan.rejected
    );
}

/// `runtime.drives = "open"` reaches the launch (contract-changes "WP-3.3" items 5 and 6): the
/// catalog's flag replaces only the `Global` value, the prefix is laid out `Open`, and the plan
/// launches by `Z:\<host path>`, which `prefix::ensure_for_launch` follows. The catalog's own
/// `scoped` changes nothing, the inputs' hash included.
#[tokio::test]
async fn the_catalogs_drive_flag_reaches_the_plan() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let path = exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"]);
    let w = world(data.path()).unwrap();
    let subject = load_subject(data.path(), &PlanTarget::Exe(path)).unwrap();
    let mut c = config_for(data.path(), &subject, None, &[]).unwrap();
    assert_eq!(c.config.drives.value, DrivePolicyPref::Scoped);
    let builtin = EffectiveConfig::builtin_defaults();
    assert_eq!(
        c.config.drives.value, builtin.drives.value,
        "the catalog says what the code says"
    );
    assert_eq!(c.config.drives.layer, builtin.drives.layer);
    let scoped = make_plan(&w, &subject, c.clone(), None).unwrap();
    assert!(matches!(
        scoped.inputs.prefix.as_ref().unwrap().meta.drives,
        DrivePolicy::Scoped { .. }
    ));
    assert_ne!(scoped.plan.program.exe.drive(), DriveLetter::Z);

    let mut recipe = c.clone();
    recipe.config.drives = Effective::new(
        DrivePolicyPref::Scoped,
        Layer::Recipe {
            id: "x".into(),
            rev: "1".into(),
        },
        Origin::new("recipes/x.toml", "runtime.drives"),
    );
    let pinned = recipe.config.drives.clone();
    crate::services::compat::catalog_drives(&mut recipe.config, DrivePolicyPref::Open);
    assert_eq!(recipe.config.drives, pinned, "a recipe's value stays");

    crate::services::compat::catalog_drives(&mut c.config, DrivePolicyPref::Open);
    assert_eq!(c.config.drives.value, DrivePolicyPref::Open);
    assert_eq!(c.config.drives.layer, Layer::Global);
    assert_eq!(c.config.drives.origin.file, "catalog/runtimes.toml");
    let open = make_plan(&w, &subject, c, None).unwrap();
    assert_eq!(
        open.inputs.prefix.as_ref().unwrap().meta.drives,
        DrivePolicy::Open
    );
    assert_eq!(open.plan.program.exe.drive(), DriveLetter::Z);
    assert!(
        open.plan
            .program
            .exe
            .as_str()
            .ends_with("\\bin\\d3d11tri.exe"),
        "{}",
        open.plan.program.exe.as_str()
    );
}

#[tokio::test]
async fn plan_refuses_what_it_cannot_plan() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let plan_of = |p: String| PlanRequest {
        target: PlanTarget::Exe(p),
        renderer: None,
    };
    let missing = apps.path().join("missing.exe");
    let e = plan(&s, plan_of(missing.to_str().unwrap().into()))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    let script = apps.path().join("x.exe");
    std::fs::write(&script, "#!/bin/sh\n").unwrap();
    let e = plan(&s, plan_of(script.to_str().unwrap().into()))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let e = plan(
        &s,
        PlanRequest {
            target: PlanTarget::Game(GameId::steam(588430)),
            renderer: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    // A console program has no graphics API and no chain.
    let v = plan(
        &s,
        plan_of(exe(apps.path(), "hello64.exe", X64, &["KERNEL32.dll"])),
    )
    .await
    .unwrap();
    assert!(v.chain.is_empty() && v.rejections.is_empty());
}

#[tokio::test]
async fn the_library_adds_lists_explains_scans_and_removes() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let path = exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"]);
    let g = game_add_local(
        &s,
        AddLocalGame {
            exe: path.clone(),
            title: Some("Triangle 11".into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(g.title, "Triangle 11");
    assert_eq!(g.state, GameState::Installed);
    assert_eq!(g.renderer.as_ref().unwrap().as_str(), "dxmt-0.80");
    assert_eq!(g.id.store(), "local");
    // Adding the same program again finds it.
    let again = game_add_local(
        &s,
        AddLocalGame {
            exe: path.clone(),
            title: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(again.id, g.id);
    assert_eq!(again.title, "Triangle 11");

    let page = games_list(&s, GameQuery::default()).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.games[0], g);
    let none = games_list(
        &s,
        GameQuery {
            search: Some("nothing".into()),
            ..GameQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(none.total, 0);

    let x = game_explain(&s, g.id.clone()).await.unwrap();
    assert_eq!(
        x.prefix.as_ref().unwrap().as_str(),
        "g-triangle-11-67e29fb3"
    );
    assert_eq!(
        x.runtime.as_ref().unwrap().as_str(),
        "runtime/sikarugir-11.0_1"
    );
    assert_eq!(x.chain[0].renderer.as_str(), "dxmt-0.80");
    assert_eq!(x.chain[0].layer, Layer::Global);
    let sync = x.values.iter().find(|v| v.key == "runtime.sync").unwrap();
    assert_eq!(sync.value, "msync");
    assert_eq!(sync.layer, Layer::Global);
    assert_eq!(
        x.rejections,
        [wtm_model::Rejection {
            renderer: RendererId::new("d3dmetal").unwrap(),
            reason: RejectReason::NotImported,
        }]
    );

    let d = game_get(&s, g.id.clone()).await.unwrap();
    assert_eq!(d.prefix, x.prefix);
    assert!(
        !d.files_deletable,
        "a picked program's files are the user's"
    );
    assert_eq!(d.chain[0].as_str(), "dxmt-0.80");
    assert_eq!(d.scan.as_ref().unwrap().api, Some(GfxApi::D3d11));
    assert_eq!(d.builds[0].arches, [CpuArch::X86_64]);

    let job = game_scan(&s, g.id.clone()).await.unwrap();
    match s.jobs.wait(job.job).await.unwrap().result {
        JobResult::Scan(v) => {
            assert_eq!(v.api, Some(GfxApi::D3d11));
            assert_eq!(v.bitness, Some(Bitness::X64));
            assert_eq!(v.drm, DrmKind::None);
        }
        other => panic!("{}", other.name()),
    }

    // The picked files are the user's: --delete-files is refused, a plain remove works.
    let e = game_remove(&s, g.id.clone(), true).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let job = game_remove(&s, g.id.clone(), false).await.unwrap();
    match s.jobs.wait(job.job).await.unwrap().result {
        JobResult::Removal(r) => assert_eq!(r.removed, 1),
        other => panic!("{}", other.name()),
    }
    assert!(Path::new(&path).is_file(), "the program stays");
    assert_eq!(games_list(&s, GameQuery::default()).await.unwrap().total, 0);
    let e = game_explain(&s, g.id.clone()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
}

/// A removed game takes its shims with it, on every runtime, and never another game's. Local
/// games with one title get slugs of their own (task 17), but a slug can still be shared: a Steam
/// title installed after a local game of the same name (or records an M3 build wrote). Such a
/// shim stays until the last of its games goes. Through the real `lsregister -u`: these bundles
/// were never registered, so it has nothing to do.
#[tokio::test]
async fn removing_a_game_removes_its_shims() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let mut ids = Vec::new();
    for name in ["one.exe", "two.exe"] {
        let exe = apps.path().join(name);
        std::fs::write(&exe, pe(0x8664, &["d3d11.dll"])).unwrap();
        let g = game_add_local(
            &s,
            AddLocalGame {
                exe: exe.to_str().unwrap().into(),
                title: Some("Triangle 11".into()),
            },
        )
        .await
        .unwrap();
        ids.push(g.id);
    }
    let shims = data.path().join("shims");
    let bundle = |name: &str| {
        let b = shims.join(name);
        std::fs::create_dir_all(b.join("Contents")).unwrap();
        b
    };
    let old = bundle("triangle-11-67e29fb3.app");
    let new = bundle("triangle-11-5a5a5a5a.app");
    let second = bundle("triangle-11-2-67e29fb3.app");
    let other = bundle("triangle-67e29fb3.app");
    // A Steam title of the same name, installed after the first local game: it shares that
    // game's slug (`triangle-11`).
    steam_install(
        data.path(),
        4000,
        "Triangle 11",
        "Triangle 11",
        &[("Triangle11.exe", pe(X64, &["d3d11.dll"]))],
    );
    let remove = |id: GameId| {
        let s = &s;
        async move {
            let job = game_remove(s, id, false).await.unwrap();
            match s.jobs.wait(job.job).await.unwrap().result {
                JobResult::Removal(r) => assert_eq!(r.removed, 1),
                other => panic!("{}", other.name()),
            }
        }
    };

    remove(ids[1].clone()).await;
    assert!(!second.exists(), "the second game's own slug");
    assert!(old.exists() && new.exists(), "the first game's");
    remove(ids[0].clone()).await;
    assert!(
        old.exists() && new.exists(),
        "the Steam title of the same name still uses them"
    );
    assert!(other.exists(), "another game's shim");
}

/// Adds a local game on a synthetic exe of its own and returns its id.
async fn add_titled(s: &Services, apps: &Path, file: &str, title: &str) -> GameId {
    let exe = apps.join(file);
    std::fs::write(&exe, pe(X64, &["d3d11.dll"])).unwrap();
    game_add_local(
        s,
        AddLocalGame {
            exe: exe.to_str().unwrap().into(),
            title: Some(title.into()),
        },
    )
    .await
    .unwrap()
    .id
}

async fn remove_game(s: &Services, id: GameId) {
    let job = game_remove(s, id, false).await.unwrap();
    assert!(matches!(
        s.jobs.wait(job.job).await.unwrap().result,
        JobResult::Removal(RemovalResult { removed: 1, .. })
    ));
}

fn fake_bundle(data: &Path, name: &str) -> std::path::PathBuf {
    let b = data.join("shims").join(name);
    std::fs::create_dir_all(b.join("Contents")).unwrap();
    b
}

/// `steam-client` is the Steam client's slug, in the same `shims/` root. A game with that slug
/// never runs under it (`sessions::shim_slug`, as `launch_subject` names its shim), so its removal
/// takes its own shim and leaves the client's. Two such games have a shim each.
#[tokio::test]
async fn a_game_titled_like_the_client_leaves_the_clients_shim() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let id = add_titled(&s, apps.path(), "a.exe", "Steam Client").await;
    let second = add_titled(&s, apps.path(), "b.exe", "Steam Client").await;
    let client = fake_bundle(data.path(), "steam-client-abcdef12.app");
    let shim_of = |g: &GameId| format!("game-{}-abcdef12.app", wtm_model::slug(g.as_ref()));
    let own = fake_bundle(data.path(), &shim_of(&id));
    let others = fake_bundle(data.path(), &shim_of(&second));

    remove_game(&s, id).await;
    assert!(!own.exists(), "its own shim went");
    assert!(client.exists(), "the Steam client's shim stays");
    assert!(others.exists(), "the other game's shim is not this one's");
}

/// An installed Steam title has the same `<slug>-<rt8>.app` as a local game of that title, and
/// comes from its app manifest with no index record, so it keeps the shim as a local game does.
#[tokio::test]
async fn a_steam_title_keeps_the_shim_it_shares() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    steam_install(
        data.path(),
        4242,
        "Foo",
        "Foo",
        &[("Foo.exe", pe(X64, &["d3d11.dll"]))],
    );
    let foo = add_titled(&s, apps.path(), "foo.exe", "Foo").await;
    let bar = add_titled(&s, apps.path(), "bar.exe", "Bar").await;
    let shared = fake_bundle(data.path(), "foo-abcdef12.app");
    let own = fake_bundle(data.path(), "bar-abcdef12.app");

    remove_game(&s, foo).await;
    assert!(shared.exists(), "steam:4242 still uses it");
    let listed = games_list(&s, GameQuery::default()).await.unwrap();
    assert!(
        listed.games.iter().any(|g| g.id == GameId::steam(4242)),
        "{listed:?}"
    );
    remove_game(&s, bar).await;
    assert!(!own.exists(), "no Steam title shares this one");
}

/// A Steam title with an index record runs under the record's slug, not the manifest name's.
#[tokio::test]
async fn a_steam_title_shares_the_shim_of_its_recorded_title() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let root = steam_install(
        data.path(),
        4242,
        "Foo Manifest",
        "Foo",
        &[("Foo.exe", pe(X64, &["d3d11.dll"]))],
    );
    let exe = wtm_model::UnixPath::new(root.join("Foo.exe")).unwrap();
    record_steam_entry(data.path(), 4242, "Foo", &exe).unwrap();
    let foo = add_titled(&s, apps.path(), "foo.exe", "Foo").await;
    let manifest = add_titled(&s, apps.path(), "m.exe", "Foo Manifest").await;
    let recorded = fake_bundle(data.path(), "foo-abcdef12.app");
    let named = fake_bundle(data.path(), "foo-manifest-abcdef12.app");

    remove_game(&s, foo).await;
    assert!(recorded.exists(), "steam:4242's slug is the record's");
    remove_game(&s, manifest).await;
    assert!(!named.exists(), "the manifest's name is not its slug");
}

#[tokio::test]
async fn adding_refuses_non_programs() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let txt = apps.path().join("readme.txt");
    std::fs::write(&txt, "hi").unwrap();
    let e = game_add_local(
        &s,
        AddLocalGame {
            exe: txt.to_str().unwrap().into(),
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let arm = exe(apps.path(), "arm.exe", 0xaa64, &[]);
    let e = game_add_local(
        &s,
        AddLocalGame {
            exe: arm,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert!(
        games_list(&s, GameQuery::default())
            .await
            .unwrap()
            .games
            .is_empty()
    );
}

#[tokio::test]
async fn the_composer_gets_the_same_plan_with_its_shim() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    // A launch plans with what is on disk: DXMT's store root.
    put_artifact(data.path(), "renderer/dxmt-0.80");
    let path = exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"]);
    let target = PlanTarget::Exe(path);
    let p = launch_plan(
        &s,
        target.clone(),
        None,
        vec!["--frames".into(), "300".into()],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        p.launch_model,
        wtm_model::LaunchModel::Plain,
        "no shim given"
    );
    assert_eq!(p.program.args, ["--frames", "300"]);
    assert_eq!(p.program.exe.as_str(), "D:\\d3d11tri.exe");
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    let shim = shim_for(data.path(), "d3d11tri", &p.runtime).unwrap();
    let plain_hash = p.provenance.inputs_hash;
    let p = launch_plan(
        &s,
        target.clone(),
        None,
        vec![],
        Some(shim.clone()),
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        p.launch_model,
        wtm_model::LaunchModel::DirectShim {
            bundle: shim.bundle.clone()
        }
    );
    // `run --diagnostics` reaches the plan through `LaunchOptions` (contract-changes WP-1.3b
    // item 4): same renderer, verbose logging, a different inputs hash.
    let d = launch_plan(
        &s,
        target,
        None,
        vec!["--frames".into(), "300".into()],
        None,
        LaunchOptions {
            diagnostics: true,
            loaddll: false,
            bench_hud_log: false,
            frame_stats: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(d.env.get("WINEDEBUG"), Some("err+all,fixme-all,+coreaudio"));
    assert_eq!(d.env.get("MTL_HUD_LOG_ENABLED"), Some("1"));
    assert_eq!(d.chain, p.chain);
    assert_ne!(d.provenance.inputs_hash, plain_hash);
    assert!(
        shim.bundle
            .as_str()
            .ends_with("/shims/d3d11tri-67e29fb3.app")
    );
    assert_eq!(shim.bundle_id, "io.github.dsgallups.jmac.lib.d3d11tri");
}

/// Task 17 counts the installed Steam titles too (as `remove_shims` does): a local game added
/// with the name of an installed Steam title gets a slug of its own, so they never share a prefix
/// or a shim.
#[tokio::test]
async fn a_local_game_does_not_take_an_installed_steam_titles_slug() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    steam_install(
        data.path(),
        4000,
        "Same Title",
        "Same Title",
        &[("SameTitle.exe", pe(X64, &["d3d11.dll"]))],
    );
    let path = exe(apps.path(), "game.exe", X64, &["d3d11.dll"]);
    let g = game_add_local(
        &s,
        AddLocalGame {
            exe: path,
            title: Some("Same Title".into()),
        },
    )
    .await
    .unwrap();
    let x = game_explain(&s, g.id.clone()).await.unwrap();
    assert_eq!(
        x.prefix.map(|p| p.to_string()).as_deref(),
        Some("g-same-title-2-67e29fb3")
    );
}

/// §10.6 re-validation: a failed probe is not final. A launch skips the renderer while the
/// verdict holds, but `canary --game` probes it again (named, or at the head of the chain), its
/// plan in the throwaway clone runs on it under the probe's own id (never the game's), and a
/// passing verdict replaces the failed one.
#[tokio::test]
async fn a_failed_probe_can_be_validated_again() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    for id in [
        "renderer/dxmt-0.80",
        "renderer/dxvk-macos-1.10.3-repack-builtin",
        "renderer/moltenvk-1.4.2",
    ] {
        put_artifact(data.path(), id);
    }
    let path = exe(apps.path(), "game.exe", X64, &["d3d11.dll"]);
    let g = game_add_local(
        &s,
        AddLocalGame {
            exe: path,
            title: Some("Probed".into()),
        },
    )
    .await
    .unwrap();
    let target = PlanTarget::Game(g.id.clone());
    let attempt = || {
        launch_attempt(
            &s,
            target.clone(),
            None,
            Vec::new(),
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
        )
    };
    let a = attempt().await.unwrap();
    let case = a.probe.clone().expect("DXMT owes a probe");
    assert_eq!(case.key.renderer.as_str(), "dxmt-0.80");
    let dxmt = RendererId::new("dxmt-0.80").unwrap();
    let verdict = |passed: bool| {
        wtm_plan::probe::probe_record(
            &case,
            &if passed {
                wtm_model::Outcome::CleanExit { code: 0 }
            } else {
                wtm_model::Outcome::Hung
            },
            &if passed { ["PASS d3d11"] } else { ["timeout"] },
            wtm_model::Millis(30_000),
            1,
        )
    };
    crate::services::learned::record_probe(data.path(), verdict(false)).unwrap();
    let b = attempt().await.unwrap();
    assert_eq!(b.plan.chain[0].renderer.as_str(), "dxvk-macos-1.10.3");

    // `canary --game --renderer dxmt-0.80`, and `canary --game` alone: DXMT again.
    assert_eq!(
        probe_case_for(&s, target.clone(), Some(dxmt.clone()))
            .await
            .unwrap(),
        case
    );
    assert_eq!(
        probe_case_for(&s, target.clone(), None).await.unwrap(),
        case
    );
    // Its plan in a throwaway clone runs on DXMT, as the probe.
    let game_prefix = {
        let (d, t) = (data.path().to_path_buf(), target.clone());
        blocking(move || {
            let w = world(&d)?.on_disk();
            let sub = load_subject(&d, &t)?;
            let p = plan_resolved(
                &w,
                &sub,
                Asked::default(),
                Some(None),
                LaunchOptions::default(),
                FallbackCursor::default(),
            )?;
            Ok(p.inputs.prefix.unwrap())
        })
        .await
        .unwrap()
    };
    let mut clone = game_prefix.clone();
    clone.meta.id = PrefixId::scratch("probe", "67e29fb3").unwrap();
    clone.dir = UnixPath::new(data.path().join("prefixes/probe")).unwrap();
    clone.pfx = UnixPath::new(data.path().join("prefixes/probe/pfx")).unwrap();
    let pp = probe_plan(
        &s,
        target.clone(),
        case.clone(),
        clone,
        UnixPath::new(apps.path()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(pp.chain[0].renderer, dxmt);
    assert_eq!(
        pp.game.as_ref().map(GameId::as_str),
        Some("probe:d3d11tri-dxmt-0.80")
    );
    // A pass replaces the failure: DXMT leads the launch again, validated.
    crate::services::learned::record_probe(data.path(), verdict(true)).unwrap();
    let c = attempt().await.unwrap();
    assert_eq!(c.plan.chain[0].renderer, dxmt);
    assert!(c.probe.is_none(), "validated");
}

// --- Steam titles (WP-3.9) -----------------------------------------------------------------------

/// Installs a Steam title as the install job leaves it (§12.2 steps 6–7): the files under
/// `steam/library/SteamLibrary/steamapps/common/<installdir>` and the acf beside them. `files` are relative
/// paths and their bytes. Returns the install folder.
fn steam_install(
    data: &Path,
    appid: u32,
    name: &str,
    installdir: &str,
    files: &[(&str, Vec<u8>)],
) -> std::path::PathBuf {
    let steamapps = wtm_model::default_steamapps(data);
    let root = steamapps.join("common").join(installdir);
    for (rel, bytes) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    wtm_steam::acf::AppManifest {
        appid,
        name: name.into(),
        state_flags: 4,
        installdir: installdir.into(),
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
    root
}

fn value<'a>(x: &'a EffectiveConfigView, key: &str) -> Option<&'a ExplainedValue> {
    x.values.iter().find(|v| v.key == key)
}

/// Fallout Shelter (Unity, Steamworks: `steam_api64.dll` under its plugins) and Red Eclipse 2
/// (DRM-free, the game a few levels down).
fn two_titles(data: &Path) {
    steam_install(
        data,
        588430,
        "Fallout Shelter",
        "Fallout Shelter",
        &[
            ("FalloutShelter.exe", pe(X64, &["d3d11.dll"])),
            ("UnityCrashHandler64.exe", pe(X64, &[])),
            (
                "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                b"MZ".to_vec(),
            ),
        ],
    );
    steam_install(
        data,
        967460,
        "Red Eclipse 2",
        "Red Eclipse 2",
        &[
            ("bin/amd64/redeclipse.exe", pe(X64, &["opengl32.dll"])),
            ("unins000.exe", pe(X86, &[])),
        ],
    );
}

/// Fallout Shelter's real shape (P1): the exe is a Unity stub that names no API, and the planner
/// still gets D3D11, for `game explain` and for the plan a launch runs. Nothing is cached: both
/// read the exe through `load_subject`.
#[tokio::test]
async fn a_unity_stub_plans_d3d11_for_explain_and_for_the_launch() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    steam_install(
        data.path(),
        588430,
        "Fallout Shelter",
        "Fallout Shelter",
        &[
            (
                "FalloutShelter.exe",
                pe(X64, &["UnityPlayer.dll", "KERNEL32.dll"]),
            ),
            (
                "UnityPlayer.dll",
                pe(X64, &["d3d11.dll", "dxgi.dll", "OPENGL32.dll"]),
            ),
            (
                "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                b"MZ".to_vec(),
            ),
        ],
    );
    put_artifact(data.path(), "renderer/dxmt-0.80");

    let x = game_explain(&s, GameId::steam(588430)).await.unwrap();
    assert_eq!(
        x.prefix.as_ref().unwrap().as_str(),
        "steam-local-67e29fb3",
        "{:?}",
        x.values
    );
    assert_eq!(x.chain[0].renderer.as_str(), "dxmt-0.80");
    // The API is a default, not a scan result, and `game explain` says so.
    let api = value(&x, "graphics.api").unwrap();
    assert_eq!(api.value, "d3d11");
    assert_eq!(
        (api.origin.file.as_str(), api.origin.key.as_str()),
        ("scan", "unity-stub-default"),
        "{api:?}"
    );
    // The launch's world holds only what is on disk, so this is the plan `run` starts.
    let p = launch_plan(
        &s,
        PlanTarget::Game(GameId::steam(588430)),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(p.chain[0].renderer.as_str(), "dxmt-0.80");
    assert!(
        !p.program.args.iter().any(|a| a == "-force-d3d11"),
        "the switch is the D3D12 chain's step: {:?}",
        p.program.args
    );
}

/// Alien Swarm's real shape (steam:630, 2026-11-08): a 32-bit stub that imports `KERNEL32` and
/// `USER32` only, with Source's renderers in `bin/` (`shaderapidx9.dll`: D3D9;
/// `shaderapidx10.dll`: D3D10 and D3D9). `game explain` takes D3D9 from `bin/shaderapidx9.dll`
/// and names it, and the D3D9 row's wined3d-GL draws Metal-paced (M3 exit criterion 4).
#[tokio::test]
async fn a_stub_plans_the_api_of_the_renderer_in_its_bin_folder() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let dll = interim::test_pe::importing;
    steam_install(
        data.path(),
        630,
        "Alien Swarm",
        "Alien Swarm",
        &[
            ("swarm.exe", dll(X86, &["KERNEL32.dll", "USER32.dll"])),
            (
                "bin/engine.dll",
                dll(X86, &["KERNEL32.dll", "tier0.dll", "steam_api.dll"]),
            ),
            (
                "bin/shaderapidx10.dll",
                dll(X86, &["d3d10.dll", "d3d9.dll", "dxgi.dll"]),
            ),
            (
                "bin/shaderapidx9.dll",
                dll(X86, &["KERNEL32.dll", "d3d9.dll"]),
            ),
            ("bin/steam_api.dll", b"MZ".to_vec()),
        ],
    );
    let x = game_explain(&s, GameId::steam(630)).await.unwrap();
    let api = value(&x, "graphics.api").unwrap();
    assert_eq!(api.value, "d3d9", "{:?}", x.values);
    assert_eq!(
        (api.origin.file.as_str(), api.origin.key.as_str()),
        ("scan", "sibling-dlls:bin/shaderapidx9.dll"),
    );
    assert_eq!(x.chain[0].renderer.as_str(), "wined3d-gl", "{:?}", x.chain);
    assert_eq!(
        value(&x, "graphics.frame_cap").unwrap().value,
        "metal-paced:winemetalgl-3.9.0"
    );
}

/// A D3DMetal 4.0 import in `data`, as `d3dmetal import` leaves its receipt and tree.
fn import_d3dmetal(data: &Path) {
    use wtm_model::{ArtifactKind, Digest, Provenance, SourceStatus, Verification};
    let root = data.join("artifacts/imported/d3dmetal/d3dmetal-4.0");
    std::fs::create_dir_all(&root).unwrap();
    let receipt = wtm_render::d3dmetal::ImportReceipt {
        schema: 1,
        id: "imported/d3dmetal-4.0".parse().unwrap(),
        kind: ArtifactKind::Imported,
        version: "4.0".into(),
        renderer: RendererId::new("d3dmetal-4.0").unwrap(),
        dmg_name: "Evaluation_environment_for_Windows_games_4.0.dmg".into(),
        dmg_sha256: "c".repeat(64).parse::<Digest>().unwrap(),
        imported_at: 1,
        framework_version: None,
        pe_dlls: Vec::new(),
        unix_links: Vec::new(),
        notices: Vec::new(),
        provenance: Provenance {
            urls: Vec::new(),
            verification: Verification::CodesignAnchorApple,
            first_seen: None,
            licence: "Apple".into(),
            source: SourceStatus::UserImported {},
            redistributable: false,
        },
    };
    std::fs::write(
        root.join(wtm_render::tree::RECEIPT_FILE),
        toml::to_string(&receipt).unwrap(),
    )
    .unwrap();
    std::fs::write(root.join(wtm_render::tree::TREE_FILE), "").unwrap();
}

/// The Ghostrunner Demo (steam:1249200) as the M4 sitting found it on 2026-11-22: PICS's
/// entries are both the bootstrap `Ghostrunner.exe` (option 1 `-UsePathForDemo`, "with DirectX
/// 11"; option 2 `-dx12 -UsePathForDemo`), which names no API; the game is the shipping exe,
/// which names d3d11, d3d12, d3d9, OPENGL32, dxgi and steam_api64, carries `++UE4+Release-4.24`
/// and a `.bind` section. `pics_args` are the default entry's arguments.
fn ghostrunner(data: &Path, pics_args: &str) {
    use wtm_steam::installs::InstallRecord;
    use wtm_steam::pics::{LaunchSummary, PicsSummary};
    let dir = "Ghostrunner Demo";
    steam_install(
        data,
        1249200,
        "Ghostrunner Demo",
        dir,
        &[
            (
                "Ghostrunner.exe",
                interim::test_pe::importing(X64, &["KERNEL32.dll", "USER32.dll", "SHELL32.dll"]),
            ),
            (
                GHOSTRUNNER_SHIPPING,
                interim::test_pe::unreal_shipping(
                    X64,
                    &["KERNEL32.dll", "steam_api64.dll"],
                    &[
                        "d3d11.dll",
                        "d3d12.dll",
                        "d3d9.dll",
                        "OPENGL32.dll",
                        "dxgi.dll",
                    ],
                    "++UE4+Release-4.24",
                    true,
                ),
            ),
            (
                "Engine/Binaries/ThirdParty/Steamworks/Steamv147/Win64/steam_api64.dll",
                b"MZ".to_vec(),
            ),
        ],
    );
    let mut r = InstallRecord::new(
        1249200,
        wtm_model::DownloaderKind::Steamroom,
        "english",
        None,
        dir,
        0,
    );
    r.entry = Some("Ghostrunner.exe".into());
    r.write(data).unwrap();
    let entry = |i: u32, args: &str| LaunchSummary {
        index: Some(i),
        executable: "Ghostrunner.exe".into(),
        arguments: Some(args.into()),
        workingdir: None,
        kind: Some(if i == 0 { "default" } else { "option1" }.into()),
        description: None,
        osarch: None,
    };
    PicsSummary {
        schema: PicsSummary::SCHEMA,
        appid: 1249200,
        name: Some("Ghostrunner Demo".into()),
        oslist: vec![wtm_model::Platform::Windows],
        installdir: Some(dir.into()),
        buildids: std::collections::BTreeMap::new(),
        cloud: false,
        auto_cloud: false,
        windows_exe: Some("Ghostrunner.exe".into()),
        change_number: None,
        fetched_at: 0,
        launch: vec![entry(0, pics_args)],
        depots: Vec::new(),
    }
    .write(data)
    .unwrap();
}

const GHOSTRUNNER_SHIPPING: &str = "Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe";

/// The fix of 2026-11-22 (WP-4.1): an Unreal bootstrap takes its APIs from the shipping exe,
/// with that exe as their origin, and its engine and DRM from it. Before, `game explain` showed
/// no `graphics.api` and no chain, `game list` no renderer, and Play started on Wine's built-in
/// Direct3D. PICS's option 1 (no API argument) plans D3D11 natively on DXMT: the D3D11 row
/// needs no switch.
#[tokio::test]
async fn an_unreal_bootstrap_explains_the_shipping_exes_api_and_engine() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    ghostrunner(data.path(), "-UsePathForDemo");
    put_artifact(data.path(), "renderer/dxmt-0.80");
    let id = GameId::steam(1249200);

    let x = game_explain(&s, id.clone()).await.unwrap();
    let api = value(&x, "graphics.api").unwrap();
    assert_eq!(api.value, "d3d11", "{:?}", x.values);
    assert_eq!(
        (api.origin.file.as_str(), api.origin.key.as_str()),
        (
            "scan",
            format!("engine-exe:{GHOSTRUNNER_SHIPPING}").as_str()
        ),
    );
    let switch = value(&x, "graphics.api_switch").unwrap();
    assert_eq!(switch.value, "-dx11");
    assert_eq!(
        switch.layer.key(),
        "engine:unreal4",
        "the engine profile applies"
    );
    assert_eq!(x.chain[0].renderer.as_str(), "dxmt-0.80", "{:?}", x.chain);
    // SteamStub from the shipping exe's `.bind`: the title needs the client.
    assert_eq!(
        value(&x, "runtime.needs_steam_client").unwrap().value,
        "true"
    );
    assert_eq!(x.prefix.as_ref().unwrap().as_str(), "steam-local-67e29fb3");

    let scan = game_get(&s, id.clone()).await.unwrap().scan.unwrap();
    assert_eq!(scan.engine.as_deref(), Some("unreal4"));
    assert_eq!(scan.drm, DrmKind::SteamStub);
    assert_eq!(scan.api, Some(GfxApi::D3d11));
    let page = games_list(&s, GameQuery::default()).await.unwrap();
    let tile = page.games.iter().find(|g| g.id == id).unwrap();
    assert_eq!(
        tile.renderer.as_ref().map(|r| r.as_str()),
        Some("dxmt-0.80"),
        "game list shows the renderer"
    );

    let p = launch_plan(
        &s,
        PlanTarget::Game(id),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(p.program.args, ["-UsePathForDemo"]);
    assert_eq!(p.chain[0].renderer.as_str(), "dxmt-0.80");
    assert!(p.chain[0].api_switch.is_empty(), "{:?}", p.chain);
}

/// The `unreal4` profile's D3D12 chain applies to such a title once D3DMetal is imported: the
/// D3D12 row goes D3DMetal, then DXMT through the engine's `-dx11` switch, then Wine vkd3d
/// (`recipes/engines/unreal4.toml`), each step `layer=engine:unreal4`.
#[tokio::test]
async fn an_unreal_bootstrap_plans_the_unreal4_profiles_d3d12_chain() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    ghostrunner(data.path(), "-UsePathForDemo");
    put_artifact(data.path(), "renderer/dxmt-0.80");
    import_d3dmetal(data.path());
    let id = GameId::steam(1249200);
    let x = game_explain(&s, id.clone()).await.unwrap();
    assert_eq!(value(&x, "graphics.api").unwrap().value, "d3d12");
    let steps: Vec<(String, String)> = x
        .chain
        .iter()
        .map(|c| (c.renderer.to_string(), c.layer.key()))
        .collect();
    let engine = |r: &str| (r.to_owned(), "engine:unreal4".to_owned());
    assert_eq!(
        steps[..3],
        [
            engine("d3dmetal"),
            engine("dxmt-0.80"),
            engine("vkd3d-wine")
        ],
        "{steps:?}"
    );
    let p = launch_plan(
        &s,
        PlanTarget::Game(id),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert!(p.chain[0].renderer.as_str().starts_with("d3dmetal"));
    assert!(p.chain[0].api_switch.is_empty());
    assert_eq!(p.chain[1].renderer.as_str(), "dxmt-0.80");
    assert_eq!(p.chain[1].api_switch, ["-dx11"], "{:?}", p.chain);
}

/// Titles with no Unreal layout plan as before (Fallout Shelter, a Unity stub; Red Eclipse 2,
/// whose exe names OpenGL): no API comes from an engine exe and no Unreal profile applies. The
/// own-API and no-project cases are `interim`'s `only_an_unreal_layout_makes_a_bootstrap`, a
/// bootstrap named unlike its project
/// `a_bootstrap_named_unlike_its_project_takes_the_one_project_beside_it`.
#[tokio::test]
async fn a_title_without_an_unreal_layout_is_unchanged() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    two_titles(data.path());
    put_artifact(data.path(), "renderer/dxmt-0.80");
    for (id, api) in [(588430, "d3d11"), (967460, "opengl")] {
        let id = GameId::steam(id);
        let x = game_explain(&s, id.clone()).await.unwrap();
        let v = value(&x, "graphics.api").unwrap();
        assert_eq!(v.value, api, "{id}");
        assert_eq!(v.origin.file, "scan");
        assert!(!v.origin.key.starts_with("engine-exe"), "{id}: {v:?}");
        assert!(
            x.values
                .iter()
                .all(|v| !v.layer.key().starts_with("engine:unreal")),
            "{id}"
        );
        let scan = game_get(&s, id.clone()).await.unwrap().scan.unwrap();
        assert!(
            !scan
                .engine
                .as_deref()
                .is_some_and(|e| e.starts_with("unreal")),
            "{id}: {scan:?}"
        );
    }
}

/// A recipe reaches the plan (contract-changes "WP-3.4" item 3): a local copy matched by its exe
/// and an installed Steam title matched by its app id both show `layer=recipe:…`, and the
/// command line still sits above it.
#[tokio::test]
async fn recipes_reach_the_plan_and_the_command_line_stays_above_them() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    two_titles(data.path());
    put_artifact(data.path(), "renderer/dxmt-0.80");

    let x = game_explain(&s, GameId::steam(588430)).await.unwrap();
    let launch = value(&x, "steam.launch").unwrap();
    assert!(
        matches!(&launch.layer, Layer::Recipe { id, .. } if id == "fallout-shelter"),
        "{launch:?}"
    );

    let local = exe(apps.path(), "FalloutShelter.exe", X64, &["d3d9.dll"]);
    let g = game_add_local(
        &s,
        AddLocalGame {
            exe: local.clone(),
            title: None,
        },
    )
    .await
    .unwrap();
    let x = game_explain(&s, g.id.clone()).await.unwrap();
    assert!(
        matches!(&value(&x, "steam.launch").unwrap().layer, Layer::Recipe { id, .. } if id == "fallout-shelter"),
        "matched by the entry exe: {:?}",
        x.values
    );

    // `--renderer` and `-- <args>` are the user layer; a forbidden argument never gets through.
    let p = plan(
        &s,
        PlanRequest {
            target: PlanTarget::Game(g.id.clone()),
            renderer: Some(RendererId::new("wined3d-vk").unwrap()),
        },
    )
    .await
    .unwrap();
    assert_eq!(head(&p), "wined3d-vk");
    assert_eq!(p.chain[0].layer, Layer::User);
    let e = launch_plan(
        &s,
        PlanTarget::Game(g.id.clone()),
        None,
        vec!["-cef-enable-debugging".into()],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput, "{e:?}");
}

/// The user's GPTK import reaches the planner (WP-1.3a item 5, §10.2): before it a D3D12 title
/// plans without D3DMetal, after it D3DMetal heads the chain, on the import's own root.
#[tokio::test]
async fn a_d3dmetal_import_heads_the_d3d12_chain() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let target = PlanTarget::Exe(exe(
        apps.path(),
        "d3d12tri.exe",
        X64,
        &["d3d12.dll", "dxgi.dll"],
    ));
    let request = || PlanRequest {
        target: target.clone(),
        renderer: None,
    };
    let before = plan(&s, request()).await.unwrap();
    assert_ne!(head(&before), "d3dmetal");

    import_d3dmetal(data.path());
    let after = plan(&s, request()).await.unwrap();
    assert!(head(&after).starts_with("d3dmetal"), "{:?}", after.chain);
}

/// §9.6: the provisioned Steam prefix keeps its id and its bound runtime after a lane re-pin, so a
/// Steamworks title plans into it and not into a second prefix (a second Valve login).
#[tokio::test]
async fn a_steam_title_plans_into_the_provisioned_prefix_on_its_bound_runtime() {
    use wtm_testkit::fixtures;
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    // D3D9: a renderer of the upstream lane the prefix below is bound to.
    steam_install(
        data.path(),
        588430,
        "Fallout Shelter",
        "Fallout Shelter",
        &[
            ("FalloutShelter.exe", pe(X64, &["d3d9.dll"])),
            (
                "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                b"MZ".to_vec(),
            ),
        ],
    );
    let catalog = interim::catalog().unwrap().catalog();
    let gcenx: wtm_model::ArtifactId = "runtime/gcenx-wine-devel-11.21".parse().unwrap();
    let bound = catalog.artifact_ref(&gcenx).unwrap();
    let id = PrefixId::steam_local(&bound.sha8()).unwrap();
    let dir = wtm_prefix::layout::prefix_dir(data.path(), &id);
    std::fs::create_dir_all(dir.join(wtm_prefix::layout::PFX)).unwrap();
    let rt = fixtures::sikarugir(data.path());
    let mut meta = fixtures::prefix_meta(
        id.clone(),
        PrefixRole::SteamClient { account: None },
        &rt,
        SyncMode::Server,
    );
    meta.runtime = bound.clone();
    wtm_prefix::layout::write_meta_at(&dir, &meta).unwrap();

    let x = game_explain(&s, GameId::steam(588430)).await.unwrap();
    assert_eq!(x.prefix.as_ref(), Some(&id), "{:?}", x.values);
    assert_eq!(x.runtime.as_ref(), Some(&gcenx));
}

#[tokio::test]
async fn steam_titles_explain_their_prefix_by_drm() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    two_titles(data.path());
    put_artifact(data.path(), "renderer/dxmt-0.80");

    // Steamworks: the Steam prefix on its runtime (§10.3 rule 1), by its library letter.
    let x = game_explain(&s, GameId::steam(588430)).await.unwrap();
    assert_eq!(
        x.prefix.as_ref().unwrap().as_str(),
        "steam-local-67e29fb3",
        "{:?}",
        x.values
    );
    assert_eq!(x.chain[0].renderer.as_str(), "dxmt-0.80");
    let needs = value(&x, "runtime.needs_steam_client").unwrap();
    assert_eq!(needs.value, "true");
    assert!(
        matches!(&needs.layer, Layer::Recipe { id, .. } if id == "fallout-shelter"),
        "{needs:?}"
    );
    assert_eq!(needs.origin.key, "runtime.needs_steam_client");
    assert_eq!(value(&x, "steam.cloud").unwrap().value, "via-api");
    let p = launch_plan(
        &s,
        PlanTarget::Game(GameId::steam(588430)),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        p.program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"
    );
    assert!(
        p.steam
            .as_ref()
            .is_some_and(|n| n.gate && n.appid == 588430)
    );
    assert!(p.prefix_ops.is_empty(), "the shared prefix gets no drive");

    // DRM-free: its own Scoped prefix, d: → the install folder; the guessed entry skips the
    // uninstaller.
    let x = game_explain(&s, GameId::steam(967460)).await.unwrap();
    assert_eq!(
        x.prefix.as_ref().unwrap().as_str(),
        "g-red-eclipse-2-67e29fb3"
    );
    assert_eq!(
        value(&x, "runtime.needs_steam_client").unwrap().value,
        "false"
    );
    assert_eq!(value(&x, "steam.cloud").unwrap().value, "not-synced");
    let p = launch_plan(
        &s,
        PlanTarget::Game(GameId::steam(967460)),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(p.program.exe.as_str(), "D:\\bin\\amd64\\redeclipse.exe");
    assert_eq!(p.steam, None);
    let root = launch_drive_root(&s, &PlanTarget::Game(GameId::steam(967460)))
        .await
        .unwrap();
    assert!(
        root.as_str()
            .ends_with("/steam/library/SteamLibrary/steamapps/common/Red Eclipse 2"),
        "d: maps the install folder, not the exe's directory: {root}"
    );
    // The Steam prefix never gets a d: per launch.
    let e = launch_drive_root(&s, &PlanTarget::Game(GameId::steam(588430)))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);

    // The library lists both, with the client badge on the Steamworks one.
    let page = games_list(&s, GameQuery::default()).await.unwrap();
    let ids: Vec<(&str, bool)> = page
        .games
        .iter()
        .map(|g| (g.id.as_str(), g.needs_steam_client))
        .collect();
    assert_eq!(ids, [("steam:588430", true), ("steam:967460", false)]);
    let d = game_get(&s, GameId::steam(588430)).await.unwrap();
    assert_eq!(d.cloud, Some(CloudPolicy::ViaApi));
    assert_eq!(d.steam_launch, Some(SteamLaunch::Direct));
    let d = game_get(&s, GameId::steam(967460)).await.unwrap();
    assert_eq!(d.cloud, Some(CloudPolicy::NotSynced));
    assert_eq!(d.steam_launch, None);
    let e = game_remove(&s, GameId::steam(967460), false)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput, "steam uninstall owns it");
    // Not installed: not found, with the install hint.
    let e = game_explain(&s, GameId::steam(630)).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    assert!(e.message.contains("Steam page"), "{}", e.message);
    assert!(
        e.detail
            .as_deref()
            .is_some_and(|d| d.contains("steam install 630")),
        "{e:?}"
    );
}

#[tokio::test]
async fn a_recorded_steam_entry_replaces_the_guess() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let root = steam_install(
        data.path(),
        356670,
        "Spooky's Jump Scare Mansion",
        "Spooky's Jump Scare Mansion",
        &[
            ("Spooky's Jump Scare Mansion.exe", pe(X86, &["d3d9.dll"])),
            ("tools/Launcher.exe", pe(X64, &[])),
            ("steam_api.dll", b"MZ".to_vec()),
        ],
    );
    let guessed = launch_plan(
        &s,
        PlanTarget::Game(GameId::steam(356670)),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        guessed.program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Spooky's Jump Scare Mansion\\Spooky's Jump Scare Mansion.exe"
    );
    let entry = UnixPath::new(root.join("tools/Launcher.exe")).unwrap();
    record_steam_entry(data.path(), 356670, "Spooky's", &entry).unwrap();
    let p = launch_plan(
        &s,
        PlanTarget::Game(GameId::steam(356670)),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        p.program.exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Spooky's Jump Scare Mansion\\tools\\Launcher.exe"
    );
    let g = game_get(&s, GameId::steam(356670)).await.unwrap();
    assert_eq!(g.summary.title, "Spooky's");
    assert!(g.summary.needs_steam_client, "steam_api.dll beside it");
    // The list agrees with the page: a record does not turn a Steam title into a local game.
    let page = games_list(&s, GameQuery::default()).await.unwrap();
    assert_eq!(page.games.len(), 1, "{page:?}");
    assert_eq!(page.games[0].id, GameId::steam(356670));
    assert_eq!(page.games[0].title, "Spooky's");
    assert!(page.games[0].needs_steam_client);
    // Not inside the install folder, or not installed: refused.
    let outside = UnixPath::new(data.path().join("elsewhere.exe")).unwrap();
    let e = record_steam_entry(data.path(), 356670, "x", &outside).unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let e = record_steam_entry(data.path(), 630, "x", &entry).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
}

/// What PICS names beats the guess, with no index record at all (contract-changes "WP-3.1"
/// item 1), and an entry that left the install folder falls back to it.
#[tokio::test]
async fn the_install_records_entry_replaces_the_guess() {
    use wtm_steam::installs::InstallRecord;
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let dir = "Spooky's Jump Scare Mansion";
    steam_install(
        data.path(),
        356670,
        dir,
        dir,
        &[
            ("Spooky's Jump Scare Mansion.exe", pe(X86, &["d3d9.dll"])),
            ("tools/Launcher.exe", pe(X64, &[])),
        ],
    );
    let program = async || {
        launch_plan(
            &s,
            PlanTarget::Game(GameId::steam(356670)),
            None,
            vec![],
            None,
            LaunchOptions::default(),
        )
        .await
        .unwrap()
        .program
        .exe
        .as_str()
        .to_owned()
    };
    let record = |entry: &str| {
        let mut r = InstallRecord::new(
            356670,
            wtm_model::DownloaderKind::Steamroom,
            "english",
            None,
            dir,
            0,
        );
        r.entry = Some(entry.to_owned());
        r.write(data.path()).unwrap();
    };
    assert!(
        program()
            .await
            .ends_with("\\Spooky's Jump Scare Mansion.exe")
    );
    record("tools/Launcher.exe");
    assert!(program().await.ends_with("\\tools\\Launcher.exe"));
    record("tools/Gone.exe");
    assert!(
        program()
            .await
            .ends_with("\\Spooky's Jump Scare Mansion.exe")
    );
}

/// CCR-3.5-1: the file the art cache holds, by kind, with the type its bytes made it.
#[tokio::test]
async fn art_file_finds_what_the_art_cache_stored() {
    use wtm_model::ArtKind;
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let game = GameId::steam(588430);
    assert_eq!(
        art_file(&s, game.clone(), ArtKind::Hero).await.unwrap(),
        None
    );
    let png = b"\x89PNG\r\n\x1a\n....";
    let stored = wtm_steam::art::ArtCache::of_data(data.path())
        .store(&game, wtm_steam::library::store::ArtKind::Hero, png)
        .unwrap();
    let f = art_file(&s, game.clone(), ArtKind::Hero)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.path, stored);
    assert_eq!(f.mime, "image/png");
    assert_eq!(art_file(&s, game, ArtKind::Logo).await.unwrap(), None);
}

/// Review item 3: a Steam-hosted Godot 4 build keeps its driver's API and chain through the
/// reroute to the Steam prefix (`reroute_to_steam` plans the subject its arguments give), and
/// its `d:` is its install folder whatever its driver (`launch_drive_root` asks the placement
/// alone, which no API changes).
#[tokio::test]
async fn a_godot_steam_title_keeps_its_driver_through_the_reroute() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let godot = pe_to(
        X64,
        0x1000,
        &[
            "--rendering-driver <driver>",
            "vulkan-1.dll",
            "D3D12.dll",
            "d3d11.dll",
            "dxgi.dll",
        ],
    );
    steam_install(
        data.path(),
        4000002,
        "Godot Title",
        "Godot Title",
        &[("GodotTitle.exe", godot)],
    );
    put_artifact(data.path(), "renderer/moltenvk-1.4.2");
    let target = PlanTarget::Game(GameId::steam(4000002));
    let args: Vec<String> = ["--rendering-driver", "vulkan"].map(String::from).to_vec();
    let head = |p: &LaunchPlan| p.chain.first().map(|c| c.renderer.to_string());
    let from = launch_plan(
        &s,
        target.clone(),
        None,
        args.clone(),
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert!(from.prefix.as_str().starts_with("g-"));
    assert_eq!(head(&from).as_deref(), Some("winevulkan"));
    let root = launch_drive_root(&s, &target).await.unwrap();
    assert!(
        root.as_str().ends_with("/steamapps/common/Godot Title"),
        "{root}"
    );
    let (plan, _) = reroute_to_steam(
        &s,
        target.clone(),
        from,
        None,
        args,
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(plan.prefix.as_str(), "steam-local-67e29fb3");
    assert_eq!(
        head(&plan).as_deref(),
        Some("winevulkan"),
        "{:?}",
        plan.chain
    );
    // Learned: it launches into the Steam prefix now, which maps no d: per launch.
    let e = launch_drive_root(&s, &target).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
}

#[tokio::test]
async fn reroute_after_steam_not_ready_is_learned() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    // No recipe: only the scan speaks for this title.
    steam_install(
        data.path(),
        4000001,
        "Crash Test",
        "Crash Test",
        &[("crashtest.exe", pe(X64, &["opengl32.dll"]))],
    );
    put_artifact(data.path(), "renderer/winemetalgl-3.9.0");
    let target = PlanTarget::Game(GameId::steam(4000001));
    let from = launch_plan(
        &s,
        target.clone(),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert!(from.prefix.as_str().starts_with("g-"));
    let (plan, job) = reroute_to_steam(
        &s,
        target.clone(),
        from.clone(),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(plan.prefix.as_str(), "steam-local-67e29fb3");
    assert!(plan.steam.as_ref().is_some_and(|n| n.gate));
    assert_eq!(
        job,
        JobKind::MigrateSaves {
            from: from.prefix.clone(),
            to: plan.prefix.clone(),
        }
    );
    // Recorded: every later plan and `game explain` route it to the Steam prefix.
    let x = game_explain(&s, GameId::steam(4000001)).await.unwrap();
    assert_eq!(x.prefix.as_ref().unwrap().as_str(), "steam-local-67e29fb3");
    let needs = value(&x, "runtime.needs_steam_client").unwrap();
    assert_eq!(
        (needs.value.as_str(), &needs.layer),
        ("true", &Layer::Learned)
    );
    // The learned route is the `Learned` layer's overlay (M4 contracts C1), kept in
    // `learned_routes` (WP-4.1), not a `.route` file.
    assert_eq!(
        needs.origin,
        Origin::new("learned", "runtime.needs_steam_client")
    );
    assert!(
        !data
            .path()
            .join("library/.index/steam-4000001.route")
            .exists()
    );
    let again = launch_plan(
        &s,
        target.clone(),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(again.prefix, plan.prefix);
    // A second reroute from there is refused (already in the Steam prefix).
    let e = reroute_to_steam(
        &s,
        target,
        again,
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict);
    // A local game is not a Steam title.
    let apps = tempfile::tempdir().unwrap();
    let path = exe(apps.path(), "d3d9tri.exe", X64, &["d3d9.dll"]);
    let local = PlanTarget::Exe(path);
    let from = launch_plan(
        &s,
        local.clone(),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    let e = reroute_to_steam(
        &s,
        local,
        from,
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
}

/// Kickoff §11a decision 3: `RerouteToSteam` records the learned route and does not relaunch, so
/// the page says that the next Play goes through Steam (`GameDetail.steam_route`, field rule 2:
/// not sent while false). Only a recorded `true` route says so; `game reset-learned` keeps it and
/// `game remove`'s `forget` drops it. The loop's own path, [`reroute_to_steam`], tells the app
/// (`LibraryEvent::Changed`), so an open page reads the game again when the session ends.
#[tokio::test]
async fn game_get_reports_a_recorded_steam_route() {
    use crate::services::learned;
    use std::sync::{Arc, Mutex};
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let seen: Arc<Mutex<Vec<wtm_model::CoreEvent>>> = Arc::default();
    let sink = seen.clone();
    s.bus.add(Arc::new(move |e: wtm_model::CoreEvent| {
        sink.lock().unwrap().push(e);
    }));
    two_titles(data.path());
    // DRM-free by its scan and without a recipe (Red Eclipse 2's says no client): only a route
    // sends it to the Steam prefix.
    steam_install(
        data.path(),
        4000002,
        "Route Test",
        "Route Test",
        &[("routetest.exe", pe(X64, &["opengl32.dll"]))],
    );
    put_artifact(data.path(), "renderer/winemetalgl-3.9.0");
    let id = GameId::steam(4000002);
    let sent = |d: &GameDetail| serde_json::to_value(d).unwrap().get("steamRoute").cloned();
    let shared = |d: &GameDetail| serde_json::to_value(d).unwrap().get("steamPrefix").cloned();

    let d = game_get(&s, id.clone()).await.unwrap();
    assert!(!d.steam_route);
    assert_eq!(sent(&d), None);
    assert_eq!(
        d.prefix.as_ref().map(PrefixId::as_str),
        Some("g-route-test-67e29fb3")
    );
    // Its own prefix: a reset is offered (M4.5 polish item 6; not sent while false).
    assert!(!d.steam_prefix);
    assert_eq!(shared(&d), None);
    learned::put_route(data.path(), &id, false).unwrap();
    assert!(!game_get(&s, id.clone()).await.unwrap().steam_route);

    learned::put_route(data.path(), &id, true).unwrap();
    let d = game_get(&s, id.clone()).await.unwrap();
    assert!(d.steam_route);
    assert_eq!(sent(&d), Some(serde_json::Value::Bool(true)));
    assert_eq!(
        d.prefix.as_ref().map(PrefixId::as_str),
        Some("steam-local-67e29fb3"),
        "the next Play plans into the Steam prefix"
    );
    // The Steam client's prefix, which a reset refuses: the page offers none.
    assert!(d.steam_prefix);
    assert_eq!(shared(&d), Some(serde_json::Value::Bool(true)));
    for other in [588430, 967460] {
        assert!(
            !game_get(&s, GameId::steam(other))
                .await
                .unwrap()
                .steam_route,
            "only the rerouted title"
        );
    }

    game_reset_learned(&s, id.clone()).await.unwrap();
    assert!(game_get(&s, id.clone()).await.unwrap().steam_route);
    assert!(learned::forget(data.path(), &id).unwrap());
    assert!(!game_get(&s, id.clone()).await.unwrap().steam_route);

    // The loop's path after `SteamNotReady` in the title's own prefix.
    let target = PlanTarget::Game(id.clone());
    let from = launch_plan(
        &s,
        target.clone(),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    seen.lock().unwrap().clear();
    reroute_to_steam(
        &s,
        target,
        from,
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert!(game_get(&s, id.clone()).await.unwrap().steam_route);
    let changed: Vec<Vec<GameId>> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            wtm_model::CoreEvent::Library(wtm_model::LibraryEvent::Changed { ids }) => {
                Some(ids.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(changed, [vec![id]]);
}

/// The steam-route line is best-effort: an M3 root's `.route` file that cannot be read (here a
/// directory, so `EISDIR`) fails the plan, which the page already tolerates, and must not take
/// the whole page down with it (review of the M4 follow-up next-play-through-steam-line).
#[tokio::test]
async fn game_get_survives_an_unreadable_legacy_route() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    steam_install(
        data.path(),
        4000003,
        "Route Broken",
        "Route Broken",
        &[("routebroken.exe", pe(X64, &["opengl32.dll"]))],
    );
    put_artifact(data.path(), "renderer/winemetalgl-3.9.0");
    let id = GameId::steam(4000003);
    assert!(!game_get(&s, id.clone()).await.unwrap().steam_route);
    let bad = index::dir(data.path()).join("steam-4000003.route");
    std::fs::create_dir_all(&bad).unwrap();
    assert!(crate::services::learned::route(data.path(), &id).is_err());
    let d = game_get(&s, id.clone()).await.unwrap();
    assert!(!d.steam_route);
    assert_eq!(d.summary.id, id);
}

#[tokio::test]
async fn plan_shows_the_wined3d_gl_frame_cap() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let target = PlanTarget::Exe(exe(apps.path(), "d3d9tri32.exe", X86, &["d3d9.dll"]));
    let v = plan(
        &s,
        PlanRequest {
            target: target.clone(),
            renderer: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(head(&v), "wined3d-gl");
    let cap = v
        .values
        .iter()
        .find(|x| x.key == "graphics.frame_cap")
        .unwrap();
    assert_eq!(cap.value, "metal-paced:winemetalgl-3.9.0");
    assert_eq!(cap.layer, Layer::Global);
    assert_eq!(cap.origin, Origin::new("catalog/selection.toml", "opengl"));
    let links = |p: &LaunchPlan| {
        p.prefix_ops
            .iter()
            .filter(|o| matches!(o, wtm_model::PrefixOp::Link(_)))
            .count()
    };
    // A launch without WineMetalGL on disk runs wined3d-GL uncapped rather than fail on a
    // missing link target; with it, through it.
    let p = launch_plan(
        &s,
        target.clone(),
        None,
        vec![],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(p.chosen_choice().unwrap().renderer.as_str(), "wined3d-gl");
    assert_eq!(links(&p), 0);
    put_artifact(data.path(), "renderer/winemetalgl-3.9.0");
    let p = launch_plan(&s, target, None, vec![], None, LaunchOptions::default())
        .await
        .unwrap();
    assert_eq!(links(&p), 4);
    // D3D11 (DXMT) paces itself.
    let v = plan(
        &s,
        PlanRequest {
            target: PlanTarget::Exe(exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"])),
            renderer: None,
        },
    )
    .await
    .unwrap();
    let cap = v
        .values
        .iter()
        .find(|x| x.key == "graphics.frame_cap")
        .unwrap();
    assert_eq!(cap.value, "renderer");
}

/// `{display.width}`/`{display.height}` in launch arguments (fix/m3-small item 1) take the main
/// display's size from this Mac (`interim::host_facts`), in points with `RetinaMode` off (the
/// default): the program gets the filled arguments, and `game explain`'s `launch.args` shows them
/// with `launch.display` beside it. Without a window-server session there is no display, and the
/// launch says so.
#[tokio::test]
async fn launch_args_take_the_main_display_s_size() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let target = PlanTarget::Exe(exe(apps.path(), "d3d9tri32.exe", X86, &["d3d9.dll"]));
    let args: Vec<String> = [
        "-windowed",
        "-w",
        "{display.width}",
        "-h",
        "{display.height}",
    ]
    .map(String::from)
    .to_vec();
    let main = wtm_sys::display::displays().into_iter().next();
    let planned = launch_plan(
        &s,
        target.clone(),
        None,
        args.clone(),
        None,
        LaunchOptions::default(),
    )
    .await;
    let Some(main) = main else {
        let e = planned.unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        assert!(e.message.contains("no display"), "{}", e.message);
        return;
    };
    let (w, h) = (main.width.to_string(), main.height.to_string());
    let p = planned.unwrap();
    let tail = &p.program.args[p.program.args.len() - 5..];
    assert_eq!(tail, ["-windowed", "-w", w.as_str(), "-h", h.as_str()]);

    let data_dir = data.path().to_path_buf();
    let explained = blocking(move || {
        let world = world(&data_dir)?;
        let sub = load_subject(&data_dir, &target)?;
        let c = config_for(&data_dir, &sub, None, &args)?;
        let p = make_plan(&world, &sub, c, None)?;
        Ok(values(&data_dir, &p, &sub.scan))
    })
    .await
    .unwrap();
    let get = |k: &str| explained.iter().find(|x| x.key == k).cloned().unwrap();
    assert_eq!(get("launch.args").value, format!("-windowed -w {w} -h {h}"));
    let shown = get("launch.display");
    assert_eq!(shown.value, format!("{w}x{h}"));
    assert_eq!(shown.layer, Layer::Global, "native_feel.retina's layer");
    assert_eq!(shown.origin, Origin::new("host", "main_display.points"));
    // A typo is refused at plan time, never passed to the game.
    let e = launch_plan(
        &s,
        PlanTarget::Exe(exe(apps.path(), "d3d9tri32.exe", X86, &["d3d9.dll"])),
        None,
        vec!["{display.size}".into()],
        None,
        LaunchOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput, "{e:?}");
}

/// Review of fix/m3-small item 1: with no display (no window-server session: an SSH login), a
/// game whose launch arguments use `{display.width}`/`{display.height}` cannot be launched or
/// planned (`not_found`), but `game explain` (the app's "Why?") still explains it: its chain and
/// its other values, `launch.args` as configured, and no `launch.display`.
#[tokio::test]
async fn explain_without_a_display_shows_the_arguments_as_configured() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let target = PlanTarget::Exe(exe(apps.path(), "d3d9tri32.exe", X86, &["d3d9.dll"]));
    let args: Vec<String> = [
        "-windowed",
        "-w",
        "{display.width}",
        "-h",
        "{display.height}",
    ]
    .map(String::from)
    .to_vec();
    let data_dir = data.path().to_path_buf();
    let (explained, chosen, planned) = blocking(move || {
        let mut world = world(&data_dir)?;
        world.host.displays.clear();
        let sub = load_subject(&data_dir, &target)?;
        let c = config_for(&data_dir, &sub, None, &args)?;
        let planned = make_plan(&world, &sub, c.clone(), None).map(|_| ());
        let asked = Asked {
            renderer: None,
            args: &args,
        };
        let p = match try_plan(&world, &sub, asked)? {
            Ok(p) => p,
            Err(e) => panic!("explain found no plan: {e:?}"),
        };
        Ok((
            values(&data_dir, &p, &sub.scan),
            p.plan.chain.len(),
            planned,
        ))
    })
    .await
    .unwrap();
    let e = planned.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert!(e.message.contains("no display"), "{}", e.message);
    assert!(chosen > 0, "a renderer chain");
    let get = |k: &str| explained.iter().find(|x| x.key == k);
    assert!(get("runtime.id").is_some(), "{explained:?}");
    assert_eq!(
        get("launch.args").map(|x| x.value.as_str()),
        Some("-windowed -w {display.width} -h {display.height}")
    );
    assert!(get("launch.display").is_none(), "{explained:?}");
}

/// The C1/C2/C4 seams WP-4.1 filled refuse a game that is not in the library (`not_found`), and
/// an installed game's record (schema 2) plans with `d:` on its install root, its entry relative
/// to it and its arguments; the page's new fields are empty while their seams are stubs. The
/// stubs other WPs fill behind this file's call sites (`installer::run`, `compat::overrides_set`)
/// are checked in those WPs' own files.
#[tokio::test]
async fn library_m4_seams_name_their_owners_and_installed_records_plan() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let e = game_reset_learned(&s, GameId::steam(588_430))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    let e = probe_plan(
        &s,
        PlanTarget::Game(GameId::steam(588_430)),
        ProbeCase {
            key: wtm_plan::probe::ProbeKey {
                renderer: RendererId::new("dxmt-0.80").unwrap(),
                vulkan_driver: None,
                api: GfxApi::D3d11,
                bitness: Bitness::X64,
                artifacts: wtm_model::Digest([1; 32]),
                macos_build: "25A354".into(),
            },
            canary: wtm_model::CanaryId::new("probe-d3d11tri-dxmt-0.80").unwrap(),
            app: "d3d11tri.exe".into(),
            args: Vec::new(),
        },
        InstalledPrefix::at(
            wtm_testkit::fixtures::prefix_meta(
                PrefixId::scratch("probe", "67e29fb3").unwrap(),
                PrefixRole::Scratch,
                &wtm_testkit::fixtures::sikarugir(data.path()),
                wtm_model::SyncMode::Msync,
            ),
            UnixPath::new(data.path().join("probe")).unwrap(),
        ),
        UnixPath::new(apps.path()).unwrap(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert_eq!(reindex(data.path()).unwrap(), 0);
    // An installed game: `d:` is its root, the entry `bin\game.exe` under it, with its args. A
    // launch plans with what is on disk: DXMT's store root.
    put_artifact(data.path(), "renderer/dxmt-0.80");
    let path = exe(apps.path(), "game.exe", X64, &["d3d11.dll"]);
    let rec = Record {
        id: index::fresh_local_id().unwrap(),
        title: "Installed".into(),
        slug: "installed".into(),
        exe: UnixPath::new(&path).unwrap(),
        install_root: Some(UnixPath::new(apps.path()).unwrap()),
        args: vec!["-windowed".into()],
    };
    index::put(data.path(), &rec).unwrap();
    let target = PlanTarget::Game(rec.id.clone());
    assert_eq!(
        launch_drive_root(&s, &target).await.unwrap().as_path(),
        apps.path()
    );
    let plan = launch_plan(&s, target, None, Vec::new(), None, LaunchOptions::default())
        .await
        .unwrap();
    assert_eq!(plan.program.exe.as_str(), "D:\\bin\\game.exe");
    assert!(
        plan.program.args.contains(&"-windowed".to_owned()),
        "{:?}",
        plan.program.args
    );
    // This file's own page fields; the seams other WPs fill (flag views, staleness, rating) are
    // checked in their files. A local game has no PICS variants and no hand-off.
    let detail = game_get(&s, rec.id.clone()).await.unwrap();
    assert!(detail.attention.is_none() && detail.learned.is_none());
    assert!(detail.launch_variants.is_empty() && detail.summary.handler.is_none());
}

/// M4 contracts E9: `game explain` and `plan` print each config-backed value under the recipe
/// file's own key (`runtime.retina`, `runtime.dpi`, `env.<KEY>`, `dll_overrides.<name>`,
/// `launch.first_window_timeout_s` in seconds), `input.cursor_clipping` once a layer sets it, and
/// `learned.state` once anything is learned. No M3 spelling is left.
#[tokio::test]
async fn explain_values_take_the_recipe_files_keys() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let path = exe(apps.path(), "d3d11tri.exe", X64, &["d3d11.dll"]);
    let w = world(data.path()).unwrap();
    let subject = load_subject(data.path(), &PlanTarget::Exe(path.clone())).unwrap();
    let mut c = config_for(data.path(), &subject, None, &[]).unwrap();
    let user = |key: &str| Origin::new("games/x/overrides.toml", key);
    let env = |key: &str, value: Option<&str>| {
        Effective::new(
            wtm_model::EnvSetting {
                key: key.into(),
                value: value.map(Into::into),
            },
            Layer::User,
            user(&format!("env.{key}")),
        )
    };
    c.config.env = vec![env("DXVK_HUD", Some("fps")), env("MVK_CONFIG_X", None)];
    c.config.dll_overrides = vec![Effective::new(
        wtm_model::DllOverride {
            name: wtm_model::DllName::new("d3dcompiler_47").unwrap(),
            mode: wtm_model::OverrideMode::NativeBuiltin,
        },
        Layer::User,
        user("dll_overrides.d3dcompiler_47"),
    )];
    let plain = make_plan(&w, &subject, c.clone(), None).unwrap();
    let scan = interim::scan_exe(Path::new(&path)).unwrap();
    let v = planned_values(&plain, &scan);
    let get =
        |v: &[ExplainedValue], k: &str| v.iter().find(|x| x.key == k).map(|x| x.value.clone());
    assert_eq!(get(&v, "env.DXVK_HUD").as_deref(), Some("fps"));
    assert_eq!(get(&v, "env.MVK_CONFIG_X").as_deref(), Some("(unset)"));
    assert_eq!(
        get(&v, "dll_overrides.d3dcompiler_47").as_deref(),
        Some("n,b")
    );
    let secs = (plain.plan.deadlines.first_window.0 / 1000).to_string();
    assert_eq!(get(&v, "launch.first_window_timeout_s"), Some(secs));
    assert!(get(&v, "runtime.retina").is_some() && get(&v, "runtime.dpi").is_some());
    for x in &v {
        assert!(
            !x.key.starts_with("native_feel.")
                && !x.key.starts_with("env[")
                && !x.key.starts_with("dll_override[")
                && x.key != "launch.first_window_ms"
                && x.key != "steam.needs_client",
            "an M3 key: {}",
            x.key
        );
    }
    assert_eq!(get(&v, "input.cursor_clipping"), None, "unset: not shown");
    assert_eq!(get(&v, "learned.state"), None, "nothing learned");

    c.config.native_feel.cursor_clipping =
        Effective::new(Some(false), Layer::User, user("input.cursor_clipping"));
    let mut p = make_plan(&w, &subject, c, None).unwrap();
    let chosen = p.plan.chosen_choice().unwrap().renderer.clone();
    p.inputs.learned_ran = vec![chosen];
    let v = planned_values(&p, &scan);
    assert_eq!(get(&v, "input.cursor_clipping").as_deref(), Some("false"));
    let state = |v: &[ExplainedValue]| get(v, "learned.state");
    assert_eq!(
        state(&v).as_deref(),
        Some(if p.plan.telemetry.probation {
            "probation"
        } else {
            "trusted"
        })
    );
    p.plan.telemetry.probation = false;
    assert_eq!(
        state(&planned_values(&p, &scan)).as_deref(),
        Some("trusted")
    );
    p.plan.telemetry.probation = true;
    assert_eq!(
        state(&planned_values(&p, &scan)).as_deref(),
        Some("probation")
    );
    assert_eq!(get(&v, "learned.renderer"), None, "no winner yet");

    // After a fallback that did not win, the store holds only a failure: `learned_ran` (the
    // renderers whose latest verdict is a win) is empty, and `learned.state` still prints, as
    // `probation`, because something is recorded. With nothing recorded no `learned.*` key prints.
    p.inputs.learned_ran.clear();
    assert!(!p.recorded, "an `--exe` run reads no learned results");
    let v = planned_values(&p, &scan);
    assert!(
        !v.iter().any(|x| x.key.starts_with("learned.")),
        "nothing recorded: no learned key"
    );
    p.recorded = true;
    let v = planned_values(&p, &scan);
    assert_eq!(state(&v).as_deref(), Some("probation"));
    assert_eq!(get(&v, "learned.renderer"), None, "a failure is no winner");
}

// --- planner regressions (kickoff risk R3) ------------------------------------------------------

/// What a planner regression would change for one title, from `game explain`: the API and where
/// it came from, the prefix and runtime, the chain with each step's layer, and the frame pacing.
/// No paths and no host-dependent rejections, so the snapshot is the same on every Mac that plans
/// these titles on Sikarugir.
fn plan_summary(x: &EffectiveConfigView) -> String {
    let mut out = vec![
        format!("game={}", x.game),
        format!("prefix={}", x.prefix.as_ref().map_or("-", |p| p.as_str())),
        format!("runtime={}", x.runtime.as_ref().map_or("-", |r| r.as_str())),
    ];
    for (i, c) in x.chain.iter().enumerate() {
        out.push(format!(
            "chain[{i}]={}{} layer={}",
            c.renderer,
            c.vulkan_driver
                .as_ref()
                .map_or_else(String::new, |d| format!("+{d}")),
            c.layer.key()
        ));
    }
    for k in [
        "graphics.api",
        "graphics.frame_cap",
        "runtime.needs_steam_client",
    ] {
        if let Some(v) = value(x, k) {
            out.push(format!(
                "{k}={} origin={}#{}",
                v.value, v.origin.file, v.origin.key
            ));
        }
    }
    out.join("\n")
}

/// Kickoff risk R3: the scan swap (WP-4.1 task 12), the Derived DXVK flip (task 15) and Godot's
/// API from its launch arguments (task 13) must not change these plans unless intended. The
/// shapes are the M3 sitting's read-only measurements (contract-changes "M3 sitting prep review"
/// and CCR-3.6-3):
/// - Fallout Shelter (steam:588430): a Unity stub; `UnityPlayer.dll` names D3D11, DXGI, D3D12 and
///   OpenGL; the embedded browser's ANGLE (`libGLESv2.dll`) and `zf_cef.dll` import `d3d9.dll`;
///   Steamworks under its plugins. Plans D3D11 on DXMT in the Steam prefix.
/// - Alien Swarm (steam:630): a 32-bit stub with Source's renderers in `bin/`; plans D3D9 from
///   `bin/shaderapidx9.dll` on wined3d-GL, Metal-paced.
/// - Godot 4.7.2 (a local game): a 181 MB exe that names Godot 4's `--rendering-driver` switch
///   (at 108.65 MB) and `vulkan-1.dll`, `D3D12.dll` and `d3d11.dll` only past the first 64 MiB
///   (at about 117 MB). The 64 MiB scan found no API and planned no chain (CCR-3.6-3); the
///   scan of every section sees the switch, so the API comes from `--rendering-driver`, never DXMT
///   first, and without one there is still none ([`planner_regressions_godot`]).
#[tokio::test]
async fn planner_regressions_fallout_shelter_alien_swarm() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let img = interim::test_pe::image;
    steam_install(
        data.path(),
        588430,
        "Fallout Shelter",
        "Fallout Shelter",
        &[
            (
                "FalloutShelter.exe",
                img(X64, &["UnityPlayer.dll", "KERNEL32.dll"], &[]),
            ),
            (
                "UnityPlayer.dll",
                img(
                    X64,
                    &["d3d11.dll", "dxgi.dll", "OPENGL32.dll", "KERNEL32.dll"],
                    &["D3D12.dll"],
                ),
            ),
            ("UnityCrashHandler64.exe", img(X64, &["KERNEL32.dll"], &[])),
            (
                "FalloutShelter_Data/Plugins/x86_64/libGLESv2.dll",
                img(X64, &["d3d9.dll", "KERNEL32.dll"], &[]),
            ),
            (
                "FalloutShelter_Data/Plugins/x86_64/zf_cef.dll",
                img(X64, &["KERNEL32.dll"], &["d3d9.dll"]),
            ),
            (
                "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                b"MZ".to_vec(),
            ),
        ],
    );
    steam_install(
        data.path(),
        630,
        "Alien Swarm",
        "Alien Swarm",
        &[
            ("swarm.exe", img(X86, &["KERNEL32.dll", "USER32.dll"], &[])),
            (
                "bin/engine.dll",
                img(X86, &["KERNEL32.dll", "tier0.dll", "steam_api.dll"], &[]),
            ),
            (
                "bin/shaderapidx10.dll",
                img(X86, &["d3d10.dll", "d3d9.dll", "dxgi.dll"], &[]),
            ),
            (
                "bin/shaderapidx9.dll",
                img(X86, &["KERNEL32.dll", "d3d9.dll"], &[]),
            ),
            ("bin/steam_api.dll", b"MZ".to_vec()),
        ],
    );
    let mut all = Vec::new();
    for id in [GameId::steam(588430), GameId::steam(630)] {
        let x = game_explain(&s, id).await.unwrap();
        all.push(plan_summary(&x));
    }
    insta::assert_snapshot!("planner_regressions", all.join("\n---\n"));
}

/// [`pe`] with one `.rdata` section whose raw data runs from 0x200 to `end`, the names after the
/// section table: an image whose sections end at `end` (the scan reads that far).
fn pe_to(machine: u16, end: u32, dlls: &[&str]) -> Vec<u8> {
    let mut b = pe(machine, &[]);
    b.truncate(0x188);
    b[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    let mut rdata = [0u8; 40];
    rdata[..8].copy_from_slice(b".rdata\0\0");
    rdata[16..20].copy_from_slice(&(end - 0x200).to_le_bytes()); // SizeOfRawData
    rdata[20..24].copy_from_slice(&0x200u32.to_le_bytes()); // PointerToRawData
    b.extend_from_slice(&rdata);
    for d in dlls {
        b.push(0);
        b.extend_from_slice(d.as_bytes());
    }
    b.push(0);
    b
}

/// Godot 4.7.2's exe in `dir`, as the scan sees it, indexed with the entry arguments `args`: the
/// PE header first, and Godot 4's `--rendering-driver` switch and the API names only past the
/// 64 MiB the scan used to read, in a section (4.7.2's `.rdata` and `.idata`). 4.7.2's exe is
/// 181 MB with the switch at 108.65 MB and the names at 117–180 MB; this keeps their order but
/// moves them just past 64 MiB (and the file to 70 MB, sparse, never committed). Indexed as
/// `game add` records it.
fn godot_record(dir: &Path, args: Vec<String>) -> index::Record {
    let godot = dir.join("Godot_v4.7.2-stable_win64.exe");
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::File::create(&godot).unwrap();
        f.write_all(&pe_to(X64, 70_000_000, &["KERNEL32.dll"]))
            .unwrap();
        let window = 64 * 1024 * 1024_u64;
        for (i, name) in [
            "--rendering-driver <driver>",
            "vulkan-1.dll",
            "D3D12.dll",
            "D3D12Core.dll",
            "d3d11.dll",
            "dxgi.dll",
            "opengl32.dll",
            "d3d12.dll",
        ]
        .into_iter()
        .enumerate()
        {
            f.seek(SeekFrom::Start(window + 4096 * i as u64)).unwrap();
            f.write_all(format!("\0{name}\0").as_bytes()).unwrap();
        }
        f.set_len(70_000_000).unwrap();
    }
    let exe = UnixPath::new(&godot).unwrap();
    index::Record {
        id: index::local_id(&exe).unwrap(),
        title: "Godot 4.7.2 Benchmarks".into(),
        slug: wtm_model::slug("Godot 4.7.2 Benchmarks"),
        exe,
        install_root: None,
        args,
    }
}

/// Kickoff risk R3, Godot's half of [`planner_regressions_fallout_shelter_alien_swarm`] (apart:
/// it builds a large exe). Without `--rendering-driver` the plan is the one the 64 MiB scan made,
/// no API and no chain (Godot's own default driver is in neither the research nor the recipes);
/// with it, the driver's API and chain, never DXMT first (CCR-3.6-3, WP-4.1 task 13). The driver
/// comes from the index record's entry arguments here; the command line's are
/// [`godot_plans_the_api_its_rendering_driver_names`].
#[tokio::test]
async fn planner_regressions_godot() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let mut all = Vec::new();
    for driver in [None, Some("d3d12"), Some("vulkan"), Some("opengl3")] {
        let args: Vec<String> = driver.map_or_else(Vec::new, |d| {
            ["--path", ".", "--rendering-driver", d]
                .map(String::from)
                .to_vec()
        });
        let g = godot_record(apps.path(), args.clone());
        index::put(data.path(), &g).unwrap();
        let x = game_explain(&s, g.id.clone()).await.unwrap();
        assert!(
            x.chain
                .first()
                .is_none_or(|c| !c.renderer.as_str().starts_with("dxmt")),
            "{driver:?}: {:?}",
            x.chain
        );
        let summary = plan_summary(&x).replace(&g.id.to_string(), "local:<godot>");
        all.push(match driver {
            None => summary,
            Some(_) => format!("entry args: {}\n{summary}", args.join(" ")),
        });
    }
    insta::assert_snapshot!("planner_regressions_godot", all.join("\n---\n"));
}

/// WP-4.1 task 13 on the command line, the e2e pair's path (`run <game> --renderer R -- <args>`):
/// a Godot 4 build's API follows the last `--rendering-driver` of its arguments, the entry's
/// then the command line's; `--renderer` forces that API's chain; nothing plans DXMT or D3D11.
#[tokio::test]
async fn godot_plans_the_api_its_rendering_driver_names() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let g = godot_record(apps.path(), Vec::new());
    index::put(data.path(), &g).unwrap();
    let w = world(data.path()).unwrap();
    let target = PlanTarget::Game(g.id.clone());
    let subject = load_subject(data.path(), &target).unwrap();
    assert!(subject.scan.profile.apis.is_empty(), "the scan names none");
    let plan = |subject: &Subject, renderer: Option<&str>, args: &[&str]| {
        let renderer = renderer.map(|r| RendererId::new(r).unwrap());
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let asked = Asked {
            renderer: renderer.as_ref(),
            args: &args,
        };
        let p = try_plan(&w, subject, asked).unwrap().unwrap();
        let chain: Vec<String> = p
            .plan
            .chain
            .iter()
            .map(|c| c.renderer.to_string())
            .collect();
        assert!(!chain.iter().any(|r| r.starts_with("dxmt")), "{chain:?}");
        assert_ne!(p.route.api, Some(GfxApi::D3d11));
        let layer = p.plan.chain.first().map(|c| c.why.key());
        (p.route.api, chain.first().cloned(), layer)
    };
    let driver = |d| ["--path", ".", "--rendering-driver", d, "--windowed"];
    let api = |a: GfxApi, head: &str, layer: &str| {
        (Some(a), Some(head.to_owned()), Some(layer.to_owned()))
    };
    // No driver (Godot's `--headless --import` included): no API, as before.
    assert_eq!(plan(&subject, None, &[]), (None, None, None));
    assert_eq!(
        plan(&subject, None, &["--headless", "--import", "--path", "."]),
        (None, None, None)
    );
    assert_eq!(
        plan(&subject, None, &driver("d3d12")),
        api(GfxApi::D3d12, "vkd3d-wine", "global")
    );
    assert_eq!(
        plan(&subject, None, &driver("vulkan")),
        api(GfxApi::Vulkan, "winevulkan", "global")
    );
    assert_eq!(
        plan(&subject, None, &driver("opengl3")),
        api(GfxApi::OpenGl, "winemetalgl-3.9.0", "global")
    );
    // The e2e pair: `--renderer` keeps the forced renderer (CCR-3.6-3).
    assert_eq!(
        plan(&subject, Some("vkd3d-wine"), &driver("d3d12")),
        api(GfxApi::D3d12, "vkd3d-wine", "user")
    );
    assert_eq!(
        plan(&subject, Some("winevulkan"), &driver("vulkan")),
        api(GfxApi::Vulkan, "winevulkan", "user")
    );
    // A driver in the entry's arguments; the command line's comes after it and wins.
    let g = godot_record(apps.path(), driver("d3d12").map(String::from).to_vec());
    index::put(data.path(), &g).unwrap();
    let subject = load_subject(data.path(), &target).unwrap();
    assert_eq!(
        plan(&subject, None, &[]),
        api(GfxApi::D3d12, "vkd3d-wine", "global")
    );
    assert_eq!(
        plan(&subject, None, &driver("vulkan")),
        api(GfxApi::Vulkan, "winevulkan", "global")
    );
    // Past Godot's `--`, a driver is the project's argument, not the engine's (review items 2
    // and 8): the entry's D3D12 stays.
    assert_eq!(
        plan(&subject, None, &["--", "--rendering-driver", "vulkan"]),
        api(GfxApi::D3d12, "vkd3d-wine", "global")
    );
    // `game explain` and `plan` say which arguments the API came from (review item 5): the
    // entry's here, the resolved `launch.args` when the command line's driver wins.
    let s = services(data.path());
    let x = game_explain(&s, g.id.clone()).await.unwrap();
    let v = value(&x, "graphics.api").unwrap();
    assert_eq!(v.value, "d3d12");
    assert_eq!(v.origin, Origin::new("entry.args", "--rendering-driver"));
    let args: Vec<String> = driver("vulkan").map(String::from).to_vec();
    let asked = Asked {
        renderer: None,
        args: &args,
    };
    let p = try_plan(&w, &subject, asked).unwrap().unwrap();
    let v = planned_values(&p, &subject.scan)
        .into_iter()
        .find(|v| v.key == "graphics.api")
        .unwrap();
    assert_eq!(v.value, "vulkan");
    assert_eq!(v.origin, Origin::new("launch.args", "--rendering-driver"));
}

/// Review item 1: a Godot 4 build's API is the driver of the arguments each pass plans with, so
/// `launch.args` that only the second pass resolves (a `[[variant]]` on `when.macos`, which the
/// first pass cannot apply) plan that driver's API and chain, as the program runs it. The compiled
/// recipes have no such variant, so `plan_passes` runs over a resolver that adds one.
#[tokio::test]
async fn a_driver_only_the_second_pass_resolves_plans_its_api() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let w = world(data.path()).unwrap();
    let run = |entry: &[&str], variant: &[&str]| {
        let g = godot_record(apps.path(), entry.iter().map(|a| (*a).to_owned()).collect());
        index::put(data.path(), &g).unwrap();
        let subject = load_subject(data.path(), &PlanTarget::Game(g.id.clone())).unwrap();
        let variant: Vec<String> = variant.iter().map(|a| (*a).to_owned()).collect();
        let p = plan_passes(
            &w,
            &subject,
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
            false,
            |s, facts| {
                let mut lc = config_with(data.path(), s, None, &[], facts)?;
                if facts.is_some() {
                    lc.config.launch.value.args.extend(variant.iter().cloned());
                }
                Ok(lc)
            },
        )
        .unwrap();
        let head = p.plan.chain.first().map(|c| c.renderer.to_string());
        (p.route.api, head, p.plan.program.args)
    };
    let (api, head, args) = run(&[], &["--rendering-driver", "vulkan"]);
    assert_eq!(api, Some(GfxApi::Vulkan));
    assert_eq!(head.as_deref(), Some("winevulkan"));
    assert!(
        args.ends_with(&["--rendering-driver".into(), "vulkan".into()]),
        "{args:?}"
    );
    // The second pass's driver comes after the entry's, and wins.
    let entry = ["--path", ".", "--rendering-driver", "d3d12"];
    let (api, head, _) = run(&entry, &["--rendering-driver", "vulkan"]);
    assert_eq!(
        (api, head.as_deref()),
        (Some(GfxApi::Vulkan), Some("winevulkan"))
    );
    // A variant that names no driver keeps the first pass's API and plan.
    let (api, head, _) = run(&entry, &["--windowed"]);
    assert_eq!(
        (api, head.as_deref()),
        (Some(GfxApi::D3d12), Some("vkd3d-wine"))
    );
}

/// WP-4.1 task 11: the store's experimental toggle reaches the plan as `graphics.experimental_ok`
/// at the user layer (origin `settings#experimental`); off (and nothing created) without it.
#[tokio::test]
async fn the_experimental_toggle_reaches_the_plan() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let path = exe(apps.path(), "d3d12tri.exe", X64, &["d3d12.dll", "dxgi.dll"]);
    let g = game_add_local(
        &s,
        AddLocalGame {
            exe: path,
            title: Some("Experimental".into()),
        },
    )
    .await
    .unwrap();
    let x = game_explain(&s, g.id.clone()).await.unwrap();
    let v = value(&x, "graphics.experimental_ok").unwrap();
    assert_eq!(v.value, "false");
    assert!(!data.path().join("state.sqlite").exists());
    wtm_store::Store::open(wtm_store::Paths::custom(data.path()))
        .unwrap()
        .set_experimental(true)
        .unwrap();
    let x = game_explain(&s, g.id.clone()).await.unwrap();
    let v = value(&x, "graphics.experimental_ok").unwrap();
    assert_eq!((v.value.as_str(), &v.layer), ("true", &Layer::User));
    assert_eq!(v.origin, Origin::new("settings", "experimental"));
    // Allowed is not picked: the table names no experimental renderer.
    assert!(
        !x.chain
            .iter()
            .any(|c| c.renderer.as_str().starts_with("vkd3d-proton")
                || c.renderer.as_str().starts_with("dxvk-3")),
        "{:?}",
        x.chain
    );
}

/// WP-4.1 task 17: two local games with one title get two slugs, so two prefixes and two shims.
#[tokio::test]
async fn two_games_with_one_title_do_not_share_a_prefix() {
    let apps = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    let mut ids = Vec::new();
    for dir in ["a", "b", "c"] {
        let d = apps.path().join(dir);
        std::fs::create_dir_all(&d).unwrap();
        let path = exe(&d, "game.exe", X64, &["d3d11.dll"]);
        let g = game_add_local(
            &s,
            AddLocalGame {
                exe: path,
                title: Some("Same Title".into()),
            },
        )
        .await
        .unwrap();
        ids.push(g.id);
    }
    let mut prefixes = Vec::new();
    for id in &ids {
        let x = game_explain(&s, id.clone()).await.unwrap();
        prefixes.push(x.prefix.unwrap().to_string());
    }
    assert_eq!(
        prefixes,
        [
            "g-same-title-67e29fb3",
            "g-same-title-2-67e29fb3",
            "g-same-title-3-67e29fb3"
        ]
    );
}

// --- a library folder whose disk is not connected (finding 7, WP-4.10 R11a) ----------------------

/// Red Eclipse 2 installed in a second library folder `lf-2` (`<real>/Games`), with its acf, its
/// files and an install record naming `lf-2`, as the install job leaves it. Returns the data root
/// and the folder's directory (remove it to detach the disk).
fn on_second_folder(real: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let data = real.join("data");
    let ext = real.join("Games");
    std::fs::create_dir_all(&ext).unwrap();
    let f = wtm_store::libraries::add(
        &wtm_store::Paths::custom(&data),
        &UnixPath::new(&ext).unwrap(),
    )
    .unwrap();
    assert_eq!(f.id, "lf-2");
    let steamapps = crate::services::steam::titles::steamapps(&f).unwrap();
    let root = steamapps.join("common").join("Red Eclipse 2");
    std::fs::create_dir_all(root.join("bin/amd64")).unwrap();
    std::fs::write(
        root.join("bin/amd64/redeclipse.exe"),
        pe(X64, &["opengl32.dll"]),
    )
    .unwrap();
    wtm_steam::acf::AppManifest {
        appid: 967460,
        name: "Red Eclipse 2".into(),
        state_flags: 4,
        installdir: "Red Eclipse 2".into(),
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
    let mut r = wtm_steam::installs::InstallRecord::new(
        967460,
        wtm_model::DownloaderKind::Steamroom,
        "english",
        None,
        "Red Eclipse 2",
        1,
    );
    r.library = Some("lf-2".into());
    r.write(&data).unwrap();
    put_artifact(&data, "renderer/dxmt-0.80");
    (data, ext)
}

/// The `DriveNotConnected` notices `sink` saw.
fn drive_notices(sink: &wtm_testkit::fakes::RecordingSink) -> usize {
    sink.events()
        .into_iter()
        .filter(|ev| {
            matches!(ev, wtm_model::CoreEvent::Notice(n)
                if n.code == wtm_model::NoticeCode::DriveNotConnected)
        })
        .count()
}

/// Detaches the disk of `ext` the way an unplugged drive looks on the dev root: its folder moves
/// away (keeping its marker for [`reattach`]) and an empty directory stays at the mount point.
fn detach(ext: &Path) {
    std::fs::rename(ext, away_of(ext)).unwrap();
    std::fs::create_dir_all(ext).unwrap();
}

/// Plugs the disk of [`detach`] back in, unchanged.
fn reattach(ext: &Path) {
    std::fs::remove_dir(ext).unwrap();
    std::fs::rename(away_of(ext), ext).unwrap();
}

fn away_of(ext: &Path) -> std::path::PathBuf {
    ext.with_extension("away")
}

/// Every file under `dir` with its bytes, by relative path (sorted).
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                let rel = e.path().strip_prefix(dir).unwrap().display().to_string();
                out.push((rel, std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// Red Eclipse 2 installed again in `steamapps` (a second copy, as the install job leaves it)
/// and the install record naming `folder` (the copy installed last).
fn second_copy(data: &Path, steamapps: &Path, folder: &str) {
    let root = steamapps.join("common").join("Red Eclipse 2");
    std::fs::create_dir_all(root.join("bin/amd64")).unwrap();
    std::fs::write(
        root.join("bin/amd64/redeclipse.exe"),
        pe(X64, &["opengl32.dll"]),
    )
    .unwrap();
    wtm_steam::acf::AppManifest {
        appid: 967460,
        name: "Red Eclipse 2".into(),
        state_flags: 4,
        installdir: "Red Eclipse 2".into(),
        last_updated: 1_793_100_000,
        size_on_disk: 2,
        buildid: 1_235,
        last_owner: "0".into(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".into(),
    }
    .write_to(steamapps)
    .unwrap();
    let mut r = wtm_steam::installs::InstallRecord::read(data, 967460)
        .unwrap()
        .unwrap();
    r.library = Some(folder.into());
    r.write(data).unwrap();
}

/// Decision 28: detached, a title on `lf-2` explains and plans as not installed here
/// (`NotFound` naming the folder and saying to connect its disk or install it again), and `plan`
/// and Play's `launch_plan` raise the notice (explain does not: the game page reads it on every
/// open). An unknown title raises none. The disk is detached as the dev root's looks: an empty
/// directory at the mount point.
#[tokio::test]
async fn a_steam_title_on_a_disconnected_folder_explains_and_plans_as_not_installed_here() {
    let tmp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    let (data, ext) = on_second_folder(&real);
    let s = services(&data);
    let sink = wtm_testkit::fakes::RecordingSink::new();
    s.bus.add(sink.clone());
    let id = GameId::steam(967460);
    let req = |id: &GameId| PlanRequest {
        target: PlanTarget::Game(id.clone()),
        renderer: None,
    };
    let launch = || {
        launch_plan(
            &s,
            PlanTarget::Game(id.clone()),
            None,
            vec![],
            None,
            LaunchOptions::default(),
        )
    };
    // Attached: it plans.
    game_explain(&s, id.clone()).await.unwrap();
    plan(&s, req(&id)).await.unwrap();
    launch().await.unwrap();
    assert_eq!(drive_notices(&sink), 0);

    detach(&ext);
    let says = |e: &CoreError| {
        assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
        for part in [
            "not installed here",
            "lf-2",
            "not connected",
            "connect its disk",
        ] {
            assert!(e.message.contains(part), "{part}: {}", e.message);
        }
        assert!(!e.message.contains("`jmac"), "{}", e.message);
        assert!(
            e.detail
                .as_deref()
                .is_some_and(|d| d.contains("jmac steam install 967460")),
            "{e:?}"
        );
    };
    let x = game_explain(&s, id.clone()).await.unwrap_err();
    says(&x);
    assert_eq!(drive_notices(&sink), 0, "explain raises no notice");
    says(&plan(&s, req(&id)).await.unwrap_err());
    assert_eq!(drive_notices(&sink), 1);
    says(&launch().await.unwrap_err());
    assert_eq!(drive_notices(&sink), 2);
    // A title that is not installed anywhere is `NotFound` with no notice.
    let other = plan(&s, req(&GameId::steam(1))).await.unwrap_err();
    assert_eq!(other.kind, ErrorKind::NotFound, "{other:?}");
    assert_eq!(drive_notices(&sink), 2, "no notice for an unknown title");
    // Nothing was written at the empty mount point.
    assert_eq!(std::fs::read_dir(&ext).unwrap().count(), 0);
}

/// Decision 28: detached, the title keeps its tile, "Not installed" (searchable, not
/// "Installed"), and its page opens not installed with the copy that is away; plugged back in
/// with no second copy, it is installed again from `lf-2` with nothing written there.
#[tokio::test]
async fn a_steam_title_on_a_disconnected_folder_reads_not_installed_and_returns_installed() {
    let tmp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    let (data, ext) = on_second_folder(&real);
    let s = services(&data);
    let id = GameId::steam(967460);
    let listed = |search: Option<&str>, filters: Vec<LibraryFilter>| {
        games_list(
            &s,
            GameQuery {
                search: search.map(str::to_owned),
                filters,
                ..GameQuery::default()
            },
        )
    };
    let page = listed(None, vec![]).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.games[0].id, id);
    assert_eq!(page.games[0].state, GameState::Installed);
    assert!(
        game_get(&s, id.clone())
            .await
            .unwrap()
            .other_copies
            .is_empty()
    );
    let before = tree(&ext);

    detach(&ext);
    let page = listed(None, vec![]).await.unwrap();
    assert_eq!(page.total, 1, "{page:?}");
    assert_eq!(page.games[0].id, id);
    assert_eq!(page.games[0].state, GameState::NotInstalled);
    // No index record and no PICS cache here: the install record's `installdir`.
    assert_eq!(page.games[0].title, "Red Eclipse 2");
    assert_eq!(listed(Some("eclipse"), vec![]).await.unwrap().total, 1);
    assert_eq!(listed(Some("nothing"), vec![]).await.unwrap().total, 0);
    assert_eq!(
        listed(None, vec![LibraryFilter::Installed])
            .await
            .unwrap()
            .total,
        0
    );
    let d = game_get(&s, id.clone()).await.unwrap();
    assert_eq!(d.summary.state, GameState::NotInstalled);
    assert_eq!(
        d.other_copies,
        [GameCopyView {
            folder: "lf-2".into(),
            drive: wtm_model::DriveLetter::new('t').unwrap(),
            path: PathRef("library-folder:lf-2".into()),
            connected: false,
            bytes: None,
        }]
    );
    assert!(d.install_dir.is_none());

    reattach(&ext);
    let page = listed(None, vec![]).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.games[0].state, GameState::Installed);
    assert!(
        game_get(&s, id.clone())
            .await
            .unwrap()
            .other_copies
            .is_empty()
    );
    let t = super::steam::installed_title(&data, 967460)
        .unwrap()
        .unwrap();
    assert!(t.root.as_path().starts_with(&ext), "{}", t.root);
    game_explain(&s, id.clone()).await.unwrap();
    assert_eq!(tree(&ext), before, "nothing written on lf-2");
}

/// Decision 28: detached, installed again into the default folder, then plugged back in: one
/// tile, installed, playing the copy installed last (the default folder's); the `lf-2` copy is
/// kept byte for byte and shown as an extra copy with its size. With the second copy in a third
/// folder listed after `lf-2`, that copy still plays: the record's folder wins, not the order.
#[tokio::test]
async fn the_copy_installed_last_plays_and_the_returned_one_is_an_extra_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    let (data, ext) = on_second_folder(&real);
    let s = services(&data);
    let id = GameId::steam(967460);
    let before = tree(&ext);
    detach(&ext);
    let default = wtm_model::default_steamapps(&data);
    second_copy(&data, &default, "default");
    reattach(&ext);

    let page = games_list(&s, GameQuery::default()).await.unwrap();
    assert_eq!(page.total, 1, "one tile: {page:?}");
    assert_eq!(page.games[0].state, GameState::Installed);
    let t = super::steam::installed_title(&data, 967460)
        .unwrap()
        .unwrap();
    assert!(t.root.as_path().starts_with(&default), "{}", t.root);
    assert_eq!(t.buildid, 1_235);
    let d = game_get(&s, id.clone()).await.unwrap();
    assert_eq!(
        d.other_copies,
        [GameCopyView {
            folder: "lf-2".into(),
            drive: wtm_model::DriveLetter::new('t').unwrap(),
            path: PathRef("library-folder:lf-2".into()),
            connected: true,
            bytes: Some(wtm_model::Bytes(1)),
        }]
    );
    assert_eq!(tree(&ext), before, "the lf-2 copy is untouched");
    assert!(default.join("appmanifest_967460.acf").is_file());

    // The second copy in a third folder (after lf-2 in the list): it still plays.
    std::fs::remove_dir_all(default.join("common")).unwrap();
    std::fs::remove_file(default.join("appmanifest_967460.acf")).unwrap();
    let third = real.join("More");
    std::fs::create_dir_all(&third).unwrap();
    let f3 = wtm_store::libraries::add(
        &wtm_store::Paths::custom(&data),
        &UnixPath::new(&third).unwrap(),
    )
    .unwrap();
    assert_eq!(f3.id, "lf-3");
    let steamapps3 = crate::services::steam::titles::steamapps(&f3).unwrap();
    second_copy(&data, &steamapps3, "lf-3");
    let t = super::steam::installed_title(&data, 967460)
        .unwrap()
        .unwrap();
    assert!(t.root.as_path().starts_with(&third), "{}", t.root);
    let titles = super::steam::installed_titles(&data).unwrap();
    assert_eq!(titles.len(), 1);
    assert!(titles[0].root.as_path().starts_with(&third));
    let (f, _) = crate::services::steam::titles::find_installed(&data, 967460).unwrap();
    assert_eq!(f.id, "lf-3", "the Steam service agrees");
    let d = game_get(&s, id).await.unwrap();
    assert_eq!(d.other_copies.len(), 1);
    assert_eq!(d.other_copies[0].folder, "lf-2");
    assert_eq!(tree(&ext), before);

    // The record's copy is mid-update (its acf no longer says installed): the library does not
    // play lf-2's copy instead, since the Steam service updates, verifies and uninstalls lf-3's.
    let mut m = wtm_steam::acf::AppManifest::read_from(&steamapps3, 967460)
        .unwrap()
        .unwrap();
    m.state_flags = 1026;
    assert!(!m.is_installed());
    m.write_to(&steamapps3).unwrap();
    assert_eq!(super::steam::installed_title(&data, 967460).unwrap(), None);
    assert!(super::steam::installed_titles(&data).unwrap().is_empty());
    let (f, _) = crate::services::steam::titles::find_installed(&data, 967460).unwrap();
    assert_eq!(f.id, "lf-3");
    assert_eq!(tree(&ext), before);
}

/// A removed library folder's titles are not listed and are "not installed" again: the install
/// record alone does not keep a tile.
#[tokio::test]
async fn a_removed_library_folders_titles_are_not_listed() {
    let tmp = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    let (data, ext) = on_second_folder(&real);
    let s = services(&data);
    std::fs::remove_dir_all(&ext).unwrap();
    wtm_store::libraries::remove(&wtm_store::Paths::custom(&data), "lf-2").unwrap();
    assert_eq!(games_list(&s, GameQuery::default()).await.unwrap().total, 0);
    let e = game_explain(&s, GameId::steam(967460)).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert!(e.message.contains("is not installed"), "{}", e.message);
}

/// M4.5 G19: the game page's Remove deletes a local game's files only when wintomac installed
/// them under `library/` (`GameDetail.files_deletable`), the rule `game_remove` keeps; a Steam
/// title is never `files_deletable` (Uninstall removes it).
#[tokio::test]
async fn the_page_says_when_remove_deletes_the_files() {
    let data = tempfile::tempdir().unwrap();
    let s = services(data.path());
    put_artifact(data.path(), "renderer/dxmt-0.80");
    let root = data.path().join("library").join("installed");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let path = exe(&root.join("bin"), "game.exe", X64, &["d3d11.dll"]);
    let rec = Record {
        id: index::fresh_local_id().unwrap(),
        title: "Installed".into(),
        slug: "installed".into(),
        exe: UnixPath::new(&path).unwrap(),
        install_root: Some(UnixPath::new(&root).unwrap()),
        args: Vec::new(),
    };
    index::put(data.path(), &rec).unwrap();
    assert!(game_get(&s, rec.id.clone()).await.unwrap().files_deletable);
    let job = game_remove(&s, rec.id.clone(), true).await.unwrap();
    match s.jobs.wait(job.job).await.unwrap().result {
        JobResult::Removal(r) => assert_eq!(r.removed, 1),
        other => panic!("{}", other.name()),
    }
    assert!(!root.exists(), "jmac's install goes with the game");
    let e = game_get(&s, rec.id.clone()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
}
