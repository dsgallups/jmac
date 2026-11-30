use super::*;
use crate::download::FetchOptions;
use crate::import::import_local;
use crate::spec::CatalogFile;
use crate::testserver::{Route, TestServer};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::sync::atomic::{AtomicU32, Ordering};
use wtm_model::catalog::ArchiveSpec;
use wtm_model::{
    ArtifactId, ArtifactRef, CancellationToken, CatalogRev, CpuArch, JobKind, JobState, Provenance,
    RelPath, SourceStatus, Verification,
};
use wtm_store::Paths;

const MACHO_X64: &[u8] = b"\xcf\xfa\xed\xfe\x07\x00\x00\x01 fake loader";
const MACHO_ARM: &[u8] = b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01 fake loader";

/// A tar.gz with a runtime-shaped tree.
fn runtime_tgz(loader: &[u8]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut add = |path: &str, mode: u32, data: &[u8]| {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        h.set_cksum();
        b.append_data(&mut h, path, data).unwrap();
    };
    add("wswine.bundle/bin/wineserver", 0o755, MACHO_X64);
    add("wswine.bundle/lib/wine/x86_64-unix/wine", 0o755, loader);
    add(
        "wswine.bundle/lib/wine/x86_64-unix/ntdll.so",
        0o644,
        MACHO_X64,
    );
    add("wswine.bundle/share/README", 0o644, b"readme");
    let tar = b.into_inner().unwrap();
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut e, &tar).unwrap();
    e.finish().unwrap()
}

fn rel(s: &str) -> RelPath {
    RelPath::new(s).unwrap()
}

fn runtime_spec(bytes: &[u8], urls: Vec<String>) -> InstallSpec {
    let root = rel("wswine.bundle");
    InstallSpec {
        artifact: ArtifactRef {
            id: ArtifactId::new("runtime/sikarugir-11.0_1").unwrap(),
            version: "11.0_1".into(),
            sha256: wtm_store::tree::sha256_bytes(bytes),
        },
        archive: ArchiveSpec {
            format: ArchiveFormat::TarGz,
            size: bytes.len() as u64,
            unpacked_size: Some(200),
            sha256: wtm_store::tree::sha256_bytes(bytes),
            urls: urls.clone(),
            verification: Verification::UpstreamDigest,
            first_seen: None,
        },
        provenance: Provenance {
            urls,
            verification: Verification::UpstreamDigest,
            first_seen: None,
            licence: "LGPL-2.1-or-later".into(),
            source: SourceStatus::Missing {
                note: "test".into(),
            },
            redistributable: false,
        },
        file: CatalogFile::Runtimes,
        unix_arch: Some(CpuArch::X86_64),
        entry: None,
        onboarding: true,
        user_fetched: false,
        min_macos: None,
        catalog_rev: Some(CatalogRev::new("2026-11-02.2").unwrap()),
        required: vec![
            ("bin".into(), root.join(&rel("bin"))),
            (
                "loader".into(),
                root.join(&rel("lib/wine/x86_64-unix/wine")),
            ),
        ],
        macho: vec![
            (
                root.join(&rel("lib/wine/x86_64-unix/wine")),
                CpuArch::X86_64,
            ),
            (root.join(&rel("bin/wineserver")), CpuArch::X86_64),
        ],
    }
}

fn fast() -> FetchOptions {
    FetchOptions {
        attempts_per_url: 2,
        backoff_base: Duration::from_millis(5),
        backoff_max: Duration::from_millis(10),
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(5),
    }
}

struct Env {
    _t: tempfile::TempDir,
    srv: TestServer,
    store: Arc<Store>,
}

fn env() -> Env {
    let t = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Paths::custom(t.path().join("data"))).unwrap());
    Env {
        _t: t,
        srv: TestServer::start().unwrap(),
        store,
    }
}

fn installer(e: &Env) -> Installer {
    Installer::new(e.store.clone(), Fetcher::new(fast()).unwrap())
}

#[derive(Default)]
struct CountingHook(AtomicU32);

#[async_trait]
impl PrepareHook for CountingHook {
    fn name(&self) -> &str {
        "count"
    }
    fn applies(&self, a: &InstalledArtifact) -> bool {
        a.kind == wtm_model::ArtifactKind::Runtime
    }
    async fn prepare(&self, a: &InstalledArtifact, _cx: &JobCx) -> Result<(), CoreError> {
        assert!(
            a.root
                .as_path()
                .join("wswine.bundle/bin/wineserver")
                .exists()
        );
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn a_fresh_install_runs_all_eight_steps_and_a_rerun_only_step_8() {
    let e = env();
    let bytes = runtime_tgz(MACHO_X64);
    e.srv.route("/sik.tar.gz", Route::file(bytes.clone(), "s1"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/sik.tar.gz")]);
    let hook = Arc::new(CountingHook::default());
    let inst = installer(&e).with_hook(hook.clone());
    let job = e
        .store
        .journal_begin(
            &JobKind::InstallArtifact(spec.id().clone()),
            "Install",
            STEPS,
            None,
        )
        .unwrap();
    let mut req = InstallRequest::new(&spec);
    req.journal = Some(&job);
    let o = inst.install(req, &JobCx::detached()).await.unwrap();
    assert!(!o.already_installed && !o.repaired);
    assert_eq!(o.fetched, Bytes(bytes.len() as u64));
    assert_eq!(hook.0.load(Ordering::SeqCst), 1);
    let dir = &o.installed.dir;
    assert!(dir.ends_with(format!(
        "artifacts/runtimes/sikarugir-11.0_1-{}",
        spec.artifact.sha8()
    )));
    assert!(
        wtm_store::fsutil::write_bits(dir).unwrap().is_empty(),
        "read-only tree"
    );
    let mode = |p: &str| fs::symlink_metadata(dir.join(p)).unwrap().mode() & 0o777;
    assert_eq!(mode("wswine.bundle/bin/wineserver"), 0o555);
    assert_eq!(mode("wswine.bundle/share/README"), 0o444);
    let r = &o.installed.receipt;
    assert_eq!(r.source, ReceiptSource::Fetch);
    assert_eq!((r.tree.files, r.archive_size), (4, bytes.len() as u64));
    assert!(
        e.store
            .verify(&spec.artifact, &|| false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(e.store.staging_entries().unwrap(), 0);
    assert!(
        e.store
            .paths()
            .download_archive(&spec.sha256().to_hex())
            .exists(),
        "kept"
    );
    assert_eq!(
        e.store
            .with_db(|db| db.job_completed_steps(job.id))
            .unwrap(),
        [1, 2, 3, 4, 5, 6, 7]
    );
    e.store.journal_finish(job, &JobState::Succeeded).unwrap();

    // Installed already: no request, but step 8 runs again (it repairs a crash after step 7).
    let o = inst
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap();
    assert!(o.already_installed);
    assert_eq!(o.fetched, Bytes::ZERO);
    assert_eq!(hook.0.load(Ordering::SeqCst), 2);
    assert_eq!(e.srv.seen().len(), 1);

    // --refetch downloads the archive again and verifies it; the intact tree stays.
    let mut req = InstallRequest::new(&spec);
    req.refetch = true;
    let o = inst.install(req, &JobCx::detached()).await.unwrap();
    assert_eq!(o.fetched, Bytes(bytes.len() as u64));
    assert!(o.already_installed);
    assert_eq!(e.srv.seen().len(), 2);
}

#[tokio::test]
async fn post_verify_refuses_a_missing_path_or_a_wrong_architecture() {
    let e = env();
    let bytes = runtime_tgz(MACHO_ARM);
    e.srv.route("/arm.tar.gz", Route::file(bytes.clone(), "a"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/arm.tar.gz")]);
    let err = installer(&e)
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, FetchError::Arch { want, found, .. } if want == "x86_64" && found == "arm64"),
        "{err}"
    );
    let mut missing = runtime_spec(&bytes, vec![e.srv.url("/arm.tar.gz")]);
    missing.macho.clear();
    missing
        .required
        .push(("lib_wine".into(), rel("wswine.bundle/lib/nope")));
    let err = installer(&e)
        .install(InstallRequest::new(&missing), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, FetchError::Layout { path, .. } if path == "wswine.bundle/lib/nope"),
        "{err}"
    );
    assert!(e.store.installed().unwrap().is_empty());
    assert_eq!(
        e.store.staging_entries().unwrap(),
        0,
        "a failed step cleans its staging"
    );
}

#[tokio::test]
async fn a_hostile_archive_is_refused_even_with_a_matching_pin() {
    let e = env();
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_gnu();
    h.as_old_mut().name[..9].copy_from_slice(b"../escape");
    h.set_size(1);
    h.set_mode(0o644);
    h.set_cksum();
    b.append(&h, &b"x"[..]).unwrap();
    let tar = b.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, &tar).unwrap();
    let bytes = gz.finish().unwrap();
    e.srv.route("/evil.tar.gz", Route::file(bytes.clone(), "e"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/evil.tar.gz")]);
    let err = installer(&e)
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Hostile { .. }), "{err}");
    assert!(
        !e.store
            .paths()
            .data()
            .parent()
            .unwrap()
            .join("escape")
            .exists()
    );
    assert_eq!(
        e.store.staging_entries().unwrap(),
        0,
        "nothing was extracted"
    );
}

#[tokio::test]
async fn too_little_space_refuses_before_downloading() {
    let t = tempfile::tempdir().unwrap();
    let store = Arc::new(
        Store::open(Paths::custom(t.path().join("data")))
            .unwrap()
            .with_free_space(|_| Ok(1 << 30)),
    );
    let srv = TestServer::start().unwrap();
    let bytes = runtime_tgz(MACHO_X64);
    srv.route("/sik.tar.gz", Route::file(bytes.clone(), "s"));
    let spec = runtime_spec(&bytes, vec![srv.url("/sik.tar.gz")]);
    let err = Installer::new(store, Fetcher::new(fast()).unwrap())
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(err.is_disk_full(), "{err}");
    let ce = CoreError::from(err);
    assert_eq!(ce.kind, wtm_model::ErrorKind::NoSpace);
    assert!(ce.space.is_some(), "both numbers are shown");
    assert!(srv.seen().is_empty());
}

#[tokio::test]
async fn a_broken_tree_is_repaired_from_the_kept_archive() {
    let e = env();
    let bytes = runtime_tgz(MACHO_X64);
    e.srv.route("/sik.tar.gz", Route::file(bytes.clone(), "s"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/sik.tar.gz")]);
    let inst = installer(&e);
    let o = inst
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap();
    let readme = o.installed.dir.join("wswine.bundle/share/README");
    let share = o.installed.dir.join("wswine.bundle/share");
    fs::set_permissions(&share, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&readme, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&readme, b"tampered").unwrap();
    assert!(
        !e.store
            .verify(&spec.artifact, &|| false)
            .unwrap()
            .is_empty()
    );
    let o = inst
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap();
    assert!(o.repaired && !o.already_installed);
    assert_eq!(fs::read(&readme).unwrap(), b"readme");
    assert!(
        e.store
            .verify(&spec.artifact, &|| false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(e.srv.seen().len(), 1, "repaired offline from downloads/");

    // A damaged kept archive is deleted at step 3, and the next install fetches it again.
    let archive = e.store.paths().download_archive(&spec.sha256().to_hex());
    e.store.remove_build(&spec.artifact).unwrap();
    fs::write(&archive, b"rotten").unwrap();
    let err = inst
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Size { .. }), "{err}");
    assert!(!archive.exists());
    inst.install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(e.srv.seen().len(), 2);
}

#[tokio::test]
async fn an_adopted_archive_installs_without_network() {
    let e = env();
    let bytes = runtime_tgz(MACHO_X64);
    let spec = runtime_spec(&bytes, vec![e.srv.url("/never")]);
    let src = e.store.paths().data().join("found.tar.gz");
    fs::write(&src, &bytes).unwrap();
    let mut req = InstallRequest::new(&spec);
    req.adopt = Some(&src);
    let o = installer(&e)
        .install(req, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(o.installed.receipt.source, ReceiptSource::ImportLocal);
    assert!(e.srv.seen().is_empty());
    assert!(src.exists(), "the source is cloned, never moved");
}

#[tokio::test]
async fn cancellation_stops_the_transaction() {
    let e = env();
    let bytes = runtime_tgz(MACHO_X64);
    e.srv.route("/sik.tar.gz", Route::file(bytes.clone(), "s"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/sik.tar.gz")]);
    let cx = JobCx::new(
        CancellationToken::new(),
        wtm_model::ProgressSink::null(),
        Arc::new(wtm_model::NullSink),
    );
    cx.cancel.cancel();
    let err = installer(&e)
        .install(InstallRequest::new(&spec), &cx)
        .await
        .unwrap_err();
    assert!(CoreError::from(err).is_cancellation());
    assert!(e.store.installed().unwrap().is_empty());
}

#[tokio::test]
async fn import_local_adopts_by_sha256() {
    let e = env();
    let rt = runtime_tgz(MACHO_X64);
    let mut onboarding = runtime_spec(&rt, vec![e.srv.url("/never")]);
    onboarding.onboarding = true;
    // An on-demand runtime (not onboarding) and an experimental one: kept in downloads/ only.
    let other = runtime_tgz(b"\xcf\xfa\xed\xfe\x07\x00\x00\x01 other");
    let mut on_demand = runtime_spec(&other, vec![e.srv.url("/never")]);
    on_demand.artifact.id = ArtifactId::new("runtime/dappermint-winecx-gptk-4.8.1").unwrap();
    on_demand.onboarding = false;
    let third = runtime_tgz(b"\xcf\xfa\xed\xfe\x07\x00\x00\x01 third!");
    let mut experimental = runtime_spec(&third, vec![e.srv.url("/never")]);
    experimental.artifact.id = ArtifactId::new("renderer/vkd3d-proton-macos-4.8-x86_64").unwrap();
    experimental.user_fetched = true;
    experimental.required.clear();
    experimental.macho.clear();
    let specs = vec![onboarding.clone(), on_demand.clone(), experimental.clone()];

    let dir = e
        .store
        .paths()
        .data()
        .parent()
        .unwrap()
        .join("downloads-from-spikes");
    fs::create_dir_all(dir.join("sikarugir")).unwrap();
    fs::create_dir_all(dir.join("nested/deeper")).unwrap();
    fs::write(dir.join("sikarugir/WS12.tar.gz"), &rt).unwrap();
    fs::write(dir.join("nested/deeper/copy.tar.gz"), &rt).unwrap(); // a duplicate
    fs::write(dir.join("nested/dapper.tar.gz"), &other).unwrap();
    fs::write(dir.join("nested/vkd3d.tar.zst"), &third).unwrap();
    fs::write(dir.join("README.txt"), b"not an archive").unwrap();
    fs::write(dir.join("same-size.bin"), vec![0u8; rt.len()]).unwrap();

    let hook = Arc::new(CountingHook::default());
    let inst = installer(&e).with_hook(hook.clone());
    let r = import_local(&inst, &specs, &dir, &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.imported, [onboarding.artifact.clone()]);
    assert_eq!(hook.0.load(Ordering::SeqCst), 1, "step 8 for the runtime");
    assert_eq!(
        r.cached,
        [on_demand.artifact.clone(), experimental.artifact.clone()]
    );
    assert_eq!(r.skipped.len(), 2);
    assert_eq!(r.unknown, 2, "README.txt and the same-size file");
    assert_eq!(e.store.installed().unwrap().len(), 1);
    for s in [&on_demand, &experimental] {
        assert!(
            e.store
                .paths()
                .download_archive(&s.sha256().to_hex())
                .exists()
        );
    }
    assert!(e.srv.seen().is_empty(), "no network");
    // On demand later: `artifacts install` uses the kept archive, still offline.
    let o = inst
        .install(InstallRequest::new(&on_demand), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(o.fetched, Bytes::ZERO);
    assert!(e.srv.seen().is_empty());
    assert_eq!(hook.0.load(Ordering::SeqCst), 2);
    // A second import installs nothing, but step 8 runs again for both installed runtimes.
    let r = import_local(&inst, &specs, &dir, &JobCx::detached())
        .await
        .unwrap();
    assert!(r.imported.is_empty());
    assert_eq!(r.skipped.len(), 3);
    assert_eq!(hook.0.load(Ordering::SeqCst), 4);
}

/// A hook that fails until it is told to work (a crash between steps 7 and 8 looks the same: a
/// committed tree whose step 8 never completed).
#[derive(Default)]
struct FlakyHook {
    works: std::sync::atomic::AtomicBool,
    ran: AtomicU32,
}

#[async_trait]
impl PrepareHook for FlakyHook {
    fn name(&self) -> &str {
        "flaky"
    }
    fn applies(&self, a: &InstalledArtifact) -> bool {
        a.kind == wtm_model::ArtifactKind::Runtime
    }
    async fn prepare(&self, _a: &InstalledArtifact, _cx: &JobCx) -> Result<(), CoreError> {
        if !self.works.load(Ordering::SeqCst) {
            return Err(CoreError::internal("template build died"));
        }
        self.ran.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn an_import_repairs_a_missing_step_8_of_an_installed_build() {
    let e = env();
    let rt = runtime_tgz(MACHO_X64);
    let spec = runtime_spec(&rt, vec![e.srv.url("/never")]);
    let dir = e.store.paths().data().parent().unwrap().join("spikes");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("WS12.tar.gz"), &rt).unwrap();
    let hook = Arc::new(FlakyHook::default());
    let inst = installer(&e).with_hook(hook.clone());
    // The first import commits the tree, then step 8 fails.
    let err = import_local(&inst, std::slice::from_ref(&spec), &dir, &JobCx::detached())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("flaky"), "{err}");
    assert_eq!(e.store.installed().unwrap().len(), 1, "steps 1-7 stand");
    assert_eq!(hook.ran.load(Ordering::SeqCst), 0);
    // The next import finds the build installed and runs step 8 for it.
    hook.works.store(true, Ordering::SeqCst);
    let r = import_local(&inst, std::slice::from_ref(&spec), &dir, &JobCx::detached())
        .await
        .unwrap();
    assert!(r.imported.is_empty());
    assert_eq!(r.skipped, std::slice::from_ref(&spec.artifact));
    assert_eq!(hook.ran.load(Ordering::SeqCst), 1);
    assert!(e.srv.seen().is_empty(), "no network");
}

/// A hook that records whether the artifact's lock was held while it ran.
struct LockProbe {
    store: Arc<Store>,
    held: std::sync::Mutex<Vec<bool>>,
}

#[async_trait]
impl PrepareHook for LockProbe {
    fn name(&self) -> &str {
        "lock-probe"
    }
    fn applies(&self, _a: &InstalledArtifact) -> bool {
        true
    }
    async fn prepare(&self, a: &InstalledArtifact, _cx: &JobCx) -> Result<(), CoreError> {
        let held = self
            .store
            .is_locked(&a.artifact.id)
            .map_err(CoreError::from)?;
        self.held.lock().unwrap().push(held);
        Ok(())
    }
}

#[tokio::test]
async fn step_8_runs_under_the_artifact_lock() {
    let e = env();
    let bytes = runtime_tgz(MACHO_X64);
    e.srv.route("/sik.tar.gz", Route::file(bytes.clone(), "s1"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/sik.tar.gz")]);
    let probe = Arc::new(LockProbe {
        store: e.store.clone(),
        held: std::sync::Mutex::new(Vec::new()),
    });
    let inst = installer(&e).with_hook(probe.clone());
    for _ in 0..2 {
        inst.install(InstallRequest::new(&spec), &JobCx::detached())
            .await
            .unwrap();
    }
    assert_eq!(
        *probe.held.lock().unwrap(),
        [true, true],
        "fresh and already installed"
    );
    assert!(
        !e.store.is_locked(spec.id()).unwrap(),
        "released afterwards"
    );
}

/// §5 "ENOSPC mid-job" (WP-4.10 task 6): the disk fills during extraction (step 5). The install
/// fails as a full disk (`NoSpace`: the job is `Interrupted`, resumable), the staging directory is
/// gone, nothing is committed and the verified archive is kept; once space is back, the same
/// install runs again from the kept archive without a download and commits a clean tree.
#[tokio::test]
async fn enospc_extraction_interrupts_and_resumes() {
    let e = env();
    let bytes = runtime_tgz(MACHO_X64);
    e.srv.route("/sik.tar.gz", Route::file(bytes.clone(), "s1"));
    let spec = runtime_spec(&bytes, vec![e.srv.url("/sik.tar.gz")]);
    let inst = installer(&e);
    let staging = e.store.paths().staging();
    crate::full_disk::after(&staging, 30);
    let err = inst
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap_err();
    assert!(err.is_disk_full(), "{err}");
    assert_eq!(CoreError::from(err).kind, wtm_model::ErrorKind::NoSpace);
    assert_eq!(e.store.staging_entries().unwrap(), 0, "no staging left");
    assert!(e.store.installed_build(&spec.artifact).unwrap().is_none());
    let archive = e.store.paths().download_archive(&spec.sha256().to_hex());
    assert!(
        archive.is_file(),
        "the verified archive is kept for the resume"
    );

    crate::full_disk::clear(&staging);
    let o = inst
        .install(InstallRequest::new(&spec), &JobCx::detached())
        .await
        .unwrap();
    assert!(!o.already_installed);
    assert_eq!(o.fetched, Bytes::ZERO, "no second download");
    assert_eq!(e.srv.seen().len(), 1);
    assert!(
        e.store
            .verify(&spec.artifact, &|| false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(e.store.staging_entries().unwrap(), 0);
}
