//! The `Onboard` job: "Install the game engine" (ARCHITECTURE §8.3, §16.2 `/welcome`, §11.1 T0;
//! CCR-1.9-1). Owner: WP-3.6 (Team Quality), by Core's decision (contract-changes "Core: int/m3
//! before wave B" item 3).
//!
//! One `JobKind::Onboard` job, `N + 2` steps (`JobEvent::Step` labels the UI shows):
//!
//! | Step | Label | What |
//! |---|---|---|
//! | 1..=N | the artifact id | one artifact of `Catalog::onboarding_set()` through the install transaction (§8.1 steps 1–8), in [`install_order`]: renderer archives and components, then the dylib provider, then the runtime that requires it. The step's progress is that artifact's: bytes with phase `fetch` or `extract`, and the transaction's step names (`reserve`, `verify`, …) as phases. Step 8 runs the renderers' hook (kept templates validated against the new renderer); a runtime's step 8 (`BuildTemplate`) is deferred to step N+1. A component's failure does not end the job ([`best_effort`]). |
//! | N+1 | `template` | step 8 of the onboarding CX runtime (Sikarugir in v1): `BuildTemplate` (`wineboot -i`, the profile, the template's canaries in a throwaway clone: "a few small test windows will flash", §16.2) and the media pre-warm, through WP-1.2's step-8 hook (`services::prefix::template_hook`). |
//! | N+2 | `canaries` | the template's canary verdicts, read from its validation report (`templates/<id>/`): one progress report per canary (phase `<canary id> pass|fail`), a log line per failed one (its renderer is disabled for this runtime, §9.1 step 5), and the step fails `conflict` unless every required canary passed (the template is `ready`). |
//!
//! The canaries run inside `BuildTemplate` (`wtm_prefix::template`), so step N+2 reports what
//! N+1 measured rather than running Wine again; T0's budget (§11.1: template ≤ 45 s cold with its
//! five canaries) covers exactly these. The canary *validation set* of `wintomac canary` (one case
//! per renderer, about 17 windows) is not part of onboarding.
//!
//! - **Resumable.** Every step is idempotent, so a resume (`JobManager::resume` after
//!   `Interrupted`) or a new `onboard()` after a failure runs the job again: a committed artifact
//!   skips to its step 8, a kept archive skips its download, a `.part` resumes with
//!   `Range`/`If-Range`, a ready template is kept.
//! - **Space.** Before anything is fetched, the not-yet-installed artifacts' estimates (archive +
//!   1.2 × unpacked, §5 "Storage") are checked together against the free space and the reserve:
//!   `NoSpace` (with both numbers) interrupts the job, and a resume once space is freed continues.
//! - **Errors** are `InstallArtifact`'s (`network`, `no_space`, `integrity`, `not_found`, …,
//!   §16.2's onboarding failure paths), unchanged, except a component's ([`best_effort`]): it is
//!   logged and the job goes on without it.
//! - **The journal** (`state.sqlite`) records the job and each completed step.
//! - **Needs the supervisor:** the template and its canaries run Wine through the wired
//!   `PrefixProcesses` (and a game launch needs the `LaunchModelDriver` right after onboarding);
//!   without them `onboard()` fails `not_implemented(…, WP-1.5)` before any job starts, as on the
//!   M0 core.
//! - **Result:** `JobResult::None` (Core's shape). What a run did is in the events and the logs.
//! - **Events.** Each committed artifact is announced as it lands (`ArtifactEvent::Installed`, so
//!   `/welcome`'s engine step reads "Installed" as soon as the runtimes and renderers are in), and
//!   step N+2 announces the template's report (`ArtifactEvent::Validated`) before its verdict; a
//!   failed component announces nothing.

use super::{Services, announce, catalog, installer, open_store, prepare_hooks};
use crate::api::{JobIdDto, JobResult, OnboardResult};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::time::Instant;
use wtm_fetch::{InstallRequest, InstallSpec, Installer, PrepareHook};
use wtm_model::catalog::Catalog;
use wtm_model::{
    ArtifactEvent, ArtifactId, ArtifactKind, Bytes, CoreError, InstalledArtifact, JobCx, JobKind,
    Millis, Progress, ProgressObserver, ProgressSink, ProgressUnit, ValidationReport,
};
use wtm_store::Store;

/// The job's label (FakeCore's too).
pub(crate) const LABEL: &str = "Installing the game engine";
/// The label of step N+1.
pub(crate) const TEMPLATE_STEP: &str = "template";
/// The label of step N+2.
pub(crate) const CANARIES_STEP: &str = "canaries";

/// What one onboarding run installs and prepares.
#[derive(Debug, Clone)]
pub(crate) struct OnboardPlan {
    /// The onboarding set in install order ([`install_order`]).
    pub(crate) specs: Vec<InstallSpec>,
    /// The runtime whose template step N+1 builds (the onboarding CX runtime).
    pub(crate) template_runtime: ArtifactId,
}

impl OnboardPlan {
    /// The plan of the compiled-in catalog.
    pub(crate) fn of(c: &Catalog) -> Result<OnboardPlan, CoreError> {
        let specs = install_order(c)?;
        let template_runtime = c
            .runtime_specs()
            .into_iter()
            .find(|r| r.lane.as_str() == "cx" && specs.iter().any(|s| s.id() == &r.artifact.id))
            .map(|r| r.artifact.id)
            .ok_or_else(|| CoreError::not_found("the catalog has no onboarding CX runtime"))?;
        Ok(OnboardPlan {
            specs,
            template_runtime,
        })
    }

    /// The number of steps: one per artifact, then the template and the canaries.
    pub(crate) fn steps(&self) -> u16 {
        u16::try_from(self.specs.len() + 2).unwrap_or(u16::MAX)
    }
}

/// The onboarding set in the order the job installs it: every artifact that is not a runtime (in
/// catalog order), then the runtimes, each after the onboarding runtimes it requires (the dylib
/// provider before Sikarugir), so a runtime's requirements are committed before its template is
/// built.
pub(crate) fn install_order(c: &Catalog) -> Result<Vec<InstallSpec>, CoreError> {
    let set = c.onboarding_set();
    let mut specs = Vec::with_capacity(set.len());
    for id in &set {
        specs.push(InstallSpec::from_catalog(c, id).ok_or_else(|| {
            CoreError::internal(format!("onboarding artifact {id} has no install spec"))
        })?);
    }
    let requires: BTreeMap<ArtifactId, Vec<ArtifactId>> = c
        .runtime_specs()
        .into_iter()
        .map(|r| {
            let reqs = r.requires.iter().map(|q| q.artifact.clone()).collect();
            (r.artifact.id, reqs)
        })
        .collect();
    let (mut runtimes, mut out): (Vec<InstallSpec>, Vec<InstallSpec>) = specs
        .into_iter()
        .partition(|s| s.kind() == ArtifactKind::Runtime);
    // Requirements first: repeatedly take a runtime none of whose onboarding requirements is
    // still waiting (the catalog's `requires` has no cycles; a cycle would keep catalog order).
    while !runtimes.is_empty() {
        let waiting: Vec<ArtifactId> = runtimes.iter().map(|s| s.id().clone()).collect();
        let next = runtimes
            .iter()
            .position(|s| {
                requires
                    .get(s.id())
                    .is_none_or(|reqs| reqs.iter().all(|r| !waiting.contains(r)))
            })
            .unwrap_or(0);
        out.push(runtimes.remove(next));
    }
    Ok(out)
}

/// Whether an onboarding artifact of `kind` is fetched best effort: a component serves one feature
/// (`SteamSetup.exe`, from Valve's CDN with a TOFU pin, builds the Steam client), not the runtimes
/// and renderers every game needs. So a failed fetch or a changed upstream file costs that feature
/// only: the job logs it and goes on, `/welcome`'s "engine ready" leaves components out
/// (`welcome.ts::engineReady`), and the feature asks for it again (`services::steam::client::
/// setup_source`: `wintomac artifacts install <id>`; a later onboarding retries it).
pub(crate) fn best_effort(kind: ArtifactKind) -> bool {
    kind == ArtifactKind::Component
}

/// The three kinds of work of the job, so the job's sequencing is tested without Wine.
#[async_trait]
pub(crate) trait OnboardSteps: Send + Sync {
    /// Free space for the artifacts of `specs` that are not installed yet, together.
    async fn preflight(&self, specs: &[InstallSpec]) -> Result<(), CoreError>;
    /// One artifact through the install transaction (a runtime's step 8 deferred).
    async fn install(&self, spec: &InstallSpec, cx: &JobCx)
    -> Result<InstalledArtifact, CoreError>;
    /// Step 8 of the template runtime: its ready template.
    async fn template(&self, runtime: &InstalledArtifact, cx: &JobCx) -> Result<(), CoreError>;
    /// The template's canary verdicts (its validation report).
    async fn canaries(&self, runtime: &InstalledArtifact) -> Result<ValidationReport, CoreError>;
    /// Records a completed step in the jobs journal (best effort).
    async fn step_done(&self, _step: u16, _label: &str) {}
}

/// The job body: the steps in order, with a cancellation check between two.
pub(crate) async fn run(
    steps: &dyn OnboardSteps,
    plan: &OnboardPlan,
    cx: &JobCx,
) -> Result<JobResult, CoreError> {
    let started = Instant::now();
    let of = plan.steps();
    steps.preflight(&plan.specs).await?;
    let mut installed: BTreeMap<ArtifactId, InstalledArtifact> = BTreeMap::new();
    let clock = Arc::new(Mutex::new(DownloadClock::default()));
    for (i, spec) in plan.specs.iter().enumerate() {
        cx.check_cancelled()?;
        let step = u16::try_from(i + 1).unwrap_or(u16::MAX);
        cx.progress.step(step, of, spec.id().as_str());
        let a = match steps.install(spec, &counting(cx, &clock)).await {
            Ok(a) => a,
            Err(e)
                if best_effort(spec.kind())
                    && !e.is_cancellation()
                    && !cx.cancel.is_cancelled() =>
            {
                lock(&clock).close();
                tracing::warn!(
                    target: "wintomac",
                    error = %e,
                    "onboarding: {} was not installed; the game engine does not need it, and \
                     `jmac artifacts install {}` (or Install on the Engines page) fetches \
                     it later",
                    spec.id(),
                    spec.id()
                );
                continue;
            }
            Err(e) => return Err(e),
        };
        lock(&clock).close();
        steps.step_done(step, spec.id().as_str()).await;
        announce(
            cx,
            ArtifactEvent::Installed {
                artifact: a.artifact.clone(),
            },
        );
        installed.insert(spec.id().clone(), a);
    }
    cx.check_cancelled()?;
    cx.progress.step(of - 1, of, TEMPLATE_STEP);
    let rt = installed.get(&plan.template_runtime).ok_or_else(|| {
        CoreError::internal(format!(
            "{} is not in the onboarding set",
            plan.template_runtime
        ))
    })?;
    steps.template(rt, &nested(cx)).await?;
    steps.step_done(of - 1, TEMPLATE_STEP).await;
    cx.check_cancelled()?;
    cx.progress.step(of, of, CANARIES_STEP);
    let report = steps.canaries(rt).await?;
    announce(
        cx,
        ArtifactEvent::Validated {
            report: report.clone(),
        },
    );
    let n = u64::try_from(report.results.len()).unwrap_or(u64::MAX);
    for (i, r) in report.results.iter().enumerate() {
        let verdict = if r.passed { "pass" } else { "fail" };
        cx.progress.report(Progress {
            done: wtm_model::Count(u64::try_from(i + 1).unwrap_or(u64::MAX)),
            total: Some(wtm_model::Count(n)),
            unit: ProgressUnit::Items,
            phase: format!("{} {verdict}", r.canary),
        });
        if !r.passed {
            tracing::info!(
                target: "wintomac",
                "onboarding: template canary {} ({}) failed; {} is disabled on {}",
                r.canary,
                r.app,
                r.renderer.as_ref().map_or("its renderer", |x| x.as_str()),
                report.runtime.id
            );
        }
    }
    if !report.ready {
        return Err(CoreError::conflict(
            "the game engine is not ready: a required graphics check failed. Check graphics \
             again, or create a diagnostics bundle on the Diagnostics page and report it",
        )
        .with_detail(format!(
            "the template for {} is not ready (a required canary failed); see `jmac template \
             build {} --rebuild`",
            report.runtime.id, report.runtime.id
        )));
    }
    steps.step_done(of, CANARIES_STEP).await;
    let clock = lock(&clock);
    Ok(JobResult::Onboard(OnboardResult {
        installed: plan
            .specs
            .iter()
            .filter_map(|s| installed.get(s.id()).map(|a| a.artifact.clone()))
            .collect(),
        fetched: clock.fetched,
        download: Millis(u64::try_from(clock.spent.as_millis()).unwrap_or(u64::MAX)),
        template: report.template.clone(),
        canaries_passed: count_of(report.results.iter().filter(|r| r.passed).count()),
        canaries_run: count_of(report.results.len()),
        elapsed: Millis(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
    }))
}

fn count_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn lock(m: &Mutex<DownloadClock>) -> std::sync::MutexGuard<'_, DownloadClock> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the install transaction's `fetch` phases took (bytes reported, from the first report to
/// the last of each artifact), for T0's "plus download time". An artifact whose archive is kept
/// reports none, so a resume counts only what it fetched.
#[derive(Debug, Default)]
struct DownloadClock {
    /// The current artifact's reports: their first instant, their last, and the bytes so far.
    open: Option<(Instant, Instant, u64)>,
    spent: std::time::Duration,
    fetched: Bytes,
}

impl DownloadClock {
    fn report(&mut self, done: u64) {
        let now = Instant::now();
        self.open = Some(match self.open {
            Some((first, _, bytes)) => (first, now, bytes.max(done)),
            None => (now, now, done),
        });
    }

    /// The artifact's fetch ended.
    fn close(&mut self) {
        if let Some((first, last, bytes)) = self.open.take() {
            self.spent += last.duration_since(first);
            self.fetched = self.fetched.saturating_add(Bytes(bytes));
        }
    }
}

/// [`nested`], with the `fetch` phases on `clock`.
fn counting(cx: &JobCx, clock: &Arc<Mutex<DownloadClock>>) -> JobCx {
    JobCx::new(
        cx.cancel.clone(),
        ProgressSink::new(Arc::new(Counting {
            inner: Nested {
                outer: cx.progress.clone(),
            },
            clock: clock.clone(),
        })),
        cx.events.clone(),
    )
}

struct Counting {
    inner: Nested,
    clock: Arc<Mutex<DownloadClock>>,
}

impl ProgressObserver for Counting {
    fn progress(&self, p: &Progress) {
        if p.phase == "fetch" && p.unit == ProgressUnit::Bytes {
            lock(&self.clock).report(p.done.0);
        }
        self.inner.progress(p);
    }

    fn step(&self, step: u16, of: u16, label: &str) {
        self.inner.step(step, of, label);
    }
}

/// A context whose progress steps become phases of the outer step: the install transaction's
/// eight steps and `BuildTemplate`'s two report into one onboarding step.
fn nested(cx: &JobCx) -> JobCx {
    JobCx::new(
        cx.cancel.clone(),
        ProgressSink::new(Arc::new(Nested {
            outer: cx.progress.clone(),
        })),
        cx.events.clone(),
    )
}

struct Nested {
    outer: ProgressSink,
}

impl ProgressObserver for Nested {
    fn progress(&self, p: &Progress) {
        self.outer.report(p.clone());
    }

    fn step(&self, _step: u16, _of: u16, label: &str) {
        self.outer.report(Progress {
            done: wtm_model::Count(0),
            total: None,
            unit: ProgressUnit::Items,
            phase: label.to_owned(),
        });
    }
}

// ---- the product's steps ------------------------------------------------------------------------

/// A step-8 hook with runtimes left out: their `BuildTemplate` is step N+1.
struct RenderersOnly(Arc<dyn PrepareHook>);

#[async_trait]
impl PrepareHook for RenderersOnly {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn applies(&self, a: &InstalledArtifact) -> bool {
        a.kind != ArtifactKind::Runtime && self.0.applies(a)
    }

    async fn prepare(&self, a: &InstalledArtifact, cx: &JobCx) -> Result<(), CoreError> {
        self.0.prepare(a, cx).await
    }
}

/// The steps over the data root's store and WP-1.2's template hook.
struct ProductSteps {
    store: Arc<Store>,
    installer: Installer,
    template: Arc<dyn PrepareHook>,
    journal: Option<Arc<wtm_store::JournalJob>>,
}

#[async_trait]
impl OnboardSteps for ProductSteps {
    async fn preflight(&self, specs: &[InstallSpec]) -> Result<(), CoreError> {
        let (store, specs) = (self.store.clone(), specs.to_vec());
        super::blocking(move || {
            let mut need = Bytes::ZERO;
            for s in &specs {
                let installed = store
                    .installed_build(&s.artifact)?
                    .is_some_and(|i| i.state == wtm_store::IndexState::Installed);
                if installed {
                    continue;
                }
                let kept = store
                    .paths()
                    .download_archive(&s.sha256().to_hex())
                    .exists();
                let e = s.estimate();
                need = need.saturating_add(if kept {
                    Bytes(e.0.saturating_sub(s.archive.size))
                } else {
                    e
                });
            }
            Ok(store.preflight(need)?)
        })
        .await
    }

    async fn install(
        &self,
        spec: &InstallSpec,
        cx: &JobCx,
    ) -> Result<InstalledArtifact, CoreError> {
        let outcome = self
            .installer
            .install(InstallRequest::new(spec), cx)
            .await?;
        Ok(outcome.installed.installed_artifact()?)
    }

    async fn template(&self, runtime: &InstalledArtifact, cx: &JobCx) -> Result<(), CoreError> {
        // Under the runtime's artifact lock, as step 8 runs inside the transaction: an uninstall
        // never removes the tree while its template is built.
        let lock = {
            let (store, id, cancel) = (
                self.store.clone(),
                runtime.artifact.id.clone(),
                cx.cancel.clone(),
            );
            super::blocking(move || {
                Ok(
                    store.lock_artifact(&id, wtm_store::store::ARTIFACT_LOCK_WAIT, &|| {
                        cancel.is_cancelled()
                    })?,
                )
            })
            .await?
        };
        let r = self.template.prepare(runtime, cx).await;
        drop(lock);
        r
    }

    async fn canaries(&self, runtime: &InstalledArtifact) -> Result<ValidationReport, CoreError> {
        let id = wtm_runtime::template::template_id(&runtime.artifact);
        let dir = wtm_runtime::template::template_dir(self.store.paths().data(), &id);
        super::blocking(move || {
            wtm_prefix::template::read_report(&dir)
                .map_err(CoreError::from)?
                .ok_or_else(|| {
                    CoreError::internal(format!("the template {id} has no validation report"))
                })
        })
        .await
    }

    async fn step_done(&self, step: u16, label: &str) {
        if let Some(j) = &self.journal {
            let (store, j, label) = (self.store.clone(), j.clone(), label.to_owned());
            let _ = super::blocking(move || Ok(store.journal_step_done(&j, step, &label)?)).await;
        }
    }
}

/// `CoreApi::onboard`: starts the job (see the module docs).
pub(crate) async fn onboard(s: &Services) -> Result<JobIdDto, CoreError> {
    // The template and the canaries need the supervisor: say so before any job starts.
    s.prefix_processes()?;
    s.launch_driver()?;
    let plan = OnboardPlan::of(catalog()?)?;
    let hooks = prepare_hooks(s);
    let template = hooks
        .iter()
        .find(|h| h.name() == "build-template")
        .cloned()
        .ok_or_else(|| {
            CoreError::internal("the runtimes' template hook is not available on this core")
        })?;
    let store = open_store(s).await?;
    let job = s.jobs.start(&JobKind::Onboard, LABEL, move |cx: JobCx| {
        let (store, plan, hooks, template) =
            (store.clone(), plan.clone(), hooks.clone(), template.clone());
        async move {
            let deferred: Vec<Arc<dyn PrepareHook>> = hooks
                .iter()
                .map(|h| Arc::new(RenderersOnly(h.clone())) as Arc<dyn PrepareHook>)
                .collect();
            let installer = installer(store.clone(), &deferred)?;
            let journal = cx.job.map(|id| Arc::new(store.journal_handle(id)));
            let steps = ProductSteps {
                store: store.clone(),
                installer,
                template,
                journal,
            };
            run(&steps, &plan, &cx).await
        }
    });
    Ok(JobIdDto { job })
}

#[cfg(test)]
pub(super) mod tests;
