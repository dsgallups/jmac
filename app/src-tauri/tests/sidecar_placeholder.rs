//! What a debug build leaves beside the app's binary (`build.rs`, `sidecar_placeholder.rs`):
//! tauri-build copies every `externalBin` to `target/<profile>`, where cargo keeps the
//! workspace's own `wtm-dyld-exec`, which the core runs from there.
//!
//! The tests are in the module itself, because `xtask` compiles it too and so runs them with
//! `cargo nextest run`; this target runs the same tests with the app's
//! (`cargo test -p wintomac-app --test sidecar_placeholder`).
#![forbid(unsafe_code)]

#[path = "../sidecar_placeholder.rs"]
mod sidecar_placeholder;
