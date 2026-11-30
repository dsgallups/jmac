//! `SteamacHandOff` over a scripted [`MacApps`]: nothing here asks LaunchServices or opens an
//! app.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use wtm_model::{ErrorKind, GameId};

const STEAMAC_ID: &str = "es.fxgam.steamac";
const STEAM_ID: &str = "com.valvesoftware.steam";

fn catalog() -> Option<HandoffCatalog> {
    Some(HandoffCatalog {
        native_steam_bundle_id: STEAM_ID.into(),
        steamac_bundle_id: Some(STEAMAC_ID.into()),
    })
}

/// A scratch directory of bundles (not a temp dir: the crate has no `tempfile`).
fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/wtm-linux-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn bundle(dir: &Path, rel: &str) -> PathBuf {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.join("Contents")).unwrap();
    p
}

#[derive(Default)]
struct Scripted {
    registered: HashMap<String, Vec<PathBuf>>,
    infos: HashMap<PathBuf, BundleInfo>,
    opened: Mutex<Vec<String>>,
    asked: AtomicUsize,
    fail_open: bool,
}

impl MacApps for Scripted {
    fn registered(&self, bundle_id: &str) -> Vec<PathBuf> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.registered.get(bundle_id).cloned().unwrap_or_default()
    }
    fn info(&self, bundle: &Path) -> Option<BundleInfo> {
        self.infos.get(bundle).cloned()
    }
    fn open_bundle(&self, bundle_id: &str) -> Result<(), CoreError> {
        if self.fail_open {
            return Err(CoreError::unsupported("macOS could not open the app"));
        }
        self.opened.lock().unwrap().push(format!("-b {bundle_id}"));
        Ok(())
    }
    fn open_url(&self, url: &str) -> Result<(), CoreError> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }
}

fn info(id: &str, v: &str) -> BundleInfo {
    BundleInfo {
        bundle_id: id.into(),
        version: Some(v.into()),
    }
}

#[test]
fn detection_keeps_a_live_bundle_that_still_declares_the_id() {
    let d = scratch("detect");
    let live = bundle(&d, "Applications/FX Steam Launcher.app");
    let trashed = bundle(&d, ".Trash/FX Steam Launcher.app");
    let renamed = bundle(&d, "Other/Renamed.app");
    let gone = d.join("Gone/FX Steam Launcher.app");
    let mut s = Scripted::default();
    s.registered.insert(
        STEAMAC_ID.into(),
        vec![
            gone.clone(),
            trashed.clone(),
            renamed.clone(),
            PathBuf::from(format!("{}/", live.display())),
        ],
    );
    s.infos.insert(trashed, info(STEAMAC_ID, "1.9.12"));
    s.infos.insert(renamed, info("dev.steamac.vm", "0.1"));
    s.infos.insert(live.clone(), info(STEAMAC_ID, "1.9.13"));
    let found = find_app(&s, STEAMAC_ID).expect("the live bundle");
    assert_eq!(
        found.path, live,
        "trailing `/` dropped; trashed, stale and re-declared bundles skipped"
    );
    assert_eq!(found.version.as_deref(), Some("1.9.13"));
    assert_eq!(find_app(&s, STEAM_ID), None);
}

#[test]
fn detection_prefers_applications() {
    // The order itself, on literal paths (a bundle cannot be faked under the real
    // `/Applications`): `/Applications` first, a look-alike folder is not it, then by path.
    use std::cmp::Ordering::{Greater, Less};
    let p = Path::new;
    assert_eq!(
        preference(
            p("/Applications/Steam.app"),
            p("/Users/a/Applications/Steam.app")
        ),
        Less
    );
    assert_eq!(
        preference(
            p("/Applications Old/Steam.app"),
            p("/Applications/Steam.app")
        ),
        Greater,
        "a whole path component"
    );
    assert_eq!(
        preference(
            p("/Volumes/X/Steam.app"),
            p("/Applications/Utilities/Steam.app")
        ),
        Greater
    );
    assert_eq!(preference(p("/a/Steam.app"), p("/b/Steam.app")), Less);
    let mut v = [
        p("/Volumes/X/Steam.app"),
        p("/Applications/Steam.app"),
        p("/Users/a/Applications/Steam.app"),
    ];
    v.sort_by(|a, b| preference(a, b));
    assert_eq!(v[0], p("/Applications/Steam.app"));
    // `find_app` applies it to the bundles it keeps.
    let d = scratch("prefer");
    let a = bundle(&d, "b/FX Steam Launcher.app");
    let b = bundle(&d, "a/FX Steam Launcher.app");
    let mut s = Scripted::default();
    s.registered
        .insert(STEAMAC_ID.into(), vec![a.clone(), b.clone()]);
    s.infos.insert(a, info(STEAMAC_ID, "1"));
    s.infos.insert(b.clone(), info(STEAMAC_ID, "2"));
    assert_eq!(
        find_app(&s, STEAMAC_ID).unwrap().path,
        b,
        "by path when neither is in /Applications"
    );
    assert!(in_trash(Path::new("/Users/x/.Trash/A.app")));
    assert!(in_trash(Path::new("/Volumes/X/.Trashes/501/A.app")));
    assert!(!in_trash(Path::new("/Applications/A.app")));
}

#[test]
fn availability_follows_steamac() {
    let d = scratch("avail");
    let live = bundle(&d, "FX Steam Launcher.app");
    let mut s = Scripted::default();
    s.registered.insert(STEAMAC_ID.into(), vec![live.clone()]);
    s.infos.insert(live, info(STEAMAC_ID, "1.9.13"));
    let h = SteamacHandOff::with_apps(catalog(), Arc::new(s));
    assert_eq!(
        h.availability(),
        LinuxRunnerStatus::HandOff {
            handler: STEAMAC.into()
        }
    );
    let none = SteamacHandOff::with_apps(catalog(), Arc::new(Scripted::default()));
    assert_eq!(
        none.availability(),
        LinuxRunnerStatus::Unavailable {
            reason: STEAMAC_MISSING.into()
        }
    );
    let unnamed = SteamacHandOff::with_apps(
        Some(HandoffCatalog {
            native_steam_bundle_id: STEAM_ID.into(),
            steamac_bundle_id: None,
        }),
        Arc::new(Scripted::default()),
    );
    assert_eq!(
        unnamed.availability(),
        LinuxRunnerStatus::Unavailable {
            reason: NOT_SUPPORTED_YET.into()
        }
    );
    let no_catalog = SteamacHandOff::with_apps(None, Arc::new(Scripted::default()));
    assert!(matches!(
        no_catalog.availability(),
        LinuxRunnerStatus::Unavailable { .. }
    ));
}

#[test]
fn detection_is_cached_until_forgotten() {
    let apps = Arc::new(Scripted::default());
    let h = SteamacHandOff::with_apps(catalog(), apps.clone());
    for _ in 0..5 {
        assert_eq!(h.steamac(), None);
    }
    assert_eq!(
        apps.asked.load(Ordering::SeqCst),
        1,
        "one LaunchServices query per TTL"
    );
    h.forget();
    assert_eq!(h.steamac(), None);
    assert_eq!(apps.asked.load(Ordering::SeqCst), 2);
}

#[test]
fn the_hand_off_opens_steamac_by_bundle_id_with_no_argument() {
    let d = scratch("handoff");
    let live = bundle(&d, "FX Steam Launcher.app");
    let mut s = Scripted::default();
    s.registered.insert(STEAMAC_ID.into(), vec![live.clone()]);
    s.infos.insert(live.clone(), info(STEAMAC_ID, "1.9.13"));
    let apps = Arc::new(s);
    let h = SteamacHandOff::with_apps(catalog(), apps.clone());
    assert_eq!(h.hand_off().unwrap().path, live);
    assert_eq!(*apps.opened.lock().unwrap(), ["-b es.fxgam.steamac"]);

    let missing = SteamacHandOff::with_apps(catalog(), Arc::new(Scripted::default()));
    assert_eq!(missing.hand_off().unwrap_err().kind, ErrorKind::NotFound);

    let mut failing = Scripted {
        fail_open: true,
        ..Scripted::default()
    };
    failing
        .registered
        .insert(STEAMAC_ID.into(), vec![live.clone()]);
    failing.infos.insert(live, info(STEAMAC_ID, "1.9.13"));
    let h = SteamacHandOff::with_apps(catalog(), Arc::new(failing));
    assert_eq!(h.hand_off().unwrap_err().kind, ErrorKind::Unsupported);
}

#[test]
fn only_steam_and_https_urls_are_opened() {
    let apps = Arc::new(Scripted::default());
    let h = SteamacHandOff::with_apps(catalog(), apps.clone());
    h.open_url(&steam_run_url(967_460)).unwrap();
    h.open_url(&steam_install_url(967_460)).unwrap();
    h.open_url(NATIVE_STEAM_PAGE).unwrap();
    for bad in [
        "file:///etc/passwd",
        "/Applications/Calculator.app",
        "http://x",
    ] {
        assert_eq!(h.open_url(bad).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    assert_eq!(
        *apps.opened.lock().unwrap(),
        [
            "steam://run/967460",
            "steam://install/967460",
            "https://store.steampowered.com/about/"
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn launch_refuses_because_a_hand_off_has_nothing_to_supervise() {
    let h = SteamacHandOff::with_apps(catalog(), Arc::new(Scripted::default()));
    let e = h
        .launch(&LinuxLaunch {
            game: GameId::steam(3_000_001),
            appid: Some(3_000_001),
            install: None,
        })
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert!(
        e.message.contains("jmac steam open 3000001"),
        "{}",
        e.message
    );
    assert_eq!(
        h.handoff().map(|c| c.native_steam_bundle_id.as_str()),
        Some("com.valvesoftware.steam")
    );
}

#[test]
fn plist_values_are_read_from_plutil_xml() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
	<key>CFBundleIdentifier</key>
	<string>es.fxgam.steamac</string>
	<key>CFBundleShortVersionString</key><string>1.9.13 &amp; up</string>
	<key>LSUIElement</key><true/>
</dict></plist>"#;
    assert_eq!(
        plist_string(xml, "CFBundleIdentifier").as_deref(),
        Some("es.fxgam.steamac")
    );
    assert_eq!(
        plist_string(xml, "CFBundleShortVersionString").as_deref(),
        Some("1.9.13 & up")
    );
    assert_eq!(plist_string(xml, "LSUIElement"), None, "not a string");
    assert_eq!(plist_string(xml, "CFBundleVersion"), None);
}

/// The product's `SystemApps` reads a real Info.plist through `plutil` (no LaunchServices query,
/// nothing opened).
#[test]
fn system_apps_reads_a_bundle_info_plist() {
    let d = scratch("plutil");
    let b = bundle(&d, "Probe.app");
    std::fs::write(
        b.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.dsgallups.wintomac.test.linux</string>
<key>CFBundleShortVersionString</key><string>2.0</string>
</dict></plist>"#,
    )
    .unwrap();
    assert_eq!(
        SystemApps.info(&b),
        Some(BundleInfo {
            bundle_id: "io.github.dsgallups.wintomac.test.linux".into(),
            version: Some("2.0".into()),
        })
    );
    assert_eq!(SystemApps.info(&d.join("Nope.app")), None);
}

/// A core without the product's hand-off sees no handler and opens nothing (M4 WP-4.6 review).
#[test]
fn no_mac_apps_finds_nothing_and_opens_nothing() {
    let h = SteamacHandOff::with_apps(catalog(), Arc::new(NoMacApps));
    assert_eq!(h.steamac(), None);
    assert_eq!(h.native_steam(), None);
    assert_eq!(h.hand_off().unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(
        h.open_url(STEAMAC_PAGE).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert!(matches!(
        h.availability(),
        LinuxRunnerStatus::Unavailable { .. }
    ));
}
