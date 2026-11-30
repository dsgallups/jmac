//! `$DATA/steam/account.json`: which account is signed in (§12.1). It holds the SteamID and the
//! public persona only, never a token and never the login name (hard rules 1 and 9); the
//! refresh token lives in the Keychain under [`super::token_key`].

use serde::{Deserialize, Serialize};
use std::path::Path;
use wtm_model::{CoreError, SteamId};

/// The signed-in account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRecord {
    pub schema: u32,
    pub steam_id: SteamId,
    /// The public display name, when Steam told us.
    pub persona: Option<String>,
    /// Unix seconds.
    pub signed_in_at: u64,
}

impl AccountRecord {
    pub const SCHEMA: u32 = 1;

    pub fn new(steam_id: SteamId, persona: Option<String>, signed_in_at: u64) -> AccountRecord {
        AccountRecord {
            schema: Self::SCHEMA,
            steam_id,
            persona,
            signed_in_at,
        }
    }

    /// Reads the record; `Ok(None)` when nobody is signed in.
    pub fn read(path: &Path) -> Result<Option<AccountRecord>, CoreError> {
        read_json(path, "account")
    }

    pub fn write(&self, path: &Path) -> Result<(), CoreError> {
        let b = serde_json::to_vec_pretty(self).map_err(|e| CoreError::internal(e.to_string()))?;
        write_atomic(path, &b)
    }
}

/// Reads a JSON state file; `Ok(None)` when it does not exist, `Integrity` when it is damaged.
pub fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    what: &str,
) -> Result<Option<T>, CoreError> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| {
            CoreError::integrity(format!("the Steam {what} file is damaged"))
                .with_detail(format!("{}: {e}", path.display()))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(
            CoreError::internal(format!("cannot read the Steam {what} file"))
                .with_detail(e.to_string()),
        ),
    }
}

/// Writes `bytes` to `path` atomically (a temporary file in the same folder, then a rename).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let io = |what: &str, e: std::io::Error| {
        CoreError::internal(format!("cannot {what} a Steam state file")).with_detail(e.to_string())
    };
    let dir = path
        .parent()
        .ok_or_else(|| CoreError::internal("a Steam state file has no folder"))?;
    std::fs::create_dir_all(dir).map_err(|e| io("create the folder of", e))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Unique per writer, so two writers of one file in this process never share a temporary.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp-{}-{n}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| io("write", e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io("commit", e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_account_record_round_trip_and_damage() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("steam/account.json");
        assert_eq!(AccountRecord::read(&p).unwrap(), None);
        let r = AccountRecord::new(
            SteamId::new("76561197960287930").unwrap(),
            Some("Fake Player".into()),
            1_790_000_000,
        );
        r.write(&p).unwrap();
        assert_eq!(AccountRecord::read(&p).unwrap(), Some(r));
        std::fs::write(&p, "{").unwrap();
        assert_eq!(
            AccountRecord::read(&p).unwrap_err().kind,
            wtm_model::ErrorKind::Integrity
        );
        // Unknown fields (a token, say) are refused, so nothing smuggles one in.
        std::fs::write(
            &p,
            r#"{"schema":1,"steam_id":"76561197960287930","persona":null,"signed_in_at":1,"refresh_token":"x"}"#,
        )
        .unwrap();
        assert!(AccountRecord::read(&p).is_err());
    }
}
