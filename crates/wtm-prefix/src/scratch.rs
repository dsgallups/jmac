//! Throwaway clones of a live prefix (ARCHITECTURE §10.6 probe; M4 contracts C2, WP-4.7 task 6).
//!
//! [`throwaway`] clones a game's prefix (APFS `clonefile`, so it costs almost nothing) as
//! `prefixes/s-probe-<rt8>-<n>` with the role `Scratch`: the probe runs a test app in the clone
//! exactly as the game's prefix is (its drives, links, applied ops, profile revision and hives),
//! and never touches the game's own prefix. [`discard`] deletes it afterwards and refuses anything
//! that is not such a clone.

use crate::error::PrefixError;
use crate::{create, fsops, layout, probe, server};
use std::path::Path;
use wtm_model::{InstalledPrefix, PrefixId, PrefixMeta, PrefixRole, UnixPath};

/// The id tag of a throwaway clone (`s-probe-…`).
pub const TAG: &str = "probe";

/// Whether `id` names a throwaway clone.
pub fn is_throwaway(id: &PrefixId) -> bool {
    id.as_str().starts_with(&format!("s-{TAG}-"))
}

/// Clones `source` under `data`'s `prefixes/` as a new throwaway prefix (see the module docs). A
/// prefix a wineserver serves is refused (its hives may be half written); the caller holds the
/// source's prefix lock. The clone's marker is written last, so an interrupted clone is junk by §5
/// rule 3.
pub fn throwaway(source: &InstalledPrefix, data: &Path) -> Result<InstalledPrefix, PrefixError> {
    if source.meta.role == PrefixRole::Template {
        return Err(PrefixError::InvalidInput(format!(
            "{} is a template; a probe clones a prefix",
            source.meta.id
        )));
    }
    if server::server_running(source.pfx.as_path()) {
        return Err(PrefixError::ServerRunning(source.meta.id.to_string()));
    }
    let id = probe::unique_scratch_id(TAG, &source.meta.runtime.sha8())?;
    let dir = layout::prefix_dir(data, &id);
    fsops::clone_tree(source.pfx.as_path(), &dir.join(layout::PFX))?;
    let meta = PrefixMeta {
        id,
        role: PrefixRole::Scratch,
        ..source.meta.clone()
    };
    let clone = InstalledPrefix::at(
        meta,
        UnixPath::new(&dir).map_err(|e| PrefixError::InvalidInput(e.to_string()))?,
    );
    if let Err(e) = layout::write_meta(&clone) {
        let _ = fsops::remove_tree(&dir);
        return Err(e);
    }
    Ok(clone)
}

/// Deletes a [`throwaway`] clone. Anything else (another role, another id) is refused, and so is a
/// clone a wineserver still serves (stop it first).
pub fn discard(clone: &InstalledPrefix) -> Result<(), PrefixError> {
    if clone.meta.role != PrefixRole::Scratch || !is_throwaway(&clone.meta.id) {
        return Err(PrefixError::InvalidInput(format!(
            "{} is not a throwaway clone; it is not discarded",
            clone.meta.id
        )));
    }
    create::delete(clone, false).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{GameId, SyncMode};
    use wtm_testkit::fixtures;

    fn game_prefix(data: &Path) -> InstalledPrefix {
        let rt = fixtures::sikarugir(data);
        let mut meta = fixtures::prefix_meta(
            PrefixId::game("supergame", "67e29fb3").unwrap(),
            PrefixRole::Game {
                game: GameId::new("local:00000000-0000-0000-0000-000000000001").unwrap(),
            },
            &rt,
            SyncMode::Msync,
        );
        meta.profile_rev = 3;
        let dir = layout::prefix_dir(data, &meta.id);
        let p = InstalledPrefix::at(meta, UnixPath::new(dir).unwrap());
        wtm_testkit::fakewine::init_prefix(p.pfx.as_path()).unwrap();
        std::fs::write(
            p.pfx.as_path().join("user.reg"),
            "WINE REGISTRY Version 2\n",
        )
        .unwrap();
        layout::write_meta(&p).unwrap();
        p
    }

    #[test]
    fn a_throwaway_clone_is_a_scratch_copy_and_discards_cleanly() {
        let d = tempfile::tempdir().unwrap();
        let src = game_prefix(d.path());
        let c = throwaway(&src, d.path()).unwrap();
        assert!(is_throwaway(&c.meta.id), "{}", c.meta.id);
        assert!(c.meta.id.as_str().starts_with("s-probe-67e29fb3-"));
        assert_eq!(c.meta.role, PrefixRole::Scratch);
        assert_eq!(c.meta.profile_rev, 3);
        assert_eq!(c.meta.drives, src.meta.drives);
        assert_eq!(c.meta.runtime, src.meta.runtime);
        assert_eq!(
            std::fs::read(c.pfx.as_path().join("user.reg")).unwrap(),
            std::fs::read(src.pfx.as_path().join("user.reg")).unwrap()
        );
        assert_eq!(layout::read_meta(c.dir.as_path()).unwrap().unwrap(), c.meta);
        // A second clone gets its own id.
        let c2 = throwaway(&src, d.path()).unwrap();
        assert_ne!(c.meta.id, c2.meta.id);
        // Writing into the clone leaves the source alone.
        std::fs::write(c.pfx.as_path().join("user.reg"), "changed").unwrap();
        assert_ne!(
            std::fs::read(src.pfx.as_path().join("user.reg")).unwrap(),
            b"changed"
        );
        discard(&c).unwrap();
        assert!(!c.dir.as_path().exists());
        discard(&c2).unwrap();
        // The game's prefix is never discarded.
        assert!(matches!(discard(&src), Err(PrefixError::InvalidInput(_))));
        assert!(src.dir.as_path().join(layout::MARKER).is_file());
    }

    #[test]
    fn a_served_prefix_is_not_cloned() {
        let d = tempfile::tempdir().unwrap();
        let src = game_prefix(d.path());
        let _server = crate::server::tests::hold_server_lock(src.pfx.as_path());
        assert!(matches!(
            throwaway(&src, d.path()),
            Err(PrefixError::ServerRunning(_))
        ));
    }
}
