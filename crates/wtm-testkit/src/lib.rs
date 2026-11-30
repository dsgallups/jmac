//! wtm-testkit: the test harness every team builds on (ARCHITECTURE §19, MILESTONES WP-0.4).
//!
//! Owner: Team Quality (WP-0.4) (docs/MILESTONES.md). WP-0.1 created the crate and [`locks`],
//! because `cargo xtask with-lock` and `cargo xtask locks` need them first; since M1 kickoff
//! [`locks`] re-exports `wtm_store::devlock` (contract-changes "WP-0.1" item 3).
//!
//! - [`fakes`]: one fake per seam trait of `wtm_model::seams`, plus recording `EventSink` and
//!   `ProgressObserver`s.
//! - [`contract`]: the contract-suite macros, so real and fake implementations run the same
//!   conformance cases ([`contract_suite!`]).
//! - [`script`] and [`fakewine`]: the `fake-wine`/`fake-wineserver` binaries and the script
//!   language the in-process fakes share with them.
//! - [`direct`]: `DirectWineExec`, a deadline-bounded `std::process` `WineExec` and minimal
//!   `PrefixProcesses` that takes the dev Wine lock, until the supervisor lands.
//! - [`dev_artifacts`]: `DevArtifacts`, a `RuntimeProvider` and renderer source over the trees
//!   already extracted in `$DEV/runtimes` and `$DEV/renderers`, plus a minimal template.
//! - [`host`]: the screen-lock check, the memory check (≥ 20 % free) and the focus-state probe.
//! - [`leaks`]: the leak sweep and its assertion.
//! - [`expectations`]: `tests/wine/expectations.toml` from the spike summary.
//! - [`frontmost`]: the `frontmost-host` app bundle and launcher (R13, T5).
//! - [`fixtures`], [`registry`], [`proc`]: test data, registry formats, bounded children.
#![forbid(unsafe_code)]

pub mod contract;
pub mod dev_artifacts;
pub mod direct;
pub mod expectations;
pub mod fakes;
pub mod fakewine;
pub mod fixtures;
pub mod frontmost;
pub mod host;
pub mod leaks;
pub mod locks;
pub mod proc;
pub mod registry;
pub mod script;

pub use dev_artifacts::DevArtifacts;
pub use direct::DirectWineExec;
pub use fixtures::FakeWineBins;
pub use script::Script;
