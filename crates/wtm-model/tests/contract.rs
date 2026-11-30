//! Contract tests for the cross-team types of ARCHITECTURE §4 (MILESTONES WP-0.2 task 2, M0 exit
//! criterion 6). One test per type: a full value, its frozen serde shape (insta) and round trip,
//! and the invariants other teams rely on.

mod common;

use common::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wtm_model::*;

/// JSON round trip that must be lossless.
fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(v: &T) {
    let json = serde_json::to_string(v).unwrap();
    let back: T = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {json}"));
    assert_eq!(&back, v, "{json}");
}

fn plan_inputs() -> PlanInputs {
    let rt = sikarugir();
    PlanInputs {
        kind: SessionKind::Game,
        game: Some(GameView {
            id: game_id(),
            slug: slug("Xonotic"),
            title: "Xonotic".into(),
            install: Some(Installation {
                platform: Platform::Windows,
                root: path(&format!("{}/library/xonotic", data())),
                entry: EntryPoint {
                    exe: rel("xonotic-x86_64.exe"),
                    args: vec![],
                    cwd: None,
                },
                fingerprint: BuildFingerprint {
                    steam_buildid: None,
                    exe_sha256: Some(digest(7)),
                    pe_stamp: Some(PeStamp {
                        time_date_stamp: 1_700_000_000,
                        size_of_image: 0x0040_0000,
                    }),
                },
                scan: None,
            }),
            drm: DrmKind::None,
            steam_appid: None,
        }),
        scan: Some(ApiProfile {
            apis: [GfxApi::OpenGl].into_iter().collect(),
            bitness: Some(Bitness::X64),
            engine: Some("darkplaces".into()),
            drm: Some(DrmKind::None),
            ..ApiProfile::default()
        }),
        config: EffectiveConfig::builtin_defaults(),
        catalog: catalog().view().unwrap(),
        installed: InstalledSet {
            runtimes: vec![rt.clone(), gcenx()],
            artifacts: vec![InstalledArtifact {
                artifact: catalog()
                    .artifact_ref(&ArtifactId::new("renderer/winemetalgl-3.7.0").unwrap())
                    .unwrap(),
                kind: ArtifactKind::Renderer,
                root: path(&format!(
                    "{}/artifacts/renderers/winemetalgl-3.7.0-7eaaf6d5",
                    data()
                )),
            }],
        },
        prefix: Some(game_prefix()),
        steam: None,
        template_report: None,
        host: host(),
        learned: None,
        learned_ran: vec![],
        cursor: FallbackCursor::default(),
        shim: Some(ShimRef {
            bundle: path(&format!("{}/shims/xonotic-{RT8}.app", data())),
            executable: path(&format!(
                "{}/shims/xonotic-{RT8}.app/Contents/MacOS/xonotic",
                data()
            )),
            // Pinned with the hashes of `contract_plan_inputs_hash_is_unchanged_by_m4_fields`: the id
            // from before the rename to jmac (WP-4.5.10), which the fixture keeps.
            bundle_id: "io.github.dsgallups.wintomac.lib.xonotic".into(),
        }),
        options: LaunchOptions::default(),
    }
}

#[test]
fn contract_plan_inputs() {
    let inputs = plan_inputs();
    round_trip(&inputs);
    // Deterministic serialisation is what makes `inputs_hash` meaningful: two independently built
    // equal inputs give the same bytes (no map-order or address dependence), and so does a value
    // read back from those bytes (a reloaded `plan.json` hashes like the original).
    let a = serde_json::to_vec(&inputs).unwrap();
    let b = serde_json::to_vec(&plan_inputs()).unwrap();
    assert_eq!(a, b, "independently built inputs serialise differently");
    let reread: PlanInputs = serde_json::from_slice(&a).unwrap();
    assert_eq!(serde_json::to_vec(&reread).unwrap(), a);
    // The top-level contract: exactly these inputs, nothing else (`plan()` reads no I/O).
    let v = serde_json::to_value(&inputs).unwrap();
    let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "catalog",
            "config",
            "cursor",
            "game",
            "host",
            "installed",
            "kind",
            "learned",
            "prefix",
            "scan",
            "shim",
            "steam",
            "template_report"
        ]
    );
    assert!(
        inputs
            .installed
            .runtime(&inputs.prefix.as_ref().unwrap().meta.runtime.id)
            .is_some()
    );
    // `options` (contract-changes WP-1.3b item 4) is serialised only when set, so a plain
    // launch's bytes, and its `inputs_hash`, are what they were before the field existed.
    let mut diag = plan_inputs();
    diag.options = LaunchOptions {
        diagnostics: true,
        loaddll: true,
        bench_hud_log: false,
        frame_stats: false,
    };
    round_trip(&diag);
    let v = serde_json::to_value(&diag).unwrap();
    assert_eq!(
        v["options"],
        serde_json::json!({ "diagnostics": true, "loaddll": true, "bench_hud_log": false })
    );
    assert_ne!(serde_json::to_vec(&diag).unwrap(), a);
    let partial: LaunchOptions = serde_json::from_str(r#"{"diagnostics":true}"#).unwrap();
    assert!(partial.diagnostics && !partial.loaddll && !partial.bench_hud_log);
    assert!(!partial.frame_stats);
}

/// sha256 of the JSON bytes, as `wtm_plan::inputs_hash` computes it.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// M4 contracts field rule 1: every M4 field `PlanInputs` reaches (A3 `NativeFeel` seams, A5
/// `LearnKey.renderer_digest`, A6 `learned_ran`, A7 `frame_stats`, A11 `AppliedState.winetricks`)
/// is left out while unset, so a plain launch's `inputs_hash`, and a diagnostics launch's, are
/// the ones these inputs hashed to before M4 (pinned on `int/m3`, f648ad1: fix/m3-small changed
/// the fixture's display to its point size plus `pixel_width`/`pixel_height`, so the d74685a pins
/// moved at the int/m4 merge). Update the pins only when the fixture itself changes, never for a
/// new field.
#[test]
fn contract_plan_inputs_hash_is_unchanged_by_m4_fields() {
    let plain = serde_json::to_vec(&plan_inputs()).unwrap();
    assert_eq!(
        sha256_hex(&plain),
        "e539e843013e772a3521a947f706f4f286f2e9c76b3bd422a65bfb8f0f3eb4e7"
    );
    let mut diag = plan_inputs();
    diag.options.diagnostics = true;
    diag.options.loaddll = true;
    assert_eq!(
        sha256_hex(&serde_json::to_vec(&diag).unwrap()),
        "03cad6496fcf4576220ac1887661e92dbe2fcade54f712b3a7ab2804220395fe"
    );
    let text = String::from_utf8(plain).unwrap();
    for key in [
        "learned_ran",
        "frame_stats",
        "renderer_digest",
        "cursor_clipping",
        "capture_displays",
        "keep_desktop_resolution",
        "\"hdr\"",
        "avoid_notch",
        "\"winetricks\":[",
    ] {
        assert!(!text.contains(key), "{key} is serialised while unset");
    }

    // Set, each field is serialised, round-trips and changes the hash.
    let mut m4 = plan_inputs();
    let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
    m4.learned_ran = vec![dxvk.clone()];
    m4.options.frame_stats = true;
    m4.config.native_feel.cursor_clipping = Effective::new(
        Some(true),
        Layer::User,
        Origin::new("overrides.toml", "input.cursor_clipping"),
    );
    m4.learned = Some(LearnedWinner {
        key: LearnKey {
            game: game_id(),
            fingerprint: BuildFingerprint::default(),
            runtime: digest(3),
            renderer: RendererId::new("d3dmetal").unwrap(),
            vulkan_driver: None,
            recipe_rev: None,
            renderer_digest: Some(digest(4)),
        },
        wins: 2,
    });
    m4.prefix
        .as_mut()
        .unwrap()
        .meta
        .applied
        .winetricks
        .insert("vcrun2019".into());
    round_trip(&m4);
    let v = serde_json::to_value(&m4).unwrap();
    assert_eq!(v["learned_ran"], serde_json::json!(["dxvk-macos-1.10.3"]));
    assert_eq!(v["options"]["frame_stats"], serde_json::json!(true));
    assert_eq!(
        v["config"]["native_feel"]["cursor_clipping"]["value"],
        serde_json::json!(true)
    );
    assert_eq!(
        v["learned"]["key"]["renderer_digest"],
        serde_json::to_value(digest(4)).unwrap()
    );
    assert_eq!(
        v["prefix"]["meta"]["applied"]["winetricks"],
        serde_json::json!(["vcrun2019"])
    );
    assert_ne!(
        sha256_hex(&serde_json::to_vec(&m4).unwrap()),
        sha256_hex(&serde_json::to_vec(&plan_inputs()).unwrap())
    );
}

/// M4 contracts A12: `inputs.json` holds the inputs verbatim, so re-reading it gives the same
/// bytes and therefore the same `inputs_hash` as the plan.
#[test]
fn contract_recorded_inputs() {
    let rec = RecordedInputs::new(plan_inputs());
    assert_eq!(rec.schema, 1);
    assert_eq!(RecordedInputs::FILE, "inputs.json");
    round_trip(&rec);
    let bytes = serde_json::to_vec(&rec).unwrap();
    let back: RecordedInputs = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        serde_json::to_vec(&back.inputs).unwrap(),
        serde_json::to_vec(&plan_inputs()).unwrap()
    );
    let v = serde_json::to_value(&rec).unwrap();
    let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["inputs", "schema"]);
    let extra = serde_json::to_string(&rec)
        .unwrap()
        .replacen('{', r#"{"redacted":true,"#, 1);
    assert!(serde_json::from_str::<RecordedInputs>(&extra).is_err());
}

#[test]
fn contract_prefix_op() {
    let ops = vec![
        PrefixOp::Link(DllLink {
            name: DllName::new("ddraw").unwrap(),
            arch: Bitness::X86,
            target: path(&format!(
                "{}/artifacts/renderers/cnc-ddraw-7.1.0.0-0b13ab89/ddraw.dll",
                data()
            )),
            target_sha256: Some(digest(1)),
        }),
        PrefixOp::Unlink {
            name: DllName::new("d3d12").unwrap(),
            arch: Bitness::X64,
        },
        PrefixOp::Registry(RegOp {
            hive: Hive::User,
            key: "Software\\Wine\\Mac Driver".into(),
            value: "RetinaMode".into(),
            data: Some(RegData::Sz("y".into())),
        }),
        PrefixOp::Registry(RegOp {
            hive: Hive::User,
            key: "Control Panel\\Desktop".into(),
            value: "LogPixels".into(),
            data: None,
        }),
        PrefixOp::File(FileEdit {
            path: "%USERPROFILE%/AppData/LocalLow/Bethesda/FalloutShelter/settings.ini".into(),
            format: FileFormat::Ini,
            section: Some("Display".into()),
            key: "Fullscreen".into(),
            value: Some("0".into()),
        }),
        PrefixOp::Drive {
            letter: DriveLetter::D,
            target: Some(path("/Volumes/Games/xonotic")),
        },
        PrefixOp::Drive {
            letter: DriveLetter::Z,
            target: None,
        },
        PrefixOp::UserDirs {
            policy: UserDirPolicy::LinkedToHome {
                which: vec![UserDir::Documents],
            },
        },
        PrefixOp::Redist(redist_step()),
        PrefixOp::Seed(SeedFile {
            path: RelPath::new("drive_c/windows/syswow64/ddraw.ini").unwrap(),
            template: path(&format!(
                "{}/artifacts/renderers/cnc-ddraw-7.1.0.0-0b13ab89/ddraw.ini",
                data()
            )),
            section: "ddraw".into(),
            set: [
                ("windowed", "true"),
                ("fullscreen", "true"),
                ("maintas", "true"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        }),
    ];
    round_trip(&ops);
    insta::assert_json_snapshot!("prefix_ops", ops);
    // Ops persist inside wintomac-prefix.toml (AppliedState): TOML must carry every variant.
    let mut meta = game_prefix().meta;
    meta.applied.ops = ops.clone();
    let text = toml::to_string(&meta).unwrap();
    let back: PrefixMeta = toml::from_str(&text).unwrap();
    assert_eq!(back.applied.ops, ops);
}

fn redist_step() -> RedistStep {
    RedistStep {
        id: "vcrun2022-x64".into(),
        exe: DosPath::new("D:\\_CommonRedist\\vcredist\\2022\\VC_redist.x64.exe").unwrap(),
        args: vec!["/install".into(), "/quiet".into(), "/norestart".into()],
        done_if: vec![RegCheck {
            hive: Hive::System,
            key: "Software\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x64".into(),
            value: "Installed".into(),
            expect: RegExpect::Equals(RegData::Dword(1)),
        }],
        deadline: Millis::from_secs(300),
    }
}

#[test]
fn contract_redist_step() {
    let step = redist_step();
    round_trip(&step);
    insta::assert_json_snapshot!("redist_step", step);
}

#[test]
fn contract_installed_runtime() {
    let rt = sikarugir();
    let root = rt.root.as_str().to_owned();
    assert!(
        root.ends_with("/artifacts/runtimes/sikarugir-11.0_1-67e29fb3"),
        "{root}"
    );
    assert_eq!(
        rt.loader.as_str(),
        format!("{root}/wswine.bundle/lib/wine/x86_64-unix/wine")
    );
    assert_eq!(
        rt.ntdll.as_str(),
        format!("{root}/wswine.bundle/lib/wine/x86_64-unix/ntdll.so")
    );
    assert_eq!(
        rt.wineserver.as_str(),
        format!("{root}/wswine.bundle/bin/wineserver")
    );
    assert_eq!(rt.bin_dir().as_str(), format!("{root}/wswine.bundle/bin"));
    assert_eq!(rt.base_env.get("SikarugirAppWine11"), Some("1"));
    assert!(matches!(
        rt.base_env.entry("SikarugirAppWine11").unwrap().source,
        EnvSource::Runtime { .. }
    ));
    round_trip(&rt);
    insta::assert_json_snapshot!("installed_runtime_sikarugir", rt);
}

#[test]
fn contract_resolved_requirements() {
    let rt = sikarugir();
    let r = &rt.requires.0[0];
    assert_eq!(r.env, "DYLD_FALLBACK_LIBRARY_PATH");
    assert_eq!(r.must_reach, ["wine", "wineserver"]);
    // `<provider lib>`, then each `extra_subpaths` entry in order, then `append` (ARCHITECTURE
    // §4/§11.3, CCR-0R.2-1): the provider's GStreamer sits second, before `/usr/lib`.
    let lib = format!(
        "{}/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib",
        data()
    );
    assert_eq!(
        r.value,
        format!("{lib}:{lib}/GStreamer.framework/Libraries:/usr/lib")
    );
    assert_eq!(r.path.as_str(), lib);
    assert_eq!(
        r.extra_paths
            .iter()
            .map(UnixPath::as_str)
            .collect::<Vec<_>>(),
        [format!("{lib}/GStreamer.framework/Libraries")]
    );
    // The same order reaches every process of the prefix (wine and wineserver share PrefixEnv).
    let env = PrefixEnv::new(&game_prefix(), &rt, &rt.requires).unwrap();
    assert_eq!(
        env.get("DYLD_FALLBACK_LIBRARY_PATH"),
        Some(r.value.as_str())
    );
    // A catalog requirement without the field resolves exactly as before.
    let mut plain = runtime_spec("runtime/sikarugir-11.0_1").requires[0].clone();
    plain.extra_subpaths.clear();
    let provider = gcenx();
    assert_eq!(
        plain.resolve(&provider.root).value,
        format!("{lib}:/usr/lib")
    );
    assert!(plain.resolve(&provider.root).extra_paths.is_empty());
    // Transparent: a JSON array of requirements.
    let v = serde_json::to_value(&rt.requires).unwrap();
    assert!(v.is_array());
    round_trip(&rt.requires);
}

#[test]
fn contract_wine_tool() {
    let tools = vec![
        WineTool::Wineboot(WinebootMode::Init),
        WineTool::Wineboot(WinebootMode::Update),
        WineTool::Reg(RegCmd::Import {
            file: DosPath::new("C:\\windows\\temp\\wintomac-x.reg").unwrap(),
        }),
        WineTool::Reg(RegCmd::Query {
            hive: Hive::User,
            key: "Software\\Valve\\Steam\\ActiveProcess".into(),
            value: Some("ActiveUser".into()),
        }),
        WineTool::Winetricks(vec!["vcrun2022".into()]),
        WineTool::Taskkill("FalloutShelter.exe".into()),
        WineTool::Cmd(vec!["exit".into()]),
        WineTool::Exe {
            program: DosPath::new("C:\\windows\\system32\\notepad.exe").unwrap(),
            args: vec!["/?".into()],
        },
    ];
    round_trip(&tools);
    insta::assert_json_snapshot!("wine_tools", tools);
    let argv: Vec<Vec<String>> = tools.iter().map(WineTool::argv).collect();
    insta::assert_json_snapshot!("wine_tool_argv", argv);
}

#[test]
fn contract_prefix_handle() {
    let prefix = game_prefix();
    let rt = sikarugir();
    let env = PrefixEnv::new(&prefix, &rt, &rt.requires).unwrap();

    // The order and content every process in the prefix gets (§11.3).
    let keys: Vec<&str> = env.as_env_set().iter().map(|e| e.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "PATH",
            "WINEPREFIX",
            "WINESERVER",
            "WINEDEBUG",
            "WINEDLLOVERRIDES",
            "WINEMSYNC",
            "SikarugirAppWine11",
            "DYLD_FALLBACK_LIBRARY_PATH"
        ]
    );
    assert_eq!(env.get("WINEPREFIX"), Some(prefix.pfx.as_str()));
    assert_eq!(env.get("WINESERVER"), Some(rt.wineserver.as_str()));
    assert_eq!(
        env.get("WINEDLLOVERRIDES"),
        Some("winedbg.exe,winemenubuilder.exe=d")
    );
    assert_eq!(
        env.get("DYLD_FALLBACK_LIBRARY_PATH"),
        Some(rt.requires.0[0].value.as_str())
    );
    insta::assert_snapshot!(
        "prefix_env_lines",
        env.as_env_set().redacted_lines().join("\n")
    );

    let handle = PrefixHandle::new(&prefix, env.clone()).unwrap();
    assert_eq!(handle.id(), &prefix.meta.id);
    assert_eq!(handle.pfx(), &prefix.pfx);
    assert_eq!(handle.env().sync(), SyncMode::Msync);

    // A handle cannot pair a prefix with another prefix's environment.
    let mut other = game_prefix();
    other.meta.id = PrefixId::scratch("other", RT8).unwrap();
    other = InstalledPrefix::at(
        other.meta,
        path(&format!("{}/prefixes/s-other-{RT8}", data())),
    );
    assert!(matches!(
        PrefixHandle::new(&other, env.clone()),
        Err(PrefixEnvError::HandleMismatch { .. })
    ));

    // msync only on a lane that has it; a server-sync prefix carries no WINEMSYNC.
    let gcenx = gcenx();
    let msync_on_gcenx =
        InstalledPrefix::at(prefix_meta(&gcenx, SyncMode::Msync), prefix.dir.clone());
    assert!(matches!(
        PrefixEnv::new(&msync_on_gcenx, &gcenx, &gcenx.requires),
        Err(PrefixEnvError::MsyncUnsupported { .. })
    ));
    let server = InstalledPrefix::at(prefix_meta(&gcenx, SyncMode::Server), prefix.dir.clone());
    let senv = PrefixEnv::new(&server, &gcenx, &gcenx.requires).unwrap();
    assert_eq!(senv.get("WINEMSYNC"), None);

    // The prefix is bound to one runtime build, and the dylib provider must be resolved.
    assert!(matches!(
        PrefixEnv::new(&prefix, &gcenx, &gcenx.requires),
        Err(PrefixEnvError::RuntimeMismatch { .. })
    ));
    assert!(matches!(
        PrefixEnv::new(&prefix, &rt, &ResolvedRequirements::default()),
        Err(PrefixEnvError::MissingRequirement { .. })
    ));

    // A lane quirk or a requirement may not carry a prefix-locked key: `env = { WINEMSYNC = "0" }`
    // on an msync prefix would otherwise give `sync() == Msync` with WINEMSYNC=0.
    for (key, value) in [
        ("WINEMSYNC", "0"),
        ("WINEPREFIX", "/elsewhere/pfx"),
        ("WINESERVER", "/other/wineserver"),
    ] {
        let mut spec = rt.spec.clone();
        spec.quirks.push(EnvQuirk::set(key, value));
        let quirky =
            InstalledRuntime::from_root(spec, rt.root.clone(), rt.requires.clone()).unwrap();
        assert!(
            matches!(
                PrefixEnv::new(&prefix, &quirky, &quirky.requires),
                Err(PrefixEnvError::LockedByRuntime { key: k, .. }) if k == key
            ),
            "{key}"
        );
    }
    let mut requires = rt.requires.clone();
    requires.0[0].env = "WINEPREFIX".into();
    assert!(matches!(
        PrefixEnv::new(&prefix, &rt, &requires),
        Err(PrefixEnvError::LockedByRuntime { .. })
    ));
}

#[test]
fn contract_prefix_env_compose_keeps_the_msync_invariant() {
    let prefix = game_prefix();
    let rt = sikarugir();
    let env = PrefixEnv::new(&prefix, &rt, &rt.requires).unwrap();
    let r = EnvSource::Renderer {
        renderer: RendererId::new("dxmt-0.80").unwrap(),
    };

    let mut extra = EnvSet::new();
    extra
        .set("WINEDLLPATH_DXMT", "/r/dxmt/v0.80", r.clone())
        .unwrap();
    extra
        .set("WINEDEBUG", "err+all,fixme-all", EnvSource::Diagnostics)
        .unwrap();
    let full = env.compose(&session(), &extra).unwrap();
    assert_eq!(&full.to_envp()[..2], ["HOME=/Users/test", "USER=test"]);
    assert_eq!(
        full.get("WINEDEBUG"),
        Some("err+all,fixme-all"),
        "per-process keys may change"
    );
    assert_eq!(full.get("WINEMSYNC"), Some("1"));
    assert!(full.check_exec(rt.loader.as_path()).is_ok());
    assert!(
        full.check_exec(std::path::Path::new("/usr/bin/env"))
            .is_err(),
        "SIP guard armed"
    );

    for (key, value) in [
        ("WINEMSYNC", "0"),
        ("WINEPREFIX", "/elsewhere/pfx"),
        ("WINESERVER", "/other/wineserver"),
    ] {
        let mut bad = EnvSet::new();
        bad.set(key, value, r.clone()).unwrap();
        assert!(
            matches!(env.compose(&session(), &bad), Err(EnvError::Locked { .. })),
            "{key}"
        );
    }
    // Restating the prefix's own value is fine.
    let mut same = EnvSet::new();
    same.set("WINEMSYNC", "1", r.clone()).unwrap();
    assert!(env.compose(&session(), &same).is_ok());

    // D3DMetal may prepend to the provider path, never replace it (§8.4).
    let base = env.get("DYLD_FALLBACK_LIBRARY_PATH").unwrap().to_owned();
    let mut d3dm = EnvSet::new();
    d3dm.set(
        "DYLD_FALLBACK_LIBRARY_PATH",
        format!("/imp/redist/lib/external:{base}"),
        r.clone(),
    )
    .unwrap();
    assert!(env.compose(&session(), &d3dm).is_ok());
    let mut drop = EnvSet::new();
    drop.set("DYLD_FALLBACK_LIBRARY_PATH", "/imp/redist/lib/external", r)
        .unwrap();
    assert!(matches!(
        env.compose(&session(), &drop),
        Err(EnvError::DroppedPrefixValue { .. })
    ));

    // A renderer's or recipe's WINEDLLOVERRIDES merges onto the prefix's: `winedbg.exe=d`
    // (WineDbg turns crashes into hangs) and `winemenubuilder.exe=d` always stay (§11.3).
    let mut ov = EnvSet::new();
    ov.set(
        "WINEDLLOVERRIDES",
        "d3d11,dxgi=b;ddraw=n,b",
        EnvSource::Plan,
    )
    .unwrap();
    let full = env.compose(&session(), &ov).unwrap();
    assert_eq!(
        full.get("WINEDLLOVERRIDES"),
        Some("d3d11,dxgi=b;ddraw=n,b;winedbg.exe,winemenubuilder.exe=d")
    );
    // Restating a base override is fine; changing one, or a value that does not parse, is not.
    let mut same = EnvSet::new();
    same.set(
        "WINEDLLOVERRIDES",
        "mscoree,mshtml=;winedbg.exe=d",
        EnvSource::Plan,
    )
    .unwrap();
    assert_eq!(
        env.compose(&session(), &same)
            .unwrap()
            .get("WINEDLLOVERRIDES"),
        Some("mscoree,mshtml,winedbg.exe,winemenubuilder.exe=d")
    );
    let mut dbg = EnvSet::new();
    dbg.set("WINEDLLOVERRIDES", "winedbg.exe=b", EnvSource::Plan)
        .unwrap();
    assert!(matches!(
        env.compose(&session(), &dbg),
        Err(EnvError::DllOverrideLocked { .. })
    ));
    let mut junk = EnvSet::new();
    junk.set("WINEDLLOVERRIDES", "d3d11", EnvSource::Plan)
        .unwrap();
    assert!(matches!(
        env.compose(&session(), &junk),
        Err(EnvError::BadDllOverrides { .. })
    ));

    // A server-sync prefix may not gain WINEMSYNC later.
    let gcenx = gcenx();
    let server = InstalledPrefix::at(prefix_meta(&gcenx, SyncMode::Server), prefix.dir.clone());
    let senv = PrefixEnv::new(&server, &gcenx, &gcenx.requires).unwrap();
    let mut msync = EnvSet::new();
    msync.set("WINEMSYNC", "1", EnvSource::Plan).unwrap();
    assert!(matches!(
        senv.compose(&session(), &msync),
        Err(EnvError::Locked { .. })
    ));
}

#[test]
fn contract_tool_output() {
    let out = ToolOutput {
        code: 0,
        log: path(&format!("{}/logs/tools/wineboot-u.log", data())),
        elapsed: Millis(5_700),
        timed_out: false,
    };
    round_trip(&out);
    insta::assert_json_snapshot!("tool_output", out);
}

fn process_spec() -> ProcessSpec {
    let mut extra = EnvSet::new();
    extra
        .set("LC_ALL", "en_US.UTF-8", EnvSource::Steam)
        .unwrap();
    ProcessSpec {
        prefix: PrefixId::steam("1a2b3c4d", RT8).unwrap(),
        program: Program {
            exe: DosPath::new(STEAM_EXE_DOS).unwrap(),
            args: vec![
                "-silent".into(),
                "-cef-disable-gpu".into(),
                "-cef-disable-gpu-compositing".into(),
                "-no-cef-sandbox".into(),
            ],
            cwd: None,
        },
        extra_env: extra,
        launch_model: LaunchModel::DirectShim {
            bundle: path(&format!("{}/shims/steam-client-{RT8}.app", data())),
        },
        class: ProcClass::Steam,
        qos: Qos::UserInitiated,
        log: path(&format!("{}/logs/steam-client.log", data())),
        ready: ReadyProbe::steam_active_user(),
        ready_deadline: Millis::from_secs(60),
    }
}

#[test]
fn contract_process_spec() {
    let spec = process_spec();
    round_trip(&spec);
    insta::assert_json_snapshot!("process_spec_steam_client", spec);
    // Never `-cef-enable-debugging` on a user's machine (CLAUDE.md hard rule 1).
    assert!(
        !spec
            .program
            .args
            .iter()
            .any(|a| a == "-cef-enable-debugging")
    );
}

#[test]
fn contract_started_process() {
    let p = StartedProcess {
        pid: 4242,
        pgid: 4242,
        start_time: 1_793_578_287_000_000,
        wineserver: ProcRef {
            pid: 4200,
            start_time: 1_793_578_286_500_000,
        },
        log: path(&format!(
            "{}/logs/sessions/xonotic/20261101-221500/wine.log",
            data()
        )),
    };
    round_trip(&p);
    insta::assert_json_snapshot!("started_process", p);
}

#[test]
fn contract_session_io() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let io = SessionIo {
        dir: path(&format!("{}/logs/sessions/xonotic/20261101-221500", data())),
        events: Arc::new(move |e: CoreEvent| s2.lock().unwrap().push(e)),
        cancel: CancellationToken::new(),
    };
    let copy = io.clone();
    copy.events.emit(CoreEvent::Notice(Notice {
        level: NoticeLevel::Info,
        code: NoticeCode::ShaderWarmup,
        message: "First launch may stutter while shaders compile".into(),
    }));
    assert_eq!(seen.lock().unwrap().len(), 1, "clones share the event sink");
    io.cancel.cancel();
    assert!(
        copy.cancel.is_cancelled(),
        "clones share the cancellation token"
    );
    assert!(format!("{io:?}").contains("cancelled: true"));
}

#[test]
fn contract_steam_needs_and_cloud_policy() {
    let needs = SteamNeeds {
        appid: 588430,
        gate: true,
        launch: SteamLaunch::Direct,
        cloud: CloudPolicy::ViaApi,
    };
    round_trip(&needs);
    insta::assert_json_snapshot!("steam_needs", needs);
    let all = [
        CloudPolicy::ViaApi,
        CloudPolicy::ViaApplaunch,
        CloudPolicy::NotSynced,
    ];
    insta::assert_json_snapshot!("cloud_policies", all);
}

#[test]
fn contract_deadlines() {
    let d = Deadlines::default();
    round_trip(&d);
    insta::assert_json_snapshot!("deadlines_default", d);
}

#[test]
fn contract_icon_image() {
    let icon = IconImage::new(2, 2, vec![255; 16]).unwrap();
    assert_eq!((icon.width, icon.height), (2, 2));
    assert_eq!(icon.pixel(1, 1), Some([255; 4]));
    assert!(IconImage::new(4, 4, vec![0; 63]).is_err());
    assert!(IconImage::new(IconImage::MAX_EDGE + 1, 1, vec![]).is_err());
    // In-process only: a decoded icon is Clone + Send so it can cross tasks to wtm-shim.
    fn send<T: Send + Sync + Clone>(_: &T) {}
    send(&icon);
}

#[test]
fn contract_depot_request() {
    let r = DepotRequest {
        appid: 588430,
        platform: Platform::Windows,
        arch: CpuArch::X86_64,
        dest: path(&format!(
            "{}/steam/library/steamapps/common/Fallout Shelter",
            data()
        )),
        dlc: vec![1_000_001, 1_000_002],
        language: "english".into(),
        branch: Some("beta".into()),
        manifest_only: false,
    };
    round_trip(&r);
    let v = serde_json::to_value(&r).unwrap();
    for key in ["dlc", "language", "branch"] {
        assert!(v.get(key).is_some(), "{key}");
    }
    insta::assert_json_snapshot!("depot_request", r);
}

#[test]
fn contract_focus_state() {
    let all = [
        FocusState::Frontmost,
        FocusState::UserActiveElsewhere,
        FocusState::ScreenLocked,
        FocusState::Cli,
    ];
    let keys: Vec<_> = all.iter().map(|f| f.key()).collect();
    assert_eq!(
        keys,
        ["frontmost", "user-active-elsewhere", "locked", "cli"],
        "the §19 focus= values"
    );
    round_trip(&all.to_vec());
    insta::assert_json_snapshot!("focus_states", all);
}

#[test]
fn contract_session_kind_export() {
    let kinds = vec![
        SessionKind::Game,
        SessionKind::SteamClient,
        SessionKind::Tool(WineTool::Wineboot(WinebootMode::Update)),
        SessionKind::Canary(CanaryId::new("d3d11tri-x64-dxmt-0.80").unwrap()),
        SessionKind::Export(ExportMode::Standalone),
        SessionKind::Export(ExportMode::Linked),
    ];
    round_trip(&kinds);
    insta::assert_json_snapshot!("session_kinds", kinds);
}

#[test]
fn contract_job_kinds() {
    let rt = sikarugir().spec.artifact;
    let pfx = PrefixId::game("xonotic", RT8).unwrap();
    let kinds = vec![
        JobKind::InstallArtifact(rt.id.clone()),
        JobKind::ImportLocal(path(
            "/Users/test/Library/Application Support/wintomac-dev/downloads",
        )),
        JobKind::BuildTemplate(rt.clone()),
        JobKind::MigratePrefix(
            pfx.clone(),
            MigrationKind::InPlaceUpgrade { to: rt.clone() },
        ),
        JobKind::SteamInstall(588430),
        JobKind::SteamAdopt(path("/Volumes/Games/SteamLibrary")),
        JobKind::InstallRedists(game_id()),
        JobKind::SteamProvisionClient,
        JobKind::SteamRepairClient { rebuild: true },
        JobKind::ResetPrefix(pfx.clone(), ResetKind::KeepSaves),
        JobKind::MigrateSaves {
            from: pfx.clone(),
            to: PrefixId::steam("1a2b3c4d", RT8).unwrap(),
        },
        JobKind::Export(
            game_id(),
            ExportRequest {
                mode: Some(ExportMode::Standalone),
                include_game_files: true,
                dest: None,
                d3dmetal_this_mac: false,
            },
        ),
        JobKind::Onboard,
        JobKind::RunCanaries(CanaryScope::Matrix {
            runtime: Some(rt.id.clone()),
            renderer: None,
        }),
        JobKind::BuildDiagBundle(DiagScope::Game { game: game_id() }),
        JobKind::Bench(BenchSpec {
            target: BenchTarget::Suite {
                suite: "no-account".into(),
            },
            runs: 3,
        }),
        JobKind::StoragePurge(PurgeSpec {
            targets: vec![PurgeTarget::Archives, PurgeTarget::Logs],
        }),
        JobKind::Uninstall(UninstallSpec {
            keep_games: true,
            keep_exports: true,
        }),
        JobKind::SnapshotPrefix(pfx.clone()),
        JobKind::RollbackPrefix(pfx.clone(), "20261102T090001Z".into()),
        JobKind::DeletePrefix {
            prefix: pfx.clone(),
            keep_saves: true,
        },
        JobKind::CreateScratchPrefix {
            name: "dxdiag".into(),
            runtime: Some(rt.id.clone()),
        },
        JobKind::RemoveGame {
            game: game_id(),
            delete_files: false,
        },
        JobKind::RunInstaller(path("/Users/test/Downloads/gog_setup.exe")),
        JobKind::SteamUninstall {
            appid: 588430,
            delete_files: true,
        },
        JobKind::RepairExport("io.github.dsgallups.jmac.game.xonotic".into()),
        JobKind::VerifyAll,
    ];
    round_trip(&kinds);
    insta::assert_json_snapshot!("job_kinds", kinds);
    // Only jobs that free space skip the space estimate (§5 "Storage").
    let no_estimate: Vec<_> = kinds
        .iter()
        .filter(|k| !k.writes())
        .map(|k| format!("{:?}", k.tag()))
        .collect();
    assert_eq!(
        no_estimate,
        [
            "StoragePurge",
            "Uninstall",
            "DeletePrefix",
            "RemoveGame",
            "SteamUninstall",
            "VerifyAll"
        ]
    );
    // Every tag is distinct (a set, so non-adjacent duplicates count too).
    let tags: std::collections::BTreeSet<_> =
        kinds.iter().map(|k| format!("{:?}", k.tag())).collect();
    assert_eq!(tags.len(), kinds.len(), "duplicate tags in {tags:?}");
}

#[test]
fn contract_outcome_needs_launcher() {
    let o = Outcome::NeedsLauncher {
        launcher: "ea-app".into(),
    };
    assert_eq!(o.key(), "needs_launcher");
    round_trip(&o);
    insta::assert_json_snapshot!("outcome_needs_launcher", o);
}

// ---------------------------------------------------------------------------------------------
// seam traits: implementable, object safe, Send + Sync, and usable through Arc<dyn …>

#[derive(Default)]
struct FakeHost {
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl WineExec for FakeHost {
    async fn run_tool(
        &self,
        prefix: &PrefixHandle,
        tool: WineTool,
        deadline: Duration,
    ) -> Result<ToolOutput, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{} {}", prefix.id(), tool.label()));
        Ok(ToolOutput {
            code: 0,
            log: prefix.pfx().clone(),
            elapsed: Millis::from(deadline / 10),
            timed_out: false,
        })
    }
}

#[async_trait]
impl PrefixProcesses for FakeHost {
    async fn attach(
        &self,
        prefix: &InstalledPrefix,
        runtime: &InstalledRuntime,
    ) -> Result<PrefixHandle, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("attach {}", prefix.meta.id));
        Ok(PrefixHandle::new(
            prefix,
            PrefixEnv::new(prefix, runtime, &runtime.requires)?,
        )?)
    }
    async fn ensure_server(
        &self,
        prefix: &PrefixId,
        linger: Linger,
    ) -> Result<PrefixHandle, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("wineserver -f {}", linger.arg()));
        let p = game_prefix();
        if &p.meta.id != prefix {
            return Err(CoreError::not_found(format!("no prefix {prefix}")));
        }
        let rt = sikarugir();
        Ok(PrefixHandle::new(
            &p,
            PrefixEnv::new(&p, &rt, &rt.requires)?,
        )?)
    }
    async fn spawn(&self, spec: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
        if io.cancel.is_cancelled() {
            return Err(CoreError::cancelled());
        }
        Ok(StartedProcess {
            pid: 1,
            pgid: 1,
            start_time: 1,
            wineserver: ProcRef {
                pid: 2,
                start_time: 2,
            },
            log: spec.log,
        })
    }
    async fn reg_import(&self, _prefix: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
        if ops.iter().all(|o| matches!(o, PrefixOp::Registry(_))) {
            Ok(())
        } else {
            Err(CoreError::invalid_input(
                "reg_import takes registry ops only",
            ))
        }
    }
    async fn stop(&self, _p: &PrefixId, _t: StopTarget, mode: StopMode) -> Result<(), CoreError> {
        self.calls.lock().unwrap().push(format!("stop {mode:?}"));
        Ok(())
    }
}

struct FakeUpdates(Option<ReleaseInfo>);

#[async_trait]
impl UpdateSource for FakeUpdates {
    async fn latest(&self, channel: ReleaseChannel) -> Result<Option<ReleaseInfo>, CoreError> {
        Ok(self.0.clone().filter(|r| r.channel == channel))
    }
}

#[test]
fn contract_prefix_processes_seam() {
    let host: Arc<dyn PrefixProcesses> = Arc::new(FakeHost::default());
    let id = game_prefix().meta.id;
    let handle = block_on(host.ensure_server(&id, Linger::GAME)).unwrap();
    let out = block_on(host.run_tool(
        &handle,
        WineTool::Wineboot(WinebootMode::Update),
        Duration::from_secs(180),
    ))
    .unwrap();
    assert_eq!(out.elapsed, Millis(18_000));
    // A PrefixProcesses is usable wherever only WineExec is needed.
    let exec: Arc<dyn WineExec> = Arc::new(FakeHost::default());
    assert!(
        block_on(exec.run_tool(
            &handle,
            WineTool::Cmd(vec!["exit".into()]),
            Duration::from_secs(1)
        ))
        .is_ok()
    );

    let io = SessionIo {
        dir: path("/tmp/s"),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    assert!(block_on(host.spawn(process_spec(), &io)).is_ok());
    io.cancel.cancel();
    assert!(
        block_on(host.spawn(process_spec(), &io))
            .unwrap_err()
            .is_cancellation()
    );
    let reg = PrefixOp::Registry(RegOp {
        hive: Hive::User,
        key: "Software\\Wine".into(),
        value: "x".into(),
        data: None,
    });
    assert!(block_on(host.reg_import(&id, &[reg])).is_ok());
    assert!(
        block_on(host.reg_import(
            &id,
            &[PrefixOp::Drive {
                letter: DriveLetter::Z,
                target: None
            }]
        ))
        .is_err()
    );
    assert!(block_on(host.stop(&id, StopTarget::GameClass, StopMode::Graceful)).is_ok());
    let missing = PrefixId::scratch("nope", RT8).unwrap();
    assert_eq!(
        block_on(host.ensure_server(&missing, Linger::WARM))
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

#[test]
fn contract_update_source_seam() {
    let release = ReleaseInfo {
        version: "0.2.0".into(),
        channel: ReleaseChannel::Stable,
        url: "https://example.invalid/releases/0.2.0".into(),
        notes: "Fixes".into(),
        published: "2026-12-01".into(),
    };
    let none: Arc<dyn UpdateSource> = Arc::new(FakeUpdates(None));
    assert_eq!(block_on(none.latest(ReleaseChannel::Stable)).unwrap(), None);
    let some: Arc<dyn UpdateSource> = Arc::new(FakeUpdates(Some(release.clone())));
    assert_eq!(
        block_on(some.latest(ReleaseChannel::Stable)).unwrap(),
        Some(release)
    );
    assert_eq!(
        block_on(some.latest(ReleaseChannel::Candidate)).unwrap(),
        None
    );
}

/// Every seam is object safe and thread safe (compile-time check).
#[test]
fn contract_every_seam_is_a_send_sync_trait_object() {
    fn assert_dyn<T: ?Sized + Send + Sync>() {}
    assert_dyn::<dyn RuntimeProvider>();
    assert_dyn::<dyn WineExec>();
    assert_dyn::<dyn PrefixProcesses>();
    assert_dyn::<dyn LaunchModelDriver>();
    assert_dyn::<dyn SteamAuth>();
    assert_dyn::<dyn LibraryProvider>();
    assert_dyn::<dyn SteamDownloader>();
    assert_dyn::<dyn SteamClientHost>();
    assert_dyn::<dyn SecretStore>();
    assert_dyn::<dyn CatalogSource>();
    assert_dyn::<dyn UpdateSource>();
    assert_dyn::<dyn LinuxRunner>();
    assert_dyn::<dyn EventSink>();
    assert_dyn::<dyn ProgressObserver>();
    fn assert_send<T: Send + Sync + Clone>() {}
    assert_send::<JobCx>();
    assert_send::<SessionIo>();
    assert_send::<PrefixHandle>();
}
