-- 0030_library.sql: the game library and the PE scan results in state.sqlite (ARCHITECTURE §5,
-- §10.1, §12.2).
--
-- Owner: WP-1.3a (Graphics A). The library service (WP-1.3b, `wintomac-core/src/services/
-- library.rs`) reads and writes these tables; wtm-pe produces what `scans` holds. wtm-store's
-- runner (WP-1.1) applies the file in one transaction after 0001 (and 0010, 0020), with
-- `PRAGMA foreign_keys = ON`. A merged migration is never edited: add a new file.
--
-- Model types are stored as their serde JSON (`json_valid`), so a field added to a
-- `#[non_exhaustive]` type needs no migration. The index may be lost without harm (§5 rule 1):
-- Steam games come back from PICS and the `appmanifest_*.acf` files, local games from their
-- prefixes' `wintomac-prefix.toml`, and scans are recomputed from the files.

-- One row per game (`Game`; `GameId` `steam:<appid>` | `local:<uuid>`).
CREATE TABLE games (
    id         TEXT    PRIMARY KEY CHECK (id GLOB '[a-z]*:?*'),
    -- `wtm_model::slug(title)`, fixed when the game was added: shim and prefix names use it.
    slug       TEXT    NOT NULL UNIQUE CHECK (slug <> ''),
    title      TEXT    NOT NULL,
    preference TEXT    NOT NULL CHECK (json_valid(preference)),   -- SourcePreference
    added_at   INTEGER NOT NULL,                                  -- unix seconds
    updated_at INTEGER NOT NULL CHECK (updated_at >= added_at)
) STRICT;

-- Where the library learned about a game (`LibrarySource`), at most one row per kind.
CREATE TABLE game_sources (
    game_id TEXT NOT NULL REFERENCES games (id) ON DELETE CASCADE,
    kind    TEXT NOT NULL CHECK (kind IN ('steam', 'local')),
    source  TEXT NOT NULL CHECK (json_valid(source)),             -- LibrarySource
    PRIMARY KEY (game_id, kind)
) STRICT, WITHOUT ROWID;

-- The platform builds PICS or a scan describes (`GameBuild`), one per platform.
CREATE TABLE game_builds (
    game_id  TEXT NOT NULL REFERENCES games (id) ON DELETE CASCADE,
    platform TEXT NOT NULL CHECK (platform IN ('macos', 'windows', 'linux')),
    build    TEXT NOT NULL CHECK (json_valid(build)),             -- GameBuild
    PRIMARY KEY (game_id, platform)
) STRICT, WITHOUT ROWID;

-- The installed build (`Installation` without its scan, which `scans` holds by fingerprint).
CREATE TABLE installations (
    game_id         TEXT    PRIMARY KEY REFERENCES games (id) ON DELETE CASCADE,
    platform        TEXT    NOT NULL CHECK (platform IN ('macos', 'windows', 'linux')),
    root            TEXT    NOT NULL CHECK (root GLOB '/*'),      -- UnixPath of the install root
    entry           TEXT    NOT NULL CHECK (json_valid(entry)),   -- EntryPoint
    fingerprint     TEXT    NOT NULL CHECK (json_valid(fingerprint)),  -- BuildFingerprint
    fingerprint_key TEXT    NOT NULL CHECK (fingerprint_key <> ''),    -- wtm_pe::fingerprint_key
    updated_at      INTEGER NOT NULL
) STRICT;

CREATE INDEX installations_by_fingerprint ON installations (fingerprint_key);

-- Scan results (§10.1): a build's `ApiProfile`, keyed by its fingerprint, so a rescan of an
-- unchanged build is a lookup and learned results, recipes and stale exports key on the same
-- value. `manifest_only` = the pre-download pass (depot file list + PICS launch config); the full
-- scan replaces it once the build is installed. `scanner` = `wtm_pe::SCAN_VERSION`: a row from an
-- older scanner is stale and rescanned.
CREATE TABLE scans (
    fingerprint_key TEXT    PRIMARY KEY CHECK (fingerprint_key <> ''),
    fingerprint     TEXT    NOT NULL CHECK (json_valid(fingerprint)),  -- BuildFingerprint
    profile         TEXT    NOT NULL CHECK (json_valid(profile)),      -- ApiProfile
    manifest_only   INTEGER NOT NULL CHECK (manifest_only IN (0, 1)),
    -- `wtm_pe::Machine::key()` of the entry (`x64`, `x86`, `arm64`); NULL before download.
    machine         TEXT    CHECK (machine IS NULL OR machine <> ''),
    scanner         INTEGER NOT NULL CHECK (scanner > 0),
    scanned_at      INTEGER NOT NULL
) STRICT;
