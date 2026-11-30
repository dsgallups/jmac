//! Catalog types (ARCHITECTURE §6, MILESTONES WP-0.2 task 6): every file parses with
//! `deny_unknown_fields`, the conversions to domain types hold, and `Catalog::validate` catches the
//! cross-file mistakes WP-0.5's `build.rs` must refuse.

mod common;

use common::*;
use wtm_model::catalog::*;
use wtm_model::*;

#[test]
fn fixture_catalog_is_valid() {
    let problems = catalog().validate();
    assert!(problems.is_empty(), "{problems:#?}");
}

/// `[defaults]` in `runtimes.toml` (§9.4, §23): optional, `scoped` when absent, closed.
#[test]
fn runtimes_defaults_are_optional_and_closed() {
    let read = |text: &str| toml::from_str::<RuntimesFile>(text);
    assert_eq!(
        read("schema = 1\n").unwrap().defaults.drives,
        DrivePolicyPref::Scoped
    );
    assert_eq!(
        read("schema = 1\n[defaults]\n").unwrap().defaults.drives,
        DrivePolicyPref::Scoped
    );
    assert_eq!(
        read("schema = 1\n[defaults]\ndrives = \"open\"\n")
            .unwrap()
            .defaults
            .drives,
        DrivePolicyPref::Open
    );
    assert!(read("schema = 1\n[defaults]\ndrives = \"none\"\n").is_err());
    assert!(read("schema = 1\n[defaults]\ndrivez = \"open\"\n").is_err());
}

#[test]
fn every_file_is_listed_once() {
    let mut files = Catalog::FILES.to_vec();
    files.sort_unstable();
    files.dedup();
    assert_eq!(files.len(), Catalog::FILES.len());
    assert!(Catalog::FILES.contains(&"winetricks.toml"));
    for f in Catalog::FILES {
        assert!(!fixture(f).is_empty(), "{f}");
    }
}

#[test]
fn unknown_fields_are_rejected_in_every_file() {
    // A typo at the top level of each file.
    fn reject<T: serde::de::DeserializeOwned>(name: &str) {
        let text = format!("typo_key = 1\n{}", fixture(name));
        assert!(
            toml::from_str::<T>(&text).is_err(),
            "{name} accepted an unknown key"
        );
    }
    reject::<RuntimesFile>("runtimes.toml");
    reject::<RenderersFile>("renderers.toml");
    reject::<SelectionFile>("selection.toml");
    reject::<SignaturesFile>("signatures.toml");
    reject::<SteamFile>("steam.toml");
    reject::<ComponentsFile>("components.toml");
    reject::<TestgamesFile>("testgames.toml");
    reject::<MacosFile>("macos.toml");
    reject::<LaunchersFile>("launchers.toml");
    reject::<RedistsFile>("redists.toml");
    reject::<WinetricksFile>("winetricks.toml");

    // And nested: inside a runtime's caps, a renderer's strategy, a chain step, a steam section.
    for (name, from, to) in [
        (
            "runtimes.toml",
            "msync = true\n",
            "msync = true\nmsinc = true\n",
        ),
        (
            "renderers.toml",
            "kind = \"env-only\"",
            "kind = \"env-only\", dirr = \"x\"",
        ),
        (
            "selection.toml",
            "requires_import = true",
            "requires_import = true, requires_imprt = 1",
        ),
        (
            "steam.toml",
            "drives = \"open\"",
            "drives = \"open\"\nzdrive = true",
        ),
        (
            "signatures.toml",
            "class = \"drm\"",
            "class = \"drm\"\nclas = \"drm\"",
        ),
    ] {
        let text = fixture(name).replacen(from, to, 1);
        assert_ne!(text, fixture(name), "{name}: pattern {from:?} not found");
        let ok = match name {
            "runtimes.toml" => toml::from_str::<RuntimesFile>(&text).is_ok(),
            "renderers.toml" => toml::from_str::<RenderersFile>(&text).is_ok(),
            "selection.toml" => toml::from_str::<SelectionFile>(&text).is_ok(),
            "steam.toml" => toml::from_str::<SteamFile>(&text).is_ok(),
            _ => toml::from_str::<SignaturesFile>(&text).is_ok(),
        };
        assert!(!ok, "{name} accepted a nested unknown key");
    }
}

#[test]
fn malformed_values_are_rejected() {
    for (from, to) in [
        // sha256 must be 64 lowercase hex digits
        ("67e29fb3d74f", "67E29FB3D74F"),
        // ids are validated
        ("id = \"runtime/sikarugir-11.0_1\"", "id = \"sikarugir\""),
        // relative paths may not climb out
        (
            "subpath = \"Wine Devel.app",
            "subpath = \"../Wine Devel.app",
        ),
        // versions parse
        ("min_macos = \"26.0\"", "min_macos = \"twenty-six\""),
    ] {
        let text = fixture("runtimes.toml").replacen(from, to, 1);
        assert!(
            toml::from_str::<RuntimesFile>(&text).is_err(),
            "accepted {to:?}"
        );
    }
}

/// The int/m0 ARCHITECTURE §6 excerpt parses as written: `extra_subpaths` on the provider
/// requirement and `caps.gstreamer = true` as a TOML boolean (CCR-0R.2-1).
#[test]
fn architecture_section_6_runtime_excerpt_parses() {
    let excerpt = r#"
schema = 1
[[runtime]]
id = "runtime/sikarugir-11.0_1"
version = "11.0_1"
lane = "cx"
flavor = { kind = "crossover-derived", cx = "26" }
translator = { kind = "rosetta2" }
unix_arch = "x86_64"
min_macos = "15.0"
archive = { format = "tar.xz", size = 167322744, sha256 = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e", urls = ["https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz"], verification = "upstream-digest" }
layout = { root = "wswine.bundle", bin = "bin", loader = "lib/wine/x86_64-unix/wine", ntdll = "lib/wine/x86_64-unix/ntdll.so", wineserver = "bin/wineserver", lib_wine = "lib/wine" }
env = { SikarugirAppWine11 = "1" }
vulkan = { hosting = "loader", icd_required = true }
caps = { msync = true, cx_prepend_vars = ["DXMT","DXVK","D9VK","D3DMETAL","CNCD"], macdrv_functions = true,
         winebus = ["sdl2","iohid"], gl_core_requires_forward_compat = true, gstreamer = true,
         self_contained = false, wow64_wined3d_stable = true }
[[runtime.requires]]
role = "dylib-provider"; artifact = "runtime/gcenx-wine-devel-11.21"
subpath = "Wine Devel.app/Contents/Resources/wine/lib"
extra_subpaths = ["Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries"]   # winegstreamer's libgst* [M WP-0R.2]
env = "DYLD_FALLBACK_LIBRARY_PATH"; append = ["/usr/lib"]; must_reach = ["wine", "wineserver"]
[runtime.provenance]
licence = "LGPL-2.1-or-later"; redistributable = false
source = { status = "missing", note = "corresponding source not located" }
"#;
    // §6 puts several keys on one line with `; ` for brevity, which no TOML version allows; split
    // them. The multi-line inline `caps` table is TOML 1.1, which the workspace's toml reads.
    let text = excerpt.replace("; ", "\n");
    let file: RuntimesFile = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let rt = &file.runtimes[0];
    assert_eq!(rt.caps.gstreamer, Tri::Yes);
    assert_eq!(
        rt.requires[0].extra_subpaths,
        [rel(
            "Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries"
        )]
    );
    // And it agrees with the fixture's Sikarugir entry on both points.
    let fixture = runtime_spec("runtime/sikarugir-11.0_1");
    assert_eq!(fixture.caps.gstreamer, rt.caps.gstreamer);
    assert_eq!(fixture.requires, rt.requires);
}

#[test]
fn runtime_entries_become_specs() {
    let sik = runtime_spec("runtime/sikarugir-11.0_1");
    assert_eq!(sik.lane, LaneId::cx());
    assert_eq!(sik.quirks, vec![EnvQuirk::set("SikarugirAppWine11", "1")]);
    assert_eq!(
        sik.requires[0].artifact.as_str(),
        "runtime/gcenx-wine-devel-11.21"
    );
    assert!(sik.caps.cx_prepend_vars.contains(&CxVar::D3dmetal));
    assert!(!sik.provenance.redistributable);
    assert!(!sik.provenance.shareable());
    assert_eq!(
        sik.provenance.urls,
        [
            "https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz"
        ]
    );
    insta::assert_json_snapshot!("runtime_spec_sikarugir", sik);

    let dm = runtime_spec("runtime/dappermint-winecx-gptk-4.8.1");
    assert_eq!(dm.min_macos, MacVersion::new(26, 0, 0));
    assert_eq!(dm.vulkan, VulkanHosting::DirectMoltenVk {});
}

#[test]
fn renderer_entries_resolve_their_artifacts() {
    let c = catalog();
    let specs = c.renderer_specs().unwrap();
    let dxmt = specs.iter().find(|r| r.id.as_str() == "dxmt-0.80").unwrap();
    assert_eq!(
        dxmt.artifact.as_ref().unwrap().sha256.to_hex(),
        "8f260e36b5739e68f3bad613381441385c4dc7b85b78ba8de653d5a6a264529d"
    );
    assert_eq!(
        dxmt.dll_overrides.to_wine_string(),
        "d3d10core,d3d11,dxgi=b"
    );
    let wined3d = specs
        .iter()
        .find(|r| r.id.as_str() == "wined3d-vk")
        .unwrap();
    assert!(wined3d.artifact.is_none());

    // Strategy per lane (§2: four install strategies chosen by lane caps).
    let sik = runtime_spec("runtime/sikarugir-11.0_1");
    let gcenx = runtime_spec("runtime/gcenx-wine-devel-11.21");
    let dm = runtime_spec("runtime/dappermint-winecx-gptk-4.8.1");
    assert!(matches!(
        dxmt.strategy_for(&sik.lane, &sik.caps),
        Some(InstallStrategy::EnvPrepend {
            var: CxVar::Dxmt,
            ..
        })
    ));
    assert!(dxmt.strategy_for(&gcenx.lane, &gcenx.caps).is_none());
    assert!(
        !dxmt.needs.satisfied_by(&gcenx.lane, &gcenx.caps),
        "DXMT needs macdrv_functions"
    );
    let d3dm = specs.iter().find(|r| r.id.as_str() == "d3dmetal").unwrap();
    assert!(matches!(
        d3dm.strategy_for(&dm.lane, &dm.caps),
        Some(InstallStrategy::RuntimeClone { .. })
    ));

    let view = c.view().unwrap();
    assert_eq!(view.rev.as_str(), "2026-11-01.1");
    assert_eq!(view.renderers.len(), specs.len());
}

#[test]
fn onboarding_set_is_the_eight_artifacts() {
    let mut set: Vec<String> = catalog()
        .onboarding_set()
        .into_iter()
        .map(String::from)
        .collect();
    set.sort();
    assert_eq!(
        set,
        [
            "renderer/cnc-ddraw-7.1.0.0",
            "renderer/dxmt-0.80",
            "renderer/dxvk-macos-1.10.3-20230507",
            "renderer/dxvk-macos-1.10.3-repack-builtin",
            "renderer/moltenvk-1.4.2",
            "renderer/winemetalgl-3.7.0",
            "runtime/gcenx-wine-devel-11.21",
            "runtime/sikarugir-11.0_1",
        ]
    );
}

#[test]
fn selection_rows_and_chain_steps() {
    let sel: SelectionFile = parse("selection.toml");
    let d3d11_x86 = sel.row(GfxApi::D3d11, Bitness::X86).unwrap();
    assert_eq!(d3d11_x86.chain.len(), 2);
    let d3d9 = sel.row(GfxApi::D3d9, Bitness::X86).unwrap();
    assert!(
        d3d9.bitness.is_none(),
        "falls back to the bitness-agnostic row"
    );
    let d3d12 = sel.row(GfxApi::D3d12, Bitness::X64).unwrap();
    assert_eq!(
        d3d12.chain[0],
        ChainStep::Renderer {
            id: RendererId::new("d3dmetal").unwrap(),
            vulkan_driver: None,
            requires_import: true
        }
    );
    assert_eq!(
        d3d12.chain[2],
        ChainStep::EngineSwitch { to: GfxApi::D3d11 }
    );
    assert_eq!(d3d12.chain[3], ChainStep::Api { api: GfxApi::D3d11 });
}

#[test]
fn signatures_classify_drm_before_renderer() {
    let sigs: SignaturesFile = parse("signatures.toml");
    let line = "[S_API FAIL] SteamAPI_Init() failed; then: Failed to initialize DXVK";
    let hit = sigs.first_match(LogSource::WineLog, line).unwrap();
    assert_eq!(
        hit.class,
        SignatureClass::Drm,
        "DRM is ruled out before a renderer advance"
    );
    let hit = sigs
        .first_match(LogSource::WineLog, "err: Failed to initialize DXVK")
        .unwrap();
    assert_eq!(hit.id.as_str(), "dxvk-init-failed");
    assert!(
        sigs.first_match(LogSource::SteamConnection, "Failed to initialize DXVK")
            .is_none()
    );
    let hit = sigs
        .first_match(
            LogSource::WineLog,
            "No space left on device, Failed to initialize DXVK",
        )
        .unwrap();
    assert_eq!(
        hit.class,
        SignatureClass::DiskFull,
        "disk full is never a renderer failure"
    );
}

#[test]
fn macos_known_broken_lookup() {
    let m: MacosFile = parse("macos.toml");
    let dm = ArtifactId::new("runtime/dappermint-winecx-gptk-4.8.1").unwrap();
    assert!(m.broken(&dm, "24G5000").is_some());
    assert!(m.broken(&dm, "25G1009").is_none());
}

#[test]
fn steam_section_and_redists() {
    let s: SteamFile = parse("steam.toml");
    assert_eq!(
        s.client.policy(),
        SteamClientPolicy::Pinned { build: 1792618285 }
    );
    assert_eq!(s.downloader.default, DownloaderKind::Steamroom);
    assert_eq!(s.steam_prefix.drives, DrivePolicyPref::Open);
    assert!(s.builds.iter().any(|b| b.build == 1791918634 && !b.live));
    let r: RedistsFile = parse("redists.toml");
    assert_eq!(
        r.redists[0].done_if[0].expect,
        RegExpect::Equals(RegData::Dword(1))
    );
}

/// The M4 catalog fields (contracts A13): each is optional, so the M3 files parse unchanged, and
/// each parses when written.
#[test]
fn m4_catalog_fields() {
    // Defaults: the fixture files carry none of them.
    let s: SteamFile = parse("steam.toml");
    assert!(s.handoff.is_none());
    let w: WinetricksFile = parse("winetricks.toml");
    assert!(w.verbs.is_empty());
    let c = catalog();
    assert!(c.components.components.iter().all(|a| !a.build_input));
    assert!(c.redists.redists.iter().all(|r| r.winetricks.is_none()));

    let steam = format!(
        "{}\n[handoff]\nnative_steam_bundle_id = \"com.valvesoftware.steam\"\nsteamac_bundle_id = \"es.fxgam.steamac\"\n",
        fixture("steam.toml")
    );
    let s: SteamFile = toml::from_str(&steam).unwrap();
    let h = s.handoff.unwrap();
    assert_eq!(h.native_steam_bundle_id, "com.valvesoftware.steam");
    assert_eq!(h.steamac_bundle_id.as_deref(), Some("es.fxgam.steamac"));
    assert!(
        toml::from_str::<SteamFile>(&steam.replace("steamac_bundle_id", "steamac_url")).is_err()
    );

    let w: WinetricksFile = toml::from_str(
        "schema = 1\n[[verb]]\nverb = \"vcrun2019\"\nmacos_tested = true\npayloads = [\"component/steamsetup-20240520\"]\n[[verb]]\nverb = \"corefonts\"\n",
    )
    .unwrap();
    assert_eq!(w.verbs.len(), 2);
    assert!(w.verb("vcrun2019").unwrap().macos_tested);
    assert!(!w.verb("corefonts").unwrap().macos_tested);
    assert!(w.verb("dotnet48").is_none());

    let l: LaunchersFile = toml::from_str(
        "schema = 1\n[[launcher]]\nid = \"ubisoft-connect\"\nname = \"Ubisoft Connect\"\nfile_names = [\"upc_r2_loader64.dll\"]\nnot_if_pics_args = [\"-upc_ucs_mode\"]\ninstallers = [\"UplayInstaller.exe\"]\nbadge = \"Needs Ubisoft Connect\"\nexplanation = \"x\"\n",
    )
    .unwrap();
    let ubi = &l.launchers[0];
    assert_eq!(ubi.file_names, ["upc_r2_loader64.dll"]);
    assert_eq!(ubi.not_if_pics_args, ["-upc_ucs_mode"]);
    assert_eq!(ubi.installers, ["UplayInstaller.exe"]);
    assert!(ubi.files.is_empty() && ubi.pics_keys.is_empty());

    let t: TestgamesFile = toml::from_str(
        "schema = 1\n[[game]]\nid = \"xonotic\"\ntitle = \"Xonotic\"\nartifacts = []\nentry = \"xonotic.exe\"\napi = \"opengl\"\nbitness = \"x64\"\nsuites = [\"no-account\"]\n[game.benchmark]\nargs = [\"+timedemo\", \"bench\"]\nmin_frames = 600\ntimeout_s = 300\nsetup = [[\"cmd\", \"/c\", \"copy\"]]\nreader = { kind = \"darkplaces-log\", file = \"data/benchmark.log\" }\n",
    )
    .unwrap();
    let g = &t.games[0];
    assert_eq!(g.suites, ["no-account"]);
    let b = g.benchmark.as_ref().unwrap();
    assert_eq!(
        b.setup,
        [vec!["cmd".to_owned(), "/c".into(), "copy".into()]]
    );
    let r = b.reader.as_ref().unwrap();
    assert_eq!(r.kind, ResultsReaderKind::DarkplacesLog);
    assert_eq!(r.file.as_deref(), Some("data/benchmark.log"));
    for (kind, text) in [
        (ResultsReaderKind::GodotJson, "\"godot-json\""),
        (ResultsReaderKind::DarkplacesLog, "\"darkplaces-log\""),
        (ResultsReaderKind::TimedemoConsole, "\"timedemo-console\""),
        (ResultsReaderKind::HudOnly, "\"hud-only\""),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), text);
    }
}

/// A benchmark's added files (decision 15 (a)): optional, a relative path each (absolute and
/// `..` paths are refused by the type), no other key; a spec without them serialises as before.
#[test]
fn a_benchmark_may_add_text_files_to_its_game_directory() {
    let game = |bench: &str| {
        format!(
            "schema = 1\n[[game]]\nid = \"g\"\ntitle = \"G\"\nartifacts = []\nentry = \"g.exe\"\napi = \"vulkan\"\nbitness = \"x64\"\n[game.benchmark]\nargs = []\nmin_frames = 600\ntimeout_s = 240\n{bench}"
        )
    };
    let t: TestgamesFile = toml::from_str(&game(
        "files = [{ path = \"benchmarks/wintomac/a.gd\", text = \"extends x\\n\" }]\n",
    ))
    .unwrap();
    let b = t.games[0].benchmark.as_ref().unwrap();
    assert_eq!(b.files.len(), 1);
    assert_eq!(b.files[0].path.as_str(), "benchmarks/wintomac/a.gd");
    assert_eq!(b.files[0].text, "extends x\n");
    let json = serde_json::to_value(b).unwrap();
    assert_eq!(json["files"][0]["path"], "benchmarks/wintomac/a.gd");
    let none: TestgamesFile = toml::from_str(&game("")).unwrap();
    let b = none.games[0].benchmark.as_ref().unwrap();
    assert!(b.files.is_empty());
    assert!(serde_json::to_value(b).unwrap().get("files").is_none());
    for bad in [
        "files = [{ path = \"/abs.gd\", text = \"\" }]\n",
        "files = [{ path = \"../up.gd\", text = \"\" }]\n",
        "files = [{ path = \"a/./b.gd\", text = \"\" }]\n",
        "files = [{ path = \"a.gd\" }]\n",
        "files = [{ path = \"a.gd\", text = \"\", mode = 1 }]\n",
    ] {
        assert!(
            toml::from_str::<TestgamesFile>(&game(bad)).is_err(),
            "{bad}"
        );
    }
}

/// Each mutation must produce exactly the expected finding.
#[test]
fn validation_catches_cross_file_mistakes() {
    fn expect(mutate: impl FnOnce(&mut Catalog), needle: &str) {
        let mut c = catalog();
        mutate(&mut c);
        let problems = c.validate();
        assert!(
            problems.iter().any(|p| p.to_string().contains(needle)),
            "expected a problem containing {needle:?}, got {problems:#?}"
        );
    }
    expect(
        |c| {
            c.runtimes
                .runtimes
                .retain(|r| !r.id.as_str().starts_with("runtime/gcenx"))
        },
        "requires runtime/gcenx-wine-devel-11.21, which is not a catalog runtime",
    );
    expect(
        |c| c.runtimes.runtimes[0].provenance.redistributable = true,
        "redistributable = true needs published source",
    );
    expect(
        |c| c.renderers.artifacts[2].archive.first_seen = None,
        "tofu verification needs first_seen",
    );
    expect(
        |c| c.components.components[0].archive.urls = vec!["http://example.com/x".into()],
        "URL is not https",
    );
    expect(|c| c.selection.schema = 2, "schema: is 2");
    expect(|c| c.winetricks.schema = 2, "winetricks.toml: schema: is 2");
    expect(
        |c| {
            c.winetricks.verbs.push(WinetricksVerb {
                verb: "vcrun2019".into(),
                macos_tested: true,
                payloads: vec![ArtifactId::new("component/vc-redist-x64").unwrap()],
            })
        },
        "payload component/vc-redist-x64 is not a components.toml artifact",
    );
    expect(
        |c| {
            c.winetricks.verbs.push(WinetricksVerb {
                verb: "dd".into(),
                macos_tested: false,
                payloads: vec![ArtifactId::new("component/depotdownloader-3.4.0").unwrap()],
            })
        },
        "payload component/depotdownloader-3.4.0 is not format = \"file\"",
    );
    expect(
        |c| {
            let v = WinetricksVerb {
                verb: "corefonts".into(),
                macos_tested: false,
                payloads: vec![],
            };
            c.winetricks.verbs.extend([v.clone(), v]);
        },
        "winetricks.toml: corefonts: duplicate id",
    );
    expect(
        |c| {
            c.winetricks.verbs.push(WinetricksVerb {
                verb: "rm -rf".into(),
                macos_tested: false,
                payloads: vec![],
            })
        },
        "a verb is [A-Za-z0-9_-]+",
    );
    expect(
        |c| c.redists.redists[0].winetricks = Some("vcrun2022".into()),
        "winetricks verb vcrun2022 is not in winetricks.toml",
    );
    expect(
        |c| {
            let a = &mut c.components.components[0];
            a.build_input = true;
            a.onboarding = true;
        },
        "a build input is never installed, so it cannot be part of onboarding",
    );
    expect(
        |c| c.steam.client.build = 1,
        "pinned build 1 has no [[client_build]]",
    );
    expect(
        |c| {
            c.steam
                .client
                .cef_flags
                .push("-cef-enable-debugging".into())
        },
        "-cef-enable-debugging",
    );
    expect(
        |c| {
            c.selection.rows[2].chain.push(ChainStep::Renderer {
                id: RendererId::new("vkd3d-proton-macos-4.8").unwrap(),
                vulkan_driver: None,
                requires_import: false,
            })
        },
        "is experimental and may not be in a default chain",
    );
    expect(
        |c| {
            c.selection.rows[0].chain.push(ChainStep::Renderer {
                id: RendererId::new("nope").unwrap(),
                vulkan_driver: None,
                requires_import: false,
            })
        },
        "unknown renderer nope",
    );
    expect(
        |c| {
            let dup = c.renderers.artifacts[0].clone();
            c.renderers.artifacts.push(dup);
        },
        "duplicate artifact id",
    );
    expect(
        |c| {
            let r = c
                .renderers
                .renderers
                .iter_mut()
                .find(|r| r.id.as_str() == "wined3d-vk")
                .unwrap();
            r.vulkan_driver = Some(VulkanDriverReq {
                candidates: vec![RendererId::new("dxmt-0.80").unwrap()],
            });
        },
        "dxmt-0.80 is not a vulkan-driver",
    );
    expect(
        |c| {
            c.renderers.renderers[0]
                .signatures
                .push(SignatureId::new("no-such-sig").unwrap())
        },
        "unknown signature no-such-sig",
    );
    expect(
        |c| {
            c.renderers.renderers[0].artifact = Some(ArtifactId::new("renderer/ghost-1.0").unwrap())
        },
        "artifact renderer/ghost-1.0 is not declared",
    );
    expect(
        |c| c.steam.components.setup = ArtifactId::new("renderer/dxmt-0.80").unwrap(),
        "is not a components.toml artifact",
    );
    // A testgames.toml artifact has a `component/` id too, but is not a Steam component.
    expect(
        |c| {
            let mut game = c.components.components[0].clone();
            game.id = ArtifactId::new("component/xonotic-0.8.6").unwrap();
            c.testgames.artifacts.push(game.clone());
            c.steam.components.depotdownloader = game.id;
        },
        "steam.toml: depotdownloader: component/xonotic-0.8.6 is not a components.toml artifact",
    );
    // Hard rule 2: D3DMetal is imported, never downloaded, whatever the verification says.
    expect(
        |c| {
            let d3dm = c
                .renderers
                .renderers
                .iter_mut()
                .find(|r| r.id.as_str() == "d3dmetal")
                .unwrap();
            d3dm.artifact = Some(ArtifactId::new("renderer/dxmt-0.80").unwrap());
        },
        "renderers.toml: d3dmetal: imported renderers are never downloaded and name no artifact",
    );
    // The prefix alone sets WINEPREFIX/WINESERVER/WINEMSYNC (the msync invariant).
    expect(
        |c| {
            c.runtimes.runtimes[0]
                .env
                .insert("WINEMSYNC".into(), "0".into());
        },
        "env WINEMSYNC is fixed by the prefix, not the lane",
    );
    expect(
        |c| c.runtimes.runtimes[0].requires[0].env = "WINESERVER".into(),
        "requirement env WINESERVER is fixed by the prefix",
    );
    expect(
        |c| {
            c.renderers.renderers[0]
                .env
                .push(EnvQuirk::set("WINEPREFIX", "/x"))
        },
        "env WINEPREFIX is fixed by the prefix",
    );
    expect(
        |c| {
            let req = &mut c.runtimes.runtimes[0].requires[0];
            req.extra_subpaths.push(req.subpath.clone());
        },
        "lists Wine Devel.app/Contents/Resources/wine/lib twice",
    );
    expect(
        |c| c.components.components[0].id = ArtifactId::new("runtime/steamsetup").unwrap(),
        "must be a component/ artifact",
    );
    expect(
        |c| {
            let dup = c.redists.redists[0].clone();
            c.redists.redists.push(dup);
        },
        "duplicate id",
    );
    // A link's config file becomes INI lines in the prefix (`PrefixOp::Seed`).
    let config = |section: &str, key: &str, value: &str, file: &str| {
        let (section, key, value) = (section.to_owned(), key.to_owned(), value.to_owned());
        let file = RelPath::new(file).unwrap();
        move |c: &mut Catalog| {
            let r = c
                .renderers
                .renderers
                .iter_mut()
                .find(|r| r.id.as_str() == "cnc-ddraw-7.1.0.0")
                .unwrap();
            let InstallStrategy::PrefixLink { links, .. } = &mut r.strategies[0].strategy else {
                panic!("cnc-ddraw links its DLL");
            };
            links[0].config = Some(LinkConfigSpec {
                file,
                section,
                set: [(key, value)].into(),
            });
        }
    };
    expect(
        config("ddraw", "windowed=x", "true", "ddraw.ini"),
        "config key \"windowed=x\" is not a plain name",
    );
    expect(
        config("[ddraw]", "windowed", "true", "ddraw.ini"),
        "config section \"[ddraw]\" is not a plain name",
    );
    expect(
        config("ddraw", "windowed", "true\r\nrenderer=gdi", "ddraw.ini"),
        "is not one trimmed line",
    );
    expect(
        config("ddraw", "windowed", "true", "ddraw.dll"),
        "its config file is the DLL",
    );
    let mut c = catalog();
    config("ddraw", "windowed", "true", "ddraw.ini")(&mut c);
    assert!(c.validate().is_empty(), "{:#?}", c.validate());
    // renderer_specs() refuses an unresolvable artifact instead of treating it as a builtin.
    let mut c = catalog();
    c.renderers.renderers[0].artifact = Some(ArtifactId::new("renderer/ghost-1.0").unwrap());
    assert!(c.renderer_specs().is_err());
}

#[test]
fn catalog_round_trips_through_json() {
    let c = catalog();
    let json = serde_json::to_string(&c).unwrap();
    let back: Catalog = serde_json::from_str(&json).unwrap();
    assert_eq!(back, c);
    let blob = CatalogBlob {
        rev: c.rev.clone(),
        files: Catalog::FILES
            .iter()
            .map(|f| ((*f).to_owned(), fixture(f)))
            .collect(),
        signature: None,
    };
    let back: CatalogBlob = serde_json::from_str(&serde_json::to_string(&blob).unwrap()).unwrap();
    assert_eq!(back, blob);
}
