# 05: Compatibility data, fix recipes, test games and benchmarking

Researched on 2026-11-01 on the dev machine (M4 Max, macOS 26.6, Xcode 27.2).
**[V]** means verified against the cited source today. **[I]** means inference or judgement.
Every version and date was read from the cited page or API on 2026-11-01.

---

## 1. ProtonDB

### 1.1 Live per-game summary endpoint
- **[V]** `GET https://www.protondb.com/api/v1/reports/summaries/<steam_appid>.json`. Example response for 1091500, fetched 2026-11-01:
  `{"bestReportedTier":"platinum","confidence":"strong","score":0.77,"tier":"gold","total":2777,"trendingTier":"platinum"}`
- **[V] Fields.**
  - `tier`, `bestReportedTier` and `trendingTier` are strings.
  - `score` is a float in 0..1, `confidence` is a string and `total` is the report count.
  - Values seen so far: tiers `borked|bronze|silver|gold|platinum` (plus `pending`), and confidence `strong`. **[I]** The full enumerations are not documented anywhere I could find.
- **[V] Response headers.** Served by Netlify, so it is a static file, with an `etag`, `cache-control: public,max-age=0,must-revalidate` and an `age` of about 2.5 h.
  - The CORS header is **`access-control-allow-origin: https://www.protondb.com`**, so a Tauri webview `fetch()` will be blocked by CORS.
  - **[I]** Requests must come from the Rust core.
- **[V] Undocumented but widely used.** Heroic calls it in `src/backend/wiki_game_info/protondb/utils.ts`, and it treats a missing `tier` as "API changed?" ([Heroic](https://github.com/Heroic-Games-Launcher/HeroicGamesLauncher/blob/main/src/backend/wiki_game_info/protondb/utils.ts)).
  - ProtonUp-Qt, Rare and the Rust `steam-tui` also call it (GitHub code search, 2026-11-01).
  - There is a hash-addressed detailed-reports path ([skills page](https://skills-c18.pages.dev/skills/protondb/)). It is unofficial and hashed, so **do not depend on it**.
- **[V] Rate limits and ToS.** ProtonDB publishes no API terms or rate limits that I could find. The only "limits" in search results belong to third-party resellers.
  - `robots.txt` allows `*` and disallows AI crawlers, including `anthropic-ai` and `Claude-Web`, plus `Prerender` ([robots.txt](https://www.protondb.com/robots.txt)). After reading it I stopped fetching protondb.com pages for this research.
  - **[I]** An end-user app fetching one JSON per library game is not crawling. Still, we should cache aggressively (ETag, TTL of 24 h or more), cap at about 1 req/s, and use a descriptive User-Agent.

### 1.2 Public data dumps (bdefore/protondb-data)
- **[V] License.** The README says: "ProtonDB reports data is made available under Open Database License… individual contents… Database Contents License" ([repo](https://github.com/bdefore/protondb-data)). The license was announced in a ProtonDB [news post](https://protondb.com/news/report-exports-odbl).
- **[V] Cadence.** Monthly. The latest commits are "oct 2026 update" (2026-10-01), "sep 2026 update" and "aug 2026 update" (GitHub API). The newest file is `reports/reports_oct1_2026.tar.gz` (71.5 MB). It contains a single `reports_piiremoved.json`.
- **[V] Contents.** I streamed the Oct-2026 dump: **395,467 reports**, the latest timestamp being 2026-10-01 15:31 UTC.
  - Top-level keys: `app.steam.appId`, `app.title`, `timestamp`, `systemInfo{cpu,gpu,gpuDriver,kernel,os,ram,steamRuntimeVersion,xWindowManager}` and `responses{…}`.
  - Useful `responses` keys and how many reports carry them:
    - `verdict` (all), `verdictOob` (83k), `triedOob`.
    - `installs`, `opens`, `startsPlay`.
    - `{audio,graphical,input,performance,stability,windowing,saveGame}Faults`.
    - `protonVersion`, `customProtonVersion`, `variant` (e.g. `ge`).
    - **`launchOptions` (63k)**, e.g. `PROTON_ENABLE_NVAPI=1 … %command% --launcher-skip`.
    - `launchFlagsUsed`, `customizationsUsed`, `tinkerOverride`, `isImpactedByAntiCheat`.
    - `notes{verdict,…}`, `concludingNotes`.
- **[I] Legal consequence.** Anything we *derive and publish* as a database is a Derivative Database under ODbL, and must stay ODbL with attribution. Examples are a per-appid tier index or "most common launch options".
  - We should therefore ship ProtonDB-derived data as a **separate ODbL artifact**, not mixed into our recipe files.
  - Our hand-written recipes can cite ProtonDB, but should not bulk-copy report text into themselves.

### 1.3 How wintomac should use ProtonDB
- **[I]** Use it as a **hint, never as truth for macOS**. A Linux/Proton verdict says nothing about D3DMetal, DXMT or MoltenVK gaps, which include geometry shaders, tessellation and some sparse-resource features.
- **[I]** A monthly CI job turns the dump into `protondb-index.odbl.json`. Per appid it records:
  - computed tier and report count;
  - `oob_rate`, the share of reports that worked out of the box;
  - an anti-cheat flag;
  - the top 5 tokenised `launchOptions`. For example, `WINEDLLOVERRIDES=…`, `-dx11` or `--launcher-skip` are useful seeds for recipes.
- **[I]** The live endpoint is used only to refresh a single game on its detail page.

---

## 2. Per-game fix ecosystems

| Ecosystem | Format | Keyed by | License | Status (2026-11-01) | What to take |
|---|---|---|---|---|---|
| umu-protonfixes | Python module per game (`main()`) | Steam appid file name; `umu-<id>` for other stores | **BSD-2-Clause** [V] | Active; last commit 2026-10-25 [V] | Bulk import of simple fixes; verb usage stats |
| Proton `proton` script | Hard-coded appid lists → `compat_config` flags | `SteamAppId` / `SteamGameId` | BSD-style ([LICENSE.proton](https://github.com/ValveSoftware/Proton/blob/proton_11.0/LICENSE.proton)) | `proton_11.0` branch; last commit 2026-10-09 [V] | Flag vocabulary and a small appid → flag table |
| Lutris installers | YAML/JSON (`game` / `wine` / `system` sections) | Lutris slug + `appid`/`gogid`/`humbleid` | Client is GPL-3.0; **scripts have no stated license** [V] | API is live [V] | Schema ideas only |
| winetricks | Shell verbs | verb name | **LGPL-2.1** [V] | Release `20260125` (2026-01-26); master is `20260125-next` [V] | Run it as a tool at runtime |
| CrossOver CrossTie | XML "tie" install recipes | App profile + installer profile | Proprietary/user-contributed [I] | Docs last modified 2023-10-02 [V] | Concepts only |
| Whisky | Per-**bottle** plist | bottle | GPL-3.0 | **Archived**; last push 2025-05-11; README says "no longer actively maintained" [V] | Env-var mapping |
| Sikarugir (formerly Kegworks, formerly Wineskin) | Per-**wrapper** `.app` | one app = one game | Repo holds no source licence, only a README and binaries [V] | Active; push 2026-10-18 [V] | "Export as .app" UX reference |

Details:
- **umu-protonfixes** ([repo](https://github.com/Open-Wine-Components/umu-protonfixes)).
  - **[V] Layout.** One directory per store: `gamefixes-{steam,gog,egs,umu,…}`. `gamefixes-steam/default.py` runs before every game and parses `-pf_tricks=`, `-pf_dxvk_set=` and `-pf_replace_cmd=` launch aliases. Local overrides live in `~/.config/protonfixes/localfixes/`.
  - **[V] `util.py` API** ([util.py](https://github.com/Open-Wine-Components/umu-protonfixes/blob/master/util.py)):
    - verbs and arguments: `protontricks(verb)`, `append_argument`, `replace_command`;
    - environment and DLLs: `set_environment`, `del_environment`, `winedll_override(dll, OverrideOrder)`;
    - registry and config files: `regedit_add`, `set_ini_options`, `set_xml_options`, `set_dxvk_option`;
    - sync: `disable_esync`, `disable_fsync`, `disable_ntsync`;
    - CPU: `set_cpu_topology*`;
    - other: `create_dos_device`, `import_saves_folder`, `install_eac_runtime`.
  - **[V] Stats from my AST scan** of master on 2026-11-01:
    - 362 real fix files plus 117 symlinks (aliases).
    - **316 of 362 (87%) are straight-line code** with no `if`/`for`/`try`/`os.*` calls, so they convert mechanically.
    - Call frequency, by number of files: `protontricks` 200, `set_environment` 49, `winedll_override` 48, `replace_command` 31, `append_argument` 31, `regedit_add` 17, `disable_esync` 9.
    - Top verbs: `d3dcompiler_47` 40, `d3dcompiler_43` 20, `vcrun2019` 18, `physx` 13, `vcrun2022` 12, `directplay` 12, `d3dx9_43` 10, `corefonts` 10, `dotnet48` 9.
  - **[I]** These fixes run arbitrary Python as the user. wintomac should **import them into declarative recipes** rather than execute them.
  - **[V]** The non-Steam ID map is [umu-database](https://github.com/Open-Wine-Components/umu-database) (GPL-3.0, CSV; pushed 2026-10-25). **[I]** Fetch it at runtime rather than vendoring it.
- **Proton per-game config** ([proton_11.0/proton](https://github.com/ValveSoftware/Proton/blob/proton_11.0/proton)).
  - **[V]** `default_compat_config()` holds appid lists. I counted about 170 appid lines. They map to flags such as `nomfdxgiman`, `noopwr`, `gamedrive`, `heapdelayfree`, `noesync`/`nofsync`, `hidenvgpu`, `forcelgadd`, `wined3d`, `nod3d11` and `cmdlineappend:<args>`.
  - **[V]** The Steam client also pushes flags at runtime through `STEAM_COMPAT_CONFIG`, and each flag has a `PROTON_*` env override ([README](https://github.com/ValveSoftware/Proton/blob/proton_11.0/README.md) "Runtime Config Options"). That means much of Valve's per-game data lives server-side in Steam and **is not in the repo**.
  - **[I]** We still get `STEAM_COMPAT_CONFIG` if we launch games through a Windows Steam client running in our prefix, but Proton-specific flags rarely matter on macOS.
- **Lutris** ([docs/installers.rst](https://github.com/lutris/lutris/blob/master/docs/installers.rst)).
  - **[V] Format.** A `game` section (`exe`, `args`, `working_dir`, `launch_configs`, `arch: win32|win64`, `prefix`, `run_without_steam`). A `wine` section (`version`, `dxvk`, `dxvk_version`, `esync`, `overrides: {ddraw.dll: n, d3d9: disabled}`). A `system` section (`env`, `single_cpu`, `use_us_layout`). Install-time tasks are listed separately.
  - **[V] API.** `https://lutris.net/api/installers/<slug>` returns JSON including `steamid` and raw YAML `content`. A listing query returned `count: 15604`.
  - **[I]** Without a license on the scripts, use them as a schema reference, not as an import source.
- **winetricks on macOS** ([src/winetricks](https://github.com/Winetricks/winetricks/blob/master/src/winetricks)).
  - **[V]** It detects `Darwin`, reads binary architecture with `lipo -archs`, and on arm64 fails with "You probably need to install Rosetta2". It also has macOS workarounds, for example skipping `vulkandriverquery`, which "crash a lot on macOS".
  - **[V]** I counted 567 `w_metadata` entries (verbs).
  - **[I]** Bundle a pinned winetricks script plus `cabextract`/`7z`. Run verbs on the user's machine, because the payloads, such as MS redistributables, are not ours to redistribute.
  - **[I]** Maintain an allowlist of macOS-tested verbs.
- **CrossTie** ([CodeWeavers docs](https://support.codeweavers.com/crosstie-data-startpage)).
  - **[V]** A tie file is "a recipe used to tell CrossOver 10.x and later how to install a Windows application". It has an Application, Installation (pre/post), CD and Advanced profile. FileInfo says the files are XML.
  - **[V]** For context, CrossOver 26 shipped on 2026-02-10 with Wine 11.0, D3DMetal 3.0 and DXMT 0.72 ([CodeWeavers blog](https://www.codeweavers.com/blog/mjohnson/2026/2/10/crossover-26-cures-artificial-incompatibility-with-windows-games-on-mac), [Phoronix](https://phoronix.com/news/crossover-26)).
- **Whisky** ([BottleSettings.swift](https://github.com/Whisky-App/Whisky/blob/main/WhiskyKit/Sources/WhiskyKit/Whisky/BottleSettings.swift), [Wine.swift](https://github.com/Whisky-App/Whisky/blob/main/WhiskyKit/Sources/WhiskyKit/Wine/Wine.swift)). Every setting is per bottle. **[V]** The settings map as follows:
  - `windowsVersion`: winxp64 … win11.
  - `enhancedSync` none/esync/msync. **msync sets both `WINEMSYNC=1` and `WINEESYNC=1`**, because "D3DM detects ESYNC and changes behaviour".
  - `metalHud` sets `MTL_HUD_ENABLED=1`.
  - `metalTrace` sets `METAL_CAPTURE_ENABLED=1`.
  - `avxEnabled` sets `ROSETTA_ADVERTISE_AVX=1`.
  - `dxrEnabled` sets `D3DM_SUPPORT_DXR=1`.
  - DXVK sets `WINEDLLOVERRIDES=dxgi,d3d9,d3d10core,d3d11=n,b`, `DXVK_ASYNC=1` and a `DXVK_HUD` preset.
  - Retina mode is the registry value `HKCU\Software\Wine\Mac Driver\RetinaMode = y|n`, and DPI goes in `LogPixels`.
- **Bonus: per-exe tables inside the translation layers.** DXMT ships `dxmt.conf` options such as `d3d11.preferredMaxFrameRate` (Metal-paced), `d3d11.metalSpatialUpscaleFactor` plus `DXMT_METALFX_SPATIAL_SWAPCHAIN=1`, and `dxgi.customVendorId`. They are settable through `DXMT_CONFIG="k=v;"` or `DXMT_CONFIG_FILE` ([CUSTOMIZATION.md](https://github.com/3Shain/dxmt/blob/main/docs/CUSTOMIZATION.md)). DXMT latest is **v0.80** (2026-04-23) [V]; DXVK latest is **v3.1.1** (2026-09-15) [V]. **[I]** Recipes should be able to emit `dxvk.conf` and `dxmt.conf` fragments.

---

## 3. Proposed wintomac recipe schema (TOML)

Design rules, all **[I]**:
1. **Declarative only.** No scripts and no network URLs, except verbs from our allowlist, which carry pinned SHA-256 values. Recipes are data we can review, diff and sign.
2. **Layered precedence**, lowest to highest:
   1. global defaults;
   2. the engine profile, auto-detected from files such as `UnityPlayer.dll`, `*-Win64-Shipping.exe` or `engine.dll`;
   3. the recipe;
   4. a `[[variant]]` whose `when` matches;
   5. user overrides.
   Every effective value records which layer it came from, so the UI can show why it was set.
3. **Matching.** Steam appid is the primary key. `exe_sha256`, or the cheaper PE `TimeDateStamp`+`SizeOfImage` pair, pins a recipe to a build. GOG, Epic and umu IDs cover other stores.
4. **Each recipe carries a test matrix** (`[[tested]]`), so stale recipes are visible, and we can auto-demote them when the Wine or backend version moves.
5. **Licensing.** Recipe files are CC0-1.0, so anyone, including CrossOver users and Proton forks, can reuse them. The ProtonDB index is a separate ODbL file. Imported protonfixes keep the BSD-2 notice in `sources`.

Files live at `recipes/steam/<appid>.toml`, with `recipes/other/<slug>.toml` for other stores. CI compiles them into one signed `recipes.json` that the app fetches.

```toml
schema = 1
id = "fallout-shelter"
title = "Fallout Shelter"
license = "CC0-1.0"

[match]
steam_appids = [588430]
exe = ["FalloutShelter.exe"]         # case-insensitive, relative to install dir
exe_sha256 = []                      # optional: pin to specific builds
steam_buildid = { min = 0 }          # optional range
gog_ids = []; epic_ids = []; umu_id = ""

[runtime]
lane = "cx"                          # cx | upstream (doc 01; DXMT/D3DMetal/msync need cx)
wine = { min = "11.0", pin = "" }    # pin only for known regressions
arch = "win64"                       # win64 | wow64
windows_version = "win10"            # winxp64|win7|win8|win81|win10|win11
sync = "msync"                       # msync | esync | none
retina = false                       # -> HKCU\Software\Wine\Mac Driver\RetinaMode
dpi = 96                             # -> LogPixels
cpu_topology = ""                    # -> WINE_CPU_TOPOLOGY, e.g. "8:0,1,2,3,4,5,6,7"
advertise_avx = false                # -> ROSETTA_ADVERTISE_AVX=1
large_address_aware = true
needs_steam_client = true            # steam_api DRM: run Windows Steam in prefix
game_mode = true                     # exported .app: LSSupportsGameMode + games category

[graphics]
prefer = ["d3dmetal", "dxmt", "dxvk", "wined3d"]   # global order
d3d9  = ["dxvk", "wined3d"]          # per-API overrides (first viable wins)
d3d11 = ["dxmt", "d3dmetal", "dxvk"]
d3d12 = ["d3dmetal"]
dxr = false                          # -> D3DM_SUPPORT_DXR=1
metalfx_spatial = false              # -> DXMT_METALFX_SPATIAL_SWAPCHAIN=1
max_fps = 0                          # backend-native limiter (DXMT/DXVK)
dxvk_conf = { "dxgi.maxFrameLatency" = 1 }
dxmt_conf = { "d3d11.preferredMaxFrameRate" = 60 }

[env]                                # set; use env_unset for removals
DXVK_ASYNC = "1"
env_unset = []

[dll_overrides]                      # Wine syntax: native|builtin|"native,builtin"|disabled
d3dcompiler_47 = "native,builtin"

[winetricks]
verbs = ["vcrun2022"]                # allowlisted, macOS-tested verbs only

[[registry]]
key = 'HKCU\Software\Wine\Direct3D'
name = "VideoMemorySize"
type = "sz"                          # sz|expand_sz|multi_sz|dword|qword|binary|delete
value = "8192"

[[file_edit]]                        # mirrors protonfixes set_ini_options/set_xml_options
path = "%USERPROFILE%/AppData/LocalLow/Bethesda/FalloutShelter/settings.ini"
format = "ini"; section = "Display"; key = "Fullscreen"; value = "0"

[launch]
args = ["-screen-fullscreen", "0"]
replace_exe = { "Launcher.exe" = "Game.exe" }   # skip broken launchers
working_dir = ""

[[variant]]                          # conditional overlay
when = { backend = "dxvk" }
env = { DXVK_HUD = "compiler" }

[known_issues]
flags = ["online-mp-broken"]         # controlled vocabulary, see below
notes = "Cutscenes black under DXVK; fine on DXMT."   # wined3d is D3D<=9 only on macOS (doc 02 §8)

[[tested]]
date = 2026-10-30
wintomac = "0.1.0"; wine = "11.x-wtm1"; backend = "dxmt-0.80"
macos = "26.6"; hw = "M4 Max"
rating = "gold"                      # platinum|gold|silver|bronze|borked (ProtonDB scale)
fps_median = 118; fps_p1_low = 92

[sources]
protondb = "https://www.protondb.com/app/588430"
protonfixes = ""                     # "gamefixes-steam/<id>.py@<commit>" when imported
```

**Known-issue flags.** The vocabulary is controlled so the UI can filter on it. **[I]** Proposed values:
- anti-cheat: `anticheat-eac`, `anticheat-battleye`, `anticheat-kernel` (blocks the game);
- launchers: `needs-launcher-skip`, `launcher-broken`;
- media and multiplayer: `cutscenes-mf-missing`, `online-mp-broken`;
- input and display: `controller-unrecognized`, `mouse-capture`, `alt-tab-crash`;
- performance and correctness: `shader-stutter`, `geometry-shader-missing`, `tessellation-missing`;
- platform: `needs-avx`, `32bit-only`, `drm-denuvo`.

**Import mapping.** **[I]** Each source field maps onto the schema like this:

| Source | wintomac field |
|---|---|
| `util.protontricks(v)` | `winetricks.verbs` |
| `set_environment` / `del_environment` | `env` / `env_unset` |
| `winedll_override` | `dll_overrides` |
| `regedit_add` | `[[registry]]` |
| `append_argument` | `launch.args` |
| `replace_command` | `launch.replace_exe` |
| `disable_esync` / `disable_fsync` / `disable_ntsync` | `runtime.sync = "none"` |
| `set_cpu_topology_limit(n)` | `cpu_topology` |
| `set_ini_options` / `set_xml_options` | `[[file_edit]]` |
| `set_dxvk_option` | `dxvk_conf` |
| Proton `wined3d` | `graphics.prefer = ["wined3d"]` |
| Proton `forcelgadd` | `large_address_aware` |
| Proton `cmdlineappend:` | `launch.args` |
| Proton `hidenvgpu` | `dxmt_conf` / `dxvk_conf` `dxgi.customVendorId` |
| Proton `gamedrive` | `create_dos_device` equivalent |
| `install_eac_runtime`, `install_battleye_runtime` | Not imported. Flag the game `anticheat-*` |

Imported recipes start as `rating = "untested"` until a macOS run fills `[[tested]]`.

---

## 4. Acceptance-test games

### 4.1 Free Steam games, no anti-cheat

All facts are from the Steam `appdetails` API on 2026-11-01: `is_free`, platforms, store "Storage", and the VAC category. API, engine and bitness are from PCGamingWiki wikitext ([PCGW](https://www.pcgamingwiki.com)). A free game still needs the user's Steam account to add its licence. **[I]** That means these runs are attended.

| # | Game (appid) | API | Engine | Bits | Size | Why |
|---|---|---|---|---|---|---|
| 1 | **Alien Swarm** (630) | D3D9.0c | Source (2010) | **32** | not listed | 32-bit plus D3D9 (DXVK-d3d9 vs wined3d). Windows-only, no VAC flag. Source `timedemo` gives scripted FPS ([Valve wiki](https://developer.valvesoftware.com/wiki/Timedemo)) |
| 2 | **Spooky's Jump Scare Mansion** (356670) | **D3D8** | GameMaker 8 | **32** | 300 MB | Legacy D3D8 path (D3DMetal does not cover D3D8 [I]). Tiny smoke test |
| 3 | **Fallout Shelter** (588430) | D3D11 | **Unity 5** | 64 | 2 GB | Unity on D3D11, Windows-only, single-player. DXMT vs D3DMetal vs DXVK comparison |
| 4 | **Ghostrunner Demo** (1249200) | D3D11/D3D12 | **Unreal 4.26** | 64 | not listed | UE4 shader-stutter behaviour. Both D3D11 and D3D12 paths in one title (PCGW for full game 1139900) |
| 5 | **Black Myth: Wukong Benchmark Tool** (3132990) | **D3D12** | Unreal 5 | 64 | 9 GB (store) | Heavy UE5/D3D12 test for D3DMetal, with a built-in benchmark. **Steam lists Denuvo**: activation and hardware-ID risk under Wine [V/I] |
| 6 | **Aperture Desk Job** (1902490) | D3D11, **Vulkan** via `-vulkan` | Source 2 | 64 | 4 GB | One title exercises D3D11 and Vulkan (winevulkan to MoltenVK) ([Valve wiki](https://developer.valvesoftware.com/wiki/Vulkan)). Also has a Linux depot (§4.3) |
| 7 | **Red Eclipse 2** (967460) | **OpenGL 3.3** | Tesseract | 32+64 | 2 GB | OpenGL through Wine on macOS GL. No VAC. Also downloadable without an account (§4.2) |
| 8 | *(alt)* **FINAL FANTASY XVI DEMO** (2738000) | D3D12 | proprietary | 64 | 20 GB | Non-Unreal D3D12 alternative if the Wukong tool's Denuvo is a problem |

Rejected **[V]**:
- Sven Co-op (225840): Steam flags it VAC.
- Team Fortress 2 (440): VAC.
- Thrive (1779200): no longer free.
- Aimlabs (714010): needs an account.
- Quake II RTX (1089130): needs Vulkan ray tracing.
- Dungeon Defenders II (236110): online-only, 20 GB.

### 4.2 Free Windows games with no account (unattended CI)

| Title | Source (verified 2026-11-01) | API | Licence | Size | Automation |
|---|---|---|---|---|---|
| **Xonotic 0.8.6** | `https://dl.xonotic.org/xonotic-0.8.6.zip` [V] | OpenGL (DarkPlaces) | GPL | 1.24 GB | `-benchmark demos/the-big-keybench.dem -benchmarkruns 4 -benchmarkruns_skipfirst +vid_width 1024 …` writes `data/benchmark.log` ([script](https://gitlab.com/xonotic/xonotic/-/blob/master/misc/tools/the-big-benchmark/the-big-benchmark.sh)) |
| **vkQuake 1.37.0 + LibreQuake v0.09-beta** | GitHub releases: `vkQuake-1.37.0_windows_x64.zip` (5.8 MB), `lite.zip` (56 MB) [V] | **Vulkan** | GPL-2.0 / LibreQuake licence unverified | ~62 MB | `+timedemo <demo>`. **[I]** May need a demo recorded by us |
| **UZDoom 5.0.3 + Freedoom 0.13.0** | `Windows-UZDoom-Release-x86_64.zip` (29 MB), `freedoom-0.13.0.zip` (24 MB) [V] | Vulkan **and** OpenGL (switchable) | GPL / BSD [I] | ~53 MB | `-timedemo demo1` **[I]** (verify that Freedoom's demo lumps play back in sync) |
| *Harness:* **Godot 4.7.2 + godot-benchmarks** | `Godot_v4.7.2-stable_win64.exe.zip` (86 MB) [V]; [godot-benchmarks](https://github.com/godotengine/godot-benchmarks) (MIT) | **D3D12 / Vulkan / GL** through `--rendering-driver` | MIT | ~90 MB | `godot -- --run-benchmarks --save-json=out.json` [V] |
| *Harness, semi-attended:* **Unigine Heaven 4.0** | `https://assets.unigine.com/d/Unigine_Heaven-4.0.exe` (260 MB) [V] | D3D9 / D3D11 / OpenGL 4.0 [V] | Free "Basic", personal use | 260 MB | **Command-line automation and CSV reports are paid editions** [V] ([page](https://benchmark.unigine.com/heaven)). Basic needs a GUI click. Superposition 1.1 (1.34 GB) has the same gating |

itch.io free games can be downloaded without an account, but the download URL comes from a CSRF-tokened POST. **[I]** That is too brittle for CI. FFXIV's Dawntrail benchmark requires clicking through Square Enix's terms first ([official page](https://na.finalfantasyxiv.com/benchmark/)), so we cannot accept them on the user's behalf.

### 4.3 Linux path
- **[V]** No free, Linux-only game turned up. This matches doc 04's Steam sweep, where 0 of the top 2,900 Linux-tagged games were Linux-only (see `04-linux-only-games.md` §1).
- **[I]** Test the Linux path with **Linux builds of free cross-platform games**, deliberately forcing that path:
  1. **Aperture Desk Job, Linux depot.** Source 2, x86_64, native **Vulkan**, Steam Runtime container: the hardest realistic case.
  2. **Red Eclipse 2, Linux.** OpenGL, x86_64. No account needed: `redeclipse_2.0.0_nix.tar.bz2` on GitHub (949 MB) [V].
  3. *(optional)* **Xonotic.** Its zip also contains Linux binaries **[I]**, which allows a like-for-like comparison of the Windows+Wine and Linux+VM paths on the same benchmark demo.

### 4.4 Coverage check
| | 32-bit | D3D8 | D3D9 | D3D11 | D3D12 | Vulkan | OpenGL | Unity | Unreal | Benchmark built in |
|---|---|---|---|---|---|---|---|---|---|---|
| Steam set | 1, 2, 7 | 2 | 1 | 3, 4, 6 | 4, 5 | 6 | 7 | 3 | 4, 5 | 1, 5 |
| No-account set | | | Heaven | Heaven | Godot | vkQuake, UZDoom, Godot | Xonotic, UZDoom, Heaven | | | Xonotic, Godot |

---

## 5. Benchmarking methodology on macOS

### 5.1 Measurement sources
1. **Metal Performance HUD**, the main source for every backend that presents through `CAMetalLayer`: D3DMetal, DXMT, MoltenVK. Apple docs (2026):
   - [Monitoring](https://developer.apple.com/documentation/xcode/monitoring-your-metal-apps-graphics-performance), [Customizing](https://developer.apple.com/documentation/xcode/customizing-metal-performance-hud), [Reports](https://developer.apple.com/documentation/xcode/generating-performance-reports-with-metal-performance-hud).
   - **[V]** `MTL_HUD_ENABLED=1` turns it on. `MTL_HUD_LOG_ENABLED=1` writes once per second to the console:
     `metal-HUD: <first-frame#>,<gfx-mem>,<proc-mem>,<present-interval>,<gpu-time>,…` with one interval/GPU-time pair per frame. That is **per-frame frame-time data** without injecting anything into the game.
   - **[V]** `MTL_HUD_LOG_SHADER_ENABLED=1` logs shader compiles under subsystem `com.apple.metal.hud`, category `Logging`. This is useful for counting compile stutter.
   - **[V] Layout:** `MTL_HUD_ELEMENTS=device,rosetta,fps,frameinterval,gputime,presentdelay,frameintervalgraph,memory,thermal,shaders,…`, `MTL_HUD_ALIGNMENT`, `MTL_HUD_SCALE`, `MTL_HUD_OPACITY`.
   - **[V] Config:** `MTL_HUD_CONFIG_FILE`, `MTL_HUD_DISABLE_MENU_BAR=1`.
   - **[V] Diagnostics:** `MTL_HUD_INSIGHTS_ENABLED=1`, `MTL_HUD_ENCODER_TIMING_ENABLED=1`.
   - **[V]** The metrics-range variable is named `MTL_HUD_SHOW_METRICS_RANGE` on one Apple page and `MTL_HUD_SHOW_VALUE_RANGE` on another.
   - **[V] Reports:** a performance report (5 s to 30 min, including 1% low, a frame-interval histogram and shader compiles) can only be started **from the HUD menu**. `MTL_HUD_REPORT_URL=<dir>` sets where it is written. **[I]** I found no documented headless trigger.
   - **[I]** It is not yet verified whether the log line reaches Wine's stderr or only the unified log. Capture both:
     `log stream --style ndjson --predicate 'eventMessage BEGINSWITH "metal-HUD:"'`, filtered by game PID, plus the process stderr.
2. **`WINEDEBUG=fps`** (Wine's `fps` channel). **[V]** In Wine master (2026-10-30) it prints `@ approx N fps` from:
   - `dlls/win32u/vulkan.c`, which covers DXVK and native Vulkan;
   - `dlls/wined3d/cs.c`;
   - `dlls/opengl32/wgl.c`;
   - `dlls/ddraw/surface.c`.

   It is coarse, averaged rather than per-frame, but works where the Metal HUD may not, such as the GL path. **[I]** Check that our pinned macOS Wine build includes the Vulkan site.
3. **`DXVK_HUD`** ([README](https://github.com/doitsujin/dxvk/blob/master/README.md)). **[V]** Options include `fps,frametimes,devinfo,gpuload,compiler,api,memory,scale=,opacity=`. It is an on-screen overlay only, with no file logging upstream. Use it for manual triage, for example `compiler` to see shader compiles.
4. **DXMT.** **[V]** DXMT has no FPS log. Its debug builds draw "Compatibility Issue Flags" on the Metal HUD ([doc](https://github.com/3Shain/dxmt/blob/main/docs/COMPATIBILITY_FLAG.md)). `d3d11.preferredMaxFrameRate` uses Metal pacing, which is a fair FPS cap for latency tests.
5. **In-game benchmarks:** Source `timedemoquit`, DarkPlaces `-benchmark`, Quake/Doom `timedemo`, `godot-benchmarks` JSON, and the Wukong tool. They are the most comparable with Windows and Linux numbers, so use them for headline FPS.
6. **Instruments, for deep dives.** **[V]** The local `xctrace` 27.2 has the templates `Game Performance`, `Game Performance Overview`, `Metal System Trace` and `Animation Hitches`.
   - Record with: `xcrun xctrace record --template "Game Performance" --attach <pid> --time-limit 60s --output run.trace`.
   - Export with: `xcrun xctrace export --input run.trace --toc`, then `--xpath`.
   - **[I]** The table schemas still need to be confirmed with `--toc`.
   - **[I]** Too heavy for every CI run, but right for triaging regressions.
7. **Prior art for menu-driven benchmarks.** **[V]** LTT Labs' [markbench-tests](https://github.com/LTTLabsOSS/markbench-tests) (GPL-3.0, pushed 2026-10-30) drives benchmarks such as Wukong with a virtual gamepad and OCR. Its Superposition harness calls `superposition_cli.exe -fullscreen 1 -mode default -api … -quality … -iterations 1 -log_txt …`.
   - **[I]** Prefer titles that can be driven entirely from the command line. Add input automation later.

### 5.2 Protocol
Everything here is **[I]**. It builds on the verified tooling above.
- **Fixed conditions.**
  - Power: AC power, Low Power Mode off.
  - Display: fixed resolution and render scale; Retina mode noted.
  - Mode: windowed vs fullscreen is a recorded variable. Game Mode only engages fullscreen, needs `LSSupportsGameMode`, and the OS still decides at runtime ([Apple](https://developer.apple.com/documentation/bundleresources/information-property-list/lssupportsgamemode)).
  - Sync: VSync off, or a cap well above the target FPS. ProMotion displays need the refresh rate recorded.
- **Thermals.** Start with one discarded warm-up run, then N=3 measured runs, with a cool-down until SoC temperature is back to baseline. The HUD `thermal` element records the thermal state.
- **Shader caches.** Report cold-cache runs (first launch after clearing the D3DMetal/DXMT/DXVK caches) separately from warm-cache runs. Cold runs measure stutter; warm runs measure throughput.
- **Record with every result:** game buildid, Wine build, backend and version, recipe hash, macOS build, hardware, and env.

### 5.3 Metrics and gates
Compute these from the frame intervals (from the Metal HUD log, or from in-game output):
- mean FPS, median frame time and p99 frame time ("1% low" = 1000/p99);
- stdev;
- **stutter count**, meaning frames longer than 2× the median, per minute;
- shader compiles per minute;
- time to first frame and time to menu.

Gates:
- **Regression:** median FPS drops more than 7% on warm runs (median of 3), or stutter rises more than 25%, against a baseline stored per (game, backend).
- **Auto-select validation:** a backend is preferred only if it wins on median FPS **and** does not lose on p99. Write the winning backend into the `[[tested]]` matrix.

### 5.4 Harness shape
All **[I]**.
- The `wintomac bench <recipe-id> --backend dxmt --runs 3` CLI sets `MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1 MTL_HUD_DISABLE_MENU_BAR=1 MTL_HUD_ELEMENTS=fps,frameinterval,gputime,thermal`.
- It adds `WINEDEBUG=fps` as a fallback, launches with the title's benchmark args, and tails both the unified log and stderr.
- It parses the logs into `bench/<date>/<game>-<backend>.json` and compares against the baseline.
- The CI tier (no account) runs Xonotic, UZDoom and Godot nightly on a self-hosted Apple Silicon runner. The Steam tier runs weekly or on demand.

---

## Recommendations for wintomac
1. **ProtonDB as an ODbL side-car.**
   - Build the per-appid index monthly from `bdefore/protondb-data`, as a separate attributed ODbL file.
   - Call the live summaries endpoint only from Rust (CORS blocks the webview), with ETag, a TTL of 24 h or more, and at most about 1 req/s.
   - Label it in the UI as "Linux/Proton hint".
2. **Declarative TOML recipes keyed by Steam appid, with optional exe SHA-256.** Use the §3 schema and precedence chain. Never execute third-party scripts. Recipe files are CC0.
3. **Bootstrap from umu-protonfixes (BSD-2) with an AST converter.** About 87% of its files are straight-line. Every imported recipe is marked `untested` until a macOS run fills `[[tested]]`. Use Proton's flag list as vocabulary only.
4. **Bundle pinned winetricks with an allowlist of macOS-tested verbs**, starting from the top protonfixes verbs: d3dcompiler_47/43, vcrun2019/2022, physx, d3dx9_43, corefonts, dotnet48. Download payloads on the user's machine.
5. **Acceptance suite.**
   - Steam tier: Alien Swarm, Spooky's Jump Scare Mansion, Fallout Shelter, Ghostrunner Demo, Wukong Benchmark Tool (watch Denuvo), Aperture Desk Job (D3D11 and `-vulkan`), Red Eclipse 2.
   - No-account CI tier: Xonotic, vkQuake+LibreQuake, UZDoom+Freedoom, and the Godot benchmarks harness.
   - Linux-path tier: Desk Job Linux and Red Eclipse 2 Linux.
6. **Benchmarks.** Use the Metal HUD per-frame log as the backend-neutral frame-time source, with `WINEDEBUG=fps` as a fallback and in-game benchmarks for headline numbers. Gate regressions on median FPS and p99 over warm runs. Use `xctrace` "Game Performance" only for triage.
7. **Exported `.app` bundles** should set `LSApplicationCategoryType` to a games category and `LSSupportsGameMode=YES`, so macOS Game Mode can engage.

## Open questions
1. Does `MTL_HUD_LOG_ENABLED` output from a Wine process reach stderr, the unified log, or both? Does it work for wined3d-GL? This needs a one-hour prototype on the dev machine.
2. Can a Metal HUD performance report be triggered headlessly, for example by AppleScript menu automation, or only from the menu?
3. Will the Wukong Benchmark Tool's Denuvo activate reliably across prefix changes? If not, swap in the FFXVI demo.
4. What licence do LibreQuake and the Lutris installer scripts carry? Do Freedoom's demo lumps play back in sync on UZDoom 5.0.3?
5. Should our licence be MIT/Apache, given GPL-3.0 data such as umu-database? (I recommend fetching it at runtime rather than vendoring it.)
6. Is an open-source project's CI "personal use" under Unigine Basic? Or should we drop Heaven/Superposition entirely?
7. What is the exact `xctrace export` schema for per-frame present intervals in the "Game Performance" template?
8. Missing sizes for Alien Swarm and Ghostrunner Demo. Get them with SteamCMD `app_info_print` during Steam-integration work (doc 03).
