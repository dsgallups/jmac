# M0-R: Media Foundation and D3D8 on Sikarugir (WP-0R.2)

mfplay: FAIL
mfplay-wmv: FAIL
mfplay-gstfw: PASS
d3d8tri: PASS
d3d8tri32: PASS
d3d8tri-vs: FAIL
d3d8tri32-vsps: FAIL
regression: WP-1.7 (task 5, "R7: `mfplay` on Sikarugir; keep or drop the `cutscenes-mf-missing` routing" and "`d3d8tri` on wined3d-VK", in `wintomac canary --matrix` and `cargo xtask it -- -E 'test(canary_)'`)
design-changes: CCR-0R.2-1 (GStreamer on the Sikarugir dylib path), CCR-0R.2-2 (D3D8/D3D9 rows → wined3d-GL first), CCR-0R.2-3 (wine exit status), all in [contract-changes.md](../contract-changes.md)

- **Date:** 2026-11-01. **Host:** Apple M4 Max (Mac16,5), macOS 26.6.2 (25G83), Rosetta 2. **Team:** Quality.
- **Runtime:** Sikarugir `WS12WineSikarugir11.0_1` ("wine sikarugir 11.0 (revision 1)", `wine-11.0 (Sikarugir)`), run with the lane env of ARCHITECTURE §8.2:
  - `SikarugirAppWine11=1` and `WINEMSYNC=1`;
  - `DYLD_FALLBACK_LIBRARY_PATH=<Gcenx 11.21 lib>:/usr/lib`, set by perl just before `exec`, so it reaches wine and wineserver;
  - `VK_DRIVER_FILES=<MoltenVK 1.4.2 ICD>`;
  - `WINEDLLOVERRIDES=mscoree,mshtml=d;winemenubuilder.exe=d;winedbg.exe=d`;
  - a cleared environment otherwise.
- **D3D8 runs:** add `WINE_D3D_CONFIG=renderer=vulkan`. The `-gl` cases use `renderer=gl`.
- **The `*-gstfw` cases** differ in one thing: `<Gcenx 11.21 lib>/GStreamer.framework/Libraries` is inserted second on the dylib path.
- **Prefix:** a throwaway APFS clone (`cp -c -R`) of the Sikarugir spike prefix `$DEV/prefixes/gfx-sik`, one per case. The clone is removed after the case; the spike prefix is never written.
- **Tool:** [tools/m0r/testapps/](../../../tools/m0r/testapps/): `mfplay.c`, `d3d8tri.c`, `d3d9rb.c` (cross-check), the CC0 clips with `mkclip.sh`, `run.sh`, and the offline self-test `test.sh`.
  - **Clips:** 320×240, 30 fps, 2.0 s of solid red, green, blue and white for 0.5 s each, with a mono 48 kHz 440 Hz tone. `clip.mp4` is H.264 Main + AAC-LC (21,825 B, sha256 `6f2ec670…ba77e`). `clip.wmv` is WMV8 + WMA2 in ASF (32,807 B, sha256 `25a5c3af…8e5a`).
  - **Exes:** sha256 values are in each run's `meta.txt`.
- **Evidence runs** under `$DEV/m0r/media-d3d8/`:
  - **`r3-20261101-222217`:** all 21 cases at commit `3268b77` (rebased onto `int/m0` as `b5a9017`, with the same `tools/m0r/testapps` tree). Every table below is from this run unless marked otherwise.
  - **`r2-20261101-221720`:** the same 21 cases one run earlier, with identical verdicts.
  - **`r4-20261101-223106`, `r5-20261101-224135`:** the gated cases, with the same verdicts, re-run on the final `run.sh`. That version has the CCR-0R.3-1 lock snippet and leak detection that also covers Wine clients.
  - **`smoke2`:** the first GStreamer run on this Mac, used for the cold-start number.
  - **`diag2`, `diag3`:** vkd3d warnings and the D3D9 reference before `run.sh` logged them itself.
- **Safety:**
  - **Lock and quiet machine:** every Wine run held `$DEV/wine.lock` (the MILESTONES `wtm_lock`, with the CCR-0R.3-1 boot-time fix). Before taking the lock it waited for a machine with no Wine process, and it checked again under the lock. One early attempt (`diag3`) found another team's processes alive just after that team released the lock, and skipped the case.
  - **Deadlines:** hard deadlines via perl `alarm`: 60 s for `mfplay` (in-app watchdog 50 s), 45 s for the triangles (watchdog 30 s), 20/30 s for `wineserver -k`/`-w`.
  - **Leak check:** after every case, `wineserver -k`/`-w`, then a leak check on this clone's processes.
    - Ownership is decided by `WINEPREFIX=` in the environment (wineserver), or by a cwd or open file under the clone or under its `/tmp/.wine-501/server-<dev>-<ino>` directory.
    - Wine clients overwrite their environment area, so `ps -E` alone sees only the server. r5's snapshot found all 7 processes of a running case this way, and a fixture that only fakes a Windows `argv[0]` matched neither check.
    - Only owned processes are ever killed.
    - Result: `leaks=0` in every case of r2–r5, and `wine_procs_after=0`. In r4, the two "other" processes were another team's `sleep` fixtures with a faked Windows `argv[0]`, which the final `run.sh` no longer counts.
  - **Display:** windowed only (640×360, 60 frames, about 0.5 s on screen), one GPU case at a time. No fullscreen, so no GUI lock, and no attended check.
- **Labels:** **[M]** measured here; **[I]** inference.

---

## Answer

**R7 (Media Foundation on Sikarugir): FAIL as catalogued, PASS with a one-line dylib-path fix.**
- **As catalogued** (`<Gcenx 11.21 lib>:/usr/lib`), MF cannot open either clip [M]:
  - `MFCreateSourceReaderFromURL` and the source resolver both return `0xC00D36BB` (`MF_E_UNEXPECTED`) for the MP4 and for the WMV;
  - so a game's MF intro or cutscene would be black or skipped.
- **With the fix,** the provider's `GStreamer.framework/Libraries` added to `DYLD_FALLBACK_LIBRARY_PATH`, both MF paths pass for both containers [M]:
  - the paths are a source reader (Unity style) and a media session that resolves its own decoder topology into sample-grabber sinks (Unreal WmfMedia style);
  - the decoded content is right: 60/60 frames in the order `R15,G15,B15,W15`, 96,001 PCM samples of a 439.5 Hz tone, played in real time (1,937 ms for the 2.0 s clip).
- **The design changes** (CCR-0R.2-1):
  - add the subpath to the Sikarugir provider requirement;
  - set `caps.gstreamer` to true;
  - put a `GST_REGISTRY` under our data root (GStreamer otherwise writes to `~/.cache`);
  - pre-warm the registry in `BuildTemplate`, because the first scan costs about half a minute;
  - leave GStreamer's own MoltenVK and the Vulkan plugin out of the export `sik-deps`.
- **Routing:** once the fix lands, `cutscenes-mf-missing` → dappermint is not needed as a default. WP-1.7 confirms through the product.

**D3D8 on wined3d-Vulkan: fixed-function D3D8 draws, x64 and x86; D3D8 vertex shaders draw nothing.**
- **What draws:** `d3d8tri` and `d3d8tri32` draw their triangle through wined3d-Vulkan on MoltenVK 1.4.2, and the back-buffer readback confirms the pixels [M]. The fixed-function T&L, pre-transformed (RHW) and ps.1.1 paths all pass, at 120 fps vsync-paced.
- **What fails:** with a vs.1.1 vertex shader, the D3D8 shader form without `dcl`, every draw is dropped.
  - vkd3d-shader cannot map the undeclared inputs to a signature (`E9022`).
  - The API still returns success, so a game runs with no geometry.
- **D3D9 is affected too:** the spike's D3D9 vs_2_0 triangle, with the same readback added, fails the same way (`E2007 Unhandled instruction "m4x4"`).
- **What still works:** wined3d-GL draws every path tested.
- **The design change** (CCR-0R.2-2): the D3D8 and D3D9 rows become wined3d-GL → wined3d-Vulkan, with Vulkan per recipe, and every canary verifies pixels. Self-healing cannot see this failure.

## Results (r3)

| Case | Renderer / env | Verdict | Evidence |
|---|---|---|---|
| `mfplay` | MP4, catalogued env | **FAIL** | reader: `MFCreateSourceReaderFromURL failed hr=0xc00d36bb`; session: `source resolver failed hr=0xc00d36bb`; `reader_create_ms=11` |
| `mfplay-wmv` | WMV, catalogued env | **FAIL** | same, both modes |
| `mfplay-gstfw` | MP4 + GStreamer path, registry cold | **PASS** | both modes: `video_runs=R15,G15,B15,W15`, `audio_hz=439.5`, `audio_rms=0.0883`, `audio_frames=96001`; `reader_create_ms=1111`, `session_topology_ms=7`, `session_play_ms=1937` |
| `mfplay-gstfw-warm` | MP4 + GStreamer path, registry warm | **PASS** | same content; `reader_create_ms=126` |
| `mfplay-wmv-gstfw` | WMV + GStreamer path | **PASS** | both modes: `R15,G15,B15,W15`, 439.3 Hz, 96,256 samples; `reader_create_ms=70` |
| `d3d8tri` | VK, x64, fixed-function T&L | **PASS** | `adapter=Apple M4 Max`, `Using the Vulkan renderer`, `MoltenVK version 1.4.2`; readback `center=0x545655 corner=0x141428 ok` ×2; first frame 60 ms, avg 8.25 ms, p99 10.1 ms, 121 fps; `d3d8_builtin=1`, `caps_vs=1.1 caps_ps=1.4` |
| `d3d8tri32` | VK, x86, fixed-function T&L | **PASS** | as x64; readback ok ×2; 121 fps |
| `d3d8tri32-rhw` | VK, x86, pre-transformed | **PASS** | readback ok ×2 |
| `d3d8tri-ps` | VK, x64, ps.1.1 | **PASS** | readback ok ×2 |
| `d3d8tri-vs` | VK, x64, vs.1.1 | **FAIL** | readback `center=0x141428` (the clear colour) ×2; 60× `Failed to compile shader, ret -4`, 60× `E9022`, 61× `W7006 Input register 0/1 was used without being declared` |
| `d3d8tri-vsps`, `d3d8tri32-vsps` | VK, vs.1.1 + ps.1.1 | **FAIL** | same as `d3d8tri-vs`; the ps.1.1 shader compiles |
| `d3d8tri-gl`, `d3d8tri32-gl` | GL, fixed-function | **PASS** | `adapter=NVIDIA GeForce 6800`; readback `center=0x555555` ok; about 2,100–2,200 fps (vsync not honoured windowed) |
| `d3d8tri-vsps-gl`, `d3d8tri32-vsps-gl` | GL, vs.1.1 + ps.1.1 | **PASS** | readback ok ×2: the bytecode is valid |
| `d3d8tri-gstfw` | VK + GStreamer path | **PASS** | still `MoltenVK version 1.4.2`; readback ok |
| `d3d9rb`, `d3d9rb32` | VK, D3D9 vs_2_0/ps_2_0 | **FAIL** | readback = clear colour; 60× `E2007 Unhandled instruction "m4x4" (0xd2)` |
| `d3d9rb-ff` | VK, D3D9 fixed-function | **PASS** | readback ok |
| `d3d9rb-gl` | GL, D3D9 vs_2_0 | **PASS** | readback ok |

## Media Foundation in detail

- **Why it fails.** Sikarugir's `lib/wine/x86_64-unix/winegstreamer.so` links `@rpath/libgstvideo-1.0.0.dylib`, `libgstaudio`, `libgstbase`, `libgsttag`, `libgstreamer`, `libgobject`, `libglib` and `libintl`, with one `LC_RPATH`, `@loader_path/` [M, `otool`].
  - The Gcenx 11.21 provider keeps those libraries in `lib/GStreamer.framework/Libraries/`, not in `lib/`. The fallback path never finds them, which is why S01 Q1 saw no `libgst*` mapped on `sik`.
  - Gcenx's own `winegstreamer.so` has `@loader_path/../../GStreamer.framework/Libraries` as an rpath.
  - `winedmo.so` (the FFmpeg demuxer) needs `libavformat.61`/`libavcodec.61`/`libavutil.59` from the same directory.
- **The registrations are there.** The registry maps `.mp4` to `mfmp4srcsnk.dll` and `.wmv` to `mfasfsrcsnk.dll`, but neither source can start without these libraries.
- **What worked, once the libraries load:**
  - the media source handed out already-decoded streams: NV12 30/1 for the MP4, I420 for the WMV, and Float PCM audio;
  - the source reader's video processing converted them to RGB32;
  - the session's topology loader inserted the converters to the RGB32 and PCM16 sample grabbers without help.
- **Cold-start cost** [M], measured in `MFCreateSourceReaderFromURL` (the GStreamer registry scan happens there):

  | State | Time |
  |---|---|
  | Registry cold and Rosetta AOT cold: the first GStreamer run ever on this Mac (`smoke2`) | the case took 40.8 s instead of 4.3–4.5 s, so about 36 s extra |
  | Registry cold, Rosetta warm (`mfplay-gstfw`, five runs r1–r5) | 1.10–1.30 s |
  | Warm (`-warm`, WMV) | 0.07–0.14 s |

  - The cold scan also loaded GStreamer's bundled `libMoltenVK.dylib` 1.2.9 into the Wine process: `[mvk-info] MoltenVK version 1.2.9` appears in `mfplay-gstfw.err` only, never in the warm case.
  - wined3d-Vulkan keeps using 1.4.2 with that directory on the path (`d3d8tri-gstfw`), because the 1.4.2 ICD names its dylib by path.
- **Side effect found and undone.** GStreamer's default registry is `$HOME/.cache/gstreamer-1.0/registry.x86_64.bin`. The first run (`smoke2`) wrote 1.4 MB there, outside `$DEV`.
  - It was removed, and `run.sh` now sets `GST_REGISTRY` into the run directory.
  - The product needs the same rule (CCR-0R.2-1 item 3).
- **Smaller observations** [M], for WP-1.7's expectations:
  - The RGB32 output type reports `MF_MT_DEFAULT_STRIDE=320` for a 320-pixel row; the right value is 1280 bytes. `IMF2DBuffer::Lock2D` gives the correct pitch, and `mfplay` uses it. A game that trusts the attribute with a plain `Lock` would see skewed frames [I].
  - The ASF source reports the 30 fps WMV as 25/1, but it decodes all 60 frames.
  - Two `GStreamer-Video-CRITICAL gst_video_info_from_caps: assertion 'gst_caps_is_fixed (caps)' failed` lines per MP4 run. They do no harm here.
- **Not covered** [I]:
  - DirectShow (`quartz`) playback goes through the same `winegstreamer.so`, so it should fail and be fixed the same way. That is untested here.
  - Codecs the provider's GStreamer lacks, and Bink/other in-engine players (not MF), are out of scope.

## D3D8 (and D3D9) on wined3d-Vulkan in detail

- **What runs:**
  - Wine's builtin `d3d8.dll` (`d3d8_builtin=1`) on `wined3d.dll`, reporting `caps_vs=1.1`, `caps_ps=1.4` and hardware T&L.
  - `wined3d_dll_init Using the Vulkan renderer`, then one Vulkan instance and a device on MoltenVK 1.4.2 ("Apple M4 Max").
  - The swap chain is a 640×360 `WineMetalLayer`, with a first frame in 48–64 ms (r3) and 8.25 ms average frames, p99 ≤ 10.3 ms (vsync-paced at 120 Hz).
- **The readback** is what makes these verdicts trustworthy. The back buffer is lockable, and frames 0 and 59 are read before `Present`:
  - the centre must be the interpolated triangle colour (about `0x555555`);
  - the corner must be the clear colour;
  - a missing triangle leaves the centre at the clear colour (`0x141428`…`0x141434`).
- **The shader failure** happens inside vkd3d-shader's SM1→SPIR-V path. wined3d's Vulkan backend has no other shader path.
  - **D3D8 vs.1.1** carries no `dcl` instructions (the inputs come from the D3D8 declaration). vkd3d warns `W7006 Input register N was used without being declared`, then fails in `vsir_program_normalise_io_registers` with `E9022 Unable to resolve I/O register to a signature element` (warn channel output, `diag2` and r3).
  - **D3D9 vs_2_0** fails on the `m4x4` macro instruction (`E2007`).
  - **Common to both:** `shader_spirv_compile_shader Failed to compile shader, ret -4` and `adapter_vk_draw_primitive Failed to apply draw state` once per draw (60 of 60), plus `shader_spirv_update_float_vertex_constants Not implemented` on every Vulkan path.
  - ps.1.1 compiles, and so do the fixed-function shaders wined3d generates.
- **Real D3D8 titles.**
  - Early-2000s titles that use only fixed function render on wined3d-Vulkan.
  - Any title with vs.1.1 effects (skinning, water, terrain) loses those meshes silently [I].
  - wtm-pe cannot tell the two apart from the PE imports, so the planner cannot either.
- **Spike S02 again.** S02's `sik-d3d9-wined3dvk` PASS came from the same `d3d9tri` binary, which never checks pixels. With a readback, that binary's shader path draws nothing on this lane, so the S02 D3D9 verdict holds only for fixed function [M].
- **wined3d-GL trade-offs** [M]:
  - the adapter is reported as `NVIDIA GeForce 6800` (`0x10de`) because wined3d does not recognise Apple's GL vendor;
  - windowed vsync is not honoured (about 2,100–2,200 fps);
  - otherwise every path tested draws: D3D8 fixed-function and vs.1.1 + ps.1.1 on x64 and x86, and D3D9 vs_2_0 on x64.

## What this means for M1

| Area | Change | Owner |
|---|---|---|
| `catalog/runtimes.toml`, `wtm-model::catalog` | Sikarugir provider gets `GStreamer.framework/Libraries` as a second subpath; `caps.gstreamer = true` | Core + Runtime (WP-1.2), CCR-0R.2-1 |
| `PrefixEnv` | `GST_REGISTRY=<data>/cache/gstreamer/<runtime>-<provider-sha8>/registry.x86_64.bin` | Runtime/Supervisor, CCR-0R.2-1 |
| `BuildTemplate` | MF/GStreamer pre-warm in the template boot (about 36 s cold) | Runtime (WP-1.2), CCR-0R.2-1 |
| `cutscenes-mf-missing` | Drop as the Sikarugir default once the above lands; keep as a recipe flag | Compat/Graphics, confirmed by WP-1.7 |
| §10.2 D3D8 and D3D9 rows | wined3d-GL → wined3d-Vulkan; Vulkan only per recipe until vkd3d-shader handles SM1–3 | Core + Graphics (WP-1.3b), CCR-0R.2-2 |
| Canaries | Pixel readback in every `*tri` app; `d3d8tri --vs` and the D3D9 shader triangle as canaries that must flip before the rows do | Quality (WP-1.7), CCR-0R.2-2 |
| Outcome classification | Never trust Sikarugir `wine`'s exit status: `mfplay` returning 1 gave rc 1 in r2 and r3 and rc 0 in `smoke1`, r4, r5 and r2's WMV case | Supervisor (WP-1.5), Quality, CCR-0R.2-3 |
| Export `sik-deps` (M5) | Include GStreamer core + MF plugins; exclude `libgstvulkan` and GStreamer's MoltenVK 1.2.9 | Runtime (WP-5.3), CCR-0R.2-1 |

**Regression:** WP-1.7 moves `mfplay`, `d3d8tri` and `d3d8tri32` into `testapps/` and runs them through the product planner and supervisor on Sikarugir. The expected verdicts are:
- `mfplay` FAIL until CCR-0R.2-1 lands, then PASS;
- `d3d8tri`/`d3d8tri32` PASS on wined3d-Vulkan and on wined3d-GL;
- `d3d8tri --vs` FAIL on Vulkan and PASS on GL.

An unexpected PASS fails the matrix until `expectations.toml` is updated (WP-1.7 task 3).

## Reproduce

```sh
make -C tools/m0r/testapps && bash tools/m0r/testapps/test.sh      # offline: build, imports, clip contract
bash tools/m0r/testapps/run.sh                                     # all 21 cases (~2 min when the lock is free)
bash tools/m0r/testapps/run.sh mfplay d3d8tri32                    # or a subset
```

Each case leaves `<case>.{out,err,env,ps}` in `$DEV/m0r/media-d3d8/<run-id>/`, plus `summary.tsv` and `meta.txt`. Gate on the verdict line, after stripping `\r` (the exes print CRLF), and never on `rc`.
