//! `RuntimeProvider` contract (ARCHITECTURE §4, §8): offers come from the catalog, provisioned
//! facts match their spec and can host a prefix, cancellation stops it.

use super::assert_cancelled;
use crate::fixtures;
use std::sync::Arc;
use wtm_model::catalog::Catalog;
use wtm_model::*;

/// What the `runtime_provider` cases need.
pub trait RuntimeProviderHarness {
    fn provider(&self) -> Arc<dyn RuntimeProvider>;
    /// The catalog the provider offers from.
    fn catalog(&self) -> Catalog;
    /// A catalog runtime this provider must refuse on this Mac, if the harness has one (an
    /// unavailable artifact, a `min_macos` above the host).
    fn refused(&self) -> Option<RuntimeSpec>;
    /// A scratch directory for the prefix check.
    fn scratch(&self) -> std::path::PathBuf;
}

pub const CASES: &[&str] = &[
    "offers_only_catalog_runtimes",
    "provision_returns_the_facts_of_the_spec",
    "provisioned_runtime_builds_a_prefix_env",
    "cancelled_job_provisions_nothing",
    "unoffered_spec_is_refused",
];

fn first_offer<H: RuntimeProviderHarness>(h: &H) -> RuntimeSpec {
    match h.provider().offers(&h.catalog()).into_iter().next() {
        Some(s) => s,
        None => panic!("the provider offers no runtime from the harness catalog"),
    }
}

/// Every offered spec is one of the catalog's runtimes, unchanged.
pub async fn offers_only_catalog_runtimes<H: RuntimeProviderHarness>(h: &H) {
    let catalog = h.catalog();
    let all = catalog.runtime_specs();
    let offers = h.provider().offers(&catalog);
    assert!(!offers.is_empty(), "no offers");
    for o in &offers {
        assert!(
            all.contains(o),
            "{} is not a catalog runtime",
            o.artifact.id
        );
    }
}

/// `provision` returns facts for exactly that spec: its files under its root, every requirement
/// resolved.
pub async fn provision_returns_the_facts_of_the_spec<H: RuntimeProviderHarness>(h: &H) {
    let spec = first_offer(h);
    let rt = h
        .provider()
        .provision(&spec, &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision {}: {e:?}", spec.artifact.id));
    assert_eq!(rt.spec, spec);
    for p in [&rt.loader, &rt.ntdll, &rt.wineserver] {
        assert!(p.starts_with(&rt.root), "{p} is not under {}", rt.root);
    }
    for req in &spec.requires {
        assert!(
            rt.requires
                .0
                .iter()
                .any(|r| r.artifact == req.artifact && r.env == req.env),
            "requirement {} ({}) is not resolved",
            req.artifact,
            req.env
        );
    }
}

/// The installed facts are enough to build a `PrefixEnv` (the only way processes get an env).
pub async fn provisioned_runtime_builds_a_prefix_env<H: RuntimeProviderHarness>(h: &H) {
    let spec = first_offer(h);
    let rt = h
        .provider()
        .provision(&spec, &JobCx::detached())
        .await
        .unwrap_or_else(|e| panic!("provision: {e:?}"));
    let sync = if rt.spec.caps.msync {
        SyncMode::Msync
    } else {
        SyncMode::Server
    };
    let prefix = fixtures::scratch_prefix(&h.scratch(), "contract", &rt, sync)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let env = PrefixEnv::new(&prefix, &rt, &rt.requires).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(env.get("WINESERVER"), Some(rt.wineserver.as_str()));
}

/// A cancelled job provisions nothing.
pub async fn cancelled_job_provisions_nothing<H: RuntimeProviderHarness>(h: &H) {
    let spec = first_offer(h);
    let cx = JobCx::detached();
    cx.cancel.cancel();
    assert_cancelled(h.provider().provision(&spec, &cx).await);
}

/// A spec the provider does not offer is refused (`NotFound` or `Unsupported`), never installed.
pub async fn unoffered_spec_is_refused<H: RuntimeProviderHarness>(h: &H) {
    let Some(spec) = h.refused() else {
        return;
    };
    assert!(!h.provider().offers(&h.catalog()).contains(&spec));
    match h.provider().provision(&spec, &JobCx::detached()).await {
        Ok(rt) => panic!("provisioned an unoffered runtime: {}", rt.root),
        Err(e) => assert!(
            matches!(e.kind, ErrorKind::NotFound | ErrorKind::Unsupported),
            "{e:?}"
        ),
    }
}
