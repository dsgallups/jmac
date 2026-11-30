# 00: Research digest (decision-ready)

- **Date:** 2026-11-01. **Dev host:** M4 Max, macOS 26.6.2, Rosetta 2.
- **Scope:** This digest summarises and cross-checks docs 01–08; details and sources live there: [01 Wine runtime](01-wine-runtime.md), [02 Graphics](02-graphics.md), [03 Steam](03-steam-integration.md), [04 Linux-only](04-linux-only-games.md), [05 Compat DB + test games](05-compat-db-and-test-games.md), [06 Native feel + export](06-native-feel-and-app-export.md), [07 Tauri + structure](07-tauri-and-project-structure.md), [08 Prior art](08-prior-art.md).
- **Labels:** **[V]** = verified in a primary source or on this Mac (by the topic doc or by me). **[I]** = inference.

## Recommended stack

### Platform and runtime ([01](01-wine-runtime.md))

- **Target.** Apple Silicon only, **macOS 15.0 floor**: GPTK 4 needs 15+ ([02 §3.1](02-graphics.md)) and Rosetta runs AVX/AVX2 only on 15+ ([06 §7.2](06-native-feel-and-app-export.md)). KosmicKrisp, Metal 4 and the Liquid Glass UI are gated at runtime on 26+.
- **CPU translation.** x86_64 Wine under Rosetta 2 today, behind an `x86_translator` abstraction (Rosetta | ARM64 Wine + FEX).
  - Apple: macOS 27 is the last Rosetta release; only "older, unmaintained gaming titles" keep it afterwards ([Apple, 2026-09-01](https://developer.apple.com/news/?id=w5ngl9k2)) [V].
- **Two pinned Wine lanes.** Each is sha256-verified, mirrored next to its corresponding source, and selected per game.
  - **Upstream Wine cannot host DXMT, D3DMetal or msync.** Gcenx `wine-devel-11.21` and `wine-staging-11.21` export no `macdrv_functions` and have no `WINEMSYNC` [V, binary inspection in 01 §4 and by me].
  - **CX lane (primary):** Sikarugir `WS12WineSikarugir11.0_1`, a CrossOver-26-era Wine 11.0 (167 MB, sha256 `67e29fb3…200a0e`) [V].
    - Hosts DXMT, D3DMetal and msync, and the **Steam prefix**.
    - Fallback: `dappermint/winecx-gptk` runtime-v4.8.1 (CX 26.3 on Wine 11.19, public CI, **no licence file**).
  - **Upstream lane (secondary):** Gcenx `wine-devel-11.21` (225.6 MB, sha256 `9909b486…a0ce`) [V].
    - Self-contained: GStreamer 1.28.1, SDL2, MoltenVK 1.4.0, mono 11.3.0.
    - Used for non-Steam wined3d/DXVK titles, bisecting, and as the dylib provider for the Sikarugir engine (that last use is unverified).
- **Prefixes.** Per-game, always 64-bit new-WoW64 (never `WINEARCH=win32`), under `~/Library/Application Support/wintomac/{runtimes,addons,prefixes,logs}`.
  - A `wintomac-prefix.toml` records lane and version. Refuse another lane or a lower version without a migration.
  - Use Proton-style template prefixes plus `tracked_files` upgrades ([08 §2.10](08-prior-art.md)).
- **Launch.** Spawn `<runtime>/bin/wine <exe>` directly, with one `wineserver` per prefix (`-w` marks session end, `-k` stops it).
  - Env: `WINEDLLOVERRIDES=winemenubuilder.exe=d`; on the CX lane `WINEMSYNC=1`, plus `WINEESYNC=1` when D3DMetal is active.
  - Shared wine-mono and wine-gecko addons, with gecko installed lazily.

### Graphics backends and when to use them ([02 §11.2](02-graphics.md))

| API detected (PE imports, delay-loads, side files) | 1st choice | Fallbacks | Notes |
|---|---|---|---|
| D3D12, x64 | **D3DMetal** (user-imported GPTK 3.0 / 4.0b3) | VKD3D-Proton-MacOS (experimental) → game's `-dx11` → D3D11 row | x86_64-only, 64-bit PE only; DXR on by default on M3+; `D3DM_MTL4` defaults to on from macOS 27 |
| D3D12, x86 | VKD3D-Proton (experimental) | DX11 switch | No D3DMetal for 32-bit |
| D3D10/11 | **DXMT v0.80** (CX lane) | D3DMetal (x64) → DXVK-macOS 1.10.3 / MoltenVK | D3DMetal's d3d10 is a stub |
| D3D9 | **DXVK d9vk 1.10.x** | wined3d-GL → d9mt / DXVK 3.1 fork (experimental) | Recipes flag shadow-sampler titles |
| D3D8, DDraw, D3D≤7 | **wined3d** | cnc-ddraw (2D) | — |
| OpenGL | Apple GL 4.1 via winemac | **WineMetalGL 3.7.0** (GL ≤4.6) | Escalate when a context above 4.1 is requested |
| Vulkan | winevulkan → **MoltenVK 1.4.2** | **KosmicKrisp** (macOS 26+, opt-in) | MoltenVK still lacks geometry shaders and transform feedback |

- **wined3d is never a D3D10/11 fallback.** On macOS GL 4.1 it reports SM3 / FL 9_3 [V, local `+d3d` trace, 02 §8].
- **Renderers are pinned directory overlays, not files copied into prefixes.** Precedence: user override > recipe > learned result > API default.
- **Self-healing.** Advance the fallback chain on an early exit, no window, or a known log signature. Remember the winner per (game, engine build).
- **Next prototype:** upstream DXVK 3.1.1 on KosmicKrisp. KK advertises `geometryShader` since 2026-10-29 [V], which may let us retire the 2023-era DXVK-macOS fork.

### Steam flow ([03](03-steam-integration.md)): "approach B"

1. **Sign-in.** wintomac uses QR sign-in through `IAuthenticationService` (keyless; verified live), and keeps the refresh token in the Keychain. wintomac never shows a password field.
2. **Library.**
   - Source: `IPlayerService/GetOwnedGames` with the user's access token. Whether this works on a private profile is not yet prototyped; the fallback is the CM license list plus PICS.
   - Enrichment: `IStoreBrowseService/GetItems`, which gives platforms, Deck category and *hashed* art [V].
   - We cannot embed a Web API key; the terms require keeping it confidential.
3. **Classify.** `mac` → `open steam://run/<id>`; `windows` → Wine path; `steamos_linux` only → Linux path (below).
4. **Steam prefix.** One per user, on the CX lane.
   - Install the 64-bit Windows client (64-bit only since 2025-12-19 [V]), apply the CEF workaround set, and run it `-silent`. The user logs in once in Valve's UI.
   - Pin the client build until CI validates a new one. Steamworks games **must** share that prefix and wineserver [I, 03 §d].
5. **Download.** Default: **DepotDownloader 3.4.0 macos-arm64** as a GPL-2.0 subprocess, which writes `appmanifest_<id>.acf`. Fallback: `steam://install/<id>` in the Wine client. Later: a Rust downloader (`steam-vent`) that reuses wintomac's token.
6. **Launch.** Wait for `ActiveProcess` in the prefix registry, then start the game exe directly with the per-game env. Fallback: `steam.exe -applaunch`.
7. **v2 research track.** A macOS `lsteamclient` bridge to native Steam, as [NotProton](https://github.com/NotProtonNot/NotProton) does (GPL-3.0, tied to CrossOver 26.3). It needs a Steamworks SDK licence review first.

### Linux-only path ([04](04-linux-only-games.md))

- **The problem is tiny.** About 15–20 Linux-only Steam titles exist, ≈0% by playtime [V sample / I extrapolation].
- **Source order:** native macOS build → Windows build via Wine → Linux build.
- **v1:** detect and label "Linux-only, not supported yet". If [steamac](https://github.com/fxgl/steamac) is installed, offer a hand-off to it.
- **Milestone M-Linux (after Wine v1):** integrate steamac's stack rather than re-deriving it: libkrun `stable-1.19.x` with its patch queue and TSO kernel, Valve's ARM64 SteamOS (downloaded on the user's machine after they accept the EULA), FEX for x86 code, and Venus → KosmicKrisp / MoltenVK for graphics.
- **Rejected:** VZ+Rosetta (no 3D GPU), elfuse/Carrick (no GPU; Rosetta ioctl spoofing), muvm (assumes a Linux host).

### Compat DB ([05](05-compat-db-and-test-games.md))

- **Recipes.** Declarative CC0 TOML (05 §3 is the canonical schema, now with a `[runtime] lane` key; 02 §11.3 keys merge into it), keyed by Steam appid with optional exe sha256.
  - Layered: global → engine profile → recipe → variant → user, and each effective value records which layer set it.
  - A `[[tested]]` matrix makes stale recipes visible.
- **Seed** from **umu-protonfixes** (BSD-2) with an AST converter; 87% of its files are straight-line code [V]. Never execute third-party Python.
- **ProtonDB** is a **separate ODbL side-car**, built monthly from `bdefore/protondb-data` (395k reports in Oct 2026) [V].
  - The live summaries endpoint is called only from Rust (CORS blocks the webview), with an ETag cache and at most ~1 req/s.
  - Label it in the UI as a "Linux/Proton hint".
- **Bundle a pinned winetricks** (LGPL) with an allowlist of macOS-tested verbs. Payloads are fetched on the user's machine.
- **Pre-download scan.** A Bottles-Eagle-style PE/YARA scan flags engine, Denuvo and EAC/BattlEye before a download ([08 §2.7](08-prior-art.md)).

### Standalone .app export ([06 §9–10](06-native-feel-and-app-export.md))

- **Bundle contents.** A tiny arm64 Rust stub (`wintomac-stub`) plus an immutable bundle signed ad hoc (`codesign -s -`).
  - Info.plist: `LSApplicationCategoryType` games, `LSSupportsGameMode`, ID `io.github.dsgallups.wintomac.game.<slug>`.
  - Icon: PE `RT_GROUP_ICON` → Tahoe squircle → `.icns`.
- **Standalone is the default, per the user's requirement.** The runtime is APFS-`clonefile`d into the bundle; the prefix and saves live in `~/Library/Application Support/wintomac/exports/<id>`, and we never write into the bundle. Linked mode (2–5 MB) is an option.
- **D3DMetal is excluded from exports by default.** Those exports fall back to DXMT.
- **Steamworks titles still need a logged-in Windows Steam client.** Such an export is "runs without wintomac", not DRM-free.
- **Locally created bundles carry no quarantine**, so they launch with no Gatekeeper prompt [V, local test].

### App shell, frontend and crates ([07](07-tauri-and-project-structure.md))

- **Shell.** Tauri **2.12.x** (not the 3.0 alpha), arm64 only.
- **Workspace.** A virtual Cargo workspace: `wintomac-core` (no Tauri dependency, enforced in CI), `wintomac-cli`, `wintomac-stub`, `app/src-tauri`.
- **Frontend.** Svelte 5 + SvelteKit 3.1 as an SPA, Vite 8, TypeScript **6.0.3** pinned, bits-ui, TanStack Virtual. Typed IPC through `tauri-specta =2.0.0-rc.26`.
- **IPC.** Every command is async and returns `Result`. One re-subscribable `Channel<CoreEvent>` event bus, with snapshot-on-subscribe; job state lives in Rust.
- **Plugins.** single-instance (first), dialog, opener, notification, window-state, log. Never expose shell, fs or http to the frontend.
- **Crates:** `tokio` 1.54, `reqwest` 0.13 (resumable downloads), `tar` + `liblzma` 0.4.9, `goblin` 0.10.7 (PE), `pelite`, `keyvalues-serde`, `steam-vdf-parser` (appinfo v41), `process-wrap` 10, `rusqlite`, `plist`, `objc2`, `tracing`.
- **Testing.** nextest + insta + httpmock; Vitest + `mockIPC`; WDIO embedded E2E behind an `e2e` feature.

## Native-feel checklist

- [ ] **Metal-native first.** DXMT for D3D11, D3DMetal for D3D12; DXVK only as a fallback.
- [ ] **msync** on the CX lane, plus `WINEESYNC=1` with D3DMetal. Upstream builds have neither, so their sync mode is `none`.
- [ ] **Retina** (`RetinaMode` + `LogPixels` 192) per prefix; the key is global, not per-app. Default off; pair with MetalFX spatial upscaling.
- [ ] **Fullscreen, direct-to-display and Game Mode.** Prototype these three:
  - borderless window vs. the green button vs. `CaptureDisplaysForFullscreen`;
  - Game Mode identity via (A) loader `__info_plist` patch, (B) loader inside `Contents/MacOS`, or (C) `exec` from the stub.
  - Measure with the Metal HUD and the Game Mode indicator.
- [ ] **Frame pacing.** Per-game cap mapped to DXMT `preferredMaxFrameRate`, `D3DM_MAX_FPS` or DXVK `maxFrameRate`. Check whether ProMotion displays get reported as 60 Hz.
- [ ] **Keyboard.** Option→Alt on by default; Command→Ctrl as a per-game toggle. Show tips for F-keys and pointer acceleration. A `GCMouse` raw-input patch is a later item.
- [ ] **Controllers.** SDL2 ships in every runtime. Steam Input is off in the Wine Steam client. Add a controller test screen. DualSense extras need IOHID or hidraw.
- [ ] **CPU.** `ROSETTA_ADVERTISE_AVX` per recipe. Launch games at app-level QoS (never from a background worker), keep App Nap off, and hold an `NSActivityUserInitiated` activity during jobs.
- [ ] **Shader caches.** Persist them per (game, engine build), show first-run compile progress, and offer a pre-warm step.
- [ ] **No visible Wine plumbing.** No Terminal window, `winemenubuilder` disabled, a Dock icon and name per game, and native alerts and notifications on crash.
- [ ] **Metal HUD toggle and diagnostics bundle.** Collect logs, the `rosetta` and `presentdelay` metrics, and backend and recipe provenance.
- [ ] **Trust.** Verify a hash before extracting; never quarantine our own downloads.

## Licensing constraints

- **D3DMetal: no auto-download, and no bundling in v1. Guided import instead.**
  - Licence EA18380 (8/17/2023, the GPTK 4.0b2-era copy):
    - §2A(iii) and §2C allow non-commercial distribution of the whole framework;
    - but §2A(i) limits use to "develop, test or evaluate video games";
    - and §5 lets Apple terminate the licence.
  - The download needs the user's Apple Account. The Apple Developer Agreement (§1 credentials, §3 scraping) and Apple's site terms rule out scripting it [V, 02 §3.4].
  - Import flow: the user downloads the DMG → we detect it → mount read-only → check the Apple signature → copy `redist/lib` unmodified together with `License.rtf`.
  - GPTK 4 is still beta as of 2026-11-01. I found no final release ([AppleInsider, 2026-06-08](https://appleinsider.com/articles/26/06/08/game-porting-toolkit-4-ushers-in-support-for-agentic-coding)).
- **Wine (LGPL-2.1+).** Mirroring a runtime or embedding it in an export makes us a distributor.
  - Ship the exact source tarball, the recipe and patches, and the LGPL dependency sources next to every binary.
  - Gcenx prunes old releases (`10.0` returns 404), so mirroring is mandatory.
  - **Blocked:** the source for the Sikarugir engine cannot be located, and dappermint has no licence file ([01 §8](01-wine-runtime.md)).
- **Graphics layers:** DXMT is MIT up to v0.80 and LGPL afterwards; DXVK zlib; MoltenVK Apache-2.0; KosmicKrisp MIT; WineMetalGL LGPL-3.0+. **VKD3D-Proton-MacOS is AGPL-3.0 and bundles Apple's Metal Shader Converter 4.0b3**, so it needs review before we bundle it. MetalSharp-Wine is also AGPL-3.0.
- **Steam:** never embed a Web API key; run DepotDownloader (GPL-2.0) only as a subprocess; never read native `apptickets`/`nettickets` or token files. An `lsteamclient` bridge would need a Steamworks SDK licence review.
- **Data:** ProtonDB is ODbL, so ship any derived database as a separate attributed file. umu-protonfixes is BSD-2 (port with attribution); umu-database is GPL-3.0 (fetch at runtime); Lutris scripts have no licence (reference only). winetricks payloads are fetched on the user's machine.
- **M-Linux:** a libkrunfw binary must ship with its kernel source. Never redistribute the SteamOS image. Never use Rosetta outside VZ.
- **Project licence.** **GPL-3.0-or-later** is recommended so we can reuse Whisky, Heroic, Bottles Eagle and umu code ([08 §5](08-prior-art.md)). This is the user's call.

## Acceptance test games ([05 §4](05-compat-db-and-test-games.md))

| Tier | Titles (Steam appid) | Covers |
|---|---|---|
| Steam, attended | Alien Swarm (630), Spooky's Jump Scare Mansion (356670), Fallout Shelter (588430), Ghostrunner Demo (1249200), Black Myth: Wukong Benchmark (3132990; Denuvo → alt FFXVI Demo 2738000), Aperture Desk Job (1902490), Red Eclipse 2 (967460) | 32-bit, D3D8/9/11/12, Vulkan (`-vulkan`), GL 3.3, Unity, UE4/UE5, built-in benchmarks |
| No account (nightly CI) | Xonotic 0.8.6, vkQuake 1.37.0 + LibreQuake, UZDoom 5.0.3 + Freedoom, Godot 4.7.2 + godot-benchmarks | GL, Vulkan, D3D12 via `--rendering-driver`, scripted benchmarks |
| Linux path (M-Linux) | Desk Job (Linux depot), Red Eclipse 2 Linux | Vulkan/Steam Runtime and GL through the VM |
| Steam client itself | Windows Steam on the CX lane: boot, QR login, `-silent`, acf adoption | The most fragile dependency (03) |

**Benchmark method.** The Metal HUD per-frame log (`MTL_HUD_LOG_ENABLED=1`) plus `WINEDEBUG=fps` as a fallback; in-game benchmarks give the headline numbers.
- Runs: 1 warm-up plus 3 measured, with cold and warm shader caches reported separately.
- **Regression gate:** median FPS drops more than 7%, or stutter rises more than 25%.

## Top risks

1. **The Rosetta cliff.**
   - After macOS 27, Wine's eligibility for the "games subset" is unknown. D3DMetal has no arm64 build.
   - ARM64 Wine needs the low 4 GB of address space. That needs the paid-team-only `cross-architecture-support` entitlement ([Apple forums 845976](https://developer.apple.com/forums/thread/845976)).
   - MetalSharp's arm64 FEX build is indeed Developer-ID signed and notarized [V]. That conflicts with "ad-hoc only".
2. **CX-lane provenance.** DXMT, D3DMetal, msync and a working Steam CEF all need a CrossOver-derived Wine. No prebuilt one currently comes with clean, mirrorable corresponding source.
3. **Windows Steam client fragility.**
   - CEF breaks after client updates; Heroic removed its macOS Steam installer in 2026-01.
   - "One Wine build per Steam prefix" couples every Steamworks game to the CX lane.
   - Pinning the client fights Valve's forced updates.
4. **Unofficial interfaces and terms.** QR auth, GetOwnedGames with a user token, DepotDownloader, the ProtonDB summaries endpoint and the D3DMetal licence (beta, terminable) can all change without notice.
5. **Native-feel unknowns.** Game Mode may not migrate to a Wine child process (DTS, [forums 787702](https://developer.apple.com/forums/thread/787702)). Wine's level-raised fullscreen may not get direct-to-display or VRR. Both need prototypes before we promise "feels native".

## Cross-check log (contradictions resolved, source docs edited)

| Topic | Conflict | Resolution |
|---|---|---|
| Default Wine lane | 01 made upstream the default and the Steam host; 02 and 03 require a CX build | CX lane is primary and hosts the Steam prefix (01 rec 1 annotated) |
| Wine execution | 01 said Wine "never ran"; 02's fact-check ran `dxdiag` on 11.21 | Wine runs on this Mac; timings still unmeasured (01 §9 annotated) |
| NotProton URL | 01 cited `Gcenx/NotProton` | That repo is a 0-star fork; canonical is `NotProtonNot/NotProton` [V] (01 fixed) |
| DXMT on upstream | Heroic pairs DXMT with Gcenx staging | Staging 11.21 also lacks the exports [V, static check by me] (02 §4 annotated) |
| wined3d fallback | 08's chain and a 05 example implied wined3d covers D3D11 | wined3d is D3D≤9 only (08 and 05 fixed) |
| Sync | 06: "esync elsewhere" | Upstream has no esync; upstream sync mode is `none` (06 fixed) |
| Steam download default | 03 named the Wine client in its TL;DR and flow but chose approach B (native downloader) in its verdict | DepotDownloader is the default (03 fixed in 3 places) |
| Export default | 06 and 08 defaulted to Linked; the user asked for "standalone" | Standalone default, APFS-cloned runtime (06 and 08 fixed) |
| Whisky dates | 06 said "archived 2025-04-09" | Notice 2025-04-09; last push 2025-05-11 (06 fixed) |
| Rosetta date | 06 gave 2026-09-01; others gave WWDC 2025 | Both are correct: announced 2025-06, restated 2026-09-01 [V] (06 annotated) |
| Recipe schema | Two schemas (02 §11.3, 05 §3) | 05 is canonical, with a `lane` key added (02 and 05 annotated) |
| Bundle ID / macOS floor | 06 `dev.wintomac.*`; 07 floor open | `io.github.dsgallups.wintomac.*`; macOS 15.0 (06 and 07 annotated) |
| Prior art | 08 omitted MetalSharp (AGPL-3.0, arm64 FEX Wine, 2026-10-28) | Row added to 08 §1 |

## Gaps (still unresearched or unverified)

- **Wine runtime:** no timings yet (`wineboot`, Rosetta AOT cost, the `syswow64` 32-bit test). Does the Sikarugir engine run with Gcenx `lib/`, given it ships no dylibs? `WINEDLLPATH` vs. `WINEDLLPATH_PREPEND` overlays on the pinned builds.
- **Steam:** 2026 64-bit client CEF on the CX lane; acf adoption after DepotDownloader; GetOwnedGames with the QR token; how to pin the client build.
- **Native feel:** the Game Mode / process-identity prototype, which also decides 06 (LaunchServices) vs. 07 (direct spawn); HDR, multi-monitor, and the ProMotion refresh rate seen by games.
- **Graphics and benchmarks:** upstream DXVK 3.1 on KosmicKrisp; whether Metal HUD log lines reach stderr or the unified log.
- **Not covered by any topic:** the security model (Wine's `Z:` drive exposes `/`, TCC prompts, sandboxing); third-party launchers as dependency recipes (Battle.net, EA, Ubisoft, Rockstar); Epic and GOG (legendary, gogdl); an anti-cheat data source (AreWeAntiCheatYet); telemetry and crash reporting, the Tauri updater key, localization.

## Recommendations for wintomac

1. **Prototype sprint first (about 1 week).** Each item is a go/no-go gate:
   - (a) the 01 §9 smoke script on both lanes, plus Sikarugir with Gcenx dylibs;
   - (b) the Windows Steam client on the CX lane: CEF flags, QR login, `-silent`;
   - (c) DepotDownloader + acf adoption, and GetOwnedGames with the QR token;
   - (d) Game Mode / direct-to-display (A/B/C × 3 fullscreen modes);
   - (e) Fallout Shelter on DXMT vs. D3DMetal vs. DXVK, and DXVK 3.1 on KosmicKrisp;
   - (f) Metal HUD log capture.
2. **Ask Gcenx for the exact Sikarugir 11.0_1 sources now.** In parallel, prepare a CI build of `crossover-sources-26.3.0` as the fallback (needs the user's OK, Q2).
3. **Build order:** workspace skeleton → runtime manager (manifest, download, verify, mirror) → prefix and launch supervisor → PE scan + renderer overlays + fallback chain → Steam (auth, library, download, Steam prefix) → recipes + ProtonDB side-car → Svelte UI → export → M-Linux (later).
4. **Stand up the no-account nightly CI tier early** on a self-hosted Apple Silicon runner, so runtime and recipe pins are gated from day one.
5. **Upstream our fixes** (Wine, DXMT, Gcenx) and keep the bus factor above one. Whisky's history is the warning ([08 §2.2](08-prior-art.md)).

## Open questions

**Questions that genuinely need the user's input:**
1. **Project licence:** GPL-3.0-or-later (recommended; enables reuse of Whisky, Heroic, Bottles and umu code) or MIT/Apache-2.0?
2. **CX-lane source fallback.** Gcenx may not supply the Sikarugir sources, and dappermint has no licence. May we build `crossover-sources-26.x` in our own CI? That would reverse "no building Wine from source".
3. **Paid Apple Developer Program (~$99/yr) by about 2027.** It is required for an ARM64+FEX runtime after Rosetta narrows, and it also buys notarization and a Homebrew cask. The alternative is staying ad-hoc and accepting the macOS 28 cliff.
4. **Steam UX trade-offs.** Is it acceptable that users scan QR codes up to twice (wintomac, DepotDownloader) plus one Windows Steam login? And that we pin the Windows Steam client and block its self-updates until CI validates a build?
5. **Meaning of "standalone" export.** Is "runs without wintomac installed (embeds the ~0.5–0.9 GB runtime), but Steam-DRM games still need a Steam login" what you want? Or should Steamworks titles export as Linked only?

**Research still open (prototype-able, no user input needed):** all items under "Gaps", plus the open questions in docs 01–08. The main ones are Sikarugir dylib dependencies (01 Q4), KosmicKrisp + DXVK (02 Q4), the CEF flag set (03 Q5), the HVF TSO bit (04 Q1), Metal HUD routing (05 Q1) and Game Mode (06 Q1).
