# wintomac architecture

- **Status:** authoritative design, v1.1. **Date:** 2026-11-01. This document supersedes proposals [A](design/proposal-a-native.md), [B](design/proposal-b-mvp.md) and [C](design/proposal-c-robust.md); the [scorecard](design/scorecard.md) records why. Milestones and work packages are in [MILESTONES.md](MILESTONES.md).
- **Revision v1.1** answers the [completeness](design/critique-completeness.md) and [feasibility](design/critique-feasibility.md) critiques. The [scorecard's revision log](design/scorecard.md#revision-log) maps every issue to its fix.
- **Requirements:** [DECISIONS.md](DECISIONS.md). Open items: none as of 2026-11-01. §23 lists the seams for decided-but-deferred items. Where a spike measured something on this Mac, the spike wins over research.
- **Labels:** **[M]** = measured in a spike on this Mac (S01–S05 = `docs/spikes/0N-*.md`; WP-0R.N = the M0-R reports in `docs/design/m0r/`). **[V]** = verified in research. **[I]** = inference; each one has a named check in MILESTONES.
- **Shorthand:** `$DATA` = the data root (§5). `$DEV` = `~/Library/Application Support/wintomac-dev`. "Sikarugir" = `WS12WineSikarugir11.0_1`, the primary runtime.
- **Name.** What users see is named jmac since WP-4.5.10 (DECISIONS 2026-11-27): the app, its bundle id `io.github.dsgallups.jmac`, the production data and log folders, the production Keychain service and the Terminal command. The code, its crates and binaries, `WINTOMAC_*`, `$DEV`, the dev Keychain service and this document's prose keep the name wintomac (contract-changes "M4.5: WP-4.5.10" items 10 and 11).

---

## 0. Decisions at a glance

1. **The product** is a launcher that runs Windows games in managed Wine prefixes, plus "Export as standalone .app". It is built as a Rust core with a Tauri v2 UI and a CLI that can do everything the UI does.
2. **Many small crates on an enforced dependency graph.**
   - `wtm-model` holds the pure contracts.
   - Only `wtm-sys` may use `unsafe`.
   - Planning (`wtm-plan`) and recipe resolution (`wtm-compat`) are pure functions with no I/O.
   - No crate outside `app/src-tauri` depends on Tauri.
   - Every file has exactly one owning team.
3. **Catalog as data, code as mechanism.** Runtimes, renderers, lane quirks, the selection table, failure signatures, the pinned Steam client and the CEF flags all live in schema-checked TOML under `catalog/`. v1 compiles the catalog into the binaries; a signed remote catalog comes later behind `CatalogSource`.
4. **One primary lane: Sikarugir (CX), on Rosetta.**
   - It uses the Gcenx 11.21 `lib/` as its dylib provider and MoltenVK 1.4.2 via `VK_DRIVER_FILES`.
   - It hosts every Windows game and the Steam prefix.
   - Gcenx 11.21 doubles as the upstream lane (bisecting). dappermint 4.8.1 is the CX fallback on macOS 26+.
5. **Immutable, content-addressed artifacts that never move** (the Rosetta AOT cache is keyed by path [M S01 Q2]).
   - Installs are crash-safe transactions.
   - The filesystem is the source of truth; SQLite is a rebuildable index.
6. **A prefix is an APFS clone of a validated template** (0.27 s [M S01 Q6]).
   - Prefix changes are declarative ops, reconciled before each launch.
   - Risky changes take a snapshot first.
   - User folders are real directories, and game prefixes have no `z:` drive. The Steam prefix keeps `z:` until M3 shows that a Scoped Steam prefix works (§9.4, §17).
7. **Metal-native renderers by default, per API, from the measured matrix:** DXMT for D3D10/11, D3DMetal for D3D12 x64 when the user has imported GPTK, Wine vkd3d otherwise, wined3d-GL then wined3d-Vulkan for D3D8/D3D9 (CCR-0R.2-2), WineMetalGL for all OpenGL, and MoltenVK 1.4.2 for Vulkan. Each launch keeps a self-healing fallback chain and remembers the winner.
8. **Every game is its own Mac app.** wintomac `posix_spawn`s a hidden per-game shim bundle whose `CFBundleExecutable` *is* a clone of the Wine loader. The game gets its Dock name and icon and Game Mode on, and wintomac keeps the pid and the logs [M S04 §1.5].
9. **One `PrefixHost` actor per prefix** owns that prefix's wineserver and builds every environment for it from nothing (`PrefixEnv`).
   - Hard deadlines everywhere and WineDbg off.
   - Logs go to files, not pipes.
   - After every session the host proves nothing was leaked.
   - At most one GUI game runs at a time by default.
10. **Steam with the fewest logins.**
    - One QR scan in wintomac covers the library, metadata and downloads (steamroom-client).
    - The pinned Windows Steam client is provisioned lazily. The user signs in to it once, in Valve's own window, at the first Steamworks game.
    - wintomac never shows or touches a credential field.
11. **Exports:**
    - DRM-free games export **standalone**: stub + loader + APFS-cloned runtime, template and game files; state lives outside `$DATA`.
    - Steamworks games export **linked**: a thin stub that asks wintomac for a fresh plan.
    - The user may override per export (DECISIONS).
12. **Honest security.** Every download is pinned by sha256. Credentials are kept out of reach, and wintomac never touches a login field. Drive scoping prevents accidents and TCC prompts, and the UI never calls a prefix a sandbox. Until the M3 check, games in the Steam prefix can read the home folder, and the UI says so (§17).
13. **The lifecycle beyond the happy path is designed too.**
    - wintomac ships as a zipped ad-hoc `.app` with an update check and no self-updater (§24).
    - Data fixes ship in app releases until the remote catalog arrives (M6).
    - Steam redistributables, Cloud policy, file verification, storage, prefix "last good" snapshots, crash capture and uninstall are first-class (§5, §7.6, §8.5, §12).

---

## 1. Principles

1. **Use what a spike proved.** Each unproven item on a critical path has a proven fallback and a named check, scheduled early (MILESTONES puts the riskiest first).
2. **Make invalid states unrepresentable.** Sync mode, lane caps, renderer architecture and `DYLD_*` safety are enforced by types and by the planner.
3. **Pure core, thin shell.** Decisions (what to run, with which env and renderer) are pure functions over data, and I/O crates carry them out.
4. **Crash-only.** Every multi-step operation is a journaled sequence of idempotent steps. A forced power-off at any instant (it happened on this Mac today) leaves a state the next start resumes or rolls back.
5. **Fail fast.** Every child process has a deadline. A hang is a failure, never a wait.
6. **Process hygiene is a product feature.** The only freeze on this Mac happened with leaked Wine GUI processes from several prefixes alive at once [M S02 §0].
7. **Provenance everywhere.** Every effective setting knows its layer, every artifact knows its URL, digest, licence and source, and every session logs its plan.
8. **One code path for app, CLI and tests.** The CLI drives every core operation.
9. **Native feel is measured.** The targets in §11.1 are milestone gates.
10. **Seams where the future is uncertain, YAGNI elsewhere.** No plugin system, no scripting.

---

## 2. Measured facts and their consequences

| Fact | Consequence |
|---|---|
| Upstream Wine cannot host DXMT, D3DMetal or msync; Sikarugir and dappermint can [M S01 Q5, S02 §6] | The CX lane hosts games and Steam; upstream is never a default |
| Sikarugir needs `SikarugirAppWine11=1` (or `_exit(1)`), `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib` reaching **both** `wine` and `wineserver`, and `VK_DRIVER_FILES` [M S01 Q1, S02 §8] | Lane quirks and the provider are catalog data with `must_reach` |
| Under that env, Media Foundation on Sikarugir opens no MP4 or WMV (`MF_E_UNEXPECTED`, `0xC00D36BB`): its `winegstreamer.so` finds `libgst*` only through the dylib path, and the provider keeps GStreamer in `lib/GStreamer.framework/Libraries`. With that directory second on the path, H.264/AAC MP4 and WMV8/WMA2 play pixel-exact; the first cold registry scan costs ~36 s (registry and Rosetta cold) [M WP-0R.2] | The provider requirement takes `extra_subpaths`; `GST_REGISTRY` lives under the data root; a media pre-warm runs once per (runtime, provider) after the template is `ready` (§9.1, CCR-0R.2-1) |
| SIP strips `DYLD_*` when exec passes through `/bin/sh`, `/usr/bin/env` or `/usr/bin/perl` [M S02 §2, S03 Q1] | Wine is spawned directly with a cleared env; `EnvSet` refuses SIP exec targets when `DYLD_*` is set |
| The Rosetta AOT cache is keyed by path: same bytes at a new path cost +8–14 s on Sikarugir [M S01 Q2] | Content-addressed paths that never move; the template boot pre-warms; exports run a prepare step and detect moves |
| Template clone: 0.27 s; warm `wineboot -i`: 5.7–9.5 s + 4 s settle [M S01 Q6] | Prefix creation is a clone |
| 10–16 registry values name the runtime path; user folders are absolute symlinks into `$HOME` [M S01 Q6] | Runtime-path fixup op; real user directories |
| `WINEDLLPATH` is searched after `lib/wine`; Sikarugir's `WINEDLLPATH_{DXMT,DXVK,D9VK,D3DMETAL,CNCD}` are true prepends with a launcher skip list [M S01 Q4] | Four renderer install strategies, chosen by lane caps |
| WineDbg turns crashes into hangs [M S01 Q4/Q6, S02 §5] | `winedbg.exe=d` in every env and in the prefix's own DLL overrides, AeDebug `Auto=1` with no debugger in templates (with `Auto=0` Wine asks "Do you wish to debug it?" first; profile r4), watchdog |
| msync is per wineserver; a mismatched client exits rc=1 [M S01 Q5]; esync exists on no lane | `SyncMode = Msync \| Server`, fixed per prefix, baked into `PrefixEnv` |
| MoltenVK 1.4.0 breaks every 32-bit Vulkan path; 1.4.2 fixes them [M S02 §2] | MoltenVK 1.4.2 pinned via `VK_DRIVER_FILES` everywhere |
| d9vk and DXVK 3.x need `geometryShader` (absent on stock MoltenVK and SDK KosmicKrisp) [M S02 §3, §9]. wined3d-VK's D3D9 calls all succeed [M S02 §9], but on Sikarugir + MoltenVK 1.4.2 it draws nothing for SM1–3 vertex shaders (D3D8 vs.1.1, D3D9 vs_2_0) and reports no error; fixed-function, pre-transformed and ps.1.1 draws are correct, and wined3d-GL draws every path tested [M WP-0R.2, back-buffer readback] | D3D8/D3D9 → wined3d-GL first, wined3d-VK second (CCR-0R.2-2); wined3d-GL ignores windowed vsync, so it draws through WineMetalGL's Metal-paced `opengl32` (R30, WP-3.9); the DXVK forks are experimental; `*tri` canaries check pixels |
| KosmicKrisp SDK build is arm64-only [M S02 §2] | Artifacts carry `unix_arch`; the planner rejects mismatches |
| Sikarugir's Apple GL rejects 3.2+ core without the forward-compatible bit; WineMetalGL gives GL 4.6 with 8.33 ms pacing on all lanes [M S02 §8, §10] | All OpenGL → WineMetalGL |
| A Wine process is a game only if its executable is in `X.app/Contents/MacOS` with game keys. Dock identity needs exe name = `CFBundleExecutable`. A directly spawned loader-shim reaches Game Mode on [M S04 §1.4–1.5] | DirectShim for the library |
| An immediate `exec` from a LaunchServices stub loses identity; wait-then-exec works [M S04 §1.3] | The export stub waits (≤1.5 s) before `exec` |
| Activation is refused while the user types elsewhere [M S04 §1.3] | wintomac hands activation to the game |
| Quit Apple Events need Automation consent (−1744) [M S04 §1.4] | Stop uses Wine and signals only |
| macOS relaunched a fullscreen test bundle at login after the forced reboot [M S04 §1.6] | Login-relaunch guard in the export stub |
| Metal HUD per-frame lines arrive on the game's stderr; frame times are throttled while the screen is locked [M S02 §1, S04 §3.2] | Frame telemetry from the session log; benchmarks refuse locked screens |
| Steam client on Sikarugir: login window in 6 s; ~2.2 GB and ~5% of a core when idle; `steam.cfg` blocks updates; old builds install via `-overridepackageurl` + HTTP/1.1 localhost on an already-bootstrapped install [M S03 Q1 r6] **and on a fresh `SteamSetup /S` install** [M WP-0R.4, non-live build 1791918634]. Stage 1 asks the override for `/steam_client_win32`, takes our `404` and falls back to `cdn.steamstatic.com/client/` (frozen win32 build 1769731672); stage 2 takes the pinned win64 build and its packages from us | Pinned client as a catalog component; on demand, idle-stopped. The package server answers unknown paths with `404` and routes by content (§12.2 step 9) |
| Sikarugir and Gcenx 11.21 ship wine-mono 10.4.1 and wine-gecko 2.47.4 unpacked under `share/wine/` [M: on disk, 2026-11-01] | No mono/gecko artifact of our own. A .NET test app (M1) checks that no addon dialog appears [I] |
| The only Wine fullscreen Game Mode run had its 312 ms engage hitch inside a 300-frame run: HUD p50 8.33 ms, p99 25.00 ms [M S04 §3.3] | T4 is measured on steady state (from Game Mode on + 1 s, ≥ 600 frames). The hitch belongs to T5 only |
| With the user active in another app, activation is refused and Game Mode stays `paused` [M S04 §1.1, §1.3] | Fullscreen, Game Mode and perf gates are attended-lite (§19). Unattended, R1 passes on Identified + FullScreenGrant |
| QR auth with `platform_type=1` is keyless; DepotDownloader keeps an unencrypted `account.config` under `$HOME` and never writes acf files [M S03 Q2–Q3] | Own auth module; DepotDownloader only as a fallback, under a 0700 HOME; our own acf writer |
| tauri-specta rc.26 triple; no `u64`/`f64` in IPC; Tauri's DMG step opens Finder [M S05] | IPC type rules; `bundle.targets = ["app"]` |

---

## 3. Workspace and crates

### 3.1 Tree

M0 converts the current single package (`Cargo.toml`, `src/main.rs`) into this virtual workspace. `spikes/` stays as read-only reference.

```
wintomac/
├── Cargo.toml                 virtual workspace, resolver 3, edition 2024, [workspace.dependencies] pre-populated
├── rust-toolchain.toml        channel = "1.99"
├── .cargo/config.toml         [env] MACOSX_DEPLOYMENT_TARGET = "15.0"; [alias] xtask = "run -p xtask --"
├── .config/nextest.toml       profiles default + wine (test-group wine: max-threads = 1)
├── deny.toml                  cargo-deny: GPL-3.0-or-later-compatible licences, bans, advisories
├── xtask/                     cargo xtask {check, audit, testapps, it, with-lock, locks, bindings, expectations,
│                              catalog, recipes, protondb, bench, keyhelper, release}; one file per subcommand
├── catalog/                   data, compiled into binaries (§6); one owner per file
│   ├── rev.toml  runtimes.toml  renderers.toml  selection.toml  signatures.toml
│   ├── steam.toml  components.toml  testgames.toml  macos.toml  launchers.toml  redists.toml
│   └── steam-client/<build>/steam_client_win64.manifest     (Valve's manifest text for a pinned build)
├── recipes/                   CC0 TOML: steam/<appid>.toml, other/<slug>.toml, engines/<engine>.toml, global.toml
├── testapps/                  moved from spikes/testapps (+ crashtest, nowindow, mfplay, d3d8tri, d3d9rb, nethello, audiotest; media/ clips); bin/ git-ignored
├── tests/wine/expectations.toml   generated (`cargo xtask expectations`) from the spike summary, the selection table and tests/wine/risk.toml
├── tests/wine/risk.toml       risk cases (graphics rows, [[program]] cases) and measured [[verdict]]s, maintained by hand
├── crates/
│   ├── wtm-model/             pure contracts: ids, domain types, catalog types, seam traits, errors. No tokio, no I/O
│   ├── wtm-sys/               the ONLY crate with unsafe/FFI: spawn, qos, kqueue, procinfo, clonefile, renamex,
│   │                          notify, activity, activation, windows (CGWindowList), screen lock, lsregister,
│   │                          codesign, keychain, gamecontroller, display
│   ├── wtm-store/             paths, receipts, prefix-meta files, state.sqlite (WAL, migrations), journal, locks, GC
│   │   └── migrations/        NNNN_<domain>.sql (one owner per file)
│   ├── wtm-fetch/             resumable download, sha256 streaming, mirror failover, safe extraction
│   ├── wtm-catalog/           loads and validates the compiled catalog; CatalogSource seam
│   ├── wtm-runtime/           RuntimeProvider impls, lanes, translator, InstalledRuntime facts, templates
│   ├── wtm-prefix/            clone, fixups, PrefixOp reconcile, offline hive editor, snapshots, drives, user dirs, migrate
│   ├── wtm-pe/                PE scan (imports, delay imports, side files, engine, DRM, anti-cheat, icons) — pure
│   ├── wtm-render/            renderer specs → InstallStrategy, builtin marking, D3DMetal import validator
│   ├── wtm-plan/              PURE: selection, lane routing, precedence, env assembly, LaunchPlan, advance()
│   ├── wtm-compat/            PURE: recipe schema, layering with provenance, engine profiles, ProtonDB index types
│   ├── wtm-supervisor/        PrefixHost actors, wineserver ownership, sessions, journal re-adoption, stop ladder,
│   │                          sweeper, outcome classifier, log capture, HUD parser, WineExec impl
│   ├── wtm-shim/              bundle writer: Info.plist, icon, loader clone + ntdll.so link, ad-hoc codesign, lsregister
│   ├── wtm-steam/             auth, library, PICS, downloaders, acf, Steam client host, package server, health
│   ├── wtm-export/            export planner, standalone/linked layouts, licence folder, atomic re-export
│   ├── wtm-launchspec/        std-only: frozen exec spec shared by the stub and the exporter
│   ├── wtm-diag/              doctor checks, canary runner, diag bundle, redaction
│   ├── wtm-linux/             LinuxRunner seam; v1 classification + steamac hand-off
│   ├── wtm-testkit/           seam fakes, fake wine/wineserver binary, HTTP fixtures, GUI/wine lock helpers
│   ├── wtm-it/                Wine integration, native-feel and chaos tests (feature-gated, serial)
│   │   └── tests/<domain>_*.rs   one owner per domain prefix
│   ├── wintomac-core/         composition root: Core, CoreApi, FakeCore, JobManager, EventBus
│   │   └── src/{api,services}/<domain>.rs   DTOs and service wiring, one owner per domain
│   ├── wintomac-cli/          bin "wintomac"; src/cmd/<domain>.rs, one owner per domain
│   ├── wintomac-stub/         std-only exec stub for exported .apps (~0.3 MB [M S05])
│   └── wtm-keyhelper/         std-only Keychain helper; frozen source, so its cdhash and the item's ACL stay stable (§12.1)
├── app/                       SvelteKit 3.1 SPA (config in vite.config.ts), Vitest
│   └── src-tauri/             package wintomac-app: thin async commands → CoreApi; sidecars: stub, dyld-exec; helpers/rosetta (§16.4)
└── docs/                      DECISIONS, ARCHITECTURE, MILESTONES, research/, spikes/,
                               design/ (+ interfaces/<crate>.md, interfaces/cli.md, contract-changes.md)
```

### 3.2 Dependency rules (checked by `cargo xtask check`)

```
wtm-model                         (serde, thiserror; optional specta)
wtm-sys        -> model
wtm-store      -> model, sys         (also `devlock`: the dev lock protocol of §19)
wtm-fetch      -> model, store
wtm-catalog    -> model, store
wtm-pe, wtm-compat -> model                  (pure; wtm-pe also extracts icons as model::IconImage)
wtm-plan       -> model, compat              (pure: no tokio, no fs)
wtm-runtime, wtm-render -> model, store, fetch, catalog, sys
wtm-prefix     -> model, runtime, store, sys (runs Wine only through model::PrefixProcesses / WineExec)
wtm-supervisor -> model, prefix, runtime, store, sys   (implements PrefixProcesses, WineExec, LaunchModelDriver)
wtm-shim       -> model, runtime, sys        (icons arrive as model::IconImage)
wtm-steam      -> model, fetch, store, prefix, sys   (starts the client through model::PrefixProcesses)
wtm-export     -> model, shim, plan, launchspec, prefix, runtime, store
wtm-diag       -> model, store, catalog, sys, supervisor
wtm-linux      -> model, sys
wtm-launchspec -> nothing             (std only; shared by wtm-export and wintomac-stub)
wintomac-core  -> everything above;   wintomac-cli -> wintomac-core only;   app/src-tauri -> wintomac-core, wintomac-cli (multi-call, §16.4)
wintomac-stub  -> wtm-launchspec only (std only, links CoreFoundation for one alert)
wtm-keyhelper  -> nothing             (std only, links Security.framework)
wtm-testkit    -> model, sys, store, catalog, fetch   (fakes, DirectWineExec, DevArtifacts; re-exports store's dev locks)
wtm-it         -> any workspace crate except app/src-tauri and xtask
xtask          -> any workspace crate except app/src-tauri and wtm-it
```

- **Test-only edges.** Any crate may take `wtm-testkit` as a dev-dependency; only `wtm-it` and `xtask` take it as a normal one. `anyhow` is a normal dependency only of `xtask` and `wintomac-cli` (§3.3 "Errors"). The allow-list lives in `xtask/src/check.rs::allowed` (WP-0.1, contract-changes "WP-0.1" item 4).

- **Composition happens only in the core.** The `sessions` service in `wintomac-core` is the single place that composes the shim, the plan and the supervisor:
  1. `wtm-shim::ensure` (write, sign, register, pre-warm);
  2. `wtm-plan::plan`;
  3. `PrefixProcesses` / `LaunchModelDriver` on the supervisor.

  The whole order, with the concurrency check, the Steam gate and the prefix, is `interfaces/wtm-supervisor.md` "Composer" steps 0–6. When nothing pre-warmed a shim at install time (WP-3.1's install flow will), the composer pre-warms it on its first launch, before `LaunchModelDriver::start`, so `elapsed_ms`/`spawn_ms` exclude it; a failed pre-warm is only logged (WP-1.5, `interfaces/wtm-supervisor.md` "Composer"). `run --prefix X` other than the planned prefix is `unsupported` until WP-1.2.

  Icons flow `wtm-pe::icon()` → `IconImage` → `wtm-shim` / `wtm-export` through the core. No domain crate reaches sideways for any of these.
- **Tauri:** `cargo tree -e normal -p <crate>` contains no `tauri` for every crate except `wintomac-app`.
- **Unsafe:** every crate except `wtm-sys`, `wintomac-stub` and `wtm-keyhelper` has `#![forbid(unsafe_code)]`. The two std-only binaries cannot depend on `wtm-sys`, so each one confines its FFI to a single reviewed module (`#![deny(unsafe_code)]` plus one `#[allow]`).
- **No tokio runtime in pure crates.** `wtm-model` may use `tokio-util`'s `CancellationToken` (which pulls `tokio` with the `sync` feature only) for `JobCx`. `wtm-plan`, `wtm-compat` and `wtm-pe` have no tokio at all.
- **`default-members`** is everything except `app/src-tauri` and `wtm-it`. So `cargo build` and `cargo nextest run` need neither Node nor a built stub (cold build ~5 s [M S05]).
- **The app's `build.rs` keeps the sidecar placeholder for debug builds** [M S05 §2]. A placeholder never leaves `app/src-tauri/binaries/`, and the binary cargo built stays: tauri-build also copies every sidecar beside the app's binary (`target/<profile>/<name>`), where cargo puts the workspace's own binary of that name and where the core looks for `wtm-dyld-exec`. So a debug build runs tauri-build inside `sidecar_placeholder::around` (`app/src-tauri/sidecar_placeholder.rs`), whether tauri-build succeeds, fails or panics:
  - the binary that was beside the app's goes back in place of tauri-build's copy, a placeholder or a real sidecar alike, so `target/debug/wtm-dyld-exec` is the one cargo built from the tree;
  - with none there, a placeholder copy is removed (the core then reports a missing wrapper), and a real sidecar's copy stays and is replaced by the next build's;
  - `cargo xtask check` (step `sidecars`) fails when `target/debug` holds a placeholder under a sidecar's name, and the module's tests run with xtask's, so `cargo nextest run` runs them.

### 3.3 Conventions

- **Errors.**
  - Each crate defines a `thiserror` enum.
  - The core boundary converts them into `CoreError { kind: ErrorKind, message, detail, source }`. `ErrorKind` is closed: `NotFound`, `InvalidInput`, `Conflict`, `Busy`, `NeedsUserAction`, `Network`, `NoSpace`, `Integrity`, `Unsupported`, `Timeout`, `Internal`.
  - Every `ErrorKind` has user-facing copy and a next action in the string catalog (§16.3).
  - IPC sends `IpcError { kind, message, detail }`.
  - `anyhow` is allowed only in `xtask` and in the CLI's `main.rs`.
  - No `unwrap`/`expect` outside tests and provably infallible spots (with a comment).
- **Logging.**
  - `tracing` everywhere, with spans carrying `job_id`, `session_id` and `prefix_id`. The app and CLI install `tracing-subscriber` with a rolling file appender.
  - Secrets are `Secret<String>`, whose `Debug` and `Display` print `<redacted>`. Never log env values marked secret, tokens or account names.
- **Async.**
  - tokio multi-thread runtime in the core.
  - Seam traits used as `dyn` are `#[async_trait]`; internal generic code uses native `async fn`.
  - Long CPU or filesystem work goes through `spawn_blocking`.
  - Cancellation uses `CancellationToken`. A cancelled or paused job's body stops itself (it ends the Wine it started and records what ran), and the job waits for it, bounded by `jobs::STOP_GRACE`: a body is never dropped at the token.
  - Games are never spawned from a background-QoS worker: spawning goes through `wtm-sys::spawn` with an explicit QoS.
- **IPC typing.**
  - IPC types derive `specta::Type` behind a `specta` feature.
  - No `u64`/`i64`/`usize` without `#[specta(type = specta_typescript::Number)]` or `String`. No `f64`: use milli-units in `u32`.
  - Outputs are `Serialize`-only and inputs `Deserialize`-only. The rule governs the IPC DTOs in `wintomac-core/src/api/` and the event types (`CoreEvent` and its children derive `Serialize` only). A `wtm-model` record that an output carries and that is also persisted and read back (`JobState`, `SessionState`, `Outcome`, `CoreError`, `ValidationReport`, ids, units) may derive both; no command takes it as an input (WP-0.2 item 7).
  - Serde names: data and persisted types (catalog, `wintomac-prefix.toml`, `plan.json`, journals) use `snake_case` fields and `kebab-case` enum values; IPC event types use `camelCase`. CLI values never come from serde but from the types' `key()` methods. Details: `docs/design/interfaces/wtm-model.md` "Serde conventions" (WP-0.2 item 3).
  - The pins `tauri-specta =2.0.0-rc.26`, `specta =2.0.0-rc.26` and `specta-typescript =0.0.13` move only together [M S05].
- **Frontend.**
  - Svelte 5 runes and SvelteKit 3.1 SPA, with the adapter set in `vite.config.ts` (no `svelte.config.js`). TypeScript 6.0.3 (TS 7 breaks Kit). bits-ui and TanStack Virtual.
  - All calls go through the generated `bindings.ts` `commands.*`, never raw `invoke`.
  - State comes from reducing `CoreEvent`s into `$state` stores; job and session truth lives in Rust.
- **Versions:** pinned per [S05 §5c](spikes/05-toolchain.md) (tauri 2.12.5, tokio 1.54.1, Svelte 5.57.3, Kit 3.1.1, Vite 8.3.5, Vitest 5.0.5) and research 07 §11 (reqwest 0.13, goblin 0.10.7, keyvalues-parser 0.2.4, steam-vdf-parser 0.1.2, liblzma 0.4.9, rusqlite, plist, objc2). Steam crates: steamroom-client 0.3.0 with its protocol crate steamroom 0.3.0 (one CM stack for downloads, PICS and the CM library fallback), and qrcode 0.14.1 without default features. steam-vent is not used (contract-changes WP-1.8a item 5).
- **Build profiles:** `release` (fat LTO, `codegen-units = 1`, strip; stub `opt-level = "z"`) for shipping; `release-fast` (thin LTO, 16 CGUs) for iteration [M S05 §5b].
- **Bundling:** `bundle.targets = ["app"]`, always `--bundles app`. Release archives come only from `cargo xtask release` (§24), which a human runs. Agents and dev builds never produce a DMG or a release zip.
- **Strings.** From M1 all UI copy lives in one catalog, `app/src/lib/strings/en.json`, keyed by message id. v1 has no localisation, but no copy is written inline.

---

## 4. Domain model (`crates/wtm-model`, sketches)

Since WP-0.2 the code in `crates/wtm-model` and `docs/design/interfaces/wtm-model.md` are the exact shapes; the sketches below keep the design intent. The deviations (struct variants in internally tagged enums, `InstalledPrefix`, additive fields and types) are listed in `docs/design/contract-changes.md`, "WP-0.2" item 2, and the main ones are folded in below.

```rust
// ids.rs — IPC-facing ids are strings or u32
pub struct GameId(String);        // "steam:588430" | "local:<uuid>"   (later "gog:…", "epic:…")
pub struct ArtifactId(String);    // "runtime/sikarugir-11.0_1", "renderer/dxmt-0.80", "component/depotdownloader-3.4.0"
pub struct ArtifactRef { pub id: ArtifactId, pub version: String, pub sha256: Digest }
pub struct RendererId(String);    // "dxmt-0.80" | "wined3d-vk" | "vkd3d-wine" | "winemetalgl-3.9.0" | "d3dmetal-<ver>"
pub struct PrefixId(String);      // "g-<slug>-<rt8>" | "steam-local-<rt8>" (v1; "steam-<acct8>-<rt8>" reserved) | "tmpl-<rt8>-r<rev>" | "x-<bundle-id>" | "s-<name>-<rt8>"
pub struct SessionId(String);     // ULID
pub struct JobId(u32);
pub struct Digest(pub [u8; 32]);
#[specta(type = specta_typescript::Number)] pub struct Bytes(pub u64);
#[specta(type = specta_typescript::Number)] pub struct Millis(pub u64);

// provenance.rs
pub struct Provenance {
    pub urls: Vec<String>,                 // upstream first, then mirrors
    pub verification: Verification,        // UpstreamDigest | PublishedChecksumFile | Tofu (+ sibling first_seen) | CodesignAnchorApple
    pub licence: String,                   // SPDX or "Apple-GPTK-EA18380"
    pub source: SourceStatus,              // Published { urls } | Missing { note } | UserImported
    pub redistributable: bool,
}

// game.rs
pub struct Game { pub id: GameId, pub title: String, pub sources: Vec<LibrarySource>,
                  pub builds: Vec<GameBuild>, pub install: Option<Installation>,
                  pub preference: SourcePreference /* MacNative > Windows > Linux, per-game override */ }
pub enum LibrarySource { Steam { appid: u32, account: SteamAccountRef }, Local { picked_path: UnixPath } }
pub struct GameBuild { pub platform: Platform, pub arches: Vec<CpuArch>, pub drm: DrmKind }
pub enum Platform { MacOs, Windows, Linux }
pub enum DrmKind { None, Steamworks, SteamStub, Denuvo, ThirdPartyLauncher(String), Unknown }
pub struct Installation { pub platform: Platform, pub root: UnixPath, pub entry: EntryPoint,
                          pub fingerprint: BuildFingerprint, pub scan: Option<ApiProfile> }
pub struct BuildFingerprint { pub steam_buildid: Option<u32>, pub exe_sha256: Option<Digest>, pub pe_stamp: Option<PeStamp /* time_date_stamp, size_of_image */> }

// runtime.rs (catalog entry + installed facts)
pub struct RuntimeSpec {
    pub artifact: ArtifactRef, pub lane: LaneId /* "cx" | "upstream" | later "cx-self", "arm64-fex" */,
    pub flavor: WineFlavor /* Upstream | CrossOverDerived { cx } | SelfBuilt { rev } */,
    pub translator: Translator, pub unix_arch: CpuArch, pub layout: RuntimeLayout,
    pub caps: LaneCaps, pub quirks: Vec<EnvQuirk>, pub requires: Vec<Requirement>,
    pub vulkan: VulkanHosting /* Loader { icd_required } | DirectMoltenVk */,
    pub min_macos: MacVersion, pub provenance: Provenance,
}
pub struct RuntimeLayout { pub root: RelPath, pub bin: RelPath, pub loader: RelPath /* lib/wine/x86_64-unix/wine */,
                           pub ntdll: RelPath, pub wineserver: RelPath, pub lib_wine: RelPath }
pub enum Translator { Rosetta2, Fex { build: ArtifactRef }, NativeArm64 }
pub struct LaneCaps { pub msync: bool, pub cx_prepend_vars: BTreeSet<CxVar>, pub macdrv_functions: bool,
                      pub winebus: BTreeSet<HidBackend>, pub gl_core_requires_forward_compat: bool,
                      pub gstreamer: Tri, pub self_contained: bool, pub wow64_wined3d_stable: bool,
                      pub webhelper_in_process_gpu: bool }
pub struct Requirement { pub role: ReqRole /* DylibProvider */, pub artifact: ArtifactId, pub subpath: RelPath,
                         pub extra_subpaths: Vec<RelPath> /* serde default []; after subpath, in order, before append (CCR-0R.2-1) */,
                         pub env: String, pub append: Vec<String>, pub must_reach: Vec<String> }

// render.rs
pub struct RendererSpec { pub id: RendererId, pub kind: RendererKind, pub artifact: Option<ArtifactRef>,
                          pub apis: BTreeSet<GfxApi>, pub bitness: BTreeSet<Bitness>, pub pe_flavours: PeFlavours,
                          pub unix_arch: Option<CpuArch>, pub needs: LaneCapsReq,
                          pub vulkan_driver: Option<VulkanDriverReq>, pub tier: Tier /* Stable | Experimental | UserImported */,
                          pub strategies: Vec<(LaneCapsReq, InstallStrategy)>, pub env: Vec<EnvQuirk>,
                          pub dll_overrides: DllOverrides, pub signatures: Vec<SignatureId> }
pub enum InstallStrategy {
    EnvPrepend { var: CxVar, dir: RelPath },                       // Sikarugir WINEDLLPATH_DXMT=…
    AddOnlyPath { dir: RelPath },                                  // WINEDLLPATH for new DLL names
    PrefixLink { links: Vec<DllLink>, overrides: DllOverrides },   // system32/syswow64 symlinks + n,b
    RuntimeClone { mutations: Vec<RuntimeMutation> },              // D3DMetal on lanes without CX vars
    EnvOnly,                                                       // WINE_D3D_CONFIG, vkd3d, Apple GL
}

// prefix.rs — persisted as <prefix>/wintomac-prefix.toml (the commit marker, written last)
pub struct PrefixMeta { pub schema: u32, pub id: PrefixId, pub role: PrefixRole,
                        pub runtime: ArtifactRef, pub sync: SyncMode, pub template: TemplateId,
                        pub drives: DrivePolicy, pub user_dirs: UserDirPolicy,
                        pub overlay: OverlayManifest, pub applied: AppliedState,
                        pub runtime_path_at_fixup: UnixPath, pub profile_rev: u32 }
pub enum PrefixRole { Game { game: GameId }, SteamClient { account: Option<SteamAccountRef> }, Template, Export { bundle_id: String }, Scratch }
pub enum SyncMode { Msync, Server }
pub enum DrivePolicy { Scoped { map: Vec<DriveMap> }, Open }
pub enum UserDirPolicy { RealDirs, LinkedToHome { which: Vec<UserDir> } }
pub struct InstalledPrefix { pub meta: PrefixMeta, pub dir: UnixPath, pub pfx: UnixPath }   // PrefixMeta does not hold its own location
pub struct PrefixEnv(EnvSet);   // constructible only from (InstalledPrefix, InstalledRuntime, ResolvedRequirements);
                                // compose(&UserSession, &extra) refuses changes to WINEPREFIX/WINESERVER/WINEMSYNC

// config.rs — output of wtm-compat::resolve()
pub enum Layer { Global, Lane, Engine(String), Recipe { id: String, rev: String }, Variant(u16), Learned, User }
pub struct Effective<T> { pub value: T, pub layer: Layer, pub origin: Origin /* file + key path */ }
pub struct EffectiveConfig {
    pub lane: Effective<LanePreference>, pub sync: Effective<SyncMode>,
    pub graphics: GraphicsPrefs,            // per-API chains, api_switch, vulkan_driver, vendor_override, max_fps, metalfx
    pub native_feel: NativeFeel,            // retina, log_pixels, option_is_alt, command_is_ctrl, advertise_avx, hud
    pub env: Vec<Effective<EnvEntry>>, pub dll_overrides: Vec<Effective<DllOverride>>,
    pub registry: Vec<Effective<RegOp>>, pub files: Vec<Effective<FileEdit>>, pub winetricks: Effective<Vec<String>>,
    pub launch: Effective<LaunchArgs>, pub needs_steam_client: Effective<bool>,
    pub drives: Effective<DrivePolicyPref>, pub deadlines: Effective<Deadlines>,
    pub known_issues: Vec<IssueFlag>, pub tested: Vec<TestRecord>,
    pub recipe: Option<String>,             // matched recipe as <id>@<rev>, even with no value set; → recipe_rev
}

// plan.rs — produced by wtm-plan::plan(&PlanInputs) (pure, deterministic, hashable)
pub struct LaunchPlan {
    pub plan_version: u32, pub kind: SessionKind /* Game | SteamClient | Tool(WineTool) | Canary(CanaryId) | Export(ExportMode) */,
    pub game: Option<GameId>, pub runtime: ArtifactRef, pub translator: Translator,
    pub prefix: PrefixId, pub sync: SyncMode,
    pub chain: Vec<RendererChoice>, pub chosen: u8, pub rejected: Vec<Rejection>,
    pub launch_model: LaunchModel, pub program: Program /* DOS exe path + args + cwd */,
    pub env: EnvSet,                        // complete and ordered, each entry with provenance; nothing inherited
    pub prefix_ops: Vec<PrefixOp>,          // desired state: overlay links, registry deltas, file edits, drive maps
    pub deadlines: Deadlines,               // first_window 60 s, early_exit 20 s, stop ladder steps
    pub steam: Option<SteamNeeds>, pub qos: Qos, pub telemetry: Telemetry,
    pub provenance: PlanProvenance,         // catalog_rev, recipe_rev, artifact_set_hash, inputs_hash
}
pub struct RendererChoice { pub renderer: RendererId, pub vulkan_driver: Option<RendererId>,
                            pub strategy: InstallStrategy, pub api_switch: Vec<String>, pub why: Layer }
pub struct Rejection { pub renderer: RendererId, pub reason: RejectReason }   // missing import, arch, lane cap, macOS, tier, licence
pub enum LaunchModel {
    DirectShim { bundle: UnixPath },        // library default (M2 model [M S04 §1.5])
    LaunchServicesStub { bundle: UnixPath },// exports (M1 model)
    SpawnEmbedded { bundle: UnixPath },     // M1 fallback: stub spawns the bundle's loader
    NativeMac { url: String },              // open steam://run/<id>
    External { handler: String },           // steamac hand-off (Linux-only: out of scope since 2026-11-22, §13; code kept until its planned removal after M4); the VM runner (M8) is no longer planned
    Plain,                                  // tools and canaries in scratch prefixes
}
pub enum PlanError { NoViableRenderer { api: GfxApi, rejected: Vec<Rejection> }, ArtifactMissing(ArtifactId),
                     SyncConflict { .. }, MacosTooOld { .. }, LaneConflict { .. } }
// wtm-plan (pure; contract-changes WP-1.3b item 5, surface in docs/design/interfaces/wtm-plan.md):
//   fn route(&PlanInputs) -> Result<Route, wtm_plan::Error>   // §10.3 lane routing, before the game's prefix exists
//   fn plan(&PlanInputs) -> Result<LaunchPlan, wtm_plan::Error> // Error = Plan(PlanError) | env | game errors; no prefix → PrefixMissing
//   fn advance(&LaunchPlan, &FallbackCursor, &OutcomeFacts { outcome, elapsed, signatures }) -> Advance // §10.5

// job.rs, session.rs
pub enum JobKind { InstallArtifact(ArtifactId), VerifyArtifact(ArtifactId), UninstallArtifact(ArtifactId),
                   ImportLocal(UnixPath), ImportGptk(UnixPath), BuildTemplate(ArtifactRef), CreatePrefix(GameId),
                   MigratePrefix(PrefixId, MigrationKind), ScanGame(GameId), SteamRefreshLibrary,
                   SteamInstall(u32), SteamUpdate(u32), SteamVerify(u32), SteamAdopt(UnixPath), InstallRedists(GameId),
                   SteamProvisionClient, SteamRepairClient { rebuild: bool }, ResetPrefix(PrefixId, ResetKind),
                   MigrateSaves { from: PrefixId, to: PrefixId }, Export(GameId, ExportRequest), Onboard,
                   CompatRefresh, RunCanaries(CanaryScope), BuildDiagBundle(DiagScope), Bench(BenchSpec),
                   StoragePurge(PurgeSpec), Uninstall(UninstallSpec),
                   // added at WP-0.3 (contract-changes WP-0.3 item 12)
                   SnapshotPrefix(PrefixId), RollbackPrefix(PrefixId, String), DeletePrefix { prefix: PrefixId, keep_saves: bool },
                   CreateScratchPrefix { name: String, runtime: Option<ArtifactId> }, RemoveGame { game: GameId, delete_files: bool },
                   RunInstaller(UnixPath), SteamUninstall { appid: u32, delete_files: bool }, RepairExport(String),
                   // added at WP-1.1 (contract-changes WP-1.1 item 4): `artifacts verify --all`
                   VerifyAll }
pub enum JobState { Queued, Running { step: u16, of: u16, progress: Progress }, Succeeded,
                    Failed { error: CoreError, retryable: bool }, Cancelled, Interrupted { error: Option<CoreError> /* crash: None; ENOSPC: NoSpace with the numbers */ } }
pub enum SessionState { Warming, Starting, WaitingWindow, Running { game_mode: GameModeState }, Stopping, Exited { outcome: Outcome } }
pub enum Outcome { CleanExit { code: i32 }, Crash { code: i32, signature: Option<SignatureId> }, NoWindow, Hung,
                   StoppedByUser, LauncherHandoff, NeedsLauncher { launcher: String }, SteamNotReady, Orphaned }
pub enum GameModeState { NotEligible, Identified, Paused, On }
pub enum FocusState { Frontmost, UserActiveElsewhere, ScreenLocked, Cli }   // recorded in every outcome.json
```

**Cross-team types.** These are the interfaces that independent teams code against. The sketches below fix their shape. WP-0.2 writes each one in full, with a contract test, before M0 exits.

```rust
// plan inputs: everything plan() reads; hashing them gives PlanProvenance.inputs_hash
pub struct PlanInputs { pub kind: SessionKind, pub game: Option<GameView>, pub scan: Option<ApiProfile>,
    pub config: EffectiveConfig, pub catalog: CatalogView, pub installed: InstalledSet /* artifacts + InstalledRuntime facts */,
    pub prefix: Option<InstalledPrefix>, pub shim: Option<ShimRef> /* wtm-shim::ensure runs before plan() */,
    pub steam: Option<SteamPrefixView>, pub template_report: Option<ValidationReport>,
    pub host: HostFacts /* macOS build, Rosetta present, displays, UserSession, SigningIdentity */, pub learned: Option<LearnedWinner>,
    pub cursor: FallbackCursor /* attempts so far, from advance() */,
    pub options: LaunchOptions /* diagnostics, loaddll, bench_hud_log: per-launch escalations (§7.7); serialised only when set */ }
pub struct InstalledRuntime { pub spec: RuntimeSpec, pub root: UnixPath /* artifacts/runtimes/<name>-<sha8> */,
    pub loader: UnixPath, pub ntdll: UnixPath, pub wineserver: UnixPath, pub base_env: EnvSet /* lane quirks */,
    pub requires: ResolvedRequirements }
pub struct ResolvedRequirements(pub Vec<ResolvedRequirement>);
pub struct ResolvedRequirement { pub role: ReqRole, pub artifact: ArtifactId, pub path: UnixPath, pub extra_paths: Vec<UnixPath>,
    pub env: String, pub value: String, pub must_reach: Vec<String> }
pub enum PrefixOp {                                   // desired state; reconcile() applies only the difference
    Link(DllLink), Unlink(DllName),
    Registry { hive: Hive, key: String, value: String, data: Option<RegData> /* None = delete */ },
    File(FileEdit), Drive { letter: char, target: Option<UnixPath> /* None = remove */ }, UserDirs(UserDirPolicy),
    Redist(RedistStep), Seed(SeedFile) }
pub struct SeedFile { pub path: RelPath /* in pfx/, beside a link: drive_c/windows/syswow64/ddraw.ini */,
    pub template: UnixPath /* the artifact's own copy */, pub section: String, pub set: BTreeMap<String, String> }
    // A linked DLL's config file (`DllLinkSpec.config`; cnc-ddraw reads ddraw.ini beside its DLL): written while
    // absent, byte-identical to what the product last wrote there (the seed record pfx/.wintomac/seeds.toml: path →
    // sha256, kept across a dropped op), or, where the product never wrote and no seed of its path is applied, the
    // template itself (cnc-ddraw's own default; once the product wrote the file, the template is the user's stock
    // values, also after a drop and re-add); any other file is the user's and is never overwritten. A dropped seed
    // removes the file only while it still holds what the product last wrote. A prefix seeded before the record
    // adopts its applied seeds' renderings as what the product wrote. A record that cannot be read or saved never
    // stops the reconcile (a diagnostic); while it cannot be read, every file found is kept and none is removed.
pub struct RedistStep { pub id: String /* "vcrun2022-x64" */, pub exe: DosPath, pub args: Vec<String>,
    pub done_if: Vec<RegCheck>, pub deadline: Millis }
pub enum WineTool { Wineboot(WinebootMode), Reg(RegCmd), Winetricks(Vec<String>), Taskkill(String),
    Cmd(Vec<String>), Exe { program: DosPath, args: Vec<String> } }
pub struct PrefixHandle { pub id: PrefixId, pub pfx: UnixPath, pub env: PrefixEnv }   // issued only by a PrefixHost
pub struct ToolOutput { pub code: i32, pub log: UnixPath /* a file, never a pipe */, pub elapsed: Millis, pub timed_out: bool }
pub struct ProcessSpec { pub prefix: PrefixId, pub program: Program, pub extra_env: EnvSet /* merged onto PrefixEnv */,
    pub launch_model: LaunchModel, pub class: ProcClass /* Game | Steam | Tool */, pub qos: Qos, pub log: UnixPath,
    pub ready: ReadyProbe /* None | Window | LogLine(String) | Registry(RegCheck) */, pub ready_deadline: Millis }
pub struct StartedProcess { pub pid: i32, pub pgid: i32, pub start_time: u64, pub wineserver: ProcRef /* pid, start_time */, pub log: UnixPath }
pub struct SessionIo { pub dir: UnixPath /* sessions/<game>/<ts>/ */, pub events: Arc<dyn EventSink>, pub cancel: CancellationToken }
pub struct SteamNeeds { pub appid: u32, pub gate: bool /* wait for ActiveUser */, pub launch: SteamLaunch /* Direct | Applaunch */,
    pub cloud: CloudPolicy }
pub enum CloudPolicy { ViaApi, ViaApplaunch, NotSynced }   // §12.3; per-title default set from the M2 Cloud check
pub struct Deadlines { pub first_window: Millis /* 60 s */, pub early_exit: Millis /* 20 s */, pub exit_grace: Millis /* 10 s */,
    pub stop_graceful: Millis /* 5 s */, pub stop_term: Millis /* 3 s */, pub tool_default: Millis /* 120 s */ }
pub struct IconImage { pub width: u32, pub height: u32, pub rgba: Vec<u8> }        // wtm-pe → core → wtm-shim / wtm-export
pub struct DepotRequest { pub appid: u32, pub platform: Platform, pub arch: CpuArch, pub dest: UnixPath,
    pub dlc: Vec<u32>, pub language: String /* Steam UserConfig/language; default from the macOS locale */,
    pub branch: Option<String>, pub manifest_only: bool }
```

**Seam traits** (`seams.rs`). Each one has a fake in `wtm-testkit` from M0.

```rust
#[async_trait] pub trait RuntimeProvider { fn offers(&self, c: &Catalog) -> Vec<RuntimeSpec>;
    async fn provision(&self, s: &RuntimeSpec, cx: &JobCx) -> Result<InstalledRuntime, CoreError>; }
#[async_trait] pub trait WineExec { async fn run_tool(&self, p: &PrefixHandle, t: WineTool, deadline: Duration) -> Result<ToolOutput, CoreError>; }
// PrefixProcesses: the supervisor's PrefixHosts behind a model trait. wtm-steam starts and keeps the Steam client with
// spawn(); wtm-prefix and core services run tools through it. WineExec is the bounded subset that testkit's
// DirectWineExec implements before the supervisor lands.
#[async_trait] pub trait PrefixProcesses: WineExec {
    async fn ensure_server(&self, p: &PrefixId, linger: Linger) -> Result<PrefixHandle, CoreError>;
    async fn spawn(&self, s: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError>;   // long-lived
    async fn reg_import(&self, p: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError>;          // OnlineRegExe
    async fn stop(&self, p: &PrefixId, target: StopTarget, mode: StopMode) -> Result<(), CoreError>; }
#[async_trait] pub trait LaunchModelDriver { async fn start(&self, plan: &LaunchPlan, io: &SessionIo) -> Result<StartedProcess, CoreError>; }
#[async_trait] pub trait SteamAuth { async fn begin_qr(&self) -> Result<QrChallenge, CoreError>; async fn poll(&self, c: &QrChallenge) -> Result<AuthPoll, CoreError>;
    async fn access_token(&self, a: &SteamAccountRef) -> Result<Secret<String>, CoreError>; }
#[async_trait] pub trait LibraryProvider { async fn owned(&self, a: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError>; }
#[async_trait] pub trait SteamDownloader { fn caps(&self) -> DownloaderCaps; async fn install(&self, r: &DepotRequest, cx: &JobCx) -> Result<DepotResult, CoreError>; }
#[async_trait] pub trait SteamClientHost { async fn state(&self) -> SteamClientState; async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError>; }
pub trait SecretStore { fn put(&self, k: &SecretKey, v: &Secret<String>) -> Result<(), CoreError>;
    fn get(&self, k: &SecretKey) -> Result<Option<Secret<String>>, CoreError>; fn delete(&self, k: &SecretKey) -> Result<(), CoreError>; }
// SecretStore backends: Keychain (in-process) and KeyHelper (through wtm-keyhelper; dev builds, release if M6 shows it helps)
#[async_trait] pub trait CatalogSource { async fn latest(&self) -> Result<CatalogBlob, CoreError>; }
#[async_trait] pub trait UpdateSource { async fn latest(&self, ch: ReleaseChannel) -> Result<Option<ReleaseInfo>, CoreError>; }  // §24
#[async_trait] pub trait LinuxRunner { fn availability(&self) -> LinuxRunnerStatus; async fn launch(&self, r: &LinuxLaunch) -> Result<StartedProcess, CoreError>; }
pub trait EventSink: Send + Sync + 'static { fn emit(&self, e: CoreEvent); }
pub struct JobCx { pub cancel: CancellationToken, pub progress: ProgressSink, pub events: Arc<dyn EventSink> }
```

---

## 5. Disk layout and durable state (`wtm-store`)

**Data root `$DATA`:**
- production: `~/Library/Application Support/jmac` (`wiring::PRODUCTION_DIR`, the product's name since WP-4.5.10);
- debug builds: `$DEV/home`;
- integration tests: `$DEV/it/<run-id>`;
- `WINTOMAC_HOME` overrides all of these.

Everything that clones must sit on one APFS volume.

```
$DATA/
  config.toml                         user settings (schema N)
  state.sqlite                        index: library, jobs journal, sessions journal, learned results (WAL)
  artifacts/
    runtimes/<name>-<sha8>/           read-only tree + receipt.toml + tree.sha256   (never moved)
    renderers/<name>-<sha8>/          <name> is the catalog artifact name, which carries the version
    components/<name>-<sha8>/         SteamSetup, DepotDownloader, winetricks, test games
    imported/d3dmetal/<ver>-<sha8>/   the user's GPTK redist/ + License.rtf, unmodified
    derived/<transform>-<in8>/        builtin-marked DLLs, sik-deps (export use)
  downloads/<sha256>.part | .archive  resumable downloads; archives kept while referenced (reinstall cache)
  staging/<ulid>/                     extraction scratch; wiped at startup
  templates/tmpl-<rt8>-r<rev>/        settled template: pfx/ + wintomac-prefix.toml
  prefixes/<prefix-id>/               pfx/ + wintomac-prefix.toml + .snapshots/{<ts>,last-good}/
  shims/<slug>-<rt8>.app              hidden per-game launch bundles (+ .metadata_never_index)
  library/<slug>/                     non-Steam DRM-free installs
  steam/
    library/                          the default library letter (s:, §9.6), outside any prefix
      SteamLibrary/                   the folder the client registers: libraryfolder.vdf
        steamapps/                    common/<installdir>/, appmanifest_<id>.acf (`wtm_model::steamapps_on`)
    libraries.toml                    every library folder, including external volumes and adopted ones
    account.json                      the signed-in SteamID and public persona (no token, no login name)
    accounts/<acct8>/                 library.json (library cache); steamroom/depots/<depot>.json (last file list per depot, for delta removal; no secret); dd-home/ (0700, with `username` 0600) only while DepotDownloader is the downloader. `<acct8>` = first 8 hex digits of sha256(SteamID64 as text), `SteamId::acct8`, so no path shows the SteamID
    installs/<appid>.json             one install: downloader, branch, DLC, launch entry, pre-download scan, Cloud facts, dependencies stage, write mark
    store.json                        `GetItems` cache: platforms, Deck category, art URLs
    pics/<appid>.json                 PICS summary: oslist, branch buildids, `auto_cloud`
    pkgcache/<client-build>/          pinned Windows client packages, sha2-verified
  compat/                             protondb-<yyyymm>.json, protondb-live/ (ETag cache), anticheat-<yyyymm>.json
  games/<game-id>/overrides.toml      the game's stored user layer (`game_overrides_set`, WP-4.3); the id with `:` as `-` (games/steam-588430/)
  controllers/settings.json           per-pad knobs: { "schema": 1, "raw_hid": { "<vid>:<pid>": true } } (WP-4.5, §11.4 "Controllers")
  diag/bundles/<ts>.zip               `diag bundle` archives (an allowlist of files, redacted) and their pre-filled issue text (WP-4.4)
  diag/bench/<ts>/<case>.json         `bench run` per-run records (WP-4.4); the baselines live in the repo, bench/baselines/
  cache/art/by-hash/<sha256>.<ext>    each Steam picture once, by content
  cache/art/<store>-<id>/<kind>.<ext> a hard link per kind, what `wtm://art` reads (`urls.json` beside them)
  cache/gstreamer/<runtime-id>-<provider-sha8>/registry.x86_64.bin   GStreamer registry (`GST_REGISTRY`, §11.3), never `$HOME/.cache`
  locks/<resource>.lock               flock, shared by app, CLI and stubs (incl. steamapp-<id>.lock, §12.2; controllers-test.lock,
                                      the claim of a starting controller test, WP-4.5)
  bin/jmac                            a link to the app's binary (multi-call, §16.4; `services::system::CLI_LINK`), refreshed at app start, never from a translocated copy (linked exports
                                      use the CLI; Settings' optional `~/.local/bin` link points here, WP-4.5.2). No helper is copied here: only dev
                                      builds use `wtm-keyhelper`, from `$DEV/bin` (§12.1)
  logs/                               non-production roots only
~/Library/Logs/jmac/                  production: app.log*, crash/<ts>.log, sessions/<game>/<ts>/{plan.json, plan.planned,
                                      inputs.json, env.redacted, wine.log, wineserver.log, hud.csv, outcome.json,
                                      attempt.txt, play.txt, loop-stop, loop-done, game_mode.csv, gamepolicyd.log,
                                      gameoverlay_renderer.txt, controllers-test.json} (inputs.json: the `PlanInputs` the plan
                                      came from, verbatim, for `replay`; controllers-test.json: the knobs a controller test ran
                                      with, which marks the session as one, and `/controllers` reads Wine's view from the newest
                                      marked session (WP-4.5); the others: §7.7)
~/Library/Application Support/jmac-exports/<bundle-id>/   export prefix, logs, export-state.toml
                                      (survives "remove jmac data"; non-production: $DATA/../exports-state/)
~/Applications/jmac Games/            default export destination
```

**Rules:**
1. **Filesystem first.** `receipt.toml` and `wintomac-prefix.toml` make disk state self-describing. `wintomac doctor --reindex` rebuilds the index. Learned results and the journals may be lost without harm: the sweeper cleans up by `WINEPREFIX`.
   - **Learned results** live in `state.sqlite` (migration `0060`: `learned_results` keyed by build and `renderer_digest`, `learned_attention`, `learned_probes`, `learned_routes`). A read (`plan`, `game explain`, `game list`) opens the database without creating or migrating it, and plans as nothing learned when it cannot read it; one unreadable row is left out, never the table. A write is one `BEGIN IMMEDIATE` transaction for one game. The M3 `library/.index/<id>.route` files are read until `doctor --reindex` imports them (WP-4.1).
2. **Content-addressed names.** `<sha8>` is the first 8 hex digits of the archive sha256. A new build is a new directory.
3. **Commit markers.** A directory counts only once its marker file exists: `receipt.toml`, `wintomac-prefix.toml` or `export-state.toml`, always written last. Startup deletes unmarked leftovers.
4. **Locks.** `flock` on `locks/<resource>.lock` around every mutation of a prefix, an artifact, the Steam prefix or the Steam account.
5. **Refcounted GC.** An artifact is collectable only when no prefix, template, linked export or pending job references it.
6. **Schema versions everywhere.** Readers accept N and N−1. Migrations are tested with fixtures.
7. **Non-APFS volumes.** `$DATA` must be on APFS (onboarding refuses otherwise, §16.2). Where a copy target is not on `$DATA`'s volume (a standalone export to another disk), `clonefile` falls back to a copy, with a warning and a space check.
8. **Space preflight on every writing job** (Storage, below).
9. **The data root never moves in v1.** It is fixed at first run (the default path, or `WINTOMAC_HOME`). The Rosetta AOT cache, shims, `libraryfolders.vdf` and linked exports all hold absolute paths, so "data location" is not a setting. Large game files go to extra Steam library folders instead.
10. **Store trees are read-only** (CCR-0R.3-2, decided at M1 kickoff). A committed tree under `artifacts/` has no write bit anywhere (`a-w`): regular files `0444`, executables `0555`, directories `0555` (§8.1 step 7). `VerifyArtifact` treats a write bit as damage and repairs it.
    - It is what stops `wineboot -u` from writing Wine's builtin through a PrefixLink into the store [M WP-0R.3] (§9.2). File modes are not part of a code signature, so the imported D3DMetal stays an unmodified copy.
    - **Clones out of the store get normal modes back** before anything writes to them: the shim writer's loader clone (signed ad hoc in place, §11.2), standalone export bundles (signed inside-out, §15.2, §15.4) and `sik-deps` relocation (§8.2) run `chmod u+w` on what they clone. Export bundles end with ordinary modes, so the user can delete them like any app.
    - **Deleting a tree** (GC, Repair, artifact uninstall, "Uninstall wintomac", §8.5) first restores `u+w` on its directories.

**Storage** (Store team, WP-4.10):
- **Preflight.** Every writing job declares an estimate before it starts:
  - artifact: archive + 1.2 × unpacked;
  - Steam install or update: the depot manifest's size (or delta) + 10%;
  - clone or snapshot: 64 MB;
  - Steam client bootstrap: 2.5 GB;
  - standalone export to another volume: the full copy size.

  If free space minus the estimate falls below a 5 GB reserve, the job refuses with `ErrorKind::NoSpace`, showing both numbers. Free space is that of the target's volume (`preflight_at`), not only `$DATA`'s.
  - **Eviction before refusing.** When the target is on `$DATA`'s volume, kept archives are deleted least recently used first until the volume has gained the shortfall, then the preflight checks again. Only once the core has registered the compiled catalog's pins for the root (at its first store open): a pinned archive, or one whose artifact lock a job holds, is never evicted. The gain is measured after each deletion, and eviction stops at the first archive that freed less than half its size (a clone or a snapshot can hold its blocks). Each eviction is a `purge_log` row.
- **ENOSPC mid-job.** The step fails with `NoSpace` and the job becomes `Interrupted`, so it resumes once space is freed. If SQLite reports `SQLITE_FULL`, the core turns read-only and shows a banner. Read-only is per data root, for the whole process; while it lasts, at most every 10 s the store checks that the volume has the reserve free and SQLite takes a 64 KiB write, and then turns writable again (the banner goes with it), so "Resume" works without a restart. A storage purge only deletes, so it runs while read-only. A game that hits a full disk is classified from `wine.log` as `Crash{disk-full}`, never as a renderer failure (§10.5).
- **`/storage` view** (`storage_report`) shows the size of:
  - each game's files, prefix and snapshot divergence;
  - artifacts and kept archives;
  - shader caches and logs.

  Purge actions cover archives (kept 30 days, or until space is low), snapshots (except `last-good`), caches and logs.
- **Library folders.** `steam/libraries.toml` lists every Steam library folder. Any mounted volume works, because game files are never cloned. Only prefixes, templates, shims and artifacts must share `$DATA`'s APFS volume.
  - Ids are `default`, then `lf-<n>`. A folder holds the marker `.wintomac-library` with a random token that `libraries.toml` records; a folder is connected only when the token reads back, so another disk mounted under the same name is "not connected".
  - Letters follow the Steam prefix's order (`s`–`x`, then `e`–`r` without `i`, never `y:`). A folder keeps its letter while it is listed, so removing one shifts nothing, and a freed letter is the next one handed out.
  - Each folder gets its own drive letter in the Steam prefix (`S:`, `T:`, …) and its own `libraryfolders.vdf` entry.
  - DRM-free prefixes map `d:` to the install dir wherever it lives.
  - On a disconnected volume, a Steam game whose only copy is there behaves as in Steam (M4 decision 28, "Yes, like Steam"): it reads "Not installed" with a working Install, and its page names the drive that holds the copy ("A copy is on drive T:, which isn't connected. Connect it to play that copy, or install the game again."). Install puts it in another folder (`--library`, else the default one), repeats the recorded branch, language and DLC, and writes nothing to the folder that is away. `steam status` prints `app_<id>=absent` plus `away_<id>=<folder id>`; explain, plan and run answer `not_found`; verify and uninstall of the away copy stay `Conflict`. When the drive is back and no other copy was installed, the game reads installed again from it. With a second copy, the copy installed last (the folder the install record names) plays, and the other stays untouched as an extra copy (`extra_<id>=`), which the game page offers to delete after asking (`steam_uninstall_copy`, CLI `steam uninstall --library <id>`). Until merge 40ff6e3 (2026-11-22) such a game read "Unavailable: drive not connected".
- **Adopting existing installs.** `steam adopt <dir>` (job `SteamAdopt`, M4 WP-4.6) needs a signed-in account, checked before the folder is registered in place (`register_in_place`; nothing is copied). It adopts each acf title whose installed depots are a Windows build (PICS's depot platforms; a Steam for Mac or Linux library's copy is skipped and logged), keeping the acf's language, DLC (its depots' `dlcappid`s) and beta branch. A `common/<installdir>` with no acf is matched to an owned title by PICS's cached `installdir`, and its acf is written from PICS's public Windows depots (the account's language, no DLC). Each title gets an install record in the folder (steamroom owns its updates), then a `SteamVerify` of its own, which the adopt job waits for, so `wintomac steam adopt` does not exit while they run. Adopting the same folder again returns it with the same titles. The same works for a CrossOver/Whisky bottle's `steamapps`.
- **Backups and indexing.**
  - `tmutil addexclusion` (the sticky backup-exclude xattr; no root needed) excludes `steam/library*`, `artifacts`, `downloads`, `cache`, `shims`, `templates` and `staging`.
  - Prefixes, which hold the saves, stay in backups.
  - `.metadata_never_index` sits on the same roots.
  - Applied per data root at the core's start, once per root (the roots done are recorded in `meta`); a root made later is excluded at the next start.
- **iCloud Drive.** The `LinkedToHome{Documents}` opt-in warns when "Desktop & Documents" sync is on, because iCloud may evict saves (dataless files).

---

## 6. The catalog (`catalog/`, `wtm-catalog`)

- **Format.** Each TOML file is validated against the `wtm-model::catalog` types (`deny_unknown_fields`). `build.rs` in `wtm-catalog` compiles the files into the binary and fails the build on any error. `catalog_rev` is the date plus a counter (`YYYY-MM-DD.N`); it lives in `catalog/rev.toml` (`rev = "…"`), is bumped with every catalog change, and travels beside the files in `CatalogBlob`. `build.rs` refuses any other unexpected top-level entry in `catalog/`, so a misspelt file name fails the build (CCR-0.5-3).
- **Files and owners:**

  | File | Owner | Contents |
  |---|---|---|
  | `runtimes.toml` | Runtime team | lanes, quirks, requires, caps, layouts; `[defaults] drives`, the global default of `runtime.drives` (§9.4) |
  | `renderers.toml`, `selection.toml` | Graphics team | renderers and selection rules |
  | `signatures.toml` | Supervisor team | failure signatures |
  | `steam.toml` | Steam team | client pin, CEF flags, downloader default, DepotDownloader pin, `steam_prefix.drives`, Cloud defaults |
  | `launchers.toml` | Steam team | third-party launcher markers (files, PICS keys) and their UX text |
  | `redists.toml` | Compat team | known redistributables (`_CommonRedist` paths, `installscript.vdf` names) → silent args, registry checks, allowlist |
  | `components.toml` | Store team | SteamSetup, DepotDownloader, winetricks |
  | `testgames.toml` | Quality team | no-account E2E games |
  | `macos.toml` | Quality team | known-good and known-broken macOS builds per artifact |

- **Artifact rules.**
  - An artifact that is not in the catalog cannot be installed.
  - TOFU is allowed only when the catalog is authored, and it is recorded as `verification = "tofu"`. This covers DepotDownloader 3.4.0, SteamSetup, cnc-ddraw and DXVK-macOS 20230507, all verified twice in the spikes.
- **Seam.** `CatalogSource` is compiled in for v1. M6 adds a remote signed catalog (minisign, ed25519) with `stable` and `candidate` channels; an entry reaches `stable` only after the canaries pass on this Mac.

```toml
# catalog/runtimes.toml (excerpt)
[[runtime]]
id = "runtime/sikarugir-11.0_1"
lane = "cx"; flavor = { kind = "crossover-derived", cx = "26" }; translator = "rosetta2"; unix_arch = "x86_64"
min_macos = "15.0"
archive = { format = "tar.xz", size = 167322744,
            sha256 = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e",
            urls = ["https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz"],
            verification = "upstream-digest" }
layout = { root = "wswine.bundle", bin = "bin", loader = "lib/wine/x86_64-unix/wine",
           ntdll = "lib/wine/x86_64-unix/ntdll.so", wineserver = "bin/wineserver", lib_wine = "lib/wine" }
env = { SikarugirAppWine11 = "1", WINEARCH = "wow64" }
vulkan = { hosting = "loader", icd_required = true }
caps = { msync = true, cx_prepend_vars = ["DXMT","DXVK","D9VK","D3DMETAL","CNCD"], macdrv_functions = true,
         winebus = ["sdl2","iohid"], gl_core_requires_forward_compat = true, gstreamer = true,
         self_contained = false, wow64_wined3d_stable = true }
[[runtime.requires]]
role = "dylib-provider"; artifact = "runtime/gcenx-wine-devel-11.21"
subpath = "Wine Devel.app/Contents/Resources/wine/lib"
extra_subpaths = ["Wine Devel.app/Contents/Resources/wine/lib/GStreamer.framework/Libraries"]   # winegstreamer's libgst* [M WP-0R.2]
env = "DYLD_FALLBACK_LIBRARY_PATH"; append = ["/usr/lib"]; must_reach = ["wine", "wineserver"]
[runtime.provenance]
licence = "LGPL-2.1-or-later"; redistributable = false
source = { status = "missing", note = "built from Gcenx wine-private (S03); corresponding source not located (research 01 §8)" }
```

The other entries come from [spikes/INVENTORY.md](../spikes/INVENTORY.md) with its hashes:
- Gcenx 11.21: `9909b486…a0ce`, `wow64_wined3d_stable = false`.
- dappermint 4.8.1: `e8b23baf…57d7`, `min_macos = "26.0"`, `vulkan.hosting = "direct-moltenvk"`, no prepend vars.
- DXMT 0.80: `8f260e36…529d`.
- DXVK-macOS 1.10.3: repack-builtin `810b1e5c…6f00` and 20230507 `f67d99d0…a516`.
- MoltenVK 1.4.2: `f95765a6…024e`.
- WineMetalGL 3.9.0: `1c17a7f4…72513`.
- cnc-ddraw 7.1.0.0: `0b13ab89…b908`.
- The experimental VKD3D-Proton-MacOS 4.8 set, marked `tier = "experimental"`, `user_fetched = true`, `redistributable = false`.

---

## 7. Process and state model

### 7.1 Process tree

```
jmac.app (arm64; Tauri + tokio; Core)
 ├─ wineserver                one per active prefix, started by its PrefixHost (`-f -p<linger>`) with PrefixEnv;
 │                            stderr → wineserver.log (file); survives a wintomac exit
 ├─ shims/<slug>-<rt8>.app/Contents/MacOS/<slug>   (= runtime loader; DirectShim; own process group)
 │    └─ Wine helpers (services.exe, explorer.exe, winedevice.exe): LaunchServices BackgroundOnly [M S04]
 ├─ Steam client              steam.exe -silent in the Steam prefix, via the "Steam (Windows)" shim; on demand
 ├─ DepotDownloader           arm64 subprocess, fallback downloader only, HOME = steam/accounts/<acct8>/dd-home
 └─ in-process tasks          JobManager, SessionManager → PrefixHosts, package server (127.0.0.1, only while provisioning)
Exported .app ── LaunchServices ──► wintomac-stub ──► [prepare] ──► exec loader     (M1; not our child)
```

### 7.2 PrefixHost

- **Ownership.** One actor per prefix that has live processes (a tokio task with an mpsc mailbox), managed by the `SessionManager`. It is the **only** component that spawns into its prefix: `wineboot`, `reg`, winetricks, the Steam client, test apps and games. Everything therefore gets the same `PrefixEnv`, so the msync invariant holds by construction.
- **Mailbox:** `Ensure(server)`, `Warm(linger)`, `RunTool(tool, deadline)`, `Spawn(plan)`, `Stop(session, mode)`, `Reconcile(ops)`, `Shutdown`. Serialising them orders prefix mutations.
- **Explicit server start.** Before the first client, the host runs `<runtime>/bin/wineserver -f -p<linger>`. This gives us the server's pid and stderr, which shows the `msync: up and running.` banner [M S01 Q5]. `WINESERVER` is set explicitly in every env.
- **Linger:**
  - `-p3` for game prefixes;
  - `-p30` for a speculative warm (§11.5) and for the Steam prefix while its client runs.
- **Displays.** Wine's display state in a live wineserver does not follow a change of the macOS **main** display. A game started on such a server opens as a 1024x768 window and lists no monitors or resolutions [M 2026-11-28, Clair Obscur after the external monitor was unplugged; reproduced 2026-11-29 with a virtual display]. What was measured:
  - Removing the main display breaks the server, and so does attaching a display that becomes main. A display that is not main coming or going, and a mode change, are followed. Once the display the server started under is main again, the server is right again.
  - Nothing lighter than a new wineserver repairs it (tried: `ChangeDisplaySettingsEx`, a `WM_DISPLAYCHANGE` broadcast, a new `explorer`, removing the volatile `Control\Video` key). A new server in the same prefix is right at once.
  - **The rule** is one pure function, `wtm_supervisor::displays::displays_stale(at_start, seen, now)`: the main display's id differs from the one at the server's start. Modes, sizes and names are not in the topology, so a game that switches the mode never marks its own server. The history (`seen`) is recorded but not consulted, so a stricter rule is a change to that function alone.
  - **Where the rule departs from what was measured.** Wine is right only while the main display is the one its display state was *filled* with, at its first GUI query; nothing outside Wine tells when that was, so the server's start stands in for it (the reproduction named it the safe reference). Three known consequences, left until the attended check (ATTENDED_QUEUE row 76) says otherwise. (1) A server nobody asked about displays yet (a warm host alone) reads stale after a change although it would be right: about a second for a game's prefix. (2) A first main display that comes back under another display id reads stale; with a virtual display Wine was right again there, a real monitor is untested. (3) Not caught, and not tried: the main display changed before the state was filled, the state was filled under the other display, and the first one is main again before the next Play (a dock that drops and returns while Steam starts, or a launch the step had to leave on the old server). The server then reads fine and is probably wrong; `seen` holds what a rule for it would need.
  - **The baseline is read before the server is spawned** (the unplug of 2026-11-28 came 6.5 s into the Steam client's start-up). It is kept on the host's server and in `$DATA/journal/servers/<prefix>.json` (the server's pid and start time, the topology as display ids, the other topologies seen), for the processes that did not start the server: a CLI run, an app that adopts one. A record of another server is no record; it may be lost without harm.
  - **A server without a record** (started by a jmac before the record existed, or by Wine itself after the tracked one went) counts from its first sighting and is never taken for stale. A change in its own first seconds is then missed.
  - **A reader that cannot see the displays** (no window-server session, a session switched away, an empty list) reads "unknown", never "every display is gone", and unknown is treated as fine.
  - **The supervisor only records and reports** (`PrefixProcesses::server_displays`; the monitor also reads the topology every second while a server is tracked, for the history and one log line per change). It never ends a server for it.
  - **The sessions composer decides** (`sessions::displays`), before the Steam gate and the prefix step of every launch and before the prefix step of a warm. A prefix in use is left: a live session, a program running there that no session row shows, a launch in the Steam prefix's slot or on its way to it. The next launch or warm after that looks again; until then a second game started there runs on the old server.
    - *A game's own prefix* (and `run --exe`'s): the idle server is ended and the launch's or warm's next step starts a new one. About a second; nothing is said.
    - *The Steam prefix, at a Play only:* a signed-in idle client is stopped under the root's stop lock with the notice `steamRestartForDisplays`, and the unchanged gate starts it again (auto-login grace, sign-in handling and cancellation apply). Steam gets 45 s to quit by itself instead of 15 s, because the stop can come seconds after a game's exit while the client still uploads saves; the process's quit cuts that back. A server no client runs on is just ended. A client that is starting or waits for a login is never stopped. A change during the client's start-up inside the same Play is caught by one more round after the gate.
    - *A warm never restarts the Steam client:* a page view does not spend a sign-in attempt and half a minute. It logs that the next Play will. It runs the same step under the same stop lock, for two things: a stale server **no client runs on** (the client quit or was stopped as idle and its `-p30` server lingers) is ended before the warm's gate starts the client there, so the next Play has nothing to restart; and a warm that arrives while a client is being stopped (a display restart takes 15 to 45 s with the library in front of the user) waits for that stop, bounded like a launch's wait, instead of starting `steam.exe` into the server the stop is about to kill.
    - *What the user is not told.* Only the restart has a notice. A launch that had to leave a stale server (the prefix in use, another stop under way, a stop that failed after the notice had said "Restarting") says so in `app.log` alone, and the game may then open as a small window.
    - *One process.* The stop lock, the launches on their way and the launches past their step are per process. A CLI `run` of a Steam title while the app is between its own display step and its launch slot (or mid-restart) can stop the client too; the app's gate then starts it again, as after any stop from outside. The dependencies stage's stop has the same shape. A lock file on the Steam prefix's stop would order them; it was not added.
    - A CLI `run` that restarts a client it found running leaves the new one running, as it found it.
- **Model trait.** The supervisor exposes its hosts as `model::PrefixProcesses` (§4).
  - `wtm-steam` starts and keeps the client with `spawn(ProcessSpec { class: Steam, ready: Registry(ActiveUser != 0), .. })`.
  - `wtm-prefix` and the core services run `wineboot`, `reg` and redistributable installers through `run_tool`.
  - Neither crate depends on `wtm-supervisor`; the core injects the implementation.
- **Dev Wine lock.** `WINTOMAC_DEV_WINE_LOCK` names a lock path. The acceptance preamble and `cargo xtask it` set it to `$DEV/wine.lock`.
  - When it is set, the process takes that lock (protocol in §19, implemented once in `wtm_store::devlock` and shared with `xtask` and `wtm-testkit`) before its first wineserver starts. It honours `WINTOMAC_DEV_WINE_LOCK_HELD` (a parent `with-lock` or test case), and a fresh holder runs the R27 quiet check of §19 first.
  - It releases the lock only after the last host has drained and a leak sweep came back clean.
  - Release builds never set it.

### 7.3 Spawning (`wtm-sys::spawn`)

- Raw `posix_spawn` (Rust's `Command` cannot set QoS):
  - no QoS clamp for games: `posix_spawnattr_set_qos_class_np` only sets a clamp and accepts only utility, background and maintenance (user-interactive and user-initiated are `EINVAL`), and a child does not inherit the spawning thread's QoS, so an unclamped game starts at base priority 31 and its own threads choose their QoS [M WP-1.4]; tools and background work are clamped to utility or background (`Qos::Utility`/`Background`);
  - `POSIX_SPAWN_SETPGROUP`;
  - `POSIX_SPAWN_CLOEXEC_DEFAULT`;
  - `addchdir_np(cwd)`.
- **Environment:** `envp` is exactly `plan.env`.
- **Standard streams:** stdout and stderr are opened `O_APPEND` on `wine.log`, and stdin is `/dev/null`.
- **SIP guard.** `EnvSet` refuses to exec any path under `/bin`, `/sbin`, `/usr` (except `/usr/local`) or `/System` while `DYLD_*` keys are present [M S02 §2].
- **TCC attribution:** the responsible process is inherited by default (prompts name wintomac). `TccAttribution::Disclaim`, via the private `responsibility_spawnattrs_setdisclaim` resolved with `dlsym`, is an experimental setting measured in M6.

### 7.4 Launch sequence (DirectShim, the library default)

1. **Plan.** `wtm-plan::plan()` returns a `LaunchPlan`, and `plan.json` is written to the session dir.
2. **Journal.** Insert `Session { Starting }` into `state.sqlite` (`synchronous = FULL`) before spawning.
3. **Reconcile.** The core's prefix service (`prefix::ensure_for_launch`, WP-1.2) creates the plan's prefix from the runtime's ready template when it is missing, points `d:` at the directory the plan expects (refused while a live session runs in that prefix), and under the prefix lock applies `prefix_ops` idempotently (diffed against `applied` and the overlay manifest; registry ops offline while no server runs, otherwise through `PrefixProcesses::reg_import`; a dropped op is undone). It then attaches the prefix without starting its server, and the supervisor starts the plan with no op left. An unchanged plan does no Wine round trip.
4. **Steam gate** (if `plan.steam`; it runs before step 3, because the Steam prefix is the client host's): `SteamClientHost::ensure_ready()`. It starts the client with `-silent` and waits for `HKCU\Software\Valve\Steam\ActiveProcess` `ActiveUser != 0`. A client not ready within 60 s ends the launch as a session with outcome `SteamNotReady` (nothing spawned, `run` exits 4), and the user is asked to sign in ("Sign in to Steam", `steam client show`). An absent client is provisioned first (§12.2 step 9), and the gate allows for that: the 60 s is for a client that exists. No code path shows Valve's window by itself.
5. **Spawn** `<shim>/Contents/MacOS/<slug> <DOS exe> <args>` (§7.3).
6. **Record** the leader pid, pgid and wineserver pid, each with its start time from `proc_pidinfo`, so pid reuse cannot fool re-adoption.
7. **Watch:**
   - kqueue `EVFILT_PROC NOTE_EXIT` on the leader;
   - a 1 Hz `CGWindowListCopyWindowInfo` poll for an on-screen window owned by a game-class pid (owner pid and bounds need no Screen Recording grant [M S04]);
   - a kqueue `EVFILT_VNODE` tail of `wine.log` for `metal-HUD:` lines and failure signatures.
8. **Activate.** At the first window: `NSApp.yieldActivation(to:)`, then `NSRunningApplication(processIdentifier:).activate()` from the frontmost wintomac [I: checked in M1 from `frontmost-host`, without `open -b`]. A CLI or test process has no `NSApplication` to yield from. It records `focus=cli` in `outcome.json`. Tests that need a real hand-off run under `frontmost-host` (§19).
9. **Session end.** The session ends when the leader has exited and no **game-class** process remains in the prefix for 2 s, bounded by `exit_grace`. The class comes from the executable name in the argv (`KERN_PROCARGS2`), which Wine rewrites to the Windows command line, for example `C:\windows\system32\services.exe`. Membership in the prefix comes from the attribution of the §7.5 sweep, never from `WINEPREFIX`: for the game and every helper, `KERN_PROCARGS2` carries no environment, because the env strings are lost with the rewritten argv; only an explicitly started wineserver keeps its env [M WP-0R.1]. The classes:
   - system: wineserver, services, explorer, winedevice, plugplay, svchost, rpcss, conhost, plus the supervisor's and Wine's own tools (wineboot, winedbg, reg, taskkill, start), so a tool never holds a session open (WP-1.5);
   - steam: steam, steamwebhelper, steamservice, gameoverlayui;
   - game: everything else.

   This handles launcher hand-offs and the shared Steam prefix, where the server never exits. A live session of another wintomac process in the prefix is never followed as a hand-off.
10. **Outcome.** Classify the session (§7.7), write `outcome.json`, update the journal, feed the fallback cursor and the learned store, and drain. `elapsed_ms` is taken when the leader's exit is classified; step 9's 2 s quiet period, a hand-off and the drain come after it (T8 measures classification, not the drain). The CLI returns after the drain, so `doctor --leaks` right after `run` sees nothing lingering (WP-1.5).

### 7.5 Drain, stop and hygiene

- **Drain (game prefix).** After the last session: wait for the server to exit (linger + 5 s), else `wineserver -k`. Then **sweep**:
  1. `proc_listallpids`, then each pid's argv (`KERN_PROCARGS2`), executable (`proc_pidpath`) and cwd (`proc_pidinfo` `PROC_PIDVNODEPATHINFO`);
  2. select processes that belong to this prefix and that no live session claims (those whose executable lies under the runtime root, or that map its `ntdll.so`, are candidates that are only reported, below). A process belongs to the prefix when it has a pid recorded at spawn (with its start time), an executable inside one of the prefix's shim bundles, a cwd inside `<prefix>/` for a Wine process only (a Windows exe in the rewritten argv, a wineserver, or a mapped Wine image; the helpers run in `drive_c/windows[/system32]`, while a user's shell `cd`'d into `drive_c` is neither swept nor followed as a hand-off), a cwd equal to the prefix's server directory `/private/tmp/.wine-<uid>/server-<dev>-<inode>` (the wineserver), or a mapping of a file in that server directory (`tmpmap-*`: every client of a server maps them). `WINEPREFIX` cannot be read from a Wine client (step 9) [M WP-0R.1]. A process that only maps the runtime's `ntdll.so` (or is its wineserver) and is not attributed otherwise is **reported, not killed** (CC-0R1-3, decided by WP-1.5): with two prefixes on one runtime and a game whose cwd lay outside every prefix, the game mapped its own server's `tmpmap-*` and nothing of the other prefix [M WP-1.5, Sikarugir 11.0_1, `launch_two_prefixes_one_runtime_attribution_sik`];
  3. SIGTERM, then SIGKILL after 2 s;
  4. log a `LeakedProcess` event.
- **Server death (any prefix).** When a prefix's wineserver exits while its clients live (the §7.6 wineserver-death signature, or the server pid's `NOTE_EXIT` with sessions open), `wineserver -k` can no longer reach them, and they flood their logs with `server_register_wait` errors [M WP-0R.4]. The PrefixHost runs the sweep at once with SIGKILL, using the attribution of step 2 (cwd under `<prefix>/` or equal to its server directory; `lsof -a -d cwd` answered for every Wine process in WP-0R.4), then ends the affected sessions (CCR-0R.4-2).
- **Drain (Steam prefix).** A session's drain ends only the game-class processes it left, never the server or the Steam-class processes, also when another process started the client; a live session of another wintomac process in the prefix is left alone. The client is stopped after 10 min with no Steamworks session: `steam.exe -shutdown`, then `wineserver -k`. A client whose server lived across a change of the main display is not restarted at a session's end either: the next Play does it (§7.2 "Displays"). A game prefix's server ends with its last session anyway.
- **Stop ladder (user):**
  1. **Graceful:** `wine taskkill /im <exe>` (WM_CLOSE) through the host, 5 s.
  2. **Terminate:** SIGTERM to the game-class pids, 3 s [M S04: gone in < 1 s].
  3. **Kill:** `wineserver -k` (game prefixes only), then `killpg(SIGKILL)`, then sweep.

  Never send quit Apple Events.
- **App quit.** Settings ▸ "Stop games when wintomac quits" (on by default) stops the games, their ladders side by side (30 s); with it off they keep running and the next start re-adopts them (§7.6). Then the Steam client step runs (§12.2 step 12), and the whole quit is bounded by 120 s; see `interfaces/app.md` "Quit". The quit waits for no job: a job still running ends with the process, and the next start lists it as interrupted, for a Resume where it can be re-created.
- **Concurrency.** `max_gui_sessions = 1` by default (the Steam client does not count), across wintomac processes. A second Play asks "Stop X and start Y?": it fails `conflict` before anything is written, and `SessionEvent::ConcurrencyPrompt` carries the same facts. Advanced settings allow 2; the composer passes the setting to the supervisor at each Play.
- **WindowServer watch.** During canaries and benchmarks a watcher flags sustained `Clearing datagram buffer` floods and aborts the run. `doctor` reports floods from the last 10 minutes.

### 7.6 Crash handling and recovery

| Failure | Detection | Recovery |
|---|---|---|
| Game crash | `NOTE_EXIT` with a non-zero Windows exit code, taken from Wine's exception record in `wine.log` (the NTSTATUS), else the loader's status, which is the code's low byte (page fault → 5, `ExitProcess(7)` → 7, `cmd /c exit 3` → 3; `WINEDEBUG=+process` records no exit code on Sikarugir 11.0_1) [M WP-0R.2, WP-1.5]; signatures (`Unhandled page fault`, `Exception frame is not in stack limits`, `dxvk::DxvkError`, …) | `Crash{signature}`. On probation: advance the chain and relaunch with a toast. Otherwise: native notification "Relaunch / Try another renderer / Copy diagnostics" |
| No window | none by `first_window` (60 s; recipes may raise it) | `NoWindow`, stop ladder, renderer-class |
| wintomac crash mid-session | journal rows in `Starting`/`Running` at startup | pid alive and start time matches → re-adopt (kqueue works on non-children; logs are files). Else `Orphaned`, then sweep and `wineserver -k` if the prefix is unused (a live session of another wintomac process counts as use). In the Steam prefix closing the row drains only game-class processes |
| wintomac crash mid-job | journal job `Running` | `Interrupted` under its own id (a job's id is its journal row's); `subscribe` lists the row, and "Resume" re-creates the job from it, which keeps the id. Steps are idempotent, so it restarts from the last completed step (downloads resume from `.part`). A kind no service can re-create from its row is closed `Cancelled` |
| Power loss mid-install, clone or export | unmarked dirs, `staging/*`, temp bundles | deleted at startup; nothing unfinished was ever renamed into place |
| msync mismatch | impossible by construction; `err:sync:msync_init` stays in `signatures.toml` as a tripwire | — |
| Steam client crash | process exit, or `killing unresponsive browser` | one automatic restart with backoff, then the Steam card shows an error |
| wineserver dies under live clients [M WP-0R.4, 1 of 4 fresh Steam first runs on Sikarugir 11.0_1] | `signatures.toml` "wineserver died": `Assertion failed: (info->count), function enum_tcp_connections` (the server's last line), then `err:sync:server_register_wait Failed to send server register wait: 0x10000003` from every orphaned client | the orphan sweep (§7.5 "Server death"). The Steam client goes `broken` and gets the one restart of the row above (during provisioning: §12.2 step 9). A game session that dies this way is `Crash { wineserver-died }`, class `crash`, so the renderer chain never advances on it (WP-1.5, CCR-0R.4-2) |
| Disk full (ENOSPC) | write error in a job step; `SQLITE_FULL`; disk-full strings in `wine.log` | job → `Interrupted` with `NoSpace` and the numbers; core read-only banner on `SQLITE_FULL`; game → `Crash{disk-full}`, never a renderer advance |
| Data root too deep for Wine (CCR-3.6-5) | `kernel32.dll`'s path under the data root would pass Wine's 251 characters (`wtm_runtime::template::depth`) | `ensure_template` refuses by name before any Wine (`invalid_input`); `doctor`'s `data_root_depth` is `fail`, or `warn` when only the 55-character longest DLL name would not fit; no line when the root fits |
| Steam game files damaged (power loss mid-download, edits) | after an `Interrupted` Steam job; at startup after an unclean shutdown; two early exits with no renderer signature; on demand | `SteamVerify`: re-hash against the depot manifest and re-fetch only bad chunks |
| Prefix hive unreadable after power loss [I] | at every launch, each hive's header and final newline; in reconcile's offline edits, the full parse (`OfflineHive` parse error) | the launch fails `Integrity` with the offer in `detail`, as the command to run: "Restore last good" (§9.5), else the newest sound snapshot, else "Reset prefix (keep saves)" or what the prefix's kind can take; never repaired or deleted automatically |
| Steam prefix broken (client will not start or log on) | health state `broken` (§12.2 step 12) | `steam client repair` (re-run the pinned bootstrap over the prefix), then `rebuild` (fresh clone + one Valve login; game files untouched) |
| A game routed DRM-free needs Steam | DRM signatures (`SteamAPI_Init failed`, `[S_API FAIL]`, a `RestartAppIfNecessary` exit), checked **before** renderer rules (§10.5) | `SteamNotReady`; reroute to the Steam prefix (not when a recipe or the user sets `needs_steam_client = false`: the title stays, and since the planner runs it without the client on purpose its DRM lines are expected there and do not decide the outcome), and `MigrateSaves` runs and is waited for past the gate of the first launch there (a failed move is logged and the launch goes ahead: the old prefix keeps its saves); the renderer chain does not advance |
| Routing changes after a game update (DRM-free → Steamworks) | the post-update scan's `drm` differs | `MigrateSaves` from the old prefix; the old prefix is kept for 30 days |
| wintomac panics | panic hook in app and CLI writes `crash/<ts>.log` | the next start shows "jmac quit unexpectedly" with "Copy diagnostics" |
| WebView content process dies (blank window) | WKWebView termination callback [I: exposed through Tauri or a small `wtm-sys` delegate] | reload the window; the UI re-subscribes and rebuilds state from the snapshot |

### 7.7 Logs

- **Per session:** under `sessions/<game>/<ts>/`:
  - `plan.json`, with `inputs_hash`: the plan as planned (prefix ops included) when the core has put an empty `plan.planned` beside it, else the started plan (its ops cleared, because step 4 applied them; a session from before WP-4.2 or a failed rewrite). `replay` and `SessionView.native_feel` read only a marked `plan.json` (WP-4.2 R5);
  - `inputs.json`, the plan's `PlanInputs` verbatim, kept only when they hash to the plan's `inputs_hash` (A12);
  - the self-healing loop's markers (WP-4.2): `attempt.txt` (the attempt's 0-based index, which the supervisor puts into `outcome.json`'s `attempt`), `play.txt` (attempts past the first: the Play's id, the first attempt's session), and in the Play's dir `loop-stop` (another process asked the loop to stop) and `loop-done` (the loop has ended);
  - `game_mode.csv` (every Game Mode edge), `gamepolicyd.log` (gamepolicyd's log over the session, ≤ 1 MiB, shim sessions under 10 min that never read `on`) and, for Steam titles, `gameoverlay_renderer.txt` (Steam's overlay log, copied when written since the start);
  - `env.redacted`;
  - `wine.log`, capped at 50 MB, with `WINEDEBUG=-all` normally, `err+all,fixme-all` on probation, and `err+all,fixme-all,+coreaudio` (winecoreaudio's channel, kickoff WP-4.1 task 18; `+loaddll` appended on request) in diagnostics mode. The pinned winecoreaudio builds print no latency value on that channel, so whether it carries `audio_latency_ms` is for the Q8f rerun to decide;
  - `wineserver.log`;
  - `hud.csv`, from the `metal-HUD:` lines, for bench and diagnostics launches only: the Metal HUD logs its frames only with its visible overlay (WP-4.2 Q8a), and the planner turns both on only for those launches, never on plain play (rule R2, U6 decided 2026-11-09). The HUD writes each pair twice and cuts its lines anywhere in that stream, so the pairs of all lines are read as one stream (a line may start on the twin of the pair the last one ended on) and a frame number is written once; twins or one pair per frame is learned from the first-frame numbers (a line over which the counter steps fewer frames than it has pairs says twins for good; where it steps exactly a frame per pair, the lines' own NSLog clock decides: an interval sum at least 1.5 times the time from the previous line's stamp to the line's own says twins for good, at most 1.25 times one pair per frame, anything between nothing, and no usable clock leaves the counter's reading, decision 15 (a); one line held back, flushed at the end), and the interval percentiles come from a bounded 10 µs histogram (WP-1.5). It is capped at 16 MiB per session with one marker line (`--- wintomac: hud.csv capped at N bytes; …`); frames are still counted, and readers take rows through `wtm_supervisor::hud::csv_rows`, which skips the header and the marker (WP-4.2);
  - `outcome.json`.

  Keep the last 10 per game and 200 MB in total.
- **Every child log is capped,** not only a session's `wine.log`: each log file a PrefixHost opens for a child (sessions, tools, the Steam client) has a size cap. Orphaned clients of a dead wineserver wrote 16.9 GB in about 5 min [M WP-0R.4] (CCR-0R.4-2). Children write straight to an `O_APPEND` file (§7.3), and games keep running when wintomac quits, so the cap is a size watchdog with `ftruncate`: the head is kept, a marker line notes the bytes dropped, and the child's `O_APPEND` writes continue after it. A session's `wine.log` is cut by its own watcher right after each read; 50 MB for `wine.log`, 20 MB for every other child log (WP-1.5, CCR-0R.4-2).
- **App:** `app.log`, rolled daily, kept 7 days. The frontend console goes through `tauri-plugin-log`.
- **Crash logs:** `crash/`, last 20.
- **Exports:** `jmac-exports/<bundle-id>/logs/`, last 10 runs and at most 50 MB per export; the stub prunes before it writes.
- **UI tail:** `tail_session_log` streams a 2,000-line ring through a per-call `Channel<LogLine>`.

---

## 8. Runtime and renderer provisioning

### 8.1 Install transaction (job `InstallArtifact`)

| Step | Action | A crash here leaves |
|---|---|---|
| 1 reserve | Free space ≥ archive + 1.2 × unpacked; take the `Artifact` lock | nothing |
| 2 fetch | `downloads/<sha256>.part`, `Range` + `If-Range: <ETag>`, hash while streaming, URLs in order (upstream, then mirrors), retries with backoff | a resumable `.part` |
| 3 verify | Size and sha256 must equal the catalog; on mismatch, delete and try the next URL | `.archive` |
| 4 pre-scan | Reject absolute paths, `..`, links resolving outside the root, device files, setuid/setgid, and expansion > 1.5 × `unpacked_size` | `.archive` |
| 5 extract | Into `staging/<ulid>/`, modes masked to 0755/0644; packaged install scripts are never run | staging, wiped at start |
| 6 post-verify | Layout files exist; the Mach-O arch of the loader, wineserver and key `.so` files matches `unix_arch`; write `tree.sha256` | staging |
| 7 commit | `rename` into `artifacts/<kind>/<name>-<sha8>`, remove every write bit (files `0444`, executables and directories `0555`: §5 rule 10), write `receipt.toml` last | a complete artifact |
| 8 prepare | Runtimes: `BuildTemplate` (§9.1), which also pre-warms Rosetta for the final path | an artifact without a template; `ensure_template` redoes it |

- **Import from the spikes.** `wintomac artifacts import-local <dir>` adopts already-downloaded archives (the spikes' `$DEV/downloads/*`) through steps 3–8. It matches files by sha256, so development and tests never re-download.
- **Quarantine.** Our downloads carry no quarantine flag [M INVENTORY]. We never add or strip one.
- **Integrity.** `VerifyArtifact` re-hashes against `tree.sha256` and offers Repair (reinstall from the kept archive, else re-download).

### 8.2 v1 lanes and their quirks

| Runtime | Role | Launch facts |
|---|---|---|
| **Sikarugir 11.0_1** | CX primary; all games and the Steam prefix | `SikarugirAppWine11=1`; `WINEARCH=wow64` (every lane: a 32-bit program runs in the spawned process, §11.2 "32-bit programs"); `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:<its GStreamer.framework/Libraries>:/usr/lib` (reaches wine **and** wineserver); `GST_REGISTRY` under `cache/gstreamer/`; `VK_DRIVER_FILES=<MoltenVK 1.4.2 ICD>`; `WINEMSYNC=1`; renderers via `WINEDLLPATH_*`; GL routed to WineMetalGL |
| **Gcenx wine-devel 11.21** | dylib provider for Sikarugir; upstream lane for bisecting and recipe-selected DXVK titles | self-contained; sync `Server`; no 32-bit wined3d (12/26 crashes [M S01 Q6]); `VK_DRIVER_FILES` for MoltenVK 1.4.2 |
| **dappermint winecx-gptk 4.8.1** | CX fallback, macOS ≥ 26 only; recipe target for `cutscenes-mf-missing` (it has GStreamer + ffmpeg) | self-contained; msync; no prepend vars, so renderers use `PrefixLink`; D3DMetal via `RuntimeClone`; installed on demand |

- **Dylib provider.** In the library, Sikarugir uses the full Gcenx `lib/` (proven in the spikes; also needed as the upstream lane), plus its `lib/GStreamer.framework/Libraries` (`extra_subpaths`) for Media Foundation [M WP-0R.2].
- **Trimmed `sik-deps`.** A derived artifact made from the verified Gcenx archive, used only by standalone exports (M5): inotify, freetype + png/bz2/brotli/zlib, the gnutls stack, SDL2, the Vulkan loader, MacportsLegacySupport, MoltenVK 1.4.2 with its ICD, and GStreamer core with the plugins Media Foundation needs (at least `isomp4`, `asf`, `libav`, `playback`, `videoconvertscale`, `audioconvert`, `audioresample`). It excludes `libgstvulkan` and GStreamer's bundled MoltenVK 1.2.9, which a cold plugin scan otherwise loads into the game process (CCR-0R.2-1). It carries a per-file sha256 and is validated by the canary matrix.
- **GStreamer and Media Foundation on Sikarugir** [M WP-0R.2]: `mfplay` FAILs with the provider's `lib/` alone (S01 Q1 had seen no GStreamer mapped) and PASSes in both MF modes, MP4 and WMV, with its `GStreamer.framework/Libraries` added and `GST_REGISTRY` set. Through the product (WP-1.7, after WP-1.2's media pre-warm) both MF modes decode MP4 and WMV too (cold `reader_create_ms` 33–42 s, warm 0.07–0.4 s) [M WP-1.7], so `cutscenes-mf-missing` is **not a default**: it stays an escape hatch for codecs the provider's GStreamer lacks.
- **wine-mono and wine-gecko.** Sikarugir and Gcenx ship them unpacked in `share/wine/{mono,gecko}` [M: on disk]. The template disables `mscoree,mshtml` only during `wineboot -i`, then registers `mscoree` (§9.1 step 2). `mscoree` finds the shared install only through a DOS path, so a Scoped prefix (no `z:`) maps the runtime's `share/wine` read-only as `y:` (§9.4) [M WP-1.7: without it `nethello` crashes with "Wine Mono is not installed"]. The `nethello.exe` test app checks that a .NET program starts with no addon dialog [M WP-1.7: `PASS net` through the product, no new window].

### 8.3 Renderers

- **Same transaction.** Renderers install through the install transaction. Each catalog entry declares an `InstallStrategy` per lane-cap set and its PE flavours:
  - `builtin` = builtin-marked DLLs for `EnvPrepend`/`AddOnlyPath`;
  - `native` = unmarked DLLs for `PrefixLink`.
- **Derived artifacts** are deterministic transforms of verified inputs. Example: builtin-mark DXVK-macOS 20230507 `dxgi.dll`/`d3d9.dll` by writing the 17-byte `Wine builtin DLL` stamp at offset 0x40 [M S01 Q4]. The receipt records `(transform, version, input sha, output sha)`.
- **MoltenVK** is a renderer component. Every lane that has a Vulkan loader points `VK_DRIVER_FILES` at the pinned 1.4.2 ICD. The MoltenVK build is part of `artifact_set_hash`.
- **Onboarding set** ("Install the game engine", one job, ~490 MB): Sikarugir, Gcenx 11.21, MoltenVK 1.4.2, DXMT 0.80, DXVK-macOS 1.10.3 (both archives), WineMetalGL 3.9.0, cnc-ddraw 7.1.0.0 and Valve's `SteamSetup.exe` (2.4 MB, from Valve's CDN; the Steam client is built from it). Then the template and its canaries run. Components (SteamSetup) are best effort: Valve publishes no checksum and its CDN may be blocked, so a failed fetch is logged, the job goes on, the engine counts as ready without it, and the Steam client asks for `wintomac artifacts install` (a later onboarding retries it).

### 8.4 D3DMetal: guided import, never downloaded, never bundled

1. The user downloads `Evaluation_environment_for_Windows_games_<ver>.dmg` themselves; wintomac never scripts Apple's site.
2. wintomac finds it in `~/Downloads`, or the user picks it in the file dialog.
3. `hdiutil attach -readonly -nobrowse -noautoopen` into a temp mount.
4. `codesign --verify --strict -R '=anchor apple'` on `libd3dshared.dylib` and `D3DMetal.framework`. The leading `=` makes the argument a requirement literal; without it `codesign` reads a requirement *file* named `anchor apple` and fails on every input (CCR WP-1.3a item 2).
5. Validate the layout: `redist/lib/{external,wine}` intact, and the `.so` → `libd3dshared.dylib` symlinks preserved.
6. `ditto` into staging, then commit to `artifacts/imported/d3dmetal/<ver>-<sha8>/` with `License.rtf`, `Acknowledgements.rtf` and `Read Me.rtf`.
7. Detach.

- **Provenance:** `UserImported`, `redistributable = false`.
- **Validation:** the validator keys on structure, not on a version list, so a new layout gives a clear "unrecognised layout" error.
- **Activation (Sikarugir, env only):**
  - `WINEDLLPATH_D3DMETAL=<imp>/redist/lib/wine`;
  - `CX_APPLEGPTK_LIBD3DSHARED_PATH=<imp>/redist/lib/external/libd3dshared.dylib`;
  - `<imp>/redist/lib/external` prepended to `DYLD_FALLBACK_LIBRARY_PATH`;
  - `WINEESYNC=1`;
  - `d3d12,d3d12core,d3d11,d3d10,dxgi=b`.

  This is unverified [M S02 §11], so it is checked in the M2 supervised session.

### 8.5 Updates, pinning, rollback, uninstall

- **Pinned by default.** Each prefix is bound to one runtime build. A new catalog never changes what an existing game runs. A prefix is found by its role, never by the id today's route gives; a launch that names another prefix is refused (`conflict`), and a bound build that left the catalog or was re-pinned stays `conflict` until WP-6.3 task 3. The second game of a shared slug is the one exception to the role lookup, and so to the pinning ("Two games, one slug", below).
- **Two games, one slug.** Two library games of one slug share its `g-<slug>-<rt8>`. This happens with records an M3 build wrote, with a DRM-free Steam title installed after a local game of its name, and with a game added again under a new id after `game remove`, which keeps the prefix. The prefix's role names the first game. The other launches into it, and no launch refuses the sharing (Core, 2026-11-10; contract-changes "M4: WP-4.7" §5). `d:` follows the launching game, and a launch that would move it while the other game runs is refused (`conflict`). The second game is not found by role and is planned on the id today's route gives. A route change or a re-pin therefore gives it a prefix of its own and leaves its saves in the shared one. This is accepted for M4. The proposed fix, for WP-6.3 task 3, is a fallback to a prefix of the slug whose role names another game. A new local game never gets the slug of a game in the library: `game add` and `install-from` each pick a free one, and `install-from` also skips a slug that has a prefix on disk.
- **Migration.** `MigratePrefix`:
  1. take a snapshot;
  2. upgrade, either `InPlaceUpgrade` (`wineboot -u` under the new runtime) or `FreshWithUserData` (new template clone + `drive_c/users/*` + declared save paths; always used across translators);
  3. re-apply ops;
  4. run a canary probe;
  5. commit or roll back.
- **Per-game policy:** `pinned` (default) or `follow-lane` (migrates automatically after the new build passes canaries on this Mac).
- **The Steam prefix** migrates as a unit.
- **Uninstall:**
  - per artifact (refused while referenced; a preview lists what references it);
  - per game (prefix + shim + optional game files + acf); `game_remove` covers local games too;
  - **Uninstall wintomac** (`wintomac uninstall [--keep-games] [--keep-exports]`, Settings ▸ Uninstall…; owner WP-6.8):
    1. stop sessions and the Steam client;
    2. `lsregister -u` every shim;
    3. delete the Keychain items, `$DATA` (with `--keep-games`, everything except the Steam library folders), the logs and the crash logs;
    4. list the exports, and keep them unless the user asks otherwise.

    Afterwards `lsregister -dump` must show no `io.github.dsgallups.jmac.lib.*`. A user who only drags the app to the Trash gets the manual steps from the README (§24). Linked exports then say "jmac is not installed" instead of opening a `wintomac://` URL that nothing handles.

### 8.6 Licence obligations as data

- **v1 downloads come straight from upstream.** The user's machine fetches every artifact, so we are not a distributor.
- **Licence page and exports.** `provenance` drives the Licences and sources screen and the `Contents/Resources/Licenses/` folder in exports, and it forbids embedding `redistributable = false` artifacts in a *shareable* export (§15.6).
- **Mirroring.** A mirror URL may only be added to an artifact whose corresponding source is mirrored beside it. Today that is only Gcenx 11.21.

---

## 9. Prefix lifecycle (`wtm-prefix`)

### 9.1 Templates

One template per (runtime digest, template revision `r<rev>`). `BuildTemplate` runs:

1. `wineboot -i` through a scratch PrefixHost, with `mscoree,mshtml` disabled for speed during this step only (§8.2). The 180 s deadline applies to the steps that run Wine (1, 4 and 5).
2. Wait for the server to exit. Then, when the runtime ships `share/wine/mono`, register `mscoree` (`regsvr32 /s mscoree.dll`) with the runtime's own environment: that installs wine-mono's support package, the .NET and XNA setup keys. A failure is a warning. Template revision 3.
3. Apply the template profile (offline hive editor):
   - AeDebug `Auto=1` (Wine's default) and no debugger, in both registry views. Not `Auto=0`: with it, Wine's `start_debugger` shows a Yes/No "Exception raised … Do you wish to debug it?" box in any crashing process that has `user32` loaded, before any debugger and whatever `WINEDLLOVERRIDES` says, and the process waits for an answer. With `Auto=1` Wine starts `winedbg --auto` at once, `winedbg.exe=d` refuses it, and the process exits with its exception, which the supervisor classifies as a crash (§7.6). Unlike the `Hung` (Keep) the prompt led to, that crash goes through §10.5's advance rules: on probation an early or renderer-signature crash moves to the next renderer, and a CPU-class one retries with AVX. Template revision 4;
   - `winemenubuilder.exe` and `winedbg.exe` disabled in `HKCU\Software\Wine\DllOverrides` (the second also guards a Wine process started without wintomac's env);
   - Mac Driver `LeftOptionIsAlt=y`, `RightOptionIsAlt=y`;
   - user folders as real directories, in the profile `wineboot -i` made (§9.4);
   - `dosdevices` held to exactly `c:` and `z:` and mountmgr's letter types removed (§9.4 "Host volumes"; also right after step 1);
   - `profile_rev` recorded.
4. Run canaries in a throwaway clone: `hello64`, `hello32`, `d3d11tri` (DXMT), `d3d9tri32` (wined3d-GL, the D3D9 default since CCR-0R.2-2; its readback is the verdict) and `vktri32`, all windowed and off-screen where possible, under hard deadlines. wined3d-VK is not a template canary: its D3D8/D3D9 cases run in WP-1.7's matrix, so a vertex-shader FAIL there does not disable the fixed-function titles it draws.
5. Mark the template `ready` only if they pass, and store the `ValidationReport`. A failed renderer combo is disabled for that runtime.

Templates are never launched into directly.

**Revision bumps** (M4, WP-4.7; `wtm_prefix::profile`). A `TEMPLATE_REV` bump brings older prefixes up at their next launch: `ensure_for_launch` upgrades a prefix below it after attaching it, offline with no server, else through `reg_import` (the Steam prefix while its client runs). A value an applied op sets is left to the plan, and a value the prefix holds that the old revision never wrote is the user's (winecfg, `reg`) and is left too: a delta value is written only where the hive has none or still holds the old revision's value, and deleted only where it still holds it. r3's `regsvr32 mscoree` runs through the host when the runtime ships wine-mono and the key is missing. Reconcile restores a dropped op to the value of the prefix's **own** revision. `TEMPLATE_REV` is 4 at M4 (r4: AeDebug `Auto=1` and `winedbg.exe` disabled, above). A bump is a new template id, so each runtime's template is built again the next time one is needed (a new prefix, `template build`, onboarding); until then the planner has no canary results for that runtime, and the older revision's directory stays on disk.

**Data root depth** (CCR-3.6-5). Wine fails when a DLL's path passes 251 characters. `ensure_template` refuses a data root under which `kernel32.dll` would not fit, by name and before any Wine (`invalid_input`), and `doctor` reports it as `data_root_depth` (§7.6).

**Media pre-warm** (CCR-0R.2-1 item 4, decided at M1 kickoff). Without it a game's first Media Foundation video stalls for half a minute. After `BuildTemplate` marks the template `ready`, the same install job runs one `mfplay.exe` probe in a throwaway clone (windowed, off-screen, 120 s deadline, under the PrefixHost and the dev Wine lock).
- It builds the provider's GStreamer registry at `GST_REGISTRY` and Rosetta's code for the provider's GStreamer plugins: ~36 s cold, 1.1–1.3 s with Rosetta warm, < 0.2 s warm [M WP-0R.2].
- It is **not** part of `BuildTemplate`: it does not count against the template's time budget (WP-1.2's cold ≤ 45 s gate) and does not decide `ready`. A failure is logged as a warning and never un-readies the template.
- Both caches depend only on (runtime, provider), not on the template revision. The step is skipped while the registry file exists and re-runs at the next `ensure_template` when it is missing.

### 9.2 Game prefixes and reconcile

- **Create:** `clonefile(template)` (≈0.27 s), then `wintomac-prefix.toml` last.
  - No `wineboot`: `cp -c` preserves mtimes, so `.update-timestamp` stays valid [M S01 Q6].
- **Fixups:**
  - none for the same user and runtime path;
  - the 10–16 `Z:\<runtime>\` registry values are rewritten when the runtime path changes (exports, relocation);
  - if the macOS user differs from the template's, the template is rebuilt rather than patched.
- **Reconcile.** `prefix_ops` describe the *desired* state:
  - overlay links;
  - registry deltas (RetinaMode, LogPixels, modifier keys, recipe values);
  - file edits;
  - drive maps.

  The list is the whole desired state relative to the prefix's template, never a diff against what the prefix last applied (WP-3.9). `reconcile()` diffs against `applied` and `OverlayManifest`, applies only the differences, and undoes an applied op the list drops. So recipes never assume a clean prefix, and renderer switches are safe. On the default path (Sikarugir + `EnvPrepend` + unchanged settings) the op list is empty.
- **PrefixLink.** Native PEs are symlinked from the store into `system32`/`syswow64`, and Wine's originals move to `.wintomac/displaced/`. Every swap is recorded for exact revert, which leaves Wine's files byte-identical.
  - Only the unstamped `native` flavour is linked by default (§8.3). `wtm-prefix` refuses a builtin-stamped target unless neither the file nor its directory has a write bit, which every committed store tree satisfies (§5 rule 10). `wineboot -u` writes Wine's own builtin *through* a link whose target is stamped and writable, overwriting the store file; on a read-only target it fails harmlessly [M WP-0R.3]. An unstamped target is left alone either way [M WP-0R.3].
    - **WineMetalGL** links its builtin-stamped `winemetalgl.dll` into `system32`/`syswow64` beside the `opengl32.dll` forwarder [M S02 §10]; the read-only store makes that link allowed (CCR-0.5-2 with CCR-0R.3-2, decided at M1 kickoff). Placing a copy instead was rejected: it needs a second `OverlayManifest` entry kind with its own revert.
  - `wineboot -u` (`InPlaceUpgrade`, §8.5) keeps the links on Sikarugir when the target is unstamped or not writable [M WP-0R.3]. With a non-writable target it logs `err:setupapi:create_dest_file failed to create … (error=80)` once per linked DLL per pass; that line is expected and is not a failure signature (§10.5, `wtm-diag`).
  - Reconcile after `wineboot -u` compares each link **and its target's sha256** with `OverlayManifest`: a write-through leaves the link looking healthy.

### 9.3 Registry writers

- **`OfflineHive` (default).** A tested parser and writer for Wine's text hives. It edits `system.reg`, `user.reg` and `userdef.reg` under the prefix lock, only when the host confirms that no server is running (temp file + rename).
- **`OnlineRegExe`.** `wine reg import <file>` through `WineExec`, for when the server is up: the Steam prefix while its client runs, or a warmed game prefix.

### 9.4 User folders and drives

- **`UserDirPolicy::RealDirs` (default).** `drive_c/users/<user>/{Desktop,Documents,Downloads,Music,Pictures,Videos}` become real directories inside the prefix. This means no TCC prompts, no writes into the real `~/Documents`, and prefixes that survive a username change.
  - `<user>` is the **Windows** user: the Mac user on upstream Wine and Sikarugir, and `crossover` for every Mac user on winecx-gptk 4.8.1 (dappermint), which keeps CrossOver's portable bottles. The policy acts on the prefix's own profile (`wtm_prefix::userdirs::windows_user`: the Mac user's profile, else a known fixed name from `FIXED_USERS`; M4, WP-4.7). A template whose only profile is another Mac user's is still refused.
  - Per-game opt-in: "Keep saves in my Mac's Documents" (`LinkedToHome{Documents}`).
  - "Open saves folder" reveals the location in Finder.
- **`DrivePolicy::Scoped` (default for game prefixes):**
  - remove `dosdevices/z:`;
  - `d:` → the install root;
  - `y:` → the bound runtime's `share/wine` (wine-mono, wine-gecko; a committed store tree with no write bit), when the tree has one; `ensure_for_launch` maps it at every launch, so it follows the runtime the prefix is bound to after a migration (contract-changes "WP-1.7" item 32);
  - `i:` → the installer's folder, for that job only (`game install-from`, M4 WP-4.7): `settle_after_installer` drops it from the policy on **every** outcome, also when the server does not end or no host is wired. An install that left no program in `D:\` but added an uninstall entry or a program folder on `C:` is `conflict` naming that place and saying to choose `D:\Game`; its prefix is kept with what was installed. `D:` is the game's own folder `library/<slug>/`, and every known installer kind (Inno Setup, NSIS, MSI) is given the subfolder `D:\Game`, because Inno Setup refuses a drive's root unless its author set `AllowRootDirectory`; the exe is looked for in `D:\Game` first and then in `D:\` (installs made before 2026-11-22, and installers that ignore the folder). Only an install that changed nothing anywhere loses its prefix.

  The planner launches by DOS path (`D:\Game.exe`).
- **`DrivePolicy::Open`** (`z:` → `/`) for the Steam prefix **for now**, and for any recipe with `runtime.drives = "open"`. A plan that launches by `Z:\…` makes the prefix `Open`; its scoped letters stay mapped.
  - **Consequence.** Steamworks games, which are most Steam titles, can read the whole home folder. That includes `dd-home` while DepotDownloader is in use. §17 and the game page say so.
  - **Planned fix.** M3 (WP-3.3) runs the client and two Steamworks titles in a Scoped Steam prefix: exactly `c:`, one letter per library folder and `y:`, no `z:`. If they pass, `steam.toml` `steam_prefix.drives = "scoped"` flips the default.
  - **The Steam prefix's library letters** are `s:`…`x:`, then `e:`…`r:` without `i:`; never `c:`, `d:`, `i:`, `y:` or `z:`.
- **Host volumes** (contract-changes "M3 sitting: host volume letters"). At every wineserver start, Wine's mountmgr gives each mounted removable volume (a disk image, a USB stick, a CD) a drive letter. It takes the letter whose raw device link `<x>::` names the volume's device, whatever that letter's `<x>:` maps; otherwise it takes the lowest letter with neither `<x>:` nor `<x>::`. It also records the letter's type in HKLM `Software\Wine\Drives`. Left alone, a template built while a disk image is mounted keeps `d:`/`d::` → the image, so every clone loses its install root `d:` at its first Wine start, and a Scoped prefix gets the image as `e:`. Wine has no switch that turns this off safely (disabling mountmgr breaks drive enumeration and volume information). So wintomac holds `dosdevices` to the policy (`wtm_prefix::drives::normalise`):
  - the template keeps exactly `c:` and `z:`, after each Wine start of its build, and loses mountmgr's types;
  - a clone (create, reset) maps exactly its policy's letters;
  - a launch holds a Scoped prefix to its policy and its applied drive ops twice: in `ensure_for_launch` (which also removes the recorded types while no server runs, so a damaged prefix heals without a reset) and again right before the spawn, which undoes a pass of a server the shim's pre-warm started. Nothing orders it after the mountmgr of the server the spawn starts: there `d:` stays the install root because the hold left it mapped with no `d::`, which mountmgr's rules never take;
  - no letter wintomac maps ever keeps a `<x>::`, and a letter keeps one of its two links while it changes, so mountmgr never sees it free;
  - a Scoped prefix **reserves** every other letter `d:`–`z:` with a dangling `<x>::` → `/dev/null/wintomac-reserved`. mountmgr counts such a letter as taken, so a volume gets no letter in a Scoped prefix, also when it is mounted mid-session. Wine's drive code ignores a letter that has no `<x>:`.

  An `Open` prefix in use keeps the letters it does not own: `z:` reaches every volume anyway, and the Steam prefix's library letters sit beside `z:`. It holds no reservation, so a prefix that was Scoped gets volume letters again once it is `Open`. In a Scoped prefix the letters' types are wintomac's too: a type set in winecfg is removed at the next launch, and a recipe or config registry op on `Software\Wine\Drives` is the way to give a letter one. A mounted CD or ISO never appears in a Scoped prefix; a title with a CD check needs an explicit mapping (a later recipe key). The reservation relies on mountmgr's `add_drive` (upstream 11.0 to 11.21 and CrossOver 26 are the same) and is re-measured per runtime.
- **This is accident and privacy prevention, not isolation** (§17). If M3/M4 acceptance shows Scoped breaking too many titles, one catalog flag (`defaults.drives`, `[defaults]` in `runtimes.toml`) flips the global default: it is the `Global` layer of `runtime.drives`, so a recipe or a user layer that sets the key keeps it.

### 9.5 Snapshots

- **When.** An APFS clone goes into `.snapshots/<ts>` before:
  - a migration;
  - winetricks verbs;
  - a recipe revision that adds registry or file ops;
  - "Reset to recipe defaults".
- **Retention:** keep the last 3.
- **Last good.** After a game's first successful session (§10.5), and then at most weekly, the next launch in the prefix clones it into `.snapshots/last-good` (server down; outside the retention of 3; replaced atomically; a damaged prefix is never kept as good). Not the session's end: the server outlives the outcome by its linger, and `wintomac run` has gone by then. An unreadable hive or a broken prefix offers "Restore last good".
- **Rollback** swaps directories with `renamex_np(RENAME_SWAP)` under the prefix lock, with the server down.
- **"Reset prefix (keep saves)"** clones a fresh template and copies back `drive_c/users/<user>` plus the recipe's declared save paths, as a hidden snapshot swapped in through rollback, so the state before the reset is a snapshot that undoes it.
- **Save migration.** `MigrateSaves{from, to}` copies the same set between prefixes when a game's routing changes (§7.6), from one prefix's profile to the other's (each side's own Windows user, §9.4), so saves move between `users/<mac user>` and `users/crossover` in both directions.
- **IPC and CLI:** `snapshots_list`, `prefix_rollback`, `prefix_reset(keep_saves)`; `wintomac prefix snapshots|rollback|reset`.

### 9.6 The Steam prefix

- **Identity:** role `SteamClient{account}`, one per Steam account (v1: one account). The client is provisioned and signed in to in Valve's window before wintomac's QR sign-in may exist (§12.2 step 9), and the id never changes later (§5 rule 9): the prefix is found by its role, never by today's lane (§8.5). So v1's Steam prefix is `steam-local-<rt8>` (`PrefixId::steam_local`) and `account` is `None` until the user signs in to wintomac, then recorded; `steam-<acct8>-<rt8>` stays reserved for a multi-account build. It runs on the Steam lane (Sikarugir) with `sync = Msync`, `drives = Open` (until the M3 check, §9.4) plus one letter per library folder (`s:` → `$DATA/steam/library`, then `t:`, …, §9.4), and linger `-p30` while the client runs.
- **Launch alias (Sikarugir only).** The client is installed at `C:\Program Files (x86)\Steam` and always starts as `C:\Tools\Launcher.exe\steam.exe` (`wtm_model::STEAM_EXE_DOS`, the one constant for that path), through the symlink `drive_c/Tools/Launcher.exe` that `SteamFiles::ensure_alias` makes before every start, so no file of Valve's or of the runtime changes.
  - **Why.** Sikarugir 11.0_1's kernelbase appends ` --in-process-gpu` to what starts from a path holding `\Tools\Launcher.exe`, and Steam starts `steamwebhelper.exe` under its own root, so the webhelper gets the switch. Without it Valve's window stays black over a live page, on every CEF flag set tried and on wine-devel 11.21 as well [M M2 sitting 2026-11-04]. Likely mechanism [I]: the compositor runs in the GPU process and its GDI blits into the browser process's window are lost, because Wine's window surfaces are per-process.
  - **Sikarugir only.** winecx-gptk 4.8.1 and wine-devel 11.21 have neither string in kernelbase, so `[runtime.caps] webhelper_in_process_gpu` is declared for Sikarugir alone and the Steam lane requires it. `runtime_facts` checks both strings in both kernelbase builds of every runtime that declares it.
  - **It fails loudly.** `run_client` reads the live browser process's argv (the webhelper without `--type=`) and ends a run with the distinct failure `webhelper-without-in-process-gpu`, with no restart.
  - **Measured on a fresh provision.** All three bootstrap launches, the `Steam.exe` relaunch included, stayed under the alias, and the live webhelper had the switch [M core-m3-provision2, 2026-11-04]. Each relaunch passes its own switch on, so the client's command line collects copies, which is harmless.
  - **Limits.** Everything started under that root gets the switch, and the client registers the root as library 0, so games install to `S:` (below). `-applaunch` starts through the alias too and has not been measured with a logged-in client (`docs/ATTENDED_QUEUE.md` row 29). This is a workaround resting on a runtime quirk; a webhelper wrapper or a real runtime fix are the alternatives, to decide with the runtime work.
- **Runtime integrity.** Before each client start, the host fast-verifies the runtime's receipt: tree sizes and mtimes, plus the sha256 of the loader, `wineserver` and `ntdll.so`. Games in this prefix run as the user and could write there.
- **Who runs in it:** Steamworks and SteamStub games launch *into* it [V 03 §d; checked in M2].
- **Per-game settings:** RetinaMode, LogPixels and the modifier keys are global in the Mac Driver key but read once per process [M S04 §2.1]. They are applied per launch with `OnlineRegExe`, and launches into the Steam prefix are serialised until the game's first window (`launch-<prefix>.lock`, across wintomac processes).
- **The AppDefaults floor** (U8, research 09 §1 Layer 1 steps 1–3; M4 contracts C15). Per-exe `AppDefaults\<exe>` keys (`DllOverrides`, `Mac Driver`, `Direct3D`) give each title its renderer when Valve's Play starts it in the Steam prefix, without a process-wide override. **Every installed Steam title** in every connected library folder is handed over, not only the titles planned into the Steam prefix, because Play can start any of them (kickoff 11a, Core decision 2): the Steam service passes each title's plan keys (`keys_from_plan`) and `.exe` names to `app_defaults_replace` after a library refresh, an adopt and the client's provisioning, repair or rebuild, and to `app_defaults_set` after an install or update (and with `None` after an uninstall). A title whose plan fails (a damaged overrides file, a runtime that left) keeps the keys the floor has for it, with its `.exe` names refreshed (`app_defaults_replace`'s `keep`, `app_defaults_set_exes`), so a plan error never strips its renderer and Mac Driver keys; one the floor has no keys for gets none (WP-4.5 request 7). These write offline or through `reg_import`, best effort, and do nothing while there is no Steam prefix. Steam's own executables are pinned to `builtin` for every renderer DLL (`wtm_runtime::floor::renderer_dlls`) at the prefix's `create()`/`existing()` and at every Steam-prefix launch, and a pin wins. Two titles that want different keys for one file name get none and are reported; a title with no keys counts (it wants Wine's defaults for its names). The ledger `pfx/wintomac-appdefaults.toml` records each value's owner, so an uninstall deletes only its own values, and offline only the keys those deletions emptied are removed. The keys are not `PrefixOp`s, because reconcile would undo them whenever the next plan lacks them.
- **Disposable.** Game files live in `$DATA/steam/library`, so rebuilding the prefix costs a client bootstrap (~43 s [M]) and one Valve login, never a re-download. The client accepts a library folder outside its prefix, but asked for `S:\` it registered `S:\SteamLibrary` and made that folder [M M2 sitting 2026-11-04], so **the client's library is `S:\SteamLibrary`**. `s:` maps `$DATA/steam/library`, and `wtm_model::steamapps_on` is the one function that says where a letter keeps its `steamapps`: `$DATA/steam/library/SteamLibrary/steamapps`, which the planner names `S:\SteamLibrary\steamapps\…`. A game never installs to library 0, under the alias.
  - **Registered before every client start.** With the client stopped, `client::library::register` adds `S:\SteamLibrary` to the client's two `libraryfolders.vdf` and makes the folder's `libraryfolder.vdf`, with one `contentid`, as Add Drive left them [M read back from the sitting's files]. A client that lists the folder already gets no write. A signed-out client ran over the entry and kept it [M steam_client_provision_pin_sik]; that a signed-in client mounts a folder registered this way is ATTENDED_QUEUE row 35. Sitting 1's tree keeps its hand-made link from `steam/library/steamapps` to `SteamLibrary/steamapps`; nothing reads through it now.
  - `steam.library_location` stays `"shared"`; `"prefix"` is the fallback.

---

## 10. Backend auto-selection (`wtm-pe` + `wtm-plan`)

### 10.1 Scan

`ScanGame` runs `wtm-pe::scan()` in the background. It reads:
- the import **and** delay-import tables of the entry exe and of every DLL beside it (not other `.exe` files: a crash handler, launcher or setup tool is another program, and its imports are not the game's);
- `.rdata` DLL-name strings of the entry exe only (a DLL beside it, such as `UnityPlayer.dll`, names every API it might load);
- `Machine`;
- side files: `UnityPlayer.dll`, `*-Win64-Shipping.exe`, `D3D12/D3D12Core.dll`, `nvngx_dlss.dll`, `steam_api(64).dll`, a `.bind` section (SteamStub), EAC/BattlEye markers.

It also reads:
- third-party launcher markers from `catalog/launchers.toml` (EA app, Ubisoft Connect, Rockstar, Battle.net files and PICS launch entries) → `DrmKind::ThirdPartyLauncher`;
- `installscript.vdf` and `_CommonRedist/` → the redistributables the game expects (§12.2 step 6);
- anti-cheat markers, which give the kind (EAC, BattlEye, …). Whether that anti-cheat is kernel-level or Wine-enabled comes from the anti-cheat side-car or the recipe (§14).

The output is an `ApiProfile { apis, bitness, engine, drm, anticheat, launcher, redists, dlss }`, keyed by `BuildFingerprint`. A **pre-download** variant runs on the depot file list (a manifest-only pass) and the PICS launch config. So anti-cheat, Denuvo, launcher, redistributable and Steamworks status are known before a big download, and the Steamworks status of an acceptance title is checked rather than assumed.

### 10.2 Selection table (`catalog/selection.toml`), from S02 §13

| API | Default chain (Stable tier) | Experimental (opt-in, user-fetched, never auto) | Never |
|---|---|---|---|
| **D3D12 x64** | **D3DMetal** (if imported) → **Wine vkd3d** + MoltenVK 1.4.2 (FL 11_0, SM 6.0) → engine DX11 switch → D3D11 chain | VKD3D-Proton-MacOS 4.8 whole package on its MoltenVK fork | VKD3D-Proton with Wine's dxgi (crash) |
| **D3D12 x86** | Wine vkd3d + MoltenVK 1.4.2 → engine DX11 switch | — | D3DMetal (x64 only), VKD3D-Proton (no i386) |
| **D3D10/11 x64** | **DXMT 0.80** (FL 11_1) → DXVK-macOS 1.10.3 + MoltenVK 1.4.2 → D3DMetal (D3D11 only, if imported) | DXVK 3.1.1 on the fork | wined3d (FL 9_3), DXMT on upstream, DXVK 3.x on stock MoltenVK |
| **D3D10/11 x86** | **DXMT 0.80** → DXVK-macOS 1.10.3 (Gcenx x32 set) | DXVK 3.1.1 on the fork | wined3d; dappermint's bundled x32 DXVK |
| **D3D9 / 9Ex** (x64, x86, fixed-function) | **wined3d-GL** → wined3d-Vulkan (`WINE_D3D_CONFIG=renderer=vulkan`) + MoltenVK 1.4.2 [M WP-0R.2: vs_2_0 draws nothing on wined3d-VK, fixed-function draws; wined3d-GL draws both. GL first since CCR-0R.2-2; wined3d-GL draws through the OpenGL row's GL module (WineMetalGL, Metal-paced) [M WP-3.9], R30] | DXVK 3.1.1 d3d9 on the fork (d9vk is not seeded yet: CCR-0.5-1) | d9vk on stock MoltenVK |
| **D3D8, D3D≤7 3D** | wined3d-GL → wined3d-Vulkan [M WP-0R.2: fixed-function, pre-transformed and ps.1.1 draw on wined3d-VK, vs.1.1 draws nothing; wined3d-GL draws all. GL first since CCR-0R.2-2; wined3d-GL draws through the OpenGL row's GL module (WineMetalGL, Metal-paced) [M WP-3.9], R30] | — | — |
| **DirectDraw 2D** | cnc-ddraw 7.1.0.0 (`PrefixLink ddraw=n,b`) → wined3d-GL | — | — |
| **OpenGL (any version)** | **WineMetalGL 3.9.0** (GL 4.6, Metal-paced, HUD works) → Apple GL (≤ 4.1; on Sikarugir only legacy or forward-compatible contexts) | — | Apple GL > 4.1 |
| **Vulkan** | winevulkan + **MoltenVK 1.4.2** | MoltenVK fork 1.4.3 | MoltenVK 1.4.0 for x86; KosmicKrisp on x86_64 lanes |

- **Engine profiles** (`recipes/engines/{unreal4,unreal5,unity}.toml`) override the D3D12 row as: D3DMetal → **engine DX11 switch** (`-dx11`, `-force-d3d11`) **→ DXMT** → vkd3d. DXMT is a direct Metal path, and these engines ship a D3D11 renderer. The M4 Ghostrunner Demo benchmark (DX11+DXMT vs vkd3d) confirms or flips the profiles.
- **Several APIs in one game:** recipe first, then D3D12 if D3DMetal is ready, else the highest API with a Stable-tier renderer.

### 10.3 Lane routing (data)

1. Steamworks and SteamStub games run on the Steam prefix's lane (fixed).
2. Otherwise the first viable renderer decides; the default lane is `cx` (Sikarugir).
3. Excluded by data:
   - dappermint below macOS 26 (`min_macos`);
   - 32-bit wined3d on `upstream` (`wow64_wined3d_stable = false`);
   - any artifact whose `unix_arch` differs from the runtime's.
4. A recipe flag `cutscenes-mf-missing` moves a DRM-free game to dappermint on macOS 26+.

### 10.4 Precedence and filtering

- **Precedence:** user override > learned winner > recipe (with variants) > engine profile > table default, as in §14 and `Layer::rank`. Every value carries its `Layer`. A learned winner is a step of the chain that produced it, and its `LearnKey` holds the `recipe_rev`, so a new recipe revision outranks a winner learned under the old one (WP-0.2 item 2).
- **Filters.** `wtm-plan` then drops candidates that fail any of:
  - artifact installed or installable;
  - lane caps and `unix_arch`;
  - `min_macos`;
  - tier policy (experimental is off by default);
  - licence policy for the session kind (exports drop non-redistributable artifacts);
  - the template's `ValidationReport`;
  - a strategy rule for the lane (a `runtime-clone` rule counts as none, `no_strategy`, until the cloned-runtime artifact exists in WP-2.4).
- **Rejections.** Each dropped candidate becomes a `Rejection` that the UI shows under "Why this renderer?".

### 10.5 Self-healing fallback

- **Probation.** A launch is a probation session, logged at `err+all`, until the chosen renderer has won for this build (`LearnKey = (game, fingerprint, runtime digest, renderer id, vulkan driver id, recipe rev)`): it is not in `learned_ran`, which lists the renderers whose latest recorded verdict for the build is a win, and it is not the learned winner. A recorded failure never ends probation: the Play after a fallback whose good run was too short to count as a success starts on the failed renderer on probation again, and falls back again. A D3DMetal result belongs to the import it was learned on (`renderer_digest`).
- **Classification order.** Non-renderer causes are ruled out first:
  1. DRM signatures (`SteamAPI_Init failed`, `[S_API FAIL]`, a `RestartAppIfNecessary` exit) → `SteamNotReady` (§7.6);
  2. launcher hand-off markers → `LauncherHandoff` / `NeedsLauncher(name)`;
  3. disk-full strings → `Crash{disk-full}`.

  Only an outcome that matches none of these may advance the renderer chain. A DRM signature or launcher outcome is classified before the success rule, so it records no verdict however long a window lived.
- **Advance** on a renderer-class outcome:
  - exit within 20 s with a non-zero Windows exit code (§7.6: not the loader's exit status) or rc 3;
  - `NoWindow`;
  - a renderer signature from `signatures.toml` (`Failed to initialize DXVK`, `Device does not support required feature`, `D3D11CreateDevice … E_FAIL`, `D3DERR_NOTAVAILABLE`, DXMT device errors, `VK_ERROR_DEVICE_LOST`, `DXGI_ERROR_DEVICE_HUNG`);
  - or two consecutive crashes with the same signature.

  The planner relaunches with the next choice (at most 3 attempts) and shows a toast such as "DXMT failed to start; switched to DXVK".
- **Inputs of `advance()`.** The outcome alone cannot decide these rules: `advance` also takes the time from process start (`elapsed`, for "within 20 s"), the `FallbackCursor` of earlier attempts (for "two consecutive crashes" and the one AVX retry) and `catalog/signatures.toml` (a signature's class).
- **Success** = a window plus 120 s alive, counted from the first window when the record measured it (`first_window_ms`; a crash after that is still a win), or, after 30 s, a user stop or the game's own exit 0 (quitting from its menu), window or not. The win is recorded before `advance()` is asked: `record(Win)` writes the learned table, and a renderer that wins becomes the first step of later plans (`Layer::Learned`).
- **After probation** a crash never changes the renderer silently.
- **Exhausted chain** → "Needs attention", with the rejection list, logs and a diagnostics button. The planner never loops.
- **CPU fallback in the same loop:** an `EXCEPTION_ILLEGAL_INSTRUCTION` signature retries once with `ROSETTA_ADVERTISE_AVX=1`, and the result is recorded.

### 10.6 Canary probe

Before a game's first launch on a renderer this Mac has not validated, wintomac runs the matching test app (for example `d3d11tri.exe --frames 60 --width 320 --height 180`, 3–5 s, windowed) in a throwaway clone of the game's prefix. A failed probe skips to the next candidate without risking the game's state: it becomes a `validation_failed` rejection that names the probe. The same probes form the post-macOS-update check.

- **What a probe validates (`ProbeKey`):** the renderer step's own artifact set and the macOS build. Not the plan's `artifact_set_hash`: that covers every step of the chain, so a renderer rejected on one chain would come back on the next.
- A failed probe becomes a `validation_failed` rejection naming the probe (`probe-<app stem>-<renderer>`).
- The loop's probe runs only on a cold prefix, because `prefix::throwaway_clone` refuses a served one (`busy`; the launch then goes on without it). So the speculative warm leaves the server down while a probe is owed (§11.5 item 1), and a Play whose plan has come to owe a probe after a full warm (the chain reordered, `run --renderer`) first ends that warm's idle server: only a `-p30` server in the game's own prefix with no live session, never a `-p3` one (the dependencies stage's installers, a reconcile, a session). A Steam-prefix title probes only while no Steam client runs (a probe never ends the client), so with the default warm, which starts the client when its page opens, its first Play from the UI goes on without the probe.
- `--exe` runs do not probe. `canary --game <id> [--renderer R]` runs one game's probe on demand, whether or not a verdict exists (re-validation: the new verdict replaces the old). It runs in `prefix::throwaway_clone` of the game's prefix (so the game must have run once), ensured like a launch prefix (ops applied, attached) and discarded after; the session is journaled under `probe:<app stem>-<renderer>`, never the game.

---

## 11. Launch path and native feel

### 11.1 Targets (gates in MILESTONES)

| # | Target | Budget | Basis |
|---|---|---|---|
| T0 | Onboarding: "Install the game engine" from an empty data root (download ~490 MB, extract, template, canaries, shim pre-warm) | ≤ 3 min + download time (~40 s at 100 Mbit/s) | template ≤ 45 s cold (17 s cold `wineboot` + settle + 5 canaries [M S01 Q2]); measured in M3 |
| T1 | "Add game" to a ready prefix | ≤ 1 s | clone 0.27 s [M S01 Q6] |
| T2 | Play → Windows process running, warm server | ≤ 0.5 s | 0.35 s [M S01 Q2] |
| T3 | Play → Windows process running, cold server | ≤ 1.8 s | 1.46 s on Sikarugir [M S01 Q2] |
| T4 | Steady-state pacing, vsync on, over frames from Game Mode on + 1 s (≥ 600 frames) | HUD p50 = 1 refresh, p99 ≤ 2 refreshes | DXMT fullscreen 8.33/8.34 ms at 120 Hz [M S02 §12]. A run that includes the engage hitch shows p99 25 ms [M S04 §3.3]; the hitch is T5's |
| T5 | Game Mode | on ≤ 1 s after fullscreen + frontmost; one-off hitch ≤ 350 ms | 0.56 s; 312–319 ms [M S04 §1.5, §3.3] |
| T6 | Dock and Cmd-Tab identity | game title + icon, one Dock entry, bundle ID `io.github.dsgallups.jmac.lib.<slug>` (`wtm_shim::LIB_NAMESPACE`; `wintomac` before WP-4.5.10) | [M S04 §1.4] |
| T7 | Quit | Dock icon gone ≤ 1 s after the last game process; wineserver gone ≤ 5 s; 0 leaked processes | [M S04 §1.3]; DirectShim on Sikarugir with `-p3`: Dock gone 57–145 ms, wineserver gone 4.07–4.12 s, so only ~0.9 s of headroom [M WP-0R.1] |
| T8 | Crash | classified ≤ 4 s (start to the classification of the leader's exit, §7.4 step 10); never a hang | winedbg off: rc=5 in 3.2 s [M S01 Q6]; 1,023 ms through the supervisor (Wine 988 ms, supervisor 34 ms) [M WP-1.5] |
| T9 | Launcher overhead while a game runs | wintomac < 1% of one core | [I] |
| T10 | Idle Steam prefix | ≤ 2.3 GB, ≤ 6% of a core, auto-stop after 10 min | 2.2 GB, 4.6–6.9% [M S03 Q1] |
| T11 | Logins | 1 QR for library and DRM-free play; +1 Valve-UI login only at the first Steamworks launch | §12.1 |
| T12 | Audio | no underruns over 60 s of `audiotest.exe`; output latency logged per session; Bluetooth latency recorded, not gated | [I] research 06 §6 |

- **Unattended assertions:** T0–T3, T7 and T8. Their acceptance scripts compare `--json` fields and fail; they never just print a number.
- **Attended-lite:** T4, T5 and T6 need an unlocked screen and frontmost focus. They run in a time window the user approves, and every result records its `focus=` state (§19).

### 11.2 Per-game shim (`wtm-shim`)

```
$DATA/shims/<slug>-<rt8>.app/Contents/
  Info.plist     CFBundleIdentifier = io.github.dsgallups.jmac.lib.<slug>; CFBundleName = <title>
                 CFBundleDisplayName = <slug>-<rt8> (the file name); LSHasLocalizedDisplayName = true
                 CFBundleDevelopmentRegion = en
                 CFBundleExecutable = <slug>; LSApplicationCategoryType = public.app-category.games
                 LSSupportsGameMode = true; GCSupportsGameMode = true; NSHighResolutionCapable = true
                 GCSupportsControllerUserInteraction = true; LSMinimumSystemVersion = 15.0
                 NSMicrophoneUsageDescription, NSLocalNetworkUsageDescription; CFBundleIconFile = AppIcon
                 WintomacShim = { Schema, Kind, Runtime, RuntimeSha256, LoaderSha256, IconSha256, Title }
  PkgInfo        APPL????
  MacOS/<slug>   clonefile of <runtime>/lib/wine/x86_64-unix/wine     (the loader IS the executable)
  MacOS/ntdll.so symlink → <runtime>/lib/wine/x86_64-unix/ntdll.so     (how the loader finds its runtime)
  Resources/AppIcon.icns                                                (icon pipeline, §15.3)
  Resources/en.lproj/InfoPlist.strings  CFBundleDisplayName/CFBundleName = <title>   (the name macOS shows)
$DATA/shims/.metadata_never_index                                      (on the root: inside a bundle it would be sealed)
```

- **The name macOS shows.** Finder, the Dock and Cmd+Tab name a bundle by its file name unless it has a localized display name; `CFBundleName`/`CFBundleDisplayName` alone do not change that (M3 sitting, row 37: the switcher showed `fallout-shelter-67e29fb3`). So the title lives in `en.lproj/InfoPlist.strings` (`en` is the development region, the fallback for every language), and the unlocalized `CFBundleDisplayName` is the file name: LaunchServices ignores the localized name of a bundle whose file name differs from it. The path stays the unique, stable `<slug>-<rt8>.app`. Marker schema 2; a schema 1 shim is rebuilt in place (same path and bundle id, a new cdhash, registered again) [M fix/m3-shim-identity].
- **32-bit programs.** Every runtime is a new-WoW64-only build (an x86_64 loader, no `i386-unix`). Unless `WINEARCH=wow64`, ntdll's first process re-launches a 32-bit program as `start.exe /exec <exe>`: the game then runs in a child that Wine double-forks and execs from `<runtime>/lib/wine/x86_64-unix/wine` (the loader next to the real `ntdll.so`), outside the shim, so the Dock and Cmd+Tab say "wine", Game Mode does not attribute it, and the shim's pid only waits in `start.exe` (row 37: Spooky's, Alien Swarm; the Steam client's 32-bit `steam.exe` too). With the lane quirk `WINEARCH=wow64` the shim's own process runs the 32-bit program (in-process WoW64), as it runs a 64-bit one. Its children still run as bundle-less `wine` processes: a launcher that hands off to a second exe, or `steamwebhelper`, loses the identity (no fix without a runtime patch).

- **Marker.** `ensure` keeps an existing bundle only while its `WintomacShim` marker (schema, kind, runtime id and sha256, loader sha256, icon hash, title) matches; the marker is sealed by the signature. A changed title or icon is reported as drift and rebuilt only on request (a new cdhash) [M WP-1.4].
- **Sign and register.** Give the loader clone `u+w` (it comes from a read-only store tree, §5 rule 10), sign ad hoc inside-out (the executable with `--identifier <bundle id>` first, so its own identifier is the bundle id and a rebuild that does not change content keeps the cdhash, then the bundle), then `lsregister -f`. Verify with `codesign --verify`, not `--strict`: the absolute `ntdll.so` link points out of the bundle, which `--strict` rejects, while identity is unaffected and shims are never quarantined [M WP-0R.1]. Registration is needed so the first direct spawn is identified [M S04 §1.4]. Then pre-warm with one `cmd /c exit` through the shim, which absorbs the AOT cost for the new loader path at install time instead of at Play.
- **Stability.** A shim's bundle ID and cdhash stay stable, and with them the TCC grants and (likely) the Metal shader cache [I], so a shim is rebuilt only for a reason on this list. Each rebuild in place is a new cdhash: TCC asks again once, the pre-warm runs again, and the shader cache may start cold.
  - **A new runtime digest** is a new `<rt8>`, hence a new bundle (not a rebuild in place), because the loader must match `ntdll.so`.
  - **The placeholder icon** is replaced by the game's real icon once, when the program has one (T6).
  - **A new bundle layout** (`SHIM_SCHEMA`) rebuilds every shim once, in place, on its next `ensure`. Schema 2 (the localized display name, [M fix/m3-shim-identity]) is the first.
  - **Damage** is repaired: a bundle that fails the keep check (a missing file, a stale display name or strings table, a bad signature).
  - **A changed title or icon** is drift, rebuilt only on request.
  - A rebuild for any of these keeps the game's icon (`wants_icon` answers whether `ensure` will build), so it never costs a second rebuild for the icon.
- **One shim per (game, runtime).** Steamworks games get a shim pointing at the Steam prefix's runtime.
- **The Steam client** runs through a non-game shim, `…wintomac.lib.steam-client` ("Steam (Windows)"), so the Dock never says "wine". It carries no `LSApplicationCategoryType` and no Game Mode keys.
- **Icon.** Without a game icon a deterministic placeholder (a rounded square coloured from the slug) is used until WP-5.4's composite (§15.3).
- **Verify on Sikarugir.** The model is verified on dappermint [M S04]. Its verification on Sikarugir's loader is the **first risk check**: M0-R on spike tooling, then regression through the product in M1. Fallbacks: `SpawnEmbedded` (stub spawns the bundle loader), then a plain spawn (playable, no Game Mode).

### 11.3 Environment (`wtm-plan::env`, built from nothing)

```text
HOME USER LOGNAME TMPDIR            from the user session
LANG, LC_ALL                        user locale mapped to UTF-8 (fallback en_US.UTF-8)
PATH                                <runtime>/bin:/usr/bin:/bin:/usr/sbin:/sbin
WINEPREFIX, WINESERVER              prefix pfx path; <runtime>/bin/wineserver
WINEDEBUG                           -all   (probation: err+all,fixme-all; diagnostics: err+all,fixme-all,+coreaudio[,+loaddll])
WINEDLLOVERRIDES                    winemenubuilder.exe=d;winedbg.exe=d;<renderer>;<recipe>
WINEMSYNC=1                         Msync prefixes (server and every client)
WINEESYNC=1                         only when D3DMetal is the renderer
SikarugirAppWine11=1                lane quirk
WINEARCH=wow64                      lane quirk (every lane): a 32-bit program runs in the spawned process (§11.2)
DYLD_FALLBACK_LIBRARY_PATH          [<d3dmetal>/redist/lib/external:]<provider lib>[:<provider extra_subpaths>]:/usr/lib
GST_REGISTRY                        cache/gstreamer/<runtime-id>-<provider-sha8>/registry.x86_64.bin (provider carries GStreamer)
VK_DRIVER_FILES                     artifacts/renderers/moltenvk-1.4.2-f95765a6/…/MoltenVK_icd.json
WINEDLLPATH_DXMT|_DXVK|_D9VK|_D3DMETAL|_CNCD   renderer dir (EnvPrepend)
WINEDLLPATH                         add-only dirs (winemetalgl)
WINE_D3D_CONFIG=renderer=vulkan     wined3d-VK
CX_APPLEGPTK_LIBD3DSHARED_PATH      D3DMetal
DXMT_* / DXVK_* / D3DM_*            frame cap, MetalFX, config path (recipe/user)
DXVK_STATE_CACHE_PATH               prefixes/<id>/cache/dxvk
MTL_HUD_ENABLED, MTL_HUD_LOG_ENABLED   overlay on, bench, or diagnostics
SteamAppId, SteamGameId             Steam titles in the Steam prefix; Steamworks titles run without the client
ROSETTA_ADVERTISE_AVX=1             recipe or learned
```

### 11.4 Display, pacing, input, controllers

| Area | Default | Per-game knob | Mechanism |
|---|---|---|---|
| Fullscreen | Wine's level-raised borderless window (layer 27), which gets FullScreenGrant and Game Mode like a Space [M S04 §1.2, §3.3] | "Capture display" (experimental; measured in M4) | `CaptureDisplaysForFullscreen` |
| Retina | off (built-in panel seen as 1728x1117) | "Sharp (Retina)" | `RetinaMode=y` + `LogPixels=192` in `reg_delta` [M S04 §2.1] |
| Upscaling | off | "MetalFX upscale" (DXMT), "DLSS → MetalFX" (D3DMetal) | `DXMT_METALFX_SPATIAL_SWAPCHAIN=1`; `D3DM_ENABLE_METALFX=1` |
| Frame cap | none; vsync paces at the real rate (120 ProMotion, 165 external) [M S04 §3.1]. wined3d-GL (Apple GL does not pace, R30) draws through the OpenGL row's GL module, WineMetalGL, paced to one refresh interval (p50 8.33 ms at 120 Hz) [M WP-3.9]; `graphics.frame_cap` in `game explain` names the pacing | cap (`graphics.max_fps`) = the largest divisor of the main display's refresh rate not above the value; a recipe/user `graphics.opengl` chain starting with `apple-gl` opts wined3d-GL out of WineMetalGL (uncapped) | DXMT `DXMT_CONFIG=d3d11.preferredMaxFrameRate=<n>` [I], DXVK-macOS 1.10.3 `DXVK_FRAME_RATE` [I] (it has no `DXVK_CONFIG`), DXVK 3.x `DXVK_CONFIG=dxgi.maxFrameRate=<n>;d3d9.maxFrameRate=<n>` [I], `D3DM_MAX_FPS` [I] (option names from the pinned DLLs' strings; attended row 49 measures them, R8); wined3d-GL: WineMetalGL's `PrefixLink` links, `opengl32=n` and `WINEDLLPATH` in the plan (`wtm-plan.md` "Frame cap (R30)") |
| Modifier keys | Option → Alt on (both sides); Command untouched | "Command acts as Ctrl" | `Left/RightOptionIsAlt`, `Left/RightCommandIsCtrl` |
| Mouse | Wine confinement clipping | `UseConfinementCursorClipping` and raw-input recipe knobs from M4 [I] | first-run tip on pointer acceleration; relative-mode and Retina-delta checks in M2 (`inputtest --mouse`); a `GCMouse` raw-input patch arrives with the self-built lane (M7) |
| Audio | winecoreaudio defaults (period = device buffer size) | recipe `audio.period_ms` [I] | `audiotest.exe` measures latency and underruns; diagnostics mode turns on winecoreaudio's `coreaudio` channel (research 06 §6), whose pinned builds print no latency value, so `audio_latency_ms` stays unset until the Q8f rerun decides its source; Game Mode's Bluetooth boost applies |
| Display-mode changes | Wine sets the real display mode (`CGDisplaySetDisplayMode`) and restores it on deactivate | "Keep desktop resolution" [I] (Mac Driver option or the M7 patch, per the M4 experiment) | M4 measures 640x480 and 1080p requests on the built-in and external panels |
| HDR | off | "HDR" (DXMT EDR on the XDR panel; D3DMetal HDR) | M4 experiment; DXMT supports HDR/EDR (research 02) |
| Notch / safe area | the fullscreen window covers the whole panel, notch included | "Avoid the notch" [I] | M4 experiment on the built-in panel |
| Controllers | SDL2 + IOHID winebus (Sikarugir); Steam Input off in the Wine client, turned off before every Wine Steam client start (C3) | per HID model "Use raw HID" (DualSense extras): `Hidraw` (DWORD 1 raw HID through IOHID, 0 SDL) under winebus' `Devices\<vid>/<pid>` [M WP-4.5] | winebus `Enable SDL`, `Map Controllers`; the knob is written at `HKLM\System\ControlSet001\Services\winebus` (winebus reads it through the `CurrentControlSet` link; the offline hive editor follows no link, so a key goes at the control set Wine keeps), in every Windows plan's `prefix_ops` (C1; the default path stays empty without a knob, §11.5 rule 3); it reaches a pad when that prefix's server restarts or the pad is plugged in again; a damaged or newer `controllers/settings.json` makes plans carry no knob |
| Sync | msync | "Compatibility sync" (server) = new prefix | prefix property |
| HUD | off | "Performance overlay" | `MTL_HUD_*`; stats from `hud.csv` |

### 11.5 Fast launch

1. **Speculative warm.** While a game's detail page is visible, its host starts the wineserver with `-p30` and the exact env, and runs one Windows client: the first client of a new server starts the prefix's system processes, about 1.1 s of a Play, and they stay up as long as the server lingers. Play then costs ~0.2 s to process start (T2). An unused server exits by itself; a session's drain `wineserver -k`s a warm server at once (T7) instead of waiting out its linger. While the game's plan still owes a canary probe (§10.6), the warm readies the prefix only and leaves the server down (no pre-warm, no client), because the first Play's probe clones the prefix and a clone refuses a served one; that Play starts cold (T3), once per probe key, and later warms are full ones. A Play whose plan owes a probe the warm's plan did not ends the warm's idle server before the probe, at the same cost.
2. **Clone, not boot,** for new prefixes (T1).
3. **No pre-launch Wine round trips** on the default path (empty `prefix_ops`).
4. **Steam titles.** The Steam client host starts the client in the background when a Steamworks game's page opens. Not while the UI knows the client waits for the user's sign-in (`clientState` is `needsLogin`): that start is `-silent`, Valve's sign-in window shows anyway, and the start stops the client again, so the app asks for no warm of a game that needs the client then (`app/src/lib/warm.ts`; M4.5, 2026-11-29). The limit of this: the UI holds `needsLogin` from provisioning's event or a status read that caught the window, not from a `-silent` start that ended at it; a signed-out client that is stopped reads `stopped` (after the app starts again, or after a Steam-page action re-read the status), and a warm then still starts one `-silent` client whose window shows and goes, at most once a minute per game. A click on "Sign In to Steam" during it waits for that start and gets its own window (§12.2 step 12). A Play is not held back, and still ends "Steam is not ready" with one such start. A warm of a game's own prefix first ends an idle server that lived across a change of the main display; it never restarts the Steam client for that, and in the Steam prefix ends such a server only when no client runs on it (§7.2 "Displays").
5. **Shader caches** are kept per prefix (DXVK) and per stable shim bundle ID (Metal, DXMT, D3DMetal). The UI says "first launch may stutter while shaders compile" until a session has run 120 s.

### 11.6 Activation and Game Mode

- **Activation hand-off** as in §7.4 step 8. If activation still fails, a non-modal note says "Click <Game> in the Dock".
- **Game Mode state** for the UI chip and diagnostics comes from the `com.apple.system.game_mode_status_changed` notify key plus "the game pid owns the frontmost fullscreen window": on / paused (not frontmost or not fullscreen) / not eligible.
- **The ~0.3 s engage hitch** is accepted and documented. M4 measures whether activating before the first frame removes it.

---

## 12. Steam, end to end (`wtm-steam`)

### 12.1 Login budget

| # | What | When | Persisted as |
|---|---|---|---|
| 1 | QR scan in jmac's UI with the Steam Mobile app | first sign-in | refresh token (`platform_type=1`), Keychain item `io.github.dsgallups.jmac.steam` (`SecretKey::STEAM_SERVICE`, since WP-4.5.10) / account = SteamID (non-production roots: `io.github.dsgallups.wintomac.steam.dev-<sha8 of $DATA>`, built on `SecretKey::DEV_STEAM_SERVICE_BASE`, which the rename left byte for byte as it was; `<sha8>` is the first 8 hex digits of sha256 of the data root path's bytes, so a scratch root's sign-out or uninstall never touches the dev token; `steam status` prints `keychain_service=`). The login name, which a CM logon sends with the refresh token, is a second secret item beside it (account `<SteamID64>.login`), written by the same code and deleted with it. Item labels: a release build's in-process store writes "jmac Steam sign-in" (`ITEM_LABEL`) on every root, a scratch `WINTOMAC_HOME` root included, and dev builds' frozen `wtm-keyhelper` writes "wintomac Steam sign-in"; so only the service tells a production item from a scratch one |
| 2 | Login in Valve's Windows client window (QR or Valve's own fields) | only at the first Steamworks/SteamStub launch, or when a title needs the client downloader | the client's machine-bound login; `-silent` afterwards |
| (3) | DepotDownloader's own QR | only if steamroom-client fails its M2 check | `account.config` in the account's 0700 `dd-home`; the login name it printed in `dd-home/username` (0600), passed as `-username` (visible in `ps` while it runs) and redacted from our log of its output; both deleted at sign-out and on "Access token was rejected" |
| (4) | Steam login inside the Linux guest (out of scope since 2026-11-22 by the user's change of requirement, with M8) | only for Linux-only games in M8, and only if token reuse fails (§13) | the guest's Steam config |

- **Who logs in how often.** A user who plays only Mac-native or DRM-free games scans once. A re-scan happens only after revocation or expiry.
- **Keychain prompts.** Ad-hoc signing changes the cdhash on every update, so the Keychain may ask whether jmac may use the item after an update. "Always Allow" avoids a re-scan; a denied read falls back to a re-scan.
- **Keychain access in development.** Every `cargo build` changes the cdhash, so dev builds reach the Keychain only through `wtm-keyhelper`.
  - The helper is a std-only binary built from a frozen source, and rebuilt only when that source changes, so the item's ACL keeps trusting it.
  - The user answers "Always Allow" once per helper rebuild.
  - `cargo xtask keyhelper` builds it at a path derived from the source hash under `$DEV/keyhelper/` (ld64's `LC_UUID` hashes object file paths, so builds in different target dirs differ) and re-signs it ad hoc with the fixed identifier `io.github.dsgallups.wintomac.keyhelper`; `--check-stable` proves two clean builds give one cdhash. It serves only services under `io.github.dsgallups.wintomac.`.
  - Release builds use the in-process Keychain (`KeychainStore`), and the `.app` ships no `wtm-keyhelper` (WP-4.5.3, G38). Release builds may use a frozen helper if M6 shows it removes the post-update prompt [I].
  - Tokens are never written to a plain file, in dev or in release.
- **Non-goals in v1:** several Steam accounts at once, and Family Sharing.
- **No password field and no login-field automation, ever.** wintomac never reads native Steam token or ticket files, `config.vdf`, `local.vdf`, `localconfig.vdf` or `userdata/`.

### 12.2 Flow

1. **Native Steam, read-only.** If native macOS Steam is installed, read `libraryfolders.vdf`, `appmanifest_*.acf` and `appinfo.vdf` (offline hints only) to mark installed Mac titles [M S03 Q4]. They are read for the production root only (or a folder named by `WINTOMAC_NATIVE_STEAM_DIR`), so scratch and dev roots never read the user's files.
2. **Sign in.**
   1. `BeginAuthSessionViaQR` (`device_friendly_name = "jmac on <ComputerName>"`, from `scutil --get ComputerName`, truncated to 48 characters; `platform_type=1`). It answers no expiry, so the UI's `expiresInS` is 30 [I: the rotation period is measured in M2].
   2. Render `challenge_url` as an SVG QR (`qrcode` crate).
   3. Poll `PollAuthSessionStatus` every `interval`, re-rendering on `new_challenge_url`.
   4. Store the refresh token in the Keychain.
   - The SteamID is the JWT `sub`. The access token that comes with the approval stays in memory in that process, and nothing else fills that cache.
   - **No HTTP token call.** `GenerateAccessTokenForApp` is never sent. Over HTTP it answered eresult 63 for our SteamClient-platform token and then killed it for good; the CM refused the next logon `AccessDenied` [M M2 sitting 2026-11-04]. A refresh token survived 12 CM logons over 33 minutes without it.
   - **Tokens are not renewed.** One dies in about 211 days and asks for a new scan. If that matters, use the CM's `Authentication.GenerateAccessTokenForApp#1` on a logged-on connection, measured on a scratch account first.
   - This is our own ~150-line reqwest module [M S03 Q3].
3. **Library** (`LibraryProvider`), in order:
   1. Web API `IPlayerService/GetOwnedGames` (`include_appinfo`, `include_played_free_games`, `include_free_sub`, `skip_unvetted_apps=0`) with the cached access token, so only in the process that did the QR approval; every other process falls through to the CM. That GET has never run on a real token. Its errors arrive as HTML or JSON [M], so both are handled, and a `401`/`403` is no verdict on the sign-in.
   2. CM `Player.GetOwnedGames`, with the same four flags (the wide request, F6: contract-changes "M3 overnight: free-games"), over steamroom-client's CM session, the same logon (refresh token + login name) steamroom downloads use. The `CmApi` seam would take a steam-vent implementation unchanged if M2 finds steamroom's logon refused but steam-vent's accepted.
   3. The installed-only list.
   - Results are cached in SQLite and usable offline.
   - **Not listed: a free game the account never played.** By Valve's documentation of `include_played_free_games`, GetOwnedGames returns a free game only once the account has played it [I], and no flag measured lifts that (only `include_free_sub` and `skip_unvetted_apps` were measured). Alien Swarm (630), read right after the user added it, was in neither the narrow nor the wide answer [M M3 sitting 2026-11-08]; one read cannot tell that rule from a lag behind a new licence. `steam library` still shows such a game once it is installed, because it merges installed titles. The route that would list it is the account's licence list (the CM's `ClientLicenseList`, then PICS package info for the app ids); it is unmeasured and not built (contract-changes, "M3 overnight: free-games").
4. **Enrich.**
   - `IStoreBrowseService/GetItems` in batches of 50: platforms, Deck category, hashed art into `cache/art`. It has no library logo [M 2026-11-03, 588430's assets]: the logo is the unhashed `steam/apps/<id>/logo.png`, which the store redirects between its https hosts.
   - PICS through steamroom-client (authenticated with our token; anonymous where possible): `oslist`, depots with `osarch`, `installdir`, `buildid` and launch entries.
   - Binary VDF numbers may be `I32`, so accessors accept `Str` and `I32` [M].
5. **Classify** by `SourcePreference` (MacNative > Windows > Linux, per-game override):
   - **Mac build:** "Play in Steam" (`open steam://run/<id>`, `LaunchModel::NativeMac`), or "Install Steam for Mac" if native Steam is missing.
   - **Windows build:** the Wine path.
   - **Linux only:** §13.
6. **Install** (`SteamDownloader`; the default comes from `steam.toml` `downloader.default`):
   - **`SteamroomDownloader` (default):** `with_refresh_token`, depot keys, manifests, CDN and delta patching as a cancellable, resumable core job. No extra scan.
     - PICS (`installdir`, the branch's `buildid`, the DLC list) is cached 10 min and feeds every install and manifest-only scan. A refused depot key means not owned: a requested DLC depot is skipped, the game's own depot is `Unsupported`.
     - Delta: files the previous manifest had are removed using `steam/accounts/<acct8>/steamroom/depots/<depot>.json`; chunk and file hashes are checked; staging is `<dest>/.DepotDownloader/`, removed by the install job. Every CM request, manifest and chunk has a deadline, and cancellation stops between chunks.
     - Without our token (R4, M2), PICS falls back to the anonymous session (public app info).
   - **`DepotDownloader` 3.4.0 (fallback):** an arm64 subprocess run as `-app <id> -os windows -osarch 64 -dir <library>/common/<installdir>` with `HOME=steam/accounts/<acct8>/dd-home`, `-qr -remember-password` once, then `-username`. "Access token was rejected" means re-scan [M S03 Q2].
     - An install is two runs: a `-manifest-only` pass into a staging folder in `dd-home` (its txt manifests give depot, gid and size), then the download, checked against `depot.config`.
     - It has no DLC filter, so it takes its depots from PICS (`-depot <id>…`) when PICS answers; without PICS the core refuses a request that leaves DLC out rather than installing every owned DLC.
   - **`WineClientInstall` (per-title fallback):** `steam.exe -silent steam://install/<id>`, with progress from the acf `BytesDownloaded/BytesToDownload`.
   - All of them write into a library's `steamapps/common/<installdir>` (`wtm_model::steamapps_on`; the default library is `$DATA/steam/library/SteamLibrary`). A manifest-only pass first gives the file list for the pre-download scan (§10.1).
   - **A running client does not see the acf.** One written while the client runs stays "Install" for at least 137 s and shows "Play" after a restart [M M2 sitting 2026-11-04]. So the install job restarts an idle client of a title that uses it. With a game in the Steam prefix, or a login window up, nothing is stopped: `client_restart=needed`, the `SteamClientRestart` notice and a line on stderr tell the user.
   - Every downloader takes a `DepotRequest` (§4) with:
     - `dlc`: owned DLC from the licence list, all by default;
     - `language`: default from the macOS locale;
     - `branch`: public, unless the user picks a beta.
   - **Dependencies.** After the download, the install job maps the depot's `installscript.vdf` and `_CommonRedist/` (both known from the manifest-only pass) through `catalog/redists.toml` to `RedistStep`s.
     - Each step runs the game's own shipped installer silently in the target prefix, after a snapshot and under a deadline. The target is the library's routing: the Steam prefix, or a DRM-free title's own prefix, created at install time as its first launch would.
     - The stage runs with no server in its prefix, because a served prefix refuses the snapshot [M]. So in the Steam prefix it runs at install only when no server is there; otherwise it finishes before the launch's Steam gate, which provisions an absent client and stops an idle one first. In a title's own prefix, a server with no session (a speculative warm's, or a game's that just ended) is ended first. A running game is never stopped for it.
     - The loader's exit status does not decide a step (CCR-0R.2-3): its registry check does, and a step that ran is recorded once. The record alone proves nothing, because a prefix can lose what it says ran, so a launch compares it with the target prefix's `AppliedState`.
     - A step is skipped when its registry check already passes, and recorded in `AppliedState`.
     - Unknown entries are logged and shown as "Needs: <name>" on the game page.
     - Allowlisted winetricks verbs (M4) cover redistributables that a depot does not ship. This is the job the Windows client would do at first launch, and it is skipped because we launch directly.
7. **Adopt.** `acf::write()` creates `appmanifest_<id>.acf` (`StateFlags 4`, `installdir` and `buildid` from PICS, `InstalledDepots` from the depot manifests) with the client stopped, then removes `.DepotDownloader/`. The client's adoption is unverified [M S03 Q5-B] and is an M2 check; on failure, the per-title fallback is `WineClientInstall`.
   - The acf sets `AutoUpdateBehavior = 1` ("only update when I launch it"). We never launch through the client, so the client never starts its own update.
   - Every writer of an app's files (steamroom, DepotDownloader, `WineClientInstall`, verify) holds `locks/steamapp-<id>.lock`, so the client and a steamroom job never write the same game at once.
8. **DRM routing:**
   - Steamworks or SteamStub (`steam_api*` present, or a `.bind` section) → run in the Steam prefix, `needs_steam_client = true`.
   - DRM-free → its own game prefix with `d:` → install dir and no `z:`.
9. **Provision the Steam prefix lazily** (job `SteamProvisionClient`, at the first game that needs it, and never for a speculative warm; the launch's gate allows for it, §7.4 step 4):
   1. Clone a cx template.
   2. Run `SteamSetup.exe /S` (2,380,800 B, sha256 `7d365453…12bcb`).
   3. Start the first `steam.exe`, through the launch alias (§9.6), with `-overridepackageurl http://127.0.0.1:<port>/`, served by the in-process **HTTP/1.1** package server. It serves `catalog/steam-client/<build>/steam_client_win64.manifest` and packages pre-fetched from `client-update.steamstatic.com` into `steam/pkgcache/<build>`, each verified against `sha2` [M].
      - It routes a package request by content: a name is served only when a cached file's sha256 equals that name's `sha2` or `sha2vz` in the manifest, so the manifest's aliases (`steam_win64.zip.vz.<h>` of the realm package) need no copy. Every other path, `/steam_client_win32` included, gets a prompt `404` on a connection that stays usable [M WP-0R.4] (CCR-0R.4-1).
      - If the provisioning start hits the wineserver-death signature (§7.6), the client is restarted once with the same override; the bootstrap has completed by then [M WP-0R.4] (CCR-0R.4-2).
   4. Write `steam.cfg` (CRLF): `BootStrapperInhibitAll=enable`, `BootStrapperForceSelfUpdate=disable` [M]. Every later start runs **without** the override: three warm restarts after an unclean `wineserver -k` stop logged `Suppressing Steam update` and kept the pinned build [M WP-0R.4].
   - **CEF flags** from the catalog: `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`, `LC_ALL=en_US.UTF-8`. They do not make Valve's window draw: only `--in-process-gpu` does, from the runtime through the alias (§9.6).
   - **First login:** show Valve's window once, then run `-silent`.
   - **Never `-cef-enable-debugging`** on a user's machine: it opens an unauthenticated DevTools port. It is CI-only.
   - **Pinned build:** `1792618285`, today's stable, also NotProton's pin.
   - **What is proven.** The override pins the build on an already-bootstrapped install [M S03 r6] and on a fresh `SteamSetup /S` install [M WP-0R.4: all three gates in 3 of 4 runs; the fourth hit the wineserver crash of §7.6 after the pin was installed]. The proof uses the **non-live** build 1791918634, because a live pin cannot tell success from the bootstrapper's silent fallback to Valve's CDN (S03 r4). It needs all three:
     - `steamui_login.txt` reports `Client version: 1791918634`;
     - `bootstrap_log.txt` shows `source = '-overridepackageurl'`;
     - there is no `steam_client_win64` fetch from `client-update.steamstatic.com`.

     **Stage 1** (the May-2024 updater inside `SteamSetup.exe`) lists the override first and asks it for `/steam_client_win32`. On our `404` it falls back to its baked-in `cdn.steamstatic.com/client/` and installs the frozen win32 transition build 1769731672 (about 242 MB from Valve; unpinned, frozen since Jan 2026). **Stage 2** and the final client put the override first and take `/steam_client_win64` and every package they need from us; nothing comes from `client-update.steamstatic.com`. Serving `steam_client_win32` is not needed for the pin. Evidence: `docs/design/m0r/steam-pin.md`.
10. **Launch a Steamworks game:**
    1. Gate on readiness (§7.4 step 4).
    2. Spawn the game's shim directly in the Steam prefix, with `SteamAppId`/`SteamGameId`, the per-game renderer env and the exe from PICS `config/launch`.
    - Sikarugir's launcher skip list keeps `steamwebhelper.exe` off the `WINEDLLPATH_*` overlays [M S01 Q4].
    - Recipe fallback for launcher-heavy titles: `steam.exe -applaunch <id>`, through the launch alias, whose link the composer makes (§9.6; not yet measured with a logged-in client). The session is then tracked by process class: the hand-off's exit does not end it, the `first_window` deadline holds after that exit, the session follows the game the client starts and ends `launcher_handoff`, and the hand-off is never named to `taskkill`. The game inherits the client's environment, so only `PrefixLink` renderers and registry values apply. The UI notes that Game Mode identity is lost in this mode.
11. **Updates.**
    - DRM-free and steamroom-installed games: PICS `buildid` > acf `buildid` shows an "Update" badge, and the update goes through the same downloader (delta).
    - **Update ownership:** the downloader that installed a game owns its updates, recorded in the install record. `--downloader <other>` on an installed app is `Conflict`; uninstall first to switch. A `WineClientInstall` game updates through the client while it runs. The per-app lock (step 7) makes the two exclusive.
    - An update repeats the recorded branch, language and DLC selection unless the caller gives its own. An update, a verify or an uninstall of a running title is `Conflict`. A launch of a title a job is writing is `Busy`: the launch holds the per-app lock until its session is journaled, and the job looks for a session again under that lock.
    - A post-update scan whose DRM routing changed triggers `MigrateSaves` (§7.6) after the dependencies stage, best effort and logged, only from the title's own `g-…` prefix into the Steam prefix: the Steam prefix's profile holds every title's saves and the client's data, so a move the other way copies nothing (M4 WP-4.6).
    - A client-build bump is a catalog change made after validation: remove `steam.cfg`, launch once with the override serving the new manifest, restore `steam.cfg`. A downgrade first removes `package/steam_client_win64.{manifest,installed}`.
12. **Idle policy and health.**
    - The client starts on demand and stops after 10 min with no Steamworks session (T10). The app runs the idle stop, on `Settings.steam_client_idle_timeout_min`; a CLI process is too short-lived. Nothing watches the client once they are gone, so the app's quit, and a CLI `run` that started the client, apply the same rule once on the way out: a ready client with no session and no launch on its way stops then. A login window is left alone, and a timeout of `0` means never, here too. Before that, the process cancels the Steam client starts it still has at the Steam gate (a speculative warm's, a Play's still waiting for Steam), whatever the idle setting (a timeout of `0` keeps a ready client, never a start in flight); a cancelled start kills a client it started. The app's quit does so as soon as it begins, and then waits for Steam's own `-shutdown` and grace, and for an idle stop already under way, rather than cutting either short (M4 decision 25 (b)): the core bounds these steps by 80 s, the app's client step by 85 s and the whole quit by 120 s, and while the client step takes longer than 0.5 s the window shows "Quitting: stopping Steam…" and the Dock tile an indeterminate bar.
    - **A show waits for a start in flight** (M4.5, 2026-11-29). A `-silent` start (the Steam gate's, a warm's) stops its client again when Valve's sign-in window waits for the user, and so does every provisioning run. "Sign In to Steam" / `steam client show` during such a call was handed to that client and returned, and the call then stopped it: "the login page briefly appears and then disappears entirely". So a call that runs a client of its own holds the prefix's start lock until it returns, its own stop included (one lock per Steam prefix and process, shared by the per-call client hosts; `wtm_steam::client::start_lock`), and a show takes it before it looks at the client: a client that still runs then gets the hand-over (`steam.exe steam://open/main`), and with none the show starts one without `-silent`, whose window stays until the user signed in. A start that joins a running client holds nothing, no stop waits for the lock, a cancelled waiter returns at once with nothing started, and a `-silent` start joins a show's client rather than wait out its call. Two holders are not waited out: a second show hands over at once to the client of a show's start that waits at Valve's sign-in window (it raises the window, as before the lock; that start never stops its client there), and `repair` and `rebuild`, which stop the client first, stop again the client that a start they cut short brought back (§7.6's one restart), so that start gives up instead of holding them until the sign-in. Every stop of the client writes one `info` line, "stopping the Steam client", with the prefix, who asked (`by`: the user, the idle stop, the quit, a restart, provisioning, or the start's own reason, such as `start: sign-in window`) and whether Steam was asked to quit first.
    - Health comes from files: `bootstrap_log.txt`, `webhelper.txt` (`'Sign in to': WasHidden 0`), `steamui_login.txt`, `connection_log.txt` and `user.reg` `ActiveProcess`. Bad patterns live in `signatures.toml`.
    - **The login window alone is not "needs login".** The current client shows it while a remembered login logs on, and never writes it hidden again (M4.5, 2026-11-28: `WasHidden 0` at 14:32:22, `[Logged On` at 14:32:23, while jmac reported that the client needed a sign-in). Such a login can take 20 s and more (2026-11-22: 21-22 s from the window to `[Logged On`, 20 s of it waiting for the network). A start or provisioning run keeps asking the registry while the window is up, and ends at the window only once it stays up without a logon: the client's last login step since the window decides. While it says a login is on its way (`SetLoginState: WaitingForNetwork`, `WaitingForServerResponse`, `WaitingForLibraryReady`), the run waits up to 90 s (`LOGIN_PROGRESS_LIMIT`; a start's 60 s budget ends first, as a timeout, never as "needs login"); when the client says `WaitingForCredentials` (a signed-out client), it ends at once; with no login step after the window, after a 10 s grace (`AUTO_LOGIN_GRACE`). A window that goes again starts these over. A status without a run of its own counts the window as up only while no logon (a CM logon response that says `OK`, not the `[Logged On, …]` state Steam stamps on every line, a sign-out's `LogOff()` included; `SetLoginState: Success`) is logged in a later second and no login step since the window says a login is on its way, reading only the last 256 KiB of each log (`LOG_TAIL`, off the async workers); `ActiveUser != 0` is ready either way, and a logged-on client whose `user.reg` Wine has not saved yet is starting. Whatever finds the client ready (a start's run, a start that joins a running client, a gate's read before a start) records it and emits `ClientState { ready }` once.
    - A status (the UI's `steam status`) that caught the client on its way (needs login, starting, updating) follows it until it settles, emitting each new state it sees as `SteamEvent::ClientState` but never "needs login" (a look in the second of an auto-login's window would read so), at most 10 min, one per data root, from files and the process probe only (no Wine) (`wtm_steam::client::follow`): a client that logs on after the read reaches the UI as starting, then ready once Wine saves `user.reg`. It never contradicts the process's own starts: it says nothing on the way while one is in flight at the Steam gate, and ends once one reported the client ready; and it ends when the quit begins (the root's cancel of its client starts).
    - States: absent, stopped, starting, needs login, ready, updating, broken.
13. **Sign out** (owner WP-3.1). Delete the Keychain item, the account's `dd-home` and the steamroom state. Offer to stop and delete the Steam prefix. Never touch game files. Tell the user how to revoke the device (Steam Mobile → Authorized devices): the CLI prints that on stderr, and the core emits `SteamEvent::SignedOut`.
14. **Verify files** (`SteamVerify`). Re-hash the installed files against the depot manifest and re-fetch only bad chunks. Offered after an interrupted Steam job, after an unclean shutdown, and from the game page.

### 12.3 Steam Cloud, DLC, native Steam and launch options

- **Steam Cloud syncs only through a running client.** Each title gets a `CloudPolicy` in `SteamNeeds` (§4):
  - `ViaApi`: Steamworks games that call `ISteamRemoteStorage` sync through the client even when we spawn them directly [I: checked in M2, WP-2.3].
  - Auto-Cloud titles (PICS `ufs` with save-file rules) **keep the direct spawn**: the client ran Auto-Cloud on exit after a directly spawned Fallout Shelter [M row 40 D1, 2026-11-08], and the direct spawn keeps Game Mode identity.
  - `ViaApplaunch` (`-applaunch` through the client, which loses Game Mode identity, §12.2 step 10) is **recipe-only**: a recipe chooses it for a title that needs the client to launch it. It is never a default.
  - `NotSynced`: DRM-free titles in their own prefix.
    - If PICS shows Cloud support, the game page says "Saves are not synced with Steam Cloud".
    - The first launch asks before local saves can diverge from Cloud saves.
- **DLC** installs per `DepotRequest.dlc`. M2 checks that a game sees DLC that steamroom installed.
- **Native macOS Steam alongside the Wine client.** Mac-native titles launch through native Steam, Windows titles through the Wine client. "Play in Steam" (`steam open`, M4 WP-4.6) opens `steam://run/<id>` when native Steam has the title installed, else `steam://install/<id>`; with no native Steam it opens Valve's "Steam for Mac" page ("Install Steam for Mac"). `steam install` refuses a Mac-native title only when its user chose the Mac build (the per-game source); without that choice it installs the Windows build, as M3 did, and a copy wintomac already has (an acf or an install record) keeps playing its Windows build here. Both may be signed in to the same account [I: Steam allows several signed-in clients, with one game running per account].
  - M3 tests a Wine Steamworks launch while native Steam runs.
  - If Valve ends one session, the UI says which client is in use and offers to quit the other.
- **Launch options.** The game page shows the PICS `config/launch` variants and a field for user arguments (`EffectiveConfig.launch`, layer `User`). A variant's PICS arguments come with it (`EntryPoint.args`, split as Steam does). Beta branches use `DepotRequest.branch`.
- **"Copy Steam launch option"** (U8). The game page offers the arguments wintomac's Play adds after Steam's own default entry (the route's API switch, then the recipe's and the user's `launch.args`), quoted for Steam's Launch Options box, and says when wintomac starts another program than Steam's default entry, which a launch option alone cannot change. wintomac never writes Steam's `localconfig.vdf`; the user pastes the text.
- **Bandwidth.** Download jobs run at background QoS. "Pause downloads while playing" is on by default. (2026-11-22, the user, M4 decision 17, "By hand runs, automatic waits (Recommended)": a download started or resumed by hand runs while a game plays; one that starts by itself, such as a queued Steam update, waits until the last game ends. No code changed for it yet.)

---

## 13. Linux-only games (`wtm-linux`)

**Out of scope since 2026-11-22 by the user's change of requirement (DECISIONS "Decided (2026-11-22)"); the text below is kept until the code is removed** (a separate change after M4's exits are closed, MILESTONES "After M4"). M8 is out of scope too.

- **Preference order** (`SourcePreference`): native Mac → Windows → Linux (DECISIONS). About 15–20 Steam titles are Linux-only, roughly 0% of playtime.
- **v1** (M4 WP-4.6):
  - classify from the store's platforms, else PICS's `common/oslist`, else the depots' `oslist`s. A Mac build whose every macOS depot is `osarch 32` cannot run, so the title falls back to Windows (then Linux). The per-game source wins among the builds that run, and a title wintomac has the Windows build of keeps it unless the user chose otherwise;
  - show "Linux-only: not supported yet";
  - if steamac is installed (found by bundle ID `es.fxgam.steamac` through LaunchServices), offer "Open in steamac": it opens the app by bundle ID with no app id (steamac takes none), and the user starts the title in SteamOS. Nothing is supervised: the hand-off ends there (`steam open`; `LinuxRunner::launch` refuses until M8's `KrunRunner`). Without steamac, "Install steamac" opens its releases page.
- **Download path:** it already supports `Platform::Linux` (steamroom depot filters, DepotDownloader `-os linux`).
- **M8:** `KrunRunner` in a separate `wintomac-vm` helper:
  - libkrun `stable-1.19.x` with steamac's patch queue, TSO kernel, FEX;
  - Venus → MoltenVK/KosmicKrisp;
  - Valve's ARM64 SteamOS, downloaded on the user's machine only after they accept the EULA, and never redistributed.
  - It is a separate process so a VM crash cannot take down wintomac, and it needs the hypervisor entitlement [I: grantable ad hoc].
- **M8 is gated.** After M6, a go/no-go review decides on M8 from the results of its first task (below). The calendar gives it a slot only on "go".
- **Logins.** A Steam login inside the guest would be a third login (§12.1 row 4).
  - M8's first task researches token reuse: steamroom downloads the Linux depot on the host with our token, and only the Steam runtime plus a `steamclient` that accepts the host's session run in the guest.
  - The guest login is the fallback.
- **M8's exit also covers:**
  - the guest image's disk use, shown in `/storage`;
  - controllers and audio in the VM;
  - Game Mode identity for the `wintomac-vm` window, through a shim-style bundle;
  - Red Eclipse 2 (Linux) as a second title.

---

## 14. Compat DB and recipes (`wtm-compat`, `recipes/`)

- **Schema.** [Research 05 §3](research/05-compat-db-and-test-games.md) is canonical (CC0, `schema = 1`, `deny_unknown_fields`). Spike deltas:
  - per-API chains use catalog renderer ids; the default D3D9 chain is `["wined3d-gl", "wined3d-vk"]` (CCR-0R.2-2);
  - `graphics.api_switch`, `graphics.vulkan_driver = "moltenvk" | "moltenvk-fork" | "kosmickrisp"`, `graphics.vendor_override` (adapter identity varies by backend [M S02]), `graphics.experimental_ok`;
  - `runtime.drives = "scoped" | "open"`, `runtime.user_dirs`;
  - `launch.first_window_timeout_s`, `steam.launch = "direct" | "applaunch"`, `export.launch = "exec" | "spawn"`;
  - `runtime.sync = "msync" | "server"`; `"esync"` is rejected with a pointer to `graphics.d3dmetal.esync_hint`.
  - top-level `draft = true` marks an imported recipe that changes nothing until a run tests it (WP-4.3; "umu-protonfixes import" below); `[input] cursor_clipping` and `[graphics.d3dmetal] mtl4` (WP-4.3, A3/A4).
- **Engine.**
  - `resolve(inputs) -> EffectiveConfig` is pure.
  - Layers, lowest first: global → lane → engine profile (matched by `ApiProfile.engine`) → recipe → matching `[[variant]]`s → learned → user.
  - Every value carries `Effective { layer, origin }`. `wintomac game explain <id>` and the UI's "Why?" view render it.
  - Property tests: a higher layer always wins; an unset key never masks a lower one; resolution is deterministic.
- **Distribution.** v1 compiles recipes into the binary through a validating `build.rs`. `cargo xtask recipes lint` runs in `cargo xtask check`. A signed remote `recipes.json` comes with the remote catalog (M6).
- **Staleness.** `[[tested]]` rows are compared with the current lane build, renderer build and macOS major. With no matching row the badge reads "Untested on this build". A learned failure demotes the displayed rating locally.
- **ProtonDB.**
  - The monthly ODbL side-car `compat/protondb-<yyyymm>.json` is built by `cargo xtask protondb` from `bdefore/protondb-data` and shipped as a separate attributed file.
  - The live summaries endpoint is called only from Rust (CORS), with an ETag cache, a 7-day TTL and ≤ 1 req/s.
  - It is labelled "Linux/Proton hint" and never changes configuration.
- **umu-protonfixes import.** `cargo xtask recipes import-protonfixes <dir>` parses with a Rust Python parser and never executes anything. It keeps the BSD-2 notice in `[sources]`, marks recipes `rating = "untested"`, and leaves anything non-trivial as a TODO.
  - **Drafts (U4, WP-4.3).** Every imported file says `draft = true` (a top-level recipe key). A draft is compiled in and linted in full, but `RecipeDb` never matches one, so it feeds no layer, rating, flag, explain value or launch; it must be `untested`, with no `[[tested]]` row, and never the Steam client's recipe. A draft stops being one only when a run on macOS that applied its settings tests it: that run's `[[tested]]` row, the rating and the deletion of `draft = true` land in one change. "Share this result" on a draft-only game returns the file that replaces the draft (`new_file = true`), with the run's row and every setting table commented out. A re-import replaces only files that are still drafts.
- **winetricks.** A pinned bundled winetricks (`component/winetricks-<date>`) with an allowlist (`catalog/winetricks.toml`, equal to `vocab::WINETRICKS_VERBS`) and pinned payload hashes (`component/wt-<verb>[-<arch>]`). Payloads are fetched on the user's machine, and verbs run through `WineExec` (the supervisor's `WineTool::Winetricks`, through `wtm-dyld-exec`) after a snapshot, with no wineserver serving the prefix.
  - **macOS-tested verbs.** Each verb carries `macos_tested`, set only after it ran through the product on real Wine on macOS. Only a tested verb may be named by a recipe that applies, by the global and engine layers, or by a `redists.toml` entry (`recipe lint` with the catalog: an error); the stage skips an untested verb as a last guard. Drafts may name any allowlisted verb.
- **Learned results** stay local in SQLite. "Share this result" (owner WP-4.3) makes a recipe snippet with a `[[tested]]` row. No telemetry.
- **Anti-cheat data.** WP-4.3 first checks the licence of AreWeAntiCheatYet's dataset.
  - If the licence allows redistribution, a side-car built like the ProtonDB one labels titles "kernel anti-cheat: not supported", "anti-cheat with Wine/Proton support" or "unknown".
  - If not, a rate-limited live lookup from Rust with attribution, or the hand-set recipe flags as today.
- **Third-party launchers.** `catalog/launchers.toml` holds the detection markers.
  - v1 shows a "Needs <launcher>" badge and library filter, and explains "not supported yet".
  - A launcher dependency recipe (EA app or Ubisoft Connect) is a research spike in M4. It becomes an experimental-tier option no earlier than M6.
- **Known-issue flags** use the research 05 vocabulary:
  - `anticheat-kernel` blocks with an explanation;
  - `needs-avx` presets AVX advertising;
  - `cutscenes-mf-missing` routes per §10.3;
  - `needs-launcher:<name>` shows the launcher badge.

---

## 15. `.app` export (`wtm-export`, `wintomac-stub`, `wtm-shim`)

### 15.1 Mode resolution (DECISIONS)

- **Defaults.** `needs_steam_client` (Steamworks or SteamStub) → **Linked**. DRM-free → **Standalone**.
- **User override per export:**
  - **Linked for a DRM-free game:** a 2–5 MB bundle that needs wintomac; its runtime is pinned against GC.
  - **Standalone for a Steamworks game:** runtime and game files are embedded, but launches still go through wintomac's Steam prefix via `export-prepare`, because Steamworks needs the logged-in client in the same wineserver. The export sheet says so.

### 15.2 Bundle shape (M1 model: LaunchServices + exec stub [M S04 §5.2])

```
<Game>.app/Contents/
  Info.plist           CFBundleIdentifier=io.github.dsgallups.jmac.game.<slug>, CFBundleExecutable=wintomac-stub,
                       games category, LSSupportsGameMode, GCSupportsGameMode, NSHighResolutionCapable,
                       LSMinimumSystemVersion=15.0, NSMicrophoneUsageDescription, NSLocalNetworkUsageDescription
  MacOS/wintomac-stub  std-only (~0.3 MB [M S05])
  MacOS/wine           loader clone; MacOS/ntdll.so → runtime ntdll.so (relative for standalone, absolute for linked)
  Resources/launch.toml          wtm-launchspec: launchspec_version, stub_reads, kind, then [linked]{game_id, cli, data_root?}
                                 or a frozen [exec] + [exec.env]; values may use ${BUNDLE} and ${HOME}, nothing else expands
  Resources/wintomac-export.toml export id, mode, catalog rev, artifact refs + digests, plan hash
  Resources/AppIcon.icns
  Resources/Licenses/            from the provenance of every embedded artifact (+ COPYING.LIB, SOURCES.md)
  Resources/wine/  Resources/deps/  Resources/renderers/<id>/  Resources/template/  Resources/game/   (standalone only;
                                 APFS clones, ≈0 B on the same volume; game files DRM-free only, on by default)
```

- **Assembly.** The bundle is built in a temp sibling of the destination (same volume, so clones work), signed ad hoc inside-out, checked with `codesign --verify --strict`, and renamed into place. A re-export swaps with `renamex_np(RENAME_SWAP)`. wintomac never writes into an existing bundle: that breaks the seal and can trigger App Management.
- **After placement:** `lsregister -f`, then the prepare step (§15.4).

### 15.3 Icon pipeline

PE `RT_GROUP_ICON` (via `wtm-pe`) → largest entry → composited onto the Tahoe squircle template (824/1024 body) → `.iconset` → `iconutil -c icns`. Fallback: the Steam library capsule, then a generic icon. Library shims share the pipeline.

### 15.4 Standalone

- **Frozen plan.** The plan is re-planned for `SessionKind::Export(Standalone)` (Graphics owns this planner path, WP-5.8): non-redistributable artifacts are removed by policy, and D3DMetal is dropped (fallback to DXMT or vkd3d). The user may instead tick "use my imported D3DMetal on this Mac only", which embeds a path reference, never a copy.
- **Stale exports.** `wintomac-export.toml` records the game's `BuildFingerprint`. When the library copy updates, the exports list shows "Update export", which is an atomic re-export (§15.2).
- **First run** (stub):
  1. `clonefile(Resources/template)` into `jmac-exports/<bundle-id>/prefix`;
  2. rewrite the runtime-path registry values to `Resources/wine`;
  3. write `export-state.toml` with the bundle path.
- **Moved bundle.** If the bundle path changed, step 2 re-runs, and the stub logs the expected one-time Rosetta cost (+8–14 s [M S01 Q2]).
- **Prepare.** The export job runs a headless `wineboot` from the final location, so the user's first launch is warm.

### 15.5 Linked

- **At launch** the stub runs `$DATA/bin/jmac export-prepare --game <id> --emit <tmp spec>` (30 s timeout). That command uses the same core: it ensures the Steam client is ready, reconciles the prefix, plans, and writes a `wtm-launchspec` exec spec. The stub then `exec`s from that spec.
- **Failure.** If the CLI is missing or fails, a native alert says "Open wintomac to repair this game", and the stub opens `wintomac://repair-export/<id>`.
- **One source of truth.** Runtime migrations never require a re-export.
- **Version skew.** Every exec spec carries `launchspec_version`.
  - A stub's `launch.toml` declares the versions it reads (`stub_reads = [1]`), and `export-prepare` emits the highest one both sides support.
  - Below the oldest version the CLI still supports, the stub shows "Re-export this game in wintomac".
  - The stub passes its versions to `export-prepare` as `WINTOMAC_STUB_READS=<list>` (unset or empty = `[1]`); the frozen clap tree is unchanged.
  - Version 0 is a frozen envelope every stub understands and reads leniently: `skew = "stub_too_old"` ("Re-export this game in wintomac") or `"cli_too_old"` ("Update wintomac"). Anything a stub cannot read shows "Open wintomac to repair this game".
  - Tests run every shipped stub version against the current CLI: `crates/wtm-launchspec/tests/launchspec_compat.rs` over `tests/fixtures/stubs/<ver>/{reader.rs, launch-*.toml}`. `cargo xtask release` refuses to ship a stub reader that is not archived (`--archive-stub` archives it).

### 15.6 Stub contract (`wintomac-stub`) and licence guard

1. Parse `launch.toml` (with `launchspec_version` and `stub_reads`) with a hand-rolled std parser.
2. **Login-relaunch guard:** if system uptime < 90 s, or the parent is launchd without user-intent launch markers, show "Resume <Game>?" through `CFUserNotificationDisplayAlert` instead of starting fullscreen [M S04 §1.6]. Which signal is reliable is checked in M5, across a logout.
3. Prepare: standalone seeding, or linked `export-prepare`.
4. Bounded wait (≤ 1.5 s) for Game Mode identification via the global notify key, plus 50 ms, then `exec()` the bundle's loader. The key is global, so the wait is best-effort. If it is already non-zero, the stub skips the wait, and recipe `export.launch = "spawn"` forces the spawn-embedded fallback.
5. stdout and stderr go to `jmac-exports/<bundle-id>/logs/<ts>.log` (the last 10 runs and 50 MB are kept); a stale wineserver for that prefix is killed first.
6. Exit code 127 on a config or exec error.

- **Licence guard.** Sikarugir's source is not located, so its provenance is `redistributable = false`. A standalone export that embeds it is built "for this Mac only", with a notice in the bundle and in the sheet. "Make shareable" switches to a lane with published source (the M7 self-built lane; dappermint on macOS 26+ once its licence is clarified) and drops renderers that need the missing lane. This is data, and it flips automatically when the source appears.

---

## 16. UI, IPC and CLI

### 16.1 Mac-native UX rules

- **Window:** one main window with `titleBarStyle: "Overlay"`, inset traffic lights and a sidebar. `windowEffects: ["sidebar"]` vibrancy; Liquid Glass styling only when the runtime check says macOS 26+.
- **Look:** system font stack and system accent colour; follows light/dark and Reduce Motion.
- **Native menu bar:**
  - wintomac ▸ Settings… (⌘,)
  - File ▸ Add Game… (⌘O), Run Installer…
  - Library ▸ Refresh (⌘R), Find (⌘F)
  - Window
  - Help ▸ Copy Diagnostics
- **Keys:** Return = Play, Space = details, ⌘. = Stop.
- **Feedback:** Dock badge for download progress (`NSDockTile`), native notifications, native alerts for destructive or crash prompts.
- **No Wine vocabulary** on primary surfaces: "prefix", "wineserver" and "DLL override" appear only under Advanced.

### 16.2 Screens (`app/src/routes/`)

| Route | Contents |
|---|---|
| `/welcome` | system check (`doctor`) with a defined path per failure (below) → "Install the game engine" (one job, §8.3; licences listed; resumable) → template and canary progress ("Checking graphics… a few small test windows will flash") → optional Steam sign-in → optional D3DMetal import guide |
| `/library` | grid/list with art (TanStack Virtual); filters: Installed, Plays well, Steam, Needs Steam client, Mac native, Linux-only, Needs attention; search; state chips |
| `/game/[id]` | hero art; Play state machine `Get → Installing 42% → Preparing… → Play → Starting… → Running (Stop) → Play`; renderer chip ("Metal: DXMT"); compat card (our rating, `[[tested]]`, "Linux/Proton hint", anti-cheat label, "Needs <launcher>", flags); Cloud note (§12.3); "Needs: <redist>"; Game Mode chip; last-session frame stats; "Why?" (layers + rejections); settings tabs (Display, Input, Graphics chain with drag-to-reorder, Launch options, Compatibility under Advanced); Verify files; Restore last good / Reset (Advanced); log tail; Export… |
| `/steam` | QR panel (rotating), signed-in identity, Windows client state + "Show Steam window", Repair / Rebuild client, downloader status, library folders, "Add existing Steam library", sign out with revoke instructions |
| `/downloads` | jobs: queue, progress, pause/resume/cancel, Interrupted → Resume |
| `/engines` | runtimes, renderers, MoltenVK builds, validation report per combo, licences/sources, experimental toggle, D3DMetal import wizard, Verify/Repair/Uninstall with a referents preview |
| `/controllers` | pads seen by macOS (`GCController`) next to pads seen by Wine (`inputtest.exe` in a scratch prefix); buttons, sticks, rumble; duplicate warnings. Pad ids are per HID model (`054c:0ce6`, `#2` for a second pad of a model, `gc:<slug>`, `wine:<vid>:<pid>`); Wine's view is the last controller test's; `InputEvent.pad` is the Windows API and slot (`xinput-<n>`, `dinput-<n>`), not a pad id |
| `/diagnostics` | doctor report, canary matrix, sessions list, live log, exit classification, provenance, frame-time chart, "Create diagnostics bundle" |
| `/export/[id]` | mode (resolved, with override), game files toggle, destination, size estimate, warnings (D3DMetal dropped, Steam needed, "this Mac only"), progress, Reveal in Finder |
| `/storage` | per game: files, prefix, snapshots; artifacts and kept archives; caches and logs; free space per volume; purge actions |
| `/settings` | Steam library folders, Steam client idle timeout, speculative warm, max GUI sessions, stop games on quit, pause downloads while playing, verbose logs, check for updates (on/off, "Check now"), Uninstall wintomac… (no "data location", §5 rule 9) |

**Onboarding failure paths** (`/welcome`), each with copy and one action:
- **Rosetta missing.** "Install Rosetta" starts a tiny x86_64 helper (Core's, CCR-1.9-2). macOS then shows its own Rosetta dialog and licence, which the user accepts. Until that helper lands, the action shows macOS's own Terminal command, `softwareupdate --install-rosetta` (which asks for Apple's licence itself), with Copy Command and Check Again (kickoff 11a, decision 1; contract-changes "M4: WP-4.8" R1). wintomac never passes `--agree-to-license` and never accepts the licence for the user.
- **macOS older than 15.** A refusal that names the required version.
- **`$DATA` not on APFS.** A refusal that explains clones.
- **Low space.** Shows required vs free space and opens `/storage`.
- **No network or a dropped connection.** Retry; the download resumes from `.part`.
- **A pruned upstream asset** (sha mismatch or 404 on every URL). "This engine build is no longer available; update wintomac" (§24).

### 16.3 IPC contract

- **Transport.** DTOs live in `crates/wintomac-core/src/api/<domain>.rs`; `app/src-tauri/src/commands/<domain>.rs` is a one-line call into `CoreApi`. Every command is `async` and returns `Result<T, IpcError>`.
- **Exact shapes.** Since WP-0.3, `CoreApi` in `crates/wintomac-core/src/api/mod.rs` and `docs/design/interfaces/wintomac-core.md` are the exact signatures; the list below keeps the design intent. The deviations (contract-changes "WP-0.3" item 3):
  - typed ids (`ArtifactId`, `GameId`, `JobId`, `SessionId`) instead of `String` parameters;
  - `game_add_local(AddLocalGame { exe, title }) -> GameSummary`, `library_folder_add(path) -> LibraryFolderView`, `artifact_install(id, refetch)`;
  - the prefix commands take a `PrefixTarget` (a game id from the UI or a prefix id from the CLI);
  - `subscribe` takes an `Arc<dyn EventSink>` and replaces the previous subscriber; `session_log_tail` and `controllers_test` take `LogSink`/`InputSink`, which the app adapts to its `Channel`s;
  - `Snapshot.steam` is optional, `CanaryScopeDto::Matrix` has `full`, and one `UninstallPreview` serves both previews;
  - CLI-only methods (`plan`, `run`, `job_wait`, `steam_library`, …) return types without serde derives, which are not in `bindings.ts`.
- **Versioning.** `api::CONTRACT_VERSION: u32` is checked by the UI in `app_info()`. A breaking change bumps it.
- **DTO changes are contract changes.** Each one is logged in `docs/design/contract-changes.md`.
- **Generated bindings.** `app/src/lib/bindings.ts` is generated and owned by no team.
  - Any WP that changes a DTO in `wintomac-core/src/api/` regenerates it with `cargo xtask bindings` and commits it with the change.
  - It is exported with the unified `specta_serde::Format` (tauri-specta's `disable_serde_phases`), so the UI sees one name per type. This is exact because every DTO goes one way and inputs mark optional fields `#[serde(default)]` (contract-changes "WP-0.3" item 5).
  - On a merge conflict, Core regenerates it.
- **Error copy.** Every `ErrorKind` and every `Notice` code has user copy and a next action in `app/src/lib/strings/en.json` (owner: UI). A test checks that none is missing.
- **No raw paths from JS.** Locations cross as opaque `PathRef` ids (`reveal(PathRef)`), except paths the user picked in the dialog plugin, which the core validates.
- **One event bus.** `subscribe(on_event: Channel<CoreEvent>) -> Snapshot` is re-subscribable, with a snapshot on subscribe. Progress is coalesced to ≤ 10 Hz per job (the channel carries ~90k events/s [M S05]).
- **Parallel UI work.** `wintomac-core::FakeCore` implements `CoreApi` with scripted data. `WINTOMAC_FAKE_CORE=1` runs the app on it, and `WINTOMAC_SELFTEST=<suite>` runs UI self-tests inside the real WKWebView and exits 0/1 [M S05 §3]. `WINTOMAC_SELFTEST=quit` has no page: it starts a session and sends the app `terminate:`, the way out that never comes back from the event loop, so its verdict is the line its exit prints.

```rust
// system
subscribe(on_event: Channel<CoreEvent>) -> Snapshot;  app_info() -> AppInfo;  doctor() -> DoctorReport
settings_get() -> Settings;  settings_set(p: SettingsPatch) -> Settings;  reveal(p: PathRef) -> ()
open_known_page(page: KnownPage) -> ()                                         // M4: a fixed page, never a URL
doctor_kill_leaks() -> DoctorReport;  doctor_reindex() -> DoctorReport;  rosetta_install() -> ()  // M4.5, WP-4.5.2
cli_link_status() -> CliLinkView;  cli_link_install() -> CliLinkView          // M4.5: "Use wintomac in Terminal"
// engines
artifacts_list() -> Vec<ArtifactView>;  artifact_install(id: String) -> JobIdDto;  artifact_verify(id: String) -> JobIdDto
artifact_uninstall_preview(id: String) -> UninstallPreview;  artifact_uninstall(id: String) -> JobIdDto
experimental_set(enabled: bool) -> ();  d3dmetal_detect() -> Option<DmgCandidate>;  d3dmetal_import(dmg: String) -> JobIdDto
// library and play
games_list(q: GameQuery) -> GamePage;  game_get(id: String) -> GameDetail;  game_add_local(exe: String) -> String
game_run_installer(path: String) -> JobIdDto;  game_explain(id: String) -> EffectiveConfigView
game_overrides_set(id: String, o: UserOverridesDto) -> EffectiveConfigView;  game_reset_learned(id: String) -> ()
game_overrides_get(id: String) -> UserOverridesView;  session_frames(session: String, max_points: u32) -> FrameSeries   // M4
game_warm(id: String) -> ();  game_play(id: String, o: PlayOptions) -> SessionIdDto
session_stop(id: String, mode: StopModeDto) -> ();  session_log_tail(id: String, on_line: Channel<LogLine>) -> ()
prefix_rollback(game: String, snapshot: String) -> JobIdDto;  prefix_reset(game: String, keep_saves: bool) -> JobIdDto
snapshots_list(game: String) -> Vec<SnapshotView>;  game_remove(id: String, delete_files: bool) -> JobIdDto
// steam
steam_signin_begin() -> QrChallengeDto;  steam_signin_cancel() -> ();  steam_signout(delete_client_prefix: bool) -> ()
steam_status() -> SteamStatus;  steam_library_refresh() -> JobIdDto;  steam_install(appid: u32, o: InstallOptions) -> JobIdDto
steam_uninstall(appid: u32, delete_files: bool) -> JobIdDto;  steam_client_show() -> ();  steam_client_stop() -> ()
steam_uninstall_copy(appid: u32, folder: String, delete_files: bool) -> JobIdDto    // M4 decision 28: only the extra copy in that folder (§5)
steam_verify(appid: u32) -> JobIdDto;  steam_client_repair(rebuild: bool) -> JobIdDto;  steam_adopt(path: String) -> JobIdDto
library_folders_list() -> Vec<LibraryFolderView>;  library_folder_add(path: String) -> ();  library_folder_remove(id: String) -> ()
game_open_external(id: String) -> HandOffView                                  // M4: Valve's Steam or steamac (§13)
// InstallOptions carries dlc, language and branch (DepotRequest, §4)
// storage and app lifecycle
storage_report() -> StorageReport;  storage_purge(p: PurgeSpecDto) -> JobIdDto;  update_check() -> Option<ReleaseInfoDto>
uninstall_preview(o: UninstallOptionsDto) -> UninstallPreview;  uninstall(o: UninstallOptionsDto) -> JobIdDto
app_location() -> AppLocation                                                  // §24 "Translocation"
// compat, export, diagnostics, jobs
protondb_hint(appid: u32) -> Option<ProtonDbHint>;  export_preview(id: String, r: ExportRequestDto) -> ExportPreview
export_create(id: String, r: ExportRequestDto) -> JobIdDto;  exports_list() -> Vec<ExportView>;  export_repair(id: String) -> JobIdDto
controllers_list() -> Vec<Pad>;  controllers_test(on_event: Channel<InputEvent>) -> SessionIdDto
canaries_run(s: CanaryScopeDto) -> JobIdDto;  diag_bundle(s: DiagScopeDto) -> JobIdDto
anticheat_hint(appid: u32) -> Option<AnticheatHintDto>;  game_share_result(id: String, run: ShareRunDto) -> ShareSnippetDto   // M4
controllers_set_raw_hid(pad: String, raw_hid: Option<bool>) -> Vec<Pad>;  canary_reports() -> Vec<CanaryRowView>        // M4
diag_redact(text: String) -> String          // M4.5: Copy Diagnostics' text with the bundle's redaction (§18)
job_cancel(id: u32) -> ();  job_pause(id: u32) -> ();  job_resume(id: u32) -> ()

enum CoreEvent {                       // serde(tag = "type"), camelCase → TS discriminated union
  Job(JobEvent),                       // started{jobKind,label,game?} | progress{done,total,unit,phase} | step | finished | failed | cancelled | interrupted
  Session(SessionEvent),               // state | gameMode | fallbackAdvanced{from,to,reason} | frame{p50Milli,p99Milli} | exited{outcome} | concurrencyPrompt{running,runningTitles,wanted?,wantedTitle,limit}
  Library(LibraryEvent),               // changed{ids} | artReady{id}
  Steam(SteamEvent),                   // qrChallenge{svg,expiresInS,source?} | qrRotated | signedIn{persona} | clientState | needsReauth | signedOut
  Artifact(ArtifactEvent),             // installed | validated{report} | removed | integrityProblem
  Notice(Notice),                      // level, code, message
}
```

### 16.4 Tauri configuration

- **Plugins:** single-instance (first, with the `deep-link` feature), dialog, opener, notification, window-state, log. No shell, fs, http or store plugin.
  - **No plugin is granted to JavaScript.** The capability file allows only the overlay title bar's drag; Rust calls the plugins behind typed commands (dialogs through `pick_path`).
  - **Self-test runs skip single-instance and window-state.** Window-state never restores fullscreen.
- **Build:** `build.removeUnusedCommands: true`; strict CSP (`default-src 'self' wtm: ipc: http://ipc.localhost`, `style-src 'self'`, so no inline `style=`; the exact policy is in `tauri.conf.json` and `interfaces/app.md`).
- **Art:** the async URI scheme `wtm://art/<game>/<kind>` resolves only inside `cache/art/` (canonicalised).
- **Bundle:**
  - sidecars `wintomac-stub` and `wtm-dyld-exec` (`externalBin`, so each is in `Contents/MacOS` beside the app's binary and signed with it), and the canary programs in `Contents/Resources/testapps/{bin,media}` (`resources`), which a shipped app's onboarding validates its template with. `wtm-keyhelper` is not in the bundle: only dev builds use it (§12.1; WP-4.5.3, G38);
    - `Contents/Resources` also holds `LICENSE` and the generated `THIRD-PARTY-NOTICES.txt` (WP-4.5.3, G29);
    - `Contents/Helpers` holds the x86_64-only Rosetta helper app (`bundle.macOS.files`; WP-4.5.2, G5): `rosetta_install` opens it through LaunchServices, so on a Mac without Rosetta macOS offers its own install and licence, and the doctor's Rosetta probe runs it;
    - `wtm-dyld-exec` is the wrapper winetricks' `wine` runs through (§14); the core runs it in place from beside its own binary (`wiring::dyld_exec_path`), so an app without it leaves every winetricks verb pending;
    - the sidecars are named in three lists that change together, because tauri-build refuses a missing `externalBin`: `externalBin` in `tauri.conf.json`, `SIDECARS` in `app/src-tauri/build.rs` (the debug placeholders) and `SIDECARS` in `app/scripts/build-sidecars.mjs` (the release builds). `cargo xtask check` (step `sidecars`) fails when they differ, or when they lack a binary the core runs from beside its own;
  - the app's binary is multi-call: under the name `jmac` (the link `$DATA/bin/jmac`), the older `wintomac` or `wintomac-cli` (`wintomac_cli::CLI_NAMES`), or with `--cli` first it is the CLI, so the core is linked once. The bundle's executable stays `wintomac-app` (`APP_EXE`), which is none of these names, so a double-click starts the app (WP-4.5.10);
  - `signingIdentity "-"`, `hardenedRuntime false`, `minimumSystemVersion 15.0`;
  - targets `["app"]`;
  - size budget: `.app` ≤ 40 MB, measured and recorded at every milestone. S05's 4.78 MiB no longer applies: the binary links the whole core. Crossing the budget at M3 (46,336 KiB with the CLI sidecar) is what made it multi-call.
- **Crash handling.**
  - A Rust panic hook in the app and the CLI writes `crash/<ts>.log`.
  - The app reloads the window when the WebView content process terminates.
  - The root layout's error boundary and the root `+error.svelte` both offer "Reload" and "Copy diagnostics".
- **Deep links:** `wintomac://launch/<id>` and `wintomac://repair-export/<id>` always land on a confirmation screen.

### 16.5 CLI surface (`wintomac`)

Every feature lands here first. MILESTONES' acceptance checks use these commands. `--json` is global: every command prints the same keys as one JSON object. The exact tree, its defaults and each command's keys are in `docs/design/interfaces/cli.md` (WP-0.3).

```
wintomac doctor [--leaks] [--kill-leaks] [--reindex] [--json]
wintomac artifacts list | install <id> [--refetch] | import-local <dir> | verify <id>|--all | uninstall <id> [--preview]
wintomac onboard
wintomac template build <runtime-id> [--rebuild]
wintomac prefix create <game-id> | --scratch <name> [--runtime <id>] | list | snapshot <id> | snapshots <id>
                | rollback <id> <snap> | reset <id> [--keep-saves] | delete <id> [--keep-saves]
wintomac game add <exe> [--title T] | install-from <installer> [--title T] [--interactive] | list | scan <id> | explain <id>
                | remove <id> [--delete-files] | warm <id> | reset-learned <id>
wintomac plan <game-id> | --exe <path> [--renderer <id>] [--json]
wintomac run <game-id> | --exe <path> [--prefix <id>] [--renderer <id>] [--diagnostics] [--timeout S] [-- <args>]
wintomac sessions | stop <session-id> [--force]
wintomac canary [--matrix] [--runtime <id>] [--renderer <id>] [--fullscreen] [--json] | --game <id> [--renderer <id>]
wintomac controllers list | test [--seconds S] | raw-hid <pad> on|off|auto
wintomac steam qr-probe | signin [--timeout S] | signout [--delete-client-prefix] | status
                | library [--refresh] [--count] [--filter linux-only|needs-launcher|…]
wintomac steam install <appid> [--downloader steamroom|depotdownloader|client] [--dlc all|none|<ids>] [--language L]
                [--branch B] [--library <id>] | uninstall <appid> [--delete-files] | verify <appid> | adopt <dir> | open <appid>
                | scan <appid> [--manifest-only]
wintomac steam client provision|start|show|stop|status|repair|rebuild [--timeout S] [--pin <build>] [--scratch] [--show]
wintomac storage report [--json] | purge archives|snapshots|caches|logs
wintomac library-folder add <dir> | list | remove <id>
wintomac update check
wintomac uninstall [--keep-games] [--keep-exports] [--yes]
wintomac d3dmetal import <dmg> | status
wintomac recipe lint [path] | explain <game-id> | share <game-id> --rating <r> | hint <appid>
wintomac export <game-id> --mode standalone|linked [--dest <dir>] [--no-game-files]
wintomac export-prepare --game <id> --emit <path>          (internal, used by linked stubs)
wintomac bench run <game-id>|--suite no-account [--runs 3] | compare <baseline>
wintomac replay <plan.json>
wintomac diag bundle [--game <id>]
```

**Output contract** (frozen in M0 in `docs/design/interfaces/cli.md`, one insta snapshot test per command):
- **Format.** stdout carries stable `key=value` lines, one fact per line, keys in `snake_case`. With `--json` it carries one JSON object. Logs go to stderr.
- **Keys the acceptance checks rely on:**

  | Key | Where |
  |---|---|
  | `chain[N]=<renderer id>` | `plan` |
  | `prefix=<id>`, `layer=<layer>` (per value) | `game explain` |
  | `outcome=<snake_case Outcome>`, `focus=`, `game_mode=`, `elapsed_ms=` (start → outcome), `spawn_ms=` (Play → process) | `run`; also in `outcome.json` |
  | `elapsed_ms=` | `template build`, `prefix create` |
  | `client_state=`, `prefix=` | `steam client status`, `steam client provision` |
  | `app_<id>=installed\|absent\|updating` | `steam status` |
  | `count=<n>` | `steam library --count` |
  | `bad_chunks=<n>` | `steam verify` |
  | `installed=<n>`, `leaks=<n>`, `staging_leftovers=<n>` | `artifacts list`, `doctor` |
  | `killed=<n>` (SIGKILLed leaks; refused `busy` while another process holds the dev Wine lock) | `doctor --kill-leaks` |
  | `drm=`, `redists=` | `steam scan --manifest-only` |

  `doctor --json` uses the same names: `"staging_leftovers":0`, `"leaks":0`.
- **Program output.** `run --exe`, for tools and test apps, echoes the program's own stdout lines (read back from `wine.log`) after its key lines. Test apps therefore print their results as `key=value` too (`underruns=0`, `mouse_dx_sum=…`).
- **Exit codes:** 0 ok, 1 failure, 2 usage, 3 not implemented, 4 needs user action.

---

## 17. Security and macOS permissions

| Threat or surface | Stance | Mechanism |
|---|---|---|
| Tampered downloads (runtimes, renderers, tools, Steam packages) | prevent | sha256 + size from the catalog; verify before extract; Steam packages checked against the pinned manifest's `sha2`; no URLs from pages or tool output |
| Malicious archives | prevent | pre-scan (§8.1 step 4), masked modes, size cap; packaged install scripts never run |
| A malicious Windows program | **not prevented, disclosed** | Wine runs as the user; drives and user dirs are accident and privacy measures (`\\?\unix\` and raw syscalls bypass them). The UI never says "sandbox"; the README says it is not one and that Windows programs run as the user (WP-4.5.5). The app's "Run Installer…" copy does not say so yet |
| Personal folders and TCC prompts | reduce | `RealDirs`, `Scoped` drives, game files under `$DATA`. The Steam prefix is `Scoped` too, since catalog rev `2026-11-08.1` (DECISIONS 2026-11-08) |
| Games in the Steam prefix | reduce | `Scoped` drives (`steam.toml` `steam_prefix.drives`, DECISIONS 2026-11-08). The "Steam games can read your home folder" disclosure once planned for an `Open` Steam prefix (R20) was never built: no string or code shows it, and nothing reads the drive policy to show one. A catalog rev that sets `drives = "open"` would therefore open the Steam prefix with no disclosure, so such a rev needs the disclosure built first. The runtime receipt is fast-verified before every client start (§9.6) |
| Credentials | prevent | no password field; QR only; refresh token only in the Keychain, never in a plain file (dev builds go through `wtm-keyhelper`); `Secret<T>`; DepotDownloader's unencrypted `account.config` exists only while DepotDownloader is in use, in a 0700 per-account HOME (which does not stop same-user Wine processes, hence the Scoped Steam prefix work), deleted on sign-out; Valve token and ticket files never read. The Steam login name is not a credential but is personal data: a Keychain secret for wintomac's own CM logons, and a 0600 file plus argv only while DepotDownloader is the downloader (§12.1); never logged |
| Keychain helper | reduce | std-only, frozen source; prints the secret only to its parent's pipe; same-user code can run it, just as it can run the CLI |
| Supply chain (crates, npm) | detect | `cargo deny` in `cargo xtask check`; `cargo xtask audit` (advisories + `npm audit --omit=dev`; needs the network) before every milestone merge and release |
| Catalog signing key (M6) | protect | minisign key generated and kept offline by the user; binaries trust a `trusted_keys` list, so a rotation ships a release that trusts old + new, then one that drops the old; a lost key costs one release with a new key |
| A downloaded copy of jmac | disclose | quarantine means "Open Anyway" once; App Translocation is detected and answered with the note "Drag jmac to Applications" (§24) |
| Local endpoints | prevent | package server on 127.0.0.1, random port, allowlisted paths, alive only while provisioning; never `-cef-enable-debugging` outside CI |
| Webview | prevent | strict CSP, no remote scripts, no shell/fs/http plugins, allowlisted commands, `PathRef` |
| Deep links | prevent | confirmation screen for every action |
| D3DMetal licence (EA18380) | comply | user import only, verified `anchor apple`, copied unmodified with `License.rtf`, never bundled or auto-downloaded, excluded from exports by default |
| Experimental renderers (AGPL + Apple MSC) | comply | user-fetched on opt-in, never bundled, never exported |
| Shared exports | disclose | recipients need "Open Anyway"; Sikarugir exports are "this Mac only" until its source is located |
| Diagnostics bundles | prevent | redaction (home → `~`, username → `<user>`, SteamID → salted hash); tokens, `account.config`, `loginusers.vdf` values and game files are never included; the user previews the file list |

**TCC:**
- Microphone and Local Network prompts are possible. The usage strings are in wintomac's, the shims' and the exports' Info.plists [I: a prompt appears rather than a silent deny; checked in M4].
- **Never needed:** Accessibility, Screen Recording (window owner pid and bounds suffice), Automation, Input Monitoring. The controller listing (`GCController` and the IORegistry reads) needs no TCC service and opens no device [M WP-4.5].
- **Firewall.** If the macOS firewall is on, a shim whose game listens may trigger "Accept incoming connections?". A regenerated shim (new cdhash) asks again. This is documented, not suppressed.
- No root, no helper tools, no system setting changes. Installing Rosetta is the user's action.

---

## 18. Diagnostics (`wtm-diag`)

- **`wintomac doctor`** (also `/diagnostics`):
  - environment: macOS build, Rosetta, APFS for `$DATA`, free space, screen lock, displays with refresh rates;
  - integrity: receipts vs trees (fast and full), stale locks, `staging/` leftovers, prefixes without metadata;
  - processes: leaked Wine processes (sweeper dry run), plus processes that map an installed runtime's `ntdll.so` or are its `wineserver` while no session is live (CC-0R1-2), and WindowServer floods in the last 10 min. What live sessions (the sessions journal) and live PrefixHosts (their host claims, `$DATA/journal/hosts`: the Steam client host, a template build, any tool) hold is never a leak, so `doctor --kill-leaks` never ends another process's client or build;
  - lane readiness: provider present, MoltenVK ICD resolvable;
  - Steam: client state and sign-in (the local account record `steam status` reads; never the Keychain, so an unattended `doctor` raises no dialog);
  - the last 5 sessions' outcomes.
- **Canaries:** the spike matrix in miniature through the real planner and supervisor (runtime × renderer × bitness × test app, windowed 320x180, 60 frames, deadline, leak check). It is stored per (macOS build, `artifact_set_hash`), prompted after macOS updates and runtime installs, and never run silently, because it opens windows.
- **Session forensics:** `plan.json`, redacted env, logs, `hud.csv`, outcome, Game Mode timeline, fallback history.
- **Replay:** `wintomac replay plan.json` reproduces a launch on another Mac once `artifacts install` has fetched the plan's artifacts.
- **Escalation per launch,** without changing the prefix: "Run with diagnostics" (`err+all,fixme-all,+coreaudio`, `+loaddll` on request), the Metal HUD, `DXVK_HUD=compiler`.
- **wintomac's own crashes:** panic logs in `crash/`, a notice at the next start, and inclusion in diagnostics bundles (§16.4).
- **Reporting.** "Create diagnostics bundle" ends with a pre-filled issue text (title, macOS build, wintomac version, plan hash). The user files it themselves, and nothing is sent.

---

## 19. Testing strategy (all runnable on this Mac)

| Tier | Command | Needs | When | Gate |
|---|---|---|---|---|
| T0 unit, property, snapshot | `cargo nextest run` | nothing | every commit (< 60 s) | 100% pass; insta snapshots for VDF/acf, PE profiles, plans, recipes, catalog, bindings |
| T1 fake-Wine supervisor | `cargo nextest run -p wtm-supervisor -p wtm-prefix` | `wtm-testkit`'s `fake-wine`/`fake-wineserver` (exit N, hang, spawn children with `WINEPREFIX`, print HUD lines, emit the msync error, WineDbg-style hang) + paused tokio time | every commit | deadlines, stop ladder, re-adoption, sweeper, classification |
| T2 chaos | `cargo nextest run -p wtm-it --features failpoints` | `fail` crate failpoints in fetch, store, prefix and export steps | before milestone merges | every injected crash resumes or cleans (asserted by `doctor`) |
| T3 Wine integration | `cargo xtask it` (= `cargo nextest run -p wtm-it --features wine-it --profile wine`) | artifacts imported from `$DEV/downloads`; `testapps/bin` | nightly on this Mac and before WP merges | canary matrix = `tests/wine/expectations.toml` (an unexpected PASS is flagged too); 0 leaked processes after every case |
| T3n onboarding | `cargo xtask it --network -- -E 'test(onboard_)'` | network; a fresh `WINTOMAC_HOME=$DEV/it/onboard-<run>` (so every runtime path is new and cold) | per milestone from M3 | the onboarding job from an empty root over the real upstream URLs; failpoint and dropped-connection resume; T0 recorded |
| T3f native feel (attended-lite) | `cargo xtask it --fullscreen` | GUI lock, unlocked screen, frontmost focus in a window the user approved | per milestone | shim identity (`lsappinfo`), Game Mode on (notify key = 1 + gamepolicyd log), activation, quit timing, T4/T5; unattended runs assert identity + FullScreenGrant only |
| T4 E2E, no account (attended-lite) | `wintomac bench run --suite no-account` | Xonotic 0.8.6, vkQuake 1.37.0 + LibreQuake, Godot 4.7.2 + godot-benchmarks (`catalog/testgames.toml` `suites`). UZDoom 5.0.3 + Freedoom 0.13.0 keeps only its first-window e2e case, because UZDoom does not play Freedoom's vanilla `DEMO1`; a UZDoom-format demo could bring it back; unlocked screen | from M4, in an approved window | launches, first window, scripted benchmark completes |
| T5 E2E, Steam (attended) | `docs/design/checklists/steam-attended.md` | the user logs in | M2, M3, then per Steam change | each step's recorded result |
| T6 perf | `cargo xtask bench compare <baseline>` | Metal HUD log (`WINEDEBUG=fps` for Apple GL); the game's own FPS where its benchmark reports one (the HUD's rate stops at the display's refresh, `bench/README.md`) | nightly (T4), milestone (T5) | 1 warm-up + 3 runs; cold and warm caches separate; fail at median FPS −7% (the HUD's, and the game's own where the baseline has it) or stutter +25% |
| UI | `npm --prefix app test`, `npm --prefix app run check`, `WINTOMAC_FAKE_CORE=1 WINTOMAC_SELFTEST=ui <app>` | Node | every commit | bindings drift caught by the export test + svelte-check |

**Harness rules** (learned in the spikes; `wtm-testkit` enforces them):
- **One Wine process tree per machine in development.** The freeze on this Mac happened with Wine processes from three spikes alive at once [M S02 §0].
  - Inside one nextest process, the `wine` test group (`max-threads = 1`) serialises cases.
  - Across processes and worktrees, `$DEV/wine.lock` is held for the whole lifetime of every wineserver that a dev or test command starts:
    - by `cargo xtask it`, per case;
    - by the product itself whenever `WINTOMAC_DEV_WINE_LOCK` is set (§7.2). The acceptance preamble sets it, so `import-local` (template + canaries), `template build`, shim pre-warm, `run` and `steam client provision` are all covered.
  - The lock is released only after the leak sweep passes.
- **Lock protocol** for `$DEV/gui.lock` (any **fullscreen** run) and `$DEV/wine.lock` (any Wine run):
  - **Shape.** The lock is a directory made with `mkdir`, so it interoperates with plain `mkdir`/`rmdir` users. An owner file beside it, `<lock>.owner`, holds the pid, `kern.boottime`'s `tv_sec`, worktree and command (CCR-0R.3-1: never the `usec` field).
  - **Waiting.** Waiters poll every 5 s for at most 30 min, then fail and print the owner. A hang is a failure (§1.5).
  - **Staleness.** A lock is stale, and is reclaimed, when its directory predates the current boot (a crash or forced reboot) or when its owner pid is dead.
  - **Tools.** One implementation, `wtm_store::devlock` (re-exported as `wtm_testkit::locks`), serves the product, `xtask` and the harness. `cargo xtask with-lock gui|wine -- <cmd>` holds a lock for a child's lifetime. `cargo xtask locks [--clear-stale]` shows or clears locks. Before `xtask` exists (M0-R), the `wtm_lock`/`wtm_unlock` shell functions in MILESTONES do the same.
  - **Paths** use `$HOME`/`$DEV`, never a quoted `~`: a quoted tilde does not expand, so the lock would never be taken [M S02 §12].
- **Attended-lite cases.** Fullscreen, Game Mode, activation and perf cases (T3f, the T4/T5 gates, the bench) need an unlocked screen and frontmost focus.
  - They run only when the user has approved a time window.
  - Every result records `focus=` (frontmost | user-active-elsewhere | locked | cli).
  - Unattended, R1 passes on "Identified + FullScreenGrant to the shim pid"; `paused` is accepted.
  - Activation (R13) is tested from `frontmost-host`: a tiny AppKit app in `wtm-testkit` (built on `wtm-sys` activation wrappers), launched with `open`, that spawns the case and yields activation as the real app does.
- **Frame budgets.** Windowed: ≤ 300 frames (≤ 120 for experimental drivers). T4 cases: ≥ 600 frames, measured from Game Mode on + 1 s.
- **Dev artifacts.** `wtm-testkit::DevArtifacts` points the runtime and renderer providers at the trees already extracted from sha-verified archives in `$DEV/runtimes` and `$DEV/renderers`, and builds a minimal template on demand. So each WP's Wine acceptance runs in its own worktree before `import-local` lands.
- **Acceptance hygiene.**
  - Gates assert with `test "$(cmd | grep -c X)" -eq N`, never a bare `grep -c`, which exits 1 when the count is 0.
  - A value that is only printed is not a gate.
  - Timings are compared from `--json` fields inside the script.
- **Every child gets a Rust deadline.** No `perl alarm` wrappers in product or test code. Shell helpers that must use perl write `exec { $ARGV[0] } @ARGV or die` [M S05 §8].
- **Before each case:** free memory ≥ 20%. Perf cases also need an unlocked screen and a visible window; otherwise they are skipped with a reason.
- **After each case:** `wineserver -k` + sweep. Any leak fails the case.
- **No Steam login is ever automated.** The Wine Steam client never runs unattended beyond a bounded case.

**Data tests:**
- the catalog: schema, well-formed sha256s, resolvable `requires`, no `redistributable = true` without published source, weekly HEAD check of stable URLs;
- recipes: compile, unknown fields, renderer ids exist;
- migrations: fixtures for every past schema.

---

## 20. The Rosetta cliff and the ARM64 seam

Apple has said macOS 27 is the last full Rosetta release; macOS 28 keeps a games subset [V]. The design keeps the answer in data and seams:

1. **`Translator` on every runtime** (`Rosetta2 | Fex | NativeArm64`). Templates, shims and learned results are keyed by runtime digest, so an ARM64 runtime automatically gets its own of each.
2. **Arch tags on every artifact.** KosmicKrisp becomes eligible exactly when an arm64 lane exists. D3DMetal (x86_64 only) drops out of arm64 chains, leaving vkd3d and VKD3D-Proton arm64 for D3D12.
3. **`SigningIdentity = AdHoc | DeveloperId{team}`** in `wtm-shim` and `wtm-export`. Runtimes may declare `requires_entitlement = "com.apple.developer.cross-architecture-support"`. The planner rejects such a lane unless the configured identity can sign that entitlement. Nothing requires notarization.
4. **Migration across translators** is always `FreshWithUserData`.
5. **Detection:**
   - `catalog/macos.toml` records known-good and known-broken builds;
   - `doctor` notices a new macOS build and offers the canary check;
   - canaries run on macOS 27/28 betas when available.

---

## 21. Recovery playbook

| Change | First signal | Containment | Long-term fix |
|---|---|---|---|
| Windows Steam client update breaks CEF or login | CI-only client boot canary (`-cef-enable-debugging` + `Page.captureScreenshot` of the login page) | users stay on the pinned build (`steam.cfg`); packages cached in `steam/pkgcache` | validate a newer build and ship its manifest via the catalog; dappermint for the Steam prefix; v2 `lsteamclient` bridge |
| Valve's CM refuses old client builds | `connection_log.txt` signature | "Steam needs an update", one-click upgrade to the newest validated manifest | shorter validation cycle |
| QR auth, GetOwnedGames or PICS change | typed error kinds; nightly anonymous PICS probe | cached library stays usable; CM fallback | swap the `SteamAuth`/`LibraryProvider` implementation |
| `appinfo.vdf` format bump | parser error kind | offline hints only | update or vendor `steam-vdf-parser` |
| Gcenx prunes or Sikarugir replaces an asset | sha mismatch; weekly URL check | archives kept in `downloads/`; mirror with sources where allowed | self-built lane (M7) |
| Sikarugir source never appears | — | "this Mac only" exports | M7 self-built lane |
| macOS update breaks a lane or renderer | post-update canary prompt | planner skips known-broken artifacts via `macos.toml`; fallback chain | pin a fixed build via the catalog |
| Rosetta narrows | canaries on betas | `Translator` seam | M9 ARM64 + FEX lane |
| Game Mode heuristics change | Game Mode timeline in forensics; T3f | `LaunchModel` switch per recipe or catalog flag | — |
| D3DMetal licence terminated or layout changes | import validator | fallback chain (vkd3d, DXMT) | — |
| MoltenVK or DXMT regression | canary + T6 on the candidate channel | stays on `candidate` | upstream the fix |
| tauri-specta stalls on rc.26 | resolver failure on a Tauri bump | stay on Tauri 2.12.x | ts-rs + hand-written wrappers |
| A data fix is needed (Steam pin, `macos.toml`, CEF flags, recipes) before M6 | any of the signals above | ship a release; the update check announces it (§24) | the M6 remote signed catalog delivers data without an app release; `min_app_version` asks for an app update when data needs newer code |
| macOS evicts the Rosetta AOT cache (e.g. after an update) | the post-update canary takes cold-path time | re-warm the template and shims on demand | — |

---

## 22. Risk register

| # | Risk | L | I | Mitigation | Check (MILESTONES) |
|---|---|---|---|---|---|
| R1 | DirectShim not identified with Sikarugir's loader (verified on dappermint only) | M | H | `SpawnEmbedded` fallback, then plain spawn | M0-R (spike tooling), regression in WP-1.5 |
| R2 | Windows Steam client: QR login disturbed by the ~62 s CM drop; `-silent` re-login; Steamworks direct launch | M | H | Valve's password field as the user's fallback; `-applaunch` recipe | M2 supervised |
| R3 | acf adoption fails or the client re-downloads | M | M | `WineClientInstall` per title; game files outside prefixes | M2 |
| R4 | steamroom-client cannot log on with our token | M | L | DepotDownloader (+1 persisted scan) | M2 |
| R5 | GetOwnedGames rejects the QR token or misses private profiles | M | M | CM fallback, installed list | M2 |
| R6 | D3DMetal does not load via `WINEDLLPATH_D3DMETAL` alone | M | M | runtime clone with `.so` symlinks (dappermint recipe) | M2 |
| R7 | No GStreamer/MF on Sikarugir → black cutscenes | M | M | the provider's `GStreamer.framework/Libraries` on the dylib path plus `GST_REGISTRY` [M WP-0R.2: FAIL as catalogued, PASS with it]; `cutscenes-mf-missing` → dappermint (macOS 26+) as the escape hatch only, not a default [M WP-1.7: PASS through the product after the pre-warm]; M7 bundles GStreamer | M0-R `mfplay` (done), media pre-warm in WP-1.2 (§9.1), regression in WP-1.7 |
| R8 | WindowServer freeze with several Wine GUI clients (cause unproven) | L | H | PrefixHost ownership, sweeper, leak-fail tests, 1 GUI session, product-held `wine.lock` with stale detection (§19), flood watcher | every Wine milestone |
| R9 | Scoped drives (no `z:`) break installers or launchers | M | L | recipe `drives = "open"`; global flag flip | M3/M4 |
| R10 | Sikarugir provenance (source missing); asset mutation | H | M | sha pins, kept archives, dappermint fallback, "this Mac only" exports | M7 |
| R11 | Rosetta cliff after macOS 27 | H (2027) | H | `Translator`/`SigningIdentity` seams | M9 |
| R12 | Valve CM refuses old pinned client builds | L | H | CI boot canary; prompt pin bumps | M6 |
| R13 | Activation refused → game behind the frontmost app | M | M | yield + activate hand-off; Dock-click note | M1 |
| R14 | Game Mode engage hitch (~0.3 s); export exec race | H/M | L | measure in M4; recipe `export.launch = "spawn"` | M4/M5 |
| R15 | Ad-hoc friction: Keychain and TCC resets per update, "Open Anyway", App Translocation | H | L | replaceable token, stable shim identity, `wtm-keyhelper`, translocation prompt, docs | M3 (WP-3.8), M6 |
| R16 | Dependency churn (specta triple, TS 7) | M | L | exact pins, triple upgrades, ts-rs fallback | — |
| R17 | msync across sleep/wake unverified | M | M | wake handler checks sessions; `msync` signatures | M6 |
| R18 | Disk growth (diverging clones, Steam library, archives) | M | M | refcount GC, archive policy, preflight, `/storage`, external library folders, Time Machine exclusions | M4 (WP-4.10), M6 measurement |
| R19 | Bus factor (Whisky's fate) | M | H | small documented crates, data-driven quirks, CLI parity, upstreaming | ongoing |
| R20 | Steam prefix `Open`: Steamworks games can read the home folder | H | M | Scoped Steam prefix (since catalog rev `2026-11-08.1`); receipt fast-verify; the planned disclosure was never built, so an `Open` rev needs it first (§17) | M3 (WP-3.3) |
| R21 | Steam Cloud saves diverge (DRM-free in own prefix; Auto-Cloud on direct spawn) | M | H | `CloudPolicy`, warnings; Auto-Cloud titles keep the direct spawn (row 40 D1), `-applaunch` is recipe-only (§12.3) | M2 (WP-2.3), M3 (WP-3.1) |
| R22 | Missing redistributables (VC++, DirectX, .NET, XNA) | H | M | dependencies stage, winetricks fallback, the runtimes' own mono/gecko (through the read-only `y:` drive in Scoped prefixes, §9.4) [M WP-1.7: `nethello` PASS through the product] | M1 (`nethello`), M3 (WP-3.1) |
| R23 | Third-party launchers (EA app, Ubisoft Connect, Rockstar, Battle.net) | H | M | detection, "Needs <launcher>" badge, research spike | M4 (WP-4.6) |
| R24 | Keychain prompts block unattended Steam work in development | H | M | `wtm-keyhelper` with a stable cdhash | M1 (WP-1.8a) |
| R25 | Rosetta AOT cache eviction makes T2/T3 cold | M | L | post-update canary timing; re-warm on demand | M6 (WP-6.5) |
| R26 | Disk full mid-job or mid-game | M | M | preflight, `NoSpace`, resumable jobs | M4 (WP-4.10) |
| R27 | Wine processes from several worktrees alive at once (the freeze conditions); locks left behind by a crash | M | H | product-held `wine.lock`, owner files, stale reclaim, bounded waits | M0 (WP-0.1, WP-0.4) |
| R28 | Version skew between old export stubs and a newer CLI | M | M | `launchspec_version`, compatibility tests per release | M3 (WP-3.8) |
| R29 | wineserver assertion in `enum_tcp_connections` under Steam's startup network activity (Sikarugir 11.0_1) orphans every client of the prefix [M WP-0R.4: 1 of 4 fresh first runs, 0 of 3 warm restarts] | M | M | "wineserver died" signature, orphan sweep (§7.5), capped child logs (§7.7), one client restart (§7.6, §12.2 step 9) | WP-1.8b (provision restart), WP-1.5 (sweep, log cap) |
| R30 | wined3d-GL, the D3D8/D3D9 default since CCR-0R.2-2, ignores windowed vsync on Sikarugir (~2,100–2,200 fps for `d3d8tri-gl` [M WP-0R.2]): a sustained GPU load for every D3D8/D3D9 game, on a Mac that once froze under GPU load | M | H | test apps run bounded frames; measure the windowed rate with an unlocked screen (A-lite, `docs/ATTENDED_QUEUE.md`) and wined3d-GL over WineMetalGL's Metal-paced `opengl32` [I]; a frame cap in the plan before the first D3D8/D3D9 game runs (M3). [M WP-1.7: 1,650–4,200 fps with the screen locked, 93–120 fps (paced) through the product with it unlocked; attended row 16 confirms with `focus=frontmost`] **Mitigated for visible windows by WP-3.9:** wined3d-GL draws through WineMetalGL's `opengl32`, p50 8.33 ms / p99 9–10 ms at 120 Hz in 10 D3D8/D3D9 cases [M WP-3.9]; the locked-screen case is [I], `docs/ATTENDED_QUEUE.md` row 23 | WP-1.7 (fps in the matrix), WP-3.9 (the cap) |

---

## 23. Seams for deferred decisions

**DECISIONS' Open section holds only the `deny.toml` advisory ignores, kept for the user's later review; their seam is `deny.toml` itself.** These decided-but-deferred points have explicit seams, so a later answer changes data or a single implementation:

| Item | Seam | What changes per option |
|---|---|---|
| **Apple Developer Program** (revisit 2027) | `Translator`, `SigningIdentity`, `requires_entitlement` | *Stay ad hoc:* ARM64 lanes filtered out; after macOS 28 everything depends on Rosetta's games subset. *Join:* `DeveloperId{team}` in settings; shims and exports sign the arm64 loader with `cross-architecture-support`; the ARM64 + FEX lane and arm64 renderers become eligible; Keychain and TCC resets after updates go away. *Join + notarize:* only the release pipeline changes |
| **Self-built Wine lane** (later milestone) | `RuntimeProvider` + `WineFlavor::SelfBuilt` + catalog provenance | New `catalog/runtimes.toml` entries with `source = published`, `redistributable = true`; templates and validations appear by digest; migration offered per game; exports become shareable. Nothing outside `wtm-runtime`, `build/wine-cx/` and data changes |
| **Export semantics** (decided, user override) | `wtm-export::resolve_mode(game, request)` | Defaults as decided; overrides as §15.1 |
| **D3DMetal acquisition** | artifact `acquisition = "user-import" \| "catalog"` | If Apple's terms ever allow it: a catalog entry replaces the wizard; exports stay governed by `redistributable` |
| **Steam download mechanism** (ours) | `SteamDownloader` + `steam.toml downloader.default` | steamroom (1 scan) / DepotDownloader (+1) / Wine client (needs the client); only `wtm-steam::download` and the login-budget text change |
| **Steam client pinning** | `SteamClientPolicy::{Pinned(build), FollowValve}` | Pinned: package server + `steam.cfg`. Follow: neither; health checks stay |
| **Linux-only approach** (ours; out of scope since 2026-11-22 by the user's change of requirement, §13) | `LinuxRunner` | label (v1) → steamac hand-off (v1) → `KrunRunner` (M8) |
| **Library launch model** | `LaunchModel` per recipe or catalog flag | DirectShim (default) / LaunchServicesStub / SpawnEmbedded / `-applaunch` |
| **Drive policy** | `DrivePolicy` + `defaults.drives` | Scoped (default) / Open |
| **TCC attribution** | `TccAttribution` | Inherit (default) / Disclaim (experimental) |
| **Catalog source** | `CatalogSource` | compiled in (v1) / remote signed with channels (M6) |
| **App release location** (decided 2026-11-04: GitHub Releases; since 2026-11-27 on `dsgallups/jmac`, the public repository DECISIONS decided on, made at WP-4.5.9) | `UpdateSource` | `GithubReleases { repo }` check-and-open-browser / a Tauri updater later, once a signing key has an owner |
| **Steam Cloud handling** | `CloudPolicy` per title + `steam.toml` default | `ViaApi` / `ViaApplaunch` / `NotSynced`, set from the M2 check |
| **Steam prefix drives** | `steam.toml` `steam_prefix.drives` | scoped (since catalog rev `2026-11-08.1`, DECISIONS 2026-11-08) / open (with a later rev) |
| **Secret storage backend** | `SecretStore` | Keychain in-process / through `wtm-keyhelper` |

---

## 24. Distribution, updates and uninstall

- **Release artifact.** `cargo xtask release` is run by a human, never in agent builds. It:
  1. builds with `--bundles app` and the `release` profile;
  2. signs ad hoc, inside-out;
  3. checks `codesign --verify --deep --strict`;
  4. packs `<name>-<ver>-arm64.zip` (the product's name, `jmac` since WP-4.5.10) with `ditto -c -k --norsrc --noextattr --noacl --keepParent`, so the zip has no AppleDouble entries and survives `/usr/bin/unzip` (G23), plus a `SHA256SUMS` file.

  Its preflight, bundle checks and `$HOME` scan are in `xtask/src/release.rs`'s module docs, and the steps around it (version, tag, upload) in `docs/design/release-runbook.md` (WP-4.5.3). There is no DMG, so no Finder "drag to Applications" window. Releases are published on GitHub Releases (§23), which the update check reads.
- **First run of a downloaded copy.**
  - **Quarantine.** The browser quarantines the zip, and macOS 15+ blocks the app once. The README and the release notes show System Settings ▸ Privacy & Security ▸ Open Anyway; the README also links Apple's guide mh40616. The screenshots for macOS 15 and 26 that gap map G3 asks for are still owed; they can come from WP-4.5.7's downloaded-copy run.
  - **Translocation.** At start, wintomac calls `SecTranslocateIsTranslocatedURL` (in `wtm-sys`). Translocation breaks the sidecar paths, the `wintomac://` registration and the `$DATA/bin` CLI copy. So a translocated copy (run from `~/Downloads` or from a disk image) shows one note at the top of the window, "Drag jmac to Applications": quit jmac, drag it into the Applications folder in Finder, then open it from there. Its buttons are "Not Now" (hidden until the next start) and, when macOS names the original's place, "Show in Finder".
    - The SPI is resolved with `dlsym` (not linked); a path-shape check covers a macOS without it.
    - jmac never moves, copies or relaunches itself (WP-4.5.8). Measured 2026-11-29 on macOS 27.2.1 in the downloaded-copy run of WP-4.5.7 (`docs/design/supervised/m3-release.md`, ATTENDED_QUEUE row 21): a move the app makes itself does not end translocation (0.4.0's own move put the bundle in `/Applications` and the reopened copy still ran from the temporary place), and a move the user makes in Finder does. So jmac only asks for the drag. This answers the [I] that stood here.
    - The decision has two outcomes: not translocated, nothing; translocated, the note (`dragInFinder { original }`), whatever folder the original is in. A `$DATA/cache/app-move.json` left by a build that still moved itself is ignored.
    - The README asks users to drag the app into Applications in Finder before its first start, and says what to do when the note shows for a copy that is already in Applications (drag it out and back in).
  - **Dev builds.** Locally built copies are never quarantined or translocated, so they never show this note, and nobody needs to drag anything in development.
  - WP-4.5.7 verifies the downloaded-copy flow on this Mac, attended, in the user's own account (DECISIONS 2026-11-26).
- **Update check, no self-updater.** A Tauri updater needs a long-lived signing key with an owner and a rotation plan, and v1 has neither.
  - Instead, a configured `UpdateSource::GithubReleases` checks the latest release at most daily and on "Check now".
  - A newer version shows "jmac <ver> is available", with release notes and an "Open download page" button.
  - Settings can switch the check off. The request carries no identifiers, and nothing else is sent.
    - The request carries exactly `Host`, `User-Agent: wintomac` (no version), `Accept: application/vnd.github+json` and `X-GitHub-Api-Version`. Drafts and non-semver tags are skipped; a candidate build checks both channels. HTTP 404 (a private or missing repository) is "Couldn't check for updates", never "up to date" (WP-4.5.2, G32); 403/429 is a network error (rate limiting).
    - The release location is a compiled-in constant (`SHIPPED_LOCATION` in `services/update.rs`: `GithubReleases` on the repository DECISIONS names). `RELEASE_LOCATION` is `None` only in unit tests, which never go online.
- **Data-only fixes before M6.** Catalog pins, `macos.toml`, CEF flags and recipes are compiled in. A data fix therefore ships as a normal release, and the update check announces it. From M6 the remote signed catalog delivers data without an app release.
- **Versioned seams.**
  - `CONTRACT_VERSION`: UI ↔ core;
  - `launchspec_version`: stub ↔ CLI (§15.5);
  - store schema N/N−1 (§5 rule 6);
  - `catalog_rev` with `min_app_version`.

  `$DATA/bin/jmac`, a link to the app's multi-call binary, is refreshed at every app start (an old `$DATA/bin/wintomac-cli` from a build before WP-4.5.10 is left alone and still starts the CLI). A standalone export keeps its stub forever, so the CLI keeps emitting every `launchspec_version` that a shipped stub reads.
- **Uninstall.** See §8.5; the built-in one is WP-6.8 (M6). Until then the README ("Uninstalling") documents the manual equivalent:
  1. sign out of Steam in the app, which deletes both Keychain items of §12.1;
  2. `lsregister -u` each `$DATA/shims/*.app`;
  3. remove the app, `$DATA`, the production log folder, the three folders macOS keeps under the bundle id (`~/Library/{Application Support,Caches,WebKit}/<bundle id>`, which RUN-7 of the gap map found), the per-bundle-id files macOS usually makes for a WebKit app if they exist (`~/Library/Preferences/<bundle id>.plist`, `~/Library/HTTPStorages/<bundle id>`, `~/Library/Saved Application State/<bundle id>.savedState`; not yet seen on a production root: WP-4.5.7's run checks them), and the `~/.local/bin/jmac` link only when it leads to `$DATA/bin/jmac` (the app never replaces a different one, WP-4.5.2);
  4. without a sign-out, delete each item of the production Steam service (`SecretKey::STEAM_SERVICE`; `security delete-generic-password -s` matches that exact service and removes one item per call). Never by label: a release build on a scratch `WINTOMAC_HOME` root writes the same label, "jmac Steam sign-in", under its `….steam.dev-<sha8>` service (§12.1).

---

## Appendix A: default launch, concretely (Fallout Shelter, Steamworks, D3D11 x64, Unity)

```text
model    = DirectShim
program  = $DATA/shims/fallout-shelter-67e29fb3.app/Contents/MacOS/fallout-shelter
argv     = ["S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"]   (Steam prefix maps S: → $DATA/steam/library)
cwd      = $DATA/steam/library/SteamLibrary/steamapps/common/Fallout Shelter
env      = HOME USER LOGNAME TMPDIR LANG=en_US.UTF-8
           PATH=$DATA/artifacts/runtimes/sikarugir-11.0_1-67e29fb3/wswine.bundle/bin:/usr/bin:/bin:/usr/sbin:/sbin
           WINEPREFIX=$DATA/prefixes/steam-local-67e29fb3/pfx   WINESERVER=…/wswine.bundle/bin/wineserver
           WINEDEBUG=-all  WINEMSYNC=1  SikarugirAppWine11=1  WINEARCH=wow64
           WINEDLLOVERRIDES=winemenubuilder.exe=d;winedbg.exe=d;d3d11,dxgi,d3d10core=b
           WINEDLLPATH_DXMT=$DATA/artifacts/renderers/dxmt-0.80-8f260e36/v0.80
           DYLD_FALLBACK_LIBRARY_PATH=$DATA/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib:…/wine/lib/GStreamer.framework/Libraries:/usr/lib
           GST_REGISTRY=$DATA/cache/gstreamer/sikarugir-11.0_1-9909b486/registry.x86_64.bin
           VK_DRIVER_FILES=$DATA/artifacts/renderers/moltenvk-1.4.2-f95765a6/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json
           SteamAppId=588430  SteamGameId=588430
prefix_ops = [RegistryDelta(Mac Driver: RetinaMode unchanged → none)]   qos = UserInteractive
chain    = [dxmt-0.80 (EnvPrepend), dxvk-macos-1.10.3 (EnvPrepend dxvk) + moltenvk-1.4.2]
```

1. The detail page has warmed the Steam client.
2. Play gates on `ActiveUser`, then spawns the shim.
3. DXMT presents at FL 11_1 through Metal, the window goes level-raised fullscreen, and wintomac hands over activation.
4. Game Mode turns on, and the Dock shows "Fallout Shelter" with its icon.
5. Quitting removes the Dock entry within a second. The client idles out after 10 minutes.
