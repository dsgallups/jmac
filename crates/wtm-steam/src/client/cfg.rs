//! `steam.cfg` and the host's own record of a Steam prefix.
//!
//! - **`steam.cfg`** (CRLF, next to `steam.exe`): `BootStrapperInhibitAll=enable` and
//!   `BootStrapperForceSelfUpdate=disable` [M S03]. Written once a provisioning run has installed
//!   the pinned build; every later start runs **without** `-overridepackageurl` and the
//!   bootstrapper logs `Suppressing Steam update` [M WP-0R.4 hold runs] (§12.2 step 9.4). A build
//!   change removes it first (§12.2 step 11).
//! - **`steam-client.toml`** (in the prefix dir, beside `wintomac-prefix.toml`): which build the
//!   host provisioned, whether provisioning finished, and why the client is broken, if it is.
//!   Health itself is read from Steam's files ([`crate::health`]); this only remembers what the
//!   files cannot say.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use wtm_model::CoreError;

/// The exact bytes of `steam.cfg`.
pub const STEAM_CFG: &str =
    "BootStrapperInhibitAll=enable\r\nBootStrapperForceSelfUpdate=disable\r\n";

/// The record's file name in the prefix dir.
pub const RECORD: &str = "steam-client.toml";

fn io(what: &str, p: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", p.display()))
}

/// Writes `steam.cfg` atomically.
pub fn write_steam_cfg(path: &Path) -> Result<(), CoreError> {
    atomic_write(path, STEAM_CFG.as_bytes())
}

/// `steam.cfg` is present with our content.
pub fn has_steam_cfg(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b == STEAM_CFG.as_bytes())
}

/// Removes `steam.cfg` (a missing file is fine).
pub fn remove_steam_cfg(path: &Path) -> Result<(), CoreError> {
    remove_if_present(path)
}

pub(crate) fn remove_if_present(path: &Path) -> Result<(), CoreError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io("remove", path, e)),
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| io("write", &tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io("rename", &tmp, e)
    })
}

/// `steam-client.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientRecord {
    pub schema: u32,
    /// The build the last provisioning (or repair) installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<u32>,
    /// Provisioning finished: the pin was verified and `steam.cfg` written.
    #[serde(default)]
    pub provisioned: bool,
    /// Why the client is broken (a signature id or a gate that failed); cleared by a good run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken: Option<String>,
}

impl ClientRecord {
    pub const SCHEMA: u32 = 1;

    pub fn path(prefix_dir: &Path) -> PathBuf {
        prefix_dir.join(RECORD)
    }

    /// The record, or an empty one when there is none (or it is unreadable: it is a hint only).
    pub fn read(prefix_dir: &Path) -> ClientRecord {
        std::fs::read_to_string(ClientRecord::path(prefix_dir))
            .ok()
            .and_then(|t| toml::from_str::<ClientRecord>(&t).ok())
            .filter(|r| r.schema == ClientRecord::SCHEMA)
            .unwrap_or(ClientRecord {
                schema: ClientRecord::SCHEMA,
                ..ClientRecord::default()
            })
    }

    pub fn write(&self, prefix_dir: &Path) -> Result<(), CoreError> {
        let text = toml::to_string(self)
            .map_err(|e| CoreError::internal(format!("serialise {RECORD}: {e}")))?;
        atomic_write(&ClientRecord::path(prefix_dir), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_steam_cfg_is_crlf_and_round_trips() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("steam.cfg");
        assert!(!has_steam_cfg(&p));
        write_steam_cfg(&p).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(
            b,
            b"BootStrapperInhibitAll=enable\r\nBootStrapperForceSelfUpdate=disable\r\n"
        );
        assert!(has_steam_cfg(&p));
        remove_steam_cfg(&p).unwrap();
        remove_steam_cfg(&p).unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn client_record_round_trips_and_defaults() {
        let t = tempfile::tempdir().unwrap();
        let empty = ClientRecord::read(t.path());
        assert_eq!(empty.schema, ClientRecord::SCHEMA);
        assert!(!empty.provisioned && empty.build.is_none());
        let r = ClientRecord {
            schema: ClientRecord::SCHEMA,
            build: Some(1_791_918_634),
            provisioned: true,
            broken: None,
        };
        r.write(t.path()).unwrap();
        assert_eq!(ClientRecord::read(t.path()), r);
        let text = std::fs::read_to_string(ClientRecord::path(t.path())).unwrap();
        assert!(text.contains("build = 1791918634"), "{text}");
        std::fs::write(ClientRecord::path(t.path()), "schema = 99\n").unwrap();
        assert_eq!(ClientRecord::read(t.path()).schema, ClientRecord::SCHEMA);
    }
}
