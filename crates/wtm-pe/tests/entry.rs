//! `guess_entry`: the game's executable in an install folder without a launch entry (WP-3.9), on
//! real mingw images (the scan fixture) laid out as game folders are.

use std::path::{Path, PathBuf};
use wtm_pe::{entry_candidates, guess_entry};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/scanfix")
            .join(name),
    )
    .unwrap()
}

fn x64() -> Vec<u8> {
    fixture("scanfix.exe")
}

fn x86() -> Vec<u8> {
    fixture("scanfix32.exe")
}

/// The fixture with the COFF `IMAGE_FILE_DLL` bit set.
fn dll() -> Vec<u8> {
    let mut b = x64();
    let lfanew = u32::from_le_bytes(b[0x3c..0x40].try_into().unwrap()) as usize;
    let at = lfanew + 4 + 18;
    let c = u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) | 0x2000;
    b[at..at + 2].copy_from_slice(&c.to_le_bytes());
    b
}

/// The fixture padded to `extra` more bytes (sizes break ties).
fn bigger(mut b: Vec<u8>, extra: usize) -> Vec<u8> {
    b.extend(std::iter::repeat_n(0u8, extra));
    b
}

fn tree(files: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, bytes) in files {
        let p: PathBuf = d.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    d
}

#[test]
fn a_named_game_beats_its_tools_and_installers() {
    let d = tree(&[
        ("bin/amd64/redeclipse.exe", x64()),
        ("bin/x86/redeclipse.exe", x86()),
        ("unins000.exe", bigger(x86(), 4096)),
        (
            "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
            bigger(x64(), 8192),
        ),
        ("UnityCrashHandler64.exe", bigger(x64(), 9000)),
        ("tools/mapeditor.exe", bigger(x64(), 10_000)),
        ("data/readme.txt", b"not an exe".to_vec()),
        ("bin/amd64/helper.dll", dll()),
    ]);
    assert_eq!(
        guess_entry(d.path(), &["Red Eclipse 2", "Red Eclipse 2"]).as_deref(),
        Some("bin/amd64/redeclipse.exe"),
        "the name matches; x64 over x86 at the same depth"
    );
    let all: Vec<String> = entry_candidates(d.path())
        .into_iter()
        .map(|c| c.path)
        .collect();
    assert!(
        !all.iter()
            .any(|p| p.contains("unins") || p.contains("_CommonRedist"))
    );
    assert!(!all.iter().any(|p| p.contains("Crash")), "{all:?}");
    assert!(
        !all.iter()
            .any(|p| p.ends_with(".dll") || p.ends_with(".txt"))
    );
}

#[test]
fn unreal_shipping_wins_over_its_bootstrap() {
    let d = tree(&[
        ("Ghostrunner.exe", x64()),
        (
            "Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe",
            bigger(x64(), 1),
        ),
        ("Engine/Binaries/Win64/CrashReportClient.exe", x64()),
    ]);
    assert_eq!(
        guess_entry(d.path(), &["Ghostrunner"]).as_deref(),
        Some("Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe")
    );
}

#[test]
fn without_a_name_the_shallowest_largest_x64_wins_and_launchers_come_last() {
    let d = tree(&[
        ("Launcher.exe", bigger(x64(), 50_000)),
        ("game32.exe", bigger(x86(), 20_000)),
        ("game64.exe", x64()),
        ("sub/other.exe", bigger(x64(), 90_000)),
    ]);
    assert_eq!(
        guess_entry(d.path(), &["Something Else"]).as_deref(),
        Some("game64.exe")
    );
    // A game that ships only a launcher starts from it.
    let only = tree(&[("Launcher.exe", x64()), ("unins000.exe", x86())]);
    assert_eq!(
        guess_entry(only.path(), &[]).as_deref(),
        Some("Launcher.exe")
    );
}

#[test]
fn nothing_to_start() {
    let d = tree(&[("readme.txt", b"x".to_vec()), ("setup.exe", x86())]);
    assert_eq!(guess_entry(d.path(), &["x"]), None);
    assert_eq!(
        guess_entry(Path::new("/nonexistent/wtm-pe-entry"), &[]),
        None
    );
    // Deeper than the bound is not looked at.
    let deep = tree(&[("a/b/c/d/game.exe", x64())]);
    assert_eq!(guess_entry(deep.path(), &["game"]), None);
}
