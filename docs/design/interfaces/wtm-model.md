# Interface: `wtm-model`

- **Owner:** Core (WP-0.2). Frozen at M0; every change goes through [`../contract-changes.md`](../contract-changes.md).
- **What it is:** the pure contracts every other crate codes against: ids, domain types, catalog file types, seam traits, errors (ARCHITECTURE §4, §6, §3.3).
- **Purity:** no I/O, no randomness, no clock, no tokio runtime. Normal dependencies: `serde`, `thiserror`, `async-trait`, `tokio-util` (for `CancellationToken`; it pulls `tokio` with `sync` only, which `cargo xtask check` step `pure` asserts). The `specta` feature adds `specta` and `specta-typescript` (no Tauri).
- **Tests:** `cargo nextest run -p wtm-model` (unit tests, contract tests, serde snapshots, property tests, catalog validation); `cargo test -p wtm-model --features specta -- specta_export` (TypeScript export without BigInt).

## Module map

Everything is re-exported at the crate root (`wtm_model::LaunchPlan`) except the catalog file types, which stay under `wtm_model::catalog`.

| Module | Main types |
|---|---|
| `ids` | `GameId`, `ArtifactId` (+ `ArtifactKind`; `derived_artifact_id(input, transform)` and `BUILTIN_STAMP`, the derived-artifact naming shared by `wtm-render` and `wtm-plan`), `ArtifactRef`, `RendererId`, `PrefixId` (+ `PrefixIdKind`; `PrefixId::steam_local(rt8)` = `steam-local-<rt8>`, v1's one Steam prefix, contract-changes WP-1.8b item 1), `TemplateId`, `SessionId` (ULID), `JobId`, `SignatureId`, `CanaryId`, `LaneId`, `DllName`, `SteamId` (+ `acct8()`, the first 8 hex digits of sha256 of the SteamID64 text, for paths and `PrefixId::steam`; contract-changes WP-1.8a item 4.1), `IssueFlag`, `CatalogRev`, `Digest`, `slug()` |
| `units` | `Bytes`, `Millis`, `Count` (IPC numbers), `MacVersion` |
| `paths` | `UnixPath` (absolute, UTF-8), `RelPath` (no `..`), `DosPath` (`X:\…`), `DriveLetter` |
| `secret` | `Secret<T>` (prints `<redacted>`, no serde), `SecretKey`, `REDACTED` |
| `error` | `CoreError`, `ErrorKind` (closed, 11 kinds), `SpaceShortfall` |
| `provenance` | `Provenance`, `Verification`, `SourceStatus` |
| `platform` | `Platform`, `CpuArch`, `Bitness`, `GfxApi`, `Tri` |
| `game` | `Game`, `LibrarySource`, `GameBuild`, `DrmKind`, `Installation`, `EntryPoint`, `BuildFingerprint`, `PeStamp`, `SourcePreference`, `ApiProfile`, `GameView` |
| `runtime` | `RuntimeSpec`, `WineFlavor`, `Translator`, `RuntimeLayout`, `LaneCaps`, `CxVar`, `HidBackend`, `EnvQuirk`/`EnvOp`, `Requirement`/`ReqRole`, `VulkanHosting`, `InstalledRuntime`, `ResolvedRequirements`/`ResolvedRequirement` |
| `render` | `RendererSpec`, `RendererKind`, `Tier`, `PeFlavours`, `LaneCapsReq`, `VulkanDriverReq`, `StrategyRule`, `InstallStrategy`, `DllLinkSpec`/`DllLink`, `RuntimeMutation`, `OverrideMode`, `DllOverrides`, `DllOverride` |
| `env` | `EnvSet`, `EnvEntry`, `EnvSource`, `EnvError`, `GuardedExec`, `is_sip_protected()` |
| `prefix` | `PrefixMeta`, `PrefixRole` (`SteamClient { account: Option<SteamAccountRef> }`: no key until wintomac's sign-in, WP-1.8b item 1), `SyncMode`, `DrivePolicy`/`DrivePolicyPref`, `DriveMap`, `UserDirPolicy`, `OverlayManifest`, `AppliedState`, `InstalledPrefix`, `UserSession`, `PrefixEnv`, `PrefixHandle`, `PrefixOp`, `RegOp`, `Hive`, `RegData`, `RegCheck`/`RegExpect`, `FileEdit`, `RedistStep`, `Linger`, `WinebootMode`, `MigrationKind`, `ResetKind`, `ValidationReport`, `CanaryResult` |
| `config` | `Layer`, `Origin`, `Effective<T>`, `EffectiveConfig` (+ `builtin_defaults()`; `recipe: Option<String>`, the matched recipe's `<id>@<rev>`, omitted from JSON when `None`, WP-1.6 item 5), `LanePreference`, `GraphicsPrefs`, `NativeFeel`, `EnvSetting`, `LaunchArgs`, `ExportLaunch`, `TestRecord`, `Rating` |
| `plan` | `LaunchPlan`, `SessionKind`, `ExportMode`, `RendererChoice`, `Rejection`/`RejectReason`, `LaunchModel`, `Program`, `Telemetry`/`WineDebug`, `PlanProvenance`, `SteamNeeds`, `SteamLaunch`, `CloudPolicy`, `PlanInputs`, `CatalogView`, `InstalledSet`, `InstalledArtifact`, `SteamPrefixView`, `HostFacts`, `DisplayInfo`, `SigningIdentity`, `ShimRef`, `LearnedWinner`, `LearnKey`, `FallbackCursor`, `Attempt`, `Advance`, `PlanError`, `LaunchOptions` (WP-1.3b item 4) |
| `session` | `SessionState`, `Outcome`, `GameModeState`, `FocusState`, `StopMode`, `StopTarget`, `Qos`, `ProcClass`, `ReadyProbe`, `ProcessSpec`, `ProcRef`, `StartedProcess`, `SessionIo`, `ToolOutput`, `WineTool`, `RegCmd`, `Deadlines`, `OutcomeRecord`, `LogLine`, `LogStream` |
| `job` | `JobKind` (+ `JobKindTag`), `JobState`, `Progress`, `ProgressUnit`, `ProgressObserver`, `ProgressSink`, `JobCx`, `ExportRequest`, `CanaryScope`, `DiagScope`, `BenchSpec`, `PurgeSpec`, `UninstallSpec` |
| `event` | `CoreEvent`, `JobEvent`, `SessionEvent`, `LibraryEvent`, `SteamEvent`, `ArtifactEvent`, `Notice`, `NoticeLevel`, `NoticeCode`, `EventSink`, `NullSink` |
| `steam` | `SteamAccountRef`, `QrChallenge`, `AuthPoll`, `OwnedApp`, `DownloaderKind`, `DownloaderCaps`, `DepotRequest`, `DepotResult`, `InstalledDepot`, `SteamClientState`, `SteamClientPolicy`, `LibraryLocation` |
| `linux`, `release`, `icon` | `LinuxRunnerStatus`, `LinuxLaunch`; `ReleaseChannel`, `ReleaseInfo`; `IconImage` |
| `seams` | `RuntimeProvider`, `WineExec`, `PrefixProcesses` (`server` → `Option<ProcRef>`, default `None`, CCR-3.2-4; `server_displays` → `ServerDisplayState { NotAttached, NoServer, Serving(ServerDisplays { server, since_start: DisplaysSinceStart { Same, Changed, Unknown }, in_use, steam_client }) }`, default `NoServer`, fix/m45-display-change: whether the main display changed under the prefix's live wineserver, a query that starts and stops nothing; `release_idle`, for a process about to end: gives the dev Wine lock back at once when none of the host's Wine processes runs, default nothing, fix/m3-small), `LaunchModelDriver` (`start`; `recover` → `RecoveredSessions`, default empty, WP-1.10; `set_max_gui_sessions`, default none, CCR-3.2-11; `set_events(Arc<dyn EventSink>)`, where re-adopted sessions report, default none, fix/m3-app-quit), `SteamAuth`, `LibraryProvider`, `SteamDownloader`, `SteamClientHost`, `SecretStore`, `CatalogSource`, `UpdateSource`, `LinuxRunner` |
| `catalog` | `Catalog`, `CatalogBlob`, `CatalogProblem`, `ArchiveSpec`, `ArchiveFormat`, `ArtifactEntry`, `ProvenanceEntry`, and one file type per `catalog/*.toml` (below) |

The crate root also re-exports `async_trait` and `CancellationToken`, so implementors use the same versions as the traits.

## Serde conventions

Two families, chosen by where a type mainly lives. Every shape is frozen by an insta snapshot in `crates/wtm-model/tests/snapshots/`.

- **Data and persisted types** (catalog files, `wintomac-prefix.toml`, `plan.json`, journals): `snake_case` fields; enum values `kebab-case` (`"crossover-derived"`, `"env-prepend"`, `"via-api"`). Data-carrying enums are internally tagged with `kind` (`op` for `PrefixOp`, `step` for `ChainStep`, `status` for `SourceStatus`, `hosting` for `VulkanHosting`); enums that keep tuple variants are adjacently tagged (`SessionKind`, `Layer`, `DrmKind`: `kind` + `value`; `JobKind`: `kind` + `args`; `WineTool`: `tool` + `args`; `RegData`: `type` + `value`; `RegExpect`: `kind` + `data`).
- **IPC event types** (`CoreEvent` and its children, `CoreError`/`ErrorKind`, `JobState`, `SessionState`, `Outcome`, `GameModeState`, `FocusState`, `StopMode`, `SteamClientState`, `Notice*`, `LogLine`, `ReleaseInfo`, `LinuxRunnerStatus`): `camelCase` variants and fields. `CoreEvent` is tagged `type`, its children `kind`, `JobState`/`SessionState` `state`, so TypeScript gets discriminated unions (`{ type: "job", kind: "progress", … }`).
- **Strings, not structs:** every id, `Digest` (64 lowercase hex), `MacVersion` (`"15.0"`), `DriveLetter` (`"d"`), and the path types serialise as plain strings and are validated when deserialised.
- **Units** (`Bytes`, `Millis`, `Count`) serialise as bare numbers.
- **`Tri`** serialises as `"yes"`, `"no"` or `"unknown"` and also deserialises from a boolean (`true` → `yes`, `false` → `no`), so the catalog can write a measured fact as `gstreamer = true` (ARCHITECTURE §6).
- **Secret env values** (`EnvEntry.secret`) are written as `"<redacted>"` by `Serialize` and printed so by `Debug`; only `EnvSet::to_envp()` yields the real value. A secret entry read back from `plan.json` holds the placeholder.
- **Data-less variants of catalog enums are written `Variant {}`** (`InstallStrategy::EnvOnly {}`, `Translator::Rosetta2 {}`, `WineFlavor::Upstream {}`, `VulkanHosting::DirectMoltenVk {}`, `SourceStatus::UserImported {}`): serde ignores extra keys on an internally tagged *unit* variant even with `deny_unknown_fields`, so `{ kind = "env-only", dirr = "x" }` would otherwise load silently.
- **`outcome.json` (`OutcomeRecord`)** is persisted, so it is not the IPC shape of the types it holds: its keys and values are the `run` output's (`interfaces/cli.md` "run", §16.5): `outcome` = `Outcome::key()` with its data flat (`exit_code`, `signature`, `launcher`), `focus` = `FocusState::key()`, `game_mode` = `GameModeState::key()`, `elapsed_ms`, `spawn_ms` (`serde(into/try_from)` a private wire struct; `from_key`/`from_keys` read them back; unknown keys and values are refused). Snapshots `outcome_record`, `outcome_record_crash`.
- **Machine-readable CLI values** do not come from serde; use the `key()` methods: `Outcome::key()` (`clean_exit`, `no_window`, …), `FocusState::key()` (`frontmost`, `user-active-elsewhere`, `locked`, `cli`, as §19 spells them), `GameModeState::key()`, `SteamClientState::key()` (`login_required`, …; CCR-0.3-1), `Layer::key()` (`recipe:<id>@<rev>`), `DrmKind::key()`, `LaunchModel::key()`. Added at the WP-0.3 merge (contract-changes "WP-0.3" item 8), with the spellings `interfaces/cli.md` froze: `ErrorKind::key()` (`not_found`, `needs_user_action`, …), `SessionState::key()` (`waiting_window`, …), `RejectReason::key()` (`not_installed`, `lane_caps`, …), `SyncMode::key()`, `DownloaderKind::key()`, `Rating::key()`, `ExportMode::key()`.

## IPC typing (`specta` feature)

- Every IPC-facing type derives `specta::Type` behind the feature: the whole `CoreEvent` tree, `CoreError`, the states and outcomes, the ids and units, and the vocabulary the UI shows (`Layer`, `Rejection`, `Tier`, `GfxApi`, `ValidationReport`, …). The list is `ipc_types()` in `tests/specta_export.rs`; add a type there when it starts crossing IPC.
- `Bytes`, `Millis`, `Count` are `specta_typescript::Number` (exact below 2^53). There is no other `u64`/`i64`/`usize` and no float in an IPC type. `SteamId` is a string because SteamID64 exceeds 2^53. Frame times are `u32` thousandths of a millisecond (`p50_milli`).
- Paths never cross IPC (the UI gets `PathRef`s from the core), so the path types, `PlanInputs`, `LaunchPlan`, `ProcessSpec` and friends have no `specta::Type`.
- **Direction (ARCHITECTURE §3.3 "Outputs are `Serialize`-only").** The event types (`CoreEvent`, `JobEvent`, `SessionEvent`, `LibraryEvent`, `SteamEvent`, `ArtifactEvent`, `Notice`, `NoticeLevel`, `NoticeCode`) are pure outputs and derive `Serialize` only. The records they carry that are also persisted and read back (`JobState`, `SessionState`, `Outcome`, `CoreError`/`ErrorKind`/`SpaceShortfall` inside them, `ValidationReport`) and the ids, units and vocabulary that appear in data files keep `Deserialize` for those readers; it is never an IPC input. Core signed this off at the merge (`contract-changes.md`, WP-0.2 item 7; ARCHITECTURE §3.3).
- tauri-specta rc.26 exports with `specta_serde::PhasesFormat`: a struct with an `Option` field becomes `T_Serialize | T_Deserialize` in TypeScript (the field is required on output, optional on input). The split follows serde's attribute rules, not the derives: a `Serialize`-only type splits the same way (`specta_export_phases_split_follows_serde_attributes_not_derives`). `bindings.ts` uses the unified `Format` instead (tauri-specta's `disable_serde_phases`; WP-0.3 item 5, `interfaces/wintomac-core.md`).
- `specta_export_rejects_a_bare_u64` proves the guard: a `u64` field makes the export fail.

## Invariants enforced by the types

| Invariant | Where | Test |
|---|---|---|
| Ids are well formed (no `/`, no `..`, store-specific rules) | `ids` constructors and `Deserialize` | `ids::tests::*` |
| A `UnixPath` is absolute; a `RelPath` cannot climb out; a quoted `"~/…"` is rejected | `paths` | `paths::tests::*` |
| `EnvSet` keys are unique, valid and ordered by first introduction; the last write wins | `EnvSet::set`, `from_entries` (also on deserialise) | `tests/env_props.rs` |
| SIP guard: while any `DYLD_*` key is set, no exec target under `/bin`, `/sbin`, `/usr` (not `/usr/local`), `/System`, and no relative target; lexical and case-insensitive | `EnvSet::check_exec`, `GuardedExec::new` (the only way to pair a program with an env) | `env::tests::sip_guard`, `tests/env_props.rs` |
| `PrefixEnv` is built only from (`InstalledPrefix`, `InstalledRuntime`, `ResolvedRequirements`): runtime digest must match the prefix's, msync needs a msync lane, every `requires` must be resolved, and neither a lane quirk nor a requirement may carry `WINEPREFIX`/`WINESERVER`/`WINEMSYNC` | `PrefixEnv::new` (private fields, no `Deserialize`) | `contract_prefix_handle` |
| msync invariant: `WINEPREFIX`, `WINESERVER`, `WINEMSYNC` keep the prefix's value (or stay absent) for every process; a requirement's `DYLD_*` value may only be prepended to | `PrefixEnv::compose` | `contract_prefix_env_compose_keeps_the_msync_invariant` |
| `winedbg.exe=d` and `winemenubuilder.exe=d` reach every process: an extra `WINEDLLOVERRIDES` (renderer, recipe, a template's `mscoree,mshtml=d`) is merged onto the prefix's (§11.3, later entry wins per DLL); changing a base override is `EnvError::DllOverrideLocked`, an unparsable value `EnvError::BadDllOverrides` | `PrefixEnv::compose`, `DllOverrides::parse_wine_string` | `contract_prefix_env_compose_keeps_the_msync_invariant`, `render::tests::wine_override_string_parses_back` |
| A prefix becomes known to a `PrefixProcesses` only through `attach(prefix, runtime)` (or the implementation's own store); everything else answers `NotFound` for an unknown prefix. `attach` takes the prefix as built so far (a template before its commit marker) | `PrefixProcesses::attach` | the `prefix_processes` contract suite (`attach_makes_a_prefix_known`, …) |
| A `PrefixHandle` pairs a prefix with exactly its own environment | `PrefixHandle::new` | `contract_prefix_handle` |
| A dylib provider's value is `<root>/<subpath>`, then `<root>/<extra_subpath>` for each `extra_subpaths` entry in order, then `append` (CCR-0R.2-1) | `Requirement::resolve` | `runtime::tests::requirement_resolves_extra_subpaths_in_order_before_append`, `contract_resolved_requirements` |
| Tokens never print or serialise | `Secret<T>`, `AuthPoll`'s `Debug` | `secret::tests`, `steam::tests` |
| A secret env value never prints or serialises, and stays secret through `prepend_path`/`append_path`/`overlay` | `EnvEntry`'s `Debug` and `Serialize` | `env::tests::secrets_are_redacted`, `env::tests::path_joins_keep_the_secret_flag` |
| `NoSpace` errors keep both numbers | `CoreError::no_space` → `space` | `error::tests` |
| Cancellation is not an `ErrorKind`: a step returns `CoreError::cancelled()` and the `JobManager` maps it to `JobState::Cancelled` | `JobCx::check_cancelled`, `CoreError::is_cancellation` | `job::tests` |
| `CoreError` stays ≤ 128 bytes (clippy `result_large_err`) | | `error::tests::error_stays_small` |
| An `IconImage` buffer matches its size, edges ≤ 1024 | `IconImage::new` | `icon::tests` |
| A higher layer always wins, a later value from the same layer wins | `Effective::layer_over` | `config::tests` |

## Catalog file types

One type per file, all `deny_unknown_fields`, every file starts with `schema = 1` (`catalog::SCHEMA`). `wtm-catalog` parses the TOML (this crate does no I/O) and should run `Catalog::validate()` in its `build.rs`.

| File | Type | Tables |
|---|---|---|
| `runtimes.toml` | `RuntimesFile` | `[defaults]` → `RuntimeDefaults { drives: DrivePolicyPref }` (optional, `scoped` when absent); `[[runtime]]` → `RuntimeEntry` (→ `RuntimeSpec` via `to_spec()`) |
| `renderers.toml` | `RenderersFile` | `[[artifact]]` → `ArtifactEntry`; `[[renderer]]` → `RendererEntry` (→ `RendererSpec`) |
| `selection.toml` | `SelectionFile` | `[[row]]` → `SelectionRow` with `ChainStep`s (`renderer`, `engine-switch`, `api`) |
| `signatures.toml` | `SignaturesFile` | `[[signature]]` → `SignatureEntry`; `first_match()` applies the §10.5 class order |
| `steam.toml` | `SteamFile` | `[client]`, `[[client_build]]`, `[downloader]`, `[steam_prefix]`, `[cloud]`, `[components]`, `library_location`, optional `[handoff]` → `HandoffCatalog` (bundle ids only, M4) |
| `components.toml` | `ComponentsFile` | `[[component]]` → `ArtifactEntry` |
| `testgames.toml` | `TestgamesFile` | `[[artifact]]`, `[[game]]` (M4: `suites`, `benchmark.reader` → `ResultsReader`, `benchmark.setup`, `benchmark.files` → `BenchFile { path: RelPath, text }`) |
| `macos.toml` | `MacosFile` | `[[entry]]` |
| `launchers.toml` | `LaunchersFile` | `[[launcher]]` (M4: `file_names`, `not_if_pics_args`, `installers`) |
| `redists.toml` | `RedistsFile` | `[[redist]]` (M4: `winetricks`) |
| `winetricks.toml` | `WinetricksFile` | `[[verb]]` → `WinetricksVerb { verb, macos_tested, payloads }` (M4) |

Every artifact list takes `build_input = true` (M4) for an archive only a build step reads; `wtm-fetch`'s `InstallSpec::all` skips it.

`Catalog::validate()` checks: schema versions; unique artifact ids whose kind matches their file; https URLs, non-zero sizes, `first_seen` on `tofu`, no `codesign-anchor-apple` in the catalog; `redistributable = true` only with published source and never for `user_fetched`; resolvable runtime `requires` with `must_reach` and no directory listed twice (`subpath` plus `extra_subpaths`); no `WINEPREFIX`/`WINESERVER`/`WINEMSYNC` in a runtime's `env`, a requirement's `env` or a renderer's `env` (the prefix alone sets them); renderer artifacts declared, no artifact on an `imported`/`user-imported` renderer (hard rule 2: D3DMetal is never downloaded), Vulkan drivers that are `vulkan-driver`s with an `icd`, experimental renderers `user_fetched`, known signature ids; selection rows unique, chain ids known, no experimental or Vulkan-driver renderer in a default chain, fall-through APIs that have a row; the pinned Steam build has a `[[client_build]]`, Steam components are declared in `components.toml` (a `testgames.toml` artifact, though also `component/`, is refused), and no `-cef-enable-debugging`; known artifacts in `macos.toml` and `testgames.toml`; unique launcher and redist ids; (M4) unique winetricks verbs spelled `[A-Za-z0-9_-]+` whose payloads are `format = "file"` `components.toml` artifacts, redists that name a listed verb, and no `build_input` that is also `onboarding`. A worked example of every file is the test fixture under `crates/wtm-model/tests/fixtures/catalog/` (values from `spikes/INVENTORY.md`; the product catalog itself belongs to WP-0.5).

## Deviations from the ARCHITECTURE §4 sketches

Recorded in `contract-changes.md` ("WP-0.2"), item 2. In short: `PrefixEnv::new` takes an `InstalledPrefix` (the prefix's location is not in `PrefixMeta`), `PlanInputs` gains `shim` and carries `prefix: Option<InstalledPrefix>`, internally tagged enums use struct variants where the sketch had tuple variants, and a few additive fields and types (`CoreError::space`, `Count`, `NoticeCode`, `OutcomeRecord`, `GuardedExec`, …).

## M4 Wave 0 additions (contracts A1–A14)

Recorded in `contract-changes.md` ("M4 Wave 0: contracts", section 2). Every new field that reaches `PlanInputs` or a persisted file is `#[serde(default)]` and left out while unset, so older files parse and a plain launch's `inputs_hash` is unchanged (`contract_plan_inputs_hash_is_unchanged_by_m4_fields` pins it); every new IPC output field is optional (`specta(optional)`).

| Item | Where |
|---|---|
| `OutcomeRecord` schema 2: `attempt`, `metrics: OutcomeMetrics` (`SteadyFrames`), flat on disk in the `run` order; `readable_schema` (1 and 2). The HUD log's frame count is `hud_frames` (field, key and `run` key; not `frames`, which a test program prints after `run --exe`'s keys) | `session.rs` (A1; review, section 8) |
| `SessionEvent::Frame { frames, steady }`, `FallbackAdvanced { attempt }`; the three Game Mode meanings in the docs | `event.rs`, `session.rs` (A2) |
| `NativeFeel` seams `cursor_clipping`, `capture_displays`, `keep_desktop_resolution`, `hdr`, `avoid_notch` (`Effective<Option<bool>>`; `Effective::unset`/`is_unset`) | `config.rs` (A3) |
| `LearnKey.renderer_digest`, `PlanInputs.learned_ran`, `LaunchOptions.frame_stats`, `RecordedInputs` (`inputs.json`) | `plan.rs` (A5–A7, A12) |
| `PlanError::RuntimeNotInstalled`, `NoticeCode::InstallingRuntime` | `plan.rs`, `event.rs` (A8) |
| `DisplaysSinceStart`, `ServerDisplays`, `ServerDisplayState`, `PrefixProcesses::server_displays`, `NoticeCode::SteamRestartForDisplays` | `session.rs`, `seams.rs`, `event.rs` (fix/m45-display-change; none is serialised except the notice code) |
| `LibraryFolder`, `steamapps_of`, `steam_install_dos_on` | `steam.rs` (A9) |
| `SpaceCheck`, `JobCx::space`/`with_space`/`preflight_at` | `seams.rs`, `job.rs` (A10) |
| `AppliedState.winetricks`; `PrefixMeta.profile_rev` doc | `prefix.rs` (A11, A14) |
| `LaunchPlan.winetricks`: the config's allowlisted verbs (`EffectiveConfig.winetricks`), which the prefix service runs before the ops through WP-4.3's stage; left out while empty | `plan.rs` (review, section 8) |
| Catalog: `ArtifactEntry.build_input`, `RedistEntry.winetricks`, `WinetricksFile`, `LauncherEntry` markers, `BenchmarkSpec.{reader, setup}`, `TestGame.suites`, `SteamFile.handoff` | `catalog/` (A13) |
| M4.5 polish: `JobEvent::Started.title` and `JobEvent::Step.title` (plain words beside the label and step key); `ArtifactEntry.name`, `RuntimeEntry.name` and `Catalog::artifact_name` (what the app shows for an artifact; `validate` refuses a name with a slash or Wine vocabulary) | `docs/design/contract-changes.md` "M4.5: polish" |
| `BenchmarkSpec.files: Vec<BenchFile>` (`BenchFile { path: RelPath, text: String }`, `deny_unknown_fields`; `serde(default)`, left out while empty): small text files a benchmark adds to its assembled game directory before its `setup` runs (Godot's 20 s scene). Additive, not an IPC type. The refusals (a path listed twice, one an archive's tree has, one under a symlink or a file) live in `wtm_diag::testgames::assemble`, as `TestGameError::AddedFile` | `catalog/testgames.rs` (decision 15 (a), 2026-11-22) |

