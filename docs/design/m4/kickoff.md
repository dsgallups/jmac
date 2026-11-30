# M4 kickoff plan: feels native, self-heals, every backend

Planned read-only on `int/m3` at 6620e70 (2026-11-09), from MILESTONES M4 (WP-4.1 to WP-4.10, exit criteria 1–9), DECISIONS, `contract-changes.md`, `ATTENDED_QUEUE.md` (last row 46), research 09 and five per-WP reader maps. The exact contract list is in `m4-contracts.md` beside this file.

**Decisions.** The user answered U1–U4 and U8 on 2026-11-09, and U5–U7, U9 and U10 later that day (section 11a; U6 was left to Core). Where this plan still reads as before those answers, section 11a wins.

**Tags.** **[overnight]** = an unattended run can finish it (no user, no fullscreen, no login, no unapproved download). **[wine-q]** = a real-Wine step; it goes through the serial Wine queue below, never ad hoc. **[A-lite]** / **[attended]** = queued for the user as an `ATTENDED_QUEUE.md` row. **[approval]** = needs a user decision or a download approval first.

---

## 0. Where M4 starts

- **`int/m3`** is at 6620e70: the M3 sitting rows pass except row 44 (Dock Quit froze the app); rows 21 and 43 are deferred. M3 is not merged into `main`.
- **Pending M3 fix branches** (not merged into `int/m3`): `fix/m3-app-quit` (1 commit, ac6a098; touches `wtm-supervisor/src/{session,supervisor}.rs`, `wtm-sys/src/activation.rs`, `core.rs`, `wiring.rs`, `seams.rs`), `fix/m3-cli-stdout` (2 commits to de43a88; `services/sessions.rs`, `api/sessions.rs`, `cli.md`), `fix/m3-free-games` (1 commit, 049504d; `wtm-steam` auth/library, `cli.rs`, `api/steam.rs`). `fix/m3-shim-identity` has no commits; its finding (Cmd+Tab shows the shim folder name, 32-bit titles show "wine") moves to WP-4.5, which owns `wtm-shim` in M4.
- **Parked early M4 branches**, cut at ff1ef15 and now 152 commits behind `int/m3`. They are port sources, never merge sources:
  - `wp/4.1-self-healing-backends` (4 commits, ~4.9k lines): learned store and `0060_learned.sql`, D3DMetal in the chains, the §10.6 probe, cnc-ddraw, native-feel env and frame cap, `select_*` IT 4/4 on that base, `select_support/{ddrawtri,drmexit}.c`.
  - `wp/4.3-compat-breadth` (2 commits, ~10.7k lines): ProtonDB and anti-cheat side-cars, live hints, the protonfixes importer (hand-written parser), 124 imported recipes, the winetricks pin and allowlist, flags, staleness, Share, `docs/design/licences.md` (`areweanticheatyet: redistributable`, MIT), `0070_protondb.sql`, four `catalog/components.toml` pins.
  - `wp/4.5-controllers-input` (1 commit, 863eab8): all five WP-4.5 tasks.
  - Their bases predate the drive-letter layout, the Scoped Steam prefix, the stub-exe scan, the concurrency check and the launch alias, so every ported result is re-verified.
- **This Mac:** macOS 26.6.2 (25G83), so the dappermint canary runs rather than skips. Disk: **101 GiB free of 926** (89 % used). Existing worktree `target/` dirs hold about 224 GB (`int-m3` 108G, `fix-m3-app-quit` 29G, `m2-sitting` 28G, `fix-m3-free-games` 21G, `fix-m3-cli-stdout` 19G, `fix-m3-shim-identity` 19G). See risk R1.

## 1. Ground rules for every M4 agent

1. **Branches.** `wp/4.0-contracts` is cut from `int/m3` after Wave −1. `int/m4` = `int/m3` + `wp/4.0-contracts`. Every other WP branch is cut from `int/m4` after that merge, in a worktree `~/repo/wintomac-wt/wp-4.N`. New names, so the parked refs stay untouched: `wp/4.1-self-healing`, `wp/4.2-native-feel`, `wp/4.3-compat`, `wp/4.4a-testapps`, `wp/4.4-diag-bench`, `wp/4.5-controllers`, `wp/4.6-library-breadth`, `wp/4.7-installers`, `wp/4.8-ui-breadth`, `wp/4.10-storage`. Never push. Commit only when the orchestrator asks.
2. **Ownership.** MILESTONES "Owns", plus the carve-outs in `m4-contracts.md` G3. A WP that needs a shared root after Wave 0 appends a request to `contract-changes.md` and waits for Core; it never edits the root itself.
3. **Merge order** (WP-4.9's, with Wave 0 and the testapps slice ahead): **4.0 → 4.4a → 4.10 → 4.7 → 4.3 → 4.1 → 4.2 → 4.5 → 4.6 → 4.4 → 4.8.** Each merge reruns that WP's accept lines on `int/m4`, `cargo xtask check` and `cargo nextest run`.
4. **Wine queue.** One Wine process tree per machine. Agents write and run fake-Wine tests freely and in parallel. Every real-Wine line ([wine-q]) is handed to one orchestrator-owned runner that executes the queue in section 8, one case at a time, windowed, under `cargo xtask with-lock wine`, with a deadline, then `wintomac doctor --leaks`. Agents never queue on `wine.lock` themselves: five worktrees waiting on one lock would hit the 30-min bound. Arm a tested stall watchdog before each unattended stretch (memory "No silent stalls").
5. **Data roots.** WP agents use scratch roots (`$DEV/it/<run>`). M3 is in `main` since 2026-11-09 (U3, `1b417df`), so risk R5 no longer blocks an M4 build on `$DEV/home`: Core's signed-in-root steps (attended rows, the signed-in halves of the exits) may run one there. WP agents still never do. Every M4 tree descends from `int/m2`, so no M4 binary sends `GenerateAccessTokenForApp`; the MILESTONES preamble gates still run.
6. **Capacity.** At most four WP agents build at once, `CARGO_BUILD_JOBS=4` each, and disk is checked before each wave (R1). No DMGs (`--bundles app` only). No fullscreen without the user's window. Stop at any login screen.
7. **Downloads.** Only after the user approves the named file (section 10; U1 approved the lines listed in section 11a), only under `$DEV/downloads`, sha256-pinned in `catalog/`, from the upstream URL in the research. D3DMetal is never downloaded. Agents never fetch protondb.com (its robots.txt disallows AI crawlers); the live ProtonDB client is tested against a local fake server only.
8. **Attended rows.** Rows 47–69 (section 9) are written once by Core in Wave 0. A WP reports corrections in its `contract-changes.md` entry; Core applies them at merge.
9. **Steam launch options.** wintomac never writes Steam launch options into the account's `localconfig.vdf`. A launch option reaches Steam only through a copy button whose text the user pastes into Steam (U8, 2026-11-09).

---

## 2. Wave −1: close M3 (Core) — [overnight] except where marked

1. Review and merge into `int/m3`, one at a time: `fix/m3-cli-stdout`, `fix/m3-free-games`, `fix/m3-app-quit` (its base is 4 commits behind; it overlaps `fix/m3-cli-stdout` only through `contract-changes.md`). After each: `cargo xtask check`, `cargo nextest run`, the two `strings -a target/debug/wintomac` token gates.
2. Record `fix/m3-shim-identity` as empty and hand its finding to WP-4.5 (task 4.5-9).
3. **[approval]** Reclaim disk: `cargo clean` in the merged fix worktrees and `m2-sitting` (about 116 GB), then `git worktree remove` for merged trees (branches kept). Build caches are regenerable, but this is the user's disk, so ask once. **Done 2026-11-09 (U2):** the build caches were reclaimed.
4. **[attended]** Row 44 rerun (Dock Quit, logout-style quit) on the fixed `int/m3`. Then the user's go to merge `int/m3` into `main`. Not a blocker for cutting `int/m4`, but it is the gate for running M4 builds on `$DEV/home` (R5). **Done 2026-11-09 (U3):** M3 was merged into `main` at `1b417df` after `cargo xtask audit`, the full real-Wine tier and rows 25, 27 and 28.

## 3. Wave 0: `wp/4.0-contracts` (Core) — [overnight], about one night

Implements `m4-contracts.md` sections A–H in one branch:
- `wtm-model` additions (A1–A14), catalog types and files (A13, G1–G5).
- `wtm-store` migrations 0060/0070/0090 with their DDL (from the parked branches for 0060 and 0070), the accessor stubs, `libraries.rs`, `preflight_at`, `read_only`, `space`, the new `Paths` (B1–B4).
- The cross-WP seams in `library.rs`, `sessions.rs`, `steam.rs`, `diag.rs`, `artifacts.rs`, `prefix.rs`, `wiring.rs`, the supervisor's winetricks arm, `jobs.rs` (C1–C9).
- Per-domain stub tests (C10), FakeCore M4 scenarios (C11), `crates/wtm-dyld-exec` (C12), `open_known_page` (C13).
- All IPC DTOs and commands, Tauri wrappers, one `bindings.ts` regeneration (D1–D13).
- The clap tree, `cmd/controllers.rs` stub, the `install-from` handler and every key in `cli.md` (E1–E13), including the breaking `game explain` rename.
- `Cargo.toml` features and deps (F1–F8).
- MILESTONES preamble and accept-line fixes, queue rows 47–69, the contract-changes entry, the ARCHITECTURE folds (H1–H4).

**Accept (Core):** `cargo xtask check && cargo nextest run && npm --prefix app test && npm --prefix app run check`; `cargo test -p wintomac-app export_typescript_bindings` leaves `bindings.ts` unchanged on a second run; every new CLI command exits 3 naming its WP on the real core and prints its frozen keys on FakeCore (snapshot tests); `cargo tree -e normal -p wintomac-core | grep -c tauri` is 0.

### Wave 0R: research in parallel with Wave 0 (read-only, no repo writes) — [overnight]

Each produces notes in the scratchpad that its WP commits later.
- **4.6-R** Read steamac's source (github.com/fxgl/steamac): its bundle id, whether it takes an app id (URL scheme or argv), and whether it claims `steam://`. Read public sources for EA app, Ubisoft Connect, Rockstar and Battle.net launch markers (`link2ea://`, uplay/upc loaders, exe names).
- **4.4-R** Find a free DirectDraw title and a free D3D12 title that draws on Wine vkd3d (DXBC/SM5.1, not DXIL), and check whether Xonotic, UZDoom and Freedoom publish digests and whether the Xonotic 0.8.6 zip ships `the-big-keybench.dem`. If no title qualifies, record the gap (exit 8 allows it).
- **4.2-R** Read Wine's mac-driver quit path (why Cmd+Q sends nothing and Dock Quit sends no WM_CLOSE) and draft the knob or M7-patch proposal.
- **4.3-R** Re-check that AreWeAntiCheatYet's licence at the pinned commit is still MIT (licences.md verdict `redistributable`).

---

## 4. Wave 1: the merge-first chain — start together after Wave 0 merges

File sets are disjoint thanks to Wave 0. Four agents plus the small testapps slice.

### WP-4.4a Test apps for M4 (Team Quality, slice of WP-4.4) · S · [overnight]

Branch `wp/4.4a-testapps`. Owns `testapps/**` for this slice.
1. Adopt `ddrawtri.c` from `wp/4.1-self-healing-backends:crates/wtm-it/tests/select_support/` as `testapps/src/ddrawtri.c`, i686 only → `ddrawtri32.exe`. It is windowed, `DDSCL_NORMAL`, never changes the display mode, and reports `ddraw_impl=cnc-ddraw|other`.
2. Adopt `drmexit.c` (prints Steamworks' `[S_API FAIL] SteamAPI_Init() failed` lines, exits 1) → `drmexit.exe`.
3. Write `fakesetup.c`, an Inno-style fake installer for WP-4.7's `prefix_installer_flow`:
   - it accepts `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=<dir>`;
   - it copies a payload test app into `<dir>`;
   - it writes the uninstall key (`InstallLocation`, `DisplayIcon`);
   - optionally it writes a `goggame-*.info` with `playTasks`.
4. Add `--mode WxH` (a display-mode request) and `--hdr` (an HDR swapchain) to `d3d11tri`/`d3d9tri` for WP-4.2's experiments, off by default.

**Accept:** `cargo xtask testapps && test -s testapps/bin/ddrawtri32.exe && test -s testapps/bin/drmexit.exe && test -s testapps/bin/fakesetup.exe`.

### WP-4.10 Storage, space and backups (Team Store) · M · mostly [overnight]

Branch `wp/4.10-storage`. Owns `wtm-store/**` (minus the G3 carve-outs), `wtm-fetch/**`, `services/storage.rs`, `api/storage.rs`, `cmd/{storage,library_folder}.rs`, `wtm-it/tests/store_*.rs`, `0090_storage.sql`.

Unattended tasks:
1. Fill `libraries.rs`:
   - `steam/libraries.toml` schema 1, written atomically under `locks/steam-libraries.lock`; readers accept N and N−1.
   - Stable letters: assigned once, never reused while listed, never `y:`; removing a middle folder shifts nothing.
   - `add` / `remove` / `connected` (the marker must match, not only the path) / `register_in_place` (`<dir>`, `<dir>/SteamLibrary`, a CrossOver/Whisky bottle's `drive_c/Program Files (x86)/Steam`).
2. `library_folder_add/list/remove` in `services/storage.rs`:
   - validation: an absolute, existing directory, not inside `$DATA` or another folder;
   - `SteamLibrary/steamapps` and the marker are created on add;
   - the list counts `appmanifest_*.acf`;
   - `NoticeCode::DriveNotConnected` when a folder is missing;
   - remove refuses the default folder, a folder with installed apps and a folder with a running session (`Conflict`).
3. `Store::preflight_at` through `wtm_sys::diskspace` (then drop `statvfs_free` and the nix `fs` feature); the `space` estimates.
4. Before refusing, evict kept archives that no current pin needs, oldest `last_used_at` first, then check again.
5. Read-only mode: the first `SQLITE_FULL` turns `StateDb` read-only; `Store::read_only()`; test `enospc_sqlite_full_turns_read_only` with `PRAGMA max_page_count`.
6. `enospc_*` tests for a mid-step ENOSPC in `wtm-fetch` (`.part` write, extraction) → `Interrupted`, then a clean resume.
7. `0090` sizes cache.
8. `storage_report`:
   - free space and reserve, plus per-volume figures (D8);
   - artifacts, kept archives, caches, logs;
   - per game: files, prefix and snapshot divergence;
   - walked in `spawn_blocking` with a bound.
9. The `storage_purge` job for archives (30 days, unpinned), snapshots (never `last-good`, under the prefix flock, skipped while a session runs), caches and logs (never a live session's dir).
10. `Store::apply_exclusions()`:
    - `.metadata_never_index` plus `tmutil addexclusion` (with a deadline) on `steam/library*`, `artifacts`, `downloads`, `cache`, `shims`, `templates`, `staging`;
    - once per data root, gated by a `meta` key, so start-up pays nothing;
    - a test that `prefixes` stays included.
11. `store_nospace_on_small_volume`: a 2 GB APFS image (`hdiutil create -fs APFS`, `attach -nobrowse -mountpoint` under the run dir, short path per CCR-3.6-5), with `with_reserve` for the mid-step case. **[wine-q]** It holds `wine.lock` for the whole time the image is attached (mountmgr risk), and a drop guard detaches the image.
12. `store_external_library_folder` on the same image: a DRM-free fake-acf title whose `d:` maps there, played windowed in its own prefix. **[wine-q]**
13. Fill the `storage_rows.rs` accessors.
14. Docs: `interfaces/wtm-store.md` and `wtm-fetch.md`. Requests: WP-4.6 routes Steam installs through `preflight_at` (replacing `client::prefix::space_preflight`); WP-4.7 preflights clones and snapshots.

**Accept:**
```sh
cargo nextest run -p wtm-store -p wtm-fetch -E 'test(preflight_) | test(enospc_) | test(purge_) | test(library_folder_)'
cargo xtask it -- -E 'test(store_nospace_on_small_volume) | test(store_external_library_folder)'
tmutil isexcluded "$WINTOMAC_HOME/artifacts" | grep -q Excluded     # on a scratch root (rule 5)
```
**Attended:** row 66 (exit 9, the second half).

### WP-4.7 Installers, dappermint lane and media routing (Team Runtime) · M · mostly [overnight]

Branch `wp/4.7-installers`. Owns `wtm-runtime/**`, `wtm-prefix/**`, `catalog/runtimes.toml`, `services/prefix.rs` (and `prefix/`), `api/prefix.rs`, `cmd/{prefix,template}.rs`, `wtm-it/tests/{runtime,prefix}_*.rs`, `services/library/installer.rs` (G3).

Unattended tasks:
1. `installer.rs` as the `RunInstaller` job:
   - check that the file is an x86/x64 PE or an `.msi`;
   - pick the slug and `$DATA/library/<slug>/`, and run the space preflight (A10);
   - assign the game id and its `g-<slug>-<rt8>` prefix (role `Game`) **before** the installer runs (today `index::local_id` derives ids from the exe path; use the index's install-root field).
2. Create that prefix from the template with Scoped drives: `d:` is the install folder, and `i:` is the installer's folder for this job only (multi-part `setup-*.bin`), removed through `drives::normalise` at the end.
3. Detect the installer kind (Inno, NSIS, MSI, unknown) from the PE. Run a known kind silently, an unknown one or `--interactive` visibly; long deadline, job cancel.
4. After exit, wait for or stop every process the installer left in the prefix (including a "launch now" game). Pick the exe from the uninstall key (offline read), else from `goggame-*.info` `playTasks` (with its args), else through `wtm_pe::guess_entry`. Write the index record (install root, exe, args), scan, emit `LibraryEvent::Changed`, return `JobResult::GameAdded`.
5. `prefix_installer_flow` IT through the real core with `fakesetup.exe`: assert `d:`, no `i:`, no `z:`, zero leaks, and the installed app launches from the library. **[wine-q]**
6. `prefix::throwaway_clone` / `discard_clone`: an APFS clone under `prefixes/s-probe-<rt8>-<n>`, role `Scratch`, removed after the probe.
7. `prefix::ensure_runtime(id)`: install through the artifacts service (the dev root adopts `$DEV/downloads`), `template_build`, media pre-warm, `NoticeCode::InstallingRuntime` (A8).
8. `runtime_dappermint_canary` **[wine-q]**:
   - adopt the pinned `Libraries.tar.gz` (already in `$DEV/downloads`) and build its template;
   - hello64 and hello32; d3d9tri32 (wined3d-GL); vktri32 (direct MoltenVK); DXMT reported as "no install strategy";
   - mfplay on MP4 and WMV (WMV plays when the runtime ships GStreamer's ASF demuxer, `libgstasf.dylib`; winecx-gptk 4.8.1 ships only `asfmux`, so there WMV must fail with exactly `MF_E_UNSUPPORTED_BYTESTREAM_TYPE`; corrected by Core at the WP-4.7 merge, contract-changes "M4: WP-4.7" request 13);
   - check the drive-letter reservation also stops mountmgr on winecx-gptk 4.8.1.
9. `cutscenes-mf-missing` routing end to end on fakes: a new DRM-free flagged game plans dappermint; a Steamworks title stays on the Steam lane; a prefix bound to Sikarugir gets a clear "migrate first" `Conflict` (the `MigratePrefix` job is WP-6.3's).
10. Profile deltas:
    - a per-revision history of `profile_ops()` plus the Wine steps a revision adds (r3: `regsvr32 mscoree`);
    - `profile_delta(from, to)`, applied in `ensure_for_launch` while no server runs, then `meta.profile_rev` is bumped;
    - `reconcile::profile_value` uses the prefix's own revision;
    - tests for r1 → r3 and r2 → r3, the Steam prefix included (its registry part through `OnlineRegExe` when the client runs).
11. CCR-3.6-5: `BuildTemplate` and `doctor` refuse, by name, a data root too deep for Wine's `kernel32.dll` path limit.
12. Bump `TEMPLATE_REV` to 4 only if another M4 WP changes the profile; document each revision in `wtm_runtime::template`.
13. The per-exe AppDefaults floor mechanism (U8, research 09 topic 2 "Layer 1"): for the exes WP-4.6 enumerates (its task 13), reconcile writes `HKCU\Software\Wine\AppDefaults\<exe>\{DllOverrides, Mac Driver, Direct3D}`, offline while no wineserver runs, else through `OnlineRegExe`; Steam's own executables are pinned to builtin; basename collisions are detected and the keys removed on uninstall; a contract test asserts that the client env's `WINEDLLOVERRIDES` names no renderer DLL. The hand-over between the two WPs (the exes per Steam-prefix title) is a Core contract change, appended to `contract-changes.md` before either WP starts it.

**Accept:** `cargo xtask it -- -E 'test(prefix_installer_flow) | test(runtime_dappermint_canary)'` (dappermint runs here; macOS 26.6).
**Attended:** row 67 (exit 7, the GOG installer).

### WP-4.3 Compat breadth (Team Compat) · M (port-heavy) · mostly [overnight] (its downloads approved by U1)

Branch `wp/4.3-compat`. Owns `wtm-compat/**`, `recipes/**`, `xtask/src/{recipes,protondb}.rs`, `catalog/{components.toml (compat entries), winetricks.toml, redists.toml}`, `services/compat.rs` (and `compat/`), `api/compat.rs`, `cmd/recipe.rs`, `0070_protondb.sql`, `wtm-store/src/compat_rows.rs`, `crates/wtm-dyld-exec`, `docs/design/licences.md`.

Unattended tasks:
1. **Port** `wp/4.3-compat-breadth` (d3c2167, c7f3cf8) onto `int/m4`:
   - re-home its `components.toml` pins under `build_input = true` (A13) and its verb list into `catalog/winetricks.toml`;
   - drop its edits to Core's catalog tests (G4 made them unnecessary);
   - re-run its tests against the drive-letter and Scoped-prefix base.
2. `cargo xtask protondb` and `--check`: verify the pinned dump's sha256, stream `reports_piiremoved.json`, write the attributed ODbL side-car `protondb-<yyyymm>.json`, check schema, attribution, month and size cap; rebuild-and-compare when the dump is present.
3. Pure side-car reader in `wtm-compat` (feeds no resolve layer).
4. `services::compat::protondb_hint`: the side-car from `$DATA/compat` or the bundled copy, plus the live client behind a core-private `ProtonDbSource` seam (ETag, 7-day TTL, ≤ 1 req/s, honours `Settings.protondb_online`). Tested only against a local fake HTTP server: 304, TTL, rate limit, a missing `tier` as an API change, `pending`.
5. `cargo xtask recipes import-protonfixes <dir> [--dry-run]`:
   - it parses only and never executes;
   - imported recipes get `rating = untested` and `sources.protonfixes` with the BSD-2 notice, and never overwrite a hand-written recipe;
   - non-straight-line code becomes TODO comments;
   - mapping: protontricks → allowlisted verbs; `set_environment` → `[env]`; `winedll_override` → `[dll_overrides]`; `append_argument` → `launch.args`; `regedit_add` → `[[registry]]`; file edits, `set_dxvk_option` and `disable_*sync` → TODO.
   - U4 (2026-11-09): imported recipes ship as **drafts that change nothing** until the game is tested. A draft feeds no resolve layer and no launch; how a tested game's recipe stops being a draft is WP-4.3's to define in its contract-changes entry.
6. Winetricks:
   - the pin and allowlist, with payloads pinned per verb in `catalog/winetricks.toml`; fill `vocab::WINETRICKS_VERBS`;
   - pre-fetch payloads into `W_CACHE` through `wtm-fetch`, so winetricks downloads nothing;
   - the stage: snapshot with no server serving the prefix, run through `WineExec` (`WineTool::Winetricks`, C8) with a deadline, re-check, record `AppliedState.winetricks`; tested on wtm-testkit's fake prefix log.
7. **[wine-q] [approval]** One allowlisted verb (for example `vcrun2022`) on real Wine in a scratch prefix, windowed, short, then `wineserver -k` and `doctor --leaks`. It needs the verb's payloads approved and present (U1 does not cover the verb payloads); otherwise record NOT_RUN.
8. Map the redistributables depots do not ship (OpenAL, XNA 3.x, newer PhysX, older DirectX folders; WP-3.4 item 6) to verbs in `redists.toml`.
9. Staleness: evaluate `tested_row()` against the plan's runtime, renderer and macOS major, through the `compat::rating_for` seam (C1) and `compat_matches` keyed by `compiled_digest()` (a row from another digest is stale).
10. Anti-cheat: the `compat/anticheat-<yyyymm>.json` side-car (the licence verdict is `redistributable`), `anticheat_hint` (D4), and `GameSummary.anticheat` (D2).
11. "Share this result": `game_share_result` and `recipe share`; a test that the snippet lints clean.
12. Task 8 through the C1 seams, never `library.rs`:
    - the second resolve pass with `Facts::{lane, renderer, api, macos}`, plus a test recipe with `[[variant]] when.renderer`;
    - `Resolution.rating` → `GameSummary.rating`;
    - `explain_values` (keys already renamed in Wave 0);
    - `overrides_set` with `$DATA/games/<id>/overrides.toml`; tests that the user layer wins and reserved keys are refused.
13. Task 7, unattended part:
    - `[[tested]]` rows for vkQuake (winevulkan, gold) and Godot (winevulkan gold, vkd3d-wine borked) from contract-changes "WP-3.6" item 4;
    - 630 and the Steam client from rows 20 and 37 (630's rating waits for the user, row 60);
    - replace 588430's stale Cloud note.
14. Keep `cargo nextest run -p wtm-compat`, `wintomac recipe lint recipes/` and `cargo xtask check` green after every step.

**Accept:**
```sh
cargo nextest run -p wtm-compat
cargo xtask protondb --check && cargo xtask recipes import-protonfixes --dry-run "$DEV/downloads/umu-protonfixes"   # inputs present and approved
grep -Eq '^areweanticheatyet: (redistributable|lookup-only|not-allowed)' docs/design/licences.md
```
**Attended:** row 60.

### WP-4.1 Self-healing, learned results and backend breadth (Team Graphics) · L (port-heavy) · mostly [overnight]

Branch `wp/4.1-self-healing`. Owns `wtm-pe/**`, `wtm-render/**`, `wtm-plan/**`, `catalog/{renderers,selection}.toml`, `services/{library,learned,d3dmetal}.rs` (and `library/` minus `installer.rs`), `api/{library,learned,d3dmetal}.rs`, `cmd/{game,plan,d3dmetal}.rs`, `wtm-it/tests/select_*.rs`, `0060_learned.sql`, `wtm-store/src/learned.rs`, `tests/wine/expectations.toml`, and the `e2e_godot.rs` flip (G3).

Unattended tasks:
1. **Port** `wp/4.1-self-healing-backends` (9327f4c, 31727bf, bd5056e, f5faa21):
   - the learned model and service;
   - `library::launch_attempt` / `probe_plan`;
   - `learned::after_attempt` / `record_probe` / `probe_game`, filling the Wave 0 stubs (C2, C4);
   - the D3DMetal rows and env (`WINEDLLPATH_D3DMETAL`, `CX_APPLEGPTK_LIBD3DSHARED_PATH`, the DYLD fallback prepend, `WINEESYNC=1`);
   - cnc-ddraw;
   - the native-feel env, registry deltas and snapshots (`tests/native_feel.rs`);
   - the frame-cap mapping;
   - the experimental tier.
   Rebase onto the stub-scan, drive-letter and Scoped-prefix code. `select_*` cases use `testapps/bin/{ddrawtri32,drmexit}.exe` from WP-4.4a instead of building in-case.
2. Fill `wtm-store/src/learned.rs` (B2) and drop the `library/.index/<id>.route` files for `learned_routes` (move the `index::{get,put,remove}_route` callers).
3. `learned::record` applies §10.5 success: a first window plus 120 s alive (`OutcomeRecord.first_window_ms`, A1), or a user stop or the game's own exit 0 after 30 s.
4. `PlanInputs.learned_ran` (A6) drives probation. `LearnKey.renderer_digest` (A5) carries the D3DMetal import digest.
5. Fill `learned` in `library::base_inputs` (today `None` at library.rs:488). Pass the learned overlay (AVX after a successful retry, the Steam route) into `compat::launch_config`'s new parameter (C1), replacing the post-resolve patch at library.rs:357.
6. Needs attention:
   - `Entry::state` returns `NeedsAttention` when the build is exhausted;
   - `GameDetail.attention` / `learned` (D3);
   - `game_reset_learned` and the `game reset-learned` handler (E1).
7. The §10.6 probe: before a first launch on a renderer not yet validated for the step's artifact set and the macOS build (`ProbeKey`), run the matching test app windowed in `prefix::throwaway_clone` (WP-4.7); a FAIL becomes a `validation_failed` rejection.
8. D3DMetal knobs (A4): `D3DM_SUPPORT_DXR`, `D3DM_MTL4`, `D3DM_ENABLE_METALFX`, `D3DM_MAX_FPS`; DLSS → MetalFX links as PrefixLink ops only if CCR-0R.3-2's read-only rule allows the renamed nvngx files (else a recorded gap, R8). Snapshot tests.
9. Frame cap:
   - `graphics.max_fps` per renderer: DXMT `DXMT_CONFIG=d3d11.preferredMaxFrameRate=`, DXVK-macOS `DXVK_FRAME_RATE`, DXVK 3.x `DXVK_CONFIG=…maxFrameRate=`, `D3DM_MAX_FPS`, all [I];
   - refuse a cap that does not divide a display's refresh rate, using real displays from `wtm_sys::display` (replacing `host_facts`' empty list);
   - report it in `FrameCap` and `graphics.frame_cap`.
10. The mouse seam: `NativeFeel.cursor_clipping` (A3) → the Mac Driver `UseConfinementCursorClipping` op, unset by default.
11. The experimental toggle (`Store::experimental()`) → `graphics.experimental_ok`; VKD3D-Proton and DXVK 3.1.1 nameable only while it is on, never auto, never exported.
12. Task 10, the scan:
    - port the interim rules into `wtm-pe` (the `bin/` folder, the single-API decision, the Unity default first, the ANGLE/CEF/API-DLL pass-over list) and bump `SCAN_VERSION`;
    - replace `interim::scan_exe` with `wtm_pe::scan` for local and installed-Steam games, cached in `scans` rows so `games_list` never rehashes (Godot's exe is 181 MB);
    - fingerprints with `exe_sha256` orphan old keys; record that in `wtm-pe.md` and `wtm-plan.md`;
    - **regression fixtures** for Fallout Shelter (UnityPlayer.dll names D3D12; ANGLE names d3d9), Alien Swarm (`bin/`) and Godot, built from the M3 sitting's read-only measurements.
13. Godot's API: take it from `--rendering-driver d3d12|vulkan|opengl3` in the launch args (or a recipe field agreed with WP-4.3), so its `d3d11.dll` string never puts DXMT first. Flip `PLANNER_SEES_GODOT_APIS = true` (G3).
14. Task 11:
    - `interim::installed` → `Store::installed()` receipts (keeping the projection for installable artifacts);
    - `interim::host_facts` → `wtm_sys::procinfo::{os_version, rosetta_installed}` and `wtm_sys::display::displays()`;
    - `library::reindex` for `doctor --reindex`.
15. Task 9, the Derived DXVK flip, in one change:
    - a `chain.rs` rule resolving an env-prepend `dir` under `derived_artifact_id(spec.artifact, transform)` (else `NotInstalled`);
    - the `wtm_render` PrepareHook behind `derive::prepare_hook()` (C5);
    - the `renderers.toml` merge of `dxvk-macos-1.10.3-native` with a rev bump (Core);
    - the `wtm-catalog`/`wtm-model`/`wtm-testkit` fixture catalogs, `tests/wine/expectations.toml`, Appendix A and ARCHITECTURE §8.3 requests.
    It changes `artifact_set_hash` (R3).
16. Launchers: `GameSummary.launcher` from the scan (D2), and a NeedsLauncher `select_` case on the real core once WP-4.6's markers exist (until then a fixture marker in the case).
17. Library loose ends:
    - de-duplicate slugs in `game_add_local`, so two games with one title stop sharing a prefix;
    - the projected shim in `make_plan_with` uses `sessions::shim_slug`;
    - `library_drives` from `libraries.toml` (C6);
    - `GameState::Unavailable` when a game's library folder is not connected.
18. Telemetry rule (A7): honour `LaunchOptions.frame_stats` once WP-4.2's measurement decides log-only vs overlay; `WineDebug::Diagnostics` includes winecoreaudio's channel. **Decided (U6, 2026-11-09, section 11a):** the log needs the overlay (Q8a), so a plain launch's `frame_stats` plans nothing; the HUD and its log only for bench and `--diagnostics` launches (rule R2, applied by Core).
19. `select_` IT cases **[wine-q]**:
    - `select_fallback_broken_dxmt`: DXMT's root points at a broken tree, so d3d11tri fails on wined3d at FL 9_3 and the next attempt reports DXVK's FL 11_0;
    - `select_learned_winner_first`;
    - `select_drm_signature_no_advance` (`drmexit.exe`);
    - `select_cncddraw` (`ddrawtri32.exe`);
    - `select_probe_skips_broken_dxmt`;
    - the NeedsLauncher case.
    Then the Godot e2e pair **[wine-q]**.
20. WineMetalGL 3.7.0 → 3.9.0 (U8, research 09 item 1): the new pin in `catalog/renderers.toml`, sha256 from the upstream research 09 names, then the canaries **[wine-q]**. U8 covers the download (section 11a). Core applied the bump on `int/m4` after the WP-4.1 merge (contract-changes "M4: WP-4.1" §11).

**Accept:**
```sh
cargo nextest run -p wtm-plan
cargo xtask it -- -E 'test(select_fallback_broken_dxmt) | test(select_learned_winner_first) | test(select_cncddraw) | test(select_drm_signature_no_advance)'
cargo xtask it -- -E 'test(e2e_godot_d3d12_benchmarks) | test(e2e_godot_vulkan_benchmarks)'
```
Note: exit 1 ("falls back automatically") is shown only after WP-4.2's loop merges; the `select_` cases prove the parts.
**Attended:** rows 47–50; the D3DMetal knobs of row 57.

---

## 5. Wave 2 — start as Wave 1 slots free (disjoint files; may start early if capacity allows)

### WP-4.2 Native-feel settings, telemetry and experiments (Team Supervisor) · L · half [overnight]

Branch `wp/4.2-native-feel`. Owns `wtm-supervisor/**`, `catalog/signatures.toml`, `wtm-sys/src/{display,notify,activation}.rs`, `services/sessions.rs` (and `sessions/`), `api/sessions.rs`, `cmd/{run,sessions}.rs`, `wtm-it/tests/{launch,native_feel}_*.rs`, `docs/design/experiments/m4-native-feel.md`. The loop needs WP-4.1 merged; everything else can start at once.

Unattended tasks:
1. **The self-healing loop** in `sessions::compose`/`game_play` (`PlanTarget::Game` only), as in parked WP-4.1 contract item 1:
   - `launch_attempt` → optional probe in `throwaway_clone` → start and wait → `after_attempt`;
   - `Next`/`RetryWithAvx` relaunch with one `FallbackAdvanced` per advance;
   - `RerouteToSteam` through `steam::reroute_after_drm`;
   - `Exhausted` raises `NoticeCode::NeedsAttention`;
   - `--exe` runs keep one attempt. Exit criterion 1.
2. T1 composer test over fake Wine: an injected crash on `chain[0]` moves to `chain[1]` with exactly one `FallbackAdvanced`; the winner is learned and planned first next time; a DRM signature never advances. (After WP-4.1 merges.)
3. Game Mode edges: `Os::game_mode_changed()` over `NotifyKey::changed()` at the 100 ms tail cadence emits `SessionEvent::GameMode` on every edge (A2), while `outcome.json` keeps the best state.
4. A bounded gamepolicyd `log show` read at session end, off the T7/T8 paths ("Attended run 2 fixes" item 3).
5. A fake-`Os` regression test: a 240-frame session identified at +1.7 s must not end `not_eligible`.
6. T4 and T5:
   - T4: the HUD frame index at Game Mode on and at on + 1 s, a second histogram from there, written as `steady` (A1);
   - T5 and activation timing: first window, fullscreen (bounds equal a display's bounds), frontmost, Game Mode on, and the engage hitch;
   - `run` keys (E8).
7. `hud.csv` cap per session, with a marker like the log cap's.
8. **[wine-q]** One short windowed run: does `MTL_HUD_LOG_ENABLED=1` without `MTL_HUD_ENABLED=1` still write `metal-HUD:` lines? The answer decides A7's rule and accept line 2 (U6). **Answered:** `no` (Q8a); U6 decided 2026-11-09: no overlay outside bench and `--diagnostics` runs, and accept line 2 measures a `--diagnostics` run (section 11a).
9. Winecoreaudio stream latency in diagnostics sessions → `audio_latency_ms`.
10. CCR-3.6-4: `Os::all_windows()`; an off-screen window of a session pid at the requested size (not Wine's 500×500 placeholders) counts as the first window; the activator runs; T1 tests.
11. `sessions::ladder` waits `stop_graceful` once (5 s, §7.5), not 5 + 5.
12. Display probes in `wtm-sys/src/display.rs`, each with a no-display unit test: current and available modes, the VRR refresh range, EDR headroom, notch safe-area insets, `CGDisplayIsCaptured`.
13. T1 tests that WP-4.1's native-feel ops reach a game prefix through reconcile and the Steam prefix through the online writer, and are undone for the next launch.
14. Write `inputs.json` (A12) beside `plan.json`; `SessionView.native_feel` (D9); `session_frames` (D9) from `hud.csv`.
15. `native_feel_t4_steady_pacing_sik`, `native_feel_t5_game_mode_sik`, `native_feel_t7_quit_sik` under `frontmost-host`. Unattended they assert identity and FullScreenGrant only.
16. `native_feel_experiments_sik.rs` (fullscreen feature, `#[ignore]`), one `key: value` line per experiment. Each experiment has a restore guard: display mode, capture.
17. `m4-native-feel.md` skeleton with `TBD` lines (including `display_mode_change:`).
18. **[wine-q]** The windowed half of the shader-cache experiment: two runs of one shim, the Metal cache dir for its bundle id under `getconf DARWIN_USER_CACHE_DIR`; does the cache persist, and does it survive a cdhash-stable shim rebuild?
19. `signatures.toml`:
    - `SteamAPI_Init() failed` without `[S_API FAIL]` on the same line (WP-3.2 item 12);
    - a renderer-class `failed to initialize, aborting` limited to the renderers' own DLLs (parked WP-4.1 item 9).
20. The Wine mac-driver quit-path write-up from 4.2-R.
21. Docs: `interfaces/wtm-supervisor.md`, `wtm-sys.md` rows.
22. Overlay diagnostics (U8, research 09 item 4): `overlay=absent|loaded|ui` in `outcome.json` at first window and at exit (A1 reserves `overlay`), from whether the overlay DLL is mapped in the leader and whether `gameoverlayui` runs, plus the renderer-log capture.

**Accept:**
```sh
cargo xtask it --fullscreen -- -E 'test(native_feel_)'          # A-lite: row 51
wintomac run --exe testapps/bin/d3d11tri.exe -- --frames 300 && test -s "$(ls -t "$WINTOMAC_HOME"/logs/sessions/*/*/hud.csv | head -1)"   # [wine-q], scratch root
grep -Eq '^display_mode_change: ' docs/design/experiments/m4-native-feel.md   # tightened in H1 to refuse TBD; real value from row 52/53
```
**Attended:** rows 51–55.

### WP-4.6 Library breadth and Linux-only (Team Steam) · M · mostly [overnight]

Branch `wp/4.6-library-breadth`. Owns `wtm-steam/**`, `wtm-linux/**`, `catalog/{steam,launchers}.toml`, `services/{steam,linux}.rs` (and `steam/`), `api/{steam,linux}.rs`, `cmd/steam.rs`, `wtm-it/tests/steam_*.rs`, `docs/design/experiments/m4-launchers.md`.

Unattended tasks:
1. `wtm_linux::SteamacHandOff: LinuxRunner`:
   - `availability()` from `wtm_sys::lsregister::registered_paths(<bundle id>)`;
   - `launch()` as `/usr/bin/open -b <id>` through `wtm_sys::spawn::run_tool` with a deadline;
   - unit tests on an injected probe;
   - bundle id and URL scheme from 4.6-R, in `steam.toml [handoff]` (G2).
2. `linux_status`, `game_open_external`, `GameSummary.handler`, `steam open` (D2, D7, E6). "Play in Steam" is `open steam://run/<id>`, or `steam://install/<id>` when native Steam has not installed it; "Install Steam for Mac" when native Steam is missing.
3. `classify_app`:
   - use depot `oslist`;
   - fall back to Windows when the Mac build cannot run (32-bit-only `osarch`);
   - honour `UserOverridesDto.source` once WP-4.3's store exists;
   - `steam install` of a Mac-native title refuses unless the per-game source is Windows.
4. Updates: compare old and new `InstallRecord.scan`, and start `MigrateSaves` when `needs_steam_client` flips (§12.2 step 11).
5. Multi-library:
   - `manage::{update_available, flags, launch_entry}`, the installed scan, uninstall and verify across folders (about 16 `default_steamapps` call sites → `steamapps_of`, A9);
   - `steam status` prints the real `library_folders=`;
   - one `libraryfolders.vdf` entry per folder (`client::library::register` for every `<L>:\SteamLibrary`);
   - `InstallOptions.library` and `--library` (D6, E4), installs preflighted through `JobCx.space`.
6. `steam_adopt` as the `SteamAdopt` job:
   - register the folder through `libraries::register_in_place`;
   - match `appmanifest_*.acf` or `common/<installdir>`;
   - write any missing acf, then `SteamVerify` per title.
7. A fake `DepotDownloader` in wtm-testkit and a core test:
   - install, acf, owner record, update;
   - a `--downloader steamroom` Conflict;
   - verify, uninstall, and the signout that deletes `dd-home`.
   DepotDownloader's QR reaches the app as `SteamEvent::DepotDownloaderQr` (D6).
8. Decide with Core whether `DownloaderKind::Client` is built now or deferred.
9. `cloud::launch_mode`: Auto-Cloud titles keep the direct spawn (row 40 D1); `-applaunch` stays recipe-only; update `APPLAUNCH_NOTE`; test it; ARCHITECTURE §12.3 fold (H4).
10. Launchers:
    - markers from 4.6-R and from anonymous PICS (`config/launch` exes and arguments) in `launchers.toml`, each marked [I] or [M];
    - launch-entry markers in `PicsSummary` (an old cache file reads as a miss);
    - batched, cached PICS for owned titles at refresh;
    - `needs-launcher:<id>` in `manage::flags`;
    - `app[i].class=` / `app[i].launcher=` (E5);
    - a session's `LauncherHandoff` outcome recorded as that flag.
11. Rewrite the two accept lines to assert values on a fixture root (H1).
12. `cargo nextest run -p wtm-steam -p wtm-linux` green.
13. The Steam title enumeration for the AppDefaults floor (U8): every `.exe` under each Steam-prefix title's install folder, in every library folder, handed to WP-4.7's mechanism (its task 13) through the Core seam.

**Accept** (after H1):
```sh
cargo nextest run -p wtm-steam -p wtm-linux
test "$(wintomac steam library --count --filter linux-only | sed -n 's/^count=//p')" -eq <N fixture>       # fixture root
test "$(wintomac steam library --count --filter needs-launcher | sed -n 's/^count=//p')" -eq <N fixture>
```
The signed-in-root check of exit 6 waited for M3 in `main` (R5); M3 is in `main` since 2026-11-09 (U3), so Core runs that check on `$DEV/home`, and the WP agent stays on its fixture root (rule 5).
**Attended:** rows 64, 65, 66 (with WP-4.10), 63 (with WP-4.5). Rows 25/29 (`-applaunch`) stay open from M3.

### WP-4.4 Diagnostics, bench and the no-account suite (Team Quality) · L · half [overnight]

Branch `wp/4.4-diag-bench`. Owns `wtm-diag/**`, `catalog/{testgames,macos}.toml`, `testapps/**` (after 4.4a), `bench/**`, `xtask/src/bench.rs`, `wtm-it/tests/{canary,e2e}_*.rs` (except the Godot flip), `services/diag.rs`, `api/diag.rs`, `cmd/{doctor,canary,diag,bench,replay}.rs`, `tests/wine/risk.toml`.

Unattended tasks:
1. Xonotic 0.8.6, UZDoom 5.0.3, Freedoom 0.13.0 and Cave Story 1.0.0.6 (4.4-R's DirectDraw title, for cnc-ddraw) `[[artifact]]` pins with `[[game]]` entries (UZDoom on Vulkan and OpenGL, Xonotic on OpenGL); Core bumps `rev.toml`. Downloads approved by U1 (2026-11-09).
2. Benchmark specs (A13):
   - vkQuake `+timedemo demo1`;
   - UZDoom `-iwad freedoom1.wad -timedemo demo1`;
   - Xonotic `-benchmark demos/the-big-keybench.dem -benchmarkruns 4 -benchmarkruns_skipfirst`;
   - a Godot scene and frame count that reach T4's 600 steady frames.
3. Results readers for DarkPlaces' `data/benchmark.log` and the Quake/ZDoom timedemo lines, with fixtures.
4. **[wine-q]** Windowed `e2e_xonotic_*` / `e2e_uzdoom_*` first-window cases (downloads approved by U1).
5. `bench_run` as a `Bench` job:
   - 1 warm-up plus N runs per case, cold and warm caches apart, through `sessions::run_for_bench` (C2);
   - fps median, 1 % low from p99, and stutter per minute (frames over 2× the median) from `hud.csv`;
   - refuse a locked screen (`NeedsUserAction`, exit 4) and record `focus=`;
   - per-run records in `$DATA/diag/bench/<ts>/<case>.json`.
6. `bench_compare` and `cargo xtask bench compare <baseline>`:
   - the T6 gate (the median of 3 warm runs fails at FPS −7 % or stutter +25 %);
   - the `bench/baselines/m4.json` schema with a fixture baseline and edge tests (exactly −7 %, missing cases, new cases).
7. `wtm_diag::redact`: home dir, username, Wine's `drive_c/users/<name>`, full name, hostname, SteamID64, persona, JWT and refresh-token patterns, display serials.
8. `wtm_diag::bundle`:
   - an **allowlist** of files: doctor's report, the last canary run, the last N sessions' `plan.json`, `inputs.json`, `env.redacted`, capped `wine.log`, `hud.csv`, `outcome.json`, the Game Mode timeline, the fallback history, `crash/*.log`, an `app.log` tail;
   - refuses Steam config, `account.config`, `loginusers.vdf`, Keychain data and tokens by construction;
   - an `ISSUE.md` with pre-filled title and text, sent nowhere;
   - the `BuildDiagBundle` job with a space preflight, writing `$DATA/diag/bundles/<ts>.zip` (D10, E12).
9. Redaction tests that seed home, username, SteamID, persona and tokens into fixture logs and assert none survives in the zip.
10. `replay`: load `plan.json` and `inputs.json`, re-plan, compare `inputs_hash` and fields, list `diff[i]`, exit 1 on any difference; rebase data-root paths. It lives in core, because `wtm-diag` may not depend on `wtm-plan`.
11. `canary --game` through `learned::probe_game` (C4, E2); `canary_reports` (D10).
12. Doctor's `shim_registrations` check through `wtm_shim::stale_registrations` (E12).
13. `bench/README.md`: bench is a manual command; no launchd schedule unless the user asks.
14. Queue the WP-4.1-dependent Godot rerun after WP-4.1 merges **[wine-q]**.

**Accept:**
```sh
wintomac bench run --suite no-account && cargo xtask bench compare bench/baselines/m4.json     # A-lite: row 56
cargo nextest run -p wtm-diag            # [overnight]
wintomac diag bundle && wintomac replay "$(ls -t "$WINTOMAC_HOME"/logs/sessions/*/*/plan.json | head -1)"   # [overnight] after one windowed run [wine-q], scratch root
```
**Attended:** rows 56–59 (bench and the exit-8 matrix).

### WP-4.8 UI breadth (Team UI) · L · mostly [overnight] on FakeCore

Branch `wp/4.8-ui-breadth`. Owns `app/**` except `bindings.ts`. It works against Wave 0's FakeCore scenarios (C11) from day one, and rebases on each merge.

Unattended tasks:
1. Settings tabs in `GameView.svelte`:
   - Display, Input, Graphics, Launch options, and Compatibility under Advanced;
   - each writes the full `UserOverridesDto` (D1) and shows each value's `game_explain` layer;
   - Graphics: chain drag (native HTML5 DnD) plus keyboard Move Up/Down, and Reset learned;
   - Launch options: `launch_variants` and user arguments.
2. `/controllers` plus a Sidebar entry:
   - `controllersList` pads (macOS vs Wine, duplicates, battery) beside the live `controllersTest` channel per pad;
   - the rumble hint, Stop through `sessionStop`, a re-list after `exited`;
   - the raw HID toggle (D5).
3. `/diagnostics`:
   - the canary matrix (`canary_reports`), past sessions, a live log (`sessionLogTail`), exit classification, provenance;
   - the frame-time chart as SVG attributes only (CSP `style-src 'self'`), from `Session.frame` and `session_frames`.
4. `/engines` D3DMetal wizard: `open_known_page(GptkDownload)`, detect in Downloads, import, which import is in use. Never a download.
5. `/settings` library folders: list, Add Folder… (`libraryFolderAdd`), Add Existing Library (`steamAdopt`), Remove…, drive not connected; plus the ProtonDB online setting (D11).
6. `/storage`: per-volume space (D8), folders and their state, per-game links, purge results, the low-space and `coreReadOnly` banners.
7. Needs Attention on the game page (copy, Reset learned, Try Again).
8. A toast component for `fallbackAdvanced`.
9. The Game Mode chip on every edge (A2).
10. Anti-cheat, launcher and stale badges on tiles; "Open in steamac" and "Play in Steam" (`gameOpenExternal`).
11. Carried bugs:
    - the welcome card stuck at 100 % (row 38, `onboarding.svelte.ts`);
    - the sign-in card stuck on Waiting (`reduce.ts` drops `signedIn` when `st.steam` is null);
    - the blank Library until a manual refresh (with WP-4.6: start a refresh after `finish_signin`);
    - the notification body not shown (row 22);
    - "Step 3 of 4" on a finished job;
    - the stale dev `wine.lock` on quit (row 33).
12. `en.json` and `strings/index.ts` for every new screen, ErrorKind and NoticeCode (`strings.test.ts`).
13. The `ui-m4` suite in `selftest/m4.ts`; `"ui-m4"` in `watchdog_for` (120 s).
14. Vitest for every new page, the toast reducer and the chain reorder; `npm run check` clean; zero new npm dependencies.
15. Build `--bundles app`, run `ui-m4` on FakeCore, record the M4 bundle size in `app.md` (budget 40 MB; readers disagree on today's size, 27.1 MB vs 95.5 %: measure).

**Accept:**
```sh
npm --prefix app test && npm --prefix app run check
WINTOMAC_FAKE_CORE=1 WINTOMAC_SELFTEST=ui-m4 perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 120 \
  target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
```
**Attended:** rows 48 and 68.

---

## 6. Wave 3: controllers, UI finish, integration

### WP-4.5 Controllers and input (Team Platform) · S · mostly [overnight]

Branch `wp/4.5-controllers`, cut or rebased after WP-4.2 merges (it calls `sessions::compose`/`concurrency`). Owns `wtm-sys/src/gamecontroller.rs`, `wtm-shim/**`, `wtm-it/tests/shim_*.rs`, `services/controllers.rs` (and `controllers/`), `api/controllers.rs`, `cmd/controllers.rs`.

Unattended tasks:
1. **Port** 863eab8. Check `ControllerSteps` against today's `ProductSteps` (Steam gate, `ensure_client_alias`, `wtm_prefix::drives` letters) and against `fix/m3-cli-stdout`'s `is_program_line`.
2. Drop its ATTENDED_QUEUE rows 24–26 (rows 61–63 replace them) and move its contract-changes entry to the end.
3. Route `controllers_test` through `sessions::concurrency`, so a running game gives the "Stop X and start Y?" prompt.
4. `SteamInputOff: ConfigEdit` returned by `controllers::steam_config_edits()` (C3); a test through `wtm_steam::client::config::apply` on a fixture `config.vdf` whose fake login-cache values never appear in any output.
5. Fill `Pad.raw_hid` from `knobs::load`, `controllers_set_raw_hid` (D5), and `controllers::winebus_ops` (C1); remove the `dead_code` markers.
6. A test that a library game's plan carries the knob ops and that `ControllerSteps` never doubles them.
7. `cmd/controllers.rs` (E3).
8. **[wine-q]** `shim_controllers_test_no_pad`, then `doctor --leaks`.
9. Take over the shim identity finding: Cmd+Tab shows `fallout-shelter-67e29fb3` instead of the title, and 32-bit titles show "wine". Fix in `wtm-shim` and add tests. The Dock/Cmd-Tab check is row 69.

**Accept:**
```sh
cargo nextest run -p wtm-sys -E 'test(gamecontroller)'
cargo xtask it -- -E 'test(shim_controllers_test_no_pad)'
```
**Attended:** rows 61–63.

### WP-4.9 M4 integration (Core) · M · integration [overnight], exits mostly attended

1. Merge in the order of rule 3; after each merge run that WP's accept lines on `int/m4`, `cargo xtask check`, `cargo nextest run`, bump `catalog/rev.toml` for catalog data, regenerate `bindings.ts` on conflicts, and union-resolve `contract-changes.md` appends.
2. Answer each WP's contract-change entry (any request not covered by Wave 0 becomes a small Core commit on `int/m4`, never a WP edit).
3. Unattended tiers on `int/m4`:
   - `cargo xtask it` (T1–T3, T7, T8; serial, through the Wine queue);
   - `cargo xtask check`, `cargo nextest run`;
   - **[approval]** `cargo xtask it --network` (T0 re-downloads pinned artifacts; or adopt `$DEV/downloads` first);
   - **[approval]** `cargo xtask audit` (network). The six Open advisory ignores stay as DECISIONS says.
4. Unattended exits:
   - 1 (the `select_` cases plus WP-4.2's T1 loop test);
   - 5 (redaction test);
   - 6 on the fixture root;
   - 7 with `fakesetup.exe`;
   - the IT half of 9.
5. Build `--bundles app` and run `ui-m4`; record the size.
6. Write `docs/design/supervised/m4-targets.md` and an M4 sitting runbook ordering rows 47–69.
7. ARCHITECTURE folds that the merges carry.
8. **[attended]** The M4 sitting (section 9), then the user's go to merge `int/m4` into `main`.

**Accept:** the M4 exit criteria, plus `cargo xtask check && cargo nextest run && cargo xtask it && cargo xtask it --fullscreen && cargo xtask audit`.

---

## 7. What an overnight unattended run can finish

| Night | Work | Ends with |
|---|---|---|
| 1 | Wave −1 merges and gates; Wave 0 (`wp/4.0-contracts`) merged into a new `int/m4`; Wave 0R notes; Wave 1 agents started if Wave 0 lands early | `int/m4` = `int/m3` + fixes + contracts, green T0/T1 gates |
| 2 | Wave 1 to green T0/T1: 4.4a, 4.10, 4.7, 4.3 (port), 4.1 (port). Wine queue Q1–Q7. Merges 4.4a → 4.10 → 4.7 → 4.3 → 4.1 | Every Wave 1 accept line except the download-gated WP-4.3 lines and the WP-4.3 verb run |
| 3 | Wave 2 to green: 4.2 (loop, telemetry, probes), 4.6, 4.4 (redaction, bundle, replay, bench math on fixtures), 4.8 on FakeCore. Wine queue Q8–Q10. Merges 4.2 → (4.5) → 4.6 → 4.4 | Exit 1's unattended proof (T1 loop + `select_`), exit 5, exit 6 on fixtures |
| 4 | Wave 3: 4.5 port, 4.8 finish and merge, WP-4.9 tiers Q11, `ui-m4`, the runbook | `int/m4` ready for the attended M4 sitting |

**Not overnight:**
- exits 2, 3, 4 and 8 (A-lite, attended);
- the app halves of exits 1, 6, 7 and 9;
- every pad, display, licence or login step;
- any download the user has not approved;
- `cargo xtask audit` and T0 `--network` without approval;
- merging `int/m3` or `int/m4` into `main`.

## 8. The Wine queue (serial, windowed, `with-lock wine`, `doctor --leaks` after each)

| Q | WP | Case | Gate |
|---|---|---|---|
| Q1 | 4.10 | `store_nospace_on_small_volume` (image attached under `wine.lock`) | none |
| Q2 | 4.10 | `store_external_library_folder` | Q1 |
| Q3 | 4.7 | `prefix_installer_flow` | 4.4a merged |
| Q4 | 4.7 | `runtime_dappermint_canary` | `Libraries.tar.gz` present |
| Q5 | 4.3 | one allowlisted winetricks verb, scratch prefix | **[approval]** payloads |
| Q6 | 4.1 | `select_fallback_broken_dxmt`, `select_learned_winner_first`, `select_drm_signature_no_advance`, `select_cncddraw`, `select_probe_skips_broken_dxmt`, NeedsLauncher, one at a time | 4.4a, 4.7 merged |
| Q7 | 4.1 | `e2e_godot_d3d12_benchmarks`, `e2e_godot_vulkan_benchmarks` (flip on) | Q6 |
| Q8 | 4.2 | HUD log-only measurement (d3d11tri, windowed); shader-cache windowed half; windowed `native_feel_` identity parts; accept line 2 | 4.1 merged |
| Q9 | 4.5 | `shim_controllers_test_no_pad` | 4.2 merged |
| Q10 | 4.4 | a windowed run for `diag bundle` + `replay`; `e2e_xonotic_*`, `e2e_uzdoom_*` | the e2e downloads present (approved by U1) |
| Q11 | 4.9 | the whole `cargo xtask it` tier on `int/m4` | all merged |

## 9. Attended queue rows to add (47–69)

Core writes them in Wave 0 with full commands, in "Run all" order; the commands below are their skeletons. All run from an `int/m4` tree with the preamble gates, one GPU test at a time, `focus=` recorded. Existing open rows stay: 44 (M3 blocker), 25/29 (`-applaunch`, never run), 14 (DepotDownloader QR, only if steamroom fails), 21/43 (deferred).

| # | WP (exit) | Check | Command / procedure | Needs |
|---|---|---|---|---|
| 47 | 4.1 (task 4) | D3DMetal through the planner, not `--renderer`; `D3DM_*` knobs in `env.redacted` | `wintomac game add "$PWD/testapps/bin/d3d12tri.exe"`, check `plan <id>` heads with `d3dmetal`, then `cargo xtask with-lock wine -- wintomac run <id> --timeout 90 -- --frames 300` | Window; the 4.0b3 import (the signed-in root after M3 is in main, or a re-import) |
| 48 | 4.1 + 4.8 (exit 1) | Injected DXMT failure falls back to DXVK with the toast; the learned winner first on the next Play; a DRM title never advances | The app on a scratch root with `select_fallback_broken_dxmt`'s broken DXMT root and `drmexit.exe` as library games | The user watches |
| 49 | 4.1 (task 7) | Frame cap on DXMT, DXVK-macOS and D3DMetal | `max_fps` via `game_overrides_set`, `run` each frontmost; `steady_p50_milli` matches the cap | A-lite |
| 50 | 4.1 (task 7) | Retina/LogPixels sharpness by eye; Command-as-Ctrl by keyboard; the mouse knob (`cursor_clipping` vs a delta scale) | A real title, overrides toggled | Attended; a mouse |
| 51 | 4.2 (exit 3) | T4 (≥ 600 frames from on + 1 s, p50 = 1 refresh, p99 ≤ 2), T5 (on ≤ 1 s, hitch ≤ 350 ms), T7 | `cargo xtask it --fullscreen -- -E 'test(native_feel_)'` | A-lite, `gui.lock` |
| 52 | 4.2 (task 3) | Experiments on the built-in panel: capture vs borderless and tearing with vsync off; engage hitch and pre-activation; 640x480 and 1080p mode requests and restore on Cmd-Tab and quit; DXMT EDR on the XDR panel; what the notch hides | `cargo xtask it --fullscreen -- --run-ignored only -E 'test(native_feel_experiments)'`, then `m4-native-feel.md` | A-lite plus the user's eyes |
| 53 | 4.2 (task 3) | VRR on the 165 Hz panel; fullscreen on a non-main display; mode requests on the external panel | Same file, external cases | The external panel attached |
| 54 | 4.2 | Cmd+Q, Option+F4, Dock Quit on a real game that passes WM_SYSKEYDOWN on; a game launched over another app's fullscreen Space reaches its window (CCR-3.6-4) | By hand, in the app | Attended |
| 55 | 4.2 / 4.9 (exit 4) | Ghostrunner Demo (1249200): DX11 + DXMT vs D3D12 on vkd3d (and D3DMetal) → the D3D12 engine-switch policy for `recipes/engines/*.toml` | The user installs the demo and adds its licence; `run` per backend | Signed-in root |
| 56 | 4.4 (exit 2) | Bench suite and baselines | `wintomac bench run --suite no-account`, store `bench/baselines/m4.json`, `cargo xtask bench compare bench/baselines/m4.json` | A-lite; mains power; a cool Mac |
| 57 | 4.4 (exit 8a) + 4.1 | FFXVI Demo (2738000) on D3DMetal, plus DXR and DLSS → MetalFX; Fallout Shelter (588430) on DXMT, then with DXMT disabled → DXVK-macOS | `steam install` (20 GB, the user agrees), `run` frontmost | A-lite, signed-in |
| 58 | 4.4 (exit 8b) | wined3d-VK: Alien Swarm (630), Spooky's (356670); WineMetalGL: Red Eclipse 2 (967460), Xonotic | `run` frontmost per title | A-lite |
| 59 | 4.4 (exit 8c) | MoltenVK: vkQuake, Desk Job (1902490) `-vulkan`; DXMT D3D11: Desk Job; the vkd3d title; the cnc-ddraw title (or the recorded gaps) | `run` frontmost per title | A-lite; the user adds Desk Job |
| 60 | 4.3 (task 7) | `[[tested]]` rows from rows 57–59; Alien Swarm's provisional rating confirmed | The user gives each verdict; the agent writes the rows | Attended |
| 61 | 4.5 | Pad listing: DualSense, then Xbox; Bluetooth, then USB | `WTM_EXPECT_PADS=1 cargo nextest run -p wtm-sys -E 'test(gamecontroller)' --no-capture` | The user's pads |
| 62 | 4.5 | Controller test with a pad (A, stick left, D-pad left, rumble), then raw HID flipped; native-feel.md Task 3 lines; any TCC prompt answered by the user | `cargo xtask it -- --run-ignored only -E 'test(shim_controllers_test_pad)'` | A pad |
| 63 | 4.5 + 4.6 | Steam Input off in the Wine client's Settings ▸ Controller; pad test with the client running shows no Steam Virtual Gamepad | Client started by `steam client start` | Signed-in |
| 64 | 4.6 (exit 6) | "Open in steamac" on a Linux-only title; "Play in Steam" on a Mac-native title | In the app | steamac and native Steam installed and signed in by the user |
| 65 | 4.6 (task 8) | Launcher spike: EA app or Ubisoft Connect in a scratch prefix; CEF, login, dependencies → `m4-launchers.md` | `with-lock wine`, scratch prefix | **Moved to M6** (2026-11-09, section 11a: the installers stay excluded) |
| 66 | 4.10 + 4.6 (exit 9) | External library folder: add, `steam install 356670 --library <id>`, play from the app; detach → "drive not connected"; reattach → plays | Image or external disk | Signed-in |
| 67 | 4.7 (exit 7) | A GOG offline installer through `game install-from`, then play | The user downloads it with their own GOG account | Attended |
| 68 | 4.8 | M4 screens on the real core: `/storage` with an external folder, `/settings` folders, `/diagnostics`, the D3DMetal wizard against the 3.0 and 4.0b3 imports, chain drag with the trackpad in WKWebView, `/controllers` with a pad, the Game Mode chip on → paused → on across Cmd-Tab | The `.app` on the signed-in root | Attended |
| 69 | 4.9 | The whole fullscreen tier on `int/m4` (T3f); Dock and Cmd-Tab name and icon, 32-bit titles included | `cargo xtask it --fullscreen` | A-lite |

Optional row 70, only with the user's go (research 09 item 5, about 1 h): Spooky's 4-way A/B, the overlay Shift+Tab matrix, the Alien Swarm console test.

## 10. Downloads to pin or approve

| Item | Source | Size | Status | WP |
|---|---|---|---|---|
| winetricks 20260125 | github.com/Winetricks/winetricks | ~1 MB | Approved (U1). Pinned on parked wp/4.3; port it | 4.3 |
| ProtonDB reports dump (2026-11-01) | github.com/bdefore/protondb-data | ~72 MB | Approved (U1). Pinned on parked wp/4.3 | 4.3 |
| umu-protonfixes @28a02c25 archive | github.com/Open-Wine-Components/umu-protonfixes | small | Approved (U1). Pinned on parked wp/4.3 | 4.3 |
| AreWeAntiCheatYet games.json @6c… | github.com/AreWeAntiCheatYet/AreWeAntiCheatYet (MIT) | small | Approved (U1). Pinned on parked wp/4.3 | 4.3 |
| winetricks verb payloads: VC_redist 2022 x64/x86, directx_Jun2010_redist, PhysX, dotnet48, corefonts, d3dcompiler_47/43 | Microsoft, NVIDIA, SourceForge (the URLs winetricks names) | ~10–150 MB each | Not approved (not on U1's list). To pin per verb in `catalog/winetricks.toml` | 4.3 |
| cabextract (source, built for arm64) | cabextract.org.uk | small | Deferred to M5 (U5, 2026-11-09) | 4.3 / Core |
| Xonotic 0.8.6 | https://dl.xonotic.org/xonotic-0.8.6.zip | 1.24 GB | Approved (U1). TOFU unless upstream publishes a digest | 4.4 |
| UZDoom 5.0.3 Windows x86_64 | UZDoom GitHub release | 29 MB | Approved (U1). Upstream digest if given | 4.4 |
| Freedoom 0.13.0 | freedoom GitHub release | 24 MB | Approved (U1). Upstream digest if given | 4.4 |
| the-big-keybench.dem | Xonotic | small | Only if the zip lacks it; not on U1's list, so ask first | 4.4 |
| Cave Story 1.0.0.6 (DirectDraw, freeware) | studiopixel.jp (`research/4.4-titles.md` §1) | small | Approved (U1) | 4.4 |
| The vkd3d (D3D12) title | Candidates in `research/4.4-titles.md` §2 | ? | Not approved (not on U1's list) | 4.4 |
| EA app or Ubisoft Connect installer | Vendor | ~1–200 MB | Not approved (U1 excludes them; row 65 moved to M6 on 2026-11-09) | 4.6 |
| WineMetalGL 3.9.0 | github.com/metalsharp/WineMetalGL release `winemetalgl-3.9.0` (research 09) | 9.3 MB | Approved (U8, section 11a). Fetched and pinned by Core on `int/m4` (sha256 `1c17a7f4…72513`) | 4.1 |

- **Never downloaded by agents:** GPTK/D3DMetal (U1: never); the Ghostrunner, FFXVI and Desk Job Steam titles, or any other Steam title (U1; installed through the user's account in rows 55/57/59); the EA and Ubisoft installers (U1); the GOG installer; steamac; native Steam.
- **Already pinned and present:** dappermint `Libraries.tar.gz` (INVENTORY #3) and every renderer archive WP-4.1 needs.
- Whether the parked WP-4.3 inputs already sit in `$DEV/downloads` was not checked (this plan was read-only). WP-4.3 checks presence and sha256 first and asks only for what is missing.

## 11. Decisions for the user

1. **U1** Approve the downloads in section 10 (all, or by line). **Answered 2026-11-09** (section 11a).
2. **U2** Reclaim about 116 GB of build caches in merged worktrees (Wave −1 step 3). **Done 2026-11-09.**
3. **U3** Row 44 rerun and M3 into `main`. This unlocks M4 builds on `$DEV/home` (R5). **Done 2026-11-09** (section 11a).
4. **U4** The 124 imported protonfixes recipes: ship as `untested` layers (the parked default), as drafts that apply nothing, or as a dry-run report only. **Answered 2026-11-09:** drafts (section 11a).
5. **U5** A pinned, built `cabextract` (widens the winetricks allowlist). **Answered 2026-11-09:** deferred to M5 (section 11a).
6. **U6** If the Metal HUD log needs the visible overlay: frame stats on plain runs (accept line 2) or no overlay outside bench and diagnostics. **Answered 2026-11-09:** left to Core, which chose no overlay outside bench and diagnostics (section 11a).
7. **U7** Xonotic's Windows build in the test suite although a native Mac build exists (the suite measures the Windows path; the product still prefers native). **Answered 2026-11-09:** it stays (section 11a).
8. **U8** Research 09 additions in M4:
   - WineMetalGL 3.7.0 → 3.9.0;
   - the per-exe AppDefaults floor with Steam-exe pinning;
   - Rosetta handling (macOS 27.2 keeps an existing Rosetta; only upgrades to 27.0 and 27.1 removed it; it can be missing on a new Mac; research 09 §5);
   - overlay diagnostics (A1 reserves `overlay`).
   Plus the Open item on writing Steam launch options into `localconfig.vdf`.
   **Answered 2026-11-09** (section 11a).
9. **U9** Time and accounts:
   - A-lite windows; pads; the 165 Hz panel and a second display;
   - free licences for Desk Job and the FFXVI and Ghostrunner demos (FFXVI is 20 GB against the 5 GB reserve);
   - a GOG account; steamac.

   **Answered 2026-11-09** (section 11a).
10. **U10** After rows 55 and 50: the D3D12 engine-switch policy and the mouse knob. **Answered 2026-11-09:** decided in sitting 3 from rows 55 and 50 (section 11a).

## 11a. The user's decisions of 2026-11-09

Given in chat on 2026-11-09. U1–U4 and U8 first; U5, U6, U7, U9 and U10 later that day (about 17:25–17:40, numbered as decisions 3–11 of `docs/design/supervised/m4-sitting.md`), below the Wave 2 decisions. Two more on 2026-11-10, last below: about 02:50, decision 12 (row 66's first step), and about 03:00, decision 13 (cnc-ddraw's borderless default).

- **U1, downloads.** Approved: winetricks 20260125, the ProtonDB reports dump, the umu-protonfixes archive, AreWeAntiCheatYet's `games.json`, Xonotic 0.8.6, UZDoom 5.0.3, Freedoom 0.13.0 and Cave Story 1.0.0.6. Not approved: the EA app and Ubisoft Connect installers, FFXVI and every other Steam title. GPTK is never downloaded. Every other line of section 10 (the winetricks verb payloads, cabextract, `the-big-keybench.dem`, a vkd3d title) still needs the user's yes before it is fetched. WineMetalGL 3.9.0 does not: the user's U8 answer in chat ("the WineMetalGL 3.9 upgrade") approves the upgrade and so its download (correction of 2026-11-09; this line first listed it as still needing a yes). Rule 7 still applies to the approved lines: `$DEV/downloads` only, sha256-pinned in `catalog/`, from the upstream URL in the research.
- **U2, disk.** Done: the build caches in the merged worktrees were reclaimed.
- **U3, M3 into `main`.** Done: M3 was merged into `main` at `1b417df` after `cargo xtask audit`, the full real-Wine tier and rows 25, 27 and 28. This unlocks R5: an M4 build may now run on `$DEV/home` in Core's signed-in-root steps. WP agents still use scratch roots (rule 5).
- **U4, imported protonfixes recipes.** They ship as drafts that change nothing until the game is tested (WP-4.3 task 5).
- **U8, research 09 items join M4:**
  - WineMetalGL 3.7.0 → 3.9.0 in WP-4.1 (task 20), its download included;
  - the per-exe AppDefaults floor: the mechanism in WP-4.7 (task 13), its Steam title enumeration in WP-4.6 (task 13);
  - the Install Rosetta flow (research 09 §5 recommendation 1: doctor's Rosetta check, a typed `RosettaMissing` at spawn that leads to the install flow, the hardened probe). Its owner WP and its contract changes (the doctor key, the error) are assigned by Core in `contract-changes.md` before work starts. The facts it is built on: macOS 27.2 keeps an existing Rosetta, and only upgrades to 27.0 and 27.1 removed it; Rosetta can be missing on a new Mac; Apple calls macOS 27 the final full release and keeps Rosetta after it only for older, unmaintained games (research 09 §5);
  - overlay diagnostics in WP-4.2 (task 22).
- **Steam launch options (the Open item with U8).** Never written into `localconfig.vdf`; the copy button only (rule 9).

**Core decisions for Wave 2** (made by the orchestrator under the user's allowance of 2026-11-09; recorded and applied by Core at the WP-4.2 merge):

1. **Install Rosetta.** wintomac never agrees to Apple's licence for the user: no `softwareupdate --agree-to-license`, ever. The flow triggers macOS's own Rosetta install dialog (opening an x86_64 helper, a shim for example, makes macOS offer the install) and shows the Terminal command `softwareupdate --install-rosetta` as the fallback text. Doctor reports it (WP-4.4), the UI offers it (WP-4.8), and Core owns any launch helper. At the WP-4.8 merge, Core made the fallback (macOS's own Terminal command, with Copy Command and Check Again) the "Install Rosetta" action, until the helper lands (contract-changes "M4: WP-4.8" §10, R1).
2. **The per-exe AppDefaults floor covers every installed Steam title** (Valve's Play can start any of them), not only the titles planned into the Steam prefix. WP-4.6's calls are wired through C15: Core wired them at the WP-4.6 merge (`steam::manage::{floor_all, floor_one}`; contract-changes "M4: WP-4.6" §7).
3. **`RerouteToSteam` records the learned route and does not relaunch.** The UI says that the next Play goes through Steam. WP-4.2's loop already does this (its contract-changes section, deviation 3: a relaunch there can need the Steam client's start and the user's sign-in, which a loop must not start by itself); WP-4.8 shows the line. Not yet at the WP-4.8 merge: the page says only "Last time it needed Steam", and no DTO tells the UI that a route was recorded, so the line goes to WP-4.9 (contract-changes "M4: WP-4.8" §10, finding). WP-4.9's integration pass (2026-11-09) kept it deferred: it needs a field that says a route was recorded (`GameDetail`, field rule 2, with `bindings.ts` and a `game show` key) plus the copy, which is Core's first follow-up after M4's exits; the M4 sitting checks the "Last time it needed Steam" line until then (contract-changes "M4: WP-4.9", `docs/design/supervised/m4-sitting.md`). **Done 2026-11-10 (Core):** `GameDetail.steam_route` (field rule 2), `steam_route=true` from `game explain` (there is no `game show`), and the page's "The next Play goes through Steam." (contract-changes "M4: Core follow-up, the next Play goes through Steam"). Only a Steam title gets a route, so row 48's local `drmexit` still shows only "Last time it needed Steam".

**The user's later answers of 2026-11-09** (in chat, about 17:25–17:40; `docs/design/supervised/m4-sitting.md` decisions 3–11, where they are applied to the sittings):

- **U6, the Metal HUD log (decision 3).** The user left it to Core ("whatever works best for testing"). Core's decision: the visible Metal HUD overlay is used only for bench runs and `--diagnostics` runs, never on plain play (Q8a showed the log needs the overlay). WP-4.2's rule R2, the planner rule of A7, is implemented that way (a plain launch's `frame_stats` plans no `MTL_HUD_*`; contract-changes "M4: Core, the user's decisions of 2026-11-09"), and MILESTONES WP-4.2 Accept line 2 measures a `--diagnostics` run (a plain run first, which must write no `hud.csv`). A user's own `graphics.hud` (the Graphics tab) still shows the overlay.
- **U9, the FFXVI Demo (decision 4).** Row 57 may download it (about 20 GB) in sitting 2 only if at least 45 GB are free at that time; it is uninstalled right after row 57.
- **U9, accounts (decision 5).** Before sitting 2 the user adds the free Aperture Desk Job (1902490) and Ghostrunner Demo (1249200) licences, installs and signs in steamac and native macOS Steam, and downloads one small free GOG offline installer. Agents never sign in or handle credentials.
- **U10 (decision 6).** The D3D12 engine-switch policy and the mouse knob are decided in sitting 3 from rows 55 and 50: the fastest crash-free backend on Ghostrunner heads the engine recipe; the mouse knob follows the `cursor_clipping` measurement.
- **The vkd3d title, row 59 (decision 7).** Recorded as a gap for M4 exit 8, which allows it; a title (Veloren or Unity's Chop Chop) is picked in M5. Its download stays unapproved.
- **Launcher installers (decision 8).** The EA app and Ubisoft Connect stay excluded; row 65 (the launcher spike) moves to M6. The "Needs <launcher>" labels from data stay in M4.
- **U7, Xonotic (decision 9).** Its Windows build stays in the bench suite: it measures the Windows path; the product still prefers native builds.
- **U5, cabextract (decision 10).** A pinned, built `cabextract` is deferred to M5; the winetricks allowlist stays as it is.
- **Research 09 item 5 (decision 11).** The combined sitting (about 1 h: Spooky's four-way A/B, the overlay Shift+Tab matrix, the Alien Swarm console test) is always part of the M4 sittings, not optional: `docs/ATTENDED_QUEUE.md` row 74, placed in sitting 3 (it needs the signed-in client and the titles row 58 installs).

**The user's answers of 2026-11-10** (in chat, about 02:50 and about 03:00; `docs/design/supervised/m4-sitting.md` decisions 12 and 13):

- **Spooky's and row 66 (decision 12).** Spooky's (356670) is in `$DEV/home`'s default library folder since M3, and rows 58 and 74 play it there; row 66's S2 (`steam install 356670 --library <id>`) is refused with `error=conflict` while the title is in another folder, and S2 asserts the default folder holds no acf for it. The user's answer: "Uninstall after row 74". Row 66 (block 2.11) opens with `wintomac steam uninstall 356670 --delete-files` (`app_356670=absent`, `deleted_files=true`), through the product only, then asserts that the default folder holds no `appmanifest_356670.acf`; S2 installs it afresh on the external folder. After row 72's cleanup (2.15) Spooky's is installed nowhere on `$DEV/home`; installing it again is the user's call.
- **cnc-ddraw's default presentation (decision 13; item `cncddraw-ini`).** Nothing in DECISIONS chose how old 2D DirectDraw games on cnc-ddraw are shown, so the night's triage left it as a seam: a plain window, or borderless fullscreen. With no ini, cnc-ddraw writes its own exclusive-fullscreen default. The user's answer: these games default to **borderless fullscreen**. The game fills the screen in a borderless window, with no display mode change, and Cmd+Tab works. It is not a plain window. Applied by Core the same night (`fix/m4-cncddraw-ini`, merged into `int/m4` at `5dc85d3`; contract-changes "M4: Core, cnc-ddraw borderless default, 2026-11-10"). cnc-ddraw's link in `catalog/renderers.toml` declares its config: `windowed`, `fullscreen` and `maintas` set to `true` in `[ddraw]`. The plan then carries a `PrefixOp::Seed`, and `wtm-prefix` writes the archive's own `ddraw.ini` with those three keys beside the linked DLL. It never overwrites a file the user changed. Real Wine confirms it in sitting 1, block 1.2 (i) (`e2e_cavestory_borderless`, attended-lite), pending.

## 12. Open risks

| # | Risk | Mitigation |
|---|---|---|
| R1 | **Disk.** 101 GiB free; existing targets hold ~224 GB; each new worktree builds 20–30 GB; the store's 5 GB reserve then refuses jobs and builds hit ENOSPC mid-step. | U2 (done 2026-11-09); ≤ 4 active worktrees; `df` check before each wave; `cargo clean` a WP tree after its merge. |
| R2 | **Parked-branch drift.** wp/4.1, 4.3 and 4.5 are 152 commits behind and predate the drive letters, the Scoped Steam prefix, the stub scan, the concurrency check and the launch alias. | Port, never merge; every ported result is re-verified; budget a day per port. |
| R3 | **Regressions from the scan swap and the Derived DXVK flip.** Sibling-DLL API merging can misplan Fallout Shelter (UnityPlayer names D3D12; ANGLE names d3d9), Alien Swarm (`bin/`) and Godot (`d3d11.dll` string). `SCAN_VERSION` and `exe_sha256` orphan learned keys. The flip changes artifact ids and `artifact_set_hash` ("no canary run on this build"; the onboarding set changes). | Regression fixtures from the M3 sitting's measurements; the flip lands as one change; Godot's API from its launch args. |
| R4 | **Real Wine and GPU.** One Wine tree; the Mac froze once under parallel GPU load; `wine.lock` waits are bounded at 30 min; display experiments can leave a panel in the wrong mode or captured. | The orchestrated Wine queue; deadlines; a stall watchdog; restore guards; `gui.lock` for fullscreen only in approved windows. |
| R5 | **Schema skew on the signed-in root.** M4 adds migrations 0060, 0070 and 0090, and `OutcomeRecord` schema 2. An older binary refuses more than one unknown migration, so once an M4 build opens `$DEV/home`, every `int/m3` row (44, 25/29, 37, 45) fails there. | M3 is in `main` since 2026-11-09 (U3, `1b417df`), so Core's signed-in-root steps may run M4 builds on `$DEV/home`; WP agents stay on scratch roots (rule 5). |
| R6 | **Attended dependencies.** Exits 2, 3, 4 and 8 and the app halves of 1, 6, 7 and 9 need user windows, hardware that may not be attached, licences this account lacks (row 32: no Desk Job licence) and accounts (GOG, steamac). | Rows 47–69 batched into one or two sittings; gaps recorded where exit 8 allows. |
| R7 | **The Metal HUD log may need the visible overlay**, so default frame stats could put an overlay on every game. | Q8 measures it first; U6. Closed 2026-11-09: it does (Q8a), and U6 keeps the overlay to bench and `--diagnostics` runs (rule R2). |
| R8 | **Inferred knobs.** Frame-cap keys (`DXVK_FRAME_RATE` on 1.10.3, DXMT's key, `D3DM_MAX_FPS`) are [I]. DLSS → MetalFX needs renamed nvngx files from a read-only import (CCR-0R.3-2), and macOS 26+. | Row 49 measures; a gap is recorded rather than the import being modified. |
| R9 | **The loop changes behaviour.** Relaunching on its own changes `run <game-id>` timing, journal rows per attempt and what T2/T8 measure. The injected DXMT failure relies on wined3d's FL 9_3 shader failure, which a Wine update could change. | Per-attempt keys (E8); T2/T8 measured on the first attempt; the `select_` case checks its precondition. |
| R10 | **Licences and size.** The ProtonDB side-car is ODbL share-alike (separate, attributed file; seeds never bulk-copied into CC0 recipes). protondb.com is off-limits to agents. The bundle budget is 40 MB, and readers disagree on today's size (27.1 MB vs 95.5 %). | WP-4.8 measures; the side-car can ship outside the bundle. |
| R11 | **winetricks.** `/bin/sh` strips DYLD (C12's wrapper); its own `wineserver -w/-k` can fight the PrefixHost's server and msync; cabextract is missing; payload URLs rot. | Snapshot first, no server running, deadline, allowlist only. |
| R12 | **Unknown hand-off.** steamac may take no app id and may claim `steam://`. The store can report `platforms.mac` for dead 32-bit Mac builds. | 4.6-R; the `osarch` fallback. |
| R13 | **Multi-library.** About 16 single-library call sites; disconnected or renamed volumes; exFAT [I]; a same-name disk. | The marker check; row 66. |
| R14 | **Bench noise and redaction gaps.** Cold-cache definition, thermal variance against the −7 % gate; many leak paths into a bundle. | An allowlist bundle; seeded-secret tests; cool-downs in row 56. |
| R15 | **Installer variety** (silent flags, admin checks, no `z:`, GOG "launch now", DOSBox `playTasks`), and the game id must exist before the exe. | `fakesetup` plus row 67; the interactive fallback. |
