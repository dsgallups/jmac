//! wtm-prefix: prefix clone, fixups, PrefixOp reconcile, hive editor, snapshots, drives, user dirs
//!
//! Owner: Team Runtime (WP-1.2) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-prefix.md`. Wine runs only through `model::PrefixProcesses`
//! (ARCHITECTURE §3.2): this crate never spawns Wine itself.
//!
//! - [`appdefaults`]: the per-exe AppDefaults floor and Steam's executables pinned to builtin
//!   (research 09 §1 Layer 1).
//! - [`hive`]: `OfflineHive`, the text-hive parser and writer (§9.3), with typed parse errors.
//! - [`layout`]: `wintomac-prefix.toml` (the commit marker), prefix and template directories.
//! - [`create`]: clone + meta (§9.2), the runtime-path fixup, `RealDirs`, `DrivePolicy`.
//! - [`link`]: PrefixLink apply/revert with the `OverlayManifest` (§9.2, CCR-0R.3-2).
//! - [`reconcile`]: desired `PrefixOp`s against `AppliedState` and the manifest.
//! - [`seed`]: config files a linked DLL reads beside itself (cnc-ddraw's `ddraw.ini`), never
//!   overwriting the user's.
//! - [`snapshot`]: snapshots, retention, rollback and `last-good` (§9.5).
//! - [`reset`]: "Reset prefix (keep saves)" and the full reset (§9.5).
//! - [`saves`]: the save set (`drive_c/users/<user>` plus declared paths) that a reset keeps and
//!   `MigrateSaves` moves (§9.5, §7.6).
//! - [`health`]: damaged hives and the "Restore last good" offer (§7.6).
//! - [`template`]: `BuildTemplate` (§9.1) and the media pre-warm.
//! - [`profile`]: the template profile's revisions, their deltas and the upgrade at launch (§9.1
//!   step 3).
//! - [`migrate`]: `MigratePrefix` `InPlaceUpgrade` (§8.5).
//! - [`probe`]: short Wine probes (canaries) in a throwaway clone.
//! - [`scratch`]: throwaway clones of a live prefix for the §10.6 probe (`s-probe-<rt8>-<n>`).
//! - [`fsops`], [`server`], [`lock`], [`drives`], [`userdirs`], [`fixup`]: the pieces.
#![forbid(unsafe_code)]

pub mod appdefaults;
pub mod create;
pub mod drives;
pub mod error;
pub mod fixup;
pub mod fsops;
pub mod health;
pub mod hive;
pub mod layout;
pub mod link;
pub mod lock;
pub mod migrate;
pub mod probe;
pub mod profile;
pub mod reconcile;
pub mod reset;
pub mod saves;
pub mod scratch;
pub mod seed;
pub mod server;
pub mod snapshot;
pub mod template;
pub mod userdirs;

pub use error::PrefixError;
pub use hive::{HiveError, OfflineHive};
