//! Markers read from file names alone, so they work on an installed tree and on a depot file
//! list before download (ARCHITECTURE §10.1): engine side files, Steamworks, anti-cheat,
//! third-party launchers, redistributables and DLSS.

use crate::files::{FileEntry, FileIndex, file_name, glob_match};
use crate::vdf;
use std::collections::BTreeSet;
use wtm_model::catalog::{LauncherEntry, RedistEntry};

/// Anti-cheat kinds and the file or directory names that betray them (case-insensitive, matched
/// on the last path component). Whether a kind is kernel-level or Wine-enabled comes from the
/// anti-cheat side-car or the recipe (§14), not from here.
pub const ANTICHEAT_MARKERS: &[(&str, &[&str], &[&str])] = &[
    // (kind, file names, directory names)
    (
        "eac",
        &[
            "easyanticheat_x64.dll",
            "easyanticheat_x86.dll",
            "easyanticheat.sys",
            "easyanticheat_eos.sys",
            "easyanticheat_setup.exe",
            "easyanticheat_eos_setup.exe",
            "start_protected_game.exe",
        ],
        &["easyanticheat"],
    ),
    (
        "battleye",
        &[
            "beservice.exe",
            "beservice_x64.exe",
            "beclient.dll",
            "beclient_x64.dll",
            "bedaisy.sys",
        ],
        &["battleye"],
    ),
    ("punkbuster", &["pnkbstra.exe", "pnkbstrb.exe"], &[]),
    (
        "gameguard",
        &["gamemon.des", "gamemon64.des"],
        &["gameguard"],
    ),
    ("xigncode", &["x3.xem", "xhunter1.sys"], &["xigncode"]),
    ("vanguard", &["vgk.sys", "vgc.exe"], &[]),
    (
        "ace",
        &["sguard64.exe", "ace-base64.sys"],
        &["anticheatexpert"],
    ),
    ("equ8", &["equ8_conf.json"], &["equ8"]),
    ("mhyprot", &["mhyprot2.sys", "mhyprot3.sys"], &[]),
];

/// The anti-cheat kinds whose markers appear, in table order.
pub fn anticheat(ix: &FileIndex) -> Vec<String> {
    ANTICHEAT_MARKERS
        .iter()
        .filter(|(_, files, dirs)| {
            ix.entries().iter().any(|e| {
                let n = file_name(&e.lower);
                if e.is_dir {
                    dirs.contains(&n)
                } else {
                    files.contains(&n)
                }
            })
        })
        .map(|(kind, _, _)| (*kind).to_owned())
        .collect()
}

/// `steam_api.dll` / `steam_api64.dll` anywhere in the tree (UE puts it under
/// `Engine/Binaries/ThirdParty/Steamworks/…`).
pub fn steam_api(ix: &FileIndex) -> Option<&FileEntry> {
    ix.files()
        .find(|e| matches!(file_name(&e.lower), "steam_api.dll" | "steam_api64.dll"))
}

/// `nvngx_dlss.dll` anywhere.
pub fn dlss(ix: &FileIndex) -> bool {
    ix.find_file_named("nvngx_dlss.dll").is_some()
}

/// The D3D12 Agility SDK beside the game (`D3D12/D3D12Core.dll`).
pub fn d3d12_agility(ix: &FileIndex) -> bool {
    ix.files()
        .any(|e| e.lower == "d3d12/d3d12core.dll" || e.lower.ends_with("/d3d12/d3d12core.dll"))
}

/// The first launcher (catalog order) whose file markers match (`files`: anchored patterns;
/// `file_names`: a file name at any depth), or whose PICS markers appear in `pics`
/// (case-insensitive substring), unless one of its negative markers (`not_if_pics_args`) appears
/// in `pics` (M4 contracts A13: a Ubisoft Connect Services title needs only an account).
pub fn launcher<'a>(
    ix: &FileIndex,
    pics: &[String],
    launchers: &'a [LauncherEntry],
) -> Option<&'a LauncherEntry> {
    let pics: Vec<String> = pics.iter().map(|p| p.to_lowercase()).collect();
    let in_pics = |k: &String| {
        let k = k.to_lowercase();
        !k.is_empty() && pics.iter().any(|p| p.contains(&k))
    };
    launchers.iter().find(|l| {
        !l.not_if_pics_args.iter().any(in_pics)
            && (l.files.iter().any(|pat| ix.matching(pat).next().is_some())
                || l.file_names.iter().any(|pat| named_anywhere(ix, pat))
                || l.pics_keys.iter().any(in_pics))
    })
}

/// A file whose last component matches `pattern` (case-insensitive, `*` wildcards), at any
/// depth. A pattern with a separator, or an empty one, matches nothing.
fn named_anywhere(ix: &FileIndex, pattern: &str) -> bool {
    let pattern = pattern.to_lowercase();
    !pattern.is_empty()
        && !pattern.contains(['/', '\\'])
        && ix
            .files()
            .any(|e| glob_match(&pattern, file_name(&e.lower)))
}

/// The launcher whose `installers` name the installer file `name` (case-insensitive, `*`).
fn launcher_installer<'a>(name: &str, launchers: &'a [LauncherEntry]) -> Option<&'a LauncherEntry> {
    let name = name.to_lowercase();
    launchers.iter().find(|l| {
        l.installers.iter().any(|pat| {
            let pat = pat.to_lowercase();
            !pat.is_empty() && glob_match(&pat, &name)
        })
    })
}

/// Unreal's shipping executables (`<Project>/Binaries/Win64/<Project>-Win64-Shipping.exe`).
pub fn unreal_shipping(ix: &FileIndex) -> Vec<&FileEntry> {
    ix.files()
        .filter(|e| {
            let n = file_name(&e.lower);
            n.ends_with(".exe")
                && ["-win64-shipping", "-win32-shipping", "-wingdk-shipping"]
                    .iter()
                    .any(|s| n.contains(s))
        })
        .collect()
}

/// The engine as file names show it; Unreal's major version needs the executable's bytes
/// (`scan`), so here it is `unreal`. `entry_stem` is the entry executable's name without
/// `.exe`, when known.
pub fn engine_from_files(ix: &FileIndex, entry_stem: Option<&str>) -> Option<&'static str> {
    let has_file = |name: &str| ix.find_file_named(name).is_some();
    if has_file("unityplayer.dll")
        || ix.files().any(|e| {
            let mut parts = e.lower.rsplitn(2, '/');
            let leaf = parts.next().unwrap_or("");
            let parent = parts.next().map(file_name).unwrap_or("");
            parent.ends_with("_data")
                && matches!(leaf, "globalgamemanagers" | "data.unity3d" | "maindata")
        })
    {
        return Some("unity");
    }
    if !unreal_shipping(ix).is_empty() || ix.dirs().any(|e| e.lower == "engine/binaries") {
        return Some("unreal");
    }
    if ix
        .files()
        .any(|e| e.lower.ends_with("game/bin/win64/engine2.dll"))
    {
        return Some("source2");
    }
    if ix
        .files()
        .any(|e| e.lower == "bin/engine.dll" || e.lower.ends_with("/bin/engine.dll"))
        && (has_file("gameinfo.txt") || has_file("hl2.exe"))
    {
        return Some("source");
    }
    let godot_pck = |e: &FileEntry| {
        !e.is_dir
            && !e.lower.contains('/')
            && e.lower.ends_with(".pck")
            && entry_stem.is_none_or(|s| e.lower == format!("{}.pck", s.to_lowercase()))
    };
    if ix.files().any(godot_pck) {
        return Some("godot");
    }
    None
}

/// The redistributables the game expects (§12.2 step 6): installers under `_CommonRedist/`, and
/// the processes `installscript.vdf` runs. Each known one becomes its `catalog/redists.toml` id;
/// a third-party launcher's own installer (`launchers.toml` `installers`) becomes
/// `launcher:<id>` (M4 contracts A13); others are kept as
/// `unknown:<path under _CommonRedist, or file name>`. Sorted, deduplicated.
pub fn redists(
    ix: &FileIndex,
    vdfs: &[String],
    catalog: &[RedistEntry],
    launchers: &[LauncherEntry],
) -> Vec<String> {
    let mut out = BTreeSet::new();
    let by_common = |rel: &str| {
        catalog.iter().find(|r| {
            r.common_redist
                .iter()
                .any(|p| glob_match(&p.replace('\\', "/").to_lowercase(), rel))
        })
    };
    let by_script = |name: &str| {
        catalog
            .iter()
            .find(|r| r.installscript.iter().any(|n| n.eq_ignore_ascii_case(name)))
    };
    for e in ix.files() {
        let Some(rel) = under_common_redist(&e.lower) else {
            continue;
        };
        if let Some(r) = by_common(rel) {
            out.insert(r.id.clone());
        } else if let Some(l) = launcher_installer(file_name(rel), launchers) {
            out.insert(format!("{LAUNCHER_PREFIX}{}", l.id));
        } else if rel.ends_with(".exe") || rel.ends_with(".msi") {
            let original = &e.path[e.path.len() - rel.len()..];
            out.insert(format!("unknown:{original}"));
        }
    }
    for text in vdfs {
        for process in vdf::process_paths(text) {
            let lower = process.to_lowercase();
            let name = file_name(&process);
            let known = under_common_redist(&lower)
                .and_then(by_common)
                .or_else(|| by_script(name));
            let launcher = known
                .is_none()
                .then(|| launcher_installer(name, launchers))
                .flatten();
            match (known, launcher) {
                (Some(r), _) => {
                    out.insert(r.id.clone());
                }
                (None, Some(l)) => {
                    out.insert(format!("{LAUNCHER_PREFIX}{}", l.id));
                }
                (None, None) => {
                    // An installer also seen under _CommonRedist is already listed by path.
                    let listed = under_common_redist(&lower).is_some_and(|rel| {
                        out.iter()
                            .any(|o| o.to_lowercase() == format!("unknown:{rel}"))
                    });
                    if !listed {
                        out.insert(format!("unknown:{name}"));
                    }
                }
            }
        }
    }
    out.into_iter().collect()
}

/// How [`redists`] names a third-party launcher's installer: `launcher:<launchers.toml id>`.
pub const LAUNCHER_PREFIX: &str = "launcher:";

/// The part of a lowercased path after its `_commonredist/` component.
fn under_common_redist(lower: &str) -> Option<&str> {
    if let Some(rest) = lower.strip_prefix("_commonredist/") {
        return Some(rest);
    }
    lower
        .find("/_commonredist/")
        .map(|i| &lower[i + "/_commonredist/".len()..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::Millis;

    fn redist(id: &str, common: &[&str], script: &[&str]) -> RedistEntry {
        RedistEntry {
            id: id.into(),
            name: id.into(),
            common_redist: common.iter().map(|s| (*s).into()).collect(),
            installscript: script.iter().map(|s| (*s).into()).collect(),
            args: vec![],
            done_if: vec![],
            deadline: Millis(1000),
            allow: true,
            winetricks: None,
        }
    }

    fn launcher_entry(id: &str, files: &[&str], pics: &[&str]) -> LauncherEntry {
        LauncherEntry {
            id: id.into(),
            name: id.into(),
            files: files.iter().map(|s| (*s).into()).collect(),
            file_names: vec![],
            pics_keys: pics.iter().map(|s| (*s).into()).collect(),
            not_if_pics_args: vec![],
            installers: vec![],
            badge: String::new(),
            explanation: String::new(),
        }
    }

    #[test]
    fn engines_from_side_files() {
        let e = |files: &[&str], stem| engine_from_files(&FileIndex::from_list(files), stem);
        assert_eq!(e(&["Game.exe", "UnityPlayer.dll"], None), Some("unity"));
        assert_eq!(
            e(&["Game.exe", "Game_Data/globalgamemanagers"], None),
            Some("unity")
        );
        assert_eq!(
            e(
                &["Game.exe", "Game/Binaries/Win64/Game-Win64-Shipping.exe"],
                None
            ),
            Some("unreal")
        );
        assert_eq!(e(&["hl2.exe", "bin/engine.dll"], None), Some("source"));
        assert_eq!(
            e(&["cs2.exe", "game/bin/win64/engine2.dll"], None),
            Some("source2")
        );
        assert_eq!(e(&["Game.exe", "Game.pck"], Some("Game")), Some("godot"));
        assert_eq!(e(&["Game.exe", "Other.pck"], Some("Game")), None);
        assert_eq!(e(&["Game.exe", "data.win"], None), None);
    }

    #[test]
    fn anticheat_kinds() {
        let ix = FileIndex::from_list([
            "Game.exe",
            "EasyAntiCheat/Settings.json",
            "BEService_x64.exe",
        ]);
        assert_eq!(anticheat(&ix), ["eac", "battleye"]);
        assert!(anticheat(&FileIndex::from_list(["Game.exe"])).is_empty());
    }

    #[test]
    fn steamworks_dlss_and_agility() {
        let ix = FileIndex::from_list([
            "Game.exe",
            "Engine/Binaries/ThirdParty/Steamworks/Steamv153/Win64/steam_api64.dll",
            "nvngx_dlss.dll",
            "D3D12/D3D12Core.dll",
        ]);
        assert!(steam_api(&ix).is_some());
        assert!(dlss(&ix));
        assert!(d3d12_agility(&ix));
        let none = FileIndex::from_list(["Game.exe"]);
        assert!(steam_api(&none).is_none() && !dlss(&none) && !d3d12_agility(&none));
    }

    #[test]
    fn launchers_by_file_or_pics_marker() {
        let cat = [
            launcher_entry("ea-app", &["__Installer/Touchup.exe"], &[]),
            launcher_entry("ubisoft-connect", &[], &["uplay://"]),
            launcher_entry("battle-net", &[], &[]),
        ];
        let ix = FileIndex::from_list(["Game.exe", "__Installer/Touchup.exe"]);
        assert_eq!(
            launcher(&ix, &[], &cat).map(|l| l.id.as_str()),
            Some("ea-app")
        );
        let plain = FileIndex::from_list(["Game.exe"]);
        assert_eq!(
            launcher(&plain, &["Launch UPLAY://launch/123".into()], &cat).map(|l| l.id.as_str()),
            Some("ubisoft-connect")
        );
        // Empty markers (the M0 seed) detect nothing.
        assert!(launcher(&plain, &["anything".into()], &cat).is_none());
    }

    #[test]
    fn launcher_file_names_match_at_any_depth() {
        let ea = LauncherEntry {
            file_names: vec!["EAappInstaller.exe".into(), "installerdata.*".into()],
            ..launcher_entry("ea-app", &[], &[])
        };
        let cat = [ea];
        for tree in [
            &[
                "Game.exe",
                "__Installer/Origin/redist/internal/EAappInstaller.exe",
            ][..],
            &["Game.exe", "eaappinstaller.EXE"][..],
            &["Game.exe", "__Installer/installerdata.xml"][..],
        ] {
            let ix = FileIndex::from_list(tree);
            assert_eq!(
                launcher(&ix, &[], &cat).map(|l| l.id.as_str()),
                Some("ea-app"),
                "{tree:?}"
            );
        }
        // A directory of that name, or a name that only starts the same, is not the marker.
        let ix = FileIndex::from_list([
            "Game.exe",
            "EAappInstaller.exe.bak",
            "x/EAappInstaller.exe/y",
        ]);
        assert!(launcher(&ix, &[], &cat).is_none());
        // A separator makes a file name pattern match nothing.
        let odd = [LauncherEntry {
            file_names: vec!["redist/EAappInstaller.exe".into(), String::new()],
            ..launcher_entry("ea-app", &[], &[])
        }];
        let ix = FileIndex::from_list(["redist/EAappInstaller.exe"]);
        assert!(launcher(&ix, &[], &odd).is_none());
    }

    #[test]
    fn negative_pics_markers_veto_a_launcher() {
        let ubi = LauncherEntry {
            file_names: vec!["upc_r2_loader64.dll".into()],
            not_if_pics_args: vec!["-upc_ucs_mode".into(), "-uplay_steam_mode".into()],
            ..launcher_entry("ubisoft-connect", &[], &["uplay://"])
        };
        let cat = [ubi];
        let ix = FileIndex::from_list(["Game.exe", "bin/upc_r2_loader64.dll"]);
        assert_eq!(
            launcher(&ix, &["Game.exe".into()], &cat).map(|l| l.id.as_str()),
            Some("ubisoft-connect")
        );
        // Ubisoft Connect Services titles keep the loader but run without the launcher.
        assert!(launcher(&ix, &["Game.exe -UPC_UCS_MODE".into()], &cat).is_none());
        assert!(launcher(&ix, &["uplay://x -uplay_steam_mode".into()], &cat).is_none());
    }

    #[test]
    fn launcher_installers_are_not_unknown_redists() {
        let cat = [redist(
            "vcrun2022-x64",
            &["vcredist/2022/VC_redist.x64.exe"],
            &[],
        )];
        let launchers = [LauncherEntry {
            installers: vec!["EAappInstaller.exe".into(), "Uplay*Installer.exe".into()],
            ..launcher_entry("ea-app", &[], &[])
        }];
        let ix = FileIndex::from_list([
            "Game.exe",
            "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
            "_CommonRedist/EA/EAappInstaller.exe",
            "_CommonRedist/Other/setup.exe",
        ]);
        let vdf = r#""InstallScript"
        {
            "Run Process"
            {
                "Ubi" { "process 1" "%INSTALLDIR%\\Support\\UplayInstaller.exe" }
            }
        }"#;
        assert_eq!(
            redists(&ix, &[vdf.to_owned()], &cat, &launchers),
            [
                "launcher:ea-app",
                "unknown:Other/setup.exe",
                "vcrun2022-x64"
            ]
        );
        // Without launcher data they stay unknown, as before.
        assert_eq!(
            redists(&ix, &[vdf.to_owned()], &cat, &[]),
            [
                "unknown:EA/EAappInstaller.exe",
                "unknown:Other/setup.exe",
                "unknown:UplayInstaller.exe",
                "vcrun2022-x64"
            ]
        );
    }

    #[test]
    fn redists_from_common_redist_and_installscript() {
        let cat = [
            redist(
                "vcrun2022-x64",
                &["vcredist/2022/VC_redist.x64.exe"],
                &["VC_redist.x64.exe"],
            ),
            redist("dotnet48", &[], &["ndp48-x86-x64-allos-enu.exe"]),
        ];
        let ix = FileIndex::from_list([
            "Game.exe",
            "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
            "_CommonRedist/DirectX/Jun2010/DXSETUP.exe",
            "_CommonRedist/DirectX/Jun2010/Apr2005_d3dx9_25_x64.cab",
        ]);
        let vdf = r#""InstallScript"
        {
            "Run Process"
            {
                "DirectX" { "process 1" "%INSTALLDIR%\\_CommonRedist\\DirectX\\Jun2010\\DXSETUP.exe" }
                ".NET" { "process 1" "%INSTALLDIR%\\redist\\ndp48-x86-x64-allos-enu.exe" }
                "Mystery" { "process 1" "%INSTALLDIR%\\redist\\oalinst.exe" }
            }
        }"#;
        assert_eq!(
            redists(&ix, &[vdf.to_owned()], &cat, &[]),
            [
                "dotnet48",
                "unknown:DirectX/Jun2010/DXSETUP.exe",
                "unknown:oalinst.exe",
                "vcrun2022-x64",
            ]
        );
        assert!(redists(&FileIndex::from_list(["Game.exe"]), &[], &cat, &[]).is_empty());
    }
}
