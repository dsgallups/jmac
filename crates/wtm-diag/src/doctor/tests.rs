use super::*;
use crate::fake::{FakeProbe, write_prefix};
use crate::flood::Flood;

fn inputs<'a>(data: &'a Path, logs: &'a Path, catalog: Option<&'a Catalog>) -> Inputs<'a> {
    Inputs {
        data,
        artifacts: None,
        logs,
        roots: vec![data.to_path_buf()],
        dev: None,
        catalog,
        claims: Claims::none(),
        steam: SteamFacts::default(),
        leaks_only: false,
        artifact_set: None,
    }
}

fn check<'a>(r: &'a Report, id: &str) -> &'a Check {
    r.checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no {id}: {r:?}"))
}

/// An installed tree as the store would list it (the directory exists, for the ICD checks).
fn install(a: &mut Artifacts, data: &Path, kind: &str, dir: &str, id: &str) -> PathBuf {
    let d = data.join("artifacts").join(kind).join(dir);
    std::fs::create_dir_all(&d).unwrap();
    a.installed.push(InstalledTree {
        id: id.parse().unwrap(),
        dir: d.clone(),
        broken: false,
        manifest_sha256: None,
    });
    d
}

fn with<'a>(mut i: Inputs<'a>, a: &Artifacts) -> Inputs<'a> {
    i.artifacts = Some(Ok(a.clone()));
    i
}

#[test]
fn doctor_on_a_fresh_root_warns_only_where_it_should() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let logs = tmp.path().join("logs");
    let r = run(&inputs(&data, &logs, None), &FakeProbe::default());
    assert!(r.ok(), "{r:?}");
    assert_eq!(r.installed, 0);
    // Lane readiness comes first: on a fresh root it says what to install.
    assert_eq!(r.checks[0].id, "lanes");
    assert!(r.leaks.is_empty());
    for (id, st) in [
        ("leaks", Status::Ok),
        ("staging", Status::Ok),
        ("macos", Status::Ok),
        ("rosetta", Status::Ok),
        ("apfs", Status::Ok),
        ("space", Status::Ok),
        ("screen_lock", Status::Ok),
        ("displays", Status::Ok),
        ("artifacts", Status::Ok),
        ("prefixes", Status::Ok),
        ("windowserver", Status::Ok),
        ("lanes", Status::Warn),
        ("steam", Status::Warn),
        ("sessions", Status::Ok),
    ] {
        assert_eq!(check(&r, id).status, st, "{id}: {:?}", check(&r, id));
    }
    assert!(check(&r, "displays").message.contains("120.00Hz"));
    assert!(check(&r, "macos").message.contains("25G83"));
}

#[test]
fn doctor_fails_on_the_hard_environment_problems() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, logs) = (tmp.path().join("d"), tmp.path().join("l"));
    let p = FakeProbe {
        rosetta: false,
        fs: "exfat".into(),
        free: 1 << 30,
        macos: Ok(crate::probe::MacInfo {
            version: "14.7".into(),
            build: "23H124".into(),
        }),
        floods: vec![Flood {
            cid: "0x115623".into(),
            lines: 138,
            first: "2026-11-01 19:07:13".into(),
        }],
        ..FakeProbe::default()
    };
    let r = run(&inputs(&data, &logs, None), &p);
    assert!(!r.ok());
    for id in ["rosetta", "apfs", "space", "macos"] {
        assert_eq!(check(&r, id).status, Status::Fail, "{id}");
    }
    // The app shows the message, which names no command; the CLI prints the hint after it.
    assert!(!check(&r, "rosetta").message.contains("softwareupdate"));
    assert!(
        check(&r, "rosetta")
            .cli_text()
            .contains("softwareupdate --install-rosetta")
    );
    assert_no_cli_command_in_messages(&r);
    assert_eq!(check(&r, "windowserver").status, Status::Warn);
    assert!(check(&r, "windowserver").message.contains("0x115623"));
    let p = FakeProbe {
        free: 10 << 30,
        ..FakeProbe::default()
    };
    assert_eq!(
        check(&run(&inputs(&data, &logs, None), &p), "space").status,
        Status::Warn
    );
}

#[test]
fn doctor_leaks_only_runs_the_process_checks_and_fails_on_a_leak() {
    let tmp = tempfile::tempdir().unwrap();
    let data = std::fs::canonicalize(tmp.path()).unwrap();
    let logs = data.join("logs");
    std::fs::create_dir_all(data.join("staging/01J0")).unwrap();
    let pfx = data.join("prefixes/g-588430-aaaaaaaa");
    write_prefix(&pfx, "g-588430-aaaaaaaa");
    let ntdll = data
        .join("artifacts/runtimes/sik/lib/wine/x86_64-unix/ntdll.so")
        .display()
        .to_string();
    let p = FakeProbe {
        images: vec![(4242, ntdll)],
        live: [(4242, "Game.exe".to_owned())].into(),
        cwds: vec![(4242, pfx.join("pfx/drive_c/windows").display().to_string())],
        macos: Err("must not be called with --leaks".into()),
        ..FakeProbe::default()
    };
    let mut i = inputs(&data, &logs, None);
    i.leaks_only = true;
    let r = run(&i, &p);
    assert_eq!(
        r.checks.iter().map(|c| c.id).collect::<Vec<_>>(),
        ["leaks", "staging"]
    );
    assert_eq!(r.leaks.len(), 1);
    assert_eq!(
        r.leaks[0].prefix.as_ref().map(|p| p.as_str()),
        Some("g-588430-aaaaaaaa")
    );
    assert_eq!(
        check(&r, "leaks").status,
        Status::Warn,
        "the CLI's --leaks exits 1 on it"
    );
    assert!(
        check(&r, "leaks")
            .message
            .contains("4242 Game.exe (g-588430-aaaaaaaa)")
    );
    assert_eq!(r.staging_leftovers, 1);
    assert_eq!(check(&r, "staging").status, Status::Warn);
    // A failed process probe fails the check: a leak gate must never pass on no data.
    let broken = FakeProbe {
        images: Vec::new(),
        ..p.clone()
    };
    struct NoLsof(FakeProbe);
    impl Probe for NoLsof {
        fn macos(&self) -> Result<crate::probe::MacInfo, String> {
            self.0.macos()
        }
        fn rosetta(&self) -> crate::rosetta::Verdict {
            self.0.rosetta()
        }
        fn fs_type(&self, p: &Path) -> Result<String, String> {
            self.0.fs_type(p)
        }
        fn free_bytes(&self, p: &Path) -> Result<u64, String> {
            self.0.free_bytes(p)
        }
        fn screen_locked(&self) -> Result<bool, String> {
            self.0.screen_locked()
        }
        fn displays(&self) -> Result<Vec<crate::probe::DisplayInfo>, String> {
            self.0.displays()
        }
        fn images(&self) -> Result<Vec<(u32, String)>, String> {
            Err("lsof timed out".into())
        }
        fn cwds(&self) -> Result<Vec<(u32, String)>, String> {
            self.0.cwds()
        }
        fn processes(&self) -> Result<std::collections::BTreeMap<u32, String>, String> {
            self.0.processes()
        }
        fn process_groups(&self) -> Result<std::collections::BTreeMap<u32, i32>, String> {
            self.0.process_groups()
        }
        fn floods(&self, d: std::time::Duration) -> Result<Vec<Flood>, String> {
            self.0.floods(d)
        }
    }
    let r2 = run(&i, &NoLsof(broken));
    assert_eq!(check(&r2, "leaks").status, Status::Fail);
    assert!(!r2.ok());
    // A live session on that prefix claims it.
    i.claims
        .prefixes
        .insert(PrefixId::new("g-588430-aaaaaaaa").unwrap());
    let r = run(&i, &p);
    assert!(r.leaks.is_empty());
    assert_eq!(check(&r, "leaks").status, Status::Ok);
}

use wtm_model::PrefixId;

#[test]
fn doctor_integrity_lanes_icd_and_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let logs = tmp.path().join("logs");
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let mut a = Artifacts::default();
    // Sikarugir without its dylib provider: the lane is not ready.
    install(
        &mut a,
        &data,
        "runtimes",
        "sikarugir-11.0_1-9909b486",
        "runtime/sikarugir-11.0_1",
    );
    std::fs::create_dir_all(data.join("prefixes/orphan/pfx")).unwrap();
    let base = || inputs(&data, &logs, Some(&catalog));
    let r = run(&with(base(), &a), &FakeProbe::default());
    assert_eq!(r.installed, 1);
    assert_eq!(check(&r, "lanes").status, Status::Fail);
    assert!(
        check(&r, "lanes")
            .message
            .contains("runtime/gcenx-wine-devel-11.21")
    );
    assert_eq!(check(&r, "artifacts").status, Status::Ok);
    // A tree the last verify found damaged warns, naming it.
    a.installed[0].broken = true;
    let r = run(&with(base(), &a), &FakeProbe::default());
    assert_eq!(check(&r, "artifacts").status, Status::Warn);
    assert!(
        check(&r, "artifacts")
            .message
            .contains("runtime/sikarugir-11.0_1")
    );
    a.installed[0].broken = false;
    // An unreadable store fails the check (and lists nothing).
    let mut i = base();
    i.artifacts = Some(Err("state.sqlite: database disk image is malformed".into()));
    let r = run(&i, &FakeProbe::default());
    assert_eq!(check(&r, "artifacts").status, Status::Fail);
    assert_eq!(r.installed, 0);
    let r = run(&with(base(), &a), &FakeProbe::default());
    assert_eq!(check(&r, "prefixes").status, Status::Warn);
    assert!(check(&r, "prefixes").message.contains("prefixes/orphan"));
    assert_eq!(check(&r, "moltenvk_icd").status, Status::Warn);
    assert_eq!(
        check(&r, "macos").status,
        Status::Warn,
        "no canary on this build yet"
    );
    // The provider and MoltenVK arrive; MoltenVK's ICD names a library that is missing, then present.
    install(
        &mut a,
        &data,
        "runtimes",
        "wine-devel-11.21-x",
        "runtime/gcenx-wine-devel-11.21",
    );
    let mvk = install(
        &mut a,
        &data,
        "renderers",
        "moltenvk-1.4.2-f9576",
        "renderer/moltenvk-1.4.2",
    );
    let icd = mvk.join("MoltenVK/MoltenVK/dynamic/dylib/macOS");
    std::fs::create_dir_all(&icd).unwrap();
    std::fs::write(
        icd.join("MoltenVK_icd.json"),
        r#"{"file_format_version":"1.0.0","ICD":{"library_path":"./libMoltenVK.dylib","api_version":"1.4.0"}}"#,
    )
    .unwrap();
    let r = run(&with(base(), &a), &FakeProbe::default());
    assert_eq!(
        check(&r, "lanes").status,
        Status::Ok,
        "{:?}",
        check(&r, "lanes")
    );
    assert_eq!(check(&r, "moltenvk_icd").status, Status::Fail);
    std::fs::write(icd.join("libMoltenVK.dylib"), b"").unwrap();
    let r = run(&with(base(), &a), &FakeProbe::default());
    assert_eq!(check(&r, "moltenvk_icd").status, Status::Ok);
    // A canary run on this build and this artifact set clears the macOS prompt.
    let stored = |set: &str, cases: Vec<crate::canary_store::StoredCase>| {
        crate::canary_store::record(
            &data,
            &crate::canary_store::StoredReport {
                schema: 1,
                macos_build: "25G83".into(),
                artifact_set: set.into(),
                runtime: "runtime/sikarugir-11.0_1".into(),
                unix_ms: 1,
                cases,
            },
        )
        .unwrap();
    };
    let on_set = |set: &str| {
        let mut i = with(base(), &a);
        i.artifact_set = Some(set.into());
        run(&i, &FakeProbe::default())
    };
    stored("set-1", Vec::new());
    let r = on_set("set-1");
    assert_eq!(
        check(&r, "macos").status,
        Status::Ok,
        "{:?}",
        check(&r, "macos")
    );
    // Without a store's set, the build alone decides (a root with no store).
    let r = run(&with(base(), &a), &FakeProbe::default());
    assert_eq!(check(&r, "macos").status, Status::Ok);
    // A runtime or renderer update (another installed set) prompts a new run.
    let r = on_set("set-2");
    assert_eq!(check(&r, "macos").status, Status::Warn);
    assert!(
        check(&r, "macos")
            .message
            .contains("installed artifacts changed"),
        "{:?}",
        check(&r, "macos")
    );
    // A run on this build and set with an unexpected verdict warns, naming the count.
    let case = |verdict: &str, expected: &str| crate::canary_store::StoredCase {
        id: format!("c-{verdict}-{expected}"),
        renderer: None,
        verdict: verdict.into(),
        expected: expected.into(),
        reason: String::new(),
        elapsed_ms: 1,
        leaks: 0,
        measured: Default::default(),
    };
    stored("set-2", vec![case("pass", "pass"), case("fail", "pass")]);
    let r = on_set("set-2");
    assert_eq!(check(&r, "macos").status, Status::Warn);
    assert!(
        check(&r, "macos")
            .message
            .contains("1 unexpected verdict(s) of 2"),
        "{:?}",
        check(&r, "macos")
    );
    stored("set-2", vec![case("pass", "pass"), case("fail", "fail")]);
    assert_eq!(check(&on_set("set-2"), "macos").status, Status::Ok);
    // The last sessions, newest first, from outcome.json.
    for (game, ts, outcome) in [
        (
            "d3d11tri",
            "0001793600000000-000",
            r#""outcome":"crash","exit_code":-1073741819"#,
        ),
        (
            "hello64",
            "0001793600009999-000",
            r#""outcome":"clean_exit","exit_code":0"#,
        ),
    ] {
        let d = logs.join("sessions").join(game).join(ts);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("outcome.json"),
            format!(
                r#"{{"schema":1,"session":"01JC0000000000000000000001","prefix":"s-x-12345678","plan_inputs_hash":"{}",{outcome},"focus":"cli","game_mode":"not_eligible","elapsed_ms":4000,"spawn_ms":100,"leaks":0}}"#,
                "0".repeat(64)
            ),
        )
        .unwrap();
    }
    let last = last_sessions(&logs, 5);
    assert_eq!(last.len(), 2, "{last:?}");
    assert_eq!(last[0].0, "hello64");
    let r = run(&with(base(), &a), &FakeProbe::default());
    let s = &check(&r, "sessions").message;
    assert!(s.starts_with("hello64: clean_exit"), "{s}");
    assert!(s.contains("d3d11tri: crash"), "{s}");
}

#[test]
fn doctor_reports_dev_lock_states() {
    let tmp = tempfile::tempdir().unwrap();
    let dev = tmp.path();
    let data = dev.join("home");
    let logs = data.join("logs");
    let mut i = inputs(&data, &logs, None);
    i.dev = Some(dev.to_path_buf());
    let r = run(&i, &FakeProbe::default());
    assert_eq!(check(&r, "locks").status, Status::Ok);
    assert!(check(&r, "locks").message.contains("wine.lock free"));
    // A lock whose owner pid is dead is stale.
    std::fs::create_dir(dev.join("wine.lock")).unwrap();
    std::fs::write(dev.join("wine.lock.owner"), "999999 1 /x\n").unwrap();
    let r = run(&i, &FakeProbe::default());
    assert_eq!(
        check(&r, "locks").status,
        Status::Warn,
        "{:?}",
        check(&r, "locks")
    );
    assert!(check(&r, "locks").message.contains("stale"));
}

#[test]
fn doctor_runs_on_this_mac() {
    // The real probes, a throwaway root: every check is answered (no assertion on the values).
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("d");
    let logs = tmp.path().join("l");
    let r = run(&inputs(&data, &logs, None), &crate::probe::SystemProbe);
    assert!(r.checks.len() >= 14, "{r:?}");
}

#[test]
fn doctor_reads_the_artifacts_from_the_store() {
    use wtm_model::{ArtifactRef, CatalogRev, Digest, Provenance, SourceStatus, Verification};
    use wtm_store::{Paths, Receipt, ReceiptSource, Store, TreeManifest};
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let store = Store::open(Paths::custom(&data)).unwrap();
    assert_eq!(Artifacts::from_store(&store).unwrap(), Artifacts::default());
    let r = ArtifactRef {
        id: "renderer/moltenvk-1.4.2".parse().unwrap(),
        version: "1.4.2".into(),
        sha256: Digest([7; 32]),
    };
    let staging = store.staging_dir().unwrap();
    let tree = staging.tree();
    std::fs::create_dir_all(tree.join("lib")).unwrap();
    std::fs::write(tree.join("lib/x"), b"x").unwrap();
    let m = TreeManifest::hash_tree(&tree, &|| false).unwrap();
    m.write(&tree).unwrap();
    let receipt = Receipt {
        schema: Receipt::SCHEMA,
        artifact: r.clone(),
        kind: r.id.kind(),
        installed_at: 1,
        catalog_rev: Some(CatalogRev::new("2026-11-02.2").unwrap()),
        source: ReceiptSource::ImportLocal,
        archive_size: 1,
        unix_arch: None,
        tree: m.summary(),
        provenance: Provenance {
            urls: vec!["https://example.invalid/m.tar.xz".into()],
            verification: Verification::UpstreamDigest,
            first_seen: None,
            licence: "Apache-2.0".into(),
            source: SourceStatus::Missing {
                note: "test".into(),
            },
            redistributable: false,
        },
        transform: None,
    };
    let installed = store.commit(&staging, &receipt).unwrap();
    staging.discard().unwrap();
    std::fs::create_dir_all(data.join("staging/01J0-leftover")).unwrap();
    let a = Artifacts::from_store(&store).unwrap();
    assert_eq!(a.staging, 1);
    assert_eq!(
        a.installed,
        [InstalledTree {
            id: r.id.clone(),
            dir: installed.dir.clone(),
            broken: false,
            manifest_sha256: Some(m.digest()),
        }]
    );
    let logs = tmp.path().join("logs");
    let mut i = inputs(&data, &logs, None);
    i.leaks_only = true;
    i.artifacts = Some(Ok(a.clone()));
    let rep = run(&i, &FakeProbe::default());
    assert_eq!((rep.installed, rep.staging_leftovers), (1, 1));
    assert_eq!(check(&rep, "staging").status, Status::Warn);

    // The fast integrity check (§18 "receipts vs trees"): the committed tree passes it.
    assert_eq!(fast_check(&a.installed[0]), None);
    i.leaks_only = false;
    let rep = run(&i, &FakeProbe::default());
    assert_eq!(check(&rep, "artifacts").status, Status::Ok, "{rep:?}");
    assert!(check(&rep, "artifacts").message.contains("fast check"));
    // A `tree.sha256` that is not the one the receipt names (another tree's) fails it, and so
    // does a missing one; the check names the tree. (The committed tree is read-only.)
    let mode = |p: &Path, m: u32| {
        let mut perm = std::fs::metadata(p).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perm, m);
        std::fs::set_permissions(p, perm).unwrap();
    };
    mode(&installed.dir, 0o755);
    let other = tmp.path().join("other");
    std::fs::create_dir_all(other.join("bin")).unwrap();
    std::fs::write(other.join("bin/y"), b"y").unwrap();
    TreeManifest::hash_tree(&other, &|| false)
        .unwrap()
        .write(&installed.dir)
        .unwrap();
    let why = fast_check(&a.installed[0]).expect("another tree's manifest fails the fast check");
    assert!(why.contains("not the manifest its receipt names"), "{why}");
    let rep = run(&i, &FakeProbe::default());
    let c = check(&rep, "artifacts");
    assert_eq!(c.status, Status::Warn, "{c:?}");
    assert!(c.message.contains("renderer/moltenvk-1.4.2"), "{c:?}");
    std::fs::remove_file(installed.dir.join(wtm_store::tree::MANIFEST)).unwrap();
    assert!(fast_check(&a.installed[0]).is_some());
}

/// WP-4.5.2 (G12): no message the app shows names a CLI command or `wineserver -k`; those go in
/// the CLI's hint.
fn assert_no_cli_command_in_messages(r: &Report) {
    for c in &r.checks {
        for banned in ["`jmac", "wineserver -k", "cargo xtask", "softwareupdate"] {
            assert!(!c.message.contains(banned), "{}: {:?}", c.id, c.message);
        }
        if let Some(h) = &c.hint {
            assert!(c.cli_text().ends_with(h.as_str()), "{c:?}");
            let message = c.message.trim_end_matches('.');
            assert!(c.cli_text().starts_with(message), "{c:?}");
            assert!(!c.cli_text().contains(".;"), "{c:?}");
        }
    }
}

/// Every id `run` reports is in [`CHECK_IDS`], in its order, and on a dev root every one of them
/// appears (`locks` needs `$DEV`); the failing and warning checks keep their CLI hints apart.
#[test]
fn doctor_check_ids_are_the_listed_ones_and_messages_name_no_command() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, logs, dev) = (
        tmp.path().join("d"),
        tmp.path().join("l"),
        tmp.path().join("dev"),
    );
    std::fs::create_dir_all(data.join("prefixes/orphan/pfx")).unwrap();
    std::fs::create_dir_all(&dev).unwrap();
    let catalog = wtm_catalog::compiled().unwrap().catalog().clone();
    let mut i = inputs(&data, &logs, Some(&catalog));
    i.dev = Some(dev.clone());
    i.artifacts = Some(Err("state.sqlite: database disk image is malformed".into()));
    let p = FakeProbe {
        rosetta: false,
        fs: "exfat".into(),
        free: 1 << 30,
        ..FakeProbe::default()
    };
    let r = run(&i, &p);
    let ids: Vec<&str> = r.checks.iter().map(|c| c.id).collect();
    assert_eq!(ids, CHECK_IDS, "{r:?}");
    assert_no_cli_command_in_messages(&r);
    for (id, hinted) in [
        ("rosetta", true),
        ("artifacts", true),
        ("prefixes", true),
        ("apfs", false),
        ("space", false),
    ] {
        assert_eq!(check(&r, id).hint.is_some(), hinted, "{:?}", check(&r, id));
    }
    // An empty root: `lanes` warns with the onboarding hint.
    let r = run(&inputs(&data, &logs, None), &FakeProbe::default());
    assert_no_cli_command_in_messages(&r);
    let catalog_run = run(&inputs(&data, &logs, Some(&catalog)), &FakeProbe::default());
    assert_eq!(check(&catalog_run, "lanes").status, Status::Warn);
    assert!(
        check(&catalog_run, "lanes")
            .cli_text()
            .contains("jmac artifacts import-local")
    );
    assert_no_cli_command_in_messages(&catalog_run);
}
