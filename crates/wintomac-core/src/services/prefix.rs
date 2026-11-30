//! Template and prefix services (ARCHITECTURE §9).
//!
//! Owner: WP-1.2 (Team Runtime).
//!
//! - **Runtimes** come from the injected `RuntimeProvider`s (`Seams.runtime_providers`); with none
//!   injected, from the product providers of `wtm-runtime` over the store layout of §5
//!   (`$DATA/artifacts/runtimes/<name>-<sha8>`, committed by WP-1.1's install transaction).
//! - **Wine** runs only through `Seams.prefix_processes` (`PrefixProcesses`): the supervisor's
//!   hosts (`CoreConfig::product`, WP-1.5); tests also run the jobs on testkit's `DirectWineExec`.
//! - [`template_hook`] is the install transaction's step 8 for runtimes (§8.1): the artifacts
//!   service registers it with WP-1.1's `Installer`, so `install` and `import-local` end with a
//!   ready template, then the media pre-warm. It needs a `PrefixProcesses`; without one (the M0
//!   core, a product build before WP-1.10) no hook is registered and `template build` builds it.
//! - **One template build at a time per process** ([`TEMPLATE_BUILDS`]): `import-local` installs
//!   several runtimes at once, and two builds would run two Wine trees with GPU canaries at once
//!   (MILESTONES "Safety rules"); across processes the dev Wine lock (and, from WP-1.10, the
//!   supervisor) serialises them.
//! - Every mutation holds the prefix lock (`$DATA/locks/prefix-<id>.lock`, §5 rule 4).
//! - [`prefix_reset`] ("Reset prefix (keep saves)", §9.5; WP-3.3): a fresh clone of the ready
//!   template for the prefix's runtime with the save set copied back, swapped in like a
//!   rollback, so the state before it is a snapshot (`wtm_prefix::reset`).
//! - [`game_prefix`] and [`steam_prefix`] are the role → prefix lookup (§8.5 "pinned by default",
//!   §9.6; WP-3.3 task 8, contract-changes "WP-1.10" item 17): a prefix is found by its role, never
//!   by the id today's route would give it, so a re-pin or a route change never answers an
//!   existing prefix with a second one.
//! - [`ensure_for_launch`] is the composer's step 3 (§3.2, §7.4 step 3; `services::sessions`):
//!   a plan that names another prefix than the one its role has is refused, the launch's prefix
//!   is created from the ready template when missing, its hives pass the
//!   launch check (else `Integrity` with the "Restore last good" offer, §7.6), its drives follow
//!   the plan (Scoped with `d:` → the install root, or `Open` when the plan launches by `Z:\`,
//!   `runtime.drives = "open"`), its `prefix_ops` are reconciled, and it is attached to the
//!   supervisor.
//!   The first launch after a game's successful session also takes `last-good`, at most weekly
//!   ([`note_last_session`], §9.5, §10.5).
//! - [`migrate_saves`] (§7.6): the `MigrateSaves { from, to }` job of a routing change.
//! - [`steam_prefix_source`] gives the Steam client host (`services::steam`, WP-1.8b) its prefix
//!   (§9.6): the prefix with the role `SteamClient` on the build it is bound to, or, when there is
//!   none, a new `steam-local-<rt8>` (`--scratch`: `s-steam-<rt8>`), cloned from the Steam lane
//!   runtime's ready template with the catalog's `[steam_prefix]` drives and one letter per
//!   library folder (`s:` → `$DATA/steam/library`); Scoped adds `y:` (R20, WP-3.3 task 3).
//! - **M4 seams** (contracts C2, C4, C6), pre-declared by Core in Wave 0; WP-4.7 fills them:
//!   [`throwaway_clone`]/[`discard_clone`] (the §10.6 probe's clone of a game's prefix),
//!   [`ensure_runtime`] (the on-demand runtime of `PlanError::RuntimeNotInstalled`, A8) and
//!   [`data_root_depth_check`] (`doctor`'s data-root depth check, CCR-3.6-5). The library folders
//!   come from WP-4.10's `steam/libraries.toml` (`wtm_store::libraries::load`), one letter each.

use super::Services;
use crate::api::{
    JobIdDto, JobResult, PrefixAction, PrefixChanged, PrefixCreateRequest, PrefixCreateTarget,
    PrefixCreated, PrefixRoleView, PrefixTarget, PrefixView, SnapshotView, TemplateResult,
};
use crate::crash::utc_stamp;
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_fetch::PrepareHook;
use wtm_model::catalog::Catalog;
use wtm_model::{
    ArtifactId, ArtifactKind, Bytes, CoreError, DriveLetter, DriveMap, DrivePolicy, GameId,
    InstalledArtifact, InstalledPrefix, InstalledRuntime, JobCx, JobKind, LaunchPlan, Linger,
    Millis, PrefixId, PrefixIdKind, PrefixMeta, PrefixProcesses, PrefixRole, RuntimeProvider,
    RuntimeSpec, UnixPath, UserDirPolicy, slug,
};
use wtm_prefix::create::{CreateRequest, Created, Owner};
use wtm_prefix::probe::ProbeEnv;
use wtm_prefix::template::{Builder, Built, MonoSupport, Prewarm};
use wtm_prefix::{health, layout, lock::PrefixLock, snapshot};
use wtm_runtime::canary::{self, TestApps};
use wtm_runtime::{ArtifactTrees as _, StoreTrees, template as tmpl};
use wtm_store::locks::{Locks, artifact_resource};
use wtm_supervisor::journal::SessionJournal as _;

/// How long a mutation waits for another process's prefix lock.
const LOCK_WAIT: Duration = Duration::from_secs(60);

/// How long step 8 waits for installs its template depends on (the runtime's dylib provider, the
/// canaries' renderers) that are running right now.
const INSTALL_WAIT: Duration = Duration::from_secs(30 * 60);

/// Diagnostics nobody waits on: skipped or failed canaries, pre-warm results, phase times, damaged
/// prefixes. They are `tracing` events (target `wintomac`, level info; WP-1.10): the CLI prints
/// them on stderr as `wintomac: <msg>` (its `logging` subscriber), the app's log records them
/// (contract-changes WP-1.2 item 13).
fn diag(msg: std::fmt::Arguments<'_>) {
    tracing::info!(target: "wintomac", "{msg}");
}

/// One template build at a time in this process (see the module docs).
static TEMPLATE_BUILDS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a pre-warm that left no `GST_REGISTRY` file is not rerun here: one `mfplay` per launch.
const PREWARM_MEMO: Duration = Duration::from_secs(10 * 60);

/// Registry files whose pre-warm ran here without writing them (when, what it did); touched only
/// under [`TEMPLATE_BUILDS`], never across an `.await`.
static PREWARM_TRIED: std::sync::Mutex<BTreeMap<PathBuf, (Instant, Prewarm)>> =
    std::sync::Mutex::new(BTreeMap::new());

fn prewarm_tried() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, (Instant, Prewarm)>> {
    PREWARM_TRIED.lock().unwrap_or_else(|p| p.into_inner())
}

/// An earlier pre-warm of `registry` less than [`PREWARM_MEMO`] old that left no file; an older
/// entry (or one whose file now exists) is dropped.
fn prewarm_repeat(registry: &Path, now: Instant) -> Option<Prewarm> {
    let mut tried = prewarm_tried();
    let (at, p) = tried.get(registry)?;
    if now.saturating_duration_since(*at) < PREWARM_MEMO && !registry.is_file() {
        return Some(p.clone());
    }
    tried.remove(registry);
    None
}

/// Remembers a pre-warm that ran (or could not) and left no registry file; any other outcome
/// clears the entry. The caller skips it for a cancelled job, so a cancelled pre-warm is retried.
fn prewarm_note(registry: &Path, p: &Prewarm, now: Instant) {
    let mut tried = prewarm_tried();
    if matches!(p, Prewarm::Ran { .. } | Prewarm::Failed(_)) && !registry.is_file() {
        tried.insert(registry.to_path_buf(), (now, p.clone()));
    } else {
        tried.remove(registry);
    }
}

/// What a template or prefix job needs, cloned into the job.
#[derive(Clone)]
struct Ctx {
    data: PathBuf,
    logs: PathBuf,
    catalog: Catalog,
    providers: Vec<Arc<dyn RuntimeProvider>>,
    host: Arc<dyn PrefixProcesses>,
    trees: Arc<StoreTrees>,
}

fn catalog() -> Result<Catalog, CoreError> {
    wtm_catalog::compiled()
        .map(|c| c.catalog().clone())
        .map_err(|e| CoreError::internal(format!("the compiled catalog: {e}")))
}

fn ctx(s: &Services) -> Result<Ctx, CoreError> {
    let catalog = catalog()?;
    let data = s.root.data.clone();
    let trees = Arc::new(StoreTrees::new(&data));
    let providers = if s.seams.runtime_providers.is_empty() {
        let host = wtm_runtime::host::host_macos()?;
        wtm_runtime::product_providers(&catalog, trees.clone(), &data, host)
    } else {
        s.seams.runtime_providers.clone()
    };
    Ok(Ctx {
        logs: s.root.logs.clone(),
        host: s.prefix_processes()?,
        data,
        catalog,
        providers,
        trees,
    })
}

/// The installed facts of runtime `id`: the prefix service's one rule (`wtm-runtime`'s providers
/// over the store's committed trees, or a test's injected providers), which the sessions'
/// `store_runtime` delegates to (contract-changes "WP-3.2" item 5).
pub(crate) async fn runtime(s: &Services, id: &ArtifactId) -> Result<InstalledRuntime, CoreError> {
    ctx(s)?.runtime(id, &JobCx::detached()).await
}

/// The macOS user and home the prefixes are for: the session's. Their profile is
/// `drive_c/users/<user>`, or the fixed Windows user's of a runtime that names everyone the same
/// (`wtm_prefix::userdirs::windows_user`).
fn owner_names() -> Result<(String, PathBuf), CoreError> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let home = var("HOME").ok_or_else(|| CoreError::internal("HOME is not set"))?;
    let user = var("USER")
        .or_else(|| var("LOGNAME"))
        .ok_or_else(|| CoreError::internal("USER is not set"))?;
    Ok((user, PathBuf::from(home)))
}

impl Ctx {
    /// The catalog spec of `id`, which must be a runtime.
    fn spec(&self, id: &ArtifactId) -> Result<RuntimeSpec, CoreError> {
        if id.kind() != ArtifactKind::Runtime {
            return Err(CoreError::invalid_input(format!("{id} is not a runtime")));
        }
        self.catalog
            .runtime_specs()
            .into_iter()
            .find(|s| &s.artifact.id == id)
            .ok_or_else(|| CoreError::not_found(format!("{id} is not in the catalog")))
    }

    /// The installed facts of runtime `id` from the first provider that offers it.
    async fn runtime(&self, id: &ArtifactId, cx: &JobCx) -> Result<InstalledRuntime, CoreError> {
        let spec = self.spec(id)?;
        for p in &self.providers {
            if p.offers(&self.catalog).iter().any(|s| s == &spec) {
                return p.provision(&spec, cx).await;
            }
        }
        Err(CoreError::unsupported(format!(
            "no runtime provider offers {id} on this Mac"
        )))
    }

    /// The installed facts of the build `m` is bound to (§8.5). A bound build that can no longer
    /// run here (it left the catalog, or the catalog re-pinned its id) is `Conflict`, until
    /// WP-6.3 task 3 lets it outlive the catalog; one that is only not installed stays
    /// `runtime`'s error, which says so.
    async fn bound_runtime(
        &self,
        m: &PrefixMeta,
        cx: &JobCx,
    ) -> Result<InstalledRuntime, CoreError> {
        let stranded = |why: &str| {
            CoreError::conflict(format!(
                "prefix {} is bound to {} ({}), which {why}; it stays as it is until it migrates",
                m.id,
                m.runtime.id,
                m.runtime.sha8()
            ))
        };
        if self.spec(&m.runtime.id).is_err() {
            return Err(stranded("left the catalog"));
        }
        let rt = self.runtime(&m.runtime.id, cx).await?;
        if rt.spec.artifact != m.runtime {
            return Err(stranded("the catalog has re-pinned"));
        }
        Ok(rt)
    }

    /// The default runtime for new prefixes: the onboarding runtime of the CX lane (Sikarugir in
    /// v1; the planner refines the choice per game, §10.3).
    fn default_runtime(&self) -> Result<ArtifactId, CoreError> {
        let onboarding = self.catalog.onboarding_set();
        self.catalog
            .runtime_specs()
            .into_iter()
            .find(|s| s.lane.as_str() == "cx" && onboarding.contains(&s.artifact.id))
            .map(|s| s.artifact.id)
            .ok_or_else(|| CoreError::not_found("the catalog has no onboarding CX runtime"))
    }

    fn probe_env<'a>(&'a self, rt: &'a InstalledRuntime, cx: &JobCx) -> ProbeEnv<'a> {
        ProbeEnv {
            host: self.host.as_ref(),
            runtime: rt,
            scratch: tmpl::templates_dir(&self.data),
            logs: self.logs.join("templates"),
            events: cx.events.clone(),
            cancel: cx.cancel.clone(),
        }
    }

    /// The ready template for `rt` (built when missing, or always with `rebuild`), then the media
    /// pre-warm when the template is ready. A pre-warm that left no registry is not repeated for
    /// [`PREWARM_MEMO`] (one per launch); `rebuild` always runs it, and a cancelled one is not
    /// remembered.
    async fn ensure_template(
        &self,
        rt: &InstalledRuntime,
        rebuild: bool,
        cx: &JobCx,
    ) -> Result<(Built, Prewarm), CoreError> {
        // CCR-3.6-5: a root Wine cannot boot from is refused by name, before any Wine runs.
        tmpl::require_shallow_root(&self.data, &rt.spec)?;
        let (user, home) = owner_names()?;
        let id = tmpl::template_id(&rt.spec.artifact);
        let _one = tokio::select! {
            g = TEMPLATE_BUILDS.lock() => g,
            () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
        };
        let _lock =
            PrefixLock::acquire_blocking(&self.data, &format!("template-{id}"), LOCK_WAIT).await?;
        let apps = TestApps::from_env();
        let (canaries, skipped) =
            canary::template_canaries(&self.catalog, rt, self.trees.as_ref(), &apps);
        for s in &skipped {
            diag(format_args!("template canary {} skipped: {}", s.id, s.why));
        }
        let b = Builder {
            data: &self.data,
            runtime: rt,
            env: self.probe_env(rt, cx),
            owner: Owner {
                user: &user,
                home: &home,
            },
            canaries,
            skipped,
        };
        cx.progress.step(1, 2, "template");
        let built = wtm_prefix::template::ensure(&b, rebuild).await?;
        cx.check_cancelled()?;
        if !built.phases.is_empty() {
            let phases: Vec<String> = built
                .phases
                .iter()
                .map(|(p, d)| format!("{p}_ms={}", d.as_millis()))
                .collect();
            diag(format_args!(
                "template {} {}",
                built.report.template,
                phases.join(" ")
            ));
        }
        if let MonoSupport::Missing(why) = &built.mono {
            diag(format_args!(
                "template {}: wine-mono's support package is missing, so the .NET and XNA setup \
                 checks read as not installed: {why}",
                built.report.template
            ));
        }
        for r in built.canaries.iter().filter(|r| !r.result.passed) {
            diag(format_args!(
                "template canary {} failed: {} (log: {})",
                r.result.canary,
                r.verdict,
                r.log.display()
            ));
        }
        cx.progress.step(2, 2, "media pre-warm");
        let registry = wtm_runtime::facts::registry_file(rt);
        let earlier = registry
            .as_deref()
            .filter(|_| built.report.ready && !rebuild)
            .and_then(|r| prewarm_repeat(r, Instant::now()));
        let prewarm = if let Some(p) = earlier {
            diag(format_args!(
                "media pre-warm not repeated: it ran less than {} min ago and left no GStreamer \
                 registry",
                PREWARM_MEMO.as_secs() / 60
            ));
            p
        } else {
            let p = if built.report.ready {
                wtm_prefix::template::media_prewarm(
                    &b.env,
                    &built.prefix,
                    canary::media_prewarm(&apps),
                )
                .await
            } else {
                Prewarm::NotNeeded
            };
            // A cancelled pre-warm is not remembered: the next launch retries it.
            if let (true, Some(r)) = (built.report.ready, registry.as_deref())
                && !cx.cancel.is_cancelled()
            {
                prewarm_note(r, &p, Instant::now());
            }
            match &p {
                Prewarm::Failed(why) => diag(format_args!("media pre-warm failed: {why}")),
                Prewarm::Ran {
                    passed: false,
                    verdict,
                    ..
                } => diag(format_args!("media pre-warm did not pass: {verdict}")),
                Prewarm::NoProbe => diag(format_args!(
                    "media pre-warm skipped: mfplay.exe or its clip is missing"
                )),
                _ => {}
            }
            p
        };
        Ok((built, prewarm))
    }
}

impl Ctx {
    /// [`Ctx::ensure_template`], refusing a template that is not ready.
    async fn ready_template(&self, rt: &InstalledRuntime, cx: &JobCx) -> Result<Built, CoreError> {
        let (built, _) = self.ensure_template(rt, false, cx).await?;
        if !built.report.ready {
            let id = &rt.spec.artifact.id;
            return Err(CoreError::conflict(
                "the game engine is not ready: a required graphics check failed. Run the \
                 graphics check on the Diagnostics page again",
            )
            .with_detail(format!(
                "the template for {id} is not ready (a required canary failed); see `jmac \
                 template build {id} --rebuild`"
            )));
        }
        Ok(built)
    }

    /// Clones the ready template `built` of `rt` as `req` under the prefix's lock (and the
    /// template's, so a concurrent rebuild never swaps it out from under the clone).
    async fn create(
        &self,
        rt: &InstalledRuntime,
        built: &Built,
        req: CreateRequest,
    ) -> Result<Created, CoreError> {
        let (user, home) = owner_names()?;
        let dir = layout::prefix_dir(&self.data, &req.id);
        let _lock =
            PrefixLock::acquire_blocking(&self.data, &format!("prefix-{}", req.id), LOCK_WAIT)
                .await?;
        let _template = PrefixLock::acquire_blocking(
            &self.data,
            &format!("template-{}", built.report.template),
            LOCK_WAIT,
        )
        .await?;
        let (template, rt) = (built.prefix.clone(), rt.clone());
        tokio::task::spawn_blocking(move || {
            let owner = Owner {
                user: &user,
                home: &home,
            };
            wtm_prefix::create::from_template(&template, &rt, &dir, &req, &owner)
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix create task: {e}")))?
        .map_err(CoreError::from)
    }
}

fn template_result(rt: &InstalledRuntime, b: &Built) -> TemplateResult {
    let passed = b.report.results.iter().filter(|r| r.passed).count();
    let failed = b.report.results.len() - passed;
    TemplateResult {
        template: b.report.template.clone(),
        runtime: rt.spec.artifact.id.clone(),
        ready: b.report.ready,
        reused: b.reused,
        canaries_passed: u32::try_from(passed).unwrap_or(u32::MAX),
        canaries_failed: u32::try_from(failed).unwrap_or(u32::MAX),
        elapsed: Millis::from(b.elapsed),
    }
}

/// The install transaction's step 8 for runtimes (§8.1), registered by the artifacts service in
/// `prepare_hooks`; `None` when no `PrefixProcesses` is wired (see the module docs).
pub(crate) fn template_hook(s: &Services) -> Option<Arc<dyn PrepareHook>> {
    s.seams.prefix_processes.as_ref()?;
    match ctx(s) {
        Ok(c) => Some(Arc::new(TemplateHook { c })),
        Err(e) => {
            diag(format_args!("runtimes get no template at install: {e}"));
            None
        }
    }
}

/// `BuildTemplate` as step 8 (§8.1): for a runtime this Mac can run, wait for the installs it
/// depends on that are running now, then [`Ctx::ensure_template`] (a ready template is kept; a
/// missing or not-ready one is built) and the media pre-warm. For a renderer, every kept ready
/// template is validated against it ([`Ctx::validate_kept_templates`]).
///
/// - It runs while the install holds the runtime's artifact lock, so it never takes that lock; it
///   takes only the template's prefix lock (contract-changes WP-1.1 item 2).
/// - `import-local` installs a few artifacts at once: a runtime can reach step 8 while its dylib
///   provider or a canary's renderer is still being extracted. Those installs hold their artifact
///   locks, so the hook waits until they are released (at most [`INSTALL_WAIT`]). The provider
///   then provisions as usual; a renderer that is still not installed (queued behind the
///   runtimes, so it holds no lock yet) only skips its canary, and that renderer's own step 8
///   runs the canary on the kept template once it is installed.
/// - A template that is not `ready` (a required canary failed) fails the step: the artifact stays
///   committed, and the next `install`/`import-local` builds the template again.
struct TemplateHook {
    c: Ctx,
}

impl Ctx {
    /// Whether a runtime provider here offers `id` (dappermint is not offered below macOS 26).
    fn offered(&self, id: &ArtifactId) -> bool {
        self.spec(id).is_ok_and(|spec| {
            self.providers
                .iter()
                .any(|p| p.offers(&self.catalog).contains(&spec))
        })
    }

    /// The artifacts a template build of `spec` reads besides the runtime: its required
    /// providers and every catalog renderer (the canaries pick theirs).
    fn build_inputs(&self, spec: &RuntimeSpec) -> Vec<wtm_model::ArtifactRef> {
        let mut out: Vec<wtm_model::ArtifactRef> = spec
            .requires
            .iter()
            .filter_map(|r| self.catalog.artifact_ref(&r.artifact))
            .collect();
        out.extend(
            self.catalog
                .renderers
                .artifacts
                .iter()
                .map(|a| a.artifact_ref()),
        );
        out
    }

    /// After a renderer install: every installed runtime's kept ready template runs the canaries
    /// it has no result for ([`wtm_prefix::template::ensure`]); none are built here. A failure is
    /// a warning (the renderer is installed either way, and the next `ensure_template` retries).
    async fn validate_kept_templates(&self, cx: &JobCx) -> Result<(), CoreError> {
        let (user, _) = owner_names()?;
        for spec in self.catalog.runtime_specs() {
            let id = spec.artifact.id.clone();
            if !self.offered(&id) {
                continue;
            }
            let Ok(rt) = self.runtime(&id, cx).await else {
                continue;
            };
            if !matches!(
                wtm_prefix::template::load_ready(&self.data, &rt, &user),
                Ok(Some(_))
            ) {
                continue;
            }
            if let Err(e) = self.ensure_template(&rt, false, cx).await {
                if e.is_cancellation() {
                    return Err(e);
                }
                diag(format_args!(
                    "the template of {id} was not validated against the new renderer: {}",
                    e.message
                ));
            }
        }
        Ok(())
    }

    /// Waits while another install of one of `inputs` is running (its artifact lock is held and
    /// its tree is not committed yet).
    async fn wait_for_installs(
        &self,
        inputs: Vec<wtm_model::ArtifactRef>,
        cx: &JobCx,
    ) -> Result<(), CoreError> {
        let locks = Locks::new(wtm_store::Paths::custom(&self.data).locks());
        let trees = self.trees.clone();
        let cancel = cx.cancel.clone();
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            let started = std::time::Instant::now();
            for a in inputs {
                let resource = artifact_resource(&a.id);
                while trees.root(&a).is_none() && locks.is_held(&resource).unwrap_or(false) {
                    if cancel.is_cancelled() {
                        return Err(CoreError::cancelled());
                    }
                    if started.elapsed() >= INSTALL_WAIT {
                        return Err(CoreError::busy(format!(
                            "{} has been installing for {} min",
                            a.id,
                            INSTALL_WAIT.as_secs() / 60
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            Ok(())
        })
        .await
        .map_err(|e| CoreError::internal(format!("install wait task: {e}")))?
    }
}

#[async_trait]
impl PrepareHook for TemplateHook {
    fn name(&self) -> &str {
        "build-template"
    }

    fn applies(&self, a: &InstalledArtifact) -> bool {
        match a.kind {
            ArtifactKind::Runtime => self.c.offered(&a.artifact.id),
            ArtifactKind::Renderer => true,
            _ => false,
        }
    }

    async fn prepare(&self, a: &InstalledArtifact, cx: &JobCx) -> Result<(), CoreError> {
        if a.kind == ArtifactKind::Renderer {
            return self.c.validate_kept_templates(cx).await;
        }
        let spec = self.c.spec(&a.artifact.id)?;
        self.c
            .wait_for_installs(self.c.build_inputs(&spec), cx)
            .await?;
        let rt = self.c.runtime(&a.artifact.id, cx).await?;
        let (built, _) = self.c.ensure_template(&rt, false, cx).await?;
        if !built.report.ready {
            return Err(CoreError::conflict(
                "the game engine is not ready: a required graphics check failed. Run the \
                 graphics check on the Diagnostics page again",
            )
            .with_detail(format!(
                "the template for {} is not ready (a required canary failed); see `jmac \
                 template build {} --rebuild`",
                a.artifact.id, a.artifact.id
            )));
        }
        Ok(())
    }
}

pub(crate) async fn template_build(
    s: &Services,
    runtime: ArtifactId,
    rebuild: bool,
) -> Result<JobIdDto, CoreError> {
    let c = ctx(s)?;
    let spec = c.spec(&runtime)?;
    let kind = JobKind::BuildTemplate(spec.artifact.clone());
    let label = format!("Building the template for {runtime}");
    let job = s.jobs.start(
        &kind,
        crate::services::jobs::titles::label(&s.root.data, &kind, label),
        move |cx| {
            let c = c.clone();
            let runtime = runtime.clone();
            async move {
                let rt = c.runtime(&runtime, &cx).await?;
                let (built, _) = c.ensure_template(&rt, rebuild, &cx).await?;
                Ok(JobResult::Template(template_result(&rt, &built)))
            }
        },
    );
    Ok(JobIdDto { job })
}

/// `id` without its `-<rt8>`: the family (`g-<slug>`, `steam-local`) a prefix keeps across runtimes.
fn id_family(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(family, _)| family)
}

/// The one committed prefix whose role `want` accepts, from the markers alone (`layout::markers`:
/// no lock, so a launch can ask while another prefix is busy). It answers by role, never by an id
/// derived from today's route: a route change or a re-pin leaves the prefix where it was.
///
/// `planned` is the id today's route would give and only tightens the answer: a directory of the
/// same family whose marker does not read may be the prefix asked for, so it is that error, not
/// "none". Two prefixes with the role are `Conflict`: which one holds the saves or the login is
/// the user's call.
fn by_role(
    data: &Path,
    planned: &PrefixId,
    want: impl Fn(&PrefixRole) -> bool,
) -> Result<Option<PrefixMeta>, CoreError> {
    let m = layout::markers(&layout::prefixes_dir(data))?;
    let family = id_family(planned.as_str());
    let same_family = |dir: &PathBuf| {
        dir.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| id_family(n) == family)
    };
    if let Some((_, e)) = m.unreadable.into_iter().find(|(dir, _)| same_family(dir)) {
        return Err(e.into());
    }
    let mut found: Vec<PrefixMeta> = m.metas.into_iter().filter(|m| want(&m.role)).collect();
    if found.len() > 1 {
        let ids: Vec<&str> = found.iter().map(|m| m.id.as_str()).collect();
        return Err(CoreError::conflict(format!(
            "{} prefixes hold the same role ({})",
            ids.len(),
            ids.join(", ")
        ))
        .with_detail("keep one with `jmac prefix delete <id>`"));
    }
    Ok(found.pop())
}

/// `game`'s own prefix, by `PrefixRole::Game` ([`by_role`]; `planned`: its `g-<slug>-<rt8>` of
/// today's route). It stays where the game's saves are after a route change or a re-pin, and a
/// game that moved to the Steam prefix keeps it unused (§7.6).
pub(crate) fn game_prefix(
    data: &Path,
    game: &GameId,
    planned: &PrefixId,
) -> Result<Option<PrefixMeta>, CoreError> {
    by_role(
        data,
        planned,
        |r| matches!(r, PrefixRole::Game { game: g } if g == game),
    )
}

/// The Steam prefix, by `PrefixRole::SteamClient` ([`by_role`]; `planned`: `steam-local-<rt8>` of
/// the catalog's Steam lane). Its id was fixed when it was provisioned (§9.6), so it may name an
/// older runtime than the lane's; a `--scratch` client's prefix has the role `Scratch` and is
/// never this one.
pub(crate) fn steam_prefix(
    data: &Path,
    planned: &PrefixId,
) -> Result<Option<PrefixMeta>, CoreError> {
    by_role(data, planned, |r| {
        matches!(r, PrefixRole::SteamClient { .. })
    })
}

/// Refuses a launch that would start a second prefix beside the one its role has (§8.5, §9.6:
/// lost saves, or a second Valve login). The library plans a found prefix on its bound runtime
/// (`library::routed_prefix`), so this is what a bound build that can no longer run comes to,
/// and every other way a plan can name another id.
fn refuse_second_prefix(data: &Path, plan: &LaunchPlan) -> Result<(), CoreError> {
    let found = match (plan.prefix.kind(), &plan.game) {
        (PrefixIdKind::Game, Some(game)) => game_prefix(data, game, &plan.prefix)?,
        (PrefixIdKind::Steam, _) => steam_prefix(data, &plan.prefix)?,
        _ => None,
    };
    match found {
        Some(m) if m.id != plan.prefix => {
            // A route change (`cutscenes-mf-missing` → dappermint, M4 WP-4.7 task 9) moves no
            // prefix by itself: the prefix migrates first (`MigratePrefix`, WP-6.3).
            let migrate = if m.runtime.id != plan.runtime.id {
                format!(
                    "; migrate prefix {} to {} first, then launch again",
                    m.id, plan.runtime.id
                )
            } else {
                String::new()
            };
            Err(CoreError::conflict(format!(
                "this launch belongs in prefix {} on {} ({}), but its plan names {} on {} ({}); \
                 a second prefix would leave the saves or the Steam sign-in behind, so none is \
                 made{migrate}",
                m.id,
                m.runtime.id,
                m.runtime.sha8(),
                plan.prefix,
                plan.runtime.id,
                plan.runtime.sha8()
            )))
        }
        _ => Ok(()),
    }
}

/// The slug a library game's prefix is named after (§4, §5: `g-<slug>-<rt8>`), as the library
/// plans its launch (contract-changes "WP-1.2" item 10): the game's own title slug from the
/// library index or its Steam manifest, and the planned runtime. A game the library does not
/// have is `NotFound` (add or install it first), and one that launches into the shared Steam
/// prefix has no prefix of its own (`Conflict`).
async fn library_slug(s: &Services, game: &GameId) -> Result<(String, ArtifactId), CoreError> {
    let plan = super::library::plan(
        s,
        crate::api::PlanRequest {
            target: crate::api::PlanTarget::Game(game.clone()),
            renderer: None,
        },
    )
    .await?;
    let planned = plan
        .prefix
        .ok_or_else(|| CoreError::internal(format!("the plan of {game} names no prefix")))?;
    if planned.kind() != PrefixIdKind::Game {
        return Err(CoreError::conflict(format!(
            "{game} runs in the shared prefix {planned}; it has no prefix of its own"
        )));
    }
    let slug = id_family(planned.as_str())
        .strip_prefix("g-")
        .ok_or_else(|| CoreError::internal(format!("{planned} is not g-<slug>-<rt8>")))?
        .to_owned();
    Ok((slug, plan.runtime))
}

pub(crate) async fn prefix_create(
    s: &Services,
    r: PrefixCreateRequest,
) -> Result<JobIdDto, CoreError> {
    let c = ctx(s)?;
    let library = match &r.target {
        PrefixCreateTarget::Game(game) => Some(library_slug(s, game).await?),
        PrefixCreateTarget::Scratch(_) => None,
    };
    let runtime = match (&r.runtime, &library) {
        (Some(id), _) => id.clone(),
        // The runtime the library plans the game's launch on.
        (None, Some((_, planned))) => planned.clone(),
        (None, None) => c.default_runtime()?,
    };
    let spec = c.spec(&runtime)?;
    let rt8 = spec.artifact.sha8();
    let (id, role, drives, kind) = match &r.target {
        PrefixCreateTarget::Scratch(name) => (
            PrefixId::scratch(&slug(name), &rt8)?,
            PrefixRole::Scratch,
            // Scratch prefixes run tools and test apps by their host path (`Z:\…`).
            DrivePolicy::Open,
            JobKind::CreateScratchPrefix {
                name: name.clone(),
                runtime: r.runtime.clone(),
            },
        ),
        PrefixCreateTarget::Game(game) => (
            PrefixId::game(
                library
                    .as_ref()
                    .map(|(slug, _)| slug.as_str())
                    .unwrap_or_else(|| game.as_str()),
                &rt8,
            )?,
            PrefixRole::Game { game: game.clone() },
            // `d:` → the install root is mapped at launch ([`ensure_for_launch`], §9.4).
            DrivePolicy::Scoped { map: Vec::new() },
            JobKind::CreatePrefix(game.clone()),
        ),
    };
    // One prefix per game (§8.5): `--runtime` picks the runtime of its first prefix, not a second.
    if let PrefixCreateTarget::Game(game) = &r.target
        && let Some(m) = game_prefix(&c.data, game, &id)?
    {
        return Err(CoreError::conflict(format!(
            "{game} has its prefix already: {} on {}",
            m.id, m.runtime.id
        )));
    }
    let req = CreateRequest {
        id: id.clone(),
        role,
        drives,
        user_dirs: UserDirPolicy::RealDirs,
    };
    let job = s.jobs.start(
        &kind,
        crate::services::jobs::titles::label(&c.data, &kind, format!("Creating prefix {id}")),
        move |cx| {
            let c = c.clone();
            let req = req.clone();
            let runtime = runtime.clone();
            async move {
                let rt = c.runtime(&runtime, &cx).await?;
                let built = c.ready_template(&rt, &cx).await?;
                let created = c.create(&rt, &built, req).await?;
                Ok(JobResult::PrefixCreated(PrefixCreated {
                    prefix: created.prefix.meta.id.clone(),
                    runtime: rt.spec.artifact.id.clone(),
                    template: created.prefix.meta.template.clone(),
                    elapsed: Millis::from(created.elapsed),
                }))
            }
        },
    );
    Ok(JobIdDto { job })
}

/// The role a launch's prefix is created with, from its id (§5): a game's `g-<slug>-<rt8>` or a
/// scratch prefix (`run --exe`'s shared `s-exe-<rt8>`). The Steam prefix is the Steam service's
/// (§9.6), templates are built, and exports are WP-5.x's, so a missing one of those is refused.
fn launch_role(plan: &LaunchPlan) -> Result<PrefixRole, CoreError> {
    match plan.prefix.kind() {
        PrefixIdKind::Game => plan
            .game
            .clone()
            .map(|game| PrefixRole::Game { game })
            .ok_or_else(|| {
                CoreError::invalid_input(format!("the plan for {} names no game", plan.prefix))
            }),
        PrefixIdKind::Scratch => Ok(PrefixRole::Scratch),
        other => Err(CoreError::unsupported(format!(
            "a launch does not create prefix {} ({other:?}); it is made by its own service",
            plan.prefix
        ))),
    }
}

/// The drive policy a launch needs (§9.4), or `None` when `policy` already has it: `d:` → `root`
/// as the plan expects (the library plans against a Scoped prefix with `d:` → the program's
/// directory), and `y:` → the runtime's `share/wine` (`data`, [`wtm_prefix::drives::runtime_data`]:
/// the shared wine-mono and wine-gecko, which a Scoped prefix reaches through no other drive; R22,
/// contract-changes "WP-1.7" item 32). Other scoped letters stay; an `Open` prefix (an older
/// scratch prefix) becomes Scoped, as planned, and needs no `y:` while it is `Open`.
fn launch_drives(
    policy: &DrivePolicy,
    root: &UnixPath,
    data: Option<&DriveMap>,
) -> Option<DrivePolicy> {
    let d = DriveMap {
        letter: DriveLetter::D,
        target: root.clone(),
    };
    let want: Vec<DriveMap> = std::iter::once(d).chain(data.cloned()).collect();
    match policy {
        DrivePolicy::Scoped { map } if want.iter().all(|w| map.contains(w)) => None,
        DrivePolicy::Scoped { map } => {
            let mut map: Vec<DriveMap> = map
                .iter()
                .filter(|m| want.iter().all(|w| w.letter != m.letter))
                .cloned()
                .collect();
            map.extend(want);
            Some(DrivePolicy::Scoped { map })
        }
        DrivePolicy::Open => Some(DrivePolicy::Scoped { map: want }),
    }
}

/// Whether `plan` was made against an `Open` prefix: it launches by `Z:\<host path>` (the
/// planner's fallback when no scoped letter maps the program, `wtm_plan::program`), which is
/// what a `runtime.drives = "open"` recipe (or the `defaults.drives` flag) gives (§9.4, R9).
/// The prefix then follows the plan: `Open` (`z:` → `/`) instead of Scoped.
fn plans_open(plan: &LaunchPlan) -> bool {
    plan.program.exe.drive() == DriveLetter::Z
}

/// The drive policy an `Open` launch needs, or `None` when the prefix is `Open` already. Its
/// scoped letters stay mapped (an `Open` policy only adds `z:`), so switching back to Scoped
/// later keeps `d:`.
fn open_drives(policy: &DrivePolicy) -> Option<DrivePolicy> {
    match policy {
        DrivePolicy::Open => None,
        DrivePolicy::Scoped { .. } => Some(DrivePolicy::Open),
    }
}

/// The composer's step 3 (§3.2; §7.4 step 3, contract-changes "WP-1.5" item 7b): the prefix of
/// `plan` is ready for the supervisor.
///
/// 0. A plan that names another prefix than the one its role has is refused (`Conflict`,
///    [`refuse_second_prefix`]), before anything is created.
/// 1. It is created from the runtime's ready template when missing (role from its id, Scoped
///    with `d:` → `drive_d`, or `Open` for a plan that launches by `Z:\` ([`plans_open`]); real
///    user folders); a template that is missing is built first.
/// 2. Under the prefix lock: its hives must pass the launch check
///    (`wtm_prefix::health::quick_check`; a damaged one is `Integrity` with the snapshot to
///    restore, "Restore last good", or the reset command when there is none: §7.6, never repaired
///    automatically); it must be bound to the planned runtime; `last-good` is taken when the
///    last session earned one ([`note_last_session`]); `d:` is moved to `drive_d` when it
///    maps elsewhere, and `y:` to the runtime's `share/wine` ([`launch_drives`]), or the prefix
///    becomes `Open` for an `Open` plan ([`open_drives`]), unless a live session runs in the
///    prefix (`Conflict`: `run --exe` shares `s-exe-<rt8>`);
///    then `wtm_prefix::reconcile` brings it to the plan's
///    `prefix_ops` (the library plans against a fresh clone, so they are the whole desired state
///    relative to the template): links checked and re-applied, registry deltas offline (or
///    through the host while its server runs), dropped ops undone. File and redistributable
///    ops are refused before anything changes (WP-4.3, WP-3.1). Last, the letters on disk are
///    held to the policy and the applied drive ops ([`settle_drives`], contract-changes "M3
///    sitting: host volume letters"): whatever Wine's mountmgr did at an earlier server start
///    (a disk image at `d:` or `e:`) is undone, so a prefix it damaged heals here without a
///    reset; with no server running, the letter types it recorded go too.
/// 3. It is attached to the supervisor with the runtime's facts (`PrefixProcesses::attach`), and
///    no server is started, so `elapsed_ms` keeps the server's start (T8).
///
/// Every op is applied here, so the supervisor starts the plan with none left
/// (`services::sessions`).
pub(crate) async fn ensure_for_launch(
    s: &Services,
    plan: &LaunchPlan,
    drive_d: Option<&UnixPath>,
) -> Result<InstalledPrefix, CoreError> {
    let c = ctx(s)?;
    let cx = JobCx::detached();
    {
        let (data, plan) = (c.data.clone(), plan.clone());
        tokio::task::spawn_blocking(move || refuse_second_prefix(&data, &plan))
            .await
            .map_err(|e| CoreError::internal(format!("prefix lookup task: {e}")))??;
    }
    let rt = c.runtime(&plan.runtime.id, &cx).await?;
    if rt.spec.artifact != plan.runtime {
        return Err(CoreError::integrity(format!(
            "the plan's runtime {} ({}) is not the one installed ({})",
            plan.runtime.id,
            plan.runtime.sha8(),
            rt.spec.artifact.sha8()
        )));
    }
    let id = plan.prefix.clone();
    let dir = layout::prefix_dir(&c.data, &id);
    let exists = {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || layout::read_meta(&dir))
            .await
            .map_err(|e| CoreError::internal(format!("prefix read task: {e}")))??
            .is_some()
    };
    let open = plans_open(plan);
    if !exists {
        let role = launch_role(plan)?;
        let map = drive_d
            .map(|root| DriveMap {
                letter: DriveLetter::D,
                target: root.clone(),
            })
            .into_iter()
            .collect();
        let req = CreateRequest {
            id: id.clone(),
            role,
            drives: if open {
                DrivePolicy::Open
            } else {
                DrivePolicy::Scoped { map }
            },
            user_dirs: UserDirPolicy::RealDirs,
        };
        let built = c.ready_template(&rt, &cx).await?;
        match c.create(&rt, &built, req).await {
            Ok(_) => {}
            // Another launch made it meanwhile: use that one.
            Err(e) if e.kind == wtm_model::ErrorKind::Conflict => {}
            Err(e) => return Err(e),
        }
    }
    let (user, home) = owner_names()?;
    let _lock = PrefixLock::acquire_blocking(&c.data, &format!("prefix-{id}"), LOCK_WAIT).await?;
    let mut p = {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
            let p = layout::load(&dir)?;
            health::require_sound(&p)?;
            Ok(p)
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix load task: {e}")))??
    };
    if p.meta.id != id || p.meta.role == PrefixRole::Template {
        return Err(CoreError::integrity(format!(
            "{} holds {} ({:?}), not the launch prefix {id}",
            dir.display(),
            p.meta.id,
            p.meta.role
        )));
    }
    if p.meta.runtime != plan.runtime {
        return Err(CoreError::conflict(format!(
            "prefix {id} is bound to {} ({}), the plan to {} ({})",
            p.meta.runtime.id,
            p.meta.runtime.sha8(),
            plan.runtime.id,
            plan.runtime.sha8()
        )));
    }
    // What the last session left, before this launch changes anything (§9.5).
    p = {
        let data = c.data.clone();
        tokio::task::spawn_blocking(move || {
            note_last_session(&data, &p, wtm_prefix::hive::now_secs());
            p
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix last-good task: {e}")))?
    };
    let data = wtm_prefix::drives::runtime_data(&rt);
    let wanted = drive_d.and_then(|root| {
        if open {
            open_drives(&p.meta.drives)
        } else {
            launch_drives(&p.meta.drives, root, data.as_ref())
        }
    });
    if let Some(policy) = wanted {
        let journal = super::sessions::journal(s);
        p = tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
            let busy = journal
                .list()
                .unwrap_or_default()
                .into_iter()
                .any(|r| r.is_live() && r.prefix == p.meta.id);
            if busy {
                return Err(CoreError::conflict(format!(
                    "prefix {} runs another program; its d: stays where it is",
                    p.meta.id
                )));
            }
            wtm_prefix::drives::apply(p.pfx.as_path(), &policy)?;
            p.meta.drives = policy;
            layout::write_meta(&p)?;
            Ok(p)
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix drive task: {e}")))??;
    }
    // Attached first: a registry delta goes through the host while its server runs.
    let handle = c.host.attach(&p, &rt).await?;
    // A prefix of an older profile revision gets this build's profile first (M4 WP-4.7 task 10):
    // offline while no server runs, else through the host (the Steam prefix while its client
    // runs); a value the prefix's applied ops set is left to the plan.
    if let wtm_prefix::profile::Upgrade::Applied {
        from,
        to,
        values,
        kept,
        own,
        online,
        steps,
    } = wtm_prefix::profile::upgrade(&mut p, &rt, c.host.as_ref(), PROFILE_STEP_DEADLINE).await?
    {
        let steps: Vec<String> = steps
            .iter()
            .map(|(s, o)| format!("{} {o:?}", s.key()))
            .collect();
        diag(format_args!(
            "prefix {id}: profile r{from} -> r{to}: {values} value(s){}, kept {kept} the plan \
             sets and {own} of the user's; steps: {}",
            if online {
                " through the running server"
            } else {
                ""
            },
            if steps.is_empty() {
                "none".into()
            } else {
                steps.join(", ")
            }
        ));
    }
    // The config's winetricks verbs this prefix lacks, before the plan's ops so the plan has the
    // last word on what a verb also sets (WP-4.3's stage; M4 Wave 0 review).
    apply_winetricks(
        s,
        &c.catalog,
        c.host.as_ref(),
        &mut p,
        &handle,
        &plan.winetricks,
        &cx,
    )
    .await?;
    let owner = Owner {
        user: &user,
        home: &home,
    };
    let report = match wtm_prefix::reconcile::reconcile(
        &mut p,
        &plan.prefix_ops,
        &owner,
        Some(c.host.as_ref()),
    )
    .await
    {
        Ok(r) => r,
        // A hive that parses badly in the offline edit: the same offer as the launch check.
        Err(wtm_prefix::PrefixError::Hive(e @ wtm_prefix::HiveError::Parse { .. })) => {
            let p = p.clone();
            return Err(
                tokio::task::spawn_blocking(move || health::damaged_prefix(&p, e))
                    .await
                    .map_err(|e| CoreError::internal(format!("prefix health task: {e}")))?
                    .into(),
            );
        }
        Err(e) => return Err(e.into()),
    };
    if !report.relinked.is_empty() {
        diag(format_args!(
            "prefix {id}: re-linked {} (replaced since the last launch)",
            report.relinked.join(", ")
        ));
    }
    if !report.seeded.is_empty() {
        diag(format_args!(
            "prefix {id}: wrote the renderer's config {}",
            report.seeded.join(", ")
        ));
    }
    if !report.kept.is_empty() {
        diag(format_args!(
            "prefix {id}: kept the user's {} (changed since the product wrote it, so never \
             overwritten)",
            report.kept.join(", ")
        ));
    }
    // Bookkeeping only: the launch goes on (wtm-prefix `seed`, "A record that cannot be read").
    if let Some(note) = &report.seed_record {
        diag(format_args!("prefix {id}: {note}"));
    }
    // The Steam prefix keeps its AppDefaults floor (Steam's executables pinned to builtin, the
    // titles WP-4.6 handed over) across every launch (research 09 §1 Layer 1).
    if p.meta.id.kind() == PrefixIdKind::Steam {
        hold_steam_floor(&c, &p, &rt).await;
    }
    if drive_d.is_some() {
        let q = p.clone();
        tokio::task::spawn_blocking(move || settle_drives(&q, true))
            .await
            .map_err(|e| CoreError::internal(format!("prefix drive task: {e}")))??;
    }
    Ok(p)
}

/// The verbs of `wanted` that `p` lacks, run through WP-4.3's winetricks stage
/// (`compat::winetricks_stage_in`) with `catalog`, and the verbs that ran recorded in
/// `AppliedState.winetricks` (the prefix's meta written). The caller holds the prefix lock and
/// attached `handle`. Returns the verbs that ran (none while they are pending, or when every verb
/// is untested on macOS and so skipped).
async fn apply_winetricks(
    s: &Services,
    catalog: &Catalog,
    host: &dyn PrefixProcesses,
    p: &mut InstalledPrefix,
    handle: &wtm_model::PrefixHandle,
    wanted: &[String],
    cx: &JobCx,
) -> Result<std::collections::BTreeSet<String>, CoreError> {
    let verbs: std::collections::BTreeSet<String> = wanted
        .iter()
        .filter(|v| !p.meta.applied.winetricks.contains(*v))
        .cloned()
        .collect();
    if verbs.is_empty() {
        return Ok(verbs);
    }
    let ran = super::compat::winetricks_stage_in(s, catalog, host, p, handle, &verbs, cx).await?;
    if !ran.is_empty() {
        p.meta.applied.winetricks.extend(ran.iter().cloned());
        let q = p.clone();
        tokio::task::spawn_blocking(move || layout::write_meta(&q))
            .await
            .map_err(|e| CoreError::internal(format!("prefix meta task: {e}")))??;
    }
    Ok(ran)
}

/// `Core::winetricks_with_catalog` (kickoff Q5's real-Wine harness; contract-changes "M4:
/// WP-4.3" §7 Core 3): `verbs` in the existing prefix `id` as [`ensure_for_launch`]'s winetricks
/// step runs them (under the prefix lock, its hives sound, attached to the supervisor with the
/// runtime it is bound to, then [`apply_winetricks`]), with `catalog` in place of the compiled
/// one. No other launch step runs.
pub(crate) async fn winetricks_in(
    s: &Services,
    catalog: &Catalog,
    id: &PrefixId,
    verbs: &[String],
) -> Result<std::collections::BTreeSet<String>, CoreError> {
    let c = ctx(s)?;
    let cx = JobCx::detached();
    let dir = layout::prefix_dir(&c.data, id);
    let _lock = PrefixLock::acquire_blocking(&c.data, &format!("prefix-{id}"), LOCK_WAIT).await?;
    let mut p = tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
        let p = layout::load(&dir)?;
        health::require_sound(&p)?;
        Ok(p)
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix load task: {e}")))??;
    if &p.meta.id != id || p.meta.role == PrefixRole::Template {
        return Err(CoreError::invalid_input(format!(
            "{} holds {} ({:?}), not a prefix winetricks may change",
            p.pfx.as_path().display(),
            p.meta.id,
            p.meta.role
        )));
    }
    let rt = c.bound_runtime(&p.meta, &cx).await?;
    let handle = c.host.attach(&p, &rt).await?;
    apply_winetricks(s, catalog, c.host.as_ref(), &mut p, &handle, verbs, &cx).await
}

/// Holds the letters of a launch prefix to its policy and applied drive ops (§9.4;
/// `wtm_prefix::drives::normalise`, contract-changes "M3 sitting: host volume letters"): the
/// plan's letters point where the plan expects and keep no raw device link, and a Scoped
/// prefix loses every other letter and reserves the free ones, so Wine's mountmgr gives a
/// mounted removable volume no letter there; an `Open` one gives up the reservations it held
/// while it was Scoped. With `types` and no server running, the letter types mountmgr recorded
/// go too ([`scrub_letter_types`]; with a server they wait for a later launch). The caller
/// holds the prefix lock. Only links change, so this is safe while a server runs.
fn settle_drives(p: &InstalledPrefix, types: bool) -> Result<(), CoreError> {
    let pfx = p.pfx.as_path();
    let letters = wtm_prefix::drives::Layout::in_use(&p.meta.drives, &p.meta.applied.ops)?;
    let n = wtm_prefix::drives::normalise(pfx, &letters)?;
    let scrubbed = if types && !wtm_prefix::server::server_running(pfx) {
        scrub_letter_types(p, &letters)?
    } else {
        Vec::new()
    };
    if n.found_volumes() || !n.mapped.is_empty() || !scrubbed.is_empty() {
        let types = if scrubbed.is_empty() {
            String::new()
        } else {
            format!("; letter types {}", scrubbed.join(" "))
        };
        diag(format_args!(
            "prefix {}: drives held to its policy ({}{types})",
            p.meta.id,
            n.summary()
        ));
    }
    Ok(())
}

/// `wtm_prefix::drives::scrub_types` for `p` held to `letters`, the names deleted. The scrub
/// waits for a later time, with nothing deleted, while a server serves the prefix, and also
/// when `system.reg` does not parse (a diagnostic says so): the letters are held already, a
/// type only makes a drive removable, and the launch check (§7.6) is the one that refuses a
/// damaged hive, so this step adds no way for a launch to fail.
fn scrub_letter_types(
    p: &InstalledPrefix,
    letters: &wtm_prefix::drives::Layout,
) -> Result<Vec<String>, CoreError> {
    match wtm_prefix::drives::scrub_types(
        p.pfx.as_path(),
        letters,
        &p.meta.applied.ops,
        wtm_prefix::hive::now_secs(),
    ) {
        Ok(v) => Ok(v),
        Err(wtm_prefix::PrefixError::ServerRunning(_)) => Ok(Vec::new()),
        Err(wtm_prefix::PrefixError::Hive(e @ wtm_prefix::HiveError::Parse { .. })) => {
            diag(format_args!(
                "prefix {}: its letter types stay (the hive does not parse: {e})",
                p.meta.id
            ));
            Ok(Vec::new())
        }
        Err(e) => Err(e.into()),
    }
}

/// The composer's last step before the spawn (contract-changes "M3 sitting: host volume
/// letters"): the launch prefix's letters are held again to what [`ensure_for_launch`] left
/// ([`settle_drives`], links only), under its lock. It covers a server started since then
/// whose mountmgr pass has already run (the shim's pre-warm starts one): a mountmgr that broke
/// Wine's rules there is undone before the game opens its program by `D:\`. It is not ordered
/// after the mountmgr of a server that the spawn itself starts, and nothing waits for a pass
/// still running. What keeps `d:` the install root in those cases is that the hold left `d:`
/// mapped with no `d::`: under mountmgr's rules such a letter is never free, and no device link
/// hands it to a volume.
pub(crate) async fn reassert_launch_drives(
    s: &Services,
    prefix: &PrefixId,
) -> Result<(), CoreError> {
    let data = s.root.data.clone();
    let _lock = PrefixLock::acquire_blocking(&data, &format!("prefix-{prefix}"), LOCK_WAIT).await?;
    let dir = layout::prefix_dir(&data, prefix);
    tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
        let p = layout::load(&dir)?;
        settle_drives(&p, false)
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix drive task: {e}")))?
}

/// The Steam prefix as the client host sees it (§9.6; contract-changes "WP-1.8b" item 6): its
/// id, its role (`SteamClient` with no account until wintomac's sign-in, WP-1.8b item 1; or a
/// scratch prefix), the catalog's `[steam_prefix]` drives (`Open` until the M3 Scoped check),
/// one letter per library folder (`libraries`), real user folders, and the runtime's facts from
/// `wtm-runtime`'s providers.
#[derive(Clone)]
struct SteamPrefix {
    c: Ctx,
    rt: InstalledRuntime,
    req: CreateRequest,
    /// `s:` → `$DATA/steam/library`, then the further folders (§9.6).
    libraries: Vec<DriveMap>,
}

/// The Steam library folders (§5, §9.6): WP-4.10's `steam/libraries.toml`
/// (`wtm_store::libraries::load`, M4 contracts B3, C6), the default folder (`s:` →
/// `$DATA/steam/library`) first. The library service's planner view
/// (`services::library::steam::library_drives`) reads the same file, so both list the same
/// folders on the same letters.
fn steam_library_folders(data: &Path) -> Result<Vec<wtm_model::LibraryFolder>, CoreError> {
    Ok(wtm_store::libraries::load(&wtm_store::Paths::custom(data))?.folders)
}

/// The library letters of the Steam prefix under `data` (`s:`, `t:`, …; never `y:`): each
/// folder's own letter, mapped to its root. `libraries.toml` is the user's to edit, so a letter
/// outside `wtm_prefix::drives::LIBRARY_LETTERS`, a letter used twice or more than 19 folders is
/// refused (`check_library_letters`).
fn steam_library_drives(data: &Path) -> Result<Vec<DriveMap>, CoreError> {
    let maps: Vec<DriveMap> = steam_library_folders(data)?
        .into_iter()
        .map(|f| DriveMap {
            letter: f.letter,
            target: f.root,
        })
        .collect();
    wtm_prefix::drives::check_library_letters(&maps)?;
    Ok(maps)
}

// ---- M4 (contracts C2, C4; WP-4.7) -----------------------------------------------------------

/// How long one Wine step of a profile upgrade may take (`regsvr32 mscoree.dll`, ≈ 2.8 s warm,
/// [M WP-3.3]).
const PROFILE_STEP_DEADLINE: Duration = Duration::from_secs(60);

/// Makes the existing prefix `id` known to the host in this process (`PrefixProcesses::attach`,
/// with the runtime build it is bound to) and returns it with the prefix lock it took, still
/// held; `None` when there is no such prefix. Nothing is created, changed or started. For a
/// caller that asks the host about a prefix before this process has launched into it:
/// `PrefixProcesses::server` and `stop` answer only for an attached prefix, and a launch attaches
/// at its prefix step ([`ensure_for_launch`]), so until then a server another process left there
/// (a CLI's `game warm`, the app's) is one the host does not see, while `wtm_prefix` (a clone, a
/// snapshot) still refuses the served prefix. The later attach of the launch finds the same host.
///
/// The lock is the caller's to keep for what it does to that server. While it is held no other
/// process is inside its prefix step (`ensure_for_launch` holds the same lock: its reconcile's
/// registry import runs through the prefix's server), so a server ended under it is not one such
/// a step is using; the wait for it is [`LOCK_WAIT`], and what the journal said before the wait
/// is to be read again after it (`sessions::end_warm_server`).
pub(crate) async fn attach_existing(
    s: &Services,
    id: &PrefixId,
) -> Result<Option<(InstalledPrefix, PrefixLock)>, CoreError> {
    let c = ctx(s)?;
    let dir = layout::prefix_dir(&c.data, id);
    let lock = PrefixLock::acquire_blocking(&c.data, &format!("prefix-{id}"), LOCK_WAIT).await?;
    let Some(p) = tokio::task::spawn_blocking(move || -> Result<_, CoreError> {
        Ok(match layout::read_meta(&dir)? {
            Some(_) => Some(layout::load(&dir)?),
            None => None,
        })
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix load task: {e}")))??
    else {
        return Ok(None);
    };
    let rt = c.bound_runtime(&p.meta, &JobCx::detached()).await?;
    c.host.attach(&p, &rt).await?;
    Ok(Some((p, lock)))
}

/// A throwaway clone of prefix `of` for the §10.6 probe (never the game's own prefix): an APFS
/// clone under `prefixes/s-probe-<rt8>-<n>` with the role `Scratch` (`wtm_prefix::scratch`), made
/// under `of`'s lock after the space preflight (`wtm_store::space::CLONE`). A prefix a
/// wineserver serves is refused (`Busy`: its hives may be half written). The sessions composer
/// (WP-4.2) runs the probe in it, then [`discard_clone`]s it.
#[allow(dead_code)] // the sessions composer (WP-4.2) runs the probe
pub(crate) async fn throwaway_clone(
    s: &Services,
    of: &PrefixId,
) -> Result<InstalledPrefix, CoreError> {
    let data = s.root.data.clone();
    let dir = layout::prefix_dir(&data, of);
    {
        let store = super::artifacts::open_store(s).await?;
        let dir = UnixPath::new(&dir).map_err(|e| CoreError::internal(e.to_string()))?;
        tokio::task::spawn_blocking(move || store.preflight_at(&dir, wtm_store::space::CLONE))
            .await
            .map_err(|e| CoreError::internal(format!("space preflight task: {e}")))??;
    }
    let _lock = PrefixLock::acquire_blocking(&data, &format!("prefix-{of}"), LOCK_WAIT).await?;
    let of = of.clone();
    tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
        if layout::read_meta(&dir)?.is_none() {
            return Err(CoreError::not_found(format!("there is no prefix {of}")));
        }
        let source = layout::load(&dir)?;
        match wtm_prefix::scratch::throwaway(&source, &data) {
            Err(wtm_prefix::PrefixError::ServerRunning(_)) => Err(CoreError::busy(format!(
                "prefix {of} is in use; a probe clones it only while no Wine program runs there"
            ))),
            other => Ok(other?),
        }
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix clone task: {e}")))?
}

/// Deletes a [`throwaway_clone`]: its wineserver (the probe's) is ended first through the host,
/// then the clone is removed under its lock. Anything that is not such a clone is refused
/// (`InvalidInput`), so a game's own prefix can never be discarded here.
#[allow(dead_code)] // the sessions composer (WP-4.2) runs the probe
pub(crate) async fn discard_clone(s: &Services, clone: &InstalledPrefix) -> Result<(), CoreError> {
    if clone.meta.role != PrefixRole::Scratch || !wtm_prefix::scratch::is_throwaway(&clone.meta.id)
    {
        return Err(CoreError::invalid_input(format!(
            "{} is not a throwaway clone; it is not discarded",
            clone.meta.id
        )));
    }
    let pfx = clone.pfx.as_path().to_path_buf();
    if wtm_prefix::server::server_running(&pfx) {
        if let Some(host) = s.seams.prefix_processes.as_ref() {
            match host
                .stop(
                    &clone.meta.id,
                    wtm_model::StopTarget::All,
                    wtm_model::StopMode::Kill,
                )
                .await
            {
                Ok(()) => {}
                Err(e) if e.kind == wtm_model::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        if !server_down(&pfx, Duration::from_secs(15)).await {
            return Err(CoreError::busy(format!(
                "the probe's wineserver in {} did not end",
                clone.meta.id
            )));
        }
    }
    let data = s.root.data.clone();
    let id = clone.meta.id.clone();
    let _lock = PrefixLock::acquire_blocking(&data, &format!("prefix-{id}"), LOCK_WAIT).await?;
    let clone = clone.clone();
    tokio::task::spawn_blocking(move || wtm_prefix::scratch::discard(&clone))
        .await
        .map_err(|e| CoreError::internal(format!("prefix discard task: {e}")))?
        .map_err(CoreError::from)
}

/// Installs runtime `id` on demand (`PlanError::RuntimeNotInstalled`, M4 contracts A8: the
/// dappermint lane), then its ready template and the media pre-warm. The sessions composer
/// (WP-4.2) catches the plan error and calls it inside the launch's job (`cx`: progress and
/// cancel). A pre-warm that left no registry is not repeated for [`PREWARM_MEMO`] (one per
/// launch): the install's hook, this call and `ensure_for_launch` run `mfplay` once between them.
///
/// - A runtime this Mac cannot run is refused (`Unsupported`: dappermint below macOS 26).
/// - An installed one only gets its template ([`Ctx::ready_template`]); nothing is fetched.
/// - Otherwise `NoticeCode::InstallingRuntime` is emitted (not kept: it is about this launch) and
///   the runtime is installed with the providers it requires ([`install_specs`]), as the artifacts
///   service's jobs install: the same step-8 hooks (the template and the pre-warm), the job's
///   journal row, and `ArtifactEvent::Installed` for each artifact on the job's bus before it
///   ends. A non-production root adopts the pinned archives in `$DEV/downloads` first, so a dev
///   Mac fetches nothing it already has (CLAUDE.md "Dev data dir"). Every archive is verified
///   against its catalog pin either way.
/// - With injected runtime providers (tests, `Seams.runtime_providers`), the provider's own
///   `provision` is the install.
#[allow(dead_code)] // the sessions composer (WP-4.2) catches the plan error and calls it
pub(crate) async fn ensure_runtime(
    s: &Services,
    id: &ArtifactId,
    cx: &JobCx,
) -> Result<(), CoreError> {
    let c = ctx(s)?;
    let spec = c.spec(id)?;
    if !c.offered(id) {
        return Err(CoreError::unsupported(format!(
            "{id} cannot run on this Mac (it needs macOS {} or later)",
            spec.min_macos
        )));
    }
    match c.runtime(id, cx).await {
        Ok(rt) => {
            c.ready_template(&rt, cx).await?;
            return Ok(());
        }
        Err(e) if e.kind == wtm_model::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    s.bus.emit(wtm_model::CoreEvent::Notice(wtm_model::Notice {
        level: wtm_model::NoticeLevel::Info,
        code: wtm_model::NoticeCode::InstallingRuntime,
        message: "Installing the engine for this game".into(),
    }));
    if s.seams.runtime_providers.is_empty() {
        install_runtime_archives(s, &c, &spec, cx).await?;
    }
    let rt = c.runtime(id, cx).await?;
    c.ready_template(&rt, cx).await?;
    Ok(())
}

/// The store install of `spec` and the providers it requires (see [`ensure_runtime`]).
async fn install_runtime_archives(
    s: &Services,
    c: &Ctx,
    spec: &RuntimeSpec,
    cx: &JobCx,
) -> Result<(), CoreError> {
    let specs = runtime_install_specs(&c.catalog, c.trees.as_ref(), spec)?;
    if specs.is_empty() {
        return Ok(());
    }
    let store = super::artifacts::open_store(s).await?;
    let hooks = super::artifacts::prepare_hooks(s);
    install_specs(store, &hooks, &specs, dev_downloads(s).as_deref(), cx).await?;
    Ok(())
}

/// The install specs of runtime `spec` and of the providers it requires, leaving out what
/// `trees` has committed already (providers first, the runtime last).
fn runtime_install_specs(
    catalog: &Catalog,
    trees: &dyn wtm_runtime::ArtifactTrees,
    spec: &RuntimeSpec,
) -> Result<Vec<wtm_fetch::InstallSpec>, CoreError> {
    let ids = spec
        .requires
        .iter()
        .map(|r| r.artifact.clone())
        .chain(std::iter::once(spec.artifact.id.clone()));
    let mut specs = Vec::new();
    for id in ids {
        let a = catalog
            .artifact_ref(&id)
            .ok_or_else(|| CoreError::not_found(format!("{id} is not in the catalog")))?;
        if trees.root(&a).is_some() {
            continue;
        }
        specs.push(
            wtm_fetch::InstallSpec::from_catalog(catalog, &id)
                .ok_or_else(|| CoreError::not_found(format!("{id} is not installable")))?,
        );
    }
    Ok(specs)
}

/// Installs `specs` into `store` as the artifacts service's install and import jobs do: with the
/// step-8 `hooks` (the template and the media pre-warm), the archives in `downloads` adopted first
/// (`wtm_fetch::import_local`: verified against their pins; nothing is fetched for them), each
/// remaining one through the install transaction (its kept archive, else a download), recorded in
/// the job's journal row, and every artifact this call installed announced on the job's bus
/// (`ArtifactEvent::Installed`, before the job ends), so `/engines` and `/welcome` refetch.
/// Returns what it installed.
async fn install_specs(
    store: Arc<wtm_store::Store>,
    hooks: &[Arc<dyn PrepareHook>],
    specs: &[wtm_fetch::InstallSpec],
    downloads: Option<&Path>,
    cx: &JobCx,
) -> Result<Vec<wtm_model::ArtifactRef>, CoreError> {
    let inst = super::artifacts::installer(store.clone(), hooks)?;
    let mut done = Vec::new();
    if let Some(downloads) = downloads {
        let r = wtm_fetch::import_local(&inst, specs, downloads, cx).await?;
        if !r.imported.is_empty() || !r.cached.is_empty() {
            diag(format_args!(
                "adopted {} archive(s) from {} ({} kept for the install)",
                r.imported.len() + r.cached.len(),
                downloads.display(),
                r.cached.len()
            ));
        }
        for a in r.imported {
            super::artifacts::announce(
                cx,
                wtm_model::ArtifactEvent::Installed {
                    artifact: a.clone(),
                },
            );
            done.push(a);
        }
    }
    let journal = cx.job.map(|id| store.journal_handle(id));
    for spec in specs {
        cx.check_cancelled()?;
        if done.contains(&spec.artifact) {
            continue;
        }
        let installed = {
            let (store, r) = (store.clone(), spec.artifact.clone());
            tokio::task::spawn_blocking(move || store.installed_build(&r))
                .await
                .map_err(|e| CoreError::internal(format!("store task: {e}")))??
        };
        if installed.is_some_and(|i| i.state == wtm_store::IndexState::Installed) {
            continue;
        }
        let mut req = wtm_fetch::InstallRequest::new(spec);
        req.journal = journal.as_ref();
        let out = inst.install(req, cx).await?;
        if !out.already_installed {
            super::artifacts::announce(
                cx,
                wtm_model::ArtifactEvent::Installed {
                    artifact: spec.artifact.clone(),
                },
            );
            done.push(spec.artifact.clone());
        }
    }
    Ok(done)
}

/// `$DEV/downloads` on a non-production root (the spike downloads), never in this crate's tests.
fn dev_downloads(s: &Services) -> Option<PathBuf> {
    if cfg!(test) || s.root.kind == crate::wiring::DataKind::Production {
        return None;
    }
    crate::wiring::dev_dir_from_env()
        .map(|d| d.join("downloads"))
        .filter(|d| d.is_dir())
}

/// `doctor`'s data-root depth check (CCR-3.6-5): `Fail` when a catalog runtime this Mac can run
/// would put its `kernel32.dll` past Wine's limit under this data root (Wine cannot boot there;
/// `BuildTemplate` refuses it by name too), `Warn` when `kernel32.dll` fits but its
/// longest-named neighbour would not, `None` when every runtime fits (doctor's report is
/// unchanged then).
pub(crate) fn data_root_depth_check(data: &Path) -> Option<crate::api::DoctorCheck> {
    let catalog = catalog().ok()?;
    let macos = wtm_runtime::host::host_macos().ok();
    let mut worst: Option<(crate::api::CheckStatus, String)> = None;
    for spec in catalog.runtime_specs() {
        if macos.is_some_and(|m| m < spec.min_macos) {
            continue;
        }
        let (status, msg) = match tmpl::depth(data, &spec) {
            tmpl::Depth::Fits => continue,
            tmpl::Depth::Tight { len } => (
                crate::api::CheckStatus::Warn,
                format!(
                    "the data root is close to Wine's path limit: {}'s kernel32.dll is at {len} \
                     characters of {}, and its longest DLL would not fit; a shorter data root \
                     avoids failures in games",
                    spec.artifact.id,
                    tmpl::MAX_KERNEL32_PATH
                ),
            ),
            tmpl::Depth::TooDeep { .. } => (
                crate::api::CheckStatus::Fail,
                tmpl::require_shallow_root(data, &spec).err()?.to_string(),
            ),
        };
        let worse = worst
            .as_ref()
            .is_none_or(|(w, _)| status == crate::api::CheckStatus::Fail && *w != status);
        if worse {
            worst = Some((status, msg));
        }
    }
    worst.map(|(status, message)| crate::api::DoctorCheck {
        id: "data_root_depth".into(),
        status,
        // The CLI's way to a shorter root (the app's copy says it in plain words, WP-4.5.2).
        hint: (status == crate::api::CheckStatus::Warn)
            .then(|| "set WINTOMAC_HOME to a shorter folder".to_owned()),
        message,
    })
}

// ---- `game install-from`'s prefix (M4 WP-4.7 tasks 1–4; `services::library::installer`) -----

/// The drive letter an installer's own folder is mapped to for its job only (§9.4 "the `i:` map").
pub(crate) const INSTALLER_LETTER: DriveLetter = DriveLetter::I;

/// A game's new prefix, made for its installer: `g-<slug>-<rt8>` with the role `Game` on the
/// default runtime (the onboarding CX runtime; the library plans the game on the build its prefix
/// is bound to afterwards), cloned from the ready template, Scoped with `d:` → `root` (the install
/// folder), `i:` → `installer_dir` and `y:` → the runtime's `share/wine` (wine-mono and
/// wine-gecko for installers that need them), attached to the host. A game that has a prefix
/// already, or a prefix id in use, is refused (`Conflict`).
pub(crate) async fn installer_prefix(
    s: &Services,
    game: &GameId,
    slug: &str,
    root: &UnixPath,
    installer_dir: &UnixPath,
    cx: &JobCx,
) -> Result<(InstalledPrefix, InstalledRuntime), CoreError> {
    let c = ctx(s)?;
    let runtime = c.default_runtime()?;
    let rt = c.runtime(&runtime, cx).await?;
    let id = PrefixId::game(slug, &rt.spec.artifact.sha8())?;
    {
        let (data, game, id) = (c.data.clone(), game.clone(), id.clone());
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            if let Some(m) = game_prefix(&data, &game, &id)? {
                return Err(CoreError::conflict(format!(
                    "{game} has its prefix already: {}",
                    m.id
                )));
            }
            if layout::prefix_dir(&data, &id).exists() {
                return Err(CoreError::conflict(format!("prefix {id} exists already")));
            }
            Ok(())
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix lookup task: {e}")))??;
    }
    let mut map = vec![
        DriveMap {
            letter: DriveLetter::D,
            target: root.clone(),
        },
        DriveMap {
            letter: INSTALLER_LETTER,
            target: installer_dir.clone(),
        },
    ];
    map.extend(wtm_prefix::drives::runtime_data(&rt));
    let req = CreateRequest {
        id,
        role: PrefixRole::Game { game: game.clone() },
        drives: DrivePolicy::Scoped { map },
        user_dirs: UserDirPolicy::RealDirs,
    };
    let built = c.ready_template(&rt, cx).await?;
    cx.check_cancelled()?;
    let created = c.create(&rt, &built, req).await?;
    if let Err(e) = c.host.attach(&created.prefix, &rt).await {
        // Not left behind with `i:` on the user's folder: nothing has run in it yet.
        if let Err(d) = delete_installer_prefix(s, &created.prefix).await {
            diag(format_args!(
                "prefix {}: not deleted after a failed attach: {d}",
                created.prefix.meta.id
            ));
        }
        return Err(e);
    }
    Ok((created.prefix, rt))
}

/// Runs `program` (with `args`) in `p` through the host and waits for it, at most `deadline`;
/// the job's cancel ends every process of the prefix (`stop(All, Kill)`) and is `Cancelled`.
pub(crate) async fn run_installer_program(
    s: &Services,
    p: &InstalledPrefix,
    rt: &InstalledRuntime,
    program: wtm_model::DosPath,
    args: Vec<String>,
    deadline: Duration,
    cx: &JobCx,
) -> Result<wtm_model::ToolOutput, CoreError> {
    let host = s.prefix_processes()?;
    let handle = host.attach(p, rt).await?;
    let run = host.run_tool(
        &handle,
        wtm_model::WineTool::Exe { program, args },
        deadline,
    );
    tokio::select! {
        out = run => out,
        () = cx.cancel.cancelled() => {
            let _ = host
                .stop(&p.meta.id, wtm_model::StopTarget::All, wtm_model::StopMode::Kill)
                .await;
            Err(CoreError::cancelled())
        }
    }
}

/// After an installer: what it left running in `p` (a "launch now" game, a helper) gets `grace`
/// to end on its own, then every process of the prefix is ended (`stop(All, Kill)`) and its
/// server waited for, so the hives on disk hold what the installer wrote. Then `i:` goes: it is
/// dropped from the prefix's policy and the letters are held to it
/// (`wtm_prefix::drives::normalise`), under the prefix lock. `i:` goes on every outcome, also when
/// no host is wired or the server does not end (only links and the marker change, which is safe
/// while a server runs); that failure is returned after it.
pub(crate) async fn settle_after_installer(
    s: &Services,
    p: &InstalledPrefix,
    grace: Duration,
) -> Result<InstalledPrefix, CoreError> {
    let host = s.prefix_processes();
    let mut ended: Result<(), CoreError> = Ok(());
    if !prefix_quiet(host.as_deref().ok(), p, grace).await {
        ended = match &host {
            Ok(host) => match host
                .stop(
                    &p.meta.id,
                    wtm_model::StopTarget::All,
                    wtm_model::StopMode::Kill,
                )
                .await
            {
                Ok(()) => Ok(()),
                Err(e) if e.kind == wtm_model::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            },
            Err(e) => Err(e.clone()),
        };
        if !prefix_quiet(host.as_deref().ok(), p, Duration::from_secs(15)).await && ended.is_ok() {
            ended = Err(CoreError::busy(format!(
                "the installer's wineserver in {} did not end",
                p.meta.id
            )));
        }
    }
    let settled = drop_installer_letter(s, p).await;
    ended?;
    settled
}

/// Whether no wineserver serves `p` within `wait`: neither its server lock
/// (`wtm_prefix::server::server_running`) nor `host`'s own record of the server it started
/// (`PrefixProcesses::server`) says one runs. A server lives while any program of the prefix
/// does, so this is also "nothing the installer left runs on".
async fn prefix_quiet(
    host: Option<&dyn PrefixProcesses>,
    p: &InstalledPrefix,
    wait: Duration,
) -> bool {
    let started = std::time::Instant::now();
    loop {
        let locked = wtm_prefix::server::server_running(p.pfx.as_path());
        let hosted = match host {
            Some(h) => h.server(&p.meta.id).await.ok().flatten().is_some(),
            None => false,
        };
        if !locked && !hosted {
            return true;
        }
        if started.elapsed() >= wait {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// `i:` out of `p`'s policy and its letters held to it, under the prefix lock.
async fn drop_installer_letter(
    s: &Services,
    p: &InstalledPrefix,
) -> Result<InstalledPrefix, CoreError> {
    let data = s.root.data.clone();
    let _lock =
        PrefixLock::acquire_blocking(&data, &format!("prefix-{}", p.meta.id), LOCK_WAIT).await?;
    let dir = p.dir.clone();
    tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
        let mut p = layout::load(dir.as_path())?;
        if let DrivePolicy::Scoped { map } = &mut p.meta.drives {
            map.retain(|m| m.letter != INSTALLER_LETTER);
        }
        layout::write_meta(&p)?;
        settle_drives(&p, true)?;
        Ok(p)
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix drive task: {e}")))?
}

/// Deletes the prefix of an install that left nothing (no server may serve it).
pub(crate) async fn delete_installer_prefix(
    s: &Services,
    p: &InstalledPrefix,
) -> Result<(), CoreError> {
    let data = s.root.data.clone();
    let _lock =
        PrefixLock::acquire_blocking(&data, &format!("prefix-{}", p.meta.id), LOCK_WAIT).await?;
    let p = p.clone();
    tokio::task::spawn_blocking(move || wtm_prefix::create::delete(&p, false).map(|_| ()))
        .await
        .map_err(|e| CoreError::internal(format!("prefix delete task: {e}")))?
        .map_err(CoreError::from)
}

// ---- The per-exe AppDefaults floor (research 09 §1 Layer 1; U8, WP-4.7 task 13) -----------------

pub(crate) use wtm_prefix::appdefaults::{ExeKeys, FloorReport, TitleFloor};

/// The renderer DLLs Steam's own executables keep on Wine's builtin (`wtm_runtime::floor`).
fn steam_pins(c: &Catalog) -> Vec<wtm_model::DllName> {
    wtm_runtime::floor::renderer_dlls(c).into_iter().collect()
}

/// The `Direct3D` settings wined3d reads only as `REG_DWORD` from the registry
/// (`get_config_key_dword` in Wine 11's `wined3d_main.c`); every other setting is a string.
const D3D_DWORD_SETTINGS: [&str; 15] = [
    "csmt",
    "MaxVersionGL",
    "VideoPciDeviceID",
    "VideoPciVendorID",
    "MultisampleTextures",
    "SampleCount",
    "strict_shader_math",
    "MaxShaderModelVS",
    "MaxShaderModelHS",
    "MaxShaderModelDS",
    "MaxShaderModelGS",
    "MaxShaderModelPS",
    "MaxShaderModelCS",
    "cb_access_map_w",
    "ffp_hlsl",
];

/// `strtoul(s, NULL, 0)`: an optional sign, `0x`/`0X` hex, a leading `0` octal, else decimal; the
/// longest valid prefix, 0 when there is none (wined3d parses `WINE_D3D_CONFIG` this way).
fn strtoul(s: &str) -> u32 {
    let t = s.trim_start();
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (radix, digits) = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        if h.starts_with(|c: char| c.is_ascii_hexdigit()) {
            (16, h)
        } else {
            (10, "0")
        }
    } else if t.len() > 1 && t.starts_with('0') {
        (8, &t[1..])
    } else {
        (10, t)
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    let v = u64::from_str_radix(&digits[..end], radix)
        .map_or(if end == 0 { 0 } else { u64::from(u32::MAX) }, |v| {
            v.min(u64::from(u32::MAX))
        });
    let v = u32::try_from(v).unwrap_or(u32::MAX);
    if neg { v.wrapping_neg() } else { v }
}

/// One `WINE_D3D_CONFIG` setting as wined3d would read it from `AppDefaults\<exe>\Direct3D`.
fn d3d_setting(name: &str, value: &str) -> wtm_model::RegData {
    if D3D_DWORD_SETTINGS
        .iter()
        .any(|d| d.eq_ignore_ascii_case(name))
    {
        wtm_model::RegData::Dword(strtoul(value))
    } else {
        wtm_model::RegData::Sz(value.to_owned())
    }
}

/// The per-exe keys a title's launch plan gives (the floor's input, for WP-4.6's enumeration,
/// M4 WP-4.7 task 13): each `PrefixLink` DLL as `native,builtin` (the linked DLL lies in the
/// prefix's `system32`/`syswow64`), the plan's `Software\Wine\Mac Driver` values except
/// `RetinaMode` (winemac reads it prefix-wide only), its `Software\Wine\Direct3D` values, and
/// `WINE_D3D_CONFIG`'s settings (wined3d reads the same names from `AppDefaults\<exe>\Direct3D`,
/// the [`D3D_DWORD_SETTINGS`] as `REG_DWORD` only, so those are written as DWORDs). An env setting
/// replaces a registry op of the same name, as wined3d prefers the environment, but only when both
/// have the same type: a typed registry op is never replaced by a value wined3d would ignore.
/// Environment-only renderers (DXMT, D3DMetal, DXVK's builtin repack) give nothing: Play cannot
/// get them (research 09 §1 table).
pub(crate) fn keys_from_plan(plan: &LaunchPlan) -> ExeKeys {
    let mut k = ExeKeys::default();
    for op in &plan.prefix_ops {
        match op {
            wtm_model::PrefixOp::Link(l) => {
                k.dll_overrides
                    .insert(l.name.clone(), wtm_model::OverrideMode::NativeBuiltin);
            }
            wtm_model::PrefixOp::Registry(r) if r.hive == wtm_model::Hive::User => {
                let Some(data) = r.data.clone() else { continue };
                if r.key.eq_ignore_ascii_case("Software\\Wine\\Mac Driver")
                    && !r.value.eq_ignore_ascii_case("RetinaMode")
                {
                    k.mac_driver.insert(r.value.clone(), data);
                } else if r.key.eq_ignore_ascii_case("Software\\Wine\\Direct3D") {
                    k.direct3d.insert(r.value.clone(), data);
                }
            }
            _ => {}
        }
    }
    if let Some(cfg) = plan.env.get("WINE_D3D_CONFIG") {
        for kv in cfg.split([',', ';']) {
            let Some((name, value)) = kv.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let data = d3d_setting(name, value.trim());
            let same_name = k
                .direct3d
                .keys()
                .find(|n| n.eq_ignore_ascii_case(name))
                .cloned();
            match same_name {
                Some(n)
                    if std::mem::discriminant(&k.direct3d[&n]) != std::mem::discriminant(&data) => {
                }
                Some(n) => {
                    k.direct3d.insert(n, data);
                }
                None => {
                    k.direct3d.insert(name.to_owned(), data);
                }
            }
        }
    }
    k
}

/// Sets one installed Steam title's floor (`owner`: its game id; `None` removes it, at uninstall)
/// and brings the Steam prefix's AppDefaults keys to the ledger, with Steam's executables pinned
/// (`wtm_prefix::appdefaults`). Offline while no server runs, else through the host's
/// `reg_import` (`OnlineRegExe`). `Ok(None)` while there is no Steam prefix: the client's first
/// start writes the pins, and WP-4.6 hands its titles over again then ([`app_defaults_replace`]).
pub(crate) async fn app_defaults_set(
    s: &Services,
    owner: &GameId,
    floor: Option<TitleFloor>,
) -> Result<Option<FloorReport>, CoreError> {
    let change = wtm_prefix::appdefaults::Change::Set(owner.as_str().to_owned(), floor);
    app_defaults_update(s, change).await
}

/// [`app_defaults_set`] for a title whose plan failed (WP-4.5 request 7): its exe names are set
/// and it keeps the keys the floor has for it, read and written under the prefix lock; a title
/// the floor has no keys for gets none (Wine's defaults for its names).
pub(crate) async fn app_defaults_set_exes(
    s: &Services,
    owner: &GameId,
    exes: Vec<String>,
) -> Result<Option<FloorReport>, CoreError> {
    let floor = TitleFloor {
        exes,
        keys: ExeKeys::default(),
    };
    let change = wtm_prefix::appdefaults::Change::SetKeepingKeys(owner.as_str().to_owned(), floor);
    app_defaults_update(s, change).await
}

/// Replaces every installed Steam title's floor at once (WP-4.6 after a library scan), as
/// [`app_defaults_set`] does for one. The titles in `keep` (their plan failed; WP-4.5 request 7)
/// keep the keys the floor has for them with `titles`' exes, as [`app_defaults_set_exes`] does.
pub(crate) async fn app_defaults_replace(
    s: &Services,
    titles: std::collections::BTreeMap<GameId, TitleFloor>,
    keep: std::collections::BTreeSet<GameId>,
) -> Result<Option<FloorReport>, CoreError> {
    let set = titles
        .into_iter()
        .map(|(g, t)| (g.as_str().to_owned(), t))
        .collect();
    let keep = keep.into_iter().map(|g| g.as_str().to_owned()).collect();
    app_defaults_update(s, wtm_prefix::appdefaults::Change::Replace { set, keep }).await
}

async fn app_defaults_update(
    s: &Services,
    change: wtm_prefix::appdefaults::Change,
) -> Result<Option<FloorReport>, CoreError> {
    let c = ctx(s)?;
    let found = {
        let data = c.data.clone();
        // `steam_prefix` finds it by role; the planned id only names the family (`steam-local`).
        let planned = PrefixId::steam_local("00000000")?;
        tokio::task::spawn_blocking(move || steam_prefix(&data, &planned))
            .await
            .map_err(|e| CoreError::internal(format!("prefix lookup task: {e}")))??
    };
    let Some(m) = found else {
        return Ok(None);
    };
    let rt = c.bound_runtime(&m, &JobCx::detached()).await?;
    let _lock =
        PrefixLock::acquire_blocking(&c.data, &format!("prefix-{}", m.id), LOCK_WAIT).await?;
    let p = {
        let dir = layout::prefix_dir(&c.data, &m.id);
        tokio::task::spawn_blocking(move || layout::load(&dir))
            .await
            .map_err(|e| CoreError::internal(format!("prefix load task: {e}")))??
    };
    let report = wtm_prefix::appdefaults::update(
        &p,
        &rt,
        change,
        &steam_pins(&c.catalog),
        Some(c.host.as_ref()),
    )
    .await?;
    note_floor(&p.meta.id, &report);
    Ok(Some(report))
}

/// A diagnostic for a floor update that changed something or found collisions.
fn note_floor(id: &PrefixId, r: &FloorReport) {
    if r.written > 0 || r.removed > 0 {
        diag(format_args!(
            "prefix {id}: AppDefaults floor {} written, {} removed{}",
            r.written,
            r.removed,
            if r.online {
                " (through the running server)"
            } else {
                ""
            }
        ));
    }
    for col in &r.collisions {
        diag(format_args!(
            "prefix {id}: {} is shared by {}; it gets no per-exe keys",
            col.exe,
            col.owners.join(", ")
        ));
    }
}

/// The Steam executables' pins (and the ledger's titles) held in `p`, the Steam prefix, when
/// they are not what the ledger last wrote; the caller holds its lock. A failure is a diagnostic:
/// the client starts either way.
async fn hold_steam_floor(c: &Ctx, p: &InstalledPrefix, rt: &InstalledRuntime) {
    let pins = steam_pins(&c.catalog);
    let pfx = p.pfx.as_path().to_path_buf();
    let current = {
        let pins = pins.clone();
        tokio::task::spawn_blocking(move || {
            wtm_prefix::appdefaults::load(&pfx)
                .map(|l| wtm_prefix::appdefaults::plan(&l.titles, &pins).ops == l.applied)
        })
        .await
        .unwrap_or(Ok(false))
    };
    if matches!(current, Ok(true)) {
        return;
    }
    match wtm_prefix::appdefaults::update(
        p,
        rt,
        wtm_prefix::appdefaults::Change::Keep,
        &pins,
        Some(c.host.as_ref()),
    )
    .await
    {
        Ok(r) => note_floor(&p.meta.id, &r),
        Err(e) => diag(format_args!(
            "prefix {}: the AppDefaults floor waits for the next start: {e}",
            p.meta.id
        )),
    }
}

/// The Steam prefix with its role and the build it runs on, when it exists (§8.5, §9.6).
async fn bound_steam_prefix(
    c: &Ctx,
    planned: &PrefixId,
    cx: &JobCx,
) -> Result<Option<(PrefixId, InstalledRuntime)>, CoreError> {
    let found = {
        let (data, planned) = (c.data.clone(), planned.clone());
        tokio::task::spawn_blocking(move || steam_prefix(&data, &planned))
            .await
            .map_err(|e| CoreError::internal(format!("prefix lookup task: {e}")))??
    };
    let Some(m) = found else {
        return Ok(None);
    };
    let rt = c.bound_runtime(&m, cx).await?;
    Ok(Some((m.id, rt)))
}

/// The Steam client host's [`SteamPrefixSource`] for the Steam lane's `runtime`. The prefix with
/// the role `SteamClient` wins over `runtime` (§8.5, §9.6): it keeps its id and runs on the build
/// it is bound to, whatever the catalog's lane names today, and a second one is never made (a
/// second Valve login). If that build can no longer run here, or two prefixes hold the role, the
/// source answers every call with that `Conflict` ([`RefusedSteamPrefix`], as it does any other
/// failure to find the prefix), so `state()` reads `Broken` and a start is refused. With no such
/// prefix (and always with `scratch`) it is `steam-local-<rt8>` (`s-steam-<rt8>` with `scratch`)
/// of `runtime`, created when missing from the runtime's ready template (built first when
/// missing), through the same path as `prefix create`.
pub(crate) async fn steam_prefix_source(
    s: &Services,
    runtime: &ArtifactId,
    scratch: bool,
) -> Result<Arc<dyn wtm_steam::client::prefix::SteamPrefixSource>, CoreError> {
    let c = ctx(s)?;
    let cx = JobCx::detached();
    let pref = c.catalog.steam.steam_prefix.drives;
    let planned = PrefixId::steam_local(&c.spec(runtime)?.artifact.sha8())?;
    let found = if scratch {
        Ok(None)
    } else {
        bound_steam_prefix(&c, &planned, &cx).await
    };
    let source = match found {
        Ok(Some((id, rt))) => {
            let mut source = steam_prefix_for(c, rt, false, pref)?;
            source.req.id = id;
            source
        }
        Ok(None) => {
            let rt = c.runtime(runtime, &cx).await?;
            steam_prefix_for(c, rt, scratch, pref)?
        }
        Err(error) => return Ok(Arc::new(RefusedSteamPrefix { id: planned, error })),
    };
    Ok(Arc::new(source))
}

/// The client host's source while the Steam prefix cannot run here ([`steam_prefix_source`]):
/// every call is the same error, so neither a start nor a provision makes a second prefix.
struct RefusedSteamPrefix {
    /// What today's lane would call it; the error names the real one.
    id: PrefixId,
    error: CoreError,
}

#[async_trait]
impl wtm_steam::client::prefix::SteamPrefixSource for RefusedSteamPrefix {
    fn id(&self) -> PrefixId {
        self.id.clone()
    }

    async fn existing(&self) -> Result<Option<wtm_steam::client::prefix::ClientPrefix>, CoreError> {
        Err(self.error.clone())
    }

    async fn create(
        &self,
        _cx: &JobCx,
    ) -> Result<wtm_steam::client::prefix::ClientPrefix, CoreError> {
        Err(self.error.clone())
    }

    async fn remove(&self, _cx: &JobCx) -> Result<(), CoreError> {
        Err(self.error.clone())
    }
}

/// The Steam prefix on `rt` with the drive policy `pref` (the catalog's `[steam_prefix] drives`),
/// named as a new one on `rt`; [`steam_prefix_source`] puts a found prefix's id in `req`.
fn steam_prefix_for(
    c: Ctx,
    rt: InstalledRuntime,
    scratch: bool,
    pref: wtm_model::DrivePolicyPref,
) -> Result<SteamPrefix, CoreError> {
    let rt8 = rt.spec.artifact.sha8();
    let (id, role) = if scratch {
        (PrefixId::scratch("steam", &rt8)?, PrefixRole::Scratch)
    } else {
        (
            PrefixId::steam_local(&rt8)?,
            PrefixRole::SteamClient { account: None },
        )
    };
    let libraries = steam_library_drives(&c.data)?;
    let drives = wtm_prefix::drives::steam_policy(
        pref,
        &libraries,
        wtm_prefix::drives::runtime_data(&rt).as_ref(),
    );
    let req = CreateRequest {
        id,
        role,
        drives,
        user_dirs: UserDirPolicy::RealDirs,
    };
    Ok(SteamPrefix {
        c,
        rt,
        req,
        libraries,
    })
}

impl SteamPrefix {
    /// Steam's executables pinned to builtin in this prefix (the AppDefaults floor,
    /// [`hold_steam_floor`]) under its lock, waited for briefly: while another job holds it, the
    /// pins wait for the next start or launch.
    async fn hold_floor(&self, p: &InstalledPrefix) {
        let lock = PrefixLock::acquire_blocking(
            &self.c.data,
            &format!("prefix-{}", self.req.id),
            Duration::from_secs(5),
        )
        .await;
        if let Ok(_lock) = lock {
            hold_steam_floor(&self.c, p, &self.rt).await;
        }
    }

    fn dir(&self) -> PathBuf {
        layout::prefix_dir(&self.c.data, &self.req.id)
    }

    fn client(&self, prefix: InstalledPrefix) -> wtm_steam::client::prefix::ClientPrefix {
        wtm_steam::client::prefix::ClientPrefix {
            prefix,
            runtime: self.rt.clone(),
        }
    }

    /// Brings the Steam prefix's drives to the catalog's policy (§9.6, R20), under its lock:
    /// every library letter is mapped (also while the client runs: a new letter is only a link);
    /// the policy itself (`z:` added or removed, `y:`) changes only while no server serves the
    /// prefix, so a running client never loses a drive under it, and then the letters are held
    /// to it (`wtm_prefix::drives::normalise`) even when it did not change. `true` when the
    /// policy changed.
    /// The lock is waited for briefly: while another job holds it (a launch's step 3, a reset),
    /// only the letters are ensured and the policy waits for the next time.
    fn align_drives(&self, p: &mut InstalledPrefix) -> Result<bool, CoreError> {
        let lock = PrefixLock::acquire(
            &self.c.data,
            &format!("prefix-{}", self.req.id),
            Duration::from_secs(5),
        );
        let pfx = p.pfx.as_path().to_path_buf();
        for l in &self.libraries {
            // The library folder exists before the client is told about it (WP-3.1).
            std::fs::create_dir_all(l.target.as_path())
                .map_err(|e| CoreError::internal(format!("{}: {e}", l.target)))?;
        }
        wtm_prefix::drives::ensure_letters(&pfx, &self.libraries)?;
        let Ok(_lock) = lock else {
            diag(format_args!(
                "Steam prefix {}: busy, its drive policy is aligned next time",
                p.meta.id
            ));
            return Ok(false);
        };
        // The marker as it stands under the lock: what the caller read may be older than a launch
        // or a job that recorded `applied` or `overlay` meanwhile, and it is written back below.
        *p = layout::load(p.dir.as_path())?;
        if wtm_prefix::server::server_running(&pfx) {
            return Ok(false);
        }
        // With no server, the letters are held to the policy every time, not only when it
        // changes (contract-changes "M3 sitting: host volume letters"): a Scoped prefix loses
        // what Wine's mountmgr added at the last client start and reserves its free letters;
        // an `Open` one keeps its other letters (the library's sit beside `z:`) and gives up
        // the reservations of a Scoped time.
        let letters = wtm_prefix::drives::Layout::in_use(&self.req.drives, &p.meta.applied.ops)?;
        let n = wtm_prefix::drives::normalise(&pfx, &letters)?;
        let flip = p.meta.drives != self.req.drives;
        if flip || n.found_volumes() {
            scrub_letter_types(p, &letters)?;
        }
        if n.found_volumes() {
            diag(format_args!(
                "Steam prefix {}: drives held to its policy ({})",
                p.meta.id,
                n.summary()
            ));
        }
        if !flip {
            return Ok(false);
        }
        p.meta.drives = self.req.drives.clone();
        layout::write_meta(p)?;
        Ok(true)
    }
}

#[async_trait]
impl wtm_steam::client::prefix::SteamPrefixSource for SteamPrefix {
    fn id(&self) -> PrefixId {
        self.req.id.clone()
    }

    async fn existing(&self) -> Result<Option<wtm_steam::client::prefix::ClientPrefix>, CoreError> {
        let dir = self.dir();
        let found = tokio::task::spawn_blocking(move || match layout::read_meta(&dir)? {
            None => Ok(None),
            Some(_) => layout::load(&dir).map(Some),
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix read task: {e}")))??;
        let Some(mut p) = found else {
            return Ok(None);
        };
        if p.meta.id != self.req.id || p.meta.runtime != self.rt.spec.artifact {
            return Err(CoreError::conflict(format!(
                "{} holds prefix {} on {}, not {} on {}",
                p.dir, p.meta.id, p.meta.runtime.id, self.req.id, self.rt.spec.artifact.id
            )));
        }
        let me = self.clone();
        let p = tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
            if me.align_drives(&mut p)? {
                diag(format_args!(
                    "Steam prefix {}: drives now {:?}",
                    p.meta.id, p.meta.drives
                ));
            }
            Ok(p)
        })
        .await
        .map_err(|e| CoreError::internal(format!("Steam prefix drive task: {e}")))??;
        self.hold_floor(&p).await;
        Ok(Some(self.client(p)))
    }

    async fn create(
        &self,
        cx: &JobCx,
    ) -> Result<wtm_steam::client::prefix::ClientPrefix, CoreError> {
        let built = self.c.ready_template(&self.rt, cx).await?;
        cx.check_cancelled()?;
        let created = self.c.create(&self.rt, &built, self.req.clone()).await?;
        let mut p = created.prefix;
        let me = self.clone();
        let p = tokio::task::spawn_blocking(move || -> Result<InstalledPrefix, CoreError> {
            me.align_drives(&mut p)?;
            Ok(p)
        })
        .await
        .map_err(|e| CoreError::internal(format!("Steam prefix drive task: {e}")))??;
        self.hold_floor(&p).await;
        Ok(self.client(p))
    }

    async fn remove(&self, cx: &JobCx) -> Result<(), CoreError> {
        cx.check_cancelled()?;
        let (data, id, dir) = (self.c.data.clone(), self.req.id.clone(), self.dir());
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            let _lock = PrefixLock::acquire(&data, &format!("prefix-{id}"), LOCK_WAIT)?;
            if layout::read_meta(&dir)?.is_none() {
                // Nothing committed: an interrupted create's leftovers, if any.
                return Ok(wtm_prefix::fsops::remove_tree(&dir)?);
            }
            let p = layout::load(&dir)?;
            wtm_prefix::create::delete(&p, false)?;
            Ok(())
        })
        .await
        .map_err(|e| CoreError::internal(format!("prefix remove task: {e}")))?
    }
}

fn role_view(r: &PrefixRole) -> (PrefixRoleView, Option<GameId>) {
    match r {
        PrefixRole::Game { game } => (PrefixRoleView::Game, Some(game.clone())),
        PrefixRole::SteamClient { .. } => (PrefixRoleView::Steam, None),
        PrefixRole::Template => (PrefixRoleView::Template, None),
        PrefixRole::Export { .. } => (PrefixRoleView::Export, None),
        PrefixRole::Scratch => (PrefixRoleView::Scratch, None),
    }
}

/// Every committed template and prefix under `data` that loads, and the marked directories that
/// do not (one damaged prefix never hides the others).
fn scan_in(data: &Path) -> Result<layout::Scan, CoreError> {
    let mut all = layout::scan(&tmpl::templates_dir(data))?;
    let prefixes = layout::scan(&layout::prefixes_dir(data))?;
    all.prefixes.extend(prefixes.prefixes);
    all.damaged.extend(prefixes.damaged);
    Ok(all)
}

/// Every committed template and prefix under `data` that loads.
fn all_in(data: &Path) -> Result<Vec<InstalledPrefix>, CoreError> {
    Ok(scan_in(data)?.prefixes)
}

fn find_in(data: &Path, t: &PrefixTarget) -> Result<InstalledPrefix, CoreError> {
    let found = match t {
        PrefixTarget::Prefix(id) => all_in(data)?.into_iter().find(|p| &p.meta.id == id),
        PrefixTarget::Game(g) => all_in(data)?
            .into_iter()
            .find(|p| matches!(&p.meta.role, PrefixRole::Game { game } if game == g)),
    };
    if let Some(p) = found {
        return Ok(p);
    }
    // A named prefix whose marker does not load reports why, not "no prefix".
    if let PrefixTarget::Prefix(id) = t {
        for dir in [
            layout::prefix_dir(data, id),
            tmpl::templates_dir(data).join(id.as_str()),
        ] {
            if dir.join(layout::MARKER).is_file() {
                layout::load(&dir)?;
            }
        }
    }
    Err(CoreError::not_found(format!("No prefix {t}")))
}

pub(crate) async fn prefixes_list(s: &Services) -> Result<Vec<PrefixView>, CoreError> {
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || -> Result<Vec<PrefixView>, CoreError> {
        let scan = scan_in(&data)?;
        for (dir, e) in &scan.damaged {
            diag(format_args!("skipped {}: {e}", dir.display()));
        }
        Ok(scan
            .prefixes
            .into_iter()
            .map(|p| {
                let (role, game) = role_view(&p.meta.role);
                PrefixView {
                    id: p.meta.id.clone(),
                    role,
                    game,
                    runtime: p.meta.runtime.id.clone(),
                    template: (role != PrefixRoleView::Template).then(|| p.meta.template.clone()),
                    sync: p.meta.sync,
                    size: Bytes(wtm_prefix::fsops::tree_size(p.dir.as_path())),
                }
            })
            .collect())
    })
    .await
    .map_err(|e| CoreError::internal(format!("prefix list task: {e}")))?
}

/// A job on one prefix (never a template), under its lock. `f` gets the prefix as loaded after the
/// lock is taken, so a change another process made while this one waited is not undone.
fn prefix_job<F>(
    s: &Services,
    kind: JobKind,
    label: String,
    t: PrefixTarget,
    f: F,
) -> Result<JobIdDto, CoreError>
where
    F: Fn(InstalledPrefix) -> Result<PrefixChanged, CoreError> + Send + Sync + 'static,
{
    let data = s.root.data.clone();
    let f = Arc::new(f);
    // What the job would do to a template, which is only ever rebuilt.
    let done_to = match &kind {
        JobKind::SnapshotPrefix(_) => "snapshotted",
        JobKind::RollbackPrefix(..) => "restored",
        JobKind::DeletePrefix { .. } => "deleted",
        _ => "changed",
    };
    let label = crate::services::jobs::titles::label(&data, &kind, label);
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let data = data.clone();
        let t = t.clone();
        let f = f.clone();
        async move {
            cx.check_cancelled()?;
            tokio::task::spawn_blocking(move || {
                let not_template = |p: &InstalledPrefix| {
                    if p.meta.role == PrefixRole::Template {
                        return Err(CoreError::invalid_input(format!(
                            "{} is a template, which is rebuilt rather than {done_to}",
                            p.meta.id
                        ))
                        .with_detail(format!(
                            "rebuild it with `jmac template build {} --rebuild`",
                            p.meta.runtime.id
                        )));
                    }
                    Ok(())
                };
                let first = find_in(&data, &t)?;
                not_template(&first)?;
                let id = first.meta.id;
                let _lock = PrefixLock::acquire(&data, &format!("prefix-{id}"), LOCK_WAIT)?;
                // Loaded again under the lock: the job acts on the prefix as it is now.
                let p = find_in(&data, &t)?;
                if p.meta.id != id {
                    return Err(CoreError::conflict(format!(
                        "{t} became {} while this job waited for {id}'s lock",
                        p.meta.id
                    )));
                }
                not_template(&p)?;
                f(p).map(JobResult::PrefixChanged)
            })
            .await
            .map_err(|e| CoreError::internal(format!("prefix job: {e}")))?
        }
    });
    Ok(JobIdDto { job })
}

/// The game whose prefix `id` is, from its marker (a job's title); `None` for any other prefix.
pub(crate) fn game_of_prefix(data: &Path, id: &PrefixId) -> Option<GameId> {
    match layout::read_meta(&layout::prefix_dir(data, id))
        .ok()
        .flatten()?
        .role
    {
        PrefixRole::Game { game } => Some(game),
        _ => None,
    }
}

fn target_id(s: &Services, t: &PrefixTarget) -> Result<PrefixId, CoreError> {
    Ok(find_in(&s.root.data, t)?.meta.id)
}

pub(crate) async fn prefix_snapshot(s: &Services, t: PrefixTarget) -> Result<JobIdDto, CoreError> {
    let id = target_id(s, &t)?;
    prefix_job(
        s,
        JobKind::SnapshotPrefix(id.clone()),
        format!("Snapshotting {id}"),
        t,
        |p| {
            let snap = snapshot::take(&p, None, wtm_prefix::hive::now_secs())?;
            Ok(PrefixChanged {
                prefix: p.meta.id.clone(),
                action: PrefixAction::Snapshot,
                snapshot: Some(snap),
                kept_saves: false,
            })
        },
    )
}

pub(crate) async fn snapshots_list(
    s: &Services,
    t: PrefixTarget,
) -> Result<Vec<SnapshotView>, CoreError> {
    let p = find_in(&s.root.data, &t)?;
    Ok(snapshot::list(&p)?
        .into_iter()
        .map(|i| SnapshotView {
            id: i.id,
            created: utc_stamp(i.created.saturating_mul(1000), true),
            size: Bytes(i.size),
            last_good: i.last_good,
        })
        .collect())
}

pub(crate) async fn prefix_rollback(
    s: &Services,
    t: PrefixTarget,
    snap: String,
) -> Result<JobIdDto, CoreError> {
    let id = target_id(s, &t)?;
    prefix_job(
        s,
        JobKind::RollbackPrefix(id.clone(), snap.clone()),
        format!("Rolling {id} back to {snap}"),
        t,
        move |p| {
            snapshot::rollback(&p, &snap, wtm_prefix::hive::now_secs())?;
            Ok(PrefixChanged {
                prefix: p.meta.id.clone(),
                action: PrefixAction::Rollback,
                snapshot: Some(snap.clone()),
                kept_saves: false,
            })
        },
    )
}

/// The recipe's declared save paths of `game` (§9.5: "plus the recipe's declared save paths",
/// in `wtm_prefix::saves::resolve`'s spelling). No recipe key declares them yet: the schema and
/// `EffectiveConfig` gain one through Compat and Core (contract-changes "WP-3.3" item 4), and this
/// reads it then. Until that lands, a reset and `MigrateSaves` keep `drive_c/users/<user>`, which
/// is where Windows games save by convention.
fn declared_saves(_game: Option<&GameId>) -> Vec<String> {
    Vec::new()
}

fn game_of(p: &InstalledPrefix) -> Option<&GameId> {
    match &p.meta.role {
        PrefixRole::Game { game } => Some(game),
        _ => None,
    }
}

/// How long `MigrateSaves` waits for the old prefix's server to linger out before it gives up
/// for this time: `Linger::WARM` (a warmed-up session's server stays 30 s, `Linger::GAME` 3 s)
/// and the 5 s a drain allows beyond a linger (§7.5).
const SERVER_DOWN_WAIT: Duration = Duration::from_secs(Linger::WARM.0 as u64 + 5);

/// Waits until no wineserver serves `pfx` (at most `wait`); `false` if one still does.
async fn server_down(pfx: &Path, wait: Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        if !wtm_prefix::server::server_running(pfx) {
            return true;
        }
        if started.elapsed() >= wait {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// "Reset prefix (keep saves)" (`keep_saves`) or the full reset (§9.5; `wtm_prefix::reset`):
/// under the prefix lock and the template's, with no session and no server in the prefix. The
/// prefix keeps its id, runtime and policies; the state before the reset becomes a snapshot
/// (`PrefixChanged.snapshot`), so `prefix rollback <id> <snapshot>` undoes it. The template is
/// the ready one of the prefix's runtime (built first when missing). The Steam prefix is
/// refused (`steam client repair|rebuild`), and so is a prefix bound to a runtime build that is
/// not the one installed (migrate it first).
pub(crate) async fn prefix_reset(
    s: &Services,
    t: PrefixTarget,
    keep_saves: bool,
) -> Result<JobIdDto, CoreError> {
    // The template may need building (Wine), so without a `PrefixProcesses` (the M0 core) this
    // is `not_implemented`, as `template build` and `prefix create` are.
    let c = ctx(s)?;
    let id = target_id(s, &t)?;
    let kind = if keep_saves {
        wtm_model::ResetKind::KeepSaves
    } else {
        wtm_model::ResetKind::Full
    };
    let journal_s = (s.root.data.clone(), super::sessions::journal(s));
    let label = if keep_saves {
        format!("Resetting {id} (keeping saves)")
    } else {
        format!("Resetting {id}")
    };
    let kind = JobKind::ResetPrefix(id.clone(), kind);
    let label = crate::services::jobs::titles::label(&s.root.data, &kind, label);
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let c = c.clone();
        let t = t.clone();
        let id = id.clone();
        let (data, journal) = journal_s.clone();
        async move {
            let first = {
                let (data, t) = (data.clone(), t.clone());
                tokio::task::spawn_blocking(move || find_in(&data, &t))
                    .await
                    .map_err(|e| CoreError::internal(format!("prefix find task: {e}")))??
            };
            let rt = c.runtime(&first.meta.runtime.id, &cx).await?;
            if rt.spec.artifact != first.meta.runtime {
                return Err(CoreError::conflict(format!(
                    "prefix {id} is bound to {} ({}), but {} is installed; a reset keeps the \
                         runtime, so migrate the prefix first",
                    first.meta.runtime.id,
                    first.meta.runtime.sha8(),
                    rt.spec.artifact.sha8()
                )));
            }
            let built = c.ready_template(&rt, &cx).await?;
            cx.check_cancelled()?;
            cx.progress.step(1, 1, "reset");
            let (user, home) = owner_names()?;
            let template = built.prefix.clone();
            tokio::task::spawn_blocking(move || -> Result<JobResult, CoreError> {
                let _lock = PrefixLock::acquire(&data, &format!("prefix-{id}"), LOCK_WAIT)?;
                let _tlock = PrefixLock::acquire(
                    &data,
                    &format!("template-{}", template.meta.template),
                    LOCK_WAIT,
                )?;
                let p = find_in(&data, &t)?;
                if p.meta.id != id {
                    return Err(CoreError::conflict(format!(
                        "{t} became {} while this job waited for {id}'s lock",
                        p.meta.id
                    )));
                }
                let live = journal
                    .list()
                    .unwrap_or_default()
                    .into_iter()
                    .any(|r| r.is_live() && r.prefix == id);
                if live {
                    return Err(CoreError::busy(format!(
                        "{id} is running a program; stop it before resetting the prefix"
                    )));
                }
                let declared = declared_saves(game_of(&p));
                let r = wtm_prefix::reset::reset(
                    &p,
                    &wtm_prefix::reset::ResetRequest {
                        template: &template,
                        runtime: &rt,
                        owner: Owner {
                            user: &user,
                            home: &home,
                        },
                        keep_saves,
                        declared: &declared,
                        now: wtm_prefix::hive::now_secs(),
                    },
                )?;
                if let Some(c) = &r.copied {
                    diag(format_args!(
                        "prefix {id} reset: kept {} files ({} bytes); undo with `jmac \
                             prefix rollback {id} {}`",
                        c.files, c.bytes, r.undo
                    ));
                }
                Ok(JobResult::PrefixChanged(PrefixChanged {
                    prefix: id.clone(),
                    action: PrefixAction::Reset,
                    snapshot: Some(r.undo),
                    kept_saves: keep_saves,
                }))
            })
            .await
            .map_err(|e| CoreError::internal(format!("prefix reset task: {e}")))?
        }
    });
    Ok(JobIdDto { job })
}

/// `MigrateSaves { from, to }` (§7.6, §9.5): the save set of `from` (a game prefix whose routing
/// changed, `library::reroute_to_steam`) copied into `to` (the Steam prefix), newer files only
/// (`wtm_prefix::saves::migrate`). Run it after the session in `from` ended and before the next
/// launch in `to`; `to` may be served (the Steam client). `from` is kept as it is (§7.6: the old
/// prefix stays). Both prefix locks are held, in id order. The composer starts it past the gate
/// of a rerouted title's first launch (`sessions::steam::move_rerouted_saves`).
pub(crate) async fn migrate_saves(
    s: &Services,
    from: PrefixId,
    to: PrefixId,
) -> Result<JobIdDto, CoreError> {
    if from == to {
        return Err(CoreError::invalid_input(format!(
            "saves of {from} cannot move into itself"
        )));
    }
    let data = s.root.data.clone();
    let (src, dst) = (
        find_in(&data, &PrefixTarget::Prefix(from.clone()))?,
        find_in(&data, &PrefixTarget::Prefix(to.clone()))?,
    );
    for p in [&src, &dst] {
        if p.meta.role == PrefixRole::Template {
            return Err(CoreError::invalid_input(format!(
                "{} is a template",
                p.meta.id
            )));
        }
    }
    let kind = JobKind::MigrateSaves {
        from: from.clone(),
        to: to.clone(),
    };
    let label = crate::services::jobs::titles::label(
        &s.root.data,
        &kind,
        format!("Moving saves from {from} to {to}"),
    );
    let job = s.jobs.start(&kind, label, move |cx: JobCx| {
        let (data, from, to) = (data.clone(), from.clone(), to.clone());
        let src_pfx = src.pfx.clone();
        async move {
            if !server_down(src_pfx.as_path(), SERVER_DOWN_WAIT).await {
                return Err(CoreError::busy(format!(
                    "{from} is still running; its saves move once it stops"
                )));
            }
            cx.check_cancelled()?;
            let (user, _) = owner_names()?;
            tokio::task::spawn_blocking(move || -> Result<JobResult, CoreError> {
                let (a, b) = if from < to {
                    (&from, &to)
                } else {
                    (&to, &from)
                };
                let _la = PrefixLock::acquire(&data, &format!("prefix-{a}"), LOCK_WAIT)?;
                let _lb = PrefixLock::acquire(&data, &format!("prefix-{b}"), LOCK_WAIT)?;
                let src = find_in(&data, &PrefixTarget::Prefix(from.clone()))?;
                let dst = find_in(&data, &PrefixTarget::Prefix(to.clone()))?;
                let declared = declared_saves(game_of(&src));
                let c = wtm_prefix::saves::migrate(&src, &dst, &user, &declared)?;
                diag(format_args!(
                    "saves of {from} moved to {to}: {} files ({} bytes), {} newer kept",
                    c.files, c.bytes, c.kept_newer
                ));
                Ok(JobResult::PrefixChanged(PrefixChanged {
                    prefix: to.clone(),
                    action: PrefixAction::MigrateSaves,
                    snapshot: None,
                    kept_saves: true,
                }))
            })
            .await
            .map_err(|e| CoreError::internal(format!("migrate saves task: {e}")))?
        }
    });
    Ok(JobIdDto { job })
}

/// Whether a session counts as successful for `last-good` (§10.5 "Success"): a window and 120 s
/// alive, or, after 30 s, a normal user stop or the game's own exit 0 (quitting from its menu),
/// window or not (the rule `wtm_plan::learn::SuccessRule` applies to learned wins). A crash, a
/// hang, no window, a DRM or launcher outcome and an orphaned session never do: unlike a learned
/// win, a crash after the window is not kept as a good prefix state.
pub(crate) fn good_session(
    outcome: &wtm_model::Outcome,
    had_window: bool,
    alive: Duration,
) -> bool {
    use wtm_model::Outcome;
    match outcome {
        Outcome::StoppedByUser | Outcome::CleanExit { code: 0 }
            if alive >= Duration::from_secs(30) =>
        {
            true
        }
        Outcome::CleanExit { .. } | Outcome::LauncherHandoff => {
            had_window && alive >= Duration::from_secs(120)
        }
        _ => false,
    }
}

/// What [`note_last_session`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LastGoodNote {
    /// `last-good` taken now.
    Taken,
    /// The prefix's `last-good` is younger than a week.
    Fresh,
    /// Not a game prefix, or its newest session is not a successful one that ended.
    NotNeeded,
    /// A server still serves the prefix, or it is damaged: tried again at the next launch.
    Skipped(String),
}

/// `last-good` after a successful session (§9.5, §10.5): the first launch step that finds the
/// prefix's newest session ended well, with no server left, clones the prefix into `last-good`
/// when it has none or a week-old one (`wtm_prefix::snapshot::refresh_last_good`). Called with
/// the prefix lock held, before the launch changes anything. The moment the session ends is
/// not used: the server outlives the outcome by its linger (3 s, 30 s after a warm), and by
/// then `wintomac run` has returned and its process is gone, while the journal and the
/// prefix are both still there at the next launch. The shared Steam prefix and scratch prefixes
/// are never snapshotted this way. Never an error for the launch: a miss is `Skipped` and a
/// diagnostic, and a `last-good` that is still fresh costs one small read, no journal.
fn note_last_session(data: &Path, p: &InstalledPrefix, now: u64) -> LastGoodNote {
    if !matches!(p.meta.role, PrefixRole::Game { .. }) {
        return LastGoodNote::NotNeeded;
    }
    if snapshot::last_good_taken(p)
        .is_some_and(|t| now.saturating_sub(t) < snapshot::LAST_GOOD_REFRESH)
    {
        return LastGoodNote::Fresh;
    }
    let journal = wtm_supervisor::journal::FileJournal::at_data_root(data);
    let newest = journal
        .list()
        .unwrap_or_default()
        .into_iter()
        .rev()
        .find(|r| r.prefix == p.meta.id);
    let Some(rec) = newest.filter(|r| !r.is_live()) else {
        return LastGoodNote::NotNeeded;
    };
    let Some(o) = rec
        .outcome
        .clone()
        .or_else(|| wtm_supervisor::journal::read_outcome(&rec.outcome_path()))
    else {
        return LastGoodNote::NotNeeded;
    };
    let alive = o
        .elapsed_ms
        .as_duration()
        .saturating_sub(o.spawn_ms.as_duration());
    if !good_session(&o.outcome, rec.first_window_at_us.is_some(), alive) {
        return LastGoodNote::NotNeeded;
    }
    if wtm_prefix::server::server_running(p.pfx.as_path()) {
        return LastGoodNote::Skipped("server still up".into());
    }
    match snapshot::refresh_last_good(p, now) {
        Ok(snapshot::LastGood::Taken) => {
            diag(format_args!("prefix {}: last-good taken", p.meta.id));
            LastGoodNote::Taken
        }
        Ok(snapshot::LastGood::Fresh { .. }) => LastGoodNote::Fresh,
        Err(e) => {
            diag(format_args!("prefix {}: last-good skipped: {e}", p.meta.id));
            LastGoodNote::Skipped(e.to_string())
        }
    }
}

pub(crate) async fn prefix_delete(
    s: &Services,
    t: PrefixTarget,
    keep_saves: bool,
) -> Result<JobIdDto, CoreError> {
    let id = target_id(s, &t)?;
    prefix_job(
        s,
        JobKind::DeletePrefix {
            prefix: id.clone(),
            keep_saves,
        },
        format!("Deleting {id}"),
        t,
        move |p| {
            let kept = wtm_prefix::create::delete(&p, keep_saves)?;
            Ok(PrefixChanged {
                prefix: p.meta.id.clone(),
                action: PrefixAction::Delete,
                snapshot: None,
                kept_saves: kept.is_some(),
            })
        },
    )
}

#[cfg(test)]
mod tests;
