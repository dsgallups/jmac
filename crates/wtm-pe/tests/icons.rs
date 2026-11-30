//! `RT_GROUP_ICON` → `IconImage` on the checked-in fixture, whose icons `make_ico.py` generates
//! from the formulas mirrored here: PNG, 32-bpp DIB with alpha, 8-bpp palette DIB and 24-bpp DIB
//! with AND masks.

use std::path::{Path, PathBuf};
use wtm_model::IconImage;
use wtm_pe::{icon, icon_entries, icon_from_file, icon_images, read_pe_file};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/scanfix")
        .join(name)
}

fn testapp(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testapps/bin")
        .join(name)
}

/// The pixel `make_ico.py` wrote for one image, by its size.
fn expected(size: u32, x: u32, y: u32) -> [u8; 4] {
    match size {
        16 => [
            (x * 16) as u8,
            (y * 16) as u8,
            200,
            if x < 8 { 255 } else { 64 },
        ],
        32 => {
            let i = (x + y) % 256;
            let a = if (x + y).is_multiple_of(5) { 0 } else { 255 };
            [i as u8, (255 - i) as u8, (i / 2) as u8, a]
        }
        48 => [
            (x * 5) as u8,
            (y * 5) as u8,
            77,
            if x < 4 { 0 } else { 255 },
        ],
        256 => {
            let (bx, by) = (x / 16 * 16, y / 16 * 16);
            let a = if (x / 32 + y / 32).is_multiple_of(2) {
                255
            } else {
                128
            };
            [bx as u8, by as u8, (255 - bx) as u8, a]
        }
        _ => unreachable!(),
    }
}

fn assert_image(img: &IconImage, size: u32, what: &str) {
    assert_eq!((img.width, img.height), (size, size), "{what}");
    for y in 0..size {
        for x in 0..size {
            assert_eq!(
                img.pixel(x, y),
                Some(expected(size, x, y)),
                "{what}: pixel ({x}, {y})"
            );
        }
    }
}

#[test]
fn every_icon_entry_decodes_x64_and_x86() {
    for name in ["scanfix.exe", "scanfix32.exe"] {
        let bytes = read_pe_file(&fixture(name)).unwrap();
        let all = icon_images(&bytes).unwrap();
        let groups: Vec<&str> = all.iter().map(|(e, _)| e.group.as_str()).collect();
        assert_eq!(groups, ["#1", "#1", "#1", "#1", "#2"], "{name}");
        for (entry, img) in &all[..4] {
            let img = img
                .as_ref()
                .unwrap_or_else(|e| panic!("{name} {entry:?}: {e}"));
            assert_eq!(entry.png, Some(entry.width == 256), "{name} {entry:?}");
            assert_image(
                img,
                entry.width,
                &format!("{name} {}x{}", entry.width, entry.height),
            );
        }
        let (small, img) = &all[4];
        assert_eq!((small.width, small.bit_count), (16, 32));
        assert_eq!(img.as_ref().unwrap().pixel(5, 5), Some([1, 2, 3, 255]));
        assert_eq!(icon_entries(&bytes).unwrap().len(), 5);
    }
}

#[test]
fn the_application_icon_is_the_largest_of_the_first_group() {
    let img = icon_from_file(&fixture("scanfix.exe")).unwrap().unwrap();
    assert_image(&img, 256, "best icon");
    let img32 = icon(&read_pe_file(&fixture("scanfix32.exe")).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(img, img32);
}

#[test]
fn a_program_without_icons_has_none() {
    // The test apps carry no resources (and hello64 is always built by `cargo xtask testapps`).
    let p = testapp("hello64.exe");
    assert!(
        p.exists(),
        "{} is missing: run `cargo xtask testapps` first",
        p.display()
    );
    assert_eq!(icon_from_file(&p).unwrap(), None);
    assert!(icon_images(&read_pe_file(&p).unwrap()).unwrap().is_empty());
    assert!(icon(b"MZ").is_err());
}
