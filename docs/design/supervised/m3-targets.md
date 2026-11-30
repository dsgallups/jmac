# M3 targets and exit criteria

Written by WP-3.7 from the lines the other WPs report and from its own `targets_*` cases (contract-changes "Core: int/m3 before wave B" item 5). No other WP edits this file. Budgets: ARCHITECTURE §11.1. Machine: Apple M4 Max, macOS 26.6.2 (25G83), Sikarugir 11.0_1.

**State: not met yet.** The unattended targets pass on `wp/3.7-m3-assembly`. Everything that needs the user is pending, so M3 cannot reach `main` until sitting 2 and the attended demo have run. Each `PENDING` names its row in `docs/ATTENDED_QUEUE.md`; the row replaces the line with its result.

## Unattended targets, asserted

The T-lines come from `$DEV/it/wp37-final/targets.txt`, written by `cargo xtask it -- -E 'test(targets_)'` in the full windowed run (`crates/wtm-it/tests/targets_sik.rs`). T0 comes from `cargo xtask it --network -- -E 'test(onboard_)'`. A failed budget fails its case. Debug build, `focus=cli`, a scratch data root.

```
T0: t0_ms=115899 wall_ms=115921 download_ms=12977 budget_ms=192977 archive_bytes=493075463 canaries=5/5 pass=true focus=cli
T1: add_ms=[99, 73, 71] worst_ms=99 budget_ms=1000 focus=cli
T2: play_to_output_ms=175 run_ms=144 spawn_ms=17 budget_ms=500 outcome=clean_exit focus=cli
T3: play_to_output_ms=1188 run_ms=265 spawn_ms=50 budget_ms=1800 outcome=clean_exit focus=cli
T7: dock_gone_ms=46 server_gone_ms=4100 leaks=0 budget_dock_ms=1000 budget_server_ms=5000 outcome=clean_exit focus=cli
T8: elapsed_ms=1037 first_run_ms=112 budget_ms=4000 outcome=crash focus=cli
```

- **T1** times `game add`, then `prefix create` from the ready template, three new games, and asserts the worst. §11.1's basis was the clone alone (0.27 s).
- **T2 and T3** time Play to the first line the program flushes from `main`, which is what "Windows process running" means here. `spawn_ms` stops at the loader's spawn and cannot show either: it read 17 and 50 ms here. T2 was 922 ms before `game warm` ran a client (contract-changes "WP-3.7" item 3).
- **T7** times the Dock tile from the game's last line, and the wineserver from the leader's exit.
- **T8** asserts the first run and a run on a cold server. The first run's `elapsed_ms` is small because the pre-warm has left a server up.

## Attended targets

T6: PENDING (attended; docs/ATTENDED_QUEUE.md row 37). Rows 5–7 showed identity and FullScreenGrant through the supervisor on the planner's renderer; nothing has yet shown a Dock title or icon from the app, and the app had no activation hand-off until WP-3.7. A library game's shim takes the icon of the program it starts (contract-changes "WP-3.7 review" item 9).
T0_clean: PENDING (attended; docs/ATTENDED_QUEUE.md row 38). The clean-machine run from the UI, over the network, with both logins.

## Scoped prefixes

scoped_steam_prefix: PASS (user-confirmed, 2026-11-08 rerun) client=ready drives=c:,s:,y: no_z=true; 588430 showed the expected error box on the client's env (no R20 verdict); 356670 reached its main menu (user) though the case lost its exe; the case printed FAIL on those two title checks only
scoped_real: vkQuake PASS outcome=stopped_by_user window=true first_window_ms=3111 renderer=winevulkan prefix=g-vkquake-librequake-67e29fb3 no_z=true letters=c:,d:,y: date=2026-11-04
scoped_real: Godot PASS outcome=clean_exit window=true first_window_ms=2121 left=true renderer=none prefix=g-godot-4-7-2-benchmarks-vulkan-67e29fb3 no_z=true letters=c:,d:,y: date=2026-11-04
scoped_real: Red Eclipse 2 PENDING (attended; docs/ATTENDED_QUEUE.md row 28)

`renderer=none` on Godot is CCR-3.6-3: the scan does not see Godot's APIs (WP-4.1 task 8). A green `e2e_godot_d3d12_benchmarks` means the route runs and the pinned state holds, not that D3D12 draws: Godot titles draw nothing on Wine vkd3d.

## Exit criteria

| # | Criterion | State | Evidence or row |
|---|---|---|---|
| 1 | The library matches `steam library --count` | PENDING | rows 34, 37. Sitting 1 saw 202–205 from us and 213 in Valve's window; row 34 explains the difference title by title |
| 2 | Red Eclipse 2 in a Scoped prefix with Game Mode on | PENDING | rows 28, 30, 37 |
| 3 | Fallout Shelter and Spooky's in the Steam prefix, Dock names right | PENDING | rows 25, 29, 30, 37 |
| 4 | Alien Swarm on wined3d-GL with R30's cap | PENDING | row 37 |
| 5 | Stop from the UI, the client's idle stop, 0 leaks | PENDING | rows 33, 37 |
| 6 | T1–T3, T6–T8 met and recorded | PARTIAL | above: T1, T2, T3, T7, T8 asserted; T6 pending |
| 7 | Clean machine, T0 asserted | PENDING | rows 35, 38. T3n's T0 above is the unattended half: an empty root, the real upstream URLs, no UI and no login |
| 8 | A title's redistributables install by themselves | PENDING | row 32 |
| 9 | R20 recorded, `steam_prefix.drives` set from it | PASS | rows 27, 39 (2026-11-08 rerun, user-confirmed): the signed-in client came up (`client=ready`) in a clone with exactly `c:`, `s:` and `y:` and no `z:`; the user confirmed what each title drew, and the case's FAIL was on its two title checks only (above). The user decided the same day to lock the Steam prefix down: `catalog/steam.toml` `steam_prefix.drives = "scoped"`, catalog rev `2026-11-08.1` (`.2` rewords its comment only; contract-changes "M3 sitting edits" items 1 and 4; DECISIONS 2026-11-08) |
| 10 | The downloaded copy and the update check | PENDING | row 21; row 43. `RELEASE_LOCATION` is set: GitHub Releases on `dsgallups/wintomac` (`services/update.rs`, DECISIONS 2026-11-04). What stays open is the user's: making the repository public and publishing a release newer than 0.1.0. Until then the check finds nothing, which is no verdict |
| 11 | A Wine Steamworks launch beside native macOS Steam | PENDING | row 31 |

Sitting 2 comes first: WP-2.3's C1–C8 and D1–D6 (row 40), the D3DMetal canaries (row 41), and audio on the built-in speakers (row 42).

`scoped_steam_prefix: PASS|FAIL` is what MILESTONES WP-3.3 accept line 4 reads; row 39 wrote the PASS above on 2026-11-08.
