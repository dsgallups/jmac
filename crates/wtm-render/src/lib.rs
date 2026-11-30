//! wtm-render: renderer specs to InstallStrategy, builtin marking, D3DMetal import validator
//!
//! Owner: Team Graphics (WP-1.3a) (docs/MILESTONES.md). Surface:
//! `docs/design/interfaces/wtm-render.md`.
//!
//! - [`resolve`]: strategy resolution per lane caps (§8.3, §10.3): a renderer on a runtime gives
//!   its install strategy, the PE flavour it loads and the artifacts it needs, or the
//!   [`RejectReason`](wtm_model::RejectReason) that drops it (KosmicKrisp on an x86_64 lane:
//!   `unix_arch`).
//! - [`stamp`] and [`derive`]: builtin marking as a derived artifact (§8.3): Wine's builtin stamp,
//!   and the `builtin-stamp` transform committed under `artifacts/derived/<transform>-<in8>/`.
//! - [`d3dmetal`]: the GPTK DMG import (§8.4).
//! - [`tree`]: the read-only commit rules (§5 rules 3 and 10) for the trees this crate writes.
#![forbid(unsafe_code)]

pub mod d3dmetal;
pub mod derive;
pub mod proc;
pub mod resolve;
pub mod stamp;
pub mod tree;

pub use resolve::{ArtifactNeed, Flavour, Lane, Resolution, resolve};
