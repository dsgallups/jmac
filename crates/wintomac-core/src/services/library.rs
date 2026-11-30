//! Library services: list, details, add, scan, explain, plan (ARCHITECTURE §10, §14, §16.5).
//!
//! Owner: WP-1.3b (Team Graphics B); `game install-from` is WP-4.7's, `game warm` WP-3.2's,
//! learned results WP-4.1's. The user layer (`game_overrides_set`) is WP-4.3's (its task 8).
//!
//! Every launch-shaped answer (`plan`, `game explain`, the renderer chip of `game list`) is the
//! pure planner's: the service gathers `PlanInputs`, asks `wtm_plan::route` for the runtime,
//! lays out the prefix and shim that runtime implies (`g-<slug>-<rt8>`, or the shared scratch
//! prefix `s-exe-<rt8>` for `--exe`; `shims/<slug>-<rt8>.app`), then calls `wtm_plan::plan`. Until
//! WP-4.1 wires the store, scan and host probes (its tasks 8, 10 and 11), the inputs come from
//! [`interim`] (see its table);
//! the config is the resolver's over the compiled recipes (`services::compat::launch_config`),
//! and a game that has a prefix plans on that prefix's bound runtime (`routed_prefix`, §8.5);
//! local games live in the interim [`index`]. `plan`, `explain`, `list` and `get` never
//! write; `game add` writes only the index, and `game remove` the index and the game's shims.
//!
//! **Steam titles** (WP-3.9, [`steam`]): an installed `steam:<appid>` comes from its app manifest
//! in a library folder. The planner routes it (§10.3 rule 1): a title that needs the Windows
//! client (Steamworks/SteamStub by its scan, or a learned/recipe/user `needs_steam_client`) plans
//! into the Steam prefix `steam-local-<rt8>` with the Steam gate, by DOS path on its library
//! letter (`S:\SteamLibrary\steamapps\common\…`); a DRM-free one into its own Scoped `g-<slug>-<rt8>` with
//! `d:` → its install folder. After a `SteamNotReady` outcome, [`reroute_to_steam`] plans the
//! launch into the Steam prefix and records the learned route in the index.
//!
//! **The owned library** (WP-3.1): with a signed-in account `games_list` also has a tile for every
//! owned title that is not installed, `game_get` a page, and both take `MacNative`/`LinuxOnly`
//! from the owned list (`services::steam::manage::owned_titles`: local, no network, no Keychain),
//! so the app's library is `steam library`'s (M3 exit criterion 1).
//!
//! **M4 seams** (contracts C1, C2, C4; pre-declared by Core in Wave 0). This file keeps the call
//! sites and the seams live in their owners' files, so only WP-4.1 edits this one:
//! - the config comes from `compat::launch_config` (with `data`, the learned overlay and the
//!   second pass's facts; `Planned` keeps its `Resolution`), the tile from `compat::rating_for`,
//!   `compat::anticheat_for` and `linux::handler_view`, the page from `compat::flag_views` and
//!   `manage::launch_variants`, the "Why?" values through `compat::explain_values`, and the user
//!   layer from `compat::overrides_get`/`overrides_set` (WP-4.3, WP-4.6);
//! - a Steam title's entry and arguments come from `manage::launch_entry` with the user's
//!   `launch_variant`, every Windows plan gets `controllers::winebus_ops` (WP-4.5), and an owned
//!   title that does not run here gets `linux::external_hint`'s message (WP-4.6);
//! - an installed game's record carries its root and arguments (`index::Record` schema 2), and
//!   `game install-from` is `library/installer.rs` (WP-4.7);
//! - the self-healing loop's [`launch_attempt`] and [`probe_plan`] (WP-4.1 fills them; the
//!   sessions composer, WP-4.2, runs the loop) and [`reindex`] (`doctor --reindex`).

mod index;
mod installer;
mod interim;
mod steam;

use super::Services;
use super::compat::LaunchConfig;
use super::steam::manage::{self, OwnedTitle};
use crate::api::{
    AddLocalGame, ArtFile, AttemptView, AttentionView, ChainStepView, EffectiveConfigView,
    ExplainedValue, GameCopyView, GameDetail, GamePage, GameQuery, GameState, GameSummary,
    InstallerOptions, JobIdDto, JobResult, LearnedView, LibraryFilter, PathRef, PlanRequest,
    PlanTarget, PlanView, RemovalResult, ScanView, UserOverridesDto, UserOverridesView,
};
use index::Record;
use interim::ExeScan;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use wtm_model::{
    ApiProfile, AppliedState, ArtKind, ArtifactRef, Bitness, BuildFingerprint, Bytes, CloudPolicy,
    CoreError, CpuArch, DriveLetter, DriveMap, DrivePolicy, DrivePolicyPref, DrmKind, Effective,
    EffectiveConfig, EntryPoint, ErrorKind, ExportLaunch, FallbackCursor, GameBuild, GameId,
    GameView, GfxApi, HostFacts, Installation, InstalledPrefix, InstalledRuntime, InstalledSet,
    JobKind, LaunchOptions, LaunchPlan, Layer, Origin, OverlayManifest, PlanError, PlanInputs,
    Platform, PrefixId, PrefixMeta, PrefixRole, Rating, RelPath, RendererId, SessionKind, ShimRef,
    SteamLaunch, SyncMode, UnixPath, UserDirPolicy, ValidationReport, VulkanDriverPref,
};
use wtm_plan::probe::ProbeCase;
use wtm_plan::{FrameCap, LearnContext, Route};

/// The bundle id prefix of per-game shims (§11.2).
const SHIM_BUNDLE_PREFIX: &str = "io.github.dsgallups.jmac.lib.";

async fn blocking<T, F>(f: F) -> Result<T, CoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("library task failed: {e}")))?
}

fn unix(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()))
}

/// A path the user gave: absolute, UTF-8, an existing file.
fn picked_exe(exe: &str) -> Result<UnixPath, CoreError> {
    let p = unix(Path::new(exe))?;
    if !p.as_path().is_file() {
        return Err(CoreError::not_found(format!("No such program: {exe}")));
    }
    Ok(p)
}

/// The game a launch is about: the planner's view of it and its scan.
#[derive(Debug, Clone)]
struct Subject {
    game: GameView,
    scan: ExeScan,
    /// `--exe` runs share the scratch prefix `s-exe-<rt8>`; library games get `g-<slug>-<rt8>`.
    scratch: bool,
}

/// The planner's view of a Windows program at `exe`: picked (`d:` is its directory), or installed
/// under `install_root` (`d:` is the root, the entry is relative to it; M4 contracts C1), with
/// the record's launch `args`.
fn subject(
    id: GameId,
    title: &str,
    slug: &str,
    exe: &UnixPath,
    install_root: Option<&UnixPath>,
    args: &[String],
    scan: ExeScan,
) -> Result<Subject, CoreError> {
    let root = match install_root {
        Some(r) => r.clone(),
        None => exe
            .parent()
            .ok_or_else(|| CoreError::invalid_input(format!("{exe} has no directory")))?,
    };
    let rel = exe
        .as_path()
        .strip_prefix(root.as_path())
        .ok()
        .and_then(|r| r.to_str())
        .filter(|r| !r.is_empty())
        .ok_or_else(|| CoreError::invalid_input(format!("{exe} is not inside {root}")))?;
    let entry = RelPath::new(rel).map_err(|e| CoreError::invalid_input(e.to_string()))?;
    let drm = scan.profile.drm.clone().unwrap_or(DrmKind::None);
    Ok(Subject {
        game: GameView {
            id,
            slug: slug.to_owned(),
            title: title.to_owned(),
            install: Some(Installation {
                platform: Platform::Windows,
                root,
                entry: EntryPoint {
                    exe: entry,
                    args: args.to_vec(),
                    cwd: None,
                },
                fingerprint: BuildFingerprint {
                    steam_buildid: None,
                    exe_sha256: None,
                    pe_stamp: scan.pe_stamp,
                },
                scan: Some(scan.profile.clone()),
            }),
            drm,
            steam_appid: None,
        },
        scan,
        scratch: false,
    })
}

/// The title of a program picked without one (`hello64.exe` → `hello64`).
fn exe_title(exe: &UnixPath) -> String {
    exe.as_path()
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("game")
        .to_owned()
}

/// The planner's view of an installed Steam title (§12.2 steps 7–8): the install folder is the
/// root (`d:` in a game prefix), `entry` is relative to it, the DRM comes from the entry's scan
/// and `steam_api(64).dll` anywhere in the tree.
fn steam_subject(
    t: &steam::SteamTitle,
    title: &str,
    slug: &str,
    entry: RelPath,
    args: Vec<String>,
) -> Result<Subject, CoreError> {
    let exe = t.root.join(&entry);
    let mut scan = interim::scan_exe(exe.as_path())?;
    let root = t.root.as_path().to_path_buf();
    let needs = scan
        .profile
        .drm
        .as_ref()
        .is_some_and(DrmKind::needs_steam_client);
    if !needs && steam::ships_steam_api(&root) {
        scan.profile.drm = Some(DrmKind::Steamworks);
    }
    let drm = scan.profile.drm.clone().unwrap_or(DrmKind::None);
    Ok(Subject {
        game: GameView {
            id: GameId::steam(t.appid),
            slug: slug.to_owned(),
            title: title.to_owned(),
            install: Some(Installation {
                platform: Platform::Windows,
                root: t.root.clone(),
                entry: EntryPoint {
                    exe: entry,
                    args,
                    cwd: None,
                },
                fingerprint: BuildFingerprint {
                    steam_buildid: (t.buildid != 0).then_some(t.buildid),
                    exe_sha256: None,
                    pe_stamp: scan.pe_stamp,
                },
                scan: Some(scan.profile.clone()),
            }),
            drm,
            steam_appid: Some(t.appid),
        },
        scan,
        scratch: false,
    })
}

/// An installed Steam title as a subject. Its entry: what PICS's `config/launch` names (the
/// install record, `manage::launch_entry`, at the user's `launch_variant` from
/// `compat::overrides_get`, with that entry's arguments), else the index record's exe when one
/// exists inside the install folder, else `wtm_pe::guess_entry`.
fn load_steam_subject(data: &Path, id: &GameId, appid: u32) -> Result<Subject, CoreError> {
    let t = steam::installed_title(data, appid)?.ok_or_else(|| not_in_library(data, id))?;
    let rec = index::get(data, id)?;
    let (title, slug) = match &rec {
        Some(r) => (r.title.clone(), r.slug.clone()),
        None => (t.name.clone(), wtm_model::slug(&t.name)),
    };
    let inside = |exe: &UnixPath| {
        let rel = exe.as_path().strip_prefix(t.root.as_path()).ok()?;
        RelPath::new(rel.to_str()?).ok()
    };
    let variant = super::compat::overrides_get(data, id)?.and_then(|o| o.launch_variant);
    let pics = manage::launch_entry(data, appid, variant)
        .and_then(|e| inside(&e.exe).map(|rel| (rel, e.args)));
    let (known, args) = match pics {
        Some((rel, args)) => (Some(rel), args),
        None => (rec.as_ref().and_then(|r| inside(&r.exe)), Vec::new()),
    };
    let entry = match known {
        Some(e) => e,
        None => {
            let guessed = wtm_pe::guess_entry(t.root.as_path(), &[&t.installdir, &t.name])
                .ok_or_else(|| {
                    CoreError::not_found(format!(
                        "{id} ({}) has no Windows program in {}",
                        t.name, t.root
                    ))
                })?;
            RelPath::new(guessed).map_err(|e| CoreError::internal(e.to_string()))?
        }
    };
    steam_subject(&t, &title, &slug, entry, args)
}

/// Records a launch entry for an installed Steam title in the index, the way a learned reroute
/// leaves one. An install keeps PICS's entry in its install record instead
/// (`manage::launch_entry`, contract-changes "WP-3.1" item 1). `exe` must lie inside the title's
/// install folder; the title names the shim and the prefix (`slug`), so it is fixed here.
#[cfg(test)]
pub(crate) fn record_steam_entry(
    data: &Path,
    appid: u32,
    title: &str,
    exe: &UnixPath,
) -> Result<(), CoreError> {
    let id = GameId::steam(appid);
    let t = steam::installed_title(data, appid)?.ok_or_else(|| not_in_library(data, &id))?;
    if !exe.starts_with(&t.root) || exe == &t.root {
        return Err(CoreError::invalid_input(format!(
            "{exe} is not inside {id}'s install folder {}",
            t.root
        )));
    }
    let title = title.trim();
    let title = if title.is_empty() {
        t.name.as_str()
    } else {
        title
    };
    index::put(
        data,
        &Record {
            id,
            slug: wtm_model::slug(title),
            title: title.to_owned(),
            exe: exe.clone(),
            install_root: None,
            args: Vec::new(),
        },
    )
}

/// The subject of a plan target (reads the index and the exe: blocking).
fn load_subject(data: &Path, target: &PlanTarget) -> Result<Subject, CoreError> {
    match target {
        PlanTarget::Exe(exe) => {
            let exe = picked_exe(exe)?;
            let scan = interim::scan_exe(exe.as_path())?;
            let title = exe_title(&exe);
            let mut s = subject(
                index::local_id(&exe)?,
                &title,
                &wtm_model::slug(&title),
                &exe,
                None,
                &[],
                scan,
            )?;
            s.scratch = true;
            Ok(s)
        }
        PlanTarget::Game(id) => {
            if let Some(appid) = id.steam_appid() {
                return load_steam_subject(data, id, appid);
            }
            let rec = index::get(data, id)?.ok_or_else(|| not_in_library(data, id))?;
            let scan = interim::scan_exe(rec.exe.as_path())?;
            record_subject(&rec, scan)
        }
    }
}

/// The subject of a local game's index record.
fn record_subject(rec: &Record, scan: ExeScan) -> Result<Subject, CoreError> {
    subject(
        rec.id.clone(),
        &rec.title,
        &rec.slug,
        &rec.exe,
        rec.install_root.as_ref(),
        &rec.args,
        scan,
    )
}

/// `NotFound` for a game that is not in the library. An owned Steam title that does not run in
/// Wine here (Mac-native, Linux-only) is told what to do instead (`linux::external_hint`, WP-4.6:
/// `wintomac steam open <appid>`); anything else to install it. A Steam title whose only copy is
/// in a library folder that is not connected is told to connect its disk or install it again
/// ([`copy_away`], decision 28).
fn not_in_library(data: &Path, id: &GameId) -> CoreError {
    if let Some(appid) = id.steam_appid() {
        if let Some(f) = disconnected_folder(data, id) {
            return copy_away(id, appid, &f);
        }
        if let Some(hint) = super::linux::external_hint(data, appid) {
            return CoreError::not_found(format!("{id} is not installed here: {}", hint.plain))
                .with_detail(hint.cli);
        }
        CoreError::not_found(format!(
            "{id} is not installed; install it from the Steam page"
        ))
        .with_detail(format!("install it with `jmac steam install {appid}`"))
    } else {
        CoreError::not_found(format!("{id} is not in the library"))
    }
}

/// The library folder of Steam title `id` when its install record names a folder whose disk is
/// not connected and no connected folder has its acf (ARCHITECTURE §5; WP-4.10 R11a): the title
/// reads as not installed, as in Steam (decision 28), with that folder named.
fn disconnected_folder(data: &Path, id: &GameId) -> Option<wtm_model::LibraryFolder> {
    super::steam::titles::locate(data, id.steam_appid()?)
        .disconnected()
        .cloned()
}

/// `NotFound` for Steam title `id` whose only copy is in the library folder `f`, which is not
/// connected (decision 28: "not installed here: connect its disk, or install it again").
fn copy_away(id: &GameId, appid: u32, f: &wtm_model::LibraryFolder) -> CoreError {
    CoreError::not_found(format!(
        "{id} is not installed here: its copy is in the library folder {} ({}), which is not \
         connected; connect its disk, or install it again from the Steam page",
        f.id, f.root
    ))
    .with_detail(format!("`jmac steam install {appid}`"))
}

/// Raises `Notice { DriveNotConnected }` when `r` refused to plan `game` because its only copy is
/// in a library folder that is not connected (WP-4.10 R11a: "where a title is planned or played").
/// The folder is looked up only on a `NotFound` of a Steam title: the success path reads nothing
/// more, and an unknown or not-installed title raises nothing. `game_explain` is not wrapped (the
/// game page reads it on every open, and bus notices are not deduplicated).
async fn with_drive_notice<T>(
    s: &Services,
    game: Option<GameId>,
    r: Result<T, CoreError>,
) -> Result<T, CoreError> {
    if let (Err(e), Some(id)) = (&r, game)
        && e.kind == ErrorKind::NotFound
        && id.steam_appid().is_some()
    {
        let data = s.root.data.clone();
        if let Ok(Some(f)) = blocking(move || Ok(disconnected_folder(&data, &id))).await {
            super::steam::drive_not_connected(s, &f);
        }
    }
    r
}

/// The Steam titles whose install records name a library folder that is not connected and
/// that no connected folder has (`installed`), by appid (`steam::titles::away_titles`): they keep
/// a tile, "Not installed" with Install (decision 28), whether or not the account owns them.
fn disconnected_titles(data: &Path, installed: &[u32]) -> Vec<(u32, wtm_model::LibraryFolder)> {
    super::steam::titles::away_titles(data, installed)
}

/// `GameDetail.other_copies` of Steam title `appid` (decision 28): its extra copies in other
/// connected folders (each with its app manifest's `SizeOnDisk`), else, while it reads as not
/// installed, the copy in the folder that is not connected. One acf read per folder that has
/// one; no tree walk.
fn other_copies(data: &Path, appid: u32) -> Vec<GameCopyView> {
    let view = |f: &wtm_model::LibraryFolder, connected: bool, bytes: Option<u64>| GameCopyView {
        folder: f.id.clone(),
        drive: f.letter,
        path: PathRef(format!("library-folder:{}", f.id)),
        connected,
        bytes: bytes.filter(|b| *b > 0).map(wtm_model::Bytes),
    };
    let extra: Vec<GameCopyView> = super::steam::titles::extra_copies(data, appid)
        .iter()
        .map(|(f, _, m)| view(f, true, Some(m.size_on_disk)))
        .collect();
    if !extra.is_empty() {
        return extra;
    }
    disconnected_folder(data, &GameId::steam(appid))
        .map(|f| vec![view(&f, false, None)])
        .unwrap_or_default()
}

/// What every plan reads besides the game: the catalog, the installed set and this Mac.
struct World {
    data: PathBuf,
    catalog: &'static wtm_catalog::LoadedCatalog,
    installed: InstalledSet,
    host: HostFacts,
    /// The canary results of the templates built on this Mac, one per runtime.
    reports: Vec<ValidationReport>,
}

impl World {
    /// `runtime`'s template canaries: a renderer that failed one is disabled on it (§8.2 step 5).
    fn report_of(&self, runtime: &ArtifactRef) -> Option<ValidationReport> {
        self.reports.iter().find(|r| &r.runtime == runtime).cloned()
    }

    /// The world a launch plans with: only the artifacts whose store root exists (runtimes stay:
    /// the prefix service checks the runtime it is given).
    fn on_disk(mut self) -> World {
        self.installed
            .artifacts
            .retain(|a| a.root.as_path().is_dir());
        self
    }
}

fn world(data: &Path) -> Result<World, CoreError> {
    let catalog = interim::catalog()?;
    let installed = interim::installed(data, catalog.catalog())?;
    Ok(World {
        data: data.to_path_buf(),
        reports: interim::template_reports(data, &installed),
        installed,
        catalog,
        host: interim::host_facts()?,
    })
}

/// The effective config of a launch of `subject`: the resolver over the compiled recipes
/// (`services::compat::launch_config`: the global layer, the engine profile, the game's recipe by
/// store id or entry exe, the catalog's `defaults.drives`), the command line as the user layer,
/// and what the library learned about it as the `Learned` layer's overlay (`learned::overlay`, M4
/// contracts C1): `needs_steam_client` after a reroute to the Steam prefix (WP-3.9), and AVX from
/// the start after a win with `ROSETTA_ADVERTISE_AVX=1` (§10.5). `--exe` runs learn nothing. The
/// first pass: no route yet.
fn config_for(
    data: &Path,
    subject: &Subject,
    renderer: Option<&RendererId>,
    args: &[String],
) -> Result<LaunchConfig, CoreError> {
    config_with(data, subject, renderer, args, None)
}

/// `s` as a launch whose `launch.args` resolved to `launch` sees it. A Godot 4 build
/// (`interim::ApiEvidence::RenderingDriver`) takes its API from the program's arguments: the
/// entry's, then `launch` (the recipe's, the stored overrides', the command line's), whose last
/// `--rendering-driver` before Godot's `--`/`++` names it (`interim::launch_driver`); without one
/// it has none, as its scan. So its exe's `d3d11.dll` string never puts the D3D11 row first, and
/// `--renderer` forces the chain of the API it runs (CCR-3.6-3; WP-4.1 task 13). Any other
/// subject, and one that already has that API, is `s` as it is.
fn driven_subject<'s>(s: &'s Subject, launch: &[String]) -> Cow<'s, Subject> {
    if !s.scan.api_from_args() {
        return Cow::Borrowed(s);
    }
    let entry = s
        .game
        .install
        .as_ref()
        .map_or(&[][..], |i| i.entry.args.as_slice());
    let api = interim::launch_driver(entry, launch).map(|(api, _)| api);
    if s.scan.profile.apis.iter().copied().eq(api) {
        return Cow::Borrowed(s);
    }
    let mut s = s.clone();
    s.scan.profile.apis = api.into_iter().collect();
    if let Some(install) = s.game.install.as_mut() {
        install.scan = Some(s.scan.profile.clone());
    }
    Cow::Owned(s)
}

/// [`driven_subject`] for a launch with the command line's `args`, on the first pass's
/// `launch.args` (no route yet): what the planner's probe and the reroute to the Steam prefix
/// plan with. [`plan_passes`] derives each pass's own.
fn launch_subject<'s>(
    data: &Path,
    s: &'s Subject,
    args: &[String],
) -> Result<Cow<'s, Subject>, CoreError> {
    if !s.scan.api_from_args() {
        return Ok(Cow::Borrowed(s));
    }
    let resolved = config_for(data, s, None, args)?.config.launch.value.args;
    Ok(driven_subject(s, &resolved))
}

/// [`config_for`] with the routed facts of a first plan (`facts`: the second pass, M4 contracts
/// C1), so WP-4.3's `launch_config` can apply the `Lane` layer and the `[[variant]]`s on
/// `when.lane`, `runtime`, `renderer`, `api` and `macos`.
fn config_with(
    data: &Path,
    subject: &Subject,
    renderer: Option<&RendererId>,
    args: &[String],
    facts: Option<&wtm_compat::Facts>,
) -> Result<LaunchConfig, CoreError> {
    let learned = if subject.scratch {
        None
    } else {
        super::learned::overlay(data, &subject.game)?
    };
    let mut lc = super::compat::launch_config(
        data,
        wtm_compat::Subject::Game(&subject.game),
        &subject.scan.profile,
        renderer,
        args,
        learned.as_ref(),
        facts,
    )?;
    // The experimental-renderers toggle (§10.2, WP-4.1 task 11): the user's own setting, so a
    // VKD3D-Proton or DXVK 3.1.1 named at a layer can run; never auto-picked (the table names
    // neither) and never exported (§15.4). A per-game user value (WP-4.3's overrides) wins.
    let x = &mut lc.config.graphics.experimental_ok;
    if x.layer.rank() < Layer::User.rank() && experimental_on(data) {
        *x = Effective::new(
            true,
            Layer::User,
            Origin::new(EXPERIMENTAL_ORIGIN.0, EXPERIMENTAL_ORIGIN.1),
        );
    }
    Ok(lc)
}

/// Where `graphics.experimental_ok` says the settings toggle comes from.
const EXPERIMENTAL_ORIGIN: (&str, &str) = ("settings", "experimental");

/// `meta`'s key of the experimental-renderers toggle (`Store::experimental`, which keeps the
/// constant private; `the_experimental_toggle_reaches_the_plan` pins the two together).
const EXPERIMENTAL_KEY: &str = "experimental_renderers";

/// The store's experimental-renderers toggle, read as the learned results are
/// (`learned::read_state`): never creating or migrating `state.sqlite`, and off, with a warning,
/// when the database cannot be read (a newer schema, damage), so planning never fails on it.
fn experimental_on(data: &Path) -> bool {
    super::learned::read_state(data, "the experimental-renderers setting", |db| {
        Ok(db.meta_get(EXPERIMENTAL_KEY)?.as_deref() == Some("true"))
    })
}

/// The prefix a launch of `subject` on `rt` uses, as `prefix create` lays it out: scoped, `d:`
/// → the install root (§9.4), or `Open` under `runtime.drives = "open"`, so the planner launches
/// by `Z:\<host path>` and `prefix::ensure_for_launch` makes the prefix `Open` (R9's escape;
/// contract-changes "WP-3.3" item 6); bound to `rt`, from the current template revision
/// (`wtm_runtime::template::TEMPLATE_REV`). `found` is the id of the prefix the game already has
/// (§8.5, `routed_prefix`), which keeps its id whatever today's planned one is.
fn prefix_for(
    data: &Path,
    subject: &Subject,
    rt: &InstalledRuntime,
    sync: SyncMode,
    drives: DrivePolicyPref,
    found: Option<&PrefixId>,
) -> Result<InstalledPrefix, CoreError> {
    let artifact = &rt.spec.artifact;
    let rt8 = artifact.sha8();
    let bad = |e: wtm_model::IdError| CoreError::invalid_input(e.to_string());
    let (id, role) = if subject.scratch {
        (
            PrefixId::scratch("exe", &rt8).map_err(bad)?,
            PrefixRole::Scratch,
        )
    } else {
        (
            match found {
                Some(id) => id.clone(),
                None => PrefixId::game(&subject.game.slug, &rt8).map_err(bad)?,
            },
            PrefixRole::Game {
                game: subject.game.id.clone(),
            },
        )
    };
    let map = subject
        .game
        .install
        .iter()
        .map(|i| DriveMap {
            letter: DriveLetter::D,
            target: i.root.clone(),
        })
        .collect();
    let dir = unix(&data.join("prefixes").join(id.as_str()))?;
    Ok(InstalledPrefix::at(
        PrefixMeta {
            schema: PrefixMeta::SCHEMA,
            id,
            role,
            runtime: artifact.clone(),
            sync,
            template: wtm_runtime::template::template_id(artifact),
            drives: match drives {
                DrivePolicyPref::Scoped => DrivePolicy::Scoped { map },
                DrivePolicyPref::Open => DrivePolicy::Open,
            },
            user_dirs: UserDirPolicy::RealDirs,
            overlay: OverlayManifest::default(),
            applied: AppliedState::default(),
            runtime_path_at_fixup: rt.root.clone(),
            profile_rev: wtm_runtime::template::TEMPLATE_REV,
        },
        dir,
    ))
}

/// The per-game shim `wtm-shim::ensure` writes (§11.2): `shims/<slug>-<rt8>.app`.
fn shim_for(data: &Path, slug: &str, runtime: &ArtifactRef) -> Result<ShimRef, CoreError> {
    let bundle = data
        .join("shims")
        .join(format!("{slug}-{}.app", runtime.sha8()));
    Ok(ShimRef {
        executable: unix(&bundle.join("Contents").join("MacOS").join(slug))?,
        bundle: unix(&bundle)?,
        bundle_id: format!("{SHIM_BUNDLE_PREFIX}{slug}"),
    })
}

/// A route and the plan made on it, with the inputs it was made from.
struct Planned {
    route: Route,
    plan: LaunchPlan,
    config: EffectiveConfig,
    /// What `compat::launch_config` resolved (the recipe and its rating, `compat::rating_for`).
    resolution: wtm_compat::Resolution,
    inputs: PlanInputs,
    /// The routed facts of this plan ([`routed_facts`]): the second pass's, and
    /// `compat::rating_for`'s.
    facts: wtm_compat::Facts,
    /// The learned context of a library game's launch (WP-4.1); `None` for `--exe` runs.
    learn: Option<LearnContext>,
    /// Every step of the chain failed for that build, and nothing won since (§10.5).
    attention: Option<wtm_plan::learn::Attention>,
    /// The learned store holds a result of that context, win or fail (`learned::Standing`): what
    /// `learned.state` prints from once `inputs.learned_ran` lists wins only.
    recorded: bool,
}

/// What a launch's config is resolved from besides the subject: the command line
/// (`--renderer`, `-- <args>`), so [`plan_resolved`] can resolve it a second time.
#[derive(Debug, Clone, Copy, Default)]
struct Asked<'a> {
    renderer: Option<&'a RendererId>,
    args: &'a [String],
}

/// The facts of a planned launch (M4 contracts C1): the scan, the lane of the route's runtime,
/// the chosen renderer, the API the route was decided for, and the host's macOS.
fn routed_facts(w: &World, s: &Subject, route: &Route, plan: &LaunchPlan) -> wtm_compat::Facts {
    wtm_compat::Facts {
        scan: Some(s.scan.profile.clone()),
        lane: w
            .installed
            .runtimes
            .iter()
            .find(|r| r.spec.artifact == route.runtime)
            .map(|r| wtm_compat::LaneFacts::of(&r.spec)),
        renderer: plan.chosen_choice().map(|c| c.renderer.clone()),
        api: route.api,
        macos: Some(w.host.macos),
        export: false,
    }
}

/// Resolves, routes and plans a launch of `s` (the product's path; M4 contracts C1): the first
/// pass, then `compat::launch_config` again with the first plan's [`routed_facts`]. A second
/// pass that changes the config plans once more on it; one that does not (WP-4.3's stub never
/// does) keeps the first plan, with the second pass's resolution for `rating_for`.
fn plan_resolved(
    w: &World,
    s: &Subject,
    asked: Asked<'_>,
    shim: Option<Option<ShimRef>>,
    options: LaunchOptions,
    cursor: FallbackCursor,
) -> Result<Planned, CoreError> {
    resolve_and_plan(w, s, asked, shim, options, cursor, false)
}

/// The two passes of [`plan_resolved`]. With `bare_args` each pass is planned without its launch
/// arguments and keeps them in its config as resolved: explain's view of a game whose
/// `{display.*}` placeholders have no display to fill them from ([`try_plan`]; review of
/// fix/m3-small item 1).
fn resolve_and_plan(
    w: &World,
    s: &Subject,
    asked: Asked<'_>,
    shim: Option<Option<ShimRef>>,
    options: LaunchOptions,
    cursor: FallbackCursor,
    bare_args: bool,
) -> Result<Planned, CoreError> {
    plan_passes(w, s, shim, options, cursor, bare_args, |s, facts| {
        config_with(&w.data, s, asked.renderer, asked.args, facts)
    })
}

/// [`resolve_and_plan`]'s two passes over `resolve`, which gives a subject's config: the first
/// pass's with no facts, the second's with the first plan's routed facts. Each pass plans the
/// subject its own config's `launch.args` give ([`driven_subject`]), resolved again for it when
/// that changes the API: a Godot 4 build's API is the driver of the arguments that pass runs, so
/// a `[[variant]]` only the second pass applies (on `when.macos`, say) whose `launch.args` name
/// a driver plans that driver's API and chain (review of fix/m4-godot-planner-flip item 1).
/// Any other subject plans as before.
#[allow(clippy::too_many_arguments)]
fn plan_passes(
    w: &World,
    s: &Subject,
    shim: Option<Option<ShimRef>>,
    options: LaunchOptions,
    cursor: FallbackCursor,
    bare_args: bool,
    resolve: impl Fn(&Subject, Option<&wtm_compat::Facts>) -> Result<LaunchConfig, CoreError>,
) -> Result<Planned, CoreError> {
    let pass = |s: &Subject, lc: LaunchConfig| {
        if !bare_args {
            return make_plan_at(w, s, lc, shim.clone(), options, cursor.clone());
        }
        let config = lc.config.clone();
        let mut bare = lc;
        bare.config.launch.value.args.clear();
        let mut p = make_plan_at(w, s, bare, shim.clone(), options, cursor.clone())?;
        p.inputs.config = config.clone();
        p.config = config;
        Ok(p)
    };
    let mut first = resolve(s, None)?;
    let s = driven_subject(s, &first.config.launch.value.args);
    if let Cow::Owned(driven) = &s {
        first = resolve(driven, None)?;
    }
    let p = pass(&s, first)?;
    let second = resolve(&s, Some(&p.facts))?;
    if let Cow::Owned(driven) = driven_subject(&s, &second.config.launch.value.args) {
        let second = resolve(&driven, Some(&p.facts))?;
        return pass(&driven, second);
    }
    if second.config == p.config {
        return Ok(Planned {
            resolution: second.resolution,
            ..p
        });
    }
    pass(&s, second)
}

/// The inputs of a launch of `s` before routing: no prefix yet; the Steam prefix's view for a
/// Steam title (the planner decides whether it goes there).
fn base_inputs(
    w: &World,
    s: &Subject,
    config: EffectiveConfig,
    options: LaunchOptions,
) -> Result<(PlanInputs, Option<InstalledPrefix>), CoreError> {
    let catalog = w
        .catalog
        .view()
        .map_err(|e| CoreError::integrity(format!("the catalog view: {e}")))?;
    let steam = match s.game.steam_appid {
        Some(_) => steam::steam_side(&w.data, w.catalog.catalog(), &w.installed)?,
        None => None,
    };
    let (steam_prefix, steam_view) = match steam {
        Some((p, v)) => (Some(p), Some(v)),
        None => (None, None),
    };
    Ok((
        PlanInputs {
            kind: SessionKind::Game,
            game: Some(s.game.clone()),
            scan: Some(s.scan.profile.clone()),
            config,
            catalog,
            installed: w.installed.clone(),
            prefix: None,
            steam: steam_view,
            template_report: None,
            host: w.host.clone(),
            learned: None,
            cursor: FallbackCursor::default(),
            shim: None,
            options,
            learned_ran: vec![],
        },
        steam_prefix,
    ))
}

/// The route of a launch with no prefix yet, seeing the canaries of the runtime it lands on: with
/// every renderer of the game's API failed there, the route moves to the next lane (§10.3 rule 2).
fn validated_route(w: &World, inputs: &mut PlanInputs) -> Result<Route, wtm_plan::Error> {
    let first = wtm_plan::route(inputs)?;
    inputs.template_report = w.report_of(&first.runtime);
    wtm_plan::route(inputs)
}

/// Routes, lays out the prefix and shim, and plans on `config` as given (one pass; the product
/// plans through [`plan_resolved`]). `shim`: `None` lays out the shim the session would ensure;
/// `Some(x)` uses `x` (the composer's real one, or none).
#[cfg(test)]
fn make_plan(
    w: &World,
    s: &Subject,
    config: LaunchConfig,
    shim: Option<Option<ShimRef>>,
) -> Result<Planned, CoreError> {
    make_plan_at(
        w,
        s,
        config,
        shim,
        LaunchOptions::default(),
        FallbackCursor::default(),
    )
}

/// The prefix `route` names: the Steam prefix (§10.3 rule 1), else the game's own: the one it
/// already has, on the runtime that prefix is bound to (§8.5: a prefix fixes its runtime, so a
/// moved route or a re-pin never starts a second one), or, when it has none, as `prefix create`
/// lays it out on the route's runtime. A found prefix whose bound build is not installed stays
/// `planned`, and the prefix service refuses that launch (`refuse_second_prefix`).
fn routed_prefix(
    w: &World,
    s: &Subject,
    route: &Route,
    steam_prefix: Option<InstalledPrefix>,
    drives: DrivePolicyPref,
) -> Result<InstalledPrefix, CoreError> {
    if route.steam_prefix.is_some() {
        return steam_prefix.ok_or_else(|| CoreError::from(PlanError::PrefixMissing));
    }
    let rt = w
        .installed
        .runtimes
        .iter()
        .find(|r| r.spec.artifact == route.runtime)
        .ok_or_else(|| CoreError::from(PlanError::ArtifactMissing(route.runtime.id.clone())))?;
    let planned = prefix_for(&w.data, s, rt, route.sync, drives, None)?;
    if s.scratch {
        return Ok(planned);
    }
    let Some(found) = super::prefix::game_prefix(&w.data, &s.game.id, &planned.meta.id)? else {
        return Ok(planned);
    };
    match w
        .installed
        .runtimes
        .iter()
        .find(|r| r.spec.artifact == found.runtime)
    {
        Some(bound) => prefix_for(&w.data, s, bound, found.sync, drives, Some(&found.id)),
        None => Ok(planned),
    }
}

/// Routes, lays out the prefix and shim, and plans on `lc` with the launch's own options
/// (`run --diagnostics`, the bench's HUD log), at a point of the self-healing loop (`cursor`:
/// the attempts made so far, §10.5).
fn make_plan_at(
    w: &World,
    s: &Subject,
    lc: LaunchConfig,
    shim: Option<Option<ShimRef>>,
    options: LaunchOptions,
    cursor: FallbackCursor,
) -> Result<Planned, CoreError> {
    let LaunchConfig { config, resolution } = lc;
    let (mut inputs, steam_prefix) = base_inputs(w, s, config.clone(), options)?;
    inputs.cursor = cursor;
    let first = validated_route(w, &mut inputs)?;
    inputs.prefix = Some(routed_prefix(
        w,
        s,
        &first,
        steam_prefix,
        config.drives.value,
    )?);
    // The prefix now decides (`route.rs`): a found prefix's bound runtime, for the shim's `<rt8>`.
    let route = wtm_plan::route(&inputs)?;
    inputs.template_report = w.report_of(&route.runtime);
    inputs.shim = match shim {
        Some(given) => given,
        // The shim the composer would ensure: its slug rule (`sessions::shim_slug`, task 17).
        None => {
            let target = if s.scratch {
                PlanTarget::Exe(s.game.install.as_ref().map_or_else(String::new, |i| {
                    i.root.join(&i.entry.exe).as_str().to_owned()
                }))
            } else {
                PlanTarget::Game(s.game.id.clone())
            };
            let slug = super::sessions::shim_slug(s.game.slug.clone(), &target);
            Some(shim_for(&w.data, &slug, &route.runtime)?)
        }
    };
    // What the loop learned (§10.5, §10.6): the winner, the renderers whose latest verdict is a
    // win (probation) and failed probes; `--exe` runs get none of it.
    let learn = if s.scratch {
        None
    } else {
        super::learned::apply(&w.data, &mut inputs)?
    };
    let plan = wtm_plan::plan(&inputs)?;
    let super::learned::Standing {
        attention,
        recorded,
    } = match &learn {
        Some(c) => super::learned::standing(&w.data, c)?,
        None => super::learned::Standing::default(),
    };
    let facts = routed_facts(w, s, &route, &plan);
    Ok(Planned {
        route,
        plan,
        config,
        resolution,
        inputs,
        facts,
        learn,
        attention,
        recorded,
    })
}

/// [`plan_resolved`] with the command line `asked` (`game explain`: none), keeping the planner's
/// own error (for `explain`'s "no viable renderer" view).
///
/// Launch arguments with `{display.width}`/`{display.height}` and no display to fill them from
/// (no window-server session: an SSH login): a launch and `plan` fail `not_found`, but "Why?"
/// still explains the game. Both passes plan it without its launch arguments, and [`values`]
/// shows them as configured, with no `launch.display` (review of fix/m3-small item 1).
fn try_plan(
    w: &World,
    s: &Subject,
    asked: Asked<'_>,
) -> Result<Result<Planned, PlanError>, CoreError> {
    let launched = launch_subject(&w.data, s, asked.args)?;
    let s: &Subject = &launched;
    let config = config_for(&w.data, s, asked.renderer, asked.args)?.config;
    let uses_display = wtm_plan::uses_display(&config);
    let (mut probe, _) = base_inputs(w, s, config, LaunchOptions::default())?;
    match validated_route(w, &mut probe) {
        Err(wtm_plan::Error::Plan(e @ PlanError::NoViableRenderer { .. })) => Ok(Err(e)),
        Err(e) => Err(e.into()),
        Ok(_) => resolve_and_plan(
            w,
            s,
            asked,
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
            uses_display && wtm_plan::display_size(&probe).is_none(),
        )
        .map(Ok),
    }
}

// --- explained values (the "value keys" of `plan` and `game explain`, §16.5) ----------------------

fn value<T>(key: &str, shown: impl Into<String>, e: &Effective<T>) -> ExplainedValue {
    ExplainedValue {
        key: key.to_owned(),
        value: shown.into(),
        layer: e.layer.clone(),
        origin: e.origin.clone(),
    }
}

fn plain(key: &str, shown: impl Into<String>, layer: Layer, origin: Origin) -> ExplainedValue {
    ExplainedValue {
        key: key.to_owned(),
        value: shown.into(),
        layer,
        origin,
    }
}

fn vulkan_pref(p: VulkanDriverPref) -> &'static str {
    match p {
        VulkanDriverPref::Moltenvk => "moltenvk",
        VulkanDriverPref::MoltenvkFork => "moltenvk-fork",
        VulkanDriverPref::Kosmickrisp => "kosmickrisp",
    }
}

fn user_dirs(p: &UserDirPolicy) -> String {
    match p {
        UserDirPolicy::RealDirs => "real-dirs".into(),
        UserDirPolicy::LinkedToHome { which } => format!(
            "linked-to-home:{}",
            which
                .iter()
                .map(|d| format!("{d:?}").to_lowercase())
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

/// Every effective value of a launch with its layer and origin (`game explain` and `plan`, §14):
/// [`planned_values`] through `compat::explain_values` (M4 contracts C1, E9: WP-4.3 puts the
/// config-backed values under the recipe file's own keys).
fn values(data: &Path, p: &Planned, scan: &interim::ExeScan) -> Vec<ExplainedValue> {
    super::compat::explain_values(data, &p.config, planned_values(p, scan))
}

/// The origin of `p`'s `graphics.api` (`interim::ExeScan::api_origin`): for a Godot 4 build, the
/// argument list its plan read the driver from, the entry's or the resolved `launch.args`.
fn api_origin(p: &Planned, scan: &interim::ExeScan) -> Origin {
    let entry = p
        .inputs
        .game
        .as_ref()
        .and_then(|g| g.install.as_ref())
        .map_or(&[][..], |i| i.entry.args.as_slice());
    scan.api_origin(entry, &p.config.launch.value.args)
}

/// The values as this file builds them, starting with the decisions the planner made from them:
/// the runtime, its lane, the sync mode, the API and the chain. `scan` is the subject's: an API it
/// defaulted is not shown as scanned, and one a DLL beside the exe named shows that DLL.
fn planned_values(p: &Planned, scan: &interim::ExeScan) -> Vec<ExplainedValue> {
    let (c, route, plan) = (&p.config, &p.route, &p.plan);
    let mut v = Vec::new();
    let runtime_origin = if c.lane.value.runtime.is_some() {
        c.lane.origin.clone()
    } else {
        Origin::new("catalog/runtimes.toml", plan.runtime.id.as_str())
    };
    v.push(plain(
        "runtime.id",
        plan.runtime.id.as_str(),
        c.lane.layer.clone(),
        runtime_origin,
    ));
    v.push(value("runtime.lane", route.lane.as_str(), &c.lane));
    v.push(value("runtime.sync", plan.sync.key(), &c.sync));
    if let Some(api) = route.api {
        v.push(plain(
            "graphics.api",
            api.as_str(),
            Layer::Global,
            api_origin(p, scan),
        ));
        let layer = plan
            .chain
            .iter()
            .map(|s| &s.why)
            .max_by(|a, b| a.precedence_cmp(b))
            .cloned()
            .unwrap_or(Layer::Global);
        let configured = c.graphics.chains.get(&api).filter(|e| e.layer == layer);
        let origin = match configured {
            Some(e) if layer != Layer::Global => e.origin.clone(),
            _ if layer == Layer::Learned => Origin::new("learned", api.as_str()),
            _ => Origin::new("catalog/selection.toml", api.as_str()),
        };
        let chain: Vec<&str> = plan.chain.iter().map(|s| s.renderer.as_str()).collect();
        v.push(plain("graphics.chain", chain.join(","), layer, origin));
        learned_values(&mut v, p, api);
    }
    let g = &c.graphics;
    if !g.api_switch.value.is_empty() {
        v.push(value(
            "graphics.api_switch",
            g.api_switch.value.join(" "),
            &g.api_switch,
        ));
    }
    v.push(value(
        "graphics.vulkan_driver",
        vulkan_pref(g.vulkan_driver.value),
        &g.vulkan_driver,
    ));
    v.push(value(
        "graphics.experimental_ok",
        g.experimental_ok.value.to_string(),
        &g.experimental_ok,
    ));
    v.push(value(
        "graphics.metalfx_spatial",
        g.metalfx.value.to_string(),
        &g.metalfx,
    ));
    if let Some(fps) = g.max_fps.value {
        v.push(value("graphics.max_fps", fps.to_string(), &g.max_fps));
    }
    // R30: how the chosen renderer's frames are paced (WP-3.9).
    let cap = wtm_plan::frame_cap(&p.inputs, plan);
    if cap != FrameCap::NotApplicable {
        let (layer, origin) = match &cap {
            FrameCap::MetalPaced { layer, .. } => {
                let configured = c
                    .graphics
                    .chains
                    .get(&GfxApi::OpenGl)
                    .filter(|e| e.layer == *layer && *layer != Layer::Global);
                (
                    layer.clone(),
                    configured.map_or_else(
                        || Origin::new("catalog/selection.toml", "opengl"),
                        |e| e.origin.clone(),
                    ),
                )
            }
            _ => (
                Layer::Global,
                Origin::new("catalog/renderers.toml", "renderer"),
            ),
        };
        v.push(plain("graphics.frame_cap", cap.key(), layer, origin));
    }
    let nf = &c.native_feel;
    v.push(value("graphics.hud", nf.hud.value.to_string(), &nf.hud));
    v.push(value(
        "runtime.retina",
        nf.retina.value.to_string(),
        &nf.retina,
    ));
    v.push(value(
        "runtime.dpi",
        nf.log_pixels.value.to_string(),
        &nf.log_pixels,
    ));
    v.push(value(
        "input.option_is_alt",
        nf.option_is_alt.value.to_string(),
        &nf.option_is_alt,
    ));
    v.push(value(
        "input.command_is_ctrl",
        nf.command_is_ctrl.value.to_string(),
        &nf.command_is_ctrl,
    ));
    // M4 contracts A3/E9: shown only once a layer sets it (WP-4.3's recipe key).
    if let Some(on) = nf.cursor_clipping.value {
        v.push(value(
            "input.cursor_clipping",
            on.to_string(),
            &nf.cursor_clipping,
        ));
    }
    v.push(value(
        "runtime.advertise_avx",
        nf.advertise_avx.value.to_string(),
        &nf.advertise_avx,
    ));
    v.push(value(
        "runtime.drives",
        match c.drives.value {
            DrivePolicyPref::Scoped => "scoped",
            DrivePolicyPref::Open => "open",
        },
        &c.drives,
    ));
    v.push(value(
        "runtime.user_dirs",
        user_dirs(&c.user_dirs.value),
        &c.user_dirs,
    ));
    v.push(value(
        "steam.launch",
        match c.steam_launch.value {
            SteamLaunch::Direct => "direct",
            SteamLaunch::Applaunch => "applaunch",
        },
        &c.steam_launch,
    ));
    // §10.3 rule 1, §12.3: whether the title needs the Windows client (and so the Steam prefix),
    // and how its saves sync (Steam titles only).
    if p.inputs
        .game
        .as_ref()
        .is_some_and(|g| g.steam_appid.is_some())
    {
        let needs = wtm_plan::needs_steam_client(&p.inputs);
        v.push(value(
            "runtime.needs_steam_client",
            needs.value.to_string(),
            &needs,
        ));
        if let Some(cloud) = wtm_plan::cloud_policy(&p.inputs) {
            let shown = match cloud {
                CloudPolicy::ViaApi => "via-api",
                CloudPolicy::ViaApplaunch => "via-applaunch",
                CloudPolicy::NotSynced => "not-synced",
            };
            let layer = if plan.steam.is_some() {
                c.steam_launch.layer.clone()
            } else {
                needs.layer.clone()
            };
            v.push(plain(
                "steam.cloud",
                shown,
                layer,
                Origin::new("catalog/steam.toml", "cloud"),
            ));
        }
    }
    v.push(value(
        "export.launch",
        match c.export_launch.value {
            ExportLaunch::Exec => "exec",
            ExportLaunch::Spawn => "spawn",
        },
        &c.export_launch,
    ));
    // In seconds, as the recipe's `launch.first_window_timeout_s` (M4 contracts E9).
    v.push(value(
        "launch.first_window_timeout_s",
        (plan.deadlines.first_window.0 / 1000).to_string(),
        &c.deadlines,
    ));
    if !c.launch.value.args.is_empty() {
        // What the game gets: `{display.width}`/`{display.height}` filled (fix/m3-small). The
        // fill fails only in explain's view of a game with display placeholders and no display
        // (`try_plan`), which shows the arguments as configured.
        let args = wtm_plan::launch_args(&p.inputs).unwrap_or_else(|_| c.launch.value.args.clone());
        v.push(value("launch.args", args.join(" "), &c.launch));
        // The size those placeholders took, in the units `runtime.retina` decides.
        if wtm_plan::uses_display(c)
            && let Some((w, h)) = wtm_plan::display_size(&p.inputs)
        {
            let nf = &c.native_feel;
            let units = if nf.retina.value {
                "main_display.pixels"
            } else {
                "main_display.points"
            };
            v.push(plain(
                "launch.display",
                format!("{w}x{h}"),
                nf.retina.layer.clone(),
                Origin::new("host", units),
            ));
        }
    }
    // Under the recipe's own keys (M4 contracts E9): `env.<KEY>`, `dll_overrides.<name>`.
    for e in &c.env {
        let shown = e.value.value.as_deref().unwrap_or("(unset)");
        v.push(value(&format!("env.{}", e.value.key), shown, e));
    }
    for e in &c.dll_overrides {
        v.push(value(
            &format!("dll_overrides.{}", e.value.name),
            e.value.mode.to_string(),
            e,
        ));
    }
    for (i, f) in c.known_issues.iter().enumerate() {
        v.push(plain(
            &format!("known_issue[{i}]"),
            f.as_str(),
            Layer::Global,
            Origin::builtin("known_issues"),
        ));
    }
    v
}

/// `learned.renderer` and `learned.state` (M4 contracts E9; WP-4.1), once anything is learned for
/// this game build: a winner, a recorded verdict of some renderer (win or fail, `p.recorded`) or
/// an exhausted chain. `state` is `probation` while the chosen renderer has no recorded win for
/// the build (a renderer-class failure advances the chain, also after earlier failures: the
/// state after a fallback that did not win), `trusted` while its latest verdict is a win (a
/// crash no longer changes the renderer silently), and `needs_attention` while the chain is
/// exhausted for this build (its attention record).
fn learned_values(v: &mut Vec<ExplainedValue>, p: &Planned, api: GfxApi) {
    let (inputs, plan) = (&p.inputs, &p.plan);
    if inputs.learned.is_none()
        && inputs.learned_ran.is_empty()
        && !p.recorded
        && p.attention.is_none()
    {
        return;
    }
    let origin = || Origin::new("learned", api.as_str());
    if let Some(w) = &inputs.learned {
        v.push(plain(
            "learned.renderer",
            w.key.renderer.as_str(),
            Layer::Learned,
            origin(),
        ));
    }
    let state = if p.attention.is_some() {
        "needs_attention"
    } else if plan.telemetry.probation {
        "probation"
    } else {
        "trusted"
    };
    v.push(plain("learned.state", state, Layer::Learned, origin()));
}

/// "Needs attention" for the game page (M4 contracts D3): the attempts of the loop that gave up
/// (each at the record's time), and why the other candidates were not tried. `last_log` waits
/// for a session-log location in `reveal` (contract-changes "M4: WP-4.1").
fn attention_view(p: &Planned) -> Option<AttentionView> {
    let a = p.attention.as_ref()?;
    let at = crate::crash::utc_stamp(a.at.saturating_mul(1000), true);
    Some(AttentionView {
        attempts: a
            .attempts
            .iter()
            .map(|t| AttemptView {
                renderer: t.renderer.clone(),
                outcome: t.outcome.clone(),
                at: at.clone(),
            })
            .collect(),
        rejections: p
            .plan
            .rejected
            .iter()
            .map(|r| format!("{}: {}", r.renderer, r.reason.key()))
            .collect(),
        last_log: None,
    })
}

fn chain_view(plan: &LaunchPlan) -> Vec<ChainStepView> {
    plan.chain
        .iter()
        .map(|c| ChainStepView {
            renderer: c.renderer.clone(),
            vulkan_driver: c.vulkan_driver.clone(),
            layer: c.why.clone(),
        })
        .collect()
}

// --- plan ----------------------------------------------------------------------------------------

/// The plan of one launch, for the sessions composer (`ProductSteps::plan`, WP-1.5): the same
/// inputs as `wintomac plan`, with the shim `wtm-shim::ensure` made (`None` = no shim) and the
/// launch's options (`run --diagnostics` → `LaunchOptions { diagnostics, loaddll, .. }`).
///
/// A launch plans only with the renderer artifacts that are on disk ([`World::on_disk`]): the
/// projection of `plan` counts every onboarding artifact as installed, and a launch that names one
/// that is not there fails at reconcile (a link target missing) or at load (WP-3.9: wined3d-GL's
/// GL module, R30).
///
/// Every Windows plan also carries `controllers::winebus_ops` (WP-4.5's raw-HID knobs, M4
/// contracts C1). It is [`launch_attempt`]'s plan at the start of the loop.
#[allow(dead_code)] // WP-1.5 calls it from `services::sessions`
pub(crate) async fn launch_plan(
    s: &Services,
    target: PlanTarget,
    renderer: Option<RendererId>,
    args: Vec<String>,
    shim: Option<ShimRef>,
    options: LaunchOptions,
) -> Result<LaunchPlan, CoreError> {
    let a = launch_attempt(
        s,
        target,
        renderer,
        args,
        shim,
        options,
        FallbackCursor::default(),
    )
    .await?;
    Ok(a.plan)
}

/// One attempt of a launch's self-healing loop (§10.5, §10.6; M4 contracts C2): the plan, and
/// what the loop needs around it.
#[derive(Debug, Clone)]
#[allow(dead_code)] // the sessions composer (WP-4.2) reads `learn`, `api` and `probe`
pub(crate) struct LaunchAttempt {
    pub(crate) plan: LaunchPlan,
    /// The learned context (`None` for `--exe` runs): `learned::after_attempt` records against it.
    pub(crate) learn: Option<LearnContext>,
    /// The API the plan renders (for "Needs attention").
    pub(crate) api: Option<GfxApi>,
    /// The canary probe this Mac still owes the chosen step (§10.6): the composer runs it in a
    /// throwaway clone of the game's prefix ([`probe_plan`], `prefix::throwaway_clone`), records
    /// the verdict (`learned::record_probe`) and plans again.
    pub(crate) probe: Option<ProbeCase>,
    /// The inputs the plan was made from: the composer records them as `inputs.json` beside
    /// `plan.json` (M4 contracts A12; WP-4.2 request R1, applied by Core at its merge).
    pub(crate) inputs: PlanInputs,
}

/// [`launch_plan`] at a point of the loop: `cursor` holds the attempts made so far (the
/// `LoopStep.cursor` of `learned::after_attempt`).
///
/// A library game's plan carries what was learned (the winner first, probation per renderer,
/// failed probes rejected), its learned context, and the probe this Mac still owes the chosen
/// step (§10.6); an `--exe` run has neither.
pub(crate) async fn launch_attempt(
    s: &Services,
    target: PlanTarget,
    renderer: Option<RendererId>,
    args: Vec<String>,
    shim: Option<ShimRef>,
    options: LaunchOptions,
    cursor: FallbackCursor,
) -> Result<LaunchAttempt, CoreError> {
    let data = s.root.data.clone();
    let game = match &target {
        PlanTarget::Game(id) => Some(id.clone()),
        PlanTarget::Exe(_) => None,
    };
    let r = blocking(move || {
        let w = world(&data)?.on_disk();
        let subject = load_subject(&data, &target)?;
        let asked = Asked {
            renderer: renderer.as_ref(),
            args: &args,
        };
        let p = plan_resolved(&w, &subject, asked, Some(shim), options, cursor)?;
        let probe = match &p.learn {
            Some(_) => {
                let probes = super::learned::load_probes(&data)?;
                wtm_plan::probe::probe_case(&p.inputs, &p.plan, &probes)
            }
            None => None,
        };
        let mut plan = p.plan;
        plan.prefix_ops
            .extend(super::controllers::winebus_ops(&data)?);
        Ok(LaunchAttempt {
            plan,
            learn: p.learn,
            api: p.route.api,
            probe,
            inputs: p.inputs,
        })
    })
    .await;
    with_drive_notice(s, game, r).await
}

/// The plan of `case`'s probe (§10.6) for `target`: the test app from `apps` (`testapps/bin`) in
/// `clone`, a throwaway clone of the game's prefix (never the game's own: refused
/// `invalid_input`), on the step's renderer with the compiled-in defaults
/// (`wtm_plan::probe::probe_inputs`).
pub(crate) async fn probe_plan(
    s: &Services,
    target: PlanTarget,
    case: ProbeCase,
    clone: InstalledPrefix,
    apps: UnixPath,
) -> Result<LaunchPlan, CoreError> {
    let data = s.root.data.clone();
    blocking(move || {
        let w = world(&data)?.on_disk();
        let subject = load_subject(&data, &target)?;
        let p = plan_resolved(
            &w,
            &subject,
            Asked::default(),
            Some(None),
            LaunchOptions::default(),
            FallbackCursor::default(),
        )?;
        if clone.meta.id == p.plan.prefix {
            return Err(CoreError::invalid_input(format!(
                "a probe never runs in the game's own prefix {}",
                clone.meta.id
            )));
        }
        let inputs = wtm_plan::probe::probe_inputs(&p.inputs, &case, clone, &apps)
            .ok_or_else(|| CoreError::invalid_input(format!("{} has no probe", case.app)))?;
        Ok(wtm_plan::plan(&inputs)?)
    })
    .await
}

/// The probe `canary --game` runs for `target` (§10.6): its plan's chosen step, or `renderer`
/// when named (its probe key on the game's route), whether or not this Mac has a verdict yet.
/// The plan leaves this Mac's probe verdicts out (`wtm_plan::probe::forget_probes`), so a
/// renderer whose probe failed is probed again rather than refused, and its new verdict replaces
/// the old one (re-validation, §10.6).
pub(crate) async fn probe_case_for(
    s: &Services,
    target: PlanTarget,
    renderer: Option<RendererId>,
) -> Result<ProbeCase, CoreError> {
    let data = s.root.data.clone();
    blocking(move || {
        let w = world(&data)?.on_disk();
        let subject = load_subject(&data, &target)?;
        let asked = Asked {
            renderer: renderer.as_ref(),
            args: &[],
        };
        let p = plan_resolved(
            &w,
            &subject,
            asked,
            Some(None),
            LaunchOptions::default(),
            FallbackCursor::default(),
        )?;
        let mut inputs = p.inputs;
        let probes = super::learned::load_probes(&data)?;
        let plan = if wtm_plan::probe::forget_probes(&mut inputs, &probes) > 0 {
            wtm_plan::plan(&inputs)?
        } else {
            p.plan
        };
        let none = || {
            CoreError::invalid_input(format!(
                "{} has no renderer step to probe on this Mac",
                subject.game.id
            ))
        };
        let choice = plan.chosen_choice().ok_or_else(none)?;
        if renderer.as_ref().is_some_and(|r| r != &choice.renderer) {
            return Err(CoreError::invalid_input(format!(
                "{} cannot run on {}: the planner rejected it",
                subject.game.id,
                renderer.as_ref().map_or("", |r| r.as_str())
            )));
        }
        wtm_plan::probe::probe_case(&inputs, &plan, &[]).ok_or_else(none)
    })
    .await
}

/// The prefix a launch of `target` runs in (the game's own, or the Steam prefix): what
/// `canary --game` clones for its probe.
pub(crate) async fn launch_prefix(s: &Services, target: PlanTarget) -> Result<PrefixId, CoreError> {
    let data = s.root.data.clone();
    blocking(move || {
        let w = world(&data)?.on_disk();
        let subject = load_subject(&data, &target)?;
        let p = plan_resolved(
            &w,
            &subject,
            Asked::default(),
            Some(None),
            LaunchOptions::default(),
            FallbackCursor::default(),
        )?;
        Ok(p.plan.prefix)
    })
    .await
}

/// `doctor --reindex` for the library (M4 contracts C4): imports an M3 root's `.route` files into
/// `learned_routes` (`learned::reindex_routes`); the number of rows. The `.game` records stay the
/// library's index of local games: no accessor of `state.sqlite`'s `games` table exists yet
/// (contract-changes "M4: WP-4.1"), and the parked `.learned` files never shipped.
pub(crate) fn reindex(data: &Path) -> Result<u32, CoreError> {
    super::learned::reindex_routes(data)
}

/// An M3 root's learned route for `id` (`library/.index/<id>.route`), read until `doctor
/// --reindex` imports it.
pub(crate) fn legacy_route(data: &Path, id: &GameId) -> Result<Option<bool>, CoreError> {
    Ok(index::get_route(data, id)?.map(|r| r.needs_steam_client))
}

/// Writes an M3 `.route` file (tests make M3 roots with it).
#[cfg(test)]
pub(crate) fn index_put_route_for_tests(data: &Path, id: &GameId, needs_steam_client: bool) {
    index::put_route(data, id, index::LearnedRoute { needs_steam_client })
        .expect("write a .route file");
}

/// Removes an M3 `.route` file for `id`; `false` if there was none.
pub(crate) fn legacy_route_remove(data: &Path, id: &GameId) -> Result<bool, CoreError> {
    index::remove_route(data, id)
}

/// Every M3 `.route` file of the root, as `(game, needs_steam_client)`.
pub(crate) fn legacy_routes(data: &Path) -> Result<Vec<(GameId, bool)>, CoreError> {
    index::routes(data)
}

/// The directory `d:` maps in the prefix [`launch_plan`] plans against (`prefix_for`: the
/// subject's install root, which is the program's directory for `--exe`, the indexed exe's for a
/// local game, and the install folder `steamapps/common/<installdir>` for a DRM-free Steam
/// title, §9.4). The composer's step 3 hands it to the prefix service (WP-1.2's
/// `prefix::ensure_for_launch`), which maps it in the real prefix.
///
/// A launch into the shared Steam prefix maps no `d:` (§9.6: one letter per library folder,
/// none per launch), so it is refused here (`Unsupported`) rather than let the prefix service
/// re-scope the Steam prefix: the composer passes no drive for a plan whose `steam` is set
/// (contract-changes WP-3.9 item 4, WP-3.2).
pub(crate) async fn launch_drive_root(
    s: &Services,
    target: &PlanTarget,
) -> Result<UnixPath, CoreError> {
    let data = s.root.data.clone();
    let target = target.clone();
    blocking(move || {
        let subject = load_subject(&data, &target)?;
        if subject.game.steam_appid.is_some() {
            let w = world(&data)?;
            // The scanned subject, not a Godot 4 build's launch API (`launch_subject`): whether
            // the route goes to the Steam prefix is the placement's alone (§10.3 rule 1), never
            // the API's, which could only add a planner error here for the callers that want
            // the install root (storage, the game's folder).
            let c = config_for(&data, &subject, None, &[])?.config;
            let (inputs, _) = base_inputs(&w, &subject, c, LaunchOptions::default())?;
            if wtm_plan::route(&inputs)?.steam_prefix.is_some() {
                return Err(CoreError::unsupported(format!(
                    "{} launches into the Steam prefix, which maps no d: per launch",
                    subject.game.id
                )));
            }
        }
        subject
            .game
            .install
            .map(|i| i.root)
            .ok_or_else(|| CoreError::not_found(format!("{} is not installed", subject.game.id)))
    })
    .await
}

/// The program a launch of `target` starts, as a host path: where its shim's icon comes from.
pub(crate) fn launch_exe(data: &Path, target: &PlanTarget) -> Result<Option<PathBuf>, CoreError> {
    let subject = load_subject(data, target)?;
    Ok(subject
        .game
        .install
        .map(|i| i.root.join(&i.entry.exe).as_path().to_path_buf()))
}

/// The plan after `Advance::RerouteToSteam` (§7.6, §10.5; WP-3.9), for the sessions composer
/// (WP-3.2): `from` ended `SteamNotReady` (or with a DRM signature) in the game's own prefix.
/// The game's learned route (`needs_steam_client = true`) is recorded (`learned_routes`), so every later
/// plan, `game explain` included, routes it to the Steam prefix; the returned job copies its
/// saves there (`MigrateSaves { from, to }`, WP-3.3). `renderer`, `args`, `shim` and `options`
/// as for [`launch_plan`] (the shim of the Steam prefix's runtime). The game's page and tile change
/// with the route (`GameDetail.steam_route`, `GameSummary.needs_steam_client`), so it emits
/// `LibraryEvent::Changed` for the game: an open page reads it again and says that the next Play
/// goes through Steam as soon as the session that needed Steam ends (kickoff §11a decision 3).
#[allow(dead_code)] // WP-3.2 calls it from `services::sessions`
pub(crate) async fn reroute_to_steam(
    s: &Services,
    target: PlanTarget,
    from: LaunchPlan,
    renderer: Option<RendererId>,
    args: Vec<String>,
    shim: Option<ShimRef>,
    options: LaunchOptions,
) -> Result<(LaunchPlan, JobKind), CoreError> {
    let data = s.root.data.clone();
    let (plan, job, game) = blocking(move || {
        let w = world(&data)?.on_disk();
        let subject = load_subject(&data, &target)?;
        if subject.game.steam_appid.is_none() {
            return Err(wtm_plan::Error::NotASteamTitle(subject.game.id.clone()).into());
        }
        let subject = launch_subject(&data, &subject, &args)?.into_owned();
        let c = config_for(&data, &subject, renderer.as_ref(), &args)?.config;
        let (mut inputs, steam_prefix) = base_inputs(&w, &subject, c, options)?;
        let steam_prefix = steam_prefix.ok_or_else(|| {
            CoreError::not_found(format!(
                "{} cannot move to the Steam prefix: the Steam lane's runtime is not installed",
                subject.game.id
            ))
        })?;
        inputs.shim = shim;
        let r = wtm_plan::reroute_to_steam(&inputs, &from, &steam_prefix)?;
        super::learned::put_route(&data, &subject.game.id, true)?;
        let job = r.migrate_saves();
        Ok((r.plan, job, subject.game.id))
    })
    .await?;
    s.bus.emit(wtm_model::CoreEvent::Library(
        wtm_model::LibraryEvent::Changed { ids: vec![game] },
    ));
    Ok((plan, job))
}

pub(crate) async fn plan(s: &Services, r: PlanRequest) -> Result<PlanView, CoreError> {
    let data = s.root.data.clone();
    let target_game = match &r.target {
        PlanTarget::Game(id) => Some(id.clone()),
        PlanTarget::Exe(_) => None,
    };
    let view = blocking(move || {
        let w = world(&data)?;
        let subject = load_subject(&data, &r.target)?;
        let asked = Asked {
            renderer: r.renderer.as_ref(),
            args: &[],
        };
        let p = plan_resolved(
            &w,
            &subject,
            asked,
            None,
            LaunchOptions::default(),
            FallbackCursor::default(),
        )?;
        let (game, exe) = match &r.target {
            PlanTarget::Game(id) => (Some(id.clone()), None),
            PlanTarget::Exe(path) => (None, Some(path.clone())),
        };
        Ok(PlanView {
            game,
            exe,
            prefix: Some(p.plan.prefix.clone()),
            runtime: p.plan.runtime.id.clone(),
            lane: p.route.lane.to_string(),
            launch_model: p.plan.launch_model.key().to_owned(),
            sync: p.plan.sync,
            chain: chain_view(&p.plan),
            values: values(&data, &p, &subject.scan),
            rejections: p.plan.rejected.clone(),
            inputs_hash: p.plan.provenance.inputs_hash.to_hex(),
        })
    })
    .await;
    with_drive_notice(s, target_game, view).await
}

// --- the library ---------------------------------------------------------------------------------

/// A library game with its scan and plan (or why it has none).
struct Entry {
    id: GameId,
    title: String,
    subject: Option<Subject>,
    planned: Result<Planned, CoreError>,
    /// What the owned list and the install record add to a Steam title.
    facts: SteamFacts,
}

/// [`Entry::facts`]: all `false` and `None` for anything else.
#[derive(Debug, Clone, Copy, Default)]
struct SteamFacts {
    /// The state of an owned title that nothing here installed (it has no plan to say).
    owned_state: Option<GameState>,
    mac_native: bool,
    linux_only: bool,
    update_available: bool,
}

impl Entry {
    fn planned_from(
        w: &World,
        id: GameId,
        title: String,
        sub: Result<Subject, CoreError>,
    ) -> Entry {
        match sub {
            Ok(sub) => {
                let planned = plan_resolved(
                    w,
                    &sub,
                    Asked::default(),
                    None,
                    LaunchOptions::default(),
                    FallbackCursor::default(),
                );
                Entry {
                    id,
                    title,
                    subject: Some(sub),
                    planned,
                    facts: SteamFacts::default(),
                }
            }
            Err(e) => Entry {
                id,
                title,
                subject: None,
                planned: Err(e),
                facts: SteamFacts::default(),
            },
        }
    }

    /// An owned Steam title that is not in a library folder: a tile with no plan.
    fn owned(t: &OwnedTitle) -> Entry {
        let id = GameId::steam(t.appid);
        Entry {
            title: t.title.clone(),
            subject: None,
            planned: Err(CoreError::not_found(format!("{id} is not installed"))),
            facts: SteamFacts {
                owned_state: Some(t.state),
                mac_native: t.mac_native,
                linux_only: t.linux_only,
                update_available: false,
            },
            id,
        }
    }

    /// A Steam title whose only copy is in the library folder `f`, which is not connected
    /// (decision 28, as in Steam): a tile with no plan, "Not installed", whose Install installs
    /// it again in a connected folder. Its title: the index record's, else PICS's name, else the
    /// install record's `installdir`, else the id.
    fn away(data: &Path, appid: u32, f: &wtm_model::LibraryFolder) -> Entry {
        let id = GameId::steam(appid);
        let title = index::get(data, &id)
            .ok()
            .flatten()
            .map(|r| r.title)
            .or_else(|| wtm_steam::pics::PicsSummary::read(data, appid).and_then(|p| p.name))
            .or_else(|| {
                wtm_steam::installs::InstallRecord::read(data, appid)
                    .ok()
                    .flatten()
                    .map(|r| r.installdir)
            })
            .unwrap_or_else(|| id.to_string());
        Entry {
            title,
            subject: None,
            planned: Err(copy_away(&id, appid, f)),
            facts: SteamFacts {
                owned_state: Some(GameState::NotInstalled),
                ..SteamFacts::default()
            },
            id,
        }
    }

    /// What the owned list says about this title (nothing when it is not on it).
    fn with_owned(mut self, t: Option<&OwnedTitle>) -> Entry {
        if let Some(t) = t {
            self.facts.mac_native = t.mac_native;
            self.facts.linux_only = t.linux_only;
        }
        self
    }

    /// A local game from its index record.
    fn load(w: &World, record: Record) -> Entry {
        let sub =
            interim::scan_exe(record.exe.as_path()).and_then(|scan| record_subject(&record, scan));
        Entry::planned_from(w, record.id, record.title, sub)
    }

    /// An installed Steam title (the index record's title when one exists).
    fn load_steam(w: &World, appid: u32) -> Entry {
        let id = GameId::steam(appid);
        let sub = load_steam_subject(&w.data, &id, appid);
        let title = match &sub {
            Ok(s) => s.game.title.clone(),
            Err(_) => steam::installed_title(&w.data, appid)
                .ok()
                .flatten()
                .map_or_else(|| id.to_string(), |t| t.name),
        };
        let mut e = Entry::planned_from(w, id, title, sub);
        e.facts.update_available = manage::update_available(&w.data, appid);
        e
    }

    /// The entry of `id`, or `NotFound` when it is neither indexed nor an installed Steam title.
    fn of(w: &World, id: &GameId) -> Result<Entry, CoreError> {
        if let Some(appid) = id.steam_appid() {
            if steam::installed_title(&w.data, appid)?.is_none() {
                if let Some(f) = disconnected_folder(&w.data, id) {
                    return Ok(Entry::away(&w.data, appid, &f));
                }
                return Err(not_in_library(&w.data, id));
            }
            return Ok(Entry::load_steam(w, appid));
        }
        let rec = index::get(&w.data, id)?.ok_or_else(|| not_in_library(&w.data, id))?;
        Ok(Entry::load(w, rec))
    }

    fn state(&self) -> GameState {
        if let Some(s) = self.facts.owned_state {
            return s;
        }
        match (&self.subject, &self.planned) {
            (None, _) => GameState::Unavailable,
            // Every renderer failed for this build and nothing won since (§10.5).
            (Some(_), Ok(p)) if p.attention.is_some() => GameState::NeedsAttention,
            (Some(_), Ok(_)) => GameState::Installed,
            (Some(_), Err(_)) => GameState::NeedsAttention,
        }
    }

    /// Whether the next launch goes into the Steam prefix (the planner's routing, §10.3 rule 1),
    /// else whether the scan's DRM needs the client.
    fn needs_steam_client(&self) -> bool {
        match &self.planned {
            Ok(p) => p.route.steam_prefix.is_some(),
            Err(_) => self
                .subject
                .as_ref()
                .is_some_and(|s| s.game.drm.needs_steam_client() && s.game.steam_appid.is_some()),
        }
    }

    /// The tile (M4 contracts C1, D2): the rating and its staleness from `compat::rating_for`
    /// (WP-4.3; `Untested` without a plan), the anti-cheat verdict and the hand-off of a Steam
    /// title (`compat::anticheat_for`, `linux::handler_view`), the launcher from the scan, else,
    /// for an owned Steam title that is not installed, the one its PICS launch entry names
    /// (`steam::titles::launcher_for`, as `steam library --filter needs-launcher` counts it;
    /// WP-4.6 request 4, wired by Core).
    fn summary(&self, data: &Path) -> GameSummary {
        let (rating, staleness) = self.rating(data);
        let appid = self.id.steam_appid();
        GameSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            state: self.state(),
            rating,
            renderer: self
                .planned
                .as_ref()
                .ok()
                .and_then(|p| p.plan.chosen_choice())
                .map(|c| c.renderer.clone()),
            needs_steam_client: self.needs_steam_client(),
            mac_native: self.facts.mac_native,
            linux_only: self.facts.linux_only,
            update_available: self.facts.update_available,
            stale: staleness.is_some(),
            anticheat_support: appid.and_then(|a| super::compat::anticheat_for(data, a)),
            launcher: self.launcher(data),
            handler: appid.and_then(|a| {
                super::linux::handler_view(data, a, self.facts.mac_native, self.facts.linux_only)
            }),
        }
    }

    /// The launcher the title needs ([`Entry::summary`]): the subject's scan, else (no subject:
    /// an owned Steam title that is not installed) the Steam service's.
    fn launcher(&self, data: &Path) -> Option<String> {
        match &self.subject {
            Some(s) => s.scan.profile.launcher.clone(),
            None => self
                .id
                .steam_appid()
                .and_then(|a| super::steam::titles::launcher_for(data, a)),
        }
    }

    /// `compat::rating_for` over the plan's resolution and its routed facts (the scan, lane,
    /// renderer, API and macOS, for the staleness check; M4 contracts C1), `Untested` without a
    /// plan.
    fn rating(&self, data: &Path) -> (Rating, Option<crate::api::StalenessView>) {
        match &self.planned {
            Ok(p) => super::compat::rating_for(data, &p.resolution, &p.facts),
            Err(_) => (Rating::Untested, None),
        }
    }
}

fn scan_view(game: &GameId, p: &ApiProfile, api: Option<GfxApi>) -> ScanView {
    ScanView {
        game: game.clone(),
        api: api.or_else(|| p.apis.iter().next().copied()),
        bitness: p.bitness,
        engine: p.engine.clone(),
        drm: p.drm.clone().unwrap_or(DrmKind::None),
        anticheat: p.anticheat.first().cloned(),
        launcher: p.launcher.clone(),
        redists: p.redists.clone(),
        manifest_only: false,
    }
}

fn matches(data: &Path, e: &Entry, f: LibraryFilter) -> bool {
    let sum = e.summary(data);
    match f {
        LibraryFilter::Installed => sum.state == GameState::Installed,
        LibraryFilter::PlaysWell => matches!(sum.rating, Rating::Platinum | Rating::Gold),
        LibraryFilter::Steam => e.id.steam_appid().is_some(),
        LibraryFilter::NeedsSteamClient => sum.needs_steam_client,
        LibraryFilter::MacNative => sum.mac_native,
        LibraryFilter::LinuxOnly => sum.linux_only,
        LibraryFilter::NeedsAttention => sum.state == GameState::NeedsAttention,
        LibraryFilter::NeedsLauncher => sum.launcher.is_some(),
    }
}

/// The signed-in account's owned titles, or none: the library still lists what is installed when
/// the cached list cannot be read.
async fn owned_titles(s: &Services) -> Vec<OwnedTitle> {
    manage::owned_titles(s).await.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "the library lists no owned Steam titles");
        Vec::new()
    })
}

pub(crate) async fn games_list(s: &Services, q: GameQuery) -> Result<GamePage, CoreError> {
    let owned = owned_titles(s).await;
    let data = s.root.data.clone();
    blocking(move || {
        // A `steam:` record only names its title's entry and slug: the title is an installed
        // one (below), or an owned one, or it is gone.
        let records: Vec<Record> = index::list(&data)?
            .into_iter()
            .filter(|r| r.id.steam_appid().is_none())
            .collect();
        let titles = steam::installed_titles(&data)?;
        let installed: Vec<u32> = titles.iter().map(|t| t.appid).collect();
        // Its only copy on a disk that is not connected: still listed, "Not installed" (decision
        // 28, as in Steam), whether or not the account owns it.
        let away = disconnected_titles(&data, &installed);
        if records.is_empty() && titles.is_empty() && owned.is_empty() && away.is_empty() {
            return Ok(GamePage {
                games: Vec::new(),
                total: 0,
                offset: q.offset,
            });
        }
        let w = world(&data)?;
        let needle = q.search.as_deref().map(str::to_lowercase);
        let wanted = |title: &str| {
            needle
                .as_deref()
                .is_none_or(|n| title.to_lowercase().contains(n))
        };
        let mut entries: Vec<Entry> = records
            .into_iter()
            .filter(|r| wanted(&r.title))
            .map(|r| Entry::load(&w, r))
            .collect();
        let owned_of = |appid: u32| owned.iter().find(|t| t.appid == appid);
        entries.extend(
            titles
                .iter()
                .filter(|t| wanted(&t.name))
                .map(|t| Entry::load_steam(&w, t.appid).with_owned(owned_of(t.appid))),
        );
        entries.extend(
            away.iter()
                .map(|(a, f)| Entry::away(&data, *a, f).with_owned(owned_of(*a)))
                .filter(|e| wanted(&e.title)),
        );
        entries.extend(
            owned
                .iter()
                .filter(|t| {
                    wanted(&t.title)
                        && !installed.contains(&t.appid)
                        && !away.iter().any(|(a, _)| *a == t.appid)
                })
                .map(Entry::owned),
        );
        entries.sort_by(|a, b| {
            a.title
                .to_lowercase()
                .cmp(&b.title.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        let all: Vec<GameSummary> = entries
            .into_iter()
            .filter(|e| q.filters.iter().all(|f| matches(&data, e, *f)))
            .map(|e| e.summary(&data))
            .collect();
        let total = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let take = if q.limit == 0 {
            usize::MAX
        } else {
            q.limit as usize
        };
        Ok(GamePage {
            games: all.into_iter().skip(q.offset as usize).take(take).collect(),
            total,
            offset: q.offset,
        })
    })
    .await
}

pub(crate) async fn game_get(s: &Services, id: GameId) -> Result<GameDetail, CoreError> {
    let owned = match id.steam_appid() {
        Some(appid) => owned_titles(s).await.into_iter().find(|t| t.appid == appid),
        None => None,
    };
    let data = s.root.data.clone();
    blocking(move || {
        let w = world(&data)?;
        let e = match (Entry::of(&w, &id), &owned) {
            // An owned title that is not installed has a page too: it offers Install.
            (Err(e), Some(t)) if e.kind == ErrorKind::NotFound => Entry::owned(t),
            (e, t) => e?.with_owned(t.as_ref()),
        };
        let planned = e.planned.as_ref().ok();
        let builds = e
            .subject
            .as_ref()
            .map(|s| {
                vec![GameBuild {
                    platform: Platform::Windows,
                    arches: vec![match s.scan.profile.bitness {
                        Some(Bitness::X86) => CpuArch::X86,
                        _ => CpuArch::X86_64,
                    }],
                    drm: s.game.drm.clone(),
                }]
            })
            .unwrap_or_default();
        let (_, staleness) = e.rating(&data);
        let flag_views = match (planned, &e.subject) {
            (Some(p), Some(sub)) => super::compat::flag_views(&data, &p.config, &sub.scan.profile),
            _ => Vec::new(),
        };
        // Kickoff §11a decision 3: the loop records the route and does not relaunch, so the page
        // says where the next Play goes. Best-effort, like the plan above: an unreadable M3
        // `.route` file only fails the plan (`e.planned`), so it must not take the page down.
        let steam_route = super::learned::route(&data, &id).unwrap_or_else(|e| {
            tracing::warn!(game = %id, error = %e, "the learned route is unreadable");
            None
        }) == Some(true);
        Ok(GameDetail {
            summary: e.summary(&data),
            builds,
            scan: e
                .subject
                .as_ref()
                .map(|s| scan_view(&id, &s.scan.profile, planned.and_then(|p| p.route.api))),
            prefix: planned.map(|p| p.plan.prefix.clone()),
            steam_prefix: planned
                .is_some_and(|p| p.plan.prefix.kind() == wtm_model::PrefixIdKind::Steam),
            chain: planned
                .map(|p| p.plan.chain.iter().map(|c| c.renderer.clone()).collect())
                .unwrap_or_default(),
            game_mode: None,
            // §12.3: Steam titles only (via the client in the Steam prefix, else not synced).
            cloud: planned.and_then(|p| wtm_plan::cloud_policy(&p.inputs)),
            steam_launch: planned.and_then(|p| p.plan.steam.as_ref().map(|n| n.launch)),
            flags: planned
                .map(|p| p.config.known_issues.clone())
                .into_iter()
                .flatten()
                .chain(
                    id.steam_appid()
                        .map_or_else(Vec::new, |a| manage::flags(&data, a)),
                )
                .collect(),
            last_session: super::sessions::last_session(&data, &id),
            install_dir: e
                .subject
                .as_ref()
                .map(|_| PathRef(format!("game-install:{id}"))),
            verify_offered: id
                .steam_appid()
                .is_some_and(|a| manage::verify_offered(&data, a)),
            flag_views,
            staleness,
            attention: planned.and_then(attention_view),
            learned: planned.and_then(|p| {
                p.inputs.learned.as_ref().map(|w| LearnedView {
                    renderer: w.key.renderer.clone(),
                    wins: w.wins,
                })
            }),
            launch_variants: id
                .steam_appid()
                .map_or_else(Vec::new, |a| manage::launch_variants(&data, a)),
            steam_route,
            other_copies: id
                .steam_appid()
                .map_or_else(Vec::new, |a| other_copies(&data, a)),
            // Best-effort like the facts above: an unreadable record only hides the delete.
            files_deletable: id.steam_appid().is_none()
                && index::get(&data, &id)
                    .ok()
                    .flatten()
                    .is_some_and(|r| own_files(&data, &r).is_some()),
        })
    })
    .await
}

/// The cached picture of `game` (CCR-3.5-1), in the layout `wtm_steam::art` writes: `None` for a
/// game with no art.
pub(crate) async fn art_file(
    s: &Services,
    game: GameId,
    kind: ArtKind,
) -> Result<Option<ArtFile>, CoreError> {
    use wtm_steam::library::store::ArtKind as Stored;
    let kind = match kind {
        ArtKind::Capsule => Stored::Capsule,
        ArtKind::Header => Stored::Header,
        ArtKind::Hero => Stored::Hero,
        ArtKind::Logo => Stored::Logo,
        ArtKind::Icon => Stored::Icon,
    };
    let cache = wtm_steam::art::ArtCache::of_data(&s.root.data);
    blocking(move || {
        Ok(cache.file(&game, kind).map(|path| {
            let mime = match path.extension().and_then(|e| e.to_str()) {
                Some("png") => "image/png",
                Some("webp") => "image/webp",
                _ => "image/jpeg",
            };
            ArtFile { path, mime }
        }))
    })
    .await
}

pub(crate) async fn game_add_local(
    s: &Services,
    r: AddLocalGame,
) -> Result<GameSummary, CoreError> {
    let data = s.root.data.clone();
    blocking(move || {
        let exe = picked_exe(&r.exe)?;
        if !exe.as_str().to_ascii_lowercase().ends_with(".exe") {
            return Err(CoreError::invalid_input("Pick a Windows program (.exe)."));
        }
        // Refuse anything that is not an x86/x64 PE before it joins the library.
        interim::scan_exe(exe.as_path())?;
        let id = index::local_id(&exe)?;
        let w = world(&data)?;
        if let Some(existing) = index::get(&data, &id)? {
            return Ok(Entry::load(&w, existing).summary(&data));
        }
        let title = r
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map_or_else(|| exe_title(&exe), str::to_owned);
        let record = Record {
            id,
            slug: free_slug(&data, &wtm_model::slug(&title))?,
            title,
            exe,
            install_root: None,
            args: Vec::new(),
        };
        index::put(&data, &record)?;
        Ok(Entry::load(&w, record).summary(&data))
    })
    .await
}

/// `slug`, or `slug-2`, `slug-3`, … when another game in the library has it (WP-4.1 task 17):
/// prefix (`g-<slug>-<rt8>`) and shim names come from the slug, so two games with one title would
/// otherwise share a prefix and a shim. The library's games are the index's and the installed
/// Steam titles without a record (their slug comes from the app manifest's name), as
/// [`remove_shims`] counts them.
fn free_slug(data: &Path, slug: &str) -> Result<String, CoreError> {
    let records = index::list(data)?;
    let titles: Vec<String> = steam::installed_titles(data)?
        .into_iter()
        .filter(|t| !records.iter().any(|r| r.id == GameId::steam(t.appid)))
        .map(|t| wtm_model::slug(&t.name))
        .collect();
    let taken: std::collections::BTreeSet<String> =
        records.into_iter().map(|r| r.slug).chain(titles).collect();
    if !taken.contains(slug) {
        return Ok(slug.to_owned());
    }
    (2u32..)
        .map(|n| format!("{slug}-{n}"))
        .find(|c| !taken.contains(c))
        .ok_or_else(|| CoreError::internal(format!("no free slug for {slug}")))
}

/// `game install-from` (WP-4.7's `library/installer.rs`, M4 contracts C1, E7).
pub(crate) async fn game_run_installer(
    s: &Services,
    path: String,
    o: InstallerOptions,
) -> Result<JobIdDto, CoreError> {
    installer::run(s, path, o).await
}

/// A library game's title, for a job's title (contract-changes "M4.5: polish" item 1): a Steam
/// title's name ([`super::steam::app_name`]), else the record's. Local reads only.
pub(crate) fn game_title(data: &Path, id: &GameId) -> Option<String> {
    id.steam_appid()
        .and_then(|a| super::steam::app_name(data, a))
        .or_else(|| index::get(data, id).ok().flatten().map(|r| r.title))
        .filter(|t| !t.trim().is_empty())
}

/// The record of `id`, or `NotFound` before any job starts.
async fn record(data: &Path, id: &GameId) -> Result<Record, CoreError> {
    let (data, id) = (data.to_path_buf(), id.clone());
    blocking(move || index::get(&data, &id)?.ok_or_else(|| not_in_library(&data, &id))).await
}

pub(crate) async fn game_scan(s: &Services, id: GameId) -> Result<JobIdDto, CoreError> {
    let data = s.root.data.clone();
    {
        // `NotFound` before any job starts.
        let (data, target) = (data.clone(), PlanTarget::Game(id.clone()));
        blocking(move || load_subject(&data, &target).map(|_| ())).await?;
    }
    let kind = JobKind::ScanGame(id.clone());
    let job = s.jobs.start(
        &kind,
        crate::services::jobs::titles::label(&data, &kind, format!("Scan {id}")),
        move |_cx| {
            let data = data.clone();
            let id = id.clone();
            async move {
                blocking(move || {
                    let sub = load_subject(&data, &PlanTarget::Game(id.clone()))?;
                    let w = world(&data)?;
                    let api = plan_resolved(
                        &w,
                        &sub,
                        Asked::default(),
                        None,
                        LaunchOptions::default(),
                        FallbackCursor::default(),
                    )
                    .ok()
                    .and_then(|p| p.route.api);
                    Ok(JobResult::Scan(scan_view(&id, &sub.scan.profile, api)))
                })
                .await
            }
        },
    );
    Ok(JobIdDto { job })
}

pub(crate) async fn game_explain(
    s: &Services,
    id: GameId,
) -> Result<EffectiveConfigView, CoreError> {
    let data = s.root.data.clone();
    blocking(move || {
        let w = world(&data)?;
        let subject = load_subject(&data, &PlanTarget::Game(id.clone()))?;
        match try_plan(&w, &subject, Asked::default())? {
            Ok(p) => Ok(EffectiveConfigView {
                game: id,
                prefix: Some(p.plan.prefix.clone()),
                runtime: Some(p.plan.runtime.id.clone()),
                chain: chain_view(&p.plan),
                values: values(&data, &p, &subject.scan),
                rejections: p.plan.rejected.clone(),
            }),
            // "Why?" matters most when nothing works: every rejection, no chain.
            Err(PlanError::NoViableRenderer { rejected, .. }) => Ok(EffectiveConfigView {
                game: id,
                prefix: None,
                runtime: None,
                chain: Vec::new(),
                values: Vec::new(),
                rejections: rejected,
            }),
            Err(e) => Err(e.into()),
        }
    })
    .await
}

/// Replaces the game's stored user layer (`compat::overrides_set`, WP-4.3; M4 contracts C1, D1)
/// and answers with the "Why?" view it leads to. `NotFound` for a game not in the library.
pub(crate) async fn game_overrides_set(
    s: &Services,
    id: GameId,
    o: UserOverridesDto,
) -> Result<EffectiveConfigView, CoreError> {
    let data = s.root.data.clone();
    let game = id.clone();
    blocking(move || {
        load_subject(&data, &PlanTarget::Game(game.clone()))?;
        super::compat::overrides_set(&data, &game, &o)
    })
    .await?;
    game_explain(s, id).await
}

/// The stored user layer of a game (M4 contracts D1): `compat::overrides_get` (WP-4.3's store),
/// all `None` while nothing is stored. `NotFound` for a game that is not in the library, as
/// `game_overrides_set` answers.
pub(crate) async fn game_overrides_get(
    s: &Services,
    id: GameId,
) -> Result<UserOverridesView, CoreError> {
    let data = s.root.data.clone();
    blocking(move || {
        load_subject(&data, &PlanTarget::Game(id.clone()))?;
        Ok(super::compat::overrides_get(&data, &id)?.unwrap_or_default())
    })
    .await
}

/// Forgets the renderers the self-healing loop learned for every build of `id` (§10.5), its
/// "Needs attention" records included (`interfaces/cli.md` E1). The next launch is on probation
/// again, from the head of the chain. Its learned route to the Steam prefix (WP-3.9) stays, so a
/// rerouted DRM title does not fail `SteamNotReady` and migrate its saves again; probe verdicts
/// stay too (they belong to this Mac, not to the game). `NotFound` for a game that is not in the
/// library.
pub(crate) async fn game_reset_learned(s: &Services, id: GameId) -> Result<(), CoreError> {
    let data = s.root.data.clone();
    let game = id.clone();
    let changed = blocking(move || {
        load_subject(&data, &PlanTarget::Game(game.clone()))?;
        super::learned::forget_renderers(&data, &game)
    })
    .await?;
    if changed {
        s.bus.emit(wtm_model::CoreEvent::Library(
            wtm_model::LibraryEvent::Changed { ids: vec![id] },
        ));
    }
    Ok(())
}

/// A local game's files: an installed game's install root (index schema 2), a picked one's its
/// exe's directory.
fn files_root(rec: &Record) -> Option<PathBuf> {
    rec.install_root
        .clone()
        .or_else(|| rec.exe.parent())
        .map(UnixPath::into_path_buf)
}

/// [`files_root`] when the files are wintomac's to delete: a picked program's files are the
/// user's, wherever they live; only installs wintomac made under `library/` (installers, WP-4.7)
/// are wintomac's. `game_remove` deletes only these, and `game_get` says so
/// (`GameDetail.files_deletable`).
fn own_files(data: &Path, rec: &Record) -> Option<PathBuf> {
    let library = data.join("library");
    files_root(rec)
        .filter(|r| r.starts_with(&library) && r != &library && !r.starts_with(index::dir(data)))
}

pub(crate) async fn game_remove(
    s: &Services,
    id: GameId,
    delete_files: bool,
) -> Result<JobIdDto, CoreError> {
    let data = s.root.data.clone();
    if let Some(appid) = id.steam_appid() {
        return Err(CoreError::invalid_input(format!(
            "{id} is a Steam title: uninstall it from its page"
        ))
        .with_detail(format!("`jmac steam uninstall {appid}`")));
    }
    let rec = record(&data, &id).await?;
    let root = files_root(&rec);
    let ours = own_files(&data, &rec).is_some();
    if delete_files && !ours {
        return Err(CoreError::invalid_input(format!(
            "{id}'s files were picked by you and stay where they are; remove it without --delete-files"
        )));
    }
    // Its shims go with it, so nothing may run on them: a live session keeps the game in the
    // library, and so does any other session on those bundles.
    let shim = super::sessions::shim_slug(rec.slug.clone(), &PlanTarget::Game(id.clone()));
    let journal = super::sessions::journal(s);
    let running = {
        let id = id.clone();
        let shim = shim.clone();
        blocking(move || Ok(super::sessions::session_holding(&journal, &id, &shim))).await?
    };
    if let Some(r) = running {
        return Err(CoreError::conflict(format!(
            "{} is running: stop it before you remove {}",
            r.title, rec.title
        )));
    }
    let kind = JobKind::RemoveGame {
        game: id.clone(),
        delete_files,
    };
    let title = crate::services::jobs::titles::label(&data, &kind, format!("Remove {id}"));
    let job = s.jobs.start(&kind, title, move |_cx| {
        let data = data.clone();
        let id = id.clone();
        let root = root.clone();
        let shim = shim.clone();
        async move {
            blocking(move || {
                remove_shims(&data, &id, &shim)?;
                let mut freed = 0u64;
                if delete_files && let Some(r) = &root {
                    freed = dir_size(r);
                    std::fs::remove_dir_all(r)
                        .map_err(|e| CoreError::internal(format!("remove {}: {e}", r.display())))?;
                }
                let removed = u32::from(index::remove(&data, &id)?);
                // Learned results may be lost without harm (§5 rule 1), and the game is already
                // out of the library: a store that cannot be written now (busy, a newer schema)
                // never fails the removal, so a retry never meets `not_found`.
                if let Err(e) = super::learned::forget(&data, &id) {
                    tracing::warn!(game = %id, error = %e, "learned results not forgotten");
                }
                Ok(JobResult::Removal(RemovalResult {
                    removed,
                    freed: Bytes(freed),
                }))
            })
            .await
        }
    });
    Ok(JobIdDto { job })
}

/// Unregisters and deletes a removed game's shims (a bundle LaunchServices knows must not outlive
/// the game). First in the job: a failure leaves the game in the library, to remove again. A new
/// local game gets a slug of its own ([`free_slug`]), but games can still share one: records an
/// M3 build wrote, or a Steam title installed after a local game of the same name. So a shim
/// another game in the library still uses stays. Those are the index's games and the installed
/// Steam titles, which come from their app manifests and have a record only if their launch entry
/// was recorded (as `games_list` reads them).
fn remove_shims(data: &Path, id: &GameId, slug: &str) -> Result<(), CoreError> {
    let records = index::list(data)?;
    let titles = steam::installed_titles(data)?
        .into_iter()
        .map(|t| (GameId::steam(t.appid), wtm_model::slug(&t.name)))
        .filter(|(game, _)| !records.iter().any(|r| r.id == *game));
    let shared = records
        .iter()
        .map(|r| (r.id.clone(), r.slug.clone()))
        .chain(titles)
        .any(|(game, game_slug)| {
            game != *id && super::sessions::shim_slug(game_slug, &PlanTarget::Game(game)) == slug
        });
    if !shared {
        wtm_shim::ShimWriter::new(data.join("shims")).remove_game(slug)?;
    }
    Ok(())
}

fn dir_size(p: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| dir_size(&e.path())).sum())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
