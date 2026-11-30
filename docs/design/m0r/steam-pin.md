# M0-R: fresh-install Steam pin with a non-live build (WP-0R.4)

verdict: PASS

- **Question** (ARCHITECTURE §12.2 step 9, "What is proven"; MILESTONES WP-0R.4). Spike 03 r6 showed that `-overridepackageurl` installs an old client build, but only on an install that had already been bootstrapped. Does it also pin the build on a **fresh** `SteamSetup.exe /S` install? And which host does stage 1 use? The non-live build **1791918634** is used so that success cannot be confused with the bootstrapper silently falling back to Valve's CDN (S03 r4).
- **Answer.** Yes. In 3 of 4 fresh-install runs all three acceptance gates hold. In the other run (the first) the gates for the override and the CDN still held, but Sikarugir's wineserver crashed about 5 s after the pinned client started (see "Wineserver crash" below), so the client never wrote its version. The pin is the same in every run: stage 2 installs 1791918634 from our server every time, and nothing is fetched from `client-update.steamstatic.com`.
- **Stage 1 host** (task 4). Stage 1 is the May-2024 updater from `SteamSetup.exe`. It honours the override: its first request is `GET /steam_client_win32` to our server. Our server answers `404` by design (allowlist), and stage 1 falls back to its baked-in `https://cdn.steamstatic.com/client/`, from which it installs the frozen win32 transition build 1769731672. Stage 2 (the Jan-2026 updater) and the final client both put the override first, and stage 2 takes the pinned manifest and every package it needs from us.
- **The pin holds afterwards.** With `steam.cfg` written and **no** override, three warm restarts of the provisioned client (one APFS clone of the prefix each) logged `Suppressing Steam update`, fetched no manifest, and still reported `Client version: 1791918634`. That held even after the unclean `wineserver -k` stop, which spike 03 r6 showed triggers "scheduling immediate update check".
- **Date:** 2026-11-01, 22:02–22:37. Dev Mac: M4 Max, 48 GB, macOS 26.6. Windowed only: no gui.lock, no fullscreen. Nobody logged in: each run stopped 6 s after Steam's login window appeared. No `-cef-enable-debugging`.
- **M1 regression:** **WP-1.8b** (`wintomac steam client provision --scratch --pin 1791918634`, same three gates). See "Consequences for M1" for what it must add.

## How it was run

Tools: `tools/m0r/steam-pin/` (owned by this WP; frozen after M0-R like `spikes/`).

```sh
bash tools/m0r/steam-pin/test.sh            # offline tests: package server, log parser, locks/env/leak helpers (49 shell + 31 Python cases)
bash tools/m0r/steam-pin/pin.sh all         # prep + install + first-run + check, under one wine.lock
bash tools/m0r/steam-pin/pin.sh hold        # optional: steam.cfg, warm start WITHOUT the override, on a clone
```

| Piece | What |
|---|---|
| Prefix | `$DEV/m0r/steam-pin/pfx`, a fresh `cp -c -R` APFS clone (≈0.25 s) of spike 01's settled Sikarugir template `$DEV/prefixes/rt/t-sik` (win64, `wineboot -i`, no Steam). The user's prefixes are only read |
| Runtime | Sikarugir WS12WineSikarugir11.0_1 with the Gcenx 11.21 `lib/` as `DYLD_FALLBACK_LIBRARY_PATH`, `SikarugirAppWine11=1`, `WINEMSYNC=1`, `WINEDLLOVERRIDES=winemenubuilder.exe=d;winedbg.exe=d`, `LC_ALL=en_US.UTF-8`. Cleared env (`env -i` as the last hop before wine), empty cwd, a perl deadline on every Wine command |
| Installer | `$DEV/downloads/steamsetup/SteamSetup.exe`, 2,380,800 B, sha256 `7d3654531c32d941b8cae81c4137fc542172bfa9635f169cb392f245a0a12bcb`, verified before every run; `/S`: rc 0, 7 s, leaves `Steam.exe bin public uninstall.exe`, does not start Steam |
| Pinned manifest | `$DEV/downloads/steam-client-pinned/1791918634/steam_client_win64` (Valve's signed text VDF, served byte for byte), sha256 `af872daa428cdabfdd4e4299466908f9df64dca02d272013ceda9007c82a7fe3`, `"version" "1791918634"`, 20 package blocks |
| Packages | The 19 files spike 03 fetched from `client-update.steamstatic.com`, 257,960,877 B. They are re-hashed at every server start, and a name is routable only if a file's sha256 equals the manifest's `sha2`/`sha2vz` for it. The routing is content-addressed, so `steam_win64.zip.vz.ac16…` (same bytes as `steam_win64_steamrow.zip.vz.ac16…`) is covered too: 21 routes, 1 alias, 0 packages missing |
| Server | `pkgserver.py` (`/usr/bin/python3 -I`, stdlib): binds 127.0.0.1 on a random port, speaks HTTP/1.1 with keep-alive and exact `Content-Length`, handles GET/HEAD and single ranges, and answers `404` to anything not routable. It logs every request as JSON and exits on its own deadline or on SIGTERM. It is preflighted with `curl --http1.1` (manifest sha256 compared) before Steam starts |
| First run | `steam.exe -overridepackageurl http://127.0.0.1:<port>/ -cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`, bounded 240 s. It stops when `webhelper.txt` shows `'Sign in to': WasHidden 0` (+6 s grace), at the deadline, or as soon as the wineserver crash signature appears. One restart with the same override is allowed after a crash |
| Cleanup | `wineserver -k`, then SIGKILL anything of ours still alive, then a leak check, all while wine.lock is still held. Attempts 2 and 3 and every hold run ended with `leaks_ours=0 wine_processes=0 wine_processes_narrow=0`. Attempt 1's check reported 0 wrongly (see "Wineserver crash") |

## Results

| Run | Gates (version / override / no CDN win64) | Stage 1 | Stage 2 | steam.exe → login window | Notes |
|---|---|---|---|---|---|
| Attempt 1, 22:02 | **fail** / pass / pass (count 0) | 15 s; `/steam_client_win32` → 404 → cdn.steamstatic.com | 12 s; 1791918634, 14 packages from us | — | Wineserver assertion at ≈22:02:59, 5 s after the pinned client started; see below |
| Attempt 2, 22:17 | pass / pass / pass (count 0) | 15 s; same | 13 s; same | 39 s (34 s from the bootstrap's first log line) | Frozen as test fixture `tests/fixtures/fresh-pin` |
| Attempt 3, 22:24 | pass / pass / pass (count 0) | 15 s; same | 13 s; same | 36 s (34 s) | |
| Attempt 4, 22:36 | pass / pass / pass (count 0) | 15 s; same | 12 s; same | 36 s (33 s) | Final committed tooling; all 15 Wine processes attributed at stop |
| Hold ×3, 22:27–22:31 | n/a | — | — | 8 s each | `steam.cfg`, no override: `Suppressing Steam update`, 0 manifest fetches, `Client version: 1791918634` |

For comparison, spike 03 r1 (a fresh install with no override, so the live build from Valve) took 51 s to the login window. The pinned path is faster because stage 2 is local.

**Acceptance commands** (MILESTONES WP-0R.4, run verbatim after the full preamble, `cargo build -p wintomac-cli` included, from this WP's worktree rebased on `int/m0`, against attempt 4's prefix, which is the one left in place): all three exit 0.

```sh
L="$DEV/m0r/steam-pin/pfx/drive_c/Program Files (x86)/Steam/logs"
grep -q 'Client version: 1791918634' "$L/steamui_login.txt"                                    # exit 0
grep -q "source = '-overridepackageurl'" "$L/bootstrap_log.txt"                                # exit 0
test "$(grep -c 'client-update.steamstatic.com/steam_client_win64' "$L/bootstrap_log.txt")" -eq 0   # exit 0
```

### Evidence lines (attempt 2; attempts 3 and 4 are identical apart from timestamps and port)

`bootstrap_log.txt`, stage 1 (the 2024 updater from `SteamSetup.exe`):
```
[2026-11-01 22:17:33] Startup - updater built May 20 2024 14:26:54
[2026-11-01 22:17:33] 1. http://127.0.0.1:49651, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'
[2026-11-01 22:17:33] 2. https://cdn.steamstatic.com, /client/, Realm 'steamglobal', weight was 1, source = 'baked in'
[2026-11-01 22:17:33] Downloading manifest: http://127.0.0.1:49651/steam_client_win32
[2026-11-01 22:17:33] Download failed: http error 404 (127.0.0.1:49651/steam_client_win32)
[2026-11-01 22:17:33] Downloading manifest: https://cdn.steamstatic.com/client/steam_client_win32
[2026-11-01 22:17:34] Downloaded new manifest: /client/steam_client_win32 version 1769731672, installed version 0, existing pending version 0
[2026-11-01 22:17:48] Update complete, launching Steam...
```
Stage 2 (the Jan-2026 updater) and the final client:
```
[2026-11-01 22:17:49] Startup - updater built Jan 29 2026 14:35:32
[2026-11-01 22:17:49] 1. http://127.0.0.1:49651, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'
[2026-11-01 22:17:49] 2. https://client-update.steamstatic.com, /, Realm 'steamglobal', weight was 1, source = 'baked in'
[2026-11-01 22:17:49] Downloading manifest: http://127.0.0.1:49651/steam_client_win64
[2026-11-01 22:17:49] Downloaded new manifest: /steam_client_win64 version 1791918634, installed version 0, existing pending version 0
[2026-11-01 22:18:01] Update complete, launching Steam...
[2026-11-01 22:18:02] Startup - updater built Oct 13 2026 11:45:33
[2026-11-01 22:18:02] 1. http://127.0.0.1:49651, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'
```
`webhelper.txt` and `steamui_login.txt`:
```
[2026-11-01 22:18:07] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0) 700x440
[2026-11-01 22:18:08] Client version: 1791918634
```

### Numbers

- **Package server, per fresh run:** 16 requests from `Valve/Steam HTTP Client 1.0`: 1 × `404 /steam_client_win32` (stage 1), 1 × `/steam_client_win64`, and 14 packages, 244,266,933 B in total, all served within 1 s (22:17:49–22:17:50). No byte ranges were requested.
  - Five manifest packages were not requested: `tenfoot_images_all`, `resources_misc_all`, `resources_hidpi_all` and `steamui_websrc_sounds_all` were already on disk under the same names from stage 1 ("matched by name", as in r6), and `steam_win64_steamchina` belongs to another realm.
  - The `steam_win64.zip.vz…` alias was never requested.
  - Nothing was downloaded from `client-update.steamstatic.com`. It appears only as the second, unused host in the host lists of stage 2 and the final client.
- **Stage 1 still downloads from Valve.** It pulls 241,937 KB, 19 packages of the win32 transition build, from `cdn.steamstatic.com/client/`, about 6 s on this connection. This is the unpinned step spike 03 described. It is frozen since Jan 2026, and stage 2 replaces it.
- **Disk and time:** fresh prefix 0.25 s (clone), `SteamSetup /S` 7 s, bootstrap to login window 34 s, provisioned Steam directory about 1.8 GB.

### Wineserver crash (attempt 1)

- At ≈22:02:59, 5 s after the freshly installed 1791918634 client started and while steamui was loading (before the login window, so `steamui_login.txt` was never written), Sikarugir's wineserver aborted:
  ```
  Assertion failed: (info->count), function enum_tcp_connections, file sock.c, line 4526.
  ```
  This is the server handler for the TCP connection table (`GetTcpTable` / nsiproxy). It counts the sockets, then enumerates them, and asserts if a socket turns up that it did not count. Our guess is a race with sockets that change state between the two passes; that is not verified.
- Every client was orphaned. They then wrote `NNNN:err:sync:server_register_wait Failed to send server register wait: 0x10000003` (`MACH_SEND_INVALID_DEST`, the msync port of the dead server) to the run log at about 40 MB/s, which reached 16.9 GB before it was found and deleted.
- `wineserver -k` could not reach the orphans, because their server was already gone. The leak check of that version (`pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine'`, as in WP-0R.1's gate) reported 0 while seven Steam processes (`C:\…\steam.exe`, five `steamwebhelper.exe`, `steamservice.exe`) were still alive. They were found with `lsof +L1` on the deleted log and SIGKILLed by hand at ≈22:10.
- Seen once in 4 fresh-install first runs, and never in the 3 warm restarts or in spike 03's six runs. Too few runs for a rate.
- The tools now guard against all three effects. Wine output goes through `logcap` (20 MB per run). A run stops as soon as the crash signature appears and restarts `steam.exe` once with the same override. Leftovers are attributed by cwd under `$OUT` or the prefix's Wine server directory, or by having started while we held the lock, and are SIGKILLed; `why_attributed` records the rule in every `.obs` file. The leak check counts processes whose argv[0] or command line starts with a drive letter.
- **Not exercised on real Wine:** the crash restart path, because attempts 2 to 4 did not crash. It is covered only by reading: same server, same override, and the bootstrap had already completed in attempt 1.

## Consequences for M1 (filed as CCR-0R.4-1 to CCR-0R.4-3 in `docs/design/contract-changes.md`)

1. **WP-1.8b, package server:** answer every non-allowlisted path with a fast `404` and keep the connection usable; that is the proven stage-1 fallback. Serving `steam_client_win32` is not needed for the pin. Route by content (`sha2`/`sha2vz`), not by file name. ARCHITECTURE §12.2 step 9's "[I] … until M0-R proves it" becomes [M], with the stage-1 behaviour above.
2. **WP-1.8b, provisioning:** treat the crash signature as `broken` and restart the client once; the bootstrap has already completed by then. Its `provision --timeout 150` gate otherwise fails about one run in four, going by this sample.
3. **WP-1.5, supervisor and sweeper:** cap the size of child log files. After a wineserver death, SIGKILL the orphaned clients of that prefix, because `wineserver -k` cannot reach them. Add both strings to `catalog/signatures.toml`.
4. **WP-1.7 `doctor --leaks`, WP-0R.1's gate, and the M0-R rule "check that no Wine process is left":** count processes whose argv[0] or command line starts with a drive letter. The `pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine'` pattern misses Wine clients.
5. **WP-1.8b, after provisioning:** write `steam.cfg` and drop the override (proven by the hold runs). A later build bump follows ARCHITECTURE §12.2 step 11 unchanged.
6. The transitional `wtm_lock` boot-time regex bug is answered by CCR-0R.3-1. `tools/m0r/steam-pin/lib.sh` already matches the applied fix: it parses `sec` and accepts the legacy `usec` token in the dead-pid branch.

## Not covered here

- Login, `-silent`, Steam Cloud, and whether Valve's CM keeps accepting 1791918634 over time (R12) are M2 and M6 questions. The client reached the QR/sign-in window, and nothing beyond that was touched.
- Stage 1's unpinned download from `cdn.steamstatic.com/client/` remains, as spike 03 said. Pinning it too would mean staging the win32 transition manifest (sha256 `4b8aa78d95dd7a1475c7849c3e783b136452d34be67342b53728799d697c4823` in `$DEV/downloads/steam-client-manifests/win32-live.vdf`) and its 242 MB of packages. Not needed for the pin.
- Raw evidence (not in git): `$DEV/m0r/steam-pin/attempt{1,2,3,4}/` (client logs, server logs, observations, evidence.txt) and the last `pin.sh hold` output in `$DEV/m0r/steam-pin/hold.{txt,obs}`.
