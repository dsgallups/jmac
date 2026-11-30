//! The installed prefix at a directory: `<dir>/wintomac-prefix.toml` (ARCHITECTURE §9.1).
//!
//! The core's composer attaches the prefix it finds there before a launch, until WP-1.2's prefix
//! service (which creates, reconciles and attaches prefixes) is wired; WP-1.2's own layout reader
//! replaces this one at that sync (contract-changes "WP-1.5" item 8).

use std::path::Path;
use wtm_model::{CoreError, InstalledPrefix, PrefixMeta, UnixPath};

/// The commit marker and metadata file of a prefix (and of a template).
pub const PREFIX_MARKER: &str = "wintomac-prefix.toml";

/// The prefix at `dir`: `None` when it has no `wintomac-prefix.toml` (not made yet, or a build
/// that never committed); an unreadable or invalid file is an error.
pub fn installed_prefix(dir: &Path) -> Result<Option<InstalledPrefix>, CoreError> {
    let file = dir.join(PREFIX_MARKER);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(CoreError::internal(format!("read {}: {e}", file.display())));
        }
    };
    let meta: PrefixMeta = toml::from_str(&text)
        .map_err(|e| CoreError::integrity(format!("{}: {e}", file.display())))?;
    let dir = UnixPath::new(dir).map_err(|e| CoreError::invalid_input(e.to_string()))?;
    Ok(Some(InstalledPrefix::at(meta, dir)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_testkit::fixtures;

    #[test]
    fn a_committed_prefix_is_read_back_and_a_missing_one_is_none() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(&d.path().join("data"));
        let p = fixtures::scratch_prefix(
            &d.path().join("prefixes"),
            "exe",
            &rt,
            wtm_model::SyncMode::Msync,
        )
        .unwrap();
        assert!(installed_prefix(p.dir.as_path()).unwrap().is_none());
        fixtures::write_prefix_meta(&p).unwrap();
        let back = installed_prefix(p.dir.as_path()).unwrap().unwrap();
        assert_eq!(back.meta, p.meta);
        assert_eq!(back.pfx, p.pfx);
        std::fs::write(p.dir.as_path().join(PREFIX_MARKER), "schema = \"x\"").unwrap();
        assert!(installed_prefix(p.dir.as_path()).is_err());
    }
}
