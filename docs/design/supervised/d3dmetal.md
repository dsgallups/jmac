# Supervised results: D3DMetal import and matrix (WP-2.4)

- **Owner:** WP-2.4. The import is attended-queue row 9. The canaries need a tree whose planner sees the import and a matrix with D3DMetal rows; main has neither (see `sitting-runbook.md`, "Second sitting"). They need no user, only the imported DMG.
- **Filling it in:** replace each `TBD` with `PASS` or `FAIL` plus the number, or with the value named; `NOT_RUN` plus the reason for a step that does not apply. A canary's `FAIL` is data, not a gate. `d3d12tri32` is not applicable rather than a failure: D3DMetal is x64 only (`catalog/renderers.toml`: `bitness = ["x64"]`), and `--renderer` only puts it at the head of the chain, so the planner falls through and runs another renderer. Record `canary_d3d12tri32: not applicable, planner ran <renderer>`, with the renderer from that run's `renderer=` line.
- **Done when:** `test "$(grep -c '^[a-z0-9_]*: TBD$' docs/design/supervised/d3dmetal.md)" -eq 0 && test "$(grep -c '^[a-z0-9_]*: NOT_RUN: sitting 2' docs/design/supervised/d3dmetal.md)" -eq 0` (M2 exit criteria 1 and 5). The first test alone passes today with no canary run, because the open lines are `NOT_RUN` lines, not `TBD`. The second is anchored to the result lines, so this line does not count itself.

## Row 9: import

dmg_version: 4.0b3 (in use), 3.0 (fallback)
dmg_licence_agreement: none asked, on either DMG
anchor_apple_check: PASS (both imports passed step 3/5, check)
import_imported_true: PASS
import_renderer_id: d3dmetal-4.0b3 (in use), d3dmetal-3.0
nothing_left_mounted: PASS 0

## Canaries (adapter string, FL/SM, frame times)

canary_d3d12tri: PASS 2026-11-07 through `wintomac run --exe … --renderer d3dmetal` (no D3DMetal canary row yet): renderer=d3dmetal, clean_exit, 1800 frames, feature_level_max=12_2, shader_model_max=6.7 (vkd3d gives 11_0 and 6.0), D3DMetal mapped in the process (lsof 6), focus=locked
canary_d3d11tri: PASS 2026-11-07, same route: renderer=d3dmetal, clean_exit, 1800 frames, D3DMetal mapped (lsof 6), focus=locked. This app prints no FL or SM lines
canary_d3d12tri32: not applicable: D3DMetal is x64 only, and the planner ran vkd3d-wine (clean_exit, 300 frames)
adapter_string: adapter_vendor_id=0x1002 adapter_device_id=0x66af (D3DMetal presents an AMD adapter), adapter_dedicated_mb=38338

## Install strategy

winedllpath_d3dmetal_loads: PASS: the environment strategy alone loaded D3DMetal in both x64 runs (framework mapped, FL 12_2); no runtime clone was needed
install_strategy: env-prepend `D3DMETAL` = `redist/lib/wine` on the cx lane (`catalog/renderers.toml`), the catalog's current choice; keep it
