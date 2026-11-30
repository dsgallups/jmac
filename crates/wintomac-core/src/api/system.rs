//! System DTOs: the subscribe snapshot, app info and settings (ARCHITECTURE §16.2 `/settings`,
//! §16.3 "system").
//!
//! Owner: Core (WP-0.3). Changing a type here is a contract change (`CONTRACT_VERSION`).

use crate::api::{JobView, SessionView, SteamStatus};
use serde::{Deserialize, Serialize};
use wtm_model::{MacVersion, Notice};

/// What a subscriber starts from; later `CoreEvent`s are reduced onto it (§16.3 "One event bus").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Snapshot {
    pub contract_version: u32,
    pub jobs: Vec<JobView>,
    pub sessions: Vec<SessionView>,
    /// `steam status` when the subscriber connected (local: no network, no Keychain); the Steam
    /// events are reduced onto it. `None` only when it could not be read.
    pub steam: Option<SteamStatus>,
    /// Notices raised before the subscriber connected (`crashedLastRun`, `coreReadOnly`, …).
    pub notices: Vec<Notice>,
}

/// Versions and how this core was started (`app_info`, checked by the UI against its own
/// `CONTRACT_VERSION`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AppInfo {
    pub version: String,
    pub contract_version: u32,
    pub build: BuildKind,
    pub data_kind: DataKindView,
    /// True when running on `FakeCore` (`WINTOMAC_FAKE_CORE=1`).
    pub fake_core: bool,
    /// The running macOS (`kern.osproductversion`, from `wtm-sys`): the app styles Liquid Glass
    /// on 26 and later (§16.1; WP-0.6 item 6, added in WP-1.10).
    pub macos: MacVersion,
}

/// Debug or release build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum BuildKind {
    Debug,
    Release,
}

impl BuildKind {
    pub fn current() -> BuildKind {
        if cfg!(debug_assertions) {
            BuildKind::Debug
        } else {
            BuildKind::Release
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            BuildKind::Debug => "debug",
            BuildKind::Release => "release",
        }
    }
}

/// Which data root is in use (§5): production, the debug default, or `WINTOMAC_HOME`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum DataKindView {
    Production,
    Dev,
    Custom,
    /// `FakeCore`: nothing touches disk.
    Fake,
}

impl DataKindView {
    pub fn key(self) -> &'static str {
        match self {
            DataKindView::Production => "production",
            DataKindView::Dev => "dev",
            DataKindView::Custom => "custom",
            DataKindView::Fake => "fake",
        }
    }
}

/// User settings (`config.toml`, §16.2 `/settings`). Steam library folders have their own
/// commands; there is no "data location" setting (§5 rule 9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Settings {
    /// Minutes the Windows Steam client stays up with no game running.
    pub steam_client_idle_timeout_min: u32,
    pub speculative_warm: bool,
    pub max_gui_sessions: u8,
    pub stop_games_on_quit: bool,
    pub pause_downloads_while_playing: bool,
    pub verbose_logs: bool,
    pub check_for_updates: bool,
    pub experimental_renderers: bool,
    /// Ask ProtonDB's live endpoint on a game's page (M4 contracts D11; WP-4.3 honours it). The
    /// default is `true` on the production data root only, and `false` on a dev or custom root
    /// (every agent, integration-test and scratch root), so those never fetch protondb.com.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub protondb_online: bool,
}

impl Default for Settings {
    /// The defaults of a non-production root ([`Settings::defaults_for`]).
    fn default() -> Settings {
        Settings::defaults_for(false)
    }
}

impl Settings {
    /// The defaults of a data root: `production` turns `protondb_online` on (D11).
    pub fn defaults_for(production: bool) -> Settings {
        Settings {
            steam_client_idle_timeout_min: 10,
            speculative_warm: true,
            max_gui_sessions: 1,
            stop_games_on_quit: true,
            pause_downloads_while_playing: true,
            verbose_logs: false,
            check_for_updates: true,
            experimental_renderers: false,
            protondb_online: production,
        }
    }
}

/// A partial update of [`Settings`]; `None` leaves a value unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SettingsPatch {
    #[serde(default)]
    pub steam_client_idle_timeout_min: Option<u32>,
    #[serde(default)]
    pub speculative_warm: Option<bool>,
    #[serde(default)]
    pub max_gui_sessions: Option<u8>,
    #[serde(default)]
    pub stop_games_on_quit: Option<bool>,
    #[serde(default)]
    pub pause_downloads_while_playing: Option<bool>,
    #[serde(default)]
    pub verbose_logs: Option<bool>,
    #[serde(default)]
    pub check_for_updates: Option<bool>,
    #[serde(default)]
    pub experimental_renderers: Option<bool>,
    #[serde(default)]
    pub protondb_online: Option<bool>,
}

impl SettingsPatch {
    /// Applies the patch; `InvalidInput` texts for out-of-range values.
    pub fn apply(&self, s: &mut Settings) -> Result<(), String> {
        if let Some(v) = self.steam_client_idle_timeout_min {
            if v > 24 * 60 {
                return Err("The Steam idle timeout is at most 1440 minutes".into());
            }
            s.steam_client_idle_timeout_min = v;
        }
        if let Some(v) = self.max_gui_sessions {
            if v == 0 || v > 4 {
                return Err("Max game sessions is between 1 and 4".into());
            }
            s.max_gui_sessions = v;
        }
        let flags = [
            (self.speculative_warm, &mut s.speculative_warm),
            (self.stop_games_on_quit, &mut s.stop_games_on_quit),
            (
                self.pause_downloads_while_playing,
                &mut s.pause_downloads_while_playing,
            ),
            (self.verbose_logs, &mut s.verbose_logs),
            (self.check_for_updates, &mut s.check_for_updates),
            (self.experimental_renderers, &mut s.experimental_renderers),
            (self.protondb_online, &mut s.protondb_online),
        ];
        for (patch, slot) in flags {
            if let Some(v) = patch {
                *slot = v;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_patch_applies_and_validates() {
        let mut s = Settings::default();
        let p: SettingsPatch =
            serde_json::from_str(r#"{"verboseLogs":true,"maxGuiSessions":2}"#).unwrap();
        p.apply(&mut s).unwrap();
        assert!(s.verbose_logs);
        assert_eq!(s.max_gui_sessions, 2);
        let bad = SettingsPatch {
            max_gui_sessions: Some(0),
            ..SettingsPatch::default()
        };
        assert!(bad.apply(&mut s).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"dataLocation":"/x"}"#).is_err());
    }

    /// D11: ProtonDB's live endpoint is on by default on the production root only, and the
    /// setting is left out of the JSON while off.
    #[test]
    fn protondb_online_defaults_to_the_production_root_only() {
        assert!(Settings::defaults_for(true).protondb_online);
        assert!(!Settings::defaults_for(false).protondb_online);
        assert_eq!(Settings::default(), Settings::defaults_for(false));
        let off = serde_json::to_value(Settings::default()).unwrap();
        assert!(off.get("protondbOnline").is_none(), "{off}");
        let mut s = Settings::default();
        let p: SettingsPatch = serde_json::from_str(r#"{"protondbOnline":true}"#).unwrap();
        p.apply(&mut s).unwrap();
        assert!(s.protondb_online);
        assert_eq!(serde_json::to_value(&s).unwrap()["protondbOnline"], true);
    }
}

/// A fixed web page `open_known_page` opens in the default browser (M4 contracts C13, D12): the
/// app names one of these, never a URL, so no URL ever comes from the webview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[non_exhaustive]
pub enum KnownPage {
    /// Apple's Game Porting Toolkit page, where the user downloads the GPTK DMG themselves
    /// (hard rule 2: jmac never downloads D3DMetal).
    GptkDownload,
}

impl KnownPage {
    /// The page's fixed URL.
    pub fn url(self) -> &'static str {
        match self {
            KnownPage::GptkDownload => "https://developer.apple.com/games/game-porting-toolkit/",
        }
    }
}

/// "Use jmac in Terminal" (Settings; ARCHITECTURE §24, WP-4.5.2 G11): the CLI that the app's
/// own binary is when it runs as `jmac` (`$DATA/bin/jmac`, refreshed at every app
/// start), and the optional `~/.local/bin/jmac` link that `cli_link_install` creates (no
/// admin rights needed). `cli_link_status` and `cli_link_install` answer it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CliLinkView {
    /// `$DATA/bin/jmac` is a link to a binary that exists.
    pub ready: bool,
    /// What to type in Terminal: `wintomac` once the `~/.local/bin` link is there and on the
    /// PATH, else the link's full path quoted for the shell, with the home folder as `$HOME`.
    /// The Settings item shows it and copies it.
    pub command: String,
    /// The path of the user link, for display (`~/.local/bin/jmac`).
    pub user_link: String,
    /// The user link exists and leads to this data root's `wintomac-cli`.
    pub user_link_installed: bool,
    /// Something else is at the user link's path; `cli_link_install` leaves it alone.
    pub user_link_taken: bool,
    /// `~/.local/bin` is on the PATH of new Terminal windows, as far as wintomac can tell
    /// without running a shell: this process's `PATH`, or a shell startup file that names it.
    pub on_path: bool,
    /// What to paste into Terminal once, when `on_path` is false, so that new Terminal windows
    /// look in `~/.local/bin`: for the user's login shell (`$SHELL`), `fish_add_path ~/.local/bin`
    /// for fish, else an `export PATH` line added to the shell's login file (`~/.zprofile` for
    /// zsh, macOS's default).
    pub path_line: String,
}
