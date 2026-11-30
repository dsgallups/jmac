-- 0020_prefix.sql: the template and prefix index in state.sqlite (ARCHITECTURE §5, §9).
--
-- Owner: WP-1.2 (Team Runtime). Applied by wtm-store's migration runner (WP-1.1) after
-- 0001_core.sql, in one transaction. A merged migration is never edited: add a new file.
--
-- Filesystem first (§5 rule 1): every row mirrors a committed directory's marker
-- (`templates/<id>/wintomac-prefix.toml` + `validation.toml`, `prefixes/<id>/wintomac-prefix.toml`),
-- so `wintomac doctor --reindex` rebuilds both tables from disk and losing them costs nothing.
-- The index exists for the library and GC queries ("which prefixes use runtime X", "the prefix
-- of game Y", refcounts of §5 rule 5) without walking every prefix directory.

-- One row per settled template (`tmpl-<rt8>-r<rev>`, §9.1).
CREATE TABLE templates (
    id          TEXT    PRIMARY KEY,                        -- TemplateId
    runtime     TEXT    NOT NULL,                           -- ArtifactId (`runtime/sikarugir-11.0_1`)
    runtime_sha TEXT    NOT NULL CHECK (length(runtime_sha) = 64),
    profile_rev INTEGER NOT NULL CHECK (profile_rev >= 0),
    ready       INTEGER NOT NULL CHECK (ready IN (0, 1)),
    -- The ValidationReport as JSON (the canary results; failed renderers are disabled, §9.1 step 5).
    report      TEXT    NOT NULL CHECK (json_valid(report)),
    dir         TEXT    NOT NULL,
    built_at    INTEGER NOT NULL
) STRICT;

CREATE INDEX templates_runtime ON templates (runtime);

-- One row per committed prefix (game, Steam, export, scratch; §9.2).
CREATE TABLE prefixes (
    id          TEXT    PRIMARY KEY,                        -- PrefixId
    role        TEXT    NOT NULL CHECK (role IN ('game', 'steam-client', 'export', 'scratch')),
    game        TEXT,                                       -- GameId for role 'game'
    runtime     TEXT    NOT NULL,                           -- the runtime it is bound to (pinned, §8.5)
    runtime_sha TEXT    NOT NULL CHECK (length(runtime_sha) = 64),
    template    TEXT    NOT NULL,                           -- the TemplateId it was cloned from
    sync        TEXT    NOT NULL CHECK (sync IN ('msync', 'server')),
    profile_rev INTEGER NOT NULL CHECK (profile_rev >= 0),
    dir         TEXT    NOT NULL,
    created_at  INTEGER NOT NULL,
    CHECK ((role = 'game') = (game IS NOT NULL))
) STRICT;

CREATE UNIQUE INDEX prefixes_game ON prefixes (game) WHERE game IS NOT NULL;
CREATE INDEX prefixes_runtime ON prefixes (runtime);

-- Snapshots of a prefix (§9.5): the newest 3 plus `last-good`.
CREATE TABLE prefix_snapshots (
    prefix      TEXT    NOT NULL REFERENCES prefixes (id) ON DELETE CASCADE,
    id          TEXT    NOT NULL,                           -- `20261101T120000Z` | `last-good`
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (prefix, id)
) STRICT, WITHOUT ROWID;
