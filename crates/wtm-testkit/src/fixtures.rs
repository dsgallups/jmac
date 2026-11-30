//! Test data every team needs: the fixture catalog (a copy of WP-0.2's, following
//! `spikes/INVENTORY.md`), consistent installed facts built from it, prefixes and their
//! `wintomac-prefix.toml`, fake runtime trees whose `wine`/`wineserver` are the fake binaries, and
//! [`FakeWineBins::locate`] to find (or build) those binaries from any crate's tests.

use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::catalog::{Catalog, CatalogBlob};
use wtm_model::*;

/// The fixture catalog's revision.
pub const FIXTURE_REV: &str = "2026-11-01.1";

/// The fixture catalog files, by name (the same names as `catalog/*.toml`).
pub const FIXTURE_FILES: [(&str, &str); 11] = [
    (
        "runtimes.toml",
        include_str!("../fixtures/catalog/runtimes.toml"),
    ),
    (
        "renderers.toml",
        include_str!("../fixtures/catalog/renderers.toml"),
    ),
    (
        "selection.toml",
        include_str!("../fixtures/catalog/selection.toml"),
    ),
    (
        "signatures.toml",
        include_str!("../fixtures/catalog/signatures.toml"),
    ),
    ("steam.toml", include_str!("../fixtures/catalog/steam.toml")),
    (
        "components.toml",
        include_str!("../fixtures/catalog/components.toml"),
    ),
    (
        "testgames.toml",
        include_str!("../fixtures/catalog/testgames.toml"),
    ),
    ("macos.toml", include_str!("../fixtures/catalog/macos.toml")),
    (
        "launchers.toml",
        include_str!("../fixtures/catalog/launchers.toml"),
    ),
    (
        "redists.toml",
        include_str!("../fixtures/catalog/redists.toml"),
    ),
    (
        "winetricks.toml",
        include_str!("../fixtures/catalog/winetricks.toml"),
    ),
];

/// The Sikarugir runtime id of the fixture catalog.
pub const SIKARUGIR: &str = "runtime/sikarugir-11.0_1";
/// The Gcenx 11.21 runtime id (Sikarugir's dylib provider).
pub const GCENX: &str = "runtime/gcenx-wine-devel-11.21";

/// A fixture problem.
#[derive(Debug, thiserror::Error)]
pub enum FixtureError {
    #[error("{file}: {why}")]
    Parse { file: String, why: String },
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Model(String),
}

fn parse_file<T: serde::de::DeserializeOwned>(name: &str, text: &str) -> Result<T, FixtureError> {
    toml::from_str(text).map_err(|e| FixtureError::Parse {
        file: name.to_owned(),
        why: e.to_string(),
    })
}

/// Builds a `Catalog` from file texts by name (every name of `Catalog::FILES` must be present).
pub fn catalog_from_texts(
    rev: &str,
    text: &dyn Fn(&str) -> Option<String>,
) -> Result<Catalog, FixtureError> {
    let get = |name: &str| -> Result<String, FixtureError> {
        text(name).ok_or_else(|| FixtureError::Parse {
            file: name.to_owned(),
            why: "missing".into(),
        })
    };
    Ok(Catalog {
        rev: CatalogRev::new(rev).map_err(|e| FixtureError::Model(e.to_string()))?,
        runtimes: parse_file("runtimes.toml", &get("runtimes.toml")?)?,
        renderers: parse_file("renderers.toml", &get("renderers.toml")?)?,
        selection: parse_file("selection.toml", &get("selection.toml")?)?,
        signatures: parse_file("signatures.toml", &get("signatures.toml")?)?,
        steam: parse_file("steam.toml", &get("steam.toml")?)?,
        components: parse_file("components.toml", &get("components.toml")?)?,
        testgames: parse_file("testgames.toml", &get("testgames.toml")?)?,
        macos: parse_file("macos.toml", &get("macos.toml")?)?,
        launchers: parse_file("launchers.toml", &get("launchers.toml")?)?,
        redists: parse_file("redists.toml", &get("redists.toml")?)?,
        winetricks: parse_file("winetricks.toml", &get("winetricks.toml")?)?,
    })
}

/// The fixture catalog. Panics only if the embedded fixture stops parsing, which
/// `fixture_catalog_parses_and_validates` catches.
pub fn fixture_catalog() -> Catalog {
    match catalog_from_texts(FIXTURE_REV, &|n| fixture_text(n).map(str::to_owned)) {
        Ok(c) => c,
        Err(e) => panic!("the embedded fixture catalog does not parse: {e}"),
    }
}

/// One embedded fixture file.
pub fn fixture_text(name: &str) -> Option<&'static str> {
    FIXTURE_FILES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, t)| *t)
}

/// The fixture catalog as a `CatalogSource` delivers it.
pub fn fixture_blob() -> CatalogBlob {
    CatalogBlob {
        rev: match CatalogRev::new(FIXTURE_REV) {
            Ok(r) => r,
            Err(e) => panic!("fixture rev: {e}"),
        },
        files: FIXTURE_FILES
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
            .collect(),
        signature: None,
    }
}

/// `catalog/*.toml` under `dir` (the product catalog once WP-0.5 lands).
pub fn catalog_from_dir(dir: &Path, rev: &str) -> Result<Catalog, FixtureError> {
    catalog_from_texts(rev, &|n| std::fs::read_to_string(dir.join(n)).ok())
}

/// A path that is known to be absolute and clean. Panics on a relative path (test data only).
pub fn path(p: impl AsRef<Path>) -> UnixPath {
    match UnixPath::new(p.as_ref()) {
        Ok(u) => u,
        Err(e) => panic!("not a UnixPath: {e}"),
    }
}

/// `UnixPath` from a host path, as a `Result` for library code.
pub fn unix_path(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()))
}

/// A user session for tests: `home` as given, user `test`, `TMPDIR` under it, `en_US.UTF-8`.
pub fn test_session(home: &Path) -> UserSession {
    UserSession {
        home: path(home),
        user: "test".into(),
        logname: "test".into(),
        tmpdir: path(home.join("tmp")),
        lang: "en_US.UTF-8".into(),
    }
}

/// The session this process runs in (`HOME`, `USER`, `TMPDIR`; `LANG` falls back to
/// `en_US.UTF-8`, ARCHITECTURE §11.3).
pub fn current_session() -> Result<UserSession, CoreError> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let home = var("HOME").ok_or_else(|| CoreError::internal("HOME is not set"))?;
    let user = var("USER")
        .or_else(|| var("LOGNAME"))
        .unwrap_or_else(|| "user".into());
    let tmp = var("TMPDIR").unwrap_or_else(|| "/tmp".into());
    let lang = var("LANG")
        .filter(|l| l.contains("UTF-8"))
        .unwrap_or_else(|| "en_US.UTF-8".into());
    Ok(UserSession {
        home: unix_path(Path::new(&home))?,
        user: user.clone(),
        logname: var("LOGNAME").unwrap_or(user),
        tmpdir: unix_path(Path::new(tmp.trim_end_matches('/')))?,
        lang,
    })
}

/// The installed root of an artifact under a data root: `<data>/artifacts/<kind>/<name>-<sha8>`.
pub fn artifact_root(data: &Path, r: &ArtifactRef) -> PathBuf {
    data.join("artifacts")
        .join(r.id.kind().dir())
        .join(format!("{}-{}", r.id.name(), r.sha8()))
}

/// The installed facts of runtime `id`, with every requirement resolved against its provider's
/// root. `root_of` places each artifact.
pub fn installed_runtime(
    catalog: &Catalog,
    id: &str,
    root_of: &dyn Fn(&ArtifactRef) -> Option<PathBuf>,
) -> Result<InstalledRuntime, FixtureError> {
    let specs = catalog.runtime_specs();
    let spec = specs
        .iter()
        .find(|r| r.artifact.id.as_str() == id)
        .cloned()
        .ok_or_else(|| FixtureError::Model(format!("no runtime {id} in the catalog")))?;
    let mut resolved = Vec::new();
    for req in &spec.requires {
        let provider = catalog.artifact_ref(&req.artifact).ok_or_else(|| {
            FixtureError::Model(format!(
                "{id} requires {}, which is not in the catalog",
                req.artifact
            ))
        })?;
        let root = root_of(&provider).ok_or_else(|| {
            FixtureError::Model(format!(
                "{id} requires {}, which is not installed",
                req.artifact
            ))
        })?;
        resolved.push(req.resolve(&unix_path(&root).map_err(|e| FixtureError::Model(e.message))?));
    }
    let root = root_of(&spec.artifact)
        .ok_or_else(|| FixtureError::Model(format!("{id} is not installed")))?;
    InstalledRuntime::from_root(
        spec,
        unix_path(&root).map_err(|e| FixtureError::Model(e.message))?,
        ResolvedRequirements(resolved),
    )
    .map_err(|e| FixtureError::Model(e.to_string()))
}

/// Sikarugir (with its Gcenx provider) installed under `data` with the standard layout.
pub fn sikarugir(data: &Path) -> InstalledRuntime {
    let c = fixture_catalog();
    match installed_runtime(&c, SIKARUGIR, &|r| Some(artifact_root(data, r))) {
        Ok(r) => r,
        Err(e) => panic!("fixture Sikarugir: {e}"),
    }
}

/// Metadata for a prefix bound to `runtime`.
pub fn prefix_meta(
    id: PrefixId,
    role: PrefixRole,
    runtime: &InstalledRuntime,
    sync: SyncMode,
) -> PrefixMeta {
    PrefixMeta {
        schema: PrefixMeta::SCHEMA,
        id,
        role,
        runtime: runtime.spec.artifact.clone(),
        sync,
        template: TemplateId::for_runtime(&runtime.spec.artifact, 1),
        drives: DrivePolicy::Open,
        user_dirs: UserDirPolicy::RealDirs,
        overlay: OverlayManifest::default(),
        applied: AppliedState::default(),
        runtime_path_at_fixup: runtime.root.clone(),
        profile_rev: 1,
    }
}

/// A scratch prefix `s-<name>-<rt8>` at `<dir>/<id>` (its `pfx` is `<dir>/<id>/pfx`), bound to
/// `runtime`. Nothing is written.
pub fn scratch_prefix(
    dir: &Path,
    name: &str,
    runtime: &InstalledRuntime,
    sync: SyncMode,
) -> Result<InstalledPrefix, CoreError> {
    let id = PrefixId::scratch(name, &runtime.spec.artifact.sha8())
        .map_err(|e| CoreError::invalid_input(e.to_string()))?;
    let meta = prefix_meta(id.clone(), PrefixRole::Scratch, runtime, sync);
    Ok(InstalledPrefix::at(
        meta,
        unix_path(&dir.join(id.as_str()))?,
    ))
}

/// The prefix commit marker's name (ARCHITECTURE §5).
pub const PREFIX_MARKER: &str = "wintomac-prefix.toml";

/// Writes `<dir>/wintomac-prefix.toml` (last, as the commit marker).
pub fn write_prefix_meta(prefix: &InstalledPrefix) -> Result<(), CoreError> {
    let text = toml::to_string(&prefix.meta)
        .map_err(|e| CoreError::internal(format!("serialise prefix meta: {e}")))?;
    let dir = prefix.dir.as_path();
    std::fs::create_dir_all(dir)
        .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", dir.display())))?;
    let tmp = dir.join(format!("{PREFIX_MARKER}.tmp"));
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, dir.join(PREFIX_MARKER)))
        .map_err(|e| CoreError::internal(format!("write {}: {e}", dir.display())))
}

/// Reads `<dir>/wintomac-prefix.toml`, if present and readable.
pub fn read_prefix_meta(dir: &Path) -> Option<PrefixMeta> {
    toml::from_str(&std::fs::read_to_string(dir.join(PREFIX_MARKER)).ok()?).ok()
}

/// Where the fake `wine` and `wineserver` binaries are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeWineBins {
    pub wine: PathBuf,
    pub wineserver: PathBuf,
}

/// How long [`FakeWineBins::locate`] may spend building the binaries.
const BUILD_DEADLINE: Duration = Duration::from_secs(15 * 60);

impl FakeWineBins {
    pub fn new(wine: impl Into<PathBuf>, wineserver: impl Into<PathBuf>) -> FakeWineBins {
        FakeWineBins {
            wine: wine.into(),
            wineserver: wineserver.into(),
        }
    }

    fn in_dir(dir: &Path) -> Option<FakeWineBins> {
        let b = FakeWineBins::new(dir.join("fake-wine"), dir.join("fake-wineserver"));
        (b.wine.is_file() && b.wineserver.is_file()).then_some(b)
    }

    /// Both binaries exist and are newer than every source they are built from.
    fn fresh_in(dir: &Path) -> Option<FakeWineBins> {
        FakeWineBins::in_dir(dir)
            .filter(|b| binary_is_fresh(&b.wine) && binary_is_fresh(&b.wineserver))
    }

    /// Finds the binaries: `$WTM_FAKE_WINE`/`$WTM_FAKE_WINESERVER`, then next to the running test
    /// (`target/<profile>/`), then in `target/wtm-testkit-bins`, and otherwise builds them with
    /// `cargo build -p wtm-testkit --bins` into `target/wtm-testkit-bins` (a separate target dir,
    /// so the build never waits on the lock of the build that is running this test). A binary
    /// older than any source of `wtm-testkit` or `wtm-model` ([`binary_is_fresh`]) is not used:
    /// another crate's tests would otherwise run against a stale fake Wine, since cargo builds
    /// `wtm-testkit`'s binaries only for `wtm-testkit`'s own tests.
    pub fn locate() -> Result<FakeWineBins, CoreError> {
        if let (Some(w), Some(s)) = (
            std::env::var_os("WTM_FAKE_WINE"),
            std::env::var_os("WTM_FAKE_WINESERVER"),
        ) {
            return Ok(FakeWineBins::new(w, s));
        }
        let exe = std::env::current_exe()
            .map_err(|e| CoreError::internal(format!("current_exe: {e}")))?;
        let mut dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        if dir.file_name().is_some_and(|n| n == "deps") {
            dir.pop();
        }
        if let Some(b) = FakeWineBins::fresh_in(&dir) {
            return Ok(b);
        }
        let target = dir.parent().map(Path::to_path_buf).unwrap_or(dir.clone());
        let build_dir = target.join("wtm-testkit-bins");
        let out = build_dir.join("debug");
        if let Some(b) = FakeWineBins::fresh_in(&out) {
            return Ok(b);
        }
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let mut cmd = std::process::Command::new(cargo);
        cmd.args([
            "build",
            "--quiet",
            "--bins",
            "-p",
            "wtm-testkit",
            "--manifest-path",
        ])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&build_dir);
        let r = crate::proc::run_captured(&mut cmd, BUILD_DEADLINE)
            .map_err(|e| CoreError::internal(format!("build the fake Wine binaries: {e}")))?;
        if !r.success() {
            return Err(CoreError::internal(format!(
                "cargo build -p wtm-testkit --bins failed: {}",
                r.stderr.trim()
            )));
        }
        FakeWineBins::in_dir(&out).ok_or_else(|| {
            CoreError::internal(format!(
                "fake-wine was built but is not in {}",
                out.display()
            ))
        })
    }
}

/// The newest modification time among the sources `wtm-testkit`'s binaries are built from: this
/// crate's and `wtm-model`'s `src/` trees and manifests, and the workspace `Cargo.lock`.
pub fn newest_source_mtime() -> Option<std::time::SystemTime> {
    fn walk(p: &Path, newest: &mut Option<std::time::SystemTime>) {
        let Ok(meta) = std::fs::metadata(p) else {
            return;
        };
        if meta.is_dir() {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    walk(&e.path(), newest);
                }
            }
        } else if let Ok(m) = meta.modified()
            && newest.is_none_or(|n| m > n)
        {
            *newest = Some(m);
        }
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut newest = None;
    for p in [
        here.join("src"),
        here.join("Cargo.toml"),
        here.join("../wtm-model/src"),
        here.join("../wtm-model/Cargo.toml"),
        here.join("../../Cargo.lock"),
    ] {
        walk(&p, &mut newest);
    }
    newest
}

/// Whether `bin` exists and is at least as new as [`newest_source_mtime`].
pub fn binary_is_fresh(bin: &Path) -> bool {
    let Ok(built) = std::fs::metadata(bin).and_then(|m| m.modified()) else {
        return false;
    };
    newest_source_mtime().is_none_or(|src| built >= src)
}

/// Lays out a runtime tree for `spec` under `root` whose `wine`, loader and `wineserver` are the
/// fake binaries (symlinks) and whose `ntdll.so` is an empty file. Returns the tree root, where
/// [`crate::fakewine::OWNER_MARKER`] names the calling process (the test) as the owner of every
/// fake started from the tree, so a fake whose test died before it ran still ends. Call it from
/// the test process itself, never from a helper that exits before the fakes should. Safe to call
/// concurrently on one tree: links already right are kept, others replaced atomically.
pub fn install_fake_runtime_tree(
    root: &Path,
    spec: &RuntimeSpec,
    bins: &FakeWineBins,
) -> std::io::Result<PathBuf> {
    let tree = root.join(spec.layout.root.as_str());
    let bin = tree.join(spec.layout.bin.as_str());
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(tree.join(spec.layout.lib_wine.as_str()))?;
    let link = |target: &Path, at: PathBuf| -> std::io::Result<()> {
        let parent = at.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        // Already right (another job laid it out): keep it, so a running fake never sees a gap.
        if std::fs::read_link(&at).is_ok_and(|t| t == target) {
            return Ok(());
        }
        // Otherwise make the link beside it and rename it over: atomic, and never EEXIST.
        let stem = at.file_name().and_then(|n| n.to_str()).unwrap_or("link");
        let tmp = crate::fakewine::scratch_path(parent, &format!(".{stem}"));
        std::os::unix::fs::symlink(target, &tmp)?;
        std::fs::rename(&tmp, &at).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    };
    link(&bins.wine, bin.join("wine"))?;
    link(&bins.wine, tree.join(spec.layout.loader.as_str()))?;
    link(&bins.wineserver, tree.join(spec.layout.wineserver.as_str()))?;
    let ntdll = tree.join(spec.layout.ntdll.as_str());
    if let Some(p) = ntdll.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(ntdll, b"")?;
    crate::fakewine::mark_owner(&tree)?;
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_catalog_parses_and_validates() {
        let c = fixture_catalog();
        assert!(c.validate().is_empty(), "{:?}", c.validate());
        assert_eq!(fixture_blob().files.len(), Catalog::FILES.len());
        for f in Catalog::FILES {
            assert!(fixture_text(f).is_some(), "{f}");
        }
    }

    #[test]
    fn sikarugir_resolves_its_provider() {
        let d = tempfile::tempdir().unwrap();
        let rt = sikarugir(d.path());
        assert_eq!(rt.spec.artifact.id.as_str(), SIKARUGIR);
        assert_eq!(rt.requires.0.len(), 1);
        assert!(
            rt.requires.0[0]
                .value
                .contains("gcenx-wine-devel-11.21-9909b486")
        );
        assert!(
            rt.wineserver
                .as_str()
                .ends_with("wswine.bundle/bin/wineserver")
        );
    }

    #[test]
    fn prefix_meta_round_trips_through_the_marker() {
        let d = tempfile::tempdir().unwrap();
        let rt = sikarugir(d.path());
        let p = scratch_prefix(d.path(), "rt", &rt, SyncMode::Msync).unwrap();
        assert!(p.pfx.as_str().ends_with("/pfx"));
        write_prefix_meta(&p).unwrap();
        assert_eq!(read_prefix_meta(p.dir.as_path()), Some(p.meta.clone()));
        assert!(read_prefix_meta(d.path()).is_none());
    }

    #[test]
    fn stale_binaries_are_not_used() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("fake-wine");
        std::fs::write(&bin, b"").unwrap();
        assert!(binary_is_fresh(&bin), "written after every source");
        let old = newest_source_mtime().unwrap() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&bin)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!binary_is_fresh(&bin));
        assert!(!binary_is_fresh(&d.path().join("missing")));
        std::fs::write(d.path().join("fake-wineserver"), b"").unwrap();
        assert!(FakeWineBins::in_dir(d.path()).is_some());
        assert!(
            FakeWineBins::fresh_in(d.path()).is_none(),
            "fake-wine is stale"
        );
    }

    #[test]
    fn fake_tree_has_the_layout() {
        let d = tempfile::tempdir().unwrap();
        let bins = FakeWineBins::new(d.path().join("w"), d.path().join("s"));
        let rt = sikarugir(d.path());
        let tree = install_fake_runtime_tree(&d.path().join("rt"), &rt.spec, &bins).unwrap();
        assert_eq!(
            std::fs::read_link(tree.join("bin/wine")).unwrap(),
            d.path().join("w")
        );
        assert!(tree.join("lib/wine/x86_64-unix/ntdll.so").is_file());
        // The test that laid it out owns its fakes.
        assert_eq!(
            std::fs::read_to_string(tree.join(crate::fakewine::OWNER_MARKER)).ok(),
            crate::fakewine::owner_value()
        );
        // Re-installing replaces the links.
        install_fake_runtime_tree(&d.path().join("rt"), &rt.spec, &bins).unwrap();
    }

    /// Two installer jobs provisioning one runtime lay out its fake tree at the same moment
    /// (wintomac-core's `slugs_are_reserved_and_library_games_keep_theirs` once failed with
    /// "File exists (os error 17)"): every concurrent layout must succeed and leave no scratch.
    #[test]
    fn concurrent_layouts_of_one_runtime_tree_all_succeed() {
        const ROUNDS: usize = 100;
        const THREADS: usize = 16;
        let d = tempfile::tempdir().unwrap();
        let bins = FakeWineBins::new(d.path().join("w"), d.path().join("s"));
        let rt = sikarugir(d.path());
        for round in 0..ROUNDS {
            let root = d.path().join(format!("rt-{round}"));
            let gate = std::sync::Barrier::new(THREADS);
            let results: Vec<std::io::Result<PathBuf>> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..THREADS)
                    .map(|_| {
                        s.spawn(|| {
                            gate.wait();
                            install_fake_runtime_tree(&root, &rt.spec, &bins)
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let mut tree = None;
            for r in results {
                tree = Some(r.unwrap_or_else(|e| panic!("round {round}: {e}")));
            }
            let tree = tree.unwrap();
            assert_eq!(
                std::fs::read_link(tree.join("bin/wine")).unwrap(),
                d.path().join("w")
            );
            assert_eq!(
                std::fs::read_to_string(tree.join(crate::fakewine::OWNER_MARKER)).ok(),
                crate::fakewine::owner_value()
            );
            for dir in [tree.clone(), tree.join("bin")] {
                let left: Vec<_> = std::fs::read_dir(&dir)
                    .unwrap()
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.contains(".tmp-"))
                    .collect();
                assert!(
                    left.is_empty(),
                    "round {round}: scratch left in {dir:?}: {left:?}"
                );
            }
        }
    }

    /// Laying out again with other binaries points the links at them (the keep-if-right shortcut
    /// never keeps a wrong link).
    #[test]
    fn relaying_with_other_binaries_replaces_the_links() {
        let d = tempfile::tempdir().unwrap();
        let rt = sikarugir(d.path());
        let root = d.path().join("rt");
        let first = FakeWineBins::new(d.path().join("w"), d.path().join("s"));
        install_fake_runtime_tree(&root, &rt.spec, &first).unwrap();
        let second = FakeWineBins::new(d.path().join("w2"), d.path().join("s2"));
        let tree = install_fake_runtime_tree(&root, &rt.spec, &second).unwrap();
        assert_eq!(
            std::fs::read_link(tree.join("bin/wine")).unwrap(),
            d.path().join("w2")
        );
        assert_eq!(
            std::fs::read_link(tree.join(rt.spec.layout.wineserver.as_str())).unwrap(),
            d.path().join("s2")
        );
    }
}
