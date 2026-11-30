# Interface documents

One file per crate (or per shared surface), written by the work package that owns it (MILESTONES "Ownership rules": each WP owns `docs/design/interfaces/<crate>.md` for the crates it owns). A change to anything these files freeze is a contract change: append a request to [`../contract-changes.md`](../contract-changes.md).

| Document | Surface | Owner |
|---|---|---|
| [`wtm-model.md`](wtm-model.md) | the pure contracts: ids, domain types, catalog types, seam traits, errors, serde and IPC conventions | Core (WP-0.2) |
| [`xtask.md`](xtask.md) | `cargo xtask …` subcommands, `check` steps, the dev lock format | Core (WP-0.1) |
| [`wintomac-core.md`](wintomac-core.md) | the composition root: `CoreApi`, `Core`, `FakeCore`, `JobManager`, `EventBus`, the IPC DTOs and their TypeScript export | Core (WP-0.3) |
| [`cli.md`](cli.md) | every `wintomac` command's `key=value` and `--json` output keys | Core (WP-0.3) |
| [`wtm-catalog.md`](wtm-catalog.md) | the compiled-in catalog: loading, validation, the seed's policy checks | Compat (WP-0.5) |
| [`app.md`](app.md) | the Tauri app: commands (with frozen JS argument names), app-level DTOs, plugins, capabilities, CSP, self-tests, frontend conventions | UI (WP-0.6, WP-1.9) |
| [`wtm-testkit.md`](wtm-testkit.md) | seam fakes, contract suites, fake Wine, `DirectWineExec`, `DevArtifacts`, host checks, leak sweep, expectations, `frontmost-host`, the dev lock helpers | Quality (WP-0.4) |
| [`wtm-it.md`](wtm-it.md) | the Wine integration harness (`WineCase`): per-case wine lock, run dirs, leak sweep | Quality (WP-0.4) |
| [`wtm-pe.md`](wtm-pe.md) | the PE scan: architecture, API and subsystem detection, scan records; the launch-entry guess for an install folder (`guess_entry`, WP-3.9) | Graphics A (WP-1.3a) |
| [`wtm-render.md`](wtm-render.md) | renderer artifacts, derived trees, the D3DMetal importer | Graphics A (WP-1.3a) |
| [`wtm-plan.md`](wtm-plan.md) | the pure planner (`plan()`, `PlanInputs`, explain) and the library service; Steam-aware planning, `reroute_to_steam` and the wined3d-GL frame cap (R30) (WP-3.9) | Graphics B (WP-1.3b, WP-3.9) |
| [`wtm-sys.md`](wtm-sys.md) | the FFI crate: spawn, QoS, kqueue, procinfo, windows, activation, screen lock, clonefile, renamex, lsregister, codesign, disk space, memory, display; translocation (WP-3.8) | Platform (WP-1.4) |
| [`wtm-shim.md`](wtm-shim.md) | the per-game shim writer: bundle layout, `ensure`, signing, registration, pre-warm hook | Platform (WP-1.4) |
| [`wtm-compat.md`](wtm-compat.md) | the recipe schema and `recipes/`, lint, matching, the pure `resolve()` with provenance, the compat index migration | Compat (WP-1.6) |
| [`wtm-store.md`](wtm-store.md) | paths and the data root, `state.sqlite` and its migrations, the jobs journal, receipts and `tree.sha256`, the install commit, startup cleanup, GC, the dev locks (`devlock`) | Store (WP-1.1) |
| [`wtm-fetch.md`](wtm-fetch.md) | install specs from the catalog, resumable downloads, safe extraction, the install transaction and its step-8 hook, `import-local`, the failpoints | Store (WP-1.1) |
| [`wtm-steam.md`](wtm-steam.md) | the Steam web side: VDF and acf, QR auth and the Keychain (`wtm-keyhelper`, `wtm-sys::keychain`), the library chain, PICS, the steamroom and DepotDownloader backends, the core `steam` service | Steam A (WP-1.8a) |
| [`wtm-steam-client.md`](wtm-steam-client.md) | the Windows Steam client in the Steam prefix (`SteamClientHost`: provision with the pin, start/stop/show, repair/rebuild), the localhost package server and pre-fetch, the runtime fast-verify, health read from logs and the registry, the core `steam client …` commands | Steam B (WP-1.8b) |
| [`wtm-runtime.md`](wtm-runtime.md) | runtime providers and `InstalledRuntime` facts on committed store trees, template identity and deadlines, the template canaries and the media pre-warm probe | Team Runtime (WP-1.2) |
| [`wtm-prefix.md`](wtm-prefix.md) | prefixes and templates: offline hives, `BuildTemplate`, clone + meta, drives and user folders, PrefixLink, reconcile, snapshots and rollback, `InPlaceUpgrade`; the core prefix service (`template build`, `prefix …`, the step-8 hook, the composer's step 3, the Steam prefix source) | Team Runtime (WP-1.2) |
| [`wtm-supervisor.md`](wtm-supervisor.md) | PrefixHosts, sessions, the stop ladder and sweep, the classifier, the journal, and the core `sessions` composer behind `run`/`sessions` | Team Supervisor (WP-1.5) |
| [`wtm-diag.md`](wtm-diag.md) | diagnostics: the canary matrix (`tests/wine/expectations.toml` + `risk.toml`), its judge and stored runs, the §18 doctor checks and their host probe, the leak finder and `leaks::kill`, the WindowServer flood watcher; the core `doctor`/`canary` services | Quality (WP-1.7) |
| [`wtm-launchspec.md`](wtm-launchspec.md) | `launch.toml` and the emitted exec spec, the stub reader, the writer, `negotiate()`, the version-0 envelope, `WINTOMAC_STUB_READS`, the archived-stub compatibility harness | Export (WP-3.8) |
| `<crate>.md` | each domain crate's public API and behaviour other teams rely on | the WP that owns the crate |

## What an interface document contains

1. **Owner and status** (which WP, which milestone froze it).
2. **The surface**: public types, functions, commands or files, and what each guarantees.
3. **Invariants** other teams may rely on, each with the test that enforces it.
4. **Conventions** (serde shapes, error mapping, exit codes) where they differ from `wtm-model.md`.
5. **Deviations** from ARCHITECTURE, with the contract-change entry that records them.

Keep them short and factual; ARCHITECTURE stays the design, these files say what the code actually promises.
