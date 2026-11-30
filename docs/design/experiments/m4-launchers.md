# M4 experiment: third-party launchers in a Wine prefix (WP-4.6 task 8)

Owner: WP-4.6 (Team Steam). Attended row 65. **Status: NOT_RUN.** The EA app and Ubisoft Connect
installers are not approved for download (the user's U1 decision of 2026-11-09 excludes them), and
the spike needs the user to log in to the launcher. Nothing below has been measured; each `TBD` line
is filled when row 65 runs. No product code depends on this file: it decides whether M6+ adds an
experimental launcher recipe.

## What is known before the run (research 4.6-R)

- **Detection ships without the spike.** `catalog/launchers.toml` carries the markers: EA app
  `link2ea://` / `steam2ea://` launch entries (Proton, SKIF) and `EAappInstaller.exe`; Ubisoft
  Connect's installers and `uplay_r1` / `upc_r2` loaders, vetoed by `-upc_ucs_mode` /
  `-uplay_steam_mode` (Ubisoft Connect Services titles need only an account); the Rockstar Games
  Launcher's installer and the `PlayRDR2.exe` / `PlayGTAV.exe` launch entries; no Battle.net Steam
  marker exists. Titles that match show "Needs <launcher>" and count in
  `steam library --filter needs-launcher`.
- EA titles' Steam launch entry is a URL, never a file: wintomac never launches it as one.
- Proton sets the EA app up "from prerequisites on the next run" (the depot install script), and
  applies EA launcher workarounds when the command line starts with `link2ea://`.

## The run (row 65), when approved

Preconditions: the user approves one installer download (EA app *or* Ubisoft Connect, from the
vendor's own URL only, into `$DEV/downloads` only), a window when the user can log in, the Wine
lock, a scratch data root. Before the installer runs, its sha256 is pinned in a `catalog/` entry
(hard rule 3; the vendor publishes no digest, so the pin is trust-on-first-use and its comment
says so), and the file is checked against that pin before every use. This file only cites the
pin.

1. `cargo xtask with-lock wine -- …`: a scratch prefix from the template (`$DEV/it/<run>`), the
   installer, checked against its `catalog/` pin, run windowed with a 30-minute deadline; then
   `WINEPREFIX=<that prefix> <runtime>/bin/wineserver -k` (or `wintomac doctor --kill-leaks` where
   that cannot run) and `wintomac doctor --leaks`, which must report `leaks=0`.
2. The launcher started windowed; the user logs in (never an agent).
3. Recorded below, one line each, then the prefix deleted.

## Results

```text
launcher: TBD                      # ea-app | ubisoft-connect
installer: TBD                     # file name, size, date, and the catalog/ entry that pins its sha256 (TOFU)
runtime: TBD                       # runtime id and renderer the prefix used
install_exit: TBD                  # the installer's exit code and how long it took
cef_window_draws: TBD              # yes | black | blank; CEF flags tried
login_ui: TBD                      # yes | no; what the user saw
dependencies: TBD                  # redistributables or services it installed or asked for
background_services: TBD           # processes left after the window closed
leaks_after_kill: TBD              # doctor --leaks count after wineserver -k
verdict: TBD                       # recipe-candidate | not-viable | needs-more
```

## Decision this feeds

- `recipe-candidate`: M6+ may add an experimental recipe that installs and starts the launcher in
  the title's own prefix (never in the Steam prefix), behind the experimental toggle.
- `not-viable`: titles keep the "Needs <launcher>" badge and the filter; nothing else changes.
