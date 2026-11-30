//! `catalog/launchers.toml` (owner: Steam team, WP-4.6 in M4): third-party launcher markers and
//! their UX text (§10.1, §14). `wtm_pe::markers::{launcher, redists}` match them.

use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[launcher]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchersFile {
    pub schema: u32,
    #[serde(default, rename = "launcher")]
    pub launchers: Vec<LauncherEntry>,
}

/// One launcher (EA app, Ubisoft Connect, Rockstar, Battle.net).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LauncherEntry {
    /// `ea-app`; used in `DrmKind::ThirdPartyLauncher` and `needs-launcher:<id>`.
    pub id: String,
    pub name: String,
    /// File markers relative to the install dir (case-insensitive, `*` wildcards that never
    /// cross `/`).
    #[serde(default)]
    pub files: Vec<String>,
    /// File names matched at any depth: the last path component, case-insensitive, `*`
    /// wildcards (`EAappInstaller.exe`; M4 contracts A13, research 4.6-R).
    #[serde(default)]
    pub file_names: Vec<String>,
    /// PICS keys or launch-entry markers.
    #[serde(default)]
    pub pics_keys: Vec<String>,
    /// Negative markers: when one appears in the PICS launch entry (case-insensitive substring),
    /// this launcher is not needed whatever else matched (Ubisoft Connect Services titles run
    /// with `-upc_ucs_mode` / `-uplay_steam_mode` and need only an account).
    #[serde(default)]
    pub not_if_pics_args: Vec<String>,
    /// The launcher's own installers (file names, case-insensitive, `*` wildcards): the scan's
    /// redistributables report them as `launcher:<id>`, never as `unknown:<file>`.
    #[serde(default)]
    pub installers: Vec<String>,
    /// "Needs EA app".
    pub badge: String,
    /// "This game needs the EA app, which wintomac does not support yet."
    pub explanation: String,
}
