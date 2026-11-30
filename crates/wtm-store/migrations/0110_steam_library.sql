-- 0110_steam_library.sql: the Steam library's enrichment and the install state the acf has no
-- field for (ARCHITECTURE §5, §12.2 steps 4–14).
--
-- Owner: Steam (WP-3.1). Applied by wtm-store's migration runner after 0100_steam.sql. A merged
-- migration is never edited: add a new file.
--
-- Never a secret (hard rule 9). Filesystem first (§5 rule 1): the files are the truth and these
-- rows an index of them, rebuilt by `doctor --reindex`:
-- - `steam_store_items` / `steam_art`: `IStoreBrowseService/GetItems` (public store data) and the
--   art cache `cache/art/by-hash/<sha256>.<ext>` + `cache/art/steam-<appid>/<kind>.<ext>`;
-- - `steam_install_state`: `steam/installs/<appid>.json` (the pre-download scan, the Cloud facts,
--   the dependencies stage, the launch entry, an interrupted write).
-- Until the store's typed `StateDb` methods for these tables land (WP-6.1, contract-changes
-- "WP-3.1"), WP-3.1 keeps the same records as those files.

-- Store facts per app (§12.2 step 4: platforms, the Deck category).
CREATE TABLE steam_store_items (
    appid      INTEGER PRIMARY KEY CHECK (appid BETWEEN 1 AND 4294967295),
    name       TEXT,
    -- 'macos,windows,linux' (sorted, comma separated; '' = none listed).
    platforms  TEXT    NOT NULL DEFAULT ''
               CHECK (platforms NOT GLOB '*[^a-z,]*'),
    -- steam_deck_compat_category: 0 unknown, 1 unsupported, 2 playable, 3 verified.
    deck       INTEGER CHECK (deck IS NULL OR deck BETWEEN 0 AND 3),
    -- mac-native | windows | linux-only | unknown (the Mac > Windows > Linux pick, §12.2 step 5).
    class      TEXT    NOT NULL DEFAULT 'unknown'
               CHECK (class IN ('mac-native', 'windows', 'linux-only', 'unknown')),
    fetched_at INTEGER NOT NULL CHECK (fetched_at >= 0)
) STRICT;

-- One cached picture per app and kind.
CREATE TABLE steam_art (
    appid      INTEGER NOT NULL CHECK (appid BETWEEN 1 AND 4294967295),
    kind       TEXT    NOT NULL CHECK (kind IN ('capsule', 'header', 'hero', 'logo', 'icon')),
    url        TEXT    NOT NULL CHECK (url GLOB 'https://*'),
    sha256     TEXT    NOT NULL CHECK (length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    ext        TEXT    NOT NULL CHECK (ext IN ('jpg', 'png', 'webp')),
    fetched_at INTEGER NOT NULL CHECK (fetched_at >= 0),
    PRIMARY KEY (appid, kind)
) STRICT, WITHOUT ROWID;

-- What an install knows beyond `steam_installs` (one row per installed app).
CREATE TABLE steam_install_state (
    appid              INTEGER PRIMARY KEY REFERENCES steam_installs (appid) ON DELETE CASCADE,
    -- The pre-download scan (§10.1): DrmKind::key(), the launcher and anti-cheat labels, the
    -- redistributables (catalog ids and unknown:<path>, comma separated), the routing.
    scan_drm           TEXT,
    scan_launcher      TEXT,
    scan_anticheat     TEXT,
    scan_redists       TEXT    NOT NULL DEFAULT '',
    needs_steam_client INTEGER NOT NULL DEFAULT 0 CHECK (needs_steam_client IN (0, 1)),
    -- PICS ufs (§12.3).
    cloud_enabled      INTEGER NOT NULL DEFAULT 0 CHECK (cloud_enabled IN (0, 1)),
    auto_cloud         INTEGER NOT NULL DEFAULT 0 CHECK (auto_cloud IN (0, 1)),
    -- The dependencies stage (§12.2 step 6): the prefix it ran in, the needs-redist:<name>
    -- flags and the steps to run again (comma separated), or why it has not run yet.
    deps_prefix        TEXT,
    deps_needs         TEXT    NOT NULL DEFAULT '',
    deps_retry         TEXT    NOT NULL DEFAULT '',
    deps_pending       TEXT,
    -- PICS config/launch's Windows entry, relative to the install folder.
    entry              TEXT    CHECK (entry IS NULL OR (entry <> '' AND entry NOT GLOB '/*' AND entry NOT GLOB '*..*')),
    -- A write of the app's files that started and has not finished (install|update|verify):
    -- with the app lock free, it was interrupted and Verify files is offered (§12.2 step 14).
    writing_job        TEXT    CHECK (writing_job IS NULL OR writing_job IN ('install', 'update', 'verify')),
    writing_since      INTEGER CHECK (writing_since IS NULL OR writing_since >= 0),
    CHECK ((writing_job IS NULL) = (writing_since IS NULL))
) STRICT;
