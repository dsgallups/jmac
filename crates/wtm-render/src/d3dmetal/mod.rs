//! D3DMetal: guided import from the user's own GPTK DMG, never downloaded, never bundled
//! (ARCHITECTURE §8.4, CLAUDE.md hard rule 2).
//!
//! - [`find_dmgs`]: GPTK DMGs in a folder the user owns (`~/Downloads`), newest first.
//! - [`import`]: the job body: read-only mount, Apple signature ([`AppleSignature`], real
//!   [`Codesign`]), layout ([`layout::validate`]), unmodified copy, commit under
//!   `artifacts/imported/d3dmetal/<ver>-<sha8>/` with `License.rtf`, detach.
//! - [`installed`] / [`current`]: committed imports, read from their receipts.
//!
//! Activation (the env of §8.4) is the planner's: the catalog's `d3dmetal` renderer with `{root}`
//! = the import's root.

pub mod dmg;
pub mod import;
pub mod layout;
pub mod signature;

pub use dmg::{DmgFound, Mounted, find_dmgs, version_from_name};
pub use import::{
    ImportError, ImportPaths, ImportReceipt, Imported, InstalledImport, STEPS, current, import,
    import_reporting, installed, sanitize_version,
};
pub use layout::{Layout, LayoutError};
pub use signature::{AppleSignature, Codesign};
