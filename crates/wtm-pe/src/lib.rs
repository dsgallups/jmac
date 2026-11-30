//! wtm-pe: pure PE scan: imports, side files, engine, DRM, anti-cheat, icons
//!
//! Owner: Team Graphics (WP-1.3a) (docs/MILESTONES.md). Surface:
//! `docs/design/interfaces/wtm-pe.md`.
//!
//! - [`scan`] reads an installed build (ARCHITECTURE §10.1): the import **and** delay-import
//!   tables of the entry executable and of every DLL beside it, the entry's DLL-name strings,
//!   `Machine`, and the side files (Unity, Unreal, Source, Godot, `D3D12/D3D12Core.dll`,
//!   `nvngx_dlss.dll`, `steam_api(64).dll`, a `.bind` section, anti-cheat, launcher markers,
//!   `installscript.vdf` and `_CommonRedist/`). It returns a [`GameScan`] whose
//!   [`ApiProfile`](wtm_model::ApiProfile) the planner reads.
//! - [`scan_manifest`] is the pre-download variant over a depot file list ([`FileIndex::from_list`])
//!   and the PICS launch config.
//! - [`icon`] extracts the application icon (`RT_GROUP_ICON`) as a
//!   [`IconImage`](wtm_model::IconImage) (§15.3).
//! - [`guess_entry`] picks the game's executable in an install folder when no launch entry is
//!   known (WP-3.9: a Steam install without PICS `config/launch`).
//!
//! The crate depends on `wtm-model` only (§3.2) and has no tokio. It does blocking file reads,
//! so the core calls it from `spawn_blocking`.
#![forbid(unsafe_code)]

mod apis;
mod entry;
mod files;
mod icon;
mod image;
mod markers;
mod rsrc;
mod scan;
mod vdf;

pub use apis::api_of_dll;
pub use entry::{ENTRY_MAX_DEPTH, EntryCandidate, entry_candidates, guess_entry};
pub use files::{FileEntry, FileIndex, WalkLimits, glob_match};
pub use icon::{
    DecodedEntry, IconDecodeError, IconEntryInfo, decode_icon_image, icon, icon_entries,
    icon_from_file, icon_images,
};
pub use image::{MAX_PE_BYTES, Machine, PeInfo, parse_pe, parse_pe_links};
pub use markers::{ANTICHEAT_MARKERS, anticheat, engine_from_files, steam_api};
pub use scan::{
    GameScan, ManifestLaunch, SCAN_VERSION, ScanCatalog, ScanOptions, ScannedPe, fingerprint_key,
    scan, scan_manifest,
};

use std::path::{Path, PathBuf};
use wtm_model::{CoreError, ErrorKind};

/// Why a file is not a readable PE image.
#[derive(Debug, thiserror::Error)]
pub enum PeError {
    #[error("not a PE image: {0}")]
    NotPe(String),
    #[error("malformed PE image: {0}")]
    Malformed(String),
    #[error("{path}: larger than {max} bytes", max = MAX_PE_BYTES)]
    TooLarge { path: PathBuf },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Why a scan failed. A PE beside the entry that cannot be read does not fail the scan (it is
/// listed in `GameScan::skipped`); the entry and the root must be readable.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("entry executable {path}: {source}")]
    Entry {
        path: PathBuf,
        #[source]
        source: PeError,
    },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Reads a whole PE file, refusing anything above [`MAX_PE_BYTES`].
pub fn read_pe_file(path: &Path) -> Result<Vec<u8>, PeError> {
    let io = |source| PeError::Io {
        path: path.to_path_buf(),
        source,
    };
    let len = std::fs::metadata(path).map_err(io)?.len();
    if len > MAX_PE_BYTES {
        return Err(PeError::TooLarge {
            path: path.to_path_buf(),
        });
    }
    std::fs::read(path).map_err(io)
}

impl From<PeError> for CoreError {
    fn from(e: PeError) -> CoreError {
        let kind = match &e {
            PeError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
                ErrorKind::NotFound
            }
            PeError::Io { .. } => ErrorKind::Internal,
            PeError::NotPe(_) | PeError::Malformed(_) | PeError::TooLarge { .. } => {
                ErrorKind::InvalidInput
            }
        };
        CoreError::new(kind, "This file is not a Windows program jmac can read.")
            .with_detail(e.to_string())
    }
}

impl From<ScanError> for CoreError {
    fn from(e: ScanError) -> CoreError {
        match e {
            ScanError::Entry { source, .. } => CoreError::from(source),
            ScanError::Io { path, source } => {
                let kind = if source.kind() == std::io::ErrorKind::NotFound {
                    ErrorKind::NotFound
                } else {
                    ErrorKind::Internal
                };
                CoreError::new(kind, "The game folder could not be read.")
                    .with_detail(format!("{}: {source}", path.display()))
            }
        }
    }
}
