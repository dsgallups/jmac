//! Which executable of an installed build is the game (WP-3.9): the fallback when no launch entry
//! is known (a Steam install without PICS's `config/launch`, an adopted folder).
//!
//! [`guess_entry`] walks the install root a few levels down and keeps the x86/x64 Windows
//! executables (PE header read only: the machine and the DLL bit), minus the programs a game
//! folder carries that are not the game: uninstallers, setup and redistributable installers,
//! crash handlers and reporters, anything under `_CommonRedist/`, `__Installer/`, `Redist/` or
//! `DirectX/`. The rest are ranked:
//!
//! 1. Unreal's `<Project>-Win64-Shipping.exe` (the bootstrap beside it only starts it);
//! 2. a file stem that matches the install folder's or the title's name (letters and digits,
//!    case-insensitive), so `Red Eclipse 2/bin/amd64/redeclipse.exe` wins in its folder;
//! 3. a shallower path, then x64 over x86, then the larger file, then the path (stable).
//!
//! Launchers are kept but ranked last: when a game ships only a launcher, it is the entry.

use std::io::Read;
use std::path::Path;

/// One candidate executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryCandidate {
    /// Relative to the install root, `/` separators.
    pub path: String,
    pub x64: bool,
    pub size: u64,
}

/// How deep below the root the guess looks (`bin/amd64/x.exe` is depth 2; Unreal's
/// `<Project>/Binaries/Win64/` is depth 3).
pub const ENTRY_MAX_DEPTH: usize = 3;

/// At most this many directory entries are looked at.
const MAX_ENTRIES: usize = 20_000;

const SKIP_DIRS: &[&str] = &[
    "_commonredist",
    "__installer",
    "redist",
    "redistributables",
    "directx",
    "dotnet",
    "vcredist",
    "support",
    "installers",
    "prereqs",
    "engine",
];

const SKIP_STEMS: &[&str] = &[
    "unins",
    "uninst",
    "uninstall",
    "setup",
    "install",
    "vcredist",
    "vc_redist",
    "dxsetup",
    "dxwebsetup",
    "dotnetfx",
    "ndp",
    "physx",
    "oalinst",
    "crashhandler",
    "crashreport",
    "crashpad",
    "unitycrashhandler",
    "bugreport",
    "errorreporter",
    "steamerrorreporter",
    "easyanticheat_setup",
    "battleye",
    "be_service",
    "cefsharp",
    "quicksfv",
    "dxdiag",
];

/// Letters and digits only, lowercased (`Red Eclipse 2` → `redeclipse2`).
fn norm(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A program a game folder carries that is not the game: the stem starts with a skipped name,
/// or contains a long one (`UnityCrashHandler64` holds `crashhandler`).
fn skipped_stem(stem: &str) -> bool {
    let n = norm(stem);
    SKIP_STEMS.iter().any(|s| {
        let s = norm(s);
        n.starts_with(&s) || (s.len() > 6 && n.contains(&s))
    })
}

/// Reads the PE header of `path`: `Some(x64)` for an x86/x64 image that is not a DLL.
fn exe_machine(path: &Path) -> Option<bool> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = vec![0u8; 4096];
    let n = f.read(&mut head).ok()?;
    head.truncate(n);
    if head.get(0..2)? != b"MZ" {
        return None;
    }
    let lfanew = u32::from_le_bytes(head.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if head.get(lfanew..lfanew + 4)? != b"PE\0\0" {
        return None;
    }
    let coff = lfanew + 4;
    let machine = u16::from_le_bytes(head.get(coff..coff + 2)?.try_into().ok()?);
    let characteristics = u16::from_le_bytes(head.get(coff + 18..coff + 20)?.try_into().ok()?);
    const IMAGE_FILE_DLL: u16 = 0x2000;
    if characteristics & IMAGE_FILE_DLL != 0 {
        return None;
    }
    match machine {
        0x8664 => Some(true),
        0x014c => Some(false),
        _ => None,
    }
}

/// Every candidate under `root` (see the module docs), unranked.
pub fn entry_candidates(root: &Path) -> Vec<EntryCandidate> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    let mut stack: Vec<(std::path::PathBuf, String, usize)> =
        vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut items: Vec<std::fs::DirEntry> = rd.flatten().collect();
        items.sort_by_key(std::fs::DirEntry::file_name);
        for item in items {
            seen += 1;
            if seen > MAX_ENTRIES {
                return out;
            }
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(ft) = item.file_type() else { continue };
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if ft.is_dir() {
                if depth < ENTRY_MAX_DEPTH && !SKIP_DIRS.contains(&name.to_lowercase().as_str()) {
                    stack.push((item.path(), path, depth + 1));
                }
                continue;
            }
            if !ft.is_file() || !name.to_lowercase().ends_with(".exe") {
                continue;
            }
            let stem = &name[..name.len() - 4];
            if skipped_stem(stem) {
                continue;
            }
            let Some(x64) = exe_machine(&item.path()) else {
                continue;
            };
            let size = item.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(EntryCandidate { path, x64, size });
        }
    }
    out
}

/// The likely game executable under `root`, relative with `/` separators; `names` are the install
/// folder's and the title's names (ranking hints). `None` when no candidate is left.
pub fn guess_entry(root: &Path, names: &[&str]) -> Option<String> {
    let wanted: Vec<String> = names
        .iter()
        .map(|n| norm(n))
        .filter(|n| !n.is_empty())
        .collect();
    let mut c = entry_candidates(root);
    let rank = |e: &EntryCandidate| {
        let file = e.path.rsplit('/').next().unwrap_or(&e.path);
        let stem = norm(&file[..file.len().saturating_sub(4)]);
        let shipping = file.to_lowercase().ends_with("-shipping.exe");
        let named = !stem.is_empty()
            && wanted
                .iter()
                .any(|w| *w == stem || w.starts_with(&stem) || stem.starts_with(w.as_str()));
        let launcher = stem.contains("launcher");
        let depth = e.path.matches('/').count();
        (
            !shipping,
            launcher,
            !named,
            depth,
            !e.x64,
            std::cmp::Reverse(e.size),
            e.path.clone(),
        )
    };
    c.sort_by_key(rank);
    c.into_iter().next().map(|e| e.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_normalise() {
        assert_eq!(norm("Red Eclipse 2"), "redeclipse2");
        assert_eq!(
            norm("Spooky's Jump Scare Mansion"),
            "spookysjumpscaremansion"
        );
        assert!(skipped_stem("unins000"));
        assert!(skipped_stem("UnityCrashHandler64"));
        assert!(skipped_stem("vcredist_x64"));
        assert!(skipped_stem("DXSETUP"));
        assert!(!skipped_stem("FalloutShelter"));
        assert!(!skipped_stem("redeclipse"));
    }
}
