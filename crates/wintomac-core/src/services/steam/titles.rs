//! What the library knows about an owned Steam title beyond the owned list (M4, WP-4.6): which
//! build it plays and who plays it, the third-party launcher it needs, PICS's launch variants,
//! where it is installed among the library folders, the exes the AppDefaults floor keys, and the
//! text of the game page's "Copy Steam launch option" button. Local only: the store cache, the
//! PICS cache, the install records and `steam/libraries.toml`; no network, no Keychain.
//!
//! - **Class** ([`classify`], task 3): the store's platforms (else PICS's, else the depots'),
//!   with PICS's depots taking a 32-bit-only Mac build out (macOS runs no 32-bit program), and the
//!   per-game source (`UserOverridesDto.source` through `compat::overrides_get`). A title wintomac
//!   installed (Windows depots) keeps the Windows build unless the user chose otherwise.
//! - **Launcher** ([`launcher_of`], task 10): the install's pre-download scan, else PICS's
//!   default Windows launch entry (`link2ea://…`, `PlayRDR2.exe`), matched against
//!   `catalog/launchers.toml`; a negative marker in the entry (`-upc_ucs_mode`) vetoes that
//!   launcher even when an installed scan found its files.
//! - **Launch variants** ([`variants`], contracts C1/D3): PICS's Windows `config/launch` entries,
//!   by PICS's own index, with their arguments split as Steam splits them ([`split_args`]).
//! - **Folders** ([`folders`], [`find_installed`], [`locate`], task 5): every folder of
//!   `wtm_store::libraries::load`, the default first; a title is in the connected folder its
//!   install record names when that folder has its acf (decision 28: the copy installed last
//!   plays), else in the first connected folder that has it, else in the folder its install
//!   record names (an interrupted install, or a disk that is not connected:
//!   [`Located::Recorded`]). Other connected folders with its acf hold extra copies
//!   ([`extra_copies`]), which nothing deletes without the user's click.
//! - **The AppDefaults floor** ([`floor_exes`], task 13, U8): every `.exe` under each installed
//!   title's folder, in every library folder, for WP-4.7's per-exe keys.
//! - **Steam launch option** ([`launch_option_of`], U8): never written into `localconfig.vdf`;
//!   the button copies the arguments wintomac adds to Steam's own command line, so Valve's Play
//!   gets them too.

use crate::api::LaunchVariantView;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wtm_model::catalog::LauncherEntry;
use wtm_model::{CoreError, GameId, LibraryFolder, Platform, steamapps_of};
use wtm_steam::acf::AppManifest;
use wtm_steam::installs::{InstallRecord, PreScan};
use wtm_steam::library::store::{
    Classification, SourcePreference, StoreItem, classify_title, title_platforms,
};
use wtm_steam::pics::{LaunchSummary, PicsSummary};

// ---- library folders ------------------------------------------------------------------------

/// Every Steam library folder of the data root (`steam/libraries.toml`, the default first). A
/// file that cannot be read leaves the default folder alone, as before M4.
pub(crate) fn folders(data: &Path) -> Vec<LibraryFolder> {
    match wtm_store::libraries::load(&wtm_store::Paths::custom(data)) {
        Ok(f) if !f.folders.is_empty() => {
            let mut v = f.folders;
            v.sort_by_key(|f| !f.is_default());
            v
        }
        Ok(_) => LibraryFolder::default_of(data).into_iter().collect(),
        Err(e) => {
            tracing::warn!(error = %e, "steam/libraries.toml unreadable; the default folder only");
            LibraryFolder::default_of(data).into_iter().collect()
        }
    }
}

/// Whether `folder` is there now (its volume mounted and its marker matching).
pub(crate) fn connected(folder: &LibraryFolder) -> bool {
    wtm_store::libraries::connected(folder)
}

/// `<root>/<subdir>/steamapps` of `folder`, or `None` for a damaged entry.
pub(crate) fn steamapps(folder: &LibraryFolder) -> Option<PathBuf> {
    steamapps_of(folder).ok().map(|p| p.as_path().to_path_buf())
}

/// The connected folders with their `steamapps`.
pub(crate) fn connected_steamapps(data: &Path) -> Vec<(LibraryFolder, PathBuf)> {
    folders(data)
        .into_iter()
        .filter(connected)
        .filter_map(|f| steamapps(&f).map(|s| (f, s)))
        .collect()
}

/// The id of the library folder `appid`'s install record names: its `library`, or the default
/// folder for a record written before M4. `None` without a record (an adopted title, an acf from
/// elsewhere).
pub(crate) fn record_library(data: &Path, appid: u32) -> Option<String> {
    let r = InstallRecord::read(data, appid).ok().flatten()?;
    Some(
        r.library
            .unwrap_or_else(|| LibraryFolder::DEFAULT_ID.to_owned()),
    )
}

/// The connected folders whose `steamapps` has `appid`'s acf, the one that plays first (decision
/// 28: the copy installed last, which is the folder its install record names, then the others in
/// `steam/libraries.toml`'s order, the default first).
pub(crate) fn installed_copies(data: &Path, appid: u32) -> Vec<(LibraryFolder, PathBuf)> {
    let mut v: Vec<(LibraryFolder, PathBuf)> = connected_steamapps(data)
        .into_iter()
        .filter(|(_, s)| s.join(AppManifest::file_name(appid)).is_file())
        .collect();
    if v.len() > 1
        && let Some(first) = record_library(data, appid)
        && let Some(i) = v.iter().position(|(f, _)| f.id == first)
    {
        let winner = v.remove(i);
        v.insert(0, winner);
    }
    v
}

/// Where `appid` is installed: the first of [`installed_copies`].
pub(crate) fn find_installed(data: &Path, appid: u32) -> Option<(LibraryFolder, PathBuf)> {
    installed_copies(data, appid).into_iter().next()
}

/// The copies of `appid` besides the one that plays ([`installed_copies`]'s first): the other
/// connected folders that have its acf (the extra copies, kept untouched until the user deletes
/// one), each with its acf. A copy whose acf does not parse is left out, with a warning: nothing
/// can re-point the install record to it.
pub(crate) fn extra_copies(data: &Path, appid: u32) -> Vec<(LibraryFolder, PathBuf, AppManifest)> {
    installed_copies(data, appid)
        .into_iter()
        .skip(1)
        .filter_map(|(f, s)| match AppManifest::read_from(&s, appid) {
            Ok(Some(m)) => Some((f, s, m)),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(appid, folder = %f.id, error = %e, "an extra copy whose app manifest does not parse is left out");
                None
            }
        })
        .collect()
}

/// The refusal of an act on the library folder `f`, whose disk is not connected: plain words
/// ("This library folder's disk isn't connected. Connect it and try again."), which the app
/// shows as they are, ending with `then` ("and try again", "to delete the copy there"); the
/// folder's id and root are in `detail` (the app labels folders only by their location,
/// contract-changes "M4.5: polish" item 3). `Conflict`.
pub(crate) fn not_connected(f: &LibraryFolder, then: &str) -> CoreError {
    CoreError::conflict(format!(
        "This library folder's disk isn't connected. Connect it {then}."
    ))
    .with_detail(format!(
        "the library folder {} is not connected ({})",
        f.id, f.root
    ))
}

/// The titles whose only copy is in a library folder that is not connected (decision 28: they
/// read as not installed, with that folder named), by appid: an install record naming a folder
/// whose disk is not connected while no connected folder has the title's acf (`installed`). A
/// record with a `writing` mark (an install interrupted on that disk) counts too: its files are
/// on that disk. Reads `steam/installs` only while some folder is not connected.
pub(crate) fn away_titles(data: &Path, installed: &[u32]) -> Vec<(u32, LibraryFolder)> {
    if folders(data).iter().all(connected) {
        return Vec::new();
    }
    let rd = match std::fs::read_dir(wtm_steam::installs::dir(data)) {
        Ok(rd) => rd,
        Err(e) => {
            tracing::debug!(error = %e, "no install records to list");
            return Vec::new();
        }
    };
    let mut away: Vec<(u32, LibraryFolder)> = rd
        .filter_map(|entry| {
            let name = entry.ok()?.file_name();
            let appid: u32 = name.to_str()?.strip_suffix(".json")?.parse().ok()?;
            if installed.contains(&appid) {
                return None;
            }
            let f = locate(data, appid).disconnected().cloned()?;
            tracing::debug!(appid, folder = %f.id, "a title on a library folder that is not connected");
            Some((appid, f))
        })
        .collect();
    away.sort_by_key(|(a, _)| *a);
    away
}

/// The folder `appid`'s install record names (`InstallRecord.library`, M4 contracts A9), connected
/// or not, while `steam/libraries.toml` still lists it. `None` for a record from before M4 (the
/// default folder's), no record, or a folder that was removed.
pub(crate) fn recorded_folder(data: &Path, appid: u32) -> Option<LibraryFolder> {
    let id = InstallRecord::read(data, appid).ok().flatten()?.library?;
    folders(data).into_iter().find(|f| f.id == id)
}

/// The connected folder where an install of `appid` stopped before its acf, as its install
/// record says (a `writing` mark naming that folder, which has no acf of `appid`). Decision 28:
/// a second install made while the other copy's disk was away and then cut off goes on in this
/// folder once that disk is back, so the copy that came back stays untouched.
pub(crate) fn interrupted_folder(data: &Path, appid: u32) -> Option<LibraryFolder> {
    let r = InstallRecord::read(data, appid).ok().flatten()?;
    r.writing.as_ref()?;
    let id = r
        .library
        .unwrap_or_else(|| LibraryFolder::DEFAULT_ID.to_owned());
    let f = folders(data).into_iter().find(|f| f.id == id)?;
    let s = steamapps(&f)?;
    (connected(&f) && !s.join(AppManifest::file_name(appid)).is_file()).then_some(f)
}

/// Where `appid`'s files are (M4 task 5; review of WP-4.6): an acf in a connected folder, else the
/// folder its install record names (an install that was interrupted before its acf, or a folder
/// whose disk is not connected), else nowhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Located {
    /// Installed: the folder and its `steamapps`.
    Acf(LibraryFolder, PathBuf),
    /// Not found in a connected folder, but the record names this one.
    Recorded(LibraryFolder),
    Nowhere,
}

impl Located {
    /// The folder the title's files are in or go to, if any.
    pub(crate) fn folder(&self) -> Option<&LibraryFolder> {
        match self {
            Located::Acf(f, _) | Located::Recorded(f) => Some(f),
            Located::Nowhere => None,
        }
    }

    /// The recorded folder when its disk is not connected: the title's only copy is away, so it
    /// reads as not installed and installs into another folder (decision 28), while nothing
    /// uninstalls or verifies the copy on that disk.
    pub(crate) fn disconnected(&self) -> Option<&LibraryFolder> {
        match self {
            Located::Recorded(f) if !connected(f) => Some(f),
            _ => None,
        }
    }
}

/// [`Located`] of `appid`.
pub(crate) fn locate(data: &Path, appid: u32) -> Located {
    if let Some((f, s)) = find_installed(data, appid) {
        return Located::Acf(f, s);
    }
    recorded_folder(data, appid).map_or(Located::Nowhere, Located::Recorded)
}

/// The `libraryfolders.vdf` entries the Steam prefix's client gets besides the default folder
/// (M4 task 5): every other connected folder's `<root>/<subdir>` as `<L>:\<subdir>`, on the
/// letter the Steam prefix maps to its root.
pub(crate) fn client_library_folders(data: &Path) -> Vec<(PathBuf, String)> {
    folders(data)
        .into_iter()
        .filter(|f| !f.is_default() && connected(f))
        .filter_map(|f| {
            let dir = f.root.child(&f.subdir).ok()?;
            let dos = format!("{}:\\{}", f.letter.as_char().to_ascii_uppercase(), f.subdir);
            Some((dir.as_path().to_path_buf(), dos))
        })
        .collect()
}

/// Every installed title's acf in every connected folder, the copy that plays first (decision
/// 28: the folder the install record names wins a duplicate, else the first folder), then its
/// extra copies in folder order. The install record is read only for a duplicate.
pub(crate) fn installed_all(data: &Path) -> BTreeMap<u32, Vec<(AppManifest, LibraryFolder)>> {
    let mut by_id: BTreeMap<u32, Vec<(AppManifest, LibraryFolder)>> = BTreeMap::new();
    for (f, s) in connected_steamapps(data) {
        for m in AppManifest::scan(&s).0 {
            by_id.entry(m.appid).or_default().push((m, f.clone()));
        }
    }
    for (appid, copies) in &mut by_id {
        if copies.len() > 1
            && let Some(first) = record_library(data, *appid)
            && let Some(i) = copies.iter().position(|(_, f)| f.id == first)
        {
            let winner = copies.remove(i);
            copies.insert(0, winner);
        }
    }
    by_id
}

/// Every installed title's acf that plays ([`installed_all`]'s first of each).
pub(crate) fn installed_everywhere(data: &Path) -> BTreeMap<u32, (AppManifest, LibraryFolder)> {
    installed_all(data)
        .into_iter()
        .filter_map(|(id, v)| v.into_iter().next().map(|c| (id, c)))
        .collect()
}

// ---- class --------------------------------------------------------------------------------

/// The user's per-game source (`UserOverridesDto.source`, WP-4.3's overrides store), if any.
pub(crate) fn chosen_source(data: &Path, appid: u32) -> Option<Platform> {
    crate::services::compat::overrides_get(data, &GameId::steam(appid))
        .ok()
        .flatten()
        .and_then(|o| o.source)
}

/// The per-game source preference: the user's choice (`UserOverridesDto.source`), else Windows
/// for a title wintomac installed (its Windows depots are on disk), else none.
pub(crate) fn source_pref(data: &Path, appid: u32, installed_by_us: bool) -> SourcePreference {
    SourcePreference {
        prefer: chosen_source(data, appid).or(installed_by_us.then_some(Platform::Windows)),
    }
}

/// Whether wintomac has `appid`'s Windows build: an acf in a connected folder, or an install
/// record (an install in progress or interrupted, an adopted title, a folder whose disk is not
/// connected).
pub(crate) fn ours(data: &Path, appid: u32) -> bool {
    find_installed(data, appid).is_some()
        || InstallRecord::read(data, appid).ok().flatten().is_some()
}

/// Whether `steam install` refuses a title that wintomac does not have yet (M4 task 3, narrowed
/// by the review of WP-4.6): only a Mac-native title whose user chose its Mac build. With no
/// choice stored the Windows build installs as in M3 (and is logged): the source cannot be set
/// for a title that is not installed (`game_overrides_set` loads the subject first), nor from the
/// command line, and the frozen M3 lines install Red Eclipse 2 (which lists macOS) on fresh roots
/// (contract-changes "M4: WP-4.6", request 9).
pub(crate) fn refuses_install(class: Classification, chosen: Option<Platform>) -> bool {
    class == Classification::MacNative && chosen == Some(Platform::MacOs)
}

/// A title's platforms and class from what the caches hold.
pub(crate) fn classify(
    data: &Path,
    appid: u32,
    store: Option<&StoreItem>,
    pics: Option<&PicsSummary>,
    installed_by_us: bool,
) -> (Vec<Platform>, Classification) {
    let platforms = title_platforms(store, pics, installed_by_us);
    let mac_runs = pics.and_then(PicsSummary::mac_build_runs);
    let pref = source_pref(data, appid, installed_by_us);
    let class = classify_title(&platforms, mac_runs, pref);
    (platforms, class)
}

/// [`classify`] reading the caches itself (one title: `steam open`, the refusal message).
pub(crate) fn class_of(data: &Path, appid: u32) -> Classification {
    let store = wtm_steam::library::store::StoreCache::read(data);
    let pics = PicsSummary::read(data, appid);
    classify(
        data,
        appid,
        store.items.get(&appid),
        pics.as_ref(),
        ours(data, appid),
    )
    .1
}

// ---- launchers ----------------------------------------------------------------------------

/// The compiled catalog's launchers (`catalog/launchers.toml`), none when it cannot load.
pub(crate) fn catalog_launchers() -> &'static [LauncherEntry] {
    wtm_catalog::compiled()
        .map(|c| c.catalog().launchers.launchers.as_slice())
        .unwrap_or(&[])
}

/// The marker strings of PICS's default Windows launch entry (executable and arguments).
fn pics_markers(pics: Option<&PicsSummary>) -> Vec<String> {
    pics.and_then(|p| p.launch_entries().first())
        .map(LaunchSummary::markers)
        .unwrap_or_default()
}

/// The launcher a title needs: the install's scan (unless the PICS entry vetoes it), else the
/// one PICS's launch entry names. `None` when neither knows one.
pub(crate) fn launcher_of(
    scan: Option<&PreScan>,
    pics: Option<&PicsSummary>,
    launchers: &[LauncherEntry],
) -> Option<String> {
    let markers: Vec<String> = pics_markers(pics)
        .into_iter()
        .map(|m| m.to_lowercase())
        .collect();
    let vetoed = |id: &str| {
        launchers.iter().filter(|l| l.id == id).any(|l| {
            l.not_if_pics_args.iter().any(|n| {
                let n = n.to_lowercase();
                !n.is_empty() && markers.iter().any(|m| m.contains(&n))
            })
        })
    };
    if let Some(id) = scan.and_then(|s| s.launcher.as_deref())
        && !vetoed(id)
    {
        return Some(id.to_owned());
    }
    if markers.is_empty() {
        return None;
    }
    let ix = wtm_pe::FileIndex::from_list(std::iter::empty::<&str>());
    let launch = wtm_pe::ManifestLaunch {
        exe: None,
        osarch: None,
        markers: pics_markers(pics),
    };
    wtm_pe::scan_manifest(
        &ix,
        &launch,
        &wtm_pe::ScanCatalog {
            launchers,
            redists: &[],
        },
    )
    .launcher
}

/// [`launcher_of`] reading the install record and the PICS cache of `appid`.
pub(crate) fn launcher_for(data: &Path, appid: u32) -> Option<String> {
    let rec = InstallRecord::read(data, appid).ok().flatten();
    let pics = PicsSummary::read(data, appid);
    launcher_of(
        rec.as_ref().and_then(|r| r.scan.as_ref()),
        pics.as_ref(),
        catalog_launchers(),
    )
}

// ---- launch variants --------------------------------------------------------------------

/// Splits a Steam `arguments` line the way Steam passes it: on blanks, with `"…"` keeping blanks
/// and `\"` a literal quote.
pub(crate) fn split_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
                any = true;
            }
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// Joins arguments for a Steam launch option: an argument with a blank or a quote is quoted.
pub(crate) fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.chars().any(|c| c.is_whitespace() || c == '"') {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The Windows entries of PICS's cache that start a file (not a `link2ea://` URL), with their
/// index: PICS's own when it has one, else the position.
fn file_entries(pics: &PicsSummary) -> Vec<(u32, &LaunchSummary)> {
    pics.launch_entries()
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.is_url())
        .map(|(i, l)| (l.index.unwrap_or(u32::try_from(i).unwrap_or(u32::MAX)), l))
        .collect()
}

/// PICS's launch variants of `appid` for the game page (contracts D3): every Windows entry that
/// starts a file, default first. Empty without a schema-2 PICS cache.
pub(crate) fn variants(data: &Path, appid: u32) -> Vec<LaunchVariantView> {
    let Some(pics) = PicsSummary::read(data, appid) else {
        return Vec::new();
    };
    file_entries(&pics)
        .into_iter()
        .map(|(index, l)| LaunchVariantView {
            index,
            description: l
                .description
                .clone()
                .unwrap_or_else(|| match l.kind.as_deref() {
                    Some("default") | None => "Play".to_owned(),
                    Some(k) => k.to_owned(),
                }),
            exe: l.executable.replace('\\', "/"),
            args: l.arguments.clone().unwrap_or_default(),
        })
        .collect()
}

/// The PICS entry a launch uses: `variant` (PICS's index) when the cache has it, else the
/// default (the first file entry).
pub(crate) fn entry_of(pics: &PicsSummary, variant: Option<u32>) -> Option<LaunchSummary> {
    let entries = file_entries(pics);
    variant
        .and_then(|v| entries.iter().find(|(i, _)| *i == v))
        .or_else(|| entries.first())
        .map(|(_, l)| (*l).clone())
}

// ---- the AppDefaults floor ---------------------------------------------------------------

/// Every installed Steam title's `.exe` files, relative to its install folder, in every connected
/// library folder (M4 task 13; research 09 §1 Layer 1): what WP-4.7's per-exe AppDefaults floor
/// keys. A title whose folder lists no exe is left out.
pub(crate) fn floor_exes(data: &Path) -> BTreeMap<GameId, Vec<String>> {
    installed_everywhere(data)
        .into_iter()
        .filter_map(|(appid, (m, f))| {
            let root = steamapps(&f)?.join("common").join(&m.installdir);
            let exes = wtm_steam::installs::exe_files(&root);
            (!exes.is_empty()).then(|| (GameId::steam(appid), exes))
        })
        .collect()
}

/// [`floor_exes`] of one title: `None` when it is not installed in a connected folder.
pub(crate) fn floor_exes_of(data: &Path, appid: u32) -> Option<Vec<String>> {
    let (_, steamapps) = find_installed(data, appid)?;
    let m = AppManifest::read_from(&steamapps, appid).ok().flatten()?;
    Some(wtm_steam::installs::exe_files(
        &steamapps.join("common").join(&m.installdir),
    ))
}

// ---- the Steam launch option --------------------------------------------------------------

/// What the "Copy Steam launch option" button copies (U8, 2026-11-09: wintomac never writes
/// Steam's `localconfig.vdf`; the user pastes the text into Steam ▸ Properties ▸ Launch Options).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SteamLaunchOption {
    /// The arguments wintomac adds after Steam's own entry, quoted for Steam; `None` when it adds
    /// none, so there is nothing to copy.
    pub(crate) text: Option<String>,
    /// wintomac starts another program than Steam's default entry (a launch variant or a
    /// recipe's `launch.replace_exe`), which a launch option alone cannot change.
    pub(crate) other_program: bool,
}

/// [`SteamLaunchOption`] from a plan's program arguments and the PICS entry they start with:
/// what follows the entry's own arguments (the renderer's API switch, then `launch.args`). An
/// `-applaunch` plan's arguments start with `-applaunch <appid>`, which Steam's Play does itself.
pub(crate) fn launch_option_of(
    program_args: &[String],
    entry_args: &[String],
    appid: u32,
    other_program: bool,
) -> SteamLaunchOption {
    let applaunch = ["-applaunch".to_owned(), appid.to_string()];
    let rest = if program_args.starts_with(&applaunch) {
        &program_args[2..]
    } else if program_args.starts_with(entry_args) {
        &program_args[entry_args.len()..]
    } else {
        program_args
    };
    SteamLaunchOption {
        text: (!rest.is_empty()).then(|| join_args(rest)),
        other_program,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(entries: &[(&str, Option<&str>)]) -> PicsSummary {
        PicsSummary {
            schema: PicsSummary::SCHEMA,
            appid: 1,
            name: None,
            oslist: vec![Platform::Windows],
            installdir: Some("T".into()),
            buildids: BTreeMap::new(),
            cloud: false,
            auto_cloud: false,
            windows_exe: entries.first().map(|e| e.0.to_owned()),
            change_number: None,
            fetched_at: 0,
            launch: entries
                .iter()
                .enumerate()
                .map(|(i, (exe, args))| LaunchSummary {
                    index: Some(u32::try_from(i).unwrap()),
                    executable: (*exe).to_owned(),
                    arguments: args.map(str::to_owned),
                    workingdir: None,
                    kind: (i == 0).then(|| "default".to_owned()),
                    description: None,
                    osarch: None,
                })
                .collect(),
            depots: Vec::new(),
        }
    }

    fn launchers() -> Vec<LauncherEntry> {
        let l = catalog_launchers().to_vec();
        assert!(
            l.iter().any(|l| l.id == "ea-app"),
            "the compiled catalog's launchers"
        );
        l
    }

    #[test]
    fn titles_launchers_come_from_the_scan_or_the_pics_entry() {
        let l = launchers();
        let ea = summary(&[("link2ea://launchgame/1238810?platform=steam", None)]);
        assert_eq!(launcher_of(None, Some(&ea), &l).as_deref(), Some("ea-app"));
        let ea2 = summary(&[("steam2ea://launchgame/1328670", None)]);
        assert_eq!(launcher_of(None, Some(&ea2), &l).as_deref(), Some("ea-app"));
        let rdr2 = summary(&[("PlayRDR2.exe", None)]);
        assert_eq!(
            launcher_of(None, Some(&rdr2), &l).as_deref(),
            Some("rockstar")
        );
        let plain = summary(&[("Game.exe", Some("-windowed"))]);
        assert_eq!(launcher_of(None, Some(&plain), &l), None);
        assert_eq!(launcher_of(None, None, &l), None);
        // The install's scan, unless PICS's entry carries a negative marker for that launcher.
        let scan = PreScan {
            launcher: Some("ubisoft-connect".into()),
            ..PreScan::default()
        };
        assert_eq!(
            launcher_of(Some(&scan), Some(&plain), &l).as_deref(),
            Some("ubisoft-connect")
        );
        let ucs = summary(&[("Game.exe", Some("-upc_ucs_mode -uplay_steam_mode"))]);
        assert_eq!(
            launcher_of(Some(&scan), Some(&ucs), &l),
            None,
            "Ubisoft Connect Services"
        );
        // A schema-1 cache is a miss.
        let mut old = ea.clone();
        old.schema = 1;
        assert_eq!(launcher_of(None, Some(&old), &l), None);
    }

    #[test]
    fn titles_split_args_as_steam_does() {
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("  -a   -b "), ["-a", "-b"]);
        assert_eq!(
            split_args(r#"-screen-fullscreen 0 -name "Two Words" -q \"x\""#),
            [
                "-screen-fullscreen",
                "0",
                "-name",
                "Two Words",
                "-q",
                "\"x\""
            ]
        );
        assert_eq!(split_args(r#"-e """#), ["-e", ""]);
        let back = join_args(&split_args(r#"-name "Two Words" -e """#));
        assert_eq!(back, r#"-name "Two Words" -e """#);
    }

    #[test]
    fn titles_variants_are_pics_file_entries_by_pics_index() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = summary(&[
            ("bin\\Game.exe", None),
            ("link2ea://launchgame/1", None),
            ("bin\\Game.exe", Some("-vulkan")),
        ]);
        s.launch[2].description = Some("Vulkan".into());
        s.write(tmp.path()).unwrap();
        let v = variants(tmp.path(), 1);
        assert_eq!(v.len(), 2, "the URL entry is no variant");
        assert_eq!((v[0].index, v[0].description.as_str()), (0, "Play"));
        assert_eq!(v[0].exe, "bin/Game.exe");
        assert_eq!((v[1].index, v[1].args.as_str()), (2, "-vulkan"));
        assert_eq!(
            entry_of(&s, Some(2)).unwrap().arguments.as_deref(),
            Some("-vulkan")
        );
        assert_eq!(
            entry_of(&s, Some(9)).unwrap().index,
            Some(0),
            "an unknown pick is the default"
        );
        assert_eq!(entry_of(&s, None).unwrap().index, Some(0));
        assert!(variants(tmp.path(), 2).is_empty());
    }

    #[test]
    fn titles_launch_option_is_what_wintomac_adds_after_steams_entry() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let o = launch_option_of(
            &a(&["-windowed", "-dx11", "-name", "A B"]),
            &a(&["-windowed"]),
            7,
            false,
        );
        assert_eq!(o.text.as_deref(), Some(r#"-dx11 -name "A B""#));
        assert!(!o.other_program);
        let none = launch_option_of(&a(&["-windowed"]), &a(&["-windowed"]), 7, false);
        assert_eq!(none.text, None);
        let applaunch =
            launch_option_of(&a(&["-applaunch", "7", "-x"]), &a(&["-windowed"]), 7, false);
        assert_eq!(applaunch.text.as_deref(), Some("-x"));
        let other = launch_option_of(&a(&["-y"]), &a(&["-windowed"]), 7, true);
        assert_eq!(
            (other.text.as_deref(), other.other_program),
            (Some("-y"), true)
        );
    }

    fn acf(steamapps: &Path, appid: u32, dir: &str) {
        std::fs::create_dir_all(steamapps.join("common").join(dir)).unwrap();
        std::fs::write(
            steamapps.join(AppManifest::file_name(appid)),
            format!(
                "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"T{appid}\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"
            ),
        )
        .unwrap();
    }

    /// An install record of `appid` in `installdir`, with `entry` and, when set, `library`.
    fn record(data: &Path, appid: u32, dir: &str, entry: Option<&str>, library: Option<&str>) {
        let mut r = InstallRecord::new(
            appid,
            wtm_model::DownloaderKind::Steamroom,
            "english",
            None,
            dir,
            1,
        );
        r.entry = entry.map(str::to_owned);
        r.library = library.map(str::to_owned);
        r.write(data).unwrap();
    }

    fn pics_of(data: &Path, appid: u32, entries: &[(&str, Option<&str>)]) {
        let mut p = summary(entries);
        p.appid = appid;
        p.write(data).unwrap();
    }

    fn second_folder(real: &Path, data: &Path) -> LibraryFolder {
        let ext = real.join("Games");
        std::fs::create_dir_all(&ext).unwrap();
        wtm_store::libraries::add(
            &wtm_store::Paths::custom(data),
            &wtm_model::UnixPath::new(&ext).unwrap(),
        )
        .unwrap()
    }

    /// `launch_entry` (contracts C1, K1-1; review of WP-4.6): PICS's default entry with its
    /// arguments as Steam splits them, the user's variant with its own, a URL entry never (the
    /// record's entry then, with no arguments), and a title in a second library folder.
    #[test]
    fn titles_launch_entry_carries_the_pics_entrys_arguments() {
        use crate::services::steam::manage::launch_entry;
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let data = real.join("data");
        let default = wtm_model::default_steamapps(&data);
        acf(&default, 10, "Ten");
        std::fs::create_dir_all(default.join("common/Ten/bin")).unwrap();
        std::fs::write(default.join("common/Ten/bin/Game.exe"), b"MZ").unwrap();
        std::fs::write(default.join("common/Ten/Launcher.exe"), b"MZ").unwrap();
        record(&data, 10, "Ten", Some("Launcher.exe"), None);
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        // No PICS cache: the record's entry, no arguments (as before M4).
        let e = launch_entry(&data, 10, None).unwrap();
        assert!(
            e.exe.as_str().ends_with("common/Ten/Launcher.exe"),
            "{}",
            e.exe
        );
        assert!(e.args.is_empty());
        pics_of(
            &data,
            10,
            &[
                ("bin\\Game.exe", Some("-screen-fullscreen 0")),
                ("link2ea://launchgame/10", None),
                ("bin\\Game.exe", Some(r#"-vulkan -name "Two Words""#)),
            ],
        );
        let e = launch_entry(&data, 10, None).unwrap();
        assert!(
            e.exe.as_str().ends_with("common/Ten/bin/Game.exe"),
            "{}",
            e.exe
        );
        assert_eq!(e.args, a(&["-screen-fullscreen", "0"]));
        let v = launch_entry(&data, 10, Some(2)).unwrap();
        assert_eq!(v.args, a(&["-vulkan", "-name", "Two Words"]));
        assert_eq!(
            launch_entry(&data, 10, Some(1)).unwrap().args,
            a(&["-screen-fullscreen", "0"]),
            "the URL entry is no variant: the default"
        );
        // Only a URL entry (the EA app's): the record's entry, no arguments.
        pics_of(&data, 10, &[("link2ea://launchgame/10", Some("-x"))]);
        let e = launch_entry(&data, 10, None).unwrap();
        assert!(
            e.exe.as_str().ends_with("common/Ten/Launcher.exe"),
            "{}",
            e.exe
        );
        assert!(e.args.is_empty());
        // A PICS entry that is not a file in the folder: the record's entry too.
        pics_of(&data, 10, &[("Missing.exe", Some("-y"))]);
        assert!(launch_entry(&data, 10, None).unwrap().args.is_empty());

        // A title in the second folder.
        let f = second_folder(&real, &data);
        let other = steamapps(&f).unwrap();
        acf(&other, 20, "Twenty");
        std::fs::write(other.join("common/Twenty/Twenty.exe"), b"MZ").unwrap();
        record(&data, 20, "Twenty", None, Some(&f.id));
        pics_of(&data, 20, &[("Twenty.exe", Some("-windowed"))]);
        let e = launch_entry(&data, 20, None).unwrap();
        assert!(e.exe.as_path().starts_with(&other), "{}", e.exe);
        assert_eq!(e.args, a(&["-windowed"]));
    }

    /// Where a title is (review of WP-4.6): its acf in a connected folder, else the folder its
    /// record names (connected or not), else nowhere; a removed folder is nowhere.
    #[test]
    fn titles_locate_reads_the_record_when_no_acf_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let data = real.join("data");
        let f = second_folder(&real, &data);
        assert_eq!(locate(&data, 30), Located::Nowhere);
        record(&data, 30, "Thirty", None, Some(&f.id));
        assert_eq!(locate(&data, 30), Located::Recorded(f.clone()));
        assert_eq!(locate(&data, 30).disconnected(), None, "connected");
        assert!(ours(&data, 30), "an install record is ours");
        acf(&steamapps(&f).unwrap(), 30, "Thirty");
        assert!(matches!(locate(&data, 30), Located::Acf(g, _) if g.id == f.id));
        std::fs::remove_dir_all(real.join("Games")).unwrap();
        let gone = locate(&data, 30);
        assert_eq!(gone.disconnected().map(|g| g.id.as_str()), Some("lf-2"));
        record(&data, 31, "ThirtyOne", None, Some("lf-9"));
        assert_eq!(
            locate(&data, 31),
            Located::Nowhere,
            "a folder no longer listed"
        );
        assert_eq!(recorded_folder(&data, 31), None);
    }

    /// Decision 28: with two copies, the one in the folder the install record names plays (the
    /// copy installed last), whichever folder comes first in `steam/libraries.toml`; the other
    /// is an extra copy. Without a record the first folder's copy plays. A record naming a
    /// folder with no acf (an install interrupted there) leaves the complete copy playing.
    #[test]
    fn titles_the_copy_the_record_names_plays_and_the_other_is_extra() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let data = real.join("data");
        let default = wtm_model::default_steamapps(&data);
        let f = second_folder(&real, &data);
        let other = steamapps(&f).unwrap();
        acf(&default, 40, "Forty");
        acf(&other, 40, "Forty");
        // No record: the default folder (first) plays, lf-2 holds the extra copy.
        assert_eq!(find_installed(&data, 40).unwrap().0.id, "default");
        let ids = |v: Vec<(LibraryFolder, PathBuf, AppManifest)>| {
            v.into_iter().map(|(f, _, _)| f.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(extra_copies(&data, 40)), ["lf-2"]);
        // The record names lf-2 (installed there last): lf-2 plays, the default copy is extra.
        record(&data, 40, "Forty", None, Some(&f.id));
        assert_eq!(find_installed(&data, 40).unwrap().0.id, "lf-2");
        assert!(matches!(locate(&data, 40), Located::Acf(g, _) if g.id == "lf-2"));
        assert_eq!(ids(extra_copies(&data, 40)), ["default"]);
        let all = installed_all(&data);
        let order: Vec<&str> = all[&40].iter().map(|(_, f)| f.id.as_str()).collect();
        assert_eq!(order, ["lf-2", "default"]);
        assert_eq!(installed_everywhere(&data)[&40].1.id, "lf-2");
        // A record from before M4 (no `library`) is the default folder's.
        record(&data, 40, "Forty", None, None);
        assert_eq!(find_installed(&data, 40).unwrap().0.id, "default");
        // The record names the default folder, whose install stopped before its acf: lf-2's
        // complete copy plays and there is no extra copy.
        std::fs::remove_file(default.join(AppManifest::file_name(40))).unwrap();
        assert_eq!(find_installed(&data, 40).unwrap().0.id, "lf-2");
        assert!(extra_copies(&data, 40).is_empty());
    }

    /// Decision 28: a title whose record names a folder that is not connected, with no acf in a
    /// connected folder, is away (by appid, with its folder); once a copy is in a connected
    /// folder, or the folder is back, it is not.
    #[test]
    fn titles_away_lists_a_title_whose_only_copy_is_on_a_disconnected_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let data = real.join("data");
        let f = second_folder(&real, &data);
        acf(&steamapps(&f).unwrap(), 50, "Fifty");
        record(&data, 50, "Fifty", None, Some(&f.id));
        assert!(away_titles(&data, &[]).is_empty(), "connected");
        let ext = real.join("Games");
        let parked = real.join("Games.away");
        std::fs::rename(&ext, &parked).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        let away = away_titles(&data, &[]);
        assert_eq!(away.len(), 1);
        assert_eq!((away[0].0, away[0].1.id.as_str()), (50, "lf-2"));
        assert!(away_titles(&data, &[50]).is_empty(), "installed elsewhere");
        std::fs::remove_dir(&ext).unwrap();
        std::fs::rename(&parked, &ext).unwrap();
        assert!(away_titles(&data, &[]).is_empty(), "back");
        assert_eq!(find_installed(&data, 50).unwrap().0.id, "lf-2");
    }

    /// `libraryfolders.vdf` gets every other connected folder once, on its own letter.
    #[test]
    fn titles_client_library_folders_are_the_other_connected_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let data = real.join("data");
        assert!(client_library_folders(&data).is_empty());
        let f = second_folder(&real, &data);
        let v = client_library_folders(&data);
        let letter = f.letter.as_char().to_ascii_uppercase();
        assert_eq!(
            v,
            [(
                real.join("Games").join(&f.subdir),
                format!("{letter}:\\{}", f.subdir)
            )]
        );
        std::fs::remove_dir_all(real.join("Games")).unwrap();
        assert!(client_library_folders(&data).is_empty(), "not connected");
    }

    /// `steam install` refuses only a Mac-native title whose user chose its Mac build.
    #[test]
    fn titles_install_refusal_needs_the_users_mac_choice() {
        use Classification::*;
        assert!(refuses_install(MacNative, Some(Platform::MacOs)));
        assert!(!refuses_install(MacNative, None), "no choice: as in M3");
        assert!(!refuses_install(MacNative, Some(Platform::Windows)));
        assert!(!refuses_install(Windows, Some(Platform::MacOs)));
        assert!(!refuses_install(LinuxOnly, None));
    }

    /// `needs-launcher:<id>` from PICS's launch entry or a session's hand-off (task 10), and what
    /// a session's outcome records (review of WP-4.6).
    #[test]
    fn titles_launcher_flags_and_session_outcomes() {
        use crate::services::steam::manage::{flags, record_launcher_outcome};
        use wtm_model::Outcome;
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let names = |v: Vec<wtm_model::IssueFlag>| {
            v.iter().map(|f| f.as_str().to_owned()).collect::<Vec<_>>()
        };
        pics_of(data, 40, &[("link2ea://launchgame/40", None)]);
        assert_eq!(
            names(flags(data, 40)),
            ["needs-launcher:ea-app"],
            "not installed"
        );
        assert!(flags(data, 41).is_empty());

        // No record: nothing to keep it in.
        let hand = Outcome::NeedsLauncher {
            launcher: "ubisoft-connect".into(),
        };
        assert!(!record_launcher_outcome(data, 41, &hand).unwrap());
        record(data, 41, "FortyOne", None, None);
        assert!(record_launcher_outcome(data, 41, &hand).unwrap());
        assert!(
            !record_launcher_outcome(data, 41, &hand).unwrap(),
            "already kept"
        );
        assert_eq!(names(flags(data, 41)), ["needs-launcher:ubisoft-connect"]);
        assert!(
            !record_launcher_outcome(data, 41, &Outcome::CleanExit { code: 0 }).unwrap(),
            "another outcome changes nothing"
        );
        // A hand-off keeps the launcher the title is known to need, else the generic one.
        record(data, 40, "Forty", None, None);
        assert!(record_launcher_outcome(data, 40, &Outcome::LauncherHandoff).unwrap());
        assert_eq!(
            InstallRecord::read(data, 40)
                .unwrap()
                .unwrap()
                .handoff_launcher
                .as_deref(),
            Some("ea-app")
        );
        record(data, 42, "FortyTwo", None, None);
        assert!(record_launcher_outcome(data, 42, &Outcome::LauncherHandoff).unwrap());
        assert_eq!(names(flags(data, 42)), ["needs-launcher:launcher"]);
    }

    #[test]
    fn titles_floor_lists_every_installed_titles_exes_in_every_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let data = real.join("data");
        let default = wtm_model::default_steamapps(&data);
        acf(&default, 10, "Ten");
        std::fs::write(default.join("common/Ten/Ten.exe"), b"MZ").unwrap();
        std::fs::create_dir_all(default.join("common/Ten/bin")).unwrap();
        std::fs::write(default.join("common/Ten/bin/Launcher.exe"), b"MZ").unwrap();
        acf(&default, 30, "NoExe");
        let ext = real.join("Games");
        std::fs::create_dir_all(&ext).unwrap();
        let f = wtm_store::libraries::add(
            &wtm_store::Paths::custom(&data),
            &wtm_model::UnixPath::new(&ext).unwrap(),
        )
        .unwrap();
        let other = steamapps(&f).unwrap();
        acf(&other, 20, "Twenty");
        std::fs::write(other.join("common/Twenty/twenty.EXE"), b"MZ").unwrap();
        assert_eq!(folders(&data).len(), 2);
        let floor = floor_exes(&data);
        assert_eq!(
            floor.keys().cloned().collect::<Vec<_>>(),
            [GameId::steam(10), GameId::steam(20)],
            "a title with no exe is left out"
        );
        assert_eq!(floor[&GameId::steam(10)], ["Ten.exe", "bin/Launcher.exe"]);
        assert_eq!(floor_exes_of(&data, 20).unwrap(), ["twenty.EXE"]);
        assert_eq!(find_installed(&data, 20).unwrap().0.id, f.id);
        assert!(floor_exes_of(&data, 99).is_none());
    }
}
