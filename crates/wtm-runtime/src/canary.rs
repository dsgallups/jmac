//! The template canaries (ARCHITECTURE §9.1 step 4) and the media pre-warm probe (§9.1 "Media
//! pre-warm", CCR-0R.2-1 item 4), with the renderer environment each one needs.
//!
//! The canaries run in a throwaway clone of a freshly built template, windowed and small, each
//! under a hard deadline:
//!
//! | Canary | App | Renderer | Decides |
//! |---|---|---|---|
//! | `hello64`, `hello32` | `hello64.exe`, `hello32.exe` | none | `ready` |
//! | `d3d11tri-x64-dxmt-0.80` | `d3d11tri.exe` | DXMT (`EnvPrepend`) | that renderer |
//! | `d3d9tri32-x86-wined3d-gl` | `d3d9tri32.exe` | wined3d-GL (the D3D9 default since CCR-0R.2-2) | that renderer |
//! | `vktri32-x86-winevulkan` | `vktri32.exe` | winevulkan + MoltenVK 1.4.2 | that renderer |
//!
//! A renderer canary is skipped (and reported) when its renderer cannot run on the lane or its
//! artifact is not installed: the template does not depend on optional renderers. A failed
//! renderer canary disables that renderer for the runtime (`ValidationReport::
//! disabled_renderers`), never the template. wined3d-VK is not a template canary (§9.1).
//!
//! The environment of a renderer canary is assembled from the catalog the way the planner does it
//! for that renderer on this lane (`WINEDLLPATH_<VAR>` for `EnvPrepend`, the renderer's `env`
//! and `dll_overrides`, `VK_DRIVER_FILES` of its Vulkan driver on a loader lane). `PrefixLink`
//! renderers are not template canaries.

use crate::trees::ArtifactTrees;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::catalog::Catalog;
use wtm_model::{
    Bitness, CanaryId, DllOverrides, EnvSet, EnvSource, InstallStrategy, InstalledRuntime,
    RendererId, UnixPath, VulkanHosting,
};

/// Each canary's own watchdog (the app's `--timeout`), below the host's hard deadline.
pub const APP_TIMEOUT_S: u32 = 30;
/// The hard deadline of one canary run (the app's watchdog plus Wine start-up).
pub const CANARY_DEADLINE: Duration = Duration::from_secs(60);

/// One canary to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanarySpec {
    pub id: CanaryId,
    /// The test program's file name (`d3d11tri.exe`).
    pub app: String,
    /// Where the program is on this Mac.
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub bitness: Bitness,
    pub renderer: Option<RendererId>,
    /// Extra environment on top of the prefix's (the renderer's).
    pub env: EnvSet,
    /// The verdict line that means PASS (`PASS d3d11`); the apps print exactly one verdict.
    pub pass_line: String,
    /// A required canary decides the template's `ready`.
    pub required: bool,
    pub deadline: Duration,
}

/// A canary that was not run, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCanary {
    pub id: String,
    pub why: String,
}

/// Where the test programs are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestApps {
    /// `hello64.exe`, `d3d11tri.exe`, … (`testapps/bin`).
    pub bin: PathBuf,
    /// The directory holding `bin/mfplay.exe` and `media/clip.mp4` (`testapps/`).
    pub media: Option<PathBuf>,
}

/// Where a shipped build carries the test programs (contract-changes "WP-1.2" item 7, decided by
/// WP-1.7, item 33): `wintomac.app/Contents/Resources/testapps/`, with the canaries and `mfplay.exe`
/// in `bin/` and the clips in `media/`, the layout of the source tree's `testapps/`.
pub const BUNDLED_TESTAPPS: &str = "Resources/testapps";

/// The bundle's `Contents/Resources/testapps` when this executable runs from an app bundle's
/// `Contents/MacOS` and that directory has a `bin/`.
pub fn bundled_testapps() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let dir = macos.parent()?.join(BUNDLED_TESTAPPS);
    dir.join("bin").is_dir().then_some(dir)
}

/// The source tree's `testapps/`, for a build that runs outside an app bundle. A debug build
/// knows its checkout (`CARGO_MANIFEST_DIR`). A release build bakes in no build-machine path (the
/// path would carry the builder's account name, G28), so it looks where cargo put it:
/// `<checkout>/target/<profile>/<binary>` → `<checkout>/testapps`.
fn source_testapps() -> PathBuf {
    #[cfg(debug_assertions)]
    {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testapps")
            .components()
            .collect()
    }
    #[cfg(not(debug_assertions))]
    {
        let exe = std::env::current_exe().unwrap_or_default();
        let checkout: Option<&Path> = exe.parent().and_then(Path::parent).and_then(Path::parent);
        checkout.unwrap_or(Path::new(".")).join("testapps")
    }
}

/// `WINTOMAC_TESTAPPS`: the directory of the canary programs.
pub const TESTAPPS_ENV: &str = "WINTOMAC_TESTAPPS";
/// `WINTOMAC_MEDIA_PROBE`: the directory holding `bin/mfplay.exe` and `media/clip.mp4`.
pub const MEDIA_ENV: &str = "WINTOMAC_MEDIA_PROBE";

impl TestApps {
    pub fn new(bin: impl Into<PathBuf>, media: Option<PathBuf>) -> TestApps {
        TestApps {
            bin: bin.into(),
            media,
        }
    }

    /// `$WINTOMAC_TESTAPPS` (and `$WINTOMAC_MEDIA_PROBE`), else the app bundle's
    /// [`BUNDLED_TESTAPPS`] ([`bundled_testapps`]), else the source tree's `testapps/bin` and
    /// `testapps` (`source_testapps`; `cargo xtask testapps` builds `mfplay.exe` there and keeps
    /// the clips in `testapps/media`).
    pub fn from_env() -> TestApps {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let base = bundled_testapps().unwrap_or_else(source_testapps);
        TestApps {
            bin: var(TESTAPPS_ENV).unwrap_or_else(|| base.join("bin")),
            media: Some(var(MEDIA_ENV).unwrap_or(base)),
        }
    }

    pub fn exe(&self, app: &str) -> PathBuf {
        self.bin.join(app)
    }

    /// `mfplay.exe` and the MP4 clip, when both exist.
    pub fn media_probe(&self) -> Option<(PathBuf, PathBuf)> {
        let dir = self.media.as_ref()?;
        let exe = dir.join("bin/mfplay.exe");
        let clip = dir.join("media/clip.mp4");
        (exe.is_file() && clip.is_file()).then_some((exe, clip))
    }
}

fn tri_args() -> Vec<String> {
    [
        "--frames",
        "60",
        "--width",
        "640",
        "--height",
        "360",
        "--timeout",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .chain(std::iter::once(APP_TIMEOUT_S.to_string()))
    .collect()
}

/// The template canaries for `rt`, and the ones skipped.
pub fn template_canaries(
    catalog: &Catalog,
    rt: &InstalledRuntime,
    trees: &dyn ArtifactTrees,
    apps: &TestApps,
) -> (Vec<CanarySpec>, Vec<SkippedCanary>) {
    let mut run = Vec::new();
    let mut skipped = Vec::new();
    for (app, bitness) in [("hello64.exe", Bitness::X64), ("hello32.exe", Bitness::X86)] {
        let Ok(id) = CanaryId::new(app.trim_end_matches(".exe")) else {
            continue;
        };
        run.push(CanarySpec {
            id,
            app: app.to_owned(),
            exe: apps.exe(app),
            args: Vec::new(),
            bitness,
            renderer: None,
            env: EnvSet::new(),
            pass_line: "PASS hello".into(),
            required: true,
            deadline: CANARY_DEADLINE,
        });
    }
    let renderer_canaries = [
        ("d3d11tri.exe", Bitness::X64, "dxmt-0.80", "d3d11"),
        ("d3d9tri32.exe", Bitness::X86, "wined3d-gl", "d3d9"),
        ("vktri32.exe", Bitness::X86, "winevulkan", "vulkan"),
    ];
    for (app, bitness, renderer, api) in renderer_canaries {
        let id = format!(
            "{}-{}-{renderer}",
            app.trim_end_matches(".exe"),
            bitness.as_str()
        );
        let Ok(canary) = CanaryId::new(id.as_str()) else {
            skipped.push(SkippedCanary {
                id,
                why: "not a valid canary id".into(),
            });
            continue;
        };
        match renderer_env(catalog, rt, trees, renderer) {
            Ok(env) => run.push(CanarySpec {
                id: canary,
                app: app.to_owned(),
                exe: apps.exe(app),
                args: tri_args(),
                bitness,
                renderer: RendererId::new(renderer).ok(),
                env,
                pass_line: format!("PASS {api}"),
                required: false,
                deadline: CANARY_DEADLINE,
            }),
            Err(why) => skipped.push(SkippedCanary { id, why }),
        }
    }
    (run, skipped)
}

/// The media pre-warm probe: `mfplay.exe --clip C:\wintomac-canary\clip.mp4` (the clip is copied
/// into the throwaway clone), on the lane's own GStreamer. `None` when the probe or its clip is
/// missing.
pub fn media_prewarm(apps: &TestApps) -> Option<(CanarySpec, PathBuf)> {
    let (exe, clip) = apps.media_probe()?;
    let id = CanaryId::new("mfplay-prewarm").ok()?;
    Some((
        CanarySpec {
            id,
            app: "mfplay.exe".into(),
            exe,
            args: vec![
                "--clip".into(),
                format!("{}\\clip.mp4", CANARY_DOS_DIR),
                "--timeout".into(),
                "100".into(),
            ],
            bitness: Bitness::X64,
            renderer: None,
            env: EnvSet::new(),
            pass_line: "PASS ".into(),
            required: false,
            deadline: crate::template::PREWARM_DEADLINE,
        },
        clip,
    ))
}

/// Where canary programs are copied inside the throwaway clone (no drive but `c:` is needed).
pub const CANARY_DIR: &str = "drive_c/wintomac-canary";
/// [`CANARY_DIR`] as Windows sees it.
pub const CANARY_DOS_DIR: &str = "C:\\wintomac-canary";

/// The environment `renderer` needs on `rt`'s lane, or why it cannot run there.
pub fn renderer_env(
    catalog: &Catalog,
    rt: &InstalledRuntime,
    trees: &dyn ArtifactTrees,
    renderer: &str,
) -> Result<EnvSet, String> {
    let entry = catalog
        .renderers
        .renderers
        .iter()
        .find(|r| r.id.as_str() == renderer)
        .ok_or_else(|| format!("{renderer} is not in the catalog"))?;
    let spec = &rt.spec;
    if !entry.needs.satisfied_by(&spec.lane, &spec.caps) {
        return Err(format!(
            "{renderer} needs lane caps {:?} that {} lacks",
            entry.needs, spec.artifact.id
        ));
    }
    let source = EnvSource::Renderer {
        renderer: entry.id.clone(),
    };
    let root = match &entry.artifact {
        None => None,
        Some(a) => {
            let r = catalog
                .artifact_ref(a)
                .ok_or_else(|| format!("{a} is not in the catalog"))?;
            Some(
                trees
                    .root(&r)
                    .ok_or_else(|| format!("{a} is not installed"))?,
            )
        }
    };
    let mut env = EnvSet::new();
    let strategy = entry
        .strategies
        .iter()
        .find(|s| s.when.satisfied_by(&spec.lane, &spec.caps))
        .map(|s| &s.strategy)
        .ok_or_else(|| format!("{renderer} has no install strategy for this lane"))?;
    match strategy {
        InstallStrategy::EnvPrepend { var, dir } => {
            let root = root
                .as_ref()
                .ok_or_else(|| format!("{renderer}: env-prepend without an artifact"))?;
            env.set(var.env_key(), root.join(dir).as_str(), source.clone())
                .map_err(|e| e.to_string())?;
        }
        InstallStrategy::EnvOnly {} => {}
        other => {
            return Err(format!(
                "{renderer}'s {} strategy is not a template canary",
                strategy_name(other)
            ));
        }
    }
    let placeholder = UnixPath::new("/").map_err(|e| e.to_string())?;
    for q in &entry.env {
        q.apply(
            &mut env,
            root.as_ref().unwrap_or(&placeholder),
            source.clone(),
        )
        .map_err(|e| e.to_string())?;
    }
    if !entry.dll_overrides.is_empty() {
        env.set(
            "WINEDLLOVERRIDES",
            entry.dll_overrides.to_wine_string(),
            source.clone(),
        )
        .map_err(|e| e.to_string())?;
    }
    if let (Some(req), VulkanHosting::Loader { .. }) = (&entry.vulkan_driver, &spec.vulkan) {
        let icd = req
            .candidates
            .iter()
            .find_map(|d| vulkan_icd(catalog, trees, d))
            .ok_or_else(|| format!("{renderer}: none of its Vulkan drivers is installed"))?;
        env.set(
            "VK_DRIVER_FILES",
            icd.as_str(),
            EnvSource::Renderer {
                renderer: entry.id.clone(),
            },
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(env)
}

fn strategy_name(s: &InstallStrategy) -> &'static str {
    match s {
        InstallStrategy::EnvPrepend { .. } => "env-prepend",
        InstallStrategy::AddOnlyPath { .. } => "add-only-path",
        InstallStrategy::PrefixLink { .. } => "prefix-link",
        InstallStrategy::RuntimeClone { .. } => "runtime-clone",
        InstallStrategy::EnvOnly {} => "env-only",
    }
}

/// The installed ICD file of Vulkan driver `id` (`<root>/<icd>`), if it is installed.
fn vulkan_icd(catalog: &Catalog, trees: &dyn ArtifactTrees, id: &RendererId) -> Option<UnixPath> {
    let entry = catalog.renderers.renderers.iter().find(|r| &r.id == id)?;
    let a = catalog.artifact_ref(entry.artifact.as_ref()?)?;
    let icd = trees.root(&a)?.join(entry.icd.as_ref()?);
    icd.as_path().is_file().then_some(icd)
}

/// The base overrides plus `extra` (for tests and callers that build one canary env by hand).
pub fn overrides_with(extra: &DllOverrides) -> DllOverrides {
    let mut o = DllOverrides::base();
    o.merge(extra);
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trees::FnTrees;
    use wtm_model::ArtifactRef;
    use wtm_testkit::fixtures;

    /// Every artifact "installed" under `<d>/<name>`, with the MoltenVK ICD file present.
    fn all_installed(d: &Path) -> impl ArtifactTrees + use<> {
        let base = d.to_path_buf();
        let c = fixtures::fixture_catalog();
        for r in &c.renderers.renderers {
            if let (Some(a), Some(icd)) = (&r.artifact, &r.icd) {
                let p = base.join(a.name()).join(icd.as_str());
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, "{}").unwrap();
            }
        }
        FnTrees(move |a: &ArtifactRef| UnixPath::new(base.join(a.id.name())).ok())
    }

    #[test]
    fn template_canaries_are_well_formed() {
        let d = tempfile::tempdir().unwrap();
        let c = fixtures::fixture_catalog();
        let rt = fixtures::sikarugir(d.path());
        let apps = TestApps::new(d.path().join("bin"), None);
        let (run, skipped) = template_canaries(&c, &rt, &all_installed(d.path()), &apps);
        assert!(skipped.is_empty(), "{skipped:?}");
        let ids: Vec<&str> = run.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "hello64",
                "hello32",
                "d3d11tri-x64-dxmt-0.80",
                "d3d9tri32-x86-wined3d-gl",
                "vktri32-x86-winevulkan"
            ]
        );
        let req: Vec<&str> = run
            .iter()
            .filter(|c| c.required)
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(req, ["hello64", "hello32"]);
        let dxmt = &run[2];
        assert!(
            dxmt.env
                .get("WINEDLLPATH_DXMT")
                .unwrap()
                .ends_with("/dxmt-0.80/v0.80")
        );
        assert_eq!(
            dxmt.env.get("WINEDLLOVERRIDES"),
            Some("d3d10core,d3d11,dxgi=b")
        );
        assert_eq!(dxmt.pass_line, "PASS d3d11");
        let gl = &run[3];
        assert_eq!(gl.env.get("WINE_D3D_CONFIG"), Some("renderer=gl"));
        let vk = &run[4];
        assert!(
            vk.env
                .get("VK_DRIVER_FILES")
                .unwrap()
                .ends_with("MoltenVK_icd.json")
        );
        assert!(
            run.iter()
                .all(|c| c.deadline <= crate::template::BUILD_DEADLINE)
        );
    }

    #[test]
    fn missing_renderers_skip_their_canary_only() {
        let d = tempfile::tempdir().unwrap();
        let c = fixtures::fixture_catalog();
        let rt = fixtures::sikarugir(d.path());
        let none = FnTrees(|_: &ArtifactRef| None);
        let (run, skipped) = template_canaries(&c, &rt, &none, &TestApps::new("/x", None));
        let ids: Vec<&str> = run.iter().map(|c| c.id.as_str()).collect();
        // wined3d-GL is builtin; DXMT and the MoltenVK ICD are artifacts.
        assert_eq!(ids, ["hello64", "hello32", "d3d9tri32-x86-wined3d-gl"]);
        assert_eq!(skipped.len(), 2);
        assert!(skipped[0].why.contains("not installed"), "{skipped:?}");
    }

    #[test]
    fn dxmt_is_not_a_canary_on_a_lane_without_its_prepend_variable() {
        let d = tempfile::tempdir().unwrap();
        let c = fixtures::fixture_catalog();
        let mut rt = fixtures::sikarugir(d.path());
        rt.spec.caps.cx_prepend_vars.clear();
        let e = renderer_env(&c, &rt, &all_installed(d.path()), "dxmt-0.80").unwrap_err();
        assert!(e.contains("no install strategy"), "{e}");
    }

    #[test]
    fn media_probe_needs_exe_and_clip() {
        let d = tempfile::tempdir().unwrap();
        let apps = TestApps::new(d.path(), Some(d.path().to_path_buf()));
        assert!(media_prewarm(&apps).is_none());
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::create_dir_all(d.path().join("media")).unwrap();
        std::fs::write(d.path().join("bin/mfplay.exe"), b"MZ").unwrap();
        std::fs::write(d.path().join("media/clip.mp4"), b"").unwrap();
        let (spec, clip) = media_prewarm(&apps).unwrap();
        assert_eq!(spec.app, "mfplay.exe");
        assert!(
            spec.args
                .contains(&"C:\\wintomac-canary\\clip.mp4".to_owned())
        );
        assert_eq!(clip, d.path().join("media/clip.mp4"));
        assert_eq!(
            overrides_with(&DllOverrides::default()),
            DllOverrides::base()
        );
    }
}
