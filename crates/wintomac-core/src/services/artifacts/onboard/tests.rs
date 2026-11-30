//! The `Onboard` job without Wine or network: its order and sequencing over fake steps, and the
//! product steps' install, deferred step 8, template step and space preflight over a real store
//! with archives already in `downloads/`.

use super::*;
use crate::api::JobDone;
use crate::wiring::{DataRoot, Seams};
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;
use wtm_fetch::{CatalogFile, FetchOptions, Fetcher};
use wtm_model::catalog::{ArchiveFormat, ArchiveSpec};
use wtm_model::{
    ArtifactRef, CoreEvent, ErrorKind, JobEvent, JobState, Provenance, SourceStatus, UnixPath,
    Verification,
};

fn plan() -> OnboardPlan {
    OnboardPlan::of(catalog().unwrap()).unwrap()
}

fn ids(plan: &OnboardPlan) -> Vec<String> {
    plan.specs.iter().map(|s| s.id().to_string()).collect()
}

#[test]
fn the_onboarding_set_installs_requirements_before_the_runtime_that_needs_them() {
    let p = plan();
    let ids = ids(&p);
    assert_eq!(ids.len(), 9, "{ids:?}");
    assert_eq!(p.steps(), 11);
    assert!(
        ids.iter().any(|i| i == "component/steamsetup-20240520"),
        "a clean machine builds the Steam client from it: {ids:?}"
    );
    let sik = ids
        .iter()
        .position(|i| i == "runtime/sikarugir-11.0_1")
        .unwrap();
    let gcenx = ids
        .iter()
        .position(|i| i == "runtime/gcenx-wine-devel-11.21")
        .unwrap();
    assert!(gcenx < sik, "the dylib provider first: {ids:?}");
    let first_runtime = ids.iter().position(|i| i.starts_with("runtime/")).unwrap();
    assert!(
        ids[first_runtime..]
            .iter()
            .all(|i| i.starts_with("runtime/")),
        "renderer archives and components before every runtime: {ids:?}"
    );
    assert_eq!(p.template_runtime.as_str(), "runtime/sikarugir-11.0_1");
    let mut sorted = ids.clone();
    sorted.sort();
    let mut set: Vec<String> = catalog()
        .unwrap()
        .onboarding_set()
        .iter()
        .map(ToString::to_string)
        .collect();
    set.sort();
    assert_eq!(sorted, set, "exactly the onboarding set");
}

// ---- the sequencing, over fake steps -------------------------------------------------------------

/// Records every call; fails the first call named `fail_at` once with `fail_kind`.
#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<String>>,
    installed: Mutex<BTreeSet<ArtifactId>>,
    fail_at: Mutex<Option<(String, ErrorKind)>>,
    /// Cancels the job from inside this call (then returns `Ok`).
    cancel_at: Mutex<Option<String>>,
    /// Whether the template's report says ready.
    ready: Mutex<bool>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            ready: Mutex::new(true),
            ..Fake::default()
        }
    }
}

impl Fake {
    fn call(&self, name: String, cx: Option<&JobCx>) -> Result<(), CoreError> {
        self.calls.lock().unwrap().push(name.clone());
        if self.cancel_at.lock().unwrap().as_deref() == Some(&name)
            && let Some(cx) = cx
        {
            cx.cancel.cancel();
        }
        let mut f = self.fail_at.lock().unwrap();
        if f.as_ref().is_some_and(|(at, _)| *at == name) {
            let (_, kind) = f.take().unwrap();
            return Err(CoreError::new(kind, format!("injected at {name}")));
        }
        Ok(())
    }

    fn take_calls(&self) -> Vec<String> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }
}

#[async_trait]
impl OnboardSteps for Fake {
    async fn preflight(&self, _specs: &[InstallSpec]) -> Result<(), CoreError> {
        self.call("preflight".into(), None)
    }

    async fn install(
        &self,
        spec: &InstallSpec,
        cx: &JobCx,
    ) -> Result<InstalledArtifact, CoreError> {
        let already = self.installed.lock().unwrap().contains(spec.id());
        let verb = if already { "already" } else { "install" };
        self.call(format!("{verb} {}", spec.id()), Some(cx))?;
        // The transaction's own steps arrive as phases of the onboarding step.
        cx.progress.step(2, 8, "fetch");
        cx.progress.bytes("fetch", 10, Some(10));
        self.installed.lock().unwrap().insert(spec.id().clone());
        Ok(InstalledArtifact {
            artifact: spec.artifact.clone(),
            kind: spec.kind(),
            root: UnixPath::new("/nonexistent/artifact").unwrap(),
        })
    }

    async fn template(&self, runtime: &InstalledArtifact, cx: &JobCx) -> Result<(), CoreError> {
        self.call(format!("template {}", runtime.artifact.id), Some(cx))
    }

    async fn canaries(&self, runtime: &InstalledArtifact) -> Result<ValidationReport, CoreError> {
        self.call("canaries".into(), None)?;
        Ok(report(runtime, *self.ready.lock().unwrap()))
    }
}

/// A validation report of `runtime`'s template: one passed and one failed optional canary.
fn report(runtime: &InstalledArtifact, ready: bool) -> ValidationReport {
    let result = |id: &str, passed: bool| wtm_model::CanaryResult {
        canary: id.parse().unwrap(),
        app: format!("{id}.exe"),
        renderer: None,
        bitness: wtm_model::Bitness::X64,
        passed,
        elapsed: wtm_model::Millis(10),
        signature: None,
    };
    ValidationReport {
        runtime: runtime.artifact.clone(),
        template: wtm_runtime::template::template_id(&runtime.artifact),
        profile_rev: wtm_runtime::template::TEMPLATE_REV,
        ready,
        results: vec![
            result("hello64", true),
            result("d3d9tri32-x86-wined3d-gl", ready),
        ],
    }
}

fn services() -> Services {
    Services::for_tests(Seams::new())
}

/// Every job event the bus carries, in order.
fn record(s: &Services) -> Arc<Mutex<Vec<JobEvent>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    s.bus.add(Arc::new(move |e: CoreEvent| {
        if let CoreEvent::Job(j) = e {
            sink.lock().unwrap().push(j);
        }
    }));
    seen
}

async fn start(s: &Services, fake: &Arc<Fake>, plan: &OnboardPlan) -> wtm_model::JobId {
    let (fake, plan) = (fake.clone(), plan.clone());
    s.jobs.start(&JobKind::Onboard, LABEL, move |cx: JobCx| {
        let (fake, plan) = (fake.clone(), plan.clone());
        async move { run(fake.as_ref(), &plan, &cx).await }
    })
}

async fn wait(s: &Services, job: wtm_model::JobId) -> Result<JobDone, CoreError> {
    tokio::time::timeout(Duration::from_secs(30), s.jobs.wait(job))
        .await
        .expect("the job ended")
}

/// What a clean run calls, in order (`verb` per install).
fn clean_calls(plan: &OnboardPlan, verb: &str) -> Vec<String> {
    let mut v = vec!["preflight".to_owned()];
    v.extend(plan.specs.iter().map(|s| format!("{verb} {}", s.id())));
    v.push(format!("template {}", plan.template_runtime));
    v.push("canaries".into());
    v
}

#[tokio::test]
async fn one_step_per_artifact_then_the_template_then_the_canaries() {
    let s = services();
    let seen = record(&s);
    let p = plan();
    let fake = Arc::new(Fake::new());
    let job = start(&s, &fake, &p).await;
    let done = wait(&s, job).await.unwrap();
    let JobResult::Onboard(r) = &done.result else {
        panic!("{:?}", done.result);
    };
    assert_eq!(r.installed.len(), p.specs.len(), "the whole set, in order");
    assert_eq!(done.kind, wtm_model::JobKindTag::Onboard);
    assert_eq!(fake.take_calls(), clean_calls(&p, "install"));
    let events = seen.lock().unwrap().clone();
    let steps: Vec<(u16, u16, String)> = events
        .iter()
        .filter_map(|e| match e {
            JobEvent::Step {
                step, of, label, ..
            } => Some((*step, *of, label.clone())),
            _ => None,
        })
        .collect();
    let mut want: Vec<(u16, u16, String)> = ids(&p)
        .into_iter()
        .enumerate()
        .map(|(i, id)| (u16::try_from(i + 1).unwrap(), 11, id))
        .collect();
    want.push((10, 11, TEMPLATE_STEP.into()));
    want.push((11, 11, CANARIES_STEP.into()));
    assert_eq!(
        steps, want,
        "the transaction's own steps are phases, not job steps"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            JobEvent::Progress { phase, .. } if phase == "fetch"
        )),
        "{events:?}"
    );
    assert!(matches!(events.first(), Some(JobEvent::Started { label, .. }) if label == LABEL));
    assert!(matches!(events.last(), Some(JobEvent::Finished { .. })));
}

#[tokio::test]
async fn a_failure_at_any_step_fails_the_job_and_the_next_run_resumes_there() {
    let p = plan();
    let mut points = vec!["preflight".to_owned()];
    points.extend(p.specs.iter().map(|s| format!("install {}", s.id())));
    points.push(format!("template {}", p.template_runtime));
    points.push("canaries".into());
    let best_effort: Vec<String> = p
        .specs
        .iter()
        .filter(|s| super::best_effort(s.kind()))
        .map(|s| format!("install {}", s.id()))
        .collect();
    for (k, at) in points.iter().enumerate() {
        if best_effort.contains(at) {
            // A component's failure does not end the job (the next test).
            continue;
        }
        let s = services();
        let fake = Arc::new(Fake::new());
        *fake.fail_at.lock().unwrap() = Some((at.clone(), ErrorKind::Network));
        let job = start(&s, &fake, &p).await;
        let e = wait(&s, job).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Network, "{at}");
        assert!(
            matches!(
                s.jobs.state(job),
                Some(JobState::Failed {
                    retryable: true,
                    ..
                })
            ),
            "{at}: {:?}",
            s.jobs.state(job)
        );
        let first = fake.take_calls();
        assert_eq!(first.last(), Some(at), "it stopped at {at}");
        assert_eq!(first.len(), k + 1, "{at}: {first:?}");
        // The next run: what was done is skipped (an installed artifact goes to its step 8 only).
        let job = start(&s, &fake, &p).await;
        wait(&s, job).await.unwrap();
        let again = fake.take_calls();
        let installed_before = k.saturating_sub(1).min(p.specs.len());
        let mut want = clean_calls(&p, "install");
        for (i, spec) in p.specs.iter().enumerate().take(installed_before) {
            want[i + 1] = format!("already {}", spec.id());
        }
        assert_eq!(again, want, "rerun after a failure at {at}");
    }
}

/// SteamSetup (Valve's CDN, a TOFU pin) failing, as on a network that blocks Valve or after Valve
/// publishes new bytes, costs the Steam client only: every runtime, the template and the canaries
/// still run, the job succeeds without it, and the next onboarding fetches it again.
#[tokio::test]
async fn a_component_that_fails_leaves_the_engine_alone_and_the_next_run_retries_it() {
    let p = plan();
    let setup = p
        .specs
        .iter()
        .find(|s| s.id().as_str() == "component/steamsetup-20240520")
        .expect("SteamSetup is in the onboarding set");
    assert!(super::best_effort(setup.kind()));
    assert!(
        p.specs
            .iter()
            .filter(|s| super::best_effort(s.kind()))
            .all(|s| s.kind() == ArtifactKind::Component),
        "runtimes and renderers are never best effort"
    );
    for kind in [ErrorKind::Network, ErrorKind::Integrity] {
        let s = services();
        let fake = Arc::new(Fake::new());
        let at = format!("install {}", setup.id());
        *fake.fail_at.lock().unwrap() = Some((at.clone(), kind));
        let job = start(&s, &fake, &p).await;
        let done = wait(&s, job).await.unwrap();
        assert_eq!(s.jobs.state(job), Some(JobState::Succeeded), "{kind:?}");
        assert_eq!(
            fake.take_calls(),
            clean_calls(&p, "install"),
            "{kind:?}: every step ran"
        );
        let JobResult::Onboard(r) = &done.result else {
            panic!("{:?}", done.result);
        };
        assert_eq!(r.installed.len(), p.specs.len() - 1, "{kind:?}");
        assert!(!r.installed.contains(&setup.artifact), "{kind:?}");
        // The next run: the rest is installed, SteamSetup is fetched again.
        let job = start(&s, &fake, &p).await;
        wait(&s, job).await.unwrap();
        let again = fake.take_calls();
        assert!(again.contains(&at), "{kind:?}: {again:?}");
        assert_eq!(
            again.iter().filter(|c| c.starts_with("install ")).count(),
            1,
            "{kind:?}: only SteamSetup is fetched: {again:?}"
        );
    }
}

#[tokio::test]
async fn the_canaries_step_reports_each_verdict_and_refuses_a_template_that_is_not_ready() {
    let s = services();
    let seen = record(&s);
    let p = plan();
    let fake = Arc::new(Fake::new());
    let job = start(&s, &fake, &p).await;
    wait(&s, job).await.unwrap();
    let phases: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            JobEvent::Progress { phase, .. } if phase.contains(' ') => Some(phase.clone()),
            _ => None,
        })
        .collect();
    // Progress is coalesced to 10 Hz: the last verdict (the step's complete count) always
    // reaches the bus.
    assert_eq!(
        phases.last().map(String::as_str),
        Some("d3d9tri32-x86-wined3d-gl pass"),
        "{phases:?}"
    );
    let s = services();
    let fake = Arc::new(Fake::new());
    *fake.ready.lock().unwrap() = false;
    let job = start(&s, &fake, &p).await;
    let e = wait(&s, job).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Conflict, "{e:?}");
    assert!(e.message.contains("not ready"), "{e:?}");
    assert_eq!(
        fake.take_calls().last().map(String::as_str),
        Some("canaries")
    );
}

/// Every event the bus carries, in order.
fn record_all(s: &Services) -> Arc<Mutex<Vec<CoreEvent>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    s.bus
        .add(Arc::new(move |e: CoreEvent| sink.lock().unwrap().push(e)));
    seen
}

/// Row 38 of the M3 sitting: `/welcome` sat at "Installing… 100%" after the job succeeded, because
/// the product core never said an artifact was installed, so the page never read the list again.
/// Each committed artifact is announced as it lands, and the template's report before the job's
/// end; a component that failed (best effort) is not announced.
#[tokio::test]
async fn the_ui_hears_each_installed_artifact_and_the_report_before_the_job_ends() {
    let p = plan();
    let setup = p
        .specs
        .iter()
        .find(|s| s.kind() == ArtifactKind::Component)
        .expect("a component in the onboarding set")
        .clone();
    for failing_component in [false, true] {
        let s = services();
        let seen = record_all(&s);
        let fake = Arc::new(Fake::new());
        if failing_component {
            *fake.fail_at.lock().unwrap() =
                Some((format!("install {}", setup.id()), ErrorKind::Network));
        }
        let job = start(&s, &fake, &p).await;
        wait(&s, job).await.unwrap();
        let events = seen.lock().unwrap().clone();
        let installed: Vec<ArtifactRef> = events
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Artifact(ArtifactEvent::Installed { artifact }) => {
                    Some(artifact.clone())
                }
                _ => None,
            })
            .collect();
        let want: Vec<ArtifactRef> = p
            .specs
            .iter()
            .filter(|s| !(failing_component && s.id() == setup.id()))
            .map(|s| s.artifact.clone())
            .collect();
        assert_eq!(installed, want, "failing component: {failing_component}");
        let at = |pred: &dyn Fn(&CoreEvent) -> bool| events.iter().position(pred);
        let validated = at(&|e| {
            matches!(
                e,
                CoreEvent::Artifact(ArtifactEvent::Validated { report })
                    if report.ready && report.runtime.id == p.template_runtime
            )
        })
        .expect("the template's report is announced");
        let runtime = at(&|e| {
            matches!(e, CoreEvent::Artifact(ArtifactEvent::Installed { artifact })
                if artifact.id == p.template_runtime)
        })
        .expect("the runtime is announced");
        let finished = at(&|e| matches!(e, CoreEvent::Job(JobEvent::Finished { .. })))
            .expect("the job finished");
        assert!(
            runtime < validated && validated < finished,
            "installs, then the report, then the job's end: {events:?}"
        );
    }
}

#[tokio::test]
async fn no_space_interrupts_the_job_and_a_resume_finishes_it() {
    let s = services();
    let p = plan();
    let fake = Arc::new(Fake::new());
    *fake.fail_at.lock().unwrap() = Some(("preflight".into(), ErrorKind::NoSpace));
    let job = start(&s, &fake, &p).await;
    assert_eq!(wait(&s, job).await.unwrap_err().kind, ErrorKind::NoSpace);
    assert!(matches!(
        s.jobs.state(job),
        Some(JobState::Interrupted { error: Some(_) })
    ));
    assert_eq!(fake.take_calls(), ["preflight"]);
    s.jobs.resume(job).unwrap();
    wait(&s, job).await.unwrap();
    assert_eq!(fake.take_calls(), clean_calls(&p, "install"));
    assert_eq!(s.jobs.state(job), Some(JobState::Succeeded));
}

#[tokio::test]
async fn a_cancelled_job_stops_before_its_next_step() {
    let s = services();
    let p = plan();
    let fake = Arc::new(Fake::new());
    let second = format!("install {}", p.specs[1].id());
    *fake.cancel_at.lock().unwrap() = Some(second.clone());
    let job = start(&s, &fake, &p).await;
    assert!(wait(&s, job).await.unwrap_err().is_cancellation());
    assert_eq!(s.jobs.state(job), Some(JobState::Cancelled));
    let calls = fake.take_calls();
    assert_eq!(calls.last(), Some(&second), "{calls:?}");
}

#[tokio::test]
async fn onboard_needs_the_supervisor_before_any_job_starts() {
    let t = tempfile::tempdir().unwrap();
    let mut s = services();
    s.root = DataRoot::custom(t.path().to_path_buf());
    let e = onboard(&s).await.unwrap_err();
    assert!(crate::is_not_implemented(&e), "{e:?}");
    assert!(
        e.detail.as_deref().unwrap_or("").contains("WP-1.5"),
        "{e:?}"
    );
    assert!(s.jobs.snapshot().is_empty(), "no job was started");
    assert!(
        !t.path().join("state.sqlite").exists(),
        "nothing was written"
    );
}

// ---- the product steps over a real store -------------------------------------------------------

/// A one-file artifact whose archive is already in `downloads/` (no network: the URL is refused).
/// Also the artifact services' tests' (`artifacts::tests`).
pub(in crate::services::artifacts) fn file_spec(
    id: &str,
    bytes: &[u8],
    file: CatalogFile,
) -> InstallSpec {
    let sha256 = wtm_store::tree::sha256_bytes(bytes);
    let urls = vec!["http://127.0.0.1:9/payload.bin".to_owned()];
    InstallSpec {
        artifact: ArtifactRef {
            id: id.parse().unwrap(),
            version: "1".into(),
            sha256,
        },
        archive: ArchiveSpec {
            format: ArchiveFormat::File,
            size: bytes.len() as u64,
            unpacked_size: Some(bytes.len() as u64),
            sha256,
            urls: urls.clone(),
            verification: Verification::UpstreamDigest,
            first_seen: None,
        },
        provenance: Provenance {
            urls,
            verification: Verification::UpstreamDigest,
            first_seen: None,
            licence: "MIT".into(),
            source: SourceStatus::Missing {
                note: "test fixture".into(),
            },
            redistributable: false,
        },
        file,
        unix_arch: None,
        entry: None,
        onboarding: true,
        user_fetched: false,
        min_macos: None,
        catalog_rev: None,
        required: Vec::new(),
        macho: Vec::new(),
    }
}

/// A step-8 hook that records what it prepared.
#[derive(Default)]
struct Recorder(Mutex<Vec<ArtifactId>>);

#[async_trait]
impl PrepareHook for Recorder {
    fn name(&self) -> &str {
        "build-template"
    }

    fn applies(&self, _a: &InstalledArtifact) -> bool {
        true
    }

    async fn prepare(&self, a: &InstalledArtifact, _cx: &JobCx) -> Result<(), CoreError> {
        self.0.lock().unwrap().push(a.artifact.id.clone());
        Ok(())
    }
}

fn product(root: &std::path::Path, hook: Arc<Recorder>) -> ProductSteps {
    let store = Arc::new(Store::open(wtm_store::Paths::custom(root)).unwrap());
    let fetch = FetchOptions {
        attempts_per_url: 1,
        backoff_base: Duration::from_millis(1),
        backoff_max: Duration::from_millis(1),
        connect_timeout: Duration::from_secs(1),
        read_timeout: Duration::from_secs(1),
    };
    let deferred: Arc<dyn PrepareHook> = Arc::new(RenderersOnly(hook.clone()));
    let installer = Installer::new(store.clone(), Fetcher::new(fetch).unwrap()).with_hook(deferred);
    ProductSteps {
        store,
        installer,
        template: hook,
        journal: None,
    }
}

/// Keeps `bytes` as a downloaded archive of the store at `root` (no fetch needed).
pub(in crate::services::artifacts) fn keep_archive(root: &std::path::Path, bytes: &[u8]) {
    let p = wtm_store::Paths::custom(root);
    std::fs::create_dir_all(p.downloads()).unwrap();
    let hex = wtm_store::tree::sha256_bytes(bytes).to_hex();
    std::fs::write(p.download_archive(&hex), bytes).unwrap();
}

#[tokio::test]
async fn the_product_steps_install_defer_the_runtime_hook_and_build_its_template_after() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("data");
    let renderer = file_spec("renderer/fake-1", b"renderer bytes", CatalogFile::Renderers);
    let runtime = file_spec("runtime/fake-1", b"runtime bytes", CatalogFile::Runtimes);
    keep_archive(&root, b"renderer bytes");
    keep_archive(&root, b"runtime bytes");
    let hook = Arc::new(Recorder::default());
    let steps = product(&root, hook.clone());
    let cx = JobCx::detached();
    steps
        .preflight(&[renderer.clone(), runtime.clone()])
        .await
        .unwrap();
    let r = steps.install(&renderer, &cx).await.unwrap();
    let rt = steps.install(&runtime, &cx).await.unwrap();
    assert_eq!(r.kind, ArtifactKind::Renderer);
    assert!(rt.root.as_path().join("payload.bin").is_file(), "{rt:?}");
    assert_eq!(
        *hook.0.lock().unwrap(),
        [renderer.id().clone()],
        "a runtime's step 8 waits for the template step"
    );
    steps.template(&rt, &cx).await.unwrap();
    assert_eq!(
        *hook.0.lock().unwrap(),
        [renderer.id().clone(), runtime.id().clone()]
    );
    // Step N+2 reads the template's report (written by BuildTemplate; here by hand).
    assert_eq!(
        steps.canaries(&rt).await.unwrap_err().kind,
        ErrorKind::Internal,
        "no report yet"
    );
    let want = report(&rt, true);
    let dir = wtm_runtime::template::template_dir(&root, &want.template);
    std::fs::create_dir_all(&dir).unwrap();
    wtm_prefix::template::write_report(&dir, &want).unwrap();
    assert_eq!(steps.canaries(&rt).await.unwrap(), want);
    // A rerun installs nothing again; the deferred hook still leaves the runtime alone.
    let again = steps.install(&runtime, &cx).await.unwrap();
    assert_eq!(again, rt);
    assert_eq!(hook.0.lock().unwrap().len(), 2);
    let installed = steps.store.installed().unwrap();
    assert_eq!(installed.len(), 2);
}

#[tokio::test]
async fn the_preflight_counts_only_what_is_missing_and_refuses_with_both_numbers() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("data");
    let hook = Arc::new(Recorder::default());
    let steps = product(&root, hook);
    let mut huge = file_spec("renderer/huge-1", b"x", CatalogFile::Renderers);
    huge.archive.unpacked_size = Some(1 << 60);
    let e = steps.preflight(&[huge]).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::NoSpace, "{e:?}");
    let space = e.space.expect("required and available");
    assert!(space.required.0 > space.available.0, "{space:?}");
    // A missing archive with nowhere to fetch it from is a network failure, as for `install`.
    let gone = file_spec("renderer/gone-1", b"not kept", CatalogFile::Renderers);
    let e = steps.install(&gone, &JobCx::detached()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Network, "{e:?}");
}
