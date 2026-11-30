# Proposal C: robust and maintainable wintomac

- **Status:** competing architecture proposal (angle: long-term robustness). Written 2026-11-01.
- **Inputs:** [DECISIONS](../DECISIONS.md) (re-read at writing time: **Open = "None right now"**), [research digest](../research/00-digest.md) and docs 01–08, spikes [01-runtime](../spikes/01-runtime.md), [02-graphics](../spikes/02-graphics.md), [03-steam](../spikes/03-steam.md), [04-native-feel](../spikes/04-native-feel.md), [05-toolchain](../spikes/05-toolchain.md), and [spikes/INVENTORY.md](../../spikes/INVENTORY.md). Where a spike measured something on this Mac, the spike wins over research.
- **Labels:** **[M]** measured by a spike on this Mac; **[V]** verified in research; **[I]** inference or design choice that still needs proof. Every [I] that matters has a test or milestone gate attached.
- `$DATA` = `~/Library/Application Support/wintomac` (production), `~/Library/Application Support/wintomac-dev` for dev builds, or `$WINTOMAC_HOME` (tests always set this to a temp dir).

---

## 0. Summary of the key choices

1. **Many small crates with a checked dependency direction**, not one big `wintomac-core`. A pure contract crate (`wtm-model`) sits at the bottom; only `wtm-sys` may use `unsafe`/objc2; the launch planner and recipe engine are pure functions with no I/O. Each crate is owned by exactly one work package, so parallel worktrees never edit the same file.
2. **Catalog-as-data, code-as-mechanism.** Runtimes, renderers, lane quirks (`SikarugirAppWine11=1`, dylib provider, mandatory `VK_DRIVER_FILES`), the backend selection table, failure log signatures, the pinned Windows Steam client manifest and CEF flags all live in a schema-checked, ed25519-signed catalog. Fixing a pin or a quirk is a data change, not a release.
3. **Content-addressed, immutable, never-moved artifacts.** `artifacts/runtimes/<name>-<ver>-<sha8>/` is installed by a crash-safe transaction (verify sha256 → safe extract into `staging/` → post-verify → atomic rename → read-only → receipt). The Rosetta AOT cache is keyed by path [M], so a stable path is a performance requirement too.
4. **The filesystem is the source of truth; SQLite is a rebuildable index.** Every artifact has `receipt.toml`, every prefix has `wintomac-prefix.toml`. `wintomac doctor --reindex` rebuilds the index from disk after corruption.
5. **A `LaunchPlan` is a pure, serialisable, hashable value.** `plan(PlanInputs) -> LaunchPlan` is deterministic and snapshot-tested. Every session logs its plan JSON, so any launch can be replayed on another Mac (`wintomac replay plan.json`).
6. **Explicit environment by construction.** Wine is always spawned with `env_clear()` and a typed `EnvSet`. `DYLD_*` keys can only be added through a method that refuses SIP-protected exec targets [M: SIP strips `DYLD_*` through `/usr/bin/env`, perl, sh]. The prefix's sync mode is baked into its `PrefixEnv`, so msync mismatches (client rc=1 [M]) cannot happen.
7. **Crash-only supervisor, no daemon.** One `PrefixHost` actor per active prefix owns that prefix's wineserver (started explicitly with the prefix env). Game and server output goes to files, not pipes, so sessions survive a wintomac crash without SIGPIPE; on restart wintomac re-adopts live sessions through a journal plus kqueue `NOTE_EXIT`. Stop is a deadline-bounded ladder: SIGTERM → `wineserver -k` → `killpg` → sweep of any process whose `WINEPREFIX` matches (`KERN_PROCARGS2`). WineDbg is disabled in every template [M: it turns crashes into hangs].
8. **Templates and clones for prefixes.** One settled template per (runtime digest, template revision), created at runtime install (which also pre-warms Rosetta). A game prefix is an APFS clone (≈0.27 s vs 6–9 s `wineboot` [M]). Prefix changes are declarative ops reconciled before each launch, with APFS snapshots before anything risky and one-click rollback.
9. **Renderer installs are four strategies picked by data:** CX `WINEDLLPATH_*` prepend overlays (Sikarugir, nothing touched [M]), add-only `WINEDLLPATH`, a manifest-tracked `system32` symlink set with `=n,b` (upstream/dappermint [M]), or an APFS runtime clone (D3DMetal on dappermint). Artifacts declare their unix arch, so the planner rejects arm64-only KosmicKrisp in x86_64 Wine before launch [M].
10. **The Rosetta cliff is a seam, not a rewrite.** `Translator = Rosetta2 | Fex | NativeArm64`, artifact arch tags, per-runtime templates, and a `SigningIdentity = AdHoc | DeveloperId` seam for the entitlement an ARM64+FEX loader needs. Moving a game across translators is a `FreshWithUserData` prefix migration.
11. **Steam with the fewest logins:** one QR scan in wintomac (`platform_type=1` token, keyless [M]) for library, PICS and downloads; one login inside Valve's Windows client, **deferred until the first Steamworks/SteamStub game**. A second downloader QR (DepotDownloader) is only the fallback if the one-token Rust downloader does not pan out. Game files live in one shared library folder outside any prefix, so the Steam prefix is disposable. The client build is pinned through a localhost package server plus `steam.cfg` [M].
12. **Exports:** M1 LaunchServices + exec stub [M: Game Mode on]. Standalone exports embed a *frozen* plan, an APFS-cloned runtime and template, and seed the prefix on first run (with moved-bundle detection). Linked exports are thin pointers that ask the installed wintomac (`wintomac-cli export-prepare`) for a fresh plan, so the shared Steam prefix stays the single source of truth. Linked exports pin their runtime against garbage collection.
13. **Honest security model:** drive scoping and real (not linked) user folders stop accidents, privacy leaks and TCC prompts. They are not a sandbox, and the UI never says they are. Every download must match a sha256 in the signed catalog; installer scripts shipped inside packages are never run.
14. **Testing runnable on this Mac:** pure unit tests, a fake `wine`/`wineserver` binary for supervisor tests, a serialised Wine integration tier driven by the spike test apps (with leak checks after each case), fault-injection chaos tests for every transaction, no-account real games for E2E, and Metal-HUD benchmarks that refuse to run while the screen is locked [M].
15. **Milestones** M0 (contracts) → M1 (run a test app robustly) → M2 (local library, auto-selection, recipes, Game Mode) → M3 (Steam) → M4 (export) → M5 (hardening, updates, migration) → M6 (self-built CX lane) → M7 (M-Linux) → M8 (ARM64 lane), with 10 work packages that own disjoint paths.

---

## 1. Design principles for this angle

1. **Make invalid states unrepresentable.** Sync mode, lane capabilities, renderer arch and `DYLD_*` safety are checked by types or by the planner, not remembered by people. Each rule below traces back to a failure a spike actually hit.
2. **Pure core, thin shell.** Decisions (what to run, with which env, which renderer, which recipe values) are pure functions over data. I/O crates carry out the decisions. That makes the expensive-to-test parts (Wine, Steam, GPUs) a small surface.
3. **Data over code for anything upstream can change.** Quirks, pins, flags, selection rules, log signatures, Steam client builds. The catalog has a schema version and migrations.
4. **Immutable artifacts, disposable prefixes, durable user data.** Runtimes never change in place. Prefixes can always be rebuilt from template + recipe + user data. Saves and game files are kept apart from both.
5. **Crash-only software.** Every multi-step operation is a journaled sequence of idempotent steps. Killing wintomac at any instant (including a forced power-off, as happened on this Mac today) leaves a state that the next start either resumes or cleanly rolls back.
6. **Fail fast and loudly.** Hard deadlines on every child process, WineDbg disabled, typed errors with a `kind`, and failure signatures matched from data. A hang is treated as a failure, never as a wait.
7. **Process hygiene is a product feature.** The only freeze seen on this Mac happened with leaked Wine GUI processes from several prefixes alive at once [M: spike 02 §0]. wintomac owns every wineserver it starts and proves after each session that nothing is left.
8. **Provenance everywhere.** Every effective setting records the layer that set it. Every artifact records URL, digest, licence and source pointer. Every session records the plan hash. "Why did it do that?" always has an answer in the UI and in diagnostics.
9. **Seams where the future is uncertain, YAGNI elsewhere.** Seams for the translator, runtime provider, launch model, Steam downloader, library source, secret store, catalog source, Linux runner, drive policy and TCC attribution. No plugin system and no scripting.
10. **One code path for app, CLI and tests.** The CLI drives every core operation, so every feature can be tested headless and scripted in CI.

---

## 2. Measured facts that drive this design

| Fact (source) | Design consequence |
|---|---|
| Sikarugir needs `SikarugirAppWine11=1` or `ntdll.so` `_exit(1)`s; needs `DYLD_FALLBACK_LIBRARY_PATH` to the Gcenx 11.21 `lib/` reaching **both** `wine` and `wineserver`; needs `VK_DRIVER_FILES` for any Vulkan [M 01 Q1, 02 §8] | Lane quirks are catalog data (`env`, `requires` with `must_reach`). Dylib provider is a declared artifact dependency |
| SIP strips `DYLD_*` when exec passes through `/usr/bin/env`, `/usr/bin/perl`, `/bin/sh` [M 02 §2, 03 Q1] | `EnvSet::dyld()` + spawner assertion: never exec a SIP path when `DYLD_*` is present; spawn Wine directly with `Command::env_clear()` |
| msync is a per-wineserver property; a client without `WINEMSYNC` against a msync server exits rc=1 silently [M 01 Q5] | `SyncMode` lives in prefix metadata; the only way to get env for a prefix is `PrefixEnv`, which includes it |
| esync does not exist on any lane; `WINEESYNC=1` is only a D3DMetal hint [M 01 Q5] | `SyncMode = Msync \| Server`; `esync_hint: bool` is a renderer env, not a sync mode |
| Rosetta AOT cache is keyed by path (hard links and clones at a new path are re-translated: +8–40 s) [M 01 Q2] | Content-addressed install paths that never move; template boot at install pre-warms; exports run a "prepare" step and detect moves |
| APFS clone of a template: 0.27 s; fresh warm `wineboot -i`: 5.7–9.5 s + ~4 s settle [M 01 Q6] | Prefix creation is a clone. "Add game" is instant |
| 10–16 registry values name the runtime path; `drive_c/users/<u>/{Desktop,Documents,...}` are absolute symlinks into `$HOME` [M 01 Q6] | Runtime-path fixup op; user folders become real directories by default (privacy, portability, no TCC) |
| `WINEDLLPATH` is searched after `lib/wine`; `WINEDLLPATH_PREPEND` exists nowhere; Sikarugir has `WINEDLLPATH_{D3DMETAL,CNCD,D9VK,DXVK,DXMT}` true prepends with a launcher skip list [M 01 Q4, 02 §8] | Four renderer install strategies; strategy chosen from lane caps |
| WineDbg attaches on crash and hangs the process until killed (6+ times) [M 01 Q4, 02 §5] | `winedbg.exe=d` in base overrides + AeDebug disabled in templates + watchdog |
| MoltenVK 1.4.0 (Gcenx-bundled) breaks every 32-bit Vulkan-based path; 1.4.2 fixes them [M 02 §2–3] | MoltenVK is a pinned renderer component selected with `VK_DRIVER_FILES` on every lane that has a loader |
| D3D9: DXVK d9vk fails on stock MoltenVK (`geometryShader`); wined3d's Vulkan renderer is clean on all lanes [M 02 §3, §9] | D3D9 default = wined3d-vk; selection table is data so this correction was a one-line change |
| KosmicKrisp SDK build is arm64-only and lacks `geometryShader` [M 02 §2] | Artifacts carry `unix_arch`; planner rejects mismatches; KK is an ARM64-lane renderer |
| Sikarugir's winemac rejects GL 3.2+ core contexts without the forward-compatible bit; WineMetalGL fixes it [M 02 §8, §10] | Lane cap `gl_core_requires_forward_compat` routes GL ≥3.2 to WineMetalGL on that lane |
| dappermint `winecx-gptk` has `minos 26.0` [M INVENTORY] | Artifact `min_macos`; the planner excludes it on macOS 15–25 |
| Upstream 11.21 32-bit wined3d crashes 12/26 runs [M 01 Q6] | Routing rule in data: no 32-bit wined3d on the upstream lane |
| Game Mode needs one pid with Identified+Frontmost+FullScreen grants; a loader copy as `CFBundleExecutable` of a shim, spawned directly, gets it (M2); an exec stub with a wait gets it for LaunchServices launches (M1); the loader's embedded plist is ignored [M 04 §1] | `LaunchModel = DirectShim \| LaunchServicesStub`; a `wtm-shim` bundle writer shared by library and export |
| Quit Apple Events need Automation consent (-1744) [M 04 §1.4] | Stop uses signals and `wineserver -k`, never Apple Events |
| macOS relaunched a fullscreen test bundle at login after the forced reboot [M 04 §1.6] | Export stub refuses login relaunches |
| Metal HUD per-frame lines arrive on the game's stderr; frame times are throttled while the screen is locked [M 02 §1, 04 §3.2] | Session log parser computes frame stats; bench harness checks `CGSSessionScreenIsLocked` |
| Windows Steam client runs on Sikarugir, QR login page renders in 6 s, ~2.2 GB / ~5% of a core idle; `steam.cfg` blocks updates; old builds installable via `-overridepackageurl` + HTTP/1.1 localhost server [M 03 Q1] | Steam client is a pinned catalog component; start on demand, stop when idle |
| QR auth with `platform_type=1` works keyless; DepotDownloader stores an unencrypted `account.config` under `$HOME` and never writes acf [M 03 Q2–Q3] | One-token auth module; DepotDownloader only under a wintomac-owned 0700 HOME; our own acf writer |
| tauri-specta rc.26 triple only; no `u64`/`f64` in IPC; Tauri's DMG step opens Finder windows [M 05] | IPC type rules; `bundle.targets = ["app"]` in every dev/agent build |

---

## 3. Cargo workspace and module layout

### 3.1 Tree (real paths)

The repo today is a single package (`Cargo.toml`, `src/main.rs`). M0 converts it to a virtual workspace and moves `src/main.rs` into `crates/wintomac-cli/`.

```
wintomac/
├── Cargo.toml                    virtual workspace, resolver 3, edition 2024, [workspace.dependencies] pre-populated (WP0)
├── rust-toolchain.toml           channel = "1.99"
├── .cargo/config.toml            [env] MACOSX_DEPLOYMENT_TARGET="15.0"; [alias] xtask
├── deny.toml                     cargo-deny: GPL-3.0-compatible licences only, advisories, banned crates
├── xtask/                        cargo xtask {check, deps, bindings, catalog, recipes, testapps, bench}
├── catalog/                      signed data, compiled into catalog-<rev>.toml(.minisig)
│   ├── schema/catalog.schema.json
│   ├── runtimes.toml             (WP2)   wine lanes, quirks, requires, caps
│   ├── renderers.toml            (WP3)   DXMT, DXVK-macOS, MoltenVK, WineMetalGL, cnc-ddraw, experimental tier
│   ├── selection.toml            (WP3)   API x bitness -> renderer chain, lane routing rules
│   ├── signatures.toml           (WP4)   log/exit signatures -> outcome class
│   ├── steam.toml                (WP5)   pinned client manifests, CEF flags, DepotDownloader pin
│   ├── components.toml           (WP1)   winetricks, testapps, sik-deps (later)
│   └── macos.toml                (WP8)   known-good / known-broken macOS builds per artifact
├── recipes/                      (WP6)   CC0 TOML: steam/<appid>.toml, other/<slug>.toml, engines/<engine>.toml
├── testapps/                     (WP8)   moved from spikes/testapps (mingw sources, Makefile, SHA256SUMS)
├── crates/
│   ├── wtm-model/        (WP0)   pure types + seam traits; serde; optional `specta` feature. NO tokio, NO I/O
│   ├── wtm-sys/          (WP4)   the only crate allowed `unsafe`: clonefile, renamex_np(RENAME_SWAP), kqueue NOTE_EXIT,
│   │                               proc_pidinfo, KERN_PROCARGS2, notify(3), NSActivity, NSRunningApplication.activate,
│   │                               CGWindowList owner/bounds, CGSSessionScreenIsLocked, flock, Keychain
│   ├── wtm-store/        (WP1)   path layout, receipts, prefix-meta files, SQLite index (WAL, migrations), job journal,
│   │                               cross-process locks, GC refcounts, staging cleanup
│   ├── wtm-fetch/        (WP1)   resumable downloads (Range/If-Range), sha256 streaming, mirror failover,
│   │                               safe extraction (tar.xz/gz/zst, zip, 7z), ExtractPolicy, derived artifacts
│   ├── wtm-catalog/      (WP1)   catalog schema types, signature check (minisign-verify), channels, local import
│   ├── wtm-runtime/      (WP2)   RuntimeProvider impls, lanes, Translator, InstalledRuntime (loader/ntdll/env facts)
│   ├── wtm-prefix/       (WP2)   templates, clone, fixups, PrefixOp reconcile, offline .reg hive editor, snapshots,
│   │                               migrations, drive and user-dir policy
│   ├── wtm-pe/           (WP3)   PE/ELF/Mach-O scan: imports + delay imports, side files, engine, DRM (.bind, steam_api),
│   │                               anti-cheat markers, icons (RT_GROUP_ICON)
│   ├── wtm-render/       (WP3)   renderer specs -> InstallStrategy; builtin-marking derivation; D3DMetal import validator
│   ├── wtm-plan/         (WP3)   PURE: selection, lane routing, precedence, env assembly, LaunchPlan, fallback cursor
│   ├── wtm-compat/       (WP6)   recipe schema + PURE layering engine with provenance; compat bundle; ProtonDB side-car
│   │                               and live client; learned-results store API
│   ├── wtm-supervisor/   (WP4)   PrefixHost actors, wineserver ownership, sessions, journal re-adoption, stop ladder,
│   │                               sweeper, outcome classifier, log capture, Metal HUD parser, WineExec impl
│   ├── wtm-shim/         (WP4)   bundle writer: Info.plist, icon, loader clone + ntdll.so link, ad-hoc codesign,
│   │                               lsregister, .metadata_never_index; internal M2 shims
│   ├── wtm-steam/        (WP5)   auth (QR, tokens), library (Web API, CM fallback), PICS, downloaders, acf writer,
│   │                               Steam prefix host, pinned-client package server, health from client logs
│   ├── wtm-export/       (WP7)   export planner (mode resolution), standalone/linked layouts, licence bundle, re-export swap
│   ├── wtm-launchspec/   (WP7)   std-only: the frozen exec spec format shared by stub and exporter
│   ├── wtm-diag/         (WP8)   doctor checks, canary runner, diag bundle, redaction
│   ├── wtm-linux/        (WP10)  LinuxRunner seam; v1: detection + steamac hand-off
│   ├── wtm-testkit/      (WP8)   fake wine/wineserver binary, fake HTTP fixtures, seam fakes, GUI-lock helper
│   ├── wtm-it/           (WP8)   Wine integration + chaos tests (feature-gated, serialised)
│   ├── wintomac-core/    (WP0)   composition root: Core, JobManager, EventBus, api/<domain>.rs DTOs (owned by domain WPs)
│   ├── wintomac-cli/     (WP0)   bin "wintomac": src/cmd/<domain>.rs owned by domain WPs
│   └── wintomac-stub/    (WP7)   std-only exec stub for exported .apps (~0.3 MB [M 05])
├── app/                  (WP9)   SvelteKit 3 SPA (vite.config.ts only), Vitest
│   └── src-tauri/        (WP9)   wintomac-app: thin async commands -> Core API; ChannelSink; sidecars: stub, cli
└── docs/design/          interface notes per WP: docs/design/interfaces/<wp>.md
```

### 3.2 Dependency rules (enforced, not hoped for)

```
wtm-model  <-  wtm-sys  <-  wtm-store  <-  wtm-fetch  <-  wtm-catalog
                                  ^               ^             ^
    wtm-pe, wtm-compat (pure, model only) ---------+-------------+
    wtm-plan (pure: model + catalog types + compat types; no tokio, no fs)
    wtm-runtime, wtm-render  ->  store, fetch, catalog
    wtm-prefix               ->  runtime, store, model::WineExec (trait, not supervisor)
    wtm-supervisor           ->  prefix, runtime, sys, plan types
    wtm-shim                 ->  sys, runtime
    wtm-steam                ->  supervisor (via traits), prefix, fetch, compat types
    wtm-export               ->  shim, plan, launchspec
    wintomac-core            ->  everything above;   wintomac-cli / app/src-tauri -> wintomac-core only
    wintomac-stub            ->  wtm-launchspec only (std-only, zero deps)
```

- `cargo xtask deps` reads `cargo metadata` and fails on any edge not in the allow-list above, on any Tauri dependency outside `app/src-tauri` [V 07], and on tokio in `wtm-model`/`wtm-plan`/`wtm-compat`/`wtm-pe`.
- Every crate except `wtm-sys` has `#![forbid(unsafe_code)]`.
- `wtm-prefix` needs to run `wineboot` and `reg`, but must not depend on the supervisor. It calls the `WineExec` trait from `wtm-model`; the supervisor implements it. This cuts the only natural cycle.
- `app/src-tauri` stays out of `default-members`, so `cargo build` / `cargo nextest run` need neither Node nor a built stub [M 05]. The `build.rs` placeholder for the missing `externalBin` is kept [M 05].

---

## 4. Core domain model (Rust sketches, `crates/wtm-model/src/`)

IPC-facing ids are strings or `u32` (specta forbids `u64` [M 05]); internal ids may be richer.

### 4.1 Identity and provenance (`ids.rs`, `provenance.rs`)

```rust
pub struct GameId(String);          // "steam:588430" | "local:<uuid>" | later "gog:..", "epic:.."
pub struct ArtifactId(String);      // "wine.cx.sikarugir"
pub struct ArtifactRef { pub id: ArtifactId, pub version: String, pub sha256: Digest }   // exact pin
pub struct PrefixId(String);        // "g-<gameid-slug>-<rt8>" | "steam-<acct8>-<rt8>" | "tmpl-<rt8>-r<rev>"
pub struct SessionId(String);       // ULID
pub struct JobId(u32);
pub struct Digest(pub [u8; 32]);    // sha256; Display = hex

pub struct Provenance {
    pub urls: Vec<String>,          // upstream first, then mirrors
    pub verification: Verification, // UpstreamDigest | PublishedChecksumFile | Tofu{first_seen: Date}
    pub licence: Spdx,              // "LGPL-2.1-or-later", "MIT", "Apple-GPTK-EA18380", ...
    pub source: SourceStatus,       // Published{urls} | Missing{note} | UserImported
    pub redistributable: bool,      // false for D3DMetal, AGPL+Apple-MSC MoltenVK fork, unknown-licence builds
}
```

### 4.2 Games and library sources (`game.rs`)

```rust
pub struct Game {
    pub id: GameId,
    pub title: String,
    pub sources: Vec<LibrarySource>,            // one game can come from several stores
    pub builds: Vec<GameBuild>,                 // what exists upstream, per platform
    pub install: Option<Installation>,          // what is on disk
    pub preference: SourcePreference,           // default MacNative > Windows > Linux; user may override per game
    pub user: UserGameSettings,                 // overrides layer for the recipe engine
}

pub enum LibrarySource {
    Steam { appid: u32, account: SteamAccountRef, owned_via: OwnershipEvidence },
    Local { added_at: Timestamp, picked_path: UnixPath },
    // seam: Gog { id }, Epic { namespace }, ... (legendary/gogdl subprocesses later)
}

pub struct GameBuild { pub platform: Platform, pub arches: Vec<CpuArch>, pub drm: DrmKind, pub origin: BuildOrigin }
pub enum Platform { MacOs, Windows, Linux }
pub enum DrmKind { None, Steamworks, SteamStub, Denuvo, ThirdPartyLauncher(LauncherKind), Unknown }

pub struct Installation {
    pub platform: Platform,
    pub root: UnixPath,                         // e.g. $DATA/steam/library/steamapps/common/<installdir>
    pub entry: EntryPoint,                      // exe relative to root, args, working dir
    pub fingerprint: BuildFingerprint,          // keys learned results and recipe pins
    pub scan: Option<ApiProfile>,               // from wtm-pe
}
pub struct BuildFingerprint { pub steam_buildid: Option<u32>, pub exe_sha256: Option<Digest>, pub pe_stamp: Option<(u32, u32)> }
```

### 4.3 Runtimes, lanes and the translator (`runtime.rs`)

```rust
pub struct RuntimeSpec {                        // catalog entry
    pub artifact: ArtifactRef,
    pub lane: LaneId,                           // "cx" | "upstream" | later "cx-selfbuilt", "cx-arm64"
    pub flavor: WineFlavor,                     // Upstream | CrossOverDerived{cx: String} | SelfBuilt{recipe_rev}
    pub wine_version: String,
    pub translator: Translator,
    pub unix_arch: CpuArch,                     // x86_64 today
    pub layout: RuntimeLayout,                  // root, bin, loader, ntdll, wineserver, lib_wine, share
    pub caps: LaneCaps,
    pub quirks: Vec<EnvQuirk>,                  // e.g. SikarugirAppWine11=1
    pub requires: Vec<Requirement>,             // e.g. dylib provider (artifact + subpath + must_reach)
    pub vulkan: VulkanHosting,                  // Loader{icd_required} | DirectMoltenVk (cxg) | None
    pub min_macos: MacVersion, pub max_macos: Option<MacVersion>,
    pub provenance: Provenance,
}
pub enum Translator { Rosetta2, Fex { build: ArtifactRef }, NativeArm64 }
pub struct LaneCaps {
    pub msync: bool,
    pub cx_prepend_vars: BTreeSet<CxVar>,       // DXMT, DXVK, D9VK, D3DMETAL, CNCD
    pub macdrv_functions: bool,                 // can host DXMT / D3DMetal
    pub winebus: BTreeSet<HidBackend>,          // Sdl2, IoHid
    pub gl_core_requires_forward_compat: bool,
    pub gstreamer: bool,
    pub self_contained: bool,
}
pub struct InstalledRuntime { pub spec: RuntimeSpec, pub root: UnixPath, pub receipt: Receipt }
impl InstalledRuntime {
    pub fn loader(&self) -> UnixPath;           // what shims clone (spike 04: not bin/wine)
    pub fn ntdll(&self) -> UnixPath;
    pub fn base_env(&self, deps: &ResolvedRequirements) -> EnvSet;   // quirks + DYLD provider + PATH
}
```

### 4.4 Renderers (`render.rs`)

```rust
pub struct RendererSpec {
    pub artifact: Option<ArtifactRef>,          // None for Wine builtins (wined3d-gl, wined3d-vk, vkd3d, Apple GL)
    pub kind: RendererKind,
    pub apis: BTreeSet<GfxApi>,                 // D3D8, D3D9, D3D10, D3D11, D3D12, OpenGL, Vulkan, DDraw
    pub bitness: BTreeSet<Bitness>,             // X86, X64
    pub pe_flavours: PeFlavours,                // Builtin-marked dir and/or native PE dir
    pub unix_arch: Option<CpuArch>,             // Some(Arm64) for KosmicKrisp SDK build -> rejected on x86_64 lanes
    pub needs: LaneCapsReq,                     // e.g. macdrv_functions for DXMT/D3DMetal
    pub vulkan_driver: Option<VulkanDriverReq>, // MoltenVk{min: "1.4.2"} | MoltenVkFork | KosmicKrisp
    pub tier: Tier,                             // Stable | Experimental (opt-in) | UserImported
    pub env: Vec<EnvQuirk>, pub dll_overrides: DllOverrides,
}
pub enum InstallStrategy {
    EnvPrepend { var: CxVar, dir: UnixPath },                      // Sikarugir WINEDLLPATH_DXMT=...
    AddOnlyPath { dir: UnixPath },                                 // WINEDLLPATH for new DLL names (winemetalgl)
    PrefixLink { links: Vec<DllLink>, overrides: DllOverrides },   // symlinks in system32/syswow64 + n,b; manifest
    RuntimeClone { mutations: Vec<RuntimeMutation> },              // D3DMetal on dappermint
    EnvOnly,                                                       // WINE_D3D_CONFIG=renderer=vulkan, etc.
}
```

### 4.5 Prefixes (`prefix.rs`)

```rust
pub struct PrefixMeta {                         // $DATA/prefixes/<id>/wintomac-prefix.toml
    pub schema: u32,
    pub id: PrefixId,
    pub role: PrefixRole,                       // Game(GameId) | SteamClient{account} | Template | Export{bundle_id}
    pub runtime: ArtifactRef,                   // bound runtime build; changing it is a migration
    pub sync: SyncMode,                         // invariant for the prefix lifetime
    pub template: TemplateId,
    pub drives: DrivePolicy,                    // Scoped{map} | Open (z: -> /)
    pub user_dirs: UserDirPolicy,               // RealDirs (default) | LinkedToHome{which}
    pub overlay: OverlayManifest,               // what PrefixLink placed, with original-file backups
    pub applied: AppliedState,                  // hash of registry/file ops last reconciled
    pub runtime_path_at_fixup: UnixPath,        // detects relocation (exports, moved bundles)
    pub created: Timestamp, pub migrated_from: Option<ArtifactRef>,
}
pub enum SyncMode { Msync, Server }
pub struct PrefixEnv(EnvSet);                   // only constructible from (PrefixMeta, InstalledRuntime)
```

### 4.6 Recipes and effective configuration (`config.rs`; schema in `wtm-compat`)

```rust
pub enum Layer { Global, Engine(EngineId), Recipe { id: String, rev: String }, Variant(u16), Learned, User }
pub struct Effective<T> { pub value: T, pub layer: Layer, pub origin: Origin }   // Origin = file + key path
pub struct EffectiveConfig {                    // output of wtm-compat::resolve()
    pub lane: Effective<LanePreference>,
    pub sync: Effective<SyncMode>,
    pub graphics: GraphicsPrefs,                // per-API chains, vulkan_driver, vendor_override, max_fps, ...
    pub env: Vec<Effective<EnvEntry>>,
    pub dll_overrides: Vec<Effective<DllOverride>>,
    pub registry: Vec<Effective<RegOp>>, pub files: Vec<Effective<FileEdit>>,
    pub launch: Effective<LaunchArgs>, pub needs_steam_client: Effective<bool>,
    pub native_feel: NativeFeel,                // retina, logpixels, option_as_alt, command_as_ctrl, advertise_avx
    pub known_issues: Vec<IssueFlag>, pub tested: Vec<TestRecord>,
}
```

### 4.7 The launch plan (`plan.rs`)

```rust
pub struct LaunchPlan {
    pub plan_version: u32,
    pub kind: SessionKind,                      // Game | SteamClient | Tool(WineTool) | Canary(CanaryId)
    pub game: Option<GameId>,
    pub runtime: ArtifactRef, pub translator: Translator,
    pub prefix: PrefixId, pub sync: SyncMode,
    pub chain: Vec<RendererChoice>, pub chosen: u8,         // full fallback chain, cursor
    pub rejected: Vec<Rejection>,                           // candidates dropped, with reasons
    pub program: Program,                       // exe as DOS path (D:\..) + args + cwd
    pub launch_model: LaunchModel,              // DirectShim{shim} | LaunchServicesStub{bundle} | Plain
    pub env: EnvSet,                            // complete, ordered, each entry with provenance; nothing inherited
    pub prefix_ops: Vec<PrefixOp>,              // reconcile before spawn: overlay links, registry, file edits
    pub deadlines: Deadlines,                   // first_window, exit_grace, stop ladder steps
    pub steam: Option<SteamNeeds>,              // client ready (ActiveProcess), SteamAppId/SteamGameId
    pub concurrency: ConcurrencyClass,          // GuiSession | Headless
    pub provenance: PlanProvenance,             // catalog_rev, recipe_rev, artifact_set_hash, inputs_hash
}
pub enum PlanError { NoViableRenderer { api: GfxApi, rejected: Vec<Rejection> }, LaneConflict { .. },
                     ArtifactMissing(ArtifactId), SyncConflict { .. }, MacosTooOld { .. }, ... }
// wtm-plan: pub fn plan(inputs: &PlanInputs) -> Result<LaunchPlan, PlanError>;           // pure
//           pub fn advance(plan: &LaunchPlan, outcome: &Outcome) -> Advance;            // pure: Retry(plan) | GiveUp(reason)
```

`Rejection` records *why* each candidate was dropped (missing import, arch mismatch, lane cap, macOS too old, experimental tier off, licence policy). The UI shows this list under "Why this renderer?".

### 4.8 Jobs and sessions (`job.rs`, `session.rs`)

```rust
pub enum JobKind {
    InstallArtifact(ArtifactId), VerifyArtifact(ArtifactId), UninstallArtifact(ArtifactId), ImportLocal(UnixPath),
    ImportGptk(UnixPath), CreateTemplate(ArtifactRef), CreatePrefix(GameId), MigratePrefix(PrefixId, MigrationKind),
    ScanGame(GameId), SteamRefreshLibrary, SteamInstall(u32), SteamUpdate(u32), SteamProvisionClient,
    Export(GameId, ExportRequest), CompatRefresh, CatalogUpdate, RunCanaries(CanaryScope), BuildDiagBundle(DiagScope),
}
pub struct Job { pub id: JobId, pub kind: JobKind, pub state: JobState, pub steps: Vec<StepRecord>,
                 pub locks: Vec<ResourceLock>, pub created: Timestamp, pub updated: Timestamp }
pub enum JobState { Queued, Running { step: u16, of: u16, progress: Progress }, Succeeded,
                    Failed { error: CoreError, retryable: bool }, Cancelled, Interrupted /* found after crash */ }
pub enum ResourceLock { Prefix(PrefixId), Artifact(ArtifactId), SteamPrefix, SteamAccount, DiskBytes(u64), Gui }

pub struct Session { pub id: SessionId, pub plan_hash: Digest, pub prefix: PrefixId, pub pids: SessionPids,
                     pub state: SessionState, pub log_dir: UnixPath, pub started: Timestamp }
pub enum SessionState { Starting, Running { window_seen: bool, game_mode: GameModeState }, Stopping, Exited(Outcome) }
pub enum Outcome { CleanExit(i32), Crash { code: i32, signature: Option<SignatureId> }, NoWindow, Hung,
                   StoppedByUser, LauncherHandoff, Orphaned /* reconciled after a wintomac crash */ }
```

### 4.9 Seam traits (`seams.rs`), each with a fake in `wtm-testkit`

```rust
pub trait RuntimeProvider { fn id(&self) -> &'static str; fn offers(&self, cat: &Catalog) -> Vec<RuntimeSpec>;
    async fn provision(&self, spec: &RuntimeSpec, ctx: &JobCtx) -> Result<InstalledRuntime, CoreError>; }
pub trait WineExec { async fn run_tool(&self, prefix: &PrefixHandle, tool: WineTool, deadline: Duration) -> Result<ToolOutput, CoreError>; }
pub trait LaunchModelDriver { async fn start(&self, plan: &LaunchPlan, io: &SessionIo) -> Result<StartedProcess, CoreError>; }
pub trait SteamAuth { async fn begin_qr(&self) -> Result<QrChallenge>; async fn poll(&self, c: &QrChallenge) -> Result<AuthPoll>; async fn access_token(&self, acct: &SteamAccountRef) -> Result<Secret<String>>; }
pub trait LibraryProvider { async fn owned(&self, acct: &SteamAccountRef) -> Result<Vec<OwnedApp>>; }
pub trait SteamDownloader { fn capability(&self) -> DownloaderCaps; async fn install(&self, req: &DepotRequest, ctx: &JobCtx) -> Result<DepotResult>; }
pub trait SecretStore { fn put(&self, k: &SecretKey, v: &Secret<String>) -> Result<()>; fn get(&self, k: &SecretKey) -> Result<Option<Secret<String>>>; fn delete(&self, k: &SecretKey) -> Result<()>; }
pub trait CatalogSource { async fn latest(&self, channel: Channel) -> Result<SignedCatalog>; }
pub trait LinuxRunner { fn availability(&self) -> LinuxRunnerStatus; async fn launch(&self, req: &LinuxLaunch) -> Result<StartedProcess>; }
pub trait EventSink: Send + Sync + 'static { fn emit(&self, e: CoreEvent); }
```

---

## 5. Disk layout and durable state (`wtm-store`)

```
$DATA/
  catalog/            catalog-<rev>.toml + .minisig (bundled baseline copied on first run; verified updates)
  artifacts/
    runtimes/<name>-<ver>-<sha8>/          read-only tree + receipt.toml (+ tree.sha256 for verify)
    renderers/<name>-<ver>-<sha8>/
    components/<name>-<ver>-<sha8>/        DepotDownloader, winetricks, testapps, sik-deps (later)
    imported/d3dmetal/<ver>-<sha8>/        user's GPTK redist/ + License.rtf, unmodified
    derived/<transform>-<inputsha8>/       e.g. builtin-marked dxgi.dll/d3d9.dll (17-byte write at 0x40 [M])
  downloads/          <sha256>.part (resumable) and <sha256>.archive (cache kept while the artifact is installed)
  staging/<ulid>/     extraction scratch; anything here at startup is deleted
  templates/<rt8>-r<rev>/                  settled template prefix + wintomac-prefix.toml (role = Template)
  prefixes/<prefix-id>/                    pfx/ + wintomac-prefix.toml + .snapshots/<ts>/ (APFS clones)
  shims/              <game-id>-<rt8>.app (internal M2 bundles) + .metadata_never_index
  steam/
    accounts/<acct8>/                      dd-home/ (0700, DepotDownloader HOME), steamroom/ state
    library/steamapps/                     common/<installdir>/, appmanifest_<id>.acf  (shared, outside prefixes)
    pkgcache/<client-build>/               pinned Windows client packages, verified by sha2
  exports/<bundle-id>/                     prefix/, logs/, export-state.toml (prefix for an exported game)
  compat/             recipes-<rev>.json(.minisig), protondb-<yyyymm>.json, protondb-live/ (ETag cache)
  cache/art/          hashed Steam art
  locks/              <resource>.lock (flock), shared by app, CLI and stubs
  bin/wintomac-cli    symlink refreshed at every app start (linked exports use it)
  state.sqlite        index: library, jobs journal, sessions, learned results (WAL, rusqlite_migration)
~/Library/Logs/wintomac/
  app.log*            tracing, rolling; also os_log via tracing-oslog
  sessions/<game>/<ts>/  plan.json, env.redacted, wine.log, wineserver.log, hud.csv, outcome.json
~/Applications/wintomac/   default export destination (user-writable, indexed by Spotlight and Launchpad)
```

Rules:

1. **Filesystem first.** `receipt.toml` (catalog entry snapshot, digest, install time, tree hash) and `wintomac-prefix.toml` make the disk self-describing. `state.sqlite` holds only what can be rebuilt (or, for learned results and the job journal, what can be lost without harm). `wintomac doctor --reindex` rescans.
2. **Content-addressed names.** `<sha8>` is the first 8 hex digits of the archive sha256. A new build is a new directory; nothing is upgraded in place. That also keeps the Rosetta AOT cache warm [M 01 Q2].
3. **Cross-process locks.** `flock` on `locks/<resource>.lock` around every mutation of a prefix, artifact, the Steam prefix or the Steam account. The single-instance plugin covers duplicate app instances, but the CLI and export stubs run concurrently with the app.
4. **Refcounted GC.** An artifact is collectable only when no prefix, template, linked export or pending job references it. Linked exports register in `exports` (SQLite) and in a marker file inside their bundle, so a lost index cannot orphan them.
5. **APFS required for clones.** `wtm-sys::clonefile` falls back to a copy (with a warning and a disk-space check) when `$DATA` or an export destination is not APFS, for example an exFAT external drive.
6. **Schema versions everywhere** (`schema = N` in every TOML, `user_version` in SQLite). Readers accept N and N-1; writers write N; migrations are tested with fixtures from every released version.

---

## 6. Process and state model

### 6.1 Process tree

```
wintomac.app (arm64; Tauri + tokio; Core services)
 ├─ wineserver            one per active prefix; started explicitly by its PrefixHost with PrefixEnv;
 │                        stderr -> sessions/.../wineserver.log (file, not pipe); survives a wintomac exit
 ├─ shims/<game>.app/Contents/MacOS/<slug>   = the runtime's loader (M2 DirectShim); own process group;
 │    └─ Wine helpers (services.exe, explorer.exe, winedevice.exe): LaunchServices BackgroundOnly [M]
 ├─ Steam client          steam.exe -silent in the Steam prefix (plain loader, no shim); on demand, idle-stopped
 ├─ DepotDownloader       arm64 subprocess, HOME=$DATA/steam/accounts/<acct8>/dd-home (fallback downloader only)
 └─ in-process tasks      JobManager, PrefixHosts, pinned-client package server (127.0.0.1, only during bootstrap)

Exported .app (LaunchServices) -> wintomac-stub -> [prepare] -> exec loader            (M1, not our child)
```

### 6.2 PrefixHost: who owns wineservers

- **One `PrefixHost` actor per prefix that has live processes** (a tokio task with an mpsc mailbox, in `wtm-supervisor`). It is the only component that spawns anything into its prefix, including `wineboot`, `reg`, winetricks, the Steam client and games. So all of them get the same `PrefixEnv`, and the msync invariant holds by construction.
- **Explicit server start.** Before the first client, the host runs `<runtime>/bin/wineserver -f -p<linger>` with `PrefixEnv` (which for Sikarugir carries the `DYLD_FALLBACK_LIBRARY_PATH` that `wineserver` itself needs [M 02 §8]). Benefits over letting `wine` auto-start it: we know its pid, its stderr goes to our log, and its env is provably ours.
- **Linger policy.** `-p3` (Wine's default) for game prefixes; the Steam prefix uses `-p30` while the client runs, so back-to-back game launches skip the 1.4 s server start [M 01 Q2].
- **Mailbox operations:** `Ensure(server)`, `RunTool(tool, deadline)`, `Spawn(plan)`, `Stop(session, mode)`, `Reconcile(ops)`, `Shutdown`. Serialising them per prefix replaces the "per-prefix mutex" with something that also orders operations.

### 6.3 Launch sequence (DirectShim, the library default)

1. **Plan.** `wtm-plan::plan()` → `LaunchPlan` (pure). The plan JSON is written to the session dir before anything runs.
2. **Journal.** Insert `Session{state: Starting}` into the journal (SQLite, fsync'd) *before* spawning.
3. **Reconcile.** The PrefixHost takes the prefix lock and applies `prefix_ops` idempotently (overlay links, registry ops, file edits). It records `applied` hashes, so an unchanged plan does no work.
4. **Steam gate** (if `plan.steam`): ask the Steam client host for "ready" (`ActiveProcess.pid` alive and `ActiveUser != 0` in `user.reg` [I, spike 03 Q5 to confirm]), starting the client `-silent` if needed.
5. **Spawn** `shims/<game>.app/Contents/MacOS/<slug> <DOS exe> <args>` with `env_clear()` + `plan.env`, cwd = game dir, `setpgid(0,0)`, stdout/stderr opened `O_APPEND` on `wine.log`, stdin `/dev/null`, at user-interactive QoS from the main app (never a background-QoS worker) [V 06 §7.3].
6. **Record pids** (leader, process group, wineserver) with each process's start time from `proc_pidinfo`, so pid reuse cannot fool re-adoption.
7. **Watch.** kqueue `EVFILT_PROC NOTE_EXIT` on the leader; a 1 Hz poll of `CGWindowListCopyWindowInfo` for an on-screen window owned by the leader (owner pid and bounds need no Screen Recording grant [M 04]); a tail of `wine.log` for Metal HUD lines and failure signatures.
8. **Activate.** Once LaunchServices lists the pid, call `NSRunningApplication(processIdentifier:).activate()` from the frontmost wintomac, because macOS 26 refuses the game's own activation while the user types elsewhere [M 04 §1.3]. [I: verify in M2 that this suffices without `open -b`.]
9. **Session end.** Leader exit → wait for the prefix's other game processes (launcher hand-offs) using the process group plus the `WINEPREFIX` sweep (§6.5), bounded by `exit_grace`. When no client remains, the server's linger expires; the host then confirms the server pid is gone, or stops it.
10. **Outcome.** Classify (exit code, time to first window, signatures from `catalog/signatures.toml`), write `outcome.json`, update the journal, feed the fallback cursor (§9.5) and the learned store.

### 6.4 Stop and cancellation

- **Jobs:** each job holds a `CancellationToken`; every step checks it at await points; child processes started by a job are killed by the job's stop ladder on cancel. Downloads keep their `.part` for resume.
- **Sessions, `StopMode::Graceful`:** `wine taskkill /im <exe name>` (WM_CLOSE to its windows) through the PrefixHost, with a 5 s deadline. **`StopMode::Force`** (and the escalation of Graceful): SIGTERM to the leader [M: gone within 1 s] → `wineserver -k` with `PrefixEnv` (10 s) → `killpg(SIGKILL)` → sweep. Quit Apple Events are never used: they need Automation consent [M 04 §1.4].
- **App quit:** sessions keep running by default (no `KillOnDrop`), because their output goes to files. Running jobs trigger `prevent_exit` and a dialog [V 07 §5]. A setting offers "stop games when wintomac quits".

### 6.5 Hygiene: the sweeper

After every session and tool run, and on startup, `wtm-supervisor::sweep(prefix)`:

1. lists the user's processes (`proc_listallpids`),
2. reads each one's environment through `sysctl(KERN_PROCARGS2)` (allowed for same-user processes),
3. selects those whose `WINEPREFIX` equals the prefix path and which no live session claims,
4. SIGKILLs them after a 2 s grace, logs a `LeakedProcess` diagnostic event, and counts it in the canary report.

The integration tests assert "zero leaked processes" after each case (§18). A **soft cap** warns before starting a third concurrent GUI Wine session, because the freeze on this Mac happened with several Wine GUI clients from different prefixes alive at once [M 02 §0; cause unproven].

### 6.6 Crash handling and recovery

| Failure | Detection | Recovery |
|---|---|---|
| Game crashes | `NOTE_EXIT` + non-zero code; `Unhandled page fault` / `Exception frame is not in stack limits` signatures | Outcome `Crash{signature}`; fallback cursor advances if the signature is renderer-class; native notification "<Game> quit unexpectedly" with "Show log" |
| Game hangs | No window within `first_window` (default 60 s; recipes may raise it); or user Stop | Outcome `NoWindow`/`Hung`; stop ladder; WineDbg can no longer cause this because templates disable it |
| wintomac crashes or is force-quit mid-session | On next start: journal sessions in `Starting`/`Running` | For each, pid alive with matching start time → re-adopt (kqueue on non-child pids works); else mark `Orphaned`, run the sweeper and `wineserver -k` if no other session uses the prefix |
| wintomac crashes mid-job | Journal `Running` job found at start | Mark `Interrupted`; the job's steps are idempotent, so "Resume" re-runs from the last completed step (a download resumes from its `.part`; extraction restarts in a fresh `staging/` dir) |
| Power loss during install/clone/export | Leftover `staging/*`, a prefix dir without `wintomac-prefix.toml`, an export temp bundle | Startup cleanup deletes them; nothing was ever renamed into place unfinished |
| msync wineserver mismatch | Impossible by construction (`PrefixEnv`); the `msync_init` error is still in `signatures.toml` as a tripwire | — |
| Login relaunch of an export after a crash | Stub guard (§14.4) | "Resume <game>?" instead of fullscreen at login |
| WindowServer distress | Diagnostics-only `log stream` watcher for sustained `Clearing datagram buffer` floods during canaries | Abort canary runs; record in the diag bundle |

### 6.7 Logs

- **Per session:** `wine.log` (game stdout+stderr with `WINEDEBUG` from the plan, default `-all`, "verbose" = `err+all,fixme-all`), `wineserver.log`, `hud.csv` (parsed from `metal-HUD:` stderr lines [M 02 §1]), `plan.json`, `env.redacted`, `outcome.json`. Retention: last 10 sessions per game, 200 MB total.
- **In the UI:** a per-call `Channel<LogLine>` tails `wine.log` for the game detail pane; summary stats (avg, p99, GPU ms) come from `hud.csv`.
- **App:** `tracing` → rolling file + os_log; frontend console → `tauri-plugin-log`. Secrets are a `Secret<String>` type whose `Debug`/`Display` print `<redacted>`.

---

## 7. Runtime and renderer provisioning

### 7.1 The catalog

- **Format:** TOML sources in `catalog/*.toml`, validated against `catalog/schema/catalog.schema.json` and the Rust types, compiled by `cargo xtask catalog build` into `catalog-<rev>.toml`, and signed with an offline ed25519 key in minisign format. The app verifies with `minisign-verify`. No Apple signing is involved, so this works with ad-hoc distribution.
- **Sources (seam `CatalogSource`):** v1 = the catalog bundled in the app's resources. Later = the same file fetched from the project's release URL, accepted only if its signature verifies, its `rev` is higher, and its `min_app_version` fits.
- **Channels:** `stable` (default) and `candidate`. An entry reaches `stable` only after the canary suite and the acceptance games pass on the self-hosted Mac runner (§18).
- **Sketch** (values from [INVENTORY](../../spikes/INVENTORY.md)):

```toml
[[runtime]]
id = "wine.cx.sikarugir"
version = "11.0_1"
lane = "cx"
flavor = { kind = "crossover-derived", cx = "26" }
translator = "rosetta2"
unix_arch = "x86_64"
min_macos = "15.0"                         # product floor; binary minos is 14.0
archive = { format = "tar.xz", size = 167322744, sha256 = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e",
            urls = ["https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz"],
            verification = "upstream-digest" }
layout = { root = "wswine.bundle", bin = "bin", loader = "bin/wine", lib_wine = "lib/wine" }   # loader path: verify in M1 (spike 04)
env = { SikarugirAppWine11 = "1" }
vulkan = { hosting = "loader", icd_required = true }
caps = { msync = true, cx_prepend_vars = ["DXMT", "DXVK", "D9VK", "D3DMETAL", "CNCD"], macdrv_functions = true,
         winebus = ["sdl2", "iohid"], gl_core_requires_forward_compat = true, gstreamer = false, self_contained = false }
[[runtime.requires]]
role = "dylib-provider"
artifact = "wine.upstream.gcenx-devel@11.21"
subpath = "Wine Devel.app/Contents/Resources/wine/lib"
env = "DYLD_FALLBACK_LIBRARY_PATH"; append = ["/usr/lib"]; must_reach = ["wine", "wineserver"]
[runtime.provenance]
licence = "LGPL-2.1-or-later"
source = { status = "missing", note = "built from Gcenx wine-private (spike 03); corresponding source not located (doc 01 §8)" }
redistributable = false                    # until the source is found: blocks embedding in shareable exports (§14.6)
```

### 7.2 Install transaction (`wtm-fetch` + `wtm-store`, job `InstallArtifact`)

| Step | Action | Crash at this step leaves |
|---|---|---|
| 1 reserve | Check free space ≥ archive + unpacked size × 1.2; take `Artifact` + `DiskBytes` locks | nothing |
| 2 fetch | `downloads/<sha256>.part`, `Range: bytes=N-` + `If-Range: <ETag>`; restart on 200; hash while streaming; try URLs in order (upstream, then mirrors) with `backon` retries | a resumable `.part` |
| 3 verify | sha256 and size must equal the catalog entry; otherwise delete and try the next URL. **No TOFU at runtime**: an artifact not in the signed catalog cannot be installed | `.archive` |
| 4 list | Pre-scan the archive: reject absolute paths, `..`, symlinks or hard links resolving outside the root, device files, setuid/setgid bits, and expanded size > 1.5 × catalog `unpacked_size` | `.archive` |
| 5 extract | Into `staging/<ulid>/`, modes masked to `0755/0644` | a staging dir, deleted at next start |
| 6 post-verify | Expected files exist (`layout`), Mach-O arch of `loader`/`wineserver`/key `.so` files matches `unix_arch`, compute `tree.sha256` | staging dir |
| 7 commit | `rename(staging/<ulid>, artifacts/runtimes/<name>-<ver>-<sha8>)` (atomic on one volume), remove write bits, write `receipt.toml` last | a complete artifact |
| 8 prepare | Runtimes: create the template (§8.1); this first `wineboot` also pre-warms Rosetta for the final path [M 01 Q2] | artifact without template: `ensure_template` redoes it |

- `wintomac artifacts import-local <dir>` installs from already-downloaded archives (for example `$DEV/downloads/*` from the spikes) through the same steps 3–8, so dev machines and CI do not re-download.
- **Verify** (`VerifyArtifact`) re-hashes the tree against `tree.sha256` and offers "Repair" (reinstall from the cached archive, else re-download).

### 7.3 Renderers and derived artifacts

- Renderers install through the same transaction. Renderer entries also declare `install` strategies per lane-cap set and their `pe_flavours`.
- **Derived artifacts** are deterministic transforms of verified inputs, for example `builtin-mark(dxvk-macos-20230507/x64/dxgi.dll)`: write the 17-byte "Wine builtin DLL" stamp at offset 0x40 [M 01 Q4]. Each derivation records `(transform id, transform version, input sha256, output sha256)` in its receipt and is unit-tested against a fixture.
- **MoltenVK is a renderer component.** `VK_DRIVER_FILES` points at the pinned `moltenvk-1.4.2/.../MoltenVK_icd.json` on every lane with a loader [M 02 §13]. The MoltenVK version is part of the `artifact_set_hash` that keys learned results.

### 7.4 D3DMetal: guided import (never downloaded, never bundled)

Job `ImportGptk(dmg)`: the user picks the DMG they downloaded themselves → `hdiutil attach -readonly -nobrowse -noautoopen` into a temp mount → `codesign --verify --strict -R 'anchor apple'` on `libd3dshared.dylib` and `D3DMetal.framework` → validate the layout (`redist/lib/{external,wine}`, the `.so` → `libd3dshared.dylib` symlinks intact) → `ditto` into `staging/` → commit to `artifacts/imported/d3dmetal/<ver>-<sha8>/` with `License.rtf` → detach. Provenance: `UserImported`, `redistributable = false`. The validator keys on structure, not on a version list, so a GPTK 4 final or 5 layout change produces a clear "unrecognised layout" error rather than a broken install. Activation on Sikarugir is env-only (`WINEDLLPATH_D3DMETAL`, `CX_APPLEGPTK_LIBD3DSHARED_PATH`, `WINEESYNC=1`) [M 02 §11, D3DMetal itself untested].

### 7.5 Updates, pinning and rollback

- **Per-game pin by default.** A prefix is bound to one runtime build. A new catalog revision never changes what an existing game runs.
- **Moving a game to a new runtime build** is a `MigratePrefix` job: APFS snapshot → `wineboot -u` under the new runtime (`InPlaceUpgrade`), or new template clone + copy of user data (`FreshWithUserData`, always used across translators) → re-apply recipe ops → canary probe → keep the snapshot for rollback.
- **Policy per game:** `pinned` (default) or `follow-lane` (migrate automatically after the new build has passed canaries on this Mac).
- **The Steam prefix** migrates as a unit, because every Steamworks game shares it [V 03 §d]. The old runtime stays installed until no prefix references it.
- **Uninstall:** per artifact (refused while referenced; the preview lists the referents), per game (prefix + shim + optional game files + acf), and "remove all data" (lists linked exports that will stop working).

### 7.6 Licence obligations as data

Each artifact's `provenance` drives: the "Licences and sources" screen, the `Contents/Resources/Licenses/` folder generated into exports, and the export rule that `redistributable = false` artifacts are never embedded in a standalone export (§14). v1 downloads directly from upstream releases (the user's machine fetches; Case A in doc 01 §8). When wintomac starts mirroring, or builds its own lane (M6), the mirror release must carry the source tarball, recipe and patches next to every binary.

---

## 8. Prefix lifecycle (`wtm-prefix`)

### 8.1 Templates

- **One template per (runtime digest, template revision).** Created by the `CreateTemplate` job right after a runtime installs: `wineboot -i` with `mscoree,mshtml` disabled for speed, wait for the server to exit, then apply the template recipe:
  - AeDebug disabled and `winedbg.exe=d` (crashes exit instead of hanging [M]);
  - `winemenubuilder.exe=d`;
  - user folders turned into real directories (§8.4);
  - drive policy applied (§8.5);
  - Mac Driver defaults: `LeftOptionIsAlt=y`, `RightOptionIsAlt=y` [I: verify with `inputtest.exe` by hand, spike 04 §2.2].
- A **canary** (`hello64.exe`, `hello32.exe`, and one graphics triangle) runs in a throwaway clone; the template is marked `ready` only if they pass.
- Templates are never launched into directly.

### 8.2 Game prefixes

- `CreatePrefix` = `clonefile(template, prefixes/<id>)` (≈0.27 s [M]) + write `wintomac-prefix.toml` (last, as the commit marker).
- **Fixups at clone time:** none for the same user and runtime path [M 01 Q6]. When the runtime path differs (exports, relocation): rewrite the 10–16 `Z:\<runtime>\` registry values with the offline hive editor while the server is down [M: persists].
- **Declarative reconcile.** Each launch's `prefix_ops` describe the *desired* state (overlay links, registry values, file edits). `reconcile()` diffs it against `applied` and the `OverlayManifest`, then applies only the differences. Recipes therefore never assume a clean prefix, and switching renderer chains is safe.

### 8.3 Registry writes

`RegistryWriter` has two implementations:

- `OfflineHive` (default): edits `system.reg`/`user.reg`/`userdef.reg` through a tested parser for Wine's text hive format, under the prefix lock, only when the PrefixHost confirms no wineserver is running. Fast, transactional (write temp + rename), fixture-tested.
- `OnlineRegExe`: `wine reg import <file>` through `WineExec`, used when the server is up (the Steam prefix while the client runs).

### 8.4 User folders and identity

- **Default `UserDirPolicy::RealDirs`.** `drive_c/users/<user>/{Desktop,Documents,Downloads,Music,Pictures,Videos}` become real directories inside the prefix instead of absolute symlinks into `$HOME` [M 01 Q6]. Benefits: no TCC prompts for Desktop/Documents/Downloads, no game writing into the user's real Documents, and prefixes that survive a username change or a copy to another account.
- Per game, "Link Documents to my Mac's Documents" is an opt-in (`LinkedToHome{Documents}`) for users who want saves visible in Finder.
- **"Open saves folder"** in the UI reveals the save location in Finder.
- [I] Seam for a fixed Windows username (Proton uses `steamuser`) to make prefixes portable across macOS users: evaluate in M5 whether the pinned runtimes honour an override; otherwise rename `drive_c/users/<old>` and rewrite `user.reg` shell-folder values at clone time.

### 8.5 Drive policy (`DrivePolicy`)

- **`Scoped` (default for game prefixes) [I, gated by M2 canaries]:**
  - remove `dosdevices/z:`;
  - map `d:` → the game's install root;
  - map `s:` → `$DATA/steam/library` when the game is a Steam game.
  - The planner launches the exe by its DOS path (`D:\Game.exe`) with the right cwd.
- **`Open`:** `z:` → `/`, Wine's default. Used for the Steam prefix and selectable per recipe (`runtime.drives = "open"`) for launchers or games that need arbitrary paths.
- **What it is not:** this is privacy and accident prevention, not isolation. A Windows binary can still reach any path through `\\?\unix\` or raw syscalls (§16).
- **Fallback:** if M2 shows Scoped breaking too many titles, the global default flips to `Open` through one catalog flag. No code change.

### 8.6 Snapshots and rollback

- An APFS clone of the prefix goes into `.snapshots/<ts>` before: a runtime migration, winetricks verbs, a recipe revision that adds registry or file ops, and a user "reset to recipe defaults".
- Keep the last 3. Rollback swaps directories with `renamex_np(RENAME_SWAP)` under the prefix lock, with the server down.
- The cost is near zero until the game writes [I: physical usage of many diverging clones is unmeasured, spike 01; M5 measures it].

### 8.7 The Steam prefix (special role)

- Role `SteamClient{account}`, lane `cx` (Sikarugir), `sync = Msync`, `drives = Open`, idle linger `-p30`.
- Steamworks games launch *into* it [V 03 §d]. Per-game settings that live in the global Mac Driver key (RetinaMode, LogPixels, modifier mapping) are therefore applied per launch with `OnlineRegExe`, and launches into the Steam prefix are serialised until the game's first window. The key is read once per process at start [M 04 §2.1]. [I: verify in M3 that a running client does not interfere.]
- **Rebuildable.** Game files live in `$DATA/steam/library`, registered in the prefix's `libraryfolders.vdf`. Deleting and rebuilding the Steam prefix costs a client bootstrap (~43 s [M]) and one login, never a re-download.

---

## 9. Backend auto-selection (`wtm-pe` + `wtm-plan`)

### 9.1 Scan

`ScanGame` runs `wtm-pe::scan(install)` in a background job:

- the import **and** delay-import tables of the entry exe and of every PE next to it (engines import D3D from a renderer DLL);
- `.rdata` DLL-name strings; the `Machine` field;
- side files: `UnityPlayer.dll`, `*-Win64-Shipping.exe`, `D3D12/D3D12Core.dll`, `nvngx_dlss.dll`, `steam_api(64).dll`, `.bind` section (SteamStub), EAC/BattlEye markers [V 02 §11.1, 08 §2.7].

The result is an `ApiProfile { apis, bitness, engine, drm, anticheat, dlss }`, keyed by `BuildFingerprint`. A pre-download variant runs on depot file lists and the PICS launch config, so anti-cheat and Denuvo warnings appear before a 100 GB download.

### 9.2 Selection table (data: `catalog/selection.toml`), as verified on this Mac [M 02 §13]

| API | 1st choice | Fallback chain (in order) | Never |
|---|---|---|---|
| D3D10/11 x64+x86 | DXMT v0.80 (cx lane) | DXVK-macOS 1.10.3 + MoltenVK 1.4.2 → D3DMetal (x64, if imported) → DXVK 3.1.1 + MoltenVK fork *(experimental tier)* | wined3d (FL 9_3), DXMT on upstream, DXVK 3.x on stock MoltenVK |
| D3D12 x64 | D3DMetal (if imported) | Wine vkd3d + MoltenVK 1.4.2 → VKD3D-Proton whole package *(experimental, user-fetched)* → game's DX11 switch (recipe arg) | VKD3D-Proton with Wine's dxgi |
| D3D12 x86 | Wine vkd3d + MoltenVK 1.4.2 | game's DX11 switch | D3DMetal (x64 only), VKD3D-Proton (no i386 build) |
| D3D9 | wined3d Vulkan renderer + MoltenVK 1.4.2 | wined3d-GL → d9vk / DXVK 3.1.1 d3d9 on the MoltenVK fork *(experimental)* | d9vk on stock MoltenVK |
| D3D8, DDraw, D3D≤7 | wined3d | cnc-ddraw (2D) | — |
| OpenGL ≤4.1 | Apple GL via winemac (upstream, dappermint lanes) | WineMetalGL 3.7.0 | Apple GL on Sikarugir for 3.2+ core without the forward-compatible bit |
| OpenGL >4.1, or any GL ≥3.2 on Sikarugir | WineMetalGL 3.7.0 | — | Apple GL >4.1 |
| Vulkan | winevulkan + MoltenVK 1.4.2 | MoltenVK fork *(experimental)* | MoltenVK 1.4.0 for 32-bit; KosmicKrisp on x86_64 lanes |

### 9.3 Lane routing (also data)

1. A Steamworks/SteamStub game → the Steam prefix's lane (fixed).
2. Otherwise, the first renderer in the chain decides the lane. DXMT, D3DMetal and msync need `cx`.
3. Excluded by data: dappermint below macOS 26 (`min_macos`); 32-bit wined3d on `upstream` [M 01 Q6]; any artifact whose `unix_arch` differs from the runtime's.
4. A tie goes to the lane with the fewer downloads still needed.

### 9.4 Precedence and filtering

Order: user override > recipe (with variants) > learned result > table default (`wtm-compat` provenance layers). Then `wtm-plan` filters each candidate against:

- artifact installed or installable;
- lane caps and `unix_arch`;
- `min_macos`/`max_macos`;
- tier policy (experimental off by default);
- licence policy for the session kind (exports drop non-redistributable artifacts).

Every dropped candidate becomes a `Rejection` with a reason the UI can show.

### 9.5 Self-healing fallback cursor

- **State:** per `(game, fingerprint, artifact_set_hash)`, a `ChainCursor{position, attempts}` lives in the learned store.
- **Advance** on a renderer-class outcome:
  - `NoWindow` within the deadline;
  - exit within 10 s with code 3, as DXVK aborts do [M];
  - a renderer signature such as `Failed to initialize DXVK`, `Device does not support required feature`, `D3D11CreateDevice` failure, or the `CreateDevice` `D3DERR_NOTAVAILABLE` pattern.
- Not on user stops or after long healthy sessions. Two consecutive crashes with the same signature on one renderer count as renderer-class.
- **Success** (window seen and either ≥ 60 s of runtime or a clean exit) records the winner. It is re-validated automatically when the fingerprint or the artifact set changes.
- **Exhausted chain:** a "Needs attention" state with the rejection list, logs and a one-click diagnostic bundle. The planner never loops.

### 9.6 Canary probe (optional, cheap)

Before the first launch of a game on a renderer that this Mac has not yet validated for the current `artifact_set_hash`, run the matching test app (`d3d11tri.exe --frames 60 --width 320 --height 180`, 3–5 s, windowed) in a throwaway clone of the game's prefix. A failed probe skips straight to the next candidate without risking the game's own state. The same probes form the post-macOS-update check (§17).

---

## 10. The Rosetta cliff and the ARM64 lane

Apple: macOS 27 is the last full Rosetta release; macOS 28 keeps a "games subset" [V]. ARM64 Wine needs the low 4 GB, which needs the paid-team `cross-architecture-support` entitlement [V]. The design keeps all of this behind data and three seams.

1. **`Translator` on every runtime.** `Rosetta2 | Fex{build} | NativeArm64`. Templates, shims and learned results are keyed by runtime digest, so an ARM64 runtime gets its own of each automatically.
2. **Arch tags on every artifact.** `unix_arch` and PE flavours. The planner drops incompatible renderers: KosmicKrisp (arm64-only today [M]) becomes usable exactly when an arm64 lane exists. D3DMetal (x86_64-only) drops out of arm64 chains, leaving vkd3d / VKD3D-Proton arm64 (an `aarch64-windows` build already exists, INVENTORY #9) for D3D12.
3. **`SigningIdentity = AdHoc | DeveloperId{team}`** in `wtm-shim` and `wtm-export`. Runtime entries can declare `requires_entitlement = "com.apple.developer.cross-architecture-support"`. The planner rejects such lanes unless the configured identity can sign that entitlement. No design path requires notarization (DECISIONS).
4. **Migration across translators** is always `FreshWithUserData`: new template clone, then copy `drive_c/users/*` and the recipe's declared save paths. Never an in-place `wineboot -u` across architectures.
5. **Cliff detection.**
   - `catalog/macos.toml` records known-good and known-broken macOS builds per artifact.
   - `wintomac doctor` notices a new macOS build and offers the 30-second canary check.
   - The CI runner runs the canary suite on macOS 27/28 betas once available.
   - The first-run screen explains the Rosetta deprecation warning macOS 26.4+ shows when Wine starts [V 01 §7].

---

## 11. Steam, end to end (`wtm-steam`)

### 11.1 Login budget (what the user scans or types)

| # | What | When | Persisted as |
|---|---|---|---|
| 1 | QR scan in wintomac's UI with the Steam Mobile app | first sign-in | refresh token (`platform_type=1`, SteamClient audience [M keyless; I audiences]) in the login Keychain |
| 2 | Login inside Valve's Windows client window (QR or Valve's own fields) | **only when the first Steamworks/SteamStub game is launched or installed through the client** | the client's own machine-bound login; `-silent` afterwards |
| (3) | DepotDownloader's QR | only if the one-token downloader (steamroom-client) fails its M3 gate | its `account.config` in a 0700 HOME owned by wintomac |

- A user who only plays Mac-native or DRM-free Windows games scans **once**.
- Re-scans happen only on token revocation or expiry. Ad-hoc signing changes the app's cdhash on every update, so the Keychain may ask "Allow wintomac to use…" after an update. "Always Allow" avoids a re-scan; a denied read falls back to re-scan (the token is replaceable).
- wintomac never shows a password field and never touches Valve's login fields (DECISIONS).

### 11.2 Flow

1. **Detect native Steam** (read-only): `libraryfolders.vdf`, acf files and `appinfo.vdf` give installed Mac games and offline hints [M 03 Q4]. `config.vdf`, `local.vdf`, `localconfig.vdf`, `userdata/` and token files are never opened.
2. **Sign in:**
   - `BeginAuthSessionViaQR` (`platform_type=1`) → render `challenge_url` as a QR → poll `PollAuthSessionStatus` every `interval`, re-rendering on `new_challenge_url` → store the refresh token.
   - The SteamID is the JWT `sub`.
   - Our own ~150-line reqwest module behind `SteamAuth` [M 03 Q3].
3. **Library** (`LibraryProvider`, in this order):
   - Web API `GetOwnedGames` with an access token from `GenerateAccessTokenForApp`;
   - fallback: CM `Player.GetOwnedGames` via steam-vent `Connection::access` with the same refresh token;
   - last resort: a user-pasted Web API key.
   - Results are cached in SQLite and usable offline. 401 responses arrive as HTML [M], so the client handles both content types.
4. **Enrich:** `IStoreBrowseService/GetItems` (platforms, Deck category, hashed art) in batches of 50; PICS (`steamroom-client`, anonymous where possible, else authenticated) for `oslist`, depots with `osarch`, `installdir`, `buildid` and launch entries. Binary VDF numbers may be `I32`, so accessors accept both `Str` and `I32` [M].
5. **Classify** by `SourcePreference` (default MacNative > Windows > Linux; per-game override):
   - **Mac build** → "Play in Steam": `open steam://run/<id>`, no Wine. If native Steam is missing, offer "Install Steam for Mac".
   - **Windows build** → Wine path. `needs_steam_client` comes from the recipe, else from DRM detection (`steam_api` present or a `.bind` section → true).
   - **Linux only** → §12.
6. **Install** (`SteamDownloader`, chosen by capability):
   - `SteamroomDownloader` (target; reuses the wintomac token, no second QR);
   - `DepotDownloader 3.4.0` subprocess (`-os windows -osarch 64 -dir <library>/common/<installdir>`, HOME isolated, "Access token was rejected" → re-QR) [M 03 Q2];
   - `WineClientInstall` (`steam.exe -silent steam://install/<id>`, progress from acf `BytesDownloaded/BytesToDownload`).
   - All write into `$DATA/steam/library/steamapps/common/<installdir>`.
7. **Adopt:**
   - `wtm-steam::acf::write()` creates `appmanifest_<id>.acf` (`StateFlags 4`, `buildid` and `installdir` from PICS, `InstalledDepots` from the depot manifests) with the client stopped; then remove `.DepotDownloader/`.
   - Adoption by the client is **unverified** [M 03 Q5 B], so it is an M3 gate. If it fails, the per-title fallback is `WineClientInstall`.
8. **Provision the Steam prefix** (lazily, at the first game with `needs_steam_client`):
   - clone a cx template → `SteamSetup.exe /S` (2.4 MB, TOFU hash pinned in the catalog);
   - first run with `-overridepackageurl http://127.0.0.1:<port>/`, served by our in-process HTTP/1.1 package server: the pinned `steam_client_win64` manifest (catalog data) plus packages fetched from `client-update.steamstatic.com` and verified by `sha2` into `steam/pkgcache/<build>` [M];
   - write `steam.cfg` (`BootStrapperInhibitAll=enable`, `BootStrapperForceSelfUpdate=disable`) [M];
   - CEF flags from the catalog (`-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`, `LC_ALL=en_US.UTF-8`) [M];
   - show Valve's window once for the login, then `-silent`.
   - **Never** `-cef-enable-debugging` outside CI, because it opens an unauthenticated DevTools port [M 03 Q5].
9. **Launch a Steamworks game:**
   - gate on client readiness (§6.3 step 4);
   - spawn the game exe directly in the Steam prefix with `SteamAppId`/`SteamGameId`, the per-game renderer env and the entry from PICS `config/launch`.
   - Per-process renderer switching works there because Sikarugir's overlays are env-only and its launcher skip list keeps `steamwebhelper.exe` on wined3d [M 01 Q4].
   - Recipe fallback: `steam.exe -applaunch <id>`.
10. **Updates:**
    - Client-adopted games update through the client while it runs.
    - DRM-free games update through the downloader when PICS `buildid` > acf `buildid` ("Update available" badge).
    - Client build updates arrive as catalog changes after CI passes: remove `steam.cfg`, launch once with the override serving the new manifest, restore `steam.cfg`. A downgrade first removes `package/steam_client_win64.{manifest,installed}` [M].
11. **Idle policy:** the client starts on demand, runs `-silent`, and stops after 10 minutes with no Steamworks session. Budget: ~2.2 GB and ~5% of a core [M]. The UI shows client state (stopped, starting, needs login, ready, updating, broken).
12. **Health from files, not pixels:** tail `logs/bootstrap_log.txt`, `webhelper.txt`, `steamui_login.txt`, `connection_log.txt` and `user.reg` `ActiveProcess` [M 03]. Known bad patterns (`killing unresponsive browser`) are in `signatures.toml`.
13. **Sign out:** delete the Keychain item, the account's `dd-home`, and the steamroom state. Offer to stop and delete the Steam prefix. Never touch game files.

### 11.3 What the user decided, and the seam per downloader

The decision is "mechanism is our choice; minimise logins". The `SteamDownloader` seam exists so that M3 can pick by measurement. The scan count only changes in row (3) of §11.1.

---

## 12. Linux-only games (`wtm-linux`)

- **Preference order is enforced in `SourcePreference`** (DECISIONS): Mac native → Windows → Linux. A game with a Windows build never takes the Linux path unless the user overrides it.
- **v1:** classify Linux-only titles from PICS `oslist` and depot `oslist` [M 03 Q4]. Show "Linux-only: not supported yet". If [steamac](https://github.com/fxgl/steamac) is installed, offer "Open in steamac" (a hand-off via its URL scheme or CLI; detection by bundle id).
- **Seam:** `LinuxRunner` with `availability()` and `launch()`. M7 implements `KrunRunner` in a separate helper binary, `wintomac-vm` (libkrun `stable-1.19.x` + steamac's patch queue, TSO kernel, FEX, Venus → KosmicKrisp/MoltenVK) [V 04]. It is its own process because it needs the `com.apple.security.hypervisor` entitlement [I: grantable to ad-hoc signed binaries; verify], and because a VM crash must not take down the launcher.
- **Guest images** (Valve's ARM64 SteamOS) are downloaded on the user's machine only after the user accepts Valve's EULA in the UI. They are never redistributed and never included in exports.

---

## 13. Compat DB and recipe engine (`wtm-compat`, `recipes/`)

### 13.1 Schema

[Doc 05 §3](../research/05-compat-db-and-test-games.md) is canonical, with these deltas from the spikes:

- `[graphics]` per-API chains use the renderer ids of `catalog/renderers.toml`; the default D3D9 chain is `["wined3d-vk", "wined3d-gl"]` [M].
- New keys:
  - `graphics.vulkan_driver = "moltenvk" | "moltenvk-fork" | "kosmickrisp"`;
  - `graphics.vendor_override` (DXMT/DXVK `customVendorId`; adapter identity differs per backend [M 02 §Implications 7]);
  - `graphics.experimental_ok`;
  - `runtime.drives = "scoped" | "open"`;
  - `runtime.user_dirs`;
  - `launch.first_window_timeout_s`;
  - `steam.launch = "direct" | "applaunch"`.
- `runtime.sync` accepts `"msync" | "server"`. `"esync"` is rejected with a pointer to `graphics.d3dmetal.esync_hint`, because esync does not exist on any lane [M].
- `deny_unknown_fields` everywhere and `schema = 1` with migrations, so a typo fails CI instead of silently doing nothing.

### 13.2 Engine

- `resolve(inputs) -> EffectiveConfig` is pure. Layers, lowest first: global → engine profile (`recipes/engines/unity.toml`, `unreal4.toml`, …, matched by `ApiProfile.engine`) → recipe → matching `[[variant]]`s (in file order) → learned → user.
- Every value carries `Effective{layer, origin}`. The game screen's "Why?" view renders this, and `wintomac game explain <id>` prints it.
- **Property tests** (proptest): a higher layer always wins; an unset key never masks a lower layer; resolution is deterministic regardless of map ordering.

### 13.3 Distribution and staleness

- `cargo xtask recipes build` validates every file, compiles `compat/recipes-<rev>.json`, and signs it with the catalog key.
- **Staleness:** a recipe's `[[tested]]` rows are compared with the current `artifact_set_hash` components (lane build, renderer build, macOS major). No row for the current builds → "Untested on this build" badge. A failing canary or a learned failure on the current build demotes the displayed rating locally.

### 13.4 Inputs

- **ProtonDB** is a *hint* labelled "Linux/Proton rating". The monthly side-car `compat/protondb-<yyyymm>.json` (ODbL, separate attributed file, built from `bdefore/protondb-data`) is primary. The live summaries endpoint is called only from Rust (CORS), with an ETag cache and ≤1 req/s [V 05]. ProtonDB never changes configuration automatically.
- **umu-protonfixes import:** an offline maintainer tool (`cargo xtask recipes import-protonfixes <dir>`) parses Python with a Rust Python parser, never executes it, maps straight-line calls per doc 05's table into TOML with `rating = "untested"` and the BSD-2 notice in `sources`, and leaves anything non-trivial as a TODO comment for review.
- **Anti-cheat data:** PE markers first. An AreWeAntiCheatYet side-car is a candidate once its licence is checked.
- **Learned results** stay local (SQLite). "Share this result" produces a recipe snippet with a `[[tested]]` row for a PR. No telemetry.

### 13.5 winetricks

A pinned, bundled winetricks with an allowlist of macOS-tested verbs. Verbs run through `WineExec` in the prefix (snapshot first). Payload hashes are verified by winetricks itself; payloads are fetched on the user's machine [V 00].

---

## 14. `.app` export (`wtm-export`, `wintomac-stub`, `wtm-shim`)

### 14.1 Mode resolution (DECISIONS)

- `needs_steam_client` (Steamworks/SteamStub) → **Linked**.
- DRM-free → **Standalone**.
- The user may override per export. The export preview states the consequences: a Standalone Steamworks export still needs a logged-in client and therefore gets its own Steam prefix (a second client login), unless the user keeps it Linked.

### 14.2 Shared bundle shape (M1, LaunchServices + exec stub [M 04 §5.2])

```
<Game>.app/Contents/
  Info.plist           CFBundleIdentifier=io.github.dsgallups.wintomac.game.<slug>, CFBundleExecutable=wintomac-stub,
                       LSApplicationCategoryType=public.app-category.games, LSSupportsGameMode, GCSupportsGameMode,
                       NSHighResolutionCapable, LSMinimumSystemVersion=15.0, NSMicrophoneUsageDescription,
                       NSLocalNetworkUsageDescription
  MacOS/wintomac-stub  std-only, ~0.3 MB [M 05]
  MacOS/wine           loader copy (clonefile) ; MacOS/ntdll.so -> runtime's ntdll.so (relative for standalone)
  Resources/AppIcon.icns          PE RT_GROUP_ICON -> Tahoe squircle -> icns (Steam art fallback)
  Resources/launch.toml           wtm-launchspec: Frozen{...} (standalone) | Linked{game_id, cli_path_hint}
  Resources/wintomac-export.toml  export id, mode, catalog rev, artifact refs + digests, plan hash, created
  Resources/Licenses/             generated from the provenance of every embedded artifact (+ COPYING.LIB, source pointers)
  Resources/wine/                 standalone only: APFS clone of the runtime (≈0 bytes on the same volume)
  Resources/prefix-template/      standalone only: APFS clone of the template
```

The bundle is assembled in a temp sibling directory, signed ad hoc inside-out (`codesign --force -s -`), `lsregister -f`'d, then moved into place. A re-export swaps atomically with `renamex_np(RENAME_SWAP)`. wintomac never writes into an existing bundle: that would break the seal and can trigger App Management [V 06 §10.2].

### 14.3 Standalone

- **The frozen plan** is re-planned for export: session kind `Export`, non-redistributable artifacts removed by policy. D3DMetal is dropped (falls back to DXMT / vkd3d), unless the user ticks "use my imported D3DMetal on this Mac only", which embeds a reference rather than a copy.
- **First run** (the stub, std-only):
  1. `clonefile(Resources/prefix-template, $DATA/exports/<bundle-id>/prefix)`;
  2. rewrite the runtime-path registry values to `Resources/wine`;
  3. write `export-state.toml` with the bundle path.
- **Later runs:** if the bundle path changed (the user moved the `.app`, which also invalidates the Rosetta AOT cache [M]), re-run step 2.
- **Prepare:** the exporter does a "prepare" launch from the final location (`wineboot` in the export prefix, headless) so the first user launch is warm. Moving the app later costs a one-time +8–14 s [M], which the stub reports in its log.

### 14.4 Linked

- `launch.toml` holds only `game_id`. At launch the stub runs `$DATA/bin/wintomac-cli export-prepare --game <id> --emit <tmp>` (30 s timeout). The CLI uses the same core: it ensures the Steam client is ready, reconciles the prefix, plans, and writes a `wtm-launchspec` exec spec. The stub then execs from that spec.
- One source of truth stays in wintomac: runtime migrations or Steam-prefix changes never require re-exporting.
- If the CLI is missing (wintomac removed) or fails, the stub shows a native alert, "Open wintomac to repair this game", and opens `wintomac://repair-export/<id>`.
- Linked exports pin their runtime in the GC refcount (§5).

### 14.5 Stub contract (`wintomac-stub`)

1. Parse `launch.toml` (hand-rolled std parser [M 05]).
2. **Login-relaunch guard:** if system uptime < 90 s or the process was not launched with user intent (launch-time env and parent checks), show "Resume <game>?" instead of starting fullscreen [M 04 §1.6]. [I: which signal is reliable is an M4 test.]
3. Prepare (standalone seeding, or linked `export-prepare`).
4. Bounded wait (≤1.5 s) for Game Mode identification via the `com.apple.system.game_mode_status_changed` notify key, then 50 ms, then `exec()` the bundle-embedded loader [M]. The key is global, so the wait is best-effort; a recipe can force the spawn-and-wait fallback.
5. stdout/stderr go to `$DATA/exports/<bundle-id>/logs/<ts>.log` (the same parser as library sessions).
6. Exit codes: 127 config/exec error (with a native alert via `osascript` only as a last resort).

### 14.6 Licence guard for shareable exports

- A standalone export embeds the runtime. Sikarugir's corresponding source is not located [V 01 §8], so its provenance is `redistributable = false`. The exporter then:
  - (a) builds the export for this Mac with a "do not share" notice in the bundle and the UI, or
  - (b) offers a "shareable" export that uses a lane with published source (dappermint where macOS ≥ 26, or the M6 self-built lane), dropping renderers that need the missing lane.
- This decision is data (`provenance.source`) and flips automatically when the source appears.

### 14.7 Library launches use the same writer

M2 shims (`$DATA/shims/<game-id>-<rt8>.app`, `CFBundleExecutable` = loader copy, `.metadata_never_index` so they stay out of Spotlight and Launchpad [I]) come from the same `wtm-shim` writer. They are regenerated only when the runtime digest changes (the loader copy must match the runtime's `ntdll.so` [M 04]). This keeps their ad-hoc identity, and with it any TCC grant, stable.

---

## 15. Tauri UI screens and the IPC contract

### 15.1 Screens (`app/src/routes/`)

| Route | Purpose | Key states |
|---|---|---|
| `/welcome` | First run: system check (`doctor`), Rosetta notice, disk space and APFS check, "Install the game engine" (installs Sikarugir + Gcenx 11.21 + MoltenVK 1.4.2 + DXMT, then the templates), optional D3DMetal import guide | per-step progress, retry, "skip for now" |
| `/library` | Grid/list (TanStack Virtual) of all games; filters: platform build, installed, compat rating, needs attention | offline banner, Steam signed-out banner |
| `/game/[id]` | Play/Stop, install/uninstall, status (Game Mode on/paused/not eligible from the notify key [M 04]), compat panel (our rating + "Linux/Proton hint"), **"Why?"** (effective config with layers, renderer chain with rejections), settings tabs (graphics, native feel, launch args, drives/user dirs), log tail, frame stats | running, starting, needs attention, update available |
| `/steam` | Account: QR sign-in (QR rendered from `challenge_url`, re-rendered on rotation), library refresh, Windows client state and "Show Steam window" (login, settings), downloader status, sign out | signed out, waiting for scan, signed in, client needs login, client broken |
| `/downloads` | Jobs: downloads, installs, migrations, exports; pause/resume/cancel | interrupted (after crash) → Resume |
| `/engines` | Runtimes, renderers, components: version, lane, source and licence links, size, references, Verify, Repair, Uninstall (with referents preview), catalog revision and channel | update available, candidate channel |
| `/export/[id]` | Mode (resolved, with override), destination, size estimate, warnings (D3DMetal dropped, Steam login needed, "do not share" licence notice), progress, Reveal in Finder | — |
| `/diagnostics` | Doctor report, canary runs (matrix view), leaked-process events, "Create diagnostic bundle", controller test (inputtest-based) | — |
| `/settings` | Data location, catalog channel, experimental renderers toggle, GUI soft cap, stop games on quit, verbose Wine logs | — |

### 15.2 Contract rules

- **Transport:** typed commands through `tauri-specta =2.0.0-rc.26` / `specta =2.0.0-rc.26` / `specta-typescript =0.0.13`, upgraded only as a triple [M 05]. DTOs live in `crates/wintomac-core/src/api/<domain>.rs` behind the `specta` feature. `app/src-tauri/src/commands/<domain>.rs` stays a one-line call into `Core`.
- **Every command** is `async` and returns `Result<T, IpcError>`, where `IpcError { kind: ErrorKind, message: String, detail: Option<String> }` and `ErrorKind` is a closed enum (`notFound`, `invalidInput`, `conflict`, `busy`, `needsUserAction`, `network`, `integrity`, `unsupported`, `internal`).
- **Types:** no `u64`/`i64`/`usize` (ids are `String` or `u32`; bytes use `#[specta(type = Number)]`), no `f64` (milli-units in `u32`), output types `Serialize`-only and input types `Deserialize`-only [M 05].
- **Versioning:** `api::CONTRACT_VERSION: u32`. The UI checks it in `app_info()`. Breaking changes bump it.
- **Drift is caught in CI:** the `export_typescript_bindings` test regenerates `app/src/lib/bindings.ts`; an insta snapshot of it plus `svelte-check` make any contract change visible in review [M 05].
- **No raw paths from JS.** Filesystem locations cross IPC as opaque `PathRef` ids (`reveal(PathRef)`). Exceptions are user-picked paths returned by the dialog plugin, which the core validates.

### 15.3 Commands (grouped)

```rust
// system
async fn subscribe(on_event: Channel<CoreEvent>) -> Result<Snapshot, IpcError>;     // re-subscribable; returns jobs, sessions, steam state
async fn app_info() -> Result<AppInfo, IpcError>;                                     // version, contract_version, data dir kind, macOS
async fn doctor() -> Result<DoctorReport, IpcError>;
async fn get_settings() -> Result<Settings, IpcError>;  async fn set_settings(s: SettingsPatch) -> Result<Settings, IpcError>;
// engines
async fn list_artifacts() -> Result<Vec<ArtifactView>, IpcError>;
async fn install_artifact(id: String) -> Result<JobIdDto, IpcError>;
async fn verify_artifact(id: String) -> Result<JobIdDto, IpcError>;
async fn uninstall_preview(id: String) -> Result<UninstallPreview, IpcError>;  async fn uninstall_artifact(id: String) -> Result<JobIdDto, IpcError>;
async fn import_gptk(dmg: String) -> Result<JobIdDto, IpcError>;
async fn catalog_status() -> Result<CatalogStatus, IpcError>;
// library and launch
async fn list_games(q: GameQuery) -> Result<GamePage, IpcError>;
async fn get_game(id: String) -> Result<GameDetail, IpcError>;
async fn add_local_game(exe: String) -> Result<String, IpcError>;
async fn explain_config(id: String) -> Result<EffectiveConfigView, IpcError>;
async fn set_game_overrides(id: String, o: UserOverridesDto) -> Result<EffectiveConfigView, IpcError>;
async fn launch(id: String, opts: LaunchOptions) -> Result<SessionIdDto, IpcError>;
async fn stop(session: String, mode: StopModeDto) -> Result<(), IpcError>;
async fn tail_session_log(session: String, on_line: Channel<LogLine>) -> Result<(), IpcError>;
async fn reset_learned(id: String) -> Result<(), IpcError>;
async fn rollback_prefix(id: String, snapshot: String) -> Result<JobIdDto, IpcError>;
// steam
async fn steam_begin_qr() -> Result<QrChallengeDto, IpcError>;  async fn steam_cancel_qr() -> Result<(), IpcError>;
async fn steam_status() -> Result<SteamStatus, IpcError>;  async fn steam_sign_out(delete_client_prefix: bool) -> Result<(), IpcError>;
async fn steam_refresh_library() -> Result<JobIdDto, IpcError>;
async fn steam_install(appid: u32, opts: InstallOptions) -> Result<JobIdDto, IpcError>;
async fn steam_uninstall(appid: u32, delete_files: bool) -> Result<JobIdDto, IpcError>;
async fn steam_client_show() -> Result<(), IpcError>;  async fn steam_client_stop() -> Result<(), IpcError>;
// compat
async fn compat_refresh() -> Result<JobIdDto, IpcError>;  async fn protondb_hint(appid: u32) -> Result<Option<ProtonDbHint>, IpcError>;
// export
async fn export_preview(id: String, req: ExportRequestDto) -> Result<ExportPreview, IpcError>;
async fn export_game(id: String, req: ExportRequestDto) -> Result<JobIdDto, IpcError>;
async fn list_exports() -> Result<Vec<ExportView>, IpcError>;  async fn repair_export(export_id: String) -> Result<JobIdDto, IpcError>;
// diagnostics and jobs
async fn run_canaries(scope: CanaryScopeDto) -> Result<JobIdDto, IpcError>;
async fn make_diag_bundle(scope: DiagScopeDto) -> Result<JobIdDto, IpcError>;
async fn reveal(path: PathRef) -> Result<(), IpcError>;
async fn cancel_job(id: u32) -> Result<(), IpcError>;  async fn resume_job(id: u32) -> Result<(), IpcError>;
```

**Events** on the single bus (`CoreEvent`, internally tagged → TS discriminated union [M 05]):

- `job` (started / progress ≤10 Hz / step / finished / failed / cancelled / interrupted);
- `session` (starting / running{windowSeen, gameMode} / fallbackAdvanced{from, to, reason} / exited{outcome});
- `library` (changed{ids});
- `steam` (qrChallenge{url, expiresInS} / qrRotated / signedIn{persona} / clientState / needsReauth);
- `artifact` (installed / removed / integrityProblem);
- `notice{level, code, message}`.

Rare app-wide signals (deep link received) use plain Tauri events.

### 15.4 Tauri configuration

- **Plugins:** single-instance (first, `deep-link` feature), dialog, opener, notification, window-state, log. No shell, fs, http or store [V 07].
- **Build:** `build.removeUnusedCommands: true`; strict CSP; artwork through a custom async URI scheme `wtm://art/<appid>/<kind>` that resolves only inside `cache/art/` (canonicalised, no traversal).
- **Bundle:** `bundle.targets = ["app"]` in the checked-in config. DMG only in a dedicated release step via `hdiutil create`, never in dev or agent builds, because Tauri's DMG step opens Finder windows (the "drag wintomac into Applications" popup [M 05 §0]).
- **Sidecars:** `wintomac-stub` and `wintomac-cli` as `externalBin`.
- **Deep links:** `wintomac://launch/<id>` and `wintomac://repair-export/<id>` always land on a UI confirmation; nothing destructive or download-starting happens from a link alone.

---

## 16. Security model

### 16.1 Threats and what we claim

| Threat | Stance | Mechanism |
|---|---|---|
| Tampered or substituted downloads (runtimes, renderers, DepotDownloader, SteamSetup, Steam packages) | **Prevent** | sha256 pinned in the signed catalog (TOFU only at catalog-authoring time, recorded as such); Steam packages verified against the pinned manifest's `sha2` [M]; signature on catalog, recipes and ProtonDB side-car |
| Malicious archives (path traversal, symlink escape, setuid, zip bombs) | **Prevent** | §7.2 step 4 pre-scan + masked modes + size cap; packaged install scripts (`install-wine-module.sh`, VKD3D-Proton `install-*.sh`) are never executed; installs are declarative [M INVENTORY] |
| A Windows game or installer acting maliciously | **Not prevented, disclosed** | Wine processes run as the user. Drive scoping and real user dirs are accident and privacy measures; `\\?\unix\` paths and raw syscalls bypass them. The UI never calls a prefix a sandbox. Same position as CrossOver/Whisky |
| Games touching personal folders, triggering TCC prompts | **Reduce** | `RealDirs` user folders, `Scoped` drives (no `Z:` → `/`), game files under `$DATA` (not TCC-protected) |
| Credential exposure | **Prevent** | No password field anywhere; refresh token only in the Keychain; `Secret<T>` redaction; DepotDownloader's unencrypted `account.config` confined to a 0700 per-account HOME and deleted on sign-out [M]; Valve token and ticket files never read |
| Local endpoints | **Prevent** | Package server bound to 127.0.0.1 on a random port, allowlisted paths only, alive only during client bootstrap/upgrade; CEF DevTools flag never used outside CI [M 03] |
| Web content in the UI (art, store text) | **Prevent** | Strict CSP, no remote scripts, no shell/fs/http plugins, IPC by allowlisted commands only, opaque `PathRef`s |
| Hostile deep links | **Prevent** | Every `wintomac://` action ends at a confirmation screen |
| Diagnostic bundles leaking data | **Prevent** | Redaction pass: home path → `~`, username → `<user>`, SteamID → salted hash, tokens never logged; Steam `config/` and `userdata/` never collected; the user previews the file list |

### 16.2 TCC and macOS permissions (expected prompts)

- **Files and Folders** (Desktop/Documents/Downloads): avoided by default (above). Opt-in "Link Documents" can trigger it.
- **Microphone** (voice chat) and **Local Network** (LAN multiplayer, macOS 15+): possible. wintomac's, the shims' and the exports' Info.plists carry `NSMicrophoneUsageDescription` and `NSLocalNetworkUsageDescription` [I: verify a prompt actually appears rather than a silent deny or crash].
- **Attribution seam `TccAttribution = Inherit | Disclaim`.**
  - *Inherit (default):* M2 children inherit wintomac as the responsible process, so prompts name "wintomac".
  - *Disclaim (experimental):* uses the private `responsibility_spawnattrs_setdisclaim` (as terminals and Chromium do) to make each shim its own TCC identity.
  - Ad-hoc identities are cdhash-based. Grants to wintomac reset on every wintomac update, while shim grants survive until the runtime changes. M5 measures which hurts less.
- **Never needed:** Accessibility, Screen Recording (window owner pid and bounds suffice [M]), Automation (Stop uses signals [M]), Input Monitoring [I].
- **App Management:** never write into another bundle; build new and swap (§14.2).
- **Gatekeeper:** wintomac's own downloads carry no quarantine [M], so nothing we fetch is translocated. Shared exports and a downloaded wintomac need "Open Anyway" [V 06]; the docs say so plainly.

---

## 17. Diagnostics (`wtm-diag`)

- **`wintomac doctor`** (also the `/diagnostics` screen):
  - environment: macOS build, Rosetta installed, APFS for `$DATA`, free space, screen-lock state;
  - integrity: catalog signature, artifact receipts vs. trees (fast mode: existence + size; full mode: `tree.sha256`), stale locks, leftover `staging/`, prefixes without metadata;
  - processes: orphaned Wine processes (sweeper dry-run);
  - lane readiness: dylib provider present, MoltenVK ICD resolvable;
  - Steam: client state, token presence (not value).
- **Canaries.** The spike matrix in miniature, run through the real planner and supervisor: per lane × backend × bitness, the test apps (`hello`, `d3d9tri`, `d3d11tri`, `d3d12tri`, `gltri`, `vktri`), windowed 320x180, 60 frames, hard deadline, leak check. The result is a matrix (PASS/FAIL with the classified reason) stored per `(macOS build, artifact_set_hash)`. Prompted after macOS updates and runtime installs; never run silently, because they open windows.
- **Session forensics:** `plan.json` (with `inputs_hash`), redacted env, logs, `hud.csv` summary, outcome and signature, Game Mode timeline (notify key samples), fallback history.
- **Diag bundle:** zip of the above for one game or the whole app plus the doctor report, redacted, previewed before saving. A maintainer can `wintomac replay plan.json` on their Mac after `wintomac artifacts fetch --from-plan plan.json`.
- **Native-feel status in UI:** "Game Mode: on / paused (not frontmost or not fullscreen) / not eligible", refresh rate seen (DXMT logs `Setting display mode: WxH@Hz` [M]), RetinaMode.

---

## 18. Testing strategy (all runnable on this Mac)

### 18.1 Tiers

| Tier | Command | Needs | Runs | Gate |
|---|---|---|---|---|
| T0 unit + property + snapshot | `cargo nextest run` (default members) | nothing | every commit (< 60 s) | 100% pass; insta snapshots for VDF, acf, PE profiles, plans, recipes, catalog, bindings |
| T1 fake-Wine supervisor | `cargo nextest run -p wtm-supervisor -p wtm-prefix` | `wtm-testkit`'s fake `wine`/`wineserver` (a Rust binary that can exit N, hang, spawn children with `WINEPREFIX`, print HUD lines, emit the msync error, crash with WineDbg-like hangs) and tokio paused time | every commit | deadlines, stop ladder, re-adoption, sweeper, outcome classification |
| T2 chaos | `cargo nextest run -p wtm-it --features failpoints` | `fail` crate failpoints in fetch/store/prefix/export steps | every merge to an integration branch | each injected crash leaves a state the next start resumes or cleans (asserted by doctor) |
| T3 Wine integration | `cargo nextest run -p wtm-it --features wine-it --profile wine` | runtimes and renderers installed from `$DEV/downloads` via `import-local`; `testapps/bin` | nightly on this Mac, and before each milestone merge | the canary matrix (§17) matches `catalog/selection.toml` expectations; **0 leaked processes** after every case |
| T4 E2E, no account | `wintomac bench run --suite no-account` | Xonotic 0.8.6, vkQuake 1.37.0 + LibreQuake, UZDoom 5.0.3 + Freedoom, Godot 4.7.2 + godot-benchmarks [V 05] | nightly | launches, first window, scripted benchmark completes |
| T5 E2E, attended Steam | checklist `docs/design/checklists/steam-attended.md` (from spike 03 Q5) | the user logs in; Spooky's Jump Scare Mansion 356670, Alien Swarm 630, Fallout Shelter 588430, Aperture Desk Job 1902490, Red Eclipse 2 967460 | per Steam milestone | each step's recorded result |
| T6 perf | `cargo xtask bench compare <baseline>` | Metal HUD per-frame log [M 02 §1]; `WINEDEBUG=fps` fallback | nightly (T4 titles), milestone (T5) | 1 warm-up + 3 measured, cold vs warm caches reported separately; fail if median FPS −7% or stutter +25% [V 05] |
| UI | `npm test` (Vitest + `mockIPC`), `npm run check`; WDIO embedded behind the `e2e` cargo feature | Node | every commit / milestone | — |

### 18.2 Rules that make Wine tests trustworthy (all learned in the spikes)

- One prefix at a time (nextest test group `wine` with `max-threads = 1`); windowed by default; frames ≤300.
- Fullscreen cases take the GUI lock with **`$HOME`** expanded, not `"~/…"`: the quoted tilde never expands, so spikes using it were not actually sharing a lock [M 02 §12].
- Every child gets a hard deadline from the supervisor itself (no `perl alarm` wrappers; the naive form silently exits 0 [M 05 §8]).
- Before each case: free memory ≥ 20%; screen unlocked and window visible for perf cases, else the case is skipped with a reason (locked screens throttle frames [M 04 §3.2]).
- After each case: `wineserver -k` + sweeper; any leak fails the case.
- No Steam login is ever automated. T5 is attended by definition.

### 18.3 Contract and data tests

- Catalog: schema validation, every URL in `stable` reachable (weekly, HEAD only), every sha256 well-formed, every `requires` resolvable, no `redistributable = true` entry without `source = published`.
- Recipes: compile, `deny_unknown_fields`, referenced renderer ids exist, `[[tested]]` dates sane.
- Migrations: fixtures for every past `schema` of `wintomac-prefix.toml`, `receipt.toml`, `state.sqlite`.
- Bindings: snapshot + `svelte-check` [M 05].

---

## 19. Recovery playbook: when Valve, Apple or upstream change things

| Change | First signal | Containment | Long-term fix |
|---|---|---|---|
| Windows Steam client update breaks CEF or login | Nightly client boot canary (CI only, `-cef-enable-debugging` + `Page.captureScreenshot` of the login page [M]) | Users stay on the pinned build (`steam.cfg`); packages cached locally in `steam/pkgcache`, so a CDN purge does not break reinstalls | Validate a newer build, ship its manifest via catalog; fallback lane dappermint for the Steam prefix; v2 native-Steam `lsteamclient` bridge |
| Valve's CM refuses old client builds | Client logs (`connection_log.txt`) signature | UI "Steam needs an update"; one-click upgrade to the newest validated manifest | Shorter validation cycle |
| QR auth / `GetOwnedGames` / PICS change | Typed error kinds from `wtm-steam`; nightly anonymous PICS probe | Cached library stays usable offline; library falls back to CM, then to an API key | Swap the `SteamAuth` / `LibraryProvider` implementation (steamroom, steam-vent) |
| `appinfo.vdf` format bump (v42) | Parser error kind | Only affects offline hints; Web API/PICS data still flows | Update `steam-vdf-parser` (vendored if needed) |
| Gcenx prunes a release or Sikarugir replaces an asset | Weekly catalog URL check; sha mismatch at install | Local `downloads/<sha>.archive` kept for installed artifacts; mirror URLs in catalog | Project mirror with sources (M5); self-built lane (M6) |
| Sikarugir source never appears | — | `redistributable = false` blocks shareable standalone exports (§14.6) | dappermint (public source, macOS 26+) or M6 self-built lane |
| macOS update breaks a renderer or lane | Post-update canary prompt; `catalog/macos.toml` | Planner skips known-broken artifacts on that macOS build; fallback chain | Pin a fixed build via catalog |
| Rosetta narrows (macOS 28) | Canary suite on betas; Apple's `game-test-tool` | Translator seam; ARM64 lane gated on the signing decision | M8 ARM64 + FEX lane |
| Apple changes Game Mode heuristics | Game Mode state in session forensics; native-feel canary (`fs-m2` equivalent under the GUI lock) | `LaunchModel` seam: switch library to M1 or spawn-and-wait by catalog flag | — |
| D3DMetal licence terminated or layout changes | Import validator errors | Fallback chain (vkd3d, DXMT) with no code change | — |
| MoltenVK / DXMT regression in a new release | Canary + T6 perf gate on candidate channel | Stays on `candidate`; `stable` unchanged | Upstream the fix |
| ProtonDB endpoint changes | Live client errors | Monthly side-car is primary | — |
| tauri-specta stalls on rc.26 | Resolver failure on Tauri bump [M 05] | Stay on Tauri 2.12.x | ts-rs + hand-written wrappers (contract types unchanged) |

---

## 20. Risk register

| # | Risk | L | I | Mitigation in this design | Early warning | Owner |
|---|---|---|---|---|---|---|
| R1 | Rosetta cliff after macOS 27; Wine not in the "games subset" | M | H | Translator seam, arch-tagged artifacts, per-runtime templates, FreshWithUserData migration, signing-identity seam | macOS 27/28 beta canaries | WP2 |
| R2 | CX-lane provenance (Sikarugir source missing; dappermint no licence file) | H | M | `provenance.source` drives export policy; dappermint fallback; M6 self-built lane | Gcenx reply / none | WP2 |
| R3 | Windows Steam client breaks (CEF, forced updates, CM refusing old builds) | H | H | Pinned client via package server + `steam.cfg`; local package cache; health from logs; lazy provisioning so non-Steamworks users never depend on it | CI login-page canary | WP5 |
| R4 | acf adoption fails or the client re-downloads | M | M | `WineClientInstall` fallback per title; game files outside prefixes | M3 attended test | WP5 |
| R5 | Unofficial Steam interfaces change (QR, GetOwnedGames, PICS, DepotDownloader) | M | H | Trait seams, offline cache, CM and API-key fallbacks | Nightly probes | WP5 |
| R6 | One-token downloader (steamroom-client) does not work, forcing a second QR | M | L | DepotDownloader path ready; only one extra scan, persisted | M3 gate | WP5 |
| R7 | WindowServer freeze from concurrent Wine GUI clients (cause unproven) | L | H | PrefixHost ownership, sweeper, leak-fail tests, GUI soft cap, serialised Wine tests, GUI lock | Datagram-flood watcher in diagnostics | WP4 |
| R8 | Sikarugir gaps: no GStreamer (cutscenes), dylib-provider ABI drift, GL 3.2+ core rejection | M | M | Lane caps route GL to WineMetalGL; recipe flag `cutscenes-mf-missing` routes to dappermint where macOS ≥26; trimmed pinned `sik-deps` later | Intro-video canary (M2) | WP2/WP3 |
| R9 | Game Mode / activation behaviour changes; 0.3 s hitch at engage | M | M | LaunchModel seam; activation via `NSRunningApplication`; state shown in UI | Native-feel canary | WP4 |
| R10 | Licensing: VKD3D-Proton fork (AGPL + Apple MSC), D3DMetal (beta, terminable) | M | M | Experimental tier is user-fetched and never exported; D3DMetal import-only, never embedded | Licence review before tier promotion | WP3 |
| R11 | Ad-hoc friction: Gatekeeper "Open Anyway", TCC and Keychain resets per update | H | M | No-quarantine local installs, real user dirs, token is replaceable, TCC attribution seam, docs | User reports | WP9/WP4 |
| R12 | Disk growth (diverging clones, Steam libraries, cached archives) | M | M | Refcount GC, archive cache policy, space checks before jobs, physical-usage measurement in M5 | `doctor` space report | WP1 |
| R13 | Non-APFS volumes break clonefile | L | M | Copy fallback with warning; exports refuse cross-volume standalone without confirmation | doctor | WP1 |
| R14 | Upstream 32-bit wined3d crash (12/26) and other lane-specific bugs | H | L | Routing rules in data; canaries | Canary matrix | WP3 |
| R15 | Scoped drives break launchers or games | M | L | Per-recipe `drives = "open"`; global flag flip | M2 canaries + T4/T5 | WP2 |
| R16 | Dependency churn (tauri-specta RC triple, TS 7) | M | L | Exact pins, triple upgrades, ts-rs fallback | Resolver errors | WP9 |
| R17 | msync across sleep/wake unverified | M | M | Wake handler checks sessions; signature for msync faults; recipe `sync = "server"` escape (own prefix only) | Sleep/wake canary (M5) | WP4 |
| R18 | First launch of exports is slow (Rosetta AOT per path, +8–40 s) | H | L | Prepare step at export; move detection; Sikarugir boots fastest of the lanes | — | WP7 |
| R19 | Bus factor (Whisky's fate) | M | H | Small crates with docs, data-driven quirks, CLI parity, upstreaming | — | WP0 |
| R20 | A malicious Windows program harms the user | L | H | Honest disclosure; hash-pinned supply chain; no claims of sandboxing | — | WP0 |

---

## 21. Milestones and work packages

### 21.1 Work packages and file ownership (disjoint)

Each WP works in its own worktree (`git worktree add ../wintomac-wt/<wp> -b <wp>/<slug> main`) and edits only the paths it owns. Shared files are split per domain up front, so no two WPs touch the same file.

| WP | Team focus | Owns (exclusive write access) |
|---|---|---|
| **WP0** Architecture & integration | contracts, composition root, CI glue | `Cargo.toml`, `rust-toolchain.toml`, `.cargo/`, `deny.toml`, `xtask/src/{main,deps,check,bindings}.rs`, `crates/wtm-model/`, `crates/wintomac-core/src/{lib,core,jobs,events}.rs`, `crates/wintomac-core/src/api/{mod,system}.rs`, `crates/wintomac-cli/src/{main.rs,cmd/mod.rs,cmd/system.rs}`, `docs/design/interfaces/README.md` |
| **WP1** Store, fetch, catalog | durable state and supply chain | `crates/wtm-store/`, `crates/wtm-fetch/`, `crates/wtm-catalog/`, `catalog/schema/`, `catalog/components.toml`, `xtask/src/catalog.rs`, `crates/wintomac-core/src/{services/artifacts.rs,api/engines.rs}`, `crates/wintomac-cli/src/cmd/artifacts.rs` |
| **WP2** Runtime & prefix | lanes, translator, templates, prefixes | `crates/wtm-runtime/`, `crates/wtm-prefix/`, `catalog/runtimes.toml`, `crates/wintomac-core/src/{services/prefix.rs,api/prefix.rs}`, `crates/wintomac-cli/src/cmd/prefix.rs` |
| **WP3** Graphics & planning | PE scan, renderers, planner, library | `crates/wtm-pe/`, `crates/wtm-render/`, `crates/wtm-plan/`, `catalog/{renderers,selection}.toml`, `crates/wintomac-core/src/{services/library.rs,api/library.rs}`, `crates/wintomac-cli/src/cmd/{game,plan}.rs` |
| **WP4** Supervisor & macOS | processes, shims, FFI | `crates/wtm-sys/`, `crates/wtm-supervisor/`, `crates/wtm-shim/`, `catalog/signatures.toml`, `crates/wintomac-core/src/{services/sessions.rs,api/launch.rs}`, `crates/wintomac-cli/src/cmd/run.rs` |
| **WP5** Steam | auth, library, downloads, client | `crates/wtm-steam/`, `catalog/steam.toml`, `crates/wintomac-core/src/{services/steam.rs,api/steam.rs}`, `crates/wintomac-cli/src/cmd/steam.rs`, `docs/design/checklists/steam-attended.md` |
| **WP6** Compat | recipes, ProtonDB, learned store | `crates/wtm-compat/`, `recipes/`, `xtask/src/recipes.rs`, `crates/wintomac-core/src/{services/compat.rs,api/compat.rs}`, `crates/wintomac-cli/src/cmd/compat.rs` |
| **WP7** Export | bundles for users | `crates/wtm-export/`, `crates/wtm-launchspec/`, `crates/wintomac-stub/`, `crates/wintomac-core/src/{services/export.rs,api/export.rs}`, `crates/wintomac-cli/src/cmd/export.rs` |
| **WP8** Quality & diagnostics | testkit, canaries, benches, doctor | `crates/wtm-diag/`, `crates/wtm-testkit/` (after M0), `crates/wtm-it/`, `testapps/` (moved from `spikes/testapps`), `catalog/macos.toml`, `xtask/src/{bench,testapps}.rs`, `crates/wintomac-core/src/{services/diag.rs,api/diag.rs}`, `crates/wintomac-cli/src/cmd/{doctor,canary,bench}.rs`, `scripts/ci/` |
| **WP9** UI | screens, IPC glue | `app/` (all of it, incl. `app/src-tauri/`). Can split into WP9a (`app/src/routes/{welcome,library,game}/`, shell) and WP9b (`app/src/routes/{steam,downloads,engines,export,diagnostics,settings}/`) |
| **WP10** Linux (M7) | VM runner | `crates/wtm-linux/`, later `crates/wintomac-vm/` |
| **WP11** Self-built lane (M6) | Wine build pipeline | `build/wine-cx/` (build scripts, patches, source manifests); catalog entries are handed to WP2 |

`[workspace.dependencies]` is pre-populated at M0 with every crate from research 07 §11 and the spikes' pins, so WPs rarely need to touch the root manifest. A new workspace dependency is a two-line WP0 PR.

### 21.2 Interface contracts

- **The contract is `crates/wtm-model` plus each domain's `api/<domain>.rs` DTO file**, all frozen at the end of M0. Each trait in §4.9 has a fake in `wtm-testkit` from day one, so every WP develops and tests against fakes before the real provider lands.
- **Change procedure:** a contract change is a small PR owned by WP0, reviewed by every consuming WP, merged to `main` first. Consumers then rebase. Additive changes (new optional field, new enum variant behind `#[non_exhaustive]`) need only WP0 review.
- **Each WP writes `docs/design/interfaces/<wp>.md`:** public functions, error kinds, invariants, and which fakes model them.

| Provider → consumer | Contract | Key invariants |
|---|---|---|
| WP1 → WP2, WP3, WP5, WP7 | `wtm-fetch::fetch_verified`, `extract_safely`, `wtm-store::{Paths, Receipt, Locks, Journal}`, `wtm-catalog::Catalog` | nothing appears under `artifacts/` unless verified and complete; locks are cross-process |
| WP2 → WP3, WP4, WP5, WP7 | `InstalledRuntime::{loader, ntdll, base_env, caps}`, `PrefixHandle`, `PrefixEnv`, `reconcile(ops)` | `PrefixEnv` is the only env source for a prefix; sync mode never changes without migration |
| WP3 → WP4, WP5, WP7, WP9 | `wtm-plan::plan`, `advance`, `LaunchPlan`, `Rejection`, `ApiProfile` | pure and deterministic; `inputs_hash` stable across runs |
| WP4 → WP2, WP5, WP7 | `WineExec` impl, `Supervisor::{launch, stop, reconcile_on_startup}`, `wtm-shim::write_bundle` | every spawned process is journaled, deadline-bounded and swept |
| WP5 → WP3, WP9 | `SteamAuth`, `LibraryProvider`, `SteamDownloader`, `SteamClientHost::ensure_ready` | never touches credentials; token only via `SecretStore` |
| WP6 → WP3 | `wtm-compat::resolve(inputs) -> EffectiveConfig` | pure; every value has a layer |
| WP7 → WP9 | `export_preview`, `export_game` | never writes into an existing bundle |
| WP8 → all | `wtm-testkit` fakes, canary matrix format, `doctor` checks | tests never leave a process or a lock behind |
| all → WP9 | `api/<domain>.rs` DTOs + generated `bindings.ts` | contract rules of §15.2 |

### 21.3 Milestones (exit criteria verifiable on this Mac)

| Milestone | Active WPs | Deliverables | Exit criteria |
|---|---|---|---|
| **M0 Contracts & skeleton** (~1 week, WP0 alone, then fan-out) | WP0 | Virtual workspace (moves `src/main.rs`), all crates as compiling stubs, `wtm-model` types and traits of §4, DTO skeletons, `wtm-testkit` fakes, `cargo xtask check` (deps graph, cargo-deny, fmt, clippy, bindings snapshot), catalog schema with the INVENTORY artifacts, app shell with `subscribe`/`Snapshot` | `cargo nextest run` and `cargo xtask check` green; `npm run tauri build -- --bundles app` produces an ad-hoc `.app` with no Finder window |
| **M1 One test app, done right** | WP1, WP2, WP3, WP4, WP8, WP9 | Install transaction + `import-local` + verify; providers for Sikarugir, Gcenx 11.21, dappermint; templates + clones + fixups + offline hive editor; PE scan; renderer strategies (EnvPrepend, AddOnlyPath, PrefixLink); planner with the §9.2 table; PrefixHost, stop ladder, sweeper, journal re-adoption; canary runner; `/welcome`, `/engines`, `/downloads` | `wintomac canary --matrix` reproduces spike 02 §13's PASS/FAIL verdicts for installed lanes; T2 chaos suite: an injected crash at every install/clone step recovers; `kill -9` of wintomac during a canary → restart re-adopts or cleans; **0 leaked processes across ≥100 cases** |
| **M2 Local games feel native** | WP2, WP3, WP4, WP6, WP8, WP9 | Fallback cursor + probes; M2 shims with Game Mode and activation; HUD parsing and stats; recipe engine with layers and "Why?"; engine profiles; ProtonDB side-car; drive and user-dir policy; snapshots and rollback; T4 suite; `/library`, `/game`, `/diagnostics` | Xonotic, vkQuake, UZDoom and Godot benchmarks launch from the library; Game Mode **on** in fullscreen (GUI lock) for one D3D11 and one GL title; forcing a broken first renderer shows an automatic fallback; Scoped drives verdict recorded; diag bundle produced and redaction verified |
| **M3 Steam** | WP5, WP9, WP2/WP4 support | QR auth, library (Web API + CM fallback), PICS enrichment, downloader decision (steamroom vs DepotDownloader), acf writer, lazy Steam prefix with pinned client and package server, health tailing, idle stop, `/steam` | Attended checklist (from spike 03 Q5) passes with the user logging in; a DRM-free Steam game playable after **1** scan; Spooky's Jump Scare Mansion (Steamworks) playable after **2** logins total; acf adoption verdict recorded |
| **M4 Export** | WP7, WP4 | Stub (guard, wait+exec, logging), standalone layout with frozen plan and first-run seeding, moved-bundle fixup, linked exports via `export-prepare`, licence folder, atomic re-export, `/export` | A standalone export runs with `wintomac.app` renamed and `$DATA/artifacts` moved aside; moving the `.app` triggers fixup and still runs; a linked Steamworks export keeps working after a Steam-prefix runtime migration with no re-export; login-relaunch guard verified across a logout |
| **M5 Hardening & updates** | all | Remote signed catalog + channels; migrations with rollback; D3DMetal import (the user downloads the DMG); controller test screen; TCC attribution measurement; sleep/wake handling; disk-usage measurement; mirror releases with sources; security review against §16 | Upgrade from M2-era data passes; rollback after a failed migration; security checklist signed off; T6 perf baselines stored |
| **M6 Self-built CX lane** | WP11, WP2 | Build from `crossover-sources-26.x` on this Mac, mirror with sources, `WineFlavor::SelfBuilt` provider | Canary matrix parity with Sikarugir; it becomes the default lane for shareable exports |
| **M7 M-Linux** | WP10 | steamac hand-off (v1 already labels), then a `wintomac-vm` helper | Desk Job Linux depot runs through the VM |
| **M8 ARM64 lane** (after the 2027 Apple Developer decision) | WP2, WP4, WP7 | FEX translator, arm64 templates, Developer-ID signing identity | Canary matrix on the arm64 lane, incl. KosmicKrisp |

### 21.4 Integration flow

1. WPs merge into their own branch only. WP0 assembles `int/m<k>` by merging WP branches in dependency order (WP1 → WP2 → WP3 → WP4 → WP6 → WP5 → WP7 → WP8 → WP9).
2. WP0 runs T0–T3 (and T4/T5 where the milestone needs them) on this Mac.
3. When the milestone's exit criteria hold, WP0 runs `git merge --no-ff int/m<k>` into `main` locally. Nothing is pushed (DECISIONS).
4. During a milestone, any WP can rebase on `main` at will. Contract changes land on `main` between milestones or as WP0 hot-fixes.

---

## 22. Open items and their seams

**DECISIONS.md "Open" is empty as of this writing ("None right now").** Several decided items explicitly defer a part to later, and some research questions are settled here only provisionally, pending a measurement. Each has a seam; the table shows what changes per option.

| Item | Seam | Option → what changes |
|---|---|---|
| **Self-built Wine lane** (decided: later milestone) | `RuntimeProvider` + `WineFlavor::SelfBuilt` + catalog `provenance` | *v1 prebuilt only:* `UpstreamReleaseProvider`, URLs to Sikarugir/Gcenx. *Add self-built:* new `ProjectReleaseProvider` entries (mirror + source tarball + patches) in `catalog/runtimes.toml`; new templates appear by digest; per-game migration is offered; exports gain a shareable lane. No change outside `wtm-runtime`, `build/wine-cx/` and catalog data |
| **Apple Developer Program** (decided: revisit 2027) | `Translator`, `SigningIdentity`, `requires_entitlement` on runtimes | *Stay ad-hoc:* ARM64 lanes filtered out by the planner; after macOS 28 the experience depends on Rosetta's games subset. *Join:* a `DeveloperId{team}` identity in settings (certificate in Keychain), `wtm-shim`/`wtm-export` sign the arm64 loader with `cross-architecture-support`, the ARM64 + FEX lane becomes eligible. *Join + notarize wintomac:* only the release pipeline changes (Homebrew cask possible). Nothing ever requires notarization to run |
| **Export semantics** (decided: DRM-free standalone, Steamworks linked, user override) | `wtm-export::resolve_mode(game, request)` | *Default:* as decided. *User forces Standalone on a Steamworks game:* the export gets its own Steam prefix inside `exports/<id>` (second client login, ~1.7 GB), plan frozen. *User forces Linked on a DRM-free game:* no runtime embedded; depends on wintomac; runtime pinned against GC |
| **D3DMetal acquisition** (decided: guided import while the licence forbids auto-download) | Artifact acquisition kind: `CatalogDownload` vs `UserImport` | *Import (now):* `ImportGptk` job. *If Apple's terms change:* a catalog entry with `acquisition = "catalog"` still subject to `redistributable` for exports. The planner and renderer strategy are unchanged |
| **Steam download mechanism** (ours to choose) | `SteamDownloader` | *steamroom-client:* 1 wintomac scan covers downloads. *DepotDownloader:* +1 persisted scan, per-account HOME. *Wine client:* no extra scan; needs the client and CEF. Only `wtm-steam::download` and the login-budget text change |
| **Steam library source** | `LibraryProvider` | Web API (default) / CM via steam-vent / pasted API key. UI unchanged |
| **Steam prefix lane** | `PrefixRole::SteamClient` lane from catalog | *Sikarugir (default):* env overlays per process. *dappermint (macOS 26+):* renderer switching uses `PrefixLink`, so launches into the Steam prefix serialise renderer reconcile. *v2 native-Steam bridge:* a new `SteamClientHost` implementation, games may get per-game prefixes again |
| **Linux-only games** (ours to choose) | `LinuxRunner` | *Unsupported (v1 label)* / *SteamacHandoff* / *KrunRunner (M7)*. Classification and preference order unchanged |
| **Library launch model** (provisional: M2 DirectShim) | `LaunchModel` | *DirectShim:* our child, pid and log ownership. *LaunchServicesStub:* not our child, tracked by pid + kqueue, logs via file (already the log model). Switchable per recipe or globally via catalog flag |
| **Drive policy** (provisional: Scoped) | `DrivePolicy` | *Scoped:* `z:` removed, DOS paths via mapped drives. *Open:* `z:` → `/`. One catalog flag flips the default; recipes can override per game |
| **TCC attribution** (provisional: Inherit) | `TccAttribution` | *Inherit:* prompts name wintomac, grants reset per wintomac update. *Disclaim:* each shim is its own identity via a private API; grants survive until the runtime changes |
| **Catalog source** (v1: bundled) | `CatalogSource` | *Bundled:* data changes ship with app releases. *Remote signed:* data-only updates, channels, faster recovery (§19) |
| **Windows username in prefixes** | template user-identity step | *Host username (Wine default)* / *fixed name*: changes only template creation and the clone fixup |

---

## Appendix A: an example `plan.json` (abridged)

```json
{
  "planVersion": 1,
  "kind": "game",
  "game": "local:2f1c…",
  "runtime": { "id": "wine.cx.sikarugir", "version": "11.0_1", "sha256": "67e29fb3…200a0e" },
  "translator": "rosetta2",
  "prefix": "g-vkquake-67e29fb3",
  "sync": "msync",
  "chain": [
    { "renderer": "winevulkan+moltenvk-1.4.2", "strategy": "envOnly", "why": "api=vulkan x64, table default" }
  ],
  "rejected": [
    { "renderer": "moltenvk-fork-4.8", "reason": "experimental tier disabled" },
    { "renderer": "kosmickrisp-sdk-1.4.363.0", "reason": "unix_arch arm64 != runtime x86_64" }
  ],
  "chosen": 0,
  "program": { "exe": "D:\\vkQuake.exe", "args": ["-basedir", "D:\\"], "cwd": "D:\\" },
  "launchModel": { "directShim": { "bundle": "shims/local-2f1c-67e29fb3.app" } },
  "env": [
    { "k": "WINEPREFIX", "v": "…/prefixes/g-vkquake-67e29fb3/pfx", "layer": "system" },
    { "k": "SikarugirAppWine11", "v": "1", "layer": "lane-quirk" },
    { "k": "DYLD_FALLBACK_LIBRARY_PATH", "v": "…/artifacts/runtimes/wine-devel-11.21-9909b486/…/lib:/usr/lib", "layer": "lane-requires" },
    { "k": "VK_DRIVER_FILES", "v": "…/artifacts/renderers/moltenvk-1.4.2-f95765a6/…/MoltenVK_icd.json", "layer": "renderer" },
    { "k": "WINEMSYNC", "v": "1", "layer": "prefix-sync" },
    { "k": "WINEDLLOVERRIDES", "v": "winemenubuilder.exe=d;winedbg.exe=d;mscoree,mshtml=d", "layer": "merged" },
    { "k": "MTL_HUD_LOG_ENABLED", "v": "1", "layer": "diagnostics" }
  ],
  "prefixOps": [],
  "deadlines": { "firstWindowS": 60, "exitGraceS": 10 },
  "provenance": { "catalogRev": "2026.11.01-1", "recipeRev": "none", "artifactSetHash": "…", "inputsHash": "…" }
}
```

## Appendix B: how this proposal answers the spike "implications" lists

| Spike implication | Where it lands |
|---|---|
| 01: runtime provider needs per-lane launch facts and a deps artifact | §4.3 `RuntimeSpec`, §7.1 `requires` |
| 01: content-addressed, never-moved runtimes; pre-warm; export prepare | §5 rule 2, §7.2 step 8, §14.3 |
| 01: prefix creation is a clone; registry fixups; user links | §8.2, §8.4 |
| 01: sync is a prefix-wide invariant | §4.5 `PrefixEnv`, §6.2 |
| 01/02: overlays are strategies (EnvPrepend, PrefixLink, AddOnlyPath, RuntimeClone) | §4.4, §7.3 |
| 01/02: crashes must exit, not hang; supervisor with hard timeout | §6.4–6.6, §8.1 |
| 01/02/03: explicit env, no DYLD through SIP binaries | §0 item 6, §2 |
| 02: pin MoltenVK 1.4.2; D3D9 → wined3d-vk; KK blocked; vendor override | §7.3, §9.2, §13.1 |
| 02: Metal HUD telemetry on stderr | §6.7 |
| 02/04: process hygiene as a product requirement | §6.5 |
| 03: Steam prefix on Sikarugir; pinned client via package server; health from logs | §8.7, §11.2 |
| 03: auth module; DepotDownloader HOME isolation; acf writer + PICS | §11 |
| 04: LaunchModel seam (DirectShim / LaunchServicesStub); shim module; loader + ntdll paths | §4.7, §6.3, §14 |
| 04: activation must be handed over; UI shows Game Mode state | §6.3 step 8, §15.1 |
| 04: login relaunch guard; benchmarks refuse locked screens | §14.5, §18.2 |
| 05: workspace shape, placeholder `build.rs`, deployment target, `targets = ["app"]`, specta triple, IPC type rules | §3, §15.2, §15.4 |
