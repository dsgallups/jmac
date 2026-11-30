# Supervised results: native-feel manual checks (WP-2.5)

- **Owner:** WP-2.5. The user's hands, on `inputtest.exe`, `audiotest.exe` and a shim game; order in `sitting-runbook.md`.
- **Filling it in:** replace each `TBD` with `PASS` or `FAIL` plus the number, or with the value named; `NOT_RUN` plus the reason for hardware that is not there.
- **Done when:** `test "$(grep -c '^[a-z0-9_]*: TBD$' docs/design/supervised/native-feel.md)" -eq 0` (M2 exit criterion 1).

## Task 1: keyboard (`vk` codes)

vk_defaults_option_alt: PASS left Option: vk 0x12 Alt, scan 0x38, ext 0. No right Alt seen in the log (ext 1 never appears), so right Option is unmeasured
vk_defaults_command: no key event at all with the defaults, left or right
vk_command_is_ctrl: PASS left: vk 0x11, scan 0x1d, ext 0; right: vk 0x11, scan 0x1d, ext 1; Cmd+Q arrives as Ctrl+Q (vk 0x51)
option_f4: delivered: sysdown vk 0x73 with LAlt. The window stayed open because `inputtest` swallows WM_SYSKEYDOWN (src line 508), so this says nothing about a game; retest on one that passes it to DefWindowProc
cmd_q: FAIL: nothing happens, twice, window focused, no key event and no WM_CLOSE

## Task 2: quitting a shim game

close_cmd_q_wm_close: FAIL: `time is up` on both runs
close_dock_quit_wm_close: the app quits (clean_exit, 5.0 s after the window appeared) but no `window closed by user` line, so no WM_CLOSE reached the window
close_window_button_wm_close: PASS `window closed by user`, clean_exit
dock_icon_gone_ms: < 100 (polled every 100 ms: process and Dock entry went in the same sample, Dock Quit and close button)
close_leaks: PASS leaks=0 after every run

## Task 3: pads

xinput_pads_seen: NOT_RUN: no pad at this sitting
directinput_devices: NOT_RUN: no pad at this sitting
hot_plug: NOT_RUN: no pad at this sitting
duplicates_sdl_iohid: NOT_RUN: no pad at this sitting
rumble: NOT_RUN: no pad at this sitting

## Task 4: what the user sees

game_mode_menu_bar_item: PASS read as on by the user; the session recorded `game_mode=on`
dock_icon: PASS present, read by the user

## Task 5: mouse

`cursor_confinement_fullscreen` is the `--capture` run at screen size, a titled window as large as the screen, because `inputtest` has no fullscreen mode. Say so in the value, with the `move to` range against the screen size and whether the menu bar or the Dock appeared.

mouse_deltas_retina_off: PASS 1487 raw events, net dx 1353, dy 215 (the first two runs logged 0: the user had not moved, and `accept_inputtest_mouse` passed them anyway, see below)
mouse_deltas_retina_on: 1126 raw events, net dx 1390, dy 321. Net sums of a hand-moved path, so they neither show nor rule out the expected doubling
cursor_confinement_fullscreen: PASS titled window at screen size, not true fullscreen: `move to` x 5..1727, y 0..1051 of 1728x1117, 824 raw events; the user saw neither the menu bar nor the Dock come up. y never reached the bottom 66 points
raw_input: PASS (WM_INPUT deltas in all moved runs)
recipe_knob_needed: NOT_RUN: needs a real game

## Task 6: audio

audio_speakers_latency_underruns: NOT_RUN on the speakers: the user was probably on AirPods (said afterwards), so the 210 ms and underruns 0 over 60 s below are Bluetooth, not built-in speakers
audio_bluetooth_latency_underruns: PASS probably AirPods: latency 210 ms, underruns 0, 60 s, 48 kHz stereo float, sounded clean
audio_output_hot_swap: NOT_RUN: optional

## Accept (MILESTONES WP-2.5)

accept_inputtest_keys: PASS
accept_inputtest_mouse: PASS, but the gate only looks for the key, so it also passed two zero-movement runs; the evidence is `mouse_deltas_retina_off`
accept_audiotest_underruns_0: PASS (the CLI exits 1, outcome=no_window, because `audiotest` has no window; the gate reads underruns)
accept_no_leaks: PASS
