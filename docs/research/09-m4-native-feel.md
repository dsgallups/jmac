# M4 research: making games feel native (2026-11-09)

This report covers five research threads from the M3 attended sittings. It is research only. Nobody ran Wine, edited code or opened Steam account files. It is for the user and the M4 planner.

**Legend.**
- **[V]**: verified in source code, a log on this Mac, or official docs.
- **[I]**: inferred.
- **[U]**: unverified.
- **[S]**: secondary source (forum, press or community).

`$DEV` = `$HOME/Library/Application Support/wintomac-dev`. Repo paths are relative to `~/repo/wintomac-wt/int-m3`.

---

## Summary

1. **Valve's Play button breaks the renderer, and we know why [V].** A game started by the Steam client gets the client's Unix environment. No Windows-side trick can change that. Per-exe registry keys are a partial fix. A small "launch relay" that hands Play back to wintomac is the real fix.
2. **The Steam overlay is a timing problem, not a dead end.** Source games start Steam before they create their graphics device, so they get the overlay on a direct spawn. Unity games start it after, so they miss it. Measure this before building anything.
3. **Spooky's slow loading may not be the renderer.** Our own log shows a WineMetalGL bug that 3.8.0 fixed, and we pin 3.7.0. Rosetta's slow x87 maths is another suspect. A zero-artifact switch can test that. KosmicKrisp now makes upstream DXVK's D3D8 possible on macOS 26.
4. **Alien Swarm's "No Games Found" is almost certainly an empty list.** About 20 people play it worldwide. It is not a bug. A 5-minute console test confirms it.
5. **The Rosetta notice is real and will get worse.** Apple calls macOS 27 the final release to support Rosetta; after it, Rosetta continues only for "older, unmaintained gaming titles", and Wine is not known to qualify. Rosetta can also be missing today (a new Mac, or an upgrade to macOS 27.0/27.1; 27.2 keeps it), so a launch without it must lead to an install, not a failure. An ad-hoc, 64-bit-only arm64 lane looks possible. That corrects ARCHITECTURE.md:1770.

---

## 1. Valve's Play button (games started by the Steam client)

### What we know

**Verified [V]:**
- **Root cause.** Wine 11.0 starts a child process with fork plus exec. The child inherits the parent's Unix `environ`, and the Windows env block is never turned back into Unix env (Wine `dlls/ntdll/unix/process.c:403-444`; the only setenv loop is Android-only, `loader.c:1970-2003`).
- **What that blocks.** These are read from the Unix env with `getenv`: `WINEDLLOVERRIDES` (`loadorder.c:225`), `WINEDLLPATH` (`loader.c:363`) and Sikarugir's `WINEDLLPATH_{DXMT,DXVK,D9VK,D3DMETAL,CNCD}` (docs/spikes/01-runtime.md:157-166). So `-applaunch`, Play, or a Windows wrapper that sets env cannot deliver an EnvPrepend renderer.
- **The sitting failures match.**
  - Fallout Shelter from Play got Wine's builtin d3d11 (wined3d), with no DXMT. wined3d is FL 9_3 on every lane (docs/spikes/02-graphics.md:347), so Unity failed with "Failed to initialize graphics" (`$DEV/sitting/block2/notes.txt`, C4).
  - Red Eclipse 2 from Play ran in the Steam prefix, not its own prefix, on Apple GL. It showed blank icons and near-invisible text (notes D2; docs/ATTENDED_QUEUE.md:187). The exact cause of the visual defect is [U].
- **Per-exe registry keys work no matter who starts the game.**
  - Wine checks DLL load order in this order: env first, then `HKCU\Software\Wine\AppDefaults\<exe>\DllOverrides`, then the prefix-wide setting (`loadorder.c:273-300, 326-345`).
  - The client env names no renderer DLL today (`crates/wtm-model/tests/snapshots/contract__prefix_env_lines.snap`).
  - winemac reads `AppDefaults\<exe>\Mac Driver` keys: modifier keys, CaptureDisplaysForFullscreen and confinement. RetinaMode is deliberately prefix-wide (`macdrv_main.c:283-382`, comment at 375-377).
  - wined3d reads `AppDefaults\<exe>\Direct3D` (`wined3d_main.c:326-331`).
- **Cloud does not need the client.** AutoCloud ran after a direct spawn and uploaded Vault1.sav (ATTENDED_QUEUE.md:186, 195). So `-applaunch` is not needed for Cloud. The only path left that uses the client env is Valve's own Play button.

**What the registry can deliver for a game started from Play:**

| Renderer kind | Works from Play? |
|---|---|
| PrefixLink natives (WineMetalGL links, cnc-ddraw, a native DXVK-macOS) | Yes. Needs a prefix-wide link, a prefix-level `=b` default, and a per-exe `n,b`. |
| AddOnlyPath (plain WINEDLLPATH that only adds new DLL names) | Probably, if it is put on the client env [I, untested]. |
| EnvPrepend builtins (DXMT, builtin DXVK repack, D9VK, D3DMetal, CNCD) | Never. |
| Unix-side variables (DXMT_*, MVK_*, VK_*, ROSETTA_ADVERTISE_AVX) | Never. |
| Shim identity (Dock name, Game Mode) | Never. |

**Prior art:**
- **CrossOver and Sikarugir/Wineskin:** renderer switches apply to the whole bottle or wrapper. How CrossOver's "Auto" choice works inside Wine is [U].
- **Whisky (original):** applies env to the whole bottle. Steam launches ignore per-program settings (issue #600).
- **frankea/Whisky fork @3abfbae:** the closest prior art. It writes per-exe AppDefaults for every .exe in the install folder and pins Steam's own executables to builtin (`WineDLLOverrideRegistry.swift:24-39, 84-187`). Its comments describe basename collisions such as `Launcher.exe` (:248-255).
- **Proton:** uses a per-app compat tool, which the Windows client inside Wine cannot use. NotProton forces native Steam Play on macOS. It is experimental and supports only two pinned client builds.
- **Lutris:** restarted Steam for every launch. wintomac already rejected that (crates/wintomac-core/src/services/sessions/steam.rs:26-33).

**Hooks ruled out [V]:**
- IFEO "Debugger": Wine 11.0 does not implement it (`kernelbase/process.c:520-690`).
- A Mach-O helper started by Steam: Wine returns process handle 0 (`process.c:761-769`), so Steam cannot track it.
- Replacing the game exe: Steam's file verification undoes it.

**Partly verified [V/U]:**
- The Windows client supports `"<exe>" %command%` launch options (Special K's SKIF docs). They live in `userdata/<id>/config/localconfig.vdf`.
- How Wine's client expands `%command%` when the path has spaces is [U].

### Recommendation: two layers

**Layer 1: the per-exe AppDefaults floor (ships first).**
1. Add a contract test that the client env's `WINEDLLOVERRIDES` names no renderer DLL. The env outranks AppDefaults.
2. During reconcile, write keys for every .exe under each Steam-prefix title's install folder:
   - `DllOverrides` for PrefixLink renderers;
   - `Mac Driver` for the modifier keys, CaptureDisplays and confinement;
   - `Direct3D` for the wined3d renderer choice.
   Write offline when no wineserver runs, otherwise through OnlineRegExe.
3. Pin Steam's own executables to builtin, as frankea/Whisky does: steam.exe, steamwebhelper.exe, gameoverlayui*.exe, steamerrorreporter*.exe and steamservice.exe.
4. Link WineMetalGL into the Steam prefix with a prefix-level `opengl32=b` default and a per-exe `n,b`. Put its add-only WINEDLLPATH on the client env. This should fix Red Eclipse 2 from Play [I; test it].
5. Optional: a native DXVK-macOS PrefixLink might give Fallout Shelter FL11 from Play. This is unmeasured.

**Layer 2: the launch relay (the real fix).**
1. Ship a small GPL `wtm-relay.exe`. Build it with mingw like the testapps, store it read-only, and link it at `C:\ProgramData\wintomac\`. Keep it off any path ending in `\Tools\Launcher.exe`, so kernelbase does not add `--in-process-gpu`.
2. Set each managed title's launch option to `"C:\ProgramData\wintomac\wtm-relay.exe" %command%`, keeping any options the user already has. **This writes account userdata and needs a user decision (see the conflicts section).** The fallback is a "Copy Steam launch option" button the user pastes once.
3. On Play, the relay writes a request file holding the appid, argv and cwd. wintomac watches the folder with kqueue.
4. wintomac validates the request:
   - the title is installed;
   - the exe is under its install folder;
   - argv[0] matches a PICS launch entry.
   It never takes an exe or env from the request. It then launches through the normal `sessions` composer. That brings DXMT, the shim identity, Game Mode, the launch slot and the title's own prefix routing.
5. The relay waits for an ack and an exit code, writes a heartbeat, and exits with the game's exit code. Steam then tracks the whole session and runs AutoCloud at the real exit.
6. If the heartbeat lapses, wintomac stops the session. This is how Steam's Stop button works, because Steam kills the relay.
7. If no ack arrives within about 3 s, the relay runs the original command itself (today's behaviour, improved by the floor), and wintomac shows a notice.
8. Make "a wintomac listener runs whenever the client runs" an invariant. The CLI `steam client start` case needs fixing for this, or a `wintomac://` URL fallback.

**Record as Open items with seams, not decisions:**
- a native-Steam compat-tool lane (NotProton-style);
- an M7 runtime patch that lets ntdll choose `WINEDLLPATH_*` overlays per exe.

**New attended rows:**
- Fallout Shelter from Valve's Play: DXMT, Game Mode, Dock name, and Cloud after exit.
- Steam's Stop button ends the session.
- With no listener, the relay falls back within 3 s.
- Red Eclipse 2 from Play uses WineMetalGL.

### Effort
- Floor: 2-3 days.
- Relay: 1.5-2 weeks for one team. That covers the PE relay (about 300 lines of C), the store artifact, the core watcher, heartbeat and Stop handling, the fallback notice, the VDF writer, contract changes and one attended row.
- Native compat-tool lane: large; research only.

### Risks
- **Writing localconfig.vdf.** The schema is undocumented. The client reportedly ignores edits made while it runs, and may rewrite the file on exit [U]. User options must be kept, and tests must use fixtures only.
- **`%command%` under Wine.** Quoting of paths with spaces is [U]. Per SKIF's docs, Steam rewrites `steam_appid.txt` in the working directory.
- **Steam tracks the relay, not the game.** If the relay dies early, AutoCloud runs while the game is still running (R21).
- **Fallback quality.** With no listener, the game runs degraded: floor only, no Game Mode.
- **Trust.** Any process in the Steam prefix can drop a request file. Accept only an appid plus argv, cap the size, and allow one session per title. Scoped drives are not a boundary (see side findings).
- **AppDefaults keys by basename.** `Launcher.exe`, `Game.exe` and `UnityCrashHandler64.exe` collide across titles. Detect collisions and remove keys on uninstall.
- **PrefixLink in the shared prefix.** A wrong `=b` default or wrong Steam-exe pinning could bring back the black Valve window.
- **Prefix mismatch.** A title routed to its own prefix (Red Eclipse 2) runs there through the relay, while AutoCloud reads the Steam prefix's save paths. That gives stale or empty Cloud saves (R21, MigrateSaves).
- **Client updates.** They could change launch-option behaviour. Add a relay canary to the client-bump procedure.

**Sources:**
- Wine 11.0: https://github.com/wine-mirror/wine/blob/wine-11.0/ files `dlls/ntdll/unix/{process,loader,loadorder,env,file}.c`, `dlls/kernelbase/process.c`, `dlls/winemac.drv/macdrv_main.c`, `dlls/wined3d/wined3d_main.c`.
- frankea/Whisky @3abfbae: https://github.com/frankea/Whisky
- Whisky: https://github.com/Whisky-App/Whisky and issue #600.
- Proton: https://github.com/ValveSoftware/Proton/blob/proton_10.0/proton
- Lutris v0.5.9.1: `winesteam.py:416-460`.
- SKIF: https://github.com/SpecialKO/SKIF
- NotProton: https://github.com/NotProtonNot/NotProton
- CrossOver Advanced Settings: https://support.codeweavers.com/en_US/advanced-settings-in-crossover-mac
- Repo: docs/ARCHITECTURE.md:886-952, 1097-1111, 1243-1245.

---

## 2. Steam overlay (Shift+Tab)

### What we know

**Verified [V]:**
- **A direct spawn can get the overlay.** Alien Swarm (Source engine, wined3d-gl, direct shim launch) started the overlay UI process, which attached to swarm.exe. Evidence: `Steam/logs/gameoverlay_ui.txt:1-5` and `gameprocess_log.txt:201` in the steam-local-67e29fb3 prefix. Whether it was visible on Shift+Tab is [U], because nobody pressed it.
- **Valve's docs:** outside the client, the overlay loads at `SteamAPI_Init` and must load before the game creates its D3D/GL device (https://partner.steamgames.com/doc/features/overlay). The overlay DLL also carries other in-game Steamworks features (Valve staff, SteamClientBeta thread).
- **The overlay's hook engine already fails on some Wine code.** It logged "Failed hooking FlashWindow()" (`gameoverlay_renderer.txt:8-9`). Wine bug 24064 was the 32-bit version of this, fixed in 1.7.18.
- **The CrossOver lineage expects the overlay UI to run.** Sikarugir's ntdll puts gameoverlayui*.exe on the skip list, so the UI draws through wined3d while the game uses DXMT or D3DMetal (`strings` on the runtime ntdll.so; docs/spikes/01-runtime.md:158).

**Inferred [I]:**
- **Why Fallout Shelter shows nothing.** Unity runs scripts only after the renderer is set up (Steamworks.NET FAQ). So the overlay arrives after DXMT's device exists and never hooks Present.
- **Consistent evidence.** C7 saw no gameoverlayui with the overlay setting on (0/25 samples) or off (0/6) (`$DEV/sitting/block2/notes.txt:21-25`).
- **The DLL does reach game processes.** It loaded in the game's child steamerrorreporter64.exe. Whether it was mapped in FalloutShelter.exe was not recorded, because the log is rewritten on each attach.

**Unverified [U]:**
- Whether the D3D11/DXGI Present hooks work on DXMT or D3DMetal code.
- Whether the Vulkan overlay layer loads under Wine's vulkan-1. Probably not.
- What "Failed creating CEF paint event: 2" means.

**What others do:**
- CrossOver and Whisky just launch from the client, and reliability has been poor for years [S]. Wine bug 51310 reports stutter and FPS loss from the overlay DLL.
- Proton hooks at the native GL/Vulkan level through LD_PRELOAD. The Mac equivalent needs a Proton-style steamclient bridge, which does not fit our design.

### Recommendation
Do not build an injector yet. Treat the overlay as best effort through `SteamAPI_Init` on a direct spawn.
1. **Diagnostics (0.5 day).**
   - Record `overlay=absent|loaded|ui` in outcome.json at first window and at exit. Check whether the overlay DLL is mapped in the leader process and whether gameoverlayui is running.
   - Copy `Steam/logs/gameoverlay_renderer.txt` into the session folder as soon as the game attaches.
2. **Attended check (30-45 min):**
   - Alien Swarm with Shift+Tab on wined3d-gl;
   - the same title on DXVK-macOS;
   - a D3D11 title that starts Steam before its device, on DXMT and on D3DMetal.
   Read the renderer log for hook results.
3. **Product stance.**
   - Direct spawn stays the default.
   - The UI says "Steam overlay may be unavailable for this title" when the diagnostic reads absent or loaded without the UI.
   - Recipes may opt into `steam.launch = "applaunch"` where the overlay matters more than Game Mode identity and the planned renderer.
   - Per-game overlay-off (`gameoverlayrenderer64=d`) only where needed, because some games will not start without the DLL (Wine 51310).
4. **Injector (optional).** Build it only if step 2 shows the overlay draws correctly on DXMT and D3DMetal once it is hooked in time. It would start the game suspended, load Steam's overlay DLL into it by remote thread, then resume it. Make it opt-in per recipe and limit it to the Steam prefix.
5. **Housekeeping.**
   - Re-record MILESTONES.md:833 as "not hooked on a Unity title: hook timing", not "direct spawn cannot hook".
   - steamerrorreporter64.exe is classed as a game process (`crates/wtm-supervisor/src/procs.rs:63-64` lists only gameoverlayui). Decide whether it should be Steam class.

### Effort
- Diagnostics: 0.5 day. Attended check: 30-45 min.
- Injector: 3-5 days plus 1-2 sittings, with upkeep whenever Valve updates the DLL.
- Ruled out:
  - client launch with per-exe DLL placement: 3-4 days, and it loses Game Mode identity;
  - native overlay bridge: weeks of work.

### Risks
- Overlay visibility after the hook is untested even on Alien Swarm.
- The Unity timing explanation rests on a FAQ plus the observed behaviour.
- Hooks may fail, or crash, on DXMT or D3DMetal.
- Turning the overlay on more widely may cost frame rate (Wine 51310; CodeWeavers forum on 64-bit bottles [S]).
- An injector depends on undocumented Valve behaviour and changes process lineage, which affects the Dock name, Game Mode and hand-off tracking.

**Sources:**
- https://partner.steamgames.com/doc/features/overlay
- https://steamworks.github.io/faq
- https://bugs.winehq.org/show_bug.cgi?id=24064 and https://bugs.winehq.org/show_bug.cgi?id=51310
- https://github.com/3Shain/dxmt/issues/141
- Proton commit 6a9e719119.
- Local logs: `$DEV/home/prefixes/steam-local-67e29fb3/pfx/drive_c/Program Files (x86)/Steam/logs/{gameoverlay_ui,gameoverlay_renderer,gameprocess_log}.txt`.
- Repo: docs/ARCHITECTURE.md:690, 1241-1245, 1264.

---

## 3. D3D8: Spooky's Jump Scare Mansion loads slowly

### What we know

**Verified [V]:**
- **The run.** It used wined3d over WineMetalGL 3.7.0 (session `env.redacted`). The first window appeared 3.09 s after spawn, then "Now Loading..." stayed for about a minute (`$DEV/sitting/block2/notes.txt:18`). **Nothing was profiled; the bottleneck is unmeasured.**
- **A known WineMetalGL bug appears in our own log.** Session 1794194712052-000 `wine.log` has "Failed to wait for command fence", which is WineMetalGL bug #84. 3.8.0 fixed it, and we pin 3.7.0 (catalog/renderers.toml:70-76). 3.9.0 x86_64: `sha256:1c17a7f4…72513`, LGPL-3.0+.
- **x87 acceleration is already shipped.** WineMetalGL's x87sidecar is in our 3.7.0 tree. It is off by default, and `WINEMETALGL_X87=1` turns it on (`src/wine/unix/unix_x87.c:64-75`). WineMetalGL's notes say it took Quake 4 from 24 to 62 fps.
- **Upstream DXVK's D3D8 cannot run on stock MoltenVK.** It needs geometry shaders and other features MoltenVK 1.4.2 lacks. The MoltenVK geometry-shader PR #2786 is still open. The spike confirmed this (docs/spikes/02-graphics.md:108-132).
- **KosmicKrisp changes this.**
  - Khronos's MoltenVK README now says MoltenVK is deprecated and recommends KosmicKrisp.
  - An x86_64 KosmicKrisp build exists: Sikarugir-App/mesa-kosmickrisp release 20261102, `sha256:535aef59…cc4d035`, MIT. It is a CI build of shadPS4's Mesa fork.
  - It exposes every feature DXVK needs (`kk_physical_device.c` at shadexternals/mesa@1c853169).
  - It lacks graphics pipeline library, so expect a stutter the first time each shader compiles.
  - It needs macOS 26 or later. The product minimum is 15.0.
  - This contradicts ARCHITECTURE.md:985 ("Never: KosmicKrisp on x86_64 lanes").
- **Sikarugir's own default for DirectX 8 and 9 is D9VK on KosmicKrisp** (Sikarugir README; Template 1.0.14/1.0.15).

**Inferred [I]:**
- **Rosetta's slow x87 maths may be the real cost.** The GameMaker 8 runner is plausibly x87-heavy. The dmsynth "Underrun detected" spam is probably a spurious Wine message (bug 57575), not a sign the CPU was starved.
- **`d3d8.batching` in dxvk.conf (v3.1.1:955-966) fits GameMaker's many small draws.** Untested.

**Considered and not recommended:**
- metalsharp DXVK-MacOS: needs its own MoltenVK fork, whose licence is unclear (built from an AGPL repo, labelled Apache-2.0), and it shipped 3 releases in 6 days.
- d8vk standalone: superseded by DXVK 2.4.
- d3d8to9: moves the problem to D3D9, which needs the same driver features.
- d9mt: no releases.
- rosettax87: needs SIP changes.
- wined3d-VK is already step 2 of the D3D8 chain, with an unmeasured gain.

### Recommendation
1. **Bump WineMetalGL to 3.9.0.** It fixes the fence bug in Spooky's log.
2. **One attended A/B (about 15 min, both locks).** Time "Now Loading" and in-game fps in four cases:
   - wined3d-GL as today;
   - wined3d-GL with `WINEMETALGL_X87=1`;
   - wined3d-VK;
   - DXVK on KosmicKrisp.
   If x87 alone fixes it, keep wined3d-GL with X87 for GameMaker titles.
3. **Add DXVK 3.1.1's d3d8/d3d9 on KosmicKrisp as an experimental lane.**
   - DXVK 3.1.1 is already pinned (`sha256:40565b4a…`, Zlib). KosmicKrisp is one new artifact.
   - PrefixLink d3d8/d3d9 with per-launch `d3d8,d3d9=n,b`, and point `VK_DRIVER_FILES` at KosmicKrisp's ICD.
   - Gate it on min_macos 26 and x86_64.
   - Promote it ahead of wined3d-GL only after a `d3d8tri32` readback PASS and the Spooky's A/B.

### Effort
- 1-2 agent days plus a 15-minute sitting.
- WineMetalGL bump: about half a day with canaries.
- Contract change: the §10.2 "Never" row.

### Risks
- The renderer may not be the bottleneck, so DXVK alone may barely shorten the load.
- DXVK loads no OpenGL, so it loses the x87sidecar. x87 help on Vulkan would need Sikarugir's `ROSETTA_X87_PATH` hook [U].
- The KosmicKrisp build is young, from a fork, and its pin will churn. Its shader compiler runs under Rosetta.
- 32-bit WoW64 Vulkan on KosmicKrisp has never been measured here. MoltenVK 1.4.0 once broke every 32-bit path.
- DXVK 3.x reports an AMD GPU to the game.
- The catalog marks dxvk-3.1.1 `redistributable = false` although Zlib allows it. Flipping that is a policy decision.

**Sources:**
- WineMetalGL releases and issue #84: https://github.com/metalsharp/WineMetalGL/releases
- MoltenVK README and PR #2786: https://github.com/KhronosGroup/MoltenVK
- KosmicKrisp build: https://github.com/Sikarugir-App/mesa-kosmickrisp/releases/tag/20261102
- KosmicKrisp source: https://github.com/shadexternals/mesa/blob/1c853169eff74d19a521094ac26964acb4652e93/src/kosmickrisp/vulkan/kk_physical_device.c
- DXVK: https://github.com/doitsujin/dxvk/blob/v3.1.1/src/dxvk/dxvk_device_info.cpp
- Sikarugir: https://github.com/Sikarugir-App/Sikarugir
- Repo: catalog/renderers.toml:70-76, 114-120; catalog/selection.toml:85-92; docs/ARCHITECTURE.md:985, 1071.

---

## 4. Alien Swarm multiplayer: "No Games Found"

### What we know
- **Almost nobody plays it [V].** SteamCharts on 2026-11-09 showed 20 current players and a 24 h peak of 40. Monthly averages ran 14-25 over the past year. The community moved to Reactive Drop (563560), which averages 128-161.
- **The browser shows only nearby lobbies with free slots [V].** The game's own header says "Campaigns near you with space available to join." (`swarm/resource/basemodui_english.txt:1000`). Steam's default lobby search is regional, and the game has no cvar to widen it.
- **The Wine Steam client was online for the whole run [V].** `connection_log.txt` shows it logged on from 22:49:11 to 22:52:18, covering the 22:49-22:51 game run. Lobby search goes through the client, with no inbound port involved.
- **The firewall is irrelevant [V].** It is off, and it only filters inbound traffic.
- **Not proven [U]:** that the lobby search actually completed under Wine. We found no current report of Steam lobby browsing being broken under Wine.

### Recommendation
- **Do not record this as a bug.** In the row 37 notes, write: "630 multiplayer untested; 'No Games Found' expected: about 20 players, nearby-only browser, client logged in throughout."
- **At the next sitting, run one 5-minute console test.**
  - Launch with `-- -console -condebug +developer 1`.
  - Browse Play Online.
  - Create a public online lobby.
  - Run `mm_debugprint`, then quit.
  - Grep `swarm/console.log` for `Received %d search results` and `CreateSession failed`.
- **Reading the result:**
  - "Received N" plus a created lobby: matchmaking works.
  - No "Received" line, or "CreateSession failed": file a finding.
- **Stronger checks if needed:** a friend joins through the Steam friends list, or use Reactive Drop as a control.
- **This does not block row 37 or M3.**

### Effort and risks
- Effort: about 5 minutes attended, plus 1 minute of grep.
- "Received 0" alone could also mean a failed request; that behaviour comes from a later CS:GO version of the same library. The lobby-creation step removes this doubt.
- A public lobby could let a stranger join, which is unlikely.
- `+developer 1` draws developer text on screen.

**Side notes [U cause]:**
- The Wine Steam client logs LAN-discovery socket failures (port 27036, "10048") in every session. They may matter for LAN play.
- A TOS assert appears in steamnetworkingsockets.
- `CAPIJobRequestUserStats - Server response failed 2` appears after each launch. That is achievements and stats; check them separately.

**Sources:**
- https://steamcharts.com/app/630
- https://partner.steamgames.com/doc/features/multiplayer/matchmaking
- hl2sdk swarm `vfoundpublicgames.cpp:31-34, 158-196`
- ReactiveDrop `rd_lobby_utils.cpp:355`
- https://bugs.winehq.org/show_bug.cgi?id=25247
- `$DEV/sitting/row37/notes.txt:25`
- crates/wintomac-core/src/services/compat.rs:292-295

---

## 5. The Rosetta notice and Apple's cut-off

### What we know

**Verified [V]:**
- **Apple's timeline.** Apple calls macOS 27 the "Final release to support Rosetta": Intel-only apps stop running after it, and Rosetta continues only for "older, unmaintained gaming titles" (https://developer.apple.com/news/?id=w5ngl9k2, 2026-09-01; https://support.apple.com/en-us/102527). Apple's pages do not name the next release; "macOS 28" is the press's wording [S]. macOS 27 shipped 2026-09-14 [S]; its successor is expected around autumn 2027 [S]. The test Mac is on 26.6.2.
- **The games subset.** Apple has published no criteria for what counts as a game. Asked about Wine and CrossOver, an Apple engineer would only say that x86_64 macOS games keep working (forums thread 830692). The beta-only `game-test-tool` warns that non-game processes may crash. A Wine stack has non-game x86_64 processes: wineserver, the Steam client shim and Wine services. **Assume the subset does not cover wintomac [I]** until a canary shows otherwise.
- **The notice.** The user saw: "Support Ending for Intel-based Apps … 'steam-client-67e29fb3' includes a component that will not work with a future release of macOS" (`$DEV/sitting/block6/notes.txt:15`). It names the shim's file name, not its display name. Every shim's main executable is the x86_64 Wine loader (`crates/wtm-shim/src/lib.rs:11`). There is no opt-out, and no product we found hides the notice.
- **Upgrades to macOS 27.0 and 27.1 did not restore an existing Rosetta install** (release note 163213094). **macOS 27.2 fixed that:** "Rosetta is no longer removed when upgrading to macOS 27" (Apple enterprise notes, https://support.apple.com/en-us/148830, page dated 2026-10-26; MacRumors 2026-10-26 [S]). Rosetta can therefore still be missing on a new Mac or after a 27.0/27.1 upgrade. (Corrected 2026-11-09 after a check of Apple's pages; the first version of this report said every macOS 27 upgrade removes it.) System Settings lists Intel apps with a "Move to Trash" button [S: Macworld], so our shims will likely show up there [I].
- **Doctor's fallback probe could give a false negative.** It runs `arch -x86_64 /usr/bin/true` (`crates/wtm-diag/src/probe.rs:81`), which breaks if system binaries lose their x86_64 slice [U].
- **arm64 Wine on macOS is now possible.** Brendan Shanks of CodeWeavers said so on wine-devel (2026-08-07). The full feature set needs `com.apple.developer.cross-architecture-support`, which only paid teams can get (Apple DTS, forums thread 845976).

**Verified per a README, not tested by us:**
- MetalSharp-Wine's ad-hoc build runs x86_64 Windows programs through FEX (ARM64EC) on macOS 15+ with **no entitlement**. Its limits are 64-bit only, 16K pages, relocated KUSER_SHARED_DATA and software TSO.
- 32-bit (i386) games, 4K pages and hardware TSO need the paid entitlement.
- **This corrects ARCHITECTURE.md:1770** ("Stay ad hoc: ARM64 lanes filtered out").

**Inferred [I]:**
- The translator seam (`crates/wtm-model/src/runtime.rs:60`) is per runtime. On arm64 Wine the backend depends on the guest architecture:
  - x86_64: FEX via ARM64EC (ad hoc is fine);
  - i386: FEX or Box64 via WoW64 (needs the entitlement);
  - arm64: native.
- Other gaps:
  - `Bitness` has no Arm64 (`platform.rs:57`).
  - `LaneCaps` needs page size, TSO, KUSER_SHARED_DATA relocation and D3DMetal flags.
  - Env quirks need translator scoping.
- An entitled loader cannot be per-game ad-hoc signed. So an entitled lane probably loses the per-game Dock name and Game Mode identity, and needs a fixed signed loader bundle.

**What others do:**
- CrossOver has an ARM64 preview: no D3DMetal, testing only. Its release target is reported as CrossOver 27 or 28 (sources disagree).
- MetalSharp v1.0.0 ships both an x86_64 build and an arm64+FEX build.
- Sikarugir is undecided.
- Whisky is archived.

### Recommendation
1. **Now (M3/M4).**
   - Ship help/FAQ text for the notice, linked from the welcome screen, /diagnostics and doctor. A draft is below.
   - Run doctor's Rosetta check on every app start.
   - Map "Bad CPU type" (EBADARCH) at spawn to a typed `RosettaMissing` error that runs the existing Install Rosetta flow, then re-warms the template and shims (R25).
   - Replace the `/usr/bin/true` probe with a wintomac-owned x86_64 probe.
   - Treat shim file names as user-visible. Use friendlier names only if path-keyed state allows it.
2. **Correct ARCHITECTURE §20 and the Developer Program row (:1770)** through the contract-change process.
3. **Before M9, refine the seam:**
   - make the translator per guest architecture;
   - add `Bitness::Arm64` and reject 32-bit games on an ad-hoc arm64 lane based on the PE machine type;
   - add the new `LaneCaps` flags;
   - scope env quirks by translator;
   - add a `LaunchModel` variant for a fixed signed loader.
4. **Spike (attended, user-approved, on a spare volume).**
   - Build the ad-hoc 64-bit arm64+FEX lane from the LGPL Wine and MIT FEX sources.
   - Compare it with Rosetta on 2-3 titles.
   - Run a `game-test-tool` canary on the first beta that has it. It needs sudo and a reboot, so the user runs it.
5. **Decide on the Apple Developer Program before the macOS 28 betas (around WWDC, June 2027).** 32-bit games are the ones at risk. Watch FB25187024.

**Draft user copy [I]:**
> macOS may say "Support Ending for Intel-based Apps" about a wintomac launcher such as steam-client-67e29fb3. These are wintomac's hidden per-game launchers. Windows games currently run through Apple's Rosetta translator, so macOS flags them. Nothing is broken and you don't need to do anything: games keep working on macOS 26 and 27. Apple says that after macOS 27, Rosetta continues only for certain older games, and has not said whether that covers Windows games. wintomac is preparing a version that doesn't need Rosetta and will move your games and saves over when it's ready. If a launcher is moved to the Trash, wintomac rebuilds it the next time you play. If Rosetta isn't installed (a new Mac, or an upgrade to macOS 27.0 or 27.1), wintomac will offer to install it.

Do not promise that the games subset covers wintomac. Do not advise turning off notifications or SIP. Do not try to hide the notice.

### Effort
- Messaging, doctor and Rosetta reinstall: S (1-2 days; the new doctor key is a CLI contract change).
- Seam refinement: M (3-5 days).
- arm64+FEX spike: L (1-2 weeks).
- Full M9 lane: XL.
- An entitled i386 lane: XL, plus $99 a year and a shim redesign.

### Risks
- The subset criteria are unknown.
- The ad-hoc arm64 lane is 64-bit only, so 32-bit games are lost after macOS 28 without the entitlement.
- There is no D3DMetal on arm64, and hard rule 2 forbids bundling it.
- FEX performance on macOS is unmeasured, and the macOS forks are not upstream.
- A regenerated shim gets a new cdhash, which may reset privacy (TCC) grants [I].
- MetalSharp's glue is AGPL-3.0. Prefer the LGPL and MIT parts.

**Sources:**
- https://developer.apple.com/news/?id=w5ngl9k2
- https://support.apple.com/en-us/102527
- macOS 27 release notes (166398727, 163213094)
- https://developer.apple.com/forums/thread/830692 and https://developer.apple.com/forums/thread/845976
- https://list.winehq.org/hyperkitty/list/wine-devel@list.winehq.org/thread/CKG5CEN2BE5VRXZ7O7NX4YUSBH3247WH/
- https://github.com/metalsharp/MetalSharp-Wine
- https://sixcolors.com/post/2026/08/preparing-for-next-years-rosetta-2-demise/ [S]
- Repo: docs/ARCHITECTURE.md:281-290, 1691-1705, 1770; crates/wtm-diag/src/{doctor.rs:385-392, probe.rs:76-85}; crates/wtm-shim/src/{lib.rs:11, info.rs:74-77}.

---

## Conflicts and links between topics

- **localconfig.vdf.** The overlay thread calls per-game launch options "forbidden by project rules". The Play thread proposes writing them after a user decision. The research tasks barred agents even from opening the file. CLAUDE.md does not name it; DECISIONS.md was not checked for this. **Treat it as an open user decision.** Ship the "Copy Steam launch option" button first, so the relay does not depend on the decision.
- **The relay does not fix the overlay [I].** With the relay, Steam injects its overlay into the relay, not into the game. The game then gets the overlay only through `SteamAPI_Init`, as on a direct spawn. A recipe's `steam.launch = "applaunch"` (to get the overlay) and the relay pull in opposite directions; choose per title.
- **DXVK on KosmicKrisp from Play.** d3d8/d3d9 PrefixLinks can be delivered by the AppDefaults floor. `VK_DRIVER_FILES` is Unix-side env, so from Play the KosmicKrisp driver is chosen only if the client env carries it [I]. With the relay this does not matter.
- **KosmicKrisp needs macOS 26, and arm64 needs macOS 15+.** Both widen the gap between "macOS 26 users" and "macOS 15 users". The catalog's min_macos gates must stay strict.

## Other findings

- **Scoped drives do not isolate [V source].** Wine resolves `\\?\unix\<path>` through the Unix root when `dosdevices` has no `unix` entry (`dlls/ntdll/unix/file.c:3716-3765`). So any game in a Scoped Steam prefix can read `$HOME`. This matches ARCHITECTURE's "not isolation". A dangling `dosdevices/unix` link should block it; test this on Sikarugir 11.0_1.
- **Re-record MILESTONES.md:833** as described in topic 2.
- **Classify steamerrorreporter64.exe.** It is started per game from `C:\Tools\Launcher.exe` and currently counts as a game process (`procs.rs:63-64`).

---

## What to do first for "games feel native" (ranked)

| # | Item | Why now | Effort | Needs |
|---|---|---|---|---|
| 1 | Bump WineMetalGL 3.7.0 → 3.9.0 | Fixes a bug seen in our own Spooky's log. Low risk. | 0.5 day | Catalog pin, canaries |
| 2 | AppDefaults floor + env-neutrality test + Steam-exe pinning + WineMetalGL in the Steam prefix | Makes Valve's Play less broken today and guards the Steam window | 2-3 days | Nothing new |
| 3 | Rosetta handling: FAQ text, doctor on every start, `RosettaMissing` → install flow, hardened probe | Rosetta can be missing (a new Mac, or an upgrade to macOS 27.0/27.1; 27.2 keeps it), and a launch must then lead to an install, not a failure; the notice already shows on every shim | 1-2 days | CLI contract change (doctor key) |
| 4 | Overlay diagnostics (`overlay=` in outcome.json, renderer-log capture) | Needed so the sitting below records evidence | 0.5 day | Nothing new |
| 5 | One combined attended sitting (~1 h): Spooky's 4-way A/B, overlay Shift+Tab matrix, Alien Swarm console test | Answers three open questions with measurements, not guesses | ~1 h attended | User-approved window, gui + wine locks |
| 6 | Launch relay (`wtm-relay.exe`) with the copy-button fallback | The biggest native-feel win: Valve's Play gives the same game as wintomac's Play (DXMT, Dock name, Game Mode, Cloud at real exit) | 1.5-2 weeks | User decision on localconfig.vdf (fallback first), DECISION entry, contract changes |
| 7 | DXVK d3d8/d3d9 on KosmicKrisp (experimental, macOS 26+) | Modern D3D8/D3D9 path; Sikarugir's own default | 1-2 days | Contract change to ARCHITECTURE §10.2; dxvk-3.1.1 provenance decision; result of #5 |
| 8 | Fix the ARCHITECTURE §20 arm64 statement; refine the translator seam | Avoids building M5-M8 on a wrong assumption | 3-5 days | Contract change (wtm-model, catalog schema) |
| 9 | Ad-hoc arm64+FEX 64-bit spike | The only way past macOS 28 without a paid account | 1-2 weeks | User approval, attended perf runs |
| 10 | Apple Developer Program decision | 32-bit games after macOS 28 | — | User, before WWDC (June 2027) |
| — | Overlay injector | Only if #5 shows the overlay draws correctly once hooked in time | 3-5 days | Evidence from #5 |

**Not recommended:**
- the native-Steam compat-tool lane (keep it as an Open item);
- the native overlay bridge;
- d3d8to9, standalone d8vk and the metalsharp DXVK-MacOS fork;
- rosettax87;
- hiding the Rosetta notice.

**User decisions needed:**
1. Whether wintomac may write Steam launch options into account userdata (localconfig.vdf), or uses only the copy button.
2. Lifting "Never: KosmicKrisp on x86_64 lanes" (ARCHITECTURE.md:985) for a macOS 26+ experimental lane.
3. Whether to mark dxvk-3.1.1 as redistributable (it is Zlib).
4. When to approve the next attended sitting window (item 5).
5. When to decide on the Apple Developer Program.
