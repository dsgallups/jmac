//! Creating a prefix from a settled template (ARCHITECTURE §9.2): an APFS clone of the template's
//! `pfx/` (no `wineboot`: the clone keeps mtimes, so `.update-timestamp` stays valid [M S01 Q6]),
//! the runtime-path fixup when the runtime moved, the drive policy and the user-folder policy,
//! then `wintomac-prefix.toml` last. The clone maps exactly its policy's letters
//! ([`drives::Layout::fresh`]): whatever letters Wine's mountmgr left in the template go, with
//! their recorded types, and a Scoped clone reserves its free letters.

use crate::error::PrefixError;
use crate::layout::{self, PFX};
use crate::{drives, fixup, fsops, hive, userdirs};
use std::path::Path;
use std::time::{Duration, Instant};
use wtm_model::{
    AppliedState, DrivePolicy, InstalledPrefix, InstalledRuntime, OverlayManifest, PrefixId,
    PrefixMeta, PrefixRole, SyncMode, UnixPath, UserDirPolicy,
};

/// What to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRequest {
    pub id: PrefixId,
    pub role: PrefixRole,
    pub drives: DrivePolicy,
    pub user_dirs: UserDirPolicy,
}

/// The created prefix and how long the clone and its fixups took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub prefix: InstalledPrefix,
    pub elapsed: Duration,
    /// Registry values the runtime-path fixup rewrote.
    pub fixed_values: usize,
}

/// The macOS user and home the prefix's processes run as. The profile they use is
/// `drive_c/users/<user>`, or a runtime's fixed Windows user's ([`userdirs::windows_user`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner<'a> {
    pub user: &'a str,
    pub home: &'a Path,
}

/// Clones `template` into `dir` (which must not hold a committed prefix; an unfinished leftover
/// is replaced) as `req`, bound to `runtime`.
pub fn from_template(
    template: &InstalledPrefix,
    runtime: &InstalledRuntime,
    dir: &Path,
    req: &CreateRequest,
    owner: &Owner<'_>,
) -> Result<Created, PrefixError> {
    let started = Instant::now();
    if template.meta.runtime != runtime.spec.artifact {
        return Err(PrefixError::InvalidInput(format!(
            "template {} is for {}, not {}",
            template.meta.id, template.meta.runtime.id, runtime.spec.artifact.id
        )));
    }
    if req.role == PrefixRole::Template {
        return Err(PrefixError::InvalidInput(
            "templates are built, not cloned".into(),
        ));
    }
    if layout::read_meta(dir)?.is_some() {
        return Err(PrefixError::Conflict(format!(
            "prefix {} already exists at {}",
            req.id,
            dir.display()
        )));
    }
    // An unmarked directory is an interrupted create (§5 rule 3): it is never used, so replace it.
    fsops::remove_tree(dir)?;
    std::fs::create_dir_all(dir).map_err(|e| PrefixError::io("mkdir", dir, e))?;
    let result = (|| {
        let pfx = dir.join(PFX);
        fsops::clone_tree(template.pfx.as_path(), &pfx)?;
        let fixed = fixup::runtime_path(
            &pfx,
            template.meta.runtime_path_at_fixup.as_path(),
            runtime.root.as_path(),
            hive::now_secs(),
        )?;
        // Exactly the policy's letters, whatever the template holds (a template built while a
        // disk image was mounted has its `d:`/`d::`; contract-changes "M3 sitting: host volume
        // letters").
        let letters = drives::Layout::fresh(&req.drives)?;
        drives::normalise(&pfx, &letters)?;
        drives::scrub_types(&pfx, &letters, &[], hive::now_secs())?;
        userdirs::apply(&pfx, owner.user, owner.home, &req.user_dirs)?;
        let sync = if runtime.spec.caps.msync && template.meta.sync == SyncMode::Msync {
            SyncMode::Msync
        } else {
            SyncMode::Server
        };
        let meta = PrefixMeta {
            schema: PrefixMeta::SCHEMA,
            id: req.id.clone(),
            role: req.role.clone(),
            runtime: runtime.spec.artifact.clone(),
            sync,
            template: template.meta.template.clone(),
            drives: req.drives.clone(),
            user_dirs: req.user_dirs.clone(),
            overlay: OverlayManifest::default(),
            applied: AppliedState::default(),
            runtime_path_at_fixup: runtime.root.clone(),
            profile_rev: template.meta.profile_rev,
        };
        let prefix = InstalledPrefix::at(
            meta,
            UnixPath::new(dir).map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
        );
        layout::write_meta(&prefix)?;
        Ok((prefix, fixed))
    })();
    match result {
        Ok((prefix, fixed_values)) => Ok(Created {
            prefix,
            elapsed: started.elapsed(),
            fixed_values,
        }),
        Err(e) => {
            let _ = fsops::remove_tree(dir);
            Err(e)
        }
    }
}

/// Deletes a prefix: its marker first (so an interrupted delete leaves an unmarked directory,
/// which is junk by §5 rule 3), then the tree. With `keep_saves`, `drive_c/users` moves to
/// `<dir>.saves-<secs>` beside it first.
pub fn delete(
    prefix: &InstalledPrefix,
    keep_saves: bool,
) -> Result<Option<std::path::PathBuf>, PrefixError> {
    let pfx = prefix.pfx.as_path();
    if crate::server::server_running(pfx) {
        return Err(PrefixError::ServerRunning(prefix.meta.id.to_string()));
    }
    let dir = prefix.dir.as_path();
    let mut kept = None;
    if keep_saves {
        let users = pfx.join("drive_c/users");
        if users.is_dir() {
            let mut name = dir
                .file_name()
                .map(|n| n.to_os_string())
                .unwrap_or_default();
            name.push(format!(".saves-{}", hive::now_secs()));
            let to = dir.with_file_name(name);
            std::fs::rename(&users, &to).map_err(|e| PrefixError::io("rename", &users, e))?;
            kept = Some(to);
        }
    }
    let marker = dir.join(layout::MARKER);
    match std::fs::remove_file(&marker) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(PrefixError::io("remove", &marker, e)),
    }
    fsops::remove_tree(dir)?;
    Ok(kept)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::userdirs::{DirState, state};
    use wtm_model::{DriveLetter, DriveMap, GameId, TemplateId, UserDir};
    use wtm_testkit::fixtures;

    /// A template-shaped prefix (what `wineboot -i` + the profile leave) for the fixture runtime.
    pub(crate) fn fake_template(base: &Path, rt: &InstalledRuntime, user: &str) -> InstalledPrefix {
        let id = TemplateId::for_runtime(&rt.spec.artifact, 1);
        let mut meta =
            fixtures::prefix_meta(id.prefix_id(), PrefixRole::Template, rt, SyncMode::Msync);
        meta.template = id.clone();
        let p = InstalledPrefix::at(meta, UnixPath::new(base.join(id.to_string())).unwrap());
        wtm_testkit::fakewine::init_prefix(p.pfx.as_path()).unwrap();
        let profile = p.pfx.as_path().join("drive_c/users").join(user);
        for d in userdirs::ALL {
            std::fs::create_dir_all(profile.join(userdirs::windows_name(d))).unwrap();
        }
        std::fs::write(
            p.pfx.as_path().join("user.reg"),
            include_str!("../fixtures/hives/user.reg"),
        )
        .unwrap();
        layout::write_meta(&p).unwrap();
        p
    }

    #[test]
    fn clones_scope_and_mark_a_game_prefix() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let t = fake_template(&d.path().join("templates"), &rt, "u");
        let game_dir = d.path().join("game");
        let req = CreateRequest {
            id: PrefixId::game("hello", "67e29fb3").unwrap(),
            role: PrefixRole::Game {
                game: GameId::local("0000").unwrap(),
            },
            drives: DrivePolicy::Scoped {
                map: vec![DriveMap {
                    letter: DriveLetter::D,
                    target: UnixPath::new(&game_dir).unwrap(),
                }],
            },
            user_dirs: UserDirPolicy::RealDirs,
        };
        let dir = d.path().join("prefixes").join(req.id.as_str());
        let owner = Owner {
            user: "u",
            home: d.path(),
        };
        let c = from_template(&t, &rt, &dir, &req, &owner).unwrap();
        let p = &c.prefix;
        assert_eq!(layout::load(&dir).unwrap(), *p);
        assert_eq!(p.meta.template, t.meta.template);
        assert_eq!(p.meta.runtime_path_at_fixup, rt.root);
        assert!(drives::target(p.pfx.as_path(), DriveLetter::Z).is_none());
        assert_eq!(
            drives::target(p.pfx.as_path(), DriveLetter::D),
            Some(game_dir)
        );
        assert_eq!(
            state(p.pfx.as_path(), "u", UserDir::Documents),
            DirState::Real
        );
        // The template's z: is untouched.
        assert!(drives::target(t.pfx.as_path(), DriveLetter::Z).is_some());
        assert!(matches!(
            from_template(&t, &rt, &dir, &req, &owner),
            Err(PrefixError::Conflict(_))
        ));
        // A user the template was not built for.
        let other = Owner {
            user: "nobody",
            home: d.path(),
        };
        let dir2 = d.path().join("prefixes/other");
        assert!(matches!(
            from_template(&t, &rt, &dir2, &req, &other),
            Err(PrefixError::NotFound(_))
        ));
        assert!(!dir2.exists(), "a failed create leaves nothing");
        let kept = delete(p, true).unwrap().unwrap();
        assert!(kept.join("u/Documents").is_dir());
        assert!(!dir.exists());
    }

    #[test]
    fn a_moved_runtime_gets_the_path_fixup() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let mut t = fake_template(&d.path().join("templates"), &rt, "u");
        t.meta.runtime_path_at_fixup = UnixPath::new(
            "/Users/user/Library/Application Support/wintomac-dev/runtimes/sikarugir-11.0_1",
        )
        .unwrap();
        let req = CreateRequest {
            id: PrefixId::scratch("fix", "67e29fb3").unwrap(),
            role: PrefixRole::Scratch,
            drives: DrivePolicy::Open,
            user_dirs: UserDirPolicy::RealDirs,
        };
        let dir = d.path().join("prefixes/fix");
        let owner = Owner {
            user: "u",
            home: d.path(),
        };
        let c = from_template(&t, &rt, &dir, &req, &owner).unwrap();
        assert!(c.fixed_values > 0);
        let h = hive::OfflineHive::load(&c.prefix.pfx.as_path().join("user.reg")).unwrap();
        let new = fixup::dos_forms(rt.root.as_path()).remove(0);
        assert_eq!(h.find_strings(&new).len(), c.fixed_values);
        // An unmarked leftover in the way is replaced.
        let dir3 = d.path().join("prefixes/left");
        std::fs::create_dir_all(dir3.join("pfx/junk")).unwrap();
        let mut req3 = req.clone();
        req3.id = PrefixId::scratch("left", "67e29fb3").unwrap();
        from_template(&t, &rt, &dir3, &req3, &owner).unwrap();
        assert!(!dir3.join("pfx/junk").exists());
    }

    /// The M3 sitting's `tmpl-67e29fb3-r3`: built while a disk image was mounted, it holds `d:`
    /// and `d::` → the volume and its `"d:"="floppy"` type. A Scoped clone maps exactly `c:` and
    /// `d:` → the game, with no device link for mountmgr to take `d:` back by, every other letter
    /// reserved, and no type; an `Open` clone (the Steam prefix) is exactly `c:` and `z:`. The
    /// template keeps what it has.
    #[test]
    fn a_clone_of_a_template_with_a_volumes_letters_maps_only_its_own() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let t = fake_template(&d.path().join("templates"), &rt, "u");
        let tdev = t.pfx.as_path().join("dosdevices");
        let volume = d.path().join("Volumes/Bambu Connect 2.5.0-beta.15-arm64");
        std::os::unix::fs::symlink(&volume, tdev.join("d:")).unwrap();
        std::os::unix::fs::symlink("/dev/rdisk4s1", tdev.join("d::")).unwrap();
        let sys = t.pfx.as_path().join("system.reg");
        let mut text = std::fs::read_to_string(&sys).unwrap();
        text.push_str("\n[Software\\\\Wine\\\\Drives] 1794162395\n\"d:\"=\"floppy\"\n");
        std::fs::write(&sys, text).unwrap();
        let game = d.path().join("SteamLibrary/steamapps/common/Red Eclipse");
        let owner = Owner {
            user: "u",
            home: d.path(),
        };
        let scoped = CreateRequest {
            id: PrefixId::game("red-eclipse", "67e29fb3").unwrap(),
            role: PrefixRole::Game {
                game: GameId::steam(967460),
            },
            drives: DrivePolicy::Scoped {
                map: vec![DriveMap {
                    letter: DriveLetter::D,
                    target: UnixPath::new(&game).unwrap(),
                }],
            },
            user_dirs: UserDirPolicy::RealDirs,
        };
        let dir = d.path().join("prefixes").join(scoped.id.as_str());
        let p = from_template(&t, &rt, &dir, &scoped, &owner)
            .unwrap()
            .prefix;
        let pfx = p.pfx.as_path();
        let letters: Vec<(char, std::path::PathBuf)> = drives::mapped(pfx)
            .into_iter()
            .map(|(l, t)| (l.as_char(), t))
            .collect();
        assert_eq!(letters, [('c', "../drive_c".into()), ('d', game.clone())]);
        let dev = pfx.join("dosdevices");
        assert!(std::fs::symlink_metadata(dev.join("d::")).is_err());
        for c in 'e'..='z' {
            assert_eq!(
                std::fs::read_link(dev.join(format!("{c}::"))).unwrap(),
                Path::new(drives::RESERVED_TARGET),
                "{c}::"
            );
        }
        let h = hive::OfflineHive::load(&pfx.join("system.reg")).unwrap();
        assert!(h.value_names(drives::TYPES_KEY).is_empty());

        let open = CreateRequest {
            id: PrefixId::steam_local("67e29fb3").unwrap(),
            role: PrefixRole::SteamClient { account: None },
            drives: DrivePolicy::Open,
            user_dirs: UserDirPolicy::RealDirs,
        };
        let dir = d.path().join("prefixes").join(open.id.as_str());
        let p = from_template(&t, &rt, &dir, &open, &owner).unwrap().prefix;
        let mut names: Vec<String> = std::fs::read_dir(p.pfx.as_path().join("dosdevices"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["c:", "z:"]);
        assert_eq!(
            drives::target(t.pfx.as_path(), DriveLetter::D),
            Some(volume),
            "the template is only read"
        );
    }
}
