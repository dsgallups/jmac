-- 0050_compat.sql: the compat index in state.sqlite (ARCHITECTURE §5, §14).
--
-- Owner: Compat (WP-1.6). Applied by wtm-store's migration runner (WP-1.1) after the lower
-- versions, inside one transaction. A merged migration is never edited: add a new file.
--
-- Filesystem first (§5 rule 1): recipes are compiled into the binary (`wtm_compat::compiled()`)
-- and resolution is a pure function, so this table is only an index of its last result per game.
-- It may be lost without harm: the next resolve (or `doctor --reindex`) refills it. It lets the
-- library list a game's rating, flags and "Untested on this build" badge without resolving every
-- game, and a row whose `recipes_digest` differs from the running binary's
-- (`wtm_compat::compiled_digest()`) is stale. Learned results are WP-4.1's (0060_learned.sql).

CREATE TABLE compat_matches (
    game_id         TEXT    PRIMARY KEY,                               -- GameId (`steam:588430`)
    -- The build the row was resolved for: BuildFingerprint as JSON (`{}` when unknown).
    fingerprint     TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(fingerprint)),
    recipe_id       TEXT,                                              -- NULL: no recipe matched
    recipe_rev      INTEGER CHECK (recipe_rev IS NULL OR recipe_rev > 0),
    engine          TEXT,                                              -- the engine profile applied
    variants        TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(variants)),   -- [[variant]] indexes
    rating          TEXT    NOT NULL DEFAULT 'untested' CHECK (rating IN
                        ('platinum', 'gold', 'silver', 'bronze', 'borked', 'untested')),
    flags           TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(flags)),      -- known-issue flags
    -- 1 when a [[tested]] row covers the runtime build, renderer and macOS major of the last
    -- plan (§14 "Staleness"); 0 shows "Untested on this build".
    tested_on_build INTEGER NOT NULL DEFAULT 0 CHECK (tested_on_build IN (0, 1)),
    recipes_digest  TEXT    NOT NULL,                                  -- compiled recipe set it came from
    resolved_at     INTEGER NOT NULL,                                  -- unix seconds
    CHECK ((recipe_id IS NULL) = (recipe_rev IS NULL))
) STRICT;

-- "Which games does this recipe cover?" (a recipe update re-resolves them).
CREATE INDEX compat_matches_recipe ON compat_matches (recipe_id) WHERE recipe_id IS NOT NULL;
