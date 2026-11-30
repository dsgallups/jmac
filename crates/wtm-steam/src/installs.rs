//! What wintomac knows about an installed Steam app beyond its `appmanifest_<id>.acf`
//! (ARCHITECTURE §12.2 steps 6–11, 14): the install record, the update badge, the interrupted-
//! write marker that offers `SteamVerify`, and uninstall.
//!
//! - **The acf is the truth** about whether an app is installed (§5 rule 1, filesystem first).
//!   The record `$DATA/steam/installs/<appid>.json` holds what the acf has no field for: the
//!   downloader that installed the app (**update ownership**, §12.2 step 11: the downloader that
//!   installed a game owns its updates), the request (`language`, `branch`, `dlc`, which an update
//!   repeats unless the caller says otherwise), the pre-download scan, the PICS Cloud facts, the
//!   dependencies stage's result, the launch entry. No secret is in it; it may be lost (the next
//!   install or update writes it again).
//! - **Interrupted writes.** A job that writes an app's files marks the record first and clears
//!   the mark when it finishes, under `locks/steamapp-<id>.lock`. A mark found while that lock is
//!   free means the job died (a crash, an unclean shutdown): the game page offers Verify files.
//! - **Uninstall** removes the acf, the record and the steamroom delta state of the app's depots
//!   and, with `delete_files`, the install folder `steamapps/common/<installdir>` (only that
//!   folder, never a path the acf could point elsewhere: `installdir` must be one component and
//!   the folder may not be a symlink). The game's prefix and saves are not touched.

use crate::acf::AppManifest;
use crate::auth::account::{read_json, write_atomic};
use crate::cloud::CloudFacts;
use crate::download::AppLock;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wtm_model::{CoreError, DownloaderKind, DrmKind};

/// `$DATA/steam/installs`.
pub fn dir(data: &Path) -> PathBuf {
    data.join("steam").join("installs")
}

/// `$DATA/steam/installs/<appid>.json`.
pub fn path(data: &Path, appid: u32) -> PathBuf {
    dir(data).join(format!("{appid}.json"))
}

/// The pre-download scan's findings (§10.1) as the record keeps them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreScan {
    /// `DrmKind::key()` (`steamworks`, `unknown`, `third-party-launcher:<id>`, …).
    pub drm: String,
    pub launcher: Option<String>,
    pub anticheat: Option<String>,
    /// `catalog/redists.toml` ids (and `unknown:<path>`) the depot ships.
    pub redists: Vec<String>,
    /// The pre-download routing (§12.2 step 8): `true` = the Steam prefix.
    pub needs_steam_client: bool,
}

impl PreScan {
    /// The routing a manifest-only scan gives (§12.2 step 8): `steam_api*` → the Steam prefix.
    /// An `unknown` DRM (no `steam_api`, SteamStub not ruled out before the bytes are there) is
    /// most likely DRM-free; the install-time scan of the real exe decides for good (the
    /// library's routing, which also sees a `.bind` section).
    pub fn routes_to_steam(drm: &DrmKind) -> bool {
        drm.needs_steam_client()
    }
}

/// The dependencies stage's result for the record (§12.2 step 6).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepsState {
    /// The prefix the steps ran in (`g-…`, `steam-…`); `None` = not run yet.
    pub prefix: Option<String>,
    /// The ids of the stage's allowlisted steps: what that prefix's `AppliedState.redists` must
    /// keep for the stage to count as done ([`DepsState::due_in`]).
    #[serde(default)]
    pub steps: Vec<String>,
    /// `needs-redist:<name>` flags ("Needs: <name>" on the game page).
    pub needs: Vec<String>,
    /// Steps that timed out or could not start (they run again next time).
    pub retry: Vec<String>,
    /// Why the stage did not run (the target prefix does not exist yet, …).
    pub pending: Option<String>,
}

impl DepsState {
    /// Whether the stage still has work in the prefix `target`, whose `AppliedState.redists` is
    /// `applied`: it waits or has steps to retry, the title now runs in another prefix (a DRM
    /// reroute, a new runtime), or the prefix lost a step (`prefix reset`, `steam client rebuild`,
    /// a rollback; §9.6 calls the Steam prefix disposable, so the record alone proves nothing).
    /// Metadata only, no Wine. A `needs` flag is checked again only when the stage runs.
    pub fn due_in(&self, target: &str, applied: &BTreeSet<String>) -> bool {
        self.pending.is_some()
            || !self.retry.is_empty()
            || self.prefix.as_deref().is_some_and(|p| p != target)
            || self.steps.iter().any(|id| !applied.contains(id))
    }
}

/// A job writing the app's files right now (or one that died doing so).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteMark {
    /// `install`, `update`, `verify`.
    pub job: String,
    /// Unix seconds.
    pub since: u64,
}

/// The install record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRecord {
    pub schema: u32,
    pub appid: u32,
    /// Update ownership (§12.2 step 11).
    pub downloader: DownloaderKind,
    pub language: String,
    /// `None` = public.
    pub branch: Option<String>,
    /// The DLC appids the request resolved to.
    pub dlc: Vec<u32>,
    /// The request was every owned DLC, so an update resolves it again and takes new DLC;
    /// `false` = exactly `dlc`.
    #[serde(default)]
    pub dlc_all: bool,
    /// The installed build (the acf's `buildid`).
    pub buildid: u32,
    /// `steamapps/common/<installdir>`.
    pub installdir: String,
    #[serde(default)]
    pub scan: Option<PreScan>,
    #[serde(default)]
    pub cloud: CloudFacts,
    #[serde(default)]
    pub deps: DepsState,
    /// The Windows launch entry PICS names (`config/launch`), relative to the install folder.
    #[serde(default)]
    pub entry: Option<String>,
    /// The library folder it is installed in (`steam/libraries.toml` id, M4 contracts A9); `None`
    /// in a record written before M4, which is the default folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    /// The third-party launcher a session found the title handing off to (M4 task 10: a
    /// `NeedsLauncher`/`LauncherHandoff` outcome), for the `needs-launcher:<id>` flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_launcher: Option<String>,
    #[serde(default)]
    pub writing: Option<WriteMark>,
    /// Unix seconds.
    pub installed_at: u64,
    pub updated_at: u64,
}

impl InstallRecord {
    pub const SCHEMA: u32 = 1;

    /// A fresh record for a new install.
    pub fn new(
        appid: u32,
        downloader: DownloaderKind,
        language: &str,
        branch: Option<&str>,
        installdir: &str,
        now: u64,
    ) -> InstallRecord {
        InstallRecord {
            schema: Self::SCHEMA,
            appid,
            downloader,
            language: language.to_owned(),
            branch: branch.map(str::to_owned),
            dlc: Vec::new(),
            dlc_all: false,
            buildid: 0,
            installdir: installdir.to_owned(),
            scan: None,
            cloud: CloudFacts::default(),
            deps: DepsState::default(),
            entry: None,
            library: None,
            handoff_launcher: None,
            writing: None,
            installed_at: now,
            updated_at: now,
        }
    }

    pub fn read(data: &Path, appid: u32) -> Result<Option<InstallRecord>, CoreError> {
        let r: Option<InstallRecord> = read_json(&path(data, appid), "install record")?;
        match r {
            Some(r) if r.appid != appid => Err(CoreError::integrity(format!(
                "{} names app {}",
                path(data, appid).display(),
                r.appid
            ))),
            other => Ok(other),
        }
    }

    pub fn write(&self, data: &Path) -> Result<(), CoreError> {
        let b = serde_json::to_vec_pretty(self).map_err(|e| CoreError::internal(e.to_string()))?;
        write_atomic(&path(data, self.appid), &b)
    }

    /// Removes the record; `Ok(false)` when there was none.
    pub fn remove(data: &Path, appid: u32) -> Result<bool, CoreError> {
        remove_file(&path(data, appid))
    }

    /// Marks a write of the app's files as started (the caller holds the app lock).
    pub fn mark_writing(&mut self, job: &str, now: u64) {
        self.writing = Some(WriteMark {
            job: job.to_owned(),
            since: now,
        });
    }

    /// The downloader that owns this app's updates; another one is refused (§12.2 step 11),
    /// unless the user reinstalls with it on purpose.
    pub fn check_owner(&self, asked: DownloaderKind) -> Result<(), CoreError> {
        if asked == self.downloader {
            return Ok(());
        }
        Err(CoreError::conflict(format!(
            "app {} was installed with {}, which owns its updates; uninstall it first to switch \
             to {}",
            self.appid,
            self.downloader.key(),
            asked.key()
        )))
    }
}

fn remove_file(p: &Path) -> Result<bool, CoreError> {
    match std::fs::remove_file(p) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(
            CoreError::internal(format!("cannot remove {}", p.display()))
                .with_detail(e.to_string()),
        ),
    }
}

/// Whether a write of `appid`'s files was interrupted: the record carries a mark but nobody
/// holds the app lock (the writer died). A write in progress elsewhere holds the lock.
pub fn interrupted(data: &Path, appid: u32) -> Result<bool, CoreError> {
    let Some(r) = InstallRecord::read(data, appid)? else {
        return Ok(false);
    };
    if r.writing.is_none() {
        return Ok(false);
    }
    match AppLock::try_acquire(data, appid) {
        Ok(_free) => Ok(true),
        Err(e) if e.kind == wtm_model::ErrorKind::Busy => Ok(false),
        Err(e) => Err(e),
    }
}

/// The "Update" badge (§12.2 step 11): PICS names a newer build of the installed branch than the
/// acf. `0` (unknown) on either side never shows the badge.
pub fn update_available(installed_buildid: u32, pics_buildid: Option<u32>) -> bool {
    matches!(pics_buildid, Some(p) if installed_buildid != 0 && p != 0 && p > installed_buildid)
}

/// How deep [`exe_files`] looks below the install folder.
pub const EXE_MAX_DEPTH: usize = 8;
/// At most this many exes are listed (a title's own handful plus redistributables; the floor
/// keys every one by file name, so more than this is noise).
pub const EXE_MAX: usize = 256;
/// At most this many directory entries are read (a 100k-file title stops here, not in a stall).
pub const EXE_MAX_VISITED: usize = 100_000;

/// Every `.exe` file under an install folder, for the per-exe AppDefaults floor (M4 WP-4.6 task
/// 13; research 09 §1 "Layer 1"): paths relative to `root` with `/`, sorted. The name match is
/// case-insensitive; symbolic links are never followed (an install folder's link could point
/// anywhere on the Mac); the walk is bounded by [`EXE_MAX_DEPTH`], [`EXE_MAX`] and
/// [`EXE_MAX_VISITED`]. A folder that cannot be read lists nothing.
pub fn exe_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut visited = 0usize;
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            visited += 1;
            if visited > EXE_MAX_VISITED || out.len() >= EXE_MAX {
                out.sort();
                return out;
            }
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            let child = if rel.is_empty() {
                name.to_owned()
            } else {
                format!("{rel}/{name}")
            };
            if ft.is_dir() {
                if depth + 1 < EXE_MAX_DEPTH {
                    stack.push((e.path(), child, depth + 1));
                }
            } else if ft.is_file()
                && name.len() > 4
                && name
                    .get(name.len() - 4..)
                    .is_some_and(|x| x.eq_ignore_ascii_case(".exe"))
            {
                out.push(child);
            }
        }
    }
    out.sort();
    out
}

/// What [`uninstall`] removed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UninstallReport {
    pub acf: bool,
    pub files: bool,
    pub record: bool,
    /// steamroom delta state files removed (`steamroom/depots/<depot>.json`).
    pub depot_state: u32,
}

/// `installdir` as one safe path component.
pub fn safe_installdir(installdir: &str) -> bool {
    !installdir.is_empty()
        && installdir != "."
        && installdir != ".."
        && !installdir.contains('/')
        && !installdir.contains('\\')
        && !installdir.contains('\0')
}

/// Uninstalls `appid` from the library folder `steamapps` (the caller holds the app lock).
/// `steamroom_state` is the account's `steamroom/` folder, whose per-depot file lists would
/// otherwise make a later download into the same folder treat deleted files as a delta.
pub fn uninstall(
    data: &Path,
    steamapps: &Path,
    appid: u32,
    delete_files: bool,
    steamroom_state: Option<&Path>,
) -> Result<UninstallReport, CoreError> {
    let m = AppManifest::read_from(steamapps, appid)?;
    let rec = InstallRecord::read(data, appid).ok().flatten();
    if m.is_none() && rec.is_none() {
        return Err(CoreError::not_found(format!(
            "app {appid} is not installed"
        )));
    }
    let installdir = m
        .as_ref()
        .map(|m| m.installdir.clone())
        .or_else(|| rec.as_ref().map(|r| r.installdir.clone()));
    let mut r = remove_copy(steamapps, appid, installdir.as_deref(), delete_files)?;
    if delete_files
        && installdir.is_some()
        && let (Some(state), Some(m)) = (steamroom_state, &m)
    {
        r.depot_state = forget_depot_state(state, m)?;
    }
    r.record = InstallRecord::remove(data, appid)?;
    Ok(r)
}

/// Removes one copy of `appid`, the one in the library folder `steamapps` (decision 28: an extra
/// copy, or the copy that played when another remains): its acf and, with `delete_files`, its
/// `common/<installdir>`. The install record and the steamroom state stay (the caller holds the
/// app lock and decides what the record names next). `NotFound` when that folder has no acf of
/// `appid`.
pub fn uninstall_copy(
    steamapps: &Path,
    appid: u32,
    delete_files: bool,
) -> Result<UninstallReport, CoreError> {
    let m = AppManifest::read_from(steamapps, appid)?.ok_or_else(|| {
        CoreError::not_found(format!(
            "app {appid} has no copy in {}",
            steamapps.display()
        ))
    })?;
    remove_copy(steamapps, appid, Some(&m.installdir), delete_files)
}

/// Forgets the steamroom delta state of `m`'s depots (`<state>/depots/<depot>.json`); how many
/// files were removed.
pub fn forget_depot_state(state: &Path, m: &AppManifest) -> Result<u32, CoreError> {
    let mut n = 0;
    for d in &m.installed_depots {
        if remove_file(&state.join("depots").join(format!("{}.json", d.depot)))? {
            n += 1;
        }
    }
    Ok(n)
}

/// The acf of `appid` in `steamapps` and, with `delete_files`, `common/<installdir>` (never a
/// symbolic link, never a path that is not one safe component).
fn remove_copy(
    steamapps: &Path,
    appid: u32,
    installdir: Option<&str>,
    delete_files: bool,
) -> Result<UninstallReport, CoreError> {
    let mut r = UninstallReport::default();
    if delete_files && let Some(dir) = installdir {
        if !safe_installdir(dir) {
            return Err(CoreError::integrity(format!(
                "app {appid}'s app manifest names the install folder {dir:?}; nothing deleted"
            )));
        }
        let folder = steamapps.join("common").join(dir);
        match std::fs::symlink_metadata(&folder) {
            Ok(md) if md.file_type().is_symlink() => {
                return Err(CoreError::integrity(format!(
                    "{} is a symbolic link; nothing deleted",
                    folder.display()
                )));
            }
            Ok(md) if md.is_dir() => {
                std::fs::remove_dir_all(&folder).map_err(|e| {
                    CoreError::internal(format!("cannot delete {}", folder.display()))
                        .with_detail(e.to_string())
                })?;
                r.files = true;
            }
            Ok(_) => {
                return Err(CoreError::integrity(format!(
                    "{} is not a folder; nothing deleted",
                    folder.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(
                    CoreError::internal(format!("cannot read {}", folder.display()))
                        .with_detail(e.to_string()),
                );
            }
        }
    }
    r.acf = remove_file(&steamapps.join(AppManifest::file_name(appid)))?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acf::{AcfInput, AppManifest};
    use wtm_model::{Bytes, DepotResult, ErrorKind, InstalledDepot};

    fn installed(data: &Path, appid: u32, dir: &str) -> PathBuf {
        let steamapps = data.join("steam/library/steamapps");
        let folder = steamapps.join("common").join(dir);
        std::fs::create_dir_all(folder.join("Data")).unwrap();
        std::fs::write(folder.join("Game.exe"), b"MZ").unwrap();
        std::fs::write(folder.join("Data/level.pak"), b"x").unwrap();
        let m = AppManifest::from_install(
            &DepotResult {
                appid,
                buildid: Some(100),
                installed_depots: vec![InstalledDepot {
                    depot: appid + 1,
                    manifest: "123".into(),
                    size: Bytes(3),
                }],
                bytes_downloaded: Bytes(3),
                files: None,
            },
            &AcfInput {
                name: "Game",
                installdir: dir,
                buildid: 100,
                owner: None,
                language: "english",
                now_unix: 1,
            },
        )
        .unwrap();
        m.write_to(&steamapps).unwrap();
        steamapps
    }

    #[test]
    fn installs_record_round_trip_owner_and_damage() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        assert_eq!(InstallRecord::read(data, 10).unwrap(), None);
        let mut r = InstallRecord::new(
            10,
            DownloaderKind::Steamroom,
            "german",
            Some("beta"),
            "Game",
            5,
        );
        r.dlc = vec![11];
        r.cloud = CloudFacts {
            enabled: true,
            auto_cloud: false,
        };
        r.deps.needs = vec!["needs-redist:openal-2.0.7".into()];
        r.write(data).unwrap();
        assert_eq!(InstallRecord::read(data, 10).unwrap(), Some(r.clone()));
        assert!(r.check_owner(DownloaderKind::Steamroom).is_ok());
        let e = r.check_owner(DownloaderKind::DepotDownloader).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Conflict);
        assert!(e.message.contains("steamroom"), "{e:?}");
        // A record under another app's name is refused; a damaged one is Integrity.
        std::fs::copy(path(data, 10), path(data, 20)).unwrap();
        assert_eq!(
            InstallRecord::read(data, 20).unwrap_err().kind,
            ErrorKind::Integrity
        );
        std::fs::write(path(data, 10), "{").unwrap();
        assert_eq!(
            InstallRecord::read(data, 10).unwrap_err().kind,
            ErrorKind::Integrity
        );
        assert!(InstallRecord::remove(data, 10).unwrap());
        assert!(!InstallRecord::remove(data, 10).unwrap());
    }

    #[test]
    fn installs_deps_are_due_when_the_prefix_lost_what_the_record_says() {
        let done = DepsState {
            prefix: Some("g-x-67e29fb3".into()),
            steps: vec!["vcrun2022-x64".into(), "directx-jun2010".into()],
            needs: vec!["needs-redist:openal-2.0.7".into()],
            ..DepsState::default()
        };
        let both: BTreeSet<String> = done.steps.iter().cloned().collect();
        let t = "g-x-67e29fb3";
        assert!(!done.due_in(t, &both), "done, and the prefix agrees");
        // `prefix reset`, `steam client rebuild`, a prefix deleted: nothing or less applied.
        assert!(done.due_in(t, &BTreeSet::new()));
        let one: BTreeSet<String> = ["vcrun2022-x64".to_owned()].into();
        assert!(done.due_in(t, &one));
        // A reroute or a new runtime's prefix (the id carries rt8), even if it has the steps.
        assert!(done.due_in("steam-local-67e29fb3", &both));
        assert!(done.due_in("g-x-aaaaaaaa", &both));
        // What the record itself says is left.
        let waiting = DepsState {
            pending: Some("in use".into()),
            ..done.clone()
        };
        assert!(waiting.due_in(t, &both));
        let retry = DepsState {
            retry: vec!["directx-jun2010".into()],
            ..done.clone()
        };
        assert!(retry.due_in(t, &both));
        // A depot with no redistributables never needs a prefix.
        assert!(!DepsState::default().due_in(t, &BTreeSet::new()));
    }

    #[test]
    fn installs_interrupted_write_offers_verify_only_when_nobody_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let mut r = InstallRecord::new(10, DownloaderKind::Steamroom, "english", None, "G", 1);
        r.write(data).unwrap();
        assert!(!interrupted(data, 10).unwrap(), "no mark");
        r.mark_writing("install", 2);
        r.write(data).unwrap();
        {
            let _writer = AppLock::try_acquire(data, 10).unwrap();
            assert!(
                !interrupted(data, 10).unwrap(),
                "a live writer holds the lock"
            );
        }
        assert!(interrupted(data, 10).unwrap(), "the writer died");
        assert!(!interrupted(data, 99).unwrap(), "no record");
    }

    /// Decision 28: removing one copy touches only that folder's acf (and, with `delete_files`,
    /// its `common/<installdir>`); the install record and the steamroom state stay. A folder with
    /// no acf of the app is `NotFound` and nothing changes.
    #[test]
    fn installs_uninstall_copy_keeps_the_record_and_the_steamroom_state() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let steamapps = installed(data, 10, "Game");
        let r = InstallRecord::new(10, DownloaderKind::Steamroom, "english", None, "Game", 1);
        r.write(data).unwrap();
        let state = data.join("steamroom");
        std::fs::create_dir_all(state.join("depots")).unwrap();
        std::fs::write(state.join("depots/11.json"), b"{}").unwrap();

        let empty = data.join("other/steamapps");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            uninstall_copy(&empty, 10, true).unwrap_err().kind,
            ErrorKind::NotFound
        );

        let rep = uninstall_copy(&steamapps, 10, false).unwrap();
        assert!(rep.acf && !rep.files && !rep.record && rep.depot_state == 0);
        assert!(
            steamapps.join("common/Game/Game.exe").is_file(),
            "files kept"
        );
        let steamapps = installed(data, 10, "Game");
        let rep = uninstall_copy(&steamapps, 10, true).unwrap();
        assert!(rep.acf && rep.files && !rep.record);
        assert!(!steamapps.join("common/Game").exists());
        assert!(steamapps.join("common").is_dir());
        assert_eq!(
            InstallRecord::read(data, 10).unwrap(),
            Some(r),
            "record kept"
        );
        assert!(state.join("depots/11.json").is_file(), "state kept");
    }

    #[test]
    fn installs_update_badge_needs_a_newer_known_build() {
        assert!(update_available(100, Some(101)));
        assert!(!update_available(100, Some(100)));
        assert!(!update_available(100, Some(99)));
        assert!(!update_available(100, None));
        assert!(!update_available(0, Some(101)));
        assert!(!update_available(100, Some(0)));
    }

    #[test]
    fn installs_uninstall_keeps_files_unless_asked_and_never_leaves_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let steamapps = installed(data, 10, "Game");
        let state = data.join("steam/accounts/abcd1234/steamroom");
        std::fs::create_dir_all(state.join("depots")).unwrap();
        std::fs::write(state.join("depots/11.json"), "{}").unwrap();
        InstallRecord::new(10, DownloaderKind::Steamroom, "english", None, "Game", 1)
            .write(data)
            .unwrap();

        let r = uninstall(data, &steamapps, 10, false, Some(&state)).unwrap();
        assert_eq!(
            r,
            UninstallReport {
                acf: true,
                files: false,
                record: true,
                depot_state: 0
            }
        );
        assert!(
            steamapps.join("common/Game/Game.exe").is_file(),
            "files kept"
        );
        assert!(state.join("depots/11.json").is_file());
        assert_eq!(
            uninstall(data, &steamapps, 10, true, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound,
            "nothing left to uninstall"
        );

        let steamapps = installed(data, 10, "Game");
        let r = uninstall(data, &steamapps, 10, true, Some(&state)).unwrap();
        assert!(r.acf && r.files && r.depot_state == 1, "{r:?}");
        assert!(!steamapps.join("common/Game").exists());
        assert!(
            steamapps.join("common").is_dir(),
            "only the game's folder goes"
        );

        // An acf that points outside its folder, or a folder that is a link, deletes nothing.
        let steamapps = installed(data, 30, "Thirty");
        let outside = data.join("keep");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious"), b"!").unwrap();
        std::fs::remove_dir_all(steamapps.join("common/Thirty")).unwrap();
        std::os::unix::fs::symlink(&outside, steamapps.join("common/Thirty")).unwrap();
        let e = uninstall(data, &steamapps, 30, true, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Integrity);
        assert!(outside.join("precious").is_file());
        assert!(
            steamapps.join(AppManifest::file_name(30)).is_file(),
            "acf kept on refusal"
        );
        let text = std::fs::read_to_string(steamapps.join(AppManifest::file_name(30)))
            .unwrap()
            .replace("\"Thirty\"", "\"..\"");
        std::fs::write(steamapps.join(AppManifest::file_name(30)), text).unwrap();
        // `..` is refused by the acf reader or by the check here; either way nothing is deleted.
        assert!(uninstall(data, &steamapps, 30, true, None).is_err());
        assert!(outside.join("precious").is_file());
        assert!(
            !safe_installdir("a\\b") && !safe_installdir("") && safe_installdir("Fallout Shelter")
        );
    }

    #[test]
    fn installs_exe_files_lists_every_exe_without_following_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Game");
        for f in [
            "Game.exe",
            "bin/win64/Launcher.EXE",
            "_CommonRedist/vcredist/2019/VC_redist.x64.exe",
            "data/readme.txt",
            "data/not-an.exe.txt",
            "a/b/c/d/e/f/g/h/i/too-deep.exe",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"MZ").unwrap();
        }
        std::fs::create_dir_all(root.join("dir.exe")).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("Elsewhere.exe"), b"MZ").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        std::os::unix::fs::symlink(outside.join("Elsewhere.exe"), root.join("Link.exe")).unwrap();
        assert_eq!(
            exe_files(&root),
            [
                "Game.exe",
                "_CommonRedist/vcredist/2019/VC_redist.x64.exe",
                "bin/win64/Launcher.EXE",
            ]
        );
        assert!(exe_files(&tmp.path().join("missing")).is_empty());
    }
}
