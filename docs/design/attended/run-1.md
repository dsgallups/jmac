# Attended window, run 1 (2026-11-02)

The first attended-lite window, approved by the user ("the macbook is free for you to use now"; `pmset -a disablesleep 1`). One agent ran the in-scope rows of `docs/ATTENDED_QUEUE.md` in its "Run all" order. Each row ran alone, under the locks, with a hard deadline. After each row came a `wintomac doctor --leaks` under the wine lock.

- **Host:** Apple M4 Max, macOS 26.6.2 (25G83), on AC power. Display sleep was held off by `caffeinate -dimsu`. The screen was unlocked before and after every row (`IOConsoleLocked = No`).
- **Code:** branch `attended/run-1` from `int/m1` at `eff62de`, worktree `~/repo/wintomac-wt/attended-1`. The "Before the window" preamble ran with this worktree as the repo path: `cargo build -p wintomac-cli`, `cargo xtask testapps` (18 programs), `cargo xtask locks`, and no Wine process alive.
- **Scope:** rows 1, 2, 3, 4, 10, 5, 6 and 7, in that order. Not run:
  - row 8, because WP-1.7 is not merged;
  - row 11, because Keychain prompts need the user;
  - rows 9 and 12–15, because they need the user's Apple or Steam login (M2 sitting).
- **Evidence:** `$DEV/attended/run-1/row-<n>/` with `$DEV = ~/Library/Application Support/wintomac-dev`. Each row directory holds:
  - `meta.txt`: command, start and end, rc, screen lock before and after;
  - `run.out`: the command's full output;
  - `doctor-leaks.txt` and `locks-after.txt`;
  - copies of the case or run directories;
  - unified-log excerpts.
- **Another workflow was running.** The M1 build workflow ran Wine cases in other worktrees at the same time (`wp-1.7` canaries, a `wp-1.8b` supervisor). Every Wine run here held `$DEV/wine.lock`, so the two never overlapped.
  - One unlocked `doctor --leaks` after row 1 counted 11 of that workflow's processes, all from `$DEV/home/artifacts/runtimes/…`, while it held the wine lock (`row-1/doctor-leaks-unlocked-foreign.txt`).
  - From then on, every leak check ran under `cargo xtask with-lock wine`.

## Results

| Row | Check | Verdict | focus= | Key numbers |
|---|---|---|---|---|
| 1 | R1 fullscreen, unattended | **PASS** | `user-active-elsewhere`. Expected: this variant never activates the shim. Not asserted | Shim pid 46014. `FullScreenGrant` to pid 46014, 216 ms after `Found game … labelReason=infoPlist`. Game Mode `paused`. 127.5 fps (p50 8.32 ms, p99 8.94 ms) at 1728x1117, FL 11_1. Linger 84 ms. 0 leaks |
| 2 | R1 A-lite Game Mode | **PASS** | `frontmost` | Shim pid 47681. `FullScreenGrant` +227 ms. `FrontmostGrant` and `ConsoleModeGrant` +597 ms. `Game mode status is now on` **+602 ms** after identification, 375 ms after `FullScreenGrant` and 5 ms after `FrontmostGrant`, so T5 (≤ 1 s) holds. 116.3 fps (p50 8.34 ms, p99 16.69 ms). 7 Metal HUD log lines. 0 leaks |
| 3 | R1 summary and accept | **PASS** | n/a | `verdict: PASS (identity and FullScreenGrant on Sikarugir's loader)`. FullScreenGrant to the shim pid 2/2. `gamemode: ON`. accept 1/2/3 PASS. The summary block is now at the top of `docs/design/m0r/r1-directshim.md`. No contract change is filed |
| 4 | wined3d-GL frame rate, unlocked | **PASS** (answered: the ~2,100 fps does not recur on an unlocked screen). The "vsync-paced" reading is **corrected** (see "Review") | n/a (windowed; whether the window was unoccluded was not recorded) | `d3d8tri-gl` 101.3 fps (p50 12.47 ms, min 2.27, max 26.43), `d3d8tri32-gl` 119.5 (p50 5.86, min 2.49, max 15.49), `d3d9rb-gl` 92.9 (p50 12.28, min 2.39, max 43.14). VK control `d3d8tri`: 156.1 avg, p50 8.31 ms. GL is throttled to about the display rate on average, but its frames are **not paced to the 8.33 ms interval**: no GL p50 is near it, and frames as short as 2.3 ms occur. WP-0R.2 measured 1,936–2,298 fps (p50 0.31–0.35 ms) at 22:17 and 22:22 on 2026-11-01, inside R1's windowed series (22:15:57–22:28:58), every run of which recorded `screen_locked=1`. The sources and env are the same; the binaries were rebuilt (other sha256). All PASS with readback 2/2, 0 leaks |
| 10 | `wtm-sys` hand-off probe | **INCONCLUSIVE** (corrected from FAIL, see "Review"). The probe printed `verdict=FAIL` twice because of a probe defect, and `hand_off` never ran against a live target. An A-lite result with `focus=user-active-elsewhere` does not count (queue, "Before the window") | `user-active-elsewhere` | Calculator was SIGKILLed at launch ("Code Signature Invalid", parent `handoff_probe`, pids 53467 and 60685 = `target_pid`). Probe output: `target_launched_ms=` and `self_frontmost_ms=` empty, `handoff=Err(NoTarget(<pid>))`, `verdict=FAIL` |
| 5 | Product DirectShim identity + FullScreenGrant | **FAIL** (the R1 parts pass) | `user-active-elsewhere`. Not asserted | Shim pid 62268. lsappinfo `io.github.dsgallups.wintomac.it.d3d11tri-wp15` / "WP15 d3d11tri". `Found game … pid=62268 labelReason=infoPlist`. `FullScreenGrant` to pid 62268, +219 ms. The failing assertion is `outcome`: `Crash { code: 1 }` ≠ `CleanExit { code: 0 }`. `d3d11tri` ran on wined3d at FL 9_3 and failed `CreateVertexShader hr=0x80070057` after 1,692 ms |
| 6 | Product A-lite Game Mode `on` | **INCONCLUSIVE** (corrected from FAIL, see "Review"). The case FAILs on three case defects. Game Mode `on` was not tested, because an A-lite result with `focus=user-active-elsewhere` does not count | `user-active-elsewhere`, 31/31 samples on the app that was already frontmost | Shim pid 65506. `FullScreenGrant` to pid 65506. Game Mode `paused` → `off`, **never `on`**. The same FL 9_3 exit 1 after 1,942 ms. Not retried, because no other app took focus |
| 7 | R13 activation from `frontmost-host` | **PASS** for R13, through `frontmost-host`'s own inline yield code. This is not `wtm_sys::activation::hand_off` (see "Review") | `frontmost` | `yielded=yes activated=yes focus=frontmost case_exit=0`, target pid 67162 = the shim. The shim became the menu-bar owner 267 ms after `Found game`, and `FrontmostGrant` went to pid 67162. `frontmost-host` made one request (WindowServer connection `152eab`), and it succeeded the first time. The two earlier "presents 0 windows" denials came from the shim's own connection `1b02ab`. The shim stayed frontmost about 270 ms, until `d3d11tri` exited at FL 9_3 (process death at 20:55:30.780). The case does not assert the game's outcome |

After the window, the checks of "Run all" step 5 were clean:

- `wintomac doctor --leaks`: `leaks=0`, rc 0;
- `cargo xtask locks`: `gui.state=free`, `wine.state=free`;
- 0 Wine processes (`wine_alive=0`);
- no Calculator, Problem Reporter or `frontmost-host` left. `final/afterwards.txt` does not record this: it holds only the doctor and locks output.

## Review (2026-11-02, a read-only re-check against the raw evidence)

Every verdict above was checked against `$DEV/attended/run-1/row-<n>/`, the R1 run directories, the test and probe sources, and the WP-0R.2 runs. The check covered focus, the grant pid against the shim pid, Game Mode `on` in the unified log, and whether the numbers agree with each other.

**Confirmed:**
- Rows 1, 2 and 3. The `FullScreenGrant` pids 46014 and 47681 equal `shim_pid` (the `posix_spawn` pid) and the lsappinfo pid. In row 2, gamepolicyd logged `Game mode status is now on` at 20:47:57.346, 602 ms after `Found game` and 5 ms after `FrontmostGrant`, with `focus=frontmost`. The Metal HUD lines are from `wine[47681]`.
- Row 5. Identity matched, `FullScreenGrant` went to pid 62268 (+219 ms), and the outcome was `crash` with exit 1. The empty renderer chain comes from the test helper (`launch_support::plan` → `wtm_testkit::contract::harnesses::plan_for` with an empty `EnvSet`), not from the planner.

**Corrected:**
1. **Row 4: GL is not "vsync-paced like wined3d-VK".** The GL p50s are 12.47, 5.86 and 12.28 ms, against 8.33 ms for one 120 Hz interval. Frames as short as 2.3 ms occur. In `d3d8tri-gl` and `d3d9rb-gl` the average (9.9 and 10.8 ms) is *below* the median, so short frames pull it down; start-up frames do not drag it up. What the data does show: on an unlocked screen the ~2,100 fps does not recur, and GL averages 93–120 fps.
   - The locked-screen attribution holds. The WP-0R.2 runs fall inside R1's windowed series, and every run of that series recorded `screen_locked=1`.
   - For R30 this does **not** show that a cap is needed only for occluded or locked windows. With a visible window GL is throttled, perhaps by the compositor [I], but its frames are not paced to the refresh interval.
   - These are 60 frames per case, and whether the window was unoccluded was not recorded.
2. **Row 7 does not exercise `wtm_sys::activation::hand_off`.** `frontmost-host` (`crates/wtm-testkit/src/bin/frontmost-host.rs:162-165`) calls `yieldActivationToApplication:` and `activateFromApplication:options:` inline. Its module doc and `wtm-sys/src/activation.rs:18` say that it switches to the `wtm_sys` wrappers later (WP-1.7). Row 7 proves R13's macOS mechanism. The product wrapper, with its main-thread dispatch and `can_yield`, is still unexercised in an attended run.
3. **Row 7: no retry made the hand-off succeed.**
   - Connection `1b02ab` is the shim's own: WindowServer logged `1b02ab[CreateApplication] … (WP15 d3d11tri) … pid: 67162` at 20:55:30.207. The two denied `SetFrontProcessWithInfo` requests (.250, .265) came from that connection. That is Wine asking to activate itself before its window existed, not `frontmost-host`.
   - `frontmost-host` made exactly one request, which has no retry loop. It came from connection `152eab` (`SETFRONT pid=67162 … oldFrontPid=67143` at .510) and succeeded the first time, about 155 ms after WindowServer's `AppVisible` assertion (.355).
   - The follow-up "keep the retry or wait in `hand_off`'s callers" is therefore not supported by this run. Triggering at the supervisor's first window was late enough.
4. **Rows 10 and 6 are INCONCLUSIVE, not FAIL.** Both are A-lite rows with `focus=user-active-elsewhere`, which the queue says does not count. Neither one exercised the property that its row claims to prove:
   - in row 10, the target was dead before `hand_off` ran, and the probe never became frontmost;
   - in row 6, nothing activated the shim.

   Both checks are still broken and need their fixes before a rerun.
5. **Row 6, `seen_on`.** `Os::game_mode_active()` is documented as "set (on or paused)", so the test misuses it. The product's `probe_game_mode` (`wtm-supervisor/src/session.rs:679`) derives `GameModeState::On` from the same on-or-paused key plus "frontmost", and its comment marks this [I]. So an `outcome.json` `game_mode=on` is not evidence of gamepolicyd's `on` either. The rerun must assert the notify key's `On` or the log line. The reason given for row 6's `bundle_id: None` (two live registrations) is [I]: no log line shows it.

**`row-10-retry/NOTE-from-orchestrator.txt`.** No one has said who wrote this file, and the review did not use it. Correction 4 follows from the queue's focus rule alone, and it applies to rows 6 and 10 alike.

## Evidence lines

### Row 1: `R1_APPROVED_WINDOW=1 bash tools/m0r/r1/run.sh fullscreen` (`row-1/fs01`)

```text
[r1 20:46:05] fs01 fullscreen: PASS d3d11 fl=11_1 fps=127.5 | ls="R1 d3d11tri" io.github.dsgallups.wintomac.m0r.r1.d3d11tri pid_match=1 | gp found=1 infoPlist grants=IdentifiedGameGrant,FullScreenGrant mode=paused | linger=84ms dock_gone=78ms server_gone=4082ms | focus=user-active-elsewhere leaks=0
20:45:53.212 gamepolicyd Found game GameProcess(Optional("d3d11tri"), pid=46014, euid=501, labelReason=infoPlist)
20:45:53.428 gamepolicyd Acquired assertion … target=<GPTarget euid=501 pid=46014 name=d3d11tri> attributes=[<FullScreenGrant>]
shim_pid=46014  fullscreen_grant_after_found_ms=216  game_mode=paused  app.mode=fullscreen  app.resolution=1728x1117  app.avg_ms=7.844 app.p50_ms=8.317 app.p99_ms=8.935
```

### Row 2: `R1_APPROVED_WINDOW=1 bash tools/m0r/r1/run.sh alite` (`row-2/al01`)

```text
[r1 20:48:10] al01 alite: PASS d3d11 fl=11_1 fps=116.3 | … grants=IdentifiedGameGrant,FullScreenGrant,FrontmostGrant,ConsoleModeGrant mode=on | linger=92ms dock_gone=35ms server_gone=4097ms | focus=frontmost leaks=0
20:47:56.744 gamepolicyd Found game GameProcess(Optional("d3d11tri"), pid=47681, euid=501, labelReason=infoPlist)
20:47:56.971 gamepolicyd Acquired assertion … pid=47681 … [<FullScreenGrant>]
20:47:57.341 gamepolicyd Acquired assertion … pid=47681 … [<FrontmostGrant>], then [<ConsoleModeGrant>]
20:47:57.346 gamepolicyd Game mode status is now on.
game_mode_on_after_found_ms=602  front_hits=5 first_front_ms=2360 kicks=2  app.p50_ms=8.335 app.p99_ms=16.691 app.max_ms=24.228
20:47:57.418 wine[47681] [com.apple.metal.hud:Logging] metal-HUD: 52,36.89,524.37   (row-2/metal-hud.log, 7 lines)
```

The Metal HUD's log goes to the unified log under process name `wine` (the loader). It does not go to `wine.log`, which holds only five `libMTLHud … already exist` lines. The excerpt is `row-2/shim-pid-unified.log` (`log show --predicate 'processID == 47681'`).

### Row 3: `bash tools/m0r/r1/run.sh summary`, then `accept`

```text
verdict: PASS (identity and FullScreenGrant on Sikarugir's loader)
fullscreengrant: PASS (fullscreen runs 2, FullScreenGrant to the shim pid 2/2, game mode on:1,paused:1)
gamemode: ON (A-lite runs 1, on 1/1, on after identification ms [602], focus frontmost:1)
accept 1 (gamepolicyd infoPlist + FullScreenGrant): PASS
accept 2 (doc verdict PASS|FAIL): PASS (verdict: PASS (identity and FullScreenGrant on Sikarugir's loader))
accept 3 (no Wine process left): PASS (leaks=0 acceptance=0 foreign=0 pids= acc_pids= foreign_pids=)
```

FullScreenGrant went to the shim pid. R1 therefore passes, and "`SpawnEmbedded` becomes the library default" is **not** filed in `docs/design/contract-changes.md`.

### Row 4: `make -C tools/m0r/testapps && RUN_ID=attended-gl-fps bash tools/m0r/testapps/run.sh d3d8tri-gl d3d8tri32-gl d3d9rb-gl d3d8tri`

The queue's `grep -H '^fps=' "$DEV/…"` ran in a child shell where `$DEV` was not exported, so it found nothing. It was re-run by hand (`row-4/fps-grep.txt`).

| Case | Renderer | fps (60 frames) | p50 ms | p99 ms | WP-0R.2, unattended and screen locked (`r2`/`r3`) |
|---|---|---|---|---|---|
| `d3d8tri-gl` | wined3d-GL | 101.3 | 12.465 | 26.425 | 1,935.5 / 2,117.9 fps, p50 0.317 / 0.327 |
| `d3d8tri32-gl` | wined3d-GL | 119.5 | 5.855 | 15.493 | 2,208.6 / 2,128.1 fps, p50 0.332 / 0.349 |
| `d3d9rb-gl` | wined3d-GL | 92.9 | 12.277 | 43.140 | 2,297.8 / 2,217.2 fps, p50 0.313 / 0.325 |
| `d3d8tri` (control) | wined3d-VK | 156.1 | 8.309 | 11.086 | 120.2 / 121.2 fps, p50 8.52 / 7.90 |

- **Answer for R30 (WP-3.9 task 5), as corrected by the review.** The ~2,100–2,200 fps was a locked-screen effect: on an unlocked screen GL averages 93–120 fps. GL is **not** paced like wined3d-VK, though:
  - the GL p50s are 12.47, 5.86 and 12.28 ms, where the VK control's is 8.31 ms;
  - frames as short as 2.3 ms occur.
- An honoured GL swap interval is not shown [I]. A cap or pacer is needed for the occluded or locked case, where GL ran unpaced. Whether a visible GL window needs one too is open: decide it with a longer per-frame run.
- Caveats:
  - 60 frames is a short sample;
  - whether the window was unoccluded was not recorded;
  - the binaries were rebuilt since WP-0R.2 (other sha256), though the sources and env are the same.

### Row 10: `WTM_ATTENDED=1 cargo run -p wtm-sys --example handoff_probe`

This run wraps the command in `cargo xtask with-lock gui -- cargo xtask with-lock wine --` (see "Deviations"). Output of the first attempt, 20:51:29 (the retry at 20:52:27 printed the same lines with pid 60685):

```text
frontmost_before=669
target_pid=53467
target_launched_ms=
can_yield=1
self_frontmost_ms=
handoff=Err(NoTarget(53467))
target_frontmost_ms=
focus=user-active-elsewhere
handback=Ok(HandOff { target: 669, yielded: true, activated: true })
handback_ms=0
verdict=FAIL
```

- **Calculator never ran.** `Calculator-2026-11-02-205134.ips` and `…205228.ips` both record `EXC_CRASH`, `SIGKILL (Code Signature Invalid)`, parent `handoff_probe`, with no frames.
  - The probe starts `/System/Applications/Calculator.app/Contents/MacOS/Calculator` with `std::process::Command`.
  - Most likely, macOS launch constraints on platform apps forbid a non-launchd parent [I]. No unified-log line names the constraint.
  - The first attempt also brought up Problem Reporter for a moment.
- **The probe itself never became frontmost** either (`self_frontmost_ms=` empty). `setActivationPolicy(Regular)` + `activate()` from a CLI-spawned process is cooperative on macOS 14+, and the app that was frontmost did not yield [I].
- **So row 10 says nothing about `activation::hand_off`.** It needs a probe fix (Platform, WP-1.4):
  - launch the target through LaunchServices (`NSWorkspace openApplication…` or `open -a`, then resolve the pid), or use an ad-hoc-signed test `.app` as the target;
  - start the probe itself as a bundle through LaunchServices, as `frontmost-host` is, so that it is frontmost before it hands off.
- **Verdict: INCONCLUSIVE** (review correction 4). By the queue's focus rule, this result does not count.
- **Row 7 does not cover `hand_off` (review correction 2).** `frontmost-host` makes the same Cocoa calls inline, and it moves to `wtm_sys::activation` only with WP-1.7. So no attended run has exercised `wtm_sys::activation::hand_off` yet.
- **A file this run did not write:** `row-10-retry/NOTE-from-orchestrator.txt` appeared in the evidence directory during the window. This report's verdict and analysis do not rely on it.

### Row 5: `cargo xtask it --fullscreen -- -E 'test(native_feel_shim_identity_sik)'`

```text
identity: pid=62268 outcome=crash game_mode=paused focus=cli (case focus=user-active-elsewhere) identity=Some(AppIdentity { bundle_id: Some("io.github.dsgallups.wintomac.it.d3d11tri-wp15"), name: Some("WP15 d3d11tri") }) seen_on=true
panicked at crates/wtm-it/tests/native_feel_sik.rs:180:5: left: Crash { code: 1, signature: None } right: CleanExit { code: 0 }
20:53:28.109 gamepolicyd Found game GameProcess(Optional("d3d11tri-wp15"), pid=62268, euid=501, labelReason=infoPlist)
20:53:28.328 gamepolicyd Acquired assertion … pid=62268 … [<FullScreenGrant>]
wine.log: mode=borderless feature_level=9_3 adapter_vendor_id=0x10de … FAIL d3d11 CreateVertexShader(vs_4_0_level_9_3) failed hr=0x80070057 at feature level 9_3
outcome.json: "outcome": "crash", "exit_code": 1, "elapsed_ms": 1692, "leaks": 0
```

- **Assertions:** the identity, `Found game` and `FullScreenGrant`-to-shim-pid assertions (lines 168–179) passed. Only the outcome assertion failed.
- **Cause.** `launch_support::plan` builds the plan with an empty renderer chain (`"chain": []`, no `WINEDLLPATH_DXMT` or `d3d11,dxgi,d3d10core=b`). `d3d11tri.exe` therefore runs on Wine's builtin wined3d D3D11, which reports FL 9_3, and the app's own `hint=` says that fails.
- **Fix (WP-1.5):** put DXMT (the R1 env) into the case's plan, or pick a renderer through the planner.

### Row 6: `cargo xtask it --fullscreen -- -E 'test(native_feel_game_mode_on_sik)'`

```text
gamemode: pid=65506 outcome=crash game_mode=paused focus=cli (case focus=user-active-elsewhere) identity=Some(AppIdentity { bundle_id: None, name: Some("WP15 d3d11tri") }) seen_on=true
panicked at crates/wtm-it/tests/native_feel_sik.rs:190:5: an A-lite case needs the game frontmost (focus=user-active-elsewhere)
20:54:55.069 gamepolicyd Found game GameProcess(Optional("d3d11tri-wp15"), pid=65506, euid=501, labelReason=infoPlist)
20:54:55.072 gamepolicyd Game mode status is now paused.
20:54:55.906 gamepolicyd Game mode status is now off.
front-samples.txt: 31 × "Claude" (every 0.5 s for the whole case)
```

Three defects in the case (WP-1.5):

1. **Nothing activates the shim.** `run_borderless` spawns it from the test process and never hands activation over (no `frontmost-host`, no `hand_off`). So `focus=frontmost` cannot hold. R1's A-lite run activates with `open -b` (`--kick`), and row 7 shows that the `frontmost-host` route works.
2. **The game exits too early.** It is the same FL 9_3 exit 1 as row 5, about 1.9 s after start, before Game Mode could turn on.
3. **`seen_on` is a false positive.** `SystemOs::game_mode_active()` maps both `GameModeNotify::On` and `Paused` to `Some(true)`, as its doc says ("on or paused"). So `seen_on=true` here, although gamepolicyd never logged `now on`. With focus fixed, `r.game_mode_seen_on || …` would pass on `paused` alone. The assertion should read the notify key's `On` (or the log's `Game mode status is now on`) only.
   - The product's `probe_game_mode` (`wtm-supervisor/src/session.rs:679`) builds `GameModeState::On` from the same on-or-paused key plus "frontmost", marked [I] in the code. So the third assertion, which accepts `On | Paused` from `outcome.game_mode`, proves nothing about gamepolicyd's `on` either.

**Verdict: INCONCLUSIVE** (review correction 4). The case is broken (FAIL as a test). Because `focus=user-active-elsewhere` does not count for an A-lite row, Game Mode `on` was not tested.

The row was not retried. The samples show that no other app took focus: the app that was frontmost before the case stayed frontmost, so a retry would repeat the result. The identity lacked a bundle id in this run (`bundle_id: None`). One possible cause [I], which no log line confirms: two registrations of the same bundle id were live at that moment, because row 5's failed case had left its shim registered.

### Row 7: `cargo xtask it --fullscreen -- -E 'test(native_feel_activation_sik)'`

```text
frontmost-host: host_pid=67143 case_pid=67152 target_pid=67162 yielded=yes activated=yes focus=frontmost case_exit=0 elapsed_ms=10108
PASS [11.638s] wtm-it::native_feel_sik native_feel_activation_sik
20:55:28.017 launchservicesd Making App:"frontmost-host" … pid:67143 into menu bar owning process, oldOwner=App:"Claude"
20:55:30.244 gamepolicyd Found game GameProcess(Optional("d3d11tri-wp15"), pid=67162, euid=501, labelReason=infoPlist)
20:55:30.250 WindowServer SetFrontProcessWithInfo: CPS: The requested process (pid = 67162) presents 0 windows … Denying the request.   (again at .265)
20:55:30.511 launchservicesd Making App:"WP15 d3d11tri" … pid:67162 into menu bar owning process, oldOwner=App:"frontmost-host"
20:55:30.512 gamepolicyd Acquired assertion … pid=67162 … [<FrontmostGrant>]
20:55:30.781 launchservicesd Making App:"Claude" … into menu bar owning process, oldOwner=App:"WP15 d3d11tri"
host/outcome: crash
```

- **R13 holds.** `frontmost-host`, launched through LaunchServices and frontmost, yields to the shim's bundle id at the first window, and the shim becomes frontmost without `open -b`.
  - It does this with its own inline `yieldActivationToApplication:` + `activateFromApplication:options:`, not with `wtm_sys::activation::hand_off` (review correction 2).
- **Who was refused (review correction 3).** The two "presents 0 windows" denials (.250, .265) came from connection `1b02ab`, which is the shim's own (`1b02ab[CreateApplication] … pid: 67162` at .207). They are Wine activating itself before its window existed.
  - `frontmost-host` made a single request with no retry. It came from connection `152eab`, as `SETFRONT pid=67162 … oldFrontPid=67143` at .510, and it succeeded the first time.
  - Triggering on the supervisor's `first_window_at_us` was therefore late enough here. This run does not show that §7.4 step 8 needs a retry.
- **Caveats:**
  - the game ran into the same FL 9_3 exit (outcome `crash`, exit 1), so it was frontmost for only about 270 ms;
  - the case does not assert the outcome.

## Deviations from the queue's exact commands

- **Rows 5–7:**
  - each ran with `WTM_IT_RUN=attended-run-1-row<n>`, so that its case directory is findable;
  - nextest got `--success-output immediate --failure-output immediate`, which only shows the cases' stderr;
  - `cargo xtask it` got `--timeout 2000`.
- **Row 10** takes no lock of its own. It ran inside `cargo xtask with-lock gui -- cargo xtask with-lock wine --`, so that no Wine or fullscreen run of the other workflow could take focus during it. It was retried once (`row-10-retry`), since `focus=user-active-elsewhere`; the result was the same.
- **Every row** ran under `perl -e 'alarm …' 2400`. A sampler logged the frontmost app every 0.5 s (rows 6 and 7).
- **The leak checks** ran as `cargo xtask with-lock wine --timeout 120 -- wintomac doctor --leaks` after each row. They ran under the lock so that the other workflow's live Wine tree was not counted.
- **LaunchServices clean-up.** The failed cases of rows 5 and 6 never reach `remove_shim`, and the passing row 7 left its shim and `frontmost-host.app` registered. That made four `lsregister -dump` entries under `$DEV/it/attended-run-1-row{5,6,7}`, which were unregistered by hand with `lsregister -u` (0 left). R1's own `m0r/r1/shims/d3d11tri-67e29fb3.app` stays registered by design. WP-1.5 and WP-1.7 should unregister in a drop guard, so that failed cases clean up too.

## Follow-ups

| Owner | Item |
|---|---|
| WP-1.5 | `launch_support::plan` for the native-feel cases needs a D3D11 renderer (DXMT, as in R1). Without one, `d3d11tri.exe` exits 1 at FL 9_3 (rows 5–7) |
| WP-1.5 | `native_feel_game_mode_on_sik` must activate the shim (through `frontmost-host`/`hand_off`, as row 7 does), or it can never be `focus=frontmost` |
| WP-1.5 | `seen_on` / `SystemOs::game_mode_active()` treat `Paused` as on. The Game Mode `on` assertion must not accept `paused`. `probe_game_mode`'s `GameModeState::On` ("key on or paused" + frontmost, [I]) needs the same split before any check relies on `outcome.game_mode=on` |
| WP-1.5 / WP-1.7 | Unregister test shims (and `frontmost-host.app`) on every exit path, including a failing case |
| WP-1.4 | `handoff_probe`: launch the target through LaunchServices, or use an own ad-hoc-signed `.app` (Calculator is killed at a direct exec), and launch the probe as a bundle so it can be frontmost |
| WP-1.4 / WP-1.5 | §7.4 step 8 (corrected by the review). The two "presents 0 windows" denials were the shim's own self-activation (connection `1b02ab`), not the hand-off. `frontmost-host`'s single request, triggered at the supervisor's first window, succeeded the first time. No retry is shown to be needed. The fact to keep is that a hand-off issued before the window is presented would be denied |
| WP-1.7 | `frontmost-host` still uses its own inline yield/activate. Until it switches to `wtm_sys::activation`, row 7 does not cover `hand_off`, and row 10 is the only check that does |
| WP-3.9 (R30) | Corrected by the review. On an unlocked screen the ~2,100 fps does not recur (93–120 fps windowed), so the unpaced rate is a locked-screen (or occluded) effect, and a cap is needed there. GL is not paced to the refresh interval on a visible window either (p50 5.9–12.5 ms vs VK 8.31 ms, frames down to 2.3 ms). Whether visible GL needs a pacer is open: settle it with a longer per-frame run |
| Next window | Rerun rows 5, 6 and 10 after their fixes, and row 8 once WP-1.7 merges |

> **Provenance (orchestrator, 2026-11-02):** `row-10-retry/NOTE-from-orchestrator.txt` is genuine. The orchestrator wrote it to pass on the Calculator crash report the user saw. Its launch-constraint hypothesis is still unconfirmed, and row 10 stays INCONCLUSIVE on the focus rule alone, as the review decided.
