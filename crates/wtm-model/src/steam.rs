//! Steam contracts: account reference, QR auth, library, downloads and client state
//! (ARCHITECTURE §4 cross-team types, §12).
//!
//! No credential ever appears here except as `Secret<String>`, and none of these types serialise a
//! token (CLAUDE.md hard rules 1 and 9).

use crate::{Bytes, CpuArch, DriveLetter, Millis, PathError, Platform, Secret, SteamId, UnixPath};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// The DOS path every route starts the Windows Steam client as (`wtm-steam`'s client host and
/// `wtm-plan`'s `-applaunch`, ARCHITECTURE §9.6, §12.2): an alias of the install at
/// `C:\Program Files (x86)\Steam`, never the install's own path. Whoever starts it makes the link
/// first (`wtm_steam::health::SteamFiles::ensure_alias`).
///
/// Sikarugir 11.0_1's kernelbase (not winecx-gptk 4.8.1's or wine-devel 11.21's, hence
/// [`LaneCaps::webhelper_in_process_gpu`](crate::LaneCaps)) appends ` --in-process-gpu` to every
/// process started from a path that contains `\Tools\Launcher.exe`, and Steam starts
/// `steamwebhelper.exe` under the root it was itself started from, so this path puts the switch on
/// the webhelper with no file of Valve's or of the runtime changed. Everything started under this
/// root gets the switch, games in a library there too, so the library for games is on `S:`.
///
/// Without the switch Valve's window stays black over a live page, on every CEF flag set tried
/// and on wine-devel 11.21 as well [M M2 sitting 2026-11-04]. The likely mechanism: Chromium's
/// compositor runs in the GPU process and its GDI blits into the browser process's window are
/// lost, because Wine's window surfaces are per-process [I].
pub const STEAM_EXE_DOS: &str = "C:\\Tools\\Launcher.exe\\steam.exe";

/// The switch [`STEAM_EXE_DOS`] exists for: `run_client` checks it on the live webhelper.
pub const WEBHELPER_IN_PROCESS_GPU: &str = "--in-process-gpu";

/// The folder a library letter holds for the client. Asked for `S:\` itself, Valve's Add Drive
/// registered `S:\SteamLibrary` and made that folder [M M2 sitting 2026-11-04], so a library's
/// `steamapps` is there and never on the letter's root.
pub const STEAM_LIBRARY_DIR: &str = "SteamLibrary";

/// The library as the client names it in `libraryfolders.vdf` (`s:` → `$DATA/steam/library`).
pub const STEAM_LIBRARY_DOS: &str = "S:\\SteamLibrary";

/// The client's root as it names it for library 0: under the alias, so a game must never be
/// installed here (see [`STEAM_EXE_DOS`]).
pub const STEAM_ROOT_DOS: &str = "C:\\Tools\\Launcher.exe";

/// `steamapps` on a library letter whose target is `letter_root`: the one place that says where
/// the acf files and `common/` of a library live, for everything that reads or writes them.
pub fn steamapps_on(letter_root: &Path) -> PathBuf {
    letter_root.join(STEAM_LIBRARY_DIR).join("steamapps")
}

/// `$DATA/steam/library`: what the Steam prefix maps as `s:`.
pub fn default_library_root(data: &Path) -> PathBuf {
    data.join("steam").join("library")
}

/// [`steamapps_on`] for the default library of the data root `data`.
pub fn default_steamapps(data: &Path) -> PathBuf {
    steamapps_on(&default_library_root(data))
}

/// The install folder of `installdir` in the default library, by DOS path in the Steam prefix
/// ([`steam_install_dos_on`] for `s:` and [`STEAM_LIBRARY_DIR`]).
pub fn steam_install_dos(installdir: &str) -> String {
    steam_install_dos_on(DriveLetter::S, STEAM_LIBRARY_DIR, installdir)
}

/// The install folder of `installdir` in the library folder the client registered as
/// `<letter>:\<subdir>` ([`LibraryFolder::letter`], [`LibraryFolder::subdir`]).
pub fn steam_install_dos_on(letter: DriveLetter, subdir: &str, installdir: &str) -> String {
    format!(
        "{}:\\{subdir}\\steamapps\\common\\{installdir}",
        letter.as_char().to_ascii_uppercase()
    )
}

/// One Steam library folder, as `steam/libraries.toml` lists it (M4 contracts A9; WP-4.10 owns
/// the file). The Steam prefix maps `letter` to `root`, and the client registers
/// `<letter>:\<subdir>`, so the folder's `steamapps` is `<root>/<subdir>/steamapps`
/// ([`steamapps_of`]). Persisted (snake_case); the UI sees `LibraryFolderView`, never this.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryFolder {
    /// Stable id, [`LibraryFolder::DEFAULT_ID`] for the default folder.
    pub id: String,
    /// What `letter` maps to: `$DATA/steam/library` for the default folder, the chosen directory
    /// for an added one, the adopted folder's parent for an adopted one.
    pub root: UnixPath,
    /// The folder under `root` the client registers: [`STEAM_LIBRARY_DIR`], or an adopted
    /// folder's own name. One path component.
    pub subdir: String,
    pub letter: DriveLetter,
    /// What wintomac wrote into the folder to recognise it when its volume comes back (WP-4.10
    /// defines it). Empty for the default folder, which lives on the data root.
    pub marker: String,
    /// When the folder was added, UTC RFC 3339.
    pub added_at: String,
}

impl LibraryFolder {
    /// The id of the default folder (`s:` → `$DATA/steam/library`).
    pub const DEFAULT_ID: &'static str = "default";

    /// `added_at` of the default folder, which exists from the first run (its real date is not
    /// recorded).
    pub const DEFAULT_ADDED_AT: &'static str = "1970-01-01T00:00:00Z";

    /// The default folder of the data root `data`: `s:` → `$DATA/steam/library`, registered as
    /// `S:\SteamLibrary` (today's only folder).
    pub fn default_of(data: &Path) -> Result<LibraryFolder, PathError> {
        Ok(LibraryFolder {
            id: Self::DEFAULT_ID.to_owned(),
            root: UnixPath::new(default_library_root(data))?,
            subdir: STEAM_LIBRARY_DIR.to_owned(),
            letter: DriveLetter::S,
            marker: String::new(),
            added_at: Self::DEFAULT_ADDED_AT.to_owned(),
        })
    }

    pub fn is_default(&self) -> bool {
        self.id == Self::DEFAULT_ID
    }

    /// The folder's install folder of `installdir` by DOS path ([`steam_install_dos_on`]).
    pub fn install_dos(&self, installdir: &str) -> String {
        steam_install_dos_on(self.letter, &self.subdir, installdir)
    }
}

/// `<root>/<subdir>/steamapps` of `folder`: where its acf files and `common/` live. Fails when
/// `subdir` is not one plain path component, so a hand-edited `libraries.toml` can never point
/// outside `root`.
pub fn steamapps_of(folder: &LibraryFolder) -> Result<UnixPath, PathError> {
    folder.root.child(&folder.subdir)?.child("steamapps")
}

/// The signed-in Steam account (v1: one account).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamAccountRef {
    pub steam_id: SteamId,
}

impl SteamAccountRef {
    /// The account's `<acct8>` ([`SteamId::acct8`]).
    pub fn acct8(&self) -> String {
        self.steam_id.acct8()
    }
}

/// A QR sign-in challenge (`BeginAuthSessionViaQR`, `platform_type=1`, §12.2 step 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrChallenge {
    /// Rendered as an SVG QR code; rotates on `new_challenge_url`.
    pub challenge_url: String,
    /// A u64 in Steam's API, kept as a string.
    pub client_id: String,
    /// Identifies the session when polling; treated as a secret.
    pub request_id: Secret<String>,
    /// How often to poll.
    pub interval: Millis,
}

/// One `PollAuthSessionStatus` answer.
#[derive(Clone, PartialEq, Eq)]
pub enum AuthPoll {
    Pending,
    /// Re-render the QR code.
    NewChallenge {
        challenge_url: String,
    },
    /// Store `refresh_token` in the Keychain and drop it from memory; never log it.
    Approved {
        account: SteamAccountRef,
        refresh_token: Secret<String>,
    },
    /// Denied on the phone, or expired.
    Failed {
        reason: String,
    },
}

impl fmt::Debug for AuthPoll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthPoll::Pending => f.write_str("Pending"),
            AuthPoll::NewChallenge { .. } => f.write_str("NewChallenge"),
            AuthPoll::Approved { account, .. } => f
                .debug_struct("Approved")
                .field("account", account)
                .field("refresh_token", &"<redacted>")
                .finish(),
            AuthPoll::Failed { reason } => {
                f.debug_struct("Failed").field("reason", reason).finish()
            }
        }
    }
}

/// An owned app from `GetOwnedGames` (or the CM fallback, or the installed-only list).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedApp {
    pub appid: u32,
    pub name: String,
    pub playtime_minutes: u32,
    /// Unix seconds (fits a `u32` until 2106).
    pub last_played: Option<u32>,
}

/// Which downloader installs a title (`steam.toml` `downloader.default`, CLI `--downloader`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum DownloaderKind {
    /// steamroom-client with our QR token (default; no extra scan).
    Steamroom,
    /// DepotDownloader 3.4.0 (fallback; one extra QR scan, 0700 per-account HOME).
    #[serde(rename = "depotdownloader")]
    DepotDownloader,
    /// The Windows client (`steam://install/<id>`), per-title fallback.
    Client,
}

impl DownloaderKind {
    /// The CLI value of `downloader=` (the `--downloader` spelling).
    pub fn key(self) -> &'static str {
        match self {
            DownloaderKind::Steamroom => "steamroom",
            DownloaderKind::DepotDownloader => "depotdownloader",
            DownloaderKind::Client => "client",
        }
    }
}

/// What a downloader can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloaderCaps {
    pub kind: DownloaderKind,
    pub delta_updates: bool,
    pub resumable: bool,
    /// A manifest-only pass for the pre-download scan (§10.1).
    pub manifest_only: bool,
    pub dlc: bool,
    pub branches: bool,
    /// Needs the Windows Steam client running.
    pub needs_client: bool,
    /// Costs one more login than the QR scan.
    pub extra_login: bool,
}

/// One install or update request, for every downloader (§12.2 step 6).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepotRequest {
    pub appid: u32,
    pub platform: Platform,
    pub arch: CpuArch,
    /// `<steamapps>/common/<installdir>` ([`steamapps_on`]).
    pub dest: UnixPath,
    /// Owned DLC from the licence list (all by default).
    pub dlc: Vec<u32>,
    /// Steam's `UserConfig/language` (`english`); default from the macOS locale.
    pub language: String,
    /// `None` = public; otherwise a beta branch name.
    pub branch: Option<String>,
    /// Fetch manifests (the file list) only.
    pub manifest_only: bool,
}

/// What a downloader installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepotResult {
    pub appid: u32,
    pub buildid: Option<u32>,
    pub installed_depots: Vec<InstalledDepot>,
    pub bytes_downloaded: Bytes,
    /// For a manifest-only pass: every file in the depots, relative to the install dir.
    pub files: Option<Vec<String>>,
}

/// One depot as the acf records it (`InstalledDepots`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledDepot {
    pub depot: u32,
    /// The manifest gid (a u64 in Steam's API).
    pub manifest: String,
    pub size: Bytes,
}

/// The Windows Steam client's health, from files (§12.2 step 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum SteamClientState {
    /// No Steam prefix yet (provisioned lazily at the first game that needs it).
    Absent,
    Stopped,
    Starting,
    /// Valve's login window is needed once (the user logs in themselves).
    NeedsLogin,
    Ready,
    Updating,
    Broken,
}

impl SteamClientState {
    /// The CLI value of `client_state=`. The login state is `login_required`, as MILESTONES' gates
    /// grep it (contract-changes CCR-0.3-1); serde keeps `needsLogin`.
    pub fn key(self) -> &'static str {
        match self {
            SteamClientState::Absent => "absent",
            SteamClientState::Stopped => "stopped",
            SteamClientState::Starting => "starting",
            SteamClientState::NeedsLogin => "login_required",
            SteamClientState::Ready => "ready",
            SteamClientState::Updating => "updating",
            SteamClientState::Broken => "broken",
        }
    }
}

/// Client pinning (§23): pinned builds use the package server and `steam.cfg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SteamClientPolicy {
    Pinned { build: u32 },
    FollowValve,
}

/// Where Steam game files live (`steam.toml` `library_location`, §9.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryLocation {
    /// `$DATA/steam/library`, outside any prefix (default).
    Shared,
    /// Inside the Steam prefix (fallback if the client rejects an outside library folder).
    Prefix,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_poll_never_prints_the_token() {
        let p = AuthPoll::Approved {
            account: SteamAccountRef {
                steam_id: SteamId::new("76561197960287930").unwrap(),
            },
            refresh_token: Secret::new("eyJ.secret".into()),
        };
        let s = format!("{p:?}");
        assert!(!s.contains("eyJ"), "{s}");
        assert!(s.contains("<redacted>"));
    }

    #[test]
    fn library_folders_name_their_steamapps_and_dos_paths() {
        let data = Path::new("/Users/test/Library/Application Support/jmac");
        let d = LibraryFolder::default_of(data).unwrap();
        assert!(d.is_default());
        assert_eq!(
            steamapps_of(&d).unwrap().as_path(),
            default_steamapps(data),
            "the default folder is today's library"
        );
        assert_eq!(
            d.install_dos("Fallout Shelter"),
            steam_install_dos("Fallout Shelter")
        );
        assert_eq!(
            steam_install_dos("Fallout Shelter"),
            "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter"
        );
        let adopted = LibraryFolder {
            id: "ext-1".into(),
            root: UnixPath::new("/Volumes/Games").unwrap(),
            subdir: "Steam Games".into(),
            letter: DriveLetter::new('t').unwrap(),
            marker: "3f1c".into(),
            added_at: "2026-11-09T12:00:00Z".into(),
        };
        assert_eq!(
            steamapps_of(&adopted).unwrap().as_str(),
            "/Volumes/Games/Steam Games/steamapps"
        );
        assert_eq!(
            adopted.install_dos("Xonotic"),
            "T:\\Steam Games\\steamapps\\common\\Xonotic"
        );
        for bad in ["..", "a/b", "", "/etc"] {
            let f = LibraryFolder {
                subdir: bad.into(),
                ..adopted.clone()
            };
            assert!(steamapps_of(&f).is_err(), "{bad:?}");
        }
        let toml = toml::to_string(&adopted).unwrap();
        assert_eq!(toml::from_str::<LibraryFolder>(&toml).unwrap(), adopted);
    }

    #[test]
    fn downloader_names_match_the_cli_flag() {
        for (k, s) in [
            (DownloaderKind::Steamroom, "steamroom"),
            (DownloaderKind::DepotDownloader, "depotdownloader"),
            (DownloaderKind::Client, "client"),
        ] {
            assert_eq!(serde_json::to_string(&k).unwrap(), format!("\"{s}\""));
            assert_eq!(k.key(), s);
        }
    }

    #[test]
    fn client_state_keys_match_the_gates() {
        let keys: Vec<_> = [
            SteamClientState::Absent,
            SteamClientState::Stopped,
            SteamClientState::Starting,
            SteamClientState::NeedsLogin,
            SteamClientState::Ready,
            SteamClientState::Updating,
            SteamClientState::Broken,
        ]
        .into_iter()
        .map(SteamClientState::key)
        .collect();
        assert_eq!(
            keys,
            [
                "absent",
                "stopped",
                "starting",
                "login_required",
                "ready",
                "updating",
                "broken"
            ]
        );
        assert_eq!(
            serde_json::to_string(&SteamClientState::NeedsLogin).unwrap(),
            "\"needsLogin\""
        );
    }
}
