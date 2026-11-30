//! UI self-tests inside the real WKWebView (ARCHITECTURE §16.3 "Parallel UI work", §19; S05 §3).
//!
//! `WINTOMAC_SELFTEST=<suite>` (usually with `WINTOMAC_FAKE_CORE=1`): the page asks
//! `selftest_config`, runs the suite (`app/src/lib/selftest/`), and sends the report to
//! `selftest_report`, which prints one `SELFTEST {json}` line on stdout and exits 0 (pass) or 1
//! (fail). A watchdog exits 2 after [`watchdog_for`] the suite if the page never reports (blank
//! page, JS error before the suite starts). The window is an ordinary window, never fullscreen.
//!
//! The [`QUIT_SUITE`] is the exception: it has no page and its report is printed by the process's
//! last act, because it tests that last act ([`start_quit`]).

use crate::menu::MenuEntry;
use crate::notify::NoteRecord;
use crate::state::{AppState, Mode};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tauri::Manager;
use wintomac_core::CoreApi;
use wintomac_core::api::{PlanTarget, RunRequest};
use wintomac_core::model::{SessionId, SessionState};

/// How long a self-test may run before the app exits 2. The acceptance gate's own `alarm` is 90 s
/// for the M1 suites.
pub const WATCHDOG: Duration = Duration::from_secs(60);

/// The longer watchdog of the M3 and M4 suites, whose acceptance `alarm` is 120 s (MILESTONES
/// WP-3.5, WP-4.8).
pub const WATCHDOG_SLICE: Duration = Duration::from_secs(105);

/// The M4 UI suite (MILESTONES WP-4.8), run once per FakeCore scenario (`m4`, `m4-readonly`).
pub const UI_M4_SUITE: &str = "ui-m4";

/// The watchdog for `suite`: [`WATCHDOG_SLICE`] for `ui-slice`, `smoke-real`, `notify-live`,
/// `ui-m4` and `quit`, [`WATCHDOG`] for the rest.
pub fn watchdog_for(suite: &str) -> Duration {
    match suite {
        "ui-slice" | "smoke-real" | "notify-live" | UI_M4_SUITE | QUIT_SUITE => WATCHDOG_SLICE,
        _ => WATCHDOG,
    }
}

/// `WINTOMAC_SELFTEST=quit`: plays something, then quits the way Cmd-Q does. See [`start_quit`].
pub const QUIT_SUITE: &str = "quit";

/// The program the `quit` suite plays on the real core (a Unix path); FakeCore plays a script.
pub const QUIT_EXE_ENV: &str = "WINTOMAC_SELFTEST_EXE";

/// Its arguments, split on spaces.
pub const QUIT_ARGS_ENV: &str = "WINTOMAC_SELFTEST_ARGS";

/// FakeCore's step in the `quit` suite: a scripted session outlives the watchdog, so only a stop
/// can end it, and a run that ends with no session left was stopped by the quit.
pub const QUIT_FAKE_STEP: Duration = Duration::from_secs(600);

const QUIT_FAKE_EXE: &str = "/tmp/quit-suite.exe";

/// How long the real game gets to reach its window, and to run at all if the quit never comes.
const QUIT_WINDOW_WAIT: Duration = Duration::from_secs(60);
const QUIT_GAME_S: u32 = 120;

/// Exit codes.
pub const EXIT_PASS: i32 = 0;
pub const EXIT_FAIL: i32 = 1;
pub const EXIT_TIMEOUT: i32 = 2;

/// What the page runs (`selftest_config`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelftestConfig {
    /// The suite name from `WINTOMAC_SELFTEST` (`ui`, `smoke`, …). The page reports an unknown
    /// suite as a failure.
    pub suite: String,
    /// Whether the app runs on `FakeCore`; suites that need scripted data fail without it.
    pub fake_core: bool,
}

/// One check of a suite.
///
/// An IPC input. It also derives `Serialize`, only to print the `SELFTEST` line; with no optional
/// fields both directions have the same shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelftestCheck {
    pub name: String,
    pub ok: bool,
    /// What was seen (on failure: what was expected).
    pub detail: String,
    pub ms: u32,
}

/// The page's verdict (`selftest_report`); see [`SelftestCheck`] for the derives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelftestReport {
    pub suite: String,
    pub ok: bool,
    pub checks: Vec<SelftestCheck>,
    pub notes: Vec<String>,
}

/// What the native shell shows, for the `ui` suite (`selftest_probe`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SelftestProbe {
    /// The Dock badge (the number of active jobs), `null` when cleared.
    pub dock_badge: Option<String>,
    /// Whether the Dock tile's progress bar is shown.
    pub dock_bar: bool,
    /// Its value (0–100), `null` when hidden or indeterminate.
    pub dock_percent: Option<u8>,
    /// The app's items in the installed menu bar.
    pub menu: Vec<MenuEntry>,
    /// The native notifications so far, oldest first, and what became of each (a self-test run
    /// records them without posting: `suppressed`).
    pub notifications: Vec<NoteRecord>,
}

/// The page's suite, if it has one: the [`QUIT_SUITE`] runs here, and its page is an ordinary page.
pub fn config(mode: &Mode) -> Option<SelftestConfig> {
    mode.selftest
        .as_ref()
        .filter(|_| !mode.is_quit_suite())
        .map(|suite| SelftestConfig {
            suite: suite.clone(),
            fake_core: mode.fake_core,
        })
}

/// Whether a report passes: `ok`, at least one check, every check ok, and the suite that was asked
/// for (a page cannot pass a run by reporting another suite).
pub fn passed(mode: &Mode, r: &SelftestReport) -> bool {
    mode.selftest.as_deref() == Some(r.suite.as_str())
        && r.ok
        && !r.checks.is_empty()
        && r.checks.iter().all(|c| c.ok)
}

/// The `SELFTEST` line.
pub fn line(r: &SelftestReport) -> String {
    match serde_json::to_string(r) {
        Ok(json) => format!("SELFTEST {json}"),
        Err(e) => format!(r#"SELFTEST {{"ok":false,"notes":["report did not serialise: {e}"]}}"#),
    }
}

/// Prints the report and returns the exit code; `None` outside a self-test run.
pub fn finish(mode: &Mode, r: &SelftestReport) -> Option<i32> {
    mode.selftest.as_ref()?;
    println!("{}", line(r));
    for c in &r.checks {
        eprintln!(
            "selftest {} {}: {} ({} ms) {}",
            r.suite,
            if c.ok { "ok" } else { "FAILED" },
            c.name,
            c.ms,
            c.detail
        );
    }
    Some(if passed(mode, r) {
        EXIT_PASS
    } else {
        EXIT_FAIL
    })
}

/// Starts the [`QUIT_SUITE`]: a session, then `terminate:`, the message Cmd-Q, the Quit menu item
/// and Dock Quit send, queued the way the Dock's Apple Event is. It is sent to the app itself, so
/// no Apple Event and no Automation prompt. The app answers `applicationShouldTerminate:` "later",
/// stops the games and then replies ([`crate::quit`]).
///
/// That path ends the process inside the event loop with status 0 whatever happened, so the
/// verdict is the `SELFTEST` line [`quit_line`] prints when the quit's games have stopped, and a
/// run that comes back out of the loop took another way out and fails ([`crate::run`]).
pub fn start_quit<R: tauri::Runtime>(app: tauri::AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let fail = |message: &str| {
            println!("{}", quit_line(0, 0, 0, Some(message)));
            app.exit(EXIT_FAIL);
        };
        let core = app.state::<AppState>().core.clone();
        match play(core.as_ref()).await {
            Ok(session) if wintomac_core::terminate_app() => {
                log::info!("self-test quit: {session} is live, terminate: is queued");
            }
            Ok(_) => fail("terminate: was not sent"),
            Err(message) => fail(&message),
        }
    });
}

/// Starts the session the [`QUIT_SUITE`] quits on. A real game is waited for until it runs: a stop
/// aimed at its window is the rung worth testing. FakeCore's stays `Starting` until stopped.
async fn play(core: &dyn CoreApi) -> Result<SessionId, String> {
    let exe = std::env::var(QUIT_EXE_ENV).ok();
    let real = exe.is_some();
    let args = std::env::var(QUIT_ARGS_ENV).unwrap_or_default();
    let session = core
        .run(RunRequest {
            target: PlanTarget::Exe(exe.unwrap_or_else(|| QUIT_FAKE_EXE.to_owned())),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(QUIT_GAME_S),
            args: args.split_whitespace().map(str::to_owned).collect(),
        })
        .await
        .map_err(|e| e.message)?
        .session;
    if real {
        until_running(core, &session).await?;
    }
    Ok(session)
}

async fn until_running(core: &dyn CoreApi, session: &SessionId) -> Result<(), String> {
    let end = Instant::now() + QUIT_WINDOW_WAIT;
    loop {
        let state = core
            .sessions_list()
            .await
            .map_err(|e| e.message)?
            .into_iter()
            .find(|s| s.id == *session)
            .map(|s| s.state);
        match state {
            Some(SessionState::Running { .. }) => return Ok(()),
            Some(SessionState::Exited { outcome }) => {
                return Err(format!("the game ended by itself: {outcome:?}"));
            }
            _ if Instant::now() > end => return Err("the game never ran".to_owned()),
            _ => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

/// The [`QUIT_SUITE`]'s `SELFTEST` line: `asked` live sessions were stopped and `left` still ran
/// `ms` later. It passes when the quit found a session and left none.
pub fn quit_line(asked: usize, left: usize, ms: u32, failed: Option<&str>) -> String {
    let ok = failed.is_none() && asked > 0 && left == 0;
    line(&SelftestReport {
        suite: QUIT_SUITE.to_owned(),
        ok,
        checks: vec![SelftestCheck {
            name: "games-stopped-at-exit".to_owned(),
            ok,
            detail: failed.map_or_else(|| format!("asked={asked} left={left}"), str::to_owned),
            ms,
        }],
        notes: Vec::new(),
    })
}

/// Exits the app with [`EXIT_TIMEOUT`] if the page has not reported after [`watchdog_for`] the
/// suite.
pub fn start_watchdog<R: tauri::Runtime>(app: tauri::AppHandle<R>, suite: String) {
    let limit = watchdog_for(&suite);
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        let r = SelftestReport {
            suite,
            ok: false,
            checks: Vec::new(),
            notes: vec![format!(
                "timeout: the page did not report within {} s",
                limit.as_secs()
            )],
        };
        println!("{}", line(&r));
        app.exit(EXIT_TIMEOUT);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(suite: &str) -> Mode {
        Mode {
            fake_core: true,
            selftest: Some(suite.into()),
        }
    }

    fn report(suite: &str, oks: &[bool]) -> SelftestReport {
        SelftestReport {
            suite: suite.into(),
            ok: true,
            checks: oks
                .iter()
                .enumerate()
                .map(|(i, ok)| SelftestCheck {
                    name: format!("c{i}"),
                    ok: *ok,
                    detail: String::new(),
                    ms: 1,
                })
                .collect(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn selftest_pass_needs_the_right_suite_and_every_check() {
        let m = mode("ui");
        assert!(passed(&m, &report("ui", &[true, true])));
        assert!(!passed(&m, &report("ui", &[true, false])));
        assert!(!passed(&m, &report("ui", &[])), "no checks is not a pass");
        assert!(!passed(&m, &report("smoke", &[true])), "another suite");
        let mut r = report("ui", &[true]);
        r.ok = false;
        assert!(!passed(&m, &r));
        assert_eq!(finish(&m, &report("ui", &[true])), Some(EXIT_PASS));
        assert_eq!(finish(&m, &report("ui", &[false])), Some(EXIT_FAIL));
        assert_eq!(finish(&Mode::default(), &report("ui", &[true])), None);
    }

    #[test]
    fn selftest_watchdog_fits_each_suites_alarm() {
        assert_eq!(watchdog_for("ui"), WATCHDOG);
        assert_eq!(watchdog_for("smoke"), WATCHDOG);
        for s in [
            "ui-slice",
            "smoke-real",
            "notify-live",
            UI_M4_SUITE,
            QUIT_SUITE,
        ] {
            assert_eq!(watchdog_for(s), WATCHDOG_SLICE);
        }
        // Both stay under their gates' `alarm` (90 s for M1, 120 s for M3), leaving time to exit.
        assert!(WATCHDOG < Duration::from_secs(90));
        assert!(WATCHDOG_SLICE < Duration::from_secs(120));
    }

    #[test]
    fn the_quit_suite_has_no_page_and_needs_a_session_stopped() {
        assert_eq!(config(&mode(QUIT_SUITE)), None, "its page stays ordinary");
        let verdict = |l: String| {
            let json: serde_json::Value =
                serde_json::from_str(l.strip_prefix("SELFTEST ").unwrap()).unwrap();
            assert_eq!(json["suite"], QUIT_SUITE);
            json["ok"].as_bool().unwrap()
        };
        assert!(verdict(quit_line(1, 0, 900, None)));
        assert!(!verdict(quit_line(0, 0, 0, None)), "nothing was running");
        assert!(
            !verdict(quit_line(1, 1, 30_000, None)),
            "it outlived the app"
        );
        assert!(!verdict(quit_line(0, 0, 0, Some("no game"))));
    }

    #[test]
    fn selftest_line_is_one_json_line() {
        let l = line(&report("ui", &[true]));
        assert!(l.starts_with("SELFTEST {"), "{l}");
        assert!(!l.contains('\n'));
        let json: serde_json::Value = serde_json::from_str(&l["SELFTEST ".len()..]).unwrap();
        assert_eq!(json["suite"], "ui");
        assert_eq!(json["checks"][0]["ok"], true);
        assert_eq!(
            config(&mode("ui")),
            Some(SelftestConfig {
                suite: "ui".into(),
                fake_core: true
            })
        );
        assert_eq!(config(&Mode::default()), None);
    }
}
