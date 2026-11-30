//! PICS app info: what an app is, where it installs, which depots make a build, and how it
//! launches (ARCHITECTURE §12.2 steps 4–7, §12.3).
//!
//! [`AppInfo::from_vdf`] reads the `appinfo` object, whether it came from PICS as text VDF
//! (steamroom, authenticated with our token or anonymous) or from native Steam's binary
//! `appinfo.vdf` cache (offline hints only, §12.2 step 1). Numbers may be `Str` or `I32`
//! (binary VDF stores `buildid`, `osarch` and `appid` as int32 [M S03 Q4]); the accessors take
//! both. [`select_depots`] is the depot choice every downloader shares: it follows
//! DepotDownloader 3.4.0's rules (`oslist`, `osarch`, `language`, `lowviolence`, DLC by licence)
//! so that steamroom and DepotDownloader install the same files.
//!
//! [`PicsSource`] is the seam the install job asks for app info; [`PicsChain`] tries several in
//! order (the account's CM session, then the anonymous one: "anonymous where possible", §12.2
//! step 4). The steamroom backend implements it (`download::SteamroomBackend`).

use crate::vdf::{Obj, Value};
use async_trait::async_trait;
use std::collections::BTreeMap;
use wtm_model::{CoreError, CpuArch, Platform, SteamAccountRef};

/// Where app info comes from (steamroom PICS, a cache, a fake).
#[async_trait]
pub trait PicsSource: Send + Sync {
    /// The app info of `appid`; `account` authenticates the request when there is one
    /// (anonymous PICS sees only public data).
    async fn app_info(
        &self,
        appid: u32,
        account: Option<&SteamAccountRef>,
    ) -> Result<AppInfo, CoreError>;

    /// The app info of several apps at once (M4 WP-4.6: the library refresh caches PICS for every
    /// owned title). Each app answers on its own: one that PICS does not know is an `Err` in its
    /// slot, not a failed batch. The default asks [`PicsSource::app_info`] once per app; a source
    /// that can send one request for many (steamroom's CM) overrides it, [`BATCH`] apps at a time.
    async fn app_infos(
        &self,
        appids: &[u32],
        account: Option<&SteamAccountRef>,
    ) -> Vec<(u32, Result<AppInfo, CoreError>)> {
        let mut out = Vec::with_capacity(appids.len());
        for &a in appids {
            let r = self.app_info(a, account).await;
            let cancelled = r.as_ref().err().is_some_and(CoreError::is_cancellation);
            out.push((a, r));
            if cancelled {
                break;
            }
        }
        out
    }
}

/// Up to [`BATCH`] apps per PICS request ([`PicsSource::app_infos`]). Small on purpose:
/// steamroom-client 0.3.0's `pics_get_product_info` returns the first
/// `CMsgClientPICSProductInfoResponse` and ignores `response_pending`, so a large answer that the
/// CM splits comes back cut short (contract-changes "M4: WP-4.6", review); the apps a batch lost
/// are asked again one by one (`SteamroomBackend::app_infos`).
pub const BATCH: usize = 10;

/// Several sources in order: the first answer wins. Cancellation stops the chain; otherwise the
/// last error is returned when nobody answers.
pub struct PicsChain {
    sources: Vec<std::sync::Arc<dyn PicsSource>>,
}

impl PicsChain {
    pub fn new(sources: Vec<std::sync::Arc<dyn PicsSource>>) -> PicsChain {
        PicsChain { sources }
    }
}

#[async_trait]
impl PicsSource for PicsChain {
    async fn app_info(
        &self,
        appid: u32,
        account: Option<&SteamAccountRef>,
    ) -> Result<AppInfo, CoreError> {
        let mut last = None;
        for s in &self.sources {
            match s.app_info(appid, account).await {
                Ok(i) => return Ok(i),
                Err(e) if e.is_cancellation() => return Err(e),
                Err(e) => {
                    tracing::info!(appid, kind = %e.kind, "PICS source failed; trying the next");
                    last = Some(e);
                }
            }
        }
        Err(last.unwrap_or_else(|| CoreError::unsupported("no PICS source is available")))
    }

    /// The first source's answers; the apps it could not answer go to the next source.
    async fn app_infos(
        &self,
        appids: &[u32],
        account: Option<&SteamAccountRef>,
    ) -> Vec<(u32, Result<AppInfo, CoreError>)> {
        let mut done: BTreeMap<u32, Result<AppInfo, CoreError>> = BTreeMap::new();
        let mut left: Vec<u32> = appids.to_vec();
        for s in &self.sources {
            if left.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for (a, r) in s.app_infos(&left, account).await {
                match r {
                    Ok(i) => {
                        done.insert(a, Ok(i));
                    }
                    Err(e) if e.is_cancellation() => {
                        done.insert(a, Err(e));
                        return appids
                            .iter()
                            .filter_map(|a| done.remove(a).map(|r| (*a, r)))
                            .collect();
                    }
                    Err(e) => {
                        done.insert(a, Err(e));
                        next.push(a);
                    }
                }
            }
            left = next;
        }
        appids
            .iter()
            .map(|a| {
                (
                    *a,
                    done.remove(a).unwrap_or_else(|| {
                        Err(CoreError::unsupported("no PICS source is available"))
                    }),
                )
            })
            .collect()
    }
}

/// Reads a PICS product-info buffer: text VDF (`"appinfo" { … }`), possibly NUL-terminated.
pub fn parse_pics_buffer(appid: u32, buf: &[u8]) -> Result<AppInfo, CoreError> {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..end]);
    let root = crate::vdf::parse_text(&text).map_err(|e| {
        CoreError::integrity(format!("Steam's app info for app {appid} is not readable"))
            .with_detail(e.to_string())
    })?;
    AppInfo::from_vdf(appid, &root)
}

/// One branch (`depots/branches/<name>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub buildid: Option<u32>,
    pub password_required: bool,
}

/// One depot (`depots/<id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepotInfo {
    pub depot: u32,
    pub name: Option<String>,
    /// Empty = every OS.
    pub oslist: Vec<Platform>,
    /// `32` or `64`; `None` = every arch.
    pub osarch: Option<u32>,
    pub language: Option<String>,
    pub lowviolence: bool,
    /// Set for a DLC's depot.
    pub dlcappid: Option<u32>,
    /// `depotfromapp`: a shared-install depot whose manifest belongs to another app
    /// (redistributables).
    pub depot_from_app: Option<u32>,
    /// Branch name → manifest gid.
    pub manifests: BTreeMap<String, String>,
    /// Branch name → size in bytes, when PICS says.
    pub sizes: BTreeMap<String, u64>,
    /// Branch names whose manifest is encrypted (password branches).
    pub encrypted: Vec<String>,
}

/// One `config/launch/<n>` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchEntry {
    /// `<n>`: PICS's own index of the entry (the Launch options tab's `launch_variant`).
    pub index: Option<u32>,
    pub executable: String,
    pub arguments: Option<String>,
    pub workingdir: Option<String>,
    /// Empty = every OS.
    pub oslist: Vec<Platform>,
    pub osarch: Option<u32>,
    /// `type` (`default`, `option1`, `none`, …).
    pub kind: Option<String>,
    pub description: Option<String>,
}

/// The parts of an app's PICS info that wintomac uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub appid: u32,
    pub name: Option<String>,
    /// `common/type` (`Game`, `DLC`, `Tool`, …), lowercased.
    pub kind: Option<String>,
    /// `common/oslist`; empty when absent.
    pub oslist: Vec<Platform>,
    pub installdir: Option<String>,
    pub branches: BTreeMap<String, BranchInfo>,
    pub depots: Vec<DepotInfo>,
    pub launch: Vec<LaunchEntry>,
    /// `ufs` has save-file rules: an Auto-Cloud title (§12.3 `ViaApplaunch`).
    pub auto_cloud: bool,
    /// `ufs` gives a quota or a file count (or save-file rules): the title uses Steam Cloud
    /// (§12.3: "Saves are not synced with Steam Cloud" for a DRM-free one).
    pub cloud: bool,
    /// `common/controller_support` etc. are not read; extend here when a WP needs them.
    pub change_number: Option<u32>,
}

/// What the library keeps of an app's PICS info between refreshes (`$DATA/steam/pics/<appid>.json`):
/// the build of each branch (the update badge, §12.2 step 11), the platforms, the Cloud facts
/// and the Windows launch entry. Public app data; no secret.
///
/// **Schema 2 (M4, WP-4.6)** adds every Windows launch entry ([`LaunchSummary`]: the Launch
/// options tab's variants, their arguments, and the third-party launcher markers PICS carries,
/// such as `link2ea://`) and the depots' platforms ([`DepotPlatform`]: a Mac build that is
/// 32-bit only cannot run). A schema-1 file still reads (its builds are good), but
/// [`PicsSummary::is_current`] is false, so the launch facts read as a miss and the next refresh
/// asks PICS again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PicsSummary {
    /// [`PicsSummary::SCHEMA`]; absent (0) in a file written before M4.
    #[serde(default)]
    pub schema: u32,
    pub appid: u32,
    pub name: Option<String>,
    pub oslist: Vec<Platform>,
    pub installdir: Option<String>,
    /// Branch name → build id.
    pub buildids: BTreeMap<String, u32>,
    pub cloud: bool,
    pub auto_cloud: bool,
    /// The default Windows launch entry's executable (`\` or `/`, relative to the install dir).
    pub windows_exe: Option<String>,
    pub change_number: Option<u32>,
    /// Unix seconds.
    pub fetched_at: u64,
    /// The Windows launch entries, default first ([`AppInfo::launch_for`]'s order). Schema 2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch: Vec<LaunchSummary>,
    /// The platforms of the game's own depots (no DLC, no shared install). Schema 2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depots: Vec<DepotPlatform>,
}

/// One Windows `config/launch` entry as the cache keeps it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchSummary {
    /// PICS's index of the entry (`config/launch/<n>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    /// `\` or `/`, relative to the install dir, or a URL (`link2ea://…`).
    pub executable: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workingdir: Option<String>,
    /// `type` (`default`, `option1`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osarch: Option<u32>,
}

impl LaunchSummary {
    /// The strings a launcher marker is matched against (`launchers.toml` `pics_keys` and
    /// `not_if_pics_args`): the executable and the arguments.
    pub fn markers(&self) -> Vec<String> {
        std::iter::once(self.executable.clone())
            .chain(self.arguments.clone())
            .collect()
    }

    /// Whether the entry names a URL (`link2ea://…`) rather than a file: never launched as one.
    pub fn is_url(&self) -> bool {
        self.executable.contains("://")
    }
}

/// One depot's platform facts (`config/oslist`, `config/osarch`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepotPlatform {
    pub depot: u32,
    /// Empty = every OS.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub oslist: Vec<Platform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osarch: Option<u32>,
}

/// Whether PICS's depots show a Mac build that runs on this Mac (M4 WP-4.6 task 3): `Some(true)`
/// when a macOS depot is not 32-bit only, `Some(false)` when every macOS depot is 32-bit (macOS
/// has run no 32-bit program since 10.15, so the store's `mac` flag points at a dead build),
/// `None` when no depot names macOS (unknown: the store's flag stands).
pub fn mac_build_runs(depots: &[DepotPlatform]) -> Option<bool> {
    let mac: Vec<&DepotPlatform> = depots
        .iter()
        .filter(|d| d.oslist.contains(&Platform::MacOs))
        .collect();
    if mac.is_empty() {
        return None;
    }
    Some(mac.iter().any(|d| d.osarch != Some(32)))
}

/// Whether the depots an acf lists (`installed`) are a Windows build, by PICS's depot platforms
/// (M4 WP-4.6 review: `steam adopt` must not take a Steam for Mac or Linux library's titles):
/// `Some(true)` when one of them names Windows, `Some(false)` when none does and one names macOS
/// or Linux, `None` when PICS knows none of them or they name no OS (shared content).
pub fn windows_build_installed(depots: &[DepotPlatform], installed: &[u32]) -> Option<bool> {
    let os: Vec<&[Platform]> = depots
        .iter()
        .filter(|d| installed.contains(&d.depot) && !d.oslist.is_empty())
        .map(|d| d.oslist.as_slice())
        .collect();
    if os.iter().any(|o| o.contains(&Platform::Windows)) {
        Some(true)
    } else if os.is_empty() {
        None
    } else {
        Some(false)
    }
}

impl PicsSummary {
    /// The schema [`PicsSummary::of`] writes.
    pub const SCHEMA: u32 = 2;

    /// Whether the file has the schema-2 launch and depot facts (else they read as a miss).
    pub fn is_current(&self) -> bool {
        self.schema >= Self::SCHEMA
    }

    /// The Windows launch entries, or none for a schema-1 file (a miss: the next refresh fills it).
    pub fn launch_entries(&self) -> &[LaunchSummary] {
        if self.is_current() { &self.launch } else { &[] }
    }

    /// [`mac_build_runs`] over the cached depots; `None` for a schema-1 file.
    pub fn mac_build_runs(&self) -> Option<bool> {
        if self.is_current() {
            mac_build_runs(&self.depots)
        } else {
            None
        }
    }

    pub fn of(info: &AppInfo, now: u64) -> PicsSummary {
        PicsSummary {
            schema: Self::SCHEMA,
            appid: info.appid,
            name: info.name.clone(),
            oslist: info.oslist.clone(),
            installdir: info.installdir.clone(),
            buildids: info
                .branches
                .iter()
                .filter_map(|(b, i)| i.buildid.map(|id| (b.clone(), id)))
                .collect(),
            cloud: info.cloud || info.auto_cloud,
            auto_cloud: info.auto_cloud,
            windows_exe: info
                .launch_for(Platform::Windows)
                .first()
                .map(|l| l.executable.clone()),
            change_number: info.change_number,
            fetched_at: now,
            launch: info
                .launch_for(Platform::Windows)
                .into_iter()
                .map(|l| LaunchSummary {
                    index: l.index,
                    executable: l.executable.clone(),
                    arguments: l.arguments.clone(),
                    workingdir: l.workingdir.clone(),
                    kind: l.kind.clone(),
                    description: l.description.clone(),
                    osarch: l.osarch,
                })
                .collect(),
            depots: info
                .depots
                .iter()
                .filter(|d| d.dlcappid.is_none() && d.depot_from_app.is_none())
                .map(|d| DepotPlatform {
                    depot: d.depot,
                    oslist: d.oslist.clone(),
                    osarch: d.osarch,
                })
                .collect(),
        }
    }

    pub fn path(data: &std::path::Path, appid: u32) -> std::path::PathBuf {
        data.join("steam")
            .join("pics")
            .join(format!("{appid}.json"))
    }

    /// The cached summary (a damaged one reads as none: it is a cache).
    pub fn read(data: &std::path::Path, appid: u32) -> Option<PicsSummary> {
        crate::auth::account::read_json::<PicsSummary>(&Self::path(data, appid), "app info cache")
            .ok()
            .flatten()
            .filter(|s| s.appid == appid)
    }

    pub fn write(&self, data: &std::path::Path) -> Result<(), CoreError> {
        let b = serde_json::to_vec_pretty(self).map_err(|e| CoreError::internal(e.to_string()))?;
        crate::auth::account::write_atomic(&Self::path(data, self.appid), &b)
    }

    /// The build of `branch` (`public` when `None`).
    pub fn buildid(&self, branch: Option<&str>) -> Option<u32> {
        self.buildids
            .get(&branch.unwrap_or("public").to_ascii_lowercase())
            .copied()
    }
}

/// Parses an `oslist` value (`"windows,macos"`). Unknown tokens are ignored.
pub fn parse_oslist(s: &str) -> Vec<Platform> {
    let mut v: Vec<Platform> = s
        .split(',')
        .filter_map(|t| match t.trim().to_ascii_lowercase().as_str() {
            "windows" => Some(Platform::Windows),
            "macos" | "osx" => Some(Platform::MacOs),
            "linux" => Some(Platform::Linux),
            _ => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

fn opt_string(o: &Obj, k: &str) -> Option<String> {
    o.str(k)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

impl AppInfo {
    /// Reads the `appinfo` object of `appid` (the value under the `appinfo` key, or that key's
    /// parent: both are accepted).
    pub fn from_vdf(appid: u32, root: &Obj) -> Result<AppInfo, CoreError> {
        let a = root.obj("appinfo").unwrap_or(root);
        if let Some(id) = a.u32("appid")
            && id != appid
        {
            return Err(CoreError::integrity(format!(
                "PICS answered app {id} when app {appid} was asked for"
            )));
        }
        let common = a.obj("common");
        let config = a.obj("config");
        let mut branches = BTreeMap::new();
        let mut depots = Vec::new();
        if let Some(d) = a.obj("depots") {
            if let Some(b) = d.obj("branches") {
                for (name, v) in b.entries() {
                    let Some(bo) = v.as_obj() else { continue };
                    branches.insert(
                        name.to_ascii_lowercase(),
                        BranchInfo {
                            buildid: bo.u32("buildid"),
                            password_required: bo.u32("pwdrequired").unwrap_or(0) != 0,
                        },
                    );
                }
            }
            for (k, v) in d.entries() {
                let (Ok(depot), Some(dobj)) = (k.parse::<u32>(), v.as_obj()) else {
                    continue; // branches, baselanguages, overridescddb, …
                };
                depots.push(depot_info(depot, dobj));
            }
        }
        let mut launch = Vec::new();
        if let Some(l) = config.and_then(|c| c.obj("launch")) {
            for (k, v) in l.entries() {
                let Some(e) = v.as_obj() else { continue };
                let Some(executable) = opt_string(e, "executable") else {
                    continue;
                };
                let cfg = e.obj("config");
                launch.push(LaunchEntry {
                    index: k.trim().parse().ok(),
                    executable,
                    arguments: opt_string(e, "arguments"),
                    workingdir: opt_string(e, "workingdir"),
                    oslist: cfg
                        .and_then(|c| c.str("oslist"))
                        .map(|s| parse_oslist(&s))
                        .unwrap_or_default(),
                    osarch: cfg.and_then(|c| c.u32("osarch")),
                    kind: opt_string(e, "type").map(|s| s.to_ascii_lowercase()),
                    description: opt_string(e, "description"),
                });
            }
        }
        let ufs = a.obj("ufs");
        let auto_cloud = ufs
            .and_then(|u| u.obj("savefiles"))
            .is_some_and(|s| !s.is_empty());
        let cloud = auto_cloud
            || ufs.is_some_and(|u| {
                u.u64("quota").unwrap_or(0) > 0 || u.u64("maxnumfiles").unwrap_or(0) > 0
            });
        Ok(AppInfo {
            appid,
            name: common.and_then(|c| opt_string(c, "name")),
            kind: common
                .and_then(|c| opt_string(c, "type"))
                .map(|s| s.to_ascii_lowercase()),
            oslist: common
                .and_then(|c| c.str("oslist"))
                .map(|s| parse_oslist(&s))
                .unwrap_or_default(),
            installdir: config.and_then(|c| opt_string(c, "installdir")),
            branches,
            depots,
            launch,
            auto_cloud,
            cloud,
            change_number: a.u32("change_number"),
        })
    }

    /// The build id of `branch` (`public` when `None`).
    pub fn buildid(&self, branch: Option<&str>) -> Option<u32> {
        let b = branch.unwrap_or("public").to_ascii_lowercase();
        self.branches.get(&b).and_then(|b| b.buildid)
    }

    /// The launch entries for `platform`, default entries first.
    pub fn launch_for(&self, platform: Platform) -> Vec<&LaunchEntry> {
        let mut v: Vec<&LaunchEntry> = self
            .launch
            .iter()
            .filter(|l| l.oslist.is_empty() || l.oslist.contains(&platform))
            .collect();
        v.sort_by_key(|l| l.kind.as_deref() != Some("default"));
        v
    }
}

fn depot_info(depot: u32, d: &Obj) -> DepotInfo {
    let cfg = d.obj("config");
    let mut manifests = BTreeMap::new();
    let mut sizes = BTreeMap::new();
    if let Some(m) = d.obj("manifests") {
        for (branch, v) in m.entries() {
            let b = branch.to_ascii_lowercase();
            match v {
                // 2023+ layout: manifests/<branch>/{gid, size, download}
                Value::Obj(o) => {
                    if let Some(gid) = opt_string(o, "gid") {
                        manifests.insert(b.clone(), gid);
                    }
                    if let Some(s) = o.u64("size") {
                        sizes.insert(b, s);
                    }
                }
                // Older layout: manifests/<branch> = gid
                other => {
                    if let Some(gid) = other
                        .as_str()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                    {
                        manifests.insert(b, gid);
                    }
                }
            }
        }
    }
    let encrypted = d
        .obj("encryptedmanifests")
        .map(|e| e.entries().map(|(k, _)| k.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    DepotInfo {
        depot,
        name: opt_string(d, "name"),
        oslist: cfg
            .and_then(|c| c.str("oslist"))
            .map(|s| parse_oslist(&s))
            .unwrap_or_default(),
        osarch: cfg.and_then(|c| c.u32("osarch")),
        language: cfg
            .and_then(|c| opt_string(c, "language"))
            .map(|s| s.to_ascii_lowercase()),
        lowviolence: cfg.and_then(|c| c.u32("lowviolence")).unwrap_or(0) != 0,
        dlcappid: d.u32("dlcappid"),
        depot_from_app: d.u32("depotfromapp"),
        manifests,
        sizes,
        encrypted,
    }
}

/// One depot chosen for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedDepot {
    pub depot: u32,
    pub manifest: String,
    pub size: Option<u64>,
    pub dlcappid: Option<u32>,
}

/// Why a depot was left out (logged; the UI may show "Needs: …" for shared installs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    Os,
    Arch,
    Language,
    LowViolence,
    DlcNotRequested(u32),
    /// Its manifest belongs to another app (a redistributable; §12.2 step 6 "Dependencies").
    SharedInstall(u32),
    NoManifestForBranch,
    EncryptedBranch,
}

/// The depots of `info` that make the requested build, DepotDownloader 3.4.0's way.
pub struct Selection {
    pub depots: Vec<SelectedDepot>,
    pub skipped: Vec<(u32, Skipped)>,
}

/// `osarch` for a CPU arch (`64` for x86_64 and arm64, `32` for x86).
pub fn steam_arch(arch: CpuArch) -> u32 {
    match arch {
        CpuArch::X86 => 32,
        CpuArch::X86_64 | CpuArch::Arm64 => 64,
    }
}

/// Picks depots for `platform`/`arch`/`language`/`branch` and the requested DLC.
pub fn select_depots(
    info: &AppInfo,
    platform: Platform,
    arch: CpuArch,
    language: &str,
    branch: Option<&str>,
    dlc: &[u32],
) -> Result<Selection, CoreError> {
    let branch = branch.unwrap_or("public").to_ascii_lowercase();
    if branch != "public"
        && info
            .branches
            .get(&branch)
            .is_some_and(|b| b.password_required)
    {
        return Err(CoreError::unsupported(format!(
            "branch {branch:?} of app {} needs a password; jmac does not handle beta passwords",
            info.appid
        )));
    }
    if branch != "public" && !info.branches.contains_key(&branch) {
        return Err(CoreError::not_found(format!(
            "app {} has no branch {branch:?}",
            info.appid
        )));
    }
    let lang = language.to_ascii_lowercase();
    let want_arch = steam_arch(arch);
    let mut depots = Vec::new();
    let mut skipped = Vec::new();
    for d in &info.depots {
        let why = if !d.oslist.is_empty() && !d.oslist.contains(&platform) {
            Some(Skipped::Os)
        } else if d.osarch.is_some_and(|a| a != want_arch) {
            Some(Skipped::Arch)
        } else if d.language.as_deref().is_some_and(|l| l != lang) {
            Some(Skipped::Language)
        } else if d.lowviolence {
            Some(Skipped::LowViolence)
        } else if let Some(dlc_id) = d.dlcappid.filter(|id| !dlc.contains(id)) {
            Some(Skipped::DlcNotRequested(dlc_id))
        } else if let Some(other) = d
            .depot_from_app
            .filter(|_| !d.manifests.contains_key(&branch))
        {
            Some(Skipped::SharedInstall(other))
        } else if d.encrypted.contains(&branch) && !d.manifests.contains_key(&branch) {
            Some(Skipped::EncryptedBranch)
        } else if !d.manifests.contains_key(&branch) {
            Some(Skipped::NoManifestForBranch)
        } else {
            None
        };
        match why {
            Some(w) => skipped.push((d.depot, w)),
            None => depots.push(SelectedDepot {
                depot: d.depot,
                manifest: d.manifests[&branch].clone(),
                size: d.sizes.get(&branch).copied(),
                dlcappid: d.dlcappid,
            }),
        }
    }
    if depots.is_empty() {
        return Err(CoreError::not_found(format!(
            "app {} has no {} depot for {} ({} skipped)",
            info.appid,
            platform.as_str(),
            arch.as_str(),
            skipped.len()
        )));
    }
    Ok(Selection { depots, skipped })
}

#[cfg(test)]
pub(crate) mod tests;
