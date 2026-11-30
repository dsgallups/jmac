//! Edits of the Windows client's `config/config.vdf`, made with the client stopped (ARCHITECTURE
//! §11.4 "Controllers": Steam Input off in the Wine client).
//!
//! [`ConfigEdit`] is a seam, with nothing behind it in the product yet: WP-4.5's
//! `services::controllers::steam_input::steam_input_off` is its edit (contract-changes "WP-3.1"
//! item 17). `SteamClient::with_config_edit` takes one, and [`apply`] runs it before every client
//! start, after the running-client check, so the client never holds the file meanwhile.
//!
//! That file also holds the client's login cache, so nothing from it is ever logged or returned:
//! a file that does not parse is left alone and the error names no content. The file is written
//! only when the edit changed something, atomically, with the mode it had.

use crate::vdf::{Obj, parse_text, write_text};
use std::path::Path;
use wtm_model::CoreError;

/// An edit of the parsed `config/config.vdf`.
pub trait ConfigEdit: Send + Sync {
    /// Edits `tree`; `true` when it changed anything.
    fn edit(&self, tree: &mut Obj) -> bool;
}

/// Runs `edit` on the file at `path` (`SteamFiles::config_vdf`); a missing file counts as empty.
/// `Ok(true)` when the file was written. The client must be stopped.
pub fn apply(path: &Path, edit: &dyn ConfigEdit) -> Result<bool, CoreError> {
    let io = |what: &str, e: std::io::Error| {
        CoreError::internal(format!("cannot {what} the Steam client's config.vdf"))
            .with_detail(e.kind().to_string())
    };
    let existing = match std::fs::read(path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io("read", e)),
    };
    let mut tree = match &existing {
        None => Obj::new(),
        // Not lossy: bytes this could not write back must not be replaced.
        Some(b) => std::str::from_utf8(b)
            .ok()
            .and_then(|t| parse_text(t).ok())
            .ok_or_else(|| {
                CoreError::integrity("the Steam client's config.vdf does not parse; left alone")
            })?,
    };
    if !edit.edit(&mut tree) {
        return Ok(false);
    }
    let mode = std::fs::metadata(path).ok().map(|m| m.permissions());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io("create the folder of", e))?;
    }
    let tmp = path.with_file_name(format!(".config.vdf.tmp-{}", std::process::id()));
    let written = std::fs::write(&tmp, write_text(&tree))
        .and_then(|()| mode.map_or(Ok(()), |m| std::fs::set_permissions(&tmp, m)))
        .and_then(|()| std::fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io("write", e)
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// Sets `"Off" "1"` once, as an idempotent edit does.
    struct Off;

    impl ConfigEdit for Off {
        fn edit(&self, tree: &mut Obj) -> bool {
            if tree.get("Off").is_some() {
                return false;
            }
            tree.push("Off", "1");
            true
        }
    }

    const CACHE: &str = "\"InstallConfigStore\"\n{\n\t\"Cache\"\t\t\"login-cache-value\"\n}\n";

    #[test]
    fn config_edit_keeps_the_rest_and_writes_only_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config/config.vdf");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, CACHE).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        assert!(apply(&path, &Off).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        let tree = parse_text(&text).unwrap();
        assert_eq!(tree.str("Off").as_deref(), Some("1"));
        assert_eq!(
            tree.path_str(&["InstallConfigStore", "Cache"]).as_deref(),
            Some("login-cache-value"),
            "everything else stays"
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the file keeps its mode");

        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(!apply(&path, &Off).unwrap(), "nothing to change");
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temporary is left: {names:?}");
    }

    #[test]
    fn config_edit_starts_a_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config/config.vdf");
        assert!(apply(&path, &Off).unwrap());
        let tree = parse_text(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(tree.str("Off").as_deref(), Some("1"));
    }

    #[test]
    fn config_edit_leaves_a_damaged_file_alone_and_says_nothing_of_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.vdf");
        for broken in [
            &b"\"a\" { \"secret-value\" "[..],
            &b"\"a\" \"\xff\xfe\"\n"[..],
        ] {
            std::fs::write(&path, broken).unwrap();
            let e = apply(&path, &Off).unwrap_err();
            assert_eq!(e.kind, wtm_model::ErrorKind::Integrity);
            let said = format!("{e:?}");
            assert!(!said.contains("secret-value"), "{said}");
            assert_eq!(std::fs::read(&path).unwrap(), broken, "left alone");
        }
    }
}
