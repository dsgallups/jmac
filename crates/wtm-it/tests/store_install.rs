//! T2 chaos tests of the install transaction (ARCHITECTURE §19 T2, MILESTONES WP-1.1 task 3):
//! `cargo nextest run -p wtm-it --features failpoints -E 'test(store_)'`.
//!
//! Owner: WP-1.1 (Team Store). No Wine runs here, so no case takes the dev Wine lock.
//!
//! - **Injected failures.** Every failpoint of the transaction (`wtm_fetch::FAILPOINTS`: one after
//!   each of the eight steps, plus inside a download and inside a commit) is made to return an
//!   error. The failed install must leave no staging directory and no half-committed tree once the
//!   next process starts, and the next install must succeed and verify clean.
//! - **Crashes.** The same points, but the process dies there (`std::process::exit` from a
//!   failpoint callback, in a child process: no destructor runs, exactly like a crash). What the
//!   crash leaves is checked (a resumable `.part`, a staging leftover, an unmarked tree), then a
//!   restart (the startup cleanup) cleans it, `doctor` reports `staging_leftovers=0`, and
//!   the install resumes: a download continues with `Range`.
//! - **A dropped connection** resumes mid-file; **a full disk** interrupts before anything is
//!   written.
#![cfg(feature = "failpoints")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use wintomac_core::api::DoctorOptions;
use wintomac_core::{Core, CoreApi, CoreConfig};
use wtm_fetch::failpoints::{self, FailScenario};
use wtm_fetch::install::STEPS;
use wtm_fetch::testserver::{Route, TestServer, tar_gz};
use wtm_fetch::{
    CatalogFile, FAILPOINTS, FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer,
};
use wtm_model::catalog::{ArchiveFormat, ArchiveSpec};
use wtm_model::{
    ArtifactId, ArtifactRef, CatalogRev, CpuArch, JobCx, JobKind, JobState, Provenance, RelPath,
    SourceStatus, Verification,
};
use wtm_store::{Paths, Store};

const CHILD_ROOT: &str = "WTM_STORE_IT_ROOT";
const CHILD_URL: &str = "WTM_STORE_IT_URL";
const CHILD_CRASH_AT: &str = "WTM_STORE_IT_CRASH_AT";
const CRASH_CODE: i32 = 86;

/// A runtime-shaped archive, big enough to arrive in several chunks.
fn archive() -> Vec<u8> {
    let loader = [&b"\xcf\xfa\xed\xfe\x07\x00\x00\x01"[..], &[0x5a; 64]].concat();
    // Incompressible filler, so the .tar.gz stays large (a resumable download needs chunks).
    let mut filler = Vec::with_capacity(3 << 20);
    let mut x: u32 = 0x1234_5678;
    for _ in 0..(3 << 20) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        filler.push((x >> 24) as u8);
    }
    tar_gz(&[
        ("wswine.bundle/bin/wineserver", 0o755, &loader),
        ("wswine.bundle/lib/wine/x86_64-unix/wine", 0o755, &loader),
        (
            "wswine.bundle/lib/wine/x86_64-unix/ntdll.so",
            0o644,
            &loader,
        ),
        ("wswine.bundle/share/wine/filler.bin", 0o644, &filler),
    ])
}

fn rel(s: &str) -> RelPath {
    RelPath::new(s).unwrap()
}

fn spec(bytes: &[u8], url: String) -> InstallSpec {
    let sha256 = wtm_store::tree::sha256_bytes(bytes);
    InstallSpec {
        artifact: ArtifactRef {
            id: ArtifactId::new("runtime/sikarugir-11.0_1").unwrap(),
            version: "11.0_1".into(),
            sha256,
        },
        archive: ArchiveSpec {
            format: ArchiveFormat::TarGz,
            size: bytes.len() as u64,
            unpacked_size: Some(4 << 20),
            sha256,
            urls: vec![url.clone()],
            verification: Verification::UpstreamDigest,
            first_seen: None,
        },
        provenance: Provenance {
            urls: vec![url],
            verification: Verification::UpstreamDigest,
            first_seen: None,
            licence: "LGPL-2.1-or-later".into(),
            source: SourceStatus::Missing {
                note: "chaos fixture".into(),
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
        required: vec![(
            "loader".into(),
            rel("wswine.bundle/lib/wine/x86_64-unix/wine"),
        )],
        macho: vec![(rel("wswine.bundle/bin/wineserver"), CpuArch::X86_64)],
    }
}

fn installer(root: &Path) -> Installer {
    let store = Arc::new(Store::open(Paths::custom(root)).unwrap());
    let fetch = FetchOptions {
        attempts_per_url: 3,
        backoff_base: Duration::from_millis(5),
        backoff_max: Duration::from_millis(20),
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(10),
    };
    Installer::new(store, Fetcher::new(fetch).unwrap()).with_lock_wait(Duration::from_secs(10))
}

/// A restart: what every process does when it opens the data root (§5 rule 3).
fn restart(root: &Path) -> wtm_store::CleanupReport {
    Store::open(Paths::custom(root))
        .unwrap()
        .startup_cleanup()
        .unwrap()
}

/// Directories under `artifacts/<kind>/` without a receipt.
fn unmarked(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for kind in ["runtimes", "renderers", "components", "imported", "derived"] {
        let Ok(rd) = std::fs::read_dir(root.join("artifacts").join(kind)) else {
            continue;
        };
        for e in rd.flatten() {
            if !e.path().join("receipt.toml").exists() {
                out.push(e.path());
            }
        }
    }
    out
}

/// `doctor`'s `staging_leftovers` on the product core at `root` (its `leaks=` also counts Wine
/// processes of other worktrees under `$DEV`, which these Wine-free cases do not own).
/// `staging_leftovers` from `doctor --leaks`: the process checks only (well under a second). A
/// full `doctor` runs every §18 check (2–4 s), and 39 of them overran the case's 120 s budget
/// once WP-1.7's checks merged (WP-1.10).
async fn doctor(root: &Path) -> u32 {
    let core = Core::new(CoreConfig::at(root));
    core.doctor(DoctorOptions {
        leaks: true,
        ..DoctorOptions::default()
    })
    .await
    .unwrap()
    .staging_leftovers
}

/// The install must now succeed and verify clean, with nothing left over.
async fn assert_resumes_clean(root: &Path, s: &InstallSpec) {
    let o = installer(root)
        .install(InstallRequest::new(s), &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("the rerun failed: {e}"));
    let store = Store::open(Paths::custom(root)).unwrap();
    assert!(
        store.verify(&s.artifact, &|| false).unwrap().is_empty(),
        "verify after resume"
    );
    assert!(
        wtm_store::fsutil::write_bits(&o.installed.dir)
            .unwrap()
            .is_empty()
    );
    assert!(unmarked(root).is_empty(), "{:?}", unmarked(root));
    assert_eq!(doctor(root).await, 0, "doctor after resume");
    assert!(!store.paths().download_part(&s.sha256().to_hex()).exists());
}

#[tokio::test]
async fn store_every_injected_failure_cleans_up_and_the_rerun_succeeds() {
    let scenario = FailScenario::setup();
    let srv = TestServer::start().unwrap();
    let bytes = archive();
    srv.route("/sik.tar.gz", Route::file(bytes.clone(), "sik"));
    for fp in FAILPOINTS {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("data");
        let s = spec(&bytes, srv.url("/sik.tar.gz"));
        failpoints::cfg(fp, "return").unwrap();
        let r = installer(&root)
            .install(InstallRequest::new(&s), &JobCx::detached())
            .await;
        failpoints::remove(fp);
        match r {
            Err(wtm_fetch::FetchError::Injected(name)) => assert_eq!(name, fp),
            Err(wtm_fetch::FetchError::Store(wtm_store::StoreError::Injected(name))) => {
                assert_eq!(name, fp)
            }
            other => panic!("{fp}: expected the injected failure, got {other:?}"),
        }
        // A failing step drops its staging directory at once.
        let store = Store::open(Paths::custom(&root)).unwrap();
        assert_eq!(
            store.staging_entries().unwrap(),
            0,
            "{fp}: staging after the error"
        );
        drop(store);
        restart(&root);
        assert!(unmarked(&root).is_empty(), "{fp}: {:?}", unmarked(&root));
        assert_resumes_clean(&root, &s).await;
    }
    scenario.teardown();
}

/// Run by [`store_every_crash_point_is_recovered_on_restart`] in a child process; a no-op as a
/// test of its own.
#[tokio::test]
async fn store_child_install_helper() {
    let (Some(root), Some(url), Some(fp)) = (
        std::env::var_os(CHILD_ROOT),
        std::env::var(CHILD_URL).ok(),
        std::env::var(CHILD_CRASH_AT).ok(),
    ) else {
        return;
    };
    let scenario = FailScenario::setup();
    let fp: &'static str = FAILPOINTS
        .iter()
        .copied()
        .find(|f| *f == fp)
        .expect("a known failpoint");
    // A crash: exit at once, no destructor, no cleanup.
    failpoints::cfg_callback(fp, || std::process::exit(CRASH_CODE)).unwrap();
    let s = spec(&archive(), url);
    let inst = installer(Path::new(&root));
    let job = inst
        .store()
        .journal_begin(
            &JobKind::InstallArtifact(s.artifact.id.clone()),
            "chaos install",
            STEPS,
            Some(s.estimate()),
        )
        .unwrap();
    let mut req = InstallRequest::new(&s);
    req.journal = Some(&job);
    let r = inst.install(req, &JobCx::detached()).await;
    scenario.teardown();
    panic!("{fp}: the child should have crashed, the install returned {r:?}");
}

#[tokio::test]
async fn store_every_crash_point_is_recovered_on_restart() {
    let srv = TestServer::start().unwrap();
    let bytes = archive();
    srv.route("/sik.tar.gz", Route::file(bytes.clone(), "sik"));
    let me = std::env::current_exe().unwrap();
    for fp in FAILPOINTS {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("data");
        let s = spec(&bytes, srv.url("/sik.tar.gz"));
        let before = srv.seen().len();
        let mut child = Command::new(&me)
            .args(["store_child_install_helper", "--exact", "--nocapture"])
            .env(CHILD_ROOT, &root)
            .env(CHILD_URL, srv.url("/sik.tar.gz"))
            .env(CHILD_CRASH_AT, fp)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st;
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                panic!("{fp}: the child did not crash within 60 s");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status.code(), Some(CRASH_CODE), "{fp}: {status:?}");

        // What the crash left, per §8.1's "a crash here leaves" column.
        let paths = Paths::custom(&root);
        let hex = s.sha256().to_hex();
        let staging_left = doctor(&root).await;
        match fp {
            "fetch::chunk_written" => {
                assert!(
                    paths.download_part(&hex).exists(),
                    "{fp}: a resumable .part"
                );
                assert!(
                    paths.download_part_meta(&hex).exists(),
                    "{fp}: its validator"
                );
            }
            "install::extract" | "install::post_verify" | "store::commit::before_rename" => {
                assert_eq!(staging_left, 1, "{fp}: a staging leftover");
                assert!(unmarked(&root).is_empty(), "{fp}: nothing under artifacts/");
            }
            "store::commit::renamed" | "store::commit::read_only" => {
                assert_eq!(unmarked(&root).len(), 1, "{fp}: an unmarked tree");
            }
            "install::commit" | "install::prepare" => {
                assert!(
                    paths
                        .artifact_dir(&s.artifact)
                        .join("receipt.toml")
                        .exists()
                );
            }
            _ => {}
        }

        // Restart: the cleanup removes staging and unmarked trees, and the journal row of the
        // dead job becomes `interrupted` with the steps it completed ("Resume" restarts after the
        // last one); doctor is clean.
        let rep = restart(&root);
        assert_eq!(rep.interrupted.len(), 1, "{fp}: {rep:?}");
        let store = Store::open(Paths::custom(&root)).unwrap();
        let row = store.journal_row(rep.interrupted[0]).unwrap().unwrap();
        assert!(
            matches!(row.state, JobState::Interrupted { .. }),
            "{fp}: {row:?}"
        );
        let completed = store.with_db(|db| db.job_completed_steps(row.id)).unwrap();
        let want: u16 = match fp {
            "install::reserve" => 0,
            "install::fetch" | "fetch::chunk_written" | "fetch::before_rename" => 1,
            "install::verify" => 2,
            "install::prescan" => 3,
            "install::extract" => 4,
            "install::post_verify" => 5,
            "install::commit"
            | "store::commit::before_rename"
            | "store::commit::renamed"
            | "store::commit::read_only" => 6,
            "install::prepare" => 7,
            other => panic!("unknown failpoint {other}"),
        };
        assert_eq!(completed, (1..=want).collect::<Vec<_>>(), "{fp}");
        drop(store);
        assert_eq!(doctor(&root).await, 0, "{fp}: doctor after restart");
        assert!(unmarked(&root).is_empty(), "{fp}: {:?}", unmarked(&root));
        assert_resumes_clean(&root, &s).await;
        if fp == "fetch::chunk_written" {
            let seen = srv.seen();
            let resumed = &seen[before + 1..];
            assert!(
                resumed.iter().any(|r| r.range.is_some() && r.status == 206),
                "{fp}: the download resumed with Range: {resumed:?}"
            );
        }
    }
}

#[tokio::test]
async fn store_a_dropped_connection_resumes_mid_file() {
    let srv = TestServer::start().unwrap();
    let bytes = archive();
    srv.route(
        "/sik.tar.gz",
        Route::file(bytes.clone(), "sik").dropping(bytes.len() / 3, 2),
    );
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("data");
    let s = spec(&bytes, srv.url("/sik.tar.gz"));
    let o = installer(&root)
        .install(InstallRequest::new(&s), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(o.fetched.0, bytes.len() as u64, "every byte once");
    let seen = srv.seen();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(seen[1].range.is_some() && seen[2].range.is_some());
    assert_resumes_clean(&root, &s).await;
}

#[tokio::test]
async fn store_a_full_disk_interrupts_before_writing() {
    let srv = TestServer::start().unwrap();
    let bytes = archive();
    srv.route("/sik.tar.gz", Route::file(bytes.clone(), "sik"));
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("data");
    let s = spec(&bytes, srv.url("/sik.tar.gz"));
    let store = Arc::new(
        Store::open(Paths::custom(&root))
            .unwrap()
            .with_free_space(|_| Ok(4 << 30)),
    );
    let err = Installer::new(store, Fetcher::new(FetchOptions::default()).unwrap())
        .install(InstallRequest::new(&s), &JobCx::detached())
        .await
        .unwrap_err();
    let ce = wtm_model::CoreError::from(err);
    assert_eq!(ce.kind, wtm_model::ErrorKind::NoSpace, "{ce:?}");
    assert!(ce.kind.is_transient(), "resumable once space is freed");
    assert!(srv.seen().is_empty());
    assert_resumes_clean(&root, &s).await;
}
