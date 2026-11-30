# Supervised results: Windows Steam client (WP-2.1)

- **Owner:** WP-2.1. Filled in the M2 sitting; steps A1–A5 of `docs/design/checklists/steam-attended.md`, order in `sitting-runbook.md`.
- **Filling it in:** replace each `TBD` with `PASS` or `FAIL` plus the number, or with the value named. `library_accepts_s_drive` and `library_location` come from the `library=` table in `sitting-runbook.md`. Never paste a token, an account name, a SteamID or a line of `config.vdf`, `loginusers.vdf` or `account.config`.
- **Done when:** `test "$(grep -c '^[a-z0-9_]*: TBD$' docs/design/supervised/steam-client.md)" -eq 0` (M2 exit criterion 1).

Provisioned before the sitting (2026-11-03, no login): prefix `steam-local-67e29fb3`, client build 1792618285, `provision` 51.2 s to `login_required`, a second run without the override 9.8 s.

## A1: sign-in in Valve's window

logged_on_s: PASS 38 (19:05:59 start to 19:06:37 logon, the user's sign-in time included; Valve's window, on the launch alias, see below)
qr_survives_cm_drop: NOT_RUN: not observed. The user saw no drop: the run that signed in reached ready in 41 s, inside the ~62 s window, and the earlier runs were not used to sign in
steam_guard_path: QR scan and approval in Steam Mobile, nothing else asked (user, 2026-11-04)

## A2: readiness signal

active_user_nonzero: PASS (`client_state=ready`, the client's own readiness gate)
loginusers_vdf_exists: PASS (existence only)

## A3: idle cost (CPU %, footprint MB)

idle_window_visible: cpu 72.0 %, footprint 3527 MB (windows on screen, 60 s, store page animating)
idle_window_minimised: cpu 7.6 %, footprint 3146 MB

## A4: relaunch with `-silent`

silent_relaunch_no_ui: PASS (no on-screen Wine window after `start`)
silent_active_user_s: PASS 11.4 (elapsed_ms 11417, later runs 11415 and 11511)
idle_silent: cpu 25.2 %, footprint 2725 MB (the 60 s straight after start, so not settled)

## A5: library folder outside the prefix

library_accepts_s_drive: PASS S:\SteamLibrary only (the user picked `S:\`; the client registered `"S:\\SteamLibrary"` and made that folder)
library_location: shared, root differs from ARCHITECTURE §9.6 (`$A` is a link to `SteamLibrary/steamapps`; library 0 is `C:\\Tools\\Launcher.exe`)

## Accept (MILESTONES WP-2.1)

accept_show_ready: PASS (`client_state=ready`, 441 ms)
accept_stop_start_ready: PASS
accept_stop_no_leaks: PASS (leaks=0 after every stop)

## Stability during the sitting (checklist E)

client_runtime_min: about 15, four runs, longest about 5
peak_footprint_mb: 3527 (2.2 GB budget in spike 03 was measured at the login window)
clearing_datagram_flood: none sustained: 90 lines in 80 min across the whole machine, most from other cids; worst one cid 8 lines in one second, 18:37:51

## Found in the sitting: the black window

Valve's window was solid black on the provisioned client (`CGWindow` capture at 1400x880, pure black, and what the user saw). Spike 03 had only ever confirmed the page through DevTools `Page.captureScreenshot`, never on the visible window.

- **Measured black:** the catalog flags, no flags, `-cef-single-process`, `-cef-in-process-gpu`, `-cef-verbose-modules "x=0 --in-process-gpu"`, `GPUAccelWebViewsV3=1` with and without `-no-cef-sandbox`, `SDL_RENDER_DRIVER` software, opengl and vulkan, `SDL_FRAMEBUFFER_ACCELERATION=software`, and wine-devel 11.21.
- **Measured drawing:** `C:\Tools\Launcher.exe\steam.exe`, a symlink to the install. Sikarugir 11.0_1's kernelbase appends ` --in-process-gpu` to a process whose path holds `\Tools\Launcher.exe`, and the webhelper log shows the switch. Sign-in, the library, the store and the install dialog all drew.
- **Likely mechanism [I]:** the compositor runs in the GPU process and its GDI blits into the browser process's window are lost, because Wine's window surfaces are per-process.
- **Not measured on the alias:** a fresh `-overridepackageurl` provision. Details and what must follow: `docs/design/contract-changes.md`, "M2 sitting 1".
