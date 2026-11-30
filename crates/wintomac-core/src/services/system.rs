//! System services: start-up recovery, subscribe, app info, settings, reveal.
//!
//! Owner: Core (WP-0.3 in M0; start-up, settings persistence and `reveal` at M1 integration,
//! WP-1.10).
//!
//! - **Start-up** ([`startup`], once per process; `Core::start`, and the first `subscribe` of the
//!   app): the store's startup cleanup (§5 rule 3: staging leftovers, unmarked trees, `.tmp`
//!   files, journal rows of dead processes turned `interrupted`) when the root already has a
//!   store, then the supervisor's re-adoption of the sessions journal (§7.6 "wintomac crash
//!   mid-session") when it has live rows whose owner died. A root with neither is never touched,
//!   so a scratch root stays empty.
//! - **Settings** live in `$DATA/config.toml` (`schema = 1`, a `[settings]` table, snake_case
//!   keys; missing keys take the defaults). `experimental_renderers` is the store's toggle
//!   (`experimental_set`), so both entry points agree. `protondb_online` (M4 contracts D11)
//!   defaults to `true` on the production root only (`Settings::defaults_for`).
//! - **`reveal(PathRef)`**: `app-…` (the move prompt's locations, `services::update`),
//!   `game-install:<id>` (the directory `d:` maps for a library game) and
//!   `logs`; Finder is asked through `/usr/bin/open -R` with a 5 s deadline.
//! - **`open_known_page(KnownPage)`** (M4 contracts C13): one of a closed set of fixed pages
//!   (Apple's GPTK page), through `/usr/bin/open` with a 5 s deadline; no URL comes from the
//!   webview.
//! - **`rosetta_install()`** (CCR-1.9-2; WP-4.5.2, G5): the bundle's x86_64 helper opened through
//!   LaunchServices (`wtm_sys::lsregister::open_app`), so macOS offers its own Rosetta install.
//! - **The CLI link** (ARCHITECTURE §24; WP-4.5.2, G11): [`refresh_cli_link`] makes
//!   `$DATA/bin/jmac` a link to the running binary at every app start (not for a
//!   translocated copy); `cli_link_status` and `cli_link_install` are Settings' "Use jmac in
//!   Terminal", with the optional `~/.local/bin/jmac` link.

use super::Services;
use crate::api::{
    AppInfo, BuildKind, CONTRACT_VERSION, CliLinkView, DataKindView, KnownPage, PathRef,
    PlanTarget, Settings, SettingsPatch, Snapshot, SteamStatus,
};
use crate::wiring::DataKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wtm_model::{CoreError, EventSink, GameId, MacVersion, RecoveredSessions, SessionState};
use wtm_supervisor::journal::SessionJournal;

/// What the start-up step did (`Core::start`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupReport {
    /// The store's startup cleanup ran (the root has a `state.sqlite`).
    pub store_cleaned: bool,
    /// Sessions re-adopted or closed from the journal (§7.6).
    pub sessions: RecoveredSessions,
    /// Steps that failed; start-up never fails the core, each is logged.
    pub errors: Vec<String>,
}

/// Runs the start-up recovery once per process and data root (see the module docs) and returns
/// its report; later calls return the first report.
pub(crate) async fn startup(s: &Services) -> StartupReport {
    type Once = Arc<tokio::sync::OnceCell<StartupReport>>;
    static STARTED: OnceLock<Mutex<BTreeMap<PathBuf, Once>>> = OnceLock::new();
    let cell = STARTED
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(s.root.data.clone())
        .or_default()
        .clone();
    cell.get_or_init(|| run_startup(s)).await.clone()
}

async fn run_startup(s: &Services) -> StartupReport {
    let mut r = StartupReport::default();
    if super::artifacts::paths(s).state_db().is_file() {
        match super::artifacts::open_store(s).await {
            Ok(store) => {
                r.store_cleaned = true;
                // Time Machine and Spotlight keep out of the large roots, once per data root
                // (M4 contracts B4, C9; `Store::apply_exclusions`, WP-4.10).
                let excluded = tokio::task::spawn_blocking(move || store.apply_exclusions())
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                if let Err(e) = excluded {
                    r.errors.push(format!("backup exclusions: {e}"));
                }
            }
            Err(e) => r
                .errors
                .push(format!("store startup cleanup: {}", e.message)),
        }
    }
    if let Ok(driver) = s.launch_driver()
        && orphaned_rows(s)
    {
        match driver.recover().await {
            Ok(rec) => r.sessions = rec,
            Err(e) => r.errors.push(format!("session re-adoption: {}", e.message)),
        }
    }
    // The supervisor logs each re-adopted (with its leader's pid) and each closed session itself:
    // a row it cannot re-adopt does not stop the others, and then only the error comes back here.
    for e in &r.errors {
        tracing::warn!("start-up: {e}");
    }
    r
}

/// Whether the sessions journal has a live row whose owner died (cheap: one directory listing;
/// nothing is created). The owner is checked as re-adoption checks it, by pid and start time, so
/// a dead owner whose pid was reused still counts as dead; this process's own rows never do.
fn orphaned_rows(s: &Services) -> bool {
    super::sessions::journal(s)
        .list()
        .unwrap_or_default()
        .iter()
        .any(|r| r.is_live() && !r.owner.is_alive())
}

pub(crate) async fn subscribe(
    s: &Services,
    sink: Arc<dyn EventSink>,
) -> Result<Snapshot, CoreError> {
    listen(s, sink).await;
    let sessions = super::sessions::sessions_list(s)
        .await
        .map(|v| {
            v.into_iter()
                .filter(|x| !matches!(x.state, SessionState::Exited { .. }))
                .collect()
        })
        .unwrap_or_default();
    Ok(Snapshot {
        contract_version: CONTRACT_VERSION,
        jobs: s.jobs.snapshot(),
        sessions,
        steam: snapshot_steam(s).await,
        // What the job manager keeps in memory (`CoreReadOnly`, M4 contracts C9).
        notices: s.jobs.notices(),
    })
}

/// `subscribe` without its snapshot (`CoreApi::listen`, the CLI's printers): the start-up
/// recovery, the adoption of interrupted rows and the subscriber, but no session list and no
/// Steam status read (with a Steam prefix, `steam status` builds the client host's view).
pub(crate) async fn listen(s: &Services, sink: Arc<dyn EventSink>) {
    // The app's first call: its start-up recovery runs here (the CLI calls `Core::start`).
    startup(s).await;
    // Rows earlier runs left interrupted: the UI's "Resume" (§7.6), with their ids.
    let data = s.root.data.clone();
    s.jobs.adopt(super::jobs::restartable, |kind, _label| {
        super::jobs::titles::of(&data, kind)
    });
    s.bus.replace_api_subscriber(sink);
}

/// The Steam state the UI's events are reduced onto: `steam status` (local: account file, acf
/// files and the client host's files; no network, no Keychain). Before fix/m3-ui-events the
/// snapshot had none, so the UI dropped `SignedIn` and the other Steam events of a session that
/// started signed out (row 38 of the M3 sitting: the sign-in card stayed "Waiting" after a QR
/// sign-in). `None` only when the status cannot be read; the UI then asks `steam_status` itself.
async fn snapshot_steam(s: &Services) -> Option<SteamStatus> {
    super::steam::steam_status(s)
        .await
        .inspect_err(|e| tracing::warn!(error = %e, "the snapshot has no Steam status"))
        .ok()
}

pub(crate) async fn app_info(s: &Services) -> Result<AppInfo, CoreError> {
    Ok(AppInfo {
        version: crate::VERSION.to_owned(),
        contract_version: CONTRACT_VERSION,
        build: BuildKind::current(),
        data_kind: match s.root.kind {
            DataKind::Production => DataKindView::Production,
            DataKind::Dev => DataKindView::Dev,
            DataKind::Custom => DataKindView::Custom,
        },
        fake_core: false,
        // `kern.osproductversion`; a failed probe reads as the product floor (no Liquid Glass).
        macos: wtm_sys::procinfo::os_version().unwrap_or(MacVersion::FLOOR),
    })
}

// ---- settings (`config.toml`) -----------------------------------------------------------------

/// `config.toml`'s schema (§5 rule 6: readers accept N and N−1).
const CONFIG_SCHEMA: u32 = 1;

/// The file: `schema` plus a `[settings]` table. Other top-level keys and tables (later schemas'
/// sections) are kept as they are.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    settings: SettingsFile,
    #[serde(flatten)]
    rest: toml::Table,
}

/// [`Settings`] as stored (snake_case, every key optional).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SettingsFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    steam_client_idle_timeout_min: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speculative_warm: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_gui_sessions: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_games_on_quit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pause_downloads_while_playing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    verbose_logs: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    check_for_updates: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    protondb_online: Option<bool>,
}

impl SettingsFile {
    /// The settings over the defaults of a production (`production`) or other root.
    fn to_settings(&self, experimental: bool, production: bool) -> Settings {
        let d = Settings::defaults_for(production);
        Settings {
            steam_client_idle_timeout_min: self
                .steam_client_idle_timeout_min
                .unwrap_or(d.steam_client_idle_timeout_min),
            speculative_warm: self.speculative_warm.unwrap_or(d.speculative_warm),
            max_gui_sessions: self.max_gui_sessions.unwrap_or(d.max_gui_sessions),
            stop_games_on_quit: self.stop_games_on_quit.unwrap_or(d.stop_games_on_quit),
            pause_downloads_while_playing: self
                .pause_downloads_while_playing
                .unwrap_or(d.pause_downloads_while_playing),
            verbose_logs: self.verbose_logs.unwrap_or(d.verbose_logs),
            check_for_updates: self.check_for_updates.unwrap_or(d.check_for_updates),
            experimental_renderers: experimental,
            protondb_online: self.protondb_online.unwrap_or(d.protondb_online),
        }
    }

    fn from_settings(s: &Settings) -> SettingsFile {
        SettingsFile {
            steam_client_idle_timeout_min: Some(s.steam_client_idle_timeout_min),
            speculative_warm: Some(s.speculative_warm),
            max_gui_sessions: Some(s.max_gui_sessions),
            stop_games_on_quit: Some(s.stop_games_on_quit),
            pause_downloads_while_playing: Some(s.pause_downloads_while_playing),
            verbose_logs: Some(s.verbose_logs),
            check_for_updates: Some(s.check_for_updates),
            protondb_online: Some(s.protondb_online),
        }
    }
}

fn config_path(s: &Services) -> PathBuf {
    s.root.data.join("config.toml")
}

/// Reads `config.toml`; a missing file is the defaults, a newer schema is refused.
fn read_config(path: &Path) -> Result<ConfigFile, CoreError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ConfigFile::default()),
        Err(e) => {
            return Err(CoreError::internal(format!("read {}: {e}", path.display())));
        }
    };
    let file: ConfigFile = toml::from_str(&text)
        .map_err(|e| CoreError::invalid_input(format!("{} is not valid: {e}", path.display())))?;
    if file.schema > CONFIG_SCHEMA {
        return Err(CoreError::unsupported(format!(
            "{} has schema {}; this jmac reads up to {CONFIG_SCHEMA}",
            path.display(),
            file.schema
        )));
    }
    Ok(file)
}

/// Settings ▸ "Verbose logs" of `root`, read before anything logs (the log filter of a process). A
/// file that does not read is the default: logging must not stop a command.
pub fn verbose_logs(root: &crate::wiring::DataRoot) -> bool {
    read_config(&root.data.join("config.toml"))
        .ok()
        .and_then(|f| f.settings.verbose_logs)
        .unwrap_or_else(|| Settings::default().verbose_logs)
}

/// The experimental toggle: the store's, when the root has a store.
async fn experimental(s: &Services) -> Result<bool, CoreError> {
    if !super::artifacts::paths(s).state_db().is_file() {
        return Ok(false);
    }
    let store = super::artifacts::open_store(s).await?;
    tokio::task::spawn_blocking(move || Ok(store.experimental()?))
        .await
        .map_err(|e| CoreError::internal(format!("store task: {e}")))?
}

pub(crate) async fn settings_get(s: &Services) -> Result<Settings, CoreError> {
    let path = config_path(s);
    let file = tokio::task::spawn_blocking(move || read_config(&path))
        .await
        .map_err(|e| CoreError::internal(format!("settings task: {e}")))??;
    let production = s.root.kind == DataKind::Production;
    Ok(file
        .settings
        .to_settings(experimental(s).await?, production))
}

/// Applies a patch: the store's experimental toggle first (it is the truth for that setting, and
/// a refusal leaves `config.toml` as it was), then `config.toml`; if that write fails, the toggle
/// is put back. One read-modify-write at a time in this process (the app's settings screen can
/// send patches back to back); across processes the atomic write keeps the file whole.
pub(crate) async fn settings_set(s: &Services, p: SettingsPatch) -> Result<Settings, CoreError> {
    static ONE_WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _writer = ONE_WRITER.lock().await;
    let mut settings = settings_get(s).await?;
    let was_experimental = settings.experimental_renderers;
    p.apply(&mut settings).map_err(CoreError::invalid_input)?;
    let toggled = settings.experimental_renderers != was_experimental;
    if toggled {
        super::artifacts::experimental_set(s, settings.experimental_renderers).await?;
    }
    let path = config_path(s);
    let next = settings.clone();
    let written = tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
        let mut file = read_config(&path)?;
        file.schema = CONFIG_SCHEMA;
        file.settings = SettingsFile::from_settings(&next);
        let text =
            toml::to_string(&file).map_err(|e| CoreError::internal(format!("settings: {e}")))?;
        if let Some(dir) = path.parent() {
            wtm_store::fsutil::ensure_dir(dir)?;
        }
        wtm_store::fsutil::atomic_write(&path, text.as_bytes(), 0o644)?;
        Ok(())
    })
    .await
    .map_err(|e| CoreError::internal(format!("settings task: {e}")))
    .and_then(|r| r);
    if let Err(e) = written {
        if toggled && let Err(undo) = super::artifacts::experimental_set(s, was_experimental).await
        {
            tracing::warn!(error = %undo, "settings: could not put the experimental toggle back");
        }
        return Err(e);
    }
    Ok(settings)
}

// ---- reveal -----------------------------------------------------------------------------------

/// The path a `PathRef` names (raw paths never cross IPC, §16.3).
async fn reveal_target(s: &Services, p: &PathRef) -> Result<PathBuf, CoreError> {
    let unknown = || CoreError::not_found(format!("unknown location {p}"));
    if p.0 == "logs" {
        return Ok(s.root.logs.clone());
    }
    if let Some(id) = p.0.strip_prefix("game-install:") {
        let id: GameId = id.parse().map_err(|_| unknown())?;
        let dir = super::library::launch_drive_root(s, &PlanTarget::Game(id)).await?;
        return Ok(dir.as_path().to_path_buf());
    }
    if let Some(path) = super::storage::reveal_path(s, &p.0)? {
        return Ok(path);
    }
    super::update::reveal_path(&p.0)?.ok_or_else(unknown)
}

pub(crate) async fn reveal(s: &Services, p: PathRef) -> Result<(), CoreError> {
    let path = reveal_target(s, &p).await?;
    if !path.exists() {
        return Err(CoreError::not_found(format!(
            "{} does not exist",
            path.display()
        )));
    }
    tokio::task::spawn_blocking(move || open_reveal(&path))
        .await
        .map_err(|e| CoreError::internal(format!("reveal task: {e}")))?
}

/// Opens one of the fixed pages in the default browser (M4 contracts C13): `/usr/bin/open <url>`
/// through `wtm-sys`'s bounded tool spawn (5 s). The URL is [`KnownPage::url`]'s, never one the
/// webview sent.
pub(crate) async fn open_known_page(_s: &Services, page: KnownPage) -> Result<(), CoreError> {
    let (program, args) = known_page_command(page);
    tokio::task::spawn_blocking(move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        wtm_sys::spawn::run_tool(program, &args, Duration::from_secs(5))
            .map(|_| ())
            .map_err(|e| CoreError::internal(format!("open {}: {e}", page.url())))
    })
    .await
    .map_err(|e| CoreError::internal(format!("open task: {e}")))?
}

/// The program and arguments that open `page`.
fn known_page_command(page: KnownPage) -> (&'static str, Vec<String>) {
    ("/usr/bin/open", vec![page.url().to_owned()])
}

/// `open -R <path>` (Finder selects it), bounded by a 5 s deadline.
fn open_reveal(path: &Path) -> Result<(), CoreError> {
    const DEADLINE: Duration = Duration::from_secs(5);
    let mut child = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| CoreError::internal(format!("open -R: {e}")))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => {
                return Err(CoreError::internal(format!("open -R exited with {st}")));
            }
            Ok(None) if start.elapsed() >= DEADLINE => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::timeout("Finder did not answer within 5 s"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(CoreError::internal(format!("open -R: {e}"))),
        }
    }
}

// ---- "Install Rosetta" (CCR-1.9-2; WP-4.5.2, G5) ---------------------------------------------

/// macOS's own way, for `detail` (the CLI prints it; the app keeps its own fallback text).
const ROSETTA_BY_HAND: &str = "install Rosetta yourself: run `softwareupdate --install-rosetta` \
                               in Terminal and accept Apple's licence there";

/// Opens the app bundle's Rosetta helper (`wtm_diag::rosetta::HELPER_APP`, x86_64 only) through
/// LaunchServices, so that macOS offers its own Rosetta install and licence on a Mac without
/// Rosetta. `open`'s no-Rosetta answer (`Opened::NeedsRosetta`, -10665) is that offer, not a
/// failure. Nothing here installs Rosetta or agrees to the licence; the UI checks again when the
/// app is active again.
pub(crate) async fn rosetta_install(_s: &Services) -> Result<(), CoreError> {
    let exe = std::env::current_exe()
        .map_err(|e| CoreError::internal(format!("the running binary is unknown: {e}")))?;
    tokio::task::spawn_blocking(move || {
        rosetta_install_with(&exe, &|app: &Path| wtm_sys::lsregister::open_app(app))
    })
    .await
    .map_err(|e| CoreError::internal(format!("rosetta task: {e}")))?
}

/// The LaunchServices call [`rosetta_install_with`] makes (tests pass their own).
pub(crate) type OpenApp<'a> =
    &'a dyn Fn(&Path) -> Result<wtm_sys::lsregister::Opened, wtm_sys::spawn::ToolError>;

/// [`rosetta_install`] for the binary `exe`, opening the helper with `open`.
pub(crate) fn rosetta_install_with(exe: &Path, open: OpenApp<'_>) -> Result<(), CoreError> {
    use wtm_diag::rosetta::{HELPER_APP, helper_app, helper_exe};
    let missing = |why: String| {
        CoreError::not_found("This copy of jmac can't open macOS's Rosetta installer")
            .with_detail(format!("{why}; {ROSETTA_BY_HAND}"))
    };
    let Some(app) = helper_app(exe) else {
        return Err(missing(format!(
            "{} does not run from an app bundle, so there is no Contents/Helpers/{HELPER_APP}",
            exe.display()
        )));
    };
    if !helper_exe(&app).is_file() {
        return Err(missing(format!(
            "{} is missing",
            helper_exe(&app).display()
        )));
    }
    match open(&app) {
        Ok(opened) => {
            tracing::info!(helper = %app.display(), ?opened, "opened the Rosetta helper");
            Ok(())
        }
        Err(e) => Err(
            CoreError::internal("macOS couldn't open jmac's Rosetta installer")
                .with_detail(format!("{e}; {ROSETTA_BY_HAND}")),
        ),
    }
}

// ---- the CLI link (ARCHITECTURE §24 "$DATA/bin/jmac"; WP-4.5.2, G11) ------------------

/// `$DATA/bin/jmac`: a link to the app's multi-call binary, which is the CLI under that
/// name (`wintomac_cli::cli_args`).
pub(crate) const CLI_LINK: &str = "jmac";
/// The user's own bin folder under the home folder (no admin rights needed), and the link there.
pub(crate) const USER_BIN: &str = ".local/bin";
pub(crate) const USER_LINK: &str = "jmac";

/// The shell startup files that set the PATH of a new Terminal window (zsh, bash, sh, fish).
const STARTUP_FILES: [&str; 9] = [
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".bash_profile",
    ".bashrc",
    ".profile",
    ".config/fish/config.fish",
    ".config/fish/fish_variables",
];

/// What the app start did with `$DATA/bin/jmac`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CliLinkRefresh {
    Created,
    Updated,
    Unchanged,
    /// Left as it was, and why (a translocated copy would link to a mount that goes away).
    Skipped(String),
}

/// `$DATA/bin/jmac` of `data`.
pub(crate) fn cli_link_path(data: &Path) -> PathBuf {
    data.join("bin").join(CLI_LINK)
}

/// Creates or refreshes `$DATA/bin/jmac` → this binary (the app, at every start).
pub(crate) async fn refresh_cli_link(s: &Services) -> Result<CliLinkRefresh, CoreError> {
    let data = s.root.data.clone();
    let exe = std::env::current_exe()
        .map_err(|e| CoreError::internal(format!("the running binary is unknown: {e}")))?;
    tokio::task::spawn_blocking(move || refresh_cli_link_at(&data, &exe))
        .await
        .map_err(|e| CoreError::internal(format!("link task: {e}")))?
}

/// [`refresh_cli_link`] for the data root `data` and the binary `exe`: the link points at `exe`
/// with symlinks resolved, and is replaced atomically (a new link renamed over the old one). A
/// binary that runs translocated is skipped. A directory in the link's place is refused.
pub(crate) fn refresh_cli_link_at(data: &Path, exe: &Path) -> Result<CliLinkRefresh, CoreError> {
    let io = |what: &str, p: &Path, e: std::io::Error| {
        CoreError::internal(format!("{what} {}: {e}", p.display()))
    };
    let target = std::fs::canonicalize(exe).map_err(|e| io("cannot resolve", exe, e))?;
    if wtm_sys::translocation::looks_translocated(&target)
        || wtm_sys::translocation::bundle_of(&target).is_some_and(|b| {
            matches!(
                wtm_sys::translocation::status(&b),
                Ok((
                    wtm_sys::translocation::Translocation::Translocated { .. },
                    _
                ))
            )
        })
    {
        return Ok(CliLinkRefresh::Skipped(
            "the app runs translocated; the link would lead to a mount that goes away".into(),
        ));
    }
    let link = cli_link_path(data);
    let bin = link.parent().unwrap_or(data);
    let before = match std::fs::symlink_metadata(&link) {
        Ok(m) if m.is_dir() => {
            return Err(CoreError::conflict(format!(
                "{} is a folder, not jmac's command",
                link.display()
            )));
        }
        Ok(m) if m.file_type().is_symlink() => {
            if std::fs::read_link(&link).ok().as_deref() == Some(target.as_path()) {
                return Ok(CliLinkRefresh::Unchanged);
            }
            CliLinkRefresh::Updated
        }
        Ok(_) => CliLinkRefresh::Updated,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => CliLinkRefresh::Created,
        Err(e) => return Err(io("cannot read", &link, e)),
    };
    std::fs::create_dir_all(bin).map_err(|e| io("cannot create", bin, e))?;
    let tmp = bin.join(format!(".{CLI_LINK}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(&target, &tmp).map_err(|e| io("cannot link", &tmp, e))?;
    if let Err(e) = std::fs::rename(&tmp, &link) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io("cannot replace", &link, e));
    }
    Ok(before)
}

/// "Use jmac in Terminal": the command and the user link (reads only).
pub(crate) async fn cli_link_status(s: &Services) -> Result<CliLinkView, CoreError> {
    let data = s.root.data.clone();
    let home = home_dir()?;
    let env = ShellEnv::of_this_process();
    tokio::task::spawn_blocking(move || Ok(cli_link_status_at(&data, &home, &env)))
        .await
        .map_err(|e| CoreError::internal(format!("link task: {e}")))?
}

/// Creates `~/.local/bin/jmac` → `$DATA/bin/jmac`, then answers as
/// [`cli_link_status`]. Only the production data root makes it: `~/.local/bin/jmac` is one
/// name for the whole account, and a debug build or a `WINTOMAC_HOME` root keeps its own data
/// root (its `$DATA/bin/jmac` stays usable by its full path).
pub(crate) async fn cli_link_install(s: &Services) -> Result<CliLinkView, CoreError> {
    if s.root.kind != crate::wiring::DataKind::Production {
        return Err(CoreError::unsupported(
            "This copy of jmac uses its own data folder, so it doesn't add the jmac \
             command to Terminal. Copy the command above instead",
        )
        .with_detail(format!(
            "a {:?} data root ({}) leaves ~/{USER_BIN}/{USER_LINK} to the installed app",
            s.root.kind,
            s.root.data.display()
        )));
    }
    let data = s.root.data.clone();
    let home = home_dir()?;
    let env = ShellEnv::of_this_process();
    tokio::task::spawn_blocking(move || {
        cli_link_install_at(&data, &home)?;
        Ok(cli_link_status_at(&data, &home, &env))
    })
    .await
    .map_err(|e| CoreError::internal(format!("link task: {e}")))?
}

fn home_dir() -> Result<PathBuf, CoreError> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .ok_or_else(|| CoreError::internal("HOME is not set"))
}

/// Whether the link at `link` leads to `target` (the same path, or the same file once both are
/// resolved).
fn leads_to(link: &Path, target: &Path) -> bool {
    if std::fs::read_link(link).ok().as_deref() == Some(target) {
        return true;
    }
    match (std::fs::canonicalize(link), std::fs::canonicalize(target)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// [`cli_link_install`] under `data` and `home`: never replaces anything that is not already a
/// link to this data root's command.
pub(crate) fn cli_link_install_at(data: &Path, home: &Path) -> Result<(), CoreError> {
    let target = cli_link_path(data);
    if !target.is_file() {
        return Err(CoreError::not_found(
            "jmac's Terminal command isn't ready yet; quit and open jmac again",
        )
        .with_detail(format!("{} is missing or broken", target.display())));
    }
    let dir = home.join(USER_BIN);
    let link = dir.join(USER_LINK);
    match std::fs::symlink_metadata(&link) {
        Ok(_) if leads_to(&link, &target) => return Ok(()),
        Ok(_) => {
            return Err(CoreError::conflict(
                "There is already a different jmac command in your .local/bin folder",
            )
            .with_detail(format!(
                "{} exists and does not lead to {}; jmac leaves it alone",
                link.display(),
                target.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(CoreError::internal(format!(
                "cannot read {}: {e}",
                link.display()
            )));
        }
    }
    std::fs::create_dir_all(&dir)
        .map_err(|e| CoreError::internal(format!("cannot create {}: {e}", dir.display())))?;
    std::os::unix::fs::symlink(&target, &link)
        .map_err(|e| CoreError::internal(format!("cannot create {}: {e}", link.display())))
}

/// The two things [`cli_link_status_at`] reads from the environment: this process's `PATH` and
/// the user's login shell (`$SHELL`).
#[derive(Debug, Clone, Default)]
pub(crate) struct ShellEnv {
    pub(crate) path: Option<std::ffi::OsString>,
    pub(crate) shell: Option<String>,
}

impl ShellEnv {
    fn of_this_process() -> ShellEnv {
        ShellEnv {
            path: std::env::var_os("PATH"),
            shell: std::env::var("SHELL").ok(),
        }
    }
}

/// [`cli_link_status`] under `data` and `home`, with `env` (this process's `PATH` and `$SHELL`).
pub(crate) fn cli_link_status_at(data: &Path, home: &Path, env: &ShellEnv) -> CliLinkView {
    let target = cli_link_path(data);
    let ready = target.is_file();
    let link = home.join(USER_BIN).join(USER_LINK);
    let exists = std::fs::symlink_metadata(&link).is_ok();
    let installed = exists && leads_to(&link, &target);
    let on_path = user_bin_on_path(home, env.path.as_deref());
    CliLinkView {
        ready,
        command: if installed && on_path {
            USER_LINK.to_owned()
        } else {
            shell_command(&target, home)
        },
        user_link: format!("~/{USER_BIN}/{USER_LINK}"),
        user_link_installed: installed,
        user_link_taken: exists && !installed,
        on_path,
        path_line: path_line(env.shell.as_deref()),
    }
}

/// What to paste into Terminal once so that new Terminal windows look in `~/.local/bin`, for the
/// login shell `shell` (`$SHELL`; zsh, macOS's default, when it is unknown): `fish_add_path` for
/// fish, else an `export PATH` line added to the shell's login file.
pub(crate) fn path_line(shell: Option<&str>) -> String {
    const EXPORT: &str = r#"export PATH="$HOME/.local/bin:$PATH""#;
    let name = shell
        .and_then(|s| Path::new(s).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("zsh");
    match name {
        "fish" => format!("fish_add_path ~/{USER_BIN}"),
        "bash" => format!("echo '{EXPORT}' >> ~/.bash_profile"),
        "zsh" => format!("echo '{EXPORT}' >> ~/.zprofile"),
        _ => format!("echo '{EXPORT}' >> ~/.profile"),
    }
}

/// Whether `~/.local/bin` is on the PATH of a new Terminal window, as far as can be told without
/// running the user's shell: `path` (this process's) has it, or a line of a shell startup file
/// that is no comment names it beside a PATH setting (`PATH=`, zsh's `path`, `fish_add_path`, or
/// fish's `fish_user_paths`, which `fish_variables` stores with the dot escaped as `\x2e`).
pub(crate) fn user_bin_on_path(home: &Path, path: Option<&std::ffi::OsStr>) -> bool {
    let dir = home.join(USER_BIN);
    if path.is_some_and(|p| std::env::split_paths(p).any(|d| d == dir)) {
        return true;
    }
    let conf_d = home.join(".config/fish/conf.d");
    let fish: Vec<PathBuf> = std::fs::read_dir(&conf_d)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "fish"))
        .collect();
    STARTUP_FILES
        .iter()
        .map(|f| home.join(f))
        .chain(fish)
        .any(|f| {
            use std::io::Read as _;
            let mut text = String::new();
            std::fs::File::open(&f)
                .and_then(|h| h.take(1 << 20).read_to_string(&mut text))
                .is_ok()
                && text.lines().any(adds_user_bin)
        })
}

/// One startup file line that puts `~/.local/bin` on the PATH (see [`user_bin_on_path`]).
fn adds_user_bin(line: &str) -> bool {
    let line = line.trim_start();
    !line.starts_with('#')
        && (line.contains(USER_BIN) || line.contains(r"\x2elocal/bin"))
        && line.to_ascii_lowercase().contains("path")
}

/// `p` as a shell word to paste into Terminal: `"$HOME/…"` under the home folder (so no account
/// name is shown or copied), else single-quoted.
pub(crate) fn shell_command(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(rest) => {
            let mut out = String::from("\"$HOME/");
            for c in rest.to_string_lossy().chars() {
                if matches!(c, '"' | '\\' | '$' | '`') {
                    out.push('\\');
                }
                out.push(c);
            }
            out.push('"');
            out
        }
        Err(_) => format!("'{}'", p.to_string_lossy().replace('\'', r"'\''")),
    }
}

#[cfg(test)]
mod tests {
    /// C13: the one known page is Apple's GPTK page, opened by `/usr/bin/open` (never run here:
    /// it would open a browser).
    #[test]
    fn known_pages_are_fixed_apple_urls() {
        let (program, args) = super::known_page_command(KnownPage::GptkDownload);
        assert_eq!(program, "/usr/bin/open");
        assert_eq!(
            args,
            ["https://developer.apple.com/games/game-porting-toolkit/"]
        );
        assert!(
            KnownPage::GptkDownload
                .url()
                .starts_with("https://developer.apple.com/")
        );
    }

    use super::*;
    use crate::wiring::{DataRoot, Seams};

    fn services(data: &Path) -> Services {
        let mut s = Services::for_tests(Seams::new());
        s.root = DataRoot::custom(data.to_path_buf());
        s
    }

    // ---- WP-4.5.2: the CLI link (G11) and Install Rosetta (G5) ---------------------------------

    /// A fake app bundle under `dir` whose `Contents/MacOS/wintomac-app` exists; its path.
    fn fake_app_binary(dir: &Path) -> PathBuf {
        let macos = dir.join("jmac.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("wintomac-app");
        std::fs::write(&exe, "binary").unwrap();
        exe
    }

    /// The link is created under a fresh data root, kept when it already leads to the binary,
    /// moved when the app moved, and a directory in its place is refused.
    #[test]
    fn cli_link_is_created_and_refreshed_under_a_temporary_data_root() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let exe = fake_app_binary(&t.path().join("one"));
        let real = std::fs::canonicalize(&exe).unwrap();
        assert_eq!(
            refresh_cli_link_at(&data, &exe).unwrap(),
            CliLinkRefresh::Created
        );
        let link = cli_link_path(&data);
        assert!(link.ends_with("bin/jmac"), "{link:?}");
        assert_eq!(std::fs::read_link(&link).unwrap(), real);
        assert_eq!(
            refresh_cli_link_at(&data, &exe).unwrap(),
            CliLinkRefresh::Unchanged
        );
        // The app moved: the next start points the link at the new copy.
        let moved = fake_app_binary(&t.path().join("Applications"));
        assert_eq!(
            refresh_cli_link_at(&data, &moved).unwrap(),
            CliLinkRefresh::Updated
        );
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            std::fs::canonicalize(&moved).unwrap()
        );
        // A plain file of ours is replaced; nothing is left behind in bin/.
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "old copy").unwrap();
        assert_eq!(
            refresh_cli_link_at(&data, &exe).unwrap(),
            CliLinkRefresh::Updated
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let names: Vec<_> = std::fs::read_dir(data.join("bin"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["jmac"], "{names:?}");
        // A folder there is not ours to replace.
        std::fs::remove_file(&link).unwrap();
        std::fs::create_dir(&link).unwrap();
        let e = refresh_cli_link_at(&data, &exe).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
        // A binary that does not exist cannot be linked.
        let e = refresh_cli_link_at(&t.path().join("other"), &t.path().join("nope")).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Internal, "{e:?}");
        assert!(!t.path().join("other/bin").exists());
    }

    /// A translocated copy leaves the link as it was.
    #[test]
    fn cli_link_skips_a_translocated_copy() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let exe = fake_app_binary(
            &t.path()
                .join("AppTranslocation/0A1B2C3D-4E5F-6A7B-8C9D-0E1F2A3B4C5D/d"),
        );
        assert!(matches!(
            refresh_cli_link_at(&data, &exe).unwrap(),
            CliLinkRefresh::Skipped(_)
        ));
        assert!(!cli_link_path(&data).exists());
    }

    /// Settings' "Use jmac in Terminal": the command before and after the user link, the
    /// link made only where nothing else is, and the PATH found in a startup file.
    #[test]
    fn cli_link_user_link_is_made_under_home_and_never_replaces_another_file() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let data = home.join("Library/Application Support/jmac");
        std::fs::create_dir_all(&home).unwrap();
        // Before the app made its link: not ready, and nothing to install.
        let v = cli_link_status_at(&data, &home, &ShellEnv::default());
        assert!(
            !v.ready && !v.user_link_installed && !v.user_link_taken && !v.on_path,
            "{v:?}"
        );
        let e = cli_link_install_at(&data, &home).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
        assert!(!home.join(".local").exists());

        let exe = fake_app_binary(&t.path().join("Applications"));
        refresh_cli_link_at(&data, &exe).unwrap();
        let v = cli_link_status_at(&data, &home, &ShellEnv::default());
        assert!(v.ready, "{v:?}");
        // Quoted for the shell, with the home folder as $HOME (no account name).
        assert_eq!(
            v.command,
            "\"$HOME/Library/Application Support/jmac/bin/jmac\""
        );
        assert_eq!(v.user_link, "~/.local/bin/jmac");

        cli_link_install_at(&data, &home).unwrap();
        let user = home.join(".local/bin/jmac");
        assert_eq!(std::fs::read_link(&user).unwrap(), cli_link_path(&data));
        // Again: nothing changes.
        cli_link_install_at(&data, &home).unwrap();
        let v = cli_link_status_at(&data, &home, &ShellEnv::default());
        assert!(v.user_link_installed && !v.user_link_taken, "{v:?}");
        // Not on the PATH yet: the full command stays.
        assert!(!v.on_path, "{v:?}");
        assert!(v.command.ends_with("/bin/jmac\""), "{v:?}");
        // A startup file that adds ~/.local/bin: `jmac` is enough.
        std::fs::write(
            home.join(".zprofile"),
            "export PATH=\"$HOME/.local/bin:$PATH\"\n",
        )
        .unwrap();
        let v = cli_link_status_at(&data, &home, &ShellEnv::default());
        assert!(v.on_path, "{v:?}");
        assert_eq!(v.command, "jmac");
        // So does this process's PATH.
        std::fs::remove_file(home.join(".zprofile")).unwrap();
        let path =
            std::env::join_paths([PathBuf::from("/usr/bin"), home.join(".local/bin")]).unwrap();
        assert!(user_bin_on_path(&home, Some(&path)));
        assert!(!user_bin_on_path(
            &home,
            Some(std::ffi::OsStr::new("/usr/bin:/bin"))
        ));
        std::fs::create_dir_all(home.join(".config/fish/conf.d")).unwrap();
        std::fs::write(
            home.join(".config/fish/conf.d/path.fish"),
            "fish_add_path ~/.local/bin\n",
        )
        .unwrap();
        assert!(user_bin_on_path(&home, None));
        std::fs::remove_file(home.join(".config/fish/conf.d/path.fish")).unwrap();
        // A comment, or a line that only mentions the folder, does not count.
        std::fs::write(
            home.join(".zshrc"),
            "# export PATH=\"$HOME/.local/bin:$PATH\"\nalias t=~/.local/bin/tool\n",
        )
        .unwrap();
        assert!(!user_bin_on_path(&home, None));
        // zsh's `path` array counts.
        std::fs::write(home.join(".zshrc"), "path=(~/.local/bin $path)\n").unwrap();
        assert!(user_bin_on_path(&home, None));
        std::fs::remove_file(home.join(".zshrc")).unwrap();
        // fish's universal variables, with the dot escaped as fish stores it.
        std::fs::write(
            home.join(".config/fish/fish_variables"),
            "# This file contains fish universal variable definitions.\n\
             SETUVAR fish_user_paths:/Users/someone/\\x2elocal/bin\\x1e/opt/homebrew/bin\n",
        )
        .unwrap();
        assert!(user_bin_on_path(&home, None));
        std::fs::remove_file(home.join(".config/fish/fish_variables")).unwrap();
        assert!(!user_bin_on_path(&home, None));

        // Someone else's `jmac` there is left alone.
        std::fs::remove_file(&user).unwrap();
        std::fs::write(&user, "#!/bin/sh\necho mine\n").unwrap();
        let e = cli_link_install_at(&data, &home).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Conflict, "{e:?}");
        assert!(!e.message.contains('`'), "{e:?}");
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            "#!/bin/sh\necho mine\n"
        );
        let v = cli_link_status_at(&data, &home, &ShellEnv::default());
        assert!(v.user_link_taken && !v.user_link_installed, "{v:?}");
    }

    /// The line to paste once, per login shell; zsh (macOS's default) when `$SHELL` is unknown.
    #[test]
    fn cli_link_path_line_fits_the_login_shell() {
        let zsh = r#"echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile"#;
        assert_eq!(path_line(Some("/bin/zsh")), zsh);
        assert_eq!(path_line(None), zsh);
        assert_eq!(
            path_line(Some("/opt/homebrew/bin/fish")),
            "fish_add_path ~/.local/bin"
        );
        assert_eq!(
            path_line(Some("/bin/bash")),
            r#"echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bash_profile"#
        );
        assert_eq!(
            path_line(Some("/bin/sh")),
            r#"echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.profile"#
        );
        let env = ShellEnv {
            path: None,
            shell: Some("/usr/local/bin/fish".into()),
        };
        let t = tempfile::tempdir().unwrap();
        let v = cli_link_status_at(&t.path().join("d"), t.path(), &env);
        assert_eq!(v.path_line, "fish_add_path ~/.local/bin");
    }

    /// A debug build or a `WINTOMAC_HOME` root never makes the account's `~/.local/bin/jmac`.
    #[tokio::test]
    async fn cli_link_install_is_only_for_the_production_data_root() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        assert_ne!(s.root.kind, crate::wiring::DataKind::Production);
        let e = cli_link_install(&s).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported, "{e:?}");
        assert!(
            !e.message.contains('`') && !e.message.contains("--"),
            "{e:?}"
        );
    }

    #[test]
    fn cli_link_commands_quote_for_the_shell() {
        let home = Path::new("/Users/someone");
        assert_eq!(
            shell_command(Path::new("/Users/someone/a b/$x\"`\\/c"), home),
            "\"$HOME/a b/\\$x\\\"\\`\\\\/c\""
        );
        assert_eq!(
            shell_command(Path::new("/Volumes/Data/it's/wintomac-cli"), home),
            "'/Volumes/Data/it'\\''s/wintomac-cli'"
        );
    }

    /// Install Rosetta's error paths: no bundle (a dev build), a bundle without the helper, and a
    /// LaunchServices refusal; a run `open` had not finished is no error. Nothing is opened here.
    #[test]
    fn rosetta_install_opens_the_bundles_helper_and_explains_its_failures() {
        use std::cell::RefCell;
        use wtm_sys::lsregister::Opened;
        use wtm_sys::spawn::ToolError;
        let t = tempfile::tempdir().unwrap();
        let opened = RefCell::new(Vec::<PathBuf>::new());
        let ok = |p: &Path| {
            opened.borrow_mut().push(p.to_path_buf());
            Ok(Opened::Done)
        };
        // A dev build: no app bundle around the binary.
        let dev = t.path().join("target/debug/wintomac-app");
        std::fs::create_dir_all(dev.parent().unwrap()).unwrap();
        std::fs::write(&dev, "binary").unwrap();
        let e = rosetta_install_with(&dev, &ok).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
        let detail = e.detail.clone().unwrap_or_default();
        assert!(detail.contains("softwareupdate --install-rosetta"), "{e:?}");
        assert!(!detail.contains("--agree-to-license"), "{e:?}");
        assert!(!e.message.contains('`'), "{e:?}");
        // A bundle without the helper.
        let exe = fake_app_binary(t.path());
        let e = rosetta_install_with(&exe, &ok).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
        assert!(
            e.detail
                .as_deref()
                .is_some_and(|d| d.contains("jmac-rosetta")),
            "{e:?}"
        );
        assert!(opened.borrow().is_empty());
        // With the helper: it is what LaunchServices is asked to open.
        let helper = t.path().join("jmac.app/Contents/Helpers/jmac-rosetta.app");
        std::fs::create_dir_all(helper.join("Contents/MacOS")).unwrap();
        std::fs::write(helper.join("Contents/MacOS/jmac-rosetta"), "x86_64").unwrap();
        rosetta_install_with(&exe, &ok).unwrap();
        assert_eq!(opened.borrow().len(), 1);
        assert!(
            opened.borrow()[0].ends_with("jmac.app/Contents/Helpers/jmac-rosetta.app"),
            "{:?}",
            opened.borrow()
        );
        // Still waiting (macOS's dialog may be up), or LaunchServices' no-Rosetta answer
        // (-10665, which a double-click also gets while macOS offers the install): fine.
        rosetta_install_with(&exe, &|_: &Path| Ok(Opened::StillWaiting)).unwrap();
        rosetta_install_with(&exe, &|_: &Path| Ok(Opened::NeedsRosetta)).unwrap();
        // LaunchServices refused otherwise: an internal error with `open`'s words and the
        // Terminal way.
        let refused = |_: &Path| {
            Err(ToolError::Failed {
                tool: "open".into(),
                status: "exit status: 1".into(),
                stdout: String::new(),
                stderr: "LSOpenURLsWithRole() failed with error -10810".into(),
            })
        };
        let e = rosetta_install_with(&exe, &refused).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Internal, "{e:?}");
        assert!(!e.message.contains('`'), "{e:?}");
        let d = e.detail.unwrap_or_default();
        assert!(d.contains("-10810") && d.contains("softwareupdate"), "{d}");
    }

    #[tokio::test]
    async fn settings_default_without_a_file_and_persist_a_patch() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        assert_eq!(settings_get(&s).await.unwrap(), Settings::default());
        assert!(
            !t.path().join("config.toml").exists(),
            "reading creates nothing"
        );
        let p = SettingsPatch {
            verbose_logs: Some(true),
            max_gui_sessions: Some(2),
            ..SettingsPatch::default()
        };
        let got = settings_set(&s, p).await.unwrap();
        assert!(got.verbose_logs);
        assert_eq!(got.max_gui_sessions, 2);
        let text = std::fs::read_to_string(t.path().join("config.toml")).unwrap();
        assert!(text.contains("schema = 1"), "{text}");
        assert!(text.contains("verbose_logs = true"), "{text}");
        // A fresh core over the same root reads it back.
        let s2 = services(t.path());
        assert_eq!(settings_get(&s2).await.unwrap(), got);
        // An out-of-range value is refused and changes nothing.
        let bad = SettingsPatch {
            max_gui_sessions: Some(0),
            ..SettingsPatch::default()
        };
        let e = settings_set(&s, bad).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
        assert_eq!(settings_get(&s).await.unwrap(), got);
    }

    /// D11: ProtonDB's live endpoint is on by default on the production root only; a stored value
    /// wins on any root.
    #[tokio::test]
    async fn protondb_online_follows_the_root_kind_until_set() {
        let t = tempfile::tempdir().unwrap();
        let custom = services(t.path());
        assert!(!settings_get(&custom).await.unwrap().protondb_online);
        let mut production = services(t.path());
        production.root.kind = DataKind::Production;
        assert!(settings_get(&production).await.unwrap().protondb_online);
        let on = settings_set(
            &custom,
            SettingsPatch {
                protondb_online: Some(true),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(on.protondb_online);
        let text = std::fs::read_to_string(t.path().join("config.toml")).unwrap();
        assert!(text.contains("protondb_online = true"), "{text}");
        assert!(
            settings_get(&services(t.path()))
                .await
                .unwrap()
                .protondb_online
        );
    }

    #[tokio::test]
    async fn settings_keep_unknown_tables_and_refuse_a_newer_schema() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        std::fs::write(
            t.path().join("config.toml"),
            "schema = 1\n[settings]\nspeculative_warm = false\n[games.overrides]\nx = 1\n",
        )
        .unwrap();
        assert!(!settings_get(&s).await.unwrap().speculative_warm);
        settings_set(
            &s,
            SettingsPatch {
                check_for_updates: Some(false),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        let text = std::fs::read_to_string(t.path().join("config.toml")).unwrap();
        assert!(text.contains("[games.overrides]"), "{text}");
        assert!(text.contains("speculative_warm = false"), "{text}");
        assert!(text.contains("check_for_updates = false"), "{text}");
        std::fs::write(t.path().join("config.toml"), "schema = 9\n").unwrap();
        let e = settings_get(&s).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Unsupported);
    }

    #[tokio::test]
    async fn the_experimental_setting_is_the_stores_toggle() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        let on = settings_set(
            &s,
            SettingsPatch {
                experimental_renderers: Some(true),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert!(on.experimental_renderers);
        let store = super::super::artifacts::open_store(&s).await.unwrap();
        assert!(store.experimental().unwrap());
        super::super::artifacts::experimental_set(&s, false)
            .await
            .unwrap();
        assert!(!settings_get(&s).await.unwrap().experimental_renderers);
    }

    /// The store's toggle goes first: when it is refused, `config.toml` is not written either.
    #[tokio::test]
    async fn a_refused_store_toggle_leaves_the_config_file_alone() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        // A directory where the store's database belongs: the store cannot open.
        std::fs::create_dir_all(t.path().join("state.sqlite")).unwrap();
        let e = settings_set(
            &s,
            SettingsPatch {
                experimental_renderers: Some(true),
                verbose_logs: Some(true),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap_err();
        assert_ne!(e.kind, wtm_model::ErrorKind::InvalidInput, "{e:?}");
        assert!(!t.path().join("config.toml").exists());
        assert!(!settings_get(&s).await.unwrap().verbose_logs);
    }

    #[tokio::test]
    async fn reveal_knows_only_its_own_locations() {
        let t = tempfile::tempdir().unwrap();
        let s = services(t.path());
        assert_eq!(
            reveal_target(&s, &PathRef("logs".into())).await.unwrap(),
            t.path().join("logs")
        );
        for bad in ["/etc/passwd", "prefix:x", "../logs", "game-install:missing"] {
            let e = reveal_target(&s, &PathRef(bad.into())).await.unwrap_err();
            assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{bad}");
        }
        // A location that does not exist yet is not opened.
        let e = reveal(&s, PathRef("logs".into())).await.unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn startup_on_an_empty_root_creates_nothing_and_runs_once() {
        let t = tempfile::tempdir().unwrap();
        let s = services(&t.path().join("data"));
        let r = startup(&s).await;
        assert_eq!(r, StartupReport::default());
        assert!(!t.path().join("data").exists());
        assert_eq!(startup(&s).await, r);
    }

    /// Row 38 of the M3 sitting: the product snapshot had no Steam status, so the UI reduced
    /// `SignedIn` onto nothing and the sign-in card stayed "Waiting". The snapshot carries the
    /// local status, signed out on a fresh root and the account once one is recorded.
    #[tokio::test]
    async fn the_snapshot_carries_the_steam_status_the_events_reduce_onto() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let s = services(&data);
        let ui: Arc<dyn EventSink> = Arc::new(|_e: wtm_model::CoreEvent| {});
        let snap = subscribe(&s, ui.clone()).await.unwrap();
        let steam = snap.steam.expect("a fresh root reports its Steam state");
        assert!(!steam.signed_in);
        assert_eq!(steam.persona, None);
        assert!(
            !data.join("steam").exists(),
            "reading the status creates nothing"
        );
        // What a QR sign-in records (no token: that is in the Keychain).
        wtm_steam::auth::AccountRecord::new(
            wtm_testkit::contract::harnesses::test_account(0).steam_id,
            Some("Player".into()),
            1,
        )
        .write(&data.join("steam").join("account.json"))
        .unwrap();
        let steam = subscribe(&s, ui).await.unwrap().steam.unwrap();
        assert!(steam.signed_in);
        assert_eq!(steam.persona.as_deref(), Some("Player"));
    }

    /// A Steam client host that counts how often its state is read.
    struct CountingHost(std::sync::atomic::AtomicU32);

    #[wtm_model::async_trait]
    impl wtm_model::SteamClientHost for CountingHost {
        async fn state(&self) -> wtm_model::SteamClientState {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            wtm_model::SteamClientState::Stopped
        }

        async fn ensure_ready(
            &self,
            _show_login: bool,
            _cx: &wtm_model::JobCx,
        ) -> Result<(), CoreError> {
            Ok(())
        }
    }

    /// Review of fix/m3-ui-events: the CLI's printers reduce nothing, so their `listen` registers
    /// the sink (the start-up work included) but reads no Steam status. With a Steam prefix that
    /// read builds the client host's view, which every CLI command paid while the printers
    /// subscribed. The app's `subscribe` still reads it, once.
    #[tokio::test]
    async fn listen_registers_the_sink_without_reading_the_steam_status() {
        use crate::api::CoreApi;
        let t = tempfile::tempdir().unwrap();
        let host = Arc::new(CountingHost(std::sync::atomic::AtomicU32::new(0)));
        let core = crate::Core::new(
            crate::CoreConfig::at(t.path())
                .with_seams(Seams::new().with_steam_client(host.clone())),
        );
        let reads = || host.0.load(std::sync::atomic::Ordering::SeqCst);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        core.listen(Arc::new(move |e: wtm_model::CoreEvent| {
            sink.lock().unwrap().push(e);
        }))
        .await
        .unwrap();
        assert_eq!(reads(), 0, "no Steam status for a printer");
        // The printer's sink and the sessions hook (M4 contracts C9).
        assert_eq!(core.bus().subscriber_count(), 2);
        core.bus().emit(wtm_model::CoreEvent::Steam(
            wtm_model::SteamEvent::NeedsReauth,
        ));
        assert_eq!(seen.lock().unwrap().len(), 1, "the sink hears the bus");
        let snap = core
            .subscribe(Arc::new(|_e: wtm_model::CoreEvent| {}))
            .await
            .unwrap();
        assert_eq!(reads(), 1);
        assert_eq!(
            snap.steam.map(|x| x.client_state),
            Some(wtm_model::SteamClientState::Stopped)
        );
        assert_eq!(
            core.bus().subscriber_count(),
            2,
            "the app's sink replaced the printer's; the sessions hook stays"
        );
    }
}
