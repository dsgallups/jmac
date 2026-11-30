//! T3n, the onboarding tier (ARCHITECTURE §19, §11.1 T0; MILESTONES WP-3.6 task 4):
//! `cargo xtask it --network -- -E 'test(onboard_)'`.
//!
//! Each case runs the product's `Onboard` job (`CoreApi::onboard`, "Install the game engine") on an
//! in-process `Core` over the case's supervisor, from an empty data root under
//! `$DEV/it/onboard-<run>/<tag>` (so every runtime path is new and cold; [`empty_root`] says why
//! `<tag>` is short), over the catalog's real upstream URLs. The data root is deleted after a
//! clean finish and kept after a failure.
//!
//! - [`onboard_from_an_empty_root_records_t0`]: one clean onboarding; T0 is asserted
//!   (`t0_ms ≤ 180 000 + download_ms`, §11.1) and recorded in `$DEV/it/<run>/t0.txt` and on stderr
//!   (`T0: …`), with the time of each phase. T0 counts only with the template's five canaries run
//!   and passed: the template is `ready` on its two required ones alone, so the case reads the
//!   validation report.
//! - [`onboard_resumes_after_a_failpoint_at_each_step_and_a_dropped_connection`]: first, the
//!   product's downloader against a real upstream with `fetch::drop_after_bytes` (the connection
//!   drops after 1 MiB) must resume from the `.part` with `Range`/`If-Range` and fetch no byte
//!   twice. Then the onboarding runs once per failpoint of the install transaction
//!   (`wtm_fetch::FAILPOINTS`: one after each of its eight steps, plus inside a download and a
//!   commit), each made to fail once, with a dropped connection in the first download (asserted
//!   to fire, and to resume within the job). Every run fails with that injected failure and
//!   leaves no staging directory, and every run is held to what the previous ones left:
//!   - committed artifacts stay installed;
//!   - a kept archive or a committed artifact is not fetched again ([`assert_nothing_refetched`]:
//!     a download ends with a `fetch` report in bytes, which coalescing never drops);
//!   - an interrupted download continues from its `.part`: `fetch::chunk_written` fires a second
//!     time, and the `.part` must grow by another chunk, which a restart from byte 0 cannot do.
//!
//!   Then a run fails at the job's `template` step (a plain file at `templates/`, so no Wine ran
//!   yet) with every artifact installed, and the last run finds nothing to fetch, builds the
//!   template and succeeds: every onboarding artifact is installed, the template is ready,
//!   `doctor` reports no staging leftover and no leak.
//!
//!   **What this does not cover.** The failpoints fire once each, on the first artifact that
//!   reaches them: the first artifact for the eight transaction steps, the second for the points
//!   inside a download and a commit. Later artifacts take the same code, and the first case
//!   installs all of them cleanly. The job's `canaries` step has no failure here: it only reads
//!   the report `template` wrote, so failing it means a required canary failing and a second
//!   template build. Its refusal, and a failure at every step in sequence, are tested over fake
//!   steps in `wintomac-core`'s `services/artifacts/onboard/tests.rs`.
#![cfg(feature = "network")]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wintomac_core::api::{DoctorOptions, JobResult};
use wintomac_core::{Core, CoreApi, CoreConfig, Seams};
use wtm_fetch::failpoints::{self, FailScenario};
use wtm_fetch::{DROP_AFTER_BYTES, FAILPOINTS, FetchOptions, Fetcher, InstallSpec};
use wtm_it::WineCase;
use wtm_model::*;
use wtm_prefix::template::read_report;
use wtm_runtime::template::{template_dir, template_id, templates_dir};
use wtm_store::{Paths, Store};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::direct::LockPolicy;

/// T0's budget on top of the download time (§11.1).
const T0_BUDGET_MS: u64 = 180_000;
/// One onboarding run's deadline (the nextest bound is 5 min per case).
const RUN_DEADLINE: Duration = Duration::from_secs(580);
/// How long a job that ran out of [`RUN_DEADLINE`] gets to stop after its cancellation.
const CANCEL_DEADLINE: Duration = Duration::from_secs(15);
/// `wtm-fetch`'s write buffer: one `fetch::chunk_written` is at least this much of the `.part`.
const CHUNK: u64 = 1 << 20;
/// The template's canaries, which T0's budget counts (§11.1).
const T0_CANARIES: usize = 5;
/// The longest path of the runtime's `kernel32.dll` that Wine boots from. At 252 characters
/// `wineboot -i` fails with `could not load kernel32.dll, status c0000135` (measured 2026-11-04:
/// 251 boots, 252 does not; 252 plus the 8 of `\??\unix` is `MAX_PATH`, an inference). A DLL with
/// a longer name reaches the limit sooner, so stay well under it.
const MAX_KERNEL32_PATH: usize = 251;

macro_rules! start_case {
    ($name:expr) => {
        match WineCase::start($name, wtm_it::CaseOptions::default()) {
            Ok(c) => c,
            Err(wtm_it::CaseError::Skip(why)) => return wtm_it::skipped(&why),
            Err(e) => panic!("{e}"),
        }
    };
}

fn dev_dir() -> PathBuf {
    std::env::var_os("WTM_DEV").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join("Library/Application Support/wintomac-dev")
        },
        PathBuf::from,
    )
}

/// `$DEV/it/onboard-<run>/<tag>`: must not exist yet.
///
/// `<tag>` is a short word, not the case's name: a runtime's paths sit under the data root, and a
/// long root stops Wine from booting ([`MAX_KERNEL32_PATH`]).
fn empty_root(tag: &str) -> PathBuf {
    let root = dev_dir()
        .join("it")
        .join(format!("onboard-{}", wtm_it::run_id()))
        .join(tag);
    assert!(
        !root.exists(),
        "{} exists: an onboarding case starts from an empty data root",
        root.display()
    );
    let kernel32 = kernel32_of(&root.join("data"));
    assert!(
        kernel32.as_os_str().len() <= MAX_KERNEL32_PATH,
        "{} has more than {MAX_KERNEL32_PATH} characters: Wine could not boot from it; shorten \
         WTM_IT_RUN or $WTM_DEV",
        kernel32.display()
    );
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Where the onboarding runtime's `kernel32.dll` lands under the data root `data`.
fn kernel32_of(data: &Path) -> PathBuf {
    let spec = catalog()
        .runtime_specs()
        .into_iter()
        .find(|r| r.artifact.id.as_str() == wtm_testkit::fixtures::SIKARUGIR)
        .expect("the onboarding runtime is in the catalog");
    wtm_testkit::fixtures::artifact_root(data, &spec.artifact)
        .join(spec.layout.root.as_str())
        .join(spec.layout.lib_wine.as_str())
        .join("x86_64-windows/kernel32.dll")
}

fn catalog() -> &'static wtm_model::catalog::Catalog {
    wtm_catalog::compiled().unwrap().catalog()
}

/// The onboarding runtime.
fn runtime_ref() -> ArtifactRef {
    let id: ArtifactId = wtm_testkit::fixtures::SIKARUGIR.parse().unwrap();
    catalog().artifact_ref(&id).unwrap()
}

/// Its tree under the data root `data`: every Wine process of the onboarding runs from here.
fn runtime_root(data: &Path) -> PathBuf {
    wtm_testkit::fixtures::artifact_root(data, &runtime_ref())
}

/// The core over `data` with the case's supervisor, and the events it emits.
struct World {
    data: PathBuf,
    core: Core,
    sup: Supervisor,
    events: Arc<Mutex<Vec<(Instant, CoreEvent)>>>,
}

async fn world(case: &mut WineCase, data: &Path) -> World {
    // Before the job starts: a case that panics during the template step (its deadline) has no
    // other way to find the Wine tree it must end before the lock goes.
    case.sweep_runtime(runtime_root(data));
    let session = wtm_testkit::fixtures::current_session().unwrap();
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let sup = Supervisor::new(
        SupervisorConfig::new(
            session,
            data,
            &case.dir().join("logs"),
            catalog().signatures.clone(),
        )
        .with_lock(lock),
    );
    let core = Core::new(
        CoreConfig::at(data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    core.subscribe(Arc::new(move |e: CoreEvent| {
        sink.lock().unwrap().push((Instant::now(), e));
    }))
    .await
    .unwrap();
    World {
        data: data.to_path_buf(),
        core,
        sup,
        events,
    }
}

impl World {
    /// One onboarding job, to its end.
    async fn onboard(&self) -> (Result<wintomac_core::api::JobDone, CoreError>, JobId) {
        let job = self.core.onboard().await.expect("onboard starts").job;
        match tokio::time::timeout(RUN_DEADLINE, self.core.job_wait(job)).await {
            Ok(r) => (r, job),
            Err(_) => {
                // The job would go on spawning Wine after the case's sweep: stop it first.
                let _ = self.core.job_cancel(job).await;
                let _ = tokio::time::timeout(CANCEL_DEADLINE, self.core.job_wait(job)).await;
                panic!("the onboarding did not end within {RUN_DEADLINE:?}")
            }
        }
    }

    /// The events of job `job` since the world started.
    fn job_events(&self, job: JobId) -> Vec<(Instant, JobEvent)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(t, e)| match e {
                CoreEvent::Job(j) if job_of(j) == Some(job) => Some((*t, j.clone())),
                _ => None,
            })
            .collect()
    }

    /// The onboarding template's validation report: the canaries that ran and their verdicts.
    fn template_report(&self) -> ValidationReport {
        let id = template_id(&runtime_ref());
        read_report(&template_dir(&self.data, &id))
            .unwrap_or_else(|e| panic!("the template's report: {e:?}"))
            .expect("the template has a validation report")
    }

    async fn finish(self, case: WineCase) -> Result<(), String> {
        let report = self
            .sup
            .drain()
            .await
            .map_err(|e| format!("drain: {e:?}"))?;
        let r = case.finish().map_err(|e| e.to_string())?;
        if !report.is_clean() {
            return Err(format!("{report:?}"));
        }
        eprintln!("case {} finished: focus={}", r.name, r.focus.key());
        Ok(())
    }
}

fn job_of(e: &JobEvent) -> Option<JobId> {
    Some(match e {
        JobEvent::Started { job, .. }
        | JobEvent::Progress { job, .. }
        | JobEvent::Step { job, .. }
        | JobEvent::Finished { job, .. }
        | JobEvent::Failed { job, .. }
        | JobEvent::Cancelled { job }
        | JobEvent::Interrupted { job, .. } => *job,
        #[allow(unreachable_patterns)]
        _ => return None,
    })
}

/// The time of each step (label → ms) and the download time: per artifact step, from its first
/// to its last `fetch` progress event (coalesced to ≤ 10 Hz, so it can only under-count, which
/// makes the T0 gate stricter).
struct Phases {
    steps: Vec<(String, u64)>,
    download_ms: u64,
}

fn phases(events: &[(Instant, JobEvent)], end: Instant) -> Phases {
    let mut steps: Vec<(String, Instant)> = Vec::new();
    let mut fetch: Vec<(Option<Instant>, Option<Instant>)> = Vec::new();
    for (t, e) in events {
        match e {
            JobEvent::Step { label, .. } => {
                steps.push((label.clone(), *t));
                fetch.push((None, None));
            }
            JobEvent::Progress { phase, .. } if phase == "fetch" => {
                if let Some(f) = fetch.last_mut() {
                    f.0.get_or_insert(*t);
                    f.1 = Some(*t);
                }
            }
            _ => {}
        }
    }
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
    let mut out = Vec::new();
    for (i, (label, t)) in steps.iter().enumerate() {
        let next = steps.get(i + 1).map_or(end, |(_, n)| *n);
        out.push((label.clone(), ms(next.duration_since(*t))));
    }
    let download_ms = fetch
        .iter()
        .filter_map(|f| match f {
            (Some(a), Some(b)) => Some(ms(b.duration_since(*a))),
            _ => None,
        })
        .sum();
    Phases {
        steps: out,
        download_ms,
    }
}

/// The installed artifacts of the onboarding set in `data`'s store.
fn installed_onboarding(data: &Path) -> Vec<ArtifactId> {
    let store = Store::open(Paths::custom(data)).unwrap();
    let set = catalog().onboarding_set();
    store
        .installed()
        .unwrap()
        .into_iter()
        .map(|i| i.receipt.artifact.id)
        .filter(|id| set.contains(id))
        .collect()
}

fn staging_entries(data: &Path) -> u32 {
    Store::open(Paths::custom(data))
        .unwrap()
        .staging_entries()
        .unwrap()
}

/// The `.part` files in `downloads/`: (path, length, has a validator in its `.part.json`).
fn parts(data: &Path) -> Vec<(PathBuf, u64, bool)> {
    let dir = Paths::custom(data).downloads();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "part"))
        .map(|p| {
            let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let meta = std::fs::read_to_string(p.with_extension("part.json")).unwrap_or_default();
            let validator = meta.contains("\"etag\":\"") || meta.contains("\"last_modified\":\"");
            (p, len, validator)
        })
        .collect()
}

/// The onboarding artifacts a run must not fetch: committed, or with their whole archive kept in
/// `downloads/`.
fn kept(data: &Path) -> BTreeSet<ArtifactId> {
    let paths = Paths::custom(data);
    let archives = InstallSpec::all(catalog())
        .into_iter()
        .filter(|s| s.onboarding && paths.download_archive(&s.sha256().to_hex()).exists())
        .map(|s| s.id().clone());
    archives.chain(installed_onboarding(data)).collect()
}

/// The artifact steps of a run that downloaded something. `fetch` also names the transaction's
/// step, in items; only a download reports it in bytes, and its last report (`done == total`)
/// always passes the job's coalescing.
fn downloaded(events: &[(Instant, JobEvent)]) -> BTreeSet<String> {
    let mut step = None;
    let mut out = BTreeSet::new();
    for (_, e) in events {
        match e {
            JobEvent::Step { label, .. } => step = Some(label),
            JobEvent::Progress { phase, unit, .. }
                if phase == "fetch" && *unit == ProgressUnit::Bytes =>
            {
                out.extend(step.cloned());
            }
            _ => {}
        }
    }
    out
}

/// The run `run` found `kept` in place and downloaded none of it.
fn assert_nothing_refetched(
    run: &str,
    kept: &BTreeSet<ArtifactId>,
    events: &[(Instant, JobEvent)],
) {
    let got = downloaded(events);
    let again: Vec<&ArtifactId> = kept.iter().filter(|id| got.contains(id.as_str())).collect();
    assert!(
        again.is_empty(),
        "{run}: fetched again although kept: {again:?}"
    );
}

/// The label of the last step of a run.
fn last_step(events: &[(Instant, JobEvent)]) -> Option<&str> {
    events.iter().rev().find_map(|(_, e)| match e {
        JobEvent::Step { label, .. } => Some(label.as_str()),
        _ => None,
    })
}

/// The size the catalog pins for the archive whose sha256 names `part`.
fn pinned_size(part: &Path) -> Option<u64> {
    let hex = part.file_stem()?.to_str()?;
    InstallSpec::all(catalog())
        .into_iter()
        .find(|s| s.sha256().to_hex() == hex)
        .map(|s| s.archive.size)
}

async fn doctor_clean(core: &Core) -> (u32, usize) {
    let d = core
        .doctor(DoctorOptions {
            leaks: true,
            ..DoctorOptions::default()
        })
        .await
        .unwrap();
    (d.staging_leftovers, d.leaks.len())
}

/// `sw_vers -buildVersion`, bounded.
fn macos_build() -> String {
    wtm_testkit::proc::run_captured(
        std::process::Command::new("/usr/bin/sw_vers").arg("-buildVersion"),
        Duration::from_secs(10),
    )
    .ok()
    .filter(|r| r.success())
    .map_or_else(|| "?".into(), |r| r.stdout.trim().to_owned())
}

fn remove_root(root: &Path) {
    let _ = wtm_store::fsutil::remove_tree(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn onboard_from_an_empty_root_records_t0() {
    let scenario = FailScenario::setup();
    let mut case = start_case!("onboard_from_an_empty_root_records_t0");
    let root = empty_root("t0");
    let data = root.join("data");
    let w = world(&mut case, &data).await;
    let started = Instant::now();
    let (r, job) = w.onboard().await;
    let end = Instant::now();
    let events = w.job_events(job);
    let done = r.unwrap_or_else(|e| panic!("onboarding failed: {e:?}"));
    let t0_ms = done.elapsed.0;
    let wall_ms = u64::try_from(end.duration_since(started).as_millis()).unwrap_or(u64::MAX);
    let p = phases(&events, end);
    let installed = installed_onboarding(&data);
    let canaries = w.template_report().results;
    let passed = canaries.iter().filter(|c| c.passed).count();
    let (staging, leaks) = doctor_clean(&w.core).await;
    let fetched: u64 = InstallSpec::all(catalog())
        .iter()
        .filter(|s| s.onboarding)
        .map(|s| s.archive.size)
        .sum();
    let budget_ms = T0_BUDGET_MS + p.download_ms;
    let steps: Vec<String> = p.steps.iter().map(|(l, ms)| format!("{l}={ms}")).collect();
    let line = format!(
        "T0: t0_ms={t0_ms} wall_ms={wall_ms} download_ms={} budget_ms={budget_ms} \
         archive_bytes={fetched} canaries={passed}/{} pass={} steps_ms=[{}] macos={} focus={}",
        p.download_ms,
        canaries.len(),
        t0_ms <= budget_ms,
        steps.join(" "),
        macos_build(),
        case.focus().key(),
    );
    eprintln!("{line}");
    let record = dev_dir().join("it").join(wtm_it::run_id()).join("t0.txt");
    let _ = std::fs::create_dir_all(record.parent().unwrap());
    let _ = std::fs::write(&record, format!("{line}\n"));
    let finished = w.finish(case).await;
    scenario.teardown();

    let JobResult::Onboard(result) = &done.result else {
        panic!("{:?}", done.result);
    };
    assert_eq!(
        result.installed.len(),
        catalog().onboarding_set().len(),
        "the job's own record"
    );
    assert!(result.fetched.0 > 0 && result.download.0 > 0, "{result:?}");
    let mut want = catalog().onboarding_set();
    want.sort();
    let mut got = installed.clone();
    got.sort();
    assert_eq!(got, want, "every onboarding artifact is installed");
    let labels: Vec<&str> = p.steps.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels.len(), want.len() + 2, "{labels:?}");
    assert_eq!(&labels[labels.len() - 2..], ["template", "canaries"]);
    assert!(p.download_ms > 0, "the archives came over the network");
    assert_eq!((staging, leaks), (0, 0), "doctor: staging leftovers, leaks");
    finished.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        (canaries.len(), passed),
        (T0_CANARIES, T0_CANARIES),
        "T0 counts the template's canaries, all run and passed: {canaries:?}"
    );
    assert!(
        t0_ms <= budget_ms,
        "T0 {t0_ms} ms > 180 s + download {} ms ({line})",
        p.download_ms
    );
    remove_root(&root);
}

/// The product's downloader resumes a dropped connection from the `.part` on a real upstream and
/// fetches no byte twice (`Fetched::bytes` is what this call downloaded). The probe takes the
/// smallest onboarding *renderer* archive (cnc-ddraw, from GitHub Releases), as before SteamSetup
/// joined the set: SteamSetup is smaller, but whether Valve's CDN honours `If-Range` for it is
/// not measured, and a `200` would start the download over and fail this probe for Valve's sake.
async fn upstream_resumes_a_dropped_connection(dir: &Path) {
    let spec = InstallSpec::all(catalog())
        .into_iter()
        .filter(|s| s.onboarding && s.kind() == ArtifactKind::Renderer)
        .min_by_key(|s| s.archive.size)
        .unwrap();
    let paths = Paths::custom(dir);
    let fetcher = Fetcher::new(FetchOptions::default()).unwrap();
    failpoints::cfg(DROP_AFTER_BYTES, "1*return(1048576)").unwrap();
    let progress = Mutex::new(Vec::new());
    let f = fetcher
        .fetch(&spec.archive, &paths, &CancellationToken::new(), &|d, _| {
            progress.lock().unwrap().push(d)
        })
        .await;
    failpoints::remove(DROP_AFTER_BYTES);
    let f = f.unwrap_or_else(|e| panic!("{}: {e}", spec.id()));
    let p = progress.into_inner().unwrap();
    // The second attempt started where the first one dropped: its first report is 1 MiB, not 0.
    let restarts = p.windows(2).filter(|w| w[1] < w[0]).count();
    eprintln!(
        "dropped-connection probe on {} ({}): fetched_bytes={} size={} restarts={restarts}",
        spec.id(),
        spec.archive.urls[0],
        f.bytes,
        spec.archive.size
    );
    assert_eq!(
        f.bytes, spec.archive.size,
        "no byte fetched twice: a Range resume"
    );
    assert!(
        p.contains(&1_048_576),
        "the first attempt dropped at 1 MiB: {p:?}"
    );
    assert_eq!(restarts, 0, "the download never started over");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn onboard_resumes_after_a_failpoint_at_each_step_and_a_dropped_connection() {
    let scenario = FailScenario::setup();
    let mut case =
        start_case!("onboard_resumes_after_a_failpoint_at_each_step_and_a_dropped_connection");
    let root = empty_root("resume");
    upstream_resumes_a_dropped_connection(&root.join("probe")).await;
    let data = root.join("data");
    let w = world(&mut case, &data).await;
    let mut log = Vec::new();
    for fp in FAILPOINTS {
        let drops = failpoints::drops_fired();
        let before = kept(&data);
        let committed = installed_onboarding(&data);
        failpoints::cfg(fp, "1*return").unwrap();
        if fp == "install::fetch" {
            // The first download of the run: its connection drops after 8 MiB, and it resumes
            // within the job (the transaction's fetch step completes, then this point fires).
            failpoints::cfg(DROP_AFTER_BYTES, "1*return(8388608)").unwrap();
        }
        let (r, job) = w.onboard().await;
        failpoints::remove(fp);
        failpoints::remove(DROP_AFTER_BYTES);
        let events = w.job_events(job);
        assert_nothing_refetched(fp, &before, &events);
        let e = match r {
            Err(e) => e,
            Ok(_) => panic!("{fp}: the onboarding succeeded although the failpoint was set"),
        };
        let detail = e.detail.clone().unwrap_or_default();
        assert!(
            detail.contains(&format!("failpoint {fp} fired")),
            "{fp}: {e:?}"
        );
        assert_eq!(
            staging_entries(&data),
            0,
            "{fp}: a failed step drops its staging"
        );
        let installed = installed_onboarding(&data);
        assert!(
            committed.iter().all(|id| installed.contains(id)),
            "{fp}: a committed artifact is gone: {committed:?} → {installed:?}"
        );
        let installed = installed.len();
        let ps = parts(&data);
        let dropped = failpoints::drops_fired() - drops;
        log.push(format!(
            "{fp}: installed={installed} dropped={dropped} parts={:?}",
            ps.iter().map(|p| p.1).collect::<Vec<_>>()
        ));
        match fp {
            "install::fetch" => {
                assert_eq!(dropped, 1, "{fp}: the first download's connection dropped");
                assert!(ps.is_empty(), "{fp}: it resumed to the end: {ps:?}");
                assert_eq!(kept(&data).len(), 1, "{fp}: its archive is kept");
                // The detector sees a download, so "nothing fetched again" means something.
                assert_eq!(downloaded(&events).len(), 1, "{fp}: the run's one download");
            }
            "fetch::chunk_written" => {
                assert_eq!(ps.len(), 1, "{fp}: one interrupted download: {ps:?}");
                assert!(ps[0].1 >= CHUNK, "{fp}: at least one chunk kept: {ps:?}");
                assert!(ps[0].2, "{fp}: the validator for If-Range is kept: {ps:?}");
                // Interrupted again after one more chunk. The `.part` is that much longer only
                // if the job continued from it: a restart would stop at one chunk again.
                failpoints::cfg(fp, "1*return").unwrap();
                let (again, _) = w.onboard().await;
                failpoints::remove(fp);
                assert!(again.is_err(), "{fp}: the point fires a second time");
                let grown = parts(&data);
                log.push(format!(
                    "{fp} again: parts={:?}",
                    grown.iter().map(|p| p.1).collect::<Vec<_>>()
                ));
                assert_eq!(grown.len(), 1, "{fp}: {grown:?}");
                assert!(
                    grown[0].1 >= ps[0].1 + CHUNK,
                    "{fp}: the job continued from the `.part`: {ps:?} → {grown:?}"
                );
            }
            "fetch::before_rename" => {
                assert_eq!(ps.len(), 1, "{fp}: {ps:?}");
                assert_eq!(
                    Some(ps[0].1),
                    pinned_size(&ps[0].0),
                    "{fp}: resumed to the end"
                );
            }
            _ => {}
        }
    }
    // The job's `template` step fails, with every artifact installed by then: the template's
    // directory cannot be made, so no Wine ran.
    let before = kept(&data);
    let templates = templates_dir(&data);
    if templates.is_dir() {
        std::fs::remove_dir(&templates).unwrap();
    }
    std::fs::write(&templates, "").unwrap();
    let (r, job) = w.onboard().await;
    std::fs::remove_file(&templates).unwrap();
    let events = w.job_events(job);
    assert!(r.is_err(), "the template step cannot succeed: {r:?}");
    assert_eq!(last_step(&events), Some("template"), "the failed step");
    assert_nothing_refetched("the template's failure", &before, &events);
    assert_eq!(staging_entries(&data), 0, "the template's failure: staging");
    assert_eq!(
        installed_onboarding(&data).len(),
        catalog().onboarding_set().len(),
        "every artifact was installed before the template step"
    );

    // The last run resumes at the template: nothing left to download.
    let (r, job) = w.onboard().await;
    for l in &log {
        eprintln!("{l}");
    }
    let r = r.unwrap_or_else(|e| panic!("the last onboarding failed: {e:?}"));
    assert!(matches!(r.result, JobResult::Onboard(_)), "{:?}", r.result);
    let events = w.job_events(job);
    assert_eq!(
        downloaded(&events),
        BTreeSet::new(),
        "the last run fetched nothing"
    );
    assert_eq!(last_step(&events), Some("canaries"), "it ran to the end");
    let installed = installed_onboarding(&data);
    assert!(parts(&data).is_empty(), "no .part left");
    let template = w
        .core
        .template_build(wtm_testkit::fixtures::SIKARUGIR.parse().unwrap(), false)
        .await
        .unwrap()
        .job;
    let t = w.core.job_wait(template).await.unwrap();
    let (staging, leaks) = doctor_clean(&w.core).await;
    let finished = w.finish(case).await;
    scenario.teardown();
    assert_eq!(
        installed.len(),
        catalog().onboarding_set().len(),
        "{installed:?}"
    );
    match t.result {
        JobResult::Template(t) => {
            assert!(
                t.ready && t.reused,
                "the onboarding left a ready template: {t:?}"
            )
        }
        other => panic!("{other:?}"),
    }
    assert_eq!((staging, leaks), (0, 0), "doctor: staging leftovers, leaks");
    finished.unwrap_or_else(|e| panic!("{e}"));
    remove_root(&root);
}
