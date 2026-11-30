//! wtm-linux: LinuxRunner seam; v1 classification and steamac hand-off
//!
//! Owner: Team Steam (WP-4.6) (docs/MILESTONES.md). Created empty by WP-0.1.
//!
//! [`SteamacHandOff`] is the product's `LinuxRunner` (M4 contracts C7: `wiring.rs` builds it from
//! `catalog/steam.toml`'s `[handoff]`). It finds the two Mac apps a title can be handed to by
//! bundle id, never by name (research `docs/design/m4/research/4.6-launchers.md` §1):
//!
//! - **steamac** ("FX Steam Launcher", `es.fxgam.steamac`) for a Linux-only title. It claims no
//!   `steam://` URL and takes no app id by argv, URL or AppleEvent, and it refuses any unknown
//!   argument with exit 2 and a Finder alert, so it is opened as an app with **no arguments**
//!   (`/usr/bin/open -b es.fxgam.steamac`). The user then starts the title from Steam inside
//!   SteamOS. Nothing is left for wintomac to supervise, so [`LinuxRunner::launch`] (the M8
//!   `KrunRunner`'s supervised launch) refuses, and the hand-off is [`SteamacHandOff::hand_off`].
//! - **Valve's Steam for Mac** (`com.valvesoftware.steam`) for a Mac-native title, through
//!   `open steam://run/<appid>` or `steam://install/<appid>` ([`SteamacHandOff::open_url`]).
//!
//! **Detection** ([`find_app`]): `wtm_sys::lsregister::registered_paths(<bundle id>)`, keeping a
//! path only if it still exists, is not in a Trash, and its `Contents/Info.plist` still names that
//! bundle id (LaunchServices keeps stale entries: `wtm_sys::lsregister` module docs). A bundle
//! under `/Applications` comes first. The answer is cached for [`FIND_TTL`], because the library
//! asks once per Mac-native or Linux-only tile.
//!
//! Every macOS call goes through the [`MacApps`] seam ([`SystemApps`] in the product), so tests
//! never ask LaunchServices or open anything.
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::catalog::HandoffCatalog;
use wtm_model::{
    CoreError, LinuxLaunch, LinuxRunner, LinuxRunnerStatus, StartedProcess, async_trait,
};

/// The work package that fills this crate.
pub const OWNER: &str = "WP-4.6";

/// The handler name `LinuxRunnerStatus::HandOff` carries for steamac.
pub const STEAMAC: &str = "steamac";

/// What the status says while steamac is not installed.
pub const STEAMAC_MISSING: &str = "Linux-only: install steamac to play it in SteamOS on this Mac";

/// What the status says when the catalog names no steamac bundle id.
pub const NOT_SUPPORTED_YET: &str = "Linux-only games are not supported yet";

/// Deadline of one `open` or `plutil` run.
pub const TOOL_DEADLINE: Duration = Duration::from_secs(10);

/// How long a [`find_app`] answer is reused.
pub const FIND_TTL: Duration = Duration::from_secs(10);

/// What the hand-off needs from macOS. [`SystemApps`] is the product's; tests script it.
pub trait MacApps: Send + Sync {
    /// The bundles LaunchServices knows for `bundle_id` (may be stale).
    fn registered(&self, bundle_id: &str) -> Vec<PathBuf>;
    /// `CFBundleIdentifier` and `CFBundleShortVersionString` of `bundle`'s
    /// `Contents/Info.plist`, or `None` when it cannot be read.
    fn info(&self, bundle: &Path) -> Option<BundleInfo>;
    /// `/usr/bin/open -b <bundle_id>`, with no argument (steamac refuses any).
    fn open_bundle(&self, bundle_id: &str) -> Result<(), CoreError>;
    /// `/usr/bin/open <url>` (a fixed `steam://…` or `https://…` URL built here).
    fn open_url(&self, url: &str) -> Result<(), CoreError>;
}

/// The two Info.plist values detection reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInfo {
    pub bundle_id: String,
    pub version: Option<String>,
}

/// A handler app found on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundApp {
    pub path: PathBuf,
    /// `CFBundleShortVersionString`.
    pub version: Option<String>,
}

/// macOS itself: LaunchServices for detection, `plutil` for the Info.plist, `open` for the
/// hand-off, each tool bounded by [`TOOL_DEADLINE`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemApps;

fn tool_error(e: wtm_sys::spawn::ToolError) -> CoreError {
    CoreError::unsupported("macOS could not open the app").with_detail(e.to_string())
}

impl MacApps for SystemApps {
    fn registered(&self, bundle_id: &str) -> Vec<PathBuf> {
        wtm_sys::lsregister::registered_paths(bundle_id)
    }

    fn info(&self, bundle: &Path) -> Option<BundleInfo> {
        let plist = bundle.join("Contents").join("Info.plist");
        let plist = plist.to_str()?;
        let out = wtm_sys::spawn::run_tool(
            "/usr/bin/plutil",
            &["-convert", "xml1", "-o", "-", plist],
            TOOL_DEADLINE,
        )
        .ok()?;
        Some(BundleInfo {
            bundle_id: plist_string(&out.stdout, "CFBundleIdentifier")?,
            version: plist_string(&out.stdout, "CFBundleShortVersionString"),
        })
    }

    fn open_bundle(&self, bundle_id: &str) -> Result<(), CoreError> {
        wtm_sys::spawn::run_tool("/usr/bin/open", &["-b", bundle_id], TOOL_DEADLINE)
            .map(|_| ())
            .map_err(tool_error)
    }

    fn open_url(&self, url: &str) -> Result<(), CoreError> {
        wtm_sys::spawn::run_tool("/usr/bin/open", &[url], TOOL_DEADLINE)
            .map(|_| ())
            .map_err(tool_error)
    }
}

/// A Mac with no handler app that opens nothing: what a core without the product's hand-off
/// (no `LinuxRunner` seam, as in tests on the product core) sees, so it never asks LaunchServices
/// or opens an app.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMacApps;

impl MacApps for NoMacApps {
    fn registered(&self, _bundle_id: &str) -> Vec<PathBuf> {
        Vec::new()
    }
    fn info(&self, _bundle: &Path) -> Option<BundleInfo> {
        None
    }
    fn open_bundle(&self, _bundle_id: &str) -> Result<(), CoreError> {
        Err(CoreError::unsupported(
            "no hand-off in this core: it opens no app",
        ))
    }
    fn open_url(&self, _url: &str) -> Result<(), CoreError> {
        Err(CoreError::unsupported(
            "no hand-off in this core: it opens no page",
        ))
    }
}

/// The `<string>` value right after `<key>{key}</key>` in an XML property list (`plutil -convert
/// xml1`). Only the plain values detection reads; the five XML entities are decoded.
pub fn plist_string(xml: &str, key: &str) -> Option<String> {
    let after = xml.split(&format!("<key>{key}</key>")).nth(1)?;
    let rest = after.trim_start().strip_prefix("<string>")?;
    let value = rest.split("</string>").next()?;
    let value = value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// Whether `path` lies in a Trash folder (`~/.Trash`, or a volume's `.Trashes`).
fn in_trash(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(n) if n == ".Trash" || n == ".Trashes"))
}

/// The installed bundle for `bundle_id`: registered, present on disk, outside any Trash, and
/// still declaring that bundle id; `/Applications` first, then by path.
pub fn find_app(apps: &dyn MacApps, bundle_id: &str) -> Option<FoundApp> {
    let mut found: Vec<FoundApp> = apps
        .registered(bundle_id)
        .into_iter()
        .map(|p| {
            // LaunchServices may answer with a trailing `/` on a bundle directory.
            let s = p.to_string_lossy();
            let t = s.trim_end_matches('/');
            PathBuf::from(if t.is_empty() { "/" } else { t })
        })
        .filter(|p| p.is_absolute() && !in_trash(p) && p.is_dir())
        .filter_map(|p| {
            let info = apps.info(&p)?;
            (info.bundle_id == bundle_id).then_some(FoundApp {
                path: p,
                version: info.version,
            })
        })
        .collect();
    found.sort_by(|a, b| preference(&a.path, &b.path));
    found.dedup_by(|a, b| a.path == b.path);
    found.into_iter().next()
}

/// The order [`find_app`] picks bundles in: one under `/Applications` (a whole component, so not
/// `/Applications Old`) before any other, then by path.
pub fn preference(a: &Path, b: &Path) -> std::cmp::Ordering {
    let elsewhere = |p: &Path| !p.starts_with("/Applications");
    elsewhere(a).cmp(&elsewhere(b)).then_with(|| a.cmp(b))
}

/// The download page of steamac (research 4.6-R: github.com/fxgl/steamac, Apache-2.0).
pub const STEAMAC_PAGE: &str = "https://github.com/fxgl/steamac/releases";

/// Valve's page for Steam on the Mac ("Install Steam for Mac").
pub const NATIVE_STEAM_PAGE: &str = "https://store.steampowered.com/about/";

/// `steam://run/<appid>`: Valve's Steam starts the title.
pub fn steam_run_url(appid: u32) -> String {
    format!("steam://run/{appid}")
}

/// `steam://install/<appid>`: Valve's Steam opens its install dialog for the title.
pub fn steam_install_url(appid: u32) -> String {
    format!("steam://install/{appid}")
}

type FindCache = HashMap<String, (Instant, Option<FoundApp>)>;

/// Hands a Linux-only title to steamac (and a Mac-native one to Valve's own Steam), by the bundle
/// ids in `[handoff]`.
#[derive(Clone)]
pub struct SteamacHandOff {
    handoff: Option<HandoffCatalog>,
    apps: Arc<dyn MacApps>,
    cache: Arc<Mutex<FindCache>>,
}

impl std::fmt::Debug for SteamacHandOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamacHandOff")
            .field("handoff", &self.handoff)
            .finish_non_exhaustive()
    }
}

impl SteamacHandOff {
    /// `handoff`: `catalog/steam.toml`'s `[handoff]` (`None` while the catalog has none), on
    /// [`SystemApps`].
    pub fn new(handoff: Option<HandoffCatalog>) -> SteamacHandOff {
        SteamacHandOff::with_apps(handoff, Arc::new(SystemApps))
    }

    /// The same over another [`MacApps`] (tests).
    pub fn with_apps(handoff: Option<HandoffCatalog>, apps: Arc<dyn MacApps>) -> SteamacHandOff {
        SteamacHandOff {
            handoff,
            apps,
            cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The bundle ids it hands off to.
    pub fn handoff(&self) -> Option<&HandoffCatalog> {
        self.handoff.as_ref()
    }

    fn find_cached(&self, bundle_id: &str) -> Option<FoundApp> {
        let now = Instant::now();
        if let Ok(c) = self.cache.lock()
            && let Some((at, v)) = c.get(bundle_id)
            && now.duration_since(*at) < FIND_TTL
        {
            return v.clone();
        }
        let v = find_app(self.apps.as_ref(), bundle_id);
        if let Ok(mut c) = self.cache.lock() {
            c.insert(bundle_id.to_owned(), (now, v.clone()));
        }
        v
    }

    /// Forgets cached detections (before a hand-off, so a just-installed app is seen).
    pub fn forget(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.clear();
        }
    }

    /// steamac, when the catalog names it and it is installed.
    pub fn steamac(&self) -> Option<FoundApp> {
        let id = self.handoff.as_ref()?.steamac_bundle_id.as_deref()?;
        self.find_cached(id)
    }

    /// Valve's Steam for Mac, when it is installed.
    pub fn native_steam(&self) -> Option<FoundApp> {
        let id = self.handoff.as_ref()?.native_steam_bundle_id.as_str();
        self.find_cached(id)
    }

    /// Opens steamac with no arguments (it cannot carry an app id; the user starts the title
    /// from Steam in SteamOS). `Unsupported` when the catalog names no steamac, `NotFound` when
    /// it is not installed.
    pub fn hand_off(&self) -> Result<FoundApp, CoreError> {
        let id = self
            .handoff
            .as_ref()
            .and_then(|h| h.steamac_bundle_id.as_deref())
            .ok_or_else(|| CoreError::unsupported(NOT_SUPPORTED_YET))?;
        let app = self
            .steamac()
            .ok_or_else(|| CoreError::not_found(STEAMAC_MISSING))?;
        self.apps.open_bundle(id)?;
        Ok(app)
    }

    /// Opens `url`: a `steam://…` URL for Valve's Steam, or a handler's `https://` download
    /// page. Any other scheme is refused.
    pub fn open_url(&self, url: &str) -> Result<(), CoreError> {
        if !(url.starts_with("steam://") || url.starts_with("https://")) {
            return Err(CoreError::invalid_input(format!(
                "not a hand-off URL: {url}"
            )));
        }
        self.apps.open_url(url)
    }
}

#[async_trait]
impl LinuxRunner for SteamacHandOff {
    /// `HandOff { handler: "steamac" }` while steamac is installed; otherwise `Unavailable`
    /// with what to do.
    fn availability(&self) -> LinuxRunnerStatus {
        let named = self
            .handoff
            .as_ref()
            .is_some_and(|h| h.steamac_bundle_id.is_some());
        if !named {
            return LinuxRunnerStatus::Unavailable {
                reason: NOT_SUPPORTED_YET.to_owned(),
            };
        }
        match self.steamac() {
            Some(_) => LinuxRunnerStatus::HandOff {
                handler: STEAMAC.to_owned(),
            },
            None => LinuxRunnerStatus::Unavailable {
                reason: STEAMAC_MISSING.to_owned(),
            },
        }
    }

    /// A hand-off has nothing to supervise (steamac starts the title inside its VM, and the
    /// wintomac session ends at the hand-off), so there is no `StartedProcess`: this refuses and
    /// names `steam open`, which the core serves with [`SteamacHandOff::hand_off`]. The
    /// supervised Linux launch is the M8 `KrunRunner`'s.
    async fn launch(&self, request: &LinuxLaunch) -> Result<StartedProcess, CoreError> {
        Err(CoreError::unsupported(format!(
            "{} is a Linux-only title: open it in steamac (`jmac steam open {}`), then start \
             it from Steam in SteamOS",
            request.game,
            request
                .appid
                .map_or_else(|| "<appid>".to_owned(), |a| a.to_string())
        ))
        .with_detail("hand-off only; a supervised Linux launch is M8's"))
    }
}

#[cfg(test)]
mod tests;
