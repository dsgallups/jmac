//! Where the Steam prefix comes from (ARCHITECTURE §9.6, §12.2 step 9.1 "Clone a cx template").
//!
//! The client host never builds templates or creates prefixes itself: that is `wtm-prefix`'s
//! (WP-1.2). It asks a [`SteamPrefixSource`] for the prefix, so the core decides its id, role,
//! runtime and template:
//!
//! - the user's Steam prefix `steam-<acct8>-<rt8>` on the Steam lane, `drives = Open`;
//! - `--scratch`: a throwaway `s-steam-<rt8>` that never touches the user's.
//!
//! [`ClonePrefixSource`] is the M1 stand-in: an APFS clone (`cp -c -R`) of a template's `pfx`,
//! with `wintomac-prefix.toml` written last as the commit marker (§5 rule 3). At the WP-1.2 sync
//! step the core switches to `wtm_prefix::create` (contract-changes "WP-1.8b").

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{
    Bytes, CoreError, InstalledPrefix, InstalledRuntime, JobCx, PrefixId, PrefixMeta, UnixPath,
    async_trait,
};

/// The prefix's commit marker (§5 rule 3).
pub const PREFIX_MARKER: &str = "wintomac-prefix.toml";
/// §5 "Storage": the space a Steam client bootstrap declares.
pub const BOOTSTRAP_ESTIMATE: u64 = 2_500_000_000;
/// §5 "Storage": a writing job refuses when free space minus its estimate falls below this.
pub const SPACE_RESERVE: u64 = 5_000_000_000;

/// The Steam prefix and the runtime it is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientPrefix {
    pub prefix: InstalledPrefix,
    pub runtime: InstalledRuntime,
}

/// Gives the client host its prefix.
#[async_trait]
pub trait SteamPrefixSource: Send + Sync {
    /// The id the prefix has (or will have).
    fn id(&self) -> PrefixId;
    /// The prefix, if it exists (its commit marker is present).
    async fn existing(&self) -> Result<Option<ClientPrefix>, CoreError>;
    /// A fresh prefix, cloned from the runtime's template. Fails `Conflict` if it exists.
    async fn create(&self, cx: &JobCx) -> Result<ClientPrefix, CoreError>;
    /// Deletes the prefix (`steam client rebuild`). Game files live outside it (§9.6).
    async fn remove(&self, cx: &JobCx) -> Result<(), CoreError>;
}

/// Gives the `pfx` directory of a ready template for a runtime.
#[async_trait]
pub trait TemplateSource: Send + Sync {
    async fn template_pfx(&self, cx: &JobCx) -> Result<PathBuf, CoreError>;
}

/// A template that already exists at a path (tests; a template built elsewhere).
#[derive(Debug, Clone)]
pub struct FixedTemplate(pub PathBuf);

#[async_trait]
impl TemplateSource for FixedTemplate {
    async fn template_pfx(&self, _cx: &JobCx) -> Result<PathBuf, CoreError> {
        if self.0.join("system.reg").is_file() {
            Ok(self.0.clone())
        } else {
            Err(CoreError::not_found(format!(
                "no template prefix at {}",
                self.0.display()
            )))
        }
    }
}

/// The M1 stand-in (see the module docs).
pub struct ClonePrefixSource {
    meta: PrefixMeta,
    runtime: InstalledRuntime,
    /// `<prefixes>/<id>`; the `WINEPREFIX` is `<dir>/pfx`.
    dir: PathBuf,
    template: Arc<dyn TemplateSource>,
}

impl std::fmt::Debug for ClonePrefixSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClonePrefixSource")
            .field("id", &self.meta.id)
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

fn io(what: &str, p: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", p.display()))
}

fn unix(p: &Path) -> Result<UnixPath, CoreError> {
    UnixPath::new(p).map_err(|e| CoreError::invalid_input(e.to_string()))
}

impl ClonePrefixSource {
    /// A prefix with metadata `meta` (its runtime must be `runtime`) at `<prefixes_dir>/<id>`.
    pub fn new(
        meta: PrefixMeta,
        runtime: InstalledRuntime,
        prefixes_dir: &Path,
        template: Arc<dyn TemplateSource>,
    ) -> Result<ClonePrefixSource, CoreError> {
        if meta.runtime != runtime.spec.artifact {
            return Err(CoreError::invalid_input(format!(
                "prefix {} is bound to {}, not {}",
                meta.id, meta.runtime.id, runtime.spec.artifact.id
            )));
        }
        let dir = prefixes_dir.join(meta.id.as_str());
        Ok(ClonePrefixSource {
            meta,
            runtime,
            dir,
            template,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn installed(&self, meta: PrefixMeta) -> Result<ClientPrefix, CoreError> {
        Ok(ClientPrefix {
            prefix: InstalledPrefix::at(meta, unix(&self.dir)?),
            runtime: self.runtime.clone(),
        })
    }
}

/// Removes a directory tree, restoring `u+w` on directories that lack it (§5 rule 10: clones of
/// read-only trees).
pub fn remove_tree(dir: &Path) -> Result<(), CoreError> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            let st = std::process::Command::new("/bin/chmod")
                .args(["-R", "u+w"])
                .arg(dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map_err(|e| io("chmod -R u+w", dir, e))?;
            if !st.success() {
                return Err(CoreError::internal(format!(
                    "chmod -R u+w {} failed",
                    dir.display()
                )));
            }
            std::fs::remove_dir_all(dir).map_err(|e| io("remove", dir, e))
        }
    }
}

/// Free bytes on the volume of `path` (or its nearest existing parent).
pub fn free_bytes(path: &Path) -> Option<u64> {
    let mut p = path;
    loop {
        if p.exists() {
            let s = nix::sys::statvfs::statvfs(p).ok()?;
            return u64::from(s.blocks_available()).checked_mul(s.fragment_size());
        }
        p = p.parent()?;
    }
}

/// §5 "Storage" preflight for a writing job of `estimate` bytes under `path`.
pub fn space_preflight(path: &Path, estimate: u64) -> Result<(), CoreError> {
    let Some(free) = free_bytes(path) else {
        return Ok(());
    };
    if free.saturating_sub(estimate) < SPACE_RESERVE {
        return Err(CoreError::no_space(
            Bytes(estimate + SPACE_RESERVE),
            Bytes(free),
        ));
    }
    Ok(())
}

#[async_trait]
impl SteamPrefixSource for ClonePrefixSource {
    fn id(&self) -> PrefixId {
        self.meta.id.clone()
    }

    async fn existing(&self) -> Result<Option<ClientPrefix>, CoreError> {
        let marker = self.dir.join(PREFIX_MARKER);
        let Ok(text) = std::fs::read_to_string(&marker) else {
            return Ok(None);
        };
        let meta: PrefixMeta = toml::from_str(&text)
            .map_err(|e| CoreError::integrity(format!("{}: {e}", marker.display())))?;
        if meta.id != self.meta.id || meta.runtime != self.runtime.spec.artifact {
            return Err(CoreError::conflict(format!(
                "{} holds prefix {} on {}, not {} on {}",
                self.dir.display(),
                meta.id,
                meta.runtime.id,
                self.meta.id,
                self.runtime.spec.artifact.id
            )));
        }
        Ok(Some(self.installed(meta)?))
    }

    async fn create(&self, cx: &JobCx) -> Result<ClientPrefix, CoreError> {
        if self.dir.join(PREFIX_MARKER).exists() {
            return Err(CoreError::conflict(format!(
                "Steam prefix {} already exists",
                self.meta.id
            )));
        }
        // An unmarked directory is an interrupted creation (§5 rule 3): replace it.
        remove_tree(&self.dir)?;
        let template = self.template.template_pfx(cx).await?;
        cx.check_cancelled()?;
        tokio::fs::create_dir_all(&self.dir)
            .await
            .map_err(|e| io("mkdir", &self.dir, e))?;
        let part = self.dir.join(".pfx.part");
        let pfx = self.dir.join("pfx");
        let mut cmd = tokio::process::Command::new("/bin/cp");
        cmd.args(["-c", "-R"])
            .arg(&template)
            .arg(&part)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(300), cmd.output())
            .await
            .map_err(|_| CoreError::timeout("cp -c -R of the template"))?
            .map_err(|e| io("cp -c -R", &template, e))?;
        if !out.status.success() {
            let _ = remove_tree(&self.dir);
            return Err(CoreError::internal(format!(
                "cp -c -R {} failed: {}",
                template.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        // Clones of a read-only template get normal modes back before anything writes (§5
        // rule 10).
        let _ = std::process::Command::new("/bin/chmod")
            .args(["-R", "u+w"])
            .arg(&part)
            .status();
        tokio::fs::rename(&part, &pfx)
            .await
            .map_err(|e| io("rename", &part, e))?;
        let text = toml::to_string(&self.meta)
            .map_err(|e| CoreError::internal(format!("serialise {PREFIX_MARKER}: {e}")))?;
        crate::client::cfg::atomic_write(&self.dir.join(PREFIX_MARKER), text.as_bytes())?;
        self.installed(self.meta.clone())
    }

    async fn remove(&self, _cx: &JobCx) -> Result<(), CoreError> {
        // The marker goes first, so an interrupted removal leaves an unmarked (junk) directory.
        crate::client::cfg::remove_if_present(&self.dir.join(PREFIX_MARKER))?;
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || remove_tree(&dir))
            .await
            .map_err(|e| CoreError::internal(format!("remove task: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{PrefixRole, SyncMode};
    use wtm_testkit::fixtures;

    fn source(t: &Path) -> (ClonePrefixSource, PathBuf) {
        let rt = fixtures::sikarugir(&t.join("data"));
        let template = t.join("tmpl/pfx");
        std::fs::create_dir_all(template.join("drive_c/windows")).unwrap();
        std::fs::write(template.join("system.reg"), "WINE REGISTRY Version 2\n").unwrap();
        std::fs::write(template.join("drive_c/windows/win.ini"), "x").unwrap();
        let id = PrefixId::scratch("steam", &rt.spec.artifact.sha8()).unwrap();
        let meta = fixtures::prefix_meta(id, PrefixRole::Scratch, &rt, SyncMode::Msync);
        let s = ClonePrefixSource::new(
            meta,
            rt,
            &t.join("prefixes"),
            Arc::new(FixedTemplate(template.clone())),
        )
        .unwrap();
        (s, template)
    }

    #[tokio::test]
    async fn client_prefix_clone_create_existing_remove() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = source(t.path());
        let cx = JobCx::detached();
        assert!(s.existing().await.unwrap().is_none());
        // An unmarked leftover is replaced.
        std::fs::create_dir_all(s.dir().join("pfx/junk")).unwrap();
        let cp = s.create(&cx).await.unwrap();
        assert_eq!(cp.prefix.meta.id, s.id());
        assert!(
            cp.prefix
                .pfx
                .as_path()
                .join("drive_c/windows/win.ini")
                .is_file()
        );
        assert!(!cp.prefix.pfx.as_path().join("junk").exists());
        assert_eq!(s.existing().await.unwrap().unwrap(), cp);
        assert_eq!(
            s.create(&cx).await.unwrap_err().kind,
            wtm_model::ErrorKind::Conflict
        );
        s.remove(&cx).await.unwrap();
        assert!(!s.dir().exists());
        assert!(s.existing().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn client_prefix_refuses_a_foreign_marker_and_a_missing_template() {
        let t = tempfile::tempdir().unwrap();
        let (s, template) = source(t.path());
        let cx = JobCx::detached();
        s.create(&cx).await.unwrap();
        let mut meta: PrefixMeta =
            toml::from_str(&std::fs::read_to_string(s.dir().join(PREFIX_MARKER)).unwrap()).unwrap();
        meta.id = PrefixId::scratch("other", "00000000").unwrap();
        std::fs::write(s.dir().join(PREFIX_MARKER), toml::to_string(&meta).unwrap()).unwrap();
        assert_eq!(
            s.existing().await.unwrap_err().kind,
            wtm_model::ErrorKind::Conflict
        );
        s.remove(&cx).await.unwrap();
        std::fs::remove_file(template.join("system.reg")).unwrap();
        assert_eq!(
            s.create(&cx).await.unwrap_err().kind,
            wtm_model::ErrorKind::NotFound
        );
    }

    #[test]
    fn client_prefix_space_preflight() {
        let t = tempfile::tempdir().unwrap();
        let free = free_bytes(&t.path().join("not/yet")).unwrap();
        assert!(free > 0);
        let e = space_preflight(t.path(), free).unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::NoSpace);
        if free > BOOTSTRAP_ESTIMATE + SPACE_RESERVE {
            space_preflight(t.path(), BOOTSTRAP_ESTIMATE).unwrap();
        }
    }
}
