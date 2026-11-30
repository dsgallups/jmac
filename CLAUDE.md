# wintomac: notes for agents

wintomac makes Windows games playable on Apple Silicon Macs (Linux-only games are out of scope since 2026-11-22, DECISIONS) and makes them feel native. It is a Rust core with a Tauri v2 UI and a CLI. Games run in managed Wine prefixes, and any game can be exported as its own `.app`. Licence: GPL-3.0-or-later.

## Read first
- `docs/DECISIONS.md`: the user's requirements. Re-read it every session; Open items get seams, never guesses.
- `docs/ARCHITECTURE.md`: the authoritative design. `docs/MILESTONES.md`: milestones, work packages, ownership, acceptance commands.
- Background: `docs/research/00-digest.md`, the spike reports `docs/spikes/01..05`, `spikes/INVENTORY.md` (pinned artifacts and their sha256), and `docs/design/scorecard.md`.

## Layout (from M0 on; until M0 lands the repo is a stub `src/main.rs`)
- `crates/wtm-model`: pure contracts (types, seam traits, errors, catalog types). No I/O, no tokio.
- `crates/wtm-sys`: the **only** crate allowed `unsafe`/FFI (posix_spawn, kqueue, clonefile, objc2, Keychain).
- `crates/wtm-{store,fetch,catalog,runtime,prefix,pe,render,plan,compat,supervisor,shim,steam,export,launchspec,diag,linux,testkit,it}`: domain crates. `wtm-plan` and `wtm-compat` are pure functions. `wtm-linux`'s Linux-only code is kept until its planned removal after M4 (MILESTONES "After M4"); whether the crate itself goes depends on where that change's plan puts the native-Steam hand-off.
- `crates/wintomac-core`: composition root. `src/{api,services}/<domain>.rs` belongs to that domain's team.
- `crates/wintomac-cli`: the `wintomac` binary. Every feature lands here first.
- `crates/wintomac-stub`: std-only launcher inside exported apps. `crates/wtm-keyhelper`: std-only Keychain helper with a frozen source (stable cdhash, so dev rebuilds never trigger Keychain prompts).
- `app/`: SvelteKit 3.1 SPA plus `app/src-tauri` (package `wintomac-app`).
- `catalog/*.toml`: runtimes, renderers, selection, signatures and the Steam pin, as data.
- `recipes/`: CC0 per-game TOML.
- `testapps/`: mingw test programs.
- `xtask/`: CI glue, one file per subcommand.
- `spikes/`: read-only reference; do not build on it. `tools/m0r/`: the M0-R risk-week copies of spike scripts, frozen after M0-R.

## Commands (bash, from the repo root)
```sh
cargo build                     # default members, no Node needed (~5 s cold)
cargo nextest run               # T0 unit/property/snapshot; T1 fake-Wine supervisor tests included
cargo xtask check               # offline: fmt, clippy -D warnings, dep graph, tauri-free core, unsafe policy, cargo deny, catalog/recipes, bindings
cargo xtask audit               # needs network: advisories + npm audit --omit=dev; before every merge into main
cargo xtask testapps            # build testapps/bin/*.exe with mingw-w64
cargo xtask it [--fullscreen] [--network]   # Wine integration (serial; takes wine.lock / gui.lock itself)
cargo xtask with-lock gui|wine -- <cmd>     # hold a dev lock for a command's lifetime; `cargo xtask locks [--clear-stale]` shows them
npm --prefix app ci && npm --prefix app test && npm --prefix app run check
npm --prefix app run tauri build -- --bundles app     # ad-hoc signed .app; NEVER build a DMG
cargo test -p wintomac-app export_typescript_bindings # regenerate app/src/lib/bindings.ts
```
Use the `release-fast` profile while iterating; `release` (fat LTO) is for shipping builds. `cargo xtask release` (zip + SHA256SUMS) is run only when the user asks.

## Coding conventions
- **Errors:** a `thiserror` enum per crate, converted at the core boundary to `CoreError { kind: ErrorKind, .. }`, a closed enum. IPC sends `IpcError { kind, message, detail }`. `anyhow` only in `xtask` and the CLI `main.rs`. No `unwrap`/`expect` outside tests.
- **Logging:** `tracing` with spans carrying `job_id`/`session_id`/`prefix_id`. Tokens are `Secret<String>`. Never log tokens, account names or env values marked secret.
- **Async:** tokio. Seam traits used as `dyn` are `#[async_trait]`. Cancellation uses `CancellationToken`. Blocking work goes in `spawn_blocking`. Games are spawned only through `wtm-sys::spawn` (user-interactive QoS, own process group, cleared env, logs to files).
- **Wine processes:** only a `PrefixHost` may spawn into a prefix, and env comes only from `PrefixEnv`; this is what keeps msync consistent. Never pass `DYLD_*` through `/bin/sh`, `/usr/bin/env` or `perl`, because SIP strips it. Always set `winedbg.exe=d`.
- **IPC typing:** tauri-specta `=2.0.0-rc.26`, specta `=2.0.0-rc.26` and specta-typescript `=0.0.13`, upgraded only together. No `u64`/`i64`/`usize` without `#[specta(type = specta_typescript::Number)]`; no `f64` (use milli-units). Outputs are `Serialize`-only, inputs `Deserialize`-only. Every command is `async` and returns `Result<T, IpcError>`. Bump `CONTRACT_VERSION` on any breaking change.
- **Frontend:** Svelte 5 runes and TypeScript 6.0.3 (TS 7 breaks Kit). Call only the generated `commands.*` in `bindings.ts`, never raw `invoke`. State comes from reducing `CoreEvent`s; truth lives in Rust. No shell/fs/http plugins. Paths cross IPC as `PathRef`.
- **Ownership:** edit only the paths your work package owns (MILESTONES.md). Contract changes (`wtm-model`, the core root, `Cargo.toml`, IPC DTOs, CLI output keys) go through Core via `docs/design/contract-changes.md`. M0 pre-declares every shared root (module lists, clap tree, xtask stubs); fill your stubs, never edit a root.
- **Generated files:** `app/src/lib/bindings.ts` belongs to no team. If you change a DTO in `wintomac-core/src/api/`, regenerate it (`cargo xtask bindings`) and commit it with the change.
- **Composition:** only the core `sessions` service composes shim + plan + supervisor. Domain crates talk to Wine through `model::PrefixProcesses`/`WineExec`, never by depending on `wtm-supervisor`.
- **CLI output:** stable `key=value` lines (and `--json`), frozen per command in `docs/design/interfaces/cli.md`. Acceptance gates assert (`test "$(… | grep -c X)" -eq N`, `sed -n 's/^key=//p'` compared with `test`); never a bare `grep -c` (exits 1 on zero) and never a value that is only printed.

## Dev data dir
- `DEV="$HOME/Library/Application Support/wintomac-dev"`. All downloads go only under `$DEV`.
- Debug builds use `WINTOMAC_HOME=$DEV/home` and integration tests use `$DEV/it/<run>`. Production data lives in `~/Library/Application Support/wintomac`.
- Spike downloads are in `$DEV/downloads`; adopt them with `wintomac artifacts import-local "$DEV/downloads"` instead of re-downloading. Before that lands, `wtm-testkit::DevArtifacts` uses the extracted trees in `$DEV/runtimes` and `$DEV/renderers`.
- Export `WINTOMAC_DEV_WINE_LOCK="$DEV/wine.lock"` (the MILESTONES preamble does): the CLI then holds the Wine lock while any wineserver it started is alive.
- Non-production data roots use their own Keychain service (`….steam.dev-<sha8 of $DATA>`), so scratch roots never touch the dev token.

## Hard rules
1. **Never enter, store or automate Steam or Apple credentials.** Stop at any login screen and hand over to the user. No password fields in wintomac. Never pass `-cef-enable-debugging` to a logged-in Steam client. Never print tokens or `account.config`.
2. **Never bundle, mirror or auto-download D3DMetal.** The user downloads the GPTK DMG themselves; wintomac only imports it (read-only mount, `anchor apple` check, unmodified copy plus `License.rtf`). It is excluded from exports by default.
3. **Every download is sha256-pinned** in `catalog/` and comes from the upstream URL named in the research. Verify before extracting. Never run packaged install scripts. Never add or strip quarantine on our files. Run Python with `-I`.
4. **No Tauri dependency outside `app/src-tauri`.** `cargo xtask check` enforces it; `cargo tree -e normal -p wintomac-core | grep tauri` must be empty.
5. **Locks.** `$DEV/gui.lock` before any **fullscreen** run, and `$DEV/wine.lock` for the life of any wineserver you start. Use `cargo xtask with-lock gui|wine -- <cmd>`; before xtask exists (M0-R), use the `wtm_lock`/`wtm_unlock` shell functions in MILESTONES "Safety rules".
   - **Shape.** A lock is a `mkdir` directory plus a `<lock>.owner` file (pid, boot time, worktree), so plain `mkdir "$DEV/gui.lock"` / `rmdir "$DEV/gui.lock"` users still interoperate.
   - **Waiting.** Waits are bounded at 30 min.
   - **Staleness.** A lock older than the current boot (crash, forced reboot) or with a dead owner pid is stale; reclaim it rather than wait forever.
   - **Paths.** Write `$DEV`/`$HOME`. A quoted `"~/…"` does not expand, so `mkdir "~/Library/…"` fails every time and an `until mkdir` loop spins forever.
6. **Clean up Wine:** after any manual Wine run, run `wineserver -k` with that run's `WINEPREFIX`, then `wintomac doctor --leaks`. Bound every child process with a deadline. In shell helpers, use `perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' <secs> <cmd…>`; the shorter form silently exits 0. One Wine process tree per machine (the wine lock). Never leave the Wine Steam client running.
7. **No DMGs** in dev or agent builds (`bundle.targets = ["app"]`, `--bundles app`): Tauri's DMG step opens a Finder "drag to Applications" window. If one appears, close it. Nothing needs dragging, and dev builds never show the product's "Drag jmac to Applications" note either (they are never quarantined).
8. **Git:** work in your WP's worktree and branch, cut from `main`. Commit only when the user or orchestrator asks. Never push: each push is on the user's own word, by explicit refspec.
   - **Everything pushed is public.** `origin` is the public `dsgallups/jmac`, the only repository in use (DECISIONS 2026-11-29). Keep commit messages short and free of anything private: no account or device names, no local paths, no pasted logs. Commits and tags use the GitHub no-reply address set in the repo's git config.
   - **Never merge a branch from before 0.4.0.** The maintainer's checkout still holds that private history (`archive-pre-0.4.0`, the `wintomac` remote, and the `int/*`, `wp/*` and `fix/*` branches made before 2026-11-29). Carry a change over as new commits on a branch cut from `main`. The checkout's `pre-push` hook refuses a push to `origin` that holds old history or a personal address; never use `--no-verify`.
9. **Tokens never touch a plain file.** Not in dev either. The refresh token lives only in the Keychain, reached through `wtm-keyhelper` in dev builds. The user answers Keychain prompts ("Always Allow" needs their password); agents never do.
10. **Attended-lite checks** (fullscreen, Game Mode, activation, perf, bench) need an unlocked screen and frontmost focus. Run them only in a time window the user has approved, and record `focus=`. Unattended runs assert identity + FullScreenGrant only.
