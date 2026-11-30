**DRAFT by Core, 2026-11-20, written while the user was away; not approved.**
**M4 is not closed** (`int/m4` at 62bef5b; `main` at 1b417df = M3). **`docs/MILESTONES.md` stays the authority**; where this draft differs from it, MILESTONES wins until the user decides otherwise.
**Stale since 2026-11-26 (note of WP-4.5.5, gap map G27):** M4 is closed and merged into `main` (e2f3b0e). M4.5, a first usable release, comes before M5 (DECISIONS 2026-11-26; MILESTONES "M4.5"), and what users see is renamed jmac (DECISIONS 2026-11-27), which renames the export bundle-id prefix and the exports' state folder (WP-4.5.10). The crash prompt of finding 79 is fixed (WP-4.5.6). The plan below still reads as of 62bef5b: refresh it against `main` after M4.5 merges, before M5's Wave 0.

# M5 kickoff plan (draft): export as a standalone .app

Planned read-only on `int/m4` from MILESTONES M5 (`docs/MILESTONES.md:1390-1518`), ARCHITECTURE §15 (`docs/ARCHITECTURE.md:1400-1470`), DECISIONS, the M4 kickoff (`docs/design/m4/kickoff.md`, whose sections this mirrors) and four night notes kept outside the repo (`$DEV/sitting/m4/night-2026-11-19/m5/notes-{spec,code,m4,platform}.md`, cited S, C, N4, P). The first draft was then checked by three reviews in the same folder (`review-feasibility.md`, `review-rules.md`, `review-completeness.md`, cited RF, RR, RC); every change they asked for is applied (see "Review notes" at the end). No build, no Wine, nothing run.
Refs: M = docs/MILESTONES.md, A = docs/ARCHITECTURE.md, D = docs/DECISIONS.md, CL = CLAUDE.md, NS = docs/design/supervised/m4-next-steps.md, SIT = docs/design/supervised/m4-sitting.md, all in the int-m4 tree. **"Unconfirmed"** = not checked against a file by this pass or a review. Line numbers are as of 62bef5b.
**Tags** (as in M4): **[overnight]** unattended; **[wine-q]** real Wine, serial queue only; **[A-lite]** / **[attended]** an ATTENDED_QUEUE row; **[approval]** needs a user answer first.

---

## 0. What M5 delivers, and where it starts

**Goal** (M:1392-1396): export any library game as a Mac app: standalone for DRM-free games (runs with wintomac absent); linked for Steamworks games (fresh plan from wintomac at each launch); Game Mode on through the stub; moved-bundle fixups, a login-relaunch guard and the licence guard. Matches D:26 (standalone/linked, per-export override).

**Exit criteria, verbatim (M:1397-1403):**
1. A standalone export of vkQuake and Red Eclipse 2 runs from `open`, with `$WINTOMAC_HOME` renamed away and no wintomac process running. Game Mode is on.
2. Moving the `.app` triggers the fixup and it still runs.
3. A linked export of Fallout Shelter (588430, confirmed Steamworks in M2) launches through the Steam prefix and survives a Steam-prefix runtime migration without a re-export.
4. The login-relaunch guard is verified across a logout (attended).
5. A Sikarugir standalone export carries the "this Mac only" notice and `Licenses/`.
6. A stub built at the start of M5 still launches through the CLI at the end of M5 (the `launchspec_version` compatibility test), and updating the exported game in the library shows "Update export".

**Exit acceptance as written (WP-5.7, M:1498-1506; "the first block is attended: the user quits the game"):**
```sh
mv "$WINTOMAC_HOME" "$WINTOMAC_HOME.away"
cargo xtask with-lock gui -- open -W "$DEV/exports-out/vkQuake.app"
mv "$WINTOMAC_HOME.away" "$WINTOMAC_HOME"
cargo xtask it --fullscreen -- -E 'test(export_game_mode_on)'      # A-lite
cargo nextest run -p wtm-launchspec -E 'test(launchspec_compat_)'
wintomac doctor --leaks
```
Per-WP accept lines are at M:1417-1424 (5.1), 1439-1443 (5.2), 1453-1456 (5.3), 1463-1466 (5.4), 1475-1478 (5.5), 1485-1488 (5.6), 1515-1518 (5.8) (line ranges checked by RF); they are used by reference, not reworded.

**Gaps in that block (RF 5, RC 2, RC 14):**
- It covers exit 1 for vkQuake only. No command exists for Red Eclipse 2, exits 2, 3, 4, 5 or "Update export".
- `test(launchspec_compat_)` already matches 9 tests today (6 `#[test]` + 3 proptests, `wtm-launchspec/tests/launchspec_compat.rs:177-368`). They compile archived **reader sources** (`tests/fixtures/stubs/0.1.0/`, WP-3.8's seed) against the current writer; no built stub is launched, and the stub is `fn main() {}` today. So the exit-6 line passes before M5 starts and is not yet an acceptance path for "a stub built at the start of M5" (U5).
- "Game Mode is on" during the `open -W` run has no record: `export_game_mode_on` runs under the IT harness, not with `$WINTOMAC_HOME` away. "No wintomac process running" has no check either.
- `with-lock gui` alone around `open -W` starts a wineserver without the wine lock (hard rule 5; RR 7).
Wave 0 proposes the missing commands (W0-9); this draft does not invent them.

**Where it starts.** `int/m4` 62bef5b. M4's exit table (`docs/design/supervised/m4-morning-2026-11-20.md` §3): exits 4, 6, 7, 8 open; 1 machine-met with the user's eyes owed; 2 met on record but contested; M4 decisions 14-25 owed (SIT "Decisions the user owes"; 2026-11-22: 14-22, 23 (b), 25 (b), 28 and 30-32 answered (16 (a) excepted), 23 (a) and 16 (a) still open) (2026-11-22: M4 exit 1 is met, by Core's judgement on the user's own run of row 48; exits 4, 6, 7, 8 stay open and 2 stays contested (2026-11-22, about 18:10: exit 6 is now met too, by Core's judgement on the user's look at the "Needs <launcher>" tiles; 4, 7 and 8 stay open); `docs/design/supervised/m4-next-steps.md` part 1). Attended queue ends at row 74 (`docs/ATTENDED_QUEUE.md`, checked by RF). Data volume 152 GiB free of 926 (83 % used, `df` at 07:05 on the first pass); worktree `target/` sizes not measured. Which `fix/m4-*` branches are merged was not checked.

## 1. What exists today and what is missing (C, corrected by RF; sizes from `wc -l`, nothing built)

| WP | Exists on int/m4 | Missing | Size (Core's estimate, unconfirmed) |
|---|---|---|---|
| 5.8 export planning | `wtm-plan` rejects user-imported/experimental renderers for `Export(_)` (chain.rs:517-531), drops non-Stable Vulkan drivers (chain.rs:614), maps Export to `LaunchServicesStub`/`SpawnEmbedded` (program.rs:209-211); 3 related tests, none named `export_*` | licence filter on `Provenance::shareable()` (unused outside wtm-model), a runtime-level licence filter (route.rs ignores kind), the two export inputs in `PlanInputs` (model plan.rs:325-357 has neither; W0-1), "freeze the chain" (no such concept), snapshots for vkQuake / Red Eclipse 2 / 356670, Steam gates for Export (steam.rs:101,131 return None for non-`Game`) | S as written; S-M once the Steam gate and the inputs land |
| 5.1 planner + layouts | DTOs in core `api/export.rs` (113 lines, incl. `ExportRequest.d3dmetal_this_mac` :24, `ExportWarning::ThisMacOnly` :65, `ExportView.stale` :91); four `stub!()` fns in `services/export.rs` (36); CLI `cmd/export.rs` (29) prints frozen keys but hard-codes the D3DMetal flag false (:16); `Paths::exports_state()` (wtm-store paths.rs:315-327, tested :388; A:543-544); `wtm-export` Cargo deps set | all of `wtm-export` (lib.rs: 1 code line), `0080_export.sql` (migrations go 0070 → 0090), `wtm-it/tests/export_*.rs`, `$DATA`→`${BUNDLE}` path rewriting in exec specs, artifact→bundle-subpath map, the launch.toml fields 5.2 needs (W0-10) | L, the largest; nothing to port |
| 5.2 stub | crate skeleton, one `#[allow(unsafe_code)]` ffi module, `fn main() {}`; `wtm-launchspec` reader side (reader.rs:45-358) | login guard, `CFUserNotificationDisplayAlert` FFI, seeding/move fixup, export-prepare call, notify wait + exec/spawn, logs, exit 127, size gate, R14 race measurement | M; std-only and new |
| 5.3 sik-deps + relocation | `wtm-prefix/src/migrate.rs` (302 lines, not read); runtimes.toml has Sikarugir using Gcenx `lib/` via absolute paths (61-68); MoltenVK 1.4.2 already pinned (renderers.toml:62-66) | everything in the WP (not surveyed in depth) | M (unconfirmed) |
| 5.4 icon pipeline + codesign | `wtm-shim/src/icns.rs` encoder + placeholder, `wtm-pe/src/icon.rs` (426, real); two tests already match `test(icon_)` (icns.rs:224, wtm-shim tests.rs:634), so its accept filter passes today; also owns `crates/wtm-sys/src/codesign.rs` (M:1460) | squircle composite, Steam-capsule fallback, golden `icon_*` tests, a gate that fails today (W0-9) | S |
| 5.5 export-prepare | `services/export_prepare.rs` (17) stub, CLI prints keys; writer side `emit` (writer.rs:146); `Paths::bin()` (paths.rs:262) | the service, the sidecar copy (owner open: it needs `app/src-tauri` code, which WP-5.6 owns, M:1470/1482; U10), `launch_export_prepare_*` IT (fake Steam or signed-in? open, RF 12) | S |
| 5.6 export sheet | DTOs exist; bindings present (`bindings.ts:119-126`: `exportPreview/Create/sList/Repair`); `wintomac://repair-export/` parsed (src-tauri events.rs:2,26) | `/export/[id]` page | S (app/ not surveyed) |
| 5.7 integration | `launchspec_compat.rs` (9 matching tests, above), `xtask release --archive-stub` (xtask/src/release.rs:22; archives reader sources, not binaries) | runbook `m5-export.md`, exit commands for exits 1 (RE2), 2-6 | M + sittings |

C estimated "about 40 %" of M5 as real (mostly `wtm-launchspec`, `wtm-shim`, model types `SessionKind::Export`, `ExportRequest` job.rs:218, `PrefixRole::Export`, `BuildFingerprint` game.rs:118); that figure is C's estimate, unconfirmed.

## 2. Preconditions (Wave −1: close M4) and what may start early

**Must be true before M5 code merges** (N4 §3; policy unconfirmed for M5, it is M4's own pattern):
- M4 exits decided by the user: each open exit passes or is recorded as a gap the user accepts (U14), and the M4 decisions that gate M5 (24, 25, 23, 18 at least) answered. (2026-11-22: 25 (b), 23 (b) and 18 answered; 23 (a) still the user's; 24 and 25 (a) merged on 2026-11-21.)
- WP-4.9 accept on the final `int/m4`, then `int/m4` → `main` only on the user's go [attended][approval].
- **Schema:** M5 adds one migration, `0080_export.sql` (WP-5.1). An M4 build tolerates one unknown migration (`wtm-store/src/db.rs:120` refuses only `unknown.len() > 1`; `compat_rows.rs:336-339`), so 0080 alone does not lock M4 builds out; the risk returns if M5 adds a second migration, so M5 keeps to one file or says why not. Whether 0080 applies cleanly on a root already at 0090 is unconfirmed (M:1146 says a fresh root applies it first and it must not reference a 0100/0110 table). Ordering rule kept: no M5 build opens `$DEV/home` until M4's signed-in rows are done.
- **Finding 32** (`doctor --leaks` migrates every root it opens, NS:150; seen overnight on seven `$DEV/it` roots): until `doctor` opens roots read-only, M5 builds run `doctor --leaks` only with `WINTOMAC_HOME` set to an M5 scratch root (owner proposed: Core, `services/diag.rs`).
- Held UI branches (M4 decisions 24, 25(a)) merged or dropped, because WP-5.6 owns `app/**` (N4 §2).

**May start before M4 closes, touching no M4 file** (read-only or paper; no Wine queue, no `$DEV/home`, no download):
- Wave 0R reading: E5 (`migrate.rs`, GC pinning), E6 (migration target, paper), E7 (RE2 records), quarantine facts from `docs/research/06` and A:1868-1873 **only, with no xattr writes** (RR 12).
- Drafting `m5-contracts.md` and `wp/5.0-contracts` on a branch cut from `int/m4`, unmerged until M4's last code merge (U13).
- WP-5.2 on unit tests only (`crates/wintomac-stub/**` is untouched by M4; std-only).
- **Not early:** `app/**`, `wtm-shim` (M4 finding 27 open), anything on the Wine queue (incl. the stub exec/Game Mode handoff, E2), `$DEV/home`, any download.

## 3. Wave 0: `wp/5.0-contracts` (Core) [overnight]

Worktree `~/repo/wintomac-wt/wp-5.0`, branch `wp/5.0-contracts`, cut from `int/m4` (or `main` after the M4 merge; U13). `int/m5` = base + this branch. Every item is a **proposed** contract change through `docs/design/contract-changes.md`, none decided. **Wave 0 lands no DDL** (M:1146).
- **W0-1 model: two independent export inputs** (RR 1): (i) a licence-derived `this_mac_only`, set from catalog data (e.g. every Sikarugir standalone, A:1466); (ii) an explicit D3DMetal opt-in that defaults to false, plumbed from the existing `ExportRequest.d3dmetal_this_mac` into `PlanInputs` (RF 9). (i) never implies (ii). Plus a contract change to M:1513's wording ("unless 'this Mac only' is ticked": the tick means the D3DMetal opt-in, not the licence notice), folded through contract-changes (RR verify N5).
- **W0-2 model/plan seam:** whether `steam_needs`/`own_prefix_appid` accept `Export(Linked)` or export-prepare plans as `Game` (U4).
- **W0-3 model:** a "frozen plan" type or flag, and whether it carries learned state (U7).
- **W0-4 store:** the proposed 0080 columns (export id, game, mode, `BuildFingerprint`, dest, this-Mac-only, D3DMetal opt-in, stub version) **recorded in `m5-contracts.md` only; WP-5.1 writes the DDL** (M:1407, M:1146; `wtm-store/build.rs:8-15` reserves 0080 for `export`). Plus **where a dev-built export writes**: `Paths::exports_state()` gives `$DATA/../exports-state` for non-production roots, but a standalone stub started by LaunchServices has no `WINTOMAC_HOME` and `launch.toml` has `data_root?` only under `[linked]` (A:1418), so it would fall back to `~/Library/Application Support/wintomac-exports/` (A:543-544), outside `$DEV`. Proposed seam: the export root baked into `launch.toml` for every export from a non-production root, and how agents read its logs (RC 7; R12).
- **W0-5 seam:** an `Exporter` trait (none exists, C) so the core and FakeCore can drive 5.1 before it lands. Optional; Core's call.
- **W0-6 CLI tree + `cli.md`:** `export --mode` optional (today required, cli.rs:622-623) and one W0-1 flag, the explicit D3DMetal opt-in (default off; cmd/export.rs:16 hard-codes it false today; name per `cli.md`, frozen keys `cli.md:220-224`); `this_mac_only` is derived from catalog data and is never a CLI flag; typed `export-prepare` outcomes for "drive not connected" (N4 finding 7; 2026-11-22: M4 decision 28 makes the detached-library view behave like Steam's; whether this export outcome changes with it is for that plan to say, which is not yet written and is shown to the user before any code) and **"Steam not signed in"** (RR 4); a "catalog, not on disk" mark if M4 has not added it (N4 finding 1); **a migration trigger for exit 3** (clap + `cli.md` keys, or a test-only job hook; shape per U1/U6, no design chosen; no `migrat*` exists in `cli.rs` or `cli.md`, RF 7).
- **W0-7 DTOs + one bindings regen**, only what is missing (RF 8): (a) a Sikarugir licence-notice warning distinct from D3DMetal's `ThisMacOnly` (pending U2); (b) whether `ExportView.stale` suffices for "Update export". Bump `CONTRACT_VERSION` only if breaking.
- **W0-8 doc folds:** the alert-text conflict A:1448 vs M:1434 (U9) and CLI copy vs link M:1474 vs A:534/1888 (U10), folded per the answers. (The first draft's "fixture path fix" is dropped: M:1416/1072 match the crate-relative path, RF 13.)
- **W0-9 exit commands**, each dry-run on a fixture before a sitting (M4 lesson, N4 §4), each an asserting gate (CL "CLI output"):
  - exit 1 for Red Eclipse 2; a stub log line for the Game Mode notify value; a no-wintomac-process check before `open` (e.g. `test "$(pgrep -x wintomac | wc -l)" -eq 0`, form unconfirmed); the wine lock held for the life of the stub's wineserver (hard rule 5; a contract change to M:1501, RR 7);
  - exit 2 (scripted `mv` + `open`, gate on the stub's "moved" log line, RC 18); exit 3 (incl. "no Steam client alive in the Steam prefix N s after the game quits", RC 8); exit 4 (stub log: uptime, ppid, which signal fired, RC 15); exit 5; exit 6 per U5 with a count gate that fails today (RF 5); "Update export";
  - a WP-5.4 gate naming the new golden test with `test(=…)` plus a `nextest list … | wc -l` count (RF 6);
  - attended rows 75+ (§8).
- **W0-10 launch.toml / `ExecSpec` additions** (RF 3): fields for standalone seeding (the template prefix inside the bundle), moved-bundle detection (recorded bundle path or registry paths to fix up), the bundle id for the logs path (A:1463) and the dev export root (W0-4). Owner WP-5.1 (`wtm-launchspec/**`, M:1407), landed in Wave 0 so Wave-1 WP-5.2 can build against it (reader.rs:54-79,103-117 has none of them today).
- **Owners for orphans (proposed):** `export_game_mode_on` (presumably WP-5.1, S item 9), `xtask/src/release.rs` archive-stub (S item 8), the CLI sidecar copy (U10), cabextract (U12), the vkd3d row (U11), R14 (WP-5.2), stopping Valve's client after a linked export (WP-5.5 proposed; U16), finding 32 (Core).
Accept: `cargo xtask check && cargo nextest run` on the branch [overnight]; bindings regenerated once.

**Wave 0R** (read-only, parallel): the read-only experiments in §7, a reader map per WP, and RF 12's question: does `launch_export_prepare_*` run on a fake Steam, or does it need a signed-in row?

## 4. Waves 1-3 (work packages in dependency order)

Ground rules as M4 §1 (N4 §4): worktree `~/repo/wintomac-wt/wp-5.N`, branch `wp/5.N-<short>`, cut from `int/m5` after Wave 0; at most four agents, `CARGO_BUILD_JOBS=4`, disk check per wave; scratch roots `$DEV/it/<run>` only; real Wine through one queue under `cargo xtask with-lock wine`, deadline, `doctor --leaks` on that scratch root; no DMG; never push; commit only when asked; one owner per finding. **Every dev run of an export holds the wine lock** for the life of its wineserver (hard rule 5, not a proposal: a stub launched by LaunchServices inherits no `WINTOMAC_DEV_WINE_LOCK`), and fullscreen runs also hold the gui lock. Merge order (M:1495): 5.8 → 5.3 → 5.4 → 5.1 → 5.2 → 5.5 → 5.6.

**Wave 1 (start together after Wave 0 merges):**
- **WP-5.8** Graphics · S · `wp/5.8-export-plan`. Tasks M:1512-1514 + the W0-1/2/3 answers + rename/add tests so `test(export_)` matches (C). Required test: Sikarugir standalone with D3DMetal imported and no opt-in → no D3DMetal in the plan (RR 1). Accept M:1515-1518. [overnight]
- **WP-5.2** Export · M · `wp/5.2-stub`. Tasks M:1430-1438 against W0-10's fields. **Unit tests only in Wave 1** [overnight]; real exec, Game Mode and R14 move after WP-5.1's gate (RF 4).
- **WP-5.3** Runtime · M · `wp/5.3-sik-deps`. Tasks M:1449-1452. No new download for MoltenVK (pinned, renderers.toml:62-66); the Gcenx-derived part is unconfirmed. Accept M:1453-1456 [wine-q].
- **WP-5.4** Platform · S · `wp/5.4-icons`, incl. `wtm-sys/src/codesign.rs` (M:1460; E1's owner). Tasks M:1462 + M4 findings 19/27/29 if U8 assigns them. (2026-11-22: M4 decision 32 assigns finding 29 to WP-5.4.) Accept M:1463-1466 plus W0-9's failing-today gate [overnight]. Starts only after M4's `wtm-shim` work is merged.
**Gate:** each merge reruns its accept lines + `cargo xtask check` + `cargo nextest run` on `int/m5`.

**Wave 2 (after 5.8; 5.1 also consumes 5.3 and 5.4):**
- **WP-5.1** Export · L · `wp/5.1-export`. Tasks M:1409-1416, incl. the 0080 DDL, `Licenses/` from provenance, licence guard, `RENAME_SWAP`, stale check, the exit-6 archive per U5. Requirements from the rules review: `Resources/wine` and `Resources/template` come only from the pristine catalog runtime and wintomac's own template, never from a RuntimeClone or the Sikarugir Template (A:313, A:812, runtimes.toml:110-112, INVENTORY:31); the D3DMetal opt-in is unavailable on RuntimeClone lanes (there it could only be a copy; A:1436 allows a path reference only); a linked export from a non-production root writes `data_root` (A:1418 makes it optional; proposed as mandatory there); whether a standalone carries a dev export root is W0-4's open seam. Tests: no export contains D3DMetal or `libd3dshared`; a linked export's `keychain_service=` equals its root's; a fake sentinel secret set on a scratch root is absent from the temp spec, `export-state.toml`, the export logs and `wintomac-export.toml` (RR 2, 5, 6). Accept M:1418-1424 (standalone; linked and `--strict` per U3). [overnight] for build/verify.
- **WP-5.2 (second half)**: real exec, notify-wait handoff and R14 (N runs, warm and first launch, `export.launch = "spawn"` as fallback, A:1462) on a bundle laid out by 5.1 [wine-q][A-lite].
- **WP-5.5** Supervisor · S · `wp/5.5-export-prepare`. Tasks M:1472-1474. **Requirement:** an `export-prepare` started by a stub never shows, drives or waits on a Steam login; when Steam is not signed in it returns W0-6's typed outcome and the stub's alert sends the user to wintomac. Stubs never read the Keychain (unconfirmed that none does today); M5 does not touch `wtm-keyhelper` (frozen source). The sidecar copy's owner per U10 (the keyhelper stays a copy, A:534). Accept M:1475-1478 [wine-q] (signed-in need per Wave 0R).
- **WP-5.6** UI · S · `wp/5.6-export-sheet` on FakeCore. Tasks M:1484. Accept M:1485-1488 [overnight].
**Gate:** WP-5.1's accept on `int/m5`. The first `open` of a standalone vkQuake export raises a Local Network prompt only the user may answer (SIT:848-857; decision 23 open; 2026-11-22: its (b) answered, look for a way to avoid the prompt in development and test runs, while a game that really needs local connection still prompts the user (the user's words); (a) still open), so it happens in sitting A, not unattended, unless decision 23 says otherwise (RC 17).

**Wave 3:** **WP-5.7** Core · M · `int/m5` itself (worktree `~/repo/wintomac-wt/int-m5`). Merge loop, exit demo, runbook `docs/design/supervised/m5-export.md`, sittings (§8), `cargo xtask audit` [approval: network], merge into `main` only on the user's go [attended].

**Critical path:** M:180 gives `5.8 + 5.1 → 5.2 → 5.7`; this draft runs 5.1 after 5.8 (Wave 2, merge order M:1495), so: W0 → 5.8 → 5.1 → 5.2 (real exec) → 5.7.
**How long (unconfirmed).** M4's evidence (RF 11, `git log --merges main..int/m4`): its Wave 0 and all ten WP merges landed in about 8 hours on 2026-11-09; fix waves and sittings then ran 11-09 → 11-20 and M4 is still open. So: Waves 0-3 about 1-2 days of agent time; the bulk is fix waves plus two sittings, gated by the user's windows, U1 and exit 3. Calendar start = M4's close (unknown date); outer bound M:180's "2-3 weeks" from then. Main schedule risk: sitting slots (M4's slipped repeatedly, SIT:797-861), then U1.

## 5. What M4 hands to M5 (N4 §2 + RC; owners proposed, not decided)

| M4 item | Lands on |
|---|---|
| Decision 7 (SIT:790, the user's): a vkd3d title (Veloren or Chop Chop) is picked in M5; neither appears in research, catalog or INVENTORY (RR 14) | U11 (which title; research-named URL + catalog pin, then download approval); owner of the vkd3d row (M4 row 59 / exit 8) proposed: WP-5.8 or Core, open |
| Decision 10 (SIT:793): cabextract moved into M5; no M5 WP owns it | U12 (owner; source and URL to be researched and pinned, then download approval) |
| Finding 28 / Game Mode `paused` from CLI and most app runs | WP-5.2 E2 before its design freezes; `export_game_mode_on` [A-lite] |
| Finding 12: learned renderer applies to every plan incl. Export (chain.rs:258); Fallout Shelter's is DXVK-macOS since the night | WP-5.8 (U7); `game reset-learned` on demo titles before snapshots only on the user's word |
| Finding 1: artifacts "not on disk" | WP-5.1/5.8 refuse by name an artifact the export cannot carry |
| Finding 7: disconnected library folders | WP-5.5 typed outcome + WP-5.2 alert text (W0-6) |
| Finding 13: Fallout Shelter shows "Steam is currently Offline" / overlay absent from the app (NS:131) | Exit 3 / row 78; owner proposed WP-5.5 or a WP-4.2 leftover, open |
| Finding 15: `WINEMETALGL_X87` for Steam titles (NS:133) | Whether Red Eclipse 2's WineMetalGL plan needs it: unconfirmed; E7 |
| Finding 32: `doctor --leaks` migrates every root it opens (NS:150) | Core, `services/diag.rs`; rule in §2 |
| Decision 23 / finding 26: Local Network prompt per identity | WP-5.1 Info.plist (A:1415 lists `NSLocalNetworkUsageDescription`); U15; sheets stop at the prompt (23 (b) answered 2026-11-22: find a way to avoid it in development and test runs; a game that really needs the local network still prompts the user) |
| Finding 24 / decision 25(b): the app's quit leaves Valve's client running | 25(b) is about the app's quit (SIT:861); the linked-export case is separate (U16); 25(b) answered 2026-11-22: A + B1, not implemented |
| Finding 11: 5 GiB reserve | WP-5.1 cross-volume preflight; sitting volume sizes |
| Findings 27, 19, 29: 32-bit shim identity, blank `run --exe` icon, session title | WP-5.4 if U8 says so, else WP-4.5 leftover (29: WP-5.4, by M4 decision 32 of 2026-11-22; 27 and 19 still per U8) |
| Decision 18: about 23 GB of spent scratch roots (SIT:843) | The cheapest disk space for M5 (R10), on the user's word (given 2026-11-22 with decision 30; the deletion waits for Core's printed list) |
| Findings 16, 18, 30, 33; decision 19; `scan-swap-task12`, `routed-prefix-fallback`, `rosetta-install-flow`, `post-m4-dto-backlog` | Not M5 by default; listed so nobody loses them (decision 19 answered 2026-11-22: keep today's rule) |
| Decisions 24, 25(a): held UI branches on `app/**` (merged on `int/m4` through 6a1f22e on 2026-11-21) | Before WP-5.6 starts (§2); since 2026-11-21 only the wording "Vulkan: Direct" (the user's) is left (2026-11-22: kept by the user, "Keep "Vulkan: Direct" (Recommended)", from the question's description; the user has not seen the label on screen) |
| Decision 16: Xonotic pacing | Record only; M5 has no perf exit |

## 6. Risks, worst first (each with the cheapest settling experiment)

| # | Risk | First cheap experiment | Needs the user? |
|---|---|---|---|
| R1 | **Linked export vs runtime migration.** A:1417 puts a loader clone and an absolute `ntdll.so` link in a linked bundle; A:1427 forbids writing into a bundle; A:1449 and exit 3 say migration never needs re-export. After migration the bundle still points at the old runtime (kept alive by GC pinning, A:1406). | Paper (U1) and E5; then on a scratch root: a hand-built linked layout, swap the runtime path, check whether execing the spec's program keeps Game Mode identity. | Scratch root no; Game Mode check A-lite |
| R2 | **No migration trigger and no target for exit 3.** No CLI migrate command; `MigratePrefix` is a job API only; the catalog has one Sikarugir build; `$DEV/downloads` holds `sikarugir-11.0_1` and `wine-devel-11.21` only (RC 4), and whether wine-devel can host the Steam prefix is unchecked. | E6; W0-6's trigger seam. | U6: the target, and migrating the signed-in prefix [approval]; any second runtime is a pinned catalog artifact or a local derivation, never an unpinned download |
| R3 | **Game Mode lost on exec.** Immediate exec loses identity; wait-then-exec reached "on" in the spike only (P §3, spikes/04 §1.4); CLI runs sit at `paused` (finding 28). | E2 after M4 closes. | Windowed no; "on" in fullscreen A-lite |
| R4 | **Strict verify fails for linked** (absolute link leaves the bundle), as for shims today (wtm-shim lib.rs:34-35, 713; A:1132). | E1. | U3 (an ARCHITECTURE change) |
| R5 | **Standalone leaks `$DATA` paths** (absolute `$DATA/artifacts/...` in exec specs; GStreamer registry cache path, paths.rs:245); exit 1 renames `$WINTOMAC_HOME` away. Export state stays in place (A:543-544); the dev Keychain service name changes while the root is renamed (RR 5). | E3. | No |
| R6 | **Login-relaunch signal unknown** (90 s in A:1460 vs ~60 s in spikes/04:189-191; `ppid=1` also on normal launches, unconfirmed); `disableRelaunchOnLogin` needs AppKit, the stub links only CoreFoundation (A:183). | E4; only a real logout settles it (exit 4). | Logout: the user alone |
| R7 | **Licence scope:** "Make shareable" has no lane in M5 (A:1466; Sikarugir and dappermint `redistributable = false`, runtimes.toml:72-73, :141; Gcenx true but upstream Wine cannot host DXMT, digest 00:15). vkQuake and LibreQuake are **catalog artifacts** with `redistributable = false` (testgames.toml:22-25, :32-34; M:1420; A:875), not user content. How the guard treats library game files (A:1424) is open. | Paper: U2; then a WP-5.8 unit test per answer. | Decision only |
| R8 | **D3DMetal reaching a bundle** by a shared flag, a RuntimeClone or the Sikarugir Template (hard rule 2; RR 1-2). | WP-5.8/5.1 tests (§4). | No: hard rule, settled |
| R9 | **Local Network identity.** TN3179 (web, not tested) says the decision tracks the main executable UUID; every export's main executable is the same stub (P §4). | Two exports with different bundle ids, first launch each. | Attended (prompt) |
| R10 | **Disk:** clones ~0 B, but a cross-volume copy or zip materialises 1.2 GB+ (P §7); data volume 83 % used. Cheapest space: decision 18 (approved 2026-11-22; nothing deleted yet). | One export to a second volume on a scratch root (second volume unconfirmed). | Decision 18 |
| R11 | **Schema:** one new migration is tolerated by M4 builds (§2); a second, or 0080 on a root at 0090, unconfirmed. Finding 32 migrates roots via `doctor`. | Keep to one file; §2's doctor rule. | No |
| R12 | **Dev exports writing outside `$DEV`** (W0-4). | [overnight] check on a scratch export that every file it writes is under `$DEV`. | No |
| R13 | **Valve's client left running after a linked export exits:** the stub `exec`s the loader (A:1462), so nothing of wintomac remains to stop it (NS:259; hard rule 6). | Exit-3 gate (W0-9). | U16 (mechanism) |
| R14 | **Export exec race** (M:165; A:1814 "M4/M5"). | Inside E2, then WP-5.2's second half. | No |
| R15 | **Quarantine / translocation on another Mac** untested; m3-release results still `PENDING`. Agents never quarantine an export. | Out of M5 unless U17 says otherwise. | Attended |

## 7. Experiments to run before WP-5.1/5.2 freeze (Wave 0R)

E1 strict verify of hand-built linked and standalone layouts (R4) [overnight, scratch]. E2 stub notify-wait-exec, N=10, windowed, with R14 timings (R3, R14) [wine-q, **after M4 closes**]. E3 `$DATA` grep of an emitted spec with the data root renamed (R5) [overnight, scratch]. E4 stub launch-context log (uptime, ppid, env names only) on normal `open` (R6) [overnight]. E5 read `migrate.rs` and GC pinning code (R1, R2) [read-only]. E6 exit 3's migration target from catalog + `$DEV/downloads`; if none fits, a pinned download needs [approval] (R2) [paper]. E7 re-check of Red Eclipse 2's recorded `drm=steamworks` (M:904) and its mode resolution from its PICS/acf records (no account files; U23 is the user's either way) and finding 15 (RC 13) [read-only]. No experiment writes xattrs. "No new download" is unconfirmed for M5 as a whole (E6).

**What can run unattended, in order** (all blocked while M4 owns the Wine queue): E5, E6, E7 (now, read-only) → Wave 0 → E1, E3, E4 → Wave 1 unit work → E2 and the [wine-q] accepts (after M4 closes) → Wave 2 builds. Everything that raises a prompt, uses `$DEV/home` or needs the screen waits for a sitting.

## 8. Attended rows M5 will need (proposed rows 75+; times are Core estimates, unconfirmed)

| # | Exit/WP | What only the user can do | Time |
|---|---|---|---|
| 75 | exit 1, vkQuake | First `open` (Local Network prompt), quit the game after `open -W` with `$WINTOMAC_HOME` away; fullscreen focus for Game Mode (A-lite); gui + wine locks held | 10 min |
| 76 | exit 1, Red Eclipse 2 | RE2 is a Steam install on the signed-in `$DEV/home` (`steam:967460`, NS:166), not a test-game archive, so this needs an M5 build on `$DEV/home` after M4's signed-in rows, and a standalone export of it, although M:904 records `drm=steamworks` (recipe `needs_steam_client = false`) and D:26 sends Steamworks games to linked unless overridden (U23); `state.sqlite` backup first per U20 | 20 min |
| 77 | exit 2 | Scripted [wine-q] (RC 18); the user only if a prompt appears. Fixup delay +8-14 s is a spike figure (A:1442, S01), not measured on an export | 5 min |
| 78 | exit 3 | [approval] Signed-in Steam prefix: launch the linked Fallout Shelter export, migrate (per U1/U6), launch again; any click in Valve's window is the user's; afterwards no Valve client alive (hard rule 6); finding 13 checked | 30-45 min |
| 79 | exit 4 | **The user alone:** logout ends every agent and terminal session (unconfirmed), and relaunch needs "Reopen windows when logging back in" ticked (unconfirmed). Log out with an export running fullscreen, log back in, read the "Resume?" prompt; Core reads the stub log afterwards in a new session | 15 min |
| 80 | exit 5 | Read the "this Mac only" notice in the sheet and bundle; agent checks `Licenses/` | 5 min |
| 81 | exit 6 | Change the game in the library, see "Update export" in the app | 5 min |
| 82 | Local Network | Answer the first-launch prompt; note the name shown and whether the shim's answer carried over (R9) | inside rows 75-78 |
| 83 | identity | 32-bit export: name and icon in Dock / Cmd-Tab / menu bar (finding 27) | 10 min |
About 2-2.5 h in two sittings: A (rows 75, 77, 80-83) after Wave 2; B (76, 78, 79) once U1/U6 are settled and M4's signed-in rows are done. Every row needs an unlocked screen, frontmost focus and a user-approved window (hard rule 10).

## 9. What an exported app looks like to the person who has it (A:1409-1466; RC 19)

- **Name and id:** a `.app` named for the game (U18), bundle id `<project prefix>.game.<slug>` (A:1413), the game's icon on a squircle (WP-5.4), signed ad hoc only.
- **Size:** on the same volume the bundle is clones, about 0 B real (A:1424); copied to another volume or zipped it takes its full size (1.2 GB+ per P §7).
- **First launch:** a Local Network prompt (which name it shows is untested: R9, row 82; U15); preparation was done at export time (A:1443).
- **"This Mac only" notice** (Sikarugir standalone; in the bundle and the sheet, A:1466): the export is built for this Mac only because Sikarugir's source is not located, so it is not for sharing (A:1466, A:1681). A and M fix no exact wording; W0-7(a) proposes it, the user reads it in row 80.
- **State and logs:** `~/Library/Application Support/wintomac-exports/<bundle-id>/` in production (A:543-544); dev exports per W0-4.
- **Linked export without wintomac:** an alert (text per U9) sends the user to wintomac; it never asks for a login.
- **Another Mac:** not in M5 (U17); a Sikarugir export is "this Mac only" anyway.

## 10. Decisions for the user

**Needed before Wave 0 freezes** (they reshape contracts):
- **U1. Linked export vs runtime migration (exit 3).** (a) The stub execs the exec spec's program from the runtime, not the bundle loader: survives migration, may cost Game Mode identity (R3, untested). (c) The bundle loader is a fixed clone and only `ntdll.so` is resolved per launch: needs a writable link outside the bundle. A third path, re-signing a new linked bundle via `RENAME_SWAP` after migration, **changes exit 3 (M:1400) and the intent of A:1449; only the user can choose it**. **Core recommends:** E1/E2/E5 first, then (a) if E2 shows identity holds; it keeps both A:1427 and A:1449.
- **U2. Licence scope in M5.** "Sikarugir standalone is always this Mac only" is settled (A:1466, exit 5). Open: (a) "Make shareable" shown but disabled with a reason, which changes M:1413 task 4 and A:1466, user only; (b) a Gcenx-only shareable path now (limited renderers, DXMT unsupported). And: how the licence guard treats library game files and the `redistributable = false` test games (A:1424, A:875). **No recommendation on game files** (a licence question: seam only). The D3DMetal opt-in is a separate input in any case (W0-1).
- **U3. Strict verify for linked exports.** (a) Non-strict for linked only, as shims (A:1132), an ARCHITECTURE change to A:1427 that only the user may approve (through contract-changes); (b) a relative link via a stable `$DATA` path. Not offered as Core's choice; Core leans to (a) only if E1 shows linked layouts cannot pass `--strict`.
- **U4. Steamworks linked plan.** (a) export-prepare plans as `Game` with the bundle's launch model; (b) Steam gates accept `Export(Linked)` (steam.rs:101,131; Applaunch override at program.rs:200). **Recommend (b)**: keeps the kind honest for probation/learned.
- **U5. Exit 6: what "a stub built at the start of M5" is.** (a) The reader sources at 0.1.0 as archived today (then exit 6's first half passes already); (b) the first working WP-5.2 binary, archived as a binary plus its reader and run through `export-prepare` at the end. Also who archives it (5.2, or 5.1 task 7, M:1416) and when. **No recommendation** (the exit text is the user's).
- **U6. Exit 3's migration target and the signed-in prefix.** Which runtime to migrate to (E6), whether a new pinned download is approved, and approval to migrate the signed-in Steam prefix on `$DEV/home` [approval].
- **U23. Exit 1's Red Eclipse 2 is `drm=steamworks` (M:904).** Standalone via the recipe's no-client mode (a per-export override, D:26), linked, or another DRM-free title? **No recommendation** (the exit text is the user's); E7 only re-checks the records.

**Can wait until Wave 1-2:**
- **U7. Frozen standalone plan.** (a) whole fallback chain, learned head allowed; (b) only the chosen step; (c) whole chain, learned state ignored. **Recommend (c)**; any `game reset-learned` on demo titles (e.g. Fallout Shelter's DXVK-macOS) only on the user's word.
- **U8. Findings 27/19/29 on `wtm-shim`.** (a) WP-5.4; (b) a WP-4.5 leftover fixed before M5. **Recommend (b)** if M4 still has a fix wave, else (a). (2026-11-22, M4 decision 32: "Leave it to M5" settles U8 (a) for finding 29; 27 and 19 are still open.)
- **U9. CLI-missing alert text.** (a) M:1434's two texts; (b) A:1448's one. **Recommend (a)**; fold into A.
- **U10. `$DATA/bin/wintomac-cli` and its owner.** (a) copy (M:1474); (b) link to the multi-call binary (A:534, 1888); either way the code is in `app/src-tauri`, owned by WP-5.6, not WP-5.5: name the owner. `wtm-keyhelper` stays a copy. **Recommend (b)** if the app's binary path is stable (unconfirmed which the app ships today).
- **U11. vkd3d title (M4 decision 7, already "picked in M5").** Which title, Veloren or Chop Chop; a research-named URL and catalog pin first, then download approval; and the row's owner.
- **U12. cabextract (M4 decision 10, already moved into M5).** Owner, and a researched, sha256-pinned source before the user approves the download. Deferring again would reverse the user's decision and is offered only as that.
- **U13. Start date and base.** (a) Wave 0 + read-only Wave 0R now on a branch from `int/m4`, unmerged; (b) wait for M4 → `main`. **Recommend (a)** limited to §2's early list.
- **U14. Which open M4 exits (4, 6, 7, 8; 1's eyes; contested 2; 2026-11-22: exit 1 met by Core's judgement on the user's run of row 48) may close as recorded gaps**, and the M4 decisions still owed (on 2026-11-21: 14-23, 25 (b), 28, 30-32; 2026-11-22: all answered except 23 (a) and 16 (a) and 16's 2026-11-16 prompt questions (not asked), with exit 8's wined3d-VK row recorded as a gap by decision 21 and exit 6's Linux-only clause to be dropped by decision 22). User's call; no recommendation. (2026-11-22, after the user's "Plan now, remove code after M4": exit 6's Linux-only clause is now struck in MILESTONES, so this point no longer depends on Linux-only games; exit 6 stays open on its "Needs <launcher>" clause.) (2026-11-22, about 18:10: exit 6 is met by Core's judgement on the user's look at the "Needs <launcher>" tiles in the real app; the open exits are 4, 7 and 8.)
- **U15. Local Network for exports.** (a) one prompt per export on first launch, sheets stop at it; (b) also test whether a shared stub UUID confuses decisions (R9, row 82). **Recommend (a)+(b)**; decision 23 stays yours (2026-11-22: 23 (b) answered for development and test runs; 23 (a) still yours).
- **U16. Who stops Valve's client after a linked export exits** (stopping it is hard rule 6; the mechanism is open): WP-5.5 (export-prepare arms an idle watch) or Team Steam's idle watch. Separate from 25(b). **Proposed owner: WP-5.5** (its export-prepare starts the client, RC 8); the mechanism stays open until E5/WP-5.5 design.
- **U17. Shared exports on another Mac.** (a) Out of M5, this Mac only; (b) in M5 with an attended zip test (the user, never an agent, quarantines it). **Recommend (a)**.
- **U18. Export file name and slug collisions.** (a) Title as file name with the shim's localized-name trick; (b) slug; collision: suffix or refuse. **Recommend (a)** + refuse with a clear message (unconfirmed against A §15.2).
- **U19. Login guard threshold:** 90 s (A:1460) or ~60 s (spikes/04); may the stub link AppKit? **Recommend** 90 s and CoreFoundation only until row 79.
- **U20. Back up `$DEV/home`'s `state.sqlite` before the first M5 build opens it** (as M4 decision 1)? **Recommend yes.**
- **U21. `Licenses/` contents beyond A:1422** (provenance of every embedded artifact, COPYING.LIB, SOURCES.md): every export embeds `wintomac-stub` (GPL-3.0-or-later); whether wintomac's own COPYING and a source pointer go in is not stated in A. Seam only, no recommendation.
- **U22. Time at the Mac:** two sittings of about 1-1.5 h each (§8), in windows you choose.

**Not decisions (hard rules and settled requirements):** D3DMetal is never bundled or downloaded and is excluded from exports by default; the D3DMetal opt-in is explicit, defaults to false and is never implied by "this Mac only"; no RuntimeClone or Sikarugir Template in a bundle; every Sikarugir standalone is "this Mac only" (A:1466); exports are signed ad hoc only, no Developer ID, notarization or signing-identity design in M5 (D:16, D:25, A:1427); no credentials, tokens, account names or secret env in a bundle, temp spec, export state, export logs or `wintomac-export.toml`; export-prepare never shows or drives a login; `wintomac-stub`, `wtm-export`, `wtm-launchspec` stay Tauri-free; every download sha256-pinned from a research-named URL; quarantine is never added or stripped on our files, by wintomac code or by agents (CL:61, A:803), and only the user may quarantine a test zip (U17(b)); wine lock for every wineserver, gui lock for fullscreen; Valve's client never left running; no DMG; nothing pushed.

## 11. Not covered, and what would change this draft

- Not surveyed: `app/**` (WP-5.6), `wtm-runtime`/`wtm-prefix` in depth (WP-5.3), GC pinning code, `wtm-sys` codesign/renamex/lsregister contents, whether Fallout Shelter plays in the Scoped prefix today (S item 11, D:44), which `fix/m4-*` branches are merged.
- Not covered: a "launch export from wintomac" action (spikes/04:341; S item 14), M6/M7 lanes.
- Would change it: U1 (could add a WP or move 5.2 earlier); U5 (exit 6's archive moves to Wave 1); M4 closing later or with code changes to `wtm-plan`/`wtm-shim`; E2 showing exec loses Game Mode (spawn fallback, exit 1 at risk); U2 choosing a shareable lane (runtime work in 5.3/5.8); U17 (attended rows and stub work); E6 finding no migration target without a download.

## Review notes

Three reviews of the first draft (all NEEDS_CHANGES, none UNSOUND). Changed:
- **Feasibility (RF):** 0080 DDL out of Wave 0, only proposed columns there (WP-5.1 writes it); `Paths::exports_state()` moved to "exists"; redundant DTOs dropped from W0-7 and W0-1 reworded as plumbing; W0-10 (launch.toml fields) added; migration trigger seam in W0-6; WP-5.2's real exec moved after WP-5.1 and the critical path matched to M:180/M:1495; exit-6 and `icon_` gates marked as passing today, with failing-today gates asked in W0-9; the stub exec dropped from the early list, E2 after M4 closes; the 9-13-day estimate replaced; RF 12's fake-Steam question added; the fixture-path "fix" dropped.
- **Rules (RR):** two independent inputs instead of one shared flag; RuntimeClone/Template exclusion, D3DMetal tests; "test games are user content" deleted; no-login, `data_root`, token-free logs and signing rules added; the wine lock made mandatory; the cabextract URL removed; vkd3d needs research and a pin first; `Licenses/` scope as a seam; quarantine experiments read-only; `[approval]` on the signed-in migration; the sidecar ownership split; MoltenVK marked confirmed.
- **Completeness (RC):** schema-skew claim corrected (db.rs:120); exit 6's acceptance turned into U5; U11 and U12 no longer reopen decisions 7 and 10; owners for R14 (WP-5.2) and the client stop (U16, R13); dev export root (W0-4, R12); findings 13, 15 and 32 added; Red Eclipse 2 on `$DEV/home` (row 76, U20, E7); a section on what an exported app looks like; decisions ordered; the unattended order; disk via decision 18; exits 2 and 4 rows reshaped; the first `open` moved into a sitting.
Where reviews disagreed, the more cautious reading was taken: (1) U1's third path and U3(a): RR says they are changes only the user may make, so U1's third path is offered only as the user's choice and U3(a) is marked as an ARCHITECTURE change for the user to approve and U2's "Make shareable disabled" is no longer recommended; (2) exit 6: RF wanted a gate, RC a question; both are kept (U5 plus a failing-today gate in W0-9); (3) the vkQuake first `open`: RC's "in sitting A" was chosen over "conditional on decision 23"; (4) WP-5.2 timing: RF 3's W0-10 and RF 4's "unit tests only in Wave 1" are both applied.
Left as is, and why: RC's "logout ends every agent session" and the "Reopen windows" precondition stay unconfirmed (macOS behaviour, not in a file); RR 15's question on wintomac's own COPYING stays a seam (A is silent); the first draft's size column stays an estimate, marked unconfirmed; RC 19's bundle-id prefix is cited by line, not copied.
**Second pass (2026-11-20, three checkers in the same folder, `verify-{feasibility,rules,completeness}.md`), each checked against the files:** export state is A:543-544 (not A:541-542/543); `data_root` is mandatory nowhere yet (A:1418: optional, linked only), so it left the hard-rule list; Red Eclipse 2's recorded `drm=steamworks` (M:904) became U23; W0-6 has one flag, not two; M:1513's wording fold added to W0-1; U3 no longer recommends; quarantine binds wintomac code too (CL:61, A:803); critical path quoted as M:180 writes it; the Local Network name marked untested; RC 8 (U16 owner proposed: WP-5.5) and RC 19 (notice content) completed; RF 3/4 attribution fixed. No checker claim was found wrong.

## Measurements of 2026-11-21 (partial Wave 0R, unattended)

**Added by Core about 05:00 on 2026-11-21. The draft above is unchanged: no line, recommendation or U-item in it was edited, and the user decides every U-item.** What follows is measurement only; it picks no option.
- **What ran.** Nine Wave 0R measurements, 03:35-03:50 on 2026-11-21, in scratch directories `$DEV/it/m5r-*`, with no download and no change to the repo. A second agent checked each one (the `## Checked` section of each report): strict and stubsize confirmed, the other seven corrected, none unsupported. Every timing ran under load (1-minute load 9.7-45) and is an upper bound.
- **Reports.** The synthesis is `$DEV/sitting/m4/night-2026-11-20/m5r/summary.md`; beside it are `m5r-{strict,relocate,planexport,datapaths,launchctx,stubsize,materialise,lsname}.md` and `loaderpair.md`, with raw output in the folders of the same names. Line numbers below are this file's.

**Results by U-item** (the checked numbers):
- **U3 (R4, E1):** `codesign -v` passes every link shape; absolute and relative out-of-bundle `ntdll.so` links both fail `--strict`; a standalone fails `--strict` only on the template's `dosdevices/z: -> /` and without `z:` passes all three checks (m5r-strict.md).
- **U1, U6 (R1):** hello64 ran rc 0 through a loader clone with another runtime's ntdll in 3/3 cross pairs; after a by-hand `wineboot -u` migration, U1(a) took 2.0/0.20 s and U1(c) 1.9/0.09 s cold/warm; no cross-runtime wineserver pairing was tested; the old pair silently re-stamped/re-updated the migrated prefix (effect not tested) (loaderpair.md). A `bin/wine` copy ignores `MacOS/ntdll.so` (0/12 started); the `lib/wine/x86_64-unix/wine` loader works (m5r-relocate.md). U6: no runtime on this Mac is a Steam-capable migration target (from catalog files, not a run).
- **U4, U23:** on fixtures only, linked and standalone plans differ only in `kind` (12/12 pairs); exports drop `SteamAppId`/`SteamGameId` (env 18 -> 16) and the Steam gate (m5r-planexport.md).
- **U7 (finding 12):** a matching learned key leads chain[0] in Game and both export modes (`why=learned`, `probation=false`); `learned` carries no source session or date (m5r-planexport.md, m5r-datapaths.md).
- **U2 (flags only), R5, R12, W0-4:** `$DATA` path parts per real plan: vkQuake 8, Xonotic 13, Godot 8, d3d11tri 9; standalone plans still point into `$DATA`; sikarugir-11.0_1 has redistributable=false, every test game false (m5r-datapaths.md, m5r-planexport.md).
- **U19:** all 30 LaunchServices launches had ppid=1, sid=1; 0/20 Apple events reached a non-AppKit stub (m5r-launchctx.md). A stub with the AppKit call is 353,728 B with real symbol stripping (gate 409,600 B); the `disableRelaunchOnLogin` call costs +65-68 ms median; whether it prevents a relaunch was not measured (m5r-stubsize.md).
- **U17, R10, decision 18:** the standalone S has 8,857 files, 1,594,121 KiB apparent / 1,346,956 KiB allocated (about 1.63 / 1.38 GB); its `ditto` zip is 579,003,653 B, a copy 1,346,948-1,602,080 KiB (about 1.38-1.64 GB; `ditto` keeps compression, `cp -R` does not); quarantine 0 (m5r-materialise.md).
- **U18, exit 2, W0-10:** the shim's localized-name trick shows "Red Eclipse 2"; a user `mv` wins; a duplicate bundle id starts the higher version (4/4), with equal versions the lexically first path (8/8, cause unproven), and no warning (m5r-lsname.md). Seed 276-298 ms, path rewrite 3.1-5.4 ms, a move to a never-used path +1.7/+1.9 s (m5r-relocate.md).

**Seven places where a measurement contradicts this draft** (summary.md §4):
1. §4 WP-5.1 (line 108) and §6 R4 (line 148) treat `--strict` as a linked-export problem: a standalone with wintomac's own template also fails it (`z:`), and without `z:` hello64 segfaults (rc 139).
2. §10 U3(b) (line 197): a relative link leaving the bundle fails `--strict` exactly like an absolute one (measured for a scratch path, not a real `$DATA` path).
3. §6 R10 (line 154) and §9 "Size" (line 185), "1.2 GB+": the d3d11tri standalone zips to 579 MB; a plain copy is about 1.38-1.64 GB (summary.md writes 1.35-1.60, reading `du`'s KiB as 1,000 B; m5r-strict.md's check corrects the unit; same volume; a second volume was not tested).
4. §8 row 77 (line 173), "+8-14 s": a move measured +1.7-1.9 s for hello64, but a template stamp mismatch alone cost a 14.1 s first run.
5. §1 WP-5.2 row (line 50) lists the size gate as work but no size risk: stripped as cargo builds the stub today, V3/V4 project to 462,928 B, over the 409,600 B gate (a projection, not a cargo build).
6. §10 U1(c) (line 195), "only `ntdll.so` is resolved per launch": true only for the `lib/wine/x86_64-unix/wine` loader, not for a `bin/wine` copy.
7. §6 R2 (line 146), "whether wine-devel can host the Steam prefix is unchecked": the catalog says it cannot (from files).

**Still unmeasured, and why** (summary.md §3):
- **Needs a watched window:** the tenth experiment, `m5r-execident` (Game Mode identity across exec; R3, R14, U1), was not run. Also Game Mode on for any export, Finder, Dock and Cmd-Tab labels (U18), a real logout and whether `disableRelaunchOnLogin` works (exit 4, U19), the Local Network prompt (U15, R9) and the app 'oapp' event via NSApplication.
- **Needs the signed-in root or Valve's client:** real Fallout Shelter and Red Eclipse 2 plans, linked exit 3, export-prepare and the client stop (U4, U16, U23); migrating the signed-in prefix (U6).
- **Needs a download and a new pin:** a Steam-capable migration target (U6), the vkd3d title (U11), cabextract (U12).
- **Needs a decision first:** another Mac and quarantine (U17(b)), a second volume (R10), the D3DMetal path (W0-1(ii)).
- **Not reached tonight:** cross-runtime wineserver pairing; real `wtm-prefix` migrate/fixup code; `err:` channels (WINEDEBUG=-all); a stamped first run at a never-used path; `z:` created at seed time outside the seal; GUI/.NET/GPU programs; a cargo build of the stub; a mismatched learned key; `spctl`.
- **No experiment can inform:** U2's licence call, U5, U8, U9, U10's owner, U13, U14, U20, U21, U22.
