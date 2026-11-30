//! `EnvSet`: a complete, ordered environment with provenance, and the SIP guard
//! (ARCHITECTURE §4, §7.3, §11.3).
//!
//! Wine processes get an environment built from nothing: `envp` is exactly an `EnvSet`, nothing is
//! inherited. Each entry records where it came from (lane quirk, renderer, recipe layer, …) so
//! `env.redacted` and "Why?" can explain it.
//!
//! **SIP guard.** macOS strips `DYLD_*` when exec passes through a SIP-protected binary
//! (`/bin/sh`, `/usr/bin/env`, `/usr/bin/perl`) [M S02 §2, S03 Q1], so Sikarugir would silently
//! lose its dylib provider. [`EnvSet::check_exec`] refuses such targets while any `DYLD_*` key is
//! set, and [`GuardedExec`] is the only way to pair a program with an environment for spawning.

use crate::{ArtifactId, Layer, PrefixId, REDACTED, RendererId, UnixPath};
use serde::{Deserialize, Serialize, Serializer};
use std::fmt;
use std::path::{Component, Path};

/// Where an environment entry came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum EnvSource {
    /// The user session (`HOME`, `USER`, `LOGNAME`, `TMPDIR`, `LANG`).
    Session,
    /// A runtime's lane quirk or layout (`PATH`, `WINESERVER`, `SikarugirAppWine11`).
    Runtime { artifact: ArtifactId },
    /// A resolved runtime requirement (`DYLD_FALLBACK_LIBRARY_PATH` from the dylib provider).
    Requirement { artifact: ArtifactId },
    /// The prefix (`WINEPREFIX`, `WINEMSYNC`).
    Prefix { prefix: PrefixId },
    /// A renderer's strategy or env (`WINEDLLPATH_DXMT`, `VK_DRIVER_FILES`).
    Renderer { renderer: RendererId },
    /// A resolved config value from a layer (recipe, user, …).
    Config { layer: Layer },
    /// Steam launch facts (`SteamAppId`, `SteamGameId`).
    Steam,
    /// Diagnostics or probation escalation (`WINEDEBUG=err+all,fixme-all` on probation,
    /// `err+all,fixme-all,+coreaudio[,+loaddll]` in diagnostics; the Metal HUD).
    Diagnostics,
    /// Decided by the planner itself (defaults such as `WINEDEBUG=-all`).
    Plan,
}

/// One `KEY=value` with its provenance.
///
/// A `secret` value never leaves the process in clear: `Debug` and `Serialize` print
/// [`REDACTED`] in its place (so neither a `tracing` field nor `plan.json` can carry it, CLAUDE.md
/// hard rule 9), and only [`EnvSet::to_envp`] hands the real value to the spawner. A secret entry
/// read back from a file therefore holds the placeholder; the host re-injects the real value from
/// the Keychain at spawn time.
#[derive(Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvEntry {
    pub key: String,
    pub value: String,
    pub source: EnvSource,
    /// Redacted in `env.redacted`, `Debug`, every serialised form, logs and diagnostics bundles.
    #[serde(default)]
    pub secret: bool,
}

impl EnvEntry {
    /// The value as it may be shown: [`REDACTED`] for a secret.
    pub fn display_value(&self) -> &str {
        if self.secret { REDACTED } else { &self.value }
    }
}

impl fmt::Debug for EnvEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvEntry")
            .field("key", &self.key)
            .field("value", &self.display_value())
            .field("source", &self.source)
            .field("secret", &self.secret)
            .finish()
    }
}

impl Serialize for EnvEntry {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename = "EnvEntry")]
        struct Shown<'a> {
            key: &'a str,
            value: &'a str,
            source: &'a EnvSource,
            secret: bool,
        }
        Shown {
            key: &self.key,
            value: self.display_value(),
            source: &self.source,
            secret: self.secret,
        }
        .serialize(s)
    }
}

/// An environment problem.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnvError {
    #[error("invalid environment key {key:?} (empty, or contains `=` or NUL)")]
    BadKey { key: String },
    #[error("invalid value for {key} (contains NUL)")]
    BadValue { key: String },
    #[error("duplicate environment key {key}")]
    Duplicate { key: String },
    #[error(
        "refusing to exec {program}: it is SIP-protected and would strip {key} (spawn the Wine binary directly)"
    )]
    SipProtectedExec { program: String, key: String },
    #[error("refusing to exec {program:?}: not an absolute path while DYLD_* is set")]
    RelativeExec { program: String },
    #[error("{key} is fixed by the prefix and cannot be overridden")]
    Locked { key: String },
    #[error("{key} must keep the prefix's value {required:?} (only prepending is allowed)")]
    DroppedPrefixValue { key: String, required: String },
    /// `WINEDLLOVERRIDES` that does not parse (`entry` is the offending part).
    #[error("invalid WINEDLLOVERRIDES entry {entry:?} (expected `name[,name…]=n|b|n,b|b,n|d`)")]
    BadDllOverrides { entry: String },
    /// An extra `WINEDLLOVERRIDES` tried to change one of the prefix's own overrides
    /// (`winedbg.exe=d`, `winemenubuilder.exe=d`; WineDbg turns crashes into hangs).
    #[error("WINEDLLOVERRIDES must keep {name}={required} (the prefix's base override)")]
    DllOverrideLocked { name: String, required: String },
}

/// An ordered environment with unique keys.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(try_from = "Vec<EnvEntry>", into = "Vec<EnvEntry>")]
pub struct EnvSet {
    entries: Vec<EnvEntry>,
}

fn check_key(key: &str) -> Result<(), EnvError> {
    if key.is_empty() || key.contains('=') || key.contains('\0') {
        return Err(EnvError::BadKey {
            key: key.to_owned(),
        });
    }
    Ok(())
}

fn check_value(key: &str, value: &str) -> Result<(), EnvError> {
    if value.contains('\0') {
        return Err(EnvError::BadValue {
            key: key.to_owned(),
        });
    }
    Ok(())
}

impl EnvSet {
    pub fn new() -> EnvSet {
        EnvSet::default()
    }

    /// Builds a set from entries in order; fails on an invalid or duplicate key.
    pub fn from_entries(entries: Vec<EnvEntry>) -> Result<EnvSet, EnvError> {
        let mut set = EnvSet::new();
        for e in entries {
            if set.get(&e.key).is_some() {
                return Err(EnvError::Duplicate { key: e.key });
            }
            check_key(&e.key)?;
            check_value(&e.key, &e.value)?;
            set.entries.push(e);
        }
        Ok(set)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &EnvEntry> {
        self.entries.iter()
    }

    pub fn entry(&self, key: &str) -> Option<&EnvEntry> {
        self.entries.iter().find(|e| e.key == key)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entry(key).map(|e| e.value.as_str())
    }

    /// Sets `key`. An existing key keeps its position and takes the new value and source, so the
    /// order of a set is the order keys were first introduced.
    pub fn set(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
        source: EnvSource,
    ) -> Result<&mut EnvSet, EnvError> {
        self.put(key.into(), value.into(), source, false)
    }

    /// Like [`EnvSet::set`], marking the value secret (redacted everywhere it is printed).
    pub fn set_secret(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
        source: EnvSource,
    ) -> Result<&mut EnvSet, EnvError> {
        self.put(key.into(), value.into(), source, true)
    }

    fn put(
        &mut self,
        key: String,
        value: String,
        source: EnvSource,
        secret: bool,
    ) -> Result<&mut EnvSet, EnvError> {
        check_key(&key)?;
        check_value(&key, &value)?;
        match self.entries.iter_mut().find(|e| e.key == key) {
            Some(e) => {
                e.value = value;
                e.source = source;
                e.secret = secret;
            }
            None => self.entries.push(EnvEntry {
                key,
                value,
                source,
                secret,
            }),
        }
        Ok(self)
    }

    /// `key=value:old` (or `key=value` if unset). The entry takes `source`; a secret entry stays
    /// secret, because the joined value still contains the old one.
    pub fn prepend_path(
        &mut self,
        key: &str,
        value: &str,
        source: EnvSource,
    ) -> Result<&mut EnvSet, EnvError> {
        let secret = self.is_secret(key);
        let joined = match self.get(key) {
            Some(old) if !old.is_empty() => format!("{value}:{old}"),
            _ => value.to_owned(),
        };
        self.put(key.to_owned(), joined, source, secret)
    }

    /// `key=old:value` (or `key=value` if unset). The entry takes `source`; a secret entry stays
    /// secret.
    pub fn append_path(
        &mut self,
        key: &str,
        value: &str,
        source: EnvSource,
    ) -> Result<&mut EnvSet, EnvError> {
        let secret = self.is_secret(key);
        let joined = match self.get(key) {
            Some(old) if !old.is_empty() => format!("{old}:{value}"),
            _ => value.to_owned(),
        };
        self.put(key.to_owned(), joined, source, secret)
    }

    /// Whether `key` is present and marked secret.
    pub fn is_secret(&self, key: &str) -> bool {
        self.entry(key).is_some_and(|e| e.secret)
    }

    pub fn remove(&mut self, key: &str) -> Option<EnvEntry> {
        let i = self.entries.iter().position(|e| e.key == key)?;
        Some(self.entries.remove(i))
    }

    /// Applies every entry of `other` on top of `self`, in `other`'s order.
    pub fn overlay(&mut self, other: &EnvSet) {
        for e in &other.entries {
            // Keys in `other` are already valid, so `put` cannot fail.
            let _ = self.put(e.key.clone(), e.value.clone(), e.source.clone(), e.secret);
        }
    }

    /// Whether any `DYLD_*` key is present (which arms the SIP guard).
    pub fn has_dyld(&self) -> bool {
        self.entries.iter().any(|e| e.key.starts_with("DYLD_"))
    }

    /// The SIP guard: refuses exec targets under `/bin`, `/sbin`, `/usr` (except `/usr/local`) and
    /// `/System` while any `DYLD_*` key is set, and refuses non-absolute targets then too (a PATH
    /// lookup could land on `/bin/sh`). The check is lexical and case-insensitive (APFS is);
    /// callers that can do I/O pass a canonicalised path so a symlink cannot hide `/usr/bin/env`.
    pub fn check_exec(&self, program: &Path) -> Result<(), EnvError> {
        let Some(key) = self
            .entries
            .iter()
            .find(|e| e.key.starts_with("DYLD_"))
            .map(|e| e.key.clone())
        else {
            return Ok(());
        };
        if !program.is_absolute() {
            return Err(EnvError::RelativeExec {
                program: program.to_string_lossy().into_owned(),
            });
        }
        if is_sip_protected(program) {
            return Err(EnvError::SipProtectedExec {
                program: program.to_string_lossy().into_owned(),
                key,
            });
        }
        Ok(())
    }

    /// `KEY=value` strings for `posix_spawn`'s `envp`, in order.
    pub fn to_envp(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|e| format!("{}={}", e.key, e.value))
            .collect()
    }

    /// `KEY=value` lines with secret values replaced by `<redacted>`, for `env.redacted`. (Home
    /// and username redaction for diagnostics bundles happens in `wtm-diag`.)
    pub fn redacted_lines(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|e| format!("{}={}", e.key, e.display_value()))
            .collect()
    }
}

impl TryFrom<Vec<EnvEntry>> for EnvSet {
    type Error = EnvError;
    fn try_from(entries: Vec<EnvEntry>) -> Result<EnvSet, EnvError> {
        EnvSet::from_entries(entries)
    }
}

impl From<EnvSet> for Vec<EnvEntry> {
    fn from(set: EnvSet) -> Vec<EnvEntry> {
        set.entries
    }
}

/// Whether `path` lies under a SIP-protected system root, after lexical normalisation.
pub fn is_sip_protected(path: &Path) -> bool {
    let mut parts: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_string_lossy().to_ascii_lowercase()),
            Component::ParentDir => {
                parts.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    match parts.first().map(String::as_str) {
        Some("bin" | "sbin" | "system") => true,
        Some("usr") => parts.get(1).map(String::as_str) != Some("local"),
        // /private/… is not SIP-protected; /System/Volumes/Data/usr/… is covered by "system".
        _ => false,
    }
}

/// A program paired with the environment it will run with, checked by the SIP guard. The only way
/// to build one is [`GuardedExec::new`]; `wtm-sys::spawn` takes nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardedExec {
    program: UnixPath,
    args: Vec<String>,
    env: EnvSet,
    cwd: Option<UnixPath>,
}

impl GuardedExec {
    /// `args` excludes argv\[0\]; the spawner passes `program` as argv\[0\] (for a shim, the loader
    /// clone inside the bundle, which is what gives the game its identity, §11.2).
    pub fn new(
        program: UnixPath,
        args: Vec<String>,
        env: EnvSet,
        cwd: Option<UnixPath>,
    ) -> Result<GuardedExec, EnvError> {
        env.check_exec(program.as_path())?;
        if let Some(bad) = args.iter().find(|a| a.contains('\0')) {
            return Err(EnvError::BadValue {
                key: format!("argument {bad:?}"),
            });
        }
        Ok(GuardedExec {
            program,
            args,
            env,
            cwd,
        })
    }

    pub fn program(&self) -> &UnixPath {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn env(&self) -> &EnvSet {
        &self.env
    }

    pub fn cwd(&self) -> Option<&UnixPath> {
        self.cwd.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> EnvSource {
        EnvSource::Plan
    }

    #[test]
    fn set_keeps_first_position() {
        let mut e = EnvSet::new();
        e.set("A", "1", plan())
            .unwrap()
            .set("B", "2", plan())
            .unwrap();
        e.set("A", "3", EnvSource::Steam).unwrap();
        assert_eq!(e.to_envp(), ["A=3", "B=2"]);
        assert_eq!(e.entry("A").unwrap().source, EnvSource::Steam);
    }

    #[test]
    fn rejects_bad_keys_and_duplicates() {
        let mut e = EnvSet::new();
        assert!(matches!(
            e.set("", "x", plan()),
            Err(EnvError::BadKey { .. })
        ));
        assert!(matches!(
            e.set("A=B", "x", plan()),
            Err(EnvError::BadKey { .. })
        ));
        assert!(matches!(
            e.set("A", "x\0y", plan()),
            Err(EnvError::BadValue { .. })
        ));
        let dup = vec![
            EnvEntry {
                key: "A".into(),
                value: "1".into(),
                source: plan(),
                secret: false,
            },
            EnvEntry {
                key: "A".into(),
                value: "2".into(),
                source: plan(),
                secret: false,
            },
        ];
        assert!(matches!(
            EnvSet::from_entries(dup.clone()),
            Err(EnvError::Duplicate { .. })
        ));
        let json = serde_json::to_string(&dup).unwrap();
        assert!(
            serde_json::from_str::<EnvSet>(&json).is_err(),
            "deserialising validates too"
        );
    }

    #[test]
    fn path_joins() {
        let mut e = EnvSet::new();
        e.append_path("DYLD_FALLBACK_LIBRARY_PATH", "/gcenx/lib", plan())
            .unwrap();
        e.append_path("DYLD_FALLBACK_LIBRARY_PATH", "/usr/lib", plan())
            .unwrap();
        e.prepend_path("DYLD_FALLBACK_LIBRARY_PATH", "/d3dm/external", plan())
            .unwrap();
        assert_eq!(
            e.get("DYLD_FALLBACK_LIBRARY_PATH"),
            Some("/d3dm/external:/gcenx/lib:/usr/lib")
        );
    }

    #[test]
    fn sip_guard() {
        let mut e = EnvSet::new();
        e.set("WINEPREFIX", "/p", plan()).unwrap();
        assert!(
            e.check_exec(Path::new("/bin/sh")).is_ok(),
            "no DYLD_*: anything goes"
        );
        e.set("DYLD_FALLBACK_LIBRARY_PATH", "/lib:/usr/lib", plan())
            .unwrap();
        for bad in [
            "/bin/sh",
            "/usr/bin/env",
            "/usr/bin/perl",
            "/sbin/launchd",
            "/System/Library/x",
            "/usr/local/../bin/sh",
            "/USR/BIN/env",
            "/./bin/sh",
        ] {
            assert!(e.check_exec(Path::new(bad)).is_err(), "{bad}");
        }
        for ok in [
            "/usr/local/bin/wine",
            "/Users/user/Library/Application Support/jmac/shims/x.app/Contents/MacOS/x",
            "/opt/homebrew/bin/wine",
            "/private/tmp/wine",
        ] {
            assert!(e.check_exec(Path::new(ok)).is_ok(), "{ok}");
        }
        assert!(matches!(
            e.check_exec(Path::new("wine")),
            Err(EnvError::RelativeExec { .. })
        ));
        assert!(
            GuardedExec::new(
                UnixPath::new("/usr/bin/env").unwrap(),
                vec![],
                e.clone(),
                None
            )
            .is_err()
        );
        let ok =
            GuardedExec::new(UnixPath::new("/x/wine").unwrap(), vec!["a".into()], e, None).unwrap();
        assert_eq!(ok.args(), ["a"]);
    }

    #[test]
    fn secrets_are_redacted() {
        let mut e = EnvSet::new();
        e.set("A", "1", plan()).unwrap();
        e.set_secret("TOKEN", "hunter2", plan()).unwrap();
        assert_eq!(e.redacted_lines(), ["A=1", "TOKEN=<redacted>"]);
        assert_eq!(e.to_envp()[1], "TOKEN=hunter2");
        // Debug (what `tracing`'s `?env` prints) never shows the value…
        let dbg = format!("{e:?} {:?}", e.entry("TOKEN").unwrap());
        assert!(!dbg.contains("hunter2"), "{dbg}");
        assert!(dbg.contains("<redacted>"), "{dbg}");
        let guarded =
            GuardedExec::new(UnixPath::new("/x/wine").unwrap(), vec![], e.clone(), None).unwrap();
        assert!(!format!("{guarded:?}").contains("hunter2"));
        // …and neither does any serialised form (`plan.json` is a plain file).
        let json = serde_json::to_string(&e).unwrap();
        assert!(!json.contains("hunter2"), "{json}");
        assert!(json.contains(r#""value":"<redacted>""#), "{json}");
        let back: EnvSet = serde_json::from_str(&json).unwrap();
        assert!(back.is_secret("TOKEN"));
        assert_eq!(back.get("TOKEN"), Some(REDACTED));
        assert_eq!(back.get("A"), Some("1"));
        // Non-secret entries keep their exact serde shape.
        assert_eq!(
            serde_json::to_value(e.entry("A").unwrap()).unwrap(),
            serde_json::json!({ "key": "A", "value": "1", "source": { "kind": "plan" }, "secret": false })
        );
    }

    #[test]
    fn path_joins_keep_the_secret_flag() {
        let mut e = EnvSet::new();
        e.set_secret("SECRET_PATH", "/s", plan()).unwrap();
        e.prepend_path("SECRET_PATH", "/a", plan()).unwrap();
        e.append_path("SECRET_PATH", "/z", plan()).unwrap();
        assert_eq!(e.get("SECRET_PATH"), Some("/a:/s:/z"));
        assert!(e.is_secret("SECRET_PATH"));
        assert_eq!(e.redacted_lines(), ["SECRET_PATH=<redacted>"]);
        // A plain key stays plain.
        e.append_path("PATH", "/bin", plan()).unwrap();
        assert!(!e.is_secret("PATH"));
        // `set` (a full replacement) decides afresh.
        e.set("SECRET_PATH", "/public", plan()).unwrap();
        assert!(!e.is_secret("SECRET_PATH"));
        // `overlay` carries the flag.
        let mut base = EnvSet::new();
        base.overlay(&{
            let mut s = EnvSet::new();
            s.set_secret("T", "x", plan()).unwrap();
            s
        });
        assert!(base.is_secret("T"));
    }
}
