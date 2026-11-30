//! `download_` tests: steamroom over a fake depot backend, DepotDownloader over a fake binary
//! (the same arguments, files and output as 3.4.0 [M S03 Q2]), the file formats it leaves
//! behind, and the per-app lock.

use super::depotdownloader::test_support::{is_qr_line, percent, redact, success_username};
use super::*;
use crate::pics::tests::info_588430;
use std::collections::BTreeMap;
use std::sync::Mutex;
use wtm_model::{CpuArch, ErrorKind, Platform, UnixPath};
use wtm_testkit::contract::SteamDownloaderHarness;
use wtm_testkit::fakes::recording_job_cx;

// ---- steamroom over a fake backend ------------------------------------------------------------

/// Serves 588430's app info and one manifest per depot; `download` writes the files. Depots in
/// `unowned` have no licence (their manifest is `None`).
struct FakeBackend {
    calls: Mutex<Vec<String>>,
    files: Vec<(&'static str, &'static [u8])>,
    unowned: Vec<u32>,
}

impl FakeBackend {
    fn new() -> FakeBackend {
        FakeBackend {
            calls: Mutex::new(Vec::new()),
            unowned: Vec::new(),
            files: vec![
                ("FalloutShelter.exe", b"MZ fake exe"),
                (
                    "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                    b"steam api",
                ),
                ("_CommonRedist/vcredist/2019/VC_redist.x64.exe", b"redist"),
            ],
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl DepotBackend for FakeBackend {
    async fn app_info(&self, appid: u32) -> Result<AppInfo, CoreError> {
        self.calls.lock().unwrap().push(format!("app_info {appid}"));
        Ok(info_588430())
    }

    async fn manifest(
        &self,
        _appid: u32,
        depot: &SelectedDepot,
        branch: &str,
    ) -> Result<Option<DepotManifest>, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("manifest {} {branch}", depot.depot));
        if self.unowned.contains(&depot.depot) {
            return Ok(None);
        }
        let mut files: Vec<ManifestFile> = self
            .files
            .iter()
            .map(|(p, b)| ManifestFile {
                path: (*p).into(),
                size: b.len() as u64,
                sha1: None,
                is_dir: false,
            })
            .collect();
        files.push(ManifestFile {
            path: "FalloutShelter_Data".into(),
            size: 0,
            sha1: None,
            is_dir: true,
        });
        Ok(Some(DepotManifest {
            depot: depot.depot,
            gid: depot.manifest.clone(),
            files,
        }))
    }

    async fn download(
        &self,
        _appid: u32,
        manifest: &DepotManifest,
        dest: &Path,
        cx: &JobCx,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<Fetched, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("download {}", manifest.depot));
        let mut n = Fetched::default();
        for (p, b) in &self.files {
            cx.check_cancelled()?;
            let path = dest.join(safe_relative(p)?);
            // Like steamroom's verify: a file already right is not fetched again.
            if std::fs::read(&path).is_ok_and(|have| have == *b) {
                on_bytes(b.len() as u64);
                continue;
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b).unwrap();
            on_bytes(b.len() as u64);
            n.bytes += b.len() as u64;
            n.chunks += 1;
        }
        Ok(n)
    }
}

fn request(dest: &Path) -> DepotRequest {
    DepotRequest {
        appid: 588_430,
        platform: Platform::Windows,
        arch: CpuArch::X86_64,
        dest: UnixPath::new(dest).unwrap(),
        dlc: vec![],
        language: "english".into(),
        branch: None,
        manifest_only: false,
    }
}

#[tokio::test]
async fn download_steamroom_installs_the_selected_depots_with_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("common/Fallout Shelter");
    let backend = Arc::new(FakeBackend::new());
    let d = SteamroomDownloader::new(backend.clone());
    let (cx, _, progress) = recording_job_cx();
    let r = d.install(&request(&dest), &cx).await.unwrap();
    assert_eq!(r.appid, 588_430);
    assert_eq!(r.buildid, Some(20_123_456), "the PICS build of the branch");
    assert_eq!(r.installed_depots.len(), 1);
    assert_eq!(r.installed_depots[0].depot, 588_431);
    assert_eq!(r.installed_depots[0].manifest, "7604377918839582995");
    assert_eq!(r.bytes_downloaded.0, 11 + 9 + 6);
    assert!(
        dest.join("FalloutShelter_Data/Plugins/x86_64/steam_api64.dll")
            .is_file()
    );
    assert_eq!(
        backend.calls(),
        vec![
            "app_info 588430",
            "manifest 588431 public",
            "download 588431"
        ]
    );
    let done: Vec<u64> = progress.reports().iter().map(|p| p.done.0).collect();
    assert_eq!(done.first(), Some(&0));
    assert_eq!(done.last(), Some(&26));
    assert!(done.windows(2).all(|w| w[0] <= w[1]), "{done:?}");
}

#[tokio::test]
async fn download_steamroom_manifest_only_lists_files_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    let backend = Arc::new(FakeBackend::new());
    let mut req = request(&dest);
    req.manifest_only = true;
    let r = SteamroomDownloader::new(backend.clone())
        .install(&req, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(
        r.files.unwrap(),
        vec![
            "FalloutShelter.exe",
            "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
            "_CommonRedist/vcredist/2019/VC_redist.x64.exe"
        ],
        "sorted files, no directories"
    );
    assert_eq!(r.bytes_downloaded.0, 0);
    assert!(!dest.exists());
    assert!(!backend.calls().iter().any(|c| c.starts_with("download")));
}

#[tokio::test]
async fn download_steamroom_passes_dlc_language_and_branch_to_the_depot_choice() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = Arc::new(FakeBackend::new());
    let mut req = request(&tmp.path().join("d"));
    req.dlc = vec![600_000];
    req.language = "german".into();
    req.manifest_only = true;
    let r = SteamroomDownloader::new(backend.clone())
        .install(&req, &JobCx::detached())
        .await
        .unwrap();
    let depots: Vec<u32> = r.installed_depots.iter().map(|d| d.depot).collect();
    assert_eq!(depots, vec![588_431, 588_433, 588_435]);
    req.dlc = vec![];
    req.language = "english".into();
    req.branch = Some("beta".into());
    let r = SteamroomDownloader::new(backend.clone())
        .install(&req, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.installed_depots[0].manifest, "1111");
    assert_eq!(r.buildid, Some(20_200_000));
    assert!(backend.calls().contains(&"manifest 588431 beta".to_owned()));
}

/// "All DLC" names every DLC of the app; a DLC depot without a licence is skipped, while the
/// game's own depot without one is an error (the account does not own the game).
#[tokio::test]
async fn download_steamroom_skips_unowned_dlc_and_refuses_an_unowned_game() {
    let tmp = tempfile::tempdir().unwrap();
    let mut b = FakeBackend::new();
    b.unowned = vec![588_435];
    let mut req = request(&tmp.path().join("d"));
    req.dlc = vec![600_000];
    req.manifest_only = true;
    let r = SteamroomDownloader::new(Arc::new(b))
        .install(&req, &JobCx::detached())
        .await
        .unwrap();
    let depots: Vec<u32> = r.installed_depots.iter().map(|d| d.depot).collect();
    assert_eq!(depots, vec![588_431], "the unowned DLC depot is left out");

    let mut b = FakeBackend::new();
    b.unowned = vec![588_431];
    let e = SteamroomDownloader::new(Arc::new(b))
        .install(&request(&tmp.path().join("e")), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert!(e.message.contains("no licence"), "{}", e.message);
    assert!(!tmp.path().join("e").exists());
}

/// A manifest path that climbs out of the install dir is refused before anything is written.
#[tokio::test]
async fn download_steamroom_refuses_unsafe_manifest_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let mut b = FakeBackend::new();
    b.files.push(("../../escape.txt", b"x"));
    let dest = tmp.path().join("dest");
    let e = SteamroomDownloader::new(Arc::new(b))
        .install(&request(&dest), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity);
    assert!(!dest.exists());
    for bad in ["", "/abs", "a/../b", "./x"] {
        assert!(safe_relative(bad).is_err(), "{bad:?}");
    }
    assert!(safe_relative("a/b c/d.dll").is_ok());
}

struct SteamroomHarness {
    dir: tempfile::TempDir,
    n: Mutex<u32>,
}

impl SteamDownloaderHarness for SteamroomHarness {
    fn downloader(&self) -> Arc<dyn SteamDownloader> {
        Arc::new(SteamroomDownloader::new(Arc::new(FakeBackend::new())))
    }
    fn dest(&self) -> PathBuf {
        let mut n = self.n.lock().unwrap();
        *n += 1;
        let d = self.dir.path().join(format!("dest-{n}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn request(&self, dest: &Path) -> DepotRequest {
        request(dest)
    }
}

wtm_testkit::contract_suite!(
    steam_downloader,
    download_contract_steamroom,
    SteamroomHarness {
        dir: tempfile::tempdir().unwrap(),
        n: Mutex::new(0)
    }
);

// ---- DepotDownloader file formats ----------------------------------------------------------------

const DD_MANIFEST: &str = "Content Manifest for Depot 588431 \r\n\r\nManifest ID / date     : 7604377918839582995 / 09/15/2026 10:00:00 \r\nTotal number of files  : 3 \r\nTotal number of chunks : 3 \r\nTotal bytes on disk    : 26 \r\nTotal bytes compressed : 20 \r\n\r\n\r\n          Size Chunks File SHA                                 Flags Name\r\n            11      1 0123456789abcdef0123456789abcdef01234567     0 FalloutShelter.exe\r\n             0      0 0000000000000000000000000000000000000000    40 FalloutShelter_Data\r\n             9      1 89abcdef0123456789abcdef0123456789abcdef     0 FalloutShelter_Data\\Plugins\\x86_64\\steam_api64.dll\r\n             6      1 ABCDEF0123456789abcdef0123456789abcdef01     0 _CommonRedist\\vc redist\\VC_redist.x64.exe\r\n";

#[test]
fn download_dd_manifest_parses_header_and_rows() {
    let m = parse_dd_manifest("manifest_588431_7604377918839582995.txt", DD_MANIFEST).unwrap();
    assert_eq!(m.depot, 588_431);
    assert_eq!(m.gid, "7604377918839582995");
    assert_eq!(m.total_bytes, 26);
    assert_eq!(m.files.len(), 4);
    assert!(m.files[1].is_dir);
    assert_eq!(
        m.files[2].path,
        "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll"
    );
    assert_eq!(
        m.files[3].path, "_CommonRedist/vc redist/VC_redist.x64.exe",
        "names keep spaces"
    );
    assert_eq!(
        m.files[3].sha1.as_deref(),
        Some("abcdef0123456789abcdef0123456789abcdef01")
    );
    let dm: DepotManifest = m.into();
    assert_eq!(dm.total_size(), 26);
}

#[test]
fn download_dd_manifest_rejects_bad_names_and_rows() {
    assert!(parse_dd_manifest("manifest_x_1.txt", DD_MANIFEST).is_err());
    assert!(parse_dd_manifest("depot_1_2.txt", DD_MANIFEST).is_err());
    assert!(parse_dd_manifest("manifest_1_2.txt", "no header").is_err());
    let bad_row = format!("{DD_MANIFEST}   12 nonsense\n");
    assert!(parse_dd_manifest("manifest_1_2.txt", &bad_row).is_err());
}

#[test]
fn download_depot_config_round_trip_and_corruption() {
    let map: BTreeMap<u32, u64> = [(588_431, 7_604_377_918_839_582_995), (1, 2)].into();
    let bytes = write_depot_config(&map);
    assert_eq!(read_depot_config(&bytes).unwrap(), map);
    assert_eq!(
        read_depot_config(&write_depot_config(&BTreeMap::new())).unwrap(),
        BTreeMap::new()
    );
    assert_eq!(
        read_depot_config(b"not deflate at all").unwrap_err().kind,
        ErrorKind::Integrity
    );
}

#[test]
fn download_dd_output_helpers() {
    assert_eq!(
        success_username(
            "Success! Next time you can login with -username somebody -remember-password instead of -qr."
        )
        .as_deref(),
        Some("somebody")
    );
    assert_eq!(success_username("Logging in"), None);
    assert!(is_qr_line(
        "Use the Steam Mobile App to sign in with this QR code:"
    ));
    assert!(is_qr_line("██  ██▀▀▄▄"));
    assert!(!is_qr_line("  "));
    assert!(!is_qr_line("Got depot key for 588431"));
    assert_eq!(percent(" 12.34% game/x.dll"), Some(1234));
    assert_eq!(percent("100.00% game/x.dll"), Some(10_000));
    assert_eq!(percent("Downloading depot 1"), None);
    let r = redact(
        "Success! Next time you can login with -username somebody -remember-password instead of -qr.",
        None,
    );
    assert!(!r.contains("somebody"), "{r}");
    assert_eq!(
        redact("Logging 'somebody' into Steam3...", None),
        "Logging '<redacted>' into Steam3..."
    );
    assert_eq!(
        redact("user somebody here", Some("somebody")),
        "user <redacted> here"
    );
}

#[test]
fn download_cleanup_removes_dd_state_only() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".DepotDownloader/staging")).unwrap();
    std::fs::write(tmp.path().join("game.exe"), b"x").unwrap();
    cleanup_dd_state(tmp.path()).unwrap();
    cleanup_dd_state(tmp.path()).unwrap();
    assert!(!tmp.path().join(".DepotDownloader").exists());
    assert!(tmp.path().join("game.exe").exists());
}

// ---- DepotDownloader over a fake binary ------------------------------------------------------------

/// A fake `DepotDownloader`: the argument handling and output lines of 3.4.0, files from a
/// fixture dir. Markers in the fixture dir switch behaviours (`reject`, `hang`).
struct FakeDd {
    dir: tempfile::TempDir,
}

impl FakeDd {
    fn new() -> FakeDd {
        let dir = tempfile::tempdir().unwrap();
        let fx = dir.path().join("fixture");
        std::fs::create_dir_all(fx.join("payload/FalloutShelter_Data/Plugins/x86_64")).unwrap();
        std::fs::create_dir_all(fx.join("payload/_CommonRedist/vc redist")).unwrap();
        std::fs::write(fx.join("payload/FalloutShelter.exe"), b"MZ fake exe").unwrap();
        std::fs::write(
            fx.join("payload/FalloutShelter_Data/Plugins/x86_64/steam_api64.dll"),
            b"steam api",
        )
        .unwrap();
        std::fs::write(
            fx.join("payload/_CommonRedist/vc redist/VC_redist.x64.exe"),
            b"redist",
        )
        .unwrap();
        std::fs::write(
            fx.join("manifest_588431_7604377918839582995.txt"),
            DD_MANIFEST,
        )
        .unwrap();
        std::fs::write(
            fx.join("depot.config"),
            write_depot_config(&[(588_431, 7_604_377_918_839_582_995)].into()),
        )
        .unwrap();
        let script = format!(
            r#"#!/bin/sh
F='{fx}'
echo "$@" >> "$F/argv.log"
env >> "$F/env.log"
dir=""; mo=0; qr=0; user=""
while [ $# -gt 0 ]; do
  case "$1" in
    -dir) dir="$2"; shift;;
    -manifest-only) mo=1;;
    -qr) qr=1;;
    -username) user="$2"; shift;;
  esac
  shift
done
if [ -f "$F/reject" ]; then echo "Access token was rejected (AccessDenied)."; exit 1; fi
if [ $qr = 1 ]; then
  echo "Use the Steam Mobile App to sign in with this QR code:"
  echo "██████  ██"
  echo "Success! Next time you can login with -username fakeuser -remember-password instead of -qr."
fi
if [ -n "$user" ]; then echo "Logging '$user' into Steam3..."; fi
if [ $mo = 1 ]; then cp "$F"/manifest_*.txt "$dir/"; exit 0; fi
if [ -f "$F/hang" ]; then exec sleep 30; fi
echo " 50.00% FalloutShelter.exe"
cp -R "$F/payload/." "$dir/"
mkdir -p "$dir/.DepotDownloader"
cp "$F/depot.config" "$dir/.DepotDownloader/depot.config"
echo "100.00% FalloutShelter.exe"
exit 0
"#,
            fx = fx.display()
        );
        let exe = dir.path().join("DepotDownloader");
        std::fs::write(&exe, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeDd { dir }
    }

    fn fixture(&self) -> PathBuf {
        self.dir.path().join("fixture")
    }

    fn config(&self) -> DepotDownloaderConfig {
        let mut c = DepotDownloaderConfig::new(
            self.dir.path().join("DepotDownloader"),
            self.dir.path().join("accounts/0a1b2c3d/dd-home"),
            self.dir.path().join("logs"),
        );
        c.deadline = std::time::Duration::from_secs(20);
        c
    }

    fn argv(&self) -> String {
        std::fs::read_to_string(self.fixture().join("argv.log")).unwrap_or_default()
    }

    fn logs(&self) -> String {
        let mut s = String::new();
        if let Ok(rd) = std::fs::read_dir(self.dir.path().join("logs")) {
            for e in rd.flatten() {
                s.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
        s
    }
}

#[tokio::test]
async fn download_dd_first_run_uses_qr_then_remembers_the_account() {
    let fake = FakeDd::new();
    let qr_lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = qr_lines.clone();
    let mut cfg = fake.config();
    cfg.on_qr = Some(Arc::new(move |l: &str| {
        sink.lock().unwrap().push(l.to_owned())
    }));
    let home = cfg.home.clone();
    let dd = DepotDownloader::new(cfg);
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("common/Fallout Shelter");
    let (cx, _, progress) = recording_job_cx();
    let r = dd.install(&request(&dest), &cx).await.unwrap();
    assert_eq!(r.installed_depots.len(), 1);
    assert_eq!(r.installed_depots[0].manifest, "7604377918839582995");
    assert_eq!(r.installed_depots[0].size.0, 26);
    assert!(
        dest.join("FalloutShelter_Data/Plugins/x86_64/steam_api64.dll")
            .is_file()
    );
    assert!(dest.join(".DepotDownloader/depot.config").is_file());
    // The home is 0700 and remembers the account name for `-username`.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&home).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    assert_eq!(
        std::fs::read_to_string(home.join("username")).unwrap(),
        "fakeuser"
    );
    // The QR went to the hook; nothing else did.
    let q = qr_lines.lock().unwrap().clone();
    assert!(q.iter().any(|l| l.contains("QR code")), "{q:?}");
    assert!(!q.iter().any(|l| l.contains("fakeuser")), "{q:?}");
    // Arguments: Windows 64-bit, English, the dir; first runs -qr.
    let argv = fake.argv();
    let first = argv.lines().next().unwrap();
    assert!(
        first.contains("-app 588430 -os windows -osarch 64 -language english"),
        "{first}"
    );
    assert!(
        first.contains("-manifest-only") && first.contains("-qr -remember-password"),
        "{first}"
    );
    // The log never shows the account name.
    let logs = fake.logs();
    assert!(logs.contains("Success!"), "{logs}");
    assert!(!logs.contains("fakeuser"), "{logs}");
    // Progress went up to 100 %.
    assert_eq!(progress.reports().last().map(|p| p.done.0), Some(10_000));

    // The second install uses -username and no QR.
    let dest2 = tmp.path().join("common/Again");
    dd.install(&request(&dest2), &JobCx::detached())
        .await
        .unwrap();
    let last = fake.argv().lines().last().unwrap().to_owned();
    assert!(
        last.contains("-username fakeuser -remember-password") && !last.contains("-qr"),
        "{last}"
    );
    assert!(!fake.logs().contains("fakeuser"));
    // The environment is cleared, HOME is the dd-home.
    let env = std::fs::read_to_string(fake.fixture().join("env.log")).unwrap();
    assert!(env.contains(&format!("HOME={}", home.display())), "{env}");
    assert!(!env.contains("USER="), "{env}");
}

#[tokio::test]
async fn download_dd_anonymous_runs_without_any_login_argument() {
    let fake = FakeDd::new();
    let mut cfg = fake.config();
    cfg.anonymous = true;
    let dd = DepotDownloader::new(cfg.clone());
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(&tmp.path().join("d"));
    req.manifest_only = true;
    dd.install(&req, &JobCx::detached()).await.unwrap();
    let argv = fake.argv();
    assert!(
        !argv.contains("-qr") && !argv.contains("-username"),
        "{argv}"
    );
    assert!(!cfg.home.join("username").exists());
}

#[tokio::test]
async fn download_dd_manifest_only_writes_nothing_into_dest() {
    let fake = FakeDd::new();
    let dd = DepotDownloader::new(fake.config());
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    let mut req = request(&dest);
    req.manifest_only = true;
    req.branch = Some("beta".into());
    req.arch = CpuArch::X86;
    let r = dd.install(&req, &JobCx::detached()).await.unwrap();
    assert_eq!(r.files.unwrap().len(), 3);
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
    let argv = fake.argv();
    assert!(
        argv.contains("-osarch 32") && argv.contains("-branch beta"),
        "{argv}"
    );
    // No staging folder is left in the home.
    let left: Vec<_> = std::fs::read_dir(fake.config().home)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("manifests-"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// PICS for the DepotDownloader wrapper: 588430's info, or a failure.
struct FakePics {
    fail: bool,
}

#[async_trait]
impl crate::pics::PicsSource for FakePics {
    async fn app_info(
        &self,
        _appid: u32,
        _account: Option<&wtm_model::SteamAccountRef>,
    ) -> Result<AppInfo, CoreError> {
        if self.fail {
            Err(CoreError::network("PICS is down"))
        } else {
            Ok(info_588430())
        }
    }
}

/// With PICS, the wrapper passes its own depot choice (`-depot …`), so `DepotRequest.dlc` is
/// honoured; without it (or when PICS fails) DepotDownloader picks the depots itself.
#[tokio::test]
async fn download_dd_takes_the_depot_choice_from_pics_so_dlc_is_honoured() {
    let fake = FakeDd::new();
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(&tmp.path().join("d"));
    req.manifest_only = true;
    let mut cfg = fake.config();
    cfg.pics = Some(Arc::new(FakePics { fail: false }));
    let dd = DepotDownloader::new(cfg.clone());
    dd.install(&req, &JobCx::detached()).await.unwrap();
    let last = fake.argv().lines().last().unwrap().to_owned();
    assert!(
        last.contains("-depot 588431 -manifest-only"),
        "no DLC: {last}"
    );
    req.dlc = vec![600_000];
    dd.install(&req, &JobCx::detached()).await.unwrap();
    let last = fake.argv().lines().last().unwrap().to_owned();
    assert!(
        last.contains("-depot 588431 588435 -manifest-only"),
        "{last}"
    );
    // The download run gets the same list.
    req.manifest_only = false;
    dd.install(&req, &JobCx::detached()).await.unwrap();
    let last = fake.argv().lines().last().unwrap().to_owned();
    assert!(last.contains("-depot 588431 588435 -dir"), "{last}");
    // PICS down: DepotDownloader's own choice.
    cfg.pics = Some(Arc::new(FakePics { fail: true }));
    req.manifest_only = true;
    DepotDownloader::new(cfg)
        .install(&req, &JobCx::detached())
        .await
        .unwrap();
    let last = fake.argv().lines().last().unwrap().to_owned();
    assert!(!last.contains("-depot"), "{last}");
}

#[tokio::test]
async fn download_dd_rejected_token_needs_a_rescan_and_forgets_the_account() {
    let fake = FakeDd::new();
    let cfg = fake.config();
    std::fs::create_dir_all(&cfg.home).unwrap();
    std::fs::write(cfg.home.join("username"), "fakeuser").unwrap();
    std::fs::write(fake.fixture().join("reject"), "").unwrap();
    let dd = DepotDownloader::new(cfg.clone());
    let tmp = tempfile::tempdir().unwrap();
    let e = dd
        .install(&request(tmp.path()), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    assert!(!cfg.home.join("username").exists());
}

#[tokio::test]
async fn download_dd_cancellation_and_deadline_kill_the_run() {
    let fake = FakeDd::new();
    std::fs::write(fake.fixture().join("hang"), "").unwrap();
    let mut cfg = fake.config();
    cfg.deadline = std::time::Duration::from_millis(1500);
    let dd = DepotDownloader::new(cfg);
    let tmp = tempfile::tempdir().unwrap();
    let t = std::time::Instant::now();
    let e = dd
        .install(&request(&tmp.path().join("d")), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Timeout, "{e:?}");
    assert!(t.elapsed() < std::time::Duration::from_secs(10));

    let cx = JobCx::detached();
    let cancel = cx.cancel.clone();
    let dd = DepotDownloader::new(fake.config());
    let h = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        cancel.cancel();
    });
    let e = dd
        .install(&request(&tmp.path().join("e")), &cx)
        .await
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    h.await.unwrap();
}

#[tokio::test]
async fn download_dd_missing_binary_names_the_component() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = DepotDownloaderConfig::new(
        tmp.path().join("nope/DepotDownloader"),
        tmp.path().join("home"),
        tmp.path().join("logs"),
    );
    let e = DepotDownloader::new(cfg)
        .install(&request(&tmp.path().join("d")), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    // The message says where to install it; the CLI's command, with the id, is the detail.
    assert!(e.message.contains("Engines page"), "{e:?}");
    assert!(
        e.detail
            .as_deref()
            .is_some_and(|d| d.contains("component/depotdownloader-3.4.0")),
        "{e:?}"
    );
}

struct DdHarness {
    fake: FakeDd,
    out: tempfile::TempDir,
    n: Mutex<u32>,
}

impl SteamDownloaderHarness for DdHarness {
    fn downloader(&self) -> Arc<dyn SteamDownloader> {
        Arc::new(DepotDownloader::new(self.fake.config()))
    }
    fn dest(&self) -> PathBuf {
        let mut n = self.n.lock().unwrap();
        *n += 1;
        let d = self.out.path().join(format!("dest-{n}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn request(&self, dest: &Path) -> DepotRequest {
        request(dest)
    }
}

wtm_testkit::contract_suite!(
    steam_downloader,
    download_contract_depotdownloader,
    DdHarness {
        fake: FakeDd::new(),
        out: tempfile::tempdir().unwrap(),
        n: Mutex::new(0)
    }
);

// ---- the per-app lock ------------------------------------------------------------------------

#[test]
fn download_app_lock_is_exclusive_and_released_on_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let a = AppLock::try_acquire(tmp.path(), 588_430).unwrap();
    assert_eq!(a.lock_path(), tmp.path().join("locks/steamapp-588430.lock"));
    assert_eq!(
        AppLock::try_acquire(tmp.path(), 588_430).unwrap_err().kind,
        ErrorKind::Busy
    );
    let _other = AppLock::try_acquire(tmp.path(), 356_670).unwrap();
    drop(a);
    AppLock::try_acquire(tmp.path(), 588_430).unwrap();
}

#[tokio::test]
async fn download_verify_over_the_backend_counts_and_repairs_bad_files() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = Arc::new(FakeBackend::new());
    let d = SteamroomDownloader::new(backend.clone());
    let dest = tmp.path().join("FalloutShelter");
    let r = d
        .install(&request(&dest), &JobCx::detached())
        .await
        .unwrap();
    let ok = d
        .verify(
            588_430,
            &r.installed_depots,
            &dest,
            None,
            &JobCx::detached(),
        )
        .await
        .unwrap();
    assert_eq!((ok.depots, ok.files, ok.bad_chunks), (1, 3, 0));
    std::fs::write(dest.join("FalloutShelter.exe"), b"MZ tampered").unwrap();
    let fixed = d
        .verify(
            588_430,
            &r.installed_depots,
            &dest,
            Some("beta"),
            &JobCx::detached(),
        )
        .await
        .unwrap();
    assert_eq!(fixed.bad_chunks, 1);
    assert_eq!(fixed.refetched, b"MZ fake exe".len() as u64);
    assert_eq!(
        std::fs::read(dest.join("FalloutShelter.exe")).unwrap(),
        b"MZ fake exe"
    );
    // The installed manifests are asked for on the given branch; no PICS lookup.
    let calls = backend.calls();
    assert!(calls.iter().any(|c| c.ends_with(" beta")), "{calls:?}");

    // An unowned depot cannot be verified; a cancelled job stops first.
    let mut unowned = FakeBackend::new();
    unowned.unowned = vec![r.installed_depots[0].depot];
    let e = SteamroomDownloader::new(Arc::new(unowned))
        .verify(
            588_430,
            &r.installed_depots,
            &dest,
            None,
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    let cx = JobCx::detached();
    cx.cancel.cancel();
    assert!(
        d.verify(588_430, &r.installed_depots, &dest, None, &cx)
            .await
            .unwrap_err()
            .is_cancellation()
    );
}

#[test]
fn download_app_lock_excludes_another_process() {
    // The lock is a `flock` on an open file description, so a second description of the same
    // file (what another process, the Windows client's writer included, would hold) is refused
    // exactly as another process would be.
    let tmp = tempfile::tempdir().unwrap();
    let held = AppLock::try_acquire(tmp.path(), 588_430).unwrap();
    let path = AppLock::path(tmp.path(), 588_430);
    assert_eq!(held.lock_path(), path);
    let other = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    assert!(matches!(
        other.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    // From another thread too, while held; free again once dropped.
    let p2 = tmp.path().to_path_buf();
    let busy = std::thread::spawn(move || AppLock::try_acquire(&p2, 588_430).unwrap_err().kind)
        .join()
        .unwrap();
    assert_eq!(busy, ErrorKind::Busy);
    drop(held);
    other.try_lock().unwrap();
    other.unlock().unwrap();
    AppLock::try_acquire(tmp.path(), 588_430).unwrap();
}
