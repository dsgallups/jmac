# Interface: `xtask` (`cargo xtask …`)

- **Owner:** Core (WP-0.1). Each `xtask/src/<cmd>.rs` belongs to exactly one WP (table below); `main.rs` (the clap tree) and `util.rs` stay with Core.
- **Shared logic:** the dev lock protocol lives in `wtm_store::devlock`, re-exported as `wtm_testkit::locks` (created by WP-0.1 in `wtm-testkit`, owned by WP-0.4; moved to `wtm-store` by Core at M1 kickoff so the product's `WINTOMAC_DEV_WINE_LOCK` holder shares it, contract-changes "WP-0.1" item 3; Store owns the file from M1, Quality reviews protocol changes).
- **Exit codes:** 0 ok, 1 failure, 2 usage, 3 not implemented yet. `with-lock` passes its command's status through (below).

## Subcommands

| Command | Status | Owner of `xtask/src/<cmd>.rs` | What it does |
|---|---|---|---|
| `check [--only S,…] [--skip S,…]` | implemented | Core (WP-0.1) | The offline gate. Steps below. |
| `with-lock gui\|wine [--timeout SECS] [--max-wait SECS] -- <cmd…>` | implemented | Core (WP-0.1) | Holds a dev lock for a command's lifetime. |
| `locks [--clear-stale]` | implemented | Core (WP-0.1) | Prints both locks as `key=value`; exit 0. |
| `bindings [--check]` | implemented | Core (WP-0.1) | Regenerates `app/src/lib/bindings.ts` via `cargo test -p wintomac-app export_typescript_bindings`; `--check` compares and restores. |
| `audit [--no-npm]` | implemented (needs the network) | Core (WP-0.1) | `cargo deny check advisories` + `npm --prefix app audit --omit=dev` (when `app/package-lock.json` exists). Run before every merge into main. |
| `testapps [--clean] [--jobs N] [x64\|x86\|all\|imports …]` | implemented | WP-0.4 in M0, WP-1.7 from M1 | Builds `testapps/bin/*.exe` with mingw-w64 (`make -C testapps`). |
| `expectations [--check]` | implemented | WP-0.4 in M0, WP-1.7 from M1 | Generates `tests/wine/expectations.toml` from `catalog/*.toml` (the `wtm-testkit` fixture catalog while `catalog/selection.toml` is absent); `--check` fails when the file is out of date. |
| `it [--fullscreen] [--network] [--timeout SECS] [-- <nextest args>]` | implemented (Core, M0) | WP-1.7 from M1 | `cargo nextest run -p wtm-it --features wine-it[,fullscreen][,network] --profile wine`; each case takes the wine lock itself; `--fullscreen` holds `$DEV/gui.lock` for the run (`…_GUI_LOCK_HELD` to the cases); one `WTM_IT_RUN` per run; bounded by `--timeout` (4 h); exit = nextest's. A skipped case fails unless `WTM_IT_ALLOW_SKIP=1`. |
| `bench [ARGS…]` | stub, exit 3 | WP-4.4 | `bench run`, `bench compare <baseline>`. |
| `catalog [ARGS…]` | stub, exit 3 | WP-6.2 | Remote catalog signing/publishing. Also `catalog::check_hook`, run by `check`. |
| `recipes lint [PATH]`, `recipes import-protonfixes <dir>` | `lint` implemented (WP-1.6); `import-protonfixes` implemented (WP-4.3) | WP-1.6, WP-4.3 | `recipes lint` runs `wintomac recipe lint [PATH]` (default `recipes/`) through `cargo run -p wintomac-cli` (bounded at 15 min) and prints its keys and exit code (0 clean, 1 errors, 2 usage). `recipes::lint_hook`, run by `check`, does the same over `recipes/` and fails the step on an error. `import-protonfixes`: keys and rules in `wtm-compat.md` "Compat breadth". xtask does not link `wtm-compat`/`wtm-catalog` (contract-changes WP-1.6 item 4, open). |
| `protondb [--check] [--fetch] [--out DIR]` | implemented (WP-4.3) | WP-4.3 | Builds (or, with `--check`, rebuilds and compares) the ProtonDB and anti-cheat side-cars from the pinned build inputs; keys and rules in `wtm-compat.md` "Compat breadth". |
| `keyhelper [--check-stable] [--force]` | implemented | WP-1.8a | Builds the frozen-source Keychain helper into `$DEV/bin/wtm-keyhelper` when its source hash changes (built at a hash-derived path under `$DEV/keyhelper/`, re-signed ad hoc with a fixed identifier); `--check-stable` proves two clean builds give one cdhash. Details: `interfaces/wtm-steam.md`. |
| `release [--out <dir>]`, `release --archive-stub [--force]` | implemented | WP-3.8 | Preflight (no DMG target, the stub reader archived, the `launchspec_compat_` harness), `tauri build --bundles app`, inside-out ad-hoc signature, `codesign --verify --deep --strict`, `ditto -c -k --keepParent` zip, `SHA256SUMS`; `--archive-stub` copies the current stub reader to `crates/wtm-launchspec/tests/fixtures/stubs/<ver>/` (never silently replacing one). Run only when the user asks; agents never do. Unknown arguments (`--dmg`) exit 1 before anything runs. |

A WP fills in its file and keeps the declared flags; adding a flag to its own subcommand is fine, renaming or removing one is a contract change.

## `cargo xtask check`

Offline and deterministic: it never needs the network (beyond cargo fetching crates that are not cached yet) and never changes the tree. It runs every step, prints `check <step>: ok | skipped: <why> | FAILED` plus one `  - <problem>` line per finding, ends with `check: N ok, N skipped, N failed`, and exits 1 if any step failed.

| Step | Enforces |
|---|---|
| `workspace` | `default-members` = every member except `wintomac-app` and `wtm-it`; every package on edition 2024 and `GPL-3.0-or-later`; `rust-toolchain.toml` has a channel; `.cargo/config.toml` sets `MACOSX_DEPLOYMENT_TARGET = "15.0"`. |
| `deps` | The allow-list of ARCHITECTURE §3.2 (in `check.rs::allowed`) for normal and build dependencies between workspace crates; dev-dependencies may also use `wtm-testkit`. No normal edge to `wtm-testkit` from the product crates, optional or not (M0's `dev-direct-exec` edge and its `DEV_ONLY_EDGES` entry were removed in WP-1.10). An unlisted crate fails (adding one is a contract change). `wtm-launchspec`, `wintomac-stub`, `wtm-keyhelper` have no external dependencies. `anyhow` only in `xtask` and `wintomac-cli`. |
| `unsafe` | `[workspace.lints.rust] unsafe_code = "forbid"`; every package except `wtm-sys`, `wintomac-stub`, `wtm-keyhelper` sets `[lints] workspace = true` and has `#![forbid(unsafe_code)]` in each lib/bin root. The stub and keyhelper set `[lints.rust] unsafe_code = "deny"`, have `#![deny(unsafe_code)]`, and exactly one `#[allow(unsafe_code)]` (their `ffi` module) and no `#![allow(unsafe_code)]`. |
| `fmt` | `cargo fmt --all -- --check`. |
| `clippy` | `cargo clippy --locked --workspace --all-targets -- -D warnings`, then the same with `--all-features` (excluding `wintomac-app`, whose production feature needs the built frontend). |
| `tauri` | `cargo tree -e normal --workspace --exclude wintomac-app`: no root reaches `tauri` or `tauri-*`. |
| `pure` | `wtm-plan`, `wtm-compat`, `wtm-pe` have no direct dependency on tokio or a `tokio-*` crate. In the `cargo tree -p` of each of them and of `wtm-model`, tokio (if present, via `wtm-model`'s `CancellationToken`) has only the `sync` feature: no runtime, timers, I/O or macros. |
| `deny` | `cargo deny --log-level error --offline --locked check licenses bans` with `deny.toml` (duplicate-version warnings are not shown; run `cargo deny check bans` to see them). |
| `catalog`, `recipes` | Every `*.toml` parses; every value under a `sha256` key is 64 lowercase hex digits; then the owner's hook (`catalog::check_hook`, `recipes::lint_hook`; they return `Hook::NotYet` until implemented). Skipped while the directory does not exist. |
| `bindings` | `app/src/lib/bindings.ts` equals a fresh export (the file is restored afterwards). Skipped until the file exists. |
| `sidecars` | The app's three sidecar lists name the same binaries, none twice: `bundle.externalBin` in `app/src-tauri/tauri.conf.json` (each `binaries/<name>`), `SIDECARS` in `app/src-tauri/build.rs` and the third cell of each `SIDECARS` row in `app/scripts/build-sidecars.mjs`. Each row's package is a workspace package with a binary of the row's name. `externalBin` holds every binary the core runs from beside its own: the value of `wiring::DYLD_EXEC` (read from `crates/wintomac-core/src/wiring.rs`). Comments in the two source lists are not read, so a commented-out entry is not in its list. A list or the constant that cannot be read fails the step; that includes a `const SIDECARS` that is in its file twice (commented out or not) and a `build.rs` list whose entries are not as many as its `[&str; N]` says. Last, what the app's build script left: no `externalBin` name is a sidecar placeholder in `<target dir>/debug` (the step is the last one, after `clippy` and `bindings` have compiled the app in debug; `--only sidecars` reads what the last debug compile left). No cargo call, no build. |

## The dev locks

- **Paths.** `$WINTOMAC_DEV` (default `$HOME/Library/Application Support/wintomac-dev`) holds `gui.lock` and `wine.lock`. `WINTOMAC_DEV_WINE_LOCK` / `WINTOMAC_DEV_GUI_LOCK` override a lock's path (the acceptance preamble exports the first; the CLI uses the same variable). Paths must be absolute; a literal `~` is rejected.
- **Shape.** A lock is a directory made with `mkdir` plus `<lock>.owner` beside it:

  ```
  <pid> <kern.boottime sec> <worktree>      # line 1: the transitional wtm_lock layout
  cmd=<command line>
  started=<unix seconds>
  ```

  The owner file is written to a temp file and renamed, after the `mkdir` succeeds. A lock directory without an owner file (a plain `mkdir` user) is respected as held. An owner file older than its directory is a leftover and is ignored.
- **Staleness.** Stale, and reclaimed, when the directory's mtime predates `kern.boottime` or the owner pid is dead (`kill(pid, 0)` = `ESRCH`; `EPERM` counts as alive). The owner's boot field is informational and never declares a live lock stale. Reclaiming re-checks under a `<lock>.reclaim` mutex directory (itself reclaimed after 60 s).
- **Waiting.** Poll every 5 s, at most 30 min (`--max-wait`), then fail with `lock <name> held for <N> min by: <owner>`.
- **Re-entrancy.** A holder exports `WINTOMAC_DEV_WINE_LOCK_HELD=<pid>` (or `…_GUI_LOCK_HELD`) to its children. An acquisition of the same lock whose owner file names that live pid gets a re-entrant guard that releases nothing. Product code that takes the wine lock should honour this (docs/design/contract-changes.md).
- **Release.** Removes the owner file, then the directory, only if the owner file still names this holder; otherwise leaves both and reports it.
- **In-process sharing.** Inside one process, `wtm_testkit::locks::acquire_or_join` re-enters a holder taken with `acquire_shareable` (a `wtm_it::WineCase`); the owner file is unchanged. Plain `acquire` never joins.

## `cargo xtask with-lock gui|wine [--timeout SECS] [--max-wait SECS] -- <cmd…>`

- Takes the lock (waiting as above), runs the command **in its own process group** with the `…_LOCK_HELD` variable set, waits for it, ends whatever it left in that group (SIGTERM, SIGKILL after 3 s), then releases the lock. The lock is never released while a member of the group lives.
- **`wine`, R27:** after taking the lock fresh (not re-entrantly), waits up to 30 s for no Wine process (an `ntdll.so`/`wineserver` image) under the lock's directory (`$DEV`); otherwise gives the lock back and exits 1 naming them. Before releasing, Wine processes under `$DEV` get 10 s to exit (a wineserver's linger), are then killed and confirmed gone; a survivor keeps the lock (stale once `with-lock` exits; the next holder's quiet check waits for it) and turns a 0 exit status into 1.
- SIGINT, SIGTERM and SIGHUP are forwarded to the command's whole process group (a `kill -INT` of `with-lock` works without a terminal).
- `--timeout SECS` (default 1800, hard rule 6): SIGTERM to the group, SIGKILL 10 s later.
- **Exit status:** the command's; 128 + N if a signal N killed it; 124 after `--timeout`; 127 (not found) or 126 when it cannot be started; 1 when the lock could not be taken, the machine was not quiet, or the lock had to be kept; 2 for usage errors.

## `cargo xtask locks [--clear-stale]` output keys (frozen)

One `key=value` per line, exit 0 (1 only on an I/O error):

| Key | When | Value |
|---|---|---|
| `boot_time` | always | `kern.boottime` seconds |
| `<lock>.path` | always | absolute lock directory (`<lock>` = `gui`, `wine`) |
| `<lock>.state` | always | `free` \| `held` \| `stale` \| `invalid` (path is not a directory; `<lock>.error` follows) |
| `<lock>.age_s` | held, stale | seconds since the directory's mtime |
| `<lock>.owner` | held/stale without an owner file | `none` |
| `<lock>.owner_pid`, `<lock>.owner_boot`, `<lock>.owner_worktree` | owner file present | from line 1 |
| `<lock>.owner_cmd`, `<lock>.owner_started` | when recorded | from `cmd=` / `started=` |
| `<lock>.stale_reason` | stale | `predates-boot` \| `owner-dead` |
| `<lock>.cleared` | `--clear-stale` and stale | `yes` \| `no` |

Example gate: `test "$(cargo xtask locks | sed -n 's/^wine.state=//p')" = free`.
