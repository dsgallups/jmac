//! Our owned list against the one Steam's own window shows, with no Web API key.
//!
//! Valve's window showed 213 games while `steam library --count` said 205, and that count moved
//! 202, 203, 205 over one evening [M M2 sitting 2026-11-04]. The cached list still held 202, none
//! of them the three titles installed that evening, so the count moved because `steam library`
//! adds installed titles to the list, and not because the CM's answer changed [I, read from the
//! sitting's files]. Those three are free games, and so are the other titles the client lists
//! and the CM does not: the CM call asks for `include_played_free_games`, so a free game joins the
//! list only once it has been played [I]. Hidden games and Family Sharing are the other
//! candidates for what is left.
//!
//! The M3 sitting measured the wider request (`include_free_sub` and unvetted apps) on the same
//! logon: 205 games against the narrow 202 on 2026-11-07, then 206 against 203 on 2026-11-08,
//! with the same three titles more both times and nothing less. Two of those three are games in
//! the client's cache. The product's request is the wide one (F6, contract-changes "M3
//! overnight: free-games"; `auth::cm` `owned_request`). It still left out twelve games the client
//! lists, among them two installed and played free titles (356670, 967460). It also left out
//! Alien Swarm (630), checked right after the user added its free licence. Neither answer had it
//! [M]. By Valve's documentation, GetOwnedGames returns a free game only once it has been played
//! [I]; one read right after the licence was added cannot tell that rule from a lag. The
//! account's licence list (the CM's `ClientLicenseList`, then PICS package info) is what would
//! list such a game; nothing here reads it yet.
//!
//! `steam library --compare-client` puts the lists side by side so a sitting can name the
//! difference title by title:
//!
//! - **ours:** the cached owned list, the one every screen shows;
//! - **wide:** the CM's answer now ([`CmApi::owned_games`](crate::auth::cm::CmApi), the
//!   product's request). With `--refresh` it is the list just cached, so `only_wide` is empty;
//!   without it, `only_wide` is what the next refresh adds. It needs the sign-in but no key;
//! - **client:** what the Windows client has cached for this account, read from its
//!   `appcache/`: a folder under `librarycache/` per app it has art for, and `appinfo.vdf` for
//!   the app's `common/type` and name. No key, no token, no network.
//!
//! Only those two `appcache/` paths are opened, read-only. `userdata/`, `config/` and every token
//! file stay unread (§12.1), so the Hidden collection cannot be seen from here: that one is for
//! the user to read in Valve's window.

use crate::vdf::parse_appinfo;
use std::collections::BTreeMap;
use std::path::Path;
use wtm_model::{CoreError, OwnedApp};

/// `appinfo.vdf` larger than this is not read: the client's holds about 2 MB for 200 games.
pub const MAX_APPINFO_BYTES: u64 = 256 * 1024 * 1024;

/// What the client's cache says of one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientApp {
    pub appid: u32,
    /// `common/name`, or `App <id>` when `appinfo.vdf` has no entry.
    pub name: String,
    /// `common/type` in lower case (`game`, `dlc`, `demo`, `tool`, `application`, …), empty when
    /// `appinfo.vdf` has no entry.
    pub kind: String,
}

impl ClientApp {
    /// What Valve's Games list counts [I]: not DLC, tools, configs or the client's own apps.
    pub fn is_game(&self) -> bool {
        self.kind == "game"
    }
}

/// Every app the client has cached for the account, by id.
pub fn read_client_apps(steam_dir: &Path) -> Result<BTreeMap<u32, ClientApp>, CoreError> {
    let cache = steam_dir.join("appcache");
    let names = std::fs::read_dir(cache.join("librarycache")).map_err(|e| {
        CoreError::not_found("the Windows Steam client has no library cache yet")
            .with_detail(e.kind().to_string())
    })?;
    let mut apps: BTreeMap<u32, ClientApp> = names
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&appid| appid > 0)
        .map(|appid| {
            (
                appid,
                ClientApp {
                    appid,
                    name: format!("App {appid}"),
                    kind: String::new(),
                },
            )
        })
        .collect();
    let file = cache.join("appinfo.vdf");
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    if size == 0 || size > MAX_APPINFO_BYTES {
        return Ok(apps);
    }
    let parsed = std::fs::read(&file)
        .ok()
        .and_then(|bytes| parse_appinfo(&bytes).ok());
    for entry in parsed.map(|p| p.apps).unwrap_or_default() {
        let (Some(app), Some(common)) = (
            apps.get_mut(&entry.appid),
            entry.appinfo().and_then(|i| i.obj("common")),
        ) else {
            continue;
        };
        if let Some(name) = common.str("name") {
            app.name = name.into_owned();
        }
        if let Some(kind) = common.str("type") {
            app.kind = kind.to_ascii_lowercase();
        }
    }
    Ok(apps)
}

/// The lists compared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comparison {
    /// Games in our list.
    pub ours: usize,
    /// Games in the CM's answer now; `None` when it could not be asked.
    pub wide: Option<usize>,
    /// Games the client's cache lists; `None` when the client has no cache.
    pub client: Option<usize>,
    /// In the CM's answer now and not in ours.
    pub only_wide: Vec<(u32, String)>,
    /// A game in the client's cache and in neither CM list.
    pub only_client: Vec<(u32, String)>,
    /// In our list and not a game in the client's cache: its `common/type` says why.
    pub only_ours: Vec<(u32, String, String)>,
    /// Apps the client cached with no type or that are no game, by `common/type`.
    pub client_kinds: BTreeMap<String, usize>,
}

/// Compares the lists (see the module docs).
pub fn compare(
    ours: &[OwnedApp],
    wide: Option<&[OwnedApp]>,
    client: Option<&BTreeMap<u32, ClientApp>>,
) -> Comparison {
    let owned: BTreeMap<u32, &str> = ours.iter().map(|a| (a.appid, a.name.as_str())).collect();
    let widened: BTreeMap<u32, &str> = wide
        .unwrap_or_default()
        .iter()
        .map(|a| (a.appid, a.name.as_str()))
        .collect();
    let mut c = Comparison {
        ours: owned.len(),
        wide: wide.map(|_| widened.len()),
        client: client.map(|apps| apps.values().filter(|a| a.is_game()).count()),
        only_wide: widened
            .iter()
            .filter(|(id, _)| !owned.contains_key(id))
            .map(|(id, name)| (*id, (*name).to_owned()))
            .collect(),
        ..Comparison::default()
    };
    if let Some(apps) = client {
        c.only_client = apps
            .values()
            .filter(|a| a.is_game())
            .filter(|a| !owned.contains_key(&a.appid) && !widened.contains_key(&a.appid))
            .map(|a| (a.appid, a.name.clone()))
            .collect();
        c.only_ours = owned
            .iter()
            .filter(|(id, _)| !apps.get(id).is_some_and(ClientApp::is_game))
            .map(|(id, name)| {
                let kind = apps.get(id).map(|a| a.kind.clone()).unwrap_or_default();
                (*id, (*name).to_owned(), kind)
            })
            .collect();
        for a in apps.values().filter(|a| !a.is_game()) {
            *c.client_kinds.entry(a.kind.clone()).or_default() += 1;
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdf::{APPINFO_V41, Obj, build_appinfo};

    fn owned(ids: &[u32]) -> Vec<OwnedApp> {
        ids.iter()
            .map(|&appid| OwnedApp {
                appid,
                name: format!("Owned {appid}"),
                playtime_minutes: 0,
                last_played: None,
            })
            .collect()
    }

    fn client(apps: &[(u32, &str)]) -> BTreeMap<u32, ClientApp> {
        apps.iter()
            .map(|&(appid, kind)| {
                (
                    appid,
                    ClientApp {
                        appid,
                        name: format!("Cached {appid}"),
                        kind: kind.to_owned(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn steam_compare_names_each_difference_by_title() {
        let c = compare(
            &owned(&[1, 2, 3]),
            Some(&owned(&[1, 2, 3, 4])),
            Some(&client(&[
                (1, "game"),
                (2, "dlc"),
                (4, "game"),
                (5, "game"),
                (6, "tool"),
                (7, ""),
            ])),
        );
        assert_eq!(c.ours, 3);
        assert_eq!(c.wide, Some(4));
        assert_eq!(c.client, Some(3), "games only");
        assert_eq!(c.only_wide, vec![(4, "Owned 4".to_owned())]);
        assert_eq!(c.only_client, vec![(5, "Cached 5".to_owned())]);
        assert_eq!(
            c.only_ours,
            vec![
                (2, "Owned 2".to_owned(), "dlc".to_owned()),
                (3, "Owned 3".to_owned(), String::new()),
            ]
        );
        assert_eq!(c.client_kinds.get("dlc"), Some(&1));
        assert_eq!(c.client_kinds.get("tool"), Some(&1));
        assert_eq!(c.client_kinds.get(""), Some(&1));
    }

    #[test]
    fn steam_compare_says_what_it_could_not_ask() {
        let c = compare(&owned(&[1]), None, None);
        assert_eq!((c.wide, c.client), (None, None));
        assert!(c.only_wide.is_empty() && c.only_client.is_empty() && c.only_ours.is_empty());
    }

    fn entry(appid: u32, name: &str, kind: &str) -> Obj {
        Obj::new().with(
            "appinfo",
            Obj::new()
                .with("appid", appid.to_string())
                .with("common", Obj::new().with("name", name).with("type", kind)),
        )
    }

    #[test]
    fn steam_compare_reads_the_clients_cache_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("appcache");
        for dir in ["librarycache/10", "librarycache/20", "librarycache/30"] {
            std::fs::create_dir_all(cache.join(dir)).unwrap();
        }
        std::fs::write(cache.join("librarycache/assetcache.vdf"), "x").unwrap();
        std::fs::write(cache.join("librarycache/40"), "a file, no app").unwrap();
        std::fs::write(
            cache.join("appinfo.vdf"),
            build_appinfo(
                APPINFO_V41,
                &[
                    (10, 1, entry(10, "Ten", "Game")),
                    (20, 1, entry(20, "Twenty DLC", "DLC")),
                    (99, 1, entry(99, "Not cached", "Game")),
                ],
            ),
        )
        .unwrap();
        let apps = read_client_apps(tmp.path()).unwrap();
        assert_eq!(apps.keys().copied().collect::<Vec<_>>(), vec![10, 20, 30]);
        assert!(apps[&10].is_game());
        assert_eq!(apps[&10].name, "Ten");
        assert_eq!(apps[&20].kind, "dlc");
        assert_eq!(
            (apps[&30].name.as_str(), apps[&30].kind.as_str()),
            ("App 30", "")
        );
    }

    #[test]
    fn steam_compare_a_client_with_no_cache_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            read_client_apps(tmp.path()).unwrap_err().kind,
            wtm_model::ErrorKind::NotFound
        );
    }

    #[test]
    fn steam_compare_a_damaged_appinfo_leaves_the_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("appcache");
        std::fs::create_dir_all(cache.join("librarycache/10")).unwrap();
        std::fs::write(cache.join("appinfo.vdf"), b"not a vdf").unwrap();
        let apps = read_client_apps(tmp.path()).unwrap();
        assert_eq!(apps[&10].kind, "");
    }
}
