//! Templates, prefixes and snapshots (ARCHITECTURE §9).
//!
//! Owner: WP-1.2 (Team Runtime), WP-3.3 in M3. Declared by WP-0.3; changing a DTO is a contract
//! change.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use wtm_model::{ArtifactId, Bytes, GameId, IdError, Millis, PrefixId, SyncMode, TemplateId};

/// Which prefix a command acts on: a game's (by game id, as the UI names it) or one by its own id
/// (the CLI's `prefix … <id>`). Crosses IPC as a string: a game id (`steam:588430`) or a prefix id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(type = String))]
pub enum PrefixTarget {
    Game(GameId),
    Prefix(PrefixId),
}

impl FromStr for PrefixTarget {
    type Err = IdError;

    /// A game id has a `:`; anything else must be a prefix id.
    fn from_str(s: &str) -> Result<PrefixTarget, IdError> {
        if s.contains(':') {
            GameId::new(s).map(PrefixTarget::Game)
        } else {
            PrefixId::new(s).map(PrefixTarget::Prefix)
        }
    }
}

impl fmt::Display for PrefixTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PrefixTarget::Game(g) => g.fmt(f),
            PrefixTarget::Prefix(p) => p.fmt(f),
        }
    }
}

impl<'de> Deserialize<'de> for PrefixTarget {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<PrefixTarget, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// `prefix create <game-id> | --scratch <name> [--runtime <id>]`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixCreateRequest {
    pub target: PrefixCreateTarget,
    /// `None` = the runtime the planner picks (the default lane's runtime).
    pub runtime: Option<ArtifactId>,
}

/// What a new prefix is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixCreateTarget {
    Game(GameId),
    /// A throwaway `s-<name>-<rt8>` prefix (timing gates, experiments).
    Scratch(String),
}

/// One prefix (`prefix list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PrefixView {
    pub id: PrefixId,
    pub role: PrefixRoleView,
    pub game: Option<GameId>,
    pub runtime: ArtifactId,
    pub template: Option<TemplateId>,
    pub sync: SyncMode,
    pub size: Bytes,
}

/// What a prefix is for (mirrors `PrefixRole`, without its data).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum PrefixRoleView {
    Template,
    Game,
    Steam,
    Export,
    Scratch,
}

impl PrefixRoleView {
    pub fn key(self) -> &'static str {
        match self {
            PrefixRoleView::Template => "template",
            PrefixRoleView::Game => "game",
            PrefixRoleView::Steam => "steam",
            PrefixRoleView::Export => "export",
            PrefixRoleView::Scratch => "scratch",
        }
    }
}

/// One snapshot of a prefix (§9.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SnapshotView {
    /// The snapshot's directory name (`20261101T120000Z` or `last-good`).
    pub id: String,
    /// UTC, RFC 3339.
    pub created: String,
    /// Divergence from the live prefix (APFS clones share the rest).
    pub size: Bytes,
    pub last_good: bool,
}

/// `template build`: the settled, validated template (§9.1). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateResult {
    pub template: TemplateId,
    pub runtime: ArtifactId,
    pub ready: bool,
    /// An existing ready template was kept (no `--rebuild`).
    pub reused: bool,
    pub canaries_passed: u32,
    pub canaries_failed: u32,
    pub elapsed: Millis,
}

/// `prefix create`: the clone (§9.2). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixCreated {
    pub prefix: PrefixId,
    pub runtime: ArtifactId,
    pub template: TemplateId,
    pub elapsed: Millis,
}

/// `prefix snapshot | rollback | reset | delete`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixChanged {
    pub prefix: PrefixId,
    pub action: PrefixAction,
    /// The snapshot taken or restored.
    pub snapshot: Option<String>,
    pub kept_saves: bool,
}

/// What a [`PrefixChanged`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrefixAction {
    Snapshot,
    Rollback,
    Reset,
    Delete,
    /// `MigrateSaves` (§7.6): the job's result names the target prefix. No CLI command prints it.
    MigrateSaves,
}

impl PrefixAction {
    pub fn key(self) -> &'static str {
        match self {
            PrefixAction::Snapshot => "snapshot",
            PrefixAction::Rollback => "rollback",
            PrefixAction::Reset => "reset",
            PrefixAction::Delete => "delete",
            PrefixAction::MigrateSaves => "migrate-saves",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_target_parses_game_or_prefix_ids() {
        assert_eq!(
            "steam:588430".parse::<PrefixTarget>().unwrap(),
            PrefixTarget::Game(GameId::steam(588430))
        );
        assert!(matches!(
            "g-red-eclipse-2-67e29fb3".parse::<PrefixTarget>().unwrap(),
            PrefixTarget::Prefix(_)
        ));
        assert!("nope".parse::<PrefixTarget>().is_err());
        let t: PrefixTarget = serde_json::from_str("\"steam:1\"").unwrap();
        assert_eq!(t.to_string(), "steam:1");
    }
}
