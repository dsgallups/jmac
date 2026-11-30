//! Safe extraction (ARCHITECTURE §8.1 steps 4 and 5).
//!
//! **Pre-scan** ([`scan`]) reads every entry header before anything is written and refuses:
//! - absolute paths, `..` components, names that are not UTF-8 or hold a tab, newline, CR, NUL or
//!   backslash, and the store's reserved top-level names (`tree.sha256`, `receipt.toml`);
//! - symlinks whose target is absolute or resolves outside the root: lexically from the link's
//!   directory as each entry arrives, then, once every entry is known, the way the kernel will
//!   resolve it on disk (following the archive's other links, so a chain such as `l1 -> .`,
//!   `l2 -> l1/..` is caught), and link loops; hard links to anything but a regular file seen
//!   earlier;
//! - names compared the way the extraction volume compares them: APFS (the macOS default) is
//!   case- and normalization-insensitive, so `D1/..` passes through a link `d1`. Every name is
//!   keyed by its ASCII case fold ([`fold`]), two entries whose names differ only in letter case
//!   are duplicates, and a symlink's name and target must be ASCII (the only names whose fold
//!   is exact without Unicode tables; every pinned archive's names are ASCII);
//! - an entry whose parent is a symlink or a file (a write through a link), and a file or link
//!   over a directory an earlier entry implied;
//! - device files, FIFOs, sparse and unknown entry types; setuid and setgid bits;
//! - duplicate paths (except repeated directories);
//! - expansion beyond the cap (1.5 × the catalog's `unpacked_size`) or too many entries.
//!
//! **Extract** ([`extract`]) applies the same checks again while it writes (the archive was
//! verified by sha256, so the second pass sees the same bytes; the checks are defence in depth),
//! creates every file with `O_EXCL` and never follows a symlink, masks modes to `0755`/`0644`
//! (dirs and anything executable / everything else), never runs anything, hashes each file while
//! writing it, enforces the declared size of every entry, and returns the tree's manifest.

use crate::error::{FetchError, Result};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use wtm_model::Digest;
use wtm_model::catalog::ArchiveFormat;
use wtm_store::fsutil::{RW_EXEC, RW_FILE};
use wtm_store::tree::{EntryKind, RESERVED, TreeEntry, TreeManifest};

/// What the pre-scan allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Sum of the regular-file sizes (1.5 × `unpacked_size`, §8.1 step 4).
    pub max_total: u64,
    pub max_entries: u64,
}

impl Limits {
    /// The cap for an archive whose catalog entry declares `unpacked_size` (else 64 × its size).
    pub fn for_archive(size: u64, unpacked_size: Option<u64>) -> Limits {
        let max_total = match unpacked_size {
            Some(u) => u.saturating_add(u / 2),
            None => size.saturating_mul(64),
        };
        Limits {
            max_total,
            max_entries: 1_000_000,
        }
    }
}

/// What the pre-scan saw.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub hardlinks: u64,
    /// Sum of the regular-file sizes.
    pub total: u64,
}

/// The raw type of an archive entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawKind {
    File,
    Dir,
    Symlink,
    Hardlink,
    /// Metadata entries (PAX global headers) that carry no file.
    Skip,
    Refused(&'static str),
}

/// One entry as the readers see it.
struct Header {
    path: Vec<u8>,
    kind: RawKind,
    mode: u32,
    size: u64,
    link: Option<Vec<u8>>,
}

/// An entry that passed the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Checked {
    File { path: String, size: u64, exec: bool },
    Dir { path: String },
    Symlink { path: String, target: String },
    Hardlink { path: String, target: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    File,
    Dir,
    /// A directory only implied by a deeper entry's path (no entry of its own yet).
    ImpliedDir,
    Link,
}

/// The pre-scan's rules, applied entry by entry, then over the whole archive ([`Validator::finish`]).
struct Validator {
    limits: Limits,
    /// Every name seen so far, keyed by [`fold`].
    seen: HashMap<String, Seen>,
    /// Every symlink (keyed by [`fold`]) and its target, for the final whole-archive resolution.
    links: HashMap<String, String>,
    report: ScanReport,
    entries: u64,
}

fn shown(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

/// The key under which a path is one name on a case-insensitive volume (APFS's default): ASCII
/// letters folded. Symlink names and targets are ASCII ([`Validator::check`]), and no ASCII name
/// has another normalization form, so for every name a link resolution walks this is exactly how
/// the volume compares names. A non-ASCII name of another entry may still alias one on disk (the
/// Kelvin sign is `K` there); `extract` refuses a write through such an alias on disk
/// ([`make_parents`]), and it can never become a link.
fn fold(path: &str) -> String {
    path.to_ascii_lowercase()
}

/// Normalises an entry path: `None` for the root itself (`.`, `./`).
fn normalize(raw: &[u8]) -> Result<Option<String>> {
    let s = std::str::from_utf8(raw)
        .map_err(|_| FetchError::hostile(shown(raw), "name is not UTF-8"))?;
    if s.starts_with('/') {
        return Err(FetchError::hostile(s, "absolute path"));
    }
    if s.contains(['\0', '\t', '\n', '\r', '\\']) {
        return Err(FetchError::hostile(
            s,
            "name holds a control character or backslash",
        ));
    }
    let mut parts = Vec::new();
    for c in s.split('/') {
        match c {
            "" | "." => {}
            ".." => return Err(FetchError::hostile(s, "`..` component")),
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let p = parts.join("/");
    if p.len() > 4096 {
        return Err(FetchError::hostile(s, "path too long"));
    }
    Ok(Some(p))
}

/// Resolves a symlink target lexically from the link's directory; `None` if it leaves the root.
fn resolve_link(link_path: &str, target: &str) -> Option<String> {
    let mut stack: Vec<&str> = link_path.split('/').collect();
    stack.pop();
    for c in target.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            c => stack.push(c),
        }
    }
    Some(stack.join("/"))
}

/// How many links one resolution may follow before it counts as a loop (the kernel's `MAXSYMLINKS`
/// is 32).
const MAX_LINK_HOPS: u32 = 32;

/// Resolves the target of the link at `link_path` the way the kernel will once the tree is on
/// disk: from the link's directory, following every link of the archive (`links`) that it passes
/// through, so a `..` pops the directory a link *points to*, not the link's own name. A component
/// is looked up by its [`fold`], as the volume does (`links` is keyed by it): `D1` passes through
/// a link `d1`. Components that are not links count as directories. `None` if the walk leaves the
/// root, meets an absolute target, or follows more than [`MAX_LINK_HOPS`] links (a loop).
fn resolve_physical(
    links: &HashMap<String, String>,
    link_path: &str,
    target: &str,
) -> Option<Vec<String>> {
    let mut at: Vec<String> = link_path.split('/').map(str::to_owned).collect();
    at.pop();
    let mut todo: VecDeque<String> = target.split('/').map(str::to_owned).collect();
    let mut hops = 0u32;
    while let Some(c) = todo.pop_front() {
        match c.as_str() {
            "" | "." => {}
            ".." => {
                at.pop()?;
            }
            _ => {
                at.push(c);
                if let Some(t) = links.get(&fold(&at.join("/"))) {
                    hops += 1;
                    if hops > MAX_LINK_HOPS || t.starts_with('/') {
                        return None;
                    }
                    at.pop();
                    for part in t.split('/').rev() {
                        todo.push_front(part.to_owned());
                    }
                }
            }
        }
    }
    Some(at)
}

impl Validator {
    fn new(limits: Limits) -> Validator {
        Validator {
            limits,
            seen: HashMap::new(),
            links: HashMap::new(),
            report: ScanReport::default(),
            entries: 0,
        }
    }

    /// The whole-archive checks, once every entry is known: each link, resolved through the
    /// others as it will be on disk, stays inside the root (§8.1 step 4).
    fn finish(&self) -> Result<()> {
        // Keys are folded, and link names are ASCII, so a key shows the link's name but for case.
        let mut links: Vec<(&String, &String)> = self.links.iter().collect();
        links.sort();
        for (path, target) in links {
            if resolve_physical(&self.links, path, target).is_none() {
                return Err(FetchError::hostile(
                    path,
                    format!("link {target} leaves the root through other links, or loops"),
                ));
            }
        }
        Ok(())
    }

    fn check(&mut self, h: &Header) -> Result<Option<Checked>> {
        let shown_path = shown(&h.path);
        let kind = match h.kind {
            RawKind::Skip => return Ok(None),
            RawKind::Refused(what) => return Err(FetchError::hostile(shown_path, what)),
            k => k,
        };
        if h.mode & 0o6000 != 0 {
            return Err(FetchError::hostile(shown_path, "setuid or setgid bit"));
        }
        let Some(path) = normalize(&h.path)? else {
            return if kind == RawKind::Dir {
                Ok(None)
            } else {
                Err(FetchError::hostile(shown_path, "names the extraction root"))
            };
        };
        if RESERVED.contains(&path.as_str()) {
            return Err(FetchError::hostile(&path, "a name the store writes itself"));
        }
        self.entries += 1;
        if self.entries > self.limits.max_entries {
            return Err(FetchError::hostile(&path, "too many entries"));
        }
        // Every parent must be a directory (or not seen yet): never a link, never a file.
        let mut prefix = String::new();
        for c in path.split('/').take(path.split('/').count() - 1) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(c);
            match self.seen.get(&fold(&prefix)) {
                Some(Seen::Link) => {
                    return Err(FetchError::hostile(
                        &path,
                        format!("writes through the link {prefix}"),
                    ));
                }
                Some(Seen::File) => {
                    return Err(FetchError::hostile(
                        &path,
                        format!("parent {prefix} is a file"),
                    ));
                }
                Some(Seen::Dir | Seen::ImpliedDir) => {}
                None => {
                    self.seen.insert(fold(&prefix), Seen::ImpliedDir);
                }
            }
        }
        let key = fold(&path);
        match self.seen.get(&key) {
            None => {}
            // The directory's own entry after a deeper one implied it.
            Some(Seen::ImpliedDir) if kind == RawKind::Dir => {}
            Some(Seen::Dir) if kind == RawKind::Dir => return Ok(None),
            Some(Seen::ImpliedDir | Seen::Dir) => {
                return Err(FetchError::hostile(&path, "replaces a directory"));
            }
            Some(_) => {
                return Err(FetchError::hostile(
                    &path,
                    "duplicate entry (names that differ only in letter case are one name on APFS)",
                ));
            }
        }
        let link_text = |h: &Header| -> Result<String> {
            let raw = h.link.as_deref().unwrap_or_default();
            let t = std::str::from_utf8(raw)
                .map_err(|_| FetchError::hostile(&path, "link target is not UTF-8"))?;
            if t.is_empty() || t.contains(['\0', '\t', '\n', '\r']) {
                return Err(FetchError::hostile(&path, "bad link target"));
            }
            Ok(t.to_owned())
        };
        let checked = match kind {
            RawKind::File => {
                self.report.files += 1;
                self.report.total = self.report.total.saturating_add(h.size);
                if self.report.total > self.limits.max_total {
                    return Err(FetchError::hostile(
                        &path,
                        format!(
                            "expands beyond the {} byte cap (1.5 × unpacked_size)",
                            self.limits.max_total
                        ),
                    ));
                }
                self.seen.insert(key, Seen::File);
                Checked::File {
                    path,
                    size: h.size,
                    exec: h.mode & 0o111 != 0,
                }
            }
            RawKind::Dir => {
                self.report.dirs += 1;
                self.seen.insert(key, Seen::Dir);
                Checked::Dir { path }
            }
            RawKind::Symlink => {
                let target = link_text(h)?;
                if !path.is_ascii() || !target.is_ascii() {
                    // APFS compares names after Unicode normalization and case folding, which
                    // the ASCII fold above does not model: such a link could alias another.
                    return Err(FetchError::hostile(
                        &path,
                        format!("non-ASCII link name or target {target}"),
                    ));
                }
                if target.starts_with('/') {
                    return Err(FetchError::hostile(
                        &path,
                        format!("absolute link target {target}"),
                    ));
                }
                if resolve_link(&path, &target).is_none() {
                    return Err(FetchError::hostile(
                        &path,
                        format!("link {target} leaves the root"),
                    ));
                }
                self.report.symlinks += 1;
                self.seen.insert(key.clone(), Seen::Link);
                self.links.insert(key, target.clone());
                Checked::Symlink { path, target }
            }
            RawKind::Hardlink => {
                let raw = link_text(h)?;
                let Some(target) = normalize(raw.as_bytes())? else {
                    return Err(FetchError::hostile(&path, "hard link to the root"));
                };
                if self.seen.get(&fold(&target)) != Some(&Seen::File) {
                    return Err(FetchError::hostile(
                        &path,
                        format!("hard link to {target}, which is not an earlier regular file"),
                    ));
                }
                self.report.hardlinks += 1;
                self.seen.insert(key, Seen::File);
                Checked::Hardlink { path, target }
            }
            RawKind::Skip | RawKind::Refused(_) => return Ok(None),
        };
        Ok(Some(checked))
    }
}

/// Opens the decompressed tar stream of `path`.
fn tar_reader(path: &Path, format: ArchiveFormat) -> Result<Box<dyn Read>> {
    let f = File::open(path).map_err(|e| FetchError::io(path, e))?;
    let f = BufReader::with_capacity(1 << 20, f);
    Ok(match format {
        ArchiveFormat::TarXz => Box::new(liblzma::read::XzDecoder::new_multi_decoder(f)),
        ArchiveFormat::TarGz => Box::new(flate2::read::MultiGzDecoder::new(f)),
        ArchiveFormat::TarZst => Box::new(
            zstd::stream::read::Decoder::with_buffer(f)
                .map_err(|e| FetchError::archive(path, e))?,
        ),
        ArchiveFormat::Tar => Box::new(f),
        ArchiveFormat::Zip | ArchiveFormat::File => {
            return Err(FetchError::archive(path, "not a tar format"));
        }
    })
}

fn tar_kind(t: tar::EntryType) -> RawKind {
    use tar::EntryType as E;
    match t {
        E::Regular | E::Continuous => RawKind::File,
        E::Directory => RawKind::Dir,
        E::Symlink => RawKind::Symlink,
        E::Link => RawKind::Hardlink,
        E::XGlobalHeader | E::XHeader | E::GNULongName | E::GNULongLink => RawKind::Skip,
        E::Char | E::Block => RawKind::Refused("device file"),
        E::Fifo => RawKind::Refused("FIFO"),
        E::GNUSparse => RawKind::Refused("sparse file"),
        _ => RawKind::Refused("unknown entry type"),
    }
}

/// Calls `f` for every entry of the archive, with a reader of its data.
fn for_each_entry(
    path: &Path,
    format: ArchiveFormat,
    file_name: &str,
    cancel: &dyn Fn() -> bool,
    f: &mut dyn FnMut(&Header, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    match format {
        ArchiveFormat::File => {
            let size = fs::metadata(path)
                .map_err(|e| FetchError::io(path, e))?
                .len();
            let mut r = File::open(path).map_err(|e| FetchError::io(path, e))?;
            let h = Header {
                path: file_name.as_bytes().to_vec(),
                kind: RawKind::File,
                mode: 0o644,
                size,
                link: None,
            };
            f(&h, &mut r)
        }
        ArchiveFormat::Zip => {
            let file = File::open(path).map_err(|e| FetchError::io(path, e))?;
            let mut za = zip::ZipArchive::new(BufReader::new(file))
                .map_err(|e| FetchError::archive(path, e))?;
            for i in 0..za.len() {
                if cancel() {
                    return Err(FetchError::Cancelled);
                }
                let mut zf = za.by_index(i).map_err(|e| FetchError::archive(path, e))?;
                let name = zf
                    .name()
                    .map_err(|e| FetchError::archive(path, e))?
                    .into_owned();
                if zf.encrypted() {
                    return Err(FetchError::hostile(name, "encrypted entry"));
                }
                // `unix_mode()` clears the setuid/setgid/sticky bits; read the raw attributes so
                // the pre-scan can refuse them rather than silently drop them.
                let unix = if zf.system() == zip::System::Unix && zf.external_attributes() != 0 {
                    Some(zf.external_attributes() >> 16)
                } else {
                    zf.unix_mode()
                };
                let kind = if zf.is_symlink() {
                    RawKind::Symlink
                } else if zf.is_dir() {
                    RawKind::Dir
                } else {
                    match unix.map(|m| m & 0o170000) {
                        None | Some(0) | Some(0o100000) => RawKind::File,
                        Some(0o020000) | Some(0o060000) => RawKind::Refused("device file"),
                        Some(0o010000) => RawKind::Refused("FIFO"),
                        Some(_) => RawKind::Refused("unknown entry type"),
                    }
                };
                let mode = unix.map_or(if kind == RawKind::Dir { 0o755 } else { 0o644 }, |m| {
                    m & 0o7777
                });
                let size = zf.size();
                let link = if kind == RawKind::Symlink {
                    if size > 4096 {
                        return Err(FetchError::hostile(name, "link target too long"));
                    }
                    let mut t = Vec::new();
                    (&mut zf)
                        .take(4096)
                        .read_to_end(&mut t)
                        .map_err(|e| FetchError::archive(path, e))?;
                    Some(t)
                } else {
                    None
                };
                let h = Header {
                    path: name.into_bytes(),
                    kind,
                    mode,
                    size,
                    link,
                };
                f(&h, &mut zf)?;
            }
            Ok(())
        }
        _ => {
            let mut ar = tar::Archive::new(tar_reader(path, format)?);
            let entries = ar.entries().map_err(|e| FetchError::archive(path, e))?;
            for e in entries {
                if cancel() {
                    return Err(FetchError::Cancelled);
                }
                let mut e = e.map_err(|e| FetchError::archive(path, e))?;
                let hdr = e.header();
                let h = Header {
                    kind: tar_kind(hdr.entry_type()),
                    mode: hdr.mode().unwrap_or(0o644),
                    size: e.size(),
                    path: e.path_bytes().into_owned(),
                    link: e.link_name_bytes().map(|c| c.into_owned()),
                };
                f(&h, &mut e)?;
            }
            Ok(())
        }
    }
}

/// An archive on disk and how to read it.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub path: &'a Path,
    pub format: ArchiveFormat,
    /// The file name of a `file` artifact (its `entry`, else the URL's last segment).
    pub file_name: &'a str,
    /// A `file` artifact that is a Unix binary (`unix_arch` set) is extracted executable.
    pub single_file_exec: bool,
    pub limits: Limits,
}

/// Step 4: checks every entry without writing anything.
pub fn scan(src: Source<'_>, cancel: &dyn Fn() -> bool) -> Result<ScanReport> {
    let mut v = Validator::new(src.limits);
    for_each_entry(src.path, src.format, src.file_name, cancel, &mut |h, _| {
        v.check(h).map(|_| ())
    })?;
    v.finish()?;
    Ok(v.report)
}

/// Step 5: extracts into `dest` (which must exist and be empty) and returns the tree's manifest.
/// `progress` gets the bytes written so far.
pub fn extract(
    src: Source<'_>,
    dest: &Path,
    cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(u64),
) -> Result<TreeManifest> {
    let Source {
        path,
        format,
        file_name,
        single_file_exec: exec_single_file,
        limits,
    } = src;
    let mut v = Validator::new(limits);
    let mut hashes: BTreeMap<String, (Digest, u64)> = BTreeMap::new();
    let mut written = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    for_each_entry(path, format, file_name, cancel, &mut |h, data| {
        let Some(c) = v.check(h)? else {
            return Ok(());
        };
        match c {
            Checked::Dir { path: rel } => {
                let p = make_parents(dest, &rel)?;
                match fs::symlink_metadata(&p) {
                    Ok(m) if m.file_type().is_dir() => {}
                    Ok(_) => {
                        return Err(FetchError::hostile(&rel, "a directory over another entry"));
                    }
                    Err(_) => {
                        fs::create_dir(&p).map_err(|e| FetchError::io(&p, e))?;
                    }
                }
                fs::set_permissions(&p, fs::Permissions::from_mode(RW_EXEC))
                    .map_err(|e| FetchError::io(&p, e))?;
            }
            Checked::File {
                path: rel,
                size,
                exec,
            } => {
                let p = make_parents(dest, &rel)?;
                let exec = exec || (format == ArchiveFormat::File && exec_single_file);
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(if exec { RW_EXEC } else { RW_FILE })
                    .open(&p)
                    .map_err(|e| FetchError::io(&p, e))?;
                let mut w = BufWriter::with_capacity(1 << 20, file);
                let mut hasher = Sha256::new();
                let mut n_total = 0u64;
                loop {
                    let n = data
                        .read(&mut buf)
                        .map_err(|e| FetchError::archive(path, e))?;
                    if n == 0 {
                        break;
                    }
                    n_total += n as u64;
                    if n_total > size {
                        return Err(FetchError::hostile(
                            &rel,
                            "more data than its declared size",
                        ));
                    }
                    hasher.update(&buf[..n]);
                    crate::write_all(&mut w, &p, &buf[..n]).map_err(|e| FetchError::io(&p, e))?;
                    written += n as u64;
                    progress(written);
                    if cancel() {
                        return Err(FetchError::Cancelled);
                    }
                }
                if n_total != size {
                    return Err(FetchError::archive(
                        path,
                        format!("{rel}: {n_total} of {size} bytes"),
                    ));
                }
                w.flush().map_err(|e| FetchError::io(&p, e))?;
                hashes.insert(rel, (wtm_store::tree::to_digest(hasher), size));
            }
            Checked::Symlink { path: rel, target } => {
                let p = make_parents(dest, &rel)?;
                std::os::unix::fs::symlink(&target, &p).map_err(|e| FetchError::io(&p, e))?;
            }
            Checked::Hardlink { path: rel, target } => {
                let p = make_parents(dest, &rel)?;
                let src = dest.join(&target);
                fs::hard_link(&src, &p).map_err(|e| FetchError::io(&p, e))?;
                if let Some(h) = hashes.get(&target).copied() {
                    hashes.insert(rel, h);
                }
            }
        }
        Ok(())
    })?;
    v.finish()?;
    manifest_of(dest, &hashes, cancel)
}

/// Creates the missing parents of `rel` under `dest` (`0755`), refusing any that is not a real
/// directory, and returns `dest/rel`.
fn make_parents(dest: &Path, rel: &str) -> Result<std::path::PathBuf> {
    let mut p = dest.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for c in &parts[..parts.len() - 1] {
        p.push(c);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(FetchError::hostile(rel, "parent is not a directory")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&p).map_err(|e| FetchError::io(&p, e))?;
                fs::set_permissions(&p, fs::Permissions::from_mode(RW_EXEC))
                    .map_err(|e| FetchError::io(&p, e))?;
            }
            Err(e) => return Err(FetchError::io(&p, e)),
        }
    }
    p.push(parts[parts.len() - 1]);
    Ok(p)
}

/// The manifest of the extracted tree, reusing the hashes taken while writing.
fn manifest_of(
    dest: &Path,
    hashes: &BTreeMap<String, (Digest, u64)>,
    cancel: &dyn Fn() -> bool,
) -> Result<TreeManifest> {
    let mut entries = Vec::new();
    for e in wtm_store::fsutil::walk(dest)? {
        if cancel() {
            return Err(FetchError::Cancelled);
        }
        let kind = if e.is_dir() {
            EntryKind::Dir
        } else if e.is_symlink() {
            let t = fs::read_link(&e.path).map_err(|err| FetchError::io(&e.path, err))?;
            EntryKind::Symlink {
                target: t.to_string_lossy().into_owned(),
            }
        } else {
            let (sha256, size) = match hashes.get(&e.rel) {
                Some(h) => *h,
                None => wtm_store::tree::sha256_file(&e.path)?,
            };
            EntryKind::File {
                exec: e.mode() & 0o111 != 0,
                size,
                sha256,
            }
        };
        entries.push(TreeEntry { path: e.rel, kind });
    }
    Ok(TreeManifest::new(entries)?)
}

#[cfg(test)]
mod tests;
