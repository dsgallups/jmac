//! The library folder the client looks in (ARCHITECTURE §9.6): `S:\SteamLibrary`.
//!
//! The client finds its libraries in `libraryfolders.vdf`, in `config/` and `steamapps/` (one
//! file, kept twice). Nothing else tells it about `S:`, and in the M2 sitting the user added the
//! folder by hand, so a fresh client would never see an install of ours. [`register`] adds the
//! entry before a client start, with the client stopped, as Add Drive would: an entry in both
//! files and `libraryfolder.vdf` in the folder, with one `contentid` [I: the client's Add Drive
//! was only read back, never watched; `docs/ATTENDED_QUEUE.md` row 35].
//!
//! A client that already lists the folder, as the user's does, gets no write at all: not a byte
//! changes in either file. A file that does not parse is the client's, so it is left alone and
//! the client starts anyway; the library then stays unregistered and the install shows up only
//! after the user adds the folder.

use crate::health::SteamFiles;
use crate::vdf::{Obj, Value, parse_text, write_text};
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, STEAM_EXE_DOS, STEAM_LIBRARY_DIR, STEAM_LIBRARY_DOS, STEAM_ROOT_DOS};

/// The two copies of the library list, in the client's root.
fn lists(files: &SteamFiles) -> [PathBuf; 2] {
    [
        files.dir().join("config").join("libraryfolders.vdf"),
        files.dir().join("steamapps").join("libraryfolders.vdf"),
    ]
}

fn read(path: &Path) -> Result<Option<Obj>, CoreError> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io("read", path, &e)),
    };
    // Not lossy: bytes this could not write back must not be replaced.
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|t| parse_text(t).ok())
        .map(Some)
        .ok_or_else(|| {
            CoreError::integrity(format!("{} does not parse; left alone", path.display()))
        })
}

fn io(what: &str, path: &Path, e: &std::io::Error) -> CoreError {
    CoreError::internal(format!("cannot {what} {}: {e}", path.display()))
}

/// The entries of a `libraryfolders` tree (`"0" { "path" … }`, …).
fn entries(tree: &Obj) -> Option<&Obj> {
    tree.obj("libraryfolders")
}

/// Whether the list names `path`, as DOS paths compare.
fn lists_path(tree: &Obj, path: &str) -> bool {
    entries(tree).is_some_and(|e| {
        e.entries().any(|(_, v)| {
            v.as_obj()
                .and_then(|o| o.str("path"))
                .is_some_and(|p| p.eq_ignore_ascii_case(path))
        })
    })
}

/// One library in the client's own shape; it fills in the numbers.
fn entry(path: &str, contentid: &str) -> Obj {
    Obj::new()
        .with("path", path)
        .with("label", "")
        .with("contentid", contentid)
        .with("totalsize", "0")
        .with("update_clean_bytes_tally", "0")
        .with("time_last_update_verified", "0")
        .with("apps", Obj::new())
}

/// `tree` with the library `dos` (`S:\SteamLibrary`) after its last entry. A list with no
/// entries is a client that has not written one yet, so it starts with library 0, the client's
/// root: the first entry is the client's own by convention.
fn with_library(tree: Option<Obj>, dos: &str, contentid: &str, root_contentid: &str) -> Obj {
    let mut tree = tree.unwrap_or_default();
    if entries(&tree).is_none() {
        tree.push("libraryfolders", Obj::new());
    }
    let top = tree.0.iter_mut().find_map(|(k, v)| match v {
        Value::Obj(o) if k.eq_ignore_ascii_case("libraryfolders") => Some(o),
        _ => None,
    });
    if let Some(top) = top {
        let next = top
            .entries()
            .filter_map(|(k, _)| k.parse::<u32>().ok())
            .max()
            .map_or(0, |n| n.saturating_add(1));
        if next == 0 {
            top.push("0", entry(STEAM_ROOT_DOS, root_contentid));
        }
        top.push(next.max(1).to_string(), entry(dos, contentid));
    }
    tree
}

/// Writes `text` over `path`, atomically, keeping the mode it had.
fn write(path: &Path, text: &str) -> Result<(), CoreError> {
    let dir = path
        .parent()
        .ok_or_else(|| CoreError::internal("a library list has no folder"))?;
    std::fs::create_dir_all(dir).map_err(|e| io("create", dir, &e))?;
    let mode = std::fs::metadata(path).ok().map(|m| m.permissions());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)
        .and_then(|()| mode.map_or(Ok(()), |m| std::fs::set_permissions(&tmp, m)))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            io("write", path, &e)
        })
}

/// A new library's `contentid`: the client's are 64-bit numbers with no meaning anyone reads.
fn new_contentid(library: &Path) -> String {
    use std::hash::{BuildHasher as _, Hasher as _, RandomState};
    let mut h = RandomState::new().build_hasher();
    h.write(library.as_os_str().as_encoded_bytes());
    h.finish().to_string()
}

/// The folder's `libraryfolder.vdf`: its `contentid`, made if the folder has none.
fn ensure_folder(folder: &Path) -> Result<String, CoreError> {
    let file = folder.join("libraryfolder.vdf");
    if let Some(id) = read(&file)?
        .as_ref()
        .and_then(|t| t.obj("libraryfolder"))
        .and_then(|o| o.str("contentid"))
    {
        return Ok(id.into_owned());
    }
    let id = new_contentid(folder);
    let tree = Obj::new().with(
        "libraryfolder",
        Obj::new()
            .with("contentid", id.as_str())
            .with("label", "")
            .with("launcher", STEAM_EXE_DOS),
    );
    write(&file, &write_text(&tree))?;
    Ok(id)
}

/// Lists `<letter_root>/SteamLibrary` (`S:\SteamLibrary`) in the stopped client's library lists,
/// and makes the folder with its `steamapps`. `Ok(true)` when it wrote to a list. The client must
/// be stopped: it rewrites these files when it exits.
pub fn register(files: &SteamFiles, letter_root: &Path) -> Result<bool, CoreError> {
    register_folder(
        files,
        &letter_root.join(STEAM_LIBRARY_DIR),
        STEAM_LIBRARY_DOS,
    )
}

/// [`register`] for any library folder (M4 WP-4.6 task 5: one entry per `steam/libraries.toml`
/// folder): `folder` is the Mac directory the client knows as `dos` (`<L>:\<subdir>`). It makes
/// `folder/steamapps`, so call it only for a connected folder.
pub fn register_folder(files: &SteamFiles, folder: &Path, dos: &str) -> Result<bool, CoreError> {
    let steamapps = folder.join("steamapps");
    std::fs::create_dir_all(&steamapps).map_err(|e| io("create", &steamapps, &e))?;
    let mut trees = Vec::new();
    for path in lists(files) {
        let tree = read(&path)?;
        if !tree.as_ref().is_some_and(|t| lists_path(t, dos)) {
            trees.push((path, tree));
        }
    }
    if trees.is_empty() {
        return Ok(false);
    }
    let contentid = ensure_folder(folder)?;
    let root_contentid = new_contentid(files.dir());
    for (path, tree) in trees {
        let tree = with_library(tree, dos, &contentid, &root_contentid);
        write(&path, &write_text(&tree))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::STEAM_DIR;

    /// The list as the client wrote it in the M2 sitting (`contentid`s are made up).
    const REGISTERED: &str = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Tools\\\\Launcher.exe\"\n\t\t\"label\"\t\t\"\"\n\t\t\"contentid\"\t\t\"111\"\n\t\t\"totalsize\"\t\t\"0\"\n\t\t\"update_clean_bytes_tally\"\t\t\"0\"\n\t\t\"time_last_update_verified\"\t\t\"0\"\n\t\t\"apps\"\n\t\t{\n\t\t}\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"S:\\\\SteamLibrary\"\n\t\t\"label\"\t\t\"\"\n\t\t\"contentid\"\t\t\"222\"\n\t\t\"totalsize\"\t\t\"994662584320\"\n\t\t\"update_clean_bytes_tally\"\t\t\"2147611434\"\n\t\t\"time_last_update_verified\"\t\t\"1793839294\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"588430\"\t\t\"773119879\"\n\t\t}\n\t}\n}\n";

    /// Library 0 only: a client signed in with no library added.
    const ROOT_ONLY: &str = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Tools\\\\Launcher.exe\"\n\t\t\"label\"\t\t\"\"\n\t\t\"contentid\"\t\t\"111\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"228980\"\t\t\"1\"\n\t\t}\n\t}\n}\n";

    struct World {
        _tmp: tempfile::TempDir,
        files: SteamFiles,
        library: PathBuf,
    }

    fn world() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let pfx = tmp.path().join("pfx");
        std::fs::create_dir_all(pfx.join(STEAM_DIR)).unwrap();
        World {
            files: SteamFiles::new(pfx),
            library: tmp.path().join("steam/library"),
            _tmp: tmp,
        }
    }

    fn put(w: &World, text: &str) {
        for p in lists(&w.files) {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }

    fn paths(p: &Path) -> Vec<(String, String)> {
        let t = parse_text(&std::fs::read_to_string(p).unwrap()).unwrap();
        entries(&t)
            .unwrap()
            .entries()
            .map(|(k, v)| {
                let o = v.as_obj().unwrap();
                (k.to_owned(), o.str("path").unwrap().into_owned())
            })
            .collect()
    }

    #[test]
    fn steam_library_a_client_that_lists_the_folder_is_not_written() {
        let w = world();
        put(&w, REGISTERED);
        let before: Vec<_> = lists(&w.files)
            .iter()
            .map(|p| std::fs::metadata(p).unwrap().modified().unwrap())
            .collect();
        assert!(!register(&w.files, &w.library).unwrap());
        for (p, t) in lists(&w.files).iter().zip(&before) {
            assert_eq!(std::fs::read_to_string(p).unwrap(), REGISTERED);
            assert_eq!(std::fs::metadata(p).unwrap().modified().unwrap(), *t);
        }
        assert!(
            !w.library.join("SteamLibrary/libraryfolder.vdf").exists(),
            "the folder's file is the client's once it listed it"
        );
    }

    #[test]
    fn steam_library_a_differently_cased_path_counts_as_listed() {
        let w = world();
        put(
            &w,
            &REGISTERED.replace("S:\\\\SteamLibrary", "s:\\\\steamlibrary"),
        );
        assert!(!register(&w.files, &w.library).unwrap());
    }

    #[test]
    fn steam_library_goes_after_library_zero_and_keeps_it() {
        let w = world();
        put(&w, ROOT_ONLY);
        assert!(register(&w.files, &w.library).unwrap());
        for p in lists(&w.files) {
            assert_eq!(
                paths(&p),
                vec![
                    ("0".to_owned(), STEAM_ROOT_DOS.to_owned()),
                    ("1".to_owned(), STEAM_LIBRARY_DOS.to_owned()),
                ]
            );
            let t = parse_text(&std::fs::read_to_string(&p).unwrap()).unwrap();
            assert_eq!(
                t.path_str(&["libraryfolders", "0", "apps", "228980"])
                    .as_deref(),
                Some("1"),
                "the client's entry stays as it was"
            );
        }
        assert!(!register(&w.files, &w.library).unwrap(), "only once");
    }

    /// M4 task 5: every folder of `steam/libraries.toml` gets its own entry, once, on its own
    /// letter and subdir; the default folder's entry stays first.
    #[test]
    fn steam_library_each_folder_is_listed_once_on_its_own_letter() {
        let w = world();
        put(&w, REGISTERED);
        let external = w._tmp.path().join("Games");
        let adopted = w._tmp.path().join("Old/MyLibrary");
        assert!(
            register_folder(&w.files, &external.join("SteamLibrary"), "D:\\SteamLibrary").unwrap()
        );
        assert!(register_folder(&w.files, &adopted, "E:\\MyLibrary").unwrap());
        assert!(
            !register_folder(&w.files, &adopted, "e:\\mylibrary").unwrap(),
            "only once"
        );
        assert!(
            !register(&w.files, &w.library).unwrap(),
            "the default folder was listed already"
        );
        for p in lists(&w.files) {
            assert_eq!(
                paths(&p),
                vec![
                    ("0".to_owned(), STEAM_ROOT_DOS.to_owned()),
                    ("1".to_owned(), STEAM_LIBRARY_DOS.to_owned()),
                    ("2".to_owned(), "D:\\SteamLibrary".to_owned()),
                    ("3".to_owned(), "E:\\MyLibrary".to_owned()),
                ]
            );
        }
        assert!(external.join("SteamLibrary/steamapps").is_dir());
        assert!(adopted.join("steamapps").is_dir() && adopted.join("libraryfolder.vdf").is_file());
    }

    #[test]
    fn steam_library_a_fresh_client_gets_its_root_as_library_zero() {
        let w = world();
        assert!(register(&w.files, &w.library).unwrap());
        for p in lists(&w.files) {
            assert_eq!(
                paths(&p),
                vec![
                    ("0".to_owned(), STEAM_ROOT_DOS.to_owned()),
                    ("1".to_owned(), STEAM_LIBRARY_DOS.to_owned()),
                ]
            );
        }
        assert!(wtm_model::steamapps_on(&w.library).is_dir());
    }

    #[test]
    fn steam_library_both_lists_and_the_folder_share_one_contentid() {
        let w = world();
        assert!(register(&w.files, &w.library).unwrap());
        let folder = parse_text(
            &std::fs::read_to_string(w.library.join("SteamLibrary/libraryfolder.vdf")).unwrap(),
        )
        .unwrap();
        let id = folder
            .path_str(&["libraryfolder", "contentid"])
            .unwrap()
            .into_owned();
        assert!(id.parse::<u64>().is_ok(), "{id}");
        assert_eq!(
            folder.path_str(&["libraryfolder", "launcher"]).as_deref(),
            Some(STEAM_EXE_DOS)
        );
        for p in lists(&w.files) {
            let t = parse_text(&std::fs::read_to_string(&p).unwrap()).unwrap();
            assert_eq!(
                t.path_str(&["libraryfolders", "1", "contentid"]).as_deref(),
                Some(id.as_str())
            );
        }
    }

    #[test]
    fn steam_library_keeps_the_folders_contentid() {
        let w = world();
        let folder = w.library.join("SteamLibrary");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("libraryfolder.vdf"),
            "\"libraryfolder\"\n{\n\t\"contentid\"\t\t\"987\"\n}\n",
        )
        .unwrap();
        put(&w, ROOT_ONLY);
        assert!(register(&w.files, &w.library).unwrap());
        let t = parse_text(&std::fs::read_to_string(&lists(&w.files)[0]).unwrap()).unwrap();
        assert_eq!(
            t.path_str(&["libraryfolders", "1", "contentid"]).as_deref(),
            Some("987")
        );
    }

    #[test]
    fn steam_library_a_list_that_does_not_parse_is_left_alone() {
        let w = world();
        let broken = "\"libraryfolders\" { \"0\" ";
        put(&w, broken);
        assert_eq!(
            register(&w.files, &w.library).unwrap_err().kind,
            wtm_model::ErrorKind::Integrity
        );
        for p in lists(&w.files) {
            assert_eq!(std::fs::read_to_string(p).unwrap(), broken);
        }
    }

    #[test]
    fn steam_library_one_copy_behind_is_brought_level() {
        let w = world();
        put(&w, REGISTERED);
        let [config, steamapps] = lists(&w.files);
        std::fs::write(&steamapps, ROOT_ONLY).unwrap();
        assert!(register(&w.files, &w.library).unwrap());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), REGISTERED);
        assert_eq!(paths(&steamapps).len(), 2);
    }
}
