# R1: DirectShim on Sikarugir's loader (WP-0R.1)

```text
verdict: PASS (identity and FullScreenGrant on Sikarugir's loader)
identity: PASS (lsappinfo name+bundle ID+pid 20/20; gamepolicyd Found game labelReason=infoPlist 20/20; valid runs 20/20)
fullscreengrant: PASS (fullscreen runs 2, FullScreenGrant to the shim pid 2/2, game mode on:1,paused:1)
gamemode: ON (A-lite runs 1, on 1/1, on after identification ms [602], focus frontmost:1)
linger: n=20 min=43 p50=53 p95=74 max=75 ms; >=5 s 0/20; >=15 s 0/20
quit: Dock entry gone after exit p50=107 max=145 ms (<=1 s 20/20); wineserver gone after exit p50=4092 max=4122 ms (<=5 s 20/20)
runs: windowed 20 (valid 20/20, D3D11 FL 11_1 20/20, clean after sweep 20/20, exit codes 0:20, focus locked:20, game mode paused:20, fps p50 121)
```

R1 passes. **Sikarugir's loader, spawned directly as a bundle's `CFBundleExecutable`, is identified as a game, with the bundle's name and bundle ID in LaunchServices, 20 of 20 times windowed, and gets `FullScreenGrant` for the shim pid itself in both fullscreen runs.** In the A-lite run, Game Mode reached `on` 602 ms after identification (5 ms after `FrontmostGrant`). The summary block above is `$DEV/m0r/r1/summary.txt` from the attended window of 2026-11-02 (`docs/design/attended/run-1.md`, queue rows 1–3). DirectShim stays the library default.

- **Date:** 2026-11-01. **Host:** M4 Max, macOS 26.6 (Darwin 25.6.0). **Team:** Platform (WP-0R.1, M0-R).
- **Question (ARCHITECTURE §22 R1).** Is a directly spawned per-game shim whose `CFBundleExecutable` is **Sikarugir's** Wine loader identified as a game? The library default `LaunchModel::DirectShim` (§7.4, §11.2) depends on it, and S04 had verified it on dappermint only.
- **Unattended pass criteria** (MILESTONES WP-0R.1 task 3, ARCHITECTURE §19):
  - `lsappinfo` shows the shim's bundle ID and name;
  - gamepolicyd logs `Found game … labelReason=infoPlist`;
  - gamepolicyd gives `FullScreenGrant` to the shim pid; `paused` is accepted.
- **Run rules of this orchestrated run.** No fullscreen run, no A-lite check, no login, no DMG. The fullscreen half (`FullScreenGrant`) and the A-lite half (Game Mode `on` and the time to it) are implemented and ready, but **pending** until a window the user approves (see "Pending").
- **M1 regression.** WP-1.5 (Supervisor) re-runs this answer through the product: `wintomac run` with `LaunchModel::DirectShim` on Sikarugir, asserting the same `lsappinfo` identity and gamepolicyd lines. WP-1.4 (`wtm-shim`) owns the bundle shape checked here. The fullscreen and A-lite cases become T3f in `cargo xtask it --fullscreen`.

## Setup

- **Runtime:** Sikarugir `WS12WineSikarugir11.0_1`, at `$DEV/runtimes/sikarugir-11.0_1/wswine.bundle` (INVENTORY #2, archive sha256 `67e29fb3…`).
- **Lane quirks** (ARCHITECTURE §2):
  - `SikarugirAppWine11=1`;
  - `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib`;
  - `VK_DRIVER_FILES=<MoltenVK 1.4.2 ICD>`;
  - `WINEMSYNC=1`.
- **Renderer:** stock DXMT v0.80 via `WINEDLLPATH_DXMT` with `d3d11,dxgi,d3d10core=b`. Nothing is copied into the runtime or the prefix.
- **Shim** (`tools/m0r/r1/mkshim.sh`; §11.2 shape): `$DEV/m0r/r1/shims/d3d11tri-67e29fb3.app`
  - `Contents/MacOS/d3d11tri`: an APFS clonefile of `lib/wine/x86_64-unix/wine`. `CFBundleExecutable = d3d11tri`, so the loader *is* the bundle executable.
  - `Contents/MacOS/ntdll.so`: a symlink to the runtime's `lib/wine/x86_64-unix/ntdll.so`.
  - Info.plist:
    - `CFBundleIdentifier = io.github.dsgallups.wintomac.m0r.r1.d3d11tri` (an `m0r` namespace, so that no product `…lib.<slug>` ID is ever registered by a test);
    - `CFBundleName = "R1 d3d11tri"`;
    - `LSApplicationCategoryType = public.app-category.games`, `LSSupportsGameMode`, `GCSupportsGameMode`, `NSHighResolutionCapable`, `GCSupportsControllerUserInteraction`, `LSMinimumSystemVersion = 15.0`, and both usage strings;
    - an `AppIcon.icns`.
  - Signed ad hoc inside-out (the loader copy, then the bundle), then registered with `lsregister -f`.
- **Prefix:** `$DEV/m0r/r1/pfx`, an APFS clone of the settled spike prefix `$DEV/prefixes/gfx-sik`, taken under the wine lock.
- **Spawn** (`tools/m0r/r1/src/spawn.rs`, the §7.4 sequence cut down to R1):
  1. `wineserver -f -p3` is started with the plan env, and the run waits for its socket.
  2. `posix_spawn` of `Contents/MacOS/d3d11tri <unix path>/d3d11tri.exe --frames 240`, with exactly the plan env (cleared env, own process group, stdin `/dev/null`, stderr → `wine.log`), from a plain CLI parent. There is no LaunchServices launch, no stub and no exec.
  3. `lsappinfo` is polled every 100 ms.
  4. A gamepolicyd `log stream --level debug` runs alongside, and the run has a 60 s hard deadline.
- **Test app:** `d3d11tri.exe` (mingw build of `spikes/testapps`, sha256 `4b4d9cc3…`), windowed 1280x720, 240 frames, vsync on.
- **Hygiene, every run:**
  - at least 20 % free memory;
  - `$DEV/wine.lock` for the run's life;
  - no start while another team's Wine tree is alive;
  - afterwards, `wineserver -k`, a sweep of R1's prefix and a machine-wide leak check.

  Runs are strictly sequential: one GPU test at a time.

## Answer

### 1. Sikarugir's loader runs from inside a bundle [measured]

- **The `ntdll.so` symlink beside the clone is enough** for Sikarugir's loader to find its runtime, just as on dappermint (S04 §1.3).
- **Pre-warm.** `Contents/MacOS/d3d11tri cmd /c exit` returned `rc=0` in 1,778 ms cold (the first run of the new loader path, which includes its Rosetta AOT translation) and 328 ms warm.
- **Every windowed run** reported `wine_build=wine-11.0 (Sikarugir)`. The explicitly started `wineserver -f -p3` printed `msync: up and running.` in 20/20 runs, so the plan env, `DYLD_FALLBACK_LIBRARY_PATH` included, reached the server.
- **DXMT loaded through `WINEDLLPATH_DXMT`** in 20/20 runs: DXMT's own `info:  Using feature level D3D_FEATURE_LEVEL_11_1` in `wine.log`, `feature_level=11_1`, adapter "Apple M4 Max" and `vs_5_0/ps_5_0`. wined3d would give FL 9_3.

### 2. Identity: 20/20 windowed runs [measured]

- **LaunchServices.** In every run `lsappinfo` showed the shim with its own name and bundle ID, `Foreground`, owned by the spawned pid itself (`ls_pid_match=1`), with the executable path inside the bundle. Example (run w20):

  ```text
  "R1 d3d11tri" ASN:0x0-0x644644:
      bundleID="io.github.dsgallups.wintomac.m0r.r1.d3d11tri"
      bundle path="…/wintomac-dev/m0r/r1/shims/d3d11tri-67e29fb3.app"
      executable path="…/wintomac-dev/m0r/r1/shims/d3d11tri-67e29fb3.app/Contents/MacOS/d3d11tri"
      pid = 66356 type="Foreground" flavor=3 Version="1" fileType="APPL" creator="????" Arch=x86_64
  ```

  The CrossOver fallback identity (`com.codeweavers.CrossOver.wineloader` with the exe's base name, S04 §1.4) never appeared, because the executable's name equals `CFBundleExecutable`.
- **gamepolicyd.** In every run it identified the shim pid from the bundle's Info.plist and granted `IdentifiedGameGrant` to that same pid. Game Mode went to `paused`, as expected for a windowed, non-frontmost game. Example (w20; acquired dates trimmed):

  ```text
  22:28:59.942 gamepolicyd [Common] Found game GameProcess(Optional("d3d11tri"), pid=66356, euid=501, labelReason=infoPlist)
  22:28:59.943 gamepolicyd [Policy] Acquired assertion: <… target=<GPTarget euid=501 pid=66356 name=d3d11tri> attributes=[<IdentifiedGameGrant>]>>
  22:28:59.943 gamepolicyd [Common] Game mode status is now paused.
  22:29:02.274 gamepolicyd [Common] Game exited via exit event. Games is now [:]
  ```

  No other pid was identified in any run (`other_found_pids` empty). Wine's helpers are not games.
- **Timing.** Identification came 1,413–1,491 ms after `posix_spawn`, and LaunchServices registration 1,441–1,584 ms after it. That is the moment Wine's Mac driver starts AppKit, about 0.4 s after the test app's first output line, not at exec. `Game exited` followed the loader's exit within ~0.1 s.
- **First spawn after registration.** The first windowed spawn after `lsregister -f` (a trial run at 22:13, pid 30129, before the 20-run batch) was already identified. The case S04 saw fail was a bundle that had never been registered; the unregistered case was not re-tested here.
- **Screen locked.** The console was locked during all 20 runs (`focus=locked`). Identification therefore does not need an unlocked screen or a frontmost app.
  - Frame pacing was unaffected in these windowed runs: 118.4–120.8 fps, vsync on, 120 Hz.
  - FrontmostGrant, FullScreenGrant and Game Mode `on` do need an unlocked screen, which is why they are attended or A-lite.

### 3. FullScreenGrant to the shim pid: PASS [measured, attended window 2026-11-02]

- **Fullscreen, unattended assertions** (`run.sh fullscreen`, `runs/fs01`): shim pid 46014; gamepolicyd `Found game … pid=46014 … labelReason=infoPlist`, then `FullScreenGrant` for `pid=46014` 216 ms later; Game Mode `paused` (no activation in this run, `focus=user-active-elsewhere`); 127.5 fps, 1728x1117, FL 11_1; linger 84 ms; 0 leaks.
- **A-lite** (`run.sh alite`, `runs/al01`): shim pid 47681; `FullScreenGrant` 227 ms after identification, then `FrontmostGrant` and `ConsoleModeGrant` once `open -b` made it frontmost; `Game mode status is now on` 602 ms after identification; `focus=frontmost`; 116.3 fps (p50 8.3 ms, p99 16.7 ms); Metal HUD log lines from the shim pid; 0 leaks.
- Both grants go to the pid that `posix_spawn` returned, so nothing exec'd or spawned in between takes them.

The paragraph below is the pre-window expectation, kept for the record.

Deferred by this run's rules: no fullscreen run. There is one reason to expect a pass. In S04's dappermint run, FullScreenGrant followed the pid that owns the fullscreen window, and with DirectShim that pid is the identified shim pid itself, because nothing is exec'd or spawned in between. But **this is not measured on Sikarugir.** The MILESTONES acceptance grep for `FullScreenGrant` fails until the run happens: `$DEV/m0r/r1/gamepolicyd.log` has 40 `labelReason=infoPlist` lines and 0 `FullScreenGrant` lines.

### 4. Exit linger: none in 20 windowed runs [measured]

- **Definition.** The linger is the time from the test app's `PASS d3d11` line, printed right after its last frame, to the loader's exit. S04 saw 15 s once, in 1 of 7 bundled *fullscreen* runs (`gm-open-EmbedWait-k`, an exec'd stub launched through LaunchServices).
- **Result:** min 43, p50 53, p95 74, max 75 ms. 0 of 20 runs were ≥ 5 s, and every run exited with code 0 (no `WARN … hung during shutdown`).
- **Quit timing** (ARCHITECTURE §11.1 T7):
  - The Dock entry was gone 57–145 ms after the loader's exit (≤ 1 s: 20/20).
  - The wineserver (`-p3`) was gone 4,066–4,122 ms after it (≤ 5 s: 20/20). That leaves only about 0.9 s of headroom against T7's 5 s with a 3 s linger.
- **Not covered:** the linger in fullscreen (S04's case). The deferred fullscreen run records the same keys.

### 5. Other findings for M1

- **The ad-hoc signature does not verify `--strict`.**
  - `codesign -v` passes. `codesign -v --strict` fails with `invalid destination for symbolic link in bundle`, because `Contents/MacOS/ntdll.so` is an absolute link out of the bundle. The same is true of S04's `NF-LoaderMain`.
  - Identity is unaffected (above), and shims are never quarantined, so Gatekeeper's strict assessment never applies.
  - WP-1.4 should verify shims non-strictly and record this. Exports with a relative in-bundle link (standalone) are unaffected.
- **Same code as the runtime.** The loader clone's code equals the runtime's (`otool -tv` identical). Only the signature changed: sha256 `a5816b96…` → `97c10022…`. The signed identifier is the bundle ID.
- **Wine processes hide their environment (CC-0R1-3).**
  - In every run, `ps -E` (`KERN_PROCARGS2`) showed the environment of the explicitly started wineserver only. The DirectShim game and the 7 helpers showed none: `services.exe`, 2× `winedevice.exe`, `plugplay.exe`, `svchost.exe`, `explorer.exe /desktop`, `rpcss.exe`.
  - The helpers run with cwd inside the prefix (`drive_c/windows[/system32]`) and ppid 1.
  - §7.4 step 9 and the §7.5 sweep must not rely on `WINEPREFIX` from `KERN_PROCARGS2`.
- **The M0-R leak gate misses Wine processes (CC-0R1-2).** `pgrep -f 'wineserver|wine-preloader|x86_64-unix/wine'` matched only the wineserver while the game and helpers ran (`runs/*/procs.txt`). R1's leak check therefore also counts every process that maps an `ntdll.so` or is a wineserver, machine-wide. That count was 0 after every sweep, and R1's own count (prefix cwd, server dir, shim bundle) was 0 too.
- **`wtm_lock` boot-time bug (CC-0R1-1).** Found by `tools/m0r/r1/check.sh`. R1 uses a fixed copy.
- **Peer hygiene, observed (not R1's processes).** At about 22:06 another team's Steam client tree (`steam.exe`, 5× `steamwebhelper.exe`, ppid 1) was alive while `wine.lock` was free.
  - R1's runs never start while a foreign Wine tree lives: the lock is released again and the run waits.
  - R1 never touches foreign processes.

### Per-run evidence (`$DEV/m0r/r1/runs.md`)

| Run | Mode | Shim pid | Registered (ms) | App | FL | fps | lsappinfo identity | gamepolicyd | Grants (shim pid) | Game Mode | Linger (ms) | Dock gone (ms) | wineserver gone (ms) | focus | Leaks |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| w01 | windowed | 33533 | 1459 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 70 | 64 | 4066 | locked | 0 |
| w02 | windowed | 34322 | 1465 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 49 | 104 | 4097 | locked | 0 |
| w03 | windowed | 35538 | 1456 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 51 | 113 | 4102 | locked | 0 |
| w04 | windowed | 36790 | 1470 | PASS d3d11 | 11_1 | 120.8 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 54 | 127 | 4103 | locked | 0 |
| w05 | windowed | 37603 | 1578 | PASS d3d11 | 11_1 | 120.8 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 68 | 59 | 4080 | locked | 0 |
| w06 | windowed | 40864 | 1475 | PASS d3d11 | 11_1 | 120.2 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 45 | 65 | 4085 | locked | 0 |
| w07 | windowed | 41607 | 1584 | PASS d3d11 | 11_1 | 118.5 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 56 | 117 | 4105 | locked | 0 |
| w08 | windowed | 48041 | 1455 | PASS d3d11 | 11_1 | 120.8 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 53 | 133 | 4071 | locked | 0 |
| w09 | windowed | 49089 | 1469 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 75 | 132 | 4089 | locked | 0 |
| w10 | windowed | 55141 | 1465 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 48 | 106 | 4088 | locked | 0 |
| w11 | windowed | 56132 | 1574 | PASS d3d11 | 11_1 | 120.8 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 49 | 60 | 4089 | locked | 0 |
| w12 | windowed | 58099 | 1566 | PASS d3d11 | 11_1 | 118.5 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 57 | 102 | 4105 | locked | 0 |
| w13 | windowed | 59368 | 1454 | PASS d3d11 | 11_1 | 120.3 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 53 | 107 | 4122 | locked | 0 |
| w14 | windowed | 61793 | 1476 | PASS d3d11 | 11_1 | 120.8 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 68 | 57 | 4071 | locked | 0 |
| w15 | windowed | 62912 | 1446 | PASS d3d11 | 11_1 | 118.4 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 57 | 134 | 4094 | locked | 0 |
| w16 | windowed | 63358 | 1452 | PASS d3d11 | 11_1 | 120.8 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 66 | 145 | 4092 | locked | 0 |
| w17 | windowed | 63776 | 1441 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 47 | 118 | 4103 | locked | 0 |
| w18 | windowed | 64223 | 1476 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 43 | 111 | 4104 | locked | 0 |
| w19 | windowed | 65063 | 1561 | PASS d3d11 | 11_1 | 120.3 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 52 | 64 | 4095 | locked | 0 |
| w20 | windowed | 66356 | 1487 | PASS d3d11 | 11_1 | 120.7 | "R1 d3d11tri", Foreground | Found "d3d11tri" infoPlist | IdentifiedGameGrant | paused | 74 | 143 | 4073 | locked | 0 |

- **Raw data** per run is in `$DEV/m0r/r1/runs/<tag>/`:
  - `run.kv`, `gamelog.kv`, `gamepolicyd.log`, `lsappinfo.txt`;
  - `stdout.log` (timestamped), `wine.log`, `wineserver.log`;
  - `procs.txt`, `plan.env`, `env.redacted`.
- **Shim facts** are in `$DEV/m0r/r1/shim.kv`. The concatenated gamepolicyd log is `$DEV/m0r/r1/gamepolicyd.log`.
- **Column definitions:**
  - "Registered" is ms from `posix_spawn` to `lsappinfo` listing the bundle ID;
  - "Linger" is ms from `PASS d3d11` to the loader's exit;
  - "Dock gone" and "wineserver gone" are ms after the loader's exit;
  - "Leaks" counts R1 processes left after the sweep.

### Consequence for the design

- **No contract change from the R1 answer.** The FullScreenGrant run passed (2026-11-02), so DirectShim stays the library default and the `SpawnEmbedded` fallback is not filed.
- **Contract-change requests filed from this WP** are tooling and supervision facts, not a launch-model change: CC-0R1-1, -2 and -3 in `docs/design/contract-changes.md`.

## Pending (deferred by the run rules; all three run in the attended window of 2026-11-02, results above)

| Check | Command (from the repo root) | Passes when |
|---|---|---|
| Fullscreen, unattended (task 2/3) | `R1_APPROVED_WINDOW=1 bash tools/m0r/r1/run.sh fullscreen`: takes `gui.lock` then `wine.lock`, refuses while the screen is locked, one `--fullscreen --frames 300` run | `runs/fs01/gamelog.kv` has `fullscreen_grant=1` for the shim pid and identity holds; then `summary` prints `verdict: PASS`. `paused` is accepted |
| A-lite (task 4) | `R1_APPROVED_WINDOW=1 bash tools/m0r/r1/run.sh alite`: as above, plus `open -b <bundle id>` once registered (a Dock click), and the Metal HUD log | `gamemode: ON`, with `game_mode_on_after_found_ms` (T5 budget ≤ 1 s after fullscreen + frontmost) and `focus=` recorded |
| Then | `bash tools/m0r/r1/run.sh summary && bash tools/m0r/r1/run.sh accept` | replace the summary lines at the top of this file with `$DEV/m0r/r1/summary.txt` |

- The MILESTONES acceptance line `grep -q 'FullScreenGrant' "$DEV/m0r/r1/gamepolicyd.log"` can only hold after the fullscreen run.
- `^verdict: (PASS|FAIL)` holds only once the verdict is no longer PENDING.
- If the fullscreen run does **not** give `FullScreenGrant` to the shim pid, R1 fails. The design change is then filed before M1, in `docs/design/contract-changes.md`: `SpawnEmbedded` becomes the library default (ARCHITECTURE §11.2 fallbacks), and WP-1.5 adds the stub-spawn path.

## Reproduce

```sh
bash tools/m0r/r1/check.sh                  # asserting tests, no Wine
bash tools/m0r/r1/run.sh shim               # task 1
bash tools/m0r/r1/run.sh windowed 20 240    # tasks 2, 3, 5 (windowed)
bash tools/m0r/r1/run.sh summary            # $DEV/m0r/r1/{summary.kv,summary.txt,runs.md,gamepolicyd.log}
```
