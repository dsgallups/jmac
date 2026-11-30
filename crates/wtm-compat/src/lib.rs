//! wtm-compat: pure recipe schema, layering with provenance, engine profiles (ARCHITECTURE §14).
//!
//! Owner: Team Compat (WP-1.6) (docs/MILESTONES.md). The surface is documented in
//! `docs/design/interfaces/wtm-compat.md`.
//!
//! - [`schema`]: the recipe file format (research 05 §3 with the spike deltas, CC0, `schema = 1`,
//!   `deny_unknown_fields`).
//! - [`overlay`]: one layer's settings, typed and validated ([`Overlay`]).
//! - [`recipe`]: per-file parsing and checks; [`lint`]: the checks across files and against the
//!   catalog; [`db`]: the recipe set and matching a game to its recipe.
//! - [`resolve`]: `resolve(inputs) -> EffectiveConfig`, pure, with every value's layer and origin.
//! - [`explain`]: flat `(key, value, layer, origin)` views for "Why?".
//! - [`redists`]: the checks on `catalog/redists.toml` (part of [`lint`] with the catalog) and
//!   the first-match rule `wtm-pe`'s scan maps a depot's installers by.
//! - [`placeholder`]: the launch-argument placeholders (`{display.width}`, `{display.height}`)
//!   a recipe may use; [`overlay`] checks them and `wtm-plan` fills them at plan time.
//! - [`compiled`]: the recipes compiled into this binary by `build.rs`, which runs the same checks
//!   (without the catalog) and fails the build on any error.
//! - Compat breadth (WP-4.3): [`protondb`] (the ODbL side-car and the live summary with its cache
//!   rules), [`anticheat`] (AreWeAntiCheatYet's side-car), [`winetricks`] (the allowlist and the
//!   checks on its catalog pins), [`protonfixes`] (the parse-only umu-protonfixes import, which
//!   writes drafts), [`staleness`] (badges and the displayed rating), [`share`] ("Share this
//!   result") and [`flags`] (known-issue flags from every source, with severity and text).
//!
//! No I/O, no tokio: callers read files and pass their text in.
#![forbid(unsafe_code)]

pub mod anticheat;
pub mod db;
pub mod explain;
pub mod flags;
pub mod lint;
pub mod overlay;
pub mod placeholder;
pub mod problem;
pub mod protondb;
pub mod protonfixes;
pub mod recipe;
pub mod redists;
pub mod resolve;
pub mod schema;
pub mod share;
pub mod staleness;
pub mod vocab;
pub mod winetricks;

pub use db::{GameKey, RecipeDb, StoreId};
pub use lint::{LintReport, Scope, lint};
pub use overlay::{Keyed, Overlay};
pub use problem::{Level, Problem};
pub use recipe::{EngineProfile, GlobalLayer, Matcher, Recipe, SourceFile, Variant, When};
pub use resolve::{
    Facts, LaneFacts, RecipeRef, Resolution, ResolveInputs, Subject, UserLayer, resolve,
    resolve_explained, tested_row,
};

use std::sync::OnceLock;

/// The recipe texts `build.rs` validated (`REL` paths below `recipes/`).
mod compiled_texts {
    include!(concat!(env!("OUT_DIR"), "/recipes.rs"));
}

/// The compiled-in recipe files, as `recipes/<rel>`.
pub fn compiled_sources() -> Vec<SourceFile> {
    compiled_texts::FILES
        .iter()
        .map(|(rel, text)| SourceFile::bundled(rel, text))
        .collect()
}

/// Tells the compiled-in recipe set apart from another build's (16 hex digits): a row of the
/// compat index (`0050_compat.sql`) resolved under another set is stale.
pub fn compiled_digest() -> &'static str {
    compiled_texts::DIGEST
}

/// A compiled-in recipe set that fails to load: the binary is broken (`build.rs` ran the same
/// checks).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the compiled-in recipes are invalid: {0}")]
pub struct CompiledError(pub String);

/// The compiled-in recipe set, parsed once.
pub fn compiled() -> Result<&'static RecipeDb, CompiledError> {
    static DB: OnceLock<Result<RecipeDb, CompiledError>> = OnceLock::new();
    DB.get_or_init(|| {
        RecipeDb::from_sources(&compiled_sources(), Scope::Root).map_err(|problems| {
            CompiledError(
                problems
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}
