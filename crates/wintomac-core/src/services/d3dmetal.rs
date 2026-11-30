//! D3DMetal services: detect, import, status (ARCHITECTURE §8.4; hard rule 2: never downloaded).
//!
//! Owner: WP-1.3a (Team Graphics A). The work is `wtm_render::d3dmetal`; this file finds the
//! user's Downloads folder, runs the import as a `JobKind::ImportGptk` job (blocking steps in
//! `spawn_blocking`, the real `codesign '=anchor apple'` check), and reads the committed imports
//! from `$DATA/artifacts/imported/d3dmetal/` for `status`.
//!
//! The import stages (its `ditto` copy and the DMG's read-only mount point) inside a
//! `Store::staging_dir()`, whose held `.lock` keeps every other process's start-up cleanup (each
//! CLI command runs one) away from the copy and the mount while the job runs.

use super::Services;
use crate::api::{D3dMetalImportResult, D3dMetalStatus, DmgCandidate, JobIdDto, JobResult};
use std::path::{Path, PathBuf};
use wtm_model::{Bytes, CoreError, JobCx, JobKind, UnixPath};
use wtm_render::d3dmetal::{self, Codesign, ImportPaths};

/// `~/Downloads`, where Safari and Chrome put the DMG the user fetched from Apple.
fn downloads_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join("Downloads"))
}

fn paths(s: &Services) -> ImportPaths {
    ImportPaths::under(&s.root.data)
}

/// The newest GPTK DMG in `dir`, skipping the one the current import came from.
fn candidate_in(dir: &Path, imported_from: Option<&str>) -> Option<DmgCandidate> {
    d3dmetal::find_dmgs(dir)
        .into_iter()
        .find(|f| Some(f.name.as_str()) != imported_from)
        .map(|f| DmgCandidate {
            path: f.path.to_string_lossy().into_owned(),
            name: f.name,
            size: Bytes(f.size),
        })
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::internal(format!("d3dmetal task: {e}")))
}

pub(crate) async fn d3dmetal_detect(_s: &Services) -> Result<Option<DmgCandidate>, CoreError> {
    let Some(dir) = downloads_dir() else {
        return Ok(None);
    };
    blocking(move || candidate_in(&dir, None)).await
}

pub(crate) async fn d3dmetal_import(s: &Services, dmg: String) -> Result<JobIdDto, CoreError> {
    let path = UnixPath::new(dmg.as_str())?;
    if !path.as_path().is_file() {
        return Err(CoreError::not_found(format!("No such file: {dmg}"))
            .with_detail("Pick the GPTK .dmg you downloaded from Apple"));
    }
    let paths = paths(s);
    let store = super::artifacts::open_store(s).await?;
    let job = s.jobs.start(
        &JobKind::ImportGptk(path.clone()),
        "Importing D3DMetal",
        move |cx: JobCx| {
            let path = path.clone();
            let paths = paths.clone();
            let store = store.clone();
            async move {
                let progress = cx.progress.clone();
                let cancel = cx.cancel.clone();
                let done = blocking(move || -> Result<_, CoreError> {
                    // Removed (with whatever the import left in it) when it drops.
                    let staging = store.staging_dir()?;
                    let paths = ImportPaths {
                        staging: staging.root().to_path_buf(),
                        ..paths
                    };
                    Ok(d3dmetal::import_reporting(
                        path.as_path(),
                        &paths,
                        &Codesign::default(),
                        Some(&cancel),
                        &|n, of, label| progress.step(n, of, label),
                    )?)
                })
                .await??;
                cx.check_cancelled()?;
                let r = done.import.receipt;
                Ok(JobResult::D3dMetalImport(D3dMetalImportResult {
                    version: r.version,
                    renderer: r.renderer,
                }))
            }
        },
    );
    Ok(JobIdDto { job })
}

pub(crate) async fn d3dmetal_status(s: &Services) -> Result<D3dMetalStatus, CoreError> {
    let paths = paths(s);
    let downloads = downloads_dir();
    blocking(move || status_in(&paths, downloads.as_deref())).await
}

fn status_in(paths: &ImportPaths, downloads: Option<&Path>) -> D3dMetalStatus {
    let current = d3dmetal::current(paths);
    let from = current.as_ref().map(|c| c.receipt.dmg_name.as_str());
    D3dMetalStatus {
        imported: current.is_some(),
        version: current.as_ref().map(|c| c.receipt.version.clone()),
        renderer: current.as_ref().map(|c| c.receipt.renderer.clone()),
        candidate: downloads.and_then(|d| candidate_in(d, from)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::jobs::JobManager;
    use crate::wiring::{DataRoot, Seams};
    use wtm_model::{ErrorKind, JobId};

    fn services(data: &Path) -> Services {
        let bus = EventBus::new();
        Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(data.to_path_buf()),
            seams: Seams::new(),
        }
    }

    /// A committed import as the job leaves it (receipt + tree manifest).
    fn fake_import(paths: &ImportPaths, version: &str, dmg_name: &str, at: u64) {
        let dir = paths.imports().join(format!("{version}-0123abcd"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tree.sha256"), "").unwrap();
        let receipt = format!(
            r#"schema = 1
id = "imported/d3dmetal-{version}"
kind = "imported"
version = "{version}"
renderer = "d3dmetal-{version}"
dmg_name = "{dmg_name}"
dmg_sha256 = "0123abcd{zeros}"
imported_at = {at}
pe_dlls = ["d3d11.dll", "d3d12.dll", "dxgi.dll"]
unix_links = ["d3d11.so", "d3d12.so", "dxgi.so"]
notices = []

[provenance]
urls = []
verification = "codesign-anchor-apple"
licence = "LicenseRef-Apple-GPTK-EA18380"
redistributable = false
source = {{ status = "user-imported" }}
"#,
            zeros = "0".repeat(56)
        );
        std::fs::write(dir.join("receipt.toml"), receipt).unwrap();
    }

    #[test]
    fn status_reports_the_newest_import_and_a_waiting_dmg() {
        let d = tempfile::tempdir().unwrap();
        let paths = ImportPaths::under(&d.path().join("data"));
        let downloads = d.path().join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();

        let s = status_in(&paths, Some(&downloads));
        assert!(!s.imported && s.version.is_none() && s.candidate.is_none());

        let dmg30 = "Evaluation_environment_for_Windows_games_3.0.dmg";
        std::fs::write(downloads.join(dmg30), b"x").unwrap();
        let s = status_in(&paths, Some(&downloads));
        assert_eq!(s.candidate.as_ref().map(|c| c.name.as_str()), Some(dmg30));
        assert_eq!(s.candidate.unwrap().size, Bytes(1));

        fake_import(&paths, "2.1", "Game_Porting_Toolkit_2.1.dmg", 100);
        fake_import(&paths, "3.0", dmg30, 200);
        let s = status_in(&paths, Some(&downloads));
        assert!(s.imported);
        assert_eq!(s.version.as_deref(), Some("3.0"));
        assert_eq!(s.renderer.unwrap().as_str(), "d3dmetal-3.0");
        // The DMG it came from is no longer "waiting".
        assert!(s.candidate.is_none());
        assert!(status_in(&paths, None).candidate.is_none());
    }

    #[tokio::test]
    async fn import_fails_early_or_in_the_job() {
        let d = tempfile::tempdir().unwrap();
        let s = services(&d.path().join("data"));
        let missing = d.path().join("nope.dmg");
        let e = d3dmetal_import(&s, missing.to_string_lossy().into_owned())
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert_eq!(
            d3dmetal_import(&s, "relative.dmg".into())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );

        // Not a disk image: the job starts, then fails with the mount error.
        let junk = d
            .path()
            .join("Evaluation_environment_for_Windows_games_3.0.dmg");
        std::fs::write(&junk, b"not a disk image").unwrap();
        let JobIdDto { job } = d3dmetal_import(&s, junk.to_string_lossy().into_owned())
            .await
            .unwrap();
        assert!(job > JobId(0));
        let e = s.jobs.wait(job).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::InvalidInput, "{e:?}");
        // Nothing left in staging, nothing imported.
        let staging = d.path().join("data/staging");
        assert_eq!(
            std::fs::read_dir(&staging).map(|r| r.count()).unwrap_or(0),
            0
        );
        assert!(!d3dmetal_status(&s).await.unwrap().imported);
    }
}
