//! Saves: what "Reset prefix (keep saves)" keeps and `MigrateSaves` moves (ARCHITECTURE §9.5,
//! §7.6).
//!
//! - **The set** is the Windows user's profile, `drive_c/users/<user>`, plus the recipe's
//!   declared save paths. `<user>` is resolved per prefix ([`userdirs::windows_user`]): a prefix
//!   whose runtime names the profile after the Mac user and one whose runtime fixes it
//!   (winecx-gptk 4.8.1's `crossover`) exchange saves between their own profiles, so a game that
//!   moves lanes keeps them. A declared path is written the way recipes write prefix paths
//!   (`FileEdit.path`): `C:/…`, `%USERPROFILE%/…`, `%APPDATA%/…`, `%LOCALAPPDATA%/…`,
//!   `%PUBLIC%/…` or `%PROGRAMDATA%/…`, with `/` or `\`; it always resolves inside the prefix
//!   ([`resolve`]), never outside it, so `..`, a host path or another drive (`D:` is the install
//!   folder, which both prefixes already share) is refused.
//! - **Copying** walks the set file by file and never follows a symlink on either side: a link in
//!   the source (a `LinkedToHome` folder, a Wine link into the runtime) is not copied, and nothing
//!   is written through a link in the target (the target's own user-folder policy decides where
//!   its links go, and a write through one would land in the Mac's home). Each file is an APFS
//!   clone where the volume allows (`wtm_sys::clonefile`), so modes and mtimes are kept.
//!   `AppData/Local/Temp` is Wine's temp folder and is skipped.
//! - [`Merge::Replace`] (a reset: the target is a fresh template clone) overwrites;
//!   [`Merge::KeepNewer`] (`MigrateSaves` into a prefix that already has a life of its own, such as
//!   the shared Steam prefix) copies a file only when the target has none or an older one.

use crate::error::PrefixError;
use crate::userdirs;
use std::path::{Component, Path, PathBuf};

/// How a copy treats a file the target already has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    /// The source's file wins (a reset into a fresh clone).
    Replace,
    /// The source's file wins only when it is newer (by mtime) or the target has none.
    KeepNewer,
}

/// What a copy did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    /// Files written into the target.
    pub files: u64,
    /// Their bytes.
    pub bytes: u64,
    /// Files left alone because the target's copy was as new or newer ([`Merge::KeepNewer`]).
    pub kept_newer: u64,
    /// Symlinks in the source that were not copied, and target links not written through.
    pub links_skipped: u64,
    /// The declared paths that existed in the source and were copied.
    pub declared_found: Vec<String>,
    /// The declared paths the source does not have (nothing to copy).
    pub declared_missing: Vec<String>,
}

/// The profile folders that never move: Wine's temp folder.
const SKIPPED: [&str; 1] = ["AppData/Local/Temp"];

/// Where a declared save path lives inside `pfx` for the Windows user `user` (see the module
/// docs).
pub fn resolve(pfx: &Path, user: &str, declared: &str) -> Result<PathBuf, PrefixError> {
    let bad = |why: &str| {
        PrefixError::InvalidInput(format!(
            "save path {declared:?} {why}; write C:/…, %USERPROFILE%/…, %APPDATA%/…, \
             %LOCALAPPDATA%/…, %PUBLIC%/… or %PROGRAMDATA%/…"
        ))
    };
    let norm = declared.trim().replace('\\', "/");
    let (base, rest) = match norm.split_once('/') {
        Some((head, rest)) => (head, rest),
        None => (norm.as_str(), ""),
    };
    let profile = userdirs::profile_dir(pfx, user);
    let drive_c = pfx.join("drive_c");
    let root = match base.to_ascii_uppercase().as_str() {
        "C:" => drive_c,
        "%USERPROFILE%" => profile,
        "%APPDATA%" => profile.join("AppData/Roaming"),
        "%LOCALAPPDATA%" => profile.join("AppData/Local"),
        "%PUBLIC%" => drive_c.join("users/Public"),
        "%PROGRAMDATA%" => drive_c.join("ProgramData"),
        "" => return Err(bad("is empty or a host path")),
        other if other.len() == 2 && other.ends_with(':') => {
            return Err(bad("is on another drive than C:"));
        }
        _ => return Err(bad("does not start with a known root")),
    };
    let mut out = root;
    for c in Path::new(rest).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(bad("leaves its root"));
            }
        }
    }
    if out == pfx.join("drive_c") {
        return Err(bad("is the whole of C:"));
    }
    Ok(out)
}

/// `MigrateSaves { from, to }` (§7.6: a game whose routing changed, a DRM-free prefix to the
/// Steam prefix): the save set of the Mac user `user` from `from` into `to` with
/// [`Merge::KeepNewer`]. `from`'s
/// server must be down, so its files are stable; `to` may be served (the Steam prefix while its
/// client runs), since only plain files are written. `from` is left as it was.
pub fn migrate(
    from: &wtm_model::InstalledPrefix,
    to: &wtm_model::InstalledPrefix,
    user: &str,
    declared: &[String],
) -> Result<Copied, PrefixError> {
    if from.meta.id == to.meta.id || from.pfx == to.pfx {
        return Err(PrefixError::InvalidInput(format!(
            "saves of {} cannot move into itself",
            from.meta.id
        )));
    }
    if crate::server::server_running(from.pfx.as_path()) {
        return Err(PrefixError::ServerRunning(from.meta.id.to_string()));
    }
    copy(
        from.pfx.as_path(),
        to.pfx.as_path(),
        user,
        declared,
        Merge::KeepNewer,
    )
}

/// Copies the save set of the Mac user `user` from the prefix tree `from` to `to` (both `pfx/`
/// directories), from `from`'s profile to `to`'s ([`userdirs::windows_user`] on each side; a side
/// with neither profile falls back to `user`'s, as before). The source must not be changing (its
/// server down); the target may be served (only plain files are written, never a hive).
pub fn copy(
    from: &Path,
    to: &Path,
    user: &str,
    declared: &[String],
    merge: Merge,
) -> Result<Copied, PrefixError> {
    let mut out = Copied::default();
    let side = |pfx: &Path| userdirs::windows_user(pfx, user).unwrap_or_else(|| user.to_owned());
    let (from_user, to_user) = (side(from), side(to));
    // Every declared path is checked before anything is copied.
    let resolved = declared
        .iter()
        .map(|d| Ok((d, resolve(from, &from_user, d)?, resolve(to, &to_user, d)?)))
        .collect::<Result<Vec<_>, PrefixError>>()?;
    let profile_from = userdirs::profile_dir(from, &from_user);
    let profile_to = userdirs::profile_dir(to, &to_user);
    if profile_from.is_dir() {
        copy_tree(&profile_from, &profile_to, &profile_from, merge, &mut out)?;
    }
    for (d, src, dst) in resolved {
        if src.starts_with(&profile_from) {
            // Already copied with the profile.
            if std::fs::symlink_metadata(&src).is_ok() {
                out.declared_found.push(d.clone());
            } else {
                out.declared_missing.push(d.clone());
            }
            continue;
        }
        match std::fs::symlink_metadata(&src) {
            Err(_) => out.declared_missing.push(d.clone()),
            Ok(m) if m.file_type().is_symlink() => {
                out.links_skipped += 1;
                out.declared_missing.push(d.clone());
            }
            Ok(m) if m.is_dir() => {
                if through_link(from, &src) || through_link(to, &dst) {
                    out.links_skipped += 1;
                } else {
                    copy_tree(&src, &dst, &src, merge, &mut out)?;
                }
                out.declared_found.push(d.clone());
            }
            Ok(_) => {
                if through_link(from, &src) || through_link(to, &dst) {
                    out.links_skipped += 1;
                } else {
                    copy_file(&src, &dst, merge, &mut out)?;
                }
                out.declared_found.push(d.clone());
            }
        }
    }
    Ok(out)
}

/// Whether writing `dst` (inside the prefix tree `pfx`) would pass through a symlink.
fn through_link(pfx: &Path, dst: &Path) -> bool {
    let Ok(rel) = dst.strip_prefix(pfx) else {
        return true;
    };
    let mut p = pfx.to_path_buf();
    for c in rel.components() {
        p.push(c);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

fn skipped(root: &Path, p: &Path) -> bool {
    p.strip_prefix(root)
        .is_ok_and(|rel| SKIPPED.iter().any(|s| rel == Path::new(s)))
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    root: &Path,
    merge: Merge,
    out: &mut Copied,
) -> Result<(), PrefixError> {
    match std::fs::symlink_metadata(dst) {
        Ok(m) if m.file_type().is_symlink() => {
            out.links_skipped += 1;
            return Ok(());
        }
        Ok(m) if !m.is_dir() => {
            // A file where the source has a folder: the source's shape wins only on a reset.
            if merge == Merge::KeepNewer {
                out.kept_newer += 1;
                return Ok(());
            }
            std::fs::remove_file(dst).map_err(|e| PrefixError::io("remove", dst, e))?;
            std::fs::create_dir_all(dst).map_err(|e| PrefixError::io("mkdir", dst, e))?;
        }
        Ok(_) => {}
        Err(_) => std::fs::create_dir_all(dst).map_err(|e| PrefixError::io("mkdir", dst, e))?,
    }
    let rd = std::fs::read_dir(src).map_err(|e| PrefixError::io("read", src, e))?;
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let s = e.path();
        if skipped(root, &s) {
            continue;
        }
        let d = dst.join(e.file_name());
        let m = std::fs::symlink_metadata(&s).map_err(|e| PrefixError::io("stat", &s, e))?;
        if m.file_type().is_symlink() {
            out.links_skipped += 1;
        } else if m.is_dir() {
            copy_tree(&s, &d, root, merge, out)?;
        } else if m.is_file() {
            copy_file(&s, &d, merge, out)?;
        }
    }
    Ok(())
}

fn mtime(m: &std::fs::Metadata) -> Option<std::time::SystemTime> {
    m.modified().ok()
}

fn copy_file(src: &Path, dst: &Path, merge: Merge, out: &mut Copied) -> Result<(), PrefixError> {
    let sm = std::fs::metadata(src).map_err(|e| PrefixError::io("stat", src, e))?;
    match std::fs::symlink_metadata(dst) {
        Ok(dm) if dm.file_type().is_symlink() => {
            out.links_skipped += 1;
            return Ok(());
        }
        Ok(dm) if dm.is_dir() => {
            // A folder where the source has a file: never replaced (it may hold other saves).
            out.kept_newer += 1;
            return Ok(());
        }
        Ok(dm) => {
            if merge == Merge::KeepNewer && mtime(&dm) >= mtime(&sm) {
                out.kept_newer += 1;
                return Ok(());
            }
            std::fs::remove_file(dst).map_err(|e| PrefixError::io("remove", dst, e))?;
        }
        Err(_) => {
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|e| PrefixError::io("mkdir", parent, e))?;
            }
        }
    }
    wtm_sys::clonefile::clone_or_copy(src, dst).map_err(|e| PrefixError::io("copy", src, e))?;
    out.files += 1;
    out.bytes += sm.len();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    /// `MigrateSaves` between two committed prefixes: the declared paths and the profile move,
    /// the source stays, and a prefix never migrates into itself.
    #[test]
    fn migrate_saves_copies_the_declared_paths() {
        use wtm_model::{InstalledPrefix, PrefixId, PrefixRole, SyncMode, UnixPath};
        let d = tempfile::tempdir().unwrap();
        let rt = wtm_testkit::fixtures::sikarugir(d.path());
        let mk = |id: PrefixId, role: PrefixRole| {
            let meta = wtm_testkit::fixtures::prefix_meta(id.clone(), role, &rt, SyncMode::Msync);
            let p = InstalledPrefix::at(
                meta,
                UnixPath::new(d.path().join("prefixes").join(id.as_str())).unwrap(),
            );
            std::fs::create_dir_all(p.pfx.as_path().join("drive_c/users/u")).unwrap();
            p
        };
        let from = mk(
            PrefixId::game("fallout-shelter", "67e29fb3").unwrap(),
            PrefixRole::Game {
                game: wtm_model::GameId::steam(588430),
            },
        );
        let to = mk(
            PrefixId::steam_local("67e29fb3").unwrap(),
            PrefixRole::SteamClient { account: None },
        );
        let save = "AppData/LocalLow/Bethesda/Fallout Shelter/Vault1.sav";
        write(
            &userdirs::profile_dir(from.pfx.as_path(), "u").join(save),
            "vault",
        );
        write(
            &from.pfx.as_path().join("drive_c/Games/FS/settings.ini"),
            "ini",
        );
        let declared = vec!["C:/Games/FS/settings.ini".to_owned()];
        let c = migrate(&from, &to, "u", &declared).unwrap();
        assert_eq!(c.files, 2);
        assert_eq!(c.declared_found, declared);
        assert_eq!(
            read(&userdirs::profile_dir(to.pfx.as_path(), "u").join(save)),
            "vault"
        );
        assert_eq!(
            read(&to.pfx.as_path().join("drive_c/Games/FS/settings.ini")),
            "ini"
        );
        assert!(
            userdirs::profile_dir(from.pfx.as_path(), "u")
                .join(save)
                .is_file()
        );
        // Again: nothing newer, nothing copied.
        assert_eq!(migrate(&from, &to, "u", &declared).unwrap().files, 0);
        assert!(matches!(
            migrate(&from, &from, "u", &declared),
            Err(PrefixError::InvalidInput(_))
        ));
    }

    #[test]
    fn declared_paths_resolve_inside_the_prefix_only() {
        let pfx = Path::new("/d/pfx");
        let r = |s: &str| resolve(pfx, "u", s);
        assert_eq!(
            r("C:/Program Files/Game/Saves").unwrap(),
            Path::new("/d/pfx/drive_c/Program Files/Game/Saves")
        );
        assert_eq!(
            r("c:\\Games\\X\\save.dat").unwrap(),
            Path::new("/d/pfx/drive_c/Games/X/save.dat")
        );
        assert_eq!(
            r("%USERPROFILE%/Saved Games/X").unwrap(),
            Path::new("/d/pfx/drive_c/users/u/Saved Games/X")
        );
        assert_eq!(
            r("%appdata%\\X").unwrap(),
            Path::new("/d/pfx/drive_c/users/u/AppData/Roaming/X")
        );
        assert_eq!(
            r("%LOCALAPPDATA%/X/./y").unwrap(),
            Path::new("/d/pfx/drive_c/users/u/AppData/Local/X/y")
        );
        assert_eq!(
            r("%PUBLIC%/Documents/X").unwrap(),
            Path::new("/d/pfx/drive_c/users/Public/Documents/X")
        );
        assert_eq!(
            r("%PROGRAMDATA%/X").unwrap(),
            Path::new("/d/pfx/drive_c/ProgramData/X")
        );
        for bad in [
            "",
            "/Users/u/Documents",
            "D:/Game/save",
            "Z:/etc",
            "C:/../../etc",
            "%APPDATA%/../../../x",
            "%HOME%/x",
            "save.dat",
            "C:",
            "C:/",
        ] {
            assert!(
                matches!(r(bad), Err(PrefixError::InvalidInput(_))),
                "{bad:?}: {:?}",
                r(bad)
            );
        }
    }

    /// A declared folder under a link, in the target or the source, is not followed: a write
    /// through it would land outside the prefix (a user folder linked into the Mac's home).
    #[test]
    fn declared_paths_under_a_link_are_not_followed() {
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("from/pfx");
        let to = d.path().join("to/pfx");
        let outside = d.path().join("home/Games");
        std::fs::create_dir_all(&outside).unwrap();
        write(&from.join("drive_c/Games/X/Saves/a.sav"), "a");
        write(&from.join("drive_c/Games/X/settings.ini"), "ini");
        std::fs::create_dir_all(to.join("drive_c")).unwrap();
        std::os::unix::fs::symlink(&outside, to.join("drive_c/Games")).unwrap();
        let declared = vec![
            "C:/Games/X/Saves".to_owned(),
            "C:/Games/X/settings.ini".to_owned(),
        ];
        let c = copy(&from, &to, "u", &declared, Merge::KeepNewer).unwrap();
        assert_eq!((c.files, c.links_skipped), (0, 2));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

        // The same under a link on the source's side: nothing is read through it.
        std::fs::remove_file(to.join("drive_c/Games")).unwrap();
        let (src, other) = (from.join("drive_c/Games"), d.path().join("elsewhere"));
        std::fs::rename(&src, &other).unwrap();
        std::os::unix::fs::symlink(&other, &src).unwrap();
        let c = copy(&from, &to, "u", &declared, Merge::KeepNewer).unwrap();
        assert_eq!((c.files, c.links_skipped), (0, 2));
    }

    /// `MigrateSaves` copies the profile and the declared paths, keeps the target's newer files,
    /// never copies a source link and never writes through a target link; a reset overwrites.
    #[test]
    fn copies_the_profile_and_the_declared_paths() {
        let d = tempfile::tempdir().unwrap();
        let from = d.path().join("from/pfx");
        let to = d.path().join("to/pfx");
        let pf = userdirs::profile_dir(&from, "u");
        let pt = userdirs::profile_dir(&to, "u");
        write(&pf.join("Documents/My Games/X/slot1.sav"), "from-1");
        write(&pf.join("AppData/Roaming/X/settings.ini"), "from-ini");
        write(&pf.join("AppData/Local/Temp/junk.tmp"), "junk");
        write(&from.join("drive_c/Games/X/Saves/a.sav"), "from-a");
        write(&from.join("drive_c/ProgramData/X/profile.dat"), "from-p");
        write(&from.join("drive_c/Games/X/game.exe"), "not a save");
        std::os::unix::fs::symlink(d.path(), pf.join("Desktop")).unwrap();
        // The target is older for one file, newer for another, and links its Music folder out.
        write(&pt.join("AppData/Roaming/X/settings.ini"), "to-ini-newer");
        write(&to.join("drive_c/Games/X/Saves/a.sav"), "to-a-older");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        std::fs::File::options()
            .write(true)
            .open(to.join("drive_c/Games/X/Saves/a.sav"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(3_600);
        std::fs::File::options()
            .write(true)
            .open(pt.join("AppData/Roaming/X/settings.ini"))
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let outside = d.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        write(&pf.join("Music/track.sav"), "from-music");
        std::os::unix::fs::symlink(&outside, pt.join("Music")).unwrap();
        let declared = vec![
            "C:/Games/X/Saves".to_owned(),
            "%PROGRAMDATA%\\X\\profile.dat".to_owned(),
            "%USERPROFILE%/Documents/My Games/X".to_owned(),
            "C:/Games/Y/Saves".to_owned(),
        ];
        let c = copy(&from, &to, "u", &declared, Merge::KeepNewer).unwrap();
        assert_eq!(read(&pt.join("Documents/My Games/X/slot1.sav")), "from-1");
        assert_eq!(
            read(&pt.join("AppData/Roaming/X/settings.ini")),
            "to-ini-newer",
            "the target's newer file stays"
        );
        assert_eq!(read(&to.join("drive_c/Games/X/Saves/a.sav")), "from-a");
        assert_eq!(
            read(&to.join("drive_c/ProgramData/X/profile.dat")),
            "from-p"
        );
        assert!(
            !to.join("drive_c/Games/X/game.exe").exists(),
            "only declared"
        );
        assert!(!pt.join("AppData/Local/Temp/junk.tmp").exists());
        assert!(!pt.join("Desktop").exists(), "a source link is not copied");
        assert!(
            !outside.join("track.sav").exists(),
            "nothing is written through a target link"
        );
        assert_eq!(c.kept_newer, 1);
        assert_eq!(c.links_skipped, 2);
        assert_eq!(c.files, 3);
        assert_eq!(
            c.declared_found,
            [
                "C:/Games/X/Saves",
                "%PROGRAMDATA%\\X\\profile.dat",
                "%USERPROFILE%/Documents/My Games/X"
            ]
        );
        assert_eq!(c.declared_missing, ["C:/Games/Y/Saves"]);
        // A reset overwrites even a newer file.
        let r = copy(&from, &to, "u", &declared, Merge::Replace).unwrap();
        assert_eq!(read(&pt.join("AppData/Roaming/X/settings.ini")), "from-ini");
        assert_eq!(r.kept_newer, 0);
        // A bad declared path fails before anything is copied.
        let fresh = d.path().join("fresh/pfx");
        assert!(copy(&from, &fresh, "u", &["D:/x".to_owned()], Merge::Replace).is_err());
        assert!(!fresh.exists());
    }

    /// A game that moves between a lane whose Wine names the profile after the Mac user
    /// (Sikarugir) and one that names it `crossover` (dappermint) takes its saves from the one
    /// profile into the other, both ways, and no profile is made for the wrong user.
    #[test]
    fn saves_cross_between_the_mac_users_profile_and_a_fixed_one() {
        let d = tempfile::tempdir().unwrap();
        let sik = d.path().join("sik/pfx");
        let cx = d.path().join("cx/pfx");
        std::fs::create_dir_all(userdirs::profile_dir(&cx, "crossover")).unwrap();
        let save = "Documents/My Games/X/slot1.sav";
        write(&userdirs::profile_dir(&sik, "mac").join(save), "sik");
        write(
            &userdirs::profile_dir(&sik, "mac").join("AppData/Roaming/X/cfg.ini"),
            "cfg",
        );
        let declared = vec!["%APPDATA%/X/cfg.ini".to_owned()];
        let c = copy(&sik, &cx, "mac", &declared, Merge::Replace).unwrap();
        assert_eq!(c.files, 2);
        assert_eq!(c.declared_found, declared);
        let into = userdirs::profile_dir(&cx, "crossover");
        assert_eq!(read(&into.join(save)), "sik");
        assert_eq!(read(&into.join("AppData/Roaming/X/cfg.ini")), "cfg");
        assert!(!userdirs::profile_dir(&cx, "mac").exists());

        // And back, with a newer save made on the dappermint lane.
        write(&into.join(save), "cx-newer");
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(3_600);
        std::fs::File::options()
            .write(true)
            .open(into.join(save))
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let c = copy(&cx, &sik, "mac", &declared, Merge::KeepNewer).unwrap();
        assert_eq!(c.files, 1);
        assert_eq!(
            read(&userdirs::profile_dir(&sik, "mac").join(save)),
            "cx-newer"
        );
        assert!(!userdirs::profile_dir(&sik, "crossover").exists());
    }
}
