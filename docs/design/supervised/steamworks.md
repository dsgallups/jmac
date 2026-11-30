# Supervised results: Steamworks launch, DRM, Cloud, DLC, redistributables (WP-2.3)

- **Owner:** WP-2.3. Tasks 1–8 are steps C1–C8 of `docs/design/checklists/steam-attended.md`, tasks 9–11 are D1–D6. Needs `run steam:<id>`, which main does not have: run it from `int-m3` (see `sitting-runbook.md`, "Second sitting").
- **Filling it in:** replace each `TBD` with `PASS` or `FAIL` plus the number, or with the value named; `NOT_RUN` plus the reason for a step that does not apply (C6 without a SteamStub title, D4 without a free title with free DLC, C8 or D1–D2 when the user declines them). Exact log lines go in `catalog/signatures.toml` as well.
- **Gate (MILESTONES WP-2.3 accept):** `grep -Eq '^cloud_direct_spawn: (synced|not_synced)' docs/design/supervised/steamworks.md`. The `TBD` below does not match it. It matches typed text only, so write that line from D1's measured counts, never by hand.
- **Done when:** the gate passes, `test "$(grep -c '^[a-z0-9_]*: TBD$' docs/design/supervised/steamworks.md)" -eq 0`, and the lines a sitting must measure are neither `TBD` nor `NOT_RUN` (M2 exit criteria 1, 4 and 6). The `TBD` test alone passes on a file of `NOT_RUN` lines. With `K='steam_api_init|console_log_game_line|dock_name|game_mode_on|restart_app_if_necessary|different_prefix|applaunch_env_and_overrides|d3d8_smoke_356670|uses_steam_api_356670|overlay_enabled|overlay_disabled|auto_cloud_titles|redists_listed|accept_run_588430|accept_outcome_game_mode_on|accept_run_356670|accept_no_leaks'`: `test "$(grep -cE "^($K): " docs/design/supervised/steamworks.md)" -eq 17 && test "$(grep -cE "^($K): (TBD|NOT_RUN)" docs/design/supervised/steamworks.md)" -eq 0`. The other lines may be `NOT_RUN` with their reason: `running_app_id` (see C1), C6, C8, the Cloud lines of D1–D2 and `cloud_policy_default` when the user declines Cloud writes (the gate and M2 exit criteria 2 and 6 then stay open), D4, and `redists_run` when D5 lists nothing.

## C1: direct launch with the client `-silent`

`running_app_id`: during the run, after at least 60 s, read only `sed -n 's/^"RunningAppID"=dword://p' "$PFX/user.reg"` and compare it with `0008fa8e` (588430). If the value is absent, record `running_app_id: NOT_RUN: not in user.reg during a direct spawn, no live reader in the CLI`. `steam_api_init` is `PASS` only with a line naming 588430 in the client's `logs/console_log.txt` or `logs/gameprocess_log.txt` (long numbers masked), not because the game started.

steam_api_init: TBD
console_log_game_line: TBD
running_app_id: TBD
dock_name: TBD
game_mode_on: TBD

## C2: same exe, Steam not running

Runs in `s-exe-67e29fb3` (`run --exe`), not the Steam prefix: no CLI path runs an exe there (`--prefix steam-local-…` is refused `unsupported`), and `run --exe` sets no `SteamAppId`. Record that with the result.

restart_app_if_necessary: TBD

## C3: same exe, another prefix

Also `s-exe-67e29fb3`, with the client running in the Steam prefix: the "another prefix" is that one. Record that with the result.

different_prefix: TBD

## C4: `steam.exe -applaunch 588430`

applaunch_env_and_overrides: TBD

## C5: 356670, D3D8 smoke test

d3d8_smoke_356670: TBD
uses_steam_api_356670: TBD

## C6: SteamStub title

steamstub_direct_launch: TBD

## C7: Steam overlay with DXMT

overlay_enabled: TBD
overlay_disabled: TBD

## C8: offline mode

offline_launch: TBD

## D1–D3: Steam Cloud (task 9)

cloud_direct_spawn: TBD
cloud_direct_remotecache_changed: TBD
cloud_direct_upload_logged: TBD
cloud_applaunch: TBD
cloud_applaunch_remotecache_changed: TBD
cloud_applaunch_upload_logged: TBD
auto_cloud_titles: TBD
cloud_policy_default: TBD

## D4: DLC (task 10)

dlc_all_game_sees_it: TBD
dlc_all_installed_depots: TBD
dlc_none_installed_depots: TBD

## D5, D6: redistributables (task 11)

redists_listed: TBD
redists_run: TBD

## Accept (MILESTONES WP-2.3)

accept_run_588430: TBD
accept_outcome_game_mode_on: TBD
accept_run_356670: TBD
accept_no_leaks: TBD
