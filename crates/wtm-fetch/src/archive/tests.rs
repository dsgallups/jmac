//! Hostile and well-formed archive fixtures, built in memory (§8.1 steps 4 and 5).

use super::*;
use std::os::unix::fs::MetadataExt as _;

fn never() -> bool {
    false
}

/// One tar entry with a raw (unvalidated) name.
enum T<'a> {
    File(&'a str, u32, &'a [u8]),
    Dir(&'a str, u32),
    Sym(&'a str, &'a str),
    Hard(&'a str, &'a str),
    Kind(&'a str, tar::EntryType),
}

fn raw_header(name: &str, kind: tar::EntryType, mode: u32, size: u64, link: &str) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    {
        let old = h.as_old_mut();
        old.name[..name.len()].copy_from_slice(name.as_bytes());
        old.linkname[..link.len()].copy_from_slice(link.as_bytes());
    }
    h.set_entry_type(kind);
    h.set_mode(mode);
    h.set_size(size);
    h.set_mtime(0);
    h.set_cksum();
    h
}

fn tar_bytes(entries: &[T<'_>]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for e in entries {
        let (h, data): (tar::Header, &[u8]) = match e {
            T::File(n, m, d) => (
                raw_header(n, tar::EntryType::Regular, *m, d.len() as u64, ""),
                d,
            ),
            T::Dir(n, m) => (raw_header(n, tar::EntryType::Directory, *m, 0, ""), &[]),
            T::Sym(n, t) => (raw_header(n, tar::EntryType::Symlink, 0o777, 0, t), &[]),
            T::Hard(n, t) => (raw_header(n, tar::EntryType::Link, 0o644, 0, t), &[]),
            T::Kind(n, k) => (raw_header(n, *k, 0o644, 0, ""), &[]),
        };
        b.append(&h, data).unwrap();
    }
    b.into_inner().unwrap()
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    fs::write(&p, bytes).unwrap();
    p
}

fn src(path: &Path, format: ArchiveFormat, unpacked: u64) -> Source<'_> {
    Source {
        path,
        format,
        file_name: "SteamSetup.exe",
        single_file_exec: false,
        limits: Limits::for_archive(1, Some(unpacked)),
    }
}

fn scan_tar(entries: &[T<'_>]) -> Result<ScanReport> {
    let t = tempfile::tempdir().unwrap();
    let p = write(t.path(), "a.tar", &tar_bytes(entries));
    scan(src(&p, ArchiveFormat::Tar, 1 << 20), &never)
}

fn refused(r: Result<ScanReport>, why: &str) {
    match r {
        Err(FetchError::Hostile { why: w, .. }) => assert!(w.contains(why), "{w:?} lacks {why:?}"),
        other => panic!("expected a refusal ({why}), got {other:?}"),
    }
}

#[test]
fn hostile_tar_entries_are_refused() {
    refused(
        scan_tar(&[T::File("/etc/passwd", 0o644, b"x")]),
        "absolute path",
    );
    refused(scan_tar(&[T::File("../escape", 0o644, b"x")]), "`..`");
    refused(scan_tar(&[T::File("a/../../x", 0o644, b"x")]), "`..`");
    refused(scan_tar(&[T::Sym("link", "../../etc")]), "leaves the root");
    refused(
        scan_tar(&[T::Sym("deep/er/link", "../../../x")]),
        "leaves the root",
    );
    refused(scan_tar(&[T::Sym("link", "/etc")]), "absolute link target");
    refused(
        scan_tar(&[
            T::Dir("sub", 0o755),
            T::Sym("dir", "sub"),
            T::File("dir/file", 0o644, b"x"),
        ]),
        "writes through the link dir",
    );
    refused(scan_tar(&[T::File("tool", 0o4755, b"x")]), "setuid");
    refused(scan_tar(&[T::File("tool", 0o2755, b"x")]), "setgid");
    refused(
        scan_tar(&[T::Kind("dev/null", tar::EntryType::Char)]),
        "device",
    );
    refused(
        scan_tar(&[T::Kind("disk", tar::EntryType::Block)]),
        "device",
    );
    refused(scan_tar(&[T::Kind("pipe", tar::EntryType::Fifo)]), "FIFO");
    refused(
        scan_tar(&[T::Hard("h", "missing")]),
        "not an earlier regular file",
    );
    refused(scan_tar(&[T::Hard("h", "../../etc/passwd")]), "`..`");
    refused(
        scan_tar(&[T::File("a", 0o644, b"1"), T::File("a", 0o644, b"2")]),
        "duplicate",
    );
    refused(
        scan_tar(&[T::File("a", 0o644, b"1"), T::File("a/b", 0o644, b"2")]),
        "is a file",
    );
    refused(
        scan_tar(&[T::File("receipt.toml", 0o644, b"x")]),
        "store writes itself",
    );
    refused(
        scan_tar(&[T::File("tab\tname", 0o644, b"x")]),
        "control character",
    );
    // Inside links are fine; so are repeated directories and a ./ prefix.
    let ok = scan_tar(&[
        T::Dir("./", 0o755),
        T::Dir("lib", 0o755),
        T::Dir("lib/", 0o755),
        T::File("./lib/libfoo.1.dylib", 0o755, b"x"),
        T::Sym("lib/libfoo.dylib", "libfoo.1.dylib"),
        T::Sym("lib/up", "../lib/libfoo.1.dylib"),
        T::Hard("lib/hard", "lib/libfoo.1.dylib"),
    ])
    .unwrap();
    assert_eq!(
        (ok.files, ok.dirs, ok.symlinks, ok.hardlinks, ok.total),
        (1, 1, 2, 1, 1)
    );
}

#[test]
fn an_expansion_bomb_is_refused_before_anything_is_written() {
    let t = tempfile::tempdir().unwrap();
    let big = vec![0u8; 1000];
    let p = write(
        t.path(),
        "bomb.tar",
        &tar_bytes(&[T::File("zeros", 0o644, &big)]),
    );
    // unpacked_size 600: the cap is 900 bytes.
    refused(
        scan(src(&p, ArchiveFormat::Tar, 600), &never),
        "expands beyond",
    );
    let dest = t.path().join("dest");
    fs::create_dir(&dest).unwrap();
    assert!(extract(src(&p, ArchiveFormat::Tar, 600), &dest, &never, &mut |_| {}).is_err());
    assert!(
        !dest.join("zeros").exists(),
        "the refusal comes before the write"
    );
    scan(src(&p, ArchiveFormat::Tar, 1000), &never).unwrap();
}

fn zip_bytes(entries: &[(&str, Option<u32>, &[u8], bool)]) -> Vec<u8> {
    use zip::write::{SimpleFileOptions, ZipWriter};
    let mut w = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, mode, data, symlink) in entries {
        let mut o =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        if let Some(m) = mode {
            o = o.unix_permissions(*m);
        }
        if *symlink {
            w.add_symlink(*name, std::str::from_utf8(data).unwrap(), o)
                .unwrap();
        } else if name.ends_with('/') {
            w.add_directory(*name, o).unwrap();
        } else {
            w.start_file(*name, o).unwrap();
            w.write_all(data).unwrap();
        }
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn hostile_zip_entries_are_refused() {
    let t = tempfile::tempdir().unwrap();
    let scan_zip = |name: &str, bytes: Vec<u8>| {
        let p = write(t.path(), name, &bytes);
        scan(src(&p, ArchiveFormat::Zip, 1 << 20), &never)
    };
    refused(
        scan_zip("a.zip", zip_bytes(&[("../evil", None, b"x", false)])),
        "`..`",
    );
    refused(
        scan_zip("b.zip", zip_bytes(&[("/evil", None, b"x", false)])),
        "absolute",
    );
    refused(
        scan_zip("c.zip", zip_bytes(&[("link", None, b"../../x", true)])),
        "leaves the root",
    );
    // The zip writer masks permissions to 0o777, so set the setuid bit in the central directory.
    let mut suid = zip_bytes(&[("tool", Some(0o755), b"x", false)]);
    let cd = suid.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    suid[cd + 38..cd + 42].copy_from_slice(&((0o104755u32) << 16).to_le_bytes());
    refused(scan_zip("d.zip", suid), "setuid");
    refused(
        scan_zip(
            "e.zip",
            zip_bytes(&[("big", None, &vec![0u8; 3 << 20], false)]),
        ),
        "expands beyond",
    );
    let ok = scan_zip(
        "ok.zip",
        zip_bytes(&[
            ("Shaders/", None, b"", false),
            ("Shaders/crt/a.glsl", None, b"glsl", false),
            ("ddraw.dll", None, b"MZ", false),
            ("DepotDownloader", Some(0o755), b"\xcf\xfa\xed\xfe", false),
            ("alias", None, b"ddraw.dll", true),
        ]),
    )
    .unwrap();
    assert_eq!((ok.files, ok.dirs, ok.symlinks), (3, 1, 1));
}

/// The same tree in every format.
fn good_entries() -> Vec<T<'static>> {
    vec![
        T::Dir("v0.80", 0o700),
        T::Dir("v0.80/x86_64-windows", 0o755),
        T::File("v0.80/x86_64-windows/d3d11.dll", 0o600, b"MZ d3d11"),
        T::File("v0.80/bin/tool", 0o777, b"#!/bin/sh\n"),
        T::Sym("v0.80/x86_64-windows/dxgi.dll", "d3d11.dll"),
        T::Hard("v0.80/copy.dll", "v0.80/x86_64-windows/d3d11.dll"),
    ]
}

fn compress(format: ArchiveFormat, tar: &[u8]) -> Vec<u8> {
    match format {
        ArchiveFormat::Tar => tar.to_vec(),
        ArchiveFormat::TarGz => {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(tar).unwrap();
            e.finish().unwrap()
        }
        ArchiveFormat::TarXz => {
            let mut e = liblzma::write::XzEncoder::new(Vec::new(), 1);
            e.write_all(tar).unwrap();
            e.finish().unwrap()
        }
        ArchiveFormat::TarZst => zstd::stream::encode_all(tar, 1).unwrap(),
        _ => unreachable!(),
    }
}

#[test]
fn every_tar_format_extracts_with_masked_modes_and_a_matching_manifest() {
    let tar = tar_bytes(&good_entries());
    for format in [
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarXz,
        ArchiveFormat::TarZst,
    ] {
        let t = tempfile::tempdir().unwrap();
        let p = write(t.path(), "a", &compress(format, &tar));
        let s = src(&p, format, 1 << 20);
        let rep = scan(s, &never).unwrap();
        assert_eq!(
            (rep.files, rep.symlinks, rep.hardlinks),
            (2, 1, 1),
            "{format:?}"
        );
        let dest = t.path().join("tree");
        fs::create_dir(&dest).unwrap();
        let mut last = 0;
        let m = extract(s, &dest, &never, &mut |n| last = n).unwrap();
        assert_eq!(last, 18, "{format:?}: progress counts written bytes");
        let mode = |r: &str| fs::symlink_metadata(dest.join(r)).unwrap().mode() & 0o7777;
        assert_eq!(mode("v0.80"), 0o755, "0700 masked to 0755");
        assert_eq!(mode("v0.80/bin"), 0o755, "implicit parent");
        assert_eq!(mode("v0.80/bin/tool"), 0o755, "0777 masked to 0755");
        assert_eq!(
            mode("v0.80/x86_64-windows/d3d11.dll"),
            0o644,
            "0600 masked to 0644"
        );
        assert_eq!(
            fs::read_link(dest.join("v0.80/x86_64-windows/dxgi.dll")).unwrap(),
            Path::new("d3d11.dll")
        );
        assert_eq!(fs::read(dest.join("v0.80/copy.dll")).unwrap(), b"MZ d3d11");
        assert_eq!(
            m,
            TreeManifest::hash_tree(&dest, &never).unwrap(),
            "{format:?}"
        );
        assert!(m.verify(&dest, false, &never).unwrap().is_empty());
        // Nothing landed beside the tree.
        let mut names: Vec<_> = fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["a", "tree"]);
    }
}

#[test]
fn zip_and_single_file_artifacts_extract() {
    let t = tempfile::tempdir().unwrap();
    let p = write(
        t.path(),
        "a.zip",
        &zip_bytes(&[
            ("Shaders/crt/a.glsl", None, b"glsl", false),
            ("ddraw.dll", None, b"MZ", false),
            ("DepotDownloader", Some(0o755), b"\xcf\xfa\xed\xfe", false),
            ("alias", None, b"ddraw.dll", true),
        ]),
    );
    let dest = t.path().join("zip");
    fs::create_dir(&dest).unwrap();
    let m = extract(
        src(&p, ArchiveFormat::Zip, 1 << 20),
        &dest,
        &never,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(fs::read(dest.join("Shaders/crt/a.glsl")).unwrap(), b"glsl");
    assert_eq!(
        fs::symlink_metadata(dest.join("DepotDownloader"))
            .unwrap()
            .mode()
            & 0o777,
        0o755
    );
    assert_eq!(
        fs::symlink_metadata(dest.join("ddraw.dll")).unwrap().mode() & 0o777,
        0o644
    );
    assert_eq!(
        fs::read_link(dest.join("alias")).unwrap(),
        Path::new("ddraw.dll")
    );
    assert_eq!(m.summary().files, 3);

    let exe = write(t.path(), "setup.bin", b"MZ setup");
    let dest = t.path().join("file");
    fs::create_dir(&dest).unwrap();
    let m = extract(
        src(&exe, ArchiveFormat::File, 8),
        &dest,
        &never,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(fs::read(dest.join("SteamSetup.exe")).unwrap(), b"MZ setup");
    assert_eq!(m.entries().len(), 1);
}

#[test]
fn extraction_stops_when_cancelled() {
    let t = tempfile::tempdir().unwrap();
    let p = write(t.path(), "a.tar", &tar_bytes(&good_entries()));
    let dest = t.path().join("tree");
    fs::create_dir(&dest).unwrap();
    let r = extract(
        src(&p, ArchiveFormat::Tar, 1 << 20),
        &dest,
        &|| true,
        &mut |_| {},
    );
    assert!(matches!(r, Err(FetchError::Cancelled)), "{r:?}");
}

#[test]
fn link_resolution_is_lexical_from_the_link_directory() {
    assert_eq!(resolve_link("a/b/link", "../c").as_deref(), Some("a/c"));
    assert_eq!(resolve_link("link", "x/../y").as_deref(), Some("y"));
    assert_eq!(resolve_link("a/link", "../../x"), None);
    assert_eq!(resolve_link("link", ".."), None);
    assert_eq!(normalize(b"./a//b/").unwrap().as_deref(), Some("a/b"));
    assert_eq!(normalize(b"./").unwrap(), None);
}

#[test]
fn chained_links_that_escape_on_disk_are_refused() {
    // Each link stays inside the root lexically, but on disk `l2` resolves through `l1`.
    refused(
        scan_tar(&[T::Sym("l1", "."), T::Sym("l2", "l1/..")]),
        "through other links",
    );
    refused(
        scan_tar(&[
            T::Dir("a/b/c", 0o755),
            T::Sym("a/b/c/l1", "../../.."),
            T::Sym("a/b/c/l2", "l1/../../.."),
        ]),
        "through other links",
    );
    // The order does not matter: the later link is known when the earlier one is resolved.
    refused(
        scan_tar(&[T::Sym("l2", "l1/.."), T::Sym("l1", ".")]),
        "through other links",
    );
    // A link to a link that leaves the root.
    refused(
        scan_tar(&[
            T::Dir("x/y", 0o755),
            T::Sym("x/y/up", "../.."),
            T::Sym("x/y/far", "up/.."),
        ]),
        "through other links",
    );
    refused(scan_tar(&[T::Sym("a", "b"), T::Sym("b", "a")]), "or loops");
    // APFS is case-insensitive: `D1` is the link `d1` on disk, so `L` leaves the root (review).
    refused(
        scan_tar(&[T::Sym("d1", "."), T::Sym("L", "D1/..")]),
        "through other links",
    );
    refused(
        scan_tar(&[T::Sym("x", "."), T::Sym("y", "X/.."), T::Sym("z", "Y/..")]),
        "through other links",
    );
    refused(
        scan_tar(&[
            T::Dir("A/B", 0o755),
            T::Sym("a/b/up", "."),
            T::Sym("top", "A/B/UP/../../.."),
        ]),
        "through other links",
    );
    // APFS is normalization-insensitive too: a non-ASCII link name or target is refused.
    refused(
        scan_tar(&[T::Sym("caf\u{e9}", "."), T::Sym("l", "cafe\u{301}/..")]),
        "non-ASCII link",
    );
    refused(scan_tar(&[T::Sym("\u{212a}", ".")]), "non-ASCII link");
    // Names that differ only in letter case are one name on APFS.
    refused(
        scan_tar(&[
            T::File("README", 0o644, b"x"),
            T::File("readme", 0o644, b"y"),
        ]),
        "duplicate entry",
    );
    refused(
        scan_tar(&[T::Sym("lib", "real"), T::File("LIB/x", 0o644, b"x")]),
        "writes through the link",
    );
    refused(
        scan_tar(&[T::File("Dir/file", 0o644, b"x"), T::Sym("dir", ".")]),
        "replaces a directory",
    );
    // Directories repeated in another letter case are still one directory.
    let ok = scan_tar(&[
        T::Dir("Lib", 0o755),
        T::File("lib/a", 0o644, b"x"),
        T::Dir("LIB", 0o755),
        T::Hard("LIB/b", "Lib/A"),
    ])
    .unwrap();
    assert_eq!((ok.files, ok.dirs, ok.hardlinks), (1, 1, 1));
    // The same archives are refused by extract too (defence in depth), before the manifest.
    for entries in [
        &[T::Sym("l1", "."), T::Sym("l2", "l1/..")][..],
        &[T::Sym("d1", "."), T::Sym("L", "D1/..")][..],
    ] {
        let t = tempfile::tempdir().unwrap();
        let p = write(t.path(), "a.tar", &tar_bytes(entries));
        let dest = t.path().join("out");
        fs::create_dir(&dest).unwrap();
        let r = extract(
            src(&p, ArchiveFormat::Tar, 1 << 20),
            &dest,
            &never,
            &mut |_| {},
        );
        assert!(
            matches!(&r, Err(FetchError::Hostile { why, .. }) if why.contains("through other links")),
            "{r:?}"
        );
    }
    // Chains that stay inside are fine (a versioned dylib chain, a link to a sibling directory).
    let ok = scan_tar(&[
        T::Dir("lib/real", 0o755),
        T::File("lib/real/libz.1.2.dylib", 0o755, b"x"),
        T::Sym("lib/libz.1.dylib", "real/libz.1.2.dylib"),
        T::Sym("lib/libz.dylib", "libz.1.dylib"),
        T::Sym("lib/cur", "real"),
        T::Sym("lib/via", "cur/../libz.dylib"),
        T::Sym("top", "lib/cur/.."),
    ])
    .unwrap();
    assert_eq!(ok.symlinks, 5);
}

#[test]
fn an_entry_over_an_implied_directory_is_refused() {
    refused(
        scan_tar(&[T::File("dir/file", 0o644, b"x"), T::Sym("dir", "..")]),
        "replaces a directory",
    );
    refused(
        scan_tar(&[
            T::File("dir/file", 0o644, b"x"),
            T::File("dir", 0o644, b"y"),
        ]),
        "replaces a directory",
    );
    // The directory's own entry after its contents is fine.
    let ok = scan_tar(&[T::File("dir/file", 0o644, b"x"), T::Dir("dir", 0o755)]).unwrap();
    assert_eq!((ok.files, ok.dirs), (1, 1));
}

#[test]
fn physical_resolution_follows_links_through_the_tree() {
    let links: HashMap<String, String> = [("a/l1", "."), ("a/cur", "b"), ("loop", "loop")]
        .into_iter()
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .collect();
    let r = |p: &str, t: &str| resolve_physical(&links, p, t).map(|v| v.join("/"));
    assert_eq!(r("a/x", "l1/..").as_deref(), Some(""));
    assert_eq!(r("x", "a/l1/..").as_deref(), Some(""));
    assert_eq!(r("a/x", "cur/../c").as_deref(), Some("a/c"));
    assert_eq!(r("a/x", "l1/../.."), None);
    assert_eq!(r("x", "loop"), None);
}
