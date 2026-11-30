-- 0010_artifacts.sql: the artifact store's tables in state.sqlite (ARCHITECTURE §5, §8.1, §8.5).
--
-- Owner: Store (WP-1.1). Applied by wtm-store's migration runner after 0001_core.sql. A merged
-- migration is never edited: add a new file.
--
-- Filesystem first (§5 rule 1): every installed artifact is described by its `receipt.toml`, so
-- `artifacts` is an index that `Store::reindex_artifacts` (and `doctor --reindex`) rebuilds from
-- the receipts. `artifact_refs` holds the referents that leave no file of their own behind (a
-- linked export, a pending job, an explicit pin); prefixes and templates are found on disk.

-- One row per installed tree under `artifacts/` (state `broken` after a failed verify).
CREATE TABLE artifacts (
    id           TEXT    NOT NULL,                                   -- ArtifactId
    sha256       TEXT    NOT NULL CHECK (length(sha256) = 64),       -- archive digest
    version      TEXT    NOT NULL,
    kind         TEXT    NOT NULL CHECK (kind IN
                     ('runtime', 'renderer', 'component', 'imported', 'derived')),
    dir          TEXT    NOT NULL UNIQUE,                            -- relative to $DATA
    state        TEXT    NOT NULL CHECK (state IN ('installed', 'broken')),
    size_bytes   INTEGER NOT NULL CHECK (size_bytes >= 0),
    installed_at INTEGER NOT NULL,
    verified_at  INTEGER,
    PRIMARY KEY (id, sha256)
) STRICT, WITHOUT ROWID;

-- Referents that pin an artifact against GC and uninstall (§5 rule 5) and have no marker file.
CREATE TABLE artifact_refs (
    id            TEXT    NOT NULL,
    sha256        TEXT    NOT NULL CHECK (length(sha256) = 64),
    referent_kind TEXT    NOT NULL CHECK (referent_kind IN ('export', 'job', 'pin')),
    referent      TEXT    NOT NULL,
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (id, sha256, referent_kind, referent)
) STRICT, WITHOUT ROWID;

-- Archives kept in downloads/ (the reinstall cache, §5): when each was last needed.
CREATE TABLE archives (
    sha256       TEXT    PRIMARY KEY CHECK (length(sha256) = 64),
    id           TEXT    NOT NULL,
    size_bytes   INTEGER NOT NULL CHECK (size_bytes >= 0),
    source       TEXT    NOT NULL CHECK (source IN ('fetch', 'import-local')),
    added_at     INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL
) STRICT;
