//! Storage report, purge and Steam library folders (ARCHITECTURE §5 "Storage", §16.2 `/storage`).
//!
//! Owner: WP-4.10 (Team Store). Declared by WP-0.3; changing a DTO is a contract change.

use crate::api::PathRef;
use serde::{Deserialize, Serialize};
use wtm_model::{Bytes, DriveLetter, GameId};

/// `/storage` and `storage report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct StorageReport {
    /// Free space on `$DATA`'s volume.
    pub free: Bytes,
    /// The reserve every writing job keeps (5 GB).
    pub reserve: Bytes,
    pub games: Vec<GameStorage>,
    pub artifacts: Bytes,
    /// Kept archives (`downloads/*.archive`).
    pub archives: Bytes,
    /// Shader caches and other caches.
    pub caches: Bytes,
    pub logs: Bytes,
    /// Every volume that holds the data root or a library folder (M4 contracts D8; WP-4.10).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub volumes: Vec<VolumeView>,
}

/// One volume of [`StorageReport::volumes`] (`volume[i].*`, E11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct VolumeView {
    /// Its mount point (`reveal` shows it).
    pub mount: PathRef,
    pub free: Bytes,
    pub total: Bytes,
    /// The data root (`$DATA`) is on it.
    pub data_root: bool,
    /// The library folders on it (`LibraryFolderView.id`).
    pub folders: Vec<String>,
}

/// One game's footprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GameStorage {
    pub game: GameId,
    pub title: String,
    pub files: Bytes,
    pub prefix: Bytes,
    /// Snapshot divergence.
    pub snapshots: Bytes,
}

/// `storage_purge` (IPC input).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PurgeSpecDto {
    pub targets: Vec<PurgeTargetDto>,
}

/// A purge category (`storage purge archives|snapshots|caches|logs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum PurgeTargetDto {
    Archives,
    /// Every snapshot except `last-good`.
    Snapshots,
    Caches,
    Logs,
}

impl PurgeTargetDto {
    pub fn key(self) -> &'static str {
        match self {
            PurgeTargetDto::Archives => "archives",
            PurgeTargetDto::Snapshots => "snapshots",
            PurgeTargetDto::Caches => "caches",
            PurgeTargetDto::Logs => "logs",
        }
    }
}

/// One Steam library folder (`steam/libraries.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LibraryFolderView {
    pub id: String,
    /// The location for display, with the home directory as `~`.
    pub display: String,
    pub path: PathRef,
    /// Its drive letter in the Steam prefix (`s`, `t`, …).
    pub drive: DriveLetter,
    /// False when its volume is not mounted ("drive not connected").
    pub connected: bool,
    pub apps: u32,
    /// Free space on its volume (M4 contracts D8; WP-4.10); absent while it is not connected.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub free: Option<Bytes>,
}
