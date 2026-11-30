//! `catalog/redists.toml` (owner: Compat team, WP-4.3 in M4): known redistributables → silent
//! args, registry checks, allowlist (§12.2 step 6), and the winetricks verb that replaces one.

use crate::{Millis, RegCheck};
use serde::{Deserialize, Serialize};

/// The file: `schema = 1` and `[[redist]]` tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedistsFile {
    pub schema: u32,
    #[serde(default, rename = "redist")]
    pub redists: Vec<RedistEntry>,
}

/// One redistributable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedistEntry {
    /// `vcrun2022-x64` (the `RedistStep::id`).
    pub id: String,
    pub name: String,
    /// Path patterns under a depot's `_CommonRedist/` (`vcredist/2022/VC_redist.x64.exe`).
    #[serde(default)]
    pub common_redist: Vec<String>,
    /// Names as `installscript.vdf` lists them.
    #[serde(default)]
    pub installscript: Vec<String>,
    /// Silent-install arguments (`/install /quiet /norestart`).
    pub args: Vec<String>,
    /// Skip when every check passes.
    #[serde(default)]
    pub done_if: Vec<RegCheck>,
    pub deadline: Millis,
    /// Only allowlisted entries run; others show "Needs: <name>".
    pub allow: bool,
    /// The `winetricks.toml` verb that installs this redistributable instead of its installer
    /// (M4 contracts A13; WP-4.3).
    #[serde(default)]
    pub winetricks: Option<String>,
}
