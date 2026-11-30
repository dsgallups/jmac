//! The space preflight estimates of ARCHITECTURE §5 "Storage" (M4 contracts B4). A writing job
//! declares one of these before it starts, and [`crate::Store::preflight_at`] refuses it when the
//! free space of the target's volume minus the estimate falls below [`RESERVE`]. WP-4.10 owns
//! them; the artifact estimate (archive + 1.2 × unpacked) stays with `wtm-fetch`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use wtm_model::{Bytes, Digest};

pub use crate::store::RESERVE;

fn pins() -> MutexGuard<'static, BTreeMap<PathBuf, BTreeSet<Digest>>> {
    static PINS: OnceLock<Mutex<BTreeMap<PathBuf, BTreeSet<Digest>>>> = OnceLock::new();
    PINS.get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Registers, for this process, the archive digests the current catalog pins on the data root
/// `data`: [`crate::Store::evict_archives`] never evicts one of them, and evicts nothing at all
/// for a root that has none registered. The core registers `wtm_fetch::spec::pins` of the
/// compiled catalog (`services::storage::register_pins`); `storage purge archives` does it, and
/// opening a root's store will once Core wires it (contract-changes "M4: WP-4.10" R1).
pub fn set_pinned(data: &Path, digests: BTreeSet<Digest>) {
    pins().insert(data.to_path_buf(), digests);
}

/// The pins registered for `data`, if any. While none are, eviction evicts nothing.
pub fn pinned(data: &Path) -> Option<BTreeSet<Digest>> {
    pins().get(data).cloned()
}

/// A prefix clone (APFS `clonefile`: metadata only).
pub const CLONE: Bytes = Bytes::from_mib(64);

/// A prefix snapshot (a clone too).
pub const SNAPSHOT: Bytes = Bytes::from_mib(64);

/// The Windows Steam client's bootstrap into the Steam prefix (2.5 GB).
pub const STEAM_BOOTSTRAP: Bytes = Bytes::from_mib(2560);

/// A Steam install or update: the depot manifest's size (or the delta) plus 10 %, rounded up.
pub const fn steam_install(manifest: Bytes) -> Bytes {
    manifest.saturating_add(Bytes(manifest.0.div_ceil(10)))
}

/// A standalone export to another volume: the full copy size (a clone on the data root's own
/// volume needs [`CLONE`] instead).
pub const fn standalone_export(copy: Bytes) -> Bytes {
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_estimates_follow_section_5() {
        assert_eq!(CLONE, Bytes(64 * 1024 * 1024));
        assert_eq!(SNAPSHOT, CLONE);
        assert_eq!(STEAM_BOOTSTRAP, Bytes(2_684_354_560));
        assert_eq!(RESERVE, Bytes::from_gib(5));
        assert_eq!(steam_install(Bytes(1_000)), Bytes(1_100));
        assert_eq!(steam_install(Bytes(1_001)), Bytes(1_102));
        assert_eq!(steam_install(Bytes::ZERO), Bytes::ZERO);
        assert_eq!(steam_install(Bytes(u64::MAX)), Bytes(u64::MAX));
        assert_eq!(standalone_export(Bytes(7)), Bytes(7));
    }
}
