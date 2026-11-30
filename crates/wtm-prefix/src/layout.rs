//! Where prefixes live and their commit marker (ARCHITECTURE §5).
//!
//! A prefix is a directory `<dir>/` holding `pfx/` (the `WINEPREFIX`), `.snapshots/` and
//! `wintomac-prefix.toml`, the `PrefixMeta` commit marker written last (temp file + rename): a
//! directory without it is unfinished and is never used (§5 rule 3). Readers accept schema N and
//! N−1 (§5 rule 6).

use crate::error::PrefixError;
use crate::fsops;
use std::path::{Path, PathBuf};
use wtm_model::{InstalledPrefix, PrefixId, PrefixMeta, UnixPath};

/// The commit marker.
pub const MARKER: &str = "wintomac-prefix.toml";
/// The Wine tree inside a prefix directory.
pub const PFX: &str = "pfx";
/// Snapshots inside a prefix directory (§9.5).
pub const SNAPSHOTS: &str = ".snapshots";

/// `<data>/prefixes`.
pub fn prefixes_dir(data: &Path) -> PathBuf {
    data.join("prefixes")
}

/// `<data>/prefixes/<id>`.
pub fn prefix_dir(data: &Path, id: &PrefixId) -> PathBuf {
    prefixes_dir(data).join(id.as_str())
}

/// Reads `<dir>/wintomac-prefix.toml`: `Ok(None)` when it is absent (an unfinished directory).
pub fn read_meta(dir: &Path) -> Result<Option<PrefixMeta>, PrefixError> {
    let p = dir.join(MARKER);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PrefixError::io("read", &p, e)),
    };
    let meta: PrefixMeta = toml::from_str(&text)
        .map_err(|e| PrefixError::Integrity(format!("{} does not parse: {e}", p.display())))?;
    if !PrefixMeta::readable_schema(meta.schema) {
        return Err(PrefixError::Unsupported(format!(
            "{} has schema {}, this build reads {} and {}",
            p.display(),
            meta.schema,
            PrefixMeta::SCHEMA,
            PrefixMeta::SCHEMA.saturating_sub(1)
        )));
    }
    Ok(Some(meta))
}

/// Writes `<prefix.dir>/wintomac-prefix.toml` (temp file + rename; the commit marker).
pub fn write_meta(prefix: &InstalledPrefix) -> Result<(), PrefixError> {
    write_meta_at(prefix.dir.as_path(), &prefix.meta)
}

/// Writes `meta` as the marker of `dir`.
pub fn write_meta_at(dir: &Path, meta: &PrefixMeta) -> Result<(), PrefixError> {
    let mut meta = meta.clone();
    meta.schema = PrefixMeta::SCHEMA;
    let text = toml::to_string(&meta)
        .map_err(|e| PrefixError::Io(format!("serialise prefix meta: {e}")))?;
    fsops::write_atomic(&dir.join(MARKER), text.as_bytes())
}

/// The prefix committed at `dir`, recovering an interrupted three-rename swap first. While a
/// rollback there is unfinished after its swap, the meta is the rollback's "after" meta, the one
/// that matches the live `pfx/` (`crate::snapshot` module docs).
pub fn load(dir: &Path) -> Result<InstalledPrefix, PrefixError> {
    fsops::recover_swap(&dir.join(PFX))?;
    let meta = read_meta(dir)?.ok_or_else(|| {
        PrefixError::NotFound(format!("no committed prefix at {}", dir.display()))
    })?;
    let meta = crate::snapshot::pending_meta(dir)?.unwrap_or(meta);
    let dir = UnixPath::new(dir).map_err(|e| PrefixError::InvalidInput(e.to_string()))?;
    Ok(InstalledPrefix::at(meta, dir))
}

/// What [`scan`] found under a base directory.
#[derive(Debug, Default)]
pub struct Scan {
    /// The committed prefixes that load, by id.
    pub prefixes: Vec<InstalledPrefix>,
    /// Marked directories that do not load (a damaged or future-schema marker), by path.
    pub damaged: Vec<(PathBuf, PrefixError)>,
}

/// The directories directly under `base` that carry the commit marker (hidden and unmarked ones
/// are skipped).
fn marked_dirs(base: &Path) -> Result<Vec<PathBuf>, PrefixError> {
    let rd = match std::fs::read_dir(base) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(PrefixError::io("read", base, e)),
    };
    Ok(rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(MARKER).is_file())
        .collect())
}

/// Every committed prefix directly under `base` (unmarked directories are skipped), and the
/// marked ones that do not load: one damaged prefix never hides the others.
pub fn scan(base: &Path) -> Result<Scan, PrefixError> {
    let mut out = Scan::default();
    for p in marked_dirs(base)? {
        match load(&p) {
            Ok(prefix) => out.prefixes.push(prefix),
            Err(err) => out.damaged.push((p, err)),
        }
    }
    out.prefixes.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
    out.damaged.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Every committed prefix under `base` that loads ([`scan`] without the damaged ones).
pub fn list(base: &Path) -> Result<Vec<InstalledPrefix>, PrefixError> {
    scan(base).map(|s| s.prefixes)
}

/// What [`markers`] read under a base directory.
#[derive(Debug, Default)]
pub struct Markers {
    /// The markers that read, by id.
    pub metas: Vec<PrefixMeta>,
    /// Marked directories whose marker does not read (damaged or a future schema), by path.
    pub unreadable: Vec<(PathBuf, PrefixError)>,
}

/// The marker of every committed prefix directly under `base`: what the role → prefix lookup reads
/// on every launch (§8.5, §9.6). Unlike [`scan`] it reads only the markers, so it recovers no
/// interrupted swap: it needs no prefix lock and never touches a prefix another job is working on.
pub fn markers(base: &Path) -> Result<Markers, PrefixError> {
    let mut out = Markers::default();
    for p in marked_dirs(base)? {
        match read_meta(&p) {
            Ok(Some(meta)) => out.metas.push(meta),
            // The marker went between the listing and the read: not a committed prefix.
            Ok(None) => {}
            Err(err) => out.unreadable.push((p, err)),
        }
    }
    out.metas.sort_by(|a, b| a.id.cmp(&b.id));
    out.unreadable.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::SyncMode;
    use wtm_testkit::fixtures;

    #[test]
    fn marker_round_trips_and_unmarked_dirs_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let base = d.path().join("prefixes");
        let p = fixtures::scratch_prefix(&base, "a", &rt, SyncMode::Msync).unwrap();
        std::fs::create_dir_all(p.pfx.as_path()).unwrap();
        write_meta(&p).unwrap();
        std::fs::create_dir_all(base.join("s-unfinished-67e29fb3/pfx")).unwrap();
        let all = list(&base).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], p);
        assert!(
            read_meta(&base.join("s-unfinished-67e29fb3"))
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            load(&base.join("s-unfinished-67e29fb3")),
            Err(PrefixError::NotFound(_))
        ));
        assert!(list(&d.path().join("none")).unwrap().is_empty());
    }

    #[test]
    fn a_damaged_marker_does_not_hide_the_other_prefixes() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let base = d.path().join("prefixes");
        let good = fixtures::scratch_prefix(&base, "a", &rt, SyncMode::Msync).unwrap();
        std::fs::create_dir_all(good.pfx.as_path()).unwrap();
        write_meta(&good).unwrap();
        let bad = base.join("s-b-67e29fb3");
        std::fs::create_dir_all(bad.join(PFX)).unwrap();
        std::fs::write(bad.join(MARKER), "schema = ").unwrap();
        assert_eq!(list(&base).unwrap(), std::slice::from_ref(&good));
        let s = scan(&base).unwrap();
        assert_eq!(s.prefixes, [good]);
        assert_eq!(s.damaged.len(), 1);
        assert_eq!(s.damaged[0].0, bad);
        assert!(matches!(s.damaged[0].1, PrefixError::Integrity(_)));
    }

    /// The lookup's view: every marker that reads and every one that does not, without touching
    /// a swap another job left half done (that is `load`'s, under the prefix's lock).
    #[test]
    fn markers_read_every_marker_and_recover_nothing() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let base = d.path().join("prefixes");
        let good = fixtures::scratch_prefix(&base, "a", &rt, SyncMode::Msync).unwrap();
        std::fs::create_dir_all(good.pfx.as_path()).unwrap();
        write_meta(&good).unwrap();
        let bad = base.join("g-b-67e29fb3");
        std::fs::create_dir_all(bad.join(PFX)).unwrap();
        std::fs::write(bad.join(MARKER), "schema = ").unwrap();
        std::fs::create_dir_all(base.join("g-unfinished-67e29fb3/pfx")).unwrap();
        // Mid-swap (`fsops::recover_swap` would put it back): the live `pfx` is parked.
        let aside = good.dir.as_path().join("pfx.swap");
        std::fs::rename(good.pfx.as_path(), &aside).unwrap();
        let m = markers(&base).unwrap();
        assert_eq!(m.metas, std::slice::from_ref(&good.meta));
        assert_eq!(m.unreadable.len(), 1);
        assert_eq!(m.unreadable[0].0, bad);
        assert!(matches!(m.unreadable[0].1, PrefixError::Integrity(_)));
        assert!(aside.is_dir(), "markers() left the swap alone");
        assert!(!good.pfx.as_path().exists());
        assert!(markers(&d.path().join("none")).unwrap().metas.is_empty());
    }

    #[test]
    fn old_and_future_schemas() {
        let d = tempfile::tempdir().unwrap();
        let rt = fixtures::sikarugir(d.path());
        let p = fixtures::scratch_prefix(d.path(), "a", &rt, SyncMode::Msync).unwrap();
        let mut meta = p.meta.clone();
        meta.schema = PrefixMeta::SCHEMA + 1;
        std::fs::create_dir_all(p.dir.as_path()).unwrap();
        std::fs::write(
            p.dir.as_path().join(MARKER),
            toml::to_string(&meta).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            read_meta(p.dir.as_path()),
            Err(PrefixError::Unsupported(_))
        ));
        std::fs::write(p.dir.as_path().join(MARKER), "schema = ").unwrap();
        assert!(matches!(
            read_meta(p.dir.as_path()),
            Err(PrefixError::Integrity(_))
        ));
    }
}

/// `crates/wtm-store/migrations/0020_prefix.sql` (the prefix index, WP-1.2) applies on top of
/// `0001_core.sql` and accepts the rows the marker files describe. The runner is WP-1.1's; this
/// checks the SQL itself with the system `sqlite3`.
#[cfg(test)]
mod migration_tests {
    const CORE: &str = include_str!("../../wtm-store/migrations/0001_core.sql");
    const PREFIX: &str = include_str!("../../wtm-store/migrations/0020_prefix.sql");

    fn sqlite(sql: &str) -> std::process::Output {
        use std::io::Write as _;
        let mut child = std::process::Command::new("/usr/bin/sqlite3")
            .arg(":memory:")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(sql.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    #[test]
    fn the_prefix_migration_applies_and_checks_its_rows() {
        let sha = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e";
        let ok = format!(
            "PRAGMA foreign_keys = ON; BEGIN; {CORE} COMMIT; BEGIN; {PREFIX} COMMIT;
             INSERT INTO templates VALUES ('tmpl-67e29fb3-r1', 'runtime/sikarugir-11.0_1', '{sha}', 1, 1, '{{\"ready\":true}}', '/d/templates/tmpl-67e29fb3-r1', 1);
             INSERT INTO prefixes VALUES ('g-x-67e29fb3', 'game', 'steam:1', 'runtime/sikarugir-11.0_1', '{sha}', 'tmpl-67e29fb3-r1', 'msync', 1, '/d/prefixes/g-x-67e29fb3', 1);
             INSERT INTO prefix_snapshots VALUES ('g-x-67e29fb3', 'last-good', 2);
             DELETE FROM prefixes;
             SELECT count(*) FROM prefix_snapshots;"
        );
        let out = sqlite(&ok);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "0", "cascade");
        let bad = format!(
            "BEGIN; {CORE} COMMIT; BEGIN; {PREFIX} COMMIT;
             INSERT INTO prefixes VALUES ('s-x-67e29fb3', 'scratch', 'steam:1', 'runtime/r', '{sha}', 't', 'msync', 1, '/d', 1);"
        );
        let out = sqlite(&bad);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("CHECK constraint failed"),
            "a scratch prefix has no game"
        );
    }
}
