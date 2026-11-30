//! `cargo test -p wintomac-core --features specta -- specta_export`: every IPC DTO exports to
//! TypeScript without BigInt, the way tauri-specta rc.26 exports `bindings.ts`
//! (`specta_serde::PhasesFormat`, and the unified `Format`). The TypeScript is also snapshotted, so
//! any DTO change shows up in review (DTO changes are contract changes, ARCHITECTURE §16.3).
#![cfg(feature = "specta")]

use specta::Types;
use specta_typescript::Typescript;
use wintomac_core::api::*;
use wintomac_core::model::{CoreEvent, LogLine};

/// Every IPC input and output type of `CoreApi`, plus the event bus.
fn ipc_types() -> Types {
    Types::default()
        .register::<CoreEvent>()
        .register::<LogLine>()
        .register::<IpcError>()
        .register::<JobIdDto>()
        .register::<SessionIdDto>()
        .register::<PathRef>()
        .register::<UninstallPreview>()
        .register::<Snapshot>()
        .register::<AppInfo>()
        .register::<Settings>()
        .register::<SettingsPatch>()
        .register::<JobView>()
        .register::<ArtifactView>()
        .register::<PrefixTarget>()
        .register::<PrefixView>()
        .register::<SnapshotView>()
        .register::<DmgCandidate>()
        .register::<D3dMetalStatus>()
        .register::<GameQuery>()
        .register::<GamePage>()
        .register::<GameDetail>()
        .register::<AddLocalGame>()
        .register::<EffectiveConfigView>()
        .register::<UserOverridesDto>()
        .register::<PlayOptions>()
        .register::<StopModeDto>()
        .register::<SessionView>()
        .register::<QrChallengeDto>()
        .register::<SteamStatus>()
        .register::<InstallOptions>()
        .register::<StorageReport>()
        .register::<PurgeSpecDto>()
        .register::<LibraryFolderView>()
        .register::<ReleaseInfoDto>()
        .register::<UninstallOptionsDto>()
        .register::<ProtonDbHint>()
        .register::<ExportRequestDto>()
        .register::<ExportPreview>()
        .register::<ExportView>()
        .register::<Pad>()
        .register::<InputEvent>()
        .register::<DoctorOptions>()
        .register::<DoctorReport>()
        .register::<CanaryScopeDto>()
        .register::<DiagScopeDto>()
        // M4 Wave 0 (contracts D1–D13): the new commands' inputs and outputs.
        .register::<KnownPage>()
        .register::<UserOverridesView>()
        .register::<FrameSeries>()
        .register::<HandOffView>()
        .register::<AnticheatHintDto>()
        .register::<ShareRunDto>()
        .register::<ShareSnippetDto>()
        .register::<CanaryRowView>()
        // M4.5, WP-4.5.2: "Use jmac in Terminal".
        .register::<CliLinkView>()
}

fn export(phases: bool) -> String {
    let ts = if phases {
        Typescript::default().export(&ipc_types(), specta_serde::PhasesFormat)
    } else {
        Typescript::default().export(&ipc_types(), specta_serde::Format)
    };
    ts.unwrap_or_else(|e| panic!("specta export failed: {e}"))
}

#[test]
fn specta_export_dtos_have_no_bigint() {
    for phases in [true, false] {
        let ts = export(phases);
        assert!(!ts.to_lowercase().contains("bigint"), "{ts}");
        for name in [
            "IpcError",
            "Snapshot",
            "GameDetail",
            "SteamStatus",
            "DoctorReport",
            "CanaryScopeDto",
            "UninstallPreview",
            "UserOverridesView",
            "FrameSeries",
            "HandOffView",
            "AnticheatHintDto",
            "ShareSnippetDto",
            "CanaryRowView",
            "VolumeView",
            "NativeFeelView",
            "QrSource",
        ] {
            assert!(
                ts.contains(&format!("type {name}")),
                "{name} missing:\n{ts}"
            );
        }
    }
}

#[test]
fn specta_export_dtos_are_camel_case_and_ids_are_strings() {
    let ts = export(false);
    assert!(ts.contains("notImplemented: boolean"), "{ts}");
    assert!(ts.contains("contractVersion: number"), "{ts}");
    let decl = ts
        .lines()
        .find(|l| l.contains("type PrefixTarget ="))
        .unwrap_or_else(|| panic!("{ts}"));
    assert!(decl.contains("string"), "{decl}");
}

/// Freezes the IPC surface: review this snapshot with every DTO change (and bump
/// `CONTRACT_VERSION` when it breaks).
#[test]
fn specta_export_dtos_snapshot() {
    insta::assert_snapshot!("ipc_dtos_unified", export(false));
}
