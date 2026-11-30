//! Steam: sign-in, library, installs, verify, adopt, scans and the Windows client (ARCHITECTURE
//! §12, §16.2 `/steam`). Never carries a token or an account name (hard rules 1 and 9).
//!
//! Owner: WP-1.8a (Team Steam A). Declared by WP-0.3; changing a DTO is a contract change.

use serde::{Deserialize, Serialize};
use wtm_model::{Bytes, DownloaderKind, Millis, Platform, PrefixId, SteamClientState};

/// What the user does after a sign-out to remove this Mac from their account on Steam's side
/// (wintomac cannot; §12.2 step 13). The CLI prints it on stderr after `steam signout`.
pub const STEAM_REVOKE_HINT: &str = wtm_steam::auth::signout::REVOKE_HINT;

/// One of PICS's `config/launch` entries (`GameDetail.launch_variants`, M4 contracts D3; WP-4.6
/// fills it): the Launch options tab picks one (`UserOverridesDto.launch_variant`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LaunchVariantView {
    /// PICS's index of the entry.
    pub index: u32,
    pub description: String,
    /// The entry's program, relative to the install folder.
    pub exe: String,
    /// Its arguments, as one line.
    pub args: String,
}

/// The QR code to scan, rendered as SVG in Rust (`steam_signin_begin`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct QrChallengeDto {
    pub svg: String,
    pub expires_in_s: u32,
}

/// `/steam` and `steam status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SteamStatus {
    pub signed_in: bool,
    /// The public display name.
    pub persona: Option<String>,
    pub client_state: SteamClientState,
    pub downloader: DownloaderKind,
    /// The Keychain service holding the refresh token (the name only; `….steam.dev-<sha8>` for
    /// non-production roots).
    pub keychain_service: String,
    pub library_folders: u32,
    /// Every app in the local library index.
    pub apps: Vec<SteamAppState>,
}

/// One app's install state (`app_<id>=`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SteamAppState {
    pub appid: u32,
    pub state: AppInstallState,
    /// The library folder (`steam/libraries.toml` id) that holds the title's only copy while its
    /// disk is not connected; the state is then `absent` (decision 28, `away_<appid>=`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub away: Option<String>,
    /// The connected library folders holding a copy that does not play (decision 28: the copy
    /// installed last plays; `extra_<appid>=`, the ids comma-separated on one line).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub extra: Vec<String>,
}

/// Installed, not installed, or being updated (§16.5 `app_<id>=installed|absent|updating`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum AppInstallState {
    Installed,
    Absent,
    Updating,
}

impl AppInstallState {
    pub fn key(self) -> &'static str {
        match self {
            AppInstallState::Installed => "installed",
            AppInstallState::Absent => "absent",
            AppInstallState::Updating => "updating",
        }
    }
}

/// `steam_install` options (IPC input; `DepotRequest`'s `dlc`, `language`, `branch`, §4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct InstallOptions {
    /// `None` = `steam.toml` `downloader.default`.
    #[serde(default)]
    pub downloader: Option<DownloaderKind>,
    /// `None` = an installed title keeps its recorded selection, a new one takes every owned DLC.
    #[serde(default)]
    pub dlc: Option<DlcSelection>,
    /// `None` = an installed title keeps its recorded language, a new one follows the locale.
    #[serde(default)]
    pub language: Option<String>,
    /// `None` = an installed title stays on its recorded branch, a new one is public.
    #[serde(default)]
    pub branch: Option<String>,
    /// The library folder to install into (`LibraryFolderView.id`; M4 contracts D6, WP-4.6).
    /// `None` = an installed title stays where it is, a new one goes to the default folder.
    #[serde(default)]
    pub library: Option<String>,
}

/// Which DLC depots to install (`--dlc all|none|<ids>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum DlcSelection {
    /// Every owned DLC (the default).
    #[default]
    All,
    None,
    Only {
        ids: Vec<u32>,
    },
}

/// `steam library [--filter …]`. CLI only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamLibraryQuery {
    pub filter: Option<SteamFilter>,
    /// Also compare the cached list with the Windows client's and with the CM's answer now
    /// (`--compare-client`).
    pub compare_client: bool,
}

/// `steam library --filter` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SteamFilter {
    Installed,
    LinuxOnly,
    NeedsLauncher,
    NeedsSteamClient,
    MacNative,
}

impl SteamFilter {
    pub const ALL: [SteamFilter; 5] = [
        SteamFilter::Installed,
        SteamFilter::LinuxOnly,
        SteamFilter::NeedsLauncher,
        SteamFilter::NeedsSteamClient,
        SteamFilter::MacNative,
    ];

    pub fn key(self) -> &'static str {
        match self {
            SteamFilter::Installed => "installed",
            SteamFilter::LinuxOnly => "linux-only",
            SteamFilter::NeedsLauncher => "needs-launcher",
            SteamFilter::NeedsSteamClient => "needs-steam-client",
            SteamFilter::MacNative => "mac-native",
        }
    }
}

/// The owned library (`steam library`). CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamLibraryView {
    pub apps: Vec<OwnedAppView>,
    /// With [`SteamLibraryQuery::compare_client`].
    pub compare: Option<SteamListComparison>,
}

/// One title a list has and another has not. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedApp {
    pub appid: u32,
    pub title: String,
    /// The client's `common/type`, when it has one.
    pub kind: Option<String>,
}

/// `steam library --compare-client`: our owned list against the two other lists that need no Web
/// API key (`wtm_steam::library::compare`). CLI only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamListComparison {
    /// Games in our cached list.
    pub ours: u32,
    /// Games in the CM's answer now, to the product's own request (the free sub and unvetted apps
    /// included); `None` when it could not be asked (not signed in, or the CM refused).
    pub wide: Option<u32>,
    /// Games the Windows client has cached; `None` when it has no cache.
    pub client: Option<u32>,
    pub only_wide: Vec<ComparedApp>,
    pub only_client: Vec<ComparedApp>,
    pub only_ours: Vec<ComparedApp>,
    /// What else the client has cached: `common/type` (empty when it has none) and how many.
    pub client_kinds: Vec<(String, u32)>,
}

/// One owned app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedAppView {
    pub appid: u32,
    pub title: String,
    pub state: AppInstallState,
    pub platforms: Vec<Platform>,
    /// The build wintomac plays (`app[i].class=`, M4 contracts D6/E5): `macos` (handed to Valve's
    /// Steam), `windows` (Wine) or `linux` (handed to steamac). `None` while no platform is known
    /// (before PICS enrichment).
    pub class: Option<Platform>,
    /// The `catalog/launchers.toml` id of the launcher it needs (`app[i].launcher=`), from the
    /// scan.
    pub launcher: Option<String>,
}

/// `steam qr-probe`: begins a QR session and reads the challenge without anyone scanning it.
/// CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrProbe {
    pub challenge_url_host: String,
    pub expires_in_s: u32,
}

/// `steam client <action>`. CLI only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SteamClientAction {
    Provision,
    Start,
    Show,
    Stop,
    Status,
    Repair,
    Rebuild,
}

impl SteamClientAction {
    pub fn key(self) -> &'static str {
        match self {
            SteamClientAction::Provision => "provision",
            SteamClientAction::Start => "start",
            SteamClientAction::Show => "show",
            SteamClientAction::Stop => "stop",
            SteamClientAction::Status => "status",
            SteamClientAction::Repair => "repair",
            SteamClientAction::Rebuild => "rebuild",
        }
    }
}

/// `steam client …` flags. CLI only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamClientOptions {
    pub timeout_s: Option<u32>,
    /// Pin this client build instead of the catalog's (`--pin`, §23).
    pub pin: Option<u32>,
    /// Use a throwaway Steam prefix (never the user's).
    pub scratch: bool,
    /// Show Valve's window (`start --show`, for the one login the user does themselves).
    pub show: bool,
}

/// The client's state after a `steam client` action. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamClientView {
    pub client_state: SteamClientState,
    pub prefix: Option<PrefixId>,
    pub build: Option<u32>,
    pub scratch: bool,
    pub elapsed: Option<Millis>,
}

/// `steam library --refresh`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamLibraryResult {
    pub count: u32,
}

/// What an install did about a Windows client that was running. The client does not see an acf
/// written while it runs for at least 137 s, and sees it after a restart [M M2 sitting
/// 2026-11-04].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientRestart {
    /// Nothing to do: no client ran, or the title does not use it.
    None,
    /// The idle client was restarted, so it lists the title.
    Restarted,
    /// The client could not be restarted (a game runs in it, or Valve's login window is up): it
    /// does not list the title until it restarts ([`STEAM_CLIENT_RESTART_HINT`]).
    Needed,
}

impl ClientRestart {
    pub fn key(self) -> &'static str {
        match self {
            ClientRestart::None => "none",
            ClientRestart::Restarted => "restarted",
            ClientRestart::Needed => "needed",
        }
    }
}

/// What `client_restart=needed` means, for the CLI (printed after `steam install`).
pub const STEAM_CLIENT_RESTART_HINT: &str = "The Windows Steam client is running, so it will not \
     show this game as installed until it restarts. When nothing is running in it, quit it with \
     `jmac steam client stop`; the next launch starts it again.";

/// The same for the app's notice (WP-4.5.2: no CLI command in what the app shows).
pub const STEAM_CLIENT_RESTART_NOTICE: &str = "The Windows Steam client is running, so it will \
     not show this game as installed until it restarts. When nothing is running in it, stop it on \
     the Steam page; the next launch starts it again.";

/// `steam install`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamInstallResult {
    pub appid: u32,
    pub state: AppInstallState,
    pub downloader: DownloaderKind,
    pub downloaded: Bytes,
    pub elapsed: Millis,
    pub client_restart: ClientRestart,
    /// The library folder it is installed in (`library=`, M4 contracts D6/E4; a
    /// `LibraryFolderView.id`).
    pub library: String,
}

/// `steam uninstall`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamUninstallResult {
    pub appid: u32,
    pub deleted_files: bool,
    /// The library folder whose copy plays now, when another copy remained (decision 28): the
    /// title stays installed from there (`app_<id>=installed`, `library=`). `None` when no copy
    /// remains.
    pub library: Option<String>,
}

/// `steam verify`: chunks re-hashed against the depot manifest. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamVerifyResult {
    pub appid: u32,
    pub bad_chunks: u32,
    pub refetched: Bytes,
}

/// `steam adopt <dir>`. CLI only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamAdoptResult {
    pub library_folder: String,
    pub apps: Vec<u32>,
}
