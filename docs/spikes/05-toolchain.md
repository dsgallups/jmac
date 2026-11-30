# Spike 05: Toolchain (Rust workspace + Tauri 2.12 + SvelteKit SPA + tauri-specta)

- **Date:** 2026-11-01. **Host:** M4 Max, 48 GB, macOS 26.6, Xcode 27.2, rustc 1.99, Node 24.
- **Spike code:** `spikes/toolchain/` (own `.gitignore` for `target/`, `node_modules/`, build outputs).
- **Question set** (from the spike brief, against [research 07](../research/07-tauri-and-project-structure.md)):
  1. Does the Cargo virtual workspace (`wintomac-core` without Tauri, `wintomac-cli`, `wintomac-stub`, `app/src-tauri` on Tauri 2.12.x) build with plain `cargo build`?
  2. Does `cargo tauri build --bundles app` produce an ad-hoc-signed (`signingIdentity "-"`) `.app` on this Mac? (DMG is documented, not built.)
  3. Does a typed command (tauri-specta) plus a `Channel<CoreEvent>` stream progress from a fake long job in the core into the UI?
  4. Do `cargo test` and `vitest run` pass?
  5. Which version pins actually work; build times; `.app` size; stub size.
- This report was written incrementally (sections appended as results came in, then sorted by number).

**Summary.** All five questions: **PASS**.
- Workspace: cold `cargo build` 5.2 s, whole workspace 19.1 s.
- Ad-hoc-signed `wintomac.app`: 4.78 MiB, cold release build 51.6 s.
- Typed command + `Channel` streaming: verified inside the real WKWebView via a self-test (all 8 job events in order, cancel, typed errors, ~90k events/s).
- Tests: 8 Rust tests + 4 Vitest tests + svelte-check clean.
- Stub: 320,240 B.
- Main incompatibilities: the newer specta rc.27 / specta-typescript 0.0.14 cannot be used with tauri-specta rc.26, and TypeScript 7 breaks SvelteKit 3.1.1.
- No DMG was built. No Wine was run, so no wineserver was started and the GUI lock was never needed.

## 0. Context: state after the crash

- The previous attempt at this spike (before the forced reboot at ~19:11) had already scaffolded most of `spikes/toolchain/` and had run a full `tauri build` **including the DMG target** at 19:05 (`target/release/bundle/dmg/wintomac_0.0.0_aarch64.dmg`, 2,247,807 B, plus `bundle_dmg.sh`).
  - Tauri's `bundle_dmg.sh` (create-dmg) mounts the image and drives Finder via AppleScript to lay out the "drag wintomac to Applications" window. **That is the "drag wintomac into Applications" popup the user saw.** It is a throwaway spike build: the user does not need to (and should not) drag it anywhere; just close the window. Nothing is mounted now (`hdiutil info` lists no images).
  - Fix applied in this run: `bundle.targets` is now `["app"]` only, and every build passes `--bundles app`, so no DMG/Finder window can appear again. The stale DMG output was deleted.
- Reused from the crashed attempt after re-reading every file: the workspace layout, core/cli/stub sources, app sources, `package.json` pins. Everything below was re-run and re-measured in this session; nothing is carried over unverified.

## 1. Workspace layout and `cargo build`

Layout (as built, `spikes/toolchain/`):

```
Cargo.toml                 virtual workspace, resolver 3, edition 2024, rust-version 1.90
  members         = ["crates/*", "app/src-tauri"]
  default-members = ["crates/wintomac-core", "crates/wintomac-cli", "crates/wintomac-stub"]
crates/wintomac-core/      lib, no Tauri. Optional feature `specta` derives specta::Type on IPC types
crates/wintomac-cli/       bin "wintomac" (prints the core's fake job via a stdout EventSink)
crates/wintomac-stub/      bin, std only (hand-rolled TOML-subset parser; `--features toml-spec` = serde+toml)
app/                       SvelteKit 3 SPA (vite.config.ts only, no svelte.config.js) + vitest
app/src-tauri/             package wintomac-app (Tauri 2.12.5, tauri-specta rc.26, single-instance)
recipes/example.toml       bundled as a resource
```

Commands and results (cwd `spikes/toolchain`, after `cargo clean`; load average 9–12 because other spikes were running):

| Step | Command | Wall | CPU (user) | Result |
|---|---|---|---|---|
| Cold debug build, default members | `cargo build` | **5.2 s** | 10.2 s | ok (core, cli, stub only; tokio is the biggest dep) |
| Core is Tauri-free | `cargo tree -p wintomac-core -e normal \| grep -c tauri` | – | – | `0` (with `--features specta` it pulls only `specta` + `specta-macros`) |
| Stub deps | `cargo tree -p wintomac-stub -e normal` | – | – | no dependencies at all (std only) |
| Frontend build | `npm run build` (vite 8 + adapter-static) | 1.4 s | 1.4 s | `build/` = 132 KB, 13 files |
| Cold debug build, whole workspace incl. Tauri app | `cargo build --workspace` | **19.1 s** | 95 s | ok |
| CLI smoke | `./target/debug/wintomac fake-job 10 30` | 0.34 s | – | Started, progress 1/5/8/10 (coalesced to ~10 Hz), Finished |

- When does the app crate need the built frontend? Tested by moving `app/build` away:
  - A plain debug `cargo build -p wintomac-app` still compiles: without Tauri's `custom-protocol` feature the app is in dev mode, loads `devUrl` and embeds nothing.
  - A production compile (`cargo check -p wintomac-app --features tauri/custom-protocol`, which is what the Tauri CLI enables for `tauri build`) fails: `proc macro panicked … The frontendDist configuration is set to "../build" but this path doesn't exist`.
  - So `npm run build` is only needed for production builds, and `tauri build` runs it itself through `beforeBuildCommand`.
- `app/src-tauri` stays out of `default-members` for speed (5 s instead of 19 s cold) and to avoid the sidecar requirement (§2). `cargo build --workspace` / `cargo test --workspace` include it.
- **Verdict: PASS.** The research-07 layout builds as designed.

## 2. Release `.app` bundle, ad-hoc signed

Command (cwd `spikes/toolchain/app`; the Tauri CLI is `@tauri-apps/cli` 2.12.4 from `node_modules`, see §2b for `cargo tauri`):

```sh
perl -e 'alarm shift; exec @ARGV' 900 npm run tauri build -- --bundles app
# beforeBuildCommand = "npm run build:stub && npm run build"
#   build:stub = cargo build --release -p wintomac-stub && cp ../target/release/wintomac-stub src-tauri/binaries/wintomac-stub-aarch64-apple-darwin
```

| Measurement | Value |
|---|---|
| Cold release build (after `cargo clean`, includes stub + vite + app + bundle + sign) | **51.6 s wall**, 157 s user CPU (load avg 6–9 from other spikes) |
| of which `cargo build --release` of the app | 47.9 s (`lto = true`, `codegen-units = 1`, `opt-level = 3`, `strip = true`) |
| of which stub release build | 1.7 s |
| `wintomac.app` size | **4.78 MiB** (`du -sk` 4,908 KB); 4 files + signature |
| `Contents/MacOS/wintomac-app` | 4,610,208 B (arm64 thin, links only system frameworks incl. WebKit; `minos 15.0`, sdk 27.2) |
| `Contents/MacOS/wintomac-stub` (sidecar, after re-signing) | 336,512 B |
| `Contents/Resources` | `icon.icns` 60,515 B, `recipes/example.toml` |

Signing (`bundle.macOS.signingIdentity = "-"`, `hardenedRuntime = false`):
- The CLI signs inner binaries first (stub, then main exe), then the bundle: `Signing with identity "-"` ×3, then `Warn skipping app notarization` (expected, no Apple env vars).
- `codesign -dvvv`: `Signature=adhoc`, `flags=0x2(adhoc)`, `TeamIdentifier=not set`, `Identifier=io.github.dsgallups.wintomac`, `Format=app bundle with Mach-O thin (arm64)`.
- `codesign --verify --deep --strict` → `valid on disk`, `satisfies its Designated Requirement`.
- `spctl -a -t exec` → `rejected` (expected for ad-hoc; a locally built app has no quarantine xattr so it still launches here; a downloaded copy needs "Open Anyway" or `xattr -dr com.apple.quarantine`).
- `Info.plist`: the merged `src-tauri/Info.plist` keys (`LSApplicationCategoryType`, `NSHumanReadableCopyright`) are present; `LSMinimumSystemVersion = 15.0` from `minimumSystemVersion`.
- `build.removeUnusedCommands: true` works: the CLI logs "Removed unused commands" for ~70 core window/webview/app commands not referenced by the capability file.

Gotchas found:
- **A missing `externalBin` breaks every compile of the app crate**, not just bundling: `tauri_build::build()` fails with ``resource path `binaries/wintomac-stub-aarch64-apple-darwin` doesn't exist``. So `cargo build --workspace` from a fresh clone fails unless the stub was built first. Fix used in the spike: `app/src-tauri/build.rs` writes an executable placeholder script in **debug** profile only (with a `cargo:warning`) and panics with instructions in release; `tauri build` always rebuilds the real stub in `beforeBuildCommand`. Verified both ways (removed the binary → debug build succeeds with the warning).
- **Deployment target differs per binary.** The Tauri CLI exports `MACOSX_DEPLOYMENT_TARGET` from `minimumSystemVersion` (app: `minos 15.0`), but the stub built by plain `cargo build` gets rustc's default `minos 11.0`. Set `MACOSX_DEPLOYMENT_TARGET = "15.0"` in `.cargo/config.toml [env]` in the real repo (verified: with the env var the stub is `minos 15.0`).
- `cargo` does not rebuild when only `MACOSX_DEPLOYMENT_TARGET` changes (needed `cargo clean -p`), so set it once, early.

### DMG (documented, deliberately not built)

- Not built in this run: Tauri's DMG step runs `bundle_dmg.sh` (create-dmg), which mounts the image and scripts Finder to lay out the window. That puts a Finder window on the user's screen (the popup the user saw from the crashed attempt).
- Config kept in `tauri.conf.json` (inert while `targets = ["app"]`): `bundle.macOS.dmg = { windowSize {660×400}, appPosition {180,170}, applicationFolderPosition {480,170} }` (field names checked in `tauri-utils` 2.10.2 `DmgConfig`; optional `background`, `windowPosition`).
- For CI/headless, build the DMG with `hdiutil` from the `.app` instead (no Finder): `hdiutil create -volname wintomac -srcfolder wintomac.app -ov -format UDZO wintomac.dmg` (plus an `/Applications` symlink in a staging folder). Not run here (it does not open Finder, but the brief said no DMGs). The crashed attempt's Tauri DMG was 2,247,807 B for a 4.8 MB app.

## 2b. `cargo tauri build --bundles app`

- `cargo-tauri` was not installed. Installed the same CLI version as the npm package, kept out of `~/.cargo/bin`:
  `cargo install tauri-cli --version '=2.12.4' --locked --root "$HOME/Library/Application Support/wintomac-dev/tools/cargo-tauri"` → **51.7 s** wall (582 s CPU), 36.6 MB binary. (In zsh/fish the `=2.12.4` must be quoted, or it expands as a command path.)
- `PATH="$DEV/tools/cargo-tauri/bin:$PATH" cargo tauri build --bundles app` (cwd `app/`, after touching `wintomac-core/src/lib.rs`) → exit 0, **34.7 s** wall, same 4.78 MiB ad-hoc-signed bundle; `codesign --verify --deep --strict` ok; `target/release/bundle/` contains only `macos/`.
- **Verdict:** `cargo tauri` and `npm run tauri` (`@tauri-apps/cli` 2.12.4 prebuilt, no compile) are equivalent. Prefer the pinned npm devDependency (no 50 s install, version locked in `package-lock.json`), as research 07 suggested.

## 3. Typed command + `Channel<CoreEvent>` streaming from a core job, in the real WKWebView

How it is wired (files under `spikes/toolchain/`):
- Core (`crates/wintomac-core/src/lib.rs`): `CoreEvent::Job(JobEvent)` (serde internally tagged: `type`, then `kind`; fields camelCase), `trait EventSink`, `JobManager::start_fake(spec, sink, CancellationToken) -> (JobId, JoinHandle)`, `run_fake_job` with ~10 Hz progress coalescing. specta derives only behind the core's `specta` feature (no Tauri in the core).
- App (`app/src-tauri/src/lib.rs`): every command is `async` and returns `Result<T, IpcError>`; `IpcError` serialises as `{kind, message}`. `ChannelSink` implements `EventSink` by `channel.send(event)`. Commands: `app_info`, `start_fake_job(spec, on_event: Channel<CoreEvent>) -> JobId`, `cancel_job(job)`, `channel_burst(n, on_event)`, plus `selftest_config` / `selftest_report`. One `tauri_specta::Builder` feeds both `invoke_handler()` and `export()`.
- Bindings: `specta_typescript::Typescript::default()` → `app/src/lib/bindings.ts`, exported at debug startup and by the `export_typescript_bindings` test. The UI (`src/lib/jobs.svelte.ts`) creates `new Channel<CoreEvent>()`, passes it to `commands.startFakeJob(...)` and reduces events into a Svelte 5 `$state` store; TS narrows on `ev.kind` because `CoreEvent` is a generated discriminated union.
- Self-test: `WINTOMAC_SELFTEST=steps,step_ms,burst` makes the page run the checks inside the real webview and report through the typed `selftest_report` command, which prints `SELFTEST {json}` and exits 0/1 (Rust watchdog exits 2 after 60 s).

Command (windowed 960×640 window, about 1 s on screen; no fullscreen, so no GUI lock):

```sh
WINTOMAC_SELFTEST=20,25,10000 perl -e 'alarm shift; exec @ARGV' 90 \
  target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
```

Results (release `.app`, ad-hoc signed):

| Run | Job (steps × ms) | Job events received (start + progress + end) | Job wall in JS | Cancel probe | Burst | Burst JS / Rust-send | Exit |
|---|---|---|---|---|---|---|---|
| 1 | 20 × 25 | 8 (1 + 6 + 1), monotonic, final `finished` | 538 ms | – (added later) | 10,000 | 119 ms / 11.9 ms | 0 |
| 2, 3 | 50 × 20 | 13 (1 + 11 + 1) | 1,093 / 1,095 ms | – | 100,000 | 1,121 / 1,072 ms (≈ 90k events/s) / 105 / 75 ms | 0 |
| 4, 5 (after adding cancel probe) | 20 × 25 | 8 | 538 / 537 ms | `cancel_job` after first progress → `cancelled` at step 1; `cancel_job(424242)` → typed `notFound` | 10,000 | 105 / 109 ms; 8.4 / 7.7 ms | 0 |

- Whole app launch → self-test → exit: **1.3 s** wall. Main process max RSS **101 MB** (`/usr/bin/time -l`; the WebContent process is separate and not counted).
- The typed error path works end to end: `startFakeJob({steps: 0})` returns `{status: "error", error: {kind: "invalidInput", ...}}`.
- Type drift is caught at build time: adding `cancelled_at: i32` to the Rust `SelftestReport` made `svelte-check` fail (`'cancelledAt' does not exist in type 'SelftestReport'`) until `cargo test -p wintomac-app` (2.3 s) regenerated `bindings.ts`; then 0 errors.
- Throughput headroom: the channel delivers ~90k small events/s into JS, so the planned ~10 Hz-per-job coalescing uses well under 1% of capacity.
- **Verdict: PASS.** Typed commands + one `Channel<CoreEvent>` per stream work on Tauri 2.12.5 with tauri-specta rc.26, including ordering, cancel and typed errors.

tauri-specta rc.26 output quirks (all handled, worth knowing):
- `f64` is emitted as `number | null` (serde_json writes NaN/∞ as `null`), so `channelBurst` returns `number | null`. Use integers (`u32` ms) in IPC types where possible.
- A struct that is both `Serialize` and `Deserialize` with an `Option` field gets two TS types, `FakeJobSpec_Serialize` (`failAt: number | null`) and `FakeJobSpec_Deserialize` (`failAt?: number | null`), plus `FakeJobSpec = A | B`. Command params use the `_Deserialize` form. Harmless, but noisy; derive only what each direction needs.
- Rust doc comments become JSDoc (with a leading space: `/**  Versions…`).
- Nested internally tagged enums export as an intersection: `CoreEvent = { type: "job" } & JobEvent`, which narrows correctly in TS 6.0.3.

## 3a. Addendum: 64-bit integers in IPC types

- Adding `pub bytes: u64` to `AppInfo` makes the export fail: `Specta forbids exporting BigInt-style types (usize, isize, i64, u64, i128, u128) to avoid precision loss` (from `export_typescript_bindings`; in a debug app the same error would panic at startup, because `run()` calls `export_bindings().expect(..)`). Reverted afterwards; bindings restored byte-identical.
- So download sizes, byte offsets, Steam app ids stored as `u64`, timestamps etc. need `#[specta(type = specta_typescript::Number)]` (lossy above 2^53; fine for bytes and ms), a `String`, or `u32`. Decide this per type when the core types are designed.

## 4a. `cargo test`

| Command | Wall | Tests |
|---|---|---|
| `cargo test` (default members) | 1.7 s (warm) | core 4 (paused-clock tokio tests: progress coalescing ≤ 10 Hz, monotonic progress, cancel via `CancellationToken`, failure path + spec validation, JSON tag shape), stub 3 (spec parse, `${BUNDLE}`/`${HOME}` expansion, missing program) |
| `cargo test --workspace` | 7.7 s (incl. compiling app tests) | + app 1: `export_typescript_bindings` regenerates `app/src/lib/bindings.ts` and asserts `startFakeJob` and `Channel<CoreEvent>` are in it |

- The bindings file regenerated by the test was byte-identical to the checked-in one (export is deterministic).
- **Verdict: PASS** (8 Rust tests).

## 4b. Frontend tests and type check

| Command | Wall | Result |
|---|---|---|
| `npm test` (= `svelte-kit sync && vitest run`, jsdom 30.1.3) | 1.35 s | 2 files, 4 tests pass: store reducer; `startJob` over a mocked `start_fake_job` whose `Channel` receives **out-of-order** messages (index 0, 2, 1, 3) and the store still ends in order; typed `IpcError` surfaced as `invalidInput: …`; `+page.svelte` renders `app_info` via `@testing-library/svelte` 5.4.2 |
| `npm run check` (svelte-check 4.7.8, TS 6.0.3) | 1.36 s | 346 files, 0 errors, 0 warnings |

- Channel messages in tests are injected the way Rust's `Channel::send` delivers them: `window.__TAURI_INTERNALS__.runCallback(channel.id, { index, message })` after `mockIPC`. The `Channel` class re-orders by `index`. This relies on an internal of `@tauri-apps/api` 2.12.4; it may break on a Tauri minor bump.
- `vite.config.ts` sets `resolve.conditions = ['browser']` only when `VITEST` is set; without it Svelte 5 resolves its server build under jsdom and `render()` fails.
- **Verdict: PASS.**

## 5a. Stub binary size (release, stripped)

`[profile.release]` `lto = true`, `codegen-units = 1`, `strip = true`; `[profile.release.package.wintomac-stub] opt-level = "z"`; `build.rs` adds `-Wl,-x` (drop local symbols; 88 symbols remain).

| Variant | Size |
|---|---|
| **Default (std only, hand-rolled TOML-subset parser, opt-level z)** | **320,240 B** (313 KB); `__text` 220,136 B; links only `libSystem` |
| Same, after `codesign --sign -` inside the bundle | 336,512 B |
| opt-level 3 instead of z | 336,624 B |
| `--features toml-spec` (serde + toml 1.1.8 parser) | 469,424 B (+149 KB, +47%) |
| `RUSTFLAGS="-C panic=abort"` | 320,048 B (no gain: prebuilt std still carries unwinding; not worth it) |

- Remaining size is almost all Rust `std` (fmt, I/O, `Command`). Getting much lower needs `-Z build-std` (nightly); not worth it at ~0.3 MB per exported game.
- **Verdict:** a std-only stub is ~0.3 MB. Using `toml` costs ~150 KB, which is also acceptable if the hand-rolled parser becomes a maintenance burden.

## 5b. Release build times: fat LTO vs thin LTO

| Profile | Cold `cargo build --release -p wintomac-app` | Rebuild after touching `app/src-tauri/src/lib.rs` | `wintomac-app` binary |
|---|---|---|---|
| **Research-07 profile** (`lto = true`, `codegen-units = 1`, `opt-level = 3`, `strip`) via `tauri build` | 47.9 s (157 s CPU) | **32.9 s** (user ≈ wall: the fat-LTO link is single-threaded) | **4,610,208 B** |
| `--config profile.release.lto="thin" --config profile.release.codegen-units=16` (plain cargo, scratch target dir, so without Tauri's `custom-protocol` feature) | 23.5 s (187 s CPU) | **8.0 s** | 7,464,176 B (+62%) |

- **Verdict:** keep fat LTO + `codegen-units = 1` for shipped builds (4.6 MB vs 7.5 MB), but use a separate faster profile (e.g. `[profile.release-fast] inherits = "release"`, thin LTO) or debug builds for local iteration; a one-line Rust change costs ~33 s in the shipping profile.

## 5c. Version pins that work (all verified by the builds/tests above)

Rust (`Cargo.lock`):

| Crate | Pin in manifest | Resolved |
|---|---|---|
| tauri | `2.12.5` | 2.12.5 (tauri-runtime-wry 2.12.3, wry 0.57.1, tao 0.37.2, tauri-utils 2.10.2, tauri-bundler 2.10.4, tauri-macos-sign 2.4.3) |
| tauri-build | `2.7.4` | 2.7.4 |
| tauri-plugin-single-instance | `2.5.5` | 2.5.5 |
| tauri-specta | `=2.0.0-rc.26` (features `derive`, `typescript`) | 2.0.0-rc.26 |
| specta | `=2.0.0-rc.26` (feature `derive`) | 2.0.0-rc.26 (+ specta-serde/-util 0.0.13) |
| specta-typescript | `=0.0.13` | 0.0.13 |
| tokio / tokio-util | `1.54.1` / `0.7.20` | same |
| serde / serde_json / thiserror | `1.0.229` / `1.0.154` / `2.0.21` | same (thiserror 1.0.69 also pulled in transitively) |
| toml (stub, optional) | `1.1.8` | 1.1.8 |
| CLI | tauri-cli `=2.12.4` (cargo) / `@tauri-apps/cli` `2.12.4` (npm) | same |

npm (`package-lock.json`, exact pins): `@tauri-apps/api` 2.12.4, `@tauri-apps/cli` 2.12.4, `svelte` 5.57.3, `@sveltejs/kit` 3.1.1, `@sveltejs/adapter-static` 4.0.1, `@sveltejs/vite-plugin-svelte` 7.3.1, `vite` 8.3.5, `vitest` 5.0.5, `@testing-library/svelte` 5.4.2, `jsdom` 30.1.3, `svelte-check` 4.7.8, `typescript` 6.0.3, `@types/node` 24.19.2. `npm outdated` (today): only `typescript` (7.0.2 latest) and `@types/node` (26.6.6) are behind.

Incompatibilities checked (in a throwaway copy of the workspace / app):

| Combination | Result |
|---|---|
| **specta `=2.0.0-rc.27`** (published since research 07) with tauri-specta rc.26 | `cargo check` fails at resolution: specta-typescript 0.0.13 requires `specta = "=2.0.0-rc.26"`. |
| **specta-typescript `=0.0.14`** (also new) with tauri-specta rc.26 | Fails at resolution: specta-typescript 0.0.14 requires specta `=2.0.0-rc.27`, tauri-specta rc.26 requires `=rc.26`. |
| tauri 2.12.5's own `specta` feature | Declares `specta ^2.0.0-rc.16`, so rc.26 is accepted. tauri-specta rc.26 depends on `tauri = "2"` (with `default-features = false`, feature `specta`), so it cannot be used with the Tauri 3 alpha. |
| **TypeScript 7.0.2** in place of 6.0.3 | npm installs it with `ERESOLVE overriding peer dependency` (Kit 3.1.1 wants `^6.0.0`, svelte-check wants `^5 \|\| ^6`). Then `svelte-kit sync` and `vite build` crash (`Cannot read properties of undefined (reading 'readFile')`, because TS 7 ships no JS API), and svelte-check refuses ("TypeScript 7 support currently requires both TypeScript 7 and TypeScript 6 … --tsgo"). **Stay on TS 6.0.3.** |
| SvelteKit 3 + `svelte.config.js` (as in Tauri's SvelteKit guide) | Kit 3.1.1 source says a `svelte.config.js` "is no longer supported"; the adapter is passed as `sveltekit({ adapter: adapter({ fallback: 'index.html' }) })` in `vite.config.ts`. Tauri's guide is out of date here. |
| vitest without `resolve.conditions: ['browser']` | Component test fails: ``Svelte error: lifecycle_function_unavailable `mount(...)` is not available on the server``. |

- Rule for upgrades: move tauri-specta, specta and specta-typescript **together**, to the exact triple a tauri-specta release names. Cargo's resolver fails loudly on a mismatch, so it cannot slip in silently.

## 6. Dev loop: `tauri dev`

- `WINTOMAC_SELFTEST=20,25,10000 perl -e 'alarm shift; exec @ARGV' 180 npm run tauri dev` (cwd `app/`): Vite 8.3.5 ready in 234 ms, `cargo run --no-default-features` incremental debug build 3.5 s, self-test in the debug app `ok: true` (job 541 ms, burst 10,000 in 110 ms JS, 59 ms Rust-send unoptimised, cancel at step 1). **7.8 s** wall from command to exit. When the app exits, the CLI stops the Vite server too: nothing listening on :5173 afterwards, no leftover `vite` or `wintomac-app` processes.
- Debug runs re-export `bindings.ts` at startup (`#[cfg(debug_assertions)]` in `run()`), so `tauri dev` keeps TS types current; the export is deterministic, so unchanged types produce an identical file.

## 7. Stub inside a minimal exported `.app`

- Built `Demo Game.app` in the scratchpad: `Contents/MacOS/Demo Game` = release stub, `Contents/Resources/launch.toml`, minimal `Info.plist` (`plutil`), `codesign --force --sign -` → `--verify --strict` ok.
- Running `Contents/MacOS/Demo Game --extra-arg` directly (not through `open`, to keep LaunchServices out of it): the stub expanded `${BUNDLE}` to the `.app` path and `${HOME}`, set `cwd`, set env, forwarded `--extra-arg`, and `exec`ed `/bin/sh`. Exit 0.
- Error paths: missing `launch.toml` → `wintomac-stub: …/launch.toml: No such file or directory (os error 2)`, exit 127; missing program → `wintomac-stub: exec /nonexistent/wine: No such file or directory`, exit 127.
- Not tested: launching through LaunchServices (`open`), Dock identity, Game Mode. Those belong to the native-feel spike.

## 8. Cross-spike warning: the suggested timeout wrapper can fail silently

The brief's wrapper `perl -e 'alarm shift; exec @ARGV' 90 <cmd>` **exits 0 with no output when `exec` fails**, because perl just falls off the end of the script:

| Invocation | Result |
|---|---|
| `perl -e 'alarm shift; exec @ARGV' 5 /nonexistent/wine x` | exit **0**, nothing printed |
| `perl -e 'alarm shift; exec @ARGV' 5 "/path with space/t.sh"` (**single** argument containing a space, e.g. anything under `Application Support` with no further args) | exit **0**, script **not run**: a one-element list goes through perl's shell-style word splitting |
| same with ≥ 2 arguments | runs correctly |
| `perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 5 <cmd…>` | runs correctly in all cases; missing binary → `exec failed: …`, exit 2 |

I hit this myself (a stub error-path check reported exit 0 with no output). Any spike that wrapped a bare `"$DEV/…/wine"`-style command (with no arguments) this way may have recorded a run that never happened. **Use the `exec { $ARGV[0] } @ARGV or die` form.**

## 9. Not verified in this spike

- Building the DMG (deliberately skipped); `hdiutil`-based DMG flow; notarization / Developer ID (out of scope until 2027).
- Gatekeeper behaviour of a **downloaded** (quarantined) copy of the ad-hoc `.app` ("Open Anyway" flow). Only a locally built, unquarantined copy was launched.
- `tauri::test` (`mock_builder`) command-layer tests and WDIO embedded E2E (`tauri-plugin-wdio-webdriver`); only the Rust core, the bindings export and Vitest with `mockIPC` were exercised.
- Plugins other than `single-instance` (dialog, opener, notification, window-state, log) were not compiled in; their pins from research 07 §6 are still unverified.
- Window effects / Liquid Glass / `transparent` windows (UI looks out of scope).
- Building from a truly fresh clone with an empty `~/.cargo/registry` and npm cache (all crates and npm packages were already cached; the timings above exclude downloads).

## Implications for the architecture

1. **Adopt the research-07 workspace as built here.** Virtual workspace, resolver 3, `wintomac-core` Tauri-free (enforce in CI with `cargo tree -p wintomac-core -e normal | grep -q tauri` → fail), and `app/src-tauri` outside `default-members` so `cargo build`/`cargo test` stay fast and need neither Node nor a built stub (production app compiles need `build/`, which `tauri build` makes itself). Cold debug build of the whole workspace is 19 s; core/cli/stub alone is 5 s.
2. **Keep the sidecar-placeholder `build.rs`** (or an equivalent xtask). Without it, any compile of the app crate on a fresh clone fails on the missing `externalBin`. Real stubs come from `beforeBuildCommand`. Also add `.cargo/config.toml` with `[env] MACOSX_DEPLOYMENT_TARGET = "15.0"`, so the stub and CLI get the same `minos` as the app; plain cargo gives 11.0.
3. **Bundling:** `bundle.targets = ["app"]` in the checked-in config, and always pass `--bundles app` locally. Produce the DMG only in a dedicated release step: either `--bundles dmg` on a GUI-capable CI runner, or `hdiutil create` from the `.app` (no Finder). Never as part of a dev or agent build, because it pops Finder windows on the user's screen. Ad-hoc signing with `signingIdentity "-"` + `hardenedRuntime false` works out of the box. The Tauri CLI signs the sidecar stub too, so no custom signing step is needed for wintomac.app itself.
4. **App size is not a concern:** 4.78 MiB for the full `.app` (4.6 MB main binary) with Tauri 2.12.5 + specta + single-instance. Set the CI budget well below research 07's 40 MB, e.g. **15 MB**, and track growth as reqwest/rusqlite/image land.
5. **Build profiles:** keep fat LTO + `codegen-units = 1` for shipped builds (4.6 MB, but ~33 s per one-line change). Add a `release-fast` profile (thin LTO, `codegen-units = 16`: 8 s rebuild, 7.5 MB) or use `tauri dev` (7.8 s round trip) for iteration.
6. **IPC design confirmed:** every command `async` + `Result<T, IpcError{kind,message}>`, a `Channel<CoreEvent>` per stream, the core talking only to an `EventSink` trait, progress coalesced to ~10 Hz in the core. The channel sustains ~90k events/s into WKWebView, so coalescing is about UI cost, not transport. The research-07 "one long-lived event-bus channel + snapshot on subscribe" pattern needs no further proof from the transport side.
7. **Typed bindings:** use tauri-specta **=2.0.0-rc.26** / specta **=2.0.0-rc.26** / specta-typescript **=0.0.13** and upgrade them only as a triple. specta rc.27 and specta-typescript 0.0.14 already exist and are rejected by the resolver against tauri-specta rc.26. IPC type rules:
   - no `u64`/`i64`/`usize` without an explicit `specta_typescript::Number` or `String` override;
   - avoid `f64` (exported as `number | null`);
   - derive `Serialize` and `Deserialize` only where needed (otherwise `_Serialize`/`_Deserialize` twins appear).

   Keep the `export_typescript_bindings` test plus `svelte-check` in CI: together they catch Rust↔TS drift at build time (shown in §3). ts-rs remains the fallback if tauri-specta stalls on rc.26 while Tauri moves on.
8. **Frontend pins:** Svelte 5.57.3 / SvelteKit 3.1.1 (config in `vite.config.ts`; `svelte.config.js` is not supported in Kit 3) / Vite 8.3.5 / **TypeScript 6.0.3 (TS 7 breaks Kit sync, Vite build and svelte-check)** / Vitest 5.0.5 with `resolve.conditions: ['browser']` under Vitest. Use the pinned `@tauri-apps/cli` 2.12.4 npm devDependency rather than `cargo install tauri-cli` (same CLI, no 52 s compile).
9. **Exported-app stub:** std-only, **320 KB** stripped (opt-level z, LTO, `-Wl,-x`); serde+toml would add ~150 KB. The `${BUNDLE}`/`${HOME}` launch-spec model covers both standalone and linked exports, and it signs with plain `codesign --sign -`. `panic = "abort"` buys nothing for it.
10. **Process hygiene for all teams:** replace `perl -e 'alarm shift; exec @ARGV'` with `perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"'`. The original silently "succeeds" (exit 0) when exec fails or when given one argument containing a space.
