//! Harnesses that run the contract suites on the fakes, and on `DirectWineExec` over `fake-wine`.
//! Other crates use them as examples for their real implementations' harnesses.

use super::*;
use crate::direct::{DirectWineExec, LockPolicy};
use crate::fakes::*;
use crate::fixtures::{self, FakeWineBins};
use crate::script::Script;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use wtm_model::catalog::Catalog;
use wtm_model::*;

fn tmp() -> tempfile::TempDir {
    match tempfile::tempdir() {
        Ok(t) => t,
        Err(e) => panic!("tempdir: {e}"),
    }
}

/// A fresh, uncancelled `SessionIo` on a new directory under `root`.
pub fn session_io_in(root: &Path, seq: &AtomicU32) -> SessionIo {
    let dir = root.join(format!("session-{}", seq.fetch_add(1, Ordering::Relaxed)));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        panic!("mkdir {}: {e}", dir.display());
    }
    SessionIo {
        dir: fixtures::path(&dir),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    }
}

/// `PrefixProcesses`/`WineExec` on [`FakePrefixProcesses::fixture`].
pub struct FakeProcessesHarness {
    pub host: FakePrefixProcesses,
    prefix: PrefixId,
    dir: tempfile::TempDir,
    seq: AtomicU32,
}

impl FakeProcessesHarness {
    pub fn new() -> FakeProcessesHarness {
        let host = match FakePrefixProcesses::fixture() {
            Ok(h) => h,
            Err(e) => panic!("fixture host: {e:?}"),
        };
        let prefix = host
            .fixture_prefix()
            .unwrap_or_else(|| panic!("no fixture prefix"));
        FakeProcessesHarness {
            host,
            prefix,
            dir: tmp(),
            seq: AtomicU32::new(0),
        }
    }
}

impl Default for FakeProcessesHarness {
    fn default() -> Self {
        FakeProcessesHarness::new()
    }
}

impl WineExecHarness for FakeProcessesHarness {
    fn exec(&self) -> Arc<dyn WineExec> {
        Arc::new(self.host.clone())
    }

    async fn handle(&self) -> PrefixHandle {
        match self.host.ensure_server(&self.prefix, Linger::GAME).await {
            Ok(h) => h,
            Err(e) => panic!("ensure_server: {e:?}"),
        }
    }
}

impl PrefixProcessesHarness for FakeProcessesHarness {
    fn processes(&self) -> Arc<dyn PrefixProcesses> {
        Arc::new(self.host.clone())
    }
    fn prefix(&self) -> PrefixId {
        self.prefix.clone()
    }
    fn unknown_prefix(&self) -> PrefixId {
        PrefixId::scratch("unknown", "00000000").unwrap_or_else(|e| panic!("{e}"))
    }
    fn session_io(&self) -> SessionIo {
        session_io_in(self.dir.path(), &self.seq)
    }
    fn log_path(&self, name: &str) -> UnixPath {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        fixtures::path(self.dir.path().join("logs").join(format!("{name}-{n}.log")))
    }
    fn is_alive(&self, p: &StartedProcess) -> bool {
        self.host.process(p.pid).is_some_and(|p| p.is_running())
    }
    fn live_processes(&self) -> usize {
        self.host
            .processes()
            .iter()
            .filter(|p| p.prefix == self.prefix && p.is_running())
            .count()
    }
    fn fresh_prefix(&self) -> (InstalledPrefix, InstalledRuntime) {
        fresh_prefix_in(self.dir.path(), &self.seq, None)
    }
    async fn start_in_session(&self, program: Program) -> Option<(SessionId, StartedProcess)> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let session = SessionId::new(format!("01JBX5ZQ8W3T9V6K2M4N7P{n:04}"))
            .unwrap_or_else(|e| panic!("{e}"));
        let spec = ProcessSpec {
            prefix: self.prefix.clone(),
            program,
            extra_env: EnvSet::new(),
            launch_model: LaunchModel::Plain,
            class: ProcClass::Game,
            qos: Qos::UserInteractive,
            log: self.log_path("session"),
            ready: ReadyProbe::None,
            ready_deadline: Millis::from_secs(20),
        };
        let started = self
            .host
            .spawn(spec, &self.session_io())
            .await
            .unwrap_or_else(|e| panic!("spawn: {e:?}"));
        self.host.bind_session(session.clone(), started.pid);
        Some((session, started))
    }
}

/// A scratch prefix not registered anywhere yet, on the fixture Sikarugir runtime under
/// `<root>/data` (or `rt`), with its `pfx` directory created.
fn fresh_prefix_in(
    root: &Path,
    seq: &AtomicU32,
    rt: Option<&InstalledRuntime>,
) -> (InstalledPrefix, InstalledRuntime) {
    let rt = rt
        .cloned()
        .unwrap_or_else(|| fixtures::sikarugir(&root.join("data")));
    let n = seq.fetch_add(1, Ordering::Relaxed);
    let p = fixtures::scratch_prefix(
        &root.join("fresh-prefixes"),
        &format!("fresh{n}"),
        &rt,
        SyncMode::Msync,
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    if let Err(e) = std::fs::create_dir_all(p.pfx.as_path()) {
        panic!("mkdir {}: {e}", p.pfx);
    }
    (p, rt)
}

/// `DirectWineExec` over a fake runtime tree whose `wine`/`wineserver` are the fake binaries,
/// with its own temp wine lock.
pub struct DirectHarness {
    pub exec: Arc<DirectWineExec>,
    prefix: PrefixId,
    rt: InstalledRuntime,
    dir: tempfile::TempDir,
    seq: AtomicU32,
}

impl DirectHarness {
    pub fn new(bins: &FakeWineBins) -> DirectHarness {
        let dir = tmp();
        let root = dir.path().to_path_buf();
        let rt = fixtures::sikarugir(&root.join("data"));
        if let Err(e) = fixtures::install_fake_runtime_tree(rt.root.as_path(), &rt.spec, bins) {
            panic!("fake runtime tree: {e}");
        }
        let exec =
            DirectWineExec::new(rt.clone(), fixtures::test_session(&root), root.join("logs"))
                .with_lock(LockPolicy::At(root.join("wine.lock")));
        let p = fixtures::scratch_prefix(&root.join("prefixes"), "direct", &rt, SyncMode::Msync)
            .unwrap_or_else(|e| panic!("{e:?}"));
        let prefix = p.meta.id.clone();
        if let Err(e) = exec.register(p) {
            panic!("register: {e:?}");
        }
        DirectHarness {
            exec: Arc::new(exec),
            prefix,
            rt,
            dir,
            seq: AtomicU32::new(0),
        }
    }

    /// Where the harness keeps its files (the lock is `<root>/wine.lock`).
    pub fn root(&self) -> &Path {
        self.dir.path()
    }
}

impl WineExecHarness for DirectHarness {
    fn exec(&self) -> Arc<dyn WineExec> {
        self.exec.clone()
    }

    async fn handle(&self) -> PrefixHandle {
        match self.exec.ensure_server(&self.prefix, Linger::GAME).await {
            Ok(h) => h,
            Err(e) => panic!("ensure_server: {e:?}"),
        }
    }
}

impl PrefixProcessesHarness for DirectHarness {
    fn processes(&self) -> Arc<dyn PrefixProcesses> {
        self.exec.clone()
    }
    fn prefix(&self) -> PrefixId {
        self.prefix.clone()
    }
    fn unknown_prefix(&self) -> PrefixId {
        PrefixId::scratch("unknown", "00000000").unwrap_or_else(|e| panic!("{e}"))
    }
    fn session_io(&self) -> SessionIo {
        session_io_in(self.dir.path(), &self.seq)
    }
    fn log_path(&self, name: &str) -> UnixPath {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        fixtures::path(self.dir.path().join("logs").join(format!("{name}-{n}.log")))
    }
    /// Asks the OS (`ps`, zombies excluded), not `DirectWineExec`'s own bookkeeping.
    fn is_alive(&self, p: &StartedProcess) -> bool {
        u32::try_from(p.pid).is_ok_and(crate::leaks::is_live)
    }
    fn live_processes(&self) -> usize {
        self.exec.live_processes(&self.prefix)
    }
    fn fresh_prefix(&self) -> (InstalledPrefix, InstalledRuntime) {
        fresh_prefix_in(self.dir.path(), &self.seq, Some(&self.rt))
    }
    /// `DirectWineExec` starts no sessions (no `LaunchModelDriver`).
    async fn start_in_session(&self, _program: Program) -> Option<(SessionId, StartedProcess)> {
        None
    }
}

/// `RuntimeProvider` on [`FakeRuntimeProvider`] (fixture catalog, macOS 15.0, so dappermint's
/// `min_macos = 26.0` is refused).
pub struct FakeRuntimeHarness {
    pub provider: Arc<FakeRuntimeProvider>,
    dir: tempfile::TempDir,
}

impl FakeRuntimeHarness {
    pub fn new() -> FakeRuntimeHarness {
        let dir = tmp();
        let provider = FakeRuntimeProvider::with_catalog(
            fixtures::fixture_catalog(),
            dir.path().join("data"),
            MacVersion::new(15, 0, 0),
        );
        FakeRuntimeHarness {
            provider: Arc::new(provider),
            dir,
        }
    }
}

impl Default for FakeRuntimeHarness {
    fn default() -> Self {
        FakeRuntimeHarness::new()
    }
}

impl RuntimeProviderHarness for FakeRuntimeHarness {
    fn provider(&self) -> Arc<dyn RuntimeProvider> {
        self.provider.clone()
    }
    fn catalog(&self) -> Catalog {
        fixtures::fixture_catalog()
    }
    fn refused(&self) -> Option<RuntimeSpec> {
        self.catalog()
            .runtime_specs()
            .into_iter()
            .find(|r| r.min_macos > MacVersion::new(15, 0, 0))
    }
    fn scratch(&self) -> PathBuf {
        self.dir.path().join("scratch")
    }
}

/// `LaunchModelDriver` on [`FakeLaunchModelDriver`] over a fixture host.
pub struct FakeLaunchHarness {
    pub driver: FakeLaunchModelDriver,
    procs: FakeProcessesHarness,
}

impl FakeLaunchHarness {
    pub fn new() -> FakeLaunchHarness {
        let procs = FakeProcessesHarness::new();
        FakeLaunchHarness {
            driver: FakeLaunchModelDriver::new(procs.host.clone()),
            procs,
        }
    }
}

impl Default for FakeLaunchHarness {
    fn default() -> Self {
        FakeLaunchHarness::new()
    }
}

/// A minimal plan that runs `program` in `prefix` with the prefix's own environment.
pub fn plan_for(
    prefix: &PrefixId,
    env: EnvSet,
    runtime: ArtifactRef,
    program: Program,
) -> LaunchPlan {
    LaunchPlan {
        plan_version: LaunchPlan::VERSION,
        kind: SessionKind::Game,
        game: Some(GameId::steam(588430)),
        runtime,
        translator: Translator::Rosetta2 {},
        prefix: prefix.clone(),
        sync: SyncMode::Msync,
        chain: vec![],
        chosen: 0,
        rejected: vec![],
        launch_model: LaunchModel::Plain,
        program,
        env,
        prefix_ops: vec![],
        winetricks: vec![],
        deadlines: Deadlines::default(),
        steam: None,
        qos: Qos::UserInteractive,
        telemetry: Telemetry {
            hud: false,
            hud_log: false,
            wine_debug: WineDebug::Quiet,
            probation: false,
        },
        provenance: PlanProvenance {
            catalog_rev: CatalogRev::new(fixtures::FIXTURE_REV).unwrap_or_else(|e| panic!("{e}")),
            recipe_rev: None,
            artifact_set_hash: Digest([0; 32]),
            inputs_hash: Digest([0; 32]),
        },
    }
}

impl LaunchModelDriverHarness for FakeLaunchHarness {
    fn driver(&self) -> Arc<dyn LaunchModelDriver> {
        Arc::new(self.driver.clone())
    }
    fn plan(&self) -> LaunchPlan {
        let prefix = self.procs.prefix();
        let rt = fixtures::sikarugir(Path::new("/nonexistent-data"));
        plan_for(
            &prefix,
            EnvSet::new(),
            rt.spec.artifact,
            Script::hangs().program(),
        )
    }
    fn session_io(&self) -> SessionIo {
        self.procs.session_io()
    }
    fn is_alive(&self, p: &StartedProcess) -> bool {
        self.procs.is_alive(p)
    }
    async fn cleanup(&self) {
        let _ = self
            .procs
            .host
            .stop(&self.procs.prefix(), StopTarget::All, StopMode::Kill)
            .await;
    }
}

/// The test Steam account.
pub fn test_account(n: u8) -> SteamAccountRef {
    SteamAccountRef {
        steam_id: SteamId::new(format!("7656119796028793{n}")).unwrap_or_else(|e| panic!("{e}")),
    }
}

/// `SteamAuth` on [`FakeSteamAuth::approving`].
pub struct FakeAuthHarness(pub Arc<FakeSteamAuth>);

impl FakeAuthHarness {
    pub fn new() -> FakeAuthHarness {
        FakeAuthHarness(Arc::new(FakeSteamAuth::approving(test_account(0))))
    }
}

impl Default for FakeAuthHarness {
    fn default() -> Self {
        FakeAuthHarness::new()
    }
}

impl SteamAuthHarness for FakeAuthHarness {
    fn auth(&self) -> Arc<dyn SteamAuth> {
        self.0.clone()
    }
    fn approving_account(&self) -> SteamAccountRef {
        test_account(0)
    }
    fn stranger(&self) -> SteamAccountRef {
        test_account(1)
    }
}

/// `LibraryProvider` on [`FakeLibraryProvider`].
pub struct FakeLibraryHarness(pub Arc<FakeLibraryProvider>);

impl FakeLibraryHarness {
    pub fn new() -> FakeLibraryHarness {
        let apps = vec![
            OwnedApp {
                appid: 588430,
                name: "Fallout Shelter".into(),
                playtime_minutes: 12,
                last_played: Some(1_790_000_000),
            },
            OwnedApp {
                appid: 1_325_200,
                name: "Nikoderiko".into(),
                playtime_minutes: 0,
                last_played: None,
            },
        ];
        FakeLibraryHarness(Arc::new(
            FakeLibraryProvider::new().with(test_account(0), apps),
        ))
    }
}

impl Default for FakeLibraryHarness {
    fn default() -> Self {
        FakeLibraryHarness::new()
    }
}

impl LibraryProviderHarness for FakeLibraryHarness {
    fn provider(&self) -> Arc<dyn LibraryProvider> {
        self.0.clone()
    }
    fn account(&self) -> SteamAccountRef {
        test_account(0)
    }
    fn stranger(&self) -> SteamAccountRef {
        test_account(1)
    }
}

/// `SteamDownloader` on [`FakeSteamDownloader::steamroom`].
pub struct FakeDownloaderHarness {
    pub downloader: Arc<FakeSteamDownloader>,
    dir: tempfile::TempDir,
    seq: AtomicU32,
}

impl FakeDownloaderHarness {
    pub fn new() -> FakeDownloaderHarness {
        FakeDownloaderHarness {
            downloader: Arc::new(FakeSteamDownloader::steamroom()),
            dir: tmp(),
            seq: AtomicU32::new(0),
        }
    }
}

impl Default for FakeDownloaderHarness {
    fn default() -> Self {
        FakeDownloaderHarness::new()
    }
}

impl SteamDownloaderHarness for FakeDownloaderHarness {
    fn downloader(&self) -> Arc<dyn SteamDownloader> {
        self.downloader.clone()
    }
    fn dest(&self) -> PathBuf {
        let d = self
            .dir
            .path()
            .join(format!("dest-{}", self.seq.fetch_add(1, Ordering::Relaxed)));
        if let Err(e) = std::fs::create_dir_all(&d) {
            panic!("mkdir {}: {e}", d.display());
        }
        d
    }
    fn request(&self, dest: &Path) -> DepotRequest {
        DepotRequest {
            appid: 588430,
            platform: Platform::Windows,
            arch: CpuArch::X86_64,
            dest: fixtures::path(dest),
            dlc: vec![],
            language: "english".into(),
            branch: None,
            manifest_only: false,
        }
    }
}

/// `SteamClientHost` on [`FakeSteamClientHost`].
pub struct FakeClientHostHarness;

impl SteamClientHostHarness for FakeClientHostHarness {
    fn ready(&self) -> Arc<dyn SteamClientHost> {
        Arc::new(FakeSteamClientHost::new(SteamClientState::Ready, true))
    }
    fn needs_login(&self) -> Arc<dyn SteamClientHost> {
        Arc::new(FakeSteamClientHost::new(
            SteamClientState::NeedsLogin,
            false,
        ))
    }
}

/// `SecretStore` on [`FakeSecretStore`].
pub struct FakeSecretsHarness(pub Arc<FakeSecretStore>);

impl FakeSecretsHarness {
    pub fn new() -> FakeSecretsHarness {
        FakeSecretsHarness(Arc::new(FakeSecretStore::new()))
    }
}

impl Default for FakeSecretsHarness {
    fn default() -> Self {
        FakeSecretsHarness::new()
    }
}

impl SecretStoreHarness for FakeSecretsHarness {
    fn store(&self) -> Arc<dyn SecretStore> {
        self.0.clone()
    }
}

/// `CatalogSource` on [`FakeCatalogSource::fixture`].
pub struct FakeCatalogHarness(pub Arc<FakeCatalogSource>);

impl FakeCatalogHarness {
    pub fn new() -> FakeCatalogHarness {
        FakeCatalogHarness(Arc::new(FakeCatalogSource::fixture()))
    }
}

impl Default for FakeCatalogHarness {
    fn default() -> Self {
        FakeCatalogHarness::new()
    }
}

impl CatalogSourceHarness for FakeCatalogHarness {
    fn source(&self) -> Arc<dyn CatalogSource> {
        self.0.clone()
    }
}

/// `UpdateSource` on [`FakeUpdateSource`] (running 0.1.0; 0.2.0 stable and 0.3.0-rc.1
/// candidate published, plus an older 0.0.9).
pub struct FakeUpdateHarness(pub Arc<FakeUpdateSource>);

impl FakeUpdateHarness {
    pub fn new() -> FakeUpdateHarness {
        let s = FakeUpdateSource::new("0.1.0");
        for (v, ch) in [
            ("0.0.9", ReleaseChannel::Stable),
            ("0.2.0", ReleaseChannel::Stable),
            ("0.3.0-rc.1", ReleaseChannel::Candidate),
        ] {
            s.publish(ReleaseInfo {
                version: v.into(),
                channel: ch,
                url: format!("https://github.com/dsgallups/jmac/releases/tag/v{v}"),
                notes: String::new(),
                published: "2026-12-01".into(),
            });
        }
        FakeUpdateHarness(Arc::new(s))
    }
}

impl Default for FakeUpdateHarness {
    fn default() -> Self {
        FakeUpdateHarness::new()
    }
}

impl UpdateSourceHarness for FakeUpdateHarness {
    fn source(&self) -> Arc<dyn UpdateSource> {
        self.0.clone()
    }
    fn running_version(&self) -> String {
        self.0.current().to_owned()
    }
}

/// `LinuxRunner` on [`FakeLinuxRunner`] with the given availability.
pub struct FakeLinuxHarness(pub Arc<FakeLinuxRunner>);

impl FakeLinuxHarness {
    pub fn new(status: LinuxRunnerStatus) -> FakeLinuxHarness {
        FakeLinuxHarness(Arc::new(FakeLinuxRunner::new(
            status,
            fixtures::path("/tmp/wtm-testkit-linux.log"),
        )))
    }
}

impl LinuxRunnerHarness for FakeLinuxHarness {
    fn runner(&self) -> Arc<dyn LinuxRunner> {
        self.0.clone()
    }
    fn request(&self) -> LinuxLaunch {
        LinuxLaunch {
            game: GameId::steam(1_623_730),
            appid: Some(1_623_730),
            install: None,
        }
    }
}
