//! `catalog/testgames.toml` (owner: Quality team): the no-account E2E games (§19 T4).

use super::ArtifactEntry;
use crate::{ArtifactId, Bitness, GfxApi, RelPath};
use serde::{Deserialize, Serialize};

/// The file: `schema = 1`, the games' archives (`[[artifact]]`, `component/` ids) and `[[game]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestgamesFile {
    pub schema: u32,
    #[serde(default, rename = "artifact")]
    pub artifacts: Vec<ArtifactEntry>,
    #[serde(default, rename = "game")]
    pub games: Vec<TestGame>,
}

/// One test game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestGame {
    /// `xonotic`, `vkquake-librequake`, …
    pub id: String,
    pub title: String,
    /// The game's archive and any data archives (Freedoom for UZDoom), from this file.
    pub artifacts: Vec<ArtifactId>,
    /// The exe inside the first artifact.
    pub entry: RelPath,
    #[serde(default)]
    pub args: Vec<String>,
    pub api: GfxApi,
    pub bitness: Bitness,
    /// The `no-account` suite's scripted benchmark, if any.
    pub benchmark: Option<BenchmarkSpec>,
    /// The bench suites the game belongs to (`no-account`, …; M4 contracts A13, WP-4.4).
    #[serde(default)]
    pub suites: Vec<String>,
}

/// A scripted benchmark run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchmarkSpec {
    pub args: Vec<String>,
    /// T4 cases need ≥ 600 frames from Game Mode on + 1 s.
    pub min_frames: u32,
    pub timeout_s: u32,
    /// Where the game writes its own results, and how to read them (WP-4.4); `None`: the HUD
    /// log only.
    #[serde(default)]
    pub reader: Option<ResultsReader>,
    /// Commands run before the benchmark (each an argv, run in the game's prefix: a demo file
    /// copied into place, a config written).
    #[serde(default)]
    pub setup: Vec<Vec<String>>,
    /// Small text files the bench adds to the assembled game directory, beside the archives'
    /// trees and before `setup` runs (decision 15 (a): Godot's 20 s scene). A path an archive
    /// already has, a path listed twice or one under a symlink is refused when the directory is
    /// assembled (`wtm_diag::testgames`, WP-4.4); [`RelPath`] already refuses absolute paths and
    /// `.`/`..`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<BenchFile>,
}

/// A text file a benchmark adds to its game directory ([`BenchmarkSpec::files`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchFile {
    /// Relative to the game directory.
    pub path: RelPath,
    /// The file's whole content, written as UTF-8.
    pub text: String,
}

/// How a benchmark's results are read (M4 contracts A13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultsReader {
    pub kind: ResultsReaderKind,
    /// The results file relative to the game's install root, for the file-based readers.
    #[serde(default)]
    pub file: Option<String>,
}

/// The results formats the bench reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResultsReaderKind {
    /// Godot's benchmark JSON.
    GodotJson,
    /// DarkPlaces' (Xonotic's) timedemo line in its log.
    DarkplacesLog,
    /// A Quake-style `timedemo` result on the console.
    TimedemoConsole,
    /// No results of its own: the HUD log (`hud.csv`) only.
    HudOnly,
}
