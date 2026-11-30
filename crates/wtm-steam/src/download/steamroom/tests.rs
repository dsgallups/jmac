//! `download_steamroom_backend_` tests: the steamroom backend over a fake CM and a fake CDN that
//! serves real encrypted chunks (AES with the depot key, Steam's Adler-32, SHA-1 ids), so the
//! whole steamroom-client pipeline runs: PICS parse and cache, licence check, manifest, chunk
//! decryption and verification, resume, delta removal, cancellation; and the pre-pass
//! (`download_steamroom_prepass_`) on its own over temp dirs.

use super::*;
use crate::download::{SteamVerifier, SteamroomDownloader};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use steamroom::cdn::CdnServer;
use steamroom::depot::manifest::{ManifestChunk, ManifestFile as SrFile};
use steamroom::util::checksum::{Sha1Hash, SteamAdler32};
use wtm_model::{
    CancellationToken, CpuArch, DepotRequest, ErrorKind, OwnedApp, Platform, SteamDownloader,
    SteamId, UnixPath,
};
use wtm_model::{Progress, ProgressObserver, ProgressSink};
use wtm_testkit::fakes::recording_job_cx;

const APP: u32 = 4242;
const DEPOT: u32 = 4243;
const DLC_DEPOT: u32 = 4244;
const KEY: [u8; 32] = [7; 32];

/// PICS for app 4242: one Windows depot at manifest `gid`, one DLC depot (DLC 5000).
fn appinfo(gid: u64) -> Vec<u8> {
    format!(
        r#""appinfo"
{{
	"appid"		"{APP}"
	"common"
	{{
		"name"		"Test Game"
		"type"		"Game"
		"oslist"		"windows"
	}}
	"config"
	{{
		"installdir"		"Test Game"
	}}
	"depots"
	{{
		"{DEPOT}"
		{{
			"config"
			{{
				"oslist"		"windows"
			}}
			"manifests"
			{{
				"public"
				{{
					"gid"		"{gid}"
				}}
			}}
		}}
		"{DLC_DEPOT}"
		{{
			"dlcappid"		"5000"
			"manifests"
			{{
				"public"		"9"
			}}
		}}
		"branches"
		{{
			"public"
			{{
				"buildid"		"777"
			}}
		}}
	}}
}}
"#
    )
    .into_bytes()
    .into_iter()
    .chain([0u8])
    .collect()
}

struct FakeCm {
    gid: Mutex<u64>,
    calls: Mutex<Vec<String>>,
}

impl FakeCm {
    fn new(gid: u64) -> FakeCm {
        FakeCm {
            gid: Mutex::new(gid),
            calls: Mutex::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl CmApi for FakeCm {
    async fn app_info(&self, appid: u32) -> Result<Vec<u8>, CoreError> {
        self.calls.lock().unwrap().push(format!("app_info {appid}"));
        Ok(appinfo(*self.gid.lock().unwrap()))
    }
    async fn depot_key(&self, appid: u32, depot: u32) -> Result<Option<DepotKey>, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("key {appid} {depot}"));
        Ok((depot == DEPOT).then_some(DepotKey(KEY)))
    }
    async fn manifest_request_code(
        &self,
        _appid: u32,
        depot: u32,
        gid: u64,
        branch: &str,
    ) -> Result<u64, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("code {depot} {gid} {branch}"));
        Ok(77)
    }
    async fn cdn_servers(&self) -> Result<Vec<CdnServer>, CoreError> {
        Err(CoreError::internal("the fake CDN needs no servers"))
    }
    async fn owned_games(&self, _steam_id: &SteamId) -> Result<Vec<OwnedApp>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
}

/// Manifests by (depot, gid) and encrypted chunks by id.
#[derive(Default)]
struct FakeCdn {
    manifests: Mutex<HashMap<(u32, u64), SrManifest>>,
    chunks: Mutex<HashMap<ChunkId, Bytes>>,
    fetched: Mutex<Vec<String>>,
    /// Chunk requests that reached the CDN (before `hang` or `delay`).
    entered: AtomicU64,
    hang: bool,
    /// Each chunk takes this long.
    delay: Option<Duration>,
    corrupt: bool,
}

impl FakeCdn {
    fn fetched(&self) -> Vec<String> {
        self.fetched.lock().unwrap().clone()
    }

    /// A manifest of `files` (name → content; `None` = a directory) at `gid`, its chunks served.
    fn publish(&self, gid: u64, files: &[(&str, Option<&[u8]>)]) {
        let mut out = Vec::new();
        for (name, content) in files {
            let Some(content) = content else {
                let mut d = SrFile::new((*name).into(), 0);
                d.flags = DepotFileFlags::DIRECTORY.bits();
                out.push(d);
                continue;
            };
            let mut f = SrFile::new((*name).into(), content.len() as u64);
            f.sha_content = Some(Sha1Hash::compute(content).0);
            let mut offset = 0u64;
            for part in content.chunks(8) {
                let id = ChunkId(Sha1Hash::compute(part).0);
                let mut c = ManifestChunk::new(
                    id.clone(),
                    SteamAdler32::compute(part).0,
                    part.len() as u32,
                );
                c.offset = Some(offset);
                offset += part.len() as u64;
                self.chunks.lock().unwrap().insert(id, encrypt(part));
                f.chunks.push(c);
            }
            out.push(f);
        }
        let mut m = SrManifest::new(out);
        m.depot_id = Some(DepotId(DEPOT));
        m.manifest_id = Some(ManifestId(gid));
        self.manifests.lock().unwrap().insert((DEPOT, gid), m);
    }
}

/// A chunk as the CDN serves it: ECB(IV) ‖ CBC(plaintext) with the depot key (uncompressed).
fn encrypt(plain: &[u8]) -> Bytes {
    let iv = [0x42u8; 16];
    let mut v = steamroom::crypto::symmetric_encrypt_ecb_nopad(&iv, &KEY).unwrap();
    v.extend(steamroom::crypto::symmetric_encrypt_cbc(plain, &KEY, &iv).unwrap());
    Bytes::from(v)
}

#[async_trait]
impl DepotCdn for FakeCdn {
    async fn manifest(
        &self,
        depot: u32,
        gid: u64,
        request_code: u64,
    ) -> Result<SrManifest, CoreError> {
        assert_eq!(request_code, 77, "the CM's request code reaches the CDN");
        self.manifests
            .lock()
            .unwrap()
            .get(&(depot, gid))
            .cloned()
            .ok_or_else(|| CoreError::not_found("no such manifest"))
    }

    async fn chunk(&self, _depot: u32, chunk: &ChunkId) -> Result<Bytes, CoreError> {
        self.entered.fetch_add(1, Ordering::Relaxed);
        if self.hang {
            std::future::pending::<()>().await;
        }
        if let Some(d) = self.delay {
            tokio::time::sleep(d).await;
        }
        self.fetched.lock().unwrap().push(chunk.to_string());
        let b = self
            .chunks
            .lock()
            .unwrap()
            .get(chunk)
            .cloned()
            .ok_or_else(|| CoreError::not_found("no such chunk"))?;
        if self.corrupt {
            let mut v = b.to_vec();
            let last = v.len() - 1;
            v[last] ^= 0xff;
            return Ok(Bytes::from(v));
        }
        Ok(b)
    }
}

fn request(dest: &Path, dlc: Vec<u32>) -> DepotRequest {
    DepotRequest {
        appid: APP,
        platform: Platform::Windows,
        arch: CpuArch::X86_64,
        dest: UnixPath::new(dest).unwrap(),
        dlc,
        language: "english".into(),
        branch: None,
        manifest_only: false,
    }
}

const GAME_EXE: &[u8] = b"MZ this is the game's executable";
const DATA_PAK: &[u8] = b"level data, level data, level data";

#[tokio::test]
async fn download_steamroom_backend_installs_verified_files_and_resumes_with_nothing_fetched() {
    let tmp = tempfile::tempdir().unwrap();
    let cm = Arc::new(FakeCm::new(1001));
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(
        1001,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("data", None),
            ("data\\level.pak", Some(DATA_PAK)),
        ],
    );
    let backend = Arc::new(
        SteamroomBackend::new(cm.clone(), cdn.clone()).with_state_dir(tmp.path().join("state")),
    );
    let dest = tmp.path().join("common/Test Game");
    let d = SteamroomDownloader::new(backend.clone());
    let (cx, _, progress) = recording_job_cx();
    // "All DLC": DLC 5000's depot is refused a key (not owned), so it is left out.
    let r = d.install(&request(&dest, vec![5000]), &cx).await.unwrap();
    assert_eq!(r.buildid, Some(777));
    assert_eq!(r.installed_depots.len(), 1);
    assert_eq!(r.installed_depots[0].depot, DEPOT);
    assert_eq!(r.installed_depots[0].manifest, "1001");
    let size = (GAME_EXE.len() + DATA_PAK.len()) as u64;
    assert_eq!(r.installed_depots[0].size.0, size);
    assert_eq!(std::fs::read(dest.join("Game.exe")).unwrap(), GAME_EXE);
    assert_eq!(
        std::fs::read(dest.join("data/level.pak")).unwrap(),
        DATA_PAK
    );
    let chunks = GAME_EXE.len().div_ceil(8) + DATA_PAK.len().div_ceil(8);
    assert_eq!(cdn.fetched().len(), chunks);
    assert!(
        r.bytes_downloaded.0 > size,
        "encrypted bytes from the network"
    );
    let done: Vec<u64> = progress.reports().iter().map(|p| p.done.0).collect();
    assert_eq!(done.last(), Some(&size));
    assert!(done.windows(2).all(|w| w[0] <= w[1]), "{done:?}");
    assert!(
        cm.calls().contains(&format!("key {APP} {DLC_DEPOT}")),
        "the DLC's licence was checked"
    );

    // PICS is cached: the job's own lookup and the downloader's share one CM call.
    PicsSource::app_info(&*backend, APP, None).await.unwrap();
    let pics_calls = cm
        .calls()
        .iter()
        .filter(|c| c.starts_with("app_info"))
        .count();
    assert_eq!(pics_calls, 1);

    assert_eq!(backend.jobs_run(), 1);

    // A second run: every file already matches its SHA-1, nothing is fetched, and the pre-pass
    // found that alone: steamroom-client is not run.
    let (cx, _, progress) = recording_job_cx();
    let again = d.install(&request(&dest, vec![]), &cx).await.unwrap();
    assert_eq!(again.bytes_downloaded.0, 0);
    assert_eq!(cdn.fetched().len(), chunks);
    assert_eq!(backend.jobs_run(), 1);
    let done: Vec<u64> = progress.reports().iter().map(|p| p.done.0).collect();
    assert_eq!(done.last(), Some(&size), "{done:?}");
    let rec: InstalledFiles = serde_json::from_slice(
        &std::fs::read(tmp.path().join(format!("state/depots/{DEPOT}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(rec.gid, "1001");
    assert_eq!(rec.dest, dest);
    assert_eq!(rec.files, ["Game.exe", "data", "data/level.pak"]);
}

#[tokio::test]
async fn download_steamroom_backend_delta_fetches_only_changes_and_removes_dropped_files() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let dest = tmp.path().join("common/Test Game");
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(
        1001,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("old.txt", Some(b"dropped later")),
        ],
    );
    let first =
        SteamroomBackend::new(Arc::new(FakeCm::new(1001)), cdn.clone()).with_state_dir(&state);
    SteamroomDownloader::new(Arc::new(first))
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    assert!(dest.join("old.txt").is_file());
    let before = cdn.fetched().len();

    // Build 1002: Game.exe unchanged, old.txt dropped, new.txt added.
    cdn.publish(
        1002,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("new.txt", Some(b"brand new")),
        ],
    );
    let second =
        SteamroomBackend::new(Arc::new(FakeCm::new(1002)), cdn.clone()).with_state_dir(&state);
    let r = SteamroomDownloader::new(Arc::new(second))
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.installed_depots[0].manifest, "1002");
    assert_eq!(
        cdn.fetched().len() - before,
        b"brand new".len().div_ceil(8),
        "only the new file's chunks are fetched"
    );
    assert!(!dest.join("old.txt").exists(), "a dropped file is removed");
    assert_eq!(std::fs::read(dest.join("new.txt")).unwrap(), b"brand new");
    assert_eq!(std::fs::read(dest.join("Game.exe")).unwrap(), GAME_EXE);

    // Build 1003 only drops new.txt: every file it lists is already right, yet steamroom-client
    // still runs, for the removal alone, and nothing is fetched.
    cdn.publish(1003, &[("Game.exe", Some(GAME_EXE))]);
    let before = cdn.fetched().len();
    let third = Arc::new(
        SteamroomBackend::new(Arc::new(FakeCm::new(1003)), cdn.clone()).with_state_dir(&state),
    );
    let r = SteamroomDownloader::new(third.clone())
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.installed_depots[0].manifest, "1003");
    assert_eq!(cdn.fetched().len(), before);
    assert_eq!(third.jobs_run(), 1);
    assert!(!dest.join("new.txt").exists(), "a dropped file is removed");
    assert_eq!(std::fs::read(dest.join("Game.exe")).unwrap(), GAME_EXE);
    let rec: InstalledFiles =
        serde_json::from_slice(&std::fs::read(state.join(format!("depots/{DEPOT}.json"))).unwrap())
            .unwrap();
    assert_eq!(
        (rec.gid.as_str(), rec.files),
        ("1003", vec!["Game.exe".to_owned()])
    );
}

#[tokio::test]
async fn download_steamroom_backend_refuses_links_out_of_the_install_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(1001, &[("Game.exe", Some(GAME_EXE))]);
    {
        let mut m = cdn.manifests.lock().unwrap();
        let man = m.get_mut(&(DEPOT, 1001)).unwrap();
        let mut link = SrFile::new("save".into(), 0);
        link.flags = DepotFileFlags::SYMLINK.bits();
        link.link_target = Some("../../../Library".into());
        man.files.push(link);
    }
    let dest = tmp.path().join("dest");
    let e = SteamroomDownloader::new(Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn.clone(),
    )))
    .install(&request(&dest, vec![]), &JobCx::detached())
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity);
    assert!(!dest.exists(), "nothing is written");
    assert!(cdn.fetched().is_empty());
    for (path, target) in [("a", "/etc"), ("b", "..\\x"), ("c", "C:\\Windows")] {
        assert!(check_link(path, target).is_err(), "{target}");
    }
    assert!(check_link("d", "bin/real.dll").is_ok());
}

#[tokio::test]
async fn download_steamroom_backend_corrupt_chunk_is_an_integrity_error() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn {
        corrupt: true,
        ..FakeCdn::default()
    });
    cdn.publish(1001, &[("Game.exe", Some(GAME_EXE))]);
    let e = SteamroomDownloader::new(Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn,
    )))
    .install(
        &request(&tmp.path().join("dest"), vec![]),
        &JobCx::detached(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(!tmp.path().join("dest/Game.exe").exists());
}

#[tokio::test]
async fn download_steamroom_backend_cancellation_stops_a_stalled_download() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn {
        hang: true,
        ..FakeCdn::default()
    });
    cdn.publish(1001, &[("Game.exe", Some(GAME_EXE))]);
    let d = SteamroomDownloader::new(Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn,
    )));
    let cancel = CancellationToken::new();
    let detached = JobCx::detached();
    let cx = JobCx::new(cancel.clone(), detached.progress, detached.events);
    let c = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        c.cancel();
    });
    let e = tokio::time::timeout(
        Duration::from_secs(10),
        d.install(&request(&tmp.path().join("dest"), vec![]), &cx),
    )
    .await
    .expect("cancellation ends the job")
    .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
}

#[test]
fn download_steamroom_backend_maps_manifests_to_our_paths() {
    let mut dir = SrFile::new("bin\\".into(), 0);
    dir.flags = DepotFileFlags::DIRECTORY.bits();
    let mut f = SrFile::new("bin\\Game.exe".into(), 3);
    f.sha_content = Some([0xab; 20]);
    let zero = SrFile::new("empty.txt".into(), 0);
    let m = SrManifest::new(vec![dir, f, zero]);
    let ours = to_ours(DEPOT, "1", &m).unwrap();
    let by: BTreeMap<&str, &ManifestFile> =
        ours.files.iter().map(|f| (f.path.as_str(), f)).collect();
    assert!(by["bin"].is_dir);
    assert_eq!(
        by["bin/Game.exe"].sha1.as_deref(),
        Some("ab".repeat(20).as_str())
    );
    assert_eq!(by["empty.txt"].sha1, None);
    assert_eq!(ours.total_size(), 3);
}

#[tokio::test]
async fn download_steamroom_verify_rehashes_and_refetches_only_bad_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(
        1001,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("data", None),
            ("data\\level.pak", Some(DATA_PAK)),
        ],
    );
    let backend = Arc::new(
        SteamroomBackend::new(Arc::new(FakeCm::new(1001)), cdn.clone())
            .with_state_dir(tmp.path().join("state")),
    );
    let dest = tmp.path().join("common/Test Game");
    let d = SteamroomDownloader::new(backend.clone());
    let r = d
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    let depots = r.installed_depots.clone();
    let record = || -> InstalledFiles {
        serde_json::from_slice(
            &std::fs::read(tmp.path().join(format!("state/depots/{DEPOT}.json"))).unwrap(),
        )
        .unwrap()
    };
    let all = ["Game.exe", "data", "data/level.pak"];
    assert_eq!(backend.jobs_run(), 1);

    // A clean install verifies with nothing fetched, and without steamroom-client: the pre-pass
    // hashed every file. The record still lists the whole manifest (the next update's delta).
    std::fs::remove_file(tmp.path().join(format!("state/depots/{DEPOT}.json"))).unwrap();
    let clean = d
        .verify(APP, &depots, &dest, None, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(clean.depots, 1);
    assert_eq!(clean.files, 2);
    assert_eq!((clean.bad_chunks, clean.refetched), (0, 0));
    assert_eq!(backend.jobs_run(), 1);
    assert_eq!(record().files, all);

    // One flipped byte in the second 8-byte chunk of level.pak: only that chunk is fetched.
    let pak = dest.join("data/level.pak");
    let mut bytes = std::fs::read(&pak).unwrap();
    bytes[9] ^= 0x20;
    std::fs::write(&pak, &bytes).unwrap();
    let before = cdn.fetched().len();
    let (cx, _, progress) = recording_job_cx();
    let fixed = d.verify(APP, &depots, &dest, None, &cx).await.unwrap();
    assert_eq!(fixed.bad_chunks, 1, "{fixed:?}");
    assert!(fixed.refetched > 0);
    assert_eq!(cdn.fetched().len() - before, 1);
    assert_eq!(std::fs::read(&pak).unwrap(), DATA_PAK);
    assert_eq!(std::fs::read(dest.join("Game.exe")).unwrap(), GAME_EXE);
    let size = (GAME_EXE.len() + DATA_PAK.len()) as u64;
    assert_eq!(progress.reports().last().map(|p| p.done.0), Some(size));
    assert!(progress.reports().iter().all(|p| p.phase == "verify"));
    // steamroom-client ran once, for level.pak alone; the record still lists every file.
    assert_eq!(backend.jobs_run(), 2);
    assert_eq!(record().files, all);

    // A deleted file is fetched whole.
    std::fs::remove_file(dest.join("Game.exe")).unwrap();
    let missing = d
        .verify(APP, &depots, &dest, None, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(missing.bad_chunks, GAME_EXE.len().div_ceil(8) as u64);
    assert_eq!(std::fs::read(dest.join("Game.exe")).unwrap(), GAME_EXE);
    assert_eq!(backend.jobs_run(), 3);

    // No install folder, no depots: nothing to verify.
    let e = d
        .verify(
            APP,
            &depots,
            &tmp.path().join("gone"),
            None,
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    let e = d
        .verify(APP, &[], &dest, None, &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
}

/// PICS of any app (a name and an `installdir` of its own).
fn any_appinfo(appid: u32) -> Vec<u8> {
    format!(
        "\"appinfo\"\n{{\n\"appid\" \"{appid}\"\n\"common\"\n{{\n\"name\" \"App {appid}\"\n\
         \"oslist\" \"windows\"\n}}\n\"config\"\n{{\n\"installdir\" \"App{appid}\"\n}}\n}}\n"
    )
    .into_bytes()
}

/// A CM whose batched PICS answer keeps only the first `keep` apps it knows (steamroom 0.3.0
/// returns the first part of a split answer), and fails every batch with `fail`.
struct BatchCm {
    known: Vec<u32>,
    keep: usize,
    fail: Option<CoreError>,
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl CmApi for BatchCm {
    async fn app_info(&self, appid: u32) -> Result<Vec<u8>, CoreError> {
        self.calls.lock().unwrap().push(format!("one {appid}"));
        if self.known.contains(&appid) {
            Ok(any_appinfo(appid))
        } else {
            Err(CoreError::not_found(format!("no app {appid}")))
        }
    }
    async fn app_infos(&self, appids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, CoreError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("batch {}", appids.len()));
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        Ok(appids
            .iter()
            .filter(|a| self.known.contains(a))
            .take(self.keep)
            .map(|a| (*a, any_appinfo(*a)))
            .collect())
    }
    async fn depot_key(&self, _appid: u32, _depot: u32) -> Result<Option<DepotKey>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn manifest_request_code(
        &self,
        _appid: u32,
        _depot: u32,
        _gid: u64,
        _branch: &str,
    ) -> Result<u64, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn cdn_servers(&self) -> Result<Vec<CdnServer>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn owned_games(&self, _steam_id: &SteamId) -> Result<Vec<OwnedApp>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
}

/// The refresh's batched PICS (M4 WP-4.6 review): `BATCH` apps per request, the apps a cut-short
/// answer lost asked again one by one, an unknown app `NotFound` in its own slot, the 10-minute
/// cache answering without a request, and a failed batch failing only its own apps.
#[tokio::test]
async fn download_steamroom_backend_pics_batches_ask_lost_apps_again() {
    let ids: Vec<u32> = (1..=crate::pics::BATCH as u32 + 3).collect();
    let cm = Arc::new(BatchCm {
        known: ids.iter().copied().filter(|a| *a != 5).collect(),
        keep: 4,
        fail: None,
        calls: Mutex::new(Vec::new()),
    });
    let b = SteamroomBackend::new(cm.clone(), Arc::new(FakeCdn::default()));
    let got = PicsSource::app_infos(&b, &ids, None).await;
    assert_eq!(got.iter().map(|(a, _)| *a).collect::<Vec<_>>(), ids);
    for (a, r) in &got {
        match r {
            Ok(i) => assert_eq!(i.installdir.as_deref(), Some(format!("App{a}").as_str())),
            Err(e) => assert_eq!((*a, e.kind), (5, ErrorKind::NotFound)),
        }
    }
    let calls = cm.calls.lock().unwrap().clone();
    let batches: Vec<&String> = calls.iter().filter(|c| c.starts_with("batch")).collect();
    assert_eq!(
        batches,
        [
            &format!("batch {}", crate::pics::BATCH),
            &"batch 3".to_owned()
        ],
        "{calls:?}"
    );
    // The first batch kept 4 of the 9 it knows; the 5 lost and the unknown one were asked alone.
    let ones = calls.iter().filter(|c| c.starts_with("one")).count();
    assert_eq!(ones, crate::pics::BATCH - 4, "{calls:?}");

    // Cached: no request at all.
    cm.calls.lock().unwrap().clear();
    let again = PicsSource::app_infos(&b, &[1, 2, 3], None).await;
    assert!(again.iter().all(|(_, r)| r.is_ok()));
    assert!(cm.calls.lock().unwrap().is_empty());

    // A failed batch fails its own apps only; cancellation stops at once.
    let failing = SteamroomBackend::new(
        Arc::new(BatchCm {
            known: ids.clone(),
            keep: 100,
            fail: Some(CoreError::internal("the CM went away")),
            calls: Mutex::new(Vec::new()),
        }),
        Arc::new(FakeCdn::default()),
    );
    let got = PicsSource::app_infos(&failing, &ids, None).await;
    assert!(
        got.iter()
            .all(|(_, r)| r.as_ref().is_err_and(|e| e.kind == ErrorKind::Internal))
    );
    let cancel_cm = Arc::new(BatchCm {
        known: ids.clone(),
        keep: 100,
        fail: Some(CoreError::cancelled()),
        calls: Mutex::new(Vec::new()),
    });
    let cancelled = SteamroomBackend::new(cancel_cm.clone(), Arc::new(FakeCdn::default()));
    let got = PicsSource::app_infos(&cancelled, &ids, None).await;
    assert!(
        got.iter()
            .take(crate::pics::BATCH)
            .all(|(_, r)| r.as_ref().is_err_and(CoreError::is_cancellation))
    );
    assert_eq!(cancel_cm.calls.lock().unwrap().len(), 1, "no second batch");
}

/// A CM that answers one app at a time, so `CmApi::app_infos` is the trait's default.
struct OneAtATime {
    known: Vec<u32>,
    fail: Option<u32>,
}

#[async_trait]
impl CmApi for OneAtATime {
    async fn app_info(&self, appid: u32) -> Result<Vec<u8>, CoreError> {
        if self.fail == Some(appid) {
            return Err(CoreError::internal("the CM went away"));
        }
        if self.known.contains(&appid) {
            Ok(any_appinfo(appid))
        } else {
            Err(CoreError::not_found(format!("no app {appid}")))
        }
    }
    async fn depot_key(&self, _appid: u32, _depot: u32) -> Result<Option<DepotKey>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn manifest_request_code(
        &self,
        _appid: u32,
        _depot: u32,
        _gid: u64,
        _branch: &str,
    ) -> Result<u64, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn cdn_servers(&self) -> Result<Vec<CdnServer>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn owned_games(&self, _steam_id: &SteamId) -> Result<Vec<OwnedApp>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
}

/// `CmApi::app_infos`' default: one request per app; an app the CM does not know is left out of
/// the answer, any other failure fails the batch.
#[tokio::test]
async fn download_steamroom_backend_cm_default_batch_skips_unknown_apps() {
    let cm = OneAtATime {
        known: vec![1, 3],
        fail: None,
    };
    let got = cm.app_infos(&[1, 2, 3]).await.unwrap();
    assert_eq!(got.iter().map(|(a, _)| *a).collect::<Vec<_>>(), [1, 3]);
    let failing = OneAtATime {
        known: vec![1, 3],
        fail: Some(3),
    };
    assert_eq!(
        failing.app_infos(&[1, 2, 3]).await.unwrap_err().kind,
        ErrorKind::Internal
    );
}

// ---- the pre-pass and cancellation ----------------------------------------------------------

/// A manifest entry for `content` with its SHA-1 (no chunks: the pre-pass never reads them).
fn entry(name: &str, content: &[u8]) -> SrFile {
    let mut f = SrFile::new(name.into(), content.len() as u64);
    f.sha_content = Some(Sha1Hash::compute(content).0);
    f
}

fn dir_entry(name: &str) -> SrFile {
    let mut d = SrFile::new(name.into(), 0);
    d.flags = DepotFileFlags::DIRECTORY.bits();
    d
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

fn chmod(p: &Path, m: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
}

/// [`prepass::check`] with a fresh token: the verdicts, the bytes found right, the bytes read.
fn check(files: &[SrFile], dest: &Path) -> (prepass::Checked, u64, u64) {
    let mut right = 0u64;
    let read = AtomicU64::new(0);
    let c = prepass::check(
        files,
        dest,
        &CancellationToken::new(),
        &mut |n| right += n,
        &|n| {
            read.fetch_add(n, Ordering::Relaxed);
        },
    )
    .unwrap();
    (c, right, read.load(Ordering::Relaxed))
}

#[test]
fn download_steamroom_prepass_decides_each_entry_without_following_links() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("game");
    let outside = tmp.path().join("elsewhere");
    std::fs::create_dir_all(dest.join("data")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let w = |rel: &str, b: &[u8]| std::fs::write(dest.join(rel), b).unwrap();
    w("Game.exe", GAME_EXE);
    w("data/level.pak", b"level data, level data, level dat!");
    w("short.dat", b"short");
    w("nosha.dat", b"no sha");
    w("empty.cfg", b"");
    w("notempty.cfg", b"x");
    w("run.sh", b"#!/bin/sh");
    w("plain.txt", b"plain");
    chmod(&dest.join("run.sh"), 0o644);
    chmod(&dest.join("plain.txt"), 0o755);
    // A link where a file should be, and a linked folder, both to the right bytes elsewhere.
    std::fs::write(outside.join("linked.pak"), DATA_PAK).unwrap();
    std::os::unix::fs::symlink(outside.join("linked.pak"), dest.join("linked.pak")).unwrap();
    std::fs::create_dir_all(outside.join("dir")).unwrap();
    std::fs::write(outside.join("dir/x.pak"), DATA_PAK).unwrap();
    std::os::unix::fs::symlink(outside.join("dir"), dest.join("through")).unwrap();

    let mut nosha = SrFile::new("nosha.dat".into(), 6);
    nosha.sha_content = Some([0; 20]);
    let mut link = SrFile::new("save".into(), 0);
    link.flags = DepotFileFlags::SYMLINK.bits();
    link.link_target = Some("data".into());
    let mut run = entry("run.sh", b"#!/bin/sh");
    run.flags = DepotFileFlags::EXECUTABLE.bits();
    let files = vec![
        entry("Game.exe", GAME_EXE),             // 0 right
        dir_entry("data\\"),                     // 1 right
        entry("data\\level.pak", DATA_PAK),      // 2 same size, other bytes
        entry("short.dat", b"longer than that"), // 3 other size
        entry("missing.dat", b"gone"),           // 4 missing
        nosha,                                   // 5 no SHA-1
        dir_entry("saves"),                      // 6 missing directory
        SrFile::new("empty.cfg".into(), 0),      // 7 right (empty)
        SrFile::new("notempty.cfg".into(), 0),   // 8 not empty
        link,                                    // 9 a link entry
        entry("linked.pak", DATA_PAK),           // 10 is a symlink
        entry("through\\x.pak", DATA_PAK),       // 11 passes a symlink
        run,                                     // 12 right, wants +x
        entry("plain.txt", b"plain"),            // 13 right, wants no x
        entry("nodir\\a.dat", b"a"),             // 14 its folder is missing
    ];
    let (c, right, read) = check(&files, &dest);
    assert_eq!(c.redo, [2, 3, 4, 5, 6, 8, 9, 10, 11, 14]);
    assert!(
        c.linked,
        "a linked path is left to steamroom-client's own check"
    );
    let size = |i: usize| files[i].size;
    assert_eq!(right, size(0) + size(12) + size(13));
    // Read: the right files and level.pak (same size); nothing through a link, nothing of the
    // wrong size.
    assert_eq!(read, size(0) + size(2) + size(12) + size(13));
    assert_eq!(
        c.exec,
        [(dest.join("run.sh"), true), (dest.join("plain.txt"), false)]
    );
    // The pass wrote nothing.
    assert_eq!(mode(&dest.join("run.sh")), 0o644);
    assert!(!dest.join("saves").exists());

    prepass::fix_exec(&c.exec, &CancellationToken::new()).unwrap();
    assert_eq!(mode(&dest.join("run.sh")), 0o755);
    assert_eq!(mode(&dest.join("plain.txt")), 0o644);

    // Without the linked entries nothing needs steamroom-client's own check.
    let (c, _, _) = check(&files[..10], &dest);
    assert!(!c.linked);
}

#[test]
fn download_steamroom_prepass_refuses_paths_out_of_the_install_folder() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["\\etc\\passwd", "data\\..\\..\\x", ""] {
        let e = prepass::check(
            &[entry("Game.exe", GAME_EXE), entry(name, b"x")],
            tmp.path(),
            &CancellationToken::new(),
            &mut |_| {},
            &|_| {},
        )
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Integrity, "{name:?}");
    }
}

#[test]
fn download_steamroom_prepass_stops_within_one_read_of_a_cancel() {
    let tmp = tempfile::tempdir().unwrap();
    let big: Vec<u8> = (0..3 * prepass::READ_BUFFER + 17)
        .map(|i| (i % 251) as u8)
        .collect();
    std::fs::write(tmp.path().join("big.pak"), &big).unwrap();
    let files = [entry("big.pak", &big)];
    let (c, right, read) = check(&files, tmp.path());
    assert!(c.redo.is_empty());
    assert_eq!((right, read), (big.len() as u64, big.len() as u64));

    // A cancel during the first read of a 3 MiB file: no second read.
    let cancel = CancellationToken::new();
    let reads = AtomicU64::new(0);
    let mut right = 0u64;
    let e = prepass::check(&files, tmp.path(), &cancel, &mut |n| right += n, &|_| {
        reads.fetch_add(1, Ordering::Relaxed);
        cancel.cancel();
    })
    .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert_eq!(right, 0);
    // Cancelled before: nothing is read.
    let e = prepass::check(&files, tmp.path(), &cancel, &mut |_| {}, &|_| {
        panic!("read after a cancel")
    })
    .unwrap_err();
    assert!(e.is_cancellation());
    assert!(prepass::fix_exec(&[(tmp.path().join("big.pak"), true)], &cancel).is_err());
    assert_eq!(mode(&tmp.path().join("big.pak")) & 0o111, 0);
}

#[test]
fn download_steamroom_prepass_a_file_longer_than_the_manifest_is_not_right() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("big.pak");
    let big: Vec<u8> = (0..2 * prepass::READ_BUFFER + 5)
        .map(|i| (i % 251) as u8)
        .collect();
    let files = [entry("big.pak", &big)];
    let longer = |extra: &[u8]| {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut f, extra).unwrap();
    };

    // The manifest's bytes, then more: longer from the start.
    std::fs::write(&path, &big).unwrap();
    longer(b"tail");
    let (c, right, read) = check(&files, tmp.path());
    assert_eq!((c.redo, right, read), (vec![0], 0, 0));

    // It grows while it is hashed (after the first read): all `size` bytes are the manifest's
    // and hash to its SHA-1, but the file does not end there.
    std::fs::write(&path, &big).unwrap();
    let (mut right, reads, read) = (0u64, AtomicU64::new(0), AtomicU64::new(0));
    let c = prepass::check(
        &files,
        tmp.path(),
        &CancellationToken::new(),
        &mut |n| right += n,
        &|n| {
            if reads.fetch_add(1, Ordering::Relaxed) == 0 {
                longer(b"x");
            }
            read.fetch_add(n, Ordering::Relaxed);
        },
    )
    .unwrap();
    assert_eq!(c.redo, [0], "a file that grew is left to steamroom-client");
    assert_eq!(right, 0);
    assert_eq!(read.load(Ordering::Relaxed), big.len() as u64);
    assert_eq!(reads.load(Ordering::Relaxed), 3);

    // The same bytes and no more: right.
    std::fs::write(&path, &big).unwrap();
    let (c, right, _) = check(&files, tmp.path());
    assert!(c.redo.is_empty());
    assert_eq!(right, big.len() as u64);
}

/// Cancels the job's token at the first `verify` progress past zero.
struct CancelOnProgress(CancellationToken);

impl ProgressObserver for CancelOnProgress {
    fn progress(&self, p: &Progress) {
        if p.phase == "verify" && p.done.0 > 0 {
            self.0.cancel();
        }
    }
    fn step(&self, _step: u16, _of: u16, _label: &str) {}
}

#[tokio::test]
async fn download_steamroom_verify_is_cancelled_promptly_while_hashing() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn::default());
    let names: Vec<String> = (0..40)
        .map(|i| format!("Content\\Paks\\p{i:02}.pak"))
        .collect();
    let bodies: Vec<Vec<u8>> = (0..40u8).map(|i| vec![i; 64]).collect();
    let files: Vec<(&str, Option<&[u8]>)> = names
        .iter()
        .zip(&bodies)
        .map(|(n, b)| (n.as_str(), Some(b.as_slice())))
        .collect();
    cdn.publish(1001, &files);
    let dest = tmp.path().join("common/Test Game");
    let r = SteamroomDownloader::new(Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn.clone(),
    )))
    .install(&request(&dest, vec![]), &JobCx::detached())
    .await
    .unwrap();
    std::fs::remove_dir_all(dest.join(".DepotDownloader")).ok();

    // A slow disk: each read of the pre-pass takes 50 ms, so hashing all 40 files takes 2 s.
    let reads = Arc::new(AtomicU64::new(0));
    let counted = reads.clone();
    let backend = Arc::new(
        SteamroomBackend::new(Arc::new(FakeCm::new(1001)), cdn.clone()).with_read_hook(Arc::new(
            move |_| {
                counted.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(50));
            },
        )),
    );
    let d = SteamroomDownloader::new(backend.clone());
    let cancel = CancellationToken::new();
    let detached = JobCx::detached();
    let cx = JobCx::new(
        cancel.clone(),
        ProgressSink::new(Arc::new(CancelOnProgress(cancel.clone()))),
        detached.events,
    );
    // The runtime's only thread stays free while the pre-pass hashes.
    let ticks = Arc::new(AtomicU64::new(0));
    let ticking = ticks.clone();
    let ticker = tokio::spawn(async move {
        loop {
            ticking.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let started = Instant::now();
    let e = tokio::time::timeout(
        Duration::from_secs(10),
        d.verify(APP, &r.installed_depots, &dest, None, &cx),
    )
    .await
    .expect("the verify ends")
    .unwrap_err();
    let took = started.elapsed();
    ticker.abort();
    assert!(e.is_cancellation(), "{e:?}");
    assert!(took < Duration::from_secs(1), "cancelled after {took:?}");
    assert!(
        ticks.load(Ordering::Relaxed) >= 3,
        "the runtime was blocked"
    );
    // The pre-pass stopped too (it does not hash on in the background), and nothing ran after it.
    let stopped = reads.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(reads.load(Ordering::Relaxed), stopped);
    assert!(stopped < 40, "{stopped} reads");
    assert_eq!(backend.jobs_run(), 0);
    assert!(!dest.join(".DepotDownloader").exists(), "nothing staged");
}

#[tokio::test]
async fn download_steamroom_verify_progress_reaches_the_total_from_the_pre_pass() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(
        1001,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("data", None),
            ("data\\level.pak", Some(DATA_PAK)),
        ],
    );
    let backend = Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn.clone(),
    ));
    let dest = tmp.path().join("dest");
    let r = SteamroomDownloader::new(backend.clone())
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    let sel = SelectedDepot {
        depot: DEPOT,
        manifest: r.installed_depots[0].manifest.clone(),
        size: None,
        dlcappid: None,
    };
    let m = DepotBackend::manifest(&*backend, APP, &sel, "public")
        .await
        .unwrap()
        .unwrap();
    let done = AtomicU64::new(0);
    let f = backend
        .download(APP, &m, &dest, &JobCx::detached(), &|n| {
            done.fetch_add(n, Ordering::Relaxed);
        })
        .await
        .unwrap();
    assert_eq!(f, Fetched::default());
    assert_eq!(done.load(Ordering::Relaxed), m.total_size());
    assert_eq!(
        backend.jobs_run(),
        1,
        "only the install ran steamroom-client"
    );
}

#[tokio::test]
async fn download_steamroom_verify_keeps_empty_files_directories_and_executable_bits() {
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(
        1001,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("saves", None),
            ("empty.cfg", Some(b"")),
            ("data\\level.pak", Some(DATA_PAK)),
        ],
    );
    {
        let mut m = cdn.manifests.lock().unwrap();
        let man = m.get_mut(&(DEPOT, 1001)).unwrap();
        man.files[0].flags = DepotFileFlags::EXECUTABLE.bits();
    }
    let backend = Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn.clone(),
    ));
    let d = SteamroomDownloader::new(backend.clone());
    let dest = tmp.path().join("dest");
    let r = d
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    let depots = r.installed_depots;
    assert_eq!(mode(&dest.join("Game.exe")) & 0o111, 0o111);
    assert!(dest.join("saves").is_dir());
    assert_eq!(std::fs::read(dest.join("empty.cfg")).unwrap(), b"");
    assert_eq!(backend.jobs_run(), 1);

    // The executable bits drifted: the pre-pass sets them back without steamroom-client.
    chmod(&dest.join("Game.exe"), 0o644);
    chmod(&dest.join("data/level.pak"), 0o755);
    let fetched = cdn.fetched().len();
    let ok = d
        .verify(APP, &depots, &dest, None, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!((ok.bad_chunks, ok.refetched), (0, 0));
    assert_eq!(backend.jobs_run(), 1);
    assert_eq!(mode(&dest.join("Game.exe")), 0o755);
    assert_eq!(mode(&dest.join("data/level.pak")), 0o644);

    // A missing directory, a missing empty file and a non-empty one are made again; nothing is
    // fetched for them.
    std::fs::remove_dir(dest.join("saves")).unwrap();
    std::fs::remove_file(dest.join("empty.cfg")).unwrap();
    d.verify(APP, &depots, &dest, None, &JobCx::detached())
        .await
        .unwrap();
    assert!(dest.join("saves").is_dir());
    assert_eq!(std::fs::read(dest.join("empty.cfg")).unwrap(), b"");
    std::fs::write(dest.join("empty.cfg"), b"junk").unwrap();
    d.verify(APP, &depots, &dest, None, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(std::fs::read(dest.join("empty.cfg")).unwrap(), b"");
    assert_eq!(cdn.fetched().len(), fetched);
    assert_eq!(backend.jobs_run(), 3);
}

#[tokio::test]
async fn download_steamroom_verify_reads_a_linked_file_through_steamroom_client_only() {
    // A game folder that keeps its big files on another disk through a symlink: the pre-pass
    // does not follow it, and steamroom-client's own verify mode checks it as it always has
    // (the right bytes there are kept, nothing is fetched).
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn::default());
    cdn.publish(
        1001,
        &[
            ("Game.exe", Some(GAME_EXE)),
            ("data\\level.pak", Some(DATA_PAK)),
        ],
    );
    let backend = Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn.clone(),
    ));
    let d = SteamroomDownloader::new(backend.clone());
    let dest = tmp.path().join("dest");
    let r = d
        .install(&request(&dest, vec![]), &JobCx::detached())
        .await
        .unwrap();
    let away = tmp.path().join("external/data");
    std::fs::create_dir_all(tmp.path().join("external")).unwrap();
    std::fs::rename(dest.join("data"), &away).unwrap();
    std::os::unix::fs::symlink(&away, dest.join("data")).unwrap();
    let fetched = cdn.fetched().len();
    let ok = d
        .verify(APP, &r.installed_depots, &dest, None, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!((ok.bad_chunks, ok.refetched), (0, 0));
    assert_eq!(cdn.fetched().len(), fetched);
    assert_eq!(
        backend.jobs_run(),
        2,
        "the linked file went to steamroom-client"
    );
    assert!(
        std::fs::symlink_metadata(dest.join("data"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(away.join("level.pak")).unwrap(), DATA_PAK);
}

#[tokio::test]
async fn download_steamroom_backend_cancel_stops_the_fetches_steamroom_already_started() {
    // steamroom-client spawns every chunk fetch of a file as a task of its own; dropping the job
    // at a cancel does not stop them, the fetcher does.
    let tmp = tempfile::tempdir().unwrap();
    let cdn = Arc::new(FakeCdn {
        delay: Some(Duration::from_millis(200)),
        ..FakeCdn::default()
    });
    let big: Vec<u8> = (0..400u32).map(|i| (i % 253) as u8).collect();
    cdn.publish(1001, &[("big.pak", Some(&big))]);
    let d = SteamroomDownloader::new(Arc::new(SteamroomBackend::new(
        Arc::new(FakeCm::new(1001)),
        cdn.clone(),
    )));
    let cancel = CancellationToken::new();
    let detached = JobCx::detached();
    let cx = JobCx::new(cancel.clone(), detached.progress, detached.events);
    let (c, watched) = (cancel.clone(), cdn.clone());
    tokio::spawn(async move {
        // Once the first fetches are in flight (each takes 200 ms).
        while watched.entered.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        c.cancel();
    });
    let e = tokio::time::timeout(
        Duration::from_secs(10),
        d.install(&request(&tmp.path().join("dest"), vec![]), &cx),
    )
    .await
    .expect("cancellation ends the job")
    .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    let at_cancel = cdn.entered.load(Ordering::Relaxed);
    assert!(
        (1..=MAX_DOWNLOADS as u64).contains(&at_cancel),
        "{at_cancel} of 50 chunks asked for"
    );
    // The tasks it left end at once (each holds the fetcher, and so the CDN): no retry back-off.
    let ended = Instant::now();
    while Arc::strong_count(&cdn) > 2 && ended.elapsed() < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(Arc::strong_count(&cdn), 2, "the test's and the backend's");
    assert!(
        ended.elapsed() < Duration::from_secs(1),
        "{:?}",
        ended.elapsed()
    );
    // Well past the next chunks' turn: no request reached the CDN after the cancel.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(cdn.entered.load(Ordering::Relaxed), at_cancel);
    assert!(cdn.fetched().is_empty());
}
