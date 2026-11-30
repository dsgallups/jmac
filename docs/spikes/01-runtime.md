# Spike 01: Wine runtime (lanes, timings, WoW64, overlays, sync, prefix templates)

- **Date:** 2026-11-01. **Host:** Apple M4 Max, 48 GB, macOS 26.6.2 (25G83), Rosetta 2.
- **Lanes under test** (all from [spikes/INVENTORY.md](../../spikes/INVENTORY.md); `$DEV` = `~/Library/Application Support/wintomac-dev`):
  - `sik`: Sikarugir `WS12WineSikarugir11.0_1` (CX primary), `$DEV/runtimes/sikarugir-11.0_1/wswine.bundle`.
  - `cxg`: dappermint `winecx-gptk` runtime-v4.8.1 (CX fallback, CX 26.3 on Wine 11.19), `$DEV/runtimes/winecx-gptk-4.8.1/Libraries/Wine`.
  - `ups`: Gcenx `wine-devel-11.21` (upstream lane), `$DEV/runtimes/wine-devel-11.21/Wine Devel.app/Contents/Resources/wine`.
- **Harness:** [spikes/runtime/](../../spikes/runtime/). `lib.sh` defines `wrun LANE PREFIX [VAR=VAL...] -- CMD`, which runs every Wine command under `env -i` with a minimal env (`HOME USER LOGNAME TMPDIR LANG=en_US.UTF-8 PATH=<lane>/bin:/usr/bin:/bin:/usr/sbin:/sbin WINEPREFIX WINEDEBUG=-all WINEDLLOVERRIDES=winemenubuilder.exe=d`), from an empty cwd, under a hard `alarm` timeout, and `kill_server` (`wineserver -k` then `-w`) after each step. Nothing from the caller's shell (Homebrew `PATH`, `DYLD_*`) leaks in. For `sik` it adds `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib` and `SikarugirAppWine11=1` (see Q1).
- **History:** a first attempt at this spike ran on 2026-11-01 18:55–19:10 and the Mac hard-froze at 19:10:47 (cause unknown; several spike agents were running GPU work at the same time). Its Q2 numbers were complete and are reused below, clearly marked. This run re-checks the parts that matter and does the rest, with every run windowed, short and under a hard timeout, one prefix at a time.
- **Labels:** **[M]** measured on this Mac in this spike. **[S]** static inspection (`otool`, `nm`, `strings`, disassembly). **[I]** inference.

---

## Q1. Self-contained or needs Gcenx `lib/` via `DYLD_FALLBACK_LIBRARY_PATH`?

### Static linkage [S]

Command (per lane): `otool -L` and `otool -l | LC_RPATH` over `bin/*` and `lib/wine/x86_64-unix/*`; `strings` over the `.so` files for `dlopen` targets.

| Lane | Non-system `LC_LOAD_DYLIB` | `LC_RPATH` | dlopen'd libs (freetype, gnutls, SDL2, vulkan, ...) |
|---|---|---|---|
| `sik` | `@rpath/libinotify.0.dylib` (from `bin/wineserver` and `winebus.so`); everything else is `@rpath/ntdll.so`/`win32u.so` inside the tree | only `@loader_path/` (29x) | `libfreetype.6`, `libgnutls.30`, `libSDL2-2.0.0`, `libvulkan.1` (all present in Gcenx `lib/`); `libcups.2` (system); `libodbc` (absent everywhere, ODBC only); `libd3dshared` (D3DMetal, user import) |
| `cxg` | only `@rpath/*.so` inside the tree | `@loader_path/`, `@loader_path/../../` (= its own `lib/`), plus a stray `/nix/store/...-gstreamer-1.26.3/lib` | resolved from its own `lib/` (436 entries, MoltenVK 1.4.2 x86_64) |
| `ups` | only `@rpath/*.so` plus `@rpath/libinotify.0.dylib`, resolved via `@loader_path/../../` = its own `lib/` | `@loader_path/`, `@loader_path/../../`, `@loader_path/../../GStreamer.framework/Libraries`, plus an absolute `/Library/Frameworks/GStreamer.framework/Libraries` (2x) | resolved from its own `lib/` |

- `/usr/local/lib` on this Mac holds only `libASAF*`, and `~/lib` does not exist, so dyld's default fallback path cannot hide a missing dependency here.
- The absolute GStreamer rpath in `ups` and the `/nix/store` rpath in `cxg` are leaks: on a Mac that has `/Library/Frameworks/GStreamer.framework` installed, `ups` could pick up the system GStreamer. Harmless here [I].

### Runtime evidence, first attempt [M]

From the first attempt (`results/q1-summary.txt`, `results/q2-sik*.tsv`) [M]:

- **`sik` with no provider** (`sik-bare`): every command exits rc=1 in 0.06 s with `dyld: Library not loaded: @rpath/libinotify.0.dylib`. Not self-contained.
- **`sik` with the dappermint `lib/` as provider** (`sik-cxg`): same failure; that `lib/` has no `libinotify.0.dylib`.
- **`sik` with the Gcenx 11.21 `lib/` as provider:** works (Q2 timings below, rc=0), **but only with `SikarugirAppWine11=1` set.** Without it, Sikarugir's `ntdll.so` calls `_exit(1)` right after loading `apisetschema.dll`: `wineboot` fails in ~0.2 s with `err:environ:run_wineboot failed to start wineboot 1`, and `cmd /c echo` returns rc=1 with no output (`results/q2-sik-guardfail.tsv`, `results/diag-sik-boot.log`). The Sikarugir wrapper normally sets this variable; any value works.
- The first attempt's `DYLD_PRINT_LIBRARIES=1` runs were useless (interleaved output from many processes, and every Wine command returned rc=1 under it), so this run uses `lsof` snapshots instead (below).

### Runtime evidence, this run [M]

Script: `spikes/runtime/q1-dyn.sh` (output `results/q1d-summary.txt`, `results/q1d-<lane>.{log,lsof}`).

- **Method.** Each lane runs from a **fresh APFS clone at a unique path** (`$DEV/spike-runtime/q1clones/<lane>-<time>`), and for `sik` the Gcenx `lib/` provider is cloned to a unique path too. A background sampler runs `lsof -n -P -u $USER -Fcn` every 0.4 s and keeps every file under those unique paths, with the process that mapped it. (Matching by process name does not work: Wine rewrites `argv`, so its processes show up as `services.exe`, `vktri.exe`, ...; and the first attempt's `DYLD_PRINT_LIBRARIES=1` was unusable.) Spotlight's `mdworker_shared` indexing the new clone is filtered out.
- **Sequence per lane:** fresh prefix, `wineboot -i`, `wineserver -w`, then `hello64.exe`, `hello32.exe`, `vktri.exe --width 320 --height 180 --frames 60` and `d3d9tri32.exe --width 320 --height 180 --frames 60` (both windowed), each under `WINEDEBUG=err+all,fixme-all` and a 60 s hard timeout.

| Lane | hello64 | hello32 | vktri (x64) | d3d9tri32 | Non-system libraries actually mapped, and from where |
|---|---|---|---|---|---|
| `ups` | PASS | PASS | PASS (MoltenVK 1.4.0) | PASS | All from its own `lib/`: `libfreetype.6`, `libpng16`, `libvulkan.1.4.350` + `libMoltenVK` (game process), `libSDL2-2.0.0` + `libinotify.0` (`winedevice.exe`), `libinotify.0` (`wineserver`), `libgnutls.30` + nettle/hogweed/gmp/p11-kit/... and `GStreamer.framework` (gst + libav*) (`rundll32.exe` during wineboot) |
| `cxg` | PASS | PASS | PASS (MoltenVK 1.4.2) | PASS | All from its own `lib/`: freetype, `libMoltenVK` (loaded directly, no loader), gnutls stack, GStreamer + a full ffmpeg set (libavcodec/x264/x265/dav1d/aom/...), `libOpenCL.1` |
| `sik` + Gcenx `lib/` | PASS | PASS | **FAIL** `instance lacks VK_KHR_surface` | PASS | From the provider: `libinotify.0` (`wineserver`, `winedevice.exe`), `libfreetype.6` + png/bz2/brotli/zlib, `libgnutls.30` stack, `libSDL2-2.0.0`, `libvulkan.1.4.350` (loader), `libMacportsLegacySupport`. **No MoltenVK** and no GStreamer were loaded |

- No `Library not loaded`, `failed to load` or `not compiled in` lines appeared in any lane's Wine output.
- **Why `sik` Vulkan fails, and the fix.** The Gcenx Vulkan loader finds its ICD manifest at `<its tree>/share/vulkan/icd.d/MoltenVK_icd.json` (`"library_path": "../../../lib/libMoltenVK.dylib"`). Used as a provider from outside that tree, it finds no driver. Setting `VK_DRIVER_FILES` fixes it, and also lets us pick the MoltenVK build [M]:

  ```sh
  wrun sik <pfx> VK_DRIVER_FILES="$UPS/share/vulkan/icd.d/MoltenVK_icd.json" -- WINE vktri.exe --width 320 --height 180 --frames 60
  #  -> vk_driver_name=MoltenVK, "MoltenVK version 1.4.0", fps=127.4, PASS vulkan
  wrun sik <pfx> VK_DRIVER_FILES="$DEV/renderers/moltenvk-1.4.2/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json" -- WINE vktri.exe ...
  #  -> "MoltenVK version 1.4.2", fps=137.5, PASS vulkan
  ```
- **`sik` has no working GStreamer path** with this provider: its `winegstreamer.so` has no non-system link and the provider's GStreamer.framework was never mapped (no `libgst*` appears for `sik`, while `ups`/`cxg` map it during wineboot). Media Foundation / quartz video playback on `sik` is therefore unverified and likely absent [I]; needs a test with a game intro video.

### Q1 verdict

- **`ups` (Gcenx wine-devel 11.21): self-contained.** Runs under `env -i` with no `DYLD_*`; every dependency resolves inside its own tree.
- **`cxg` (winecx-gptk 4.8.1): self-contained** (but `minos 26.0`, see INVENTORY).
- **`sik` (Sikarugir 11.0_1): not self-contained.** It needs (a) `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib` (the dappermint `lib/` does not work: no `libinotify`), (b) `SikarugirAppWine11=1` or it `_exit(1)`s at startup, and (c) `VK_DRIVER_FILES=<a MoltenVK ICD json>` for Vulkan (and so for DXVK and vkd3d). With those three it passes hello64/hello32/vktri/d3d9tri32.
- **Unverified:** GStreamer/media on `sik`; ODBC (`libodbc` exists in no lane); whether the Gcenx provider's ABI matches what Sikarugir was built against for code paths not exercised here (printing via `libcups`, `winscard`, `opencl`). The provider set actually used is small (inotify, freetype+png+bz2+brotli+zlib, gnutls stack, SDL2, vulkan loader, MacportsLegacySupport), so a trimmed, pinned "sik-deps" directory is feasible.

---

## Q2. Timings: cold `wineboot -i`, warm `wineboot -i`, `cmd /c echo` latency

Script: `spikes/runtime/q2-timings.sh <lane>` (+ `prep-clones.sh`), follow-up `q2-aotkey.sh`. Every boot is a fresh prefix: `wrun <lane> <pfx> -- WINE wineboot -i`, then `wrun ... -- WINESERVER -w` ("settle"). A background loop counts live `oahd-helper` processes (Rosetta's AOT translator) every 0.25 s.

- **Cold** = Rosetta AOT cache miss. Forced by booting from an APFS clone of the runtime in which every Mach-O was re-signed ad hoc with a new identifier (new bytes). For `sik` its Gcenx provider was cloned and re-signed too.
- **Warm** = the pinned runtime, already translated.
- **Settle** includes wineserver's default 3 s linger after the last client exits (3.0 s measured when nothing else ran), so "prefix fully settled" is about wineboot + 4–4.6 s.

### Numbers (seconds) [M]

Columns marked *(1st attempt)* come from the pre-crash run (`results/q2-<lane>.tsv`, 18:55–19:07, other spike agents running in parallel). Columns marked *(this run)* were measured after the reboot.

| Lane | Cold wineboot (re-signed clone) *(1st attempt)* | Same clone, 2nd boot *(1st attempt)* | Warm wineboot, 3 runs *(1st attempt)* | Warm, this run | Settle | Prefix size |
|---|---|---|---|---|---|---|
| `sik` | **17.0** (oahd busy 3.5 s) | 6.0 | 6.52 / 6.08 / 6.28 (median **6.3**) | — | 7.6 | 308 MB |
| `cxg` | **48.5** (oahd busy 24.5 s) | 8.8 | 9.40 / 11.95 / 8.75 (median **9.4**) | — | 7.0 | 562 MB |
| `ups` | **22.0** (oahd busy 7.8 s) | 7.7 | 20.87* / 7.22 / 6.44 (median **7.2**) | 7.15 | 7.6 | 334 MB |

\* outlier with no `oahd-helper` activity; probably contention from the parallel agents.

- Disabling wine-mono/gecko (`WINEDLLOVERRIDES=mscoree,mshtml=`) saves only ~1 s and 5–7 MB: mono is used in place from the runtime's `share/wine/mono`, not copied into the prefix. Prefix size is dominated by the real builtin PE DLLs Wine copies into `system32`/`syswow64`.

### `cmd /c echo ok` latency *(1st attempt, `results/q2-<lane>-echo.tsv`)* [M]

`wrun <lane> <pfx> -- WINE cmd /c echo ok` in an initialized prefix; output was `ok` every time.

| Lane | wineserver not running (5 runs: starts server + services) | persistent wineserver (`wineserver -p`, 1 warm-up, 10 runs) |
|---|---|---|
| `sik` | 1.43–1.53, median **1.46** | 0.34–0.41, median **0.35** |
| `cxg` | 2.00–2.06, median **2.05** | 0.50–0.52, median **0.51** |
| `ups` | 1.40–1.49, median **1.42** | 0.30–0.39, median **0.33** |

### The Rosetta AOT cache is keyed by path (this run) [M]

`q2-aotkey.sh ups pinned hardlink clone hardlink` → `results/q2-aotkey.tsv`, plus the first boots of `q1-dyn.sh` (each from a brand-new clone):

| Runtime root used for the boot | wineboot -i | oahd-helper busy |
|---|---|---|
| `ups` pinned path (warm) | 7.15 | 0 s |
| `ups` **hard-link tree** (`pax -rw -l`: same inodes, new path; inode equality checked) | 15.05, 15.30 | 6.0 s, 6.75 s |
| `ups` fresh APFS clone (`cp -c -R`) | 20.62; 20.15 and 18.82 (q1-dyn) | 7.5 s |
| `cxg` fresh APFS clone | 35.7 (q1-dyn); 48.1 *(1st attempt)* | 25 s *(1st attempt)* |
| `sik` fresh clone of engine + provider | 15.4 (q1-dyn) | — |

- Identical bytes and even identical inodes at a new path are translated again, so **the cache key includes the path**. A second boot from the same new path is warm again (the "2nd boot" column above).
- **Consequence:** any relocated runtime pays the AOT cost once per path. That covers a runtime APFS-cloned into an exported `.app`, the user moving that `.app` (for example from `~/Downloads` to `/Applications`), and an updated runtime install. Expect about +8–14 s (`ups`, `sik`) to +27–40 s (`cxg`) on the first `wineboot`, plus more for any game-specific unix modules on first launch [I].

### Q2 verdict

- **Warm first boot of a new prefix:** ~6.3 s (`sik`), ~7.2 s (`ups`), ~9.4 s (`cxg`) of `wineboot -i`, plus ~4 s of background settling.
- **Cold (first run of a runtime at a given path):** 17 s (`sik`), 22 s (`ups`), 36–48 s (`cxg`).
- **Trivial command:** ~1.4–2.0 s when it has to start wineserver, ~0.3–0.5 s against a running wineserver. `sik` and `ups` are close; `cxg` is consistently ~40% slower.
- **Unverified:** timings under msync (all Q2 runs had `WINEMSYNC` unset); first-launch AOT cost of a real game; whether macOS ever evicts AOT entries (`/var/db/oah`) for runtimes that have not been used for a while.

---

## Q3. New WoW64: hello32, hello64 and 32-bit d3d9tri in a 64-bit prefix

Script: `spikes/runtime/q3-wow64.sh` → `results/q3-wow64.tsv`, `results/q3-<lane>.log`. Fresh prefix `$DEV/prefixes/rt/t-<lane>` per lane (kept as the Q6 template), pinned runtime, `WINEARCH` unset (64-bit default). Apps ran with `WINEDEBUG=err+all,fixme-all`, a 60 s hard timeout, and d3d9tri32 windowed at 320x180 for 120 frames.

- **All three runtimes are new-WoW64-only by construction** [S]: each `lib/wine/` has `i386-windows`, `x86_64-windows` and `x86_64-unix` only, with no `i386-unix`. 32-bit PE code runs in a 64-bit unix process through `wow64.dll`.
- **Each prefix is `#arch=win64`**, with `syswow64` holding 845–858 files and `system32` 787–802 [M].

| Lane | wineboot -i (s) | hello64 | hello32 | d3d9tri32 (windowed, wined3d-GL) |
|---|---|---|---|---|
| `ups` 11.21 | 11.5 | PASS, `pointer_size=8 wow64=0`, 1.27 s* | PASS, `pointer_size=4 wow64=1 process_machine=x86 native_machine=x86_64`, 0.40 s | PASS, adapter "NVIDIA GeForce 6800" (wined3d's GL fallback name), first frame 2.9 ms, 104.9 fps, 3.8 s |
| `cxg` 11.19 | 9.5 | PASS, same keys, 1.72 s* | PASS, same keys, 0.44 s | PASS, adapter "NVIDIA GeForce 8800 GTX" (CX's wined3d reports a newer GPU), first frame 4.0 ms, 111.5 fps, 3.4 s |
| `sik` 11.0 | 5.7 | PASS, same keys, 1.15 s* | PASS, same keys, 0.26 s | PASS, adapter "NVIDIA GeForce 6800", first frame 3.1 ms, 91.8 fps, 3.0 s |

\* includes starting wineserver; the next app reuses it.

- The same three apps also passed in a second, independent set of fresh prefixes on freshly cloned runtimes (Q1, `results/q1d-summary.txt`), with `vktri.exe` x64 on top (PASS on `ups` and `cxg`, and on `sik` once `VK_DRIVER_FILES` is set).
- **Q3 verdict:** new WoW64 works on all three lanes for 32-bit console and 32-bit D3D9 (wined3d) programs in a single 64-bit prefix. No `WINEARCH=win32` prefixes are needed or possible. **Caveat found later (Q6):** on `ups`, 32-bit wined3d programs crash intermittently (12 of 26 runs across the spike: page fault at `7BF41239`, or rc=5). The two Q3 runs above happened to pass. The CX lanes were 12/12 clean on repeat.
- **Unverified:** 32-bit programs that use Vulkan, DXVK or DXMT (the graphics spike covers those; its results show `vktri32` failing on MoltenVK 1.4.0 and passing on 1.4.2); 32-bit programs that need more than 2 GB (large-address-aware) or do heavy thunking (audio, input) under new WoW64; performance of WoW64 thunks versus 64-bit.

---

## Q4. Renderer overlays without mutating the runtime

Script: `spikes/runtime/q4-overlay.sh <lane> [mechanisms]` → `results/q4-overlay.tsv`, `results/q4-<lane>-<mech>-<app>.out`, `results/q4-integrity.txt`, `results/q4-d9vk.tsv`.

### What the loaders do [S]

- **All three `ntdll.so` contain the stock message `%s found in WINEDLLPATH but not a builtin, ignoring`.** Anything found through a DLL *path* must carry Wine's builtin signature (`"Wine builtin DLL"` at file offset 0x40).
- **`WINEDLLPATH_PREPEND` exists in no lane** (`strings` over all three `ntdll.so`).
- **`ups` and `cxg` know only `WINEDLLPATH`.** Stock Wine `set_dll_path()` puts the runtime's own `lib/wine` first, then the `WINEDLLPATH` entries, so `WINEDLLPATH` can only *add* DLLs the runtime lacks. It can never shadow `d3d11`, `dxgi`, `d3d9`, ...
- **`sik` (CrossOver-derived) has five more variables:** `WINEDLLPATH_D3DMETAL`, `WINEDLLPATH_CNCD`, `WINEDLLPATH_D9VK`, `WINEDLLPATH_DXVK` and `WINEDLLPATH_DXMT`. Disassembly of its `set_dll_path` (`otool -tV ntdll.so`, around `0x1da4b`–`0x1df15`) shows the order in which `dll_paths[]` is filled:
  1. `WINEDLLPATH_D3DMETAL` entries, skipped when the process is a launcher (function at `0x21260` checks argv[1] for `Battle.net.exe`, `steamwebhelper.exe`, `EpicGamesLauncher.exe`, `EADesktop.exe`, `GalaxyClient.exe`, `UbisoftConnect.exe`, `gameoverlayui*.exe`, Rockstar/EOS helpers, ...);
  2. `WINEDLLPATH_CNCD` entries;
  3. `WINEDLLPATH_D9VK` entries, with the same launcher skip;
  4. `WINEDLLPATH_DXVK` entries, with the launcher skip and a `D2R.exe` special case driven by `SIKARUGIR_D2R_FORCE_VKD3D`;
  5. `WINEDLLPATH_DXMT` entries (`D2R.exe` special case);
  6. **then** the runtime's own `lib/wine` (`dll_dir`);
  7. then plain `WINEDLLPATH`.

  So on `sik` these five variables are true **prepend overlays**, and the launcher skip means a Steam/Epic CEF helper automatically stays on wined3d while the game gets DXVK or D3DMetal.

### Test

- **Renderer:** DXVK-macOS 1.10.3 (`d3d11`, `dxgi`, `d3d10core`). **Apps:** `d3d11tri.exe` and `d3d11tri32.exe`, windowed 320x180, 60 frames, 60 s hard timeout.
- **Each mechanism runs in a fresh APFS clone** of the lane's Q3 template prefix, deleted afterwards.
- **Env:** `DXVK_LOG_LEVEL=info DXVK_LOG_PATH=<per-run dir> VK_DRIVER_FILES=<MoltenVK 1.4.2 ICD>` (`cxg` ignores the last; it loads `libMoltenVK` directly).
- **Proof that DXVK loaded:** `d3d11tri_d3d11.log` and `d3d11tri_dxgi.log` appear in `DXVK_LOG_PATH`, plus `PASS d3d11` at `feature_level=11_0`. wined3d instead fails at FL 9_3 (`CreateVertexShader(vs_4_0_level_9_3) failed hr=0x80070057`).
- **Overlay dirs** (`$DEV/spike-runtime/overlays/`, never inside a runtime):
  - `dxvkm-1.10.3-builtin/{x86_64,i386}-windows/` = the official `repack-builtin` `d3d11`/`d3d10core` plus the 20230507 `dxgi.dll` with the builtin signature written into a copy. Upstream ships no builtin `dxgi`; `e_lfanew` is 0x80, so offset 0x40 is inside the DOS stub.
  - For the prefix methods, the native (unmarked) 20230507 `x64`/`x32` DLLs are used.
- **Integrity:** before/after each lane, `find <runtime> | wc -l` and `find <runtime> -newer <stamp>`. Result: **0 files changed in all three runtimes** (`ups` 6185/6185, `sik` 5229/5229, `cxg` 5943/5943).

| Mechanism | `ups` x64 / x86 | `cxg` x64 / x86 | `sik` x64 / x86 |
|---|---|---|---|
| none (baseline) | wined3d FL 9_3 FAIL / crash† | wined3d FAIL / FAIL | wined3d FAIL / FAIL |
| `WINEDLLPATH=<builtin overlay>` | not loaded / not loaded | not loaded / not loaded | not loaded / not loaded |
| `WINEDLLPATH_PREPEND=<builtin overlay>` | not loaded / crash† | not loaded / not loaded | not loaded / not loaded |
| `WINEDLLPATH_DXVK=<builtin overlay>` (CX variable) | ignored / hang† | ignored / ignored | **DXVK loaded, PASS 11_0 / PASS 11_0** |
| **symlinks** in `system32`+`syswow64` → pinned native DLLs, `WINEDLLOVERRIDES=d3d11,dxgi,d3d10core=n,b` | **PASS 11_0 / PASS 11_0** | **PASS / PASS** | **PASS / PASS** |
| same symlinks, **no override** | not loaded / crash† | not loaded / not loaded | not loaded / not loaded |
| APFS **clones** (`cp -c`) in `system32`+`syswow64`, `n,b` | **PASS / PASS** | **PASS / PASS** | **PASS / PASS** |
| *builtin-marked* copies in `system32`+`syswow64`, `n,b` | not loaded (Wine loads its own builtin instead) | not loaded | not loaded |
| `WINEDLLPATH_DXMT=$DEV/renderers/dxmt-0.80/v0.80` (DXMT builtin tarball as-is, `WINEMSYNC=1`) | n/a (no `macdrv_functions`) | ignored | **DXMT loaded: PASS, FL 11_1, `adapter_device_id=0x0000`, 19169 MB "dedicated", 166 fps, no DXVK logs** |
| `WINEDLLPATH=<dxmt-0.80>` | n/a | ignored (runtime builtins win) | not loaded (the runtime's 28 KB `winemetal.dll` stub and Wine's `d3d11` win) |
| `WINEDLLPATH_D9VK=<builtin-marked DXVK d3d9>` (`results/q4-d9vk.tsv`) | — | — | **DXVK d3d9 loaded** (`d3d9tri[32]_d3d9.log` written); `CreateDevice` then fails `0x8876086a` on MoltenVK, a renderer problem (see the graphics spike), not an overlay problem |

† `ups` 32-bit **wined3d** runs crashed or hung in 4 of 6 runs while initialising D3D11 with `VK_DRIVER_FILES` pointing at MoltenVK 1.4.2. One was a page fault at `7BF41239` followed by **WineDbg attaching and hanging the process until the 60 s alarm**; another was `err:seh:NtRaiseException Exception frame is not in stack limits` (rc=5). These happened in the baseline, unrelated to any overlay; DXVK was not involved (no logs). Q6 later reproduced the same fault **without** `VK_DRIVER_FILES`, so it is a `ups` 32-bit wined3d bug, not a MoltenVK-version effect (Q6 has the repeat counts). Lesson for the product: disable WineDbg (`winedbg.exe=d` or AeDebug) and wrap every game in a watchdog, or a crash looks like a hang.

### Q4 verdict

- **Neither `WINEDLLPATH` nor `WINEDLLPATH_PREPEND` can overlay a renderer on any lane.** The first is appended after the runtime's builtins; the second does not exist.
- **`sik`: true pinned directory overlays work.** `WINEDLLPATH_DXVK`, `WINEDLLPATH_DXMT`, `WINEDLLPATH_D9VK` (and, untested, `WINEDLLPATH_D3DMETAL` and `WINEDLLPATH_CNCD`) point at a read-only `{x86_64,i386}-windows[/x86_64-unix]` tree. They change neither the runtime nor the prefix, and they include the unix half (`winemetal.so` is found next to the PE in the overlay). Requirement: every DLL in the overlay must be **builtin-marked**. DXMT's `-builtin` tarball is; DXVK-macOS ships builtin `d3d11`/`d3d10core` only, so `dxgi`/`d3d9` must be marked by us at import time: a 17-byte write at offset 0x40 into our own copy, hashed and recorded.
- **`ups` and `cxg`: the only working mechanism is per-prefix placement plus overrides.** Put **native** (unmarked) DLLs into `system32`/`syswow64` as symlinks into the pinned renderer store (or APFS clones), set `WINEDLLOVERRIDES=<dlls>=n,b`, and move Wine's originals aside so the overlay can be reverted. The override is required; builtin-marked files placed there are silently replaced by the runtime's builtin. Symlinks and clones behaved identically.
- **Unverified:** `WINEDLLPATH_D3DMETAL` (no GPTK import yet) and `WINEDLLPATH_CNCD` (no DirectDraw test app); whether `wineboot -u` (runtime upgrade) restores Wine's own DLLs over our `system32` symlinks; behaviour when two CX variables provide the same DLL (by the code order, D3DMETAL > CNCD > D9VK > DXVK > DXMT).

---

## Q5. msync / esync availability and evidence

Script: `spikes/runtime/q5-sync.sh` → `results/q5-sync.tsv`, `results/q5-<lane>-<mode>-server.log`. Benchmark: `spikes/runtime/synctest/synctest.c`, built with Homebrew mingw-w64 as `$DEV/spike-runtime/bin/synctest{,32}.exe` (`x86_64-w64-mingw32-gcc -O2 -static`, and the same with `i686-`).

**Method.** For each lane and mode, in a fresh APFS clone of the lane's template prefix:

1. Start that prefix's wineserver by hand in the foreground with the mode's env (`wrun <lane> <pfx> [WINEMSYNC=1] [WINEESYNC=1] -- WINESERVER -f -p5`), with stderr going to a log.
2. Run `synctest.exe --iters 20000` and `synctest32.exe` with the same env. The benchmark measures:
   - cross-thread ping-pong over two auto-reset events;
   - `WaitForSingleObject` on a signaled event;
   - `ResetEvent`+`SetEvent`;
   - `WaitForMultipleObjects` (any);
   - semaphore release+wait;
   - mutex wait+release.
3. In msync mode, also run one client *without* `WINEMSYNC` against the msync server.

### Static [S]

- `WINEMSYNC`, `msync_init`, `msync_wait_objs` and the shm name `wine-%lx-msync` appear in the `ntdll.so` of `sik` and `cxg`, and not in `ups`. Their `wineserver` binaries contain `msync: bootstrapped mach port on %s.`, `WINEMSYNC_QLIMIT`, `bootstrap_register2` and `mach_port_allocate`. `cxg` also has `WINEMSYNC_SPINS`.
- **`WINEESYNC` and any `esync` code are absent from all three lanes**, in both `ntdll.so` and `wineserver`.

### Results, µs per operation, x64 / x86 (WoW64) [M]

| Lane | Mode | ping-pong | wait (signaled) | reset+set | WFMO | sem | mutex | Server says |
|---|---|---|---|---|---|---|---|---|
| `sik` | none | 21.35 / 21.40 | 9.03 / 9.29 | 17.96 / 18.60 | 9.13 | 18.10 | 18.22 | — |
| `sik` | `WINEMSYNC=1` | **7.68 / 8.00** | **0.070 / 0.093** | **0.58 / 0.61** | 0.095 | 0.63 | 0.60 | `msync: bootstrapped mach port on wine-305affa-msync.` / `msync: up and running.` |
| `sik` | `WINEESYNC=1` | 21.47 / 22.05 | 9.25 / 9.49 | 17.65 | 8.50 | 17.19 | 18.25 | — (no effect) |
| `sik` | both | 6.87 / 6.94 | 0.073 / 0.093 | 0.55 | 0.089 | 0.60 | 0.61 | msync up |
| `cxg` | none | 20.88 / 21.64 | 9.01 / 8.92 | 17.00 | 9.33 | 19.19 | 18.88 | — |
| `cxg` | `WINEMSYNC=1` | **8.40 / 7.95** | **0.211 / 0.252** | **0.38 / 0.44** | 0.237 | 0.42 | 0.41 | `msync: bootstrapped mach port on wine-305d1e1-msync.` / `msync: up and running.` |
| `cxg` | `WINEESYNC=1` | 21.47 / 21.81 | 9.45 / 9.53 | 17.42 | 9.42 | 18.24 | 18.72 | — (no effect) |
| `ups` | none / msync / esync / both | 20.2–22.5 in every mode | 9.4–9.9 | 17.2–22.5 | 9.4–11.0 | 18.4–20.2 | 18.1–20.2 | nothing (no effect) |

- **Mismatch rule.** A client started *without* `WINEMSYNC` against a msync wineserver exits rc=1 with no output under `WINEDEBUG=-all`. With `WINEDEBUG=err+all` it prints `err:sync:msync_init Server is running with WINEMSYNC but this process is not, please enable WINEMSYNC or restart wineserver.` on both `sik` and `cxg`. On `ups` the variable is simply ignored.

### Q5 verdict

- **msync is available and active on `sik` and `cxg`** when `WINEMSYNC=1` is set for the wineserver *and* every client. The evidence is the server banner, plus uncontended waits that are ~100x (`sik`) / ~40x (`cxg`) cheaper and wake-ups ~2.7x faster. `sik`'s fast path (0.07 µs) beats `cxg`'s (0.21 µs); `cxg`'s set/reset is slightly cheaper.
- **esync does not exist on any lane.** `WINEESYNC=1` is a no-op; keep setting it only because D3DMetal reads it (doc 01: "D3DM detects ESYNC").
- **`ups` has neither**, so its sync mode is "server". Every wait is a ~9–20 µs wineserver round trip under Rosetta.
- **The sync mode is a per-prefix (per-wineserver) property:** every process in the prefix must agree, or it dies with rc=1. That includes the shared Steam prefix and the games launched into it.
- **Unverified:** the frame-time gain in real games (doc 01 open question 7); `WINEMSYNC_QLIMIT`/`WINEMSYNC_SPINS` tuning; msync behaviour across a sleep/wake cycle.

---

## Q6. Prefix templates: APFS clone vs fresh wineboot

Script: `spikes/runtime/q6-template.sh` → `results/q6-template.tsv`. Template = the lane's Q3 prefix `rt/t-<lane>` (fresh `wineboot -i`, settled, plus three test apps run in it; wineserver stopped before cloning).

### Clone cost [M]

| Lane | Template (logical size, entries) | `cp -c -R template clone` (3 runs) | Fresh prefix instead (Q2/Q3, warm) |
|---|---|---|---|
| `ups` | 334 MB, 2043 | **0.264 / 0.248 / 0.264 s** | `wineboot -i` 7.2–11.5 s + ~4 s settle |
| `cxg` | 562 MB, 2049 | **0.267 / 0.264 / 0.278 s** | 9.4–9.5 s + ~4 s |
| `sik` | 308 MB, 2035 | **0.275 / 0.272 / 0.274 s** | 5.7–6.3 s + ~4 s |

- A clone is **~40–60x faster** than a fresh warm boot, and **~60–180x faster** than a cold one. It shares all blocks with the template until something writes; per-game disk cost starts near zero. That is standard APFS clone semantics; I did not measure physical usage here [I].

### Does the clone work? [M]

| Check | `ups` | `cxg` | `sik` |
|---|---|---|---|
| First `cmd /c echo clone-ok` in the clone (includes wineserver start) | 1.44 s, ok | 1.98 s, ok | 1.38 s, ok |
| `.update-timestamp` after first run | unchanged (no `wineboot --update`) | unchanged | unchanged |
| hello64 / hello32 | PASS / PASS | PASS / PASS | PASS / PASS |
| d3d9tri32 (windowed) | **hung** (crash, see below) | PASS | PASS |
| wineserver | separate: server dir `server-<dev>-<inode>` differs from the template's (`...-3033784` vs `...-3061c82`) | separate | separate |

- That first command costs the same as `cmd /c echo` with a cold server in a normally booted prefix (Q2: 1.42 / 2.05 / 1.46 s). So a clone is immediately "warm": it does no extra first-run work.

### Per-prefix paths: what must be fixed [S/M]

Inspection of `system.reg`, `user.reg`, `userdef.reg`, `dosdevices/` and every symlink under `drive_c/`:

1. **No value names the prefix's own path.** Cloning to any other location needs no fixup.
2. **Registry values naming the runtime's absolute path:** 10 in `ups`/`cxg`, 16 in `sik`. They cover the fonts key (`marlett.ttf`, `symbol.ttf`, and `msyh.ttf` on `sik`, as `Z:\Users\...\runtimes\<lane>\share\wine\fonts\...`) and the wine-mono installer's `InstallSource`/`LastUsedSource` (`...\share\wine\mono\wine-mono-*\support\`). These go stale when the runtime moves, as it does when an export embeds a cloned runtime.
3. **`drive_c/users/<user>/{Desktop,Documents,Downloads,Music,Pictures,Videos}` are absolute symlinks** into `/Users/<user>/...`. They are correct for the same macOS user, but wrong for another account. They are also a privacy surface: a game can write straight into `~/Documents`.
4. `dosdevices/c:` → `../drive_c` (relative); `z:` → `/` (absolute, generic).
5. `.update-timestamp` holds the runtime's `share/wine/wine.inf` mtime (1793450195). **`cp -c -R` preserves mtimes**, so a cloned runtime does not trigger `wineboot --update`. A different runtime version still triggers Wine's normal prefix upgrade.

**Relocated-runtime test.** The same clone was run with the runtime replaced by a different (warm) copy at another path: Q1's `q1clones/<lane>-*`, and for `sik` its provider copy too.
- **Without fixup:** hello64 PASS on all lanes, with the stale values still present. Wine loads its own fonts from the runtime's data dir regardless, so stale values are a latent bug for apps that read the Fonts key, not a crash [I].
- **Fixup**, with wineserver down: `perl -pi -e 's/\QZ:\\<old runtime>\E/Z:\\<new runtime>/g' system.reg user.reg userdef.reg`, with backslashes doubled as stored in the `.reg` files.
- **After fixup:** 0 old-path values left, 10/10/16 new-path values; hello32 PASS on all three lanes. The rewritten values **persisted** after wineserver exit, when Wine re-saves the hives, and `.update-timestamp` stayed unchanged.

### `ups` 32-bit instability found while validating clones [M]

The `ups` clone's d3d9tri32 hung, so I repeated it (`results/q6-ups-d3d9tri32-repeat.tsv`, `results/q6-cx-d3d9tri32-repeat.tsv`):

| Prefix | d3d9tri32 runs | Crashes |
|---|---|---|
| `ups` template `t-ups` | 8 (4 default, 4 with `winedbg.exe=d`) | 3: 2x `Unhandled page fault on read access to 00002DC1 at address 7BF41239` + WineDbg attach, i.e. a hang until the 45 s alarm; 1x rc=5 |
| `ups` fresh clone | 8 | 4 (2 page-fault hangs, 2 rc=5) |
| `sik` template | 6 | 0 |
| `cxg` template | 6 | 0 |

- **The crash is not clone-related.** The template and the clone fail at the same rate, and Q4 saw the identical fault address in `ups` 32-bit d3d11tri32 (wined3d) runs.
- Across all `ups` 32-bit wined3d runs in this spike, **12 of 26 crashed** (7/16 here, 5/10 in Q1/Q3/Q4/Q6). DXVK 32-bit runs on `ups` were 2/2 clean, as were all CX-lane 32-bit runs.
- **With `WINEDLLOVERRIDES=...;winedbg.exe=d` a crash exits in ~3.2 s (rc=5) instead of hanging.**

### Q6 verdict

- **Template prefixes work.** Make one settled template per (lane, runtime version), clone it with `cp -c -R` (≈0.27 s) for every new game prefix, and run it straight away: no `wineboot`, no update pass, its own wineserver.
- **Fixups:** none for a new location with the same user and same runtime. When the runtime path changes (export, runtime relocation), rewrite the 10–16 `Z:\<runtime>\` registry values. When the user changes, rebuild or re-point the `drive_c/users/<user>` symlinks; better still, create them as real directories, a privacy decision for the product.
- **Unverified:** a template used by a different macOS user (username in `drive_c/users/<name>` and in `user.reg` shell-folder values); upgrading a cloned prefix to a newer runtime (`wineboot -u`) and whether that resets renderer symlinks; physical disk usage of many clones after games write to them.

---

## Recommendation

**Runtime**

- **CX primary: Sikarugir `WS12WineSikarugir11.0_1`.** It has the fastest boot (6.3 s warm / 17 s cold), the fastest msync fast path, the CrossOver prepend-overlay variables, and clean 32-bit behaviour. Launch it with:
  - `DYLD_FALLBACK_LIBRARY_PATH=<sik-deps>:/usr/lib`, where `sik-deps` is a pinned, hashed directory derived from the Gcenx 11.21 `lib/` (`libinotify.0`, freetype + png/bz2/brotli/zlib, the gnutls stack, `libSDL2-2.0.0`, the Vulkan loader, `libMacportsLegacySupport`, plus MoltenVK 1.4.2 and its ICD json);
  - `SikarugirAppWine11=1`;
  - `VK_DRIVER_FILES=<MoltenVK ICD>`;
  - `WINEMSYNC=1` (+ `WINEESYNC=1` only for D3DMetal).

  It still ships only if its corresponding source is found (research blocker, unchanged).
- **CX fallback: dappermint `winecx-gptk` 4.8.1.** Self-contained, and msync works. But it needs macOS 26 (`minos 26.0`), is ~40% slower to boot and to run trivial commands, makes 562 MB prefixes, has no prepend overlay variables, and has no licence file.
- **Upstream lane: Gcenx `wine-devel-11.21`.** Self-contained, no msync. Use it for bisecting, for non-Steam titles whose renderer is DXVK, and as the source of `sik-deps`. **Do not route 32-bit wined3d titles to it** until the `7BF41239` crash is understood.

**Prefixes**

- One settled template per (lane, runtime build), created right after the runtime is installed. That one cold `wineboot` also pre-warms Rosetta for the runtime's final path.
- Every game prefix is a `cp -c -R` clone of its template (≈0.27 s).
- Record in `wintomac-prefix.toml`: lane, runtime build hash, template id, sync mode, overlay manifest.

**Overlays**

- **CX lane:** `WINEDLLPATH_{DXVK,DXMT,D9VK,D3DMETAL,CNCD}` pointing at read-only, builtin-marked renderer trees. No mutation of runtime or prefix, and renderers switch per launch through env alone.
- **`ups`/`cxg`, and any renderer whose DLL names the CX variables do not cover:** symlinks from `system32`/`syswow64` into the pinned store of *native* DLLs, plus `WINEDLLOVERRIDES=<dlls>=n,b`, with Wine's originals moved aside and a manifest for revert.
- **`WINEDLLPATH`** is only for adding DLLs a runtime lacks.

## Implications for the architecture

1. **The RuntimeProvider seam needs per-lane launch facts, not just a path:**
   - `required_env`: for `sik`, the deps dir, `SikarugirAppWine11=1` and `VK_DRIVER_FILES`;
   - `capabilities`: msync, CX prepend vars, `macdrv_functions` (DXMT/D3DMetal), self-contained, `min_macos`;
   - an optional **deps artifact**: `sik-deps` is a second pinned download with its own hash and its own LGPL/FTL/zlib source obligations.
2. **The Rosetta AOT cache is path-keyed** (same bytes or even same inode at a new path = re-translation).
   - Install runtimes at stable, content-addressed paths (`runtimes/<lane>-<sha>/`) and never move them.
   - Pre-warm right after install; the template boot does this.
   - **Standalone exports** that embed a cloned runtime pay a one-time +8–14 s (`sik`/`ups`) to +27–40 s (`cxg`) on first launch, and pay again if the user moves the `.app`. The export flow should finish with a "prepare" run from the bundle's final location and show first-launch progress. Linked exports avoid the cost by pointing at the stable shared runtime.
   - The wintomac app itself (arm64) is unaffected by where the user drags it, as long as runtimes live in `~/Library/Application Support`, never inside `wintomac.app`.
3. **Prefix creation is a clone, not a boot.**
   - "Add game" can be instant. Templates are versioned with the runtime build; a runtime upgrade means a new template plus Wine's `wineboot -u` for existing prefixes.
   - Exports must rewrite the 10–16 `Z:\<runtime>\` registry values when the runtime path changes.
   - Another macOS user needs the `drive_c/users/<user>` links rebuilt. Consider real directories instead of links into `~/Documents` etc., for privacy.
4. **Sync mode is a prefix-wide invariant.** Every process launched into a prefix (games, the shared Steam client, winetricks, regedit, our helpers) must use the same `WINEMSYNC` value, or it exits rc=1. Store it in the prefix TOML and have one launcher function build all env. On the shared Steam prefix, msync on/off is a single choice for every Steamworks game.
5. **Overlays are a trait with two strategies:** `EnvPrepend` (CX lanes, pure launch-plan env) and `PrefixLink` (symlinks + manifest, revertible).
   - The renderer store keeps a native and a builtin-marked flavour of each DLL set. We create the marked copy at import (17 bytes at offset 0x40) and hash both.
   - Per-launch renderer switching on the CX lane makes the self-healing fallback chain cheap: no prefix churn.
   - The CX launcher exclusion list already keeps Steam's CEF and other launchers' helpers on wined3d when DXVK/D3DMetal is selected globally.
6. **Crashes must exit, not hang.** A Wine crash starts WineDbg, which suspends the game until killed (seen 6 times in this spike). Disable it in templates (`winedbg.exe=d`, or AeDebug), and keep a hard watchdog on every launch, as the spike harness did (`alarm` + `wineserver -k`). The fallback chain depends on fast failures.
7. **Launch hygiene:** spawn Wine under a fully explicit environment (`env -i` model) from a neutral cwd. Nothing from the user's shell (`DYLD_*`, Homebrew `PATH`) leaks in, and dyld's fallback cannot pick up stray libraries.
8. **Lane routing:** new WoW64 is the only model on every lane (no `i386-unix`), so prefixes are always win64. Route 32-bit wined3d titles to the CX lane, or to DXVK on `ups`, until the `ups` crash is fixed.

### Still unverified after this spike

- GStreamer/media on `sik`.
- `WINEDLLPATH_D3DMETAL` (needs the user's GPTK import) and `WINEDLLPATH_CNCD`.
- A template used by another macOS user.
- `wineboot -u` over overlay symlinks.
- Real-game msync gains.
- Rosetta AOT cache eviction.
- Physical disk usage of many clones after games write to them.

### Housekeeping

- **Cleanup:**
  - Removed the half-initialized prefixes from the crashed attempt (`rt/q1-*`, `rt/diag-*`).
  - Every wineserver this spike started was stopped; the only wineserver left running belongs to the native-feel spike.
  - Kept the templates `rt/t-{ups,cxg,sik}` and the warm runtime clones in `$DEV/spike-runtime/q1clones/` (APFS clones, ~0 extra space), which `q6-template.sh` reuses.
- **Superseded script:** `q1-selfcontained.sh` (`DYLD_PRINT_LIBRARIES`), replaced by `q1-dyn.sh`.
