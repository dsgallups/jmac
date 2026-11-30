use super::*;
use crate::fsops::make_read_only;
use wtm_model::{PrefixRole, SyncMode, UnixPath};
use wtm_testkit::fixtures;

struct World {
    _d: tempfile::TempDir,
    prefix: InstalledPrefix,
    store: PathBuf,
}

/// A prefix whose system32/syswow64 hold Wine's `ddraw.dll`, and a store dir with two DLLs: an
/// unstamped `native.dll` and a builtin-stamped `stamped.dll`.
fn world() -> World {
    let d = tempfile::tempdir().unwrap();
    let rt = fixtures::sikarugir(d.path());
    let meta = fixtures::prefix_meta(
        wtm_model::PrefixId::scratch("l", "67e29fb3").unwrap(),
        PrefixRole::Scratch,
        &rt,
        SyncMode::Msync,
    );
    let prefix = InstalledPrefix::at(meta, UnixPath::new(d.path().join("p")).unwrap());
    for arch in [Bitness::X64, Bitness::X86] {
        let dir = prefix.pfx.as_path().join(arch.system_dir());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ddraw.dll"), wine_dll(arch.as_str())).unwrap();
    }
    let store = d.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("native.dll"), b"MZ native ddraw").unwrap();
    std::fs::write(store.join("stamped.dll"), stamped()).unwrap();
    World {
        _d: d,
        prefix,
        store,
    }
}

fn wine_dll(tag: &str) -> Vec<u8> {
    let mut v = stamped();
    v.extend_from_slice(tag.as_bytes());
    v
}

fn stamped() -> Vec<u8> {
    let mut v = vec![0u8; 0x40];
    v[0] = b'M';
    v[1] = b'Z';
    v.extend_from_slice(b"Wine builtin DLL\0");
    v.extend_from_slice(&[0xab; 32]);
    v
}

fn link(store: &Path, file: &str, arch: Bitness) -> DllLink {
    DllLink {
        name: DllName::new("ddraw").unwrap(),
        arch,
        target: UnixPath::new(store.join(file)).unwrap(),
        target_sha256: None,
    }
}

fn snapshot(pfx: &Path) -> Vec<(String, Vec<u8>, bool)> {
    let mut out = Vec::new();
    for arch in [Bitness::X64, Bitness::X86] {
        let p = pfx.join(arch.system_dir()).join("ddraw.dll");
        let link = std::fs::symlink_metadata(&p)
            .unwrap()
            .file_type()
            .is_symlink();
        out.push((p.display().to_string(), std::fs::read(&p).unwrap(), link));
    }
    out
}

#[test]
fn apply_then_revert_is_byte_identical() {
    let mut w = world();
    let before = snapshot(w.prefix.pfx.as_path());
    for arch in [Bitness::X64, Bitness::X86] {
        let e = apply(&mut w.prefix, &link(&w.store, "native.dll", arch)).unwrap();
        assert_eq!(
            e.target_sha256,
            sha256_file(&w.store.join("native.dll")).unwrap()
        );
        assert!(e.displaced.is_some());
    }
    let pfx = w.prefix.pfx.as_path().to_path_buf();
    let mid = snapshot(&pfx);
    assert!(
        mid.iter()
            .all(|(_, bytes, is_link)| *is_link && bytes == b"MZ native ddraw")
    );
    for l in w.prefix.meta.overlay.links.clone() {
        assert_eq!(check(&pfx, &l), LinkState::Healthy);
    }
    // Re-applying is idempotent.
    apply(&mut w.prefix, &link(&w.store, "native.dll", Bitness::X64)).unwrap();
    assert_eq!(w.prefix.meta.overlay.links.len(), 2);
    let name = DllName::new("ddraw").unwrap();
    for arch in [Bitness::X64, Bitness::X86] {
        assert!(revert(&mut w.prefix, &name, arch).unwrap());
    }
    assert!(!revert(&mut w.prefix, &name, Bitness::X64).unwrap());
    assert_eq!(
        snapshot(&pfx),
        before,
        "Wine's originals are back, byte-identical"
    );
    assert!(w.prefix.meta.overlay.links.is_empty());
    assert_eq!(
        std::fs::read_dir(pfx.join(DISPLACED).join("x64"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn stamped_targets_need_a_read_only_tree() {
    let mut w = world();
    let e = apply(&mut w.prefix, &link(&w.store, "stamped.dll", Bitness::X64)).unwrap_err();
    assert!(matches!(e, PrefixError::InvalidInput(_)), "{e}");
    assert!(
        !std::fs::symlink_metadata(slot(
            w.prefix.pfx.as_path(),
            &DllName::new("ddraw").unwrap(),
            Bitness::X64
        ))
        .unwrap()
        .file_type()
        .is_symlink(),
        "nothing changed"
    );
    // A read-only clone of the tree (what the store commits, §5 rule 10) is allowed.
    let ro = w.store.parent().unwrap().join("ro");
    crate::fsops::clone_tree(&w.store, &ro).unwrap();
    make_read_only(&ro).unwrap();
    let l = DllLink {
        target: UnixPath::new(ro.join("stamped.dll")).unwrap(),
        ..link(&w.store, "stamped.dll", Bitness::X64)
    };
    apply(&mut w.prefix, &l).unwrap();
    assert!(is_wine_stamped(&ro.join("stamped.dll")).unwrap());
    assert!(!is_wine_stamped(&w.store.join("native.dll")).unwrap());
    assert!(!writable(&ro.join("stamped.dll")));
    assert!(writable(&w.store.join("native.dll")));
    crate::fsops::remove_tree(&ro).unwrap();
}

#[test]
fn a_pinned_sha_that_does_not_match_is_refused() {
    let mut w = world();
    let mut l = link(&w.store, "native.dll", Bitness::X86);
    l.target_sha256 = Some(Digest([0; 32]));
    assert!(matches!(
        apply(&mut w.prefix, &l),
        Err(PrefixError::Integrity(_))
    ));
    l.target_sha256 = Some(sha256_file(&w.store.join("native.dll")).unwrap());
    apply(&mut w.prefix, &l).unwrap();
}

/// The three ways `wineboot -u` (or a user) can disturb a link, as `check` sees them.
#[test]
fn check_sees_replaced_retargeted_and_written_through_links() {
    let mut w = world();
    let pfx = w.prefix.pfx.as_path().to_path_buf();
    let e = apply(&mut w.prefix, &link(&w.store, "native.dll", Bitness::X86)).unwrap();
    let s = slot(&pfx, &e.name, e.arch);
    // Write-through: the link survives, the store file does not (WP-0R.3 `builtin-rw`).
    std::fs::write(w.store.join("native.dll"), b"MZ wine wrote this").unwrap();
    assert!(matches!(
        check(&pfx, &e),
        LinkState::TargetChanged { now: Some(_) }
    ));
    std::fs::write(w.store.join("native.dll"), b"MZ native ddraw").unwrap();
    assert_eq!(check(&pfx, &e), LinkState::Healthy);
    // Replaced by a regular file.
    std::fs::remove_file(&s).unwrap();
    std::fs::write(&s, wine_dll("x86-new")).unwrap();
    assert_eq!(check(&pfx, &e), LinkState::Replaced);
    // Re-applying keeps the newer Wine file as the one to restore.
    apply(&mut w.prefix, &link(&w.store, "native.dll", Bitness::X86)).unwrap();
    assert_eq!(check(&pfx, &e), LinkState::Healthy);
    revert(&mut w.prefix, &e.name, e.arch).unwrap();
    assert_eq!(std::fs::read(&s).unwrap(), wine_dll("x86-new"));
    // Retargeted and missing.
    let e = apply(&mut w.prefix, &link(&w.store, "native.dll", Bitness::X86)).unwrap();
    std::fs::remove_file(&s).unwrap();
    assert_eq!(check(&pfx, &e), LinkState::Missing);
    std::os::unix::fs::symlink("/elsewhere.dll", &s).unwrap();
    assert_eq!(
        check(&pfx, &e),
        LinkState::Retargeted(PathBuf::from("/elsewhere.dll"))
    );
}
