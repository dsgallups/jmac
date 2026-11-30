//! The hand-off seams over a scripted Mac (`TEST_APPS`): nothing asks LaunchServices or opens an
//! app or a URL.

use super::*;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use wtm_linux::{BundleInfo, MacApps};
use wtm_model::{ErrorKind, Platform};
use wtm_steam::library::store::{StoreCache, StoreItem};

const MAC: u32 = 967_460;
const LINUX: u32 = 3_000_001;
const WINDOWS: u32 = 588_430;
const UNKNOWN: u32 = 4_000_004;

#[derive(Default)]
struct Mac {
    apps: Vec<(String, PathBuf)>,
    opened: Mutex<Vec<String>>,
}

impl MacApps for Mac {
    fn registered(&self, id: &str) -> Vec<PathBuf> {
        self.apps
            .iter()
            .filter(|(i, _)| i == id)
            .map(|(_, p)| p.clone())
            .collect()
    }
    fn info(&self, bundle: &Path) -> Option<BundleInfo> {
        self.apps
            .iter()
            .find(|(_, p)| p == bundle)
            .map(|(i, _)| BundleInfo {
                bundle_id: i.clone(),
                version: None,
            })
    }
    fn open_bundle(&self, id: &str) -> Result<(), CoreError> {
        self.opened.lock().unwrap().push(format!("-b {id}"));
        Ok(())
    }
    fn open_url(&self, url: &str) -> Result<(), CoreError> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }
}

struct World {
    _tmp: tempfile::TempDir,
    s: Services,
    mac: Arc<Mac>,
}

fn item(appid: u32, platforms: &[Platform]) -> StoreItem {
    StoreItem {
        appid,
        name: None,
        platforms: platforms.to_vec(),
        deck: None,
        art: std::collections::BTreeMap::new(),
    }
}

/// A data root whose store cache classes four titles, on a Mac with the given handler apps.
fn world(steamac: bool, native: bool) -> World {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let mut cache = StoreCache::default();
    cache.merge(
        vec![
            item(MAC, &[Platform::MacOs, Platform::Windows, Platform::Linux]),
            item(LINUX, &[Platform::Linux]),
            item(WINDOWS, &[Platform::Windows]),
        ],
        1,
    );
    cache.write(&data).unwrap();
    let mut apps = Vec::new();
    for (on, id, name) in [
        (steamac, "es.fxgam.steamac", "FX Steam Launcher.app"),
        (native, "com.valvesoftware.steam", "Steam.app"),
    ] {
        if on {
            let p = tmp.path().join("Applications").join(name);
            std::fs::create_dir_all(&p).unwrap();
            apps.push((id.to_owned(), p));
        }
    }
    let mac = Arc::new(Mac {
        apps,
        ..Mac::default()
    });
    TEST_APPS.lock().unwrap().insert(
        data.clone(),
        SteamacHandOff::with_apps(catalog_handoff(), mac.clone()),
    );
    let bus = crate::events::EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(data),
        seams: Seams::new(),
    };
    World { _tmp: tmp, s, mac }
}

fn opened(w: &World) -> Vec<String> {
    w.mac.opened.lock().unwrap().clone()
}

/// [`open_external`] on the scripted Mac of `data`.
fn open(data: &Path, appid: u32, native_has: bool) -> Result<HandOffView, CoreError> {
    open_external(data, appid, native_has, &handoff(data))
}

#[test]
fn linux_the_tile_names_the_handler_and_whether_it_is_installed() {
    let w = world(true, false);
    let data = &w.s.root.data;
    assert_eq!(
        handler_view(data, LINUX, false, true),
        Some(HandlerView {
            kind: HandlerKind::Steamac,
            available: true
        })
    );
    assert_eq!(
        handler_view(data, MAC, true, false),
        Some(HandlerView {
            kind: HandlerKind::NativeSteam,
            available: false
        })
    );
    assert_eq!(handler_view(data, WINDOWS, false, false), None);
    assert!(opened(&w).is_empty(), "the tile opens nothing");
}

#[test]
fn linux_the_refusal_names_steam_open_for_titles_that_do_not_run_here() {
    let w = world(false, false);
    let data = &w.s.root.data;
    // The message says it plainly; the CLI's command is the detail (WP-4.5.2).
    let mac = external_hint(data, MAC).unwrap();
    assert!(
        mac.cli.contains("jmac steam open 967460") && mac.plain.contains("Mac version"),
        "{mac:?}"
    );
    let linux = external_hint(data, LINUX).unwrap();
    assert!(
        linux.cli.contains("jmac steam open 3000001") && linux.plain.contains("steamac"),
        "{linux:?}"
    );
    assert!(
        !mac.plain.contains('`') && !linux.plain.contains('`'),
        "{mac:?} {linux:?}"
    );
    assert_eq!(external_hint(data, WINDOWS), None);
    assert_eq!(external_hint(data, UNKNOWN), None);
}

#[test]
fn linux_a_mac_title_plays_or_installs_in_native_steam() {
    let w = world(false, true);
    let data = w.s.root.data.clone();
    let run = open(&data, MAC, true).unwrap();
    assert_eq!(
        (run.handler, run.action, run.launched),
        (HandlerKind::NativeSteam, HandOffAction::Run, true)
    );
    let install = open(&data, MAC, false).unwrap();
    assert_eq!(install.action, HandOffAction::Install);
    assert_eq!(opened(&w), ["steam://run/967460", "steam://install/967460"]);

    let missing = world(false, false);
    let v = open(&missing.s.root.data, MAC, true).unwrap();
    assert_eq!(
        (v.action, v.launched),
        (HandOffAction::InstallHandler, true)
    );
    assert_eq!(opened(&missing), [wtm_linux::NATIVE_STEAM_PAGE]);
}

#[test]
fn linux_a_linux_only_title_opens_steamac_without_arguments() {
    let w = world(true, false);
    let v = open(&w.s.root.data, LINUX, false).unwrap();
    assert_eq!(
        (v.handler, v.action, v.launched),
        (HandlerKind::Steamac, HandOffAction::Run, true)
    );
    assert_eq!(
        opened(&w),
        ["-b es.fxgam.steamac"],
        "by bundle id, no app id"
    );

    let missing = world(false, true);
    let v = open(&missing.s.root.data, LINUX, false).unwrap();
    assert_eq!(v.action, HandOffAction::InstallHandler);
    assert_eq!(opened(&missing), [wtm_linux::STEAMAC_PAGE]);
}

#[tokio::test]
async fn linux_windows_titles_and_other_games_are_not_handed_off() {
    let w = world(true, true);
    let e = game_open_external(&w.s, GameId::steam(WINDOWS))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported, "cli.md: error=unsupported");
    let e = game_open_external(&w.s, GameId::steam(UNKNOWN))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    let local = GameId::local("0123456789abcdef").unwrap();
    let e = game_open_external(&w.s, local).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput);
    let ok = game_open_external(&w.s, GameId::steam(LINUX))
        .await
        .unwrap();
    assert!(ok.launched);
    assert!(opened(&w).iter().all(|o| !o.contains("588430")));
}

/// A Mac title wintomac has the Windows build of plays it here, so nothing points at Steam for
/// Mac: an installed copy (its acf) or only an install record (an install that stopped before its
/// acf, or a library folder whose disk is not connected); and the user's per-game source (WP-4.3's
/// stored layer) wins either way.
#[test]
fn linux_a_mac_title_wintomac_has_plays_its_windows_build_here() {
    let w = world(false, false);
    let data = &w.s.root.data;
    assert!(
        external_hint(data, MAC).is_some(),
        "not ours: it plays in Steam for Mac"
    );
    let overrides = wtm_store::Paths::custom(data).game_overrides(&GameId::steam(MAC));
    std::fs::create_dir_all(overrides.parent().unwrap()).unwrap();
    std::fs::write(&overrides, "schema = 1\nsource = \"windows\"\n").unwrap();
    assert_eq!(external_hint(data, MAC), None, "the user chose Windows");
    std::fs::remove_file(&overrides).unwrap();
    let steamapps = wtm_model::default_steamapps(data);
    std::fs::create_dir_all(steamapps.join("common/RedEclipse2")).unwrap();
    let acf = steamapps.join(format!("appmanifest_{MAC}.acf"));
    std::fs::write(
        &acf,
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{MAC}\"\n\t\"name\"\t\t\"Red Eclipse 2\"\n\t\"installdir\"\t\t\"RedEclipse2\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"buildid\"\t\t\"1\"\n}}\n"
        ),
    )
    .unwrap();
    assert_eq!(
        external_hint(data, MAC),
        None,
        "installed by us: the Windows build plays here"
    );
    std::fs::remove_file(&acf).unwrap();
    wtm_steam::installs::InstallRecord::new(
        MAC,
        wtm_model::DownloaderKind::Steamroom,
        "english",
        None,
        "RedEclipse2",
        1,
    )
    .write(data)
    .unwrap();
    assert_eq!(
        external_hint(data, MAC),
        None,
        "an install record: the Windows build is ours"
    );
    std::fs::write(&overrides, "schema = 1\nsource = \"macos\"\n").unwrap();
    assert!(
        external_hint(data, MAC).is_some(),
        "the user chose the Mac build"
    );
}
