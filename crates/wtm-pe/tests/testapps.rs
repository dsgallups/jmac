//! Every `testapps/bin/*.exe` → the right API set and bitness (MILESTONES WP-1.3a "Accept").
//! Run `cargo xtask testapps` first; a missing build fails here rather than passing on nothing.
//!
//! The expected API comes from the program's name (`d3d11tri32` → D3D11, x86), so programs that
//! WP-1.7 adds (`d3d8tri`, `d3d9rb`, `mfplay`, `nethello`) are covered by the same rule.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wtm_model::{Bitness, DrmKind, GfxApi};
use wtm_pe::{Machine, ScanCatalog, ScanOptions, parse_pe, read_pe_file, scan};

fn bin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testapps/bin")
}

/// (API set, bitness) by naming rule (testapps/README.md "Naming").
fn expectation(stem: &str) -> (BTreeSet<GfxApi>, Bitness) {
    let bitness = if stem.ends_with("32") {
        Bitness::X86
    } else {
        Bitness::X64
    };
    let api = [
        ("d3d12", GfxApi::D3d12),
        ("d3d11", GfxApi::D3d11),
        ("d3d9", GfxApi::D3d9),
        ("d3d8", GfxApi::D3d8),
        ("ddraw", GfxApi::Ddraw),
        ("gl", GfxApi::OpenGl),
        ("vk", GfxApi::Vulkan),
    ]
    .into_iter()
    .find(|(prefix, _)| {
        stem.strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with("tri") || rest.starts_with("rb"))
    })
    .map(|(_, api)| api)
    // drmexit (WP-4.4a) is a D3D11 "game" whose Steamworks start fails.
    .or((stem == "drmexit").then_some(GfxApi::D3d11));
    (api.into_iter().collect(), bitness)
}

fn testapps() -> Vec<PathBuf> {
    let dir = bin_dir();
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}; run `cargo xtask testapps` first", dir.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "exe"))
        .collect();
    v.sort();
    // The M0 set: 9 programs × 2 architectures (vktri needs vulkan-headers, which the build
    // machine has).
    assert!(
        v.len() >= 18,
        "only {} test programs in {}; run `cargo xtask testapps`",
        v.len(),
        dir.display()
    );
    v
}

#[test]
fn every_testapp_has_the_right_api_and_bitness() {
    for p in testapps() {
        let stem = p.file_stem().unwrap().to_str().unwrap().to_owned();
        let (want_apis, want_bits) = expectation(&stem);
        let info = parse_pe(&read_pe_file(&p).unwrap()).unwrap();
        assert_eq!(info.machine.bitness(), Some(want_bits), "{stem}");
        assert_eq!(
            info.machine,
            if want_bits == Bitness::X64 {
                Machine::X64
            } else {
                Machine::X86
            }
        );

        // The full scan of the program alone in its folder (beside each other, the test apps
        // would lend each other their imports).
        let d = tempfile::tempdir().unwrap();
        let entry = format!("{stem}.exe");
        std::fs::copy(&p, d.path().join(&entry)).unwrap();
        let s = scan(
            d.path(),
            &entry,
            &ScanCatalog::default(),
            &ScanOptions::default(),
        )
        .unwrap();
        assert_eq!(s.profile.apis, want_apis, "{stem}");
        assert_eq!(s.profile.bitness, Some(want_bits), "{stem}");
        assert_eq!(s.profile.engine, None, "{stem}");
        assert_eq!(s.profile.drm, Some(DrmKind::None), "{stem}");
        assert!(!s.entry.has_bind_section(), "{stem}");
        assert!(s.fingerprint.exe_sha256.is_some() && s.fingerprint.pe_stamp.is_some());
    }
}

/// `plan --exe testapps/bin/<x>.exe` scans in place, with every other test app beside it: those
/// are other programs, so each still gets only its own API (WP-1.3b's accept lines rely on it).
#[test]
fn testapps_scanned_in_place_keep_their_own_api() {
    let dir = bin_dir();
    for p in testapps() {
        let stem = p.file_stem().unwrap().to_str().unwrap().to_owned();
        let entry = format!("{stem}.exe");
        let s = scan(
            &dir,
            &entry,
            &ScanCatalog::default(),
            &ScanOptions::default(),
        )
        .unwrap();
        assert_eq!(s.profile.apis, expectation(&stem).0, "{stem}");
        assert_eq!(s.pes.len(), 1, "{stem}: no other program's tables");
    }
}

#[test]
fn steam_api_beside_a_testapp_is_steamworks() {
    let d = tempfile::tempdir().unwrap();
    std::fs::copy(bin_dir().join("d3d11tri.exe"), d.path().join("Game.exe")).unwrap();
    std::fs::write(d.path().join("steam_api64.dll"), b"").unwrap();
    let s = scan(
        d.path(),
        "Game.exe",
        &ScanCatalog::default(),
        &ScanOptions::default(),
    )
    .unwrap();
    assert_eq!(s.profile.drm, Some(DrmKind::Steamworks));
    assert_eq!(s.profile.apis, [GfxApi::D3d11].into_iter().collect());
    // An empty steam_api64.dll is not a PE: listed as skipped, the scan goes on.
    assert_eq!(s.skipped.len(), 1);
}

#[test]
fn naming_rule() {
    assert_eq!(expectation("d3d11tri32").1, Bitness::X86);
    assert_eq!(expectation("hello64"), (BTreeSet::new(), Bitness::X64));
    assert_eq!(
        expectation("d3d9rb").0,
        [GfxApi::D3d9].into_iter().collect()
    );
    assert_eq!(
        expectation("d3d8tri32").0,
        [GfxApi::D3d8].into_iter().collect()
    );
    assert_eq!(
        expectation("ddrawtri32"),
        ([GfxApi::Ddraw].into_iter().collect(), Bitness::X86)
    );
    assert_eq!(
        expectation("drmexit"),
        ([GfxApi::D3d11].into_iter().collect(), Bitness::X64)
    );
    assert!(expectation("fakesetup32").0.is_empty());
    assert!(expectation("inputtest").0.is_empty());
    assert!(expectation("mfplay").0.is_empty());
}
