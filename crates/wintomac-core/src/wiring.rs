//! Wiring: where the data lives and how `Core` is assembled (ARCHITECTURE §3.2, §5, §23).
//!
//! Owner: Core (WP-0.3; M1 integration wires the product implementations here).
//!
//! Injection (§23): every seam trait the services use is a slot in [`Seams`], carried by
//! [`CoreConfig`] into the services. A slot is empty until its WP lands; a service that needs an
//! empty slot fails with `not_implemented(<what>, <owner WP>)` (exit 3 in the CLI). Tests inject
//! the testkit fakes with the `with_*` builders. `CoreConfig` and `Seams` are `#[non_exhaustive]`
//! and built only through constructors, so a new slot (WP-1.1's store, say) never breaks the
//! CLI's or the app's constructor.
//!
//! **The supervisor** (WP-1.5): [`CoreConfig::product`] puts one `wtm_supervisor::Supervisor` in
//! both the `prefix_processes` and the `launch_driver` slot. Every prefix (`run --exe`'s
//! `s-exe-<rt8>`, the Steam prefix, `template build`, `prefix …`) comes from WP-1.2's prefix
//! service on the store's runtimes and runs on it. M0's `dev-direct-exec` feature (testkit's
//! `DirectWineExec` in an empty slot) is gone since WP-1.10; `wtm-testkit` is a dev-dependency
//! only, which `cargo xtask check` enforces.
//!
//! **M4** (contracts C7): the product `LinuxRunner` is `wtm_linux::SteamacHandOff` over
//! `catalog/steam.toml`'s `[handoff]` (WP-4.6 fills it; it reports `Unavailable` until then), and
//! the supervisor asks for the pinned winetricks at each run ([`winetricks_provider`]), so a
//! script the winetricks stage installs runs in the same process: once its component is installed
//! and the `wtm-dyld-exec` wrapper is beside the running binary ([`dyld_exec_path`]), the script,
//! the wrapper, the cache and every allowlisted verb's pinned payloads ([`winetricks_tool`]). When
//! the binary has no wrapper, `Seams::winetricks_unwired` keeps why (`WinetricksUnwired`), and
//! the winetricks stage leaves the verbs pending with that reason before it fetches, snapshots or
//! starts anything. Every job's `JobCx::space` is the store's preflight
//! (`services::jobs::StoreSpace`, set by `Core::new`).
//!
//! Data root (§5):
//! - `WINTOMAC_HOME` overrides everything (`DataKind::Custom`): logs in `$DATA/logs`;
//! - debug builds use `$HOME/Library/Application Support/wintomac-dev/home` (`DataKind::Dev`):
//!   logs in `$DATA/logs`;
//! - release builds use `$HOME/Library/Application Support/jmac` (`DataKind::Production`):
//!   logs in `$HOME/Library/Logs/jmac`.
//!
//! Resolving the root creates nothing; services create what they need when they first write.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wtm_model::{
    CatalogSource, CoreError, LaunchModelDriver, LibraryProvider, LinuxRunner, PrefixProcesses,
    RuntimeProvider, SecretStore, SteamAuth, SteamClientHost, SteamDownloader, UpdateSource,
};

/// The production data folder's name, under `~/Library/Application Support` (and the log
/// folder's, under `~/Library/Logs`): the product's name since the rename to jmac (WP-4.5.10).
/// The dev folder (`wintomac-dev`) and `WINTOMAC_HOME` keep their names.
pub const PRODUCTION_DIR: &str = "jmac";

/// Which data root is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataKind {
    Production,
    Dev,
    /// `WINTOMAC_HOME`.
    Custom,
}

/// Where data and logs live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRoot {
    pub data: PathBuf,
    pub logs: PathBuf,
    pub kind: DataKind,
}

impl DataRoot {
    /// Resolves from the process environment.
    pub fn from_env() -> Result<DataRoot, CoreError> {
        DataRoot::resolve(|k| std::env::var_os(k), cfg!(debug_assertions))
    }

    /// Resolves from `env` (`HOME`, `WINTOMAC_HOME`); `debug` picks the dev default.
    pub fn resolve(
        env: impl Fn(&str) -> Option<OsString>,
        debug: bool,
    ) -> Result<DataRoot, CoreError> {
        if let Some(custom) = env("WINTOMAC_HOME").filter(|v| !v.is_empty()) {
            let data = absolute("WINTOMAC_HOME", PathBuf::from(custom))?;
            return Ok(DataRoot::custom(data));
        }
        let home = env("HOME")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| CoreError::internal("HOME is not set"))?;
        let home = absolute("HOME", PathBuf::from(home))?;
        let support = home.join("Library").join("Application Support");
        Ok(if debug {
            let data = support.join("wintomac-dev").join("home");
            DataRoot {
                logs: data.join("logs"),
                data,
                kind: DataKind::Dev,
            }
        } else {
            DataRoot {
                data: support.join(PRODUCTION_DIR),
                logs: home.join("Library").join("Logs").join(PRODUCTION_DIR),
                kind: DataKind::Production,
            }
        })
    }

    /// A non-production root at `data` (tests, `WINTOMAC_HOME`).
    pub fn custom(data: PathBuf) -> DataRoot {
        DataRoot {
            logs: data.join("logs"),
            data,
            kind: DataKind::Custom,
        }
    }

    /// `crash/` under the log directory (§7.7: the last 20 are kept).
    pub fn crash_dir(&self) -> PathBuf {
        self.logs.join("crash")
    }
}

/// The dev data dir `$DEV`: `$WINTOMAC_DEV`, else `$HOME/Library/Application Support/wintomac-dev`
/// (the directory that holds `wine.lock` and `gui.lock`). `None` without a usable `HOME`.
pub fn dev_dir_from_env() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    if let Some(dev) = var("WINTOMAC_DEV") {
        return absolute("WINTOMAC_DEV", PathBuf::from(dev)).ok();
    }
    let home = absolute("HOME", PathBuf::from(var("HOME")?)).ok()?;
    Some(home.join("Library/Application Support/wintomac-dev"))
}

/// Paths must be absolute; a literal `~` (a quoted `"~/…"` that never expanded) is refused, so a
/// typo never creates a directory named `~` (CLAUDE.md hard rule 5 "Paths").
fn absolute(var: &str, p: PathBuf) -> Result<PathBuf, CoreError> {
    if p.starts_with("~") {
        return Err(CoreError::invalid_input(format!(
            "{var} starts with a literal '~'; write $HOME instead"
        )));
    }
    if !p.is_absolute() {
        return Err(CoreError::invalid_input(format!(
            "{var} must be an absolute path"
        )));
    }
    Ok(p)
}

/// The seam implementations the services use (ARCHITECTURE §23), one slot per model trait. Empty
/// slots are fine until a service needs them (it then fails `not_implemented`, naming the WP).
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct Seams {
    /// The supervisor's PrefixHosts (WP-1.5); `wtm-prefix`/`wtm-runtime` and the core services
    /// run Wine through it.
    pub prefix_processes: Option<Arc<dyn PrefixProcesses>>,
    /// One per runtime lane family (WP-1.2).
    pub runtime_providers: Vec<Arc<dyn RuntimeProvider>>,
    pub launch_driver: Option<Arc<dyn LaunchModelDriver>>,
    pub steam_auth: Option<Arc<dyn SteamAuth>>,
    pub library: Option<Arc<dyn LibraryProvider>>,
    /// In preference order (steamroom, DepotDownloader, the client; WP-1.8a).
    pub downloaders: Vec<Arc<dyn SteamDownloader>>,
    pub steam_client: Option<Arc<dyn SteamClientHost>>,
    pub secrets: Option<Arc<dyn SecretStore>>,
    pub catalog_source: Option<Arc<dyn CatalogSource>>,
    pub update_source: Option<Arc<dyn UpdateSource>>,
    pub linux_runner: Option<Arc<dyn LinuxRunner>>,
    /// Why the product supervisor in `prefix_processes` cannot run winetricks in this process
    /// (set by [`CoreConfig::with_supervisor`]: no wrapper beside the binary); `None` when it can,
    /// and for an injected `prefix_processes` (the injected host decides).
    pub(crate) winetricks_unwired: Option<WinetricksUnwired>,
}

impl std::fmt::Debug for Seams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seams")
            .field("prefix_processes", &self.prefix_processes.is_some())
            .field("runtime_providers", &self.runtime_providers.len())
            .field("launch_driver", &self.launch_driver.is_some())
            .field("steam_auth", &self.steam_auth.is_some())
            .field("library", &self.library.is_some())
            .field("downloaders", &self.downloaders.len())
            .field("steam_client", &self.steam_client.is_some())
            .field("secrets", &self.secrets.is_some())
            .field("catalog_source", &self.catalog_source.is_some())
            .field("update_source", &self.update_source.is_some())
            .field("linux_runner", &self.linux_runner.is_some())
            .field("winetricks_unwired", &self.winetricks_unwired)
            .finish()
    }
}

impl Seams {
    /// No implementation wired (the M0 product core).
    pub fn new() -> Seams {
        Seams::default()
    }

    pub fn with_prefix_processes(mut self, p: Arc<dyn PrefixProcesses>) -> Seams {
        self.prefix_processes = Some(p);
        self.winetricks_unwired = None;
        self
    }

    pub fn with_runtime_provider(mut self, p: Arc<dyn RuntimeProvider>) -> Seams {
        self.runtime_providers.push(p);
        self
    }

    pub fn with_launch_driver(mut self, d: Arc<dyn LaunchModelDriver>) -> Seams {
        self.launch_driver = Some(d);
        self
    }

    pub fn with_steam_auth(mut self, a: Arc<dyn SteamAuth>) -> Seams {
        self.steam_auth = Some(a);
        self
    }

    pub fn with_library(mut self, l: Arc<dyn LibraryProvider>) -> Seams {
        self.library = Some(l);
        self
    }

    pub fn with_downloader(mut self, d: Arc<dyn SteamDownloader>) -> Seams {
        self.downloaders.push(d);
        self
    }

    pub fn with_steam_client(mut self, c: Arc<dyn SteamClientHost>) -> Seams {
        self.steam_client = Some(c);
        self
    }

    pub fn with_secrets(mut self, s: Arc<dyn SecretStore>) -> Seams {
        self.secrets = Some(s);
        self
    }

    pub fn with_catalog_source(mut self, c: Arc<dyn CatalogSource>) -> Seams {
        self.catalog_source = Some(c);
        self
    }

    pub fn with_update_source(mut self, u: Arc<dyn UpdateSource>) -> Seams {
        self.update_source = Some(u);
        self
    }

    pub fn with_linux_runner(mut self, l: Arc<dyn LinuxRunner>) -> Seams {
        self.linux_runner = Some(l);
        self
    }
}

/// How to build a `Core`: the data root and the injected seams. Built only through its
/// constructors (`#[non_exhaustive]`), so adding a field never breaks a caller.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CoreConfig {
    pub root: DataRoot,
    pub seams: Seams,
}

impl CoreConfig {
    /// A config at `root` with no seam wired.
    pub fn new(root: DataRoot) -> CoreConfig {
        CoreConfig {
            root,
            seams: Seams::new(),
        }
    }

    /// The product config: the data root from the environment and the product seams (the
    /// supervisor; see [`CoreConfig::product`]).
    pub fn from_env() -> Result<CoreConfig, CoreError> {
        Ok(CoreConfig::product(DataRoot::from_env()?))
    }

    /// The product seams at an already resolved `root` (what the CLI and the app use): one
    /// `wtm_supervisor::Supervisor` in both `prefix_processes` and `launch_driver` (WP-1.5,
    /// contract-changes "WP-1.5" item 1).
    pub fn product(root: DataRoot) -> CoreConfig {
        CoreConfig::new(root).with_supervisor().with_linux_runner()
    }

    /// The app's config: [`CoreConfig::product`] plus the activation hand-off of §7.4 step 8
    /// (`wtm_sys::activation::hand_off`: yield, then activate the game's pid; never `open -b`),
    /// so a session's `focus=` is `frontmost` or `user-active-elsewhere` instead of `cli`. Only
    /// a regular (Dock) app can yield; the CLI keeps [`CoreConfig::product`].
    pub fn app(root: DataRoot) -> CoreConfig {
        CoreConfig::new(root)
            .with_supervisor_activating(Some(app_activator()))
            .with_linux_runner()
    }

    /// Fills an empty `linux_runner` slot with the product's: `wtm_linux::SteamacHandOff` over the
    /// compiled catalog's `[handoff]` (M4 contracts C7).
    pub fn with_linux_runner(mut self) -> CoreConfig {
        if self.seams.linux_runner.is_some() {
            return self;
        }
        let Ok(catalog) = wtm_catalog::compiled() else {
            return self;
        };
        self.seams.linux_runner = Some(Arc::new(wtm_linux::SteamacHandOff::new(
            catalog.catalog().steam.handoff.clone(),
        )));
        self
    }

    /// Fills the empty `prefix_processes` and `launch_driver` slots with one supervisor over this
    /// root (host logs in `<logs>/supervisor`, the journal in `<data>/journal/sessions`, the dev
    /// Wine lock from `WINTOMAC_DEV_WINE_LOCK`, winetricks from [`winetricks_provider`] with the
    /// wrapper at [`dyld_exec_path`] of this binary, no activator: `focus=cli`). The app's
    /// [`CoreConfig::app`] adds the activator. Without a user session (`HOME`) or a loadable
    /// compiled catalog the slots stay empty.
    pub fn with_supervisor(self) -> CoreConfig {
        self.with_supervisor_activating(None)
    }

    fn with_supervisor_activating(
        mut self,
        activator: Option<wtm_supervisor::config::Activator>,
    ) -> CoreConfig {
        if self.seams.prefix_processes.is_some() || self.seams.launch_driver.is_some() {
            return self;
        }
        let (Ok(session), Ok(catalog)) = (
            wtm_supervisor::config::current_session(),
            wtm_catalog::compiled(),
        ) else {
            return self;
        };
        let mut cfg = wtm_supervisor::SupervisorConfig::new(
            session,
            &self.root.data,
            &self.root.logs,
            catalog.catalog().signatures.clone(),
        );
        if let Some(a) = activator {
            cfg = cfg.with_activator(a);
        }
        let exe = std::env::current_exe().unwrap_or_default();
        let wrapper = dyld_exec_path(&exe);
        let unwired = if wrapper.as_ref().is_some_and(|w| w.is_file()) {
            None
        } else {
            // The CLI logs this; the app's logger is not installed yet when its core is built,
            // so the stage says it again, with the same cause, at each launch.
            if winetricks_script(&self.root, catalog.catalog()).is_some() {
                tracing::warn!(
                    exe = %exe.display(),
                    "winetricks is installed but {DYLD_EXEC} is not beside this binary: \
                     its verbs stay pending"
                );
            }
            Some(WinetricksUnwired::NoWrapper { exe })
        };
        // Asked for at each run, not read here: the stage may install the script later in this
        // process (contract-changes "M4: WP-4.3" §7 Core 4).
        cfg = cfg.with_winetricks_provider(winetricks_provider(
            &self.root,
            catalog.catalog(),
            wrapper,
        ));
        let sup = wtm_supervisor::Supervisor::new(cfg);
        self.seams.prefix_processes = Some(Arc::new(sup.clone()));
        self.seams.launch_driver = Some(Arc::new(sup));
        self.seams.winetricks_unwired = unwired;
        self
    }

    /// A config rooted at `data` (tests).
    pub fn at(data: &Path) -> CoreConfig {
        CoreConfig::new(DataRoot::custom(data.to_path_buf()))
    }

    /// Replaces the injected seams (tests inject the testkit fakes).
    pub fn with_seams(mut self, seams: Seams) -> CoreConfig {
        self.seams = seams;
        self
    }
}

/// The std-only exec wrapper winetricks' `wine` runs through (crate `wtm-dyld-exec`, M4 contracts
/// C12): it runs in place, beside the running binary.
pub const DYLD_EXEC: &str = "wtm-dyld-exec";

/// Why a product supervisor cannot run winetricks in this process (M4 contracts C7), so the
/// winetricks stage can leave the verbs pending, naming the cause, before it fetches, snapshots or
/// starts anything. A script installed after the core was built is no such reason: the supervisor
/// asks for it at each run ([`winetricks_provider`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WinetricksUnwired {
    /// No [`DYLD_EXEC`] at [`dyld_exec_path`] of the running binary `exe`: no verb can run in
    /// this process. The `.app` carries the wrapper as a sidecar in `Contents/MacOS` (K1-23) and
    /// cargo builds it into `target/<profile>`, so this is a binary run away from its build, or a
    /// tree where the wrapper is not built.
    NoWrapper { exe: PathBuf },
}

impl WinetricksUnwired {
    /// The reason the stage logs with the verbs it leaves pending.
    pub(crate) fn why(&self) -> String {
        match self {
            WinetricksUnwired::NoWrapper { exe } => format!(
                "{DYLD_EXEC} is not beside {} (this build does not carry it), so winetricks \
                 cannot run",
                exe.display()
            ),
        }
    }
}

/// The installed winetricks script under `root`: the component's `entry`, once the store's
/// receipt for it is there.
fn winetricks_script(root: &DataRoot, catalog: &wtm_model::catalog::Catalog) -> Option<PathBuf> {
    let component = catalog
        .components
        .components
        .iter()
        .find(|a| a.id.name().starts_with("winetricks") && a.entry.is_some())?;
    let dir = wtm_store::Paths::custom(&root.data).artifact_dir(&component.artifact_ref());
    if !dir.join(wtm_store::receipt::RECEIPT).is_file() {
        return None;
    }
    Some(dir.join(component.entry.as_ref()?.as_str()))
}

/// The pinned winetricks (M4 contracts C7, C8), when its component (`components.toml`, an id
/// `component/winetricks-…` with an `entry`) is installed under `root`: the script, `wrapper`,
/// the cache `$DATA/cache/winetricks`, and every `winetricks.toml` verb with its pinned payloads
/// (each a `format = "file"` component; the file name is its first URL's last path segment,
/// without a query or fragment). `None` without the component; nothing is read but the store's
/// receipt and nothing is written.
pub fn winetricks_tool(
    root: &DataRoot,
    catalog: &wtm_model::catalog::Catalog,
    wrapper: PathBuf,
) -> Option<wtm_supervisor::WinetricksTool> {
    let paths = wtm_store::Paths::custom(&root.data);
    let script = winetricks_script(root, catalog)?;
    let mut payloads = std::collections::BTreeMap::new();
    for v in &catalog.winetricks.verbs {
        let files = v
            .payloads
            .iter()
            .filter_map(|id| {
                let a = catalog.components.components.iter().find(|a| &a.id == id)?;
                let url = a.archive.urls.first()?;
                let path = url.split(['?', '#']).next()?;
                let name = path
                    .rsplit('/')
                    .next()
                    .filter(|n| !n.is_empty())?
                    .to_owned();
                Some(wtm_supervisor::PinnedFile {
                    artifact: a.id.clone(),
                    name,
                    sha256: a.archive.sha256,
                })
            })
            .collect();
        payloads.insert(v.verb.clone(), files);
    }
    Some(wtm_supervisor::WinetricksTool {
        script,
        wrapper,
        cache: paths.cache().join("winetricks"),
        payloads,
    })
}

/// Where [`DYLD_EXEC`] is for the binary `exe`: beside it (the app's `Contents/MacOS`, the CLI's
/// `target/<profile>`); for a binary in cargo's `deps` directory (a test under `cargo test` or
/// `cargo nextest run`) with none beside it, beside that directory, where cargo puts the
/// workspace's binaries. Only the path: [`winetricks_provider`] checks at each run that it is a
/// file. `None` for a path without a parent.
pub fn dyld_exec_path(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let beside = dir.join(DYLD_EXEC);
    if beside.is_file() {
        return Some(beside);
    }
    Some(match (dir.file_name(), dir.parent()) {
        (Some(name), Some(up)) if name == "deps" => up.join(DYLD_EXEC),
        _ => beside,
    })
}

/// The supervisor's winetricks (M4 contracts C7, C8), asked for at each `WineTool::Winetricks`
/// run instead of once when the core is built, so a script the winetricks stage installs runs in
/// the same process (contract-changes "M4: WP-4.3" §7 Core 4): [`winetricks_tool`] with
/// `wrapper`. `None` until the script is installed, and while `wrapper` is not a file (a binary
/// run away from the `.app` or the `target/<profile>` that carries `wtm-dyld-exec`): the
/// supervisor must never link `wine` to a missing path. On `None` the supervisor answers
/// `Unsupported` before it takes the lock or starts the prefix's server, and the winetricks stage
/// leaves the verbs pending.
/// Each call reads the store's receipt and stats the wrapper; nothing is written.
pub fn winetricks_provider(
    root: &DataRoot,
    catalog: &'static wtm_model::catalog::Catalog,
    wrapper: Option<PathBuf>,
) -> wtm_supervisor::WinetricksProvider {
    let root = root.clone();
    Arc::new(move || {
        winetricks_script(&root, catalog)?;
        let Some(w) = wrapper.as_ref().filter(|w| w.is_file()) else {
            tracing::warn!(
                wrapper = ?wrapper,
                "winetricks is installed but {DYLD_EXEC} is not beside this binary: its verbs \
                 stay pending"
            );
            return None;
        };
        winetricks_tool(&root, catalog, w.clone())
    })
}

/// Quits this app the way the system does: `terminate:`, which every normal quit of a Mac app is
/// (Cmd-Q, the Quit menu item, Dock Quit), queued on the main run loop as the Dock's Apple Event
/// is. For the app's `quit` self-test and for Tauri's own exits (`ExitRequested`); `false` outside
/// a regular app.
pub fn terminate_app() -> bool {
    wtm_sys::activation::terminate_app()
}

pub use wtm_sys::activation::{HookInstalled, TerminateHookError, TerminateReply};

/// Lets the app answer `applicationShouldTerminate:` (Cmd-Q, the Quit menu item, Dock Quit,
/// logout, restart and shutdown): `hook` runs on the main thread and must not block, so it
/// answers [`TerminateReply::Later`] and the quit's work ends with [`reply_to_should_terminate`].
/// While AppKit waits, a repeat quit (Cmd-Q again, Dock Quit again) is dropped, as far as the
/// returned [`HookInstalled`] says. Call it on the main thread after the event loop exists and
/// before it runs. An error leaves the quit as it was: straight to `applicationWillTerminate:`.
pub fn on_should_terminate(
    hook: impl Fn() -> TerminateReply + Send + Sync + 'static,
) -> Result<HookInstalled, TerminateHookError> {
    wtm_sys::activation::install_should_terminate(hook)
}

/// How many repeat quits arrived while AppKit waited for a "later" answer, and were dropped.
pub fn dropped_repeat_quits() -> u32 {
    wtm_sys::activation::dropped_repeat_quits()
}

/// Ends a quit answered [`TerminateReply::Later`] (any thread; queued on the main run loop, which
/// AppKit's wait for the answer runs): with `quit` the process ends. `false` outside an app.
pub fn reply_to_should_terminate(quit: bool) -> bool {
    wtm_sys::activation::reply_to_should_terminate(quit)
}

/// The app's hand-off (§7.4 step 8, R13): `wtm_sys::activation::hand_off` from the main thread
/// (dispatched and waited for up to 2 s); whether the system accepted the activation.
fn app_activator() -> wtm_supervisor::config::Activator {
    Arc::new(|pid| {
        wtm_sys::activation::hand_off(pid, std::time::Duration::from_secs(2))
            .is_ok_and(|h| h.activated)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::ErrorKind;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn data_root_follows_section_5() {
        let r = DataRoot::resolve(env(&[("HOME", "/Users/u")]), true).unwrap();
        assert_eq!(r.kind, DataKind::Dev);
        assert_eq!(
            r.data,
            Path::new("/Users/u/Library/Application Support/wintomac-dev/home")
        );
        assert_eq!(r.crash_dir(), r.data.join("logs/crash"));

        let r = DataRoot::resolve(env(&[("HOME", "/Users/u")]), false).unwrap();
        assert_eq!(r.kind, DataKind::Production);
        assert_eq!(
            r.data,
            Path::new("/Users/u/Library/Application Support/jmac")
        );
        assert_eq!(r.logs, Path::new("/Users/u/Library/Logs/jmac"));

        let r = DataRoot::resolve(
            env(&[("HOME", "/Users/u"), ("WINTOMAC_HOME", "/tmp/it/run1")]),
            false,
        )
        .unwrap();
        assert_eq!(r.kind, DataKind::Custom);
        assert_eq!(r.logs, Path::new("/tmp/it/run1/logs"));
    }

    #[test]
    fn config_carries_injected_seams() {
        let c = CoreConfig::at(Path::new("/tmp/wtm-core"));
        assert!(c.seams.prefix_processes.is_none());
        assert_eq!(c.root.kind, DataKind::Custom);
        assert!(format!("{:?}", c.seams).contains("prefix_processes: false"));
    }

    /// The product config carries the supervisor in both of its slots; nothing is written.
    #[test]
    fn product_config_wires_the_supervisor() {
        let tmp = tempfile::tempdir().unwrap();
        let c = CoreConfig::product(DataRoot::custom(tmp.path().join("data")));
        assert!(c.seams.prefix_processes.is_some());
        assert!(c.seams.launch_driver.is_some());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        // An injected implementation is kept.
        let fake: Arc<dyn PrefixProcesses> =
            Arc::new(wtm_testkit::fakes::FakePrefixProcesses::new(
                tmp.path().join("logs"),
                wtm_testkit::fixtures::current_session().unwrap(),
            ));
        let c = CoreConfig::at(tmp.path())
            .with_seams(Seams::new().with_prefix_processes(fake.clone()))
            .with_supervisor();
        assert!(Arc::ptr_eq(
            c.seams.prefix_processes.as_ref().unwrap(),
            &fake
        ));
        assert!(c.seams.launch_driver.is_none());
    }

    /// M4 contracts C7: the product carries the steamac hand-off (its availability is
    /// `wtm-linux`'s, WP-4.6), and building the config writes nothing.
    #[test]
    fn product_config_wires_the_linux_runner() {
        let tmp = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(tmp.path().join("data"));
        let c = CoreConfig::product(root);
        assert!(c.seams.linux_runner.is_some(), "the hand-off");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    /// M4 contracts C7, C8: winetricks only once its component is installed (its receipt), with
    /// the script under the component's directory, the cache under `$DATA/cache`, and each
    /// verb's payloads named by their URL's last segment (no query) with their sha256.
    #[test]
    fn winetricks_is_wired_only_when_its_component_is_installed() {
        use wtm_model::catalog::{ArchiveFormat, WinetricksVerb};
        let tmp = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(tmp.path().join("data"));
        let wrapper = PathBuf::from("/x/wtm-dyld-exec");
        let mut catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        catalog
            .components
            .components
            .retain(|a| !a.id.name().starts_with("winetricks"));
        // With no winetricks component installed, there is no tool.
        assert!(winetricks_tool(&root, &catalog, wrapper.clone()).is_none());
        let base = catalog.components.components[0].clone();
        let mut script = base.clone();
        script.id = wtm_model::ArtifactId::new("component/winetricks-20260125").unwrap();
        script.version = "20260125".into();
        script.onboarding = false;
        script.entry = Some(wtm_model::RelPath::new("winetricks").unwrap());
        script.archive.format = ArchiveFormat::File;
        script.archive.sha256 = wtm_model::Digest([7; 32]);
        let mut payload = base;
        payload.id = wtm_model::ArtifactId::new("component/vcredist-2019-x64").unwrap();
        payload.onboarding = false;
        payload.entry = None;
        payload.archive.format = ArchiveFormat::File;
        payload.archive.sha256 = wtm_model::Digest([9; 32]);
        payload.archive.urls = vec!["https://example.invalid/dl/VC_redist.x64.exe?raw=1#x".into()];
        catalog.components.components.push(script.clone());
        catalog.components.components.push(payload.clone());
        catalog.winetricks.verbs.push(WinetricksVerb {
            verb: "vcrun2019".into(),
            macos_tested: true,
            payloads: vec![payload.id.clone()],
        });
        assert!(
            winetricks_tool(&root, &catalog, wrapper.clone()).is_none(),
            "listed but not installed"
        );
        let paths = wtm_store::Paths::custom(&root.data);
        let dir = paths.artifact_dir(&script.artifact_ref());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(wtm_store::receipt::RECEIPT), "").unwrap();
        let t = winetricks_tool(&root, &catalog, wrapper.clone()).expect("installed");
        assert_eq!(t.script, dir.join("winetricks"));
        assert_eq!(t.wrapper, wrapper);
        assert_eq!(t.cache, root.data.join("cache").join("winetricks"));
        assert_eq!(
            t.payloads["vcrun2019"],
            [wtm_supervisor::PinnedFile {
                artifact: payload.id,
                name: "VC_redist.x64.exe".into(),
                sha256: wtm_model::Digest([9; 32]),
            }]
        );
    }

    /// The product config keeps why its supervisor cannot run winetricks, for the stage to say
    /// at each launch (the app's logger misses the wiring's warning): only a missing wrapper,
    /// never a script that is not installed yet (the supervisor asks for it at each run); an
    /// injected host has no record.
    #[test]
    fn the_product_config_keeps_why_winetricks_is_not_wired() {
        let tmp = tempfile::tempdir().unwrap();
        let c = CoreConfig::product(DataRoot::custom(tmp.path().join("data")));
        let exe = std::env::current_exe().unwrap();
        // The root has no script; the test binary may or may not have the wrapper in reach.
        let want = match dyld_exec_path(&exe).filter(|w| w.is_file()) {
            None => Some(WinetricksUnwired::NoWrapper { exe: exe.clone() }),
            Some(_) => None,
        };
        assert_eq!(c.seams.winetricks_unwired, want);
        let why = WinetricksUnwired::NoWrapper { exe: exe.clone() }.why();
        assert!(why.starts_with("wtm-dyld-exec is not beside "), "{why}");
        assert!(why.contains(&exe.display().to_string()), "{why}");
        // An injected host decides for itself.
        let fake: Arc<dyn PrefixProcesses> =
            Arc::new(wtm_testkit::fakes::FakePrefixProcesses::new(
                tmp.path().join("logs"),
                wtm_testkit::fixtures::current_session().unwrap(),
            ));
        let seams = c.seams.with_prefix_processes(fake.clone());
        assert_eq!(seams.winetricks_unwired, None);
        let c = CoreConfig::at(tmp.path())
            .with_seams(Seams::new().with_prefix_processes(fake))
            .with_supervisor();
        assert_eq!(c.seams.winetricks_unwired, None);
    }

    /// The app's config carries the activator; the CLI's does not (it records `focus=cli`).
    #[test]
    fn the_app_config_hands_activation_off_and_the_cli_config_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(tmp.path().join("data"));
        let app = CoreConfig::app(root.clone());
        assert!(app.seams.launch_driver.is_some() && app.seams.prefix_processes.is_some());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
        // A test process is not a regular app: the hand-off declines without side effects.
        assert!(!app_activator()(i32::try_from(std::process::id()).unwrap()));
        let cli = CoreConfig::product(root);
        assert!(cli.seams.launch_driver.is_some());
    }

    #[test]
    fn data_root_refuses_a_quoted_tilde_and_relative_paths() {
        for bad in ["~/Library/x", "relative/dir"] {
            let e = DataRoot::resolve(env(&[("HOME", "/Users/u"), ("WINTOMAC_HOME", bad)]), true)
                .unwrap_err();
            assert_eq!(e.kind, ErrorKind::InvalidInput, "{bad}");
        }
        assert!(DataRoot::resolve(env(&[]), true).is_err());
    }

    /// The wrapper's path: beside the binary (the CLI, the app's `Contents/MacOS`), and beside
    /// cargo's `deps` directory for a binary in it (a test under `cargo test`, where
    /// `current_exe().parent()` is `target/debug/deps`, which holds no `wtm-dyld-exec`), unless
    /// one is beside it there.
    #[test]
    fn the_wrapper_is_beside_the_binary_or_beside_cargo_s_deps() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir(dir.join("deps")).unwrap();
        std::fs::write(dir.join(DYLD_EXEC), "").unwrap();
        let in_deps = dir.join("deps/wintomac_core-0123456789abcdef");
        let found = dyld_exec_path(&in_deps).unwrap();
        assert_eq!(found, dir.join(DYLD_EXEC));
        assert!(found.is_file());
        std::fs::write(dir.join("deps").join(DYLD_EXEC), "").unwrap();
        assert_eq!(
            dyld_exec_path(&in_deps),
            Some(dir.join("deps").join(DYLD_EXEC)),
            "one beside the binary comes first"
        );
        assert_eq!(
            dyld_exec_path(&dir.join("wintomac")),
            Some(dir.join(DYLD_EXEC))
        );
        assert_eq!(
            dyld_exec_path(Path::new("/A/W.app/Contents/MacOS/wintomac-app")),
            Some(PathBuf::from("/A/W.app/Contents/MacOS").join(DYLD_EXEC))
        );
        assert_eq!(dyld_exec_path(Path::new("/")), None);
        // This test binary is cargo's: the wrapper is looked for in `target/<profile>`.
        let exe = std::env::current_exe().unwrap();
        assert_eq!(
            exe.parent().and_then(|d| d.file_name()),
            Some("deps".as_ref())
        );
        let w = dyld_exec_path(&exe).unwrap();
        assert_eq!(w.parent(), exe.parent().and_then(Path::parent), "{w:?}");
    }

    /// Contract-changes "M4: WP-4.3" §7 Core 4: the provider the supervisor asks at each run
    /// finds a script installed after it was made, in the same process (the stage installs it
    /// after the core is built); `None` before that, and while the wrapper is not a file (never a
    /// path a `wine` link would dangle to).
    #[tokio::test]
    async fn the_provider_finds_a_script_installed_after_it_was_made() {
        let tmp = tempfile::tempdir().unwrap();
        let root = DataRoot::custom(tmp.path().join("data"));
        let wrapper = tmp.path().join(DYLD_EXEC);
        std::fs::write(&wrapper, "").unwrap();
        // The pinned script, as local test bytes already kept in the store's `downloads/`.
        let mut catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let script = catalog
            .components
            .components
            .iter_mut()
            .find(|a| a.id.name().starts_with("winetricks") && a.entry.is_some())
            .expect("the catalog pins winetricks");
        let bytes = b"#!/bin/sh\nexit 0\n".to_vec();
        let sha = wtm_store::tree::sha256_bytes(&bytes);
        script.archive.size = bytes.len() as u64;
        script.archive.unpacked_size = Some(bytes.len() as u64);
        script.archive.sha256 = sha;
        let id = script.id.clone();
        let paths = wtm_store::Paths::custom(&root.data);
        let kept = paths.download_archive(&sha.to_hex());
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, &bytes).unwrap();
        let catalog: &'static wtm_model::catalog::Catalog = Box::leak(Box::new(catalog));

        let provider = winetricks_provider(&root, catalog, Some(wrapper.clone()));
        let missing = winetricks_provider(&root, catalog, Some(tmp.path().join("nothing")));
        let a_dir = tmp.path().join("a-dir");
        std::fs::create_dir(&a_dir).unwrap();
        let a_dir = winetricks_provider(&root, catalog, Some(a_dir));
        let unknown = winetricks_provider(&root, catalog, None);
        assert!(provider().is_none(), "not installed yet");

        let store = Arc::new(wtm_store::Store::open(paths).unwrap());
        let installer = wtm_fetch::Installer::new(
            store,
            wtm_fetch::Fetcher::new(wtm_fetch::FetchOptions::default()).unwrap(),
        );
        let spec = wtm_fetch::InstallSpec::from_catalog(catalog, &id).unwrap();
        let cx = wtm_model::JobCx::new(
            tokio_util::sync::CancellationToken::new(),
            wtm_model::ProgressSink::null(),
            wtm_testkit::fakes::RecordingSink::new(),
        );
        let out = installer
            .install(wtm_fetch::InstallRequest::new(&spec), &cx)
            .await
            .unwrap();
        assert!(!out.already_installed);

        let t = provider().expect("the script installed since is found");
        assert_eq!(t.script, out.installed.dir.join("winetricks"));
        assert!(t.script.is_file());
        assert_eq!(t.wrapper, wrapper);
        assert!(missing().is_none(), "the wrapper is not there");
        assert!(a_dir().is_none(), "a directory is not the wrapper");
        assert!(unknown().is_none(), "no wrapper path");
        std::fs::remove_file(&wrapper).unwrap();
        assert!(provider().is_none(), "checked at each call");
    }
}
