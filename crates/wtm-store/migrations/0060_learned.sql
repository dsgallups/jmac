-- 0060_learned.sql: learned results in state.sqlite (ARCHITECTURE §5, §10.5, §10.6).
--
-- Owner: Graphics (WP-4.1; M4 contracts B1, B2). Applied by wtm-store's migration runner after
-- the lower versions, inside one transaction; on a root made before M4 it is applied after 0100
-- and 0110, so it references no table of theirs. A merged migration is never edited: add a new
-- file.
--
-- Learned results stay local (§14: no telemetry) and may be lost without harm (§5 rule 1): the
-- self-healing loop learns them again, at the cost of one probation run per game build. The rows
-- mirror `wtm_plan::learn` (the pure model the core persists through `wtm_store::learned`). Text
-- columns hold the model's own spellings: ids as written in the catalog, fingerprints as their
-- serde JSON, and outcomes as persisted data, flat with outcome.json's keys (never the IPC shape):
-- {"outcome":"crash","exit_code":66,"signature":"..."}; attempts a list of those with "chosen" and
-- "renderer". A row a build cannot read is left out of its reads, never the whole table. "No value"
-- is '' (not NULL) in key columns, so the primary keys stay unique.

-- One row per LearnKey (game, build fingerprint, runtime digest, recipe revision, renderer,
-- Vulkan driver, renderer digest): what the loop learned about that renderer for that build
-- (§10.5). `renderer_digest` is the import digest of a renderer whose content can change under one
-- id (today only `d3dmetal`: a 3.0 -> 4.0b3 import does not keep the old winner; M4 contracts A5).
CREATE TABLE learned_results (
    game_id         TEXT    NOT NULL,                                   -- GameId (`steam:588430`)
    fingerprint     TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(fingerprint)),
    runtime_sha256  TEXT    NOT NULL CHECK (length(runtime_sha256) = 64),
    recipe_rev      TEXT    NOT NULL DEFAULT '',                        -- `<recipe id>@<rev>`; '' none
    renderer        TEXT    NOT NULL,                                   -- catalog renderer id
    vulkan_driver   TEXT    NOT NULL DEFAULT '',                        -- '' none
    renderer_digest TEXT    NOT NULL DEFAULT ''                         -- '' none
                    CHECK (renderer_digest = '' OR length(renderer_digest) = 64),
    wins           INTEGER NOT NULL DEFAULT 0 CHECK (wins >= 0),
    failures       INTEGER NOT NULL DEFAULT 0 CHECK (failures >= 0),
    last           TEXT    NOT NULL CHECK (last IN ('win', 'fail')),
    last_outcome   TEXT    NOT NULL CHECK (json_valid(last_outcome)),   -- {"outcome":…}
    -- The latest win ran with ROSETTA_ADVERTISE_AVX=1 (the CPU fallback is recorded, §10.5).
    avx            INTEGER NOT NULL DEFAULT 0 CHECK (avx IN (0, 1)),
    updated_at     INTEGER NOT NULL,                                    -- unix seconds
    CHECK (wins + failures > 0),
    PRIMARY KEY (game_id, fingerprint, runtime_sha256, recipe_rev, renderer, vulkan_driver,
                 renderer_digest)
) STRICT;

-- "Which renderer starts this game's next launch?": the latest win of a context.
CREATE INDEX learned_results_winner
    ON learned_results (game_id, fingerprint, runtime_sha256, recipe_rev, updated_at)
    WHERE last = 'win';

-- "Needs attention" (§10.5): every step failed for this build; cleared by its next win. Keyed by
-- the build without the import digests (an import changes a renderer, not the build).
CREATE TABLE learned_attention (
    game_id        TEXT    NOT NULL,
    fingerprint    TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(fingerprint)),
    runtime_sha256 TEXT    NOT NULL CHECK (length(runtime_sha256) = 64),
    recipe_rev     TEXT    NOT NULL DEFAULT '',
    api            TEXT    CHECK (api IS NULL OR api IN
                       ('d3d12', 'd3d11', 'd3d10', 'd3d9', 'd3d8', 'd3d7', 'ddraw', 'opengl', 'vulkan')),
    attempts       TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(attempts)),   -- [{"chosen":…}]
    at             INTEGER NOT NULL,
    PRIMARY KEY (game_id, fingerprint, runtime_sha256, recipe_rev)
) STRICT;

-- Canary probe verdicts (§10.6), per Mac: a renderer is probed once per (its own artifact set,
-- API, bitness, macOS build); a failed probe rejects it (`validation_failed`) while its key holds.
CREATE TABLE learned_probes (
    renderer         TEXT    NOT NULL,
    vulkan_driver    TEXT    NOT NULL DEFAULT '',
    api              TEXT    NOT NULL CHECK (api IN
                         ('d3d12', 'd3d11', 'd3d10', 'd3d9', 'd3d8', 'd3d7', 'ddraw', 'opengl', 'vulkan')),
    bitness          TEXT    NOT NULL CHECK (bitness IN ('x86', 'x64')),
    artifacts_sha256 TEXT    NOT NULL CHECK (length(artifacts_sha256) = 64),
    macos_build      TEXT    NOT NULL,
    canary           TEXT    NOT NULL,                                  -- `probe-d3d11tri-dxmt-0.80`
    app              TEXT    NOT NULL,                                  -- `d3d11tri.exe`
    passed           INTEGER NOT NULL CHECK (passed IN (0, 1)),
    elapsed_ms       INTEGER NOT NULL CHECK (elapsed_ms >= 0),
    at               INTEGER NOT NULL,
    PRIMARY KEY (renderer, vulkan_driver, api, bitness, artifacts_sha256, macos_build)
) STRICT;

-- Learned routes (WP-3.9): a game that needed the Windows Steam client after a SteamNotReady
-- outcome in its own prefix (`needs_steam_client` at the Learned layer). Replaces the interim
-- `$DATA/library/.index/<id>.route` files, which `doctor --reindex` imports.
CREATE TABLE learned_routes (
    game_id            TEXT    PRIMARY KEY,
    needs_steam_client INTEGER NOT NULL CHECK (needs_steam_client IN (0, 1)),
    at                 INTEGER NOT NULL
) STRICT;
