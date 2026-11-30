//! wtm-catalog: loads and validates the compiled catalog; CatalogSource seam
//!
//! Owner: Team Compat (WP-0.5) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-catalog.md`.
//!
//! - `build.rs` reads `catalog/` (the TOML files of [`Catalog::FILES`], `rev.toml` and the
//!   Steam client manifests under `steam-client/`), runs [`parse_blob`] and fails the build on any
//!   problem, then compiles the texts in.
//! - [`compiled`] parses that copy once and hands out the [`LoadedCatalog`].
//! - [`CompiledCatalog`] is the v1 [`CatalogSource`]; the remote signed catalog (M6) delivers a
//!   [`CatalogBlob`] of the same shape, which [`load`] checks the same way.
#![forbid(unsafe_code)]

mod load;

pub use load::{
    CatalogError, Parsed, REV_FILE, STEAM_CLIENT_DIR, extra_problems, manifest_problems,
    parse_blob, parse_rev,
};

use std::collections::BTreeMap;
use std::sync::OnceLock;
use wtm_model::catalog::{Catalog, CatalogBlob, CatalogProblem};
use wtm_model::{CatalogRev, CatalogSource, CatalogView, CoreError, ErrorKind, async_trait};

/// The texts `build.rs` validated: `REV` and `FILES` (path relative to `catalog/` → text).
mod compiled_texts {
    include!(concat!(env!("OUT_DIR"), "/compiled.rs"));
}

/// A validated catalog with the texts it was parsed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedCatalog {
    catalog: Catalog,
    manifests: BTreeMap<u32, String>,
    blob: CatalogBlob,
}

impl LoadedCatalog {
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn rev(&self) -> &CatalogRev {
        &self.catalog.rev
    }

    /// The planner's view (`PlanInputs::catalog`).
    pub fn view(&self) -> Result<CatalogView, CatalogProblem> {
        self.catalog.view()
    }

    /// Valve's `steam_client_win64` manifest text for a `[[client_build]]`, byte for byte (what
    /// the package server serves at `/steam_client_win64`, §12.2 step 9).
    pub fn steam_manifest(&self, build: u32) -> Option<&str> {
        self.manifests.get(&build).map(String::as_str)
    }

    /// The manifest of the pinned build (`steam.toml` `[client] build`).
    pub fn pinned_steam_manifest(&self) -> Option<&str> {
        self.steam_manifest(self.catalog.steam.client.build)
    }

    /// The texts this catalog was loaded from.
    pub fn blob(&self) -> &CatalogBlob {
        &self.blob
    }
}

/// Parses and validates a catalog delivered as texts (the compiled copy, or in M6 a fetched one
/// whose signature was already checked).
pub fn load(blob: CatalogBlob) -> Result<LoadedCatalog, CatalogError> {
    let Parsed { catalog, manifests } = parse_blob(&blob)?;
    Ok(LoadedCatalog {
        catalog,
        manifests,
        blob,
    })
}

/// The compiled-in texts as a blob (no signature: the binary is the trust root in v1).
pub fn compiled_blob() -> Result<CatalogBlob, CatalogError> {
    let rev = CatalogRev::new(compiled_texts::REV).map_err(|e| CatalogError::Parse {
        file: REV_FILE.to_owned(),
        message: e.to_string(),
    })?;
    Ok(CatalogBlob {
        rev,
        files: compiled_texts::FILES
            .iter()
            .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
            .collect(),
        signature: None,
    })
}

/// The compiled-in catalog, parsed once. `build.rs` already ran the same checks, so an error
/// here means the binary is broken.
pub fn compiled() -> Result<&'static LoadedCatalog, CatalogError> {
    static COMPILED: OnceLock<Result<LoadedCatalog, CatalogError>> = OnceLock::new();
    COMPILED
        .get_or_init(|| compiled_blob().and_then(load))
        .as_ref()
        .map_err(Clone::clone)
}

/// The v1 [`CatalogSource`]: the catalog compiled into this binary.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompiledCatalog;

#[async_trait]
impl CatalogSource for CompiledCatalog {
    async fn latest(&self) -> Result<CatalogBlob, CoreError> {
        Ok(compiled()?.blob().clone())
    }
}

impl From<CatalogError> for CoreError {
    fn from(e: CatalogError) -> CoreError {
        CoreError::new(ErrorKind::Integrity, "The catalog is invalid.").with_detail(e.to_string())
    }
}
