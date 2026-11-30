//! The WP-4.6 fixture data root (`tests/fixtures/m4-library-root`, MILESTONES WP-4.6's accept
//! lines) read through the product's own readers: every file parses, no token is there, and the
//! classes are the ones its README promises (2 Linux-only: one plain, one whose Mac build is
//! 32-bit only), with the install record whose launcher PICS vetoes.

use std::path::{Path, PathBuf};
use wtm_model::{Platform, SteamId};
use wtm_steam::auth::account::AccountRecord;
use wtm_steam::library::LibraryCache;
use wtm_steam::library::store::{
    Classification, SourcePreference, StoreCache, classify_title, title_platforms,
};
use wtm_steam::pics::PicsSummary;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/m4-library-root")
}

#[test]
fn steam_fixture_root_reads_and_classes_as_its_readme_says() {
    let data = root();
    let rec = AccountRecord::read(&data.join("steam/account.json"))
        .unwrap()
        .expect("an account record");
    assert_eq!(rec.steam_id, SteamId::new("76561197960287939").unwrap());
    let apps = LibraryCache::read_apps(
        &data
            .join("steam/accounts")
            .join(wtm_steam::acct8(&rec.steam_id))
            .join("library.json"),
    )
    .unwrap();
    assert_eq!(apps.len(), 6);
    let store = StoreCache::read(&data);
    assert_eq!(store.items.len(), 6, "the store cache parses");
    let class = |appid: u32| {
        let pics = PicsSummary::read(&data, appid);
        let platforms = title_platforms(store.items.get(&appid), pics.as_ref(), false);
        classify_title(
            &platforms,
            pics.as_ref().and_then(PicsSummary::mac_build_runs),
            SourcePreference::default(),
        )
    };
    let linux: Vec<u32> = apps
        .iter()
        .map(|a| a.appid)
        .filter(|a| class(*a) == Classification::LinuxOnly)
        .collect();
    assert_eq!(linux, [3_000_001, 3_000_002]);
    assert_eq!(class(3_000_005), Classification::MacNative);
    let ea = PicsSummary::read(&data, 3_000_003).expect("a schema-2 PICS cache");
    assert!(ea.is_current());
    assert!(ea.launch_entries()[0].executable.starts_with("link2ea://"));
    assert_eq!(
        PicsSummary::read(&data, 3_000_002).unwrap().oslist,
        [Platform::MacOs, Platform::Linux]
    );
    // 3000006: its scan found Ubisoft Connect, and PICS's entry carries the negative marker that
    // vetoes it (`launchers.toml` `not_if_pics_args`), so the needs-launcher count tests the veto.
    let rec = wtm_steam::installs::InstallRecord::read(&data, 3_000_006)
        .unwrap()
        .expect("an install record");
    assert_eq!(
        rec.scan.and_then(|s| s.launcher).as_deref(),
        Some("ubisoft-connect")
    );
    let ubi = PicsSummary::read(&data, 3_000_006).unwrap();
    assert!(
        ubi.launch_entries()[0]
            .arguments
            .as_deref()
            .is_some_and(|a| a.contains("-upc_ucs_mode"))
    );
    // No secret: nothing but the account record, the caches and the README.
    let mut files = Vec::new();
    let mut stack = vec![data.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(
                    p.strip_prefix(&data)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    files.sort();
    assert_eq!(
        files,
        [
            "README.md",
            "steam/account.json",
            "steam/accounts/b0f33e62/library.json",
            "steam/installs/3000006.json",
            "steam/pics/3000002.json",
            "steam/pics/3000003.json",
            "steam/pics/3000006.json",
            "steam/store.json",
        ]
    );
}
