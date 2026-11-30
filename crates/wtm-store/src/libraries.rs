//! `steam/libraries.toml`: every Steam library folder, the default one included (ARCHITECTURE
//! §5 "Library folders", M4 contracts A9, B3; WP-4.10).
//!
//! - **The file.** `schema = 1` and one `[[folder]]` table per folder (`wtm_model::LibraryFolder`).
//!   It is written atomically under `locks/steam-libraries.lock`, and every read-modify-write
//!   ([`add`], [`remove`], [`register_in_place`]) holds that lock from the read to the write, so
//!   the app and a CLI never lose each other's change. Readers accept schema N and N−1 (§5 rule
//!   6); a newer file is `SchemaTooNew`. A missing file is the default folder alone.
//! - **The default folder** (`default`, `s:` → `$DATA/steam/library`, registered by the client as
//!   `S:\SteamLibrary`) is always listed first, whatever the file says: the data root never moves
//!   (§5 rule 9), so its entry is recomputed from the data root.
//! - **Letters are stable.** A folder gets the first of [`LETTERS`] no listed folder holds, once,
//!   and keeps it while it is listed: removing a middle folder shifts nothing. The order is the
//!   Steam prefix's (`wtm_prefix::drives::LIBRARY_LETTERS`: `s`–`x`, then `e`–`r` without `i`),
//!   so never `c:`, `d:`, `i:`, `y:` or `z:`, and at most 19 folders.
//! - **Ids.** `default`, then `lf-2`, `lf-3`, …: one more than the highest listed.
//! - **The marker.** Adding or adopting a folder writes [`MARKER_FILE`] into the library folder
//!   (`<root>/<subdir>/`, beside `steamapps`), holding a random token that the folder's `marker`
//!   records. [`connected`] needs that token back, not only the path: another disk mounted under
//!   the same name is "not connected" (kickoff R13). A folder added again keeps the token it
//!   already carries.
//! - **Added folders** ([`add`]): an existing absolute directory, not inside the data root and
//!   not inside (or around) another listed folder. `<dir>/SteamLibrary/steamapps` is made, and the
//!   letter maps `<dir>`, so the client registers `<L>:\SteamLibrary`.
//! - **Adopted folders** ([`register_in_place`], `steam adopt`): an existing library, found as
//!   `<dir>/steamapps`, `<dir>/SteamLibrary/steamapps`, or a CrossOver/Whisky bottle's
//!   `<dir>/drive_c/Program Files (x86)/Steam/steamapps`. Nothing is copied: the letter maps the
//!   library folder's parent, and `subdir` is its own name. That parent can lie above the folder
//!   the user picked (`<dir>/steamapps` maps `<dir>/..`), so it is checked like an added
//!   folder's root and more ([`check_mapped_root`]): never one inside or around the data root,
//!   one that holds the home folder, the parent of a disk (a library at the top of a volume
//!   would map `/Volumes`), or one around another listed folder that is not that folder's own
//!   root.

use crate::error::{IoContext as _, Result, StoreError};
use crate::fsutil;
use crate::locks::{LockMode, Locks, ResourceLock};
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{DriveLetter, LibraryFolder, STEAM_LIBRARY_DIR, UnixPath, steamapps_of};

/// The library letters in the order folders get them: the Steam prefix's
/// (`wtm_prefix::drives::LIBRARY_LETTERS`; a core test checks that both agree).
pub const LETTERS: [char; 19] = [
    's', 't', 'u', 'v', 'w', 'x', 'e', 'f', 'g', 'h', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r',
];

/// The file wintomac writes into a library folder (`<root>/<subdir>/`) to recognise it.
pub const MARKER_FILE: &str = ".wintomac-library";

/// The resource of `locks/steam-libraries.lock`.
pub const LOCK: &str = "steam-libraries";

/// How long a writer waits for another one.
const LOCK_WAIT: Duration = Duration::from_secs(30);

/// A bottle's Steam folder below the bottle (`register_in_place`).
const BOTTLE_STEAM: &str = "drive_c/Program Files (x86)/Steam";

/// The file: `schema = 1` and `[[folder]]` tables, in letter order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibrariesFile {
    pub schema: u32,
    #[serde(default, rename = "folder")]
    pub folders: Vec<LibraryFolder>,
}

/// Only the schema, to refuse a newer file before parsing it strictly.
#[derive(Deserialize)]
struct SchemaOnly {
    schema: u32,
}

impl LibrariesFile {
    /// The schema this build writes.
    pub const SCHEMA: u32 = 1;

    /// Readers accept N and N−1 (§5 rule 6).
    pub fn readable_schema(schema: u32) -> bool {
        schema == Self::SCHEMA || schema.saturating_add(1) == Self::SCHEMA
    }

    /// The folder `id`.
    pub fn folder(&self, id: &str) -> Option<&LibraryFolder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// The default folder (`s:`).
    pub fn default_folder(&self) -> Option<&LibraryFolder> {
        self.folders.iter().find(|f| f.is_default())
    }

    /// The first letter of [`LETTERS`] no folder holds.
    fn free_letter(&self) -> Option<DriveLetter> {
        LETTERS
            .iter()
            .find(|l| !self.folders.iter().any(|f| f.letter.as_char() == **l))
            .and_then(|l| DriveLetter::new(*l).ok())
    }

    /// `lf-<n>`, one more than the highest listed (`lf-2` first: the default folder is the first).
    fn next_id(&self) -> String {
        let n = self
            .folders
            .iter()
            .filter_map(|f| f.id.strip_prefix("lf-")?.parse::<u32>().ok())
            .max()
            .unwrap_or(1);
        format!("lf-{}", n.saturating_add(1).max(2))
    }

    /// Refuses a file the Steam prefix could not map: an empty or duplicate id, a letter outside
    /// [`LETTERS`] or used twice, a `subdir` that is not one path component.
    fn check(&self, path: &Path) -> Result<()> {
        let bad = |why: String| Err(StoreError::corrupt(path, why));
        for (i, f) in self.folders.iter().enumerate() {
            if f.id.is_empty() {
                return bad("a folder without an id".into());
            }
            if !LETTERS.contains(&f.letter.as_char()) {
                return bad(format!(
                    "folder {} is on {}:, which is not a library letter",
                    f.id,
                    f.letter.as_char()
                ));
            }
            if steamapps_of(f).is_err() {
                return bad(format!("folder {}: subdir {:?}", f.id, f.subdir));
            }
            for g in &self.folders[..i] {
                if g.id == f.id {
                    return bad(format!("two folders are {}", f.id));
                }
                if g.letter == f.letter {
                    return bad(format!("two folders are on {}:", f.letter.as_char()));
                }
            }
        }
        Ok(())
    }
}

fn default_folder(paths: &Paths) -> Result<LibraryFolder> {
    LibraryFolder::default_of(paths.data())
        .map_err(|e| StoreError::invalid("data root", e.to_string()))
}

/// Every library folder of the data root, the default first (see the module docs). Reads only:
/// no lock, nothing created.
pub fn load(paths: &Paths) -> Result<LibrariesFile> {
    let path = paths.steam_libraries_toml();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LibrariesFile {
                schema: LibrariesFile::SCHEMA,
                folders: vec![default_folder(paths)?],
            });
        }
        Err(e) => return Err(StoreError::io(&path, e)),
    };
    parse(paths, &path, &text)
}

fn parse(paths: &Paths, path: &Path, text: &str) -> Result<LibrariesFile> {
    let schema: SchemaOnly =
        toml::from_str(text).map_err(|e| StoreError::corrupt(path, e.to_string()))?;
    if !LibrariesFile::readable_schema(schema.schema) {
        return Err(StoreError::SchemaTooNew {
            what: path.display().to_string(),
            found: schema.schema,
            reads: LibrariesFile::SCHEMA,
            reads_prev: LibrariesFile::SCHEMA.saturating_sub(1),
        });
    }
    let mut file: LibrariesFile =
        toml::from_str(text).map_err(|e| StoreError::corrupt(path, e.to_string()))?;
    // The default folder first, as the data root says it is.
    file.folders.retain(|f| !f.is_default());
    file.folders.insert(0, default_folder(paths)?);
    file.schema = LibrariesFile::SCHEMA;
    file.check(path)?;
    Ok(file)
}

/// Writes `steam/libraries.toml` atomically, under `locks/steam-libraries.lock`.
pub fn save(paths: &Paths, file: &LibrariesFile) -> Result<()> {
    let _lock = lock(paths)?;
    write(paths, file)
}

fn lock(paths: &Paths) -> Result<ResourceLock> {
    Locks::new(paths.locks()).acquire(LOCK, LockMode::Exclusive, LOCK_WAIT, &|| false)
}

fn write(paths: &Paths, file: &LibrariesFile) -> Result<()> {
    let path = paths.steam_libraries_toml();
    let mut file = file.clone();
    file.schema = LibrariesFile::SCHEMA;
    file.check(&path)?;
    let text =
        toml::to_string(&file).map_err(|e| StoreError::invalid("libraries.toml", e.to_string()))?;
    fsutil::ensure_dir(&paths.steam())?;
    fsutil::atomic_write(&path, text.as_bytes(), fsutil::RW_FILE)
}

/// The library folder itself: `<root>/<subdir>` (`steamapps` is inside it).
pub fn folder_dir(folder: &LibraryFolder) -> PathBuf {
    folder.root.as_path().join(&folder.subdir)
}

/// Whether `folder`'s volume is connected: the default folder when its root is a directory or
/// not made yet (it lives on the data root); any other when its [`MARKER_FILE`] holds its token,
/// so a disk mounted under the same name is not it.
pub fn connected(folder: &LibraryFolder) -> bool {
    if folder.is_default() {
        return true;
    }
    !folder.marker.is_empty()
        && read_marker(&folder_dir(folder)).is_some_and(|m| m == folder.marker)
}

/// The installed apps of a folder: its `steamapps/appmanifest_*.acf` files (0 when it is not
/// connected).
pub fn apps(folder: &LibraryFolder) -> u32 {
    let Ok(steamapps) = steamapps_of(folder) else {
        return 0;
    };
    let Ok(rd) = std::fs::read_dir(steamapps.as_path()) else {
        return 0;
    };
    let n = rd
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("appmanifest_")
                && n.ends_with(".acf")
                && e.file_type().is_ok_and(|t| t.is_file())
        })
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn read_marker(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(MARKER_FILE)).ok()?;
    let m = text.trim();
    (!m.is_empty()).then(|| m.to_owned())
}

/// The marker [`MARKER_FILE`] in `dir` holds, if any.
pub fn marker_at(dir: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(dir.join(MARKER_FILE)) {
        Ok(t) => Ok(Some(t.trim().to_owned()).filter(|m| !m.is_empty())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).at(dir.join(MARKER_FILE)),
    }
}

/// The token a folder already carries, or a new one written into it.
fn ensure_marker(dir: &Path) -> Result<String> {
    if let Some(m) = read_marker(dir) {
        return Ok(m);
    }
    let token = format!("wtm-{}", crate::store::ulid().to_ascii_lowercase());
    fsutil::atomic_write(
        &dir.join(MARKER_FILE),
        format!("{token}\n").as_bytes(),
        fsutil::RW_FILE,
    )?;
    Ok(token)
}

/// `dir` with its links resolved, refused when it is not an existing directory.
fn existing_dir(dir: &UnixPath) -> Result<PathBuf> {
    let real = std::fs::canonicalize(dir.as_path()).map_err(|_| {
        StoreError::Refused(format!("{dir} does not exist. Pick an existing folder."))
    })?;
    if !real.is_dir() {
        return Err(StoreError::Refused(format!("{dir} is not a folder.")));
    }
    Ok(real)
}

/// `p` with its links resolved where it exists (a disconnected folder keeps its recorded path).
fn real_or_same(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Refuses a library directory `lib` (or the root an added folder maps) inside the data root or
/// around it, or nested with a listed folder either way. The same folder again is `Conflict`.
fn check_place(paths: &Paths, file: &LibrariesFile, lib: &Path) -> Result<()> {
    let data = real_or_same(paths.data());
    if lib.starts_with(&data) || data.starts_with(lib) {
        return Err(StoreError::Refused(format!(
            "{} is inside jmac's data folder, or holds it. Pick a folder elsewhere.",
            lib.display()
        )));
    }
    for f in file.folders.iter().filter(|f| !f.is_default()) {
        let other = real_or_same(&folder_dir(f));
        if lib == other {
            return Err(StoreError::Conflict(format!(
                "{} is already the library folder {}.",
                lib.display(),
                f.id
            )));
        }
        if lib.starts_with(&other) || other.starts_with(lib) {
            return Err(StoreError::Refused(format!(
                "{} overlaps the library folder {} ({}). Pick a folder outside it.",
                lib.display(),
                f.id,
                other.display()
            )));
        }
    }
    Ok(())
}

/// Refuses a root a letter would map that exposes more than library folders (Scoped Steam
/// prefix, R20): the home folder or anything holding it, `/`, or (for an adopted library, whose
/// root is the library's parent) the parent of a disk, and a directory around another listed
/// folder unless it is that folder's own root (two libraries side by side on one disk). The data
/// root and nesting with a listed folder are [`check_place`]'s.
fn check_mapped_root(file: &LibrariesFile, lib: &Path, root: &Path) -> Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .map(|h| real_or_same(&h));
    if root == Path::new("/") || home.is_some_and(|h| h.starts_with(root)) {
        return Err(StoreError::Refused(format!(
            "{} holds your home folder, and Windows programs would see all of it. Pick a folder \
             that holds only games, such as a SteamLibrary folder.",
            root.display()
        )));
    }
    // A mount point (`st_dev` cannot tell: an APFS volume group shares one).
    if wtm_sys::diskspace::volume(lib).is_ok_and(|v| v.mount_point == lib) {
        return Err(StoreError::Refused(format!(
            "{} is the top of a disk, so its letter would map every disk in {}. Move its \
             steamapps folder into a folder on that disk (such as SteamLibrary), then add that.",
            lib.display(),
            root.display()
        )));
    }
    for f in file.folders.iter().filter(|f| !f.is_default()) {
        let other = real_or_same(&folder_dir(f));
        if other.starts_with(root) && real_or_same(f.root.as_path()) != root {
            return Err(StoreError::Refused(format!(
                "{} holds the library folder {} ({}), so one letter would map both. Pick a \
                 folder outside it.",
                root.display(),
                f.id,
                other.display()
            )));
        }
    }
    Ok(())
}

fn unix(p: &Path) -> Result<UnixPath> {
    UnixPath::new(p).map_err(|e| StoreError::Refused(e.to_string()))
}

fn no_letter() -> StoreError {
    StoreError::Conflict(format!(
        "jmac has drive letters for {} library folders, and every one is in use. Remove a \
         folder first.",
        LETTERS.len()
    ))
}

fn read_only_dir(dir: &Path) -> impl FnOnce(StoreError) -> StoreError + '_ {
    move |e| match e {
        StoreError::Io { source, .. }
            if matches!(
                source.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            StoreError::Refused(format!(
                "{} is read-only. Pick a folder jmac can write to.",
                dir.display()
            ))
        }
        e => e,
    }
}

/// Adds `dir` as a new folder on the next free letter (`library-folder add`): makes
/// `<dir>/SteamLibrary/steamapps` and the marker, then lists it (see the module docs).
pub fn add(paths: &Paths, dir: &UnixPath) -> Result<LibraryFolder> {
    let root = existing_dir(dir)?;
    let lib = root.join(STEAM_LIBRARY_DIR);
    let _lock = lock(paths)?;
    let mut file = load(paths)?;
    check_place(paths, &file, &lib)?;
    check_place(paths, &file, &root)?;
    check_mapped_root(&file, &lib, &root)?;
    let letter = file.free_letter().ok_or_else(no_letter)?;
    fsutil::ensure_dir(&lib.join("steamapps")).map_err(read_only_dir(&root))?;
    let marker = ensure_marker(&lib).map_err(read_only_dir(&root))?;
    let folder = LibraryFolder {
        id: file.next_id(),
        root: unix(&root)?,
        subdir: STEAM_LIBRARY_DIR.to_owned(),
        letter,
        marker,
        added_at: fsutil::rfc3339_utc(fsutil::unix_now()),
    };
    file.folders.push(folder.clone());
    write(paths, &file)?;
    Ok(folder)
}

/// Removes the folder `id` from the list and returns it (`library-folder remove`). Its files stay
/// where they are. Refused (`Conflict`) for the default folder and for a connected folder that
/// still has installed apps; an unknown id is `Unknown`. A running session that uses the folder
/// is the core's check, made before this. The refusals name no folder id (the app labels folders
/// only by their location; WP-4.5.2): the core puts the id in the error's `detail`.
pub fn remove(paths: &Paths, id: &str) -> Result<LibraryFolder> {
    let _lock = lock(paths)?;
    let mut file = load(paths)?;
    let Some(i) = file.folders.iter().position(|f| f.id == id) else {
        return Err(StoreError::Unknown(
            "There is no such library folder; Settings lists the library folders.".into(),
        ));
    };
    let folder = file.folders[i].clone();
    if folder.is_default() {
        return Err(StoreError::Conflict(
            "The default library folder stays; only added folders can be removed.".into(),
        ));
    }
    let n = apps(&folder);
    if n > 0 {
        return Err(StoreError::Conflict(format!(
            "This library folder still has {n} installed game{}. Uninstall {} first.",
            if n == 1 { "" } else { "s" },
            if n == 1 { "it" } else { "them" }
        )));
    }
    file.folders.remove(i);
    write(paths, &file)?;
    Ok(folder)
}

/// The library folder (the one holding `steamapps`) that `dir` names: `dir` itself,
/// `dir/SteamLibrary`, or a bottle's `dir/drive_c/Program Files (x86)/Steam`.
pub fn library_in(dir: &Path) -> Option<PathBuf> {
    [
        dir.to_path_buf(),
        dir.join(STEAM_LIBRARY_DIR),
        dir.join(BOTTLE_STEAM),
    ]
    .into_iter()
    .find(|d| d.join("steamapps").is_dir())
}

/// Registers an existing Steam library in place (`steam adopt`): the library folder `dir` names
/// ([`library_in`]) is listed with its parent as the letter's root and its own name as `subdir`,
/// and gets the marker. Adopting a folder that is listed already returns it. The parent is
/// refused (`Refused`) when it is inside or around the data root, holds the home folder, is the
/// parent of a disk, or holds another listed folder it is not the root of
/// ([`check_mapped_root`]): macOS Steam's own `~/Library/Application Support/Steam` would map
/// `~/Library/Application Support`, which holds wintomac's data.
pub fn register_in_place(paths: &Paths, dir: &UnixPath) -> Result<LibraryFolder> {
    let real = existing_dir(dir)?;
    let lib = library_in(&real).ok_or_else(|| {
        StoreError::Refused(format!(
            "{dir} holds no Steam library: no steamapps folder in it, in SteamLibrary/ or in \
             {BOTTLE_STEAM}/."
        ))
    })?;
    let (Some(parent), Some(name)) = (lib.parent(), lib.file_name().and_then(|n| n.to_str()))
    else {
        return Err(StoreError::Refused(format!(
            "{} cannot be a library folder.",
            lib.display()
        )));
    };
    let _lock = lock(paths)?;
    let mut file = load(paths)?;
    if let Some(f) = file
        .folders
        .iter()
        .find(|f| !f.is_default() && real_or_same(&folder_dir(f)) == lib)
    {
        return Ok(f.clone());
    }
    check_place(paths, &file, &lib)?;
    // The letter maps the parent, which may lie above the folder the user picked.
    let data = real_or_same(paths.data());
    if parent.starts_with(&data) || data.starts_with(parent) {
        return Err(StoreError::Refused(format!(
            "{} is beside jmac's data folder, and its drive letter would map {}, which holds \
             that folder. Move the library into a folder of its own (such as SteamLibrary), then \
             add that.",
            lib.display(),
            parent.display()
        )));
    }
    check_mapped_root(&file, &lib, parent)?;
    let letter = file.free_letter().ok_or_else(no_letter)?;
    let marker = ensure_marker(&lib).map_err(read_only_dir(&lib))?;
    let folder = LibraryFolder {
        id: file.next_id(),
        root: unix(parent)?,
        subdir: name.to_owned(),
        letter,
        marker,
        added_at: fsutil::rfc3339_utc(fsutil::unix_now()),
    };
    file.folders.push(folder.clone());
    write(paths, &file)?;
    Ok(folder)
}

/// Whether `path` lies inside the folder's files (`<root>/<subdir>`), comparing resolved paths
/// where they exist.
pub fn contains(folder: &LibraryFolder, path: &Path) -> bool {
    let dir = folder_dir(folder);
    path.starts_with(&dir) || real_or_same(path).starts_with(real_or_same(&dir))
}

#[cfg(test)]
mod tests;
