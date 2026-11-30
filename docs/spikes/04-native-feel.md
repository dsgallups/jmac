# 04: Native-feel spike (process model, Game Mode, Retina, fullscreen, controllers)

- **Date:** 2026-11-01. **Host:** M4 Max, 48 GB, macOS 26.6 (Darwin 25.6.0).
- **Displays:** built-in Liquid Retina XDR 3456x2234 (1728x1117 pt, ProMotion, max 120 Hz), G32QC 2560x1440 @ 165 Hz, LG ULTRAWIDE 3440x1440 @ 60 Hz. **Which display was "main" changed during the day:** the G32QC was main from about 19:03 to 19:08 (attempt 1); the built-in panel was main before that and is main now. Frame-time numbers below always say which refresh rate they ran at.
- **CX lane used for every Wine run:** `cxg` = dappermint `winecx-gptk` runtime-v4.8.1 (CrossOver 26.3 on Wine 11.19), APFS-cloned to `$SPK/cx-gptk`, with stock **DXMT v0.80** overlaid as builtins (`x86_64-windows`, `i386-windows`, `x86_64-unix/winemetal.so`). `cxg` is self-contained, so no `DYLD_*` variables are needed.
  - Attempt 1 chose `cxg` because the Sikarugir engine `_exit(1)`ed at startup. The runtime spike has since found the cause: Sikarugir needs `SikarugirAppWine11=1` (see [01-runtime](01-runtime.md) Q1). The Mac driver and launch behaviour tested here are CrossOver's in both builds; I kept `cxg` so the two attempts stay comparable.
- **Paths:** `$DEV` = `~/Library/Application Support/wintomac-dev`; `$SPK` = `$DEV/spike-native-feel`; prefix `$DEV/prefixes/native-feel` (fully initialised in attempt 1, re-used).
- **Spike code:** [spikes/native-feel/](../../spikes/native-feel/)
  - `env.sh`: lane and prefix env, GUI-lock helpers.
  - `stub/`: `nf-stub`, a std-only Rust launcher that sits in `Foo.app/Contents/MacOS/`. It reads `Contents/Resources/launch.conf` and runs `mode=exec|spawn` with optional `wait_game_ms`.
  - `mkapp.sh` and `mkvariants.sh`: build the test bundles.
  - `ctrl/main.swift` (`GameCtl`): a native Metal positive control.
  - `tools/gmwatch.sh`, `tools/gmsummary.sh`, `tools/run.sh`, `tools/variant.sh`: capture and summarise Game Mode state.
  - `tools/patch_loader_plist.py`: patches the loader's embedded plist (doc 06 option A).
  - Added in attempt 2:
    - `tools/winsnap.swift`: display modes, plus window layer and bounds per process, with no Screen Recording grant needed.
    - `tools/sweep.sh`: `wineserver -k` plus a leftover-process kill.
    - `tools/reg.sh`: `wine reg` under a timeout.
    - `tools/quitapp.swift`: checks Automation consent without prompting, then sends the quit event.
    - `tools/sess.swift`: screen-lock check.
    - `tools/fs-m2.sh`: the guarded fullscreen run.
    - The test bundles live in `$SPK/apps/NF-*.app` and are rebuilt by `mkvariants.sh`.
  - Raw captures are in `spikes/native-feel/results/<tag>.{gamelog,poll,apps,displays,out,gamelog.stub}`.
- **Env for every Wine run:** `WINEPREFIX=$DEV/prefixes/native-feel WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml=d;winemenubuilder.exe=d" WINEMSYNC=1`, with cwd `spikes/testapps/bin`.
- **Labels:** **[A1]** = measured in attempt 1, which ran 18:52–19:08, before the forced reboot. Its raw files survived and I re-read every number from them. **[A2]** = measured in this attempt. **[S]** = static inspection only.

## 0. Crash context and safety

- **The previous attempt ended in a hard freeze.** [02-graphics §0](02-graphics.md) has the forensics: WindowServer's main thread hung at about 19:09:05, the watchdog killed it twice, and the user held the power button at about 19:11. There was no kernel panic and no AGX/GPU-restart line.
- **What this spike was doing then.** Its last run (`gm-open-EmbedWait-k`, a fullscreen D3D11 run launched through `open`) ended at 19:08:28; capture stopped at 19:08:35. WindowServer's port-death notices list live `wine` pids 27616, 27777 and 28009. These fall in the pid range of that run (stub 27684, helper `wine` 27931), so some Wine helper processes (most likely the prefix's `explorer.exe`/`services.exe`) may still have been alive at 19:09.
  - Attempt 1's `run.sh` ran `wineserver -k` only after the 18 s capture window and never checked for leftovers.
- **Mitigations in this attempt:**
  - Every Wine or test-app run goes through `perl -e 'alarm shift; exec @ARGV' <T>`.
  - After every run: `wineserver -k`, then a `pgrep` sweep for any process whose path contains `spike-native-feel` or the prefix, killing anything left.
  - Runs are windowed with `--frames ≤300` by default. There is at most one fullscreen D3D11 run, under the GUI lock.
  - Memory is checked before each step.
  - No `open -b` "kick" re-activations in windowed runs, so the user's focus is not stolen.
- **Unexpected side effect of the reboot:** macOS relaunched a test bundle at login. See §1.6.

## 1. Process model and Game Mode

### 1.1 How Game Mode was measured

`tools/gmwatch.sh <tag> <secs>` runs alongside each test and records three things:

- **`<tag>.gamelog`:** `log stream --level debug --style compact --predicate 'process == "gamepolicyd" OR process == "GamePolicyAgent" OR subsystem BEGINSWITH[c] "com.apple.gamepolicy"'`.
- **`<tag>.poll`:** every 0.5 s, `notifyutil -g` of `com.apple.system.game_mode_status_changed` (0 = off, 2 = paused, 1 = on), `…fullscreen_gaming_session_changed` and three sibling keys, plus the frontmost app from `lsappinfo front`.
- **`<tag>.apps`:** a snapshot at +9 s of `lsappinfo list` entries and `ps` rows for this spike's processes. This is the identity that the Dock and Cmd-Tab show.

`gmsummary.sh` reduces these captures to gamepolicyd's decisions:

- `Found game GameProcess(<name>, pid=…, labelReason=infoPlist)`.
- `Acquired assertion … <IdentifiedGameGrant|FrontmostGrant|FullScreenGrant|ConsoleModeGrant>` for a pid.
- `Game mode enabled` / `Game mode status is now on|paused|off`.
- `Game exited via exit event`.

**What gamepolicyd needs for "on" [A1, both controls].** Game Mode turns on only when **one pid** holds all four grants:

1. `IdentifiedGameGrant`, from the Info.plist category (`labelReason=infoPlist`).
2. `FrontmostGrant`.
3. `FullScreenGrant`.
4. `ConsoleModeGrant`, which is granted together with "Game mode enabled".

With only the first grant the state is **paused** (2).

**Menu-bar indicator [A1].** GamePolicyAgent creates its `NSStatusItemScene` (the Game Mode menu-bar item) the moment a game is *identified*, in every run that logged `Found game`, including runs that never got past "paused". So "the indicator is visible" means "identified as a game", not "Game Mode on". On versus paused is only readable from the notify key, the log, or the item's menu. I did not take screenshots: this process has no Screen Recording grant (`CGPreflightScreenCaptureAccess()=false`), and I did not want to trigger a TCC prompt on the user's screen.

### 1.2 Positive control: native Metal app [A1]

`NF-Ctl.app` (`GameCtl`, MTKView at 120 fps preferred, the same game Info.plist keys) was launched with `open`. The built-in 120 Hz panel was main.

| Tag | Fullscreen style | Grants (one pid) | Game Mode | Frame interval avg / p50 / p99 / max (ms) |
|---|---|---|---|---|
| `ctl-space` | titled window + `toggleFullScreen:` (native Space) | Identified, Frontmost, FullScreen, ConsoleMode | **on** after 0.33 s | 8.397 / 8.332 / 9.159 / 32.58 (1416 frames) |
| `ctl-raised` | borderless window covering the screen at `NSStatusWindowLevel+1` (what winemac does) | Identified, Frontmost, FullScreen, ConsoleMode | **on** after 0.10 s | 8.424 / 8.334 / 14.88 / 25.01 (1424 frames) |

**Verdict:** a level-raised borderless window that covers the screen counts as full screen for Game Mode, exactly like a native fullscreen Space. Wine's fullscreen style is therefore not an obstacle to Game Mode.

### 1.3 Wine launch variants [A1]

- **Common setup.** Every bundle has the same keys: `LSApplicationCategoryType=public.app-category.games`, `LSSupportsGameMode=true`, `NSHighResolutionCapable=true`, `GCSupportsControllerUserInteraction=true`, `LSMinimumSystemVersion=15.0`, an `.icns` built by `tools/mkicon.swift`, `CFBundleIdentifier=io.github.dsgallups.wintomac.spike.<variant>`, and an ad-hoc signature (`codesign --force -s -`).
- **Game command:** `d3d11tri.exe --fullscreen --frames 1200` (DXMT, exclusive fullscreen through `SetFullscreenState`; DXMT logged `Setting display mode: 2560x1440@165`).
- **Launch command:** `bash spikes/native-feel/tools/variant.sh <Variant> <tag>`, which runs `open -W -n <app>` under the GUI lock.
  - The `-k` tags also ran `open -b <bundle id>` at +5 s and +8 s, which is what a Dock click does. macOS refused the first activation while the user was typing in another app, and without `FrontmostGrant` the state stays "paused".
- **`gm-wine-direct`** ran `$WINE d3d11tri.exe …` straight from a shell, with no bundle.

| Tag | Variant | Process tree at +9 s | Dock / Cmd-Tab identity (`lsappinfo`) | gamepolicyd | Game Mode | Frames (vsync on) |
|---|---|---|---|---|---|---|
| `gm-wine-direct` | no bundle; `wine` from a shell | `wine`(d3d11tri) under the shell | "wine", `bundleID=NULL`, Foreground | nothing logged (never identified) | **off** | 1728x1117 @120: avg 8.227, p99 10.34, 121.6 fps |
| `gm-open-Spawn` | (b) stub `posix_spawn`s `bin/wine` and waits; no kick | stub 6462 → child 6500 | **one** entry "NF-Spawn", bundle ID of the .app, owned by the **child** pid 6500 | stub pid identified | **paused** (never frontmost: the user was in Discord) | n/a (log not kept) |
| `gm-open-Spawn-k` | (b) + kick | stub 24928 → child 24965 | one entry "NF-Spawn", child pid | Identified + **Frontmost** go to the stub pid; **FullScreenGrant never granted** (the fullscreen window belongs to the child) | **paused** | 2560x1440 @165: avg 6.009, p99 11.16, max 16.4, 166.4 fps |
| `gm-open-Exec` | (a) stub `exec()`s `bin/wine` immediately | same pid 11066 | "NF-Exec", bundle ID kept after exec, Foreground | `Found game` for pid 11066, then **`Game exited via exit event` 2 ms later** | **off** (identity lost) | n/a |
| `gm-open-ExecWait` | (a) stub polls the Game Mode notify key until gamepolicyd has identified it (≤1.5 s; it was already 2 at stub start), sleeps 50 ms, then `exec()`s; no kick | same pid 17920 | "NF-ExecWait", Foreground | Identified; FullScreenGrant granted to the **same pid after exec**; no Frontmost (user in Zed) | **paused** (fullscreen session active, not frontmost) | 2560x1440 @165: avg 6.082, p99 9.78, max 20.1, 164.4 fps |
| `gm-open-ExecWait-k` | (a) wait + exec + kick | same pid 22364 | "NF-ExecWait", Foreground | Identified, FullScreen, Frontmost, ConsoleMode | **ON** ("Game mode enabled", status 1) | 2560x1440 @165: avg 6.388, p99 12.05, **max 319** (one stall during activation), 156.5 fps |
| `gm-open-EmbedWait-k` | (c) `Contents/MacOS/wine` = copy of the loader (with an `ntdll.so` symlink beside it), wait + exec + kick | same pid 27684, executable path inside the .app | "NF-EmbedWait", Foreground | Identified, Frontmost, FullScreen, ConsoleMode | **ON** | 2560x1440 @165: avg 6.060, p99 11.14, max 34.1, 165.0 fps |

In every Wine run, Wine's helper processes (the prefix's `explorer.exe`/`services.exe` etc., executable `lib/wine/x86_64-unix/wine`) registered with LaunchServices as **`BackgroundOnly`**, so they never add a Dock icon.

**Findings [A1]:**

1. **A plain `wine` process is never identified as a game.** Wine's loader embeds its own plist, which has no games category, so a launcher that spawns `wine` directly never gets Game Mode (`gm-wine-direct`). This confirms doc 06's concern.
2. **`exec()` keeps the LaunchServices registration.** Same pid, same bundle ID and name, so the Dock and Cmd-Tab show the bundle's name and icon.
   - **But an immediate `exec()` races gamepolicyd:** it logged the exec as an exit, 2 ms after identifying the process (`gm-open-Exec`).
   - **Waiting until gamepolicyd has identified the stub before exec'ing fixes this.** The stub polls `com.apple.system.game_mode_status_changed` through `notify_register_check`/`notify_get_state`, then sleeps 50 ms. The identity then survives the exec, and Game Mode turns **on** once the window is fullscreen and frontmost (`gm-open-ExecWait-k`).
   - Caveat: the stub watches a *global* key. If another game is already running, the key is already non-zero and the wait returns at once. The product needs a per-pid signal (see §1.5).
3. **`posix_spawn` + wait never reaches "on".** The stub pid holds the game identity and even FrontmostGrant, because LaunchServices attributes the child's window to the bundle. But FullScreenGrant follows the pid that owns the fullscreen window, which is the child, and that pid is not an identified game. This matches Apple DTS's statement that Game Mode does not migrate to a child's windows.
4. **The bundle-embedded loader (doc 06 option B) works with exec.** `Contents/MacOS/wine` is a byte copy of `lib/wine/x86_64-unix/wine`. Wine's loader finds the rest of the runtime through a sibling `ntdll.so` symlink. The process then reports its executable path *inside* the .app and reached Game Mode **on**.
5. **Dock and Cmd-Tab show one entry** with the bundle's `CFBundleName` in every bundled variant, including spawn. LaunchServices binds the child that checks in to the bundle launch.
   - The bundle's `.icns` was used. Wine replaces the Dock icon only when the exe has an `RT_GROUP_ICON`, and `d3d11tri.exe` has none (doc 06 §2). I did not check this visually; see §1.1.
6. **Activation is not guaranteed.** When the user is typing in another app, macOS 26 refuses the launch-time activation. The game then renders fullscreen behind the frontmost app with Game Mode "paused", until a Dock click or a `NSRunningApplication.activate` from a process that may activate (`gm-open-ExecWait`, `gm-open-Spawn`).
7. **Quitting:**
   - In 5 of 6 bundled runs the app left the Dock within about 40 ms of the last frame (`Game exited via exit event`).
   - In `gm-open-EmbedWait-k` the process lingered **15 s** after its last frame: the fullscreen session ended at 19:08:13.7 and the exit came at 19:08:28.7, with Game Mode back at "paused" and the Dock icon still present.
   - The spawn variant's stub exited with the child's status (0) right after the child.
   - Not tested in attempt 1: Cmd-Q from the app menu or Dock, and quitting the stub separately.

### 1.4 Launcher-style launches without LaunchServices [A2, windowed]

- **Question.** Can the main app spawn the game process itself, keeping stdout/stderr and the pid, and still get game identity? Attempt 1 only tested `open`.
- **Command:** `HARD_TIMEOUT=45 WATCH=12 bash spikes/native-feel/tools/variant.sh <Variant> <tag> loader|patched|wine`.
  - The game is `d3d11tri.exe --frames 300` (windowed 1280x720, vsync on), started from a non-LaunchServices shell with the env above.
  - The built-in 120 Hz panel was main.
- **Snapshot timing.** `gmwatch` now takes the `lsappinfo`/window snapshot as soon as a spike window is on screen. Before that change, the `w-patched-direct`/`-direct2` runs missed it.

| Tag | What was spawned | gamepolicyd | LaunchServices identity (Dock / Cmd-Tab) | Frames |
|---|---|---|---|---|
| `w-loader-EmbedCopy` | `NF-EmbedCopy.app/Contents/MacOS/wine d3d11tri.exe …` (loader copy inside a bundle whose Info.plist has the games keys), run directly | **`Found game GameProcess("wine", pid=62603, labelReason=infoPlist)`** → IdentifiedGameGrant, "paused" | (snapshot missed; see `w-direct-*` below) | avg 7.815, p99 12.95, 128 fps |
| `w-patched-direct3` | `cx-gptk-patched/bin/wine …`: loader whose embedded `__TEXT,__info_plist` was rewritten with `LSApplicationCategoryType`=games, `LSSupportsGameMode`, its own bundle ID and name (doc 06 option A) | **nothing** (never identified; 3 runs) | "wine", `bundleID=NULL`: the embedded plist is ignored, and the CX original's `com.codeweavers.CrossOver.wineloader` / "CrossOver-Hosted Application" is never shown either | avg 7.896, p99 16.65 |
| `w-wine-appname` | plain `cx-gptk/bin/wine` with `WINEPRELOADERAPPNAME='NF Named Game'` (the CX loader contains a "bundle name padding" rewrite keyed on this variable) | nothing | still "wine", `bundleID=NULL` | avg 7.906 |

**Findings [A2]:**

1. **Bundle placement is what matters, not how the process was launched.** A loader binary that lives in `<App>.app/Contents/MacOS/` is identified from that bundle's Info.plist (`labelReason=infoPlist`) even when a plain parent process spawns it with no LaunchServices launch. So the main app can spawn per-game shim bundles directly and keep full supervision.
2. **Doc 06 option A (patching the loader's embedded plist) is dead on macOS 26.** LaunchServices and gamepolicyd ignore `__TEXT,__info_plist` for this x86_64 (Rosetta) loader: no identity, no name, no bundle ID. The same holds for the unpatched CX loader.
3. **CrossOver's `WINEPRELOADERAPPNAME` name hack does nothing in this build.** An unbundled Wine process always shows as "wine" in the Dock and Cmd-Tab.

**More launches [A2, windowed, same command]:**

| Tag | What | gamepolicyd | LaunchServices identity |
|---|---|---|---|
| `w-openbg-EmbedSpawn` | `open -g -W -n NF-EmbedSpawn.app`: the stub `posix_spawn`s the bundle's own `Contents/MacOS/wine` (loader copy) and waits | **two games:** the stub pid 67743 (`type=Application`, at launch) **and the child pid 67779** (`anon<wine>`, `labelReason=infoPlist`, 3.4 s later, when Wine's Mac driver started AppKit) | one entry "NF-EmbedSpawn", bundle ID of the .app, owned by the child; window owner "NF-EmbedSpawn" |
| `w-loader-Standalone` (1st run) | `NF-Standalone.app/Contents/MacOS/wine …` spawned directly; the bundle had just been created and was never launched | **not identified** | "d3d11tri", `bundleID=com.codeweavers.CrossOver.wineloader` |
| `w-loader-Standalone-2`, `w-loader-EmbedCopy-2` | same, second time | identified (`infoPlist`) | still "d3d11tri" / `com.codeweavers.CrossOver.wineloader` |
| `w-patched-realpath` | the patched loader through its real path, not the `bin/wine` symlink | not identified | "wine", NULL |
| `w-openbg-Standalone` | `open -g -W -n NF-Standalone.app`: **the standalone export layout**, with the runtime APFS-cloned into `Contents/Resources/wine` (1.2 GB apparent, about 0 B allocated), the loader copy in `Contents/MacOS/wine`, a relative `ntdll.so` symlink, an ad-hoc signature (inside-out, `codesign -v` OK) and the M1 stub (wait + exec) | stub pid identified at launch and **kept after exec** (no exit event); PASS, 122.9 fps | "NF-Standalone", bundle ID of the .app, executable `Contents/MacOS/wine`; helpers run from `Contents/Resources/wine/...` as `BackgroundOnly`. On this first LaunchServices launch, the stub's `main` started 1.65 s after gamepolicyd saw the launch (probably the first assessment of the large bundle; not investigated) |
| `w-loader-LoaderMain-1`, `-2` | **`NF-LoaderMain.app`, whose `CFBundleExecutable` is the loader copy itself (`wine`, no stub)**, spawned directly with args and env | identified on the **first** launch and again on the second (`infoPlist`) | **"NF-LoaderMain", `bundleID=io.github.dsgallups.wintomac.spike.loadermain`**; window owner "NF-LoaderMain" |

**What decides the identity [A2]:**

- **gamepolicyd keys on "this executable sits in `X.app/Contents/MacOS/` and `X.app`'s Info.plist has the game keys".**
- **LaunchServices (Dock name, Cmd-Tab, bundle ID, icon) uses the bundle only when the executable's name equals `CFBundleExecutable`, or when LaunchServices itself launched the bundle (the identity then survives `exec` and passes to spawned children).** Otherwise CoreFoundation treats the binary as a bare tool and falls back to the loader's embedded plist. Through the `bin/wine` symlink, or outside a bundle, that gives "wine" and NULL. Inside `Contents/MacOS` it gives CrossOver's `com.codeweavers.CrossOver.wineloader` with the Windows exe's base name ("d3d11tri"), which is CX hack 10913.
- **A bundle that was never registered may miss game identification on its first direct spawn** (`w-loader-Standalone` 1st run). Register a new shim with `lsregister -f` (or launch it through LaunchServices once) before relying on it. `NF-LoaderMain` did not need this, because its executable matches `CFBundleExecutable`.

**Two launch models therefore give full identity (name, icon, bundle ID, Game Mode eligibility):**

- **M1 "LaunchServices + exec stub":** `NSWorkspace.openApplication(at:configuration:)` (or `open`) on a bundle whose `CFBundleExecutable` is a small stub. The stub waits for identification and then `exec()`s the loader. Proven to reach Game Mode **on** in attempt 1.
- **M2 "direct spawn of a loader-as-main-executable shim":** `posix_spawn(<Game>.app/Contents/MacOS/<loader copy>, args, env)`, where the loader copy *is* `CFBundleExecutable`. There is no exec, so there is no race, and the parent keeps the pid and stdio. Windowed identity is proven here; fullscreen is in §1.5.
- The spawn-with-embedded-loader variant (`EmbedSpawn`) also gets its child identified, so a stub that spawns works too, as long as the child binary is in the bundle.

**Quitting [A2]:**

- **The standard quit request needs Automation consent.** For the Wine app, the quit Apple Event that Dock > Quit and `NSRunningApplication.terminate()` send to another process needs the user's Automation consent: `AEDeterminePermissionToAutomateTarget(<pid>, kCoreEventClass, kAEQuitApplication, askUserIfNeeded=false)` returned **-1744** (`errAEEventWouldRequireUserConsent`). `tools/quitapp.swift` therefore stopped without sending it (`q-loader-LoaderMain`).
  - Product consequence: wintomac cannot quit a game through Apple Events without a one-time Automation prompt. The launcher's "Stop" must use signals, Wine itself (`wine taskkill`, `wineserver -k`), or a request through the stub.
- **SIGTERM to the game pid** (`t-loader-LoaderMain`: `inputtest.exe --seconds 12` spawned M2-style, `kill -TERM` at +6 s): the process left LaunchServices within 1 s and gamepolicyd logged `Game exited`. Wine terminated the process without a WM_CLOSE: inputtest printed no summary.
- **Not tested, because it needs a human or an Accessibility grant:** Cmd-Q in the game, Dock > Quit, and the window close button. Wine's Mac driver turns these into WM_CLOSE / `ExitWindowsEx`-style requests (doc 06 §2). This process has no Accessibility or Post-Event grant (`AXIsProcessTrusted()=false`, `CGPreflightPostEventAccess()=false`), so I could not synthesise them.

### 1.5 M2 in fullscreen: Game Mode on with a directly spawned shim [A2, the one fullscreen run]

- **Command:** `bash spikes/native-feel/tools/fs-m2.sh`.
  - The script refuses to run while the screen is locked or when free memory is below 20%. Then, under the GUI lock, it runs `NF-LoaderMain.app/Contents/MacOS/wine d3d11tri.exe --fullscreen --frames 300` spawned from a plain shell, with `MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1`.
  - **Activation:** `KICK=2` waits until LaunchServices lists the bundle ID as running, then runs `open -b <id>` twice. This activates the existing instance and never launches a new one.
  - The built-in 120 Hz panel was main. The user had just unlocked the screen.
- **gamepolicyd (`fs-m2-LoaderMain`):**
  - `Found game ("wine", pid=83775, infoPlist)` at 20:14:38.159.
  - **`FullScreenGrant` to the same pid** at .474.
  - `FrontmostGrant` + `ConsoleModeGrant` at .716.
  - **`Game mode enabled` / status on** at .717, 0.56 s after identification.
  - At the end: the fullscreen session ended at 20:14:41.771, and `Game exited` followed 0.12 s later.
- **Identity:** `lsappinfo` showed `"NF-LoaderMain" (in front)`, `bundleID=io.github.dsgallups.wintomac.spike.loadermain`, Foreground, pid 83775. Wine's helpers were `BackgroundOnly`.
- **Verdict:** **M2 reaches Game Mode on.** A launcher can `posix_spawn` a per-game shim whose `CFBundleExecutable` is the Wine loader, and keep pid, stdio and exit-status supervision. No LaunchServices launch, stub or exec is needed.
- **Caveat:** activation came from `open -b`. Whether a child spawned by a frontmost wintomac activates itself without help was not tested. Plan for wintomac to call `NSRunningApplication(processIdentifier:).activate()` once the game is registered, from the active app, which may yield activation.

### 1.6 macOS relaunched a test bundle at login after the forced reboot [A1/A2]

- **What happened.** `NF-EmbedWait.log` holds a second run: `pid=651 ppid=1` at 19:12:03, 36 s after boot (`kern.boottime` 19:11:27). It exec'd `d3d11tri.exe --fullscreen --frames 1200` and rendered fullscreen at login (PASS, 140 fps).
  - No agent was running at that time. This is macOS "Reopen windows when logging back in" restoring an app that was running in the last saved session.
  - The stub's identification wait timed out (`game_mode_status=0 after 1507 ms`) while the system was still booting.
- **Product implication.** An exported game, or a game launched through LaunchServices, can be relaunched straight into fullscreen at the next login after a crash or forced shutdown. This happened here after a WindowServer hang.
  - The stub (or Wine's Mac driver) should call `-[NSApplication disableRelaunchOnLogin]`.
  - Alternatively, the stub should refuse to start the game when it was launched at login. Detect that from the LaunchServices launch context, or from system uptime below about 60 s, and show a "Resume <game>?" prompt instead.
  - Unverified: which of these suppresses the relaunch. Testing it needs a logout or reboot.

## 2. Retina mode and keyboard modifiers

### 2.1 RetinaMode [A2, windowed]

- **Commands:**
  - `bash spikes/native-feel/tools/reg.sh add 'HKCU\Software\Wine\Mac Driver' /v RetinaMode /t REG_SZ /d y /f`
  - optionally `… 'HKCU\Control Panel\Desktop' /v LogPixels /t REG_DWORD /d 192 /f`
  - then `GAME_ARGS="d3d11tri.exe --frames 300 --dpiaware 0|1" bash spikes/native-feel/tools/variant.sh LoaderMain <tag> loader`
  - Afterwards both values were deleted again and the baseline re-checked (`r-retina-off`).
- **What was read:** `desktop` (`EnumDisplaySettings`, current mode) and `dpi` (`GetDpiForWindow`) as the game sees them; the macOS window size in points from `winsnap`; frame times.
- **Caveat on window sizes.** The screen was locked during these runs (`CGSSessionScreenIsLocked=1` from 20:05), and windows stayed frozen at the 0.9× start of the window-open animation. Every point size from this period is therefore 0.9× the settled size. The table shows settled values (measured ÷ 0.9). The two unlocked runs, `w-patched-direct3` and `w-wine-appname`, measured 1280x752 pt directly for a 1280x720 client, which confirms the factor.

| Tag | RetinaMode | LogPixels | DPI awareness | Game sees `desktop` | Game sees `dpi` | macOS window (settled) | Meaning | Frames @120 Hz |
|---|---|---|---|---|---|---|---|---|
| `r-retina-off` | (unset) | (unset = 96) | per-monitor v2 | **1728x1117** | 96 | 1280x752 pt (1152x678 measured) | 1 Windows px = 1 pt = 2x2 physical px (blurry upscale on Retina) | avg 8.288, p99 14.12, 120.7 fps |
| `r-retina-y-lp96-da1` | y | 96 | per-monitor v2 | **3456x2234** | 96 | 640x393 pt (576x354 measured) | 1 Windows px = 1 physical px: a 1280x720 window is physically half-size | avg 8.289, p99 14.95, 120.6 fps |
| `r-retina-y-lp96-da0` | y | 96 | unaware | 3456x2234 | 96 | 640x393 pt | same (no DPI scaling at 96) | avg 8.288, p99 12.18 |
| `r-retina-y-lp192-da1` | y | 192 | per-monitor v2 | 3456x2234 | **192** | 640x393 pt | sharp, and the game is told to scale its UI 2x | avg 8.290, p99 15.98 |
| `r-retina-y-lp192-da0` | y | 192 | unaware | **1728x1117** (Wine virtualises the desktop) | 96 | 1280x752 pt | Wine upscales a DPI-unaware game 2x; behaves like Retina off | avg 8.292, p99 16.14 |

**Verdict:**

- RetinaMode changes the resolution the game sees, from 1728x1117 (points) to 3456x2234 (physical pixels) on the built-in panel.
- With `LogPixels=192`, DPI-aware games also get dpi 192, and DPI-unaware games are virtualised back to 1728x1117 and upscaled.
- Frame pacing is unchanged. All runs hold 120 Hz vsync, and the 1280x720 back buffer was the same throughout.
- The key is read once per process from the **global** `HKCU\Software\Wine\Mac Driver` key (doc 06 §1), so it is a per-prefix setting. Per-game prefixes make it per-game.
- Default it off. Fullscreen at 3456x2234 costs 4x the pixels of 1728x1117.
- Unverified: the 2560x1440 and 3440x1440 external displays (scale 1.0, where RetinaMode should change nothing), and how fullscreen mode lists change under RetinaMode.

### 2.2 Command/Option mapping [S + A2 partial]

- **[S] The CX lane's Mac driver has the knobs.** In `cx-gptk/lib/wine/x86_64-unix/winemac.so` (UTF-16 strings) I found `LeftOptionIsAlt`, `RightOptionIsAlt`, `LeftCommandIsCtrl`, `RightCommandIsCtrl`, `CaptureDisplaysForFullscreen`, `WindowsFloatWhenInactive`, `AllowVerticalSync`, `UsePreciseScrolling`, `UseConfinementCursorClipping`, `CursorClippingLocksWindows`, `OpenGLSurfaceMode`, `EnableAppNap` and `RetinaMode`. It also contains upstream's warning: "Both Command keys have been mapped to Control. There is no way to send an Alt key to Windows applications. Consider enabling LeftOptionIsAlt or RightOptionIsAlt."
  - None of these is set in a fresh prefix (`reg query 'HKCU\Software\Wine\Mac Driver'` → key not found), so all are at their defaults. Per doc 06 §4 that means Option does not act as Alt and Command keeps its historical mapping.
- **[A2] Not confirmed with `inputtest.exe`.** `inputtest.exe --seconds 12` ran fine under M2 (`q-loader-LoaderMain`: 2 raw devices, Wine's virtual HID mouse and keyboard `VID_845E`, `xinput1_4.dll`, `dinput8=ok`). But nobody pressed a key: `key_down=0`.
  - Synthesising key events needs an Accessibility/Post-Event grant (`CGPreflightPostEventAccess()=false`). Requesting one would put a TCC prompt on the user's screen, so I did not.
- **Manual test (about 2 minutes, needs the user at the keyboard):**
  1. Run `bash spikes/native-feel/tools/reg.sh add 'HKCU\Software\Wine\Mac Driver' /v LeftOptionIsAlt /t REG_SZ /d y /f`, and the same for `LeftCommandIsCtrl`.
  2. Run `GAME_ARGS="inputtest.exe --seconds 20" bash spikes/native-feel/tools/variant.sh LoaderMain k-modmap loader`.
  3. With the window focused, press left Option, left Command, right Option, right Command, then Option+F4 and Command+Q.
  4. Expected `[t] key down` lines: Option → `vk=0xa4` (VK_LMENU) as `syskey`; Command → `vk=0xa2` (VK_LCONTROL); with the defaults, Option → no Alt.
  5. Delete both values afterwards.

## 3. Fullscreen and frame pacing

### 3.1 What refresh rate Wine/DXMT sees [A1 + 02-graphics]

DXMT logs the mode it selects for `SetFullscreenState`:

- **`Setting display mode: 2560x1440@165`** in all 6 attempt-1 fullscreen runs, when the G32QC was main.
- **`Setting display mode: 1728x1117@120`** in the graphics spike's `fs-sik-d3d11-dxmt`, when the built-in panel was main.

So the ProMotion panel is reported as **120 Hz, not 60**, and the 165 Hz panel as 165. Both are the desktop's own mode (points, RetinaMode off), so there is no actual mode switch. `NSScreen.maximumFramesPerSecond` agrees (120 / 165 / 60, from `winsnap`).

### 3.2 Frame pacing [A1, A2, 02-graphics]

`d3d11tri` numbers are app-side intervals between `Present` returns (QPC). "HUD" numbers are the Metal HUD's per-frame display intervals (`MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1`, summarised by `spikes/graphics/hudstats.sh`).

| Run | Mode | Refresh | vsync | avg / p50 / p99 / max (ms) | fps | HUD avg / p99 |
|---|---|---|---|---|---|---|
| `gm-open-Spawn-k` [A1] | DXMT exclusive fullscreen | 165 | on | 6.009 / 6.068 / 11.16 / 16.4 | 166.4 | n/a |
| `gm-open-ExecWait` [A1] | same | 165 | on | 6.082 / 6.069 / 9.78 / 20.1 | 164.4 | n/a |
| `gm-open-EmbedWait-k` [A1] | same | 165 | on | 6.060 / 6.078 / 11.14 / 34.1 | 165.0 | n/a |
| `gm-open-ExecWait-k` [A1] | same (Game Mode turned on mid-run) | 165 | on | 6.388 / 6.068 / 12.05 / **319** | 156.5 | n/a |
| `gm-wine-direct` [A1] | same | 120 | on | 8.227 / – / 10.34 / – | 121.6 | n/a |
| `fs-sik-d3d11-dxmt` [02-graphics] | same, Sikarugir | 120 | on | 8.09 / 8.31 / 12.05 / 16.2 | 123.6 | **8.33 / 8.34** |
| `ctl-space` [A1] | native Metal, Space | 120 | on | 8.397 / 8.332 / 9.16 / 32.6 | 119 | n/a |
| `ctl-raised` [A1] | native Metal, raised borderless | 120 | on | 8.424 / 8.334 / 14.88 / 25.0 | 119 | n/a |
| `w-loader-*`, `r-*` [A2] (unlocked and locked) | windowed 1280x720 | 120 | on | 7.77–8.29 / – / 10.7–16.6 / 12.9–16.9 | 120.6–128.8 | n/a |
| `p-win-vsync1` [A2, **screen locked**] | windowed | 120 | on | 9.299 / 8.743 / 25.23 / 25.6 | 107.5 | 9.44 / 24.17 |
| `p-win-vsync0` [A2, **screen locked**] | windowed | 120 | **off** | 8.346 / 8.049 / 16.99 / 23.9 | 119.8 | 8.33 / 9.24 |
| `gptk-d3d11-dxmt-nv` [02-graphics] | windowed, unlocked | 120 | off | 3.00 / – / 16.57 / – | 333 | 5.66 / 16.67 |
| `p-win-vsync1-unlocked` [A2] | windowed, unlocked, M2 | 120 | on | 8.500 / 8.390 / 16.10 / 19.3 | 117.6 | 8.72 / 16.67 (p50 8.33) |
| `p-win-vsync0-unlocked` [A2] | windowed, unlocked, M2 | 120 | off | 3.119 / 0.710 / 14.55 / 16.9 | 320.7 | 5.80 / 9.53 (p50 8.33) |
| `fs-m2-LoaderMain` [A2] | DXMT exclusive fullscreen, M2, Game Mode on mid-run | 120 | on | 10.925 / 8.524 / 21.72 / **312.6** | 91.5 | 11.41 / 25.00 (p50 8.33) |

**Findings:**

- **Vsync-on DXMT fullscreen locks to the display's refresh rate:**
  - 165 Hz: p50 6.07 ms = 1/164.8 Hz.
  - 120 Hz: the HUD shows 8.33 / 8.34 ms, so display-side pacing is essentially perfect.
  - App-side p99 is 1.5–2 refresh intervals. That matches the native Metal control in the same raised-borderless style (p99 14.9 ms). In a native Space the control's p99 was tighter (9.2 ms).
- **One 319 ms stall** appeared at the moment Game Mode switched on, with the activation kick and the fullscreen-session change (`gm-open-ExecWait-k`). The other Game Mode on run (`gm-open-EmbedWait-k`) peaked at 34 ms. Expect a one-off hitch when Game Mode engages.
- **Windowed vsync-off is composited, so it cannot tear.** Unlocked it runs uncapped (320.7 fps app-side here, 333 in 02-graphics), while the HUD's display-side p50 stays at 8.33 ms: the compositor shows one frame per refresh and drops the rest. While the screen was locked, the window was occluded and macOS throttled it to the refresh rate (119.8 fps with vsync off) and degraded vsync-on to 107.5 fps.
  - Any benchmark harness must check `CGSSessionScreenIsLocked` and window visibility, or its numbers are meaningless.
- **Not measured: tearing in fullscreen with vsync off,** that is, direct-to-display with `displaySyncEnabled=NO`. It needs a second fullscreen D3D11 run, which this attempt's safety budget did not allow (§0), and visual inspection.
  - The Metal HUD log has no direct/composited field, so direct-to-display itself stays unproven by measurement.

### 3.3 Wine's fullscreen window: level-raised borderless, not a Space [A2]

- **What `winsnap` saw.** In `fs-m2-LoaderMain` (DXMT `SetFullscreenState`, `Setting display mode: 1728x1117@120`, which is the current mode), the game's only window was `layer=27, bounds=0,0 1728x1117`: a borderless window above the menu-bar level (24/25) covering the main display. The menu-bar window stayed listed underneath it, and no Space switch happened.
  - This is the "raised" style. §1.2 showed that macOS grants `FullScreenGrant` and Game Mode to that style exactly as it does to a native Space (`ctl-raised` vs `ctl-space`), and §1.5 confirms it for Wine itself.
- **Frame pacing in this run (vsync on, 120 Hz):** app avg 10.925 / p50 8.524 / p99 21.72 / **max 312.6 ms**, 91.5 fps over 300 frames. HUD avg 11.41 / **p50 8.33** / p99 25.00 ms.
  - The 312 ms stall falls exactly when activation and Game Mode engaged (20:14:38.7). It reproduces attempt 1's 319 ms in `gm-open-ExecWait-k`. Over a 2.5 s run it drags the averages down; steady state is 8.33 ms.
  - Whether the hitch comes from Game Mode's reconfiguration or from the activation/re-layering cannot be separated from these runs. `gm-open-EmbedWait-k` turned Game Mode on with only a 34 ms peak.
- **Native Space vs raised for frame pacing:** only the native control was measured both ways (p99 9.16 ms in a Space vs 14.88 ms raised, both locked to 120 Hz). Wine cannot request a Space without the green button. Forcing one would mean changing Wine's Mac driver, and the data so far does not justify that.
- **Not tested** (safety budget: one fullscreen D3D11 run): `CaptureDisplaysForFullscreen=y` (true exclusive capture), the green-button Space for a Wine window, fullscreen vsync off (tearing), VRR on the 165 Hz panel, and multi-monitor fullscreen on a non-main display.

## 4. Controllers [S + A2]

- **No controller is connected.** `ioreg -r -c IOHIDDevice` shows only Apple SPU sensor HIDs (vendor usage pages 0xFF00/0xFF0C). The inputtest runs report `xinput_pads_seen=0` and `dinput_devices_at_start=0`.
- **Which Wine backend each lane uses [S]** (`strings`/`otool -L` on `winebus.so`; `HKLM\System\CurrentControlSet\Services\winebus` has no overrides in the prefix, so code defaults apply):

| Lane | `winebus.so` backends | Notes |
|---|---|---|
| `cxg` (dappermint winecx-gptk 4.8.1, used here) | **IOHID only** | Logs "SDL support not compiled in!" and "UDEV support not compiled in!". Raw HID pass-through, with Xbox VID/PIDs marked as gamepads. No SDL mappings, no `SDL_GAMECONTROLLERCONFIG`, so no System Settings > Game Controllers remapping |
| `sik` (Sikarugir 11.0_1, primary CX lane) | **SDL2 + IOHID** | SDL is `dlopen`ed (`SDL_GameControllerOpen`, `SDL_GAMECONTROLLERCONFIG`, haptics). It needs `libSDL2-2.0.0.dylib` from the dylib provider (Gcenx `lib/` has it) |
| `ups` (Gcenx wine-devel 11.21) | SDL2 + IOHID | SDL2 bundled |

- **No lane uses Apple's GameController framework directly.** It is reached only through SDL. SDL2's macOS joystick driver uses GCController for MFi, Xbox and DualSense pads, which is also how macOS's per-app button remapping reaches games.
- **How detection would be tested:**
  1. Connect an Xbox Wireless (Bluetooth), a DualSense and an 8BitDo pad, one at a time.
  2. For each, run `GAME_ARGS="inputtest.exe --seconds 20 --rumble" bash spikes/native-feel/tools/variant.sh LoaderMain c-<pad> loader` on `sik` and on `cxg`.
  3. Record `xinput_pads_seen`, `dinput_devices_at_start`, the HID arrival lines (`raw device arrival`, VID/PID), button and axis events, and whether rumble fires on A.
  4. Repeat with `HKLM\System\CurrentControlSet\Services\winebus` `Enable SDL`=0 to compare SDL with IOHID. With both active, check that no pad shows up twice: winebus hides IOHID devices that SDL already claims only when `Map Controllers`=1.
  5. Hot-plug during the run.
  6. With Steam running in the prefix, confirm that Steam Input is off, or pads show up twice.
- **Verdict:** use `sik` (SDL2 + IOHID) for controller support, or ship SDL2 in every runtime. `cxg` as built cannot use SDL mappings. Controller detection is **unverified on hardware**.

## 5. Recommended launch and process model

### 5.1 Main app (wintomac launching a library game): M2, direct spawn of a per-game shim

1. **Shim bundle.** For each installed game, generate an internal shim bundle at `~/Library/Application Support/wintomac/shims/<game-id>.app`. It is hidden from the user and never placed in /Applications.
   - **Info.plist:** `CFBundleIdentifier=io.github.dsgallups.wintomac.game.<slug>`, `CFBundleName`/`CFBundleDisplayName` = the game's title, `CFBundleExecutable=<slug>`, `CFBundleIconFile` (from the PE icon), `LSApplicationCategoryType=public.app-category.games`, `LSSupportsGameMode=true`, `NSHighResolutionCapable=true`, `GCSupportsControllerUserInteraction=true`, `LSMinimumSystemVersion=15.0`.
   - **`Contents/MacOS/<slug>`:** an APFS `clonefile` of the pinned runtime's loader binary (`lib/wine/x86_64-unix/wine`, 14 KB on `cxg`).
   - **`Contents/MacOS/ntdll.so`:** a symlink to that runtime's `ntdll.so`, which is how the loader finds the runtime.
   - **Signing and registration:** sign the loader copy ad hoc, then the bundle (inside-out), then `lsregister -f` the bundle.
2. **Launch.** `posix_spawn` `Contents/MacOS/<slug> <game.exe> <args>` with the per-game env, from a user-interactive QoS context. wintomac keeps the pid, stdout/stderr pipes, exit status and process group, which matches doc 07's supervisor.
   - Then call `NSRunningApplication(processIdentifier:).activate()` once the app is registered, so the game becomes frontmost even if macOS refuses its own activation.
3. **Why M2 for the launcher.** It is proven to give the Dock and Cmd-Tab name, bundle ID and Game Mode **on** in fullscreen (§1.5). It has no exec race and needs no Automation or Accessibility grants.
4. **Stop button.** `SIGTERM` to the game pid (gone in under 1 s), escalating to `wineserver -k` for the prefix. A graceful close is `wine taskkill /pid` (WM_CLOSE). Never send quit Apple Events: they need Automation consent (§1.3).

### 5.2 Exported .app (launched from Finder, Dock or Spotlight): M1, LaunchServices plus exec stub

1. **`CFBundleExecutable` = `wintomac-stub`** (arm64 Rust, std-only, like `spikes/native-feel/stub`).
   - Standalone exports carry the runtime as an APFS clone in `Contents/Resources/wine` and a loader copy in `Contents/MacOS/wine` with a relative `ntdll.so` symlink. `NF-Standalone` proves the layout, signing and identity (§1.4).
   - Linked exports point the loader copy's `ntdll.so` symlink at wintomac's runtime.
2. **The stub:**
   1. reads its launch config;
   2. refuses an automatic login relaunch (§1.6) and calls `disableRelaunchOnLogin` if it links AppKit;
   3. **waits until gamepolicyd has identified it**, bounded to 1.5 s, then sleeps 50 ms;
   4. `exec()`s the embedded loader with args and env.
   - This keeps the LaunchServices registration (one Dock icon with the export's name and icon) and is proven to reach Game Mode **on** (`gm-open-ExecWait-k`, `gm-open-EmbedWait-k`).
   - An immediate `exec` loses Game Mode identity (`gm-open-Exec`).
3. **Fallback if the exec race is still flaky:** the stub `posix_spawn`s the **bundle-embedded** loader and waits.
   - The child is identified on its own (`w-openbg-EmbedSpawn`), and the stub can record the exit status, which an exec'd process cannot.
   - This is proven identified windowed, but not proven "on" in fullscreen.
   - **Never spawn a loader that sits outside the bundle**: the child is then not a game, and Game Mode stays "paused" (`gm-open-Spawn-k`).
4. **wintomac launching an export** should go through LaunchServices (`NSWorkspace.openApplication(at:configuration:)` with `arguments`/`environment`), so that it runs exactly the code path the user's double-click runs.

### 5.3 Settings defaults that came out of this spike

- **Fullscreen:** keep Wine's level-raised borderless window (layer 27). It gets `FullScreenGrant` and Game Mode like a native Space. Leave `CaptureDisplaysForFullscreen` off (untested). Do not force Spaces.
- **Retina:** `RetinaMode` off by default. Per-game opt-in sets `RetinaMode=y` + `LogPixels=192` in that game's prefix. Expect the game to see 3456x2234 on the built-in panel.
- **Frame cap:** vsync-on DXMT already paces at the display's refresh rate (120 on ProMotion, 165 on the external panel). Wine reports 120, not 60.
- **Expect a one-off ~0.3 s hitch when Game Mode engages.**
- **Controllers:** use an SDL-capable winebus. Sikarugir has SDL2 + IOHID; `cxg` is IOHID only.

## 6. Remaining unverified items

- Cmd/Option mapping with real key presses (§2.2): needs the user at the keyboard.
- Cmd-Q, Dock > Quit and the window close button for a Wine game (§1.3).
- Controller detection, rumble and SDL-vs-IOHID duplicates on real pads (§4).
- `CaptureDisplaysForFullscreen`, a green-button Space for a Wine window, fullscreen with vsync off (tearing), VRR, and fullscreen on a non-main display (§3.3).
- Whether a game spawned by a frontmost wintomac activates itself without help (§1.5).
- Whether `disableRelaunchOnLogin` or an uptime guard prevents the login relaunch (§1.6).
- The cause of the 15 s exit linger in `gm-open-EmbedWait-k` (1 of 7 bundled fullscreen runs).
- The cause of the ~0.3 s hitch at Game Mode engage.
- The Dock icon as rendered: the screen was not captured, because this process has no Screen Recording grant.

## Implications for the architecture

- **`wintomac-core` needs a `LaunchModel` seam with two implementations**, so the supervisor API (start, stop, stdout, exit status, wait-for-window) stays the same for both:
  - `DirectShim` (M2, default for the library). The process is our child.
  - `LaunchServicesStub` (M1, exports, and "launch export" from wintomac). The process is not our child: track it by pid/kqueue `NOTE_EXIT`, and get logs through a file.
- **A `shim` module** (bundle generator) owns the Info.plist keys, the icon pipeline output, the loader clone and `ntdll.so` symlink, inside-out ad-hoc `codesign`, and `lsregister`.
  - **Exports reuse it,** adding the stub as `CFBundleExecutable` and, for standalone exports, the runtime clone in `Contents/Resources`.
  - **Regenerate the shim** when the runtime pin changes, because the loader copy must match the runtime's `ntdll.so`.
- **The runtime-provider seam must expose "loader binary" and "ntdll.so" paths,** not only `bin/wine`.
  - Launching through `bin/wine`, a symlink outside any bundle, can never get game identity or a proper Dock name.
  - The approach works the same for any lane whose loader finds `ntdll.so` beside itself. Verified on `cxg`; Sikarugir and Gcenx still need a check.
- **Doc 06 option A (patching the loader's embedded plist) is dropped.** It has no effect on macOS 26.
- **The stub contract (`wintomac-stub`):**
  - bounded wait for identification, then exec;
  - stdout/stderr go to `~/Library/Application Support/wintomac/logs/<game>/`;
  - a login-relaunch guard;
  - no AppKit unless needed.
  - There is no per-pid API for "am I identified as a game". The stub watches the global `com.apple.system.game_mode_status_changed` key, which is already non-zero if another game is running. The stub must therefore treat the wait as best-effort, and a per-game recipe can force M1's spawn fallback.
- **Two separate grants are needed beyond identification:**
  - **Activation:** frontmost. wintomac must actively hand activation to the game. It cannot rely on the game's own activation, because macOS 26 refused it while the user was typing elsewhere.
  - **Fullscreen:** any window that covers the screen counts.
- **The UI should show the state.** Show "Game Mode: on / paused (not frontmost or not fullscreen) / not eligible" from the notify key while a game runs. This doubles as a diagnostic.
- **Benchmarks and CI.** The harness must refuse to measure while `CGSSessionScreenIsLocked=1` or the window is occluded: frame times were throttled while the screen was locked.
  - Automated key, quit and controller tests need either a human or an Accessibility/Post-Event grant on the CI runner.
  - Game Mode checks can be fully automated through the unified log and notify keys, as `tools/gmwatch.sh` does.
- **Wine process hygiene is part of the supervisor's job.** Attempt 1 may have left Wine helper processes alive at the time of the WindowServer hang (§0). After every game exit, run `wineserver -k` (or `-w` with a timeout) for that prefix, and sweep for processes that carry the prefix's `WINEPREFIX`.
