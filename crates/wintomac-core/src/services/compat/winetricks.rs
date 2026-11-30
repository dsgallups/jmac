//! The winetricks stage (ARCHITECTURE §14 "winetricks", §12.2 step 6; M4 contracts A11, C7, C8,
//! the Wave 0 review's item 9): the one place allowlisted verbs run.
//!
//! For the verbs it is asked to run, [`stage`]:
//! 1. keeps only `catalog/winetricks.toml`'s verbs that are `macos_tested`: an allowlisted verb
//!    that never ran on macOS is skipped and logged, never run on a user's prefix (only
//!    `vcrun2010` is tested, by kickoff Q5; `recipe lint` already keeps such verbs out of recipes
//!    that apply and out of `redists.toml`). When the product supervisor was wired without the
//!    `wtm-dyld-exec` wrapper (`wiring::WinetricksUnwired::NoWrapper`: a binary with none
//!    beside it; the `.app` carries one), the verbs stay pending right here, logged with that
//!    cause: nothing is fetched, snapshotted or started;
//! 2. installs the pinned winetricks script (`components.toml` `component/winetricks-…`) through
//!    `wtm-fetch` when it is missing, and fetches each verb's pinned payloads into the store,
//!    cloning each into winetricks' cache, `$DATA/cache/winetricks/<verb>/<file>`, which is the
//!    `W_CACHE` the supervisor's arm checks (C8), so winetricks downloads nothing. The supervisor
//!    asks for the script at each run (`wiring::winetricks_provider`, C7; contract-changes "M4:
//!    WP-4.3" §7 Core 4), so a script installed here, or by another process after this core was
//!    built, runs in this same call;
//! 3. makes sure no wineserver serves the prefix, which the snapshot needs ([`server_down`]): an
//!    idle server lingering after a redistributable's check or a session is waited out, or
//!    stopped in a game prefix; a prefix in use (a live session, or the Steam prefix whose client
//!    runs) leaves the verbs pending, so the caller's launch or stage goes on without them and
//!    the next one runs them;
//! 4. snapshots the prefix (`wtm_prefix::snapshot::take`);
//! 5. runs `WineTool::Winetricks` through the prefix's host with [`DEADLINE`]. A host that refuses
//!    the run before it starts anything, the prefix's server included (`Unsupported`: a verb off
//!    its allowlist, or a winetricks provider that yields none, as an injected host's may; the
//!    product's no-wrapper case is pending at step 1), leaves the verbs pending with nothing to
//!    roll back; the snapshot just taken stays, an ordinary one under retention;
//! 6. re-checks the prefix (its hives and `drive_c` are still there). A failed, timed-out or
//!    damaging run stops the prefix's processes and rolls it back to the snapshot, then fails
//!    with the run's error (and, when the rollback could not happen, the snapshot to restore).
//!
//! The verbs that ran are returned (none when they stay pending); the caller adds them to
//! `AppliedState.winetricks` under the prefix lock it holds.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
use wtm_model::catalog::{ArtifactEntry, Catalog};
use wtm_model::{
    CoreError, ErrorKind, InstalledPrefix, JobCx, Linger, PrefixHandle, PrefixProcesses,
    PrefixRole, ProgressSink, StopMode, StopTarget, WineTool,
};

use crate::wiring::WinetricksUnwired;

/// The deadline of one run: the verbs' installers (their payloads are already in the cache).
pub(crate) const DEADLINE: Duration = Duration::from_secs(900);

/// How long an idle server may linger before the stage stops it: `Linger::GAME` (a tool's or a
/// redistributable check's server) and a margin.
const LINGER_WAIT: Duration = Duration::from_secs(Linger::GAME.0 as u64 + 2);

/// How long a stopped server may take to go.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// Splits `verbs` into those that may run (listed and macOS-tested) and the rest.
pub(crate) fn runnable(c: &Catalog, verbs: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
    verbs.iter().cloned().partition(|v| {
        wtm_compat::winetricks::allowed(v) && c.winetricks.verb(v).is_some_and(|w| w.macos_tested)
    })
}

/// `W_CACHE` of a data root (`wiring::winetricks_tool`'s `cache`).
pub(crate) fn cache_dir(data: &Path) -> PathBuf {
    wtm_store::Paths::custom(data).cache().join("winetricks")
}

/// The pinned winetricks script: the component `wiring::winetricks_tool` wires (an id
/// `component/winetricks-…` with an `entry`).
pub(crate) fn script_component(c: &Catalog) -> Option<&ArtifactEntry> {
    c.components
        .components
        .iter()
        .find(|a| a.id.name().starts_with("winetricks") && a.entry.is_some())
}

/// Installs (or finds) artifact `id` in the store.
async fn install(
    installer: &Installer,
    c: &Catalog,
    id: &wtm_model::ArtifactId,
    cx: &JobCx,
) -> Result<(InstallSpec, wtm_fetch::install::InstallOutcome), CoreError> {
    let spec = InstallSpec::from_catalog(c, id)
        .ok_or_else(|| CoreError::not_found(format!("winetricks: {id} is not in the catalog")))?;
    // The downloads' steps are not the caller's job's steps.
    let quiet = JobCx::new(cx.cancel.clone(), ProgressSink::null(), cx.events.clone());
    let out = installer
        .install(InstallRequest::new(&spec), &quiet)
        .await?;
    Ok((spec, out))
}

/// Fetches (or finds) every payload `verb` pins and clones it to `<cache>/<verb>/<file>`.
pub(crate) async fn prefetch(
    installer: &Installer,
    c: &Catalog,
    verb: &str,
    cache: &Path,
    cx: &JobCx,
) -> Result<(), CoreError> {
    let v = c
        .winetricks
        .verb(verb)
        .ok_or_else(|| CoreError::invalid_input(format!("winetricks: `{verb}` is not listed")))?;
    for id in &v.payloads {
        let (spec, out) = install(installer, c, id, cx).await?;
        let name = spec.file_name();
        let src = out.installed.dir.join(&name);
        let dst = cache.join(verb).join(&name);
        // The store verified the artifact; the supervisor's arm checks the copy's sha256 again
        // before the script starts (C8).
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            wtm_fetch::install::clone_file(&src, &dst).map_err(|e| {
                CoreError::internal(format!(
                    "cannot place {} in winetricks' cache: {e}",
                    dst.display()
                ))
            })
        })
        .await
        .map_err(|e| CoreError::internal(format!("winetricks cache task: {e}")))??;
    }
    Ok(())
}

/// Whether the prefix still looks like one after a run.
fn intact(p: &InstalledPrefix) -> bool {
    let pfx = p.pfx.as_path();
    pfx.join("system.reg").is_file() && pfx.join("drive_c").is_dir()
}

/// Waits until no wineserver serves `pfx` (at most `wait`); `false` if one still does.
async fn wait_down(pfx: &Path, wait: Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        if !wtm_prefix::server::server_running(pfx) {
            return true;
        }
        if started.elapsed() >= wait {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Whether a session the journal shows live runs in `prefix` (any process's).
async fn session_live(data: &Path, prefix: &wtm_model::PrefixId) -> bool {
    use wtm_supervisor::SessionJournal as _;
    let (journal, prefix) = (
        wtm_supervisor::journal::FileJournal::at_data_root(data),
        prefix.clone(),
    );
    tokio::task::spawn_blocking(move || {
        journal
            .list()
            .unwrap_or_default()
            .iter()
            .any(|r| r.is_live() && r.prefix == prefix)
    })
    .await
    .unwrap_or(true)
}

/// Makes sure no wineserver serves `prefix` before the snapshot (`snapshot::take` refuses a served
/// prefix). `Ok(None)` once none does; `Ok(Some(why))` when the prefix is in use and the verbs
/// should stay pending: a live session's server (another game, or the Steam client in its
/// prefix, which may be another process's) is never stopped for a verb. An idle server is waited
/// out for its linger ([`LINGER_WAIT`]: the dependencies stage's redistributable checks start one,
/// and a session that just ended leaves one), then stopped in a game prefix.
pub(crate) async fn server_down(
    data: &Path,
    exec: &dyn PrefixProcesses,
    prefix: &InstalledPrefix,
) -> Result<Option<String>, CoreError> {
    let pfx = prefix.pfx.as_path();
    if !wtm_prefix::server::server_running(pfx) {
        return Ok(None);
    }
    if session_live(data, &prefix.meta.id).await {
        return Ok(Some("a session runs in the prefix".into()));
    }
    if wait_down(pfx, LINGER_WAIT).await {
        return Ok(None);
    }
    if matches!(prefix.meta.role, PrefixRole::SteamClient { .. }) {
        return Ok(Some(
            "the Steam prefix's server is up (the Steam client runs)".into(),
        ));
    }
    if let Err(e) = exec
        .stop(&prefix.meta.id, StopTarget::All, StopMode::Kill)
        .await
    {
        return Ok(Some(format!("its idle server did not stop: {e}")));
    }
    if wait_down(pfx, STOP_WAIT).await {
        Ok(None)
    } else {
        Ok(Some("its idle server did not stop".into()))
    }
}

/// Runs the runnable part of `verbs` in `prefix` (see the module docs) and returns the verbs that
/// ran. `data` is the data root (the store, the cache and the session journal); `unwired` is why
/// the product supervisor `exec` has no winetricks (`Seams::winetricks_unwired`; `None` when it
/// has, and for an injected host).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stage(
    data: &Path,
    c: &Catalog,
    store: impl FnOnce() -> Result<Arc<wtm_store::Store>, CoreError> + Send + 'static,
    exec: &dyn PrefixProcesses,
    unwired: Option<&WinetricksUnwired>,
    prefix: &InstalledPrefix,
    handle: &PrefixHandle,
    verbs: &BTreeSet<String>,
    cx: &JobCx,
) -> Result<BTreeSet<String>, CoreError> {
    let (run, skipped) = runnable(c, verbs);
    for v in &skipped {
        tracing::warn!(
            verb = %v,
            prefix = %prefix.meta.id,
            "winetricks: not run (not on the allowlist, or not tested on macOS yet)"
        );
    }
    if run.is_empty() {
        return Ok(BTreeSet::new());
    }
    let pending = |why: &str| {
        tracing::warn!(
            verbs = %run.join(" "),
            prefix = %prefix.meta.id,
            "winetricks: left for the next launch: {why}"
        );
        Ok(BTreeSet::new())
    };
    // No verb can run in this process: no download a launch would wait on, no snapshot, no server.
    if let Some(u) = unwired {
        return pending(&u.why());
    }
    let script = script_component(c)
        .ok_or_else(|| CoreError::not_found("winetricks: the catalog pins no winetricks script"))?;
    let store = tokio::task::spawn_blocking(store)
        .await
        .map_err(|e| CoreError::internal(format!("store task: {e}")))??;
    let installer = Installer::new(store, Fetcher::new(FetchOptions::default())?);
    cx.check_cancelled()?;
    install(&installer, c, &script.id, cx).await?;
    let cache = cache_dir(data);
    for v in &run {
        cx.check_cancelled()?;
        prefetch(&installer, c, v, &cache, cx).await?;
    }
    cx.check_cancelled()?;
    if let Some(why) = server_down(data, exec, prefix).await? {
        return pending(&why);
    }
    let p = prefix.clone();
    let snapshot = tokio::task::spawn_blocking(move || {
        wtm_prefix::snapshot::take(&p, None, wtm_prefix::hive::now_secs())
    })
    .await
    .map_err(|e| CoreError::internal(format!("snapshot task: {e}")))??;
    let out = match exec
        .run_tool(handle, WineTool::Winetricks(run.clone()), DEADLINE)
        .await
    {
        // The host refuses before it starts anything, its server included (a verb off its
        // allowlist, or a provider that yields no winetricks, as an injected host's may; the
        // product's no-wrapper case is pending above): nothing ran, so nothing is rolled back,
        // and the snapshot just taken is an ordinary one.
        Err(e) if e.kind == ErrorKind::Unsupported => return pending(&e.message),
        out => out,
    };
    let why = match &out {
        Ok(o) if o.code == 0 && !o.timed_out && intact(prefix) => {
            return Ok(run.into_iter().collect());
        }
        Ok(o) if o.timed_out => format!("winetricks {} timed out", run.join(" ")),
        Ok(o) if o.code != 0 => format!("winetricks {} exited {}", run.join(" "), o.code),
        Ok(_) => format!("winetricks {} damaged the prefix", run.join(" ")),
        Err(e) => format!("winetricks {}: {}", run.join(" "), e.message),
    };
    let rolled = roll_back(exec, prefix, &snapshot).await;
    let mut e = match out {
        Err(e) => e,
        Ok(_) => CoreError::internal(why.clone()),
    };
    e.message = match rolled {
        Ok(()) => format!("{why}; the prefix was rolled back to its snapshot"),
        Err(not) => {
            let cli = format!(
                "`jmac prefix rollback {} {snapshot}` restores it",
                prefix.meta.id
            );
            e.detail = Some(match e.detail.take() {
                Some(d) => format!("{d}; {cli}"),
                None => cli,
            });
            format!(
                "{why}; the prefix was not rolled back ({not}): restore it from the restore \
                 points in the game's settings"
            )
        }
    };
    Err(e)
}

/// Back to `snapshot` after a failed run: the prefix's processes are stopped and its server must
/// be gone for the swap. `Err` says why the rollback did not happen (the snapshot stays).
async fn roll_back(
    exec: &dyn PrefixProcesses,
    prefix: &InstalledPrefix,
    snapshot: &str,
) -> Result<(), String> {
    let stopped = exec
        .stop(&prefix.meta.id, StopTarget::All, StopMode::Kill)
        .await;
    if !wait_down(prefix.pfx.as_path(), STOP_WAIT).await {
        return Err(match stopped {
            Err(e) => format!("its processes did not stop: {}", e.message),
            Ok(()) => "its server is still up".into(),
        });
    }
    let (p, id) = (prefix.clone(), snapshot.to_owned());
    match tokio::task::spawn_blocking(move || {
        wtm_prefix::snapshot::rollback(&p, &id, wtm_prefix::hive::now_secs())
    })
    .await
    {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(format!("rollback task: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;
    use wtm_model::{
        InstalledRuntime, Linger, PrefixId, PrefixOp, ProcessSpec, SessionIo, StartedProcess,
        SyncMode, ToolOutput, WineExec,
    };
    use wtm_testkit::Script;
    use wtm_testkit::fakes::FakePrefixProcesses;
    use wtm_testkit::fixtures;

    /// A process holding `pfx`'s wineserver lock (what `server_running` reads), until dropped.
    struct ServerLock {
        child: std::process::Child,
        dir: PathBuf,
    }

    impl ServerLock {
        fn hold(pfx: &Path) -> ServerLock {
            let dir = wtm_prefix::server::server_dir(pfx).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            let lock = dir.join("lock");
            std::fs::write(&lock, b"").unwrap();
            let mut child = std::process::Command::new("/usr/bin/perl")
                .arg("-e")
                .arg(
                    r#"use Fcntl; open(my $f, "+<", $ARGV[0]) or die; my $l = pack("qqiss", 0, 1, 0, F_WRLCK, SEEK_SET); fcntl($f, F_SETLK, $l) or die "lock: $!"; $| = 1; print "locked\n"; sleep 60;"#,
                )
                .arg(&lock)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut buf = [0u8; 7];
            use std::io::Read as _;
            child.stdout.as_mut().unwrap().read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"locked\n");
            assert!(wtm_prefix::server::server_running(pfx));
            ServerLock { child, dir }
        }
    }

    impl Drop for ServerLock {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// What the fake host's "server" does.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Server {
        /// No server (the fake starts none).
        None,
        /// `stop` ends the server the test holds (`wineserver -k`).
        StopEnds,
        /// The run starts a server that nothing stops.
        RunStartsStuck,
    }

    /// The fake host, plus a file the "verb" leaves in the prefix while it runs, plus a server.
    struct Dirtying {
        inner: FakePrefixProcesses,
        leaves: PathBuf,
        pfx: PathBuf,
        server: Server,
        held: Mutex<Option<ServerLock>>,
        /// The host refuses winetricks before it starts anything, its server included, as the
        /// supervisor does for a verb off its allowlist or when its provider yields none:
        /// `run_tool` answers `Unsupported`. The file is still left, so a rollback shows.
        no_tool: bool,
    }

    impl Dirtying {
        fn hold_server(&self) {
            *self.held.lock().unwrap() = Some(ServerLock::hold(&self.pfx));
        }
    }

    #[async_trait]
    impl WineExec for Dirtying {
        async fn run_tool(
            &self,
            p: &PrefixHandle,
            t: WineTool,
            d: Duration,
        ) -> Result<ToolOutput, CoreError> {
            std::fs::write(&self.leaves, "installed").unwrap();
            if self.no_tool && matches!(t, WineTool::Winetricks(_)) {
                return Err(CoreError::unsupported(
                    "winetricks: no pinned winetricks script installed, or no wtm-dyld-exec \
                     wrapper",
                ));
            }
            if self.server == Server::RunStartsStuck {
                self.hold_server();
            }
            self.inner.run_tool(p, t, d).await
        }
    }

    #[async_trait]
    impl PrefixProcesses for Dirtying {
        async fn attach(
            &self,
            prefix: &InstalledPrefix,
            runtime: &InstalledRuntime,
        ) -> Result<PrefixHandle, CoreError> {
            self.inner.attach(prefix, runtime).await
        }
        async fn ensure_server(&self, p: &PrefixId, l: Linger) -> Result<PrefixHandle, CoreError> {
            self.inner.ensure_server(p, l).await
        }
        async fn spawn(&self, s: ProcessSpec, io: &SessionIo) -> Result<StartedProcess, CoreError> {
            self.inner.spawn(s, io).await
        }
        async fn reg_import(&self, p: &PrefixId, ops: &[PrefixOp]) -> Result<(), CoreError> {
            self.inner.reg_import(p, ops).await
        }
        async fn stop(&self, p: &PrefixId, t: StopTarget, m: StopMode) -> Result<(), CoreError> {
            if self.server == Server::StopEnds {
                self.held.lock().unwrap().take();
            }
            self.inner.stop(p, t, m).await
        }
    }

    struct Env {
        _tmp: tempfile::TempDir,
        data: PathBuf,
        host: Dirtying,
        prefix: InstalledPrefix,
        handle: PrefixHandle,
        catalog: Catalog,
        /// What the wiring kept for the stage (`Seams::winetricks_unwired`).
        unwired: Option<WinetricksUnwired>,
    }

    /// Points artifact `id` of `catalog` at local test bytes, already kept in the store's
    /// `downloads/` (so nothing is fetched).
    fn local_bytes(catalog: &mut Catalog, root: &Path, data: &Path, id: &wtm_model::ArtifactId) {
        let a = catalog
            .components
            .components
            .iter_mut()
            .find(|a| &a.id == id)
            .unwrap();
        let bytes = format!("test bytes of {id}").into_bytes();
        let f = root.join(id.name());
        std::fs::write(&f, &bytes).unwrap();
        let sha = wtm_testkit::dev_artifacts::sha256_file(&f).unwrap();
        a.archive.size = bytes.len() as u64;
        a.archive.unpacked_size = Some(bytes.len() as u64);
        a.archive.sha256 = sha;
        let kept = wtm_store::Paths::custom(data).download_archive(&sha.to_hex());
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(kept, &bytes).unwrap();
    }

    /// A catalog where `vcrun2010` has run on macOS, and the script and the verb's two payloads
    /// are local test bytes. `script_installed`: the script is installed before the stage runs
    /// (an earlier stage installed it).
    async fn env_with(server: Server, script_installed: bool) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let data = root.join("data");
        let inner = FakePrefixProcesses::new(root.join("logs"), fixtures::test_session(&root));
        let runtime = fixtures::sikarugir(&root.join("rt"));
        let prefix =
            fixtures::scratch_prefix(&root.join("prefixes"), "tricks", &runtime, SyncMode::Msync)
                .unwrap();
        std::fs::create_dir_all(prefix.pfx.as_path().join("drive_c/windows")).unwrap();
        std::fs::write(
            prefix.pfx.as_path().join("system.reg"),
            "WINE REGISTRY Version 2\n",
        )
        .unwrap();
        fixtures::write_prefix_meta(&prefix).unwrap();
        inner.register(prefix.clone(), &runtime).unwrap();
        let handle = inner.attach(&prefix, &runtime).await.unwrap();
        let leaves = prefix.pfx.as_path().join("drive_c/left-by-the-verb.txt");
        let mut catalog = wtm_catalog::compiled().unwrap().catalog().clone();
        let verb = catalog
            .winetricks
            .verbs
            .iter_mut()
            .find(|v| v.verb == "vcrun2010")
            .unwrap();
        verb.macos_tested = true;
        let mut ids = verb.payloads.clone();
        ids.push(script_component(&catalog).unwrap().id.clone());
        for id in &ids {
            local_bytes(&mut catalog, &root, &data, id);
        }
        if script_installed {
            let store = Arc::new(wtm_store::Store::open(wtm_store::Paths::custom(&data)).unwrap());
            let installer = Installer::new(store, Fetcher::new(FetchOptions::default()).unwrap());
            let script = script_component(&catalog).unwrap().id.clone();
            let (_, out) = install(&installer, &catalog, &script, &cx()).await.unwrap();
            assert!(!out.already_installed);
        }
        Env {
            _tmp: tmp,
            data,
            host: Dirtying {
                inner,
                leaves,
                pfx: prefix.pfx.as_path().to_path_buf(),
                server,
                held: Mutex::new(None),
                no_tool: false,
            },
            prefix,
            handle,
            catalog,
            unwired: None,
        }
    }

    async fn env() -> Env {
        env_with(Server::None, true).await
    }

    fn cx() -> JobCx {
        JobCx::new(
            tokio_util::sync::CancellationToken::new(),
            ProgressSink::null(),
            wtm_testkit::fakes::RecordingSink::new(),
        )
    }

    fn snapshots(p: &InstalledPrefix) -> Vec<String> {
        wtm_prefix::snapshot::list(p)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect()
    }

    async fn run_in(
        e: &Env,
        prefix: &InstalledPrefix,
        verbs: &[&str],
    ) -> Result<BTreeSet<String>, CoreError> {
        let paths = wtm_store::Paths::custom(&e.data);
        let verbs: BTreeSet<String> = verbs.iter().map(|v| (*v).to_owned()).collect();
        stage(
            &e.data,
            &e.catalog,
            move || Ok(Arc::new(wtm_store::Store::open(paths)?)),
            &e.host,
            e.unwired.as_ref(),
            prefix,
            &e.handle,
            &verbs,
            &cx(),
        )
        .await
    }

    async fn run(e: &Env, verbs: &[&str]) -> Result<BTreeSet<String>, CoreError> {
        run_in(e, &e.prefix, verbs).await
    }

    fn ran_winetricks(e: &Env) -> bool {
        e.host
            .inner
            .calls()
            .iter()
            .any(|c| c.contains("run_tool") && c.contains("winetricks"))
    }

    /// A tested verb: its payloads reach `W_CACHE/<verb>/<file>`, a snapshot is taken first, the
    /// script runs through the host, and the verb is returned for `AppliedState`. An untested
    /// one in the same call is skipped.
    #[tokio::test]
    async fn a_tested_verb_runs_after_its_payloads_and_a_snapshot() {
        let e = env().await;
        let ran = run(&e, &["vcrun2010", "physx"]).await.unwrap();
        assert_eq!(ran, BTreeSet::from(["vcrun2010".to_owned()]));
        let cache = cache_dir(&e.data).join("vcrun2010");
        for name in ["vcredist_x86.exe", "vcredist_x64.exe"] {
            assert!(cache.join(name).is_file(), "{name}");
        }
        let snaps = snapshots(&e.prefix);
        assert_eq!(snaps.len(), 1, "{snaps:?}");
        let snap = e.prefix.dir.as_path().join(".snapshots").join(&snaps[0]);
        assert!(!snap.join("pfx/drive_c/left-by-the-verb.txt").exists());
        assert!(
            e.host.leaves.exists(),
            "a successful run keeps what it installed"
        );
        assert!(ran_winetricks(&e), "{:?}", e.host.inner.calls());
    }

    /// The pinned script is missing: the stage installs it (verified), fetches the payloads, and
    /// runs the verbs in the same call, after a snapshot (the supervisor asks for the script at
    /// each run, contract-changes "M4: WP-4.3" §7 Core 4); a second call finds it installed.
    #[tokio::test]
    async fn a_script_installed_now_runs_its_verbs() {
        let e = env_with(Server::None, false).await;
        let script = script_component(&e.catalog).unwrap().clone();
        let receipt = wtm_store::Paths::custom(&e.data)
            .artifact_dir(&script.artifact_ref())
            .join(wtm_store::receipt::RECEIPT);
        assert!(!receipt.exists());
        let ran = run(&e, &["vcrun2010"]).await.unwrap();
        assert_eq!(ran, BTreeSet::from(["vcrun2010".to_owned()]));
        assert!(receipt.is_file(), "the script is installed");
        assert!(
            cache_dir(&e.data)
                .join("vcrun2010/vcredist_x86.exe")
                .is_file()
        );
        assert_eq!(snapshots(&e.prefix).len(), 1);
        assert!(ran_winetricks(&e), "{:?}", e.host.inner.calls());
        let ran = run(&e, &["vcrun2010"]).await.unwrap();
        assert_eq!(ran, BTreeSet::from(["vcrun2010".to_owned()]));
    }

    /// The dependencies stage's case: a redistributable's check left the prefix's server
    /// lingering. The stage waits it out, then snapshots and runs.
    #[tokio::test]
    async fn a_lingering_server_is_waited_out() {
        let e = env().await;
        e.host.hold_server();
        let held = e.host.held.lock().unwrap().take();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(800));
            drop(held);
        });
        let ran = run(&e, &["vcrun2010"]).await.unwrap();
        release.join().unwrap();
        assert_eq!(ran, BTreeSet::from(["vcrun2010".to_owned()]));
        assert_eq!(snapshots(&e.prefix).len(), 1);
        assert!(
            !e.host.inner.calls().iter().any(|c| c.starts_with("stop")),
            "{:?}",
            e.host.inner.calls()
        );
    }

    /// An idle server that outlives its linger in a game prefix (no session) is stopped, then
    /// the stage snapshots and runs.
    #[tokio::test]
    async fn an_idle_server_in_a_game_prefix_is_stopped() {
        let e = env_with(Server::StopEnds, true).await;
        e.host.hold_server();
        let ran = run(&e, &["vcrun2010"]).await.unwrap();
        assert_eq!(ran, BTreeSet::from(["vcrun2010".to_owned()]));
        let calls = e.host.inner.calls();
        let stop = calls.iter().position(|c| c.starts_with("stop")).unwrap();
        let tool = calls.iter().position(|c| c.contains("winetricks")).unwrap();
        assert!(stop < tool, "{calls:?}");
        assert_eq!(snapshots(&e.prefix).len(), 1);
    }

    /// The Steam prefix with its server up (the client runs, maybe another process's): nothing
    /// is stopped, and the verbs stay pending for the next launch.
    #[tokio::test]
    async fn the_steam_prefix_in_use_leaves_the_verbs_pending() {
        let e = env_with(Server::StopEnds, true).await;
        e.host.hold_server();
        let mut steam = e.prefix.clone();
        steam.meta.role = PrefixRole::SteamClient { account: None };
        assert!(run_in(&e, &steam, &["vcrun2010"]).await.unwrap().is_empty());
        assert!(snapshots(&e.prefix).is_empty());
        assert!(!ran_winetricks(&e));
        assert!(!e.host.inner.calls().iter().any(|c| c.starts_with("stop")));
        assert!(e.host.held.lock().unwrap().is_some(), "its server stays");
    }

    /// A host that refuses before it starts anything, its server included (`Unsupported`): no
    /// verb ran, so nothing is stopped or rolled back, and the verbs stay pending instead of
    /// failing the caller's launch. No server is left, and the snapshot taken before the run
    /// stays.
    #[tokio::test]
    async fn a_host_refusing_winetricks_leaves_the_verbs_pending() {
        let mut e = env().await;
        e.host.no_tool = true;
        assert!(run(&e, &["vcrun2010"]).await.unwrap().is_empty());
        assert!(
            !e.host.inner.calls().iter().any(|c| c.starts_with("stop")),
            "{:?}",
            e.host.inner.calls()
        );
        assert!(e.host.leaves.exists(), "no rollback");
        assert!(
            e.host.held.lock().unwrap().is_none(),
            "no server is started"
        );
        assert_eq!(snapshots(&e.prefix).len(), 1);
    }

    /// The product core was wired with no `wtm-dyld-exec` beside its binary (an app bundle that
    /// lost its sidecar, say): the verbs stay pending before anything happens. Nothing is fetched (a launch never waits
    /// on, or fails over, a download it cannot use), no snapshot is taken (none is pruned), no
    /// server is started and nothing runs.
    #[tokio::test]
    async fn a_build_without_the_wrapper_leaves_the_verbs_pending_before_anything() {
        let mut e = env_with(Server::None, false).await;
        e.unwired = Some(WinetricksUnwired::NoWrapper {
            exe: PathBuf::from("/Applications/jmac.app/Contents/MacOS/wintomac-app"),
        });
        let before = e.host.inner.calls();
        assert!(run(&e, &["vcrun2010"]).await.unwrap().is_empty());
        let script = script_component(&e.catalog).unwrap().clone();
        let dir = wtm_store::Paths::custom(&e.data).artifact_dir(&script.artifact_ref());
        assert!(!dir.exists(), "the script is not installed");
        assert!(!cache_dir(&e.data).exists(), "no payload is fetched");
        assert!(snapshots(&e.prefix).is_empty());
        assert_eq!(
            e.host.inner.calls(),
            before,
            "the host is not asked anything"
        );
    }

    /// A failed run stops the prefix, rolls it back to the snapshot and fails; nothing is
    /// returned for `AppliedState`.
    #[tokio::test]
    async fn a_failed_verb_rolls_the_prefix_back() {
        let e = env().await;
        e.host
            .inner
            .set_tool_script(&e.prefix.meta.id, "winetricks", Script::exits_with(1))
            .unwrap();
        let err = run(&e, &["vcrun2010"]).await.unwrap_err();
        assert!(err.message.contains("exited 1"), "{err:?}");
        assert!(err.message.contains("rolled back"), "{err:?}");
        assert!(
            !e.host.leaves.exists(),
            "the rollback removed what the verb left"
        );
        assert!(e.prefix.pfx.as_path().join("system.reg").exists());
        assert!(e.host.inner.calls().iter().any(|c| c.starts_with("stop")));
    }

    /// A failed run whose server does not go: the prefix cannot be swapped back, and the error
    /// keeps the run's failure and names the snapshot that restores it.
    #[tokio::test]
    async fn a_rollback_that_cannot_happen_names_the_snapshot() {
        let e = env_with(Server::RunStartsStuck, true).await;
        e.host
            .inner
            .set_tool_script(&e.prefix.meta.id, "winetricks", Script::exits_with(1))
            .unwrap();
        let err = run(&e, &["vcrun2010"]).await.unwrap_err();
        let snaps = snapshots(&e.prefix);
        assert_eq!(snaps.len(), 1);
        assert!(err.message.contains("exited 1"), "{err:?}");
        assert!(err.message.contains("not rolled back"), "{err:?}");
        // The CLI's command is in `detail` (the CLI prints it); the message names none (WP-4.5.2).
        assert!(!err.message.contains("`jmac"), "{err:?}");
        assert!(
            err.detail.as_deref().is_some_and(|d| d.contains(&format!(
                "prefix rollback {} {}",
                e.prefix.meta.id, snaps[0]
            ))),
            "{err:?}"
        );
        assert!(e.host.leaves.exists(), "nothing was swapped");
    }

    /// Only untested or unlisted verbs: no fetch, no snapshot, no run.
    #[tokio::test]
    async fn untested_verbs_touch_nothing() {
        let e = env().await;
        let ran = run(&e, &["physx", "corefonts"]).await.unwrap();
        assert!(ran.is_empty());
        assert!(snapshots(&e.prefix).is_empty());
        assert!(!cache_dir(&e.data).exists());
        assert!(
            !e.host
                .inner
                .calls()
                .iter()
                .any(|c| c.contains("winetricks")),
            "{:?}",
            e.host.inner.calls()
        );
    }
}
