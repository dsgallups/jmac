//! `DevArtifacts` on a fixture tree (MILESTONES WP-0.4 task 5 and its accept line): runtime
//! offers and provisioning over extracted trees, archive verification against catalog pins,
//! renderer roots, the minimal template (built with fake Wine) and its APFS clones. It also passes
//! the `RuntimeProvider` contract suite.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_testkit::contract::RuntimeProviderHarness;
use wtm_testkit::dev_artifacts::{DevArtifactsError, sha256_file};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::leaks::LeakSweep;
use wtm_testkit::{DevArtifacts, DirectWineExec, FakeWineBins, contract_suite, fixtures};

fn bins() -> FakeWineBins {
    FakeWineBins::new(
        env!("CARGO_BIN_EXE_fake-wine"),
        env!("CARGO_BIN_EXE_fake-wineserver"),
    )
}

/// A `$DEV` with Sikarugir (fake binaries), its Gcenx provider and DXMT extracted, and the two
/// runtime archives under `downloads/` pinned in the returned catalog. No dappermint tree.
struct FixtureDev {
    dir: tempfile::TempDir,
    catalog: Catalog,
}

impl FixtureDev {
    fn new() -> FixtureDev {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path();
        let mut catalog = fixtures::fixture_catalog();
        for (id, sub, file, body) in [
            (
                fixtures::SIKARUGIR,
                "sikarugir-11.0_1",
                "WS12WineSikarugir11.0_1.tar.xz",
                "fake sik",
            ),
            (
                fixtures::GCENX,
                "wine-devel-11.21",
                "wine-devel-11.21-osx64.tar.xz",
                "fake gcenx",
            ),
        ] {
            let p = dev.join("downloads").join(sub).join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            let sha = sha256_file(&p).unwrap();
            let entry = catalog
                .runtimes
                .runtimes
                .iter_mut()
                .find(|r| r.id.as_str() == id)
                .unwrap();
            entry.archive.sha256 = sha;
        }
        let sik = catalog
            .runtime_specs()
            .into_iter()
            .find(|r| r.artifact.id.as_str() == fixtures::SIKARUGIR)
            .unwrap();
        fixtures::install_fake_runtime_tree(&dev.join("runtimes/sikarugir-11.0_1"), &sik, &bins())
            .unwrap();
        std::fs::create_dir_all(
            dev.join("runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries"),
        )
        .unwrap();
        std::fs::create_dir_all(dev.join("renderers/dxmt-0.80/v0.80/x86_64-windows")).unwrap();
        FixtureDev { dir, catalog }
    }

    fn dev(&self) -> &Path {
        self.dir.path()
    }

    fn artifacts(&self) -> DevArtifacts {
        DevArtifacts::new(self.dev(), self.catalog.clone())
            .with_lock(LockPolicy::At(self.dev().join("wine.lock")))
            .with_session(fixtures::test_session(self.dev()))
    }

    fn id(&self, s: &str) -> ArtifactId {
        s.parse().unwrap()
    }
}

#[test]
fn dev_artifacts_offers_and_provisions_from_trees() {
    let f = FixtureDev::new();
    let a = f.artifacts();
    let offered: Vec<String> = a
        .offers(&f.catalog)
        .iter()
        .map(|s| s.artifact.id.to_string())
        .collect();
    assert_eq!(offered, [fixtures::SIKARUGIR, fixtures::GCENX]);
    let rt = a.installed_runtime(&f.id(fixtures::SIKARUGIR)).unwrap();
    assert!(
        rt.root
            .as_path()
            .starts_with(f.dev().join("runtimes/sikarugir-11.0_1"))
    );
    assert!(rt.wineserver.as_path().is_file() || rt.wineserver.as_path().is_symlink());
    // GStreamer scans into `$DEV/cache/gstreamer/…`, never `$HOME/.cache` (WP-1.10).
    let gst = rt.base_env.get("GST_REGISTRY").expect("GST_REGISTRY");
    assert!(
        gst.starts_with(
            &*f.dev()
                .join("cache/gstreamer/sikarugir-11.0_1-")
                .to_string_lossy()
        ) && gst.ends_with("/registry.x86_64.bin"),
        "{gst}"
    );
    assert!(std::path::Path::new(gst).parent().unwrap().is_dir());
    let dyld = &rt.requires.0[0];
    assert_eq!(dyld.env, "DYLD_FALLBACK_LIBRARY_PATH");
    assert!(
        dyld.value
            .contains("runtimes/wine-devel-11.21/Wine Devel.app"),
        "{}",
        dyld.value
    );
    assert_eq!(
        a.renderer_root(&RendererId::new("dxmt-0.80").unwrap())
            .unwrap()
            .unwrap()
            .as_path(),
        f.dev().join("renderers/dxmt-0.80")
    );
    assert_eq!(
        a.renderer_root(&RendererId::new("wined3d-vk").unwrap())
            .unwrap(),
        None
    );
    assert!(matches!(
        a.renderer_root(&RendererId::new("dxvk-macos-1.10.3").unwrap()),
        Err(DevArtifactsError::NoTree { .. })
    ));
    let set = a.installed_set();
    assert_eq!(set.runtimes.len(), 2);
    assert!(set.artifact(&f.id("renderer/dxmt-0.80")).is_some());
    assert!(set.artifact(&f.id("renderer/moltenvk-1.4.2")).is_none());
    assert!(matches!(
        a.installed_runtime(&f.id("runtime/dappermint-winecx-gptk-4.8.1")),
        Err(DevArtifactsError::NoTree { .. })
    ));
}

#[tokio::test]
async fn dev_artifacts_provision_checks_the_pin() {
    let f = FixtureDev::new();
    let a = f.artifacts();
    let spec = a.offers(&f.catalog).into_iter().next().unwrap();
    let rt = a.provision(&spec, &JobCx::detached()).await.unwrap();
    assert_eq!(rt.spec, spec);
    let mut other = spec.clone();
    other.artifact.sha256 = Digest([7; 32]);
    let e = a.provision(&other, &JobCx::detached()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity);
}

#[test]
fn dev_artifacts_verifies_archives_against_the_catalog() {
    let f = FixtureDev::new();
    let a = f.artifacts().verify_archives(true);
    let sik = f.id(fixtures::SIKARUGIR);
    let v = a.verify_archive(&sik).unwrap();
    assert!(!v.cached);
    assert!(a.verify_archive(&sik).unwrap().cached);
    assert_eq!(a.offers(&f.catalog).len(), 2);
    // A tampered archive no longer verifies, and its runtime is no longer offered.
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(
        f.dev()
            .join("downloads/sikarugir-11.0_1/WS12WineSikarugir11.0_1.tar.xz"),
        "tampered",
    )
    .unwrap();
    assert!(matches!(
        a.verify_archive(&sik),
        Err(DevArtifactsError::DigestMismatch { .. })
    ));
    assert_eq!(a.offers(&f.catalog).len(), 1);
    // DXMT has a tree but no archive: unusable when verifying.
    assert!(matches!(
        a.verify_archive(&f.id("renderer/dxmt-0.80")),
        Err(DevArtifactsError::NoArchive { .. })
    ));
    assert!(
        a.renderer_root(&RendererId::new("dxmt-0.80").unwrap())
            .is_err()
    );
}

#[tokio::test]
async fn dev_artifacts_template_is_built_once_and_cloned() {
    let f = FixtureDev::new();
    let a = f.artifacts();
    let rt = a.installed_runtime(&f.id(fixtures::SIKARUGIR)).unwrap();
    let run = a.run_dir("testkit").unwrap();
    assert!(run.starts_with(f.dev().join("it")));
    let t = a.template_at(&rt, &run.join("templates")).await.unwrap();
    assert_eq!(t.meta.role, PrefixRole::Template);
    assert_eq!(
        t.meta.id.as_str(),
        format!("tmpl-{}-r1", rt.spec.artifact.sha8())
    );
    assert!(t.pfx.as_path().join("system.reg").is_file());
    assert!(t.dir.as_path().join(fixtures::PREFIX_MARKER).is_file());
    // The build drained its wineserver and released the lock.
    assert!(!f.dev().join("wine.lock").exists());
    let again = a.template_at(&rt, &run.join("templates")).await.unwrap();
    assert_eq!(again, t);
    // An unmarked directory is never reused: it is rebuilt (and replaced by a rename).
    std::fs::remove_file(t.dir.as_path().join(fixtures::PREFIX_MARKER)).unwrap();
    let rebuilt = a.template_at(&rt, &run.join("templates")).await.unwrap();
    assert_eq!(rebuilt.meta, t.meta);
    assert!(t.dir.as_path().join(fixtures::PREFIX_MARKER).is_file());
    assert_eq!(build_dirs(&run.join("templates")), Vec::<String>::new());
    // Clones run programs.
    let c = a
        .clone_prefix(&t, &rt, &run.join("prefixes"), "hello")
        .unwrap();
    assert_eq!(c.meta.role, PrefixRole::Scratch);
    assert!(c.pfx.as_path().join("drive_c/windows/system32").is_dir());
    assert!(
        a.clone_prefix(&t, &rt, &run.join("prefixes"), "hello")
            .is_err()
    );
    let exec = DirectWineExec::new(rt, fixtures::test_session(f.dev()), run.join("logs"))
        .with_lock(LockPolicy::At(f.dev().join("wine.lock")));
    let h = exec.register(c.clone()).unwrap();
    let out = exec
        .run_tool(
            &h,
            WineTool::Exe {
                program: DosPath::new("C:\\testapps\\hello64.exe").unwrap(),
                args: vec![],
            },
            Duration::from_secs(20),
        )
        .await
        .unwrap();
    assert_eq!(out.code, 0);
    assert!(
        std::fs::read_to_string(out.log.as_path())
            .unwrap()
            .contains("PASS hello")
    );
    assert!(exec.drain().await.unwrap().is_clean());
}

/// The `.<tmpl-id>.build-…` dirs under a template base.
fn build_dirs(base: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(base)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".build-"))
        .collect();
    v.sort();
    v
}

/// A pid that names no process (a child that has exited and been reaped).
fn dead_pid() -> u32 {
    let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = c.id();
    c.wait().unwrap();
    pid
}

#[tokio::test]
async fn dev_artifacts_concurrent_template_builds_never_touch_each_other() {
    let f = FixtureDev::new();
    // No Wine lock here: the two builders must not depend on it to stay out of each other's way.
    let a = f.artifacts().with_lock(LockPolicy::None);
    let rt = a.installed_runtime(&f.id(fixtures::SIKARUGIR)).unwrap();
    let base = a.run_dir("templates").unwrap();
    let id = format!("tmpl-{}-r1", rt.spec.artifact.sha8());
    // A crashed builder's leftover is removed; a live builder's (ours) is left alone.
    let dead = base.join(format!(".{id}.build-{}-1-0", dead_pid()));
    let live = base.join(format!(".{id}.build-{}-2-0", std::process::id()));
    std::fs::create_dir_all(dead.join("pfx")).unwrap();
    std::fs::create_dir_all(live.join("pfx")).unwrap();
    let (x, y) = tokio::join!(a.template_at(&rt, &base), a.template_at(&rt, &base));
    let (x, y) = (x.unwrap(), y.unwrap());
    assert_eq!(x, y);
    assert_eq!(x.dir.as_path(), base.join(&id));
    assert!(x.pfx.as_path().join("system.reg").is_file());
    assert!(!dead.exists());
    assert_eq!(
        build_dirs(&base),
        vec![live.file_name().unwrap().to_string_lossy().into_owned()]
    );
    std::fs::remove_dir_all(&live).unwrap();
    assert!(
        LeakSweep::new()
            .prefix(x.pfx.as_path())
            .scan()
            .unwrap()
            .is_clean()
    );
}

struct DevArtifactsHarness {
    f: FixtureDev,
    provider: Arc<DevArtifacts>,
}

impl DevArtifactsHarness {
    fn new() -> DevArtifactsHarness {
        let f = FixtureDev::new();
        let provider = Arc::new(f.artifacts());
        DevArtifactsHarness { f, provider }
    }
}

impl RuntimeProviderHarness for DevArtifactsHarness {
    fn provider(&self) -> Arc<dyn RuntimeProvider> {
        self.provider.clone()
    }
    fn catalog(&self) -> Catalog {
        self.f.catalog.clone()
    }
    fn refused(&self) -> Option<RuntimeSpec> {
        self.f
            .catalog
            .runtime_specs()
            .into_iter()
            .find(|r| r.artifact.id.as_str() == "runtime/dappermint-winecx-gptk-4.8.1")
    }
    fn scratch(&self) -> PathBuf {
        self.f.dev().join("scratch")
    }
}

contract_suite!(
    runtime_provider,
    dev_artifacts_provider,
    DevArtifactsHarness::new()
);
