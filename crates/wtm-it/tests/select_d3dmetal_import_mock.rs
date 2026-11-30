//! The D3DMetal import job (ARCHITECTURE §8.4) against a mock GPTK DMG built with
//! `hdiutil create` from a fake `redist/` layout (MILESTONES WP-1.3a task 4). Only Apple's
//! signature check is stubbed, and only here; the last case runs the real `codesign` check and
//! shows that it refuses the mock. No Wine runs, so these cases need no feature and no lock:
//! `cargo nextest run -p wtm-it -E 'test(select_d3dmetal_import_mock)'`.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use wtm_model::{ArtifactKind, SourceStatus, Verification};
use wtm_render::d3dmetal::{
    self, AppleSignature, Codesign, ImportError, ImportPaths, import, installed,
};
use wtm_render::proc;

const DMG_NAME: &str = "Evaluation_environment_for_Windows_games_3.0.dmg";

/// The stub: accepts everything and records what it was asked about.
#[derive(Default)]
struct StubSignature {
    seen: Mutex<Vec<PathBuf>>,
    refuse: bool,
}

impl AppleSignature for StubSignature {
    fn verify(&self, path: &Path) -> Result<(), String> {
        self.seen.lock().unwrap().push(path.to_path_buf());
        if self.refuse {
            Err("code object is not signed at all".into())
        } else {
            Ok(())
        }
    }
}

fn macho_x86_64(tag: &str) -> Vec<u8> {
    let mut b = vec![0xcf, 0xfa, 0xed, 0xfe];
    b.extend_from_slice(&0x0100_0007u32.to_le_bytes());
    b.extend_from_slice(tag.as_bytes());
    b
}

fn write(p: &Path, bytes: &[u8], mode: u32) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

/// A fake GPTK 3.0 volume, laid out like Apple's (research 02 §3.3, spike 02 §11).
fn fake_gptk(src: &Path) {
    write(
        &src.join("License.rtf"),
        b"{\\rtf1 Apple licence (mock)}",
        0o644,
    );
    write(&src.join("Acknowledgements.rtf"), b"{\\rtf1 acks}", 0o644);
    write(
        &src.join("Read Me.rtf"),
        b"{\\rtf1 Evaluation environment for Windows games 3.0}",
        0o644,
    );
    let ext = src.join("redist/lib/external");
    write(
        &ext.join("libd3dshared.dylib"),
        &macho_x86_64("libd3dshared"),
        0o755,
    );
    let fw = ext.join("D3DMetal.framework");
    write(
        &fw.join("Versions/A/D3DMetal"),
        &macho_x86_64("D3DMetal"),
        0o755,
    );
    write(
        &fw.join("Versions/A/Resources/Info.plist"),
        br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.apple.D3DMetal</string>
<key>CFBundleShortVersionString</key><string>3.0</string>
</dict></plist>"#,
        0o644,
    );
    symlink("A", fw.join("Versions/Current")).unwrap();
    symlink("Versions/Current/D3DMetal", fw.join("D3DMetal")).unwrap();
    symlink("Versions/Current/Resources", fw.join("Resources")).unwrap();
    let pe = src.join("redist/lib/wine/x86_64-windows");
    for dll in ["d3d10", "d3d11", "d3d12", "d3d12core", "dxgi", "nvapi64"] {
        let mut b = b"MZ".to_vec();
        b.extend_from_slice(dll.as_bytes());
        write(&pe.join(format!("{dll}.dll")), &b, 0o644);
    }
    let unix = src.join("redist/lib/wine/x86_64-unix");
    fs::create_dir_all(&unix).unwrap();
    for so in ["d3d10", "d3d11", "d3d12", "dxgi"] {
        symlink(
            "../../external/libd3dshared.dylib",
            unix.join(format!("{so}.so")),
        )
        .unwrap();
    }
}

/// `hdiutil create` (bounded) from a folder.
fn make_dmg(src: &Path, out: &Path) {
    let o = proc::run(
        Path::new("/usr/bin/hdiutil"),
        &[
            OsStr::new("create"),
            OsStr::new("-quiet"),
            OsStr::new("-srcfolder"),
            src.as_os_str(),
            OsStr::new("-volname"),
            OsStr::new("Evaluation environment for Windows games 3.0"),
            OsStr::new("-fs"),
            OsStr::new("HFS+"),
            OsStr::new("-format"),
            OsStr::new("UDZO"),
            OsStr::new("-ov"),
            out.as_os_str(),
        ],
        Duration::from_secs(120),
    )
    .unwrap();
    assert!(o.success, "hdiutil create: {} {}", o.stdout, o.stderr);
}

struct Case {
    _dir: tempfile::TempDir,
    root: PathBuf,
    src: PathBuf,
    dmg: PathBuf,
    paths: ImportPaths,
}

fn case(edit: impl FnOnce(&Path)) -> Case {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let src = root.join("src");
    fake_gptk(&src);
    edit(&src);
    let dmg = root.join(DMG_NAME);
    make_dmg(&src, &dmg);
    Case {
        paths: ImportPaths::under(&root.join("data")),
        _dir: dir,
        root,
        src,
        dmg,
    }
}

/// No image of ours is still attached, and staging holds nothing.
fn assert_clean(c: &Case) {
    let info = proc::run(
        Path::new("/usr/bin/hdiutil"),
        &[OsStr::new("info")],
        Duration::from_secs(60),
    )
    .unwrap();
    assert!(
        !info.stdout.contains(c.root.to_str().unwrap()),
        "a mock image is still attached:\n{}",
        info.stdout
    );
    let leftovers: Vec<_> = fs::read_dir(&c.paths.staging)
        .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "staging leftovers: {leftovers:?}");
}

#[test]
fn select_d3dmetal_import_mock() {
    let c = case(|_| {});
    let stub = StubSignature::default();
    let steps = Mutex::new(Vec::new());
    let done = d3dmetal::import_reporting(&c.dmg, &c.paths, &stub, None, &|n, of, label| {
        steps.lock().unwrap().push(format!("{n}/{of} {label}"));
    })
    .unwrap();
    assert_eq!(
        steps.into_inner().unwrap(),
        [
            "1/5 hash",
            "2/5 mount",
            "3/5 check",
            "4/5 copy",
            "5/5 commit"
        ]
    );
    assert!(!done.already);
    let r = &done.import.receipt;
    assert_eq!(r.version, "3.0");
    assert_eq!(r.id.as_str(), "imported/d3dmetal-3.0");
    assert_eq!(r.renderer.as_str(), "d3dmetal-3.0");
    assert_eq!(r.kind, ArtifactKind::Imported);
    assert_eq!(r.dmg_name, DMG_NAME);
    assert_eq!(r.framework_version.as_deref(), Some("3.0"));
    assert_eq!(
        r.pe_dlls,
        [
            "d3d10.dll",
            "d3d11.dll",
            "d3d12.dll",
            "d3d12core.dll",
            "dxgi.dll",
            "nvapi64.dll"
        ]
    );
    assert_eq!(
        r.unix_links,
        ["d3d10.so", "d3d11.so", "d3d12.so", "dxgi.so"]
    );
    assert_eq!(r.notices, ["Acknowledgements.rtf", "Read Me.rtf"]);
    assert!(!r.provenance.redistributable);
    assert_eq!(r.provenance.verification, Verification::CodesignAnchorApple);
    assert_eq!(r.provenance.source, SourceStatus::UserImported {});

    // Committed at artifacts/imported/d3dmetal/<ver>-<sha8 of the DMG> (§5).
    let sha8 = r.dmg_sha256.sha8();
    let root = c.paths.imports().join(format!("3.0-{sha8}"));
    assert_eq!(done.import.root, root);

    // Apple's signature was checked on the mounted dylib and framework, nothing else.
    let seen = stub.seen.lock().unwrap().clone();
    let rel: Vec<String> = seen
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    assert_eq!(seen.len(), 2, "{rel:?}");
    assert!(
        rel[0].ends_with("redist/lib/external/libd3dshared.dylib"),
        "{rel:?}"
    );
    assert!(
        rel[1].ends_with("redist/lib/external/D3DMetal.framework"),
        "{rel:?}"
    );
    assert!(
        seen.iter().all(|p| !p.starts_with(&c.paths.artifacts)),
        "checked on the read-only mount, before the copy"
    );

    // Unmodified copy: same bytes, links kept as links with the same targets.
    for f in [
        "License.rtf",
        "Acknowledgements.rtf",
        "Read Me.rtf",
        "redist/lib/external/libd3dshared.dylib",
        "redist/lib/external/D3DMetal.framework/Versions/A/D3DMetal",
        "redist/lib/external/D3DMetal.framework/Versions/A/Resources/Info.plist",
        "redist/lib/wine/x86_64-windows/d3d12.dll",
    ] {
        assert_eq!(
            fs::read(root.join(f)).unwrap(),
            fs::read(c.src.join(f)).unwrap(),
            "{f}"
        );
    }
    for so in ["d3d10", "d3d11", "d3d12", "dxgi"] {
        let l = root.join(format!("redist/lib/wine/x86_64-unix/{so}.so"));
        assert!(
            fs::symlink_metadata(&l).unwrap().file_type().is_symlink(),
            "{so}.so"
        );
        assert_eq!(
            fs::read_link(&l).unwrap(),
            Path::new("../../external/libd3dshared.dylib")
        );
        assert_eq!(fs::read(&l).unwrap(), macho_x86_64("libd3dshared"));
    }
    assert_eq!(
        fs::read_link(root.join("redist/lib/external/D3DMetal.framework/Versions/Current"))
            .unwrap(),
        Path::new("A")
    );

    // Store rules: no write bit anywhere (§5 rule 10), the receipt last, a tree manifest.
    assert!(
        wtm_render::tree::writable_entries(&root)
            .unwrap()
            .is_empty()
    );
    let mode = |p: &str| {
        fs::symlink_metadata(root.join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode("redist/lib/external/libd3dshared.dylib"), 0o555);
    assert_eq!(mode("redist/lib/wine/x86_64-windows/dxgi.dll"), 0o444);
    assert_eq!(mode("receipt.toml"), 0o444);
    let tree = fs::read_to_string(root.join("tree.sha256")).unwrap();
    assert!(
        tree.contains(
            "link ../../external/libd3dshared.dylib  redist/lib/wine/x86_64-unix/d3d12.so"
        )
    );
    assert!(tree.contains("  License.rtf\n"));
    assert_clean(&c);

    // Status: the import is listed and is what the planner gets.
    let all = installed(&c.paths);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0], done.import);
    assert_eq!(d3dmetal::current(&c.paths).unwrap(), done.import);
    let ia = done.import.installed_artifact().unwrap();
    assert_eq!(ia.kind, ArtifactKind::Imported);
    assert_eq!(ia.artifact.id.as_str(), "imported/d3dmetal-3.0");
    assert_eq!(ia.artifact.sha256, r.dmg_sha256);
    assert_eq!(ia.root.as_path(), root);

    // Re-importing the same DMG is a no-op (a resumed job finds its result).
    let again = import(&c.dmg, &c.paths, &StubSignature::default(), None).unwrap();
    assert!(again.already);
    assert_eq!(again.import, done.import);
    assert_clean(&c);

    // A cancelled job copies nothing.
    let cancel = wtm_model::CancellationToken::new();
    cancel.cancel();
    let other = c.root.join("Game_Porting_Toolkit_3.0.dmg");
    fs::copy(&c.dmg, &other).unwrap();
    // (Same bytes, so it short-circuits as `already`; a different image proves cancellation.)
    assert!(
        import(&other, &c.paths, &StubSignature::default(), Some(&cancel))
            .unwrap()
            .already
    );
    wtm_render::tree::remove_tree(&c.paths.artifacts).unwrap();
    assert!(matches!(
        import(&other, &c.paths, &StubSignature::default(), Some(&cancel)),
        Err(ImportError::Cancelled)
    ));
    assert!(installed(&c.paths).is_empty());
    assert_clean(&c);
}

/// Every process runs the store's start-up cleanup when it opens the data root (each CLI command
/// does). It must leave a running import's staging alone (the core stages it in a held
/// `Store::staging_dir()`), keep a crashed import's still-attached DMG mount without walking into
/// it, and still remove the other leftovers (review of int/m1).
#[test]
fn select_d3dmetal_import_mock_startup_cleanup_spares_imports_and_mounts() {
    use wtm_store::{Paths, Store};
    let c = case(|_| {});
    let data = c.root.join("data");
    let cleanup = || {
        Store::open(Paths::custom(&data))
            .unwrap()
            .startup_cleanup()
            .unwrap()
    };
    let store = Store::open(Paths::custom(&data)).unwrap();
    // A running import, staged as `services::d3dmetal` stages it.
    let live = store.staging_dir().unwrap();
    let live_paths = ImportPaths {
        staging: live.root().to_path_buf(),
        ..c.paths.clone()
    };
    let copy = wtm_render::tree::new_staging(&live_paths.staging, "d3dmetal-0123abcd").unwrap();
    fs::write(copy.join("License.rtf"), b"half copied").unwrap();
    // A crashed import: its mount is still attached inside an unlocked staging entry.
    let crashed = data.join("staging/01JCRASHEDIMPORT00000000000");
    let mounted =
        d3dmetal::Mounted::attach(&c.dmg, &crashed.join("d3dmetal-0123abcd-1-2.mnt")).unwrap();
    let plain = data.join("staging/01JCRASHED0000000000000000");
    fs::create_dir_all(plain.join("tree")).unwrap();

    let rep = cleanup();
    assert_eq!((rep.staging, rep.kept), (1, 1), "{rep:?}");
    assert!(copy.is_dir(), "a running import's copy was removed");
    assert!(
        mounted.point().join("License.rtf").is_file(),
        "the volume was walked"
    );
    assert!(!plain.exists());

    // Once detached, the crashed entry is an ordinary leftover; the finished job's staging
    // directory went with its guard.
    drop(mounted);
    drop(live);
    let rep = cleanup();
    assert_eq!((rep.staging, rep.kept), (1, 0), "{rep:?}");
    assert_clean(&c);
}

#[test]
fn select_d3dmetal_import_mock_refuses_an_unsigned_gptk() {
    let c = case(|_| {});
    let stub = StubSignature {
        refuse: true,
        ..StubSignature::default()
    };
    let e = import(&c.dmg, &c.paths, &stub, None).unwrap_err();
    match &e {
        ImportError::Signature { path, detail } => {
            assert_eq!(path, Path::new("redist/lib/external/libd3dshared.dylib"));
            assert!(detail.contains("not signed"));
        }
        other => panic!("{other}"),
    }
    assert_eq!(
        wtm_model::CoreError::from(e).kind,
        wtm_model::ErrorKind::Integrity
    );
    assert!(installed(&c.paths).is_empty());
    assert!(!c.paths.imports().exists() || fs::read_dir(c.paths.imports()).unwrap().count() == 0);
    assert_clean(&c);
}

#[test]
fn select_d3dmetal_import_mock_names_what_an_unrecognised_layout_lacks() {
    // `.so` copied instead of symlinked, d3d12.dll missing, a link out of the tree.
    let c = case(|src| {
        let unix = src.join("redist/lib/wine/x86_64-unix");
        fs::remove_file(unix.join("dxgi.so")).unwrap();
        fs::write(unix.join("dxgi.so"), macho_x86_64("copy")).unwrap();
        fs::remove_file(src.join("redist/lib/wine/x86_64-windows/d3d12.dll")).unwrap();
        symlink(
            "/usr/lib/libz.dylib",
            src.join("redist/lib/external/libz.dylib"),
        )
        .unwrap();
    });
    let stub = StubSignature::default();
    let e = import(&c.dmg, &c.paths, &stub, None).unwrap_err();
    let ImportError::Layout(l) = &e else {
        panic!("{e}")
    };
    assert_eq!(
        l.problems,
        [
            "redist/lib/wine/x86_64-windows/d3d12.dll is missing",
            "redist/lib/wine/x86_64-unix/dxgi.so: must be a symlink to libd3dshared.dylib, not a copy",
            "redist/lib/external/libz.dylib points outside the GPTK tree (/usr/lib/libz.dylib)",
        ]
    );
    assert!(e.to_string().starts_with("unrecognised GPTK layout: "));
    // The layout is checked before the signature: nothing reached codesign.
    assert!(stub.seen.lock().unwrap().is_empty());
    assert!(installed(&c.paths).is_empty());
    assert_clean(&c);

    // A volume without License.rtf is refused too: the licence travels with the import.
    let c = case(|src| fs::remove_file(src.join("License.rtf")).unwrap());
    let e = import(&c.dmg, &c.paths, &StubSignature::default(), None).unwrap_err();
    assert!(e.to_string().contains("License.rtf is missing"), "{e}");
    assert_clean(&c);
}

#[test]
fn select_d3dmetal_import_mock_not_a_disk_image() {
    let dir = tempfile::tempdir().unwrap();
    let dmg = dir.path().join(DMG_NAME);
    fs::write(&dmg, b"this is not a disk image").unwrap();
    let paths = ImportPaths::under(&dir.path().join("data"));
    let e = import(&dmg, &paths, &StubSignature::default(), None).unwrap_err();
    assert!(matches!(e, ImportError::Mount(_)), "{e}");
    assert_eq!(
        wtm_model::CoreError::from(e).kind,
        wtm_model::ErrorKind::InvalidInput
    );
    let left: Vec<_> = fs::read_dir(&paths.staging).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The product's verifier is the real `codesign` check, and it refuses the mock: the stub above
/// is the only thing that lets the mock through.
#[test]
fn select_d3dmetal_import_mock_real_codesign_refuses_it() {
    let c = case(|_| {});
    let e = import(&c.dmg, &c.paths, &Codesign::default(), None).unwrap_err();
    assert!(matches!(e, ImportError::Signature { .. }), "{e}");
    assert!(installed(&c.paths).is_empty());
    assert_clean(&c);
}
