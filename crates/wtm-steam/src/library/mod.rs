//! The owned library (`LibraryProvider`, ARCHITECTURE §12.2 step 3), in order:
//!
//! 1. [`WebLibrary`]: Web API `IPlayerService/GetOwnedGames` with an access token. Only the
//!    process of the QR approval has one (`auth` module docs); any other process falls straight
//!    through, sending nothing. Its errors arrive as HTML or JSON [M S03 Q3]; both are handled
//!    (`auth::web::classify`).
//! 2. [`CmLibrary`]: CM `Player.GetOwnedGames` with the refresh token, over the account's
//!    [`CmApi`] (steamroom's CM logon with our token, `auth::cm`), the provider that answers in
//!    practice [M M2 sitting 2026-11-04: 203 games].
//! 3. [`InstalledOnly`]: the apps with an `appmanifest_*.acf` in our library folders. The product
//!    chain leaves it out: a chain's answer replaces the library cache, so this list would pass
//!    for the owned one. `steam library` merges installed apps into its view instead.
//!
//! The first two send the same wide request (F6, contract-changes "M3 overnight: free-games"):
//! `include_appinfo`, `include_played_free_games`, `include_free_sub`, and `skip_unvetted_apps`
//! false so unvetted apps are included. The first list after a sign-in (the Web's) and every
//! later one (the CM's) should therefore agree [I]: the Web GET has never run on a real token, so
//! what the two new fields do there is not measured. A free game the account has never played is
//! still missing from the CM's answer [M for 630, read right after its licence was added]; by
//! Valve's documentation of `include_played_free_games`, GetOwnedGames returns a free game only
//! once it has been played, and no flag measured lifts that [I] (`compare` module docs).
//!
//! [`LibraryChain`] runs them in that order. It falls through on any error, but the installed-only
//! list answers only when nobody asked for a sign-in: a missing token or one the CM refuses is
//! the user's to fix (one QR scan), never papered over with a partial list. The Web API never
//! asks for that: its refusals are no verdict on the sign-in (`auth::web::RESCAN`).

mod cache;
pub mod compare;
pub mod store;

pub use cache::LibraryCache;

use crate::acf::AppManifest;
use crate::auth::cm::CmApi;
use crate::auth::web::{self, Answer, WebApi, WebRequest, eresult, str_field, u64_field};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use wtm_model::{CoreError, ErrorKind, LibraryProvider, OwnedApp, SteamAccountRef, SteamAuth};

/// `IPlayerService/GetOwnedGames`.
pub const OWNED_GAMES: &str = "IPlayerService/GetOwnedGames/v1/";

/// Owned games over the Web API.
pub struct WebLibrary {
    api: Arc<dyn WebApi>,
    auth: Arc<dyn SteamAuth>,
}

impl WebLibrary {
    pub fn new(api: Arc<dyn WebApi>, auth: Arc<dyn SteamAuth>) -> WebLibrary {
        WebLibrary { api, auth }
    }
}

/// Reads `response.games` of a GetOwnedGames answer. `Ok(None)` when Steam sent no list at all
/// (an empty `response`, as for a private profile seen without the owner's token): the chain
/// then asks the next provider.
pub fn parse_owned_games(
    r: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<Vec<OwnedApp>>, CoreError> {
    let Some(games) = r.get("games") else {
        return Ok(if r.contains_key("game_count") {
            Some(Vec::new())
        } else {
            None
        });
    };
    let games = games
        .as_array()
        .ok_or_else(|| CoreError::internal("GetOwnedGames: `games` is not a list"))?;
    let mut by_id: BTreeMap<u32, OwnedApp> = BTreeMap::new();
    for g in games {
        let Some(o) = g.as_object() else { continue };
        let Some(appid) = u64_field(o, "appid").and_then(|a| u32::try_from(a).ok()) else {
            continue;
        };
        let name = str_field(o, "name").unwrap_or_else(|| format!("App {appid}"));
        let playtime = u64_field(o, "playtime_forever")
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0);
        let last_played = u64_field(o, "rtime_last_played")
            .and_then(|t| u32::try_from(t).ok())
            .filter(|&t| t > 0);
        by_id.entry(appid).or_insert(OwnedApp {
            appid,
            name,
            playtime_minutes: playtime,
            last_played,
        });
    }
    Ok(Some(by_id.into_values().collect()))
}

#[async_trait]
impl LibraryProvider for WebLibrary {
    async fn owned(&self, account: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError> {
        let token = self.auth.access_token(account).await?;
        let req = WebRequest::get(OWNED_GAMES)
            .field("access_token", token)
            .field("steamid", account.steam_id.as_str())
            .field("include_appinfo", "1")
            .field("include_played_free_games", "1")
            .field("include_free_sub", "1")
            .field("skip_unvetted_apps", "0");
        let resp = self.api.call(req).await?;
        let r = match web::classify(&resp, "GetOwnedGames")? {
            Answer::Ok(r) => r,
            Answer::EResult(e) if eresult::is_transient(e) => {
                return Err(
                    CoreError::network("Steam could not list your games; try again")
                        .with_detail(format!("eresult {e}")),
                );
            }
            Answer::EResult(e) => {
                return Err(
                    CoreError::unsupported("Steam's Web API would not list your games")
                        .with_detail(format!("GetOwnedGames: eresult {e}")),
                );
            }
        };
        parse_owned_games(&r)?.ok_or_else(|| {
            CoreError::unsupported("Steam's Web API returned no game list for this account")
        })
    }
}

/// The CM session of an account (logged on with its refresh token and login name).
pub type CmFor = Arc<dyn Fn(&SteamAccountRef) -> Result<Arc<dyn CmApi>, CoreError> + Send + Sync>;

/// Owned games over the account's CM session (`Player.GetOwnedGames`). A missing token is the
/// session's `NeedsUserAction`, so the chain never papers over it.
pub struct CmLibrary {
    cm_for: CmFor,
}

impl CmLibrary {
    pub fn new(cm_for: CmFor) -> CmLibrary {
        CmLibrary { cm_for }
    }
}

#[async_trait]
impl LibraryProvider for CmLibrary {
    async fn owned(&self, account: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError> {
        let cm = (self.cm_for)(account)?;
        let mut apps = cm.owned_games(&account.steam_id).await?;
        apps.sort_by_key(|a| a.appid);
        apps.dedup_by_key(|a| a.appid);
        Ok(apps)
    }
}

/// The apps installed in our library folders (offline fallback).
pub struct InstalledOnly {
    steamapps: Vec<PathBuf>,
}

impl InstalledOnly {
    /// `steamapps` directories to scan (`wtm_model::steamapps_on` of each library).
    pub fn new(steamapps: Vec<PathBuf>) -> InstalledOnly {
        InstalledOnly { steamapps }
    }

    pub fn list(&self) -> Vec<OwnedApp> {
        let mut by_id = BTreeMap::new();
        for dir in &self.steamapps {
            for m in AppManifest::scan(dir).0 {
                by_id.entry(m.appid).or_insert(OwnedApp {
                    appid: m.appid,
                    name: if m.name.is_empty() {
                        format!("App {}", m.appid)
                    } else {
                        m.name
                    },
                    playtime_minutes: 0,
                    last_played: None,
                });
            }
        }
        by_id.into_values().collect()
    }
}

/// Web API, then CM, then (offline only) the installed list.
pub struct LibraryChain {
    providers: Vec<Arc<dyn LibraryProvider>>,
    offline: Option<InstalledOnly>,
}

impl LibraryChain {
    pub fn new(
        providers: Vec<Arc<dyn LibraryProvider>>,
        offline: Option<InstalledOnly>,
    ) -> LibraryChain {
        LibraryChain { providers, offline }
    }
}

#[async_trait]
impl LibraryProvider for LibraryChain {
    async fn owned(&self, account: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError> {
        let mut errors: Vec<CoreError> = Vec::new();
        for p in &self.providers {
            match p.owned(account).await {
                Ok(apps) => return Ok(apps),
                Err(e) if e.is_cancellation() => return Err(e),
                Err(e) => {
                    tracing::info!(
                        kind = %e.kind,
                        detail = e.detail.as_deref().unwrap_or(""),
                        "library provider failed; trying the next"
                    );
                    errors.push(e);
                }
            }
        }
        if let Some(e) = errors.iter().find(|e| e.kind == ErrorKind::NeedsUserAction) {
            return Err(e.clone());
        }
        if let Some(off) = &self.offline {
            let apps = off.list();
            if !apps.is_empty() {
                return Ok(apps);
            }
        }
        // The last provider's error: the first is routinely the Web provider's "no access token",
        // which says nothing about why the CM could not answer.
        Err(errors
            .pop()
            .unwrap_or_else(|| CoreError::unsupported("no Steam library source is available")))
    }
}

#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod tests;
