//! Every job kind's title in plain words (contract-changes "M4.5: polish" item 1): what the app's
//! job rows and notifications show, while the label keeps the core's own names for the CLI and
//! the logs (`crate::jobs::JobLabel`).
//!
//! A title names an artifact by its catalog name ([`crate::jobs::titles::artifact`]), a game by its
//! title (the library's record, or the Steam title's name), and a game's prefix by its game; no
//! id, no path, no Wine vocabulary (ARCHITECTURE §16.1). Its first word is an "-ing" verb that
//! `en.json`'s `downloads.finishedVerbs` lists, so a finished row reads "Installed …". The services
//! start their jobs with [`label`]; a row adopted from an earlier run gets [`of`].

use crate::jobs::JobLabel;
use crate::jobs::titles::artifact;
use std::path::Path;
use wtm_model::{BenchTarget, CanaryScope, DiagScope, GameId, JobKind, PrefixId, PrefixIdKind};

/// `label` with the title of `kind`.
pub(crate) fn label(data: &Path, kind: &JobKind, label: impl Into<String>) -> JobLabel {
    JobLabel::new(label, of(data, kind))
}

/// A game's title, or "a game" when the library cannot name it.
pub(crate) fn game(data: &Path, id: &GameId) -> String {
    crate::services::library::game_title(data, id).unwrap_or_else(|| match id.steam_appid() {
        Some(_) => "a Steam game".to_owned(),
        None => "a game".to_owned(),
    })
}

/// A Steam title's name, or "a Steam game".
pub(crate) fn steam(data: &Path, appid: u32) -> String {
    crate::services::steam::app_name(data, appid).unwrap_or_else(|| "a Steam game".to_owned())
}

/// What a prefix is to a person: its game's title, the Steam app, or what it is for.
pub(crate) fn prefix(data: &Path, id: &PrefixId) -> String {
    match id.kind() {
        PrefixIdKind::Steam => "the Steam app".to_owned(),
        PrefixIdKind::Template => "the game engine".to_owned(),
        PrefixIdKind::Export => "an exported game".to_owned(),
        PrefixIdKind::Scratch => "a test setup".to_owned(),
        PrefixIdKind::Game => crate::services::prefix::game_of_prefix(data, id)
            .map_or_else(|| "a game".to_owned(), |g| game(data, &g)),
    }
}

/// The title of a job of `kind` under the data root `data`.
pub(crate) fn of(data: &Path, kind: &JobKind) -> String {
    use JobKind as K;
    match kind {
        K::InstallArtifact(id) => format!("Installing {}", artifact(id)),
        K::VerifyArtifact(id) => format!("Verifying {}", artifact(id)),
        K::UninstallArtifact(id) => format!("Removing {}", artifact(id)),
        K::ImportLocal(_) => "Importing downloaded files".to_owned(),
        K::ImportGptk(_) => "Importing D3DMetal".to_owned(),
        K::BuildTemplate(a) => format!("Preparing {}", artifact(&a.id)),
        K::CreatePrefix(g) => format!("Preparing {}", game(data, g)),
        K::MigratePrefix(p, _) => format!("Updating the settings of {}", prefix(data, p)),
        K::ScanGame(g) => format!("Scanning {}", game(data, g)),
        K::SteamRefreshLibrary => "Refreshing your Steam library".to_owned(),
        K::SteamInstall(a) => format!("Installing {}", steam(data, *a)),
        K::SteamUpdate(a) => format!("Updating {}", steam(data, *a)),
        K::SteamVerify(a) => format!("Verifying the files of {}", steam(data, *a)),
        K::SteamAdopt(_) => "Adopting a Steam library".to_owned(),
        K::InstallRedists(g) => format!("Installing what {} needs", game(data, g)),
        K::SteamProvisionClient => "Setting up Steam".to_owned(),
        K::SteamRepairClient { rebuild: true } => "Rebuilding the Steam client".to_owned(),
        K::SteamRepairClient { rebuild: false } => "Repairing the Steam client".to_owned(),
        K::ResetPrefix(p, wtm_model::ResetKind::KeepSaves) => {
            format!(
                "Resetting the settings of {} (keeping saves)",
                prefix(data, p)
            )
        }
        K::ResetPrefix(p, _) => format!("Resetting the settings and saves of {}", prefix(data, p)),
        K::MigrateSaves { from, to } => match to.kind() {
            PrefixIdKind::Steam => format!("Moving the saves of {} to Steam", prefix(data, from)),
            _ => format!("Moving the saves of {}", prefix(data, from)),
        },
        K::Export(g, _) => format!("Exporting {}", game(data, g)),
        K::RepairExport(_) => "Repairing an exported game".to_owned(),
        K::Onboard => crate::services::artifacts::onboard::LABEL.to_owned(),
        K::CompatRefresh => "Refreshing compatibility data".to_owned(),
        K::RunCanaries(CanaryScope::Game { game: g, .. }) => {
            format!("Checking graphics for {}", game(data, g))
        }
        K::RunCanaries(_) => "Checking graphics".to_owned(),
        K::BuildDiagBundle(DiagScope::Game { game: g }) => {
            format!("Creating a diagnostics bundle for {}", game(data, g))
        }
        K::BuildDiagBundle(_) => "Creating a diagnostics bundle".to_owned(),
        K::Bench(spec) => match &spec.target {
            BenchTarget::Game { game: g } => format!("Benchmarking {}", game(data, g)),
            BenchTarget::Suite { .. } => "Benchmarking the test games".to_owned(),
        },
        K::StoragePurge(_) => "Freeing space".to_owned(),
        K::Uninstall(_) => "Uninstalling the app".to_owned(),
        K::SnapshotPrefix(p) => format!("Saving a restore point of {}", prefix(data, p)),
        K::RollbackPrefix(p, _) => format!("Restoring {} to a restore point", prefix(data, p)),
        K::DeletePrefix {
            prefix: p,
            keep_saves: true,
        } => format!(
            "Deleting the settings of {} (keeping saves)",
            prefix(data, p)
        ),
        K::DeletePrefix { prefix: p, .. } => {
            format!("Deleting the settings and saves of {}", prefix(data, p))
        }
        K::CreateScratchPrefix { .. } => "Preparing a test setup".to_owned(),
        K::RemoveGame { game: g, .. } => format!("Removing {}", game(data, g)),
        K::RunInstaller(_) => "Running an installer".to_owned(),
        K::SteamUninstall { appid, .. } => format!("Uninstalling {}", steam(data, *appid)),
        K::VerifyAll => "Verifying the game engine and its parts".to_owned(),
        // A kind added later names itself in plain words here first.
        _ => "Running a task".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ArtifactId, ArtifactRef, Digest, PurgeSpec, ResetKind};

    /// Every kind's title is plain words: no id, no path, no Wine vocabulary, and it starts with
    /// a verb `downloads.finishedVerbs` lists (so a finished row reads "Installed …").
    #[test]
    fn titles_of_every_kind_are_plain_words() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        let sik = ArtifactId::new("runtime/sikarugir-11.0_1").unwrap();
        let game = GameId::steam(588_430);
        let local = GameId::new("local:0b5e6f3a-2c1d-4e8f-9a7b-1c2d3e4f5a6b").unwrap();
        let gp = PrefixId::game("red-eclipse-2", "67e29fb3").unwrap();
        let steam = PrefixId::steam_local("67e29fb3").unwrap();
        let path = wtm_model::UnixPath::new("/Users/someone/Library/Steam").unwrap();
        let kinds = vec![
            JobKind::InstallArtifact(sik.clone()),
            JobKind::VerifyArtifact(ArtifactId::new("renderer/dxmt-0.80").unwrap()),
            JobKind::UninstallArtifact(ArtifactId::new("component/steamsetup-20240520").unwrap()),
            JobKind::ImportLocal(path.clone()),
            JobKind::BuildTemplate(ArtifactRef {
                id: sik.clone(),
                version: "11.0_1".into(),
                sha256: Digest([0x67; 32]),
            }),
            JobKind::CreatePrefix(local.clone()),
            JobKind::ScanGame(local.clone()),
            JobKind::SteamRefreshLibrary,
            JobKind::SteamInstall(588_430),
            JobKind::SteamUpdate(588_430),
            JobKind::SteamVerify(588_430),
            JobKind::SteamAdopt(path),
            JobKind::InstallRedists(game.clone()),
            JobKind::SteamProvisionClient,
            JobKind::SteamRepairClient { rebuild: true },
            JobKind::ResetPrefix(gp.clone(), ResetKind::KeepSaves),
            JobKind::ResetPrefix(gp.clone(), ResetKind::Full),
            JobKind::MigrateSaves {
                from: gp.clone(),
                to: steam.clone(),
            },
            JobKind::Onboard,
            JobKind::CompatRefresh,
            JobKind::BuildDiagBundle(DiagScope::Game { game: game.clone() }),
            JobKind::BuildDiagBundle(DiagScope::All),
            JobKind::StoragePurge(PurgeSpec {
                targets: Vec::new(),
            }),
            JobKind::SnapshotPrefix(gp.clone()),
            JobKind::RollbackPrefix(gp.clone(), "1700000000".into()),
            JobKind::DeletePrefix {
                prefix: steam.clone(),
                keep_saves: false,
            },
            JobKind::RemoveGame {
                game: local.clone(),
                delete_files: false,
            },
            JobKind::SteamUninstall {
                appid: 588_430,
                delete_files: true,
            },
            JobKind::VerifyAll,
        ];
        let verbs = [
            "Installing",
            "Verifying",
            "Removing",
            "Importing",
            "Preparing",
            "Scanning",
            "Refreshing",
            "Updating",
            "Adopting",
            "Setting",
            "Rebuilding",
            "Resetting",
            "Moving",
            "Creating",
            "Freeing",
            "Saving",
            "Restoring",
            "Deleting",
            "Uninstalling",
        ];
        for k in &kinds {
            let t = of(data, k);
            let first = t.split_whitespace().next().unwrap_or_default();
            assert!(verbs.contains(&first), "{k:?}: {t}");
            let lower = t.to_lowercase();
            for bad in ["/", "steam:", "local:", "67e29fb3", "prefix", "wine", "lf-"] {
                assert!(!lower.contains(bad), "{k:?}: {t}");
            }
        }
        // Nothing in this data root names the games: the titles say what they are.
        assert_eq!(
            of(data, &JobKind::InstallArtifact(sik)),
            "Installing Sikarugir 11.0 engine"
        );
        assert_eq!(
            of(data, &JobKind::SteamInstall(588_430)),
            "Installing a Steam game"
        );
        assert_eq!(of(data, &JobKind::ScanGame(local)), "Scanning a game");
        assert_eq!(
            of(
                data,
                &JobKind::MigrateSaves {
                    from: gp,
                    to: steam
                }
            ),
            "Moving the saves of a game to Steam"
        );
        assert_eq!(
            label(data, &JobKind::Onboard, "Installing the game engine"),
            JobLabel::new("Installing the game engine", "Installing the game engine")
        );
    }
}
