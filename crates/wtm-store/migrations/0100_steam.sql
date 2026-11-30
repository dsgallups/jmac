-- 0100_steam.sql: the Steam web side's tables in state.sqlite (ARCHITECTURE §5, §12.1–§12.2).
--
-- Owner: Steam (WP-1.8a). Applied by wtm-store's migration runner (WP-1.1) after the lower
-- numbers. A merged migration is never edited: add a new file.
--
-- Never a secret: the refresh token lives only in the Keychain (hard rule 9) and the login name
-- is never stored. Filesystem first (§5 rule 1): `appmanifest_<id>.acf` files are the truth about
-- installs and `steam/account.json` about the account; these tables are an index that
-- `doctor --reindex` rebuilds from them, plus caches (owned games, PICS) that may be lost.
-- Until WP-1.1's runner is on the branch, WP-1.8a keeps the same records as files
-- (`steam/account.json`, `steam/accounts/<acct8>/library.json`).

-- The signed-in account (v1: one account, §12.1 "Non-goals").
CREATE TABLE steam_accounts (
    steam_id     TEXT    PRIMARY KEY
                 CHECK (length(steam_id) BETWEEN 1 AND 20 AND steam_id NOT GLOB '*[^0-9]*'),
    acct8        TEXT    NOT NULL UNIQUE CHECK (length(acct8) = 8),   -- sha256(steam_id)[..8]
    persona      TEXT,                                                -- the public display name
    signed_in_at INTEGER NOT NULL CHECK (signed_in_at >= 0)
) STRICT;

-- The owned-games cache (§12.2 step 3: usable offline).
CREATE TABLE steam_owned_apps (
    steam_id         TEXT    NOT NULL REFERENCES steam_accounts (steam_id) ON DELETE CASCADE,
    appid            INTEGER NOT NULL CHECK (appid BETWEEN 1 AND 4294967295),
    name             TEXT    NOT NULL,
    playtime_minutes INTEGER NOT NULL DEFAULT 0 CHECK (playtime_minutes >= 0),
    last_played      INTEGER CHECK (last_played IS NULL OR last_played > 0),   -- unix seconds
    refreshed_at     INTEGER NOT NULL,
    PRIMARY KEY (steam_id, appid)
) STRICT, WITHOUT ROWID;

-- PICS app info (§12.2 step 4), the text VDF as PICS sent it plus the columns queries need.
CREATE TABLE steam_app_info (
    appid         INTEGER PRIMARY KEY CHECK (appid BETWEEN 1 AND 4294967295),
    change_number INTEGER CHECK (change_number IS NULL OR change_number >= 0),
    name          TEXT,
    oslist        TEXT    NOT NULL DEFAULT '',          -- 'macos,windows'
    installdir    TEXT,
    buildid       INTEGER CHECK (buildid IS NULL OR buildid >= 0),   -- public branch
    auto_cloud    INTEGER NOT NULL DEFAULT 0 CHECK (auto_cloud IN (0, 1)),   -- §12.3 ViaApplaunch
    vdf           TEXT    NOT NULL,
    fetched_at    INTEGER NOT NULL
) STRICT;

-- One row per installed app (the acf is the truth; §12.2 steps 7 and 11).
CREATE TABLE steam_installs (
    appid          INTEGER PRIMARY KEY CHECK (appid BETWEEN 1 AND 4294967295),
    steamapps      TEXT    NOT NULL,     -- the library folder's steamapps/, relative to $DATA or absolute
    installdir     TEXT    NOT NULL CHECK (installdir <> '' AND installdir NOT GLOB '*/*' AND installdir <> '..'),
    buildid        INTEGER NOT NULL DEFAULT 0 CHECK (buildid >= 0),
    -- Update ownership: the downloader that installed a game owns its updates (§12.2 step 11).
    downloader     TEXT    NOT NULL CHECK (downloader IN ('steamroom', 'depotdownloader', 'client')),
    state          TEXT    NOT NULL CHECK (state IN ('installed', 'updating', 'absent')),
    language       TEXT    NOT NULL DEFAULT 'english',
    branch         TEXT,                 -- NULL = public
    size_bytes     INTEGER NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    installed_at   INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL CHECK (updated_at >= installed_at)
) STRICT;

-- The acf's InstalledDepots, for delta updates and `SteamVerify` (§12.2 step 14).
CREATE TABLE steam_installed_depots (
    appid      INTEGER NOT NULL REFERENCES steam_installs (appid) ON DELETE CASCADE,
    depot      INTEGER NOT NULL CHECK (depot BETWEEN 1 AND 4294967295),
    manifest   TEXT    NOT NULL CHECK (manifest <> '' AND manifest NOT GLOB '*[^0-9]*'),   -- a u64 gid
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    dlcappid   INTEGER CHECK (dlcappid IS NULL OR dlcappid > 0),
    PRIMARY KEY (appid, depot)
) STRICT, WITHOUT ROWID;
