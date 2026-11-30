//! The compat index in `state.sqlite` (ARCHITECTURE §5, §14): `compat_matches` (Compat's
//! `0050_compat.sql`) and `compat_hints` (WP-4.3's `0070_protondb.sql`). M4 contracts B1, B2.
//!
//! Owner: WP-4.3 (Team Compat). Both tables are only indexes (§5 rule 1): the compiled recipes
//! and the side-car files are the truth, and the live ProtonDB cache stays files under
//! `compat/protondb-live/`. A lost row is refilled by the next resolve or hint lookup.
//!
//! - `compat_matches` is keyed by game and stamped with `wtm_compat::compiled_digest()` (16 hex
//!   digits, the recipe set's FNV-1a): [`StateDb::compat_match_get`] never returns a row of
//!   another recipe set, which is stale.
//! - `compat_hints` is keyed by Steam appid: the ProtonDB tier and the anti-cheat label the
//!   library lists, sorts and filters on without opening the side-cars.

use crate::db::StateDb;
use crate::error::{Result, StoreError};
use rusqlite::{OptionalExtension as _, params};
use wtm_model::{BuildFingerprint, GameId, IssueFlag, Rating};

/// One row of `compat_matches`: the last resolve of one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatMatchRow {
    pub game: GameId,
    /// The build the row was resolved for (`{}` when unknown).
    pub fingerprint: BuildFingerprint,
    /// `None`: no recipe matched (then `recipe_rev` is `None` too).
    pub recipe_id: Option<String>,
    pub recipe_rev: Option<u32>,
    /// The engine profile applied.
    pub engine: Option<String>,
    /// The `[[variant]]` indexes that matched.
    pub variants: Vec<u16>,
    pub rating: Rating,
    /// Known-issue flags.
    pub flags: Vec<IssueFlag>,
    /// A `[[tested]]` row covers the last plan's runtime build, renderer and macOS major.
    pub tested_on_build: bool,
    /// `wtm_compat::compiled_digest()` of the recipe set the row came from (16 hex digits; M4
    /// Wave 0 declared a sha256 `Digest`, which that FNV digest is not: WP-4.3's entry).
    pub recipes_digest: String,
    /// Unix seconds.
    pub resolved_at: i64,
}

/// One row of `compat_hints`: the per-app hint the library lists, sorts and filters on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatHintRow {
    pub appid: u32,
    /// ProtonDB's tier (`platinum` … `borked`); `None`: no tier (or `pending`).
    pub protondb_tier: Option<Rating>,
    pub protondb_reports: u32,
    /// `yyyymm` of the side-car, or `live`.
    pub protondb_snapshot: Option<String>,
    /// AreWeAntiCheatYet's label: `not-supported`, `wine-proton` or `unknown`.
    pub anticheat: Option<String>,
    /// `yyyymm` of the anti-cheat side-car.
    pub anticheat_snapshot: Option<String>,
    /// Unix seconds.
    pub updated_at: i64,
}

fn json<T: serde::Serialize>(what: &str, v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| StoreError::invalid(what, e.to_string()))
}

fn rating_of(s: &str) -> Option<Rating> {
    [
        Rating::Platinum,
        Rating::Gold,
        Rating::Silver,
        Rating::Bronze,
        Rating::Borked,
        Rating::Untested,
    ]
    .into_iter()
    .find(|r| r.key() == s)
}

/// A JSON column read back; a damaged value is an integrity error, not a silent default.
fn parse<T: serde::de::DeserializeOwned>(what: &str, text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|e| StoreError::invalid(what, e.to_string()))
}

/// The columns of a `compat_matches` row as read.
type MatchRaw = (
    String,
    Option<String>,
    Option<u32>,
    Option<String>,
    String,
    String,
    String,
    bool,
    i64,
);

/// The columns of a `compat_hints` row as read.
type HintRaw = (
    Option<String>,
    u32,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
);

impl StateDb {
    /// The row of `game` when it was resolved from the recipe set `recipes_digest`; a row from
    /// another recipe set is stale and not returned.
    pub fn compat_match_get(
        &self,
        game: &GameId,
        recipes_digest: &str,
    ) -> Result<Option<CompatMatchRow>> {
        let raw: Option<MatchRaw> = self
            .conn
            .query_row(
                "SELECT fingerprint, recipe_id, recipe_rev, engine, variants, rating, flags,
                        tested_on_build, resolved_at
                 FROM compat_matches WHERE game_id = ?1 AND recipes_digest = ?2",
                params![game.as_str(), recipes_digest],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()?;
        let Some((fp, recipe_id, recipe_rev, engine, variants, rating, flags, tested, at)) = raw
        else {
            return Ok(None);
        };
        Ok(Some(CompatMatchRow {
            game: game.clone(),
            fingerprint: parse("compat_matches.fingerprint", &fp)?,
            recipe_id,
            recipe_rev,
            engine,
            variants: parse("compat_matches.variants", &variants)?,
            rating: rating_of(&rating)
                .ok_or_else(|| StoreError::invalid("compat_matches.rating", rating.clone()))?,
            flags: parse("compat_matches.flags", &flags)?,
            tested_on_build: tested,
            recipes_digest: recipes_digest.to_owned(),
            resolved_at: at,
        }))
    }

    /// Inserts or replaces the row of its game.
    pub fn compat_match_put(&self, row: &CompatMatchRow) -> Result<()> {
        if row.recipe_id.is_some() != row.recipe_rev.is_some() {
            return Err(StoreError::invalid(
                "compat_matches",
                "recipe_id and recipe_rev go together",
            ));
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO compat_matches (game_id, fingerprint, recipe_id, recipe_rev,
                 engine, variants, rating, flags, tested_on_build, recipes_digest, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                row.game.as_str(),
                json("compat_matches.fingerprint", &row.fingerprint)?,
                row.recipe_id,
                row.recipe_rev,
                row.engine,
                json("compat_matches.variants", &row.variants)?,
                row.rating.key(),
                json("compat_matches.flags", &row.flags)?,
                row.tested_on_build,
                row.recipes_digest,
                row.resolved_at,
            ],
        )?;
        Ok(())
    }

    /// The hint of `appid`.
    pub fn compat_hint_get(&self, appid: u32) -> Result<Option<CompatHintRow>> {
        let raw: Option<HintRaw> = self
            .conn
            .query_row(
                "SELECT protondb_tier, protondb_reports, protondb_snapshot, anticheat,
                        anticheat_snapshot, updated_at
                 FROM compat_hints WHERE appid = ?1",
                params![appid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((tier, reports, snapshot, anticheat, ac_snapshot, at)) = raw else {
            return Ok(None);
        };
        let protondb_tier = match tier {
            None => None,
            Some(t) => Some(
                rating_of(&t)
                    .ok_or_else(|| StoreError::invalid("compat_hints.protondb_tier", t))?,
            ),
        };
        Ok(Some(CompatHintRow {
            appid,
            protondb_tier,
            protondb_reports: reports,
            protondb_snapshot: snapshot,
            anticheat,
            anticheat_snapshot: ac_snapshot,
            updated_at: at,
        }))
    }

    /// Inserts or replaces the hint of its app. `untested` is no ProtonDB tier: it is stored as
    /// none.
    pub fn compat_hint_put(&self, row: &CompatHintRow) -> Result<()> {
        let tier = row
            .protondb_tier
            .filter(|t| *t != Rating::Untested)
            .map(Rating::key);
        self.conn.execute(
            "INSERT OR REPLACE INTO compat_hints (appid, protondb_tier, protondb_reports,
                 protondb_snapshot, anticheat, anticheat_snapshot, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.appid,
                tier,
                row.protondb_reports,
                row.protondb_snapshot,
                row.anticheat,
                row.anticheat_snapshot,
                row.updated_at,
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "0123456789abcdef";

    fn row(game: GameId) -> CompatMatchRow {
        CompatMatchRow {
            game,
            fingerprint: BuildFingerprint::default(),
            recipe_id: Some("fallout-shelter".into()),
            recipe_rev: Some(2),
            engine: Some("unity".into()),
            variants: vec![0, 2],
            rating: Rating::Platinum,
            flags: vec![IssueFlag::new("32bit-only").unwrap()],
            tested_on_build: true,
            recipes_digest: DIGEST.into(),
            resolved_at: 1_700_000_000,
        }
    }

    #[test]
    fn a_match_row_round_trips_and_another_recipe_set_is_stale() {
        let db = StateDb::in_memory().unwrap();
        let game = GameId::steam(588430);
        assert!(db.compat_match_get(&game, DIGEST).unwrap().is_none());
        let r = row(game.clone());
        db.compat_match_put(&r).unwrap();
        assert_eq!(db.compat_match_get(&game, DIGEST).unwrap(), Some(r.clone()));
        assert!(
            db.compat_match_get(&game, "fedcba9876543210")
                .unwrap()
                .is_none(),
            "a row of another recipe set is stale"
        );
        // A newer resolve replaces it.
        let none = CompatMatchRow {
            recipe_id: None,
            recipe_rev: None,
            rating: Rating::Untested,
            tested_on_build: false,
            ..r
        };
        db.compat_match_put(&none).unwrap();
        assert_eq!(db.compat_match_get(&game, DIGEST).unwrap(), Some(none));
        let bad = CompatMatchRow {
            recipe_rev: None,
            ..row(game)
        };
        assert!(db.compat_match_put(&bad).is_err());
    }

    #[test]
    fn a_hint_row_round_trips_and_untested_is_no_tier() {
        let db = StateDb::in_memory().unwrap();
        assert!(db.compat_hint_get(588430).unwrap().is_none());
        let h = CompatHintRow {
            appid: 588430,
            protondb_tier: Some(Rating::Gold),
            protondb_reports: 12,
            protondb_snapshot: Some("202611".into()),
            anticheat: Some("unknown".into()),
            anticheat_snapshot: Some("202610".into()),
            updated_at: 1,
        };
        db.compat_hint_put(&h).unwrap();
        assert_eq!(db.compat_hint_get(588430).unwrap(), Some(h.clone()));
        let pending = CompatHintRow {
            protondb_tier: Some(Rating::Untested),
            protondb_snapshot: Some("live".into()),
            ..h
        };
        db.compat_hint_put(&pending).unwrap();
        let back = db.compat_hint_get(588430).unwrap().unwrap();
        assert_eq!(back.protondb_tier, None);
        // The table's checks hold: an anti-cheat label needs its snapshot.
        let bad = CompatHintRow {
            anticheat_snapshot: None,
            ..back
        };
        assert!(db.compat_hint_put(&bad).is_err());
    }

    /// B1: 0070 applies on a root at the int/m3 state (0001–0050, 0100 and 0110 applied), after
    /// those, and a binary that lacks only 0070 still opens the result (one unknown migration is
    /// allowed). Once another M4 migration (0060, 0090) is in the list too, an int/m3 binary sees
    /// two unknown ones and refuses the root (B1, kickoff risk R5).
    #[test]
    fn migration_0070_applies_on_an_int_m3_root() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.sqlite");
        let m3: Vec<(u32, &str, &str)> = crate::db::migrations()
            .iter()
            .copied()
            .filter(|(v, _, _)| *v <= 50 || *v >= 100)
            .collect();
        let (_, rep) = StateDb::open_with(&p, &m3).unwrap();
        assert!(!rep.applied.iter().any(|n| n.starts_with("0070")));
        let (db, rep) = StateDb::open_with(&p, crate::db::migrations()).unwrap();
        assert!(rep.applied.iter().any(|n| n == "0070_protondb"), "{rep:?}");
        db.compat_hint_put(&CompatHintRow {
            appid: 10,
            protondb_tier: None,
            protondb_reports: 0,
            protondb_snapshot: None,
            anticheat: None,
            anticheat_snapshot: None,
            updated_at: 1,
        })
        .unwrap();
        drop(db);
        let without_0070: Vec<(u32, &str, &str)> = crate::db::migrations()
            .iter()
            .copied()
            .filter(|(v, _, _)| *v != 70)
            .collect();
        let (_, rep) = StateDb::open_with(&p, &without_0070).unwrap();
        assert_eq!(rep.unknown, ["0070_protondb"], "{rep:?}");
        if without_0070.len() > m3.len() {
            assert!(
                StateDb::open_with(&p, &m3).is_err(),
                "an int/m3 binary refuses two unknown migrations"
            );
        }
    }
}
