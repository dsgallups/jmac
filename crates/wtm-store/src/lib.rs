//! wtm-store: paths, receipts, prefix-meta files, state.sqlite, journal, locks, GC
//!
//! Owner: Team Store (WP-1.1) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-store.md`.
//!
//! - [`paths`]: every root of the data layout (ARCHITECTURE §5) and the data-root resolution.
//! - [`store::Store`]: the artifact store: staging and commit (§8.1 steps 5 and 7, read-only
//!   trees per §5 rule 10), what is installed, verify and repair, referents, uninstall, GC, the
//!   startup cleanup of unmarked directories, the space preflight and the jobs journal's
//!   liveness locks.
//! - [`receipt`] (`receipt.toml`, the commit marker) and [`tree`] (`tree.sha256`).
//! - [`db`]: `state.sqlite` (WAL, the migration runner over `migrations/NNNN_<domain>.sql`, the
//!   artifact index) and [`journal`] (the jobs journal).
//! - [`locks`]: `flock` resource locks under `locks/` (§5 rule 4).
//! - [`fsutil`]: atomic writes, walks, read-only modes.
//! - [`devlock`]: the dev lock protocol for `$DEV/gui.lock` and `$DEV/wine.lock` (ARCHITECTURE
//!   §19). Moved here from `wtm_testkit::locks` by Core at M1 kickoff (contract-changes "WP-0.1"
//!   item 3) so the product's `WINTOMAC_DEV_WINE_LOCK` holder (WP-1.5) and the dev tools share one
//!   implementation; `wtm_testkit::locks` re-exports it and its `lock_` tests stay the
//!   conformance suite.
//!
//! M4 carve-outs, pre-declared by Core (contracts B1–B4) and filled by their owners:
//! - [`learned`] and [`scans`] (WP-4.1), [`compat_rows`] (WP-4.3), [`storage_rows`] (WP-4.10):
//!   `impl StateDb` accessors over plain row structs. Migration numbers are reserved, and
//!   `build.rs` holds each file to its domain: `0060_learned.sql` (WP-4.1),
//!   `0070_protondb.sql` (WP-4.3), `0080` unassigned (only through a contract request),
//!   `0090_storage.sql` (WP-4.10).
//! - [`libraries`] (`steam/libraries.toml`) and [`space`] (the §5 estimates), WP-4.10's;
//!   `Store::{preflight_at, read_only, apply_exclusions}` too.
#![forbid(unsafe_code)]

pub mod compat_rows;
pub mod db;
pub mod devlock;
pub mod error;
pub mod fsutil;
pub mod journal;
pub mod learned;
pub mod libraries;
pub mod locks;
pub mod paths;
pub mod receipt;
pub mod scans;
pub mod space;
pub mod storage_rows;
pub mod store;
pub mod tree;

pub use db::{IndexState, RefKind, StateDb};
pub use error::{Result, StoreError};
pub use paths::{DataKind, Paths};
pub use receipt::{Receipt, ReceiptSource, TransformRecord, TreeSummary};
pub use store::{
    CleanupReport, Installed, JournalJob, Referent, Removal, Requires, StagingDir, Store,
    UninstallPlan,
};
pub use tree::{Damage, EntryKind, TreeEntry, TreeManifest};
