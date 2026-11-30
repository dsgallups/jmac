//! Library enrichment (ARCHITECTURE §12.2 steps 4–5): `IStoreBrowseService/GetItems` in batches
//! of 50 for platforms, the Steam Deck category and the art, then the classification of each
//! owned app by [`SourcePreference`] (Mac > Windows > Linux, per-game override).
//!
//! `GetItems` is public store data (no key, no token, no account): the request names only app
//! ids, a language and a country. The answer's shape is Valve's `CStoreItem` as JSON; anything
//! this does not read is ignored, and an item Steam does not know (`success != 1`) is left out.

use crate::auth::web::{Answer, WebApi, WebRequest, classify};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use wtm_model::{CoreError, Platform};

/// Items per `GetItems` call (§12.2 step 4).
pub const BATCH: usize = 50;

/// The store CDN that `asset_url_format` is relative to.
pub const ASSET_BASE: &str = "https://shared.cloudflare.steamstatic.com/store_item_assets/";

/// The kinds of art the library shows (the app's `wtm://art/<game>/<kind>`, CCR-3.5-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtKind {
    /// `library_capsule` (600×900): the library grid's tile.
    Capsule,
    /// `header` (460×215).
    Header,
    /// `library_hero` (3840×1240).
    Hero,
    /// `library_logo`.
    Logo,
    /// The community icon (square).
    Icon,
}

impl ArtKind {
    pub const ALL: [ArtKind; 5] = [
        ArtKind::Capsule,
        ArtKind::Header,
        ArtKind::Hero,
        ArtKind::Logo,
        ArtKind::Icon,
    ];

    /// The file stem in the cache layout (`capsule.jpg`).
    pub fn as_str(self) -> &'static str {
        match self {
            ArtKind::Capsule => "capsule",
            ArtKind::Header => "header",
            ArtKind::Hero => "hero",
            ArtKind::Logo => "logo",
            ArtKind::Icon => "icon",
        }
    }
}

/// One store item, as far as the library uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreItem {
    pub appid: u32,
    pub name: Option<String>,
    /// The platforms the store lists (sorted).
    pub platforms: Vec<Platform>,
    /// `steam_deck_compat_category` (0 unknown, 1 unsupported, 2 playable, 3 verified).
    pub deck: Option<u32>,
    /// Art URLs by kind.
    pub art: BTreeMap<ArtKind, String>,
}

fn u32_of(v: &serde_json::Value) -> Option<u32> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .and_then(|n| u32::try_from(n).ok())
}

/// The `GetItems` request for `appids` (at most [`BATCH`]).
pub fn get_items_request(appids: &[u32], language: &str, country: &str) -> WebRequest {
    let ids: Vec<serde_json::Value> = appids
        .iter()
        .map(|a| serde_json::json!({ "appid": a }))
        .collect();
    let input = serde_json::json!({
        "ids": ids,
        "context": { "language": language, "country_code": country, "steam_realm": 1 },
        "data_request": { "include_assets": true, "include_platforms": true },
    });
    WebRequest::get("IStoreBrowseService/GetItems/v1/").field("input_json", input.to_string())
}

/// Reads one `store_items[]` entry.
pub fn parse_store_item(v: &serde_json::Value) -> Option<StoreItem> {
    let o = v.as_object()?;
    if o.get("success").and_then(u32_of).is_some_and(|s| s != 1) {
        return None;
    }
    let appid = o
        .get("appid")
        .or_else(|| o.get("id"))
        .and_then(u32_of)
        .filter(|&a| a > 0)?;
    let mut platforms = Vec::new();
    let mut deck = None;
    if let Some(p) = o.get("platforms").and_then(|p| p.as_object()) {
        let on = |k: &str| p.get(k).and_then(serde_json::Value::as_bool) == Some(true);
        if on("windows") {
            platforms.push(Platform::Windows);
        }
        if on("mac") {
            platforms.push(Platform::MacOs);
        }
        if on("steamos_linux") || on("linux") {
            platforms.push(Platform::Linux);
        }
        deck = p.get("steam_deck_compat_category").and_then(u32_of);
    }
    platforms.sort();
    platforms.dedup();
    let mut art = BTreeMap::new();
    if let Some(a) = o.get("assets").and_then(|a| a.as_object()) {
        let format = a
            .get("asset_url_format")
            .and_then(|f| f.as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("steam/apps/{appid}/${{FILENAME}}"));
        for (kind, key) in [
            (ArtKind::Capsule, "library_capsule"),
            (ArtKind::Header, "header"),
            (ArtKind::Hero, "library_hero"),
            (ArtKind::Logo, "library_logo"),
        ] {
            if let Some(file) = a
                .get(key)
                .and_then(|f| f.as_str())
                .filter(|f| safe_asset(f))
            {
                art.insert(kind, asset_url(&format, file));
            }
        }
        // GetItems names no library logo [M 2026-11-03: 588430's assets]; the library's
        // `logo.png` lives at the app's unhashed asset path.
        art.entry(ArtKind::Logo)
            .or_insert_with(|| format!("{ASSET_BASE}steam/apps/{appid}/logo.png"));
        if let Some(h) = a.get("community_icon").and_then(|f| f.as_str())
            && !h.is_empty()
            && h.bytes().all(|b| b.is_ascii_hexdigit())
        {
            art.insert(
                ArtKind::Icon,
                format!(
                    "https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{appid}/{h}.jpg"
                ),
            );
        }
    }
    Some(StoreItem {
        appid,
        name: o
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned),
        platforms,
        deck,
        art,
    })
}

/// An asset file name the store gave: a relative name, no `..`, no scheme.
fn safe_asset(f: &str) -> bool {
    !f.is_empty()
        && !f.contains("..")
        && !f.contains("://")
        && !f.starts_with('/')
        && f.bytes().all(|b| b.is_ascii_graphic())
}

fn asset_url(format: &str, file: &str) -> String {
    let path = format.replace("${FILENAME}", file);
    if path.starts_with("https://") {
        path
    } else {
        format!("{ASSET_BASE}{}", path.trim_start_matches('/'))
    }
}

/// Reads a `GetItems` answer.
pub fn parse_get_items(
    r: &serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<StoreItem>, CoreError> {
    let Some(items) = r.get("store_items") else {
        return Ok(Vec::new());
    };
    let items = items
        .as_array()
        .ok_or_else(|| CoreError::internal("GetItems: `store_items` is not a list"))?;
    Ok(items.iter().filter_map(parse_store_item).collect())
}

/// The store's facts for `appids`, [`BATCH`] at a time, through `api` (the Web API transport).
/// A batch that fails fails the whole call (the caller keeps its previous cache).
pub async fn get_items(
    api: &dyn WebApi,
    appids: &[u32],
    language: &str,
    country: &str,
) -> Result<Vec<StoreItem>, CoreError> {
    let mut out = Vec::with_capacity(appids.len());
    for batch in appids.chunks(BATCH) {
        let resp = api
            .call(get_items_request(batch, language, country))
            .await?;
        match classify(&resp, "GetItems")? {
            Answer::Ok(r) => out.extend(parse_get_items(&r)?),
            Answer::EResult(e) => {
                return Err(CoreError::network(format!(
                    "Steam's store answered GetItems with error {e}"
                )));
            }
        }
    }
    Ok(out)
}

/// `$DATA/steam/store.json`: the store facts of the owned apps (public data; usable offline,
/// refreshed with the library).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreCache {
    pub schema: u32,
    /// Unix seconds of the last refresh.
    pub fetched_at: u64,
    pub items: BTreeMap<u32, StoreItem>,
}

impl StoreCache {
    pub const SCHEMA: u32 = 1;

    pub fn path(data: &std::path::Path) -> std::path::PathBuf {
        data.join("steam").join("store.json")
    }

    /// The cache, or an empty one when there is none (or it is damaged: it is only a cache).
    pub fn read(data: &std::path::Path) -> StoreCache {
        crate::auth::account::read_json(&Self::path(data), "store cache")
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Merges `items` in (an app the store no longer answers for keeps its last facts).
    pub fn merge(&mut self, items: Vec<StoreItem>, now: u64) {
        self.schema = Self::SCHEMA;
        self.fetched_at = now;
        for i in items {
            self.items.insert(i.appid, i);
        }
    }

    pub fn write(&self, data: &std::path::Path) -> Result<(), CoreError> {
        let b = serde_json::to_vec(self).map_err(|e| CoreError::internal(e.to_string()))?;
        crate::auth::account::write_atomic(&Self::path(data), &b)
    }
}

/// Which build of a game to use (§12.2 step 5): the native Mac build first, then Windows (the
/// Wine path), then Linux (§13, M8). A per-game override may pick another listed platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourcePreference {
    /// The user's per-game choice, if any.
    pub prefer: Option<Platform>,
}

/// What wintomac does with an owned app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Classification {
    /// "Play in Steam" (`open steam://run/<id>`, `LaunchModel::NativeMac`), or "Install Steam for
    /// Mac" without native Steam.
    MacNative,
    /// The Wine path.
    Windows,
    /// §13 (M8).
    LinuxOnly,
    /// No platform known yet (before enrichment, or the store does not list the app).
    Unknown,
}

impl Classification {
    pub fn key(self) -> &'static str {
        match self {
            Classification::MacNative => "mac-native",
            Classification::Windows => "windows",
            Classification::LinuxOnly => "linux-only",
            Classification::Unknown => "unknown",
        }
    }
}

/// Classifies an app listed for `platforms`.
pub fn classify_app(platforms: &[Platform], pref: SourcePreference) -> Classification {
    let has = |p: Platform| platforms.contains(&p);
    let of = |p: Platform| match p {
        Platform::MacOs => Classification::MacNative,
        Platform::Windows => Classification::Windows,
        Platform::Linux => Classification::LinuxOnly,
    };
    if let Some(p) = pref.prefer.filter(|p| has(*p)) {
        return of(p);
    }
    [Platform::MacOs, Platform::Windows, Platform::Linux]
        .into_iter()
        .find(|p| has(*p))
        .map_or(Classification::Unknown, of)
}

/// The platforms the library lists for an app (M4 WP-4.6 task 3): the store's
/// (`IStoreBrowseService`), else PICS's `common/oslist`, else the union of its depots' `oslist`s,
/// else Windows when our own install has it (we only install Windows depots).
pub fn title_platforms(
    store: Option<&StoreItem>,
    pics: Option<&crate::pics::PicsSummary>,
    installed: bool,
) -> Vec<Platform> {
    if let Some(p) = store.map(|i| &i.platforms).filter(|p| !p.is_empty()) {
        return p.clone();
    }
    if let Some(p) = pics.map(|p| &p.oslist).filter(|p| !p.is_empty()) {
        return p.clone();
    }
    let mut from_depots: Vec<Platform> = pics
        .filter(|p| p.is_current())
        .map(|p| p.depots.iter().flat_map(|d| d.oslist.clone()).collect())
        .unwrap_or_default();
    from_depots.sort();
    from_depots.dedup();
    if !from_depots.is_empty() {
        return from_depots;
    }
    if installed {
        vec![Platform::Windows]
    } else {
        Vec::new()
    }
}

/// [`classify_app`] with what PICS's depots say about the Mac build (M4 WP-4.6 task 3):
/// `mac_runs = Some(false)` (every macOS depot is 32-bit, `pics::mac_build_runs`) takes macOS
/// out of the choice, the user's preference included, so such a title falls back to Windows (the
/// Wine path), then Linux.
pub fn classify_title(
    platforms: &[Platform],
    mac_runs: Option<bool>,
    pref: SourcePreference,
) -> Classification {
    if mac_runs == Some(false) {
        let rest: Vec<Platform> = platforms
            .iter()
            .copied()
            .filter(|p| *p != Platform::MacOs)
            .collect();
        let pref = SourcePreference {
            prefer: pref.prefer.filter(|p| *p != Platform::MacOs),
        };
        return classify_app(&rest, pref);
    }
    classify_app(platforms, pref)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::web::WebResponse;
    use async_trait::async_trait;
    use std::sync::Mutex;

    fn answer() -> serde_json::Value {
        serde_json::json!({ "response": { "store_items": [
            { "item_type": 0, "id": 588430, "success": 1, "visible": true, "name": "Fallout Shelter",
              "appid": 588430, "type": 0,
              "assets": { "asset_url_format": "steam/apps/588430/${FILENAME}?t=1700000000",
                          "main_capsule": "capsule_616x353.jpg", "header": "header.jpg",
                          "library_capsule": "library_600x900.jpg", "library_hero": "library_hero.jpg",
                          "library_logo": "logo.png", "community_icon": "4a6f25cfa2426445d0d9d6e233408de4d371ce8b" },
              "platforms": { "windows": true, "mac": false, "steamos_linux": false,
                             "steam_deck_compat_category": 3, "vr_support": {} } },
            { "id": 967460, "success": 1, "appid": 967460, "name": "Red Eclipse 2",
              "assets": { "header": "header.jpg", "library_capsule": "../../etc/passwd" },
              "platforms": { "windows": true, "mac": true, "steamos_linux": true } },
            { "id": 1, "success": 42 },
            { "success": 1 }
        ] } })
    }

    #[test]
    fn library_get_items_parses_platforms_deck_and_art() {
        let r = answer();
        let items = parse_get_items(r["response"].as_object().unwrap()).unwrap();
        assert_eq!(items.len(), 2, "unknown items are left out");
        let fs = &items[0];
        assert_eq!(fs.appid, 588_430);
        assert_eq!(fs.name.as_deref(), Some("Fallout Shelter"));
        assert_eq!(fs.platforms, [Platform::Windows]);
        assert_eq!(fs.deck, Some(3));
        assert_eq!(
            fs.art[&ArtKind::Capsule],
            "https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/588430/library_600x900.jpg?t=1700000000"
        );
        assert!(fs.art[&ArtKind::Logo].contains("/logo.png"));
        assert!(
            fs.art[&ArtKind::Icon]
                .ends_with("/588430/4a6f25cfa2426445d0d9d6e233408de4d371ce8b.jpg")
        );
        let re = &items[1];
        assert_eq!(
            re.platforms,
            [Platform::MacOs, Platform::Windows, Platform::Linux]
        );
        // No format: the default layout; an unsafe asset name is dropped.
        assert_eq!(
            re.art[&ArtKind::Header],
            "https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/967460/header.jpg"
        );
        assert!(!re.art.contains_key(&ArtKind::Capsule));
        assert!(parse_get_items(&serde_json::Map::new()).unwrap().is_empty());
    }

    struct Scripted(Mutex<Vec<WebRequest>>);

    #[async_trait]
    impl WebApi for Scripted {
        async fn call(&self, r: WebRequest) -> Result<WebResponse, CoreError> {
            let input: serde_json::Value =
                serde_json::from_str(r.get_field("input_json").unwrap()).unwrap();
            let n = input["ids"].as_array().unwrap().len();
            self.0.lock().unwrap().push(r);
            let items: Vec<serde_json::Value> = (0..n)
                .map(|i| {
                    let a = input["ids"][i]["appid"].as_u64().unwrap();
                    serde_json::json!({ "appid": a, "success": 1, "platforms": { "windows": true } })
                })
                .collect();
            Ok(WebResponse::json(
                serde_json::json!({ "response": { "store_items": items } }),
            ))
        }
    }

    #[tokio::test]
    async fn library_get_items_batches_by_fifty_without_any_secret() {
        let api = Scripted(Mutex::new(Vec::new()));
        let ids: Vec<u32> = (1..=120).collect();
        let items = get_items(&api, &ids, "english", "US").await.unwrap();
        assert_eq!(items.len(), 120);
        let calls = api.0.lock().unwrap();
        assert_eq!(calls.len(), 3);
        for c in calls.iter() {
            assert_eq!(c.path, "IStoreBrowseService/GetItems/v1/");
            assert_eq!(c.fields.len(), 1, "only input_json: no key, no token");
            let i: serde_json::Value =
                serde_json::from_str(c.get_field("input_json").unwrap()).unwrap();
            assert_eq!(i["context"]["language"], "english");
            assert_eq!(i["data_request"]["include_assets"], true);
        }
    }

    #[test]
    fn library_store_cache_merges_and_survives_damage() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(StoreCache::read(tmp.path()), StoreCache::default());
        let r = answer();
        let items = parse_get_items(r["response"].as_object().unwrap()).unwrap();
        let mut c = StoreCache::default();
        c.merge(items.clone(), 5);
        c.write(tmp.path()).unwrap();
        let back = StoreCache::read(tmp.path());
        assert_eq!(back.items.len(), 2);
        assert_eq!(back.fetched_at, 5);
        let mut again = back.clone();
        again.merge(vec![items[0].clone()], 6);
        assert_eq!(again.items.len(), 2, "an app not answered keeps its facts");
        std::fs::write(StoreCache::path(tmp.path()), "{").unwrap();
        assert_eq!(StoreCache::read(tmp.path()), StoreCache::default());
    }

    #[test]
    fn library_classification_prefers_mac_then_windows_then_linux() {
        let none = SourcePreference::default();
        use Platform::*;
        assert_eq!(
            classify_app(&[Windows, MacOs, Linux], none),
            Classification::MacNative
        );
        assert_eq!(
            classify_app(&[Windows, Linux], none),
            Classification::Windows
        );
        assert_eq!(classify_app(&[Linux], none), Classification::LinuxOnly);
        assert_eq!(classify_app(&[], none), Classification::Unknown);
        // A per-game override picks another listed platform, never an unlisted one.
        let win = SourcePreference {
            prefer: Some(Windows),
        };
        assert_eq!(
            classify_app(&[Windows, MacOs], win),
            Classification::Windows
        );
        assert_eq!(classify_app(&[MacOs], win), Classification::MacNative);
        assert_eq!(Classification::LinuxOnly.key(), "linux-only");
    }

    fn depot(depot: u32, os: &[Platform], osarch: Option<u32>) -> crate::pics::DepotPlatform {
        crate::pics::DepotPlatform {
            depot,
            oslist: os.to_vec(),
            osarch,
        }
    }

    #[test]
    fn library_classification_falls_back_to_windows_when_the_mac_build_is_32_bit() {
        use crate::pics::mac_build_runs;
        use Platform::*;
        let none = SourcePreference::default();
        let mac32 = [depot(1, &[MacOs], Some(32)), depot(2, &[Windows], Some(64))];
        let mac64 = [depot(1, &[MacOs], None), depot(2, &[Windows], None)];
        assert_eq!(mac_build_runs(&mac32), Some(false));
        assert_eq!(mac_build_runs(&mac64), Some(true));
        assert_eq!(mac_build_runs(&[depot(2, &[Windows], None)]), None);
        assert_eq!(
            mac_build_runs(&[depot(1, &[MacOs], Some(32)), depot(3, &[MacOs], Some(64))]),
            Some(true),
            "one 64-bit Mac depot is enough"
        );
        let all = [MacOs, Windows, Linux];
        assert_eq!(
            classify_title(&all, Some(false), none),
            Classification::Windows
        );
        assert_eq!(
            classify_title(&all, Some(true), none),
            Classification::MacNative
        );
        assert_eq!(classify_title(&all, None, none), Classification::MacNative);
        assert_eq!(
            classify_title(&[MacOs, Linux], Some(false), none),
            Classification::LinuxOnly
        );
        assert_eq!(
            classify_title(&[MacOs], Some(false), none),
            Classification::Unknown
        );
        // The user's Mac preference cannot pick a build that does not run.
        let mac = SourcePreference {
            prefer: Some(MacOs),
        };
        assert_eq!(
            classify_title(&all, Some(false), mac),
            Classification::Windows
        );
        let win = SourcePreference {
            prefer: Some(Windows),
        };
        assert_eq!(
            classify_title(&all, Some(true), win),
            Classification::Windows
        );
    }

    #[test]
    fn library_platforms_come_from_the_store_then_pics_then_the_depots() {
        use Platform::*;
        let item = StoreItem {
            appid: 1,
            name: None,
            platforms: vec![Windows, Linux],
            deck: None,
            art: BTreeMap::new(),
        };
        let mut pics = crate::pics::PicsSummary::of(&crate::pics::tests::info_588430(), 1);
        assert_eq!(
            title_platforms(Some(&item), Some(&pics), false),
            [Windows, Linux]
        );
        assert_eq!(
            title_platforms(None, Some(&pics), false),
            [Windows],
            "common/oslist"
        );
        pics.oslist.clear();
        assert_eq!(
            title_platforms(None, Some(&pics), false),
            [MacOs, Windows],
            "the depots' oslists"
        );
        pics.schema = 1;
        assert_eq!(
            title_platforms(None, Some(&pics), false),
            Vec::<Platform>::new()
        );
        assert_eq!(title_platforms(None, None, true), [Windows]);
        assert_eq!(title_platforms(None, None, false), Vec::<Platform>::new());
    }
}
