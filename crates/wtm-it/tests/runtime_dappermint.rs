//! WP-4.7 real-Wine case (T3, MILESTONES WP-4.7 task 2; kickoff §4 WP-4.7 task 8, §8 Q4): the
//! dappermint lane (`runtime/dappermint-winecx-gptk-4.8.1`, macOS ≥ 26).
//!
//! ```sh
//! cargo xtask it -- -E 'test(=runtime_dappermint_canary)'   # skipped below macOS 26
//! ```
//!
//! **`runtime_dappermint_canary`**:
//! - adopts the pinned archives of the runtime and the providers it requires from `$DEV/downloads`
//!   (`Libraries.tar.gz`, INVENTORY #3; no download) into WP-1.2's suite store, then builds its
//!   template with the catalog's canaries for this lane (`wtm_prefix::template`). winecx-gptk
//!   4.8.1 names every Windows user `crossover`, so the template's and the clone's profile is
//!   `drive_c/users/crossover`, not the Mac user's, and its six folders are real directories
//!   (`wtm_prefix::userdirs::windows_user`; this case first failed there, 2026-11-09);
//! - asserts the template is ready with `hello64` and `hello32` passed, that the wined3d-GL and
//!   MoltenVK canaries (`d3d9tri32`, `vktri32`) ran and passed, and that DXMT is reported as
//!   having "no install strategy" on this lane (skipped, never a failure);
//! - runs the media pre-warm as the product's `ensure_template` does after a ready template
//!   (`wtm_prefix::template::media_prewarm`: one `mfplay.exe` in a throwaway clone while the
//!   lane's `GST_REGISTRY` file is missing). Without it the first clip paid the cold start and
//!   was not ready within 100 s (2026-11-09, a Mac whose Rosetta had never run this lane's
//!   GStreamer and FFmpeg); the pre-warm's result is printed, never asserted (a warning in the
//!   product too);
//! - plays `mfplay.exe` on the MP4 and the WMV clip in a Scoped clone (`c:`, `y:`, no `z:`), each
//!   to its `PASS` line (the lane's own GStreamer and Media Foundation). **WMV needs GStreamer's
//!   ASF demuxer** (gst-plugins-ugly `asf`, `libgstasf.dylib`): this build's Media Foundation
//!   hands `video/x-ms-asf` to the GStreamer byte-stream handler, and winecx-gptk 4.8.1 ships
//!   only `asfmux`, so the source resolver fails with `MF_E_UNSUPPORTED_BYTESTREAM_TYPE`
//!   (`hr=0xc00d36bb`; a `+mfplat` trace shows decodebin's "no suitable plugins found" for
//!   `video/x-ms-asf`, 2026-11-09). So the WMV clip must play when the runtime ships the demuxer,
//!   and otherwise must fail with exactly that error (`asf=no`); anything else fails the case;
//! - checks the drive-letter reservation also holds on winecx-gptk 4.8.1: a small HFS+ disk image
//!   is attached (`hdiutil attach -nobrowse -noautoopen`, under the case's dir, no Finder window)
//!   before the clone's first Wine start and detached after its server is gone, so Wine's
//!   mountmgr sees a mounted removable volume all through the runs, as in the M3 sitting
//!   (contract-changes "M3 sitting: host volume letters"). Afterwards the clone maps exactly its
//!   policy's letters (`c:`, `y:`) and every other letter `d:`–`z:` still holds its `<x>::`
//!   reservation: the volume got no letter there.
//!
//! It prints `dappermint_canary: ready=… profile=… prewarm=… passed=… failed=… skipped=… mp4=…
//! wmv=… asf=… letters=… reserved=… image=…`.
#![cfg(feature = "wine-it")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_prefix::create::{CreateRequest, Owner};
use wtm_prefix::probe::ProbeEnv;
use wtm_prefix::template::Builder;
use wtm_runtime::canary::{self, TestApps};
use wtm_runtime::{ArtifactTrees, StoreTrees};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

const DAPPERMINT: &str = "runtime/dappermint-winecx-gptk-4.8.1";

fn catalog() -> Catalog {
    wtm_catalog::compiled().unwrap().catalog().clone()
}

fn session() -> UserSession {
    fixtures::current_session().unwrap()
}

/// WP-1.2's suite store under `$DEV` (shared with the other runtime and prefix cases).
fn cache_data(d: &DevArtifacts) -> PathBuf {
    d.dev_dir().join("it/cache/wp12")
}

fn committed(d: &DevArtifacts, a: &ArtifactRef) -> Option<PathBuf> {
    [d.dev_dir().join("home"), cache_data(d)]
        .iter()
        .find_map(|data| StoreTrees::new(data).root(a))
        .map(|p| p.as_path().to_path_buf())
}

async fn ensure_installed(d: &DevArtifacts, ids: &[ArtifactId]) -> Result<(), String> {
    let c = catalog();
    let own = cache_data(d);
    for id in ids {
        let a = c
            .artifact_ref(id)
            .ok_or_else(|| format!("{id} is not in the catalog"))?;
        if committed(d, &a).is_some() {
            continue;
        }
        let spec = InstallSpec::from_catalog(&c, id).ok_or_else(|| format!("{id}: no spec"))?;
        let store =
            wtm_store::Store::open(wtm_store::Paths::custom(&own)).map_err(|e| e.to_string())?;
        let inst = Installer::new(
            Arc::new(store),
            Fetcher::new(FetchOptions::default()).map_err(|e| e.to_string())?,
        );
        let archive = d.archive(id).map_err(|e| format!("{id}: {e}"))?;
        eprintln!("installing {id} from {}", archive.display());
        let mut req = InstallRequest::new(&spec);
        req.adopt = Some(&archive);
        inst.install(req, &JobCx::detached())
            .await
            .map_err(|e| format!("install {id}: {e:?}"))?;
    }
    Ok(())
}

fn trees(d: &DevArtifacts) -> Arc<dyn ArtifactTrees> {
    let d = d.clone();
    Arc::new(wtm_runtime::FnTrees(move |a: &ArtifactRef| {
        committed(&d, a).and_then(|p| UnixPath::new(p).ok())
    }))
}

/// Whether the runtime's GStreamer has the ASF demuxer (gst-plugins-ugly `asf`; `asfmux` is
/// another plug-in), which this lane's Media Foundation needs for WMV (see the module docs).
fn ships_asf_demuxer(rt: &InstalledRuntime) -> bool {
    let lib = rt.root.join(&rt.spec.layout.root).as_path().join("lib");
    [lib.join("gstreamer-1.0"), lib]
        .iter()
        .any(|d| d.join("libgstasf.dylib").is_file())
}

/// The error the source resolver gives a container no handler can open
/// (`MF_E_UNSUPPORTED_BYTESTREAM_TYPE`), as `mfplay.exe` prints it.
const NO_MEDIA_SOURCE: &str = "hr=0xc00d36bb";

fn apps() -> TestApps {
    let repo = wtm_it::repo_root();
    TestApps::new(repo.join("testapps/bin"), Some(repo.join("testapps")))
}

/// The deadline of each `hdiutil`/`diskutil` call.
const HDIUTIL: Duration = Duration::from_secs(120);

fn hdiutil(args: &[&str]) -> Result<(), String> {
    wtm_sys::spawn::run_tool("/usr/bin/hdiutil", args, HDIUTIL)
        .map(|_| ())
        .map_err(|e| format!("hdiutil {}: {e}", args.first().copied().unwrap_or("")))
}

/// A small HFS+ disk image attached under `dir` (`-nobrowse -noautoopen`: no Finder window);
/// detached when dropped.
struct DiskImage {
    mount: PathBuf,
    attached: bool,
}

impl DiskImage {
    fn attach(dir: &Path) -> DiskImage {
        let file = dir.join("wtmq4.dmg");
        let mount = dir.join("m");
        std::fs::create_dir_all(&mount).unwrap();
        hdiutil(&[
            "create",
            "-quiet",
            "-size",
            "8m",
            "-fs",
            "HFS+",
            "-volname",
            "WTMQ4",
            file.to_str().unwrap(),
        ])
        .unwrap();
        hdiutil(&[
            "attach",
            "-quiet",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
            mount.to_str().unwrap(),
            file.to_str().unwrap(),
        ])
        .unwrap();
        DiskImage {
            mount,
            attached: true,
        }
    }

    /// What DiskArbitration says of the volume (`diskutil info`'s removable/ejectable lines),
    /// for the report line.
    fn kind(&self) -> String {
        wtm_sys::spawn::run_tool(
            "/usr/sbin/diskutil",
            &["info", self.mount.to_str().unwrap()],
            HDIUTIL,
        )
        .map(|o| {
            o.stdout
                .lines()
                .filter(|l| l.contains("Removable Media:") || l.contains("Ejectable:"))
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_else(|e| format!("diskutil: {e}"))
    }

    fn detach(&mut self) {
        if self.attached {
            let mount = self.mount.to_str().unwrap().to_owned();
            if let Err(e) = hdiutil(&["detach", "-quiet", &mount])
                .or_else(|_| hdiutil(&["detach", "-quiet", "-force", &mount]))
            {
                eprintln!("dappermint_canary: {e}");
            }
            self.attached = false;
        }
    }
}

impl Drop for DiskImage {
    fn drop(&mut self) {
        self.detach();
    }
}

/// The letters `d:`–`z:` but `y:` whose `<x>::` is not the reservation
/// (`wtm_prefix::drives::RESERVED_TARGET`).
fn unreserved(pfx: &Path) -> Vec<String> {
    ('d'..='z')
        .filter(|c| *c != 'y')
        .filter(|c| {
            std::fs::read_link(pfx.join("dosdevices").join(format!("{c}::"))).map_or(true, |t| {
                t != Path::new(wtm_prefix::drives::RESERVED_TARGET)
            })
        })
        .map(|c| format!("{c}::"))
        .collect()
}

fn letters(pfx: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(pfx.join("dosdevices"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.len() == 2 && n.ends_with(':'))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Runs `exe` (a DOS path) in `p` until a line containing `pass` (`deadline`), then stops the
/// prefix; `true` when the line came, and the program's log.
async fn run_until(
    case: &WineCase,
    sup: &Supervisor,
    p: &InstalledPrefix,
    exe: &str,
    args: &[String],
    pass: &str,
    tag: &str,
) -> (bool, String) {
    let log = case.dir().join(format!("{}-{tag}.log", p.meta.id));
    let spec = ProcessSpec {
        prefix: p.meta.id.clone(),
        program: Program {
            exe: DosPath::new(exe).unwrap(),
            args: args.to_vec(),
            cwd: None,
        },
        extra_env: EnvSet::new(),
        launch_model: LaunchModel::Plain,
        class: ProcClass::Tool,
        qos: Qos::UserInitiated,
        log: UnixPath::new(&log).unwrap(),
        ready: ReadyProbe::LogLine {
            contains: pass.to_owned(),
        },
        ready_deadline: Millis::from_secs(100),
    };
    let io = SessionIo {
        dir: UnixPath::new(case.dir()).unwrap(),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    let r = sup.spawn(spec, &io).await;
    let _ = sup.stop(&p.meta.id, StopTarget::All, StopMode::Kill).await;
    if let Ok(started) = &r {
        let t0 = Instant::now();
        while wtm_sys::procinfo::exists(started.pid) && t0.elapsed() < Duration::from_secs(10) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned();
    if r.is_err() {
        eprintln!("{tag}: {r:?}\n{text}");
    }
    (r.is_ok(), text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn runtime_dappermint_canary() {
    let macos = wtm_runtime::host::host_macos().unwrap();
    if macos.major < 26 {
        // The catalog's own gate (min_macos 26): nothing to run on this Mac.
        eprintln!("dappermint_canary: skipped (macOS {macos} < 26)");
        return;
    }
    let c = catalog();
    let spec = c
        .runtime_specs()
        .into_iter()
        .find(|s| s.artifact.id.as_str() == DAPPERMINT)
        .expect("dappermint is in the catalog");
    let d = DevArtifacts::from_env(c.clone()).unwrap();
    let ids: Vec<ArtifactId> = spec
        .requires
        .iter()
        .map(|r| r.artifact.clone())
        .chain(std::iter::once(spec.artifact.id.clone()))
        .chain(
            c.renderers
                .artifacts
                .iter()
                .map(|a| a.id.clone())
                .filter(|id| {
                    // The canaries' renderers that the onboarding set carries (MoltenVK among them).
                    c.onboarding_set().contains(id)
                }),
        )
        .collect();
    ensure_installed(&d, &ids).await.unwrap();
    let mut case = match WineCase::start("runtime_dappermint_canary", CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => {
            wtm_it::skipped(&why);
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let sup = Supervisor::new(
        SupervisorConfig::new(
            session(),
            &case.dir().join("sup"),
            &case.dir().join("logs"),
            c.signatures.clone(),
        )
        .with_lock(lock),
    );
    let t = trees(&d);
    let data = cache_data(&d);
    let rt = wtm_runtime::installed_runtime(&spec, &c, t.as_ref(), &data).unwrap();
    wtm_runtime::facts::ensure_cache_dirs(&rt).unwrap();
    case.sweep_runtime(rt.root.as_path());
    let s = session();

    // 1. The template and the lane's canaries.
    let (canaries, skipped) = canary::template_canaries(&c, &rt, t.as_ref(), &apps());
    let b = Builder {
        data: &data,
        runtime: &rt,
        env: ProbeEnv {
            host: &sup,
            runtime: &rt,
            scratch: wtm_runtime::template::templates_dir(&data),
            logs: case.dir().join("probe-logs"),
            events: Arc::new(NullSink),
            cancel: CancellationToken::new(),
        },
        owner: Owner {
            user: &s.user,
            home: s.home.as_path(),
        },
        canaries,
        skipped: skipped.clone(),
    };
    let built = wtm_prefix::template::ensure(&b, false).await;
    // 1b. The media pre-warm, as the product's `ensure_template` runs it after a ready template.
    let prewarm = match &built {
        Ok(built) if built.report.ready => {
            wtm_prefix::template::media_prewarm(
                &b.env,
                &built.prefix,
                canary::media_prewarm(&apps()),
            )
            .await
        }
        _ => wtm_prefix::template::Prewarm::NotNeeded,
    };
    let asf = ships_asf_demuxer(&rt);

    // 2. mfplay on MP4 and WMV in a Scoped clone (c:, y:), then the letters it kept.
    let mut mp4 = false;
    let mut wmv = false;
    let mut wmv_log = String::new();
    let mut kept = Vec::new();
    let mut not_reserved = vec!["(not run)".to_owned()];
    let mut image_kind = String::from("-");
    let mut profile = String::from("-");
    let mut real_dirs = false;
    if let Ok(built) = &built
        && built.report.ready
    {
        let id = PrefixId::scratch("dappermint", &rt.spec.artifact.sha8()).unwrap();
        let map: Vec<DriveMap> = wtm_prefix::drives::runtime_data(&rt).into_iter().collect();
        let req = CreateRequest {
            id: id.clone(),
            role: PrefixRole::Scratch,
            drives: DrivePolicy::Scoped { map },
            user_dirs: UserDirPolicy::RealDirs,
        };
        let p = wtm_prefix::create::from_template(
            &built.prefix,
            &rt,
            &case.dir().join("prefixes").join(id.as_str()),
            &req,
            &Owner {
                user: &s.user,
                home: s.home.as_path(),
            },
        )
        .unwrap()
        .prefix;
        case.wine_prefix(&p, &rt, &s);
        if let Some(u) = wtm_prefix::userdirs::windows_user(p.pfx.as_path(), &s.user) {
            real_dirs = wtm_prefix::userdirs::ALL.iter().all(|d| {
                wtm_prefix::userdirs::state(p.pfx.as_path(), &u, *d)
                    == wtm_prefix::userdirs::DirState::Real
            });
            profile = u;
        }
        let media = p.pfx.as_path().join("drive_c/wintomac-media");
        std::fs::create_dir_all(&media).unwrap();
        let bin = wtm_it::repo_root().join("testapps/bin");
        for f in ["mfplay.exe", "clip.mp4", "clip.wmv"] {
            std::fs::copy(bin.join(f), media.join(f))
                .unwrap_or_else(|e| panic!("{f}: {e} (run `cargo xtask testapps`)"));
        }
        sup.attach(&p, &rt).await.unwrap();
        // A mounted removable volume before the clone's first Wine start, through to its end.
        let mut image = DiskImage::attach(case.dir());
        image_kind = image.kind();
        for clip in ["clip.mp4", "clip.wmv"] {
            let args = vec![
                "--clip".to_owned(),
                format!("C:\\wintomac-media\\{clip}"),
                "--timeout".to_owned(),
                "100".to_owned(),
            ];
            let (ok, log) = run_until(
                &case,
                &sup,
                &p,
                "C:\\wintomac-media\\mfplay.exe",
                &args,
                "PASS ",
                clip,
            )
            .await;
            if clip == "clip.mp4" {
                mp4 = ok;
            } else {
                (wmv, wmv_log) = (ok, log);
            }
        }
        let t0 = Instant::now();
        while wtm_prefix::server::server_running(p.pfx.as_path())
            && t0.elapsed() < Duration::from_secs(40)
        {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        kept = letters(p.pfx.as_path());
        not_reserved = unreserved(p.pfx.as_path());
        image.detach();
    }
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    let finished = case.finish();

    let built = built.unwrap_or_else(|e| panic!("template: {e:?}"));
    let results = &built.report.results;
    let passed: Vec<String> = results
        .iter()
        .filter(|r| r.passed)
        .map(|r| r.canary.to_string())
        .collect();
    let failed: Vec<String> = results
        .iter()
        .filter(|r| !r.passed)
        .map(|r| r.canary.to_string())
        .collect();
    let skipped_ids: Vec<String> = built
        .skipped
        .iter()
        .map(|s| format!("{}({})", s.id, s.why))
        .collect();
    eprintln!(
        "dappermint_canary: ready={} profile={profile} prewarm={} passed={} failed={} skipped={} \
         mp4={mp4} wmv={wmv} asf={} letters={} reserved={} image={image_kind}",
        built.report.ready,
        match &prewarm {
            wtm_prefix::template::Prewarm::Ran {
                passed, elapsed, ..
            } => format!("ran:{passed}:{}ms", elapsed.as_millis()),
            other => format!("{other:?}"),
        },
        passed.join(","),
        failed.join(","),
        skipped_ids.join(";"),
        if asf { "yes" } else { "no" },
        kept.join(","),
        if not_reserved.is_empty() {
            "all".to_owned()
        } else {
            format!("missing:{}", not_reserved.join(","))
        }
    );
    assert!(built.report.ready, "{:?}", built.report);
    assert!(
        real_dirs,
        "the clone's profile {profile:?} has its six folders as real directories"
    );
    for app in ["hello64", "hello32"] {
        assert!(
            results.iter().any(|r| r.app.starts_with(app) && r.passed),
            "{app}: {results:?}"
        );
    }
    for app in ["d3d9tri32", "vktri32"] {
        let ran: Vec<_> = results.iter().filter(|r| r.app.starts_with(app)).collect();
        assert!(
            !ran.is_empty(),
            "{app} ran on this lane: {results:?}; skipped {skipped_ids:?}"
        );
        assert!(ran.iter().all(|r| r.passed), "{app} failed: {results:?}");
    }
    assert!(
        built
            .skipped
            .iter()
            .any(|s| s.id.contains("dxmt") && s.why.contains("no install strategy")),
        "DXMT is reported as having no install strategy here: {skipped_ids:?}"
    );
    assert!(mp4, "mfplay played the MP4 clip");
    if asf {
        assert!(wmv, "mfplay played the WMV clip");
    } else {
        assert!(
            wmv || wmv_log.contains(NO_MEDIA_SOURCE),
            "without GStreamer's ASF demuxer the WMV clip fails only for want of a media source \
             ({NO_MEDIA_SOURCE}): {wmv_log}"
        );
    }
    assert_eq!(
        kept,
        ["c:", "y:"],
        "the reservation held on winecx-gptk 4.8.1 with a disk image mounted ({image_kind})"
    );
    assert!(
        not_reserved.is_empty(),
        "every other letter keeps its reservation: {not_reserved:?}"
    );
    assert!(report.is_clean(), "{report:?}");
    let swept = finished.unwrap_or_else(|e| panic!("{e}"));
    assert!(swept.sweep.is_clean(), "{:?}", swept.sweep);
}
