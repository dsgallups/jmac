//! `scan()`: the background scan of an installed build (ARCHITECTURE §10.1), and
//! `scan_manifest()`: the pre-download pass over a depot file list and the PICS launch config.

use crate::apis::api_of_dll;
use crate::files::{FileIndex, WalkLimits, file_name};
use crate::image::{Machine, PeInfo, parse_pe, parse_pe_links};
use crate::{PeError, ScanError, markers, read_pe_file};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wtm_model::catalog::{Catalog, LauncherEntry, RedistEntry};
use wtm_model::{ApiProfile, Bitness, BuildFingerprint, Digest, DrmKind, GfxApi};

/// The scanner's output version (`scans.scanner` in `0030_library.sql`). Bump it whenever the
/// same build would scan differently, so stored profiles from an older scanner are redone.
pub const SCAN_VERSION: u32 = 1;

/// The canonical text of a fingerprint (`scans.fingerprint_key`):
/// `b<buildid>:s<sha256>:p<TimeDateStamp>-<SizeOfImage>`, `-` for an unknown part.
pub fn fingerprint_key(f: &BuildFingerprint) -> String {
    let b = f
        .steam_buildid
        .map_or_else(|| "-".to_owned(), |b| b.to_string());
    let s = f.exe_sha256.map_or_else(|| "-".to_owned(), |d| d.to_hex());
    let p = f.pe_stamp.map_or_else(
        || "-".to_owned(),
        |p| format!("{:08x}-{:08x}", p.time_date_stamp, p.size_of_image),
    );
    format!("b{b}:s{s}:p{p}")
}

/// The catalog data the scan reads: launcher markers and known redistributables.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScanCatalog<'a> {
    pub launchers: &'a [LauncherEntry],
    pub redists: &'a [RedistEntry],
}

impl<'a> ScanCatalog<'a> {
    pub fn new(c: &'a Catalog) -> ScanCatalog<'a> {
        ScanCatalog {
            launchers: &c.launchers.launchers,
            redists: &c.redists.redists,
        }
    }
}

/// Bounds of one scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanOptions {
    pub walk: WalkLimits,
    /// PEs beside the entry read for their import tables.
    pub max_beside: usize,
    /// `installscript.vdf` files read.
    pub max_vdfs: usize,
}

impl Default for ScanOptions {
    fn default() -> ScanOptions {
        ScanOptions {
            walk: WalkLimits::default(),
            max_beside: 256,
            max_vdfs: 16,
        }
    }
}

/// One PE the scan read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedPe {
    /// Relative to the install root.
    pub path: String,
    pub machine: Machine,
    /// The APIs this image contributed.
    pub apis: BTreeSet<GfxApi>,
    pub dotnet: bool,
}

/// Everything a scan learned. `profile` is what the planner reads; the rest is for `explain`,
/// diagnostics and the library (`GameBuild::arches`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameScan {
    pub profile: ApiProfile,
    /// `exe_sha256` and `pe_stamp` of the entry; `steam_buildid` is the caller's to fill.
    pub fingerprint: BuildFingerprint,
    /// The entry executable's facts.
    pub entry: PeInfo,
    /// Unreal's shipping executable, when the entry is its bootstrap (relative path).
    pub engine_exe: Option<String>,
    /// Every PE read, the entry first.
    pub pes: Vec<ScannedPe>,
    /// PEs beside the entry that could not be read, with the reason.
    pub skipped: Vec<(String, String)>,
    /// The directory walk hit a limit.
    pub truncated: bool,
}

impl GameScan {
    pub fn machine(&self) -> Machine {
        self.entry.machine
    }
}

fn apis_of<'a>(dlls: impl Iterator<Item = &'a str>) -> BTreeSet<GfxApi> {
    dlls.filter_map(api_of_dll).collect()
}

/// The APIs one deeply parsed image names (imports, delay imports, data strings), with D3D ≤ 7
/// added when ddraw comes with Direct3D interface GUIDs.
fn deep_apis(info: &PeInfo) -> BTreeSet<GfxApi> {
    let mut apis = apis_of(info.all_dlls());
    if apis.contains(&GfxApi::Ddraw) && info.d3d7_iids {
        apis.insert(GfxApi::D3d7);
    }
    apis
}

fn rel_join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// The PEs "beside" the entry whose tables count are its DLLs: another `.exe` in the folder is
/// another program (a crash handler, a launcher, a setup tool), not part of the game's process,
/// so its imports say nothing about the entry's APIs.
fn is_dll_name(n: &str) -> bool {
    n.to_ascii_lowercase().ends_with(".dll")
}

/// Scans an installed build: `entry` is the executable relative to `root` (`/` separators).
/// Blocking file I/O; the core runs it in `spawn_blocking`.
pub fn scan(
    root: &Path,
    entry: &str,
    catalog: &ScanCatalog<'_>,
    opts: &ScanOptions,
) -> Result<GameScan, ScanError> {
    let entry = entry.trim_start_matches('/');
    let entry_path = root.join(entry);
    let bytes = read_pe_file(&entry_path).map_err(|e| ScanError::entry(&entry_path, e))?;
    let info = parse_pe(&bytes).map_err(|e| ScanError::entry(&entry_path, e))?;
    let sha = Digest(Sha256::digest(&bytes).into());
    let entry_tail_gdpc = bytes.len() >= 4 && &bytes[bytes.len() - 4..] == b"GDPC";
    drop(bytes);

    let ix = FileIndex::walk(root, opts.walk).map_err(|source| ScanError::Io {
        path: root.to_path_buf(),
        source,
    })?;

    let mut apis = deep_apis(&info);
    let mut pes = vec![ScannedPe {
        path: entry.to_owned(),
        machine: info.machine,
        apis: apis.clone(),
        dotnet: info.dotnet,
    }];
    let mut skipped = Vec::new();

    // Import tables of every DLL beside the entry.
    let entry_dir = entry.rsplit_once('/').map_or("", |(d, _)| d);
    let entry_name = file_name(entry);
    let mut beside: Vec<PathBuf> = std::fs::read_dir(entry_path.parent().unwrap_or(root))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| is_dll_name(n) && n != entry_name)
                })
                .collect()
        })
        .unwrap_or_default();
    beside.sort();
    for p in beside.into_iter().take(opts.max_beside) {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        let rel = rel_join(entry_dir, &name);
        match read_pe_file(&p).and_then(|b| parse_pe_links(&b)) {
            Ok(pe) => {
                let contributed = apis_of(pe.linked_dlls());
                apis.extend(contributed.iter().copied());
                pes.push(ScannedPe {
                    path: rel,
                    machine: pe.machine,
                    apis: contributed,
                    dotnet: pe.dotnet,
                });
            }
            Err(e) => skipped.push((rel, e.to_string())),
        }
    }

    // Engine. Unreal's version and its real imports live in the shipping executable.
    let stem = entry_name
        .rsplit_once('.')
        .map_or(entry_name, |(s, _)| s)
        .to_owned();
    let mut engine = markers::engine_from_files(&ix, Some(&stem)).map(str::to_owned);
    let mut engine_exe = None;
    let mut engine_bind = false;
    if engine.as_deref() == Some("unreal") {
        let shipping = markers::unreal_shipping(&ix);
        let pick = shipping
            .iter()
            .find(|e| e.lower.contains("-win64-") && info.machine == Machine::X64)
            .or_else(|| shipping.first())
            .map(|e| e.path.clone());
        let ship_info = match &pick {
            Some(rel) if rel.as_str() != entry => {
                let p = root.join(rel);
                match read_pe_file(&p).and_then(|b| parse_pe(&b)) {
                    Ok(si) => {
                        let contributed = deep_apis(&si);
                        apis.extend(contributed.iter().copied());
                        pes.push(ScannedPe {
                            path: rel.clone(),
                            machine: si.machine,
                            apis: contributed,
                            dotnet: si.dotnet,
                        });
                        engine_exe = Some(rel.clone());
                        Some(si)
                    }
                    Err(e) => {
                        skipped.push((rel.clone(), e.to_string()));
                        None
                    }
                }
            }
            _ => None,
        };
        let si = ship_info.as_ref().unwrap_or(&info);
        engine_bind = ship_info.as_ref().is_some_and(PeInfo::has_bind_section);
        engine = Some(unreal_major(si).to_owned());
    } else if engine.is_none() && entry_tail_gdpc {
        engine = Some("godot".into());
    }

    if markers::d3d12_agility(&ix) {
        apis.insert(GfxApi::D3d12);
    }

    // DRM: a third-party launcher, then SteamStub (.bind), then Steamworks (steam_api).
    let launcher = markers::launcher(&ix, &[], catalog.launchers);
    let steamworks = markers::steam_api(&ix).is_some()
        || info
            .imports
            .iter()
            .chain(&info.delay_imports)
            .any(|d| matches!(d.as_str(), "steam_api.dll" | "steam_api64.dll"));
    let drm = match launcher {
        Some(l) => DrmKind::ThirdPartyLauncher(l.id.clone()),
        None if info.has_bind_section() || engine_bind => DrmKind::SteamStub,
        None if steamworks => DrmKind::Steamworks,
        None => DrmKind::None,
    };

    let vdfs: Vec<String> = ix
        .files()
        .filter(|e| file_name(&e.lower) == "installscript.vdf")
        .take(opts.max_vdfs)
        .filter_map(|e| {
            let p = root.join(&e.path);
            let len = std::fs::metadata(&p).ok()?.len();
            (len <= 1 << 20).then(|| std::fs::read(&p).ok())?
        })
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect();

    let profile = ApiProfile {
        apis,
        bitness: info.machine.bitness(),
        engine,
        drm: Some(drm),
        anticheat: markers::anticheat(&ix),
        launcher: launcher.map(|l| l.id.clone()),
        redists: markers::redists(&ix, &vdfs, catalog.redists, catalog.launchers),
        dlss: markers::dlss(&ix),
    };
    Ok(GameScan {
        profile,
        fingerprint: BuildFingerprint {
            steam_buildid: None,
            exe_sha256: Some(sha),
            pe_stamp: Some(info.stamp),
        },
        entry: info,
        engine_exe,
        pes,
        skipped,
        truncated: ix.truncated,
    })
}

/// `unreal5`, `unreal4` or `unreal` (version unknown: no engine profile applies).
fn unreal_major(si: &PeInfo) -> &'static str {
    if let Some(b) = &si.unreal_branch {
        if b.starts_with("++UE5") {
            return "unreal5";
        }
        if b.starts_with("++UE4") {
            return "unreal4";
        }
    }
    match si.file_version.map(|v| v[0]) {
        Some(5) => "unreal5",
        Some(4) => "unreal4",
        _ => "unreal",
    }
}

/// The PICS launch config, as far as the pre-download pass needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManifestLaunch {
    /// The launch entry's executable (relative, `\` or `/`).
    pub exe: Option<String>,
    /// PICS `config/osarch` (`64` → x64, `32` → x86).
    pub osarch: Option<Bitness>,
    /// PICS keys and launch-entry strings, matched against `launchers.toml` `pics_keys`.
    pub markers: Vec<String>,
}

/// The pre-download variant (§10.1): what a depot file list and the PICS launch config show
/// before anything is downloaded. Import tables and `.bind` need the bytes, so `apis` holds only
/// what side files show (the D3D12 Agility SDK), and with no launcher and no `steam_api` the DRM is
/// `Unknown` (SteamStub cannot be ruled out), never `None`.
pub fn scan_manifest(
    files: &FileIndex,
    launch: &ManifestLaunch,
    catalog: &ScanCatalog<'_>,
) -> ApiProfile {
    let exe = launch.exe.as_deref().map(|e| e.replace('\\', "/"));
    let stem = exe.as_deref().map(|e| {
        let n = file_name(e);
        n.rsplit_once('.').map_or(n, |(s, _)| s).to_owned()
    });
    let mut apis = BTreeSet::new();
    if markers::d3d12_agility(files) {
        apis.insert(GfxApi::D3d12);
    }
    let bitness = launch.osarch.or_else(|| {
        let names: Vec<String> = exe
            .iter()
            .cloned()
            .chain(
                markers::unreal_shipping(files)
                    .iter()
                    .map(|e| e.lower.clone()),
            )
            .map(|n| n.to_lowercase())
            .collect();
        if names
            .iter()
            .any(|n| n.contains("-win64-") || n.contains("/win64/"))
        {
            Some(Bitness::X64)
        } else if names
            .iter()
            .any(|n| n.contains("-win32-") || n.contains("/win32/"))
        {
            Some(Bitness::X86)
        } else {
            None
        }
    });
    let launcher = markers::launcher(files, &launch.markers, catalog.launchers);
    let drm = match launcher {
        Some(l) => DrmKind::ThirdPartyLauncher(l.id.clone()),
        None if markers::steam_api(files).is_some() => DrmKind::Steamworks,
        None => DrmKind::Unknown,
    };
    ApiProfile {
        apis,
        bitness,
        engine: markers::engine_from_files(files, stem.as_deref()).map(str::to_owned),
        drm: Some(drm),
        anticheat: markers::anticheat(files),
        launcher: launcher.map(|l| l.id.clone()),
        redists: markers::redists(files, &[], catalog.redists, catalog.launchers),
        dlss: markers::dlss(files),
    }
}

impl ScanError {
    fn entry(path: &Path, source: PeError) -> ScanError {
        ScanError::Entry {
            path: path.to_path_buf(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launcher(id: &str, pics: &[&str]) -> LauncherEntry {
        LauncherEntry {
            id: id.into(),
            name: id.into(),
            files: vec![],
            pics_keys: pics.iter().map(|s| (*s).into()).collect(),
            badge: String::new(),
            explanation: String::new(),
            file_names: vec![],
            not_if_pics_args: vec![],
            installers: vec![],
        }
    }

    #[test]
    fn fingerprint_keys() {
        assert_eq!(fingerprint_key(&BuildFingerprint::default()), "b-:s-:p-");
        let f = BuildFingerprint {
            steam_buildid: Some(42),
            exe_sha256: Some(Digest([0xab; 32])),
            pe_stamp: Some(wtm_model::PeStamp {
                time_date_stamp: 0x5f00_0001,
                size_of_image: 0x2000,
            }),
        };
        assert_eq!(
            fingerprint_key(&f),
            format!("b42:s{}:p5f000001-00002000", "ab".repeat(32))
        );
    }

    #[test]
    fn manifest_only_pass() {
        let files = FileIndex::from_list([
            "Game.exe",
            "Game/Binaries/Win64/Game-Win64-Shipping.exe",
            "Engine/Binaries/ThirdParty/Steamworks/Steamv153/Win64/steam_api64.dll",
            "EasyAntiCheat/Settings.json",
            "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
            "D3D12/D3D12Core.dll",
        ]);
        let p = scan_manifest(
            &files,
            &ManifestLaunch {
                exe: Some("Game.exe".into()),
                ..ManifestLaunch::default()
            },
            &ScanCatalog::default(),
        );
        assert_eq!(p.apis, [GfxApi::D3d12].into_iter().collect());
        assert_eq!(p.bitness, Some(Bitness::X64));
        assert_eq!(p.engine.as_deref(), Some("unreal"));
        assert_eq!(p.drm, Some(DrmKind::Steamworks));
        assert_eq!(p.anticheat, ["eac"]);
        assert_eq!(p.redists, ["unknown:vcredist/2022/VC_redist.x64.exe"]);
        assert!(!p.dlss);

        let bare = scan_manifest(
            &FileIndex::from_list(["Game.exe"]),
            &ManifestLaunch {
                exe: Some("Game.exe".into()),
                osarch: Some(Bitness::X86),
                markers: vec!["uplay://launch".into()],
            },
            &ScanCatalog {
                launchers: &[launcher("ubisoft-connect", &["uplay://"])],
                redists: &[],
            },
        );
        assert_eq!(bare.bitness, Some(Bitness::X86));
        assert_eq!(
            bare.drm,
            Some(DrmKind::ThirdPartyLauncher("ubisoft-connect".into()))
        );
        assert_eq!(bare.launcher.as_deref(), Some("ubisoft-connect"));

        let unknown = scan_manifest(
            &FileIndex::from_list(["Game.exe"]),
            &ManifestLaunch::default(),
            &ScanCatalog::default(),
        );
        assert_eq!(unknown.drm, Some(DrmKind::Unknown));
        assert_eq!(unknown.bitness, None);
    }
}
