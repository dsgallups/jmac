# Proposal A: native-feel first

- **Status:** proposal (one of several competing designs). **Date:** 2026-11-01. **Author angle:** optimise for games *feeling* native on Apple Silicon: frame pacing, Game Mode, display, input, controllers, fast launch, polished Mac UX. The best measured renderer is the default path, not an option.
- **Inputs:** [DECISIONS](../DECISIONS.md) (requirements), [research digest](../research/00-digest.md) and docs 01–08, the five spike reports [S01 runtime](../spikes/01-runtime.md), [S02 graphics](../spikes/02-graphics.md), [S03 Steam](../spikes/03-steam.md), [S04 native feel](../spikes/04-native-feel.md), [S05 toolchain](../spikes/05-toolchain.md), and [spikes/INVENTORY.md](../../spikes/INVENTORY.md). Where a spike measured something on this Mac, the spike wins over research.
- **Labels:** **[M]** measured in a spike on this Mac (section cited). **[R]** from research. **[I]** my inference; each one is either cheap to check or named in the risk register.

---

## 0. Key choices in one page

1. **One primary lane, chosen for feel.** Sikarugir `WS12WineSikarugir11.0_1` hosts every Windows game and the Steam prefix. It has the fastest boot (6.3 s warm), the fastest msync fast path (0.07 µs uncontended wait, 100x faster than no sync), clean 32-bit behaviour, and env-selected renderer overlays (`WINEDLLPATH_{DXMT,DXVK,D9VK,D3DMETAL,CNCD}`) that switch renderers per launch with zero prefix churn [M S01 Q2/Q4/Q5, S02 §8]. We ship it with a pinned, hashed `sik-deps` dylib set (from Gcenx 11.21 plus MoltenVK 1.4.2). dappermint 4.8.1 is the CX fallback on macOS 26+. Gcenx upstream is a bisect lane and the dylib source, never a default.
2. **Metal-native renderers by default, picked per API from the measured matrix** (§8): DXMT for D3D10/11, D3DMetal for D3D12 x64 when the user imported GPTK, otherwise the engine's DX11 switch onto DXMT, then Wine vkd3d on MoltenVK 1.4.2. wined3d's Vulkan renderer handles D3D9, and WineMetalGL handles **all** OpenGL. MoltenVK is pinned to 1.4.2 on every lane. Each choice has a fast, unambiguous failure signal and a remembered winner.
3. **Every game is its own Mac app.** wintomac generates a hidden per-game shim bundle whose `CFBundleExecutable` *is* a clone of the Wine loader. It `posix_spawn`s that shim directly at user-interactive QoS. This gives the Dock name and icon, Cmd-Tab, a stable bundle ID (and with it the Metal shader cache, [I]), and **Game Mode on** in fullscreen, while wintomac keeps the pid, the logs and the exit status [M S04 §1.4–1.5]. Exports use the LaunchServices stub with a wait-then-`exec` model [M S04 §1.3].
4. **Launch is a clone plus a warm server.** A prefix is an APFS clone of a settled, pre-validated template (0.27 s instead of 6–17 s) [M S01 Q6]. When a game's page is open, wintomac pre-starts that prefix's wineserver, which cuts process start from ~1.4 s to ~0.35 s [M S01 Q2]. Runtimes live at content-addressed paths that never move, because the Rosetta AOT cache is keyed by path [M S01 Q2].
5. **One prefix host per wineserver.** Every Wine process for a prefix goes through a single `PrefixHost` actor with one env builder. That enforces the sync-mode invariant (a mismatch kills the client with rc=1 [M S01 Q5]), disables winedbg, applies a hard watchdog, and sweeps leaked processes. Leaked Wine GUI processes were present at the one WindowServer freeze on this Mac [M S02 §0].
6. **Steam with the fewest scans.** wintomac does one QR scan with our own keyless `IAuthenticationService` client (`platform_type=1`), and that token drives library, PICS and (target) downloads. DRM-free Steam titles never touch the Windows client. The pinned Windows client in the shared CX prefix is started, and logged into through Valve's own UI, only the first time a Steamworks title is played [M S03].
7. **Crates split by team.** The workspace is split into crates by team so that M1 can run 8 parallel worktrees with disjoint file ownership against frozen contracts in `wtm-model`. A `FakeCore` lets the UI ship in parallel.

---

## 1. Native-feel targets (the acceptance bar)

These are the numbers the milestone gates check (§17, §19). Each one is derived from a spike measurement on this Mac.

| # | Target | Budget | Basis |
|---|---|---|---|
| T1 | "Add game" to a ready prefix | ≤ 1 s | clone 0.27 s + profile writes [M S01 Q6] |
| T2 | Play → Windows process running, warm server | ≤ 0.5 s | 0.35 s against a running wineserver [M S01 Q2] |
| T3 | Play → Windows process running, cold server | ≤ 1.8 s | 1.46 s on `sik` [M S01 Q2] |
| T4 | Steady-state frame pacing, vsync on | HUD p50 = 1 refresh, p99 ≤ 2 refreshes | DXMT fullscreen 8.33/8.34 ms at 120 Hz [M S02 §12, S04 §3.2] |
| T5 | Game Mode | "on" ≤ 1 s after the game is fullscreen + frontmost; one-off hitch ≤ 350 ms | 0.56 s; 312–319 ms hitch [M S04 §1.5, §3.3] |
| T6 | Dock/Cmd-Tab identity | game title + icon, one Dock entry, bundle ID `io.github.dsgallups.wintomac.lib.<slug>` | [M S04 §1.4] |
| T7 | Quit | Dock icon gone ≤ 1 s after the last game process; wineserver gone ≤ 5 s; zero leaked Wine processes | 40 ms typical, one 15 s linger seen [M S04 §1.3] |
| T8 | Crash | detected and classified ≤ 4 s; never a hang | winedbg off: rc=5 in 3.2 s [M S01 Q6] |
| T9 | Launcher overhead while a game runs | wintomac main process < 1% of one core | [I] |
| T10 | Idle Steam prefix | ≤ 2.3 GB footprint, ≤ 6% of one core; auto-stopped after 10 min idle | 2.2 GB, 4.6–6.9% [M S03 Q1] |
| T11 | Logins | 1 QR scan for any library and DRM-free play; +1 Valve-UI sign-in only on the first Steamworks launch | §10 |

---

## 2. Measured facts that shape this design

| Fact [M] | Design consequence |
|---|---|
| Upstream Wine cannot hold DXMT/D3DMetal/msync; `sik` and `cxg` can (S01 Q5, S02 §6) | CX lane hosts everything; upstream lane is never the default |
| `sik` needs `SikarugirAppWine11=1`, `DYLD_FALLBACK_LIBRARY_PATH=<deps>:/usr/lib`, `VK_DRIVER_FILES` (S01 Q1) | Lane quirks are **data** in the runtime pin; `sik-deps` is a second pinned artifact |
| SIP-protected binaries strip `DYLD_*` (S02 §2, S03 Q1) | We `posix_spawn` Wine directly with a complete envp; never via `/bin/sh`, `env`, `perl` |
| `WINEDLLPATH` cannot shadow builtins; `WINEDLLPATH_PREPEND` doesn't exist; `sik`'s five CX vars are true prepend overlays (S01 Q4) | Renderer install modes: `EnvPrepend` (default on `sik`), `AddDllPath`, `PrefixLink`, `RuntimeClone` |
| Symlinked native DLLs in `system32` are inert without `=n,b` (S01 Q4) | PrefixLink overlays can sit in place; activation is per process via `WINEDLLOVERRIDES` |
| MoltenVK 1.4.0 breaks every 32-bit Vulkan path; 1.4.2 fixes them (S02 §2) | Pin MoltenVK 1.4.2 via `VK_DRIVER_FILES` on every lane; MoltenVK build is part of renderer identity |
| DXVK d9vk / DXVK 3.x need `geometryShader`, absent on stock MoltenVK and SDK KosmicKrisp (S02 §3–4) | D3D9 default = wined3d-Vulkan; DXVK-d9vk and DXVK 3.1.1 only on the opt-in MoltenVK fork |
| `sik` Apple GL rejects 3.2+ core contexts without the forward-compatible bit; WineMetalGL gives GL 4.6 with real vsync pacing on all lanes (S02 §8, §10) | All OpenGL goes to WineMetalGL by default |
| wined3d (GL or VK) caps D3D11 at FL 9_3 (S02 §2, §9) | wined3d is never a D3D10/11 fallback |
| A Wine process is a game only if its executable sits in `X.app/Contents/MacOS` with game keys; Dock identity needs `exe name == CFBundleExecutable` (S04 §1.4) | Per-game shim bundle with the loader as `CFBundleExecutable` |
| Direct spawn of that shim reaches Game Mode **on** in fullscreen; spawning an outside loader never does (S04 §1.3, §1.5) | Library launches are direct spawns (keep pid/stdio); never `bin/wine` |
| Immediate `exec` from a LaunchServices stub loses identity; wait-then-exec works (S04 §1.3) | Export stub waits for identification (bounded) before `exec` |
| Activation can be refused while the user types elsewhere (S04 §1.3) | wintomac yields activation to the game explicitly |
| Quit Apple Events need Automation consent (S04 §1.4) | Stop = Wine-side close → SIGTERM → `wineserver -k`; never Apple Events |
| Rosetta AOT cache keyed by path: +8–14 s first boot per new path (S01 Q2) | Content-addressed immutable runtime dirs; prewarm on install; exports run a "prepare" pass |
| Template clone 0.27 s; no fixups for same user + runtime; 10–16 runtime-path registry values to rewrite on relocation (S01 Q6) | Prefix = clone of a validated template; export fixup pass |
| Sync mode is a per-wineserver invariant (S01 Q5) | `SyncMode` is a prefix property; one env builder per prefix |
| winedbg turns crashes into hangs (S01 Q4/Q6, S02 §5) | `winedbg.exe=d` always, plus AeDebug off in templates, plus a watchdog |
| Metal HUD per-frame lines arrive on the process's stderr (S02 §1) | Frame telemetry by tailing the game's log file; no unified-log dependency |
| Wine reports ProMotion as 120 Hz, the 165 Hz panel as 165 (S04 §3.1) | No refresh-rate workaround needed; frame caps are optional |
| RetinaMode is prefix-global, read once per process (S04 §2.1) | Per-launch registry delta before spawn (works in the shared Steam prefix too) |
| `sik` winebus has SDL2 + IOHID; `cxg` IOHID only (S04 §4) | Controllers go through SDL2 from `sik-deps` |
| Steam client on `sik`: login window in 6 s; `steam.cfg` blocks updates; old builds installable via `-overridepackageurl` + local HTTP/1.1 (S03 Q1) | Pinned client served from Valve's CDN through our localhost server |
| macOS relaunched a fullscreen game at login after the forced reboot (S04 §1.6) | Export stub has a login-relaunch guard |
| `perl -e 'alarm…exec @ARGV'` silently "succeeds" on exec failure (S05 §8) | Test harnesses use Rust timeouts; any shell wrapper uses `exec { $ARGV[0] } @ARGV or die` |

---

## 3. Cargo workspace and module layout

The research-07 workspace is extended, verified as buildable in [S05](../spikes/05-toolchain.md). The single `wintomac-core` crate is **split by owning team**. Each crate is one worktree's property, compiles on its own, and depends only on `wtm-model` plus the crates listed beside it. No crate except `app/src-tauri` depends on Tauri. CI enforces this: `cargo tree -e normal -p <crate> | grep -q tauri` fails for every `crates/*`.

```
wintomac/
├── Cargo.toml                    # virtual workspace, resolver 3, edition 2024 (owner: integrator)
├── rust-toolchain.toml           # 1.99
├── .cargo/config.toml            # [env] MACOSX_DEPLOYMENT_TARGET = "15.0"  (S05 §2)
├── crates/
│   ├── wtm-model/                # contracts: IDs, domain types, traits, errors. No IO. (owner: integrator, frozen at M0)
│   │   └── src/{lib,ids,game,source,runtime,renderer,prefix,recipe,plan,job,session,event,error,host}.rs
│   ├── wtm-platform/             # macOS glue (objc2, libc). Depends: wtm-model
│   │   └── src/{paths,spawn,qos,kqueue,procinfo,activation,gamemode,windows,bundle,codesign,
│   │            lsregister,clonefile,keychain,activity,display,gamecontroller,notify}.rs
│   ├── wtm-fetch/                # resumable downloads, sha256, safe extraction. Depends: wtm-model
│   │   └── src/{lib,http,resume,verify,extract,pins,cache}.rs
│   ├── wtm-runtime/              # runtime catalog, install, deps artifact, templates, AOT prewarm, validation
│   │   └── src/{lib,catalog,install,lane,quirks,template,validate,gc}.rs        # deps: model, fetch, platform
│   ├── wtm-render/               # renderer store, builtin marking, install modes, D3DMetal import, chains
│   │   └── src/{lib,catalog,store,mark,mode,d3dmetal,vulkan,defaults,chain}.rs  # deps: model, fetch, platform
│   ├── wtm-prefix/               # prefix lifecycle, registry I/O, drive map, PrefixLink, snapshots, migration
│   │   └── src/{lib,create,profile,reg,drives,shellfolders,links,snapshot,migrate,meta}.rs  # deps: model, platform
│   ├── wtm-launch/               # planner, env builder, PrefixHost, supervisor, shims, telemetry, fallback
│   │   └── src/{lib,planner,env,host,supervisor,classify,watchdog,shim,hud,fallback,stop,sweep}.rs
│   │                             # deps: model, platform (consumes runtime/render/prefix via traits only)
│   ├── wtm-compat/               # PE scan, engine profiles, recipes, layering, ProtonDB, learned results
│   │   └── src/{lib,pe,engine,recipe,schema,layer,protondb,learned,flags}.rs   # deps: model
│   ├── wtm-steam/                # auth, library, PICS, downloads, acf, Steam prefix service, client pinning
│   │   └── src/{lib,auth,token,library,enrich,pics,classify,download/{mod,depotdl,steamroom},
│   │            acf,vdf,client/{mod,provision,pinserver,health,launch}}.rs # deps: model, fetch, platform
│   ├── wtm-export/               # .app export (standalone/linked), icon pipeline, stub launch spec
│   │   └── src/{lib,standalone,linked,icon,squircle,plist,fixup,prepare}.rs     # deps: model, platform
│   ├── wtm-store/                # library.sqlite, config.toml, migrations, art cache index
│   │   └── src/{lib,db,schema,config,migrate}.rs                                  # deps: model
│   ├── wtm-testkit/              # fakes for every trait, contract suites, Wine test-app runner, GUI lock
│   │   └── src/{lib,fakes,contracts,testapps,kv,guilock,screen,sweep,expect}.rs
│   ├── wintomac-core/            # facade: CoreApi trait, Core (real), FakeCore, JobManager, EventSink, IPC types
│   │   └── src/{lib,api,core,fake,jobs,events,ipc,wiring}.rs                     # (owner: integrator)
│   ├── wintomac-cli/             # bin "wintomac": play, install, bench, doctor, export, recipe lint
│   └── wintomac-stub/            # std-only exported-app launcher (~320 KB, S05 §5a)
├── app/                          # SvelteKit 3 SPA + src-tauri (package wintomac-app)
│   ├── src/{routes,lib/{bindings.ts,stores,components}}/
│   └── src-tauri/src/{main,lib,bridge,menu,dock,art_scheme}.rs, src-tauri/src/commands/*.rs
├── data/
│   ├── pins/runtimes.toml        # runtime + deps artifacts, quirks, caps        (owner: WP-A)
│   ├── pins/renderers.toml       # renderer artifacts, modes, tiers               (owner: WP-B)
│   ├── pins/tools.toml           # DepotDownloader, SteamSetup, winetricks        (owner: WP-F)
│   └── steam/client/<build>.vdf  # pinned steam_client_win64 manifests (text, ours)  (owner: WP-F)
├── recipes/{steam/<appid>.toml, other/<slug>.toml, engines/*.toml}               (owner: WP-E)
├── testapps/                     # moved from spikes/testapps; shipped in the app as Resources/testapps (owner: WP-H)
├── tests/wine/expectations.toml  # verified matrix from S02 summary.tsv              (owner: WP-H)
├── tools/{protondb-index,protonfixes-import,recipes-compile}/   # build-time Rust bins (owner: WP-E)
└── docs/
```

- **Why not one core crate:** with eight teams in parallel, one crate means one `lib.rs` and shared module trees. That gives constant merge conflicts and whole-crate recompiles. Crates give each team a compile and test boundary and a public API that `wtm-model` traits pin down.
- **Dependency direction:** `wtm-model` ← everything. `wtm-launch` never imports `wtm-runtime`/`wtm-render`/`wtm-prefix`. It receives resolved handles through traits, so launch can be tested with fakes and teams don't block each other. Only `wintomac-core/src/wiring.rs` knows all the concrete types.
- **Profiles** (from S05 §5b): the shipping `release` profile keeps fat LTO + `codegen-units=1`, and the stub uses `opt-level="z"`. A `release-fast` profile (thin LTO, 16 CGUs) is for iteration. `bundle.targets = ["app"]` stays checked in: agent and dev builds never build a DMG, which opens Finder windows (S05 §0).
- **Dev vs product root:** debug builds default to `~/Library/Application Support/wintomac-dev/`, so teams reuse the spike downloads. Release builds use `wintomac/`. `WINTOMAC_HOME` overrides both.

---

## 4. Core domain model (`wtm-model`)

All IPC-visible integers follow S05's specta rules: no bare `u64`/`i64` (use `Bytes`/`Millis`, exported as `number`, or `String`), no `f64` in IPC. Derive `Serialize`/`Deserialize` only in the direction each type needs.

```rust
// ids.rs: stable, string-backed IDs (IPC-safe, human-readable in logs and paths)
pub struct GameId(String);      // "steam:588430" | "local:<uuid>"
pub struct RuntimeId(String);   // "sik-11.0_1-67e29fb3"  (lane-version-sha8 of the main artifact)
pub struct RendererId(String);  // "dxmt-0.80-8f260e36" | "moltenvk-1.4.2-f95765a6"
pub struct PrefixId(String);    // "game.<slug>" | "steam.<steamid>" | "export.<bundle-id>"
pub struct TemplateId(String);  // "<runtime-id>/t<profile_rev>"
pub struct JobId(u32);
pub struct SessionId(u32);
pub struct Sha256(pub [u8; 32]);
#[specta(type = specta_typescript::Number)] pub struct Bytes(pub u64);
#[specta(type = specta_typescript::Number)] pub struct Millis(pub u64);

// game.rs
pub struct Game {
    pub id: GameId,
    pub title: String,
    pub sources: Vec<SourceRef>,      // owned via Steam and/or added locally
    pub builds: Vec<BuildAvail>,      // what platforms exist upstream
    pub chosen: Option<ChosenBuild>,  // Mac > Windows > Linux (DECISIONS)
    pub install: InstallState,
    pub art: ArtRefs,                 // served via wtm://art/<id>/<kind>
    pub compat: CompatSummary,        // our rating, ProtonDB hint, flags
}
pub enum Platform { MacNative, Windows, Linux }
pub enum Arch { X86, X64, Arm64 }
pub struct BuildAvail { pub platform: Platform, pub arch: Arch, pub source: SourceKind }
pub enum InstallState {
    NotInstalled,
    Installing { job: JobId },
    Installed { root: PathBuf, size: Bytes, build: Option<String>, layout: InstallLayout },
    UpdateAvailable { root: PathBuf, current: String, latest: String },
    Broken { reason: String },
}
pub enum InstallLayout { SteamPrefix { appid: u32 }, Library { slug: String }, External { path: PathBuf } }

// source.rs: library sources (Steam now; GOG/Epic later)
pub enum SourceKind { Steam, Local /* later: Gog, Epic */ }
pub enum SourceRef { Steam { appid: u32, steamid: String }, Local { root: PathBuf } }
pub trait LibrarySource: Send + Sync {
    fn kind(&self) -> SourceKind;
    async fn refresh(&self, cx: &JobCx) -> Result<Vec<SourceEntry>, SourceError>;
    async fn install(&self, e: &SourceEntry, p: Platform, to: &InstallTarget, cx: &JobCx)
        -> Result<InstalledBuild, SourceError>;
    async fn uninstall(&self, b: &InstalledBuild, cx: &JobCx) -> Result<(), SourceError>;
    fn requirements(&self, b: &InstalledBuild) -> LaunchRequirements; // e.g. needs_steam_client
}

// runtime.rs: a pinned Wine build ("lane" = family with shared capabilities)
pub enum Lane { Cx, Upstream, SelfBuiltCx /* M6 */, Arm64Fex /* 2027 seam */ }
pub enum CpuTranslator { Rosetta, Fex { build: String } }
pub struct LaneCaps {
    pub msync: bool, pub macdrv_functions: bool,           // DXMT/D3DMetal need the latter
    pub prepend_vars: Vec<PrependVar>,                     // Dxmt, Dxvk, D9vk, D3dmetal, Cncd
    pub winebus: WinebusBackends,                          // { sdl, iohid }
    pub vk: VkLoading,                                     // Loader (VK_DRIVER_FILES works) | DirectMoltenVk
    pub gl_core_needs_fwd_compat: bool, pub gstreamer: Tri, pub min_macos: MacosVersion,
}
pub struct LaneQuirks {
    pub env: BTreeMap<String, String>,                     // e.g. SikarugirAppWine11=1
    pub dyld_fallback: Vec<ArtifactPath>,                  // e.g. deps/sik-deps-…/lib, then /usr/lib
    pub vk_driver_files_required: bool,
}
pub struct RuntimeHandle {                                 // what wtm-launch receives
    pub id: RuntimeId, pub lane: Lane, pub translator: CpuTranslator,
    pub root: PathBuf, pub loader: PathBuf, pub ntdll: PathBuf, pub wineserver: PathBuf,
    pub caps: LaneCaps, pub quirks: ResolvedQuirks,       // artifact paths already absolute
    pub template: TemplateId, pub validation: ValidationReport,
}
pub trait RuntimeProvider: Send + Sync {
    fn installed(&self) -> Vec<RuntimeHandle>;
    fn resolve(&self, id: &RuntimeId) -> Result<RuntimeHandle, RuntimeError>;
    fn default_for(&self, need: &LaneNeed) -> Result<RuntimeId, RuntimeError>;
    async fn install(&self, id: &RuntimeId, cx: &JobCx) -> Result<RuntimeHandle, RuntimeError>;
    async fn remove(&self, id: &RuntimeId) -> Result<(), RuntimeError>;   // refuses if referenced
}

// renderer.rs
pub enum Api { D3D12, D3D11, D3D10, D3D9, D3D8, DDraw, OpenGl { major: u8, minor: u8 }, Vulkan }
pub enum RendererKind {
    D3dMetal, Dxmt, DxvkMacos, Dxvk3, WineD3dVk, WineD3dGl, Vkd3dWine, Vkd3dProton,
    WineMetalGl, AppleGl, CncDdraw, WineVulkan,
}
pub enum Tier { Default, Fallback, Experimental /* opt-in, user-fetched, licence-gated */ }
pub enum InstallMode {
    EnvPrepend { var: PrependVar, dir: PathBuf },                // sik: no prefix/runtime change
    AddDllPath { dir: PathBuf },                                 // new DLL names (winemetalgl)
    PrefixLink { links: Vec<DllLink>, overrides: Vec<DllOverride> }, // native PE symlinks + =n,b
    RuntimeClone { patch: RuntimePatch },                        // D3DMetal on lanes w/o CX vars
    EnvOnly,                                                     // wined3d-VK, vkd3d, Apple GL
}
pub struct RendererHandle {
    pub id: RendererId, pub kind: RendererKind, pub tier: Tier,
    pub apis: Vec<Api>, pub arches: Vec<Arch>,
    pub mode: InstallMode, pub env: BTreeMap<String, String>, pub overrides: Vec<DllOverride>,
    pub vk_driver: Option<RendererId>,                           // MoltenVK build in use
}
pub struct RendererChoice {
    pub renderer: RendererId, pub vk_driver: Option<RendererId>,
    pub api_switch: Vec<String>,                                 // e.g. ["-dx11"] (engine profile)
    pub why: Provenance,
}
pub trait RendererStore: Send + Sync {
    fn resolve(&self, id: &RendererId, rt: &RuntimeHandle) -> Result<RendererHandle, RenderError>;
    fn candidates(&self, api: Api, arch: Arch, rt: &RuntimeHandle, host: &HostFacts) -> Vec<RendererId>;
    async fn install(&self, id: &RendererId, cx: &JobCx) -> Result<(), RenderError>;
    async fn import_d3dmetal(&self, dmg: &Path, cx: &JobCx) -> Result<RendererId, RenderError>;
}

// prefix.rs
pub enum PrefixKind { PerGame(GameId), SteamShared { steamid: String }, Export { bundle_id: String }, Scratch }
pub enum SyncMode { Msync, Server }               // esync exists on no lane (S01 Q5)
pub struct PrefixMeta {                            // prefixes/<id>/wintomac-prefix.toml
    pub id: PrefixId, pub kind: PrefixKind, pub pfx: PathBuf,
    pub runtime: RuntimeId, pub template: TemplateId, pub sync: SyncMode,
    pub profile_rev: u32, pub links: OverlayManifest, pub applied_reg: RegStateHash,
    pub drives: Vec<DriveMap>, pub snapshots: Vec<SnapshotRef>,
}
pub trait PrefixManager: Send + Sync {
    async fn create(&self, kind: PrefixKind, rt: &RuntimeHandle) -> Result<PrefixMeta, PrefixError>;
    fn get(&self, id: &PrefixId) -> Result<PrefixMeta, PrefixError>;
    async fn apply_links(&self, id: &PrefixId, want: &[DllLink]) -> Result<(), PrefixError>; // host lock held
    fn reg_delta(&self, id: &PrefixId, want: &[RegValue]) -> Vec<RegValue>;  // what differs from applied
    async fn snapshot(&self, id: &PrefixId, label: &str) -> Result<SnapshotRef, PrefixError>;
    async fn migrate(&self, id: &PrefixId, to: &RuntimeHandle, cx: &JobCx) -> Result<(), PrefixError>;
    async fn delete(&self, id: &PrefixId, keep_saves: bool) -> Result<(), PrefixError>;
}

// recipe.rs: effective configuration with provenance (doc 05 §3 schema is the input)
pub enum Layer { Default, EngineProfile(String), Recipe(String), Variant(String, u8), Learned, User }
pub struct Resolved<T> { pub value: T, pub from: Layer }
pub struct EffectiveConfig {
    pub build: Resolved<Platform>,
    pub lane: Resolved<Lane>, pub runtime_pin: Option<Resolved<RuntimeId>>,
    pub sync: Resolved<SyncMode>, pub needs_steam_client: Resolved<bool>,
    pub exe: Resolved<String>, pub args: Resolved<Vec<String>>, pub cwd: Resolved<Option<String>>,
    pub renderer_chain: Resolved<Vec<ChainStep>>,       // ordered, filtered by caps at plan time
    pub display: DisplayCfg,  // retina, dpi, frame_cap, metalfx_spatial, hud
    pub input: InputCfg,      // option_is_alt (default true), command_is_ctrl (default false)
    pub cpu: CpuCfg,          // advertise_avx, cpu_topology
    pub env: Vec<Resolved<(String, Option<String>)>>,   // None = unset
    pub dll_overrides: Vec<Resolved<DllOverride>>,
    pub registry: Vec<Resolved<RegValue>>, pub file_edits: Vec<Resolved<FileEdit>>,
    pub winetricks: Resolved<Vec<String>>, pub watchdog: Resolved<WatchdogCfg>,
    pub known_issues: Vec<String>,
}
pub trait CompatEngine: Send + Sync {
    fn scan(&self, install_root: &Path, exe_hint: Option<&str>) -> Result<ScanReport, CompatError>;
    fn resolve(&self, game: &Game, scan: &ScanReport, user: &UserOverrides, learned: &LearnedView)
        -> EffectiveConfig;
}

// plan.rs: the single artefact handed to the supervisor (pure data, snapshot-tested)
pub struct LaunchPlan {
    pub game: GameId, pub prefix: PrefixId, pub runtime: RuntimeId,
    pub model: LaunchModel,
    pub program: PathBuf,                 // shim loader, never <runtime>/bin/wine
    pub argv: Vec<String>,                // [C:\…\game.exe, args…]
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,    // complete; spawned with an empty base env
    pub reg_delta: Vec<RegValue>,         // applied (via the prefix host) only if non-empty
    pub links: Vec<DllLink>,              // PrefixLink delta (empty on sik defaults)
    pub renderer: RendererChoice, pub fallbacks: Vec<RendererChoice>,
    pub sync: SyncMode, pub qos: Qos,     // UserInteractive
    pub watchdog: WatchdogCfg,            // early_exit 20 s, first_window 60 s, stop_grace 5 s
    pub signatures: Vec<LogSignature>,    // fail/advance patterns for this renderer
    pub telemetry: Telemetry,             // metal_hud overlay, hud_log, wine_fps
    pub log: PathBuf,                     // stdout+stderr file (survives a wintomac crash)
    pub provenance: Vec<(String, Layer)>,
}
pub enum LaunchModel {
    DirectShim { bundle: PathBuf },                 // M2: library default
    LaunchServicesStub { bundle: PathBuf },         // M1: exports, and "launch export"
    SpawnEmbedded { bundle: PathBuf },              // M1 fallback (stub spawns bundle loader)
    NativeMac { url: String },                      // open steam://run/<id>
    External { handler: String },                   // Linux hand-off (steamac), later krun
}

// job.rs + session.rs
pub enum JobKind {
    InstallRuntime(RuntimeId), InstallRenderer(RendererId), ImportD3dMetal { dmg: PathBuf },
    BuildTemplate(RuntimeId), ValidateCombo { runtime: RuntimeId, renderer: RendererId },
    CreatePrefix(GameId), InstallGame { game: GameId, platform: Platform }, UpdateGame(GameId),
    UninstallGame(GameId), RefreshLibrary, SteamSignIn, ProvisionSteamClient, Export(ExportSpec),
    MigratePrefix { prefix: PrefixId, to: RuntimeId }, Bench(BenchSpec), Diagnostics(DiagSpec),
}
pub enum JobState { Queued, Running { phase: String, progress: Progress }, Succeeded, Failed(ErrorInfo), Cancelled }
pub struct Progress { pub done: Bytes, pub total: Option<Bytes>, pub unit: Unit, pub rate: Option<Bytes> }
pub enum SessionState { Warming, Spawning, WaitingWindow, Running, Stopping, Exited(ExitInfo) }
pub struct ExitInfo { pub code: Option<i32>, pub signal: Option<i32>, pub class: ExitClass, pub ran: Millis }
pub enum ExitClass { Normal, EarlyCrash, NoWindow, Signature(String), UserStopped, Lost }
pub enum GameModeState { NotEligible, Identified, Paused, On }
```

---

## 5. Process and state model

### 5.1 Ownership

```
Core (wintomac-core)
 ├── JobManager ── tokio task per job, CancellationToken, watch<Snapshot>, ~10 Hz progress coalescing
 ├── SessionManager (actor) ── owns PrefixHost actors, keyed by PrefixId
 │     └── PrefixHost (actor, one per prefix = one wineserver)
 │           ├── state: Cold → Warming → Ready → Busy(n sessions) → Draining → Cold
 │           ├── EnvBuilder (the ONLY place Wine env is assembled for this prefix)
 │           ├── wineserver child (spawned by us: `wineserver -f -p<linger>`), stderr → host log
 │           ├── prefix lock (tokio Mutex): link/registry/template writes, migrations
 │           └── Sessions: game pid(s), window watch, log tail, HUD parser, Game Mode watch
 └── SteamService ── a PrefixHost specialisation for the shared Steam prefix (client lifecycle, health)
```

- **Nobody else spawns Wine.** Installers, winetricks, `reg`, validation test apps and games all go through `PrefixHost::run(…)`, which builds env from the prefix's `SyncMode` and the runtime's quirks. That is how the msync invariant (S01 Q5) and the "no DYLD loss" rule (S02 §2) hold everywhere.
- **wintomac owns the wineserver.** `PrefixHost` starts `wineserver -f -p<linger>` itself, as a child in its own process group, before the first client. This gives us its pid, its exit and its stderr. Seeing `msync: up and running.` in that stderr proves the sync mode really is active, and diagnostics show it. Linger is 3 s normally and 30 s during a speculative warm (§9.4), so an unused warm server always exits on its own.
- **Spawning** happens in `wtm-platform::spawn`, as raw `posix_spawn` (Rust's `Command` cannot set a QoS class):
  - `posix_spawnattr_set_qos_class_np(QOS_CLASS_USER_INTERACTIVE)`, so the game never inherits a background-QoS Tokio worker's class (doc 06 §7.3);
  - `POSIX_SPAWN_SETPGROUP` (own process group), and `POSIX_SPAWN_CLOEXEC_DEFAULT` so no wintomac fds leak into the game;
  - `addchdir_np(cwd)`; `envp` = the plan's complete env and nothing else (the spike's `env -i` model, S01 harness);
  - stdout+stderr → `open(log, O_WRONLY|O_APPEND|O_CREAT)`, stdin → `/dev/null`.
- **Logs are files, not pipes.** If wintomac crashes or is quit, the game keeps running and keeps logging; nothing gets SIGPIPE. The session tails the file with kqueue `EVFILT_VNODE`. A 2k-line ring buffer feeds the UI, and the HUD parser reads `metal-HUD:` lines (S02 §1).

### 5.2 Supervision and end of session

- **Exit of our direct child:** kqueue `EVFILT_PROC/NOTE_EXIT` plus `waitpid`.
- **Launchers that exit while the game runs** (bootstrappers, `-applaunch`): the session tracks the **game-class processes in the prefix**. `wtm-platform::procinfo` lists same-user processes through `sysctl KERN_PROCARGS2`, reads each one's `WINEPREFIX` env and executable path, and classifies it:
  - **system:** `wineserver`, `services.exe`, `explorer.exe`, `winedevice.exe`, `plugplay.exe`, `svchost.exe`, `rpcss.exe`, `conhost.exe`;
  - **steam:** `steam.exe`, `steamwebhelper.exe`, `steamservice.exe`, `gameoverlayui*.exe`;
  - **game:** everything else.

  Wine rewrites argv to the Windows exe name (S01 Q1), which is what makes this possible. The session ends when no game-class process remains for 2 s. This works in the shared Steam prefix, where the wineserver never exits.
- **First window:** `CGWindowListCopyWindowInfo` returns owner pid and bounds without a Screen Recording grant (titles come back empty, which we don't need; S04 winsnap). A window owned by a game-class pid flips the session to `Running`. With no window by `first_window` (default 60 s, recipe-adjustable for long splash screens), the session is classified `NoWindow`.
- **Drain (per-game prefixes):** when the last session ends, the host waits for the wineserver child to exit (linger + 5 s). If it is still up, it runs `wineserver -k`, then sweeps: any process whose `WINEPREFIX` is ours or whose executable lies under the runtime root gets SIGTERM, then SIGKILL after 2 s. This removes the 15 s exit linger (S04 §1.3) and the leaked GUI processes seen at the freeze (S02 §0).
- **Drain (Steam prefix):** sessions end by process class. The client keeps running, and SteamService stops it after 10 min with no Steamworks game.

### 5.3 Cancellation and stop

- **Jobs:** each has a `CancellationToken`. Download jobs abort the stream and keep the `.part` file (resumable). Prefix-mutating jobs check for cancellation between steps and run their compensating step (for example, restore the original link manifest).
- **Stop (user):** ask the game to quit, then escalate:
  1. **Graceful:** `wine taskkill /pid <winpid>` through the host, which sends WM_CLOSE and gives the game a chance to save.
  2. **After 5 s:** SIGTERM to the game-class pids. A game killed this way left LaunchServices in under 1 s (S04 §1.4).
  3. **After 3 s more:** `wineserver -k` (per-game prefixes only), then the sweep.

  Never send quit Apple Events; they need Automation consent (S04 §1.4).
- **App quit:** quitting wintomac **does not** stop games (no kill-on-drop). If jobs are running, `RunEvent::ExitRequested` asks first.

### 5.4 Crash handling

- **Crashes must exit, never hang:** `winedbg.exe=d` is in every env, and templates also set AeDebug `Auto=0` with an empty debugger, as belt and braces.
- **Classification:** non-zero exit or a signal, plus a stderr signature table: `Unhandled page fault`, `Unhandled exception`, `dxvk::DxvkError`, `Failed to initialize DXVK`, DXMT device-creation errors, `VK_ERROR_DEVICE_LOST`, `DXGI_ERROR_DEVICE_HUNG`, `err:sync:msync_init`, `Library not loaded`. The table is extended per renderer in `wtm-render::chain`.
- **First launch of a game** (no learned winner yet): an `EarlyCrash`, `NoWindow` or renderer signature automatically advances the fallback chain and relaunches. The UI shows a non-modal note such as "Switched to DXVK: the Metal renderer failed to start". The failure is written to the learned DB.
- **A game with a learned winner:** a crash never silently changes the renderer. wintomac shows a native alert: Relaunch / Try another renderer / Copy diagnostics.
- **wintomac itself crashes:** each host writes `prefixes/<id>/session.json` (pids, pid start times, plan hash, log path). On startup, `SessionManager::reconcile()` re-adopts live sessions (pid alive and start time matches). Log files keep working because they are files. Re-adopted sessions are "adopted", so there are no kqueue exit codes, only pid liveness.

### 5.5 System integration while games run

- **App Nap:** while any job is active, the core holds `NSProcessInfo.beginActivity(.userInitiated)` (doc 07 §5). Wine holds its own activity for the game (doc 06 §7.3).
- **Notifications** ("Download finished", "Game crashed") and a **Dock tile badge** with download progress (`NSDockTile` via objc2) come from `app/src-tauri/src/dock.rs`.

---

## 6. Runtime and renderer provisioning

### 6.1 Pins as data

`data/pins/runtimes.toml` (excerpt, real values from INVENTORY/S01):

```toml
[[runtime]]
id = "sik-11.0_1-67e29fb3"
lane = "cx"; translator = "rosetta"; version = "wine sikarugir 11.0 (revision 1)"
min_macos = "15.0"
layout = { root = "wswine.bundle", loader = "lib/wine/x86_64-unix/wine",
           ntdll = "lib/wine/x86_64-unix/ntdll.so", wineserver = "bin/wineserver" }
caps = { msync = true, macdrv_functions = true, prepend_vars = ["dxmt","dxvk","d9vk","d3dmetal","cncd"],
         winebus = ["sdl","iohid"], vk = "loader", gl_core_needs_fwd_compat = true, gstreamer = "unknown" }
quirks.env = { SikarugirAppWine11 = "1" }
quirks.dyld_fallback = ["deps:sik-deps-1/lib"]       # then /usr/lib
quirks.vk_driver_files_required = true
licence = { spdx = "LGPL-2.1-or-later", source = "unlocated (build path: Gcenx wine-private)", mirrorable = false }
  [[runtime.artifact]]
  name = "engine"
  urls = ["https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz"]
  sha256 = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e"; size = 167322744

[[deps]]
id = "sik-deps-1"          # carved from Gcenx 11.21 lib/ + Khronos MoltenVK 1.4.2; per-file sha256
from = [ { artifact = "gcenx-wine-devel-11.21", paths = ["lib/libinotify.0.dylib", "lib/libfreetype.6.dylib",
           "lib/libpng16*.dylib", "lib/libbz2*", "lib/libbrotli*", "lib/libz*", "lib/libgnutls.30.dylib",
           "lib/libnettle*", "lib/libhogweed*", "lib/libgmp*", "lib/libp11-kit*", "lib/libtasn1*",
           "lib/libunistring*", "lib/libidn2*", "lib/libintl*", "lib/libSDL2-2.0.0.dylib",
           "lib/libvulkan.1*.dylib", "lib/libMacportsLegacySupport.dylib"] },
         { artifact = "moltenvk-1.4.2", paths = ["MoltenVK/dynamic/dylib/macOS/*"] } ]
files_sha256 = "data/pins/sik-deps-1.sha256"   # generated by WP-A, checked at install
# [I] exact file list: WP-A derives it from the S01 Q1 lsof evidence (inotify, freetype+png+bz2+brotli+zlib,
#     gnutls stack, SDL2, vulkan loader, MacportsLegacySupport) and verifies with the template validation

[[runtime]]
id = "gcenx-11.21-9909b486"     # upstream lane: bisect + deps source; never default
[[runtime]]
id = "cxg-4.8.1-e8b23baf"       # CX fallback, min_macos = "26.0" (minos 26.0 binaries), mirrorable = false
```

`data/pins/renderers.toml` lists each renderer: kind, APIs, arches, tier, install mode per lane, artifact pins, licence, and the `vk_driver` it requires. Examples:
- **DXMT** (v0.80, last MIT release): `EnvPrepend dxmt` on `sik`.
- **DXVK-macOS 1.10.3:** the builtin repack via `EnvPrepend dxvk` on `sik`, and the native 20230507 set via `PrefixLink` elsewhere.
- **MoltenVK 1.4.2:** universal, Apache-2.0.
- **WineMetalGL 3.7.0:** `AddDllPath` + `PrefixLink` of `opengl32.dll` and `winemetalgl.dll`.
- **cnc-ddraw 7.1.0.0:** `PrefixLink` into `syswow64`.
- **VKD3D-Proton-MacOS 4.8 + its MoltenVK fork:** `Tier::Experimental`, `user_fetched = true`, licence AGPL + Apple MSC, never bundled.

### 6.2 Download, verify, extract (`wtm-fetch`)

- **Resumable fetch:** download to `downloads/<sha256>.part` with `Range` + `If-Range: <ETag>`, hashing while streaming, then an atomic rename to `downloads/<sha256>.<ext>`. Retries with backoff go through the `urls` list in order: upstream first, then mirrors.
- **Verify before extract, always:**
  - The size must match and the sha256 must equal the pin; there is no TOFU in the product.
  - TOFU pins from the spikes (DepotDownloader 3.4.0, SteamSetup, cnc-ddraw, DXVK-macOS 20230507) are frozen into the pin file by WP-A/F, with the evidence recorded (two independent fetches; CDN ETag).
- **Safe extraction:**
  - Stream with `tar` + `liblzma`/`zstd`/`zip`; reject absolute paths, `..`, symlinks that point outside the destination, and device files.
  - Extract into `staging/<random>/`, then `rename` into the final content-addressed directory.
  - We never run an archive's install scripts (WineMetalGL's and VKD3D-Proton's `install-*.sh` are read, never run; S02 §10).
- **Quarantine:** our own downloads never get a quarantine flag, because reqwest doesn't add one (INVENTORY). We never strip quarantine from anything we did not verify.
- **Reinstall cache:** verified archives stay in `downloads/` (LRU budget, default 3 GB, and never the last copy of a pinned runtime). Gcenx prunes old releases (doc 01 §8) and Sikarugir assets are mutable, so a reinstall must not depend on upstream still having the file.

### 6.3 Disk layout

```
~/Library/Application Support/wintomac/            # dev: wintomac-dev/ ; override: WINTOMAC_HOME
  config.toml  library.sqlite
  downloads/<sha256>.<ext>                            # verified archive cache
  runtimes/<runtime-id>/                              # immutable; NEVER moved or renamed (AOT key = path)
  deps/<deps-id>/lib/                                 # sik-deps
  renderers/<renderer-id>/{builtin,native}/{x86_64-windows,i386-windows,x86_64-unix}/
  addons/d3dmetal/<gptk-ver>-<sha8>/{redist/lib/{external,wine},License.rtf}   # user import, unmodified
  templates/<runtime-id>/t<profile_rev>/pfx/          # settled, validated, read-only by convention
  prefixes/<prefix-id>/{pfx/, wintomac-prefix.toml, session.json, snapshots/<label>/}
  library/<slug>/                                     # DRM-free installs (mapped as D: in that prefix)
  steam/{dd-home/<steamid>/ (0700), pinserver-cache/<sha2>}
  shims/<slug>.app                                    # hidden per-game launch bundles
  exports/<bundle-id>/{pfx/, logs/}                   # export state and saves (never inside the .app)
  compat/{recipes.json, recipes.json.minisig, protondb-index.json.zst, protondb-live/}
  cache/{art/, pics/}
~/Library/Logs/wintomac/{app.log, sessions/<slug>/<ts>.log, hosts/<prefix-id>.log, jobs/}
```

### 6.4 Install pipeline for a runtime (one job, visible progress)

1. Fetch and verify every artifact (engine, deps source, MoltenVK).
2. Extract to `runtimes/<id>/`, and build `deps/<deps-id>/` by copying the listed files and checking per-file sha256.
3. **Template boot:** `wineboot -i` through a `PrefixHost` on `templates/<id>/t<rev>/pfx` with the lane's env and `WINEMSYNC=1`. This one cold boot **also pre-warms Rosetta's AOT cache** for the runtime's final path (17 s cold vs 6.3 s warm on `sik`; S01 Q2).
4. **Template profile** (`wtm-prefix::profile`, recorded as `profile_rev`):
   - AeDebug off;
   - `LeftOptionIsAlt=y`, `RightOptionIsAlt=y`;
   - shell folders turned into real directories (§15);
   - `z:` removed and the runtime-path font/mono values rewritten (§15);
   - `winemenubuilder` disabled.
5. **Validation** (`ValidateCombo` jobs) on a scratch clone of the template. The shipped test apps (§17) run windowed with an off-screen, non-activating window (`--offscreen`, added by WP-H) and short frame counts, under hard timeouts:
   - `hello64`, `hello32`;
   - `d3d11tri`/`d3d11tri32` on DXMT;
   - `d3d9tri`/`d3d9tri32` on wined3d-VK;
   - `d3d12tri` on vkd3d;
   - `vktri`/`vktri32` on MoltenVK 1.4.2;
   - `gltri`/`gltri32` on WineMetalGL.

   Each `PASS <api>` key=value contract is stored in `ValidationReport`. A combo that fails is disabled for that runtime and reported.
6. Done: the runtime is ready. Adding a game is now a clone.

### 6.5 Updates, uninstall, garbage collection

- **New pins arrive with wintomac releases.** A signed pins feed is a later option.
- **Updates are never silent.** Each game stays pinned to its runtime until the user accepts "Update runtime". That runs `MigratePrefix` on a snapshot clone first, launches it, and switches only if it passes. The old runtime stays as "last known good" until nothing references it.
- **Refcounts:** prefixes, linked exports and templates reference runtimes and renderers. GC deletes unreferenced ones after 14 days, and never the newest pin.
- **Uninstall wintomac:** "Remove all data" in Settings does the following:
  - unregisters shims (`lsregister -u`);
  - deletes the Keychain item, then `~/Library/Application Support/wintomac` and `~/Library/Logs/wintomac`.

  Standalone exports keep working, because they hold APFS clones. Linked exports show a "wintomac is required" alert from their stub.

### 6.6 Mirrors and licence obligations

- **v1 (Case A, doc 01 §8):** the user's machine downloads from upstream, so we are not the distributor. Each runtime shows its licence and source link in Settings → Components.
- **Mirror URLs:** `urls` may list a wintomac mirror only for artifacts with `mirrorable = true`, meaning the corresponding source is located and mirrored beside the binary.
  - Today only the Gcenx lane qualifies; Sikarugir (source unlocated) and dappermint (no licence file) do not.
  - Nothing is pushed in this phase, so there are no live mirror URLs yet.
- **Standalone exports** embed a runtime clone on the same machine, so they are not a distribution. If the user shares one, the export carries `COPYING.LIB` and source pointers (§13).

---

## 7. Prefix lifecycle

| Event | What happens | Cost |
|---|---|---|
| Create (per-game) | `clonefile` of `templates/<rt>/t<rev>/pfx` → `prefixes/game.<slug>/pfx`; map `D:` → `library/<slug>` (or the external install path); write `wintomac-prefix.toml` | ≈0.3 s [M S01 Q6] |
| Create (Steam shared) | same template; then Steam client provisioning (§10) | clone + client bootstrap 43 s [M S03] |
| Pre-launch | host takes the prefix lock only if `reg_delta` or `links` are non-empty: apply registry delta with `wine reg import` through the running/warm server (~0.35 s), swap PrefixLink symlinks under the manifest | 0 s on the default path (sik + EnvPrepend + unchanged display settings) |
| Snapshot | `clonefile` of `pfx` → `snapshots/<label>/` before migrations, winetricks verbs, and renderer link swaps on non-sik lanes | ≈0.3 s, near-zero disk until divergence |
| Migrate runtime | snapshot → `wineboot -u` with the new runtime → re-apply profile and links → validate (`hello64` + the game's renderer test app) → commit or roll back | ~10 s |
| Repair | "Reset prefix (keep saves)": clone a fresh template, then copy back `drive_c/users/<user>` and game-declared save paths | seconds |
| Delete | refuse while a session runs; optional "keep saves" archives `drive_c/users` to `prefixes/.saves/<slug>-<date>/` | — |

**Rules.**
- **Prefixes are always win64, new WoW64.** No lane has `i386-unix` (S01 Q3).
- **Sync mode is fixed at creation:** `Msync` on CX lanes, `Server` on upstream. Changing it means "Restart prefix", and the host enforces that.
- **Migration on drift:** a prefix records `profile_rev`. When wintomac ships a newer profile, the next launch applies the delta, idempotent and recorded. Proton's `tracked_files` idea (doc 08 §2.10) becomes our profile delta plus the template.
- **Shared Steam prefix and per-game display settings:** RetinaMode and the modifier keys are prefix-global but read per process (S04 §2.1). So the pre-launch `reg_delta` sets them for each game launch. A Steam client that is already running keeps the values it read at start, which is harmless.

---

## 8. Backend auto-selection

### 8.1 Default chains (native-first, from the verified S02 §13 matrix)

| API (from PE scan) | 1st (default path) | Then | Then | Experimental (opt-in) | Never |
|---|---|---|---|---|---|
| **D3D12 x64** | **D3DMetal** (if imported; `EnvPrepend d3dmetal` + `CX_APPLEGPTK_LIBD3DSHARED_PATH`, `WINEESYNC=1`) | **engine DX11 switch** (`-dx11` UE4/5, `-force-d3d11` Unity) → DXMT | Wine **vkd3d** → MoltenVK 1.4.2 (FL 11_0, SM 6.0, real adapter name on `sik`) | VKD3D-Proton 4.8 whole package on the MoltenVK fork (FL 12_1, SM 6.7) | VKD3D-Proton with Wine's dxgi (crash) |
| **D3D12 x86** | Wine vkd3d → MoltenVK 1.4.2 | engine DX11 switch → DXMT | — | — | D3DMetal (x64-only) |
| **D3D11/10 x64** | **DXMT v0.80** (`WINEDLLPATH_DXMT`, FL 11_1) | D3DMetal x64 (D3D11 only; its d3d10 is a stub) | DXVK-macOS 1.10.3 → MoltenVK 1.4.2 | DXVK 3.1.1 on the MoltenVK fork | wined3d (FL 9_3) |
| **D3D11/10 x86** | **DXMT v0.80** (32-bit verified) | DXVK-macOS 1.10.3 (Gcenx x32 set) → MoltenVK 1.4.2 | — | DXVK 3.1.1 on the fork | wined3d; dappermint's bundled x32 DXVK |
| **D3D9 / 9Ex** (x64, x86, fixed-function) | **wined3d-Vulkan** (`WINE_D3D_CONFIG=renderer=vulkan`) → MoltenVK 1.4.2 | wined3d-GL (Wine default) | — | DXVK-macOS d9vk or DXVK 3.1.1 d3d9 on the fork | d9vk on stock MoltenVK |
| **D3D8 / ≤7 3D** | wined3d-Vulkan [I: D3D8 untested on VK] | wined3d-GL | — | — | — |
| **DirectDraw 2D** | cnc-ddraw 7.1.0.0 (`PrefixLink ddraw=n,b`) | wined3d-GL | — | — | — |
| **OpenGL (any version)** | **WineMetalGL 3.7.0** (GL 4.6, Metal-paced, HUD works) | Apple GL via winemac (≤4.1; legacy only on `sik`) | — | — | Apple GL > 4.1 |
| **Vulkan** | winevulkan → **MoltenVK 1.4.2** | — | — | MoltenVK fork 1.4.3 (GS emulation) | KosmicKrisp under x86_64 Wine (arm64-only dylib) |

**Native-first choices, explained:**
- **D3D12 without D3DMetal goes to DX11+DXMT before vkd3d when the engine has a switch.** DXMT is a direct Metal path, while vkd3d goes through a Vulkan translation layer over Metal. This is [I] until the Ghostrunner demo (UE4, 1249200) is benchmarked both ways in M5. The gate in §17.5 decides, and the result lands in the engine profile.
- **D3D9 uses wined3d-Vulkan, not wined3d-GL.** It reports the real adapter and has proper vsync (HUD p99 = one refresh), against irregular GL pacing and a fake "GeForce 6800" (S02 §9).
- **All GL goes to WineMetalGL,** even for GL ≤ 4.1 titles that Apple GL could run. Apple GL averaged 9–13 ms with a 17–24 ms p99 at vsync, while WineMetalGL held 8.33 ms (S02 §2, §10). It is LGPL-3.0 and bundleable.

### 8.2 Algorithm (`wtm-compat::resolve` + `wtm-render::chain` + `wtm-launch::planner`)

1. **Pick the build:** Mac native > Windows > Linux (DECISIONS). A Mac-native build becomes `LaunchModel::NativeMac` and stops here.
2. **PE scan** (`goblin`, background job after install, cached by exe sha256):
   - imports **and** delay-imports of the exe and sibling DLLs, plus `.rdata` strings naming D3D/GL/Vulkan DLLs;
   - side files: `D3D12/D3D12Core.dll`, `UnityPlayer.dll`, `*-Win64-Shipping.exe`, `nvngx_dlss.dll`, `steam_api*.dll`, and the SteamStub `.bind` section;
   - PE `Machine`;
   - anti-cheat markers (EAC/BattlEye files, kernel drivers), which flag the game **before** download wherever the depot file list allows it (doc 08 §3 #3).

   The output is an `ApiSet` (one game can list several, such as Unity's D3D11/Vulkan/GL) plus the `engine`.
3. **Candidate chain** = the table row for the primary API, filtered by:
   - lane caps (`macdrv_functions`, prepend vars, `vk`);
   - arch;
   - installed or imported components (D3DMetal present?);
   - the `Tier::Experimental` opt-in;
   - `min_macos`;
   - the template's `ValidationReport` (a combo that failed is skipped).
4. **Precedence:** user override > recipe (+ variant) > learned winner > engine profile > default table. Every value carries its `Layer`, and the UI shows "why" (§14).
5. **Plan:** the selected `RendererChoice` + `fallbacks` + `signatures` + `watchdog` go into the `LaunchPlan`. On `sik` the default path needs **no prefix mutation**, only env.
6. **Self-healing** (§5.4): `EarlyCrash` / `NoWindow` / a signature on a first launch → next choice, then relaunch. A session counts as **success** once it has a window and has stayed alive 120 s, or the user stops it normally after 30 s.
   - The learned key is `(game, exe sha256, runtime id, renderer id, vk driver id, recipe hash)`.
   - Any part changing means re-learning from the recipe's order, not from scratch.
7. **CPU fallbacks in the same loop:** an illegal-instruction crash (`EXCEPTION_ILLEGAL_INSTRUCTION` signature) retries once with `ROSETTA_ADVERTISE_AVX=1` and records it (doc 06 §7.2).

---

## 9. The launch path (where "native feel" is won)

### 9.1 Per-game shim bundle (`wtm-launch::shim`, using `wtm-platform::bundle`)

```
~/Library/Application Support/wintomac/shims/<slug>.app/Contents/
  Info.plist     CFBundleIdentifier = io.github.dsgallups.wintomac.lib.<slug>
                 CFBundleName/DisplayName = <title>; CFBundleExecutable = <slug>
                 LSApplicationCategoryType = public.app-category.games (or a subcategory)
                 LSSupportsGameMode = true; GCSupportsGameMode = true (macOS 15)
                 NSHighResolutionCapable = true; GCSupportsControllerUserInteraction = true
                 NSMicrophoneUsageDescription = "<title> may use the microphone for voice chat."
                 LSMinimumSystemVersion = 15.0; CFBundleIconFile = AppIcon
  MacOS/<slug>   clonefile of <runtime>/lib/wine/x86_64-unix/wine      (the loader IS the executable)
  MacOS/ntdll.so symlink → <runtime>/lib/wine/x86_64-unix/ntdll.so     (how the loader finds the runtime)
  Resources/AppIcon.icns                                                (§13.3 icon pipeline)
```

- **Signing and registration:** sign ad hoc inside-out, then `lsregister -f`. Registration is needed so the first direct spawn is identified (S04 §1.4). Then pre-warm: one `cmd /c exit` through the shim in the game's prefix, which absorbs any AOT cost for the new loader path at install time, not at Play.
- **Bundle IDs:** `…wintomac.lib.<slug>` for library shims and `…wintomac.game.<slug>` for exports (doc 06 §10.3), so the two never collide in LaunchServices.
- **Stable identity is a feature.** The bundle ID keys the Dock, TCC grants and (very likely) the Metal shader cache in `DARWIN_USER_CACHE_DIR` [I: verify in WP-D]. So the shim is regenerated **only** when the loader bytes change (a runtime pin change). Ad-hoc TCC grants follow the cdhash, so needless re-signing would re-prompt for the microphone [I].
- **The shim is per (game, runtime).** A game in the shared Steam prefix gets its own shim pointing at the Steam prefix's runtime. The shim's `ntdll.so` must match that wineserver's build.
- **Login relaunch:** if macOS restores a shim at login ("reopen windows"), the loader starts without args, prints usage and exits [I]. That is harmless, so shims need no guard. Exports do need one (§13).

### 9.2 Environment (`wtm-launch::env`): built from nothing, every time

```text
HOME USER LOGNAME TMPDIR            from the user session
LANG / LC_ALL                       user locale mapped to a UTF-8 locale (en_US.UTF-8 fallback)
PATH                                <runtime>/bin:/usr/bin:/bin:/usr/sbin:/sbin
WINEPREFIX                          prefixes/<id>/pfx
WINEDEBUG                           -all          (diagnostics mode: err+all,fixme-all)
WINEDLLOVERRIDES                    winemenubuilder.exe=d;winedbg.exe=d;<renderer>;<recipe>
WINEMSYNC=1                         Msync prefixes (server and every client)
WINEESYNC=1                         only when D3DMetal is the renderer (it checks for esync)
SikarugirAppWine11=1                sik quirk
DYLD_FALLBACK_LIBRARY_PATH          <deps>/lib[:<d3dmetal>/redist/lib/external]:/usr/lib   (sik)
VK_DRIVER_FILES                     renderers/moltenvk-1.4.2-…/MoltenVK_icd.json          (every Loader lane)
WINEDLLPATH_DXMT | _DXVK | _D9VK | _D3DMETAL | _CNCD     renderer dir (sik EnvPrepend)
WINEDLLPATH                         add-only dirs (winemetalgl)
WINE_D3D_CONFIG=renderer=vulkan     wined3d-VK
DXMT_* / DXVK_* / D3DM_*            frame cap, MetalFX, config file path (recipe/user)
MTL_HUD_ENABLED, MTL_HUD_LOG_ENABLED, MTL_HUD_ELEMENTS   only when the overlay is on, or in bench mode
SteamAppId / SteamGameId            Steam titles
ROSETTA_ADVERTISE_AVX=1             recipe or learned
```

### 9.3 Display, pacing, input, controllers: defaults and knobs

| Area | Default | Per-game knob | Mechanism |
|---|---|---|---|
| Fullscreen | Wine's level-raised borderless window (layer 27): gets FullScreenGrant and Game Mode like a Space [M S04 §1.2, §3.3] | "Capture display" (experimental) | `CaptureDisplaysForFullscreen` (untested; M5 spike) |
| Retina | off (desktop in points: 1728x1117 on the built-in panel) | "Sharp (Retina)" | `RetinaMode=y` + `LogPixels=192` in `reg_delta` [M S04 §2.1] |
| Upscaling | off | "MetalFX upscale" (DXMT), "DLSS → MetalFX" (D3DMetal, macOS 26+) | `DXMT_METALFX_SPATIAL_SWAPCHAIN=1` + `d3d11.metalSpatialUpscaleFactor`; `D3DM_ENABLE_METALFX=1` |
| Frame cap | none; vsync paces at the display's real rate (120 ProMotion / 165 external) [M S04 §3.1] | cap = divisor of the refresh rate (e.g. 40/60 on 120 Hz) | DXMT `d3d11.preferredMaxFrameRate`, DXVK `dxgi.maxFrameRate`, `D3DM_MAX_FPS` |
| Modifier keys | Option → Alt **on** (both sides); Command untouched (Cmd-Q/H/Tab keep working) | "Command acts as Ctrl" | `Left/RightOptionIsAlt`, `Left/RightCommandIsCtrl` |
| Mouse | Wine confinement clipping (default) | — | first-run tip: turn off pointer acceleration; `GCMouse` raw input is an M6 Wine patch |
| Controllers | SDL2 + IOHID winebus (`sik`), Steam Input off in the Wine client | per-device "Use raw HID" (DualSense extras) | `HKLM\…\WineBus` `Enable SDL`, `Map Controllers`; per-device `Hidraw` |
| Sync | msync | "Compatibility sync" (server) = restart prefix | prefix property |
| HUD | off | "Performance overlay" | `MTL_HUD_*` (also writes per-frame stats to the log) |

### 9.4 Fast launch

1. **Speculative warm.** When a game's detail page is visible, the host starts that prefix's wineserver with `-p30` and the exact env. Play then costs ~0.35 s to process start instead of ~1.4 s (S01 Q2). An unused server exits by itself after 30 s.
2. **Clone, not boot,** for new prefixes (T1).
3. **No pre-launch Wine round trips on the default path:** the registry delta and links are empty when nothing changed (tracked by `applied_reg` hash and link manifest).
4. **Steam titles:** SteamService starts the client in the background when the user opens a Steamworks game's page or starts an install. The client starts `-silent` once the first login has happened.
5. **Shader caches** are per bundle ID and per renderer build (DXVK `DXVK_STATE_CACHE_PATH` → `prefixes/<id>/cache/dxvk`; D3DMetal/DXMT/Metal system caches via the stable shim ID). The UI shows "first launch may stutter while shaders compile" until a session has run 120 s.

### 9.5 Activation and Game Mode

- **Handing focus to the game.** Right after the shim's first window appears, wintomac (which was frontmost when the user clicked Play) calls `NSApp.yieldActivation(to: NSRunningApplication(pid))`, and the game's app is then activated. This is macOS 14+ cooperative activation [I: API semantics to verify in WP-D; S04 §1.5 activated via `open -b`]. It fixes "game renders behind the frontmost app, Game Mode paused" (S04 §1.3).
- **Game Mode state in the UI** ("on / paused: not frontmost or not fullscreen / not eligible") comes from the `com.apple.system.game_mode_status_changed` notify key, combined with whether the game pid owns the frontmost fullscreen window. It doubles as a diagnostic.
- **The ~0.3 s hitch when Game Mode engages** (S04 §3.3) is accepted and documented. M5 measures whether pre-activating before the first frame removes it.

---

## 10. Steam flow end to end

```
[1 QR]  wintomac Sign in ─► IAuthenticationService (keyless, platform_type=1) ─► refresh token → Keychain
           │                                                    (SteamID = JWT sub; device name "wintomac on <Mac>")
           ├─► Library: IPlayerService/GetOwnedGames (access token) ─fallback─► CM Player.GetOwnedGames (steam-vent)
           │            + IStoreBrowseService/GetItems (platforms, Deck, hashed art) → library.sqlite, cache/art
           ├─► Classify per app: mac → native Steam │ windows → Wine │ linux-only → §11 │ none → hidden
           ├─► Install (Windows): depot file list ─► steam_api*.dll present? ─yes─► install into Steam prefix steamapps
           │                                                              └─no──► install into library/<slug> (per-game prefix)
           │      downloader: steamroom-client w/ Keychain token (target) │ DepotDownloader (seeded or own QR) │ Wine client
           │      acf writer (installdir/buildid from PICS) for Steam-prefix installs
           └─► Play: DRM-free → per-game prefix, shim, no Steam at all
                    Steamworks → SteamService ensures client running & logged in ─► shim in Steam prefix (SteamAppId)
[+1 Valve UI login, first Steamworks launch only]  Windows Steam client (pinned build) shows Valve's own window once; then -silent
```

### 10.1 Sign-in (`wtm-steam::auth`, our ~150-line reqwest module, S03 Q3)

- **Flow:** `BeginAuthSessionViaQR` (`device_friendly_name`, `platform_type=1`), then render `challenge_url` as a QR code in the Tauri UI. Poll `PollAuthSessionStatus` every `interval`, re-rendering on `new_challenge_url`. The poll returns `refresh_token` and `account_name`. `GenerateAccessTokenForApp` mints access tokens when needed.
- **Storage:** Keychain generic password, service `io.github.dsgallups.wintomac.steam`, account = SteamID.
- **No password field anywhere in wintomac.**
- **Sign out:** deletes the Keychain item and `steam/dd-home/<steamid>`, and tells the user how to revoke the device in Steam Mobile → Authorized devices.

### 10.2 Library

- **Owned games:** `GetOwnedGames(include_appinfo, include_played_free_games)` with the access token. Its error page is HTML, so handle both HTML and JSON (S03 Q3). The fallback is CM `Player.GetOwnedGames` via `steam-vent` `Connection::access` with the same refresh token. Which one works on a private profile is checked in the attended session (S03 Q5-C).
- **Enrichment:** `GetItems` in batches of 50; art comes from hashed URLs and is cached under `cache/art` and served through `wtm://art/…` (doc 07 §4).
- **Native Steam data:** if native macOS Steam is installed, read `libraryfolders.vdf` and `appmanifest_*.acf` read-only, to mark Mac-native titles already installed (S03 Q4). Never open `config.vdf`, `local.vdf`, `localconfig.vdf` or `userdata/`.

### 10.3 Download (fewest scans first)

| Track | Scans | Status | Notes |
|---|---|---|---|
| **A. `steamroom-client` in-process** (`with_refresh_token`, MIT/Apache) | 0 extra | target; verify in WP-F attended step | depot keys, manifests, CDN, delta patching, cancel/resume as a core Job |
| **B. DepotDownloader 3.4.0 seeded from our token** | 0 extra | candidate [I] | before each run, write a per-run `account.config` (`LoginTokens[account_name] = <refresh token>`) into the 0700 `dd-home/<steamid>`, run with `HOME=<that dir> -username <acct> -remember-password`, and wipe it after; needs proof that DD accepts a token minted for our session; the file is unencrypted on disk during the run |
| **C. DepotDownloader `-qr`** | +1 (DD's own QR) | works (S03 Q2, flags verified) | DD keeps its token in `dd-home`; "Access token was rejected" → re-scan |
| **D. Wine Steam client** `steam://install/<id>` | 0 extra (after its login) | fallback | progress via acf polling; only for titles needing install scripts |

- **The downloader seam is a trait** (`wtm-steam::download::Downloader`), so A/B/C/D are swappable per title.
- **acf writer:** writes `appmanifest_<id>.acf`, getting `installdir`/`buildid` from PICS (steamroom/steam-vent with our token, or the Wine client's `appinfo.vdf`) and depots/manifests from the download. It then removes `.DepotDownloader/`. Adoption is verified in the attended session (S03 Q5-B).
- **Install location:** a manifest-only pass gives the file list before content is downloaded. If `steam_api.dll`/`steam_api64.dll` is present, the game goes into the Steam prefix's `steamapps/common/<installdir>`; otherwise it goes into `library/<slug>`. If a game installed in the library later turns out to need Steam (a SteamStub `.bind` section found after download), it is moved by a same-volume rename and given an acf.
- **Updates:** compare the PICS `buildid` with the installed one, show "Update" in the UI, and update with the same downloader (delta).

### 10.4 The Windows Steam client (SteamService)

- **Provisioning** (`ProvisionSteamClient` job, S03 Q1 recipe):
  1. Clone the CX template into `prefixes/steam.<steamid>`.
  2. Run `SteamSetup.exe /S` (pin `7d365453…12bcb`, TOFU + CDN ETag).
  3. Start the first `steam.exe` with `-overridepackageurl http://127.0.0.1:<port>/`, served by `wtm-steam::client::pinserver`, an in-process HTTP/1.1 server. It serves `data/steam/client/<build>.vdf` and proxies or pre-fetches packages from `client-update.steamstatic.com`, each verified against the manifest's `sha2`.
  4. Write `steam.cfg` (`BootStrapperInhibitAll=enable`, `BootStrapperForceSelfUpdate=disable`).
- **Launch profile:** `LC_ALL=en_US.UTF-8`, `-cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox`, plus `-silent` after the first login. Never `-cef-enable-debugging` in the product: it opens an unauthenticated DevTools port.
- **First login:** the first time a Steamworks game is played, the Valve window is shown (700×440, QR included) and wintomac's UI says "Sign in to Steam in the window that just opened; this happens once". We never touch that window.
- **Health** comes from files, not screenshots:
  - `bootstrap_log.txt`, `webhelper.txt` (`'Sign in to': WasHidden 0`), `steamui_login.txt` and `connection_log.txt`;
  - `HKCU\Software\Valve\Steam\ActiveProcess` (`pid`, `ActiveUser ≠ 0`), polled through the host with `wine reg query` and backoff.
- **Lifecycle:** started on demand (§9.4), stopped after 10 min with no Steamworks game. It runs in the same `Msync` prefix as every Steamworks game (one wineserver, one sync mode; S01 Q5).
- **Steam Input off:** the mechanism (client option vs config key) is chosen in WP-F's attended session. Default off avoids double controller input (doc 06 §5).

### 10.5 Launch (Steamworks)

- **Order:** wait for `ActiveUser ≠ 0` (timeout 60 s, then show the Valve window), then spawn the game's shim directly in the Steam prefix.
- **Spawn details:** `SteamAppId`/`SteamGameId`, cwd = install dir, exe from PICS `config/launch` (oslist windows) or the recipe.
- **Renderer overlays stay off the client:** Sikarugir's ntdll already skips `WINEDLLPATH_D3DMETAL/D9VK/DXVK` for `steamwebhelper.exe` and other launcher helpers (S01 Q4), so env-selected overlays never reach Steam's CEF.
- **Fallback** for launcher-heavy titles (recipe): `steam.exe -applaunch <id>`. The session is then detected by process class (§5.2). Game Mode identity is lost in this mode, because the game is Steam's child, not our shim. The UI says so.

### 10.6 Uninstall

Stop the client, delete `common/<installdir>` and the acf (Steam prefix) or `library/<slug>` (per-game), and offer to delete the prefix with "keep saves".

---

## 11. Linux-only games

- **Selection order:** Mac native → Windows → Linux. Linux is used only when it is the sole build (about 15–20 Steam titles, ≈0% of playtime; doc 04 §1).
- **v1:** classify and label "Linux-only: not supported yet". If steamac is installed (detected by bundle ID), offer "Open in steamac" (`LaunchModel::External { handler: "steamac" }`). No VM code ships in v1.
- **Seam:** `trait LinuxRunner { fn available(&self) -> bool; async fn install(…); fn plan(…) -> LaunchPlan }`, with `SteamacHandoff` (v1) and `KrunVm` (M7) implementations behind it. The download path already supports `Platform::Linux` (DepotDownloader `-os linux`, steamroom depot filters), so M7 only adds the runner.
- **M7 shape** (doc 04 §Recommendations): a separate `wintomac-vm` helper process (hypervisor entitlement) built on libkrun `stable-1.19.x` and steamac's patch set; Venus → MoltenVK/KosmicKrisp (arm64, so it fits the VM's native-arm64 host side); the guest presents into a `CAMetalLayer` in a wintomac game window, so the same shim/Game Mode identity model applies.

---

## 12. Compat DB and recipe engine

- **Schema:** doc 05 §3 TOML is canonical (CC0), at `recipes/steam/<appid>.toml`, `recipes/other/<slug>.toml` and `recipes/engines/<engine>.toml`.
- **Additions from the spikes:**
  - `[graphics] vk_driver` (`moltenvk` | `moltenvk-fork` | `kosmickrisp`);
  - `[graphics] api_switch` (engine args per API);
  - `vendor_override` (adapter identity varies by backend; S02 §13.7);
  - `[watchdog] first_window_s`;
  - `[runtime] steam_launch = "direct" | "applaunch"`.
- **Engine profiles** (Unity, UE4, UE5, Source, Godot, GameMaker, RPG Maker) map APIs to command-line switches and detection rules. They are the second layer.
- **Compiler:** `tools/recipes-compile` validates every file against the schema, refuses non-allowlisted winetricks verbs, and emits `compat/recipes.json`. It is signed with minisign (Ed25519; the public key is embedded in the app). The app bundles a snapshot. A later signed feed can update it, and no update is ever executable.
- **Resolver** (`wtm-compat::layer`): global → engine → recipe → matching `[[variant]]` (`when` on backend, lane, macOS, arch) → learned → user. Every field is `Resolved<T>` with its layer. Conflicts resolve by layer order, and the UI shows the winner and the shadowed values.
- **Learned results** live in a `learned` table in `library.sqlite`, keyed as in §8.2, with outcome counts, last success, time-to-window and median HUD frame time when available. A renderer that wins three times becomes the plan's first step. This "learned" layer sits below recipes and users and above defaults.
- **ProtonDB:**
  - **Bundled index:** `tools/protondb-index` builds the monthly ODbL `protondb-index.json.zst` from `bdefore/protondb-data`. It is a separate attributed file, never merged into recipes.
  - **Live summaries:** fetched only from Rust (CORS blocks the webview), with an ETag cache and at most 1 req/s.
  - **UI labelling:** shown as "Linux/Proton hint", visually secondary to our macOS rating and `[[tested]]` data.
- **umu-protonfixes import:** `tools/protonfixes-import` uses an AST converter, never executes Python, keeps the BSD-2 notice in `[sources]`, and starts every imported recipe as `rating = "untested"`.
- **winetricks:** a pinned winetricks with an allowlist of macOS-tested verbs, each with pinned payload sha256s. Verbs run through `PrefixHost::run` on a snapshot, so failures roll back.
- **Known-issue flags** (doc 05 vocabulary) drive UI badges and pre-download warnings: `anticheat-kernel` blocks with an explanation; `needs-avx` pre-sets AVX advertising.

---

## 13. `.app` export

### 13.1 Modes

| | **Standalone** (default for DRM-free) | **Linked** (default for Steamworks) |
|---|---|---|
| Executable | `wintomac-stub` (std-only, ~320 KB) | same |
| Runtime | `Contents/Resources/wine/` = `clonefile` of `runtimes/<id>` (≈0 bytes allocated on the same volume) + `Contents/Resources/deps/` + renderer overlays it needs | wintomac's shared runtime, referenced by absolute path (`launch.toml` + the loader's `ntdll.so` symlink) |
| Loader | `Contents/MacOS/wine` clone of the loader, relative `ntdll.so` symlink into `Resources/wine` (proved by NF-Standalone, S04 §1.4) | `Contents/MacOS/wine` clone + absolute `ntdll.so` symlink into the shared runtime |
| Prefix and saves | `~/Library/Application Support/wintomac/exports/<bundle-id>/pfx`, seeded from the library prefix by clone, plus the 10–16 runtime-path registry rewrites (S01 Q6) | the library/Steam prefix itself (shares saves with wintomac) |
| D3DMetal | excluded (licence); the export's plan falls back to DXMT/vkd3d unless the user opts to reference their imported copy (marks the export "requires local GPTK") | references the user's import |
| Needs wintomac | no | yes (stub shows "Open wintomac" alert if the runtime path is missing) |
| Steam | n/a | needs the Steam prefix client running; the stub asks wintomac via `wintomac://ensure-steam` deep link (Phase 2) or starts the client itself through the shared runtime |

- **The user can override the mode per export** (DECISIONS). The export dialog explains what each mode means.
- **Game files:** standalone exports reference the library install by default. "Include game files" clones them into `Contents/Resources/game` (APFS clone, so near-zero cost on the same volume) for fully self-contained bundles. That is available for DRM-free games only.

### 13.2 Stub contract (`wintomac-stub`, M1 launch model)

1. Read `Contents/Resources/launch.toml` (the `${BUNDLE}`/`${HOME}` expansion verified in S05 §7).
2. **Login-relaunch guard:** if the parent is launchd, system uptime is under 90 s and `launch.toml` says `guard_login_relaunch = true`, exit 0 without launching (S04 §1.6).
3. **First run at a new path:** if `exports/<id>/aot-path` ≠ the current bundle path, this launch pays the AOT cost (+8–14 s; S01 Q2). The stub writes the path afterwards. wintomac's export job runs this "prepare" pass itself, so the first user launch is warm unless the user moves the app.
4. **Wait for Game Mode identification:** poll the global Game Mode notify key, bounded to 1.5 s, then wait 50 ms (S04 §1.3). If the key is already non-zero (another game is running), skip the wait. If the recipe says `export_launch = "spawn"`, use the spawn-embedded fallback instead.
5. `exec` the embedded loader with the env from `launch.toml`. stdout/stderr go to `exports/<id>/logs/<ts>.log`.
6. **On exit**, the stub does nothing more, because the process is gone after `exec`. Hygiene for exports therefore relies on Wine's default 3 s linger, and the next stub start runs `wineserver -k` for its prefix if it finds a stale server.

### 13.3 Export job steps

1. Assemble in `exports/.staging/<id>.app`: Info.plist (doc 06 §10.3 keys, `…game.<slug>`), stub, loader clone, `ntdll.so` link, runtime/deps/overlay clones (standalone), `launch.toml`, icon, and `Resources/COPYING.LIB` + `SOURCES.md` (runtime and renderer source pointers).
2. **Icon pipeline:** PE `RT_GROUP_ICON` (pelite/goblin) → largest entry → composite onto our Tahoe squircle template (824/1024 body) → `.iconset` → `iconutil -c icns`. Fallback: the Steam library capsule, then a generic icon.
3. Sign ad hoc inside-out (`codesign --force -s -` on each Mach-O, then the bundle), then `codesign --verify --strict`.
4. Atomic move to the user-chosen destination (default `~/Applications/wintomac Games/`).
5. `lsregister -f`, then the prepare pass (step 3 of the stub contract) from the final path.
6. **Re-export** writes a new bundle and swaps it in. We never write into an existing signed bundle: that breaks the seal (doc 06 §10.2) and may trigger App Management prompts.

---

## 14. Tauri UI and IPC contract

### 14.1 Mac-native UX rules

- **Window and chrome:** one main window with `titleBarStyle: "Overlay"` and traffic lights inset, plus a sidebar. Use `windowEffects: ["sidebar"]` vibrancy on 15+ and Liquid Glass styling only when the runtime check says macOS 26+.
- **Typography and colour:** the system font stack (`-apple-system`) and the system accent colour. Follow light/dark and Reduce Motion.
- **Menus and keys:** a native menu bar (`app/src-tauri/src/menu.rs`): wintomac ▸ Settings… (⌘,), File ▸ Add Game… (⌘O), Run Installer…, Library ▸ Refresh (⌘R), Find (⌘F), Window, Help ▸ Copy Diagnostics. Return = Play, Space = details, ⌘. = Stop.
- **Feedback:** Dock badge for download progress, native notifications, and native alerts (tauri dialog plugin) for destructive or crash prompts.
- **Hidden plumbing:** no Wine vocabulary on primary surfaces. Words like "prefix", "wineserver" and "DLL override" appear only under Advanced.

### 14.2 Screens

| Screen | Contents |
|---|---|
| **Onboarding** (first run) | what wintomac does → "Get the graphics stack" (one job: Sikarugir + sik-deps + DXMT + DXVK-macOS + MoltenVK 1.4.2 + WineMetalGL; about 490 MB download incl. the Gcenx archive used to build deps; licences listed) → template build + validation progress ("Checking graphics…") → optional Steam sign-in → optional D3DMetal import |
| **Library** | grid/list with art (TanStack Virtual), filters: Installed, Plays well, Steam, Needs Steam client, Mac native, Linux-only; search; per-tile state chip |
| **Game detail** | hero art; **Play button state machine**: `Get` → `Installing 42%` → `Preparing…` (prefix/components) → `Play` → `Starting…` (until first window) → `Running` (Stop) → `Play`; renderer chip ("Metal: DXMT"); compat card (our rating, `[[tested]]` rows, ProtonDB hint, flags); Game Mode chip while running; last session frame stats if the HUD was on |
| **Game settings** | Display (Sharp/Retina, MetalFX, frame cap, overlay), Input (Command as Ctrl), Graphics (renderer chain with drag-to-reorder, "why" provenance popovers), Compatibility (runtime pin, sync, AVX, args, env: Advanced), Export… |
| **Downloads and jobs** | queue, pause/cancel, rates; survives webview reload (state in Rust) |
| **Steam account** | QR sign-in panel (rotating code), signed-in identity, "Steam client: stopped/starting/needs sign-in/ready", sign out with revoke instructions |
| **Components** | runtimes, renderers, MoltenVK builds, validation report per combo, licences/sources, experimental tier toggle, **D3DMetal import wizard** (detect `Evaluation_environment_for_Windows_games_*.dmg` in `~/Downloads`, mount read-only with `-nobrowse`, verify `anchor apple`, copy `redist` + `License.rtf`; S02 §11) |
| **Controllers** | pads seen by macOS (`GCController` via objc2) next to pads seen by Wine (runs `inputtest.exe` in a scratch prefix): buttons, sticks, rumble test; flags duplicates (SDL+IOHID or Steam Input) |
| **Diagnostics** | sessions list, live log tail, exit classification, env/provenance, frame-time chart (from HUD log), "Copy diagnostics bundle" |
| **Export sheet** | mode (standalone/linked), include game files, destination, D3DMetal note, size estimate, progress |
| **Settings** | library location, Steam client idle timeout, speculative warm on/off, data removal |

### 14.3 IPC contract (`wintomac-core/src/ipc.rs`, exported by tauri-specta =2.0.0-rc.26)

Every command is `async` and returns `Result<T, IpcError { kind, message }>`. There is one long-lived event channel, re-subscribable, with snapshot-on-subscribe (doc 07 §4, verified at ~90k events/s in S05 §3).

```rust
// subscription
subscribe(on_event: Channel<CoreEvent>) -> Snapshot                  // jobs, sessions, steam, components
// library
library_list(filter: LibraryFilter) -> Vec<GameSummary>
game_get(id: GameId) -> GameDetail
game_add_local(path: String) -> GameId
game_run_installer(path: String, target: Option<GameId>) -> JobId
game_install(id: GameId, platform: Option<Platform>) -> JobId
game_update(id: GameId) -> JobId
game_uninstall(id: GameId, keep_saves: bool) -> JobId
// play
game_warm(id: GameId) -> ()                                          // speculative wineserver warm (§9.4)
game_play(id: GameId, opts: PlayOpts) -> SessionId                   // opts: renderer override once, diagnostics
session_stop(id: SessionId, mode: StopMode) -> ()                    // Graceful | Force
session_log_tail(id: SessionId, on_line: Channel<LogLine>) -> ()
// settings with provenance
game_settings_get(id: GameId) -> SettingsView                        // each field: value, layer, shadowed[]
game_settings_set(id: GameId, patch: UserPatch) -> SettingsView
// steam
steam_signin_begin() -> QrChallenge                                  // rotations arrive as CoreEvent::Steam
steam_signin_cancel() -> ()
steam_signout() -> ()
steam_status() -> SteamStatus
steam_client_show() -> ()                                            // bring Valve's window forward (first login)
// components
components_list() -> Components
component_install(id: String) -> JobId
component_remove(id: String) -> ()
experimental_set(enabled: bool) -> ()
d3dmetal_detect() -> Option<DmgCandidate>
d3dmetal_import(dmg: String) -> JobId
// export
export_preview(id: GameId, opts: ExportOpts) -> ExportPreview
export_create(id: GameId, opts: ExportOpts) -> JobId
// controllers, diagnostics, jobs, app
controllers_list() -> Vec<Pad>
controllers_test(on_event: Channel<InputEvent>) -> SessionId
diagnostics_bundle(scope: DiagScope) -> String                      // path of the zip (revealed via opener)
job_cancel(id: JobId) -> ()
settings_get() -> AppSettings
settings_set(patch: AppSettingsPatch) -> AppSettings
app_info() -> AppInfo

enum CoreEvent {
  Job(JobEvent),             // Started | Progress{phase, done, total, rate} | Finished | Failed{err} | Cancelled
  Session(SessionEvent),     // State{state} | GameMode{state} | Frame{p50_ms_x100, p99_ms_x100} | Note{text}
  Library(LibraryEvent),     // Changed{ids} | ArtReady{id}
  Steam(SteamEvent),         // QrRotated{url} | SignedIn{persona} | Client{state} | NeedsClientLogin
  Component(ComponentEvent), // Installed | Validated{report} | Removed
  Notice(Notice),            // non-modal toasts (renderer switched, update available)
}
```

- **Art** is served by a custom async URI scheme `wtm://art/<game>/<kind>` (`app/src-tauri/src/art_scheme.rs`). The frontend gets no fs, shell or http plugin.
- **Parallel UI work:** `wintomac-core::FakeCore` implements the `CoreApi` trait with scripted data, so `app/` (WP-G) is built and tested in parallel with the real core. `Core` replaces it at M2.

---

## 15. Security model

| Surface | Threat / annoyance | Decision |
|---|---|---|
| **Wine's `Z:` → `/`** | any Windows program can browse the whole disk; scans trigger TCC prompts attributed to the game | templates drop `dosdevices/z:`; game installs are mapped as `D:` (library) or a dedicated letter for external paths; the installer flow maps the installer's folder as `I:` for that job only; the 10–16 registry values naming `Z:\…runtime…` are rewritten to the runtime's Windows-side copies or removed (fonts still load from the data dir; S01 Q6) [I: verify with WP-C tests]. **This is a privacy/accident boundary, not a security boundary**: Wine is not a sandbox, Windows code can call into the unix side. The UI says so for "Run installer from file" |
| **Shell folders** → `~/Documents`, `~/Desktop`, `~/Downloads` symlinks (S01 Q6) | TCC prompts for Documents/Desktop/Downloads; games writing into the user's real folders | templates use real directories inside the prefix; opt-in "Keep saves in ~/Documents/My Games" per game |
| **TCC identity** | prompts attributed to "wine" or re-prompting after re-sign | per-game shim bundle IDs; `NSMicrophoneUsageDescription` present [I: a missing usage string can terminate the process]; shims re-signed only when the loader changes |
| **Downloads** | tampered or substituted archives | pinned sha256 + size, upstream URLs from the research only, verify before extract, path-safe extraction, no install scripts, no quarantine stripping beyond our verified files |
| **Recipes / compat data** | malicious recipe causing code execution | declarative only, schema-validated, minisign-signed bundle, winetricks allowlist with payload sha256, no URLs except allowlisted verbs |
| **Experimental renderers** (AGPL + Apple MSC) | licence contamination | user-fetched on opt-in, never bundled, never in exports |
| **D3DMetal** | licence (EA18380 §2A(i)) | user import only: mount `-readonly -nobrowse`, verify `codesign -R 'anchor apple'`, copy unmodified with `License.rtf`, excluded from standalone exports by default |
| **Steam tokens** | token theft | refresh token in Keychain; DepotDownloader HOME per account, 0700, wiped on sign-out (track B writes and wipes per run); never read native Steam token/ticket files; never `-cef-enable-debugging` |
| **Keychain with ad-hoc signing** | ACL keyed to the cdhash → a Keychain prompt after each wintomac update [I] | accepted until Developer ID (2027 seam); the prompt names wintomac; "re-scan QR" is the fallback |
| **Local servers** | the pinned-client HTTP server reachable from other apps | binds 127.0.0.1 on a random port, only while provisioning/upgrading, serves only manifest-listed paths verified by `sha2` |
| **Frontend** | XSS → arbitrary commands | no shell/fs/http plugins; capabilities list only our commands; `removeUnusedCommands`; strict CSP; all paths resolved in Rust |
| **Game processes** | runaway or orphaned Wine processes | process groups, sweeps, watchdog; the supervisor never runs as root, never uses `taskpolicy -b` |

---

## 16. Diagnostics

- **Per session:**
  - `~/Library/Logs/wintomac/sessions/<slug>/<ts>.log`: the game's stdout/stderr;
  - a JSON sidecar with the plan, the redacted env, provenance, exit info, Game Mode transitions, time-to-window and HUD-derived frame stats (avg, p50, p99, stutter count = frames > 2× median, per S02/doc 05).
- **Per host:** the wineserver stderr (msync banner), migrations, registry deltas and link swaps.
- **`wintomac doctor`** (CLI and UI) checks:
  - runtimes present and hashes intact;
  - the template validation report;
  - MoltenVK pin in effect;
  - leaked Wine processes;
  - Rosetta installed;
  - free disk space;
  - screen locked (benchmarks only);
  - the display list with refresh rates;
  - the last 5 sessions' classifications.
- **Diagnostics bundle (zip):**
  - **included:** the above, plus `sw_vers`, chip, displays, and component list with licences;
  - **redacted:** `$HOME` → `~`, Steam IDs hashed;
  - **never included:** tokens, `account.config`, `loginusers.vdf` values, or any game files.
- **Escalation switches,** all per launch without changing the prefix:
  - "Run with diagnostics": `WINEDEBUG=err+all,fixme-all`, `+loaddll` on request;
  - the Metal HUD;
  - `DXVK_HUD=compiler`.

---

## 17. Testing strategy (runnable on this Mac)

### 17.1 Tiers

| Tier | Command | What | Budget |
|---|---|---|---|
| Unit | `cargo nextest run` (default members) | pure logic: recipe layering (property tests), env builder and `LaunchPlan` golden snapshots (insta) per scenario, PE scan over `testapps/bin/*.exe` fixtures, VDF/acf round-trips, `.reg` writer/parser, pin parsing, path-safe extraction against crafted tarballs, HUD log parser over S02 raw `.err` samples, Steam auth over `httpmock` | < 60 s |
| Contract | `cargo nextest run -p wtm-testkit --test contracts` | every trait implementation (real and fake) passes the same conformance suite (e.g. `PrefixManager::create` → meta round-trip; `RendererStore::candidates` respects caps) | < 2 min |
| Frontend | `npm test`, `npm run check` | Vitest + `mockIPC` (out-of-order channel delivery, S05 §4b), svelte-check; bindings export test catches Rust↔TS drift | < 30 s |
| Wine integration | `WINTOMAC_HOME="$HOME/Library/Application Support/wintomac-dev" cargo nextest run -p wtm-testkit --features wine-it` | the S02 matrix re-expressed against the real crates: lanes × renderers × test apps, windowed, `--frames ≤120`, Rust hard timeouts, `wineserver -k` + sweep after each case, nextest test-group `wine` with `max-threads = 1` (one prefix at a time). Expectations in `tests/wine/expectations.toml` (PASS/FAIL per case, adapter, feature level) generated from `spikes/graphics/results/v2/summary.tsv`; an unexpected PASS is also flagged | ~15 min |
| Native feel | `… --features gui-fullscreen` | shim identity (`lsappinfo` bundle ID/name), Game Mode on (notify key = 1 and gamepolicyd log) with fullscreen `d3d11tri` via shim, activation hand-off, quit timing, zero leaks. Takes the GUI lock **with `$HOME`** (`"~/…"` in quotes does not expand; S02 §12), refuses when `CGSSessionScreenIsLocked=1` or memory < 20% | ~3 min |
| E2E, no account | `wintomac e2e --tier ci` | Xonotic 0.8.6 Windows build (GL → WineMetalGL), vkQuake 1.37.0 + LibreQuake (Vulkan), UZDoom 5.0.3 + Freedoom (GL), Godot 4.7.2 + godot-benchmarks `--rendering-driver d3d12` and `vulkan` (D3D12 → vkd3d, Vulkan) | nightly |
| E2E, Steam (attended) | `wintomac e2e --tier steam` | S03 Q5 checklist automated around the user's own login: sign-in, library count, DepotDownloader/steamroom install of 356670, acf adoption, Steamworks handshake, then Fallout Shelter (D3D11/Unity), Alien Swarm (32-bit D3D9), Ghostrunner Demo (UE4 D3D11 vs D3D12), Aperture Desk Job | weekly / on demand |
| UI E2E | WDIO embedded (`--features e2e`) against `FakeCore` | onboarding, play state machine, settings provenance | per PR |

### 17.2 Process-hygiene assertions (every Wine test)

- After each case, `wtm-testkit::sweep` asserts that no process has a `WINEPREFIX` under the test root.
- WindowServer `Clearing datagram buffer` floods are logged during long runs (S03 Q5-E).
- Any `.wine-it` test that leaves a process fails, even if its own assertion passed.

### 17.3 Performance benchmarks (`wintomac bench`)

- **Env:** `MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1 MTL_HUD_DISABLE_MENU_BAR=1 MTL_HUD_ELEMENTS=fps,frameinterval,gputime,thermal`, plus `WINEDEBUG=fps` for GL-on-Apple-GL. HUD lines come from the game log (S02 §1).
- **Protocol:** 1 warm-up + 3 measured runs; cold and warm shader caches reported separately; AC power; recorded display and refresh rate.
- **Refusal:** no benchmark while the screen is locked or the window is occluded (S04 §3.2 saw throttling).
- **Gate:** median FPS −7% or stutter +25% vs a baseline stored per (game, backend, runtime, MoltenVK).
- **Auto-select validation:** a backend is promoted in the engine profile only if it wins on median **and** does not lose on p99 (doc 05 §5.3).

### 17.4 Microbenchmarks kept from the spikes

- `synctest` (msync vs server; S01 Q5) runs on every runtime pin change and asserts that msync's uncontended wait stays < 0.2 µs.
- `wineboot` cold/warm timings and template clone time (S01 Q2/Q6) are tracked against T1–T3.

### 17.5 Native-feel experiments scheduled as tests (M5)

1. D3D12 game: DX11+DXMT vs vkd3d (Ghostrunner Demo).
2. `CaptureDisplaysForFullscreen=y` vs raised borderless: pacing, plus tearing with vsync off.
3. VRR on the 165 Hz panel.
4. Fullscreen on a non-main display.
5. Activation hand-off without `open -b`.
6. The cause of the Game Mode engage hitch.
7. Shader cache persistence across relaunch (time to first frame, second run).

---

## 18. Risk register

| # | Risk | L | I | Mitigation | Owner | Trigger to act |
|---|---|---|---|---|---|---|
| R1 | **Sikarugir source unlocated**, assets mutable, can't mirror; the primary lane could vanish or change under us | M | H | sha256 pin rejects silent changes; reinstall cache keeps the verified archive; dappermint fallback on macOS 26+; ask Gcenx for sources; M6 self-built CX lane from CrossOver sources | WP-A / M6 | upstream asset hash change or 404 |
| R2 | `sik` + Gcenx dylibs ABI mismatch in untested paths (cups, GStreamer, winscard) | M | M | carve a minimal `sik-deps` with per-file hashes; integration tests cover printing-free paths; M6 removes the hack | WP-A | crash with `Library not loaded`/symbol errors |
| R3 | **No GStreamer/Media Foundation on `sik`** → black or missing cutscenes | M | M | WP-A P0 test with an MF playback test app; recipe flag `cutscenes-mf-missing` routes the game to dappermint (has GStreamer + ffmpeg) on 26+; M6 bundles GStreamer | WP-A, WP-H | MF test fails |
| R4 | Windows Steam client fragility (CEF, forced updates); possible contributor to the WindowServer freeze | M | H | pinned client via pinserver + `steam.cfg`; CEF flags; bounded runtimes in tests; idle stop; health from logs; DRM-free titles never need it | WP-F | client fails health check after a pin bump |
| R5 | Valve CM refuses old pinned client builds | L | H | CI boots the pinned client weekly to the login screen (DevTools screenshot only in CI); bump pins promptly | WP-F | login fails on a validated pin |
| R6 | QR token can't do CM logon / GetOwnedGames on private profiles | M | M | CM `Player.GetOwnedGames` fallback; DepotDownloader `-qr` fallback (+1 scan) | WP-F | attended session result |
| R7 | acf adoption fails → Wine client re-downloads | M | M | `steam://install` fallback; write acf with client stopped; verify in attended session | WP-F | client shows "Install" for an adopted app |
| R8 | Export exec race / global notify key → Game Mode paused | M | M | bounded wait + 50 ms; recipe `export_launch = "spawn"` (embedded loader child is identified, S04 §1.4) | WP-I | Game Mode test fails for exports |
| R9 | Activation refused → game behind the frontmost app | M | M | `yieldActivation` hand-off from wintomac; UI note "Click the game in the Dock" as a last resort | WP-D | native-feel test |
| R10 | Rosetta AOT path keying → slow first launch of moved exports | H | L | prepare pass at export; progress note; linked mode avoids it | WP-I | — |
| R11 | **Rosetta cliff after macOS 27** | H | H | `CpuTranslator` + `Lane::Arm64Fex` seam; arm64 renderers (DXMT arm64, KosmicKrisp) already modelled; Developer ID decision in 2027 | integrator | macOS 28 beta |
| R12 | D3DMetal unavailable (beta, terminable licence, user didn't import) → weaker D3D12 | H | M | DX11+DXMT switch, vkd3d; import wizard; never required | WP-B | — |
| R13 | MoltenVK lacks geometry shaders → D3D9 DXVK and DXVK 3.x only via the experimental fork | H | L | wined3d-VK default for D3D9; DXMT for D3D11; fork as opt-in | WP-B | — |
| R14 | Keychain prompt after each ad-hoc update | H | L | documented; Developer ID seam | WP-F | — |
| R15 | TCC re-prompts after shim re-sign | M | L | re-sign only on loader change | WP-D | — |
| R16 | Leaked Wine processes destabilise WindowServer | L | H | host-owned wineserver, process groups, sweeps, tests fail on leaks | WP-D, WP-H | any leak in tests |
| R17 | Sync-mode mismatch kills processes (rc=1) | L | M | single env builder per prefix; prefix property; contract test | WP-D | — |
| R18 | Shared Steam prefix: per-game registry settings bleed | M | L | per-launch `reg_delta`; settings read per process | WP-C | — |
| R19 | `ups` 32-bit wined3d crash (12/26) | known | L | never route 32-bit wined3d to `ups` | WP-B | — |
| R20 | Z: removal breaks some installers/launchers | M | M | recipe key `drives.z = "root"` restores it per game; installer flow maps `I:` | WP-C, WP-E | installer test fails |
| R21 | Unofficial Steam interfaces / ToS change | M | H | downloader trait with four tracks; keep the Wine client path alive | WP-F | API errors |
| R22 | tauri-specta RC churn | M | L | pin the triple; ts-rs fallback | WP-G | resolver failure on upgrade |
| R23 | Off-screen validation windows not allowed by macOS → flashes | M | L | fall back to tiny visible windows during onboarding with an explanation | WP-H | test-app behaviour |
| R24 | Game Mode engage hitch (~0.3 s) visible at game start | H | L | measure; pre-activate before first frame (M5) | WP-D | — |

L = likelihood, I = impact (L/M/H).

---

## 19. Milestones and parallel work packages

### 19.1 Rules for parallel teams

- **Git:** each WP works in its own worktree and branch: `git worktree add ../wintomac-wt/<wp> -b wp/<id>-<name>`. A WP touches **only** the paths it owns. Verified milestones are merged into `main` locally; nothing is pushed (DECISIONS).
- **Contracts:** `wtm-model` (traits, types) and `wintomac-core/src/ipc.rs` are frozen at M0 and owned by the integrator. A change goes through a contract PR: the integrator edits, every WP rebases. Additive changes (new optional fields, new enum variants marked `#[non_exhaustive]`) are cheap; breaking ones need all WP owners to agree.
- **Workspace files:** M0 pre-declares every expected dependency in root `[workspace.dependencies]` (doc 07 §11 list plus steamroom, steam-vent, minisign-verify, objc2-*). A WP that needs a new crate adds it locally in its own `Cargo.toml` with an exact version; the integrator hoists it at merge. `Cargo.lock` conflicts are resolved by the integrator, who regenerates it.
- **Shared data:** `$HOME/Library/Application Support/wintomac-dev` holds the spike downloads. WPs may read them and must write only under their own subdirectory (`wintomac-dev/wp-<id>/…`). The GUI lock (with `$HOME`) is used for any fullscreen run. Every Wine run is timed out and followed by `wineserver -k`.

### 19.2 M0: contracts and skeleton (integrator, ~3 days)

- **Owns:** root `Cargo.toml`, `rust-toolchain.toml`, `.cargo/config.toml`, `crates/wtm-model/**`, `crates/wintomac-core/**`, `crates/wtm-testkit/src/{lib,fakes,contracts}.rs`, `app/src-tauri/{tauri.conf.json,capabilities,build.rs}`, CI scripts (`tools/ci/*.sh`), `docs/design/contracts.md`.
- **Delivers:**
  - all traits and types from §4;
  - `CoreApi` + `FakeCore`;
  - the IPC types and generated `app/src/lib/bindings.ts`;
  - fakes and contract suites for every trait;
  - the S05 toolchain layout, sidecar placeholder `build.rs`, and `bundle.targets = ["app"]`;
  - empty crates for every WP that compile.
- **Exit:** `cargo build --workspace`, `cargo nextest run`, `npm test` and the tauri-free check all green, and the contract doc is reviewed.

### 19.3 M1: parallel build-out (8 worktrees, ~2–3 weeks)

| WP | Owns (disjoint) | Provides (contract) | Consumes | Acceptance on this Mac |
|---|---|---|---|---|
| **A Runtime** | `crates/wtm-fetch/**`, `crates/wtm-runtime/**`, `data/pins/runtimes.toml`, `data/pins/sik-deps-*.sha256` | `RuntimeProvider`; `Fetcher` (resumable, verified, safe extract); template build; `ValidationReport` producer (uses testkit runner) | model, platform (`clonefile`, `spawn`) | install Sikarugir + sik-deps + Gcenx from the reinstall cache; template boot ≤ 20 s cold / ≤ 8 s warm; template validation matrix green; **P0: MF/GStreamer test on `sik`** (R3); hostile-tarball tests |
| **B Render** | `crates/wtm-render/**`, `data/pins/renderers.toml` | `RendererStore`; builtin marking (17 bytes at 0x40, both flavours hashed); install modes; default chains (§8.1); D3DMetal import; signature tables | model, fetch, platform | every §8.1 row reproduces its S02 verdict via testkit; D3DMetal import wizard dry-run on a mock DMG; KosmicKrisp correctly reported unavailable under x86_64 |
| **C Prefix** | `crates/wtm-prefix/**` | `PrefixManager`; `.reg` reader/writer; drive maps; shell folders; Z: removal; PrefixLink manifest + revert; snapshots; migrate | model, platform | clone ≤ 0.5 s; Z:-less template passes hello64/32 and fonts; PrefixLink swap/revert leaves Wine's originals byte-identical; `wineboot -u` over links test (S01 open item) |
| **D Launch** | `crates/wtm-launch/**`, `crates/wtm-platform/src/{spawn,qos,kqueue,procinfo,activation,gamemode,windows,bundle,codesign,lsregister,clonefile,activity,display}.rs` | planner; `EnvBuilder`; `PrefixHost`; supervisor; process classifier; shim generator; HUD parser; fallback loop; stop/sweep | model, platform (via traits for runtime/render/prefix) | T2/T3/T5/T6/T7/T8 on test apps through the shim; Game Mode on in fullscreen (GUI lock); no leaks over 50 launches; crash → classified ≤ 4 s; wintomac killed mid-session → game survives and is re-adopted |
| **E Compat** | `crates/wtm-compat/**`, `recipes/**`, `tools/{recipes-compile,protondb-index,protonfixes-import}/**` | `CompatEngine` (scan + resolve with provenance); signed `recipes.json`; ProtonDB index + live client; learned store schema (DDL handed to M2, which owns `wtm-store`) | model | PE scan identifies API/engine for all test apps and the 4 CI games; layering property tests; recipes for the acceptance titles; ProtonDB index built from the Oct-2026 dump |
| **F Steam** | `crates/wtm-steam/**`, `data/pins/tools.toml`, `data/steam/**`, `crates/wtm-platform/src/keychain.rs` | `LibrarySource` for Steam; QR auth; library + enrich; PICS; `Downloader` tracks A–D; acf writer; SteamService (provision, pinserver, health, launch) | model, fetch, platform | unattended: QR begin (no approval), pinserver serves a pinned build to the client on a clone and reaches the login window; attended (user present, logs in themselves): S03 Q5 A–D, track A or B proven or ruled out |
| **G UI** | `app/**` except files M0 owns; `app/src-tauri/src/{bridge,menu,dock,art_scheme}.rs`, `app/src-tauri/src/commands/**` | all §14 screens against `FakeCore`; native menu; Dock badge | `bindings.ts` (M0) | Vitest + svelte-check + WDIO on FakeCore; manual review against §14.1 rules |
| **H Testkit + bench** | `testapps/**` (moved from spikes, adds `--offscreen` and an MF playback app), `crates/wtm-testkit/src/{testapps,kv,guilock,screen,sweep,expect}.rs`, `tests/wine/**`, `crates/wintomac-cli/src/bench.rs` | test-app runner with key=value parser; expectations file; GUI-lock and screen-lock helpers; leak sweep; `wintomac bench` | model | the S02 matrix re-runs green against expectations through the runner; bench reproduces S02/S04 HUD numbers within 5% |

**Single-file ownership note:** `wtm-platform` is split per file between WP-D and WP-F (Keychain). Its `lib.rs` and `paths.rs` belong to M0, and the remaining modules (`gamecontroller`, `notify`) go to M2 (§19.4). Every `wtm-platform` module is a leaf with no cross-module calls except through `paths.rs`, so per-file ownership is safe.

### 19.4 M2: integration "first light" (integrator + WP-D, ~1 week)

- **Owns:** `crates/wintomac-core/src/{core,wiring,jobs}.rs`, `crates/wintomac-cli/src/main.rs`, `crates/wtm-store/**`, `crates/wtm-platform/src/{notify,gamecontroller}.rs`.
- **Delivers:** real `Core`, plus the CLI `wintomac play|install|doctor`. Manual add of a DRM-free Windows game (Xonotic Windows build and the Godot benchmark export) → WineMetalGL/vkd3d → shim → Game Mode on → clean exit.
- **Exit:** T1–T8 met on the CI games; the UI drives the real core.

### 19.5 M3: Steam end to end (WP-F + integrator, attended)

- **Flow:** sign-in → library → install DRM-free (per-game prefix) and Steamworks (Steam prefix) → play Fallout Shelter and Spooky's Jump Scare Mansion → update → uninstall.
- **Exit:** T10, T11; acf adoption and the downloader track decided.

### 19.6 M4: export (WP-I, worktree `wp/i-export`)

- **Owns:** `crates/wtm-export/**`, `crates/wintomac-stub/**`.
- **Contract:** `export(GameId, ExportOpts) -> Job` over `PrefixManager`/`RuntimeProvider`/shim primitives from `wtm-platform::bundle`.
- **Exit:** a standalone export of the CI game runs with wintomac's data dir renamed away; Game Mode is on via the stub; the login-relaunch guard is unit-tested; a linked export of a Steamworks title launches through the shared prefix.

### 19.7 M5: native polish and performance (WP-D, WP-B, WP-H)

- §17.5 experiments, frame caps, MetalFX toggles, controller screen with real pads (user present), diagnostics bundle, onboarding timing.
- **Exit:** benchmarks baselined; the D3D12 engine-switch policy is decided by data.

### 19.8 Later milestones

- **M6: self-built CX lane** (DECISIONS "later milestone"). `Lane::SelfBuiltCx` is built in CI from CrossOver sources, with our patches: a self-contained build (no `sik-deps`), GStreamer bundled, SDL2 bundled, `GCMouse` raw input, `disableRelaunchOnLogin`, and per-app RetinaMode. It is mirrorable with sources. Only `data/pins/runtimes.toml` and a new artifact source change. Nothing else does.
- **M7: Linux runner** (`KrunVm`), after Wine v1 is stable (§11).
- **M8: ARM64 + FEX lane,** after the 2027 Apple Developer Program decision (§20).

---

## 20. Open items and seams

**`docs/DECISIONS.md` lists no Open items today** ("None right now"). So no open-item seams are required. The decided-but-deferred points still deserve explicit seams, so a later answer changes data or one implementation rather than the architecture:

| Deferred point | Seam | What changes per option |
|---|---|---|
| **Apple Developer Program (revisit 2027)** | `CpuTranslator`, `Lane::Arm64Fex`, `wtm-platform::codesign::Identity { AdHoc, DeveloperId(team) }` | **Stay ad hoc:** nothing changes; the macOS 28 Rosetta cliff stands (R11). **Join:** add an arm64 runtime pin (Wine + FEX, signed with `cross-architecture-support`), sign shims/exports with Developer ID (Keychain/TCC prompts after updates go away, R14/R15), optional notarized DMG and Homebrew cask. Renderer catalog gains arm64 entries (DXMT arm64, KosmicKrisp with GS), the planner already filters by arch |
| **Self-built Wine lane (later milestone)** | `RuntimeProvider` + pins as data | **Community builds (now):** Sikarugir + sik-deps. **Own build:** new pin with `mirrorable = true`, `quirks` mostly empty, caps from our build; templates/validation rebuilt automatically; games migrate through `MigratePrefix` |
| **Export mode per export** (decided defaults, user override) | `ExportOpts { mode: Standalone | Linked, include_game: bool, d3dmetal: Exclude | ReferenceLocal }` | Standalone: runtime clone + export prefix; Linked: shared runtime/prefix. Steamworks forced-standalone still requires the Steam prefix client (stated in the sheet) |
| **D3DMetal licence** (no auto-download/bundling in v1) | `ComponentSource { UserImport, Download(pin) }` in `renderers.toml` | If Apple's terms ever allow it: a `Download` pin replaces the import wizard; standalone exports may then include it (flag flips in `wtm-export`) |
| **Steam client pinning** | `SteamClientPolicy { Pinned(build), FollowValve }` | Pinned: pinserver + `steam.cfg`. Follow: remove `steam.cfg`, skip the override; health checks stay |
| **Steam download mechanism** ("our choice") | `Downloader` trait | Tracks A–D (§10.3) chosen per title; the scan count is 1 with A/B, 2 with C |
| **Linux-only approach** ("our choice") | `LinuxRunner` | v1 hand-off; M7 libkrun VM; nothing else changes |
| **Launch model per game** | `LaunchModel` | DirectShim (default), LaunchServicesStub (exports), SpawnEmbedded (fallback), `-applaunch` (recipe) |
| **Vulkan driver** | `RendererChoice.vk_driver`, recipe `vk_driver` | MoltenVK 1.4.2 (default) / fork (experimental) / KosmicKrisp (arm64 lane only) |

---

## Appendix A. Default-path launch, concretely (Fallout Shelter, D3D11 x64, Unity)

```text
program  = ~/Library/Application Support/wintomac/shims/fallout-shelter.app/Contents/MacOS/fallout-shelter
argv     = ["D:\\FalloutShelter.exe"]                       (D: = library/fallout-shelter)
cwd      = …/library/fallout-shelter
env      = HOME USER LOGNAME TMPDIR LANG=en_US.UTF-8
           PATH=…/runtimes/sik-11.0_1-67e29fb3/wswine.bundle/bin:/usr/bin:/bin:/usr/sbin:/sbin
           WINEPREFIX=…/prefixes/game.fallout-shelter/pfx  WINEDEBUG=-all  WINEMSYNC=1
           WINEDLLOVERRIDES=winemenubuilder.exe=d;winedbg.exe=d;d3d11,dxgi,d3d10core=b
           WINEDLLPATH_DXMT=…/renderers/dxmt-0.80-8f260e36/builtin
           SikarugirAppWine11=1  DYLD_FALLBACK_LIBRARY_PATH=…/deps/sik-deps-1/lib:/usr/lib
           VK_DRIVER_FILES=…/renderers/moltenvk-1.4.2-f95765a6/MoltenVK_icd.json
reg_delta = []        links = []        qos = UserInteractive        log = ~/Library/Logs/wintomac/sessions/fallout-shelter/<ts>.log
fallbacks = [DXVK-macOS 1.10.3 (EnvPrepend dxvk) + MoltenVK 1.4.2]   (no D3DMetal: x64 D3D11 could add it if imported)
```

On the first Play, the shim exists, the warm server is already up (detail page open), and the process starts in about 0.35 s. DXMT presents at FL 11_1 through Metal, the window goes fullscreen as a raised borderless window, and wintomac yields activation. Game Mode turns on, the Dock shows "Fallout Shelter" with its icon, and quitting removes the Dock entry and the wineserver within seconds with nothing leaked.
