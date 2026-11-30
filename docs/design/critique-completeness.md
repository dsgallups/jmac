# Completeness critique: ARCHITECTURE and MILESTONES vs. requirements and research

- **Date:** 2026-11-01. **Role:** completeness critic (what is missing or under-specified, not what is wrong).
- **Read:** [DECISIONS](../DECISIONS.md) (re-read today: Open = "None right now"), [ARCHITECTURE](../ARCHITECTURE.md), [MILESTONES](../MILESTONES.md), [research digest](../research/00-digest.md) (especially "Gaps"), research 03/05/06/08 where cited, spikes [01](../spikes/01-runtime.md)–[05](../spikes/05-toolchain.md) ("still unverified" lists), [scorecard](scorecard.md).
- **Verdict.** The plan covers the hard technical core well: runtime, renderers, the launch path, the Steam login flow, crash-only installs and the export bundle. What it leaves out is mostly **product lifecycle**: how users install and update wintomac, Steam behaviour past "download + launch" (redistributables, Cloud saves, DLC, third-party launchers), disk and storage, first run on a clean machine, and recovery from damage the app did not cause itself. Twelve issues follow, most severe first. §3 lists further gaps that are not counted in the twelve.
- **Labels:** **[gap]** = nothing in either document. **[under]** = mentioned, but no milestone, owner or acceptance check. **[I]** = my inference; verify before acting on it.

---

## 1. Requirement trace

| Requirement (DECISIONS) | Where it lands | Status |
|---|---|---|
| Launcher with managed prefixes | M1 (engine), M3 (UI slice) | Covered |
| Export as standalone `.app` (standalone DRM-free, linked Steamworks, user override) | M5; shareable exports in M7 | Covered. Export lifecycle (updates, version skew, uninstall) is under-specified (#1, #12) |
| Rust core + Tauri v2 | M0 | Covered |
| Feels native: performance, input, display, controllers | M1 (shim, Game Mode), M2 (keys, pads), M4 (pacing, settings, experiments) | Partial. Audio, mouse, display-mode switching and HDR are missing (#8) |
| Every viable backend, auto-selected | M1 planner, M4 self-heal and breadth | Mechanism covered. Real-game proof per backend is missing; D3DMetal is proven only on a triangle (#9) |
| Prebuilt, pinned Wine | M0 catalog, M1 install | Covered. Updating pins needs an app update until M6 (#1) |
| D3DMetal guided import | M1 job, M2 import, M4 chains and wizard | Covered |
| **Steam: see, download, launch; minimize logins** | M2 (CLI), M3 (UI), M4 (breadth) | **Partial.** Redistributables, Cloud saves, DLC and language depots, update ownership, native-Steam coexistence and third-party launchers are missing (#2, #3, #11) |
| Linux-only games, Mac > Windows > Linux | M4 (label + steamac hand-off), M8 (libkrun) | Partial. M8 has no calendar slot, and it adds a login outside the budget (#10) |
| Compat: ProtonDB hints + our recipes | M1, M3, M4; remote in M6 | Covered. Recipe and side-car freshness depends on #1 |
| Open source, ad-hoc signed; no kernel anti-cheat | §3.3, §16.4 | **Gap.** No release, install or update path for wintomac itself (#1). Anti-cheat labelling has no data source (#11) |
| Git: worktrees, local merges, no push | MILESTONES "Git" | Covered |
| Testing on this Mac; the user logs in | §19, M2 | Covered |
| Acceptance games: free, anti-cheat-free | M3, M4 | Partial. Wukong benchmark / FFXVI demo and Windows Desk Job are in no milestone (#9) |

### Digest "Gaps" → scheduled?

| Digest gap | Scheduled? |
|---|---|
| Wine timings, Sikarugir with Gcenx `lib/`, `WINEDLLPATH` overlays | Yes (spikes S01/S02; M1) |
| Steam: CEF on CX, acf adoption, GetOwnedGames + QR token, client pinning | Yes (S03; M2 WP-2.1/2.2; M6 WP-6.4) |
| Game Mode / process identity | Yes (S04; M1 R1) |
| **HDR**, multi-monitor, ProMotion seen by games | ProMotion measured (S04 §3.1); non-main display in WP-4.2; **HDR never** (#8) |
| DXVK 3.1 on KosmicKrisp; HUD routing | Answered (S02: KK blocked on x86_64; HUD on stderr) |
| Security model (`Z:` exposes `/`, TCC, sandboxing) | §17 for game prefixes; **the Steam prefix is still `Open`** (#4) |
| **Third-party launchers** (EA, Ubisoft, Rockstar, Battle.net) | **Never** (#11) |
| Epic and GOG (legendary, gogdl) | Only a GOG offline installer (M4); no store integration. Not a DECISIONS requirement, so not counted |
| **Anti-cheat data source** (AreWeAntiCheatYet) | **Never**; only PE markers (#11) |
| **Telemetry and crash reporting** | "No telemetry" is decided; **wintomac's own crash capture is never designed** (#12) |
| **Tauri updater key** | **Never** (#1) |
| **Localization** | **Never** (#12) |

### Spike "still unverified" items → scheduled?

| Item | Scheduled? |
|---|---|
| S01: GStreamer on Sikarugir, `wineboot -u` over links, `WINEDLLPATH_D3DMETAL` | Yes (WP-1.7, WP-1.2, WP-2.4) |
| S01: template used by another macOS user | No acceptance check (§9.2 says "rebuild"; nothing tests it) |
| S01: Rosetta AOT cache eviction (including after macOS updates) | **Never.** The never-move design and the T2/T3 budgets depend on it |
| S01: real-game msync gains | Never (minor) |
| S01: disk usage of diverging clones | WP-6.3 measures it only, late (#5) |
| S02: real-game behaviour, HDR, DXMT MetalFX/DLSS path | Partly in M3/M4; HDR never (#8, #9) |
| S04: keys, Cmd-Q, pads, capture display, VRR, login-relaunch guard | Yes (M2, M4, M5) |
| S05: **Gatekeeper / "Open Anyway" on a downloaded (quarantined) copy** | **Never** (#1) |
| S05: build from a truly fresh clone with empty registries | Never (minor) |

---

## 2. Issues (most severe first)

### #1 [blocker] wintomac has no release, install or update path, yet everything that goes stale is compiled in

- **Evidence.**
  - [gap] No WP produces a release artifact. §3.3 says DMGs come "only from a release step via `hdiutil create`", but no WP owns that step. M0–M6 only ever build `target/release/bundle/macos/wintomac.app` for this Mac.
  - [gap] No updater, no update check and no release channel exist. The digest's "Tauri updater key" gap is never scheduled.
  - Until M6, the catalog (runtime pins, `macos.toml` known-broken builds, the Steam client pin, CEF flags), the recipes and the ProtonDB side-car are all compiled into the binary (§6, §14).
    - Two failures are planned for: Valve's CM refusing the pinned client (R12, §21) and a macOS update breaking a lane (§21).
    - Both are "fixed" by shipping new catalog data. With no app update path, that data never reaches users, and Steamworks games stay broken until the user notices and reinstalls by hand.
  - M6's remote catalog has `min_app_version` (WP-6.2), but nothing tells the user that a newer app exists.
  - [gap] S05 §9: Gatekeeper behaviour of a downloaded, quarantined ad-hoc copy was never verified.
    - On macOS 15+ such a copy needs System Settings ▸ Privacy & Security ▸ Open Anyway.
    - App Translocation (running from `~/Downloads` or a mounted image) is also unaddressed. It affects the sidecar paths, the `wintomac://` deep-link registration, and the `$DATA/bin/wintomac-cli` copy that linked exports exec (§15.5).
  - [under] Version skew is unplanned.
    - `$DATA/bin/wintomac-cli` (newest app) emits a `wtm-launchspec` spec, which old linked-export stubs parse. `wtm-launchspec` has no schema version (§4, §15.6).
    - Standalone exports freeze an old stub forever.
    - The "schema versions everywhere" rule (§5 rule 6) covers the store only.
- **Fix.**
  - Add a **WP "Release and update"** to M6, or better M3 so the first user build has it. Its scope:
    1. a release script that makes a zip or `hdiutil` image from the ad-hoc `.app` (never during agent builds);
    2. an attended check of the downloaded-copy flow: quarantine, "Open Anyway", translocation detection with a "Move to Applications" prompt;
    3. an update check against GitHub Releases. The Tauri updater needs a signing key, so either decide its key management or use a check-and-open-browser flow;
    4. a `launchspec_version`, with compatibility tests between old stubs and new CLIs;
    5. a "data-only" update path, by pulling the remote catalog earlier or shipping catalog-only releases.
  - Add an ARCHITECTURE section "Distribution and updates".

### #2 [major] Steam games' runtime dependencies are never installed: install scripts, `_CommonRedist`, .NET/mono, gecko

- **Evidence.**
  - [gap] The Windows Steam client normally runs each game's install scripts (`installscript.vdf`, `_CommonRedist`: VC++, DirectX June 2010 `d3dx`/XAudio, .NET, PhysX, XNA, UE4 prerequisites) at first launch. Proton relies on this too.
  - wintomac downloads through steamroom (§12.2 step 6) and launches the exe **directly** (step 10). The client's install-script step is therefore skipped.
    - The acf writer even carries `InstallScripts` (S03 Q4) without acting on it.
    - Research 03 §6 named "a title needs Steam's install scripts" as the trigger for the Wine-client fallback. The architecture keeps `WineClientInstall` but defines no detection that would choose it.
  - [under] The template disables `mscoree,mshtml` during `wineboot` (§9.1 step 1). Nothing provisions or tests wine-mono or wine-gecko afterwards; no test app exercises .NET. A .NET or XNA game may hit Wine's addon-installer dialog [I], breaking "no visible Wine plumbing".
  - winetricks arrives only in M4 (WP-4.3), only through hand-written recipes. Missing runtimes were Whisky's #7 pain point (research 08 §3, 41 issues).
  - The acceptance titles (Unity, Source, UE, DRM-free) happen not to exercise this, so no milestone would notice.
- **Fix.**
  - Add a **"dependencies" stage** to the Steam install job (M3, WP-3.1):
    - parse the depot's `installscript.vdf` and the `_CommonRedist` layout;
    - map known redistributables to allowlisted winetricks verbs, or to silent runs of the shipped installer in the prefix (snapshot first);
    - record the result in `AppliedState`.
  - Add a .NET/XNA test app and a mono/gecko decision to M1 (WP-1.2/1.7).
  - Add one acceptance title that needs VC++ or .NET (for example a free XNA or MonoGame game).

### #3 [major] Steam beyond download + launch: Cloud saves, DLC and language depots, update ownership, native-Steam coexistence

- **Evidence.**
  - [gap] **Steam Cloud** is not in either document (0 matches).
    - DRM-free titles run in their own prefix with no client, so Steam **Auto-Cloud** never syncs them. A user who also plays on a PC will hit save divergence. That is a data-loss path.
    - Whether a directly spawned Steamworks game in the Steam prefix gets Cloud sync on start and exit is unverified [I]. WP-2.3 checks overlay and offline mode, but not Cloud.
    - Research 03 §8 said "updates/cloud/DLC stay with the Windows client"; the architecture then moved downloads and launch away from the client without re-homing Cloud or DLC.
  - [gap] **DLC and language depots:** `DepotRequest` has no DLC ownership, depot selection or language (`UserConfig/language`). Non-English users get whatever the downloader defaults to.
  - [under] **Update ownership.** The update path (§12.2 step 11) says steamroom installs update through steamroom, while "client-adopted games update through the client while it runs". Once the lazily started client adopts an acf, it may auto-update the same files in parallel with a steamroom job. `AutoUpdateBehavior` and who wins are unspecified.
  - [gap] **Native macOS Steam running at the same time** (needed for Mac-native titles via `open steam://run`), with the same account logged in on two clients. M2 only asks the user to quit native Steam. The product behaviour (in-game conflicts, which client launches what) is never designed.
- **Fix.**
  - Add Cloud and DLC rows to WP-2.3: Cloud sync on direct spawn vs `-applaunch`; DLC presence after a steamroom install.
  - Add a design rule. Either:
    - titles with Auto-Cloud (PICS `ufs`) run through the Steam prefix with Cloud, or
    - the UI warns "saves not synced with Steam Cloud".
  - Add `dlc: Vec<u32>`, `language` and `branch` to `DepotRequest`.
  - Set `AutoUpdateBehavior` in the acf writer and add a single-writer lock per app.
  - Add a coexistence test with native Steam running to M3.

### #4 [major] The privacy claim does not hold for most Steam games: the Steam prefix is `Open`, and it can reach `$DATA`

- **Evidence.**
  - §9.4 and §9.6: game prefixes are `Scoped` (no `z:`), but the **Steam prefix is `DrivePolicy::Open` (`z:` → `/`)**, and every Steamworks/SteamStub game launches into it (§10.3 rule 1). Those are the majority of Steam titles.
  - So the main path exposes the whole disk to game code. That includes:
    - `$DATA/steam/accounts/<acct8>/dd-home/account.config`. DepotDownloader stores this unencrypted; §17 calls it "confined to a 0700 per-account HOME", but 0700 does not stop same-user Wine processes;
    - `$DATA/artifacts`, the verified runtimes that the Steam client and other games then execute. `tree.sha256` is checked only on demand (`VerifyArtifact`);
    - `~/Documents`, `~/Desktop` and `~/Downloads`, which brings back the TCC prompts (naming wintomac) that `RealDirs` was meant to avoid.
  - The scorecard shows `Open` was a deliberate safety choice ("A removes `z:` … Steam prefix included, before anyone has verified it"). But no milestone re-evaluates it: R9 tests Scoped drives only on DRM-free titles (WP-3.3: Red Eclipse 2, vkQuake, Godot).
  - §0.12 and §17 should state this honestly.
  - Other gaps: no `npm audit` / JS supply-chain step (only `cargo deny`); no key-management or rotation plan for the M6 minisign key.
- **Fix.**
  - Add a check to M3 (WP-3.3): a Scoped Steam prefix (`c:`, `s:` → library only, and no `z:`) with the client plus 356670 and 588430. Flip `defaults.drives` for the Steam role if it passes.
  - If `Open` stays:
    - move `dd-home` out of `$HOME`'s reach, or delete it after each download;
    - fast-verify the runtime receipts before starting the Steam client;
    - add a §17 row saying "Steam-prefix games can read your home folder".
  - Add `npm audit --omit=dev` to `cargo xtask check`.

### #5 [major] Disk space and storage are designed for artifacts only

- **Evidence.**
  - Only the artifact install has a free-space reserve step (§8.1 step 1).
    - [gap] There is no preflight for Steam installs (the depot manifest gives the size before download), template or prefix clones, snapshots, standalone exports to another volume (where the clone falls back to a full copy), or the 2.2 GB Steam prefix bootstrap.
    - [gap] ENOSPC is not a row in the §7.6 failure table: mid-download, mid-extract, SQLite WAL, or a game writing to a full disk.
  - [gap] There is no storage view or cleanup:
    - archives are kept "while referenced" (§5), roughly doubling runtime footprint;
    - 3 APFS snapshots per prefix diverge over time;
    - shader caches and logs grow.

    R18 is only *measured*, in M6 (WP-6.3).
  - [under] `/settings` lists "data location" (§16.2), but the design forbids moves:
    - the Rosetta AOT cache is keyed by path;
    - shims hold absolute symlinks;
    - `libraryfolders.vdf` and linked exports hold absolute paths;
    - "everything that clones must sit on one APFS volume" (§5).
  - [gap] No **external-volume Steam library** exists, although game files never need cloning. On 256/512 GB Macs this is the normal setup.
  - [gap] No adoption of existing installs: a CrossOver/Whisky bottle's `steamapps`, or a Windows library on an external drive, means a full re-download.
  - [gap] Time Machine backs up `~/Library/Application Support` by default, which means hundreds of GB of game files and every clone expanded. Spotlight indexing of `$DATA` is excluded only for shims.
- **Fix.**
  - Add a "Storage" WP to M4 or M6:
    - free-space preflight on every job, with sizes from manifests;
    - ENOSPC classification and resume;
    - a `/storage` view with per-game size and purge for archives, snapshots and caches;
    - `library_location` per Steam library folder, allowing external volumes (only prefixes and runtimes must share a volume);
    - "Adopt existing install" through acf + verify;
    - `tmutil addexclusion` (or the backup-exclude xattr) for `steam/library`, `artifacts`, `downloads` and `cache`, keeping saves backed up;
    - `.metadata_never_index` on the large roots.
  - Turn "data location" into a guided move (a re-template plus a one-time AOT re-warm), or remove it from settings.

### #6 [major] Recovery paths stop at wintomac's own transactions

- **Evidence.** The crash-only principle (§1.4) covers our own journaled steps. It does not cover damage done by others, and today's forced shutdown is exactly that case.
  - [gap] **Verify and repair Steam game files.** Power loss during a steamroom, DepotDownloader or client download leaves partial chunk files. No "Verify files" job, CLI or IPC exists (`steam_install`/`steam_uninstall` only).
  - [gap] **A corrupt prefix after power loss** (a truncated `system.reg`/`user.reg` written by a running wineserver) [I]. Snapshots are taken only before migrations and winetricks (§9.5), so there is no last-known-good. The `OfflineHive` parse failure has no defined recovery.
  - [under] **The Steam prefix "broken" state** (§12.2 step 12) has no Repair or Rebuild action. IPC offers only `steam_signout(delete_client_prefix)`. "Reset prefix (keep saves)" and "Reset to recipe defaults" exist in §9.5 and the CLI, but not in IPC (§16.3 has only `prefix_rollback`).
  - [gap] **Misclassified DRM.** A game the scan calls DRM-free but that needs Steam exits early. That counts as a renderer-class outcome (§10.5: "exit within 20 s with a non-zero code"), so the chain advances 3 times, may learn a wrong winner, then shows "Needs attention". `SteamNotReady` and `LauncherHandoff` exist as outcomes, but no signature routes to them before the renderer is blamed.
  - [gap] **A routing change on update** (DRM-free → Steamworks after a patch adds `steam_api`) moves the game to the Steam prefix and leaves its saves in the old prefix.
- **Fix.**
  - `SteamVerify(appid)` (steamroom manifest re-hash), in M3 or M4.
  - An automatic "last good" snapshot after the first successful session, refreshed weekly; hive-parse failure → offer restore.
  - IPC `prefix_reset`, `steam_client_repair` and `snapshots_list`.
  - DRM/launcher signatures (`SteamAPI_Init failed`, `RestartAppIfNecessary`) checked **before** renderer advance.
  - A save-migration op when routing changes.
  - Add a §7.6 row for each of these.

### #7 [major] First run on a clean machine is never an acceptance gate

- **Evidence.**
  - Every acceptance command uses `wintomac artifacts import-local "$DEV/downloads"` or a pre-seeded `$WINTOMAC_HOME` (M1 exit 1, WP-1.10). Only one real network fetch is tested (DepotDownloader in WP-1.1).
  - The ~490 MB onboarding set (§8.3) is never fetched from GitHub end to end. Resume after a dropped connection, a pruned upstream asset (Gcenx prunes: digest), and the app's progress UI are all untested.
  - `/welcome` (§16.2) is built on `FakeCore` in M1 and "wired to real jobs" in WP-3.5. No exit criterion runs it from an empty data root.
  - [gap] No onboarding time budget: T1–T11 start at "Add game", but a fresh user waits through download, template, canaries, shim pre-warm, Steam client bootstrap (~43 s) and two logins.
  - [under] The guidance for when Rosetta is missing (`softwareupdate --install-rosetta` and its licence prompt), macOS < 15, non-APFS `$DATA` and no network is a "notice" only.
  - Canary windows appear during "Checking graphics…" with no UX copy.
- **Fix.**
  - M3 exit criterion: **"empty data root → first Steam game playing", from the UI, over the network**, timed and recorded (attended for the logins).
  - Add T0 "fresh install to engine ready ≤ N min on a 100 Mbit link".
  - Failpoint and network-drop cases on the onboarding job.
  - A defined path for each doctor failure (Rosetta, macOS version, APFS, space).

### #8 [major] Native feel is missing audio, mouse, display-mode switching and HDR

- **Evidence.**
  - [gap] **Audio** appears 0 times in ARCHITECTURE and MILESTONES. Research 06 §6 recommends logging `ca_get_max_stream_latency`, and research 08 lists audio crackle as Whisky pain #11 with a recipe-level buffer knob. There is no test app, no metric and no checklist row (Bluetooth latency, device switching mid-game, Game Mode's Bluetooth boost).
  - [under] **Mouse.** Research 06 notes that Retina mode doubles relative deltas. The pointer-acceleration "tip" (§11.4), cursor confinement and relative mode for FPS games are never tested: WP-2.5 covers keys, Cmd-Q and pads only. The raw-input `GCMouse` patch is tied to the undated M7.
  - [gap] **Display-mode changes.** Research 06: Wine calls `CGDisplaySetDisplayMode` on the real display with no emulated modes. A game that switches to 1080p or 640x480 resizes the user's desktop. No §11.4 row, no experiment.
  - [gap] **HDR** is a digest gap, and DXMT supports HDR/EDR (research 02). It is never scheduled.
  - [gap] The MacBook notch and safe area for fullscreen windows are never mentioned.
- **Fix.**
  - Add to WP-2.5: mouse-look and relative-mode checks with an `inputtest --mouse` mode (deltas with Retina on and off), and an audio check (latency, Bluetooth, hot-swap).
  - Add to WP-4.2 experiments: display-mode switching (or emulated modes via the `RetinaMode`/scaling path), HDR on the XDR panel, and notch behaviour.
  - Log audio stream latency in `outcome.json`.
  - Decide whether a mouse fix can land before M7 (a recipe knob, `UseConfinementCursorClipping`, etc.).

### #9 [major] "Every backend" is never proven on real games; D3DMetal is gated on a triangle

- **Evidence.**
  - D3DMetal, the first choice for D3D12 x64, is validated only by `d3d12tri`/`d3d11tri` canaries (WP-2.4).
  - The digest's D3D12 acceptance titles, **Black Myth: Wukong Benchmark (3132990) and the FFXVI Demo (2738000)**, appear in no milestone (0 matches).
  - Ghostrunner Demo (1249200) appears only as an attended M4 experiment for the engine-switch policy.
  - **Aperture Desk Job's Windows build** is in no milestone, only its Linux depot in M8.
  - No real D3D8/DirectDraw title exists (`d3d8tri` and cnc-ddraw only).
  - The dappermint lane is canary-only.
  - The M4 exit criteria check fallback and pacing, but no backend × real-title matrix. S02 §15 itself says every number is "one triangle".
- **Fix.**
  - Add an M4 exit row "one real title per Stable-tier renderer", with `[[tested]]` rows: D3DMetal on FFXVI Demo (or Wukong if Denuvo allows), vkd3d on the Godot D3D12 benchmark, DXMT on Fallout Shelter, wined3d-VK on Alien Swarm, WineMetalGL on Xonotic or Red Eclipse 2, MoltenVK on vkQuake, cnc-ddraw on a free DirectDraw title.
  - Desk Job (Windows) goes into M3 or M4.

### #10 [major] Linux-only (M8) has no calendar slot, and it breaks the login budget

- **Evidence.**
  - DECISIONS: Linux-only games "must be handled somehow". v1 offers only a label plus a steamac hand-off when steamac happens to be installed (WP-4.6). M8 has no duration in the calendar ("later").
  - M8's exit says the "Steam login inside the guest [is] the user's". That is a **third login** (QR + Valve Windows client + guest Steam), absent from §12.1's budget and T11, against "minimize logins". There is no seam for reusing the host's refresh token or the Windows client's session.
  - [under] Also unaddressed:
    - the guest image's disk footprint (SteamOS ARM64 is many GB);
    - controllers and audio into the VM;
    - Game Mode identity for a `CAMetalLayer` window owned by `wintomac-vm`;
    - the Red Eclipse 2 Linux acceptance title from the digest.
- **Fix.**
  - Give M8 a calendar slot, or an explicit "deferred until after M6, with a go/no-go" gate.
  - Add a §12.1 row for the guest login, and a research task on token reuse (steamroom downloads the Linux depot on the host, and only the Steam runtime and `steamclient` run in the guest).
  - Add disk, controller, audio and Game Mode rows to the M8 exit criteria.

### #11 [major] Third-party launchers and anti-cheat data: games the user will see, with no plan

- **Evidence.**
  - [gap] Third-party launchers are a digest gap ("not covered by any topic"), never scheduled.
    - Many Steam titles require the EA app, Ubisoft Connect, the Rockstar Launcher or a Battle.net login. These are CEF-heavy and as fragile as the Steam client.
    - `DrmKind::ThirdPartyLauncher(String)` and `Outcome::LauncherHandoff` exist (§4), but no WP covers detection signatures, dependency installation, the UX ("needs the EA app: not supported yet" vs "install it"), or how session end and Game Mode work through a launcher.
  - [gap] Anti-cheat data source: AreWeAntiCheatYet is a digest gap. The pre-download scan finds EAC/BattlEye markers (§10.1), but nothing distinguishes "EAC with Wine support enabled" from "kernel AC". The `anticheat-kernel` flag is hand-set per recipe (§14).
- **Fix.**
  - Add a research or design task in M4 (WP-4.6/4.3):
    - launcher signatures in `signatures.toml` and PICS;
    - a "needs <launcher>" library badge and filter;
    - one launcher as a dependency recipe (Ubisoft Connect or EA app) behind the experimental tier;
    - an ODbL/compatible anti-cheat side-car, like ProtonDB, if its licence allows (check first), so that labels come from data.

### #12 [minor] Uninstall, diagnostics for wintomac itself, and loose ends

- **Evidence.**
  - [under] "Remove all data" (§8.5) is owned by no WP and tested nowhere.
    - There is no documented manual uninstall. A user who trashes `wintomac.app` leaves behind LaunchServices registrations for every shim, the Keychain item, the logged-in Steam prefix (~2 GB), game files (hundreds of GB) under `~/Library/Application Support`, `~/Library/Logs/wintomac` and `wintomac-exports/`.
    - Linked exports then show an alert that opens a `wintomac://` URL nothing handles.
    - IPC has no `game_remove` for local games.
  - [gap] Crash capture for wintomac itself:
    - no panic hook that writes a crash log and shows "wintomac quit unexpectedly" on the next start;
    - no handling of WKWebView content-process termination (a blank window);
    - no frontend error boundary.
  - [gap] User-facing error copy per `ErrorKind`, and a place to send diagnostics bundles (an issue template).
  - [under] Export logs (`wintomac-exports/<id>/logs`) have no retention limit.
  - [under] "Share this result" (§14) has no owner.
  - [gap] Localization is a digest gap and never scheduled. The UI strings should at least sit in one catalog from M1.
- **Fix.**
  - WP-6.x "Uninstall": `wintomac uninstall [--keep-games] [--keep-exports]`, the same in Settings, plus a test that `lsregister -dump` shows no `io.github.dsgallups.wintomac.lib.*` afterwards.
  - Add a panic hook and webview-crash reload to WP-0.3/WP-1.9.
  - An error-copy table next to `ErrorKind`.
  - Retention for export logs.
  - Assign "Share this result" to WP-4.3.
  - String extraction from WP-1.9.

---

## 3. Smaller gaps (not counted above)

- **Launch options.** The UI has no field for user launch arguments (`EffectiveConfig.launch` exists), no PICS `config/launch` variant picker, and no Steam beta branches.
- **Multiple Steam accounts and Family Sharing** are explicitly v1-single. They need a one-line non-goal in §12.
- **Bandwidth and QoS.** Downloads run while a game plays (download job QoS, a pause-on-play option); research 08 lists Whisky "store launchers" and performance complaints.
- **Updating exports.** A standalone export embeds a clone of the game files, so a game update makes it stale. "Re-export" or "update export" is not in the export sheet.
- **Firewall prompts.** "Accept incoming connections?" for ad-hoc shims, and whether they recur when a shim is regenerated.
- **Template for another macOS user** (S01 unverified) and **Rosetta AOT eviction after macOS updates** (S01 unverified). Both affect T2/T3, and neither has a named check.
- **iCloud Drive with "Desktop & Documents" on.** `LinkedToHome{Documents}` saves may be evicted (dataless files).
- **Steam sign-out** (§12.2 step 13) is implemented in no named WP task; WP-2.2 tests only revocation.

## 4. Suggested placement (one line each)

| Issue | Milestone and WP |
|---|---|
| #1 release, update, version skew | New WP in M3 (release + update check + `launchspec_version`); remote catalog moved earlier |
| #2 redistributables, mono/gecko | WP-3.1 (install-script stage), WP-1.2/1.7 (.NET test app) |
| #3 Cloud, DLC, update ownership, native Steam | WP-2.3 checks; WP-3.1 design; WP-4.6 breadth |
| #4 Steam prefix scoping | WP-3.3 check; §17 text now |
| #5 storage | New WP in M4 (preflight, ENOSPC, `/storage`, external library, Time Machine) |
| #6 recovery | WP-3.1 (verify), WP-3.3 (last-good snapshot, reset IPC), WP-4.1 (DRM signatures first) |
| #7 clean-machine onboarding | M3 exit criterion + T0 target |
| #8 audio, mouse, display modes, HDR | WP-2.5 and WP-4.2 |
| #9 real-game backend matrix | M4 exit criteria |
| #10 Linux-only scheduling and logins | MILESTONES calendar + §12.1 |
| #11 third-party launchers, anti-cheat data | WP-4.6 / WP-4.3 research task |
| #12 uninstall, crash capture, loose ends | WP-0.3/1.9 (panic hook, strings), WP-6.x (uninstall) |
