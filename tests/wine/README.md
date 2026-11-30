# tests/wine: the canary matrix

Owner: Team Quality (WP-0.4 in M0, WP-1.7 from M1).

| File | What | Edited by |
|---|---|---|
| `expectations.toml` | Every graphics case of the matrix with its expected verdict: the 34 Sikarugir rows of spike 02 (5 fullscreen), the planner's chain steps that have no spike row (`new-…`), and the risk cases of `risk.toml` | generated: `cargo xtask expectations` (`--check` in CI) |
| `risk.toml` | `[[graphics]]` risk cases (D3D8 shader paths, the D3D9 readback app), `[[program]]` cases (Media Foundation, .NET, WASAPI) and `[[verdict]]` tables: measured verdicts of generated rows | by hand, with the evidence below |

Both files are compiled into `wtm-diag` (`wtm_diag::canary::Matrix::embedded()`), so `wintomac canary --matrix` and `cargo xtask it -- -E 'test(canary_)'` read the same cases. `crates/wtm-it/tests/canary_matrix.rs` has one test per runnable case; `canary_matrix_lists_every_case` fails when the list and the files disagree.

## Rules

- **A verdict is the test app's own `PASS`/`FAIL` line**, never the loader's exit status (CCR-0R.2-3), and a graphics case also needs its back-buffer readback (`readback_checks=N`, every `readback_<tag>=… ok`; CCR-0R.2-2). See `testapps/README.md` "Back-buffer readback".
- **An unexpected PASS fails like an unexpected FAIL** (ARCHITECTURE §19 T3). When a measured verdict changes, record it here: a `[[verdict]]` for a generated row, or the `expect` of a risk case, with its evidence; then `cargo xtask expectations`. `unknown` (never measured) matches either way.
- **0 leaked processes after every case**: each case is a `wtm_it::WineCase` (wine lock, `wineserver -k`, a leak sweep that fails the case).
- Fullscreen rows run only under `cargo xtask it --fullscreen`, in a window the user approved (`docs/ATTENDED_QUEUE.md` row 8).
- **A case runs only where its runner can give it what it needs.** `requires_env` (the R7 `mfplay` cases: `GST_REGISTRY`, so GStreamer's registry lives under the data root, CCR-0R.2-1 item 3; `mfplay --require-env` checks its own environment before Media Foundation starts) and a launch step the product does not implement yet (`run` exits 3 naming the owner) make the case *not run*: a FAIL in `wintomac canary`, a skip in the T3 product cases (which fails unless `WTM_IT_ALLOW_SKIP=1`). Never a silent pass.

## Running

```sh
cargo xtask testapps
export WINTOMAC_HOME="$DEV/it/<run>"                                      # the product path runs only on a scratch root (below)
wintomac artifacts import-local "$DEV/downloads"
cargo xtask it -- -E 'test(canary_)'                                     # the product path (wintomac run: shim, planner, supervisor)
WTM_CANARY_LAUNCHER=direct cargo xtask it -- -E 'test(canary_)'           # M0's tools (DevArtifacts + DirectWineExec)
wintomac canary --matrix --runtime runtime/sikarugir-11.0_1               # the same matrix through the core's job
```

The product launcher starts the CLI with `WINTOMAC_HOME` set explicitly to the test process's `$WINTOMAC_HOME` (`WineCase::cli_command`), and refuses to start it (the case fails before taking a lock; `WTM_IT_ALLOW_SKIP` does not pass it) when that is unset, relative, or resolves to the signed-in `$DEV/home` (or the production root): a debug CLI with no `WINTOMAC_HOME` runs on `$DEV/home` and migrates its `state.sqlite`, as a canary run did on 2026-11-09.

Each T3 run writes `$DEV/it/<run>/canary-results.tsv` (id, renderer, verdict, expected, elapsed ms, readback checks, measured keys, `focus=`, reason) and keeps every case's output in `$DEV/it/<run>/canary-logs/<id>.out`. The core's job stores its runs under `<data>/diag/canaries/<macOS build>/` (`last.toml` names the newest).

## Verdicts (WP-1.7, M1)

### Through the product, with WP-1.2 merged (2026-11-03, the preamble's `$DEV/home`)

`int/m1` `b2bf0b7` (WP-1.2) merged into `wp/1.7-canary-doctor`. **`wintomac canary --matrix --runtime runtime/sikarugir-11.0_1`: `total=50 passed=40 failed=10 unexpected=0`, exit 0**, every case on its own renderer, 0 leaked processes after every case (stored as `$DEV/home/diag/canaries/25G83/bfb66dc41abb47e2/1793683672073.json`, keyed by the macOS build and the installed artifact set). The 7 cases WP-1.2 held back below now run through the product:

| Cases | Result |
|---|---|
| `sik-gl-wmgl`, `-nv`, `-46`, `-32`, `-32compat` (WineMetalGL, PrefixLink `DllLink` ops reconciled by WP-1.2's `wtm_prefix::reconcile`) | PASS ×5, readback ok; 120.0 / 6,406 (`--vsync 0`) / 120.0 / 121.6 / 120.0 fps |
| `risk-sik-mf-mp4`, `risk-sik-mf-wmv` (R7, `GST_REGISTRY` from the runtime's `base_env`) | PASS ×2, both MF modes `R15,G15,B15,W15`; warm `reader_create_ms=424` / `96`, `session_topology_ms=6` / `4`. Cold (WP-1.2's media pre-warm on this build, a fresh scratch root): `reader_create_ms=33191` |
| `risk-sik-net-hello` (R22) | PASS: `clr_version=4.0.30319.42000`, `new_windows=` empty, wine-mono from `Y:\mono\wine-mono-10.4.1` (below) |

**R22 under WP-1.2's scoped drives.** A Scoped prefix has no `z:`, and Wine's `mscoree` reaches the runtime's shared wine-mono only by a DOS path, so `nethello` crashed (`Wine Mono is not installed`). A launch now also maps `y:` → the runtime's `share/wine` (`wtm_prefix::drives::runtime_data`; `docs/design/contract-changes.md` "WP-1.7" item 32): `wintomac run --exe testapps/bin/nethello.exe --timeout 60` in `$DEV/home` gives `outcome=clean_exit` (3.6 s), `PASS net`, and the prefix's drives are `c:`, `d:`, `y:`.

**`cutscenes-mf-missing` is final: an escape hatch, not a default** (CCR-0R.2-1 item 6). Both MF modes decode both containers through the product on the catalogued lane after WP-1.2's pre-warm.

**T3 through the product** (`cargo xtask it -- -E 'test(canary_)'`, run `$DEV/it/1793683695-51680`, same day): **51 of 51 passed** with no skip: the 50 windowed cases matched (40 PASS, 10 expected FAIL), `leaks=0` after each; R7 `reader_create_ms=130` / `67`, WineMetalGL 120 fps (4,446 with `--vsync 0`).

### Through the product (the sync step, WP-1.3b and WP-1.5 on `int/m1`)

Run `wp17-product-2` (2026-11-02, `cargo xtask it -- -E 'test(canary_)'`, product launcher: `wintomac run --exe` through the DirectShim, the planner and the supervisor, then `wintomac doctor --leaks` until `leaks=0`): **43 of the 50 windowed cases ran and every verdict matched** (33 expected PASS, 10 expected FAIL), 0 leaked processes after every case. The renderer each case reports is the plan's (`renderer=`). The other 7 cannot run through the product on `int/m1` yet, both for WP-1.2:

| Cases | Why not yet | Verified meanwhile |
|---|---|---|
| `sik-gl-wmgl`, `-nv`, `-46`, `-32`, `-32compat` (WineMetalGL) | Its install strategy is PrefixLink: the plan has `DllLink` prefix ops, and `run` refuses them until WP-1.2's `wtm_prefix::reconcile` is wired (`not_implemented`, owner WP-1.2) | `wp17-direct-6` (direct launcher): all 5 PASS, readback ok ×2, 120 fps (4,578 with `--vsync 0`) |
| `risk-sik-mf-mp4`, `risk-sik-mf-wmv` (R7) | `requires_env = ["GST_REGISTRY"]`: the product's runtime env has no `GST_REGISTRY` until WP-1.2's runtime facts, so `mfplay --require-env GST_REGISTRY` finds it missing in its own environment and stops before Media Foundation (`FAIL mf not run: …`, 0.2 s; `~/.cache` untouched, `wp17-r7-guard`); the T3 case is then a skip | `wp17-direct-6`: both PASS (`reader_create_ms=559` / `95`, warm registry) |

`wintomac canary --matrix --runtime runtime/sikarugir-11.0_1` (the core's job over the same 50 cases, 2026-11-02): `total=50 passed=33 failed=17 unexpected=7`, exit 1. The same 43 cases ran and matched, 0 leaked processes, and the 7 above are reported `not run` with their reason in the stored report (`<data>/diag/canaries/25G83/<ms>.json`); once WP-1.2 merges they run with no change here.

**Review round (2026-11-02, final code, scratch root `$DEV/it/wp17-home`).** Gate 3 (`wp17-review-t3b`): 43 of 43 ran and matched (33 PASS, 10 expected FAIL), and the 7 above skipped with their reason. The R7 pair now reaches `mfplay`, which stops at `FAIL mf not run: GST_REGISTRY is not set …` before Media Foundation; `~/.cache/gstreamer-1.0/` was unchanged. Gate 2: `total=50 passed=33 failed=17 unexpected=7` (exactly these 7), 0 leaked processes, no case on another renderer. **Trial merge with WP-1.2** (local, uncommitted; `docs/design/contract-changes.md` "WP-1.7" item 29): all 7 PASS through the product. WineMetalGL: readback ok ×2, 109–122 fps. R7: `reader_create_ms` 32,839 cold (WP-1.2's media pre-warm), then 237 / 80 warm for MP4 / WMV in T3 and 154 / 75 in the matrix. The whole matrix there gives `unexpected=1`: `risk-sik-net-hello`, the R22 regression below.

**R22 needs a drive for the runtime's wine-mono.** `risk-sik-net-hello` passes through the product in a prefix whose `z:` maps `/` (int/m1's). Sikarugir's wine-mono is the shared install inside the runtime (`share/wine/mono/wine-mono-10.4.1`), reached through a DOS path: with WP-1.2's scoped drives (no `z:`) the same run crashes with `Wine Mono is not installed` (reproduced in a scratch root; `docs/design/contract-changes.md` "WP-1.7" item 20). This case is the regression check for that at WP-1.2's merge.

**R30, answered unattended (for WP-3.9):** wined3d-GL's windowed pacing depends on the screen, not on the launcher. Through the product with the screen *unlocked* (`focus=cli`: nobody had to be at the Mac) every wined3d-GL case paced at the display rate: 93–120 fps (`new-sik-d3d8-wined3d-gl` 115 / x86 120, `risk-sik-d3d8-vs-wined3d-gl` 103 / 120, `-vsps` 93 / 120, `risk-sik-d3d9rb-wined3d-gl` 114 / 95, `--offscreen` 114). When the screen locked partway through the same run, `sik-d3d9-wined3d` / `-32` ran unpaced at 4,069 / 3,051 fps, and `wp17-product-4` (product, locked) and `wp17-direct-6` (direct, locked) repeated it: 2,367 and 1,834 fps for `new-sik-d3d8-wined3d-gl`. So the 1,650–3,300 fps below are a locked-screen effect (the GL swap is not throttled while nothing is displayed), and a visible window is paced; `docs/ATTENDED_QUEUE.md` row 16 confirms it with the window frontmost (`focus=frontmost`).

### On M0's tools (before the sync step)

Measured on 2026-11-02 on this Mac (Apple M4 Max, macOS 26.6.2 25G83, screen locked, so `focus=locked`): Sikarugir 11.0_1 with the Gcenx 11.21 dylib provider (its `GStreamer.framework/Libraries` second on the path, CCR-0R.2-1), MoltenVK 1.4.2, DXMT 0.80, DXVK-macOS 1.10.3, WineMetalGL 3.7.0, all from `$DEV` (`DevArtifacts`, sha-verified spike downloads). Launcher: `direct` (the planner and supervisor are not on `int/m1` yet; the product run repeats this at the WP-1.7 sync step). Runs `wp17-direct-2` (all 47 windowed cases then in the matrix, 0 leaked processes), `wp17-direct-3` (the gate after the verdicts were recorded: 48/48), `wp17-direct-4` (the `--offscreen` cases) and `wp17-direct-5` (the final gate on this branch: 51/51, 40 expected PASS and 10 expected FAIL matched, 0 leaked processes), under `$DEV/it/`.

### Risk regression (MILESTONES WP-1.7 task 5)

| Case | Verdict | Evidence |
|---|---|---|
| R7 `mfplay` MP4, both MF modes (`risk-sik-mf-mp4`) | **PASS** | reader and session `R15,G15,B15,W15`, 440 Hz tone; `reader_create_ms=41614` with a fresh `GST_REGISTRY` (registry and Rosetta's AOT code for the GStreamer plugins both cold), `session_topology_ms=6` |
| R7 `mfplay` WMV, both MF modes (`risk-sik-mf-wmv`) | **PASS** | same content; `reader_create_ms=81` (warm registry) |
| R7, again (`wp17-direct-3`, registry kept) | **PASS** ×2 | `reader_create_ms=6776` (MP4) and `356` (WMV): the registry stays warm, Rosetta's translations of the plugins only partly (R25) |
| `d3d8tri` fixed function, x64/x86, wined3d-GL | **PASS** | readback ok ×2; 1,656 / 1,775 fps |
| `d3d8tri` fixed function, x64/x86, wined3d-VK | **PASS** | readback ok ×2; 121 fps (vsync-paced) |
| `d3d8tri --vs`, x64/x86, wined3d-GL | **PASS** | readback ok ×2; 1,834 / 2,099 fps |
| `d3d8tri --vs`, x64/x86, wined3d-VK | **FAIL** (expected) | readback = clear colour ×2: the vs.1.1 draws are dropped (CCR-0R.2-2) |
| `d3d8tri --vs --ps`, x64/x86, wined3d-GL | **PASS** | readback ok ×2; 1,782 / 1,981 fps |
| `d3d8tri --vs --ps`, x64/x86, wined3d-VK | **FAIL** (expected) | readback = clear colour ×2 |
| `d3d9rb`, x64/x86, wined3d-GL | **PASS** | readback ok ×2; 1,992 / 1,885 fps (x86 is a first measurement) |
| `d3d9rb`, x64/x86, wined3d-VK | **FAIL** (expected) | readback = clear colour ×2 (vs_2_0 `m4x4`) |

**`cutscenes-mf-missing` (CCR-0R.2-1 item 6): an escape hatch, not a default.** With the catalogued Sikarugir lane (the provider's GStreamer subpath) and `GST_REGISTRY`, both MF paths decode both containers correctly, so a game's MF cutscenes do not need dappermint. The recipe flag stays for codecs the provider's GStreamer lacks. The cold scan costs ~42 s once per (runtime, provider), which is why WP-1.2's media pre-warm runs it after the template is ready (M1 kickoff triage item 3). Final since WP-1.2's merge: the same two cases pass through the product (above).

### New cases (task 6) and other first measurements

| Case | Verdict | Evidence |
|---|---|---|
| R22 `nethello` on the template's wine-mono (`risk-sik-net-hello`) | **PASS** | `clr_version=4.0.30319.42000`, console + WinForms; `new_windows=` empty: no addon dialog |
| WASAPI `audiotest --seconds 5 --volume 0` | **PASS** | `mix_format=48000Hz 2ch 32bit float`, `latency_ms=65.62`, `underruns=0`, `played_ms=5003` |
| `--offscreen` on DXMT, winevulkan and wined3d-GL (`risk-sik-*-offscreen`, `wp17-direct-4`) | **PASS** ×3 | `offscreen=1 at 1792,0` (beyond the 1728-wide desktop), readback ok ×2; 121 / 122 / 1,995 fps |
| `new-sik-d3d12-vkd3d-wine-32` | **PASS** | 32-bit vkd3d on MoltenVK 1.4.2 draws; 112 fps |
| `new-sik-opengl-apple-gl-32` | **FAIL** (recorded) | `wglCreateContextAttribsARB(3.3 core)` → `0x2095`, as `sik-gl` on x64 |
| `sik-d3d9-wined3dvk`, `-32` (spike PASS) | **FAIL** (recorded) | with the readback now in `d3d9tri` itself: clear colour ×2. Spike 02 had checked API success only (CCR-0R.2-2). `fs-sik-d3d9-wined3dvk` is set to `fail` by inference; the attended run confirms it |

Every other spike row reproduced its spike-02 verdict, now with pixels: DXMT (FL 11_1, flip and blt, FL 10_0, x86, vsync off), DXVK-macOS (x64, x86), vkd3d (D3D12), winevulkan on MoltenVK 1.4.2 (x64, x86), WineMetalGL (core, 4.6, compat, x86), Apple GL compat, and `sik-gl` (3.3 core) failing as recorded.

### R30: windowed frame rate of every wined3d-GL case

With the screen locked, vsync is not honoured on wined3d-GL windowed (the Vulkan-paced cases run at 120 fps), so these are uncapped GPU loads. With the screen unlocked the same cases pace at about 120 fps (the product run above). `docs/ATTENDED_QUEUE.md` rows 4 (spike tooling) and 16 (these canaries) measure with the window frontmost. WP-3.9 picks the cap from these numbers.

| Case | fps (wp17-direct-2) |
|---|---|
| `sik-d3d9-wined3d` / `-32` (300 frames) | 3,092 / 2,904 (2,881 / 3,330 in wp17-direct-1) |
| `risk-sik-d3d9rb-wined3d-gl` / `-32` (60 frames) | 1,992 / 1,885 |
| `new-sik-d3d8-wined3d-gl` / `-32` | 1,656 / 1,775 |
| `risk-sik-d3d8-vs-wined3d-gl` / `-32` | 1,834 / 2,099 |
| `risk-sik-d3d8-vsps-wined3d-gl` / `-32` | 1,782 / 1,981 |

For comparison, unpaced non-wined3d GL: `sik-gl-compat` (Apple GL, vsync on but not honoured) 4,985 fps; `sik-gl-wmgl-nv` (WineMetalGL, `--vsync 0`) 5,246 fps; WineMetalGL with vsync on: 120 fps.
