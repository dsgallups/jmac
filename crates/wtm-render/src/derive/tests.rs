use super::*;
use crate::resolve::tests::dxvk_route1;
use crate::stamp::is_builtin_stamped;
use std::os::unix::fs::PermissionsExt;

/// A minimal PE-looking file: MZ, `e_lfanew` = 0x80, a recognisable body.
fn fake_dll(tag: u8) -> Vec<u8> {
    let mut b = vec![tag; 0x200];
    b[..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    b
}

fn input_tree(root: &Path) {
    for (dir, tag) in [("x64", 1u8), ("x32", 2u8)] {
        let d = root.join("dxvk-macOS-async-v1.10.3-20230507").join(dir);
        fs::create_dir_all(&d).unwrap();
        for (i, name) in ["d3d11", "d3d10core", "dxgi", "d3d9"].iter().enumerate() {
            fs::write(d.join(format!("{name}.dll")), fake_dll(tag * 10 + i as u8)).unwrap();
        }
    }
}

#[test]
fn plan_carries_exactly_the_builtin_overrides() {
    let plan = plan_builtin_stamp(&dxvk_route1()).unwrap();
    assert_eq!(
        plan.id.as_str(),
        "derived/dxvk-macos-1.10.3-20230507-builtin"
    );
    assert_eq!(plan.dir_name, "builtin-stamp-f67d99d0");
    let pairs: Vec<(&str, &str)> = plan
        .files
        .iter()
        .map(|f| (f.from.as_str(), f.to.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            (
                "dxvk-macOS-async-v1.10.3-20230507/x64/d3d10core.dll",
                "dxvk/x86_64-windows/d3d10core.dll"
            ),
            (
                "dxvk-macOS-async-v1.10.3-20230507/x64/d3d11.dll",
                "dxvk/x86_64-windows/d3d11.dll"
            ),
            (
                "dxvk-macOS-async-v1.10.3-20230507/x32/d3d10core.dll",
                "dxvk/i386-windows/d3d10core.dll"
            ),
            (
                "dxvk-macOS-async-v1.10.3-20230507/x32/d3d11.dll",
                "dxvk/i386-windows/d3d11.dll"
            ),
        ]
    );
    // dxgi and d3d9 stay out: Sikarugir keeps its own dxgi under WINEDLLPATH_DXVK [M S01 Q4].
    assert!(
        !pairs
            .iter()
            .any(|(f, _)| f.contains("dxgi") || f.contains("d3d9"))
    );

    let mut no_transform = dxvk_route1();
    no_transform.pe_flavours.builtin.as_mut().unwrap().transform = None;
    assert!(matches!(
        plan_builtin_stamp(&no_transform),
        Err(DeriveError::Plan { .. })
    ));
    let mut no_b = dxvk_route1();
    no_b.dll_overrides = wtm_model::DllOverrides::default();
    assert!(plan_builtin_stamp(&no_b).is_err());
}

#[test]
fn build_stamps_commits_read_only_and_is_idempotent() {
    let d = tempfile::tempdir().unwrap();
    let input = d.path().join("input");
    input_tree(&input);
    let derived = d.path().join("artifacts/derived");
    let staging = d.path().join("staging");
    let spec = dxvk_route1();
    let plan = plan_builtin_stamp(&spec).unwrap();
    let receipt = build_derived(&plan, &spec.id, &input, &derived, &staging).unwrap();
    assert_eq!(receipt.files.len(), 4);
    let root = derived.join("builtin-stamp-f67d99d0");
    for f in &receipt.files {
        let src = fs::read(input.join(f.from.as_str())).unwrap();
        let out = fs::read(root.join(f.to.as_str())).unwrap();
        assert!(is_builtin_stamped(&out), "{}", f.to);
        assert!(!is_builtin_stamped(&src));
        assert_eq!(&out[..0x40], &src[..0x40]);
        assert_eq!(&out[0x60..], &src[0x60..], "only the DOS stub changes");
        assert_ne!(f.input_sha256, f.output_sha256);
        let mode = fs::metadata(root.join(f.to.as_str()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o444);
    }
    assert!(crate::tree::writable_entries(&root).unwrap().is_empty());
    assert_eq!(read_receipt(&root).unwrap().unwrap(), receipt);
    // Staging is empty again.
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);

    // Same input, same plan: the committed tree is reused.
    let again = build_derived(&plan, &spec.id, &input, &derived, &staging).unwrap();
    assert_eq!(again, receipt);
    // Different bytes under the same input id: a conflict, never a silent overwrite.
    fs::write(
        input.join("dxvk-macOS-async-v1.10.3-20230507/x64/d3d11.dll"),
        fake_dll(99),
    )
    .unwrap();
    assert!(matches!(
        build_derived(&plan, &spec.id, &input, &derived, &staging),
        Err(DeriveError::Conflict { .. })
    ));
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
}

#[test]
fn missing_or_unstampable_inputs_fail_cleanly() {
    let d = tempfile::tempdir().unwrap();
    let input = d.path().join("input");
    input_tree(&input);
    fs::remove_file(input.join("dxvk-macOS-async-v1.10.3-20230507/x32/d3d11.dll")).unwrap();
    let spec = dxvk_route1();
    let plan = plan_builtin_stamp(&spec).unwrap();
    let staging = d.path().join("staging");
    let derived = d.path().join("derived");
    assert!(matches!(
        build_derived(&plan, &spec.id, &input, &derived, &staging),
        Err(DeriveError::MissingInput { .. })
    ));
    fs::write(
        input.join("dxvk-macOS-async-v1.10.3-20230507/x32/d3d11.dll"),
        b"not a dll",
    )
    .unwrap();
    assert!(matches!(
        build_derived(&plan, &spec.id, &input, &derived, &staging),
        Err(DeriveError::Stamp { .. })
    ));
    assert!(!derived.join(&plan.dir_name).exists());
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
}

/// CCR-0.5-1 route 1, checked on the real archives (Core's condition for adopting it): the
/// derived `d3d11`/`d3d10core` equal the `repack-builtin` archive's byte for byte, in the
/// `x86_64-windows`/`i386-windows` layout `WINEDLLPATH_DXVK` needs. Opt-in:
/// `cargo nextest run -p wtm-render --run-ignored only`.
#[test]
#[ignore = "needs the extracted DXVK-macOS trees in $DEV/renderers/dxvk-macos-1.10.3"]
fn derived_dxvk_equals_the_repack_builtin_archive() {
    let dev = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join("Library/Application Support/wintomac-dev/renderers/dxvk-macos-1.10.3");
    let d = tempfile::tempdir().unwrap();
    let spec = dxvk_route1();
    let plan = plan_builtin_stamp(&spec).unwrap();
    let derived = d.path().join("derived");
    build_derived(
        &plan,
        &spec.id,
        &dev.join("20230507"),
        &derived,
        &d.path().join("staging"),
    )
    .unwrap();
    let root = derived.join(&plan.dir_name).join("dxvk");
    let reference = dev.join("repack-builtin/dxvk-macOS-async-v1.10.3-20230507-repack-builtin");
    for arch in ["x86_64-windows", "i386-windows"] {
        let mut names: Vec<String> = fs::read_dir(root.join(arch))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["d3d10core.dll", "d3d11.dll"], "{arch}");
        for n in &names {
            let ours = fs::read(root.join(arch).join(n)).unwrap();
            let theirs = fs::read(reference.join(arch).join(n)).unwrap();
            assert!(ours == theirs, "{arch}/{n} differs from repack-builtin");
        }
    }
}

/// M4 contracts C5: no derived-flavour hook until WP-4.1's flip.
#[test]
fn prepare_hook_is_none_until_the_derived_flip() {
    assert!(super::prepare_hook().is_none());
}
