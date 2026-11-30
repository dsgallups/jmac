-- 0070_protondb.sql: the compat hints index in state.sqlite (ARCHITECTURE §5, §14).
--
-- Owner: Compat (WP-4.3). Applied by wtm-store's migration runner after the lower versions,
-- inside one transaction. A merged migration is never edited: add a new file.
--
-- Filesystem first (§5 rule 1): the side-cars `compat/protondb-<yyyymm>.json` (ODbL) and
-- `compat/anticheat-<yyyymm>.json` (MIT), and the live ProtonDB cache
-- `compat/protondb-live/<appid>.json` (ETag, 7-day TTL), are the truth. This table is only the
-- per-app hint the library lists, sorts and filters on ("Linux/Proton hint", the anti-cheat
-- label) without opening them; it may be lost without harm, and the next lookup or
-- `doctor --reindex` refills it. A hint is never configuration.

CREATE TABLE compat_hints (
    appid              INTEGER PRIMARY KEY CHECK (appid BETWEEN 1 AND 4294967295),
    -- ProtonDB: the tier, its report count, and where it came from (`yyyymm` of the side-car,
    -- or `live`). NULL tier: ProtonDB knows no tier for the app (or `pending`).
    protondb_tier      TEXT    CHECK (protondb_tier IS NULL OR protondb_tier IN
                           ('platinum', 'gold', 'silver', 'bronze', 'borked')),
    protondb_reports   INTEGER NOT NULL DEFAULT 0 CHECK (protondb_reports >= 0),
    protondb_snapshot  TEXT    CHECK (protondb_snapshot IS NULL OR protondb_snapshot = 'live'
                           OR (length(protondb_snapshot) = 6
                               AND protondb_snapshot NOT GLOB '*[^0-9]*')),
    -- AreWeAntiCheatYet's label (`wtm_compat::anticheat::Support`) and the side-car's `yyyymm`.
    anticheat          TEXT    CHECK (anticheat IS NULL OR anticheat IN
                           ('not-supported', 'wine-proton', 'unknown')),
    anticheat_snapshot TEXT    CHECK (anticheat_snapshot IS NULL
                           OR (length(anticheat_snapshot) = 6
                               AND anticheat_snapshot NOT GLOB '*[^0-9]*')),
    updated_at         INTEGER NOT NULL CHECK (updated_at >= 0),          -- unix seconds
    CHECK ((protondb_tier IS NULL) OR (protondb_snapshot IS NOT NULL)),
    CHECK ((anticheat IS NULL) = (anticheat_snapshot IS NULL))
) STRICT;

-- The library's "kernel anti-cheat" filter.
CREATE INDEX compat_hints_blocked ON compat_hints (appid) WHERE anticheat = 'not-supported';
