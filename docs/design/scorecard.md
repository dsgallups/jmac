# Architecture scorecard: proposals A, B, C

- **Date:** 2026-11-01. **Author:** chief architect.
- **Inputs:** [proposal A (native feel)](proposal-a-native.md), [proposal B (fastest to playable)](proposal-b-mvp.md), [proposal C (robust)](proposal-c-robust.md), [DECISIONS](../DECISIONS.md) (re-read: Open = "None right now"), [research digest](../research/00-digest.md), spikes [01](../spikes/01-runtime.md)–[05](../spikes/05-toolchain.md).
- **Outcome:** **C wins as the skeleton**, by one point. A's launch path and native-feel targets are grafted almost unchanged, and B's staging decides the milestone order (risk first, Steam early, CLI first). The result is [ARCHITECTURE.md](../ARCHITECTURE.md) and [MILESTONES.md](../MILESTONES.md).

## 1. What all three already agree on

These facts come straight from the spikes. No proposal disputes them, so they were never in play for scoring:

- Sikarugir `WS12WineSikarugir11.0_1` is the CX primary lane. Its quirks (`SikarugirAppWine11=1`, the Gcenx 11.21 dylib provider that must reach both `wine` and `wineserver`, and a mandatory `VK_DRIVER_FILES`) are data, not code.
- Runtimes live at content-addressed paths that never move, because the Rosetta AOT cache is keyed by path.
- A prefix is an APFS clone of a settled template (0.27 s). Sync mode is a per-prefix invariant. WineDbg is always disabled.
- Renderers use four install strategies (CX `WINEDLLPATH_*` prepend, add-only `WINEDLLPATH`, `system32` symlinks plus `=n,b`, runtime clone). MoltenVK 1.4.2 is pinned on every lane. D3D9 defaults to wined3d-Vulkan. wined3d is never a D3D10/11 fallback.
- One `PrefixHost` actor per prefix owns its wineserver, builds all of its env, and sweeps leaked processes. Logs go to files, not pipes. Stop never uses Apple Events.
- Library launches `posix_spawn` a per-game shim whose `CFBundleExecutable` is the Wine loader (M2 model: Game Mode on, wintomac keeps pid and stdio). Exports use the LaunchServices stub with wait-then-`exec` (M1 model).
- Steam: keyless QR sign-in with `platform_type=1`, refresh token in the Keychain, pinned Windows client served by a localhost HTTP/1.1 package server plus `steam.cfg`, health read from log files.
- Workspace: virtual Cargo workspace, Tauri-free core, tauri-specta `=2.0.0-rc.26` triple, TypeScript 6.0.3, `bundle.targets = ["app"]`.

## 2. Scores (1–10)

| Criterion | A: native feel | B: fastest to playable | C: robust |
|---|---|---|---|
| Native feel | **9** | 7 | 7 |
| Time to first playable Steam game | 5 | **9** | 4 |
| Robustness and maintainability | 7 | 6 | **9** |
| Parallelizability across teams | 8 | 8 | **9** |
| Testability on this Mac | 8 | 8 | **9** |
| Fidelity to DECISIONS and spike measurements | **8** | 7 | **8** |
| **Total (unweighted)** | 45 | 45 | **46** |
| Weighted (native feel ×1.5, robustness ×1.25, fidelity ×1.25, others ×1) | 53.25 | 51.75 | **53.75** |

C comes out ahead under both weightings, but the margin is small, so the grafts matter as much as the winner.

## 3. Rationale per criterion

### Native feel: A 9, B 7, C 7

- **A** is the only proposal that turns the spike numbers into acceptance budgets (T1–T11):
  - "Add game" ≤ 1 s;
  - Play → process ≤ 0.5 s with a warm server;
  - HUD p50 = 1 refresh;
  - Game Mode on ≤ 1 s;
  - quit leaves no leaks.

  It also adds the levers that move those numbers:
  - **speculative wineserver warm** when a game page opens (1.4 s → 0.35 s, S01 Q2);
  - `posix_spawn` with **user-interactive QoS**, so games never inherit a background Tokio worker's QoS;
  - **per-launch registry deltas**, so RetinaMode and the modifier keys work per game even in the shared Steam prefix;
  - **all OpenGL to WineMetalGL**, which paced at 8.33 ms where Apple GL showed 17–24 ms p99 (S02 §10);
  - a Controllers screen;
  - a Game Mode chip;
  - Mac-native UX rules: native menu, Dock badge, no Wine vocabulary on the main surfaces.
- **Why not 10:** A's "D3D12 → engine DX11 switch → DXMT before vkd3d" is an inference that A itself flags. A also removes `z:` from every template, Steam prefix included, before anyone has verified it.
- **B** has the same launch mechanics in its slice (shim, activation, Game Mode), but pushes the polish (Retina, modifier keys, HUD stats, controllers, self-healing) to M4.
- **C** has the mechanics and good hygiene (RealDirs user folders, canary probes), but no latency budgets and no warm-server path. It also keeps Apple GL as the default for GL ≤ 4.1 on non-Sikarugir lanes.

### Time to first playable Steam game: B 9, A 5, C 4

- **B** reaches a Steam game in about 10 days. In its slice, the Windows client is both store and downloader, a path the spikes have already shown to render the login window on Sikarugir. B also puts the attended Steam gates (S1/S2) at the *start* of M2 and M3.
- **A** reaches Steam in its M3, after an M1 build-out of 2–3 weeks and an M2 "first light". Its default download path also depends on unproven tracks (steamroom, or DepotDownloader seeded with our token).
- **C** reaches Steam only after M1 (one test app done right, chaos tests included) and M2 (local games feel native).

### Robustness and maintainability: C 9, A 7, B 6

- **C** is designed for crash-only operation:
  - the filesystem is the source of truth and SQLite is a rebuildable index;
  - installs and exports are journaled transactions (verify → staging → post-verify → atomic rename → receipt), tested with failpoints;
  - `plan()` is a pure, hashable function, so any session can be replayed;
  - `PrefixEnv` makes msync mismatches unrepresentable;
  - the dependency graph is enforced by `cargo xtask deps`, and only `wtm-sys` may use `unsafe`;
  - it has a recovery playbook for Valve, Apple and upstream changes, and provenance-driven licence rules.
- **A** has strong session re-adoption, snapshots and a profile-revision migration, but less transactional discipline.
- **B** is pragmatic: a read-only store, tree hashes and `flock`. It has no journal, and it uses the whole 851 MB Gcenx tree as the provider in the slice.

### Parallelizability: C 9, A 8, B 8

- **C** splits even the shared files by domain: `wintomac-core/src/{api,services}/<domain>.rs` and `wintomac-cli/src/cmd/<domain>.rs` each belong to one WP, and each catalog TOML file has a single owner. That removes the integrator bottleneck that A's single `ipc.rs` and B's WP0-owned core would create. Every seam trait has a fake from day one, and each WP writes an interface note.
- **A** has eight truly parallel M1 worktrees and a `FakeCore` for the UI (grafted).
- **B** has ten WPs with per-WP migrations and per-WP integration-test file prefixes (grafted), but its slice runs along a serial critical path.

### Testability on this Mac: C 9, A 8, B 8

- **C** adds a fake `wine`/`wineserver` binary, so supervisor logic is tested without Wine. It also adds failpoint chaos tests, `wintomac replay plan.json`, and a canary matrix stored per (macOS build, artifact set).
- **A** contributes `tests/wine/expectations.toml`, generated from the spike's `summary.tsv`; an unexpected PASS is flagged too (grafted). It also adds a fullscreen native-feel tier.
- **B** contributes CLI-first development (`wintomac plan`/`run`), the `crashtest`/`nowindow` test apps and the `wine.lock` rule (all grafted).

### Fidelity: A 8, C 8, B 7

- **A** follows the spike data closely. Two minuses:
  - track B writes our refresh token into DepotDownloader's unencrypted `account.config`, against the spirit of "token only in the Keychain";
  - it removes `z:` everywhere without verification.
- **C** is faithful too. Two minuses:
  - its catalog sketch uses `bin/wine` as the loader path, where spike 04 requires `lib/wine/x86_64-unix/wine`;
  - it adds signing infrastructure for a catalog that v1 bundles anyway.
- **B** also follows the spikes, but three choices cost it:
  - it makes the most fragile component, the Windows client (possibly implicated in the WindowServer freeze), the critical path of the slice and its default downloader, against research approach B;
  - it pushes D3DMetal import to M6;
  - it does not deliver "ship every viable backend" until late.

## 4. Grafts

### From A (native feel): adopted

- Native-feel targets T1–T11 as milestone gates (ARCHITECTURE §11.1).
- Speculative wineserver warm (`-p30`) when a game page is visible.
- Raw `posix_spawn` with `QOS_CLASS_USER_INTERACTIVE`, `POSIX_SPAWN_SETPGROUP` and `POSIX_SPAWN_CLOEXEC_DEFAULT`.
- Per-launch `reg_delta` for RetinaMode, LogPixels and the modifier keys.
- All OpenGL → WineMetalGL; Apple GL only as a fallback for legacy GL ≤ 4.1.
- Library shim bundle IDs `…wintomac.lib.<slug>`, separate from the export IDs `…wintomac.game.<slug>`.
- Session end decided by process class (system / steam / game), read through `KERN_PROCARGS2`. This handles launcher hand-offs and the shared Steam prefix.
- Activation hand-off from wintomac to the game.
- Game Mode state in the UI.
- `CoreApi` trait plus `FakeCore`, so the UI ships in parallel.
- Mac-native UX rules and the screens list.
- `tests/wine/expectations.toml` generated from the spike's `summary.tsv`.
- The `synctest` microbenchmark on every runtime pin change.

### From A: rejected

- Seeding DepotDownloader with our token (unencrypted token on disk).
- `z:` removal in the Steam prefix.

### From B (fastest to playable): adopted

- **Milestone order:**
  - risk burn-down first;
  - the supervised Steam and GPTK session as early as the tooling allows;
  - first playable Steam game in M3, before export and polish;
  - CLI before UI for every feature.
- `wintomac plan` with provenance as the main debugging tool.
- At most one GUI game session by default; the Steam client does not count.
- `wine.lock` for windowed Wine GUI runs across worktrees.
- `crashtest.exe`/`nowindow.exe` test apps.
- Per-WP SQLite migration files and integration-test file prefixes.
- `store import-dev` (here: `artifacts import-local`) to adopt the spike downloads.
- The Gcenx tree as the in-library dylib provider; a trimmed `sik-deps` derived only for exports.
- Exports' state outside `$DATA`, so it survives "remove wintomac data".
- The Windows-client downloader kept as a proven per-title fallback.

### From B: rejected

- The Windows client as the default library and downloader.
- D3DMetal in M6. It moves to the supervised session and M4.

### From C (robust): adopted as the base

- The crate set and the enforced dependency graph.
- `wtm-sys` as the only `unsafe` crate.
- Catalog-as-data with one owner per file.
- The filesystem as source of truth and SQLite as an index.
- The install transaction table.
- The pure `plan()`/`advance()` with `Rejection` reasons.
- `PrefixEnv` and `EnvSet` with the SIP guard.
- The journal and re-adoption with pid start times.
- The offline hive editor.
- `DrivePolicy::Scoped` for game prefixes (`Open` for the Steam prefix), flippable by one catalog flag.
- `UserDirPolicy::RealDirs`.
- Game files in a shared Steam library outside prefixes, so the Steam prefix is disposable.
- Lazy Steam-client provisioning.
- The licence guard for shareable exports.
- The `Translator`/`SigningIdentity` seams.
- The test tiers T0–T6, including the fake Wine binary and failpoints.
- The recovery playbook.
- The IPC contract rules: closed `ErrorKind`, `CONTRACT_VERSION`, opaque `PathRef`.

### From C: changed

- The v1 catalog and recipes are compiled into the binaries and validated at build time. Signing (minisign) arrives with the remote catalog in M6, behind the `CatalogSource` seam.
- The loader path is `lib/wine/x86_64-unix/wine`.

## 5. Decisions the synthesis had to make (none were Open items)

| Question | Proposals | Decision | Why |
|---|---|---|---|
| D3D12 x64 without D3DMetal | A: DX11 switch → DXMT first; B/C: vkd3d first | Table default **vkd3d**. The UE4/UE5/Unity **engine profiles** put the DX11 switch → DXMT first | vkd3d is measured (FL 11_0, real adapter on Sikarugir). The DXMT route is Metal-direct, and those engines ship a D3D11 path. Data decides; the Ghostrunner Demo benchmark in M4 can flip the profiles |
| D3D10/11 fallback order | A: DXMT → D3DMetal → DXVK; B/C: DXMT → DXVK → D3DMetal | DXMT → DXVK-macOS → D3DMetal (x64) | Follows spike 02 §13's verified order; D3DMetal is still untested |
| Library downloader | A: steamroom → seeded DD → DD QR → client; B: client first; C: steamroom → DD → client | **steamroom-client** default; DepotDownloader (+1 QR) fallback; Wine client per title | Fewest logins. The M2 supervised session confirms it; the catalog can flip the default without code |
| Concurrency | B: 1 game; C: soft cap at 3; A: none | 1 GUI game by default, overridable to 2 | The only freeze on this Mac had several Wine GUI clients alive at once |
| Standalone export of game files | A: reference; B: clone into the bundle | Clone into `Resources/game` by default (APFS, ≈0 B) | "Runs without wintomac installed" (DECISIONS) |
| Standalone override of a Steamworks game | A/B: still uses the shared Steam prefix; C: own Steam prefix | Embedded runtime and files, but launches into wintomac's Steam prefix through `export-prepare`. The sheet states it | Steamworks needs the logged-in client in the same wineserver, and a std-only stub cannot provision a client |
| Data root in dev | A: `wintomac-dev/`; B: `wintomac-dev/home`; C: `wintomac-dev` | `wintomac-dev/home` (debug), `wintomac-dev/it/<run>` (integration tests); `import-local` adopts `wintomac-dev/downloads` | Avoids colliding with the spike layout while keeping every download under `wintomac-dev` |

## Revision log

- **Date:** 2026-11-01. **Author:** chief architect.
- **Scope:** ARCHITECTURE and MILESTONES v1 → v1.1, plus CLAUDE.md, answering [critique-completeness](critique-completeness.md) (C#) and [critique-feasibility](critique-feasibility.md) (F#).
- **Checks before accepting the critics' claims:**
  - [DECISIONS](../DECISIONS.md) re-read: Open is still "None right now".
  - **F9 confirmed.** S04 §3.3 shows `fs-m2-LoaderMain` at HUD p50 8.33 ms and p99 25.00 ms.
  - **F11 confirmed.** S03 shows r4 falling back silently, r6 verified on a bootstrapped install only, and stage 1 of a fresh install never tested. `$DEV/downloads/steam-client-manifests/win64-8307b173261b.vdf` is the 1791918634 manifest, and its packages are in `$DEV/downloads/steam-client-pinned/1791918634`.
  - **F12 holds, with a small correction.** `summary.tsv` has 34 Sikarugir rows (5 fullscreen), not 33. The 17.0 s cold `wineboot` is from S01 Q2.
  - **F5 tooling.** `spikes/native-feel/env.sh` is hard-wired to dappermint, so the R1 check needs an adapted copy.
  - **C2 mono/gecko.** wine-mono 10.4.1 and wine-gecko 2.47.4 ship unpacked in Sikarugir's and Gcenx's `share/wine/` (seen on disk today).
  - **C8 audio.** "audio" really does appear 0 times in v1.
  - **Machine state.** No stale `gui.lock`/`wine.lock` and no Wine processes were found after today's forced reboot.

### Feasibility critique

| # | Sev | Issue | Resolution | Where |
|---|---|---|---|---|
| F1 | blocker | Wine safety envelope misses parallel worktrees; `mkdir` locks hang after a crash; the brief's quoted `~` never expands | New lock protocol: `mkdir` lock + `<lock>.owner` (pid, boot time), 30-min bounded wait, stale reclaim by boot time or dead pid, still compatible with plain `mkdir`/`rmdir`. `cargo xtask with-lock` / `locks`; `wtm_lock` shell functions for M0-R. `$DEV/wine.lock` is held for the life of **every** wineserver a dev or test command starts (`WINTOMAC_DEV_WINE_LOCK`, honoured by the product), covering `import-local`, `template build`, `run` and `provision`. The brief's tilde problem is flagged to the orchestrator. Kept `mkdir` rather than `flock(1)`, which macOS does not ship and which would not interoperate with agents using the brief's `mkdir` protocol | ARCH §7.2, §19; MILESTONES "Safety rules", WP-0.1, WP-0.4; CLAUDE rule 5 |
| F2 | blocker | No model trait for long-lived processes; the dependency graph forbids what WPs consume; cross-team types only named; `SessionKind::Export` missing | `model::PrefixProcesses` (spawn/run_tool/reg_import/stop), implemented by the supervisor and consumed by Steam and Prefix. The core `sessions` service is the only composer of shim + plan + supervisor. Icons flow as `model::IconImage`. §3.2 allow-list corrected. Full sketches of `PlanInputs`, `PrefixOp`, `InstalledRuntime`, `ResolvedRequirements`, `WineTool`, `PrefixHandle`, `ToolOutput`, `ProcessSpec`, `StartedProcess`, `SessionIo`, `SteamNeeds`, `Deadlines`, `DepotRequest`; M0 exit requires full definitions + contract tests. `SessionKind::Export(ExportMode)` added | ARCH §3.2, §4; MILESTONES M0 exit 6, WP-0.2, WP-1.5 |
| F3 | major | Exclusive paths not disjoint (bindings, shared roots, xtask main, wtm-it); M4 split logic | M0 pre-declares every shared root (wtm-sys modules, api/services `mod.rs`, full clap tree, every xtask stub in its own file, wtm-it features). `bindings.ts` is generated and owned by no team: the WP that changes a DTO regenerates and commits it. DTO changes are logged in `contract-changes.md`. WP-4.2's planner part moved to WP-4.1 | MILESTONES "Ownership rules", WP-4.1/4.2; ARCH §16.3 |
| F4 | major | P1 labels hide a serial chain; M0/M1 calendar and sizes don't add up | P1/P2 redefined (P1 must accept in its own worktree). `wtm-testkit::DevArtifacts` over `$DEV/runtimes`/`renderers`. WP-1.3 split into 1.3a/1.3b and WP-1.8 into 1.8a/1.8b. M0 shared with Quality, Compat and UI after Core's day-4 draft (new WP-0.6). Calendar recomputed from critical paths: M0 2–3 wk, M1 4–6 wk, M3 3–4 wk, M4 4 wk; first Steam game ≈ weeks 7–14 | MILESTONES calendar, M0, M1 |
| F5 | major | Risk front-loaded in order but not in time | New **M0-R** week in parallel with M0 on spike tooling: R1 on Sikarugir, `mfplay` + `d3d8tri`, `wineboot -u`, fresh-install pin with 1791918634, and an optional early supervised sitting. M1 re-runs each answer through the product as regression | MILESTONES M0-R |
| F6 | major | Fullscreen, activation and Game Mode gates can't run unattended | "Attended-lite" class (unlocked screen, approved time window, `focus=` recorded). Unattended R1 passes on Identified + FullScreenGrant. R13 tested from `frontmost-host`. The bench and M4 exit 2 are A-lite | ARCH §11.1, §19; MILESTONES WP-1.5, M4 |
| F7 | major | M2 uses a weak Steamworks title; revocation kills the token mid-plan; private-profile toggle | Fallout Shelter 588430 is primary; 356670 is a D3D8 smoke test. Steamworks status confirmed by a manifest-only scan. Revocation moved to the last attended step (WP-6.4). Privacy toggle optional and user-performed. Red Eclipse 2 `oslist` checked | MILESTONES M2, M3 exit 2, WP-6.4 |
| F8 | major | Keychain prompts block unattended Steam work (cdhash per build) | `wtm-keyhelper`: std-only, frozen source, so its cdhash and the item ACL stay stable; dev builds reach the Keychain only through it; M6 measures whether release builds should use it too. Non-production roots use their own Keychain service, so scratch tests never touch the dev token. **Rejected:** the dev plaintext 0600 secret file (see below) | ARCH §12.1, §17; MILESTONES WP-1.8a, WP-6.5 |
| F9 | major | T4 contradicts the only fullscreen Game Mode measurement | T4 = steady state from Game Mode on + 1 s, ≥ 600 frames; the hitch stays T5's | ARCH §2, §11.1, §19; MILESTONES WP-4.2, M4 exit 3 |
| F10 | major | M3/M5/M6 need unowned crate changes; CLI output keys undefined | New WP-3.9 (Graphics: Steam-prefix routing, DOS paths, `SteamNeeds`, reg deltas, `explain` keys) and WP-5.8 (Export-kind planning). Failpoints belong to code owners; WP-6.1 owns the registry and files requests. Output contract frozen in `docs/design/interfaces/cli.md` with per-command snapshots; ARCH §16.5 lists every key the gates use | ARCH §16.5; MILESTONES WP-0.3, 3.9, 5.8, 6.1 |
| F11 | minor | Steam-pin acceptance passes falsely; fresh-install override labelled [M] | Acceptance uses the non-live 1791918634 on a scratch Steam prefix and asserts `Client version`, `source = '-overridepackageurl'` and no CDN fetch. The fresh-install path is relabelled [I] until M0-R | ARCH §2, §12.2 step 9; MILESTONES WP-0R.4, WP-1.8b |
| F12 | minor | Numeric gates contradict measurements; `grep -c` and print-only gates | Template ≤ 45 s cold (a fresh `WINTOMAC_HOME`, so it can be re-measured) and ≤ 30 s warm. `.app` budget 40 MB, measured, with a multi-call fallback decided at WP-1.10. "≥ 100 cases" replaced by the mapped spike rows (34 Sikarugir) + `new` cases. Every gate asserts with `test … -eq N`; T1–T3, T7, T8 asserted from output keys | ARCH §11.1, §16.4, §19; MILESTONES WP-0.4, 1.2, 1.5, 1.7, 1.9, 2.4, 3.7, 6.6 |

### Completeness critique

| # | Sev | Issue | Resolution | Where |
|---|---|---|---|---|
| C1 | blocker | No release, install or update path; compiled-in data can't reach users; Gatekeeper and translocation unverified; no stub/CLI versioning | New ARCH §24. `cargo xtask release` (zip + SHA256SUMS, human-run, no DMG). Translocation detection with "Move to Applications" (never shown for dev builds). Check-and-open-browser update check behind `UpdateSource` (off until a release location exists). Data fixes ship as releases until M6. `launchspec_version` + `stub_reads` with an old-stub compatibility harness. New WP-3.8 (Export team) with an attended downloaded-copy check | ARCH §0.13, §15.5, §23, §24; MILESTONES WP-3.8, M3 exit 10 |
| C2 | major | Steam games' redistributables never installed; mono/gecko undecided | Dependencies stage: `installscript.vdf`/`_CommonRedist` → `RedistStep`s via `catalog/redists.toml`, snapshot first, registry `done_if`, "Needs: <name>" for unknowns; winetricks for the rest. mono/gecko come from the runtimes (verified on disk); `nethello.exe` checks for no addon dialog. M3 exit 8 needs one real title with redistributables | ARCH §2, §8.2, §12.2 step 6; MILESTONES WP-1.7, 2.3, 3.1, 3.4 |
| C3 | major | Cloud saves, DLC/language, update ownership, native-Steam coexistence | New ARCH §12.3 with `CloudPolicy` (ViaApi / ViaApplaunch / NotSynced + warning), set from M2 checks. `DepotRequest.dlc/language/branch`. `AutoUpdateBehavior = 1` + per-app `steamapp-<id>.lock`; update ownership recorded per install. Coexistence test in M3 | ARCH §4, §12.2, §12.3; MILESTONES WP-2.3, 3.1, M3 exit 11 |
| C4 | major | Steam prefix is `Open` and can read `$DATA`, `dd-home`, home | Stated honestly in §0, §9.4, §17 and the UI. Runtime receipts fast-verified before each client start. `dd-home` exists only while DepotDownloader is in use. M3 tests a Scoped Steam prefix and flips `steam_prefix.drives` by data. `npm audit` added via `cargo xtask audit`; minisign key management specified | ARCH §0, §9.4, §9.6, §17; MILESTONES WP-3.3, 6.2, 6.6 |
| C5 | major | Storage only for artifacts | ARCH §5 "Storage": preflight on every writing job with a 5 GB reserve and `ErrorKind::NoSpace`; ENOSPC → `Interrupted`; `/storage` view + purge; external library folders (`libraries.toml`, one drive letter each); `steam adopt`; Time Machine exclusions; `.metadata_never_index`; iCloud warning. "Data location" removed (rule 9). New WP-4.10 | ARCH §5, §16.2; MILESTONES WP-4.6, 4.10, M4 exit 9 |
| C6 | major | Recovery stops at our own transactions | `SteamVerify`; `last-good` snapshot + restore on hive-parse failure; IPC `prefix_reset`, `snapshots_list`, `steam_client_repair`; DRM, launcher and disk-full signatures classified **before** renderer advance; `MigrateSaves` on routing change; eight new §7.6 rows | ARCH §7.6, §9.5, §10.5, §12.2 step 14, §16.3; MILESTONES WP-1.3b, 3.1, 3.3, 3.9 |
| C7 | major | First run on a clean machine never gated | T0 target (≤ 3 min + download time). M3 exit 7: empty data root → first Steam game playing, from the UI, over the network, timed. T3n onboarding tier with failpoint and dropped-connection resume. Defined path per doctor failure in `/welcome` | ARCH §11.1, §16.2, §19; MILESTONES WP-3.5, 3.6, M3 exit 7 |
| C8 | major | Audio, mouse, display-mode changes, HDR, notch missing | §11.4 rows for each + T12 audio. `audiotest.exe` and `inputtest --mouse` (WP-1.7); mouse and audio checks in WP-2.5; display-mode, HDR and notch experiments in WP-4.2; mouse knobs planned in WP-4.1 | ARCH §11.1, §11.4; MILESTONES WP-1.7, 2.5, 4.1, 4.2 |
| C9 | major | "Every backend" never proven on real games | M4 exit 8: real-title matrix per Stable-tier renderer (FFXVI Demo for D3DMetal, Fallout Shelter, Alien Swarm, Spooky's D3D8, Red Eclipse 2/Xonotic, vkQuake, Desk Job Windows D3D11 + `-vulkan`, Godot D3D12, a DirectDraw title or a recorded gap), with `[[tested]]` rows | MILESTONES M4 exit 8, WP-4.3, 4.4 |
| C10 | major | M8 unscheduled; adds a third login | Go/no-go gate after M6, fed by a new research WP-8.0 (token reuse, image size, build feasibility). Login row (4) in §12.1. M8 exit covers disk, controller, audio, Game Mode and Red Eclipse 2 Linux | ARCH §12.1, §13; MILESTONES calendar, M8 |
| C11 | major | Third-party launchers and anti-cheat data | `catalog/launchers.toml`, `NeedsLauncher` outcome, badge + filter, a launcher research spike in M4 (product recipe ≥ M6, experimental). Anti-cheat side-car only after a licence check, else lookup or recipe flags | ARCH §10.1, §14; MILESTONES WP-4.3, 4.6 |
| C12 | minor | Uninstall, own crash capture, error copy, log retention, Share owner, strings | `wintomac uninstall` + Settings flow + lsregister check (new WP-6.8). Panic hook, WebView reload, error boundary (WP-0.3/0.6). `ErrorKind` copy table in the string catalog. Export log retention 10 runs / 50 MB. "Share this result" → WP-4.3. Strings in one catalog from M1 | ARCH §3.3, §7.6, §7.7, §8.5, §16.3, §16.4, §18; MILESTONES WP-0.6, 4.3, 5.2, 6.8 |
| C§3 | — | Smaller gaps | Launch options and beta branches (§12.3); multi-account and Family Sharing as v1 non-goals (§12.1); download QoS and "pause while playing" (§12.3); stale-export "Update export" (§15.4, WP-5.1); firewall prompts (§17); template from another user (WP-6.3); AOT eviction (WP-6.5, §21); iCloud (§5); sign-out owner WP-3.1 | as listed |

### Inconsistencies found while revising (not raised by either critic)

- **`wintomac-stub` cannot be `forbid(unsafe_code)`.** It calls CoreFoundation for its alert. The unsafe policy now exempts the stub and `wtm-keyhelper`, each with one reviewed FFI module (ARCH §3.2).
- **`JobCx` needs `CancellationToken`, which pulls `tokio`** into `wtm-model`, against "no tokio in pure crates". The rule is narrowed: no tokio runtime; `tokio-util` sync only, in `wtm-model` (ARCH §3.2).
- **One global Keychain service name** meant a scratch-root uninstall or sign-out would delete the dev token. Non-production roots now use a root-specific service (ARCH §12.1).
- **Provisioning the pin test into `$DEV/home`** would leave the dev Steam prefix on an old build before M2. The pin acceptance now runs on a `--scratch` Steam prefix (WP-1.8b).

### Rejected or modified critique items

- **F8, dev-only 0600 plaintext secret file:** rejected. It breaks "token only in the Keychain", the same reason proposal A's seeded DepotDownloader token was rejected. The stable `wtm-keyhelper` removes the prompts instead.
- **F1, `flock` for the dev locks:** modified. macOS ships no `flock(1)`, and agents following the workflow brief use `mkdir`/`rmdir`. A `mkdir` lock with an owner file, a boot-time and dead-pid stale check and a bounded wait gives the same crash safety and stays compatible.
- **C4, delete `dd-home` after each download:** rejected. It costs a QR scan per download, against "minimize logins", and `z:` reaches every path anyway. The real fix is the Scoped Steam prefix check, plus disclosure.
- **C4, `npm audit` inside `cargo xtask check`:** placement rejected. `check` must stay offline and deterministic, so the audit moved to `cargo xtask audit`, run before every merge into `main`.
- **C5, guided data-location move:** rejected for v1. AOT path keys, absolute shim symlinks, `libraryfolders.vdf` and linked exports make it a re-install. The setting is removed, and external library folders cover the space need.
- **C1, Tauri updater:** not adopted in v1. It needs a long-lived signing key with no owner yet, so v1 uses a check-and-open-browser flow behind `UpdateSource`.
- **C11, shipping a launcher dependency recipe in M4:** deferred to a research spike in M4, with a product recipe no earlier than M6. It is not a DECISIONS requirement, and CEF launchers are as fragile as the Steam client.
- **F12, "33 Sikarugir rows":** corrected to 34 (5 fullscreen). The conclusion stands.
