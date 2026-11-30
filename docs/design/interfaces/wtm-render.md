# wtm-render

- **Owner:** Team Graphics (A), WP-1.3a (M1). Also owns `catalog/renderers.toml`, `wintomac-core/src/{api,services}/d3dmetal.rs`, `wintomac-cli/src/cmd/d3dmetal.rs` and `wtm-it/tests/select_d3dmetal_*.rs`.
- **Status:** frozen with M1. Changing what this file promises is a contract change (`../contract-changes.md`).
- **Dependencies:** `wtm-model`, `wtm-catalog` (tests use the compiled catalog), plus serde, toml, sha2, plist, thiserror. `wtm-store`/`wtm-fetch`/`wtm-sys` are allowed edges (§3.2) but not used yet (see "Integration").

## Strategy resolution (`resolve`)

| Item | What it guarantees |
|---|---|
| `Lane { id, caps, unix_arch }`, `Lane::from(&RuntimeSpec)` | What a runtime offers a renderer. |
| `resolve(&RendererSpec, &Lane, Option<Bitness>) -> Result<Resolution, RejectReason>` | Checks, in this order: `unix_arch` (→ `UnixArch`), a Vulkan driver is never a chain step (→ `LaneCaps`), bitness (→ `Bitness`), the renderer's `needs` (→ `LaneCaps { missing }`, e.g. `macdrv_functions=true`, `cx_prepend=WINEDLLPATH_DXMT`), the first strategy rule whose `when` holds (→ `NoStrategy`), and that a builtin strategy has the flavour directory for the bitness (→ `NoStrategy`). |
| `Resolution { renderer, strategy, flavour, pe_dirs, needs }` | `flavour`: `Builtin` (`EnvPrepend`/`AddOnlyPath`), `Native` (`PrefixLink`), `Wine` (`EnvOnly` builtins), `Imported` (D3DMetal). `pe_dirs`: that flavour's directories. `needs`, in install order: `Catalog(ArtifactRef)` for the renderer's artifact, then `Derived { id, transform, input }` when the builtin flavour has a `transform`, or `Imported` for D3DMetal. `strategy_root()`: the artifact the strategy's relative paths are relative to (the derived one when present). |
| `check_vulkan_driver`, `resolve_vulkan_driver(spec, drivers, lane, experimental_ok)` | A driver is ruled out only by `unix_arch`: KosmicKrisp (arm64) on any x86_64 lane is `UnixArch { renderer: arm64, runtime: x86_64 }`. The first usable candidate wins (`moltenvk-1.4.2`); experimental drivers only with `experimental_ok`; none → `NoVulkanDriver`. |
| `check_artifact_arch(&ArtifactEntry, &Lane)` | §10.3's data exclusion: an artifact whose `unix_arch` differs from the lane's is `UnixArch` (the catalog's KosmicKrisp SDK on every x86_64 lane). |
| `missing_caps(&LaneCapsReq, &Lane)` | The first unmet requirement, as `rejected[i]` shows it. |
| `builtin_dlls(spec)` | The DLLs a renderer overrides `b`: what a `builtin-stamp` flavour carries. |
| `consistency(spec) -> Vec<Inconsistency>` | Install-side checks beyond `Catalog::validate`: a `WINEDLLPATH` strategy on an artifact has a builtin flavour at `<dir>/x86_64-windows` and `<dir>/i386-windows`; `prefix-link` files lie in the native flavour's directory of their bitness; a `builtin-stamp` transform has a native flavour and `b` overrides; no unknown transform. |
| `derived_id(input, transform)`, `derived_dir_name(input, transform)`, `BUILTIN_STAMP` | `derived/<input name>-builtin` (`derived_id` and `BUILTIN_STAMP` are `wtm_model::derived_artifact_id` and `wtm_model::BUILTIN_STAMP` since the WP-1.3a merge), and the store directory `derived/<transform>-<in8>` (§5). |

`wtm-plan` applies the same rules while it builds a chain (it cannot depend on this crate); `resolve` is the reference its filter is checked against, and what the install side uses.

## Builtin marking (`stamp`, `derive`)

| Item | What it guarantees |
|---|---|
| `is_builtin_stamped(bytes)`, `stamp_in_place(bytes)` | Wine's `Wine builtin DLL\0` at 0x40; stamping writes it and zeros to 0x60, nothing else, and refuses a non-PE or an image whose PE header starts before 0x60. |
| `plan_builtin_stamp(spec) -> DerivedPlan` | For each bitness with both a native and a builtin directory, each `b`-overridden DLL from `native/<dll>.dll` to `builtin/<dll>.dll`. |
| `build_derived(plan, renderer, input_root, derived_root, staging_root) -> DerivedReceipt` | Stamps into staging, commits read-only under `derived_root/<dir_name>` with `tree.sha256` and `receipt.toml` (`transform`, `transform_version`, `input`, per file `from`, `to`, input and output sha256) written last. Idempotent for the same receipt; a different committed receipt is `Conflict`, never an overwrite. Staging is removed on every outcome. |

## The D3DMetal import (`d3dmetal`)

| Item | What it guarantees |
|---|---|
| `find_dmgs(dir)`, `version_from_name(name)` | `Evaluation_environment_for_Windows_games_<ver>.dmg` and `Game_Porting_Toolkit_<ver>.dmg` directly in `dir`, newest first. Nothing is ever downloaded (hard rule 2). |
| `import(dmg, &ImportPaths, &dyn AppleSignature, cancel)`, `import_reporting(…, step)` | §8.4: sha256 of the DMG (an already imported DMG returns `already = true`); `hdiutil attach -readonly -nobrowse -noautoopen -mountpoint …` with stdin closed (a DMG that asks for a licence agreement fails, it is never accepted for the user); `layout::validate` on the volume; Apple's signature on `libd3dshared.dylib` and `D3DMetal.framework`; `ditto` of `redist/` and `License.rtf` (plus `Acknowledgements.rtf`, `Read Me.rtf` when present); the copy's manifest must equal the volume's (bytes, symlinks); commit to `artifacts/imported/d3dmetal/<ver>-<sha8 of the DMG>/`, read-only, `receipt.toml` last (a concurrent job that committed the same DMG first wins, and this one returns `already`); detach (forcibly if needed, also on every error). Every tool has a deadline (`hdiutil` 120 s / 60 s, `codesign` 60 s, `ditto` 300 s). Steps: `hash`, `mount`, `check`, `copy`, `commit`. |
| `layout::validate(root) -> Result<Layout, LayoutError>` | Structural, not a version list: `License.rtf`; `libd3dshared.dylib` a Mach-O with an x86_64 slice; `D3DMetal.framework` with its binary reachable inside the tree; `x86_64-windows/{d3d11,d3d12,dxgi}.dll` PE files; `x86_64-unix/{d3d11,d3d12,dxgi}.so` symlinks resolving to `../../external/libd3dshared.dylib` (a copy is refused); no symlink leaving the tree. An unrecognised layout lists every problem (`unrecognised GPTK layout: …`). The version is the framework's `CFBundleShortVersionString`, else the DMG name's. |
| `AppleSignature`, `Codesign` | The seam and the product check: `/usr/bin/codesign --verify --strict -R '=anchor apple' <path>`. Only `wtm-it/tests/select_d3dmetal_import_mock.rs` uses a stub. |
| `ImportReceipt` | `id = imported/d3dmetal-<ver>`, `kind = imported`, `version`, `renderer = d3dmetal-<ver>`, `dmg_name`, `dmg_sha256`, `imported_at`, `framework_version`, `pe_dlls`, `unix_links`, `notices`, `provenance` (`codesign-anchor-apple`, `LicenseRef-Apple-GPTK-EA18380`, `user-imported`, `redistributable = false`). |
| `installed(&ImportPaths)`, `current(&ImportPaths)`, `InstalledImport::installed_artifact()` | Committed imports (receipt and `tree.sha256` present), newest first; the newest is the one in use; as `InstalledArtifact { kind: Imported, artifact: { id, version, sha256 = DMG sha256 }, root }` for the planner's `InstalledSet` (the catalog's `d3dmetal` renderer with `{root}` = this root). |
| `ImportError` → `CoreError` | `NotFound`; mount → `InvalidInput`; signature, copy, modified copy → `Integrity`; layout → `InvalidInput`; tool timeout → `Timeout`; cancelled → `CoreError::cancelled()`; else `Internal`. Nothing is committed on any error. |

The core's `services/d3dmetal.rs` runs `import_reporting` in a `JobKind::ImportGptk` job (steps reported to the job), `detect` looks in `$HOME/Downloads`, and `status` reports the newest import plus the newest DMG in Downloads that is not the one already imported. CLI keys: `cli.md` "d3dmetal".

## Store helpers (`tree`, `proc`)

`tree::{manifest, manifest_text, make_read_only, writable_entries, remove_tree, commit, new_staging, sha256_file}`: `new_staging` writes no `.lock`, so a product caller stages inside a held `wtm_store::Store::staging_dir()` (`services::d3dmetal` passes its root as `ImportPaths::staging`), which every process's start-up cleanup leaves alone; the §5 rule 3 and 10 commit (files `0444`, executables `0555`, directories `0555`, symlinks untouched; `receipt.toml` last; an uncommitted leftover at the destination is replaced, a committed one refused). `proc::run`: a tool run with closed stdin, captured output and a hard deadline.

## Invariants other teams may rely on

| Invariant | Test |
|---|---|
| Every catalog renderer resolves as the table says on Sikarugir, Gcenx and dappermint (e.g. DXMT: env-prepend on Sikarugir, `lane_caps` on Gcenx, `no_strategy` on dappermint; D3DMetal: env-prepend `WINEDLLPATH_D3DMETAL` on Sikarugir, runtime clone on dappermint, `bitness` for x86) | `resolve::tests::every_catalog_renderer_on_every_lane` |
| KosmicKrisp is rejected (`unix_arch`) on every x86_64 lane, as a driver, as a renderer and as the catalog's SDK artifact; every artifact a seeded renderer uses passes | `resolve::tests::kosmickrisp_is_rejected_on_x86_64_lanes`, `kosmickrisp_sdk_artifact_is_excluded_by_unix_arch` |
| The seeded catalog is consistent | `resolve::tests::catalog_renderers_are_consistent` |
| CCR-0.5-1 route 1: one DXVK renderer whose builtin flavour is derived resolves to `WINEDLLPATH_DXVK` on Sikarugir and to links elsewhere; the derived `d3d11`/`d3d10core` equal the `repack-builtin` archive's bytes in the `x86_64-windows`/`i386-windows` layout | `route1_dxvk_…`, `derive::tests::*`; opt-in `derived_dxvk_equals_the_repack_builtin_archive` (passed 2026-11-02 on `$DEV/renderers`) |
| The real `codesign` check accepts an Apple binary and refuses an unsigned and an ad-hoc-signed one | `d3dmetal::signature::tests::codesign_accepts_apple_and_refuses_the_rest` |
| A mock GPTK DMG (from `hdiutil create`) imports unmodified, read-only, links kept, receipt and status right, idempotently; an unsigned one, an unrecognised layout and a non-image are refused with nothing committed, no mount and no staging left; the real check refuses the mock | `cargo nextest run -p wtm-it -E 'test(select_d3dmetal_import_mock)'` |

## Integration (WP-1.10)

- **Commit and receipts.** `tree::commit` follows §5/§8.1 step 7 for the two trees this crate writes. When WP-1.1's receipt writer lands in `wtm-store`, the import and the derive switch to it without changing the layout; their receipts are additive TOML today (`../contract-changes.md`, WP-1.3a item 3).
- **The derive step.** `build_derived` is the step-8 hook for renderer artifacts whose builtin flavour has a `transform`. No renderer in the seed has one until Core applies CCR-0.5-1 route 1 (WP-1.3a item 1).
