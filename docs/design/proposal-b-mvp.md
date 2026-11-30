# Proposal B: fastest to playable

- **Date:** 2026-11-01. **Status:** competing architecture proposal (angle B).
- **Angle:** take the shortest path to "the user sees their Steam library and plays a real Windows game", then add the rest in stages. Anything not on that path is cut from the slice and parked behind a named seam, so it can be added later without re-architecture.
- **Inputs:** [DECISIONS.md](../DECISIONS.md) (re-read before finishing: Open = "None right now"), [research digest](../research/00-digest.md) with docs 01–08, spikes [01 runtime](../spikes/01-runtime.md), [02 graphics](../spikes/02-graphics.md), [03 Steam](../spikes/03-steam.md), [04 native feel](../spikes/04-native-feel.md), [05 toolchain](../spikes/05-toolchain.md), and [spikes/INVENTORY.md](../../spikes/INVENTORY.md).
- **Precedence:** where a spike measured something different from the research, the spike wins. Such places are marked **(spike override)**.
- **Labels:** **[M]** measured on the dev Mac in a spike. **[V]** verified in a primary source. **[I]** inference, or a design choice still to be verified (each has a named check).

---

## 0. TL;DR: key choices

1. **One Wine lane in the slice:** Sikarugir `WS12WineSikarugir11.0_1` (CX). It loads its dylibs from the Gcenx 11.21 `lib/` through `DYLD_FALLBACK_LIBRARY_PATH`, and gets Vulkan from MoltenVK 1.4.2 through `VK_DRIVER_FILES`.
   - Every slice renderer is chosen by environment variables at launch: DXMT through `WINEDLLPATH_DXMT`, plus wined3d-Vulkan, vkd3d and MoltenVK. WineMetalGL is the only one that needs files placed in the prefix.
   - The upstream and dappermint lanes, D3DMetal and the experimental renderers come in later milestones, each behind an existing seam.
2. **First playable is M2, around day 10.**
   - The Windows Steam client in the shared Steam prefix is both the store and the downloader. The user signs in once, in Valve's own window.
   - wintomac provisions everything, lists installed games, and launches each one **directly** in the Steam prefix. It picks the renderer automatically and gives the game its own Dock name and Game Mode through a per-game shim bundle.
3. **M3 adds a native library and native downloads, at the cost of one more QR scan.**
   - wintomac runs its own QR sign-in (`platform_type=1`, SteamClient). That one refresh token feeds both `GetOwnedGames` and steamroom-client downloads.
   - Lifetime total: **2 sign-ins**. Users who only play DRM-free games need just the wintomac QR. DepotDownloader is a fallback that costs one extra scan.
4. **Every feature lands in the CLI first.** Each capability arrives as a `wintomac` subcommand (`run`, `plan`, `steam …`) that agents can test headless. The Svelte UI is built in parallel against mocked IPC.
5. **One crate per domain, so teams own disjoint files.**
   - The shared data types and service traits live in `wintomac-types`. They are frozen at M0 and change only through a contract change.
   - Teams work in separate worktrees against stub implementations that compile from day 1.
6. **The supervisor owns every wineserver.**
   - One `PrefixHost` actor per prefix enforces the prefix-wide invariants (sync mode, lane quirks).
   - Every launch has a watchdog, WineDbg is disabled, game output goes to log files rather than pipes, and leftover processes are swept by `WINEPREFIX`.
   - By default only **one game runs at a time**. That is the safest reading of the WindowServer freeze evidence.
7. **Export lands in M5** and reuses the shim generator.
   - Standalone exports use a stub that waits, then `exec`s the loader (M1 launch model); the runtime is an APFS clone inside the bundle.
   - Linked exports use the same stub, which `exec`s `wintomac-cli launch --in-place`.
8. **Linux-only games:** detect them and label them; hand off to steamac if it is installed. A `LinuxRunner` seam leaves room for a later libkrun milestone.

---

## 1. Staging principles and what is cut

**Principles**

- **P1. Use only what a spike proved.** Anything unproven on the critical path gets a fallback that *is* proven, or it is scheduled for an attended check in week 1.
- **P2. One of everything first.** One lane, one Steam account, one running game, one library source and one download path. Plurality comes later, through seams that already exist.
- **P3. CLI before UI.** `wintomac plan <game>` prints the full LaunchPlan, with the layer that set each value. It is the main debugging and snapshot-testing tool.
- **P4. No new state formats without an owner.** Each persisted file has exactly one owning crate and a schema version.
- **P5. Hygiene is a product feature.** The only freeze on this Mac happened while several Wine GUI clients from different prefixes were alive at once ([spike 02 §0](../spikes/02-graphics.md)). The supervisor therefore prevents that state by design.

**Feature staging** (S = in the M2 slice; numbers are milestones from §18)

| Feature | When | Seam that keeps it cheap later |
|---|---|---|
| Sikarugir CX lane + Gcenx lib provider + MoltenVK 1.4.2 | **S** | `Lane` data in `data/lanes/*.toml` |
| DXMT 0.80, wined3d-VK, vkd3d, MoltenVK, WineMetalGL | **S** | `Renderer` + `InstallMode` |
| DXVK-macOS 1.10.3 as the D3D10/11 fallback | 4 | `InstallMode::CxPrepend` (already used by DXMT) |
| Template prefix + APFS clone | **S** | `PrefixManager` |
| Windows Steam client prefix, pinned build, `-silent` | **S** | `SteamClientPolicy` |
| Installed-games list from the Wine client's acf files | **S** | `LibrarySource::SteamClientInstalled` |
| Install through the Wine client (`steam://install`) | **S** | `SteamDownloader::Client` |
| Direct launch in the Steam prefix with per-game env | **S** | `LaunchPlan` |
| Per-game shim (Dock name, Game Mode, activation) | **S** | `LaunchModel::DirectShim` |
| Tauri UI: setup, library, game detail, Steam status | **S** | IPC contract §13 |
| wintomac QR sign-in, `GetOwnedGames`, art | 3 | `LibrarySource::SteamOwned` |
| steamroom-client downloads + acf writer | 3 | `SteamDownloader::Steamroom` |
| DepotDownloader fallback | 3 | `SteamDownloader::DepotDownloader` |
| Per-game prefixes for DRM-free Steam games, no `Z:` | 3 | `PrefixKind::Game` + `DriveMap` |
| Recipes: layered, with provenance | S (minimal) → 3 | `CompatDb` |
| ProtonDB live hints | 3 | `CompatDb::protondb` |
| Self-healing fallback + learned winners | 4 | `RendererChain`, `learned` table |
| Retina, modifier keys, frame cap, Metal HUD stats, controllers | 4 | `PrefixSettings` |
| Diagnostics bundle, `doctor` | 4 | §15 |
| Export (standalone + linked), `wintomac-stub` | 5 | `Exporter` |
| D3DMetal guided import | 6 | `InstallMode::CxPrepend{D3DMETAL}` + `LicenceGate` |
| Upstream lane, dappermint lane | 6 | `Lane` data |
| winetricks allowlist, protonfixes import, ProtonDB side-car, anti-cheat flags | 6 | `CompatDb` |
| Non-Steam installers ("Add game") | 3 (exe), 6 (installer) | `LibrarySource::Local` |
| Linux-only: label + steamac hand-off | 3 | `LinuxRunner` |
| libkrun VM, self-built CX Wine, ARM64+FEX | later | `LinuxRunner`, `RuntimeProvider`, `X86Translator` |
| Experimental: VKD3D-Proton, DXVK 3.x on the MoltenVK fork, KosmicKrisp | never auto | `Tier::Experimental` (manual opt-in only) |

---

## 2. The slice as the user sees it

### 2.1 Journey and time budget (M2)

Each time below comes from a measurement where one exists. The M2 acceptance run measures the whole path again.

| Step | What happens | Budget | Basis |
|---|---|---|---|
| 1. First launch | Checks: arm64, macOS ≥ 15.0, Rosetta installed, ≥ 6 GB free | < 1 s | — |
| 2. "Setting up the game engine" | Download and verify ~484 MB (Sikarugir 167 MB, Gcenx 226 MB, MoltenVK 60 MB, DXMT 19 MB, DXVK-macOS 3 MB, WineMetalGL 9 MB), then extract into the content store | ~15 s at ~40 MB/s + ~15 s extract | 01 §9: 39.5 MB/s [M] |
| 3. Template prefix | Cold `wineboot -i` at the final runtime path, which also warms the Rosetta AOT cache, then template customisation | ~17 s + ~5 s | spike 01 Q2: 17.0 s cold [M] |
| 4. "Connect Steam" | Clone the template (0.27 s), run `SteamSetup.exe /S` (3 s), bootstrap the pinned client (43 s), show the login window (6 s) | ~55 s | spike 03 Q1 [M] |
| 5. User signs in | One QR scan in **Valve's** window. wintomac never touches it | user | — |
| 6. Library | Installed games come from `steamapps/appmanifest_*.acf`. "Install…" asks the Steam client to install a game | < 1 s | spike 03 Q4: VDF parse in ms [M] |
| 7. Play | Steam ready check (`reg query`, 0.35 s against a running wineserver), apply the plan, then `posix_spawn` the shim | < 2 s until the game owns the process | spike 01 Q2 [M] |
| 8. Fullscreen | Wine's raised borderless window, Game Mode **on**, one ~0.3 s hitch when it engages | — | spike 04 §1.5 [M] |

The north-star KPI is **time from first click to first frame of a Steam game: under 3 minutes, plus the game's download time.**

### 2.2 Sign-ins per milestone

| Milestone | wintomac QR | Windows Steam client login | DepotDownloader QR | Total, lifetime |
|---|---|---|---|---|
| M2 slice | — | 1, eagerly at "Connect Steam" | — | **1** |
| M3 default | 1, at "Show my library" | 1, lazily at the first Steamworks launch or client-install fallback | — | **2** (1 for DRM-free-only users) |
| M3 fallback (steamroom fails) | 1 | 1 | 1 (`-qr -remember-password`, then `-username`) | 3 |
| Later: `lsteamclient` bridge to native Steam | 1 | 0 | 0 | 1 |

- **M3 asks for the second scan only once it buys two features**, the full library and native downloads together. A scan that only shows a list is not worth the friction.
- The Windows client login cannot reuse wintomac's token: we never write into Steam's token files.

---

## 3. Cargo workspace and module layout

A virtual workspace, as proven in spike 05. The single change from the research is that the core is split into **one crate per domain**, so each parallel team owns whole crates instead of fighting over modules in one `wintomac-core`. `wintomac-core` stays as the Tauri-free facade the research named.

```
wintomac/
├── Cargo.toml                    # virtual workspace, resolver 3, edition 2024, rust-version 1.90       [WP0]
├── rust-toolchain.toml           # channel = "1.99"                                                     [WP0]
├── .cargo/config.toml            # [env] MACOSX_DEPLOYMENT_TARGET="15.0" (spike 05 §2)                  [WP0]
├── crates/
│   ├── wintomac-types/           # CONTRACT CRATE: ids, domain types, service traits, events, errors     [WP0]
│   │   └── src/{lib,ids,game,lane,renderer,prefix,recipe,plan,job,session,steam,export,event,error,api}.rs
│   ├── wintomac-store/           # paths, artifact manifest, download, verify, extract, content store, GC [WP1]
│   │   └── src/{lib,paths,manifest,fetch,verify,extract,store,gc,devimport}.rs
│   ├── wintomac-runtime/         # lanes, RuntimeProvider, renderer install modes, templates, prefixes    [WP2]
│   │   └── src/{lib,lane,provider,renderer,overlay,template,prefix,registry,drives,upgrade}.rs
│   ├── wintomac-launch/          # plan builder, Supervisor, PrefixHost, sessions, watchdog, logs, shims  [WP3]
│   │   └── src/{lib,plan,supervisor,host,session,watchdog,classify,logs,shim,stop,reconcile}.rs
│   ├── wintomac-macos/           # objc2/libc FFI; one owner per file                                      [WP0 lib.rs]
│   │   └── src/{lib.rs[WP0], spawn,gamemode,activate,windows,activity,lsregister,codesign,screen,procs.rs[WP3], keychain.rs[WP5]}
│   ├── wintomac-detect/          # PE scan, engine/DRM/anti-cheat detection, backend chains, learned      [WP4]
│   │   └── src/{lib,pe,engine,drm,profile,select,learned}.rs
│   ├── wintomac-steam/           # client prefix service, package server, VDF/acf, auth, library, downloads [WP5]
│   │   └── src/{lib,client,pkgserver,vdf,acf,appinfo,auth,webapi,library,download/{client,steamroom,depotdl}.rs,classify}.rs
│   ├── wintomac-compat/          # recipe schema, layering, provenance, ProtonDB                           [WP6]
│   │   └── src/{lib,schema,layer,matcher,engine_profiles,protondb,lint}.rs
│   ├── wintomac-export/          # standalone + linked export, icon pipeline                               [WP7]
│   │   └── src/{lib,standalone,linked,icon,plist,prepare}.rs
│   ├── wintomac-core/            # facade: Core, JobManager, EventBus, LibraryDb, wiring (no Tauri)       [WP0→INT]
│   │   ├── src/{lib,core,jobs,events,db,library}.rs
│   │   └── migrations/{0001_core.sql[WP0], 0100_steam.sql[WP5], 0200_compat.sql[WP6], 0300_learned.sql[WP4], 0400_export.sql[WP7]}
│   ├── wintomac-cli/             # bin "wintomac"
│   │   └── src/{main.rs[WP0], cmd/{store.rs[WP1], runtime.rs[WP2], run.rs[WP3], detect.rs[WP4], steam.rs[WP5], recipe.rs[WP6], export.rs[WP7], doctor.rs[WP9]}}
│   ├── wintomac-stub/            # std-only launcher inside exported .apps (spike 05: 320 KB)              [WP7]
│   └── wintomac-it/              # Wine integration tests (ignored by default, serial)                     [WP9 harness]
│       ├── src/{lib,lock,fixtures,assert}.rs                                                            [WP9]
│       └── tests/{runtime_*.rs[WP2], launch_*.rs[WP3], select_*.rs[WP4], steam_*.rs[WP5], export_*.rs[WP7]}
├── app/                          # SvelteKit 3.1 SPA + src-tauri ("wintomac-app")                          [WP8]
│   ├── src/{routes,lib/{bindings.ts,stores,components}}
│   └── src-tauri/{Cargo.toml,build.rs,tauri.conf.json,Info.plist,capabilities/,binaries/,src/{lib,main,bridge}.rs,src/commands/*.rs}
├── data/                         # compiled into binaries with include_str!/build.rs validation
│   ├── manifests/artifacts.toml  # bytes: URL, sha256, size, format, licence, source                      [WP1]
│   ├── lanes/*.toml              # semantics: caps, quirks, env                                          [WP2]
│   ├── renderers/*.toml          # install mode, env, overrides, covers                                  [WP2]
│   ├── selection/chains.toml     # default chain per (API, bitness, lane family)                         [WP4]
│   ├── recipes/{global.toml,engines/*.toml,steam/<appid>.toml,other/<slug>.toml}                        [WP6]
│   ├── steam/{client/<build>/steam_client_win64.manifest, steam-client.toml}                            [WP5]
│   └── export/{Info.plist.tmpl, squircle.png}                                                           [WP7]
├── testapps/                     # moved from spikes/testapps (+ crashtest, nowindow, wtm-probe)         [WP9]
├── bench/                        # bench definitions + results/*.json                                    [WP9]
├── xtask/                        # cargo xtask ci | it | bench | bindings | lint-recipes                 [WP0→WP9]
└── docs/
```

**Rules** (checked by `cargo xtask ci`)

- **No Tauri dependency outside `app/`.** Generalising spike 05, `cargo tree -e normal -p <crate> | grep -q tauri` must fail for every crate except `wintomac-app`.
- **`wintomac-stub` has no dependencies** (spike 05 §5a).
- **`default-members`** is every crate except `app/src-tauri` and `wintomac-it`, so a plain `cargo build` takes ~5 s and needs no Node.
- **The app's `build.rs` keeps the sidecar placeholder for debug builds** (spike 05 §2), so `cargo build --workspace` works from a fresh clone.
- **`bundle.targets = ["app"]`.** Dev and agent builds never make a DMG.
  - Building a DMG opens the Finder "drag wintomac into Applications" window. That window is a leftover from the crashed toolchain spike; the user should just close it, not drag anything (spike 05 §0).
  - DMGs come only from a release step, via `hdiutil create`.
- **The repo's current `src/main.rs` and single-package `Cargo.toml` are removed in M0.**

**Dependency direction:** `types` ← {`store`, `macos`} ← `runtime` ← {`detect`, `compat`} ← `launch` ← {`steam`, `export`} ← `core` ← {`cli`, `app`}. A crate may depend only on crates to its left. `steam` uses `launch` for its client host, and `export` uses `launch::shim`.

**Version pins**

- **Verified pins come from spike 05 §5c:**
  - tauri 2.12.5; tauri-specta / specta `=2.0.0-rc.26`; specta-typescript `=0.0.13`; tokio 1.54.1;
  - Svelte 5.57.3, Kit 3.1.1, Vite 8.3.5, **TypeScript 6.0.3**.
- **Domain crates come from research 07 §11 and spike 03:**
  - reqwest 0.13, goblin 0.10.7, keyvalues-parser 0.2.4, steam-vdf-parser 0.1.2, liblzma 0.4.9, steamroom-client 0.3.0, steam-vent 0.5.0 (fallback), rusqlite, plist, objc2-foundation 0.3.2;
  - pin everything else at M0 in `[workspace.dependencies]`.
- **process-wrap is not used.** It cannot set the spawn attributes we need: QoS class, process group, responsibility disclaim, and redirecting fds to files. `wintomac-macos::spawn` is a ~200-line `posix_spawn` wrapper instead [I].

---

## 4. Core domain model (Rust sketches, `crates/wintomac-types`)

IPC-visible types derive `specta::Type` behind a `specta` feature. Following spike 05 §3a:
- 64-bit integers carry `#[specta(type = specta_typescript::Number)]` or are `String`;
- no `f64` is used, except in FPS stats, which are exported as integers ×100;
- each type derives only the serde direction it needs.

```rust
// ids.rs
pub struct GameId(pub String);       // "steam:588430" | "local:<uuid-v7>"
pub struct ArtifactId(pub String);   // "runtime/sikarugir-11.0_1", "renderer/dxmt-0.80"
pub struct LaneId(pub String);       // "cx-sik" | "cx-dmint" | "up-gcenx" | later "cx-self", "arm64-fex"
pub struct RendererId(pub String);   // "dxmt-0.80" | "wined3d-vk" | "vkd3d-builtin" | "winemetalgl-3.7.0" | ...
pub struct PrefixId(pub String);     // "tpl-cx-sik-67e29fb3" | "steam-cx-sik" | "g-steam-588430" | "x-<bundle-id>"
pub struct RecipeId(pub String);
pub struct JobId(pub u32);
pub struct SessionId(pub u32);
pub struct Sha256(pub [u8; 32]);

// game.rs
pub struct Game {
    pub id: GameId,
    pub title: String,
    pub sources: Vec<SourceRef>,          // a title can be Steam-owned and also added locally
    pub builds: Builds,                   // which platform builds exist upstream
    pub install: Option<Install>,
    pub drm: Drm,                         // refined by the post-install scan
    pub hints: CompatHints,               // ProtonDB tier (as a "Linux/Proton hint"), recipe rating, known_issues
    pub art: ArtRefs,                     // keys into cache/art, served via wtm://art/...
}
pub enum SourceRef { Steam { appid: u32 }, Local { root: PathBuf } }   // later: Gog{..}, Epic{..}
pub struct Builds { pub mac: bool, pub windows: bool, pub linux: bool }
pub enum BuildChoice { NativeMac, Windows, Linux, Unsupported(UnsupportedWhy) }
/// DECISIONS: native Mac > Windows > Linux. A user override is honoured if that build exists.
pub fn pick_build(b: &Builds, user: Option<BuildChoice>) -> BuildChoice;
pub struct Install {
    pub build: BuildChoice,
    pub root: PathBuf,                    // unix path of the install dir
    pub prefix: PrefixId,                 // where it runs (the Steam prefix, or its own)
    pub entry: LaunchEntry,               // exe (relative), args, workdir; from appinfo config/launch or the user
    pub steam: Option<SteamInstallMeta>,  // buildid, installed depots/manifests, acf path
    pub scan: Option<ExeScan>,            // PE scan: ApiProfile, engine, DRM, anti-cheat markers
}
pub enum Drm { None, Steamworks, SteamStub, Denuvo, Unknown }

// a library source (Steam via the client's acf files, Steam owned, local, later GOG/Epic)
#[async_trait::async_trait]
pub trait LibrarySource: Send + Sync {
    fn kind(&self) -> SourceKind;                     // SteamClientInstalled | SteamOwned | Local
    async fn refresh(&self, cx: &JobCx) -> Result<Vec<GameRecord>>;
    async fn install(&self, game: &GameId, cx: &JobCx) -> Result<Install>;
    async fn uninstall(&self, game: &GameId, cx: &JobCx) -> Result<()>;
    fn preconditions(&self, game: &GameId) -> Vec<Precondition>;   // e.g. SteamClientReady
}

// lane.rs: runtime and lane
pub enum LaneFamily { Cx, Upstream }
pub enum ProviderKind { Prebuilt { artifact: ArtifactId }, SelfBuilt { recipe: String } } // SelfBuilt = later milestone
pub enum X86Translator { Rosetta, Fex { artifact: ArtifactId }, NativeArm64 }            // only Rosetta in v1
pub struct Lane { pub id: LaneId, pub family: LaneFamily, pub provider: ProviderKind,
                  pub translator: X86Translator, pub caps: LaneCaps, pub quirks: LaneQuirks }
pub struct LaneCaps {
    pub msync: bool,                       // sik, dmint [M spike 01 Q5]
    pub cx_dllpath_vars: bool,             // WINEDLLPATH_{DXMT,DXVK,D9VK,D3DMETAL,CNCD}: sik only [M Q4]
    pub macdrv_functions: bool,            // can host DXMT/D3DMetal
    pub vulkan: VulkanLoading,             // Loader (VK_DRIVER_FILES works) | DirectMoltenVk (dmint)
    pub gl_core_needs_fwd_compat: bool,    // sik [M spike 02 §8]
    pub winebus_sdl: bool,                 // sik/ups yes, dmint no [S spike 04 §4]
    pub gstreamer: Tri,                    // sik: Unknown, likely absent [M Q1]
    pub wow64_wined3d_stable: bool,        // ups: false (7BF41239, 12/26 crashes) [M Q6]
    pub min_macos: (u16, u16),             // dmint: (26, 0)
}
pub struct LaneQuirks {
    pub env: Vec<(String, String)>,        // sik: SikarugirAppWine11=1
    pub dyld_fallback: Vec<ArtifactPath>,  // sik: gcenx-11.21 lib, then /usr/lib
    pub vk_driver_required: bool,          // sik: true
}
pub struct Runtime {                       // an installed lane
    pub lane: LaneId, pub artifact: ArtifactId, pub root: PathBuf,
    pub loader: PathBuf,                   // lib/wine/x86_64-unix/wine: what shims clone
    pub ntdll: PathBuf, pub wineserver: PathBuf, pub wine_bin: PathBuf,
}

// renderer.rs
pub enum Api { D3D12, D3D11, D3D10, D3D9, D3D8, DDraw, OpenGL, Vulkan }
pub enum Bits { X86, X64 }
pub struct Renderer {
    pub id: RendererId,
    pub covers: Vec<(Api, Bits)>,
    pub artifact: Option<ArtifactId>,      // None for Wine builtins
    pub install: InstallMode,
    pub needs: RendererNeeds,              // lane caps, vulkan driver, LicenceGate, min macOS
    pub env: Vec<(String, String)>,
    pub dll_overrides: Vec<(String, DllMode)>,
    pub tier: Tier,                        // Default | Fallback | Experimental (never auto-selected)
}
pub enum InstallMode {                     // spike 02 "Implications" 1
    Builtin,                               // wined3d-GL, wined3d-VK (WINE_D3D_CONFIG), vkd3d, Apple GL
    CxPrepend { var: CxVar, dir: ArtifactPath },   // WINEDLLPATH_DXMT=... (sik), pure env
    AddPath { dir: ArtifactPath },         // plain WINEDLLPATH: new DLL names only (winemetalgl)
    PrefixLink { links: Vec<LinkSpec> },   // native PEs symlinked into system32/syswow64 + "=n,b"
    RuntimeClone { recipe: CloneRecipe },  // D3DMetal on dmint (M6+)
}
pub struct RendererChoice { pub renderer: RendererId, pub vulkan_driver: Option<ArtifactId>,
                            pub game_args: Vec<String> }   // e.g. ["-dx11"] for an engine switch

// prefix.rs: persisted as <prefix>/wintomac-prefix.toml (owned by wintomac-runtime)
pub struct Prefix {
    pub schema: u32, pub id: PrefixId, pub path: PathBuf, pub kind: PrefixKind,
    pub lane: LaneId, pub runtime: ArtifactId, pub template: Option<PrefixId>,
    pub sync: SyncMode,                    // invariant: every process in the prefix uses this
    pub links: Vec<AppliedLink>,           // PrefixLink manifest, for revert
    pub settings: PrefixSettings,
    pub created_by_user: String,           // template/user mismatch => rebuild
}
pub enum PrefixKind { Template, Game(GameId), Steam, Export { bundle_id: String } }
pub enum SyncMode { Msync, Server }        // esync exists on no lane [M Q5]
pub struct PrefixSettings {
    pub retina: bool, pub log_pixels: u32,             // HKCU\Software\Wine\Mac Driver (per prefix)
    pub option_is_alt: bool, pub command_is_ctrl: bool,
    pub z_drive: bool,                                 // false by default from M3 (§14)
    pub drives: Vec<DriveMap>,                         // e.g. G: -> install root
}

// recipe.rs: doc 05 §3 schema 1, plus doc 02 §11.3 keys merged into [graphics]
pub struct Recipe { /* match, runtime, graphics, env, env_unset, dll_overrides, winetricks,
                       registry, file_edit, launch, variant, known_issues, tested, sources */ }
pub enum Layer { Builtin, Lane, Engine(EngineKind), Recipe(RecipeId), Variant(RecipeId, u16), Learned, User }
pub struct Eff<T> { pub value: T, pub from: Layer }
pub struct EffectiveConfig {
    pub lane: Eff<LaneId>,
    pub chain: Eff<Vec<RendererChoice>>,
    pub env: Vec<(String, Eff<String>)>,
    pub dll_overrides: Vec<(String, Eff<DllMode>)>,
    pub args: Eff<Vec<String>>,
    pub registry: Vec<Eff<RegEdit>>,
    pub prefix: Eff<PrefixSettings>,
    pub needs_steam_client: Eff<bool>,
    pub probation: Eff<ProbationPolicy>,
}

// plan.rs: the single artefact a launch executes; printable with `wintomac plan`
pub struct LaunchPlan {
    pub game: GameId, pub prefix: PrefixId, pub runtime: ArtifactId,
    pub model: LaunchModel,                // DirectShim (library) | LaunchServicesStub (exports) | Bare (CLI/probes)
    pub program: PathBuf,                  // the shim's Contents/MacOS/<slug> (a loader clone)
    pub args: Vec<String>,                 // [<windows exe path>, ...game args]
    pub cwd: PathBuf,
    pub env: Vec<(String, Eff<String>)>,   // the COMPLETE environment (env -i model), with provenance
    pub renderer: RendererChoice,
    pub fallbacks: Vec<RendererChoice>,
    pub preconditions: Vec<Precondition>,  // each idempotent, executed in order
    pub watchdog: WatchdogPolicy,          // no-window timeout, probation window, hard caps for probes
    pub stdio: StdioPolicy,                // file-backed log (never pipes; see §5.4)
}
pub enum Precondition {
    Artifact(ArtifactId), Template(LaneId), PrefixReady(PrefixId), SteamClientReady,
    Links { prefix: PrefixId, renderer: RendererId }, Registry(Vec<RegEdit>), Shim(GameId),
}

// job.rs and session.rs
pub enum JobKind { EnsureArtifact(ArtifactId), SetupLane(LaneId), BuildTemplate(LaneId),
                   ProvisionSteam, InstallGame(GameId), UninstallGame(GameId), RefreshLibrary(SourceKind),
                   Export(ExportRequest), ImportD3DMetal(PathBuf), Verify(ArtifactId), Gc }
pub enum JobState { Queued, Running, Cancelling, Finished, Failed(ErrorKind), Cancelled }
pub struct JobSnapshot { pub id: JobId, pub kind: JobKind, pub state: JobState,
                         pub progress: Progress /* done/total as Number, phase label */ }
pub enum SessionPhase { Preparing, Starting, Probation, Running, Stopping, Exited(ExitInfo) }
pub struct ExitInfo { pub code: Option<i32>, pub signal: Option<i32>, pub class: ExitClass,
                      pub secs: u32, pub signatures: Vec<String> }
pub enum ExitClass { Normal, Crash, NoWindow, LauncherHandoff, Killed, SteamNotReady, Probe }
pub enum GameModeState { NotEligible, Paused, On }   // from notify key + gamepolicyd (spike 04 §1.1)
```

**Service traits** (`wintomac-types/src/api.rs`), the contracts teams build against:

```rust
#[async_trait] pub trait ArtifactStore: Send + Sync {
    async fn ensure(&self, id: &ArtifactId, cx: &JobCx) -> Result<InstalledArtifact>;
    fn get(&self, id: &ArtifactId) -> Option<InstalledArtifact>;       // path, sha, tree hash
    async fn verify(&self, id: &ArtifactId, cx: &JobCx) -> Result<VerifyReport>;
    async fn gc(&self, keep: &HashSet<ArtifactId>, cx: &JobCx) -> Result<GcReport>;
}
#[async_trait] pub trait RuntimeProvider: Send + Sync {             // seam: Prebuilt now, SelfBuilt later
    fn lanes(&self) -> Vec<Lane>;
    async fn ensure_runtime(&self, lane: &LaneId, cx: &JobCx) -> Result<Runtime>;
    fn launch_env(&self, rt: &Runtime, prefix: &Prefix) -> Vec<(String, Eff<String>)>; // quirks + sync + WINEPREFIX
}
#[async_trait] pub trait PrefixManager: Send + Sync {
    async fn ensure_template(&self, lane: &LaneId, cx: &JobCx) -> Result<Prefix>;
    async fn create(&self, kind: PrefixKind, lane: &LaneId, cx: &JobCx) -> Result<Prefix>;  // clonefile
    async fn apply_settings(&self, p: &Prefix, s: &PrefixSettings, host: &dyn WineExec) -> Result<()>;
    async fn apply_renderer(&self, p: &Prefix, r: &Renderer) -> Result<RendererApplication>; // env + links
    async fn upgrade(&self, p: &Prefix, to: &ArtifactId, cx: &JobCx) -> Result<Prefix>;      // clone-upgrade
    async fn delete(&self, p: &PrefixId, keep_saves: bool) -> Result<()>;
}
pub trait BackendSelector: Send + Sync {
    fn profile(&self, install: &Install) -> Result<ApiProfile>;       // PE scan of the exe + sibling DLLs
    fn chain(&self, prof: &ApiProfile, cx: &SelectCx) -> Vec<RendererChoice>;  // lane caps, imports, recipe, learned
    fn record(&self, key: &LearnKey, outcome: Outcome);
}
pub trait CompatDb: Send + Sync {
    fn resolve(&self, game: &GameKey, engine: Option<EngineKind>, user: &UserOverrides) -> EffectiveConfig;
    fn protondb(&self, appid: u32) -> Option<ProtonDbHint>;          // cached; fetched by a job
}
#[async_trait] pub trait Launcher: Send + Sync {
    async fn plan(&self, game: &GameId) -> Result<LaunchPlan>;
    async fn launch(&self, plan: LaunchPlan) -> Result<SessionId>;
    async fn stop(&self, s: SessionId, mode: StopMode) -> Result<()>;
    fn sessions(&self) -> Vec<SessionSnapshot>;
}
#[async_trait] pub trait SteamService: Send + Sync {
    async fn provision_client(&self, cx: &JobCx) -> Result<()>;
    async fn client_state(&self) -> SteamClientState;                // Absent|Stopped|LoginRequired|Ready{account}
    async fn ensure_client_ready(&self, show_login: bool) -> Result<()>;
    async fn signin_begin(&self) -> Result<QrChallenge>;             // M3; QR rotations arrive as events
    async fn signout(&self) -> Result<()>;
    fn downloader(&self) -> &dyn SteamDownloader;
}
#[async_trait] pub trait SteamDownloader: Send + Sync {             // Client | Steamroom | DepotDownloader
    async fn install(&self, appid: u32, target: &Path, cx: &JobCx) -> Result<SteamInstallMeta>;
}
#[async_trait] pub trait Exporter: Send + Sync {
    async fn preview(&self, game: &GameId, mode: ExportMode) -> Result<ExportPreview>;
    async fn export(&self, req: ExportRequest, cx: &JobCx) -> Result<PathBuf>;
}
pub trait LinuxRunner: Send + Sync {                                // Unsupported | SteamacHandoff | later KrunVm
    fn availability(&self) -> LinuxAvailability;
}
pub trait EventSink: Send + Sync { fn emit(&self, e: CoreEvent); }
pub struct JobCx { pub cancel: CancellationToken, pub progress: ProgressSink, pub events: Arc<dyn EventSink> }
```

---

## 5. Process and state model

### 5.1 Ownership tree

```
wintomac-app (Tauri, arm64)  or  wintomac-cli  (exactly one "owner" per prefix, enforced by flock)
└── Core (tokio multi-thread)
    ├── JobManager ─── jobs: download/extract/provision/install/export, one CancellationToken each
    ├── Supervisor (actor; the only thing that spawns Wine)
    │   ├── PrefixHost["g-steam-…"] ─ wineserver (started by us) ─ game pgid ─ game (shim loader) + Wine helpers
    │   └── SteamHost = PrefixHost["steam-cx-sik"] ─ wineserver ─ steam.exe, steamwebhelper×5, steamservice
    │                                                └── Steamworks games, launched directly into the same server
    ├── SteamService ─ auth (Keychain), library, downloader backends, localhost package server (provisioning only)
    ├── LibraryDb (SQLite, WAL) ─ games, installs, art index, learned winners, recipe cache
    └── EventBus ─ CoreEvent → EventSink (Tauri Channel | CLI printer), progress coalesced to ≤10 Hz
```

### 5.2 PrefixHost: who owns wineservers

- **Locking.**
  - **One PrefixHost per active prefix.** It holds an exclusive `flock` on `<prefix>/.wintomac.lock`, so the app, the CLI and the linked-export helper can never mutate the same prefix at once.
  - **Prefix-mutating jobs** (settings, links, upgrades) take the host's async mutex.
- **It starts the wineserver itself:** `<rt>/bin/wineserver -p<linger>`, using the env built by the one function `RuntimeProvider::launch_env`.
  - That env includes `WINEMSYNC=1` on CX lanes. A client whose sync mode differs from the server's dies with rc=1 [M spike 01 Q5], so the sync mode **cannot** diverge, because nothing else builds the env.
  - `WINESERVER` is set explicitly. A shim's `ntdll.so` is a symlink, so the relative lookup of `bin/wineserver` from it is not trusted [I, checked in WP3].
- **Helper commands** (`reg add`, `reg query`, `taskkill`) go through `WineExec::run`, which talks to the already running server: 0.35 s instead of 1.4 s [M Q2].
- **Teardown,** triggered by session end plus idle linger, or by an explicit stop:
  1. `wineserver -k`;
  2. `wineserver -w` with a 20 s cap;
  3. `killpg(SIGKILL)` on every process group we tracked;
  4. a **sweep**: list processes of our uid (`proc_listallpids`), read their env via `sysctl KERN_PROCARGS2`, and kill any with `WINEPREFIX=<this prefix>`. This is the in-product version of spike 04's `sweep.sh`.

### 5.3 Sessions

- **Spawning.** `wintomac-macos::spawn` calls `posix_spawn` with:
  - an explicit env, only what the plan lists (the `env -i` model from spike 01);
  - a neutral cwd (the game's workdir);
  - `POSIX_SPAWN_SETPGROUP`;
  - QoS class `USER_INTERACTIVE` (doc 06 §7.3);
  - fd 1/2 opened onto the session's log file.
  - Optionally, `responsibility_spawnattrs_setdisclaim`, so a game's TCC prompts are attributed to the game's shim instead of wintomac [I: private API used by terminals, resolved by `dlsym` and skipped if missing; checked in WP3].
  - `DYLD_*` variables are set directly in the spawned process's env and never pass through a SIP binary (spike 02 §2 gotcha).
- **Persisted state.** `run/sessions/<id>.json` records pid, pgid, prefix, plan hash and start time.
  - On startup, `reconcile` re-attaches with kqueue `EVFILT_PROC/NOTE_EXIT`, which works for same-user processes that are not our children, and shows "still running".
- **Game Mode and activation.**
  - Once LaunchServices lists the pid, the host calls `NSRunningApplication(processIdentifier:).activate()` [M spike 04 §1.5: activation is not automatic].
  - `GameModeState` comes from `com.apple.system.game_mode_status_changed` plus gamepolicyd log lines.
- **Concurrency.** Default `max_gui_sessions = 1`. A second Play asks "Stop X and start Y?". The Steam client does not count against the limit. There is an advanced override.

### 5.4 Stop, cancellation, crashes and logs

- **Stop,** escalating:
  1. `Graceful`: `wine taskkill /pid` (WM_CLOSE), wait 5 s;
  2. `Terminate`: SIGTERM to the game pid (gone in < 1 s [M spike 04 §1.4]);
  3. `Kill`: `wineserver -k`, then `killpg(SIGKILL)`, then a sweep.
  - Never send quit Apple Events: they need Automation consent, error −1744 [M].
- **Job cancellation.**
  - A token per job. Downloads are resumable: `.part` file + `.part.json` holding ETag, size and a sha256 midstate.
  - Extraction goes into `staging/<uuid>` and is renamed into place atomically. Cancel deletes staging.
  - Cancelling a launch means stopping the session.
- **Game crash.**
  - WineDbg is disabled twice: `winedbg.exe=d` in every plan's `WINEDLLOVERRIDES`, plus `AeDebug\Auto=0` in templates. A crash then exits in ~3 s instead of hanging [M spike 01 Q6].
  - The exit classifier produces an `ExitClass`.
  - During probation, a crash advances the renderer chain (§8). Outside probation, it raises a native notification: "<Game> quit unexpectedly. Copy diagnostics / Try another renderer".
- **Steam client crash:** one automatic restart with backoff, then the Steam status card shows an error.
- **wintomac crash or quit:**
  - Games keep running. Their stdout/stderr go to **files, not pipes**, so a dead wintomac cannot kill a game with SIGPIPE on its next log write [I].
  - Wine's own process lifetime ends the wineserver after its linger, and the next start reconciles and sweeps.
  - On a normal quit with jobs active, use `prevent_exit` plus a dialog (research 07 §5).
- **Logs:**
  - App: `tracing` → `~/Library/Logs/wintomac/wintomac.log`, rolled daily, kept 7 days. Frontend console is forwarded through the log plugin.
  - Per session: `~/Library/Logs/wintomac/sessions/<game-id>/<ts>/` holding `plan.json` (with provenance), `wine.log` (capped at 50 MB) and `result.json` (ExitInfo, Game Mode transitions, FPS summary).
  - The UI tails `wine.log` (kqueue `EVFILT_VNODE`) into a 2,000-line ring buffer.
  - `WINEDEBUG=-all` in normal runs; `err+all,fixme-all` during probation and in "verbose logging" mode.

---

## 6. Runtime and renderer provisioning

### 6.1 Manifest and pinning (`data/manifests/artifacts.toml`, WP1)

```toml
[[artifact]]
id = "runtime/sikarugir-11.0_1"
kind = "runtime"
version = "WS12WineSikarugir11.0_1"
sha256 = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e"
size = 167322744
format = "tar.xz"
root = "wswine.bundle"                    # path inside the archive that becomes the artifact root
verify = "upstream-digest"                # upstream-digest | publisher-checksum | tofu
licence = "LGPL-2.1-or-later"
source = { status = "missing" }           # blocks mirroring and redistribution (doc 01 §8); download-only
sources = [{ url = "https://github.com/Sikarugir-App/Engines/releases/download/v1.0/WS12WineSikarugir11.0_1.tar.xz", kind = "upstream" }]
```

- **The binary compiles the manifest in.** A manifest change ships as a wintomac update. A signed remote index (minisign) is an M7 option behind the same `Manifest` type.
- **Verification.**
  - Stream sha256 while downloading; refuse on mismatch; resume with HTTP Range.
  - `tofu` entries (DepotDownloader 3.4.0, DXVK-macOS 20230507, cnc-ddraw, SteamSetup.exe) are allowed, but each is flagged in `doctor` and in the diagnostics bundle.
- **Archive safety,** as INVENTORY did:
  - list entries first and reject absolute paths, `..` and symlinks whose target escapes the root;
  - extract into `store/staging/<uuid>`;
  - record a tree hash (BLAKE3 over path, mode, size and content) in `.wintomac-artifact.toml`;
  - `rename` the result into place;
  - `chmod -R a-w` it. Runtimes never write into themselves: 0 files changed [M spike 01 Q4].
- **No quarantine.** We never add or strip quarantine on our downloads. They carry `com.apple.provenance` only, so dylibs do not trigger Gatekeeper prompts [M INVENTORY].
- **Mirrors.**
  - DECISIONS says v1 downloads directly from upstream, so `sources` holds a single `upstream` entry.
  - The `mirror` kind exists in the schema. A mirror is used only when `source.status = "available"`, because the mirror must also host the corresponding source (LGPL), and only if the mirror's bytes match the same sha256.
  - Gcenx prunes old releases, so **runtime archives are kept** in `store/archives/` by default (about 480 MB, purgeable). They may be the only remaining copy.
- **Dev store import.** `wintomac store import-dev` hash-checks the spike downloads already in `~/Library/Application Support/wintomac-dev/downloads/` and adopts them, so development needs no re-download.

### 6.2 Disk layout

- **Root.** `WINTOMAC_HOME` selects the root.
  - **Debug builds default to `~/Library/Application Support/wintomac-dev/home`,** which honours the project rule that downloads go only under `wintomac-dev`.
  - Release builds use `~/Library/Application Support/wintomac`.

```
$WINTOMAC_HOME/
  config.toml                       # user settings (owned by core)
  library.sqlite                    # LibraryDb
  store/
    archives/<id>-<sha8>.<ext>      # kept upstream archives (purgeable)
    runtime/<name>-<ver>-<sha8>/    # immutable, never moved (the Rosetta AOT cache is path-keyed [M Q2])
    renderer/<name>-<ver>-<sha8>/
    tool/depotdownloader-3.4.0-<sha8>/
    addon/d3dmetal/<ver>-<sha8>/    # user-imported, unmodified, with License.rtf
    staging/                        # in-flight extractions
  templates/<lane>-<runtime-sha8>/  # settled template prefixes
  prefixes/<prefix-id>/             # APFS clones of a template (+ wintomac-prefix.toml)
  shims/<game-id>.app               # per-game shim bundles (hidden)
  steam/
    pkgcache/<build>/               # pinned Windows client packages fetched from Valve, sha2-verified
    ddhome-<account-hash>/          # DepotDownloader HOME (fallback only; deleted on sign-out)
  cache/{art,protondb,appinfo}/
  run/{sessions/*.json, core.sock}
~/Library/Logs/wintomac/
~/Library/Application Support/wintomac-exports/<bundle-id>/   # export prefixes and saves; survive "remove wintomac data"
```

### 6.3 Install, update and uninstall

- **Install:**
  1. `ensure(artifact)`;
  2. `BuildTemplate(lane)`. This cold `wineboot -i` happens **at the final path**, so it also pre-warms Rosetta's path-keyed AOT cache [M Q2].
- **Update:**
  - A new pin means a new store directory and a new template. The old runtime stays while any `wintomac-prefix.toml` references it.
  - Existing game prefixes stay on their pinned runtime until the user or a recipe opts in. Opting in runs a **clone-upgrade** (§7).
  - GC is user-initiated ("Remove unused engines") and refcount-driven.
- **Uninstall wintomac data** (Settings → Storage):
  1. stop every session and the Steam client;
  2. `lsregister -u` every shim;
  3. delete `$WINTOMAC_HOME` and `~/Library/Logs/wintomac`;
  4. delete the Keychain items.
  - Exports and their prefixes, in `wintomac-exports`, are listed for the user to keep or delete.

### 6.4 v1 artifacts and lane quirks (Sikarugir)

| Artifact | Role | sha256 (verification) | Used as |
|---|---|---|---|
| `runtime/sikarugir-11.0_1` | CX lane | `67e29fb3…200a0e` (upstream) | Wine |
| `runtime/gcenx-wine-devel-11.21` | dylib provider for sik (later also the upstream lane) | `9909b486…a0ce` (upstream) | `DYLD_FALLBACK_LIBRARY_PATH=<root>/Wine Devel.app/Contents/Resources/wine/lib:/usr/lib` |
| `renderer/moltenvk-1.4.2` | Vulkan driver | `f95765a6…024e` (upstream) | `VK_DRIVER_FILES=<root>/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json` |
| `renderer/dxmt-0.80` | D3D10/11 | `8f260e36…529d` (upstream) | `WINEDLLPATH_DXMT=<root>/v0.80` |
| `renderer/dxvk-macos-1.10.3-repack-builtin` | D3D10/11 fallback (M4) | `810b1e5c…6f00` (upstream) | `WINEDLLPATH_DXVK=<root>/…` |
| `renderer/winemetalgl-3.7.0` | OpenGL | `7eaaf6d5…ac2af` (upstream + SHA256SUMS) | `WINEDLLPATH=<root>/…/module` + PrefixLink |
| `tool/steamsetup` | Steam bootstrapper | `7d365453…2bcb` (TOFU, same bytes on 3 CDNs) | `SteamSetup.exe /S` |

- **Sikarugir launch quirks** [M spike 01 Q1, spike 02 §8]: `SikarugirAppWine11=1`, the dylib provider (which must reach **both** `wine` and `wineserver`), and a mandatory `VK_DRIVER_FILES`. Without the first, `ntdll.so` calls `_exit(1)`.
- **Trimmed `sik-deps`.**
  - The full Gcenx tree is 851 MB on disk. It is acceptable in the library because it doubles as the upstream lane.
  - Exports need a trimmed `sik-deps` instead (§12): `libinotify`, freetype + png/bz2/brotli/zlib, the gnutls stack, SDL2, the Vulkan loader and `libMacportsLegacySupport` [M Q1]. WP2 derives it on the user's machine from the verified Gcenx archive, with a sha256 per file.
- **Media is a known gap.** Sikarugir showed no GStreamer path [M Q1]. Cutscenes under Media Foundation are an early acceptance check (R12).

---

## 7. Prefix lifecycle

```
           ensure_template (1x per lane+runtime)            create (clonefile, 0.27 s [M Q6])
 (none) ───────────────────────────────▶ Template ─────────────────────────────▶ Cloned
                                                                                  │ apply_settings + apply_renderer
                                                                                  ▼
                 delete (keep_saves?) ◀── Ready ◀──────────────────────────────── Configured
                                           │  ▲
                              clone-upgrade│  │swap (atomic rename; old kept 14 days as rollback)
                                           ▼  │
                                         Upgrading (clone → wineboot -u → wtm-probe → swap)
```

- **Template build** (`wintomac-runtime::template`), under a 180 s watchdog:
  1. `wineboot -i` in `templates/<lane>-<sha8>.tmp/`.
  2. Customise:
     - `AeDebug\Auto=0` and `winemenubuilder` disabled;
     - Mac Driver keys `LeftOptionIsAlt=y`, `RightOptionIsAlt=y` (doc 06 rec 1);
     - `drive_c/users/<user>/{Desktop,Documents,Downloads,Music,Pictures,Videos}` turned from absolute symlinks into **real directories** (spike 01 Q6 point 3: privacy, and no TCC prompts);
     - from M3 on, remove the `z:` dosdevice by default (§14).
  3. `wineserver -k`; verify with `wtm-probe.exe` / `wtm-probe32.exe`, our probe built from testapps' `hello*` sources.
  4. Rename the directory into place.
- **Game prefix:**
  1. `clonefile(template)`;
  2. write `wintomac-prefix.toml`;
  3. add a `G:` drive map to the install root when the game lives outside `drive_c`;
  4. apply settings.
  - No `wineboot`: `.update-timestamp` stays valid because the clone preserves mtimes [M Q6].
- **Steam prefix:** one per lane and Steam account slot (v1: one), created from the template plus Steam provisioning (§9). `z:` is kept until the Steam client is verified without it.
- **Settings application.**
  - Registry values (Retina, LogPixels, modifier keys) are written with `reg add` through the PrefixHost **before** spawning.
  - The Mac Driver reads them once per process at startup, so per-launch writes in the shared Steam prefix act per game [I, consistent with spike 04 §2.1]. The Steam client keeps the value it started with, which is harmless.
- **Renderer application.**
  - `CxPrepend`, `AddPath` and `Builtin` are env-only.
  - `PrefixLink` symlinks native PEs from the store into `system32`/`syswow64`, moves Wine's originals to `.wintomac/displaced/`, and records `AppliedLink` entries. It is reverted before another PrefixLink renderer is applied.
  - The plan states every link as a `Precondition::Links`, so the operation is idempotent.
- **Relocation and user fix-ups:**
  - when the runtime path changes (exports), rewrite the 10–16 `Z:\<runtime>\` registry values [M Q6];
  - when the macOS user differs from `created_by_user`, rebuild the template instead of patching.
- **Snapshots.** Before any risky operation (upgrade, winetricks, a recipe's `file_edit`), take an APFS clone `prefixes/.snap/<id>-<ts>`. It costs nearly nothing and is GC'd after 14 days.

---

## 8. Backend auto-selection

### 8.1 Detection (`wintomac-detect`, WP4)

- **PE scan** with goblin over the launch exe **and** sibling DLLs (engines often import D3D from a renderer DLL). It reads:
  - the import and delay-import tables;
  - `.rdata` strings naming `d3d*`/`opengl32`/`vulkan-1`;
  - side files: `D3D12/D3D12Core.dll` and `D3D12SDKVersion` mean D3D12; `UnityPlayer.dll`; `*-Win64-Shipping.exe`; `nvngx_dlss.dll`; `steam_api(64).dll`; a `.bind` section (SteamStub); `EasyAntiCheat*`/`BEClient*`;
  - the `Machine` field.
- **Output:** `ApiProfile { apis: BTreeSet<Api>, bits, engine, drm, anticheat, engine_build_key }`. `engine_build_key` is the exe sha256, with `(TimeDateStamp, SizeOfImage)` as a cheap pre-key.

### 8.2 Default chains (spike override of the research table)

`data/selection/chains.toml` holds the spike-verified order ([spike 02 §13](../spikes/02-graphics.md)). This is v1 on the Sikarugir lane:

| API | 1st | Fallbacks (in order) | Never |
|---|---|---|---|
| D3D11/10, x64 + x86 | **DXMT 0.80** (`CxPrepend`, FL 11_1) | DXVK-macOS 1.10.3 + MoltenVK 1.4.2 (M4) → D3DMetal, x64 only, once imported (M6) | wined3d with either renderer (FL 9_3), DXVK 3.x on stock MoltenVK |
| D3D12, x64 | D3DMetal (M6, if imported) else **vkd3d (builtin) + MoltenVK 1.4.2** | the engine's DX11 switch (`-dx11` / `-force-d3d11` from engine profile) → D3D11 chain | VKD3D-Proton with Wine's dxgi |
| D3D12, x86 | **vkd3d + MoltenVK 1.4.2** | DX11 switch | D3DMetal (x64-only), VKD3D-Proton (no i386) |
| D3D9 (incl. 9Ex, FF), x64 + x86 | **wined3d-Vulkan** (`WINE_D3D_CONFIG=renderer=vulkan`) + MoltenVK 1.4.2 | wined3d-GL | DXVK d9vk on any stock MoltenVK (no `geometryShader`) |
| D3D8, DDraw | **wined3d-Vulkan** [I: tested for D3D9 only] | wined3d-GL → cnc-ddraw (2D, M6) | — |
| OpenGL (Sikarugir) | **WineMetalGL 3.7.0** | Apple GL (legacy / forward-compatible contexts only) | Apple GL for 3.2+ core contexts without the forward-compatible bit on sik |
| Vulkan, x64 + x86 | **winevulkan + MoltenVK 1.4.2** | — | MoltenVK 1.4.0 (32-bit broken), KosmicKrisp in x86_64 Wine (arm64-only) |
| Several | recipe → D3D12 if D3DMetal is ready → else the highest API with a Default-tier renderer | chain of that API | — |

- **MoltenVK 1.4.2 is part of the renderer's identity,** and it is set on every lane through `VK_DRIVER_FILES` (the Gcenx-bundled 1.4.0 breaks every 32-bit Vulkan path [M]).
- **Experimental tier is never auto-selected:** VKD3D-Proton-MacOS, DXVK 3.1.1 and d9vk on the metalsharp MoltenVK fork (AGPL plus Apple's Metal Shader Converter; not bundleable), and KosmicKrisp.
- **Precedence:** user override > recipe > learned > default chain (research 02 §11.3).

### 8.3 Probation and self-healing (M4; the slice ships the classifier and manual "Try another renderer")

- **When it applies.** A game's first run for a given `LearnKey = (game, engine_build_key, lane+runtime sha8, renderer id, vulkan driver)` is a **probation** session.
- **Failure signals:**
  - exit within 20 s with non-zero rc, or with rc 3 (abort);
  - a crash signature in `wine.log`: `Unhandled page fault`, `Unhandled exception`, `Failed to initialize DXVK`, `VK_ERROR_*`, `D3D11CreateDevice … E_FAIL`;
  - no window owned by the game pid within the recipe's `no_window_secs` (default 45 s). Windows are found with `CGWindowListCopyWindowInfo`, matching owner pid, layer and bounds, which needs no Screen Recording permission [M spike 04, `winsnap`].
- **Action on failure.**
  - Relaunch automatically with the next `RendererChoice`, at most 3 attempts, and show a toast ("DXMT crashed at start; trying DXVK").
  - The notification names the renderer. Nothing switches silently once probation is over.
- **Success.** The session runs ≥ 60 s with a window, or HUD frame lines when the HUD is on. `record(key, Win)` then writes the `learned` table, and the plan shows `Layer::Learned`.
- **Re-check.** Learned winners are invalidated when the `engine_build_key`, runtime or renderer changes, so game and engine updates re-enter probation.

---

## 9. Steam flow end to end

### 9.1 Slice (M2): the Windows client is the store and the downloader

1. **Provision** (`ProvisionSteam` job, WP5), on the Sikarugir lane, using spike 03's recipe:
   1. `clonefile(template)` → `prefixes/steam-cx-sik`.
   2. Fetch `SteamSetup.exe` from Valve's CDN (TOFU sha256 `7d365453…`) and run `/S` under a 150 s watchdog.
   3. Start a **localhost HTTP/1.1 package server** (hyper, `127.0.0.1:<random>`) that serves our pinned `data/steam/client/1792618285/steam_client_win64.manifest`.
      - The packages it names are pre-fetched from `client-update.steamstatic.com` into `steam/pkgcache/1792618285/` and verified against the manifest's `sha2`/`sha2vz`.
      - HTTP/1.0 fails [M].
   4. First `steam.exe` run with `-overridepackageurl http://127.0.0.1:<port>/ -cef-disable-gpu -cef-disable-gpu-compositing -no-cef-sandbox` and `LC_ALL=en_US.UTF-8`. Wait for `bootstrap_log.txt`: `Update complete`.
   5. Write `Steam/steam.cfg` (CRLF): `BootStrapperInhibitAll=enable`, `BootStrapperForceSelfUpdate=disable` [M: `Suppressing Steam update`].
2. **Login, done by the user.**
   - The Steam window is shown under a `Steam (Windows)` shim (Dock name instead of "wine"). The user scans the QR or types into **Valve's** UI.
   - wintomac watches `logs/connection_log.txt` and polls `reg query HKCU\Software\Valve\Steam\ActiveProcess /v ActiveUser` until it is non-zero.
   - Afterwards the client runs `-silent`.
   - Never pass `-cef-enable-debugging` on a user's machine (spike 03 Q5).
3. **Installed library.**
   - `LibrarySource::SteamClientInstalled` parses `steamapps/libraryfolders.vdf`, every `appmanifest_*.acf` (keyvalues-parser) and the prefix's `appcache/appinfo.vdf` (steam-vdf-parser v41). Accessors accept both `Str` and `I32` [M].
   - From appinfo it takes `common/oslist`, `config/launch/*` (the Windows entry: exe, args, workingdir) and `config/installdir`.
4. **Install.**
   - The "Install…" button opens the Steam client's library window. A typed appid can be sent directly with `steam.exe steam://install/<appid>`.
   - Progress comes from polling `appmanifest_<id>.acf` (`BytesDownloaded/BytesToDownload`, `StateFlags`).
5. **Launch** (§5, §8): `Precondition::SteamClientReady` starts the client if needed (`-silent`) and waits for `ActiveUser`. Then the game is spawned **directly** in the Steam prefix with:
   - the full per-game env (renderer through `WINEDLLPATH_*`, which works per process [M]);
   - `SteamAppId=<id>`, `SteamGameId=<id>`;
   - cwd set to the game's workdir.
   - Steam's overlay is not injected into processes Steam did not spawn, which avoids overlay conflicts with DXMT [I].
   - Recipe fallback: `steam.exe -applaunch <id>`, for launcher-heavy titles.
6. **Client lifecycle.** Started on demand. Stopped after 10 idle minutes with no Steamworks session (`steam.exe -shutdown`, then `wineserver -k`), which frees about 2.2 GB [M]. A "Keep Steam running" toggle overrides this.
7. **Native-Mac titles** (`oslist` contains `macos`): offer "Play in Steam for Mac" (`open steam://run/<id>`) when native Steam is installed, plus "Play Windows version instead" as an override.

### 9.2 M3: native library and downloads

1. **Sign in** (`wintomac-steam::auth`, our own ~150 lines of reqwest):
   1. `BeginAuthSessionViaQR` with `platform_type=1` (keyless [M]);
   2. render `challenge_url` as an SVG QR code (the `qrcode` crate) and push rotations as `SteamEvent::Qr`;
   3. `PollAuthSessionStatus` every `interval`;
   4. store the refresh token in the **Keychain** (`wintomac-macos::keychain`). Access tokens stay in memory.
   - The SteamID comes from the JWT `sub`, and `GenerateAccessTokenForApp` with `renewal_type=1` keeps the refresh token alive.
2. **Library:** `IPlayerService/GetOwnedGames?access_token&steamid&include_appinfo=1&include_played_free_games=1`.
   - Handle HTML 401 bodies [M].
   - Fallback: steam-vent CM `Player.GetOwnedGames` with the same refresh token. Last resort: the installed-only list from 9.1.
   - Enrichment: `IStoreBrowseService/GetItems` in batches of 50 (platforms, Deck category, **hashed** art). Cached in SQLite with a 24 h TTL; art lives in `cache/art`, served by the `wtm://art/` URI scheme.
3. **Classify** with `pick_build` (mac > windows > linux) and show badges.
4. **Download.**
   - Default: **steamroom-client** `with_refresh_token(<same token>)`, so no extra scan. It writes into `steamapps/common/<installdir>` of the Steam prefix.
   - `installdir` and `buildid` come from steamroom's PICS. The acf writer (porting `spikes/steam/write_acf.py`) produces `appmanifest_<id>.acf` with `StateFlags 4` and `InstalledDepots`.
   - Fallbacks in order:
     - DepotDownloader 3.4.0 (`-qr -remember-password` once, with `HOME=steam/ddhome-<hash>`; "Access token was rejected" means re-scan);
     - then `steam://install` through the client.
   - Whether the client adopts an install it did not download is unverified. It is attended gate S2's first item; if adoption fails, the client download becomes the default.
5. **DRM routing** after install:
   - The post-install scan sets `Drm`. Steamworks and SteamStub games run in the Steam prefix.
   - DRM-free games get **their own prefix** with `G:` mapped to the install dir and no `z:`. That enables per-game prefix settings and standalone export.
   - The Windows Steam login is then needed only at the first Steamworks launch (lazy).
6. **Updates, cloud saves and DLC** stay with the client: "Update" sends `steam://install/<id>`.
   - **Uninstall:** stop the client, delete `common/<installdir>` and the acf, and delete the game's prefix if it has one (offering to keep saves).

### 9.3 Attended gates (the user signs in; Claude never touches login fields)

- **S1 (start of M2, ~30 min)**, spike 03 Q5 sections A and D:
  - QR login in the Wine client, including the effect of the 62-second CM drop;
  - `-silent` re-login without UI;
  - `ActiveUser` as the readiness signal;
  - a Steamworks handshake with a direct exe launch (Spooky's Jump Scare Mansion 356670);
  - the same exe in a different prefix (expected to fail);
  - `-applaunch` as a fallback.
- **S2 (start of M3, ~30 min)**, sections B and C:
  - our QR flow, token `aud` claims, and `GetOwnedGames` on a public and then a private profile;
  - steamroom logon with the same token and one depot download;
  - acf adoption;
  - revocation.
- **Environment for both:** native macOS Steam closed; WindowServer watched with `log stream` for `Clearing datagram` floods; every run under a watchdog.

---

## 10. Linux-only games

- **`pick_build`** never chooses Linux while a Windows or Mac build exists (DECISIONS). Linux-only titles are about 15–20, roughly 0% by playtime (research 04 §1).
- **M3:** `LinuxRunner::availability()` returns one of:
  - `Unsupported`: badge "Linux-only, not supported yet";
  - `SteamacHandoff`: steamac is installed (found by bundle ID or path), so the badge is "Open in steamac". The hand-off interface is checked against steamac's docs at M3 [I].
- **Later (M-Linux):** `KrunVm`, a separate `wintomac-vm` helper. It links libkrun `stable-1.19.x` with steamac's patch queue and runs ARM64 SteamOS, downloaded by the user after accepting the EULA, plus FEX, and Venus → MoltenVK/KosmicKrisp (research 04 §Recommendations 3).
  - It plugs in as a third `LaunchModel` (`Vm`) and a `LibrarySource` for the Linux depot (steamroom with `-os linux`).
  - Nothing in v1 depends on it.

---

## 11. Compat DB and recipe engine, including ProtonDB

- **Schema:** doc 05 §3 (schema 1) is canonical, with doc 02 §11.3's keys folded into `[graphics]`: `chain`, `vulkan_driver`, `game_args`, `[graphics.dxmt]`, `[graphics.dxvk]`, `[graphics.d3dmetal]`.
  - Additions from the spikes:
    - `[runtime] needs_z_drive`;
    - `[graphics] vendor_override` (adapter strings vary by backend [M spike 02 implication 7]);
    - `[probation] no_window_secs`;
    - `[launch] model = "direct" | "applaunch"`.
- **Engine.**
  - **Layers**, applied in order: built-in defaults → lane defaults (e.g. sik `SikarugirAppWine11`) → engine profile (`data/recipes/engines/{unity,unreal4,unreal5,source}.toml`) → recipe → matching `[[variant]]` → learned → user.
  - **Provenance.** Each value in `EffectiveConfig` is an `Eff<T>` that records its layer. `wintomac plan` and the game detail "Why?" popover both print it.
  - **Matching:** by Steam appid, optionally narrowed by `exe_sha256` / buildid range. `[[tested]]` entries older than the current runtime or renderer pin mark the recipe "stale".
  - **Declarative only.** No scripts. winetricks verbs come from an allowlist (M6), with pinned payload hashes.
  - **Distribution in v1:** recipes are compiled into the binary from `data/recipes/` by a `build.rs` that validates them, with `wintomac recipe lint` running in `xtask ci`. A signed fetched `recipes.json` is M7.
  - **Slice recipes:** `global.toml`, `steam-client.toml` (args and env above), plus one recipe per acceptance game, created as they are tested.
- **ProtonDB (M3).**
  - The live summary endpoint is fetched from Rust only, as a job (CORS blocks the webview).
  - ETag cache in `cache/protondb/<appid>.json`, 7-day TTL, a token bucket of ≤ 1 request per second.
  - Shown as a "Linux/Proton hint" badge. It is never an input to backend selection.
  - The ODbL side-car built from `bdefore/protondb-data` comes in M6 and is shipped as a separate attributed file.
- **protonfixes import (M6):** an AST converter in `tools/protonfixes-import/` turns umu-protonfixes (BSD-2) into recipes with `rating = "untested"`. Third-party Python is never executed.
- **Anti-cheat (M6):** recipe `known_issues` flags plus a post-download PE scan (`EasyAntiCheat_*`, `BEClient*`) warn **before the first launch**. A pre-download data source (AreWeAntiCheatYet) is evaluated in M6, including its licence.

---

## 12. `.app` export (M5)

Both modes reuse `wintomac-launch::shim`, the same generator that makes the library shims: Info.plist keys, icon, loader clone, `ntdll.so` symlink, inside-out ad-hoc `codesign`, and `lsregister -f`. Exports add the stub.

### 12.1 Standalone (default for DRM-free games, DECISIONS)

```
<Game>.app/Contents/
  Info.plist                 # CFBundleExecutable=<slug> (the stub), io.github.dsgallups.wintomac.game.<slug>,
                             # games category, LSSupportsGameMode, GCSupportsGameMode, NSHighResolutionCapable,
                             # LSMinimumSystemVersion 15.0, NSMicrophoneUsageDescription, NSLocalNetworkUsageDescription
  MacOS/<slug>               # wintomac-stub (arm64, ~320 KB)
  MacOS/wine                 # clonefile of the runtime loader
  MacOS/ntdll.so -> ../Resources/wine/lib/wine/x86_64-unix/ntdll.so   (relative)
  Resources/wine/            # clonefile of the runtime (≈0 B allocated on the same APFS volume [M spike 04])
  Resources/deps/            # clonefile of trimmed sik-deps
  Resources/renderers/<id>/  # clonefile of the chosen renderer(s) and MoltenVK
  Resources/template/        # clonefile of the settled template prefix
  Resources/game/            # clonefile of the game files (DRM-free only)
  Resources/launch.toml      # frozen plan: env, args, overlays as ${BUNDLE}-relative paths
  Resources/AppIcon.icns     # PE RT_GROUP_ICON → Tahoe squircle → icns (Steam art fallback)
  Resources/LICENSES/        # Wine/LGPL notices, DXMT, MoltenVK, WineMetalGL licences; source pointers
```

- **D3DMetal is excluded by default.** An export of a D3DMetal game falls back to its next renderer (DXMT or vkd3d), as the research decided.
- **Stub behaviour:**
  1. **Login-relaunch guard:** if system uptime is under 60 s, or the launch was a session restore, show "Resume <Game>?" through `CFUserNotificationDisplayAlert` (CoreFoundation only, no AppKit) [M spike 04 §1.6].
  2. **First run, or after the bundle moved:** clone `Resources/template` and `Resources/game` into `~/Library/Application Support/wintomac-exports/<bundle-id>/`, then rewrite the `Z:\<runtime>` registry values [M Q6].
  3. Then a "prepare" boot with the alert "Preparing <Game> (first launch, ~15 s)". It pays the path-keyed Rosetta AOT cost once [M Q2: +8–14 s on sik].
  4. A bounded wait (≤ 1.5 s) for gamepolicyd to identify the stub, then 50 ms more.
  5. `exec` the bundle's own `MacOS/wine` with the frozen env. This is model M1, proven to reach Game Mode **on** [M].
  - stdout/stderr go to `~/Library/Logs/wintomac/exports/<bundle-id>/`.
- **Export job:**
  1. assemble in a staging directory next to the destination (same volume, so clones work);
  2. sign ad hoc, inside-out;
  3. `codesign --verify --strict`;
  4. rename to the destination;
  5. run the prepare step from the **final** path;
  6. `lsregister -f`.
  - Locally created bundles carry no quarantine, so no Gatekeeper prompt [M research 06 §10.5].

### 12.2 Linked (default for Steamworks/SteamStub games, DECISIONS)

- **Bundle contents:** the stub, the loader clone, and an `ntdll.so` symlink to the **stable store path** of wintomac's runtime (still warm in the AOT cache), plus `launch.toml` with `mode = "linked"` and `game = "steam:<appid>"`. 2–5 MB.
- **Stub flow:**
  1. guard;
  2. identification wait;
  3. `exec` `$WINTOMAC_HOME/store/bin/wintomac-cli launch --in-place <game>`. The CLI is copied to a stable store path at install time, so the export does not depend on where `wintomac.app` lives.
- **`launch --in-place`:**
  - if the wintomac app is running, it asks it over `run/core.sock` to prepare preconditions (Steam client ready, links, registry) and return the plan;
  - otherwise it runs the preconditions itself, starting the Steam client detached;
  - then it `exec`s the bundle's loader clone with the plan's env, keeping the export's LaunchServices identity across the exec chain [M: identity survives exec, spike 04 §1.3].
- **Override.** A user may export a Steamworks game as standalone. The runtime is then embedded, but the game still needs wintomac's Steam prefix and a logged-in client, and the export dialog says so.

---

## 13. Tauri UI screens and IPC contract

### 13.1 Screens (S = in the M2 slice)

| Screen | Contents | When |
|---|---|---|
| Setup | System checks; "Setting up the game engine" with one combined progress bar and plain wording (no "Wine"/"prefix"); a Rosetta install prompt if missing (the user confirms Apple's licence; we never accept it for them) | **S** |
| Library | Grid (TanStack Virtual) with art, search, filters (Installed / All / Windows / Mac / Linux-only), badges (renderer, recipe rating, ProtonDB hint, anti-cheat, "Plays in Steam for Mac") | **S** (installed only) → 3 (full) |
| Game detail | Play / Stop / Install / Update / Uninstall; status; chosen renderer with a "Why?" provenance popover; settings (renderer override, Retina, Cmd→Ctrl, frame cap, HUD); log tail; Export | **S** (Play/Stop/logs) → 4 |
| Now playing | Running game, Game Mode on / paused / not eligible, FPS from the HUD log, Stop | 4 (S: Stop only) |
| Steam | Windows client state (not installed / stopped / sign-in needed / ready), "Show Steam window", "Keep Steam running"; wintomac QR sign-in (our SVG QR) and sign-out | **S** (client) → 3 (QR) |
| Downloads | Job queue, progress, cancel | 3 (S: the setup job only) |
| Add game | Pick an exe or installer (dialog plugin, so no TCC prompt); runs in a new prefix | 3 / 6 |
| Settings | Storage (usage, remove unused engines, remove all data), engines (installed, verify), D3DMetal import wizard, advanced (lanes, max sessions, verbose logs), diagnostics | 4 → 6 |
| Export dialog | Standalone / linked (with the default explained), destination, icon preview, size estimate | 5 |
| Controller test | Live XInput/DirectInput view via `wtm-probe --input` | 4 |

### 13.2 IPC contract (`app/src-tauri/src/commands/*.rs` → `wintomac-core` facade)

- **Rules** (spike 05): every command is `async` and returns `Result<T, IpcError{kind,message}>`; bindings are generated by tauri-specta rc.26; `export_typescript_bindings` + `svelte-check` run in `xtask ci`.
- **Event bus.** One re-subscribable event-bus `Channel<CoreEvent>`. `subscribe` returns a `Snapshot`, and job and session state lives in Rust.
- **Plugins:** single-instance (first), dialog, opener, notification, window-state, log. No shell, fs or http.

| Command | Signature (Rust) | Slice |
|---|---|---|
| `app_info` | `() -> AppInfo` | S |
| `subscribe` | `(on_event: Channel<CoreEvent>) -> Snapshot` | S |
| `setup_status` / `setup_start` | `() -> SetupStatus` / `() -> JobId` | S |
| `library_list` | `(filter: LibraryFilter) -> Vec<GameSummary>` | S |
| `game_detail` | `(id: GameId) -> GameDetail` (includes `EffectiveConfig` provenance) | S |
| `game_launch` | `(id: GameId, opts: LaunchOptions{renderer: Option<RendererId>}) -> SessionId` | S |
| `session_stop` | `(id: SessionId, mode: StopMode) -> ()` | S |
| `session_log_tail` | `(id: SessionId, on_line: Channel<LogLine>) -> ()` | S |
| `game_install` / `game_uninstall` | `(id: GameId) -> JobId` | S (client path) |
| `game_settings_set` | `(id: GameId, patch: GameSettingsPatch) -> GameDetail` | 4 |
| `steam_status` | `() -> SteamStatus` | S |
| `steam_client_show` | `() -> ()` (shows the login/library window) | S |
| `steam_signin_begin` / `steam_signin_cancel` / `steam_signout` | `() -> QrChallenge` / `() -> ()` / `() -> ()` | 3 |
| `job_cancel` / `jobs_list` | `(id: JobId) -> ()` / `() -> Vec<JobSnapshot>` | S |
| `local_game_add` | `(path: String) -> GameId` (path came from the Rust-side dialog) | 3 |
| `export_preview` / `export_start` | `(id, mode) -> ExportPreview` / `(req: ExportRequest) -> JobId` | 5 |
| `d3dmetal_import` | `(dmg: String) -> JobId` | 6 |
| `diagnostics_bundle` | `(scope: DiagScope) -> String` (path) | 4 |
| `reveal` | `(what: RevealTarget) -> ()` (opener plugin, allowlisted targets only) | S |
| `engines_list` / `engine_verify` / `storage_usage` / `gc_start` | … | 4 |

```rust
pub enum CoreEvent {                          // serde(tag="type"), camelCase
    Job(JobEvent),                            // Started{id,kind} | Progress{id,done,total,phase} | Finished | Failed{kind,msg} | Cancelled
    Session(SessionEvent),                    // Phase{id,phase} | Window{id} | GameMode{id,state} | Fps{id,avg_x100,p99_x100} | FallbackAdvanced{id,from,to,reason}
    Library(LibraryEvent),                    // Changed{ids} | Refreshed{source}
    Steam(SteamEvent),                        // ClientState{state} | Qr{svg, expires_in} | SignedIn{persona} | SignedOut
    Notice(Notice),                           // user-facing toast text + severity
}
```

- **Art** is served over the async URI scheme `wtm://art/<game>/<kind>`, so images never cross JSON IPC.
- **Steam appids are `u32`.** Sizes and timestamps are `u64` with `specta(type = Number)`.

---

## 14. Security model

**Stated plainly in docs and in the UI: Wine is not a sandbox.** Windows games run with the user's privileges and can make native syscalls. The goals are to keep untrusted bytes out, to limit accidental reach, and to avoid surprise TCC prompts.

| Threat or surface | Control |
|---|---|
| **Untrusted downloads** (runtimes, renderers, tools, Steam client) | Fetched only from manifest-pinned upstream URLs over HTTPS. sha256 checked before extraction; the archive's paths are checked; extracted into staging, then the store is made read-only. TOFU entries are flagged. Steam client packages are verified against Valve's own `sha2` values. Nothing is ever fetched from a URL found on a web page or in tool output |
| **Wine's `Z:` drive exposes `/`** | From M3, templates and game prefixes have **no `z:`**. Games reach their files through `C:` (inside the prefix) or a `G:` map to the install dir. The recipe key `needs_z_drive` restores `z:` per game. The Steam prefix keeps `z:` until S2 verifies the client without it. This is defense in depth against games or launchers that scan every drive, which would otherwise reach `~` and trigger TCC prompts. It is not a security boundary |
| **Shell folders** (`Documents`, `Desktop`, `Downloads` symlinked into the real `~`) | Replaced with real directories inside the prefix [M spike 01 Q6.3]. Games then never touch TCC-protected folders. "Reveal saves" opens them in Finder |
| **TCC prompts and their attribution** | Shim Info.plists carry `NSMicrophoneUsageDescription` and `NSLocalNetworkUsageDescription`. Without them, voice-chat and LAN-discovery games are denied or killed [I]. With responsibility disclaim [I], a prompt names the game, and its grant is not added to wintomac. D3DMetal import and "Add game" use the file dialog (powerbox), so wintomac never needs Downloads access |
| **Steam credentials** | wintomac never shows a password field. QR only; Valve's own UI for the Windows client. The refresh token lives in the Keychain; access tokens stay in memory. Native Steam token files, `local.vdf`, `localconfig.vdf` and `userdata` are never read. DepotDownloader's unencrypted `account.config` sits in an isolated HOME that is deleted on sign-out. `-cef-enable-debugging` is used only in CI, never on a logged-in user's machine |
| **Localhost package server** | Bound to 127.0.0.1 on a random port, running only during provisioning. It serves only files whose sha2 matches the pinned manifest, then shuts down |
| **`run/core.sock`** (linked exports → app) | A UNIX socket with mode 0600 in a 0700 directory. The peer's uid is checked with `getpeereid`. It exposes one verb, `prepare_launch <game-id>`, and returns a plan; it never executes caller-supplied commands |
| **IPC from the webview** | Typed commands only. No shell, fs or http plugins. Paths come from Rust-side dialogs; `reveal` targets come from an enum. CSP: `default-src 'self' wtm: ipc:` |
| **Recipes** | Declarative data, no scripts. winetricks verbs allowlisted with pinned payload hashes (M6). The remote recipe index (M7) is signed with minisign |
| **Exports shared with others** | A recipient's copy is quarantined, so they need "Open Anyway" (macOS 15+). An export that embeds Sikarugir cannot meet the LGPL source obligation while that source is missing, so the export dialog warns "for this Mac only; do not redistribute" (R1) |
| **D3DMetal** | Imported unmodified from the user's DMG, mounted read-only with `-nobrowse`, signature checked with `codesign --verify -R 'anchor apple'`, with `License.rtf` kept beside it. Never auto-downloaded or bundled, never included in exports by default |
| **Privilege** | No helper tools and no root. No system settings are changed. Rosetta installation is the user's action |

---

## 15. Diagnostics

- **Per session:** `plan.json`, with the effective config and the layer of every value, the artifact ids and sha8s, and the env with secrets redacted. Also `wine.log`, and `result.json` (ExitInfo, the probation decision, Game Mode transitions, FPS summary).
- **The "Copy diagnostics" bundle** (zip):
  - the last 3 sessions of the game;
  - `doctor` output;
  - macOS and hardware info;
  - the store integrity report;
  - Steam client log excerpts: `bootstrap_log.txt`, `connection_log.txt`, `webhelper.txt`. Only state lines are kept; account names are redacted.
  - The home path, username, SteamIDs and tokens are redacted by one shared redactor with unit tests.
- **`wintomac doctor`** checks:
  - Rosetta present; macOS version; disk space;
  - re-verify store tree hashes; template health (via `wtm-probe`);
  - **leaked Wine processes** (the sweep in report mode);
  - a WindowServer `Clearing datagram buffer` flood in the last 10 minutes (`log show`);
  - Screen Recording, Accessibility and Automation state, read without prompting.
- **Live:**
  - The HUD toggle sets `MTL_HUD_ENABLED=1 MTL_HUD_LOG_ENABLED=1`. Frame lines arrive on stderr [M spike 02 §1] and are parsed into avg/p99 every 2 s; Apple GL emits none.
  - Game Mode state, and the renderer actually loaded (DXVK log files; `+loaddll` in verbose mode).

---

## 16. Testing strategy (runnable on this Mac)

| Layer | What | How | Gate |
|---|---|---|---|
| **Unit** (every crate) | Manifest parsing, sha and tree hash, archive path safety (malicious tar fixtures), recipe layering and provenance, selection tables (insta snapshots over `testapps/bin/*.exe` used as PE fixtures plus synthetic import tables), `launch_env` (sync invariant, lane quirks, DYLD), plan snapshots, VDF/acf (synthetic fixtures, no real user files), acf writer round trip, auth flow (httpmock: QR rotation, 401 HTML body), job manager (paused tokio clock), redactor, stub spec parser | `cargo nextest run` (default members, ~2 s warm) | every commit |
| **Contract** | Each service trait has a mock in `wintomac-types::testing`. The facade is tested end to end with mocks | nextest | every commit |
| **UI** | Store reducers, `mockIPC`, out-of-order Channel delivery (spike 05 §4b), component render | `npm test`, `svelte-check`, bindings drift test | every commit |
| **Wine integration** (`wintomac-it`, `#[ignore]`) | From a seeded dev store: template build; clone; `wtm-probe` x64/x86; `d3d11tri` auto-selects DXMT (assert `feature_level=11_1`, `adapter=Apple M4 Max`); `d3d9tri32` → wined3d-VK; `d3d12tri` → vkd3d; `gltri` → WineMetalGL; `vktri32` → MoltenVK 1.4.2; msync (`synctest` µs bounds); `crashtest.exe` exits in < 5 s classified `Crash`; `nowindow.exe` → `NoWindow`; shim identity (`lsappinfo` bundle ID, gamepolicyd `Found game`) windowed; teardown leaves 0 processes for the prefix | `cargo xtask it` = nextest with `--run-ignored only`, test group `wine` max-threads=1, every test under a Rust watchdog with a `wineserver -k` drop guard | before every WP merge |
| **E2E, no account** | Real Windows games: Xonotic 0.8.6 (GL), vkQuake 1.37.0 + LibreQuake (Vulkan), Godot 4.7.2 + godot-benchmarks (`--rendering-driver d3d12` and `vulkan`), UZDoom 5.0.3 + Freedoom. Each gets a recipe with scripted args, frame-count exit, and a log check | `cargo xtask e2e` (windowed; fullscreen cases take the GUI lock) | each milestone |
| **E2E, Steam (attended)** | S1/S2 checklists (§9.3), then Fallout Shelter 588430, Spooky's Jump Scare Mansion 356670, Alien Swarm 630, Ghostrunner Demo 1249200, Aperture Desk Job 1902490 (the API of each is confirmed by `wintomac detect` after install) | user signs in; Claude runs `wintomac` CLI and app | M2, M3, M4 |
| **Perf** | `wintomac bench <game>`: 1 warm-up + 3 runs; cold and warm shader cache reported separately; HUD log avg/p50/p99/GPU ms. **Refuses** while `CGSSessionScreenIsLocked=1` or the window is occluded [M spike 04 §3.2]. Gate: median fps −7% or stutter +25% vs `bench/baselines/*.json` | `cargo xtask bench` (attended or locally scheduled, never during other GUI tests) | M4+, every runtime or renderer pin change |

**Harness rules** (lessons from the freeze, the user's crash and spike 05 §8)

- **Lock path.** Expand `$HOME`: `until mkdir "$HOME/Library/Application Support/wintomac-dev/gui.lock" …`. The literal `"~/..."` path in the brief does not expand, so processes using it do not actually share the lock (spike 02 §12).
- **Proposed extension: a `wine.lock`.** Any **windowed** Wine GUI run from any worktree also takes `wine.lock`, so parallel teams never have Wine GUI clients from several prefixes alive at once. That combination is the only one the freeze evidence implicates. `wintomac-it` takes it automatically.
- **No perl `alarm` wrapper in product code.** Watchdogs live in Rust. Shell harnesses that still need perl use `exec { $ARGV[0] } @ARGV or die`.
- **Leak check.** Every test ends with `doctor --leaks`, which must report 0. The Wine Steam client is never left running unattended.

---

## 17. Risk register

| # | Risk | L / I | Mitigation | Trigger, owner |
|---|---|---|---|---|
| R1 | **Sikarugir source is missing (LGPL)**, so no mirror, and exports that embed it cannot be redistributed by anyone | H / H | v1 downloads directly from upstream (no distribution by us). The export dialog warns. Ask Gcenx for the sources. Fallback lane: dappermint (macOS 26+ only, no licence file). The self-built CX lane milestone ends the dependency | Source still absent at M5 → pull M-SelfWine forward; WP2 |
| R2 | **Windows Steam client: CEF breakage, forced updates, CM refusing old builds** | M / H | Pinned build through the localhost package server plus `steam.cfg`. A local nightly "boot to login" check (CDP screenshot in CI only). Bump the pin only after S1-style validation | Login window missing or CM refuses → bump the pin; WP5 |
| R3 | **QR login in the Wine client disturbed by the 62-second CM drop; `-silent` re-login unverified** | M / H | Gate S1 on day 1 of M2. The password field in Valve's UI is the user's fallback | S1 fails → keep the window visible, document the retry; WP5 |
| R4 | **acf adoption after an external download fails** | M / M | Client download (`steam://install`) is the proven-shape fallback and the M2 default | S2 → choose the default; WP5 |
| R5 | **`GetOwnedGames` rejects the QR token or misses private profiles** | M / M | steam-vent CM `Player.GetOwnedGames` with the same token, then the installed-only list | S2; WP5 |
| R6 | **steamroom-client is young (one maintainer)** | M / M | DepotDownloader fallback (+1 scan), then client download. Vendoring or forking is allowed (MIT/Apache) | Logon or download failure in S2; WP5 |
| R7 | **WindowServer freeze with several Wine GUI clients alive** | L / **Critical** | One game at a time by default, supervisor sweep, WineDbg off, watchdogs, `wine.lock` in tests, a `doctor` flood check, no unattended Steam client in tests | Any flood or hang → stop all runs and collect forensics; WP3, WP9 |
| R8 | **Shim (M2 launch model) untested with Sikarugir's loader** (verified on dappermint only) | M / M | WP3 checks it on day 1. Fallbacks: a stub that waits then `exec`s (M1); then a bare spawn (no Game Mode, still playable) | Shim not identified on sik; WP3 |
| R9 | **Sikarugir lacks GStreamer**, so Media Foundation cutscenes are black | M / M | Acceptance includes a game with intro videos. Try a GStreamer provider via the deps path. A recipe can move a DRM-free game to the upstream lane (M6). Steamworks games are stuck on the Steam prefix's lane, so the fallback there is a second Steam prefix on dappermint | First failing title; WP2 |
| R10 | **Rosetta ends with macOS 27; D3DMetal has no arm64 build** | H (2027) / H | `X86Translator` seam; ARM64+FEX lane needs Developer ID (revisit 2027); nothing requires notarization | Apple announcement / macOS 28 beta; architect |
| R11 | **D3DMetal licence (beta, terminable) and GPTK 4 still beta** | M / L | Guided import only; DXMT and vkd3d cover D3D11 and D3D12 without it | Licence change → `LicenceGate` flips; WP4 |
| R12 | **Rosetta AOT cache is path-keyed**: exports pay +8–14 s on first launch and again if moved | H / L | Prepare step + "Preparing…" alert; the stub detects a moved bundle | — ; WP7 |
| R13 | **macOS reopens a game into fullscreen after a crash or forced reboot** | M / M | Stub uptime/restore guard + `disableRelaunchOnLogin`; library shims are not LaunchServices-launched | Seen once [M]; WP7 |
| R14 | **macOS refuses activation**, so the game sits paused behind other apps | M / L | wintomac calls `NSRunningApplication.activate()` | — ; WP3 |
| R15 | **Removing `z:` breaks installers or launchers** | M / L | `needs_z_drive` recipe key; the Steam prefix keeps `z:` until verified | First report; WP2/WP6 |
| R16 | **tauri-specta stalls on rc.26** while Tauri moves on | L / M | Move the exact triple together; fallback to ts-rs + hand-written wrappers | Tauri minor bump breaks it; WP8 |
| R17 | **Unofficial Steam interfaces and terms** (QR auth, `GetOwnedGames` with a user token, DepotDownloader, ProtonDB endpoint) | M / M | Minimal, user-initiated, rate-limited calls; no API key embedded; every path has a fallback | Breakage → fallback path; WP5/WP6 |
| R18 | **Disk:** Steam prefix ~2 GB, engines ~1.5 GB, kept archives ~0.5 GB | H / L | Storage screen, GC, archive purge, APFS clones for prefixes | — ; WP1 |
| R19 | **The upstream lane's 32-bit wined3d crashes** (7BF41239) | H / L (lane unused in v1) | `wow64_wined3d_stable=false` routes such titles away | M6; WP4 |

---

## 18. Milestones and work packages (parallel teams, disjoint ownership)

- **Process.** Each WP is one team in one git worktree:
  - `git worktree add ../wintomac-wpN -b wpN-<name> main`.
  - A team edits **only** the paths it owns (§3).
- **Contract changes.**
  - Changes to `wintomac-types`, `wintomac-core` wiring, `Cargo.toml` and `wintomac-cli/src/main.rs` are **contract changes**. The integrator (INT, the architect role) makes them on `main`, and every worktree rebases.
  - WPs request them through `docs/design/contract-changes.md`, an append-only log owned by INT.
- **Milestone merges.** Each milestone is merged into `main` locally after its gate passes. Nothing is pushed (DECISIONS).
- **Stubs.** Every crate ships a stub implementation at M0 (returning `Err(NotImplemented)`), so the facade, the CLI and the app compile and run from day 1, and teams build against mocks.

### 18.1 Work packages

| WP | Team | Owns | Consumes (contract) | Provides |
|---|---|---|---|---|
| **WP0** Contracts & skeleton | INT | `Cargo.toml`, `rust-toolchain.toml`, `.cargo/`, `crates/wintomac-types/**`, `crates/wintomac-core/src/**`, `crates/wintomac-core/migrations/0001_core.sql`, `crates/wintomac-cli/src/main.rs`, `crates/wintomac-macos/src/lib.rs`, every crate's initial stub, `docs/design/contract-changes.md`, `xtask/` (until handed to WP9 at the end of M0) | — | Compiling workspace, traits and types from §4, mocks, `xtask ci`, CLI dispatch with stub subcommands |
| **WP1** Store & provisioning | A | `crates/wintomac-store/**`, `data/manifests/**`, `crates/wintomac-cli/src/cmd/store.rs` | `ArtifactStore`, `JobCx` | Resumable verified downloads, safe extraction, content store, tree hashes, `import-dev`, GC |
| **WP2** Runtime & prefixes | B | `crates/wintomac-runtime/**`, `data/lanes/**`, `data/renderers/**`, `crates/wintomac-cli/src/cmd/runtime.rs`, `crates/wintomac-it/tests/runtime_*.rs` | `ArtifactStore` (mock until WP1 lands), `WineExec` | `RuntimeProvider` (sik lane + quirks), `PrefixManager` (templates, clone, settings, `InstallMode` application, clone-upgrade, drive maps), trimmed `sik-deps` (M5) |
| **WP3** Launch & supervision | C | `crates/wintomac-launch/**`, `crates/wintomac-macos/src/{spawn,gamemode,activate,windows,activity,lsregister,codesign,screen,procs}.rs`, `crates/wintomac-cli/src/cmd/run.rs`, `crates/wintomac-it/tests/launch_*.rs` | `RuntimeProvider`, `PrefixManager`, `BackendSelector`, `CompatDb` (mocks) | `Launcher`, Supervisor and PrefixHost, sessions, watchdog, exit classifier, log capture, shim generator, `LaunchModel::{DirectShim, Bare}` (M2) and `LaunchServicesStub` (M5), `core.sock` (M5) |
| **WP4** Detection & selection | D | `crates/wintomac-detect/**`, `data/selection/**`, `crates/wintomac-core/migrations/0300_learned.sql`, `crates/wintomac-cli/src/cmd/detect.rs`, `crates/wintomac-it/tests/select_*.rs` | Lane and renderer data (read-only) | `BackendSelector`: PE scan, engine/DRM/anti-cheat detection, chains, learned winners, probation policy (M4) |
| **WP5** Steam | E | `crates/wintomac-steam/**`, `data/steam/**`, `crates/wintomac-macos/src/keychain.rs`, `crates/wintomac-core/migrations/0100_steam.sql`, `crates/wintomac-cli/src/cmd/steam.rs`, `crates/wintomac-it/tests/steam_*.rs` | `Launcher`/PrefixHost (for the client), `PrefixManager` | `SteamService`, package server, VDF/acf, `LibrarySource::{SteamClientInstalled, SteamOwned}`, `SteamDownloader::{Client, Steamroom, DepotDownloader}`, QR auth |
| **WP6** Compat | F | `crates/wintomac-compat/**`, `data/recipes/**`, `tools/protonfixes-import/**`, `crates/wintomac-core/migrations/0200_compat.sql`, `crates/wintomac-cli/src/cmd/recipe.rs` | Schema types | `CompatDb`: layering + provenance, engine profiles, recipe lint, ProtonDB (M3), importer and side-car (M6) |
| **WP7** Export & stub | G | `crates/wintomac-export/**`, `crates/wintomac-stub/**`, `data/export/**`, `crates/wintomac-core/migrations/0400_export.sql`, `crates/wintomac-cli/src/cmd/export.rs`, `crates/wintomac-it/tests/export_*.rs` | `launch::shim`, `PrefixManager`, `ArtifactStore` | `Exporter`, stub (guard, prepare, identification wait, exec), icon pipeline |
| **WP8** App UI | H | `app/**` | IPC contract §13, `wintomac-core` facade | Screens, bindings, `wtm://art`, notifications |
| **WP9** Test infra & perf | I | `crates/wintomac-it/src/**`, `testapps/**` (moved from `spikes/testapps`, plus `crashtest`, `nowindow`, `wtm-probe`), `bench/**`, `xtask/**` (from the end of M0), `crates/wintomac-cli/src/cmd/doctor.rs` | everything, read-only | Harness, locks, fixtures, e2e runner, bench and gates, `doctor` |

### 18.2 Milestones (calendar days with ~9 parallel teams; each ends with a local merge to `main`)

| Milestone | Days | WPs active | Exit gate |
|---|---|---|---|
| **M0 Contracts** | D0–D1 | WP0 (others read the contracts and write test plans) | `cargo xtask ci` green; `wintomac --help` lists every subcommand; app builds `--bundles app` and shows a mocked library |
| **M1 Local exe plays** | D1–D5 | WP1, WP2, WP3, WP4, WP9; WP6 (schema + layering); WP5 (Steam prefix provisioning + VDF, no login); WP8 (screens on mocks) | `wintomac run testapps/bin/d3d11tri.exe` auto-selects DXMT and passes; the 5 API testapps pass via auto-selection on sik (x64 + x86 where verified); crash and no-window tests are classified correctly; `doctor --leaks` = 0; Xonotic, vkQuake and Godot (d3d12, vulkan) play windowed (attended look) |
| **M2 Steam playable (THE SLICE)** | D5–D10 | WP5 (client service, installed library, client install, direct launch), WP3 (shims, activation, Game Mode state), WP8 (setup / library / detail / Steam screens), WP6 (Steam client + acceptance recipes), WP2/WP4 hardening | Gate S1 passed; from the **UI**, the user installs (via Valve's window) and plays Fallout Shelter, Spooky's Jump Scare Mansion and Alien Swarm; Dock shows the game name; Game Mode **on** in fullscreen; Stop works; Steam idle-stops; 0 leaks. **First playable.** |
| **M3 Native library & downloads** | D10–D17 | WP5 (QR, owned library, art, steamroom + acf, DepotDownloader fallback, DRM routing), WP2 (game prefixes, no `z:`, `G:` maps), WP4 (DRM detection), WP6 (ProtonDB hints), WP8 (library grid, QR, downloads, Add game exe), WP3/WP5 (Linux label + steamac hand-off) | Gate S2 passed; library count matches the Steam client's; install from wintomac without opening Steam's window; ≤ 2 sign-ins lifetime; a DRM-free game runs in its own prefix with no `z:` |
| **M4 Feels native** | D17–D24 | WP3 (probation, auto-fallback, HUD stats, diagnostics bundle), WP4 (learned winners), WP2 (Retina, modifier keys, controllers via SDL), WP9 (bench + baselines, `doctor`), WP8 (settings, now-playing, controller test), WP6 (more recipes); add DXVK-macOS fallback | No-account E2E suite passes unattended; bench baselines recorded; an injected DXMT failure auto-falls back to DXVK; a controller is detected (attended) |
| **M5 Export** | D24–D31 | WP7 (standalone + linked, stub, icons), WP3 (LaunchServicesStub model, `core.sock`, `launch --in-place`), WP2 (trimmed sik-deps, relocation fix-ups), WP8 (export dialog) | A standalone DRM-free export runs with `$WINTOMAC_HOME` renamed away; a linked Steamworks export starts Steam and the game; both reach Game Mode on; moving the `.app` triggers the prepare step |
| **M6 Breadth** | D31+ | D3DMetal import (WP2/WP4/WP8), upstream and dappermint lanes (WP2), cnc-ddraw (WP2), winetricks allowlist + protonfixes import + ProtonDB side-car + anti-cheat flags (WP6), installer flow (WP3/WP8) | Each feature behind its seam; acceptance tier extended with Ghostrunner Demo, FFXVI Demo (D3D12), Desk Job |
| **M7 Hardening** | — | Locally scheduled nightly run of the no-account tier, signed remote recipe index, runtime update flow, Tauri updater (needs a signing-key decision) | — |
| **Later** | — | M-Linux (libkrun), M-SelfWine (CX from CrossOver sources), M-ARM64 (FEX, 2027) | §19 |

**Critical path to first playable:** WP0 → WP1 (ensure artifacts) → WP2 (sik runtime + template) → WP3 (PrefixHost + shim) → WP5 (Steam client + direct launch) → WP8 (three screens). WP4 and WP6 are needed only in minimal form for M2, which leaves them slack to harden.

---

## 19. Open items and deferred decisions: seams

DECISIONS.md lists **no open items** (re-checked before writing). The table covers the decisions it defers, plus the research blockers that would change the design. Each row names the seam and what changes per option.

| Item | Seam | Option → what changes |
|---|---|---|
| **Self-built CX Wine** (DECISIONS: a later milestone) | `RuntimeProvider` + `ProviderKind::SelfBuilt`; a lane is data in `data/lanes/cx-self.toml` | **Prebuilt (v1):** artifacts from Sikarugir/Gcenx. **Self-built:** a build recipe (CrossOver sources + our patches) produces an artifact with `source.status = "available"`. This unlocks mirroring and redistributable exports (R1). No change to prefix, launch or selection code; templates are rebuilt per new runtime sha automatically |
| **Apple Developer Program / ARM64+FEX lane** (revisit 2027) | `X86Translator::{Rosetta, Fex, NativeArm64}` on `Lane`; `LaneCaps.min_macos`; `LicenceGate` on renderers | **Stay ad hoc:** Rosetta lanes only, gated to macOS 15–27; macOS 28 shows "Rosetta unavailable" for unsupported titles. **Join:** add a `arm64-fex` lane artifact (Developer-ID signed, `cross-architecture-support` entitlement), and arm64-only renderers (KosmicKrisp, Metal-native) become eligible via `covers`/`needs`. D3DMetal stays x86_64-only (`needs.translator = Rosetta`). The shim/stub do not change, because the loader clone comes from whatever lane is selected |
| **D3DMetal distribution** | `LicenceGate::{UserImport, AutoDownload, Bundled}` on the D3DMetal renderer; `JobKind::ImportD3DMetal` | **Guided import (v1, decided):** user DMG → verified copy. **If Apple's licence later allows auto-download:** add a manifest artifact whose `sources` require explicit user consent; the selection code is unchanged. **Bundled:** never in v1; exports keep `exclude_licence_gated = true` |
| **Export semantics override** (DECISIONS: user may override) | `ExportMode::{Standalone, Linked}` + `ExportPolicy::default_for(drm)` | DRM-free → Standalone; Steamworks/SteamStub → Linked. Override standalone-for-Steamworks embeds the runtime but keeps `Precondition::SteamClientReady` via `core.sock`/CLI; override linked-for-DRM-free produces a 2–5 MB bundle that needs wintomac |
| **Windows Steam client pinning** (Steam mechanism is "our choice") | `SteamClientPolicy::{Pinned(build), FollowValve}` in `data/steam/steam-client.toml` | **Pinned (default):** package server + `steam.cfg`; upgrades after validation. **FollowValve:** no `steam.cfg`, no override URL; fragility returns (R2). Downgrade path documented (remove `package/steam_client_win64.{manifest,installed}`) |
| **Library and download mechanisms** (our choice; minimise sign-ins) | `LibrarySource`, `SteamDownloader` | Client-only (M2: 1 sign-in) → wintomac QR + steamroom (M3: 2) → DepotDownloader fallback (3) → later `lsteamclient` bridge to native Steam (1; needs a Steamworks SDK licence review). Each is a new impl behind the same traits |
| **Linux-only approach** (our choice) | `LinuxRunner`, `LaunchModel::Vm` (future) | Label (v1) → steamac hand-off (M3) → libkrun VM (M-Linux) |
| **Sikarugir provenance unresolved** (research blocker) | Lane data, with the CX family abstracted | Default lane switches to dappermint (`min_macos` 26.0, `cx_dllpath_vars = false`, so renderers fall back to `PrefixLink`/`RuntimeClone` modes) or to self-built CX. The selection table is per lane family, so chains stay valid |

---

## Appendix A: launch environment reference (Sikarugir lane, M2)

A Steamworks D3D11 game in the Steam prefix, as `wintomac plan steam:588430` would print it (paths shortened; `$S` = store, `$P` = prefix):

```
HOME=/Users/<u>  USER=<u>  LOGNAME=<u>  TMPDIR=<per-user tmp>  LANG=en_US.UTF-8          # Builtin
PATH=$S/runtime/sikarugir-11.0_1-67e29fb3/bin:/usr/bin:/bin:/usr/sbin:/sbin              # Builtin
WINEPREFIX=$P/steam-cx-sik                                                              # Builtin
WINESERVER=$S/runtime/sikarugir-11.0_1-67e29fb3/bin/wineserver                          # Builtin [I]
WINEDEBUG=-all                                                                          # Builtin (err+all,fixme-all in probation)
SikarugirAppWine11=1                                                                    # Lane [M]
DYLD_FALLBACK_LIBRARY_PATH=$S/runtime/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib:/usr/lib   # Lane [M]
VK_DRIVER_FILES=$S/renderer/moltenvk-1.4.2-f95765a6/MoltenVK/MoltenVK/dynamic/dylib/macOS/MoltenVK_icd.json            # Lane [M]
WINEMSYNC=1                                                                             # Prefix sync invariant [M]
WINEDLLPATH_DXMT=$S/renderer/dxmt-0.80-8f260e36/v0.80                                   # Renderer dxmt-0.80 [M]
WINEDLLOVERRIDES=winemenubuilder.exe=d;winedbg.exe=d;d3d11,dxgi,d3d10core=b             # Builtin + Renderer [M]
SteamAppId=588430  SteamGameId=588430                                                   # Steam
program = $WINTOMAC_HOME/shims/steam-588430.app/Contents/MacOS/fallout-shelter                 # DirectShim (loader clone)
args    = ["C:\\Program Files (x86)\\Steam\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"]
cwd     = $P/steam-cx-sik/drive_c/Program Files (x86)/Steam/steamapps/common/Fallout Shelter
```

Other renderers change only their own lines:
- **wined3d-VK:** `WINE_D3D_CONFIG=renderer=vulkan`.
- **vkd3d:** nothing extra.
- **WineMetalGL:** `WINEDLLPATH=$S/renderer/winemetalgl-3.7.0-7eaaf6d5/…/module`, `opengl32=n`, plus the `Links` precondition.
- **DXVK-macOS (M4):** `WINEDLLPATH_DXVK=…`, `d3d11,d3d10core=b`.
- **D3DMetal (M6):** `WINEDLLPATH_D3DMETAL=…/redist/lib/wine`, `CX_APPLEGPTK_LIBD3DSHARED_PATH=…/external/libd3dshared.dylib`, `WINEESYNC=1`, and the D3DMetal path prepended to `DYLD_FALLBACK_LIBRARY_PATH`.

## Appendix B: dev-loop rules for every team

- **Build the app** with `npm run tauri build -- --bundles app` or `npm run tauri dev`, and run it from `target/release/bundle/macos/wintomac.app`. No team builds a DMG.
  - If a Finder "drag wintomac into Applications" window appears, it comes from an old DMG build. Close it; nothing needs to be dragged.
  - Copying into `/Applications` is needed only for deep-link tests (M5+). That is the user's action, on request.
- **Data root:** debug builds use `WINTOMAC_HOME=~/Library/Application Support/wintomac-dev/home`. Seed it with `wintomac store import-dev` (no network).
- **Locks:** fullscreen runs take `gui.lock`; any Wine GUI run takes `wine.lock` (proposed, §16). Use `$HOME`, never a quoted `~`.
- **Cleanup:** after any manual Wine run, run `wineserver -k` with the matching `WINEPREFIX`, then `wintomac doctor --leaks`.
- **No credentials, ever:** stop at any Steam or Apple login screen and hand over to the user.
- **Use a fast build profile** while iterating: `[profile.release-fast]` (thin LTO, codegen-units 16; 8 s rebuild vs 33 s, spike 05 §5b).
