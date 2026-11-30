//! FakeCore behaves like the contract says: jobs report progress and results, sessions walk their
//! states, Steam signs in by script, and every scripted id is valid.

use super::*;
use wtm_model::{ErrorKind, JobEvent, JobKindTag, JobState};

fn collector(core: &FakeCore) -> (Arc<Mutex<Vec<CoreEvent>>>, Arc<dyn EventSink>) {
    let _ = core;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    (
        seen,
        Arc::new(move |e: CoreEvent| s2.lock().unwrap().push(e)),
    )
}

#[tokio::test(start_paused = true)]
async fn fake_world_is_valid_and_consistent() {
    let core = FakeCore::new();
    let page = core.games_list(GameQuery::default()).await.unwrap();
    assert_eq!(page.total, 6);
    let installed = core
        .games_list(GameQuery {
            filters: vec![LibraryFilter::Installed],
            ..GameQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(installed.total, 4);
    for g in &page.games {
        // Every game has details and an explanation.
        let d = core.game_get(g.id.clone()).await.unwrap();
        assert_eq!(d.summary.id, g.id);
        let e = core.game_explain(g.id.clone()).await.unwrap();
        assert!(e.values.iter().any(|v| v.key == "runtime.sync"));
    }
    let linux = core
        .games_list(GameQuery {
            filters: vec![LibraryFilter::LinuxOnly],
            ..GameQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(linux.games.len(), 1);
    let paged = core
        .games_list(GameQuery {
            offset: 4,
            limit: 1,
            ..GameQuery::default()
        })
        .await
        .unwrap();
    assert_eq!((paged.games.len(), paged.total, paged.offset), (1, 6, 4));
    let found = core
        .games_list(GameQuery {
            search: Some("eclipse".into()),
            ..GameQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(found.games[0].id, GameId::steam(967_460));
    assert!(core.game_get(GameId::steam(1)).await.is_err());
    // Prefixes referenced by games exist.
    let prefixes = core.prefixes_list().await.unwrap();
    for g in page
        .games
        .iter()
        .filter(|g| g.state == GameState::Installed)
    {
        let d = core.game_get(g.id.clone()).await.unwrap();
        if let Some(p) = d.prefix {
            assert!(prefixes.iter().any(|x| x.id == p), "{p}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn fake_onboard_is_one_job_that_installs_the_onboarding_set() {
    let core = FakeCore::new();
    let job = core.onboard().await.unwrap();
    let done = core.job_wait(job.job).await.unwrap();
    assert_eq!(done.kind, JobKindTag::Onboard);
    let list = core.artifacts_list().await.unwrap();
    assert!(list.iter().any(|a| a.onboarding));
    assert!(
        list.iter()
            .filter(|a| a.onboarding)
            .all(|a| a.state == ArtifactState::Installed)
    );
}

/// As the product's onboarding (fix/m3-ui-events): each installed artifact is announced before
/// the job ends, so `/welcome` reads the list again instead of sitting at "Installing… 100%".
#[tokio::test(start_paused = true)]
async fn fake_onboard_announces_each_installed_artifact_before_it_ends() {
    let core = FakeCore::new();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    let job = core.onboard().await.unwrap();
    let done = core.job_wait(job.job).await.unwrap();
    let JobResult::Onboard(r) = &done.result else {
        panic!("{:?}", done.result);
    };
    assert!(!r.installed.is_empty());
    let seen = seen.lock().unwrap().clone();
    let announced: Vec<wtm_model::ArtifactRef> = seen
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Artifact(wtm_model::ArtifactEvent::Installed { artifact }) => {
                Some(artifact.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(announced, r.installed);
    let last = seen
        .iter()
        .rposition(|e| matches!(e, CoreEvent::Artifact(_)))
        .unwrap();
    let finished = seen
        .iter()
        .position(|e| matches!(e, CoreEvent::Job(JobEvent::Finished { .. })))
        .unwrap();
    assert!(last < finished, "{seen:?}");
}

/// CCR-1.9-5: each scenario fails the way the product does, with the same check ids, error kinds
/// and events, so the UI's failure paths run through the real core boundary.
#[tokio::test(start_paused = true)]
async fn fake_scenarios_fail_as_the_product_does() {
    for (name, scenario) in Scenario::ALL {
        assert_eq!(Scenario::parse(name), scenario);
    }
    assert_eq!(Scenario::parse("nothing-like-it"), Scenario::None);

    for (scenario, id) in [
        (Scenario::RosettaMissing, "rosetta"),
        (Scenario::MacosOld, "macos"),
        (Scenario::NotApfs, "apfs"),
        (Scenario::LowSpace, "space"),
    ] {
        let core = FakeCore::new().with_scenario(scenario);
        let report = core.doctor(DoctorOptions::default()).await.unwrap();
        let failed: Vec<&str> = report
            .checks
            .iter()
            .filter(|c| c.status == CheckStatus::Fail)
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(failed, [id], "{scenario:?}");
    }
    let core = FakeCore::new().with_scenario(Scenario::LowSpace);
    let storage = core.storage_report().await.unwrap();
    assert!(storage.free < storage.reserve);
    let job = core.onboard().await.unwrap();
    let e = core.job_wait(job.job).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoSpace);
    assert!(e.space.is_some(), "{e:?}");
    assert!(matches!(
        core.jobs.state(job.job),
        Some(JobState::Interrupted { .. })
    ));

    for (scenario, kind) in [
        (Scenario::Offline, ErrorKind::Network),
        (Scenario::Pruned, ErrorKind::Integrity),
    ] {
        let core = FakeCore::new().with_scenario(scenario);
        let job = core.onboard().await.unwrap();
        assert_eq!(core.job_wait(job.job).await.unwrap_err().kind, kind);
    }

    let core = FakeCore::new().with_scenario(Scenario::SigninDeclined);
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    core.steam_signin_begin().await.unwrap();
    tokio::time::sleep(DEFAULT_STEP * 4).await;
    let steam: Vec<SteamEvent> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Steam(x) => Some(x.clone()),
            _ => None,
        })
        .collect();
    assert!(
        steam
            .iter()
            .any(|e| matches!(e, SteamEvent::SignInFailed { .. })),
        "{steam:?}"
    );
    assert!(
        !steam
            .iter()
            .any(|e| matches!(e, SteamEvent::SignedIn { .. })),
        "{steam:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn fake_jobs_emit_progress_and_return_typed_results() {
    let core = FakeCore::new();
    let (seen, sink) = collector(&core);
    let snap = core.subscribe(sink).await.unwrap();
    assert!(snap.steam.as_ref().unwrap().signed_in);
    let id = aid("component/depotdownloader-3.4.0");
    let job = core.artifact_install(id.clone(), false).await.unwrap();
    let done = core.job_wait(job.job).await.unwrap();
    assert_eq!(done.kind, JobKindTag::InstallArtifact);
    match done.result {
        JobResult::ArtifactInstall(r) => {
            assert_eq!(r.artifact.id, id);
            assert!(!r.already_installed);
            assert_eq!(r.fetched, Bytes(32_245_964));
        }
        other => panic!("{other:?}"),
    }
    let events: Vec<JobEvent> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Job(j) => Some(j.clone()),
            _ => None,
        })
        .collect();
    assert!(matches!(events.first(), Some(JobEvent::Started { .. })));
    assert!(events.iter().any(|e| matches!(e, JobEvent::Step { .. })));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, JobEvent::Progress { .. }))
    );
    assert!(matches!(events.last(), Some(JobEvent::Finished { .. })));
    assert!(
        seen.lock().unwrap().iter().any(|e| matches!(
            e,
            CoreEvent::Artifact(wtm_model::ArtifactEvent::Installed { artifact }) if artifact.id == id
        )),
        "the UI learns about the install"
    );
    // The effect is visible afterwards.
    let list = core.artifacts_list().await.unwrap();
    assert!(
        list.iter()
            .any(|a| a.id == id && a.state == ArtifactState::Installed)
    );
    let snap = core.subscribe(Arc::new(|_e: CoreEvent| {})).await.unwrap();
    assert_eq!(snap.jobs.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn fake_jobs_cancel() {
    let core = FakeCore::new();
    let job = core
        .steam_install(356_670, InstallOptions::default())
        .await
        .unwrap();
    tokio::time::sleep(DEFAULT_STEP * 2).await;
    core.job_cancel(job.job).await.unwrap();
    assert!(core.job_wait(job.job).await.unwrap_err().is_cancellation());
    let st = core.steam_status().await.unwrap();
    assert!(
        st.apps
            .iter()
            .any(|a| a.appid == 356_670 && a.state == AppInstallState::Absent),
        "a cancelled install changes nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn fake_sessions_walk_their_states_and_classify_by_program() {
    let core = FakeCore::new();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    let run = |exe: &str| RunRequest {
        target: PlanTarget::Exe(exe.into()),
        prefix: None,
        renderer: None,
        diagnostics: false,
        timeout_s: Some(30),
        args: Vec::new(),
    };
    let s = core.run(run("testapps/bin/d3d11tri.exe")).await.unwrap();
    let r = core.session_wait(s.session.clone()).await.unwrap();
    assert_eq!(r.outcome, Outcome::CleanExit { code: 0 });
    assert_eq!(r.renderer, Some(rid("dxmt-0.80")));
    assert_eq!(r.program_output, ["frames=300", "feature_level=11_1"]);
    let states: Vec<&'static str> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Session(SessionEvent::State { state, .. }) => Some(state.key()),
            _ => None,
        })
        .collect();
    assert_eq!(states, ["starting", "waiting_window", "running", "exited"]);

    let s = core.run(run("testapps/bin/crashtest.exe")).await.unwrap();
    let r = core.session_wait(s.session).await.unwrap();
    assert_eq!(r.outcome.key(), "crash");
    assert!(r.elapsed.0 <= 4_000, "T8: classified within 4 s");
    let s = core.run(run("testapps/bin/nowindow.exe")).await.unwrap();
    assert_eq!(
        core.session_wait(s.session).await.unwrap().outcome,
        Outcome::NoWindow
    );

    // Stop: the next outcome is stopped_by_user, and a second stop is a conflict.
    let s = core
        .game_play(GameId::steam(967_460), PlayOptions::default())
        .await
        .unwrap();
    tokio::time::sleep(DEFAULT_STEP).await;
    core.session_stop(s.session.clone(), StopModeDto::Graceful)
        .await
        .unwrap();
    let r = core.session_wait(s.session.clone()).await.unwrap();
    assert_eq!(r.outcome, Outcome::StoppedByUser);
    assert!(
        core.session_stop(s.session, StopModeDto::Force)
            .await
            .is_err()
    );
    assert_eq!(core.sessions_list().await.unwrap().len(), 4);
    // Games that need a launcher ask the user.
    let e = core
        .game_play(GameId::steam(3_000_002), PlayOptions::default())
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NeedsUserAction);
}

/// §7.5 "Concurrency": a second Play while one runs is the "Stop X and start Y?" prompt, as an
/// event and as the error; once X ended, Y starts, and Settings allow 2.
#[tokio::test(start_paused = true)]
async fn fake_second_play_raises_the_concurrency_prompt() {
    let core = FakeCore::new();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    let first = core
        .run(RunRequest {
            target: PlanTarget::Exe("testapps/bin/hello64.exe".into()),
            prefix: None,
            renderer: None,
            diagnostics: false,
            timeout_s: Some(30),
            args: Vec::new(),
        })
        .await
        .unwrap();
    let wanted = GameId::steam(967_460);
    let e = core
        .game_play(wanted.clone(), PlayOptions::default())
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Conflict);
    assert!(e.message.starts_with("Stop hello64 and start "), "{e:?}");
    let detail = e.detail.clone().unwrap_or_default();
    assert!(detail.contains("max_gui_sessions=1"), "{detail}");
    assert!(
        detail.contains(&format!("running={} title=hello64", first.session)),
        "{detail}"
    );
    let prompt = seen.lock().unwrap().iter().find_map(|e| match e {
        CoreEvent::Session(SessionEvent::ConcurrencyPrompt {
            running,
            running_titles,
            wanted,
            limit,
            ..
        }) => Some((
            running.clone(),
            running_titles.clone(),
            wanted.clone(),
            *limit,
        )),
        _ => None,
    });
    assert_eq!(
        prompt,
        Some((
            vec![first.session.clone()],
            vec!["hello64".to_owned()],
            Some(wanted.clone()),
            1
        ))
    );

    core.settings_set(SettingsPatch {
        max_gui_sessions: Some(2),
        ..SettingsPatch::default()
    })
    .await
    .unwrap();
    let second = core
        .game_play(wanted.clone(), PlayOptions::default())
        .await
        .unwrap();
    core.session_wait(first.session).await.unwrap();
    core.session_wait(second.session).await.unwrap();
    core.game_play(wanted, PlayOptions::default())
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn fake_steam_signs_in_by_script() {
    let core = FakeCore::new();
    core.steam_signout(false).await.unwrap();
    assert!(!core.steam_status().await.unwrap().signed_in);
    assert!(
        core.steam_library(SteamLibraryQuery::default())
            .await
            .is_err()
    );
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    let st = core.steam_signin_wait(Some(10)).await.unwrap();
    assert!(st.signed_in);
    assert_eq!(st.persona.as_deref(), Some(PERSONA));
    let kinds: Vec<bool> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|e| matches!(e, CoreEvent::Steam(SteamEvent::SignedIn { .. })))
        .collect();
    assert!(kinds.contains(&true));
    let lib = core
        .steam_library(SteamLibraryQuery {
            filter: Some(SteamFilter::NeedsLauncher),
            ..SteamLibraryQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(lib.apps.len(), 1);
}

/// As the product's (fix/m3-ui-events, row 38 of the M3 sitting): the app's sign-in starts the
/// owned library's refresh, whose end says the Steam titles changed; the CLI's starts nothing.
#[tokio::test(start_paused = true)]
async fn fake_app_signin_refreshes_the_library_and_the_cli_signin_does_not() {
    let refreshes = |seen: &[CoreEvent]| -> Vec<JobId> {
        seen.iter()
            .filter_map(|e| match e {
                CoreEvent::Job(JobEvent::Started { job, job_kind, .. })
                    if *job_kind == JobKindTag::SteamRefreshLibrary =>
                {
                    Some(*job)
                }
                _ => None,
            })
            .collect()
    };
    let core = FakeCore::new();
    core.steam_signout(false).await.unwrap();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    core.steam_signin_begin().await.unwrap();
    tokio::time::sleep(DEFAULT_STEP * 4).await;
    let jobs = refreshes(&seen.lock().unwrap());
    assert_eq!(jobs.len(), 1, "{:?}", seen.lock().unwrap());
    core.job_wait(jobs[0]).await.unwrap();
    let events = seen.lock().unwrap().clone();
    let signed_in = events
        .iter()
        .position(|e| matches!(e, CoreEvent::Steam(SteamEvent::SignedIn { .. })))
        .unwrap();
    let changed = events
        .iter()
        .position(|e| {
            matches!(e, CoreEvent::Library(wtm_model::LibraryEvent::Changed { ids })
                if ids.iter().any(|i| i.store() == "steam"))
        })
        .expect("the refresh announces the owned titles");
    assert!(signed_in < changed, "{events:?}");

    let core = FakeCore::new();
    core.steam_signout(false).await.unwrap();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    core.steam_signin_wait(Some(10)).await.unwrap();
    tokio::time::sleep(DEFAULT_STEP * 20).await;
    assert!(refreshes(&seen.lock().unwrap()).is_empty());
}

#[tokio::test(start_paused = true)]
async fn fake_plan_follows_the_m1_gates() {
    let core = FakeCore::new();
    for (exe, head) in [
        ("testapps/bin/d3d11tri.exe", "dxmt-0.80"),
        ("testapps/bin/d3d9tri32.exe", "wined3d-vk"),
        ("testapps/bin/gltri.exe", "winemetalgl-3.9.0"),
        ("testapps/bin/d3d12tri32.exe", "vkd3d-wine"),
    ] {
        let p = core
            .plan(PlanRequest {
                target: PlanTarget::Exe(exe.into()),
                renderer: None,
            })
            .await
            .unwrap();
        assert_eq!(p.chain[0].renderer.as_str(), head, "{exe}");
        assert_eq!(p.inputs_hash.len(), 64);
    }
    let p = core
        .plan(PlanRequest {
            target: PlanTarget::Game(GameId::steam(588_430)),
            renderer: Some(rid("wined3d-vk")),
        })
        .await
        .unwrap();
    assert_eq!(p.chain[0].renderer.as_str(), "wined3d-vk");
    assert_eq!(p.chain[0].layer, Layer::User);
    assert_eq!(
        p.chain.len(),
        3,
        "the override moves, it does not duplicate"
    );
}

#[tokio::test(start_paused = true)]
async fn fake_settings_and_overrides_round_trip() {
    let core = FakeCore::new();
    let s = core
        .settings_set(SettingsPatch {
            verbose_logs: Some(true),
            ..SettingsPatch::default()
        })
        .await
        .unwrap();
    assert!(s.verbose_logs);
    assert!(core.settings_get().await.unwrap().verbose_logs);
    assert!(
        core.settings_set(SettingsPatch {
            max_gui_sessions: Some(9),
            ..SettingsPatch::default()
        })
        .await
        .is_err()
    );
    let e = core
        .game_overrides_set(
            GameId::steam(967_460),
            UserOverridesDto {
                chain: Some(vec![rid("wined3d-gl")]),
                ..UserOverridesDto::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(e.chain[0].layer, Layer::User);
    assert_eq!(e.values[0].layer, Layer::User);
}

/// FakeCore never runs translocated: no "Drag jmac to Applications" note (contract-changes
/// "WP-3.8" item 2, "WP-4.5.8").
#[tokio::test(start_paused = true)]
async fn fake_app_location_never_prompts() {
    let core = FakeCore::new();
    let loc = core.app_location().await.unwrap();
    assert_eq!(
        (loc.bundle, loc.translocated, loc.prompt),
        (None, false, MovePromptView::None)
    );
}

/// The client commands, a sign-out and the jobs of a game emit what the real core's do
/// (contract-changes WP-3.5 CCR-3.5-2 and CCR-3.5-5).
#[tokio::test(start_paused = true)]
async fn fake_steam_commands_emit_client_state_and_signed_out() {
    let core = FakeCore::new();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    core.steam_client_show().await.unwrap();
    core.steam_client_stop().await.unwrap();
    let job = core.steam_client_repair(true).await.unwrap();
    core.job_wait(job.job).await.unwrap();
    // The watcher emits once the job has finished.
    tokio::time::sleep(DEFAULT_STEP).await;
    core.steam_signout(true).await.unwrap();
    let steam: Vec<SteamEvent> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Steam(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        steam,
        vec![
            SteamEvent::ClientState {
                state: SteamClientState::Ready
            },
            SteamEvent::ClientState {
                state: SteamClientState::Stopped
            },
            SteamEvent::ClientState {
                state: SteamClientState::NeedsLogin
            },
            SteamEvent::SignedOut,
            SteamEvent::ClientState {
                state: SteamClientState::Absent
            },
        ]
    );
    let st = core.steam_status().await.unwrap();
    assert!(!st.signed_in);
}

#[tokio::test(start_paused = true)]
async fn fake_jobs_name_their_game() {
    let core = FakeCore::new();
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    let job = core.steam_client_repair(false).await.unwrap();
    core.job_wait(job.job).await.unwrap();
    let verify = core.steam_verify(588_430).await.unwrap();
    core.job_wait(verify.job).await.unwrap();
    let started: Vec<Option<GameId>> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Job(JobEvent::Started { game, .. }) => Some(game.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec![None, Some(GameId::steam(588_430))]);
    let snap = core.subscribe(Arc::new(|_e: CoreEvent| {})).await.unwrap();
    let games: Vec<Option<GameId>> = snap.jobs.iter().map(|j| j.game.clone()).collect();
    assert_eq!(games, vec![None, Some(GameId::steam(588_430))]);
}

#[test]
fn fake_update_names_a_plain_version_only() {
    assert_eq!(fake_update(None), None);
    assert_eq!(fake_update(Some("")), None);
    assert_eq!(fake_update(Some("v1.0")), None, "starts with a digit");
    assert_eq!(fake_update(Some("1.0 && x")), None);
    assert_eq!(fake_update(Some(&"9".repeat(33))), None);
    let r = fake_update(Some("0.9.0")).unwrap();
    assert_eq!(r.version, "0.9.0");
    assert_eq!(r.channel, ReleaseChannel::Stable);
    assert!(r.url.starts_with("https://") && r.url.contains(".invalid/"));
    let rc = fake_update(Some("0.9.0-rc.1")).unwrap();
    assert_eq!(rc.channel, ReleaseChannel::Candidate);
}

/// C11: the `m4` scenario fills every M4 field it has data for, on top of the default world.
#[tokio::test(start_paused = true)]
async fn fake_m4_scenario_shapes() {
    assert_eq!(Scenario::parse("m4"), Scenario::M4);
    assert_eq!(Scenario::parse("m4-readonly"), Scenario::M4ReadOnly);
    let core = FakeCore::new().with_scenario(Scenario::M4);
    let page = core.games_list(GameQuery::default()).await.unwrap();
    assert_eq!(page.total, 9, "the default six and three M4 titles");
    insta::assert_snapshot!(
        "fake_m4_library",
        serde_json::to_string_pretty(&page).unwrap()
    );
    let ac = core.game_get(GameId::steam(m4::ANTICHEAT)).await.unwrap();
    assert_eq!(ac.flag_views[0].severity, FlagSeverity::Blocks);
    insta::assert_snapshot!(
        "fake_m4_anticheat_game",
        serde_json::to_string_pretty(&ac).unwrap()
    );
    let exhausted = core.game_get(GameId::steam(m4::EXHAUSTED)).await.unwrap();
    assert_eq!(exhausted.summary.state, GameState::NeedsAttention);
    assert_eq!(exhausted.attention.as_ref().unwrap().attempts.len(), 3);
    let linux = core.game_get(GameId::steam(3_000_001)).await.unwrap();
    assert_eq!(
        linux.summary.handler.map(|h| h.kind),
        Some(HandlerKind::Steamac)
    );
    let mac = core.game_get(GameId::steam(m4::MAC_NATIVE)).await.unwrap();
    assert!(mac.summary.mac_native);
    assert_eq!(
        mac.summary.handler.map(|h| h.kind),
        Some(HandlerKind::NativeSteam)
    );
    let folders = core.library_folders_list().await.unwrap();
    assert_eq!(folders.len(), 3);
    assert_eq!(folders.iter().filter(|f| !f.connected).count(), 1);
    let pads = core.controllers_list().await.unwrap();
    assert_eq!(
        (pads.len(), pads.iter().filter(|p| p.duplicate).count()),
        (2, 1)
    );
    let inputs = Arc::new(Mutex::new(Vec::new()));
    let i2 = inputs.clone();
    core.controllers_test(Arc::new(move |e: InputEvent| i2.lock().unwrap().push(e)))
        .await
        .unwrap();
    let pads_seen: std::collections::BTreeSet<String> = inputs
        .lock()
        .unwrap()
        .iter()
        .map(|e| e.pad.clone())
        .collect();
    assert_eq!(pads_seen.len(), 2);
    // inputtest's vocabulary (WP-4.5 request 6): a Windows slot, never a `Pad.id`.
    assert_eq!(
        pads_seen.iter().map(String::as_str).collect::<Vec<_>>(),
        ["dinput-0", "xinput-0"]
    );
    assert!(pads.iter().all(|p| !pads_seen.contains(&p.id)));
    // Prefixes referenced by installed games exist, as in the default world.
    let prefixes = core.prefixes_list().await.unwrap();
    for g in page
        .games
        .iter()
        .filter(|g| g.state == GameState::Installed)
    {
        if let Some(p) = core.game_get(g.id.clone()).await.unwrap().prefix {
            assert!(prefixes.iter().any(|x| x.id == p), "{p}");
        }
    }
}

/// C11: in `m4`, Fallout Shelter's first Play falls back once (attempt 1), then plays on the
/// learned order; every session walks the Game Mode edges on → paused → on with a frame series.
#[tokio::test(start_paused = true)]
async fn fake_m4_play_falls_back_once_and_walks_the_game_mode_edges() {
    let core = FakeCore::new().with_scenario(Scenario::M4);
    let (seen, sink) = collector(&core);
    core.subscribe(sink).await.unwrap();
    let shelter = GameId::steam(588_430);
    let before = core.game_get(shelter.clone()).await.unwrap();
    assert_eq!(before.launch_variants.len(), 2);
    assert_eq!(before.chain[0].as_str(), "dxmt-0.80");
    let s = core
        .game_play(shelter.clone(), PlayOptions::default())
        .await
        .unwrap();
    let r = core.session_wait(s.session).await.unwrap();
    assert_eq!(r.renderer, Some(rid("dxvk-macos-1.10.3")));
    assert_eq!(r.game_mode, GameModeState::On);
    let events: Vec<SessionEvent> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Session(x) => Some(x.clone()),
            _ => None,
        })
        .collect();
    let fallbacks: Vec<Option<u8>> = events
        .iter()
        .filter_map(|e| match e {
            SessionEvent::FallbackAdvanced { attempt, .. } => Some(*attempt),
            _ => None,
        })
        .collect();
    assert_eq!(fallbacks, [Some(1)]);
    let edges: Vec<GameModeState> = events
        .iter()
        .filter_map(|e| match e {
            SessionEvent::GameMode { game_mode, .. } => Some(*game_mode),
            _ => None,
        })
        .collect();
    assert_eq!(
        edges,
        [GameModeState::On, GameModeState::Paused, GameModeState::On]
    );
    let steady: Vec<Option<bool>> = events
        .iter()
        .filter_map(|e| match e {
            SessionEvent::Frame { steady, .. } => Some(*steady),
            _ => None,
        })
        .collect();
    assert_eq!(steady, [Some(false), Some(true)]);
    let after = core.game_get(shelter.clone()).await.unwrap();
    assert_eq!(after.chain[0].as_str(), "dxvk-macos-1.10.3");
    assert_eq!(after.learned.map(|l| l.wins), Some(1));
    // The next Play starts on the learned renderer, with no switch.
    seen.lock().unwrap().clear();
    let s = core
        .game_play(shelter, PlayOptions::default())
        .await
        .unwrap();
    core.session_wait(s.session).await.unwrap();
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, CoreEvent::Session(SessionEvent::FallbackAdvanced { .. })))
    );
}

/// C11, C9: `m4-readonly` shows `coreReadOnly` from the start and refuses writing jobs.
#[tokio::test(start_paused = true)]
async fn fake_m4_readonly_refuses_writing_jobs() {
    let core = FakeCore::new().with_scenario(Scenario::M4ReadOnly);
    let snap = core.subscribe(Arc::new(wtm_model::NullSink)).await.unwrap();
    let codes: Vec<wtm_model::NoticeCode> = snap.notices.iter().map(|n| n.code).collect();
    assert_eq!(codes, [wtm_model::NoticeCode::CoreReadOnly]);
    let job = core.onboard().await.unwrap();
    let e = core.job_wait(job.job).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoSpace);
    assert!(matches!(
        core.jobs.state(job.job),
        Some(JobState::Interrupted { .. })
    ));
    // The rest of M4 is not in this scenario.
    let page = core.games_list(GameQuery::default()).await.unwrap();
    assert_eq!(page.total, 6);
}

/// D1–D13: in `m4`, the new commands and the new fields answer with their frozen shapes (one
/// snapshot), the IPC ones as the UI receives them.
#[tokio::test(start_paused = true)]
async fn fake_m4_command_shapes() {
    let core = FakeCore::new().with_scenario(Scenario::M4);
    let shelter = GameId::steam(588_430);
    let overrides = core.game_overrides_get(shelter.clone()).await.unwrap();
    assert_eq!(overrides.launch_variant, Some(1));
    let s = core
        .game_play(shelter.clone(), PlayOptions::default())
        .await
        .unwrap();
    let sessions = core.sessions_list().await.unwrap();
    assert_eq!(sessions[0].native_feel, Some(m4::native_feel()));
    let r = core.session_wait(s.session.clone()).await.unwrap();
    // `RunReport` (CLI only): the loop's two attempts and what the last one measured.
    assert_eq!(r.attempt, Some(1));
    assert_eq!(
        r.attempts
            .iter()
            .map(|a| a.renderer.as_str())
            .collect::<Vec<_>>(),
        ["dxmt-0.80", "dxvk-macos-1.10.3"]
    );
    assert_eq!(
        r.fallback().map(|(a, b)| (a.as_str(), b.as_str())),
        Some(("dxmt-0.80", "dxvk-macos-1.10.3"))
    );
    assert_eq!(r.metrics, m4::metrics());
    let frames = core.session_frames(s.session.clone(), 12).await.unwrap();
    assert_eq!(frames.frames, m4::SERIES_FRAMES);
    assert_eq!(frames.points.len(), 12);
    assert!(frames.points.windows(2).all(|w| w[0].t_ms < w[1].t_ms));
    let all = core
        .session_frames(s.session.clone(), 10_000)
        .await
        .unwrap();
    assert_eq!(all.points.len(), 660, "no downsampling below the limit");
    let pads = core
        .controllers_set_raw_hid("045e:0b13".into(), Some(false))
        .await
        .unwrap();
    assert_eq!(
        pads.iter().map(Pad::raw_hid_key).collect::<Vec<_>>(),
        ["on", "off"]
    );
    let mut sessions_json = serde_json::to_value(&sessions[0]).unwrap();
    sessions_json["id"] = serde_json::json!("<session>");
    let mut frames_json = serde_json::to_value(&frames).unwrap();
    frames_json["session"] = serde_json::json!("<session>");
    let shapes = serde_json::json!({
        "gameOverridesGet": overrides,
        "sessionView": sessions_json,
        "sessionFrames": frames_json,
        "gameOpenExternal": {
            "linuxOnly": core.game_open_external(GameId::steam(3_000_001)).await.unwrap(),
            "macNative": core.game_open_external(GameId::steam(m4::MAC_NATIVE)).await.unwrap(),
        },
        "protondbHint": {
            "sidecar": core.protondb_hint(588_430).await.unwrap(),
            "pending": core.protondb_hint(m4::ANTICHEAT).await.unwrap(),
        },
        "anticheatHint": core.anticheat_hint(m4::ANTICHEAT).await.unwrap(),
        "gameShareResult": {
            "row": core.game_share_result(shelter, ShareRunDto {
                rating: Rating::Gold,
                fps_median_milli: Some(118_400),
                fps_p1_low_milli: Some(92_000),
            }).await.unwrap(),
            "newFile": core.game_share_result(GameId::steam(m4::ANTICHEAT), ShareRunDto {
                rating: Rating::Borked,
                fps_median_milli: None,
                fps_p1_low_milli: None,
            }).await.unwrap(),
        },
        "controllersSetRawHid": pads,
        "canaryReports": core.canary_reports().await.unwrap(),
        "storageReport.volumes": core.storage_report().await.unwrap().volumes,
        "libraryFoldersList": core.library_folders_list().await.unwrap(),
        "doctor": core.doctor(DoctorOptions::default()).await.unwrap(),
    });
    insta::assert_snapshot!(
        "fake_m4_commands",
        serde_json::to_string_pretty(&shapes).unwrap()
    );
    // The new-file snippet is a whole recipe; the row is one `[[tested]]` table.
    let row = shapes["gameShareResult"]["row"]["text"].as_str().unwrap();
    assert!(row.starts_with("[[tested]]"), "{row}");
    let new = shapes["gameShareResult"]["newFile"]["text"]
        .as_str()
        .unwrap();
    assert!(toml::from_str::<toml::Table>(new).is_ok(), "{new}");
}

/// D1–D13 in the default world: the new commands answer (or refuse as the product does), and the
/// new IPC output fields stay unset, so the M1–M3 self-tests see the same JSON. The CLI-only
/// fields are filled in every scenario.
#[tokio::test(start_paused = true)]
async fn fake_new_commands_answer_in_the_default_world() {
    let core = FakeCore::new();
    let red = GameId::steam(967_460);
    assert_eq!(
        core.game_overrides_get(red.clone()).await.unwrap(),
        UserOverridesView::default()
    );
    core.game_overrides_set(
        red.clone(),
        UserOverridesDto {
            cursor_clipping: Some(true),
            source: Some(wtm_model::Platform::Windows),
            ..UserOverridesDto::default()
        },
    )
    .await
    .unwrap();
    let stored = core.game_overrides_get(red.clone()).await.unwrap();
    assert_eq!(
        (stored.cursor_clipping, stored.source),
        (Some(true), Some(wtm_model::Platform::Windows))
    );
    assert_eq!(stored.chain, None);
    let missing = local_id(99);
    assert_eq!(
        core.game_overrides_get(missing).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    // Sessions: no native-feel view, no attempts or measures, but a frame series.
    let s = core
        .game_play(GameId::steam(588_430), PlayOptions::default())
        .await
        .unwrap();
    let r = core.session_wait(s.session.clone()).await.unwrap();
    assert!(r.attempts.is_empty() && r.attempt.is_none() && r.metrics.is_empty());
    assert_eq!(core.sessions_list().await.unwrap()[0].native_feel, None);
    let frames = core.session_frames(s.session.clone(), 50).await.unwrap();
    assert!(
        frames.points.len() <= 50 && frames.points.len() > 40,
        "{frames:?}"
    );
    assert_eq!(frames.steady_from, None);
    assert_eq!(
        core.session_frames(s.session, 0).await.unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    let nobody = SessionId::new("01JC9999999999999999999999").unwrap();
    assert_eq!(
        core.session_frames(nobody, 10).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    // Hand-offs: only Mac-native and Linux-only titles.
    let h = core
        .game_open_external(GameId::steam(3_000_001))
        .await
        .unwrap();
    assert_eq!(
        (h.handler, h.action, h.launched),
        (HandlerKind::Steamac, HandOffAction::Run, true)
    );
    assert_eq!(
        core.game_open_external(red.clone()).await.unwrap_err().kind,
        ErrorKind::Unsupported
    );
    // Hints and sharing.
    let ac = core.anticheat_hint(588_430).await.unwrap().unwrap();
    assert_eq!(ac.support, AnticheatSupport::Unknown);
    let hint = core.protondb_hint(588_430).await.unwrap().unwrap();
    assert_eq!((hint.source, hint.pending), (None, false));
    let share = core
        .game_share_result(
            red,
            ShareRunDto {
                rating: Rating::Silver,
                fps_median_milli: None,
                fps_p1_low_milli: None,
            },
        )
        .await
        .unwrap();
    assert!(share.new_file && share.file == "recipes/steam/967460.toml");
    // Controllers and diagnostics.
    assert_eq!(
        core.controllers_set_raw_hid("pad-9".into(), None)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert!(!core.canary_reports().await.unwrap().is_empty());
    core.open_known_page(KnownPage::GptkDownload).await.unwrap();
    let doctor = core.doctor(DoctorOptions::default()).await.unwrap();
    assert_eq!(doctor.shim_registrations, None);
    assert!(core.storage_report().await.unwrap().volumes.is_empty());
    assert!(
        core.library_folders_list()
            .await
            .unwrap()
            .iter()
            .all(|f| f.free.is_none())
    );
    assert!(!core.settings_get().await.unwrap().protondb_online);
    // The list's M4 fields (D2) stay unset, the scan's launcher included (it is on the page's
    // scan only), and the default folder has the product's id.
    let page = core.games_list(GameQuery::default()).await.unwrap();
    assert!(page.games.iter().all(|g| !g.stale
        && g.anticheat_support.is_none()
        && g.launcher.is_none()
        && g.handler.is_none()));
    assert_eq!(
        core.library_folders_list().await.unwrap()[0].id,
        wtm_model::LibraryFolder::DEFAULT_ID
    );
    // The CLI-only fields: the install's folder, the owned list's class and launcher, the bench
    // and the bundle.
    let owned = core
        .steam_library(SteamLibraryQuery::default())
        .await
        .unwrap();
    let class = |appid: u32| {
        owned
            .apps
            .iter()
            .find(|a| a.appid == appid)
            .and_then(|a| a.class)
    };
    assert_eq!(class(588_430), Some(wtm_model::Platform::Windows));
    assert_eq!(class(3_000_001), Some(wtm_model::Platform::Linux));
    assert!(
        owned
            .apps
            .iter()
            .any(|a| a.appid == 3_000_002 && a.launcher.is_some())
    );
    let job = core
        .steam_install(356_670, InstallOptions::default())
        .await
        .unwrap();
    let JobResult::SteamInstall(x) = core.job_wait(job.job).await.unwrap().result else {
        panic!("not an install");
    };
    assert_eq!(x.library, wtm_model::LibraryFolder::DEFAULT_ID);
    let bad = InstallOptions {
        library: Some("lf-9".into()),
        ..InstallOptions::default()
    };
    assert_eq!(
        core.steam_install(356_670, bad).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    let job = core
        .bench_run(BenchRequest {
            target: BenchTargetDto::Suite("no-account".into()),
            runs: 3,
        })
        .await
        .unwrap();
    let JobResult::Bench(b) = core.job_wait(job.job).await.unwrap().result else {
        panic!("not a bench");
    };
    assert!(
        b.cases
            .iter()
            .all(|c| c.cache == BenchCache::Warm && c.results.is_some() && c.renderer.is_some())
    );
    let job = core.diag_bundle(DiagScopeDto::All).await.unwrap();
    let JobResult::DiagBundle(d) = core.job_wait(job.job).await.unwrap().result else {
        panic!("not a bundle");
    };
    assert!(d.issue.ends_with(".md") && !d.issue_title.is_empty());
}

/// WP-4.8 R6e, the product's narrowed rule (`services::steam::steam_install`, WP-4.6 item 9): the
/// Windows build of a Mac-native title installs unless the user chose its Mac version.
#[tokio::test(start_paused = true)]
async fn fake_m4_a_mac_native_title_is_refused_only_after_the_mac_choice() {
    let core = FakeCore::new().with_scenario(Scenario::M4);
    let mac = GameId::steam(m4::MAC_NATIVE);
    let choose = |source| UserOverridesDto {
        source: Some(source),
        ..UserOverridesDto::default()
    };
    core.game_overrides_set(mac.clone(), choose(wtm_model::Platform::MacOs))
        .await
        .unwrap();
    let refused = core
        .steam_install(m4::MAC_NATIVE, InstallOptions::default())
        .await
        .unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict, "{refused:?}");
    core.game_overrides_set(mac, choose(wtm_model::Platform::Windows))
        .await
        .unwrap();
    core.steam_install(m4::MAC_NATIVE, InstallOptions::default())
        .await
        .unwrap();
}

/// D6: in `m4`, an install into the disconnected folder is refused; one into another folder
/// reports it.
#[tokio::test(start_paused = true)]
async fn fake_m4_installs_go_to_the_named_library() {
    let core = FakeCore::new().with_scenario(Scenario::M4);
    let to = |id: &str| InstallOptions {
        library: Some(id.into()),
        ..InstallOptions::default()
    };
    assert_eq!(
        core.steam_install(356_670, to("lf-3"))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Conflict
    );
    let job = core.steam_install(356_670, to("lf-2")).await.unwrap();
    let JobResult::SteamInstall(x) = core.job_wait(job.job).await.unwrap().result else {
        panic!("not an install");
    };
    assert_eq!(x.library, "lf-2");
}
