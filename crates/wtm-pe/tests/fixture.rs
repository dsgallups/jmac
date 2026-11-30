//! The checked-in scan fixture (`tests/fixtures/scanfix/`, rebuilt by its `build.sh`): every
//! reader of the scan on one real mingw-built image, x64 and x86.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wtm_model::catalog::{LauncherEntry, RedistEntry};
use wtm_model::{Bitness, DrmKind, GfxApi, Millis};
use wtm_pe::{
    FileIndex, Machine, ScanCatalog, ScanOptions, WalkLimits, parse_pe, parse_pe_links,
    read_pe_file, scan,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/scanfix")
        .join(name)
}

fn apis(list: &[GfxApi]) -> BTreeSet<GfxApi> {
    list.iter().copied().collect()
}

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

#[test]
fn fixture_image_facts_x64_and_x86() {
    for (name, machine) in [
        ("scanfix.exe", Machine::X64),
        ("scanfix32.exe", Machine::X86),
    ] {
        let bytes = read_pe_file(&fixture(name)).unwrap();
        let info = parse_pe(&bytes).unwrap();
        assert_eq!(info.machine, machine, "{name}");
        assert!(!info.is_dll && !info.dotnet, "{name}");
        assert!(
            info.imports.contains("ddraw.dll"),
            "{name}: {:?}",
            info.imports
        );
        assert!(info.imports.contains("kernel32.dll"), "{name}");
        assert_eq!(
            info.delay_imports,
            ["d3d9.dll".to_owned()].into_iter().collect(),
            "{name}: delay imports"
        );
        assert!(
            info.dll_strings.contains("vulkan-1.dll"),
            "{name}: {:?}",
            info.dll_strings
        );
        assert!(info.has_bind_section(), "{name}: {:?}", info.sections);
        assert!(info.d3d7_iids, "{name}");
        assert_eq!(
            info.unreal_branch.as_deref(),
            Some("++UE5+Release-5.3"),
            "{name}"
        );
        assert_eq!(info.file_version, Some([5, 3, 2, 0]), "{name}");
        // --no-insert-timestamp: the stamp is 0, SizeOfImage is real.
        assert_eq!(info.stamp.time_date_stamp, 0, "{name}");
        assert!(info.stamp.size_of_image > 0x1000, "{name}");

        let links = parse_pe_links(&bytes).unwrap();
        assert!(links.dll_strings.is_empty() && links.unreal_branch.is_none());
        assert_eq!(links.delay_imports, info.delay_imports);
    }
}

#[test]
fn fixture_scan_alone() {
    let d = tempfile::tempdir().unwrap();
    std::fs::copy(fixture("scanfix.exe"), d.path().join("Game.exe")).unwrap();
    let s = scan(
        d.path(),
        "Game.exe",
        &ScanCatalog::default(),
        &ScanOptions::default(),
    )
    .unwrap();
    // ddraw with Direct3D GUIDs = D3D ≤ 7 too; delay-loaded d3d9; vulkan-1.dll by name.
    assert_eq!(
        s.profile.apis,
        apis(&[GfxApi::Ddraw, GfxApi::D3d7, GfxApi::D3d9, GfxApi::Vulkan])
    );
    assert_eq!(s.profile.bitness, Some(Bitness::X64));
    assert_eq!(s.profile.drm, Some(DrmKind::SteamStub));
    assert_eq!(s.profile.engine, None);
    assert!(s.profile.anticheat.is_empty() && s.profile.redists.is_empty());
    assert!(!s.profile.dlss && s.profile.launcher.is_none());
    let bytes = std::fs::read(d.path().join("Game.exe")).unwrap();
    assert_eq!(
        s.fingerprint.exe_sha256.unwrap().to_hex(),
        sha256_hex(&bytes),
        "the fingerprint hashes the entry"
    );
    assert_eq!(s.fingerprint.pe_stamp, Some(s.entry.stamp));
    assert_eq!(s.fingerprint.steam_buildid, None);
    assert_eq!(s.pes.len(), 1);
    assert!(!s.truncated);
}

#[test]
fn unreal_layout_reads_the_shipping_executable() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    // A bootstrap with no graphics imports, and the real game under Binaries/Win64.
    put(
        r,
        "Game.exe",
        include_bytes!("fixtures/scanfix/scanfix.exe"),
    );
    put(
        r,
        "Game/Binaries/Win64/Game-Win64-Shipping.exe",
        include_bytes!("fixtures/scanfix/scanfix.exe"),
    );
    put(
        r,
        "Engine/Binaries/ThirdParty/Steamworks/Steamv153/Win64/steam_api64.dll",
        b"",
    );
    put(
        r,
        "Game/Binaries/Win64/EasyAntiCheat/EasyAntiCheat_x64.dll",
        b"",
    );
    put(r, "Game/Binaries/Win64/nvngx_dlss.dll", b"");
    put(r, "D3D12/D3D12Core.dll", b"");
    let s = scan(
        r,
        "Game.exe",
        &ScanCatalog::default(),
        &ScanOptions::default(),
    )
    .unwrap();
    assert_eq!(s.profile.engine.as_deref(), Some("unreal5"));
    assert_eq!(
        s.engine_exe.as_deref(),
        Some("Game/Binaries/Win64/Game-Win64-Shipping.exe")
    );
    assert!(
        s.profile.apis.contains(&GfxApi::D3d12),
        "the Agility SDK beside the game"
    );
    assert_eq!(s.profile.anticheat, ["eac"]);
    assert!(s.profile.dlss);
    // `.bind` wins over steam_api: SteamStub needs the client too, and it is the stronger fact.
    assert_eq!(s.profile.drm, Some(DrmKind::SteamStub));
    assert_eq!(s.pes.len(), 2);
}

#[test]
fn unity_side_files_beside_pes_and_redists() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    put(
        r,
        "Game.exe",
        include_bytes!("fixtures/scanfix/scanfix.exe"),
    );
    // A PE beside the entry contributes its import tables (scanfix32: ddraw, delay d3d9).
    put(
        r,
        "UnityPlayer.dll",
        include_bytes!("fixtures/scanfix/scanfix32.exe"),
    );
    put(r, "broken.dll", b"MZ not really");
    put(r, "Game_Data/globalgamemanagers", b"");
    put(r, "_CommonRedist/vcredist/2022/VC_redist.x64.exe", b"");
    put(r, "_CommonRedist/DirectX/Jun2010/DXSETUP.exe", b"");
    put(
        r,
        "installscript.vdf",
        br#""InstallScript" { "Run Process" {
            "VC" { "process 1" "%INSTALLDIR%\\_CommonRedist\\vcredist\\2022\\VC_redist.x64.exe" }
            "OpenAL" { "process 1" "%INSTALLDIR%\\redist\\oalinst.exe" } } }"#,
    );
    put(r, "__Installer/Touchup.exe", b"");
    let redists = [RedistEntry {
        id: "vcrun2022-x64".into(),
        name: "VC++ 2022".into(),
        common_redist: vec!["vcredist/2022/VC_redist.x64.exe".into()],
        installscript: vec!["VC_redist.x64.exe".into()],
        args: vec![],
        done_if: vec![],
        deadline: Millis(1000),
        allow: true,
        winetricks: None,
    }];
    let launchers = [LauncherEntry {
        id: "ea-app".into(),
        name: "EA app".into(),
        files: vec!["__Installer/Touchup.exe".into()],
        pics_keys: vec![],
        badge: String::new(),
        explanation: String::new(),
        file_names: vec![],
        not_if_pics_args: vec![],
        installers: vec![],
    }];
    let cat = ScanCatalog {
        launchers: &launchers,
        redists: &redists,
    };
    let s = scan(r, "Game.exe", &cat, &ScanOptions::default()).unwrap();
    assert_eq!(s.profile.engine.as_deref(), Some("unity"));
    assert_eq!(
        s.profile.redists,
        [
            "unknown:DirectX/Jun2010/DXSETUP.exe",
            "unknown:oalinst.exe",
            "vcrun2022-x64"
        ]
    );
    // A launcher marker outranks SteamStub.
    assert_eq!(
        s.profile.drm,
        Some(DrmKind::ThirdPartyLauncher("ea-app".into()))
    );
    assert_eq!(s.profile.launcher.as_deref(), Some("ea-app"));
    let beside = s.pes.iter().find(|p| p.path == "UnityPlayer.dll").unwrap();
    assert_eq!(beside.machine, Machine::X86);
    assert_eq!(beside.apis, apis(&[GfxApi::Ddraw, GfxApi::D3d9]));
    assert_eq!(s.skipped.len(), 1);
    assert_eq!(s.skipped[0].0, "broken.dll");
    // The beside PE's data strings are not read (only the entry's): no Vulkan from it, but the
    // entry itself names vulkan-1.dll.
    assert!(s.profile.apis.contains(&GfxApi::Vulkan));
}

#[test]
fn scan_errors() {
    let d = tempfile::tempdir().unwrap();
    put(d.path(), "notes.exe", b"not a program");
    let err = scan(
        d.path(),
        "notes.exe",
        &ScanCatalog::default(),
        &ScanOptions::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("not a PE image"), "{err}");
    let core: wtm_model::CoreError = err.into();
    assert_eq!(core.kind, wtm_model::ErrorKind::InvalidInput);
    let missing = scan(
        d.path(),
        "gone.exe",
        &ScanCatalog::default(),
        &ScanOptions::default(),
    )
    .unwrap_err();
    assert_eq!(
        wtm_model::CoreError::from(missing).kind,
        wtm_model::ErrorKind::NotFound
    );
}

#[test]
fn a_bounded_walk_reports_truncation() {
    let d = tempfile::tempdir().unwrap();
    put(
        d.path(),
        "Game.exe",
        include_bytes!("fixtures/scanfix/scanfix.exe"),
    );
    put(d.path(), "a/b/c/d/steam_api64.dll", b"");
    let opts = ScanOptions {
        walk: WalkLimits {
            max_depth: 2,
            max_entries: 1000,
        },
        ..ScanOptions::default()
    };
    let s = scan(d.path(), "Game.exe", &ScanCatalog::default(), &opts).unwrap();
    assert!(s.truncated);
    let ix = FileIndex::walk(d.path(), opts.walk).unwrap();
    assert!(ix.find_file_named("steam_api64.dll").is_none());
}

fn sha256_hex(b: &[u8]) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(b).unwrap();
    let out = c.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap()[..64].to_owned()
}
