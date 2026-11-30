//! wtm-sys: the only crate in the workspace allowed `unsafe` and FFI (ARCHITECTURE §3.2).
//!
//! Every module is pre-declared here by M0 so that no later WP edits this root
//! (MILESTONES "Ownership rules"). Each `src/<module>.rs` belongs to exactly one WP; the owner
//! named in each file fills it in. Safe wrappers only cross the crate boundary.

pub mod activation;
pub mod activity;
pub mod clonefile;
pub mod codesign;
pub mod diskspace;
pub mod display;
pub mod gamecontroller;
pub mod keychain;
pub mod kqueue;
pub mod lsregister;
pub mod memory;
pub mod notify;
pub mod procinfo;
pub mod qos;
pub mod renamex;
pub mod screenlock;
pub mod spawn;
pub mod translocation;
pub mod windows;
