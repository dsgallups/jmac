# Bench: the no-account suite and its baselines

Owner: WP-4.4 (Team Quality). ARCHITECTURE §19 T4/T6; MILESTONES WP-4.4 tasks 2, 3 and 6.

## It is a manual command

`wintomac bench run` is run by hand, in a window the user approved (attended-lite: an unlocked
screen, the game frontmost, mains power, a cool Mac). Nothing schedules it: no launchd job is
installed unless the user asks for one (MILESTONES WP-4.4 task 6).

Xonotic and Godot start **fullscreen** in the bench (T4 measures from Game Mode on), so the
run holds the GUI lock (CLAUDE.md hard rule 5) and the Wine lock:

```sh
# A scratch root (recommended): a suite run adds its games to the root's library (below).
export WINTOMAC_HOME="$DEV/it/bench-$(date +%s)" && test ! -e "$WINTOMAC_HOME"
wintomac artifacts import-local "$DEV/downloads"
# `artifacts install` takes one id; the suite needs these five (from import-local's cached archives).
for a in vkquake-1.37.0 librequake-0.09-beta-lite godot-4.7.2 godot-benchmarks-b059e38 xonotic-0.8.6; do
  wintomac artifacts install "component/$a" || break
done
# with-lock ends its command after 30 min by default; one --runs 1 pass took 51 min (Xonotic ~8 min a run),
# so these 3+1+3 runs take about 1.5 h for the three games (Xonotic's 7 alone about 56 min).
cargo xtask with-lock --timeout 14400 gui -- wintomac bench run --suite no-account   # 3 cold, 1 warm-up, 3 warm per game
cargo xtask bench compare bench/baselines/m4.json                     # the T6 gate; exit 1 on a regression
wintomac doctor --leaks
```

- A locked screen refuses the run before anything starts (`error=needs_user_action`, exit 4). A
  bad request (`--runs 0`, a suite the catalog does not have) is `invalid_input` (exit 1).
  Every run records its focus; `focus=` is `frontmost` only when every measured run was.
- **A suite run changes the root it runs on.** Each suite game's files are assembled under
  `$DATA/library/<id>/` (APFS clones of the installed archives' trees; Xonotic alone is about
  1.4 GB of files) and the game is added to that root's library (`game add`, idempotent), with its
  own prefix. Use a scratch root unless the user wants the suite's games on `$DEV/home`.
- The suite is every `catalog/testgames.toml` game with `suites = ["no-account"]` and a
  `benchmark`: vkQuake on LibreQuake (`+timedemo demo1`, windowed), Xonotic (`-benchmark
  demos/the-big-keybench.dem -benchmarkruns 4 -benchmarkruns_skipfirst`), and Godot's
  `basic_cull` scene on Vulkan, held for 20 s by a script the catalog adds to the game's folder
  (`benchmarks/wintomac/basic_cull_20s.gd`, decision 15 (a); about 2,390 frames a run at 120 Hz,
  about 2,270 from the first frame + 1 s, against `min_frames` 600). Godot's D3D12 twin stays
  out: it draws nothing on Wine vkd3d. UZDoom on Freedoom stays out on both backends: Freedoom's
  `DEMO1` is a vanilla demo, which UZDoom does not play, so `-timedemo demo1` gives no result and
  every row would be `invalid` (contract-changes "M4: WP-4.4" Q10e). A UZDoom-format demo
  recorded on real Wine could bring it back. On Vulkan it would also need a per-game layer that
  puts Vulkan first (R15).
- **The plan first.** Before its runs, each case asks the planner what it would launch. A game
  whose plan picks another graphics API than the case is about is **not run**, and both its rows
  are `invalid` with the reason: Xonotic's exe also names `d3d9.dll`, so it plans D3D9 (wined3d-GL)
  until a recipe puts OpenGL first (R14).
- `wintomac bench run <game-id>` benches one library game with its own arguments (HUD only, 60 s
  per run, no `min_frames`). The window rule below holds for it too: a game that gets Game Mode
  more than 10 s after its first window (a launcher first, a windowed splash, fullscreen only
  later) has every run left out and both rows `invalid` with figures 0, by design for now; see
  `docs/design/interfaces/wtm-diag.md`, "Deviations and open points".
- Cancelling the job stops the running game's session; nothing is left running to its timeout.

## What a run writes

`$DATA/diag/bench/<stamp>/`:

- `<case>.json`: the planned renderer, why the case was skipped (if it was), and every run: its
  session, `hud.csv` figures, measured window, outcome, focus, renderer, what a cold run emptied,
  why the run does not count (`invalid`), and the game's own results (timedemo lines from
  `wine.log`, DarkPlaces' `benchmark.log` and Godot's JSON copied beside it as
  `<case>-<run>-<file>`).
- `summary.json`: one row per case and cache state (`cold`, `warm`).

### The measured window

The figures come from each run's `hud.csv` inside T4's window (`wtm_diag::bench::Window`):

- **Start:** Game Mode on + 1 s (`game_mode_on_ms − first_window_ms + 1000` in HUD time, both from
  the session's metrics; [I] the HUD's first frame is taken as the first window). A run without
  both (windowed, as vkQuake, so no Game Mode; or before WP-4.2 measures them) starts at the first
  frame + 1 s. Each run records which (`window_from`: `game-mode+1s` or `first-frame+1s`) and
  where that is in HUD time (`window_from_ms`, ms after the first frame).
  Game Mode starts the window only when it came on within 10 s of the first window
  (`GAME_MODE_EDGE_MS`; T5 has it on within 1 s of fullscreen and frontmost). A later edge is in
  mid-benchmark (the game was not in Game Mode at its start, for instance because it was not
  frontmost): that run is measured from the first frame + 1 s and does not count (below).
  An edge inside the 10 s bound can still be in mid-benchmark (the 5 s Godot scene of 2026-11-14
  ran about 4.9 s after its first window; the "9.8 s" this said was its frames read twice; the
  20 s scene runs about 20 s): such a run counts if it has the frames (a 20 s Godot run with an
  edge at the 10 s limit keeps about 1,070), and its row says that its runs start apart (below).
- **End:** the end of the log, except for a game that idles after its benchmark (vkQuake after its
  timedemo): there the window ends at the frame count the game printed
  (`window_until_frame`), so the idle console is never measured.

| Key | Meaning |
|---|---|
| `fps_median` | 1 s over the median present interval, the median over the valid runs |
| `fps_p1_low` | 1 s over the 99th-percentile interval ("1 % low"), the median over the valid runs |
| `own_fps_milli` | (optional) the game's own FPS in thousandths: the median of a run's own results, then the median over the valid runs that have one ("The game's own FPS and the refresh cap") |
| `fps_capped_at_hz` | (optional) the display refresh (Hz) that the row's best FPS figure sits at: a change above it does not show (the same section) |
| `stutter_per_min_milli` | frames longer than twice the median, per minute, in thousandths |
| `frames` | frames measured, summed over the valid runs |
| `runs` | the valid measured runs |

### Valid runs

A measured run counts only when (`wtm_diag::bench::run_problem`):

- it ended as a benchmark ends: `clean_exit`, or `stopped_by_user` (the stop ladder at its
  timeout, for a game that idles afterwards); a crash, no window, a hang and so on do not count;
- Game Mode did not come on in mid-benchmark (more than 10 s after the first window): such a run
  ran partly outside Game Mode and partly inside, and its reason says how late the edge was
  (`Game Mode came on N ms into the run … its figures mix two states`);
- its window has an end where it needs one (a timedemo game that printed no result does not
  count: its window would run on into the idle console);
- it measured at least the case's `min_frames` (600 for the suite, T4). A run short of frames
  whose window Game Mode started says where the window started
  (`… (measured from Game Mode on + 1 s, N ms after the first frame)`): the missing frames may be
  before it, not missing from the game.

A run that does not count stays in `<case>.json` with its reason. A row with some runs left out
says so in `note`; a row with none left is `invalid` (its figures are 0). A row whose valid runs do
not share one `window_from` (Game Mode came on at the start of some and not of others) also says
so in `note`, with the count of each, and so does a row whose valid runs' windows start more than
1 s apart (`the valid runs' windows start up to N ms apart …`: Game Mode came on at different
times inside the 10 s). Read such a row's runs before keeping it as a baseline.

### Cold and warm

Cold runs start with the game's known shader caches emptied: DXVK's state caches beside the exe
and Godot's shader and pipeline caches in the game's prefix, which the plan names before the first
run. Each cold run records what it emptied (`emptied`). Of the suite, only Godot has such caches
today, so the other games' cold rows say `nothing was emptied`: the Metal shader cache of the
game's shim is not emptied yet (where it lives and whether it persists is WP-4.2's shader-cache
experiment, R6). Cold rows never gate.

### The game's own FPS and the refresh cap

`fps_median` is a present rate: what the Metal HUD saw reach the screen. Under vsync it stops at
the display's refresh, whatever the game renders. In the stored baseline every row reads 120 on
the built-in panel, while Xonotic counts about 300 fps itself. A gate on that figure alone passes
any slowdown that stays above the refresh (m4 follow-up "bench-fps-capped-at-refresh").

- **The game's own FPS.** Where a game's reader gives results (vkQuake's timedemo line on the
  console; DarkPlaces' `benchmark.log`, one line per `-benchmarkruns` pass), a run's own FPS is
  the median of those rates (of an even count the lower one: of DarkPlaces' four passes the
  second lowest, which leaves out a pass that stands apart), and the row's `own_fps_milli` is the
  median over its valid runs, in thousandths. A row whose valid runs did not all give a result
  says from how many it is (`note`). Godot's results file has frame times (`render_cpu`,
  `render_gpu`) and no rate, so its rows have none; `bench run <game-id>` has no reader, so
  neither do its rows.
- **Capped.** Each run records the refresh rates of the displays its plan saw
  (`display_refresh_milli_hz` in `<case>.json`, read from the session's `inputs.json`, the main
  display first). A row whose best FPS figure (its own FPS, else `fps_median`) is within 1 % of
  one of them sits at that refresh: `fps_capped_at_hz` names it and `note` says `FPS capped: …`.
  Such a row can show a drop below the refresh and nothing above it. 1 % is 118.8 to 121.2 at
  120 Hz (vkQuake's timedemo counted 119.6 to 119.9 in the kept runs). With several displays
  the first one that matches is named. A row none of whose valid runs recorded a display
  (records written before 2026-11-16; a session whose `inputs.json` was not written) is not
  marked, and its `note` says that this is not a finding: `no display recorded: whether the FPS
  figure is capped at a display's refresh is not known`.
- **In the stored baseline:** Xonotic's rows are not capped (own FPS 299.6 cold, 298.9 warm);
  vkQuake's are (its timedemo runs at the refresh: own FPS 119.9); Godot's are (HUD only, 120).

**Open: vkQuake's and Godot's rows are capped (a later step, on real Wine).** Until those two
benchmarks run faster than the display, T6 sees a slowdown in them only once it falls below the
refresh. That step has to find what holds each at the refresh and which arguments lift it, run
them on real Wine, and settle whether the uncapped runs replace the suite's rows or stand beside
them (T4's pacing gate, HUD p50 = 1 refresh, is about vsynced runs). Whether Godot's frame times
can gate as a figure of their own belongs to the same step.

## Baselines and the T6 gate

A baseline is a `summary.json` kept on purpose. After an approved run (attended row 56), check that
no row is `invalid` (a skipped Xonotic is, until R14), then copy the run's summary to
`bench/baselines/m4.json` and commit it:

```sh
S="$(ls -d "$WINTOMAC_HOME"/diag/bench/*/ | sort | tail -1)summary.json"
test "$(grep -c '"invalid"' "$S" || true)" -eq 0 && cp "$S" bench/baselines/m4.json
```

**The stored `m4.json` is the run of 2026-11-14, with its rows re-derived on 2026-11-16.** That
run's `hud.csv` files had frames twice wherever a HUD line started on the second twin of the last
line's frame (m4 follow-up "hud-twin-phase-rereports"), which inflated `frames` and the measured
time, moved the stutter rate and ended vkQuake's window halfway through its timedemo. The rows
were computed again from the run's kept `wine.log` files with the fixed parser, the same windows
and the same rules (the old parser gives the stored summary back byte for byte from those logs).
Five rows changed: the four of vkQuake and Xonotic, and `frames` of Godot's cold row (3103 to
3037: the first HUD line of its first cold run is now read as twins). `fps_median` and
`fps_p1_low` did not move, and Godot's warm row is as the run wrote it.

**Which run each row comes from (decision 15 (a), 2026-11-22).** vkQuake's and Xonotic's four rows
are the run of 2026-11-14 re-derived as above, and stay so. Godot's two rows are to be replaced
by those of the first suite run of the 20 s Godot case, and only those two (the user's answer of
2026-11-22: "Only Godot's two rows"); the top-level `at`, `focus` and `macos_build` stay the run of
2026-11-14's. That run's Godot rows are taken whatever its `focus=` is: a `focus=cli` run (the
game never frontmost, Game Mode `paused`, as the 2026-11-14 run was) is accepted and recorded,
which is Core's choice and not the user's, since the option the user picked spoke of a run with
the game in front. Until that run, the stored Godot rows are the 2026-11-14 ones, which this tree's
parser reads as `invalid` (below). The replay test names the run they come from
(`GODOT_RUN` in `crates/wtm-diag/tests/dev_bench_baseline.rs`) once they are written; keep that
run's root beside `$DEV/it/m4-56b`.

**Written on 2026-11-22 at about 23:30 (Core):** Godot's two rows now come from (q) of that night, `it/bench-q-1795403219/diag/bench/20261123T030928.804Z` (the build of `0b67f93`; the built-in panel alone, mains power, the user away; its seven Godot sessions `focus=cli`, Game Mode `paused`, `clean_exit`; 6810 frames cold and 6695 warm, 120 capped, stutter 0). Only the two `frames` figures changed. `bench/baselines/m4.json` sha256 is now `e85d018c…e731` (it was `76a13787…aa9e`); `GODOT_RUN` names the run, and the replay test passes. Keep `$DEV/it/bench-q-1795403219` beside `$DEV/it/m4-56b`.

The same day its rows got the two fields of "The game's own FPS and the refresh cap", again from
what the run kept and without another run: `own_fps_milli` from the records' `results` (vkQuake
119900 on both rows; Xonotic 299584 cold and 298861 warm), and `fps_capped_at_hz` 120 with its
note on vkQuake's and Godot's four rows, from the displays in each kept session's `inputs.json`
(the built-in panel at 120 Hz). No other figure moved. The run's own `summary.json` predates the
game's own FPS, so `bench compare` of that file against this baseline now fails vkQuake's and
Xonotic's warm rows (the figure the baseline gates on is missing from it); the replay below is
the check that the baseline is that run.

To check it again while the run is kept (`$DEV/it/m4-56b`; nothing is run, the logs are only
read):

```sh
cargo nextest run -p wtm-diag --run-ignored only -E 'test(=baseline_m4_is_the_kept_run_replayed)'
```

With `WTM_BASELINE_OUT=<file>` set, that test also writes the replayed summary to the file (it
is how the stored rows were made; use it after a change to what a row carries).

**Closed: Godot's frames were counted twice (decision 15 (a), 2026-11-22).** The Metal HUD
writes each frame's pair twice. Where its frame counter steps a frame for every pair on every
line (the Godot runs of the stored baseline: 98 frames for 98 pairs, line after line, on the
built-in panel), the numbers alone could not tell twins from a HUD that writes each frame once,
and `hud.csv` had every frame twice: about 1055 measured frames a Godot run where there are about
467, under the case's `min_frames` of 600. The parser now reads the lines' own NSLog stamps there
(`wtm_supervisor::hud`, "The lines' clock"): the line's intervals sum to twice the time between
its stamp and the one before (816 ms against 408 ms), so they are twins. Replayed over the 95
kept `wine.log` files with HUD lines under `$DEV/it`, every one now has each frame once: the 18
that change are the 17 Godot sessions (588 frames a run; the first cold run of 2026-11-14 539)
and one `d3d11tri` session of a display experiment (2026-11-20) whose first HUD line stepped a
frame per pair (3,430 rows for 6,761 pairs, now 3,381); the other 77 give their rows back byte for
byte. The user chose (a), a longer Godot run: the suite case runs `basic_cull` for
20 s, and only its two rows are measured again and replaced in `m4.json`:

```sh
# After a suite run whose Godot runs all pass the checks of Core's plan (no `invalid`, the
# built-in panel alone): copy its two Godot rows into the baseline, nothing else.
S="$(ls -d "$WINTOMAC_HOME"/diag/bench/*/ | sort | tail -1)summary.json"
python3 -I - "$S" bench/baselines/m4.json <<'PY'
import json, sys
new, path = json.load(open(sys.argv[1])), sys.argv[2]
text = open(path).read()
base, case = json.loads(text), "godot-benchmarks-vulkan"
rows = [c for c in new["cases"] if c["id"] == case]
assert [r["cache"] for r in rows] == ["cold", "warm"] and not any("invalid" in r for r in rows), rows
it = iter(rows)
base["cases"] = [next(it) if c["id"] == case else c for c in base["cases"]]
open(path, "w").write(json.dumps(base, indent=2, ensure_ascii=False) + ("\n" if text.endswith("\n") else ""))
PY
git diff --stat bench/baselines/m4.json   # the two Godot objects only
```

The script keeps every other byte of the file (run with the stored file as both its input and
its baseline, it writes the file back unchanged).

`bench compare` (`wintomac bench compare <baseline>` and `cargo xtask bench compare <baseline>
[--results <summary.json>]`) compares the newest summary **of the baseline's target** (a later
`bench run <game-id>` never stands in for the suite) with it:

- only `warm` rows gate (the median of 3 warm runs);
- a median FPS drop of 7 % or more fails (exactly −7 % fails);
- where the baseline row has the game's own FPS (`own_fps_milli`), that figure gates too, beside
  the HUD's median: a drop of 7 % or more fails (exactly −7 % fails). The median still gates,
  because it sees the presents themselves fall. A results row without the figure then fails: what
  the baseline gates on is missing (the game's results were not read, or the summary was written
  before 2026-11-16). A baseline row without it gates on the HUD's median alone, as before;
- a stutter rise of 25 % or more fails (a zero-stutter baseline: more than one stutter per minute);
- a baseline case the results lack, or have only as `invalid`, fails; a case the baseline lacks is
  listed and passes; a baseline row that is `invalid` never gates;
- a warm row that passes says on stderr what its pass does not show:
  - a capped figure, from the baseline row's `fps_capped_at_hz`: `ok, but … is capped at the
    display's refresh (120 Hz) in the baseline: T6 sees only a drop below it`. With the stored
    baseline that is vkQuake's and Godot's warm rows on every compare. A baseline row that
    carries no marker (written before 2026-11-16, or its runs recorded no display) says nothing
    about itself, so there the results row's marker speaks: `… in the results (the baseline row
    does not say whether its figure is): …`;
  - an own FPS that was not compared, where the results row has one and the baseline row has
    none (a baseline written before 2026-11-16): `ok, but the baseline row has no own FPS of
    the game, so the results' (298.9) was not compared: T6 saw the HUD's median alone`;
- each side's cap has its own key, as every other pair of the command: `case[i].fps_capped_at_hz`
  is the results row's (as in `bench run`), `case[i].baseline_fps_capped_at_hz` the baseline
  row's.

### Compare like with like: the stored baseline's conditions

The own-FPS gate has one row it can move today, Xonotic's warm row: 298.861 fps in the stored
baseline, so it fails at 277.940 fps or less. That is not much room against a change of
conditions, as the only other kept suite run shows:

| Run | Displays (each session's `inputs.json`) | The Mac | Xonotic warm, own FPS per run | Row | Against the baseline |
|---|---|---|---|---|---|
| 2026-11-14 (`$DEV/it/m4-56b`, the baseline) | the built-in panel alone (120 Hz) | left alone (the user away); Finder frontmost throughout, so the game never was (`focus=cli`, Game Mode `paused`) | 300.743, 298.129, 298.861 | 298.861 | |
| 2026-11-11 (`$DEV/it/m4-56`, marked tainted) | three (120, 60 and 165 Hz) | the user at the Mac (`focus=cli`) | 280.117, 279.751, 270.535 | 279.751 | −6.39 %: a pass by 0.61 points, with one run of the three at −9.5 % |

So a suite run is compared with the stored baseline only when it was made as the baseline was:
the built-in panel alone (no external display attached) and the Mac left alone for the whole
run. A Xonotic warm `own_fps_milli` near 278000, on either side of the line, is first a question
about the run: look at the displays in its sessions' `inputs.json`
(`display_refresh_milli_hz` in `xonotic.json` since 2026-11-16), at each run's `focus`, and at
what else the Mac was doing, and run the suite again under the baseline's conditions before
reading the figure as a regression.

One difference is built in: the bench asks for the game frontmost (attended-lite, above), and
the stored baseline's games never were. What a frontmost game with Game Mode on does to
Xonotic's own FPS has not been measured; the first such run says. If it moves the figure, the
baseline and the runs compared with it no longer share their conditions, and which run the
baseline should be is a question for that sitting (a baseline is replaced only from an approved
run).

`bench compare` cannot check any of this yet: a summary does not carry its runs' displays. A
later step could add them and have compare say when they differ from the baseline's.

The summary schema (`schema = 1`, `deny_unknown_fields` at the top; `invalid`, `note`,
`own_fps_milli` and `fps_capped_at_hz` are optional row fields, and a row without the last two
reads as having none):

```json
{
  "schema": 1,
  "target": "suite:no-account",
  "at": "2026-11-09T21:30:00.000Z",
  "macos_build": "25G83",
  "focus": "frontmost",
  "cases": [
    { "id": "xonotic", "cache": "warm", "renderer": "winemetalgl-3.7.0", "fps_median": 226,
      "fps_p1_low": 120, "stutter_per_min_milli": 3000, "frames": 13881, "runs": 3 }
  ]
}
```

`crates/wtm-diag/tests/fixtures/bench/baseline-example.json` is a fixture for the tests, with made-up
numbers. It is not a measurement; the measured baseline is `bench/baselines/m4.json` ("Baselines and the T6
gate" above).
