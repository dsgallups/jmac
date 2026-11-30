# Attended window, run 2 (2026-11-02)

The second attended-lite window re-ran the rows that run 1 left as FAIL or INCONCLUSIVE, with the run-1 fixes F1–F3 in place. The user re-approved the window after the screen had locked once; the Mac was unlocked and free. One agent ran the rows. Each row ran alone, under the locks, with a hard deadline. After each row came `wineserver -k` for the row's prefixes and `wintomac doctor --leaks`, both under the wine lock.

- **Host:** Apple M4 Max, macOS 26.6.2 (25G83), on AC power. Display sleep was held off by the orchestrator's `caffeinate` and this run's own `caffeinate -dimsu -t 5400`. The screen was unlocked before and after every row (`screen_locked_before=0`, `screen_locked_after=0` in each `meta.txt`).
- **Code:** branch `fix/attended-1` at `18c99ef` (the F1–F3 fixes on top of `attended/run-1`), worktree `~/repo/wintomac-wt/fix-attended-1`. The "Before the window" preamble ran with this worktree as the repo path: `cargo build -p wintomac-cli`, `cargo xtask testapps` (18 programs), and the `wtm-it` fullscreen tests, `handoff_probe` and `frontmost-host` built ahead of the window.
- **Scope:** rows 10, 5 and 6, in "Run all" order. Not run:
  - row 8, because WP-1.7 is not merged into `int/m1` (`git branch --merged int/m1 | grep wp/1.7` was empty before and after the rows), so no merge or rebuild was made;
  - row 7, which was not in this window's scope (its "Rerun with rows 5 and 6" note stays open);
  - rows 9 and 11–15, as in run 1.
- **Evidence:** `$DEV/attended/run-2/row-<n>/` with `$DEV = ~/Library/Application Support/wintomac-dev`. Each row directory holds:
  - `meta.txt`: command, start and end, rc, screen lock and frontmost app before and after;
  - `prewait.txt`: how long the row waited for the other workflow's wine lock before it started;
  - `run.out`: the command's full output;
  - `front-samples.txt`: the frontmost app every 0.5 s while the row ran;
  - `unified.log` (and, where noted, `gamepolicyd-unified.log`, `activation-unified.log`, `windowserver-connections.log`): unified-log excerpts;
  - `doctor-leaks.txt` and `locks-after.txt`;
  - `case/`: a copy of the case directory without its prefixes (rows `5-keep` and 6).
- **Another workflow was running.** The M1 build workflow ran Wine cases from the `wp-1.2` and `wp-1.7` worktrees. Rows 10 and 6 each waited for its wine lock first (160 s and 135 s). Every row and every leak check held `$DEV/wine.lock`, so the two never overlapped.

## Results

| Row | Check | Verdict | focus= | Key numbers |
|---|---|---|---|---|
| 10 | `wtm-sys` hand-off probe | **PASS** | `frontmost` | The probe (pid 51987, launched with `open`) was frontmost at once (`self_frontmost_ms=0`) and still frontmost at the hand-off (`self_frontmost_at_handoff=1`). Calculator (pid 51992) was started through LaunchServices (`launched_via=launchservices`, 52 ms). `handoff=Ok(HandOff { target: 51992, yielded: true, activated: true })`, and Calculator was frontmost at the first check (`target_frontmost_ms=0`). The hand-back was not exercised (see below) |
| 5 | Product DirectShim identity + FullScreenGrant | **PASS** | `user-active-elsewhere`. Expected: this case never activates the shim. Not asserted | Shim pid 52537 (rerun 53477). lsappinfo `io.github.dsgallups.wintomac.it.d3d11tri-wp15` / "WP15 d3d11tri". `Found game … labelReason=infoPlist`. `FullScreenGrant` to the shim pid +206 ms (rerun +208 ms). Renderer `dxmt-0.80`, FL 11_1, `clean_exit` 0. Rerun frame times: 300 frames at 1728x1117, 125.3 fps, p50 8.306 ms, p99 10.036 ms. Game Mode `paused` → `off`. 0 leaks |
| 6 | Product A-lite Game Mode `on` | **PASS** | `frontmost` (host). The shim was frontmost in 9 of 9 samples from 22:00:13.3 to 22:00:17.7, and no other app took focus | Shim pid 59032 = the host's `target_pid` = `game.pid`. `FullScreenGrant` +185 ms, `FrontmostGrant` +584 ms, `ConsoleModeGrant` +585 ms. `Game mode status is now on` **+586 ms** after `Found game`, 401 ms after `FullScreenGrant` and 2 ms after `FrontmostGrant`. T5's latency half holds: `on` came 10 ms after the shim became frontmost, the later of fullscreen and frontmost. T5's hitch half (≤ 350 ms) was not measured, because there is no Metal HUD log; the app's own longest frame interval was 17.6 ms. It stayed `on` for 4.69 s, until the game's fullscreen window went away. Renderer `dxmt-0.80`, FL 11_1, 600 frames, 118.2 fps, p50 8.343 ms, p99 16.652 ms, `clean_exit` 0. 0 leaks |

After the window:

- `wintomac doctor --leaks` after each row: `leaks=0`, `doctor_rc=0`, `wine_alive=0` at that moment.
- `cargo xtask locks` after the rows: `gui.state=free`. The wine lock was **held by the other workflow** (`wp-1.7`, its `canary.sh`, then a `review17-home` case). The runner also reported 9 live Wine processes from that workflow's `$DEV/it/review17-home`. That observation is not in the evidence directory, whose `final/afterwards.txt` (22:04:50) records `wine_alive_total=0`, `mine_alive=0` and `lsregister_mine=0`. **None came from this run.** No process mentions `attended-run-2`, and none is `handoff_probe`, `frontmost-host` or Calculator.
- LaunchServices: one registration was left. It belonged to row 5's passing run, `$DEV/it/attended-run-2-row5/…/shims/d3d11tri-wp15-67e29fb3.app`, and was unregistered by hand with `lsregister -u`. 0 registrations from this run remain. The cause is described below.

## Evidence lines

### Row 10: `WTM_ATTENDED=1 cargo run -p wtm-sys --example handoff_probe`

As in run 1, the command ran inside `cargo xtask with-lock gui --timeout 600 -- cargo xtask with-lock wine --timeout 300 --`. That way no Wine or fullscreen run of the other workflow could take focus during it. 21:54:23–21:54:39, rc 0:

```text
frontmost_before=669
probe_pid=51987
can_yield=1
self_frontmost_ms=0
target_pid=51992
launched_via=launchservices
target_launched_ms=52
self_frontmost_at_handoff=1
handoff=Ok(HandOff { target: 51992, yielded: true, activated: true })
target_frontmost_ms=0
focus=frontmost
target_ended=terminated
handback=skipped (the probe did not get the front back)
handback_ms=
verdict=PASS
21:54:24.959 WindowServer 1477f3[CreateApplication]: … (handoff probe) connectionID: 1477F3 pid: 51987
21:54:24.961 WindowServer 1477f3[SetFrontProcess]: … Making … (handoff probe) the front process
21:54:25.183 WindowServer 1368eb[CreateApplication]: … (Calculator) connectionID: 1368EB pid: 51992
21:54:25.262 WindowServer 1368eb[SetFrontProcessWithInfo]: CPS: The requested process (pid = 51992) presents 0 windows … Denying the request.
21:54:25.275 WindowServer 1477f3[SetFrontProcessWithInfo]: … Making … (Calculator) the front process
21:54:28.636 WindowServer 1477f3[SetFrontProcessWithInfo]: CPS: The requested process (pid = 51987) presents 0 windows … Denying the request.
front-samples: Claude ×3, handoff probe ×1, Calculator ×1, Claude ×24
```

- **Verdict: PASS.** `wtm_sys::activation::hand_off` ran from the frontmost probe and made Calculator frontmost. Its request came from the probe's own WindowServer connection (`1477f3`), and it succeeded the first time, 92 ms after Calculator's process was created.
  - The one denied request at .262 came from Calculator's own connection (`1368eb`), before it had a window. This is the same self-activation pattern as the shim's in run 1, row 7.
  - No crash report was written. The run-1 failure (Calculator SIGKILLed with "Code Signature Invalid" when exec'd directly) is gone.
- **The hand-back half was not exercised.** After its Calculator instance ended, the probe asked to be frontmost again (.636). WindowServer denied it because the probe presents no window. The probe therefore skipped the second `hand_off`, as designed.
  - macOS gave the front back to the app that was frontmost before (pid 669) on its own.
  - The verdict does not depend on the hand-back. The product case is different: a wintomac app with a window would not hit this denial [I].
- This is the first attended run that exercised `wtm_sys::activation::hand_off`. Row 7 still uses `frontmost-host`'s inline yield until WP-1.7 switches it.

### Row 5: `cargo xtask it --fullscreen -- -E 'test(native_feel_shim_identity_sik)'`

21:55:04–21:55:20, rc 0 (nextest `PASS [14.884s]`):

```text
planned d3d11tri.exe: … with dxmt-0.80 (DirectShim { bundle: "…/attended-run-2-row5/native_feel_shim_identity_sik/shims/d3d11tri-wp15-67e29fb3.app" })
identity: pid=52537 outcome=clean_exit game_mode=paused focus=cli (case focus=user-active-elsewhere) identity=Some(AppIdentity { bundle_id: Some("io.github.dsgallups.wintomac.it.d3d11tri-wp15"), name: Some("WP15 d3d11tri") }) key=off,paused gamepolicyd=[Paused, Off] feature_level=Some("11_1")
21:55:09.425 gamepolicyd Found game GameProcess(Optional("d3d11tri-wp15"), pid=52537, euid=501, labelReason=infoPlist)
21:55:09.426 gamepolicyd Acquired assertion … target=<GPTarget euid=501 pid=52537 name=d3d11tri-wp15> attributes=[<IdentifiedGameGrant>]
21:55:09.426 gamepolicyd Game mode status is now paused.
21:55:09.631 gamepolicyd Acquired assertion … target=<GPTarget euid=501 pid=52537 name=d3d11tri-wp15> attributes=[<FullScreenGrant>]
21:55:12.161 gamepolicyd Game mode status is now off.
```

The passing case removed its own directory (`WineCase::finish` without `WTM_IT_KEEP`), and `wine.log` went with it. The case was therefore re-run once, as **`row-5-keep`**, with `WTM_IT_KEEP=1` (21:55:53–21:56:08, rc 0, `PASS [14.592s]`), only to keep the frame times:

```text
identity: pid=53477 outcome=clean_exit game_mode=paused focus=cli (case focus=user-active-elsewhere) identity=Some(AppIdentity { bundle_id: Some("io.github.dsgallups.wintomac.it.d3d11tri-wp15"), name: Some("WP15 d3d11tri") }) key=off,paused gamepolicyd=[Paused, Off] feature_level=Some("11_1")
21:55:57.551 gamepolicyd Found game GameProcess(Optional("d3d11tri-wp15"), pid=53477, euid=501, labelReason=infoPlist)
21:55:57.759 gamepolicyd Acquired assertion … pid=53477 … attributes=[<FullScreenGrant>]
wine.log: mode=borderless feature_level=11_1 adapter=Apple M4 Max resolution=1728x1117 frames=300 first_frame_ms=7.426 avg_ms=7.980 p50_ms=8.306 p99_ms=10.036 min_ms=0.034 max_ms=16.402 fps=125.3 PASS d3d11
outcome.json: "renderer": "dxmt-0.80", "outcome": "clean_exit", "exit_code": 0, "focus": "cli", "game_mode": "paused", "elapsed_ms": 3308, "leaks": 0
```

- **Verdict: PASS.** Both runs passed every assertion:
  - the lsappinfo identity;
  - `Found game … labelReason=infoPlist` for the shim pid;
  - `FullScreenGrant` for the shim pid, the pid from the supervisor's spawn that lsappinfo resolved to the shim's bundle id;
  - `feature_level=11_1`;
  - `CleanExit { code: 0 }`.
- **F2 holds.** The planner chose `dxmt-0.80`, the env carries `WINEDLLPATH_DXMT`, and the run-1 failure (wined3d FL 9_3, `CreateVertexShader` E_INVALIDARG) is gone.
- `focus=user-active-elsewhere`: no other app came forward, and the earlier frontmost app stayed in front in 30 of 30 samples (29 of 29 in the rerun). This variant never activates the shim, and its assertions do not depend on focus, so it was not retried.
- `min_ms=0.034` is one very short frame interval in the 300 frames. The p50 and p99 do not show it.

### Row 6: `cargo xtask it --fullscreen -- -E 'test(native_feel_game_mode_on_sik)'`

Run with `WTM_IT_KEEP=1` from the start, so the case directory survived. 22:00:03–22:00:25, rc 0 (nextest `PASS [21.121s]`):

```text
frontmost-host: host_pid=59020 case_pid=59029 target_pid=59032 yielded=yes activated=yes focus=frontmost case_exit=0 elapsed_ms=13797
gamemode: pid=59032 helper={"exit_code": "0", "focus": "cli", "game_mode": "paused", "outcome": "clean_exit"} key=off,paused,on gamepolicyd after Found game=[Paused, On, Paused, Off]
22:00:10.580 launchservicesd Making App:"frontmost-host" … pid:59020 into menu bar owning process, oldOwner=App:"Claude"
22:00:12.405 WindowServer 121383[CreateApplication]: … (WP15 d3d11tri) connectionID: 121383 pid: 59032
22:00:12.442 WindowServer 121383[SetFrontProcessWithInfo]: CPS: The requested process (pid = 59032) presents 0 windows … Denying the request.   (×3, .442–.450)
22:00:12.443 gamepolicyd Found game GameProcess(Optional("d3d11tri-wp15"), pid=59032, euid=501, labelReason=infoPlist)
22:00:12.443 gamepolicyd Game mode status is now paused.
22:00:12.628 gamepolicyd Acquired assertion … pid=59032 … attributes=[<FullScreenGrant>]
22:00:13.019 launchservicesd Making App:"WP15 d3d11tri" … pid:59032 into menu bar owning process, oldOwner=App:"frontmost-host"
22:00:13.027 gamepolicyd Acquired assertion … pid=59032 … attributes=[<FrontmostGrant>]
22:00:13.028 gamepolicyd Acquired assertion … pid=59032 … attributes=[<ConsoleModeGrant>]
22:00:13.029 gamepolicyd Game mode status is now on.
22:00:17.720 gamepolicyd Invalidated assertion … pid=59032 … [<FullScreenGrant>]
22:00:17.721 gamepolicyd Game mode status is now paused.
22:00:17.722 gamepolicyd Game mode status is now off.
wine.log: mode=borderless feature_level=11_1 adapter=Apple M4 Max resolution=1728x1117 frames=600 first_frame_ms=7.268 avg_ms=8.459 p50_ms=8.343 p99_ms=16.652 min_ms=0.011 max_ms=17.617 fps=118.2 total_s=5.074 PASS d3d11
outcome.json: "renderer": "dxmt-0.80", "outcome": "clean_exit", "exit_code": 0, "focus": "cli", "game_mode": "paused", "elapsed_ms": 6926, "leaks": 0
front-samples: Claude ×14, frontmost-host ×5, WP15 d3d11tri ×9 (22:00:13.326–22:00:17.659), Claude ×13
```

- **Verdict: PASS.** Every condition of the row held:
  - `frontmost-host`, launched through LaunchServices and frontmost, yielded to the shim at its first window: `yielded=yes activated=yes focus=frontmost`;
  - gamepolicyd logged `Game mode status is now on` after `Found game` for the shim pid;
  - the game ran its 600 frames on DXMT at FL 11_1 to `clean_exit` 0.
- **F3 holds.** The case asserted the logged `on`, not the key's on-or-paused. The key trace `off,paused,on` agrees with the log.
- **Grant pids.** `FullScreenGrant`, `FrontmostGrant` and `ConsoleModeGrant` all went to pid 59032. That is the supervisor's spawn pid (`game.pid`), the host's `target_pid`, and the pid launchservicesd made menu-bar owner.
- **Timing.** The shim became menu-bar owner 576 ms after `Found game`, and Game Mode turned `on` 10 ms later.
- **Self-activation again.** The three denials at .442–.450 came from the shim's own connection `121383`, before its window existed, as in run 1, row 7. They are not the host's hand-off.
- **The product's `outcome.json` says `game_mode=paused`, `focus=cli`, although gamepolicyd said `on` for 4.69 s.**
  - `focus=cli` is expected: the helper's supervisor has no activator (§19 `probe_focus`).
  - `paused` comes from a race at the end of the `on` stretch [I] (review). The supervisor polls every `game_mode_poll` = 5 s (`wtm-supervisor/src/config.rs:67`) and keeps the highest rank seen. It records `on` only when the notify key says `on` and `GetFrontProcess` names the shim (`wtm-supervisor/src/session.rs:679`, which checks the front only after it has read `on`).
  - The helper (pid 59029) first connected to WindowServer as an application at 22:00:17.766 (`CreateApplication` in `activation-unified.log`). With no activator, the frontmost check is the helper's only `GetFrontProcess` call.
  - So the one poll that read `on` ran at the very end of the stretch. Its frontmost check came after launchservicesd had moved the front off the shim (17.739). That poll scored `identified`, which ranks below the earlier `paused`. The evidence does not support the stretch simply falling between two polls.
  - This is no longer a false `on` (F3 removed that). But for sessions as short as this one, the product under-reports `on`. The row asserts gamepolicyd's log, not the product's field, so the verdict stands.

## Deviations from the queue's exact commands

- **Rows 5 and 6:**
  - each ran with `WTM_IT_RUN=attended-run-2-row<n>`, so that its case directory is findable;
  - nextest got `--success-output immediate --failure-output immediate`;
  - `cargo xtask it` got `--timeout 2000`.
  - **Row 6, and the row-5 rerun (`row-5-keep`), also set `WTM_IT_KEEP=1`.** A passing case otherwise deletes its directory, and with it `wine.log`, which holds the frame times, and `outcome.json`. Row 5's first run, which did not set it, kept only the nextest output and the unified log. That made one extra 15 s fullscreen run.
- **Row 10:**
  - it ran inside `cargo xtask with-lock gui -- cargo xtask with-lock wine --`, as in run 1;
  - it was not retried, because `focus=frontmost`.
- **Every row:**
  - ran under `perl -e 'alarm …' 2400`;
  - waited, before it started, until the other workflow's wine lock was free (bounded at 30 min), so that a case's own lock wait could not run into nextest's 5-minute bound;
  - had a frontmost-app sampler running every 0.5 s.
- **Leak checks** ran as `cargo xtask with-lock wine --timeout 180 -- bash cleanup.sh <run dir>`. For every prefix of the row, this runs Sikarugir's `wineserver -k`, then `wintomac doctor --leaks`.
  - The first attempt after `row-5-keep` ran `wineserver -k` through the `perl` alarm wrapper. SIP stripped `DYLD_FALLBACK_LIBRARY_PATH`, so `wineserver` aborted (`Library not loaded: @rpath/libinotify.0.dylib`).
  - It was re-run (`cleanup-rerun.txt`) with the variable set on a direct exec and a shell watchdog. It returned rc 1 with no server running.
  - The case harness had already run its own `wineserver -k`, and `doctor --leaks` reported 0 leaks both times.

## Follow-ups

| Owner | Item |
|---|---|
| WP-1.5 / WP-1.4 | **A passing native-feel case leaks its shim's LaunchServices registration** unless `WTM_IT_KEEP` is set.<br>The cases call `finish(case, …)`, and `WineCase::finish` deletes the case directory on a clean pass, shim included, before they `drop(guard)` (`crates/wtm-it/tests/native_feel_sik.rs:335-336`, `491-492`, `588-589`).<br>`ShimWriter::remove` then returns early when the bundle no longer exists, without unregistering it (`crates/wtm-shim/src/lib.rs:798-801`).<br>Seen in row 5 (`$DEV/it/attended-run-2-row5/…/d3d11tri-wp15-67e29fb3.app`, removed by hand). Rows `5-keep` and 6 kept their directories and unregistered cleanly.<br>The fix: drop the guard before `finish`, and have `remove` call `lsregister -u` on a missing path too. `lsregister -u` on the missing path worked here (rc 0, entry gone). The many `$DEV/it/<run>/…/shims/*.app` entries left by other workflows' passing cases look like the same cause [I] |
| WP-1.5 / WP-1.10 | The product's `outcome.game_mode` under-reports `on` for short sessions. In row 6, gamepolicyd was `on` for 4.69 s and the outcome said `paused`. Game Mode is polled every 5 s, and the one poll that read `on` came at the stretch's end: its frontmost check (`GetFrontProcess`, after the key read) found the shim no longer in front [I]. Options:<ul><li>poll faster while the shim is frontmost;</li><li>read the front and the key together, or keep `on` when the shim held gamepolicyd's `FrontmostGrant`;</li><li>stream gamepolicyd's status (the notify key's changes) rather than sampling it;</li><li>record `on` from the key as soon as it is seen with the game frontmost.</li></ul> |
| WP-1.4 | `handoff_probe`'s hand-back half is never exercised: the probe has no window, so WindowServer denies its re-activation ("presents 0 windows"), and macOS gives the front back to the earlier app by itself. To cover the second `hand_off`, give the probe a small window, or hand back to the earlier app without waiting to be frontmost first. The verdict (PASS on the first hand-off) is unaffected |
| Next window | Row 7 with the planner's DXMT, so the game stays frontmost for its 600 frames. Row 8 once WP-1.7 merges into `int/m1` |

**Status after the run (`fix/attended-1`):** the first follow-up (the shim registration) is fixed: `ShimWriter::remove` unregisters first and also unregisters a bundle that is already gone, and the cases unregister before the case directory is deleted, then assert that none of their shims is still registered. The `doctor` check for registrations at deleted paths and the `game_mode` follow-up are filed in `docs/design/contract-changes.md` ("Attended run 2 fixes", items 2 and 3).

## Review (2026-11-02, read-only)

A second agent checked each verdict against the raw evidence in `$DEV/attended/run-2/`, with no Wine and no GUI. All three verdicts stand. Two claims were corrected: the T5 claim and the cause of the product's `paused` (row 6 above).

- **Row 10: confirmed.**
  - WindowServer shows the probe's own connection (`1477f3`) making Calculator the front process at 21:54:25.275.
  - Calculator (pid 51992) was created at .183, through LaunchServices, and was alive at that point. It exited at .588, after the probe's `terminate`. The front sample at .561 shows it frontmost.
  - The row's "then hands activation back" half is still not covered.
- **Row 5: confirmed.**
  - gamepolicyd logged `Found game … labelReason=infoPlist` and `FullScreenGrant` for the shim pids 52537 and 53477.
  - The earlier app stayed frontmost in 30 of 30 and 29 of 29 samples.
  - One cleanup defect remains: the passing run left its shim registered, against the row's "unregistered at the end".
- **Row 6: confirmed.**
  - gamepolicyd literally logged `Game mode status is now on.` at 22:00:13.029, and every grant in its log is for pid 59032 only.
  - The host's connection (`18aee7`) made the shim the front process at 13.019, 38 ms after the journal's `first_window_at_us`.
- **DXMT at FL 11_1 (rows `5-keep` and 6): confirmed.** Both `wine.log`s match spike 01's DXMT signature:
  - `Using feature level D3D_FEATURE_LEVEL_11_1`;
  - `adapter_device_id=0x0000` and 19169 MB "dedicated";
  - no `DXVK` line (DXVK-macOS reports FL 11_0).

  The two `[mvk-info]` blocks are Wine's own Vulkan instances (API 1.0, three instance extensions), not DXVK. Row 5's first run kept no `wine.log`. Its `feature_level=Some("11_1")` with the planned `dxmt-0.80` still rules out wined3d (9_3) and DXVK (11_0).
