//! wtm-model: pure contracts: ids, domain types, catalog types, seam traits, errors. No tokio
//! runtime, no I/O (ARCHITECTURE §3.2, §4).
//!
//! Owner: Team Core (WP-0.2) (docs/MILESTONES.md). Every other crate codes against these types;
//! changing one is a contract change (`docs/design/contract-changes.md`). The conventions (serde
//! shapes, IPC typing, which types cross IPC) are in `docs/design/interfaces/wtm-model.md`.
//!
//! Layout: one module per §4 sketch file. Domain modules are re-exported at the crate root
//! (`wtm_model::LaunchPlan`); the catalog file types stay under [`catalog`] because they mirror
//! the TOML files (`wtm_model::catalog::RuntimeEntry`).
#![forbid(unsafe_code)]

pub mod catalog;
pub mod config;
pub mod env;
pub mod error;
pub mod event;
pub mod game;
pub mod icon;
pub mod ids;
pub mod job;
pub mod linux;
pub mod paths;
pub mod plan;
pub mod platform;
pub mod prefix;
pub mod provenance;
pub mod release;
pub mod render;
pub mod runtime;
pub mod seams;
pub mod secret;
pub mod session;
pub mod steam;
pub mod units;

pub use config::*;
pub use env::*;
pub use error::*;
pub use event::*;
pub use game::*;
pub use icon::*;
pub use ids::*;
pub use job::*;
pub use linux::*;
pub use paths::*;
pub use plan::*;
pub use platform::*;
pub use prefix::*;
pub use provenance::*;
pub use release::*;
pub use render::*;
pub use runtime::*;
pub use seams::*;
pub use secret::*;
pub use session::*;
pub use steam::*;
pub use units::*;

/// Re-exported so implementors of the seam traits use the same `CancellationToken` and
/// `async_trait` versions as the trait definitions.
pub use async_trait::async_trait;
pub use tokio_util::sync::CancellationToken;
