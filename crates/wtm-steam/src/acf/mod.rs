//! `appmanifest_<appid>.acf`: reader and writer (ARCHITECTURE §12.2 step 7).
//!
//! The writer is a port of `spikes/steam/write_acf.py` with one change: `AutoUpdateBehavior` is
//! `1` ("only update when I launch it"). We never launch through the client, so the client never
//! starts its own update of a game we installed. The key set and order mirror the manifests a
//! real client writes (spike 03 Q4), and the layout is the client's (tabs, `"k"\t\t"v"`).
//!
//! Whether the Windows client adopts such a manifest (shows Play, keeps `StateFlags 4`, does not
//! re-download) is unverified [M S03 Q5-B] and is checked in M2 (WP-2.2 task 4).
//!
//! Owner: WP-1.8a. Writers of a game's files hold `locks/steamapp-<id>.lock` (§12.2 step 7); the
//! caller takes it.

use crate::vdf::{Obj, VdfError, parse_text, write_text};
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, DepotResult, InstalledDepot, SteamId};

/// `StateFlags`: the app is fully installed.
pub const STATE_FULLY_INSTALLED: u32 = 4;
/// `StateFlags` bits that mean an update is pending or running (2 update required, 256 update
/// running, 512 update paused, 1024 update started, 1048576 … Steam's `EAppState`).
pub const STATE_UPDATE_MASK: u32 = 2 | 256 | 512 | 1024 | 0x0010_0000;
/// "Only update this game when I launch it" (our default, §12.2 step 7).
pub const AUTO_UPDATE_ON_LAUNCH: u32 = 1;

/// One `InstalledDepots` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcfDepot {
    pub depot: u32,
    /// The manifest gid (a u64 in Steam's API, kept as text).
    pub manifest: String,
    pub size: u64,
    /// Set for a DLC's depot.
    pub dlcappid: Option<u32>,
}

/// An app manifest, as wintomac writes it and as far as wintomac reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppManifest {
    pub appid: u32,
    pub name: String,
    pub state_flags: u32,
    /// Under `steamapps/common/` (from PICS `config/installdir`).
    pub installdir: String,
    /// Unix seconds.
    pub last_updated: u64,
    pub size_on_disk: u64,
    pub buildid: u32,
    /// The SteamID64 of the owning account, or `"0"`.
    pub last_owner: String,
    pub auto_update_behavior: u32,
    pub installed_depots: Vec<AcfDepot>,
    /// `UserConfig/language` and `MountedConfig/language`.
    pub language: String,
}

/// The facts the writer needs that the downloader does not report (PICS and the account).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcfInput<'a> {
    pub name: &'a str,
    pub installdir: &'a str,
    /// The PICS `buildid` of the branch; the downloader's own value wins when it has one.
    pub buildid: u32,
    pub owner: Option<&'a SteamId>,
    pub language: &'a str,
    pub now_unix: u64,
}

impl AppManifest {
    /// A fully installed manifest for what a downloader installed (`write_acf.py`'s fields).
    /// Refuses a result with no depot: an acf that claims "installed" for nothing would make the
    /// client report a broken game.
    pub fn from_install(r: &DepotResult, i: &AcfInput<'_>) -> Result<AppManifest, CoreError> {
        if r.installed_depots.is_empty() {
            return Err(CoreError::invalid_input(format!(
                "app {}: the download reported no depot, so no app manifest is written",
                r.appid
            )));
        }
        if !crate::installs::safe_installdir(i.installdir) {
            return Err(CoreError::invalid_input(format!(
                "app {}: unusable install dir {:?}",
                r.appid, i.installdir
            )));
        }
        let mut depots: Vec<AcfDepot> = r
            .installed_depots
            .iter()
            .map(|d: &InstalledDepot| AcfDepot {
                depot: d.depot,
                manifest: d.manifest.clone(),
                size: d.size.0,
                dlcappid: None,
            })
            .collect();
        depots.sort_by_key(|d| d.depot);
        depots.dedup_by_key(|d| d.depot);
        Ok(AppManifest {
            appid: r.appid,
            name: i.name.to_owned(),
            state_flags: STATE_FULLY_INSTALLED,
            installdir: i.installdir.to_owned(),
            last_updated: i.now_unix,
            size_on_disk: depots.iter().map(|d| d.size).sum(),
            buildid: r.buildid.unwrap_or(i.buildid),
            last_owner: i
                .owner
                .map_or_else(|| "0".to_owned(), |s| s.as_str().to_owned()),
            auto_update_behavior: AUTO_UPDATE_ON_LAUNCH,
            installed_depots: depots,
            language: i.language.to_owned(),
        })
    }

    /// The acf text: the key order of `write_acf.py` (and of a real client's file).
    pub fn to_text(&self) -> String {
        let mut app = Obj::new()
            .with("appid", self.appid.to_string())
            .with("universe", "1")
            .with("name", self.name.as_str())
            .with("StateFlags", self.state_flags.to_string())
            .with("installdir", self.installdir.as_str())
            .with("lastupdated", self.last_updated.to_string())
            .with("LastPlayed", "0")
            .with("SizeOnDisk", self.size_on_disk.to_string())
            .with("StagingSize", "0")
            .with("buildid", self.buildid.to_string())
            .with("LastOwner", self.last_owner.as_str())
            .with("DownloadType", "1")
            .with("UpdateResult", "0")
            .with("BytesToDownload", "0")
            .with("BytesDownloaded", "0")
            .with("BytesToStage", "0")
            .with("BytesStaged", "0")
            .with("TargetBuildID", "0")
            .with("AutoUpdateBehavior", self.auto_update_behavior.to_string())
            .with("AllowOtherDownloadsWhileRunning", "0")
            .with("ScheduledAutoUpdate", "0");
        let mut depots = Obj::new();
        for d in &self.installed_depots {
            let mut e = Obj::new()
                .with("manifest", d.manifest.as_str())
                .with("size", d.size.to_string());
            if let Some(dlc) = d.dlcappid {
                e.push("dlcappid", dlc.to_string());
            }
            depots.push(d.depot.to_string(), e);
        }
        app.push("InstalledDepots", depots);
        app.push(
            "UserConfig",
            Obj::new().with("language", self.language.as_str()),
        );
        app.push(
            "MountedConfig",
            Obj::new().with("language", self.language.as_str()),
        );
        write_text(&Obj::new().with("AppState", app))
    }

    /// Reads an acf (one the client wrote, or ours). Numbers may be text or binary-typed.
    pub fn parse(text: &str) -> Result<AppManifest, AcfError> {
        let root = parse_text(text)?;
        let app = root.obj("AppState").ok_or(AcfError::Missing("AppState"))?;
        let need_u32 = |k: &'static str| app.u32(k).ok_or(AcfError::Missing(k));
        let mut installed_depots = Vec::new();
        if let Some(d) = app.obj("InstalledDepots") {
            for (k, v) in d.entries() {
                let (Ok(depot), Some(e)) = (k.parse::<u32>(), v.as_obj()) else {
                    return Err(AcfError::Bad(format!("InstalledDepots entry {k:?}")));
                };
                installed_depots.push(AcfDepot {
                    depot,
                    manifest: e
                        .str("manifest")
                        .ok_or(AcfError::Missing("InstalledDepots/*/manifest"))?
                        .into_owned(),
                    size: e.u64("size").unwrap_or(0),
                    dlcappid: e.u32("dlcappid"),
                });
            }
        }
        Ok(AppManifest {
            appid: need_u32("appid")?,
            name: app.str("name").map(|s| s.into_owned()).unwrap_or_default(),
            state_flags: need_u32("StateFlags")?,
            installdir: app
                .str("installdir")
                .ok_or(AcfError::Missing("installdir"))?
                .into_owned(),
            last_updated: app.u64("lastupdated").unwrap_or(0),
            size_on_disk: app.u64("SizeOnDisk").unwrap_or(0),
            buildid: app.u32("buildid").unwrap_or(0),
            last_owner: app
                .str("LastOwner")
                .map_or_else(|| "0".into(), |s| s.into_owned()),
            auto_update_behavior: app.u32("AutoUpdateBehavior").unwrap_or(0),
            installed_depots,
            language: app
                .path_str(&["UserConfig", "language"])
                .map(|s| s.into_owned())
                .unwrap_or_default(),
        })
    }

    pub fn is_installed(&self) -> bool {
        self.state_flags & STATE_FULLY_INSTALLED != 0
    }

    pub fn is_updating(&self) -> bool {
        self.state_flags & STATE_UPDATE_MASK != 0
    }

    /// `appmanifest_<appid>.acf`.
    pub fn file_name(appid: u32) -> String {
        format!("appmanifest_{appid}.acf")
    }

    /// Writes `<steamapps>/appmanifest_<appid>.acf` atomically (a temporary file in the same
    /// directory, then a rename), so the client never reads half a manifest.
    pub fn write_to(&self, steamapps: &Path) -> Result<PathBuf, CoreError> {
        let io = |what: &str, e: std::io::Error| {
            CoreError::internal(format!(
                "cannot {what} the app manifest of app {}",
                self.appid
            ))
            .with_detail(e.to_string())
        };
        std::fs::create_dir_all(steamapps).map_err(|e| io("create the folder of", e))?;
        let path = steamapps.join(Self::file_name(self.appid));
        let tmp = steamapps.join(format!(
            ".{}.tmp-{}",
            Self::file_name(self.appid),
            std::process::id()
        ));
        std::fs::write(&tmp, self.to_text()).map_err(|e| io("write", e))?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(io("commit", e));
        }
        Ok(path)
    }

    /// Reads `<steamapps>/appmanifest_<appid>.acf`; `Ok(None)` when it does not exist.
    pub fn read_from(steamapps: &Path, appid: u32) -> Result<Option<AppManifest>, CoreError> {
        let path = steamapps.join(Self::file_name(appid));
        match std::fs::read_to_string(&path) {
            Ok(t) => AppManifest::parse(&t).map(Some).map_err(|e| {
                CoreError::integrity(format!("the app manifest of app {appid} is damaged"))
                    .with_detail(e.to_string())
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(CoreError::internal(format!(
                "cannot read the app manifest of app {appid}"
            ))
            .with_detail(e.to_string())),
        }
    }

    /// The beta branch a client's acf has the app on (`UserConfig/BetaKey`, else
    /// `MountedConfig/BetaKey`); `None` for the public branch, an empty key or an unreadable acf.
    /// Not a field of [`AppManifest`], so every reader's literal stays as it is (M4 WP-4.6:
    /// `steam adopt` keeps an adopted title on its branch).
    pub fn beta_key(text: &str) -> Option<String> {
        let root = parse_text(text).ok()?;
        let app = root.obj("AppState")?;
        [["UserConfig", "BetaKey"], ["MountedConfig", "BetaKey"]]
            .iter()
            .find_map(|p| app.path_str(p).map(|s| s.trim().to_owned()))
            .filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("public"))
    }

    /// [`AppManifest::beta_key`] of `<steamapps>/appmanifest_<appid>.acf`.
    pub fn read_beta_key(steamapps: &Path, appid: u32) -> Option<String> {
        let text = std::fs::read_to_string(steamapps.join(Self::file_name(appid))).ok()?;
        Self::beta_key(&text)
    }

    /// Every `appmanifest_*.acf` under `steamapps` that parses (damaged ones are skipped and
    /// reported in the second list by file name).
    pub fn scan(steamapps: &Path) -> (Vec<AppManifest>, Vec<String>) {
        let mut ok = Vec::new();
        let mut bad = Vec::new();
        let Ok(rd) = std::fs::read_dir(steamapps) else {
            return (ok, bad);
        };
        let mut names: Vec<String> = rd
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
            .collect();
        names.sort();
        for n in names {
            match std::fs::read_to_string(steamapps.join(&n))
                .ok()
                .and_then(|t| AppManifest::parse(&t).ok())
            {
                Some(m) => ok.push(m),
                None => bad.push(n),
            }
        }
        (ok, bad)
    }
}

/// Why an acf could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AcfError {
    #[error(transparent)]
    Vdf(#[from] VdfError),
    #[error("acf: missing {0}")]
    Missing(&'static str),
    #[error("acf: bad {0}")]
    Bad(String),
}

impl From<AcfError> for CoreError {
    fn from(e: AcfError) -> CoreError {
        CoreError::integrity("a Steam app manifest could not be read").with_detail(e.to_string())
    }
}

#[cfg(test)]
mod tests;
