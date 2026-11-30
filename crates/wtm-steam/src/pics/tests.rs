//! `pics_` and `download_select_` tests: app info from text and binary VDF (synthetic), and the
//! depot choice every downloader shares.

use super::*;
use crate::vdf::{Obj, Value, parse_text};

/// A PICS answer as text VDF, the shape steamroom returns (synthetic, modelled on 588430).
pub(crate) const APPINFO_588430: &str = r#""appinfo"
{
	"appid"		"588430"
	"common"
	{
		"name"		"Fallout Shelter"
		"type"		"Game"
		"oslist"		"windows"
	}
	"config"
	{
		"installdir"		"Fallout Shelter"
		"launch"
		{
			"0"
			{
				"executable"		"FalloutShelter.exe"
				"type"		"default"
				"config"
				{
					"oslist"		"windows"
				}
			}
			"1"
			{
				"executable"		"FalloutShelter.exe"
				"arguments"		"-screen-fullscreen 0"
				"type"		"option1"
				"description"		"Windowed"
			}
		}
	}
	"depots"
	{
		"228983"
		{
			"depotfromapp"		"228980"
			"sharedinstall"		"1"
		}
		"588431"
		{
			"config"
			{
				"oslist"		"windows"
				"osarch"		"64"
			}
			"manifests"
			{
				"public"
				{
					"gid"		"7604377918839582995"
					"size"		"2000000000"
					"download"		"900000000"
				}
				"beta"
				{
					"gid"		"1111"
				}
			}
		}
		"588432"
		{
			"config"
			{
				"oslist"		"windows"
				"osarch"		"32"
			}
			"manifests"
			{
				"public"		"2222"
			}
		}
		"588433"
		{
			"config"
			{
				"oslist"		"windows"
				"language"		"german"
			}
			"manifests"
			{
				"public"		"3333"
			}
		}
		"588434"
		{
			"config"
			{
				"oslist"		"macos"
			}
			"manifests"
			{
				"public"		"4444"
			}
		}
		"588435"
		{
			"dlcappid"		"600000"
			"manifests"
			{
				"public"		"5555"
			}
		}
		"588436"
		{
			"config"
			{
				"lowviolence"		"1"
			}
			"manifests"
			{
				"public"		"6666"
			}
		}
		"588437"
		{
			"encryptedmanifests"
			{
				"secret"
				{
					"encrypted_gid_2"		"AAAA"
				}
			}
		}
		"branches"
		{
			"public"
			{
				"buildid"		"20123456"
			}
			"beta"
			{
				"buildid"		"20200000"
				"description"		"Beta"
			}
			"secret"
			{
				"buildid"		"1"
				"pwdrequired"		"1"
			}
		}
	}
	"ufs"
	{
		"quota"		"1000000"
		"savefiles"
		{
			"0"
			{
				"root"		"WinMyDocuments"
				"path"		"Fallout Shelter"
			}
		}
	}
}
"#;

pub(crate) fn info_588430() -> AppInfo {
    AppInfo::from_vdf(588_430, &parse_text(APPINFO_588430).unwrap()).unwrap()
}

#[test]
fn pics_app_info_reads_text_vdf() {
    let i = info_588430();
    assert_eq!(i.name.as_deref(), Some("Fallout Shelter"));
    assert_eq!(i.kind.as_deref(), Some("game"));
    assert_eq!(i.oslist, vec![Platform::Windows]);
    assert_eq!(i.installdir.as_deref(), Some("Fallout Shelter"));
    assert_eq!(i.buildid(None), Some(20_123_456));
    assert_eq!(i.buildid(Some("BETA")), Some(20_200_000));
    assert!(i.branches["secret"].password_required);
    assert!(i.auto_cloud, "ufs savefiles → Auto-Cloud");
    assert_eq!(i.depots.len(), 8, "every numeric key, not `branches`");
    let d = i.depots.iter().find(|d| d.depot == 588_431).unwrap();
    assert_eq!(d.osarch, Some(64));
    assert_eq!(d.manifests["public"], "7604377918839582995");
    assert_eq!(d.sizes["public"], 2_000_000_000);
    assert_eq!(
        i.depots
            .iter()
            .find(|d| d.depot == 588_432)
            .unwrap()
            .manifests["public"],
        "2222",
        "the older manifests/<branch> = gid layout"
    );
    let launch = i.launch_for(Platform::Windows);
    assert_eq!(launch.len(), 2);
    assert_eq!(launch[0].kind.as_deref(), Some("default"));
    assert_eq!((launch[0].index, launch[1].index), (Some(0), Some(1)));
    assert_eq!(launch[1].arguments.as_deref(), Some("-screen-fullscreen 0"));
}

/// The same app info in binary form (as in native Steam's appinfo.vdf), numbers as `I32`.
#[test]
fn pics_app_info_reads_binary_vdf_numbers() {
    let bin = Obj::new().with(
        "appinfo",
        Obj::new()
            .with("appid", Value::I32(10))
            .with("config", Obj::new().with("installdir", "Half-Life"))
            .with(
                "depots",
                Obj::new()
                    .with(
                        "11",
                        Obj::new()
                            .with("config", Obj::new().with("osarch", Value::I32(64)))
                            .with(
                                "manifests",
                                Obj::new().with("public", Obj::new().with("gid", Value::U64(99))),
                            ),
                    )
                    .with(
                        "branches",
                        Obj::new().with("public", Obj::new().with("buildid", Value::I32(7))),
                    ),
            ),
    );
    let bytes = crate::vdf::write_binary(&bin);
    let back = crate::vdf::parse_binary(&bytes, None).unwrap();
    let i = AppInfo::from_vdf(10, &back).unwrap();
    assert_eq!(i.buildid(None), Some(7));
    assert_eq!(i.depots[0].osarch, Some(64));
    assert_eq!(i.depots[0].manifests["public"], "99");
    assert!(i.oslist.is_empty());
}

#[test]
fn pics_wrong_appid_is_an_integrity_error() {
    let e = AppInfo::from_vdf(1, &parse_text(APPINFO_588430).unwrap()).unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Integrity);
}

#[test]
fn pics_oslist_parses_tokens() {
    assert_eq!(
        parse_oslist("windows,macos , linux,psvita"),
        vec![Platform::MacOs, Platform::Windows, Platform::Linux]
    );
    assert!(parse_oslist("").is_empty());
}

#[test]
fn download_select_follows_depotdownloader_rules() {
    let i = info_588430();
    let s = select_depots(&i, Platform::Windows, CpuArch::X86_64, "english", None, &[]).unwrap();
    assert_eq!(
        s.depots.iter().map(|d| d.depot).collect::<Vec<_>>(),
        vec![588_431],
        "64-bit Windows, English, no DLC, no low-violence"
    );
    assert_eq!(s.depots[0].size, Some(2_000_000_000));
    let why: BTreeMap<u32, Skipped> = s.skipped.into_iter().collect();
    assert_eq!(why[&228_983], Skipped::SharedInstall(228_980));
    assert_eq!(why[&588_432], Skipped::Arch);
    assert_eq!(why[&588_433], Skipped::Language);
    assert_eq!(why[&588_434], Skipped::Os);
    assert_eq!(why[&588_435], Skipped::DlcNotRequested(600_000));
    assert_eq!(why[&588_436], Skipped::LowViolence);
    assert_eq!(why[&588_437], Skipped::NoManifestForBranch);
}

#[test]
fn download_select_takes_dlc_language_arch_and_branch() {
    let i = info_588430();
    let s = select_depots(
        &i,
        Platform::Windows,
        CpuArch::X86,
        "German",
        None,
        &[600_000],
    )
    .unwrap();
    assert_eq!(
        s.depots.iter().map(|d| d.depot).collect::<Vec<_>>(),
        vec![588_432, 588_433, 588_435]
    );
    assert_eq!(s.depots[2].dlcappid, Some(600_000));
    let beta = select_depots(
        &i,
        Platform::Windows,
        CpuArch::X86_64,
        "english",
        Some("beta"),
        &[],
    )
    .unwrap();
    assert_eq!(beta.depots.len(), 1);
    assert_eq!(beta.depots[0].manifest, "1111");
    assert_eq!(
        select_depots(
            &i,
            Platform::Windows,
            CpuArch::X86_64,
            "english",
            Some("secret"),
            &[]
        )
        .err()
        .map(|e| e.kind),
        Some(wtm_model::ErrorKind::Unsupported),
        "password branches are refused"
    );
    assert_eq!(
        select_depots(
            &i,
            Platform::Windows,
            CpuArch::X86_64,
            "english",
            Some("nope"),
            &[]
        )
        .err()
        .map(|e| e.kind),
        Some(wtm_model::ErrorKind::NotFound)
    );
    assert_eq!(
        select_depots(&i, Platform::Linux, CpuArch::X86_64, "english", None, &[])
            .err()
            .map(|e| e.kind),
        Some(wtm_model::ErrorKind::NotFound),
        "no Linux depot"
    );
}

#[test]
fn pics_buffer_is_text_vdf_with_a_trailing_nul() {
    let mut buf = APPINFO_588430.as_bytes().to_vec();
    buf.push(0);
    buf.extend_from_slice(b"garbage after the terminator");
    let i = parse_pics_buffer(588_430, &buf).unwrap();
    assert_eq!(i, info_588430());
    let e = parse_pics_buffer(588_430, b"\"appinfo\" { \"appid\" ").unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Integrity);
    assert_eq!(
        parse_pics_buffer(1, APPINFO_588430.as_bytes())
            .unwrap_err()
            .kind,
        wtm_model::ErrorKind::Integrity,
        "the answer names another app"
    );
}

/// The account's PICS first, then the anonymous one; cancellation stops the chain.
#[tokio::test]
async fn pics_chain_falls_through_to_the_next_source() {
    use std::sync::Arc;
    struct Src(Result<AppInfo, CoreError>);
    #[async_trait]
    impl PicsSource for Src {
        async fn app_info(
            &self,
            _appid: u32,
            _account: Option<&SteamAccountRef>,
        ) -> Result<AppInfo, CoreError> {
            self.0.clone()
        }
    }
    let refused = Arc::new(Src(Err(CoreError::needs_user_action("re-scan"))));
    let anon = Arc::new(Src(Ok(info_588430())));
    let chain = PicsChain::new(vec![refused.clone(), anon]);
    assert_eq!(chain.app_info(588_430, None).await.unwrap().appid, 588_430);
    let chain = PicsChain::new(vec![Arc::new(Src(Err(CoreError::cancelled()))), refused]);
    assert!(chain.app_info(1, None).await.unwrap_err().is_cancellation());
    let chain = PicsChain::new(vec![]);
    assert_eq!(
        chain.app_info(1, None).await.unwrap_err().kind,
        wtm_model::ErrorKind::Unsupported
    );
}

#[test]
fn pics_summary_keeps_builds_platforms_cloud_and_the_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let i = info_588430();
    let s = PicsSummary::of(&i, 42);
    assert_eq!(s.buildid(None), Some(20_123_456));
    assert_eq!(s.buildid(Some("Beta")), Some(20_200_000));
    assert!(s.cloud && s.auto_cloud);
    assert_eq!(s.oslist, vec![Platform::Windows]);
    assert_eq!(
        s.windows_exe.as_deref(),
        i.launch_for(Platform::Windows)
            .first()
            .map(|l| l.executable.as_str())
    );
    s.write(tmp.path()).unwrap();
    assert_eq!(PicsSummary::read(tmp.path(), 588_430), Some(s));
    assert_eq!(PicsSummary::read(tmp.path(), 1), None);
    std::fs::write(PicsSummary::path(tmp.path(), 588_430), "{").unwrap();
    assert_eq!(PicsSummary::read(tmp.path(), 588_430), None);
}

#[test]
fn pics_summary_schema_2_keeps_the_launch_entries_and_the_depot_platforms() {
    let tmp = tempfile::tempdir().unwrap();
    let s = PicsSummary::of(&info_588430(), 42);
    assert_eq!(s.schema, PicsSummary::SCHEMA);
    assert!(s.is_current());
    let launch = s.launch_entries();
    assert_eq!(launch.len(), 2, "both Windows entries, default first");
    assert_eq!(launch[0].kind.as_deref(), Some("default"));
    assert_eq!(launch[0].markers(), ["FalloutShelter.exe"]);
    assert_eq!(launch[1].description.as_deref(), Some("Windowed"));
    assert_eq!(
        launch[1].markers(),
        ["FalloutShelter.exe", "-screen-fullscreen 0"]
    );
    assert!(!launch[0].is_url());
    // The game's own depots only: no DLC (588435), no shared install (228983).
    let ids: Vec<u32> = s.depots.iter().map(|d| d.depot).collect();
    assert_eq!(ids, [588_431, 588_432, 588_433, 588_434, 588_436, 588_437]);
    assert_eq!(
        s.mac_build_runs(),
        Some(true),
        "588434 is a macOS depot of any arch"
    );
    s.write(tmp.path()).unwrap();
    assert_eq!(PicsSummary::read(tmp.path(), 588_430), Some(s.clone()));

    // A schema-1 file (before M4) still reads, for its builds; its launch facts are a miss.
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(PicsSummary::path(tmp.path(), 588_430)).unwrap())
            .unwrap();
    let o = v.as_object_mut().unwrap();
    o.remove("schema");
    o.remove("launch");
    o.remove("depots");
    std::fs::write(
        PicsSummary::path(tmp.path(), 588_430),
        serde_json::to_vec(&v).unwrap(),
    )
    .unwrap();
    let old = PicsSummary::read(tmp.path(), 588_430).expect("a schema-1 file reads");
    assert_eq!(old.schema, 0);
    assert!(!old.is_current());
    assert_eq!(old.buildid(None), Some(20_123_456));
    assert!(old.launch_entries().is_empty());
    assert_eq!(old.mac_build_runs(), None);
}

#[test]
fn pics_summary_keeps_a_url_launch_entry_as_a_marker_never_a_file() {
    let text = r#""appinfo" { "appid" "1238810" "common" { "name" "EA title" "oslist" "windows" }
        "config" { "installdir" "EA" "launch" { "0" { "executable" "link2ea://launchgame/1238810?platform=steam&theme=bfv" "type" "default" } } } }"#;
    let info = AppInfo::from_vdf(1_238_810, &parse_text(text).unwrap()).unwrap();
    let s = PicsSummary::of(&info, 1);
    let e = &s.launch_entries()[0];
    assert!(e.is_url());
    assert!(e.markers()[0].starts_with("link2ea://"));
}

#[tokio::test]
async fn pics_batches_answer_per_app_and_fall_through_per_app() {
    struct Only(Vec<u32>, std::sync::Mutex<Vec<Vec<u32>>>);
    #[async_trait]
    impl PicsSource for Only {
        async fn app_info(
            &self,
            appid: u32,
            _: Option<&SteamAccountRef>,
        ) -> Result<AppInfo, CoreError> {
            if self.0.contains(&appid) {
                let text = format!("\"appinfo\" {{ \"appid\" \"{appid}\" }}");
                AppInfo::from_vdf(appid, &parse_text(&text).unwrap())
            } else {
                Err(CoreError::not_found(format!("no {appid}")))
            }
        }
        async fn app_infos(
            &self,
            appids: &[u32],
            account: Option<&SteamAccountRef>,
        ) -> Vec<(u32, Result<AppInfo, CoreError>)> {
            self.1.lock().unwrap().push(appids.to_vec());
            let mut out = Vec::new();
            for a in appids {
                out.push((*a, self.app_info(*a, account).await));
            }
            out
        }
    }
    let first = std::sync::Arc::new(Only(vec![1, 3], Default::default()));
    let second = std::sync::Arc::new(Only(vec![2], Default::default()));
    let chain = PicsChain::new(vec![first.clone(), second.clone()]);
    let got = chain.app_infos(&[1, 2, 3, 4], None).await;
    let ids: Vec<(u32, bool)> = got.iter().map(|(a, r)| (*a, r.is_ok())).collect();
    assert_eq!(
        ids,
        [(1, true), (2, true), (3, true), (4, false)],
        "in the asked order"
    );
    assert_eq!(*first.1.lock().unwrap(), [vec![1, 2, 3, 4]]);
    assert_eq!(
        *second.1.lock().unwrap(),
        [vec![2, 4]],
        "only what the first could not answer"
    );

    // The default `app_infos` asks `app_info` per app.
    struct Plain;
    #[async_trait]
    impl PicsSource for Plain {
        async fn app_info(
            &self,
            appid: u32,
            _: Option<&SteamAccountRef>,
        ) -> Result<AppInfo, CoreError> {
            let text = format!("\"appinfo\" {{ \"appid\" \"{appid}\" }}");
            AppInfo::from_vdf(appid, &parse_text(&text).unwrap())
        }
    }
    let got = Plain.app_infos(&[7, 8], None).await;
    assert!(got.iter().all(|(_, r)| r.is_ok()) && got.len() == 2);
}

/// `steam adopt` takes an acf title only when its installed depots are a Windows build (M4 WP-4.6
/// review): a Steam for Mac library's copy is skipped, shared content decides nothing.
#[test]
fn pics_windows_build_installed_reads_the_installed_depots_platforms() {
    let d = |depot: u32, os: &[Platform]| DepotPlatform {
        depot,
        oslist: os.to_vec(),
        osarch: None,
    };
    let depots = [
        d(1, &[Platform::Windows]),
        d(2, &[Platform::MacOs]),
        d(3, &[Platform::Linux]),
        d(4, &[]),
    ];
    assert_eq!(windows_build_installed(&depots, &[1, 4]), Some(true));
    assert_eq!(
        windows_build_installed(&depots, &[2, 4]),
        Some(false),
        "a Mac build"
    );
    assert_eq!(
        windows_build_installed(&depots, &[3]),
        Some(false),
        "a Linux build"
    );
    assert_eq!(windows_build_installed(&depots, &[2, 1]), Some(true));
    assert_eq!(
        windows_build_installed(&depots, &[4]),
        None,
        "shared content only"
    );
    assert_eq!(
        windows_build_installed(&depots, &[9]),
        None,
        "unknown to PICS"
    );
    assert_eq!(windows_build_installed(&[], &[1]), None);
}
