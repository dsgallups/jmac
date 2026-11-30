//! The GPTK layout validator (§8.4 step 5). It keys on structure, not on a list of versions, so
//! a new GPTK with the same shape imports and a different shape fails with "unrecognised layout"
//! and the list of what is missing [M S02 §11, research 02 §3.3]:
//!
//! ```text
//! <volume>/License.rtf                                  (required: the licence travels with it)
//! <volume>/Acknowledgements.rtf, <volume>/Read Me.rtf   (copied when present)
//! <volume>/redist/lib/external/libd3dshared.dylib       Mach-O with an x86_64 slice
//! <volume>/redist/lib/external/D3DMetal.framework/      a bundle with its D3DMetal binary
//! <volume>/redist/lib/wine/x86_64-windows/{d3d11,d3d12,dxgi}.dll  (+ d3d10, d3d12core, nvapi64, …)
//! <volume>/redist/lib/wine/x86_64-unix/{d3d11,d3d12,dxgi}.so      symlinks to
//!                                                      ../../external/libd3dshared.dylib
//! ```
//!
//! The `.so` files must stay symlinks: copied, D3DMetal "dies on an assertion with no wine error"
//! (dappermint's `lib/external/README`). No symlink may leave the tree.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Paths inside the volume (and inside the import).
pub const REDIST: &str = "redist";
pub const EXTERNAL: &str = "redist/lib/external";
pub const LIBD3DSHARED: &str = "redist/lib/external/libd3dshared.dylib";
pub const FRAMEWORK: &str = "redist/lib/external/D3DMetal.framework";
pub const WINE_PE: &str = "redist/lib/wine/x86_64-windows";
pub const WINE_UNIX: &str = "redist/lib/wine/x86_64-unix";
pub const LICENSE: &str = "License.rtf";
/// Copied beside `License.rtf` when the volume has them.
pub const NOTICES: [&str; 2] = ["Acknowledgements.rtf", "Read Me.rtf"];

/// PE DLLs that must be there, and the `.so` links that must point at `libd3dshared.dylib`.
pub const REQUIRED_DLLS: [&str; 3] = ["d3d11.dll", "d3d12.dll", "dxgi.dll"];
pub const REQUIRED_SO: [&str; 3] = ["d3d11.so", "d3d12.so", "dxgi.so"];

/// A recognised layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// `CFBundleShortVersionString` (else `CFBundleVersion`) of `D3DMetal.framework`.
    pub framework_version: Option<String>,
    /// Every PE DLL in `x86_64-windows` (sorted).
    pub pe_dlls: Vec<String>,
    /// Every `.so` link in `x86_64-unix` (sorted).
    pub unix_links: Vec<String>,
    /// Which of [`NOTICES`] the volume has.
    pub notices: Vec<String>,
}

/// An unrecognised layout: what is missing or wrong, each as one line.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unrecognised GPTK layout: {}", problems.join("; "))]
pub struct LayoutError {
    pub problems: Vec<String>,
}

/// Lexically resolves `target` (a symlink's text) against the link's directory, relative to the
/// tree root. `None` when it is absolute or climbs out of the root.
pub fn resolve_link(link_rel: &Path, target: &Path) -> Option<PathBuf> {
    if target.is_absolute() {
        return None;
    }
    let mut out: Vec<std::ffi::OsString> = link_rel
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    Component::Normal(n) => Some(n.to_owned()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    for c in target.components() {
        match c {
            Component::Normal(n) => out.push(n.to_owned()),
            Component::ParentDir => {
                out.pop()?;
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out.iter().collect())
}

/// Whether the bytes are a Mach-O with an x86_64 slice (thin `MH_MAGIC_64`, or fat).
pub fn is_x86_64_macho(head: &[u8]) -> bool {
    const CPU_X86_64: u32 = 0x0100_0007;
    let le = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let be = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    match le(0) {
        Some(0xfeed_facf) => le(4) == Some(CPU_X86_64),
        _ => match be(0) {
            // FAT_MAGIC / FAT_MAGIC_64: nfat_arch big-endian, then 20- or 32-byte entries.
            Some(magic @ (0xcafe_babe | 0xcafe_babf)) => {
                let n = be(4).unwrap_or(0).min(16) as usize;
                let size = if magic == 0xcafe_babe { 20 } else { 32 };
                (0..n).any(|i| be(8 + i * size) == Some(CPU_X86_64))
            }
            _ => false,
        },
    }
}

fn read_head(p: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open(p).ok()?;
    let mut b = vec![0u8; 4096];
    let n = f.read(&mut b).ok()?;
    b.truncate(n);
    Some(b)
}

/// Validates a GPTK tree rooted at `root` (the mounted volume, or an import).
pub fn validate(root: &Path) -> Result<Layout, LayoutError> {
    let mut problems = Vec::new();
    let at = |rel: &str| root.join(rel);
    let kind = |rel: &str| fs::symlink_metadata(at(rel)).ok();

    if !kind(LICENSE).is_some_and(|m| m.is_file()) {
        problems.push(format!("{LICENSE} is missing"));
    }
    match kind(LIBD3DSHARED) {
        Some(m) if m.is_file() => {
            if !read_head(&at(LIBD3DSHARED)).is_some_and(|h| is_x86_64_macho(&h)) {
                problems.push(format!("{LIBD3DSHARED} is not an x86_64 Mach-O"));
            }
        }
        _ => problems.push(format!("{LIBD3DSHARED} is missing")),
    }
    let mut framework_version = None;
    match kind(FRAMEWORK) {
        Some(m) if m.is_dir() => {
            let bin_candidates = [
                "D3DMetal",
                "Versions/Current/D3DMetal",
                "Versions/A/D3DMetal",
            ];
            let has_bin = bin_candidates.iter().any(|b| {
                let rel = Path::new(FRAMEWORK).join(b);
                // Follow links only inside the tree.
                link_or_file_inside(root, &rel)
            });
            if !has_bin {
                problems.push(format!("{FRAMEWORK} has no D3DMetal binary"));
            }
            for plist in [
                "Versions/A/Resources/Info.plist",
                "Versions/Current/Resources/Info.plist",
                "Resources/Info.plist",
            ] {
                let p = at(FRAMEWORK).join(plist);
                if let Some(v) = plist_version(&p) {
                    framework_version = Some(v);
                    break;
                }
            }
        }
        _ => problems.push(format!("{FRAMEWORK} is missing")),
    }

    let mut pe_dlls = Vec::new();
    match fs::read_dir(at(WINE_PE)) {
        Ok(rd) => {
            for e in rd.filter_map(Result::ok) {
                let Some(n) = e.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if n.to_ascii_lowercase().ends_with(".dll") {
                    let is_pe = e.file_type().is_ok_and(|t| t.is_file())
                        && read_head(&e.path()).is_some_and(|h| h.starts_with(b"MZ"));
                    if !is_pe {
                        problems.push(format!("{WINE_PE}/{n} is not a PE file"));
                    }
                    pe_dlls.push(n);
                }
            }
            for want in REQUIRED_DLLS {
                if !pe_dlls.iter().any(|d| d.eq_ignore_ascii_case(want)) {
                    problems.push(format!("{WINE_PE}/{want} is missing"));
                }
            }
        }
        Err(_) => problems.push(format!("{WINE_PE} is missing")),
    }
    pe_dlls.sort();

    let mut unix_links = Vec::new();
    let mut present_so = Vec::new();
    match fs::read_dir(at(WINE_UNIX)) {
        Ok(rd) => {
            for e in rd.filter_map(Result::ok) {
                let Some(n) = e.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !n.ends_with(".so") {
                    continue;
                }
                present_so.push(n.clone());
                let rel = Path::new(WINE_UNIX).join(&n);
                let is_link = e.file_type().is_ok_and(|t| t.is_symlink());
                if !is_link {
                    problems.push(format!(
                        "{}: must be a symlink to libd3dshared.dylib, not a copy",
                        rel.display()
                    ));
                    continue;
                }
                let target = fs::read_link(e.path()).unwrap_or_default();
                if resolve_link(&rel, &target).as_deref() != Some(Path::new(LIBD3DSHARED)) {
                    problems.push(format!(
                        "{} points to {}, not ../../external/libd3dshared.dylib",
                        rel.display(),
                        target.display()
                    ));
                }
                unix_links.push(n);
            }
            for want in REQUIRED_SO {
                if !present_so.iter().any(|l| l == want) {
                    problems.push(format!("{WINE_UNIX}/{want} is missing"));
                }
            }
        }
        Err(_) => problems.push(format!("{WINE_UNIX} is missing")),
    }
    unix_links.sort();

    // No symlink anywhere in redist/ may leave the tree.
    problems.extend(escaping_links(root, Path::new(REDIST)));

    let notices = NOTICES
        .iter()
        .filter(|n| kind(n).is_some_and(|m| m.is_file()))
        .map(|n| (*n).to_owned())
        .collect();
    if problems.is_empty() {
        Ok(Layout {
            framework_version,
            pe_dlls,
            unix_links,
            notices,
        })
    } else {
        Err(LayoutError { problems })
    }
}

/// `rel` is a regular file, or a symlink chain that stays inside `root` and ends at one.
fn link_or_file_inside(root: &Path, rel: &Path) -> bool {
    let mut rel = rel.to_path_buf();
    for _ in 0..8 {
        let Ok(m) = fs::symlink_metadata(root.join(&rel)) else {
            return false;
        };
        if m.is_file() {
            return true;
        }
        if !m.file_type().is_symlink() {
            return false;
        }
        let Ok(t) = fs::read_link(root.join(&rel)) else {
            return false;
        };
        match resolve_link(&rel, &t) {
            Some(next) => rel = next,
            None => return false,
        }
    }
    false
}

/// Symlinks under `root/sub` whose target is absolute or climbs out of `root`.
fn escaping_links(root: &Path, sub: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![sub.to_path_buf()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = fs::read_dir(root.join(&rel)) else {
            continue;
        };
        for e in rd.filter_map(Result::ok) {
            let child = rel.join(e.file_name());
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                let t = fs::read_link(e.path()).unwrap_or_default();
                if resolve_link(&child, &t).is_none() {
                    out.push(format!(
                        "{} points outside the GPTK tree ({})",
                        child.display(),
                        t.display()
                    ));
                }
            } else if ft.is_dir() {
                stack.push(child);
            }
        }
    }
    out.sort();
    out
}

fn plist_version(p: &Path) -> Option<String> {
    let v = plist::Value::from_file(p).ok()?;
    let d = v.as_dictionary()?;
    ["CFBundleShortVersionString", "CFBundleVersion"]
        .iter()
        .find_map(|k| d.get(k).and_then(plist::Value::as_string))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_resolution_stays_in_the_tree() {
        let l = Path::new("redist/lib/wine/x86_64-unix/d3d11.so");
        assert_eq!(
            resolve_link(l, Path::new("../../external/libd3dshared.dylib")).as_deref(),
            Some(Path::new(LIBD3DSHARED))
        );
        assert_eq!(resolve_link(l, Path::new("/usr/lib/libz.dylib")), None);
        assert_eq!(
            resolve_link(l, Path::new("../../../../../etc/passwd")),
            None
        );
        assert_eq!(
            resolve_link(Path::new("a/b"), Path::new("./c")).as_deref(),
            Some(Path::new("a/c"))
        );
    }

    #[test]
    fn macho_magic() {
        let mut thin = vec![0xcf, 0xfa, 0xed, 0xfe];
        thin.extend_from_slice(&0x0100_0007u32.to_le_bytes());
        assert!(is_x86_64_macho(&thin));
        let mut arm = vec![0xcf, 0xfa, 0xed, 0xfe];
        arm.extend_from_slice(&0x0100_000cu32.to_le_bytes());
        assert!(!is_x86_64_macho(&arm));
        let mut fat = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2];
        fat.extend_from_slice(&0x0100_000cu32.to_be_bytes());
        fat.extend_from_slice(&[0; 16]);
        fat.extend_from_slice(&0x0100_0007u32.to_be_bytes());
        fat.extend_from_slice(&[0; 16]);
        assert!(is_x86_64_macho(&fat));
        assert!(!is_x86_64_macho(b"MZ"));
    }
}
