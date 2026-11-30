//! wtm-launchspec: std-only frozen exec spec shared by the stub and the exporter
//! (ARCHITECTURE §15.2, §15.5 "Version skew", §15.6 step 1, §24 "Versioned seams").
//!
//! Owner: Team Export (WP-3.8) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-launchspec.md`.
//!
//! - [`reader`]: what a stub reads: `launch.toml`, the emitted exec spec, the TOML subset and
//!   the checks before `exec`. Self-contained (std only, nothing else from this crate), because a
//!   copy is archived for every shipped stub (`tests/fixtures/stubs/<ver>/reader.rs`).
//! - [`writer`]: what the exporter and `export-prepare` write.
//! - Here: the version constants and [`negotiate`], the rule of §15.5: `export-prepare` emits the
//!   highest version both sides support; below the oldest the CLI still emits, the stub shows
//!   "Re-export this game in wintomac".
//!
//! A standalone export keeps its stub forever, so [`OLDEST_EMITTED`] only moves up when no
//! shipped stub reads the version it drops; `tests/launchspec_compat.rs` runs every archived stub
//! reader against the current writer and fails when one of them would be stranded silently.
#![forbid(unsafe_code)]

pub mod reader;
pub mod writer;

pub use reader::{
    BUNDLE_VAR, ExecSpec, HOME_VAR, LaunchMode, LaunchToml, Linked, NO_SPEC, READS_ENV, ReadError,
    STUB_READS, StubAction, Target, expand, probe, read_emitted, read_launch_toml, reads_env_value,
};
pub use writer::{
    Emitted, LAUNCH_TOML_VERSION, Unrepresentable, emit, quote, render_exec, render_launch_toml,
    render_no_spec,
};

use std::ops::RangeInclusive;

/// The newest exec-spec version the CLI emits (and the current stub reads).
pub const LAUNCHSPEC_VERSION: u32 = 1;

/// The oldest exec-spec version the CLI still emits. Raising it strands every shipped stub that
/// reads nothing newer: they then show "Re-export this game in wintomac".
pub const OLDEST_EMITTED: u32 = 1;

/// What a stub reads when it does not say ([`READS_ENV`] unset): the first version.
pub const DEFAULT_STUB_READS: &[u32] = &[1];

/// Every version the current CLI emits.
pub fn cli_emits() -> RangeInclusive<u32> {
    OLDEST_EMITTED..=LAUNCHSPEC_VERSION
}

/// Why the two sides share no version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Skew {
    /// The stub reads only versions older than the CLI's oldest: re-export the game.
    StubTooOld,
    /// The stub reads only versions newer than the CLI's newest: update wintomac.
    CliTooOld,
}

impl Skew {
    /// The `skew` value of the version-0 file.
    pub fn key(self) -> &'static str {
        match self {
            Skew::StubTooOld => "stub_too_old",
            Skew::CliTooOld => "cli_too_old",
        }
    }

    /// What the stub shows (§15.5).
    pub fn message(self) -> &'static str {
        match self {
            Skew::StubTooOld => {
                "This game was exported by an older jmac. Re-export this game in jmac."
            }
            Skew::CliTooOld => "This game was exported by a newer jmac. Update jmac to play it.",
        }
    }
}

/// The highest version in both `stub_reads` and `emits` (§15.5). Without one: [`Skew::CliTooOld`]
/// when the stub reads something newer than the CLI emits, else [`Skew::StubTooOld`] (which also
/// covers an empty or malformed list). Version 0 never counts.
pub fn negotiate(stub_reads: &[u32], emits: RangeInclusive<u32>) -> Result<u32, Skew> {
    let readable = || stub_reads.iter().copied().filter(|v| *v != NO_SPEC);
    if let Some(v) = readable().filter(|v| emits.contains(v)).max() {
        return Ok(v);
    }
    match readable().max() {
        Some(newest) if newest > *emits.end() => Err(Skew::CliTooOld),
        _ => Err(Skew::StubTooOld),
    }
}

/// Parses the value of [`READS_ENV`] (`"1"`, `"1,2"`): versions from 1 up, comma separated.
pub fn parse_reads(value: &str) -> Result<Vec<u32>, String> {
    let mut out = Vec::new();
    for part in value.split(',') {
        let p = part.trim();
        match p.parse::<u32>() {
            Ok(v) if v != NO_SPEC => {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
            _ => return Err(format!("{READS_ENV}={value:?}: {p:?} is not a version")),
        }
    }
    Ok(out)
}

/// The versions a stub reads, from [`READS_ENV`]'s value: unset or empty means
/// [`DEFAULT_STUB_READS`].
pub fn stub_reads_from(value: Option<&str>) -> Result<Vec<u32>, String> {
    match value.map(str::trim) {
        None | Some("") => Ok(DEFAULT_STUB_READS.to_vec()),
        Some(v) => parse_reads(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchspec_compat_negotiation_picks_the_highest_common_version() {
        assert_eq!(negotiate(&[1], 1..=1), Ok(1));
        assert_eq!(negotiate(&[1, 2, 3], 2..=5), Ok(3));
        assert_eq!(negotiate(&[3, 1], 1..=2), Ok(1));
        assert_eq!(negotiate(&[0, 1], 1..=1), Ok(1));
    }

    #[test]
    fn launchspec_compat_negotiation_names_the_side_that_is_too_old() {
        // Below the oldest the CLI still emits: "Re-export this game in wintomac".
        assert_eq!(negotiate(&[1], 2..=3), Err(Skew::StubTooOld));
        assert_eq!(negotiate(&[], 1..=1), Err(Skew::StubTooOld));
        assert_eq!(negotiate(&[0], 1..=1), Err(Skew::StubTooOld));
        // A stub from a newer wintomac than the CLI.
        assert_eq!(negotiate(&[4], 1..=3), Err(Skew::CliTooOld));
        assert_eq!(negotiate(&[1, 4], 2..=3), Err(Skew::CliTooOld));
    }

    #[test]
    fn launchspec_compat_the_current_stub_and_cli_agree() {
        assert_eq!(negotiate(STUB_READS, cli_emits()), Ok(LAUNCHSPEC_VERSION));
        assert!(cli_emits().contains(&OLDEST_EMITTED));
        assert!(DEFAULT_STUB_READS.iter().all(|v| cli_emits().contains(v)));
    }

    #[test]
    fn launchspec_compat_reads_travel_through_the_environment() {
        assert_eq!(stub_reads_from(None), Ok(vec![1]));
        assert_eq!(stub_reads_from(Some(" ")), Ok(vec![1]));
        assert_eq!(stub_reads_from(Some("1, 2,2")), Ok(vec![1, 2]));
        assert_eq!(
            parse_reads(&reads_env_value(STUB_READS)),
            Ok(STUB_READS.to_vec())
        );
        assert!(parse_reads("1,x").is_err());
        assert!(parse_reads("0").is_err());
        assert!(parse_reads("1,").is_err());
    }
}
