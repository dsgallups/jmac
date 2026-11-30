//! WP-1.8a (Steam web side) over the network, no login (`cargo nextest run -p wtm-it --features
//! network -E 'test(steam_web_)'`). Neither case uses an account, a token or the Keychain:
//!
//! - `steam_web_qr_probe_reaches_steam`: one `BeginAuthSessionViaQR` through the product core,
//!   never polled or approved (it expires on its own) [M S03 Q3];
//! - `steam_web_depotdownloader_lists_a_public_depot_anonymously`: the real DepotDownloader
//!   3.4.0 through our wrapper, Valve's anonymous logon, a manifest-only pass of the Steamworks
//!   SDK redistributable (app 1007, depot 1004) [M S03 Q2]: proves our parser reads its real
//!   `manifest_<depot>_<gid>.txt` and that nothing lands in the destination; then the same pass
//!   with the wrapper's own depot choice from our anonymous PICS (`-depot 1004`, how `--dlc` is
//!   honoured) names the same depot;
//! - `steam_web_steamroom_installs_a_public_depot_anonymously`: our steamroom backend (steamroom
//!   CM session with Valve's anonymous logon, PICS, depot key, manifest request code, SteamPipe
//!   CDN, `DepotJob`) on app 1007: PICS parses, the depot choice matches DepotDownloader's
//!   (depot 1004), a manifest-only pass writes nothing, the download lands every file with its
//!   manifest size, and a second run fetches nothing (resume/delta);
//! - `steam_web_steamroom_cm_answers_service_methods_anonymously`: the CM session's
//!   `Player.GetOwnedGames` call round-trips (an anonymous logon owns nothing: Steam answers
//!   `AccessDenied`, mapped to a re-scan, or an empty list; never a transport failure), and the
//!   anonymous account gets app 1007's depot key.
#![cfg(feature = "network")]
#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::sync::Arc;
use wintomac_core::{Core, CoreApi, CoreConfig};
use wtm_model::{
    CpuArch, DepotRequest, ErrorKind, JobCx, Platform, SteamDownloader, SteamId, UnixPath,
};
use wtm_steam::auth::cm::{CmApi, SteamroomCm};
use wtm_steam::download::{
    DepotDownloader, DepotDownloaderConfig, SteamroomBackend, SteamroomDownloader,
};
use wtm_steam::pics::{PicsSource, select_depots};

#[tokio::test]
async fn steam_web_qr_probe_reaches_steam() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let core = Core::new(CoreConfig::at(&tmp.path().join("data")));
    let p = core.steam_qr_probe().await.expect("BeginAuthSessionViaQR");
    assert_eq!(p.challenge_url_host, "s.team");
    assert!(p.expires_in_s > 0);
    assert!(!tmp.path().join("data").exists(), "a probe stores nothing");
}

/// The DepotDownloader 3.4.0 binary: the installed component of the dev data root, else the
/// spike's extraction (sha256 `e5588dff…40fa5`, docs/spikes/03-steam.md).
fn depotdownloader() -> PathBuf {
    let dev = wintomac_core::wiring::dev_dir_from_env().expect("HOME");
    let installed =
        dev.join("home/artifacts/components/depotdownloader-3.4.0-60e80c7c/DepotDownloader");
    if installed.is_file() {
        return installed;
    }
    let spike = dev.join("tools/depotdownloader-3.4.0/DepotDownloader");
    let d = wtm_testkit::dev_artifacts::sha256_file(&spike)
        .unwrap_or_else(|e| panic!("DepotDownloader 3.4.0 not found under $DEV ({e})"))
        .to_hex();
    assert!(
        d.starts_with("e5588dff") && d.ends_with("40fa5"),
        "unexpected binary {d}"
    );
    spike
}

#[tokio::test]
async fn steam_web_depotdownloader_lists_a_public_depot_anonymously() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = DepotDownloaderConfig::new(
        depotdownloader(),
        tmp.path().join("accounts/anonymous/dd-home"),
        tmp.path().join("logs"),
    );
    cfg.anonymous = true;
    cfg.deadline = std::time::Duration::from_secs(120);
    let dd = Arc::new(DepotDownloader::new(cfg));
    let dest = tmp.path().join("steamapps/common/Steamworks Shared");
    std::fs::create_dir_all(&dest).expect("mkdir");
    let req = DepotRequest {
        appid: 1007,
        platform: Platform::Windows,
        arch: CpuArch::X86_64,
        dest: UnixPath::new(&dest).expect("abs"),
        dlc: vec![],
        language: "english".into(),
        branch: None,
        manifest_only: true,
    };
    let r = dd
        .install(&req, &JobCx::detached())
        .await
        .expect("manifest-only pass");
    assert_eq!(r.appid, 1007);
    let depot = r
        .installed_depots
        .iter()
        .find(|d| d.depot == 1004)
        .unwrap_or_else(|| panic!("no Windows depot 1004: {:?}", r.installed_depots));
    assert!(depot.manifest.bytes().all(|b| b.is_ascii_digit()));
    assert!(depot.size.0 > 0);
    let files = r.files.expect("a file list");
    assert!(
        files
            .iter()
            .any(|f| f.to_ascii_lowercase().ends_with(".dll")),
        "{files:?}"
    );
    assert_eq!(
        std::fs::read_dir(&dest).expect("dest").count(),
        0,
        "nothing installed"
    );
    assert!(
        !tmp.path()
            .join("accounts/anonymous/dd-home/username")
            .exists(),
        "an anonymous run records no account"
    );

    // With PICS (our anonymous steamroom session) the wrapper passes its own depot choice
    // (`-depot 1004`), which the real 3.4.0 accepts with `-manifest-only`: the same depot.
    let mut cfg = DepotDownloaderConfig::new(
        depotdownloader(),
        tmp.path().join("accounts/anonymous/dd-home"),
        tmp.path().join("logs"),
    );
    cfg.anonymous = true;
    cfg.deadline = std::time::Duration::from_secs(120);
    cfg.pics = Some(Arc::new(
        SteamroomBackend::steam(Arc::new(SteamroomCm::anonymous())).expect("CDN client"),
    ));
    let with_pics = DepotDownloader::new(cfg)
        .install(&req, &JobCx::detached())
        .await
        .expect("manifest-only pass with -depot");
    assert_eq!(with_pics.installed_depots, r.installed_depots);
}

fn request_1007(dest: &std::path::Path, manifest_only: bool) -> DepotRequest {
    DepotRequest {
        appid: 1007,
        platform: Platform::Windows,
        arch: CpuArch::X86_64,
        dest: UnixPath::new(dest).expect("abs"),
        dlc: vec![],
        language: "english".into(),
        branch: None,
        manifest_only,
    }
}

#[tokio::test]
async fn steam_web_steamroom_installs_a_public_depot_anonymously() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cm = Arc::new(SteamroomCm::anonymous());
    let backend = Arc::new(
        SteamroomBackend::steam(cm)
            .expect("CDN client")
            .with_state_dir(tmp.path().join("accounts/anonymous/steamroom")),
    );
    let info = PicsSource::app_info(&*backend, 1007, None)
        .await
        .expect("anonymous PICS for app 1007");
    assert_eq!(info.appid, 1007);
    assert!(info.buildid(None).is_some(), "a public build id");
    let sel = select_depots(
        &info,
        Platform::Windows,
        CpuArch::X86_64,
        "english",
        None,
        &[],
    )
    .expect("a Windows depot");
    let chosen: Vec<u32> = sel.depots.iter().map(|d| d.depot).collect();
    assert!(
        chosen.contains(&1004),
        "DepotDownloader's choice: {chosen:?}"
    );

    let dl = SteamroomDownloader::new(backend.clone());
    let dest = tmp.path().join("steamapps/common/Steamworks Shared");
    let listed = dl
        .install(&request_1007(&dest, true), &JobCx::detached())
        .await
        .expect("manifest-only pass");
    assert!(!dest.exists(), "a manifest-only pass writes nothing");
    let d1004 = listed
        .installed_depots
        .iter()
        .find(|d| d.depot == 1004)
        .unwrap_or_else(|| panic!("no depot 1004: {:?}", listed.installed_depots));
    assert!(d1004.manifest.bytes().all(|b| b.is_ascii_digit()));
    let files = listed.files.clone().expect("a file list");
    assert!(
        files
            .iter()
            .any(|f| f.to_ascii_lowercase().ends_with(".dll")),
        "{files:?}"
    );
    let total: u64 = listed.installed_depots.iter().map(|d| d.size.0).sum();
    eprintln!(
        "app 1007: depots {:?}, {} files, {total} bytes",
        listed
            .installed_depots
            .iter()
            .map(|d| d.depot)
            .collect::<Vec<_>>(),
        files.len()
    );
    assert!(
        total < 200 << 20,
        "app 1007's Windows depots stay small ({total} bytes)"
    );

    let r = dl
        .install(&request_1007(&dest, false), &JobCx::detached())
        .await
        .expect("download");
    assert_eq!(r.buildid, info.buildid(None));
    assert_eq!(r.installed_depots, listed.installed_depots);
    assert!(r.bytes_downloaded.0 > 0);
    let mut on_disk = 0u64;
    for f in &files {
        let p = dest.join(f);
        let meta = std::fs::symlink_metadata(&p).unwrap_or_else(|e| panic!("{f}: {e}"));
        if meta.is_file() {
            on_disk += meta.len();
        }
    }
    assert_eq!(on_disk, total, "every file at its manifest size");

    // A second run finds everything in place: nothing is fetched.
    let again = dl
        .install(&request_1007(&dest, false), &JobCx::detached())
        .await
        .expect("second run");
    assert_eq!(again.bytes_downloaded.0, 0, "resume/delta fetched again");
    assert!(
        tmp.path()
            .join("accounts/anonymous/steamroom/depots/1004.json")
            .is_file(),
        "the depot's file list is kept for the next delta"
    );
}

#[tokio::test]
async fn steam_web_steamroom_cm_answers_service_methods_anonymously() {
    let cm = SteamroomCm::anonymous();
    // Valve's own account (SteamID 76561197960287930, Gabe Newell's public profile) is only an
    // id to ask about; the anonymous session may not see it.
    let id = SteamId::new("76561197960287930".to_owned()).expect("steamid");
    let owned = cm.owned_games(&id).await;
    eprintln!(
        "anonymous Player.GetOwnedGames: {}",
        match &owned {
            Ok(a) => format!("{} apps", a.len()),
            Err(e) => format!("{} ({:?})", e.kind, e.detail),
        }
    );
    match owned {
        Ok(apps) => assert!(apps.iter().all(|a| a.appid > 0)),
        Err(e) => assert!(
            matches!(e.kind, ErrorKind::Network | ErrorKind::NeedsUserAction),
            "{e:?}"
        ),
    }
    let key = cm.depot_key(1007, 1004).await.expect("a depot key request");
    assert!(key.is_some(), "app 1007 is free for the anonymous account");
}
