//! The file list a scan reads markers from: a bounded walk of an install directory, or a depot
//! manifest's file list for the pre-download pass (ARCHITECTURE §10.1).

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

/// Bounds of a directory walk. A game tree is walked to find side files and markers only, so
/// the walk stops early rather than read a whole 100 GB library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkLimits {
    /// Directory levels below the root.
    pub max_depth: usize,
    /// Entries (files and directories) recorded.
    pub max_entries: usize,
}

impl Default for WalkLimits {
    fn default() -> WalkLimits {
        WalkLimits {
            max_depth: 8,
            max_entries: 100_000,
        }
    }
}

/// One entry: its relative path with `/` separators, as found, and lowercased for matching.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileEntry {
    pub path: String,
    pub lower: String,
    pub is_dir: bool,
}

/// The files and directories under an install root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileIndex {
    entries: Vec<FileEntry>,
    /// The walk hit a limit; markers deeper or later may have been missed.
    pub truncated: bool,
}

impl FileIndex {
    /// Walks `root` (symlinks are not followed; unreadable directories are skipped).
    pub fn walk(root: &Path, limits: WalkLimits) -> io::Result<FileIndex> {
        let mut entries = Vec::new();
        let mut truncated = false;
        // Fails here (not silently) when the root itself is unreadable.
        let first = std::fs::read_dir(root)?;
        let mut stack: Vec<(String, usize, std::fs::ReadDir)> = vec![(String::new(), 0, first)];
        while let Some((prefix, depth, mut rd)) = stack.pop() {
            while let Some(item) = rd.next() {
                let Ok(item) = item else { continue };
                let Ok(ft) = item.file_type() else { continue };
                let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if entries.len() >= limits.max_entries {
                    truncated = true;
                    break;
                }
                let path = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                let is_dir = ft.is_dir();
                entries.push(FileEntry {
                    lower: path.to_lowercase(),
                    path: path.clone(),
                    is_dir,
                });
                if is_dir {
                    if depth + 1 > limits.max_depth {
                        truncated = true;
                    } else if let Ok(sub) = std::fs::read_dir(item.path()) {
                        // Descend now and resume this directory afterwards: at most
                        // `max_depth + 1` directories are open at once.
                        stack.push((prefix.clone(), depth, rd));
                        stack.push((path, depth + 1, sub));
                        break;
                    }
                }
            }
            if truncated && entries.len() >= limits.max_entries {
                break;
            }
        }
        entries.sort();
        Ok(FileIndex { entries, truncated })
    }

    /// A depot manifest's file list (`\` or `/` separators); directories are inferred.
    pub fn from_list<I, S>(paths: I) -> FileIndex
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut files = BTreeSet::new();
        let mut dirs = BTreeSet::new();
        for p in paths {
            let p = p.as_ref().replace('\\', "/");
            let p = p.trim_matches('/');
            if p.is_empty() {
                continue;
            }
            let mut acc = String::new();
            let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
            for (i, part) in parts.iter().enumerate() {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                if i + 1 < parts.len() {
                    dirs.insert(acc.clone());
                }
            }
            files.insert(acc);
        }
        let mut entries: Vec<FileEntry> = files
            .into_iter()
            .map(|p| (p, false))
            .chain(dirs.into_iter().map(|d| (d, true)))
            .map(|(path, is_dir)| FileEntry {
                lower: path.to_lowercase(),
                path,
                is_dir,
            })
            .collect();
        entries.sort();
        FileIndex {
            entries,
            truncated: false,
        }
    }

    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub fn files(&self) -> impl Iterator<Item = &FileEntry> {
        self.entries.iter().filter(|e| !e.is_dir)
    }

    pub fn dirs(&self) -> impl Iterator<Item = &FileEntry> {
        self.entries.iter().filter(|e| e.is_dir)
    }

    /// A file whose last component is `name` (case-insensitive), anywhere.
    pub fn find_file_named(&self, name: &str) -> Option<&FileEntry> {
        let name = name.to_lowercase();
        self.files().find(|e| file_name(&e.lower) == name)
    }

    /// A directory whose last component is `name` (case-insensitive), anywhere.
    pub fn has_dir_named(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.dirs().any(|e| file_name(&e.lower) == name)
    }

    /// Entries whose relative path matches a `*` pattern (case-insensitive).
    pub fn matching<'a>(&'a self, pattern: &'a str) -> impl Iterator<Item = &'a FileEntry> + 'a {
        let pattern = pattern.replace('\\', "/").to_lowercase();
        self.entries
            .iter()
            .filter(move |e| glob_match(pattern.trim_matches('/'), &e.lower))
    }
}

/// The last `/` component.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `*` matches any run of characters except `/`; everything else matches itself. Both sides are
/// expected lowercased already.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            // Backtrack: let the star swallow one more character, never a `/`.
            if t[st] == b'/' {
                return false;
            }
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("*.exe", "game.exe"));
        assert!(!glob_match("*.exe", "bin/game.exe"));
        assert!(glob_match("bin/*/x.dll", "bin/win64/x.dll"));
        assert!(glob_match("easyanticheat/*", "easyanticheat/settings.json"));
        assert!(!glob_match("a*c", "ab/c"));
        assert!(glob_match(
            "vcredist/*/vc_redist.x64.exe",
            "vcredist/2022/vc_redist.x64.exe"
        ));
        assert!(glob_match("*", ""));
        assert!(!glob_match("", "x"));
    }

    #[test]
    fn manifest_lists_infer_directories() {
        let ix = FileIndex::from_list([
            "Game.exe",
            "Game_Data\\globalgamemanagers",
            "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
        ]);
        assert!(ix.has_dir_named("game_data"));
        assert!(ix.has_dir_named("_COMMONREDIST"));
        assert_eq!(
            ix.find_file_named("vc_redist.x64.exe")
                .map(|e| e.path.as_str()),
            Some("_CommonRedist/vcredist/2022/VC_redist.x64.exe")
        );
        assert_eq!(ix.files().count(), 3);
    }

    #[test]
    fn walk_is_bounded_and_skips_nothing_within_bounds() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b/c")).unwrap();
        std::fs::write(d.path().join("a/b/c/deep.txt"), "x").unwrap();
        std::fs::write(d.path().join("top.exe"), "x").unwrap();
        let ix = FileIndex::walk(d.path(), WalkLimits::default()).unwrap();
        let paths: Vec<_> = ix.entries().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["a", "a/b", "a/b/c", "a/b/c/deep.txt", "top.exe"]);
        assert!(!ix.truncated);
        let shallow = FileIndex::walk(
            d.path(),
            WalkLimits {
                max_depth: 1,
                max_entries: 100,
            },
        )
        .unwrap();
        assert!(shallow.truncated);
        assert!(shallow.find_file_named("deep.txt").is_none());
        let few = FileIndex::walk(
            d.path(),
            WalkLimits {
                max_depth: 8,
                max_entries: 2,
            },
        )
        .unwrap();
        assert!(few.truncated);
        assert_eq!(few.entries().len(), 2);
        assert!(FileIndex::walk(&d.path().join("missing"), WalkLimits::default()).is_err());
    }
}
