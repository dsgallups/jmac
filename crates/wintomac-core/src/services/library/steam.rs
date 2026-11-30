//! Steam titles in the library service (WP-3.9): the installed title from its app manifest, the
//! Steam prefix the planner routes Steamworks titles into, and the library folders' drive letters
//! (ARCHITECTURE §9.6, §10.3 rule 1, §12.2 steps 7–8).
//!
//! - **Installed titles.** `appmanifest_<id>.acf` in a library's `steamapps`
//!   (`wtm_model::steamapps_on`; written by the install job, WP-1.8a/WP-3.1) gives the name,
//!   `installdir` and `buildid`; the files are `common/<installdir>` beside it, so
//!   `S:\SteamLibrary\steamapps\common\…`. The entry is PICS's `config/launch` (WP-3.1's install
//!   record), else the library index's record when one exists, else `wtm_pe::guess_entry`.
//! - **DRM** for routing (§12.2 step 8): the entry's scan (`.bind` = SteamStub, its imports) and
//!   `steam_api(64).dll` anywhere in the tree (Unity and Unreal keep it under their plugin
//!   folders), bounded like the PE scan's walk.
//! - **The Steam prefix**: the provisioned `steam-local-<rt8>` (its own meta: drive policy,
//!   applied ops), else the one the client host will create at the first launch that needs it
//!   (§12.2 step 9: role `SteamClient`, the catalog's `[steam_prefix] drives`, real user
//!   folders), on the Steam lane's runtime (the onboarding CX runtime, as `services/steam.rs`).
//! - **Library folders** (§9.6, M4 contracts C6): WP-4.10's `steam/libraries.toml`
//!   (`wtm_store::libraries::load`), each on its own letter; `s:` → `$DATA/steam/library` is the
//!   default folder. Titles are found in each folder's `steamapps_of` (`<root>/<subdir>/steamapps`),
//!   so an adopted folder's own `subdir` is scanned too.

use std::path::{Path, PathBuf};
use wtm_model::catalog::Catalog;
use wtm_model::{
    AppliedState, CoreError, DriveMap, DrivePolicy, DrivePolicyPref, InstalledPrefix, InstalledSet,
    LibraryFolder, OverlayManifest, PrefixId, PrefixMeta, PrefixRole, SteamClientState,
    SteamPrefixView, UnixPath, UserDirPolicy, steamapps_of,
};
use wtm_steam::acf::AppManifest;

fn unix(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()))
}

/// The Steam library folders (`steam/libraries.toml`, M4 contracts B3, C6), the default first.
fn library_folders(data: &Path) -> Result<Vec<LibraryFolder>, CoreError> {
    Ok(wtm_store::libraries::load(&wtm_store::Paths::custom(data))?.folders)
}

/// One drive letter per library folder (§9.6): each folder's own letter → its root (`s:` → the
/// default folder). The letters are checked as the prefix service checks them
/// (`wtm_prefix::drives::check_library_letters`), so both refuse the same `libraries.toml`.
pub(super) fn library_drives(data: &Path) -> Result<Vec<DriveMap>, CoreError> {
    let maps: Vec<DriveMap> = library_folders(data)?
        .into_iter()
        .map(|f| DriveMap {
            letter: f.letter,
            target: f.root,
        })
        .collect();
    wtm_prefix::drives::check_library_letters(&maps)?;
    Ok(maps)
}

/// `folder`'s `steamapps` (`<root>/<subdir>/steamapps`).
fn steamapps(folder: &LibraryFolder) -> Result<PathBuf, CoreError> {
    steamapps_of(folder)
        .map(UnixPath::into_path_buf)
        .map_err(|e| CoreError::invalid_input(format!("library folder {}: {e}", folder.id)))
}

/// An installed Steam title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SteamTitle {
    pub appid: u32,
    pub name: String,
    pub installdir: String,
    pub buildid: u32,
    /// `<steamapps>/common/<installdir>`.
    pub root: UnixPath,
}

/// `installdir` as a single path component (an acf from elsewhere could name `..`).
fn safe_dir(installdir: &str) -> bool {
    !installdir.is_empty()
        && installdir != "."
        && installdir != ".."
        && !installdir.contains('/')
        && !installdir.contains('\0')
}

fn title_of(steamapps: &Path, m: &AppManifest) -> Result<Option<SteamTitle>, CoreError> {
    if !m.is_installed() || !safe_dir(&m.installdir) {
        return Ok(None);
    }
    let root = steamapps.join("common").join(&m.installdir);
    if !root.is_dir() {
        return Ok(None);
    }
    Ok(Some(SteamTitle {
        appid: m.appid,
        name: m.name.clone(),
        installdir: m.installdir.clone(),
        buildid: m.buildid,
        root: unix(&root)?,
    }))
}

/// `folders` with the one whose id is `first` moved to the front, the rest in order.
fn first_of(mut folders: Vec<LibraryFolder>, first: Option<&str>) -> Vec<LibraryFolder> {
    if let Some(first) = first
        && let Some(i) = folders.iter().position(|f| f.id == first)
    {
        let f = folders.remove(i);
        folders.insert(0, f);
    }
    folders
}

/// The installed title `appid`: the copy in the folder its install record names (decision 28:
/// the copy installed last plays), else the first library folder whose acf says it is installed.
/// When the record's folder has an acf, that copy is the only one considered, as in the Steam
/// service's `titles::installed_copies` (which ranks copies by their acf file): if that acf does
/// not say installed (an update under way, or Valve's client flagged it), the title reads as not
/// installed rather than playing another copy that update, verify and uninstall do not act on.
pub(super) fn installed_title(data: &Path, appid: u32) -> Result<Option<SteamTitle>, CoreError> {
    let first = crate::services::steam::titles::record_library(data, appid);
    for f in first_of(library_folders(data)?, first.as_deref()) {
        let steamapps = steamapps(&f)?;
        if let Some(m) = AppManifest::read_from(&steamapps, appid)? {
            if let Some(t) = title_of(&steamapps, &m)? {
                return Ok(Some(t));
            }
            if first.as_deref() == Some(f.id.as_str()) {
                return Ok(None);
            }
        }
    }
    Ok(None)
}

/// Every installed title across the library folders, by app id: a title whose acf is in two
/// folders is what [`installed_title`] gives (the record's folder first, else the first folder).
pub(super) fn installed_titles(data: &Path) -> Result<Vec<SteamTitle>, CoreError> {
    let mut out: Vec<SteamTitle> = Vec::new();
    let mut seen: Vec<u32> = Vec::new();
    let mut twice: Vec<u32> = Vec::new();
    for f in library_folders(data)? {
        let steamapps = steamapps(&f)?;
        for m in AppManifest::scan(&steamapps).0 {
            if seen.contains(&m.appid) {
                if !twice.contains(&m.appid) {
                    twice.push(m.appid);
                }
                continue;
            }
            seen.push(m.appid);
            if let Some(t) = title_of(&steamapps, &m)? {
                out.push(t);
            }
        }
    }
    // The install record is read only for a title found twice.
    for appid in twice {
        out.retain(|x| x.appid != appid);
        if let Some(t) = installed_title(data, appid)? {
            out.push(t);
        }
    }
    out.sort_by_key(|t| t.appid);
    Ok(out)
}

/// `steam_api(64).dll` anywhere under `root` (bounded walk, as the PE scan's).
pub(super) fn ships_steam_api(root: &Path) -> bool {
    wtm_pe::FileIndex::walk(root, wtm_pe::WalkLimits::default())
        .map(|ix| wtm_pe::steam_api(&ix).is_some())
        .unwrap_or(false)
}

/// The Steam prefix and the planner's view of it (see the module docs). `None` when the catalog
/// names no Steam lane runtime or it is not installed.
pub(super) fn steam_side(
    data: &Path,
    catalog: &Catalog,
    installed: &InstalledSet,
) -> Result<Option<(InstalledPrefix, SteamPrefixView)>, CoreError> {
    let Some(id) = crate::services::steam::lane_runtime(catalog) else {
        return Ok(None);
    };
    let Some(lane) = installed.runtime(&id) else {
        return Ok(None);
    };
    let planned = PrefixId::steam_local(&lane.spec.artifact.sha8())
        .map_err(|e| CoreError::internal(e.to_string()))?;
    // The provisioned prefix keeps its id and its bound runtime (§8.5, §9.6), whatever the lane
    // says today; a bound build that is not installed here plans nothing to run on.
    let found = crate::services::prefix::steam_prefix(data, &planned)?;
    let (prefix_id, rt) = match &found {
        Some(m) => match installed
            .runtimes
            .iter()
            .find(|r| r.spec.artifact == m.runtime)
        {
            Some(bound) => (m.id.clone(), bound),
            None => return Ok(None),
        },
        None => (planned, lane),
    };
    let artifact = &rt.spec.artifact;
    let dir = wtm_prefix::layout::prefix_dir(data, &prefix_id);
    let (prefix, client) = match wtm_prefix::layout::read_meta(&dir)? {
        Some(_) => (wtm_prefix::layout::load(&dir)?, SteamClientState::Stopped),
        None => {
            let drives = match catalog.steam.steam_prefix.drives {
                DrivePolicyPref::Open => DrivePolicy::Open,
                DrivePolicyPref::Scoped => DrivePolicy::Scoped { map: Vec::new() },
            };
            let p = InstalledPrefix::at(
                PrefixMeta {
                    schema: PrefixMeta::SCHEMA,
                    id: prefix_id.clone(),
                    role: PrefixRole::SteamClient { account: None },
                    runtime: artifact.clone(),
                    sync: wtm_model::SyncMode::Msync,
                    template: wtm_runtime::template::template_id(artifact),
                    drives,
                    user_dirs: UserDirPolicy::RealDirs,
                    overlay: OverlayManifest::default(),
                    applied: AppliedState::default(),
                    runtime_path_at_fixup: rt.root.clone(),
                    profile_rev: wtm_runtime::template::TEMPLATE_REV,
                },
                unix(&dir)?,
            );
            (p, SteamClientState::Absent)
        }
    };
    if !matches!(prefix.meta.role, PrefixRole::SteamClient { .. }) || prefix.meta.id != prefix_id {
        return Err(CoreError::integrity(format!(
            "{} does not hold the Steam prefix {prefix_id}",
            dir.display()
        )));
    }
    let view = SteamPrefixView {
        prefix: prefix_id,
        client,
        library_drives: library_drives(data)?,
    };
    Ok(Some((prefix, view)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installdir_must_be_one_component() {
        assert!(safe_dir("Fallout Shelter"));
        assert!(!safe_dir(".."));
        assert!(!safe_dir("a/b"));
        assert!(!safe_dir(""));
    }
}
