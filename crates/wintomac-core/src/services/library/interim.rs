//! What the library service plans with until the owning work packages are wired into the core
//! (WP-4.1 tasks 8, 10 and 11 swap each one; `docs/design/interfaces/wtm-plan.md` "Library
//! service"):
//!
//! | Input | Here (M1, WP-1.3b) | Final |
//! |---|---|---|
//! | catalog | `wtm_catalog::compiled()` | the same (M6: the signed remote catalog) |
//! | installed artifacts | **projected**: every catalog runtime and renderer at its canonical store root (`artifacts/<kind>/<name>-<sha8>`, §5); user-fetched ones only when their directory exists; the newest D3DMetal import from its receipt | WP-1.1's receipts (installed) plus the same projection for installable ones |
//! | PE scan | a DLL-name sniff over every section of the exe and at least its first 64 MiB, streamed through a bounded window ([`scan_exe`], [`scan_end`]; imports **and** `.rdata` strings, §10.1), the PE header's machine and stamp, a `.bind` section, side files; for an exe that names no API, a Unity stub's default, or else for an Unreal bootstrap its shipping executable through `wtm_pe::scan` ([`unreal_engine_exe`]: its own project's, else the one project beside it; APIs, engine, DRM; whole in memory, at most [`MAX_ENGINE_EXE_BYTES`], read once per file state), or else the import tables of the DLLs in its folder and its `bin/` ([`sibling_dlls`]); a Godot 4 build's API from its launch's `--rendering-driver` ([`ApiEvidence::RenderingDriver`]) | WP-1.3a's `wtm_pe::scan` |
//! | host facts | `SystemVersion.plist`, Rosetta's runtime, the process environment | WP-1.4's `wtm-sys` probes |
//!
//! So `plan` previews the launch that runs once the install transaction has put the artifacts in
//! place; nothing here writes to the data root.

use std::collections::BTreeSet;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use wtm_catalog::LoadedCatalog;
use wtm_model::catalog::Catalog;
use wtm_model::{
    ApiProfile, ArtifactRef, Bitness, CoreError, CpuArch, DrmKind, GfxApi, HostFacts,
    InstalledArtifact, InstalledRuntime, InstalledSet, MacVersion, Origin, PeStamp,
    ResolvedRequirements, SigningIdentity, UnixPath, UserSession, ValidationReport,
};

/// The catalog compiled into this binary.
pub(crate) fn catalog() -> Result<&'static LoadedCatalog, CoreError> {
    Ok(wtm_catalog::compiled()?)
}

fn unix(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()))
}

/// `<data>/artifacts/<kind>/<name>-<sha8>` (§5).
pub(crate) fn artifact_root(data: &Path, r: &ArtifactRef) -> PathBuf {
    data.join("artifacts")
        .join(r.id.kind().dir())
        .join(format!("{}-{}", r.id.name(), r.sha8()))
}

/// The installed set as the install transaction will leave it (see the module docs).
pub(crate) fn installed(data: &Path, catalog: &Catalog) -> Result<InstalledSet, CoreError> {
    let mut runtimes = Vec::new();
    for spec in catalog.runtime_specs() {
        let mut resolved = Vec::new();
        for req in &spec.requires {
            let provider = catalog.artifact_ref(&req.artifact).ok_or_else(|| {
                CoreError::integrity(format!(
                    "{} requires {}, which is not in the catalog",
                    spec.artifact.id, req.artifact
                ))
            })?;
            resolved.push(req.resolve(&unix(&artifact_root(data, &provider))?));
        }
        let root = unix(&artifact_root(data, &spec.artifact))?;
        let rt = InstalledRuntime::from_root(spec, root, ResolvedRequirements(resolved))
            .map_err(|e| CoreError::integrity(e.to_string()))?;
        runtimes.push(rt);
    }
    let mut artifacts = Vec::new();
    for a in &catalog.renderers.artifacts {
        let aref = a.artifact_ref();
        let root = artifact_root(data, &aref);
        if a.provenance.user_fetched && !root.is_dir() {
            continue;
        }
        artifacts.push(InstalledArtifact {
            artifact: aref,
            kind: a.id.kind(),
            root: unix(&root)?,
        });
    }
    // The user's GPTK import (§8.4), which the catalog never names: the newest, as `d3dmetal
    // status` reports it.
    let imports = wtm_render::d3dmetal::ImportPaths::under(data);
    artifacts.extend(wtm_render::d3dmetal::current(&imports).and_then(|i| i.installed_artifact()));
    Ok(InstalledSet {
        runtimes,
        artifacts,
    })
}

/// The stored `ValidationReport` of each runtime's template: the planner's `template_report`. A
/// report that cannot be read costs its verdicts, not the plan.
pub(crate) fn template_reports(data: &Path, installed: &InstalledSet) -> Vec<ValidationReport> {
    let read = |rt: &InstalledRuntime| {
        let id = wtm_runtime::template::template_id(&rt.spec.artifact);
        let dir = wtm_runtime::template::template_dir(data, &id);
        wtm_prefix::template::read_report(&dir)
            .inspect_err(|e| tracing::warn!(template = %id, error = %e, "no canary results"))
            .ok()
            .flatten()
    };
    installed.runtimes.iter().filter_map(read).collect()
}

/// The user session (`HOME`, `USER`, `LOGNAME`, `TMPDIR`; `LANG` mapped to UTF-8 with
/// `en_US.UTF-8` as the fallback, §11.3).
pub(crate) fn session() -> Result<UserSession, CoreError> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let home = var("HOME").ok_or_else(|| CoreError::internal("HOME is not set"))?;
    let user = var("USER")
        .or_else(|| var("LOGNAME"))
        .unwrap_or_else(|| "user".into());
    let tmp = var("TMPDIR").unwrap_or_else(|| "/tmp".into());
    let lang = var("LANG")
        .filter(|l| l.contains("UTF-8"))
        .unwrap_or_else(|| "en_US.UTF-8".into());
    Ok(UserSession {
        home: unix(Path::new(&home))?,
        logname: var("LOGNAME").unwrap_or_else(|| user.clone()),
        user,
        tmpdir: unix(Path::new(tmp.trim_end_matches('/')))?,
        lang,
    })
}

/// The `<string>` after `<key>name</key>` in a plist's XML text.
fn plist_string<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("<key>{name}</key>");
    let rest = &text[text.find(&key)? + key.len()..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    Some(rest[start..start + end].trim())
}

/// Facts about this Mac (`SystemVersion.plist`, Rosetta's runtime, the displays: the main one
/// first, whose size fills `{display.width}`/`{display.height}` in launch arguments; none without
/// a window-server session).
pub(crate) fn host_facts() -> Result<HostFacts, CoreError> {
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist")
        .unwrap_or_default();
    let macos = plist_string(&plist, "ProductVersion")
        .and_then(|v| v.parse::<MacVersion>().ok())
        .unwrap_or(MacVersion::FLOOR);
    let macos_build = plist_string(&plist, "ProductBuildVersion")
        .unwrap_or_default()
        .to_owned();
    Ok(HostFacts {
        macos,
        macos_build,
        rosetta: Path::new("/Library/Apple/usr/libexec/oah/libRosettaRuntime").exists(),
        cpu: if cfg!(target_arch = "aarch64") {
            CpuArch::Arm64
        } else {
            CpuArch::X86_64
        },
        displays: wtm_sys::display::displays(),
        session: session()?,
        signing: SigningIdentity::AdHoc,
    })
}

/// What the interim scan learned about an exe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExeScan {
    pub profile: ApiProfile,
    pub pe_stamp: Option<PeStamp>,
    /// Where `profile.apis` came from (`game explain`'s origin of `graphics.api`).
    pub api_from: ApiEvidence,
}

/// Where an [`ExeScan`]'s API came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApiEvidence {
    /// The exe's own imports and strings; also when nothing anywhere names an API (`apis` is
    /// then empty).
    Exe,
    /// The exe names none, is not a Unity stub, and a DLL shipped beside it does
    /// ([`sibling_api`]): its path from the exe's folder, `/`-separated (`bin/shaderapidx9.dll`).
    /// Evidence, not a default.
    Sibling(String),
    /// [`UNITY_STUB_API`]: a default for a Unity stub that names no API, not something the scan
    /// found. The DLLs beside a Unity stub are not read for it.
    UnityDefault,
    /// The exe names none and is an Unreal bootstrap: the APIs Unreal's shipping executable
    /// names ([`EngineExe`], read by `wtm_pe::scan`). Its path from the bootstrap's folder,
    /// `/`-separated (`Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe`; for a
    /// bootstrap named for something else, the one project beside it:
    /// `Sandfall/Binaries/Win64/SandFall-Win64-Shipping.exe`). Evidence, not a default: an engine
    /// alone gives no API.
    EngineExe(String),
    /// A Godot 4 build: the exe names Godot 4's own [`RENDERING_DRIVER`] switch (its help text
    /// and its OpenGL fallback message; Godot 3 has `--video-driver` instead). Such an exe names
    /// every API it was built with (4.7.2's: `vulkan-1.dll`, `opengl32.dll`, `D3D12.dll`,
    /// `d3d11.dll`, `dxgi.dll`), `d3d11.dll` among them although no Godot 4 driver draws with it,
    /// and picks one at launch. So the scan gives it no API, and a launch takes its API from its
    /// arguments ([`launch_driver`]). Without a driver there it has none, as before the
    /// streamed scan: Godot's own default driver for a version is in neither the research nor
    /// the recipes. No DLL beside it is read for it either (GDExtension libraries are plugins).
    RenderingDriver,
}

impl ExeScan {
    /// The origin `game explain` and `plan` give `graphics.api`: `scan#apis`,
    /// `scan#sibling-dlls:<path>`, `scan#engine-exe:<path>`, [`UNITY_STUB_ORIGIN`], or for a
    /// Godot 4 build (whose API only its launch arguments give) the arguments its driver was
    /// read from ([`launch_driver`] of the entry's `entry` and the resolved `launch`):
    /// `entry.args#--rendering-driver` (the entry's own: the index record's of a local game,
    /// PICS's launch entry's of a Steam title) or `launch.args#--rendering-driver` (the
    /// resolved `launch.args`: recipe, stored overrides, command line).
    pub(crate) fn api_origin(&self, entry: &[String], launch: &[String]) -> Origin {
        match &self.api_from {
            ApiEvidence::Exe => Origin::new("scan", "apis"),
            ApiEvidence::Sibling(dll) => Origin::new("scan", format!("{SIBLING_ORIGIN_KEY}:{dll}")),
            ApiEvidence::EngineExe(exe) => {
                Origin::new("scan", format!("{ENGINE_EXE_ORIGIN_KEY}:{exe}"))
            }
            ApiEvidence::UnityDefault => Origin::new(UNITY_STUB_ORIGIN.0, UNITY_STUB_ORIGIN.1),
            ApiEvidence::RenderingDriver => match launch_driver(entry, launch) {
                Some((_, DriverArgs::Entry)) => Origin::new("entry.args", RENDERING_DRIVER),
                _ => Origin::new("launch.args", RENDERING_DRIVER),
            },
        }
    }

    /// Whether the API of a launch comes from its arguments ([`ApiEvidence::RenderingDriver`]).
    pub(crate) fn api_from_args(&self) -> bool {
        self.api_from == ApiEvidence::RenderingDriver
    }
}

/// Godot 4's command-line switch for its renderer (`recipes/engines/godot.toml`).
pub(crate) const RENDERING_DRIVER: &str = "--rendering-driver";

/// The argument list a Godot 4 build's `--rendering-driver` was read from ([`launch_driver`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DriverArgs {
    /// The entry's own arguments (`GameInstall.entry.args`): the index record's of a local game,
    /// PICS's launch entry's of a Steam title.
    Entry,
    /// `launch.args` as resolved: the recipe's, the stored overrides', the command line's.
    Launch,
}

/// Godot's separators for user arguments: "Following arguments are not used by the engine"
/// (the 4.7.2 exe's own help text), only by the project (`OS.get_cmdline_user_args()`).
const USER_ARGS: [&str; 2] = ["--", "++"];

/// The API a launch of a Godot 4 build draws with, and the list its driver came from: the driver
/// the last `--rendering-driver <driver>` names among the program's arguments, read in the order
/// the program gets them (the entry's `entry`, then the resolved `launch`), up to Godot's
/// [`USER_ARGS`] separator, past which the engine reads nothing. Godot's parser assigns each
/// driver in turn, so a later one wins, and it takes the argument after the switch as the driver
/// whatever it is (`--rendering-driver --` names the driver `--`, not the separator).
/// `d3d12` → D3D12, `vulkan` → Vulkan, `opengl3` → OpenGL. `None` without one, and for any other
/// driver (`opengl3_angle`, `opengl3_es`, `metal`, …): those are not mapped to a Windows API
/// here, so they plan as a launch without the switch does. Only the spelling the research and
/// the recipes use, `--rendering-driver <driver>` as two arguments, is read.
pub(crate) fn launch_driver(entry: &[String], launch: &[String]) -> Option<(GfxApi, DriverArgs)> {
    let mut args = (entry.iter().map(|a| (a, DriverArgs::Entry)))
        .chain(launch.iter().map(|a| (a, DriverArgs::Launch)));
    let mut driver = None;
    while let Some((a, from)) = args.next() {
        if USER_ARGS.contains(&a.as_str()) {
            break;
        }
        if a == RENDERING_DRIVER {
            driver = args.next().map(|(d, _)| (d, from));
        }
    }
    let (driver, from) = driver?;
    let api = match driver.as_str() {
        "d3d12" => GfxApi::D3d12,
        "vulkan" => GfxApi::Vulkan,
        "opengl3" => GfxApi::OpenGl,
        _ => return None,
    };
    Some((api, from))
}

/// The origin `game explain` gives `graphics.api` when it is [`UNITY_STUB_API`]'s default.
pub(crate) const UNITY_STUB_ORIGIN: (&str, &str) = ("scan", "unity-stub-default");

/// The origin key of an API a DLL beside the exe named, before `:<path>`.
pub(crate) const SIBLING_ORIGIN_KEY: &str = "sibling-dlls";

/// The origin key of an API Unreal's shipping executable named for its bootstrap, before
/// `:<path>`.
pub(crate) const ENGINE_EXE_ORIGIN_KEY: &str = "engine-exe";

/// One read of [`scan_exe`]: the exe streams through a window this size (and
/// [`SCAN_CARRY`]), so memory stays bounded whatever its size. The names can sit anywhere: Godot
/// 4.7.2's 181 MB exe names its APIs at 117–132 MB and `dxgi.dll` at 180 MB (CCR-3.6-3). The PE
/// header and section table are read from the first window.
const SCAN_WINDOW: usize = 4 * 1024 * 1024;

/// The end of one window that is read again at the start of the next, so a name across the
/// boundary is seen whole in one of them: it covers the longest look behind an anchor (a UTF-16
/// `steam_api64` and the character before it, [`MAX_BEHIND`]) plus the longest look ahead of one
/// ([`RENDERING_DRIVER`], [`MAX_AHEAD`]).
const SCAN_CARRY: usize = 64;
/// The most bytes a name's match reads before its anchor (see [`Names::look`]).
const MAX_BEHIND: usize = 2 * "steam_api64".len() + 2;
/// The most bytes a name's match reads from its anchor on.
const MAX_AHEAD: usize = RENDERING_DRIVER.len();
const _: () = assert!(MAX_BEHIND + MAX_AHEAD <= SCAN_CARRY && SCAN_CARRY < SCAN_WINDOW);

/// The Steamworks DLLs, named in the exe or beside it (DRM).
const STEAM_API_DLLS: [&str; 2] = ["steam_api.dll", "steam_api64.dll"];

/// The DLL names that reveal a graphics API (§10.1: imports, delay imports and `.rdata` strings;
/// the test apps load their API with `LoadLibrary`, so the import table alone would miss it).
const API_DLLS: [(&str, GfxApi); 9] = [
    ("d3d12.dll", GfxApi::D3d12),
    ("d3d11.dll", GfxApi::D3d11),
    ("d3d10.dll", GfxApi::D3d10),
    ("d3d10_1.dll", GfxApi::D3d10),
    ("d3d9.dll", GfxApi::D3d9),
    ("d3d8.dll", GfxApi::D3d8),
    ("ddraw.dll", GfxApi::Ddraw),
    ("opengl32.dll", GfxApi::OpenGl),
    ("vulkan-1.dll", GfxApi::Vulkan),
];

fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(off..off.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(off..off.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// Calls `f` with the index of every `byte` in `hay`, in order. `BufRead::skip_until` finds each
/// with the platform's `memchr`, so the scan reads a large exe at memory speed even in a debug
/// build: Godot 4.7.2's 181 MB exe in about 50 ms, a dense 200 MB one in about 95 ms (the
/// whole-buffer match it replaced took 16 s for the first 64 MiB).
fn each_byte(hay: &[u8], byte: u8, mut f: impl FnMut(usize)) {
    let mut rest = hay;
    let mut at = 0;
    while let Ok(n @ 1..) = rest.skip_until(byte) {
        at += n;
        if hay.get(at - 1) == Some(&byte) {
            f(at - 1);
        }
    }
}

/// What the scan found by name in an exe's bytes: whole names, as 8-bit or UTF-16LE text, the
/// DLL names in any case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Names {
    /// The [`API_DLLS`] and [`STEAM_API_DLLS`] found, as those lists spell them.
    dlls: BTreeSet<&'static str>,
    /// Godot 4's [`RENDERING_DRIVER`] switch, as 8-bit text in its own case.
    rendering_driver: bool,
}

impl Names {
    /// The names in `bytes`, read at once (the unit tests' in-memory exes).
    #[cfg(test)]
    fn of(bytes: &[u8]) -> Names {
        let mut n = Names::default();
        n.look(bytes, true);
        n
    }

    /// Adds the names found in `window`. Each match is anchored on a byte every name has: the
    /// `.` of `.dll`, the first `-` of the switch. A name is matched whole: a DLL name only when
    /// the character before it is not a letter, digit or `_` (`xd3d9.dll` is not D3D9). A match
    /// that would read past either end of `window` is not made here: the windows overlap by
    /// [`SCAN_CARRY`], so the other one makes it. `file_start`: `window` starts at the file's
    /// first byte, where nothing comes before a name.
    fn look(&mut self, window: &[u8], file_start: bool) {
        each_byte(window, b'.', |p| self.dll_at(window, p, file_start));
        if !self.rendering_driver {
            let switch = RENDERING_DRIVER.as_bytes();
            each_byte(window, switch[0], |p| {
                if window.get(p..p + switch.len()) == Some(switch) {
                    self.rendering_driver = true;
                }
            });
        }
    }

    /// The DLL names whose `.dll` starts at `w[p]`.
    fn dll_at(&mut self, w: &[u8], p: usize, file_start: bool) {
        // Before the name: a letter, digit or `_` continues a longer name. Before the window's
        // start, unknown unless the file starts there (the previous window read it).
        let boundary = |at: Option<usize>| match at {
            Some(i) => w
                .get(i)
                .is_some_and(|c| !(c.is_ascii_alphanumeric() || *c == b'_')),
            None => file_start,
        };
        let narrow = w
            .get(p + 1..p + 4)
            .is_some_and(|x| x.eq_ignore_ascii_case(b"dll"));
        let wide = w.get(p + 1..p + 8).is_some_and(|x| {
            x[0] == 0
                && x[1].eq_ignore_ascii_case(&b'd')
                && x[2] == 0
                && x[3].eq_ignore_ascii_case(&b'l')
                && x[4] == 0
                && x[5].eq_ignore_ascii_case(&b'l')
                && x[6] == 0
        });
        if !narrow && !wide {
            return;
        }
        let names = API_DLLS.iter().map(|(dll, _)| *dll).chain(STEAM_API_DLLS);
        for name in names {
            let stem = &name.as_bytes()[..name.len() - ".dll".len()];
            let narrow_hit = narrow
                && p.checked_sub(stem.len()).is_some_and(|s| {
                    w[s..p].eq_ignore_ascii_case(stem) && boundary(s.checked_sub(1))
                });
            let wide_hit = wide
                && p.checked_sub(2 * stem.len()).is_some_and(|s| {
                    stem.iter()
                        .enumerate()
                        .all(|(i, c)| w[s + 2 * i].eq_ignore_ascii_case(c) && w[s + 2 * i + 1] == 0)
                        && boundary(s.checked_sub(2))
                });
            if narrow_hit || wide_hit {
                self.dlls.insert(name);
            }
        }
    }
}

/// What the PE header says ([`pe_header`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PeHeader {
    bitness: Bitness,
    pe_stamp: Option<PeStamp>,
    /// A `.bind` section: SteamStub.
    bind: bool,
    /// Where the image's sections end in the file: the largest `PointerToRawData +
    /// SizeOfRawData` of the section table (0 with none). What follows is the overlay (an
    /// embedded `.pck`, an installer's payload, a signature), which the loader never maps.
    image_end: u64,
}

/// The PE header at the start of `bytes`: x86 or x64 only.
fn pe_header(bytes: &[u8]) -> Result<PeHeader, CoreError> {
    let not_pe = || CoreError::invalid_input("This is not a Windows program (no PE header).");
    if bytes.get(0..2) != Some(b"MZ") {
        return Err(not_pe());
    }
    let pe = u32_at(bytes, 0x3c).ok_or_else(not_pe)? as usize;
    if bytes.get(pe..pe.saturating_add(4)) != Some(b"PE\0\0") {
        return Err(not_pe());
    }
    let machine = u16_at(bytes, pe + 4).ok_or_else(not_pe)?;
    let bitness = match machine {
        0x8664 => Bitness::X64,
        0x014c => Bitness::X86,
        other => {
            return Err(CoreError::unsupported(format!(
                "This program is built for machine 0x{other:04x}; jmac runs x86 and x64 Windows programs."
            )));
        }
    };
    let sections = u16_at(bytes, pe + 6).unwrap_or(0);
    let stamp = u32_at(bytes, pe + 8);
    let opt_size = usize::from(u16_at(bytes, pe + 20).unwrap_or(0));
    let opt = pe + 24;
    let size_of_image = u32_at(bytes, opt + 56);
    let pe_stamp = match (stamp, size_of_image) {
        (Some(time_date_stamp), Some(size_of_image)) => Some(PeStamp {
            time_date_stamp,
            size_of_image,
        }),
        _ => None,
    };
    let header = |i: usize| opt + opt_size + i * 40;
    let bind = (0..usize::from(sections)).any(|i| {
        bytes
            .get(header(i)..header(i) + 8)
            .is_some_and(|n| n.starts_with(b".bind\0"))
    });
    let image_end = (0..usize::from(sections))
        .filter_map(|i| {
            let size = u32_at(bytes, header(i) + 16)?;
            let at = u32_at(bytes, header(i) + 20)?;
            Some(u64::from(at) + u64::from(size))
        })
        .max()
        .unwrap_or(0);
    Ok(PeHeader {
        bitness,
        pe_stamp,
        bind,
        image_end,
    })
}

/// The API of a Unity title whose exe names none: a stub that imports `UnityPlayer.dll` and
/// `KERNEL32` only, as Fallout Shelter's does, so the sniff finds nothing in it. D3D11 is the
/// renderer the Unity profile counts on (`recipes/engines/unity.toml`). `UnityPlayer.dll` is not
/// read for this: its imports list what the engine can use (Fallout Shelter's has d3d11, dxgi and
/// OPENGL32 side by side), not the API the title runs. Nor are the other DLLs beside the stub
/// ([`sibling_dlls`]): Unity's renderer is `UnityPlayer.dll`, so they are plugins, and what they
/// link is their own (Fallout Shelter's embedded browser, ZFBrowser's `zf_cef.dll`, delay-imports
/// `d3d9.dll`, and its ANGLE `libGLESv2.dll` imports it).
const UNITY_STUB_API: GfxApi = GfxApi::D3d11;

/// A DLL beside an exe that names a graphics API in its import or delay-import table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SiblingDll {
    /// From the exe's folder, `/`-separated, as the file is named (`bin/shaderapidx9.dll`).
    pub path: String,
    /// The APIs its tables name ([`wtm_pe::api_of_dll`]); never empty.
    pub apis: BTreeSet<GfxApi>,
}

/// What [`sibling_dlls`] found beside an exe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Siblings {
    /// The DLLs that name an API, in the order they were read.
    pub dlls: Vec<SiblingDll>,
    /// A limit ([`SiblingLimits`]) or a folder that could not be listed left a candidate DLL
    /// unread. That DLL could be the renderer, so only single-API DLLs decide ([`sibling_api`]).
    pub truncated: bool,
}

/// The API the DLLs beside a stub exe give it, and the DLL that decides it (`found.dlls` in the
/// order [`sibling_dlls`] read them).
///
/// A DLL that names one API is a renderer for it (Alien Swarm's `bin/shaderapidx9.dll`: D3D9). A
/// DLL that names several can load any of them, so it says less: Alien Swarm's
/// `bin/shaderapidx10.dll` links D3D10 and D3D9, but Source draws through `shaderapidx9.dll` by
/// default. So the single-API DLLs decide, and the multi-API ones only when no single-API DLL
/// names anything and every candidate was read (when the look was cut short, an unread
/// single-API DLL could outrank them: no API then). Among the DLLs that decide, the highest API
/// wins (`GfxApi` order: D3D12, D3D11, D3D10, D3D9, D3D8, D3D≤7, DirectDraw, OpenGL, Vulkan, the
/// order the planner tries a game's APIs in, §10.2), from the first DLL that names it.
pub(crate) fn sibling_api(found: &Siblings) -> Option<(GfxApi, &str)> {
    let single: Vec<&SiblingDll> = found.dlls.iter().filter(|d| d.apis.len() == 1).collect();
    let pool: Vec<&SiblingDll> = if !single.is_empty() {
        single
    } else if found.truncated {
        return None;
    } else {
        found.dlls.iter().collect()
    };
    let api = pool.iter().filter_map(|d| d.apis.first().copied()).min()?;
    let dll = pool.iter().find(|d| d.apis.contains(&api))?;
    Some((api, dll.path.as_str()))
}

/// The interim scan of an exe's bytes, read at once (the unit tests' in-memory exes; a file goes
/// through [`scan_exe`], which streams it), and the names of the files beside it (lowercase).
/// `siblings` as for [`decide`].
#[cfg(test)]
pub(crate) fn sniff(
    bytes: &[u8],
    side_files: &[String],
    siblings: impl FnOnce(Bitness) -> Siblings,
) -> Result<ExeScan, CoreError> {
    Ok(decide(
        pe_header(bytes)?,
        &Names::of(bytes),
        side_files,
        |_| None,
        siblings,
    ))
}

/// The scan of an exe from its header, the names in it and the names of the files beside it
/// (lowercase). When the exe names no API and is neither a Unity stub nor a Godot 4 build,
/// `engine_exe` gives Unreal's shipping executable if the exe is its bootstrap
/// ([`unreal_engine_exe`]), whose APIs, engine and DRM evidence count for it; and if that gives
/// no API, `siblings` gives the DLLs beside the exe that name one ([`sibling_dlls`]). Both are
/// for the exe's bitness, and both read files.
fn decide(
    header: PeHeader,
    names: &Names,
    side_files: &[String],
    engine_exe: impl FnOnce(Bitness) -> Option<EngineExe>,
    siblings: impl FnOnce(Bitness) -> Siblings,
) -> ExeScan {
    let PeHeader {
        bitness,
        pe_stamp,
        bind,
        image_end: _,
    } = header;
    let mut apis: BTreeSet<GfxApi> = API_DLLS
        .iter()
        .filter(|(dll, _)| names.dlls.contains(dll))
        .map(|(_, api)| *api)
        .collect();
    let side = |name: &str| side_files.iter().any(|f| f == name);
    let unity = side("unityplayer.dll");
    let mut api_from = ApiEvidence::Exe;
    // Unreal's shipping executable, when the exe is its bootstrap.
    let mut game: Option<EngineExe> = None;
    if names.rendering_driver {
        // A Godot 4 build: the launch's `--rendering-driver` decides (see the variant).
        tracing::debug!(
            names = ?apis.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
            "a Godot 4 build: its API comes from --rendering-driver, not from the DLLs it names"
        );
        apis.clear();
        api_from = ApiEvidence::RenderingDriver;
    } else if apis.is_empty() {
        if unity {
            // Not the DLLs beside it: they are Unity plugins (see `UNITY_STUB_API`).
            apis.insert(UNITY_STUB_API);
            api_from = ApiEvidence::UnityDefault;
        } else {
            game = engine_exe(bitness);
            if let Some(g) = game.as_ref().filter(|g| !g.apis.is_empty()) {
                tracing::debug!(
                    apis = ?g.apis.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
                    exe = g.path,
                    "graphics APIs from Unreal's shipping executable"
                );
                apis.clone_from(&g.apis);
                api_from = ApiEvidence::EngineExe(g.path.clone());
            } else {
                let found = siblings(bitness);
                if let Some((api, dll)) = sibling_api(&found) {
                    tracing::debug!(
                        api = api.as_str(),
                        dll,
                        "graphics API from a DLL beside the exe"
                    );
                    apis.insert(api);
                    api_from = ApiEvidence::Sibling(dll.to_owned());
                }
            }
        }
    }
    let steam_api = STEAM_API_DLLS
        .iter()
        .any(|n| side(n) || names.dlls.contains(n));
    // The shipping executable's DRM evidence counts with the bootstrap's (Unreal's SteamStub
    // wraps the game, not its bootstrap): SteamStub, then Steamworks, as for the exe itself.
    let game_drm = game.as_ref().map(|g| &g.drm);
    let drm = if bind || game_drm == Some(&DrmKind::SteamStub) {
        DrmKind::SteamStub
    } else if steam_api || game_drm == Some(&DrmKind::Steamworks) {
        DrmKind::Steamworks
    } else {
        DrmKind::None
    };
    let engine = if unity {
        Some("unity".to_owned())
    } else {
        game.and_then(|g| g.engine)
    };
    ExeScan {
        profile: ApiProfile {
            apis,
            bitness: Some(bitness),
            engine,
            drm: Some(drm),
            anticheat: Vec::new(),
            launcher: None,
            redists: Vec::new(),
            dlss: side("nvngx_dlss.dll"),
        },
        pe_stamp,
        api_from,
    }
}

/// How much of the folders beside an exe [`sibling_dlls`] reads. Hitting any of them marks the
/// look [`Siblings::truncated`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SiblingLimits {
    /// Entries listed per folder, at most; a folder with more is not listed further.
    pub entries: usize,
    /// DLLs read, at most (the exe's folder first, then its `bin/`, each in name order).
    pub files: usize,
    /// A larger DLL is passed over unread, and the ones after it still count.
    pub file_bytes: u64,
    /// Bytes read in all; the DLL that would pass it is not read, nor any after it.
    pub total_bytes: u64,
}

impl SiblingLimits {
    /// Every library listing and plan of a stub exe reads these, so they stay small: Alien
    /// Swarm's folder and `bin/` hold 78 entries, of which 43 DLLs (23 MB) are read.
    pub(crate) const DEFAULT: SiblingLimits = SiblingLimits {
        entries: 4096,
        files: 64,
        file_bytes: 64 * 1024 * 1024,
        total_bytes: 256 * 1024 * 1024,
    };
}

/// Whether a DLL beside an exe is left unread for its API (`name` lowercase).
///
/// - The API DLLs and their Microsoft helpers themselves (`d3d9.dll`, `dxgi.dll`,
///   `d3dx9_43.dll`, `d3dcompiler_47.dll`, `opengl32.dll`, …): a copy beside a game is a
///   redistributable, a wrapper or a mod, and what it imports is its own business.
/// - Microsoft's runtimes, the input, audio and loader DLLs mods stand in for, and Steamworks
///   (`steam_api.dll`, `steamclient.dll`): they name no API, so reading them costs time only.
/// - Libraries that name an API for themselves, not for the game's renderer: Unity's engine
///   (`UnityPlayer.dll`, see [`UNITY_STUB_API`]), ANGLE (`libEGL.dll`, `libGLESv2.dll`: GLES
///   over D3D9 or D3D11 for an embedded browser; Fallout Shelter's `libGLESv2.dll` imports
///   `d3d9.dll`), CEF (`libcef.dll`, or a renamed build with `cef` as a word of its name, like
///   ZFBrowser's `zf_cef.dll`, which delay-imports `d3d9.dll`) and Qt's software OpenGL
///   (`opengl32sw.dll`).
fn passed_over(name: &str) -> bool {
    let stem = name.strip_suffix(".dll").unwrap_or(name);
    wtm_pe::api_of_dll(name).is_some()
        || matches!(
            stem,
            "dxgi"
                | "ucrtbase"
                | "dsound"
                | "version"
                | "winmm"
                | "steam_api"
                | "steam_api64"
                | "steamclient"
                | "steamclient64"
                | "unityplayer"
                | "libegl"
                | "libglesv2"
                | "opengl32sw"
        )
        || stem
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "cef" || word == "libcef")
        || [
            "d3dcompiler_",
            "d3dcsx_",
            "msvcr",
            "msvcp",
            "vcruntime",
            "api-ms-win-",
            "concrt",
            "vcomp",
            "mfc",
            "xinput",
            "xaudio",
            "x3daudio",
            "xapofx",
            "dinput",
        ]
        .iter()
        .any(|p| stem.starts_with(p))
}

/// A folder's entries `(name, path)` in name order (any case), at most `cap` of them examined;
/// `true` when it has more. No entry is stat'ed here. A name that is not UTF-8 is left out.
fn listing(d: &Path, cap: usize) -> std::io::Result<(Vec<(String, PathBuf)>, bool)> {
    let mut v = Vec::new();
    let mut capped = false;
    for (seen, e) in std::fs::read_dir(d)?.enumerate() {
        if seen >= cap {
            capped = true;
            break;
        }
        match e {
            Ok(e) => match e.file_name().into_string() {
                Ok(name) => v.push((name, e.path())),
                Err(name) => {
                    tracing::debug!(dir = %d.display(), ?name, "a non-UTF-8 name, not read")
                }
            },
            Err(error) => tracing::debug!(dir = %d.display(), %error, "a folder entry, not read"),
        }
    }
    v.sort_by_cached_key(|(n, _)| n.to_ascii_lowercase());
    Ok((v, capped))
}

/// Whether a file name beside an exe is a DLL [`sibling_dlls`] reads (before any `stat`).
fn sibling_candidate(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dll") && !passed_over(&lower)
}

/// The DLLs beside `exe` that name a graphics API in their import or delay-import tables
/// (`wtm_pe::parse_pe_links`): those in the exe's folder, then those in its `bin/` subfolder
/// (any case, a link to a folder counts), each folder in name order, within `limits`. Only
/// `.dll` files count (another `.exe` is another program, §10.1), a DLL built for another
/// bitness than the exe's is not in its process, and one that cannot be read is passed over:
/// none of it fails the scan. A limit, or a folder that cannot be listed, marks the result
/// [`Siblings::truncated`] (logged as a warning). Blocking.
pub(crate) fn sibling_dlls(exe: &Path, bitness: Bitness, limits: SiblingLimits) -> Siblings {
    let mut out = Siblings::default();
    let Some(dir) = exe.parent() else {
        return out;
    };
    // Why the look was cut short, for the warning.
    let mut cut: Vec<String> = Vec::new();
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    let mut bin: Option<(String, PathBuf)> = None;
    match listing(dir, limits.entries) {
        Ok((top, capped)) => {
            if capped {
                cut.push(format!("more than {} entries", limits.entries));
            }
            for (name, path) in top {
                if name.eq_ignore_ascii_case("bin") {
                    // `is_dir` follows a link: a `bin` link to a folder is the folder.
                    if bin.is_none() && path.is_dir() {
                        bin = Some((name, path));
                    }
                } else if sibling_candidate(&name) {
                    candidates.push((name, path));
                }
            }
        }
        Err(e) => cut.push(format!("the folder could not be listed: {e}")),
    }
    if let Some((bin, bin_path)) = bin {
        match listing(&bin_path, limits.entries) {
            Ok((entries, capped)) => {
                if capped {
                    cut.push(format!("{bin}/ has more than {} entries", limits.entries));
                }
                candidates.extend(
                    entries
                        .into_iter()
                        .filter(|(n, _)| sibling_candidate(n))
                        .map(|(n, p)| (format!("{bin}/{n}"), p)),
                );
            }
            Err(e) => cut.push(format!("{bin}/ could not be listed: {e}")),
        }
    }
    let (mut files, mut total) = (0usize, 0u64);
    for (rel, path) in candidates {
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(error) => {
                tracing::debug!(dll = %rel, %error, "sibling DLL not read");
                continue;
            }
        };
        if !meta.is_file() {
            continue;
        }
        if meta.len() > limits.file_bytes {
            cut.push(format!("{rel} is above {} bytes", limits.file_bytes));
            continue;
        }
        if files >= limits.files || total.saturating_add(meta.len()) > limits.total_bytes {
            cut.push(format!(
                "{files} DLLs ({total} bytes) read, the limits are {} and {} bytes",
                limits.files, limits.total_bytes
            ));
            break;
        }
        files += 1;
        total += meta.len();
        let pe = match wtm_pe::read_pe_file(&path).and_then(|b| wtm_pe::parse_pe_links(&b)) {
            Ok(pe) => pe,
            Err(e) => {
                tracing::debug!(dll = %rel, error = %e, "sibling DLL not read");
                continue;
            }
        };
        if pe.machine.bitness() != Some(bitness) {
            tracing::debug!(dll = %rel, machine = %pe.machine.key(), "sibling DLL of another bitness");
            continue;
        }
        let apis: BTreeSet<GfxApi> = pe.linked_dlls().filter_map(wtm_pe::api_of_dll).collect();
        if !apis.is_empty() {
            out.dlls.push(SiblingDll { path: rel, apis });
        }
    }
    if !cut.is_empty() {
        out.truncated = true;
        tracing::warn!(
            dir = %dir.display(),
            why = %cut.join("; "),
            "the DLLs beside the exe were not all read; only a single-API DLL can give it an API"
        );
    }
    out
}

/// Unreal's shipping executable as [`unreal_engine_exe`] read it for its bootstrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EngineExe {
    /// From the bootstrap's folder, `/`-separated
    /// (`Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe`).
    pub path: String,
    /// The APIs the shipping executable itself names (its imports, delay imports and DLL-name
    /// strings: `wtm_pe::scan`'s own reading of it).
    pub apis: BTreeSet<GfxApi>,
    /// `unreal4` or `unreal5` from the engine's branch string in the binary (`++UE4+Release-4.24`)
    /// or its file version, else `unreal` (version unknown: no engine profile applies);
    /// `wtm_pe::scan`'s answer.
    pub engine: Option<String>,
    /// SteamStub for a `.bind` section, Steamworks for `steam_api(64).dll` named in it or beside
    /// it, else none.
    pub drm: DrmKind,
}

/// The folder and file-name tag of Unreal's binaries for a bootstrap of `bitness`.
fn unreal_platform(bitness: Bitness) -> &'static str {
    match bitness {
        Bitness::X64 => "Win64",
        Bitness::X86 => "Win32",
    }
}

/// Unreal's shipping executable when `exe` is its bootstrap (blocking).
///
/// A packaged Unreal game (UE4 and UE5 alike) puts a small bootstrap at the top of the build,
/// which imports no graphics API and starts
/// `<Project>/Binaries/Win64/<Project>-Win64-Shipping.exe` (`Win32` for a 32-bit build): the
/// executable that renders. The bootstrap is usually `<Project>.exe` (the Ghostrunner Demo's
/// `Ghostrunner.exe`), so that project is looked for first ([`stem_shipping`]). When it is not
/// there, the bootstrap may be named for something else (Clair Obscur: Expedition 33's
/// `Expedition33_Steam.exe` starts `Sandfall/Binaries/Win64/SandFall-Win64-Shipping.exe`, and
/// Palworld's `Palworld.exe` starts `Pal/Binaries/Win64/Palworld-Win64-Shipping.exe`), and
/// Unreal's packaging convention decides instead ([`unreal_project`]): the one folder `<Dir>`
/// beside the bootstrap, other than `Engine`, whose `<Dir>/Binaries/<platform>/` holds
/// `<Dir>-<platform>-Shipping.exe` or one named for the bootstrap,
/// `<stem>-<platform>-Shipping.exe`, the names matched in any case. Two or more such projects
/// give none, and so does a folder or listing on the way that cannot be read or is too long to
/// look through (a project could be unseen); nothing else is guessed (a `WinGDK` build, a
/// `-Test`/`-Debug` executable are not looked for). The shipping executable is read by
/// `wtm_pe::scan`, rooted at its own folder and reading nothing beside it, so its APIs, its
/// engine version and its DRM evidence are the final scanner's; `None` when it is not there, is
/// larger than `max_bytes` or cannot be read (a warning each), or is built for another bitness.
///
/// `wtm_pe::scan` holds the whole file in memory while it parses it, so `max_bytes` bounds that,
/// and the answer is kept per file ([`ENGINE_EXE_CACHE`]): every listing, `game explain` and
/// plan of the bootstrap loads it again, and it is read once until the file changes.
pub(crate) fn unreal_engine_exe(exe: &Path, bitness: Bitness, max_bytes: u64) -> Option<EngineExe> {
    let dir = exe.parent()?;
    let stem = exe.file_stem()?.to_str()?;
    let platform = unreal_platform(bitness);
    let Shipping {
        path: shipping,
        name,
        rel,
        meta,
    } = stem_shipping(dir, stem, platform)
        .or_else(|| unreal_project(dir, stem, platform, UNREAL_PROJECT_ENTRIES))?;
    if meta.len() > max_bytes {
        tracing::warn!(
            exe = %shipping.display(),
            bytes = meta.len(),
            max_bytes,
            "Unreal's shipping executable is too large to read; its bootstrap gets no API from it"
        );
        return None;
    }
    let key = EngineExeKey::new(shipping.clone(), bitness, &meta);
    if let Some(hit) = ENGINE_EXE_CACHE
        .lock()
        .ok()
        .and_then(|c| c.get(&key).cloned())
    {
        return hit;
    }
    let found = read_engine_exe(&shipping, &name, rel, bitness);
    if let Ok(mut c) = ENGINE_EXE_CACHE.lock() {
        if c.len() >= ENGINE_EXE_CACHE_ENTRIES {
            c.clear();
        }
        c.insert(key, found.clone());
    }
    found
}

/// A shipping executable [`unreal_engine_exe`] found for a bootstrap.
#[derive(Debug)]
struct Shipping {
    /// The file.
    path: PathBuf,
    /// Its name in its folder, as on disk.
    name: String,
    /// Its path from the bootstrap's folder, `/`-separated.
    rel: String,
    meta: std::fs::Metadata,
}

/// The shipping executable of the project named like the bootstrap (in `dir`):
/// `<stem>/Binaries/<platform>/<stem>-<platform>-Shipping.exe`, `<stem>` the bootstrap's name
/// without `.exe` (a link to a file counts).
fn stem_shipping(dir: &Path, stem: &str, platform: &str) -> Option<Shipping> {
    let name = format!("{stem}-{platform}-Shipping.exe");
    let rel = format!("{stem}/Binaries/{platform}/{name}");
    let path = dir.join(&rel);
    let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
    Some(Shipping {
        path,
        name,
        rel,
        meta,
    })
}

/// Entries [`unreal_project`] examines per folder, at most. A folder with more is not looked
/// through, like one that cannot be read: a project left unseen could be the second one, so none
/// is picked.
const UNREAL_PROJECT_ENTRIES: usize = 4096;

/// Why [`unreal_project`] picks none although a project may be there (a debug log).
enum Unpicked {
    /// A listing that may hold a project has more entries than the limit.
    TooMany(PathBuf),
    /// A folder or an entry that may be or hold a project could not be read.
    Unreadable(PathBuf, std::io::Error),
    /// One project folder holds two executables of one name in different case.
    Twins(PathBuf),
}

impl std::fmt::Display for Unpicked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany(p) => write!(f, "{} has too many entries to look through", p.display()),
            Self::Unreadable(p, e) => write!(f, "{} cannot be read: {e}", p.display()),
            Self::Twins(p) => write!(
                f,
                "{} holds a shipping executable twice, in different case",
                p.display()
            ),
        }
    }
}

/// The shipping executable of the one Unreal project beside a bootstrap named for something else
/// (Unreal's packaging convention), `stem` the bootstrap's name without `.exe`: among the direct
/// subfolders `<Dir>` of `dir` other than `Engine` (any case), those whose
/// `<Dir>/Binaries/<platform>/` holds `<Dir>-<platform>-Shipping.exe` or
/// `<stem>-<platform>-Shipping.exe`, either name matched in any case (`Sandfall` holds
/// `SandFall-Win64-Shipping.exe`; Palworld's `Pal` holds `Palworld-Win64-Shipping.exe`).
/// Projects are counted, not executables: a folder holding both names is one project, read
/// through its `<Dir>`-named executable. `None` unless exactly one is found (two or more: a debug
/// log, nothing guessed), and `None` whenever a project could be unseen (a debug log each): `dir`,
/// a subfolder, its `Binaries` or platform folder, an executable's entry or an entry of either
/// listing that cannot be read, or a listing with more than `max_entries` entries
/// ([`UNREAL_PROJECT_ENTRIES`]). No link is followed, so nothing outside the game folder is read:
/// a subfolder, `Binaries`, the platform folder or the executable that is a link does not count.
fn unreal_project(dir: &Path, stem: &str, platform: &str, max_entries: usize) -> Option<Shipping> {
    match unreal_projects(dir, stem, platform, max_entries) {
        Ok(mut found) if found.len() == 1 => found.pop(),
        Ok(found) => {
            if !found.is_empty() {
                tracing::debug!(
                    dir = %dir.display(),
                    projects = ?found.iter().map(|s| s.rel.as_str()).collect::<Vec<_>>(),
                    "more than one Unreal project beside the exe: none picked"
                );
            }
            None
        }
        Err(why) => {
            tracing::debug!(
                why = %why,
                max_entries,
                "an Unreal project beside the exe could be unseen: none picked"
            );
            None
        }
    }
}

/// [`unreal_project`]'s projects, one shipping executable each, or why one could be unseen.
fn unreal_projects(
    dir: &Path,
    stem: &str,
    platform: &str,
    max_entries: usize,
) -> Result<Vec<Shipping>, Unpicked> {
    let top = std::fs::read_dir(dir).map_err(|e| Unpicked::Unreadable(dir.to_path_buf(), e))?;
    let mut found = Vec::new();
    for (seen, e) in top.enumerate() {
        if seen >= max_entries {
            return Err(Unpicked::TooMany(dir.to_path_buf()));
        }
        let e = e.map_err(|error| Unpicked::Unreadable(dir.to_path_buf(), error))?;
        // `DirEntry::file_type` does not follow a link.
        let kind = e
            .file_type()
            .map_err(|error| Unpicked::Unreadable(e.path(), error))?;
        if !kind.is_dir() {
            continue;
        }
        let Ok(project) = e.file_name().into_string() else {
            continue;
        };
        if project.eq_ignore_ascii_case("engine") {
            continue;
        }
        found.extend(project_shipping(
            &e.path(),
            &project,
            stem,
            platform,
            max_entries,
        )?);
    }
    Ok(found)
}

/// The shipping executable of the folder `project_dir` (named `project`) if it is a project for
/// [`unreal_project`]: in its `Binaries/<platform>/`, `<project>-<platform>-Shipping.exe`, else
/// `<stem>-<platform>-Shipping.exe`, either in any case. `Err` when the project could be unseen:
/// a folder on the way or an entry cannot be read, the platform folder has more than
/// `max_entries` entries, or it holds the chosen name twice in different case.
fn project_shipping(
    project_dir: &Path,
    project: &str,
    stem: &str,
    platform: &str,
    max_entries: usize,
) -> Result<Option<Shipping>, Unpicked> {
    // `symlink_metadata` does not follow the last component, and the ones before it were
    // checked the same way. What is not there is no project; what cannot be looked at may be.
    let look = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Unpicked::Unreadable(p.to_path_buf(), e)),
    };
    let is_dir = |p: &Path| look(p).map(|m| m.is_some_and(|m| m.is_dir()));
    let binaries = project_dir.join("Binaries");
    let bin = binaries.join(platform);
    if !is_dir(&binaries)? || !is_dir(&bin)? {
        return Ok(None);
    }
    let rd = std::fs::read_dir(&bin).map_err(|e| Unpicked::Unreadable(bin.clone(), e))?;
    // The project's own name first: with both, it is the one read.
    let wanted = [
        format!("{project}-{platform}-Shipping.exe"),
        format!("{stem}-{platform}-Shipping.exe"),
    ];
    let mut by_name: [Vec<Shipping>; 2] = Default::default();
    for (seen, e) in rd.enumerate() {
        if seen >= max_entries {
            return Err(Unpicked::TooMany(bin));
        }
        let e = e.map_err(|error| Unpicked::Unreadable(bin.clone(), error))?;
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let Some(which) = wanted.iter().position(|w| name.eq_ignore_ascii_case(w)) else {
            continue;
        };
        let Some(meta) = look(&e.path())?.filter(|m| m.is_file()) else {
            continue;
        };
        by_name[which].push(Shipping {
            path: e.path(),
            rel: format!("{project}/Binaries/{platform}/{name}"),
            name,
            meta,
        });
    }
    for mut exes in by_name {
        match exes.len() {
            0 => {}
            1 => return Ok(exes.pop()),
            _ => return Err(Unpicked::Twins(bin)),
        }
    }
    Ok(None)
}

/// The largest shipping executable [`unreal_engine_exe`] reads (`wtm_pe::scan` holds all of it
/// in memory). Ghostrunner's is 63 MB; a UE5 game's is often a few hundred. A larger one gives
/// its bootstrap what it had before the bootstrap rule: the DLLs beside it.
pub(crate) const MAX_ENGINE_EXE_BYTES: u64 = 512 * 1024 * 1024;

/// Shipping executables [`ENGINE_EXE_CACHE`] holds before it starts again.
const ENGINE_EXE_CACHE_ENTRIES: usize = 256;

/// A shipping executable as it is on disk: a new size, modification time, change time or inode
/// (a Steam update, a rewrite) is another key, so the file is read again.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct EngineExeKey {
    path: PathBuf,
    x64: bool,
    len: u64,
    mtime: Option<std::time::SystemTime>,
    ctime: (i64, i64),
    ino: u64,
}

impl EngineExeKey {
    fn new(path: PathBuf, bitness: Bitness, meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        EngineExeKey {
            path,
            x64: bitness == Bitness::X64,
            len: meta.len(),
            mtime: meta.modified().ok(),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            ino: meta.ino(),
        }
    }
}

/// [`unreal_engine_exe`]'s answers, per shipping executable as it is on disk (for the life of
/// the process).
static ENGINE_EXE_CACHE: std::sync::Mutex<
    std::collections::BTreeMap<EngineExeKey, Option<EngineExe>>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Reads the shipping executable `shipping` (`name` in its folder, `rel` from the bootstrap's)
/// through `wtm_pe::scan` (blocking).
fn read_engine_exe(
    shipping: &Path,
    name: &str,
    rel: String,
    bitness: Bitness,
) -> Option<EngineExe> {
    let folder = shipping.parent()?;
    let opts = wtm_pe::ScanOptions {
        walk: wtm_pe::WalkLimits {
            max_depth: 0,
            ..wtm_pe::WalkLimits::default()
        },
        max_beside: 0,
        max_vdfs: 0,
    };
    let s = match wtm_pe::scan(folder, name, &wtm_pe::ScanCatalog::default(), &opts) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(
                exe = %shipping.display(),
                error = %e,
                "Unreal's shipping executable could not be read; its bootstrap gets no API from it"
            );
            return None;
        }
    };
    if s.machine().bitness() != Some(bitness) {
        tracing::debug!(
            exe = rel,
            machine = %s.machine().key(),
            "Unreal's shipping executable is of another bitness"
        );
        return None;
    }
    let apis = s.pes.first().map(|p| p.apis.clone()).unwrap_or_default();
    let drm = match s.profile.drm {
        Some(d @ (DrmKind::SteamStub | DrmKind::Steamworks)) => d,
        _ => DrmKind::None,
    };
    Some(EngineExe {
        path: rel,
        apis,
        engine: s.profile.engine.filter(|e| e.starts_with("unreal")),
        drm,
    })
}

/// Reads and sniffs `exe`; when it names no API and is neither a Unity stub nor a Godot 4
/// build, Unreal's shipping executable if `exe` is its bootstrap ([`unreal_engine_exe`]), and
/// failing that the DLLs beside it (blocking: call from `spawn_blocking`). The exe streams
/// through one [`SCAN_WINDOW`] (plus [`SCAN_CARRY`]) of memory as far as [`scan_end`]; the
/// header comes from the first window.
pub(crate) fn scan_exe(exe: &Path) -> Result<ExeScan, CoreError> {
    let f = std::fs::File::open(exe)
        .map_err(|e| CoreError::not_found(format!("Cannot open {}: {e}", exe.display())))?;
    let read_err = |e: std::io::Error| CoreError::internal(format!("read {}: {e}", exe.display()));
    let (header, names) = scan_reader(f, read_err)?;
    let side_files: Vec<String> = exe
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .map(|n| n.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    Ok(decide(
        header,
        &names,
        &side_files,
        |bitness| unreal_engine_exe(exe, bitness, MAX_ENGINE_EXE_BYTES),
        |bitness| sibling_dlls(exe, bitness, SiblingLimits::DEFAULT),
    ))
}

/// The scan reads at least this much of an exe, its overlay included: the 64 MiB it read before
/// it streamed (CCR-3.6-3), so no exe loses a name that scan found (a stub whose payload names
/// its API, say).
const SCAN_FLOOR: u64 = 64 * 1024 * 1024;

/// How far into an exe the scan reads: to the end of its sections ([`PeHeader::image_end`]),
/// and at least [`SCAN_FLOOR`]. The import tables and the `.rdata` strings the names come from
/// lie in sections, wherever they are: Godot 4.7.2's 181 MB exe names its APIs in its `.rdata`
/// (108-175 MB) and `.idata` (180 MB), and its sections end 8,712 bytes before the file does. An
/// overlay past them (a Godot export's embedded multi-GB `.pck`) is not read on every library
/// listing, as it would be to the file's end.
fn scan_end(header: &PeHeader) -> u64 {
    header.image_end.max(SCAN_FLOOR)
}

/// The header and names of the exe `r` reads, as far as [`scan_end`].
fn scan_reader(
    r: impl Read,
    read_err: impl Fn(std::io::Error) -> CoreError,
) -> Result<(PeHeader, Names), CoreError> {
    stream(r, SCAN_WINDOW, read_err, |window| {
        let header = pe_header(window)?;
        Ok((header, scan_end(&header)))
    })
}

/// Reads `r` through windows of `size` new bytes, each behind the last [`SCAN_CARRY`] bytes of
/// the one before (`size` > `SCAN_CARRY`, so every span of up to `SCAN_CARRY` bytes lies whole in
/// one window), to its end or to the byte limit `first` gives with what it makes of the first
/// window (the PE header): that, and the names in the bytes read. At most `SCAN_CARRY + size`
/// bytes are held.
fn stream<T>(
    mut r: impl Read,
    size: usize,
    read_err: impl Fn(std::io::Error) -> CoreError,
    first: impl FnOnce(&[u8]) -> Result<(T, u64), CoreError>,
) -> Result<(T, Names), CoreError> {
    debug_assert!(size > SCAN_CARRY);
    // Appends the next window of the file, at most `max` bytes (fewer only at its end); how many.
    let mut next = |window: &mut Vec<u8>, max: u64| {
        (&mut r)
            .take(max.min(size as u64))
            .read_to_end(window)
            .map_err(&read_err)
    };
    let mut window = Vec::with_capacity(SCAN_CARRY + size);
    next(&mut window, u64::MAX)?;
    let (header, limit) = first(&window)?;
    window.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let mut left = limit.saturating_sub(window.len() as u64);
    let mut names = Names::default();
    names.look(&window, true);
    while left > 0 {
        let carried = window.len().saturating_sub(SCAN_CARRY);
        window.drain(..carried);
        let n = next(&mut window, left)?;
        if n == 0 {
            break;
        }
        left -= n as u64;
        names.look(&window, false);
    }
    Ok((header, names))
}

/// Small PE images with a real import table, for the tests of [`sibling_dlls`] and of the library
/// service: goblin, and so `wtm_pe::parse_pe_links`, reads their imports as it reads a linker's.
#[cfg(test)]
pub(crate) mod test_pe {
    pub(crate) const X64: u16 = 0x8664;
    pub(crate) const X86: u16 = 0x014c;

    fn put32(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// A PE32 (`X86`) or PE32+ (`X64`) image with one `.idata` section that imports one function
    /// from each of `dlls`: descriptors, then per DLL a hint/name entry, its lookup and address
    /// tables, and its name.
    pub(crate) fn importing(machine: u16, dlls: &[&str]) -> Vec<u8> {
        image(machine, dlls, &[])
    }

    /// [`importing`] `imports`, and one function of each of `delayed` through the delay-import
    /// table (directory 13, RVA-based descriptors, as MSVC's `/DELAYLOAD` writes them).
    pub(crate) fn image(machine: u16, imports: &[&str], delayed: &[&str]) -> Vec<u8> {
        const RVA: u32 = 0x1000;
        const FILE_ALIGN: usize = 0x200;
        let pe64 = machine == X64;
        let thunk = if pe64 { 8 } else { 4 };
        let rva = |d: &[u8]| RVA + u32::try_from(d.len()).unwrap();
        let import_len = (imports.len() + 1) * 20;
        let delay_len = if delayed.is_empty() {
            0
        } else {
            (delayed.len() + 1) * 32
        };
        let mut data = vec![0u8; import_len + delay_len];
        let dlls = imports
            .iter()
            .map(|d| (*d, false))
            .chain(delayed.iter().map(|d| (*d, true)));
        let (mut nth_import, mut nth_delay) = (0, 0);
        for (dll, is_delayed) in dlls {
            let hint_name = rva(&data);
            data.extend_from_slice(b"\0\0Entry\0");
            while !data.len().is_multiple_of(thunk) {
                data.push(0);
            }
            let table = |data: &mut Vec<u8>| {
                let at = rva(data);
                let mut entries = vec![0u8; thunk * 2];
                put32(&mut entries, 0, hint_name);
                data.extend_from_slice(&entries);
                at
            };
            let ilt = table(&mut data);
            let iat = table(&mut data);
            let name = rva(&data);
            data.extend_from_slice(dll.as_bytes());
            data.push(0);
            if is_delayed {
                let d = import_len + nth_delay * 32;
                put32(&mut data, d, 1); // Attributes: RVA-based
                put32(&mut data, d + 4, name);
                put32(&mut data, d + 12, iat);
                put32(&mut data, d + 16, ilt);
                nth_delay += 1;
            } else {
                let d = nth_import * 20;
                put32(&mut data, d, ilt);
                put32(&mut data, d + 12, name);
                put32(&mut data, d + 16, iat);
                nth_import += 1;
            }
        }
        let virtual_size = u32::try_from(data.len()).unwrap();
        let raw = data.len().next_multiple_of(FILE_ALIGN);
        let opt_size: usize = if pe64 { 240 } else { 224 };

        let mut b = vec![0u8; 0x40];
        b[..2].copy_from_slice(b"MZ");
        put32(&mut b, 0x3c, 0x40);
        b.extend_from_slice(b"PE\0\0");
        b.extend_from_slice(&machine.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
        b.extend_from_slice(&0x5f00_0000u32.to_le_bytes()); // TimeDateStamp
        b.extend_from_slice(&[0u8; 8]);
        b.extend_from_slice(&u16::try_from(opt_size).unwrap().to_le_bytes());
        // EXECUTABLE_IMAGE, and LARGE_ADDRESS_AWARE (x64) or 32BIT_MACHINE (x86).
        b.extend_from_slice(&(if pe64 { 0x0022u16 } else { 0x0102 }).to_le_bytes());

        let mut o = vec![0u8; opt_size];
        o[..2].copy_from_slice(&(if pe64 { 0x020bu16 } else { 0x010b }).to_le_bytes());
        put32(&mut o, 8, u32::try_from(raw).unwrap()); // SizeOfInitializedData
        if pe64 {
            o[24..32].copy_from_slice(&0x1_4000_0000u64.to_le_bytes()); // ImageBase
        } else {
            put32(&mut o, 24, RVA); // BaseOfData
            put32(&mut o, 28, 0x40_0000); // ImageBase
        }
        put32(&mut o, 32, 0x1000); // SectionAlignment
        put32(&mut o, 36, FILE_ALIGN as u32);
        o[40] = 6; // MajorOperatingSystemVersion
        o[48] = 6; // MajorSubsystemVersion
        put32(&mut o, 56, RVA + virtual_size.next_multiple_of(0x1000)); // SizeOfImage
        put32(&mut o, 60, FILE_ALIGN as u32); // SizeOfHeaders
        o[68] = 2; // Subsystem: Windows GUI
        let dirs = if pe64 { 108 } else { 92 };
        put32(&mut o, dirs, 16); // NumberOfRvaAndSizes
        put32(&mut o, dirs + 4 + 8, RVA); // the import table, directory 1
        put32(&mut o, dirs + 4 + 12, u32::try_from(import_len).unwrap());
        if delay_len > 0 {
            let at = dirs + 4 + 13 * 8; // the delay-import table, directory 13
            put32(&mut o, at, RVA + u32::try_from(import_len).unwrap());
            put32(&mut o, at + 4, u32::try_from(delay_len).unwrap());
        }
        b.extend_from_slice(&o);

        let mut h = vec![0u8; 40];
        h[..8].copy_from_slice(b".idata\0\0");
        put32(&mut h, 8, virtual_size);
        put32(&mut h, 12, RVA);
        put32(&mut h, 16, u32::try_from(raw).unwrap());
        put32(&mut h, 20, FILE_ALIGN as u32); // PointerToRawData
        put32(&mut h, 36, 0xc000_0040); // initialized data, read, write
        b.extend_from_slice(&h);
        b.resize(FILE_ALIGN, 0);
        data.resize(raw, 0);
        b.extend_from_slice(&data);
        b
    }

    /// [`image`] as Unreal's shipping executable: the engine's build branch (`branch`,
    /// `++UE4+Release-4.24`) as a string in its bytes, and with `bind` a second, empty section
    /// named `.bind` (SteamStub's wrapper).
    pub(crate) fn unreal_shipping(
        machine: u16,
        imports: &[&str],
        delayed: &[&str],
        branch: &str,
        bind: bool,
    ) -> Vec<u8> {
        let mut b = image(machine, imports, delayed);
        if bind {
            let opt_size = usize::from(u16::from_le_bytes([b[0x54], b[0x55]]));
            let first = 0x40 + 24 + opt_size;
            let idata_size = u32::from_le_bytes(b[first + 8..first + 12].try_into().unwrap());
            let mut h = [0u8; 40];
            h[..8].copy_from_slice(b".bind\0\0\0");
            put32(&mut h, 12, 0x1000 + idata_size.next_multiple_of(0x1000)); // VirtualAddress
            put32(&mut h, 36, 0x6000_0020); // code, execute, read
            b[first + 40..first + 80].copy_from_slice(&h);
            b[0x46..0x48].copy_from_slice(&2u16.to_le_bytes()); // NumberOfSections
        }
        b.push(0);
        b.extend_from_slice(branch.as_bytes());
        b.push(0);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal PE: DOS header, `PE\0\0`, file header, a 240-byte optional header, sections.
    fn pe(machine: u16, sections: &[&[u8; 8]], tail: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 0x80];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b.extend_from_slice(b"PE\0\0");
        b.extend_from_slice(&machine.to_le_bytes());
        b.extend_from_slice(&(sections.len() as u16).to_le_bytes());
        b.extend_from_slice(&0x5f00_0000u32.to_le_bytes()); // TimeDateStamp
        b.extend_from_slice(&[0u8; 8]);
        b.extend_from_slice(&240u16.to_le_bytes()); // SizeOfOptionalHeader
        b.extend_from_slice(&[0u8; 2]);
        let mut opt = vec![0u8; 240];
        opt[56..60].copy_from_slice(&0x0002_0000u32.to_le_bytes()); // SizeOfImage
        b.extend_from_slice(&opt);
        for s in sections {
            let mut h = vec![0u8; 40];
            h[..8].copy_from_slice(&s[..]);
            b.extend_from_slice(&h);
        }
        b.extend_from_slice(tail);
        b
    }

    /// `b` (a [`pe`] image) with section `i`'s raw data at `at`, `size` bytes: where the
    /// section ends in the file ([`PeHeader::image_end`]).
    fn raw(mut b: Vec<u8>, i: usize, at: u32, size: u32) -> Vec<u8> {
        let h = 0x80 + 24 + 240 + i * 40;
        b[h + 16..h + 20].copy_from_slice(&size.to_le_bytes());
        b[h + 20..h + 24].copy_from_slice(&at.to_le_bytes());
        b
    }

    use super::test_pe::{X64, X86, image, importing};
    use wtm_model::GfxApi::{D3d9, D3d10, D3d11, D3d12, OpenGl, Vulkan};

    /// No DLL beside the exe names an API.
    fn none(_: Bitness) -> Siblings {
        Siblings::default()
    }

    fn apis(s: &ExeScan) -> Vec<GfxApi> {
        s.profile.apis.iter().copied().collect()
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn paths(found: &Siblings) -> Vec<&str> {
        found.dlls.iter().map(|d| d.path.as_str()).collect()
    }

    #[test]
    fn sniff_finds_apis_bitness_and_drm() {
        let s = sniff(
            &pe(
                0x8664,
                &[b".text\0\0\0"],
                b"\0D3D11.DLL\0d3dcompiler_47.dll\0",
            ),
            &[],
            none,
        )
        .unwrap();
        assert_eq!(apis(&s), [GfxApi::D3d11]);
        assert_eq!(s.api_from, ApiEvidence::Exe);
        assert_eq!(s.profile.bitness, Some(Bitness::X64));
        assert_eq!(s.profile.drm, Some(DrmKind::None));
        assert_eq!(
            s.pe_stamp,
            Some(PeStamp {
                time_date_stamp: 0x5f00_0000,
                size_of_image: 0x0002_0000
            })
        );
        // UTF-16 names, 32-bit, a SteamStub `.bind` section, Unity beside it.
        let wide: Vec<u8> = "opengl32.dll".bytes().flat_map(|c| [c, 0]).collect();
        let s = sniff(
            &pe(0x014c, &[b".text\0\0\0", b".bind\0\0\0"], &wide),
            &["unityplayer.dll".into(), "steam_api.dll".into()],
            none,
        )
        .unwrap();
        assert_eq!(apis(&s), [GfxApi::OpenGl]);
        assert_eq!(s.profile.bitness, Some(Bitness::X86));
        assert_eq!(s.profile.drm, Some(DrmKind::SteamStub));
        assert_eq!(s.profile.engine.as_deref(), Some("unity"));
        // Names are matched whole: `xd3d9.dll` is not D3D9; `d3d10core.dll` is not D3D10.
        let s = sniff(
            &pe(0x8664, &[], b"xd3d9.dll d3d10core.dll steam_api64.dll"),
            &[],
            none,
        )
        .unwrap();
        assert!(s.profile.apis.is_empty());
        assert_eq!(s.profile.drm, Some(DrmKind::Steamworks));
    }

    /// Fallout Shelter's shape: the stub imports `UnityPlayer.dll` and `KERNEL32` only.
    #[test]
    fn sniff_gives_a_unity_stub_d3d11_and_nothing_else_a_guess() {
        let stub = pe(
            0x8664,
            &[b".text\0\0\0"],
            b"\0UnityPlayer.dll\0KERNEL32.dll\0",
        );
        let unity = ["unityplayer.dll".to_owned()];
        let s = sniff(&stub, &unity, none).unwrap();
        assert_eq!(s.profile.engine.as_deref(), Some("unity"));
        assert_eq!(
            s.api_from,
            ApiEvidence::UnityDefault,
            "a default, so `game explain` does not call it scanned"
        );
        assert_eq!(
            s.api_origin(&[], &[]),
            Origin::new("scan", "unity-stub-default")
        );
        assert_eq!(apis(&s), [GfxApi::D3d11]);
        // What the exe does name wins, and nothing beside it is read for it.
        let gl = pe(0x8664, &[], b"\0opengl32.dll\0");
        let s = sniff(&gl, &unity, |_| panic!("the exe names an API")).unwrap();
        assert_eq!(s.api_from, ApiEvidence::Exe);
        assert_eq!(s.api_origin(&[], &[]), Origin::new("scan", "apis"));
        assert_eq!(apis(&s), [GfxApi::OpenGl]);
        // The DLLs beside a Unity stub are plugins: not read for its API.
        let s = sniff(&stub, &unity, |_| panic!("a Unity stub's plugins are read")).unwrap();
        assert_eq!(apis(&s), [GfxApi::D3d11]);
        assert_eq!(s.api_from, ApiEvidence::UnityDefault);
        // The same stub without `UnityPlayer.dll` beside it is not known to be Unity: a DLL
        // beside it that names an API is evidence, and without one there is no API.
        let render = |b| {
            assert_eq!(b, Bitness::X64);
            Siblings {
                dlls: vec![SiblingDll {
                    path: "GameRender.dll".into(),
                    apis: [D3d12].into_iter().collect(),
                }],
                truncated: false,
            }
        };
        let s = sniff(&stub, &[], render).unwrap();
        assert_eq!(apis(&s), [D3d12]);
        assert_eq!(s.api_from, ApiEvidence::Sibling("GameRender.dll".into()));
        assert_eq!(
            s.api_origin(&[], &[]),
            Origin::new("scan", "sibling-dlls:GameRender.dll")
        );
        assert_eq!(s.profile.engine, None);
        let s = sniff(&stub, &[], none).unwrap();
        assert_eq!(s.api_from, ApiEvidence::Exe);
        assert!(apis(&s).is_empty());
    }

    #[test]
    fn single_api_dlls_decide_and_the_highest_api_wins() {
        let dll = |path: &str, apis: &[GfxApi]| SiblingDll {
            path: path.into(),
            apis: apis.iter().copied().collect(),
        };
        let all = |dlls: &[SiblingDll]| Siblings {
            dlls: dlls.to_vec(),
            truncated: false,
        };
        let some = |dlls: &[SiblingDll]| Siblings {
            dlls: dlls.to_vec(),
            truncated: true,
        };
        assert_eq!(sibling_api(&all(&[])), None);
        // Alien Swarm: `shaderapidx10.dll` links D3D10 and D3D9, `shaderapidx9.dll` D3D9 only.
        let swarm = [
            dll("bin/shaderapidx10.dll", &[D3d10, D3d9]),
            dll("bin/shaderapidx9.dll", &[D3d9]),
        ];
        assert_eq!(
            sibling_api(&all(&swarm)),
            Some((D3d9, "bin/shaderapidx9.dll"))
        );
        // Multi-API DLLs alone: the highest API, from the first DLL that names it.
        let multi = [
            dll("a.dll", &[D3d9, OpenGl]),
            dll("b.dll", &[D3d11, OpenGl]),
            dll("c.dll", &[D3d11]),
        ];
        assert_eq!(sibling_api(&all(&multi[..2])), Some((D3d11, "b.dll")));
        assert_eq!(sibling_api(&all(&multi)), Some((D3d11, "c.dll")));
        // Single-API DLLs: the highest API, from the first DLL that names it.
        let single = [
            dll("gl.dll", &[OpenGl]),
            dll("vk.dll", &[Vulkan]),
            dll("d3d9a.dll", &[D3d9]),
            dll("d3d9b.dll", &[D3d9]),
        ];
        assert_eq!(sibling_api(&all(&single)), Some((D3d9, "d3d9a.dll")));
        assert_eq!(sibling_api(&all(&single[..2])), Some((OpenGl, "gl.dll")));
        // A look cut short (Alien Swarm's read stopping after `shaderapidx10.dll`): an unread
        // single-API DLL could outrank a multi-API one, so it decides nothing; a single-API DLL
        // that was read still does.
        assert_eq!(sibling_api(&some(&swarm[..1])), None);
        assert_eq!(sibling_api(&some(&multi[..2])), None);
        assert_eq!(
            sibling_api(&some(&swarm)),
            Some((D3d9, "bin/shaderapidx9.dll"))
        );
    }

    #[test]
    fn the_fixture_images_are_read_as_a_linker_writes_them() {
        for (machine, bitness) in [(X64, Bitness::X64), (X86, Bitness::X86)] {
            let bytes = importing(machine, &["KERNEL32.dll", "d3d9.dll"]);
            let pe = wtm_pe::parse_pe_links(&bytes).unwrap();
            assert_eq!(pe.machine.bitness(), Some(bitness));
            assert_eq!(
                pe.imports.iter().map(String::as_str).collect::<Vec<_>>(),
                ["d3d9.dll", "kernel32.dll"]
            );
            assert!(pe.delay_imports.is_empty());
            let bytes = image(machine, &["KERNEL32.dll"], &["d3d9.dll", "dxva2.dll"]);
            let pe = wtm_pe::parse_pe_links(&bytes).unwrap();
            assert_eq!(pe.machine.bitness(), Some(bitness));
            assert_eq!(
                pe.imports.iter().map(String::as_str).collect::<Vec<_>>(),
                ["kernel32.dll"]
            );
            assert_eq!(
                pe.delay_imports
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                ["d3d9.dll", "dxva2.dll"]
            );
            let s = sniff(&importing(machine, &["KERNEL32.dll"]), &[], none).unwrap();
            assert!(s.profile.apis.is_empty());
            assert_eq!(s.profile.bitness, Some(bitness));
        }
    }

    /// Alien Swarm's shape (steam:630): a 32-bit stub that imports `KERNEL32` and `USER32`, and
    /// the engine in `bin/`, where `shaderapidx9.dll` links D3D9, `shaderapidx10.dll` D3D10 and
    /// D3D9, and `engine.dll` and `launcher.dll` no API.
    #[test]
    fn a_stub_takes_d3d9_from_its_bin_folder() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(
            r,
            "swarm.exe",
            &importing(X86, &["KERNEL32.dll", "USER32.dll"]),
        );
        // Another program, not a DLL: not read.
        put(r, "srcds.exe", &importing(X86, &["d3d11.dll"]));
        put(
            r,
            "bin/engine.dll",
            &importing(X86, &["KERNEL32.dll", "tier0.dll", "steam_api.dll"]),
        );
        put(r, "bin/launcher.dll", &importing(X86, &["USER32.dll"]));
        put(
            r,
            "bin/shaderapidx10.dll",
            &importing(X86, &["d3d10.dll", "d3d9.dll", "d3dx10_33.dll", "dxgi.dll"]),
        );
        put(
            r,
            "bin/shaderapidx9.dll",
            &importing(X86, &["KERNEL32.dll", "d3d9.dll"]),
        );
        // Not a PE: passed over, the scan goes on.
        put(r, "bin/broken.dll", b"MZ not really");
        let exe = r.join("swarm.exe");
        let found = sibling_dlls(&exe, Bitness::X86, SiblingLimits::DEFAULT);
        assert_eq!(
            paths(&found),
            ["bin/shaderapidx10.dll", "bin/shaderapidx9.dll"]
        );
        assert!(!found.truncated);
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d9]);
        assert_eq!(s.profile.bitness, Some(Bitness::X86));
        assert_eq!(
            s.api_from,
            ApiEvidence::Sibling("bin/shaderapidx9.dll".into()),
            "evidence, not a default"
        );
        assert_eq!(
            s.api_origin(&[], &[]),
            Origin::new("scan", "sibling-dlls:bin/shaderapidx9.dll")
        );
    }

    /// An x64 stub with its renderer beside it in the exe's own folder.
    #[test]
    fn a_stub_takes_d3d11_from_a_dll_beside_it() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(
            r,
            "Game.exe",
            &importing(X64, &["KERNEL32.dll", "Engine.dll"]),
        );
        put(
            r,
            "Engine.dll",
            &importing(X64, &["KERNEL32.dll", "Render.dll"]),
        );
        put(
            r,
            "Render.dll",
            &importing(X64, &["d3d11.dll", "dxgi.dll", "d3dcompiler_47.dll"]),
        );
        // A wrapper beside the game (named like the API it stands in for) imports its own.
        put(r, "d3d9.dll", &importing(X64, &["vulkan-1.dll"]));
        put(r, "dxgi.dll", &importing(X64, &["d3d12.dll"]));
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(apis(&s), [D3d11]);
        assert_eq!(s.api_from, ApiEvidence::Sibling("Render.dll".into()));
        // The exe's own API wins over every DLL beside it.
        put(
            r,
            "Game.exe",
            &importing(X64, &["KERNEL32.dll", "OPENGL32.dll"]),
        );
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(apis(&s), [OpenGl]);
        assert_eq!(s.api_from, ApiEvidence::Exe);
    }

    /// Fallout Shelter's folder (steam:588430): a Unity stub, `UnityPlayer.dll` (D3D11 and OpenGL
    /// side by side) and an embedded browser, ZFBrowser: its CEF build `zf_cef.dll` delay-imports
    /// `d3d9.dll` (the real one is 70 MB, this one is small, so the size limit plays no part), and
    /// its ANGLE `libGLESv2.dll` imports `d3d9.dll`. None of them is the title's renderer: a Unity
    /// stub takes the Unity default and reads no DLL beside it, and the browser's DLLs are not
    /// read beside any other stub either.
    #[test]
    fn a_unity_stub_keeps_its_default_whatever_its_plugins_link() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(
            r,
            "FalloutShelter.exe",
            &importing(X64, &["KERNEL32.dll", "UnityPlayer.dll"]),
        );
        let player = importing(X64, &["d3d11.dll", "dxgi.dll", "OPENGL32.dll"]);
        put(r, "UnityPlayer.dll", &player);
        put(r, "libEGL.dll", &importing(X64, &["libGLESv2.dll"]));
        put(
            r,
            "libGLESv2.dll",
            &importing(X64, &["d3d9.dll", "USER32.dll"]),
        );
        let cef = image(
            X64,
            &["KERNEL32.dll", "ADVAPI32.dll"],
            &[
                "dbghelp.dll",
                "USER32.dll",
                "mf.dll",
                "d3d9.dll",
                "dxva2.dll",
            ],
        );
        assert!(cef.len() < 64 * 1024);
        put(r, "zf_cef.dll", &cef);
        put(r, "d3dcompiler_47.dll", &importing(X64, &["KERNEL32.dll"]));
        put(
            r,
            "widevinecdmadapter.dll",
            &importing(X64, &["KERNEL32.dll", "widevinecdm.dll"]),
        );
        let exe = r.join("FalloutShelter.exe");
        let found = sibling_dlls(&exe, Bitness::X64, SiblingLimits::DEFAULT);
        assert_eq!(found, Siblings::default(), "ANGLE and CEF are not read");
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d11]);
        assert_eq!(s.api_from, ApiEvidence::UnityDefault);
        assert_eq!(s.profile.engine.as_deref(), Some("unity"));
        // A plugin under a name no list knows, delay-importing D3D9 alone, as `zf_cef.dll` does:
        // it would be read beside another stub, but not beside a Unity one.
        put(
            r,
            "ZFEmbedWeb.dll",
            &image(X64, &["KERNEL32.dll"], &["d3d9.dll"]),
        );
        assert_eq!(
            paths(&sibling_dlls(&exe, Bitness::X64, SiblingLimits::DEFAULT)),
            ["ZFEmbedWeb.dll"]
        );
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d11]);
        assert_eq!(s.api_from, ApiEvidence::UnityDefault);
        // Without `UnityPlayer.dll` it is not a Unity stub: no default, and the DLLs beside it
        // are read (the plugin's D3D9 is then evidence).
        std::fs::remove_file(r.join("UnityPlayer.dll")).unwrap();
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d9]);
        assert_eq!(s.api_from, ApiEvidence::Sibling("ZFEmbedWeb.dll".into()));
        assert_eq!(s.profile.engine, None);
        std::fs::remove_file(r.join("ZFEmbedWeb.dll")).unwrap();
        let s = scan_exe(&exe).unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(s.api_from, ApiEvidence::Exe);
    }

    #[test]
    fn embedded_browsers_are_passed_over_by_name() {
        for name in [
            "libcef.dll",
            "zf_cef.dll",
            "cef.dll",
            "my-cef.dll",
            "libGLESv2.dll",
        ] {
            assert!(passed_over(&name.to_ascii_lowercase()), "{name}");
        }
        // `cef` as a word of the name, not anywhere in it.
        for name in ["faceffects.dll", "cefsharp.core.dll", "render.dll"] {
            assert!(!passed_over(name), "{name}");
        }
    }

    /// A 32-bit stub loads 32-bit DLLs only, and `bin/` is found in any case.
    #[test]
    fn a_32_bit_stub_reads_only_32_bit_dlls() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "game.exe", &importing(X86, &["KERNEL32.dll"]));
        put(r, "render64.dll", &importing(X64, &["d3d11.dll"]));
        put(r, "Bin/render32.dll", &importing(X86, &["d3d8.dll"]));
        let s = scan_exe(&r.join("game.exe")).unwrap();
        assert_eq!(apis(&s), [GfxApi::D3d8]);
        assert_eq!(s.profile.bitness, Some(Bitness::X86));
        assert_eq!(s.api_from, ApiEvidence::Sibling("Bin/render32.dll".into()));
        // The same folder gives a 64-bit exe the x64 DLL's API.
        put(r, "game.exe", &importing(X64, &["KERNEL32.dll"]));
        let s = scan_exe(&r.join("game.exe")).unwrap();
        assert_eq!(apis(&s), [D3d11]);
        assert_eq!(s.api_from, ApiEvidence::Sibling("render64.dll".into()));
    }

    /// The checked-in mingw image (`wtm-pe`'s scan fixture: `ddraw.dll` imported, `d3d9.dll`
    /// delay-imported) as a DLL in `bin/`: both tables count, and D3D9 is the higher API.
    #[test]
    fn a_real_mingw_image_beside_a_stub() {
        let fixture = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wtm-pe/tests/fixtures/scanfix/scanfix32.exe"),
        )
        .unwrap();
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "game.exe", &importing(X86, &["KERNEL32.dll"]));
        put(r, "bin/render.dll", &fixture);
        let found = sibling_dlls(&r.join("game.exe"), Bitness::X86, SiblingLimits::DEFAULT);
        assert_eq!(paths(&found), ["bin/render.dll"]);
        assert_eq!(
            found.dlls[0].apis,
            [D3d9, GfxApi::Ddraw].into_iter().collect::<BTreeSet<_>>()
        );
        let s = scan_exe(&r.join("game.exe")).unwrap();
        assert_eq!(apis(&s), [D3d9]);
    }

    #[test]
    fn the_look_beside_the_exe_is_bounded() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let exe = r.join("game.exe");
        put(r, "game.exe", &importing(X64, &["KERNEL32.dll"]));
        let small = importing(X64, &["KERNEL32.dll"]);
        put(r, "a.dll", &small);
        put(r, "b.dll", &importing(X64, &["d3d11.dll"]));
        let mut big = importing(X64, &["d3d12.dll"]);
        big.resize(4 * small.len(), 0);
        put(r, "big.dll", &big);
        // After `big.dll` in name order, and as small as `a.dll`.
        let c = importing(X64, &["d3d9.dll"]);
        assert_eq!(c.len(), small.len());
        put(r, "c.dll", &c);
        // Runtimes, redistributables and middleware are not read; nor other subfolders.
        put(r, "msvcp140.dll", &importing(X64, &["d3d12.dll"]));
        put(r, "D3DX9_43.dll", &importing(X64, &["d3d9.dll"]));
        put(r, "libcef.dll", &importing(X64, &["d3d11.dll"]));
        put(
            r,
            "Plugins/x86_64/render.dll",
            &importing(X64, &["d3d12.dll"]),
        );
        // The DLLs that name an API, and whether the look was cut short.
        let read = |limits: SiblingLimits| {
            let found = sibling_dlls(&exe, Bitness::X64, limits);
            let dlls: Vec<String> = found.dlls.into_iter().map(|d| d.path).collect();
            (dlls, found.truncated)
        };
        let all = SiblingLimits::DEFAULT;
        assert_eq!(
            read(all),
            (
                vec!["b.dll".into(), "big.dll".into(), "c.dll".into()],
                false
            )
        );
        let small_len = small.len() as u64;
        // A DLL above the size bound is passed over, and the ones after it still count.
        let file_bytes = 2 * small_len;
        assert_eq!(
            read(SiblingLimits { file_bytes, ..all }),
            (vec!["b.dll".into(), "c.dll".into()], true)
        );
        // The file count stops the look (a.dll is read first and names nothing).
        let files = |files| read(SiblingLimits { files, ..all });
        assert_eq!(files(1), (vec![], true));
        assert_eq!(files(2), (vec!["b.dll".into()], true));
        assert_eq!(files(3), (vec!["b.dll".into(), "big.dll".into()], true));
        assert_eq!(files(4), read(all), "exactly enough is not cut short");
        // So does the byte budget: `big.dll` would pass it, so neither it nor `c.dll` (which
        // would still fit) is read.
        let total_bytes = 3 * small_len;
        assert_eq!(
            read(SiblingLimits { total_bytes, ..all }),
            (vec!["b.dll".into()], true)
        );
        let total_bytes = 7 * small_len;
        assert_eq!(read(SiblingLimits { total_bytes, ..all }), read(all));
        // And a folder with more entries than the bound (which of them were listed is up to
        // the file system).
        assert!(read(SiblingLimits { entries: 2, ..all }).1);
        assert!(!read(SiblingLimits { entries: 10, ..all }).1);
    }

    /// The match the scan made before it streamed (whole buffer, lowercased, every name in turn),
    /// kept as the reference [`Names::look`] must equal.
    fn reference(hay: &[u8]) -> Names {
        let lower = hay.to_ascii_lowercase();
        let boundary =
            |b: Option<&u8>| b.is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_'));
        let contains = |needle: &str| {
            let n = needle.as_bytes();
            let wide: Vec<u8> = n.iter().flat_map(|c| [*c, 0]).collect();
            lower
                .windows(n.len())
                .enumerate()
                .any(|(i, w)| w == n && boundary(i.checked_sub(1).and_then(|j| lower.get(j))))
                || lower.windows(wide.len()).enumerate().any(|(i, w)| {
                    w == wide.as_slice() && boundary(i.checked_sub(2).and_then(|j| lower.get(j)))
                })
        };
        Names {
            dlls: API_DLLS
                .iter()
                .map(|(d, _)| *d)
                .chain(STEAM_API_DLLS)
                .filter(|d| contains(d))
                .collect(),
            rendering_driver: hay
                .windows(RENDERING_DRIVER.len())
                .any(|w| w == RENDERING_DRIVER.as_bytes()),
        }
    }

    /// The names `bytes` streams to through windows of `size` bytes.
    fn streamed(bytes: &[u8], size: usize) -> Names {
        let read_err = |e: std::io::Error| CoreError::internal(e.to_string());
        stream(bytes, size, read_err, |_| Ok(((), u64::MAX)))
            .unwrap()
            .1
    }

    /// CCR-3.6-3: the streamed match is the whole-buffer one wherever the windows cut. Names in
    /// any case, 8-bit and UTF-16, behind a letter, a digit, `_` or a separator, across the edges
    /// of windows down to `SCAN_CARRY + 1` bytes, in noise full of the anchors (`.`, `-`).
    #[test]
    fn the_streamed_names_are_the_whole_buffers_wherever_the_windows_cut() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut rand = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let names: Vec<&str> = API_DLLS
            .iter()
            .map(|(d, _)| *d)
            .chain(STEAM_API_DLLS)
            .chain([
                RENDERING_DRIVER,
                "d3d10core.dll",
                "--rendering",
                "steam_api6.dll",
            ])
            .collect();
        let before = [b'x', b'Q', b'7', b'_', 0, b' ', b'/', b'.', b'-'];
        let mut hits = BTreeSet::new();
        for _ in 0..300 {
            let len = 200 + rand(1800);
            let mut bytes: Vec<u8> = (0..len)
                .map(|_| match rand(10) {
                    0 => b'.',
                    1 => b'-',
                    2 => b'd',
                    3 => b'L',
                    4 | 5 => 0,
                    _ => rand(256) as u8,
                })
                .collect();
            for _ in 0..1 + rand(10) {
                let name = names[rand(names.len())];
                let mut s: Vec<u8> = name
                    .bytes()
                    .map(|c| {
                        if rand(4) == 0 {
                            c.to_ascii_uppercase()
                        } else {
                            c
                        }
                    })
                    .collect();
                let wide = rand(3) == 0;
                if wide {
                    s = s.iter().flat_map(|c| [*c, 0]).collect();
                }
                let at = rand(len - s.len() - 2);
                bytes[at] = before[rand(before.len())];
                let from = if wide { at + 2 } else { at + 1 };
                if wide {
                    bytes[at + 1] = 0;
                }
                bytes[from..from + s.len()].copy_from_slice(&s);
            }
            // At the very start too: nothing before it is a boundary.
            if rand(4) == 0 {
                bytes[..9].copy_from_slice(b"d3d11.dll");
            }
            let want = reference(&bytes);
            hits.extend(want.dlls.iter().copied());
            assert_eq!(Names::of(&bytes), want);
            for size in [SCAN_CARRY + 1, SCAN_CARRY + 7, 97, 256, 4096] {
                assert_eq!(streamed(&bytes, size), want, "windows of {size} bytes");
            }
        }
        assert_eq!(
            hits.len(),
            API_DLLS.len() + STEAM_API_DLLS.len(),
            "{hits:?}"
        );
    }

    /// A name whose boundary byte is the last one before a window starts: `xd3d10.dll` stays a
    /// longer name, not D3D10, in the window that sees `d3d10.dll` from its first byte.
    #[test]
    fn a_window_start_is_not_a_name_boundary() {
        let size = 200;
        let mut bytes = vec![0u8; 3 * size];
        // Window 1 starts at `size - SCAN_CARRY`.
        let start = size - SCAN_CARRY;
        bytes[start - 1] = b'x';
        bytes[start..start + 9].copy_from_slice(b"d3d10.dll");
        // And the same in UTF-16, where the boundary is two bytes before the name.
        let start = 2 * size - SCAN_CARRY;
        bytes[start - 2] = b'_';
        let wide: Vec<u8> = "ddraw.dll".bytes().flat_map(|c| [c, 0]).collect();
        bytes[start..start + wide.len()].copy_from_slice(&wide);
        assert_eq!(reference(&bytes), Names::default());
        assert_eq!(streamed(&bytes, size), Names::default());
        // Without the letter in front, each is a name.
        bytes[size - SCAN_CARRY - 1] = b' ';
        bytes[2 * size - SCAN_CARRY - 2] = b' ';
        let both = Names {
            dlls: ["d3d10.dll", "ddraw.dll"].into_iter().collect(),
            rendering_driver: false,
        };
        assert_eq!(reference(&bytes), both);
        assert_eq!(streamed(&bytes, size), both);
    }

    /// Writes a sparse file of `len` bytes: `head` at 0, then each `(offset, bytes)`.
    fn sparse(path: &Path, len: u64, head: &[u8], at: &[(u64, Vec<u8>)]) {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(head).unwrap();
        for (offset, bytes) in at {
            f.seek(SeekFrom::Start(*offset)).unwrap();
            f.write_all(bytes).unwrap();
        }
        f.set_len(len).unwrap();
    }

    /// CCR-3.6-3: a 200 MB exe (sparse, built here) whose names all lie past the 64 MiB the scan
    /// used to read, in a section that ends at 190 MB: Godot 4.7.2's at their measured offsets
    /// (`vulkan-1.dll` at 117,034,958 … `dxgi.dll` at 179,988,036), and more across the edges of
    /// [`SCAN_WINDOW`]s, 8-bit and UTF-16. Every one is found; a name cut by a window's start is
    /// not a false one; a name in the overlay after the section is not read.
    #[test]
    fn the_scan_reads_every_section_through_a_bounded_window() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("big.exe");
        let w = SCAN_WINDOW as u64;
        let carry = SCAN_CARRY as u64;
        let narrow = |s: &str| format!("\0{s}\0").into_bytes();
        let wide = |s: &str| {
            let mut b = vec![b' ', 0];
            b.extend(s.bytes().flat_map(|c| [c, 0]));
            b.extend([0, 0]);
            b
        };
        let at = [
            (117_034_958 - 1, narrow("vulkan-1.dll")),
            (117_104_190 - 1, narrow("opengl32.dll")),
            (118_696_838 - 1, narrow("D3D12.dll")),
            (131_629_068 - 1, narrow("d3d11.dll")),
            (179_988_036 - 1, narrow("dxgi.dll")),
            // `.dll` across the end of a window, and a UTF-16 stem across another.
            (20 * w - 6, narrow("d3d9.dll")),
            (30 * w - 7, wide("DDraw.dll")),
            // Steamworks across a window's end.
            (40 * w - 9, narrow("steam_api64.dll")),
            // `d3d10.dll` seen from a window's first byte, behind a letter: no name.
            (45 * w - carry - 1, b"xd3d10.dll".to_vec()),
            // In the overlay, past the section's end: not read.
            (190_000_100, narrow("d3d8.dll")),
        ];
        let head = raw(
            pe(0x8664, &[b".rdata\0\0"], b""),
            0,
            0x200,
            190_000_000 - 0x200,
        );
        sparse(&exe, 200_000_000, &head, &at);
        let started = std::time::Instant::now();
        let s = scan_exe(&exe).unwrap();
        eprintln!("scan of a 200 MB sparse exe: {:?}", started.elapsed());
        assert_eq!(
            apis(&s),
            [D3d12, D3d11, D3d9, GfxApi::Ddraw, OpenGl, Vulkan],
            "past 64 MiB, in the section; not D3D8 from the overlay"
        );
        assert_eq!(s.api_from, ApiEvidence::Exe);
        assert_eq!(s.profile.drm, Some(DrmKind::Steamworks));
        assert_eq!(s.profile.bitness, Some(Bitness::X64));
    }

    /// Godot 4 (CCR-3.6-3, WP-4.1 task 13): an exe that names Godot 4's `--rendering-driver`
    /// switch gets no API from the DLL names in it, however many it names (`d3d11.dll` included),
    /// and reads no DLL beside it; its launch's arguments give it one. Godot 4.7.2 names the
    /// switch at 108,650,104, before its API names; a Godot 3 build (`--video-driver`) keeps the
    /// API it names.
    #[test]
    fn a_godot_4_build_takes_no_api_from_the_dlls_it_names() {
        let godot = pe(
            0x8664,
            &[b".text\0\0\0"],
            b"\0--rendering-driver <driver>\0vulkan-1.dll\0opengl32.dll\0D3D12.dll\0d3d11.dll\0dxgi.dll\0",
        );
        let s = sniff(&godot, &[], |_| {
            panic!("a Godot 4 build reads no DLL beside it")
        })
        .unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(s.api_from, ApiEvidence::RenderingDriver);
        assert!(s.api_from_args());
        // Its origin names the list the driver came from (review item 5).
        let args = |a: &[&str]| a.iter().map(|x| (*x).to_owned()).collect::<Vec<String>>();
        let d3d12 = args(&["--rendering-driver", "d3d12"]);
        assert_eq!(
            s.api_origin(&d3d12, &[]),
            Origin::new("entry.args", "--rendering-driver")
        );
        assert_eq!(
            s.api_origin(&args(&["--path", "."]), &d3d12),
            Origin::new("launch.args", "--rendering-driver")
        );
        assert_eq!(
            s.api_origin(&d3d12, &args(&["--rendering-driver", "vulkan"])),
            Origin::new("launch.args", "--rendering-driver")
        );
        assert_eq!(s.profile.engine, None);
        // Not the switch: Godot 3's `--video-driver`, or the switch in another case.
        for other in [
            &b"--video-driver"[..],
            b"--RENDERING-DRIVER",
            b"-rendering-driver",
        ] {
            let mut tail = other.to_vec();
            tail.extend_from_slice(b"\0opengl32.dll\0");
            let s = sniff(&pe(0x8664, &[], &tail), &[], none).unwrap();
            assert_eq!(apis(&s), [OpenGl], "{}", String::from_utf8_lossy(other));
            assert!(!s.api_from_args());
        }
        // In a large exe, past 64 MiB and across a window's end, as the streamed scan reads it.
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("Godot_v4.7.2-stable_win64.exe");
        let w = SCAN_WINDOW as u64;
        let rdata = u32::try_from(27 * w).unwrap() - 0x200;
        sparse(
            &exe,
            27 * w,
            &raw(pe(0x8664, &[b".rdata\0\0"], b""), 0, 0x200, rdata),
            &[
                (26 * w - 5, b"\0--rendering-driver <driver>\0".to_vec()),
                (
                    26 * w + 100,
                    b"\0vulkan-1.dll\0d3d11.dll\0D3D12.dll\0".to_vec(),
                ),
            ],
        );
        let s = scan_exe(&exe).unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(s.api_from, ApiEvidence::RenderingDriver);
    }

    #[test]
    fn launch_driver_reads_the_last_driver_godot_reads() {
        let strings = |a: &[&str]| a.iter().map(|x| (*x).to_owned()).collect::<Vec<String>>();
        let api = |args: &[&str]| launch_driver(&[], &strings(args)).map(|(api, _)| api);
        assert_eq!(
            api(&["--path", ".", "--rendering-driver", "d3d12"]),
            Some(D3d12)
        );
        assert_eq!(
            api(&["--rendering-driver", "vulkan", "--windowed"]),
            Some(Vulkan)
        );
        assert_eq!(api(&["--rendering-driver", "opengl3"]), Some(OpenGl));
        // A later one wins (`run -- …` follows the recipe's and the entry's arguments).
        assert_eq!(
            api(&[
                "--rendering-driver",
                "d3d12",
                "--rendering-driver",
                "vulkan"
            ]),
            Some(Vulkan)
        );
        // Godot reads nothing after its user-argument separator, `--` or `++` (review items 2
        // and 8): the e2e benchmark's `-- --run-benchmarks` comes after the driver.
        assert_eq!(
            api(&[
                "--path",
                ".",
                "--rendering-driver",
                "d3d12",
                "--",
                "--rendering-driver",
                "vulkan"
            ]),
            Some(D3d12)
        );
        assert_eq!(
            api(&[
                "--rendering-driver",
                "vulkan",
                "++",
                "--rendering-driver",
                "d3d12"
            ]),
            Some(Vulkan)
        );
        assert_eq!(
            api(&[
                "--rendering-driver",
                "vulkan",
                "--",
                "--run-benchmarks",
                "--save-json"
            ]),
            Some(Vulkan)
        );
        // The argument after the switch is its driver, a separator included, as Godot's parser
        // takes it: the scan goes on after it.
        assert_eq!(
            api(&["--rendering-driver", "--", "--rendering-driver", "vulkan"]),
            Some(Vulkan)
        );
        // None: no switch, no driver after it, a driver not mapped here, another spelling, a
        // switch only after the separator.
        for args in [
            &[][..],
            &["--headless", "--import", "--path", "."],
            &["--rendering-driver"],
            &["--rendering-driver", "opengl3_angle"],
            &["--rendering-driver", "opengl3_es"],
            &["--rendering-driver", "metal"],
            &["--rendering-driver", "D3D12"],
            &["--rendering-driver=d3d12"],
            &[
                "--rendering-driver",
                "vulkan",
                "--rendering-driver",
                "dummy",
            ],
            &["--", "--rendering-driver", "vulkan"],
            &["++", "--rendering-driver", "d3d12"],
        ] {
            assert_eq!(api(args), None, "{args:?}");
        }
        // The program gets the entry's arguments first, then `launch.args`: a later list's driver
        // wins, the list a driver came from is reported, and a separator in the entry's
        // arguments makes all of `launch.args` the project's.
        let entry = strings(&["--path", ".", "--rendering-driver", "d3d12"]);
        assert_eq!(launch_driver(&entry, &[]), Some((D3d12, DriverArgs::Entry)));
        assert_eq!(
            launch_driver(&entry, &strings(&["--windowed"])),
            Some((D3d12, DriverArgs::Entry))
        );
        assert_eq!(
            launch_driver(&entry, &strings(&["--rendering-driver", "vulkan"])),
            Some((Vulkan, DriverArgs::Launch))
        );
        assert_eq!(
            launch_driver(
                &strings(&["--path", ".", "--", "--run-benchmarks"]),
                &strings(&["--rendering-driver", "vulkan"])
            ),
            None
        );
    }

    /// Review item 4: the scan reads an exe as far as its sections go, and never less than the
    /// 64 MiB the scan read before it streamed, so an overlay (an embedded `.pck`, a payload)
    /// is not read to its end on every library listing. A reader of 256 MiB that counts what is
    /// asked of it stands in for the file.
    #[test]
    fn the_scan_stops_at_the_end_of_the_sections_or_64_mib() {
        /// `len` bytes: `head`, then zeros; counts the bytes it hands out.
        struct Counted {
            head: Vec<u8>,
            len: u64,
            at: u64,
        }
        impl Read for Counted {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = usize::try_from((self.len - self.at).min(buf.len() as u64)).unwrap();
                buf[..n].fill(0);
                let at = usize::try_from(self.at).unwrap();
                if let Some(head) = self.head.get(at..) {
                    let m = head.len().min(n);
                    buf[..m].copy_from_slice(&head[..m]);
                }
                self.at += n as u64;
                Ok(n)
            }
        }
        let read_err = |e: std::io::Error| CoreError::internal(e.to_string());
        let mib = 1024 * 1024;
        let read = |sections_end: u32| {
            let head = raw(
                pe(0x8664, &[b".rdata\0\0"], b"\0d3d9.dll\0"),
                0,
                0x200,
                sections_end - 0x200,
            );
            let mut r = Counted {
                head,
                len: 256 * mib,
                at: 0,
            };
            let (header, names) = scan_reader(&mut r, read_err).unwrap();
            assert_eq!(header.image_end, u64::from(sections_end));
            assert!(names.dlls.contains("d3d9.dll"));
            r.at
        };
        assert_eq!(read(80 * 1024 * 1024), 80 * mib, "to the sections' end");
        assert_eq!(read(4096), 64 * mib, "at least 64 MiB");
        assert_eq!(read(64 * 1024 * 1024 + 1), 64 * mib + 1);
        // The largest section's end counts, in any order; one without raw data is 0.
        let two = raw(
            raw(
                pe(
                    0x8664,
                    &[b".text\0\0\0", b".bss\0\0\0\0", b".rsrc\0\0\0"],
                    b"",
                ),
                0,
                0x400,
                90 * 1024 * 1024,
            ),
            2,
            0x200,
            0x200,
        );
        assert_eq!(pe_header(&two).unwrap().image_end, 0x400 + 90 * mib);
        assert_eq!(
            pe_header(&pe(0x8664, &[], b"")).unwrap().image_end,
            0,
            "no section"
        );
        // A file: a name in the overlay within 64 MiB is read, as before; past it, not.
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("payload.exe");
        let head = raw(pe(0x8664, &[b".text\0\0\0"], b""), 0, 0x200, 0x200);
        sparse(
            &exe,
            100 * mib,
            &head,
            &[
                (mib, b"\0opengl32.dll\0".to_vec()),
                (64 * mib + 4096, b"\0d3d11.dll\0".to_vec()),
            ],
        );
        assert_eq!(apis(&scan_exe(&exe).unwrap()), [OpenGl]);
    }

    /// The Ghostrunner Demo's shape (steam:1249200, 2026-11-22): PICS starts the bootstrap
    /// `Ghostrunner.exe`, which names no API; the game is
    /// `Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe`, which names d3d11 (twice),
    /// d3d12, d3d9, OPENGL32, dxgi and steam_api64 in plain text, carries `++UE4+Release-4.24`
    /// and a `.bind` section. The bootstrap gets the shipping exe's APIs with their own origin,
    /// its engine and its DRM; nothing is read beside it.
    #[test]
    fn an_unreal_bootstrap_takes_the_shipping_exes_apis_engine_and_drm() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let shipping = "Ghostrunner/Binaries/Win64/Ghostrunner-Win64-Shipping.exe";
        put(
            r,
            "Ghostrunner.exe",
            &importing(X64, &["KERNEL32.dll", "USER32.dll", "SHELL32.dll"]),
        );
        put(
            r,
            shipping,
            &test_pe::unreal_shipping(
                X64,
                &["KERNEL32.dll", "steam_api64.dll"],
                &[
                    "d3d11.dll",
                    "d3d12.dll",
                    "d3d9.dll",
                    "OPENGL32.dll",
                    "dxgi.dll",
                ],
                "++UE4+Release-4.24",
                true,
            ),
        );
        // A DLL beside the bootstrap that names an API is not what decides.
        put(r, "Overlay.dll", &importing(X64, &["d3d9.dll"]));
        let s = scan_exe(&r.join("Ghostrunner.exe")).unwrap();
        assert_eq!(apis(&s), [D3d12, D3d11, D3d9, OpenGl]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(shipping.into()));
        assert_eq!(
            s.api_origin(&[], &[]),
            Origin::new("scan", format!("engine-exe:{shipping}"))
        );
        assert_eq!(s.profile.engine.as_deref(), Some("unreal4"));
        assert_eq!(
            s.profile.drm,
            Some(DrmKind::SteamStub),
            "the shipping exe's .bind"
        );
        assert_eq!(s.profile.bitness, Some(Bitness::X64));
        // The bootstrap's own stamp stays the build's pin.
        let own = pe_header(&std::fs::read(r.join("Ghostrunner.exe")).unwrap()).unwrap();
        assert_eq!(s.pe_stamp, own.pe_stamp);

        // Without `.bind`, the shipping exe's steam_api64 import is Steamworks.
        put(
            r,
            shipping,
            &test_pe::unreal_shipping(
                X64,
                &["KERNEL32.dll", "steam_api64.dll"],
                &["d3d11.dll"],
                "++UE4+Release-4.24",
                false,
            ),
        );
        let s = scan_exe(&r.join("Ghostrunner.exe")).unwrap();
        assert_eq!(apis(&s), [D3d11]);
        assert_eq!(s.profile.drm, Some(DrmKind::Steamworks));
    }

    /// The repository's mingw-built scan fixture (`wtm-pe`'s `tests/fixtures/scanfix`: a `.bind`
    /// section, `++UE5+Release-5.3`, ddraw with Direct3D GUIDs, a delay-loaded d3d9, a
    /// `vulkan-1.dll` string) as the shipping exe: `wtm_pe::scan`'s own reading of it reaches the
    /// bootstrap, D3D ≤ 7 and UE5 included.
    #[test]
    fn a_ue5_shipping_exe_from_the_scan_fixture() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wtm-pe/tests/fixtures/scanfix/scanfix.exe");
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "Game.exe", &importing(X64, &["KERNEL32.dll"]));
        put(
            r,
            "Game/Binaries/Win64/Game-Win64-Shipping.exe",
            &std::fs::read(fixture).unwrap(),
        );
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(
            apis(&s),
            [D3d9, GfxApi::D3d7, GfxApi::Ddraw, Vulkan],
            "GfxApi order"
        );
        assert_eq!(s.profile.engine.as_deref(), Some("unreal5"));
        assert_eq!(s.profile.drm, Some(DrmKind::SteamStub));
        assert_eq!(
            s.api_origin(&[], &[]),
            Origin::new(
                "scan",
                "engine-exe:Game/Binaries/Win64/Game-Win64-Shipping.exe"
            )
        );
    }

    /// What is not an Unreal bootstrap is scanned as before: no layout, a shipping exe named for
    /// neither the bootstrap nor its project folder, an exe that names its own API, a 32-bit exe
    /// beside a Win64 build. A shipping exe that names no API still gives its engine, and the
    /// DLLs beside the bootstrap are read.
    #[test]
    fn only_an_unreal_layout_makes_a_bootstrap() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let ue4 = |imports: &[&str], delayed: &[&str]| {
            test_pe::unreal_shipping(X64, imports, delayed, "++UE4+Release-4.27", false)
        };
        put(r, "Game.exe", &importing(X64, &["KERNEL32.dll"]));
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(
            (s.api_from.clone(), s.profile.engine.clone()),
            (ApiEvidence::Exe, None)
        );
        assert!(apis(&s).is_empty());
        // A shipping exe named for another project than its folder's is no project's.
        put(
            r,
            "Other/Binaries/Win64/Elsewhere-Win64-Shipping.exe",
            &ue4(&["KERNEL32.dll"], &["d3d11.dll"]),
        );
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(
            (s.api_from.clone(), s.profile.engine.clone()),
            (ApiEvidence::Exe, None)
        );
        assert!(apis(&s).is_empty());
        // An exe that names an API is its own evidence: the shipping exe is not read.
        put(
            r,
            "Game/Binaries/Win64/Game-Win64-Shipping.exe",
            &ue4(&["KERNEL32.dll"], &["d3d12.dll"]),
        );
        put(r, "Gl.exe", &importing(X64, &["opengl32.dll"]));
        put(
            r,
            "Gl/Binaries/Win64/Gl-Win64-Shipping.exe",
            &ue4(&["KERNEL32.dll"], &["d3d12.dll"]),
        );
        let s = scan_exe(&r.join("Gl.exe")).unwrap();
        assert_eq!(apis(&s), [OpenGl]);
        assert_eq!(
            (s.api_from.clone(), s.profile.engine.clone()),
            (ApiEvidence::Exe, None)
        );
        // A 32-bit bootstrap looks for `Win32`, not `Win64`.
        put(r, "Game32/Game32.exe", &importing(X86, &["KERNEL32.dll"]));
        put(
            r,
            "Game32/Game32/Binaries/Win64/Game32-Win64-Shipping.exe",
            &ue4(&["KERNEL32.dll"], &["d3d11.dll"]),
        );
        let s = scan_exe(&r.join("Game32/Game32.exe")).unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(s.profile.engine, None);
        // The Win64 bootstrap of the same tree reads its shipping exe.
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(apis(&s), [D3d12]);
        assert_eq!(s.profile.engine.as_deref(), Some("unreal4"));
        // A shipping exe that names no API gives its engine, and the DLLs beside the bootstrap
        // still decide the API.
        put(
            r,
            "Game/Binaries/Win64/Game-Win64-Shipping.exe",
            &ue4(&["KERNEL32.dll"], &[]),
        );
        put(r, "GameRender.dll", &importing(X64, &["d3d11.dll"]));
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(apis(&s), [D3d11]);
        assert_eq!(s.api_from, ApiEvidence::Sibling("GameRender.dll".into()));
        assert_eq!(s.profile.engine.as_deref(), Some("unreal4"));
        // Without a branch string or a file version, the engine's version is not known: `unreal`,
        // which no engine profile matches.
        put(
            r,
            "Game/Binaries/Win64/Game-Win64-Shipping.exe",
            &importing(X64, &["KERNEL32.dll", "d3d11.dll"]),
        );
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(s.profile.engine.as_deref(), Some("unreal"));
        assert_eq!(
            s.api_from,
            ApiEvidence::EngineExe("Game/Binaries/Win64/Game-Win64-Shipping.exe".into())
        );
    }

    /// Clair Obscur: Expedition 33's shape (steam:1903340, 2026-11-28): PICS starts
    /// `Expedition33_Steam.exe`, which names no API, beside `Engine/` and `Sandfall/`; the game is
    /// `Sandfall/Binaries/Win64/SandFall-Win64-Shipping.exe` (folder and file differ in case),
    /// which names d3d12, d3d11 and dxgi. With no project named like the bootstrap, the one
    /// project beside it is its game; `Engine` is never one; two projects give none; a project
    /// named like the bootstrap is still the one read.
    #[test]
    fn a_bootstrap_named_unlike_its_project_takes_the_one_project_beside_it() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let ue5 = |delayed: &[&str]| {
            test_pe::unreal_shipping(
                X64,
                &["KERNEL32.dll", "steam_api64.dll"],
                delayed,
                "++UE5+Release-5.4",
                false,
            )
        };
        let shipping = "Sandfall/Binaries/Win64/SandFall-Win64-Shipping.exe";
        put(
            r,
            "Expedition33_Steam.exe",
            &importing(X64, &["KERNEL32.dll", "USER32.dll"]),
        );
        put(r, shipping, &ue5(&["d3d12.dll", "d3d11.dll", "dxgi.dll"]));
        // Unreal's own folder is not a project, even with a matching executable in it (counted,
        // it would be a second project and leave none).
        put(
            r,
            "Engine/Binaries/Win64/Engine-Win64-Shipping.exe",
            &ue5(&["d3d9.dll"]),
        );
        put(r, "Engine/Binaries/ThirdParty/readme.txt", b"");
        let exe = r.join("Expedition33_Steam.exe");
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d12, D3d11]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(shipping.into()));
        assert_eq!(
            s.api_origin(&[], &[]),
            Origin::new("scan", format!("engine-exe:{shipping}"))
        );
        assert_eq!(s.profile.engine.as_deref(), Some("unreal5"));
        assert_eq!(s.profile.drm, Some(DrmKind::Steamworks));
        assert_eq!(s.profile.bitness, Some(Bitness::X64));

        // Files and folders without the layout beside it change nothing: a file, a folder with
        // no `Binaries`, a binaries folder whose exe is not named for its project.
        put(r, "Manifest_UFSFiles_Win64.txt", b"");
        put(r, "Docs/readme.txt", b"");
        put(
            r,
            "Tools/Binaries/Win64/Helper.exe",
            &importing(X64, &["d3d9.dll"]),
        );
        assert_eq!(
            scan_exe(&exe).unwrap().api_from,
            ApiEvidence::EngineExe(shipping.into())
        );

        // A second project (its exe in lower case): neither is read, nothing is guessed.
        put(
            r,
            "Other/Binaries/Win64/other-win64-shipping.exe",
            &ue5(&["d3d11.dll"]),
        );
        let s = scan_exe(&exe).unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(
            (s.api_from.clone(), s.profile.engine.clone()),
            (ApiEvidence::Exe, None)
        );
        assert_eq!(
            unreal_engine_exe(&exe, Bitness::X64, MAX_ENGINE_EXE_BYTES),
            None
        );

        // A project named like the bootstrap is read first, whatever is beside it.
        let own = "Expedition33_Steam/Binaries/Win64/Expedition33_Steam-Win64-Shipping.exe";
        put(r, own, &ue5(&["vulkan-1.dll"]));
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [Vulkan]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(own.into()));
    }

    /// The one project beside a bootstrap is looked for at the bootstrap's bitness (a 32-bit
    /// one reads `Win32`), and through no link: a project folder, a `Binaries` folder, a platform
    /// folder or an executable that is a link (here to a tree outside the game folder) is not
    /// followed, so it is not a project (were one followed, two projects would leave none).
    #[test]
    fn the_one_project_beside_a_bootstrap_is_read_at_its_bitness_and_through_no_link() {
        let d = tempfile::tempdir().unwrap();
        let ue4 = |machine: u16, delayed: &[&str]| {
            test_pe::unreal_shipping(
                machine,
                &["KERNEL32.dll"],
                delayed,
                "++UE4+Release-4.27",
                false,
            )
        };
        // A 32-bit bootstrap: a Win64 build is not its game, a Win32 one is.
        let g32 = d.path().join("g32");
        put(&g32, "Launch.exe", &importing(X86, &["KERNEL32.dll"]));
        put(
            &g32,
            "Proj/Binaries/Win64/Proj-Win64-Shipping.exe",
            &ue4(X64, &["d3d12.dll"]),
        );
        let exe = g32.join("Launch.exe");
        let s = scan_exe(&exe).unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(s.profile.engine, None);
        let win32 = "Proj/Binaries/Win32/proj-Win32-Shipping.exe";
        put(&g32, win32, &ue4(X86, &["d3d9.dll"]));
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d9]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(win32.into()));
        assert_eq!(s.profile.engine.as_deref(), Some("unreal4"));
        assert_eq!(s.profile.bitness, Some(Bitness::X86));

        // Links out of the game folder, each the only way to a project of its own.
        let game = d.path().join("game");
        let out = d.path().join("outside");
        put(&game, "Boot.exe", &importing(X64, &["KERNEL32.dll"]));
        for p in ["A", "B", "C"] {
            put(
                &out,
                &format!("{p}/Binaries/Win64/{p}-Win64-Shipping.exe"),
                &ue4(X64, &["d3d11.dll"]),
            );
        }
        let link = |from: &str, to: &str| {
            let at = game.join(from);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(out.join(to), at).unwrap();
        };
        link("A", "A");
        link("B/Binaries", "B/Binaries");
        link("C/Binaries/Win64", "C/Binaries/Win64");
        put(&out, "D.exe", &ue4(X64, &["d3d11.dll"]));
        link("D/Binaries/Win64/D-Win64-Shipping.exe", "D.exe");
        let exe = game.join("Boot.exe");
        let s = scan_exe(&exe).unwrap();
        assert!(apis(&s).is_empty(), "{:?}", s.api_from);
        assert_eq!(s.profile.engine, None);
        // A real project beside the links is the one.
        let real = "Real/Binaries/Win64/Real-Win64-Shipping.exe";
        put(&game, real, &ue4(X64, &["d3d12.dll"]));
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d12]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(real.into()));
    }

    /// Palworld's shape: `Palworld.exe` beside `Engine/` and `Pal/`, its game
    /// `Pal/Binaries/Win64/Palworld-Win64-Shipping.exe`, named for the bootstrap rather than its
    /// folder. In a project folder that name counts as well as the folder's, in any case; projects
    /// are counted, not executables, so one holding both names is one project, read through its
    /// own name, and a second folder holding either gives none. `Engine` is still never one.
    #[test]
    fn a_project_may_name_its_shipping_exe_for_the_bootstrap() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let ue5 = |delayed: &[&str]| {
            test_pe::unreal_shipping(
                X64,
                &["KERNEL32.dll", "steam_api64.dll"],
                delayed,
                "++UE5+Release-5.1",
                false,
            )
        };
        put(r, "Palworld.exe", &importing(X64, &["KERNEL32.dll"]));
        let stems = "Pal/Binaries/Win64/Palworld-Win64-Shipping.exe";
        put(r, stems, &ue5(&["d3d12.dll", "d3d11.dll", "dxgi.dll"]));
        put(
            r,
            "Engine/Binaries/Win64/Palworld-Win64-Shipping.exe",
            &ue5(&["d3d9.dll"]),
        );
        let exe = r.join("Palworld.exe");
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [D3d12, D3d11]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(stems.into()));
        assert_eq!(s.profile.engine.as_deref(), Some("unreal5"));
        assert_eq!(s.profile.drm, Some(DrmKind::Steamworks));

        // Both names in one folder: one project, its own name read.
        let own = "Pal/Binaries/Win64/Pal-Win64-Shipping.exe";
        put(r, own, &ue5(&["vulkan-1.dll"]));
        let s = scan_exe(&exe).unwrap();
        assert_eq!(apis(&s), [Vulkan]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(own.into()));

        // A second folder with the bootstrap's name in other case is a second project: none.
        put(
            r,
            "Mods/Binaries/Win64/PALWORLD-win64-shipping.exe",
            &ue5(&["d3d11.dll"]),
        );
        let s = scan_exe(&exe).unwrap();
        assert!(apis(&s).is_empty());
        assert_eq!(
            (s.api_from.clone(), s.profile.engine.clone()),
            (ApiEvidence::Exe, None)
        );
    }

    /// A listing longer than the entry limit, beside the bootstrap or in a project's platform
    /// folder, picks no project: one left unseen could be the second.
    #[test]
    fn a_listing_past_the_entry_limit_picks_no_project() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let shipping = "Proj/Binaries/Win64/Proj-Win64-Shipping.exe";
        put(r, "Boot.exe", &importing(X64, &["KERNEL32.dll"]));
        put(r, shipping, &importing(X64, &["d3d11.dll"]));
        let pick = |max| unreal_project(r, "Boot", "Win64", max).map(|s| s.rel);
        // Two entries beside the bootstrap (itself and `Proj`), one in the platform folder.
        assert_eq!(pick(2).as_deref(), Some(shipping));
        put(r, "readme.txt", b"");
        assert_eq!(pick(2), None, "three entries beside the bootstrap");
        assert_eq!(pick(3).as_deref(), Some(shipping));
        for f in ["Proj.pdb", "steam_api64.dll", "tbb.dll"] {
            put(r, &format!("Proj/Binaries/Win64/{f}"), b"");
        }
        assert_eq!(pick(3), None, "four entries in the platform folder");
        assert_eq!(pick(4).as_deref(), Some(shipping));
        assert_eq!(
            unreal_project(r, "Boot", "Win64", UNREAL_PROJECT_ENTRIES)
                .map(|s| s.rel)
                .as_deref(),
            Some(shipping)
        );
    }

    /// A folder beside the bootstrap that cannot be read picks no project, like the entry limit:
    /// a project folder that cannot be looked into, a platform folder that cannot be listed, a
    /// platform folder listed whose executable cannot be looked at (the only project read whole
    /// is then not picked either). Each is given back its permissions before the temp dir goes.
    #[test]
    fn an_unreadable_folder_beside_a_bootstrap_picks_no_project() {
        use std::os::unix::fs::PermissionsExt;
        /// Gives the folders back their permissions, a failed assertion included.
        struct Restore(Vec<PathBuf>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for p in &self.0 {
                    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
                }
            }
        }
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let real = "Real/Binaries/Win64/Real-Win64-Shipping.exe";
        put(r, "Boot.exe", &importing(X64, &["KERNEL32.dll"]));
        put(r, real, &importing(X64, &["d3d11.dll"]));
        let locked = r.join("Locked");
        let dark = r.join("Dark/Binaries/Win64");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::create_dir_all(&dark).unwrap();
        let real_bin = r.join("Real/Binaries/Win64");
        let _restore = Restore(vec![locked.clone(), dark.clone(), real_bin.clone()]);
        let chmod =
            |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
        let pick = || unreal_project(r, "Boot", "Win64", UNREAL_PROJECT_ENTRIES).map(|s| s.rel);
        assert_eq!(pick().as_deref(), Some(real));

        chmod(&locked, 0o000).unwrap();
        if std::fs::read_dir(&locked).is_ok() {
            return; // a superuser reads it anyway: nothing to test
        }
        assert_eq!(pick(), None, "a project folder that cannot be looked into");
        let s = scan_exe(&r.join("Boot.exe")).unwrap();
        assert_eq!(s.api_from, ApiEvidence::Exe);
        chmod(&locked, 0o755).unwrap();
        assert_eq!(pick().as_deref(), Some(real));

        chmod(&dark, 0o000).unwrap();
        assert_eq!(pick(), None, "a platform folder that cannot be listed");
        chmod(&dark, 0o755).unwrap();
        assert_eq!(pick().as_deref(), Some(real));

        // Listed but not searchable: the name is seen, the file cannot be looked at, and the
        // project beside it, the only one read whole, is not picked.
        let seen = "Seen/Binaries/Win64/Seen-Win64-Shipping.exe";
        put(r, seen, &importing(X64, &["d3d12.dll"]));
        chmod(&real_bin, 0o444).unwrap();
        assert_eq!(pick(), None, "an executable that cannot be looked at");
        chmod(&real_bin, 0o755).unwrap();
        assert_eq!(pick(), None, "two projects");
    }

    #[test]
    fn an_unreadable_or_oversized_shipping_exe_leaves_the_bootstrap_to_its_siblings() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let shipping = "Game/Binaries/Win64/Game-Win64-Shipping.exe";
        put(r, "Game.exe", &importing(X64, &["KERNEL32.dll"]));
        put(r, "GameRender.dll", &importing(X64, &["d3d11.dll"]));
        let good = test_pe::unreal_shipping(
            X64,
            &["KERNEL32.dll"],
            &["d3d12.dll"],
            "++UE4+Release-4.27",
            true,
        );
        // Not a PE, then a PE cut short: a warning, and the bootstrap still scans, its API from
        // the DLL beside it, with no engine and no SteamStub.
        for bytes in [&b"MZ"[..], &good[..good.len() / 3]] {
            put(r, shipping, bytes);
            let s = scan_exe(&r.join("Game.exe")).unwrap();
            assert_eq!(apis(&s), [D3d11]);
            assert_eq!(s.api_from, ApiEvidence::Sibling("GameRender.dll".into()));
            assert_eq!(s.profile.engine, None);
            assert_eq!(s.profile.drm, Some(DrmKind::None));
        }
        // Written whole, the same path is read again (the answer is kept per file state).
        put(r, shipping, &good);
        let s = scan_exe(&r.join("Game.exe")).unwrap();
        assert_eq!(apis(&s), [D3d12]);
        assert_eq!(s.api_from, ApiEvidence::EngineExe(shipping.into()));
        assert_eq!(s.profile.engine.as_deref(), Some("unreal4"));
        assert_eq!(s.profile.drm, Some(DrmKind::SteamStub));
        let exe = r.join("Game.exe");
        let len = good.len() as u64;
        assert!(unreal_engine_exe(&exe, Bitness::X64, len).is_some());
        // Above the size limit it is not read at all.
        assert_eq!(unreal_engine_exe(&exe, Bitness::X64, len - 1), None);
    }

    #[test]
    fn sniff_refuses_non_pe_and_arm64() {
        assert!(sniff(b"#!/bin/sh\n", &[], none).is_err());
        let e = sniff(&pe(0xaa64, &[], b""), &[], none).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported);
    }

    #[test]
    fn plist_strings() {
        let t = "<dict>\n\t<key>ProductBuildVersion</key>\n\t<string>25G83</string>\n\t<key>ProductVersion</key>\n\t<string>26.6.2</string>\n</dict>";
        assert_eq!(plist_string(t, "ProductVersion"), Some("26.6.2"));
        assert_eq!(plist_string(t, "ProductBuildVersion"), Some("25G83"));
        assert_eq!(plist_string(t, "Nope"), None);
    }

    #[test]
    fn projection_puts_artifacts_at_their_store_roots() {
        let c = catalog().unwrap().catalog();
        let set = installed(Path::new("/d"), c).unwrap();
        let sik = set
            .runtimes
            .iter()
            .find(|r| r.spec.artifact.id.as_str() == "runtime/sikarugir-11.0_1")
            .unwrap();
        assert_eq!(
            sik.root.as_str(),
            "/d/artifacts/runtimes/sikarugir-11.0_1-67e29fb3"
        );
        assert!(sik.requires.0[0].value.starts_with(
            "/d/artifacts/runtimes/gcenx-wine-devel-11.21-9909b486/Wine Devel.app/Contents/Resources/wine/lib:"
        ));
        assert!(
            set.artifacts
                .iter()
                .any(|a| a.root.as_str() == "/d/artifacts/renderers/dxmt-0.80-8f260e36")
        );
        assert!(
            !set.artifacts
                .iter()
                .any(|a| a.artifact.id.as_str() == "renderer/dxvk-3.1.1"),
            "user-fetched archives only once fetched"
        );
    }
}
