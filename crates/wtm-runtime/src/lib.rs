//! wtm-runtime: RuntimeProvider impls, lanes, translator, InstalledRuntime facts, templates
//!
//! Owner: Team Runtime (WP-1.2) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-runtime.md`.
//!
//! - [`trees`]: where installed artifact trees are ([`ArtifactTrees`]; the store layout of §5 in
//!   [`StoreTrees`]).
//! - [`facts`]: [`installed_runtime`] turns a catalog `RuntimeSpec` and the installed trees into
//!   `InstalledRuntime` facts: loader, ntdll, wineserver, the lane quirks and `GST_REGISTRY` in
//!   `base_env`, and every requirement resolved (`must_reach`, `extra_subpaths`), each checked on
//!   disk (ARCHITECTURE §8.2, §11.3, CCR-0R.2-1).
//! - [`providers`]: the `RuntimeProvider`s for the Sikarugir, Gcenx and dappermint lanes, the last
//!   gated on macOS ≥ 26 (§8.2).
//! - [`template`]: template ids, revisions, paths and deadlines (§9.1). Building one is
//!   `wtm_prefix::template` (it needs the hive editor and the clone).
//! - [`canary`]: the template canaries of §9.1 step 4 and the media pre-warm probe, with the
//!   renderer environment each needs.
//! - [`host`]: the host's macOS version.
//! - [`floor`]: the renderer DLLs the per-exe AppDefaults floor pins for Steam's executables.
//! - The data-root depth check (CCR-3.6-5) is [`template::require_shallow_root`].
#![forbid(unsafe_code)]

pub mod canary;
pub mod error;
pub mod facts;
pub mod floor;
pub mod host;
pub mod providers;
pub mod template;
pub mod trees;

pub use canary::{CanarySpec, TestApps};
pub use error::RuntimeError;
pub use facts::{gst_registry, installed_runtime};
pub use providers::{LaneFamily, LaneProvider, product_providers};
pub use trees::{ArtifactTrees, FnTrees, StoreTrees};
