//! Opt-in checks against real third-party PE files under `$DEV` (the spike downloads and the
//! extracted Sikarugir runtime): `cargo nextest run -p wtm-pe --run-ignored only`. Ignored by
//! default because the files exist only on the dev Mac; nothing here runs Wine.

use std::path::PathBuf;
use wtm_model::Bitness;
use wtm_pe::{Machine, icon_from_file, icon_images, parse_pe, read_pe_file};

fn dev() -> PathBuf {
    let home = std::env::var_os("HOME").expect("HOME");
    PathBuf::from(home).join("Library/Application Support/wintomac-dev")
}

/// SteamSetup.exe (NSIS, i386) from the spike downloads: icon groups with PNG and DIB entries.
#[test]
#[ignore = "needs $DEV/downloads/steamsetup/SteamSetup.exe"]
fn steam_setup_icons_decode() {
    let p = dev().join("downloads/steamsetup/SteamSetup.exe");
    let bytes = read_pe_file(&p).unwrap();
    let info = parse_pe(&bytes).unwrap();
    assert_eq!(info.machine.bitness(), Some(Bitness::X86));
    let all = icon_images(&bytes).unwrap();
    assert!(!all.is_empty(), "SteamSetup.exe has icons");
    for (e, img) in &all {
        assert!(img.is_ok(), "{e:?}: {:?}", img.as_ref().err());
    }
    let best = icon_from_file(&p).unwrap().unwrap();
    let largest = all
        .iter()
        .filter_map(|(_, i)| i.as_ref().ok())
        .map(|i| i.width * i.height)
        .max()
        .unwrap();
    assert_eq!(best.width * best.height, largest);
    // Not a blank image: some pixel is opaque and not black.
    assert!(
        best.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 0 && p[..3] != [0, 0, 0])
    );
}

/// Wine's own PE DLLs use delay imports heavily (`shell32.dll` delay-loads a dozen DLLs).
#[test]
#[ignore = "needs $DEV/runtimes/sikarugir-11.0_1"]
fn wine_dlls_delay_imports() {
    let dir = dev().join("runtimes/sikarugir-11.0_1/wswine.bundle/lib/wine");
    let x64 = parse_pe(&read_pe_file(&dir.join("x86_64-windows/shell32.dll")).unwrap()).unwrap();
    assert_eq!(x64.machine, Machine::X64);
    assert!(x64.is_dll);
    assert!(
        x64.delay_imports.len() >= 3,
        "shell32 delay imports: {:?}",
        x64.delay_imports
    );
    let x86 = parse_pe(&read_pe_file(&dir.join("i386-windows/shell32.dll")).unwrap()).unwrap();
    assert_eq!(x86.machine, Machine::X86);
    assert_eq!(x86.delay_imports, x64.delay_imports);
    // Wine's d3d11 imports wined3d, never another API's DLL by import.
    let d3d11 = parse_pe(&read_pe_file(&dir.join("x86_64-windows/d3d11.dll")).unwrap()).unwrap();
    assert!(d3d11.imports.contains("wined3d.dll"), "{:?}", d3d11.imports);
}
