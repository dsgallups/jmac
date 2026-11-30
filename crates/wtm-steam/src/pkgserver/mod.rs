//! The package server that pins the Windows Steam client's build (ARCHITECTURE §12.2 step 9,
//! CCR-0R.4-1).
//!
//! - [`manifest`]: Valve's `steam_client_win64` manifest (from `catalog/steam-client/<build>/`).
//! - [`cache`]: `steam/pkgcache/<build>`, the content-routed, sha2-verified package cache and its
//!   pre-fetch.
//! - [`server`]: the HTTP/1.1 server on `127.0.0.1` that `steam.exe -overridepackageurl` talks to.
//!
//! Owner: WP-1.8b (Team Steam B).

pub mod cache;
pub mod manifest;
pub mod server;

pub use cache::{
    HttpFetcher, PackageFetcher, PkgCache, PrefetchReport, PrefetchSources, Route, RouteTable,
    VALVE_CDN,
};
pub use manifest::{ClientManifest, MANIFEST_NAME, ManifestError, Package, Variant};
pub use server::{PackageServer, RequestRecord, ServeOptions, ServerStats};
