//! Diagnostics: doctor, canaries, diagnostics bundles, bench and replay (ARCHITECTURE §10.6, §18,
//! §19, §16.2 `/diagnostics`).
//!
//! Owner: WP-1.7 (Team Quality); bench and replay are WP-4.4's. Declared by WP-0.3; changing a DTO
//! is a contract change.

use serde::{Deserialize, Serialize};
use wtm_model::{
    ArtifactId, Bytes, CanaryId, FocusState, GameId, Millis, PrefixId, RendererId, SignatureId,
    TemplateId,
};

/// `doctor [--leaks] [--kill-leaks] [--reindex]` (the IPC `doctor()` uses the defaults;
/// `doctor_kill_leaks()` and `doctor_reindex()`, WP-4.5.2, set one flag each).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DoctorOptions {
    /// List leaked Wine processes; a leak fails the run (exit 1).
    #[serde(default)]
    pub leaks: bool,
    /// Rebuild `state.sqlite` from the files on disk (§5 rule 1).
    #[serde(default)]
    pub reindex: bool,
    /// End the leaked Wine processes first (SIGKILL, without Wine's environment), then report as
    /// `leaks` does. Refused (`busy`) while another process holds the dev Wine lock, whose Wine
    /// processes are its own, not leaks (WP-1.10, contract-changes WP-1.7 item 22).
    #[serde(default)]
    pub kill_leaks: bool,
}

/// The system check (`/welcome`, `/diagnostics`, `doctor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
    /// Installed artifacts.
    pub installed: u32,
    pub leaks: Vec<LeakView>,
    /// `staging/*` directories left behind (wiped at startup).
    pub staging_leftovers: u32,
    /// Rows rebuilt by `--reindex`.
    pub reindexed: Option<u32>,
    /// Processes `--kill-leaks` ended.
    pub killed: Option<u32>,
    /// Shim bundles registered with LaunchServices (`shim_registrations=`, M4 contracts D10/E12;
    /// WP-4.4, through `wtm_shim::stale_registrations`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub shim_registrations: Option<u32>,
    /// Of those, the ones whose bundle is gone or belongs to no game (`stale_shim_registrations=`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub stale_shim_registrations: Option<u32>,
}

impl DoctorReport {
    /// No check failed (warnings are fine).
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.status != CheckStatus::Fail)
    }
}

/// One check, with a defined next step per failure (§16.2 onboarding failure paths).
///
/// `message` is plain words and names no CLI command (WP-4.5.2, G12): the app shows it beside its
/// own copy and button for the check's id (`app/src/lib/doctoractions.ts`). The CLI's next step
/// is `hint`, which never crosses IPC; the CLI prints it after the message
/// ([`DoctorCheck::cli_text`]), so `check[i].message=` reads as before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct DoctorCheck {
    /// `rosetta`, `macos`, `apfs`, `space`, `network`, `runtime`, …
    pub id: String,
    pub status: CheckStatus,
    pub message: String,
    /// The CLI's next step (`run \`wintomac doctor --reindex\``). CLI only.
    #[serde(skip)]
    pub hint: Option<String>,
}

impl DoctorCheck {
    /// What the CLI prints as `check[i].message=`: the message, then the hint.
    pub fn cli_text(&self) -> String {
        match &self.hint {
            Some(h) => format!("{}; {h}", self.message.trim_end_matches('.')),
            None => self.message.clone(),
        }
    }
}

/// A check's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn key(self) -> &'static str {
        match self {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
        }
    }
}

/// A Wine process no session or host accounts for (§7.5 sweep).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LeakView {
    pub pid: u32,
    pub prefix: Option<PrefixId>,
    /// The process name (never its environment).
    pub command: String,
}

/// Which canaries to run (`canaries_run`, `canary [--matrix] [--runtime] [--renderer]
/// [--fullscreen]`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CanaryScopeDto {
    /// The validation set (`full = false`) or every case of `tests/wine/expectations.toml`
    /// (`full`, CLI `--matrix`), optionally narrowed; `fullscreen` adds the fullscreen cases
    /// (gui lock).
    Matrix {
        #[serde(default)]
        runtime: Option<ArtifactId>,
        #[serde(default)]
        renderer: Option<RendererId>,
        #[serde(default)]
        fullscreen: bool,
        #[serde(default)]
        full: bool,
    },
    Template {
        template: TemplateId,
    },
    /// The §10.6 probe of one game's renderer (`canary --game <id> [--renderer <id>]`); `None`:
    /// the renderer the game's plan starts with (M4 contracts D10).
    Game {
        game: GameId,
        #[serde(default)]
        renderer: Option<RendererId>,
    },
}

/// The verdicts of a canary run, against `tests/wine/expectations.toml`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryReport {
    pub runtime: Option<ArtifactId>,
    pub cases: Vec<CanaryCase>,
    /// `canary --game`: the probe's verdict (`probe.renderer=`, `probe.verdict=`; M4 contracts
    /// D10, E2), from `learned::probe_game`.
    pub probe: Option<crate::api::ProbeView>,
}

impl CanaryReport {
    pub fn passed(&self) -> u32 {
        count(self.cases.iter().filter(|c| c.passed))
    }

    pub fn failed(&self) -> u32 {
        count(self.cases.iter().filter(|c| !c.passed))
    }

    /// Cases whose verdict differs from the expectation (an unexpected PASS counts too).
    pub fn unexpected(&self) -> u32 {
        count(self.cases.iter().filter(|c| !c.matches_expectation()))
    }
}

fn count<T>(it: impl Iterator<Item = T>) -> u32 {
    u32::try_from(it.count()).unwrap_or(u32::MAX)
}

/// One canary case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanaryCase {
    pub case: CanaryId,
    pub renderer: Option<RendererId>,
    pub passed: bool,
    pub expected: Expectation,
    pub elapsed: Millis,
    pub signature: Option<SignatureId>,
    /// Why the case failed (the app's FAIL line or the runner's `not run: …`); `None` on a PASS.
    pub reason: Option<String>,
    /// The program's `fps=`, in milli-frames per second (R30; §3.3, no floats).
    pub fps_milli: Option<u32>,
    /// The case's measured keys (`reader_create_ms` for R7, …), in the matrix's order.
    pub measured: Vec<(String, String)>,
    /// Wine processes left after the case (a canary run requires 0).
    pub leaks: u32,
}

impl CanaryCase {
    pub fn matches_expectation(&self) -> bool {
        match self.expected {
            Expectation::Pass => self.passed,
            Expectation::Fail => !self.passed,
            Expectation::NotPlanned | Expectation::New => true,
        }
    }
}

/// What `tests/wine/expectations.toml` says about a case (WP-0.4 task 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Expectation {
    Pass,
    Fail,
    NotPlanned,
    New,
}

impl Expectation {
    pub fn key(self) -> &'static str {
        match self {
            Expectation::Pass => "pass",
            Expectation::Fail => "fail",
            Expectation::NotPlanned => "not-planned",
            Expectation::New => "new",
        }
    }
}

/// The last run of one canary case on this macOS build and artifact set (`canary_reports`, M4
/// contracts D10; WP-4.4): a row of the `/diagnostics` canary matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CanaryRowView {
    pub case: CanaryId,
    pub renderer: Option<RendererId>,
    pub runtime: ArtifactId,
    pub verdict: CanaryVerdict,
    /// When it ran, UTC RFC 3339.
    pub at: String,
}

/// A canary row's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum CanaryVerdict {
    Pass,
    Fail,
}

/// What a diagnostics bundle covers (`diag_bundle`, `diag bundle [--game]`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum DiagScopeDto {
    All,
    Game { game: GameId },
}

/// `diag bundle`: the redacted zip. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagBundleResult {
    pub bundle: String,
    pub size: Bytes,
    /// The pre-filled issue title (`issue_title=`, M4 contracts D10/E12; WP-4.4).
    pub issue_title: String,
    /// The `ISSUE.md` beside the zip, a path like `bundle` (`issue=`). Sent nowhere.
    pub issue: String,
}

/// `bench run <game-id> | --suite no-account [--runs N]`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchRequest {
    pub target: BenchTargetDto,
    pub runs: u8,
}

/// What a benchmark runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchTargetDto {
    Game(GameId),
    /// A `catalog/testgames.toml` suite (`no-account`).
    Suite(String),
}

/// A benchmark run (1 warm-up + `runs` measured). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchReport {
    pub target: String,
    pub runs: u8,
    pub focus: FocusState,
    pub cases: Vec<BenchCase>,
}

/// One benchmark case's medians (frames per second, integer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchCase {
    pub id: String,
    pub fps_median: u32,
    pub fps_p1_low: u32,
    /// Cold or warm shader caches (`case[i].cache=`, M4 contracts D10/E12; WP-4.4).
    pub cache: BenchCache,
    /// Frames over twice the median, per minute, in thousandths (`case[i].stutter_per_min_milli=`).
    pub stutter_per_min_milli: Option<u32>,
    /// Frames in the measured runs' HUD logs (`case[i].frames=`).
    pub frames: Option<u32>,
    /// The renderer the case ran on (`case[i].renderer=`).
    pub renderer: Option<RendererId>,
    /// The per-run records, `$DATA/diag/bench/<ts>/<case>.json` (`case[i].results=`).
    pub results: Option<String>,
    /// The game's own FPS in thousandths, the median over the valid runs whose results give one
    /// (`case[i].own_fps_milli=`; m4 follow-up bench-fps-capped-at-refresh). The HUD's
    /// `fps_median` is a present rate, which stops at the display's refresh.
    pub own_fps_milli: Option<u32>,
    /// The display refresh (Hz) the case's best FPS figure sits at (its own FPS, else
    /// `fps_median`): a change above it does not show (`case[i].fps_capped_at_hz=`).
    pub fps_capped_at_hz: Option<u32>,
}

/// A benchmark case's shader caches (`cache=`): emptied before the runs, or kept from the warm-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BenchCache {
    Cold,
    Warm,
}

impl BenchCache {
    pub fn key(self) -> &'static str {
        match self {
            BenchCache::Cold => "cold",
            BenchCache::Warm => "warm",
        }
    }
}

/// `bench compare <baseline>` (§19 T6: fail at median FPS −7%). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchComparison {
    pub baseline: String,
    pub cases: Vec<BenchDelta>,
}

impl BenchComparison {
    pub fn regressions(&self) -> u32 {
        count(self.cases.iter().filter(|c| c.regressed))
    }
}

/// One case against its baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchDelta {
    pub id: String,
    pub fps_median: u32,
    pub baseline_fps_median: u32,
    pub regressed: bool,
    /// The caches of the compared runs (the T6 gate compares warm runs; M4 contracts D10).
    pub cache: BenchCache,
    pub renderer: Option<RendererId>,
    /// Stutter per minute in thousandths, here and in the baseline (T6: +25 % fails).
    pub stutter_per_min_milli: Option<u32>,
    pub baseline_stutter_per_min_milli: Option<u32>,
    /// The game's own FPS in thousandths, here and in the baseline (T6: where the baseline has
    /// it, −7 % fails, and so does a results row without it; `case[i].own_fps_milli=`,
    /// `case[i].baseline_own_fps_milli=`).
    pub own_fps_milli: Option<u32>,
    pub baseline_own_fps_milli: Option<u32>,
    /// The display refresh (Hz) the case's best FPS figure sits at, here and in the baseline:
    /// a case that passed with either set shows only that its FPS did not drop below that
    /// refresh (`case[i].fps_capped_at_hz=`, `case[i].baseline_fps_capped_at_hz=`).
    pub fps_capped_at_hz: Option<u32>,
    pub baseline_fps_capped_at_hz: Option<u32>,
}

/// `replay <plan.json>`: re-plans from the recorded inputs and compares. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReport {
    pub plan: String,
    pub inputs_hash: String,
    pub matches: bool,
    /// The plan fields that differ.
    pub diffs: Vec<String>,
}
