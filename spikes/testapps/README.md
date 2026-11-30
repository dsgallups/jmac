# testapps: Windows test programs for wintomac

Small Windows programs, cross-compiled on the Mac with mingw-w64, that the spike and test teams run inside wintomac's Wine prefixes. Each program checks one part of the stack: the CPU and OS seen by the game, one graphics API, or input. Each prints `key=value` lines to stdout and exits on its own.

## Build

```sh
brew install mingw-w64 vulkan-headers   # glslang only if you edit src/shaders/*
make            # x86_64 and i686 into bin/  (make x64 / make x86 for one arch)
make imports    # list each exe's DLL imports
make spirv      # regenerate src/gen/*.h from src/shaders/* (needs glslang)
```

- **Naming.** `<name>.exe` is x86_64 and `<name>32.exe` is i686. The exception is `hello64.exe` / `hello32.exe`.
- **Linking.** Static libgcc and winpthread: the exes import only system DLLs (UCRT, kernel32, user32, gdi32 and the API DLL under test). `vktri` loads `vulkan-1.dll` at runtime, and the D3D11/12 programs load `d3dcompiler_47.dll` at runtime.
- **Generated files.** `bin/` is git-ignored. The SPIR-V headers in `src/gen/` are checked in, so a normal build does not need glslang.
- **Toolchain** used for the first build: Homebrew mingw-w64 14.0.0 (GCC 16.2.0, UCRT), vulkan-headers, glslang 16.6.0.

## Programs

| Program | Arch | What it checks | Verdict |
|---|---|---|---|
| `hello64.exe`, `hello32.exe` | x64, x86 | Pointer size; Windows version (RtlGetVersion) and Wine version/host; WoW64 machines; CPU vendor/brand; CPUID and `IsProcessorFeaturePresent` bits (SSE4.2, AVX, AVX2, FMA, BMI, AVX-512F); XCR0; a small SSE4.2/AVX/AVX2 execution test for each feature CPUID advertises; QPC frequency/resolution; `Sleep(1)` duration | `PASS hello` |
| `d3d9tri.exe`, `d3d9tri32.exe` | x64, x86 | Direct3D 9: vs_2_0/ps_2_0 shaders (hand-assembled, no d3dx9). `--ff` uses the fixed-function path, `--ex` uses D3D9Ex | `PASS d3d9` |
| `d3d11tri.exe` (+`32`) | x64, x86 | Direct3D 11 at the highest feature level (11_1 down to 9_1); flip-discard swap chain with fallback to blt; HLSL profile matched to the feature level | `PASS d3d11` |
| `d3d12tri.exe` (+`32`) | x64, x86 | Direct3D 12 at FL 11_0, flip-discard, root constants, PSO; reports the max feature level and shader model | `PASS d3d12` |
| `gltri.exe` (+`32`) | x64, x86 | opengl32 + WGL. Default: `wglCreateContextAttribsARB` 3.3 core with VAO/VBO/GLSL 150. `--gl compat` uses a legacy context with glBegin | `PASS opengl` |
| `vktri.exe` (+`32`) | x64, x86 | Vulkan through a dynamically loaded `vulkan-1.dll`; swapchain, render pass, pipeline, push constants. Prints the driver name (MoltenVK vs KosmicKrisp) | `PASS vulkan` |
| `inputtest.exe` (+`32`) | x64, x86 | Window that logs keyboard (vk, scan code, extended bit, repeat, L/R modifiers, chars), mouse (move, buttons, X buttons, double clicks, wheel/hwheel), raw input (mouse deltas, keyboard make codes, HID reports, device arrival) and XInput/DirectInput 8 controllers, then prints a summary | `PASS input` |

The 32-bit graphics builds are extras: they exercise the new-WoW64 32-bit path.

### Common flags for `*tri.exe`

| Flag | Default | Meaning |
|---|---|---|
| `--width W --height H` | 1280×720 windowed, desktop size in fullscreen | Back buffer / client size |
| `--fullscreen` | off | Exclusive fullscreen. D3D9 uses `Windowed=FALSE`; DXGI uses `SetFullscreenState`; GL/Vulkan use a popup window plus `ChangeDisplaySettings` when the size differs from the desktop |
| `--borderless` | off | Popup window that covers the desktop; ignores W/H |
| `--frames N` | 300 | Frames to render |
| `--vsync 0\|1` | 1 | Present interval 1/0, swap interval, or FIFO vs IMMEDIATE/MAILBOX |
| `--timeout S` | 30 + frames/20 | Watchdog: prints `FAIL <api> timeout…` and exits 3. `0` disables it |
| `--dpiaware 0\|1` | 1 | Per-monitor-v2 DPI awareness. Use 0 to see Wine's DPI scaling, for example with RetinaMode |

Escape or the close button ends the loop early. The results are still printed, with `note=stopped early by user`.

Program-specific flags:

- d3d9: `--ff`, `--ex`
- d3d11: `--swap flip|blt`, `--maxfl 9_1…11_1`, `--profile 5_0|4_0|4_0_level_9_3`
- d3d12: `--adapter N`
- gl: `--gl core|compat`, `--glver X.Y` (no silent fallback; for example `--glver 4.6` FAILs on Apple GL 4.1)
- vulkan: `--gpu N`

inputtest flags:

- `--seconds N` (default 15)
- `--width W`, `--height H`
- `--capture`: hides the cursor and clips it to the window, FPS-style
- `--rumble`: rumbles an XInput pad for 0.3 s when A is pressed
- `--quiet-mouse`: no per-move lines

### Output contract

- stdout carries `key=value` lines (line-buffered).
- The final verdict is exactly one line: `PASS <api>` or `FAIL <api> <reason>`. The reason is a single line.
- **inputtest** event lines look like `[  1.234] key    down vk=0x41 …` and are followed by summary `key=value` lines.
- **Exit codes:** 0 = PASS, 1 = FAIL, 2 = bad arguments, 3 = watchdog timeout, 4 = hung during teardown after PASS (prints `WARN`).
- **Keys every `*tri.exe` prints:**
  - header: `program`, `pointer_size`, `os_version`, `os_product`, `wine_version`, `wine_build`, `wine_host`, `dpi_awareness`, `desktop`, `mode`, `window_client`, `dpi`;
  - API-specific keys, for example `feature_level`, `swap_effect`, `gl_version`, `vk_driver_name`, `d3dcompiler`;
  - results: `api`, `adapter`, `resolution` (the back buffer size actually used), `vsync`, `frames`, `frames_requested`, `first_frame_ms`, `avg_ms`, `p50_ms`, `p99_ms`, `min_ms`, `max_ms`, `fps`, `total_s`.
- **Frame times** are measured between consecutive Present/SwapBuffers returns with QPC. The first frame, which includes pipeline and shader creation, is reported separately and excluded from avg/p50/p99.

Example (vktri under upstream Wine 11.21):

```
vk_driver_name=MoltenVK
vk_present_mode=fifo
api=vulkan
adapter=Apple M4 Max
resolution=640x360
vsync=1
frames=120
first_frame_ms=6.972
avg_ms=8.298
p99_ms=9.643
fps=120.5
PASS vulkan
```

## Running under Wine

```sh
WINE="$HOME/Library/Application Support/wintomac-dev/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine/bin"
export WINEPREFIX="$HOME/Library/Application Support/wintomac-dev/prefixes/<name>"
export WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml=d;winemenubuilder.exe=d"
"$WINE/wineboot" -i                     # first time only
"$WINE/wine" bin/hello64.exe
"$WINE/wine" bin/d3d12tri.exe --frames 300 --vsync 0
ROSETTA_ADVERTISE_AVX=1 "$WINE/wine" bin/hello64.exe   # restart wineserver first: wineserver -k
"$WINE/wineserver" -k                   # when done
```

- **GUI lock.** Take the repo's GUI lock before any `--fullscreen` or `--borderless` run.
- **Machine-readable runs.** Grep for `^(PASS|FAIL) `, or read the exit code.

## First results (2026-11-01, M4 Max, macOS 26.6, upstream wine-devel 11.21, fresh prefix)

Default backends only: wined3d for D3D9/10/11, vkd3d → MoltenVK for D3D12, winemac GL, and winevulkan → MoltenVK. No DXVK, DXMT or D3DMetal was installed. Runs were windowed at 640×360 unless noted.

| Run | Result | Notes |
|---|---|---|
| `hello64` | PASS | Windows 10 (19045), CPU "VirtualApple @ 2.50GHz", SSE4.2 yes, AVX/AVX2 **no** by default; QPC 10 MHz / 200 ns; `Sleep(1)` ≈ 1.26 ms |
| `hello64` + `ROSETTA_ADVERTISE_AVX=1` | PASS | AVX and AVX2 advertised (XCR0=0x7); execution tests ok |
| `hello32` | PASS | `wow64=1`, process x86 on native x86_64 (new WoW64) |
| `d3d9tri`, `d3d9tri32 --ff`, `d3d9tri --ex` | PASS | wined3d reports adapter "NVIDIA GeForce 6800" (10de:0041) because it does not recognise GL_VENDOR "Apple"; caps vs/ps 3.0. **vsync=1 not honoured** (~1 ms frames) |
| `d3d9tri --fullscreen` | PASS | 1728×1117@120 (desktop mode, no mode change) |
| `d3d11tri`, `d3d11tri32` | **FAIL** (expected) | wined3d exposes FL 9_3 / SM3 on macOS GL. FL 9_x shaders need the SM2 "Aon9" chunk, which Wine's d3dcompiler (vkd3d) does not emit, so `CreateVertexShader` returns E_INVALIDARG. D3D11 needs DXMT, D3DMetal or DXVK |
| `d3d12tri` | PASS | vkd3d → MoltenVK; max FL 11_0, SM 6.0; vsync honoured (8.3 ms at 120 Hz); `--fullscreen` PASS |
| `d3d12tri32` | **FAIL** | `D3D12CreateDevice` E_FAIL: 32-bit vkd3d on new-WoW64 + MoltenVK |
| `gltri` (3.3 core) | PASS | Got "4.1 Metal - 90.5", GLSL 4.10. **vsync not honoured** even though `wglGetSwapIntervalEXT` returns 1; `--fullscreen` PASS |
| `gltri32 --gl compat` | PASS | Legacy context is GL 2.1 |
| `gltri --glver 4.6` | FAIL (expected) | `ERROR_INVALID_VERSION_ARB` (0x2095): Apple GL tops out at 4.1 |
| `vktri` | PASS | MoltenVK 1.4.0, Vulkan 1.3.323, FIFO at 120 Hz; `--fullscreen` and `--borderless` PASS |
| `vktri32` | **FAIL** | `vkCreateBuffer` returns VK_ERROR_FEATURE_NOT_PRESENT: 32-bit winevulkan on new-WoW64 + MoltenVK |
| `inputtest`, `inputtest32` | PASS | Unattended 2–3 s runs: 2 raw devices (mouse, keyboard), xinput1_4.dll, dinput8 ok, no controllers |

## Known limitations and next steps

- **Runtime HLSL compilation.** The D3D11/12 programs compile HLSL at runtime with whatever `d3dcompiler_47.dll` the prefix provides (Wine's vkd3d-based builtin). Real games ship precompiled DXBC/DXIL, so a compiler bug can show up as a FAIL here. The FAIL reason always names the failing call.
  - Next step: embed fxc-compiled DXBC, including Aon9, built on a Windows host, and add `--shaders embedded`.
- **D3D12 shaders** are DXBC SM5.0 only. A DXIL (SM6) variant would exercise D3DMetal's main path more faithfully.
- **d3d9tri** creates its device without `D3DCREATE_FPU_PRESERVE`, as most games do. In 32-bit builds this leaves the x87 FPU in 24-bit mode. The timing code is written to survive that.
- **inputtest** needs a human at the keyboard or controller for meaningful counts. Without one it only proves that the APIs initialise.
