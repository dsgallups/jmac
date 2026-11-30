//! WP-3.1 (library enrichment) over the network, no login: `cargo nextest run -p wtm-it
//! --features network -E 'test(steam_library_)'`. Public store data only: no account, no token,
//! no Keychain, nothing sent but app ids, a language and a country.
//!
//! - `steam_library_get_items_reads_the_real_store`: `IStoreBrowseService/GetItems` for the M3
//!   slice titles through the product transport; the parser's assumptions about Valve's answer
//!   (platforms, `asset_url_format`, the library asset keys) hold for real items.
//! - `steam_library_art_lands_in_the_app_layout`: one capsule fetched through the product art
//!   fetcher into a scratch data root under `$DEV/it/` (downloads only ever land under `$DEV`),
//!   stored by hash and linked into `cache/art/steam-<id>/capsule.<ext>`.
#![cfg(feature = "network")]
#![forbid(unsafe_code)]

use wtm_model::{GameId, Platform};
use wtm_steam::art::{ArtCache, HttpArtFetcher, image_ext};
use wtm_steam::auth::ReqwestApi;
use wtm_steam::library::store::{
    ArtKind, Classification, SourcePreference, classify_app, get_items,
};

/// Fallout Shelter (Windows), Spooky's Jump Scare Mansion, Red Eclipse 2 (research 03).
const SLICE: [u32; 3] = [588_430, 356_670, 967_460];

#[tokio::test]
async fn steam_library_get_items_reads_the_real_store() {
    let api = ReqwestApi::steam().expect("transport");
    let items = get_items(&api, &SLICE, "english", "US")
        .await
        .expect("GetItems");
    assert_eq!(items.len(), 3, "{items:?}");
    for i in &items {
        assert!(SLICE.contains(&i.appid));
        assert!(i.platforms.contains(&Platform::Windows), "{i:?}");
        assert!(i.name.is_some(), "{i:?}");
        for (kind, url) in &i.art {
            assert!(url.starts_with("https://"), "{kind:?} {url}");
        }
        assert!(
            i.art.contains_key(&ArtKind::Header) || i.art.contains_key(&ArtKind::Capsule),
            "{i:?}"
        );
        println!(
            "appid={} platforms={:?} deck={:?} class={} art={:?}",
            i.appid,
            i.platforms,
            i.deck,
            classify_app(&i.platforms, SourcePreference::default()).key(),
            i.art.keys().collect::<Vec<_>>()
        );
    }
    let fs = items.iter().find(|i| i.appid == 588_430).expect("588430");
    assert_eq!(
        classify_app(&fs.platforms, SourcePreference::default()),
        Classification::Windows,
        "Fallout Shelter has no Mac build"
    );
}

#[tokio::test]
async fn steam_library_art_lands_in_the_app_layout() {
    let dev = wintomac_core::wiring::dev_dir_from_env().expect("HOME");
    let root = dev
        .join("it")
        .join(format!("wp31-art-{}", std::process::id()));
    let api = ReqwestApi::steam().expect("transport");
    let mut items = get_items(&api, &[588_430], "english", "US")
        .await
        .expect("GetItems");
    let mut item = items.pop().expect("an item");
    // The header (a hashed asset path) and the logo (the unhashed path the store redirects).
    item.art
        .retain(|k, _| matches!(k, ArtKind::Header | ArtKind::Logo));
    assert_eq!(item.art.len(), 2, "{item:?}");
    let cache = ArtCache::of_data(&root);
    let fetcher = HttpArtFetcher::new().expect("fetcher");
    let r = cache.refresh(&item, &fetcher).await;
    assert_eq!(r.fetched, 2, "{r:?}");
    assert!(
        cache
            .file(&GameId::steam(588_430), ArtKind::Logo)
            .is_some_and(|p| p.extension().is_some_and(|e| e == "png"))
    );
    let file = cache
        .file(&GameId::steam(588_430), ArtKind::Header)
        .expect("in the layout");
    let bytes = std::fs::read(&file).expect("read");
    assert!(image_ext(&bytes).is_some());
    assert!(file.starts_with(root.join("cache/art/steam-588430")));
    // A second refresh fetches nothing.
    assert_eq!(cache.refresh(&item, &fetcher).await.unchanged, 2);
    std::fs::remove_dir_all(&root).expect("clean up");
}
