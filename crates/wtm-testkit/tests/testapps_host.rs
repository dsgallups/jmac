//! The test programs' Windows-free code, run on the Mac: what `inputtest` leaves on stdout when a
//! run ends, without Wine.
//!
//! `inputtest.exe` keeps its counters, its event log, its summary and what ends a run in
//! `testapps/src/inputtest_core.h`, which is plain C. `testapps/host/inputtest_core_test.c`
//! includes that same header and plays `inputtest.c`'s part around it. Each case here builds it
//! with the Mac's `cc`, runs one scenario and compares its stdout with the text the Windows
//! program must print. The harness keeps stdout fully buffered, as the UCRT does for the Windows
//! program, and a process that Wine ends leaves through `_exit`, so a line that was not flushed
//! is not in the output.
//!
//! The scenarios run the header only. The other half of a session end is `inputtest.c`'s window
//! procedure handing the two session messages to it, which needs Windows to run. Two things hold
//! that half: the last case here reads the two `case` arms from the source and compares them with
//! the calls they must make, and `testapps/Makefile` builds `inputtest` with
//! `-Werror=unused-function`, so a core function the program no longer calls fails
//! `cargo xtask testapps`.
//!
//! What this cannot show: that Wine sends `WM_ENDSESSION` for a Dock Quit and ends the process
//! when the message returns. That is queue row 54's step on real Wine
//! (docs/design/experiments/m4-native-feel.md, `quit_dock_game`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use wtm_testkit::proc;

fn testapps() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testapps")
}

/// Builds the harness and runs one scenario: its stdout.
fn scenario(name: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("inputtest_core_test");
    let apps = testapps();
    let built = proc::run_captured(
        Command::new("cc")
            .args(["-std=gnu11", "-Wall", "-Wextra", "-I"])
            .arg(apps.join("src"))
            .arg("-o")
            .arg(&exe)
            .arg(apps.join("host/inputtest_core_test.c")),
        Duration::from_secs(120),
    )
    .expect("the Mac's C compiler (cc) starts");
    assert!(built.success(), "cc failed: {built:?}");
    let run = proc::run_captured(Command::new(&exe).arg(name), Duration::from_secs(20)).unwrap();
    assert_eq!(run.code(), Some(0), "{name}: {run:?}");
    assert_eq!(run.stderr, "", "{name}: {run:?}");
    run.stdout
}

/// Row 54's run A, as it must end from now on: the two session lines, then the run's summary.
const DOCK_QUIT: &str = "\
[   0.107] info   logging for 350 s
[ 183.999] focus  gained
[ 184.011] session queryendsession lparam=0x00000000
[ 184.011] session endsession end=1 lparam=0x00000000
[ 184.011] info   session is ending
summary_seconds=184.0
key_down=0
key_up=0
key_repeat=0
sys_key_down=0
sys_key_up=0
distinct_vkeys=0
chars=0
dead_chars=0
modifiers_seen=none
mouse_moves=0
mouse_buttons=left:0 right:0 middle:0 x1:0 x2:0 dblclick:0
wheel_v=0
wheel_h=0
raw_mouse_events=0
raw_mouse_dx=0
raw_mouse_dy=0
raw_mouse_button_events=0
raw_mouse_wheel_events=0
raw_keyboard_events=0
raw_hid_events=0
raw_device_changes=0
xinput_dll=xinput1_4.dll
xinput_pads_seen=0
xinput_events=0
xinput_button_presses=0
dinput_devices=0
dinput_events=0
dinput_button_presses=0
focus_gained=1
focus_lost=0
queryendsession=1
endsession=1
sc_close=0
wm_close=0
PASS input
";

/// Queue row 54 (WP-4.2), 2026-11-14: a Dock Quit ends Windows' session, and Wine ends the
/// process with `TerminateProcess` as soon as `WM_ENDSESSION` returns, so `inputtest` never got
/// to the summary it printed after its message loop: the log ended at the `session endsession`
/// line, without the counts. The run now ends inside the message, summary and verdict flushed.
#[test]
fn inputtest_prints_its_summary_before_a_session_end_terminates_it() {
    let out = scenario("dock-quit");
    let after = out
        .split_once("session endsession end=1 lparam=0x00000000\n")
        .map(|(_, after)| after)
        .unwrap_or_else(|| panic!("no `session endsession end=1` line:\n{out}"));
    assert!(
        !after.is_empty(),
        "the log ends at the `session endsession` line: no summary was printed and flushed \
         before the process was ended:\n{out}"
    );
    assert_eq!(out, DOCK_QUIT);
}

/// `--mouse`, and a session end (a logout's `ENDSESSION_LOGOFF`) that nothing follows.
const OUTLIVES_SESSION_END: &str = "\
[   0.100] info   logging for 20 s
mouse_second=0 raw_dx=0 raw_dy=0 raw_events=0 move_dx=0 move_dy=0 moves=0
[   1.500] session queryendsession lparam=0x80000000
[   1.500] session endsession end=1 lparam=0x80000000
mouse_second=1 raw_dx=5 raw_dy=-3 raw_events=1 move_dx=4 move_dy=-2 moves=1
[   1.500] info   session is ending
summary_seconds=1.5
key_down=0
key_up=0
key_repeat=0
sys_key_down=0
sys_key_up=0
distinct_vkeys=0
chars=0
dead_chars=0
modifiers_seen=none
mouse_moves=1
mouse_buttons=left:0 right:0 middle:0 x1:0 x2:0 dblclick:0
wheel_v=0
wheel_h=0
raw_mouse_events=1
raw_mouse_dx=5
raw_mouse_dy=-3
raw_mouse_button_events=0
raw_mouse_wheel_events=0
raw_keyboard_events=0
raw_hid_events=0
raw_device_changes=0
xinput_dll=none
xinput_pads_seen=0
xinput_events=0
xinput_button_presses=0
dinput_devices=0
dinput_events=0
dinput_button_presses=0
focus_gained=0
focus_lost=0
queryendsession=1
endsession=1
sc_close=0
wm_close=0
mouse_dx_sum=5
mouse_dy_sum=-3
mouse_move_dx_sum=4
mouse_move_dy_sum=-2
mouse_seconds_with_motion=1
PASS input
";

/// `inputtest` does not quit by itself at a session end. If nothing ends the process, its loop
/// runs on to the end of its time, and the session end's summary stays the whole run's: the
/// last, partial second of `--mouse` is in it, and no later second, event, session end or second
/// summary follows the one verdict line (testapps/README.md "Output contract").
#[test]
fn inputtest_prints_nothing_more_when_it_outlives_a_session_end() {
    assert_eq!(scenario("outlives-session-end"), OUTLIVES_SESSION_END);
}

const CANCELLED_SESSION_END: &str = "\
[   0.100] info   logging for 15 s
[   5.000] session queryendsession lparam=0x00000000
[   5.000] session endsession end=0 lparam=0x00000000
[   6.000] focus  lost
[  15.000] info   time is up
summary_seconds=15.0
key_down=0
key_up=0
key_repeat=0
sys_key_down=0
sys_key_up=0
distinct_vkeys=0
chars=0
dead_chars=0
modifiers_seen=none
mouse_moves=0
mouse_buttons=left:0 right:0 middle:0 x1:0 x2:0 dblclick:0
wheel_v=0
wheel_h=0
raw_mouse_events=0
raw_mouse_dx=0
raw_mouse_dy=0
raw_mouse_button_events=0
raw_mouse_wheel_events=0
raw_keyboard_events=0
raw_hid_events=0
raw_device_changes=0
xinput_dll=none
xinput_pads_seen=0
xinput_events=0
xinput_button_presses=0
dinput_devices=0
dinput_events=0
dinput_button_presses=0
focus_gained=0
focus_lost=1
queryendsession=1
endsession=1
sc_close=0
wm_close=0
PASS input
";

/// `WM_ENDSESSION` with FALSE (a window refused the query, so the session goes on) ends nothing:
/// the events after it are logged and the summary comes at the end of the run, as before.
#[test]
fn inputtest_logs_on_after_a_cancelled_session_end() {
    assert_eq!(scenario("cancelled-session-end"), CANCELLED_SESSION_END);
}

const TIME_UP: &str = "\
[   0.731] info   logging for 5 s
[   0.802] focus  gained
[   5.004] raw    mouse move dx=59 dy=-155 (10 events)
[   5.004] info   time is up
summary_seconds=5.0
key_down=2
key_up=2
key_repeat=3
sys_key_down=1
sys_key_up=1
distinct_vkeys=3
chars=1
dead_chars=1
modifiers_seen=LShift,LAlt
mouse_moves=183
mouse_buttons=left:4 right:0 middle:0 x1:1 x2:0 dblclick:1
wheel_v=-240
wheel_h=120
raw_mouse_events=102
raw_mouse_dx=567
raw_mouse_dy=-121
raw_mouse_button_events=6
raw_mouse_wheel_events=2
raw_keyboard_events=6
raw_hid_events=40
raw_device_changes=3
xinput_dll=xinput1_4.dll
xinput_pads_seen=1
xinput_events=5
xinput_button_presses=2
dinput_devices=1
dinput_device=0 DualSense Wireless Controller
dinput_events=4
dinput_button_presses=1
focus_gained=1
focus_lost=0
queryendsession=0
endsession=0
sc_close=0
wm_close=0
PASS input
";

/// The plain end of a run keeps its text, key for key (the controllers page's reader and the
/// attended rows read it): the pending raw-mouse batch, the reason, every count, the verdict.
#[test]
fn inputtest_summary_at_the_end_of_its_time() {
    assert_eq!(scenario("time-up"), TIME_UP);
}

/// `inputtest.c`'s window procedure, from its signature to its closing brace, without comments.
fn window_procedure() -> String {
    let path = testapps().join("src/inputtest.c");
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let (_, from) = src
        .split_once("static LRESULT CALLBACK wndproc(")
        .expect("inputtest.c defines `static LRESULT CALLBACK wndproc(`");
    let (body, _) = from
        .split_once("\n}\n")
        .expect("wndproc has a closing brace");
    // No string in the window procedure holds a `/*`, so a comment is what lies between the marks.
    let mut code = String::new();
    let mut rest = body;
    while let Some((before, comment)) = rest.split_once("/*") {
        code.push_str(before);
        code.push(' ');
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    code + rest
}

/// What the window procedure does for `message`: the text of its one `case <message>:` arm, up to
/// the next `case`, with each run of white space as one space.
fn arm(window_procedure: &str, message: &str) -> String {
    let label = format!("case {message}:");
    let mut found = window_procedure.match_indices(&label);
    let (at, _) = found
        .next()
        .unwrap_or_else(|| panic!("inputtest.c's wndproc has no `{label}` arm"));
    assert!(
        found.next().is_none(),
        "inputtest.c's wndproc has more than one `{label}` arm"
    );
    let arm = &window_procedure[at + label.len()..];
    let arm = arm.split_once("case ").map_or(arm, |(arm, _)| arm);
    arm.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The scenarios above run `inputtest_core.h`; none of them compiles `inputtest.c`. Its window
/// procedure is what makes a Dock Quit reach the core: `WM_QUERYENDSESSION` must be answered
/// TRUE (FALSE cancels the session end), and `WM_ENDSESSION` must call `on_endsession` with
/// "the session does end" taken from wParam. With int/m4's arm (count, log, return) the program
/// still builds and every scenario above still passes, while the built program has row 54's bug
/// again; with `on_endsession(0, …)` not even the compiler warns.
///
/// So the two arms are pinned as text. Whoever changes one on purpose changes the pin with it,
/// and runs row 54's Dock Quit step on real Wine again (testapps/README.md, "inputtest quit
/// lines"): that step stays the only proof of what the arms do.
#[test]
fn inputtest_window_procedure_hands_the_session_messages_to_the_core() {
    let wndproc = window_procedure();
    assert_eq!(
        arm(&wndproc, "WM_QUERYENDSESSION"),
        "on_queryendsession((unsigned long long)(ULONG_PTR)l); return TRUE;",
        "inputtest.c's WM_QUERYENDSESSION arm: it counts and logs through the core and answers \
         TRUE, which lets the session end"
    );
    assert_eq!(
        arm(&wndproc, "WM_ENDSESSION"),
        "on_endsession(w != 0, (unsigned long long)(ULONG_PTR)l); return 0;",
        "inputtest.c's WM_ENDSESSION arm: it must hand the message to the core's on_endsession, \
         with wParam as `end`, or a Dock Quit's log ends at the `session endsession` line again \
         (queue row 54); it must do nothing else (inputtest does not quit by itself)"
    );
}
