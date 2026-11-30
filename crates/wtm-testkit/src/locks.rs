//! The dev lock protocol for `$DEV/gui.lock` and `$DEV/wine.lock` (ARCHITECTURE §19, MILESTONES
//! "Safety rules"), re-exported from [`wtm_store::devlock`].
//!
//! The implementation and its `lock_` conformance tests moved to `wtm-store` at M1 kickoff
//! (docs/design/contract-changes.md, "WP-0.1" item 3), so the product's own holder of
//! `WINTOMAC_DEV_WINE_LOCK` (the PrefixHost, WP-1.5) uses the same code as `cargo xtask
//! with-lock`, `wtm_it::WineCase` and `DirectWineExec`. Every path below `wtm_testkit::locks::`
//! keeps working.

pub use wtm_store::devlock::*;
