//! The owned-games cache, `$DATA/steam/accounts/<acct8>/library.json` (§12.2 step 3: "results
//! are cached and usable offline"). It moves into `state.sqlite` (`0100_steam.sql`,
//! `steam_owned_apps`) once WP-1.1's store and migration runner are on the branch.

use crate::auth::account::{read_json, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::Path;
use wtm_model::{CoreError, OwnedApp};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryCache {
    pub schema: u32,
    /// Unix seconds.
    pub refreshed_at: u64,
    pub apps: Vec<OwnedApp>,
}

impl LibraryCache {
    pub const SCHEMA: u32 = 1;

    /// The cached apps; empty when there is no cache yet.
    pub fn read_apps(path: &Path) -> Result<Vec<OwnedApp>, CoreError> {
        Ok(read_json::<LibraryCache>(path, "library cache")?
            .map(|c| c.apps)
            .unwrap_or_default())
    }

    pub fn write_apps(path: &Path, apps: &[OwnedApp], now_unix: u64) -> Result<(), CoreError> {
        let c = LibraryCache {
            schema: Self::SCHEMA,
            refreshed_at: now_unix,
            apps: apps.to_vec(),
        };
        let b = serde_json::to_vec(&c).map_err(|e| CoreError::internal(e.to_string()))?;
        write_atomic(path, &b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_cache_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a/library.json");
        assert!(LibraryCache::read_apps(&p).unwrap().is_empty());
        let apps = vec![OwnedApp {
            appid: 10,
            name: "CS".into(),
            playtime_minutes: 1,
            last_played: None,
        }];
        LibraryCache::write_apps(&p, &apps, 5).unwrap();
        assert_eq!(LibraryCache::read_apps(&p).unwrap(), apps);
    }
}
