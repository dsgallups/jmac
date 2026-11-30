//! Every IPC command, invoked through the real invoke handler on Tauri's mock runtime and served by
//! `FakeCore` (WP-0.6 task 2). A framework error (bad argument names or shapes) comes back as a
//! plain string, a command's own error as an `IpcError` object, so each call proves the wiring and
//! the argument contract, not just that the function exists.

use super::{APP_COMMANDS, CORE_COMMANDS, mock_builder};
use crate::state::{AppState, Mode};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_context, noop_assets};
use tauri::webview::InvokeRequest;
use tauri::{App, WebviewWindow, WebviewWindowBuilder};
use wintomac_core::FakeCore;

struct Harness {
    _app: App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
    called: BTreeSet<String>,
}

impl Harness {
    fn new(mode: Mode) -> Harness {
        let state = AppState::new(
            Arc::new(FakeCore::with_step(Duration::from_millis(1))),
            mode,
        );
        let app = tauri::test::mock_builder()
            .manage(state)
            .invoke_handler(mock_builder().invoke_handler())
            .build(mock_context(noop_assets()))
            .expect("mock app");
        let window = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("mock window");
        Harness {
            _app: app,
            window,
            called: BTreeSet::new(),
        }
    }

    fn fake() -> Harness {
        Harness::new(Mode {
            fake_core: true,
            selftest: None,
        })
    }

    fn invoke(&mut self, cmd: &str, args: Value) -> Result<Value, Value> {
        self.called.insert(cmd.to_owned());
        let request = InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "tauri://localhost".parse().expect("url"),
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        };
        get_ipc_response(&self.window, request).map(|body| {
            body.deserialize::<Value>()
                .unwrap_or_else(|e| panic!("{cmd}: response is not JSON: {e}"))
        })
    }

    /// The command must succeed.
    fn ok(&mut self, cmd: &str, args: Value) -> Value {
        self.invoke(cmd, args)
            .unwrap_or_else(|e| panic!("{cmd} failed: {e}"))
    }

    /// The command must reach the core: success, or the core's typed `IpcError` (never a
    /// framework string, never a stub).
    fn reaches_core(&mut self, cmd: &str, args: Value) -> Result<Value, Value> {
        let r = self.invoke(cmd, args);
        if let Err(e) = &r {
            assert!(
                e.is_object() && e.get("kind").is_some(),
                "{cmd}: framework error, not an IpcError: {e}"
            );
            assert_eq!(
                e["notImplemented"], false,
                "{cmd} is a stub on FakeCore: {e}"
            );
        }
        r
    }
}

fn channel(id: u32) -> Value {
    json!(format!("__CHANNEL__:{id}"))
}

#[test]
fn every_ipc_command_is_served_by_fake_core() {
    let mut h = Harness::fake();

    // system
    let snap = h.ok("subscribe", json!({ "onEvent": channel(1) }));
    assert_eq!(snap["contractVersion"], wintomac_core::CONTRACT_VERSION);
    let info = h.ok("app_info", json!({}));
    assert_eq!(info["fakeCore"], true);
    assert_eq!(info["dataKind"], "fake");
    let doctor = h.ok("doctor", json!({}));
    assert!(doctor["checks"].is_array());
    // The CLI's hint never crosses IPC (WP-4.5.2).
    assert!(doctor["checks"][0].get("hint").is_none(), "{doctor}");
    // WP-4.5.2: the leak kill, the reindex, Rosetta and the CLI link (FakeCore touches nothing).
    assert!(h.ok("doctor_kill_leaks", json!({}))["checks"].is_array());
    assert!(h.ok("doctor_reindex", json!({}))["checks"].is_array());
    assert!(h.ok("rosetta_install", json!({})).is_null());
    let link = h.ok("cli_link_status", json!({}));
    assert_eq!(link["userLinkInstalled"], false);
    assert_eq!(h.ok("cli_link_install", json!({}))["command"], "jmac");
    let settings = h.ok("settings_get", json!({}));
    let patched = h.ok("settings_set", json!({ "patch": { "verboseLogs": true } }));
    assert_eq!(patched["verboseLogs"], true);
    assert_eq!(patched["maxGuiSessions"], settings["maxGuiSessions"]);
    let refused = h
        .invoke("settings_set", json!({ "patch": { "dataLocation": "/x" } }))
        .expect_err("unknown settings key accepted");
    assert!(
        refused.is_string(),
        "deny_unknown_fields is a framework error: {refused}"
    );
    h.reaches_core("reveal", json!({ "path": "fake:library" }))
        .expect("reveal of a fake location");
    // FakeCore opens no browser; the page is named, never a URL.
    h.ok("open_known_page", json!({ "page": "gptkDownload" }));
    let bad = h
        .invoke("open_known_page", json!({ "page": "https://example.com" }))
        .expect_err("a URL is not a known page");
    assert!(
        bad.is_string(),
        "an unknown page is a framework error: {bad}"
    );

    // engines
    let artifacts = h.ok("artifacts_list", json!({}));
    let artifact = artifacts[0]["id"].as_str().expect("an artifact").to_owned();
    for cmd in ["artifact_verify", "artifact_uninstall_preview"] {
        h.ok(cmd, json!({ "id": artifact }));
    }
    let job = h.ok(
        "artifact_install",
        json!({ "id": artifact, "refetch": false }),
    );
    assert!(job["job"].as_u64().is_some(), "{job}");
    let onboard = h.ok("onboard", json!({}));
    assert!(onboard["job"].as_u64().is_some(), "{onboard}");
    let _ = h.reaches_core("artifact_uninstall", json!({ "id": artifact }));
    h.ok("experimental_set", json!({ "enabled": true }));
    h.ok("d3dmetal_detect", json!({}));
    let _ = h.reaches_core(
        "d3dmetal_import",
        json!({ "dmg": "/Users/fake/Downloads/GPTK.dmg" }),
    );

    // library
    let page = h.ok("games_list", json!({ "query": {} }));
    let games = page["games"].as_array().expect("games").clone();
    assert_eq!(page["total"].as_u64(), Some(games.len() as u64));
    assert!(games.len() >= 2, "{page}");
    let filtered = h.ok(
        "games_list",
        json!({ "query": { "search": games[0]["title"], "filters": [], "offset": 0, "limit": 0 } }),
    );
    assert!(filtered["total"].as_u64().unwrap_or(0) >= 1);
    let installed = games
        .iter()
        .find(|g| g["state"] == "installed")
        .expect("an installed game");
    let gid = installed["id"].as_str().expect("id").to_owned();
    let detail = h.ok("game_get", json!({ "id": gid }));
    assert_eq!(detail["summary"]["id"], gid.as_str());
    let missing = h
        .invoke(
            "game_get",
            json!({ "id": "local:00000000-0000-4000-8000-0000000000ff" }),
        )
        .expect_err("unknown game found");
    assert_eq!(missing["kind"], "notFound", "{missing}");
    let bad = h
        .invoke("game_get", json!({ "id": "not a game id" }))
        .expect_err("invalid id accepted");
    assert!(
        bad.is_string(),
        "an invalid GameId is a framework error: {bad}"
    );
    h.ok("game_explain", json!({ "id": gid }));
    h.ok(
        "game_overrides_set",
        json!({ "id": gid, "overrides": { "retina": true, "maxFps": 60, "source": "windows" } }),
    );
    let stored = h.ok("game_overrides_get", json!({ "id": gid }));
    assert_eq!(stored["retina"], true, "{stored}");
    assert_eq!(stored["maxFps"], 60, "{stored}");
    assert_eq!(stored["source"], "windows", "{stored}");
    assert_eq!(
        stored["chain"],
        Value::Null,
        "every unset field is null: {stored}"
    );
    h.ok("game_reset_learned", json!({ "id": gid }));
    h.ok("game_warm", json!({ "id": gid }));
    let added = h.ok(
        "game_add_local",
        json!({ "request": { "exe": "/Users/fake/Games/hello64.exe", "title": "Hello" } }),
    );
    assert_eq!(added["title"], "Hello");
    let _ = h.reaches_core(
        "game_run_installer",
        json!({ "path": "/Users/fake/Downloads/setup.exe" }),
    );
    let _ = h.reaches_core(
        "game_remove",
        json!({ "id": added["id"], "deleteFiles": false }),
    );

    // prefixes (the UI passes a game id)
    let snaps = h.ok("snapshots_list", json!({ "target": gid }));
    if let Some(snap) = snaps.as_array().and_then(|s| s.first()) {
        let _ = h.reaches_core(
            "prefix_rollback",
            json!({ "target": gid, "snapshot": snap["id"] }),
        );
    } else {
        let _ = h.reaches_core(
            "prefix_rollback",
            json!({ "target": gid, "snapshot": "none" }),
        );
    }
    let _ = h.reaches_core("prefix_reset", json!({ "target": gid, "keepSaves": true }));

    // play
    let session = h.ok("game_play", json!({ "id": gid, "options": {} }));
    let sid = session["session"].as_str().expect("session id").to_owned();
    let _ = h.reaches_core(
        "session_log_tail",
        json!({ "id": sid, "onLine": channel(2) }),
    );
    let _ = h.reaches_core("session_stop", json!({ "id": sid, "mode": "force" }));
    let frames = h.ok(
        "session_frames",
        json!({ "session": sid, "maxPoints": 100 }),
    );
    assert_eq!(frames["session"], sid.as_str());
    assert!(
        frames["points"].as_array().is_some_and(|p| p.len() <= 100),
        "{frames}"
    );

    // steam
    let steam_game = games
        .iter()
        .filter_map(|g| g["id"].as_str())
        .find_map(|id| {
            id.strip_prefix("steam:")
                .and_then(|n| n.parse::<u32>().ok())
        })
        .expect("a Steam game");
    let status = h.ok("steam_status", json!({}));
    assert_eq!(status["signedIn"], true);
    h.ok("steam_library_refresh", json!({}));
    let _ = h.reaches_core(
        "steam_install",
        json!({ "appid": steam_game, "options": { "dlc": { "kind": "none" } } }),
    );
    let _ = h.reaches_core("steam_verify", json!({ "appid": steam_game }));
    let _ = h.reaches_core(
        "steam_uninstall",
        json!({ "appid": steam_game, "deleteFiles": false }),
    );
    let _ = h.reaches_core(
        "steam_uninstall_copy",
        json!({ "appid": steam_game, "folder": "lf-2", "deleteFiles": true }),
    );
    let _ = h.reaches_core(
        "steam_adopt",
        json!({ "path": "/Volumes/Games/SteamLibrary" }),
    );
    let linux_only = games
        .iter()
        .find(|g| g["linuxOnly"] == true)
        .and_then(|g| g["id"].as_str())
        .expect("a Linux-only title")
        .to_owned();
    let handed = h.ok("game_open_external", json!({ "id": linux_only }));
    assert_eq!(handed["handler"], "steamac", "{handed}");
    let _ = h.reaches_core("steam_client_show", json!({}));
    let _ = h.reaches_core("steam_client_stop", json!({}));
    let _ = h.reaches_core("steam_client_repair", json!({ "rebuild": false }));
    let folders = h.ok("library_folders_list", json!({}));
    let added = h.ok(
        "library_folder_add",
        json!({ "path": "/Volumes/Games/Steam" }),
    );
    assert!(added["id"].is_string(), "{added}");
    let _ = h.reaches_core("library_folder_remove", json!({ "id": added["id"] }));
    assert!(folders.is_array());
    h.ok("protondb_hint", json!({ "appid": steam_game }));
    let ac = h.ok("anticheat_hint", json!({ "appid": steam_game }));
    assert!(ac["support"].is_string(), "{ac}");
    let snippet = h.ok(
        "game_share_result",
        json!({ "id": gid, "run": { "rating": "gold", "fpsMedianMilli": 60000 } }),
    );
    assert!(
        snippet["file"]
            .as_str()
            .is_some_and(|f| f.starts_with("recipes/"))
    );
    let qr = h.ok("steam_signin_begin", json!({}));
    assert!(
        qr["svg"].as_str().is_some_and(|s| s.contains("<svg")),
        "{qr}"
    );
    h.ok("steam_signin_cancel", json!({}));
    h.ok("steam_signout", json!({ "deleteClientPrefix": false }));

    // storage, updates, uninstall
    h.ok("storage_report", json!({}));
    let _ = h.reaches_core(
        "storage_purge",
        json!({ "spec": { "targets": ["caches"] } }),
    );
    h.ok("update_check", json!({}));
    let location = h.ok("app_location", json!({}));
    assert_eq!(location["translocated"], Value::Bool(false));
    assert_eq!(location["prompt"]["kind"], "none");
    let preview = h.ok(
        "uninstall_preview",
        json!({ "options": { "keepGames": true } }),
    );
    assert!(preview["items"].is_array());
    let _ = h.reaches_core("uninstall", json!({ "options": {} }));

    // export
    let _ = h.reaches_core("export_preview", json!({ "id": gid, "request": {} }));
    let _ = h.reaches_core(
        "export_create",
        json!({ "id": gid, "request": { "mode": "standalone" } }),
    );
    let exports = h.ok("exports_list", json!({}));
    let bundle = exports
        .as_array()
        .and_then(|e| e.first())
        .and_then(|e| e["bundleId"].as_str())
        .unwrap_or("io.github.dsgallups.jmac.lib.none")
        .to_owned();
    let _ = h.reaches_core("export_repair", json!({ "bundleId": bundle }));

    // controllers, diagnostics, jobs
    let pads = h.ok("controllers_list", json!({}));
    let pad = pads[0]["id"].as_str().expect("a pad").to_owned();
    let pads = h.ok(
        "controllers_set_raw_hid",
        json!({ "pad": pad, "rawHid": false }),
    );
    assert_eq!(pads[0]["rawHid"], false, "{pads}");
    let _ = h.reaches_core("controllers_test", json!({ "onEvent": channel(3) }));
    let canary = h.ok("canaries_run", json!({ "scope": { "kind": "matrix" } }));
    h.ok("diag_bundle", json!({ "scope": { "kind": "all" } }));
    // Copy Diagnostics' redaction: the fake's home folder is `~`, another account's is masked.
    let redacted = h.ok(
        "diag_redact",
        json!({ "text": "message: /Users/fake/Library/x and /Users/someone/y" }),
    );
    assert_eq!(
        redacted,
        json!("message: ~/Library/x and /Users/<user>/y"),
        "{redacted}"
    );
    let rows = h.ok("canary_reports", json!({}));
    assert!(rows.as_array().is_some_and(|r| !r.is_empty()), "{rows}");
    let _ = h.reaches_core("job_pause", json!({ "id": canary["job"] }));
    let _ = h.reaches_core("job_resume", json!({ "id": canary["job"] }));
    let _ = h.reaches_core("job_cancel", json!({ "id": canary["job"] }));

    // app-level
    let app_snap = h.ok("app_subscribe", json!({ "onEvent": channel(4) }));
    assert_eq!(app_snap["pendingDeepLinks"], json!([]));
    assert_eq!(
        h.ok("pick_path", json!({ "kind": "executable" })),
        Value::Null,
        "no dialog plugin in the mock app"
    );
    h.ok(
        "report_ui_error",
        json!({ "report": { "message": "x", "route": "/library" } }),
    );
    assert_eq!(
        h.ok(
            "confirm_destructive",
            json!({ "prompt": { "title": "Uninstall?", "message": "m", "confirm": "Uninstall" } }),
        ),
        Value::Bool(false),
        "no dialog plugin in the mock app: nothing is confirmed"
    );
    assert_eq!(h.ok("selftest_config", json!({})), Value::Null);
    // No update was found (FakeCore's `update_check` answers none): nothing to open.
    assert_eq!(h.ok("update_check", json!({})), Value::Null);
    assert_eq!(
        h.ok("open_release_page", json!({})),
        Value::Bool(false),
        "no release page recorded"
    );
    assert_eq!(
        h.ok("notifications_ask", json!({})),
        Value::Bool(false),
        "no notification plugin in the mock app: nothing is posted"
    );
    let refused = h
        .invoke(
            "selftest_report",
            json!({ "report": { "suite": "ui", "ok": true, "checks": [], "notes": [] } }),
        )
        .expect_err("selftest_report outside a self-test");
    assert_eq!(refused["kind"], "invalidInput");
    for (cmd, args) in [
        ("selftest_menu", json!({ "action": "find" })),
        ("selftest_probe", json!({})),
    ] {
        let refused = h.invoke(cmd, args).expect_err(cmd);
        assert_eq!(refused["kind"], "invalidInput", "{cmd} outside a self-test");
    }

    let expected: BTreeSet<String> = CORE_COMMANDS
        .iter()
        .chain(APP_COMMANDS.iter())
        .map(|s| s.to_string())
        .collect();
    let missed: Vec<_> = expected.difference(&h.called).collect();
    assert!(missed.is_empty(), "commands not exercised: {missed:?}");
    let unknown: Vec<_> = h.called.difference(&expected).collect();
    assert!(
        unknown.is_empty(),
        "exercised commands not listed: {unknown:?}"
    );
}

#[test]
fn self_test_commands_follow_the_mode() {
    let mut h = Harness::new(Mode {
        fake_core: true,
        selftest: Some("ui".into()),
    });
    assert_eq!(
        h.ok("selftest_config", json!({})),
        json!({ "suite": "ui", "fakeCore": true })
    );
    // A self-test never opens a native panel or alert.
    assert_eq!(h.ok("pick_path", json!({ "kind": "dmg" })), Value::Null);
    assert_eq!(
        h.ok(
            "confirm_destructive",
            json!({ "prompt": { "title": "t", "message": "m", "confirm": "Remove" } }),
        ),
        Value::Bool(false)
    );
    h.ok("selftest_menu", json!({ "action": "copyDiagnostics" }));
    let bad = h
        .invoke("selftest_menu", json!({ "action": "quit" }))
        .expect_err("an unknown menu action");
    assert!(bad.is_string(), "a framework error: {bad}");
    // The end of onboarding's first note is recorded, never posted (M4.5 G37).
    assert_eq!(h.ok("notifications_ask", json!({})), Value::Bool(false));
    let probe = h.ok("selftest_probe", json!({}));
    assert_eq!(probe["dockBadge"], Value::Null);
    assert_eq!(probe["dockBar"], false);
    assert_eq!(probe["menu"], json!([]), "the mock app has no menu bar");
    assert_eq!(probe["notifications"][0]["status"], "suppressed", "{probe}");
}

/// The Dock tile follows the core's jobs through the UI's subscription (§16.1).
#[test]
fn the_dock_badge_follows_jobs_through_the_subscription() {
    let mut h = Harness::new(Mode {
        fake_core: true,
        selftest: Some("ui".into()),
    });
    h.ok("subscribe", json!({ "onEvent": channel(1) }));
    let probe = h.ok("selftest_probe", json!({}));
    assert_eq!(probe["dockBadge"], Value::Null, "{probe}");
    let job = h.ok("diag_bundle", json!({ "scope": { "kind": "all" } }));
    assert!(job["job"].is_number(), "{job}");
    // `Started` is emitted before the command returns.
    let probe = h.ok("selftest_probe", json!({}));
    assert_eq!(probe["dockBadge"], "1", "{probe}");
    assert_eq!(probe["dockBar"], true, "{probe}");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let probe = h.ok("selftest_probe", json!({}));
        if probe["dockBadge"].is_null() {
            assert_eq!(probe["dockBar"], false, "{probe}");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the badge was never cleared: {probe}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_real_core_errors_cross_as_ipc_errors() {
    let dir = std::env::temp_dir().join(format!("wtm-app-core-{}", std::process::id()));
    let state = AppState::new(
        Arc::new(wintomac_core::Core::new(wintomac_core::CoreConfig::at(
            &dir,
        ))),
        Mode::default(),
    );
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(mock_builder().invoke_handler())
        .build(mock_context(noop_assets()))
        .expect("mock app");
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("mock window");
    let call = |cmd: &str, args: Value| {
        get_ipc_response(
            &window,
            InvokeRequest {
                cmd: cmd.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "tauri://localhost".parse().expect("url"),
                body: InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        )
        .map(|b| b.deserialize::<Value>().expect("json"))
    };
    let info = call("app_info", json!({})).expect("app_info");
    assert_eq!(info["fakeCore"], false);
    assert_eq!(info["dataKind"], "custom");
    call("subscribe", json!({ "onEvent": channel(9) })).expect("subscribe");
    // Whatever the real core answers today (M0 stubs report `notImplemented: true`), an error
    // arrives as a complete IpcError.
    for (cmd, args) in [
        ("games_list", json!({ "query": {} })),
        ("artifacts_list", json!({})),
        ("steam_status", json!({})),
    ] {
        if let Err(e) = call(cmd, args) {
            assert!(e["kind"].is_string(), "{cmd}: {e}");
            assert!(e["message"].is_string(), "{cmd}: {e}");
            assert!(e["notImplemented"].is_boolean(), "{cmd}: {e}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// fix/m3-app-quit: the window stays up and live while the app's quit stops its games, so once the
/// quit began, the commands that would start something it does not stop answer `Busy` (and reach
/// no core); the others still answer.
#[test]
fn work_starting_commands_refuse_once_the_quit_began() {
    use tauri::Manager;
    let mut h = Harness::fake();
    let page = h.ok("games_list", json!({ "query": {} }));
    let games = page["games"].as_array().expect("games").clone();
    let gid = games
        .iter()
        .find(|g| g["state"] == "installed")
        .and_then(|g| g["id"].as_str())
        .expect("an installed game")
        .to_owned();
    let appid = games
        .iter()
        .filter_map(|g| g["id"].as_str())
        .find_map(|id| {
            id.strip_prefix("steam:")
                .and_then(|n| n.parse::<u32>().ok())
        })
        .expect("a Steam game");
    let job = h.ok("canaries_run", json!({ "scope": { "kind": "matrix" } }))["job"].clone();
    let refused = [
        ("game_play", json!({ "id": gid, "options": {} })),
        ("game_warm", json!({ "id": gid })),
        (
            "game_run_installer",
            json!({ "path": "/Users/fake/Downloads/setup.exe" }),
        ),
        ("canaries_run", json!({ "scope": { "kind": "matrix" } })),
        (
            "steam_install",
            json!({ "appid": appid, "options": { "dlc": { "kind": "none" } } }),
        ),
        ("steam_verify", json!({ "appid": appid })),
        ("steam_client_show", json!({})),
        ("steam_client_repair", json!({ "rebuild": false })),
        ("job_resume", json!({ "id": job })),
    ];
    assert_eq!(
        h._app.state::<AppState>().quit.begin(),
        crate::quit::Phase::Idle
    );
    for (cmd, args) in refused {
        let e = h
            .invoke(cmd, args)
            .expect_err(&format!("{cmd} ran during the quit"));
        assert_eq!(e["kind"], "busy", "{cmd}: {e}");
        assert_eq!(e["message"], "jmac is quitting.", "{cmd}: {e}");
    }
    h.ok("games_list", json!({ "query": {} }));
    h.ok("settings_get", json!({}));
    let _ = h.reaches_core("job_cancel", json!({ "id": job }));
    // The work is done and the process about to end: still no new work.
    h._app.state::<AppState>().quit.finish();
    let e = h
        .invoke("game_play", json!({ "id": gid, "options": {} }))
        .expect_err("a game started after the quit's work");
    assert_eq!(e["kind"], "busy", "{e}");
}
