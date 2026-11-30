//! "Reset prefix (keep saves)" and the full reset (ARCHITECTURE §9.5; `ResetKind`).
//!
//! A reset builds the fresh state as a hidden snapshot of the prefix (`.snapshots/.reset-<now>`):
//! a clone of the ready template for the prefix's runtime, the runtime-path fixup, the prefix's
//! own drive and user-folder policies, and, with `keep_saves`, the save set copied back from the
//! live prefix ([`crate::saves`], `Merge::Replace`: `drive_c/users/<user>` plus the declared
//! paths). Then it rolls the prefix back to that snapshot ([`crate::snapshot::rollback`]), which
//! swaps it in atomically, crash-safe through the rollback journal, and keeps the replaced state
//! as an ordinary timestamped snapshot: a reset can itself be undone with `prefix rollback`.
//!
//! The reset prefix keeps its id, role, runtime, sync mode and policies; its overlay links and
//! applied ops are gone (the next launch's reconcile re-applies what its plan wants) and its
//! template becomes the one it was reset from. The server must be down; the caller holds the
//! prefix lock (and the template's, so no rebuild swaps the template out mid-clone).

use crate::create::Owner;
use crate::error::PrefixError;
use crate::layout::{self, PFX, SNAPSHOTS};
use crate::saves::{self, Copied, Merge};
use crate::{drives, fixup, fsops, hive, server, snapshot, userdirs};
use std::time::{Duration, Instant};
use wtm_model::{
    AppliedState, CoreError, InstalledPrefix, InstalledRuntime, OverlayManifest, PrefixRole,
};

/// What to reset to.
#[derive(Debug, Clone)]
pub struct ResetRequest<'a> {
    /// The ready template of the prefix's runtime.
    pub template: &'a InstalledPrefix,
    /// The runtime the prefix is bound to.
    pub runtime: &'a InstalledRuntime,
    pub owner: Owner<'a>,
    /// Copy the save set back (`ResetKind::KeepSaves`); else a full reset.
    pub keep_saves: bool,
    /// The recipe's declared save paths (`crate::saves::resolve`).
    pub declared: &'a [String],
    /// Unix seconds (snapshot ids).
    pub now: u64,
}

/// A finished reset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reset {
    pub prefix: InstalledPrefix,
    /// The snapshot holding the state before the reset (`prefix rollback <id> <undo>`).
    pub undo: String,
    /// What was copied back (`None` for a full reset).
    pub copied: Option<Copied>,
    pub elapsed: Duration,
}

/// Resets `prefix` (see the module docs).
pub fn reset(prefix: &InstalledPrefix, req: &ResetRequest<'_>) -> Result<Reset, PrefixError> {
    let started = Instant::now();
    match &prefix.meta.role {
        // The CLI's way is in `detail` (WP-4.5.2: no command in a message).
        PrefixRole::Template => {
            return Err(PrefixError::Core(
                CoreError::invalid_input(format!(
                    "{} is a template, which is rebuilt rather than reset",
                    prefix.meta.id
                ))
                .with_detail(format!(
                    "rebuild it with `jmac template build {} --rebuild`",
                    prefix.meta.runtime.id
                )),
            ));
        }
        // Plain words, which the app shows; the prefix id is in `detail` (M4.5 polish item 6).
        PrefixRole::SteamClient { .. } => {
            return Err(PrefixError::Core(
                CoreError::unsupported(
                    "the Steam client's settings and saves can't be reset here; repair or \
                     rebuild the Steam client on the Steam page instead (game files are kept)",
                )
                .with_detail(format!(
                    "{} is the Steam client's prefix: `jmac steam client repair` or \
                     `jmac steam client rebuild`",
                    prefix.meta.id
                )),
            ));
        }
        PrefixRole::Export { .. } => {
            return Err(PrefixError::Core(
                CoreError::unsupported(
                    "an exported game's settings and saves can't be reset here; export the \
                     game again instead",
                )
                .with_detail(format!("{} is an export's prefix", prefix.meta.id)),
            ));
        }
        PrefixRole::Game { .. } | PrefixRole::Scratch => {}
    }
    if prefix.meta.runtime != req.runtime.spec.artifact
        || req.template.meta.runtime != req.runtime.spec.artifact
    {
        return Err(PrefixError::InvalidInput(format!(
            "prefix {} is bound to {}; a reset keeps its runtime, so it needs that runtime's \
             template (got {} for {})",
            prefix.meta.id,
            prefix.meta.runtime.id,
            req.template.meta.id,
            req.template.meta.runtime.id
        )));
    }
    if req.template.meta.role != PrefixRole::Template {
        return Err(PrefixError::InvalidInput(format!(
            "{} is not a template",
            req.template.meta.id
        )));
    }
    if server::server_running(prefix.pfx.as_path()) {
        return Err(PrefixError::ServerRunning(prefix.meta.id.to_string()));
    }
    // Saves are read from the live tree, so any unfinished rollback is settled first.
    snapshot::recover(prefix.dir.as_path())?;
    let prefix = &layout::load(prefix.dir.as_path())?;

    let id = format!(".reset-{}", req.now);
    let fresh = prefix.dir.as_path().join(SNAPSHOTS).join(&id);
    fsops::remove_tree(&fresh)?;
    let result = (|| -> Result<Reset, PrefixError> {
        let pfx = fresh.join(PFX);
        fsops::clone_tree(req.template.pfx.as_path(), &pfx)?;
        fixup::runtime_path(
            &pfx,
            req.template.meta.runtime_path_at_fixup.as_path(),
            req.runtime.root.as_path(),
            hive::now_secs(),
        )?;
        // As in `create`: exactly the policy's letters, whatever the template holds.
        let letters = drives::Layout::fresh(&prefix.meta.drives)?;
        drives::normalise(&pfx, &letters)?;
        drives::scrub_types(&pfx, &letters, &[], hive::now_secs())?;
        userdirs::apply(&pfx, req.owner.user, req.owner.home, &prefix.meta.user_dirs)?;
        let copied = if req.keep_saves {
            Some(saves::copy(
                prefix.pfx.as_path(),
                &pfx,
                req.owner.user,
                req.declared,
                Merge::Replace,
            )?)
        } else {
            None
        };
        let mut meta = prefix.meta.clone();
        meta.template = req.template.meta.template.clone();
        meta.overlay = OverlayManifest::default();
        meta.applied = AppliedState::default();
        meta.runtime_path_at_fixup = req.runtime.root.clone();
        meta.profile_rev = req.template.meta.profile_rev;
        layout::write_meta_at(&fresh, &meta)?;
        let (now_prefix, undo) = snapshot::rollback(prefix, &id, req.now)?;
        Ok(Reset {
            prefix: now_prefix,
            undo,
            copied,
            elapsed: started.elapsed(),
        })
    })();
    // The fresh tree was cloned into place by the rollback (or the reset failed): it goes.
    let _ = fsops::remove_tree(&fresh);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create::{self, CreateRequest};
    use crate::userdirs::{DirState, state};
    use std::path::Path;
    use wtm_model::{
        DriveLetter, DriveMap, DrivePolicy, GameId, PrefixId, UnixPath, UserDir, UserDirPolicy,
    };
    use wtm_testkit::fixtures;

    fn template(base: &Path, rt: &InstalledRuntime, user: &str) -> InstalledPrefix {
        crate::create::tests::fake_template(base, rt, user)
    }

    /// Keep-saves: the profile and the declared paths survive, everything else is the template
    /// again (a stray file, a link, an applied op, a profile edit), the policies stay, and the
    /// state before the reset is a snapshot that rolls it back.
    #[test]
    fn reset_keeps_saves_and_can_be_undone() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let t = template(&d.path().join("templates"), &rt, "u");
        let game_dir = d.path().join("Game");
        std::fs::create_dir_all(&game_dir).unwrap();
        let req = CreateRequest {
            id: PrefixId::game("red-eclipse-2", "67e29fb3").unwrap(),
            role: PrefixRole::Game {
                game: GameId::steam(967460),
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
        let mut p = create::from_template(&t, &rt, &dir, &req, &owner)
            .unwrap()
            .prefix;
        // Wine's mountmgr gave the template a disk image's `d:` since (contract-changes "M3
        // sitting: host volume letters"): the reset's clone still maps only its own letters.
        let tdev = t.pfx.as_path().join("dosdevices");
        std::os::unix::fs::symlink("/Volumes/Bambu", tdev.join("d:")).unwrap();
        std::os::unix::fs::symlink("/dev/rdisk4s1", tdev.join("d::")).unwrap();
        let pfx = p.pfx.as_path().to_path_buf();
        let save = pfx.join("drive_c/users/u/Documents/My Games/re2/profile.cfg");
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        std::fs::write(&save, "name=me").unwrap();
        let declared_save = pfx.join("drive_c/Games/RE2/saves/slot.sav");
        std::fs::create_dir_all(declared_save.parent().unwrap()).unwrap();
        std::fs::write(&declared_save, "slot").unwrap();
        std::fs::write(pfx.join("drive_c/windows/system32/broken.dll"), "junk").unwrap();
        std::fs::write(pfx.join("user.reg"), "WINE REGISTRY Version 2\n[damaged").unwrap();
        p.meta.applied.ops.push(wtm_model::PrefixOp::Drive {
            letter: DriveLetter::new('e').unwrap(),
            target: None,
        });
        layout::write_meta(&p).unwrap();
        let declared = vec!["C:/Games/RE2/saves".to_owned()];
        let r = reset(
            &p,
            &ResetRequest {
                template: &t,
                runtime: &rt,
                owner: owner.clone(),
                keep_saves: true,
                declared: &declared,
                now: 2_000,
            },
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&save).unwrap(), "name=me");
        assert_eq!(std::fs::read_to_string(&declared_save).unwrap(), "slot");
        assert!(!pfx.join("drive_c/windows/system32/broken.dll").exists());
        assert_eq!(
            std::fs::read(pfx.join("user.reg")).unwrap(),
            std::fs::read(t.pfx.as_path().join("user.reg")).unwrap(),
            "the hives are the template's again"
        );
        crate::health::check(&pfx).unwrap();
        assert!(drives::target(&pfx, DriveLetter::Z).is_none());
        assert_eq!(drives::target(&pfx, DriveLetter::D), Some(game_dir));
        assert!(std::fs::symlink_metadata(pfx.join("dosdevices/d::")).is_err());
        assert_eq!(
            std::fs::read_link(pfx.join("dosdevices/e::")).unwrap(),
            Path::new(drives::RESERVED_TARGET)
        );
        assert_eq!(state(&pfx, "u", UserDir::Music), DirState::Real);
        let on_disk = layout::load(&dir).unwrap();
        assert_eq!(on_disk, r.prefix);
        assert!(on_disk.meta.applied.ops.is_empty());
        assert_eq!(on_disk.meta.id, p.meta.id);
        assert_eq!(on_disk.meta.role, p.meta.role);
        assert_eq!(on_disk.meta.template, t.meta.template);
        let copied = r.copied.unwrap();
        assert_eq!(copied.declared_found, declared);
        assert!(copied.files >= 2);
        // No staging is left; the undo snapshot is listed and restores the old state.
        let ids: Vec<String> = snapshot::list(&on_disk)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(ids, std::slice::from_ref(&r.undo));
        assert!(!dir.join(".snapshots/.reset-2000").exists());
        snapshot::rollback(&on_disk, &r.undo, 3_000).unwrap();
        assert!(pfx.join("drive_c/windows/system32/broken.dll").exists());
        assert_eq!(layout::load(&dir).unwrap().meta.applied.ops.len(), 1);
    }

    /// A full reset drops the saves too; the Steam prefix, templates and another runtime's
    /// template are refused before anything changes.
    #[test]
    fn full_reset_and_refusals() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let t = template(&d.path().join("templates"), &rt, "u");
        let owner = Owner {
            user: "u",
            home: d.path(),
        };
        let mk = |id: PrefixId, role: PrefixRole| {
            let req = CreateRequest {
                id: id.clone(),
                role,
                drives: DrivePolicy::Open,
                user_dirs: UserDirPolicy::RealDirs,
            };
            create::from_template(
                &t,
                &rt,
                &d.path().join("prefixes").join(id.as_str()),
                &req,
                &owner,
            )
            .unwrap()
            .prefix
        };
        let p = mk(
            PrefixId::scratch("x", "67e29fb3").unwrap(),
            PrefixRole::Scratch,
        );
        let save = p.pfx.as_path().join("drive_c/users/u/Documents/s.sav");
        std::fs::write(&save, "s").unwrap();
        let rq = |keep_saves| ResetRequest {
            template: &t,
            runtime: &rt,
            owner: owner.clone(),
            keep_saves,
            declared: &[],
            now: 5_000,
        };
        let r = reset(&p, &rq(false)).unwrap();
        assert!(r.copied.is_none());
        assert!(!save.exists());
        assert_eq!(
            drives::target(p.pfx.as_path(), DriveLetter::Z),
            Some(std::path::PathBuf::from("/")),
            "an Open prefix stays Open"
        );
        let steam = mk(
            PrefixId::steam_local("67e29fb3").unwrap(),
            PrefixRole::SteamClient { account: None },
        );
        // Refused in plain words; the CLI's way is in `detail`.
        for (e, kind, cli) in [
            (
                reset(&steam, &rq(true)).unwrap_err(),
                wtm_model::ErrorKind::Unsupported,
                "`jmac steam client repair`",
            ),
            (
                reset(&t, &rq(true)).unwrap_err(),
                wtm_model::ErrorKind::InvalidInput,
                "`jmac template build runtime/",
            ),
        ] {
            let e = CoreError::from(e);
            assert_eq!(e.kind, kind, "{e:?}");
            assert!(!e.message.contains('`'), "{}", e.message);
            assert!(!e.message.contains("jmac "), "{}", e.message);
            assert!(e.detail.as_deref().unwrap_or("").contains(cli), "{e:?}");
        }
        // The Steam client's refusal starts with no prefix id (the app shows it as it is);
        // the id is in the detail.
        let e = CoreError::from(reset(&steam, &rq(true)).unwrap_err());
        assert!(
            e.message
                .starts_with("the Steam client's settings and saves can't be reset"),
            "{}",
            e.message
        );
        assert!(!e.message.contains("steam-local-"), "{}", e.message);
        assert!(!e.message.contains("prefix"), "{}", e.message);
        assert!(
            e.detail
                .as_deref()
                .unwrap_or("")
                .starts_with("steam-local-67e29fb3 is the Steam client's prefix"),
            "{e:?}"
        );
        let mut other = rt.clone();
        other.spec.artifact.id =
            wtm_model::ArtifactId::new("runtime/gcenx-wine-devel-11.21").unwrap();
        let mut wrong = rq(true);
        wrong.runtime = &other;
        assert!(matches!(
            reset(&r.prefix, &wrong),
            Err(PrefixError::InvalidInput(_))
        ));
    }
}
