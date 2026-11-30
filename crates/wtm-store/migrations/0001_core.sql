-- 0001_core.sql: Core's tables in state.sqlite (ARCHITECTURE §5, §7.6, §8.1).
--
-- Owner: Core (WP-0.3). wtm-store's migration runner (WP-1.1) applies `NNNN_<domain>.sql` files
-- in file-name order, each inside one transaction, and records them in `schema_migrations`; the
-- connection sets `PRAGMA foreign_keys = ON` and WAL mode (not a migration's job). A merged
-- migration is never edited: add a new file. Readers accept schema N and N-1 (§5 rule 6).
--
-- The index may be lost without harm (§5 rule 1): `wintomac doctor --reindex` rebuilds it from
-- the files on disk, so nothing here is the only copy of user data.

-- Migration bookkeeping. IF NOT EXISTS: the runner may create it before applying 0001.
CREATE TABLE IF NOT EXISTS schema_migrations (
    version    INTEGER PRIMARY KEY,          -- NNNN of the file
    name       TEXT    NOT NULL UNIQUE,      -- '0001_core'
    applied_at INTEGER NOT NULL              -- unix seconds
) STRICT;

-- Small facts about this data root (`created_at`, the catalog revision last seen, …).
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- The jobs journal: every multi-step operation is a journaled job of idempotent steps (§1.4).
-- After a crash of wintomac, rows still `queued`/`running` become `interrupted` (§7.6).
CREATE TABLE jobs (
    id             INTEGER PRIMARY KEY CHECK (id > 0),            -- JobId (u32)
    kind_tag       TEXT    NOT NULL,                              -- JobKindTag (`installArtifact`)
    kind           TEXT    NOT NULL CHECK (json_valid(kind)),     -- JobKind as JSON ({"kind","args"})
    label          TEXT    NOT NULL,
    state_tag      TEXT    NOT NULL CHECK (state_tag IN
                       ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'interrupted')),
    state          TEXT    NOT NULL CHECK (json_valid(state)),    -- JobState as JSON ({"state",…})
    step           INTEGER NOT NULL DEFAULT 0 CHECK (step >= 0),
    steps          INTEGER NOT NULL DEFAULT 0 CHECK (steps >= 0 AND step <= steps),
    estimate_bytes INTEGER CHECK (estimate_bytes IS NULL OR estimate_bytes >= 0),  -- §5 preflight
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL CHECK (updated_at >= created_at)
) STRICT;

-- Startup scans the unfinished jobs only.
CREATE INDEX jobs_unfinished ON jobs (state_tag)
    WHERE state_tag IN ('queued', 'running', 'interrupted');

-- Steps completed so far: "Resume" restarts after the last one (§7.6, §8.1).
CREATE TABLE job_steps (
    job_id       INTEGER NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    step         INTEGER NOT NULL CHECK (step > 0),
    label        TEXT    NOT NULL,
    completed_at INTEGER NOT NULL,
    PRIMARY KEY (job_id, step)
) STRICT, WITHOUT ROWID;

-- Notices raised while no UI was subscribed (`crashedLastRun`, `coreReadOnly`, …), shown once.
CREATE TABLE notices (
    id         INTEGER PRIMARY KEY,
    level      TEXT    NOT NULL CHECK (level IN ('info', 'warning', 'error')),  -- NoticeLevel
    code       TEXT    NOT NULL,                                                -- NoticeCode
    message    TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    seen_at    INTEGER
) STRICT;

CREATE INDEX notices_unseen ON notices (created_at) WHERE seen_at IS NULL;
