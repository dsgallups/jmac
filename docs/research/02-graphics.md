# 02 — Graphics translation on macOS (D3D8–12, OpenGL, Vulkan)

Research date: 2026-11-01. Dev target: Apple M4 Max, macOS 26.6.2 (Tahoe), Rosetta 2 present (checked locally with `sw_vers`/`pgrep oahd`).

**Legend.** **[V]** = checked against a primary source (vendor doc, release notes, source code, the license text itself).
**[R]** = reported by a third party (another launcher's code or notes, press). **[I]** = my inference.
GitHub release dates come from `gh api` (exact ISO timestamps). Dates on HTML release pages that show no year are labelled as such.

---

## 1. Summary

- **D3DMetal (Apple)** is still the only production D3D12→Metal path. Shipping: **3.0** (in CrossOver 26.0, 2026-02-10). In beta: **4.0** (GPTK 4, WWDC26; beta 3 is the newest build seen in late Oct 2026). It is **x86_64-only**, so it needs Rosetta, and it is 64-bit-PE-only. **[V/R]**
- **DXMT** (Metal-native D3D10/11, open source) has matured to the best default for D3D11 (v0.80, 2026-04-23; main is far ahead, and a D3D12 effort started in 2026-07). **[V]**
- **MoltenVK 1.4.2** (2026-07-24) still lacks geometry shaders and transform feedback. As a result, **upstream DXVK ≥2.x does not run on stock MoltenVK**, and Mac users rely on DXVK-macOS 1.10.x or patched forks. **[V]**
- **KosmicKrisp** (LunarG, in Mesa) is Vulkan 1.4 conformant, needs macOS 26 and Apple Silicon, and **began advertising `geometryShader` on 2026-10-29**. That makes it the first stock Vulkan-on-Metal driver that meets upstream DXVK's hard feature requirements. Not yet tested by anyone with DXVK. **[V code / I compat]**
- **License:** wintomac **must not auto-download D3DMetal from Apple**. It **should not bundle it in v1**; the plan is a guided import from the user's own Apple download (§3.4).
- **Strategic risk:** general Rosetta support ends after macOS 27, and macOS 28 keeps only a games subset ([V Apple support 102527](https://support.apple.com/en-us/102527)). D3DMetal has no arm64 build, and CodeWeavers' arm64 CrossOver Preview build (July 2026, ahead of CrossOver 27) ships with "No D3DMetal" (§2).
- **Fact-check correction:** wined3d's GL renderer on macOS tops out at **SM3 / FL 9_3**, not FL 10_1 (measured locally, §8). So wined3d is a D3D≤9 path only and never a D3D10/11 fallback.

## 2. Platform constraints

| Constraint | Detail | Src |
|---|---|---|
| OpenGL frozen at 4.1 core | No compute shaders (GL 4.3) and no image load/store (GL 4.2). Local probe (M4 Max, macOS 26.6.2, `4.1 Metal - 90.5`, 43 extensions) also finds no `GL_EXT_shader_integer_mix` and no `GL_{ARB,EXT}_polygon_offset_clamp`. wined3d needs the first for SM4 and the second for any FL 10_x. So wined3d's GL path tops out at **SM3 / D3D feature level 9_3** (corrected; see §8). | [V wined3d `shader_glsl_get_shader_model`](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/wined3d/glsl_shader.c), [V `feature_level_from_caps`](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/wined3d/adapter_gl.c), local test |
| No native Vulkan | Only MoltenVK / KosmicKrisp (both layered on Metal). | §5 |
| Metal 4 | Required by KosmicKrisp and d9mt (macOS 26+). D3DMetal 4 uses Metal 4 for DX12 by default on macOS 27. | [V LunarG](https://www.lunarg.com/products/kosmickrisp/), [V GPTK 4.0b2 Read Me (mirror)](https://github.com/Sikarugir-App/Sikarugir/tree/main/D3DMetal/4.0) |
| Apple GPU MSAA | Supports 1/2/4 samples only, so games that ask for 8x MSAA without checking fail. | [R Highball manifest r28](https://github.com/gauthierpiarrette/highball/blob/main/spike/engine-manifest.json) |
| Rosetta sunset | macOS 27 is the last release with general Rosetta. Starting with macOS 28, Rosetta covers only certain older, unmaintained games that rely on Intel-based frameworks. | [V Apple support 102527, published 2026-09-21](https://support.apple.com/en-us/102527), [R MacRumors thread quoting Apple](https://forums.macrumors.com/threads/macos-28-and-rosetta-2-rosetta-functionality-will-be-available-only-for-certain-older-unmaintained-games-that-rely-on-intel-based-frameworks.2485450/), [R macos-tahoe.com](https://macos-tahoe.com/blog/rosetta-2-ending-macos-27-intel-app-audit-guide-2026/) |
| arm64 Wine is arriving | CodeWeavers' **CrossOver Preview** build (announced 2026-07-31) runs natively on arm64 via its own FEX port, from macOS 26.5. CodeWeavers lists "No D3DMetal in this build" and recommends DXMT. It is placed ahead of CrossOver 27, expected early 2027; iThinkDiff instead says the target is CrossOver 28; doc 01 §3 read the CodeWeavers post via its RSS feed, which says CrossOver 27, "early next year" (00-digest cross-check). Separately, CrossOver 27 drops Intel Macs and 32-bit bottles (CodeWeavers, 2026-06-11). MetalSharp v1.0.0 (2026-10-28) ships arm64 Wine 11.20 with FEX/ARM64EC (macOS 26.4+), and confirms that D3DMetal "can't run through FEX". | [R CodeWeavers blog via Owler mirror](https://www.owler.com/reports/codeweavers/codeweavers-blog-meredith-johnson--crossover-previ/1785614130392), [R CodeWeavers "What's in and out for CrossOver 27"](https://www.codeweavers.com/blog/mjohnson/2026/6/11/whats-in-and-whats-out-for-crossover-27) (HTTP 403 to fetchers), [R iThinkDiff 2026-08-02](https://www.ithinkdiff.com/?p=343215), [R MacMagazine 2026-07-31](https://macmagazine.com.br/post/2026/07/31/crossover-27-ganha-versao-de-teste-com-suporte-a-chips-apple-silicon/), [R AppleInsider 2026-06-11](https://appleinsider.com/articles/26/06/11/crossover-a-windows-to-mac-gaming-tool-goes-apple-silicon-only), [V MetalSharp v1.0.0](https://github.com/metalsharp/MetalSharp/releases/tag/v1.0.0) |

## 3. Apple Game Porting Toolkit / D3DMetal

### 3.1 Versions and capabilities

| Version | Date | Notes | Src |
|---|---|---|---|
| GPTK 3.0 (D3DMetal 3.0) | Gcenx builds (exact dates from `gh api`): beta1 2025-06-12, beta2 2025-07-11, beta3 2025-08-06, beta4 2025-09-05, beta5 2025-10-10, final **2025-12-05**. Repacks 3.0-1 and 3.0-2 on 2026-02-13, 3.0-3 on 2026-03-03. MacPorts `d3dmetal` is at 3.0. | Shipped in CrossOver 26.0 (2026-02-10) and Sikarugir Template 1.0.4. Gaps reported by others: DX12 **timestamp queries resolve to 0**, and the shader model stops at **SM 6.6**. | [V Gcenx releases](https://github.com/Gcenx/game-porting-toolkit/releases), [V CrossOver changelog](https://www.codeweavers.com/crossover/changelog), [R Highball `Bottle.swift`](https://github.com/gauthierpiarrette/highball/blob/main/Sources/HighballKit/Bottle.swift) |
| GPTK 4.0 beta 1–3 (D3DMetal 4.0bN) | Announced at WWDC26 (June 2026). Beta 2 was out by 2026-08-04. Beta 3 was in use by 2026-10-15 (Highball shim built for it; a third-party mirror of the 4.0b3 framework was published 2026-10-21). Apple's GPTK page says "Game Porting Toolkit 4" without a beta number. No final release was found as of 2026-11-01. | DX12 **runs on a Metal 4 backend by default on macOS 27** (`D3DM_MTL4`), and there is a new FPS cap (`D3DM_MAX_FPS`). Apple's GPTK page also lists sparse buffers/textures, HDR, upscaling, denoising, frame generation and Metal 4 for the evaluation environment. Macworld measured GTA V at 106→176 fps (GPTK 3 vs 4 beta, M4 Pro). | [V Apple GPTK page](https://developer.apple.com/games/game-porting-toolkit/), [V Read Me 4.0b2](https://github.com/Sikarugir-App/Sikarugir/tree/main/D3DMetal/4.0), [R Silo STATUS](https://github.com/mikaelhug/Silo/blob/main/STATUS.md), [R Macworld 2026-07-16](https://www.macworld.com/article/3189951/apples-latest-game-porting-toolkit-beta-changed-how-i-think-about-mac-gaming.html) |

**Requirements (4.0b2 Read Me) [V]:**
- Apple Silicon and macOS 15+; 16 GB RAM recommended.
- Must be paired with a custom Wine. Apple names Gcenx's casks and CrossOver.
- Framework `LSMinimumSystemVersion` is still 14.0 **[R Silo]**.
- Arch is x86_64 only (MacPorts `supported_archs x86_64`, "only works on Apple Silicon") [V Portfile](https://github.com/macports/macports-ports/blob/master/devel/d3dmetal/Portfile).
- 64-bit PEs only; 32-bit D3D10/11 must fall back to DXMT **[R Highball, Sikarugir README]**.

**APIs:**
- DX11 and DX12, including DXR. **[V CodeWeavers](https://codeweavers.helpjuice.com/en_US/advanced-settings-in-crossover-mac-26)**
- `d3d10.dll` is only a stub. MacPorts deletes it as a "useless stub". **[V Portfile]**
- DLSS→MetalFX works for upscaling. I found no documented mapping of DLSS frame generation to the MetalFX frame interpolator. **[I]**

### 3.2 D3DMetal environment variables (GPTK 4.0b2 Read Me unless noted)

| Variable | Effect |
|---|---|
| `D3DM_SUPPORT_DXR` | Exposes DXR in the DX12 layer. **Default 0 on M1/M2, 1 on M3 and later** (so it is on by default on the M4 Max). |
| `ROSETTA_ADVERTISE_AVX` | Default 0. On macOS 15+, Rosetta advertises AVX/AVX2 in cpuid. It only changes what is advertised, not what is available. |
| `D3DM_ENABLE_METALFX` | Default 0. On macOS 26+, DLSS calls are converted to MetalFX. Also requires renaming `nvngx-on-metalfx.{dll,so}`→`nvngx.*` and copying `nvngx.dll` and `nvapi64.dll` into the prefix's `system32`. |
| `D3DM_MTL4` | Defaults to 1 on macOS 27+. Set 0 to force the Metal 3 DX12 backend. |
| `D3DM_MAX_FPS` | Caps the frame rate. |
| `MTL_CAPTURE_ENABLED=1`, `D3DM_DXIL_PROCESS_DEBUG_INFORMATION=1` | Metal debugger capture via `gpucapture` (macOS 27+, SIP off). |
| `D3DM_NVNGX_PATH` | Where NGX finds its core (≤129 chars). D3DMetal writes this path to `HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore\FullPath`. **[R Highball]** |
| `WINEESYNC` with msync | Whisky also set `WINEESYNC=1` under MSync because "D3DM detects ESYNC" (the values are hardcoded in libd3dshared). **[V Whisky src](https://github.com/Whisky-App/Whisky/blob/main/WhiskyKit/Sources/WhiskyKit/Whisky/BottleSettings.swift)** |

Logs go to the terminal and to the system log with a `D3DM` prefix (category "D3DMetal"). The shader cache lives at `$(getconf DARWIN_USER_CACHE_DIR)/d3dm/<game>/shaders.cache`; delete it to recover from a corrupt cache. **[V Read Me]**

### 3.3 File layout and how others integrate it

**Apple payload [V].** The DMG is `Evaluation_environment_for_Windows_games_<ver>.dmg` (~25 MB; the full GPTK DMG is ~100 MB). It is served from `download.developer.apple.com/Developer_Tools/Game_Porting_Toolkit_<ver>/` and **requires an Apple Developer sign-in**. MacPorts says plainly that it "cannot download the needed files automatically". Layout of `redist/lib/`:
- `external/D3DMetal.framework`
- `external/libd3dshared.dylib`
- `wine/x86_64-windows/{d3d10,d3d11,d3d12,d3d12core,dxgi,nvapi64,nvngx-on-metalfx}.dll`
- `wine/x86_64-unix/*.so`: symlinks to `libd3dshared.dylib`

The DMG also contains `License.rtf`, `Acknowledgements.rtf` and `Read Me.rtf`.

Sources: [V MacPorts Portfile](https://github.com/macports/macports-ports/blob/master/devel/d3dmetal/Portfile), [R Bridgeplay license map](https://github.com/raymondchins/Bridgeplay/blob/main/docs/GPTK-LICENSE.md), [R MetalSharp installer](https://github.com/metalsharp/MetalSharp/blob/main/scripts/install-gptk-runtime.sh). Apple-signed Mach-Os can be checked with `codesign -R 'anchor apple'` **[R Bridgeplay]**.

| Integrator | Where D3DMetal lives / how it is selected | Src |
|---|---|---|
| Gcenx `game-porting-toolkit` cask | `/Applications/Game Porting Toolkit.app/Contents/Resources/wine/lib/{external,wine}`. Apple's Read Me tells users to `ditto redist/lib/` over these folders to upgrade. | [V Read Me](https://github.com/Sikarugir-App/Sikarugir/tree/main/D3DMetal/4.0) |
| CrossOver 26.x | `CrossOver.app/Contents/SharedSupport/CrossOver/lib64/apple_gptk/{external,wine}`. Graphics backend is set per bottle: Auto (CodeWeavers' proprietary per-game DB, falling back to wined3d) / D3DMetal / DXMT / DXVK / wined3d. Its DLSS (MetalFX) switch works for D3DMetal and DXMT only. Env names seen in third-party scripts: `CX_GRAPHICS_BACKEND`, `CX_APPLEGPTK_LIBD3DSHARED_PATH`. DXMT lives in `.../CrossOver/lib/dxmt`. | [V Read Me], [V CodeWeavers doc](https://codeweavers.helpjuice.com/en_US/advanced-settings-in-crossover-mac-26), [R NotProton](https://github.com/NotProtonNot/NotProton), [V DXMT wiki](https://github.com/3Shain/dxmt/wiki) |
| Whisky (**archived**; last push 2025-05-11; README: "no longer actively maintained") | D3DMetal was the default inside its GPTK-derived Wine. The DXVK toggle switched to `WINEDLLOVERRIDES=dxgi,d3d9,d3d10core,d3d11=n,b`. Toggles set `MTL_HUD_ENABLED`, `METAL_CAPTURE_ENABLED`, `ROSETTA_ADVERTISE_AVX` and `D3DM_SUPPORT_DXR`. A community fork, frankea/Whisky (app-v3.7.0, 2026-08-30), has users import GPTK themselves. | [V repo](https://github.com/Whisky-App/Whisky), [V src], [R frankea](https://github.com/frankea/Whisky/releases) |
| Sikarugir (Kegworks successor) | Its Template bundles D3DMetal 3.0 (Template 1.0.4; toggle, 64-bit), DXMT v0.74 (default), d9vk, cnc-ddraw and KosmicKrisp v20260903 (Template 1.0.15). Template 1.0.14 removed DXMT's WIP `d3d12`. | [V Template releases](https://github.com/Sikarugir-App/Template/releases), [V README](https://github.com/Sikarugir-App/Sikarugir) |
| Highball (GPL-3.0, created 2026-08) | Renderers are per-launch directory overlays on `WINEDLLPATH_PREPEND`: `renderers/d3dmetal/{wine,external}`. Sets `CX_D3DMETALPATH` and adds `external` to `DYLD_FALLBACK_{LIBRARY,FRAMEWORK}_PATH`. Adds the DXMT overlay after D3DMetal so 32-bit titles fall through to it, and puts a timestamp-query shim `d3d12.dll` in front of D3DMetal's. Explicit license-acceptance gate. | [V Highball `Bottle.swift`](https://github.com/gauthierpiarrette/highball/blob/main/Sources/HighballKit/Bottle.swift) |

### 3.4 License: may wintomac auto-download or bundle D3DMetal?

The license is the "Apple Inc. Software License Agreement for Game Porting Toolkit", **ID EA18380 dated 8/17/2023** (fact-checked against the PDF text). The author compared two copies and found them word-for-word identical: [an RTF copy](https://github.com/dbc-hbin/d3dmetal-redistributable/blob/main/License.rtf) and [Sikarugir's PDF](https://github.com/Sikarugir-App/Sikarugir/tree/main/D3DMetal/4.0). **Correction:** Sikarugir's "D3DMetal/4.0" folder is *not* a final GPTK 4.0. Its Read Me is titled "Evaluation environment for Windows games 4.0 beta 2", so both copies are 4.0b2-era. No beta 3 or final license text was checked. Per the project's copyright policy I quote only the one decisive clause verbatim and paraphrase the rest closely, with section numbers. wintomac's importer should show the full text from the user's own DMG.

- **§1 Definitions.**
  - "Framework" means `D3DMetal.framework`.
  - "Redistributables" means the components in the toolkit's `/redist` directory.
- **§2A(i) Permitted use.** Install, internally use and test **solely to develop, test or evaluate video games for Apple-branded products**.
- **§2A(iii) Distribution.** The grant is to distribute the software, quote: *"solely for non-commercial purposes and in accordance with this Agreement, including Section 2C."*
- **§2A copies.** Every copy must reproduce Apple's copyright and proprietary notices.
- **§2C Separate distribution and limits.**
  - The bundle's components may not be separated for distribution. **However, the Framework in its entirety, or any part of the Redistributables, may be distributed separately.**
  - All such distribution remains subject to the §2A(iii) non-commercial restriction.
  - No use on non-Apple devices.
  - No renting, leasing, lending, hosting, selling or sublicensing (beyond §2A).
  - No service-bureau or time-sharing use.
- **§2D** No reverse engineering, modification or derivative works.
- **§5** Rights terminate on notice from Apple, or automatically on breach.
- The license contains **no clause about automated downloading**. Downloading is governed by Apple's developer terms instead:
  - **Apple Developer Agreement (2025-03-18), §1:** Apple Account credentials may not be shared with anyone. **§3:** the Site and Content may not be exploited in unauthorized ways or used to burden network capacity, and Content may not be redistributed. [V ADA PDF](https://developer.apple.com/support/downloads/terms/apple-developer-agreement/Apple-Developer-Agreement-20250318-English.pdf)
  - **Apple website terms:** forbid robots, spiders and page-scrapers. [V Apple ToU](https://www.apple.com/legal/internet-services/terms/site.html)

**Conclusion.**
1. **Auto-download from Apple: NO.** It needs the user's Apple Account session, credential handling is barred by ADA §1, and scripted access to the portal conflicts with ADA §3 and the website terms.
2. **Bundling or mirroring D3DMetal in wintomac's own releases is plausibly permitted by §2A(iii) and §2C**, as long as it is free, the framework is complete and unmodified, and the notices are kept. Community projects already do this: Gcenx casks, the Sikarugir Template, the Bridgeplay installer, the dbc-hbin mirror.
3. **But the license does not clearly cover end users *playing* games (§2A(i)).** Bridgeplay records this as unresolved. Apple can also terminate on notice (§5).
4. The user's requirement was to auto-download or bundle *only if the license allows it*. **The answer for v1 is guided import:**
   - The user downloads the DMG from Apple with their own account and accepts Apple's terms themselves.
   - wintomac then detects it (e.g. `~/Downloads/Evaluation_environment_for_Windows_games_*.dmg` or `Game_Porting_Toolkit_*.dmg`).
   - It mounts the DMG read-only, verifies the Apple signature, and copies `redist/lib` unmodified with `License.rtf`.
   - With this flow wintomac is never a distributor.
   - **Standalone `.app` export must exclude D3DMetal by default** (export falls back to DXMT). Including it should be an opt-in for personal use, with a "do not share" warning. **[I, not legal advice]**

## 4. DXMT (Metal-native D3D11/D3D10)

| Item | Detail | Src |
|---|---|---|
| Releases | v0.72 (2025-12-11): shared resources via D3DKMT (Wine 10.18+), experimental Intel Macs. v0.73 (2026-01-21). v0.74 (2026-03-10). **v0.80 (2026-04-23)**: timestamp queries, MTLFence sync, nvapi UAV overlap. | [V gh releases](https://github.com/3Shain/dxmt/releases) |
| Activity | Repo last pushed 2026-10-30. The D3D12 target commit was authored 2025-07-08 and landed on `main` 2026-07-06. D3D12 tessellation and geometry-shader pipeline commits followed on 2026-10-26, but nothing D3D12 is released yet. A v1.0 plan is open (#151): GS stream-out, null binding, cross-process rendering. | [V gh API](https://github.com/3Shain/dxmt/issues/151) |
| License | MIT through v0.80, LGPL afterwards. | [V v0.80 notes](https://github.com/3Shain/dxmt/releases/tag/v0.80) |
| Requirements | macOS 14+ (15 recommended); all Apple Silicon. **Wine 8+ that exports the `winemac.drv` symbols DXMT needs**: CrossOver-source Wine works. Highball reports Gcenx's vanilla `wine-devel-11.15` has "no macdrv_functions export", so it is usable for WineD3D/DXVK only. **Fact-check, verified locally on Gcenx `wine-devel-11.21` (2026-10-31):** `nm -gU winemac.so` lists only `__wine_unix_call_funcs` and `__wine_unix_call_wow64_funcs`. DXMT's `winemetal_unix.c` uses `dlsym` to look up `macdrv_functions` (or `get_win_data` and similar), so on this build those lookups fail. *Cross-check (00-digest):* Gcenx **`wine-staging-11.21`** (sha256 `d7bcd5ab…d452`) is the same: `nm -gU winemac.so` lists only the two unix-call tables [V, static check]. Heroic's UI still recommends "Wine-Staging-macOS … paired with the DXMT tool" and copies DXMT into a staging copy ([dxmt.ts](https://github.com/Heroic-Games-Launcher/HeroicGamesLauncher/blob/main/src/backend/tools/dxmt.ts)); on 11.21 that pairing cannot create Metal views [I, not run]. | [V wiki](https://github.com/3Shain/dxmt/wiki/Device-System-Runtime-Specifications), [R Highball manifest](https://github.com/gauthierpiarrette/highball/blob/main/spike/engine-manifest.json) |
| Files | `winemetal.so` goes in `x86_64-unix`. `winemetal.dll` goes in `x86_64-windows` **and** the prefix's `system32`. `d3d11.dll`, `dxgi.dll` and optionally `d3d10core.dll` go in `x86_64-windows` as builtins, or in `system32` with `WINEDLLOVERRIDES="dxgi,d3d11,d3d10core=n,b"`. Optional `nvapi64.dll`/`nvngx.dll` add DLSS. | [V wiki install guide](https://github.com/3Shain/dxmt/wiki) |
| Config | `DXMT_CONFIG` (`;`-separated keys from `dxmt.conf`): `d3d11.preferredMaxFrameRate`, `d3d11.metalSpatialUpscaleFactor`, `dxgi.customVendorId/DeviceId`, `dxgi.forceSDR`, `d3d11.maxFeatureLevel`, `dxmt.shaderMetalVersion` (310/320), `d3d11.maxTessFactor`. Also `DXMT_LOG_PATH`, `DXMT_ENABLE_NVEXT`, `DXMT_METALFX_SPATIAL_SWAPCHAIN`. | [V dxmt.conf](https://github.com/3Shain/dxmt/blob/main/dxmt.conf) |
| Extras | HDR (built-in XDR panels and HDR externals), DLSS SR→MetalFX temporal (Apple Silicon only). | [V wiki HDR / Vendor-Extensions](https://github.com/3Shain/dxmt/wiki) |
| Forks | **Mullion** ([dttdrv/mullion](https://github.com/dttdrv/mullion), LGPL-2.1, created 2026-10-05; used by MetalSharp's FEX build) is a DXMT fork doing D3D12→Metal at FL 12_2. MetalSharp says it is in active development. | [R MetalSharp v1.0.0](https://github.com/metalsharp/MetalSharp/releases/tag/v1.0.0) |

## 5. Vulkan on Metal: MoltenVK vs KosmicKrisp

| | MoltenVK | KosmicKrisp |
|---|---|---|
| Latest | **v1.4.2, 2026-07-24**: `gl_DrawID`, native min/max sampler filtering, many fixes; min target macOS 12. v1.4.1 (2025-11-30): new descriptor implementation (`MVK_CONFIG_LIVE_CHECK_ALL_RESOURCES=1` as an escape hatch) and maintenance9. [V](https://github.com/KhronosGroup/MoltenVK/releases) | Mesa main. Vulkan 1.4 conformance announced Sept 2026 (CTS 1.4.6.2 per commit 2026-09-28; the LunarG post's header says 2026-09-25, though its body text says 2025). LunarG's product page headline reads "Production-ready Vulkan on Apple silicon". The Mesa release numbers (in Mesa since 26.0, Vulkan 1.4 in 26.2) are (unverified; from Phoronix). Ships in the LunarG Vulkan SDK. [V LunarG](https://www.lunarg.com/kosmickrisp-achieves-vulkan-1-4-conformance-on-apple-silicon/), [R Phoronix 2026-10-03](https://www.phoronix.com/news/KosmicKrisp-Vulkan-1.4-2026) |
| Platforms | macOS 12+, Intel and Apple GPUs | **macOS 26+, Apple Silicon only, Metal 4** [V](https://www.lunarg.com/products/kosmickrisp/) |
| Geometry shaders / XFB | **No.** Draft PR #2786 (2026-07-23) rebases GS and XFB. CodeWeavers and MetalSharp ship private GS patches. [V PR](https://github.com/KhronosGroup/MoltenVK/pull/2786) | **`geometryShader` advertised since 2026-10-29** (`kk: Advertise geometryShader`). XFB properties are present, but the extension is not exposed. Also exposes `shaderCullDistance`, `robustBufferAccess2`/`nullDescriptor`, `depthClipEnable` and tessellation. [V kk_physical_device.c](https://gitlab.freedesktop.org/mesa/mesa/-/blob/main/src/kosmickrisp/vulkan/kk_physical_device.c) |
| License | Apache-2.0 | MIT |
| Notes | Highball patches it (shadow-import readback). Upstream PR #2825 adds a linear-tiling fallback for RDR2. [V](https://github.com/KhronosGroup/MoltenVK/pull/2825) | Sikarugir bundles it. Performance is reported "close to MoltenVK, not far behind native Metal". [R Phoronix] |

**Selection [I].** Use the standard loader variable `VK_DRIVER_FILES` (or legacy `VK_ICD_FILENAMES`) pointing at the bundled ICD JSON. Gcenx Wine 11.x carries the patch "win32u: Enable host Vulkan portability enumeration" ([V](https://github.com/Gcenx/macOS_Wine_builds/releases)). That needs to be verified for each pinned Wine build. Note that Gcenx `wine-devel-11.21` bundles **MoltenVK 1.4.0** (logged as `[mvk-info] MoltenVK version 1.4.0` in a local run), not 1.4.2. To pin 1.4.2, wintomac has to swap the dylib/ICD.

## 6. DXVK on macOS

- **Upstream DXVK:** v3.0 (2026-06-25) introduced the `dxbc-spirv` compiler, descriptor heaps and a D3D9 fixed-function ubershader. v3.1 (2026-08-28). **v3.1.1 (2026-09-15)**. [V](https://github.com/doitsujin/dxvk/releases)
- **Upstream DXVK hard-requires** `geometryShader`, `shaderCullDistance`, `depthClipEnable`, `robustBufferAccess2` and `nullDescriptor`. Transform feedback is optional. [V dxvk_device_info.cpp](https://raw.githubusercontent.com/doitsujin/dxvk/master/src/dxvk/dxvk_device_info.cpp)
- **Stock MoltenVK lacks GS, cull distance, robustness2 nulls and depth clip.** Fact-checked in the [v1.4.2 `MVKDevice.mm`](https://github.com/KhronosGroup/MoltenVK/blob/v1.4.2/MoltenVK/MoltenVK/GPUObjects/MVKDevice.mm): `maxGeometryOutputVertices = 0`, `maxCullDistances = 0 // unsupported`, `robustBufferAccess2`/`nullDescriptor = false`, and no `VK_EXT_depth_clip_enable` in `MVKExtensions.def`. **[V]** So on MoltenVK, upstream DXVK only starts with patched MoltenVK and relaxed checks. Highball uses `DXVK_RELAX_FEATURES=1` in its own builds. **[R]**
- **Gcenx DXVK-macOS:**
  - The newest release is still **v1.10.3-20230507** (repacked 2024-07-23 without `d3d9`/`dxgi`). The default branch was last committed 2024-06-13.
  - D3D10/11 only. Needs Vulkan 1.2 (MoltenVK ≥1.2.0).
  - Optional DXVK-async (anti-cheat ban risk).
  - [V](https://github.com/Gcenx/DXVK-macOS/releases)
- **DXVK 1.10.x D3D9 ("d9vk"):** Sikarugir/Kegworks ships 1.10.4-async; Sikarugir says it needs macOS Tahoe. Silo found depth-compare (shadow) sampler failures in 1.10.3 D3D9, and says CrossOver ships the same version. [V Sikarugir](https://github.com/Sikarugir-App/Sikarugir), [R Silo](https://github.com/mikaelhug/Silo/blob/main/STATUS.md)
- **metalsharp/DXVK-MacOS v3.1.1-macos.1 (2026-10-29):**
  - Upstream 3.1.1 plus Gcenx's MoltenVK work.
  - Ships `d3d8`/`d3d9`/`d3d10core`/`d3d11`/`dxgi` for x86_64 and i386, plus ARM64X builds.
  - **Requires its own patched MoltenVK.** Per its README, upstream MoltenVK "renders parts of games wrong or not at all".
  - Highball offers its D3D9 per game only, because results were mixed.
  - [V README](https://github.com/metalsharp/DXVK-MacOS), [R Highball](https://github.com/gauthierpiarrette/highball/blob/main/spike/engine-manifest.json)
- **[I] Opportunity:** upstream DXVK 3.1.x on stock KosmicKrisp (Mesa main ≥2026-10-29) may now pass DXVK's device checks with no forks. This needs a prototype run before anything depends on it.

## 7. D3D12 without D3DMetal

| Path | Status | Src |
|---|---|---|
| Wine's built-in `d3d12` (vkd3d 1.18/1.19) | CrossOver 26 ships VKD3D 1.18, and Wine 11.3 moved to vkd3d 1.19. Highball reports that on a Mac it "creates no device" over MoltenVK. | [R Phoronix](https://phoronix.com/news/crossover-26), [R Highball `Bottle.swift`] |
| VKD3D-Proton (upstream v3.1, 2026-10-28) | Upstream does not target MoltenVK. Highball builds it with patches, uses DXVK's `dxgi`, and sets `VKD3D_RELAX_DEVICE_CAPS=1`, `VKD3D_FEATURE_LEVEL=12_0` and `VKD3D_SHADER_MODEL=6_6`. **metalsharp/VKD3D-Proton-MacOS v4.8 (2026-10-31)** claims SM 6.8, FL 12_1 (12_2 and DXR 1.1 with `MVK_CONFIG_ENABLE_EXPERIMENTAL_RAY_TRACING=1` on its custom MoltenVK), measured on an M4 with macOS 27.2. Fact-check: its README carries no "early access" label (the prior wording was wrong). MetalSharp calls it "in active development". The repo is created 2026-08-16 and **licensed AGPL-3.0**, unlike upstream's LGPL-2.1. It also bundles Apple's **Metal Shader Converter 4.0 beta 3** (`libmetalirconverter.dylib`, Apple license). Both matter for bundling. | [V repo](https://github.com/metalsharp/VKD3D-Proton-MacOS), [R Highball] |
| DXMT D3D12 / Mullion | Under development (§4). | — |

## 8. wined3d, D3D8/9 and older

- **wined3d GL renderer** is Wine's default on macOS. Wine 11.0 states the Vulkan renderer is "not yet at parity" and not the default; you select it with `WINE_D3D_CONFIG="renderer=vulkan"` [R GamingOnLinux](https://www.gamingonlinux.com/2026/01/windows-compatibility-layer-wine-11-arrives-bringing-masses-of-improvements-to-linux/page=1).
- **Feature-level ceiling on GL 4.1. [V source + local test; CORRECTED by fact-check, was "FL 10_1"]**
  - SM4 in wined3d needs `EXT_shader_integer_mix` (or GL 4.5). SM5 additionally needs `ARB_compute_shader`, `ARB_shader_image_load_store` and others ([`shader_glsl_get_shader_model`](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/wined3d/glsl_shader.c)).
  - Any FL 10_x also needs `ARB_polygon_offset_clamp` (or GL 4.6) ([`feature_level_from_caps`](https://raw.githubusercontent.com/wine-mirror/wine/master/dlls/wined3d/adapter_gl.c)).
  - macOS GL 4.1 core exposes none of these.
  - Local run: Gcenx Wine 11.21 `dxdiag` on an M4 Max with macOS 26.6.2 and `WINEDEBUG=trace+d3d_shader,trace+d3d`. The trace shows `Shader model 3.` and `GPU maximum feature level 0x9300`.
  - So wined3d-GL on a Mac is **D3D≤9 only**. It is **not viable for any D3D10/11 game**.
- **wined3d Vulkan renderer** (`WINE_D3D_CONFIG=renderer=vulkan`) over the MoltenVK 1.4.0 bundled with Gcenx 11.21 also reported `GPU maximum feature level 0x9300` in the same local test. KosmicKrisp could raise it **[I]**.
- **D3D8:** Wine d3d8 → wined3d. DXVK's d3d8 exists only in the metalsharp fork on Mac.
- **D3D9:** DXVK d9vk 1.10.x (default in Sikarugir/Highball) or wined3d-GL (SM3 works on GL 4.1). Highball found wined3d D3D9 lacks the DF16/DF24 formats that Source's CSM check needs [R]. **d9mt** (D3D9→Metal 4 via DXMT's `winemetal`, zlib, created 2026-10-12) is experimental: 3 games tested, macOS 26+ [V](https://github.com/jdrly/d9mt).
- **DirectDraw/D3D≤7:** wined3d. For 2D DirectDraw titles, **cnc-ddraw** (Sikarugir default) [V Sikarugir README].

## 9. OpenGL games

- **Default path:** Wine `opengl32` → winemac → Apple's OpenGL (deprecated, 4.1 core). Games needing GL 4.3+ (compute) or compat-profile features above 2.1 fail. **[V platform fact / I]**
- **WineMetalGL** (MetalSharp, LGPL-3.0-or-later, created 2026-07-30; **3.7.0 on 2026-10-23**):
  - Replaces Apple GL with GL 1.0–4.6 and GLES 2.0–3.2 written directly on Metal (glslang + SPIRV-Cross).
  - Ships as Wine modules `winemetalgl.{dll,so}` plus a forwarding `opengl32.dll`. Wine itself is unpatched.
  - Supports x86_64 Wine, arm64 Wine and CrossOver 27 arm64 bottles.
  - Its README claims it is "fully conformant with the Khronos GL-CTS". Its own table shows GL 4.6 at 99.98% passing with **22.33% of cases unsupported** (fact-checked). No Khronos conformant-product listing was found, so certification is (unverified) and probably absent **[V README / I]**. [repo](https://github.com/metalsharp/WineMetalGL)
- **Zink on KosmicKrisp:** hobbyist GL 4.6 runs exist (Minecraft/Voxy, May 2026), using Mesa forks and patched GLFW. Experimental. [R](https://forgejo.ekaii.fr/exo/voxy-zink-mac)

## 10. Vulkan games (winevulkan)

- Wine's `winevulkan` (spec 1.4.335 in Wine 11.0) forwards to the host driver: MoltenVK by default, KosmicKrisp optionally (macOS 26+).
- Expected gaps on MoltenVK: geometry shaders, transform feedback, and linear 3D/array images. RDR2's Vulkan mode needed the #2825 fallback.
- id Tech and Source 2 titles have their own per-game history; consult ProtonDB plus recipes. **[R Highball, I]**

## 11. Backend selection

### 11.1 Detection

Static scan with a PE parser such as `goblin`, in a background job. Read:
1. The import table **and** the delay-load import table.
2. Strings in `.rdata` naming DLLs that get `LoadLibrary`'d.
3. Side files:
   - `D3D12/D3D12Core.dll`, or an exported `D3D12SDKVersion` → Agility SDK, so D3D12.
   - `UnityPlayer.dll` → Unity (supports `-force-d3d11`, `-force-vulkan`, `-force-glcore`).
   - UE `*-Win64-Shipping.exe` → Unreal (supports `-dx11`, `-dx12`, `-vulkan`).
   - `nvngx_dlss.dll` → DLSS capable.
4. The PE `Machine` field: x86 vs x64 vs arm64.

Scan the launched exe **and** the DLLs next to it (many engines import D3D from a renderer DLL, not the exe). **[I]**

### 11.2 Decision table (Apple Silicon; wintomac defaults)

| Detected (import / signal) | Bitness | 1st choice | Fallback chain | Gates / notes |
|---|---|---|---|---|
| `d3d12.dll` (or Agility SDK, or a d3d12 string with dxgi) | x64 | **D3DMetal** (DX12 mode) | VKD3D-Proton (exp., patched MoltenVK) → relaunch with the game's DX11 switch → D3D11 row | D3DMetal needs an imported license, an x86_64 Wine and Rosetta. `D3DM_MTL4` auto. DXR on by default on M3+. |
| `d3d12.dll` | x86 | VKD3D-Proton (exp.) | DX11 switch → D3D11 row | No D3DMetal for 32-bit. |
| `d3d11.dll` (+`dxgi`) | x64 | **DXMT** | D3DMetal → DXVK (1.10.x/MoltenVK; later 3.x/KosmicKrisp) | wined3d is **not** a fallback: it reports FL 9_3 on macOS (§8). If the game has a DX12 mode and DXMT fails, try D3DMetal. |
| `d3d11.dll` | x86 | **DXMT** (WoW64) | DXVK | wined3d only for titles that accept FL 9_x. |
| `d3d10.dll` / `d3d10_1.dll` / `d3d10core.dll` | any | **DXMT** | DXVK | D3DMetal's d3d10 is a stub. wined3d reports FL 9_3, so it cannot run D3D10. |
| `dxgi.dll` only | any | Resolve via strings/side files | Otherwise treat as D3D11 | Covers dynamic loaders. |
| `d3d9.dll` / `d3dx9_*.dll` | any | **DXVK d9vk 1.10.x** | wined3d-GL → (exp.) DXVK 3.1 fork / d9mt | Recipes flag shadow-sampler titles. |
| `d3d8.dll` | x86 | **wined3d** | DXVK d3d8 (fork, exp.) | — |
| `ddraw.dll` / `d3dim*.dll` | x86 | **wined3d** | cnc-ddraw (2D) | — |
| `opengl32.dll` | any | **Apple GL 4.1** via winemac | WineMetalGL → Zink+KosmicKrisp (exp.) | Auto-escalate when a GL context >4.1 is requested, or by recipe. |
| `vulkan-1.dll` | x64 | **winevulkan → MoltenVK** | KosmicKrisp (macOS 26+) | — |
| Several APIs | any | Recipe → else D3D12 if D3DMetal is ready, else D3D11/DXMT | Chain of the chosen API | Choose by engine flags (`-dx11` etc.). |

### 11.3 Per-game override hooks (recipe sketch) [I]

*Cross-check (00-digest):* the canonical recipe schema is doc 05 §3. Its `[graphics]` table should absorb the extra keys below (`vulkan_driver`, `[graphics.d3dmetal]`, `launch_args`) rather than keep a second schema.

```toml
[graphics]
backend   = "dxmt"                  # auto|d3dmetal|dxmt|dxvk|dxvk3|vkd3d|wined3d|wined3d-vk|applegl|winemetalgl
fallbacks = ["d3dmetal", "dxvk"]
launch_args = ["-dx11"]
vulkan_driver = "moltenvk"         # moltenvk|kosmickrisp
min_macos = "15.0"; arch = "x86_64"
[graphics.d3dmetal] mtl4 = "auto"; dxr = "auto"; metalfx = true; max_fps = 0
[graphics.dxmt]     config = "d3d11.preferredMaxFrameRate=60;dxgi.customVendorId=10de"
[graphics.dxvk]     conf = "dxgi.maxFrameRate = 60"   # written to dxvk.conf, DXVK_CONFIG_FILE
[graphics.env]      MVK_CONFIG_LOG_LEVEL = "2"
[graphics.dll_overrides] nvapi64 = "n,b"
```

Behaviour:
- **Precedence:** user per-game override > recipe > learned result > API default.
- **Self-healing:** watch for an early exit, no window within N s, or known log signatures (D3DM, DXMT, DXVK, MVK). On a match, advance the fallback chain, and remember the working backend per *(game, engine build)* so it is re-checked when the engine is upgraded. Silo and Highball both do this ([R Silo](https://github.com/mikaelhug/Silo/blob/main/STATUS.md)).
- **Mechanics:** apply renderer files as **directory overlays** (as Highball does) rather than copying into prefixes. `WINEDLLPATH_PREPEND` is CrossOver-tree Wine; upstream Wine uses `WINEDLLPATH`, which needs verifying on the pinned Wine. Keep shader caches per engine build.

## 12. Performance overlay and upscaling

**Metal Performance HUD [V Apple docs]** ([monitoring](https://developer.apple.com/tutorials/data/documentation/xcode/monitoring-your-metal-apps-graphics-performance.md), [customizing](https://developer.apple.com/tutorials/data/documentation/xcode/customizing-metal-performance-hud.md)):
- Turn it on with `MTL_HUD_ENABLED=1`.
- Logging: `MTL_HUD_LOG_ENABLED=1` (per-frame `metal-HUD:` lines once a second) and `MTL_HUD_LOG_SHADER_ENABLED=1`.
- Layout: `MTL_HUD_ELEMENTS=device,rosetta,layersize,memory,fps,frameinterval,gputime,thermal,frameintervalgraph,presentdelay,metalcpu,gputimeline,shaders,disk,fpsgraph,…`, plus `MTL_HUD_SCALE` (default 0.2), `MTL_HUD_OPACITY`, `MTL_HUD_ALIGNMENT` (`topright` …) and `MTL_HUD_POSITION_X/Y`.
- Other variables: `MTL_HUD_ENCODER_TIMING_ENABLED`, `MTL_HUD_SHOW_METRICS_RANGE`, `MTL_HUD_INSIGHTS_ENABLED`, `MTL_HUD_CONFIG_FILE` (exported plist), `MTL_HUD_REPORT_URL`, `MTL_HUD_DISABLE_MENU_BAR`.
- Coverage: the HUD shows for every backend that presents through `CAMetalLayer`: D3DMetal, DXMT, MoltenVK, KosmicKrisp and WineMetalGL **[I]**.
- For DXVK the native `DXVK_HUD` is still available.
- The HUD's `rosetta` and `presentdelay` metrics are useful in wintomac's diagnostics panel.

**MetalFX options:**

| Route | How | Needs | Status |
|---|---|---|---|
| D3DMetal DLSS→MetalFX (temporal) | `D3DM_ENABLE_METALFX=1`, nvngx rename, `nvngx.dll` + `nvapi64.dll` in system32, `nvapi64,nvngx=n,b` (+`D3DM_NVNGX_PATH`) | macOS 26+, game DLSS toggle on | Apple calls it "experimental" [V Read Me] |
| DXMT DLSS SR→MetalFX temporal | `DXMT_ENABLE_NVEXT=1`, nvapi64/nvngx installed in both dirs | Apple Silicon, Sonoma+ | Not recommended always-on (NVIDIA-only fast paths) [V wiki] |
| DXMT spatial swapchain upscale | `DXMT_METALFX_SPATIAL_SWAPCHAIN=1` + `d3d11.metalSpatialUpscaleFactor` | Any D3D11 title | [V dxmt.conf] |
| Game-native FSR/XeSS | In-game setting (shader based) | Any backend | e.g. Cyberpunk on D3DMetal + FSR 2.1 at 60–82 fps on M5 [R Highball README](https://github.com/gauthierpiarrette/highball) |
| Frame generation | MetalFX has `MTLFXFrameInterpolator` and `MTLFXTemporalDenoisedScaler` [V](https://developer.apple.com/tutorials/data/documentation/metalfx.md), but no translation layer documents a DLSS-FG/FSR-FG mapping. Highball injects a third-party LSFG Metal shim. | macOS 26+ | **[I]** gap / opportunity |
| macOS 27 + M5 Pro/Max | The MetalFX temporal upscaler is redesigned to use the Neural Engine [V WWDC26 guide](https://developer.apple.com/wwdc26/guides/games/) | — | Whether D3DMetal's DLSS path benefits automatically: **[I]** |

---

## Recommendations for wintomac

1. **Renderer matrix v1** (per §11.2): DXMT as the D3D10/11 default; D3DMetal for D3D12 and as the D3D11 fallback; DXVK-macOS 1.10.x for D3D9 and as the D3D11 last resort; wined3d for D3D≤9 and DDraw only (it reports FL 9_3 on macOS, so it is never a D3D10/11 fallback); Apple GL with WineMetalGL as the OpenGL escalation; MoltenVK 1.4.2 for Vulkan. Each renderer is a **pinned, SHA-256-verified directory overlay**, selected per launch.
2. **D3DMetal = guided import only.** Detect the user-downloaded DMG, check its Apple code signature, copy `redist/lib` unmodified with `License.rtf`, and record the acceptance. Never fetch from `download.developer.apple.com`, never handle Apple IDs, never bundle it, and keep it out of exported `.app`s by default. Revisit a non-commercial mirror only after a maintainer and legal decision.
3. **Pick a Wine base that hosts DXMT** (CrossOver-source tree: winemac symbol exports, msync), not vanilla Gcenx devel builds. Flag this to the Wine-builds research.
4. **Ship KosmicKrisp as an opt-in Vulkan driver** (macOS 26+) via `VK_DRIVER_FILES`, and **prototype upstream DXVK 3.1.x on KosmicKrisp from Mesa main**. If it works, it replaces the 2023-era DXVK-macOS fork with zero forks.
5. **Detect APIs with a PE import scan** (imports, delay-loads, strings, Agility SDK, engine markers), and drive recipes with explicit fallback chains plus auto-fallback that is learned per (game, engine build).
6. **Plan for arm64 Wine (FEX/ARM64EC) from day one.** Keep the renderer abstraction arch-neutral, because D3DMetal is x86_64-only and Rosetta narrows in macOS 28. DXMT, DXVK, VKD3D-Proton and WineMetalGL all have arm64 paths in the community.
7. **Expose toggles as first-class per-game settings**: Metal HUD (with an `MTL_HUD_ELEMENTS` preset), DLSS→MetalFX (D3DMetal/DXMT), DXMT spatial upscale, FPS cap (`D3DM_MAX_FPS` / `DXMT_CONFIG` / `DXVK_FRAME_RATE`), DXR, `D3DM_MTL4`, and `ROSETTA_ADVERTISE_AVX`.

## Open questions

1. Is GPTK 4.0 final out, and does it change the license, the macOS floor, or the DLL set? Beta 3 is the newest seen, and the license is still EA18380 from 2023.
2. Does Apple tolerate projects that bundle D3DMetal for free (Sikarugir, Bridgeplay), and could wintomac ask Apple directly for an end-user redistribution blessing?
3. Will macOS 28's "games subset" of Rosetta cover Wine plus D3DMetal? Will Apple ship an arm64 or ARM64EC D3DMetal?
4. Does upstream DXVK 3.1.x / wined3d-Vulkan actually render on KosmicKrisp (GS just landed, no XFB)? What is the performance compared with DXMT?
5. How well does D3DMetal 4's Metal 4 backend work on macOS 26.6 (`D3DM_MTL4=1`)? The default flips only on macOS 27.
6. Which Wine build will wintomac pin, and does it honour `WINEDLLPATH_PREPEND` and export the macdrv symbols that DXMT needs?
7. Are WineMetalGL's conformance claims independently reproducible, and is LGPL-3.0 acceptable for bundling?
8. Should wintomac maintain MoltenVK patches (as Highball and MetalSharp do) or stay upstream-only and move to KosmicKrisp?

## Fact-check log

Independent check, 2026-11-01. Release dates come from `gh api`. Local tests ran on an M4 Max with macOS 26.6.2 (25G83), using the Gcenx `wine-devel-11.21` already in `~/Library/Application Support/wintomac-dev/runtimes/`. The throwaway prefix was deleted afterwards.

| # | Claim | Verdict | Evidence |
|---|---|---|---|
| 1 | Dev Mac runs macOS 26.6.2 with Rosetta (`oahd`) | **Confirmed** (re-ran `sw_vers`, `pgrep oahd`) | local |
| 2 | wined3d-GL on macOS tops out at FL 10_1 | **Wrong → fixed.** It reports SM3 / FL 9_3. GL 4.1 lacks `EXT_shader_integer_mix` and `polygon_offset_clamp`. The Vulkan renderer on MoltenVK 1.4.0 also gives 9_3. | Wine source + local CGL probe + Wine 11.21 `+d3d` trace |
| 3 | GPTK 4.0 license copy is "word-for-word identical" to 4.0b2 | **Misattributed → fixed.** The "4.0" PDFs are the 4.0 beta 2 documents. No final GPTK 4.0 exists; beta 3 was in use by 2026-10-15. | [Sikarugir D3DMetal/4.0](https://github.com/Sikarugir-App/Sikarugir/tree/main/D3DMetal/4.0), [Highball shim](https://github.com/gauthierpiarrette/highball-engine/releases/tag/d3dmetal-tsshim-20261015) |
| 4 | License EA18380, 8/17/2023; §2A(iii) allows non-commercial distribution; §2C allows the Framework or Redistributables to be distributed separately | **Confirmed** (read the PDF text) | same |
| 5 | Read Me 4.0b2 env vars (`D3DM_SUPPORT_DXR` on for M3+, `D3DM_MTL4` default on macOS 27, `D3DM_ENABLE_METALFX` on macOS 26, `D3DM_MAX_FPS`); macOS 15+ and 16 GB | **Confirmed** | same |
| 6 | Apple Developer Agreement 2025-03-18 is current | **Confirmed** | [Apple terms](https://developer.apple.com/support/terms/) |
| 7 | Rosetta: general support through macOS 27, games-only subset from macOS 28 | **Confirmed by a primary source** (it was press-only before) | [Apple 102527](https://support.apple.com/en-us/102527) |
| 8 | "CrossOver 27 arm64 preview, no D3DMetal" | **Partly fixed.** It is an arm64 *CrossOver Preview* placed ahead of CrossOver 27; one outlet says the target is CrossOver 28 (unverified). "No D3DMetal" is confirmed via a mirror of the CodeWeavers post. | §2 sources |
| 9 | CrossOver 26.0 (2026-02-10) ships D3DMetal 3.0, DXMT v0.72, vkd3d 1.18, Wine 11.0 | **Confirmed** | [changelog](https://www.codeweavers.com/crossover/changelog) |
| 10 | DXMT v0.80 (2026-04-23) is the last MIT release, then LGPL; v1.0 plan #151 | **Confirmed.** The D3D12 target was authored 2025-07-08 and merged 2026-07-06 (wording fixed). | [v0.80](https://github.com/3Shain/dxmt/releases/tag/v0.80) |
| 11 | DXMT needs exported winemac symbols; Gcenx vanilla lacks them | **Confirmed locally** for 11.21: `winemac.so` exports only the unix-call tables | `nm -gU`, [winemetal_unix.c](https://github.com/3Shain/dxmt/blob/main/src/winemetal/unix/winemetal_unix.c) |
| 12 | MoltenVK v1.4.2 (2026-07-24) lacks GS, cull distance, robustness2 nulls and depth clip; GS/XFB PR #2786 is a draft | **Confirmed** (source of the v1.4.2 tag). Upgraded from [R] to [V]. Gcenx 11.21 bundles MoltenVK 1.4.0. | §6 |
| 13 | KosmicKrisp advertises `geometryShader` since 2026-10-29; XFB extension not exposed; cull distance, robustness2 and depth clip present | **Confirmed** (Mesa API: committed 2026-10-29, authored 2026-09-24; the file has no `.EXT_transform_feedback = true`). The Mesa 26.0/26.2 version claims remain unverified. | [Mesa](https://gitlab.freedesktop.org/mesa/mesa/-/blob/main/src/kosmickrisp/vulkan/kk_physical_device.c) |
| 14 | Upstream DXVK 3.0/3.1/3.1.1 dates; hard-requires GS, cull distance, depth clip, robustness2; XFB optional | **Confirmed** | [releases](https://github.com/doitsujin/dxvk/releases), [dxvk_device_info.cpp](https://raw.githubusercontent.com/doitsujin/dxvk/master/src/dxvk/dxvk_device_info.cpp) |
| 15 | Gcenx DXVK-macOS newest is v1.10.3-20230507 (repack 2024-07-23) | **Confirmed** (stale) | [releases](https://github.com/Gcenx/DXVK-macOS/releases) |
| 16 | VKD3D-Proton-MacOS v4.8: SM 6.8 / FL 12_1, "early access" | **Numbers confirmed as self-reported. "Early access" not found → fixed.** Added AGPL-3.0 and the bundled Apple shader converter 4.0b3. | [README](https://github.com/metalsharp/VKD3D-Proton-MacOS) |
| 17 | Whisky archived 2025-05-11 | **Mostly confirmed.** Archived, last push 2025-05-11; the API does not expose the exact archive date (wording fixed). | [repo](https://github.com/Whisky-App/Whisky) |
| 18 | WineMetalGL 3.7.0 (2026-10-23); 99.98% / 22% unsupported | **Confirmed** (22.33%). Khronos certification is unverified. | [README](https://github.com/metalsharp/WineMetalGL) |
| 19 | Macworld: GTA V 106→176 fps, GPTK 3 vs 4 beta on an M4 Pro | **Confirmed as reported** (also RDR2 60→75) | [Macworld](https://www.macworld.com/article/3189951/apples-latest-game-porting-toolkit-beta-changed-how-i-think-about-mac-gaming.html) |

Not re-checked: claims sourced from Highball or Silo internals (timestamp queries resolve to 0, SM 6.6 cap, `DXVK_RELAX_FEATURES`, the 8x MSAA failure), the CodeWeavers `CX_*` env names, and `WINEDLLPATH_PREPEND` behaviour.
