-- 0040_sessions.sql: the sessions journal in state.sqlite (ARCHITECTURE §7.4 step 2, §7.6).
--
-- Owner: WP-1.5 (Team Supervisor). wtm-store's runner (WP-1.1) applies it after 0001_core.sql,
-- inside one transaction. A merged migration is never edited: add a new file.
--
-- The supervisor journals a session here before anything spawns (the connection runs
-- `synchronous = FULL`), with what re-adoption after a crash of wintomac needs: the leader pid,
-- its process group and the wineserver pid, each with its start time (pid reuse cannot fool
-- re-adoption), and the process that watches the session (another live wintomac process keeps
-- its own sessions; a dead owner's are re-adopted or closed as `orphaned`).
--
-- `record` is the whole `wtm_supervisor::journal::SessionRecord` as JSON (the prefix and runtime
-- as installed, to rebuild the PrefixEnv); the other columns are its indexed facts. Until
-- WP-1.1's connection lands, the supervisor keeps the same records as one JSON file each under
-- `$DATA/journal/sessions/` (`FileJournal`); a `SqliteJournal` implements the same
-- `SessionJournal` trait at the sync step. Like every index here, the table may be lost without
-- harm (§5 rule 1): the sweeper cleans up by attribution.

CREATE TABLE sessions (
    id              TEXT    PRIMARY KEY CHECK (length(id) = 26),      -- SessionId (ULID)
    state_tag       TEXT    NOT NULL CHECK (state_tag IN
                        ('warming', 'starting', 'waiting_window', 'running', 'stopping', 'exited')),
    record          TEXT    NOT NULL CHECK (json_valid(record)),      -- SessionRecord as JSON
    game            TEXT,                                             -- GameId; NULL for run --exe
    prefix          TEXT    NOT NULL,                                 -- PrefixId
    dir             TEXT    NOT NULL,                                 -- sessions/<game>/<ts>/
    leader_pid      INTEGER CHECK (leader_pid IS NULL OR leader_pid > 0),
    leader_start_us INTEGER CHECK (leader_start_us IS NULL OR leader_start_us >= 0),
    pgid            INTEGER CHECK (pgid IS NULL OR pgid > 0),
    server_pid      INTEGER CHECK (server_pid IS NULL OR server_pid > 0),
    server_start_us INTEGER CHECK (server_start_us IS NULL OR server_start_us >= 0),
    owner_pid       INTEGER NOT NULL CHECK (owner_pid > 0),
    owner_start_us  INTEGER NOT NULL CHECK (owner_start_us >= 0),
    outcome         TEXT    CHECK (outcome IS NULL OR outcome IN
                        ('clean_exit', 'crash', 'no_window', 'hung', 'stopped_by_user',
                         'launcher_handoff', 'needs_launcher', 'steam_not_ready', 'orphaned')),
    started_at_us   INTEGER NOT NULL CHECK (started_at_us >= 0),
    updated_at      INTEGER NOT NULL,                                 -- unix seconds
    -- A pid is journaled only with its start time.
    CHECK ((leader_pid IS NULL) = (leader_start_us IS NULL)),
    CHECK ((server_pid IS NULL) = (server_start_us IS NULL)),
    -- An outcome exactly when the session has ended.
    CHECK ((state_tag = 'exited') = (outcome IS NOT NULL))
) STRICT;

-- Startup (re-adoption) scans the live sessions only.
CREATE INDEX sessions_live ON sessions (state_tag) WHERE state_tag <> 'exited';

-- `sessions` and the per-game retention (last 10 per game, §7.7) read by game and time.
CREATE INDEX sessions_by_game ON sessions (game, started_at_us);
