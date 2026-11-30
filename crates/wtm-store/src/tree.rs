//! `tree.sha256`: the manifest of an installed tree (ARCHITECTURE §8.1 step 6, `VerifyArtifact`).
//!
//! One line per entry, sorted by path, fields separated by a tab (written `<TAB>` here; paths may
//! hold spaces, never a tab or a newline: the extractor refuses such names):
//!
//! ```text
//! # wintomac tree.sha256 schema 1
//! d<TAB><path>
//! f<TAB><x|-><TAB><size><TAB><sha256><TAB><path>
//! l<TAB><path><TAB><target>
//! ```
//!
//! `x` marks an executable (committed `0555`, else `0444`). The top-level `tree.sha256` and
//! `receipt.toml` are not listed. [`TreeManifest::verify`] reports every difference, including a
//! write bit anywhere (§5 rule 10: damage) and an entry that is not listed.

use crate::error::{IoContext as _, Result, StoreError};
use crate::fsutil;
use crate::receipt::{RECEIPT, TreeSummary};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use wtm_model::Digest;

/// The manifest's file name, at the top of the tree.
pub const MANIFEST: &str = "tree.sha256";
const HEADER: &str = "# wintomac tree.sha256 schema 1";

/// Top-level names the store writes itself; an archive may not contain them.
pub const RESERVED: [&str; 2] = [MANIFEST, RECEIPT];

/// What one manifest line records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File {
        exec: bool,
        size: u64,
        sha256: Digest,
    },
    Symlink {
        target: String,
    },
}

/// One manifest line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// `/`-separated, relative to the tree root.
    pub path: String,
    pub kind: EntryKind,
}

/// One difference between a tree and its manifest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Damage {
    Missing(String),
    /// Different size or sha256.
    Changed(String),
    /// A file where a directory was, a link where a file was, …
    WrongType(String),
    /// Present on disk, not in the manifest.
    Extra(String),
    /// A link that points somewhere else.
    LinkChanged(String),
    /// The executable bit differs from the manifest.
    ModeChanged(String),
    /// A write bit in a committed tree (§5 rule 10). `.` is the tree root.
    WriteBit(String),
}

impl Damage {
    pub fn path(&self) -> &str {
        match self {
            Damage::Missing(p)
            | Damage::Changed(p)
            | Damage::WrongType(p)
            | Damage::Extra(p)
            | Damage::LinkChanged(p)
            | Damage::ModeChanged(p)
            | Damage::WriteBit(p) => p,
        }
    }

    /// Only modes are wrong: the content is intact, so re-applying the modes repairs it.
    pub fn is_mode_only(&self) -> bool {
        matches!(self, Damage::WriteBit(_) | Damage::ModeChanged(_))
    }
}

impl std::fmt::Display for Damage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = match self {
            Damage::Missing(_) => "missing",
            Damage::Changed(_) => "changed",
            Damage::WrongType(_) => "wrong type",
            Damage::Extra(_) => "not in the manifest",
            Damage::LinkChanged(_) => "link changed",
            Damage::ModeChanged(_) => "executable bit changed",
            Damage::WriteBit(_) => "writable",
        };
        write!(f, "{}: {what}", self.path())
    }
}

/// The manifest of one tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TreeManifest {
    entries: Vec<TreeEntry>,
}

/// Whether a relative path may appear in a manifest (and so in the store).
pub fn valid_entry_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains(['\t', '\n', '\r', '\0'])
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

impl TreeManifest {
    /// Builds a manifest; sorts by path and refuses duplicates, bad names and reserved names.
    pub fn new(mut entries: Vec<TreeEntry>) -> Result<TreeManifest> {
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        for w in entries.windows(2) {
            if w[0].path == w[1].path {
                return Err(StoreError::invalid(
                    "tree manifest",
                    format!("{} is listed twice", w[0].path),
                ));
            }
        }
        for e in &entries {
            if !valid_entry_path(&e.path) || RESERVED.contains(&e.path.as_str()) {
                return Err(StoreError::invalid(
                    "tree manifest",
                    format!("bad entry path {:?}", e.path),
                ));
            }
            if let EntryKind::Symlink { target } = &e.kind
                && (target.is_empty() || target.contains(['\t', '\n', '\r', '\0']))
            {
                return Err(StoreError::invalid(
                    "tree manifest",
                    format!("bad link target for {}", e.path),
                ));
            }
        }
        Ok(TreeManifest { entries })
    }

    pub fn entries(&self) -> &[TreeEntry] {
        &self.entries
    }

    pub fn get(&self, path: &str) -> Option<&TreeEntry> {
        self.entries
            .binary_search_by(|e| e.path.as_str().cmp(path))
            .ok()
            .map(|i| &self.entries[i])
    }

    /// The text of `tree.sha256`.
    pub fn to_text(&self) -> String {
        let mut s = String::with_capacity(self.entries.len() * 100);
        s.push_str(HEADER);
        s.push('\n');
        for e in &self.entries {
            let _ = match &e.kind {
                EntryKind::Dir => writeln!(s, "d\t{}", e.path),
                EntryKind::File { exec, size, sha256 } => writeln!(
                    s,
                    "f\t{}\t{size}\t{sha256}\t{}",
                    if *exec { "x" } else { "-" },
                    e.path
                ),
                EntryKind::Symlink { target } => writeln!(s, "l\t{}\t{target}", e.path),
            };
        }
        s
    }

    /// Parses `tree.sha256` text (`path` is for messages).
    pub fn parse(path: &Path, text: &str) -> Result<TreeManifest> {
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err(StoreError::corrupt(path, "missing or unknown header"));
        }
        let mut entries = Vec::new();
        for (n, line) in lines.enumerate() {
            let bad = |why: &str| StoreError::corrupt(path, format!("line {}: {why}", n + 2));
            let f: Vec<&str> = line.split('\t').collect();
            let kind_and_path = match f.as_slice() {
                ["d", p] => (EntryKind::Dir, *p),
                ["f", x, size, sha, p] => (
                    EntryKind::File {
                        exec: match *x {
                            "x" => true,
                            "-" => false,
                            _ => return Err(bad("bad mode flag")),
                        },
                        size: size.parse().map_err(|_| bad("bad size"))?,
                        sha256: Digest::parse_hex(sha).map_err(|_| bad("bad sha256"))?,
                    },
                    *p,
                ),
                ["l", p, target] => (
                    EntryKind::Symlink {
                        target: (*target).to_owned(),
                    },
                    *p,
                ),
                _ => return Err(bad("expected d, f or l")),
            };
            entries.push(TreeEntry {
                path: kind_and_path.1.to_owned(),
                kind: kind_and_path.0,
            });
        }
        TreeManifest::new(entries).map_err(|e| StoreError::corrupt(path, e.to_string()))
    }

    /// sha256 of the text (the receipt's `tree.manifest_sha256`).
    pub fn digest(&self) -> Digest {
        sha256_bytes(self.to_text().as_bytes())
    }

    /// Counts and size, for the receipt.
    pub fn summary(&self) -> TreeSummary {
        let mut s = TreeSummary {
            files: 0,
            dirs: 0,
            symlinks: 0,
            size: 0,
            manifest_sha256: self.digest(),
        };
        for e in &self.entries {
            match &e.kind {
                EntryKind::Dir => s.dirs += 1,
                EntryKind::File { size, .. } => {
                    s.files += 1;
                    s.size += size;
                }
                EntryKind::Symlink { .. } => s.symlinks += 1,
            }
        }
        s
    }

    /// Writes `<root>/tree.sha256` (`0444`).
    pub fn write(&self, root: &Path) -> Result<()> {
        fsutil::atomic_write(
            &root.join(MANIFEST),
            self.to_text().as_bytes(),
            fsutil::RO_FILE,
        )
    }

    /// Reads `<root>/tree.sha256`.
    pub fn read(root: &Path) -> Result<TreeManifest> {
        let p = root.join(MANIFEST);
        let text = std::fs::read_to_string(&p).at(&p)?;
        TreeManifest::parse(&p, &text)
    }

    /// Hashes the tree on disk (every file, in parallel). `cancel` is polled between files.
    pub fn hash_tree(root: &Path, cancel: &(dyn Fn() -> bool + Sync)) -> Result<TreeManifest> {
        let walked = fsutil::walk(root)?;
        let mut entries = Vec::with_capacity(walked.len());
        let mut files = Vec::new();
        for e in walked {
            if RESERVED.contains(&e.rel.as_str()) {
                continue;
            }
            if e.is_dir() {
                entries.push(TreeEntry {
                    path: e.rel,
                    kind: EntryKind::Dir,
                });
            } else if e.is_symlink() {
                let target = std::fs::read_link(&e.path).at(&e.path)?;
                let target = target
                    .into_os_string()
                    .into_string()
                    .map_err(|_| StoreError::corrupt(&e.path, "link target is not UTF-8"))?;
                entries.push(TreeEntry {
                    path: e.rel,
                    kind: EntryKind::Symlink { target },
                });
            } else if e.is_file() {
                files.push(e);
            } else {
                return Err(StoreError::corrupt(
                    &e.path,
                    "not a file, directory or link",
                ));
            }
        }
        let hashed = hash_files(&files, cancel)?;
        for (e, sha256) in files.into_iter().zip(hashed) {
            entries.push(TreeEntry {
                path: e.rel.clone(),
                kind: EntryKind::File {
                    exec: e.mode() & 0o111 != 0,
                    size: e.meta.len(),
                    sha256,
                },
            });
        }
        TreeManifest::new(entries)
    }

    /// Compares the tree on disk with this manifest. With `read_only`, any write bit is damage
    /// (a committed tree); without it, modes are not checked (a staging tree).
    pub fn verify(
        &self,
        root: &Path,
        read_only: bool,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Damage>> {
        let mut damage = Vec::new();
        if read_only {
            let m = std::fs::symlink_metadata(root).at(root)?;
            if m.mode() & 0o222 != 0 {
                damage.push(Damage::WriteBit(".".into()));
            }
        }
        let mut on_disk: BTreeMap<String, fsutil::WalkEntry> = fsutil::walk(root)?
            .into_iter()
            .filter(|e| !RESERVED.contains(&e.rel.as_str()))
            .map(|e| (e.rel.clone(), e))
            .collect();
        let mut to_hash = Vec::new();
        for want in &self.entries {
            let Some(have) = on_disk.remove(&want.path) else {
                damage.push(Damage::Missing(want.path.clone()));
                continue;
            };
            if read_only && !have.is_symlink() && have.mode() & 0o222 != 0 {
                damage.push(Damage::WriteBit(want.path.clone()));
            }
            match &want.kind {
                EntryKind::Dir if have.is_dir() => {}
                EntryKind::Symlink { target } if have.is_symlink() => {
                    let t = std::fs::read_link(&have.path).at(&have.path)?;
                    if t.as_os_str() != target.as_str() {
                        damage.push(Damage::LinkChanged(want.path.clone()));
                    }
                }
                EntryKind::File { exec, size, sha256 } if have.is_file() => {
                    if (have.mode() & 0o111 != 0) != *exec {
                        damage.push(Damage::ModeChanged(want.path.clone()));
                    }
                    if have.meta.len() != *size {
                        damage.push(Damage::Changed(want.path.clone()));
                    } else {
                        to_hash.push((have, *sha256));
                    }
                }
                _ => damage.push(Damage::WrongType(want.path.clone())),
            }
        }
        damage.extend(on_disk.into_keys().map(Damage::Extra));
        let (entries, wanted): (Vec<_>, Vec<_>) = to_hash.into_iter().unzip();
        let got = hash_files(&entries, cancel)?;
        for ((e, want), got) in entries.iter().zip(wanted).zip(got) {
            if want != got {
                damage.push(Damage::Changed(e.rel.clone()));
            }
        }
        damage.sort();
        Ok(damage)
    }
}

/// sha256 of a byte slice.
pub fn sha256_bytes(b: &[u8]) -> Digest {
    let mut h = Sha256::new();
    h.update(b);
    to_digest(h)
}

/// Finishes a hasher into a `Digest`.
pub fn to_digest(h: Sha256) -> Digest {
    let out = h.finalize();
    let mut d = [0u8; 32];
    d.copy_from_slice(&out);
    Digest(d)
}

/// sha256 and length of a file.
pub fn sha256_file(path: &Path) -> Result<(Digest, u64)> {
    let mut f = std::fs::File::open(path).at(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf).at(path)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        len += n as u64;
    }
    Ok((to_digest(h), len))
}

/// Hashes files on a few threads, keeping their order.
fn hash_files(
    files: &[fsutil::WalkEntry],
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Digest>> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let out: Mutex<Vec<Option<Digest>>> = Mutex::new(vec![None; files.len()]);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed: Mutex<Option<StoreError>> = Mutex::new(None);
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..workers.min(files.len().max(1)) {
            s.spawn(|| {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(e) = files.get(i) else { return };
                    if cancel() {
                        stop.store(true, Ordering::Relaxed);
                        let mut f = failed.lock().unwrap_or_else(|p| p.into_inner());
                        f.get_or_insert(StoreError::Cancelled);
                        return;
                    }
                    match sha256_file(&e.path) {
                        Ok((d, _)) => {
                            out.lock().unwrap_or_else(|p| p.into_inner())[i] = Some(d);
                        }
                        Err(err) => {
                            stop.store(true, Ordering::Relaxed);
                            let mut f = failed.lock().unwrap_or_else(|p| p.into_inner());
                            f.get_or_insert(err);
                            return;
                        }
                    }
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap_or_else(|p| p.into_inner()) {
        return Err(e);
    }
    out.into_inner()
        .unwrap_or_else(|p| p.into_inner())
        .into_iter()
        .zip(files)
        .map(|(d, e)| d.ok_or_else(|| StoreError::corrupt(&e.path, "not hashed")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    fn never() -> bool {
        false
    }

    fn tree(root: &Path) {
        fs::create_dir_all(root.join("Wine Devel.app/bin")).unwrap();
        fs::write(root.join("Wine Devel.app/bin/wine"), b"\xcf\xfa\xed\xfe").unwrap();
        fs::set_permissions(
            root.join("Wine Devel.app/bin/wine"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::write(root.join("README"), b"hello").unwrap();
        std::os::unix::fs::symlink("README", root.join("README.link")).unwrap();
        fs::create_dir(root.join("empty")).unwrap();
    }

    #[test]
    fn hash_write_read_verify_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        tree(root);
        let m = TreeManifest::hash_tree(root, &never).unwrap();
        m.write(root).unwrap();
        let back = TreeManifest::read(root).unwrap();
        assert_eq!(back, m);
        let s = m.summary();
        assert_eq!((s.files, s.dirs, s.symlinks, s.size), (2, 3, 1, 9));
        assert_eq!(s.manifest_sha256, m.digest());
        assert!(m.to_text().contains("f\tx\t4\t"), "{}", m.to_text());
        assert!(m.to_text().contains("l\tREADME.link\tREADME\n"));
        assert!(m.verify(root, false, &never).unwrap().is_empty());
        // Not committed yet: the write bits are damage only for a read-only tree.
        let w = m.verify(root, true, &never).unwrap();
        assert!(w.iter().all(Damage::is_mode_only) && !w.is_empty(), "{w:?}");
        fsutil::make_read_only(root, true).unwrap();
        assert!(m.verify(root, true, &never).unwrap().is_empty());
        fsutil::restore_writable(root).unwrap();
    }

    #[test]
    fn verify_reports_every_kind_of_damage() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        tree(root);
        let m = TreeManifest::hash_tree(root, &never).unwrap();
        fs::write(root.join("README"), b"HELLO").unwrap(); // same size, new content
        fs::remove_file(root.join("README.link")).unwrap();
        std::os::unix::fs::symlink("elsewhere", root.join("README.link")).unwrap();
        fs::set_permissions(
            root.join("Wine Devel.app/bin/wine"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        fs::remove_dir(root.join("empty")).unwrap();
        fs::write(root.join("planted"), b"x").unwrap();
        let d = m.verify(root, false, &never).unwrap();
        assert_eq!(
            d,
            [
                Damage::Missing("empty".into()),
                Damage::Changed("README".into()),
                Damage::Extra("planted".into()),
                Damage::LinkChanged("README.link".into()),
                Damage::ModeChanged("Wine Devel.app/bin/wine".into()),
            ]
        );
    }

    #[test]
    fn manifests_refuse_bad_names_and_bad_text() {
        let e = |p: &str| TreeEntry {
            path: p.into(),
            kind: EntryKind::Dir,
        };
        for bad in [
            "",
            "/abs",
            "a/../b",
            "tab\there",
            "receipt.toml",
            "tree.sha256",
        ] {
            assert!(TreeManifest::new(vec![e(bad)]).is_err(), "{bad:?}");
        }
        assert!(TreeManifest::new(vec![e("a"), e("a")]).is_err());
        assert!(TreeManifest::new(vec![e("sub/receipt.toml")]).is_ok());
        let p = Path::new("tree.sha256");
        assert!(TreeManifest::parse(p, "d\tx\n").is_err(), "no header");
        assert!(TreeManifest::parse(p, &format!("{HEADER}\nq\tx\n")).is_err());
        assert!(TreeManifest::parse(p, &format!("{HEADER}\nf\t?\t1\tab\tx\n")).is_err());
    }

    #[test]
    fn sha256_matches_a_known_vector() {
        assert_eq!(
            sha256_bytes(b"abc").to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
