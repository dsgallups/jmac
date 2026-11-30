//! `DevArtifacts` (MILESTONES WP-0.4 task 5, ARCHITECTURE §19 "Dev artifacts"): a
//! `RuntimeProvider` and renderer source over the trees already extracted from sha-verified
//! archives in `$DEV/runtimes` and `$DEV/renderers` (spikes/INVENTORY.md), plus a minimal
//! template built on demand. It lets WP-1.2–1.5 and 1.8b accept in their own worktrees before
//! `artifacts import-local` lands. Nothing is downloaded.
//!
//! - **Where trees are.** A layout table maps catalog artifact ids to directories under `$DEV`
//!   (the INVENTORY "install path" column; [`DevArtifacts::with_layout`] adds or overrides one);
//!   an id that is not in the table is looked up as `<kind dir>/<name>`.
//! - **Integrity.** With [`DevArtifacts::verify_archives`], an artifact counts only when its
//!   archive in `$DEV/downloads` (found by the file name of its first URL) hashes to the catalog
//!   pin. Results are cached by path, size and mtime under `$DEV/it/cache/verified/`.
//! - **Templates.** [`DevArtifacts::template_at`] builds in a private directory
//!   `<base>/.<tmpl-id>.build-<pid>-<nanos>-<seq>`: `wineboot -i` through a `DirectWineExec` (with
//!   `mscoree,mshtml=d` during that step only, §9.1; 180 s deadline; the dev Wine lock), a drain
//!   (`wineserver -k` + a clean sweep), then `wintomac-prefix.toml` as the commit marker, and
//!   only then an atomic `rename` to `<base>/<tmpl-id>`. So `<base>/<tmpl-id>` is always
//!   complete, two worktrees building the same template at once never touch each other's
//!   directory (the loser of the rename discards its copy and uses the winner's), and an
//!   unfinished build is never reused (§5 rule 3); build dirs of dead builders are removed.
//!   [`DevArtifacts::cached_template`] keeps one template per runtime under
//!   `$DEV/it/cache/templates/` and [`DevArtifacts::clone_prefix`] makes APFS clones of it
//!   (`cp -c`) for each run, so a template is built once and runs cost no disk (a deliberate
//!   deviation from "a template per run under `$DEV/it/<run>`", which `template_at(run_dir)`
//!   still gives).

use crate::direct::{DirectWineExec, LockPolicy};
use crate::fixtures;
use crate::proc;
use async_trait::async_trait;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use wtm_model::catalog::Catalog;
use wtm_model::*;

/// `wineboot -i`'s deadline (§9.1: 180 s for the steps that run Wine).
pub const TEMPLATE_DEADLINE: Duration = Duration::from_secs(180);
/// The template revision `DevArtifacts` builds.
pub const DEV_TEMPLATE_REV: u32 = 1;

/// The INVENTORY install paths of the spike artifacts, relative to `$DEV`.
pub const DEFAULT_LAYOUT: [(&str, &str); 16] = [
    ("runtime/sikarugir-11.0_1", "runtimes/sikarugir-11.0_1"),
    (
        "runtime/gcenx-wine-devel-11.21",
        "runtimes/wine-devel-11.21",
    ),
    (
        "runtime/dappermint-winecx-gptk-4.8.1",
        "runtimes/winecx-gptk-4.8.1",
    ),
    ("renderer/dxmt-0.80", "renderers/dxmt-0.80"),
    (
        "renderer/dxvk-macos-1.10.3-repack-builtin",
        "renderers/dxvk-macos-1.10.3/repack-builtin",
    ),
    (
        "renderer/dxvk-macos-1.10.3-repack",
        "renderers/dxvk-macos-1.10.3/repack",
    ),
    (
        "renderer/dxvk-macos-1.10.3-20230507",
        "renderers/dxvk-macos-1.10.3/20230507",
    ),
    ("renderer/moltenvk-1.4.2", "renderers/moltenvk-1.4.2"),
    ("renderer/winemetalgl-3.9.0", "renderers/winemetalgl-3.9.0"),
    ("renderer/cnc-ddraw-7.1.0.0", "renderers/cnc-ddraw-7.1.0.0"),
    (
        "renderer/vkd3d-proton-macos-4.8-x86_64",
        "renderers/vkd3d-proton-macos-4.8/x86_64",
    ),
    (
        "renderer/vkd3d-proton-macos-4.8-arm64",
        "renderers/vkd3d-proton-macos-4.8/arm64",
    ),
    (
        "renderer/vkd3d-proton-macos-4.8-moltenvk",
        "renderers/vkd3d-proton-macos-4.8/moltenvk-universal",
    ),
    ("renderer/dxvk-3.1.1", "renderers/dxvk-3.1.1"),
    ("renderer/dxvk-3.1", "renderers/dxvk-3.1"),
    (
        "renderer/kosmickrisp-sdk-1.4.363.0",
        "renderers/kosmickrisp-sdk-1.4.363.0",
    ),
];

/// A `DevArtifacts` problem.
#[derive(Debug, thiserror::Error)]
pub enum DevArtifactsError {
    #[error("{id} is not in the catalog")]
    NotInCatalog { id: String },
    #[error("{id}: no extracted tree at {path}")]
    NoTree { id: String, path: PathBuf },
    #[error("{id}: no archive named {file} under {downloads}")]
    NoArchive {
        id: String,
        file: String,
        downloads: PathBuf,
    },
    #[error("{id}: archive {path} hashes to {actual}, the catalog pins {expected}")]
    DigestMismatch {
        id: String,
        path: PathBuf,
        expected: String,
        actual: String,
    },
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Model(String),
}

impl From<DevArtifactsError> for CoreError {
    fn from(e: DevArtifactsError) -> CoreError {
        match &e {
            DevArtifactsError::NotInCatalog { .. }
            | DevArtifactsError::NoTree { .. }
            | DevArtifactsError::NoArchive { .. } => CoreError::not_found(e.to_string()),
            DevArtifactsError::DigestMismatch { .. } => CoreError::integrity(e.to_string()),
            DevArtifactsError::Io(_) | DevArtifactsError::Model(_) => {
                CoreError::internal(e.to_string())
            }
        }
    }
}

/// A verified archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub path: PathBuf,
    pub sha256: Digest,
    /// Answered from the cache, without hashing.
    pub cached: bool,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct DevArtifacts {
    dev: PathBuf,
    catalog: Catalog,
    layout: BTreeMap<String, String>,
    verify: bool,
    lock: LockPolicy,
    session: Option<UserSession>,
}

fn io(what: &str, p: &Path, e: std::io::Error) -> DevArtifactsError {
    DevArtifactsError::Io(format!("{what} {}: {e}", p.display()))
}

impl DevArtifacts {
    /// Trees under `dev` (the dev data dir), described by `catalog`.
    pub fn new(dev: impl Into<PathBuf>, catalog: Catalog) -> DevArtifacts {
        DevArtifacts {
            dev: dev.into(),
            catalog,
            layout: DEFAULT_LAYOUT
                .iter()
                .map(|(i, p)| ((*i).to_owned(), (*p).to_owned()))
                .collect(),
            verify: false,
            lock: LockPolicy::FromEnv,
            session: None,
        }
    }

    /// The dev data dir from the environment (`$WINTOMAC_DEV`, else
    /// `$HOME/Library/Application Support/wintomac-dev`).
    pub fn from_env(catalog: Catalog) -> Result<DevArtifacts, DevArtifactsError> {
        let dev = crate::locks::dev_dir(&crate::locks::SystemHost::new())
            .map_err(|e| DevArtifactsError::Model(e.to_string()))?;
        Ok(DevArtifacts::new(dev, catalog))
    }

    /// Places artifact `id` at `<dev>/<rel>`.
    pub fn with_layout(mut self, id: &str, rel: &str) -> DevArtifacts {
        self.layout.insert(id.to_owned(), rel.to_owned());
        self
    }

    /// Requires every artifact's archive to match its catalog pin.
    pub fn verify_archives(mut self, on: bool) -> DevArtifacts {
        self.verify = on;
        self
    }

    /// The Wine lock policy of template builds (default: like the product, from the env).
    pub fn with_lock(mut self, lock: LockPolicy) -> DevArtifacts {
        self.lock = lock;
        self
    }

    /// The user session template builds run in (default: this process's).
    pub fn with_session(mut self, s: UserSession) -> DevArtifacts {
        self.session = Some(s);
        self
    }

    pub fn dev_dir(&self) -> &Path {
        &self.dev
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Where `id`'s tree should be (whether or not it exists).
    pub fn tree_path(&self, id: &ArtifactId) -> PathBuf {
        match self.layout.get(id.as_str()) {
            Some(rel) => self.dev.join(rel),
            None => self.dev.join(id.kind().dir()).join(id.name()),
        }
    }

    /// `id`'s extracted tree, if it exists.
    pub fn tree(&self, id: &ArtifactId) -> Option<PathBuf> {
        let p = self.tree_path(id);
        p.is_dir().then_some(p)
    }

    fn catalog_ref(&self, id: &ArtifactId) -> Result<ArtifactRef, DevArtifactsError> {
        self.catalog
            .artifact_ref(id)
            .ok_or_else(|| DevArtifactsError::NotInCatalog { id: id.to_string() })
    }

    /// The archive of `id` in `$DEV/downloads` (by the file name of its first URL), if present.
    pub fn archive(&self, id: &ArtifactId) -> Result<PathBuf, DevArtifactsError> {
        let prov = self
            .catalog
            .provenance(id)
            .ok_or_else(|| DevArtifactsError::NotInCatalog { id: id.to_string() })?;
        let url = prov.urls.first().cloned().unwrap_or_default();
        let file = url.rsplit('/').next().unwrap_or_default().to_owned();
        let downloads = self.dev.join("downloads");
        let found = std::fs::read_dir(&downloads).ok().and_then(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .map(|p| if p.is_dir() { p.join(&file) } else { p })
                .find(|p| p.is_file() && p.file_name().is_some_and(|n| n == file.as_str()))
        });
        found.ok_or(DevArtifactsError::NoArchive {
            id: id.to_string(),
            file,
            downloads,
        })
    }

    /// Checks `id`'s archive against its catalog pin (cached by path, size and mtime).
    pub fn verify_archive(&self, id: &ArtifactId) -> Result<Verified, DevArtifactsError> {
        let pin = self.catalog_ref(id)?.sha256;
        let path = self.archive(id)?;
        let meta = std::fs::metadata(&path).map_err(|e| io("stat", &path, e))?;
        let stamp = format!("{}\n{}\n{}\n", path.display(), meta.len(), meta.mtime());
        let cache = self.dev.join("it/cache/verified").join(pin.to_hex());
        if std::fs::read_to_string(&cache).is_ok_and(|c| c == stamp) {
            return Ok(Verified {
                path,
                sha256: pin,
                cached: true,
            });
        }
        let actual = sha256_file(&path)?;
        if actual != pin {
            return Err(DevArtifactsError::DigestMismatch {
                id: id.to_string(),
                path,
                expected: pin.to_hex(),
                actual: actual.to_hex(),
            });
        }
        if let Some(p) = cache.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::write(&cache, stamp);
        Ok(Verified {
            path,
            sha256: pin,
            cached: false,
        })
    }

    /// Whether `id` is usable: its tree exists (and, when verifying, its archive matches).
    pub fn available(&self, id: &ArtifactId) -> bool {
        self.tree(id).is_some() && (!self.verify || self.verify_archive(id).is_ok())
    }

    /// The installed facts of runtime `id`, its requirements resolved against their providers'
    /// trees.
    pub fn installed_runtime(
        &self,
        id: &ArtifactId,
    ) -> Result<InstalledRuntime, DevArtifactsError> {
        let check = |a: &ArtifactId| -> Result<PathBuf, DevArtifactsError> {
            if self.verify {
                self.verify_archive(a)?;
            }
            self.tree(a).ok_or_else(|| DevArtifactsError::NoTree {
                id: a.to_string(),
                path: self.tree_path(a),
            })
        };
        let spec = self
            .catalog
            .runtime_specs()
            .into_iter()
            .find(|r| &r.artifact.id == id)
            .ok_or_else(|| DevArtifactsError::NotInCatalog { id: id.to_string() })?;
        check(id)?;
        for r in &spec.requires {
            check(&r.artifact)?;
        }
        let mut rt = fixtures::installed_runtime(&self.catalog, id.as_str(), &|r| self.tree(&r.id))
            .map_err(|e| DevArtifactsError::Model(e.to_string()))?;
        if let Some(reg) = self.gst_registry(&rt.spec) {
            if let Some(dir) = reg.parent() {
                std::fs::create_dir_all(dir).map_err(|e| io("mkdir", dir, e))?;
            }
            let value =
                fixtures::unix_path(&reg).map_err(|e| DevArtifactsError::Model(e.message))?;
            let source = EnvSource::Runtime {
                artifact: rt.spec.artifact.id.clone(),
            };
            rt.base_env
                .set("GST_REGISTRY", value.as_str(), source)
                .map_err(|e| DevArtifactsError::Model(e.to_string()))?;
        }
        Ok(rt)
    }

    /// The GStreamer registry of a dev runtime that carries GStreamer, as the product's
    /// `wtm_runtime::facts` places it under a data root (§5 `cache/gstreamer/`, §11.3), here under
    /// `$DEV/cache/gstreamer/<runtime-name>-<provider-sha8>/registry.<arch>.bin`: every Wine process
    /// the harness starts (`wineboot -u` included) then scans into it, never into
    /// `$HOME/.cache/gstreamer-1.0` (contract-changes WP-1.7 item 30, WP-1.10).
    pub fn gst_registry(&self, spec: &RuntimeSpec) -> Option<PathBuf> {
        if spec.caps.gstreamer != Tri::Yes {
            return None;
        }
        let provider = match spec
            .requires
            .iter()
            .find(|r| r.role == ReqRole::DylibProvider)
        {
            Some(r) => self.catalog.artifact_ref(&r.artifact)?,
            None => spec.artifact.clone(),
        };
        Some(
            self.dev
                .join("cache/gstreamer")
                .join(format!("{}-{}", spec.artifact.id.name(), provider.sha8()))
                .join(format!("registry.{}.bin", spec.unix_arch.as_str())),
        )
    }

    /// The root of a renderer (or other non-runtime) artifact's tree.
    pub fn artifact_root(&self, id: &ArtifactId) -> Result<UnixPath, DevArtifactsError> {
        self.catalog_ref(id)?;
        if self.verify {
            self.verify_archive(id)?;
        }
        let p = self.tree(id).ok_or_else(|| DevArtifactsError::NoTree {
            id: id.to_string(),
            path: self.tree_path(id),
        })?;
        fixtures::unix_path(&p).map_err(|e| DevArtifactsError::Model(e.message))
    }

    /// The tree of renderer `renderer`'s artifact (`None` for a builtin).
    pub fn renderer_root(
        &self,
        renderer: &RendererId,
    ) -> Result<Option<UnixPath>, DevArtifactsError> {
        let entry = self
            .catalog
            .renderers
            .renderers
            .iter()
            .find(|r| &r.id == renderer)
            .ok_or_else(|| DevArtifactsError::NotInCatalog {
                id: renderer.to_string(),
            })?;
        match &entry.artifact {
            None => Ok(None),
            Some(a) => self.artifact_root(a).map(Some),
        }
    }

    /// Every usable runtime and renderer artifact, as the planner's `InstalledSet`.
    pub fn installed_set(&self) -> InstalledSet {
        let runtimes = self
            .catalog
            .runtime_specs()
            .into_iter()
            .filter_map(|s| self.installed_runtime(&s.artifact.id).ok())
            .collect();
        let artifacts = self
            .catalog
            .renderers
            .artifacts
            .iter()
            .filter_map(|a| {
                let root = self.artifact_root(&a.id).ok()?;
                Some(InstalledArtifact {
                    artifact: a.artifact_ref(),
                    kind: a.id.kind(),
                    root,
                })
            })
            .collect();
        InstalledSet {
            runtimes,
            artifacts,
        }
    }

    fn session(&self) -> Result<UserSession, CoreError> {
        match &self.session {
            Some(s) => Ok(s.clone()),
            None => fixtures::current_session(),
        }
    }

    /// A per-run directory `$DEV/it/<name>-<unix secs>-<pid>` (created).
    pub fn run_dir(&self, name: &str) -> Result<PathBuf, DevArtifactsError> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let dir = self
            .dev
            .join("it")
            .join(format!("{safe}-{secs}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| io("mkdir", &dir, e))?;
        Ok(dir)
    }

    /// Builds (or reuses, if its commit marker is there) a minimal template for `rt` at
    /// `<base>/<tmpl-id>`: `wineboot -i`, drain, `wintomac-prefix.toml`, all in a private build
    /// dir that is then renamed into place (see the module docs).
    pub async fn template_at(
        &self,
        rt: &InstalledRuntime,
        base: &Path,
    ) -> Result<InstalledPrefix, CoreError> {
        let id = TemplateId::for_runtime(&rt.spec.artifact, DEV_TEMPLATE_REV);
        let dir = base.join(id.to_string());
        if let Some(p) = marked_template(&dir, rt)? {
            return Ok(p);
        }
        std::fs::create_dir_all(base)
            .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", base.display())))?;
        remove_dead_builds(base, &id.to_string());
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let build = base.join(format!(
            ".{id}{BUILD_INFIX}{}-{nanos}-{seq}",
            std::process::id()
        ));
        let result = self.build_template(rt, &id, &build).await;
        let built = match result {
            Ok(p) => p,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&build);
                return Err(e);
            }
        };
        publish_template(&build, &dir, built, rt)
    }

    /// `wineboot -i` in `dir`, drain, then the commit marker.
    async fn build_template(
        &self,
        rt: &InstalledRuntime,
        id: &TemplateId,
        dir: &Path,
    ) -> Result<InstalledPrefix, CoreError> {
        let sync = if rt.spec.caps.msync {
            SyncMode::Msync
        } else {
            SyncMode::Server
        };
        let meta = fixtures::prefix_meta(id.prefix_id(), PrefixRole::Template, rt, sync);
        let prefix = InstalledPrefix::at(meta, fixtures::unix_path(dir)?);
        std::fs::create_dir_all(prefix.pfx.as_path())
            .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", prefix.pfx)))?;
        let exec = DirectWineExec::new(rt.clone(), self.session()?, dir.join("logs"))
            .with_lock(self.lock.clone());
        // Through the model trait, as `wtm-prefix`'s BuildTemplate will (the commit marker is
        // not written yet).
        let handle = PrefixProcesses::attach(&exec, &prefix, rt).await?;
        // `PrefixEnv::compose` merges this onto the prefix's own overrides (winedbg.exe=d stays).
        let mut extra = EnvSet::new();
        extra
            .set("WINEDLLOVERRIDES", "mscoree,mshtml=d", EnvSource::Plan)
            .map_err(|e| CoreError::internal(e.to_string()))?;
        let out = exec
            .run_tool_with_env(
                &handle,
                WineTool::Wineboot(WinebootMode::Init),
                TEMPLATE_DEADLINE,
                &extra,
            )
            .await;
        let drained = exec.drain().await;
        let out = out?;
        drained?;
        if out.timed_out || out.code != 0 {
            let tail = std::fs::read_to_string(out.log.as_path()).unwrap_or_default();
            return Err(CoreError::internal(format!(
                "wineboot -i failed (code {}, timed out {}): {}",
                out.code,
                out.timed_out,
                tail.lines().rev().take(5).collect::<Vec<_>>().join(" | ")
            )));
        }
        for must in ["system.reg", "user.reg", "drive_c/windows/system32"] {
            if !prefix.pfx.as_path().join(must).exists() {
                return Err(CoreError::internal(format!(
                    "wineboot -i left no {must} in {}",
                    prefix.pfx
                )));
            }
        }
        fixtures::write_prefix_meta(&prefix)?;
        Ok(prefix)
    }

    /// The template for `rt` under `$DEV/it/cache/templates/`, built once.
    pub async fn cached_template(
        &self,
        rt: &InstalledRuntime,
    ) -> Result<InstalledPrefix, CoreError> {
        self.template_at(rt, &self.dev.join("it/cache/templates"))
            .await
    }

    /// An APFS clone (`cp -c -R`) of `template` as scratch prefix `s-<name>-<rt8>` under
    /// `dest_dir`, with its own `wintomac-prefix.toml`.
    pub fn clone_prefix(
        &self,
        template: &InstalledPrefix,
        rt: &InstalledRuntime,
        dest_dir: &Path,
        name: &str,
    ) -> Result<InstalledPrefix, CoreError> {
        let p = fixtures::scratch_prefix(dest_dir, name, rt, template.meta.sync)?;
        let dir = p.dir.as_path();
        if dir.exists() {
            return Err(CoreError::conflict(format!(
                "{} already exists",
                dir.display()
            )));
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", dir.display())))?;
        let r = proc::run_captured(
            Command::new("/bin/cp")
                .args(["-c", "-R"])
                .arg(template.pfx.as_path())
                .arg(p.pfx.as_path()),
            Duration::from_secs(300),
        )
        .map_err(|e| CoreError::internal(format!("cp -c: {e}")))?;
        if !r.success() {
            let _ = std::fs::remove_dir_all(dir);
            return Err(CoreError::internal(format!(
                "cp -c -R failed: {}",
                r.stderr.trim()
            )));
        }
        let mut meta = p.meta.clone();
        meta.template = template.meta.template.clone();
        let p = InstalledPrefix::at(meta, p.dir.clone());
        fixtures::write_prefix_meta(&p)?;
        Ok(p)
    }
}

/// Infix of a template build dir: `.<tmpl-id>.build-<pid>-<nanos>-<seq>`.
const BUILD_INFIX: &str = ".build-";

/// The template at `dir`, if its commit marker is there and names `rt`.
fn marked_template(
    dir: &Path,
    rt: &InstalledRuntime,
) -> Result<Option<InstalledPrefix>, CoreError> {
    match fixtures::read_prefix_meta(dir) {
        Some(meta) if meta.runtime == rt.spec.artifact => {
            Ok(Some(InstalledPrefix::at(meta, fixtures::unix_path(dir)?)))
        }
        _ => Ok(None),
    }
}

/// Removes `<base>/.<id>.build-<pid>-*` dirs whose builder is dead (a crashed build).
fn remove_dead_builds(base: &Path, id: &str) {
    let prefix = format!(".{id}{BUILD_INFIX}");
    let Ok(rd) = std::fs::read_dir(base) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let pid = rest.split('-').next().and_then(|p| p.parse::<u32>().ok());
        if pid.is_some_and(|p| !crate::locks::pid_alive(p)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Renames the finished build into place. If another builder got there first, its (complete)
/// template wins and ours is discarded; an unmarked directory in the way cannot be a build in
/// progress (builds never happen in place), so it is junk and is replaced.
fn publish_template(
    build: &Path,
    dir: &Path,
    built: InstalledPrefix,
    rt: &InstalledRuntime,
) -> Result<InstalledPrefix, CoreError> {
    let place = |meta: PrefixMeta| -> Result<InstalledPrefix, CoreError> {
        Ok(InstalledPrefix::at(meta, fixtures::unix_path(dir)?))
    };
    for _ in 0..2 {
        match std::fs::rename(build, dir) {
            Ok(()) => return place(built.meta.clone()),
            Err(e) => {
                if let Some(theirs) = marked_template(dir, rt)? {
                    let _ = std::fs::remove_dir_all(build);
                    return Ok(theirs);
                }
                if !dir.exists() {
                    let _ = std::fs::remove_dir_all(build);
                    return Err(CoreError::internal(format!(
                        "rename {} to {}: {e}",
                        build.display(),
                        dir.display()
                    )));
                }
                std::fs::remove_dir_all(dir)
                    .map_err(|e| CoreError::internal(format!("remove {}: {e}", dir.display())))?;
            }
        }
    }
    let _ = std::fs::remove_dir_all(build);
    Err(CoreError::internal(format!(
        "could not move the template into {}",
        dir.display()
    )))
}

/// The sha256 of a file.
pub fn sha256_file(path: &Path) -> Result<Digest, DevArtifactsError> {
    let mut f = std::fs::File::open(path).map_err(|e| io("open", path, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| io("read", path, e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let out: [u8; 32] = h.finalize().into();
    Ok(Digest(out))
}

#[async_trait]
impl RuntimeProvider for DevArtifacts {
    /// The catalog's runtimes whose tree (and every provider's tree) is under `$DEV`.
    fn offers(&self, catalog: &Catalog) -> Vec<RuntimeSpec> {
        catalog
            .runtime_specs()
            .into_iter()
            .filter(|s| {
                self.available(&s.artifact.id)
                    && s.requires.iter().all(|r| self.available(&r.artifact))
            })
            .collect()
    }

    async fn provision(
        &self,
        spec: &RuntimeSpec,
        cx: &JobCx,
    ) -> Result<InstalledRuntime, CoreError> {
        cx.check_cancelled()?;
        let pinned = self.catalog_ref(&spec.artifact.id)?;
        if pinned != spec.artifact {
            return Err(CoreError::integrity(format!(
                "{} is pinned to {} in this catalog, not {}",
                spec.artifact.id,
                pinned.sha8(),
                spec.artifact.sha8()
            )));
        }
        if !self.offers(&self.catalog).iter().any(|s| s == spec) {
            return Err(CoreError::not_found(format!(
                "{} has no usable tree under {}",
                spec.artifact.id,
                self.dev.display()
            )));
        }
        cx.progress.step(1, 1, "adopt");
        let rt = self.installed_runtime(&spec.artifact.id)?;
        cx.check_cancelled()?;
        Ok(rt)
    }
}
