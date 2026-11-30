//! User shell folders (ARCHITECTURE §9.4). Wine's `wineboot -i` links
//! `drive_c/users/<user>/{Desktop,Documents,Downloads,Music,Pictures,Videos}` to the Mac's home
//! folders; `UserDirPolicy::RealDirs` (the default) makes them real directories inside the prefix
//! (no TCC prompts, no writes into `~/Documents`, prefixes survive a username change), and
//! `LinkedToHome { which }` links the listed ones back ("Keep saves in my Mac's Documents").
//!
//! **Whose profile.** `<user>` is the *Windows* user, which is not always the Mac user: upstream
//! Wine and Sikarugir 11.0_1 name it after the Unix user, but a CrossOver-derived build that keeps
//! CrossOver's portable bottles names it `crossover` for everyone (winecx-gptk 4.8.1: its
//! `ntdll.so` sets `WINEUSERNAME` and its `advapi32.dll` answers `GetUserName` with it), so its
//! `wineboot -i` makes `drive_c/users/crossover` [M WP-4.7 Q4, 2026-11-09]. [`windows_user`] finds
//! the profile a prefix has for a Mac user, and everything here and in [`crate::saves`] takes the
//! Mac user and resolves it per prefix, so a dappermint prefix and a Sikarugir one each use their
//! own profile.

use crate::error::PrefixError;
use std::path::{Path, PathBuf};
use wtm_model::{UserDir, UserDirPolicy};

/// Every folder the policy governs.
pub const ALL: [UserDir; 6] = [
    UserDir::Desktop,
    UserDir::Documents,
    UserDir::Downloads,
    UserDir::Music,
    UserDir::Pictures,
    UserDir::Videos,
];

/// The folder's name under `drive_c/users/<user>/`.
pub fn windows_name(d: UserDir) -> &'static str {
    match d {
        UserDir::Desktop => "Desktop",
        UserDir::Documents => "Documents",
        UserDir::Downloads => "Downloads",
        UserDir::Music => "Music",
        UserDir::Pictures => "Pictures",
        UserDir::Videos => "Videos",
    }
}

/// The Mac folder Wine links it to (`Videos` → `~/Movies`).
pub fn mac_name(d: UserDir) -> &'static str {
    match d {
        UserDir::Videos => "Movies",
        other => windows_name(other),
    }
}

/// `<pfx>/drive_c/users/<user>` (`user` is the Windows user, see [`windows_user`]).
pub fn profile_dir(pfx: &Path, user: &str) -> PathBuf {
    pfx.join("drive_c/users").join(user)
}

/// Windows user names a runtime gives every Mac user's profile (see the module docs). Add a name
/// here only with the runtime that uses it on record; `apply` names what it found otherwise.
pub const FIXED_USERS: [&str; 1] = ["crossover"];

/// The Windows user whose profile Wine uses in `pfx` when the Mac user `mac_user` runs it: the
/// Mac user's own profile when the prefix has one, else the one of [`FIXED_USERS`] it has. `None`
/// when it has neither: a prefix whose runtime names the profile after the Unix user, made by
/// another macOS user (its template must be rebuilt, §9.2), or no profile at all.
pub fn windows_user(pfx: &Path, mac_user: &str) -> Option<String> {
    std::iter::once(mac_user)
        .chain(FIXED_USERS)
        .find(|u| profile_dir(pfx, u).is_dir())
        .map(str::to_owned)
}

/// The profiles `drive_c/users` holds besides `Public` (for messages).
fn profiles(pfx: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(pfx.join("drive_c/users"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n != "Public")
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// What one folder is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirState {
    Real,
    Link(PathBuf),
    Missing,
}

/// The state of `d` in the prefix.
pub fn state(pfx: &Path, user: &str, d: UserDir) -> DirState {
    let p = profile_dir(pfx, user).join(windows_name(d));
    match std::fs::symlink_metadata(&p) {
        Ok(m) if m.file_type().is_symlink() => {
            DirState::Link(std::fs::read_link(&p).unwrap_or_default())
        }
        Ok(m) if m.is_dir() => DirState::Real,
        _ => DirState::Missing,
    }
}

/// Applies `policy` to the profile the Mac user `mac_user` (whose home is `home`) has in `pfx`
/// ([`windows_user`]). A real folder that holds files is never replaced by a link (that would hide
/// saves); it is an error to resolve by hand.
pub fn apply(
    pfx: &Path,
    mac_user: &str,
    home: &Path,
    policy: &UserDirPolicy,
) -> Result<(), PrefixError> {
    let Some(user) = windows_user(pfx, mac_user) else {
        return Err(PrefixError::NotFound(format!(
            "{} has no profile for user {mac_user:?} nor one of {FIXED_USERS:?} (it has {:?}); the \
             template was built for another macOS user and must be rebuilt (§9.2), or its runtime \
             names the Windows user in a way jmac does not know yet",
            pfx.display(),
            profiles(pfx)
        )));
    };
    let user = user.as_str();
    let profile = profile_dir(pfx, user);
    let linked: &[UserDir] = match policy {
        UserDirPolicy::RealDirs => &[],
        UserDirPolicy::LinkedToHome { which } => which,
    };
    for d in ALL {
        let p = profile.join(windows_name(d));
        let want_link = linked.contains(&d).then(|| home.join(mac_name(d)));
        match (state(pfx, user, d), want_link) {
            (DirState::Real, None) => {}
            (DirState::Link(_), None) => {
                std::fs::remove_file(&p).map_err(|e| PrefixError::io("unlink", &p, e))?;
                std::fs::create_dir(&p).map_err(|e| PrefixError::io("mkdir", &p, e))?;
            }
            (DirState::Missing, None) => {
                std::fs::create_dir(&p).map_err(|e| PrefixError::io("mkdir", &p, e))?;
            }
            (DirState::Link(cur), Some(target)) if cur == target => {}
            (DirState::Link(_), Some(target)) => {
                std::fs::remove_file(&p).map_err(|e| PrefixError::io("unlink", &p, e))?;
                std::os::unix::fs::symlink(&target, &p)
                    .map_err(|e| PrefixError::io("symlink", &p, e))?;
            }
            (DirState::Real, Some(target)) => {
                let empty = std::fs::read_dir(&p)
                    .map_err(|e| PrefixError::io("read", &p, e))?
                    .next()
                    .is_none();
                if !empty {
                    return Err(PrefixError::Conflict(format!(
                        "{} holds files; move them to {} before linking it",
                        p.display(),
                        target.display()
                    )));
                }
                std::fs::remove_dir(&p).map_err(|e| PrefixError::io("rmdir", &p, e))?;
                std::os::unix::fs::symlink(&target, &p)
                    .map_err(|e| PrefixError::io("symlink", &p, e))?;
            }
            (DirState::Missing, Some(target)) => {
                std::os::unix::fs::symlink(&target, &p)
                    .map_err(|e| PrefixError::io("symlink", &p, e))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout `wineboot -i` leaves on macOS: the six folders link into the Mac home.
    fn wine_layout(pfx: &Path, home: &Path) {
        let profile = profile_dir(pfx, "u");
        std::fs::create_dir_all(profile.join("AppData")).unwrap();
        for d in ALL {
            std::os::unix::fs::symlink(home.join(mac_name(d)), profile.join(windows_name(d)))
                .unwrap();
        }
    }

    #[test]
    fn real_dirs_replace_wines_home_links() {
        let d = tempfile::tempdir().unwrap();
        let (pfx, home) = (d.path().join("pfx"), d.path().join("home"));
        wine_layout(&pfx, &home);
        assert_eq!(
            state(&pfx, "u", UserDir::Videos),
            DirState::Link(home.join("Movies"))
        );
        apply(&pfx, "u", &home, &UserDirPolicy::RealDirs).unwrap();
        for dir in ALL {
            assert_eq!(state(&pfx, "u", dir), DirState::Real, "{dir:?}");
        }
        // Idempotent.
        apply(&pfx, "u", &home, &UserDirPolicy::RealDirs).unwrap();
        assert!(!home.exists(), "nothing was written into the Mac home");
    }

    #[test]
    fn linked_to_home_links_only_the_listed_folders_and_keeps_saves() {
        let d = tempfile::tempdir().unwrap();
        let (pfx, home) = (d.path().join("pfx"), d.path().join("home"));
        wine_layout(&pfx, &home);
        apply(&pfx, "u", &home, &UserDirPolicy::RealDirs).unwrap();
        let docs = UserDirPolicy::LinkedToHome {
            which: vec![UserDir::Documents],
        };
        apply(&pfx, "u", &home, &docs).unwrap();
        assert_eq!(
            state(&pfx, "u", UserDir::Documents),
            DirState::Link(home.join("Documents"))
        );
        assert_eq!(state(&pfx, "u", UserDir::Desktop), DirState::Real);
        // Back to real dirs, then a save appears: linking again must not hide it.
        apply(&pfx, "u", &home, &UserDirPolicy::RealDirs).unwrap();
        std::fs::write(profile_dir(&pfx, "u").join("Documents/save.dat"), b"1").unwrap();
        assert!(matches!(
            apply(&pfx, "u", &home, &docs),
            Err(PrefixError::Conflict(_))
        ));
        assert!(matches!(
            apply(&pfx, "other", &home, &docs),
            Err(PrefixError::NotFound(_))
        ));
    }

    /// The layout winecx-gptk 4.8.1's `wineboot -i` leaves: one profile, `crossover`, whoever
    /// runs it [M WP-4.7 Q4].
    fn crossover_layout(pfx: &Path, home: &Path) {
        let profile = profile_dir(pfx, "crossover");
        std::fs::create_dir_all(profile.join("AppData")).unwrap();
        std::fs::create_dir_all(pfx.join("drive_c/users/Public")).unwrap();
        for d in ALL {
            std::os::unix::fs::symlink(home.join(mac_name(d)), profile.join(windows_name(d)))
                .unwrap();
        }
    }

    #[test]
    fn a_runtime_that_fixes_the_windows_user_gets_its_folders_made_real() {
        let d = tempfile::tempdir().unwrap();
        let (pfx, home) = (d.path().join("pfx"), d.path().join("home"));
        crossover_layout(&pfx, &home);
        assert_eq!(windows_user(&pfx, "mac").as_deref(), Some("crossover"));
        apply(&pfx, "mac", &home, &UserDirPolicy::RealDirs).unwrap();
        for dir in ALL {
            assert_eq!(state(&pfx, "crossover", dir), DirState::Real, "{dir:?}");
        }
        assert!(
            !profile_dir(&pfx, "mac").exists(),
            "no profile is made for the Mac user"
        );
        // Any Mac user shares it, since Wine always runs as `crossover` there.
        apply(&pfx, "someone-else", &home, &UserDirPolicy::RealDirs).unwrap();
        assert!(!home.exists(), "nothing was written into the Mac home");
    }

    #[test]
    fn the_mac_users_own_profile_comes_first_and_an_unknown_one_is_named() {
        let d = tempfile::tempdir().unwrap();
        let (pfx, home) = (d.path().join("pfx"), d.path().join("home"));
        wine_layout(&pfx, &home);
        crossover_layout(&pfx, &home);
        assert_eq!(windows_user(&pfx, "u").as_deref(), Some("u"));
        assert_eq!(windows_user(&pfx, "v").as_deref(), Some("crossover"));

        let other = d.path().join("other");
        std::fs::create_dir_all(profile_dir(&other, "alice")).unwrap();
        std::fs::create_dir_all(other.join("drive_c/users/Public")).unwrap();
        assert_eq!(windows_user(&other, "bob"), None);
        match apply(&other, "bob", &home, &UserDirPolicy::RealDirs) {
            Err(PrefixError::NotFound(m)) => {
                assert!(m.contains("\"bob\"") && m.contains("[\"alice\"]"), "{m}")
            }
            other => panic!("{other:?}"),
        }
    }
}
