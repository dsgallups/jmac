//! Storage on real volumes (WP-4.10 tasks 11 and 12, M4 exit 9): a 2 GB APFS disk image, made with
//! `hdiutil create -fs APFS -type SPARSE` and attached with `-nobrowse -noautoopen` under the
//! case's run dir (a short path, CCR-3.6-5; no Finder window), and detached by a drop guard.
//!
//! Owner: WP-4.10 (Team Store). `cargo xtask it -- -E 'test(=store_nospace_on_small_volume) |
//! test(=store_external_library_folder)'`, in the orchestrator's Wine queue (kickoff §8, Q1 and
//! Q2): each case holds the dev Wine lock (its `WineCase`) for the whole time its image is
//! attached, because a wineserver that starts meanwhile would give the volume a drive letter
//! (Wine's mountmgr, contract-changes "M3 sitting: host volume letters").
//!
//! - **`store_nospace_on_small_volume`** (no Wine runs): a product core whose data root is on the
//!   image refuses an artifact install with `NoSpace`, both numbers, before writing anything
//!   (2 GB is below the 5 GB reserve); `preflight_at` on the image refuses a Steam bootstrap. Then
//!   the mid-step case, with a 1 MiB reserve (`Store::with_reserve`) and the volume filled until
//!   the install's estimate just fits: the extraction runs out of space for real (ENOSPC), the
//!   install fails as a full disk (`NoSpace`, so its job is `Interrupted`), no staging and no tree
//!   is left, and once the filler is deleted the same install resumes from the kept archive and
//!   verifies clean. Filling the volume grows the sparse image to about 2 GB on the host, so the
//!   case refuses to start with less than [`HOST_NEEDS`] free there.
//! - **`store_external_library_folder`** (Wine, windowed): `library-folder add` on the image, a
//!   DRM-free Steam-shaped title there (an app manifest and `inputtest.exe` under
//!   `SteamLibrary/steamapps/common/`), planned into a prefix of its own whose `d:` is the folder
//!   on the image, and played windowed for 10 s. Detached, the folder is "not connected" and the
//!   title is not planned; attached again, it is connected and planned as before.
#![cfg(feature = "wine-it")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wintomac_core::api::{PlanRequest, PlanTarget, RunReport, RunRequest};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_fetch::{CatalogFile, FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::catalog::{ArchiveFormat, ArchiveSpec, Catalog};
use wtm_model::*;
use wtm_prefix::{drives, layout};
use wtm_runtime::{ArtifactTrees as _, StoreTrees};
use wtm_supervisor::{DevLockPolicy, SessionJournal as _, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

const SIK: &str = "runtime/sikarugir-11.0_1";

/// The size of the disk image (below the 5 GB reserve).
const IMAGE_SIZE: &str = "2g";

/// The deadline of each `hdiutil` call.
const HDIUTIL: Duration = Duration::from_secs(120);

/// The host disk `store_nospace_on_small_volume` needs free before it starts: filling the image's
/// volume grows the sparse image to about 2 GB on the host (it never shrinks), plus the 96 MiB
/// filler, and a failed run keeps both under the case dir (`$DEV/it/<run>`).
const HOST_NEEDS: u64 = 3 << 30;

fn catalog() -> Catalog {
    wtm_catalog::compiled().unwrap().catalog().clone()
}

fn dev() -> DevArtifacts {
    DevArtifacts::from_env(catalog()).unwrap()
}

/// Starts a case (the dev Wine lock), or returns `None` after [`wtm_it::skipped`].
fn start(name: &str) -> Option<WineCase> {
    match WineCase::start(name, CaseOptions::default()) {
        Ok(c) => Some(c),
        Err(CaseError::Skip(why)) => {
            wtm_it::skipped(&why);
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn hdiutil(args: &[&str]) -> Result<(), String> {
    wtm_sys::spawn::run_tool("/usr/bin/hdiutil", args, HDIUTIL)
        .map(|_| ())
        .map_err(|e| format!("hdiutil {}: {e}", args.first().copied().unwrap_or("")))
}

/// A sparse APFS disk image attached under the case's dir; detached when dropped.
struct DiskImage {
    file: PathBuf,
    mount: PathBuf,
    attached: bool,
}

impl DiskImage {
    /// Creates `<dir>/<name>.sparseimage` and attaches it at `<dir>/m`.
    fn new(dir: &Path, name: &str) -> DiskImage {
        let file = dir.join(format!("{name}.sparseimage"));
        let mount = dir.join("m");
        std::fs::create_dir_all(&mount).unwrap();
        hdiutil(&[
            "create",
            "-quiet",
            "-size",
            IMAGE_SIZE,
            "-fs",
            "APFS",
            "-type",
            "SPARSE",
            "-volname",
            name,
            file.to_str().unwrap(),
        ])
        .unwrap();
        let mut img = DiskImage {
            file,
            mount,
            attached: false,
        };
        img.attach();
        img
    }

    fn attach(&mut self) {
        hdiutil(&[
            "attach",
            "-quiet",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
            self.mount.to_str().unwrap(),
            self.file.to_str().unwrap(),
        ])
        .unwrap();
        self.attached = true;
        let v = wtm_sys::diskspace::volume(&self.mount).unwrap();
        assert_eq!(v.mount_point, self.mount, "the image is mounted there");
        assert!(v.is_apfs(), "{v:?}");
    }

    fn detach(&mut self) {
        if self.attached {
            let mount = self.mount.to_str().unwrap().to_owned();
            if let Err(e) = hdiutil(&["detach", "-quiet", &mount])
                .or_else(|_| hdiutil(&["detach", "-quiet", "-force", &mount]))
            {
                eprintln!("store_volume: {e}");
            }
            self.attached = false;
        }
    }

    fn free(&self) -> u64 {
        wtm_sys::diskspace::available_bytes(&self.mount).unwrap()
    }
}

impl Drop for DiskImage {
    fn drop(&mut self) {
        self.detach();
    }
}

/// A growth of the fill writes this much past its aim and then shrinks back by it.
const PAGE: u64 = 4096;

/// Grows or shrinks the file `path` until the volume's free space is between `lo` and `hi`, and
/// returns it. Each correction aims at the middle of the window and is read back only once the
/// free count has stopped moving ([`steady_free`]).
///
/// Measured on a fresh 2 GB sparse APFS image (2026-11-09, ATTENDED_QUEUE Results): APFS
/// allocates a growing file past its end (a 1.95 GB write took 15.6 MB more than it wrote, and
/// the next 10 MB went into that allocation for nothing) and gives the excess back only when the
/// file shrinks, never on fsync, close or a same-size `set_len`; the count does not drift over
/// time. So a growth writes one page past its aim and shrinks back by it, which frees the excess,
/// and a shrink alone frees exactly what it cuts: each correction lands within 8 KB of its aim.
/// An open-loop fill that only wrote overshot by up to 16 MB, more than the window's half-width
/// (about 7 MB), and corrections from there never settled.
fn fill_between(path: &Path, volume: &Path, lo: u64, hi: u64) -> u64 {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let target = lo + (hi - lo) / 2;
    let chunk = vec![0u8; 8 << 20];
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let free = steady_free(volume, deadline);
        if (lo..=hi).contains(&free) {
            return free;
        }
        assert!(
            Instant::now() < deadline,
            "the volume did not settle between {lo} and {hi} bytes free: {free}"
        );
        eprintln!("store_volume: fill: {free} bytes free, aiming at {target}");
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)
            .unwrap();
        let len = f.metadata().unwrap().len();
        if free > hi {
            // Write at the end (never at a cursor a shrink left past it), then shrink by a page.
            f.seek(SeekFrom::End(0)).unwrap();
            let mut more = free - target + PAGE;
            while more > 0 {
                let n = usize::try_from(more.min(chunk.len() as u64)).unwrap();
                f.write_all(&chunk[..n]).unwrap();
                more -= n as u64;
            }
            f.set_len(len + (free - target)).unwrap();
        } else {
            f.set_len(len - (target - free).min(len)).unwrap();
        }
        f.sync_all().unwrap();
    }
}

/// The volume's free count once three readings 500 ms apart agree to within 64 KB (APFS's own
/// metadata moves it by 4-8 KB just after a write; the window's margins are 2 MiB).
fn steady_free(volume: &Path, deadline: Instant) -> u64 {
    let read = || wtm_sys::diskspace::available_bytes(volume).unwrap();
    let mut last = read();
    let mut same = 0;
    while same < 3 {
        std::thread::sleep(Duration::from_millis(500));
        let now = read();
        same = if now.abs_diff(last) <= 64 << 10 {
            same + 1
        } else {
            0
        };
        last = now;
        assert!(
            Instant::now() < deadline,
            "the volume's free count kept moving: {last} bytes"
        );
    }
    last
}

/// `n` incompressible bytes.
fn noise(n: usize) -> Vec<u8> {
    let mut x: u32 = 0x9e37_79b9;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect()
}

/// A single-file component whose catalog entry understates its size: the pre-scan allows 1.5 ×
/// `unpacked_size`, and the estimate counts 1.2 ×, so the preflight passes on a volume the
/// extraction then fills.
fn filler_spec(bytes: &[u8]) -> InstallSpec {
    let sha256 = wtm_store::tree::sha256_bytes(bytes);
    let size = bytes.len() as u64;
    InstallSpec {
        artifact: ArtifactRef {
            id: ArtifactId::new("component/wtm-it-filler-1").unwrap(),
            version: "1".into(),
            sha256,
        },
        archive: ArchiveSpec {
            format: ArchiveFormat::File,
            size,
            unpacked_size: Some(size * 2 / 3 + 4096),
            sha256,
            urls: vec!["https://example.invalid/filler.bin".into()],
            verification: Verification::Tofu,
            first_seen: None,
        },
        provenance: Provenance {
            urls: vec!["https://example.invalid/filler.bin".into()],
            verification: Verification::Tofu,
            first_seen: None,
            licence: "CC0-1.0".into(),
            source: SourceStatus::Missing {
                note: "test data".into(),
            },
            redistributable: false,
        },
        file: CatalogFile::Components,
        unix_arch: None,
        entry: None,
        onboarding: false,
        user_fetched: false,
        min_macos: None,
        catalog_rev: None,
        required: Vec::new(),
        macho: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_nospace_on_small_volume() {
    let Some(case) = start("store_nospace_on_small_volume") else {
        return;
    };
    let host = wtm_sys::diskspace::available_bytes(case.dir()).unwrap();
    assert!(
        host >= HOST_NEEDS,
        "the case needs {HOST_NEEDS} bytes free on the host (the image grows to about 2 GB); \
         {host} are"
    );
    let mut img = DiskImage::new(case.dir(), "wtm-nospace");

    // 1. Refused before writing: the product core on a data root on the image (5 GB reserve).
    let data = img.mount.join("data");
    let core = Core::new(CoreConfig::at(&data));
    let job = core
        .artifact_install(ArtifactId::new(SIK).unwrap(), false)
        .await
        .unwrap()
        .job;
    let e = core.job_wait(job).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoSpace, "{e:?}");
    let space = e.space.expect("both numbers are shown");
    assert!(space.available.0 < space.required.0, "{space:?}");
    let paths = wtm_store::Paths::custom(&data);
    let downloads: Vec<_> = std::fs::read_dir(paths.downloads())
        .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(downloads.is_empty(), "nothing downloaded: {downloads:?}");
    assert!(
        !paths.artifacts().exists() || std::fs::read_dir(paths.artifacts()).unwrap().count() == 0
    );
    let store = wtm_store::Store::open(paths.clone()).unwrap();
    let on_image = UnixPath::new(img.mount.join("Games")).unwrap();
    assert!(matches!(
        store.preflight_at(&on_image, wtm_store::space::STEAM_BOOTSTRAP),
        Err(wtm_store::StoreError::NoSpace { .. })
    ));
    drop(store);

    // 2. ENOSPC mid-step: a 1 MiB reserve, and the volume filled until the estimate just fits.
    let bytes = noise(96 << 20);
    let spec = filler_spec(&bytes);
    let src = case.dir().join("filler.bin");
    std::fs::write(&src, &bytes).unwrap();
    let mid = img.mount.join("mid");
    let reserve = Bytes::from_mib(1);
    let store = Arc::new(
        wtm_store::Store::open(wtm_store::Paths::custom(&mid))
            .unwrap()
            .with_reserve(reserve),
    );
    // The preflight needs `estimate + reserve`; the archive's clone plus the extracted file need
    // twice the archive's size (192 MiB). Between the two, with a little room on each side, the
    // preflight passes and the extraction runs out of space.
    let lo = spec.estimate().0 + reserve.0 + (2 << 20);
    let hi = 2 * spec.archive.size - (2 << 20);
    let settled = fill_between(&img.mount.join("ballast"), &img.mount, lo, hi);
    eprintln!(
        "store_volume: {settled} bytes free for an estimate of {} (the preflight needs {})",
        spec.estimate().0,
        spec.estimate().0 + reserve.0
    );
    let inst = Installer::new(
        store.clone(),
        Fetcher::new(FetchOptions::default()).unwrap(),
    );
    let mut req = InstallRequest::new(&spec);
    req.adopt = Some(&src);
    let err = inst.install(req, &JobCx::detached()).await.unwrap_err();
    eprintln!("store_volume: mid-step error: {err}");
    assert!(
        !matches!(
            err,
            wtm_fetch::FetchError::Store(wtm_store::StoreError::NoSpace { .. })
        ),
        "the preflight refused, so no write ran out of space: {err:?}"
    );
    assert!(err.is_disk_full(), "a real full disk mid-step: {err}");
    assert_eq!(CoreError::from(err).kind, ErrorKind::NoSpace);
    assert_eq!(store.staging_entries().unwrap(), 0, "no staging left");
    assert!(store.installed_build(&spec.artifact).unwrap().is_none());
    // The verified archive outlives the failed extraction: whole, at its cache path.
    let archive = wtm_store::Paths::custom(&mid).download_archive(&spec.sha256().to_hex());
    let kept = std::fs::metadata(&archive)
        .unwrap_or_else(|e| panic!("the archive is kept at {}: {e}", archive.display()));
    assert!(kept.is_file(), "{}", archive.display());
    assert_eq!(kept.len(), spec.archive.size, "the kept archive is whole");

    // Space back: the same install resumes from the kept archive and verifies clean. The
    // request still names the adopted source (as a resumed job does), so the archive's inode
    // shows the resume used the kept file and did not clone the source again.
    std::fs::remove_file(img.mount.join("ballast")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while img.free() < hi * 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut req = InstallRequest::new(&spec);
    req.adopt = Some(&src);
    let o = inst.install(req, &JobCx::detached()).await.unwrap();
    assert!(!o.already_installed);
    assert_eq!(o.fetched, Bytes::ZERO, "nothing downloaded");
    {
        use std::os::unix::fs::MetadataExt as _;
        let after = std::fs::metadata(&archive)
            .unwrap_or_else(|e| panic!("the archive is still cached: {e}"));
        assert_eq!(
            (after.dev(), after.ino()),
            (kept.dev(), kept.ino()),
            "the resume read the kept archive, not a fresh clone of the source"
        );
    }
    assert!(store.verify(&spec.artifact, &|| false).unwrap().is_empty());
    eprintln!(
        "store_volume: resumed from the kept archive ({} bytes, same inode), installed and \
         verified clean",
        kept.len()
    );
    drop(inst);
    drop(store);
    drop(core);

    img.detach();
    case.finish().unwrap();
}

// ---- store_external_library_folder -------------------------------------------------------------

/// WP-1.2's suite store (shared with `prefix_wine.rs` and `prefix_scoped.rs`).
fn cache_data(d: &DevArtifacts) -> PathBuf {
    d.dev_dir().join("it/cache/wp12")
}

/// The committed store tree of `a`: `$DEV/home`'s, else the suite store's.
fn committed(d: &DevArtifacts, a: &ArtifactRef) -> Option<PathBuf> {
    [d.dev_dir().join("home"), cache_data(d)]
        .iter()
        .find_map(|data| StoreTrees::new(data).root(a))
        .map(|p| p.as_path().to_path_buf())
}

/// Installs the onboarding artifacts no store under `$DEV` has into the suite store, from their
/// `$DEV/downloads` archives (no download).
async fn ensure_installed(d: &DevArtifacts) -> Result<(), String> {
    let c = catalog();
    let mut missing = Vec::new();
    for id in c.onboarding_set() {
        let a = c.artifact_ref(&id).ok_or(format!("{id}"))?;
        if committed(d, &a).is_none() {
            missing.push(InstallSpec::from_catalog(&c, &id).ok_or(format!("{id}"))?);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let store = wtm_store::Store::open(wtm_store::Paths::custom(cache_data(d)))
        .map_err(|e| e.to_string())?;
    let inst = Installer::new(
        Arc::new(store),
        Fetcher::new(FetchOptions::default()).map_err(|e| e.to_string())?,
    );
    for spec in &missing {
        let archive = d
            .archive(spec.id())
            .map_err(|e| format!("{}: {e}", spec.id()))?;
        let mut req = InstallRequest::new(spec);
        req.adopt = Some(&archive);
        inst.install(req, &JobCx::detached())
            .await
            .map_err(|e| format!("install {}: {e:?}", spec.id()))?;
    }
    Ok(())
}

/// The case's product data root: every onboarding artifact linked at its store root.
fn product_data(case: &mut WineCase, d: &DevArtifacts) -> PathBuf {
    let c = catalog();
    let data = case.dir().join("data");
    for id in c.onboarding_set() {
        let a = c.artifact_ref(&id).unwrap();
        let tree = committed(d, &a).unwrap_or_else(|| panic!("{id} is installed"));
        let at = fixtures::artifact_root(&data, &a);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if a.id.kind() == ArtifactKind::Runtime {
            case.sweep_runtime(&tree);
        }
        std::os::unix::fs::symlink(&tree, &at).unwrap();
    }
    data
}

fn supervisor_on(case: &WineCase, data: &Path) -> Supervisor {
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    Supervisor::new(
        SupervisorConfig::new(
            fixtures::current_session().unwrap(),
            data,
            &case.dir().join("logs"),
            catalog().signatures.clone(),
        )
        .with_lock(lock),
    )
}

async fn drain(sup: &Supervisor) {
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(report.is_clean(), "{report:?}");
}

/// Removes the per-game shims the product registered (LaunchServices).
fn remove_shims(data: &Path) {
    let shims = data.join("shims");
    let writer = wtm_shim::ShimWriter::new(&shims);
    if let Ok(rd) = std::fs::read_dir(&shims) {
        for b in rd.flatten() {
            if b.path().extension().is_some_and(|e| e == "app") {
                let _ = writer.remove(&b.path());
            }
        }
    }
}

/// A DRM-free title in the library folder `steamapps`: `inputtest.exe` and its app manifest.
fn put_title(steamapps: &Path, appid: u32, name: &str) -> PathBuf {
    let folder = steamapps.join("common").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let exe =
        wtm_it::testapp("inputtest.exe").unwrap_or_else(|e| panic!("{e} (cargo xtask testapps)"));
    std::fs::copy(&exe, folder.join("game.exe")).unwrap();
    wtm_steam::acf::AppManifest {
        appid,
        name: name.to_owned(),
        state_flags: 4,
        installdir: name.to_owned(),
        last_updated: wtm_prefix::hive::now_secs(),
        size_on_disk: 1,
        buildid: 1,
        last_owner: "0".to_owned(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".to_owned(),
    }
    .write_to(steamapps)
    .unwrap();
    folder
}

async fn plan_prefix(core: &Core, id: &GameId) -> Result<PrefixId, CoreError> {
    let plan = core
        .plan(PlanRequest {
            target: PlanTarget::Game(id.clone()),
            renderer: None,
        })
        .await?;
    plan.prefix
        .ok_or_else(|| CoreError::internal("a plan names its prefix"))
}

async fn play(
    core: &Core,
    sup: &Supervisor,
    case: &mut WineCase,
    id: &GameId,
    timeout_s: u32,
) -> RunReport {
    let started = core
        .run(RunRequest {
            target: PlanTarget::Game(id.clone()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(timeout_s),
            args: [
                "--seconds",
                "60",
                "--width",
                "320",
                "--height",
                "240",
                "--quiet-mouse",
            ]
            .map(str::to_owned)
            .to_vec(),
        })
        .await
        .unwrap_or_else(|e| panic!("run {id}: {e:?}"));
    let report = tokio::time::timeout(
        Duration::from_secs(u64::from(timeout_s) + 90),
        core.session_wait(started.session.clone()),
    )
    .await
    .expect("the session ended in time")
    .expect("session_wait");
    if let Some(l) = sup
        .journal()
        .get(&report.session)
        .ok()
        .flatten()
        .and_then(|r| r.leader)
    {
        case.record_pid(u32::try_from(l.pid).unwrap_or(0));
    }
    report
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn store_external_library_folder() {
    const APPID: u32 = 4_100_001;
    const NAME: &str = "WTM External Title";
    let d = dev();
    ensure_installed(&d).await.unwrap();
    let Some(mut case) = start("store_external_library_folder") else {
        return;
    };
    let data = product_data(&mut case, &d);
    let mut img = DiskImage::new(case.dir(), "wtm-games");
    let sup = supervisor_on(&case, &data);
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );

    // The folder on the image, and a DRM-free title in it.
    let games = img.mount.join("Games");
    std::fs::create_dir_all(&games).unwrap();
    let f = core
        .library_folder_add(games.display().to_string())
        .await
        .unwrap();
    assert_eq!((f.id.as_str(), f.drive.as_char()), ("lf-2", 't'));
    assert!(f.connected && f.free.is_some());
    let install = put_title(&games.join("SteamLibrary/steamapps"), APPID, NAME);
    let id = GameId::steam(APPID);

    // Planned into a prefix of its own, `d:` on the image; played windowed.
    let prefix = plan_prefix(&core, &id).await.unwrap();
    assert_eq!(
        prefix.kind(),
        PrefixIdKind::Game,
        "a DRM-free title: {prefix}"
    );
    let report = play(&core, &sup, &mut case, &id, 10).await;
    assert_eq!(report.outcome, Outcome::StoppedByUser, "{report:?}");
    let pfx = layout::prefix_dir(&data, &prefix).join(layout::PFX);
    assert_eq!(
        drives::target(&pfx, DriveLetter::D).as_deref(),
        Some(install.as_path())
    );
    drain(&sup).await;

    // Detached: "drive not connected", and the title is not planned.
    img.detach();
    let list = core.library_folders_list().await.unwrap();
    assert!(!list[1].connected && list[1].free.is_none(), "{list:?}");
    assert!(plan_prefix(&core, &id).await.is_err());

    // Attached again: connected, and planned as before.
    img.attach();
    let list = core.library_folders_list().await.unwrap();
    assert!(list[1].connected, "{list:?}");
    assert_eq!(plan_prefix(&core, &id).await.unwrap(), prefix);

    remove_shims(&data);
    if let Ok(p) = layout::load(&layout::prefix_dir(&data, &prefix)) {
        let rt = fixtures::installed_runtime(&catalog(), SIK, &|r| {
            Some(fixtures::artifact_root(&data, r))
        })
        .unwrap();
        case.wine_prefix(&p, &rt, &fixtures::current_session().unwrap());
    }
    drain(&sup).await;
    drop(core);
    img.detach();
    case.finish().unwrap();
}
