# wintomac decisions

The user's product decisions. Teams treat **Decided** items as requirements. For anything under **Open**, design a seam that supports every listed option, and record what changes with each.

## Decided (2026-11-01, kickoff)

- **Product:** a launcher that runs games in managed Wine prefixes, plus "Export as standalone .app" for a single game.
- **Stack:** Rust core + Tauri v2 desktop UI.
- **Goal:** games should feel native (performance, input, display, controllers).
- **Graphics:** ship every viable backend, auto-selected per game (D3DMetal, DXMT, DXVK→MoltenVK, wined3d, ...).
- **Wine:** download prebuilt, pinned, known-good builds.
- **D3DMetal:** auto-download only if Apple's license allows it; otherwise guided import. Research verdict: no auto-download and no bundling in v1, so guided import from the user's own GPTK DMG.
- **Steam:** the user must be able to see their Steam games, download them and launch them. The mechanism is our choice. Minimize the number of logins and QR scans.
- **Linux-only games:** must be handled somehow; the approach is our choice. Always prefer native Mac build, then Windows build, then Linux build. **Superseded for Linux-only games on 2026-11-22 by the user:** Linux-only games are out of scope (see "Decided (2026-11-22)" below). Whether the preference order's last step ("then Linux build") still applies was not asked.
- **Compat:** ProtonDB ratings as hints, plus our own per-game recipes.
- **Distribution:** open source, unsigned/ad-hoc signed for now. Kernel anti-cheat is out of scope.
- **Git:** teams work in isolated worktrees/branches; each verified milestone is merged into `main` locally. Nothing is pushed.
- **Testing:** teams may install dev tools and runtimes and run Windows programs on the dev Mac. The user logs into Steam themselves; never automate credential entry.
- **Acceptance games:** teams pick free, anti-cheat-free titles.

## Decided (2026-11-01, after research)

- **Licence:** GPL-3.0-or-later. Reusing code from GPL projects (Whisky, Heroic, Bottles, umu) is allowed, with attribution.
- **Building Wine:** v1 downloads pinned community builds (Sikarugir/Gcenx) directly from their upstream releases. A **later milestone** adds our own Wine build from CrossOver's published sources (clean LGPL provenance, our patches). Keep the runtime-provider seam so a self-built lane drops in.
- **Apple Developer Program:** decide later (revisit 2027). Ship ad-hoc signed now; keep an `x86_translator`/ARM64-Wine seam so a Developer-ID-signed ARM64+FEX lane can be added without re-architecture. Don't design anything that requires notarization.
- **Export semantics:** DRM-free games export **standalone** (embedded runtime via APFS clone, runs without wintomac installed). Steamworks/Steam-DRM games export **linked** (small .app that uses wintomac's shared Steam prefix and runtime). The user may override per export.

## Decided (2026-11-02, scheduling)

- **Supervised sitting:** at M2 (Windows Steam client QR login, wintomac QR, GPTK download/import), not earlier.
- **Attended-lite checks** (fullscreen, Game Mode, activation, perf/bench): teams queue them; they run only when the user says "go" with the Mac unlocked and unused.
- **Release location:** decided 2026-11-04, see below.

## Decided (2026-11-03)

- **RUSTSEC-2023-0071** (`rsa 0.9.10` through `steamroom 0.3.0`: the "Marvin" timing side channel in RSA private-key decryption, no fixed release): **stays ignored** in `deny.toml`. The user said there is no need to consider it. steamroom only encrypts with Valve's public key and holds no private key. Its `deny.toml` tripwire (re-check when `steamroom`, `steamroom-client` or the specta triple moves; MILESTONES WP-3.7 task 5) stays.

## Decided (2026-11-04)

- **Release location: GitHub Releases on `dsgallups/wintomac`**, which is the repository's upstream (`origin`). The update check reads it (`ReleaseLocation::GithubReleases`, WP-3.8). Nothing is pushed or published until the user asks.

## Decided (2026-11-08)

- **The Steam prefix is Scoped by default** (R20, M3 exit criterion 9). Its drives are `c:`, one letter per library folder and `y:`, with no `z:`. The user decided this at the M3 sitting after the rerun of row 27. In that rerun the signed-in client came up in a clone with exactly `c:`, `s:` and `y:`, and the user confirmed what each title drew. The case itself printed FAIL, on its two title checks only: Fallout Shelter showed the error box expected on the client's env, which gives no R20 verdict, and Spooky's reached its main menu (the user saw it), though the case lost its exe. The user locked the prefix down despite that FAIL. This supersedes the queue's 2026-11-08 row 39 line that took the FAIL path. `catalog/steam.toml` `[steam_prefix] drives = "scoped"` from catalog rev `2026-11-08.1`. Reversible: `drives = "open"` with the next rev (contract-changes "M3 sitting edits" item 1).

## Decided (2026-11-22)

- **Linux-only games are out of scope.** This replaces the kickoff requirement of 2026-11-01 that Linux-only games "must be handled somehow" (kept above, marked superseded).
  - 2026-11-22 (about 14:12, the user, in a dialog, answering M4 decision 22, which asked what should stand in for a Linux-only game on M4 exit 6): "I would like you to change this requirement. Linux only games need not be considered for this project. Almost all games that run on linux run via proton anyway."
  - 2026-11-22 (about 14:27, the user, in a dialog, asked how far to take this now): the user chose "Plan now, remove code after M4 (Recommended)", whose text was: "Today I change the requirements and the plan, and drop the Linux-only clause from exit 6 and its test rows. Taking the existing Linux-only code out of the app is planned as its own change once M4's exits are closed."
  - What changes in the plan (MILESTONES): M4 exit 6 loses its Linux-only clause; M8 (Linux-only games via libkrun) is out of scope. The existing Linux-only code (the "Linux-only" label and filter, "Open in steamac", the Linux-only code in `wtm-linux`; whether the crate itself goes depends on where that change's plan puts the native-Steam hand-off) stays until that separate change after M4, which is not started and needs its own plan and review.

## Decided (2026-11-26)

- **A first usable release comes before M5 (MILESTONES "M4.5").** The user, after M4's merge into main: "before you begin m5, I want to somehow enable someone to actually use the app. like it should be easy for someone to run wintomac". Core's gap map (wf_5c4002b2-ad2, `$DEV/sitting/m4_5/day-2026-11-26/first-user-gap-map.md`) found that nobody but the developer can run it today (no release, a private repository), plus 39 smaller gaps.
- **First users: a few testers.** The user's answer was "A few testers (Recommended)", whose text read: "People you pick get a release zip plus README steps. Rough edges are fine, and they help find the rest. No public announcement."
- **The repository becomes public, after a privacy audit the user has seen.** The user's answer was "Make the repo public (Recommended)", whose text read: "Only after I show you a privacy audit of tracked files and history (/Users paths, two Steam-id-shaped numbers, author emails). You then choose to scrub, accept, or start a fresh squashed public history. The app needs no code change." Releases stay on GitHub Releases on `dsgallups/wintomac` (2026-11-04). Nothing is pushed, made public or published until the user says so at that step.
- **The Apple Developer Program stays a 2027 decision.** The user's answer was "Keep 2027 (Recommended)". The app stays ad hoc signed, and the Open Anyway steps are documented and checked on a downloaded copy.
- **No fresh macOS account run for now.** The user: "I don't think this is necessary. but if you think it's very important to be sure, we can do this at another time." Core's plan instead: run a downloaded copy (a real quarantine that wintomac does not add, Open Anyway, Move to Applications, the production data root) in the user's own account. A fresh-account run happens only if that run leaves doubt, and then at another time.
- **Core's defaults (not asked; the user may change any of them):**
  - Updates stay manual re-downloads, with no Tauri updater yet.
  - No Homebrew tap.
  - wintomac never adds or strips quarantine (hard rule 3 kept).
  - macOS 15 stays the floor, labelled "untested" until a run on macOS 15.
  - A built-in "Uninstall wintomac" stays in M6 (WP-6.8); the game page gets Remove and Uninstall now.
  - The first release's version is set at the release step (Core proposes 0.4.0, so the existing 0.1.0 build can check that the update notice works).

## Decided (2026-11-27)

- **The public repository is a fresh one with a squashed, scrubbed history.** The privacy audit (WP-4.5.4, `$DEV/sitting/m4_5/day-2026-11-26/privacy-audit.json`, masked) found, worst first: a full Claude Code agent environment in `spikes/graphics/results/sik-all.log` since the third commit (a per-session token, the Anthropic account and organisation ids, the email); the builder's account name in about 130 files at HEAD, in several path forms; the author email on every commit. Asked "How should the public repo be made?" (fresh squashed repo, recommended; rewrite history; publish as is), the user answered: "Okay I'm down for you to make a fresh squashed repo or to rewrite history. If we do this, let's rename it to "MINE". MINE stands for "MINE Is Not Emulating"". Core chose the fresh squashed repository. So:
  - The private `dsgallups/wintomac` keeps the full history, stays private and stays the development repository.
  - The public repository is a new `dsgallups/jmac` (first decided as `dsgallups/Mine`; see the rename below). Its first commit is one squashed snapshot of the scrubbed tree, authored with the user's GitHub noreply address. Later releases add snapshot commits on top. Nothing is pushed by `--all`, `--mirror` or `--tags`: only explicit refspecs, on the user's word for that push.
  - Releases go to GitHub Releases on `dsgallups/jmac` (this replaces "on `dsgallups/wintomac`" of 2026-11-04 and 2026-11-26), and the app's update check (`SHIPPED_LOCATION`) points there.
- **The project is renamed jmac.** First it was Mine, "Mine Is Not an Emulator". Then, before any code was renamed, the user asked: "is it too late to call it something else? id love to call it "jmac"". It was not too late, so the name is `jmac`, written in lower case like wintomac. The scope below, answered for Mine, applies unchanged with jmac in place of Mine: `jmac.app`, the public repo `dsgallups/jmac`, the bundle id `io.github.dsgallups.jmac`, the data folder `~/Library/Application Support/jmac` and the Terminal command `jmac`. On the Mine name, the user, a moment later: "ooo it means Mine "Mine Is Not an Emulator"". Asked how far the rename goes before the first release, the user answered "What users see (Recommended)", whose text read: "Mine.app, its menus and text, the README, a public repo dsgallups/Mine, the release zip name, the bundle id (io.github.dsgallups.mine), the data folder (~/Library/Application Support/Mine) and the Terminal command `mine`. Internal names (the wintomac-*/wtm-* crates, the WINTOMAC_* variables, the dev folder, old docs) stay as they are for now." Core's defaults for the details:
  - The dev Keychain service (`….steam.dev-<sha8>`) and `wtm-keyhelper` (frozen source) do not change, so the dev token and its Keychain grant survive. The production Keychain service follows the new bundle id. No migration: nobody has production data.
  - The dev cargo binary stays `target/debug/wintomac` (tests, gates and scripts use it); the app's multi-call binary answers to `jmac` (and still to `wintomac`), and the Settings item links `jmac`.
  - Frozen CLI output keys do not change; the command's name in help and usage text does.
- **Licence notices: one file downloaded on the user's word.** Asked whether to download `COPYING.MinGW-w64-runtime.txt` (12,155 bytes) from the mingw-w64 project's v14.0.0 tag on github.com/mingw-w64/mingw-w64 and pin its sha256, the user answered "Download it (Recommended)". It is at `$DEV/downloads/mingw-w64-14.0.0/`, its git blob id matches the tag's tree, and its sha256 (1db8da07…a1f) is pinned in `xtask/src/release.rs`.
- **Low-risk personal details.** Asked which to also remove (device models, a vendor app's volume name in fixtures, apps in front in Game Mode captures, Steam library size), the user answered: "I just don't know how important it is to remove these. if necessary, just move it (i.e. logs and whatnot) to a .gitignored folder or something." So the spike result logs and captures leave the tracked tree for a git-ignored folder (kept on disk; the private history keeps them), the account-name paths in docs and code are replaced, and the remaining mentions in docs stay.

## Decided (2026-11-29)

- **jmac does not move itself to Applications; it asks for a drag.** The attended downloaded-copy run (WP-4.5.7, 0.4.0 from `5dcb10f`, macOS 27.2.1) showed that 0.4.0's "Move to Applications" moved the app but macOS kept running it from its temporary place for downloaded apps, and that only the user's own move in Finder ended that. Core first proposed a design with several states and a measurement of Finder drags. The user: "like cmon this is overengineered. just tell them to drag it into the applications folder." So the self-move is removed, and a copy running from the temporary place gets one note, "Drag jmac to Applications" (Not Now / Show in Finder) (MILESTONES WP-4.5.8, contract-changes "M4.5: WP-4.5.8"). Hard rule 3 is unchanged: jmac never adds, strips or rewrites the quarantine attribute.
- **One repository from here on: `dsgallups/jmac`.** After 0.4.0 was published, Core proposed keeping the plan of 2026-11-26: daily work in the private `dsgallups/wintomac`, and one snapshot commit per release in the public repository. The user: "i dont understand the point of maintaining two repos." Asked whether to work in the public repository alone, the user answered: "one repo". So:
  - `main` continues on top of the public 0.4.0 commit, and `origin` is `dsgallups/jmac`. Every pushed commit, message, author and tag is public. Each push is still on the user's own word, by explicit refspec.
  - `dsgallups/wintomac` stays private and is no longer maintained. It is the archive of the history before 0.4.0, which can never be published (a session token and account ids in an early log file, a personal address on every commit).
  - No branch from that history is merged into `main`; unfinished work from it is carried over as new commits. The maintainer's checkout has a `pre-push` hook that refuses a push to `dsgallups/jmac` holding old history or a personal address.
  - This replaces, in "Decided (2026-11-26)": "The private `dsgallups/wintomac` ... stays the development repository" and "Later releases add snapshot commits on top".

## Open

- **The other six `deny.toml` advisory ignores, for the user's later review.** Core accepted them at WP-1.10's review round (2026-11-03; contract-changes "WP-1.10" item 11), and `cargo xtask audit` passes with them. Each is ignored by advisory id with its reason, so a new advisory on the same crate still fails the gate. Options: keep them, or drop any (the audit gate then fails until a fix lands).
  - RUSTSEC-2026-0367, RUSTSEC-2026-0368, RUSTSEC-2026-0369, RUSTSEC-2026-0429: `zip 8.6.0` through `steamroom`/`steamroom-client` 0.3.0, all in `extract()` (SUID/SGID bits, symlinks outside the destination, permissions through symlinks, an abort on a large symlink entry). steamroom never extracts to disk: it inflates one in-memory entry. wintomac's own zip (9.2.1, `wtm-fetch`) is fixed.
  - RUSTSEC-2026-0545, RUSTSEC-2026-0546, RUSTSEC-2026-0547, RUSTSEC-2026-0548 (added 2026-11-25 by M4's final-suite audit, `fix/m4-audit`; contract-changes "M4: the dependency audit of the final suite"): the same `zip 8.6.0` through `steamroom`/`steamroom-client` 0.3.0 (zip 8.6.0 is the last 8.x and both crates require zip ^8): unchecked AES authentication, `extract()` through symlinks, the legacy Shrink/Reduce/Implode decoders, and `ZipStreamReader`'s local-header names. Neither crate builds zip with `aes-crypto` or `legacy-zip`, and both only open entry 0 of an in-memory archive with `ZipArchive::by_index`, so none of the four paths runs. Two reviews checked the reasons in the pinned sources. url (2.5.9) and cookie (0.18.3) were updated instead of accepted.
  - RUSTSEC-2025-0056: `adler 1.0.2`, an unmaintained notice only; steamroom's checksum dependency, with no fixed release to move to.
  - RUSTSEC-2024-0436: `paste 1.0.15`, an unmaintained notice only; a compile-time proc macro of the pinned specta triple.
