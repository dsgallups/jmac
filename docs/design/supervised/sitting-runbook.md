# M2 sitting runbook

For the user and the agent running the sitting. **USER** scans, types and clicks. **AGENT** runs the commands and fills `docs/design/supervised/*.md`. Step ids: `docs/design/checklists/steam-attended.md` (A–D); row numbers: `docs/ATTENDED_QUEUE.md`.

**Session rules (MILESTONES "M2"):**

- The USER types or scans everything. Agents never touch a login field.
- Never pass `-cef-enable-debugging`. No command here does; do not add it to look into a window.
- Every run is bounded: Wine and sign-ins by `--timeout`, anything else that waits on the network, a dialog or a DMG by `bound <secs>` (in the prefix below; a command over its time exits 142).
- Never print a token or the contents of `account.config`, `config.vdf`, `loginusers.vdf`, `local.vdf`, `localconfig.vdf` or `userdata/`, and never open those files; checks confirm only that they exist. The one read of the token is B2's throwaway test, through `wtm-keyhelper`, and it prints `aud` and nothing else of it (step 3).
- The WindowServer watcher runs throughout. Tail its log between steps, and stop at the first sustained flood for one cid: `steam client stop`, record, end the block.

**Ready (2026-11-03):** frozen tree `~/repo/wintomac-wt/m2-sitting` (`int/m2`, M1 code, its own `target/`, test apps and `wtm-it` built). Steam prefix `steam-local-67e29fb3` holds client 1792618285 at `login_required`, so A1 opens straight on Valve's login window.

**The `m2-sitting` tree cannot run WP-2.3 or the D3DMetal canaries** (see "Second sitting"), so sitting 2 runs from `~/repo/wintomac-wt/int-m3`. Sitting 1 is about 1 h 45, sitting 2 about 45 min and no second login.

## Before you start (USER; nothing else to decide)

1. Quit native macOS Steam.
2. Nothing to download: both GPTK DMGs are already in `~/Downloads` (`Evaluation_environment_for_Windows_games_<ver>.dmg`, 3.0 and 4.0 beta 3). 4.0 beta 3 is the one to use first, 3.0 the stable fallback; step 4 imports both.
3. Add the free titles Fallout Shelter (588430), Spooky's Jump Scare Mansion (356670) and Red Eclipse 2 (967460) to your Steam account. A title the account does not own cannot be downloaded.
4. Have Steam Mobile signed in on your phone. Optional: a pad, Bluetooth headphones.
5. Mac unlocked, on mains power, notifications silenced, nothing else in use.
6. macOS may ask whether the app hosting the shell (Terminal, or the agent's app) may access your Downloads folder: `wintomac d3dmetal status` lists it and step 4 reads it, so the dialog can come as early as the preflight. Allow it yourself; AGENT records its text. Refused, step 4 cannot read the DMGs.

## One lock for the whole sitting (AGENT, ~5 min)

`steam client start` leaves the client running and a fresh CLI refuses beside it (R27), so one holder keeps `wine.lock` to the end and every command re-enters it through `WINTOMAC_DEV_WINE_LOCK_HELD` (contract-changes "WP-1.8b" item 6, MILESTONES WP-2.1). Stop the M3 teams first: a queued Wine run gives up after 30 min.

**Keep every other tree off this token.** The fix for the token-killing POST is on `int/m2` and, through its merge, on `int/m3` (`git merge-base --is-ancestor int/m2 HEAD`). `main` and any branch without that merge still send `GenerateAccessTokenForApp` from `access_token`, and MILESTONES gives every worktree the same `$DEV/home`, so the same Keychain item. Until M3 merges, no tree without the fix runs `wintomac steam library --refresh` on `$DEV/home` (WP-3.1's Accept does): in a new process it sends the POST and the token never logs on again. Those trees use a scratch `WINTOMAC_HOME`, which has its own Keychain scope and no token.

**Not `-- bash -l`, as those notes say.** `with-lock` gives the command its own process group but not the terminal, so an interactive shell stops at its first read and nothing typed runs (tested on a pty, 2026-11-03). Hold the lock with a sleeper instead. Tested on a scratch lock: a command in any shell with the variable set re-enters, one without it waits.

```sh
# Prefix of every shell and every agent command. bash only, for agents too: the USER's login shell is fish, and the agent's Bash tool runs zsh, where `shopt` fails and step 2's `case` stops ignoring case (a lowercase s:\\ would read as library=prefix). USER: run `bash` first in a visible terminal. AGENT: run each block through `bash`, not straight in the tool's shell.
# Each gate below ends the shell with a STOP: line and exit 1 when it fails (in the USER's bash, that bash closes: the stop is the point). After a STOP, run nothing.
cd ~/repo/wintomac-wt/int-m3 || { echo 'STOP: no int-m3 tree; run nothing' >&2; exit 1; }   # sitting 2 runs here (sitting 1 ran in m2-sitting); never from main, whose `steam library --refresh` kills the token
git merge-base --is-ancestor int/m2 HEAD || { echo 'STOP: this tree lacks the int/m2 merge; run nothing' >&2; exit 1; }
DEV="$HOME/Library/Application Support/wintomac-dev"
export WINTOMAC_HOME="$DEV/home" WINTOMAC_DEV_WINE_LOCK="$DEV/wine.lock" CARGO_BUILD_JOBS=6 PATH="$PWD/target/debug:$PATH"
PFX="$WINTOMAC_HOME/prefixes/steam-local-67e29fb3/pfx"; SC="$PFX/drive_c/Program Files (x86)/Steam"; SL="$SC/logs"
L="$WINTOMAC_HOME/steam/library"; A="$L/steamapps"
bound() { perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' "$@"; }

# Build first, before any `wintomac` command: PATH runs target/debug/wintomac, and a binary older than the fix sends the POST that kills the token (crates/wtm-steam/src/auth/mod.rs) on row 13. No other step here builds it.
cargo build -p wintomac-cli || { echo 'STOP: the CLI did not build; run nothing' >&2; exit 1; }
test "$(strings -a target/debug/wintomac | grep -c 'GenerateAccessTokenForApp')" -eq 0 || { echo 'STOP: this wintomac sends the call that kills the token; run nothing' >&2; exit 1; }
test "$(strings -a target/debug/wintomac | grep -c 'has no Steam access token in this process')" -ge 1 || { echo 'STOP: this wintomac predates the token fix; run nothing' >&2; exit 1; }

# Preflight, before the holder (each must pass; the first three are machine-wide: all three fail while an M3 run is alive, with no sitting Wine anywhere, and pass once M3 has stopped):
test "$(cargo xtask locks | grep -c '\.state=free$')" -eq 2
test "$(lsof -w -n -P -d txt -Fpn | grep -cE '^n.*/(ntdll\.so|wineserver)$')" -eq 0
wintomac doctor --leaks
test "$(hdiutil info | grep -c '^image-path')" -eq 0

# Holder, in the background to the end (4 h bound; when it ends, Wine under $DEV ends). It takes about 10 s to start:
cargo xtask with-lock wine --timeout 14400 -- sleep 14400

# Lock line, after the prefix in every shell and agent command while the holder runs. On NOT_OURS repeat it once the holder is up; if it stays, stop (the owner is someone else: take no pid from it, or the CLI re-enters that lock, skips R27 and runs Wine beside it).
O="$DEV/wine.lock.owner"; if grep -qx 'cmd=sleep 14400' "$O" 2>/dev/null && test "$(sed -n '1s/^[0-9]* [0-9]* //p' "$O")" = "$PWD"; then export WINTOMAC_DEV_WINE_LOCK_HELD="$(sed -n '1s/ .*//p' "$O")"; else echo NOT_OURS; fi

# Watcher, once:
mkdir -p "$DEV/sitting"
perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 14400 /usr/bin/log stream --predicate 'process == "WindowServer" AND eventMessage CONTAINS "Clearing datagram"' >> "$DEV/sitting/windowserver.log" 2>&1 &
echo $! > "$DEV/sitting/watcher.pid"
```

## Sitting 1

**1. Keychain, row 11 (~1 min).** USER answers any dialog with "Always Allow"; AGENT records its text. `--force` replaces the installed helper (cdhash `6476920e…`, built before the committed recipe) with the reproducible one (`b768ead5…`, `--check-stable`); never rebuild it after this.

```sh
cargo xtask keyhelper --force && H="$DEV/bin/wtm-keyhelper" S=io.github.dsgallups.wintomac.steam.dev-selftest && printf 'selftest-not-a-token' | bound 120 "$H" put "$S" 0 && test "$(bound 120 "$H" get "$S" 0)" = selftest-not-a-token && bound 120 "$H" delete "$S" 0 && ! bound 120 "$H" get "$S" 0
```

**2. Steam client, WP-2.1 A1–A5 (~15 min), first per MILESTONES.** Run A1 in the background: it blocks until the sign-in ends. Results: `steam-client.md`.

```sh
mkdir -p "$L" && ln -sfn "$L" "$PFX/dosdevices/s:"   # for A5: nothing on this tree maps S:. $L stays empty until A5 is done
wintomac steam client start --show --timeout 600   # A1. USER signs in in Valve's window, QR or Valve's fields, and leaves "Remember me" ticked: A4 and exit criterion 3 need the remembered login, and without it `start` fails needs_user_action. USER says what Steam Guard asked and whether the QR lived through the ~62 s drop
wintomac steam client status | grep -q 'client_state=ready' && grep 'Logged On' "$SL/connection_log.txt" | head -1 | cut -c1-21   # A1, logged_on_s, timestamp only: the rest names the account. head: lines carry the state, so the first one is the logon
test -f "$SC/config/loginusers.vdf" && echo exists                                          # A2, existence only
bash spikes/steam/sample.sh 60 steam-local-67e29fb3                                         # A3, window visible; USER minimises it; run again
wintomac steam client stop && wintomac steam client start --timeout 120 && wintomac steam client status | grep -q ready   # A4, no UI; elapsed_ms is the time to ActiveUser != 0
bash spikes/steam/sample.sh 60 steam-local-67e29fb3                                         # A4, idle -silent
wintomac steam client show --timeout 120   # A5. USER: Settings > Storage > Add Drive > "Let me choose another location", then S:\ itself, not the offered S:\SteamLibrary. Refused: the offered location. Refused too: says Steam's words
wintomac steam client stop && wintomac doctor --leaks
LIBS="$(grep -h '"path"' "$SC/steamapps/libraryfolders.vdf" "$SC/config/libraryfolders.vdf" 2>/dev/null | sort -u)"; printf '%s\n' "$LIBS"   # A5: what the client registered, these lines only
shopt -s nocasematch; case "$LIBS" in
  *'"S:\\"'*) echo library=s-root ;;
  *'"S:\\SteamLibrary"'*) mkdir -p "$L/SteamLibrary/steamapps" && ln -s SteamLibrary/steamapps "$A" && echo library=s-subfolder ;;
  *) mkdir -p "$SC/steamapps" && ln -s "$SC/steamapps" "$A" && echo library=prefix ;;
esac; shopt -u nocasematch
```

**B7–B9 depend on A5, whatever it answers.** Nothing on this tree writes `libraryfolders.vdf` and the provisioned client has no `steamapps`, so the client only sees a folder the USER registered here. wintomac always installs into `$A`, so `$A` must lead to the library the client has. Which row applies is unknown until the USER tries it; every row runs step 3 unchanged.

From `int/m3` with WP-3.1 on, wintomac installs into `steam/library/SteamLibrary/steamapps` itself and registers that folder with a client that does not list it (contract-changes "WP-3.1: M2 sitting 1's items"). The `s-subfolder` link stays in place and is read by nothing, so a tree made by this runbook needs no change.

| `library=` | The client's library | `$A` | `library_accepts_s_drive` | `library_location` |
|---|---|---|---|---|
| `s-root` | `S:\` | the folder itself | `PASS S:\` | `shared` |
| `s-subfolder` | `S:\SteamLibrary` only | link to `SteamLibrary/steamapps` | `PASS S:\SteamLibrary only` | `shared`, root differs from ARCHITECTURE §9.6 |
| `prefix` | its own folder only | link to `$SC/steamapps` | `FAIL` plus Steam's words | `prefix` |

**3. wintomac QR, library, downloads, WP-2.2: rows 12, 13, 15, then B2, B4, B8, B9 (~35 min).** Results: `steam-web.md`.

```sh
test "$(strings -a target/debug/wintomac | grep -c 'GenerateAccessTokenForApp')" -eq 0   # the build gate again, for a sitting resumed here
wintomac steam signin --timeout 300   # row 12, B1. In a terminal the USER can see (the app's Terminal panel or Terminal.app: run `bash`, then the prefix, first), not a hidden agent shell: the QR is drawn there. USER scans it with Steam Mobile
security find-generic-password -s "$(wintomac steam status | sed -n 's/^keychain_service=//p')" > /dev/null && echo token-present   # never -w
test "$(bound 120 wintomac steam library --refresh --count | sed -n 's/^count=//p')" -gt 0      # row 13, B3
bound 300 wintomac steam scan 588430 --manifest-only | tee "$DEV/sitting/scan-588430.txt" && grep -q '^drm=steamworks' "$DEV/sitting/scan-588430.txt"   # B4, WP-2.2 accept
bound 300 wintomac steam scan 356670 --manifest-only; bound 300 wintomac steam scan 967460 --manifest-only   # B4. Record drm= and redists= of all three
bound 1800 wintomac steam install 356670 --downloader steamroom && ls "$A/appmanifest_356670.acf"   # row 15, B7: the first logon with our token
test "$(bound 1800 wintomac steam install 356670 --downloader steamroom | sed -n 's/^downloaded_bytes=//p')" -eq 0   # B7, resume
bound 3600 wintomac steam install 588430 --downloader steamroom && ls "$A/appmanifest_588430.acf"   # B7, WP-2.2 accept
bound 1800 wintomac steam install 356670 --downloader depotdownloader && ls "$A/appmanifest_356670.acf"   # row 14, ONLY if row 15's logon is refused: record the EResult from `detail`. In a terminal the USER can see, as for row 12: the CLI draws DepotDownloader's QR on its stderr, and a hidden shell would wait out the bound with nothing to scan. USER scans it; B6 is the same line for 588430 (bound 3600), no second QR
D=steamroom                                                                                     # depotdownloader if row 14 ran
rm "$A/appmanifest_356670.acf"                                                                  # B8: 588430 is the client-stopped case; 356670's files stay, its acf comes back below with the client running
wintomac steam client start --timeout 120 && wintomac steam status | grep -q '^app_588430=installed$'   # B8, WP-2.2 accept
wintomac steam client show --timeout 120   # B8, B3. USER reads Play on 588430, Install on 356670 and the library count
bound 1800 wintomac steam install 356670 --downloader "$D" | grep -E '^(app_356670|downloaded_bytes)=' && ls "$A/appmanifest_356670.acf" && wintomac steam client status | grep -q 'client_state=ready'   # B8, acf written while the client runs; the files verify, so nothing is fetched, and the client must survive our CM logon. USER watches 356670 for 2 min: seconds to Play
wintomac steam client stop && wintomac steam client start --timeout 120 && wintomac steam client show --timeout 120   # only if it still shows Install; USER reads it again
# B9, window open: USER installs a second small title from the window (no CLI path to steam://install here) and says whether the dialog renders and the download finishes
grep -E '588430|356670' "$SL/content_log.txt" | tail -20                                        # B8: no re-download or verify
wintomac steam client stop && wintomac doctor --leaks
grep -E '"(StateFlags|AutoUpdateBehavior|installdir|buildid)"' "$A"/appmanifest_{588430,356670}.acf   # B7, B8: what the client kept. These keys only: `LastOwner` is a SteamID
```

- **B2, B3's CM count, B4's `oslist`:** no CLI key prints them here. AGENT writes one throwaway test, never committed, over `wtm_steam::auth::jwt::claims`, `SteamroomCm::owned_games` and the PICS `AppInfo`. It reads the token through `wtm-keyhelper` and prints only `aud`'s values (`client`, `web`), the count and `oslist`: never the token, `sub` or any other claim.
- **B3, optional and the USER's alone:** switch the profile to Private and back; AGENT records the count.
- **B8 variants** (`LastOwner 0`, `buildid 0`, title `installdir`, `.DepotDownloader/` left): one at a time. Edit with the client stopped, then `steam client start --timeout 120`, `steam client show --timeout 120`, USER reads Play, `steam client stop`; acf restored after each.

**4. D3DMetal import, row 9 (~2 min, no Wine, may move to sitting 2).** Both DMGs, one command each: `import` takes a single path, so a glob that matches both fails. 3.0 goes first and 4.0 beta 3 last, because the import in use (and what `status` reports) is the newest: 4.0 beta 3 ends up current, and if it will not import, 3.0 stays as the fallback. There is no CLI to go back afterwards (re-importing 3.0 changes nothing), but nothing on this tree runs an import, so that choice waits for the second sitting's canary row. If a DMG asks for a licence agreement its import fails `invalid_input`: record that and carry on with the other. Results: `d3dmetal.md`; `dmg_version` and `import_renderer_id` name both, the one in use first.

```sh
bound 120 wintomac d3dmetal status
G="$HOME/Downloads/Evaluation_environment_for_Windows_games_"
bound 600 wintomac d3dmetal import "$G"3.0*.dmg   # the stable fallback. Each glob must match one file: with a browser's `… (1).dmg` copy beside it, name the file
bound 600 wintomac d3dmetal import "$G"4.0*.dmg   # 4.0 beta 3, last so that it is the one in use
test "$(bound 120 wintomac d3dmetal status | sed -n 's/^imported=//p')" = true && bound 120 wintomac d3dmetal status | grep -E '^(version|renderer)='
test "$(hdiutil info | grep -c Evaluation_environment)" -eq 0
```

**5. Native feel, WP-2.5, with rows 17 and 18 (~20 min, may move to sitting 2).** Client stopped. Results: `native-feel.md`; the row 17 and 18 commands fill both the row and the WP. Each `accept_*` row comes from the gate after its run, which is MILESTONES WP-2.5's pipeline over the saved output, so no extra run.

```sh
wintomac prefix delete s-exe-67e29fb3   # its r1 template has no Mac Driver keys; the next run clones r2 (Option is Alt)
wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --seconds 30 | tee "$DEV/sitting/wp25-keys.txt"   # task 1. USER: left/right Option, left/right Command, Option+F4; again for Cmd+Q. Record the vk codes
grep -Eq 'key +down|xinput_pads_seen' "$DEV/sitting/wp25-keys.txt"   # accept_inputtest_keys. The event lines pad the source, so `key` and `down` are several spaces apart
U="$WINTOMAC_HOME/prefixes/s-exe-67e29fb3/pfx/user.reg"   # edit only with its server gone (doctor --leaks exits 0); no CLI sets these keys here
sed -i '' -e 's/^"LeftCommandIsCtrl"="n"/"LeftCommandIsCtrl"="y"/' -e 's/^"RightCommandIsCtrl"="n"/"RightCommandIsCtrl"="y"/' "$U"
test "$(grep -cE '^"(Left|Right)CommandIsCtrl"="y"$' "$U")" -eq 2   # sed exits 0 on no match; without this the defaults could be recorded as the Command-is-Ctrl result
wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --seconds 30   # task 1 again, with Left/RightCommandIsCtrl
wintomac prefix delete s-exe-67e29fb3   # back to the defaults
wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --seconds 45   # task 2, three runs. USER ends one each with Cmd-Q, Dock > Quit, the close button. `window closed by user` in the output is the WM_CLOSE; `time is up` means none came. Dock icon gone within 1 s? doctor --leaks after each
wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --seconds 30 --rumble   # task 3, with a pad. USER presses A, unplugs, replugs
cargo xtask with-lock gui -- wintomac run --exe testapps/bin/d3d11tri.exe --timeout 60 -- --borderless --frames 3600   # task 4. USER brings it to the front, reads the Game Mode menu-bar item and the Dock icon
wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --mouse --seconds 20 | tee "$DEV/sitting/wp25-mouse.txt"   # row 18, task 5, Retina off. USER moves a fixed distance, circles, then right and left
test "$(sed -n 's/^raw_mouse_events=//p' "$DEV/sitting/wp25-mouse.txt")" -gt 0   # accept_inputtest_mouse
read -r W H < <(osascript -l JavaScript -e 'ObjC.import("AppKit"); var s = $.NSScreen.mainScreen.frame.size; Math.round(s.width) + " " + Math.round(s.height)')   # the screen in points; no Apple event, so no prompt
cargo xtask with-lock gui -- wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --capture --seconds 30 --width "$W" --height "$H"   # task 5, confinement. The cursor is hidden (that is --capture). USER pushes it hard into all four edges and the corners, and says whether the menu bar or the Dock appeared. AGENT reads the `move to x,y` range against W x H
sed -i '' 's/^"RetinaMode"="n"/"RetinaMode"="y"/' "$U"; test "$(grep -c '^"RetinaMode"="y"$' "$U")" -eq 1 && wintomac run --exe testapps/bin/inputtest.exe --timeout 60 -- --mouse --seconds 20   # task 5, Retina on (deltas expected to double); server gone first; the test proves the edit took
wintomac prefix delete s-exe-67e29fb3
wintomac run --exe testapps/bin/audiotest.exe --timeout 120 -- --seconds 60 --volume 10 | tee "$DEV/sitting/wp25-audio.txt"   # row 17, task 6: built-in speakers
test "$(sed -n 's/^underruns=//p' "$DEV/sitting/wp25-audio.txt")" -eq 0   # accept_audiotest_underruns_0 (T12, built-in speakers)
wintomac run --exe testapps/bin/audiotest.exe --timeout 120 -- --seconds 60 --volume 10   # task 6, again on Bluetooth; USER switches the output device mid-run
wintomac doctor --leaks   # accept_no_leaks
```

**6. A-lite, row 19 (WP-1.10, row 24 on `int/m3`, ~25 min) then row 16 (WP-1.7, ~2 min), may move to sitting 2.** End the holder first; these commands take both locks themselves, so from here on the prefix runs without the lock line. USER leaves the Mac alone for the whole run, screen unlocked: `cargo xtask it --fullscreen` has no filter, so row 19 is all of T3 (87 cases, 1,126–1,252 s in WP-1.10, the 50-case canary matrix among them) plus the fullscreen cases. The `native_feel_*` A-lite cases do not come first, so coming back early can spoil their `focus=`. Row 19 runs every case of rows 5–8 on this build (5, 6 and 10 are Done on an earlier one, 7 and 8 are pending). A failing case is re-run with its own row's command.

```sh
kill -TERM "$WINTOMAC_DEV_WINE_LOCK_HELD"; unset WINTOMAC_DEV_WINE_LOCK_HELD   # or Ctrl-C in the holder's shell; keep the M3 teams stopped
cargo xtask it --fullscreen && wintomac doctor --leaks                                       # row 19 (WP-1.10)
WTM_IT_RUN=attended-r30 cargo xtask it -- -E 'test(/wined3d_gl/) | test(/^canary_sik_d3d9_wined3d(_32)?$/)'; cut -f1,7 "$DEV/it/attended-r30/canary-results.tsv"   # row 16 (WP-1.7)
```

## Second sitting: WP-2.3 C1–C8, D1–D6, then the D3DMetal canaries (~45 min)

Runs from `int-m3` (the prefix above), which has WP-3.1 and WP-3.2, the `int/m2` merge and a planner that sees the D3DMetal import (`interim.rs`). The bullets below are why sitting 1's `m2-sitting` tree could not run it (checked 2026-11-03); only the canary row's bullet still holds on `int-m3`. Both sign-ins persist, so nothing is rescanned; only the code moved.

- On `m2-sitting`: `wintomac run steam:588430` exits 1, `error=not_found`, even once installed. `run --exe … --prefix steam-local-…` is refused (`unsupported`). So C1, C2, C5–C8 and D1 need WP-3.1 and WP-3.2 merged (WP-3.9 already is, on `int/m3`). M2 exit criteria 4 and 6 and the `cloud_direct_spawn:` gate wait for them. C3, C4 and D2–D5 could run here (`run --exe`, Play in Valve's window), but they compare against C1, so they move with it.
- D6 needs the same merge: this tree has no CLI that runs a `RedistStep`.
- `wintomac canary --renderer d3dmetal` exits 1, `error=not_found`: `tests/wine/expectations.toml` has no D3DMetal row, on `int-m3` too. On `m2-sitting` the planner also did not see an import; on `int-m3` it does, so `run --exe … --renderer d3dmetal` reaches it (queue row 41). No user is needed for this part.
- C2 and C3 run in `s-exe-67e29fb3` through `run --exe`: there is still no CLI path that runs an exe in the Steam prefix (`--prefix steam-local-…` is refused `unsupported`), and `run --exe` sets no `SteamAppId`. Record that beside them in `steamworks.md`.

Then follow the checklist, C1 to D6 in order: same prefix, the preflight, a new holder, the lock line, a new watcher, client `-silent`. A step the account cannot do is `NOT_RUN` plus the reason: C6 without a SteamStub title, D4 without a free title with free DLC. The `accept_*` rows of `steamworks.md` come from these lines, MILESTONES WP-2.3's accept with one correction: `outcome.json` is pretty-printed, so its literal `"game_mode":"on"` never matches and the gate here allows the space.

```sh
f="$DEV/sitting/c1-588430.txt"; cargo xtask with-lock gui -- wintomac run steam:588430 --timeout 300 -- -screen-fullscreen 1 > "$f"; echo "rc=$?"   # C1. USER clicks the window once (the CLI does not activate it), plays briefly with clicks, then quits in-game. -screen-fullscreen is Unity's flag, unverified on this title
test "$(sed -n 's/^renderer=//p' "$f")" = dxmt-0.80 && test "$(sed -n 's/^outcome=//p' "$f")" = clean_exit && test "$(sed -n 's/^game_mode=//p' "$f")" = on   # accept_run_588430, accept_outcome_game_mode_on: this run's own lines, where a glob over outcome.json would pass on any older session
f="$DEV/sitting/c5-356670.txt"; cargo xtask with-lock gui -- wintomac run steam:356670 --timeout 120 > "$f"; echo "rc=$?"   # C5, under the GUI lock: it may go fullscreen
test "$(sed -n 's/^renderer=//p' "$f")" = wined3d-gl && grep -Eq '^outcome=(clean_exit|stopped_by_user)$' "$f"   # accept_run_356670, with the USER's word that it drew: a frozen game passes this too
grep -Eq '^cloud_direct_spawn: (synced|not_synced)' docs/design/supervised/steamworks.md   # after D1. This only matches typed text: write the line from D1's measured counts (cloud_log.txt lines for 588430 and remotecache.vdf's time and size, metadata only), never by hand
wintomac doctor --leaks   # accept_no_leaks, after the last step
```

WP-2.4's rest, no USER, once the canary row lands (results in `d3dmetal.md`):

```sh
bound 1800 wintomac canary --renderer d3dmetal --json > "$DEV/m2-d3dmetal-canary.json"; echo "exit=$?"   # task 2: d3d12tri, d3d11tri; d3d12tri32 is not applicable (D3DMetal is x64 only, so the planner runs another renderer: record which); verdicts, FAIL rows are data, not a gate
test "$(hdiutil info | grep -c Evaluation_environment)" -eq 0
```

Task 3: if `WINEDLLPATH_D3DMETAL` alone does not load D3DMetal (`+loaddll`), test the runtime-clone variant and record the strategy the catalog must use (`winedllpath_d3dmetal_loads`, `install_strategy`). `run --diagnostics` does not set `loaddll` on this tree (`LaunchRequest::options` leaves it false), so check that first.

## Afterwards (AGENT)

```sh
# The prefix, plus the lock line if the holder still runs (NOT_OURS is expected here once step 6 has ended it).
wintomac steam client stop && wintomac steam client status | grep -q '^client_state=stopped$' && wintomac doctor --leaks   # stop first: the last step may leave the client running
kill "$(cat "$DEV/sitting/watcher.pid")"
test -z "${WINTOMAC_DEV_WINE_LOCK_HELD:-}" || kill -TERM "$WINTOMAC_DEV_WINE_LOCK_HELD"; unset WINTOMAC_DEV_WINE_LOCK_HELD
# Some seconds later, once it has released (each must pass):
test "$(cargo xtask locks | grep -c '\.state=free$')" -eq 2
test "$(lsof -w -n -P -d txt -Fpn | grep -cE '^n.*/(ntdll\.so|wineserver)$')" -eq 0
```

Tell the M3 teams they can resume. Sitting 1's results were appended to `int/m2`'s queue and committed on `int/m2`, naming the WP beside each row (`19 (WP-1.10)`), because row numbers differ on `int/m3` (19 is WP-3.4 there, and WP-1.10 is row 24). Sitting 2 runs from `int-m3`: append its results to that tree's queue and supervised docs under `int/m3`'s row numbers (row 40, row 41), and commit them on `int/m3`, only when the user or the orchestrator asks (CLAUDE.md hard rule 8). The user stays signed in: no `steam signout`. Never leave the Wine client running.

- **After sitting 1:** `downloader.default` (B7) and `library_location` (A5) in `catalog/steam.toml`. Nothing reads `library_location` on this tree, so `library=prefix` or `library=s-subfolder` also needs a `docs/design/contract-changes.md` entry for the library code. Until that lands `$A` stays a link: sitting 2 relies on it, so leave it.
- **After sitting 2:** `cloud.default` in `catalog/steam.toml` (D1–D3) and the D3DMetal rows of `catalog/selection.toml` (WP-2.4).
- **Still open for WP-2.1, not a sitting task:** its product fix, a lock-keeper process that holds `wine.lock` until the wineserver exits (contract-changes "WP-1.8b" item 6). WP-2.1 cannot close without it. Those notes and MILESTONES WP-2.1 still prescribe the interactive shell that "One lock for the whole sitting" rejects; correct them with that fix.
