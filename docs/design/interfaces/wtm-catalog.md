# wtm-catalog and catalog/

- **Owner:** Team Compat, WP-0.5 (M0). Each catalog file's later owner (ARCHITECTURE §6) reviews its seed; WP-6.2 adds the remote signed catalog.
- **Status:** frozen with M0. Changing what this file promises is a contract change (`../contract-changes.md`).

## The data: `catalog/`

| File | Contents in the M0 seed | Owner after M0 |
|---|---|---|
| `rev.toml` | `rev = "2026-11-02.1"` (`YYYY-MM-DD.N`); bump it with every catalog change | whoever edits |
| `runtimes.toml` | `[defaults] drives = "scoped"` (§9.4; since WP-3.3); Sikarugir 11.0_1 (CX, onboarding), Gcenx 11.21 (upstream, the provider, onboarding), dappermint 4.8.1 (CX fallback, `min_macos = "26.0"`, on demand) | Runtime |
| `renderers.toml` | 13 archives (every INVENTORY renderer archive) and 15 renderers: DXMT 0.80, DXVK-macOS 1.10.3 (`dxvk-macos-1.10.3` = repack-builtin via `WINEDLLPATH_DXVK`; `dxvk-macos-1.10.3-native` = 20230507 via PrefixLink), MoltenVK 1.4.2, WineMetalGL 3.9.0, cnc-ddraw 7.1.0.0, the builtins (wined3d-vk/-gl, vkd3d-wine, winevulkan, apple-gl), D3DMetal (`imported`, no artifact), and the experimental set (VKD3D-Proton-MacOS 4.8 whole package, the MoltenVK fork 1.4.3, upstream DXVK 3.1.1) | Graphics |
| `selection.toml` | one row per API of §10.2 (D3D12 and D3D11 split by bitness) | Graphics |
| `signatures.toml` | 30 signatures in every `SignatureClass`: DRM, launcher hand-off, disk full, CPU, renderer (DXVK, DXMT, wined3d-VK's silent shader failure, device lost, Metal GPU errors), crash (page fault, the "wineserver died" pair of CCR-0R.4-2), msync, Steam client (webhelper hang, the pin's silent fallback), expected noise | Supervisor |
| `steam.toml` + `steam-client/<build>/steam_client_win64.manifest` | pin 1792618285, CEF flags, `LC_ALL`, idle stop 10 min, downloader `steamroom`, `library_location = "shared"`, `steam_prefix.drives = "open"`, Cloud `via-api`; Valve's manifests for 1792618285 (live) and 1791918634 (non-live, proves the pin), byte for byte | Steam |
| `components.toml` | SteamSetup (`7d365453…12bcb`, 3 CDN URLs) and DepotDownloader 3.4.0 (`60e80c7c…f6a5`) | Store |
| `launchers.toml` | the four launchers §10.1 names, UX text only (no markers yet; see Deviations) | Steam |
| `redists.toml` | schema only (commented shape) | Compat |
| `testgames.toml`, `macos.toml` | empty | Quality |

Conventions the data follows:
- Paths inside an artifact are relative to its extraction root. Runtime `layout` paths after `root` are relative to `root`; a requirement's `subpath` is relative to the provider artifact's root.
- `unpacked_size` is the sum of the regular-file sizes in the archive listing.
- Comments carry the evidence labels of ARCHITECTURE (`[M …]` measured, `[S]` static string from the shipped binary, `[I]` inferred).

## The crate: `wtm-catalog`

| Item | What it guarantees |
|---|---|
| `build.rs` | Reads `rev.toml`, every file of `Catalog::FILES` and every file under `steam-client/`; refuses any other top-level entry except `README.md`; runs `parse_blob`; on any problem prints them all and fails the build (ARCHITECTURE §6). Writes the validated texts into `$OUT_DIR/compiled.rs`. Reruns when anything under `catalog/` changes. |
| `compiled() -> Result<&'static LoadedCatalog, CatalogError>` | The compiled-in catalog, parsed once. |
| `compiled_blob() -> Result<CatalogBlob, CatalogError>` | The compiled texts: `rev`, `files` (path relative to `catalog/` → text, manifests included), `signature: None`. |
| `load(CatalogBlob) -> Result<LoadedCatalog, CatalogError>` | Parses and validates any blob of that shape (M6: a fetched one whose signature was checked first). |
| `LoadedCatalog` | `catalog()`, `rev()`, `view()` (the planner's `CatalogView`), `steam_manifest(build)`, `pinned_steam_manifest()`, `blob()`. |
| `CompiledCatalog` | The v1 `CatalogSource`: `latest()` returns the compiled blob. |
| `parse_blob`, `parse_rev`, `extra_problems`, `manifest_problems` | The building blocks `build.rs` uses, public for M6 and tests. |
| `CatalogError` | `MissingFile`, `UnknownFile` (a blob entry no catalog type reads and `steam.toml` does not name), `Parse { file, message }` (TOML or `deny_unknown_fields` errors, with line and column), `Invalid(Vec<CatalogProblem>)` (every validation problem at once). `From<CatalogError> for CoreError` gives `ErrorKind::Integrity`. |

## Invariants other teams may rely on

| Invariant | Enforced by | Test |
|---|---|---|
| Every TOML file parses against the `wtm_model::catalog` types (`deny_unknown_fields`) | `parse_blob`, `build.rs` | `unknown_fields_are_refused_by_file` |
| `Catalog::validate()` is empty (all WP-0.2 cross-file rules) | `parse_blob` | `compiled_catalog_loads_and_validates` |
| Every sha256 is 64 lowercase hex digits | `Digest` parsing, `cargo xtask check` | `sha256s_are_well_formed`, `uppercase_or_short_sha256_is_refused` |
| Every INVENTORY archive (16 digests) is a catalog artifact (M0 exit criterion 5) | data | `every_inventory_artifact_is_in_the_catalog` |
| Runtime `requires` resolve to a catalog runtime that is itself `self_contained` | `Catalog::validate`, `extra_problems` | `requires_resolve`, `an_unresolvable_requirement_is_refused`, `a_provider_chain_is_refused` |
| Selection ids exist; `requires_import` is set exactly on imported renderers | `Catalog::validate`, `extra_problems` | `selection_ids_exist`, `an_unknown_selection_id_is_refused`, `requires_import_marks_exactly_the_imported_renderer` |
| Every archive has `unpacked_size`; a `first_seen` is a `YYYY-MM-DD` date on `tofu` digests only; a URL belongs to one artifact; a `user_fetched` artifact is never onboarding | `extra_problems` | `archives_need_unpacked_size`, `tofu_needs_a_dated_first_seen`, `a_url_belongs_to_one_artifact`, `user_fetched_artifacts_are_never_onboarding` |
| `min_macos` ≥ 15.0 | `extra_problems` | `runtimes_respect_the_macos_floor` |
| A launcher signature names a `launchers.toml` id; signature `renderers` exist; only launcher signatures name a launcher | `extra_problems` | `launcher_signatures_name_a_known_launcher`, `signature_renderers_exist` |
| `icd` only on vulkan drivers and ends in `.json`; kind `imported` ⇔ tier `user-imported` | `extra_problems` | (data) |
| Each `[[client_build]]` has its manifest under `steam-client/<build>/`; it is Valve's text VDF with `"version" "<build>"`, packages with a `sha2`, and the `kvsignatures` block; the Steam components have an `entry`; no `-cef-enable-debugging` | `extra_problems`, `Catalog::validate` | `manifests_must_be_present_and_match_their_build`, `manifest_parser_reads_valve_vdf`, `a_debugging_cef_flag_is_refused` |
| The manifests are Valve's bytes (sha256 `0b12d307…caab8`, `af872daa…a7fe3`) | data | `steam_matches_section_12_and_wp_0r_4` |
| Every API has a row, and each row has a downloadable or builtin renderer that installs on Sikarugir; every renderer installs on some catalog lane | data | `every_row_has_a_working_default_on_sikarugir`, `selection_matches_section_10_2` |
| The onboarding set is §8.3's nine artifacts (≈ 495 MB) | data | `onboarding_set_is_section_8_3` |
| §10.5's class order holds for the seeded strings (DRM, launcher, disk full before renderer) | `SignaturesFile::first_match` | `signatures_cover_the_section_10_5_classes` |
| Every artifact's pins at a glance | insta snapshot | `artifact_summary` |

**Against the real archives (opt-in).** `cargo nextest run -p wtm-catalog --run-ignored only` (`tests/dev_archives.rs`) finds each archive in `$DEV/downloads` by its URL's file name and size, re-hashes it with `shasum`, lists it with `bsdtar`, and checks every path the catalog names inside it (layouts, requirement subpaths, strategy dirs, link targets, PE flavour dirs, ICDs, `{root}/…` env values, entries). It also checks the Wine builtin stamp at offset 0x40: every DLL a `WINEDLLPATH_<VAR>` overlay serves is stamped, every PrefixLink target is not (except WineMetalGL's `winemetalgl.dll`, CCR-0.5-2). Run on 2026-11-02: 18 of 18 archives, 36 stamp checks, no problems (≈ 21 s). Every URL also answered `200` with the catalog's size to a `HEAD` request that day.

## Deviations and open points

- **`launchers.toml` is not schema-only.** MILESTONES WP-0.5 task 7 asks for a schema-only file, but task 4's launcher hand-off signatures need launcher ids, and `NeedsLauncher(<id>)` needs the badge text. The file lists the four launchers of §10.1 with UX text and **empty** `files`/`pics_keys`, so detection behaves as if the file were empty. WP-4.6 owns the markers.
- **The catalog revision lives in `catalog/rev.toml`.** ARCHITECTURE §6 says what `catalog_rev` is, not where; no catalog file type has a `rev` field (`deny_unknown_fields`), and `CatalogBlob` carries it beside the files.
- **Inventory-only artifacts.** Four archives back no renderer (DXVK-macOS repack, DXVK 3.1, VKD3D-Proton arm64, the LunarG SDK with KosmicKrisp). They are in the catalog so `artifacts import-local` can adopt the spike downloads by sha256 and exit criterion 5 holds; KosmicKrisp's vulkan-driver renderer arrives with an arm64 lane (the SDK zip holds an installer that must be carved).
- **Install modes the model cannot express yet:** DXVK-macOS's two archives behind one renderer id, and d9vk (CCR-0.5-1); WineMetalGL's `WINEDLLPATH` plus links (CCR-0.5-2).
- **Per-bitness lane rules.** §10.3 excludes only 32-bit wined3d on the upstream lane (`wow64_wined3d_stable = false`); `LaneCapsReq` applies to a whole renderer, so WP-1.3b applies the rule in the planner from the lane cap (noted in `renderers.toml`).
- **Decided by Core at M1 kickoff:** the D3D8/D3D9 chain order (CCR-0R.2-2): `selection.toml` is now wined3d-GL → wined3d-VK for `d3d9`, `d3d8` and `d3d7` (`catalog_rev` `2026-11-02.2`); the `wined3d-vk-shader-compile` signature stays, so the silent failure is still visible when a recipe picks wined3d-VK. **Open in Core's hands:** how a game session that dies with the "wineserver died" signature is classified (CCR-0R.4-2; seeded as class `crash`, so it never advances the renderer chain).
- **Unverified data, labelled `[I]` in the files:** D3DMetal's env and its dappermint runtime clone (M2, WP-2.4), the launcher process names (WP-4.6), the disk-full message texts, the Metal GPU-error strings.
