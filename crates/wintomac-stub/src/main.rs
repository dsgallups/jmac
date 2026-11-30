//! wintomac-stub: std-only exec stub inside exported .apps; depends only on wtm-launchspec.
//!
//! Owner: Team Export (WP-5.2) (docs/MILESTONES.md). Created empty by WP-0.1.
#![deny(unsafe_code)]

// The single module allowed to use `unsafe` in this crate.
#[allow(unsafe_code)]
mod ffi;

fn main() {}
