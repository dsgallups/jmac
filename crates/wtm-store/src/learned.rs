//! Learned results in `state.sqlite` (ARCHITECTURE §5, §10.5, §10.6): the accessors over WP-4.1's
//! `0060_learned.sql` (M4 contracts B1, B2).
//!
//! Owner: WP-4.1 (Team Graphics); Core pre-declared the file in M4 Wave 0. The rows are plain
//! column structs: wtm-store depends only on wtm-model and wtm-sys, so the core converts them to
//! and from wtm-plan's learned types (`services::learned`).
//!
//! - **Columns** follow `0060_learned.sql`, with `renderer_digest` in the `learned_results` key
//!   (M4 contracts A5: the import digest of a renderer whose content can change under one id).
//!   "No value" in a key column is `''` in SQL and `None` here; fingerprints are their serde
//!   JSON, enums their serde spellings.
//! - **Outcomes are persisted data**, so they follow `outcome.json`'s convention
//!   (`OutcomeRecord`), never the camelCase IPC shape of `Outcome`: `last_outcome` is
//!   `{"outcome":"crash","exit_code":66,"signature":"…"}` (`Outcome::key()` and its flat data)
//!   and `attempts` a list of `{"chosen":0,"renderer":"dxmt-0.80","outcome":"no_window"}`.
//! - **One unreadable row never hides the others.** Reads decode row by row: a row this build
//!   cannot read (damaged, or a spelling a newer build wrote) is left out and named in
//!   [`Rows::unreadable`]. Learned results may be lost without harm (§5 rule 1), so such a row
//!   costs at most one probation run, and a write of the same key replaces it.
//! - **Reads never migrate** ([`StateDb::open_read`]): `plan`, `game explain` and `game list` open
//!   an existing `state.sqlite` without creating it or applying a migration; a root this build
//!   has not migrated yet has learned nothing. Writes open it with [`StateDb::open`] and change a
//!   game's rows inside one `BEGIN IMMEDIATE` transaction ([`StateDb::learned_transaction`]).

use crate::db::StateDb;
use crate::error::{Result, StoreError};
use rusqlite::{OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use wtm_model::{
    Attempt, Bitness, BuildFingerprint, CanaryId, Digest, GameId, GfxApi, Millis, Outcome,
    RendererId, SignatureId,
};

/// One row of `learned_results`: what the loop learned about one renderer for one game build,
/// runtime and recipe revision (one `LearnKey`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearnedRow {
    pub game: GameId,
    pub fingerprint: BuildFingerprint,
    /// The runtime's archive digest.
    pub runtime_sha256: Digest,
    /// `<recipe id>@<rev>`.
    pub recipe_rev: Option<String>,
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
    /// `LearnKey.renderer_digest` (today only D3DMetal's import digest).
    pub renderer_digest: Option<Digest>,
    pub wins: u32,
    pub failures: u32,
    /// The latest verdict was a win (`last = 'win'`).
    pub last_won: bool,
    /// The outcome of the latest attempt.
    pub last_outcome: Outcome,
    /// The latest win ran with `ROSETTA_ADVERTISE_AVX=1`.
    pub avx: bool,
    /// Unix seconds.
    pub updated_at: i64,
}

/// One row of `learned_attention`: "Needs attention" for one game build, runtime and recipe
/// revision (every step of the chain failed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttentionRow {
    pub game: GameId,
    pub fingerprint: BuildFingerprint,
    pub runtime_sha256: Digest,
    pub recipe_rev: Option<String>,
    pub api: Option<GfxApi>,
    /// The attempts of the loop that gave up, in order.
    pub attempts: Vec<Attempt>,
    /// Unix seconds.
    pub at: i64,
}

/// The key of a canary probe verdict (§10.6): the renderer step's own artifact set on one macOS
/// build (wtm-plan's `ProbeKey`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProbeRowKey {
    pub renderer: RendererId,
    pub vulkan_driver: Option<RendererId>,
    pub api: GfxApi,
    pub bitness: Bitness,
    /// `artifact_set_hash` of the step's own artifacts.
    pub artifacts_sha256: Digest,
    /// `HostFacts.macos_build`.
    pub macos_build: String,
}

/// One row of `learned_probes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRow {
    pub key: ProbeRowKey,
    /// `probe-d3d11tri-dxmt-0.80`.
    pub canary: CanaryId,
    /// `d3d11tri.exe`.
    pub app: String,
    pub passed: bool,
    pub elapsed: Millis,
    /// Unix seconds.
    pub at: i64,
}

/// One row of `learned_routes`: a game that needed the Windows Steam client (WP-3.9's `.route`
/// files, moved into the store).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteRow {
    pub game: GameId,
    pub needs_steam_client: bool,
    /// Unix seconds.
    pub at: i64,
}

/// The readable rows of a learned table, and why any other row could not be read (that row is
/// left out; see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rows<T> {
    pub rows: Vec<T>,
    /// One line per unreadable row: the column and why.
    pub unreadable: Vec<String>,
}

impl<T> Default for Rows<T> {
    fn default() -> Rows<T> {
        Rows {
            rows: Vec::new(),
            unreadable: Vec::new(),
        }
    }
}

impl<T> Rows<T> {
    fn push(&mut self, row: Result<T>) {
        match row {
            Ok(r) => self.rows.push(r),
            Err(e) => self.unreadable.push(e.to_string()),
        }
    }
}

impl StateDb {
    /// Opens an existing `state.sqlite` for reading the learned tables and the settings in `meta`:
    /// never creates the file and never applies a migration (`plan`, `game explain` and `game
    /// list` change nothing on disk). `None` when there is no file. A database with more than one
    /// migration this build does not know is refused `SchemaTooNew`, as [`StateDb::open`] does.
    pub fn open_read(path: &Path) -> Result<Option<StateDb>> {
        if !path.is_file() {
            return Ok(None);
        }
        let conn = rusqlite::Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        let db = StateDb { conn };
        if db.table_exists("schema_migrations")? {
            let known = crate::db::migrations();
            let applied = {
                let mut st = db.conn.prepare("SELECT version FROM schema_migrations")?;
                st.query_map([], |r| r.get::<_, u32>(0))?
                    .collect::<rusqlite::Result<Vec<u32>>>()?
            };
            let unknown = applied
                .iter()
                .filter(|v| !known.iter().any(|(m, _, _)| m == *v))
                .count();
            if unknown > 1 {
                let reads = u32::try_from(known.len()).unwrap_or(u32::MAX);
                return Err(StoreError::SchemaTooNew {
                    what: "state.sqlite".into(),
                    found: reads.saturating_add(u32::try_from(unknown).unwrap_or(u32::MAX)),
                    reads,
                    reads_prev: reads.saturating_sub(1),
                });
            }
        }
        Ok(Some(db))
    }

    fn table_exists(&self, name: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [name],
            |r| r.get(0),
        )?)
    }

    /// Whether `0060_learned.sql` has been applied (a root an M4 build has not written yet has
    /// none of its tables: it has learned nothing).
    pub fn learned_tables(&self) -> Result<bool> {
        self.table_exists("learned_results")
    }

    /// Runs `f` inside one `BEGIN IMMEDIATE` transaction: the write lock is taken before the
    /// first read, so a read-modify-write of a game's learned rows never loses a concurrent
    /// write (the app and the CLI share the file). `f`'s error rolls everything back.
    pub fn learned_transaction<T>(&self, f: impl FnOnce(&StateDb) -> Result<T>) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let out = f(self)?;
        tx.commit()?;
        Ok(out)
    }

    /// Every readable learned result of `game`, in key order.
    pub fn learned_get(&self, game: &GameId) -> Result<Rows<LearnedRow>> {
        let mut st = self.conn.prepare(
            "SELECT game_id, fingerprint, runtime_sha256, recipe_rev, renderer, vulkan_driver,
                    renderer_digest, wins, failures, last, last_outcome, avx, updated_at
             FROM learned_results WHERE game_id = ?1
             ORDER BY fingerprint, runtime_sha256, recipe_rev, renderer, vulkan_driver,
                      renderer_digest",
        )?;
        let raw = st.query_map([game.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, i64>(11)?,
                r.get::<_, i64>(12)?,
            ))
        })?;
        let mut out = Rows::default();
        for row in raw {
            out.push(row.map_err(StoreError::from).and_then(
                |(g, fp, rt, rev, renderer, driver, digest, w, f, last, outcome, avx, at)| {
                    Ok(LearnedRow {
                        game: parse(g, GameId::new, "game_id")?,
                        fingerprint: json_col(&fp, "fingerprint")?,
                        runtime_sha256: digest_col(&rt, "runtime_sha256")?,
                        recipe_rev: opt(rev),
                        renderer: parse(renderer, RendererId::new, "renderer")?,
                        vulkan_driver: opt(driver)
                            .map(|d| parse(d, RendererId::new, "vulkan_driver"))
                            .transpose()?,
                        renderer_digest: opt(digest)
                            .map(|d| digest_col(&d, "renderer_digest"))
                            .transpose()?,
                        wins: count(w),
                        failures: count(f),
                        last_won: last == "win",
                        last_outcome: outcome_col(&outcome, "last_outcome")?,
                        avx: avx != 0,
                        updated_at: at,
                    })
                },
            ));
        }
        Ok(out)
    }

    /// Inserts or replaces the row of its key.
    pub fn learned_put(&self, row: &LearnedRow) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO learned_results (game_id, fingerprint, runtime_sha256,
                 recipe_rev, renderer, vulkan_driver, renderer_digest, wins, failures, last,
                 last_outcome, avx, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                row.game.as_str(),
                json(&row.fingerprint)?,
                row.runtime_sha256.to_hex(),
                row.recipe_rev.as_deref().unwrap_or(""),
                row.renderer.as_str(),
                row.vulkan_driver.as_ref().map_or("", |d| d.as_str()),
                row.renderer_digest.map(|d| d.to_hex()).unwrap_or_default(),
                i64::from(row.wins),
                i64::from(row.failures),
                if row.last_won { "win" } else { "fail" },
                json(&OutcomeCol::of(&row.last_outcome))?,
                i64::from(row.avx),
                row.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Drops the row with `row`'s key (its other columns are ignored).
    pub fn learned_delete(&self, row: &LearnedRow) -> Result<()> {
        self.conn.execute(
            "DELETE FROM learned_results WHERE game_id = ?1 AND fingerprint = ?2
                 AND runtime_sha256 = ?3 AND recipe_rev = ?4 AND renderer = ?5
                 AND vulkan_driver = ?6 AND renderer_digest = ?7",
            params![
                row.game.as_str(),
                json(&row.fingerprint)?,
                row.runtime_sha256.to_hex(),
                row.recipe_rev.as_deref().unwrap_or(""),
                row.renderer.as_str(),
                row.vulkan_driver.as_ref().map_or("", |d| d.as_str()),
                row.renderer_digest.map(|d| d.to_hex()).unwrap_or_default(),
            ],
        )?;
        Ok(())
    }

    /// Drops every learned result of `game` and returns how many there were (`game
    /// reset-learned`).
    pub fn learned_forget(&self, game: &GameId) -> Result<u32> {
        let n = self.conn.execute(
            "DELETE FROM learned_results WHERE game_id = ?1",
            [game.as_str()],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// The readable attention rows of `game`.
    pub fn attention_get(&self, game: &GameId) -> Result<Rows<AttentionRow>> {
        let mut st = self.conn.prepare(
            "SELECT game_id, fingerprint, runtime_sha256, recipe_rev, api, attempts, at
             FROM learned_attention WHERE game_id = ?1
             ORDER BY fingerprint, runtime_sha256, recipe_rev",
        )?;
        let raw = st.query_map([game.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })?;
        let mut out = Rows::default();
        for row in raw {
            out.push(row.map_err(StoreError::from).and_then(
                |(g, fp, rt, rev, api, attempts, at)| {
                    Ok(AttentionRow {
                        game: parse(g, GameId::new, "game_id")?,
                        fingerprint: json_col(&fp, "fingerprint")?,
                        runtime_sha256: digest_col(&rt, "runtime_sha256")?,
                        recipe_rev: opt(rev),
                        api: api.map(|a| tag_col(&a, "api")).transpose()?,
                        attempts: attempts_col(&attempts)?,
                        at,
                    })
                },
            ));
        }
        Ok(out)
    }

    /// Inserts or replaces the row of its build.
    pub fn attention_put(&self, row: &AttentionRow) -> Result<()> {
        let attempts: Vec<AttemptCol> = row.attempts.iter().map(AttemptCol::of).collect();
        self.conn.execute(
            "INSERT OR REPLACE INTO learned_attention (game_id, fingerprint, runtime_sha256,
                 recipe_rev, api, attempts, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.game.as_str(),
                json(&row.fingerprint)?,
                row.runtime_sha256.to_hex(),
                row.recipe_rev.as_deref().unwrap_or(""),
                row.api.map(tag).transpose()?,
                json(&attempts)?,
                row.at,
            ],
        )?;
        Ok(())
    }

    /// Drops the attention row of `row`'s build (its other columns are ignored).
    pub fn attention_delete(&self, row: &AttentionRow) -> Result<()> {
        self.conn.execute(
            "DELETE FROM learned_attention WHERE game_id = ?1 AND fingerprint = ?2
                 AND runtime_sha256 = ?3 AND recipe_rev = ?4",
            params![
                row.game.as_str(),
                json(&row.fingerprint)?,
                row.runtime_sha256.to_hex(),
                row.recipe_rev.as_deref().unwrap_or(""),
            ],
        )?;
        Ok(())
    }

    /// Drops the attention rows of `game` and returns how many there were.
    pub fn attention_forget(&self, game: &GameId) -> Result<u32> {
        let n = self.conn.execute(
            "DELETE FROM learned_attention WHERE game_id = ?1",
            [game.as_str()],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Every readable probe verdict of this Mac, in key order.
    pub fn probes_all(&self) -> Result<Rows<ProbeRow>> {
        self.probes_where("1 = 1", &[])
    }

    /// The verdict recorded for `key` (`None` too when its row cannot be read).
    pub fn probe_get(&self, key: &ProbeRowKey) -> Result<Option<ProbeRow>> {
        let k = probe_key_cols(key)?;
        let found = self.probes_where(
            "renderer = ?1 AND vulkan_driver = ?2 AND api = ?3 AND bitness = ?4
             AND artifacts_sha256 = ?5 AND macos_build = ?6",
            &[&k.0, &k.1, &k.2, &k.3, &k.4, &k.5],
        )?;
        Ok(found.rows.into_iter().next())
    }

    fn probes_where(&self, cond: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Rows<ProbeRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT renderer, vulkan_driver, api, bitness, artifacts_sha256, macos_build, canary,
                    app, passed, elapsed_ms, at
             FROM learned_probes WHERE {cond}
             ORDER BY renderer, vulkan_driver, api, bitness, artifacts_sha256, macos_build"
        ))?;
        let raw = st.query_map(args, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, i64>(10)?,
            ))
        })?;
        let mut out = Rows::default();
        for row in raw {
            out.push(row.map_err(StoreError::from).and_then(
                |(
                    renderer,
                    driver,
                    api,
                    bitness,
                    artifacts,
                    build,
                    canary,
                    app,
                    passed,
                    ms,
                    at,
                )| {
                    Ok(ProbeRow {
                        key: ProbeRowKey {
                            renderer: parse(renderer, RendererId::new, "renderer")?,
                            vulkan_driver: opt(driver)
                                .map(|d| parse(d, RendererId::new, "vulkan_driver"))
                                .transpose()?,
                            api: tag_col(&api, "api")?,
                            bitness: tag_col(&bitness, "bitness")?,
                            artifacts_sha256: digest_col(&artifacts, "artifacts_sha256")?,
                            macos_build: build,
                        },
                        canary: parse(canary, CanaryId::new, "canary")?,
                        app,
                        passed: passed != 0,
                        elapsed: Millis(u64::try_from(ms).unwrap_or(0)),
                        at,
                    })
                },
            ));
        }
        Ok(out)
    }

    /// Inserts or replaces the verdict of its key.
    pub fn probe_put(&self, row: &ProbeRow) -> Result<()> {
        let k = probe_key_cols(&row.key)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO learned_probes (renderer, vulkan_driver, api, bitness,
                 artifacts_sha256, macos_build, canary, app, passed, elapsed_ms, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                k.0,
                k.1,
                k.2,
                k.3,
                k.4,
                k.5,
                row.canary.as_str(),
                row.app,
                i64::from(row.passed),
                i64::try_from(row.elapsed.0).unwrap_or(i64::MAX),
                row.at,
            ],
        )?;
        Ok(())
    }

    /// The learned route of `game`.
    pub fn route_get(&self, game: &GameId) -> Result<Option<RouteRow>> {
        let raw = self
            .conn
            .query_row(
                "SELECT needs_steam_client, at FROM learned_routes WHERE game_id = ?1",
                [game.as_str()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        Ok(raw.map(|(needs, at)| RouteRow {
            game: game.clone(),
            needs_steam_client: needs != 0,
            at,
        }))
    }

    /// Inserts or replaces the route of its game.
    pub fn route_put(&self, row: &RouteRow) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO learned_routes (game_id, needs_steam_client, at)
             VALUES (?1, ?2, ?3)",
            params![row.game.as_str(), i64::from(row.needs_steam_client), row.at],
        )?;
        Ok(())
    }

    /// Drops the route of `game` and returns how many rows there were.
    pub fn route_forget(&self, game: &GameId) -> Result<u32> {
        let n = self.conn.execute(
            "DELETE FROM learned_routes WHERE game_id = ?1",
            [game.as_str()],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }
}

/// An outcome as `last_outcome` and `attempts` store it: `outcome.json`'s `outcome` key
/// (`Outcome::key()`) and its flat data (see the module docs). Unknown keys are ignored, so a
/// newer build may add data; an unknown `outcome` makes the row unreadable.
#[derive(Debug, Serialize, Deserialize)]
struct OutcomeCol {
    outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<SignatureId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launcher: Option<String>,
}

impl OutcomeCol {
    fn of(o: &Outcome) -> OutcomeCol {
        let (signature, launcher) = match o {
            Outcome::Crash { signature, .. } => (signature.clone(), None),
            Outcome::NeedsLauncher { launcher } => (None, Some(launcher.clone())),
            _ => (None, None),
        };
        OutcomeCol {
            outcome: o.key().to_owned(),
            exit_code: o.exit_code(),
            signature,
            launcher,
        }
    }

    fn outcome(self, column: &str) -> Result<Outcome> {
        let key = self.outcome.clone();
        Outcome::from_keys(&key, self.exit_code, self.signature, self.launcher)
            .ok_or_else(|| corrupt(column, format!("unknown outcome `{key}` or missing data")))
    }
}

/// One attempt as `attempts` stores it.
#[derive(Debug, Serialize, Deserialize)]
struct AttemptCol {
    chosen: u8,
    renderer: RendererId,
    #[serde(flatten)]
    outcome: OutcomeCol,
}

impl AttemptCol {
    fn of(a: &Attempt) -> AttemptCol {
        AttemptCol {
            chosen: a.chosen,
            renderer: a.renderer.clone(),
            outcome: OutcomeCol::of(&a.outcome),
        }
    }
}

fn outcome_col(text: &str, column: &str) -> Result<Outcome> {
    json_col::<OutcomeCol>(text, column)?.outcome(column)
}

fn attempts_col(text: &str) -> Result<Vec<Attempt>> {
    json_col::<Vec<AttemptCol>>(text, "attempts")?
        .into_iter()
        .map(|a| {
            Ok(Attempt {
                chosen: a.chosen,
                renderer: a.renderer,
                outcome: a.outcome.outcome("attempts")?,
            })
        })
        .collect()
}

/// The key columns of a probe: renderer, driver (`''` none), api, bitness, artifacts, build.
fn probe_key_cols(k: &ProbeRowKey) -> Result<(String, String, String, String, String, String)> {
    Ok((
        k.renderer.as_str().to_owned(),
        k.vulkan_driver
            .as_ref()
            .map_or_else(String::new, |d| d.as_str().to_owned()),
        tag(k.api)?,
        tag(k.bitness)?,
        k.artifacts_sha256.to_hex(),
        k.macos_build.clone(),
    ))
}

fn corrupt(column: &str, why: impl std::fmt::Display) -> StoreError {
    StoreError::corrupt("state.sqlite", format!("learned row: {column}: {why}"))
}

fn json<T: serde::Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| StoreError::invalid("learned JSON", e.to_string()))
}

fn json_col<T: serde::de::DeserializeOwned>(text: &str, column: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|e| corrupt(column, e))
}

/// An enum's serde spelling (`d3d11`, `x64`), as the CHECK constraints name them.
fn tag<T: serde::Serialize>(v: T) -> Result<String> {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        Ok(other) => Err(StoreError::invalid("learned tag", other.to_string())),
        Err(e) => Err(StoreError::invalid("learned tag", e.to_string())),
    }
}

fn tag_col<T: serde::de::DeserializeOwned>(text: &str, column: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .map_err(|e| corrupt(column, e))
}

fn digest_col(text: &str, column: &str) -> Result<Digest> {
    Digest::parse_hex(text).map_err(|e| corrupt(column, e))
}

fn parse<T, E: std::fmt::Display>(
    text: String,
    f: impl FnOnce(String) -> std::result::Result<T, E>,
    column: &str,
) -> Result<T> {
    f(text).map_err(|e| corrupt(column, e))
}

/// `''` → `None`.
fn opt(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

fn count(n: i64) -> u32 {
    u32::try_from(n).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    //! The learned tables of `0060_learned.sql` through their accessors (M4 contracts B1, B2).

    use super::*;
    use crate::db::migrations;

    fn game() -> GameId {
        GameId::steam(588430)
    }

    fn rid(s: &str) -> RendererId {
        RendererId::new(s).unwrap()
    }

    fn row(renderer: &str, digest: Option<Digest>) -> LearnedRow {
        LearnedRow {
            game: game(),
            fingerprint: BuildFingerprint {
                steam_buildid: Some(42),
                exe_sha256: None,
                pe_stamp: None,
            },
            runtime_sha256: Digest([2; 32]),
            recipe_rev: Some("fallout-shelter@1".into()),
            renderer: rid(renderer),
            vulkan_driver: None,
            renderer_digest: digest,
            wins: 1,
            failures: 0,
            last_won: true,
            last_outcome: Outcome::StoppedByUser,
            avx: false,
            updated_at: 10,
        }
    }

    fn probe_key() -> ProbeRowKey {
        ProbeRowKey {
            renderer: rid("dxmt-0.80"),
            vulkan_driver: None,
            api: GfxApi::D3d11,
            bitness: Bitness::X64,
            artifacts_sha256: Digest([1; 32]),
            macos_build: "25G83".into(),
        }
    }

    fn attention() -> AttentionRow {
        AttentionRow {
            game: game(),
            fingerprint: BuildFingerprint::default(),
            runtime_sha256: Digest([2; 32]),
            recipe_rev: None,
            api: Some(GfxApi::D3d11),
            attempts: vec![Attempt {
                chosen: 0,
                renderer: rid("dxmt-0.80"),
                outcome: Outcome::NoWindow,
            }],
            at: 5,
        }
    }

    #[test]
    fn learned_results_round_trip_and_the_import_digest_is_part_of_the_key() {
        let db = StateDb::in_memory().unwrap();
        assert_eq!(db.learned_get(&game()).unwrap(), Rows::default());
        let mut dxmt = row("dxmt-0.80", None);
        db.learned_put(&dxmt).unwrap();
        // A failure later replaces the row of the same key.
        dxmt.failures = 1;
        dxmt.last_won = false;
        dxmt.last_outcome = Outcome::Crash {
            code: 5,
            signature: Some(SignatureId::new("dxmt-device-error").unwrap()),
        };
        dxmt.updated_at = 11;
        db.learned_put(&dxmt).unwrap();
        // D3DMetal under two imports: two rows (M4 contracts A5).
        let m30 = row("d3dmetal", Some(Digest([3; 32])));
        let mut m40 = row("d3dmetal", Some(Digest([4; 32])));
        m40.vulkan_driver = Some(rid("moltenvk-1.4.2"));
        m40.avx = true;
        db.learned_put(&m30).unwrap();
        db.learned_put(&m40).unwrap();
        let got = db.learned_get(&game()).unwrap();
        assert!(got.unreadable.is_empty(), "{got:?}");
        assert_eq!(got.rows.len(), 3, "{got:?}");
        assert!(got.rows.contains(&dxmt));
        assert!(got.rows.contains(&m30));
        assert!(got.rows.contains(&m40));
        assert!(db.learned_get(&GameId::steam(630)).unwrap().rows.is_empty());
        // A delete takes one key only.
        db.learned_delete(&m30).unwrap();
        assert_eq!(db.learned_get(&game()).unwrap().rows.len(), 2);
        assert_eq!(db.learned_forget(&game()).unwrap(), 2);
        assert!(db.learned_get(&game()).unwrap().rows.is_empty());
    }

    /// Outcomes are persisted data: `outcome.json`'s flat spellings, never the IPC shape.
    #[test]
    fn outcomes_and_attempts_are_stored_flat_with_the_outcome_json_keys() {
        let db = StateDb::in_memory().unwrap();
        let mut r = row("dxmt-0.80", None);
        r.last_outcome = Outcome::Crash {
            code: 66,
            signature: Some(SignatureId::new("dxmt-device-error").unwrap()),
        };
        db.learned_put(&r).unwrap();
        let mut a = attention();
        a.attempts.push(Attempt {
            chosen: 1,
            renderer: rid("dxvk-macos-1.10.3"),
            outcome: Outcome::NeedsLauncher {
                launcher: "ea".into(),
            },
        });
        db.attention_put(&a).unwrap();
        let text: (String, String) = db
            .conn
            .query_row(
                "SELECT r.last_outcome, a.attempts FROM learned_results r, learned_attention a",
                [],
                |x| Ok((x.get(0)?, x.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            text.0,
            r#"{"outcome":"crash","exit_code":66,"signature":"dxmt-device-error"}"#
        );
        assert_eq!(
            text.1,
            concat!(
                r#"[{"chosen":0,"renderer":"dxmt-0.80","outcome":"no_window"},"#,
                r#"{"chosen":1,"renderer":"dxvk-macos-1.10.3","outcome":"needs_launcher","launcher":"ea"}]"#
            )
        );
        assert_eq!(db.learned_get(&game()).unwrap().rows, vec![r]);
        assert_eq!(db.attention_get(&game()).unwrap().rows, vec![a]);
    }

    /// One row this build cannot read (a newer build's outcome, damage) is left out and named;
    /// the rows beside it still count, and a write of its key replaces it.
    #[test]
    fn an_unreadable_row_never_hides_the_others() {
        let db = StateDb::in_memory().unwrap();
        let dxmt = row("dxmt-0.80", None);
        let dxvk = row("dxvk-macos-1.10.3", None);
        db.learned_put(&dxmt).unwrap();
        db.learned_put(&dxvk).unwrap();
        db.conn
            .execute(
                "UPDATE learned_results SET last_outcome = '{\"outcome\":\"some_future_outcome\"}'
                 WHERE renderer = 'dxmt-0.80'",
                [],
            )
            .unwrap();
        let got = db.learned_get(&game()).unwrap();
        assert_eq!(got.rows, vec![dxvk.clone()]);
        assert_eq!(got.unreadable.len(), 1, "{got:?}");
        assert!(got.unreadable[0].contains("some_future_outcome"), "{got:?}");
        db.learned_put(&dxmt).unwrap();
        let got = db.learned_get(&game()).unwrap();
        assert_eq!((got.rows.len(), got.unreadable.len()), (2, 0));

        db.attention_put(&attention()).unwrap();
        db.conn
            .execute(
                "UPDATE learned_attention SET attempts = '[{\"chosen\":0}]'",
                [],
            )
            .unwrap();
        let att = db.attention_get(&game()).unwrap();
        assert!(att.rows.is_empty() && att.unreadable.len() == 1, "{att:?}");

        let p = ProbeRow {
            key: probe_key(),
            canary: CanaryId::new("probe-d3d11tri-dxmt-0.80").unwrap(),
            app: "d3d11tri.exe".into(),
            passed: false,
            elapsed: Millis(900),
            at: 1,
        };
        db.probe_put(&p).unwrap();
        db.probe_put(&ProbeRow {
            key: ProbeRowKey {
                renderer: rid("dxvk-macos-1.10.3"),
                ..probe_key()
            },
            ..p.clone()
        })
        .unwrap();
        db.conn
            .execute(
                "UPDATE learned_probes SET canary = 'Not An Id' WHERE renderer = 'dxmt-0.80'",
                [],
            )
            .unwrap();
        let all = db.probes_all().unwrap();
        assert_eq!((all.rows.len(), all.unreadable.len()), (1, 1), "{all:?}");
        assert_eq!(db.probe_get(&probe_key()).unwrap(), None);
    }

    #[test]
    fn attention_routes_and_probes_round_trip() {
        let db = StateDb::in_memory().unwrap();
        let att = attention();
        db.attention_put(&att).unwrap();
        db.attention_put(&AttentionRow {
            at: 6,
            ..att.clone()
        })
        .unwrap();
        assert_eq!(
            db.attention_get(&game()).unwrap().rows,
            vec![AttentionRow {
                at: 6,
                ..att.clone()
            }]
        );
        db.attention_delete(&att).unwrap();
        assert!(db.attention_get(&game()).unwrap().rows.is_empty());
        db.attention_put(&att).unwrap();
        assert_eq!(db.attention_forget(&game()).unwrap(), 1);
        assert_eq!(db.attention_forget(&game()).unwrap(), 0);

        assert!(db.route_get(&game()).unwrap().is_none());
        let route = RouteRow {
            game: game(),
            needs_steam_client: true,
            at: 7,
        };
        db.route_put(&route).unwrap();
        assert_eq!(db.route_get(&game()).unwrap(), Some(route));
        assert_eq!(db.route_forget(&game()).unwrap(), 1);
        assert!(db.route_get(&game()).unwrap().is_none());

        assert!(db.probe_get(&probe_key()).unwrap().is_none());
        let mut p = ProbeRow {
            key: probe_key(),
            canary: CanaryId::new("probe-d3d11tri-dxmt-0.80").unwrap(),
            app: "d3d11tri.exe".into(),
            passed: false,
            elapsed: Millis(900),
            at: 1,
        };
        db.probe_put(&p).unwrap();
        p.passed = true;
        p.at = 2;
        db.probe_put(&p).unwrap();
        let other = ProbeRowKey {
            macos_build: "25G100".into(),
            ..probe_key()
        };
        assert!(db.probe_get(&other).unwrap().is_none());
        assert_eq!(db.probe_get(&probe_key()).unwrap(), Some(p.clone()));
        assert_eq!(db.probes_all().unwrap().rows, vec![p]);
    }

    /// A transaction's error rolls back every write it made.
    #[test]
    fn a_failed_transaction_writes_nothing() {
        let db = StateDb::in_memory().unwrap();
        let e = db
            .learned_transaction(|db| {
                db.learned_put(&row("dxmt-0.80", None))?;
                Err::<(), _>(StoreError::invalid("test", "stop"))
            })
            .unwrap_err();
        assert!(e.to_string().contains("stop"), "{e}");
        assert!(db.learned_get(&game()).unwrap().rows.is_empty());
        db.learned_transaction(|db| db.learned_put(&row("dxmt-0.80", None)))
            .unwrap();
        assert_eq!(db.learned_get(&game()).unwrap().rows.len(), 1);
    }

    /// B1's ordering rule: a root at the int/m3 state (0001–0050, 0100 and 0110 applied) takes
    /// 0060 after them, and its tables work. Before that, a read neither migrates it nor finds
    /// learned tables.
    #[test]
    fn a_root_at_the_m3_state_takes_0060_after_0100_and_0110() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        assert!(StateDb::open_read(&path).unwrap().is_none());
        assert!(!path.exists(), "a read never creates state.sqlite");
        let all = migrations();
        let m3: Vec<_> = all
            .iter()
            .copied()
            .filter(|(v, _, _)| *v <= 50 || *v >= 100)
            .collect();
        let (db, _) = StateDb::open_with(&path, &m3).unwrap();
        assert!(
            !db.applied_migrations()
                .unwrap()
                .contains(&"0060_learned".to_owned())
        );
        drop(db);
        let read = StateDb::open_read(&path).unwrap().unwrap();
        assert!(!read.learned_tables().unwrap());
        assert!(
            !read
                .applied_migrations()
                .unwrap()
                .contains(&"0060_learned".to_owned()),
            "a read applies nothing"
        );
        drop(read);
        let (db, report) = StateDb::open_with(&path, all).unwrap();
        assert!(
            report.applied.contains(&"0060_learned".to_owned()),
            "{report:?}"
        );
        assert!(db.learned_tables().unwrap());
        db.learned_put(&row("dxvk-macos-1.10.3", None)).unwrap();
        assert_eq!(db.learned_get(&game()).unwrap().rows.len(), 1);
        let read = StateDb::open_read(&path).unwrap().unwrap();
        assert_eq!(read.learned_get(&game()).unwrap().rows.len(), 1);
    }

    /// A reader refuses a database with two migrations it does not know, as `open` does.
    #[test]
    fn a_read_refuses_a_schema_two_migrations_newer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        drop(StateDb::open(&path).unwrap());
        let db = StateDb::open_read(&path).unwrap().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO schema_migrations VALUES (9998, '9998_a', 1);
                 INSERT INTO schema_migrations VALUES (9999, '9999_b', 1);",
            )
            .unwrap();
        drop(db);
        assert!(matches!(
            StateDb::open_read(&path),
            Err(StoreError::SchemaTooNew { .. })
        ));
    }

    /// The CHECK constraints refuse what the model never writes.
    #[test]
    fn the_tables_refuse_malformed_rows() {
        let db = StateDb::in_memory().unwrap();
        let bad = [
            "INSERT INTO learned_results (game_id, runtime_sha256, renderer, last, last_outcome,
                updated_at, wins) VALUES ('steam:1', 'ab', 'dxmt-0.80', 'win', '\"x\"', 1, 1)",
            "INSERT INTO learned_results (game_id, runtime_sha256, renderer, renderer_digest, last,
                last_outcome, updated_at, wins) VALUES ('steam:1', printf('%064d', 0), 'd3dmetal',
                'abc', 'win', '\"x\"', 1, 1)",
            "INSERT INTO learned_results (game_id, runtime_sha256, renderer, last, last_outcome,
                updated_at) VALUES ('steam:1', printf('%064d', 0), 'dxmt-0.80', 'win', '\"x\"', 1)",
            "INSERT INTO learned_probes (renderer, api, bitness, artifacts_sha256, macos_build,
                canary, app, passed, elapsed_ms, at) VALUES ('dxmt-0.80', 'd3d13', 'x64',
                printf('%064d', 0), '25G83', 'p', 'a', 1, 1, 1)",
        ];
        for sql in bad {
            assert!(db.conn.execute(sql, []).is_err(), "{sql}");
        }
    }
}
