//! `acf_` tests: synthetic fixtures only.

use super::*;
use proptest::prelude::*;
use wtm_model::Bytes;

/// What `spikes/steam/write_acf.py` writes for the inputs of [`input`] (run once by hand with
/// `python3 -I`; `lastupdated` pinned), except `AutoUpdateBehavior`, which we set to 1.
const GOLDEN: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"588430\"\n\t\"universe\"\t\t\"1\"\n\t\"name\"\t\t\"Fallout \\\"Shelter\\\" \\\\ x\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Fallout Shelter\"\n\t\"lastupdated\"\t\t\"1793613228\"\n\t\"LastPlayed\"\t\t\"0\"\n\t\"SizeOnDisk\"\t\t\"1024\"\n\t\"StagingSize\"\t\t\"0\"\n\t\"buildid\"\t\t\"20123456\"\n\t\"LastOwner\"\t\t\"76561197960287930\"\n\t\"DownloadType\"\t\t\"1\"\n\t\"UpdateResult\"\t\t\"0\"\n\t\"BytesToDownload\"\t\t\"0\"\n\t\"BytesDownloaded\"\t\t\"0\"\n\t\"BytesToStage\"\t\t\"0\"\n\t\"BytesStaged\"\t\t\"0\"\n\t\"TargetBuildID\"\t\t\"0\"\n\t\"AutoUpdateBehavior\"\t\t\"1\"\n\t\"AllowOtherDownloadsWhileRunning\"\t\t\"0\"\n\t\"ScheduledAutoUpdate\"\t\t\"0\"\n\t\"InstalledDepots\"\n\t{\n\t\t\"588431\"\n\t\t{\n\t\t\t\"manifest\"\t\t\"7604377918839582995\"\n\t\t\t\"size\"\t\t\"1000\"\n\t\t}\n\t\t\"588432\"\n\t\t{\n\t\t\t\"manifest\"\t\t\"42\"\n\t\t\t\"size\"\t\t\"24\"\n\t\t}\n\t}\n\t\"UserConfig\"\n\t{\n\t\t\"language\"\t\t\"english\"\n\t}\n\t\"MountedConfig\"\n\t{\n\t\t\"language\"\t\t\"english\"\n\t}\n}\n";

fn owner() -> SteamId {
    SteamId::new("76561197960287930").unwrap()
}

fn result() -> DepotResult {
    DepotResult {
        appid: 588_430,
        buildid: None,
        // Out of order on purpose: the manifest lists depots sorted.
        installed_depots: vec![
            InstalledDepot {
                depot: 588_432,
                manifest: "42".into(),
                size: Bytes(24),
            },
            InstalledDepot {
                depot: 588_431,
                manifest: "7604377918839582995".into(),
                size: Bytes(1000),
            },
        ],
        bytes_downloaded: Bytes(1024),
        files: None,
    }
}

fn input(o: &SteamId) -> AcfInput<'_> {
    AcfInput {
        name: "Fallout \"Shelter\" \\ x",
        installdir: "Fallout Shelter",
        buildid: 20_123_456,
        owner: Some(o),
        language: "english",
        now_unix: 1_793_613_228,
    }
}

#[test]
fn acf_writer_matches_write_acf_py_with_auto_update_on_launch() {
    let o = owner();
    let m = AppManifest::from_install(&result(), &input(&o)).unwrap();
    assert_eq!(m.auto_update_behavior, AUTO_UPDATE_ON_LAUNCH);
    assert_eq!(m.to_text(), GOLDEN);
}

#[test]
fn acf_round_trip() {
    let o = owner();
    let m = AppManifest::from_install(&result(), &input(&o)).unwrap();
    let back = AppManifest::parse(&m.to_text()).unwrap();
    assert_eq!(back, m);
    assert!(back.is_installed() && !back.is_updating());
    assert_eq!(back.size_on_disk, 1024);
    assert_eq!(back.installed_depots[0].depot, 588_431);
}

#[test]
fn acf_downloader_buildid_wins_over_pics() {
    let o = owner();
    let mut r = result();
    r.buildid = Some(7);
    assert_eq!(
        AppManifest::from_install(&r, &input(&o)).unwrap().buildid,
        7
    );
}

#[test]
fn acf_without_an_owner_writes_zero() {
    let o = owner();
    let mut i = input(&o);
    i.owner = None;
    let m = AppManifest::from_install(&result(), &i).unwrap();
    assert!(m.to_text().contains("\"LastOwner\"\t\t\"0\""));
}

#[test]
fn acf_refuses_no_depots_and_unsafe_install_dirs() {
    let o = owner();
    let mut r = result();
    r.installed_depots.clear();
    assert_eq!(
        AppManifest::from_install(&r, &input(&o)).unwrap_err().kind,
        wtm_model::ErrorKind::InvalidInput
    );
    for bad in ["", ".", "..", "a/b", "a\\b"] {
        let mut i = input(&o);
        i.installdir = bad;
        assert!(AppManifest::from_install(&result(), &i).is_err(), "{bad:?}");
    }
}

/// A manifest as a real client writes it (keys capitalised differently, extra keys, a DLC depot
/// and `InstallScripts`): we read what we need and ignore the rest.
#[test]
fn acf_reads_a_client_written_manifest() {
    let text = r#""AppState"
{
	"appid"		"10"
	"Universe"		"1"
	"name"		"Counter-Strike"
	"StateFlags"		"6"
	"installdir"		"Half-Life"
	"LastUpdated"		"1700000000"
	"SizeOnDisk"		"500"
	"buildid"		"99"
	"LastOwner"		"0"
	"AutoUpdateBehavior"		"0"
	"InstalledDepots"
	{
		"11"
		{
			"manifest"		"123"
			"size"		"400"
		}
		"12"
		{
			"manifest"		"456"
			"size"		"100"
			"dlcappid"		"13"
		}
	}
	"InstallScripts"
	{
		"11"		"installscript.vdf"
	}
	"UserConfig"
	{
		"language"		"german"
	}
}"#;
    let m = AppManifest::parse(text).unwrap();
    assert_eq!(m.appid, 10);
    assert!(
        m.is_installed() && m.is_updating(),
        "StateFlags 6 = installed + update required"
    );
    assert_eq!(m.last_updated, 1_700_000_000);
    assert_eq!(m.installed_depots[1].dlcappid, Some(13));
    assert_eq!(m.language, "german");
    assert_eq!(AppManifest::beta_key(text), None, "no BetaKey: public");
}

/// `steam adopt` keeps a title on the branch the client had it on (M4 WP-4.6 review).
#[test]
fn acf_beta_key_is_the_users_branch_never_public() {
    let acf = |user: &str, mounted: &str| {
        format!(
            "\"AppState\"\n{{\n\"appid\" \"10\"\n\"StateFlags\" \"4\"\n\"installdir\" \"X\"\n\
             \"UserConfig\"\n{{\n{user}\n}}\n\"MountedConfig\"\n{{\n{mounted}\n}}\n}}\n"
        )
    };
    assert_eq!(
        AppManifest::beta_key(&acf("\"BetaKey\" \"beta\"", "")).as_deref(),
        Some("beta")
    );
    assert_eq!(
        AppManifest::beta_key(&acf("", "\"BetaKey\" \"previous\"")).as_deref(),
        Some("previous"),
        "MountedConfig when UserConfig has none"
    );
    assert_eq!(
        AppManifest::beta_key(&acf("\"BetaKey\" \"public\"", "")),
        None
    );
    assert_eq!(AppManifest::beta_key(&acf("\"BetaKey\" \"\"", "")), None);
    assert_eq!(AppManifest::beta_key("not an acf"), None);
}

#[test]
fn acf_parse_errors_name_the_missing_key() {
    assert!(matches!(
        AppManifest::parse("\"x\" {}"),
        Err(AcfError::Missing("AppState"))
    ));
    assert!(matches!(
        AppManifest::parse("\"AppState\" { \"appid\" \"1\" \"StateFlags\" \"4\" }"),
        Err(AcfError::Missing("installdir"))
    ));
    assert!(matches!(
        AppManifest::parse(
            "\"AppState\" { \"appid\" \"1\" \"StateFlags\" \"4\" \"installdir\" \"d\" \"InstalledDepots\" { \"x\" { } } }"
        ),
        Err(AcfError::Bad(_))
    ));
}

#[test]
fn acf_write_to_is_atomic_and_read_back() {
    let tmp = tempfile::tempdir().unwrap();
    let steamapps = tmp.path().join("library/steamapps");
    let o = owner();
    let m = AppManifest::from_install(&result(), &input(&o)).unwrap();
    let path = m.write_to(&steamapps).unwrap();
    assert_eq!(path.file_name().unwrap(), "appmanifest_588430.acf");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), GOLDEN);
    // No temporary file is left behind.
    let names: Vec<_> = std::fs::read_dir(&steamapps)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert_eq!(
        AppManifest::read_from(&steamapps, 588_430).unwrap(),
        Some(m.clone())
    );
    assert_eq!(AppManifest::read_from(&steamapps, 1).unwrap(), None);
    // A damaged manifest is skipped by the scan and reported.
    std::fs::write(steamapps.join("appmanifest_7.acf"), "\"AppState\" {").unwrap();
    std::fs::write(steamapps.join("notes.txt"), "x").unwrap();
    let (ok, bad) = AppManifest::scan(&steamapps);
    assert_eq!(ok, vec![m]);
    assert_eq!(bad, vec!["appmanifest_7.acf".to_owned()]);
    assert_eq!(
        AppManifest::read_from(&steamapps, 7).unwrap_err().kind,
        wtm_model::ErrorKind::Integrity
    );
}

proptest! {
    #[test]
    fn acf_round_trip_any_name_and_depots(
        name in "[^\u{0}]{0,40}",
        installdir in "[A-Za-z0-9 ._'-]{1,30}",
        buildid in any::<u32>(),
        depots in proptest::collection::btree_map(any::<u32>(), (any::<u64>(), 0u64..1u64 << 40), 1..6),
        language in "[a-z]{2,10}",
    ) {
        prop_assume!(installdir != ".." && installdir != ".");
        let r = DepotResult {
            appid: 1,
            buildid: None,
            installed_depots: depots
                .iter()
                .map(|(d, (m, s))| InstalledDepot { depot: *d, manifest: m.to_string(), size: Bytes(*s) })
                .collect(),
            bytes_downloaded: Bytes(0),
            files: None,
        };
        let i = AcfInput { name: &name, installdir: &installdir, buildid, owner: None, language: &language, now_unix: 5 };
        let m = AppManifest::from_install(&r, &i).unwrap();
        prop_assert_eq!(AppManifest::parse(&m.to_text()).unwrap(), m);
    }
}
