//! Finding the user's GPTK DMG (§8.4 step 2) and mounting it read-only (steps 3 and 7).
//!
//! wintomac never downloads it (hard rule 2): the user fetches it from Apple with their own
//! account; this module only looks in a folder they own (`~/Downloads`) or at the path they pick.

use crate::proc::{self, ToolError};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Where `hdiutil` lives (an absolute path: no `PATH` lookup).
pub const HDIUTIL: &str = "/usr/bin/hdiutil";
/// Attach and detach deadlines: a 25 MB image verifies in seconds; a stuck helper must not hang
/// the job.
pub const ATTACH_DEADLINE: Duration = Duration::from_secs(120);
pub const DETACH_DEADLINE: Duration = Duration::from_secs(60);

/// File-name prefixes Apple uses for the evaluation environment and the full toolkit.
pub const DMG_PREFIXES: [&str; 2] = [
    "Evaluation_environment_for_Windows_games_",
    "Game_Porting_Toolkit_",
];

/// A GPTK DMG found in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmgFound {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub modified: SystemTime,
}

/// The GPTK version a DMG's name carries (`Evaluation_environment_for_Windows_games_3.0.dmg` →
/// `3.0`; `…_4.0_beta_3.dmg` → `4.0_beta_3`).
pub fn version_from_name(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".dmg")?;
    let v = DMG_PREFIXES.iter().find_map(|p| stem.strip_prefix(p))?;
    // A browser's duplicate suffix (`… (1)`) is not part of the version.
    let v = v.split(" (").next().unwrap_or(v).trim();
    (!v.is_empty()).then(|| v.to_owned())
}

/// GPTK DMGs directly in `dir` (not recursive), newest first. A missing folder has none.
pub fn find_dmgs(dir: &Path) -> Vec<DmgFound> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<DmgFound> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            version_from_name(&name)?;
            let m = e.metadata().ok().filter(fs::Metadata::is_file)?;
            Some(DmgFound {
                path: e.path(),
                name,
                size: m.len(),
                modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.name.cmp(&b.name)));
    out
}

/// Why a DMG could not be mounted or unmounted.
#[derive(Debug, thiserror::Error)]
pub enum MountError {
    #[error("hdiutil attach failed: {0}")]
    Attach(String),
    #[error("hdiutil detach failed: {0}")]
    Detach(String),
    #[error(transparent)]
    Tool(#[from] ToolError),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// A read-only mount; detached (forcibly if it must) when dropped.
#[derive(Debug)]
pub struct Mounted {
    point: PathBuf,
    attached: bool,
}

impl Mounted {
    /// `hdiutil attach -readonly -nobrowse -noautoopen -mountpoint <point>` (no Finder window;
    /// stdin is closed, so a DMG that asks for a licence agreement fails instead of waiting).
    /// `point` must not exist yet; it is created and removed again on detach.
    pub fn attach(dmg: &Path, point: &Path) -> Result<Mounted, MountError> {
        fs::create_dir_all(point).map_err(|source| MountError::Io {
            path: point.to_path_buf(),
            source,
        })?;
        let mut m = Mounted {
            point: point.to_path_buf(),
            attached: false,
        };
        let out = proc::run(
            Path::new(HDIUTIL),
            &[
                OsStr::new("attach"),
                OsStr::new("-readonly"),
                OsStr::new("-nobrowse"),
                OsStr::new("-noautoopen"),
                OsStr::new("-mountpoint"),
                point.as_os_str(),
                dmg.as_os_str(),
            ],
            ATTACH_DEADLINE,
        );
        // Whatever happened, a later drop must try to detach: a timed-out attach can still
        // complete in the background.
        m.attached = true;
        let out = out?;
        if !out.success {
            let msg = format!("{} {}", out.stdout.trim(), out.stderr.trim());
            // Nothing is mounted: let drop only clean up the directory.
            m.attached = is_mounted(point);
            return Err(MountError::Attach(msg.trim().to_owned()));
        }
        Ok(m)
    }

    pub fn point(&self) -> &Path {
        &self.point
    }

    /// Detaches: `hdiutil detach`, then `-force` if the first try fails; removes the mount point.
    pub fn detach(mut self) -> Result<(), MountError> {
        self.detach_inner()
    }

    fn detach_inner(&mut self) -> Result<(), MountError> {
        let mut result = Ok(());
        if self.attached {
            let detach = |force: bool| {
                let mut args = vec![OsStr::new("detach")];
                if force {
                    args.push(OsStr::new("-force"));
                }
                args.push(self.point.as_os_str());
                proc::run(Path::new(HDIUTIL), &args, DETACH_DEADLINE)
            };
            let first = detach(false);
            if !matches!(&first, Ok(o) if o.success) && is_mounted(&self.point) {
                result = match detach(true) {
                    Ok(o) if o.success => Ok(()),
                    Ok(o) => Err(MountError::Detach(o.stderr.trim().to_owned())),
                    Err(e) => Err(e.into()),
                };
            }
            self.attached = is_mounted(&self.point);
        }
        if !self.attached {
            let _ = fs::remove_dir(&self.point);
        }
        result
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = self.detach_inner();
    }
}

/// Whether something is mounted at `point` (its device differs from its parent's).
pub fn is_mounted(point: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(p), Some(parent)) = (fs::metadata(point), point.parent()) else {
        return false;
    };
    fs::metadata(parent).is_ok_and(|q| q.dev() != p.dev())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_from_names() {
        assert_eq!(
            version_from_name("Evaluation_environment_for_Windows_games_3.0.dmg").as_deref(),
            Some("3.0")
        );
        assert_eq!(
            version_from_name("Evaluation_environment_for_Windows_games_4.0_beta_3 (1).dmg")
                .as_deref(),
            Some("4.0_beta_3")
        );
        assert_eq!(
            version_from_name("Game_Porting_Toolkit_2.1.dmg").as_deref(),
            Some("2.1")
        );
        assert_eq!(
            version_from_name("Evaluation_environment_for_Windows_games_.dmg"),
            None
        );
        assert_eq!(version_from_name("Steam.dmg"), None);
        assert_eq!(version_from_name("Game_Porting_Toolkit_2.1.zip"), None);
    }

    #[test]
    fn finds_only_gptk_dmgs_newest_first() {
        let d = tempfile::tempdir().unwrap();
        for (name, age) in [
            ("Evaluation_environment_for_Windows_games_3.0.dmg", 100u64),
            ("Game_Porting_Toolkit_2.1.dmg", 10),
            ("Other.dmg", 0),
        ] {
            let p = d.path().join(name);
            fs::write(&p, b"x").unwrap();
            let t = SystemTime::now() - Duration::from_secs(age);
            fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        fs::create_dir(d.path().join("Game_Porting_Toolkit_9.dmg")).unwrap();
        let names: Vec<String> = find_dmgs(d.path()).into_iter().map(|f| f.name).collect();
        assert_eq!(
            names,
            [
                "Game_Porting_Toolkit_2.1.dmg",
                "Evaluation_environment_for_Windows_games_3.0.dmg"
            ]
        );
        assert!(find_dmgs(&d.path().join("missing")).is_empty());
        assert!(!is_mounted(d.path()));
    }
}
