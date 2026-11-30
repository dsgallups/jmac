//! The runtime providers (MILESTONES WP-1.2 task 2, ARCHITECTURE §8.2, §23).
//!
//! One [`LaneProvider`] per lane family; each offers the catalog runtimes of its family that this
//! Mac can run and provisions them from the installed trees (the install transaction of §8.1 is
//! WP-1.1's; provisioning here is "compute and check the installed facts"). The self-built lane
//! (M7) drops in as another family.
//!
//! | Family | Catalog ids | Gate |
//! |---|---|---|
//! | Sikarugir | `runtime/sikarugir-*` | `min_macos` |
//! | Gcenx | `runtime/gcenx-wine-devel-*` | `min_macos` |
//! | dappermint | `runtime/dappermint-winecx-gptk-*` | macOS ≥ 26 (its `wine`, `wineserver` and `winemac.so` are minos 26.0) and `min_macos` |

use crate::error::RuntimeError;
use crate::facts::{ensure_cache_dirs, installed_runtime};
use crate::trees::ArtifactTrees;
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::Arc;
use wtm_model::catalog::Catalog;
use wtm_model::{
    ArtifactId, CoreError, InstalledRuntime, JobCx, MacVersion, RuntimeProvider, RuntimeSpec,
};

/// A family of runtimes one provider serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaneFamily {
    /// Sikarugir's CX builds: the primary lane (games and the Steam prefix).
    Sikarugir,
    /// Gcenx's upstream wine-devel: Sikarugir's dylib provider and the upstream lane.
    Gcenx,
    /// dappermint's winecx-gptk: the CX fallback, macOS ≥ 26 only, installed on demand.
    Dappermint,
}

impl LaneFamily {
    pub const ALL: [LaneFamily; 3] = [
        LaneFamily::Sikarugir,
        LaneFamily::Gcenx,
        LaneFamily::Dappermint,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LaneFamily::Sikarugir => "sikarugir",
            LaneFamily::Gcenx => "gcenx",
            LaneFamily::Dappermint => "dappermint",
        }
    }

    fn id_prefix(self) -> &'static str {
        match self {
            LaneFamily::Sikarugir => "sikarugir-",
            LaneFamily::Gcenx => "gcenx-wine-devel-",
            LaneFamily::Dappermint => "dappermint-winecx-gptk-",
        }
    }

    /// Whether `id` is one of this family's runtimes.
    pub fn serves(self, id: &ArtifactId) -> bool {
        id.kind() == wtm_model::ArtifactKind::Runtime && id.name().starts_with(self.id_prefix())
    }

    /// The family a runtime id belongs to.
    pub fn of(id: &ArtifactId) -> Option<LaneFamily> {
        LaneFamily::ALL.into_iter().find(|f| f.serves(id))
    }

    /// The family's own floor, beyond each entry's `min_macos`.
    pub fn min_host(self) -> Option<MacVersion> {
        match self {
            LaneFamily::Dappermint => Some(MacVersion::new(26, 0, 0)),
            LaneFamily::Sikarugir | LaneFamily::Gcenx => None,
        }
    }

    /// Whether a spec of this family runs on `host`.
    pub fn runs_on(self, spec: &RuntimeSpec, host: MacVersion) -> bool {
        host >= spec.min_macos && self.min_host().is_none_or(|m| host >= m)
    }
}

/// A `RuntimeProvider` for one lane family over installed trees.
#[derive(Clone)]
pub struct LaneProvider {
    family: LaneFamily,
    catalog: Catalog,
    trees: Arc<dyn ArtifactTrees>,
    data: PathBuf,
    host: MacVersion,
}

impl std::fmt::Debug for LaneProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaneProvider")
            .field("family", &self.family)
            .field("data", &self.data)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl LaneProvider {
    /// `catalog` gives the providers' pins; `trees` locates installed artifacts; `data` is the
    /// data root (`GST_REGISTRY` lives under it); `host` is this Mac's macOS version.
    pub fn new(
        family: LaneFamily,
        catalog: Catalog,
        trees: Arc<dyn ArtifactTrees>,
        data: impl Into<PathBuf>,
        host: MacVersion,
    ) -> LaneProvider {
        LaneProvider {
            family,
            catalog,
            trees,
            data: data.into(),
            host,
        }
    }

    pub fn family(&self) -> LaneFamily {
        self.family
    }

    /// Provisions synchronously (the async trait method wraps this).
    pub fn provision_now(&self, spec: &RuntimeSpec) -> Result<InstalledRuntime, RuntimeError> {
        let id = spec.artifact.id.to_string();
        if !self.family.serves(&spec.artifact.id) {
            return Err(RuntimeError::NotOffered {
                id,
                family: self.family.name(),
            });
        }
        let pinned = self
            .catalog
            .artifact_ref(&spec.artifact.id)
            .ok_or_else(|| RuntimeError::NotInCatalog { id: id.clone() })?;
        if pinned != spec.artifact {
            return Err(RuntimeError::Model {
                id,
                message: format!(
                    "the catalog pins {}, not {}",
                    pinned.sha8(),
                    spec.artifact.sha8()
                ),
            });
        }
        if !self.family.runs_on(spec, self.host) {
            let needs = self
                .family
                .min_host()
                .map_or(spec.min_macos, |m| m.max(spec.min_macos));
            return Err(RuntimeError::MacosTooOld {
                id,
                needs: needs.to_string(),
                host: self.host.to_string(),
            });
        }
        let rt = installed_runtime(spec, &self.catalog, self.trees.as_ref(), &self.data)?;
        ensure_cache_dirs(&rt)?;
        Ok(rt)
    }
}

#[async_trait]
impl RuntimeProvider for LaneProvider {
    fn offers(&self, catalog: &Catalog) -> Vec<RuntimeSpec> {
        catalog
            .runtime_specs()
            .into_iter()
            .filter(|s| self.family.serves(&s.artifact.id) && self.family.runs_on(s, self.host))
            .collect()
    }

    async fn provision(
        &self,
        spec: &RuntimeSpec,
        cx: &JobCx,
    ) -> Result<InstalledRuntime, CoreError> {
        cx.check_cancelled()?;
        cx.progress.step(1, 1, "runtime facts");
        let rt = self.provision_now(spec)?;
        cx.check_cancelled()?;
        Ok(rt)
    }
}

/// One provider per lane family, all over the same trees.
pub fn product_providers(
    catalog: &Catalog,
    trees: Arc<dyn ArtifactTrees>,
    data: impl Into<PathBuf>,
    host: MacVersion,
) -> Vec<Arc<dyn RuntimeProvider>> {
    let data = data.into();
    LaneFamily::ALL
        .into_iter()
        .map(|f| {
            Arc::new(LaneProvider::new(
                f,
                catalog.clone(),
                trees.clone(),
                data.clone(),
                host,
            )) as Arc<dyn RuntimeProvider>
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trees::{FnTrees, StoreTrees};
    use wtm_model::{ArtifactRef, UnixPath};
    use wtm_testkit::fixtures;

    fn provider(family: LaneFamily, host: MacVersion) -> LaneProvider {
        let trees: Arc<dyn ArtifactTrees> = Arc::new(StoreTrees::new("/nonexistent"));
        LaneProvider::new(
            family,
            fixtures::fixture_catalog(),
            trees,
            "/nonexistent",
            host,
        )
    }

    #[test]
    fn each_family_offers_its_own_runtimes() {
        let c = fixtures::fixture_catalog();
        let tahoe = MacVersion::new(26, 6, 0);
        let ids = |f| {
            provider(f, tahoe)
                .offers(&c)
                .into_iter()
                .map(|s| s.artifact.id.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(LaneFamily::Sikarugir), [fixtures::SIKARUGIR]);
        assert_eq!(ids(LaneFamily::Gcenx), [fixtures::GCENX]);
        assert_eq!(
            ids(LaneFamily::Dappermint),
            ["runtime/dappermint-winecx-gptk-4.8.1"]
        );
        for s in c.runtime_specs() {
            assert!(
                LaneFamily::of(&s.artifact.id).is_some(),
                "{}",
                s.artifact.id
            );
        }
    }

    #[test]
    fn dappermint_is_gated_on_macos_26() {
        let c = fixtures::fixture_catalog();
        let sequoia = MacVersion::new(15, 5, 0);
        assert!(
            provider(LaneFamily::Dappermint, sequoia)
                .offers(&c)
                .is_empty()
        );
        assert_eq!(provider(LaneFamily::Sikarugir, sequoia).offers(&c).len(), 1);
        let spec = c
            .runtime_specs()
            .into_iter()
            .find(|s| LaneFamily::Dappermint.serves(&s.artifact.id))
            .unwrap();
        // Even with a catalog entry that claimed 15.0, the family floor holds.
        let mut lax = spec.clone();
        lax.min_macos = MacVersion::FLOOR;
        assert!(!LaneFamily::Dappermint.runs_on(&lax, sequoia));
        let e = provider(LaneFamily::Dappermint, sequoia)
            .provision_now(&spec)
            .unwrap_err();
        assert!(matches!(e, RuntimeError::MacosTooOld { .. }), "{e}");
    }

    #[tokio::test]
    async fn provision_resolves_the_installed_facts() {
        let d = tempfile::tempdir().unwrap();
        let bins = fixtures::FakeWineBins::new(d.path().join("w"), d.path().join("s"));
        std::fs::write(&bins.wine, b"").unwrap();
        std::fs::write(&bins.wineserver, b"").unwrap();
        let c = fixtures::fixture_catalog();
        let data = d.path().to_path_buf();
        // Sikarugir and its provider, laid out as fixtures do.
        let rt = fixtures::sikarugir(&data);
        fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, &bins).unwrap();
        let gl = &rt.spec.requires[0];
        for s in std::iter::once(&gl.subpath).chain(&gl.extra_subpaths) {
            let pref = c.artifact_ref(&gl.artifact).unwrap();
            std::fs::create_dir_all(fixtures::artifact_root(&data, &pref).join(s.as_str()))
                .unwrap();
        }
        let root_data = data.clone();
        let trees: Arc<dyn ArtifactTrees> = Arc::new(FnTrees(move |a: &ArtifactRef| {
            UnixPath::new(fixtures::artifact_root(&root_data, a)).ok()
        }));
        let p = LaneProvider::new(
            LaneFamily::Sikarugir,
            c.clone(),
            trees,
            &data,
            MacVersion::new(26, 0, 0),
        );
        let spec = p.offers(&c).remove(0);
        let got = p.provision(&spec, &JobCx::detached()).await.unwrap();
        assert_eq!(got.root, rt.root);
        assert!(got.base_env.get("GST_REGISTRY").is_some());
        // Another family refuses it.
        let other = LaneProvider::new(
            LaneFamily::Gcenx,
            c,
            Arc::new(StoreTrees::new(&data)),
            &data,
            MacVersion::new(26, 0, 0),
        );
        assert!(matches!(
            other.provision_now(&spec),
            Err(RuntimeError::NotOffered { .. })
        ));
        let all = product_providers(
            &fixtures::fixture_catalog(),
            Arc::new(StoreTrees::new(&data)),
            &data,
            MacVersion::new(26, 0, 0),
        );
        assert_eq!(all.len(), 3);
    }
}
