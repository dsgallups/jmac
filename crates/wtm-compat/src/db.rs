//! The recipe set (the `Global` layer, the engine profiles and the recipes) and matching a game
//! to its recipe (research 05 §3 rule 3).
//!
//! **Matching.** A recipe applies to a game when its identity matches and every pin it names
//! holds:
//! - identity: the game's store id is in the recipe's list for that store (`steam:588430` in
//!   `steam_appids`); or, when the recipe names no id for the game's store (or the game has
//!   none), the entry exe matches one of `match.exe` (case-insensitive; a bare file name matches
//!   the entry's file name in any directory);
//! - pins: `exe_sha256`, `pe_stamp` and `steam_buildid` each need the game's fact to be known and
//!   to match.
//!
//! Among matching recipes the most specific wins: a store-id match over an exe match, then a
//! pinned recipe over an unpinned one; ties go to the lower recipe id (lint rejects the
//! ambiguous store-id case).
//!
//! **Drafts** (`draft = true`, U4) are kept apart: [`RecipeDb::find`], [`RecipeDb::recipes`] and
//! [`RecipeDb::recipe`] never see them, so a draft feeds no resolve layer, no rating and no
//! launch. [`RecipeDb::find_draft`] is for "Share this result" (the row that promotes it).

use crate::lint::{Scope, lint};
use crate::problem::Problem;
use crate::recipe::{EngineProfile, GlobalLayer, Parsed, Recipe, SourceFile};
use std::collections::BTreeMap;
use wtm_model::{BuildFingerprint, GameId, GameView};

/// The validated recipe set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecipeDb {
    global: Option<GlobalLayer>,
    engines: BTreeMap<String, EngineProfile>,
    /// Sorted by id; no drafts.
    recipes: Vec<Recipe>,
    /// The drafts (`draft = true`), sorted by id.
    drafts: Vec<Recipe>,
}

impl RecipeDb {
    /// A set from its parts (already validated, or built in tests). Recipes are kept sorted by
    /// id, so the order given does not matter.
    pub fn new(
        global: Option<GlobalLayer>,
        engines: Vec<EngineProfile>,
        mut recipes: Vec<Recipe>,
    ) -> RecipeDb {
        recipes.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.file.cmp(&b.file)));
        let (drafts, recipes) = recipes.into_iter().partition(|r| r.draft);
        RecipeDb {
            global,
            engines: engines.into_iter().map(|e| (e.engine.clone(), e)).collect(),
            recipes,
            drafts,
        }
    }

    /// Parses and checks (without the catalog) a set of files; any error fails. `scope` says
    /// whether the files are a whole `recipes/` root.
    pub fn from_sources(files: &[SourceFile], scope: Scope) -> Result<RecipeDb, Vec<Problem>> {
        let report = lint(files, None, scope);
        if report.errors() > 0 {
            return Err(report
                .problems
                .into_iter()
                .filter(Problem::is_error)
                .collect());
        }
        let mut global = None;
        let mut engines = Vec::new();
        let mut recipes = Vec::new();
        for p in report.parsed {
            match p {
                Parsed::Global(g) => global = Some(g),
                Parsed::Engine(e) => engines.push(e),
                Parsed::Recipe(r) => recipes.push(*r),
            }
        }
        Ok(RecipeDb::new(global, engines, recipes))
    }

    pub fn global(&self) -> Option<&GlobalLayer> {
        self.global.as_ref()
    }

    pub fn engine(&self, engine: &str) -> Option<&EngineProfile> {
        self.engines.get(engine)
    }

    pub fn engines(&self) -> impl Iterator<Item = &EngineProfile> {
        self.engines.values()
    }

    /// The recipes that apply (drafts aside).
    pub fn recipes(&self) -> &[Recipe] {
        &self.recipes
    }

    /// The drafts (`draft = true`): imported, untested, never applied.
    pub fn drafts(&self) -> &[Recipe] {
        &self.drafts
    }

    /// The draft a game would match if it were promoted (the same matching rule as [`find`]).
    ///
    /// [`find`]: RecipeDb::find
    pub fn find_draft(&self, key: &GameKey) -> Option<&Recipe> {
        best(&self.drafts, key)
    }

    pub fn recipe(&self, id: &str) -> Option<&Recipe> {
        self.recipes.iter().find(|r| r.id == id)
    }

    /// The Windows Steam client's recipe (`match.steam_client = true`).
    pub fn steam_client(&self) -> Option<&Recipe> {
        self.recipes.iter().find(|r| r.matcher.steam_client)
    }

    /// The recipe for a game, if any (module docs: "Matching").
    pub fn find(&self, key: &GameKey) -> Option<&Recipe> {
        best(&self.recipes, key)
    }
}

/// The most specific of `recipes` for `key` (module docs: "Matching").
fn best<'a>(recipes: &'a [Recipe], key: &GameKey) -> Option<&'a Recipe> {
    recipes
        .iter()
        .filter_map(|r| specificity(r, key).map(|s| (s, r)))
        // Highest specificity; among equals the first, which is the lowest id (`recipes` is
        // sorted by id; `max_by_key` would keep the last).
        .fold(None, |best: Option<(u8, &'a Recipe)>, (s, r)| match best {
            Some((b, _)) if b >= s => best,
            _ => Some((s, r)),
        })
        .map(|(_, r)| r)
}

/// A store id of a game.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StoreId {
    Steam(u32),
    Gog(String),
    Epic(String),
    Umu(String),
}

/// What matching knows about a game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameKey {
    pub store: Option<StoreId>,
    /// The entry exe relative to the install dir, lowercased with `/` separators.
    pub exe: Option<String>,
    pub fingerprint: BuildFingerprint,
}

impl GameKey {
    /// From a library game: its store id, entry exe and build fingerprint.
    pub fn of_game(g: &GameView) -> GameKey {
        let mut k = GameKey::of_id(&g.id);
        if let Some(appid) = g.steam_appid {
            k.store = Some(StoreId::Steam(appid));
        }
        if let Some(i) = &g.install {
            k.exe = Some(normalise_exe(i.entry.exe.as_str()));
            k.fingerprint = i.fingerprint.clone();
        }
        k
    }

    /// From a game id alone (`steam:588430`, `gog:…`, `epic:…`, `umu:…`; `local:` has no store).
    pub fn of_id(id: &GameId) -> GameKey {
        let rest = id
            .as_str()
            .split_once(':')
            .map_or("", |(_, r)| r)
            .to_owned();
        let store = match id.store() {
            "steam" => id.steam_appid().map(StoreId::Steam),
            "gog" => Some(StoreId::Gog(rest)),
            "epic" => Some(StoreId::Epic(rest)),
            "umu" => Some(StoreId::Umu(rest)),
            _ => None,
        };
        GameKey {
            store,
            ..GameKey::default()
        }
    }

    /// From an exe alone (`plan --exe`): matched by `match.exe`.
    pub fn of_exe(path: &str) -> GameKey {
        GameKey {
            exe: Some(normalise_exe(path)),
            ..GameKey::default()
        }
    }
}

fn normalise_exe(p: &str) -> String {
    p.replace('\\', "/").to_ascii_lowercase()
}

fn exe_hit(patterns: &[String], exe: Option<&str>) -> bool {
    let Some(exe) = exe else { return false };
    let file = exe.rsplit('/').next().unwrap_or(exe);
    patterns.iter().any(|p| {
        if p.contains('/') {
            exe == p || exe.ends_with(&format!("/{p}"))
        } else {
            file == p
        }
    })
}

/// How specifically `r` matches `k` (higher is more specific), or `None`.
fn specificity(r: &Recipe, k: &GameKey) -> Option<u8> {
    let m = &r.matcher;
    if m.steam_client {
        return None;
    }
    let (store_hit, store_named) = match &k.store {
        Some(StoreId::Steam(a)) => (m.steam_appids.contains(a), !m.steam_appids.is_empty()),
        Some(StoreId::Gog(g)) => (m.gog_ids.contains(g), !m.gog_ids.is_empty()),
        Some(StoreId::Epic(e)) => (m.epic_ids.contains(e), !m.epic_ids.is_empty()),
        Some(StoreId::Umu(u)) => (m.umu_id.as_ref() == Some(u), m.umu_id.is_some()),
        None => (false, false),
    };
    let exe = exe_hit(&m.exe, k.exe.as_deref());
    if !(store_hit || (!store_named && exe)) {
        return None;
    }
    let fp = &k.fingerprint;
    if !m.exe_sha256.is_empty() && !fp.exe_sha256.is_some_and(|d| m.exe_sha256.contains(&d)) {
        return None;
    }
    if !m.pe_stamp.is_empty() && !fp.pe_stamp.is_some_and(|s| m.pe_stamp.contains(&s)) {
        return None;
    }
    if let Some(range) = m.steam_buildid
        && !fp.steam_buildid.is_some_and(|b| range.contains(b))
    {
        return None;
    }
    Some(u8::from(store_hit) * 4 + u8::from(m.is_pinned()) * 2 + u8::from(exe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::SourceFile;
    use wtm_model::Digest;

    fn recipe(rel: &str, id: &str, matcher: &str) -> SourceFile {
        SourceFile::bundled(
            rel,
            &format!(
                "schema = 1\nid = \"{id}\"\ntitle = \"T\"\nlicense = \"CC0-1.0\"\nrev = 1\n[match]\n{matcher}\n"
            ),
        )
    }

    const SHA: &str = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e";

    fn db() -> RecipeDb {
        RecipeDb::from_sources(
            &[
                recipe("steam/588430.toml", "shelter", "steam_appids = [588430]"),
                recipe(
                    "other/shelter-pinned.toml",
                    "shelter-pinned",
                    &format!("steam_appids = [588430]\nexe_sha256 = [\"{SHA}\"]"),
                ),
                recipe("other/xonotic.toml", "xonotic", "exe = [\"xonotic.exe\"]"),
                recipe("other/deep.toml", "deep", "exe = [\"bin/win64/game.exe\"]"),
                recipe(
                    "other/steam-only.toml",
                    "steam-only",
                    "steam_appids = [1]\nexe = [\"same.exe\"]",
                ),
                recipe("other/gog.toml", "gog", "gog_ids = [\"1207658924\"]"),
            ],
            Scope::Part,
        )
        .expect("valid")
    }

    #[test]
    fn store_id_then_pins_then_exe() {
        let db = db();
        let mut k = GameKey::of_id(&GameId::steam(588430));
        assert_eq!(db.find(&k).map(|r| r.id.as_str()), Some("shelter"));
        k.fingerprint.exe_sha256 = Some(Digest::parse_hex(SHA).unwrap());
        assert_eq!(db.find(&k).map(|r| r.id.as_str()), Some("shelter-pinned"));
        assert_eq!(
            db.find(&GameKey::of_id(&GameId::steam(1)))
                .map(|r| r.id.as_str()),
            Some("steam-only")
        );
        assert!(db.find(&GameKey::of_id(&GameId::steam(2))).is_none());
        let gog = GameKey::of_id(&"gog:1207658924".parse().unwrap());
        assert_eq!(db.find(&gog).map(|r| r.id.as_str()), Some("gog"));
    }

    #[test]
    fn exe_names_match_case_insensitively() {
        let db = db();
        let hit = |p: &str| db.find(&GameKey::of_exe(p)).map(|r| r.id.clone());
        assert_eq!(hit("Xonotic.EXE").as_deref(), Some("xonotic"));
        assert_eq!(hit("sub/dir/xonotic.exe").as_deref(), Some("xonotic"));
        assert_eq!(hit("Bin\\Win64\\Game.exe").as_deref(), Some("deep"));
        assert_eq!(hit("game.exe"), None, "a path pattern needs the path");
        // A recipe that names Steam ids applies to an exe-only game by its exe…
        assert_eq!(hit("same.exe").as_deref(), Some("steam-only"));
        // …but not to another Steam game whose exe happens to share the name.
        let mut other = GameKey::of_id(&GameId::steam(3));
        other.exe = Some("same.exe".into());
        assert!(db.find(&other).is_none());
    }

    #[test]
    fn ambiguous_store_ids_are_rejected() {
        let err = RecipeDb::from_sources(
            &[
                recipe("other/a.toml", "a", "steam_appids = [5]"),
                recipe("other/b.toml", "b", "steam_appids = [5]"),
            ],
            Scope::Part,
        )
        .unwrap_err();
        assert!(err[0].message.contains("steam:5"), "{err:?}");
    }
}
