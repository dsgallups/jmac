//! wintomac-core: the composition root: `Core`, `CoreApi`, `FakeCore`, `JobManager`, `EventBus`
//! (ARCHITECTURE §3.1, §3.2, §16.3).
//!
//! Owner: Team Core (WP-0.3) (docs/MILESTONES.md). The root files (`lib.rs`, `core.rs`, `jobs.rs`,
//! `events.rs`, `wiring.rs`, `crash.rs`, `errors.rs`, `fake/`) and both `mod.rs` roots stay with
//! Core. Each `api/<domain>.rs` and `services/<domain>.rs` belongs to exactly one work package
//! (the owner is named at the top of each file); a DTO change there is a contract change
//! (`docs/design/contract-changes.md`, `CONTRACT_VERSION`).
//!
//! Layering:
//! - [`api`]: the IPC contract: [`CoreApi`], every DTO, [`api::CONTRACT_VERSION`]. The Tauri app
//!   (`app/src-tauri`) and the CLI (`wintomac-cli`) talk to the core only through [`CoreApi`].
//! - [`Core`]: the product implementation; each method delegates to `services::<domain>`.
//! - [`FakeCore`]: scripted library, jobs, sessions and Steam states for UI work and the CLI
//!   output snapshots (`WINTOMAC_FAKE_CORE=1`).
//! - [`JobManager`] and [`EventBus`]: jobs with ≤ 10 Hz progress coalescing and the one event bus.
#![forbid(unsafe_code)]

pub mod api;
mod core;
pub mod crash;
mod errors;
pub mod events;
pub mod fake;
pub mod jobs;
pub(crate) mod services;
pub mod wiring;

pub use crate::core::Core;
pub use crate::services::system::{StartupReport, verbose_logs};
pub use api::{CONTRACT_VERSION, CoreApi};
pub use errors::{NotImplemented, cli_error_key, is_not_implemented, not_implemented};
pub use events::EventBus;
pub use fake::{FakeCore, Scenario};
pub use jobs::JobManager;
pub use wiring::{
    CoreConfig, DataKind, DataRoot, HookInstalled, Seams, TerminateHookError, TerminateReply,
    dropped_repeat_quits, on_should_terminate, reply_to_should_terminate, terminate_app,
};

/// The domain contracts. The CLI and the app depend on `wintomac-core` only (ARCHITECTURE §3.2),
/// so they reach every model type through this re-export.
pub use wtm_model as model;

/// The core's version (the workspace version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
