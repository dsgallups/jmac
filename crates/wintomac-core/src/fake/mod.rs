//! `FakeCore`: a scripted `CoreApi` for UI work (`WINTOMAC_FAKE_CORE=1`), the UI self-tests and
//! the CLI's per-command output snapshots (ARCHITECTURE §16.3 "Parallel UI work").
//!
//! Owner: Core (WP-0.3). Domain teams may extend the script through Core.
//!
//! What is scripted:
//! - **library:** six games ([`data::games`]) with states, ratings, chains, scans and "Why?" layers;
//! - **jobs:** every job-starting method runs a real `JobManager` job whose phases sleep
//!   `step` and report progress (so the UI sees `Started`/`Step`/`Progress`/`Finished`), then
//!   applies its effect to the fake state, emits the events the product emits for it
//!   (`artifact installed` for an install and the onboarding, `library changed` for a refresh,
//!   an install or an uninstall) and returns a typed result;
//! - **sessions:** `Starting → WaitingWindow → Running → Exited`, with the outcome picked from the
//!   program (`crashtest` crashes, `nowindow` never opens a window, the rest exit cleanly);
//! - **Steam:** signed in as "Fake Player", client stopped; `steam_signin_begin` emits a QR
//!   challenge and, three steps later, `SignedIn`, then starts the library refresh as the
//!   product's app sign-in does (`steam_signin_wait`, the CLI's, does not); `steam_signout` emits
//!   `SignedOut`, and every client command emits the `ClientState` it leaves (contract-changes
//!   WP-3.5 CCR-3.5-5);
//! - **update check:** none, unless `WINTOMAC_FAKE_UPDATE=<version>` names a newer release, which
//!   `update_check` answers and announces with an `UpdateAvailable` notice (CCR-3.5-5);
//! - **failure paths:** `WINTOMAC_FAKE_SCENARIO=<name>` or [`FakeCore::with_scenario`] ([`Scenario`],
//!   CCR-1.9-5): a system check that fails, a disk that is full, installs that fail for the
//!   network or for a pruned asset, a sign-in that is declined;
//! - **M4** (contracts C11, [`m4`]): `m4` (every M4 fixture that coexists with the default world:
//!   a renderer fallback, "Needs attention", three library folders, two pads, Game Mode edges,
//!   anti-cheat and launcher badges, hand-offs) and `m4-readonly` (the core read-only on a full
//!   disk).
//!
//! Nothing touches disk, the network or Wine. All values are deterministic (fixed ids, fixed
//! timings in results), so snapshots of CLI output are stable.

mod data;
mod m4;

use self::data::*;
use crate::api::*;
use crate::events::EventBus;
use crate::jobs::titles::artifact as artifact_title;
use crate::jobs::{JobLabel, JobManager};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;
use wtm_model::{
    ArtKind, ArtifactId, ArtifactKind, Bytes, CanaryId, CancellationToken, CoreError, CoreEvent,
    Count, DownloaderKind, DriveLetter, EventSink, ExportMode, FocusState, GameId, GameModeState,
    JobCx, JobId, JobKind, Layer, LogLine, LogStream, Millis, Outcome, PrefixId, Progress,
    ProgressUnit, Rating, ReleaseChannel, RendererId, SessionEvent, SessionId, SessionState,
    SignatureId, SteamClientState, SteamEvent, SyncMode, async_trait, slug,
};

/// Default length of one scripted step (jobs: 4 progress reports per phase).
pub const DEFAULT_STEP: Duration = Duration::from_millis(40);

/// Picks a [`Scenario`] by name (contract-changes CCR-1.9-5).
pub const FAKE_SCENARIO_ENV: &str = "WINTOMAC_FAKE_SCENARIO";

/// The failure path FakeCore plays, for the UI's onboarding and downloads screens. Each is what
/// the real core reports in that case: the same check ids, error kinds and events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scenario {
    /// Everything works.
    #[default]
    None,
    /// `doctor`'s `rosetta` check fails.
    RosettaMissing,
    /// `doctor`'s `macos` check fails: below the 15.0 floor.
    MacosOld,
    /// `doctor`'s `apfs` check fails.
    NotApfs,
    /// `doctor`'s `space` check fails, `storage_report` is low, and installs end `Interrupted`.
    LowSpace,
    /// Installs fail with `network`, retryable.
    Offline,
    /// Installs fail with `integrity`: the pinned asset left upstream.
    Pruned,
    /// The QR is declined on the phone: `SignInFailed`, never `SignedIn`.
    SigninDeclined,
    /// Every M4 fixture that coexists with the default world (contracts C11, [`m4`]).
    M4,
    /// The core read-only after a full disk (contracts C9, C11): `coreReadOnly` in the snapshot,
    /// writing jobs refused.
    M4ReadOnly,
}

impl Scenario {
    pub const ALL: [(&'static str, Scenario); 9] = [
        ("rosetta-missing", Scenario::RosettaMissing),
        ("macos-old", Scenario::MacosOld),
        ("not-apfs", Scenario::NotApfs),
        ("low-space", Scenario::LowSpace),
        ("offline", Scenario::Offline),
        ("pruned", Scenario::Pruned),
        ("signin-declined", Scenario::SigninDeclined),
        ("m4", Scenario::M4),
        ("m4-readonly", Scenario::M4ReadOnly),
    ];

    /// `name`; anything else plays no scenario, so a typo reads as the happy path in the app and
    /// fails the test that expected a failure.
    pub fn parse(name: &str) -> Scenario {
        Scenario::ALL
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(Scenario::None, |(_, s)| *s)
    }

    fn from_env() -> Scenario {
        std::env::var(FAKE_SCENARIO_ENV).map_or(Scenario::None, |v| Scenario::parse(&v))
    }

    /// How an install ends in this scenario.
    fn install_error(self) -> Option<CoreError> {
        match self {
            Scenario::LowSpace => Some(CoreError::no_space(
                Bytes::from_gib(6),
                Bytes::from_mib(900),
            )),
            Scenario::Offline => Some(CoreError::network(
                "Couldn't reach github.com. Check your connection.",
            )),
            Scenario::Pruned => Some(CoreError::integrity(
                "The pinned archive is no longer available upstream.",
            )),
            _ => None,
        }
    }
}

/// A scripted `CoreApi`.
pub struct FakeCore {
    bus: Arc<EventBus>,
    jobs: JobManager,
    state: Arc<Mutex<FakeState>>,
    step: Duration,
    scenario: Scenario,
}

struct FakeState {
    games: Vec<FakeGame>,
    next_local: u32,
    artifacts: Vec<ArtifactView>,
    prefixes: Vec<PrefixView>,
    snapshots: BTreeMap<PrefixId, Vec<SnapshotView>>,
    snapshot_counter: u32,
    settings: Settings,
    signed_in: bool,
    client_state: SteamClientState,
    library_folders: Vec<LibraryFolderView>,
    d3dmetal: Option<String>,
    sessions: BTreeMap<SessionId, FakeSession>,
    next_session: u32,
    /// `controllers_list`.
    pads: Vec<Pad>,
    /// The M4 fields of the games that have any (`m4`).
    m4: BTreeMap<GameId, m4::M4Game>,
    /// Sessions emit the M4 frame series and Game Mode edges (`m4`).
    m4_sessions: bool,
    /// The stored user layers (`game_overrides_set` replaces one, `game_overrides_get` reads it).
    overrides: BTreeMap<GameId, UserOverridesView>,
    /// `StorageReport.volumes` (`m4`).
    volumes: Vec<VolumeView>,
    /// `DoctorReport`'s shim registrations, all and stale (`m4`).
    shim_registrations: Option<(u32, u32)>,
    /// The local games `game_run_installer` installed: their files are wintomac's
    /// (`GameDetail.files_deletable`), unlike a picked program's.
    installer_games: BTreeSet<GameId>,
}

impl FakeState {
    /// The default world.
    fn initial() -> FakeState {
        FakeState {
            games: games(),
            next_local: 2,
            artifacts: artifacts(),
            prefixes: prefixes(),
            snapshots: snapshots(),
            snapshot_counter: 0,
            settings: Settings::default(),
            signed_in: true,
            client_state: steam_client_state(),
            // The product's frozen id of the default folder (`LibraryFolder::DEFAULT_ID`).
            library_folders: vec![library_folder(
                wtm_model::LibraryFolder::DEFAULT_ID,
                "/Users/fake/Library/Application Support/wintomac/steam/library",
                DriveLetter::S,
                2,
            )],
            d3dmetal: None,
            sessions: BTreeMap::new(),
            next_session: 1,
            pads: vec![Pad {
                id: "054c:0ce6".into(),
                name: "DualSense Wireless Controller".into(),
                seen_by_macos: true,
                seen_by_wine: true,
                battery_percent: Some(80),
                duplicate: false,
                raw_hid: None,
            }],
            m4: BTreeMap::new(),
            m4_sessions: false,
            overrides: BTreeMap::new(),
            volumes: Vec::new(),
            shim_registrations: None,
            installer_games: BTreeSet::new(),
        }
    }
}

struct FakeSession {
    view: SessionView,
    report: watch::Sender<Option<RunReport>>,
    stop: CancellationToken,
}

fn lock(m: &Mutex<FakeState>) -> MutexGuard<'_, FakeState> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Default for FakeCore {
    fn default() -> FakeCore {
        FakeCore::new()
    }
}

impl FakeCore {
    pub fn new() -> FakeCore {
        FakeCore::with_step(DEFAULT_STEP)
    }

    /// `step` sets the pace of scripted jobs and sessions (tests use paused time).
    pub fn with_step(step: Duration) -> FakeCore {
        let bus = EventBus::new();
        let jobs = JobManager::new(bus.clone());
        let scenario = Scenario::from_env();
        let mut st = FakeState::initial();
        m4::apply(scenario, &mut st, &jobs);
        FakeCore {
            jobs,
            bus,
            state: Arc::new(Mutex::new(st)),
            step,
            scenario,
        }
    }

    /// Plays `scenario` whatever the environment says (on the default world).
    pub fn with_scenario(mut self, scenario: Scenario) -> FakeCore {
        if scenario != self.scenario {
            self.jobs = JobManager::new(self.bus.clone());
            let mut st = FakeState::initial();
            m4::apply(scenario, &mut st, &self.jobs);
            *self.st() = st;
        }
        self.scenario = scenario;
        self
    }

    /// The event bus, for in-process subscribers (the CLI's progress printer).
    pub fn bus(&self) -> &Arc<EventBus> {
        &self.bus
    }

    fn st(&self) -> MutexGuard<'_, FakeState> {
        lock(&self.state)
    }

    fn game(&self, id: &GameId) -> Result<FakeGame, CoreError> {
        self.st()
            .games
            .iter()
            .find(|g| &g.id == id)
            .cloned()
            .ok_or_else(|| CoreError::not_found(format!("No game {id} in the library")))
    }

    fn steam_game(&self, appid: u32) -> Result<FakeGame, CoreError> {
        self.game(&GameId::steam(appid))
            .map_err(|_| CoreError::not_found(format!("App {appid} is not in your Steam library")))
    }

    fn artifact(&self, id: &ArtifactId) -> Result<ArtifactView, CoreError> {
        self.st()
            .artifacts
            .iter()
            .find(|a| &a.id == id)
            .cloned()
            .ok_or_else(|| CoreError::not_found(format!("No artifact {id} in the catalog")))
    }

    fn prefix_of(&self, t: &PrefixTarget) -> Result<PrefixId, CoreError> {
        let st = self.st();
        let id = match t {
            PrefixTarget::Game(g) => st
                .games
                .iter()
                .find(|x| &x.id == g)
                .filter(|x| x.installed())
                .map(|x| x.prefix.clone())
                .ok_or_else(|| CoreError::not_found(format!("{g} has no prefix")))?,
            PrefixTarget::Prefix(p) => p.clone(),
        };
        if st.prefixes.iter().any(|p| p.id == id) {
            Ok(id)
        } else {
            Err(CoreError::not_found(format!("No prefix {id}")))
        }
    }

    /// Runs a scripted job ([`scripted_job`]).
    fn job<F>(
        &self,
        kind: JobKind,
        label: impl Into<JobLabel>,
        phases: &'static [&'static str],
        finish: F,
    ) -> JobIdDto
    where
        F: Fn(&mut FakeState) -> Result<JobResult, CoreError> + Send + Sync + 'static,
    {
        scripted_job(
            &self.jobs,
            &self.state,
            self.step,
            kind,
            label,
            phases,
            finish,
        )
    }

    /// §7.5 "Concurrency", as the product's `sessions::concurrency`: a Play beyond
    /// `max_gui_sessions` raises the prompt event and fails `conflict`.
    fn concurrency(&self, wanted: Option<GameId>, wanted_title: &str) -> Result<(), CoreError> {
        let (running, running_titles, limit) = {
            let st = self.st();
            let (ids, titles): (Vec<SessionId>, Vec<String>) = st
                .sessions
                .values()
                .filter(|s| !matches!(s.view.state, SessionState::Exited { .. }))
                .map(|s| (s.view.id.clone(), s.view.title.clone()))
                .unzip();
            (ids, titles, st.settings.max_gui_sessions.max(1))
        };
        if running.len() < usize::from(limit) {
            return Ok(());
        }
        let mut detail = vec![format!("max_gui_sessions={limit}")];
        detail.extend(
            running
                .iter()
                .zip(&running_titles)
                .map(|(id, title)| format!("running={id} title={title}")),
        );
        let message = format!(
            "Stop {} and start {wanted_title}?",
            running_titles.join(", ")
        );
        self.bus
            .emit(CoreEvent::Session(SessionEvent::ConcurrencyPrompt {
                running,
                running_titles,
                wanted,
                wanted_title: wanted_title.to_owned(),
                limit,
            }));
        Err(CoreError::conflict(message).with_detail(detail.join("\n")))
    }

    fn start_session(&self, spec: SessionSpec) -> SessionId {
        let (id, stop, tx) = {
            let mut st = self.st();
            let id = SessionId::new(format!("01JC{:022}", st.next_session))
                .unwrap_or_else(|_| unreachable_session_id());
            st.next_session += 1;
            let (tx, _) = watch::channel(None);
            let stop = CancellationToken::new();
            let native_feel = st.m4_sessions.then(m4::native_feel);
            st.sessions.insert(
                id.clone(),
                FakeSession {
                    view: SessionView {
                        id: id.clone(),
                        game: spec.game.clone(),
                        title: spec.title.clone(),
                        state: SessionState::Starting,
                        renderer: spec.renderer.clone(),
                        prefix: spec.prefix.clone(),
                        native_feel,
                    },
                    report: tx.clone(),
                    stop: stop.clone(),
                },
            );
            (id, stop, tx)
        };
        let bus = self.bus.clone();
        let state = self.state.clone();
        let step = self.step;
        let sid = id.clone();
        let edges = self.st().m4_sessions;
        tokio::spawn(async move {
            let set = |s: SessionState| {
                if let Some(x) = lock(&state).sessions.get_mut(&sid) {
                    x.view.state = s.clone();
                }
                bus.emit(CoreEvent::Session(SessionEvent::State {
                    session: sid.clone(),
                    game: spec.game.clone(),
                    state: s,
                }));
            };
            let pause = |n: u32| {
                let stop = stop.clone();
                async move {
                    tokio::select! {
                        _ = stop.cancelled() => false,
                        _ = tokio::time::sleep(step * n) => true,
                    }
                }
            };
            set(SessionState::Starting);
            if let Some((from, to)) = &spec.fallback {
                bus.emit(CoreEvent::Session(SessionEvent::FallbackAdvanced {
                    session: sid.clone(),
                    from: from.clone(),
                    to: to.clone(),
                    reason: m4::FALLBACK_REASON.into(),
                    attempt: Some(1),
                }));
            }
            let mut outcome = spec.outcome.clone();
            let mut game_mode = GameModeState::NotEligible;
            if pause(1).await {
                set(SessionState::WaitingWindow);
                if outcome != Outcome::NoWindow && pause(1).await {
                    if edges {
                        // `m4`: the Game Mode edges on → paused → on, and a frame series whose
                        // later frames are steady (contracts A2).
                        let mode = |game_mode| {
                            bus.emit(CoreEvent::Session(SessionEvent::GameMode {
                                session: sid.clone(),
                                game_mode,
                            }));
                        };
                        let frame = |frames, steady| {
                            bus.emit(CoreEvent::Session(SessionEvent::Frame {
                                session: sid.clone(),
                                p50_milli: 8_330,
                                p99_milli: 16_670,
                                frames: Some(frames),
                                steady: Some(steady),
                            }));
                        };
                        game_mode = GameModeState::On;
                        set(SessionState::Running { game_mode });
                        mode(GameModeState::On);
                        frame(60, false);
                        mode(GameModeState::Paused);
                        set(SessionState::Running {
                            game_mode: GameModeState::Paused,
                        });
                        mode(GameModeState::On);
                        set(SessionState::Running { game_mode });
                        frame(660, true);
                    } else {
                        game_mode = GameModeState::Identified;
                        set(SessionState::Running { game_mode });
                        bus.emit(CoreEvent::Session(SessionEvent::GameMode {
                            session: sid.clone(),
                            game_mode,
                        }));
                        bus.emit(CoreEvent::Session(SessionEvent::Frame {
                            session: sid.clone(),
                            p50_milli: 8_330,
                            p99_milli: 16_670,
                            frames: None,
                            steady: None,
                        }));
                    }
                }
                if !pause(2).await {
                    outcome = Outcome::StoppedByUser;
                }
            } else {
                outcome = Outcome::StoppedByUser;
            }
            if stop.is_cancelled() {
                set(SessionState::Stopping);
            }
            set(SessionState::Exited {
                outcome: outcome.clone(),
            });
            bus.emit(CoreEvent::Session(SessionEvent::Exited {
                session: sid.clone(),
                outcome: outcome.clone(),
            }));
            let elapsed = match outcome {
                Outcome::Crash { .. } => Millis(1_310),
                Outcome::NoWindow => Millis(60_000),
                Outcome::StoppedByUser => Millis(5_020),
                _ => Millis(2_140),
            };
            let program_output = if matches!(outcome, Outcome::CleanExit { .. }) {
                spec.output.clone()
            } else {
                Vec::new()
            };
            // `m4`: the loop's attempts and, once Game Mode came on, A1's measured values.
            let attempts = if edges {
                m4::attempts(spec.fallback.as_ref(), spec.renderer.as_ref(), &outcome)
            } else {
                Vec::new()
            };
            let metrics = if edges && game_mode == GameModeState::On {
                m4::metrics()
            } else {
                wtm_model::OutcomeMetrics::default()
            };
            tx.send_replace(Some(RunReport {
                attempt: attempts
                    .len()
                    .checked_sub(1)
                    .and_then(|n| u8::try_from(n).ok()),
                metrics,
                attempts,
                session: sid.clone(),
                game: spec.game.clone(),
                exe: spec.exe.clone(),
                renderer: spec.renderer.clone(),
                outcome,
                focus: FocusState::Cli,
                game_mode,
                elapsed,
                spawn: Millis(212),
                program_output,
                note: None,
            }));
        });
        id
    }

    fn steam_status_now(&self) -> SteamStatus {
        let st = self.st();
        SteamStatus {
            signed_in: st.signed_in,
            persona: st.signed_in.then(|| PERSONA.to_owned()),
            client_state: st.client_state,
            downloader: DownloaderKind::Steamroom,
            keychain_service: KEYCHAIN_SERVICE.to_owned(),
            library_folders: u32::try_from(st.library_folders.len()).unwrap_or(u32::MAX),
            apps: st
                .games
                .iter()
                .filter_map(|g| {
                    g.id.steam_appid().map(|appid| SteamAppState {
                        appid,
                        state: app_state(g.state),
                        away: None,
                        extra: Vec::new(),
                    })
                })
                .collect(),
        }
    }

    /// `m4`: takes the game's scripted fallback (once) and moves the renderer it lands on to the
    /// head of the chain at the `Learned` layer, with one win.
    fn learn_fallback(&self, id: &GameId) -> Option<(RendererId, RendererId)> {
        let mut st = self.st();
        let (from, to) = st.m4.get_mut(id)?.fallback.take()?;
        if let Some(g) = st.games.iter_mut().find(|g| &g.id == id) {
            g.chain.retain(|(r, _)| r != &to);
            g.chain.insert(0, (to.clone(), Layer::Learned));
        }
        if let Some(m) = st.m4.get_mut(id) {
            m.learned = Some(LearnedView {
                renderer: to.clone(),
                wins: 1,
            });
        }
        Some((from, to))
    }

    fn explain_of(&self, g: &FakeGame) -> EffectiveConfigView {
        let values = m4::explained(g.explained(), self.st().m4.get(&g.id));
        EffectiveConfigView {
            game: g.id.clone(),
            prefix: g.installed().then(|| g.prefix.clone()),
            runtime: Some(aid(SIKARUGIR)),
            chain: chain_view(&g.chain),
            values,
            rejections: g.rejections(),
        }
    }

    fn emit_client_state(&self, state: SteamClientState) {
        self.bus
            .emit(CoreEvent::Steam(SteamEvent::ClientState { state }));
    }

    /// Shows a QR code (`QrChallenge`) and scripts its scan ([`FakeCore::script_signin`]).
    fn begin_signin(&self, refresh: bool) -> QrChallengeDto {
        let challenge = QrChallengeDto {
            svg: "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 29 29\"><rect width=\"29\" height=\"29\" fill=\"#fff\"/><path d=\"M0 0h7v7H0z\"/></svg>".into(),
            expires_in_s: 30,
        };
        self.bus.emit(CoreEvent::Steam(SteamEvent::QrChallenge {
            svg: challenge.svg.clone(),
            expires_in_s: challenge.expires_in_s,
            source: None,
        }));
        self.script_signin(refresh);
        challenge
    }

    /// Emits `SignedIn` three steps after a QR challenge (the "user" scans it), or the decline.
    /// With `refresh` (the app's sign-in, as the product's `signin_begin`) the owned library's
    /// refresh job starts right after.
    fn script_signin(&self, refresh: bool) {
        let state = self.state.clone();
        let bus = self.bus.clone();
        let jobs = self.jobs.clone();
        let step = self.step;
        let declined = self.scenario == Scenario::SigninDeclined;
        tokio::spawn(async move {
            tokio::time::sleep(step * 3).await;
            if declined {
                bus.emit(CoreEvent::Steam(SteamEvent::SignInFailed {
                    reason: "The sign-in was declined on the phone.".to_owned(),
                }));
                return;
            }
            lock(&state).signed_in = true;
            bus.emit(CoreEvent::Steam(SteamEvent::SignedIn {
                persona: PERSONA.to_owned(),
            }));
            if refresh {
                library_refresh_job(&jobs, &state, step);
            }
        });
    }
}

/// Names the release FakeCore's `update_check` finds (contract-changes WP-3.5 CCR-3.5-5).
pub const FAKE_UPDATE_ENV: &str = "WINTOMAC_FAKE_UPDATE";

/// The release `WINTOMAC_FAKE_UPDATE=<version>` names: unset, empty or not a plain version
/// (`[0-9A-Za-z.+-]`, at most 32 characters, starting with a digit) is none. FakeCore does not
/// compare versions: the named one is the newer release. A `-` makes it a candidate. The page is
/// on a reserved `.invalid` host, so nothing real is ever opened for it.
pub(crate) fn fake_update(value: Option<&str>) -> Option<ReleaseInfoDto> {
    let v = value?.trim();
    let plain = !v.is_empty()
        && v.len() <= 32
        && v.starts_with(|c: char| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'));
    plain.then(|| ReleaseInfoDto {
        version: v.to_owned(),
        channel: if v.contains('-') {
            ReleaseChannel::Candidate
        } else {
            ReleaseChannel::Stable
        },
        url: format!("https://releases.wintomac.invalid/v{v}"),
        notes: format!("FakeCore release {v}."),
        published: "2026-11-03".to_owned(),
    })
}

/// A bench case's per-run records (`case[i].results=`).
fn bench_results(case: &str) -> String {
    format!(
        "{FAKE_HOME}/Library/Application Support/wintomac/diag/bench/20261109T090000Z/{case}.json"
    )
}

/// `SessionId::new` on `01JC` + 22 digits cannot fail (26 Crockford characters, first ≤ 7).
fn unreachable_session_id() -> SessionId {
    SessionId::new("01JC0000000000000000000000")
        .unwrap_or_else(|_| unreachable!("a constant ULID of 26 Crockford digits is valid"))
}

struct SessionSpec {
    game: Option<GameId>,
    exe: Option<String>,
    title: String,
    renderer: Option<RendererId>,
    prefix: Option<PrefixId>,
    outcome: Outcome,
    output: Vec<String>,
    /// The loop's switch before the window (`m4`): `FallbackAdvanced { from, to, attempt: 1 }`.
    fallback: Option<(RendererId, RendererId)>,
}

/// The events a finished job implies, so a UI reducing `CoreEvent`s sees the change (the
/// product's: an install and the onboarding announce each artifact, a library refresh the owned
/// titles).
fn follow_up_events(r: &JobResult, st: &FakeState) -> Vec<CoreEvent> {
    use wtm_model::{ArtifactEvent, LibraryEvent};
    let changed = |ids: Vec<GameId>| vec![CoreEvent::Library(LibraryEvent::Changed { ids })];
    let installed = |a: &wtm_model::ArtifactRef| {
        CoreEvent::Artifact(ArtifactEvent::Installed {
            artifact: a.clone(),
        })
    };
    match r {
        JobResult::ArtifactInstall(x) => vec![installed(&x.artifact)],
        JobResult::Onboard(x) => x.installed.iter().map(installed).collect(),
        JobResult::SteamLibrary(_) => changed(
            st.games
                .iter()
                .filter(|g| g.id.store() == "steam")
                .map(|g| g.id.clone())
                .collect(),
        ),
        JobResult::SteamInstall(x) => changed(vec![GameId::steam(x.appid)]),
        JobResult::SteamUninstall(x) => changed(vec![GameId::steam(x.appid)]),
        JobResult::GameAdded(g) => changed(vec![g.id.clone()]),
        JobResult::GameInstalled(x) => changed(vec![x.game.id.clone()]),
        _ => Vec::new(),
    }
}

/// Runs a scripted job: each phase sleeps 4 steps reporting 25/50/75/100 %, then `finish`
/// applies the effect to the state and returns the result, and the events it implies
/// ([`follow_up_events`]) are emitted before the job's end, as the product core does.
fn scripted_job<F>(
    jobs: &JobManager,
    state: &Arc<Mutex<FakeState>>,
    step: Duration,
    kind: JobKind,
    label: impl Into<JobLabel>,
    phases: &'static [&'static str],
    finish: F,
) -> JobIdDto
where
    F: Fn(&mut FakeState) -> Result<JobResult, CoreError> + Send + Sync + 'static,
{
    let state = state.clone();
    let finish = Arc::new(finish);
    let job = jobs.start(&kind, label, move |cx: JobCx| {
        let state = state.clone();
        let finish = finish.clone();
        async move {
            let of = u16::try_from(phases.len()).unwrap_or(u16::MAX);
            for (i, phase) in phases.iter().enumerate() {
                cx.progress
                    .step(u16::try_from(i + 1).unwrap_or(of), of, phase);
                for k in 1..=4u64 {
                    tokio::select! {
                        () = tokio::time::sleep(step) => {}
                        () = cx.cancel.cancelled() => {}
                    }
                    cx.check_cancelled()?;
                    cx.progress.report(Progress {
                        done: Count(k * 25),
                        total: Some(Count(100)),
                        unit: ProgressUnit::Items,
                        phase: (*phase).to_owned(),
                    });
                }
            }
            let (result, events) = {
                let mut st = lock(&state);
                let result = finish(&mut st);
                let events = match &result {
                    Ok(r) => follow_up_events(r, &st),
                    Err(_) => Vec::new(),
                };
                (result, events)
            };
            for e in events {
                cx.events.emit(e);
            }
            result
        }
    });
    JobIdDto { job }
}

/// `steam_library_refresh`'s job (also started by the app's sign-in, as the product's).
fn library_refresh_job(
    jobs: &JobManager,
    state: &Arc<Mutex<FakeState>>,
    step: Duration,
) -> JobIdDto {
    scripted_job(
        jobs,
        state,
        step,
        JobKind::SteamRefreshLibrary,
        "Refreshing the Steam library",
        &["owned", "pics"],
        |st| {
            Ok(JobResult::SteamLibrary(SteamLibraryResult {
                count: count(st.games.iter().filter(|g| g.id.store() == "steam").count()),
            }))
        },
    )
}

fn app_state(s: GameState) -> AppInstallState {
    match s {
        GameState::Installed | GameState::Running | GameState::NeedsAttention => {
            AppInstallState::Installed
        }
        GameState::Installing => AppInstallState::Updating,
        _ => AppInstallState::Absent,
    }
}

fn chain_view(chain: &[(RendererId, Layer)]) -> Vec<ChainStepView> {
    chain
        .iter()
        .map(|(r, l)| ChainStepView {
            renderer: r.clone(),
            vulkan_driver: r
                .as_str()
                .starts_with("dxvk")
                .then(|| rid("moltenvk-1.4.2")),
            layer: l.clone(),
        })
        .collect()
}

fn outcome_for(exe: &str) -> Outcome {
    let name = exe.to_ascii_lowercase();
    if name.contains("crashtest") {
        Outcome::Crash {
            code: -1_073_741_819, // 0xC0000005, access violation
            signature: SignatureId::new("unhandled-page-fault").ok(),
        }
    } else if name.contains("nowindow") {
        Outcome::NoWindow
    } else {
        Outcome::CleanExit { code: 0 }
    }
}

fn exe_title(exe: &str) -> String {
    let file = exe.rsplit('/').next().unwrap_or(exe);
    file.strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file)
        .to_owned()
}

fn matches_filter(g: &FakeGame, f: LibraryFilter) -> bool {
    match f {
        LibraryFilter::Installed => g.installed(),
        LibraryFilter::PlaysWell => matches!(g.rating, Rating::Platinum | Rating::Gold),
        LibraryFilter::Steam => g.id.store() == "steam",
        LibraryFilter::NeedsSteamClient => g.drm.needs_steam_client(),
        LibraryFilter::MacNative => g.summary().mac_native,
        LibraryFilter::LinuxOnly => g.summary().linux_only,
        LibraryFilter::NeedsAttention => g.state == GameState::NeedsAttention,
        LibraryFilter::NeedsLauncher => g.launcher.is_some(),
    }
}

fn steam_filter(g: &FakeGame, f: SteamFilter) -> bool {
    match f {
        SteamFilter::Installed => g.installed(),
        SteamFilter::LinuxOnly => g.summary().linux_only,
        SteamFilter::NeedsLauncher => g.launcher.is_some(),
        SteamFilter::NeedsSteamClient => g.drm.needs_steam_client(),
        SteamFilter::MacNative => g.summary().mac_native,
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[async_trait]
impl CoreApi for FakeCore {
    async fn subscribe(&self, sink: Arc<dyn EventSink>) -> Result<Snapshot, CoreError> {
        self.bus.replace_api_subscriber(sink);
        let sessions = self
            .st()
            .sessions
            .values()
            .map(|s| s.view.clone())
            .collect();
        Ok(Snapshot {
            contract_version: CONTRACT_VERSION,
            jobs: self.jobs.snapshot(),
            sessions,
            steam: Some(self.steam_status_now()),
            // `coreReadOnly` in `m4-readonly` (the job manager keeps it, as the product's).
            notices: self.jobs.notices(),
        })
    }

    async fn app_info(&self) -> Result<AppInfo, CoreError> {
        Ok(AppInfo {
            version: crate::VERSION.to_owned(),
            contract_version: CONTRACT_VERSION,
            build: BuildKind::current(),
            data_kind: DataKindView::Fake,
            fake_core: true,
            // Fixed, so the UI's scripted runs are the same on every Mac.
            macos: wtm_model::MacVersion::new(26, 0, 0),
        })
    }

    async fn doctor(&self, o: DoctorOptions) -> Result<DoctorReport, CoreError> {
        let check = |id: &str, message: &str, failed: bool| DoctorCheck {
            id: id.into(),
            status: if failed {
                CheckStatus::Fail
            } else {
                CheckStatus::Ok
            },
            message: message.into(),
            hint: None,
        };
        let x = self.scenario;
        let st = self.st();
        Ok(DoctorReport {
            checks: vec![
                match x {
                    Scenario::MacosOld => {
                        check("macos", "macOS 14.7 is below the 15.0 floor", true)
                    }
                    _ => check("macos", "macOS 26.1 (25B78) meets the 15.0 floor", false),
                },
                match x {
                    Scenario::RosettaMissing => {
                        check("rosetta", "Rosetta 2 is not installed", true)
                    }
                    _ => check("rosetta", "Rosetta 2 is installed", false),
                },
                match x {
                    Scenario::NotApfs => check("apfs", "The data root is on HFS+", true),
                    _ => check("apfs", "The data root is on APFS", false),
                },
                match x {
                    Scenario::LowSpace => check("space", "900 MiB free, 5.0 GiB reserve", true),
                    _ => check("space", "80.0 GiB free, 5.0 GiB reserve", false),
                },
            ],
            installed: count(
                st.artifacts
                    .iter()
                    .filter(|a| a.state.is_installed())
                    .count(),
            ),
            leaks: Vec::new(),
            staging_leftovers: 0,
            reindexed: o.reindex.then(|| count(st.games.len() + st.prefixes.len())),
            killed: o.kill_leaks.then_some(0),
            shim_registrations: st.shim_registrations.map(|(all, _)| all),
            stale_shim_registrations: st.shim_registrations.map(|(_, stale)| stale),
        })
    }

    async fn settings_get(&self) -> Result<Settings, CoreError> {
        Ok(self.st().settings.clone())
    }

    async fn settings_set(&self, p: SettingsPatch) -> Result<Settings, CoreError> {
        let mut st = self.st();
        let mut s = st.settings.clone();
        p.apply(&mut s).map_err(CoreError::invalid_input)?;
        st.settings = s.clone();
        Ok(s)
    }

    async fn reveal(&self, p: PathRef) -> Result<(), CoreError> {
        if p.0.starts_with("fake:") {
            Ok(())
        } else {
            Err(CoreError::not_found(format!("Unknown location {p}")))
        }
    }

    /// Opens nothing: FakeCore never starts a browser.
    async fn open_known_page(&self, _page: KnownPage) -> Result<(), CoreError> {
        Ok(())
    }

    /// Opens nothing: FakeCore never asks macOS for Rosetta.
    async fn rosetta_install(&self) -> Result<(), CoreError> {
        Ok(())
    }

    /// A fixed answer: the command is ready, the user link not made yet (touches no disk).
    async fn cli_link_status(&self) -> Result<CliLinkView, CoreError> {
        Ok(fake_cli_link(false))
    }

    /// Pretends to make the user link (touches no disk).
    async fn cli_link_install(&self) -> Result<CliLinkView, CoreError> {
        Ok(fake_cli_link(true))
    }

    async fn artifacts_list(&self) -> Result<Vec<ArtifactView>, CoreError> {
        Ok(self.st().artifacts.clone())
    }

    async fn artifact_install(&self, id: ArtifactId, refetch: bool) -> Result<JobIdDto, CoreError> {
        let a = self.artifact(&id)?;
        let label = JobLabel::new(
            format!("Installing {id}"),
            format!("Installing {}", artifact_title(&id)),
        );
        let scenario = self.scenario;
        Ok(self.job(
            JobKind::InstallArtifact(id.clone()),
            label,
            &["fetch", "verify", "extract"],
            move |st| {
                if let Some(e) = scenario.install_error() {
                    return Err(e);
                }
                let already = a.state.is_installed() && !refetch;
                if let Some(x) = st.artifacts.iter_mut().find(|x| x.id == a.id) {
                    x.state = ArtifactState::Installed;
                }
                Ok(JobResult::ArtifactInstall(ArtifactInstallResult {
                    artifact: artifact_ref(&a),
                    fetched: if already {
                        Bytes::ZERO
                    } else {
                        a.size.unwrap_or(Bytes::ZERO)
                    },
                    already_installed: already,
                    elapsed: Millis(if already { 40 } else { 7_250 }),
                }))
            },
        ))
    }

    async fn onboard(&self) -> Result<JobIdDto, CoreError> {
        let scenario = self.scenario;
        Ok(self.job(
            JobKind::Onboard,
            "Installing the game engine",
            &["download", "template", "canaries"],
            move |st| {
                if let Some(e) = scenario.install_error() {
                    return Err(e);
                }
                let mut installed = Vec::new();
                for a in st.artifacts.iter_mut().filter(|a| a.onboarding) {
                    a.state = ArtifactState::Installed;
                    installed.push(artifact_ref(a));
                }
                Ok(JobResult::Onboard(OnboardResult {
                    fetched: Bytes::from_mib(470),
                    download: Millis(14_000),
                    template: "tmpl-67e29fb3-r2"
                        .parse()
                        .map_err(|e: wtm_model::IdError| CoreError::internal(e.to_string()))?,
                    canaries_passed: 5,
                    canaries_run: 5,
                    elapsed: Millis(115_000),
                    installed,
                }))
            },
        ))
    }

    async fn artifact_verify(&self, id: ArtifactId) -> Result<JobIdDto, CoreError> {
        let a = self.artifact(&id)?;
        if !a.state.is_installed() {
            return Err(CoreError::conflict(format!("{id} is not installed")));
        }
        Ok(self.job(
            JobKind::VerifyArtifact(id.clone()),
            JobLabel::new(
                format!("Verifying {id}"),
                format!("Verifying {}", artifact_title(&id)),
            ),
            &["verify"],
            |_st| {
                Ok(JobResult::Verify(VerifyResult {
                    checked: 1,
                    bad: Vec::new(),
                }))
            },
        ))
    }

    async fn artifacts_verify_all(&self) -> Result<JobIdDto, CoreError> {
        if !self.st().artifacts.iter().any(|a| a.state.is_installed()) {
            return Err(CoreError::not_found("No artifact is installed"));
        }
        Ok(self.job(
            JobKind::VerifyAll,
            "Verifying all artifacts",
            &["verify"],
            |st| {
                Ok(JobResult::Verify(VerifyResult {
                    checked: count(
                        st.artifacts
                            .iter()
                            .filter(|a| a.state.is_installed())
                            .count(),
                    ),
                    bad: Vec::new(),
                }))
            },
        ))
    }

    async fn artifacts_import_local(&self, dir: String) -> Result<JobIdDto, CoreError> {
        let path = wtm_model::UnixPath::new(dir.as_str())?;
        Ok(self.job(
            JobKind::ImportLocal(path),
            JobLabel::new(
                format!("Importing archives from {dir}"),
                "Importing downloaded files",
            ),
            &["hash", "verify", "extract"],
            |st| {
                // The fake "downloads" folder holds every catalog archive plus one stray file.
                let mut imported = Vec::new();
                let mut skipped = 0;
                for a in &mut st.artifacts {
                    match a.state {
                        ArtifactState::Available => {
                            a.state = ArtifactState::Installed;
                            imported.push(artifact_ref(a));
                        }
                        ArtifactState::Installed => skipped += 1,
                        _ => {}
                    }
                }
                Ok(JobResult::ImportLocal(ImportLocalResult {
                    imported,
                    skipped,
                    unknown: 1,
                    installed: count(
                        st.artifacts
                            .iter()
                            .filter(|a| a.state.is_installed())
                            .count(),
                    ),
                    elapsed: Millis(31_800),
                }))
            },
        ))
    }

    async fn artifact_uninstall_preview(
        &self,
        id: ArtifactId,
    ) -> Result<UninstallPreview, CoreError> {
        let a = self.artifact(&id)?;
        let st = self.st();
        let mut items = vec![PreviewItem {
            kind: PreviewItemKind::Artifact,
            label: id.to_string(),
            size: a.size.unwrap_or(Bytes::ZERO),
            keep: false,
        }];
        let mut blockers = Vec::new();
        if a.kind == ArtifactKind::Runtime {
            for p in st.prefixes.iter().filter(|p| p.runtime == id) {
                items.push(PreviewItem {
                    kind: if p.role == PrefixRoleView::Template {
                        PreviewItemKind::Template
                    } else {
                        PreviewItemKind::Prefix
                    },
                    label: p.id.to_string(),
                    size: p.size,
                    keep: true,
                });
            }
            if a.referents > 0 {
                blockers.push(format!("Used by {} prefixes and templates", a.referents));
            }
        }
        let total = items
            .iter()
            .filter(|i| !i.keep)
            .fold(Bytes::ZERO, |t, i| t.saturating_add(i.size));
        Ok(UninstallPreview {
            items,
            total,
            blockers,
        })
    }

    async fn artifact_uninstall(&self, id: ArtifactId) -> Result<JobIdDto, CoreError> {
        let a = self.artifact(&id)?;
        if a.referents > 0 {
            return Err(CoreError::conflict(format!(
                "{id} is used by {} prefixes and templates",
                a.referents
            )));
        }
        if !a.state.is_installed() {
            return Err(CoreError::conflict(format!("{id} is not installed")));
        }
        Ok(self.job(
            JobKind::UninstallArtifact(id.clone()),
            JobLabel::new(
                format!("Removing {id}"),
                format!("Removing {}", artifact_title(&id)),
            ),
            &["remove"],
            move |st| {
                if let Some(x) = st.artifacts.iter_mut().find(|x| x.id == a.id) {
                    x.state = ArtifactState::Available;
                }
                Ok(JobResult::Removal(RemovalResult {
                    removed: 1,
                    freed: a.size.unwrap_or(Bytes::ZERO),
                }))
            },
        ))
    }

    async fn experimental_set(&self, enabled: bool) -> Result<(), CoreError> {
        self.st().settings.experimental_renderers = enabled;
        Ok(())
    }

    async fn d3dmetal_detect(&self) -> Result<Option<DmgCandidate>, CoreError> {
        Ok(Some(DmgCandidate {
            path: format!("{FAKE_HOME}/Downloads/Evaluation_environment_for_Windows_games_3.0.dmg"),
            name: "Evaluation_environment_for_Windows_games_3.0.dmg".into(),
            size: Bytes::from_mib(1_010),
        }))
    }

    async fn d3dmetal_import(&self, dmg: String) -> Result<JobIdDto, CoreError> {
        if !dmg.ends_with(".dmg") {
            return Err(CoreError::invalid_input(
                "Pick the GPTK .dmg you downloaded",
            ));
        }
        let path = wtm_model::UnixPath::new(dmg.as_str())?;
        Ok(self.job(
            JobKind::ImportGptk(path),
            "Importing D3DMetal",
            &["mount", "check", "copy"],
            |st| {
                st.d3dmetal = Some("3.0".into());
                Ok(JobResult::D3dMetalImport(D3dMetalImportResult {
                    version: "3.0".into(),
                    renderer: rid("d3dmetal-3.0"),
                }))
            },
        ))
    }

    async fn d3dmetal_status(&self) -> Result<D3dMetalStatus, CoreError> {
        let version = self.st().d3dmetal.clone();
        Ok(D3dMetalStatus {
            imported: version.is_some(),
            renderer: version.as_ref().map(|v| rid(&format!("d3dmetal-{v}"))),
            candidate: if version.is_some() {
                None
            } else {
                self.d3dmetal_detect().await?
            },
            version,
        })
    }

    async fn template_build(
        &self,
        runtime: ArtifactId,
        rebuild: bool,
    ) -> Result<JobIdDto, CoreError> {
        let a = self.artifact(&runtime)?;
        if a.kind != ArtifactKind::Runtime {
            return Err(CoreError::invalid_input(format!(
                "{runtime} is not a runtime"
            )));
        }
        if !a.state.is_installed() {
            return Err(CoreError::conflict(format!(
                "{runtime} is not installed; install it on the Engines page"
            ))
            .with_detail(format!("run `jmac artifacts install {runtime}`")));
        }
        let artifact = artifact_ref(&a);
        Ok(self.job(
            JobKind::BuildTemplate(artifact),
            JobLabel::new(
                format!("Building the template for {runtime}"),
                format!("Preparing {}", artifact_title(&runtime)),
            ),
            &["wineboot", "fixups", "canaries"],
            move |_st| {
                Ok(JobResult::Template(TemplateResult {
                    template: template(),
                    runtime: runtime.clone(),
                    ready: true,
                    reused: !rebuild,
                    canaries_passed: if rebuild { 5 } else { 0 },
                    canaries_failed: 0,
                    elapsed: Millis(if rebuild { 28_400 } else { 120 }),
                }))
            },
        ))
    }

    async fn prefix_create(&self, r: PrefixCreateRequest) -> Result<JobIdDto, CoreError> {
        if let Some(rt) = &r.runtime {
            let a = self.artifact(rt)?;
            if a.kind != ArtifactKind::Runtime || !a.state.is_installed() {
                return Err(CoreError::conflict(format!(
                    "{rt} is not an installed runtime"
                )));
            }
        }
        let (prefix, game, role, kind) = match &r.target {
            PrefixCreateTarget::Game(id) => {
                let g = self.game(id)?;
                (
                    g.prefix.clone(),
                    Some(id.clone()),
                    PrefixRoleView::Game,
                    JobKind::CreatePrefix(id.clone()),
                )
            }
            PrefixCreateTarget::Scratch(name) => {
                let p = PrefixId::scratch(&slug(name), RT8)?;
                (
                    p,
                    None,
                    PrefixRoleView::Scratch,
                    JobKind::CreateScratchPrefix {
                        name: name.clone(),
                        runtime: r.runtime.clone(),
                    },
                )
            }
        };
        if self.st().prefixes.iter().any(|p| p.id == prefix) {
            return Err(CoreError::conflict(format!(
                "Prefix {prefix} exists already"
            )));
        }
        Ok(self.job(
            kind,
            JobLabel::new(format!("Creating {prefix}"), "Preparing a game's settings"),
            &["clone"],
            move |st| {
                st.prefixes.push(PrefixView {
                    id: prefix.clone(),
                    role,
                    game: game.clone(),
                    runtime: aid(SIKARUGIR),
                    template: Some(template()),
                    sync: SyncMode::Msync,
                    size: Bytes::from_mib(1),
                });
                Ok(JobResult::PrefixCreated(PrefixCreated {
                    prefix: prefix.clone(),
                    runtime: aid(SIKARUGIR),
                    template: template(),
                    elapsed: Millis(180),
                }))
            },
        ))
    }

    async fn prefixes_list(&self) -> Result<Vec<PrefixView>, CoreError> {
        Ok(self.st().prefixes.clone())
    }

    async fn prefix_snapshot(&self, t: PrefixTarget) -> Result<JobIdDto, CoreError> {
        let prefix = self.prefix_of(&t)?;
        let kind = JobKind::SnapshotPrefix(prefix.clone());
        Ok(self.job(
            kind,
            JobLabel::new(format!("Snapshot of {prefix}"), "Saving a restore point"),
            &["clone"],
            move |st| {
                st.snapshot_counter += 1;
                let id = format!("20261102T0900{:02}Z", st.snapshot_counter);
                st.snapshots.entry(prefix.clone()).or_default().insert(
                    0,
                    SnapshotView {
                        id: id.clone(),
                        created: format!("2026-11-02T09:00:{:02}Z", st.snapshot_counter),
                        size: Bytes::ZERO,
                        last_good: false,
                    },
                );
                Ok(JobResult::PrefixChanged(PrefixChanged {
                    prefix: prefix.clone(),
                    action: PrefixAction::Snapshot,
                    snapshot: Some(id),
                    kept_saves: true,
                }))
            },
        ))
    }

    async fn snapshots_list(&self, t: PrefixTarget) -> Result<Vec<SnapshotView>, CoreError> {
        let prefix = self.prefix_of(&t)?;
        Ok(self
            .st()
            .snapshots
            .get(&prefix)
            .cloned()
            .unwrap_or_default())
    }

    async fn prefix_rollback(
        &self,
        t: PrefixTarget,
        snapshot: String,
    ) -> Result<JobIdDto, CoreError> {
        let prefix = self.prefix_of(&t)?;
        let known = self
            .st()
            .snapshots
            .get(&prefix)
            .is_some_and(|v| v.iter().any(|s| s.id == snapshot));
        if !known {
            return Err(CoreError::not_found(format!(
                "{prefix} has no snapshot {snapshot}"
            )));
        }
        let kind = JobKind::RollbackPrefix(prefix.clone(), snapshot.clone());
        Ok(self.job(
            kind,
            JobLabel::new(
                format!("Rolling back {prefix}"),
                "Restoring a restore point",
            ),
            &["restore"],
            move |_st| {
                Ok(JobResult::PrefixChanged(PrefixChanged {
                    prefix: prefix.clone(),
                    action: PrefixAction::Rollback,
                    snapshot: Some(snapshot.clone()),
                    kept_saves: true,
                }))
            },
        ))
    }

    async fn prefix_reset(&self, t: PrefixTarget, keep_saves: bool) -> Result<JobIdDto, CoreError> {
        let prefix = self.prefix_of(&t)?;
        let reset = if keep_saves {
            wtm_model::ResetKind::KeepSaves
        } else {
            wtm_model::ResetKind::Full
        };
        Ok(self.job(
            JobKind::ResetPrefix(prefix.clone(), reset),
            JobLabel::new(format!("Resetting {prefix}"), "Resetting a game's settings"),
            &["snapshot", "clone"],
            move |_st| {
                Ok(JobResult::PrefixChanged(PrefixChanged {
                    prefix: prefix.clone(),
                    action: PrefixAction::Reset,
                    snapshot: None,
                    kept_saves: keep_saves,
                }))
            },
        ))
    }

    async fn prefix_delete(
        &self,
        t: PrefixTarget,
        keep_saves: bool,
    ) -> Result<JobIdDto, CoreError> {
        let prefix = self.prefix_of(&t)?;
        if matches!(
            self.st()
                .prefixes
                .iter()
                .find(|p| p.id == prefix)
                .map(|p| p.role),
            Some(PrefixRoleView::Template | PrefixRoleView::Steam)
        ) {
            return Err(CoreError::conflict(format!(
                "{prefix} is not a game or scratch prefix"
            )));
        }
        Ok(self.job(
            JobKind::DeletePrefix {
                prefix: prefix.clone(),
                keep_saves,
            },
            JobLabel::new(format!("Deleting {prefix}"), "Deleting a game's settings"),
            &["delete"],
            move |st| {
                st.prefixes.retain(|p| p.id != prefix);
                Ok(JobResult::PrefixChanged(PrefixChanged {
                    prefix: prefix.clone(),
                    action: PrefixAction::Delete,
                    snapshot: None,
                    kept_saves: keep_saves,
                }))
            },
        ))
    }

    async fn games_list(&self, q: GameQuery) -> Result<GamePage, CoreError> {
        let st = self.st();
        let needle = q.search.as_deref().map(str::to_lowercase);
        let all: Vec<GameSummary> = st
            .games
            .iter()
            .filter(|g| {
                needle
                    .as_deref()
                    .is_none_or(|n| g.title.to_lowercase().contains(n))
            })
            .filter(|g| q.filters.iter().all(|f| matches_filter(g, *f)))
            .map(|g| m4::summary(g, self.scenario == Scenario::M4, st.m4.get(&g.id)))
            .collect();
        let total = count(all.len());
        let take = if q.limit == 0 {
            usize::MAX
        } else {
            q.limit as usize
        };
        Ok(GamePage {
            games: all.into_iter().skip(q.offset as usize).take(take).collect(),
            total,
            offset: q.offset,
        })
    }

    async fn game_get(&self, id: GameId) -> Result<GameDetail, CoreError> {
        let g = self.game(&id)?;
        let m = self.st().m4.get(&id).cloned();
        let files_deletable = self.st().installer_games.contains(&id);
        let d = GameDetail {
            summary: m4::summary(&g, self.scenario == Scenario::M4, m.as_ref()),
            builds: builds(&g),
            scan: g.installed().then(|| g.scan(false)),
            prefix: g.installed().then(|| g.prefix.clone()),
            chain: g.chain.iter().map(|(r, _)| r.clone()).collect(),
            game_mode: g.installed().then_some(GameModeState::On),
            cloud: g.cloud(),
            steam_launch: steam_launch(&g),
            flags: g.flags.clone(),
            last_session: None,
            install_dir: g
                .installed()
                .then(|| PathRef(format!("fake:install/{}", g.id))),
            verify_offered: false,
            flag_views: Vec::new(),
            staleness: None,
            attention: None,
            learned: None,
            launch_variants: Vec::new(),
            steam_route: false,
            steam_prefix: g.installed() && g.prefix.kind() == wtm_model::PrefixIdKind::Steam,
            other_copies: Vec::new(),
            files_deletable,
        };
        Ok(m4::detail(d, m.as_ref()))
    }

    /// FakeCore touches no disk: the app generates its pictures.
    async fn art_file(&self, _game: GameId, _kind: ArtKind) -> Result<Option<ArtFile>, CoreError> {
        Ok(None)
    }

    async fn game_add_local(&self, r: AddLocalGame) -> Result<GameSummary, CoreError> {
        if !r.exe.to_ascii_lowercase().ends_with(".exe") {
            return Err(CoreError::invalid_input("Pick a Windows program (.exe)"));
        }
        let mut st = self.st();
        let id = local_id(st.next_local);
        st.next_local += 1;
        let title = r.title.clone().unwrap_or_else(|| exe_title(&r.exe));
        let (chain, api, bitness) = exe_profile(&r.exe);
        let g = FakeGame {
            id,
            prefix: data::game_prefix(&title),
            title,
            state: GameState::Installed,
            rating: Rating::Untested,
            chain: chain.iter().map(|c| (rid(c), Layer::Global)).collect(),
            drm: wtm_model::DrmKind::None,
            api,
            bitness,
            engine: None,
            platforms: vec![wtm_model::Platform::Windows],
            flags: Vec::new(),
            launcher: None,
            redists: Vec::new(),
            recipe: None,
        };
        let summary = g.summary();
        st.games.push(g);
        drop(st);
        self.bus
            .emit(CoreEvent::Library(wtm_model::LibraryEvent::Changed {
                ids: vec![summary.id.clone()],
            }));
        Ok(summary)
    }

    /// An `.msi` is an MSI package, any other `.exe` an Inno Setup installer; the game lands in
    /// `C:\\Program Files\\<title>` of its new prefix (M4 contracts E7).
    async fn game_run_installer(
        &self,
        path: String,
        o: InstallerOptions,
    ) -> Result<JobIdDto, CoreError> {
        let lower = path.to_ascii_lowercase();
        let installer_kind = if lower.ends_with(".msi") {
            InstallerKind::Msi
        } else if lower.ends_with(".exe") {
            InstallerKind::Inno
        } else {
            return Err(CoreError::invalid_input(
                "Pick a Windows installer (.exe or .msi)",
            ));
        };
        let title = match o.title {
            Some(t) if !t.trim().is_empty() => t.trim().to_owned(),
            _ => exe_title(&path)
                .trim_end_matches("_setup")
                .trim_end_matches("-setup")
                .to_owned(),
        };
        let installer = wtm_model::UnixPath::new(path.as_str())?;
        Ok(self.job(
            JobKind::RunInstaller(installer),
            format!("Running the installer {}", exe_title(&path)),
            &["prefix", "installer", "scan"],
            move |st| {
                let id = local_id(st.next_local);
                st.next_local += 1;
                let g = FakeGame {
                    id,
                    prefix: data::game_prefix(&title),
                    title: title.clone(),
                    state: GameState::Installed,
                    rating: Rating::Untested,
                    chain: vec![(rid("dxmt-0.80"), Layer::Global)],
                    drm: wtm_model::DrmKind::None,
                    api: wtm_model::GfxApi::D3d11,
                    bitness: wtm_model::Bitness::X64,
                    engine: None,
                    platforms: vec![wtm_model::Platform::Windows],
                    flags: Vec::new(),
                    launcher: None,
                    redists: Vec::new(),
                    recipe: None,
                };
                let summary = g.summary();
                let prefix = g.prefix.clone();
                let exe = wtm_model::UnixPath::new(format!(
                    "{FAKE_HOME}/Library/Application Support/wintomac/prefixes/{prefix}/pfx/drive_c/Program Files/{title}/{}.exe",
                    slug(&title)
                ))?;
                st.installer_games.insert(g.id.clone());
                st.games.push(g);
                Ok(JobResult::GameInstalled(InstallFromResult {
                    game: summary,
                    exe,
                    prefix,
                    installer_kind,
                }))
            },
        ))
    }

    async fn game_scan(&self, id: GameId) -> Result<JobIdDto, CoreError> {
        let g = self.game(&id)?;
        if !g.installed() {
            return Err(CoreError::conflict(format!(
                "{} is not installed, so there is nothing to scan yet",
                g.title
            ))
            .with_detail(format!("{id}: use `steam scan --manifest-only`")));
        }
        Ok(self.job(
            JobKind::ScanGame(id.clone()),
            format!("Scanning {}", g.title),
            &["scan"],
            move |_st| Ok(JobResult::Scan(g.scan(false))),
        ))
    }

    async fn game_explain(&self, id: GameId) -> Result<EffectiveConfigView, CoreError> {
        let g = self.game(&id)?;
        Ok(self.explain_of(&g))
    }

    async fn game_overrides_set(
        &self,
        id: GameId,
        o: UserOverridesDto,
    ) -> Result<EffectiveConfigView, CoreError> {
        let g = {
            let mut st = self.st();
            let g = st
                .games
                .iter_mut()
                .find(|g| g.id == id)
                .ok_or_else(|| CoreError::not_found(format!("No game {id} in the library")))?;
            if let Some(chain) = &o.chain {
                if chain.is_empty() {
                    return Err(CoreError::invalid_input(
                        "The graphics chain cannot be empty",
                    ));
                }
                g.chain = chain.iter().map(|r| (r.clone(), Layer::User)).collect();
            }
            let g = g.clone();
            st.overrides.insert(id.clone(), UserOverridesView::from(&o));
            g
        };
        Ok(self.explain_of(&g))
    }

    async fn game_overrides_get(&self, id: GameId) -> Result<UserOverridesView, CoreError> {
        self.game(&id)?;
        Ok(self.st().overrides.get(&id).cloned().unwrap_or_default())
    }

    async fn game_reset_learned(&self, id: GameId) -> Result<(), CoreError> {
        self.game(&id).map(|_| ())
    }

    async fn game_warm(&self, id: GameId) -> Result<(), CoreError> {
        let g = self.game(&id)?;
        if g.installed() {
            Ok(())
        } else {
            Err(CoreError::conflict(format!("{id} is not installed")))
        }
    }

    async fn game_remove(&self, id: GameId, delete_files: bool) -> Result<JobIdDto, CoreError> {
        let g = self.game(&id)?;
        // The product's rule: only an installer's files are wintomac's to delete.
        if delete_files && g.id.store() == "local" && !self.st().installer_games.contains(&id) {
            return Err(CoreError::invalid_input(format!(
                "{id}'s files were picked by you and stay where they are; remove it without --delete-files"
            )));
        }
        Ok(self.job(
            JobKind::RemoveGame {
                game: id.clone(),
                delete_files,
            },
            format!("Removing {}", g.title),
            &["remove"],
            move |st| {
                if g.id.store() == "local" {
                    st.games.retain(|x| x.id != g.id);
                    st.installer_games.remove(&g.id);
                } else if let Some(x) = st.games.iter_mut().find(|x| x.id == g.id) {
                    x.state = GameState::NotInstalled;
                }
                Ok(JobResult::Removal(RemovalResult {
                    removed: 1,
                    freed: if delete_files {
                        Bytes::from_mib(812)
                    } else {
                        Bytes::from_mib(41)
                    },
                }))
            },
        ))
    }

    async fn plan(&self, r: PlanRequest) -> Result<PlanView, CoreError> {
        let (game, exe, prefix, mut chain, values, rejections, hash_key) = match &r.target {
            PlanTarget::Game(id) => {
                let g = self.game(id)?;
                let values = m4::explained(g.explained(), self.st().m4.get(id));
                (
                    Some(id.clone()),
                    None,
                    Some(g.prefix.clone()),
                    g.chain.clone(),
                    values,
                    g.rejections(),
                    id.to_string(),
                )
            }
            PlanTarget::Exe(path) => {
                let (chain, api, _) = exe_profile(path);
                let chain: Vec<(RendererId, Layer)> =
                    chain.iter().map(|c| (rid(c), Layer::Global)).collect();
                let g = FakeGame {
                    id: local_id(0),
                    title: exe_title(path),
                    state: GameState::Installed,
                    rating: Rating::Untested,
                    chain: chain.clone(),
                    drm: wtm_model::DrmKind::None,
                    api,
                    bitness: wtm_model::Bitness::X64,
                    engine: None,
                    prefix: data::game_prefix(&exe_title(path)),
                    platforms: Vec::new(),
                    flags: Vec::new(),
                    launcher: None,
                    redists: Vec::new(),
                    recipe: None,
                };
                (
                    None,
                    Some(path.clone()),
                    Some(PrefixId::scratch("exe", RT8)?),
                    chain,
                    g.explained(),
                    g.rejections(),
                    path.clone(),
                )
            }
        };
        if let Some(head) = &r.renderer {
            chain.retain(|(c, _)| c != head);
            chain.insert(0, (head.clone(), Layer::User));
        }
        if chain.is_empty() {
            return Err(CoreError::unsupported(
                "No renderer can run this game (Linux-only)",
            ));
        }
        Ok(PlanView {
            game,
            exe,
            prefix,
            runtime: aid(SIKARUGIR),
            lane: "cx".into(),
            launch_model: "direct-shim".into(),
            sync: SyncMode::Msync,
            chain: chain_view(&chain),
            values,
            rejections,
            inputs_hash: fake_hash(&format!("{hash_key}|{:?}", r.renderer)),
        })
    }

    async fn game_play(&self, id: GameId, o: PlayOptions) -> Result<SessionIdDto, CoreError> {
        let g = self.game(&id)?;
        if !g.installed() {
            return Err(CoreError::conflict(format!("{} is not installed", g.title)));
        }
        if let Some(l) = &g.launcher {
            return Err(CoreError::needs_user_action(format!(
                "{} needs the {l} launcher",
                g.title
            )));
        }
        self.concurrency(Some(id.clone()), &g.title)?;
        // `m4`: the first Play falls back once, then the game plays on the learned order.
        let fallback = match o.renderer {
            Some(_) => None,
            None => self.learn_fallback(&id),
        };
        let renderer = o.renderer.or_else(|| {
            fallback
                .as_ref()
                .map(|(_, to)| to.clone())
                .or_else(|| g.chain.first().map(|(r, _)| r.clone()))
        });
        let session = self.start_session(SessionSpec {
            game: Some(id),
            exe: None,
            title: g.title.clone(),
            renderer,
            prefix: Some(g.prefix.clone()),
            outcome: Outcome::CleanExit { code: 0 },
            output: Vec::new(),
            fallback,
        });
        Ok(SessionIdDto { session })
    }

    async fn run(&self, r: RunRequest) -> Result<SessionIdDto, CoreError> {
        match r.target {
            PlanTarget::Game(id) => {
                let o = PlayOptions {
                    renderer: r.renderer,
                    diagnostics: r.diagnostics,
                    args: r.args,
                };
                self.game_play(id, o).await
            }
            PlanTarget::Exe(path) => {
                let (chain, _, _) = exe_profile(&path);
                let renderer = r.renderer.or_else(|| chain.first().map(|c| rid(c)));
                let prefix = match r.prefix {
                    Some(p) => p,
                    None => PrefixId::scratch("exe", RT8)?,
                };
                self.concurrency(None, &exe_title(&path))?;
                let session = self.start_session(SessionSpec {
                    game: None,
                    exe: Some(path.clone()),
                    title: exe_title(&path),
                    renderer,
                    prefix: Some(prefix),
                    outcome: outcome_for(&path),
                    output: exe_output(&path),
                    fallback: None,
                });
                Ok(SessionIdDto { session })
            }
        }
    }

    async fn session_wait(&self, id: SessionId) -> Result<RunReport, CoreError> {
        let mut rx = self
            .st()
            .sessions
            .get(&id)
            .map(|s| s.report.subscribe())
            .ok_or_else(|| CoreError::not_found(format!("No session {id}")))?;
        let r = rx
            .wait_for(Option::is_some)
            .await
            .map_err(|_| CoreError::internal(format!("Session {id} vanished")))?;
        r.clone()
            .ok_or_else(|| CoreError::internal(format!("Session {id} has no outcome")))
    }

    async fn sessions_list(&self) -> Result<Vec<SessionView>, CoreError> {
        Ok(self
            .st()
            .sessions
            .values()
            .map(|s| s.view.clone())
            .collect())
    }

    async fn session_frames(
        &self,
        session: SessionId,
        max_points: u32,
    ) -> Result<FrameSeries, CoreError> {
        if max_points == 0 {
            return Err(CoreError::invalid_input(
                "Ask for at least one frame point.",
            ));
        }
        let st = self.st();
        let s = st
            .sessions
            .get(&session)
            .ok_or_else(|| CoreError::not_found(format!("No session {session}")))?;
        let ran = !matches!(
            &s.view.state,
            SessionState::Warming
                | SessionState::Starting
                | SessionState::WaitingWindow
                | SessionState::Exited {
                    outcome: Outcome::NoWindow
                }
        );
        Ok(m4::frame_series(
            session.clone(),
            st.m4_sessions,
            ran,
            max_points,
        ))
    }

    async fn session_stop(&self, id: SessionId, _mode: StopModeDto) -> Result<(), CoreError> {
        let st = self.st();
        let s = st
            .sessions
            .get(&id)
            .ok_or_else(|| CoreError::not_found(format!("No session {id}")))?;
        if matches!(s.view.state, SessionState::Exited { .. }) {
            return Err(CoreError::conflict(format!("Session {id} has ended")));
        }
        s.stop.cancel();
        Ok(())
    }

    async fn session_log_tail(
        &self,
        id: SessionId,
        sink: Arc<dyn LogSink>,
    ) -> Result<(), CoreError> {
        if !self.st().sessions.contains_key(&id) {
            return Err(CoreError::not_found(format!("No session {id}")));
        }
        let lines = [
            (LogStream::Wintomac, "plan: dxmt-0.80 (recipe)"),
            (LogStream::Wineserver, "wineserver: msync enabled"),
            (LogStream::Wine, "Metal HUD enabled"),
        ];
        for (seq, (stream, text)) in (1u32..).zip(lines) {
            sink.line(LogLine {
                seq,
                stream,
                text: text.into(),
            });
        }
        Ok(())
    }

    async fn steam_signin_begin(&self) -> Result<QrChallengeDto, CoreError> {
        Ok(self.begin_signin(true))
    }

    async fn steam_signin_cancel(&self) -> Result<(), CoreError> {
        Ok(())
    }

    async fn steam_signin_wait(&self, timeout_s: Option<u32>) -> Result<SteamStatus, CoreError> {
        if !self.st().signed_in {
            // The CLI's sign-in: no refresh, as the product's `signin_wait`.
            self.begin_signin(false);
            let limit = Duration::from_secs(u64::from(timeout_s.unwrap_or(300)));
            let step = self.step.max(Duration::from_millis(1));
            let wait = async {
                while !self.st().signed_in {
                    tokio::time::sleep(step).await;
                }
            };
            tokio::time::timeout(limit, wait)
                .await
                .map_err(|_| CoreError::timeout("Nobody scanned the QR code in time"))?;
        }
        Ok(self.steam_status_now())
    }

    async fn steam_qr_probe(&self) -> Result<QrProbe, CoreError> {
        Ok(QrProbe {
            challenge_url_host: "s.team".into(),
            expires_in_s: 30,
        })
    }

    async fn steam_signout(&self, delete_client_prefix: bool) -> Result<(), CoreError> {
        {
            let mut st = self.st();
            st.signed_in = false;
            if delete_client_prefix {
                st.client_state = SteamClientState::Absent;
            }
        }
        self.bus.emit(CoreEvent::Steam(SteamEvent::SignedOut));
        if delete_client_prefix {
            self.emit_client_state(SteamClientState::Absent);
        }
        Ok(())
    }

    async fn steam_status(&self) -> Result<SteamStatus, CoreError> {
        Ok(self.steam_status_now())
    }

    async fn steam_library(&self, q: SteamLibraryQuery) -> Result<SteamLibraryView, CoreError> {
        if !self.st().signed_in {
            return Err(
                CoreError::needs_user_action("Sign in to Steam first, on the Steam page")
                    .with_detail("`jmac steam signin`"),
            );
        }
        let apps = self
            .st()
            .games
            .iter()
            .filter(|g| q.filter.is_none_or(|f| steam_filter(g, f)))
            .filter_map(|g| {
                g.id.steam_appid().map(|appid| {
                    let s = g.summary();
                    OwnedAppView {
                        appid,
                        title: g.title.clone(),
                        state: app_state(g.state),
                        platforms: g.platforms.clone(),
                        class: Some(if s.mac_native {
                            wtm_model::Platform::MacOs
                        } else if s.linux_only {
                            wtm_model::Platform::Linux
                        } else {
                            wtm_model::Platform::Windows
                        }),
                        launcher: g.launcher.clone(),
                    }
                })
            })
            .collect();
        Ok(SteamLibraryView {
            apps,
            compare: None,
        })
    }

    async fn steam_library_refresh(&self) -> Result<JobIdDto, CoreError> {
        if !self.st().signed_in {
            return Err(
                CoreError::needs_user_action("Sign in to Steam first, on the Steam page")
                    .with_detail("`jmac steam signin`"),
            );
        }
        Ok(library_refresh_job(&self.jobs, &self.state, self.step))
    }

    async fn steam_install(&self, appid: u32, o: InstallOptions) -> Result<JobIdDto, CoreError> {
        let g = self.steam_game(appid)?;
        if g.summary().linux_only {
            return Err(CoreError::unsupported(format!(
                "{} is Linux-only: not supported yet",
                g.title
            )));
        }
        // The product's narrowed rule (`services::steam::steam_install`, contract-changes "M4: WP-4.6"
        // item 9; WP-4.8 R6e): a Mac-native title that is not installed is refused only once the user
        // chose its Mac version (a stored `source = "macos"`); with no choice or `windows`, its
        // Windows build installs as asked.
        let chose_mac = self
            .st()
            .overrides
            .get(&g.id)
            .is_some_and(|o| o.source == Some(wtm_model::Platform::MacOs));
        if g.summary().mac_native && !g.installed() && chose_mac {
            return Err(CoreError::conflict(format!(
                "steam:{appid} is set to play its Mac version, in Steam for Mac: open it from its \
                 page"
            ))
            .with_detail(format!("`jmac steam open {appid}`")));
        }
        let downloader = o.downloader.unwrap_or(DownloaderKind::Steamroom);
        // The folder (M4 contracts D6): the default one unless named; a disconnected one refuses.
        let library = {
            let st = self.st();
            let id = o
                .library
                .as_deref()
                .unwrap_or(wtm_model::LibraryFolder::DEFAULT_ID);
            let f = st
                .library_folders
                .iter()
                .find(|f| f.id == id)
                .ok_or_else(|| {
                    CoreError::not_found("There is no such library folder")
                        .with_detail(format!("no library folder {id:?}"))
                })?;
            if !f.connected {
                return Err(CoreError::conflict(format!(
                    "The drive of {} is not connected",
                    f.display
                )));
            }
            f.id.clone()
        };
        Ok(self.job(
            JobKind::SteamInstall(appid),
            format!("Installing {}", g.title),
            &["manifest", "download", "verify"],
            move |st| {
                let already = g.installed();
                if let Some(x) = st.games.iter_mut().find(|x| x.id == g.id) {
                    x.state = GameState::Installed;
                }
                Ok(JobResult::SteamInstall(SteamInstallResult {
                    appid,
                    state: AppInstallState::Installed,
                    downloader,
                    downloaded: if already {
                        Bytes::ZERO
                    } else {
                        Bytes::from_mib(287)
                    },
                    elapsed: Millis(if already { 900 } else { 41_500 }),
                    client_restart: ClientRestart::None,
                    library: library.clone(),
                }))
            },
        ))
    }

    async fn steam_uninstall(&self, appid: u32, delete_files: bool) -> Result<JobIdDto, CoreError> {
        let g = self.steam_game(appid)?;
        if !g.installed() {
            return Err(CoreError::conflict(format!("{} is not installed", g.title)));
        }
        Ok(self.job(
            JobKind::SteamUninstall {
                appid,
                delete_files,
            },
            format!("Uninstalling {}", g.title),
            &["remove"],
            move |st| {
                if let Some(x) = st.games.iter_mut().find(|x| x.id == g.id) {
                    x.state = GameState::NotInstalled;
                }
                Ok(JobResult::SteamUninstall(SteamUninstallResult {
                    appid,
                    deleted_files: delete_files,
                    library: None,
                }))
            },
        ))
    }

    /// FakeCore's games have one copy each: no folder holds an extra one.
    async fn steam_uninstall_copy(
        &self,
        appid: u32,
        folder: String,
        _delete_files: bool,
    ) -> Result<JobIdDto, CoreError> {
        self.steam_game(appid)?;
        Err(
            CoreError::not_found(format!("steam:{appid} has no copy in this library folder"))
                .with_detail(format!("library folder {folder}")),
        )
    }

    async fn steam_verify(&self, appid: u32) -> Result<JobIdDto, CoreError> {
        let g = self.steam_game(appid)?;
        if !g.installed() {
            return Err(CoreError::conflict(format!("{} is not installed", g.title)));
        }
        Ok(self.job(
            JobKind::SteamVerify(appid),
            format!("Verifying {}", g.title),
            &["hash"],
            move |_st| {
                Ok(JobResult::SteamVerify(SteamVerifyResult {
                    appid,
                    bad_chunks: 0,
                    refetched: Bytes::ZERO,
                }))
            },
        ))
    }

    async fn steam_adopt(&self, path: String) -> Result<JobIdDto, CoreError> {
        let dir = wtm_model::UnixPath::new(path.as_str())?;
        Ok(self.job(
            JobKind::SteamAdopt(dir),
            JobLabel::new(format!("Adopting {path}"), "Adopting a Steam library"),
            &["read acf", "verify"],
            move |st| {
                let id = format!("lf-{}", st.library_folders.len() + 1);
                let drive = DriveLetter::new(char::from(
                    b's' + u8::try_from(st.library_folders.len()).unwrap_or(0),
                ))
                .unwrap_or(DriveLetter::S);
                st.library_folders
                    .push(library_folder(&id, &path, drive, 1));
                if let Some(x) = st.games.iter_mut().find(|x| x.id == GameId::steam(356_670)) {
                    x.state = GameState::Installed;
                }
                Ok(JobResult::SteamAdopt(SteamAdoptResult {
                    library_folder: id,
                    apps: vec![356_670],
                }))
            },
        ))
    }

    /// Opens nothing: says which Mac app the title goes to and what it would do there.
    async fn game_open_external(&self, id: GameId) -> Result<HandOffView, CoreError> {
        let g = self.game(&id)?;
        let s = g.summary();
        let handler = self.st().m4.get(&id).and_then(|m| m.handler.clone());
        let kind = match (s.mac_native, s.linux_only) {
            (true, _) => HandlerKind::NativeSteam,
            (false, true) => HandlerKind::Steamac,
            (false, false) => {
                return Err(CoreError::unsupported(format!(
                    "{} runs here in Wine: press Play",
                    g.title
                )));
            }
        };
        let available = handler.is_none_or(|h| h.available);
        // steamac takes no app id (research 4.6-R): it opens, and the title is played there.
        let action = if !available {
            HandOffAction::InstallHandler
        } else if kind == HandlerKind::NativeSteam && !g.installed() {
            HandOffAction::Install
        } else {
            HandOffAction::Run
        };
        Ok(HandOffView {
            handler: kind,
            action,
            launched: true,
        })
    }

    async fn steam_scan(&self, appid: u32, manifest_only: bool) -> Result<ScanView, CoreError> {
        let g = self.steam_game(appid)?;
        if !manifest_only && !g.installed() {
            return Err(CoreError::conflict(format!(
                "{} is not installed, so there is nothing to scan yet",
                g.title
            ))
            .with_detail("add --manifest-only to scan its file list before the download"));
        }
        Ok(g.scan(manifest_only))
    }

    async fn steam_client_show(&self) -> Result<(), CoreError> {
        self.st().client_state = SteamClientState::Ready;
        self.emit_client_state(SteamClientState::Ready);
        Ok(())
    }

    async fn steam_client_stop(&self) -> Result<(), CoreError> {
        self.st().client_state = SteamClientState::Stopped;
        self.emit_client_state(SteamClientState::Stopped);
        Ok(())
    }

    async fn steam_client_repair(&self, rebuild: bool) -> Result<JobIdDto, CoreError> {
        let job = self.job(
            JobKind::SteamRepairClient { rebuild },
            if rebuild {
                "Rebuilding the Steam client"
            } else {
                "Repairing the Steam client"
            },
            &["bootstrap"],
            move |st| {
                st.client_state = if rebuild {
                    SteamClientState::NeedsLogin
                } else {
                    SteamClientState::Ready
                };
                Ok(JobResult::SteamClient(SteamClientView {
                    client_state: st.client_state,
                    prefix: Some(steam_prefix()),
                    build: Some(STEAM_CLIENT_BUILD),
                    scratch: false,
                    elapsed: Some(Millis(if rebuild { 96_000 } else { 31_000 })),
                }))
            },
        );
        // The state the job leaves, once it has left it (not on a cancel or a failure).
        let (jobs, state, bus) = (self.jobs.clone(), self.state.clone(), self.bus.clone());
        tokio::spawn(async move {
            if jobs.wait(job.job).await.is_ok() {
                let now = lock(&state).client_state;
                bus.emit(CoreEvent::Steam(SteamEvent::ClientState { state: now }));
            }
        });
        Ok(job)
    }

    async fn steam_client(
        &self,
        action: SteamClientAction,
        o: SteamClientOptions,
    ) -> Result<SteamClientView, CoreError> {
        let prefix = if o.scratch {
            PrefixId::scratch("steam", RT8)?
        } else {
            steam_prefix()
        };
        let mut st = self.st();
        let (state, elapsed) = match action {
            // A fresh (or scratch) client stops at Valve's login window: the user logs in.
            SteamClientAction::Provision => (SteamClientState::NeedsLogin, Some(Millis(74_000))),
            SteamClientAction::Rebuild => (SteamClientState::NeedsLogin, Some(Millis(96_000))),
            SteamClientAction::Start | SteamClientAction::Show if o.scratch => {
                (SteamClientState::NeedsLogin, Some(Millis(9_000)))
            }
            SteamClientAction::Start | SteamClientAction::Show => {
                (SteamClientState::Ready, Some(Millis(9_000)))
            }
            SteamClientAction::Repair => (SteamClientState::Ready, Some(Millis(31_000))),
            SteamClientAction::Stop => (SteamClientState::Stopped, None),
            SteamClientAction::Status if o.scratch => (SteamClientState::Stopped, None),
            SteamClientAction::Status => (st.client_state, None),
        };
        if !o.scratch {
            st.client_state = state;
        }
        Ok(SteamClientView {
            client_state: state,
            prefix: Some(prefix),
            build: Some(o.pin.unwrap_or(STEAM_CLIENT_BUILD)),
            scratch: o.scratch,
            elapsed,
        })
    }

    async fn library_folders_list(&self) -> Result<Vec<LibraryFolderView>, CoreError> {
        Ok(self.st().library_folders.clone())
    }

    async fn library_folder_add(&self, path: String) -> Result<LibraryFolderView, CoreError> {
        if !path.starts_with('/') {
            return Err(CoreError::invalid_input("Pick a folder (absolute path)"));
        }
        let mut st = self.st();
        if st.library_folders.iter().any(|f| f.display == path) {
            return Err(CoreError::conflict(
                "That folder is already a library folder",
            ));
        }
        let n = st.library_folders.len();
        let drive = DriveLetter::new(char::from(b's' + u8::try_from(n).unwrap_or(0)))
            .unwrap_or(DriveLetter::S);
        let f = library_folder(&format!("lf-{}", n + 1), &path, drive, 0);
        st.library_folders.push(f.clone());
        Ok(f)
    }

    async fn library_folder_remove(&self, id: String) -> Result<(), CoreError> {
        let mut st = self.st();
        if id == wtm_model::LibraryFolder::DEFAULT_ID {
            return Err(CoreError::conflict("The default library folder stays"));
        }
        let before = st.library_folders.len();
        st.library_folders.retain(|f| f.id != id);
        if st.library_folders.len() == before {
            return Err(CoreError::not_found("There is no such library folder")
                .with_detail(format!("no library folder {id:?}")));
        }
        Ok(())
    }

    async fn storage_report(&self) -> Result<StorageReport, CoreError> {
        let st = self.st();
        Ok(StorageReport {
            free: if self.scenario == Scenario::LowSpace {
                Bytes::from_mib(900)
            } else {
                Bytes::from_gib(80)
            },
            reserve: Bytes::from_gib(5),
            games: st
                .games
                .iter()
                .filter(|g| g.installed())
                .map(|g| GameStorage {
                    game: g.id.clone(),
                    title: g.title.clone(),
                    files: Bytes::from_mib(812),
                    prefix: Bytes::from_mib(41),
                    snapshots: Bytes::from_mib(4),
                })
                .collect(),
            artifacts: Bytes::from_mib(1_240),
            archives: Bytes::from_mib(310),
            caches: Bytes::from_mib(96),
            logs: Bytes::from_mib(12),
            volumes: st.volumes.clone(),
        })
    }

    async fn storage_purge(&self, p: PurgeSpecDto) -> Result<JobIdDto, CoreError> {
        if p.targets.is_empty() {
            return Err(CoreError::invalid_input("Pick what to purge"));
        }
        let targets = p.targets.clone();
        let spec = wtm_model::PurgeSpec {
            targets: targets
                .iter()
                .map(|t| match t {
                    PurgeTargetDto::Archives => wtm_model::PurgeTarget::Archives,
                    PurgeTargetDto::Snapshots => wtm_model::PurgeTarget::Snapshots,
                    PurgeTargetDto::Caches => wtm_model::PurgeTarget::Caches,
                    PurgeTargetDto::Logs => wtm_model::PurgeTarget::Logs,
                })
                .collect(),
        };
        Ok(self.job(
            JobKind::StoragePurge(spec),
            "Freeing space",
            &["purge"],
            move |_st| {
                let freed = targets.iter().fold(Bytes::ZERO, |t, x| {
                    t.saturating_add(match x {
                        PurgeTargetDto::Archives => Bytes::from_mib(310),
                        PurgeTargetDto::Snapshots => Bytes::from_mib(4),
                        PurgeTargetDto::Caches => Bytes::from_mib(96),
                        PurgeTargetDto::Logs => Bytes::from_mib(12),
                    })
                });
                Ok(JobResult::Removal(RemovalResult {
                    removed: count(targets.len()),
                    freed,
                }))
            },
        ))
    }

    /// Nothing: a scripted release is announced only when asked for ([`Self::update_check`]).
    async fn update_check_daily(&self) -> Result<(), CoreError> {
        Ok(())
    }

    /// None, unless `WINTOMAC_FAKE_UPDATE=<version>` names a release newer than this build: then
    /// that release, announced like the daily check does (an `UpdateAvailable` notice).
    async fn update_check(&self) -> Result<Option<ReleaseInfoDto>, CoreError> {
        let Some(r) = fake_update(std::env::var(FAKE_UPDATE_ENV).ok().as_deref()) else {
            return Ok(None);
        };
        self.bus.emit(CoreEvent::Notice(
            crate::services::update::available_notice(&r),
        ));
        Ok(Some(r))
    }

    /// FakeCore never runs translocated, so it never shows the note.
    async fn app_location(&self) -> Result<AppLocation, CoreError> {
        Ok(AppLocation {
            bundle: None,
            translocated: false,
            prompt: MovePromptView::None,
        })
    }

    async fn uninstall_preview(
        &self,
        o: UninstallOptionsDto,
    ) -> Result<UninstallPreview, CoreError> {
        let item = |kind, label: &str, mib: u64, keep| PreviewItem {
            kind,
            label: label.into(),
            size: Bytes::from_mib(mib),
            keep,
        };
        let items = vec![
            item(
                PreviewItemKind::Data,
                "wintomac data (artifacts, templates, caches)",
                1_950,
                false,
            ),
            item(
                PreviewItemKind::Prefix,
                "Game prefixes and saves",
                1_910,
                false,
            ),
            item(PreviewItemKind::Game, "Game files", 1_624, o.keep_games),
            item(PreviewItemKind::Export, "Exported apps", 0, o.keep_exports),
            item(PreviewItemKind::Shim, "Launch bundles", 3, false),
            item(
                PreviewItemKind::Keychain,
                "Steam sign-in (Keychain item)",
                0,
                false,
            ),
        ];
        let total = items
            .iter()
            .filter(|i| !i.keep)
            .fold(Bytes::ZERO, |t, i| t.saturating_add(i.size));
        Ok(UninstallPreview {
            items,
            total,
            blockers: Vec::new(),
        })
    }

    async fn uninstall(&self, o: UninstallOptionsDto) -> Result<JobIdDto, CoreError> {
        let preview = self.uninstall_preview(o).await?;
        let spec = wtm_model::UninstallSpec {
            keep_games: o.keep_games,
            keep_exports: o.keep_exports,
        };
        Ok(self.job(
            JobKind::Uninstall(spec),
            "Uninstalling jmac",
            &["stop", "unregister", "remove"],
            move |_st| {
                Ok(JobResult::Removal(RemovalResult {
                    removed: count(preview.items.iter().filter(|i| !i.keep).count()),
                    freed: preview.total,
                }))
            },
        ))
    }

    async fn protondb_hint(&self, appid: u32) -> Result<Option<ProtonDbHint>, CoreError> {
        if self.scenario == Scenario::M4 {
            return Ok(m4::protondb_hint(appid));
        }
        Ok((appid == 588_430).then(|| ProtonDbHint {
            appid,
            tier: Rating::Gold,
            reports: 412,
            snapshot: "202610".into(),
            source: None,
            confidence: None,
            best_tier: None,
            trending_tier: None,
            oob_rate_milli: None,
            fetched_at: None,
            pending: false,
        }))
    }

    /// The side-car's entry: the anti-cheat game's kernel anti-cheat, `unknown` for the rest.
    async fn anticheat_hint(&self, appid: u32) -> Result<Option<AnticheatHintDto>, CoreError> {
        if appid == 0 {
            return Err(CoreError::invalid_input("A Steam appid is never 0."));
        }
        let (support, label, anticheats, flags) = if appid == m4::ANTICHEAT {
            (
                AnticheatSupport::NotSupported,
                "Kernel anti-cheat: not supported",
                vec!["easy-anti-cheat".to_owned()],
                vec![flag("anticheat-kernel"), flag("anticheat-eac")],
            )
        } else {
            (AnticheatSupport::Unknown, "Unknown", Vec::new(), Vec::new())
        };
        Ok(Some(AnticheatHintDto {
            appid,
            support,
            label: label.into(),
            anticheats,
            flags,
            snapshot: "202610".into(),
        }))
    }

    /// A `[[tested]]` row for a game with a recipe, a new recipe file for one without.
    async fn game_share_result(
        &self,
        id: GameId,
        run: ShareRunDto,
    ) -> Result<ShareSnippetDto, CoreError> {
        let g = self.game(&id)?;
        let row = format!(
            "[[tested]]\nrating = \"{}\"\nmacos = \"26.1\"\nhw = \"Mac16,1\"\nrenderer = \"{}\"\n{}{}",
            run.rating.key(),
            g.chain.first().map_or("", |(r, _)| r.as_str()),
            run.fps_median_milli
                .map_or(String::new(), |f| format!("fps_median = {}\n", f / 1000)),
            run.fps_p1_low_milli
                .map_or(String::new(), |f| format!("fps_p1_low = {}\n", f / 1000)),
        );
        let (file, matcher) = match g.id.steam_appid() {
            Some(appid) => (
                format!("recipes/steam/{appid}.toml"),
                format!("steam_appids = [{appid}]"),
            ),
            None => (
                format!("recipes/other/{}.toml", slug(&g.title)),
                format!("titles = [\"{}\"]", g.title),
            ),
        };
        Ok(match &g.recipe {
            Some(_) => ShareSnippetDto {
                file,
                new_file: false,
                text: row,
            },
            None => ShareSnippetDto {
                file,
                new_file: true,
                text: format!(
                    "schema = 1\nid = \"{}\"\ntitle = \"{}\"\nlicense = \"CC0-1.0\"\nrev = 1\n\n[match]\n{matcher}\n\n{row}",
                    slug(&g.title),
                    g.title
                ),
            },
        })
    }

    async fn recipe_lint(&self, path: Option<String>) -> Result<RecipeLintReport, CoreError> {
        let mut problems = Vec::new();
        if path.as_deref().is_some_and(|p| p.contains("broken")) {
            problems.push(LintProblem {
                file: "recipes/steam/broken.toml".into(),
                level: LintLevel::Error,
                message: "unknown field `grapics`".into(),
            });
        }
        Ok(RecipeLintReport { files: 3, problems })
    }

    async fn recipe_explain(&self, id: GameId) -> Result<RecipeExplainView, CoreError> {
        let g = self.game(&id)?;
        let mut layers = vec![Layer::Global, Layer::Lane];
        if let Some(e) = &g.engine {
            layers.push(Layer::Engine(e.clone()));
        }
        if let Some((rid_, rev)) = &g.recipe {
            layers.push(Layer::Recipe {
                id: rid_.clone(),
                rev: rev.clone(),
            });
        }
        Ok(RecipeExplainView {
            game: id,
            recipe: g.recipe.as_ref().map(|(r, _)| r.clone()),
            rev: g.recipe.as_ref().map(|(_, v)| v.clone()),
            variants: Vec::new(),
            engine: g.engine.clone(),
            rating: g.rating,
            flags: g.flags.clone(),
            layers,
        })
    }

    async fn export_preview(
        &self,
        id: GameId,
        r: ExportRequestDto,
    ) -> Result<ExportPreview, CoreError> {
        let g = self.game(&id)?;
        if !g.installed() {
            return Err(CoreError::conflict(format!("{} is not installed", g.title)));
        }
        let resolved = if g.drm.needs_steam_client() {
            ExportMode::Linked
        } else {
            ExportMode::Standalone
        };
        let mode = r.mode.unwrap_or(resolved);
        let mut warnings = Vec::new();
        if mode == ExportMode::Linked {
            warnings.push(ExportWarning::SteamNeeded);
        }
        if mode == ExportMode::Standalone && !r.include_game_files {
            warnings.push(ExportWarning::NoGameFiles);
        }
        if r.d3dmetal_this_mac {
            warnings.push(ExportWarning::ThisMacOnly);
        }
        Ok(ExportPreview {
            mode,
            overridden: mode != resolved,
            bundle_name: format!("{}.app", g.title),
            size_estimate: match (mode, r.include_game_files) {
                (ExportMode::Standalone, true) => Bytes::from_mib(1_420),
                (ExportMode::Standalone, false) => Bytes::from_mib(610),
                (ExportMode::Linked, _) => Bytes::from_mib(2),
            },
            warnings,
        })
    }

    async fn export_create(&self, id: GameId, r: ExportRequestDto) -> Result<JobIdDto, CoreError> {
        let preview = self.export_preview(id.clone(), r.clone()).await?;
        let dest = r
            .dest
            .clone()
            .unwrap_or_else(|| format!("{FAKE_HOME}/Applications/jmac Games"));
        let req = wtm_model::ExportRequest {
            mode: Some(preview.mode),
            include_game_files: r.include_game_files,
            dest: None,
            d3dmetal_this_mac: r.d3dmetal_this_mac,
        };
        Ok(self.job(
            JobKind::Export(id.clone(), req),
            format!("Exporting {}", preview.bundle_name),
            &["plan", "clone", "sign"],
            move |_st| {
                Ok(JobResult::Export(ExportResult {
                    game: id.clone(),
                    mode: preview.mode,
                    bundle: format!("{}/{}", dest.trim_end_matches('/'), preview.bundle_name),
                    size: preview.size_estimate,
                    warnings: preview.warnings.clone(),
                    elapsed: Millis(12_600),
                }))
            },
        ))
    }

    async fn exports_list(&self) -> Result<Vec<ExportView>, CoreError> {
        Ok(Vec::new())
    }

    async fn export_repair(&self, bundle_id: String) -> Result<JobIdDto, CoreError> {
        Err(CoreError::not_found(format!("No export {bundle_id}")))
    }

    async fn export_prepare(
        &self,
        game: GameId,
        emit: String,
    ) -> Result<ExportPrepareReport, CoreError> {
        self.game(&game)?;
        Ok(ExportPrepareReport {
            inputs_hash: fake_hash(game.as_str()),
            game,
            emitted: emit,
        })
    }

    async fn controllers_list(&self) -> Result<Vec<Pad>, CoreError> {
        Ok(self.st().pads.clone())
    }

    async fn controllers_test(&self, sink: Arc<dyn InputSink>) -> Result<SessionIdDto, CoreError> {
        let events = if self.scenario == Scenario::M4 {
            m4::input_stream()
        } else {
            [("a", 1000), ("a", 0), ("left_x", -500)]
                .into_iter()
                .map(|(control, value_milli)| InputEvent {
                    pad: "xinput-0".into(),
                    control: control.into(),
                    value_milli,
                })
                .collect()
        };
        for e in events {
            sink.input(e);
        }
        let session = self.start_session(SessionSpec {
            game: None,
            exe: Some("inputtest.exe".into()),
            title: "inputtest".into(),
            renderer: None,
            prefix: None,
            outcome: Outcome::CleanExit { code: 0 },
            output: Vec::new(),
            fallback: None,
        });
        Ok(SessionIdDto { session })
    }

    async fn controllers_set_raw_hid(
        &self,
        pad: String,
        raw_hid: Option<bool>,
    ) -> Result<Vec<Pad>, CoreError> {
        let mut st = self.st();
        let p = st
            .pads
            .iter_mut()
            .find(|p| p.id == pad)
            .ok_or_else(|| CoreError::not_found(format!("No controller {pad}")))?;
        p.raw_hid = raw_hid;
        Ok(st.pads.clone())
    }

    async fn canaries_run(&self, s: CanaryScopeDto) -> Result<JobIdDto, CoreError> {
        let (runtime, renderer) = match &s {
            CanaryScopeDto::Matrix {
                runtime, renderer, ..
            } => (runtime.clone(), renderer.clone()),
            CanaryScopeDto::Template { .. } => (Some(aid(SIKARUGIR)), None),
            CanaryScopeDto::Game { game, renderer } => {
                let planned = || self.game(game).ok()?.chain.first().map(|(r, _)| r.clone());
                (Some(aid(SIKARUGIR)), renderer.clone().or_else(planned))
            }
        };
        if let Some(rt) = &runtime {
            let a = self.artifact(rt)?;
            if !a.state.is_installed() {
                return Err(CoreError::conflict(format!("{rt} is not installed")));
            }
        }
        if renderer
            .as_ref()
            .is_some_and(|r| r.as_str().starts_with("d3dmetal"))
            && self.st().d3dmetal.is_none()
        {
            return Err(
                CoreError::needs_user_action("Import D3DMetal first, on the Engines page")
                    .with_detail("`jmac d3dmetal import <dmg>`"),
            );
        }
        // `canary --game`: the probe's verdict (contracts D10), on the planned renderer.
        let probe = match (&s, &renderer) {
            (CanaryScopeDto::Game { .. }, Some(r)) => Some(ProbeView {
                renderer: r.clone(),
                verdict: ProbeVerdict::Pass,
            }),
            (CanaryScopeDto::Game { game, .. }, None) => {
                return Err(CoreError::invalid_input(format!(
                    "{game} has no renderer to probe: name one with --renderer"
                )));
            }
            _ => None,
        };
        let scope = wtm_model::CanaryScope::Matrix {
            runtime: runtime.clone(),
            renderer: renderer.clone(),
        };
        Ok(self.job(
            JobKind::RunCanaries(scope),
            "Checking graphics",
            &["template", "cases"],
            move |_st| {
                let cases = canary_cases()
                    .into_iter()
                    .filter(|(_, r, _, _)| renderer.as_ref().is_none_or(|x| x.as_str() == *r))
                    .map(|(case, r, passed, expected)| CanaryCase {
                        case: CanaryId::new(case).unwrap_or_else(|_| {
                            unreachable!("canary ids in the script are constants")
                        }),
                        renderer: Some(rid(r)),
                        passed,
                        expected,
                        elapsed: Millis(if passed { 3_400 } else { 20_000 }),
                        signature: (!passed)
                            .then(|| SignatureId::new("vkd3d-no-device").ok())
                            .flatten(),
                        reason: None,
                        fps_milli: None,
                        measured: Vec::new(),
                        leaks: 0,
                    })
                    .collect();
                Ok(JobResult::Canaries(CanaryReport {
                    runtime: Some(runtime.clone().unwrap_or_else(|| aid(SIKARUGIR))),
                    cases,
                    probe: probe.clone(),
                }))
            },
        ))
    }

    /// The script's matrix, run on Sikarugir at a fixed time.
    async fn canary_reports(&self) -> Result<Vec<CanaryRowView>, CoreError> {
        Ok(canary_cases()
            .into_iter()
            .filter_map(|(case, r, passed, _)| {
                Some(CanaryRowView {
                    case: CanaryId::new(case).ok()?,
                    renderer: Some(rid(r)),
                    runtime: aid(SIKARUGIR),
                    verdict: if passed {
                        CanaryVerdict::Pass
                    } else {
                        CanaryVerdict::Fail
                    },
                    at: "2026-11-09T09:00:00Z".into(),
                })
            })
            .collect())
    }

    async fn diag_bundle(&self, s: DiagScopeDto) -> Result<JobIdDto, CoreError> {
        let scope = match &s {
            DiagScopeDto::All => wtm_model::DiagScope::All,
            DiagScopeDto::Game { game } => {
                self.game(game)?;
                wtm_model::DiagScope::Game { game: game.clone() }
            }
        };
        Ok(self.job(
            JobKind::BuildDiagBundle(scope),
            "Creating a diagnostics bundle",
            &["collect", "redact", "zip"],
            |_st| {
                Ok(JobResult::DiagBundle(DiagBundleResult {
                    bundle: format!(
                        "{FAKE_HOME}/Library/Logs/wintomac/diag/wintomac-diag-20261102T090000Z.zip"
                    ),
                    size: Bytes::from_mib(3),
                    issue_title: "wintomac diagnostics, 2026-11-02 09:00 UTC".into(),
                    issue: format!(
                        "{FAKE_HOME}/Library/Logs/wintomac/diag/wintomac-diag-20261102T090000Z.md"
                    ),
                }))
            },
        ))
    }

    /// The bundle's rules over the fake's home and this process's `$HOME` (FakeCore runs no
    /// tool to learn the Mac's names; its account name, "fake", would also hit the word).
    async fn diag_redact(&self, text: String) -> Result<String, CoreError> {
        let mut text = text;
        if let Ok(home) = std::env::var("HOME")
            && home.len() > 1
        {
            text = text.replace(home.trim_end_matches('/'), "~");
        }
        let secrets = wtm_diag::redact::HostSecrets {
            home: Some(FAKE_HOME.to_owned()),
            ..wtm_diag::redact::HostSecrets::default()
        };
        Ok(wtm_diag::redact::Redactor::new(&secrets).redact(&text))
    }

    async fn bench_run(&self, r: BenchRequest) -> Result<JobIdDto, CoreError> {
        let (target, spec_target) = match &r.target {
            BenchTargetDto::Game(g) => {
                self.game(g)?;
                (
                    g.to_string(),
                    wtm_model::BenchTarget::Game { game: g.clone() },
                )
            }
            BenchTargetDto::Suite(s) => {
                if s != "no-account" {
                    return Err(CoreError::not_found(format!("No bench suite {s}")));
                }
                (
                    format!("suite:{s}"),
                    wtm_model::BenchTarget::Suite { suite: s.clone() },
                )
            }
        };
        let runs = r.runs;
        Ok(self.job(
            JobKind::Bench(wtm_model::BenchSpec {
                target: spec_target,
                runs,
            }),
            format!("Benchmarking {target}"),
            &["warm-up", "runs"],
            move |_st| {
                Ok(JobResult::Bench(BenchReport {
                    target: target.clone(),
                    runs,
                    focus: FocusState::Cli,
                    cases: vec![
                        BenchCase {
                            id: "vkquake-1.37.0".into(),
                            fps_median: 240,
                            fps_p1_low: 180,
                            cache: BenchCache::Warm,
                            stutter_per_min_milli: Some(1_500),
                            frames: Some(43_200),
                            renderer: Some(rid("moltenvk-1.4.2")),
                            results: Some(bench_results("vkquake-1.37.0")),
                            // A vsynced timedemo on a 240 Hz display: its own count sits at
                            // the refresh, as the HUD's median does.
                            own_fps_milli: Some(239_800),
                            fps_capped_at_hz: Some(240),
                        },
                        BenchCase {
                            id: "godot-4.7.2".into(),
                            fps_median: 118,
                            fps_p1_low: 92,
                            cache: BenchCache::Warm,
                            stutter_per_min_milli: Some(4_000),
                            frames: Some(21_240),
                            renderer: Some(rid("moltenvk-1.4.2")),
                            results: Some(bench_results("godot-4.7.2")),
                            own_fps_milli: None,
                            fps_capped_at_hz: None,
                        },
                    ],
                }))
            },
        ))
    }

    async fn bench_compare(&self, baseline: String) -> Result<BenchComparison, CoreError> {
        Ok(BenchComparison {
            baseline,
            cases: vec![
                BenchDelta {
                    id: "vkquake-1.37.0".into(),
                    fps_median: 240,
                    baseline_fps_median: 236,
                    regressed: false,
                    cache: BenchCache::Warm,
                    renderer: Some(rid("moltenvk-1.4.2")),
                    stutter_per_min_milli: Some(1_500),
                    baseline_stutter_per_min_milli: Some(1_400),
                    own_fps_milli: Some(239_800),
                    baseline_own_fps_milli: Some(239_600),
                    fps_capped_at_hz: Some(240),
                    baseline_fps_capped_at_hz: Some(240),
                },
                BenchDelta {
                    id: "godot-4.7.2".into(),
                    fps_median: 118,
                    baseline_fps_median: 121,
                    regressed: false,
                    cache: BenchCache::Warm,
                    renderer: Some(rid("moltenvk-1.4.2")),
                    stutter_per_min_milli: Some(4_000),
                    baseline_stutter_per_min_milli: Some(3_800),
                    own_fps_milli: None,
                    baseline_own_fps_milli: None,
                    fps_capped_at_hz: None,
                    baseline_fps_capped_at_hz: None,
                },
            ],
        })
    }

    async fn replay(&self, plan: String) -> Result<ReplayReport, CoreError> {
        if !plan.ends_with(".json") {
            return Err(CoreError::invalid_input("Expected a plan.json"));
        }
        Ok(ReplayReport {
            inputs_hash: fake_hash(&plan),
            plan,
            matches: true,
            diffs: Vec::new(),
        })
    }

    async fn job_pause(&self, id: JobId) -> Result<(), CoreError> {
        self.jobs.pause(id)
    }

    async fn job_cancel(&self, id: JobId) -> Result<(), CoreError> {
        self.jobs.cancel(id)
    }

    async fn job_resume(&self, id: JobId) -> Result<(), CoreError> {
        self.jobs.resume(id).map(|_| ())
    }

    async fn job_wait(&self, id: JobId) -> Result<JobDone, CoreError> {
        self.jobs.wait(id).await
    }
}

/// FakeCore's "Use jmac in Terminal" (WP-4.5.2; the names of WP-4.5.10).
fn fake_cli_link(installed: bool) -> CliLinkView {
    CliLinkView {
        ready: true,
        command: if installed {
            "jmac".into()
        } else {
            "\"$HOME/Library/Application Support/jmac/bin/jmac\"".into()
        },
        user_link: "~/.local/bin/jmac".into(),
        user_link_installed: installed,
        user_link_taken: false,
        on_path: true,
        path_line: r#"echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile"#.into(),
    }
}

#[cfg(test)]
mod tests;
