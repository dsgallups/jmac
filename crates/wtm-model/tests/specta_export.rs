//! `cargo test -p wtm-model --features specta -- specta_export`: every IPC-facing model type
//! exports to TypeScript with no BigInt error (ARCHITECTURE §3.3 "IPC typing", MILESTONES WP-0.2).
//!
//! It exports the same way tauri-specta rc.26 does for `bindings.ts` (`specta_serde::PhasesFormat`,
//! and the unified `Format` that `disable_serde_phases` selects).
#![cfg(feature = "specta")]

use specta::Types;
use specta_typescript::Typescript;
use wtm_model::*;

/// The IPC roots: everything `CoreEvent` reaches, plus the building blocks the core's DTOs embed.
fn ipc_types() -> Types {
    Types::default()
        // the event bus and errors
        .register::<CoreEvent>()
        .register::<CoreError>()
        .register::<ErrorKind>()
        .register::<SpaceShortfall>()
        // jobs and sessions
        .register::<JobId>()
        .register::<JobState>()
        .register::<JobKindTag>()
        .register::<Progress>()
        .register::<SessionId>()
        .register::<SessionState>()
        .register::<Outcome>()
        .register::<GameModeState>()
        .register::<FocusState>()
        .register::<StopMode>()
        .register::<LogLine>()
        .register::<Notice>()
        .register::<NoticeCode>()
        // ids and units
        .register::<GameId>()
        .register::<ArtifactId>()
        .register::<ArtifactKind>()
        .register::<ArtifactRef>()
        .register::<RendererId>()
        .register::<PrefixId>()
        .register::<TemplateId>()
        .register::<SignatureId>()
        .register::<CanaryId>()
        .register::<LaneId>()
        .register::<SteamId>()
        .register::<IssueFlag>()
        .register::<CatalogRev>()
        .register::<Digest>()
        .register::<DriveLetter>()
        .register::<Bytes>()
        .register::<Millis>()
        .register::<Count>()
        .register::<MacVersion>()
        // domain vocabulary shown in the UI
        .register::<Platform>()
        .register::<CpuArch>()
        .register::<Bitness>()
        .register::<GfxApi>()
        .register::<Tri>()
        .register::<DrmKind>()
        .register::<GameBuild>()
        .register::<RendererKind>()
        .register::<Tier>()
        .register::<Layer>()
        .register::<Origin>()
        .register::<Rating>()
        .register::<SyncMode>()
        .register::<Rejection>()
        .register::<RejectReason>()
        .register::<ExportMode>()
        .register::<SteamLaunch>()
        .register::<CloudPolicy>()
        .register::<SteamClientState>()
        .register::<DownloaderKind>()
        .register::<ValidationReport>()
        .register::<CanaryResult>()
        .register::<ReleaseChannel>()
        .register::<ReleaseInfo>()
        .register::<LinuxRunnerStatus>()
}

#[test]
fn specta_export_phases_format_has_no_bigint() {
    let ts = Typescript::default()
        .export(&ipc_types(), specta_serde::PhasesFormat)
        .unwrap_or_else(|e| panic!("specta export failed: {e}"));
    assert!(!ts.to_lowercase().contains("bigint"), "{ts}");
    for name in [
        "CoreEvent",
        "JobEvent",
        "SessionEvent",
        "ErrorKind",
        "Outcome",
        "NoticeCode",
    ] {
        assert!(ts.contains(name), "{name} missing from:\n{ts}");
    }
}

#[test]
fn specta_export_unified_format_has_no_bigint() {
    let ts = Typescript::default()
        .export(&ipc_types(), specta_serde::Format)
        .unwrap_or_else(|e| panic!("specta export failed: {e}"));
    assert!(!ts.to_lowercase().contains("bigint"), "{ts}");
}

#[test]
fn specta_export_units_are_numbers_and_ids_strings() {
    let ts = Typescript::default()
        .export(&ipc_types(), specta_serde::PhasesFormat)
        .unwrap();
    // `export type Bytes = number;` and friends (u64 newtypes cross as TS numbers).
    for unit in ["Bytes", "Millis", "Count"] {
        let decl = ts
            .lines()
            .find(|l| l.contains(&format!("type {unit} =")))
            .unwrap_or_else(|| panic!("no {unit} declaration in:\n{ts}"));
        assert!(decl.contains("number"), "{decl}");
    }
    for id in ["GameId", "Digest", "SteamId", "MacVersion"] {
        let decl = ts
            .lines()
            .find(|l| l.contains(&format!("type {id} =")))
            .unwrap_or_else(|| panic!("no {id} declaration in:\n{ts}"));
        assert!(decl.contains("string"), "{decl}");
    }
    // CoreEvent is a discriminated union on `type`.
    assert!(ts.contains("type: \"job\""), "{ts}");
}

/// The guard is real: a bare `u64` in an IPC type fails the export (so the tests above would
/// catch one slipping into the model).
#[test]
fn specta_export_rejects_a_bare_u64() {
    #[derive(specta::Type, serde::Serialize)]
    #[allow(dead_code)]
    struct Leaky {
        bytes: u64,
    }
    let err = Typescript::default()
        .export(
            &Types::default().register::<Leaky>(),
            specta_serde::PhasesFormat,
        )
        .expect_err("a u64 must not export");
    assert!(err.to_string().to_lowercase().contains("bigint"), "{err}");
}

/// What WP-0.3 needs to know about `PhasesFormat` (ARCHITECTURE §3.3 "Outputs are
/// `Serialize`-only"): the `T_Serialize | T_Deserialize` split comes from serde's attribute rules
/// (a missing `Option` field deserialises as `None`), not from which traits a type derives. A
/// `Serialize`-only output with an `Option` field still splits, so dropping `Deserialize` cannot
/// remove the split. Which side `bindings.ts` uses for results and events (or the unified
/// `Format`) is WP-0.3's choice.
#[test]
fn specta_export_phases_split_follows_serde_attributes_not_derives() {
    #[derive(specta::Type, serde::Serialize)]
    #[allow(dead_code)]
    struct OutputOnly {
        total: Option<Count>,
    }
    let ts = Typescript::default()
        .export(
            &Types::default().register::<OutputOnly>(),
            specta_serde::PhasesFormat,
        )
        .unwrap();
    assert!(
        ts.contains("OutputOnly = OutputOnly_Serialize | OutputOnly_Deserialize"),
        "{ts}"
    );
    let serialize = ts
        .split("export type OutputOnly_Serialize")
        .nth(1)
        .unwrap_or_else(|| panic!("{ts}"));
    assert!(serialize.contains("total: Count | null"), "{ts}");
}
