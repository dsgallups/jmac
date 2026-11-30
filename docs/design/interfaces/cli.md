# Interface: the `wintomac` CLI output contract

- **Owner:** Core (WP-0.3). Frozen at M0. Each command's handler (`crates/wintomac-cli/src/cmd/<domain>.rs`) belongs to the work package named below; the keys belong to this file. Adding a key is additive (note it in [`../contract-changes.md`](../contract-changes.md)); renaming or removing one, or changing a value's vocabulary, is a contract change.
- **Source of truth for the shapes:** one insta snapshot per command on `FakeCore`, in `crates/wintomac-cli/tests/snapshots/<case>.snap` (test `crates/wintomac-cli/tests/commands.rs`). Every case also runs on the M0 product core, where it exits 3 (`<case>::m0_core_exits_3`). The clap tree is snapshotted in `tree__clap_tree.snap`.
- **Tests:** `cargo nextest run -p wintomac-cli` (snapshots, contract checks, exit codes, the binary, the crash hook).
- **M4 Wave 0** (contracts E1–E13, `contract-changes.md` "M4 Wave 0" section 5) froze every M4 command and key below at once, including the breaking `game explain`/`plan` value-key rename (E9), so no M4 work package edits this file. Each new command exits 3 naming its WP on the product core until that WP fills it (checked in the WP's own `crates/wintomac-cli/tests/m4_<domain>_core.rs`); the keys whose DTO fields the default world leaves unset are snapshotted on `FakeCore`'s `m4` scenario (`m4_*.snap`).

## Conventions (ARCHITECTURE §16.5 "Output contract")

- **stdout** carries stable `key=value` lines, one fact per line. Logs and job progress (`[job N] step 1/3: fetch`) go to **stderr** and are not part of the contract. One notice is printed there too, because it explains a longer wait: `[steam] The main display changed while Steam (Windows) was running: …` when a `run` restarts the client first (ARCHITECTURE §7.2 "Displays").
- **Keys** are `snake_case` parts joined by `.`, each optionally indexed: `chain[0]`, `chain[0].layer`, `app_588430`, `graphics.chain.origin`. A key appears at most once. Lists use `<item>[<i>].<field>`, indexes from 0, usually preceded by `count=`.
- **Names in value keys** (M4 contracts E9): after `env.`, `dll_overrides.`, `registry.`, `file_edit.` and `launch.replace_exe.` a value key carries a name as the recipe file spells it (an environment variable, a DLL, a registry value path, `<path>#<section>#<key>`, an exe), which may hold capitals and punctuation but never `=` or a control character: `env.DXVK_HUD=fps`, `env.DXVK_HUD.layer=user`, `dll_overrides.d3dcompiler_47=n,b`. Read them with `sed -n 's/^env\.DXVK_HUD=//p'` (escape the dots). `output::valid_key` enforces this.
- **Values** never contain a newline. Booleans are `true`/`false`; sizes are bytes (`*_bytes`), durations milliseconds (`*_ms`); enum values come from the types' `key()` methods, never from serde (`Outcome::key()` → `clean_exit`, `FocusState::key()` → `user-active-elsewhere`, `Layer::key()` → `recipe:588430@3`, `DrmKind::key()` → `steam-stub`, `SteamClientState::key()` → `login_required`).
- **Absent facts are omitted**, never printed empty (`persona=` only when signed in). Lists that are facts in themselves print even when empty (`redists=`).
- **`--json`** (global, any command): one compact JSON object with exactly the same keys in the same order, values typed (numbers, booleans, strings): `wintomac doctor --json | grep -q '"leaks":0'`.
- **Program output** (`run --exe` only): the program's own stdout lines (from `wine.log`) follow the keys verbatim, so test apps print `key=value` too (`underruns=0`). In JSON they are the `program_output` array. `recipe share` prints its recipe snippet the same way, after a `---` line (M4 contracts E10): text to paste, not keys. Wine's lines, a renderer's (MoltenVK's `[mvk-…]` records with their tab-indented detail) and the HUD's are not the program's. `run <game-id>` echoes nothing: a game's own output stays in its session's `wine.log` (`logs/sessions/<slug>/<ts>/`), so its stdout carries the keys alone (contract-changes "M3 overnight: cli-stdout").
- **Errors:** a failed command prints `error=<key>` and `message=<one sentence>` (plus `required_bytes=`/`available_bytes=` for `no_space`) on stdout and the message and detail on stderr. `error` values: `not_found`, `invalid_input`, `conflict`, `busy`, `needs_user_action`, `network`, `no_space`, `integrity`, `unsupported`, `timeout`, `internal` (`ErrorKind` in snake_case), plus `not_implemented` (an M0 stub) and `cancelled`.
- **Exit codes:** 0 ok; 1 failure; 2 usage (clap; `--help`/`--version` exit 0); 3 not implemented (`error=not_implemented`); 4 needs user action (`ErrorKind::NeedsUserAction`, `uninstall` without `--yes`, a run that needs a launcher). Some commands print their keys and still exit 1 (noted below as "exit 1 if …").
- **Gate hygiene** (MILESTONES "Acceptance commands"): read values with `sed -n 's/^key=//p'` and compare with `test`; count with `test "$(… | grep -c X)" -eq N`.

## Commands

Each block lists the keys in output order. `(opt)` = omitted when absent. Owner = the WP that owns the handler and the service.

### doctor (WP-1.7)
`wintomac doctor [--leaks] [--kill-leaks] [--reindex] [--json]`
```
ok=<bool>                      no check failed
installed=<n>                  installed artifacts
leaks=<n>
staging_leftovers=<n>
reindexed=<n>                  (--reindex) artifacts re-indexed from their receipts (`Store::reindex_artifacts`, §5 rule 1)
killed=<n>                     (--kill-leaks) leaked Wine processes it ended
shim_registrations=<n>         (opt; M4 E12, WP-4.4) shim bundles LaunchServices has registered (`DoctorReport.shim_registrations`)
stale_shim_registrations=<n>   (opt; M4 E12, WP-4.4) of those, the ones whose bundle is gone (`wtm_shim::stale_registrations`, E12)
check[i].id=<id>               see the list below
check[i].status=ok|warn|fail
check[i].message=<text>
leak[i].pid=<pid>
leak[i].prefix=<prefix id>     (opt) from the process's cwd (nearest `wintomac-prefix.toml`, or the prefix's wineserver directory)
leak[i].command=<name>
```
Exit 1 if a check failed, or with `--leaks`/`--kill-leaks` if `leaks > 0`.

- **`--kill-leaks`** (WP-1.10) SIGKILLs every leak `--leaks` would list (no Wine environment needed, so it works where Sikarugir's `wineserver -k` aborts under SIP), waits up to 5 s, then runs the `--leaks` checks: `leaks=` is what is left. With `WINTOMAC_DEV_WINE_LOCK` set, and on any non-production data root without it (`$DEV/wine.lock`; WP-4.5.2: a custom root outside `$DEV` scans all of `$DEV` too, and the Dev root `$DEV/home`, which scans only itself, is shared by every worktree's debug app and CLI), it takes that lock without waiting first (re-entering a `cargo xtask with-lock wine` parent): while another live process holds it, the command fails `error=busy` and kills nothing, because another worktree's Wine run (`DirectWineExec` has no journal row) would otherwise be killed. Production takes no lock unless the variable is set. Live sessions are never leaks.

- **Check ids** (the order is WP-1.7's; find a check by id, never by index): `lanes`, `moltenvk_icd`, `macos`, `rosetta`, `apfs`, `space`, `screen_lock`, `displays`, `artifacts`, `locks` (non-production roots only), `prefixes`, `leaks`, `staging`, `windowserver`, `steam`, `sessions`, then `data_root_depth` (M4, WP-4.7; CCR-3.6-5; not part of `--leaks`): `fail` when a runtime this Mac can run would put `kernel32.dll` past Wine's 251-character path limit under the data root, `warn` when only its longest-named DLL would not fit, and no line at all when every runtime fits, so a normal report is unchanged. On an empty data root `lanes` warns ("no runtime installed").
- **`--leaks`** runs only the process checks (`leaks`, `staging`; well under a second, for the safety rules after every Wine command). A plain `doctor` runs every §18 check (about 2–4 s). A leak is a `warn` check, so a plain `doctor` does not fail because another worktree is running Wine; `--leaks` exits 1 on it. A failed process probe is a `fail` check (a leak gate never passes on no data). Processes that live sessions hold (their prefix, leader, wineserver and process group, from the sessions journal) and system tools that map a Wine image (`ReportCrash`, `spindump`) are not leaks.
- **`artifacts`** has the store's semantics: `installed=` is `Store::installed().len()`, `staging_leftovers=` is `Store::staging_entries()`; `ok` (N installed, none known broken, every tree's `tree.sha256` is the manifest its receipt names; "nothing installed yet" without a store), `warn` when the last verify marked a tree `broken` or the fast check fails (names the trees; `artifacts verify --all` is the full check), `fail` when the store cannot be read. A root with neither `state.sqlite` nor `artifacts/` is never opened, so `doctor` creates nothing there.
- **`steam`** reports sign-in (the local account record `steam status` reads), never the Keychain token: `doctor` runs unattended and must not raise a Keychain dialog.
- **`macos`** also reports the last canary run on this macOS build and installed artifact set: `warn` when the set changed since, when artifacts are installed and no run on this build exists, or when the run had unexpected verdicts; `ok` for a clean run on this build and set (or with nothing installed).

### artifacts (WP-1.1)
`artifacts list`
```
installed=<n>  leaks=<n>  staging_leftovers=<n>  count=<n>
artifact[i].id  .kind (runtime|renderer|component|imported|derived)  .version
artifact[i].state=installed|available|installing|broken|user_fetched|user_imported
artifact[i].sha8 (opt)  .size_bytes (opt)  .referents
```
`artifacts install <id> [--refetch]`: `artifact`, `version`, `sha256` (64 hex), `state=installed`, `already_installed`, `fetched_bytes`, `elapsed_ms`.
`artifacts import-local <dir>`: `imported=<n>`, `skipped`, `unknown`, `installed` (after), `elapsed_ms`, `artifact[i]=<id>` (imported).
`artifacts verify <id> | --all`: `checked`, `bad=<n>`, `bad_artifact[i]=<id>`. Exit 1 if `bad > 0`.
`artifacts uninstall <id> --preview`: `artifact`, `removable=<bool>`, `total_bytes`, `item[i].kind` (artifact|template|prefix|snapshot|game|export|archive|cache|logs|shim|keychain|data) `.label` `.size_bytes` `.keep`, `blocker[i]=<text>`.
`artifacts uninstall <id>`: `artifact`, `removed=true`, `freed_bytes`.

### onboard (WP-3.6's job, WP-3.7's command)

`wintomac onboard`: the job behind the app's "Install the game engine". `installed=`, `fetched_bytes=`, `download_ms=`, `template=`, `canaries_passed=`, `canaries_run=`, `elapsed_ms=`, `artifact[i]=`. T0 asserts `elapsed_ms` against `180000 + download_ms` (§11.1).

### template (WP-1.2)
`template build <runtime-id> [--rebuild]`: `template=tmpl-<rt8>-r<rev>`, `runtime`, `ready`, `reused`, `canaries_passed`, `canaries_failed`, `elapsed_ms`. Exit 1 if not ready.

### prefix (WP-1.2)
`<id>` is a prefix id (`g-…`, `steam-…`, `s-…`) or a game id (`steam:967460`).
`prefix create <game-id> | --scratch <name> [--runtime <id>]`: `prefix`, `runtime`, `template`, `elapsed_ms`.
`prefix list`: `count`, `prefix[i].id` `.role` (template|game|steam|export|scratch) `.game` (opt) `.runtime` `.template` (opt) `.sync` (msync|server) `.size_bytes`.
`prefix snapshots <id>`: `count`, `snapshot[i].id` `.created` (RFC 3339 UTC) `.size_bytes` `.last_good`.
`prefix snapshot <id>`, `prefix rollback <id> <snap>`, `prefix reset <id> [--keep-saves]`, `prefix delete <id> [--keep-saves]`: `prefix`, `action=snapshot|rollback|reset|delete`, `snapshot` (opt), `kept_saves`.

### game (WP-1.3b, WP-4.1 in M4; `install-from` WP-4.7, `warm` WP-3.2)
`game add <exe> [--title T]`: `game=<id>`, `title`, `state` (not_installed|installing|installed|running|needs_attention|unavailable).
`game install-from <installer> [--title T] [--interactive]` (M4 E7; Core wrote the handler, WP-4.7 fills `services/library/installer.rs`): `game=<id>`, `title`, `state`, then `exe=<abs path of the installed exe>`, `prefix=<id>` (the game's new prefix, where the installer ran) and `installer_kind=inno|nsis|msi|unknown` (`JobResult::GameInstalled`). `--title` names the game (default: what the installer names, its uninstall entry's `DisplayName` or GOG's `name`, else a name from the installer's file name: `setup_cave_story_1.0.0.6.exe` → `Cave Story`; the slug that names the install folder, the prefix and the shim comes from `--title` or the installer's file name, since it is fixed before the installer runs); `--interactive` shows the installer's own windows instead of a silent install. The app's `game_run_installer(path)` takes the defaults.
`game reset-learned <id>` (M4 E1, WP-4.1): `game`, `reset=true`. It forgets the learned renderers of every build of the game, its "Needs attention" record included.
`game list`: `count`, `game[i].id` `.title` `.state` `.rating` (platinum|gold|silver|bronze|borked|untested) `.renderer` (opt). With a signed-in account it also lists every owned Steam title, `state=not_installed` until it is installed (no new key).
`game scan <id>`: `game`, then the scan keys (below).
`game explain <id>` (and `plan`, `run`; decision 28): a Steam title whose only copy is in a library folder that is not connected is `error=not_found` ("not installed here: … connect its disk, or install it again"), as `game list` shows it `state=not_installed`; `plan` and `run` also raise `Notice { DriveNotConnected }`. `game explain <id>`: `game`, `prefix=<id>` (opt), `runtime` (opt), `steam_route=true` (opt), the chain keys, the value keys, the rejection keys (below). M4 (E9) renamed some value keys: see "Value keys" under `plan`. `steam_route=true` (Core, M4 follow-up; additive) says that a learned route to the Steam prefix is recorded for the title (`GameDetail.steam_route`: the loop's `RerouteToSteam` after a `SteamNotReady` in the title's own prefix records it and does not relaunch), so the next Play goes through Steam; it is absent otherwise, and only a Steam title gets one. Kickoff §11a decision 3 names this key for a `game show` command, which does not exist: `game explain` is that command. Read it with `test "$(wintomac game explain <id> | grep -c '^steam_route=true$')" -eq 1`.
`game remove <id> [--delete-files]`: `game`, `removed`, `deleted_files`, `freed_bytes`. It also unregisters and deletes the game's shims, unless another game in `game list` shares them (same title, same slug: a local game or an installed Steam title). The Steam client's shim is never a game's: a game titled `Steam Client` has a shim of its own. `error=conflict` while the game runs, or while any session runs on those shims (a game of the same title, a `run --exe` of a program with that stem).
`game warm <id>`: `game`, `warm=true`.

### plan (WP-1.3b)
`plan <game-id> | --exe <path> [--renderer <id>] [--json]`
```
game=<id> | exe=<abs path>
prefix=<id> (opt)  runtime=<artifact id>  lane=cx|upstream  launch_model=<LaunchModel::key()>  sync=msync|server
chain keys, value keys, rejection keys
inputs_hash=<64 hex>
```

**Chain keys** (`plan`, `game explain`): `chain[i]=<renderer id>` (§16.5 `chain[N]=`), `chain[i].layer=<Layer::key()>`, `chain[i].vulkan_driver=<renderer id>` (opt).
**Value keys** (every effective value, §16.5 "`layer=` per value"): `<config key>=<value>`, `<config key>.layer=<Layer::key()>`, `<config key>.origin=<file>#<key>`; for example `runtime.sync=msync`, `runtime.sync.layer=lane`, `graphics.chain.layer=recipe:588430@3`. Config keys are `snake_case` parts joined by `.`, except the names after `env.`, `dll_overrides.`, `registry.`, `file_edit.` and `launch.replace_exe.` (Conventions, "Names in value keys").
**Planner-derived value keys** (WP-3.9, additive; same `.layer`/`.origin` pair): `graphics.frame_cap=renderer|metal-paced:<renderer id>|none` for every launch with a renderer (R30: `metal-paced:winemetalgl-3.9.0` when wined3d-GL draws through WineMetalGL, `none` when it stays on Apple GL); for Steam titles `runtime.needs_steam_client=<bool>` (M3's `steam.needs_client`, renamed by E9) and `steam.cloud=via-api|via-applaunch|not-synced`. `prefix=` is `steam-local-<rt8>` for a Steam title that needs the client and `g-<slug>-<rt8>` for a DRM-free one. `launch.args` shows the arguments the game gets, with the placeholders `{display.width}`/`{display.height}` filled (`recipes/README.md` "Placeholders"); when they use one, `launch.display=<w>x<h>` follows (fix/m3-small, additive: the size they took, `.layer` = `runtime.retina`'s, `.origin` = `host#main_display.points` or `host#main_display.pixels`). With no display (no window-server session) `plan` fails `error=not_found` for such a game, as its launch does, and `game explain` shows `launch.args` as configured and no `launch.display`.

**Value keys, M4 (contracts E9; breaking, frozen in M4 Wave 0).** Every config-backed value is printed under the recipe file's own key, as `wtm_compat::explain::values` spells it, so WP-4.3's adoption of that function changes no key. The same strings are `ExplainedValue.key` over IPC (`EffectiveConfigView`, `PlanView`); nothing in `app/src` reads them.
- **Renamed:** `native_feel.retina` → `runtime.retina`; `native_feel.log_pixels` → `runtime.dpi`; `steam.needs_client` → `runtime.needs_steam_client`; `launch.first_window_ms` → `launch.first_window_timeout_s` (seconds, truncated); `env[i]=<KEY>=<value>` → `env.<KEY>=<value>` (`(unset)` for a removed variable); `dll_override[i]=<name>=<mode>` → `dll_overrides.<name>=<mode>` (`n`, `b`, `n,b`, `b,n`, `d`).
- **Unchanged:** every other key, the planner-derived `runtime.id`, `runtime.lane`, `runtime.sync`, `graphics.api`, `graphics.chain`, `graphics.frame_cap`, `steam.cloud` and `known_issue[i]` included; `graphics.max_fps`, `graphics.experimental_ok`, `graphics.metalfx_spatial`, `graphics.hud`, `input.option_is_alt`, `input.command_is_ctrl`, `runtime.advertise_avx`, `runtime.drives`, `runtime.user_dirs`, `steam.launch`, `export.launch`, `launch.args`, `launch.display` (fix/m3-small), `graphics.api_switch` and `graphics.vulkan_driver` keep their names.
- **Additive, printed when set** (WP-4.3, through `compat::explain_values`): `runtime.pin`, `graphics.<api>` (a recipe's per-API chain, `graphics.d3d11`), `graphics.vendor_override`, `registry.<hive>\<key>\<value>`, `file_edit.<path>#<section>#<key>`, `winetricks.verbs`, `launch.replace_exe.<from>`, `launch.working_dir`. The D3DMetal knobs (A4) appear as `env.D3DM_SUPPORT_DXR`, `env.D3DM_MTL4` and `graphics.metalfx_spatial`, each with its recipe key (`graphics.dxr`, `graphics.d3dmetal.mtl4`, `graphics.metalfx_spatial`) as the origin.
- **New in M4:** `input.cursor_clipping=<bool>` (printed once a layer sets it; A3, recipe key `input.cursor_clipping`). `learned.renderer=<renderer id>` (the learned winner of this build, when there is one) and `learned.state=probation|trusted|needs_attention` (once anything is recorded for this build: a winner, a verdict of any renderer, win or fail, or an exhausted chain), both at layer `learned` with origin `learned#<api>`, after `graphics.chain`. `probation`: the chosen renderer has no recorded win for this build, or its latest verdict there is a failure (verbose logs; a renderer-class failure advances the chain). It is also the state after a fallback whose good run was too short to count as a success: only the first renderer's failure is recorded, so there is no `learned.renderer`. `trusted`: its latest recorded verdict for this build is a win (after probation a crash never changes the renderer silently). `needs_attention`: the chain was exhausted for this build (WP-4.1 prints it from the attention record; the game shows "Needs attention").

**Rejection keys:** `rejected[i].renderer`, `rejected[i].reason` (not_installed|not_imported|never|api_unsupported|bitness|unix_arch|lane_caps|no_strategy|macos_too_old|known_broken|experimental|licence|validation_failed|no_vulkan_driver).
**Scan keys** (`game scan`, `steam scan`): `api` (opt; d3d12|d3d11|d3d10|d3d9|d3d8|d3d7|ddraw|opengl|vulkan), `bitness` (opt; x86|x64), `engine` (opt), `drm=<DrmKind::key()>`, `anticheat` (opt), `launcher` (opt), `redists=<id,…>` (always), `manifest_only=<bool>`.

### run (WP-1.5)
`run <game-id> | --exe <path> [--prefix <id>] [--renderer <id>] [--diagnostics] [--timeout S] [-- <args>]`
```
session=<ulid>
game=<id> | exe=<abs path>
renderer=<id> (opt)
outcome=<Outcome::key()>       clean_exit|crash|no_window|hung|stopped_by_user|launcher_handoff|needs_launcher|steam_not_ready|orphaned
exit_code=<i32>                (clean_exit, crash) the Windows exit code
signature=<id>                 (crash, opt) catalog/signatures.toml id
launcher=<id>                  (needs_launcher)
focus=frontmost|user-active-elsewhere|locked|cli
game_mode=not_eligible|identified|paused|on
elapsed_ms=<n>                 start → outcome
spawn_ms=<n>                   Play → process
attempt=<n>                    (opt; M4 A1/E8) the 0-based attempt under the self-healing loop
first_window_ms=<n>            (opt) Play → first window
fullscreen_ms=<n>              (opt) Play → fullscreen
frontmost_ms=<n>               (opt) Play → frontmost
game_mode_on_ms=<n>            (opt) Play → the first Game Mode `on` edge
activation_ms=<n>              (opt) first window → frontmost
hitch_ms=<n>                   (opt) the longest HUD frame interval within ±2 s of the Game Mode `on` edge
hud_frames=<n>                 (opt) frames in the session's HUD log (not `frames=`: a test program prints that one itself); only `--diagnostics` and bench runs have one (U6, 2026-11-09)
steady_frames=<n>              (opt) frames from Game Mode on + 1 s; with the next two, all three or none
steady_p50_milli=<n>           (opt) their median frame time, thousandths of a millisecond
steady_p99_milli=<n>           (opt) their 99th percentile
audio_latency_ms=<n>           (opt) audio output latency (diagnostics sessions)
overlay=absent|loaded|ui       (opt; U8, WP-4.2) Steam titles only: the Steam overlay's best state (renderer DLL mapped, gameoverlayui running)
attempts=<n>                   (opt; M4 E8) attempts of the loop, when it ran
attempt[i].renderer=<id>       each attempt's renderer, in order
attempt[i].outcome=<Outcome::key()>
fallback=<from>-><to>          (opt) the first and the last attempt's renderers, when the loop advanced
<program stdout lines>         (run --exe only; never for run <game-id>)
```
**Sessions under the loop** (M4 E8, WP-4.2): each attempt is its own session, with its own `SessionId`, session dir and `outcome.json` (with `attempt=`). `run` waits for the loop: `session=` names the last attempt, and the outcome keys above are the last attempt's. `sessions stop` accepts any attempt's id and acts on the loop. `attempt=` … `overlay=` are also `outcome.json`'s keys, in this order between `spawn_ms` and `leaks` (`OutcomeRecord::SCHEMA` 2). No M4 key repeats a key the test programs print after `run --exe`'s keys (`frames`, `fps`, `p50_ms`, …; `testapps/README.md`), so `sed -n 's/^key=//p'` reads one value; that is why the HUD log's count is `hud_frames=`. Each attempt's session dir holds `attempt.txt`, and attempts past the first `play.txt` (the Play's id, the first attempt's session); the Play's dir gets `loop-stop` when another process's `sessions stop` asks the loop to stop and `loop-done` when the loop ends, which is how `sessions stop`/`run` in another process reach a loop (ARCHITECTURE §7.7, WP-4.2 R5).
A `steam_not_ready` from the Steam gate prints the gate's reason on stderr (not a key). The same names **and values** are used in `outcome.json` (`OutcomeRecord`: `"outcome":"clean_exit","exit_code":0,…,"focus":"locked","game_mode":"not_eligible","elapsed_ms":…,"spawn_ms":…`), plus `schema`, `session`, `prefix`, `plan_inputs_hash` and `leaks`; `game`, `renderer`, `exit_code`, `signature` and `launcher` are omitted when absent. Exit 0 for clean_exit, stopped_by_user, launcher_handoff; 4 for needs_launcher, steam_not_ready; 1 otherwise (the keys are printed either way).

### sessions (WP-1.5)
`sessions`: `count`, `session[i].id` `.game` (opt) `.title` `.state` (warming|starting|waiting_window|running|stopping|exited) `.renderer` (opt).
`sessions stop <session-id> [--force]`: `session`, `stopped=true`, `mode=graceful|force`, then the outcome keys of `run` (`outcome` … `spawn_ms`, then the M4 keys `attempt` … `fallback`, each when set). A session whose host died is re-adopted first (every command's start-up does that, §7.6); when nobody watches it and it cannot be re-adopted now (the dev Wine lock is busy), the command fails `error=busy` instead of waiting (WP-1.10).

### canary (WP-1.7)
`canary [--matrix] [--runtime <id>] [--renderer <id>] [--fullscreen] [--json]` (without `--matrix`: the validation set)
```
runtime=<id> (opt)  total=<n>  passed=<n>  failed=<n>  unexpected=<n>
case[i].id=<canary id>  .renderer (opt)  .verdict=pass|fail  .expected=pass|fail|not-planned|new  .elapsed_ms  .signature (opt)  .reason (opt)  .fps (opt)  .leaks
```
Exit 0 = every verdict matches `tests/wine/expectations.toml` (`unexpected=0`, an unexpected PASS counts); 1 otherwise.

`canary --game <id> [--renderer <id>]` (M4 E2; WP-4.4 over WP-4.1's `learned::probe_game`): the §10.6 probe of one game's renderer (default: the one its plan starts with) in a throwaway clone of its prefix. It prints the keys above (on the product: `total=0`, no cases), then `probe.renderer=<id>` and `probe.verdict=pass|fail`. Exit 1 also when the probe failed. `--game` cannot be combined with `--matrix`, `--runtime` or `--fullscreen` (exit 2).

- `case[i].reason` is a failed case's reason (the app's `FAIL …` line, a readback mismatch, or the runner's `not run: …`); omitted on a PASS. `case[i].fps` is the program's `fps=` (milli-fps printed back as `120.3`); `case[i].leaks` the Wine processes left after the case (a run aborts on a non-zero count). Added at the WP-1.7 merge (contract-changes "WP-1.7" item 1).
- A case that did not run (a precondition the app refused, such as `mfplay --require-env GST_REGISTRY`, or a launch that could not start) is `case[i].verdict=fail` with its `not run: …` reason, never a pass.
- A case forced onto a renderer that ran on another one does not count: the job stores every verdict, then fails with `error=internal` naming the cases (exit 1).
- On a data root without the matrix's runtime: `error=not_found` (`runtime/<id> is not installed in <data>: …`), exit 1, before any job, stored report or `log stream` exists.
- Every run is stored as `<data>/diag/canaries/<macOS build>/<artifact set, 16 hex>/<unix ms>.json` (reasons and measured keys included) with `last.toml` beside it, which `doctor`'s `macos` check reads.

### controllers (WP-4.5; M4 E3)
`controllers list`: `count`, `pad[i].id` `.name` `.seen_by_macos` `.seen_by_wine` `.duplicate` (Wine sees it twice) `.raw_hid=on|off|auto` (`auto`: Wine's own choice).
`controllers test [--seconds S]`: runs the input test program until it ends (or `S` seconds, then a graceful stop), then prints every input it saw, in order: `event[i]=button|axis|connect|disconnect` (`InputEvent::kind_key()`), `event[i].pad`, `event[i].control` (the test program's name: `a`, `left_x`, `right_trigger`, `button_7`, `pov_0`, `connected`), `event[i].value_milli` (buttons 0/1000, XInput sticks −1000..1000, triggers 0..1000, DirectInput axes and sliders −1000..1000, and `pov_<n>` the hat's angle in thousandths of a degree (0..359 990), `-1` when centred); then `session=<ulid>` and `outcome=<Outcome::key()>`. Exit as `run` (0 for clean_exit or stopped_by_user). `error=conflict` while another controller test runs or starts (in any process), and the "Stop X and start inputtest?" conflict while a game runs. Count events with `grep -c '^event\[[0-9]*\]='`.
`controllers raw-hid <pad> on|off|auto`: `pad`, `raw_hid=on|off|auto` (the pad's knob as the list now reports it). `error=not_found` for an unknown pad; `error=invalid_input` for a pad without vendor and product ids (one only `GCController` lists). The knob is per HID model (`<vid>:<pid>`), so it changes every pad of that model. Every prefix gets it at its next plan's reconcile, and winebus applies it to a pad as the pad appears, so it reaches a pad once that prefix's Wine server restarts (for a Steam title: once the Steam client restarts) or the pad is plugged in again [I]; a pad a running server already shows keeps its mode.

### steam (WP-1.8a; `steam client` WP-1.8b)
No command prints a token, an account name or `account.config` (hard rules 1 and 9).
`steam qr-probe`: `challenge_url_host` (`s.team`), `expires_in_s`.
`steam signin [--timeout S]`, `steam status`:
```
signed_in=<bool>  persona=<public name> (opt)  keychain_service=<service>
client_state=<SteamClientState::key()>   absent|stopped|starting|login_required|ready|updating|broken
downloader=steamroom|depotdownloader|client  library_folders=<n>   (the real count of libraries.toml from WP-4.6 on, M4 E13; no key change)
app_<appid>=installed|absent|updating    one per app in the local library index
away_<appid>=<library folder id>        (opt) decision 28: the title's only copy is in this folder, whose disk is not connected; app_<appid>=absent
extra_<appid>=<library folder id>[,<id>…] (opt) decision 28: connected folders holding a copy that does not play (the copy installed last plays)
```
Decision 28 (additive, contract-changes "M4: wave 8 unplugged like Steam (`fix/m4-w8-unplugged-like-steam`), 2026-11-22"): a title whose only copy is in a library folder that is not connected is listed (`app_<appid>=absent` plus `away_<appid>=`), so the ids are the connected folders' acfs, the owned list and these. Read them with `test "$(wintomac steam status | sed -n 's/^away_356670=//p')" = lf-2`.
`steam signout [--delete-client-prefix]`: `signed_in=false`, `client_prefix_deleted`.
`steam library [--refresh] [--count] [--filter installed|linux-only|needs-launcher|needs-steam-client|mac-native] [--compare-client]`: `refreshed=true` (with `--refresh`), `filter` (opt), `count=<n>`; with `--compare-client` (WP-3.1, additive) also `ours_count=<n>`, `wide_count=<n>` (opt: the CM's owned list now, to the product's own request (the free sub and unvetted apps included since contract-changes "M3 overnight: free-games (`fix/m3-free-games`), 2026-11-09", so `only_wide` is empty right after a `--refresh` and otherwise names what the next refresh adds); absent when the CM could not be asked), `client_count=<n>` (opt: games in the Windows client's cache, absent when it has none), `only_wide=<n>`, `only_client=<n>`, `only_ours=<n>`, each followed by `only_<list>[i].appid` `.title` and `.type` (opt), and `client_other.<type>=<n>`; without `--count` also `app[i].appid` `.title` `.state` `.platforms` (`windows,linux`), and (M4 E5, WP-4.6) `.class=macos|windows|linux` (opt: the build wintomac plays, `Platform`'s spelling; absent until the platform is known) and `.launcher=<launchers.toml id>` (opt).
`steam install <appid> [--downloader …] [--dlc all|none|<ids>] [--language L] [--branch B] [--library <id>]`: `appid`, `app_<appid>=installed`, `downloader`, `downloaded_bytes`, `elapsed_ms`, `client_restart=none|restarted|needed` (WP-3.1, additive: an acf written while the client runs is not seen until it restarts; `needed` also prints what to do on stderr and raises `Notice { SteamClientRestart }`), `library=<library folder id>` (M4 E4: where it is installed). `--library` (WP-4.6) names a `library-folder list` id; without it a new title goes to the default folder and an installed one stays where it is. An unknown id is `not_found`. A title whose only copy is in a library folder that is not connected counts as not installed (decision 28, as in Steam): it installs into `--library` or the default folder, repeating its recorded branch, language and DLC where they are not given, and nothing is written to the folder that is away; when that disk is back, the copy installed last plays and the other is an extra copy (`extra_<appid>=` in `steam status`). `error=conflict` for `--library` naming a folder that is not connected (with `Notice { DriveNotConnected }`), for `--library` naming another folder than the one an installed title is in (except the folder where its record's install was cut off before its acf: that install goes on there, beside the other copy), and for a Mac-native title whose per-game source is macOS (it plays in Steam for Mac: `steam open`).
`steam uninstall <appid> [--delete-files] [--library <id>]`: `appid`, `app_<appid>=absent|installed`, `deleted_files`, `removed_from=<id>` (opt), `library=<id>` (opt). `error=conflict` while the title's only copy is in a library folder that is not connected. Decision 28 (additive): with an extra copy in another connected folder, the copy that plays goes and the install record names the remaining copy, which plays: `app_<appid>=installed` and `library=<its folder>`. `--library <id>` removes only the extra copy in that folder (the record and the copy that plays stay): `app_<appid>=installed`, `removed_from=<id>`, `library=<the folder of the copy that plays>`; `error=not_found` for an unknown folder or one with no copy, `error=conflict` for a folder that is not connected (with the notice) and for the folder of the copy that plays.
`steam verify <appid>`: `appid`, `bad_chunks=<n>` (bad chunks found and re-fetched), `refetched_bytes`. `error=conflict` while the title's library folder is not connected.
`steam adopt <dir>`: `library_folder=<id>`, `adopted=<n>`, `app[i]=<appid>`.
`steam open <appid>` (M4 E6, WP-4.6): hands a Mac-native or Linux-only title to the Mac app that plays it. `appid`, `handler=native-steam|steamac`, `action=run|install|install-handler` (`install`: the handler installs the title first; `install-handler`: the handler is missing and its download page opened), `launched=<bool>`. Exit 1 if `launched=false`; `error=unsupported` for a title that runs in Wine; `error=not_found` while the library knows no platform for it.
`steam scan <appid> [--manifest-only]`: `appid`, then the scan keys.
`steam client provision|start|show|stop|status|repair|rebuild [--timeout S] [--pin <build>] [--scratch] [--show]`: `action`, `client_state`, `prefix=<id>` (opt), `build` (opt), `scratch`, `elapsed_ms` (opt). `start` turns Steam Input off in the Windows client before every start (WP-4.5 task 4), so a switch turned on in the client does not survive a restart.

### storage (WP-4.10)
`storage report [--json]`: `free_bytes`, `reserve_bytes`, `artifacts_bytes`, `archives_bytes`, `caches_bytes`, `logs_bytes`, `games=<n>`, `game[i].id` `.title` `.files_bytes` `.prefix_bytes` `.snapshots_bytes`, then (M4 E11) one entry per volume that holds the data root or a library folder: `volume[i].mount=<the volume's PathRef>` (`volume:<mount point>`, e.g. `volume:/System/Volumes/Data`; WP-4.10) `.free_bytes` `.total_bytes` `.data_root=<bool>`.
`storage purge archives|snapshots|caches|logs …`: `purged=<target,…>` (sorted), `removed`, `freed_bytes`. `snapshots` removes every snapshot but `last-good` of each prefix (C14, `snapshot::remove`, filled by WP-4.7), skipping a prefix a live session or a running wineserver uses or whose lock another job holds; it runs last.

### library-folder (WP-4.10)
`library-folder add <dir>`: `library_folder=<id>`, `display`, `drive=<letter>`. `error=invalid_input` for a path that is not an existing absolute directory, one inside or around the data root (or holding the home folder), or one nested with a listed folder; `error=conflict` for a folder already listed or when all 19 letters are used (WP-4.10, no key change).
`library-folder list`: `count`, `library_folder[i].id` `.display` `.drive` `.connected` `.apps` `.free_bytes` (opt, M4 E11: free space on its volume; absent while it is not connected).
`library-folder remove <id>`: `library_folder`, `removed=true`. `error=conflict` (exit 1, no key change) for the default folder, a folder with installed apps, or one a running session uses (M4 E11); `error=not_found` for an unknown id (WP-4.10).

### update (WP-3.8)
`update check`: `current=<version>`, `available=<bool>`, then (when available) `latest`, `channel=stable|candidate`, `url`, `published` (`YYYY-MM-DD`). When the release list cannot be seen, the check fails with the usual error keys instead of `available=false` (WP-4.5.2, G32; no key change): `error=not_found` (exit 1) for GitHub's 404 (a private or missing repository), `error=network` for a rate limit (403, 429), another HTTP status or no connection, `error=timeout` when curl ran out of time; `message=` says why.

### uninstall (WP-6.8)
`uninstall [--keep-games] [--keep-exports]` (no `--yes`): `confirmed=false`, then the preview keys (`total_bytes`, `item[i].kind/.label/.size_bytes/.keep`, `blocker[i]`); exit 4, nothing removed.
`uninstall … --yes`: `confirmed=true`, `uninstalled=true`, `removed`, `freed_bytes`, `kept_games`, `kept_exports`.

### d3dmetal (WP-1.3a)
`d3dmetal import <dmg>`: `imported=true`, `version`, `renderer=d3dmetal-<ver>`.
`d3dmetal status`: `imported=<bool>`, `version` (opt), `renderer` (opt), `candidate=<dmg path>` (opt, a GPTK DMG waiting in Downloads).

### recipe (WP-1.6)
`recipe lint [path]`: `files`, `errors`, `warnings`, `problem[i].file` `.level` (error|warning) `.message`. Exit 1 if `errors > 0`.
`recipe explain <game-id>`: `game`, `recipe` (opt), `rev` (opt), `engine` (opt), `rating`, `variant[i]=<n>`, `flag[i]=<issue flag>`, `layer[i]=<Layer::key()>` (lowest precedence first).
`recipe share <game-id> --rating platinum|gold|silver|bronze|borked` (M4 E10, WP-4.3): `file=<recipe file it belongs in>`, `new_file=<bool>` (a whole new recipe file, or a `[[tested]]` row to append), then a `---` line and the snippet's lines verbatim (TOML; the `program_output` array in JSON).
`recipe hint <appid>` (M4 E10, WP-4.3): `protondb.tier` (platinum|gold|silver|bronze|borked|untested), `protondb.reports`, `protondb.snapshot` (`202610`, or `live`), `protondb.source=sidecar|live` (opt), when ProtonDB lists the title; `anticheat.support=not-supported|wine-proton|unknown` when the anti-cheat side-car is installed. Each fact is omitted when unknown. Nothing is fetched while Settings' `protondb_online` is off (the default on every non-production root).

### export (WP-5.1)
`export <game-id> --mode standalone|linked [--dest <dir>] [--no-game-files]`: `game`, `mode`, `bundle=<path of the .app>`, `size_bytes`, `elapsed_ms`, `warning[i]` (d3dmetal_dropped|steam_needed|this_mac_only|no_game_files).

### export-prepare (WP-5.5)
`export-prepare --game <id> --emit <path>`: `game`, `emitted=<path>`, `inputs_hash`.

### bench (WP-4.4)
`bench run <game-id> | --suite no-account [--runs 3]`: `target` (`<game id>` or `suite:<name>`), `runs`, `focus`, `case[i].id` `.fps_median` `.fps_p1_low`, and (M4 E12) `.cache=cold|warm`, `.stutter_per_min_milli` (opt; frames over twice the median per minute, in thousandths), `.frames` (opt), `.renderer` (opt), `.results=<path of the per-run records>` (opt), and (m4 follow-up bench-fps-capped-at-refresh, 2026-11-16) `.own_fps_milli` (opt; the game's own FPS in thousandths, the median over the valid runs whose results give one: `fps_median` is the HUD's present rate, which stops at the display's refresh) and `.fps_capped_at_hz=<Hz>` (opt; the display refresh that the case's best FPS figure, its own FPS or else `fps_median`, sits at within 1 %: a change above it does not show).
`bench compare <baseline>`: `baseline`, `regressions=<n>`, `case[i].id` `.fps_median` `.baseline_fps_median` `.verdict=ok|regressed`, and (M4, `BenchDelta`) `.cache=cold|warm`, `.renderer` (opt), `.stutter_per_min_milli` (opt), `.baseline_stutter_per_min_milli` (opt), and (m4 follow-up bench-fps-capped-at-refresh, 2026-11-16) `.own_fps_milli` (opt), `.baseline_own_fps_milli` (opt), `.fps_capped_at_hz=<Hz>` (opt; the results row's, as in `bench run`) and `.baseline_fps_capped_at_hz=<Hz>` (opt; the baseline row's). A case that passed with either set shows only that its FPS did not drop below that refresh; as everywhere in this command, the unprefixed key is the results row's and `baseline_` the baseline row's. Exit 1 if `regressions > 0`. A warm case is `regressed` at a drop of 7 % or more in `fps_median`, or in the game's own FPS where the baseline has it (a results row without it then fails too), or at a stutter rise of 25 % or more (`bench/README.md`). `cargo xtask bench compare` prints the same keys.

### replay (WP-4.4)
`replay <plan.json>`: `plan`, `inputs_hash`, `matches=<bool>`, `diff[i]=<field>`. Exit 1 if not matching.

### diag (WP-4.4)
`diag bundle [--game <id>]`: `bundle=<path of the zip>`, `size_bytes`, `issue_title=<pre-filled issue title>` and `issue=<path of the ISSUE.md beside the zip>` (M4 E12, WP-4.4; sent nowhere).

## The keys MILESTONES' gates rely on (§16.5 table)

| Key | Command(s) |
|---|---|
| `chain[N]=<renderer id>` | `plan` (also `game explain`) |
| `prefix=<id>`, `<key>.layer=<layer>` per value | `game explain` (also `plan`) |
| `outcome=`, `focus=`, `game_mode=`, `elapsed_ms=`, `spawn_ms=` | `run` |
| `elapsed_ms=` | `template build`, `prefix create` |
| `client_state=`, `prefix=` | `steam client status`, `steam client provision` |
| `app_<id>=installed\|absent\|updating`, `away_<id>=`, `extra_<id>=` (opt, decision 28), `keychain_service=` | `steam status` |
| `count=<n>` | `steam library --count` |
| `bad_chunks=<n>` | `steam verify` |
| `installed=`, `leaks=`, `staging_leftovers=` | `artifacts list`, `doctor` (`doctor --json`: `"leaks":0`, `"staging_leftovers":0`) |
| `drm=`, `redists=` | `steam scan --manifest-only` |
| `challenge_url_host=` | `steam qr-probe` |
| `imported=` | `d3dmetal status` |

`crates/wintomac-cli/tests/commands.rs` `gates::milestone_gate_keys_parse` reads each of them from `FakeCore` the way the gates do.

## Deviations and open points

- `client_state=` prints `SteamClientState::key()`, which spells the login state `login_required`, as MILESTONES (M1 exit 7, WP-1.8b, WP-6.4) greps it. Decided at the WP-0.3 merge (CCR-0.3-1, option a); serde keeps `needsLogin`.
- Commands and flags beyond the original §16.5 that MILESTONES' acceptance commands use: `game warm <id>`, `steam signin --timeout`, `steam signout --delete-client-prefix`, `steam client … --show`, and the global `--json`. Recorded in `contract-changes.md` (WP-0.3 item 2) and folded into §16.5 at the merge.
