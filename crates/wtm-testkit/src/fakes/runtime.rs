//! `FakeRuntimeProvider`.

use super::lock;
use crate::fixtures::{self, FakeWineBins};
use async_trait::async_trait;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use wtm_model::catalog::Catalog;
use wtm_model::*;

/// Offers the catalog's runtimes that fit this Mac (`min_macos`) and are not marked unavailable,
/// and "provisions" them under `<data>/artifacts/runtimes/<name>-<sha8>` (reporting progress and
/// an `ArtifactEvent::Installed`). With [`FakeRuntimeProvider::with_fake_binaries`] the installed
/// tree's `wine`/`wineserver` are the fake binaries, so the result can run tools.
#[derive(Debug)]
pub struct FakeRuntimeProvider {
    catalog: Catalog,
    data: PathBuf,
    macos: MacVersion,
    bins: Option<FakeWineBins>,
    unavailable: Mutex<BTreeSet<ArtifactId>>,
    fail: Mutex<BTreeMap<ArtifactId, CoreError>>,
    provisioned: Mutex<Vec<ArtifactId>>,
}

impl FakeRuntimeProvider {
    /// The fixture catalog on macOS 26.6, installing under `data`.
    pub fn new(data: impl Into<PathBuf>) -> FakeRuntimeProvider {
        FakeRuntimeProvider::with_catalog(
            fixtures::fixture_catalog(),
            data,
            MacVersion::new(26, 6, 0),
        )
    }

    pub fn with_catalog(
        catalog: Catalog,
        data: impl Into<PathBuf>,
        macos: MacVersion,
    ) -> FakeRuntimeProvider {
        FakeRuntimeProvider {
            catalog,
            data: data.into(),
            macos,
            bins: None,
            unavailable: Mutex::new(BTreeSet::new()),
            fail: Mutex::new(BTreeMap::new()),
            provisioned: Mutex::new(Vec::new()),
        }
    }

    pub fn with_fake_binaries(mut self, bins: FakeWineBins) -> FakeRuntimeProvider {
        self.bins = Some(bins);
        self
    }

    /// Stops offering `id` (as if its archive were unreachable on this Mac).
    pub fn make_unavailable(&self, id: ArtifactId) {
        lock(&self.unavailable).insert(id);
    }

    /// Makes the next provision of `id` fail with `err`.
    pub fn fail_next(&self, id: ArtifactId, err: CoreError) {
        lock(&self.fail).insert(id, err);
    }

    pub fn provisioned(&self) -> Vec<ArtifactId> {
        lock(&self.provisioned).clone()
    }

    fn offered(&self, c: &Catalog) -> Vec<RuntimeSpec> {
        let gone = lock(&self.unavailable).clone();
        c.runtime_specs()
            .into_iter()
            .filter(|r| r.min_macos <= self.macos && !gone.contains(&r.artifact.id))
            .filter(|r| {
                r.requires
                    .iter()
                    .all(|q| !gone.contains(&q.artifact) && c.artifact_ref(&q.artifact).is_some())
            })
            .collect()
    }
}

#[async_trait]
impl RuntimeProvider for FakeRuntimeProvider {
    fn offers(&self, catalog: &Catalog) -> Vec<RuntimeSpec> {
        self.offered(catalog)
    }

    async fn provision(
        &self,
        spec: &RuntimeSpec,
        cx: &JobCx,
    ) -> Result<InstalledRuntime, CoreError> {
        cx.check_cancelled()?;
        if !self.offered(&self.catalog).iter().any(|r| r == spec) {
            return Err(CoreError::not_found(format!(
                "runtime {} is not offered on this Mac",
                spec.artifact.id
            )));
        }
        if let Some(e) = lock(&self.fail).remove(&spec.artifact.id) {
            return Err(e);
        }
        cx.progress.step(1, 2, "fetch");
        cx.progress.bytes("fetch", 1024, Some(1024));
        cx.check_cancelled()?;
        cx.progress.step(2, 2, "extract");
        let data = self.data.clone();
        let rt = fixtures::installed_runtime(&self.catalog, spec.artifact.id.as_str(), &|r| {
            Some(fixtures::artifact_root(&data, r))
        })
        .map_err(|e| CoreError::internal(e.to_string()))?;
        let io = |e: std::io::Error| CoreError::internal(format!("lay out {}: {e}", rt.root));
        if let Some(bins) = &self.bins {
            fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, bins).map_err(io)?;
        } else {
            std::fs::create_dir_all(rt.tree().as_path()).map_err(io)?;
        }
        for r in &rt.requires.0 {
            std::fs::create_dir_all(r.path.as_path()).map_err(io)?;
            for p in &r.extra_paths {
                std::fs::create_dir_all(p.as_path()).map_err(io)?;
            }
        }
        cx.events
            .emit(CoreEvent::Artifact(ArtifactEvent::Installed {
                artifact: spec.artifact.clone(),
            }));
        lock(&self.provisioned).push(spec.artifact.id.clone());
        Ok(rt)
    }
}
