//! The full clap tree of ARCHITECTURE §16.5: every subcommand and flag, including the ones later
//! milestones implement (`--scratch`, `--pin`, `--filter`, `install-from`, `bench compare`,
//! `verify`, `adopt`, `storage`, `library-folder`, `update`, `uninstall`), plus the few that
//! MILESTONES' acceptance commands use beyond §16.5 (`game warm`, `steam signin --timeout`,
//! `steam client start --show`, `steam signout --delete-client-prefix`).
//!
//! M4 Wave 0 (contracts E1–E12) pre-declares M4's commands and flags: `game reset-learned`,
//! `game install-from --title/--interactive`, `canary --game`, `controllers list|test|raw-hid`,
//! `steam install --library`, `steam open`, `recipe share|hint`.
//!
//! Owner: Core (WP-0.3). This root is pre-declared in M0: no work package edits it. Adding or
//! renaming a flag is a contract change (`docs/design/contract-changes.md`); each domain fills in
//! its handler in `src/cmd/<domain>.rs`. Output keys: `docs/design/interfaces/cli.md`.

use clap::{Args, Parser, Subcommand, ValueEnum};
use wintomac_core::api::{DlcSelection, SteamClientAction, SteamFilter};
use wintomac_core::model::{
    ArtifactId, DownloaderKind, ExportMode, GameId, PrefixId, Rating, RendererId, SessionId,
};

/// The values `--json` and exit codes follow (§16.5 "Output contract").
const AFTER_HELP: &str = "\
Output: stable key=value lines on stdout (one JSON object with --json); logs on stderr.
Exit codes: 0 ok, 1 failure, 2 usage, 3 not implemented, 4 needs user action.";

// The command is `jmac` in help, usage and `--version` whatever name started it (`bin_name`): the
// dev cargo binary `target/debug/wintomac`, `$DATA/bin/jmac` or the app's binary with `--cli`
// (WP-4.5.10). A plain comment: the doc comment below is the help's `about`.
/// jmac: Windows games on Apple Silicon, in managed Wine prefixes.
#[derive(Debug, Parser)]
#[command(
    name = "jmac",
    bin_name = "jmac",
    version,
    after_help = AFTER_HELP,
    arg_required_else_help = true,
    propagate_version = true
)]
pub struct Cli {
    /// Print one JSON object (same keys as the key=value lines) instead of key=value lines.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check the system, the data root and leaked Wine processes.
    Doctor(DoctorArgs),
    /// Runtimes, renderers, components and test games.
    #[command(subcommand)]
    Artifacts(ArtifactsCmd),
    /// Install the game engine: the onboarding set, the template and its canaries.
    Onboard,
    /// Prefix templates (one per runtime).
    #[command(subcommand)]
    Template(TemplateCmd),
    /// Wine prefixes and their snapshots.
    #[command(subcommand)]
    Prefix(PrefixCmd),
    /// The game library.
    #[command(subcommand)]
    Game(GameCmd),
    /// Show the launch plan for a game or a program, with each value's layer.
    Plan(PlanArgs),
    /// Run a game or a Windows program and report how it ended.
    Run(RunArgs),
    /// List sessions, or stop one.
    Sessions(SessionsArgs),
    /// Run graphics canaries against the expectations.
    Canary(CanaryArgs),
    /// Game controllers: what macOS and Wine see, a live input test, raw HID.
    #[command(subcommand)]
    Controllers(ControllersCmd),
    /// Steam: sign-in, library, installs and the Windows client.
    #[command(subcommand)]
    Steam(SteamCmd),
    /// Disk usage and purging.
    #[command(subcommand)]
    Storage(StorageCmd),
    /// Steam library folders.
    #[command(subcommand)]
    LibraryFolder(LibraryFolderCmd),
    /// Check for a newer jmac.
    #[command(subcommand)]
    Update(UpdateCmd),
    /// Remove jmac's data, shims and Keychain item.
    Uninstall(UninstallArgs),
    /// Import D3DMetal from your own GPTK download.
    #[command(subcommand)]
    D3dmetal(D3dMetalCmd),
    /// Per-game recipes.
    #[command(subcommand)]
    Recipe(RecipeCmd),
    /// Export a game as its own .app.
    Export(ExportArgs),
    /// Internal: prepare a linked export's launch (used by exported apps).
    ExportPrepare(ExportPrepareArgs),
    /// Benchmarks.
    #[command(subcommand)]
    Bench(BenchCmd),
    /// Re-plan from a recorded plan.json and compare.
    Replay(ReplayArgs),
    /// Diagnostics bundles.
    #[command(subcommand)]
    Diag(DiagCmd),
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// List leaked Wine processes; any leak fails (exit 1).
    #[arg(long)]
    pub leaks: bool,
    /// End leaked Wine processes, then report as --leaks does (refused while another process
    /// holds the dev Wine lock).
    #[arg(long)]
    pub kill_leaks: bool,
    /// Rebuild the index (state.sqlite) from the files on disk.
    #[arg(long)]
    pub reindex: bool,
}

#[derive(Debug, Subcommand)]
pub enum ArtifactsCmd {
    /// List artifacts and their state.
    List,
    /// Install an artifact from its pinned upstream URL (sha256-verified).
    Install {
        id: ArtifactId,
        /// Download again even if the archive is kept.
        #[arg(long)]
        refetch: bool,
    },
    /// Adopt archives already downloaded into <dir>, matched by sha256.
    ImportLocal { dir: String },
    /// Re-hash installed trees.
    Verify(ArtifactsVerifyArgs),
    /// Remove an artifact (refused while referenced).
    Uninstall {
        id: ArtifactId,
        /// Show what would be removed and what references it.
        #[arg(long)]
        preview: bool,
    },
}

#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct ArtifactsVerifyArgs {
    pub id: Option<ArtifactId>,
    /// Verify every installed artifact.
    #[arg(long)]
    pub all: bool,
}

#[derive(Debug, Subcommand)]
pub enum TemplateCmd {
    /// Build (or reuse) the template for a runtime and validate it with canaries.
    Build {
        runtime: ArtifactId,
        /// Rebuild even if a ready template exists.
        #[arg(long)]
        rebuild: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PrefixCmd {
    /// Clone a game's prefix (or a scratch prefix) from the template.
    Create(PrefixCreateArgs),
    /// List prefixes.
    List,
    /// Snapshot a prefix (<id>: a prefix id or a game id).
    Snapshot { id: String },
    /// List a prefix's snapshots.
    Snapshots { id: String },
    /// Restore a snapshot.
    Rollback { id: String, snap: String },
    /// Re-clone a prefix from the template.
    Reset {
        id: String,
        /// Carry the saves over.
        #[arg(long)]
        keep_saves: bool,
    },
    /// Delete a game or scratch prefix.
    Delete {
        id: String,
        /// Keep the saves (moved aside).
        #[arg(long)]
        keep_saves: bool,
    },
}

#[derive(Debug, Args)]
pub struct PrefixCreateArgs {
    #[arg(required_unless_present = "scratch", conflicts_with = "scratch")]
    pub game: Option<GameId>,
    /// Create a throwaway prefix s-<name>-<rt8>.
    #[arg(long, value_name = "NAME")]
    pub scratch: Option<String>,
    /// Use this runtime instead of the default.
    #[arg(long, value_name = "ID")]
    pub runtime: Option<ArtifactId>,
}

#[derive(Debug, Subcommand)]
pub enum GameCmd {
    /// Add a Windows program you already have.
    Add {
        exe: String,
        /// The title to show (default: the file name).
        #[arg(long, value_name = "T")]
        title: Option<String>,
    },
    /// Run an installer in a new prefix and add what it installs.
    InstallFrom {
        installer: String,
        /// The title to show (default: what the installer names, else the exe's name).
        #[arg(long, value_name = "T")]
        title: Option<String>,
        /// Show the installer's own windows instead of running it silently.
        #[arg(long)]
        interactive: bool,
    },
    /// List the library.
    List,
    /// Scan an installed game's executables (API, bitness, engine, DRM).
    Scan { id: GameId },
    /// Show every effective setting with its layer.
    Explain { id: GameId },
    /// Remove a game from the library.
    Remove {
        id: GameId,
        /// Also delete its files.
        #[arg(long)]
        delete_files: bool,
    },
    /// Start the game's prefix host now so Play is fast.
    Warm { id: GameId },
    /// Forget what jmac learned about this game's renderers ("Needs attention" included).
    ResetLearned { id: GameId },
}

#[derive(Debug, Args)]
pub struct PlanArgs {
    #[arg(required_unless_present = "exe", conflicts_with = "exe")]
    pub game: Option<GameId>,
    /// Plan a Windows program by path.
    #[arg(long, value_name = "PATH")]
    pub exe: Option<String>,
    /// Put this renderer at the head of the chain.
    #[arg(long, value_name = "ID")]
    pub renderer: Option<RendererId>,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    #[arg(required_unless_present = "exe", conflicts_with = "exe")]
    pub game: Option<GameId>,
    /// Run a Windows program by path (its stdout is echoed after the keys).
    #[arg(long, value_name = "PATH")]
    pub exe: Option<String>,
    /// Run in this prefix.
    #[arg(long, value_name = "ID")]
    pub prefix: Option<PrefixId>,
    /// Start with this renderer.
    #[arg(long, value_name = "ID")]
    pub renderer: Option<RendererId>,
    /// Verbose Wine logs and the HUD.
    #[arg(long)]
    pub diagnostics: bool,
    /// Stop the session after S seconds.
    #[arg(long, value_name = "S")]
    pub timeout: Option<u32>,
    /// Arguments for the program.
    #[arg(last = true)]
    pub args: Vec<String>,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SessionsArgs {
    #[command(subcommand)]
    pub command: Option<SessionsCmd>,
}

#[derive(Debug, Subcommand)]
pub enum SessionsCmd {
    /// Stop a session (the stop ladder; --force goes straight to kill).
    Stop {
        session: SessionId,
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Args)]
pub struct CanaryArgs {
    /// Every case of tests/wine/expectations.toml (default: the validation set).
    #[arg(long)]
    pub matrix: bool,
    #[arg(long, value_name = "ID")]
    pub runtime: Option<ArtifactId>,
    #[arg(long, value_name = "ID")]
    pub renderer: Option<RendererId>,
    /// Include the fullscreen cases (takes the gui lock).
    #[arg(long)]
    pub fullscreen: bool,
    /// Probe one game's renderer (default: the one its plan starts with) in a throwaway clone of
    /// its prefix.
    #[arg(long, value_name = "ID", conflicts_with_all = ["matrix", "runtime", "fullscreen"])]
    pub game: Option<GameId>,
}

#[derive(Debug, Subcommand)]
pub enum ControllersCmd {
    /// The pads macOS sees next to the pads Wine sees.
    List,
    /// Print each button, stick and connection event until the test program ends.
    Test {
        /// Stop the test after S seconds.
        #[arg(long, value_name = "S")]
        seconds: Option<u32>,
    },
    /// Set a pad's raw HID knob (auto: Wine's own choice).
    RawHid {
        pad: String,
        #[arg(value_enum)]
        value: RawHidArg,
    },
}

/// `controllers raw-hid <pad> on|off|auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RawHidArg {
    On,
    Off,
    Auto,
}

impl From<RawHidArg> for Option<bool> {
    fn from(v: RawHidArg) -> Option<bool> {
        match v {
            RawHidArg::On => Some(true),
            RawHidArg::Off => Some(false),
            RawHidArg::Auto => None,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum SteamCmd {
    /// Start a QR sign-in session and print its challenge host (nobody scans it).
    QrProbe,
    /// Sign in by scanning a QR code with the Steam Mobile app.
    Signin {
        /// Give up after S seconds.
        #[arg(long, value_name = "S")]
        timeout: Option<u32>,
    },
    /// Sign out (the Keychain item is deleted).
    Signout {
        /// Also delete the Windows Steam client's prefix.
        #[arg(long)]
        delete_client_prefix: bool,
    },
    /// Sign-in, client and per-app install state.
    Status,
    /// The owned library.
    Library {
        /// Refresh from Steam first.
        #[arg(long)]
        refresh: bool,
        /// Print only the count.
        #[arg(long)]
        count: bool,
        #[arg(long, value_enum)]
        filter: Option<SteamFilterArg>,
        /// Compare the cached list with the Windows client's cache and with what Steam's servers
        /// list now (no Web API key).
        #[arg(long)]
        compare_client: bool,
    },
    /// Download and install a game.
    Install {
        appid: u32,
        #[arg(long, value_enum)]
        downloader: Option<DownloaderArg>,
        /// all | none | <id>[,<id>…]
        #[arg(long, value_parser = parse_dlc)]
        dlc: Option<DlcSelectionArg>,
        #[arg(long, value_name = "L")]
        language: Option<String>,
        #[arg(long, value_name = "B")]
        branch: Option<String>,
        /// Install into this library folder (`library-folder list`; default: the default folder).
        #[arg(long, value_name = "ID")]
        library: Option<String>,
    },
    /// Uninstall a game.
    Uninstall {
        appid: u32,
        #[arg(long)]
        delete_files: bool,
        /// Remove only the extra copy in this library folder (`library-folder list`), not the
        /// copy that plays.
        #[arg(long, value_name = "ID")]
        library: Option<String>,
    },
    /// Re-hash a game's files against its depot manifests; re-fetch bad chunks.
    Verify { appid: u32 },
    /// Adopt an existing Steam library folder (no download).
    Adopt { dir: String },
    /// Open a Mac-native or Linux-only title in the Mac app that plays it (Steam or steamac).
    Open { appid: u32 },
    /// Scan a game (DRM, redistributables, API).
    Scan {
        appid: u32,
        /// Read only the depot manifests (nothing installed).
        #[arg(long)]
        manifest_only: bool,
    },
    /// The Windows Steam client.
    Client(SteamClientArgs),
}

#[derive(Debug, Args)]
pub struct SteamClientArgs {
    #[arg(value_enum)]
    pub action: ClientActionArg,
    #[arg(long, value_name = "S")]
    pub timeout: Option<u32>,
    /// Pin this client build.
    #[arg(long, value_name = "BUILD")]
    pub pin: Option<u32>,
    /// Use a throwaway Steam prefix.
    #[arg(long)]
    pub scratch: bool,
    /// Show Valve's window (start).
    #[arg(long)]
    pub show: bool,
}

/// `steam client <action>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ClientActionArg {
    Provision,
    Start,
    Show,
    Stop,
    Status,
    Repair,
    Rebuild,
}

impl From<ClientActionArg> for SteamClientAction {
    fn from(a: ClientActionArg) -> SteamClientAction {
        match a {
            ClientActionArg::Provision => SteamClientAction::Provision,
            ClientActionArg::Start => SteamClientAction::Start,
            ClientActionArg::Show => SteamClientAction::Show,
            ClientActionArg::Stop => SteamClientAction::Stop,
            ClientActionArg::Status => SteamClientAction::Status,
            ClientActionArg::Repair => SteamClientAction::Repair,
            ClientActionArg::Rebuild => SteamClientAction::Rebuild,
        }
    }
}

/// `steam library --filter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SteamFilterArg {
    Installed,
    LinuxOnly,
    NeedsLauncher,
    NeedsSteamClient,
    MacNative,
}

impl From<SteamFilterArg> for SteamFilter {
    fn from(f: SteamFilterArg) -> SteamFilter {
        match f {
            SteamFilterArg::Installed => SteamFilter::Installed,
            SteamFilterArg::LinuxOnly => SteamFilter::LinuxOnly,
            SteamFilterArg::NeedsLauncher => SteamFilter::NeedsLauncher,
            SteamFilterArg::NeedsSteamClient => SteamFilter::NeedsSteamClient,
            SteamFilterArg::MacNative => SteamFilter::MacNative,
        }
    }
}

/// `steam install --downloader`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DownloaderArg {
    Steamroom,
    Depotdownloader,
    Client,
}

impl From<DownloaderArg> for DownloaderKind {
    fn from(d: DownloaderArg) -> DownloaderKind {
        match d {
            DownloaderArg::Steamroom => DownloaderKind::Steamroom,
            DownloaderArg::Depotdownloader => DownloaderKind::DepotDownloader,
            DownloaderArg::Client => DownloaderKind::Client,
        }
    }
}

/// `--dlc all|none|<ids>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DlcSelectionArg(pub DlcSelection);

fn parse_dlc(s: &str) -> Result<DlcSelectionArg, String> {
    match s {
        "all" => Ok(DlcSelectionArg(DlcSelection::All)),
        "none" => Ok(DlcSelectionArg(DlcSelection::None)),
        ids => ids
            .split(',')
            .map(|i| i.trim().parse::<u32>())
            .collect::<Result<Vec<_>, _>>()
            .map(|ids| DlcSelectionArg(DlcSelection::Only { ids }))
            .map_err(|_| format!("expected all, none or comma-separated appids, got {s:?}")),
    }
}

#[derive(Debug, Subcommand)]
pub enum StorageCmd {
    /// Sizes per game and per category, and free space.
    Report,
    /// Free space.
    Purge {
        #[arg(value_enum, required = true, num_args = 1..)]
        targets: Vec<PurgeArg>,
    },
}

/// `storage purge` categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum PurgeArg {
    Archives,
    Snapshots,
    Caches,
    Logs,
}

#[derive(Debug, Subcommand)]
pub enum LibraryFolderCmd {
    /// Add a Steam library folder (any mounted volume).
    Add {
        dir: String,
    },
    List,
    Remove {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum UpdateCmd {
    /// Check for a newer release (never downloads it).
    Check,
}

#[derive(Debug, Args)]
pub struct UninstallArgs {
    /// Keep game files.
    #[arg(long)]
    pub keep_games: bool,
    /// Keep exported apps.
    #[arg(long)]
    pub keep_exports: bool,
    /// Do it (without --yes only the preview is printed, exit 4).
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Subcommand)]
pub enum D3dMetalCmd {
    /// Import from the GPTK .dmg you downloaded from Apple (never downloaded for you).
    Import { dmg: String },
    /// Whether D3DMetal is imported.
    Status,
}

#[derive(Debug, Subcommand)]
pub enum RecipeCmd {
    /// Check recipe files (default: the bundled recipes).
    Lint { path: Option<String> },
    /// Which recipe layers apply to a game.
    Explain { id: GameId },
    /// Print the recipe snippet that shares a run you rated.
    Share {
        game: GameId,
        #[arg(long, value_enum, value_name = "R")]
        rating: RatingArg,
    },
    /// ProtonDB and anti-cheat hints for a Steam title (fetched only with ProtonDB online on).
    Hint { appid: u32 },
}

/// `recipe share --rating`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RatingArg {
    Platinum,
    Gold,
    Silver,
    Bronze,
    Borked,
}

impl From<RatingArg> for Rating {
    fn from(r: RatingArg) -> Rating {
        match r {
            RatingArg::Platinum => Rating::Platinum,
            RatingArg::Gold => Rating::Gold,
            RatingArg::Silver => Rating::Silver,
            RatingArg::Bronze => Rating::Bronze,
            RatingArg::Borked => Rating::Borked,
        }
    }
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    pub game: GameId,
    #[arg(long, value_enum)]
    pub mode: ModeArg,
    /// Destination folder (default ~/Applications/jmac Games).
    #[arg(long, value_name = "DIR")]
    pub dest: Option<String>,
    /// Standalone only: leave the game files out.
    #[arg(long)]
    pub no_game_files: bool,
}

/// `export --mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    Standalone,
    Linked,
}

impl From<ModeArg> for ExportMode {
    fn from(m: ModeArg) -> ExportMode {
        match m {
            ModeArg::Standalone => ExportMode::Standalone,
            ModeArg::Linked => ExportMode::Linked,
        }
    }
}

#[derive(Debug, Args)]
pub struct ExportPrepareArgs {
    #[arg(long, value_name = "ID")]
    pub game: GameId,
    /// Where to write the launch spec.
    #[arg(long, value_name = "PATH")]
    pub emit: String,
}

#[derive(Debug, Subcommand)]
pub enum BenchCmd {
    /// Benchmark a game or a suite (1 warm-up + N runs).
    Run(BenchRunArgs),
    /// Compare the last results with a baseline.
    Compare { baseline: String },
}

#[derive(Debug, Args)]
pub struct BenchRunArgs {
    #[arg(required_unless_present = "suite", conflicts_with = "suite")]
    pub game: Option<GameId>,
    #[arg(long, value_name = "SUITE")]
    pub suite: Option<String>,
    #[arg(long, default_value_t = 3, value_name = "N")]
    pub runs: u8,
}

#[derive(Debug, Args)]
pub struct ReplayArgs {
    pub plan: String,
}

#[derive(Debug, Subcommand)]
pub enum DiagCmd {
    /// Write a redacted diagnostics zip.
    Bundle {
        #[arg(long, value_name = "ID")]
        game: Option<GameId>,
    },
}
