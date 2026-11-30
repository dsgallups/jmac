-- 0090_storage.sql: storage accounting in state.sqlite (ARCHITECTURE §5 "Storage").
--
-- Owner: Store (WP-4.10; M4 contracts B1, B2). Applied by wtm-store's migration runner. A merged
-- migration is never edited: add a new file. It references no 0100/0110 table: a fresh root
-- applies it before them, an existing root after.
--
-- Both tables may be lost without harm (§5 rule 1): the sizes are measured again by the next
-- `storage report`, and the purge log is a history only.

-- The last measured size of each item of the storage report, so a walk that runs out of time
-- (a huge prefix, a slow external disk) still shows the last full figure.
CREATE TABLE storage_sizes (
    item        TEXT    PRIMARY KEY,                                -- `artifacts`, `game:steam:588430/prefix`, …
    bytes       INTEGER NOT NULL CHECK (bytes >= 0),
    files       INTEGER NOT NULL DEFAULT 0 CHECK (files >= 0),
    complete    INTEGER NOT NULL DEFAULT 1 CHECK (complete IN (0, 1)), -- 0: the walk was cut short
    measured_at INTEGER NOT NULL                                     -- unix seconds
) STRICT;

-- Every purge and every eviction of kept archives before a refused job (`evict`).
CREATE TABLE purge_log (
    id      INTEGER PRIMARY KEY,
    what    TEXT    NOT NULL CHECK (what IN ('archives', 'snapshots', 'caches', 'logs', 'evict')),
    removed INTEGER NOT NULL CHECK (removed >= 0),
    freed   INTEGER NOT NULL CHECK (freed >= 0),                     -- bytes
    at      INTEGER NOT NULL                                         -- unix seconds
) STRICT;

CREATE INDEX purge_log_at ON purge_log (at);
