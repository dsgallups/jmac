//! The Windows program, its DOS path, and the launch model (ARCHITECTURE §7.4, §9.4, §11.2).
//!
//! Game prefixes have no `z:` (`DrivePolicy::Scoped`), so a game starts by DOS path on the drive
//! that maps its install root (`D:\Game.exe`); the Steam prefix maps one letter per library
//! folder (`S:\SteamLibrary\steamapps\common\…`, then `T:\…`, §9.6); an `Open` prefix falls back to
//! `Z:\<absolute path>`. The most specific drive wins (`S:` over `Z:`).
//!
//! A game prefix that has no drive for the install root gets `d:` mapped to it
//! (`PrefixOp::Drive`). The Steam prefix is shared, so it never gets a per-launch drive: a game
//! outside every library folder of a Scoped Steam prefix is `Error::NotOnADrive`.
//!
//! `steam.launch = applaunch` (§12.2 step 10, recipe fallback for launcher-heavy titles) starts
//! `steam.exe -applaunch <appid> <args>` through the client's alias (`STEAM_EXE_DOS`, §9.6)
//! instead of the game: the client launches the game with
//! its own launch config, so the entry's arguments are the client's and only the switch and the
//! configured arguments are passed on. That process is a short-lived hand-off to the running
//! client, so it starts `Plain` (no game identity; §12.2 step 10 "Game Mode identity is lost").

use crate::Error;
use crate::route::is_steam_prefix;
use wtm_model::{
    DosPath, DriveLetter, DriveMap, DrivePolicy, EffectiveConfig, ExportLaunch, GameView,
    InstalledPrefix, LaunchModel, PlanInputs, PrefixOp, Program, RelPath, RendererChoice,
    STEAM_EXE_DOS, SessionKind, SteamLaunch, SteamNeeds, UnixPath, WineTool,
};

/// The DOS path the client starts as: the alias, whose link the composer makes (§9.6).
fn client_exe() -> Result<DosPath, Error> {
    DosPath::new(STEAM_EXE_DOS).map_err(|_| Error::Unsupported("steam.exe".into()))
}

/// `target` relative to `base` on drive `letter`, if `base` is an ancestor of `target`.
fn on_drive(letter: DriveLetter, base: &UnixPath, target: &UnixPath) -> Option<DosPath> {
    let rel = target.as_path().strip_prefix(base.as_path()).ok()?;
    let rel = rel.to_str()?;
    if rel.is_empty() {
        return DosPath::new(format!("{}:\\", letter.as_char())).ok();
    }
    Some(DosPath::on_drive(letter, &RelPath::new(rel).ok()?))
}

/// Every drive of the prefix that maps a host directory: its scoped letters (or `z:` → `/` in an
/// `Open` prefix) and, in the Steam prefix, one letter per library folder.
fn drives(inputs: &PlanInputs, prefix: &InstalledPrefix) -> Vec<DriveMap> {
    let mut out: Vec<DriveMap> = Vec::new();
    if crate::route::is_steam_prefix(&prefix.meta.role)
        && let Some(steam) = &inputs.steam
    {
        out.extend(steam.library_drives.iter().cloned());
    }
    match &prefix.meta.drives {
        DrivePolicy::Scoped { map } => out.extend(map.iter().cloned()),
        DrivePolicy::Open => {
            if let Ok(root) = UnixPath::new("/") {
                out.push(DriveMap {
                    letter: DriveLetter::Z,
                    target: root,
                });
            }
        }
    }
    out
}

/// The entry exe after the recipe's `replace_exe` (`Launcher.exe` → `Game.exe`, case-insensitive).
fn entry_exe(entry: &RelPath, config: &EffectiveConfig) -> RelPath {
    let name = entry.file_name();
    let Some(to) = config
        .launch
        .value
        .replace_exe
        .iter()
        .find(|(from, _)| from.eq_ignore_ascii_case(name))
        .map(|(_, to)| to)
    else {
        return entry.clone();
    };
    let replaced = match entry.as_str().rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{to}"),
        None => to.clone(),
    };
    RelPath::new(replaced).unwrap_or_else(|_| entry.clone())
}

/// The program of a game launch, plus the drive op its DOS path needs (when the prefix does not
/// map the install root yet: `d:` → the install root, §9.4). `steam`: the Steam needs of a launch
/// into the Steam prefix (`-applaunch` replaces the program).
pub(crate) fn game_program(
    inputs: &PlanInputs,
    prefix: &InstalledPrefix,
    game: &GameView,
    choice: Option<&RendererChoice>,
    steam: Option<&SteamNeeds>,
) -> Result<(Program, Vec<PrefixOp>), Error> {
    let install = game
        .install
        .as_ref()
        .ok_or_else(|| Error::GameNotInstalled(game.id.clone()))?;
    if let Some(s) = steam
        && s.launch == SteamLaunch::Applaunch
    {
        let exe = client_exe()?;
        let mut args = vec!["-applaunch".to_owned(), s.appid.to_string()];
        if let Some(c) = choice {
            args.extend(c.api_switch.iter().cloned());
        }
        args.extend(crate::args::launch_args(inputs)?);
        return Ok((
            Program {
                exe,
                args,
                cwd: None,
            },
            Vec::new(),
        ));
    }
    let exe_rel = entry_exe(&install.entry.exe, &inputs.config);
    let exe = install.root.join(&exe_rel);
    let maps = drives(inputs, prefix);
    let best = maps
        .iter()
        .filter(|d| exe.starts_with(&d.target))
        .max_by_key(|d| d.target.as_str().len());
    let mut ops = Vec::new();
    let dos = match best {
        Some(d) => on_drive(d.letter, &d.target, &exe),
        // The shared Steam prefix never gets a per-launch drive.
        None if is_steam_prefix(&prefix.meta.role) => {
            return Err(Error::NotOnADrive {
                prefix: prefix.meta.id.clone(),
                exe,
            });
        }
        None => {
            // A scoped prefix without a drive for this game: map `d:` to the install root.
            ops.push(PrefixOp::Drive {
                letter: DriveLetter::D,
                target: Some(install.root.clone()),
            });
            Some(DosPath::on_drive(DriveLetter::D, &exe_rel))
        }
    };
    let exe_dos = dos.ok_or_else(|| Error::GameNotInstalled(game.id.clone()))?;
    let mut args = install.entry.args.clone();
    if let Some(c) = choice {
        args.extend(c.api_switch.iter().cloned());
    }
    args.extend(crate::args::launch_args(inputs)?);
    let cwd = match &install.entry.cwd {
        Some(c) => Some(install.root.join(c)),
        None => exe.parent(),
    };
    Ok((
        Program {
            exe: exe_dos,
            args,
            cwd,
        },
        ops,
    ))
}

/// The program of a tool run (`wineboot -u` → `C:\windows\system32\wineboot.exe -u`).
pub(crate) fn tool_program(tool: &WineTool) -> Result<Program, Error> {
    if matches!(tool, WineTool::Winetricks(_)) {
        return Err(Error::Unsupported(
            "winetricks (a shell script run through WineExec)".into(),
        ));
    }
    let argv = tool.argv();
    let Some((first, rest)) = argv.split_first() else {
        return Err(Error::Unsupported(tool.label()));
    };
    let exe = match DosPath::new(first.clone()) {
        Ok(p) => p,
        Err(_) => DosPath::new(format!("C:\\windows\\system32\\{first}.exe"))
            .map_err(|_| Error::Unsupported(tool.label()))?,
    };
    Ok(Program {
        exe,
        args: rest.to_vec(),
        cwd: None,
    })
}

/// The Steam client's program (§9.6, §12.2): `steam.exe` with the configured arguments (their
/// placeholders filled, `args.rs`).
pub(crate) fn steam_client_program(inputs: &PlanInputs) -> Result<Program, Error> {
    Ok(Program {
        exe: client_exe()?,
        args: crate::args::launch_args(inputs)?,
        cwd: None,
    })
}

/// How the process starts (§7.4, §11.2, §15): library games and the Steam client through their
/// shim (`DirectShim`), exports through their bundle, tools and canaries plainly. Without an
/// ensured shim (a plan preview, a test) a launch is `Plain`, and so is the `-applaunch` hand-off
/// to the client (`steam`: the launch's Steam needs).
pub(crate) fn launch_model(inputs: &PlanInputs, steam: Option<&SteamNeeds>) -> LaunchModel {
    if steam.is_some_and(|s| s.launch == SteamLaunch::Applaunch) {
        return LaunchModel::Plain;
    }
    let bundle = inputs.shim.as_ref().map(|s| s.bundle.clone());
    match (&inputs.kind, bundle) {
        (SessionKind::Game | SessionKind::SteamClient, Some(bundle)) => {
            LaunchModel::DirectShim { bundle }
        }
        (SessionKind::Export(_), Some(bundle)) => match inputs.config.export_launch.value {
            ExportLaunch::Exec => LaunchModel::LaunchServicesStub { bundle },
            ExportLaunch::Spawn => LaunchModel::SpawnEmbedded { bundle },
        },
        _ => LaunchModel::Plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> UnixPath {
        UnixPath::new(s).unwrap()
    }

    #[test]
    fn dos_paths_on_drives() {
        let d = on_drive(
            DriveLetter::S,
            &p("/d/steam/library"),
            &p("/d/steam/library/SteamLibrary/steamapps/common/Fallout Shelter/FalloutShelter.exe"),
        )
        .unwrap();
        assert_eq!(
            d.as_str(),
            "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\FalloutShelter.exe"
        );
        assert_eq!(
            on_drive(DriveLetter::Z, &p("/"), &p("/a/b.exe"))
                .unwrap()
                .as_str(),
            "Z:\\a\\b.exe"
        );
        assert!(on_drive(DriveLetter::D, &p("/x"), &p("/y/b.exe")).is_none());
    }

    #[test]
    fn tools_run_from_system32() {
        let p = tool_program(&WineTool::Wineboot(wtm_model::WinebootMode::Update)).unwrap();
        assert_eq!(p.exe.as_str(), "C:\\windows\\system32\\wineboot.exe");
        assert_eq!(p.args, ["-u"]);
        let p = tool_program(&WineTool::Exe {
            program: DosPath::new("D:\\setup.exe").unwrap(),
            args: vec!["/S".into()],
        })
        .unwrap();
        assert_eq!(p.exe.as_str(), "D:\\setup.exe");
        assert!(tool_program(&WineTool::Winetricks(vec!["corefonts".into()])).is_err());
    }

    #[test]
    fn replace_exe_is_case_insensitive() {
        let mut c = EffectiveConfig::builtin_defaults();
        c.launch
            .value
            .replace_exe
            .insert("launcher.exe".into(), "Game.exe".into());
        let r = entry_exe(&RelPath::new("bin/Launcher.EXE").unwrap(), &c);
        assert_eq!(r.as_str(), "bin/Game.exe");
        let r = entry_exe(&RelPath::new("Other.exe").unwrap(), &c);
        assert_eq!(r.as_str(), "Other.exe");
    }
}
