# wintomac milestones and work packages

- **Status:** authoritative plan, v1.1 (revised after the [completeness](design/critique-completeness.md) and [feasibility](design/critique-feasibility.md) critiques; see the [scorecard's revision log](design/scorecard.md#revision-log)). **Date:** 2026-11-01. The design is [ARCHITECTURE.md](ARCHITECTURE.md) (section numbers below refer to it); the requirements are [DECISIONS.md](DECISIONS.md).
- **Shape:**
  - **M0:** Core freezes every shared contract, with Quality, Compat and UI building the harness, catalog seed and app shell on top of it. Later milestones then run their work packages (WPs) in parallel.
  - **M0-R:** runs in parallel with M0. A risk week on the spike tooling answers R1, R7, D3D8, `wineboot -u` and the fresh-install Steam pin before any product code depends on them.
  - **M1:** builds the foundations and re-runs every M0-R answer through the product as regression.
  - **M2:** the supervised session (the user's Steam login and GPTK import), as early as the tooling allows.
  - **M3:** the first playable Steam game from the UI. Export (M5) and hardening (M6) come after.

## How to read and run this plan

### Teams

| Team | Owns (default) |
|---|---|
| **Core** (integrator) | `Cargo.toml`, `Cargo.lock`, `wtm-model`, the `wintomac-core` composition root, every milestone merge |
| Store | `wtm-store`, `wtm-fetch` |
| Runtime | `wtm-runtime`, `wtm-prefix` |
| Graphics | `wtm-pe`, `wtm-render`, `wtm-plan` |
| Platform | `wtm-sys`, `wtm-shim` |
| Supervisor | `wtm-supervisor` |
| Steam | `wtm-steam`, `wtm-linux` |
| Compat | `wtm-compat`, `recipes/` |
| Export | `wtm-export`, `wtm-launchspec`, `wintomac-stub`; release, update check and version skew (M3); uninstall (M6) |
| Quality | `wtm-testkit`, `wtm-it` harness, `wtm-diag`, `testapps/`, bench |
| UI | `app/` |
| Later teams | WineBuild (M7), Linux (M8; out of scope since 2026-11-22 (the user), DECISIONS "Decided (2026-11-22)"), Arm64 (M9) |

### Ownership rules

- **Exclusive paths.** A WP's "Owns" paths are exclusive within its milestone. Shared crates are split by file:
  - `wintomac-core/src/{api,services}/<domain>.rs`, `wintomac-cli/src/cmd/<domain>.rs`, `wtm-it/tests/<domain>_*.rs`, `wtm-store/migrations/NNNN_<domain>.sql`, `xtask/src/<domain>.rs`, `catalog/<file>.toml` and `crates/wtm-sys/src/<file>.rs` each belong to exactly one WP.
  - Each WP also owns `docs/design/interfaces/<crate>.md` for the crates it owns.
- **M0 pre-declares every shared root,** so no WP ever edits one. That covers:
  - `wtm-sys/src/lib.rs` and `wtm-sys/Cargo.toml`, with every module (keychain, gamecontroller, translocation, display, …) and its framework dependencies;
  - `wintomac-core/src/{api,services}/mod.rs`;
  - the full clap tree, with every subcommand and flag of ARCHITECTURE §16.5, including later ones (`--scratch`, `--pin`, `--filter`, `install-from`, `bench compare`, `verify`, `adopt`, `storage`, `library-folder`, `update`, `uninstall`);
  - every `xtask` subcommand, as a stub in its own `xtask/src/<cmd>.rs`;
  - `wtm-it/Cargo.toml` and `wtm-it/src/` with every feature.

  A WP fills in the stubs it owns. A stub that is still unimplemented exits 3.
- **Generated bindings.** `app/src/lib/bindings.ts` belongs to no team.
  - A WP that changes a DTO in `wintomac-core/src/api/<domain>.rs` regenerates it (`cargo xtask bindings`), commits it, and logs the change in `docs/design/contract-changes.md`, bumping `CONTRACT_VERSION` if the change breaks.
  - Core regenerates the file on merge conflicts, and UI reviews DTO changes at integration.
- **CLI output keys** are frozen per command in `docs/design/interfaces/cli.md` (WP-0.3, ARCHITECTURE §16.5). Changing one is a contract change.
- **Failpoints** belong to the WP that owns the code they sit in. WP-6.1 owns the chaos tests and `docs/design/failpoints.md`, and files requests with the owners.
- **Contract changes.**
  - Changes to `wtm-model`, the core composition root, `Cargo.toml` and `Cargo.lock` go through Core. The WP appends a request to `docs/design/contract-changes.md`, Core edits `main`, and the worktrees rebase.
  - Additive changes (a new optional field, a new variant of a `#[non_exhaustive]` enum) need only Core's review.
  - A WP that needs a new crate adds it to its own crate's `Cargo.toml` with an exact version; Core hoists it at merge.

### Git

- One worktree and branch per WP: `git worktree add ../wintomac-wt/wp-1.3 -b wp/1.3-graphics main`. **M4 branches are cut from `int/m4`** (`… -b wp/<id> int/m4`; `int/m4` = `int/m3` + `wp/4.0-contracts`, M4 "Wave 0" below), never from `main` or `int/m3`: until M3 merges into `main`, `main` lacks the `int/m2` merge, so a WP tree cut from it sends the call that kills the Steam token ("Acceptance commands" below).
- Core assembles `int/m<k>` by merging WP branches in dependency order and runs the milestone's exit checks. When they pass, Core runs `git merge --no-ff int/m<k>` into `main` locally.
- **Nothing is pushed** (DECISIONS). Agents commit only when the user or the orchestrator asks.

### Size and parallel groups

- **Size** (one team):
  - **S** ≤ 2 days;
  - **M** 3–6 days;
  - **L** 1–2 weeks. Anything larger is split.
- **Parallel group:**
  - **P1:** no predecessor. The WP starts on day 1 of the milestone against M0's fakes and `DevArtifacts`, and its acceptance passes in its own worktree.
  - **P2 (after X, Y):** the acceptance needs the named WPs merged on `int/m<k>`. The WP may start coding earlier against fakes.
  - **S:** attended and sequential, because the user is the bottleneck.
  - **A-lite:** attended-lite. The check needs an unlocked screen and frontmost focus in a time window the user approved, but no user action (ARCHITECTURE §19).

### Acceptance commands

They run in bash on this Mac, from the repo root, after this preamble.

**Stop: until M3 merges into `main`, no tree without the `int/m2` merge runs any `steam` command on `$DEV/home`.** Such a tree (`main` today, and every branch cut from it) still POSTs `GenerateAccessTokenForApp` from `wtm-steam`'s `access_token`, which kills the user's Steam token, so the user must scan a new QR; and every tree shares `$DEV/home` and its Keychain item. WP-2.2's and WP-3.1's accept blocks run `steam library --refresh`, and `docs/design/checklists/steam-attended.md` starts from this preamble. So the preamble starts in the tree under test (from M4 on: an `int/m4` tree, or a WP tree cut from it) and its first gate refuses any tree without that merge. Each gate ends the shell with a `STOP:` line (`exit 1`) when it fails: run it through `bash`, and after a STOP run nothing. A tree without the merge takes a scratch `WINTOMAC_HOME` (its own Keychain scope, no token) and runs no signed-in accept line.

**M4 builds and `$DEV/home` (kickoff rule 5, risk R5).** Until the user has merged M3 into `main`, an M4 tree runs its accept lines on a scratch root, never on `$DEV/home`: M4 adds migrations 0060, 0070 and 0090 and `OutcomeRecord` schema 2, and once an M4 build opens a root, every `int/m3` binary refuses it. After the preamble, `export WINTOMAC_HOME="$DEV/it/<run>"` (a new directory) and `wintomac artifacts import-local "$DEV/downloads"`. Signed-in accept lines wait.

```sh
top="$(git rev-parse --show-toplevel)" && test -n "$top" && cd "$top" || { echo 'STOP: not inside a wintomac tree; run nothing' >&2; exit 1; }   # the tree under test
git merge-base --is-ancestor int/m2 HEAD || { echo 'STOP: this tree lacks the int/m2 merge, so its steam commands kill the Steam token; run nothing' >&2; exit 1; }
DEV="$HOME/Library/Application Support/wintomac-dev"     # downloads only ever land under here
export WINTOMAC_HOME="$DEV/home"                          # debug data root (ARCHITECTURE §5)
export WINTOMAC_DEV_WINE_LOCK="$DEV/wine.lock"            # the CLI holds it while any wineserver it started lives
cargo build -p wintomac-cli || { echo 'STOP: the CLI did not build; run nothing' >&2; exit 1; }
test "$(strings -a target/debug/wintomac | grep -c GenerateAccessTokenForApp)" -eq 0 || { echo 'STOP: this wintomac sends the call that kills the Steam token; run nothing' >&2; exit 1; }
test "$(strings -a target/debug/wintomac | grep -c 'has no Steam access token in this process')" -ge 1 || { echo 'STOP: this wintomac predates the token fix; run nothing' >&2; exit 1; }
export PATH="$PWD/target/debug:$PATH"                     # `wintomac` = the CLI
test "$(command -v wintomac)" = "$PWD/target/debug/wintomac" || { echo 'STOP: another wintomac comes first on PATH; run nothing' >&2; exit 1; }
```

**Hygiene.** A gate asserts; it never just prints. Write `test "$(cmd | grep -c X)" -eq N`, never a bare `grep -c`, which exits 1 when the count is 0. Timing gates read the frozen output keys, for example `test "$(wintomac run … | sed -n 's/^elapsed_ms=//p')" -le 4000`.

**Timed gates and the Wine lock.** While other worktrees run Wine, run a WP's timed CLI gates as one sequence under `cargo xtask with-lock wine -- bash -c '…'` (the CLI re-enters the held lock). A CLI that queues for `wine.lock` inside a timed step counts the wait against that step: `BuildTemplate`'s one 180 s deadline then runs out before the canaries, and the template is not `ready` (contract-changes "WP-1.2" item 14).

### Safety rules for every Wine-running check (ARCHITECTURE §19)

- **One Wine process tree per machine.** Every process that starts a wineserver holds `$DEV/wine.lock` until its leak sweep passes:
  - `cargo xtask it` holds it per case;
  - the CLI holds it whenever `WINTOMAC_DEV_WINE_LOCK` is set (preamble above);
  - a manual Wine command is wrapped in `cargo xtask with-lock wine -- …` (its own process group, bounded by `--timeout`, 30 min by default; the lock goes only once that group is empty and no Wine process is left under `$DEV`).
  - **A free lock is not a quiet machine (R27).** A fresh holder of `wine.lock` (`with-lock`, `WineCase`, `DirectWineExec`) waits up to 30 s for no Wine process under `$DEV` and otherwise gives the lock back and fails, naming them: a test killed by a nextest timeout leaves its Wine tree (own process groups) behind a dead owner, whose lock the next holder reclaims.
- **Fullscreen** runs only inside `cargo xtask it --fullscreen`, which takes `$DEV/gui.lock`, or under `cargo xtask with-lock gui -- <cmd>`.
- **Lock protocol** (ARCHITECTURE §19):
  - **Shape.** A lock is a `mkdir` directory plus an owner file `<lock>.owner` (pid, boot time, worktree). So plain `mkdir "$DEV/gui.lock"` / `rmdir "$DEV/gui.lock"` users still interoperate.
  - **Waiting.** Waiters give up after 30 min and print the owner.
  - **Staleness.** A lock that predates the current boot, or whose owner pid is dead, is reclaimed. A forced reboot therefore never leaves every later run waiting forever.
  - **Transitional form.** Until WP-0.1 lands `with-lock` (that is, during M0-R), use these shell functions:

  ```sh
  wtm_lock() {   # $1 = gui | wine. Waits at most 30 min; reclaims a lock left by an earlier boot or a dead pid.
    local d="$DEV/$1.lock" boot legacy waited=0 opid oboot
    boot=$(sysctl -n kern.boottime | sed -E 's/^[{] sec = ([0-9]+),.*/\1/')   # tv_sec of "{ sec = N, usec = M } <date>"
    legacy=$(sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/')     # usec: what copies of the pre-CCR-0R.3-1 snippet wrote as "boot"
    until mkdir "$d" 2>/dev/null; do
      if [ "$(stat -f %m "$d" 2>/dev/null || echo "$boot")" -lt "$boot" ]; then
        rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # left over from before this boot
      fi
      if [ -f "$d.owner" ] && read -r opid oboot _ < "$d.owner" && { [ "$oboot" = "$boot" ] || [ "$oboot" = "$legacy" ]; } && ! kill -0 "$opid" 2>/dev/null; then
        rm -f "$d.owner"; rmdir "$d" 2>/dev/null; continue            # owner died
      fi
      sleep 5; waited=$((waited + 5))
      if [ "$waited" -ge 1800 ]; then echo "lock $1 held for 30 min by: $(cat "$d.owner" 2>/dev/null)" >&2; return 1; fi
    done
    echo "$$ $boot $PWD" > "$d.owner"
  }
  wtm_unlock() { rm -f "$DEV/$1.lock.owner"; rmdir "$DEV/$1.lock" 2>/dev/null; }
  ```

  Write `$HOME`/`$DEV`, never a quoted `"~/…"`: a quoted tilde does not expand, so `mkdir` fails every time and a plain `until mkdir …` loop spins forever.

  The boot time is `kern.boottime`'s `sec` field. Before CCR-0R.3-1 (`docs/design/contract-changes.md`) this snippet's greedy `sed` captured `usec` instead, so the "predates this boot" branch never fired; copies made before the fix still write that token, which the dead-pid branch accepts.
- **After any manual Wine command:** `WINEPREFIX=<that prefix> <runtime>/bin/wineserver -k`, then `wintomac doctor --leaks`, which must exit 0. Where `wineserver -k` cannot run (below), `wintomac doctor --kill-leaks`, then `wintomac doctor --leaks`: it SIGKILLs the leaked Wine processes without Wine's environment and refuses (`error=busy`, nothing killed) while another process holds `$DEV/wine.lock` (WP-1.10).
  - On Sikarugir, `wineserver` finds `libinotify` only through the runtime's `DYLD_FALLBACK_LIBRARY_PATH` (its `PrefixEnv` value: the provider's `wine/lib`). Set it on the command itself and bound the command with a background `kill`, not with the perl `alarm` helper: SIP strips `DYLD_*` through perl, `/bin/sh` and `/usr/bin/env`, the server aborts in dyld, and the crash reporter it wakes is then counted by `doctor --leaks` (contract-changes "WP-1.8b", Core answer).
- **Attended-lite checks** (marked A-lite) need an unlocked screen, so they run only in a time window the user has approved. Each one records `focus=` in its result. Unattended runs of the same cases assert identity and FullScreenGrant only.
- **The attended queue.** A WP that implements an A-lite, fullscreen or login check it may not run unattended reports it as pending and appends it to [`docs/ATTENDED_QUEUE.md`](ATTENDED_QUEUE.md): WP id, exact command, what it proves, rough duration. The user runs the queue in one approved window, in its "Run all" order.
- **Never automate a login.** Stop at any Steam or Apple login screen and hand over to the user. The Wine Steam client never runs unattended beyond a bounded check.
- **Never build a DMG.** Always use `--bundles app`. A Finder "drag wintomac to Applications" window comes from an old spike DMG build: just close it. Nothing needs to be dragged anywhere. Dev builds are never quarantined, so the product's own "Drag jmac to Applications" note (ARCHITECTURE §24) never appears in development either.

### Riskiest unknowns, scheduled first

| Risk (ARCHITECTURE §22) | Where it is retired |
|---|---|
| R27 Wine processes from several worktrees; locks left by a crash | M0 (WP-0.1 `with-lock`, WP-0.4); M0-R uses `wtm_lock` |
| R1 DirectShim identity and Game Mode with Sikarugir's loader | **M0-R (WP-0R.1)** on spike tooling; product regression in WP-1.5 |
| R7 GStreamer/Media Foundation on Sikarugir; D3D8 on wined3d-VK | **M0-R (WP-0R.2)**; regression in WP-1.7 |
| `wineboot -u` over PrefixLink symlinks | **M0-R (WP-0R.3)**; regression in WP-1.2 |
| Fresh-install Steam pin override (non-live 1791918634) | **M0-R (WP-0R.4)**; product regression in WP-1.8b |
| R13 activation without `open -b` | WP-1.5, from `frontmost-host` |
| R24 Keychain prompts in development | WP-1.8a (`wtm-keyhelper`) |
| R22 .NET programs and the runtimes' mono | WP-1.7 (`nethello`) |
| R2 Wine-client login, `-silent`, Steamworks direct launch | M2 (WP-2.1, WP-2.3); optionally first in the M0-R sitting (WP-0R.5) |
| R3 acf adoption, R4 steamroom with our token, R5 GetOwnedGames | M2 (WP-2.2) |
| R6 D3DMetal via `WINEDLLPATH_D3DMETAL` | M2 (WP-2.4); optionally first in WP-0R.5 |
| R21 Cloud on direct spawn; DLC; redistributables in real depots | M2 (WP-2.3) |
| Keyboard mapping, Cmd-Q, controllers, mouse, audio | M2 (WP-2.5) |
| R9, R20 Scoped game prefixes and a Scoped Steam prefix | M3 (WP-3.3) |
| R22 redistributables installed from real depots | M3 (WP-3.1) |
| R15, R28 downloaded-copy flow (Gatekeeper, translocation); stub/CLI skew | M3 (WP-3.8) |
| Clean-machine onboarding over the network (T0) | M3 (WP-3.6, exit criterion 7) |
| D3D12 engine-switch policy, Game Mode hitch, VRR, capture display, display modes, HDR, notch | M4 (WP-4.2) |
| "Every backend" on a real title | M4 (exit criterion 8) |
| R23 third-party launchers; anti-cheat data | M4 (WP-4.6, WP-4.3) |
| R18, R26 storage and disk full | M4 (WP-4.10) |
| R14 export exec race, login-relaunch guard | M5 |
| R12 CM refusing old client builds; R17 msync sleep/wake; R25 AOT eviction | M6 |

### Calendar (rough, with the teams above working in parallel)

The calendar is recomputed from the critical paths, not from the P1 labels.

| Milestone | Duration | Critical path |
|---|---|---|
| M0 | 2–3 weeks | WP-0.1 (≈3 days) → WP-0.2 → WP-0.3; WP-0.4/0.5/0.6 start once WP-0.2's draft lands (≈ day 4) |
| M0-R | 1 week, in parallel with M0 | independent checks on spike tooling; plus an optional supervised sitting |
| M1 | 4–6 weeks | 1.1 → 1.2 → 1.4 → 1.5 → {1.7, 1.8b} → 1.10, shortened because `DevArtifacts` lets 1.2–1.5 accept in their own worktrees |
| M2 | two sittings of 1–2 h | after WP-1.5 and WP-1.8a/b merge (parts may already have run in the M0-R sitting) |
| M3 | 3–4 weeks | 3.9 → 3.1 → 3.2 → 3.7; onboarding and release WPs in parallel |
| M4 | 4 weeks | 4.1 → 4.2 experiments → 4.9 |
| M5 | 2–3 weeks | 5.8 + 5.1 → 5.2 → 5.7 |
| M6 | 3 weeks | |
| M7 | ≈4 weeks after M6 | |
| M8 | go/no-go review after M6; ≈6 weeks if "go" (research task first). Out of scope since 2026-11-22 (the user) | |
| M9 | only after the 2027 Apple Developer decision | |

The first Steam game plays from the CLI during M2 (around weeks 7–10) and from the UI at the end of M3 (around weeks 10–14).

---

## M0: Contracts and skeleton (Core; Quality, Compat and UI from about day 4)

- **Goal.** Core builds the workspace and every shared contract: types, seam traits, error types, catalog types, IPC schema and CLI surface. Once Core's WP-0.2 draft lands, Quality builds the test harness and fakes, Compat the catalog seed, and UI the app shell. Every later WP then compiles and tests against frozen interfaces from day 1.
- **Exit criteria (demo):**
  1. `cargo build`, `cargo nextest run` and `cargo xtask check` are green on a clean checkout.
  2. `wintomac --help` lists every subcommand and flag of ARCHITECTURE §16.5. Unimplemented ones exit 3 (`NotImplemented`).
  3. `wintomac.app` builds ad hoc with `--bundles app`, starts on `FakeCore`, shows a scripted library and passes its UI self-test.
  4. Every seam trait has a fake that passes the shared contract suite, `PrefixProcesses` and `UpdateSource` included.
  5. The catalog compiles with every INVENTORY artifact.
  6. Every cross-team type of ARCHITECTURE §4 has a full Rust definition and a contract test.
  7. `docs/design/interfaces/cli.md` lists every command's output keys, with one snapshot test per command against `FakeCore`.
  8. Every shared root is pre-declared (see "Ownership rules"). `cargo xtask with-lock` and `cargo xtask locks` pass their tests, including reclaiming a lock whose owner boot time predates the current boot.

### WP-0.1 Workspace, toolchain and xtask: Team Core · M · P1 (first)

- **Owns:**
  - `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/config.toml`, `.config/nextest.toml`, `deny.toml`, `.gitignore`;
  - removal of `src/main.rs`;
  - every `crates/*/Cargo.toml` and an empty `lib.rs`/`main.rs` per crate;
  - `xtask/**`.
- **Consumes:** [S05 §5c](spikes/05-toolchain.md) pins, research 07 §11, ARCHITECTURE §3.
- **Tasks:**
  1. **Virtual workspace** (resolver 3, edition 2024), with `default-members` = all crates except `app/src-tauri` and `wtm-it`.
  2. **Pre-populate `[workspace.dependencies]`** with exact pins:
     - tokio 1.54.1, tokio-util 0.7.20, serde 1.0.229, serde_json 1.0.154, thiserror 2.0.21;
     - tauri 2.12.5, tauri-build 2.7.4, `tauri-specta =2.0.0-rc.26`, `specta =2.0.0-rc.26`, `specta-typescript =0.0.13`;
     - reqwest 0.13, liblzma 0.4.9, goblin 0.10.7, keyvalues-parser 0.2.4, steam-vdf-parser 0.1.2;
     - steamroom-client 0.3.0, steam-vent 0.5.0;
     - rusqlite, plist, objc2 family, async-trait, qrcode, minisign-verify, fail, proptest, insta, httpmock, tracing, tracing-subscriber.
  3. **Profiles:** `release`, `release-fast`, and `opt-level = "z"` for the stub. Set `MACOSX_DEPLOYMENT_TARGET = "15.0"` in `.cargo/config.toml`.
  4. **`with-lock` and `locks` first**, because M0-R and every Wine check need them. They implement the dev lock protocol of ARCHITECTURE §19: `mkdir` lock plus owner file, a 30-minute bounded wait, and stale reclaim by boot time or dead pid. Read the boot time as `kern.boottime`'s `tv_sec`: the struct, or the first `sec = ` field of `sysctl -n kern.boottime` (never a greedy match that lands on `usec`). Until M0-R's tools are frozen, a dead-pid lock whose owner file carries this boot's `tv_usec` token is reclaimed too (CCR-0R.3-1). As merged, `wtm-testkit::locks` parses the text anchored on the first `sec = ` and never trusts the owner file's boot field: a lock is stale only when its directory predates the boot or its owner pid is dead, whatever the token. The shared logic lives in `wtm-testkit::locks`, which WP-0.1 creates and WP-0.4 then owns.
  5. **`cargo xtask check`:**
     - `fmt --check` and `clippy -D warnings`;
     - the corrected dependency-graph allow-list (§3.2) from `cargo metadata`;
     - tauri-free crates;
     - `forbid(unsafe_code)` everywhere except `wtm-sys`, `wintomac-stub` and `wtm-keyhelper` (the last two: exactly one `#[allow(unsafe_code)]` module each);
     - no tokio runtime in pure crates;
     - `cargo deny check licenses bans`;
     - catalog and recipe validation;
     - the bindings snapshot.

     It stays offline and deterministic.
  6. **Every other xtask subcommand as a stub in its own file:** `audit` (advisories + `npm audit --omit=dev`, needs the network, run before merges), `testapps`, `expectations`, `it [--fullscreen] [--network] [-- <nextest args>]`, `bindings`, `bench`, `catalog`, `recipes`, `protondb`, `keyhelper`, `release`.
- **Accept:**
  ```sh
  cargo build && cargo xtask check
  test "$(cargo tree -e normal -p wintomac-core | grep -c tauri)" -eq 0
  otool -l target/debug/wintomac | grep -A4 LC_BUILD_VERSION | grep -q 'minos 15.0'
  cargo nextest run -p xtask -p wtm-testkit -E 'test(lock_)'   # stale by boot time, stale by dead pid (incl. the legacy usec token), 30-min bound (paused clock), mkdir interop
  cargo xtask locks                                              # prints the state of gui.lock and wine.lock; exit 0
  ```

### WP-0.2 Domain contracts (`wtm-model`): Team Core · L · P1

- **Owns:** `crates/wtm-model/**`, `docs/design/contract-changes.md`, `docs/design/interfaces/README.md`.
- **Consumes:** ARCHITECTURE §4, §6 (catalog types), §3.3 (errors, IPC rules).
- **Tasks:**
  1. Every type and seam trait of §4: ids, provenance, game, runtime, render, prefix, config, plan, job, session, `CoreEvent`, `JobCx`, `EventSink`. A **draft** with the seam traits and catalog types lands by about day 4, so WP-0.4, WP-0.5 and WP-0.6 can start.
  2. **The cross-team types in full**, each with a contract test: `PlanInputs`, `PrefixOp`, `RedistStep`, `InstalledRuntime`, `ResolvedRequirements`, `WineTool`, `PrefixHandle`, `ToolOutput`, `ProcessSpec`, `StartedProcess`, `SessionIo`, `SteamNeeds`, `CloudPolicy`, `Deadlines`, `IconImage`, `DepotRequest` (with `dlc`, `language`, `branch`), `FocusState`. Also `SessionKind::Export(ExportMode)`, the `PrefixProcesses` and `UpdateSource` traits, and the new `JobKind`s and `Outcome::NeedsLauncher`.
  3. `CoreError` with its closed `ErrorKind`, `NoSpace` included.
  4. `EnvSet`, with ordered entries plus provenance and the **SIP guard** (refuses exec targets under `/bin`, `/sbin`, `/usr` except `/usr/local`, and `/System` when `DYLD_*` is present).
  5. `PrefixEnv`, constructible only from (`PrefixMeta`, `InstalledRuntime`, `ResolvedRequirements`).
  6. Catalog types with `deny_unknown_fields`, including `launchers.toml`, `redists.toml` and `steam_prefix.drives`.
  7. The `specta` feature, following the IPC type rules (no `u64`/`f64`; `Bytes`/`Millis` as `Number`).
  8. Insta snapshots of the serde shapes.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-model
  cargo xtask check
  cargo test -p wtm-model --features specta -- specta_export   # exports with no BigInt error
  ```

### WP-0.3 Core facade, IPC schema and CLI tree: Team Core · L · P2 (after WP-0.2 draft)

- **Owns:**
  - `crates/wintomac-core/**`, including every `src/{api,services}/<domain>.rs` stub and both `mod.rs` roots;
  - `crates/wintomac-cli/**`, including every `src/cmd/<domain>.rs` stub;
  - `crates/wtm-store/migrations/0001_core.sql`;
  - `docs/design/interfaces/cli.md`.
- **Consumes:** WP-0.2 types, ARCHITECTURE §16.
- **Tasks:**
  1. `CoreApi` trait with `Core`, whose services are not yet implemented, and `FakeCore`, which has a scripted library, jobs, sessions and Steam states.
  2. `JobManager`, `EventBus` and progress coalescing at ~10 Hz, ported from `spikes/toolchain`.
  3. Every IPC DTO and command signature of §16.3, `CONTRACT_VERSION`, and the `sessions` service skeleton as the single composer of shim, plan and supervisor (§3.2).
  4. The full clap tree of §16.5, every subcommand and flag, with exit codes 0 ok, 1 failure, 2 usage, 3 not implemented, 4 needs user action.
  5. `docs/design/interfaces/cli.md`: the `key=value` and `--json` keys per command (§16.5 output contract), with one insta snapshot test per command on `FakeCore`.
  6. A panic hook in the CLI that writes `crash/<ts>.log`.
- **Accept:**
  ```sh
  cargo nextest run -p wintomac-core -p wintomac-cli          # includes the per-command output snapshots
  wintomac --help && { wintomac canary; test $? -eq 3; }
  ```

### WP-0.6 App shell on FakeCore: Team UI · M · P2 (after WP-0.3 tasks 1 and 3)

- **Owns:** `app/**` (the first `app/src/lib/bindings.ts` included).
- **Consumes:** `CoreApi`, the DTOs, ARCHITECTURE §16.1, §16.4.
- **Tasks:**
  1. The app shell:
     - SvelteKit 3.1 SPA (`vite.config.ts` only), TS 6.0.3;
     - plugins: single-instance first, dialog, opener, notification, window-state, log;
     - sidecar-placeholder `build.rs`, `bundle.targets = ["app"]`, ad-hoc signing.
  2. `ChannelSink` and every IPC command, served by `FakeCore`.
  3. The `export_typescript_bindings` test that writes `app/src/lib/bindings.ts`.
  4. `WINTOMAC_FAKE_CORE=1` and `WINTOMAC_SELFTEST=<suite>`, as in spike 05 §3.
  5. **Crash handling:**
     - the Rust panic hook;
     - a window reload when the WebView content process terminates;
     - a root error boundary.
  6. The string catalog `app/src/lib/strings/en.json`, with copy for every `ErrorKind`, and a test that none is missing.
- **Accept:**
  ```sh
  npm --prefix app ci && npm --prefix app test && npm --prefix app run check
  cargo test -p wintomac-app export_typescript_bindings && git diff --exit-code app/src/lib/bindings.ts
  npm --prefix app run tauri build -- --bundles app
  codesign --verify --deep --strict target/release/bundle/macos/wintomac.app
  WINTOMAC_FAKE_CORE=1 WINTOMAC_SELFTEST=ui perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 90 \
    target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
  ```

### WP-0.4 Test harness, fakes and test apps: Team Quality · M · P2 (after WP-0.2 draft)

- **Owns:** `crates/wtm-testkit/**`, `crates/wtm-it/{Cargo.toml,src/**}`, `testapps/**` (copied from `spikes/testapps`; `spikes/` stays untouched), `tests/wine/expectations.toml`.
- **Consumes:** WP-0.2 seam traits; `spikes/graphics/results/v2/summary.tsv`.
- **Tasks:**
  1. A fake for every seam trait.
  2. A contract-suite macro, so real and fake implementations run the same conformance tests.
  3. The `fake-wine` and `fake-wineserver` binaries. They can exit N, hang, spawn children carrying `WINEPREFIX`, print `metal-HUD:` lines, emit `err:sync:msync_init`, and imitate a WineDbg hang.
  4. `DirectWineExec`: a deadline-bounded `std::process` implementation of `WineExec`, and a minimal `PrefixProcesses` (`spawn` with a ready probe and a deadline), with `env_clear()` and `wineserver -k`. Runtime, Graphics and Steam use it until the supervisor lands. It takes the dev Wine lock like the product does.
  5. **`DevArtifacts`**: a `RuntimeProvider`/renderer source over the trees already extracted from sha-verified archives in `$DEV/runtimes` and `$DEV/renderers`, plus a minimal template built on demand under `$DEV/it/<run>`. This lets WP-1.2–1.5 and 1.8b accept in their own worktrees before `import-local` lands.
  6. Lock helpers (`wtm-testkit::locks`, shared with `xtask`), the screen-lock check, the memory check (≥ 20% free), the focus-state probe and the leak-sweep assertion.
  7. **`frontmost-host`**: a tiny AppKit app (on `wtm-sys` activation wrappers), launched with `open`. It spawns a test case and yields activation as the real app does, for the R13 and T5 cases.
  8. The nextest `wine` profile (test group `max-threads = 1`), whose setup takes `$DEV/wine.lock` per case.
  9. New test apps: `crashtest.exe` (null dereference) and `nowindow.exe` (sleep loop, no window).
  10. `cargo xtask expectations`, which generates `tests/wine/expectations.toml` from the spike summary. Each of the 34 Sikarugir rows (5 fullscreen) is mapped to the plan that would produce it. Rows for configurations the planner never produces are marked `not-planned`, and new plan cases with no spike row are marked `new`.
- **Accept:**
  ```sh
  cargo xtask testapps && ls testapps/bin/{hello64,d3d11tri,crashtest,nowindow}.exe
  cargo nextest run -p wtm-testkit                               # contract suite, fakes, DevArtifacts on a fixture tree, locks
  cargo xtask expectations --check
  ```

### WP-0.5 Catalog seed: Team Compat · M · P2 (after WP-0.2 draft)

- **Owns:** `catalog/**`, `crates/wtm-catalog/**`. Each file's later owner (ARCHITECTURE §6) reviews its seed.
- **Consumes:** [spikes/INVENTORY.md](../spikes/INVENTORY.md), ARCHITECTURE §6, §10.2, spike 03 (Steam client manifests 1792618285 and 1791918634, CEF flags).
- **Tasks:**
  1. `runtimes.toml`: Sikarugir, Gcenx 11.21 and dappermint 4.8.1, with full sha256s, layouts (loader = `lib/wine/x86_64-unix/wine`), caps, quirks and `requires` (Sikarugir's provider with the GStreamer `extra_subpaths` and `caps.gstreamer = true`, ARCHITECTURE §6, CCR-0R.2-1).
  2. `renderers.toml`: DXMT, both DXVK-macOS archives, MoltenVK 1.4.2, WineMetalGL, cnc-ddraw, the builtins, and the experimental VKD3D-Proton set (`user_fetched`).
  3. `selection.toml` from §10.2.
  4. `signatures.toml` from the spikes' failure strings, including the DRM, launcher and disk-full classes of §10.5, plus M0-R's "wineserver died" pair (ARCHITECTURE §7.6, CCR-0R.4-2).
  5. `steam.toml`: pin 1792618285, CEF flags, `downloader.default = "steamroom"`, `library_location = "shared"`, `steam_prefix.drives = "open"`, a Cloud default. Plus manifest texts under `catalog/steam-client/<build>/`, copied from `$DEV/downloads/steam-client-manifests`:
     - 1792618285 (`win64-live.vdf`);
     - the non-live 1791918634 (`win64-8307b173261b.vdf`), used to prove pinning.
  6. `components.toml`: SteamSetup `7d365453…12bcb` and DepotDownloader `60e80c7c…f6a5`.
  7. Empty `testgames.toml` and `macos.toml`. Schema-only `redists.toml`. `launchers.toml` lists the four §10.1 launchers with their UX text and **empty** markers (`files`/`pics_keys`), because task 4's launcher signatures name them; detection behaves as with an empty file, and WP-4.6 adds the markers (CCR-0.5-3 item 4).
  8. A `build.rs` in `wtm-catalog` that compiles the catalog in and validates it.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-catalog     # sha256s well-formed, requires resolvable, selection ids exist
  cargo xtask check
  ```

---

## M0-R: Risk week on spike tooling (in parallel with M0)

- **Goal.** Answer the risks that would change the launch model, the supervisor's spawn path or Steam provisioning before product code depends on them. Ten teams would otherwise sit idle during M0, and these checks take days on the tools the spikes left behind.
- **Rules.**
  - `spikes/` stays untouched. Adapted copies of spike scripts live in `tools/m0r/<topic>/`, owned by the WP below and frozen afterwards like `spikes/`. Outputs go under `$DEV/m0r/`.
  - The native-feel tools are hard-wired to dappermint (`spikes/native-feel/env.sh`). The R1 copy switches them to Sikarugir, with `SikarugirAppWine11=1`, the Gcenx 11.21 `DYLD_FALLBACK_LIBRARY_PATH` (reaching wine and wineserver) and `VK_DRIVER_FILES`.
  - Every Wine run takes `wtm_lock wine`, and every fullscreen run also takes `wtm_lock gui` (see "Safety rules"), until WP-0.1's `cargo xtask with-lock` lands.
  - Every run ends with `wineserver -k` for its prefix and a check that no Wine process is left: `test "$(lsof -w -n -P -d txt -Fpn | grep -cE '^n.*/(ntdll\.so|wineserver)$')" -eq 0`. It counts every process that maps an `ntdll.so` or is a `wineserver`. `pgrep -f` cannot do this: Wine rewrites each client's argv to its Windows command line, so the game and the helpers no longer match (CC-0R1-2).
- **Exit criteria:**
  1. `docs/design/m0r/{r1-directshim,media-d3d8,wineboot-u,steam-pin}.md` record PASS/FAIL with evidence lines and numbers.
  2. If a risk failed, its design change is filed in `docs/design/contract-changes.md` before M1 starts (for example R1 → `SpawnEmbedded` as the library default).
  3. Each answer names the M1 WP that re-runs it through the product as regression.

### WP-0R.1 R1: DirectShim on Sikarugir's loader: Team Platform · S · P1 (+ A-lite)

- **Owns:** `tools/m0r/r1/`, `docs/design/m0r/r1-directshim.md`.
- **Tasks:**
  1. Build an `NF-LoaderMain`-style bundle whose `CFBundleExecutable` is a clone of Sikarugir's `lib/wine/x86_64-unix/wine`, with an `ntdll.so` symlink. `lsregister -f` it.
  2. Spawn it directly with `d3d11tri.exe` (DXMT via `WINEDLLPATH_DXMT`), first windowed, then fullscreen under the GUI lock.
  3. **Unattended pass:**
     - `lsappinfo` shows the bundle ID and name;
     - gamepolicyd logs `Found game … labelReason=infoPlist`;
     - FullScreenGrant goes to the shim pid. `paused` is accepted.
  4. **A-lite**, if the user approves a window: Game Mode `on`, and the time to it.
  5. Record the 15 s exit linger seen once in S04 over 20 windowed runs.
- **Accept:**
  ```sh
  grep -q 'labelReason=infoPlist' "$DEV/m0r/r1/gamepolicyd.log" && grep -q 'FullScreenGrant' "$DEV/m0r/r1/gamepolicyd.log"
  grep -Eq '^verdict: (PASS|FAIL)' docs/design/m0r/r1-directshim.md
  test "$(lsof -w -n -P -d txt -Fpn | grep -cE '^n.*/(ntdll\.so|wineserver)$')" -eq 0   # no Wine process left (CC-0R1-2)
  ```

### WP-0R.2 Media Foundation and D3D8 on Sikarugir: Team Quality · S · P1

- **Owns:** `tools/m0r/testapps/` (sources for `mfplay` and `d3d8tri`, built with mingw-w64; they move into `testapps/` in WP-1.7), `docs/design/m0r/media-d3d8.md`.
- **Tasks:**
  1. `mfplay.exe` plays a tiny CC0 clip through Media Foundation and prints `PASS mf` or `FAIL mf`.
  2. `d3d8tri.exe` and `d3d8tri32.exe` draw a triangle.
  3. Run each on Sikarugir in a throwaway clone of a spike prefix, with `WINE_D3D_CONFIG=renderer=vulkan` and MoltenVK 1.4.2 for D3D8, windowed, 60 frames, under deadlines.
- **Accept:**
  ```sh
  grep -Eq '^mfplay: (PASS|FAIL)' docs/design/m0r/media-d3d8.md && grep -Eq '^d3d8tri32: (PASS|FAIL)' docs/design/m0r/media-d3d8.md
  ```

### WP-0R.3 `wineboot -u` over PrefixLink symlinks: Team Runtime · S · P1

- **Owns:** `tools/m0r/wineboot-u/`, `docs/design/m0r/wineboot-u.md`.
- **Tasks:** in a clone of a settled Sikarugir prefix, symlink cnc-ddraw's `ddraw.dll` into `system32` (the PrefixLink shape), run `wineboot -u`, and record whether the link survives, is replaced or is restored. Repeat with a builtin-marked DLL.
- **Accept:**
  ```sh
  grep -Eq '^verdict: (kept|replaced|restored)' docs/design/m0r/wineboot-u.md
  ```

### WP-0R.4 Fresh-install Steam pin with a non-live build: Team Steam · S · P1

- **Owns:** `tools/m0r/steam-pin/`, `docs/design/m0r/steam-pin.md`.
- **Tasks:**
  1. On a fresh Sikarugir prefix (a new clone under `$DEV/m0r/steam-pin/`, never the user's), run `SteamSetup.exe /S`.
  2. Run the first `steam.exe` with `-overridepackageurl http://127.0.0.1:<port>/`. An HTTP/1.1 server serves the **1791918634** manifest and the packages already in `$DEV/downloads/steam-client-pinned/1791918634` (`python3 -I`).
  3. Stop at the login window; nobody logs in. No `-cef-enable-debugging` is needed, because health comes from log files.
  4. Record which host stage 1 used.
- **Accept** (all three must hold, otherwise the pin is a silent fallback):
  ```sh
  L="$DEV/m0r/steam-pin/pfx/drive_c/Program Files (x86)/Steam/logs"
  grep -q 'Client version: 1791918634' "$L/steamui_login.txt"
  grep -q "source = '-overridepackageurl'" "$L/bootstrap_log.txt"
  test "$(grep -c 'client-update.steamstatic.com/steam_client_win64' "$L/bootstrap_log.txt")" -eq 0
  ```

### WP-0R.5 Optional early supervised sitting: Team Steam + Graphics · S · S

- **Offered to the user, not required.** If they agree, the M2 checks that need only spike tooling run now:
  - R2: Wine-client login and the `-silent` relaunch, on a fresh clone of `$DEV/prefixes/steam-sik` (`spikes/steam/sik.sh` adapted in `tools/m0r/steam-pin/`);
  - R3: acf adoption with `spikes/steam/write_acf.py`;
  - R6: GPTK import and the D3DMetal triangle.
- **Rules.** The M2 session rules apply. Results go to `docs/design/m0r/sitting.md`, and M2 then re-runs them through the product CLI as shorter regression checks. If the user declines, M2 runs as planned.

---

## M1: Foundations and risk regression (unattended, plus A-lite checks)

- **Goal.** On Sikarugir, any test app runs through the real install transaction, template, planner, PrefixHost and shim, with the renderer auto-selected, and reproduces the spike-02 verdicts.
  - Every M0-R answer is re-run through the product as regression.
  - The Steam client reaches its login window from product code, on the non-live pin.
  - The UI shell runs on `FakeCore`.
- **Exit criteria (demo):**
  1. `wintomac artifacts import-local "$DEV/downloads"` installs the onboarding set (§8.3) with no network, and the Sikarugir template is `ready`.
  2. `wintomac run --exe testapps/bin/d3d11tri.exe -- --frames 300` auto-selects DXMT (FL 11_1) through a DirectShim. `wintomac plan` shows each value's layer.
  3. `cargo xtask it` matches `tests/wine/expectations.toml` for Sikarugir: every mapped spike row plus the `new` plan cases (WP-0.4 task 10). There are **0 leaked processes** after every case.
  4. **Unattended:** `cargo xtask it --fullscreen` shows shim identity and FullScreenGrant for Sikarugir (R1 regression). **A-lite:** Game Mode `on`, and activation from `frontmost-host` without `open -b` (R13).
  5. Crash → classified ≤ 4 s (asserted from `elapsed_ms`). `kill -9` of wintomac mid-session → the session is re-adopted on restart.
  6. The `mfplay`, `d3d8tri` and `nethello` verdicts are recorded.
  7. `wintomac steam client provision --scratch --pin 1791918634 --timeout 150` reaches `login_required`, and the three WP-0R.4 log assertions hold. Then it stops cleanly.
  8. The app's UI self-test passes on `FakeCore`. The `.app` size is recorded against the 40 MB budget.

### WP-1.1 Store, fetch and artifacts: Team Store · L · P1

- **Owns:**
  - `crates/wtm-store/**` (except migrations other than `0010_artifacts.sql`), `crates/wtm-fetch/**`;
    - `wtm-store/src/devlock.rs` and `devlock/tests.rs` came from `wtm_testkit::locks` at M1 kickoff (contract-changes "WP-0.1" item 3). Store keeps them; a change to the protocol is reviewed by Quality, and its `lock_` tests stay the conformance suite;
  - `catalog/components.toml`;
  - `crates/wintomac-core/src/{api,services}/artifacts.rs`, `crates/wintomac-cli/src/cmd/artifacts.rs`, `crates/wtm-it/tests/store_*.rs`.
- **Consumes:** `ArtifactRef`, `Provenance`, `JobCx`, `CoreError`, `wtm-catalog`.
- **Tasks:**
  1. `Paths` for every root in §5.
  2. Receipts and commit markers, `flock` locks, the SQLite WAL migration runner, and the jobs journal.
  3. The install transaction, steps 1–7 of §8.1, each with a failpoint. Step 8 is a hook that runtimes register. Step 7 commits with no write bit anywhere: files `0444`, executables and directories `0555` (ARCHITECTURE §5 rule 10, CCR-0R.3-2).
  4. Resumable fetch (`Range`/`If-Range`, mirror order, backoff) and safe extraction (tar.xz/gz/zst, zip) with the pre-scan.
  5. `import-local`: walk a directory and adopt files whose sha256 matches a catalog entry.
  6. Verify and repair, refcount GC, and startup cleanup of unmarked directories. Verify treats a write bit in a committed tree as damage; GC, Repair and uninstall restore `u+w` on a tree's directories before deleting it (§5 rule 10).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-store -p wtm-fetch        # hostile tar/zip fixtures: abs path, .., symlink escape, setuid, bomb
  cargo nextest run -p wtm-it --features failpoints -E 'test(store_)'
  wintomac artifacts import-local "$DEV/downloads" && wintomac artifacts verify --all
  test "$(wintomac artifacts list | sed -n 's/^installed=//p')" -ge 8     # the onboarding set
  wintomac artifacts install component/depotdownloader-3.4.0 --refetch   # real GitHub fetch, sha 60e80c7c… verified
  wintomac doctor --json | grep -q '"staging_leftovers":0'
  ```

### WP-1.2 Runtime, templates and prefixes: Team Runtime · L · P1 (the CLI timing gates: P2, after 1.1)

- **Owns:**
  - `crates/wtm-runtime/**`, `crates/wtm-prefix/**`, `catalog/runtimes.toml`;
  - `crates/wtm-store/migrations/0020_prefix.sql`;
  - `crates/wintomac-core/src/{api,services}/prefix.rs`, `crates/wintomac-cli/src/cmd/{prefix,template}.rs`, `crates/wtm-it/tests/{runtime,prefix}_*.rs`.
- **Consumes:** `RuntimeSpec`, `InstalledRuntime`, `PrefixMeta`, `PrefixEnv`, `PrefixProcesses`/`WineExec` (`DirectWineExec` until WP-1.5 lands: in tests directly, in the core through `Seams.prefix_processes`, which the CLI fills with it when built with `--features dev-direct-exec`; prefixes and templates become known through `PrefixProcesses::attach`), `DevArtifacts` (until WP-1.1's `import-local` merges), `wtm-store`, `wtm-catalog`.
- **Tasks:**
  1. `InstalledRuntime` facts: loader, ntdll, wineserver, `base_env` including `requires` with `must_reach` and `extra_subpaths`, and `GST_REGISTRY` under `cache/gstreamer/` for a provider that carries GStreamer (ARCHITECTURE §11.3, CCR-0R.2-1).
  2. Providers for Sikarugir, Gcenx and dappermint, the last gated on macOS ≥ 26.
  3. `BuildTemplate` (§9.1) as the step-8 hook, with a 180 s deadline. The `d3d9tri32` canary runs on wined3d-GL (CCR-0R.2-2). After `ready`, the same job runs the **media pre-warm** (§9.1, CCR-0R.2-1 item 4): one `mfplay.exe` probe (`testapps/bin/mfplay.exe` with `testapps/media/clip.mp4`, where WP-1.7 moved it; `Contents/Resources/testapps` in a shipped app) that fills `GST_REGISTRY` and Rosetta's cache for the provider's GStreamer plugins. It is outside `BuildTemplate`'s timing and pass rule, is skipped while the registry file exists, and its failure is a warning.
  4. The offline hive editor (`OfflineHive`), with fixtures generated from a fresh template and redacted.
  5. Clone + meta, runtime-path fixup, `RealDirs`, `DrivePolicy::Scoped` (remove `z:`, map `d:`).
  6. PrefixLink apply/revert with a manifest, snapshots, and `RENAME_SWAP` rollback. Refuse a builtin-stamped target unless neither the file nor its directory has a write bit (§9.2; this allows WineMetalGL's `winemetalgl.dll` from the read-only store, CCR-0.5-2). `DevArtifacts` trees under `$DEV/renderers` are writable, so a test that links a stamped file uses a read-only clone (`cp -c`, then `chmod -R a-w`).
  7. The `MigratePrefix` `InPlaceUpgrade` path.
  8. **Risk checks:**
     - a Scoped template passes `hello64`/`hello32` and fonts load;
     - `wineboot -u` over PrefixLink symlinks matches the M0-R verdict (WP-0R.3), and reconcile restores the links if `wineboot -u` replaced them and checks each target's sha256, since a write-through keeps the link (CCR-0R.3-2);
     - clone ≤ 0.5 s.
  9. The template's `mscoree,mshtml` are disabled only during `wineboot -i` (ARCHITECTURE §8.2).
  10. Offline hive parse failures surface as a typed error. The "Restore last good" path itself lands in WP-3.3.
- **Accept** (cold = a fresh `WINTOMAC_HOME`, so the runtime path is new to Rosetta):
  ```sh
  cargo nextest run -p wtm-runtime -p wtm-prefix
  # the preamble's plain build: the supervisor is the product's PrefixProcesses (no dev-direct-exec needed)
  export WINTOMAC_HOME="$DEV/it/m1-cold-$(date +%s)" && wintomac artifacts import-local "$DEV/downloads"   # cold: its step 8 builds the Sikarugir and Gcenx templates (phase times on stderr)
  test "$(wintomac template build runtime/sikarugir-11.0_1 --rebuild | sed -n 's/^elapsed_ms=//p')" -le 45000   # first rebuild ≤ 45 s
  test "$(wintomac template build runtime/sikarugir-11.0_1 --rebuild | sed -n 's/^elapsed_ms=//p')" -le 30000   # warm path ≤ 30 s
  test "$(wintomac prefix create --scratch m1-clone | sed -n 's/^elapsed_ms=//p')" -le 500
  export WINTOMAC_HOME="$DEV/home"
  cargo xtask it -- -E 'test(prefix_)'   # scoped hello64/32, PrefixLink revert byte-identical, wineboot -u verdict, migrate
  wintomac doctor --leaks
  ```

The old WP-1.3 was larger than L, so it is split between two Graphics sub-teams with disjoint crates.

### WP-1.3a PE scan, renderers and the D3DMetal importer: Team Graphics (A) · L · P1

- **Owns:**
  - `crates/wtm-pe/**`, `crates/wtm-render/**`, `catalog/renderers.toml`;
  - `crates/wtm-store/migrations/0030_library.sql`;
  - `crates/wintomac-core/src/{api,services}/d3dmetal.rs`, `crates/wintomac-cli/src/cmd/d3dmetal.rs`, `crates/wtm-it/tests/select_d3dmetal_*.rs`.
- **Consumes:** `ApiProfile`, `RendererSpec`, `InstallStrategy`, `IconImage`, `wtm-catalog`.
- **Tasks:**
  1. The goblin scan (§10.1): imports, delay imports, side files, engine detection, DRM (`.bind`, `steam_api`), `Machine`. Also launcher markers, `installscript.vdf`/`_CommonRedist` detection, and the manifest-only variant on a file list.
  2. `RT_GROUP_ICON` extraction to `IconImage` (used by WP-5.4 through the core).
  3. Strategy resolution per lane caps, and builtin marking as a derived artifact.
  4. The D3DMetal import job (§8.4), tested against a mock DMG built with `hdiutil create` from a fake `redist/` layout (the signature check is stubbed only in tests).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-pe -p wtm-render     # every testapps/bin/*.exe → right API and bitness; icons decode; KK rejected (arm64)
  cargo nextest run -p wtm-it -E 'test(select_d3dmetal_import_mock)'
  ```

### WP-1.3b Planner, library service and `explain`: Team Graphics (B) · L · P1

- **Owns:**
  - `crates/wtm-plan/**`, `catalog/selection.toml`;
  - `crates/wintomac-core/src/{api,services}/library.rs`, `crates/wintomac-cli/src/cmd/{game,plan}.rs`, `crates/wtm-it/tests/select_*.rs` (except `select_d3dmetal_*`).
- **Consumes:** `PlanInputs`, `LaunchPlan`, `EffectiveConfig` (from WP-1.6's `resolve`, faked until it lands), the `ApiProfile` fake until WP-1.3a merges.
- **Tasks:**
  1. `plan()` and `advance()` (pure), with `Rejection` reasons, `EnvSet` assembly (§11.3) and `PrefixOp` generation (WineMetalGL and cnc-ddraw links, registry deltas).
  2. The classification order of §10.5: DRM, launcher and disk-full signatures come before renderer advance.
  3. Insta plan snapshots for every row of §10.2 and for Appendix A. D3D8/D3D9 are GL-first (`catalog/selection.toml`, CCR-0R.2-2).
  4. Library service: `game add`, `plan`, `explain`, emitting the frozen `chain[N]=`, `prefix=` and `layer=` keys.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-plan                  # d9vk never auto; DRM signature → SteamNotReady, never an advance
  wintomac plan --exe testapps/bin/d3d11tri.exe   | grep -q 'chain\[0\]=dxmt-0.80'
  wintomac plan --exe testapps/bin/d3d9tri32.exe  | grep -q 'chain\[0\]=wined3d-gl'   # CCR-0R.2-2; chain[1]=wined3d-vk
  wintomac plan --exe testapps/bin/gltri.exe      | grep -q 'chain\[0\]=winemetalgl-3.9.0'
  wintomac plan --exe testapps/bin/d3d12tri32.exe | grep -q 'chain\[0\]=vkd3d-wine'
  ```

### WP-1.4 macOS FFI and shim writer: Team Platform · L · P1

- **Owns:** `crates/wtm-sys/**` (except `src/keychain.rs`, `src/gamecontroller.rs`, `src/translocation.rs`; all module declarations come from M0), `crates/wtm-shim/**`, `crates/wtm-it/tests/shim_*.rs`.
- **Consumes:** `wtm-model` (`LaunchModel`, `Qos`, `IconImage`, `FocusState`), `InstalledRuntime` (loader, ntdll), `DevArtifacts`.
- **Tasks:**
  1. `posix_spawn` with QoS, `SETPGROUP`, `CLOEXEC_DEFAULT`, `addchdir` and file-backed fds.
  2. kqueue `NOTE_EXIT`/`EVFILT_VNODE`, `proc_pidinfo` (start time, and the cwd from `PROC_PIDVNODEPATHINFO`), `proc_pidpath` and `KERN_PROCARGS2`, `CGWindowListCopyWindowInfo` (owner pid and bounds), the notify-key reader, `CGSSessionScreenIsLocked`. The §7.5 sweep attributes Wine processes by pid, executable and cwd, because their environment is not readable [M WP-0R.1].
  3. `yieldActivation` + `NSRunningApplication.activate`, and the safe wrappers that `frontmost-host` uses. The focus-state probe.
  4. `clonefile`, `renamex_np`, `NSProcessInfo` activity, and the `lsregister` and `codesign` wrappers.
  5. The shim writer (§11.2), exposed as `wtm_shim::ensure(game, runtime, IconImage)`: Info.plist, loader clone (given `u+w`, since the store is read-only: §5 rule 10), `ntdll.so` symlink, inside-out ad-hoc signature, `lsregister -f`, `.metadata_never_index`, pre-warm hook. The core `sessions` service calls it; the supervisor never does.
  6. The "Steam (Windows)" non-game shim variant.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-sys -p wtm-shim
  cargo nextest run -p wtm-it --features wine-it -E 'test(shim_writes_valid_bundle)'   # codesign --verify passes (not --strict: the absolute ntdll.so link leaves the bundle [M WP-0R.1 §5])
  ```

### WP-1.5 Supervisor: PrefixHost, sessions and run: Team Supervisor · L · P2 (after 1.4; uses `DevArtifacts` for its template)

- **Owns:**
  - `crates/wtm-supervisor/**`, `catalog/signatures.toml`;
  - `crates/wtm-store/migrations/0040_sessions.sql`;
  - `crates/wintomac-core/src/{api,services}/sessions.rs` (the single composer of shim + plan + supervisor, §3.2), `crates/wintomac-cli/src/cmd/{run,sessions}.rs`, `crates/wtm-it/tests/{launch,native_feel}_*.rs`.
- **Consumes:** `LaunchPlan`, `PrefixEnv`, `ProcessSpec`, `wtm-sys`, `wtm-prefix::reconcile`. The `sessions` service also calls `wtm-shim::ensure` and `wtm-plan::plan`; the supervisor crate itself depends on neither.
- **Tasks:**
  1. `SessionManager` and the PrefixHost actor (§7.2): explicit `wineserver -f -p<linger>`, the mailbox ops, and the **`PrefixProcesses`** implementation (`ensure_server`, `run_tool`, `spawn` for long-lived processes, `reg_import`, `stop`). It replaces `DirectWineExec` for WP-1.2 and WP-1.8b at integration.
  2. The dev Wine lock (`WINTOMAC_DEV_WINE_LOCK`, §7.2): taken before the first wineserver starts, released after drain and a clean sweep. Use `wtm_store::devlock` (`acquire_or_join`, which honours `WINTOMAC_DEV_WINE_LOCK_HELD` and joins a `WineCase`'s holder) and run the R27 quiet check (no Wine image under the lock's directory) as a fresh holder, with WP-1.4's process inspection (contract-changes "WP-0.1" item 3).
  3. The launch sequence (§7.4) with journal and re-adoption (pid start times), the process-class session end, and `focus=` in `outcome.json`.
  4. The stop ladder, sweeper and drain (§7.5). The sweep never reads `WINEPREFIX` from a Wine client [M WP-0R.1]. Measure the open case of CC-0R1-3: two prefixes on one runtime, with a game child whose cwd lies outside every prefix (a launcher in a Steam library). Then decide between attributing it through the server connection and only reporting such processes, and record the decision in `docs/design/interfaces/wtm-supervisor.md`.
     - **Server death** (§7.5, CCR-0R.4-2): when a prefix's wineserver dies with clients alive, SIGKILL the attributed orphans at once; `wineserver -k` cannot reach them. Cover it in T1 with a fake server that exits under live fake clients.
     - **Log caps** (§7.7, CCR-0R.4-2): every child log a PrefixHost opens has a size cap. Pick the enforcement (games keep running after wintomac quits, and children write straight to `O_APPEND` files) and record it in `docs/design/interfaces/wtm-supervisor.md`.
  5. The outcome classifier using `signatures.toml` in the §10.5 order, and the HUD parser writing `hud.csv`. The exit code it classifies is the Windows one (session log or Wine's own process-exit record), never the loader's exit status alone (CCR-0R.2-3); record the source in `docs/design/interfaces/wtm-supervisor.md`.
  6. `max_gui_sessions = 1`.
  7. **Regression of the M0-R answers:**
     - **R1, unattended:** a product DirectShim on Sikarugir is identified (`lsappinfo` bundle ID and name, gamepolicyd `Found game`), and FullScreenGrant goes to the shim pid.
     - **R1, A-lite:** Game Mode reaches `on`.
     - **R13, A-lite:** activation from `frontmost-host` works without `open -b`.
     - The 15 s exit linger does not recur over 20 runs.

     If WP-0R.1 failed, implement `SpawnEmbedded` first and record it in `docs/design/interfaces/wtm-supervisor.md`.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-supervisor                   # T1 with fake-wine: deadlines, ladder, re-adoption, sweep, lock release
  out=$(wintomac run --exe testapps/bin/crashtest.exe --timeout 30)
  echo "$out" | grep -q '^outcome=crash$' && test "$(echo "$out" | sed -n 's/^elapsed_ms=//p')" -le 4000   # T8
  wintomac run --exe testapps/bin/nowindow.exe --timeout 90 | grep -q '^outcome=no_window$'
  cargo xtask it -- -E 'test(launch_)'                  # incl. kill -9 wintomac mid-session → re-adopted
  cargo xtask it --fullscreen -- -E 'test(native_feel_shim_identity_sik)'         # unattended: identity + FullScreenGrant
  cargo xtask it --fullscreen -- -E 'test(native_feel_game_mode_on_sik)'          # A-lite; records focus=
  cargo xtask it --fullscreen -- -E 'test(native_feel_activation_sik)'            # A-lite (R13): frontmost-host hands activation to the shim, no open -b
  wintomac doctor --leaks
  ```

### WP-1.6 Recipe schema and resolver: Team Compat · M · P1

- **Owns:**
  - `crates/wtm-compat/**`, `recipes/**`, `xtask/src/recipes.rs`;
  - `crates/wtm-store/migrations/0050_compat.sql`;
  - `crates/wintomac-core/src/{api,services}/compat.rs`, `crates/wintomac-cli/src/cmd/recipe.rs`.
- **Consumes:** `EffectiveConfig`, `Layer`, `Effective<T>`; research 05 §3.
- **Tasks:**
  1. The recipe schema with the spike deltas (§14) and `deny_unknown_fields`.
  2. The pure `resolve()` with layers Global → Lane → Engine → Recipe → Variant → (Learned slot) → User, carrying provenance.
  3. Property tests.
  4. Engine profiles (unity, unreal4, unreal5, source, godot) with `api_switch`.
  5. `global.toml`, the steam-client recipe, and draft recipes for the acceptance titles (`rating = "untested"`).
  6. Compile-in through `build.rs`, `recipe lint`, `game explain`.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-compat        # proptest: higher layer wins, unset never masks, deterministic
  cargo xtask recipes lint && wintomac recipe lint recipes/
  ```

### WP-1.7 Canary runner, doctor and the risk test apps: Team Quality · L · P2 (after 1.2, 1.3b, 1.5)

- **Owns:**
  - `testapps/**`, `tests/wine/**`, `crates/wtm-diag/**`, `crates/wtm-it/tests/canary_*.rs`;
  - `catalog/{macos,testgames}.toml`, `xtask/src/{it,testapps,expectations}.rs` (`it` and the `doctor --leaks` part of `services/diag.rs` were implemented by Core in M0, because WP-1.2/WP-1.5 accept with them and the safety rules run `doctor --leaks`);
  - `crates/wintomac-core/src/{api,services}/diag.rs`, `crates/wintomac-cli/src/cmd/{doctor,canary,diag}.rs`.
- **Consumes:** the services from WP-1.2/1.3b/1.5 (fakes first), `wtm-testkit`, the M0-R test apps and verdicts.
- **Tasks:**
  1. New test apps:
     - `mfplay.exe`, `d3d8tri(32).exe` and `d3d9rb(32).exe`, moved from `tools/m0r/testapps/`;
     - a back-buffer readback (`readback_first`/`readback_last`, as `d3d8tri` and `d3d9rb` have it) in every `*tri` app (CCR-0R.2-2);
     - `nethello.exe`: a .NET Framework 4 console and WinForms hello, built with Homebrew Mono's `mcs`, printing `PASS net`;
     - `audiotest.exe`: a 60 s WASAPI tone that prints the reported latency and an underrun count;
     - `inputtest.exe --mouse`: relative deltas and raw input, printing per-second sums;
     - an `--offscreen` flag on the `*tri` apps (a non-activating window outside the visible frame).
  2. The canary runner through the real planner and supervisor. A case's verdict is the test app's own `PASS`/`FAIL` line plus its readback, never the loader's exit status (CCR-0R.2-3).
  3. `canary --matrix`, with a diff against `expectations.toml`. An unexpected PASS fails too, until the expectations file is updated.
  4. The `doctor` checks of §18, the WindowServer flood watcher, and the `leaks=` / `staging_leftovers=` keys.
  5. **Risk checks, as regression of M0-R:**
     - **R7:** `mfplay` (MP4 and WMV, both MF modes) on Sikarugir with the provider's GStreamer subpath and `GST_REGISTRY`, after WP-1.2's media pre-warm (record its cold and warm `reader_create_ms`); keep or drop the `cutscenes-mf-missing` routing as a default (CCR-0R.2-1);
     - `d3d8tri`, `d3d8tri --vs`, `d3d8tri --vs --ps` and `d3d9rb` (x64 and x86) on wined3d-VK and wined3d-GL with pixel checks, in the matrix and re-run on every runtime or renderer update. The rows are GL-first since CCR-0R.2-2; they flip back to Vulkan-first only when every Vulkan case passes;
     - **R30:** record the windowed frame rate of every wined3d-GL case (unattended, so the screen may be locked) and queue the unlocked-screen measurement in `docs/ATTENDED_QUEUE.md`. WP-3.9 picks the cap from these numbers.
  6. **New:** `nethello` on Sikarugir with the runtime's shared wine-mono (reached through the Scoped prefix's read-only `y:` drive, contract-changes "WP-1.7" item 32). No addon dialog may appear; the check is no new window title other than the app's.
- **Accept:**
  ```sh
  cargo xtask testapps && ls testapps/bin/{mfplay,d3d8tri,d3d8tri32,d3d9rb,d3d9rb32,nethello,audiotest}.exe
  wintomac canary --matrix --runtime runtime/sikarugir-11.0_1     # exit 0 = matches expectations
  cargo xtask it -- -E 'test(canary_)'                             # every mapped row + new cases; asserts leaks=0 per case
  wintomac run --exe testapps/bin/nethello.exe --timeout 60 | grep -q '^outcome=clean_exit'
  wintomac doctor --leaks && wintomac doctor --json | grep -q '"leaks":0'
  ```

The old WP-1.8 was larger than L, so it is split along `wtm-steam`'s module boundary.

### WP-1.8a Steam web side, Keychain and downloaders (no login): Team Steam (A) · L · P1

- **Owns:**
  - `crates/wtm-steam/src/{auth,library,pics,download,acf,vdf}/**`, `crates/wtm-sys/src/keychain.rs`, `crates/wtm-keyhelper/**`, `xtask/src/keyhelper.rs`;
  - `catalog/steam.toml`, `crates/wtm-store/migrations/0100_steam.sql`;
  - `crates/wintomac-core/src/{api,services}/steam.rs`, `crates/wintomac-cli/src/cmd/steam.rs`, `crates/wtm-it/tests/steam_web_*.rs`;
  - `docs/design/checklists/steam-attended.md`.
- **Consumes:** `SteamAuth`, `LibraryProvider`, `SteamDownloader`, `DepotRequest`, `SecretStore`; spike 03.
- **Tasks:**
  1. VDF and acf parsers (`Str`/`I32` accessors) and the acf writer (a port of `spikes/steam/write_acf.py`, plus `AutoUpdateBehavior = 1`), round-trip tested on synthetic fixtures. Never read the user's files.
  2. The auth module (Begin, Poll; the `GenerateAccessToken` call it had then was removed in M2 sitting 1, because it killed the token) with httpmock tests, and `steam qr-probe`: one `BeginAuthSessionViaQR`, never polled or approved, printing the redacted shape.
  3. `SecretStore` with two backends:
     - Keychain in-process;
     - `KeyHelper`, through `wtm-keyhelper`: std-only, frozen source, rebuilt by `cargo xtask keyhelper` into `$DEV/bin/wtm-keyhelper` only when its source hash changes.

     Dev builds use `KeyHelper`, so a `cargo build` never triggers a Keychain prompt.
  4. GetOwnedGames, the steam-vent CM fallback, `SteamroomDownloader` (with `dlc`, `language`, `branch`) and the DepotDownloader wrapper (isolated HOME, created only while it is the downloader), all built against fakes.
  5. The M2 checklist, from spike 03 Q5, plus the Cloud, DLC and redistributable rows (WP-2.3).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-steam -E 'test(auth_) | test(acf_) | test(vdf_) | test(download_) | test(secret_)'   # QR rotation, HTML 401, acf round trip
  wintomac steam qr-probe | grep -q '^challenge_url_host=s.team$'
  cargo xtask keyhelper --check-stable      # two clean builds give the same cdhash
  ```

### WP-1.8b Steam client host and package server (no login): Team Steam (B) · L · P1 (CLI acceptance: P2, after 1.5)

- **Owns:** `crates/wtm-steam/src/{client,pkgserver,health}/**`, `catalog/steam-client/**`, `crates/wtm-it/tests/steam_client_*.rs`.
- **Consumes:** `SteamClientHost`, `PrefixProcesses` (`DirectWineExec` until WP-1.5 merges), `DevArtifacts`, the WP-0R.4 verdict.
- **Tasks:**
  1. The HTTP/1.1 package server: 127.0.0.1, random port, manifest plus sha2-verified pre-fetch into `steam/pkgcache`. It routes packages by content (`sha2`/`sha2vz`), not by file name, and answers every other path, `/steam_client_win32` included, with a prompt `404` on a connection that stays usable (CCR-0R.4-1; `tools/m0r/steam-pin/pkgserver.py` is the reference).
  2. `SteamClientHost`:
     - provision (§12.2 step 9) with `--pin <build>`, from a fresh `SteamSetup /S`. After the "wineserver died" signature (§7.6), once the orphans are swept (WP-1.5's PrefixHost, §7.5), it restarts the client once with the same override; then it writes `steam.cfg`, and later starts drop the override (CCR-0R.4-1, CCR-0R.4-2);
     - start, stop and show with the CEF flags, the client spawned with `PrefixProcesses::spawn`;
     - health states read from logs and the registry;

     all bounded.
  3. The runtime-receipt fast-verify before each client start (§9.6).
  4. `repair` and `rebuild` (§7.6), against fakes.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-steam -E 'test(pkgserver_) | test(client_)'   # package-server sha2 refusal, health parsing
  wintomac steam client provision --scratch --pin 1791918634 --timeout 150 | grep -q '^client_state=login_required$'
  L="$WINTOMAC_HOME/prefixes/$(wintomac steam client status --scratch | sed -n 's/^prefix=//p')/pfx/drive_c/Program Files (x86)/Steam/logs"
  grep -q 'Client version: 1791918634' "$L/steamui_login.txt" && grep -q "source = '-overridepackageurl'" "$L/bootstrap_log.txt"
  test "$(grep -c 'client-update.steamstatic.com/steam_client_win64' "$L/bootstrap_log.txt")" -eq 0
  wintomac steam client stop --scratch && wintomac doctor --leaks
  ```

### WP-1.9 UI shell on FakeCore: Team UI · M · P1

- **Owns:** `app/**` (except `app/src/lib/bindings.ts`, which is generated; see "Ownership rules").
- **Consumes:** the IPC contract (§16.3), `FakeCore`.
- **Tasks:**
  1. The Mac-native shell (§16.1): overlay title bar, sidebar, native menu, Dock badge.
  2. Routes `/welcome` (with the onboarding failure paths of §16.2), `/engines`, `/downloads`, plus skeletons of `/library`, `/storage` and `/diagnostics`.
  3. Stores that reduce `CoreEvent`.
  4. Vitest with `mockIPC`, including out-of-order channel delivery.
  5. The `ui` self-test suite.
  6. Measure the `.app` size with the real sidecars (CLI + stub) and record it in `docs/design/interfaces/app.md`. Budget: 40 MB. If it is exceeded, WP-1.10 decides on a multi-call binary.
- **Accept:**
  ```sh
  npm --prefix app test && npm --prefix app run check
  npm --prefix app run tauri build -- --bundles app && test "$(du -sk target/release/bundle/macos/wintomac.app | cut -f1)" -le 40960
  WINTOMAC_FAKE_CORE=1 WINTOMAC_SELFTEST=ui perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 90 \
    target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
  ```

### WP-1.10 M1 integration: Team Core · M · P2

- **Owns:** `crates/wintomac-core/src/{lib,core,jobs,events,wiring}.rs`, `Cargo.toml`, `Cargo.lock`, `crates/wtm-model/**` (contract changes only), `docs/design/contract-changes.md`.
- **Consumes:** every M1 WP.
- **Tasks:**
  1. Merge into `int/m1` in the order 1.1 → 1.2 → 1.6 → 1.3a → 1.3b → 1.4 → 1.5 → 1.7 → 1.8a → 1.8b → 1.9. Swap `DirectWineExec` for the supervisor's `PrefixProcesses` in the wiring (`Seams`), and delete the `dev-direct-exec` features of `wintomac-core`/`wintomac-cli` and their `DEV_ONLY_EDGES` entry in `xtask/src/check.rs`.
  2. Hoist dependencies, regenerate `Cargo.lock`, and regenerate `bindings.ts`.
  3. Run T0–T3 and T3f (unattended part; A-lite cases in an approved window).
  4. Decide the CLI packaging if the `.app` exceeds 40 MB.
  5. Run `cargo xtask audit`.
  6. Merge into `main`.
- **Accept:** the M1 exit criteria, run in order:
  ```sh
  cargo xtask check && cargo nextest run && cargo xtask audit
  wintomac artifacts import-local "$DEV/downloads"
  wintomac run --exe testapps/bin/d3d11tri.exe -- --frames 300 | grep -q '^outcome=clean_exit'
  cargo xtask it && cargo xtask it --fullscreen
  wintomac doctor --leaks
  ```

---

## M2: Supervised session (user present: Steam login and GPTK import)

- **Goal.** Retire every risk that needs the user, using M1's CLI: their Steam login, their GPTK DMG, their hands on the keyboard, and their controllers. Record the results, and flip catalog defaults as data.
- **Before the session:**
  - WP-1.5, WP-1.8a and WP-1.8b are merged on `int/m1`. The rest of M1 may still be in flight.
  - Anything already answered in the optional M0-R sitting (WP-0R.5) is re-run here as a short regression check.
  - The user has quit native macOS Steam.
  - `wtm-keyhelper` is built. The first Keychain write asks once, and the user answers "Always Allow" themselves.
  - The user has downloaded `Evaluation_environment_for_Windows_games_<ver>.dmg` (GPTK 3.0 or 4.0 beta 3) from developer.apple.com into `~/Downloads`. Agents never script that download.
  - Optional: an Xbox, DualSense or 8BitDo pad.
- **Session rules:**
  - The user types or scans everything; agents never touch a login field.
  - Never pass `-cef-enable-debugging` once logged in.
  - Every run is bounded.
  - Run `log stream --predicate 'process == "WindowServer" AND eventMessage CONTAINS "Clearing datagram"'` in the background, and stop at the first sustained flood.
  - Tokens and `account.config` contents are never printed; checks confirm only that they exist.
- **Exit criteria (demo):**
  1. `docs/design/supervised/{steam-client,steam-web,steamworks,d3dmetal,native-feel}.md` record PASS/FAIL with numbers for every check.
  2. `catalog/steam.toml` `downloader.default`, `library_location` and the Cloud default reflect the results.
  3. The user stays signed in: a Keychain token, and a Wine client that restarts `-silent` with no UI. Device revocation is deliberately not tested here; it is the last attended step of the plan (WP-6.4).
  4. **Fallout Shelter (588430) plays from the CLI** in the Steam prefix with Game Mode on (A-lite part under the GUI lock). Its Steamworks status was confirmed by the manifest-only scan first.
  5. D3DMetal is imported, and its canary row is recorded.
  6. The Steam Cloud, DLC and redistributable observations are recorded and feed ARCHITECTURE §12.3 defaults.

### WP-2.1 Windows Steam client sign-in and health: Team Steam · S · S (first)

- **Dev lock across CLI invocations (contract-changes "WP-1.8b" item 6).** `steam client start` leaves the client running, and a later CLI's R27 quiet check refuses beside it. For the M2 sitting, hold the lock for the whole sitting with `cargo xtask with-lock wine --timeout <secs> -- <interactive shell>` and run the commands below in that shell. The product fix lands in this WP with a simpler design than the unmerged `fix/m2-devlock` attempt (which failed two review rounds): a small lock-keeper process that holds `wine.lock` until the wineserver exits.
- **Owns:** `docs/design/supervised/steam-client.md`.
- **Consumes:** `SteamClientHost` (WP-1.8b), the supervisor (WP-1.5).
- **Tasks:**
  1. Provision if needed, then start the client with its window shown. The user signs in **in Valve's window** (QR or Valve's fields).
  2. Record:
     - seconds to `Logged On`;
     - whether the QR survives the ~62 s `Try another CM` drop;
     - the Steam Guard path;
     - `ActiveProcess` `ActiveUser` as the readiness signal.
  3. Measure idle cost with the window visible and minimised.
  4. Quit, then relaunch with `-silent`: it must log on with no UI. Record the time to `ActiveUser != 0`.
  5. Record whether the client accepts `S:\` as a library folder (`library_location`).
- **Accept:**
  ```sh
  wintomac steam client start --show --timeout 600        # user signs in; agent watches logs only
  wintomac steam client status | grep -q 'client_state=ready'
  wintomac steam client stop && wintomac steam client start --timeout 120 && wintomac steam client status | grep -q ready
  wintomac steam client stop && wintomac doctor --leaks
  ```

### WP-2.2 wintomac QR, library, downloads and acf adoption: Team Steam · S · S (after 2.1)

- **Owns:** `docs/design/supervised/steam-web.md`, `catalog/steam.toml`.
- **Consumes:** `SteamAuth`, `LibraryProvider`, `SteamDownloader`, the acf writer (WP-1.8a).
- **Tasks:**
  1. `steam signin`: the user scans **wintomac's** QR. Record:
     - the refresh-token `aud` (claim names only);
     - the CM `Player.GetOwnedGames` count with the profile as it is, compared with the Wine client's library (sitting 1 answered the other question: the HTTP `GenerateAccessTokenForApp` kills our token, so it is never sent and tokens are not renewed, ARCHITECTURE §12.2 step 2; the Web API `GetOwnedGames` stays unmeasured).
     - **Optional, user-performed:** if the user is willing, they switch their profile to Private themselves and back, and the count is recorded again. Agents never change account settings.
  2. Manifest-only scans of 588430, 356670 and 967460: record `drm=` (is `steam_api*` present?), `redists=`, and PICS `oslist`. If Red Eclipse 2 lists `macos`, M3 criterion 2 uses a Windows override.
  3. steamroom logon with the same token, then downloads into the shared library:
     - Spooky's Jump Scare Mansion (356670, 300 MB, the D3D8 smoke test);
     - Fallout Shelter (588430, 2 GB, the primary Steamworks title).
  4. acf adoption: start the client `-silent`. Does it show Play, keep `StateFlags 4`, honour `AutoUpdateBehavior = 1`, and avoid a re-download or verify? Repeat with the client stopped vs running while the acf is written.
  5. Only if steamroom fails: DepotDownloader `-qr -remember-password` (the user scans its QR), then `-username`, with no second QR.
  6. Set `downloader.default` from the results.
- **Accept:**
  ```sh
  wintomac steam signin --timeout 300                          # user scans; token lands in the Keychain via wtm-keyhelper
  security find-generic-password -s "$(wintomac steam status | sed -n 's/^keychain_service=//p')" > /dev/null && echo token-present
  test "$(wintomac steam library --refresh --count | sed -n 's/^count=//p')" -gt 0
  wintomac steam scan 588430 --manifest-only | grep -q '^drm=steamworks'
  wintomac steam install 588430 --downloader steamroom && ls "$WINTOMAC_HOME/steam/library/SteamLibrary/steamapps/appmanifest_588430.acf"
  wintomac steam install 356670 --downloader steamroom
  wintomac steam client start --timeout 120 && wintomac steam status | grep -q '^app_588430=installed$'
  ```

### WP-2.3 Steamworks launch and DRM behaviour: Team Supervisor · S · S (after 2.2)

- **Owns:** `docs/design/supervised/steamworks.md`.
- **Consumes:** the launch sequence with the Steam gate (WP-1.5, WP-1.8b).
- **Tasks:**
  1. With the client `-silent`, run **Fallout Shelter (588430)** directly through its shim in the Steam prefix (Unity, D3D11 → DXMT, the measured path). Check:
     - `steam_api` init and the client's `console_log` game line;
     - `RunningAppID`;
     - Dock name;
     - Game Mode on in fullscreen, under the GUI lock.
  2. The same exe with Steam not running: does `RestartAppIfNecessary` fire, or does it error? Record the exact log lines for `signatures.toml`'s DRM class.
  3. The same exe in a different prefix: expected to fail.
  4. The fallback `steam.exe -applaunch 588430`: which env and overrides does the game inherit?
  5. **356670 as a D3D8 smoke test:** does it start through wined3d-VK, and does it use `steam_api`? A windowed start is fine.
  6. A SteamStub title (a `.bind` section) among the user's free titles.
  7. Steam overlay with DXMT, once with the overlay disabled.
  8. Offline mode.
  9. **Steam Cloud** (ARCHITECTURE §12.3):
     - on a Cloud-enabled title, compare a direct spawn with `-applaunch`: does `remotecache.vdf` change, and does the client log an upload at exit?
     - which of the user's free titles use Auto-Cloud (PICS `ufs`)?

     Set the `CloudPolicy` default from the answers.
  10. **DLC:** if a free title with free DLC is owned, check that the game sees the DLC that steamroom installed.
  11. **Redistributables:** list the `installscript.vdf` / `_CommonRedist` entries of the downloaded titles, run them as `RedistStep`s in a snapshot of the prefix, and record which ones `redists.toml` must carry.
- **Accept:**
  ```sh
  cargo xtask with-lock gui -- wintomac run steam:588430 --timeout 300      # user plays briefly, then quits in-game
  grep -q '"game_mode": *"on"' "$WINTOMAC_HOME/logs/sessions/steam-588430/"*/outcome.json
  wintomac run steam:356670 --timeout 120 | grep -Eq '^outcome=(clean_exit|stopped_by_user)$'
  grep -Eq '^cloud_direct_spawn: (synced|not_synced)' docs/design/supervised/steamworks.md
  wintomac doctor --leaks
  ```

### WP-2.4 D3DMetal import and matrix: Team Graphics · S · S (second sitting allowed)

- **Owns:** `docs/design/supervised/d3dmetal.md`, `catalog/selection.toml` (D3DMetal rows only).
- **Consumes:** the D3DMetal import job (WP-1.3a), the canary runner (WP-1.7).
- **Tasks:**
  1. Import from the user's DMG (read-only mount, `anchor apple` check, unmodified copy with `License.rtf`).
  2. Run the canaries `d3d12tri`, `d3d11tri` and `d3d12tri32`, recording the adapter string, FL/SM and frame times. `d3d12tri32` is not applicable, not a failure: D3DMetal is x64 only, so the planner runs another renderer; record "not applicable, planner ran <renderer>". `d3dmetal.md`'s "Done when" also requires no `NOT_RUN: sitting 2` line, since its `TBD` test alone passes with no canary run.
  3. If `WINEDLLPATH_D3DMETAL` alone does not load D3DMetal (`+loaddll`), test the runtime-clone variant and record which install strategy the catalog must use.
- **Accept:**
  ```sh
  # import takes one path; the newest import is current, so import the fallback first
  wintomac d3dmetal import ~/Downloads/Evaluation_environment_for_Windows_games_3.0.dmg
  wintomac d3dmetal import ~/Downloads/Evaluation_environment_for_Windows_games_4.0_beta_3.dmg
  wintomac d3dmetal status | grep -q 'imported=true'
  wintomac canary --renderer d3dmetal --json > "$DEV/m2-d3dmetal-canary.json"; echo "exit=$?"   # verdicts; FAIL rows are data, not a gate
  test "$(hdiutil info | grep -c Evaluation_environment)" -eq 0             # nothing left mounted
  ```

### WP-2.5 Native-feel manual checks: Team Platform · S · S (second sitting allowed)

- **Owns:** `docs/design/supervised/native-feel.md`.
- **Consumes:** shims and the supervisor (WP-1.4, WP-1.5), the `inputtest` app.
- **Tasks:**
  1. With the template defaults (Option → Alt) and then with `Left/RightCommandIsCtrl`, the user presses left/right Option, left/right Command, Option+F4 and Cmd+Q in `inputtest.exe`. Record the `vk` codes.
  2. Cmd-Q, Dock ▸ Quit and the window close button on a shim game: does WM_CLOSE arrive, does the Dock icon go away within 1 s, are there leaks?
  3. Pads, if available: `inputtest --rumble`, recording `xinput_pads_seen`, DirectInput devices, hot-plug, duplicates with SDL + IOHID.
  4. The user confirms the Game Mode menu-bar item and the Dock icon visually.
  5. **Mouse:** `inputtest --mouse` with Retina off and on. The user moves the mouse a fixed distance; record the relative deltas (Retina is expected to double them), cursor confinement in a fullscreen window, and raw-input behaviour. Decide whether a recipe knob (`UseConfinementCursorClipping`, a delta scale) is needed before M7.
  6. **Audio:** `audiotest` on the built-in speakers, then Bluetooth headphones if available. Record latency and underruns, and switch the output device mid-run (hot-swap).
- **Accept:**
  ```sh
  wintomac run --exe testapps/bin/inputtest.exe -- --seconds 30 | grep -Eq 'key +down|xinput_pads_seen'
  test "$(wintomac run --exe testapps/bin/inputtest.exe -- --mouse --seconds 20 | sed -n 's/^raw_mouse_events=//p')" -gt 0   # accept_inputtest_mouse: the count, not the key, which zero movement prints too
  test "$(wintomac run --exe testapps/bin/audiotest.exe -- --seconds 60 | sed -n 's/^underruns=//p')" -eq 0   # T12, built-in speakers
  wintomac doctor --leaks
  ```

---

## M3: First playable Steam game from the UI (vertical slice)

- **Goal.** A user goes from sign-in to gameplay **in the app**:
  - one QR;
  - the owned library with art and badges;
  - installing a DRM-free title and a Steamworks title with the default downloader;
  - Play, with the renderer auto-selected, Game Mode on, Dock identity, and Stop;
  - the Steam client provisioned lazily and stopped when idle.

  Local Windows games (vkQuake, Godot) can be added and played too. Redistributables install by themselves. The first user build can be packaged, checks for updates, and survives being downloaded.
- **Exit criteria (attended demo; the user watches account actions):**
  1. From the UI: the library matches `wintomac steam library --count`.
  2. Red Eclipse 2 (967460; with a Windows override if its `oslist` includes macOS) installs into its own Scoped prefix (no `z:`) and plays with Game Mode on. It is not DRM-free per the pre-download scan: it ships `steam_api`, so the measured scan says `drm=steamworks` (`docs/design/supervised/steam-web.md`, B4). Its recipe (rev 2, `[runtime] needs_steam_client = false`) runs it without the Steam client, in its own prefix (contract-changes "M3 sitting prep (`int/m3`), 2026-11-07" item 4). Whether it plays that way is unmeasured.
  3. Fallout Shelter (588430) and Spooky's Jump Scare Mansion (356670) play in the Steam prefix, with "Fallout Shelter" and "Spooky's…" in the Dock.
  4. Alien Swarm (630, 32-bit D3D9) plays on the D3D9 row's default renderer: wined3d-GL with WP-3.9's R30 cap (CCR-0R.2-2: wined3d-VK draws nothing for Source's vs_2_0 shaders on Sikarugir). wined3d-VK takes its place only if WP-1.7's readback canaries pass on it.
  5. Stop works from the UI. The client idle-stops (timeout set to 1 min for the demo). 0 leaks.
  6. T1–T3 and T6–T8 are met (asserted, not printed) and recorded in `docs/design/supervised/m3-targets.md`.
  7. **Clean machine:** from an **empty data root**, over the network and from the UI, the user reaches a playing Steam game:
     - onboarding, then sign-in, then install, then Play;
     - timed and recorded, with T0 asserted;
     - attended for the logins only.
  8. At least one title whose depot ships `_CommonRedist`/`installscript.vdf` (picked from the M2 scans) gets its redistributables installed by the dependencies stage and starts with no missing-DLL dialog.
  9. The Scoped Steam prefix verdict (R20) is recorded, and `steam_prefix.drives` is set from it.
  10. The downloaded-copy flow (quarantine, "Open Anyway", translocation prompt) and the update check are verified (WP-3.8).
  11. A Wine Steamworks launch while native macOS Steam runs is recorded (ARCHITECTURE §12.3).

### WP-3.1 Library, installs, dependencies and lazy client end to end: Team Steam · L · P2 (after 3.9 for the routing assertions)

- **Owns:** `crates/wtm-steam/**`, `crates/wtm-sys/src/keychain.rs`, `crates/wtm-keyhelper/**`, `catalog/{steam,launchers}.toml`, `crates/wintomac-core/src/{api,services}/steam.rs`, `crates/wintomac-cli/src/cmd/steam.rs`, `crates/wtm-it/tests/steam_*.rs`, `crates/wtm-store/migrations/0110_steam_library.sql`.
- **Consumes:** M2 results, `LibraryProvider`, `SteamDownloader`, `SteamClientHost`, `PrefixProcesses`, `PrefixManager`, `ApiProfile` (pre-download scan), `catalog/redists.toml` (WP-3.4).
- **Tasks:**
  1. Library refresh, enrichment (`GetItems` and PICS) and the art cache served via `wtm://art`.
  2. Classification and the Mac > Windows > Linux pick.
  3. Pre-download DRM, launcher, redistributable and anti-cheat scan on the manifest-only file list, then routing (Steamworks → Steam prefix; DRM-free → game prefix).
  4. Install with the default downloader, honouring `DepotRequest.dlc`, `language` and `branch`; the acf writer with `AutoUpdateBehavior = 1`; the per-app `steamapp-<id>.lock`; uninstall; the update badge, with update ownership recorded per install.
  5. **Dependencies stage** (ARCHITECTURE §12.2 step 6): `installscript.vdf` and `_CommonRedist` → `RedistStep`s, run through `PrefixProcesses::run_tool` after a snapshot, skipped when their registry check already passes, recorded in `AppliedState`. Unknown entries become "Needs: <name>".
  6. `SteamVerify` (re-hash against the manifest, re-fetch bad chunks), offered after an interrupted job or an unclean shutdown.
  7. Lazy `SteamProvisionClient`, the 10-min idle stop (configurable), and `steam client repair|rebuild`.
  8. The `CloudPolicy` from the M2 verdict, with the "not synced with Steam Cloud" warning and the first-launch question for DRM-free titles.
  9. Sign out (§12.2 step 13).
  10. **Coexistence check:** launch 588430 through the Wine client while native macOS Steam is signed in to the same account; record what Valve does.
  11. **Carried from M1** (contract-changes "WP-1.10" item 14): the Steam records (`steam/account.json`, `library.json`, the PICS and install rows of `0100_steam.sql`) move into `state.sqlite` through WP-6.1's `StateDb` methods (WP-1.8a item 6); and, with WP-3.2, one store-runtime helper shared by `sessions.rs` and `steam.rs` (WP-1.5 item 7c, WP-1.8b item 7).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-steam                   # redist mapping, verify, lock exclusivity, Cloud policy, sign-out cleanup
  test "$(wintomac steam library --refresh --count | sed -n 's/^count=//p')" -gt 0
  wintomac steam install 967460 && wintomac game explain steam:967460 | grep -q '^prefix=g-'
  wintomac steam install 588430 && wintomac game explain steam:588430 | grep -q '^prefix=steam-'
  wintomac steam verify 588430 | grep -q '^bad_chunks=0$'
  wintomac steam uninstall 967460 --delete-files && wintomac steam install 967460
  ```

### WP-3.2 Steam-aware launching and fast start: Team Supervisor · M · P1

- **Owns:** `crates/wtm-supervisor/**`, `catalog/signatures.toml`, `crates/wintomac-core/src/{api,services}/sessions.rs`, `crates/wintomac-core/src/services/sessions/**`, `crates/wintomac-cli/src/cmd/{run,sessions}.rs`, `crates/wtm-it/tests/{launch,native_feel}_*.rs`.
- **Consumes:** `SteamClientHost::ensure_ready`, `OnlineRegExe`, `LaunchPlan.steam`.
- **Tasks:**
  1. The Steam gate in the launch sequence; process-class session end in the shared prefix; launches into the Steam prefix serialised until the first window.
  2. Per-launch registry deltas via `OnlineRegExe`.
  3. The "Steam (Windows)" shim for the client.
  4. `game_warm` (speculative `-p30` warm).
  5. The "Stop X and start Y?" concurrency prompt event.
  6. **Carried from M1** (contract-changes "WP-1.10" item 14): `library::launch_subject` and the shared store-runtime helper, with WP-3.1 (WP-1.5 item 7c, WP-1.8b item 7); the window probe on the exit path (`session_window` awaited before the next exit poll, WP-1.5); a `PrefixProcesses` wineserver liveness query, a seam-trait change through Core, with WP-6.4 (WP-1.8b item 3); `Seams.steam_client` for the sessions' Steam gate of §7.4 step 4 (WP-1.8b item 6).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-supervisor          # fake client host: gate timeout → SteamNotReady
  G=$(wintomac game add testapps/bin/hello64.exe | sed -n 's/^game=//p') && test -n "$G"   # local ids are local:<uuid> (CCR-0.3-2)
  wintomac game warm "$G" && test "$(wintomac run "$G" | sed -n 's/^spawn_ms=//p')" -le 500   # the warmed prefix (CCR-3.2-9); `spawn_ms` stops at the loader, so T2 itself is WP-3.7's `targets_t2`
  test "$(wintomac run --exe testapps/bin/hello64.exe | sed -n 's/^spawn_ms=//p')" -le 500   # a cold `s-exe` server
  cargo xtask it -- -E 'test(launch_steam_)'   # launch_steam_signed_in_ needs the signed-in client: ATTENDED_QUEUE row 25
  wintomac doctor --leaks                      # past the warm's 30 s linger (CCR-3.2-9)
  ```

### WP-3.3 Scoped prefixes on real games: Team Runtime · M · P1

- **Owns:** `crates/wtm-runtime/**`, `crates/wtm-prefix/**`, `catalog/runtimes.toml`, `crates/wintomac-core/src/{api,services}/prefix.rs`, `crates/wintomac-cli/src/cmd/{prefix,template}.rs`, `crates/wtm-it/tests/{runtime,prefix}_*.rs`.
- **Consumes:** `DrivePolicy`, `PrefixOp`, `Installation`, `PrefixProcesses`.
- **Tasks:**
  1. The `d:` map into the install dir (in any library folder), and the drive ops for DOS-path launching (the planner side is WP-3.9).
  2. A Scoped-drive verdict on Red Eclipse 2, vkQuake and Godot (R9).
  3. **Scoped Steam prefix (R20):** in a clone of the Steam prefix with `c:`, one letter per library folder and no `z:`, run the client (`-silent`, already logged in), 588430 and 356670. Record the verdict. If all pass, WP-3.7 sets `steam_prefix.drives = "scoped"` in `steam.toml` (a Steam-team file, changed at integration).
  4. The `runtime.drives = "open"` recipe escape and the `defaults.drives` catalog flag.
  5. "Reset prefix (keep saves)", `prefix_reset` and `snapshots_list` (IPC and CLI).
  6. The `last-good` snapshot after the first successful session, refreshed at most weekly; "Restore last good" on a hive parse failure.
  7. `MigrateSaves` for a routing change.
  8. **Carried from M1** (contract-changes "WP-1.10" item 14), with WP-3.9: game prefix ids from the library's slug, and `ensure_for_launch` merging delta ops with `applied` (WP-1.2 item 10 and the delta-ops merge). With it (WP-1.10 item 17, review of int/m1), the role → prefix lookup that never derives an existing prefix's id from today's routed runtime: a game's prefix is found by `PrefixRole::Game { game }` (not `g-<slug>-<rt8>` of the current route) and the Steam prefix by `PrefixRole::SteamClient` (its `steam-local-<rt8>` id is fixed when it is provisioned, §9.6; `services::prefix::steam_prefix_source` computes it from the catalog's current Steam-lane runtime today), and the launch runs on the prefix's bound runtime (§8.5 "pinned by default"). Until a bound build can run after it leaves the catalog (WP-6.3 task 3), a mismatch is refused (`conflict`), never answered with a second prefix (lost saves, or a second Valve login).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-prefix                  # truncated-hive fixture → restore offer; MigrateSaves copies the declared paths
  cargo xtask it -- -E 'test(prefix_scoped_real_) | test(prefix_scoped_steam_)'
  test ! -e "$WINTOMAC_HOME/prefixes/$(wintomac game explain steam:967460 | sed -n 's/^prefix=//p')/pfx/dosdevices/z:"
  grep -Eq '^scoped_steam_prefix: (PASS|FAIL)' docs/design/supervised/m3-targets.md   # the line WP-3.3 reports; WP-3.7 writes it
  ```

### WP-3.4 Slice recipes and engine profiles: Team Compat · S · P1

- **Owns:** `crates/wtm-compat/**`, `recipes/**`, `catalog/redists.toml`, `crates/wintomac-core/src/{api,services}/compat.rs`, `crates/wintomac-cli/src/cmd/recipe.rs`.
- **Consumes:** `resolve()`, M2 results (including the redistributables list from WP-2.3).
- **Tasks:**
  1. Recipes for 588430, 356670, 630, 967460, the steam client, vkQuake and Godot, each with `[[tested]]` rows from M2/M3.
  2. Unity and Unreal profiles with `api_switch`.
  3. `catalog/redists.toml`: VC++ 2005–2022 (x86/x64), DirectX June 2010 (`DXSETUP /silent`), .NET Framework, PhysX, XNA 4.0 and the UE4 prerequisites, each with silent arguments and a registry `done_if` check.
  4. **Carried from M1** (contract-changes "WP-1.10" item 14), with WP-3.9 (WP-1.6 items 3, 6 and 10): `services::compat::resolve_for` replaces `builtin_defaults()` in the library and sessions (the renderer-variant second pass, `--renderer` and `-- <args>` as the user layer after the recipe's `launch.args`, `game_overrides_set` through `user_overlay`, `local:` matching); `games_list` writes `compat_matches` rows keyed by `wtm_compat::compiled_digest()`; `game explain` adopts `wtm_compat::explain::values`, recording the key changes (`native_feel.retina` → `runtime.retina`, `native_feel.log_pixels` → `runtime.dpi`) in `cli.md` and the DTO together. *(The key rename is done: M4 Wave 0, contracts E9.)*
- **Accept:**
  ```sh
  wintomac recipe lint recipes/ && wintomac game explain steam:588430 | grep -q 'layer=recipe'
  ```

### WP-3.5 UI slice: Team UI · L · P1

- **Owns:** `app/**`.
- **Consumes:** the IPC contract; `FakeCore` until WP-3.7 merges, then the real core.
- **Tasks:**
  1. `/library` with real art, filters and chips.
  2. `/game/[id]`:
     - the Play state machine;
     - renderer and Game Mode chips;
     - the "Why?" popover;
     - "Needs: <redist>", the Cloud note, Verify files, Restore last good;
     - log tail.
  3. `/steam`: QR panel, client card with Repair/Rebuild.
  4. `/downloads` and onboarding wired to real jobs, with every failure path of ARCHITECTURE §16.2 and the canary-window copy.
  5. Notifications, the Dock badge, and the update notice (WP-3.8).
  6. Self-test suites `ui-slice` (`FakeCore`) and `smoke-real` (real core, local games only, no account actions).
  7. **Carried from M1** (contract-changes "WP-1.10" item 14): build the core with `CoreConfig::app(root)` (the activation hand-off, so app sessions record `focus=frontmost`/`user-active-elsewhere`, WP-1.10 item 8; R13's A-lite check is queue row 7); `Resources/testapps` in the bundle (WP-1.7 items 31/34); `SteamEvent::SignInFailed { reason }` in the reducer, with Core at WP-3.7 (WP-1.8a item 4.2); the `liquid-glass` class on macOS 26+ from `AppInfo.macos` (WP-1.9 item 7); `app.log` rolled daily and kept 7 days (§7.7, the plugin's rotation setting).
- **Accept:**
  ```sh
  npm --prefix app test && npm --prefix app run check
  npm --prefix app run tauri build -- --bundles app
  WINTOMAC_FAKE_CORE=1 WINTOMAC_SELFTEST=ui-slice perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 120 \
    target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
  ```

### WP-3.6 Local games and the first no-account titles: Team Quality · M · P1

- **Owns:** `catalog/testgames.toml`, `testapps/**`, `crates/wtm-diag/**`, `crates/wtm-it/tests/{canary,e2e,onboard}_*.rs`, `crates/wintomac-cli/src/cmd/{doctor,canary,diag}.rs`; and, by Core's decision (contract-changes "Core: int/m3 before wave B" items 3–4), `crates/wintomac-core/src/services/artifacts.rs` (the `Onboard` job; WP-1.1's file, no other M3 owner) and the `fetch_drop_after_bytes` failpoint in `crates/wtm-fetch/src/{lib,download}.rs` (that failpoint and its tests only).
- **Consumes:** `game add`, `run`, the install transaction.
- **Tasks:**
  1. Pin vkQuake 1.37.0 (+ LibreQuake `lite.zip`), Godot 4.7.2 and godot-benchmarks from their upstream release URLs (research 05 §4), recording sha256s and `verification = "tofu"` with two fetches.
  2. `game add` and play vkQuake (Vulkan → MoltenVK 1.4.2).
  3. Godot `--rendering-driver d3d12` and `vulkan` with `--run-benchmarks --save-json` (D3D12 → vkd3d).
  4. **Onboarding tier (T3n, T0):** implement the `Onboard` job (`services::artifacts::onboard`, behind Core's `CoreApi::onboard()` stub; CCR-1.9-1: the onboarding set, then the template and its canaries, resumable). `onboard_*` cases run it from an empty `$DEV/it/onboard-<run>` over the real upstream URLs. They also cover a failpoint after each step and a dropped connection (failpoint `fetch_drop_after_bytes`, which this WP adds to `wtm-fetch`; `--network` compiles the failpoints in), both resuming from `.part`. T0 is recorded.
- **Accept:**
  ```sh
  cargo xtask with-lock wine -- wintomac artifacts import-local "$DEV/downloads"     # adopts the kept archives; builds the templates (Wine)
  out=$(for a in component/vkquake-1.37.0 component/librequake-0.09-beta-lite component/godot-4.7.2 component/godot-benchmarks-b059e38; do wintomac artifacts install "$a"; done)
  test "$(printf '%s\n' "$out" | grep -c '^state=installed$')" -eq 4 && test "$(printf '%s\n' "$out" | grep -c '^fetched_bytes=0$')" -eq 4     # adopted, not downloaded
  cargo xtask it -- -E 'test(e2e_vkquake_first_window) | test(e2e_godot_d3d12_benchmarks) | test(e2e_godot_vulkan_benchmarks)'
  cargo xtask it --network -- -E 'test(onboard_)'     # asserts T0 ≤ 180 s + measured download time; resume after drop
  wintomac doctor --leaks
  ```

### WP-3.7 M3 integration and attended demo: Team Core · M · P2

- **Owns:** `crates/wintomac-core/src/{lib,core,jobs,events,wiring}.rs`, `Cargo.toml`, `Cargo.lock`, `crates/wtm-model/**` (contract changes), `docs/design/supervised/m3-targets.md` (written by WP-3.7 from the lines the other WPs report, such as WP-3.3's `scoped_steam_prefix:` and the T0–T8 measurements).
- **Consumes:** every M3 WP.
- **Tasks:**
  1. Merge into `int/m3` in the order 3.9 → 3.3 → 3.4 → 3.1 → 3.2 → 3.6 → 3.8 → 3.5.
  2. Apply the Scoped Steam prefix verdict to `steam.toml`.
  3. Run T0–T3f, T3n, and `cargo xtask audit`.
  4. Run the attended demo from an empty data root, and record T0–T8.
  5. **Carried from M1** (contract-changes "WP-1.10" item 14): `JobManager` ids equal to the jobs journal's ids and "Resume" re-creating a job from its row after a restart (WP-1.1 item 7); CCR-1.9-1's remaining half (the `onboard` IPC command and the app's one-call starter, with UI; Core declared `CoreApi::onboard()` on int/m3 and WP-3.6 implements the job), CCR-1.9-3 `job_pause` and CCR-1.9-5 FakeCore failure scenarios (with WP-3.5 and WP-3.6); CCR-1.9-2 `rosetta_install()` once Platform has the helper; `SteamEvent::SignInFailed` with WP-3.5; Core's review of WP-3.9's Derived DXVK flip; settings into behaviour (`max_gui_sessions` → `SupervisorConfig`, `verbose_logs` → the log filter, `stop_games_on_quit` → the app's quit path); the multi-call binary when the `.app` crosses 40 MiB (WP-1.10 item 11, task 4); and re-checking `deny.toml`'s accepted advisories whenever steamroom or the specta triple moves.
  6. **Done on `wp/3.7-m3-assembly`:** all of task 5 except `rosetta_install()` (no Platform helper yet) and the `Derived` flip (never landed; WP-4.1 task 9). Contract-changes "WP-3.7". Tasks 2–4 are attended: `docs/ATTENDED_QUEUE.md` rows 37–44, with `docs/design/supervised/m3-targets.md` holding what is pending.
- **Accept:** the exit criteria above, plus:
  ```sh
  cargo xtask check && cargo nextest run && cargo xtask it && cargo xtask audit
  cargo xtask it -- -E 'test(targets_t1) | test(targets_t2) | test(targets_t3) | test(targets_t7) | test(targets_t8)'   # each asserts its §11.1 budget
  ```

### WP-3.8 Release, update check and version skew: Team Export · M · P1

- **Owns:** `xtask/src/release.rs`, `crates/wtm-sys/src/translocation.rs`, `crates/wtm-launchspec/**`, `crates/wintomac-core/src/{api,services}/update.rs`, `crates/wintomac-cli/src/cmd/update.rs`, `crates/wtm-it/tests/release_*.rs`, `README.md` (install, first run, manual uninstall), `docs/design/supervised/m3-release.md`.
- **Consumes:** ARCHITECTURE §24, §15.5, `UpdateSource`.
- **Tasks:**
  1. `cargo xtask release`: `--bundles app`, `release` profile, inside-out ad-hoc signature, `codesign --verify --deep --strict`, `ditto -c -k --keepParent` zip and `SHA256SUMS`. Humans run it; agents never do unless the user asks.
  2. Translocation detection (`SecTranslocateIsTranslocatedURL`) with the "Move wintomac to Applications" prompt. It never shows for a non-translocated copy. (Since WP-4.5.8 the prompt is the note "Drag jmac to Applications", and the app no longer moves itself.)
  3. `UpdateSource`:
     - `None` by default;
     - `GithubReleases { repo }` once the user names a release location;
     - a daily check, "Check now", an off switch, no identifiers sent.
  4. `launchspec_version` and `stub_reads` in `wtm-launchspec`, with a compatibility test harness that runs every archived stub version (`tests/fixtures/stubs/<ver>/`) against the current `export-prepare`.
  5. **Attended check on this Mac:**
     1. the user downloads the zip through a browser from a local file server, so it is quarantined;
     2. the user unzips it in `~/Downloads` and opens it;
     3. record the Gatekeeper prompt, the "Open Anyway" flow, translocation detection and the move.

     Agents never strip or add quarantine.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-launchspec -p wintomac-core -E 'test(launchspec_compat_) | test(update_)'   # old stubs vs new CLI; version compare
  cargo nextest run -p wtm-sys -E 'test(translocation_)'
  grep -Eq '^open_anyway: PASS' docs/design/supervised/m3-release.md && grep -Eq '^translocation_prompt: PASS' docs/design/supervised/m3-release.md   # PASS only: a recorded FAIL is a result, not an accept
  ```

### WP-3.9 Steam-aware planning: Team Graphics · M · P1

- **Owns:** `crates/wtm-plan/**`, `crates/wtm-pe/**`, `catalog/selection.toml`, `crates/wintomac-core/src/{api,services}/library.rs`, `crates/wintomac-cli/src/cmd/{game,plan}.rs`, `crates/wtm-it/tests/select_*.rs`.
- **Consumes:** `SteamNeeds`, `DrivePolicy`, `PrefixOp`, `steam/libraries.toml`.
- **Tasks:**
  1. Steam-prefix lane routing (ARCHITECTURE §10.3 rule 1) and `SteamNeeds` (gate, launch mode, `CloudPolicy`).
  2. DOS-path `program` for Scoped prefixes (`D:\…`) and for each Steam library letter (`S:\…`, `T:\…`).
  3. Per-launch registry deltas (RetinaMode, LogPixels, modifier keys) as `PrefixOp`s for `OnlineRegExe` in the shared prefix.
  4. `game explain` output with the frozen keys (`prefix=`, `layer=`), and the reroute-to-Steam-prefix plan after a `SteamNotReady` outcome.
  5. **Frame cap for wined3d-GL** (R30, CCR-0R.2-2): D3D8/D3D9 games default to wined3d-GL, which ignores windowed vsync on Sikarugir. Before M3's first D3D8/D3D9 game, the plan caps it at the display's refresh rate, by the mechanism WP-1.7's measurements support (the Mac driver's vsync with an unlocked screen, or wined3d-GL over WineMetalGL's Metal-paced `opengl32` [I]). Record the choice in `docs/design/interfaces/wtm-plan.md`.
  6. **Carried from M1** (contract-changes "WP-1.10" item 14), with WP-3.4 for the resolver: the library service's interim inputs swapped for their owners (store receipts for installed artifacts, `wtm_pe::scan` with its `scans` rows, `wtm_compat::resolve`, the `wtm-sys` host probes, the prefix lookup) and `doctor --reindex` importing the `.game` index (WP-1.3b item 3); the catalog flip to the `Derived` DXVK flavour with its planner rule, WP-1.1's install hook, data and tests, reviewed by Core at WP-3.7 (WP-1.3a item 1, CCR-0.5-1); the catalog's `d3dmetal` paired with `wtm_render::d3dmetal::current` (WP-1.3a item 5).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-plan -E 'test(steam_) | test(dos_path_) | test(reg_delta_) | test(reroute_) | test(frame_cap_wined3d_gl)'
  ```

---

## M4: Feels native, self-heals, every backend

- **Goal.** Turn the slice into the native-feel product:
  - self-healing renderer selection with learned winners;
  - D3DMetal in the chains when imported; DXVK-macOS and cnc-ddraw fallbacks; dappermint on demand;
  - per-game display and input settings and HUD stats;
  - the controllers screen;
  - ProtonDB hints, protonfixes import, winetricks;
  - diagnostics bundle;
  - the no-account E2E suite with perf baselines;
  - Linux-only labels with the steamac hand-off (out of scope since 2026-11-22 (the user), DECISIONS "Decided (2026-11-22)"; the code built for it stays until its planned removal after M4, see "After M4" below WP-4.10);
  - an installer flow for non-Steam games;
  - storage management, external library folders and disk-full handling;
  - third-party launcher and anti-cheat labels from data;
  - every Stable-tier renderer proven on a real title.
- **Exit criteria (demo):**
  1. An injected DXMT failure falls back to DXVK automatically, with a toast. The winner is learned and used first next time. An injected DRM signature never advances the chain.
  2. `wintomac bench run --suite no-account` passes in an approved A-lite window (unlocked screen), and baselines are stored.
  3. T4 (steady state: from Game Mode on + 1 s, ≥ 600 frames) and T5 are met in `cargo xtask it --fullscreen` (A-lite), with `focus=frontmost` recorded.
  4. The D3D12 engine-switch policy is decided by the Ghostrunner Demo data (attended).
  5. A diagnostics bundle is produced, and its redaction is verified by a test.
  6. ~~Linux-only titles show the label, or "Open in steamac" when steamac is installed.~~ (2026-11-22, the user, M4 decision 22 and the dialog after it: this clause is dropped, because Linux-only games are out of scope, DECISIONS "Decided (2026-11-22)".) Titles that need a third-party launcher show "Needs <launcher>".
  7. A GOG-style offline installer (`.exe`) installs and plays through `game install-from`.
  8. **Real-game backend matrix** (A-lite; `[[tested]]` rows written): one real title per Stable-tier renderer.

     | Renderer | Title |
     |---|---|
     | D3DMetal | FINAL FANTASY XVI Demo (2738000); the Wukong Benchmark (3132990) only if its Denuvo activates under Wine |
     | vkd3d | a D3D12 title that draws on Wine vkd3d, chosen in WP-4.4; not the Godot D3D12 benchmark, which draws nothing there (contract-changes "WP-3.6" item 4); if none qualifies, the gap is recorded (2026-11-09, the user, M4 decision 7: recorded as a gap for M4, with the reason written down: no title on U1's list qualifies, and WP-4.4's two candidates, Veloren and Unity's Chop Chop, need the user's approval to download, so neither is downloaded or run in M4 and one is picked in M5 (contract-changes "M4: WP-4.4" §1). The Ghostrunner Demo (1249200) does not qualify either: on 2026-11-22, on vkd3d with its "with DirectX 12 RTX (experimental)" start option, the user's answer began "Black throughout." and their rating was "Borked"; with ray tracing off it was not tried) |
     | DXMT | Fallout Shelter (588430) |
     | DXVK-macOS | Fallout Shelter with DXMT disabled |
     | wined3d-VK | Alien Swarm (630) and the D3D8 Spooky's (356670) (2026-11-22, the user, M4 decision 21, "Record it as a gap (Recommended)", whose description read "exit 8 can close without a wined3d-VK game, with the reason written down": its test triangle fails to compile its shaders on this Mac, known since M1) |
     | WineMetalGL | Red Eclipse 2 (967460) and Xonotic |
     | MoltenVK | vkQuake, and Aperture Desk Job (1902490) with `-vulkan` |
     | DXMT (D3D11) | Desk Job |
     | cnc-ddraw | a free DirectDraw title chosen in WP-4.4; if none qualifies, the gap is recorded (2026-11-25, the user: "Record it as a gap": Cave Story runs on cnc-ddraw-7.1.0.0, `e2e_cavestory_first_window` passes with `focus=cli`, but it has no rating by the user, so no `[[tested]]` row is written; M4 closes this row as a gap) |
  9. A job on a nearly full volume refuses with `NoSpace` before writing. A Steam game installs to and plays from a library folder on an external (or disk-image) volume.

### M4 Wave 0: contracts (`wp/4.0-contracts`, Core)

- **The list.** `docs/design/m4/contracts.md` pre-declares every shared surface M4 needs (model types, store carve-outs, core seams, IPC DTOs and commands, the clap tree and frozen CLI keys, `Cargo.toml` features, catalog files), so no M4 WP edits a shared root afterwards. Where it differs from `docs/design/m4/kickoff.md` §3–§6, it wins. The record is `contract-changes.md` "M4 Wave 0: contracts (wp/4.0-contracts), 2026-11-09".
- **Branches and merge order** (kickoff §1). `int/m4` = `int/m3` + `wp/4.0-contracts`, and every M4 WP branch is cut from it (Git, above). Merge order: 4.0 → 4.4a → 4.10 → 4.7 → 4.3 → 4.1 → 4.2 → 4.5 → 4.6 → 4.4 → 4.8; each merge reruns that WP's accept lines, `cargo xtask check` and `cargo nextest run` on `int/m4`. **WP-4.4a** is kickoff §4's test-app slice of WP-4.4 (`wp/4.4a-testapps`), merged first so WP-4.1's and WP-4.7's cases find their programs.
- **Migration numbers (B1).** `0060_learned.sql` → WP-4.1, `0070_protondb.sql` → WP-4.3, `0090_storage.sql` → WP-4.10, and `0080_export.sql` stays M5's (WP-5.1, below); like the M4 files it must not reference a `0100`/`0110` table, because a fresh root applies it first. `wtm-store`'s `build.rs` refuses a `0060`/`0070`/`0080`/`0090` file of another domain. Wave 0 lands no DDL: each owner writes its own migration, and WP-4.1's `0060` keys learned rows by `renderer_digest` too (contracts K1-6).
- **Owners for files the WP lists leave open (G3).** These carve-outs extend the "Owns" lines below and are exclusive like them:

  | Path | Owner |
  |---|---|
  | `catalog/redists.toml`, `catalog/winetricks.toml`, `docs/design/licences.md`, `crates/wtm-store/src/compat_rows.rs`, `crates/wtm-dyld-exec/**`, `crates/wtm-compat/tests/compat_data.rs`, `crates/wintomac-cli/tests/m4_compat_core.rs`, `xtask/tests/m4_compat_stubs.rs` | WP-4.3 |
  | `catalog/components.toml`, per entry: the winetricks script, every winetricks payload and every `build_input = true` entry (the other entries keep their owners) | WP-4.3 |
  | `catalog/launchers.toml`, `docs/design/experiments/m4-launchers.md`, `crates/wtm-testkit/src/fakes/depotdownloader.rs` (Core added the stub and its `fakes/mod.rs` line), `crates/wintomac-cli/tests/m4_steam_core.rs` | WP-4.6 |
  | `tests/wine/risk.toml`, per row: the `[[graphics]]` and `[[verdict]]` rows of WP-4.1's renderers (D3DMetal, cnc-ddraw, the Derived DXVK flavour); `crates/wtm-store/src/{learned,scans}.rs`; `crates/wintomac-cli/tests/m4_learned_core.rs`; and the one-line `PLANNER_SEES_GODOT_APIS = true` flip in `crates/wtm-it/tests/e2e_godot.rs` (WP-4.1's accept line 3 needs it; WP-4.4 leaves that file alone until WP-4.1 merges) | WP-4.1 |
  | `tests/wine/risk.toml`'s other rows (every `[[program]]` row too), `crates/wtm-it/tests/bench_*.rs` (the bench cases' nextest bound, contracts F8), `crates/wintomac-cli/tests/m4_diag_core.rs`, `xtask/tests/m4_bench_stub.rs` | WP-4.4 |
  | `tests/wine/expectations.toml`: generated, never edited by hand. A WP that changes one of its inputs (`risk.toml`, the selection table) runs `cargo xtask expectations` and commits the result; `--check` fails a stale file, and Core reviews the diff at merge, like `bindings.ts` | — |
  | `testapps/**` | WP-4.4a until it merges, then WP-4.4 |
  | `docs/design/experiments/m4-native-feel.md` | WP-4.2 |
  | `crates/wintomac-core/src/services/library/installer.rs`, `crates/wintomac-cli/tests/m4_installer_core.rs` | WP-4.7 |
  | `crates/wintomac-cli/src/cmd/controllers.rs`, `crates/wintomac-cli/tests/m4_controllers_core.rs` | WP-4.5 |
  | `docs/design/interfaces/wtm-sys.md` | per row: each WP its own module's rows (WP-4.2 `display`/`notify`/`activation`, WP-4.5 `gamecontroller`) |
  | `crates/wtm-store/**` other than the files above, `crates/wintomac-cli/tests/m4_storage_core.rs` | WP-4.10 |

  `crates/wtm-catalog/tests/snapshots/catalog__artifact_summary.snap` is generated, like `bindings.ts`: a WP that changes a pin in `catalog/` regenerates it (`INSTA_UPDATE=always cargo nextest run -p wtm-catalog -E 'test(artifact_summary)'`) and Core reviews the diff at merge. `catalog/rev.toml` is Core's: Core bumps it at each merge that carries catalog data (G5); the wtm-catalog tests read it and pin no artifact count (G4).
- **FakeCore scenarios (C11).** `WINTOMAC_FAKE_SCENARIO=m4`: one fallback then the learned order, a game that needs attention, a game with anti-cheat, launcher, stale and blocking flags, the steamac and native-Steam handlers, three library folders (one disconnected), two pads (one a duplicate) with an input stream, Game Mode edges on → paused → on with frame series, and launch variants. `WINTOMAC_FAKE_SCENARIO=m4-readonly`: the default world with the core read-only (the `CoreReadOnly` notice, writing jobs refused), and none of the `m4` fixtures. The default world is unchanged, except the default library folder's id, which is the product's `default` (contract-changes "M4 Wave 0" section 8). WP-4.8's `ui-m4` runs on both.
- **Stubs.** Every command and core method an M4 WP fills exits 3 naming that WP on the product core and prints its frozen keys on FakeCore (snapshot tests). The product-core checks sit in the owners' own files (the G3 rows above): `crates/wintomac-cli/tests/m4_<domain>_core.rs` for the CLI, `xtask/tests/m4_*` for xtask's stubs, and each `services/<domain>.rs`'s tests for the core methods, so a WP that fills a stub edits only its own files. Core's `commands.rs` keeps the `FakeCore` snapshots (`case!(…, owner_test)`), which filling a stub does not change.
- **Accept (Core, contracts H5).** `cargo xtask check` already compares `bindings.ts` with a fresh export. The specta snapshot test runs only with the `specta` feature, which a plain `cargo nextest run` never enables, so it has its own line.
  ```sh
  cargo xtask check && cargo nextest run && npm --prefix app test && npm --prefix app run check
  cargo nextest run -p wintomac-core --features specta -E 'test(specta_export)'
  test "$(cargo tree -e normal -p wintomac-core | grep -c tauri)" -eq 0
  cargo build -p wintomac-cli && test "$(strings -a target/debug/wintomac | grep -c GenerateAccessTokenForApp)" -eq 0
  cargo nextest run -p wintomac-cli -E 'binary(/^m4_[a-z]+_core$/)'   # each WP's CLI stubs exit 3 naming it
  ```

### WP-4.1 Self-healing, learned results and backend breadth: Team Graphics · L · P1

- **Owns:** `crates/wtm-pe/**`, `crates/wtm-render/**`, `crates/wtm-plan/**`, `catalog/{renderers,selection}.toml`, `crates/wintomac-core/src/{api,services}/{library,learned,d3dmetal}.rs`, `crates/wintomac-cli/src/cmd/{game,plan,d3dmetal}.rs`, `crates/wtm-it/tests/select_*.rs`, `crates/wtm-store/migrations/0060_learned.sql`.
- **Consumes:** `Outcome`, `advance()`, the `LearnKey` layer in `resolve()`, M2 D3DMetal results.
- **Tasks:**
  1. Probation, advance and the learned store (§10.5), including the AVX retry.
  2. The pre-launch canary probe (§10.6).
  3. "Needs attention" when a chain is exhausted.
  4. D3DMetal in the D3D12 and D3D11 rows when imported, with `D3DM_*` knobs.
  5. Fallbacks: DXVK-macOS (`EnvPrepend dxvk`) and cnc-ddraw (`PrefixLink`).
  6. The experimental tier toggle: user-fetched VKD3D-Proton and the DXVK 3.1.1 fork, never exported.
  7. **Native-feel planning** (moved here from WP-4.2, because it is env and prefix-op assembly in `wtm-plan`): Retina and LogPixels, modifier keys, frame-cap mapping (DXMT, DXVK, D3DMetal), MetalFX toggles, and the mouse knobs decided in M2.
  8. **Carried from M3: CCR-3.6-3** (contract-changes "WP-3.6" item 3): the library's scan must see a large exe's graphics APIs. `services/library/interim.rs` reads the first 64 MiB and Godot 4.7.2 names its APIs at about 117 MB, so `game scan` finds none, the plan has no renderer chain and `run --renderer` has no effect. Scan the whole file (streamed, a bounded window) or finish the move to `wtm_pe::scan` that WP-3.9 task 6 carried. Without `--renderer`, Godot's `d3d11.dll` string would then put the D3D11 row first although Godot has no D3D11 driver, so also take the API from `--rendering-driver`, or add a recipe field with Compat. Flip `PLANNER_SEES_GODOT_APIS` in `e2e_godot.rs` with WP-4.4, which owns that file in M4.
     **Status 2026-11-10 (Core, wave 3; kickoff tasks 12–13):** done on `int/m4` (`58ef9e6`) by the streamed scan (to the end of the exe's sections, at least 64 MiB), the API from `--rendering-driver` and the flip; the swap to `wtm_pe::scan` stays task 10's. The last Accept line waits on the real-Wine Godot pair (m4-sitting block 1.2 (j)); CCR-3.6-3 closes when it passes (contract-changes "M4: Core follow-ups, 2026-11-10 (wave 3)" §4).
  9. **Carried from M3: the catalog flip to the `Derived` DXVK flavour** (WP-1.3a item 1, CCR-0.5-1), which WP-3.9 did not reach, so WP-3.7 had nothing to review: the planner rule, the install hook, the data and its tests land together.
  10. **Carried from M3: the rest of WP-3.9 task 6** (review of `int/m3`, contract-changes "WP-3.7 review" item 11): `wtm_pe::scan` replaces `interim::scan_exe` for every local and installed-Steam plan, with `scans` rows, so `games_list` stops re-reading each exe and rewalking its tree on every call, and `launcher`, `anticheat` and `redists` reach `GameDetail.scan` and the `NeedsLauncher` filter (M4 exit 6 needs them). Add the `select_` case that proves `NeedsLauncher` on the real core.
  11. **Carried from M3, same item:** `interim::installed` reads store receipts for what is installed, keeping the projection for what is installable, so `plan`, `game explain` and the `game list` renderer stop naming artifacts that are not there; `interim::host_facts` gives way to the `wtm-sys` probes (displays included, today `[]`); `doctor --reindex` imports the `.game` index (WP-1.3b item 3).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-plan                    # incl. native-feel env/reg-delta snapshots
  for t in select_fallback_broken_dxmt select_learned_winner_first select_cncddraw select_drm_signature_no_advance; do
    test "$(cargo nextest list -p wtm-it --features wine-it -E "test(=$t)" -T oneline | wc -l)" -eq 1 || exit 1   # each case exists by its exact name, so the OR filter below cannot pass on a subset
  done
  cargo xtask it -- -E 'test(=select_fallback_broken_dxmt) | test(=select_learned_winner_first) | test(=select_cncddraw) | test(=select_drm_signature_no_advance)'
  cargo xtask it -- -E 'test(e2e_godot_d3d12_benchmarks) | test(e2e_godot_vulkan_benchmarks)'   # with PLANNER_SEES_GODOT_APIS = true: the plan keeps the forced renderer (CCR-3.6-3); the flip is on since 58ef9e6 (2026-11-10), and this line waits on its real-Wine run (m4-sitting block 1.2 (j))
  ```

### WP-4.2 Native-feel settings, telemetry and experiments: Team Supervisor · L · P1

- **Owns:** `crates/wtm-supervisor/**`, `catalog/signatures.toml`, `crates/wtm-sys/src/{display,notify,activation}.rs`, `crates/wintomac-core/src/{api,services}/sessions.rs`, `crates/wintomac-cli/src/cmd/{run,sessions}.rs`, `crates/wtm-it/tests/{launch,native_feel}_*.rs`.
- **Consumes:** `NativeFeel` config (planned by WP-4.1), `hud.csv`, `GameModeState`, `FocusState`.
- **Tasks:**
  1. Apply the native-feel settings at launch (the `OnlineRegExe` deltas from WP-4.1's plan) and expose them in the sessions service.
  2. HUD stats → `Session.frame` events, with T4 computed from frames after Game Mode on + 1 s; Game Mode state events; activation timing; audio stream latency in diagnostics mode.
  3. **Experiments** (each under the GUI lock and A-lite; results in `docs/design/experiments/m4-native-feel.md`):
     - `CaptureDisplaysForFullscreen` vs raised borderless, plus tearing with vsync off;
     - VRR on the 165 Hz panel;
     - fullscreen on a non-main display;
     - the Game Mode engage hitch, and whether activating before the first frame removes it;
     - shader-cache persistence;
     - **display-mode changes:** a game requesting 640x480 and 1080p on the built-in and external panels; does Wine resize the desktop, and does it restore it on Cmd-Tab and quit? This decides "Keep desktop resolution";
     - **HDR:** DXMT EDR on the XDR panel;
     - **notch:** fullscreen on the built-in panel, and what the notch hides;
     - D3D12 Ghostrunner Demo DX11+DXMT vs vkd3d, attended.
- **Accept:**
  ```sh
  for t in native_feel_t4_steady_pacing_sik native_feel_t5_game_mode_sik native_feel_t7_quit_sik; do
    test "$(cargo nextest list -p wtm-it --features fullscreen -E "test(=$t)" -T oneline | wc -l)" -eq 1 || exit 1   # WP-4.2's cases exist (the M1/M3 native_feel_ cases alone would pass a prefix filter)
  done
  cargo xtask it --fullscreen -- -E 'test(=native_feel_t4_steady_pacing_sik) | test(=native_feel_t5_game_mode_sik) | test(=native_feel_t7_quit_sik)'   # A-lite: T4 over ≥ 600 steady frames, T5 on ≤ 1 s, T7 quit; focus= recorded
  export WINTOMAC_HOME="$DEV/it/wp42-hud-$(date +%s)" && test ! -e "$WINTOMAC_HOME" && wintomac artifacts import-local "$DEV/downloads"   # a new scratch root: no older bench or diagnostics hud.csv can count
  wintomac run --exe testapps/bin/d3d11tri.exe -- --frames 300   # plain play: no Metal HUD and so no hud.csv (U6, decided 2026-11-09; the planner's rule R2)
  test "$(ls "$WINTOMAC_HOME"/logs/sessions/*/*/hud.csv 2>/dev/null | wc -l)" -eq 0
  wintomac run --exe testapps/bin/d3d11tri.exe --diagnostics -- --frames 300   # the HUD and its log come only with a --diagnostics or bench run (the HUD logs frames only with its visible overlay, Q8a)
  test "$(ls "$WINTOMAC_HOME"/logs/sessions/*/*/hud.csv | wc -l)" -eq 1 && test -s "$(ls "$WINTOMAC_HOME"/logs/sessions/*/*/hud.csv)"   # exactly the diagnostics run's session, and it is not empty
  test "$(grep -c '^display_mode_change: ' docs/design/experiments/m4-native-feel.md)" -eq 1
  test "$(grep -Eic '^display_mode_change: *$|^display_mode_change: .*tbd' docs/design/experiments/m4-native-feel.md)" -eq 0   # a measured value (rows 52/53), never the skeleton's TBD
  ```

### WP-4.3 Compat breadth: Team Compat · M · P1

- **Owns:** `crates/wtm-compat/**`, `recipes/**`, `xtask/src/{recipes,protondb}.rs`, `catalog/components.toml` (its compat entries: the winetricks script and payloads and the `build_input` pins; G3), `crates/wintomac-core/src/{api,services}/compat.rs`, `crates/wintomac-cli/src/cmd/recipe.rs`, `crates/wtm-store/migrations/0070_protondb.sql`.
- **Consumes:** research 05.
- **Tasks:**
  1. `cargo xtask protondb` builds the side-car from the `bdefore/protondb-data` dump (downloaded under `$DEV/downloads/protondb/`). Also the live summaries client (ETag cache, ≤ 1 req/s).
  2. `cargo xtask recipes import-protonfixes` from a pinned umu-protonfixes checkout under `$DEV/downloads/` (parse only, never execute).
  3. Pinned winetricks with an allowlist; verbs run on a snapshot. The allowlist covers the redistributables that depots do not ship (§12.2 step 6).
  4. Known-issue flags (`needs-launcher:<name>` included) and staleness badges.
  5. **Anti-cheat data:** check the licence of AreWeAntiCheatYet's dataset first and record it in `docs/design/licences.md`. If redistribution is allowed, build `compat/anticheat-<yyyymm>.json` like the ProtonDB side-car; otherwise use a rate-limited live lookup with attribution, or keep hand-set flags.
  6. "Share this result": a recipe snippet with a `[[tested]]` row, copied to the clipboard.
  7. `[[tested]]` rows for every title in M4 exit criterion 8, and vkQuake's and Godot's from WP-3.6's runs (`recipes/other/{vkquake,godot}.toml`, values in contract-changes "WP-3.6" item 4; both recipes say `untested` until then).
  8. **Carried from M3: the rest of WP-3.4 task 4** (review of `int/m3`, contract-changes "WP-3.7 review" item 10), with WP-4.1 for `services/library.rs`:
     - the second pass: `launch_config` resolves again with `Facts::{lane, renderer, api, macos}` once the route and chain are known, so the `Lane` layer joins and `[[variant]] when.renderer|lane|runtime|api|macos` hold at launch (`recipe lint` accepts them today; no bundled recipe has one);
     - `games_list` writes `compat_matches` rows keyed by `wtm_compat::compiled_digest()`;
     - `Resolution.rating` reaches `GameSummary.rating`, so `game list` and the `/library` "Plays well" filter change when a recipe's rating does (every bundled recipe is `untested` until task 7);
     - `game explain` adopts `wtm_compat::explain::values`. The key changes (`native_feel.retina` → `runtime.retina`, `native_feel.log_pixels` → `runtime.dpi`, and the rest of contracts E9) are done in M4 Wave 0, in `cli.md` and the DTO together, so the values keep the frozen keys;
     - `game_overrides_set` through `compat::user_overlay` and a per-game store.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-compat
  cargo xtask protondb --check && cargo xtask recipes import-protonfixes --dry-run "$DEV/downloads/umu-protonfixes"
  grep -Eq '^areweanticheatyet: (redistributable|lookup-only|not-allowed)' docs/design/licences.md
  ```

### WP-4.4 Diagnostics, bench and the no-account suite: Team Quality · L · P1

- **Owns:** `crates/wtm-diag/**`, `catalog/{testgames,macos}.toml`, `testapps/**`, `bench/**`, `xtask/src/bench.rs`, `crates/wtm-it/tests/{canary,e2e}_*.rs`, `crates/wintomac-core/src/{api,services}/diag.rs` (and `services/diag/`), `crates/wintomac-cli/src/cmd/{doctor,canary,diag,bench,replay}.rs`.
- **Consumes:** sessions, `hud.csv`, the redactor.
- **Tasks:**
  1. Add Xonotic 0.8.6 and UZDoom 5.0.3 + Freedoom 0.13.0 to `testgames.toml`.
  2. `bench run --suite no-account`: 1 warm-up + 3 runs, cold and warm caches. It refuses locked screens, so it is A-lite: it runs in a window the user approved.
  3. Baselines in `bench/baselines/m4.json`, and the T6 gate in `cargo xtask bench compare`.
  4. Diagnostics bundle with redaction tests, crash logs included, and the pre-filled issue text.
  5. `wintomac replay`.
  6. Bench runs are documented as a manual command. A launchd schedule is installed only if the user asks.
  7. **The real-game backend matrix** of exit criterion 8 (A-lite; Steam titles from the signed-in library), including the choice of a free DirectDraw title and of the vkd3d row's title.
- **Accept:**
  ```sh
  wintomac bench run --suite no-account && cargo xtask bench compare bench/baselines/m4.json     # A-lite
  cargo nextest run -p wtm-diag            # redaction: home, username, SteamID, tokens never present
  # on a new scratch root (one session), with the onboarding set imported (contract-changes "M4: WP-4.4" R12, Q10d):
  wintomac run --exe testapps/bin/d3d11tri.exe --timeout 20 -- --frames 300 && P="$(ls "$WINTOMAC_HOME"/logs/sessions/*/*/plan.json)" && test "$(printf '%s\n' "$P" | wc -l)" -eq 1 \
    && B="$(wintomac diag bundle | sed -n 's/^bundle=//p')" && test -f "$B" && case "$B" in "$WINTOMAC_HOME"/diag/bundles/*.zip) ;; *) false ;; esac \
    && test "$(unzip -Z1 "$B" | grep -c -x -e ISSUE.md -e doctor.txt)" -eq 2 && test "$(unzip -Z1 "$B" | grep -c -e '/plan.json$' -e '/inputs.json$' -e '/wine.log$')" -ge 3 \
    && test "$(unzip -p "$B" | grep -c -F "$HOME" || true)" -eq 0 && test "$(wintomac replay "$P" | sed -n 's/^matches=//p')" = true
  ```

### WP-4.5 Controllers and input: Team Platform · M · P1

- **Owns:** `crates/wtm-sys/src/gamecontroller.rs`, `crates/wtm-shim/**`, `crates/wtm-it/tests/shim_*.rs`, `crates/wintomac-core/src/{api,services}/controllers.rs`.
- **Consumes:** `inputtest.exe`, winebus registry keys, M2 pad results.
- **Tasks:**
  1. `GCController` listing.
  2. `controllers_test` running `inputtest` in a scratch prefix, streaming `InputEvent`s.
  3. Duplicate detection (SDL + IOHID; Steam Input).
  4. Turn Steam Input off in the Wine client configuration.
  5. A per-device "raw HID" knob.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-sys -E 'test(gamecontroller)'
  cargo xtask it -- -E 'test(shim_controllers_test_no_pad)'    # runs and reports 0 pads cleanly
  ```

### WP-4.6 Library breadth and Linux-only: Team Steam · M · P1

- **Owns:** `crates/wtm-steam/**`, `crates/wtm-linux/**`, `catalog/steam.toml`, `crates/wintomac-core/src/{api,services}/{steam,linux}.rs`, `crates/wintomac-cli/src/cmd/steam.rs`, `crates/wtm-it/tests/steam_*.rs`.
- **Consumes:** `LinuxRunner`, PICS `oslist`, `catalog/launchers.toml`.
- **Tasks:**
  1. Linux-only classification and the steamac hand-off (detected by bundle ID). (Out of scope since 2026-11-22 (the user); already built, and its code stays until the planned removal after M4, see "After M4" below WP-4.10.)
  2. Native Mac titles ("Play in Steam", `open steam://run/<id>`).
  3. The update flow.
  4. The DepotDownloader fallback path, end to end against fakes.
  5. The `-applaunch` recipe path, also used for `CloudPolicy::ViaApplaunch`.
  6. **Third-party launchers:** markers for the EA app, Ubisoft Connect, the Rockstar Launcher and Battle.net in `launchers.toml`; the "Needs <launcher>" badge and filter; session end and Game Mode behaviour through a hand-off, as `LauncherHandoff`.
  7. `steam adopt <dir>` (match `appmanifest_*.acf` or `common/<installdir>`, then `SteamVerify`) and one drive letter per library folder in the Steam prefix (`PrefixOp::Drive` + `libraryfolders.vdf`), on WP-4.10's `libraries.toml`.
  8. **Launcher research spike:** run one launcher (EA app or Ubisoft Connect) in a scratch prefix. Record CEF behaviour, login handling (the user logs in, never an agent) and dependencies in `docs/design/experiments/m4-launchers.md`. No product code; this decides whether M6+ adds an experimental launcher recipe.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-steam -p wtm-linux
  mkdir -p target/scratch && F="$(mktemp -d "$PWD/target/scratch/wp46-root.XXXXXX")" && cp -R crates/wtm-steam/tests/fixtures/m4-library-root/. "$F"   # WP-4.6's fixture data root (task 11): a cached library with 2 Linux-only titles and 1 that needs a launcher, no token
  test "$(WINTOMAC_HOME="$F" wintomac steam library --count --filter linux-only | sed -n 's/^count=//p')" -eq 2
  test "$(WINTOMAC_HOME="$F" wintomac steam library --count --filter needs-launcher | sed -n 's/^count=//p')" -eq 1
  ```

### WP-4.7 Installers, dappermint lane and media routing: Team Runtime · M · P1

- **Owns:** `crates/wtm-runtime/**`, `crates/wtm-prefix/**`, `catalog/runtimes.toml`, `crates/wintomac-core/src/{api,services}/prefix.rs`, `crates/wintomac-cli/src/cmd/{prefix,template}.rs`, `crates/wtm-it/tests/{runtime,prefix}_*.rs`.
- **Consumes:** `DrivePolicy` (`i:` map), the WP-1.7 `mfplay` verdict.
- **Tasks:**
  1. `game install-from <installer.exe>` (`i:` map for the job, then pick the installed exe).
  2. The dappermint lane on demand (macOS ≥ 26).
  3. `cutscenes-mf-missing` routing.
  4. Template revision bumps with profile deltas.
- **Accept:**
  ```sh
  for t in prefix_installer_flow runtime_dappermint_canary; do
    test "$(cargo nextest list -p wtm-it --features wine-it -E "test(=$t)" -T oneline | wc -l)" -eq 1 || exit 1   # each case exists, so the OR filter below cannot pass on one
  done
  cargo xtask it -- -E 'test(=prefix_installer_flow) | test(=runtime_dappermint_canary)'   # dappermint skipped below macOS 26
  ```

### WP-4.8 UI breadth: Team UI · L · P1

- **Owns:** `app/**`.
- **Consumes:** the IPC contract.
- **Tasks:**
  1. Settings tabs, with drag-to-reorder for the renderer chain, and a Launch options tab (PICS variants, user arguments).
  2. `/controllers`, `/diagnostics` (canary matrix, frame chart), `/engines` with the D3DMetal wizard, `/settings` (library folders, pause downloads while playing, update check), `/storage`.
  3. The "Needs attention" state, fallback toasts, the Game Mode chip states, and the anti-cheat and launcher badges.
- **Accept:**
  ```sh
  npm --prefix app test && npm --prefix app run check
  WINTOMAC_FAKE_CORE=1 WINTOMAC_FAKE_SCENARIO=m4 WINTOMAC_SELFTEST=ui-m4 perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 120 \
    target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
  WINTOMAC_FAKE_CORE=1 WINTOMAC_FAKE_SCENARIO=m4-readonly WINTOMAC_SELFTEST=ui-m4 perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 120 \
    target/release/bundle/macos/wintomac.app/Contents/MacOS/wintomac-app
  ```

### WP-4.9 M4 integration: Team Core · M · P2

- **Owns:** the composition root, `Cargo.toml`, `Cargo.lock`, `crates/wtm-model/**` (contract changes).
- **Consumes:** every M4 WP.
- **Tasks:** merge 4.10 → 4.7 → 4.3 → 4.1 → 4.2 → 4.5 → 4.6 → 4.4 → 4.8; run T0–T4 and T6; run the attended Ghostrunner and pad checks and the A-lite matrix.
- **Accept:** the M4 exit criteria, plus `cargo xtask check && cargo nextest run && cargo xtask it && cargo xtask it --fullscreen && cargo xtask audit`.

### WP-4.10 Storage, space and backups: Team Store · M · P1

- **Owns:** `crates/wtm-store/**`, `crates/wtm-fetch/**`, `crates/wintomac-core/src/{api,services}/storage.rs`, `crates/wintomac-cli/src/cmd/{storage,library_folder}.rs`, `crates/wtm-it/tests/store_*.rs`, `crates/wtm-store/migrations/0090_storage.sql`.
- **Consumes:** ARCHITECTURE §5 "Storage", job estimates from each job kind (Steam installs report manifest sizes through `JobCx`).
- **Tasks:**
  1. The preflight estimate and the 5 GB reserve on every writing job → `NoSpace`.
  2. ENOSPC classification mid-step → `Interrupted`, resumable; the read-only mode on `SQLITE_FULL`.
  3. `storage report` / `storage_report`, and purge of archives, snapshots (not `last-good`), caches and logs.
  4. `steam/libraries.toml`, `library-folder add|list|remove`, and the "drive not connected" state. The Steam prefix drive letters are applied by WP-4.6 through `PrefixOp::Drive`.
  5. `steam adopt` support in the store: a library folder registered in place.
  6. `tmutil addexclusion` and `.metadata_never_index` on the large roots, with a test that prefixes stay included.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-store -p wtm-fetch -E 'test(preflight_) | test(enospc_) | test(purge_) | test(library_folder_)'
  for g in preflight_:3 enospc_:3 purge_:3 library_folder_:3; do   # each group has its own tests (before WP-4.10: preflight_ 1, the others 0)
    test "$(cargo nextest list -p wtm-store -p wtm-fetch -E "test(${g%:*})" -T oneline | wc -l)" -ge "${g#*:}" || exit 1
  done
  cargo nextest run -p wtm-store -E 'test(/(^|::)enospc_sqlite_full_turns_read_only$/)'
  cargo nextest run -p wintomac-core -E 'test(/^services::storage::tests::/)'   # the purge categories, the report, the folder refusals, pause-while-playing (C9, K2-19)
  test "$(cargo nextest list -p wintomac-core -E 'test(/^services::storage::tests::sessions_changed_/)' -T oneline | wc -l)" -ge 5 || exit 1
  for t in store_nospace_on_small_volume store_external_library_folder; do
    test "$(cargo nextest list -p wtm-it --features wine-it -E "test(=$t)" -T oneline | wc -l)" -eq 1 || exit 1   # each case exists, so the OR filter below cannot pass on one
  done
  cargo xtask it -- -E 'test(=store_nospace_on_small_volume) | test(=store_external_library_folder)'   # a 2 GB APFS image via hdiutil create + attach -nobrowse (no Finder window)
  tmutil isexcluded "$WINTOMAC_HOME/artifacts" | grep -q Excluded
  ```

**After M4: removing the existing Linux-only code (2026-11-22, the user's choice "Plan now, remove code after M4 (Recommended)"). Not started; needs its own plan and review.** The list in this paragraph is Core's first reading, not the user's, and that plan's review settles it. Once M4's exits are closed, a separate change takes out the "Linux-only" label and filter, "Open in steamac", the Linux-only code in `wtm-linux` (the crate itself only if that plan moves the native-Steam hand-off out of it) and what exists only for them (among others `steam library --filter linux-only`, `handler=steamac`, the IPC handler and filter values, the FakeCore steamac handler, `catalog/steam.toml`'s `steamac_bundle_id`, the store's `linux-only` class, and WP-4.6's linux-only accept line); its CLI and IPC changes go through `docs/design/contract-changes.md`. The native-Steam hand-off ("Play in Steam", WP-4.6 task 2) lives in the same files (`docs/design/interfaces/wtm-steam.md`; `SteamacHandOff::native_steam` in `crates/wtm-linux`) and is not Linux-only code.

---

## M4.5: First usable release (before M5; the user, 2026-11-26)

- **Goal.** A person the user picks can download wintomac (renamed jmac, DECISIONS 2026-11-27) from GitHub Releases, open it past Gatekeeper, finish onboarding and play a game, using only the README and the app's own text. Sources:
  - the gap map, `$DEV/sitting/m4_5/day-2026-11-26/first-user-gap-map.md` (gaps G1-G40, each with evidence and a skeptic's verdict);
  - DECISIONS "Decided (2026-11-26)".
- **Exit criteria:**
  1. **The release zip.** `cargo xtask release`:
     - makes a zip that survives `/usr/bin/unzip` (`codesign --verify --deep --strict` passes afterwards);
     - holds no path under the builder's `$HOME`;
     - ships the licence and third-party notices;
     - stops early, with an install hint, when a build tool is missing.
  2. **No Terminal on the happy path.**
     - Rosetta is installed through macOS's own dialog, started from /welcome.
     - UI error and doctor text names a button or plain steps, never a CLI command or `wineserver -k`.
     - `wintomac` in Terminal is one Settings click away.
  3. **First run and library.**
     - No ~/Downloads access before the user asks for it.
     - The system check shows plain checks.
     - The D3DMetal step links to Apple's download page.
     - The empty library offers Add Game and Run Installer.
     - The game page offers Remove or Uninstall.
     - A Steamworks game whose session ended because Steam needed the user offers "Sign in to Steam".
  4. **No crash dialog.** Wine's "Do you wish to debug it?" dialog no longer appears for a crashing game: `fix/m4-aedebug-auto` is merged after its real-Wine checks and the user's word.
  5. **The README matches the app.** It has no stale statement and covers Install, First run (Open Anyway), Rosetta, Steam, D3DMetal, Updating, Uninstall, Troubleshooting and Reporting a bug.
  6. **A downloaded copy runs in the user's account.** Its quarantine is real (wintomac never adds it). Recorded: Gatekeeper's wording, Open Anyway, translocation with the note "Drag jmac to Applications" and the user's drag in Finder (0.4.0's own "Move to Applications" was measured not to end it and was removed, WP-4.5.8), onboarding on the production data root, and one game reaching a window.
  7. **Public, on the user's word.** The user has seen the privacy audit and chosen (DECISIONS 2026-11-27: a fresh public `dsgallups/jmac` with one squashed, scrubbed commit). Then, on the user's word, that repository exists and the first release is published there, and an anonymous download of it passes `shasum -a 256 -c SHA256SUMS`.
  8. **Renamed jmac.** What users see says jmac (DECISIONS 2026-11-27): the app, its menus and text, the README, the bundle id, the production data folder, the Terminal command `jmac`, the release zip and the update check's repository. The dev Keychain service and `wtm-keyhelper` are unchanged.
- **Work packages:**
  - **WP-4.5.1 UI: first run and library** (`wp/4.5-ui`). Owns app/src: routes, components, stores, the English strings it adds, and app tests. Closes G6, G10, G13, G14, G17 (in-app copy), G19, G31, G36, G37.
  - **WP-4.5.2 Core: no Terminal needed** (`wp/4.5-core`). Closes G5, G11, G12, G21, G32. It is a contract change (IPC) through `docs/design/contract-changes.md`, with a `CONTRACT_VERSION` bump and `bindings.ts` regenerated. Contents:
    - the Rosetta helper and its command;
    - the `$DATA/bin/wintomac-cli` link and its Settings item;
    - doctor and diagnostics actions;
    - user-facing text without CLI commands;
    - "could not check" instead of "latest" when the update check gets a 404;
    - a destination for bug reports.
  - **WP-4.5.3 Release pipeline** (`wp/4.5-release`). Owns xtask/src/release.rs, app/scripts/build-sidecars.mjs, app/src-tauri/build.rs, the release profile and path remapping, LICENSE, the notices generator and a release runbook (`docs/design/release-runbook.md`). Closes G23, G24, G25, G28, G29, G34, G38, G39.
  - **WP-4.5.4 Privacy audit** (Core, read-only). A list of personal data in tracked files and in history: locations and kinds, never the values. It also looks for Apple (GPTK, D3DMetal) or other non-redistributable files in history. This is the precondition of G1 and G30.
  - **WP-4.5.5 Docs truth pass** (Core, after 4.5.1-4.5.3 merge). The README and the stale internal docs. Closes G3, G4, G7, G9, G16, G17, G18, G20, G26, G27, G33, G40.
  - **WP-4.5.6 Crash-dialog fix** (Core). `fix/m4-aedebug-auto`'s real-Wine checks, then the user's word, then the merge. Closes G15.
  - **WP-4.5.7 Release candidate and the downloaded-copy run** (attended, in the user's own account). Steps:
    - `cargo xtask release`, on the user's word;
    - the final suite;
    - the zip served on loopback and downloaded in a browser, so its quarantine is real;
    - the steps recorded as in `docs/design/supervised/m3-release.md` (ATTENDED_QUEUE row 21).
    - **WP-4.5.8**, the translocation fallback, runs only if the moved copy stays translocated. It did (2026-11-29, macOS 27.2.1), so WP-4.5.8 became: jmac no longer moves, copies or relaunches itself; a translocated copy shows one note, "Drag jmac to Applications" ("Not Now", "Show in Finder"), and the user's own drag in Finder ends it (`fix/m45-finder-first`; contract-changes "M4.5: WP-4.5.8").
  - **WP-4.5.9 Publish** (the user's word only, and each push on its own word). Steps:
    - a public snapshot branch: one orphan commit of the scrubbed tree, authored with the user's GitHub noreply address;
    - `dsgallups/jmac` created public, and only that ref pushed to it by explicit refspec;
    - a tag and `gh release create` on `dsgallups/jmac`;
    - an anonymous download check;
    - row 43: the update notice, seen from a local copy built with a lower version (the old 0.1.0 build checks the private `dsgallups/wintomac`, so it cannot see the release).
  - **WP-4.5.10 Rename to jmac** (Core, after 4.5.1-4.5.3 merge; DECISIONS 2026-11-27). Display name, bundle id `io.github.dsgallups.jmac`, production data folder, the production Keychain service, shim and export bundle-id prefixes, `SHIPPED_LOCATION` and the bug-report URL (`dsgallups/jmac`), the multi-call name `jmac`, the Settings Terminal link, the release zip name, en.json and Info.plist text. Unchanged: crate names, `WINTOMAC_*` variables, `$DEV`, the dev Keychain service, `wtm-keyhelper`, frozen CLI output keys and old docs. Closes exit 8.
  - **WP-4.5.11 Public tree scrub** (Core; DECISIONS 2026-11-27). The spike result logs and captures (`spikes/*/results/`) leave the tracked tree for a git-ignored folder, kept on disk; every remaining form of the builder's account name (`/Users/<acct>`, `users[\\/]+<acct>` in any case, `-Users-<acct>-`, `USER=`) is replaced; a case-insensitive check over the tree returns 0. The private history is not rewritten.
- **Ownership.**
  - Two writers never touch the same files.
  - WP-4.5.2 owns the Rosetta helper's build hook and its signing lines (in build-sidecars.mjs and release.rs); WP-4.5.3 owns the rest of those files.
  - In the English strings file each package adds keys only in its own block. Core merges, and Core regenerates `bindings.ts` after the merges.
- **Not in M4.5:**
  - a fresh-account run (only if WP-4.5.7 leaves doubt, and then at another time);
  - a Tauri updater;
  - a Homebrew tap;
  - notarization (2027);
  - a built-in uninstall (WP-6.8);
  - a user-guide site and compatibility page (only for a public audience);
  - a watch on the pinned upstream URLs (G22, M6).

## M5: Export as standalone .app

- **Goal.** Export any library game as a Mac app:
  - **standalone** for DRM-free games, running with wintomac absent;
  - **linked** for Steamworks games, with a fresh plan from wintomac at each launch;
  - Game Mode on through the stub;
  - moved-bundle fixups, a login-relaunch guard and the licence guard.
- **Exit criteria (demo):**
  1. A standalone export of vkQuake and Red Eclipse 2 runs from `open`, with `$WINTOMAC_HOME` renamed away and no wintomac process running. Game Mode is on.
  2. Moving the `.app` triggers the fixup and it still runs.
  3. A linked export of Fallout Shelter (588430, confirmed Steamworks in M2) launches through the Steam prefix and survives a Steam-prefix runtime migration without a re-export.
  4. The login-relaunch guard is verified across a logout (attended).
  5. A Sikarugir standalone export carries the "this Mac only" notice and `Licenses/`.
  6. A stub built at the start of M5 still launches through the CLI at the end of M5 (the `launchspec_version` compatibility test), and updating the exported game in the library shows "Update export".

### WP-5.1 Export planner and layouts: Team Export · L · P2 (after 5.8 for the frozen plan)

- **Owns:** `crates/wtm-export/**`, `crates/wtm-launchspec/**`, `crates/wintomac-core/src/{api,services}/export.rs`, `crates/wintomac-cli/src/cmd/export.rs`, `crates/wtm-it/tests/export_*.rs`, `crates/wtm-store/migrations/0080_export.sql`.
- **Consumes:** `plan()` with `SessionKind::Export(mode)` (WP-5.8), `wtm-shim`, `IconImage` (from `wtm-pe` through the core), provenance, `PrefixManager`, `RuntimeProvider`, WP-3.6's vkQuake and LibreQuake archives (WP-3.6 accept line 1 installs them; WP-3.6's cases add the game only in their own cache root).
- **Tasks:**
  1. Mode resolution (§15.1).
  2. Standalone layout (§15.2) assembled in a sibling temp dir, ad-hoc signed, verified, renamed, `lsregister -f`, then the prepare boot. A target on another volume gets a space preflight for the full copy.
  3. The `Licenses/` folder from provenance.
  4. The licence guard and the "make shareable" path.
  5. Re-export with `RENAME_SWAP`; the stale-export check against the recorded `BuildFingerprint` and "Update export".
  6. Export state under `wintomac-exports/`.
  7. Archive each released stub under `tests/fixtures/stubs/<ver>/` for the compatibility harness (WP-3.8).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-export -p wtm-launchspec
  D="$DEV/it/wp-5.1/vkquake"; mkdir -p "$D" && cp -cR "$WINTOMAC_HOME"/artifacts/components/vkquake-1.37.0-*/. "$D"/ && cp -cR "$WINTOMAC_HOME"/artifacts/components/librequake-0.09-beta-lite-*/lite/id1 "$D"/ && chmod -R u+w "$D"   # no CLI command assembles a test game
  test "$(wintomac game add "$D/vkQuake.exe" --title vkQuake | grep -c '^title=vkQuake$')" -eq 1
  I=$(wintomac game list | sed -n 's/^game\[\([0-9]*\)\]\.title=vkQuake$/\1/p') && G=$(wintomac game list | sed -n "s/^game\[$I\]\.id=//p") && test -n "$G"   # the id is opaque (CCR-0.3-2)
  wintomac export "$G" --mode standalone --dest "$DEV/exports-out" && codesign --verify --strict "$DEV/exports-out/vkQuake.app"
  ```

### WP-5.2 The stub: Team Export · M · P1

- **Owns:** `crates/wintomac-stub/**`.
- **Consumes:** `wtm-launchspec`, ARCHITECTURE §15.6.
- **Tasks:**
  1. Parse `launch.toml`, with `launchspec_version` and `stub_reads`.
  2. The login-relaunch guard (uptime and parent checks; a `CFUserNotificationDisplayAlert` prompt).
  3. Standalone seeding, moved-bundle detection and the registry fixup.
  4. Linked `export-prepare`. If the CLI is missing, the alert says "wintomac is not installed"; it says "Open wintomac to repair this game" only when wintomac is present.
  5. The bounded identification wait, then `exec`, with the spawn fallback.
  6. Logs to `wintomac-exports/<id>/logs`, pruned to the last 10 runs and 50 MB.
  7. Exit 127 on errors.
  8. Size ≤ 400 KB. Its FFI stays in one `#[allow(unsafe_code)]` module (§3.2).
- **Accept:**
  ```sh
  cargo nextest run -p wintomac-stub
  cargo build --release -p wintomac-stub && test "$(stat -f %z target/release/wintomac-stub)" -le 409600
  ```

### WP-5.3 Trimmed `sik-deps` and relocation: Team Runtime · M · P1

- **Owns:** `crates/wtm-runtime/**`, `crates/wtm-prefix/**`, `catalog/runtimes.toml`, `crates/wtm-it/tests/{runtime,prefix}_*.rs`.
- **Consumes:** derived artifacts (§8.3), the runtime-path fixup.
- **Tasks:**
  1. Derive `sik-deps` from the verified Gcenx archive, with a per-file sha256 and MoltenVK 1.4.2. Include GStreamer core and the Media Foundation plugins; exclude `libgstvulkan` and GStreamer's bundled MoltenVK 1.2.9 (ARCHITECTURE §8.2, CCR-0R.2-1).
  2. Run the canary matrix on a runtime that uses `sik-deps` instead of the full Gcenx `lib/`.
  3. Relocation fixup for embedded runtimes.
- **Accept:**
  ```sh
  cargo xtask it -- -E 'test(runtime_sik_deps_canary_matrix) | test(prefix_relocated_runtime_fixup)'
  ```

### WP-5.4 Icon pipeline: Team Platform · S · P1

- **Owns:** `crates/wtm-shim/**`, `crates/wtm-sys/src/codesign.rs`.
- **Consumes:** `IconImage`. `wtm-pe` extracts it (WP-1.3a), and the core passes it in, because `wtm-shim` does not depend on `wtm-pe` (§3.2).
- **Tasks:** `IconImage` → Tahoe squircle → `.icns` (§15.3); library shims and exports share it; Steam-capsule fallback (also handed in as an `IconImage`).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-shim -E 'test(icon_)'     # golden .icns from a fixture PE
  ```

### WP-5.5 `export-prepare` and the CLI copy: Team Supervisor · S · P1

- **Owns:** `crates/wintomac-cli/src/cmd/export_prepare.rs`, `crates/wintomac-core/src/services/export_prepare.rs`, `crates/wtm-it/tests/launch_export_prepare_*.rs`.
- **Consumes:** the launch sequence steps 1–4, `wtm-launchspec`.
- **Tasks:**
  1. `export-prepare --game <id> --emit <spec>`: ensure Steam is ready, reconcile, plan, and write the exec spec. Takes the prefix `flock`, so it is safe while the app runs.
  2. Copy the CLI sidecar to `$DATA/bin/wintomac-cli` at app start.
- **Accept:**
  ```sh
  cargo xtask it -- -E 'test(launch_export_prepare_)'
  ```

### WP-5.6 Export sheet: Team UI · S · P1

- **Owns:** `app/**`.
- **Consumes:** `export_preview`, `export_create`.
- **Tasks:** `/export/[id]` (§16.2): mode with the default explained, game files toggle, warnings, size estimate, progress, Reveal.
- **Accept:**
  ```sh
  npm --prefix app test && npm --prefix app run check
  ```

### WP-5.7 M5 integration and attended logout check: Team Core · M · P2

- **Owns:** the composition root, `Cargo.toml`, `Cargo.lock`, `docs/design/supervised/m5-export.md`.
- **Consumes:** every M5 WP.
- **Tasks:**
  1. Merge into `int/m5` in the order 5.8 → 5.3 → 5.4 → 5.1 → 5.2 → 5.5 → 5.6.
  2. Run the exit demo.
  3. The attended logout and login with an export running fullscreen: the guard must show "Resume?" instead of relaunching straight into fullscreen.
- **Accept** (the first block is attended: the user quits the game):
  ```sh
  mv "$WINTOMAC_HOME" "$WINTOMAC_HOME.away"
  cargo xtask with-lock gui -- open -W "$DEV/exports-out/vkQuake.app"
  mv "$WINTOMAC_HOME.away" "$WINTOMAC_HOME"
  cargo xtask it --fullscreen -- -E 'test(export_game_mode_on)'      # A-lite
  cargo nextest run -p wtm-launchspec -E 'test(launchspec_compat_)'
  wintomac doctor --leaks
  ```

### WP-5.8 Export-kind planning: Team Graphics · S · P1

- **Owns:** `crates/wtm-plan/**`, `crates/wtm-it/tests/select_export_*.rs`.
- **Consumes:** `SessionKind::Export(ExportMode)`, provenance (`redistributable`), the licence policy of §10.4.
- **Tasks:**
  1. `plan()` for `Export(Standalone)` and `Export(Linked)`: drop non-redistributable artifacts for shareable exports, drop D3DMetal unless "this Mac only" is ticked, and freeze the chain.
  2. Snapshots for vkQuake, Red Eclipse 2 and 356670.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-plan -E 'test(export_)'      # D3DMetal dropped; shareable drops Sikarugir-only renderers
  ```

---

## M6: Hardening, updates and security

- **Goal.** Make wintomac survive time:
  - the chaos suite over every transaction;
  - migrations with rollback and a runtime update flow;
  - a remote signed catalog with channels;
  - a Steam client pin-bump flow with the boot canary;
  - TCC attribution, sleep/wake and disk-usage measurements;
  - a security review against §17, with signing-key management;
  - mirrors with sources where the licence allows;
  - uninstall, the post-update Keychain prompt, and Rosetta AOT eviction.
- **Exit criteria (demo):**
  1. Upgrading from M3-era data passes with fixtures.
  2. A failed migration rolls back automatically.
  3. A catalog update from a local "remote" file verifies its signature and switches `candidate` → `stable`. A blob signed by a key outside `trusted_keys` is rejected.
  4. A Steam client pin bump runs end to end (attended login check).
  5. Sleep/wake during an msync game does not hang it.
  6. The security checklist is signed off.
  7. T6 baselines hold.
  8. `wintomac uninstall --keep-exports` leaves no `io.github.dsgallups.wintomac.lib.*` in `lsregister -dump`, no Keychain item and no `$DATA`.
  9. The last attended step of the plan: device revocation in Steam Mobile stops the token, and one re-scan restores it.

### WP-6.1 Chaos, migrations and rollback: Team Store · M · P1

- **Owns:** `crates/wtm-store/**`, `crates/wtm-fetch/**`, `crates/wtm-it/tests/{store,chaos}_*.rs`, `docs/design/failpoints.md`.
- **Consumes:** the failpoints from M1; failpoints that the owning WPs add on request.
- **Tasks:**
  1. The failpoint registry `docs/design/failpoints.md`, with chaos tests for every multi-step operation.
     - Store and fetch failpoints are WP-6.1's own.
     - Clone and migrate are requested from WP-6.3, Steam provisioning and verify from WP-6.4, and export and uninstall from WP-6.8.
  2. Schema fixtures for every released version.
  3. `doctor --reindex`.
  4. **Carried from M1** (contract-changes "WP-1.10" item 14): the sessions journal (WP-1.5 item 8c) and the prefix rows of `0020_prefix.sql` (WP-1.2) in `state.sqlite` through typed `StateDb` methods, and the Steam records with WP-3.1 (WP-1.8a item 6).
- **Accept:**
  ```sh
  cargo nextest run -p wtm-it --features failpoints && wintomac doctor --reindex
  ```

### WP-6.2 Remote signed catalog and recipes: Team Compat · M · P1

- **Owns:** `crates/wtm-catalog/**`, `xtask/src/catalog.rs`, `crates/wintomac-core/src/{api,services}/catalog.rs`.
- **Consumes:** `CatalogSource`.
- **Tasks:**
  1. minisign signing and verification. The key is generated and held offline by the user, and agents never see it. Binaries carry a `trusted_keys` list, so a rotation is two releases (trust old + new, then drop old), and `docs/design/signing-keys.md` documents it.
  2. `stable` and `candidate` channels with `min_app_version`. A newer `min_app_version` triggers the update notice (ARCHITECTURE §24).
  3. The same mechanism for `recipes.json`.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-catalog -E 'test(signed_)'     # tampered blob rejected; lower rev rejected
  ```

### WP-6.3 Runtime update flow: Team Runtime · M · P1

- **Owns:** `crates/wtm-runtime/**`, `crates/wtm-prefix/**`, `crates/wtm-it/tests/{runtime,prefix}_*.rs`.
- **Consumes:** `MigratePrefix`.
- **Tasks:**
  1. "Update runtime" per game: snapshot → migrate → canary → commit or roll back.
  2. The `follow-lane` policy.
  3. Steam-prefix migration as a unit, and a prefix (game or Steam) still running on its bound runtime build after a catalog re-pin (WP-3.3 task 8's lookup finds it by role; WP-1.10 item 17). With Core for `library::routed_prefix` (contract-changes "M4: WP-4.7" §5, assigned by Core on 2026-11-10): a game with no prefix by role falls back to a `g-<slug>-*` prefix of its slug whose role names another game, planned on that prefix's bound runtime, so the second game of a shared slug keeps the shared prefix and its saves across a route change or a re-pin.
  4. Disk-usage measurement of diverging clones (R18).
  5. Clone and migrate failpoints for WP-6.1.
  6. **Template from another macOS user** (S01 unverified): a template whose metadata names a different user is rebuilt, never patched, and its prefixes still work.
- **Accept:**
  ```sh
  cargo xtask it -- -E 'test(prefix_migrate_rollback_on_failed_canary) | test(prefix_template_other_user_rebuilds)'
  ```

### WP-6.4 Steam client lifecycle hardening: Team Steam · M · P1

- **Owns:** `crates/wtm-steam/**`, `catalog/steam.toml`, `catalog/steam-client/**`, `crates/wtm-it/tests/steam_*.rs`.
- **Consumes:** the package server.
- **Tasks:**
  1. The pin-bump flow (upgrade; downgrade with the manifest removal).
  2. A local CI-only boot canary (`-cef-enable-debugging` on a throwaway, never-logged-in prefix only) with a `Page.captureScreenshot` of the login page.
  3. CM-refusal handling.
  4. Client crash restart with backoff.
  5. Provisioning and verify failpoints for WP-6.1.
  6. **Attended, last:** the user removes the device in Steam Mobile. Check that the token stops working and `needsReauth` fires, then the user re-scans once. This was moved here from M2 so that it never costs a scan mid-plan.
- **Accept:**
  ```sh
  wintomac steam client provision --scratch --pin 1791918634 --timeout 150 | grep -q '^client_state=login_required$'
  wintomac steam client provision --scratch --pin 1792618285 --timeout 150 | grep -q '^client_state=login_required$'   # upgrade in place
  wintomac steam client provision --scratch --pin 1791918634 --timeout 150 | grep -q '^client_state=login_required$'   # downgrade (manifest removal)
  wintomac steam client stop --scratch && wintomac doctor --leaks
  ```

### WP-6.5 Sleep/wake, TCC attribution and permissions: Team Supervisor · M · P1

- **Owns:** `crates/wtm-supervisor/**`, `crates/wtm-sys/src/{spawn,activity}.rs`, `crates/wtm-it/tests/{launch,native_feel}_*.rs`.
- **Consumes:** `TccAttribution`.
- **Tasks:**
  1. A wake handler that re-checks sessions; msync behaviour across sleep (attended `pmset sleepnow` with the user's OK).
  2. Measure `Disclaim` vs `Inherit` (microphone prompt naming, grant persistence across updates).
  3. A usage-string verification that a prompt appears instead of a silent deny.
  4. **Keychain after an update:** build two release versions, store a token with the first and read it with the second. Do it directly and through `wtm-keyhelper`, and record whether the helper removes the prompt. If it does, release builds switch `SecretStore` to the helper.
  5. **Rosetta AOT eviction** (R25): after a macOS point update, or after `/var/db/oah` ageing if observable, the post-update canary records `wineboot` time on the existing paths. A cold-path time triggers the re-warm.
- **Accept:** `docs/design/experiments/m6-permissions.md` records the results, and:
  ```sh
  cargo xtask it -- -E 'test(launch_wake_reconcile)'
  ```

### WP-6.6 Security review and mirrors: Team Quality · M · P1

- **Owns:** `docs/design/security-review.md`, `crates/wtm-diag/**`, `crates/wtm-it/tests/canary_*.rs`.
- **Consumes:** ARCHITECTURE §17.
- **Tasks:**
  1. Walk every row of §17 with a test or evidence:
     - CSP, plugins, `PathRef`, deep links;
     - package-server binding, redaction, archive pre-scan;
     - the Steam-prefix disclosure and its receipt check;
     - the key helper;
     - supply chain;
     - the signing key.
  2. Run `cargo deny` in strict mode and `cargo xtask audit`.
  3. Mirror layout for Gcenx 11.21 together with its source tarball (local only; nothing is pushed).
- **Accept:**
  ```sh
  cargo deny check && cargo xtask check && cargo xtask audit
  test "$(lsof -nP -iTCP -sTCP:LISTEN | grep -c wintomac)" -eq 0      # nothing listens when idle
  ```

### WP-6.7 M6 integration: Team Core · S · P2

- **Owns:** the composition root, `Cargo.toml`, `Cargo.lock`.
- **Consumes:** every M6 WP.
- **Tasks:** merge, then run all tiers T0–T6 and T3n; run the attended revocation step last.
- **Accept:** the M6 exit criteria.

### WP-6.8 Uninstall and export failpoints: Team Export · M · P1

- **Owns:** `crates/wintomac-core/src/{api,services}/uninstall.rs`, `crates/wintomac-cli/src/cmd/uninstall.rs`, `crates/wtm-export/**`, `crates/wtm-it/tests/export_*.rs`, `app/src/routes/settings/uninstall/**` (M6 has no UI WP).
- **Consumes:** ARCHITECTURE §8.5, §24.
- **Tasks:**
  1. `wintomac uninstall [--keep-games] [--keep-exports]`, `uninstall_preview`, and the one-screen Settings ▸ Uninstall flow.
  2. The manual-uninstall section of the README.
  3. Export and uninstall failpoints for WP-6.1.
- **Accept** (on a scratch root, whose Keychain service is root-specific, so the dev token is never touched; ARCHITECTURE §12.1):
  ```sh
  export WINTOMAC_HOME="$DEV/it/uninstall-$(date +%s)" && wintomac artifacts import-local "$DEV/downloads" && wintomac game add testapps/bin/hello64.exe
  wintomac uninstall --keep-exports --yes
  test "$(/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -dump | grep -c "$WINTOMAC_HOME/shims")" -eq 0
  test ! -e "$WINTOMAC_HOME"
  ```

---

## M7: Self-built CX lane from CrossOver sources (DECISIONS "later milestone")

- **Goal.** Build our own CrossOver-derived Wine from `crossover-sources-26.x`, giving clean LGPL provenance and our patches:
  - a self-contained build (no `sik-deps` hack), with GStreamer and SDL2 bundled;
  - a `GCMouse` raw-input patch;
  - `disableRelaunchOnLogin`.

  It is mirrored with its sources and becomes the shareable-export lane.
- **Exit criteria (demo):**
  1. The canary matrix matches Sikarugir's on the new lane.
  2. `mfplay` passes.
  3. A standalone export built on it is marked shareable and runs.
  4. Existing games migrate through `MigratePrefix` with no code changes outside `wtm-runtime`, `build/wine-cx/` and the catalog.

### WP-7.1 Wine build pipeline: Team WineBuild · L · P1

- **Owns:** `build/wine-cx/**`.
- **Consumes:** CrossOver's published sources (downloaded under `$DEV/downloads/crossover-sources/`, sha256-pinned).
- **Tasks:**
  1. A reproducible build script on this Mac (x86_64 under Rosetta).
  2. The patch queue.
  3. Bundled dylibs.
  4. Packaging as a catalog artifact with a source tarball, recipe and patches.
- **Accept:**
  ```sh
  build/wine-cx/build.sh --verify && shasum -a 256 build/wine-cx/out/*.tar.xz
  ```

### WP-7.2 Lane integration: Team Runtime · M · P2

- **Owns:** `crates/wtm-runtime/**`, `catalog/runtimes.toml`.
- **Consumes:** WP-7.1 artifacts, `WineFlavor::SelfBuilt`.
- **Tasks:** the provider, caps and quirks (mostly empty), a template, and the migration offer.
- **Accept:**
  ```sh
  wintomac canary --matrix --runtime runtime/wtm-cx-26.x
  ```

### WP-7.3 Shareable exports: Team Export · S · P2

- **Owns:** `crates/wtm-export/**`.
- **Consumes:** provenance (`redistributable = true`).
- **Tasks:** "make shareable" selects the self-built lane; `Licenses/` plus `SOURCES.md` point at our mirror.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-export -E 'test(shareable_)'
  ```

---

## M8: Linux-only games via libkrun (M-Linux)

**Out of scope since 2026-11-22 (the user; DECISIONS "Decided (2026-11-22)").** M8 and its work packages are not planned; the text below is kept as it was written.

- **Goal.** Run Linux-only Steam titles in a `wintomac-vm` helper:
  - libkrun `stable-1.19.x` with steamac's patch queue, TSO kernel and FEX;
  - Venus → MoltenVK/KosmicKrisp;
  - Valve's ARM64 SteamOS, downloaded only after the user accepts the EULA.
- **Gate.** M8 starts only after a go/no-go review at the end of M6. The review uses WP-8.0's findings: the login cost, the image size, and whether libkrun with steamac's patches still builds. "No-go" keeps v1's label and steamac hand-off, which already satisfies DECISIONS' "handled somehow".
- **Exit criteria (demo; attended: EULA acceptance, and any guest login, are the user's):**
  1. Aperture Desk Job's Linux depot runs through the VM, in a window under a game shim with Game Mode identity.
  2. Red Eclipse 2 (Linux) runs the same way.
  3. Logins: with token reuse, no login inside the guest. Otherwise one guest login, recorded as row (4) of the login budget.
  4. The guest image's disk use appears in `/storage`. A controller and audio work inside the VM.

### WP-8.0 Research: token reuse, image size and build feasibility: Team Linux · M · P1 (runs before the gate)

- **Out of scope since 2026-11-22 (the user).**
- **Owns:** `docs/design/experiments/m8-research.md`.
- **Tasks:**
  1. Can the Linux depot come from steamroom on the host (our token, no guest login), with only the Steam runtime plus a `steamclient` that accepts the host's session in the guest?
  2. The SteamOS ARM64 image size, and the cost of a minimal guest.
  3. Does libkrun `stable-1.19.x` with steamac's patch queue build on this Mac?
  4. Can the hypervisor entitlement be used ad hoc?
- **Accept:**
  ```sh
  grep -Eq '^token_reuse: (works|fails|unknown)' docs/design/experiments/m8-research.md
  grep -Eq '^recommendation: (go|no-go)' docs/design/experiments/m8-research.md
  ```

### WP-8.1 VM helper: Team Linux · L · P2 (after the "go")

- **Out of scope since 2026-11-22 (the user).**
- **Owns:** `crates/wintomac-vm/**`, `crates/wtm-linux/**`.
- **Consumes:** `LinuxRunner`, `LaunchModel::External`.
- **Tasks:**
  1. The libkrun build with steamac's patches, plus kernel source shipping for libkrunfw.
  2. The hypervisor-entitlement check under ad-hoc signing.
  3. Guest image download after the EULA, with a space preflight.
  4. Presenting into a `CAMetalLayer` window owned by a shim-style bundle, so Game Mode identifies it.
  5. Controller (virtio input from `GCController`) and audio (virtio-snd to CoreAudio) pass-through.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-linux && wintomac doctor --json | grep -q '"hypervisor_entitlement":true'
  ```

### WP-8.2 Linux depot installs: Team Steam · M · P2 (after the "go")

- **Out of scope since 2026-11-22 (the user).**
- **Owns:** `crates/wtm-steam/**`.
- **Consumes:** `SteamDownloader` with `Platform::Linux`.
- **Tasks:** Linux depots via steamroom or DepotDownloader `-os linux`, the token-reuse path if WP-8.0 found one, and the planner route to `KrunRunner`.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-steam -E 'test(linux_depot_)'
  ```

---

## M9: ARM64 + FEX lane (only after the 2027 Apple Developer Program decision)

- **Goal.** If the user joins the Apple Developer Program, add an arm64 Wine + FEX runtime signed with `com.apple.developer.cross-architecture-support`, plus arm64 renderers (KosmicKrisp with geometry shaders, DXMT arm64). If the user stays ad hoc, this milestone is skipped and the planner keeps filtering ARM64 lanes out.
- **Exit criteria (demo):** the canary matrix on the arm64 lane, including KosmicKrisp. A game migrates `FreshWithUserData` from Rosetta to arm64.

### WP-9.1 Signing identity and arm64 runtime: Team Arm64 · L · P1

- **Owns:** `crates/wtm-runtime/**`, `crates/wtm-sys/src/codesign.rs`, `catalog/runtimes.toml`.
- **Consumes:** `Translator::Fex`, `SigningIdentity::DeveloperId`, `requires_entitlement`.
- **Tasks:** a Developer ID identity in settings (certificate in the Keychain, added by the user); arm64 runtime pins; templates keyed by the new digest.
- **Accept:**
  ```sh
  wintomac canary --matrix --runtime runtime/wine-arm64-fex
  ```

### WP-9.2 Arm64 renderers and planner filters: Team Graphics · M · P2

- **Owns:** `catalog/{renderers,selection}.toml`, `crates/wtm-plan/**`.
- **Consumes:** `unix_arch` tags.
- **Tasks:** KosmicKrisp eligibility on arm64; D3DMetal drops out of arm64 chains; vkd3d/VKD3D-Proton arm64 for D3D12.
- **Accept:**
  ```sh
  cargo nextest run -p wtm-plan -E 'test(arm64_)'
  ```
