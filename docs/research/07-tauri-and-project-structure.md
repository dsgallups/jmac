# 07: Tauri v2 and project structure

Status: research, 2026-11-01. Scope: the app shell (Tauri), the Cargo/npm workspace layout, IPC and background jobs, wine process supervision, the frontend stack, testing, bundling/signing, and the Rust crate picks.

How to read the labels: **[V]** means checked today against the cited source (crates.io and npm version numbers were pulled from their registry APIs on 2026-11-01). **[I]** means my inference or recommendation, not yet checked by a prototype.

---

## 1. Version snapshot (2026-11-01)

| Component | Version (date) | Notes |
|---|---|---|
| `tauri` | **2.12.5** (2026-10-21) [V] crates.io | MSRV 1.90; "stable − 3" policy ([Tauri 2.12 blog, 2026-09-26](https://tauri.app/blog/tauri-2.12/)) [V] |
| `tauri-build` / `tauri-cli` / `@tauri-apps/cli` | 2.7.4 / 2.12.4 / 2.12.4 [V] | npm `latest` = 2.12.4, `next` = 3.0.0-alpha.5 [V] |
| `@tauri-apps/api` | 2.12.4 (2026-10-14) [V] | |
| Tauri **3.0.0-alpha.5** | 2026-10-14 [V] ([GitHub releases](https://github.com/tauri-apps/tauri/releases/tag/tauri-v3.0.0-alpha.0)) | MSRV 1.95. Adds `tauri-runtime-cef` (Chromium runtime, pins `cef =151.8.1`) ([docs.rs](https://docs.rs/crate/tauri-runtime-cef/latest/source/Cargo.toml.orig)) [V]. There is no announced v3 stable date [V: none found on the [blog](https://tauri.app/blog/)] |
| Dev toolchain | rustc 1.99.1, Node 24.15.0, Xcode 27.2 [V: checked on this machine] | |

**Decision [I]:** build on **Tauri 2.12.x**. Do not start on the v3 alpha. The v3 changes we have seen so far are mechanical: the resources and ACL changes in the [3.0.0-alpha.0 notes](https://github.com/tauri-apps/tauri/releases/tag/tauri-v3.0.0-alpha.0) [V]. Section 2's layout keeps the Tauri surface thin so a later migration stays cheap.

## 2. Cargo workspace layout

```
wintomac/
├── Cargo.toml                # virtual workspace (replaces today's single package)
├── rust-toolchain.toml       # channel = "1.99"  (reproducible builds)
├── crates/
│   ├── wintomac-core/        # lib. NO tauri dep. All domain logic.
│   │   └── src/{paths, config, jobs, download, archive, runtimes, prefix,
│   │            launch (supervisor), pe, steam, recipes, export, events}.rs
│   ├── wintomac-cli/         # bin "wintomac": clap + indicatif over core (headless, scripting, CI)
│   └── wintomac-stub/        # tiny bin: launcher placed inside exported standalone game .apps
├── app/                      # Tauri desktop app = SvelteKit frontend + src-tauri
│   ├── package.json  vite.config.ts  svelte.config.js  src/  static/
│   └── src-tauri/            # package "wintomac-app"
│       ├── Cargo.toml  build.rs  tauri.conf.json  Info.plist  Entitlements.plist
│       ├── capabilities/default.json   icons/   binaries/ (stub, copied by build script)
│       └── src/{main.rs, lib.rs, commands/*.rs, bridge.rs (core events → IPC)}
├── recipes/                  # per-game fix recipes (data, TOML), loaded by core
└── docs/
```

Why this shape [I]:
- **The core has no Tauri dependency.** The CLI, the stub and tests then share exactly the same code paths. CI enforces the rule: fail if `cargo tree -p wintomac-core -e normal | grep -q tauri`.
- **`wintomac-stub` is its own crate.** Exported game .apps need a small native `Contents/MacOS/<Game>` binary. It reads an embedded or adjacent TOML launch spec, sets the env and execs wine. Keeping it small (no reqwest, no tokio) keeps every exported app light. The Tauri app ships it as an `externalBin` named `wintomac-stub-aarch64-apple-darwin`; the target-triple suffix is required ([sidecar docs](https://v2.tauri.app/develop/sidecar/), [config schema](https://schema.tauri.app/config/2)) [V].
- **`app/src-tauri` is a workspace member** but is left out of `default-members`. A plain `cargo test` at the root then never needs a built frontend [I: `generate_context!` expects `frontendDist` to exist].

```toml
# /Cargo.toml (sketch)
[workspace]
resolver = "3"
members = ["crates/*", "app/src-tauri"]
default-members = ["crates/wintomac-core", "crates/wintomac-cli", "crates/wintomac-stub"]

[workspace.package]
edition = "2024"
rust-version = "1.90"          # = Tauri 2.12 MSRV

[workspace.dependencies]       # single source of versions; members use `x.workspace = true`
tokio = { version = "1.54.1", features = ["rt-multi-thread", "macros", "process", "fs", "sync", "time", "io-util"] }
# ... see §11

[profile.release]
codegen-units = 1
lto = true
strip = true
opt-level = 3                  # see §10 on size; do NOT set panic = "abort" (see below)

[profile.release.package.wintomac-stub]
opt-level = "z"
```

The Tauri size guide recommends `panic = "abort"` ([size docs](https://v2.tauri.app/concept/size/)) [V]. **Do not adopt it [I].** A long-running supervisor should survive a panic in one job, and tokio turns a panic in a spawned task into a `JoinError` only under unwind.

## 3. Core API shape (Tauri-agnostic)

- **Paths [I]:** data lives in `~/Library/Application Support/wintomac/` (`runtimes/`, `prefixes/<id>/`, `downloads/` (partials), `cache/art/`, `library.sqlite`, `config.toml`). Logs go to `~/Library/Logs/wintomac/`. Hard-code these for macOS, or use `dirs` 7.0.0.
- **Events [I]:** the core defines `enum CoreEvent { Job(JobEvent), Session(SessionEvent), Library(LibraryEvent) }` (serde, tagged) and a `trait EventSink: Send + Sync { fn emit(&self, e: CoreEvent) }`. The CLI implements it with indicatif; the app implements it with an IPC Channel (§4). The core coalesces progress to at most ~10 Hz per job, so neither sink floods.
- **Jobs [I]:** a `JobManager` (held in `Arc`, `tokio::spawn` per job) owns a `tokio_util::sync::CancellationToken` per job and a `watch` snapshot of all job states. Its operations are `start(JobSpec) -> JobId`, `cancel(id)`, `list() -> Vec<JobSnapshot>`. Prefix-mutating jobs take a per-prefix `tokio::sync::Mutex`, because one wineserver serves one prefix.
- **Errors:** use `thiserror` 2.0.21 in the core and `anyhow` 1.0.104 only in the CLI [I].

## 4. IPC: commands, events, channels

Verified behaviour ([calling Rust, updated 2026-06-08](https://v2.tauri.app/develop/calling-rust/)) [V]:
- **Non-async commands run on the main thread** unless marked `#[tauri::command(async)]`. Async commands run via `async_runtime::spawn`. **Rule for us:** every command is `async` [I].
- Async commands cannot borrow (`&str`, `State<'_>`) unless they return `Result`. **Rule:** always return `Result<T, IpcError>` [I].
- Errors must implement `Serialize`. The docs show the `thiserror` + manual `Serialize` pattern. Use it to send `{kind, message}` so the UI can branch on `kind`.
- Large binary payloads (icons, screenshots) should return `tauri::ipc::Response` rather than JSON.

Events vs channels ([calling the frontend, updated 2026-09-09](https://v2.tauri.app/develop/calling-frontend/)) [V]:
- **Events** (`Emitter::emit`, `emit_to`, `emit_filter`) are JSON-only and evaluate JS under the hood. They are "not designed for low latency or high throughput", sit outside the capabilities system, and async listeners can see them out of order.
- **Channels** (`tauri::ipc::Channel<T>`, created in JS with `new Channel<T>()` + `onmessage`) are fast and ordered. Tauri itself uses them for download progress and child-process output.

Recommended pattern [I]:
1. **One long-lived event-bus channel.** At startup the frontend calls `subscribe(onEvent: Channel<CoreEvent>) -> Snapshot`. The bridge stores the channel and replaces it on each call, so a webview reload simply re-subscribes. The returned snapshot (jobs, running sessions) rebuilds UI state. **Job state lives in Rust, never only in the webview.**
2. **Per-call channels** only for streams scoped to a single interaction, e.g. tailing a game's log in a details pane.
3. **Plain events** only for rare app-wide signals: deep-link received, update available.
4. **Artwork** is served through a custom async URI scheme (`wtm://art/<appid>/<kind>`) backed by `cache/art/`, using [`Builder::register_asynchronous_uri_scheme_protocol`](https://docs.rs/tauri/2.12.5/tauri/struct.Builder.html). Large images then never cross JSON IPC. A simpler alternative is the asset protocol (`protocol-asset` feature [V: listed in tauri 2.12.5 features]) with a tight scope.
5. **Typed bindings:** `tauri-specta` **=2.0.0-rc.26** with `specta =2.0.0-rc.26` and `specta-typescript =0.0.13`. These are the exact versions rc.26 requires [V: crates.io deps; specta 2 has been RC since 2024, rc.26 released 2026-10-21]. Pin with `=`. If the RC churns, fall back to `ts-rs` 12.0.1 (stable) plus hand-written `invoke` wrappers [I].

## 5. Background jobs and supervising wine

**Downloads and installs** run as core jobs (§3). The Tauri command only calls `JobManager::start` and returns a `JobId` at once. Progress flows over the event-bus channel. On `RunEvent::ExitRequested`, if jobs are active, call `api.prevent_exit()` and ask the user [I]. Partial downloads stay resumable (§11).

**Game sessions [I, confirm with a prototype]:** *(00-digest cross-check: doc 06 §7.3/§9 argues for launching through LaunchServices and a per-game bundle, which gives the game app-level QoS, a Dock identity and a chance at Game Mode. That trades away the pid and pipes this section relies on. The Game Mode prototype decides; a likely compromise is that the core spawns the per-game stub, and the stub `exec`s Wine and writes logs to a known file.)*
1. **Spawn** from the core with `tokio::process` wrapped by `process-wrap` 10.0.1, using `ProcessGroup::leader()` ([process-wrap README](https://github.com/watchexec/process-wrap)) [V for API]. Pipe stdout/stderr to a per-launch log file plus an in-memory ring buffer (last ~2k lines) for the UI. Set `WINEPREFIX`, the backend env (DXVK/D3DMetal/DXMT, chosen elsewhere) and `WINEDEBUG`.
2. **End-of-session detection.** Launchers (steam.exe, game bootstrappers) often exit while the game keeps running, so waiting on the child pid is not enough. After the child exits, run `wineserver -w` for that prefix. It "wait[s] until the currently running wineserver terminates", and the server lingers about 3 s by default (`-p`) ([wineserver(1)](https://man.archlinux.org/man/wineserver.1.en)) [V].
3. **Stop.** `wineserver -k` picks the instance by `WINEPREFIX` and sends SIGINT, then SIGKILL ([wineserver(1)](https://man.archlinux.org/man/wineserver.1.en)) [V]. Fall back to `nix::sys::signal::killpg` on our process group.
4. **Quitting the launcher does not kill games.** Do not use `KillOnDrop`. Write `prefixes/<id>/session.json` (pids, start time) and on startup reconcile with `sysinfo` 0.40.1 to show "still running" [I].
5. **App Nap.** While a job or session is active, hold `NSProcessInfo beginActivityWithOptions:NSActivityUserInitiated` via `objc2-foundation` 0.3.2. Apple says user-initiated activities are not deferred or napped ([Energy Efficiency Guide](https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/PrioritizeWorkAtTheAppLevel.html)) [V, archived doc].

## 6. Tauri plugins

Versions are Rust crate / npm package, both checked 2026-11-01 [V]. Every plugin listed has a 3.0.0-alpha line too; stay on 2.x.

| Plugin | Version | Use? | Why [I unless cited] |
|---|---|---|---|
| single-instance | 2.5.5 | **Yes** | It must be registered **first** ([docs, 2026-08-28](https://v2.tauri.app/plugin/single-instance/)) [V]. Enable its `deep-link` feature [V: crate features] |
| dialog | 2.8.4 / 2.8.4 | **Yes** | Pick an installer .exe or a game folder, import a GPTK/D3DMetal folder, confirm prompts |
| opener | 2.7.2 / 2.7.2 | **Yes** | Open ProtonDB/store URLs, "Reveal in Finder". Replaces `shell.open` |
| notification | 2.8.0 / 2.8.0 | **Yes** | "Download finished" and "Game crashed". No macOS notes in the docs ([docs](https://v2.tauri.app/plugin/notification/)); behaviour when ad-hoc signed is unverified |
| window-state | 2.5.0 / 2.5.0 | **Yes** | Remember window size and position |
| log | 2.10.1 / 2.10.1 | **Yes** (feature `tracing` [V]) | Forward frontend `console` output into the same tracing pipeline |
| deep-link | 2.6.3 / 2.6.3 | **Phase 2** | `wintomac://launch/<id>` from exported apps and web. On macOS the scheme must be configured statically and can only be tested on a bundled app in `/Applications` ([docs, 2026-06-15](https://v2.tauri.app/plugin/deep-linking/)) [V] |
| updater + process | 2.14.1 / 2.4.0 | **Phase 2** | Updates must be signed with a Tauri minisign key, which cannot be disabled (`TAURI_SIGNING_PRIVATE_KEY`). macOS artifact is `.app.tar.gz` + `.sig`; static `latest.json` on GitHub Releases works ([docs](https://v2.tauri.app/plugin/updater/)) [V]. This key is separate from Apple signing |
| shell | 2.6.0 | **No** | Exposes process spawning to JS. Wine is spawned by the core (§5), testable from the CLI |
| fs, http, store | 2.7.1, 2.8.3, 2.5.0 | **No** | The frontend gets no raw filesystem or network access; everything goes through typed commands. Config is TOML owned by the core and shared with the CLI |

Capabilities: list only the commands we use, and set `build.removeUnusedCommands: true` to strip the rest ([size docs](https://v2.tauri.app/concept/size/)) [V].

## 7. Frontend framework

| Criterion | **Svelte 5 + SvelteKit** | React 19 | Solid |
|---|---|---|---|
| Current version [V npm] | svelte 5.57.3, @sveltejs/kit **3.1.1** (3.0.0 stable 2026-10-01) | react 19.3.1 | solid-js 1.9.18, @solidjs/start 2.1.0 |
| Runtime and bundle | compiled, small runtime | largest runtime | tiny, fine-grained |
| High-rate progress updates | `$state` runes are fine-grained; no memo work | needs memoization or `useSyncExternalStore` discipline | best in class |
| Tauri docs | dedicated SvelteKit guide ([docs](https://v2.tauri.app/start/frontend/sveltekit/)) [V] | Vite guide | Vite guide |
| Ecosystem (headless UI, virtual lists) | bits-ui 2.20.3, @tanstack/svelte-virtual 3.13.51 [V] | largest | smallest |
| Familiarity for code-generating agents | good | best | weakest |

**Pick: Svelte 5 + SvelteKit 3 in SPA mode [I].** The UI is a library grid, detail pages, settings and a jobs drawer, all fed by a stream of Rust events. Svelte's runes make "patch one job's progress at 10 Hz" trivial and cheap without React's memoization tax. SvelteKit adds file routing and layouts at no runtime cost in static mode. React is the safe runner-up if we put more weight on agent familiarity. Solid wins on raw performance but trails on ecosystem.

Setup ([Tauri SvelteKit guide](https://v2.tauri.app/start/frontend/sveltekit/)) [V]: `@sveltejs/adapter-static` (4.0.1) with `fallback: 'index.html'`; `export const ssr = false` in `src/routes/+layout.ts`; `frontendDist: "../build"`. Kit 3 needs Vite 8 and Node 22+, and drops `$app/stores` in favour of `$app/state` ([digest](https://releases.sh/collections/frontend-frameworks/digest/2026-07-06)) [V, secondary source]. **Pin TypeScript 6.0.3:** Kit 3.1.1 declares peer `typescript ^6.0.0`, while npm `latest` is TS 7.0.2 [V npm].

## 8. Vite setup

Based on the [Tauri Vite guide (2026-09-03, "accurate as of Vite 8")](https://v2.tauri.app/start/frontend/vite/) [V]:

```ts
// app/vite.config.ts
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
const host = process.env.TAURI_DEV_HOST;
export default defineConfig({
  plugins: [sveltekit()],
  clearScreen: false,                       // keep Rust errors visible
  server: { port: 5173, strictPort: true, host: host || false,
            hmr: host ? { protocol: 'ws', host, port: 1421 } : undefined,
            watch: { ignored: ['**/src-tauri/**'] } },
  envPrefix: ['VITE_', 'TAURI_ENV_*'],
  build: { target: 'safari18',              // [I] WKWebView tracks the OS; macOS 15 ⇒ Safari 18
           minify: !process.env.TAURI_ENV_DEBUG, sourcemap: !!process.env.TAURI_ENV_DEBUG },
});
```

Versions [V npm]: vite 8.3.5, @sveltejs/vite-plugin-svelte 7.3.1, vitest 5.0.5, svelte-check 4.7.8. The guide's default target is `safari13`. Raise it to match `minimumSystemVersion` (§9) [I].

## 9. Building, bundling, signing, window styling

```jsonc
// app/src-tauri/tauri.conf.json (macOS-relevant excerpt)
{
  "productName": "wintomac", "identifier": "io.github.dsgallups.wintomac",
  "build": { "frontendDist": "../build", "devUrl": "http://localhost:5173",
             "beforeDevCommand": "npm run dev", "beforeBuildCommand": "npm run build",
             "removeUnusedCommands": true },
  "app": { "windows": [{ "label": "main", "title": "wintomac", "width": 1280, "height": 800,
      "titleBarStyle": "Overlay", "hiddenTitle": true, "trafficLightPosition": { "x": 18, "y": 22 },
      "transparent": true,
      "windowEffects": { "effects": ["sidebar"], "state": "followsWindowActiveState" } }] },
  "bundle": { "active": true, "targets": ["app", "dmg"], "icon": ["icons/icon.icns"],
    "externalBin": ["binaries/wintomac-stub"],
    "resources": { "../../recipes/": "recipes/" },
    "macOS": { "signingIdentity": "-", "hardenedRuntime": false,
               "minimumSystemVersion": "15.0", "entitlements": "./Entitlements.plist",
               "infoPlist": "./Info.plist" } }
}
```

Verified config facts ([schema](https://schema.tauri.app/config/2)) [V]:
- `titleBarStyle` is one of `Visible | Transparent | Overlay`.
- `trafficLightPosition` requires `Overlay` + `decorations: true`.
- `windowEffects.effects` covers macOS materials (`sidebar`, `underWindowBackground`, `hudWindow`…) plus **`liquidGlassRegular` / `liquidGlassClear` on macOS 26+**.
- `app.macOSPrivateApi` is a no-op from 2.12.1, because those APIs are always on.
- `hardenedRuntime` defaults to `true`; `minimumSystemVersion` defaults to `"10.13"`.
- `infoPlist` and `entitlements` take paths. A `src-tauri/Info.plist` is merged with the generated one ([bundle docs](https://v2.tauri.app/distribute/macos-application-bundle/)) [V].
- Overlay title bars need a `data-tauri-drag-region` element for dragging ([window customization](https://v2.tauri.app/learn/window-customization/)) [V].

Signing and distribution:
- **Ad-hoc:** `"signingIdentity": "-"` (or `APPLE_SIGNING_IDENTITY`). The docs note that code signing is required for apps from the Internet on Apple Silicon. Ad-hoc signing still forces users to approve the app in Privacy & Security ([macOS signing docs, 2026-05-17](https://v2.tauri.app/distribute/sign/macos/)) [V].
- **Gatekeeper:** since macOS 15 the Control-click override is gone. Users must use System Settings → Privacy & Security → "Open Anyway" ([AppleInsider](https://appleinsider.com/articles/24/08/06/apple-removes-control-click-option-for-skipping-gatekeeper-in-macos-sequoia)) [V]. README instructions should cover that and `xattr -dr com.apple.quarantine`.
- **Homebrew:** Homebrew planned to stop supporting casks that fail Gatekeeper from 2026-09-01 ([brew#20755](https://github.com/Homebrew/brew/issues/20755)) [V for the plan; whether it shipped is unverified]. Expect a third-party tap at best.
- **`hardenedRuntime: false` [I]:** without notarization, hardened runtime brings no benefit. Its library validation can also refuse ad-hoc-signed dylibs if we ever bundle any. Turn it back on together with a Developer ID.

Runtimes and resources [I]:
- **Never bundle Wine, DXVK, MoltenVK or D3DMetal in wintomac.app.** Download them at runtime into Application Support. This keeps the .app small, avoids re-signing on every runtime update, and respects the D3DMetal licence (see the GPTK research doc). Files our own process downloads with reqwest get no quarantine xattr unless we opt in with `LSFileQuarantineEnabled` [I: confirm in a prototype].
- **Bundle only** recipes (data) and the stub. Tauri 3 changes dev-time resource resolution: no copying, resources are read from source paths ([3.0.0-alpha.0 notes](https://github.com/tauri-apps/tauri/releases/tag/tauri-v3.0.0-alpha.0)) [V]. Use `app.path().resource_dir()` and never assume a layout.

Exported standalone game .app [I]:
1. Build the bundle in Rust: `Info.plist` via `plist`, `.icns` from the exe icon (§11), stub copied to `Contents/MacOS/`, and launch spec plus a prefix symlink or copy in `Resources/`.
2. Run `/usr/bin/codesign --force --sign - <App>`.
3. Base-system tools are present without Xcode: `codesign`, `iconutil`, `sips`, `hdiutil`, `ditto` [V: checked in `/usr/bin` on this Mac].
4. For new icons, Tauri merged Icon Composer `.icon` → `Assets.car` support (needs actool ≥ 26) ([PR #14671](https://github.com/tauri-apps/tauri/pull/14671)) [V merged; which release shipped it is unverified]. Ship `.icns` as the fallback.

Build commands [I]:
- Install `@tauri-apps/cli` 2.12.4 as a pinned devDependency. Run `npm --prefix app run tauri build -- --target aarch64-apple-darwin --bundles app,dmg`.
- Arm64 only; no universal binary needed for an Apple Silicon product.
- The DMG step drives Finder via AppleScript for its layout, so run CI on a GUI-capable macOS runner or use `--bundles app` and build the DMG with `hdiutil` [I].

## 10. App size

Tauri uses the system WKWebView, so no browser engine ships with the app ([Vite guide: "WebKit on macOS"](https://v2.tauri.app/start/frontend/vite/)) [V]. Expected `wintomac.app` is about 10–25 MB [I estimate: Rust core with reqwest/rustls/aws-lc, image, SQLite, plus a roughly 1 MB SPA]. Set a CI budget (fail above 40 MB) and track it per PR. A CEF runtime (v3 alpha) would add a whole Chromium; avoid it unless WKWebView proves insufficient [I]. Size levers: `lto`, `codegen-units = 1`, `strip`, `removeUnusedCommands` ([size docs](https://v2.tauri.app/concept/size/)) [V].

## 11. Rust crates (latest stable on crates.io, checked 2026-11-01) [V versions]

| Need | Crate(s) and version | Notes |
|---|---|---|
| Async runtime | `tokio` 1.54.1, `tokio-util` 0.7.20, `futures-util` 0.3.34 | `CancellationToken`, `ReaderStream` |
| HTTP + resumable downloads | `reqwest` **0.13.5**, features `stream`, `json`, `http2` (default TLS) | 0.13 defaults to **rustls + aws-lc + platform verifier**; `query`/`form` are now opt-in ([CHANGELOG](https://github.com/seanmonstar/reqwest/blob/master/CHANGELOG.md)) [V]. Resume [I]: write to `downloads/<sha>.part`, send `Range: bytes=N-` + `If-Range: <ETag>`, accept 206 or restart on 200, hash while streaming, then rename atomically. Retry with `backon` 1.6.0. `trauma` 3.0.0 exists but gives less control |
| tar.xz | `tar` 0.4.46 + `liblzma` **0.4.9** (features `static`, `parallel`) | `liblzma` is the maintained fork of `xz2` (last release 2022-06) [V]. Pure-Rust `xz` exists only as 0.4.6-rc [V] |
| zstd / gz / zip / 7z | `zstd` 0.14.3, `flate2` 1.1.10, `zip` 9.2.1, `sevenz-rust2` 0.24.2 | `async-compression` 0.4.51 for decompress-while-downloading |
| PE imports and arch | `goblin` **0.10.7** | Imports, plus ELF/Mach-O sniffing for Linux-only games. PE **resource parser since 0.10.1** (2025-08-14) ([CHANGELOG](https://github.com/m4b/goblin/blob/master/CHANGELOG.md)) [V] |
| Exe icon extraction | `pelite` 0.10.0 (last release 2022-11) | `Resources::icons()` yields `GroupIcon`s ([docs.rs](https://docs.rs/pelite/0.10.0/pelite/resources/struct.Resources.html)) [V]. Alternatives: `editpe` 0.2.4 (2026-08, active), or rebuild ICO from goblin resources |
| Image processing | `image` 0.25.10 | ICO/PNG decode and resize for art and icns |
| icns | `icns` 0.5.0 (2026-09) or `/usr/bin/iconutil` | `iconutil` from an `.iconset` is the most faithful [I] |
| Text VDF/ACF | `keyvalues-parser` 0.2.4, `keyvalues-serde` 0.2.4 | `libraryfolders.vdf`, `appmanifest_*.acf`. `steamlocate` 2.1.1 locates Steam libraries |
| Binary appinfo.vdf | `steam-vdf-parser` 0.1.2 (MIT/Apache) | Parses binary VDF incl. **appinfo v40 and v41 (string table)**, packageinfo, shortcuts ([README](https://github.com/mexus/steam-vdf-parser)) [V]. Young crate (2026-01): vendor or fork if needed. Avoid `new-vdf-parser` (LGPL-2.1) [V licence] |
| plist | `plist` 1.10.3 | Info.plist for exported apps |
| Processes | `process-wrap` 10.0.1 (`tokio1`, `process-group`), `nix` 0.31.3, `sysinfo` 0.40.1 | See §5 |
| Hashing | `sha2` 0.11.1 + `hex` 0.4.3 | `digest` 0.11 changed the output types; use `hex::encode` [I] |
| Config / serde | `serde` 1.0.229, `serde_json` 1.0.154, `toml` 1.1.8 | Human-edited config and recipes |
| Library index | `rusqlite` 0.41.1 (`bundled`) | [I] |
| Logging | `tracing` 0.1.44, `tracing-subscriber` 0.3.23, `tracing-appender` 0.2.5, `tracing-oslog` 0.3.0 | Rolling files in `~/Library/Logs/wintomac/` plus Console.app |
| CLI | `clap` 4.6.7, `indicatif` 0.18.6 | |
| macOS FFI | `objc2` 0.6.5, `objc2-foundation` / `objc2-app-kit` 0.3.2 | App Nap activity, NSWindow tweaks |

## 12. Testing

- **Rust:** `cargo-nextest` 0.9.150 [V]; `httpmock` 0.9.0 or `wiremock` 0.6.5 for Range/206/ETag download tests; `insta` 1.49.0 snapshots for VDF/PE parsing against small fixture files; `tempfile` 3.27.0. Run the supervisor against a fake `wine` shell script so CI needs no Wine [I].
- **Tauri command layer:** the `tauri` crate's `test` feature [V: crate features] provides `mock_builder`, `mock_context`, `noop_assets`, `get_ipc_response` / `assert_ipc_response`. The module is marked unstable and signatures changed across 2.x ([docs.rs 2.11.1](https://docs.rs/tauri/2.11.1/tauri/test/)) [V]. Keep commands thin, so most logic is tested in the core.
- **Frontend:** Vitest 5 + `@testing-library/svelte` 5.4.2. Use `mockIPC` / `mockWindows` / `clearMocks` from `@tauri-apps/api/mocks`; `shouldMockEvents: true` (since 2.7.0) for `listen`/`emit`. jsdom needs a `crypto.getRandomValues` polyfill ([mocking docs, 2026-06-29](https://v2.tauri.app/develop/tests/mocking/)) [V].
- **E2E on macOS:** `tauri-driver` supports only Windows and Linux, because there is no WKWebView driver. The supported route is WebdriverIO + **`@wdio/tauri-service` 1.5.1** with its default `embedded` provider, which runs a WebDriver server inside the app via the **`tauri-plugin-wdio-webdriver` 1.5.1** crate ([WebDriver docs, 2026-06-29](https://v2.tauri.app/develop/tests/webdriver/)) [V]. CrabNebula's fork also covers macOS but needs a paid key [V]. **Compile the embedded WebDriver only behind a cargo feature `e2e`, never in release builds [I].** For fast UI-only flows, run Playwright 1.64.1 against the Vite dev server with mocked IPC [I].

## Recommendations for wintomac

1. **Tauri 2.12.x, arm64-only, macOS ≥ 15 (provisional).** Turn `rust-version`, `minimumSystemVersion` and the Vite `build.target` into one decision once the graphics docs settle the OS floor.
2. **Convert the repo to a virtual workspace:** `wintomac-core` (no Tauri, CI-enforced), `wintomac-cli`, `wintomac-stub`, `app/src-tauri`. Move today's `src/main.rs` into the CLI crate.
3. **All side effects live in the core.** Every command is `async` and returns `Result<T, IpcError>`. A single re-subscribable event-bus `Channel<CoreEvent>` plus snapshot-on-subscribe; job and session state stays in Rust.
4. **Supervise wine in the core:** process group, piped logs, `wineserver -w` for session end, `wineserver -k` to stop, per-prefix mutex, App Nap activity, games survive a launcher quit.
5. **Frontend:** Svelte 5 + SvelteKit 3.1 SPA (adapter-static, `ssr=false`), Vite 8, TypeScript 6.0.3 pinned, bits-ui + TanStack Virtual. Typed IPC via `tauri-specta =2.0.0-rc.26` (ts-rs as fallback).
6. **Plugins now:** single-instance (first), dialog, opener, notification, window-state, log (tracing). Later: deep-link, updater + process. Do not expose shell, fs, http or store to the frontend.
7. **Bundle:** `signingIdentity "-"`, `hardenedRuntime false`, `targets [app, dmg]`, stub as `externalBin`, recipes as resources, overlay title bar + `sidebar` vibrancy (Liquid Glass effects behind a macOS 26 check). Runtimes are always downloaded, never bundled. 40 MB size budget in CI.
8. **Testing pyramid:** nextest + httpmock + insta (core) → `tauri::test` (thin commands) → Vitest + `mockIPC` (UI) → WDIO embedded E2E behind an `e2e` feature.

## Open questions

1. **Minimum macOS version.** 14, 15 or 26? This depends on the D3DMetal/GPTK and DXMT requirements in the other research docs, and sets the Vite target and the Liquid Glass usage. *Resolved by the 00-digest:* **15.0**. GPTK 4.0b2 needs macOS 15+ (02 §3.1), Rosetta executes AVX only on 15+ (06 §7.2), and DXMT needs 14+. KosmicKrisp, Metal 4 and Liquid Glass are gated at runtime on 26+.
2. **Project licence** (GPL-3.0 vs MIT/Apache-2.0)? It affects which crates we can vendor (e.g. LGPL `new-vdf-parser`) and how we redistribute Wine builds.
3. **Bundle identifier and domain:** is `io.github.dsgallups.wintomac` acceptable? It is needed for the deep-link scheme and the updater.
4. **Notarization later?** A paid Developer ID would remove the Gatekeeper friction and the Homebrew cask block. Do we want to budget for it?
5. **Should exported standalone .apps embed their runtime and prefix** (large, self-contained) or reference the shared wintomac runtimes (small, but breaks if wintomac is removed)?
6. **Is it acceptable for running games to outlive the launcher** (the default proposed here), or should quitting wintomac offer to stop them?
7. **Unverified, needs prototypes:**
   - notification behaviour when ad-hoc signed;
   - whether reqwest-downloaded runtimes stay free of quarantine;
   - whether `wineserver -w` reliably marks the end of a session with Steam-in-prefix;
   - which Tauri 2.x release first shipped `.icon` support.
