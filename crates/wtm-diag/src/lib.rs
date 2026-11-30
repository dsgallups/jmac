//! wtm-diag: doctor checks, canary runner, WindowServer watch, leaked-process attribution, and
//! (M4, WP-4.4) the diagnostics bundle, its redaction, the bench's math, replay's comparison and
//! the Rosetta probe.
//!
//! Owner: Team Quality (WP-1.7; WP-4.4 in M4) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-diag.md`.
//!
//! - [`bench`]: frame statistics from `hud.csv`, the games' own results (DarkPlaces'
//!   `benchmark.log`, Quake and ZDoom timedemo lines), the per-run records and the T6 gate.
//! - [`bundle`]: the allowlisted, redacted diagnostics zip and its `ISSUE.md`.
//! - [`canary`]: the canary matrix (`tests/wine/expectations.toml` + `tests/wine/risk.toml`,
//!   compiled in), case selection, and the verdict from a test app's own output (CCR-0R.2-3) with
//!   its back-buffer readback (CCR-0R.2-2).
//! - [`canary_store`]: canary reports per macOS build under `<data>/diag/canaries`.
//! - [`doctor`]: the checks of ARCHITECTURE §18.
//! - [`flood`]: WindowServer `Clearing datagram buffer` floods (`log show` / `log stream`).
//! - [`leaks`]: Wine processes no live session accounts for (CC-0R1-2, CC-0R1-3), with prefix
//!   attribution.
//! - [`probe`]: the host probes behind `doctor` (bounded system tools; a seam for tests).
//! - [`redact`]: what a bundle must not carry (home, account and host names, SteamIDs, personas,
//!   tokens, serials).
//! - [`replay`]: the field diff and data-root rebase behind `wintomac replay`.
//! - [`rosetta`]: the hardened Rosetta probe, the install command (with the user's agreement
//!   only) and the FAQ text for macOS's "Support Ending for Intel-based Apps" notice.
//! - [`testgames`]: the game directory of a `catalog/testgames.toml` game, assembled from its
//!   installed artifacts (WP-3.6).
//! - [`timefmt`]: UTC RFC 3339 stamps.
#![forbid(unsafe_code)]

pub mod bench;
pub mod bundle;
pub mod canary;
pub mod canary_store;
pub mod doctor;
pub mod flood;
pub mod leaks;
pub mod probe;
pub mod redact;
pub mod replay;
pub mod rosetta;
pub mod testgames;
pub mod timefmt;

#[cfg(test)]
pub(crate) mod fake;
