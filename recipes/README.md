# wintomac recipes

Per-game fixes and defaults as data (ARCHITECTURE §14). Every file here is **CC0-1.0**, so anyone (CrossOver users, Proton forks) may reuse it. The files are compiled into wintomac by `crates/wtm-compat/build.rs`, which refuses to build on any error; `cargo xtask recipes lint` and `wintomac recipe lint recipes/` also check them against `catalog/`.

## Files

| Path | Layer | What |
|---|---|---|
| `global.toml` | `global` | The defaults every launch starts from; mirrors `EffectiveConfig::builtin_defaults()`. No renderer chains: the Global chain is `catalog/selection.toml`. |
| `engines/<engine>.toml` | `engine:<engine>` | An engine profile, matched by the scan's engine id (`unity`, `unreal4`, `unreal5`, `source`, `godot`). |
| `steam/<appid>.toml` | `recipe:<id>@<rev>` | A Steam game's recipe; `match.steam_appids` contains the file's appid. |
| `other/<slug>.toml` | `recipe:<id>@<rev>` | Any other game (`id` = the slug), and the Windows Steam client's recipe (`steam-client.toml`, `match.steam_client = true`). |

Layers, lowest first: `global` → `lane` (the runtime's facts) → `engine` → `recipe` → each matching `[[variant]]` (`variant:<n>`) → `learned` → `user`. A higher layer wins per value, and a key a layer leaves out never masks a lower one. `wintomac recipe explain <game>` lists the layers that apply; `wintomac game explain <game>` shows every value with its layer and origin (`<file>#<key>`).

## A recipe

```toml
schema = 1
id = "fallout-shelter"          # kebab-case, unique
title = "Fallout Shelter"
license = "CC0-1.0"
rev = 1                         # bump on every behavioural change (learned results key on it)
draft = false                   # true: an imported draft that changes nothing (see "Drafts")
rating = "untested"             # platinum | gold | silver | bronze | borked | untested

[match]                         # one identity at least; pins narrow it to builds
steam_appids = [588430]
exe = ["FalloutShelter.exe"]    # case-insensitive; a bare name matches the entry exe anywhere
exe_sha256 = []                 # pins (each needs the game's fact to be known)
pe_stamp = []                   # [{ time_date_stamp = 0x…, size_of_image = 0x… }]
steam_buildid = { min = 0 }
gog_ids = []
epic_ids = []

[runtime]
lane = "cx"                     # cx | upstream
pin = "runtime/sikarugir-11.0_1"   # known regressions only; a lane without a pin at a higher layer drops it
sync = "msync"                  # msync | server ("esync" exists on no lane: see graphics.d3dmetal.esync_hint)
retina = false                  # RetinaMode (LogPixels 192 unless dpi is set)
dpi = 96
advertise_avx = false           # ROSETTA_ADVERTISE_AVX=1
needs_steam_client = true
drives = "scoped"               # scoped | open
user_dirs = []                  # [] = real folders; ["documents"] = linked into the Mac's home
windows_version = "win10"       # winxp | winxp64 | win7 | win8 | win81 | win10 | win11
cpu_topology = "4:0,1,2,3"      # WINE_CPU_TOPOLOGY
large_address_aware = true      # WINE_LARGE_ADDRESS_AWARE=1

[graphics]                      # per-API chains of catalog renderer ids; above Global a chain is a head
d3d11 = ["dxmt-0.80", "dxvk-macos-1.10.3"]
d3d12 = ["d3dmetal", "dxmt-0.80", "vkd3d-wine"]   # a D3D11 renderer here is the engine-switch step
api_switch = ["-dx11"]          # the engine's own D3D11 switch
vulkan_driver = "moltenvk"      # moltenvk | moltenvk-fork | kosmickrisp
vendor_override = { vendor_id = "10de" }
experimental_ok = false         # experimental renderers only when a chain names them and this is true
metalfx_spatial = false
max_fps = 0                     # 0 = no cap
hud = false
dxr = false                     # D3DM_SUPPORT_DXR=1
dxmt_conf = { "d3d11.preferredMaxFrameRate" = 60 }   # DXMT_CONFIG, merged per option across layers
d3dmetal = { esync_hint = true, mtl4 = true }   # false drops D3DMetal's WINEESYNC=1; mtl4 → D3DM_MTL4=1

[input]
option_is_alt = true
command_is_ctrl = false
cursor_clipping = true          # the Mac Driver's UseConfinementCursorClipping; unset by default

[env]                           # strings only; prefix-defining and planner-owned variables are refused
DXVK_ASYNC = "1"
env_unset = ["DXVK_HUD"]

[dll_overrides]                 # native | builtin | native,builtin | builtin,native | disabled (or n, b, n,b, b,n, d)
d3dcompiler_47 = "native,builtin"

[winetricks]
verbs = []                      # catalog/winetricks.toml's verbs that are macos_tested (drafts: any listed verb)

[[registry]]
key = 'HKCU\Software\Wine\Direct3D'
name = "VideoMemorySize"
type = "sz"                     # sz | expand_sz | multi_sz | dword | qword | binary | delete
value = "8192"

[[file_edit]]                   # inside the prefix only: %USERPROFILE%/… or C:/…
path = "%USERPROFILE%/AppData/LocalLow/Bethesda/FalloutShelter/settings.ini"
format = "ini"                  # ini | xml
section = "Display"
key = "Fullscreen"
value = "0"                     # absent deletes the key

[launch]
args = ["-screen-fullscreen", "0"]   # never -cef-enable-debugging; placeholders below
replace_exe = { "Launcher.exe" = "Game.exe" }
working_dir = "bin"
first_window_timeout_s = 90     # NoWindow after this (default 60)

[steam]
launch = "direct"               # direct | applaunch (loses Game Mode identity)

[export]
launch = "exec"                 # exec | spawn

[[variant]]                     # applied in file order when every condition holds
when = { renderer = "dxvk-macos-1.10.3" }   # also lane, runtime, api, bitness, macos = { min, max }, steam_buildid, exe_sha256, export
env = { DXVK_HUD = "compiler" }

[known_issues]
flags = ["shader-stutter"]      # research 05 vocabulary, or needs-launcher:<catalog/launchers.toml id>
notes = "…"

[[tested]]                      # one row per run on macOS; the badge needs a row for this build
date = 2026-10-30
wintomac = "0.1.0"
wine = "sikarugir-11.0_1"       # the runtime's artifact name
backend = "dxmt-0.80"           # the renderer id
macos = "26.6"
hw = "M4 Max"
rating = "gold"
fps_median = 118
fps_p1_low = 92

[sources]
protondb = "https://www.protondb.com/app/588430"
protonfixes = ""                # gamefixes-steam/<id>.py@<commit> when imported (keep its BSD-2 notice in `notice`)
```

A variant that depends on the renderer, lane, runtime or API may not set what decides them (chains, `api_switch`, the Vulkan driver, `experimental_ok`, the lane or a pin). Unknown keys are errors (`deny_unknown_fields`).

### Placeholders in `launch.args`

`{display.width}` and `{display.height}` are filled when the launch is planned, with the main display's size in the units the game sees under the prefix's `RetinaMode` setting (`runtime.retina` for that launch): points with it off (the default; the built-in 16" panel: 1728x1117), the backing pixels with it on (3456x2234) [M S04 §2.1]. They work anywhere inside an argument (`-w={display.width}`, `{display.width}x{display.height}`), in a recipe's `launch.args` and in the command line's (`wintomac run <game> -- -w {display.width}`).

```toml
[launch]
args = ["-windowed", "-noborder", "-w", "{display.width}", "-h", "{display.height}"]   # a borderless window the size of the screen
```

- `game explain <game>` (and `plan`) shows `launch.args` filled, and beside it `launch.display=<w>x<h>` (layer: `runtime.retina`'s; origin `host#main_display.points` or `host#main_display.pixels`).
- Only the `display.` namespace is reserved. Other brace text is literal and needs no escape (`{"a":1}` passes as it is). An unknown name in it (`{display.size}`) or an unclosed one is a lint error in a recipe and `error=invalid_input` on the command line.
- With no display (no window-server session, such as an SSH login) a launch that uses them, and `plan`, fail `error=not_found` rather than pass the placeholder on. `game explain` (the app's "Why?") still explains the game: it shows `launch.args` as configured, placeholders and all, and no `launch.display`.
- A DPI-unaware game under `RetinaMode=y` with `LogPixels` above 96 is shown a scaled desktop instead (1728x1117 at 192, spike 04 §2.1), and the planner cannot tell a game's DPI awareness: do not size such a game's window from these with Retina on.

## Recording a run

A recipe stays `rating = "untested"` until a run on macOS adds a `[[tested]]` row; without a row for the current lane build, renderer and macOS major the badge reads "Untested on this build" (ARCHITECTURE §14 "Staleness"). After a title has played:

| Field | From |
|---|---|
| `date` | the day of the run (`2026-11-10`) |
| `wintomac` | `wintomac --version` |
| `wine` | the runtime's artifact name: `wintomac game explain <game> \| sed -n 's#^runtime=runtime/##p'` |
| `backend` | the renderer that ran: `renderer=` of `wintomac run <game>` (self-healing may have moved past `chain[0]`) |
| `macos`, `hw` | `sw_vers -productVersion`; `sysctl -n machdep.cpu.brand_string` (`Apple M4 Max` → `M4 Max`) |
| `rating` | ProtonDB's scale (`platinum` … `borked`); set the top-level `rating` to it too |
| `fps_median`, `fps_p1_low` | only when measured (the Metal HUD log, a built-in benchmark) |

A `[[tested]]` row changes no setting, so `rev` stays; a fix found during the run is a new value and bumps `rev`. `wintomac recipe lint recipes/` must pass afterwards (`tested[i].wine` and `.backend` are checked against the catalog).

## The M3 slice

WP-3.4's recipes for the first playable titles: `steam/588430.toml` (Fallout Shelter), `steam/356670.toml` (Spooky's Jump Scare Mansion) and `steam/630.toml` (Alien Swarm) gate on the Windows client and launch directly in the Steam prefix; `steam/967460.toml` (Red Eclipse 2) ships Steamworks but sets `needs_steam_client = false` (rev 2), so it takes the global Scoped game prefix with no client, and a DRM line in its log does not move it (a recipe's `false` refuses the learned reroute); `other/vkquake.toml` and `other/godot.toml` are the no-account titles, matched by exe name; `other/steam-client.toml` is the client's own. Their `[[tested]]` rows come from the M3 runs (`docs/ATTENDED_QUEUE.md`, the WP-3.4 rows; WP-3.6's e2e cases for the local titles).

## Drafts

A recipe with `draft = true` is compiled in and linted like any other, but it changes nothing: no resolve layer, no rating, no flag and no launch sees it (decision U4 of 2026-11-09). Drafts are what the protonfixes import writes: Linux and Proton fixes that never ran on macOS. The lint keeps a draft honest: `rating = "untested"`, no `[[tested]]` row, never the Steam client's recipe. A draft may name any allowlisted winetricks verb; a recipe that applies may name only the verbs `catalog/winetricks.toml` marks `macos_tested`.

**Promoting a draft.** A draft is promoted only by a run that applied its settings, and nothing the product runs applies one. So test the game in a dev build with the `draft` line deleted (a verb `catalog/winetricks.toml` does not mark `macos_tested` still never runs: the stage skips it, and the lint refuses it in a recipe that applies, so drop it or keep it as a comment), then record that run as "Recording a run" says (`recipe share` gives its row, since the run applied the recipe) and delete `draft = true` in the same change. Keep `[sources] protonfixes` and the BSD-2 `notice`: the settings still come from there. A promoted file is never replaced by a re-import.

**Sharing a run that applied no draft.** "Share this result" for a game whose only recipe is a draft gives the whole file that replaces the draft: the game without the draft's settings (the run tested none of them), the run's rating and row, and each of the draft's setting tables kept as comments for a run that tests it; `[match]` and `[sources]` (the provenance and the notice) stay. It is not a draft, so a re-import never replaces it.

## Imported from umu-protonfixes

The drafts under `steam/` come from `cargo xtask recipes import-protonfixes "$DEV/downloads/umu-protonfixes"`, which converts the straight-line Python fixes of the pinned umu-protonfixes checkout (`catalog/components.toml`, `component/umu-protonfixes-*`, a `build_input`; `--fetch <new dir>` unpacks it) into recipes, parsing only. An imported file has `draft = true`, `[sources] protonfixes = "gamefixes-steam/<appid>.py@<commit>"`, the BSD-2 notice in `[sources] notice`, `rating = "untested"`, and a `# TODO(protonfixes):` comment for each call it could not convert (a verb off the winetricks allowlist, a Linux-only variable, …).

A re-import replaces every draft that still has its `protonfixes` line, keeping `rev` when the text is unchanged and bumping it otherwise, and removes those whose fix no longer converts. A file without `draft = true` (hand-written or promoted) is never replaced, and the import never claims its appids. `--dry-run` shows the counts without writing.

## Sharing a result

"Share this result" (the game page; `wintomac recipe share <game> --rating <r>`) makes the `[[tested]]` row of the game's newest ended session (its lane build and renderer, this Mac's macOS and chip, the rating the user gave). The row belongs to the recipe that session applied (its plan's `recipe_rev`), not to one matched afresh: for a run that applied a recipe, paste it at the end of that file (a comment says so when the file's `rev` moved since the run); for a run that applied none, on a game whose only recipe is a draft, it is the whole file that replaces the draft ("Drafts"); for one without any recipe, a whole new recipe file. A run that applied no recipe on a game whose recipe applies now (one added since) is refused: play again. Each result lints clean as is against the catalog (`wtm_compat::share`; the tests share every draft). Nothing is sent anywhere.

