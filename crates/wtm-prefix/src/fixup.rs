//! The runtime-path fixup (ARCHITECTURE §9.2): Wine records the runtime's own files (its fonts in
//! `share/wine/fonts`) as `Z:\<runtime root>\…` in 10–16 registry values [M: 12 on a fresh
//! Sikarugir template]. When a prefix runs on the same runtime at another path (an export, a
//! relocation, a migrated prefix), those values are rewritten to the new root. Nothing changes for
//! the same runtime path. Wine's three spellings of a host path are covered: `Z:\…` (through the
//! `z:` drive), and `\\?\unix\…` and `\??\unix\…` (when no drive maps it, as in a Scoped
//! prefix).

use crate::error::PrefixError;
use crate::hive::{OfflineHive, hive_path};
use std::path::Path;
use wtm_model::Hive;

/// The Windows spellings of a host directory, each ending in `\`: through `z:`, and the Win32 and
/// NT forms Wine uses when no drive maps the path (in a Scoped prefix Wine re-registers its own
/// fonts as `\??\unix\…` [M WP-1.2]).
pub fn dos_forms(root: &Path) -> Vec<String> {
    let s = root.to_string_lossy();
    let tail = s.trim_end_matches('/').replace('/', "\\");
    vec![
        format!("Z:{tail}\\"),
        format!("\\\\?\\unix{tail}\\"),
        format!("\\??\\unix{tail}\\"),
    ]
}

/// Rewrites every registry string under `from` to `to` (offline; the server must be down).
/// Returns how many values changed.
pub fn runtime_path(pfx: &Path, from: &Path, to: &Path, now: u64) -> Result<usize, PrefixError> {
    if from == to {
        return Ok(0);
    }
    if crate::server::server_running(pfx) {
        return Err(PrefixError::ServerRunning(pfx.display().to_string()));
    }
    let pairs: Vec<(String, String)> = dos_forms(from).into_iter().zip(dos_forms(to)).collect();
    let mut changed = 0;
    for hive in [Hive::System, Hive::User, Hive::UserDefault] {
        let p = hive_path(pfx, hive);
        if !p.exists() {
            continue;
        }
        let mut h = OfflineHive::load(&p)?;
        let mut n = 0;
        for (a, b) in &pairs {
            n += h.replace_in_strings(a, b, now);
        }
        if n > 0 {
            h.save(&p)?;
            changed += n;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = include_str!("../fixtures/hives/user.reg");
    const OLD: &str =
        "/Users/user/Library/Application Support/wintomac-dev/runtimes/sikarugir-11.0_1";

    #[test]
    fn rewrites_the_runtime_values_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("user.reg"), USER).unwrap();
        let before = OfflineHive::parse("user.reg", USER).unwrap();
        let hits = before.find_strings("Z:\\Users\\user\\Library\\Application Support\\wintomac-dev\\runtimes\\sikarugir-11.0_1\\").len();
        assert!(hits > 0);
        let new = Path::new("/Data/artifacts/runtimes/sikarugir-11.0_1-67e29fb3");
        let n = runtime_path(d.path(), Path::new(OLD), new, 9).unwrap();
        assert_eq!(n, hits);
        let after = OfflineHive::load(&d.path().join("user.reg")).unwrap();
        assert_eq!(
            after
                .find_strings("Z:\\Data\\artifacts\\runtimes\\sikarugir-11.0_1-67e29fb3\\wswine.bundle\\share\\wine\\fonts\\")
                .len(),
            hits
        );
        // The Mac's own fonts (also under Z:) are untouched.
        assert_eq!(
            after.find_strings("Z:\\System\\Library\\Fonts\\").len(),
            before.find_strings("Z:\\System\\Library\\Fonts\\").len()
        );
        assert_eq!(runtime_path(d.path(), new, new, 9).unwrap(), 0);
        assert_eq!(
            dos_forms(Path::new("/a/b/")),
            ["Z:\\a\\b\\", "\\\\?\\unix\\a\\b\\", "\\??\\unix\\a\\b\\"]
        );
    }
}
