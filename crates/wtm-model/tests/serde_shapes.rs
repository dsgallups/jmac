//! Insta snapshots of the serde shapes (MILESTONES WP-0.2 task 8): the IPC events the UI reduces,
//! the error the UI renders, the files other tools read (`plan.json`, `wintomac-prefix.toml`,
//! `outcome.json`). A changed snapshot is a contract change (`docs/design/contract-changes.md`).

mod common;

use common::*;
use wtm_model::*;

fn sid() -> SessionId {
    SessionId::new("01JBX5ZQ8W3T9V6K2M4N7P0R1S").unwrap()
}

#[test]
fn shape_core_events() {
    let dxmt = RendererId::new("dxmt-0.80").unwrap();
    let events = vec![
        CoreEvent::Job(JobEvent::Started {
            job: JobId(7),
            job_kind: JobKindTag::InstallArtifact,
            label: "Installing runtime/sikarugir-11.0_1".into(),
            title: "Installing Sikarugir 11.0 engine".into(),
            game: None,
        }),
        // A job with a game names it (contract-changes WP-3.5 CCR-3.5-2); without one the key
        // is absent, as above.
        CoreEvent::Job(JobEvent::Started {
            job: JobId(8),
            job_kind: JobKindTag::SteamInstall,
            label: "Install Steam app 588430".into(),
            title: "Installing Fallout Shelter".into(),
            game: Some(GameId::steam(588430)),
        }),
        CoreEvent::Job(JobEvent::Progress {
            job: JobId(7),
            done: Count(83_661_372),
            total: Some(Count(167_322_744)),
            unit: ProgressUnit::Bytes,
            phase: "fetch".into(),
        }),
        CoreEvent::Job(JobEvent::Step {
            job: JobId(7),
            step: 3,
            of: 8,
            label: "verify".into(),
            title: "Checking files".into(),
        }),
        CoreEvent::Job(JobEvent::Finished {
            job: JobId(7),
            elapsed: Millis(41_200),
        }),
        CoreEvent::Job(JobEvent::Failed {
            job: JobId(8),
            error: CoreError::network("Download failed").with_detail("HTTP 503 from github.com"),
            retryable: true,
        }),
        CoreEvent::Job(JobEvent::Cancelled { job: JobId(9) }),
        CoreEvent::Job(JobEvent::Interrupted {
            job: JobId(10),
            error: Some(CoreError::no_space(Bytes::from_gib(7), Bytes::from_gib(2))),
            held: false,
        }),
        CoreEvent::Job(JobEvent::Interrupted {
            job: JobId(11),
            error: None,
            held: true,
        }),
        CoreEvent::Session(SessionEvent::State {
            session: sid(),
            game: Some(GameId::steam(588430)),
            state: SessionState::Running {
                game_mode: GameModeState::On,
            },
        }),
        CoreEvent::Session(SessionEvent::GameMode {
            session: sid(),
            game_mode: GameModeState::Paused,
        }),
        CoreEvent::Session(SessionEvent::FallbackAdvanced {
            session: sid(),
            from: dxmt,
            to: RendererId::new("dxvk-macos-1.10.3").unwrap(),
            reason: "no window within 60 s".into(),
            attempt: None,
        }),
        CoreEvent::Session(SessionEvent::Frame {
            session: sid(),
            p50_milli: 8_330,
            p99_milli: 8_340,
            frames: None,
            steady: None,
        }),
        CoreEvent::Session(SessionEvent::Exited {
            session: sid(),
            outcome: Outcome::Crash {
                code: 5,
                signature: Some(SignatureId::new("disk-full").unwrap()),
            },
        }),
        CoreEvent::Session(SessionEvent::ConcurrencyPrompt {
            running: vec![sid()],
            running_titles: vec!["Fallout Shelter".into()],
            wanted: Some(GameId::steam(356670)),
            wanted_title: "Spooky's Jump Scare Mansion".into(),
            limit: 1,
        }),
        CoreEvent::Library(LibraryEvent::Changed {
            ids: vec![GameId::steam(588430)],
        }),
        CoreEvent::Library(LibraryEvent::ArtReady {
            id: GameId::steam(588430),
        }),
        CoreEvent::Steam(SteamEvent::QrChallenge {
            svg: "<svg/>".into(),
            expires_in_s: 30,
            source: None,
        }),
        CoreEvent::Steam(SteamEvent::QrRotated),
        CoreEvent::Steam(SteamEvent::SignedIn {
            persona: "Player One".into(),
        }),
        CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::NeedsLogin,
        }),
        CoreEvent::Steam(SteamEvent::NeedsReauth),
        CoreEvent::Artifact(ArtifactEvent::Installed {
            artifact: sikarugir().spec.artifact,
        }),
        CoreEvent::Artifact(ArtifactEvent::Removed {
            artifact: ArtifactId::new("renderer/dxmt-0.80").unwrap(),
        }),
        CoreEvent::Artifact(ArtifactEvent::IntegrityProblem {
            artifact: ArtifactId::new("renderer/dxmt-0.80").unwrap(),
            detail: "tree.sha256 mismatch: v0.80/x86_64-unix/winemetal.so".into(),
        }),
        CoreEvent::Notice(Notice {
            level: NoticeLevel::Warning,
            code: NoticeCode::LeakedProcess,
            message: "Ended a leftover Windows process".into(),
        }),
    ];
    // Events are IPC outputs only (`Serialize`, no `Deserialize`, ARCHITECTURE §3.3); the UI's
    // discriminated union is checked here: `type` on every event, `kind` on every non-notice one.
    let v = serde_json::to_value(&events).unwrap();
    for ev in v.as_array().unwrap() {
        let ty = ev["type"]
            .as_str()
            .unwrap_or_else(|| panic!("no type: {ev}"));
        if ty != "notice" {
            assert!(ev["kind"].is_string(), "no kind: {ev}");
        }
    }
    insta::assert_json_snapshot!("core_events", events);
}

/// M4 contracts A2: the new event fields are optional outputs, left out while `None` (field rule
/// 2), so the M3 shapes above are unchanged.
#[test]
fn shape_m4_session_event_fields() {
    let frame = CoreEvent::Session(SessionEvent::Frame {
        session: sid(),
        p50_milli: 8_330,
        p99_milli: 16_660,
        frames: Some(1_200),
        steady: Some(true),
    });
    let mut v = serde_json::to_value(&frame).unwrap();
    v.as_object_mut().unwrap().remove("session");
    assert_eq!(
        v,
        serde_json::json!({
            "type": "session", "kind": "frame",
            "p50Milli": 8330, "p99Milli": 16660, "frames": 1200, "steady": true
        })
    );
    let advanced = CoreEvent::Session(SessionEvent::FallbackAdvanced {
        session: sid(),
        from: RendererId::new("dxmt-0.80").unwrap(),
        to: RendererId::new("dxvk-macos-1.10.3").unwrap(),
        reason: "no window within 60 s".into(),
        attempt: Some(1),
    });
    let v = serde_json::to_value(&advanced).unwrap();
    assert_eq!(v["attempt"], serde_json::json!(1));
    assert_eq!(v["kind"], serde_json::json!("fallbackAdvanced"));
    // D6: DepotDownloader's QR is the same event, with its source; the sign-in's has none.
    let qr = CoreEvent::Steam(SteamEvent::QrChallenge {
        svg: "<svg/>".into(),
        expires_in_s: 30,
        source: Some(QrSource::DepotDownloader),
    });
    assert_eq!(
        serde_json::to_value(&qr).unwrap(),
        serde_json::json!({
            "type": "steam", "kind": "qrChallenge",
            "svg": "<svg/>", "expiresInS": 30, "source": "depotDownloader"
        })
    );
}

#[test]
fn shape_validation_report_event() {
    let rt = sikarugir();
    let report = ValidationReport {
        runtime: rt.spec.artifact.clone(),
        template: TemplateId::for_runtime(&rt.spec.artifact, 1),
        profile_rev: 1,
        ready: true,
        results: vec![
            CanaryResult {
                canary: CanaryId::new("d3d11tri-x64-dxmt-0.80").unwrap(),
                app: "d3d11tri.exe".into(),
                renderer: Some(RendererId::new("dxmt-0.80").unwrap()),
                bitness: Bitness::X64,
                passed: true,
                elapsed: Millis(3_400),
                signature: None,
            },
            CanaryResult {
                canary: CanaryId::new("vktri32-moltenvk-1.4.2").unwrap(),
                app: "vktri32.exe".into(),
                renderer: Some(RendererId::new("winevulkan").unwrap()),
                bitness: Bitness::X86,
                passed: false,
                elapsed: Millis(20_000),
                signature: Some(SignatureId::new("vk-device-lost").unwrap()),
            },
        ],
    };
    assert_eq!(
        report
            .disabled_renderers()
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>(),
        ["winevulkan"]
    );
    let ev = CoreEvent::Artifact(ArtifactEvent::Validated { report });
    insta::assert_json_snapshot!("validation_report_event", ev);
}

#[test]
fn shape_job_and_session_states() {
    let jobs = vec![
        JobState::Queued,
        JobState::Running {
            step: 2,
            of: 8,
            progress: Progress {
                done: Count(1),
                total: Some(Count(4)),
                unit: ProgressUnit::Items,
                phase: "extract".into(),
            },
        },
        JobState::Succeeded,
        JobState::Failed {
            error: CoreError::integrity("sha256 mismatch"),
            retryable: false,
        },
        JobState::Cancelled,
        JobState::Interrupted { error: None },
    ];
    let sessions = vec![
        SessionState::Warming,
        SessionState::Starting,
        SessionState::WaitingWindow,
        SessionState::Running {
            game_mode: GameModeState::Identified,
        },
        SessionState::Stopping,
        SessionState::Exited {
            outcome: Outcome::CleanExit { code: 0 },
        },
    ];
    for (a, b) in [
        (serde_json::to_string(&jobs).unwrap(), "jobs"),
        (serde_json::to_string(&sessions).unwrap(), "sessions"),
    ] {
        assert!(!a.is_empty(), "{b}");
    }
    assert_eq!(
        serde_json::from_value::<Vec<JobState>>(serde_json::to_value(&jobs).unwrap()).unwrap(),
        jobs
    );
    assert_eq!(
        serde_json::from_value::<Vec<SessionState>>(serde_json::to_value(&sessions).unwrap())
            .unwrap(),
        sessions
    );
    insta::assert_json_snapshot!("job_states", jobs);
    insta::assert_json_snapshot!("session_states", sessions);
}

#[test]
fn shape_outcomes_and_keys() {
    let outcomes = vec![
        Outcome::CleanExit { code: 0 },
        Outcome::Crash {
            code: -11,
            signature: None,
        },
        Outcome::NoWindow,
        Outcome::Hung,
        Outcome::StoppedByUser,
        Outcome::LauncherHandoff,
        Outcome::NeedsLauncher {
            launcher: "ubisoft-connect".into(),
        },
        Outcome::SteamNotReady,
        Outcome::Orphaned,
    ];
    let keys: Vec<_> = outcomes.iter().map(Outcome::key).collect();
    assert_eq!(keys, Outcome::KEYS);
    insta::assert_json_snapshot!("outcomes", outcomes);
}

#[test]
fn shape_errors() {
    let kinds = ErrorKind::ALL.to_vec();
    insta::assert_json_snapshot!("error_kinds", kinds);
    let e = CoreError::no_space(Bytes::from_gib(7), Bytes(2_147_483_648));
    insta::assert_json_snapshot!("core_error_no_space", e);
}

#[test]
fn shape_layers_and_rejections() {
    let layers = vec![
        Layer::Global,
        Layer::Lane,
        Layer::Engine("unity".into()),
        Layer::Recipe {
            id: "fallout-shelter".into(),
            rev: "3".into(),
        },
        Layer::Variant(1),
        Layer::Learned,
        Layer::User,
    ];
    let keys: Vec<_> = layers.iter().map(Layer::key).collect();
    insta::assert_json_snapshot!("layers", layers);
    insta::assert_json_snapshot!("layer_keys", keys);

    let r = |s: &str| RendererId::new(s).unwrap();
    let rejections = vec![
        Rejection {
            renderer: r("d3dmetal"),
            reason: RejectReason::NotImported,
        },
        Rejection {
            renderer: r("dxmt-0.80"),
            reason: RejectReason::LaneCaps {
                lane: LaneId::upstream(),
                missing: "macdrv_functions".into(),
            },
        },
        Rejection {
            renderer: r("kosmickrisp-1.4.363.0"),
            reason: RejectReason::UnixArch {
                renderer: CpuArch::Arm64,
                runtime: CpuArch::X86_64,
            },
        },
        Rejection {
            renderer: r("vkd3d-proton-macos-4.8"),
            reason: RejectReason::Experimental,
        },
        Rejection {
            renderer: r("dxmt-0.80"),
            reason: RejectReason::MacosTooOld {
                needed: MacVersion::new(26, 0, 0),
                host: MacVersion::new(15, 6, 0),
            },
        },
        Rejection {
            renderer: r("wined3d-vk"),
            reason: RejectReason::NotInstalled {
                artifact: ArtifactId::new("renderer/moltenvk-1.4.2").unwrap(),
            },
        },
    ];
    insta::assert_json_snapshot!("rejections", rejections);
}

#[test]
fn shape_launch_plan_appendix_a() {
    let plan = appendix_a_plan();
    let json = serde_json::to_string_pretty(&plan).unwrap();
    let back: LaunchPlan = serde_json::from_str(&json).unwrap();
    assert_eq!(back, plan, "plan.json must replay losslessly");
    assert_eq!(plan.chosen_choice().unwrap().renderer.as_str(), "dxmt-0.80");
    assert!(
        plan.env
            .check_exec(std::path::Path::new("/usr/bin/env"))
            .is_err()
    );
    insta::assert_json_snapshot!("launch_plan_appendix_a", plan);
}

#[test]
fn shape_prefix_meta_toml() {
    let mut meta = game_prefix().meta;
    meta.overlay.links.push(OverlayLink {
        name: DllName::new("ddraw").unwrap(),
        arch: Bitness::X86,
        target: path(&format!(
            "{}/artifacts/renderers/cnc-ddraw-7.1.0.0-0b13ab89/ddraw.dll",
            data()
        )),
        target_sha256: digest(3),
        displaced: Some(rel(".wintomac/displaced/syswow64/ddraw.dll")),
    });
    meta.applied.redists.insert("vcrun2022-x64".into());
    let text = toml::to_string(&meta).unwrap();
    let back: PrefixMeta = toml::from_str(&text).unwrap();
    assert_eq!(back, meta);
    assert!(PrefixMeta::readable_schema(meta.schema));
    assert!(PrefixMeta::readable_schema(PrefixMeta::SCHEMA - 1));
    assert!(!PrefixMeta::readable_schema(PrefixMeta::SCHEMA + 1));
    // A typo in the commit marker is an error, not a silently dropped key.
    assert!(toml::from_str::<PrefixMeta>(&format!("profil_rev = 2\n{text}")).is_err());
    insta::assert_snapshot!("prefix_meta_toml", text);
}

/// The Steam prefix's role with and without an account (contract-changes "WP-1.8b" item 1): no
/// account writes no key, a record that names one still reads, and unknown keys stay errors.
#[test]
fn shape_steam_client_role_account_is_optional() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Doc {
        role: PrefixRole,
    }
    let none = Doc {
        role: PrefixRole::SteamClient { account: None },
    };
    let text = toml::to_string(&none).unwrap();
    assert!(!text.contains("account"), "{text}");
    assert_eq!(toml::from_str::<Doc>(&text).unwrap(), none);

    let some = Doc {
        role: PrefixRole::SteamClient {
            account: Some(SteamAccountRef {
                steam_id: SteamId::new("76561197960287930").unwrap(),
            }),
        },
    };
    let text = toml::to_string(&some).unwrap();
    assert!(text.contains("steam_id = \"76561197960287930\""), "{text}");
    assert_eq!(toml::from_str::<Doc>(&text).unwrap(), some);
    assert!(toml::from_str::<Doc>("[role]\nkind = \"steam-client\"\nacount = 1\n").is_err());

    let id = PrefixId::steam_local("67e29fb3").unwrap();
    assert_eq!(id.as_str(), "steam-local-67e29fb3");
    assert_eq!(id.kind(), PrefixIdKind::Steam);
}

#[test]
fn shape_outcome_record() {
    let rec = OutcomeRecord {
        schema: OutcomeRecord::SCHEMA,
        session: sid(),
        game: Some(GameId::steam(588430)),
        prefix: PrefixId::steam("1a2b3c4d", RT8).unwrap(),
        renderer: Some(RendererId::new("dxmt-0.80").unwrap()),
        plan_inputs_hash: digest(0x5a),
        outcome: Outcome::CleanExit { code: 0 },
        focus: FocusState::Cli,
        game_mode: GameModeState::Identified,
        elapsed_ms: Millis(3_800),
        spawn_ms: Millis(350),
        attempt: None,
        metrics: OutcomeMetrics::default(),
        leaks: 0,
    };
    let back: OutcomeRecord = serde_json::from_str(&serde_json::to_string(&rec).unwrap()).unwrap();
    assert_eq!(back, rec);
    insta::assert_json_snapshot!("outcome_record", rec);
    // The keys and values are the `run` output's (interfaces/cli.md "run"): CLI spellings, flat.
    let json = serde_json::to_string(&rec).unwrap();
    assert!(
        json.contains(r#""outcome":"clean_exit","exit_code":0,"focus":"cli""#),
        "{json}"
    );
    assert!(
        json.contains(r#""game_mode":"identified","elapsed_ms":3800,"spawn_ms":350"#),
        "{json}"
    );
    // A crash with a signature on a locked screen, a needs_launcher run that was not eligible.
    let crash = OutcomeRecord {
        outcome: Outcome::Crash {
            code: 5,
            signature: Some(SignatureId::new("disk-full").unwrap()),
        },
        focus: FocusState::ScreenLocked,
        game_mode: GameModeState::NotEligible,
        game: None,
        renderer: None,
        ..rec.clone()
    };
    let back: OutcomeRecord =
        serde_json::from_str(&serde_json::to_string(&crash).unwrap()).unwrap();
    assert_eq!(back, crash);
    insta::assert_json_snapshot!("outcome_record_crash", crash);
    let other = OutcomeRecord {
        outcome: Outcome::NeedsLauncher {
            launcher: "ea-app".into(),
        },
        focus: FocusState::UserActiveElsewhere,
        game_mode: GameModeState::On,
        ..rec.clone()
    };
    let json = serde_json::to_string(&other).unwrap();
    assert!(
        json.contains(r#""outcome":"needs_launcher","launcher":"ea-app","focus":"user-active-elsewhere","game_mode":"on""#),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<OutcomeRecord>(&json).unwrap(), other);
    // Unknown keys and values are refused.
    let bad = json.replace(
        r#""focus":"user-active-elsewhere""#,
        r#""focus":"userActiveElsewhere""#,
    );
    assert!(serde_json::from_str::<OutcomeRecord>(&bad).is_err());
    let extra = json.replacen('{', r#"{"elapsed":1,"#, 1);
    assert!(serde_json::from_str::<OutcomeRecord>(&extra).is_err());
}

/// M4 contracts A1 and E8: schema 2 adds `attempt` and the measured keys, flat, in the `run`
/// order after `spawn_ms`; `steady` is all three keys or none; schema 1 still reads, and a
/// schema the build does not know is refused.
#[test]
fn shape_outcome_record_m4() {
    let rec = OutcomeRecord {
        schema: OutcomeRecord::SCHEMA,
        session: sid(),
        game: Some(GameId::steam(588430)),
        prefix: PrefixId::steam("1a2b3c4d", RT8).unwrap(),
        renderer: Some(RendererId::new("dxvk-macos-1.10.3").unwrap()),
        plan_inputs_hash: digest(0x5a),
        outcome: Outcome::StoppedByUser,
        focus: FocusState::Frontmost,
        game_mode: GameModeState::On,
        elapsed_ms: Millis(130_000),
        spawn_ms: Millis(350),
        attempt: Some(1),
        metrics: OutcomeMetrics {
            first_window_ms: Some(Millis(2_100)),
            fullscreen_ms: Some(Millis(2_600)),
            frontmost_ms: Some(Millis(2_400)),
            game_mode_on_ms: Some(Millis(3_900)),
            activation_ms: Some(Millis(300)),
            hitch_ms: Some(Millis(48)),
            hud_frames: Some(14_400),
            steady: Some(SteadyFrames {
                frames: 13_800,
                p50_milli: 8_330,
                p99_milli: 9_100,
            }),
            audio_latency_ms: Some(Millis(21)),
            overlay: None,
        },
        leaks: 0,
    };
    assert_eq!(OutcomeRecord::SCHEMA, 2);
    let json = serde_json::to_string(&rec).unwrap();
    assert!(
        json.contains(concat!(
            r#""elapsed_ms":130000,"spawn_ms":350,"attempt":1,"first_window_ms":2100,"#,
            r#""fullscreen_ms":2600,"frontmost_ms":2400,"game_mode_on_ms":3900,"#,
            r#""activation_ms":300,"hitch_ms":48,"hud_frames":14400,"steady_frames":13800,"#,
            r#""steady_p50_milli":8330,"steady_p99_milli":9100,"audio_latency_ms":21,"leaks":0}"#
        )),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<OutcomeRecord>(&json).unwrap(), rec);
    insta::assert_json_snapshot!("outcome_record_m4", rec);

    // A schema-1 file (M3) reads, with nothing measured.
    let m3 = serde_json::to_value(OutcomeRecord {
        schema: 1,
        attempt: None,
        metrics: OutcomeMetrics::default(),
        ..rec.clone()
    })
    .unwrap();
    let back: OutcomeRecord = serde_json::from_value(m3.clone()).unwrap();
    assert_eq!(back.schema, 1);
    assert!(back.metrics.is_empty() && back.attempt.is_none());

    // A schema this build does not know is refused explicitly, and so is schema 0.
    for schema in [0, 3, 99] {
        let mut v = m3.clone();
        v["schema"] = serde_json::json!(schema);
        let e = serde_json::from_value::<OutcomeRecord>(v).unwrap_err();
        assert!(e.to_string().contains("outcome schema"), "{e}");
    }
    assert!(OutcomeRecord::readable_schema(1) && OutcomeRecord::readable_schema(2));

    // `steady` is all or none.
    let full = serde_json::to_value(&rec).unwrap();
    for drop in ["steady_frames", "steady_p50_milli", "steady_p99_milli"] {
        let mut v = full.clone();
        v.as_object_mut().unwrap().remove(drop);
        let e = serde_json::from_value::<OutcomeRecord>(v).unwrap_err();
        assert!(e.to_string().contains("come together"), "{drop}: {e}");
    }
    // `overlay` is reserved: kept when set.
    let with_overlay = OutcomeRecord {
        metrics: OutcomeMetrics {
            overlay: Some("metal-hud".into()),
            ..rec.metrics.clone()
        },
        ..rec.clone()
    };
    let json = serde_json::to_string(&with_overlay).unwrap();
    assert!(
        json.contains(r#""audio_latency_ms":21,"overlay":"metal-hud","leaks":0}"#),
        "{json}"
    );
    assert_eq!(
        serde_json::from_str::<OutcomeRecord>(&json).unwrap(),
        with_overlay
    );
}

#[test]
fn shape_effective_config_defaults() {
    let c = EffectiveConfig::builtin_defaults();
    let back: EffectiveConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back, c);
    insta::assert_json_snapshot!("effective_config_defaults", c);
}

/// `recipe` (CCR WP-1.6 item 5) is omitted while `None`, so a config without a recipe keeps its
/// JSON (and the planner's `inputs_hash`); set, it round-trips.
#[test]
fn shape_effective_config_recipe() {
    let mut c = EffectiveConfig::builtin_defaults();
    let json = serde_json::to_string(&c).unwrap();
    assert!(!json.contains(r#""recipe""#), "{json}");
    c.recipe = Some("fallout-shelter@1".into());
    let json = serde_json::to_string(&c).unwrap();
    assert!(
        json.ends_with(r#","recipe":"fallout-shelter@1"}"#),
        "{json}"
    );
    let back: EffectiveConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(back, c);
}

#[test]
fn shape_game() {
    let g = Game {
        id: GameId::steam(588430),
        title: "Fallout Shelter".into(),
        sources: vec![LibrarySource::Steam {
            appid: 588430,
            account: SteamAccountRef {
                steam_id: SteamId::new("76561197960287930").unwrap(),
            },
        }],
        builds: vec![
            GameBuild {
                platform: Platform::Windows,
                arches: vec![CpuArch::X86_64],
                drm: DrmKind::Steamworks,
            },
            GameBuild {
                platform: Platform::MacOs,
                arches: vec![CpuArch::Arm64, CpuArch::X86_64],
                drm: DrmKind::Steamworks,
            },
        ],
        install: None,
        preference: SourcePreference::default(),
    };
    assert_eq!(g.preferred_build().unwrap().platform, Platform::MacOs);
    let back: Game = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
    assert_eq!(back, g);
    insta::assert_json_snapshot!("game", g);
}
