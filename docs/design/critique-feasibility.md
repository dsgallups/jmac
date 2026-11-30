# Feasibility critique of ARCHITECTURE and MILESTONES

- **Date:** 2026-11-01. **Role:** feasibility critic. **Inputs:** [ARCHITECTURE.md](../ARCHITECTURE.md), [MILESTONES.md](../MILESTONES.md), spikes [01](../spikes/01-runtime.md)–[05](../spikes/05-toolchain.md), [spikes/INVENTORY.md](../../spikes/INVENTORY.md), [DECISIONS.md](../DECISIONS.md) (re-read: Open = "None right now"), research [05](../research/05-compat-db-and-test-games.md) for the acceptance titles.
- **Questions attacked:**
  - Are the work packages really parallel, with disjoint files and contracts fixed in M0?
  - Are the contracts precise enough for independent teams?
  - Can the acceptance checks run on this Mac without the user (outside M2)?
  - Is risk front-loaded?
  - Does any design contradict a spike measurement?
  - Are the sizes realistic?
- **Checks I ran (read-only):**
  - Listed `$DEV/downloads` to see what `import-local` can adopt. Every onboarding archive is there, and so are the 1791918634 client packages.
  - Listed Sikarugir's `bin/` and `lib/wine/x86_64-unix/`. `lib/wine/x86_64-unix/wine` exists, so the catalog loader path is right.
  - Counted the Sikarugir rows in `spikes/graphics/results/v2/summary.tsv`: 33 rows, 5 of them fullscreen.
  - Looked for stale lock directories (none) and for leftover Wine processes (none).
  - Ran the brief's quoted-tilde `mkdir` once from `/tmp`. It cannot succeed.
  - Nothing was installed or downloaded, and no Wine was run.
- **Verdict:**
  - The architecture is sound and faithful to the spikes in almost every row of §2.
  - The plan is not yet executable as a set of independent parallel teams:
    - two blockers (the Wine safety envelope, and cross-team seams that are missing or contradict the enforced dependency graph);
    - nine majors (parallelism, calendar, risk timing, unattended runnability, the M2 title choice, the Keychain, T4, Steam pin validation, ownership gaps);
    - one minor (numeric gates and acceptance-command hygiene).
  - None needs a re-architecture. Each fix is a contract addition, an ownership edit or an acceptance edit.

## What holds up

- **The spike facts are carried over faithfully:**
  - Sikarugir's quirks as catalog data;
  - path-stable content-addressed runtimes (S01 Q2);
  - clone-not-boot (S01 Q6);
  - the four renderer install strategies (S01 Q4, S02 §14);
  - MoltenVK 1.4.2 everywhere (S02 §2);
  - D3D9 → wined3d-VK (S02 §9);
  - all GL → WineMetalGL (S02 §10);
  - DirectShim for the library and the exec stub for exports (S04 §1.4–1.5);
  - the package server on HTTP/1.1 + `steam.cfg` (S03 Q1).
- **The catalog layout matches the disk.** I checked `loader = lib/wine/x86_64-unix/wine` for Sikarugir on disk.
- **Each WP's acceptance block is mostly real shell, not prose.** The fake-Wine T1 tier and `FakeCore` are the right tools for parallel work.
- **The DMG/Finder popup is handled:** `bundle.targets = ["app"]`, and MILESTONES tells the user to just close the old window.

## Issues, most severe first

### 1. [blocker] The Wine safety envelope does not cover parallel worktrees

- **Evidence: the exclusion rules leave gaps.**
  - "One Wine prefix at a time" is a nextest test group (`max-threads = 1`, §19). That holds only inside one `nextest` process. Nine M1 worktrees run nine processes.
  - `$DEV/wine.lock` is taken only "for any windowed Wine GUI run".
  - Several acceptance commands start wineservers outside `cargo xtask it`, with no lock:
    - `import-local` (step 8 runs `BuildTemplate`: `wineboot` + 5 canaries);
    - `template build`;
    - shim pre-warm;
    - `wintomac run`;
    - `steam client provision --timeout 150`, which shows a CEF login window.
  - Every `wineboot` starts the prefix's `explorer.exe`/`services.exe`, which are WindowServer clients (BackgroundOnly LaunchServices registrations, S04 §1.3).
- **Evidence: the freeze happened under exactly these conditions.** The only freeze on this Mac happened with Wine processes from at least three spikes alive, including a `wineboot` (S02 §0, S03 "crashed attempt").
- **Evidence: the lock primitives can hang.**
  - The workflow brief that every team receives writes the GUI lock as `mkdir "~/Library/…/gui.lock"`. A quoted `~` never expands, so `mkdir` fails every time (I ran it: `mkdir: ~/Library/Application Support/wintomac-dev: No such file or directory`), and `until … sleep 5` spins forever. MILESTONES has the correct `$DEV` form, so the brief contradicts the plan.
  - The `mkdir` locks also survive a crash or forced reboot (one happened today) and have no owner or staleness check. A holder that dies leaves every later fullscreen run waiting forever, which contradicts "a hang is a failure" (§1.5).
- **Fix:**
  - Add one global dev Wine lock as an `flock` on `$DEV/wine.lock`, so it is released when its process dies. Record pid, worktree, command and `kern.boottime` in it, and fail after a bounded wait.
  - Hold it for the whole lifetime of any wineserver a dev or test command starts in any worktree: `xtask it` per case, and the CLI whenever `WINTOMAC_HOME` is under `$DEV` (template build, run, provision, import-local step 8). Release it only after `doctor --leaks` passes.
  - Do the same for `gui.lock`.
  - Fix the brief to use `$HOME`.

### 2. [blocker] Cross-team seams are missing, or contradict the enforced dependency graph

- **No trait for long-lived processes.**
  - `wtm-steam` may not depend on `wtm-supervisor` (§3.2). But `SteamClientHost` must start and keep `steam.exe` running inside the Steam prefix, and §7.2 says only the PrefixHost may spawn into a prefix.
  - The only model traits are `WineExec::run_tool(…, deadline)`, which is bounded, and `LaunchModelDriver::start(&LaunchPlan, …)`, which needs a plan from `wtm-plan`, a crate `wtm-steam` cannot use.
  - The supervisor calls `SteamClientHost::ensure_ready()` (§7.4 step 4), so the dependency is circular unless a model trait for "spawn a long-lived process into prefix X" exists. WP-1.5 and WP-1.8 will each invent one.
- **The dependency graph forbids what the WPs consume.**
  - WP-1.5 consumes `wtm-shim`, but §3.2 gives `wtm-supervisor → model, prefix, runtime, store, sys`.
  - WP-5.4 builds icons in `wtm-shim` from `wtm-pe` extraction, but `wtm-shim → model, runtime, sys`.
  - `cargo xtask check` enforces this graph, so both WPs fail their gate as written. Nobody owns "ensure and pre-warm the shim before plan/spawn".
- **The cross-team types are only named.** These are exactly the interfaces independent teams code against: `PlanInputs`, `PrefixOp`, `InstalledRuntime`, `ResolvedRequirements`, `WineTool`, `PrefixHandle`, `ToolOutput`, `SessionIo`, `StartedProcess`, `SteamNeeds`, `Deadlines`.
- **Internal inconsistency.** §15.4 re-plans "for session kind `Export`", but `SessionKind` is `Game | SteamClient | Tool | Canary`.
- **Fix:**
  - Add to `wtm-model` a `PrefixProcesses` trait (`spawn(ProcessSpec) -> StartedProcess`, `run_tool`, `reg_import`), implemented by the supervisor and consumed by Steam and Prefix.
  - Make the core `sessions` service the single place that composes shim + plan + supervisor.
  - Pass icons as a model `IconImage`.
  - Correct the §3.2 allow-list.
  - Write full Rust definitions of the types above, with `SessionKind::Export`, and a contract-suite test for each, before M0 exits.

### 3. [major] "Exclusive paths" are not disjoint, and the IPC DTOs sit outside contract control

- **Generated bindings.**
  - `cargo xtask check` (every WP's gate) includes the bindings snapshot.
  - `app/src/lib/bindings.ts` and `app/src-tauri/src/commands/*` belong to UI (`app/**`).
  - The DTOs in `wintomac-core/src/api/<domain>.rs` belong to the domain WPs and are not routed through Core.
  - So a backend WP that touches a DTO breaks its own gate, and cannot fix it without editing UI files. The IPC contract that M0 "freezes" can drift without review.
- **Shared roots with no owner, or with the wrong owner:**
  - `wtm-sys/src/lib.rs` and `wtm-sys/Cargo.toml` belong to WP-1.4, while WP-1.8 owns `keychain.rs`, which needs `mod keychain;` and Security-framework dependencies.
  - `wintomac-core/src/{api,services}/mod.rs`, and `wintomac-cli/src/cmd/mod.rs` with the clap root. New flags appear later: `--scratch --pin`, `--filter linux-only`, `install-from`, `bench compare`.
  - `xtask/src/main.rs`: `protondb` arrives in M4 and `catalog` in M6.
  - `wtm-it/Cargo.toml` and `wtm-it/src/**` belong to WP-1.7, but every `wtm-it/tests/<domain>_*` needs them.
- **Split logic in M4.** WP-4.2's Retina, LogPixels, modifier and frame-cap mapping is env and prefix-op assembly in `wtm-plan` (§11.3, §9.2), which WP-4.1 owns.
- **Fix:**
  - M0 pre-declares every module, subcommand, flag and xtask command as a stub.
  - Treat `bindings.ts` as generated: either Core regenerates it at integration and per-WP `xtask check` skips the diff, or the WP that changes `api/` regenerates it.
  - Route DTO changes through `contract-changes.md` with a `CONTRACT_VERSION` bump.
  - Split `wtm-plan/src/env/native_feel.rs` out for Supervisor in M4, or move WP-4.2 task 1 into WP-4.1.

### 4. [major] "P1" labels hide a serial critical path, and the calendar and M0 sizes do not add up

- **M0.**
  - One team owns five WPs (L + L + M + M + M), and 0.3, 0.4 and 0.5 consume 0.2's types. That is serial work, about 3–4 weeks, against "1–2 weeks".
- **M1.** Most acceptance blocks cannot pass in their own worktree:
  - WP-1.2 needs WP-1.1's `import-local` to have a runtime to build a template from.
  - WP-1.5's `run --exe crashtest.exe` needs 1.1 + 1.2 + 1.3 + 1.4.
  - WP-1.8's `provision` needs 1.1 + 1.2 + a long-lived spawn (issue 2).
  - WP-1.7 needs everything.
- **The real chain** is 1.1 → 1.2 → 1.4 → 1.5 → {1.7, 1.8} → 1.10. With L ≈ 1–2 weeks, that is about 5–7 weeks, against M1's "2–3 weeks".
- **The WP sizes are optimistic.** WP-1.3 covers the scanner, renderers, planner, every §10.2 snapshot and the D3DMetal importer. WP-1.8 covers auth, Keychain, package server, client host, two library paths and two downloaders. Both are larger than "L".
- **Fix:**
  - Re-label honestly (P2 with named predecessors).
  - Give `wtm-testkit` a `DevArtifacts` provider that points at the already-extracted, sha-verified `$DEV/runtimes|renderers` trees, plus a minimal template path, so each WP's acceptance runs in its own worktree.
  - Recompute the calendar from the chain.

### 5. [major] Risk is front-loaded in milestone order but not in calendar time

- **Evidence: the riskiest checks wait for product plumbing.**
  - R1 (DirectShim on Sikarugir's loader; verified on dappermint only), R13, R7 (`mfplay`), D3D8, `wineboot -u` over symlinks and the fresh-install Steam pin all wait for product code. That is about week 4–7 under issue 4.
  - The M2 attended risks (R2–R6) wait for "M1 merged".
- **Evidence: the spike tooling could answer them now.**
  - `spikes/native-feel/tools/fs-m2.sh`;
  - `spikes/steam/sik.sh`;
  - the ready never-logged-in prefix `$DEV/prefixes/steam-sik`;
  - the S03 Q5 checklist.
  - Ten teams are idle during M0, and these checks would take days.
- **Why it matters.** If R1 fails, the library launch model, the supervisor's spawn path and T5 all change after weeks of work.
- **Fix:**
  - Run an "M0-R" week in parallel with M0, using the spike scripts:
    - R1 on Sikarugir with its `DYLD_*` env, under the GUI lock;
    - `mfplay` and `d3d8tri` (Quality builds the two test apps);
    - `wineboot -u`;
    - the Steam pin with a non-live build (issue 10).
  - Offer the user the supervised sitting (Steam login, GPTK import) on spike tooling now.
  - Later, re-run every check through the product CLI as regression.

### 6. [major] Fullscreen, activation and Game Mode gates cannot run unattended as specified

- **There is no frontmost app to activate from.**
  - Activation is designed as `NSApp.yieldActivation` from a frontmost wintomac (§7.4 step 8).
  - But R1, R13, T4, T5, M1 exit 4, `native_feel_*`, `export_game_mode_on` and M4 exit 3 run from a CLI or nextest process that an agent spawns while the user's own app is frontmost. That process has no NSApplication to yield from.
  - macOS 26 refused activation while the user typed elsewhere (S04 §1.3). Game Mode then stays "paused" (S04 §1.1).
- **The screen state cannot be controlled unattended.**
  - Perf cases refuse a locked screen. When the user is away the screen locks, so the cases skip.
  - When the user is present, fullscreen windows take over their screen. The GUI lock coordinates agents, not the user.
  - M4 exit 2 ("bench passes unattended") contradicts "refuses locked screens".
- **Fix:**
  - Classify T3f, T4, T5 and the bench as attended-lite, run in a window the user approves.
  - Unattended R1 passes on "Identified + FullScreenGrant to the shim pid" (`paused` is acceptable).
  - Test R13 with a tiny frontmost AppKit host from `wtm-testkit`, launched with `open`, that yields activation.
  - Record the focus state in each result.

### 7. [major] The M2 supervised session uses a weak Steamworks title and a self-defeating order

- **356670 is a poor primary title.**
  - Spooky's Jump Scare Mansion is **D3D8, GameMaker 8, 32-bit** (research 05 row 2). D3D8 on wined3d-VK is [I], checked only on a triangle in M1.
  - GameMaker titles may start windowed, so WP-2.3's `game_mode=on` grep can fail for reasons unrelated to the risk.
  - Nobody has verified that it calls `steam_api` at all. If it is DRM-free, §12.2 step 8 routes it to its own prefix, and WP-2.3 tests no Steamworks path.
- **The order works against the exit criteria.**
  - WP-2.2 task 5 revokes the device, which kills the token right before exit criterion 3 ("stays signed in") and M3's unattended library work. Recovering costs an extra QR scan.
  - The private-profile check makes the user change account settings.
- **Fix:**
  - Pick the Steamworks title from the pre-download scan (`steam_api*` in the manifest-only file list). Fallout Shelter 588430 (Unity, D3D11 → DXMT, the measured path) should be primary; keep 356670 as a D3D8 smoke test.
  - Make revocation the last step, followed by a re-scan, or move it to M6.
  - Make the privacy toggle optional and user-performed.
  - Check Red Eclipse 2's `oslist`: if it lists `macos`, M3 criterion 2 needs a Windows override.

### 8. [major] Keychain prompts will block unattended Steam work after M2

- **Evidence.**
  - Ad-hoc builds change their cdhash on every rebuild and in every worktree. The refresh token's Keychain ACL trusts the binary that created it.
  - §12.1 itself expects prompts after updates. In development, "update" means every `cargo build`.
  - So the token-using checks (WP-3.1 `steam library --refresh` and `steam install`, WP-4.6, WP-6.4) will raise "wintomac wants to use your confidential information". Only the user can answer, and "Always Allow" needs their login password.
- **Fix:**
  - Add a dev-only `SecretStore` backend: a 0600 file under `$DEV/home/secrets/`, selected only when `WINTOMAC_HOME` is under `$DEV` and compiled out of release builds, with a test that proves the release build cannot select it.
  - Or create the dev item once, with the user's consent, for a stable dev wrapper path.
  - Record the change in `contract-changes.md`.

### 9. [major] The T4 gate contradicts the only Wine fullscreen Game Mode measurement

- **Evidence.**
  - In `fs-m2-LoaderMain` (S04 §3.2–3.3), HUD p99 was **25.00 ms** (3 refreshes at 120 Hz), because the 312 ms engage hitch fell inside a 300-frame run.
  - The harness caps runs at ≤ 300 frames (§19).
  - T5 accepts a ≤ 350 ms hitch, while T4 requires p99 ≤ 2 refreshes.
  - As written, T4 fails on today's data.
- **Fix:**
  - Measure T4 over steady state: frames after `game_mode=on` + 1 s.
  - Allow ≥ 600 frames for T4 cases under the GUI lock.
  - Keep the hitch under T5 only.

### 10. [major] M3, M5 and M6 need changes to crates nobody owns in those milestones, and the CLI output contract is unwritten

- **M3 needs `wtm-plan` work with no owner.**
  - It needs Steam-prefix lane routing (§10.3 rule 1), DOS-path `program` for Scoped prefixes (§9.4), `SteamNeeds`, and per-launch registry deltas as `PrefixOp`s.
  - Its acceptance parses `game explain` output: WP-3.1 `prefix=g-`, WP-3.3 `prefix=`, WP-3.4 `layer=recipe`.
  - Graphics has no M3 WP, so `wtm-plan` and `cmd/game.rs` are unowned.
- **M5.** It needs the planner's Export kind.
- **M6.** WP-6.1 must add failpoints to clone, migrate, export and Steam provisioning, but owns only store and fetch.
- **Undefined output keys.** Acceptance greps use `chain[0]=`, `outcome=`, `client_state=`, `app_<id>=installed`, `game_mode=` in `outcome.json` and `"staging_leftovers":0`. None of them is defined in §16.5.
- **Fix:**
  - Add a small Graphics WP to M3, and assign Export-kind planning in M5.
  - Let WP-6.1 file failpoint requests with the owning WPs.
  - Freeze a `key=value` and `--json` schema per command in M0 (`docs/design/interfaces/cli.md`), with a snapshot test.

### 11. [minor] The Steam-pin acceptance can pass falsely, and the fresh-install path is labelled measured

- **Evidence.**
  - The catalog pin 1792618285 is today's live build. When the override fails, the bootstrapper silently falls back to `client-update.steamstatic.com` (S03 r4). So `provision → login_required` passes whether or not pinning works.
  - The spike verified `-overridepackageurl` only on an already-bootstrapped install (r6).
  - Which host stage 1 uses on a fresh `SteamSetup /S` install was not tested (S03 pinning recipe, step 2). §2 and §12.2 step 9 still present the path as [M].
- **Fix:**
  - Accept WP-1.8 with the non-live pin 1791918634, whose packages are already in `$DEV/downloads/steam-client-pinned/`.
  - Assert that `steamui_login.txt` reports `Client version: 1791918634`, and that `bootstrap_log.txt` shows `source = '-overridepackageurl'` and no `steam_client_win64` fetch from `client-update.steamstatic.com`.
  - Label the fresh-install override [I].

### 12. [minor] Several numeric gates contradict the measurements, and some acceptance lines cannot fail correctly

- **Template ≤ 25 s cold (WP-1.2).**
  - S01 measured a 15.4–17.0 s cold Sikarugir `wineboot`, plus ~4 s settle.
  - That is before §9.1's five canaries, and before the AOT cost of renderers at new content-addressed paths.
  - Expect 30–45 s. Also, "cold" happens once per path, so it cannot be re-measured.
- **`.app` ≤ 15 MB (WP-1.9).**
  - S05's 4.78 MiB build had only tokio and specta.
  - By M1, the app and the bundled `wintomac-cli` sidecar each link the whole core: reqwest, rusqlite, goblin, steamroom-client/prost, steam-vent protobufs, objc2, liblzma.
  - That is two copies, likely over 15 MB [I]. Measure at M1, or ship the CLI as an alternate entry of one binary.
- **"Matches expectations over ≥ 100 Sikarugir cases" (M1 exit 3).**
  - `summary.tsv` has 33 Sikarugir rows, 5 of them fullscreen.
  - Several are configurations the planner never produces: no `VK_DRIVER_FILES`, Apple GL core, wined3d D3D11, the probe and debug variants.
  - There are no Sikarugir D3D12-x86 or D3D8 rows. Define the case-to-plan mapping, and mark unmeasured rows "new".
- **Exit codes.**
  - `grep -c` exits 1 when the count is 0, so the good case fails: WP-2.4 `hdiutil info | grep -c …`, WP-6.6 `lsof … | grep -c wintomac`.
  - `artifacts list | grep -c installed  # ≥ 8` and `crashtest … # classified ≤ 4 s` only print, so they cannot fail. T1–T3, T7 and T8 are comments, not assertions.
