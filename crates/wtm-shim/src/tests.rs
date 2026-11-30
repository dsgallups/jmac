//! Unit tests of the shim writer on a fake runtime: the loader is a copy of `/usr/bin/true`
//! (a real Mach-O, so `codesign` signs it), `ntdll.so` a placeholder file, and the tree is made
//! read-only like a committed store tree (§5 rule 10). The real-runtime case is
//! `wtm-it/tests/shim_bundle.rs`.

use super::*;
use std::os::unix::fs::PermissionsExt;
use wtm_model::{Digest, InstalledRuntime};
use wtm_testkit::fixtures;

struct World {
    _dir: tempfile::TempDir,
    data: PathBuf,
    rt: InstalledRuntime,
}

fn chmod_tree(p: &Path, writable: bool) {
    let md = fs::symlink_metadata(p).unwrap();
    if md.file_type().is_symlink() {
        return;
    }
    if md.is_dir() {
        if writable {
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for e in fs::read_dir(p).unwrap() {
            chmod_tree(&e.unwrap().path(), writable);
        }
    }
    let exec = md.is_dir() || md.permissions().mode() & 0o111 != 0;
    let mode = match (exec, writable) {
        (true, true) => 0o755,
        (true, false) => 0o555,
        (false, true) => 0o644,
        (false, false) => 0o444,
    };
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let data = fs::canonicalize(dir.path()).unwrap();
        let rt = fixtures::sikarugir(&data.join("data"));
        Self::install(&rt);
        World {
            _dir: dir,
            data,
            rt,
        }
    }

    fn install(rt: &InstalledRuntime) {
        fs::create_dir_all(rt.loader.as_path().parent().unwrap()).unwrap();
        fs::copy("/usr/bin/true", rt.loader.as_path()).unwrap();
        fs::write(rt.ntdll.as_path(), b"ntdll placeholder").unwrap();
        // A committed store tree has no write bit anywhere.
        chmod_tree(rt.root.as_path(), false);
    }

    fn shims(&self) -> PathBuf {
        self.data.join("shims")
    }

    fn writer(&self) -> ShimWriter {
        ShimWriter::new(self.shims())
            .with_namespace("io.github.dsgallups.wintomac.test")
            .without_registration()
    }

    /// The same runtime under another digest (an update): a new `<rt8>`, a new root.
    fn other_runtime(&self) -> InstalledRuntime {
        let mut spec = self.rt.spec.clone();
        spec.artifact.sha256 = Digest([0x5a; 32]);
        let base = fixtures::sikarugir(&self.data.join("data2"));
        let rt =
            InstalledRuntime::from_root(spec, base.root.clone(), base.requires.clone()).unwrap();
        Self::install(&rt);
        rt
    }
}

impl Drop for World {
    fn drop(&mut self) {
        // Let the temp dir go: restore write bits on the read-only fake store trees.
        for d in ["data", "data2"] {
            let p = self.data.join(d);
            if p.exists() {
                chmod_tree(&p, true);
            }
        }
    }
}

fn game() -> ShimTarget {
    ShimTarget::game("fallout-shelter", "Fallout Shelter").unwrap()
}

fn mode(p: &Path) -> u32 {
    fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn creates_a_signed_game_bundle_from_a_read_only_runtime() {
    let w = World::new();
    let writer = w.writer();
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    assert_eq!(e.change, Change::Created);
    let rt8 = w.rt.spec.artifact.sha8();
    let bundle = w.shims().join(format!("fallout-shelter-{rt8}.app"));
    assert_eq!(e.shim.bundle.as_path(), bundle);
    assert_eq!(
        e.shim.executable.as_path(),
        bundle.join("Contents/MacOS/fallout-shelter")
    );
    assert_eq!(
        e.shim.bundle_id,
        "io.github.dsgallups.wintomac.test.fallout-shelter"
    );

    // Info.plist: the identity and the game keys, linted by plutil.
    let facts = info::read(&bundle.join("Contents/Info.plist")).unwrap();
    assert_eq!(facts.executable.as_deref(), Some("fallout-shelter"));
    assert_eq!(facts.name.as_deref(), Some("Fallout Shelter"));
    // The name the switcher shows: the file name, localized to the title (schema 2).
    assert_eq!(
        facts.display_name.as_deref(),
        Some(format!("fallout-shelter-{rt8}").as_str())
    );
    assert!(facts.localized);
    let strings = bundle.join("Contents").join(info::LOCALIZED_STRINGS);
    assert_eq!(
        info::read_strings(&strings).unwrap(),
        info::LocalizedNames {
            display_name: Some("Fallout Shelter".into()),
            name: Some("Fallout Shelter".into()),
        }
    );
    let m = facts.marker.unwrap();
    assert_eq!(m.schema, SHIM_SCHEMA);
    assert_eq!(m.runtime_sha256, w.rt.spec.artifact.sha256.to_string());
    assert_eq!(m.loader_sha256, sha256_file(w.rt.loader.as_path()).unwrap());
    let lint = std::process::Command::new("/usr/bin/plutil")
        .arg("-lint")
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .unwrap();
    assert!(lint.status.success());
    assert_eq!(
        fs::read(bundle.join("Contents/PkgInfo")).unwrap(),
        b"APPL????"
    );

    // The loader clone got u+w although the store copy is 0555; the store copy is untouched.
    assert_eq!(mode(w.rt.loader.as_path()), 0o555);
    assert_eq!(mode(e.shim.executable.as_path()) & 0o200, 0o200);
    assert_eq!(
        fs::read_link(bundle.join("Contents/MacOS/ntdll.so")).unwrap(),
        w.rt.ntdll.as_path()
    );
    let icns_bytes = fs::read(bundle.join("Contents/Resources/AppIcon.icns")).unwrap();
    assert!(icns::parse(&icns_bytes).is_some());

    // Signed ad hoc, verifies non-strictly; --strict fails on the absolute ntdll.so link.
    codesign::verify(&bundle, false).unwrap();
    codesign::verify_with_tool(&bundle, false).unwrap();
    assert!(codesign::verify_with_tool(&bundle, true).is_err());
    let si = codesign::info(&bundle).unwrap();
    assert!(si.adhoc);
    assert_eq!(si.identifier.as_deref(), Some(e.shim.bundle_id.as_str()));
    assert_eq!(e.cdhash, si.cdhash);
    let exe_si = codesign::info(e.shim.executable.as_path()).unwrap();
    assert_eq!(
        exe_si.identifier.as_deref(),
        Some(e.shim.bundle_id.as_str())
    );

    // The root is never indexed; the pre-warm is due.
    assert!(w.shims().join(".metadata_never_index").is_file());
    let p = e.prewarm.clone().unwrap();
    assert_eq!(
        p.argv(),
        vec!["C:\\windows\\system32\\cmd.exe", "/c", "exit"]
    );
    assert_eq!(
        p.launch_model,
        LaunchModel::DirectShim {
            bundle: e.shim.bundle.clone()
        }
    );
    let spec = p.process_spec(
        "g-fallout-shelter-67e29fb3".parse().unwrap(),
        fixtures::path(w.data.join("prewarm.log")),
    );
    assert_eq!(spec.class, ProcClass::Tool);
    assert_eq!(spec.ready, ReadyProbe::None);
    assert!(!e.registered, "registration is off in this writer");
}

#[test]
fn an_intact_shim_is_kept_with_a_stable_cdhash() {
    let w = World::new();
    let writer = w.writer();
    let first = writer.ensure(&game(), &w.rt, None).unwrap();
    let ino = |p: &Path| std::os::unix::fs::MetadataExt::ino(&fs::metadata(p).unwrap());
    let exe_ino = ino(first.shim.executable.as_path());
    let t0 = std::time::Instant::now();
    let second = writer.ensure(&game(), &w.rt, None).unwrap();
    eprintln!("ensure (unchanged) took {:?}", t0.elapsed());
    assert_eq!(second.change, Change::Unchanged);
    assert_eq!(second.cdhash, first.cdhash);
    assert_eq!(
        ino(second.shim.executable.as_path()),
        exe_ino,
        "not rewritten"
    );
    assert!(second.drift.is_empty());
    // Pre-warm until marked, then not again.
    assert!(second.prewarm.is_some());
    assert!(!writer.is_prewarmed(&second.shim));
    writer.mark_prewarmed(&second.shim).unwrap();
    assert!(writer.is_prewarmed(&second.shim));
    let third = writer.ensure(&game(), &w.rt, None).unwrap();
    assert_eq!(third.change, Change::Unchanged);
    assert!(third.prewarm.is_none());
    assert_eq!(writer.verify(&game(), &w.rt), Ok(()));
}

#[test]
fn title_and_icon_changes_are_drift_until_a_refresh() {
    let w = World::new();
    let writer = w.writer();
    let first = writer.ensure(&game(), &w.rt, None).unwrap();
    writer.mark_prewarmed(&first.shim).unwrap();
    let renamed = ShimTarget::game("fallout-shelter", "Fallout Shelter (2015)").unwrap();
    let icon = IconImage::new(2, 2, vec![200; 16]).unwrap();
    let kept = writer.ensure(&renamed, &w.rt, Some(&icon)).unwrap();
    assert_eq!(kept.change, Change::Unchanged);
    assert_eq!(kept.cdhash, first.cdhash);
    assert_eq!(
        kept.drift,
        vec![
            Drift::Title {
                bundle: "Fallout Shelter".into(),
                wanted: "Fallout Shelter (2015)".into()
            },
            Drift::Icon
        ]
    );
    let refreshed = writer
        .ensure_with(
            &renamed,
            &w.rt,
            Some(&icon),
            EnsureOptions {
                refresh_identity: true,
            },
        )
        .unwrap();
    assert!(matches!(refreshed.change, Change::Rebuilt(_)));
    assert_ne!(
        refreshed.cdhash, first.cdhash,
        "Info.plist is sealed into the cdhash"
    );
    assert!(refreshed.drift.is_empty());
    assert!(
        refreshed.prewarm.is_some(),
        "a rebuilt shim is pre-warmed again"
    );
    let facts = info::read(&refreshed.shim.bundle.as_path().join("Contents/Info.plist")).unwrap();
    assert_eq!(facts.name.as_deref(), Some("Fallout Shelter (2015)"));
    let strings = refreshed
        .shim
        .bundle
        .as_path()
        .join("Contents")
        .join(info::LOCALIZED_STRINGS);
    assert_eq!(
        info::read_strings(&strings)
            .unwrap()
            .display_name
            .as_deref(),
        Some("Fallout Shelter (2015)"),
        "the switcher follows a refreshed title"
    );
    assert_eq!(refreshed.shim.bundle, first.shim.bundle, "same path");
}

/// T6: a shim made before its game's icon was known gets it once, and keeps it after that.
#[test]
fn a_placeholder_is_replaced_once() {
    let w = World::new();
    let writer = w.writer();
    let target = ShimTarget::game("fallout-shelter", "Fallout Shelter").unwrap();
    let icon = IconImage::new(2, 2, vec![9; 16]).unwrap();
    assert!(writer.wants_icon(&target, &w.rt), "no bundle yet");
    writer.ensure(&target, &w.rt, None).unwrap();
    assert!(writer.wants_icon(&target, &w.rt), "the placeholder");
    let opts = EnsureOptions {
        refresh_identity: true,
    };
    let real = writer
        .ensure_with(&target, &w.rt, Some(&icon), opts)
        .unwrap();
    assert!(matches!(real.change, Change::Rebuilt(_)));
    assert!(!writer.wants_icon(&target, &w.rt), "its own icon");
}

/// Every kind of damage is rebuilt, and `wants_icon` says so first: the core reads a library
/// game's icon only when `wants_icon` asks, so a repair that `wants_icon` missed would put the
/// placeholder on the game and then rebuild a second time for the icon.
#[test]
fn damage_is_repaired_by_a_rebuild() {
    let w = World::new();
    let writer = w.writer();
    let icon = IconImage::new(2, 2, vec![42; 16]).unwrap();
    let first = writer.ensure(&game(), &w.rt, Some(&icon)).unwrap();
    assert!(
        !writer.wants_icon(&game(), &w.rt),
        "intact, with its own icon"
    );
    let bundle = first.shim.bundle.as_path().to_path_buf();
    type Damage<'a> = (&'static str, Box<dyn Fn() + 'a>);
    let cases: Vec<Damage> = vec![
        (
            "icon",
            Box::new(|| fs::remove_file(bundle.join("Contents/Resources/AppIcon.icns")).unwrap()),
        ),
        (
            "ntdll.so",
            Box::new(|| {
                let l = bundle.join("Contents/MacOS/ntdll.so");
                fs::remove_file(&l).unwrap();
                std::os::unix::fs::symlink("/nonexistent/ntdll.so", &l).unwrap();
            }),
        ),
        (
            "signature",
            Box::new(|| {
                let p = bundle.join("Contents/Resources/extra.txt");
                fs::write(p, b"tampered").unwrap();
            }),
        ),
        (
            "marker",
            Box::new(|| {
                let p = bundle.join("Contents/Info.plist");
                let t = fs::read_to_string(&p)
                    .unwrap()
                    .replace("WintomacShim", "Other");
                fs::write(&p, t).unwrap();
            }),
        ),
        (
            "loader",
            Box::new(|| fs::remove_file(bundle.join("Contents/MacOS/fallout-shelter")).unwrap()),
        ),
        (
            "localized name",
            Box::new(|| {
                fs::remove_file(bundle.join("Contents").join(info::LOCALIZED_STRINGS)).unwrap()
            }),
        ),
        (
            // Signed again, so only the display name tells it from an intact bundle.
            "display name",
            Box::new(|| {
                let p = bundle.join("Contents/Info.plist");
                let mut v = plist::Value::from_file(&p).unwrap();
                v.as_dictionary_mut()
                    .unwrap()
                    .insert("CFBundleDisplayName".into(), "Fallout Shelter".into());
                v.to_file_xml(&p).unwrap();
                codesign::sign(&bundle, &SigningIdentity::AdHoc, &SignOptions::default()).unwrap();
            }),
        ),
    ];
    for (what, damage) in cases {
        damage();
        assert!(writer.verify(&game(), &w.rt).is_err(), "{what}");
        assert!(
            writer.wants_icon(&game(), &w.rt),
            "{what}: rebuilt anyway, so the caller passes the game's icon again"
        );
        let e = writer.ensure(&game(), &w.rt, Some(&icon)).unwrap();
        assert!(
            matches!(&e.change, Change::Rebuilt(why) if !why.is_empty()),
            "{what}: {:?}",
            e.change
        );
        assert_eq!(writer.verify(&game(), &w.rt), Ok(()), "{what}");
        assert!(!writer.wants_icon(&game(), &w.rt), "{what}: the icon kept");
        codesign::verify(&bundle, false).unwrap();
    }
    // No build directory is left behind.
    let leftovers: Vec<String> = fs::read_dir(w.shims())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".build-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn a_new_runtime_digest_is_a_new_shim_and_prune_removes_the_old() {
    let w = World::new();
    let writer = w.writer();
    let old = writer.ensure(&game(), &w.rt, None).unwrap();
    writer.mark_prewarmed(&old.shim).unwrap();
    let rt2 = w.other_runtime();
    let new = writer.ensure(&game(), &rt2, None).unwrap();
    assert_eq!(new.change, Change::Created);
    assert_ne!(new.shim.bundle, old.shim.bundle);
    assert!(
        new.shim
            .bundle
            .as_str()
            .ends_with("fallout-shelter-5a5a5a5a.app")
    );
    assert_eq!(
        new.shim.bundle_id, old.shim.bundle_id,
        "one identity per game"
    );
    let removed = writer.prune(&game(), &rt2).unwrap();
    assert_eq!(removed, vec![old.shim.bundle.as_path().to_path_buf()]);
    assert!(!old.shim.bundle.as_path().exists());
    assert!(!writer.is_prewarmed(&old.shim));
    assert!(new.shim.bundle.as_path().exists());
    assert!(writer.prune(&game(), &rt2).unwrap().is_empty());
    // Another game's shims are not touched.
    let other = ShimTarget::game("fallout", "Fallout").unwrap();
    writer.ensure(&other, &w.rt, None).unwrap();
    assert!(writer.prune(&game(), &rt2).unwrap().is_empty());
    assert!(writer.bundle_path(&other, &w.rt).exists());
}

/// A game that leaves the library loses its shim on every runtime, and only its own.
#[test]
fn remove_game_removes_every_runtime_of_that_game_and_no_other() {
    let w = World::new();
    let (writer, ls) = faked(&w);
    let first = writer.ensure(&game(), &w.rt, None).unwrap();
    writer.mark_prewarmed(&first.shim).unwrap();
    let rt2 = w.other_runtime();
    let second = writer.ensure(&game(), &rt2, None).unwrap();
    // `fallout` is a prefix of `fallout-shelter`: it must not reach that game's shims, or they
    // this one's.
    let other = ShimTarget::game("fallout", "Fallout").unwrap();
    let kept = writer.ensure(&other, &w.rt, None).unwrap();

    let mut removed = writer.remove_game("fallout-shelter").unwrap();
    removed.sort();
    let mut wanted = vec![
        first.shim.bundle.as_path().to_path_buf(),
        second.shim.bundle.as_path().to_path_buf(),
    ];
    wanted.sort();
    assert_eq!(removed, wanted);
    assert!(!first.shim.bundle.as_path().exists());
    assert!(!second.shim.bundle.as_path().exists());
    assert!(!writer.is_prewarmed(&first.shim));
    assert_eq!(
        ls.registered(),
        vec![kept.shim.bundle.as_path().to_path_buf()],
        "both are unregistered, not only deleted, and the other game's stays"
    );
    assert!(kept.shim.bundle.as_path().exists());
    assert!(writer.remove_game("fallout-shelter").unwrap().is_empty());
}

/// `steam-client` names the Steam client's shims, never a game's: nothing is removed under it.
#[test]
fn remove_game_refuses_the_steam_clients_slug() {
    let w = World::new();
    let (writer, ls) = faked(&w);
    let client = writer
        .ensure(&ShimTarget::steam_client(), &w.rt, None)
        .unwrap();
    let e = writer.remove_game(STEAM_CLIENT_SLUG).unwrap_err();
    assert!(matches!(e, ShimError::InvalidTarget(_)), "{e:?}");
    assert!(client.shim.bundle.as_path().exists());
    assert_eq!(
        ls.registered(),
        vec![client.shim.bundle.as_path().to_path_buf()]
    );
}

/// The name `remove_game` walks, on any runtime and for that slug only.
#[test]
fn is_shim_of_reads_the_bundle_name() {
    let of = |name: &str, slug: &str| is_shim_of(Path::new(name), slug);
    assert!(of(
        "/data/shims/fallout-shelter-abcdef12.app",
        "fallout-shelter"
    ));
    assert!(of("fallout-0123abcd.app", "fallout"));
    assert!(!of("fallout-shelter-abcdef12.app", "fallout"));
    assert!(!of("fallout-abcdef1.app", "fallout"));
    assert!(!of("fallout-abcdefgh.app", "fallout"));
    assert!(!of("fallout-abcdef12", "fallout"));
    assert!(!of(".fallout-abcdef12.app", "fallout"));
    assert!(!of("falloutabcdef12.app", "fallout"));
}

#[test]
fn the_steam_client_shim_is_not_a_game() {
    let w = World::new();
    let e = w
        .writer()
        .ensure(&ShimTarget::steam_client(), &w.rt, None)
        .unwrap();
    assert_eq!(
        e.shim.bundle_id,
        "io.github.dsgallups.wintomac.test.steam-client"
    );
    assert!(
        e.shim
            .executable
            .as_str()
            .ends_with("Contents/MacOS/steam-client")
    );
    let text = fs::read_to_string(e.shim.bundle.as_path().join("Contents/Info.plist")).unwrap();
    assert!(text.contains("<string>Steam (Windows)</string>"));
    assert!(!text.contains("app-category.games"));
    assert!(!text.contains("LSSupportsGameMode"));
    assert!(text.contains("<string>steam-client</string>"));
    codesign::verify(e.shim.bundle.as_path(), false).unwrap();
    assert_eq!(
        ShimWriter::new("/x").bundle_id(&ShimTarget::steam_client()),
        "io.github.dsgallups.jmac.lib.steam-client"
    );
}

#[test]
fn targets_and_runtimes_are_validated() {
    assert!(
        ShimTarget::game("Fallout Shelter", "x").is_err(),
        "not a slug"
    );
    assert!(ShimTarget::game("", "x").is_err());
    assert!(
        ShimTarget::game("steam-client", "Steam").is_err(),
        "reserved"
    );
    assert!(ShimTarget::game("ok", "  ").is_err());
    assert!(ShimTarget::game("ok", "a\nb").is_err());
    let t = ShimTarget::game("ok", "  Padded  ").unwrap();
    assert_eq!(t.title(), "Padded");
    assert_eq!(t.kind(), ShimKind::Game);

    let w = World::new();
    // A relative root is refused.
    let e = ShimWriter::new("relative/shims")
        .ensure(&game(), &w.rt, None)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // A runtime without its loader.
    let mut broken = w.rt.clone();
    broken.loader = fixtures::path(w.data.join("missing/wine"));
    let e = w.writer().ensure(&game(), &broken, None).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound, "{e}");
    assert_eq!(CoreError::from(e).kind, ErrorKind::NotFound);
    // A lane that needs an entitlement cannot be signed ad hoc (§20).
    let mut fex = w.rt.clone();
    fex.spec.requires_entitlement = Some("com.apple.developer.cross-architecture-support".into());
    let e = w.writer().ensure(&game(), &fex, None).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e}");
    // So is a Developer ID (the M9 seam).
    let e = w
        .writer()
        .with_signing(SigningIdentity::DeveloperId {
            team: "ABCDE12345".into(),
        })
        .ensure(&game(), &w.rt, None)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e}");
    assert!(!w.writer().bundle_path(&game(), &w.rt).exists());
}

#[test]
fn concurrent_ensures_build_once() {
    let w = World::new();
    let writer = w.writer();
    let changes: Vec<Change> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..4)
            .map(|_| s.spawn(|| writer.ensure(&game(), &w.rt, None).unwrap().change))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        changes.iter().filter(|c| **c == Change::Created).count(),
        1,
        "{changes:?}"
    );
    assert_eq!(
        changes.iter().filter(|c| **c == Change::Unchanged).count(),
        3,
        "{changes:?}"
    );
}

#[test]
fn a_loader_reached_through_a_symlink_is_cloned_as_a_file() {
    let w = World::new();
    // Re-point the fake runtime's loader at a symlink to the real file.
    let real = w.data.join("real-loader");
    fs::copy("/usr/bin/true", &real).unwrap();
    let mut rt = w.rt.clone();
    let link = w.data.join("loader-link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    rt.loader = fixtures::path(&link);
    let e = w.writer().ensure(&game(), &rt, None).unwrap();
    let md = fs::symlink_metadata(e.shim.executable.as_path()).unwrap();
    assert!(md.file_type().is_file(), "{md:?}");
    codesign::verify(e.shim.bundle.as_path(), false).unwrap();
}

#[test]
fn a_crashed_build_is_swept() {
    let w = World::new();
    let writer = w.writer();
    let rt8 = w.rt.spec.artifact.sha8();
    let junk = w
        .shims()
        .join(format!(".fallout-shelter-{rt8}.build-1-2/Contents"));
    fs::create_dir_all(&junk).unwrap();
    fs::set_permissions(&junk, fs::Permissions::from_mode(0o555)).unwrap();
    writer.ensure(&game(), &w.rt, None).unwrap();
    assert!(!junk.parent().unwrap().exists());
}

#[test]
fn icon_from_the_game_is_used() {
    let w = World::new();
    let mut px = Vec::new();
    for _ in 0..(32 * 32) {
        px.extend_from_slice(&[10, 200, 30, 255]);
    }
    let icon = IconImage::new(32, 32, px).unwrap();
    let e = w.writer().ensure(&game(), &w.rt, Some(&icon)).unwrap();
    let bytes = fs::read(
        e.shim
            .bundle
            .as_path()
            .join("Contents/Resources/AppIcon.icns"),
    )
    .unwrap();
    assert_eq!(bytes, icns::encode(&icon).unwrap());
    // iconutil reads it back into an iconset (the system's own validator).
    let out_dir = w.data.join("AppIcon.iconset");
    let r = std::process::Command::new("/usr/bin/iconutil")
        .args(["-c", "iconset", "-o"])
        .arg(&out_dir)
        .arg(
            e.shim
                .bundle
                .as_path()
                .join("Contents/Resources/AppIcon.icns"),
        )
        .output()
        .unwrap();
    assert!(r.status.success(), "{r:?}");
    assert!(out_dir.join("icon_512x512@2x.png").is_file());
    assert!(out_dir.join("icon_16x16.png").is_file());
}

/// Turns a current bundle into what schema 1 wrote (the M3 sitting's shims): the title as the
/// unlocalized `CFBundleDisplayName`, no localization, `Schema` 1, signed again, so only the
/// schema tells it from an intact bundle.
fn downgrade_to_schema_1(bundle: &Path) {
    let plist = bundle.join("Contents/Info.plist");
    let mut v = plist::Value::from_file(&plist).unwrap();
    let d = v.as_dictionary_mut().unwrap();
    let title = d
        .get("CFBundleName")
        .and_then(plist::Value::as_string)
        .unwrap()
        .to_owned();
    d.insert("CFBundleDisplayName".into(), plist::Value::String(title));
    d.remove("LSHasLocalizedDisplayName");
    d.remove("CFBundleDevelopmentRegion");
    let m = d
        .get_mut(info::MARKER_KEY)
        .and_then(plist::Value::as_dictionary_mut)
        .unwrap();
    m.insert("Schema".into(), plist::Value::Integer(1u64.into()));
    v.to_file_xml(&plist).unwrap();
    fs::remove_dir_all(bundle.join("Contents/Resources/en.lproj")).unwrap();
    codesign::sign(bundle, &SigningIdentity::AdHoc, &SignOptions::default()).unwrap();
    codesign::verify(bundle, false).unwrap();
}

/// The upgrade path of row 37's finding: a shim written by schema 1 (its file name in the
/// switcher) is rebuilt in place on the next `ensure`, at the same path and bundle id, registered
/// again (LaunchServices re-reads the name) and pre-warmed again; and since it is rebuilt anyway,
/// `wants_icon` asks for the game's icon, so the rebuild does not fall back to the placeholder.
#[test]
fn a_schema_1_shim_is_rebuilt_in_place_with_the_localized_name() {
    let w = World::new();
    let (writer, ls) = faked(&w);
    let icon = IconImage::new(2, 2, vec![77; 16]).unwrap();
    let old = writer.ensure(&game(), &w.rt, Some(&icon)).unwrap();
    let bundle = old.shim.bundle.as_path().to_path_buf();
    downgrade_to_schema_1(&bundle);
    let old_cdhash = codesign::info(&bundle).unwrap().cdhash;
    writer.mark_prewarmed(&old.shim).unwrap();
    assert!(writer.is_prewarmed(&old.shim));
    assert!(
        writer.wants_icon(&game(), &w.rt),
        "a stale layout is rebuilt, so the caller reads the icon"
    );
    assert!(writer.verify(&game(), &w.rt).is_err());

    let new = writer.ensure(&game(), &w.rt, Some(&icon)).unwrap();
    assert!(
        matches!(&new.change, Change::Rebuilt(why) if why.contains("schema 1")),
        "{:?}",
        new.change
    );
    assert_eq!(new.shim, old.shim, "same path, executable and bundle id");
    assert_ne!(new.cdhash, old_cdhash);
    assert!(new.registered);
    assert_eq!(
        ls.calls()
            .iter()
            .filter(|(c, b, _)| *c == "register" && *b == bundle)
            .count(),
        2,
        "created, then registered again after the rebuild: {:?}",
        ls.calls()
    );
    assert!(new.prewarm.is_some(), "a new cdhash is pre-warmed again");
    let facts = info::read(&bundle.join("Contents/Info.plist")).unwrap();
    assert_eq!(facts.marker.as_ref().map(|m| m.schema), Some(SHIM_SCHEMA));
    let rt8 = w.rt.spec.artifact.sha8();
    assert_eq!(
        facts.display_name.as_deref(),
        Some(format!("fallout-shelter-{rt8}").as_str())
    );
    assert!(facts.localized);
    assert_eq!(
        facts.marker.map(|m| m.icon_sha256),
        Some(icon_source(&game(), Some(&icon)).1),
        "the game's icon, not the placeholder"
    );
    assert!(!writer.wants_icon(&game(), &w.rt));
    assert_eq!(writer.verify(&game(), &w.rt), Ok(()));
    let again = writer.ensure(&game(), &w.rt, None).unwrap();
    assert_eq!(again.change, Change::Unchanged);
}

/// A bundle whose display name is not its file name shows the file name in Finder, the Dock and
/// Cmd+Tab (LaunchServices ignores the localized title then), so `inspect` rebuilds it.
#[test]
fn a_display_name_that_is_not_the_file_name_is_rebuilt() {
    let w = World::new();
    let writer = w.writer();
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    let bundle = e.shim.bundle.as_path().to_path_buf();
    let plist = bundle.join("Contents/Info.plist");
    let mut v = plist::Value::from_file(&plist).unwrap();
    v.as_dictionary_mut()
        .unwrap()
        .insert("CFBundleDisplayName".into(), "Fallout Shelter".into());
    v.to_file_xml(&plist).unwrap();
    codesign::sign(&bundle, &SigningIdentity::AdHoc, &SignOptions::default()).unwrap();
    let why = writer.verify(&game(), &w.rt).unwrap_err();
    assert!(why.contains("display name"), "{why}");
    let again = writer.ensure(&game(), &w.rt, None).unwrap();
    assert!(
        matches!(again.change, Change::Rebuilt(_)),
        "{:?}",
        again.change
    );
    assert_eq!(writer.verify(&game(), &w.rt), Ok(()));
}

/// The name LaunchServices gives `bundle` in this session: what Finder lists and what the Dock and
/// the Cmd+Tab switcher show for the running app (`NSFileManager.displayNameAtPath:`, through JXA,
/// bounded). With "Show all filename extensions" on, Finder's names end in `.app`.
fn ls_display_name(bundle: &Path) -> String {
    let script = "ObjC.import('Foundation'); function run(argv) { \
                  return ObjC.unwrap($.NSFileManager.defaultManager.displayNameAtPath(argv[0])); }";
    let out = wtm_sys::spawn::run_tool(
        "/usr/bin/osascript",
        &["-l", "JavaScript", "-e", script, &bundle.to_string_lossy()],
        Duration::from_secs(30),
    )
    .unwrap();
    let name = out.stdout.trim();
    name.strip_suffix(".app").unwrap_or(name).to_owned()
}

/// Row 37 of the M3 sitting, on the real LaunchServices with no Wine: Cmd+Tab showed
/// "fallout-shelter-67e29fb3" for a bundle whose `CFBundleName` and `CFBundleDisplayName` were
/// "Fallout Shelter". Registered as `ensure` registers it, the bundle is named by its title (and
/// the "Steam (Windows)" shim by its own), while its path keeps the unique `<slug>-<rt8>.app`.
#[test]
fn launchservices_names_the_shim_by_its_title() {
    let w = World::new();
    let root = ls_visible_dir();
    let ns = format!(
        "io.github.dsgallups.wintomac.test.n{}",
        wtm_sys::procinfo::now_micros()
    );
    let writer = ShimWriter::new(root.path()).with_namespace(&ns);
    let spooky =
        ShimTarget::game("spooky-s-jump-scare-mansion", "Spooky's Jump Scare Mansion").unwrap();
    let targets = [
        (game(), "Fallout Shelter"),
        (spooky, "Spooky's Jump Scare Mansion"),
        (ShimTarget::steam_client(), STEAM_CLIENT_TITLE),
    ];
    let mut seen = Vec::new();
    for (target, _) in &targets {
        let e = writer.ensure(target, &w.rt, None).unwrap();
        assert!(e.registered);
        let b = e.shim.bundle.as_path().to_path_buf();
        seen.push((ls_display_name(&b), b));
    }
    for (_, b) in &seen {
        writer.remove(b).unwrap();
    }
    let rt8 = w.rt.spec.artifact.sha8();
    for ((target, title), (name, bundle)) in targets.iter().zip(&seen) {
        assert_eq!(name, title, "{}", bundle.display());
        assert_eq!(
            bundle.file_name().map(|n| n.to_string_lossy().into_owned()),
            Some(format!("{}-{rt8}.app", target.slug()))
        );
    }
}

/// The path every existing shim takes on the upgrade, on the real LaunchServices with no Wine: a
/// schema 1 bundle that LaunchServices already knows under its file name (the sitting's state) is
/// rebuilt in place by `ensure` (`renamex_np` swap, then `lsregister -f` at the same path), and
/// that same path is then named by its title.
#[test]
fn launchservices_renames_a_schema_1_shim_rebuilt_in_place() {
    let w = World::new();
    let root = ls_visible_dir();
    let ns = format!(
        "io.github.dsgallups.wintomac.test.u{}",
        wtm_sys::procinfo::now_micros()
    );
    let writer = ShimWriter::new(root.path()).with_namespace(&ns);
    let first = writer.ensure(&game(), &w.rt, None).unwrap();
    let bundle = first.shim.bundle.as_path().to_path_buf();
    downgrade_to_schema_1(&bundle);
    // What a schema 1 writer registered, and so what LaunchServices holds for it.
    let registered = LaunchServices.register(&bundle);
    let before = ls_display_name(&bundle);
    let upgraded = writer.ensure(&game(), &w.rt, None);
    let after = ls_display_name(&bundle);
    writer.remove(&bundle).unwrap();

    registered.unwrap();
    let rt8 = w.rt.spec.artifact.sha8();
    assert_eq!(
        before,
        format!("fallout-shelter-{rt8}"),
        "the schema 1 layout shows its file name (M3 sitting, row 37)"
    );
    let upgraded = upgraded.unwrap();
    assert!(
        matches!(&upgraded.change, Change::Rebuilt(why) if why.contains("schema 1")),
        "{:?}",
        upgraded.change
    );
    assert!(upgraded.registered, "registered again after the swap");
    assert_eq!(upgraded.shim, first.shim, "the same path and bundle id");
    assert_eq!(
        after, "Fallout Shelter",
        "the rebuilt bundle at the same path is named by its title"
    );
}

/// A scratch root LaunchServices answers queries for (temp dirs are registered but never
/// returned, see `wtm_sys::lsregister`).
fn ls_visible_dir() -> tempfile::TempDir {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/wtm-shim-ls");
    fs::create_dir_all(&base).unwrap();
    tempfile::Builder::new()
        .prefix("shims-")
        .tempdir_in(base)
        .unwrap()
}

#[test]
fn registration_follows_the_bundle() {
    let w = World::new();
    let root = ls_visible_dir();
    let ns = format!(
        "io.github.dsgallups.wintomac.test.r{}",
        wtm_sys::procinfo::now_micros()
    );
    let writer = ShimWriter::new(root.path()).with_namespace(&ns);
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    assert!(e.registered);
    let registered = lsregister::is_registered(&e.shim.bundle_id, e.shim.bundle.as_path());
    let verified = writer.verify(&game(), &w.rt);
    let again = writer.ensure(&game(), &w.rt, None).unwrap();
    writer.remove(e.shim.bundle.as_path()).unwrap();
    assert!(
        registered,
        "{:?}",
        lsregister::registered_paths(&e.shim.bundle_id)
    );
    assert_eq!(verified, Ok(()));
    assert!(
        !again.registered,
        "an intact, registered shim is not re-registered"
    );
    assert!(!e.shim.bundle.as_path().exists());
    assert!(!lsregister::is_registered(
        &e.shim.bundle_id,
        e.shim.bundle.as_path()
    ));
}

/// A LaunchServices stand-in that records each call with whether the bundle directory existed
/// at that moment, and answers like `lsregister`: `-u` of a path it never registered fails when
/// the path is missing.
#[derive(Debug, Default)]
struct FakeLs {
    calls: std::sync::Mutex<Vec<(&'static str, PathBuf, bool)>>,
    registered: std::sync::Mutex<std::collections::BTreeSet<PathBuf>>,
    time_out_unregister: std::sync::atomic::AtomicBool,
}

impl FakeLs {
    fn record(&self, call: &'static str, bundle: &Path) {
        let exists = fs::symlink_metadata(bundle).is_ok();
        self.calls
            .lock()
            .unwrap()
            .push((call, bundle.to_path_buf(), exists));
    }

    fn calls(&self) -> Vec<(&'static str, PathBuf, bool)> {
        self.calls.lock().unwrap().clone()
    }

    fn registered(&self) -> Vec<PathBuf> {
        self.registered.lock().unwrap().iter().cloned().collect()
    }
}

impl Registrar for FakeLs {
    fn register(&self, bundle: &Path) -> Result<(), ToolError> {
        self.record("register", bundle);
        self.registered.lock().unwrap().insert(bundle.to_path_buf());
        Ok(())
    }

    fn unregister(&self, bundle: &Path) -> Result<(), ToolError> {
        self.record("unregister", bundle);
        if self
            .time_out_unregister
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ToolError::TimedOut {
                tool: "lsregister".into(),
                after: Duration::from_secs(60),
            });
        }
        let known = self.registered.lock().unwrap().remove(bundle);
        if known || bundle.exists() {
            Ok(())
        } else {
            Err(ToolError::Failed {
                tool: "lsregister".into(),
                status: "exit status: 1".into(),
                stdout: String::new(),
                stderr: format!("failed to scan {}: -10814", bundle.display()),
            })
        }
    }

    fn is_registered(&self, _bundle_id: &str, bundle: &Path) -> bool {
        self.registered.lock().unwrap().contains(bundle)
    }
}

fn faked(w: &World) -> (ShimWriter, Arc<FakeLs>) {
    let ls = Arc::new(FakeLs::default());
    let writer = ShimWriter::new(w.shims())
        .with_namespace("io.github.dsgallups.wintomac.test")
        .with_registrar(ls.clone());
    (writer, ls)
}

#[test]
fn remove_unregisters_before_it_deletes() {
    let w = World::new();
    let (writer, ls) = faked(&w);
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    assert!(e.registered);
    let bundle = e.shim.bundle.as_path().to_path_buf();
    writer.remove(&bundle).unwrap();
    assert_eq!(
        ls.calls(),
        vec![
            ("register", bundle.clone(), true),
            ("unregister", bundle.clone(), true),
        ],
        "unregistered while the bundle was still there"
    );
    assert!(!bundle.exists());
    assert!(ls.registered().is_empty());
}

#[test]
fn remove_unregisters_a_bundle_whose_directory_is_already_gone() {
    // Attended run 2, row 5: the case directory, shim included, was deleted before the shim's
    // removal, which then returned early and left the bundle id registered.
    let w = World::new();
    let (writer, ls) = faked(&w);
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    writer.mark_prewarmed(&e.shim).unwrap();
    let bundle = e.shim.bundle.as_path().to_path_buf();
    ShimWriter::remove_tree(&bundle).unwrap();
    writer.remove(&bundle).unwrap();
    assert_eq!(
        ls.calls().last(),
        Some(&("unregister", bundle.clone(), false)),
        "{:?}",
        ls.calls()
    );
    assert!(ls.registered().is_empty(), "{:?}", ls.registered());
    assert!(!writer.prewarm_marker(&bundle).exists());
    // A second removal finds nothing registered and nothing on disk: still fine.
    writer.remove(&bundle).unwrap();
    // So is a shim that never existed.
    writer
        .remove(&w.shims().join("never-12345678.app"))
        .unwrap();
    assert_eq!(ls.calls().len(), 4, "{:?}", ls.calls());
}

#[test]
fn a_failed_unregister_keeps_the_bundle() {
    let w = World::new();
    let (writer, ls) = faked(&w);
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    let bundle = e.shim.bundle.as_path().to_path_buf();
    ls.time_out_unregister
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let err = writer.remove(&bundle).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Timeout, "{err}");
    assert!(
        bundle.exists(),
        "deleting it now would leave a stale registration"
    );
    // A missing bundle whose unregister times out is an error too, not "nothing to forget".
    let gone = w.shims().join("gone-12345678.app");
    assert_eq!(writer.remove(&gone).unwrap_err().kind(), ErrorKind::Timeout);
    ls.time_out_unregister
        .store(false, std::sync::atomic::Ordering::SeqCst);
    writer.remove(&bundle).unwrap();
    assert!(!bundle.exists());
    assert!(ls.registered().is_empty());
}

#[test]
fn shim_registrations_are_shims_under_the_roots() {
    let dir = tempfile::tempdir().unwrap();
    // As given (`/var/folders/…`); the database holds resolved paths (`/private/var/…`).
    let given = dir.path().to_path_buf();
    let real = fs::canonicalize(&given).unwrap();
    let data = given.join("data");
    let dev = given.join("dev");
    let custom = given.join("custom");
    let live = real.join("data/shims/live-67e29fb3.app");
    fs::create_dir_all(&live).unwrap();
    fs::create_dir_all(&custom).unwrap();
    let p = |s: &str| real.join(s);
    let dumped = vec![
        live.clone(),
        p("data/shims/gone-67e29fb3.app"),
        p("data/shims/.gone-67e29fb3.app.build-1-2"),
        p("data/shims/sub/nested.app"),
        p("data/other/elsewhere.app"),
        p("dev/it/1793-1/native_feel_x/shims/d3d11tri-wp15-67e29fb3.app"),
        p("dev/it/1793-1/launch_y/data/shims/crashtest-67e29fb3.app"),
        p("custom/steam-client-67e29fb3.app"),
        p("outside/shims/not-ours.app"),
        PathBuf::from("/Applications/Safari.app"),
        live.clone(),
    ];
    let got = shim_registrations(&dumped, &[data.clone(), dev.clone(), custom.clone()]);
    let want = vec![
        Registration {
            path: p("custom/steam-client-67e29fb3.app"),
            exists: false,
        },
        Registration {
            path: p("data/shims/gone-67e29fb3.app"),
            exists: false,
        },
        Registration {
            path: live.clone(),
            exists: true,
        },
        Registration {
            path: p("dev/it/1793-1/launch_y/data/shims/crashtest-67e29fb3.app"),
            exists: false,
        },
        Registration {
            path: p("dev/it/1793-1/native_feel_x/shims/d3d11tri-wp15-67e29fb3.app"),
            exists: false,
        },
    ];
    assert_eq!(got, want);
    // A writer's own root, whatever its name.
    assert_eq!(
        shim_registrations(&dumped, std::slice::from_ref(&custom)),
        vec![want[0].clone()]
    );
    assert!(shim_registrations(&dumped, &[given.join("nothing")]).is_empty());
}

/// Attended run 2, row 5 on the real LaunchServices, with no Wine and no GPU: a shim registered
/// under `$DEV/it` whose case directory is deleted first (as `WineCase::finish` deletes a
/// passing case's directory, shim included) is listed as stale by `lsregister -dump`, and
/// `remove` still unregisters it.
///
/// LaunchServices usually keeps such a bundle listed, but now and then drops it by itself before
/// it is listed (3 runs in about 70 in review). That attempt cannot show the stale listing, so it
/// is redone with a fresh case directory (a new bundle path and bundle id), up to `ATTEMPTS`
/// times; past that the test reports itself inconclusive. A raw dump tells such a drop from a
/// listing that missed the bundle: LaunchServices never lists a deleted bundle again once it
/// dropped it, so a later dump that lists it means an earlier listing missed it. Every attempt
/// ends with nothing of its case registered.
#[test]
fn removal_unregisters_a_deleted_shim_under_dev() {
    const ATTEMPTS: u32 = 5;
    let w = World::new();
    let dev = wtm_testkit::locks::dev_dir(&wtm_testkit::locks::SystemHost::new()).unwrap();
    let base = dev.join("it");
    fs::create_dir_all(&base).unwrap();
    for attempt in 1..=ATTEMPTS {
        if stale_shim_attempt(&w, &dev, &base, attempt) {
            return;
        }
    }
    eprintln!(
        "INCONCLUSIVE: LaunchServices dropped the deleted shim by itself in all {ATTEMPTS} \
         attempts, so the stale listing was not shown; remove left nothing registered"
    );
}

/// One attempt of [`removal_unregisters_a_deleted_shim_under_dev`]: `true` when LaunchServices
/// still listed the deleted shim, so both stale listings were checked.
fn stale_shim_attempt(w: &World, dev: &Path, base: &Path, attempt: u32) -> bool {
    let case = tempfile::Builder::new()
        .prefix("wtm-shim-stale-")
        .tempdir_in(base)
        .unwrap();
    let case_dir = fs::canonicalize(case.path()).unwrap();
    let ns = format!(
        "io.github.dsgallups.wintomac.test.s{}",
        wtm_sys::procinfo::now_micros()
    );
    let writer = ShimWriter::new(case_dir.join("shims")).with_namespace(&ns);
    let e = writer.ensure(&game(), &w.rt, None).unwrap();
    let bundle = e.shim.bundle.as_path().to_path_buf();
    /// LaunchServices forgets the bundle whatever the test does (dropped before `case`).
    struct Forget(PathBuf);
    impl Drop for Forget {
        fn drop(&mut self) {
            let _ = lsregister::unregister(&self.0);
        }
    }
    let _forget = Forget(bundle.clone());
    assert!(e.registered);
    // The whole case directory goes, not only the bundle: when only the bundle directory goes,
    // LaunchServices often notices and drops the entry by itself (`wtm_sys::lsregister`).
    ShimWriter::remove_tree(&case_dir).unwrap();
    let t0 = Instant::now();
    let stale = stale_registrations(&[dev.to_path_buf()]).unwrap();
    let took = t0.elapsed();
    let mine = writer.stale_registrations().unwrap();
    let listed = stale.contains(&bundle) && mine == [bundle.clone()];
    // A listing missed the bundle: LaunchServices' own view, taken after both, says whether it
    // had dropped the bundle (not listed now) or a listing missed one it still had.
    let still_listed = !listed && lsregister::dump_bundle_paths().unwrap().contains(&bundle);
    writer.remove(&bundle).unwrap();
    let after = registrations(std::slice::from_ref(&case_dir)).unwrap();
    eprintln!(
        "attempt {attempt}: stale shim registrations under {}: {} ({took:?})",
        dev.display(),
        stale.len()
    );
    assert!(after.is_empty(), "still registered: {after:?}");
    assert!(mine.iter().all(|p| *p == bundle), "{mine:?}");
    assert!(
        !still_listed,
        "LaunchServices still lists {} but a stale listing missed it: under $DEV {stale:#?}, \
         under the writer's root {mine:?}",
        bundle.display()
    );
    if !listed {
        eprintln!(
            "attempt {attempt}: LaunchServices dropped the deleted shim by itself (listed under \
             $DEV: {}, under the writer's root: {}); retrying with a fresh shim",
            stale.contains(&bundle),
            !mine.is_empty()
        );
    }
    listed
}
