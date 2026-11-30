# 08 — Prior art: Mac/Linux Wine launchers and what wintomac should learn from them

Research date: **2026-11-01**. Every version, date and license below was checked on that date against the cited source. Most licenses and repo states come from the GitHub API (`gh api repos/<owner>/<repo>`).

Legend: **[V]** verified in a primary source (repo, license file, vendor changelog) · **[S]** secondary source (press, blog, forum) · **[I]** my inference or recommendation.

---

## 1. Landscape at a glance

| Project | What it is | Status (as of 2026-11-01) | License (verified) | Relevance to wintomac |
|---|---|---|---|---|
| CrossOver (CodeWeavers) | Commercial Wine product for Mac and Linux | 26.3.0 stable (2026-07-21); ARM64-native preview (2026-07-31); 27 planned, Apple Silicon only [V][S] | Proprietary app; its Wine changes are published under LGPL | The quality bar and source of most Mac Wine tech (D3DMetal integration, DXMT, msync) |
| Whisky | SwiftUI Wine wrapper | Archived and read-only; last release v2.3.5 (2025-04-05) [V] | GPL-3.0 [V] | Clean architecture, and a 958-issue tracker of pain points |
| Whisky fork (frankea) | Community continuation | app-v3.7.0 (2026-08-30), about 1,000 stars [V] | GPL-3.0 [V] | Shows DXMT-first defaults and a signed/notarized build |
| Sikarugir (formerly Kegworks, formerly Wineskin) | Builds per-app `.app` wrappers | Active, last push 2026-10-18, macOS 14.6+ [V] | Mixed: Configure.app is LGPL-2.1; the Launcher and Creator are not LGPL [V] | Prior art for "Export as standalone .app" |
| Heroic Games Launcher | Electron launcher for Epic, GOG and Amazon | v2.22.4 (2026-10-15) [V] | GPL-3.0 [V] | Store backends (legendary, gogdl, nile) and a Mac Wine manager |
| Mythic | SwiftUI launcher for macOS | v0.6.0 prerelease (2025-12-27), last push 2026-09-04 [V] | GPL-3.0 LICENSE.md, but the README says "All rights reserved" [V] | A Mac-native launcher built around Epic and GPTK |
| Porting Kit | Freeware installer catalog | 6.7.0 (2025-11-20); separate Intel and ARM builds [S] | Closed source / freeware [S] | Per-game install recipes ("ports") |
| Bottles | GTK prefix manager (Linux only) | 67.5 (2026-10-27) [V] | GPL-3.0 [V] | Environments, versioning, the "Eagle" executable analyzer |
| Lutris | Linux game manager | v0.5.22 (2026-02-25) [V] | GPL-3.0; the lutris.net website is AGPL-3.0 [V] | Installer scripts (YAML) and store services |
| umu-launcher | Proton outside Steam (Linux) | 1.4.4 (2026-07-25) [V] | GPL-3.0; umu-protonfixes BSD-2-Clause; umu-database GPL-3.0 [V] | Cross-store game IDs and a database of per-game fixes |
| Proton | Valve's Steam Play compatibility tool | proton-11.0-2e (2026-10-09); ARM64 builds via FEX [V] | Top level BSD-3-Clause; each component keeps its own license [V] | Design reference for per-game prefixes and runtime config |
| **MetalSharp** *(added by 00-digest cross-check)* | Mac launcher with its own Wine, per-game routing rules (`mtsp-rules.toml`) and Wine Steam | v1.0.0 (2026-10-28), 277 stars. Ships an x86_64/Rosetta build plus an **arm64 Wine 11.20 + FEX build (macOS 26.4+) that is "Signed with a Developer ID, hardened runtime, and notarized"** ([release](https://github.com/metalsharp/MetalSharp/releases/tag/v1.0.0)) [V] | **AGPL-3.0** (app and [MetalSharp-Wine](https://github.com/metalsharp/MetalSharp-Wine)) [V] | The closest competitor to wintomac. Its D3D12 routes without D3DMetal (Mullion, VKD3D-Proton-MacOS) and its Developer-ID-signed arm64 runtime back up doc 01 §7's point that a paid team is needed after Rosetta |

---

## 2. Project notes

### 2.1 CrossOver (CodeWeavers)
- **Version history** ([changelog](https://www.codeweavers.com/crossover/changelog)) [V]:
  - D3DMetal first shipped in 23.5.0 (2023-09-27).
  - msync arrived in 23.7.0 (2023-11-27).
  - 25.0.0 (2025-03-11) moved to Wine 10.0, D3DMetal 2.1, and added DXMT.
  - **26.0.0 (2026-02-10) moved to Wine 11.0, D3DMetal 3.0, DXMT v0.72, vkd3d 1.18 and Wine Mono 10.4.1.**
  - 26.1, 26.2 and 26.3 were point releases of per-title fixes (Unity mouse input, Helldivers 2, Diablo IV, Epic and GOG launchers).
- **CrossOver 27 and ARM64:**
  - CrossOver 27 drops Intel Macs and 32-bit bottles ([AppleInsider, 2026-06-11](https://appleinsider.com/articles/26/06/11/crossover-a-windows-to-mac-gaming-tool-goes-apple-silicon-only), [Parallels](https://www.parallels.com/blogs/crossover-drops-intel-mac-support-what-it-means-for-you/)) [S].
  - A 2026-07-31 preview ships **native ARM64 Wine that uses a CodeWeavers build of FEX instead of Rosetta 2**. Its ARM64 components need macOS 26.5 or later and fall back to Intel Wine plus Rosetta on older systems ([CodeWeavers blog](https://www.codeweavers.com/blog/mjohnson/2026/7/31/crossover-preview-the-right-to-bear-arm64-on-mac), read through search summaries because the page returned 403) [S].
  - Preview limits: no D3DMetal, many launchers broken, and existing bottles can't be converted. The full release is expected in early 2027 ([TUAW](https://www.tuaw.com/2026/08/02/crossover-goes-native-on-apple-silicon/), [Born City](https://borncity.com/news/crossover-fuer-mac-arm64-version-ohne-rosetta-2-verfuegbar/)) [S].
- **Why the ARM64 work matters:**
  - Apple announced at WWDC 2025 that macOS 27 is the last release with general Rosetta 2. From macOS 28 only a narrow subset remains, for "older, unmaintained games" ([MacRumors forum summary](https://forums.macrumors.com/threads/macos-28-and-rosetta-2-rosetta-functionality-will-be-available-only-for-certain-older-unmaintained-games-that-rely-on-intel-based-frameworks.2485450/), [Unity discussion](https://discussions.unity.com/t/apple-rosetta-deprecation-and-your-mac-intel-based-games-what-to-do-and-when/1724774)) [S].
  - [I] Any Mac Wine product therefore needs an x86 translator other than Rosetta by around late 2027. CodeWeavers' answer is FEX.
- **Product shape** [V/I]:
  - Bottles are user-visible prefixes. CrossTie install profiles act as recipes. Graphics backend (D3DMetal, DXMT, DXVK, wined3d), msync and High Resolution Mode are set per bottle.
  - CrossOver 25 "automatically selects optimal settings for different games" ([Notebookcheck, 2025-03-13](https://www.notebookcheck.net/Red-Dead-Redemption-2-and-other-Windows-games-on-macOS-CrossOver-25-gets-new-features.978514.0.html)) [S].
- **DXMT is now CodeWeavers-backed:** its LICENSE reads "Copyright (c) 2023-2026 Feifan He for CodeWeavers" ([dxmt LICENSE](https://github.com/3Shain/dxmt/blob/main/LICENSE)) [V].

### 2.2 Whisky and its forks
- **Architecture** ([repo](https://github.com/Whisky-App/Whisky)) [V]:
  - The repo has four parts: `Whisky` (SwiftUI app), `WhiskyKit` (bottle model, PE parsing, `.lnk` parsing, Wine runner), `WhiskyCmd` (CLI) and `WhiskyThumbnail`.
  - The Wine runtime ("WhiskyWine", built from CrossOver 22.1.1 sources plus GPTK D3DMetal) was downloaded on first run from `data.getwhisky.app` ([WhiskyWineInstaller.swift](https://github.com/Whisky-App/Whisky/blob/main/WhiskyKit/Sources/WhiskyKit/WhiskyWine/WhiskyWineInstaller.swift)).
  - Per-bottle settings live in a plist: Windows version, `enhancedSync` (none/esync/**msync**, msync by default), `avxEnabled`, `metalHud`, `metalTrace`, `dxrEnabled`, `dxvk`, `dxvkAsync` and `dxvkHud` ([BottleSettings.swift](https://github.com/Whisky-App/Whisky/blob/main/WhiskyKit/Sources/WhiskyKit/Whisky/BottleSettings.swift)).
- **Why it stopped** ([MacRumors, 2025-04-23](https://www.macrumors.com/2025/04/23/whisky-ends-mac-gaming-tool-crossover/)) [S]:
  - Isaac Marovitz said Whisky competed with CrossOver, which funds most Mac Wine work, while contributing "practically zero" to Wine.
  - He also cited lost interest and unpaid time as a full-time student, and recommended CrossOver.
  - The repo is archived ("no longer actively maintained") [V]. Archive dates conflict: the GitHub API shows the last push on 2025-05-11, while the fork's README says it was archived on 2025-04-09.
  - [I] Lesson: a free wrapper over someone else's Wine fork, with no upstream contributions and one maintainer, burns out. wintomac should consume upstream Wine and Gcenx builds, upstream its fixes, and keep the bus factor above one.
- **frankea fork** ([repo](https://github.com/frankea/Whisky)) [V]:
  - Ships Wine 11.0 with **DXMT and DXVK by default**, a one-click diagnostics report, and a signed/notarized DMG.
  - It needs Apple Silicon and macOS 15+. The Wine runtime (about 330 MB) is downloaded on first run.
  - An open issue tracks adopting DXVK over **KosmicKrisp** (LunarG's Vulkan-on-Metal driver) next to DXMT ([#264](https://github.com/frankea/Whisky/issues/264)).
  - Users still report games that "work in CrossOver 26.3" but not here ([#305](https://github.com/frankea/Whisky/issues/305)).

### 2.3 Sikarugir (formerly Kegworks, formerly Wineskin)
- `Kegworks-App/Kegworks` now redirects to `Sikarugir-App/Sikarugir`, and MacPorts replaced the obsolete `kegworks` port with `sikarugir` ([MacPorts](https://ports.macports.org/port/sikarugir/)) [V].
- **Model:** build a self-contained `.app` wrapper (engine plus prefix plus launcher) for each title.
- **Graphics defaults:** DXMT for D3D10/11, D9VK for D3D8/9, CNC-DDRAW, and WineD3D for D3D7 and older. D3DMetal and DXVK are toggles ([README](https://github.com/Sikarugir-App/Sikarugir)) [V].
- **Other README notes:**
  - It keeps a copy of Apple's GPTK license under `D3DMetal/4.0/License.pdf`.
  - Antivirus false positives started when Wine moved to MinGW-built PE binaries.
  - It warns about a scam site (`sikarugir.com`).
  - Wine engines come from Gcenx, whose [macOS_Wine_builds](https://github.com/Gcenx/macOS_Wine_builds) is at 11.21 (2026-10-31) [V].
- [I] Lesson for wintomac's export feature: per-title wrappers duplicate a full engine (hundreds of MB to GBs each), need their own signing and quarantine handling, and draw antivirus flags. Our exported `.app` should carry only a small launcher stub that references a shared, versioned runtime, with a "fully self-contained" export as an option.

### 2.4 Heroic Games Launcher on macOS
- **Store backends** are separate CLIs, all GPL-3.0 [V]:
  - [legendary](https://github.com/legendary-gl/legendary) (Epic): 0.21.1, 2026-09-08
  - [heroic-gogdl](https://github.com/Heroic-Games-Launcher/heroic-gogdl) (GOG)
  - [nile](https://github.com/imLinguin/nile) (Amazon)
- **Mac changes since 2025** ([releases](https://github.com/Heroic-Games-Launcher/HeroicGamesLauncher/releases)) [V]:
  - Rosetta check at startup (2.16.1).
  - "Rosetta AVX" setting (2.17.1).
  - **One-click Windows Steam install added in 2.17.0 (2025-05), then removed in 2.19.0 (2026-01) "since it is not working anymore".**
  - DXMT variants of Wine-Staging, M-series only (2.19).
  - Automatic DXMT updates (2.21).
  - CrossOver bottle integration, with a default CrossOver path added in 2.22.2.
  - GPTK has been supported since 2.9.
- **Steam:** Steam is not a library source today. The 2.22.1 notes list "Steam integration" as in testing, along with a plugin system.
- [I] Lesson: launcher-in-Wine automation is fragile. Store APIs driven by native CLIs (legendary, gogdl) are robust.

### 2.5 Mythic
- Mac-native SwiftUI app with Epic support through bundled legendary (`Mythic/Utilities/GameManager/Legendary/`) and Sparkle updates ([repo](https://github.com/MythicApp/Mythic)) [V].
- Its engine is "a derivative of WhiskyWine" with GPTK. It moved from [MythicApp/Engine](https://github.com/MythicApp/Engine) (deprecated) to `MythicApp/wine` [V].
- **Steam is still unchecked on its roadmap** ("Windows version of Steam can still be manually downloaded") [V].
- Licensing ambiguity: LICENSE.md is GPL-3.0, but the README footer reads "Copyright © 2023-2025 vapidinfinity. All rights reserved." [V]. [I] Treat it as GPL-3.0, take ideas only, and ask before copying code.

### 2.6 Porting Kit
- Freeware and closed source, by Paulo "PaulTheTall".
- 6.7.0 (2025-11-20) split into Intel and Apple Silicon builds because the shared build was slow on M-series, and it switched to Sikarugir engines ([blog](https://www.paulthetall.com/new-porting-kit-has-landed-including-arm-version-for-apple-silicon/)) [S].
- Ports are scripted installers built from actions such as `setEngine`. Some ports still tell users to do manual steps, like deleting a DLL [S].
- [I] Lesson: curated per-game recipes are what users value. Manual steps in descriptions are a failure mode, so recipes must be fully automated.

### 2.7 Bottles (Linux)
- **Managers** ([source tree](https://github.com/bottlesdevs/Bottles/tree/main/bottles/backend/managers)) [V]:
  - versioning (prefix snapshots), dependency manifests (the [bottlesdevs/dependencies](https://github.com/bottlesdevs/dependencies) repo, which has no license file)
  - installers, components, sandbox, library, playtime
  - importers for Steam, EGS, Ubisoft and Origin
- **Eagle** (2026) is a Windows-executable analyzer that combines `pefile` with YARA rules. It detects:
  - engines: Unity Mono and IL2CPP, Unreal, Godot, Source, REDengine
  - protection: Denuvo, VMProtect, **EasyAntiCheat and BattlEye**
  - runtimes: .NET, Mono, Java, Bink, FMOD, Wwise and others ([eagle.py](https://github.com/bottlesdevs/Bottles/blob/main/bottles/backend/managers/eagle.py), GPL-3.0) [V]
- [I] Lesson: this is exactly the signal wintomac needs to auto-pick a graphics backend and warn about anti-cheat **before** a 100 GB download.

### 2.8 Lutris (Linux)
- **Installer scripts** are YAML or JSON hosted on lutris.net. Runner configuration layers as game config overrides runner config, which overrides system config.
- **Services** include Steam, `steamwindows`, GOG, EGS, Amazon, Battle.net, EA, Ubisoft, Humble and itch.
- **Steam for Windows** is modeled as a *dependency installer* (`steam-wine`) that individual game installers `require` ([steamwindows.py](https://github.com/lutris/lutris/blob/master/lutris/services/steamwindows.py)) [V].
- [I] Lesson: model launchers as dependencies of games, not as the place games live.

### 2.9 umu-launcher, and whether its ideas fit the Mac
- **What it is** ([repo](https://github.com/Open-Wine-Components/umu-launcher)) [V]: umu runs Proton inside Valve's Steam Linux Runtime (pressure-vessel container) without Steam. It is configured with `GAMEID` (a umu-ID from [umu-database](https://github.com/Open-Wine-Components/umu-database), which maps each store's IDs to one ID), `STORE` and `PROTONPATH`. Before launch it applies [umu-protonfixes](https://github.com/Open-Wine-Components/umu-protonfixes) scripts organized per store. Heroic 2.22.2 now uses umu to provide the Steam Runtime on Linux.
- **What maps to the Mac** [I]:
  - (a) **One cross-store game ID** keyed to Steam appid, Epic namespace and GOG id. Yes, adopt it.
  - (b) **Per-game fix scripts applied at launch, not baked into a prefix.** Yes. umu-protonfixes is BSD-2-Clause, so its fix *logic* can be ported with attribution.
  - (c) **A pinned, versioned runtime separate from the compatibility tool.** Yes, conceptually: wintomac's "runtime" is a pinned bundle of Wine, DXMT, DXVK+MoltenVK, D3DMetal, GStreamer and fonts.
- **What does not map** [I]: pressure-vessel and Linux namespaces have no macOS equivalent, and macOS has no ABI for Steam's Linux runtime. Linux-only games need a different route (see the Linux topic doc).

### 2.10 Proton's design
- **Per-game prefix** [V]: `steamapps/compatdata/<appid>/pfx` is created from a prebuilt **`default_pfx`** template. A **`tracked_files`** manifest of files copied from the dist enables clean upgrades (`upgrade_pfx`). The prefix stores a `version` file and `config_info`, and a `dist.lock` file lock prevents races. The `proton` script also has a separate `default_pfx_arm64` for ARM64 ([proton](https://github.com/ValveSoftware/Proton/blob/proton_11.0/proton)).
- **Runtime configuration** [V]: per-game `PROTON_*` overrides come from the Steam-set `STEAM_COMPAT_CONFIG`, from launch options, or from `user_settings.py`. Options cover renderer choice (`PROTON_USE_WINED3D`), sync (`PROTON_NO_FSYNC` and `PROTON_NO_NTSYNC`), heap workarounds and `cmdlineappend:`. All are runtime-only and "do not effect permanent changes to the Wine prefix" ([README](https://github.com/ValveSoftware/Proton#runtime-config-options)).
- **ARM64 Proton** [S/V]: Proton 11 betas bundle FEX for ARM64 hosts like Steam Frame ([GamingOnLinux, 2026-05](https://gamingonlinux.com/2026/05/proton-11-0-1-beta-3-brings-fex-upgrades-for-linux-arm64-like-the-steam-frame)). The repo carries `FEX/` and `toolmanifest_arm64.vdf` [V].
- [I] **This is the strongest design to copy:**
  - Prefixes are disposable and per-game, built from a template.
  - Fixes are runtime configuration keyed by game ID.
  - The compatibility tool is versioned and pinned per game.

---

## 3. Top 15 pain points of Mac Wine gaming, and wintomac's answer to each

Evidence base:
- **Whisky issue tracker:** 958 issues; keyword counts over titles, pulled with `gh issue list`. Steam: 106. Bottle or install: 73. Store launchers: 67. Crash: 65. .NET, vcrun or winetricks: 41. Graphics or black screen: 28. Retina or fullscreen: 26. Controllers: 25. Performance: 25. Audio: 19. Mouse or keyboard: 19. [V]
- **Release notes** from CrossOver, Heroic and Gcenx.

| # | Pain point | Evidence | wintomac response [I] |
|---|---|---|---|
| 1 | **Windows Steam client won't install, open or render in Wine** | Top Whisky threads: [#1199](https://github.com/Whisky-App/Whisky/issues/1199) (67 comments), [#946](https://github.com/Whisky-App/Whisky/issues/946), [#1338](https://github.com/Whisky-App/Whisky/issues/1338), [#41](https://github.com/Whisky-App/Whisky/issues/41). Heroic removed its Steam installer in 2026-01. CEF paints black on Wine 11 ([steam-on-m1-wine](https://github.com/notpop/steam-on-m1-wine/)) | Don't make the Windows Steam UI the library. Read the library from macOS Steam or the Web API, and download Windows depots natively (see doc 03). Run Windows Steam only as a hidden background dependency for `steam_api` DRM, with CEF and GPU workarounds in its recipe |
| 2 | **Third-party launchers break** (Battle.net, EA, Rockstar, Ubisoft, HoYoPlay) | [#666](https://github.com/Whisky-App/Whisky/issues/666), [#803](https://github.com/Whisky-App/Whisky/issues/803), [#835](https://github.com/Whisky-App/Whisky/issues/835), [#273](https://github.com/Whisky-App/Whisky/issues/273). CrossOver point releases are mostly launcher fixes | Launchers are first-class "dependency recipes" (as in Lutris) with their own pinned runtime and a test in CI. Prefer native store CLIs where they exist (legendary, gogdl) |
| 3 | **Anti-cheat / DRM walls found too late** | Parallels: games pass the launcher, then fail when anti-cheat loads ([2026-09-25](https://www.parallels.com/blogs/crossover-mac-limitations/)) | Run PE and YARA-style scans (as in Bottles Eagle) plus recipe data, and show "won't run: kernel anti-cheat" **before** the download |
| 4 | **Picking a graphics backend is guesswork** | Whisky, Heroic and Sikarugir all expose toggles; Heroic ships "DXMT variants" of each Wine build | Auto-select from D3D imports, the engine, and recipe or ProtonDB hints. Use a fallback chain (D3DMetal ↔ DXMT → DXVK/MoltenVK) with crash or black-screen detection, and remember the result per game. wined3d is a fallback for D3D≤9 only, because it reports FL 9_3 on macOS (doc 02 §8; 00-digest cross-check) |
| 5 | **Updates break working games** (macOS, game, launcher or Wine) | macOS 15.4 broke Whisky ([MacRumors](https://www.macrumors.com/2025/04/23/whisky-ends-mac-gaming-tool-crossover/)); CrossOver 26.3 "Fix for Epic Games Launcher downloads not working on Mac after update" | Pin runtime and recipe versions per game (as in Proton), keep a "last known good" rollback, and run nightly smoke tests on a fixed title set |
| 6 | **Bottle/prefix confusion and bloat; no migration** | [#440](https://github.com/Whisky-App/Whisky/issues/440); the CrossOver ARM64 preview can't convert bottles | Hidden per-game prefixes built from a template, with tracked_files-style upgrades, APFS clones to dedupe, and snapshots (as in Bottles versioning) |
| 7 | **Missing runtimes** (.NET, VC++, DirectX redistributables, fonts); winetricks is painful on Mac | 41 Whisky issues; Heroic 2.20.1 fixed winetricks PATH on Mac; Gcenx GPTK 3.0-1 "fixed vcrun installers" | Recipes declare dependencies, installed from a pinned, checksummed manifest. Bundle a pinned winetricks (LGPL-2.1) as a fallback, never relying on the system copy |
| 8 | **Controllers not detected or mismapped** | [#475](https://github.com/Whisky-App/Whisky/issues/475); CrossOver 25.1.0 wired Xbox fix; Gcenx bumped SDL2 "for Xbox wired controllers on macOS Sequoia" ([releases](https://github.com/Gcenx/game-porting-toolkit/releases)) | Ship and pin our own SDL in the runtime, add per-game mapping, and offer a controller test screen in the UI |
| 9 | **Retina/HiDPI, fullscreen and resolution** | [#435](https://github.com/Whisky-App/Whisky/issues/435); changing CrossOver High Resolution Mode needs a bottle restart [S] ([Blendlogic](https://blendlogic.com/posts/crossover-mac-gaming-guide.html)) | Set Retina mode per game before launch, add notch-aware fullscreen and borderless presets, and show the effective render resolution |
| 10 | **Mouse and keyboard feel** (Unity mouse, Cmd vs Ctrl, cursor capture) | CrossOver 26.1 "mouse input fix for many Unity games"; 19 Whisky input issues | Per-game Cmd↔Ctrl remap, raw mouse and cursor clipping, and an option to disable macOS acceleration |
| 11 | **Audio crackle or missing sounds** | [#445](https://github.com/Whisky-App/Whisky/issues/445), [#637](https://github.com/Whisky-App/Whisky/issues/637), [#233](https://github.com/Whisky-App/Whisky/issues/233) | Recipe-level CoreAudio buffer and latency settings, and a known-issue flag shown in the UI |
| 12 | **Cutscenes and video** (Media Foundation) | [#1350](https://github.com/Whisky-App/Whisky/issues/1350); Gcenx GPTK 1.1 without GStreamer meant "games requiring Media Foundation won't function" | Bundle GStreamer with the needed plugins in every runtime, as GPTK 3.0-3 does (GStreamer 1.28.1) |
| 13 | **Wrong hardware detection or missing CPU features** | Diablo IV "No GPUs found" [#863](https://github.com/Whisky-App/Whisky/issues/863); AVX settings in Whisky (`avxEnabled`) and Heroic (2.17.1) | Per-recipe GPU vendor and VRAM reporting; advertise Rosetta AVX automatically when a game needs it |
| 14 | **Trust friction:** Gatekeeper and quarantine, antivirus false positives, scam mirrors, file-access prompts | Sikarugir README; [#479](https://github.com/Whisky-App/Whisky/issues/479) Core Keeper read/write | Downloads verified by checksum and signature from pinned URLs; prefixes under `~/Library/Application Support`; quarantine cleared only on artifacts we verified; documented ad-hoc signing |
| 15 | **Platform cliff:** Rosetta 2 ends in macOS 28; Intel and 32-bit dropped | CrossOver 27 drops Intel and 32-bit bottles; Apple's Rosetta timeline (§2.1) | Abstract the x86 translator: Rosetta now, FEX or ARM64EC Wine later. Use Wine's WoW64 for 32-bit. Apple Silicon only from day one |

---

## 4. Features that most improved "native feel"

Ranked by how much they changed outcomes across these projects [I, from the evidence cited]:

1. **D3DMetal (GPTK)** made DX12 and many DX11 AAA games playable. It went from CrossOver 23.5 (2023) to D3DMetal 3.0 in CrossOver 26 (2026). GPTK 4 (announced at WWDC 2026-06-08) adds Metal 4, HDR, upscaling and frame generation to the evaluation environment ([Apple](https://developer.apple.com/games/game-porting-toolkit/)) [V].
2. **DXMT**, a direct D3D10/11-to-Metal path with no Vulkan hop. It is CrossOver's alternative since 25.0, the Sikarugir and frankea-Whisky default, and in Heroic since 2.19. Releases have been steady: v0.72 (2025-12) to v0.80 (2026-04) [V].
3. **msync** (Mach-semaphore synchronization, the macOS analogue of esync, fsync and ntsync) cut CPU overhead. It shipped in CrossOver 23.7, and Whisky used it as the default [V].
4. **Retina / High Resolution Mode**, which gives a sharp image on HiDPI panels [V, CrossOver and Whisky].
5. **Rosetta AVX/AVX2 advertising**, which unblocked games that hard-require AVX [V, Whisky and Heroic settings].
6. **Metal HUD and Metal capture switches**, which give users perf feedback much like native games ([Whisky BottleSettings](https://github.com/Whisky-App/Whisky/blob/main/WhiskyKit/Sources/WhiskyKit/Whisky/BottleSettings.swift)).
7. **Updated SDL for controllers.** Small bumps fixed whole controller families [V, Gcenx and CrossOver].
8. **Library UX:** cover art (SteamGridDB in Heroic 2.21), playtime, Dock progress (Mythic's DockProgress), Discord presence, and per-game shortcuts in Launchpad and Spotlight.
9. **Standalone `.app` wrappers** (Wineskin and Sikarugir): the game behaves like a Mac app, with Dock icon, Cmd-Tab and Spotlight.
10. **Upscaling / frame generation** (MetalFX via GPTK 3+/4). It is valuable but experimental; DLSS→MetalFX translation is **unverified** in my sources.

---

## 5. Licensing implications of reusing code

| Source | License (verified) | What wintomac can do |
|---|---|---|
| Wine (CrossOver source, Gcenx builds) | LGPL-2.1+ | Ship binaries and run them as separate processes, from any app license. **We must provide corresponding source** for every Wine build we distribute, by mirroring tarballs next to our pins |
| DXMT | LGPL-2.1+ since 2026-04-25; MIT up to v0.80 ([LICENSE.OLD](https://github.com/3Shain/dxmt/blob/main/LICENSE.OLD)) | Redistribute the DLLs with source and notice. Code from MIT-era ≤v0.80 can be reused permissively |
| DXVK | Zlib | Unrestricted, attribution appreciated |
| MoltenVK | Apache-2.0 | Redistribute with NOTICE |
| FEX | MIT | Free to bundle or adapt; see the CrossOver and Proton precedent |
| winetricks | LGPL-2.1 | Bundle unmodified, with source |
| Whisky, Heroic, legendary, gogdl, nile, Bottles, Lutris, umu-launcher, umu-database, Mythic | **GPL-3.0** | Copying code requires wintomac to be GPL-3.0-compatible. **Invoking them as separate CLIs** (legendary or gogdl as subprocesses) is aggregation, so it is fine under any license if we ship their source or a source link |
| umu-protonfixes | BSD-2-Clause | Port fix logic freely with attribution |
| Proton top level | BSD-3-Clause; components keep their own licenses | Design and scripts reusable with notice |
| ProtonDB data dumps | **ODbL** (contents under DbCL) ([protondb-data](https://github.com/bdefore/protondb-data)) | Usable as hints with attribution. A database derived from it and *publicly distributed* must be offered under ODbL |
| Lutris installer scripts | lutris.net site is AGPL-3.0; per-script licensing is unclear | Don't bulk-import. Write our own recipes and treat theirs as reference |
| Bottles dependency manifests | No license file | Ideas only |
| Sikarugir Launcher and Creator; Porting Kit | Not open source | Ideas only |
| DepotDownloader / SteamKit | GPL-2.0 / LGPL-2.1 | DepotDownloader can't be merged into GPL-3.0-only code. Use it as a subprocess or reimplement |
| D3DMetal / GPTK | Apple proprietary | The license copy in the Sikarugir repo (labeled 4.0) grants use only "for developing, testing, or evaluating video games." It also allows distribution "solely for non-commercial purposes," with D3DMetal.framework separable and notices kept ([PDF](https://github.com/Sikarugir-App/Sikarugir/blob/main/D3DMetal/4.0/License.pdf)) [V for that copy]. That copy was re-typed in TextEdit, so confirm it against Apple's GPTK 4 download before deciding to bundle (see the D3DMetal topic doc). **No reverse engineering or modification** |

[I] Net effect: **GPL-3.0-or-later for wintomac** maximizes what we can legally reuse (Whisky's PE and `.lnk` code, Heroic's store glue, Eagle's rules, umu-database). It doesn't conflict with Tauri (MIT/Apache) or with loading LGPL Wine and proprietary D3DMetal into a *separate* Wine process. A permissive license would cut us off from all GPL code.

---

## Recommendations for wintomac

1. **Copy Proton's model, not Whisky's.** Use disposable per-game prefixes cloned from a template (`default_pfx` plus `tracked_files` upgrades), a pinned runtime per game, and fixes as runtime configuration keyed by game ID. Expose "bottles" only in an advanced view.
2. **Use a umu-style cross-store game ID and a recipe database.** It holds backend choice, env vars, dependencies, DLL overrides, launch args and known issues. Seed it from umu-protonfixes (BSD) logic and ProtonDB (ODbL, with attribution), and version it separately from the app.
3. **Auto-select the graphics backend with a measured fallback chain.** Use a PE and YARA analyzer modeled on Bottles Eagle, which also flags kernel anti-cheat before download. Make DXMT the D3D10/11 default where it works, D3DMetal for DX12 (when licensed or imported), DXVK→MoltenVK as fallback, and wined3d for D3D≤9/DirectDraw only (it cannot run D3D10/11 on macOS; doc 02 §8). Watch KosmicKrisp as a MoltenVK replacement.
4. **Never make the Windows Steam UI the user's library.** Use native auth and library listing, native depot download, and run Windows Steam headless only for DRM. Treat other launchers as dependency recipes with CI smoke tests (see doc 03).
5. **Plan for the end of Rosetta now.** Build an `x86_translator` abstraction (Rosetta | FEX), go Apple Silicon only, use WoW64 for 32-bit, and track CrossOver's ARM64 and FEX work and Proton-ARM64 as references.
6. **Make export self-contained by default, as the user requires ("standalone")**, with an opt-in bundle that references the shared runtime. To avoid Sikarugir-style bloat, APFS-clone (`clonefile`) the runtime into the bundle instead of copying it. Sign ad-hoc and document quarantine. *(00-digest cross-check: this originally recommended the shared runtime as the default.)*
7. **License wintomac GPL-3.0-or-later.** Mirror LGPL sources for every Wine, DXMT and winetricks build we pin, and invoke legendary and gogdl as subprocesses for Epic and GOG later.
8. **Be a good upstream citizen.** Send fixes to Wine, DXMT and Gcenx. This avoids the "zero contribution" critique that ended Whisky, and keeps us from shipping a private Wine fork.

## Open questions

1. Does Apple's *current* GPTK 4 download carry the same "non-commercial distribution" clause as the Sikarugir copy? Does an open-source, free wintomac fetching D3DMetal from our own mirror qualify? This needs the D3DMetal topic doc or legal review.
2. Is the user OK with **GPL-3.0-or-later** for wintomac, given that a permissive license rules out reusing Whisky, Heroic, Bottles and umu code?
3. When will CodeWeavers' macOS FEX changes be public, and under what license? FEX is MIT, but their Wine-side ARM64EC glue would be LGPL. Can wintomac adopt FEX before macOS 28 (expected around autumn 2027)?
4. Which DXMT version should be the baseline? v0.80 is the last MIT release; later releases are LGPL, which is fine for redistribution but matters if we patch it.
5. Should wintomac publish its own compatibility reports, which would create an ODbL obligation if mixed with ProtonDB data? Or keep ProtonDB data strictly as client-side hints?
6. Should we contribute to or coordinate with the frankea Whisky fork, Heroic (whose Mac Steam integration is in testing) or Sikarugir, instead of duplicating launcher-recipe work?
7. The Whisky archive date conflicts (2025-04-09 per the fork README, last push 2025-05-11 per the GitHub API). This is minor, but cite carefully.
