//! Compat: ProtonDB hints, recipe lint and recipe explain (ARCHITECTURE §14).
//!
//! Owner: WP-1.6 (Team Compat). Declared by WP-0.3; changing a DTO is a contract change.

use serde::{Deserialize, Serialize};
use wtm_model::{GameId, IssueFlag, Layer, Rating};

/// Whether a game's anti-cheat works under Wine (`GameSummary.anticheat_support`, M4 contracts
/// D2; WP-4.3 fills it from the AreWeAntiCheatYet side-car). `ScanView.anticheat` is the detected
/// anti-cheat's name, this is the verdict about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum AnticheatSupport {
    /// Kernel or server-side anti-cheat that refuses Wine.
    NotSupported,
    /// Works under Wine/Proton.
    WineProton,
    Unknown,
}

impl AnticheatSupport {
    /// The CLI value of `anticheat.support=` (E10).
    pub fn key(self) -> &'static str {
        match self {
            AnticheatSupport::NotSupported => "not-supported",
            AnticheatSupport::WineProton => "wine-proton",
            AnticheatSupport::Unknown => "unknown",
        }
    }
}

/// How much a known-issue flag matters (`FlagView.severity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum FlagSeverity {
    /// Replaces the Play button with its explanation.
    Blocks,
    Warns,
    Info,
}

/// One known-issue flag as the game page shows it (`GameDetail.flag_views`, M4 contracts D3;
/// WP-4.3 fills it, `wtm_compat::flags`). `GameDetail.flags` keeps the bare flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct FlagView {
    pub flag: IssueFlag,
    pub severity: FlagSeverity,
    pub label: String,
    pub explanation: String,
    /// Where it comes from (the recipe, the scan, the anti-cheat side-car).
    pub source: String,
}

/// The staleness badge of a recipe's rating (`GameDetail.staleness`, M4 contracts D3; WP-4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StalenessView {
    /// The badge key (`stale`, `untested-on-this-build`, …).
    pub badge: String,
    pub label: String,
    /// The build or macOS version the rating was last tested on.
    pub tested_on: Option<String>,
}

/// The ProtonDB rating as a hint (never a verdict; DECISIONS "Compat").
///
/// M4 contracts D4 adds where it comes from and ProtonDB's own summary fields (WP-4.3 fills them;
/// each is left out while unset).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProtonDbHint {
    pub appid: u32,
    /// `untested` while ProtonDB lists the title as [`pending`](Self::pending).
    pub tier: Rating,
    pub reports: u32,
    /// The monthly snapshot it comes from (`202610`), or `live`.
    pub snapshot: String,
    /// The monthly side-car or the live endpoint (`Settings.protondb_online`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub source: Option<HintSource>,
    /// ProtonDB's confidence in the tier (`strong`, `good`, `moderate`, `low`, …), as it spells it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub confidence: Option<String>,
    /// The best tier any report gave.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub best_tier: Option<Rating>,
    /// The tier of the recent reports.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub trending_tier: Option<Rating>,
    /// The share of reports that ran out of the box, in thousandths (0..=1000).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub oob_rate_milli: Option<u32>,
    /// When the live answer was fetched, UTC RFC 3339 (live answers only).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub fetched_at: Option<String>,
    /// ProtonDB has too few reports to rate the title yet (its `pending` has no [`Rating`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub pending: bool,
}

/// Where a [`ProtonDbHint`] comes from (M4 contracts D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum HintSource {
    /// The monthly side-car (`compat/protondb-<yyyymm>.json`, ODbL).
    Sidecar,
    /// The live summaries endpoint (cached 7 days).
    Live,
}

impl HintSource {
    /// The CLI value of `protondb.source=` (E10).
    pub fn key(self) -> &'static str {
        match self {
            HintSource::Sidecar => "sidecar",
            HintSource::Live => "live",
        }
    }
}

/// An anti-cheat hint for a Steam title (`anticheat_hint`, M4 contracts D4; WP-4.3 fills it from
/// the AreWeAntiCheatYet side-car). A label, never a verdict on its own: the `blocks` flag of the
/// game page comes from [`FlagView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AnticheatHintDto {
    pub appid: u32,
    pub support: AnticheatSupport,
    /// One line for the user ("Kernel anti-cheat: not supported").
    pub label: String,
    /// The anti-cheat ids (`easy-anti-cheat`, `battleye`).
    pub anticheats: Vec<String>,
    /// The known-issue flags it implies (`anticheat-kernel`, `anticheat-eac`, …).
    pub flags: Vec<IssueFlag>,
    /// The side-car snapshot it comes from (`202610`).
    pub snapshot: String,
}

/// A run the user rated, for "Share this result" (`game_share_result`, M4 contracts D4; WP-4.3).
/// IPC input.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ShareRunDto {
    pub rating: Rating,
    /// Median frames per second, in thousandths.
    #[serde(default)]
    pub fps_median_milli: Option<u32>,
    /// The 1 % low, in thousandths of a frame per second.
    #[serde(default)]
    pub fps_p1_low_milli: Option<u32>,
}

/// The recipe snippet "Share this result" copies (`game_share_result`; `recipe share`, E10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ShareSnippetDto {
    /// The recipe file it belongs in (`recipes/steam/588430.toml`).
    pub file: String,
    /// A whole new recipe file, or a file that replaces a draft at `file`; otherwise a `[[tested]]`
    /// row to append to `file`.
    pub new_file: bool,
    pub text: String,
}

/// `recipe lint [path]`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeLintReport {
    pub files: u32,
    pub problems: Vec<LintProblem>,
}

impl RecipeLintReport {
    pub fn errors(&self) -> u32 {
        self.count(LintLevel::Error)
    }

    pub fn warnings(&self) -> u32 {
        self.count(LintLevel::Warning)
    }

    fn count(&self, level: LintLevel) -> u32 {
        u32::try_from(self.problems.iter().filter(|p| p.level == level).count()).unwrap_or(u32::MAX)
    }
}

/// One lint finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintProblem {
    pub file: String,
    pub level: LintLevel,
    pub message: String,
}

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LintLevel {
    Error,
    Warning,
}

impl LintLevel {
    pub fn key(self) -> &'static str {
        match self {
            LintLevel::Error => "error",
            LintLevel::Warning => "warning",
        }
    }
}

/// `recipe explain <game-id>`: which recipe layers apply to a game. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeExplainView {
    pub game: GameId,
    pub recipe: Option<String>,
    pub rev: Option<String>,
    /// Indexes of the matching `[[variant]]`s.
    pub variants: Vec<u16>,
    pub engine: Option<String>,
    pub rating: Rating,
    pub flags: Vec<IssueFlag>,
    /// Layers that contributed, lowest precedence first.
    pub layers: Vec<Layer>,
}
