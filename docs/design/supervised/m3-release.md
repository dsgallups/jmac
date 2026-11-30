# M3 release: the downloaded-copy flow (WP-3.8, attended)

- **Proves:** M3 exit criterion 10 (ARCHITECTURE §24 "First run of a downloaded copy"; risks R15, R28): what a person sees when they download the release zip with a browser and open it, and whether jmac's translocation detection and its "Drag jmac to Applications" note work on this Mac, and that the user's own drag in Finder ends the translocation. jmac never moves itself (WP-4.5.8).
- **Status:** **run once, 2026-11-29, on 0.4.0 as it was then** (it still had a "Move to Applications" button; see "Results"). That run is why the self-move was removed. **A second pass on the fixed build is owed** (steps 7 to 9 as written below). It needs an attended window (a browser download, Gatekeeper's dialog, System Settings ▸ Privacy & Security ▸ Open Anyway, and the user's password or Touch ID for it). Queued as `docs/ATTENDED_QUEUE.md` row 21 (WP-3.8).
- **Runnable when:** the user asks for a release build (`cargo xtask release`; agents never run it on their own). The note is wired: `app_location` and the start-up sheet (`app/src/lib/components/MoveSheet.svelte`).
- **Never:** agents never add or strip the quarantine attribute (`xattr -d`/`-w com.apple.quarantine`), never click "Open Anyway" or type the password, and never build a DMG.

## Unattended coverage already in place

| What | Where |
|---|---|
| Detection with `SecTranslocateIsTranslocatedURL` resolves on this macOS; local copies are never translocated; the note never shows for a non-translocated copy; a translocated one always gets "Drag jmac to Applications", with or without a known original | `cargo nextest run -p wtm-sys -E 'test(translocation_)'` |
| A copy zipped with `ditto -c -k --keepParent` and unzipped locally verifies `--strict`, has no quarantine, is not translocated and gets no note | `cargo nextest run -p wtm-it -E 'test(release_)'` |
| Packaging on a fake app: inside-out signing order, `codesign --verify --deep --strict`, the zip, `SHA256SUMS` (`shasum -c`), the unzipped copy re-verified; no DMG target accepted | `cargo nextest run -p xtask -E 'test(release_)'` |
| The update check: off with no release location (nothing sent; unit tests build that way, while the shipped app reads GitHub Releases on the repository DECISIONS names, 2026-11-04 and 2026-11-27), a 404 is "Couldn't check for updates" (WP-4.5.2, G32), "Check now", the daily throttle and off switch, the notice, GitHub's release list through a local fake server, a request with no identifiers | `cargo nextest run -p wintomac-core -E 'test(update_)'` |

## Procedure (attended, ~15 min)

From the `int-m3` tree, in bash, with the user present. Nothing else runs on the Mac. Until M3 merges, not from the main checkout: there `cargo xtask release` is still WP-0.1's stub (exit 3).

```sh
cd ~/repo/wintomac-wt/int-m3 && git merge-base --is-ancestor int/m2 HEAD
set -o pipefail   # step 1 pipes the build through tee
DEV="$HOME/Library/Application Support/wintomac-dev"
# 1. The release build (the user asked for it in this window).
cargo xtask release | tee "$DEV/attended/m3-release-build.txt"
REL="$(sed -n 's/^release=//p' "$DEV/attended/m3-release-build.txt")"; test -f "$REL"
# 2. Serve the zip on loopback only, bounded to 20 minutes (Python with -I, CLAUDE.md hard rule 3).
DIR="$(dirname "$REL")"
perl -e 'alarm shift; exec { $ARGV[0] } @ARGV or die "exec failed: $!\n"' 1200 \
  /usr/bin/python3 -I -m http.server 8765 --bind 127.0.0.1 --directory "$DIR" &
SERVER=$!
echo "open http://127.0.0.1:8765/$(basename "$REL") in Safari"
```

3. **The user** opens that URL in Safari and downloads the zip (Safari quarantines it, and may unzip it into `~/Downloads` by itself). If it did not, the user double-clicks the zip in `~/Downloads`.
4. **The user** double-clicks `~/Downloads/wintomac.app`. Record the dialog's exact title and buttons (`gatekeeper_prompt:`; macOS 15+ shows "Apple could not verify…" with Done / Move to Trash, and no Open button).
5. **The user** opens System Settings ▸ Privacy & Security, clicks "Open Anyway" for wintomac, confirms with the password or Touch ID, and confirms the second dialog. Record whether wintomac then starts (`open_anyway:`).
6. While it runs, in the terminal (read-only probes, no change to any file):
   ```sh
   APP_PID="$(pgrep -f 'wintomac.app/Contents/MacOS/wintomac-app' | head -1)"
   ps -o command= -p "$APP_PID"                                  # AppTranslocation/<uuid>/d/… when translocated
   xattr -p com.apple.quarantine "$HOME/Downloads/wintomac.app"   # the flags Safari and Open Anyway left (read only)
   ```
   Record `translocation_detected:` (PASS when the path is under `AppTranslocation` and jmac shows the note, or when the path is not translocated and no note shows; FAIL otherwise).
7. **The note.** Record whether "Drag jmac to Applications" shows at the top of the window (`translocation_prompt:`) and its wording: the text "jmac is running from a temporary place macOS picked for downloaded apps. Quit jmac, drag it into your Applications folder in Finder, then open it from there.", and the buttons "Not Now" and "Show in Finder". There is no "Move to Applications" button. **The user** clicks "Show in Finder": Finder shows `jmac.app` in `~/Downloads`. Record any macOS prompt that click raises, with its text.
8. **The user's drag.** **The user** quits jmac with Cmd-Q, drags `jmac.app` from Downloads straight into Applications in Finder (not by way of a folder iCloud may sync), and opens it from there. jmac moves nothing itself. Record `move:` (`/Applications/jmac.app` exists and `~/Downloads/jmac.app` is gone) and `relaunch_not_translocated:` (`ps -o command=` of the new pid has no `AppTranslocation`). Record whether macOS showed Gatekeeper's dialog again.
9. The copy opened from `/Applications` shows no note, and neither does a second start (`second_start_no_prompt:`). If the note still shows there, the user follows the README: quit, drag `jmac.app` out of Applications into another folder such as Downloads, drag it back, open it; record that this was needed.
10. Clean up. **The user** quits wintomac with Cmd-Q (no `osascript` quit: an Apple event from the terminal can raise an Automation prompt, and the quit should be the user's gesture), then:
   ```sh
   kill "$SERVER" 2>/dev/null; wait "$SERVER" 2>/dev/null
   test "$(pgrep -f 'wintomac.app/Contents/MacOS/wintomac-app' | grep -c .)" -eq 0   # nothing left running
   ```
   The user decides whether to keep `/Applications/wintomac.app` (it is a release build with the production data root, `~/Library/Application Support/wintomac`, which this check does not otherwise touch). Agents never strip the quarantine flags left on it.

## Results

Each key is `PASS` or `FAIL` with the evidence on the line below it.

Run of 2026-11-29, 09:50 to 10:18, macOS 27.2.1: the 0.4.0 zip built from 5dcb10f, served on loopback and downloaded with a browser, in the user's own account, on a Mac with no jmac data (a true first run). That build still offered "Move to Applications"; the keys record what it did. The same run's onboarding, Steam sign-in, game window, Copy Diagnostics and quit are in `$DEV/sitting/m4_5/day-2026-11-29/notes.md`. **Owed: a second pass on the fixed build**, where steps 7 to 9 are the note and the user's drag.

gatekeeper_prompt: PASS
09:54: title "“jmac.app” Not Opened", text "Apple could not verify “jmac.app” is free of malware that may harm your Mac or compromise your privacy.", buttons "Move to Trash" and "Done" and a "?" help button; no Open button.
open_anyway: PASS
09:55: after Done, Privacy & Security ▸ Open Anyway and the user's authentication, jmac started; the quarantine flags on `~/Downloads/jmac.app` went from `0081` to `00c1` (macOS's change). The wording of the Open Anyway row and of its confirmation was not captured.
translocation_detected: PASS
`ps`: `…/T/AppTranslocation/<uuid>/d/jmac.app/Contents/MacOS/wintomac-app`, and the app showed its prompt.
translocation_prompt: PASS
09:56, 0.4.0's wording: "Move jmac to Applications?" with "Not Now" and "Move to Applications". The fixed build shows "Drag jmac to Applications" instead (step 7); not yet seen attended.
move: PASS for the file move by 0.4.0's Move button
09:57: `/Applications/jmac.app` exists, `~/Downloads/jmac.app` is gone, the moved copy verifies (`codesign` rc 0). Whether macOS asked for access to Downloads was not reported.
relaunch_not_translocated: FAIL, which is why the self-move was removed
09:57:59: the reopened process still ran from `…/T/AppTranslocation/<uuid>/d/jmac.app/`; the moved copy kept `com.apple.quarantine` `00c1` (jmac never touches it). 0.4.0 then showed "Drag jmac to Applications" for a copy that was already there.
second_start_no_prompt: PASS after the user's own Finder move
09:59 to 10:00: the user quit jmac, dragged the bundle out of Applications and back in Finder and opened it: the flags went `00c1` to `01c1`, the process runs from `/Applications/jmac.app/Contents/MacOS/wintomac-app`, no AppTranslocation mount is left, and the window shows "Welcome to jmac" with no move box.
focus: the user at the Mac
Every step was the user's own, 09:50 to 10:18.

What the run measured: a move the app makes itself does not end translocation; a move the user makes in Finder does (macOS then sets flag bit `0x0100`). The round trip went by way of the Desktop, which iCloud syncs on that Mac, and left `com.apple.FinderInfo` and a file-provider attribute on the bundle, so `codesign --verify --deep --strict` now complains about it (the plain verify passes and the app runs). Hence the README's "another folder such as Downloads".
