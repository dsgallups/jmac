use super::*;
use std::fs;

/// A data root and an "external" place beside it (both in one temp dir).
struct World {
    _t: tempfile::TempDir,
    paths: Paths,
    ext: PathBuf,
}

fn world() -> World {
    let t = tempfile::tempdir().unwrap();
    let real = fs::canonicalize(t.path()).unwrap();
    let data = real.join("data");
    let ext = real.join("Volumes");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&ext).unwrap();
    World {
        paths: Paths::custom(&data),
        ext,
        _t: t,
    }
}

fn dir(w: &World, name: &str) -> UnixPath {
    let p = w.ext.join(name);
    fs::create_dir_all(&p).unwrap();
    UnixPath::new(p).unwrap()
}

fn letters(paths: &Paths) -> Vec<(String, char)> {
    load(paths)
        .unwrap()
        .folders
        .into_iter()
        .map(|f| (f.id, f.letter.as_char()))
        .collect()
}

fn acf(folder: &LibraryFolder, appid: u32) {
    let steamapps = steamapps_of(folder).unwrap();
    fs::create_dir_all(steamapps.as_path()).unwrap();
    fs::write(
        steamapps.as_path().join(format!("appmanifest_{appid}.acf")),
        b"\"AppState\" {}",
    )
    .unwrap();
}

#[test]
fn library_folder_load_without_a_file_is_the_default_folder() {
    let w = world();
    let file = load(&w.paths).unwrap();
    assert_eq!(file.schema, LibrariesFile::SCHEMA);
    assert_eq!(file.folders.len(), 1);
    let d = file.default_folder().unwrap();
    assert_eq!(file.folder(LibraryFolder::DEFAULT_ID), Some(d));
    assert_eq!(d.letter, DriveLetter::S);
    assert_eq!(steamapps_of(d).unwrap().as_path(), w.paths.steam_library());
    assert!(connected(d));
    assert!(
        !w.paths.steam_libraries_toml().exists(),
        "reading writes nothing"
    );
    let text = toml::to_string(&file).unwrap();
    assert!(text.contains("[[folder]]"), "{text}");
    assert_eq!(toml::from_str::<LibrariesFile>(&text).unwrap(), file);
}

#[test]
fn library_folder_add_assigns_stable_letters_and_marks_the_folder() {
    let w = world();
    let a = add(&w.paths, &dir(&w, "A")).unwrap();
    let b = add(&w.paths, &dir(&w, "B")).unwrap();
    let c = add(&w.paths, &dir(&w, "C")).unwrap();
    assert_eq!(
        letters(&w.paths),
        [
            ("default".into(), 's'),
            ("lf-2".into(), 't'),
            ("lf-3".into(), 'u'),
            ("lf-4".into(), 'v')
        ]
    );
    // The folder is made, marked, and connected; the client will register <L>:\SteamLibrary.
    assert_eq!(a.subdir, STEAM_LIBRARY_DIR);
    assert_eq!(a.root.as_path(), w.ext.join("A"));
    assert!(w.ext.join("A/SteamLibrary/steamapps").is_dir());
    assert_eq!(
        marker_at(&w.ext.join("A/SteamLibrary")).unwrap().as_deref(),
        Some(a.marker.as_str())
    );
    assert!(a.marker.starts_with("wtm-") && a.marker != b.marker);
    assert!(connected(&a) && connected(&b) && connected(&c));
    assert!(
        a.added_at.ends_with('Z') && a.added_at.len() == 20,
        "{}",
        a.added_at
    );
    // Removing the middle folder shifts nothing; the freed letter is the next one handed out.
    remove(&w.paths, &b.id).unwrap();
    assert_eq!(
        letters(&w.paths),
        [
            ("default".into(), 's'),
            ("lf-2".into(), 't'),
            ("lf-4".into(), 'v')
        ]
    );
    let d = add(&w.paths, &dir(&w, "D")).unwrap();
    assert_eq!((d.id.as_str(), d.letter.as_char()), ("lf-5", 'u'));
    // Re-adding a folder keeps the token it carries.
    remove(&w.paths, &a.id).unwrap();
    let again = add(&w.paths, &a.root).unwrap();
    assert_eq!(again.marker, a.marker);
    assert_eq!(again.letter.as_char(), 't');
}

#[test]
fn library_folder_letters_never_leave_the_library_set() {
    let w = world();
    let mut got = vec!['s'];
    for i in 0..18 {
        got.push(
            add(&w.paths, &dir(&w, &format!("L{i}")))
                .unwrap()
                .letter
                .as_char(),
        );
    }
    assert_eq!(got, LETTERS, "s–x, then e–r without i; never y:");
    let e = add(&w.paths, &dir(&w, "one-too-many")).unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e:?}");
}

#[test]
fn library_folder_add_refuses_bad_places() {
    let w = world();
    let missing = UnixPath::new(w.ext.join("missing")).unwrap();
    assert!(matches!(
        add(&w.paths, &missing),
        Err(StoreError::Refused(_))
    ));
    let file = w.ext.join("file");
    fs::write(&file, b"x").unwrap();
    assert!(matches!(
        add(&w.paths, &UnixPath::new(&file).unwrap()),
        Err(StoreError::Refused(_))
    ));
    // Inside the data root, or around it.
    let inside = w.paths.data().join("steam/library");
    fs::create_dir_all(&inside).unwrap();
    assert!(matches!(
        add(&w.paths, &UnixPath::new(&inside).unwrap()),
        Err(StoreError::Refused(_))
    ));
    let around = UnixPath::new(w.paths.data().parent().unwrap()).unwrap();
    assert!(matches!(
        add(&w.paths, &around),
        Err(StoreError::Refused(_))
    ));
    // The same folder twice, a folder inside another, a folder around another.
    let g = add(&w.paths, &dir(&w, "Games")).unwrap();
    assert!(matches!(
        add(&w.paths, &g.root),
        Err(StoreError::Conflict(_))
    ));
    let nested = dir(&w, "Games/SteamLibrary/more");
    assert!(matches!(
        add(&w.paths, &nested),
        Err(StoreError::Refused(_))
    ));
    assert!(matches!(
        add(&w.paths, &UnixPath::new(&w.ext).unwrap()),
        Err(StoreError::Refused(_))
    ));
    // A link to a listed folder is the same folder.
    let link = w.ext.join("link");
    std::os::unix::fs::symlink(w.ext.join("Games"), &link).unwrap();
    assert!(matches!(
        add(&w.paths, &UnixPath::new(&link).unwrap()),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        load(&w.paths).unwrap().folders.len(),
        2,
        "nothing else was listed"
    );
}

#[test]
fn library_folder_remove_refuses_the_default_installed_apps_and_unknown_ids() {
    let w = world();
    let e = remove(&w.paths, LibraryFolder::DEFAULT_ID).unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)), "{e:?}");
    assert!(matches!(
        remove(&w.paths, "lf-9"),
        Err(StoreError::Unknown(_))
    ));
    let f = add(&w.paths, &dir(&w, "G")).unwrap();
    acf(&f, 356_670);
    assert_eq!(apps(&f), 1);
    let e = remove(&w.paths, &f.id).unwrap_err();
    assert!(
        matches!(&e, StoreError::Conflict(m) if m.contains("1 installed game")),
        "{e:?}"
    );
    // No folder id in the words (the core puts it in `detail`).
    assert!(!e.to_string().contains(&f.id), "{e}");
    fs::remove_file(
        steamapps_of(&f)
            .unwrap()
            .as_path()
            .join("appmanifest_356670.acf"),
    )
    .unwrap();
    let gone = remove(&w.paths, &f.id).unwrap();
    assert_eq!(gone, f);
    assert!(
        w.ext.join("G/SteamLibrary/steamapps").is_dir(),
        "its files stay"
    );
    assert_eq!(load(&w.paths).unwrap().folders.len(), 1);
}

#[test]
fn library_folder_connected_needs_the_marker_not_only_the_path() {
    let w = world();
    let f = add(&w.paths, &dir(&w, "Ext")).unwrap();
    assert!(connected(&f));
    // The volume goes: the path is gone.
    let moved = w.ext.join("Ext-away");
    fs::rename(w.ext.join("Ext"), &moved).unwrap();
    assert!(!connected(&f));
    assert_eq!(apps(&f), 0);
    // Another disk under the same name, with a library of its own: not this folder.
    fs::create_dir_all(w.ext.join("Ext/SteamLibrary/steamapps")).unwrap();
    assert!(!connected(&f));
    fs::write(
        w.ext.join("Ext/SteamLibrary").join(MARKER_FILE),
        "wtm-someone-else\n",
    )
    .unwrap();
    assert!(!connected(&f));
    // The disk comes back.
    fs::remove_dir_all(w.ext.join("Ext")).unwrap();
    fs::rename(&moved, w.ext.join("Ext")).unwrap();
    assert!(connected(&f));
    // A disconnected folder with no apps known can be removed (its letter goes with it).
    fs::rename(w.ext.join("Ext"), &moved).unwrap();
    remove(&w.paths, &f.id).unwrap();
}

#[test]
fn library_folder_register_in_place_finds_each_layout() {
    let w = world();
    // `<dir>` holding steamapps.
    let plain = dir(&w, "Plain/Library");
    fs::create_dir_all(plain.as_path().join("steamapps")).unwrap();
    let a = register_in_place(&w.paths, &plain).unwrap();
    assert_eq!(a.root.as_path(), w.ext.join("Plain"));
    assert_eq!(a.subdir, "Library");
    assert_eq!(
        steamapps_of(&a).unwrap().as_path(),
        w.ext.join("Plain/Library/steamapps")
    );
    assert!(connected(&a));
    assert_eq!(
        a.install_dos("X"),
        format!(
            "{}:\\Library\\steamapps\\common\\X",
            a.letter.as_char().to_ascii_uppercase()
        )
    );
    // `<dir>/SteamLibrary`.
    let disk = dir(&w, "Disk");
    fs::create_dir_all(disk.as_path().join("SteamLibrary/steamapps")).unwrap();
    let b = register_in_place(&w.paths, &disk).unwrap();
    assert_eq!(
        (b.root.as_path(), b.subdir.as_str()),
        (disk.as_path(), "SteamLibrary")
    );
    // A CrossOver/Whisky bottle.
    let bottle = dir(&w, "Bottles/Steam");
    let steam = bottle.as_path().join("drive_c/Program Files (x86)/Steam");
    fs::create_dir_all(steam.join("steamapps")).unwrap();
    let c = register_in_place(&w.paths, &bottle).unwrap();
    assert_eq!(c.root.as_path(), steam.parent().unwrap());
    assert_eq!(c.subdir, "Steam");
    assert!(steam.join(MARKER_FILE).is_file());
    // Adopting again returns the same folder; adopting nothing is refused.
    assert_eq!(register_in_place(&w.paths, &disk).unwrap(), b);
    let empty = dir(&w, "Empty");
    assert!(matches!(
        register_in_place(&w.paths, &empty),
        Err(StoreError::Refused(_))
    ));
    assert_eq!(letters(&w.paths).len(), 4);
    assert!(contains(
        &b,
        &disk.as_path().join("SteamLibrary/steamapps/common/G/g.exe")
    ));
    assert!(!contains(&b, &w.ext.join("Plain")));
}

/// An adopted library's letter maps the library's parent, which can lie above the folder the user
/// picked: it must not expose wintomac's data root, the home folder, every disk, or another
/// listed folder from above its root.
#[test]
fn library_folder_register_in_place_refuses_a_root_that_maps_too_much() {
    let t = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(t.path()).unwrap().join("home");
    let support = home.join("Library/Application Support");
    let paths = Paths::custom(support.join("jmac"));
    fs::create_dir_all(paths.data()).unwrap();
    let adopt = |d: &Path| {
        fs::create_dir_all(d.join("steamapps")).unwrap();
        register_in_place(&paths, &UnixPath::new(d).unwrap())
    };
    // macOS Steam's own library would map `~/Library/Application Support`, which holds the data.
    let e = adopt(&support.join("Steam")).unwrap_err();
    assert!(matches!(e, StoreError::Refused(_)), "{e:?}");
    // `~/SteamLibrary/steamapps` would map `~`, which holds the data root too, whether the user
    // picks the library or `~` (`steam adopt ~` finds `~/SteamLibrary`).
    let e = adopt(&home.join("SteamLibrary")).unwrap_err();
    assert!(matches!(e, StoreError::Refused(_)), "{e:?}");
    let e = register_in_place(&paths, &UnixPath::new(&home).unwrap()).unwrap_err();
    assert!(matches!(e, StoreError::Refused(_)), "{e:?}");
    // A library one folder down maps that folder, as `library-folder add` would: fine.
    let games = home.join("Games");
    fs::create_dir_all(games.join("SteamLibrary/steamapps")).unwrap();
    let g = register_in_place(&paths, &UnixPath::new(&games).unwrap()).unwrap();
    assert_eq!(g.root.as_path(), games);
    // A library beside another listed folder's root, mapping their common parent: refused. Side by
    // side under that folder's own root: fine.
    let disk = home.join("Disk");
    fs::create_dir_all(&disk).unwrap();
    let d = add(&paths, &UnixPath::new(&disk).unwrap()).unwrap();
    let e = adopt(&home.join("Other")).unwrap_err();
    assert!(matches!(e, StoreError::Refused(_)), "{e:?}");
    let side = adopt(&disk.join("More")).unwrap();
    assert_eq!(side.root, d.root);
    assert_eq!(side.subdir, "More");
    assert_eq!(
        load(&paths).unwrap().folders.len(),
        4,
        "nothing else was listed"
    );
}

/// The roots a letter must never map: `/` or anything that holds the home folder, and the parent
/// of a disk (a library at the top of a volume).
#[test]
fn library_folder_never_maps_home_or_the_parent_of_a_disk() {
    let file = LibrariesFile {
        schema: LibrariesFile::SCHEMA,
        folders: Vec::new(),
    };
    let refused = |lib: &str, root: &str| {
        matches!(
            check_mapped_root(&file, Path::new(lib), Path::new(root)),
            Err(StoreError::Refused(_))
        )
    };
    assert!(refused("/Users", "/"));
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Some(parent) = fs::canonicalize(&home)
            .ok()
            .and_then(|h| h.parent().map(Path::to_path_buf))
    {
        assert!(refused(
            &fs::canonicalize(&home).unwrap().display().to_string(),
            &parent.display().to_string()
        ));
    }
    // `/System/Volumes/Data` is a mount point on the sealed system volume's `/System/Volumes`.
    assert!(refused("/System/Volumes/Data", "/System/Volumes"));
    let t = tempfile::tempdir().unwrap();
    let real = fs::canonicalize(t.path()).unwrap();
    fs::create_dir_all(real.join("Lib")).unwrap();
    assert!(check_mapped_root(&file, &real.join("Lib"), &real).is_ok());
}

#[test]
fn library_folder_file_refuses_newer_schemas_and_bad_entries() {
    let w = world();
    let f = add(&w.paths, &dir(&w, "A")).unwrap();
    let path = w.paths.steam_libraries_toml();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("schema = 1"), "{text}");
    // A schema-2 file (the build after next's) is refused, as a receipt is; 0 (N−1) reads.
    fs::write(&path, text.replacen("schema = 1", "schema = 2", 1)).unwrap();
    assert!(matches!(
        load(&w.paths),
        Err(StoreError::SchemaTooNew { found: 2, .. })
    ));
    fs::write(&path, text.replacen("schema = 1", "schema = 0", 1)).unwrap();
    assert_eq!(load(&w.paths).unwrap().folders.len(), 2);
    // A hand-edited letter outside the set, a duplicate letter, a subdir that climbs out.
    for bad in [
        text.replace("letter = \"t\"", "letter = \"y\""),
        text.replace("letter = \"t\"", "letter = \"s\""),
        text.replace(
            "subdir = \"SteamLibrary\"\nletter = \"t\"",
            "subdir = \"..\"\nletter = \"t\"",
        ),
    ] {
        assert_ne!(bad, text, "the edit applies");
        fs::write(&path, &bad).unwrap();
        assert!(
            matches!(load(&w.paths), Err(StoreError::Corrupt { .. })),
            "{bad}"
        );
    }
    // The default folder comes from the data root whatever the file says.
    fs::write(&path, &text).unwrap();
    let mut file = load(&w.paths).unwrap();
    file.folders[0].root = UnixPath::new("/elsewhere").unwrap();
    save(&w.paths, &file).unwrap();
    let back = load(&w.paths).unwrap();
    assert_eq!(
        back.folders[0],
        LibraryFolder::default_of(w.paths.data()).unwrap()
    );
    assert_eq!(back.folders[1], f);
}

#[test]
fn library_folder_writers_take_turns() {
    let w = world();
    let dirs: Vec<UnixPath> = (0..6).map(|i| dir(&w, &format!("P{i}"))).collect();
    std::thread::scope(|s| {
        for d in &dirs {
            let paths = w.paths.clone();
            s.spawn(move || add(&paths, d).unwrap());
        }
    });
    let file = load(&w.paths).unwrap();
    assert_eq!(file.folders.len(), 7, "no add was lost");
    let mut ls: Vec<char> = file.folders.iter().map(|f| f.letter.as_char()).collect();
    ls.sort_unstable();
    ls.dedup();
    assert_eq!(ls.len(), 7, "each its own letter");
}
