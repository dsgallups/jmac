//! `InstalledRuntime` facts (MILESTONES WP-1.2 task 1, ARCHITECTURE §8.2, §11.3).
//!
//! [`installed_runtime`] resolves a catalog `RuntimeSpec` against the installed trees:
//! - the loader, `ntdll.so` and `wineserver` from the spec's layout, each checked to be a file;
//! - every requirement (`DylibProvider`) resolved against its provider's tree: `subpath`, then each
//!   of `extra_subpaths` in order, then `append` (CCR-0R.2-1); every directory checked, and every
//!   `must_reach` name checked to be a process this lane starts (`wine`, `wineserver`): both get
//!   the same `PrefixEnv`, so a variable in it reaches both by construction;
//! - `base_env`: the lane quirks (`SikarugirAppWine11=1`), plus `GST_REGISTRY` for a runtime that
//!   carries GStreamer (§5 `cache/gstreamer/`, §11.3): its cache is keyed by the runtime and the
//!   artifact whose GStreamer it loads (the dylib provider, else the runtime itself), so it never
//!   lands in `$HOME/.cache` and survives template rebuilds.

use crate::error::RuntimeError;
use crate::trees::ArtifactTrees;
use std::path::{Path, PathBuf};
use wtm_model::catalog::Catalog;
use wtm_model::{
    ArtifactRef, EnvSource, InstalledRuntime, ReqRole, ResolvedRequirements, RuntimeSpec, Tri,
    UnixPath,
};

/// The variable that names GStreamer's registry file.
pub const GST_REGISTRY: &str = "GST_REGISTRY";

/// The processes a requirement's `must_reach` may name (both get the prefix's one `PrefixEnv`).
pub const REACHABLE: [&str; 2] = ["wine", "wineserver"];

/// The installed facts of `spec`: its tree and every requirement's provider tree located through
/// `trees`, the providers' pins taken from `catalog`, and `GST_REGISTRY` under `data`.
pub fn installed_runtime(
    spec: &RuntimeSpec,
    catalog: &Catalog,
    trees: &dyn ArtifactTrees,
    data: &Path,
) -> Result<InstalledRuntime, RuntimeError> {
    let id = spec.artifact.id.to_string();
    let root = trees
        .root(&spec.artifact)
        .ok_or_else(|| RuntimeError::NotInstalled {
            id: id.clone(),
            path: trees.expected(&spec.artifact).unwrap_or_default(),
        })?;
    let mut resolved = Vec::new();
    for req in &spec.requires {
        for name in &req.must_reach {
            if !REACHABLE.contains(&name.as_str()) {
                return Err(RuntimeError::UnknownMustReach {
                    id: id.clone(),
                    env: req.env.clone(),
                    name: name.clone(),
                });
            }
        }
        let provider =
            catalog
                .artifact_ref(&req.artifact)
                .ok_or_else(|| RuntimeError::NotInCatalog {
                    id: req.artifact.to_string(),
                })?;
        let proot = trees
            .root(&provider)
            .ok_or_else(|| RuntimeError::ProviderNotInstalled {
                runtime: id.clone(),
                provider: req.artifact.to_string(),
            })?;
        resolved.push(req.resolve(&proot));
    }
    let mut rt = InstalledRuntime::from_root(spec.clone(), root, ResolvedRequirements(resolved))
        .map_err(|e| RuntimeError::Model {
            id: id.clone(),
            message: e.to_string(),
        })?;
    if let Some(reg) = gst_registry(data, spec, catalog) {
        let value = UnixPath::new(&reg).map_err(|e| RuntimeError::Model {
            id: id.clone(),
            message: e.to_string(),
        })?;
        rt.base_env
            .set(
                GST_REGISTRY,
                value.as_str(),
                EnvSource::Runtime {
                    artifact: spec.artifact.id.clone(),
                },
            )
            .map_err(|e| RuntimeError::Model {
                id: id.clone(),
                message: e.to_string(),
            })?;
    }
    check_on_disk(&rt)?;
    Ok(rt)
}

/// Every file and directory the facts name exists: the loader, `ntdll.so`, `wineserver`, and each
/// requirement's directories.
pub fn check_on_disk(rt: &InstalledRuntime) -> Result<(), RuntimeError> {
    let id = rt.spec.artifact.id.to_string();
    for (what, p) in [
        ("the loader", &rt.loader),
        ("ntdll.so", &rt.ntdll),
        ("wineserver", &rt.wineserver),
    ] {
        if !p.as_path().is_file() {
            return Err(RuntimeError::MissingFile {
                id,
                what,
                path: p.as_path().to_path_buf(),
            });
        }
    }
    for r in &rt.requires.0 {
        for (what, p) in std::iter::once(("a requirement directory", &r.path)).chain(
            r.extra_paths
                .iter()
                .map(|p| ("a requirement's extra directory", p)),
        ) {
            if !p.as_path().is_dir() {
                return Err(RuntimeError::MissingFile {
                    id,
                    what,
                    path: p.as_path().to_path_buf(),
                });
            }
        }
    }
    Ok(())
}

/// The artifact whose GStreamer a runtime loads: its dylib provider when it has one, else the
/// runtime itself (a self-contained runtime with GStreamer, Gcenx or dappermint); `None` when the
/// runtime carries no GStreamer (`caps.gstreamer` other than yes).
pub fn gstreamer_provider(spec: &RuntimeSpec, catalog: &Catalog) -> Option<ArtifactRef> {
    if spec.caps.gstreamer != Tri::Yes {
        return None;
    }
    match spec
        .requires
        .iter()
        .find(|r| r.role == ReqRole::DylibProvider)
    {
        Some(r) => catalog.artifact_ref(&r.artifact),
        None => Some(spec.artifact.clone()),
    }
}

/// `<data>/cache/gstreamer/<runtime-name>-<provider-sha8>/registry.<arch>.bin` (§5, §11.3), for a
/// runtime that carries GStreamer.
pub fn gst_registry(data: &Path, spec: &RuntimeSpec, catalog: &Catalog) -> Option<PathBuf> {
    let provider = gstreamer_provider(spec, catalog)?;
    Some(
        data.join("cache/gstreamer")
            .join(format!("{}-{}", spec.artifact.id.name(), provider.sha8()))
            .join(format!("registry.{}.bin", spec.unix_arch.as_str())),
    )
}

/// The `GST_REGISTRY` file a runtime's processes use, if any.
pub fn registry_file(rt: &InstalledRuntime) -> Option<PathBuf> {
    rt.base_env.get(GST_REGISTRY).map(PathBuf::from)
}

/// Creates the directory of the runtime's `GST_REGISTRY` file (GStreamer writes the file, not
/// necessarily its parents).
pub fn ensure_cache_dirs(rt: &InstalledRuntime) -> Result<(), RuntimeError> {
    if let Some(dir) = registry_file(rt).as_deref().and_then(Path::parent) {
        std::fs::create_dir_all(dir)
            .map_err(|e| RuntimeError::Io(format!("mkdir {}: {e}", dir.display())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trees::{FnTrees, StoreTrees, mark_committed, store_path, unmark};
    use wtm_testkit::fixtures;

    fn catalog() -> Catalog {
        fixtures::fixture_catalog()
    }

    fn spec(c: &Catalog, id: &str) -> RuntimeSpec {
        c.runtime_specs()
            .into_iter()
            .find(|s| s.artifact.id.as_str() == id)
            .unwrap()
    }

    /// Lays out the files the facts check for `spec` (and its providers) in the store layout.
    fn lay_out(data: &Path, c: &Catalog, spec: &RuntimeSpec) {
        let root = store_path(data, &spec.artifact);
        let tree = root.join(spec.layout.root.as_str());
        for f in [
            &spec.layout.loader,
            &spec.layout.ntdll,
            &spec.layout.wineserver,
        ] {
            let p = tree.join(f.as_str());
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"").unwrap();
        }
        mark_committed(&root, &spec.artifact);
        for r in &spec.requires {
            let pref = c.artifact_ref(&r.artifact).unwrap();
            let proot = store_path(data, &pref);
            for s in std::iter::once(&r.subpath).chain(&r.extra_subpaths) {
                std::fs::create_dir_all(proot.join(s.as_str())).unwrap();
            }
            mark_committed(&proot, &pref);
        }
    }

    #[test]
    fn sikarugir_facts_carry_the_provider_and_gst_registry() {
        let d = tempfile::tempdir().unwrap();
        let c = catalog();
        let s = spec(&c, fixtures::SIKARUGIR);
        lay_out(d.path(), &c, &s);
        let rt = installed_runtime(&s, &c, &StoreTrees::new(d.path()), d.path()).unwrap();
        assert!(
            rt.loader
                .as_str()
                .ends_with("wswine.bundle/lib/wine/x86_64-unix/wine")
        );
        assert!(
            rt.wineserver
                .as_str()
                .ends_with("wswine.bundle/bin/wineserver")
        );
        assert_eq!(rt.base_env.get("SikarugirAppWine11"), Some("1"));
        let gst = rt.base_env.get(GST_REGISTRY).unwrap();
        assert_eq!(
            gst,
            d.path()
                .join("cache/gstreamer/sikarugir-11.0_1-9909b486/registry.x86_64.bin")
                .to_str()
                .unwrap()
        );
        let req = &rt.requires.0[0];
        assert_eq!(req.env, "DYLD_FALLBACK_LIBRARY_PATH");
        assert_eq!(req.must_reach, ["wine", "wineserver"]);
        assert_eq!(req.extra_paths.len(), 1);
        assert!(
            req.value
                .ends_with("/GStreamer.framework/Libraries:/usr/lib")
        );
        // The facts build a PrefixEnv that carries both (wine and wineserver get the same one).
        ensure_cache_dirs(&rt).unwrap();
        assert!(Path::new(gst).parent().unwrap().is_dir());
        assert_eq!(registry_file(&rt).unwrap(), PathBuf::from(gst));
    }

    #[test]
    fn self_contained_gstreamer_runtimes_key_the_registry_on_themselves() {
        let c = catalog();
        let g = spec(&c, fixtures::GCENX);
        let p = gst_registry(Path::new("/d"), &g, &c).unwrap();
        assert_eq!(
            p,
            Path::new("/d/cache/gstreamer/gcenx-wine-devel-11.21-9909b486/registry.x86_64.bin")
        );
        let mut none = g.clone();
        none.caps.gstreamer = Tri::Unknown;
        assert!(gst_registry(Path::new("/d"), &none, &c).is_none());
    }

    #[test]
    fn missing_pieces_are_typed_errors() {
        let d = tempfile::tempdir().unwrap();
        let c = catalog();
        let s = spec(&c, fixtures::SIKARUGIR);
        let trees = StoreTrees::new(d.path());
        assert!(matches!(
            installed_runtime(&s, &c, &trees, d.path()),
            Err(RuntimeError::NotInstalled { .. })
        ));
        lay_out(d.path(), &c, &s);
        // No provider receipt.
        let gref = c.artifact_ref(&s.requires[0].artifact).unwrap();
        unmark(&store_path(d.path(), &gref));
        assert!(matches!(
            installed_runtime(&s, &c, &trees, d.path()),
            Err(RuntimeError::ProviderNotInstalled { .. })
        ));
        mark_committed(&store_path(d.path(), &gref), &gref);
        // A missing GStreamer directory in the provider (CCR-0R.2-1).
        let extra = store_path(d.path(), &gref).join(s.requires[0].extra_subpaths[0].as_str());
        std::fs::remove_dir_all(&extra).unwrap();
        let e = installed_runtime(&s, &c, &trees, d.path()).unwrap_err();
        assert!(matches!(e, RuntimeError::MissingFile { .. }), "{e}");
        std::fs::create_dir_all(&extra).unwrap();
        // A missing wineserver.
        let ws = store_path(d.path(), &s.artifact)
            .join(s.layout.root.as_str())
            .join(s.layout.wineserver.as_str());
        std::fs::remove_file(&ws).unwrap();
        let e = installed_runtime(&s, &c, &trees, d.path()).unwrap_err();
        assert!(
            matches!(
                e,
                RuntimeError::MissingFile {
                    what: "wineserver",
                    ..
                }
            ),
            "{e}"
        );
        assert_eq!(
            wtm_model::CoreError::from(e).kind,
            wtm_model::ErrorKind::Integrity
        );
    }

    #[test]
    fn must_reach_names_only_lane_processes() {
        let d = tempfile::tempdir().unwrap();
        let c = catalog();
        let mut s = spec(&c, fixtures::SIKARUGIR);
        s.requires[0].must_reach.push("steam".into());
        let trees = FnTrees(|_: &ArtifactRef| UnixPath::new("/nowhere").ok());
        assert!(matches!(
            installed_runtime(&s, &c, &trees, d.path()),
            Err(RuntimeError::UnknownMustReach { .. })
        ));
    }
}
