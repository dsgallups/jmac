//! Path types (ARCHITECTURE §4). Pure: nothing here touches the filesystem.
//!
//! - [`UnixPath`]: an absolute, UTF-8 host path (TOML and JSON need strings).
//! - [`RelPath`]: a relative path inside an artifact or prefix; never absolute, never `..`.
//! - [`DosPath`]: a drive-letter Windows path as Wine sees it (`D:\Game.exe`).
//!
//! Paths never cross IPC (the UI gets opaque `PathRef` ids, §16.3), so none of these derive
//! `specta::Type`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

/// A path that does not fit its type.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind} {value:?}: {reason}")]
pub struct PathError {
    pub kind: &'static str,
    pub value: String,
    pub reason: &'static str,
}

/// An absolute UTF-8 host path.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnixPath(PathBuf);

impl UnixPath {
    pub fn new(p: impl Into<PathBuf>) -> Result<UnixPath, PathError> {
        let p = p.into();
        let err = |reason| PathError {
            kind: "absolute path",
            value: p.to_string_lossy().into_owned(),
            reason,
        };
        let Some(s) = p.to_str() else {
            return Err(err("not UTF-8"));
        };
        if !p.is_absolute() {
            return Err(err("not absolute"));
        }
        if s.contains('\0') {
            return Err(err("contains NUL"));
        }
        Ok(UnixPath(p))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        // The constructor guarantees UTF-8.
        self.0.to_str().unwrap_or_default()
    }

    pub fn into_path_buf(self) -> PathBuf {
        self.0
    }

    /// `self/rel`. Always absolute, because `rel` can neither be absolute nor climb out.
    pub fn join(&self, rel: &RelPath) -> UnixPath {
        UnixPath(self.0.join(rel.as_str()))
    }

    /// `self/name` for a literal component known to be valid at compile time.
    pub(crate) fn join_component(&self, name: &'static str) -> UnixPath {
        debug_assert!(!name.is_empty() && !name.contains('/') && name != "." && name != "..");
        UnixPath(self.0.join(name))
    }

    /// `self/name` for one plain path component (no `/`, not `.`/`..`).
    pub fn child(&self, name: &str) -> Result<UnixPath, PathError> {
        let rel = RelPath::new(name)?;
        if rel.as_str().contains('/') {
            return Err(PathError {
                kind: "path component",
                value: name.to_owned(),
                reason: "contains /",
            });
        }
        Ok(self.join(&rel))
    }

    pub fn parent(&self) -> Option<UnixPath> {
        self.0.parent().map(|p| UnixPath(p.to_path_buf()))
    }

    /// Lexically resolves `.` and `..` (no symlink resolution: that needs I/O, which is the
    /// caller's job). Used by the SIP guard so `/usr/local/../bin/sh` is seen as `/usr/bin/sh`.
    pub fn lexically_normal(&self) -> UnixPath {
        let mut out = PathBuf::from("/");
        for c in self.0.components() {
            match c {
                Component::Normal(n) => out.push(n),
                Component::ParentDir => {
                    out.pop();
                }
                Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
            }
        }
        UnixPath(out)
    }

    pub fn starts_with(&self, base: &UnixPath) -> bool {
        self.0.starts_with(&base.0)
    }
}

impl fmt::Debug for UnixPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

impl fmt::Display for UnixPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl AsRef<Path> for UnixPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl FromStr for UnixPath {
    type Err = PathError;
    fn from_str(s: &str) -> Result<UnixPath, PathError> {
        UnixPath::new(s)
    }
}

impl TryFrom<PathBuf> for UnixPath {
    type Error = PathError;
    fn try_from(p: PathBuf) -> Result<UnixPath, PathError> {
        UnixPath::new(p)
    }
}

impl Serialize for UnixPath {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for UnixPath {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<UnixPath, D::Error> {
        UnixPath::new(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// A relative path with `/` separators: no leading `/`, no `.`/`..` components, no empty
/// components. Stored normalised (`a//b/` is rejected rather than rewritten).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelPath(String);

impl RelPath {
    pub fn new(s: impl Into<String>) -> Result<RelPath, PathError> {
        let s = s.into();
        let err = |reason| PathError {
            kind: "relative path",
            value: s.clone(),
            reason,
        };
        if s.is_empty() {
            return Err(err("empty"));
        }
        if s.starts_with('/') {
            return Err(err("absolute"));
        }
        if s.contains('\0') || s.contains('\\') {
            return Err(err("contains NUL or backslash"));
        }
        for part in s.split('/') {
            match part {
                "" => return Err(err("empty component")),
                "." | ".." => return Err(err("dot component")),
                _ => {}
            }
        }
        Ok(RelPath(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `self/other`.
    pub fn join(&self, other: &RelPath) -> RelPath {
        RelPath(format!("{}/{}", self.0, other.0))
    }

    /// The last component.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }
}

impl fmt::Debug for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for RelPath {
    type Err = PathError;
    fn from_str(s: &str) -> Result<RelPath, PathError> {
        RelPath::new(s)
    }
}

impl Serialize for RelPath {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RelPath {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<RelPath, D::Error> {
        RelPath::new(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// A drive-letter Windows path as Wine resolves it: `X:\…`. Forward slashes are accepted and
/// normalised to backslashes; the drive letter is stored uppercase.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DosPath(String);

impl DosPath {
    pub fn new(s: impl Into<String>) -> Result<DosPath, PathError> {
        let s = s.into();
        let err = |reason| PathError {
            kind: "DOS path",
            value: s.clone(),
            reason,
        };
        let b = s.as_bytes();
        if b.len() < 3
            || !b[0].is_ascii_alphabetic()
            || b[1] != b':'
            || !matches!(b[2], b'\\' | b'/')
        {
            return Err(err("expected X:\\…"));
        }
        if s.contains('\0') {
            return Err(err("contains NUL"));
        }
        let mut norm = String::with_capacity(s.len());
        norm.push(char::from(b[0].to_ascii_uppercase()));
        norm.extend(s[1..].chars().map(|c| if c == '/' { '\\' } else { c }));
        if norm[3..].split('\\').any(|p| p == "..") {
            return Err(err("dot-dot component"));
        }
        Ok(DosPath(norm))
    }

    /// Builds `X:\rel\with\backslashes` from a drive letter and a relative path.
    pub fn on_drive(drive: DriveLetter, rel: &RelPath) -> DosPath {
        DosPath(format!(
            "{}:\\{}",
            drive.as_char().to_ascii_uppercase(),
            rel.as_str().replace('/', "\\")
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn drive(&self) -> DriveLetter {
        // The constructor guarantees an ASCII letter in position 0.
        DriveLetter(char::from(self.0.as_bytes()[0].to_ascii_lowercase()))
    }

    /// The last component (`Game.exe`).
    pub fn file_name(&self) -> &str {
        self.0.rsplit('\\').next().unwrap_or(&self.0)
    }
}

impl fmt::Debug for DosPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

impl fmt::Display for DosPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for DosPath {
    type Err = PathError;
    fn from_str(s: &str) -> Result<DosPath, PathError> {
        DosPath::new(s)
    }
}

impl Serialize for DosPath {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DosPath {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<DosPath, D::Error> {
        DosPath::new(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// A Wine drive letter, stored lowercase as in `dosdevices/d:`. Serialises as a one-letter string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(type = String))]
pub struct DriveLetter(char);

impl DriveLetter {
    pub const C: DriveLetter = DriveLetter('c');
    /// The install root of a DRM-free game (§9.4).
    pub const D: DriveLetter = DriveLetter('d');
    /// An installer's folder, for that job only (§9.4).
    pub const I: DriveLetter = DriveLetter('i');
    /// The default Steam library folder in the Steam prefix (§9.6).
    pub const S: DriveLetter = DriveLetter('s');
    /// `/` in `Open` prefixes.
    pub const Z: DriveLetter = DriveLetter('z');

    pub fn new(c: char) -> Result<DriveLetter, PathError> {
        if c.is_ascii_alphabetic() {
            Ok(DriveLetter(c.to_ascii_lowercase()))
        } else {
            Err(PathError {
                kind: "drive letter",
                value: c.to_string(),
                reason: "expected a-z",
            })
        }
    }

    pub fn as_char(self) -> char {
        self.0
    }

    /// `dosdevices/<letter>:`.
    pub fn dosdevice(self) -> String {
        format!("{}:", self.0)
    }
}

impl Serialize for DriveLetter {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut buf = [0u8; 4];
        s.serialize_str(self.0.encode_utf8(&mut buf))
    }
}

impl<'de> Deserialize<'de> for DriveLetter {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<DriveLetter, D::Error> {
        let s = String::deserialize(d)?;
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => DriveLetter::new(c).map_err(serde::de::Error::custom),
            _ => Err(serde::de::Error::custom(format!(
                "invalid drive letter {s:?}: expected one letter"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_paths() {
        let p = UnixPath::new("/Users/user/Library/Application Support/jmac").unwrap();
        assert_eq!(
            p.join(&RelPath::new("prefixes/g-x").unwrap()).as_str(),
            "/Users/user/Library/Application Support/jmac/prefixes/g-x"
        );
        assert!(UnixPath::new("relative/path").is_err());
        assert!(
            UnixPath::new("~/Library").is_err(),
            "a quoted tilde never expands (CLAUDE.md rule 5)"
        );
        assert_eq!(
            UnixPath::new("/usr/local/../bin/./sh")
                .unwrap()
                .lexically_normal()
                .as_str(),
            "/usr/bin/sh"
        );
        assert!(p.child("a/b").is_err());
        assert!(p.child("..").is_err());
    }

    #[test]
    fn rel_paths() {
        assert!(RelPath::new("lib/wine/x86_64-unix/wine").is_ok());
        assert_eq!(
            RelPath::new("Wine Devel.app/Contents").unwrap().file_name(),
            "Contents"
        );
        for bad in ["", "/abs", "a/../b", "./a", "a//b", "a/", "a\\b"] {
            assert!(RelPath::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn dos_paths() {
        let p = DosPath::new("s:/steamapps/common/Fallout Shelter/FalloutShelter.exe").unwrap();
        assert_eq!(
            p.as_str(),
            "S:\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"
        );
        assert_eq!(p.drive(), DriveLetter::S);
        assert_eq!(p.file_name(), "FalloutShelter.exe");
        assert_eq!(
            DosPath::on_drive(DriveLetter::D, &RelPath::new("bin/Game.exe").unwrap()).as_str(),
            "D:\\bin\\Game.exe"
        );
        for bad in ["Game.exe", "C:", "1:\\x", "C:\\..\\x", "\\\\server\\share"] {
            assert!(DosPath::new(bad).is_err(), "{bad:?}");
        }
        assert!(DriveLetter::new('7').is_err());
        assert_eq!(DriveLetter::new('D').unwrap(), DriveLetter::D);
    }
}
