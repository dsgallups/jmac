# Spike 02: Graphics backend matrix (verified on this Mac)

- **Date:** 2026-11-01. **Host:** M4 Max (40-core GPU, Metal 4), 48 GB, macOS 26.6.2 (25G83), Rosetta 2.
- **Displays during the runs:** built-in Liquid Retina XDR 3456x2234 (ProMotion, 120 Hz, main), LG ULTRAWIDE 3440x1440 @ 60 Hz, G32QC 2560x1440 @ 165 Hz.
  - In this pass every case reported `desktop=1728x1117` (the built-in panel in points; RetinaMode off). Vsync-on frame times are therefore ~8.33 ms (120 Hz).
  - The crashed attempt's runs partly saw `desktop=2560x1440` and 6.07 ms (165 Hz) intervals, so do not compare vsync-on numbers across the two attempts.
  - Compare vsync-off numbers for throughput.
- **Spike code:** `spikes/graphics/` (`lib.sh`, `run.sh`, `mkprefix.sh`, `overlay.sh`, `matrix2.sh`, `fullscreen.sh`, `hudstats.sh`; `matrix.sh` is the crashed attempt's runner, kept for reference). Raw output per case: `spikes/graphics/results/v2/raw/<case>.{out,err,hud,env}`; one row per case in `results/v2/summary.tsv`.
- **Inputs:** the test apps in `spikes/testapps/bin/` (see `spikes/testapps/README.md`), runtimes and renderers from `spikes/INVENTORY.md` (paths below use `$DEV` = `~/Library/Application Support/wintomac-dev`, `$R` = `$DEV/renderers`).
- This report is written incrementally; sections are appended as results come in.

## 0. Context: the crash before this run

Forensics, from the unified log of the previous boot and `/Library/Logs/DiagnosticReports` (read-only):

- **No kernel panic and no GPU-restart message.** `ResetCounter-2026-11-01-191152.diag` says `Boot faults: rst btn_rst,btn_seq_reset`, so the user held the power button. The kernel log between 19:08 and 19:11 has no `AGX`, `IOGPU` or GPU-restart lines.
- **What hung was WindowServer.** Its main thread stopped responding at about 19:09:05. Its last main-thread log line was at 19:09:04.408, when it registered an `AutoFill` process. A client connection (cid `0x115623`) had a ~17,000-event backlog just before that.
  - 19:09:45: `launchd` logged `com.apple.WindowServer exited ... OS_REASON_WATCHDOG | unresponsive work processor(s): WindowServer main thread, 40 seconds since last successful checkin`.
  - The respawned WindowServer never finished starting (`WindowServer initialization not complete (post IOKitWaitQuiet)`). The watchdog killed it again at 19:10:25. The screen stayed frozen until the forced reset at ~19:11.
  - `post IOKitWaitQuiet` means an IOKit service (display/GPU-side) never went quiet. That points at the display/GPU driver stack, not at memory: `memory_pressure` was not involved and no jetsam lines were logged.
- **What was running when it hung:**
  - **This spike was idle.** Its last run (`up-d3d11-dxvk311-msmvk`: upstream DXVK 3.1.1 on the VKD3D-Proton MoltenVK fork, windowed, 600 frames) ended cleanly with `PASS` at 19:08:06. The next case never started (no `.env` file was written).
  - **The runtime spike** started a Sikarugir `wineboot` with dyld logging at 19:08:01. Normally that takes ~6 s; this one took 118 s (until ~19:10). Then it ran `hello64`, `vktri` and `d3d9tri32` (`spikes/runtime/results/q1-sik.log`).
  - **The native-feel spike** had just finished a Game Mode / `open`-launched fullscreen run (`gm-open-EmbedWait-k`, 19:08:01–19:08:47).
  - WindowServer's HIToolbox "port death" notices name at least five live `wine` processes (pids 10616, 10633, 27616, 27777, 28009). Two of them (10616/10633) dated from much earlier, so some spike had leaked Wine GUI processes.
  - 10 `wineserver` crash reports (Sikarugir `wswine.bundle`, 19:08:00–01) come from the runtime spike's `sik-bare` / `sik-cxg` self-containment probes, where dyld could not find `libinotify.0.dylib`. They are harmless.
- **Verdict:** the cause is unproven. The best-supported reading is that WindowServer deadlocked while several Wine/Metal clients from different spikes were alive at once, one of them not draining its event queue, right after a fullscreen/Game Mode test. The evidence does not point to a GPU hang from a translation layer: there is no AGX fault, and this spike's experimental runs had ended a minute earlier.
- **Mitigations used in this run:** every Wine process gets a hard `perl alarm` timeout and `wineserver -k` afterwards; frames are capped at ≤300 (≤120 for experimental drivers); runs are windowed by default; only one prefix at a time; memory is checked before every case; fullscreen runs happen only under the GUI lock. Also, `ps` is checked for leaked `wine` processes between groups.

## 1. Method

- **Runner:** `spikes/graphics/run.sh <case> <lane> <exe> [args]`. Every case:
  - waits for ≥20% free memory (`memory_pressure -Q`);
  - runs `/usr/bin/perl -e 'alarm shift; exec @ARGV' ${HARD_TIMEOUT:-90} "$WINE" spikes/testapps/bin/<exe> <args>`, with `MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1`;
  - afterwards runs `wineserver -k` then `wineserver -w` for that prefix (each under a 20 s alarm);
  - greps stderr/stdout for GPU-error signatures (`CommandBufferCallbackError`, `GPU Hang`, `kIOGPU`, `VK_ERROR_DEVICE_LOST`, `DXGI_ERROR_DEVICE_HUNG`, ...).
  - Experimental groups use `xrun`, which stops a driver at its first GPU-error signature or hard-timeout kill.
- **Groups:** `spikes/graphics/matrix2.sh <group>`. Each group lists the exact overlay, env and overrides for its cases.
- **Base environment for every case:**
  - `WINEDEBUG=-all`, `WINEDLLOVERRIDES=mscoree,mshtml=d;winemenubuilder.exe=d` plus the case's overrides, and `WINEPREFIX=$DEV/prefixes/gfx-<lane>`.
  - CX lanes add `WINEMSYNC=1`.
  - The Sikarugir lane also adds `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21>/lib:/usr/lib` and `SikarugirAppWine11=1`.
- **Renderer install for the spike:** `spikes/graphics/overlay.sh <lane> apply <x64dir> <x86dir> <dll...>` symlinks the DLLs into the prefix's `system32` / `syswow64`; `clear` restores the originals.
  - Plus the DLL override, a Vulkan ICD selection (`VK_DRIVER_FILES`), and where needed `WINEDLLPATH` / `WINEDLLPATH_<RENDERER>` (see §7 for why the overlay model differs per renderer).
- **Frames:** windowed 1280x720.
  - `--frames 300` with vsync on (`W`) and `--frames 300 --vsync 0` (`NV`, throughput).
  - Experimental drivers: `--frames 120` (`E`) / `--frames 120 --vsync 0` (`ENV`).
  - avg/p99 come from the test app (QPC between Present returns, first frame excluded). `hud_*` come from the Metal HUD per-frame log (`hudstats.sh`; 4 values per frame, value 1 = frame interval, value 2 = GPU ms; the first 10 frames are skipped).
- **Metal HUD log routing (digest gap closed):** with `MTL_HUD_LOG_ENABLED=1`, the per-frame lines arrive **on the process's stderr**, NSLog-style: `wine[pid:tid] metal-HUD: <frame#>,<a>,<b>,<interval,gpu,..,..> x ~49 frames`. They do not need the unified log.
  - Pure OpenGL apps (Apple's GL-on-Metal) emit **no** HUD lines, so GL rows use the app's own timings only.
- **Earlier data:** the crashed attempt's 600/1200-frame results are kept in `spikes/graphics/results/{summary.tsv,raw/}` as corroboration. Every number below is from this run (`results/v2/`) unless it is marked "attempt 1".

## 2. Upstream lane: Gcenx wine-devel 11.21, Wine's own backends (`matrix2.sh up-base`, `up-vk`)

Prefix `gfx-up` (healthy, re-used: wineboot done in attempt 1, 791 files in system32; the stale DXVK 3.1.1 overlay left by the crash was removed with `overlay.sh up clear` first).

| Case | API / backend | Result | Adapter string | avg / p99 ms (fps) | HUD avg / p99 | Notes |
|---|---|---|---|---|---|---|
| up-d3d11-wined3d | D3D11 x64, wined3d (GL) | **FAIL** | — | — | — | `CreateVertexShader(vs_4_0_level_9_3)` E_INVALIDARG at FL 9_3 (wined3d on GL 4.1 = FL 9_3; vkd3d-shader emits no Aon9 chunk) |
| up-d3d11-wined3d-32 | D3D11 x86, wined3d | **FAIL** | — | — | — | same |
| up-d3d9-wined3d | D3D9 x64, wined3d-GL | PASS | NVIDIA GeForce 6800 | 9.77 / 17.19 (102) | none (GL) | vsync is only roughly honoured on GL (p99 2 refreshes) |
| up-d3d9-wined3d-nv | same, vsync off | PASS | NVIDIA GeForce 6800 | 0.435 / 1.339 (2299) | none | |
| up-d3d9-wined3d-32 | D3D9 x86, wined3d-GL | PASS | NVIDIA GeForce 6800 | 11.88 / 19.55 (84) | none | |
| up-d3d9-wined3d-32ff | D3D9 x86 fixed-function | PASS | NVIDIA GeForce 6800 | 12.86 / 16.83 (78) | none | attempt 1 had one hang (watchdog) and one rc=41 on this case; clean now |
| up-d3d9-wined3dvk | D3D9 x64, wined3d **Vulkan** renderer (`WINE_D3D_CONFIG=renderer=vulkan`) → MoltenVK 1.4.0 | PASS | Apple M4 Max | 8.55 / 9.53 (117) | 8.33 / 8.34 | Proper vsync; correct adapter name |
| up-d3d12-vkd3d | D3D12 x64, vkd3d (Wine builtin) → MoltenVK 1.4.0 | PASS | NVIDIA GeForce 6800 | 8.18 / 8.63 (122) | 8.33 / 8.34 | adapter string comes from wined3d's GL table |
| up-d3d12-vkd3d-nv | same, vsync off | PASS | NVIDIA GeForce 6800 | 3.66 / 10.33 (273) | 3.47 / 9.88 | |
| up-d3d12-vkd3d-32 | D3D12 x86, vkd3d → MoltenVK **1.4.0** (Gcenx bundled) | **FAIL** | — | — | — | `D3D12CreateDevice` E_FAIL |
| up-d3d12-vkd3d-32-mvk142 | D3D12 x86, vkd3d → MoltenVK **1.4.2** (`VK_DRIVER_FILES=$R/moltenvk-1.4.2/.../MoltenVK_icd.json`) | PASS | NVIDIA GeForce 6800 | 8.43 / 53.08 (119) | 8.33 / 8.33 | the 32-bit failure is a MoltenVK 1.4.0 bug, fixed in 1.4.2 |
| up-gl | OpenGL 3.3 core x64, winemac → Apple GL "4.1 Metal - 90.5" | PASS | Apple M4 Max | 11.33 / 23.67 (88) | none | GL vsync is irregular |
| up-gl-nv | same, swap interval 0 | PASS | Apple M4 Max | 0.349 / 2.834 (2866) | none | |
| up-gl-32 | GL 3.3 core x86 | PASS | Apple M4 Max | 8.69 / 16.63 (115) | none | |
| up-gl-32compat | GL legacy (2.1) x86 | PASS | Apple M4 Max | 11.09 / 18.78 (90) | none | |
| up-gl-46 | GL 4.6 core request | **FAIL** (expected) | — | — | — | `ERROR_INVALID_VERSION_ARB` 0x2095: Apple GL tops out at 4.1 |

### Vulkan (`up-vk`, `up-vk-kk`)

| Case | Driver | Result | Adapter | avg / p99 ms (fps) | HUD avg / p99 | Notes |
|---|---|---|---|---|---|---|
| up-vk-mvk140 | winevulkan → MoltenVK 1.4.0 (bundled in Gcenx `lib/`) | PASS | Apple M4 Max | 8.38 / 16.48 (119) | 8.51 / 16.67 | FIFO |
| up-vk-mvk140-nv | same, IMMEDIATE/MAILBOX | PASS | Apple M4 Max | 2.77 / 16.16 (360) | 5.11 / 14.50 | |
| up-vk-mvk140-32 | 32-bit, MoltenVK 1.4.0 | **FAIL** | — | — | — | `vkCreateBuffer` VK_ERROR_FEATURE_NOT_PRESENT (external-memory handle type; MoltenVK 1.4.0 bug with new-WoW64's 32-bit path) |
| up-vk-mvk142 | MoltenVK 1.4.2 (`VK_DRIVER_FILES=$R/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json`) | PASS | Apple M4 Max | 8.25 / 11.80 (121) | 8.33 / 8.34 | |
| up-vk-mvk142-nv | same, vsync off | PASS | Apple M4 Max | 3.15 / 14.56 (318) | 5.88 / 10.50 | |
| up-vk-mvk142-32 | 32-bit, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.33 / 13.22 (120) | 8.33 / 8.33 | **1.4.2 fixes every 32-bit Vulkan/vkd3d failure seen on 1.4.0** |
| up-vk-kk | KosmicKrisp SDK 1.4.363.0 (`VK_DRIVER_FILES=$R/kosmickrisp-sdk-1.4.363.0/macOS/share/vulkan/icd.d/libkosmickrisp_icd.json`) | **FAIL** (cannot load) | — | — | — | loader: `dlopen(.../libvulkan_kosmickrisp.dylib): incompatible architecture (have 'arm64', need 'x86_64')`, so the instance has no `VK_KHR_surface` |

**KosmicKrisp natively (arm64), no Wine:**
- Command: `perl -e 'alarm shift; exec @ARGV' 30 /usr/bin/env VK_DRIVER_FILES=<kk icd.json> DYLD_FALLBACK_LIBRARY_PATH=$R/kosmickrisp-sdk-1.4.363.0/macOS/lib $R/kosmickrisp-sdk-1.4.363.0/macOS/bin/vulkaninfo`
- It works: `deviceName = Apple M4 Max`, `driverName = KosmicKrisp`, `driverInfo = vulkan-sdk-1.4.363 (git-269a955c89)`, apiVersion 1.4.363, conformanceVersion 1.4.3.2.
- Features: **`geometryShader = false`**, `tessellationShader = true`, `shaderFloat64 = false`, `fillModeNonSolid = false`, no `VK_EXT_transform_feedback`; `robustBufferAccess2`/`nullDescriptor`/`depthClipEnable`/`shaderCullDistance`/`textureCompressionBC` all true.
- So upstream DXVK 3.x, which hard-requires `geometryShader`, would refuse this KK build even in an arm64 process.
- **Verdict:** KosmicKrisp cannot be tested inside any of our x86_64 Wine runtimes. It is a future arm64-Wine-only option, and only once a build has geometry shaders (Mesa main ≥ 2026-10-29).
- **Gotcha found on the way:** launching through a SIP-protected binary (`/usr/bin/perl`, `/bin/bash`, `/usr/bin/env`) strips `DYLD_*` from the environment. The timeout wrapper must re-inject `DYLD_FALLBACK_LIBRARY_PATH` through `/usr/bin/env VAR=...` *after* perl. `run.sh` does this. The real launcher must spawn Wine directly, or set the variables in the exec'd process's environment, never inherit them through a platform binary.

## 3. DXVK-macOS 1.10.3 (Gcenx fork) on stock MoltenVK (`matrix2.sh up-dxvkm`)

- **Install (spike):** `overlay.sh up apply $R/dxvk-macos-1.10.3/20230507/dxvk-macOS-async-v1.10.3-20230507/{x64,x32} d3d11.dll dxgi.dll d3d10core.dll d3d9.dll`. The overrides are `d3d11,dxgi,d3d10core=n,b` (D3D11) or `d3d9=n,b` (D3D9). These DLLs are plain native PEs (no "Wine builtin DLL" stamp), so a copy or symlink in `system32`/`syswow64` plus `=n,b` is enough.

| Case | Config | Result | Adapter | avg / p99 ms (fps) | HUD avg / p99 | Notes |
|---|---|---|---|---|---|---|
| up-d3d11-dxvkm | D3D11 x64, MoltenVK 1.4.0 | PASS | Apple M4 Max | 8.18 / 8.90 (122) | 8.33 / 8.34 | FL 11_0, flip-discard |
| up-d3d11-dxvkm-nv | vsync off | PASS | Apple M4 Max | 2.98 / 14.58 (335) | 5.30 / 12.52 | |
| up-d3d11-dxvkm-32 | D3D11 x86, MoltenVK 1.4.0 | **FAIL** | — | — | — | `D3D11CreateDevice` E_FAIL (the MoltenVK 1.4.0 32-bit bug again) |
| up-d3d11-dxvkm-mvk142 | D3D11 x64, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.18 / 10.77 (122) | 8.33 / 8.34 | |
| up-d3d11-dxvkm-mvk142-nv | vsync off | PASS | Apple M4 Max | 2.97 / 14.17 (337) | 5.39 / 10.72 | |
| up-d3d11-dxvkm-mvk142-32 | D3D11 x86, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.17 / 10.98 (123) | 8.33 / 8.33 | |
| up-d3d9-dxvkm | D3D9 x64 ("d9vk"), MoltenVK 1.4.0 | **FAIL** | — | — | — | `CreateDevice` D3DERR_NOTAVAILABLE; MoltenVK: `vkCreateDevice(): Requested physical device feature specified by the 5th flag ... not available` (5th = `geometryShader`) |
| up-d3d9-dxvkm-mvk142 | D3D9 x64, MoltenVK 1.4.2 | **FAIL** | — | — | — | same, plus the "39th flag" (`shaderCullDistance`) |
| up-d3d9-dxvkm-mvk142-32 | D3D9 x86, MoltenVK 1.4.2 | **FAIL** | — | — | — | same |

- **Verdict:**
  - DXVK-macOS 1.10.3 D3D10/11 works on stock MoltenVK 1.4.2, for both x64 and x86.
  - Its D3D9 ("d9vk") **does not run on any stock MoltenVK**: it requests `geometryShader` and `shaderCullDistance` at device creation. The digest's D3D9 first choice ("DXVK d9vk 1.10.x") is therefore wrong for stock MoltenVK; see §4 for the MoltenVK fork that fixes it.

## 4. The MoltenVK fork from VKD3D-Proton-MacOS 4.8, under DXVK-macOS and upstream DXVK 3.1.1 (experimental; `up-msmvk`, `up-dxvk31`)

- **Driver:** `VK_DRIVER_FILES=$R/vkd3d-proton-macos-4.8/moltenvk-universal/moltenvk-v4.8-universal/MoltenVK_icd.json`. This is metalsharp's patched MoltenVK; it reports "MoltenVK version 1.4.3, supporting Vulkan 1.4.357". `libmetalirconverter.dylib` (Apple Metal Shader Converter) sits beside it.
- **Runs:** windowed, `--frames 120`, one at a time, stop-on-first-GPU-error. **No GPU error and no hang in any run.**

| Case | Config | Result | Adapter | avg / p99 ms (fps) | HUD avg / p99 | Notes |
|---|---|---|---|---|---|---|
| up-vk-msmvk | vktri x64 | PASS | Apple M4 Max | 8.02 / 12.12 (125) | 8.42 / 8.34 | |
| up-vk-msmvk-32 | vktri x86 | PASS | Apple M4 Max | 7.96 / 11.97 (126) | 8.33 / 8.33 | |
| up-d3d9-dxvkm-msmvk | DXVK-macOS d3d9 x64 | PASS | Apple M4 Max | 3.92 / 10.27 (255) | 8.33 / 8.33 | the fork exposes `geometryShader`/`shaderCullDistance`, so d9vk now creates its device. App-side Present returns faster than vsync, while the HUD shows the display at 8.33 ms |
| up-d3d9-dxvkm-msmvk-nv | same, vsync off | PASS | Apple M4 Max | 4.98 / 15.00 (201) | 5.05 / 10.59 | |
| up-d3d9-dxvkm-msmvk-32 | d3d9 x86 | PASS | Apple M4 Max | 4.00 / 9.10 (250) | 8.33 / 8.33 | |
| up-d3d9-dxvkm-msmvk-32ff | d3d9 x86 fixed-function | PASS | Apple M4 Max | 4.87 / 11.63 (205) | 8.33 / 8.33 | |
| up-d3d9-dxvkm-msmvk-ex | D3D9Ex x64 | PASS | Apple M4 Max | 3.99 / 9.55 (250) | 8.33 / 8.33 | |
| up-d3d11-dxvkm-msmvk | DXVK-macOS d3d11 x64 | PASS | Apple M4 Max | 7.48 / 10.80 (134) | 8.33 / 8.33 | |
| up-d3d11-dxvk311-mvk142 | **upstream DXVK 3.1.1** d3d11 on stock MoltenVK 1.4.2 | **FAIL** (expected) | — | — | — | `Skipping: Device does not support required feature 'geometryShader'` → `Failed to initialize DXVK` |
| up-d3d9-dxvk311-mvk142 | DXVK 3.1.1 d3d9 on stock 1.4.2 | **FAIL** | — | — | — | process aborts (rc=3, `dxvk::DxvkError`), same cause |
| up-d3d11-dxvk311-msmvk | DXVK 3.1.1 d3d11 x64 on the fork | PASS | Apple M4 Max | 8.17 / 11.96 (122) | 8.33 / 8.34 | |
| up-d3d11-dxvk311-msmvk-nv | vsync off | PASS | Apple M4 Max | 4.56 / 22.89 (220) | 8.87 / 16.65 | |
| up-d3d11-dxvk311-msmvk-32 | DXVK 3.1.1 d3d11 x86 | PASS | Apple M4 Max | 8.19 / 12.99 (122) | 8.33 / 8.33 | |
| up-d3d9-dxvk311-msmvk | DXVK 3.1.1 d3d9 x64 | PASS | **AMD Radeon RX 6700 XT** | 8.70 / 11.53 (115) | 8.33 / 8.33 | DXVK 3.x d3d9 spoofs an AMD adapter for the unknown Apple vendor |
| up-d3d9-dxvk311-msmvk-32 | DXVK 3.1.1 d3d9 x86 | PASS | AMD Radeon RX 6700 XT | 8.42 / 18.18 (119) | 8.33 / 8.34 | |

- **Verdict:**
  - The digest's "next prototype", **upstream DXVK 3.1.x on a geometry-shader-capable Vulkan driver, works today on macOS**: D3D9, D3D10/11, x64 and x86. It needs the metalsharp MoltenVK fork, not KosmicKrisp: the SDK KK build lacks `geometryShader` and is arm64-only (§2).
  - The same fork also makes DXVK-macOS d9vk usable.
  - Caveats:
    - The fork is AGPL-adjacent packaging (it ships inside the AGPL-3.0 VKD3D-Proton-MacOS release) and bundles Apple's Metal Shader Converter, so it is local-spike only until licensing is reviewed (doc 00).
    - Only a triangle was tested. Geometry-shader emulation correctness and cost on real games is unverified.

## 5. D3D12: VKD3D-Proton-MacOS 4.8 (experimental; `up-vkd3dp`)

- **Run in this pass**, install B: only `d3d12.dll` + `d3d12core.dll` from `$R/vkd3d-proton-macos-4.8/x86_64/vkd3d-proton-v4.8-x86_64/x86_64-windows/`, with Wine's builtin `dxgi`. Overrides `d3d12,d3d12core=n,b`, ICD = the fork.
  - Device creation succeeded: the app printed `feature_level_max=12_1`, `shader_model_max=6.7`, and `dxgi_adapter=0 NVIDIA GeForce 6800`, which comes from Wine's dxgi/wined3d table.
  - Then `wine: Unhandled page fault on read access to 0000000000000000 ... starting debugger`. winedbg attached and the process sat there until the 90 s hard timeout killed it (rc=142).
  - This was a **CPU-side null dereference, not a GPU hang**: the GPU-error grep was clean and there was no IOGPU log. Wine's builtin dxgi cannot drive VKD3D-Proton's swapchain.
  - Per the safety rule, **testing of this driver stopped here** (the x86 case was not run; there is no i386 build anyway).
  - Fix applied for later runs: `winedbg.exe=d` is now in the base overrides, so a crash exits at once instead of waiting for the timeout.
- **Attempt 1 (crashed session, 18:5x, 600/1200 frames, raw in `results/raw/up-d3d12-vkd3dp*`)**, install A = the full package: `d3d12, d3d12core, dxgi, d3d11, d3d10core` from the same `x86_64-windows/` directory, overrides `d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b`, ICD = the fork.
  - **PASS**, adapter "Apple M4 Max", 1280x720: vsync on avg 7.14 / p99 11.17 ms (140 fps), HUD 6.98 / 17.32; vsync off avg 3.03 / p99 7.64 ms (330 fps).
  - Its DXVK-derived d3d11 also passed `d3d11tri` (avg 6.31 / p99 6.33).
- **Verdict:**
  - VKD3D-Proton-MacOS works on this Mac **only when installed as the whole package** (its own `dxgi.dll`, plus `d3d11`/`d3d10core`, which are DXVK-derived), on its own MoltenVK fork. It is x86_64-only.
  - Mixing it with Wine's dxgi crashes.
  - Keep it as the experimental D3D12 fallback behind D3DMetal. It is not re-verified in this pass because of the stop rule.

## 6. DXMT on the upstream lane (negative control, `up-dxmt`)

- Stock DXMT v0.80 PE DLLs were symlinked into `system32`, with `WINEDLLPATH=$R/dxmt-0.80/v0.80`, `d3d11,dxgi,d3d10core=n,b` and `WINEDEBUG=+loaddll`.
- `+loaddll` shows `C:\windows\system32\d3d11.dll ... builtin`, `dxgi.dll ... builtin`, `wined3d.dll ... builtin`. That is **Wine's own** d3d11, so the app fails exactly like the wined3d case (FL 9_3).
- Two reasons, both verified:
  1. Stock DXMT's builtin tarball DLLs carry the `Wine builtin DLL` stamp at offset 0x40. Wine treats a builtin-stamped file in `system32` as a placeholder and loads the builtin from its DLL path instead.
  2. Wine's `ntdll.so` searches `lib/wine` **before** `WINEDLLPATH` (`set_dll_path`). So a `WINEDLLPATH` overlay can only *add* DLLs Wine lacks; it cannot replace `d3d11`/`dxgi`.
  - Also, this Wine has no `macdrv_functions`, so DXMT's `winemetal.so` could not work here anyway (doc 01 §4).

## 7. CX lane B: dappermint winecx-gptk 4.8.1 (CrossOver 26.3 on Wine 11.19) (`gptk-base`, `gptk-dxmt`, `gptk-dxvk`)

- **Prefix:** `gfx-gptk`, healthy and re-used (wineboot 18:49, 793 files in system32), with `WINEMSYNC=1` and nothing else. This runtime is self-contained: its bundled MoltenVK reports `vk_driver_info=1.4.2`, and it ships no Vulkan loader.

| Case | Config | Result | Adapter | avg / p99 ms (fps) | HUD avg / p99 | Notes |
|---|---|---|---|---|---|---|
| gptk-d3d11-wined3d | D3D11, wined3d | **FAIL** | — | — | — | FL 9_3, same as upstream |
| gptk-d3d9-wined3d | D3D9 x64, wined3d-GL | PASS | NVIDIA GeForce 8800 GTX | 11.54 / 16.90 (87) | none | CX's wined3d picks a different fake GPU than upstream (6800) |
| gptk-d3d9-wined3d-32 | D3D9 x86 | PASS | NVIDIA GeForce 8800 GTX | 9.69 / 19.98 (103) | none | |
| gptk-d3d12-vkd3d | D3D12 x64, vkd3d → bundled MoltenVK 1.4.2 | PASS | **Apple M4 Max** | 8.41 / 16.70 (119) | 8.37 / 8.34 | CX's dxgi reports the real adapter name |
| gptk-d3d12-vkd3d-32 | D3D12 x86 | PASS | Apple M4 Max | 8.20 / 43.73 (122) | 8.33 / 8.33 | |
| gptk-gl | GL 3.3 core x64 ("4.1 Metal - 90.5") | PASS | Apple M4 Max | 13.44 / 21.43 (74) | none | |
| gptk-gl-32 | GL 3.3 core x86 | PASS | Apple M4 Max | 12.53 / 17.85 (80) | none | |
| gptk-vk | Vulkan x64, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.28 / 11.92 (121) | 8.33 / 8.33 | |
| gptk-vk-nv | vsync off | PASS | Apple M4 Max | 3.58 / 16.88 (279) | 8.12 / 16.67 | |
| gptk-vk-32 | Vulkan x86 | PASS | Apple M4 Max | 8.27 / 14.90 (121) | 8.33 / 8.33 | |
| **gptk-d3d11-dxmt** | **DXMT (bundled build)** x64 | **PASS** | Apple M4 Max | 8.15 / 12.71 (123) | 8.33 / 8.33 | **FL 11_1**, flip-discard, vendor 0x106b, GPU 0.074 ms/frame |
| gptk-d3d11-dxmt-nv | vsync off | PASS | Apple M4 Max | 3.00 / 16.57 (333) | 5.66 / 16.67 | |
| gptk-d3d11-dxmt-32 | DXMT x86 | PASS | Apple M4 Max | 8.23 / 13.73 (122) | 8.33 / 8.34 | 32-bit DXMT works |
| gptk-d3d11-dxmt-32nv | x86 vsync off | PASS | Apple M4 Max | 3.02 / 13.85 (331) | 6.75 / 13.41 | |
| gptk-d3d11-dxmt-blt | DXMT, `--swap blt` | PASS | Apple M4 Max | 8.16 / 9.68 (123) | 8.33 / 8.34 | |
| gptk-d3d11-dxmt-fl10 | DXMT, max FL 10_0, SM 4.0 | PASS | Apple M4 Max | 8.28 / 10.91 (121) | 8.33 / 8.33 | |
| gptk-d3d11-dxvk | DXVK 1.10.3 (runtime's `Libraries/DXVK/x64`) | PASS | Apple M4 Max | 8.21 / 12.18 (122) | 8.33 / 8.33 | |
| gptk-d3d11-dxvk-nv | vsync off | PASS | Apple M4 Max | 3.18 / 18.10 (315) | 5.38 / 16.67 | |
| gptk-d3d11-dxvk-32 | DXVK x86 (runtime's `x32`, whose `dxgi.dll` differs from Gcenx's) | **FAIL** | — | — | — | process exits rc=3 right after DXVK enumerates queue families; Gcenx's x32 set passes on the upstream lane with MoltenVK 1.4.2 |
| gptk-d3d9-dxvkm | Gcenx d9vk x64 on the bundled MoltenVK 1.4.2 | **FAIL** | — | — | — | `CreateDevice` D3DERR_NOTAVAILABLE (geometryShader), as in §3 |
| gptk-d3d9-dxvkm-32 | d9vk x86 | **FAIL** | — | — | — | same |

- **DXMT install mechanics on this lane (verified):**
  - The runtime ships `lib/wine/x86_64-unix/winemetal.so` and a builtin `winemetal.dll`. `Libraries/DXMT/{x64,x32}/{d3d11,dxgi,d3d10core}.dll` are **native** PEs (no builtin stamp).
  - So the install is: copy/symlink those three DLLs into `system32` (x64) and `syswow64` (x32), and set `WINEDLLOVERRIDES=d3d11,dxgi,d3d10core=n,b`.
  - `+loaddll` (attempt 1, `results/raw/gptk-d3d11-dxmtB-probe.err`) shows `winemetal.dll: builtin`, `d3d11.dll: native`.
- **Bundled DXVK on this lane:** `Libraries/DXVK/{x64,x32}/{d3d11,dxgi,d3d10core}.dll` are native PEs, installed with the same symlink + `=n,b` method. Its x32 set is broken (above), so use Gcenx's x32 DLLs.

## 8. CX lane A: Sikarugir WS12WineSikarugir11.0_1 (`sik-base`, `sik-dxmt-probe`, `sik-dxmt`, `sik-dxvk`)

- **Prefix:** the crashed attempt left `gfx-sik` half-initialized (`system.reg` 579 B, empty `system32`; its wineboot had died with `run_wineboot failed to start wineboot 1`). It was deleted and recreated:
  - Command: `bash spikes/graphics/mkprefix.sh sik`, i.e. `perl alarm 180` → `/usr/bin/env DYLD_FALLBACK_LIBRARY_PATH="<Gcenx>/lib:/usr/lib" "$SIK/bin/wine" wineboot -i`, with `SikarugirAppWine11=1 WINEMSYNC=1 WINEDEBUG=-all`.
  - Result: rc 0 in **13 s**, 802 files in system32.
- **Two launch prerequisites (both verified):**
  1. `SikarugirAppWine11` must be set. Without it, Sikarugir's `ntdll.so` `_exit(1)`s after loading `apisetschema.dll`. This is the runtime spike's finding, and it explains attempt 1's dead prefix.
  2. `DYLD_FALLBACK_LIBRARY_PATH` must reach **both** `wine` and `wineserver`. `wineserver` links `@rpath/libinotify.0.dylib` and has no LC_RPATH. My first `mkprefix` try lost the variable through `/usr/bin/perl` (SIP strips `DYLD_*`), and `wineserver` aborted with `Library not loaded: @rpath/libinotify.0.dylib ... no LC_RPATH's found`.

| Case | Config | Result | Adapter | avg / p99 ms (fps) | HUD avg / p99 | Notes |
|---|---|---|---|---|---|---|
| sik-d3d9-wined3d | D3D9 x64, wined3d-GL | PASS | NVIDIA GeForce 6800 | 9.67 / 17.49 (103) | none | |
| sik-d3d9-wined3d-32 | D3D9 x86 | PASS | NVIDIA GeForce 6800 | 9.45 / 18.32 (106) | none | |
| sik-d3d11-wined3d | D3D11, wined3d | **FAIL** | — | — | — | FL 9_3 |
| sik-gl | GL **3.3 core** x64 | **FAIL** | — | — | — | `wglCreateContextAttribsARB` → ERROR_INVALID_VERSION_ARB. `+wgl` trace: `macdrv_context_create ... OS X only supports forward-compatible 3.2+ contexts`. This (Wine 11.0-based) winemac rejects 3.2+ core contexts that lack `WGL_CONTEXT_FORWARD_COMPATIBLE_BIT_ARB`; upstream 11.21 and CX 26.3 (gptk) accept them |
| sik-gl-compat | GL legacy (2.1 Metal) | PASS | Apple M4 Max | 9.77 / 17.56 (102) | none | |
| sik-vk-default | Vulkan, no `VK_DRIVER_FILES` | **FAIL** | — | — | — | `instance lacks VK_KHR_surface`: the Gcenx loader in `DYLD_FALLBACK_LIBRARY_PATH` finds no ICD from this runtime, so **`VK_DRIVER_FILES` is mandatory on this lane** |
| sik-vk-mvk142 | Vulkan x64, `VK_DRIVER_FILES`=MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.24 / 12.74 (121) | 8.33 / 8.33 | |
| sik-vk-mvk142-32 | Vulkan x86, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.33 / 15.76 (120) | 8.47 / 16.67 | |
| sik-d3d12-vkd3d-mvk142 | D3D12 x64, vkd3d → MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.35 / 16.62 (120) | 8.33 / 8.33 | |
| sik-d3d11-dxmt-probe | **stock DXMT v0.80 via `WINEDLLPATH_DXMT=$R/dxmt-0.80/v0.80`**, `d3d11,dxgi,d3d10core=b`, `+loaddll` | PASS | Apple M4 Max | 8.26 / 59.61 (121) | — | `+loaddll`: `winemetal.dll`, `DXGI.DLL`, `d3d11.dll` load as builtins with **FL 11_1**, so they are DXMT's, not wined3d's (FL 9_3). Nothing was copied into the prefix or the runtime |
| **sik-d3d11-dxmt** | same, no trace | **PASS** | Apple M4 Max | 8.22 / 14.18 (122) | 8.44 / 8.34 | GPU 0.090 ms/frame |
| sik-d3d11-dxmt-nv | vsync off | PASS | Apple M4 Max | 4.62 / 19.00 (216) | 8.82 / 16.67 | lower uncapped throughput than gptk's DXMT build (333 fps) |
| sik-d3d11-dxmt-32 | DXMT x86 | PASS | Apple M4 Max | 8.33 / 15.19 (120) | 8.40 / 8.34 | |
| sik-d3d11-dxmt-32nv | x86 vsync off | PASS | Apple M4 Max | 4.18 / 14.50 (239) | 8.33 / 8.36 | |
| sik-d3d11-dxmt-fl10 | max FL 10_0, SM 4.0 | PASS | Apple M4 Max | 8.30 / 15.12 (121) | 8.33 / 8.33 | |
| sik-d3d11-dxmt-blt | `--swap blt` | PASS | Apple M4 Max | 8.16 / 12.33 (123) | 8.37 / 8.33 | |
| sik-d3d11-dxvkm-probe | DXVK-macOS **repack-builtin** via `WINEDLLPATH_DXVK=$R/dxvk-macos-1.10.3/repack-builtin/...-repack-builtin`, `d3d11,d3d10core=b`, ICD MoltenVK 1.4.2 | PASS | Apple M4 Max | 7.66 / 20.30 (131) | — | `DXVK: v1.10.3-20230507-async (macOS)`, FL 11_0; Sikarugir's own dxgi |
| sik-d3d11-dxvkm | same, 300 frames | PASS | Apple M4 Max | 8.19 / 13.73 (122) | 8.37 / 8.33 | |
| sik-d3d11-dxvkm-32 | x86 | PASS | Apple M4 Max | 8.21 / 14.03 (122) | 8.37 / 8.33 | |

- **Key mechanism (verified):** Sikarugir's `ntdll.so` reads **`WINEDLLPATH_DXMT`, `WINEDLLPATH_DXVK`, `WINEDLLPATH_D9VK`, `WINEDLLPATH_D3DMETAL`, `WINEDLLPATH_CNCD`** (strings next to `WINEDLLPATH` in its `set_dll_path` area).
  - DLL directories given there take precedence over `lib/wine` for builtin-stamped DLLs (the `sik-d3d11-dxmt-probe` load trace proves it for d3d11/dxgi/winemetal).
  - So on the CX primary lane, **renderers really are pinned directory overlays**: `<dir>/{x86_64-windows,i386-windows,x86_64-unix}/`, selected per launch by env var, with no copying into prefixes or runtimes. This is exactly the model doc 02 assumed.
  - On upstream Wine and on the dappermint build only plain `WINEDLLPATH` exists, and it is searched after `lib/wine`, so it cannot replace a DLL Wine already ships (§6).
  - The same ntdll also has `SIKARUGIR_D2R_FORCE_VKD3D`, `SIKARUGIR_KEEP_METAL_HUD` (the Metal HUD env is stripped for a list of launcher helpers such as `steamwebhelper.exe`, `EpicGamesLauncher.exe`, `Battle.net.exe`) and `CX_APPLEGPTK_LIBD3DSHARED_PATH` (the D3DMetal hook).

## 9. D3D9 alternatives: wined3d's Vulkan renderer (`matrix2.sh wvk`)

- **Env:** `WINE_D3D_CONFIG=renderer=vulkan` (wined3d → winevulkan → MoltenVK). No DLLs are installed. On the Sikarugir lane `VK_DRIVER_FILES` is mandatory (§8).

| Case | Config | Result | Adapter | avg / p99 ms (fps) | HUD avg / p99 |
|---|---|---|---|---|---|
| up-d3d9-wined3dvk (§2) | x64, MoltenVK 1.4.0 | PASS | Apple M4 Max | 8.55 / 9.53 (117) | 8.33 / 8.34 |
| up-d3d9-wined3dvk-32 | x86, MoltenVK **1.4.0** | **FAIL** (rc=3, aborts) | — | — | — |
| up-d3d9-wined3dvk-32ff | x86 fixed-function, 1.4.0 | **FAIL** (rc=3) | — | — | — |
| up-d3d9-wined3dvk-ex | D3D9Ex x64, 1.4.0 | PASS | Apple M4 Max | 8.63 / 16.16 (116) | 8.37 / 8.34 |
| up-d3d9-wined3dvk-nv | x64 vsync off | PASS | Apple M4 Max | 5.80 / 17.46 (173) | 5.23 / 13.74 |
| up-d3d9-wined3dvk-mvk142 | x64, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.43 / 12.22 (119) | 8.37 / 8.33 |
| up-d3d9-wined3dvk-mvk142-32 | x86, MoltenVK 1.4.2 | PASS | Apple M4 Max | 8.22 / 12.61 (122) | 8.33 / 8.33 |
| up-d3d11-wined3dvk-mvk142(-32) | D3D11, Vulkan renderer | **FAIL** | — | — | — |
| gptk-d3d9-wined3dvk(-32) | CX 26.3, bundled MoltenVK 1.4.2 | PASS / PASS | Apple M4 Max | 8.38 / 10.88 ; 8.32 / 12.59 | 8.33 / 8.33 |
| gptk-d3d11-wined3dvk | D3D11 | **FAIL** | — | — | — |
| sik-d3d9-wined3dvk(-32) | Sikarugir, MoltenVK 1.4.2 | PASS / PASS | Apple M4 Max | 8.28 / 11.51 ; 8.36 / 11.02 | 8.33 / 8.33 |
| sik-d3d11-wined3dvk | D3D11 | **FAIL** | — | — | — |

- **Verdict:**
  - wined3d's Vulkan renderer on MoltenVK 1.4.2 is a **clean D3D9 path on all three lanes**, for x64, x86 and D3D9Ex. It reports the real adapter name ("Apple M4 Max"), honours vsync (HUD p99 = 1 refresh), and needs no third-party DLLs.
  - It is a better default than wined3d-GL (fake "NVIDIA GeForce 6800/8800 GTX" adapter, irregular GL vsync) and than DXVK d9vk (needs the AGPL-packaged MoltenVK fork).
  - It still caps D3D11 at FL 9_3 (MoltenVK has no geometry shaders), so **wined3d is not a D3D10/11 fallback with either renderer**.
  - Unverified: shader-heavy D3D9 games; this is one triangle.

## 10. OpenGL: WineMetalGL 3.7.0 (`matrix2.sh wmgl`)

- **Correct install (verified; attempt 1 had it wrong):**
  1. `WINEDLLPATH=$R/winemetalgl-3.7.0/winemetalgl-3.7.0-x86_64/module`. That directory holds `x86_64-windows/winemetalgl.dll` (builtin-stamped), `x86_64-unix/{winemetalgl.so, libwinemetalgl.dylib, x87sidecar}` and `i386-windows/winemetalgl.dll`. `winemetalgl` is a *new* DLL name, so plain `WINEDLLPATH` works on every lane.
  2. Into the prefix's `system32` **and** `syswow64`: `opengl32.dll` (a native forwarder to `winemetalgl.*`) **and** `winemetalgl.dll`.
  3. `WINEDLLOVERRIDES=opengl32=n`.
  - Attempt 1 placed only `opengl32.dll`, and every case failed with `ChoosePixelFormat failed (127)`. With both files, the `+module` trace shows `delay loading "winemetalgl.dll" for 'winemetalgl.glBegin'` → `find_builtin_dll` → loaded.
  - This matches the package's own `install-wine-module.sh`, which was read but not run. That script copies into `lib/wine`; we use `WINEDLLPATH` instead and leave the runtime pristine.

| Case | Lane | Result | Adapter / GL_VERSION | avg / p99 ms (fps) | HUD avg / p99 |
|---|---|---|---|---|---|
| up-gl-wmgl | upstream 11.21 | PASS | "M4 Max (WineMetalGL)", `4.6.0 WineMetalGL Core Profile` | 8.34 / 10.94 (120) | 8.33 / 8.33 |
| up-gl-wmgl-nv | | PASS | | 0.211 / 1.039 (4744) | — |
| up-gl-wmgl-46 | `--glver 4.6` core | **PASS** | 4.6.0 Core | 8.40 / 16.82 (119) | 8.43 / 8.34 |
| up-gl-wmgl-32 | x86 3.3 core | PASS | | 8.30 / 10.42 (121) | 8.33 / 8.33 |
| up-gl-wmgl-32compat | x86 legacy | PASS | `4.6.0 WineMetalGL Compatibility Profile` | 8.33 / 9.23 (120) | 8.33 / 8.34 |
| gptk-gl-wmgl / -nv / -46 / -32 / -32compat | CX 26.3 | 5 × PASS | same | 8.40 / 14.05; 0.222 / 1.058; 8.47 / 17.45; 8.33 / 9.21; 8.46 / 11.19 | 8.33–8.42 |
| sik-gl-wmgl / -nv / -46 / -32 / -32compat | Sikarugir | 5 × PASS | same | 8.39 / 10.37; 0.216 / 1.232; 8.34 / 11.77; 8.51 / 20.74; 8.33 / 9.14 | 8.33–8.52 |

- **Verdict:**
  - WineMetalGL gives GL 4.6 core/compat on all three lanes, x64 and x86. Vsync is properly paced, whereas Apple GL 4.1 averages 9–13 ms with 17–24 ms p99. The Metal HUD works (Apple GL shows none). It also repairs the Sikarugir lane's 3.2+ core-context rejection.
  - Apple GL via winemac stays the zero-dependency default for ≤4.1 on upstream and CX 26.3. On the **Sikarugir lane, GL 3.2+ titles should go straight to WineMetalGL** (or to another lane).
  - Licence: LGPL-3.0, so it is bundleable with source.

## 11. D3D12 via D3DMetal: PENDING (needs the user's GPTK import)

- **Not tested:** no GPTK is on this Mac, and wintomac must not download it (licence/ADA, doc 02 §3.4). The plug-in is ready: `bash spikes/graphics/matrix2.sh sik-d3dm` skips with `SKIP sik-d3dm: no GPTK import at $DEV/addons/d3dmetal/current` until the import below exists. Then it runs, as experimental with stop-on-first-error:
  - a `+loaddll` probe;
  - `d3d12tri` (vsync on/off) and `d3d11tri` on D3DMetal;
  - `d3d12tri32`, which is expected to FAIL (D3DMetal is x64-only).
- **Import, for the user or a later attended test.** The user downloads `Evaluation_environment_for_Windows_games_<ver>.dmg` (GPTK 3.0, or 4.0 beta 3) themselves from developer.apple.com while signed in. Never script the download. Then:
  ```sh
  DMG=~/Downloads/Evaluation_environment_for_Windows_games_<ver>.dmg
  MNT=$(mktemp -d)
  hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$MNT" "$DMG"   # -nobrowse: no Finder window
  codesign --verify --strict -R '=anchor apple' "$MNT/redist/lib/external/libd3dshared.dylib"   # '=': a requirement literal, not a file (corrected at the WP-1.3a merge)
  codesign --verify --strict -R '=anchor apple' "$MNT/redist/lib/external/D3DMetal.framework"
  DEST="$HOME/Library/Application Support/wintomac-dev/addons/d3dmetal/<ver>"
  mkdir -p "$DEST" && ditto "$MNT/redist" "$DEST/redist" && cp "$MNT"/{License.rtf,Acknowledgements.rtf,"Read Me.rtf"} "$DEST/"
  hdiutil detach "$MNT"
  ln -sfn "<ver>" "$HOME/Library/Application Support/wintomac-dev/addons/d3dmetal/current"
  ```
  - Keep the layout `redist/lib/{external,wine}` intact. `wine/x86_64-unix/{d3d10,d3d11,d3d12,dxgi}.so` are symlinks to `../../external/libd3dshared.dylib`, and libd3dshared finds the framework through `@rpath` = `@loader_path`. dappermint's `lib/external/README` warns that copying the `.so` files instead of symlinking makes "d3dmetal die on an assertion with no wine error".
- **Activation on the Sikarugir lane (directory overlay, nothing copied into the runtime or prefix):**
  - `WINEDLLPATH_D3DMETAL=$DEST/redist/lib/wine`. Sikarugir's ntdll reads this variable, and §8 proved the same mechanism for DXMT.
  - `CX_APPLEGPTK_LIBD3DSHARED_PATH=$DEST/redist/lib/external/libd3dshared.dylib`. ntdll `dlopen`s it to register non-native code regions; the strings are in both CX ntdlls.
  - `DYLD_FALLBACK_LIBRARY_PATH=$DEST/redist/lib/external:<Gcenx lib>:/usr/lib`, set through `EXTRA_DYLD_FALLBACK` in `lib.sh`. This is belt-and-braces, as Highball does.
  - `WINEMSYNC=1 WINEESYNC=1` (D3DMetal checks for esync), `WINEDLLOVERRIDES=d3d12,d3d12core,d3d11,d3d10,dxgi=b`.
  - Optional: `D3DM_SUPPORT_DXR` (on by default on M3+), `D3DM_MTL4`, `D3DM_MAX_FPS`, and `D3DM_ENABLE_METALFX=1` (plus the nvngx rename and the `nvapi64`/`nvngx` copies into system32).
- **On the dappermint lane:** its ntdll has `CX_APPLEGPTK_LIBD3DSHARED_PATH` but no `WINEDLLPATH_*` variables, and its `lib/external/` is the documented empty slot. So D3DMetal there means an **APFS clone of the runtime** (`cp -c -R`), filled per `lib/external/README`:
  - copy `D3DMetal.framework` and `libd3dshared.dylib` into `lib/external/`;
  - symlink `lib/wine/x86_64-unix/{d3d10,d3d11,d3d12,dxgi}.so` → `../../external/libd3dshared.dylib`;
  - put the PE DLLs into `lib/wine/x86_64-windows/`.
  - Not done here.
- **What remains unverified:** everything about D3DMetal on these runtimes, namely load, adapter string, FL/SM, frame times, and whether Sikarugir's `WINEDLLPATH_D3DMETAL` alone is sufficient or the `.so` symlinks must sit in the runtime.

## 12. Fullscreen: one run per API, best windowed-verified backend, under the GUI lock (`fullscreen.sh`)

- **Lock:** `until mkdir "$HOME/Library/Application Support/wintomac-dev/gui.lock" 2>/dev/null; do sleep 5; done`, taken right before each run and released by `trap ... rmdir` right after. Each run held it for ~4 s.
  - The brief writes the path as `"~/Library/..."` in quotes, which does not expand `~`. I used `$HOME`; other spikes should do the same, or they are not actually sharing a lock.
- **Runs:** one at a time, 240 frames, `HARD_TIMEOUT=60`, memory checked first (92–93% free), all on the Sikarugir (CX primary) lane.
- **Fullscreen size:** the test apps go fullscreen at the desktop size, with no mode change. Wine reports `desktop=1728x1117` here: the built-in XDR panel in points, since RetinaMode is off. So "fullscreen" is half the panel's 3456x2234 pixels. Retina/MetalFX belongs to the native-feel spike.

| Case | API / backend | Result | Adapter | Resolution | avg / p99 ms (fps) | HUD avg / p99 (GPU ms) |
|---|---|---|---|---|---|---|
| fs-sik-d3d11-dxmt | D3D11 → stock DXMT v0.80 (`WINEDLLPATH_DXMT`), `SetFullscreenState`, flip-discard | PASS | Apple M4 Max | 1728x1117 | 8.09 / 12.05 (124) | 8.33 / 8.34 (0.158) |
| fs-sik-d3d9-wined3dvk | D3D9 exclusive (`Windowed=FALSE`) → wined3d-Vulkan → MoltenVK 1.4.2 | PASS | Apple M4 Max | 1728x1117 | 8.22 / 10.61 (122) | 8.33 / 8.33 (0.300) |
| fs-sik-d3d12-vkd3d | D3D12 → vkd3d → MoltenVK 1.4.2 | PASS | Apple M4 Max | 1728x1117 | 8.15 / 9.79 (123) | 8.33 / 8.33 (0.203) |
| fs-sik-gl-wmgl | GL 4.6 core → WineMetalGL 3.7.0 (popup window) | PASS | M4 Max (WineMetalGL) | 1728x1117 | 8.36 / 10.34 (120) | 8.33 / 8.33 (0.180) |
| fs-sik-vk-mvk142 | Vulkan → MoltenVK 1.4.2, FIFO (popup window) | PASS | Apple M4 Max | 1728x1117 | 8.21 / 10.50 (122) | 8.33 / 8.33 (0.069) |

- **Verdict:** every chosen backend survives fullscreen with stable 120 Hz pacing (HUD p99 = one refresh). There were no GPU errors, no hangs, and no WindowServer trouble: `wineserver -k` ran after each case and no Wine process leaked.
- **Not measured here** (native-feel spike): direct-to-display, Game Mode, VRR, and mode changes.

## 13. Verified selection table

- **Totals for this pass:** 125 matrix/fullscreen cases in `results/v2/summary.tsv`: 97 PASS, 23 FAIL, 5 no-verdict (aborts/kills). The file also has 1 extra row, `sanity-sik-vk` (PASS), a re-check after the final runner edits. **Zero GPU-error signatures**, one hard-timeout kill (VKD3D-Proton, a CPU-side crash with winedbg attached), and no leaked processes from this spike. "Lanes" means where it was verified: U = upstream 11.21, S = Sikarugir 11.0_1, G = dappermint CX 26.3.

| API (PE) | 1st choice | Verified fallbacks, in order | Verified NOT usable | Evidence |
|---|---|---|---|---|
| **D3D11 / D3D10, x64 + x86** | **DXMT v0.80** on a CX lane: S via `WINEDLLPATH_DXMT` (stock), G with its bundled build. FL 11_1 | DXVK-macOS 1.10.3 on **MoltenVK 1.4.2** (U, S, G-x64) → D3DMetal x64 once imported (pending) → upstream DXVK 3.1.1 on the MoltenVK fork (experimental, licence-gated) | wined3d, GL or Vulkan renderer (FL 9_3 on every lane); DXMT on upstream Wine; DXVK 3.x on stock MoltenVK or SDK KosmicKrisp (no `geometryShader`); G's bundled x32 DXVK; any 32-bit path on MoltenVK 1.4.0 | §6–8, 4, 12 |
| **D3D12, x64** | **D3DMetal** (user import), **PENDING** | Wine **vkd3d** on MoltenVK 1.4.2 (U, S, G; FL 11_0, SM 6.0; S/G report "Apple M4 Max") → VKD3D-Proton-MacOS 4.8 *whole package* on its MoltenVK fork (FL 12_1, SM 6.7; attempt-1 PASS; experimental, AGPL + Apple MSC, not bundleable) → the game's DX11 switch | VKD3D-Proton with Wine's own dxgi (null-deref crash) | §2, 5, 7, 8, 11, 12 |
| **D3D12, x86** | Wine **vkd3d** on MoltenVK **1.4.2** (U, G verified; FL 11_0) | game's DX11 switch | vkd3d on MoltenVK 1.4.0 (`D3D12CreateDevice` E_FAIL); VKD3D-Proton (no i386 build); D3DMetal (x64-only) | §2, 7 |
| **D3D9, x64 + x86 (incl. D3D9Ex, fixed-function)** | **wined3d Vulkan renderer** (`WINE_D3D_CONFIG=renderer=vulkan`) on MoltenVK 1.4.2. Real adapter name, vsync-paced; U, S, G | wined3d-GL, i.e. the Wine default (fake NVIDIA adapter, loose GL vsync) → DXVK-macOS d9vk or upstream DXVK 3.1.1 d3d9, **only on the MoltenVK fork** (experimental) | DXVK d9vk / DXVK 3.x d3d9 on any stock MoltenVK (`geometryShader`, `shaderCullDistance`); wined3d-VK x86 on MoltenVK 1.4.0 | §2, 3, 4, 9, 12 |
| **OpenGL ≤ 4.1** | Apple GL via winemac (U, G). On S, legacy/forward-compatible contexts only | WineMetalGL 3.7.0 | S: 3.2+ core without the forward-compatible bit (`OS X only supports forward-compatible 3.2+ contexts`) | §2, 7, 8 |
| **OpenGL > 4.1, or any GL on S** | **WineMetalGL 3.7.0** (GL 4.6 core + compat; U, S, G; x64 + x86) | — | Apple GL > 4.1 (`ERROR_INVALID_VERSION_ARB`) | §10, 12 |
| **Vulkan, x64 + x86** | winevulkan → **MoltenVK 1.4.2** (U, S via `VK_DRIVER_FILES`; G bundled) | MoltenVK fork 1.4.3 (experimental; adds GS emulation) | MoltenVK 1.4.0 for 32-bit; **KosmicKrisp SDK 1.4.363.0 in any x86_64 Wine** (arm64-only dylib; also `geometryShader=false`) | §2, 4, 7, 8, 12 |

**Lane choice for graphics.**
- Sikarugir (S) is the best graphics host: stock DXMT, DXVK and D3DMetal as env-selected directory overlays, plus msync.
- It needs `SikarugirAppWine11=1`, a dylib provider and an explicit `VK_DRIVER_FILES`, and its Apple GL rejects non-forward-compatible 3.2+ contexts.
- dappermint (G) works for everything tested except its x32 DXVK, but renderer swaps there mean prefix DLL drops or runtime clones. It also needs macOS 26 (INVENTORY).
- Upstream (U) cannot host DXMT or D3DMetal.

## 14. Exact install mechanics per backend (as verified)

`$A` = wintomac's addons root (`~/Library/Application Support/wintomac/addons`, spike: `$DEV/renderers`). The launcher sets these per launch; nothing below edits a pinned runtime.

| Backend | Files and location | DLL overrides | Env vars | Lanes |
|---|---|---|---|---|
| **DXMT v0.80 (stock)** | `$A/dxmt/0.80/` = upstream `dxmt-v0.80-builtin.tar.gz` → `v0.80/{x86_64-windows/{d3d11,dxgi,d3d10core,winemetal,nvapi64,nvngx}.dll, i386-windows/{d3d11,dxgi,d3d10core,winemetal}.dll, x86_64-unix/winemetal.so}`, untouched (builtin-stamped). Nothing in the prefix | `d3d11,dxgi,d3d10core=b` | `WINEDLLPATH_DXMT=$A/dxmt/0.80`, `WINEMSYNC=1` | S (verified). On G it would need a runtime clone (untested) |
| **DXMT (dappermint bundled)** | `<G>/Libraries/DXMT/x64/{d3d11,dxgi,d3d10core}.dll` → prefix `system32`, `x32/...` → `syswow64` (native PEs). Uses the runtime's `winemetal.{dll,so}` | `d3d11,dxgi,d3d10core=n,b` | `WINEMSYNC=1` | G |
| **DXVK-macOS 1.10.3, D3D10/11** | (a) S: `$A/dxvk-macos/1.10.3-repack-builtin/{x86_64-windows,i386-windows}/{d3d11,d3d10core}.dll`, nothing in the prefix. (b) any lane: `20230507/{x64,x32}/{d3d11,dxgi,d3d10core}.dll` → `system32`/`syswow64` | (a) `d3d11,d3d10core=b`; (b) `d3d11,dxgi,d3d10core=n,b` | (a) `WINEDLLPATH_DXVK=...`; both: `VK_DRIVER_FILES=$A/moltenvk/1.4.2/MoltenVK_icd.json` (U, S) | U, S, G (x64) |
| **wined3d-Vulkan (D3D9)** | none | none (builtin) | `WINE_D3D_CONFIG=renderer=vulkan` (persistent form: `HKCU\Software\Wine\Direct3D\renderer=vulkan`) + `VK_DRIVER_FILES`=MoltenVK 1.4.2 (U, S) | U, S, G |
| **wined3d-GL (D3D ≤9 default)** | none | none | none | all |
| **Wine vkd3d (D3D12)** | none | none | `VK_DRIVER_FILES`=MoltenVK 1.4.2 (U, S; mandatory for x86 on U) | all |
| **VKD3D-Proton-MacOS 4.8** (experimental, local only) | `x86_64-windows/{d3d12,d3d12core,dxgi,d3d11,d3d10core}.dll` → `system32` (**all five**) | `d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b` | `VK_DRIVER_FILES=.../moltenvk-v4.8-universal/MoltenVK_icd.json` (its fork, with `libmetalirconverter.dylib` beside it) | U (attempt 1) |
| **Upstream DXVK 3.1.1** (experimental) | `x64,x32/{d3d11,dxgi,d3d10core,d3d9}.dll` → `system32`/`syswow64` | `d3d11,dxgi,d3d10core=n,b` / `d3d9=n,b` | `VK_DRIVER_FILES`=the VKD3D-Proton MoltenVK fork | U |
| **D3DMetal** (pending) | `$A/d3dmetal/<ver>/redist/lib/{external,wine}` imported unmodified, plus `License.rtf` | `d3d12,d3d12core,d3d11,d3d10,dxgi=b` | `WINEDLLPATH_D3DMETAL=.../redist/lib/wine`, `CX_APPLEGPTK_LIBD3DSHARED_PATH=.../external/libd3dshared.dylib`, `WINEMSYNC=1 WINEESYNC=1` (+ `D3DM_*`) | S (planned), G via runtime clone |
| **Apple GL** | none | none | none | U, G (S: forward-compatible only) |
| **WineMetalGL 3.7.0** | `$A/winemetalgl/3.7.0/module/{x86_64-windows,i386-windows,x86_64-unix}`; prefix `system32` + `syswow64`: `opengl32.dll` (forwarder) **and** `winemetalgl.dll` | `opengl32=n` | `WINEDLLPATH=$A/winemetalgl/3.7.0/module` | U, S, G |
| **MoltenVK 1.4.2** | `$A/moltenvk/1.4.2/{libMoltenVK.dylib, MoltenVK_icd.json}` (official universal build) | — | `VK_DRIVER_FILES=<icd.json>` (U, S). G loads its bundled 1.4.2 directly; it has no loader | all |
| **KosmicKrisp** | — | — | not usable with x86_64 Wine | none |

**Always-on launch env learned here:**
- `WINEDLLOVERRIDES` should include `winedbg.exe=d`, so a crashing game exits at once and the self-healing fallback chain can advance. Otherwise winedbg attaches and the process hangs (seen in §5).
- `wineserver -k` must run after every exit.
- `DYLD_*` must be set directly in the environment of the `wine` exec (Rust `Command::env`), never inherited through a SIP-protected binary such as `/bin/sh`, `/usr/bin/perl` or `/usr/bin/env` without explicit arguments.

## 15. What remains unverified

- **D3DMetal**: all of it (§11).
- **VKD3D-Proton in this pass**: stopped by the safety rule after one crash. Its passing config (whole package) is from attempt 1 only.
- **Real-game behaviour**: every number is one triangle at 1280x720 or 1728x1117, so frame times are present-overhead-bound and only show pacing and which backend is fastest to present. Shader-heavy content, geometry-shader emulation on the MoltenVK fork, DXMT's MetalFX/DLSS path (`nvngx`) and HDR are untested. Next step: Fallout Shelter (D3D11), Alien Swarm (D3D9) and the Godot `--rendering-driver d3d12/vulkan` benchmarks, per doc 05.
- **Stock DXMT v0.80 on dappermint** via a runtime clone; **d9vk via `WINEDLLPATH_D9VK`** on Sikarugir.
- **Sikarugir `WINEDLLPATH_*` precedence for every renderer variable.** Only DXMT and DXVK were proven; `D9VK`, `D3DMETAL` and `CNCD` are inferred from strings.
- **Sikarugir GL with `WGL_CONTEXT_FORWARD_COMPATIBLE_BIT_ARB`**: the test app has no flag for it.
- **Cause of the earlier freeze**: unproven (§0). No freeze or WindowServer problem occurred in this pass (125 windowed runs + 5 fullscreen).

## Implications for the architecture

1. **The renderer layer needs four install modes, chosen per (renderer, lane):**
   - **(a) env-selected directory overlay**: Sikarugir's `WINEDLLPATH_{DXMT,DXVK,D9VK,D3DMETAL,CNCD}`. Nothing touches the prefix or runtime. Preferred.
   - **(b) add-only `WINEDLLPATH`**: for new DLL names such as `winemetalgl`. Works on every lane.
   - **(c) native PE drop into `system32`/`syswow64` + `=n,b`**: DXVK native, VKD3D-Proton, dappermint's DXMT, and the WineMetalGL forwarder. This is per-prefix mutable state, so it needs a manifest and atomic switch/undo (as `overlay.sh` does); recipes must not assume the prefix is clean.
   - **(d) APFS clone of a runtime + mutation**: D3DMetal or stock DXMT on lanes without `WINEDLLPATH_*`.
   - Plain upstream `WINEDLLPATH` cannot replace a DLL Wine already ships: `lib/wine` is searched first, and builtin-stamped files in `system32` redirect back to `lib/wine`. So the digest's "renderers are pinned directory overlays" holds only for (a)/(b), and the `Renderer` trait must expose `install_mode`.
2. **The Sikarugir lane is the graphics-primary lane**, which agrees with the digest's CX-lane-primary choice. The runtime manifest must carry per-lane launch quirks as data, not code:
   - `SikarugirAppWine11=1`;
   - the dylib-provider path, which must reach both `wine` and `wineserver`;
   - mandatory `VK_DRIVER_FILES`;
   - the GL forward-compatible restriction, which makes GL 3.2+ games route to WineMetalGL on this lane.
   - Add a `[lane.quirks]` table to the runtime manifest.
3. **Pin MoltenVK 1.4.2 explicitly on every lane** via `VK_DRIVER_FILES`. The Gcenx-bundled 1.4.0 breaks every 32-bit Vulkan-based path (Vulkan, vkd3d, DXVK, wined3d-VK). The MoltenVK version is part of a renderer's identity in the "learned winner per (game, engine build)" cache.
4. **Default chain changes vs. doc 00 §Graphics:**
   - D3D9 defaults to **wined3d-Vulkan**, not DXVK d9vk: d9vk does not run on stock MoltenVK.
   - D3D12 x86 = Wine vkd3d on MoltenVK 1.4.2. VKD3D-Proton has no i386 build.
   - D3D12 x64 fallback after D3DMetal = **Wine vkd3d** (bundleable, FL 11_0), with VKD3D-Proton as an opt-in, user-fetched experimental tier.
   - "DXVK 3.1 on KosmicKrisp" is **blocked**: KK is arm64-only and lacks GS. DXVK 3.1.1 *does* run on the metalsharp MoltenVK fork, so the realistic route off the 2023 DXVK-macOS fork is that fork or a GS-capable KK in a future arm64 Wine. Both are licence/ARM64-gated, so keep `vulkan_driver` a recipe key.
5. **The self-healing fallback needs fast, unambiguous failure signals:**
   - disable winedbg;
   - wrap launches in a supervisor with a hard timeout;
   - treat `FAIL`/no-window/abort (rc 3) as "advance chain".
   - The test apps' `key=value` contract (adapter, feature level, frame stats) is a good model for a wintomac probe step that validates a backend before the first game launch.
6. **Metal HUD telemetry is free:** with `MTL_HUD_LOG_ENABLED=1` the per-frame lines arrive on the game's stderr, so the launcher's log capture can compute avg/p99/GPU time without the unified log. They are absent only for Apple GL. Sikarugir strips the HUD env for launcher helpers unless `SIKARUGIR_KEEP_METAL_HUD` is set.
7. **Adapter identity varies by backend:**
   - wined3d-GL: NVIDIA GeForce 6800 (upstream) / 8800 GTX (CX);
   - upstream dxgi + vkd3d: NVIDIA 6800;
   - DXVK 3.x d3d9: AMD RX 6700 XT;
   - DXMT, CX dxgi, wined3d-VK, WineMetalGL: Apple M4 Max.
   - Recipes need a `vendor_override` knob for vendor-gated games.
8. **Process hygiene is a product requirement, not just test hygiene.** The only freeze on this Mac happened with several leaked Wine GUI processes from different prefixes alive at once, and WindowServer's main thread wedged. The launcher should:
   - own every prefix's wineserver (`-k` on exit or crash);
   - track child process groups;
   - refuse to leave orphaned `explorer.exe /desktop` instances behind.
   - The CI tier should serialize GUI tests behind a lock, as this spike did.
