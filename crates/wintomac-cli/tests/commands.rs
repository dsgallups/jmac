//! One output snapshot per command on `FakeCore` (MILESTONES WP-0.3 task 5, M0 exit criterion 7),
//! and, for the same invocation, the M0 product core: every service is a stub, so every command
//! exits 3 with `error=not_implemented` (exit criterion 2).
//!
//! The snapshots are the frozen output keys of `docs/design/interfaces/cli.md`: changing one is a
//! contract change. Every snapshot also passes the contract checks (well-formed keys, no key
//! printed twice) and the JSON form carries exactly the text form's keys.

use std::sync::Arc;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig, FakeCore, Scenario};

async fn on(core: Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    run_args(argv, core, RunOptions::default()).await
}

/// The snapshot text: the exit code, then stdout. Asserts the output contract on the way.
fn render(out: &CliOutput) -> String {
    let problems = out.report.problems();
    assert!(problems.is_empty(), "{problems:?}\n{}", out.stdout);
    if !out.report.items().is_empty() {
        // The JSON form has the same keys in the same order.
        let json = out.report.json();
        let v: serde_json::Value = serde_json::from_str(&json).expect("one JSON object");
        let keys: Vec<&str> = v
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .filter(|k| *k != "program_output")
            .collect();
        let text_keys: Vec<&str> = out.report.items().iter().map(|(k, _)| k.as_str()).collect();
        let mut sorted_text = text_keys.clone();
        sorted_text.sort_unstable();
        assert_eq!(keys, sorted_text, "JSON keys differ from the text keys");
    }
    format!("exit={}\n{}", out.code, out.stdout)
}

/// `render`'s text with the running build's version, as the value of `current=`, named
/// `[version]`: a snapshot that shows it stays the same across version bumps.
fn redact_version(text: &str) -> String {
    text.replace(
        &format!("\ncurrent={}\n", wintomac_core::VERSION),
        "\ncurrent=[version]\n",
    )
}

/// The M0 product core rooted in a scratch dir (nothing is created there).
fn m0_core() -> (tempfile::TempDir, Arc<dyn CoreApi>) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(tmp.path())));
    (tmp, core)
}

macro_rules! case {
    // Implemented on the M0 product core: the snapshot only (its own test covers the real core).
    // `owner_test`: an M4 stub whose product-core check (exit 3 naming its WP) lives in the
    // owning WP's own `tests/m4_<domain>_core.rs` (M4 contracts C10, MILESTONES G3), so filling
    // the stub never edits this file.
    ($name:ident, [$($arg:expr),* $(,)?], implemented) => {
        case!(@snapshot $name, [$($arg),*]);
    };
    ($name:ident, [$($arg:expr),* $(,)?], owner_test) => {
        case!(@snapshot $name, [$($arg),*]);
    };
    (@snapshot $name:ident, [$($arg:expr),* $(,)?]) => {
        mod $name {
            use super::*;

            #[tokio::test(start_paused = true)]
            async fn snapshot() {
                let out = on(Arc::new(FakeCore::new()), &[$($arg),*]).await;
                insta::with_settings!({ prepend_module_to_snapshot => false }, {
                    insta::assert_snapshot!(stringify!($name), render(&out));
                });
            }
        }
    };
    ($name:ident, [$($arg:expr),* $(,)?]) => {
        mod $name {
            use super::*;

            #[tokio::test(start_paused = true)]
            async fn snapshot() {
                let out = on(Arc::new(FakeCore::new()), &[$($arg),*]).await;
                insta::with_settings!({ prepend_module_to_snapshot => false }, {
                    insta::assert_snapshot!(stringify!($name), render(&out));
                });
            }

            #[tokio::test]
            async fn m0_core_exits_3() {
                let (tmp, core) = m0_core();
                let out = on(core, &[$($arg),*]).await;
                assert_eq!(out.code, 3, "{}{}", out.stdout, out.stderr);
                assert_eq!(
                    out.report.get("error"),
                    Some(&wintomac_cli::output::Val::Str("not_implemented".into())),
                    "{}",
                    out.stdout
                );
                assert!(out.stderr.contains("owner WP-"), "{}", out.stderr);
                assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
            }
        }
    };
}

case!(doctor, ["doctor"], implemented);
case!(onboard, ["onboard"], implemented);
// WP-1.7: `--reindex` is the store's `reindex_artifacts` on the product core (§5 rule 1).
case!(
    doctor_leaks_reindex,
    ["doctor", "--leaks", "--reindex"],
    implemented
);
case!(doctor_json, ["doctor", "--json"], implemented);

/// `doctor --reindex` on the product core rebuilds the store's index (creating the store in an
/// empty root) and prints `reindexed=`. (Without `--leaks`: a Wine process another worktree runs
/// under `$DEV` right now is a `warn`, which only `--leaks` turns into exit 1.)
#[tokio::test]
async fn doctor_reindex_on_the_product_core_rebuilds_the_index() {
    let (tmp, core) = m0_core();
    let out = on(core, &["doctor", "--reindex"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(
        out.report.get("reindexed"),
        Some(&wintomac_cli::output::Val::UInt(0)),
        "{}",
        out.stdout
    );
    assert!(tmp.path().join("state.sqlite").is_file());
}

/// `doctor` on the product core with an empty data root: the keys the safety rules need
/// (`leaks=`, `leak[i]`, `staging_leftovers=`) and the §18 checks are there, the `lanes` check
/// warns (no runtime installed), and nothing is created under the data root. Checks are found by
/// id, not position: their order is WP-1.7's (contract-changes "WP-1.7" item 2).
#[tokio::test]
async fn doctor_on_the_m0_core_reports_leaks_and_staging() {
    use wintomac_cli::output::Val;
    let (tmp, core) = m0_core();
    let out = on(core, &["doctor"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    for key in [
        "ok",
        "installed",
        "leaks",
        "staging_leftovers",
        "check[0].id",
    ] {
        assert!(out.report.get(key).is_some(), "{key}: {}", out.stdout);
    }
    let lanes = (0..)
        .map_while(|i| {
            out.report
                .get(&format!("check[{i}].id"))
                .map(|id| (i, id.clone()))
        })
        .find(|(_, id)| *id == Val::Str("lanes".into()))
        .map(|(i, _)| i);
    let Some(i) = lanes else {
        panic!("no lanes check: {}", out.stdout);
    };
    assert_eq!(
        out.report.get(&format!("check[{i}].status")),
        Some(&Val::Str("warn".into())),
        "{}",
        out.stdout
    );
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}
// WP-1.1: the artifact commands are real on the product core (its own tests cover it:
// `crates/wintomac-cli/tests/artifacts_core.rs`).
case!(artifacts_list, ["artifacts", "list"], implemented);
case!(
    artifacts_install,
    [
        "artifacts",
        "install",
        "component/depotdownloader-3.4.0",
        "--refetch"
    ],
    implemented
);
case!(
    artifacts_import_local,
    [
        "artifacts",
        "import-local",
        "/Users/fake/Library/Application Support/wintomac-dev/downloads"
    ],
    implemented
);
case!(
    artifacts_verify,
    ["artifacts", "verify", "runtime/sikarugir-11.0_1"],
    implemented
);
case!(
    artifacts_verify_all,
    ["artifacts", "verify", "--all"],
    implemented
);
case!(
    artifacts_uninstall_preview,
    [
        "artifacts",
        "uninstall",
        "runtime/sikarugir-11.0_1",
        "--preview"
    ],
    implemented
);
case!(
    artifacts_uninstall,
    ["artifacts", "uninstall", "renderer/winemetalgl-3.9.0"],
    implemented
);
case!(
    template_build,
    ["template", "build", "runtime/sikarugir-11.0_1", "--rebuild"]
);
case!(prefix_create, ["prefix", "create", "steam:356670"]);
case!(
    prefix_create_scratch,
    ["prefix", "create", "--scratch", "m1-clone"]
);
case!(prefix_list, ["prefix", "list"], implemented);
case!(
    prefix_snapshot,
    ["prefix", "snapshot", "steam:967460"],
    implemented
);
case!(
    prefix_snapshots,
    ["prefix", "snapshots", "g-red-eclipse-2-67e29fb3"],
    implemented
);
case!(
    prefix_rollback,
    ["prefix", "rollback", "steam:967460", "last-good"],
    implemented
);
case!(
    prefix_reset,
    [
        "prefix",
        "reset",
        "g-red-eclipse-2-67e29fb3",
        "--keep-saves"
    ]
);
case!(
    prefix_delete,
    ["prefix", "delete", "g-hello64-67e29fb3"],
    implemented
);
case!(
    game_add,
    [
        "game",
        "add",
        "/Users/fake/testapps/bin/hello64.exe",
        "--title",
        "Hello 64"
    ],
    implemented
);
case!(
    game_install_from,
    [
        "game",
        "install-from",
        "/Users/fake/Downloads/supergame_setup.exe"
    ],
    owner_test
);
case!(game_list, ["game", "list"], implemented);
case!(game_scan, ["game", "scan", "steam:588430"], implemented);
case!(
    game_explain,
    ["game", "explain", "steam:588430"],
    implemented
);
case!(
    game_remove,
    ["game", "remove", "steam:967460", "--delete-files"],
    implemented
);
case!(game_warm, ["game", "warm", "steam:967460"]);
// M4 Wave 0 (contracts E1, E7): `reset-learned` is WP-4.1's, `install-from`'s data WP-4.7's.
case!(
    game_reset_learned,
    ["game", "reset-learned", "steam:588430"],
    owner_test
);
case!(
    game_install_from_msi,
    [
        "game",
        "install-from",
        "/Users/fake/Downloads/Super Game.msi",
        "--title",
        "Super Game",
        "--interactive"
    ],
    owner_test
);
case!(
    plan_exe,
    ["plan", "--exe", "/Users/fake/testapps/bin/d3d11tri.exe"],
    implemented
);
case!(
    plan_game_renderer,
    ["plan", "steam:588430", "--renderer", "wined3d-vk"],
    implemented
);
case!(
    run_exe,
    [
        "run",
        "--exe",
        "/Users/fake/testapps/bin/d3d11tri.exe",
        "--",
        "--frames",
        "300"
    ]
);
case!(
    run_crash,
    [
        "run",
        "--exe",
        "/Users/fake/testapps/bin/crashtest.exe",
        "--timeout",
        "30"
    ]
);
case!(
    run_no_window,
    [
        "run",
        "--exe",
        "/Users/fake/testapps/bin/nowindow.exe",
        "--timeout",
        "90"
    ]
);
case!(run_game, ["run", "steam:967460", "--timeout", "120"]);
case!(sessions, ["sessions"]);
case!(canary, ["canary"]);
case!(
    canary_matrix,
    [
        "canary",
        "--matrix",
        "--runtime",
        "runtime/sikarugir-11.0_1"
    ]
);
case!(
    canary_d3dmetal_not_imported,
    ["canary", "--renderer", "d3dmetal", "--json"]
);
// M4 Wave 0 (contracts E2, E3): the §10.6 probe (WP-4.4 over WP-4.1's), the controllers (WP-4.5).
case!(
    canary_game,
    ["canary", "--game", "steam:588430"],
    owner_test
);
case!(
    canary_game_renderer,
    [
        "canary",
        "--game",
        "steam:588430",
        "--renderer",
        "dxvk-macos-1.10.3"
    ],
    owner_test
);
case!(controllers_list, ["controllers", "list"], owner_test);
case!(controllers_test, ["controllers", "test"], owner_test);
case!(
    controllers_raw_hid,
    ["controllers", "raw-hid", "054c:0ce6", "off"],
    owner_test
);
// WP-1.8a: the Steam web commands are real on the product core (its own tests cover them:
// `wintomac-core` `services::steam::web::tests`); `qr-probe` and `signin` reach Steam.
case!(steam_qr_probe, ["steam", "qr-probe"], implemented);
case!(
    steam_signin,
    ["steam", "signin", "--timeout", "300"],
    implemented
);
case!(steam_signout, ["steam", "signout"], implemented);
case!(steam_status, ["steam", "status"], implemented);
case!(steam_library, ["steam", "library"], implemented);
case!(
    steam_library_refresh_count,
    ["steam", "library", "--refresh", "--count"],
    implemented
);
case!(
    steam_library_filter,
    ["steam", "library", "--count", "--filter", "linux-only"],
    implemented
);
case!(
    steam_install,
    [
        "steam",
        "install",
        "356670",
        "--downloader",
        "steamroom",
        "--dlc",
        "none"
    ],
    implemented
);
case!(
    steam_uninstall,
    ["steam", "uninstall", "967460", "--delete-files"],
    implemented
);
case!(steam_verify, ["steam", "verify", "588430"], implemented);
// M4 Wave 0 (contracts E4, E6): WP-4.6's.
case!(
    steam_install_library,
    ["steam", "install", "356670", "--library", "default"],
    owner_test
);
case!(steam_open, ["steam", "open", "3000001"], owner_test);
case!(
    steam_adopt,
    ["steam", "adopt", "/Volumes/Games/SteamLibrary"],
    owner_test
);
case!(
    steam_scan,
    ["steam", "scan", "588430", "--manifest-only"],
    implemented
);
case!(
    steam_client_provision,
    [
        "steam",
        "client",
        "provision",
        "--scratch",
        "--pin",
        "1791918634",
        "--timeout",
        "150"
    ]
);
case!(
    steam_client_status,
    ["steam", "client", "status", "--scratch"]
);
case!(
    steam_client_start,
    ["steam", "client", "start", "--show", "--timeout", "600"]
);
case!(steam_client_stop, ["steam", "client", "stop"]);
case!(steam_client_repair, ["steam", "client", "repair"]);
case!(storage_report, ["storage", "report"], owner_test);
case!(
    storage_purge,
    ["storage", "purge", "logs", "archives"],
    owner_test
);
case!(
    library_folder_add,
    ["library-folder", "add", "/Volumes/Games/SteamLibrary"],
    owner_test
);
case!(library_folder_list, ["library-folder", "list"], owner_test);
case!(
    library_folder_remove_default,
    ["library-folder", "remove", "default"],
    owner_test
);
// WP-3.8: the update check is real on the product core, against GitHub Releases, so only
// FakeCore's output is pinned here; `services::update` tests the check with no network.
mod update_check {
    use super::*;

    /// `current=` is the running build's version: asserted equal to `wintomac_core::VERSION`, then
    /// snapshotted as `[version]`, so a version bump never changes the snapshot.
    #[tokio::test(start_paused = true)]
    async fn snapshot() {
        let out = on(Arc::new(FakeCore::new()), &["update", "check"]).await;
        assert_eq!(
            out.report.get("current"),
            Some(&wintomac_cli::output::Val::Str(
                wintomac_core::VERSION.into()
            )),
            "{}",
            out.stdout
        );
        insta::with_settings!({ prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("update_check", redact_version(&render(&out)));
        });
    }
}
case!(uninstall_preview, ["uninstall", "--keep-games"]);
case!(uninstall_yes, ["uninstall", "--keep-exports", "--yes"]);
case!(
    d3dmetal_import,
    [
        "d3dmetal",
        "import",
        "/Users/fake/Downloads/Evaluation_environment_for_Windows_games_3.0.dmg"
    ],
    implemented
);
case!(d3dmetal_status, ["d3dmetal", "status"], implemented);
case!(
    recipe_lint,
    ["recipe", "lint", "/Users/fake/recipes"],
    implemented
);
case!(
    recipe_explain,
    ["recipe", "explain", "steam:588430"],
    implemented
);
// M4 Wave 0 (contracts E10): WP-4.3's.
case!(
    recipe_share,
    ["recipe", "share", "steam:588430", "--rating", "gold"],
    owner_test
);
case!(
    recipe_share_new_file,
    ["recipe", "share", "steam:356670", "--rating", "silver"],
    owner_test
);
case!(recipe_hint, ["recipe", "hint", "588430"], owner_test);
case!(
    export,
    [
        "export",
        "steam:967460",
        "--mode",
        "standalone",
        "--dest",
        "/Users/fake/exports-out"
    ]
);
case!(
    export_prepare,
    [
        "export-prepare",
        "--game",
        "steam:588430",
        "--emit",
        "/Users/fake/launch.json"
    ]
);
case!(
    bench_run,
    ["bench", "run", "--suite", "no-account", "--runs", "3"],
    owner_test
);
case!(
    bench_compare,
    ["bench", "compare", "/Users/fake/bench/baselines/m4.json"],
    owner_test
);
case!(replay, ["replay", "/Users/fake/plan.json"], owner_test);
case!(
    diag_bundle,
    ["diag", "bundle", "--game", "steam:588430"],
    owner_test
);

/// The `m4` scenario (contracts C11): the keys whose DTO fields the default world leaves unset
/// (E2–E12), one snapshot each.
macro_rules! m4_case {
    ($name:ident, [$($arg:expr),* $(,)?]) => {
        mod $name {
            use super::*;

            #[tokio::test(start_paused = true)]
            async fn snapshot() {
                let core = Arc::new(FakeCore::new().with_scenario(Scenario::M4));
                let out = on(core, &[$($arg),*]).await;
                insta::with_settings!({ prepend_module_to_snapshot => false }, {
                    insta::assert_snapshot!(stringify!($name), render(&out));
                });
            }
        }
    };
}

m4_case!(m4_run_fallback, ["run", "steam:588430", "--timeout", "120"]);
// The exhausted game also has a recorded learned route: `steam_route=true` (kickoff §11a
// decision 3, Core's M4 follow-up).
m4_case!(
    m4_game_explain_attention,
    ["game", "explain", "steam:3000003"]
);
m4_case!(m4_controllers_list, ["controllers", "list"]);
m4_case!(
    m4_controllers_test,
    ["controllers", "test", "--seconds", "60"]
);
m4_case!(
    m4_controllers_raw_hid,
    ["controllers", "raw-hid", "045e:0b13", "on"]
);
m4_case!(
    m4_steam_install_library,
    ["steam", "install", "356670", "--library", "lf-2"]
);
m4_case!(
    m4_steam_install_disconnected,
    ["steam", "install", "356670", "--library", "lf-3"]
);
m4_case!(m4_steam_open_mac_native, ["steam", "open", "3000005"]);
m4_case!(m4_recipe_hint_live, ["recipe", "hint", "3000004"]);
m4_case!(m4_recipe_hint_sidecar, ["recipe", "hint", "588430"]);
m4_case!(m4_storage_report, ["storage", "report"]);
m4_case!(m4_folders_list, ["library-folder", "list"]);
m4_case!(m4_doctor, ["doctor"]);

/// Commands whose interesting output needs earlier state.
mod stateful {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn sessions_after_runs() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new());
        on(
            core.clone(),
            &["run", "--exe", "/Users/fake/testapps/bin/hello64.exe"],
        )
        .await;
        on(core.clone(), &["run", "steam:967460"]).await;
        let out = on(core, &["sessions"]).await;
        insta::with_settings!({ prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("sessions_after_runs", render(&out));
        });
    }

    #[tokio::test(start_paused = true)]
    async fn sessions_stop() {
        let fake = Arc::new(FakeCore::new());
        let core: Arc<dyn CoreApi> = fake.clone();
        let s = core
            .game_play(
                wintomac_core::model::GameId::steam(967_460),
                wintomac_core::api::PlayOptions::default(),
            )
            .await
            .unwrap();
        let out = on(core, &["sessions", "stop", s.session.as_str(), "--force"]).await;
        insta::with_settings!({ prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("sessions_stop", render(&out));
        });
        let (_tmp, m0) = m0_core();
        let out = on(m0, &["sessions", "stop", "01JC0000000000000000000001"]).await;
        assert_eq!(out.code, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn library_folder_remove() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new());
        on(
            core.clone(),
            &["library-folder", "add", "/Volumes/Games/SteamLibrary"],
        )
        .await;
        let out = on(core, &["library-folder", "remove", "lf-2"]).await;
        insta::with_settings!({ prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("library_folder_remove", render(&out));
        });
    }

    /// `m4`: after the scripted fallback, `game explain` shows the learned winner, and the
    /// recipe's own keys for the environment, DLL overrides and timeouts (contracts E9).
    #[tokio::test(start_paused = true)]
    async fn m4_game_explain_learned() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new().with_scenario(Scenario::M4));
        on(core.clone(), &["run", "steam:588430"]).await;
        let out = on(core.clone(), &["game", "explain", "steam:588430"]).await;
        insta::with_settings!({ prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("m4_game_explain_learned", render(&out));
        });
        let plan = on(core, &["plan", "steam:588430"]).await;
        assert_eq!(plan.code, 0, "{}", plan.stdout);
        for key in [
            "learned.renderer",
            "learned.state",
            "env.DXMT_CONFIG.origin",
        ] {
            assert!(
                plan.report.get(key).is_some(),
                "plan lacks {key}: {}",
                plan.stdout
            );
        }
    }

    /// `m4`: `sessions stop` prints the loop's keys after `run`'s (contracts E8).
    #[tokio::test(start_paused = true)]
    async fn m4_sessions_stop() {
        let fake = Arc::new(FakeCore::new().with_scenario(Scenario::M4));
        let core: Arc<dyn CoreApi> = fake.clone();
        let s = core
            .game_play(
                wintomac_core::model::GameId::steam(588_430),
                wintomac_core::api::PlayOptions::default(),
            )
            .await
            .unwrap();
        let out = on(core, &["sessions", "stop", s.session.as_str()]).await;
        insta::with_settings!({ prepend_module_to_snapshot => false }, {
            insta::assert_snapshot!("m4_sessions_stop", render(&out));
        });
    }

    /// An install changes what `steam status` reports (`app_<id>=installed`, §16.5).
    #[tokio::test(start_paused = true)]
    async fn steam_status_after_install() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new());
        on(core.clone(), &["steam", "install", "356670"]).await;
        let out = on(core, &["steam", "status"]).await;
        assert_eq!(out.code, 0);
        assert!(
            out.stdout.contains("\napp_356670=installed\n"),
            "{}",
            out.stdout
        );
    }
}

/// The acceptance gates of later milestones read these keys exactly as MILESTONES writes them;
/// on FakeCore they must already parse with `sed -n 's/^key=//p'`.
mod gates {
    use super::*;

    fn value(out: &CliOutput, key: &str) -> Option<String> {
        out.stdout
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
    }

    #[tokio::test(start_paused = true)]
    async fn milestone_gate_keys_parse() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new());
        let checks: &[(&[&str], &str)] = &[
            (&["artifacts", "list"], "installed"),
            (
                &["template", "build", "runtime/sikarugir-11.0_1", "--rebuild"],
                "elapsed_ms",
            ),
            (&["prefix", "create", "--scratch", "gate"], "elapsed_ms"),
            (
                &["plan", "--exe", "/x/testapps/bin/d3d11tri.exe"],
                "chain[0]",
            ),
            (
                &["run", "--exe", "/x/testapps/bin/crashtest.exe"],
                "elapsed_ms",
            ),
            (&["run", "--exe", "/x/testapps/bin/hello64.exe"], "spawn_ms"),
            (&["steam", "qr-probe"], "challenge_url_host"),
            (&["steam", "status"], "keychain_service"),
            (&["steam", "library", "--count"], "count"),
            (&["steam", "verify", "588430"], "bad_chunks"),
            (&["steam", "scan", "588430", "--manifest-only"], "drm"),
            (&["steam", "scan", "588430", "--manifest-only"], "redists"),
            (&["steam", "client", "status", "--scratch"], "prefix"),
            (
                &["steam", "client", "provision", "--scratch"],
                "client_state",
            ),
            (&["game", "explain", "steam:967460"], "prefix"),
            (&["d3dmetal", "status"], "imported"),
            (&["doctor"], "staging_leftovers"),
        ];
        for (args, key) in checks {
            let out = on(core.clone(), args).await;
            assert!(
                value(&out, key).is_some(),
                "{args:?}: no {key}=\n{}",
                out.stdout
            );
        }
        let out = on(
            core.clone(),
            &["plan", "--exe", "/x/testapps/bin/gltri.exe"],
        )
        .await;
        assert_eq!(
            value(&out, "chain[0]").as_deref(),
            Some("winemetalgl-3.9.0")
        );
        let out = on(
            core.clone(),
            &["run", "--exe", "/x/testapps/bin/nowindow.exe"],
        )
        .await;
        assert_eq!(value(&out, "outcome").as_deref(), Some("no_window"));
        let out = on(core.clone(), &["game", "explain", "steam:588430"]).await;
        assert!(out.stdout.contains("layer=recipe"), "{}", out.stdout);
        let out = on(core.clone(), &["game", "explain", "steam:967460"]).await;
        assert!(value(&out, "prefix").unwrap().starts_with("g-"));
        let out = on(core.clone(), &["game", "explain", "steam:588430"]).await;
        assert!(value(&out, "prefix").unwrap().starts_with("steam-"));
        let out = on(core, &["doctor", "--json"]).await;
        assert!(
            out.stdout.contains("\"staging_leftovers\":0"),
            "{}",
            out.stdout
        );
        assert!(out.stdout.contains("\"leaks\":0"), "{}", out.stdout);
    }

    /// Exit codes: 2 usage, 4 needs user action, 1 failure.
    #[tokio::test(start_paused = true)]
    async fn exit_codes_follow_section_16_5() {
        let core: Arc<dyn CoreApi> = Arc::new(FakeCore::new());
        for args in [
            &["frobnicate"][..],
            &["run"][..],
            &["run", "steam:1", "--exe", "/x.exe"][..],
            &["game", "explain", "not-an-id"][..],
            &["steam", "install", "notanumber"][..],
            &["artifacts", "verify"][..],
            &["export", "steam:967460"][..],
        ] {
            let out = on(core.clone(), args).await;
            assert_eq!(out.code, 2, "{args:?}: {}", out.stderr);
            assert!(out.stdout.is_empty());
        }
        let out = on(core.clone(), &["--help"]).await;
        assert_eq!(out.code, 0);
        assert!(out.stdout.contains("Exit codes: 0 ok, 1 failure, 2 usage"));
        let out = on(core.clone(), &["uninstall"]).await;
        assert_eq!(out.code, 4);
        let out = on(core.clone(), &["run", "steam:3000002"]).await;
        assert_eq!(out.code, 4, "a game that needs a launcher: {}", out.stdout);
        let out = on(core.clone(), &["game", "explain", "steam:1"]).await;
        assert_eq!(out.code, 1);
        assert!(out.stdout.starts_with("error=not_found\n"));
        let out = on(core, &["run", "--exe", "/x/crashtest.exe"]).await;
        assert_eq!(
            out.code, 1,
            "a crash fails the run but still prints its keys"
        );
        assert!(out.stdout.contains("outcome=crash\n"));
    }
}
