//! wintomac-app: the Tauri v2 desktop app (ARCHITECTURE §16). Owner: Team UI (WP-0.6, WP-1.9).
//!
//! The app is a thin shell: every command is a one-line call into `wintomac_core::CoreApi`, and
//! the UI rebuilds its state from the core's event bus (`subscribe` → `Snapshot` + `CoreEvent`s
//! over a `Channel`). What lives here:
//! - [`commands`]: every IPC command and the specta builder ([`commands::specta_builder`]);
//! - [`bindings`]: the `app/src/lib/bindings.ts` export;
//! - [`sink::ChannelSink`]: the core's `EventSink`/`LogSink`/`InputSink` over a `Channel`;
//! - [`state::Mode`]: `WINTOMAC_FAKE_CORE=1` (serve everything from `FakeCore`) and
//!   `WINTOMAC_SELFTEST=<suite>` ([`selftest`]);
//! - crash handling: the core's panic hook (`crash/<ts>.log`), a reload when the WebView content
//!   process dies ([`webview`]), and the Svelte root error boundary (in `app/src`);
//! - [`events`]: deep links, which always land on a confirmation screen, and menu clicks;
//! - the Mac-native shell (§16.1): the overlay title bar and sidebar vibrancy (tauri.conf.json),
//!   the native menu bar ([`menu`]), the Dock tile's badge and progress ([`dock`]) and native
//!   notifications ([`notify`]);
//! - game art over the `wtm://art/<game>/<kind>` scheme ([`art`], §16.4).
#![forbid(unsafe_code)]

pub mod alert;
pub mod art;
pub mod bindings;
pub mod commands;
pub mod dock;
pub mod errorwords;
pub mod events;
pub mod menu;
pub mod notify;
pub mod quit;
pub mod selftest;
pub mod sink;
pub mod state;
pub mod webview;

#[cfg(test)]
mod strings_tests;

use crate::art::{ArtSource, CacheArt};
use crate::dock::DockView;
use crate::state::{AppState, Mode};
use std::process::ExitCode;
use std::sync::Arc;
use tauri::window::{ProgressBarState, ProgressBarStatus};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_window_state::StateFlags;
use wintomac_core::{Core, CoreApi, CoreConfig, DataRoot, FakeCore, crash};

/// The main window's label (tauri.conf.json).
pub const MAIN_WINDOW: &str = "main";

/// Starts the app; returns only when it exits.
pub fn run() -> ExitCode {
    let mode = Mode::from_env();
    let root = DataRoot::from_env();
    if let Ok(r) = &root {
        crash::install("wintomac-app", r.crash_dir());
    }
    #[cfg(debug_assertions)]
    if std::env::var_os("WINTOMAC_DEBUG_PANIC").is_some_and(|v| v == "1") {
        panic!("WINTOMAC_DEBUG_PANIC=1: deliberate panic to test the crash hook");
    }
    // The real core, for what only it does: the Steam client's idle stop, for the app's life. A
    // self-test must not stop a client the user started.
    let mut idle_core = None;
    // FakeCore touches no disk, so its art is generated; the real core's comes from the cache.
    let (core, art_source): (Arc<dyn CoreApi>, ArtSource) = if mode.fake_core {
        let fake = if mode.is_quit_suite() {
            FakeCore::with_step(selftest::QUIT_FAKE_STEP)
        } else {
            FakeCore::new()
        };
        (Arc::new(fake), ArtSource::Generated)
    } else {
        match &root {
            Ok(root) => {
                let real = Arc::new(Core::new(CoreConfig::app(root.clone())));
                if !mode.is_selftest() {
                    idle_core = Some(real.clone());
                }
                (
                    real,
                    ArtSource::Cache(CacheArt::new(root.data.join("cache").join("art"))),
                )
            }
            Err(e) => {
                eprintln!("jmac: {}", e.message);
                return ExitCode::FAILURE;
            }
        }
    };
    let builder = commands::specta_builder();
    let reload = webview::ReloadPolicy::default();
    let selftest = mode.selftest.clone();
    let is_selftest = mode.is_selftest();
    let quit_suite = mode.is_quit_suite();
    let mut idle_at_exit = idle_core.clone();

    let mut app = tauri::Builder::default();
    // Single-instance first (§16.4): a second launch focuses this window and forwards its deep
    // links. A self-test run is its own process: handing off to a running app would "pass" a test
    // that never ran, so it skips the plugin.
    if !mode.is_selftest() {
        app = app.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            focus_main(app);
        }));
    }
    app = app
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init());
    // Remembered window geometry, never fullscreen (a restored fullscreen window would take over
    // the screen); not in self-test runs, which must not change what the user's app restores.
    if !mode.is_selftest() {
        app = app.plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::all() - StateFlags::FULLSCREEN)
                .build(),
        );
    }
    app = app
        .plugin(log_plugin(&mode, root.as_ref().ok()))
        .manage(AppState::new(core, mode))
        .register_asynchronous_uri_scheme_protocol(art::SCHEME, move |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let source = art_source.clone();
            tauri::async_runtime::spawn(async move {
                let core = app.state::<AppState>().core.clone();
                let r = art::respond(core.as_ref(), &source, request.method(), request.uri()).await;
                responder.respond(r);
            });
        })
        .invoke_handler(builder.invoke_handler())
        .menu(menu::build)
        .on_menu_event(|app, event| menu::on_event(app, event.id().as_ref()))
        .on_web_content_process_terminate(move |wv| webview::handle_terminate(&reload, wv))
        .setup(move |app| {
            builder.mount_events(app);
            create_main_window(app.handle(), is_selftest)?;
            let dock_handle = app.handle().clone();
            app.state::<AppState>()
                .dock
                .set_applier(Arc::new(move |v: &DockView| show_dock(&dock_handle, v)));
            let (post_handle, focus_handle) = (app.handle().clone(), app.handle().clone());
            app.state::<AppState>().notifier.set_poster(
                Arc::new(move |n: &notify::Note| post_note(&post_handle, n)),
                Arc::new(move || main_focused(&focus_handle)),
            );
            let handle = app.handle().clone();
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    deep_link(&handle, url.as_str());
                }
            });
            // A cold start from a link: the URLs that launched the app.
            if let Ok(Some(urls)) = app.deep_link().get_current() {
                for url in urls {
                    deep_link(app.handle(), url.as_str());
                }
            }
            if let Some(suite) = selftest {
                log::info!("self-test `{suite}` starting");
                selftest::start_watchdog(app.handle().clone(), suite);
            }
            if quit_suite {
                selftest::start_quit(app.handle().clone());
            }
            if let Some(core) = idle_core {
                // `$DATA/bin/jmac`, the CLI's link to this binary, at every start
                // (ARCHITECTURE §24; WP-4.5.2, G11).
                let link = core.clone();
                tauri::async_runtime::spawn(async move { link.refresh_cli_link().await });
                tauri::async_runtime::spawn(async move { core.steam_idle_stop().await });
            }
            let core = app.state::<AppState>().core.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(s) = core.settings_get().await {
                    apply_verbose_logs(s.verbose_logs);
                }
            });
            Ok(())
        });
    match app.build(tauri::generate_context!()) {
        Ok(app) => {
            // The system's quit (`terminate:`) asks the app first, and the games stop while the
            // main thread keeps running (`quit`). Installed now: the event loop's delegate exists,
            // and its run loop has not started.
            quit::install(app.handle(), idle_at_exit.clone());
            let code = app.run_return(move |app, event| match event {
                // The last window closed, or `app.exit(0)`: the same quit as Cmd-Q.
                tauri::RunEvent::ExitRequested { code, api, .. } => {
                    if quit::defer_exit(app, code) {
                        api.prevent_exit();
                    }
                }
                // On `Exit`, not after the loop: a normal quit never comes back from it. Whatever
                // reaches it with the quit's work not done does it here.
                tauri::RunEvent::Exit => quit::at_exit(app, idle_at_exit.take()),
                _ => {}
            });
            // The `quit` suite's `terminate:` ends the process inside the loop.
            exit_code(if quit_suite {
                selftest::EXIT_FAIL
            } else {
                code
            })
        }
        Err(e) => {
            eprintln!("jmac: the app could not start: {e}");
            ExitCode::FAILURE
        }
    }
}

fn exit_code(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// Queues a deep link for the UI's confirmation screen and brings the window forward. Links that
/// do not parse are logged and dropped.
fn deep_link<R: Runtime>(app: &AppHandle<R>, url: &str) {
    match events::parse_deep_link(url) {
        Some(link) => {
            log::info!("deep link {:?} {}", link.action, link.target);
            app.state::<AppState>().app_events.deep_link(link);
            focus_main(app);
        }
        None => log::warn!("ignored a deep link that is not wintomac://launch|repair-export/<id>"),
    }
}

/// Creates the main window from its tauri.conf.json entry (which has `create: false`).
///
/// A self-test run turns WebKit's background throttling off (`inactiveSchedulingPolicy = none`,
/// macOS 14+): an unattended run usually has a locked screen, where the occluded window's page is
/// suspended or its timers throttled, and the suite would not report before the watchdog. The
/// product keeps WebKit's default, so the window costs nothing while a game covers it; the Dock
/// tile is set from Rust and does not depend on the page running.
fn create_main_window<R: Runtime>(app: &AppHandle<R>, selftest: bool) -> tauri::Result<()> {
    let Some(config) = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_WINDOW)
        .cloned()
    else {
        return Err(tauri::Error::WindowNotFound);
    };
    let mut b = tauri::WebviewWindowBuilder::from_config(app, &config)?;
    if selftest {
        b = b.background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
    }
    b.build().map(|_| ())
}

/// Shows a [`DockView`] on the Dock tile (`NSDockTile` badge and progress bar, app-wide on macOS).
fn show_dock<R: Runtime>(app: &AppHandle<R>, v: &DockView) {
    let Some(w) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    #[cfg(target_os = "macos")]
    if let Err(e) = w.set_badge_label(v.badge.clone()) {
        log::debug!("dock badge: {e}");
    }
    let bar = match v.progress {
        None => ProgressBarState {
            status: Some(ProgressBarStatus::None),
            progress: None,
        },
        Some(None) => ProgressBarState {
            status: Some(ProgressBarStatus::Indeterminate),
            progress: None,
        },
        Some(Some(p)) => ProgressBarState {
            status: Some(ProgressBarStatus::Normal),
            progress: Some(u64::from(p)),
        },
    };
    if let Err(e) = w.set_progress_bar(bar) {
        log::debug!("dock progress: {e}");
    }
}

/// Posts a native notification (the notification plugin, from Rust; never from JavaScript).
///
/// On macOS the plugin (2.8) hands `title` and `body` to notify-rust 4.18 (`summary`, `body`),
/// which posts an `NSUserNotification` through mac-notification-sys 0.6 (`title`,
/// `informativeText`; no subtitle). Nothing on that way drops the body. macOS files these notes in a
/// legacy category whose hidden preview keeps only the title (`hiddenPreviewShowsTitle`), and it
/// holds an app's first note back while it asks for permission (contract-changes "M3 overnight:
/// small" item 3: the sitting's "Ready to play" banner without its body).
fn post_note<R: Runtime>(app: &AppHandle<R>, n: &notify::Note) -> bool {
    use tauri_plugin_notification::NotificationExt;
    match app
        .notification()
        .builder()
        .title(&n.title)
        .body(&n.body)
        .show()
    {
        Ok(()) => true,
        Err(e) => {
            log::warn!("notification not shown: {e}");
            false
        }
    }
}

/// Whether the main window has the keyboard focus (the user is looking at wintomac).
fn main_focused<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window(MAIN_WINDOW)
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false)
}

fn focus_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// The log plugin: stderr always; with the real core also `<logs>/app.log` (§5: `$DATA/logs` for
/// dev and `WINTOMAC_HOME` roots, `~/Library/Logs/jmac` in production). `FakeCore` runs write
/// nothing to disk.
/// How long a rolled `app.log` stays (§7.7).
const APP_LOG_KEEP: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Rolls `logs/app.log` at the first start of a day and drops rolled logs older than a week
/// (§7.7). The plugin rotates by size only, so the day's boundary is kept here. A log that cannot
/// be rolled keeps growing, which is no reason to stop the app.
fn roll_app_log(logs: &std::path::Path, now: std::time::SystemTime) {
    const DAY_S: u64 = 24 * 60 * 60;
    let day = |t: std::time::SystemTime| {
        t.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() / DAY_S)
    };
    let log = logs.join("app.log");
    if let Ok(modified) = std::fs::metadata(&log).and_then(|m| m.modified())
        && day(modified) < day(now)
    {
        let _ = std::fs::rename(&log, logs.join(format!("app-day{}.log", day(modified))));
    }
    let Ok(entries) = std::fs::read_dir(logs) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let rolled = name.to_str().is_some_and(|n| n.starts_with("app-day"));
        let age = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok());
        if rolled && age.is_some_and(|a| a > APP_LOG_KEEP) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Settings ▸ "Verbose logs", for this process (at start, and at once when the setting changes).
/// The plugin's own filter stays open at `Debug` ([`log_plugin`]), so this is the only gate.
pub fn apply_verbose_logs(verbose: bool) {
    log::set_max_level(if verbose {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    });
}

fn log_plugin<R: Runtime>(mode: &Mode, root: Option<&DataRoot>) -> tauri::plugin::TauriPlugin<R> {
    use tauri_plugin_log::{RotationStrategy, Target, TargetKind};
    let mut b = tauri_plugin_log::Builder::new()
        .clear_targets()
        .level(log::LevelFilter::Debug)
        // Verbose logs are wintomac's, not the windowing and network stack's.
        .level_for("tao", log::LevelFilter::Info)
        .level_for("wry", log::LevelFilter::Info)
        .level_for("tauri", log::LevelFilter::Info)
        .level_for("hyper_util", log::LevelFilter::Info)
        .level_for("reqwest", log::LevelFilter::Info)
        .level_for("rustls", log::LevelFilter::Info)
        .rotation_strategy(RotationStrategy::KeepSome(5))
        .max_file_size(5 * 1024 * 1024)
        .target(Target::new(TargetKind::Stderr));
    if let (false, Some(root)) = (mode.fake_core, root) {
        roll_app_log(&root.logs, std::time::SystemTime::now());
        b = b.target(Target::new(TargetKind::Folder {
            path: root.logs.clone(),
            file_name: Some("app".into()),
        }));
    }
    b.build()
}

#[cfg(test)]
mod tests {
    use super::roll_app_log;
    use std::time::{Duration, SystemTime};

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn touch(path: &std::path::Path, at: SystemTime) {
        std::fs::write(path, "x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn app_log_rolls_at_a_new_day_and_rolled_logs_last_a_week() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let log = d.path().join("app.log");
        touch(&log, now);
        roll_app_log(d.path(), now);
        assert!(log.is_file(), "today's log stays");

        touch(&log, now - DAY * 2);
        touch(&d.path().join("app-day1.log"), now - DAY * 8);
        touch(&d.path().join("app-day2.log"), now - DAY * 6);
        touch(&d.path().join("session-keep.log"), now - DAY * 30);
        roll_app_log(d.path(), now);
        let mut names: Vec<String> = std::fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert!(!log.exists(), "rolled: {names:?}");
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.contains(&"app-day2.log".to_owned()), "{names:?}");
        assert!(!names.contains(&"app-day1.log".to_owned()), "{names:?}");
        assert!(names.contains(&"session-keep.log".to_owned()), "{names:?}");
    }
}
