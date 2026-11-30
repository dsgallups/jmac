//! Steam fakes: `FakeSteamAuth`, `FakeLibraryProvider`, `FakeSteamDownloader`,
//! `FakeSteamClientHost`. No credential is ever asked for; tokens are fake `Secret`s that are
//! never printed (CLAUDE.md hard rules 1 and 9).

use super::lock;
use async_trait::async_trait;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use wtm_model::*;

/// QR sign-in. Each challenge plays a scripted list of poll answers (by default `Pending`,
/// `NewChallenge`, `Approved`); an account approved on this fake then gets access tokens, and any
/// other gets `Unsupported`, as in a new process. Polling past the script, or an unknown
/// challenge, answers `Failed`/`InvalidInput`.
#[derive(Debug)]
pub struct FakeSteamAuth {
    account: SteamAccountRef,
    script: Vec<PollStep>,
    state: Mutex<AuthState>,
}

/// One scripted poll answer (the token of `Approved` is generated).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollStep {
    Pending,
    NewChallenge,
    Approved,
    Denied,
}

#[derive(Debug, Default)]
struct AuthState {
    next: u32,
    challenges: BTreeMap<String, VecDeque<PollStep>>,
    approved: BTreeSet<SteamAccountRef>,
    fail_begin: Option<CoreError>,
}

impl FakeSteamAuth {
    /// The phone approves on the third poll.
    pub fn approving(account: SteamAccountRef) -> FakeSteamAuth {
        FakeSteamAuth::scripted(
            account,
            vec![
                PollStep::Pending,
                PollStep::NewChallenge,
                PollStep::Approved,
            ],
        )
    }

    /// The phone denies.
    pub fn denying(account: SteamAccountRef) -> FakeSteamAuth {
        FakeSteamAuth::scripted(account, vec![PollStep::Pending, PollStep::Denied])
    }

    pub fn scripted(account: SteamAccountRef, script: Vec<PollStep>) -> FakeSteamAuth {
        FakeSteamAuth {
            account,
            script,
            state: Mutex::new(AuthState::default()),
        }
    }

    /// The account this fake approves.
    pub fn account(&self) -> &SteamAccountRef {
        &self.account
    }

    /// The next `begin_qr` fails with `err`.
    pub fn fail_next_begin(&self, err: CoreError) {
        lock(&self.state).fail_begin = Some(err);
    }
}

#[async_trait]
impl SteamAuth for FakeSteamAuth {
    async fn begin_qr(&self) -> Result<QrChallenge, CoreError> {
        let mut st = lock(&self.state);
        if let Some(e) = st.fail_begin.take() {
            return Err(e);
        }
        st.next += 1;
        let n = st.next;
        st.challenges
            .insert(n.to_string(), self.script.iter().copied().collect());
        Ok(QrChallenge {
            challenge_url: format!("https://s.team/q/1/{n:016}"),
            client_id: n.to_string(),
            request_id: Secret::new(format!("fake-request-{n}")),
            interval: Millis(50),
        })
    }

    async fn poll(&self, challenge: &QrChallenge) -> Result<AuthPoll, CoreError> {
        let mut st = lock(&self.state);
        let steps = st
            .challenges
            .get_mut(&challenge.client_id)
            .ok_or_else(|| CoreError::invalid_input("unknown QR challenge"))?;
        Ok(match steps.pop_front() {
            None => AuthPoll::Failed {
                reason: "expired".into(),
            },
            Some(PollStep::Pending) => AuthPoll::Pending,
            Some(PollStep::NewChallenge) => AuthPoll::NewChallenge {
                challenge_url: format!("{}r", challenge.challenge_url),
            },
            Some(PollStep::Denied) => AuthPoll::Failed {
                reason: "denied on the phone".into(),
            },
            Some(PollStep::Approved) => {
                steps.clear();
                let account = self.account.clone();
                st.approved.insert(account.clone());
                AuthPoll::Approved {
                    refresh_token: Secret::new(format!("fake-refresh-{}", account.steam_id)),
                    account,
                }
            }
        })
    }

    async fn access_token(&self, account: &SteamAccountRef) -> Result<Secret<String>, CoreError> {
        if lock(&self.state).approved.contains(account) {
            Ok(Secret::new(format!("fake-access-{}", account.steam_id)))
        } else {
            Err(CoreError::unsupported(
                "no Steam access token in this process",
            ))
        }
    }
}

/// Owned-games lists by account; an unknown account needs a sign-in.
#[derive(Debug, Default)]
pub struct FakeLibraryProvider {
    libraries: Mutex<BTreeMap<SteamAccountRef, Vec<OwnedApp>>>,
    fail: Mutex<Option<CoreError>>,
}

impl FakeLibraryProvider {
    pub fn new() -> FakeLibraryProvider {
        FakeLibraryProvider::default()
    }

    pub fn with(self, account: SteamAccountRef, apps: Vec<OwnedApp>) -> FakeLibraryProvider {
        lock(&self.libraries).insert(account, apps);
        self
    }

    /// The next `owned()` fails with `err`.
    pub fn fail_next(&self, err: CoreError) {
        *lock(&self.fail) = Some(err);
    }
}

#[async_trait]
impl LibraryProvider for FakeLibraryProvider {
    async fn owned(&self, account: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError> {
        if let Some(e) = lock(&self.fail).take() {
            return Err(e);
        }
        lock(&self.libraries)
            .get(account)
            .cloned()
            .ok_or_else(|| CoreError::needs_user_action("sign in to Steam first"))
    }
}

/// Writes a small fake depot (named files of given sizes) into `dest`, reporting byte progress
/// and honouring cancellation between files. Requests its caps cannot serve are `Unsupported`.
#[derive(Debug)]
pub struct FakeSteamDownloader {
    caps: DownloaderCaps,
    files: Vec<(String, u64)>,
    buildid: u32,
    installs: Mutex<Vec<DepotRequest>>,
    fail: Mutex<Option<CoreError>>,
    /// Sleep between files (lets cancellation tests interleave).
    pace: Duration,
}

impl FakeSteamDownloader {
    /// steamroom-like caps: delta, resumable, manifest-only, DLC, branches, no client, no login.
    pub fn steamroom() -> FakeSteamDownloader {
        FakeSteamDownloader::new(DownloaderCaps {
            kind: DownloaderKind::Steamroom,
            delta_updates: true,
            resumable: true,
            manifest_only: true,
            dlc: true,
            branches: true,
            needs_client: false,
            extra_login: false,
        })
    }

    pub fn new(caps: DownloaderCaps) -> FakeSteamDownloader {
        FakeSteamDownloader {
            caps,
            files: vec![
                ("Game.exe".into(), 2048),
                ("Game_Data/data.unity3d".into(), 4096),
                ("steam_api64.dll".into(), 512),
            ],
            buildid: 12_345_678,
            installs: Mutex::new(Vec::new()),
            fail: Mutex::new(None),
            pace: Duration::ZERO,
        }
    }

    pub fn with_files(mut self, files: Vec<(String, u64)>) -> FakeSteamDownloader {
        self.files = files;
        self
    }

    pub fn with_pace(mut self, pace: Duration) -> FakeSteamDownloader {
        self.pace = pace;
        self
    }

    pub fn fail_next(&self, err: CoreError) {
        *lock(&self.fail) = Some(err);
    }

    pub fn installs(&self) -> Vec<DepotRequest> {
        lock(&self.installs).clone()
    }
}

#[async_trait]
impl SteamDownloader for FakeSteamDownloader {
    fn caps(&self) -> DownloaderCaps {
        self.caps
    }

    async fn install(&self, request: &DepotRequest, cx: &JobCx) -> Result<DepotResult, CoreError> {
        cx.check_cancelled()?;
        if let Some(e) = lock(&self.fail).take() {
            return Err(e);
        }
        if request.manifest_only && !self.caps.manifest_only {
            return Err(CoreError::unsupported(
                "this downloader has no manifest-only pass",
            ));
        }
        if request.branch.is_some() && !self.caps.branches {
            return Err(CoreError::unsupported(
                "this downloader cannot pick a branch",
            ));
        }
        if !request.dlc.is_empty() && !self.caps.dlc {
            return Err(CoreError::unsupported("this downloader cannot install DLC"));
        }
        lock(&self.installs).push(request.clone());
        let total: u64 = self.files.iter().map(|(_, s)| s).sum();
        let depot = InstalledDepot {
            depot: request.appid + 1,
            manifest: "7006394857452810532".into(),
            size: Bytes(total),
        };
        if request.manifest_only {
            return Ok(DepotResult {
                appid: request.appid,
                buildid: Some(self.buildid),
                installed_depots: vec![depot],
                bytes_downloaded: Bytes::ZERO,
                files: Some(self.files.iter().map(|(n, _)| n.clone()).collect()),
            });
        }
        let dest = request.dest.as_path();
        let mut done = 0u64;
        for (name, size) in &self.files {
            cx.check_cancelled()?;
            let p = dest.join(name);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", parent.display())))?;
            }
            let len = usize::try_from(*size).unwrap_or(0);
            std::fs::write(&p, vec![0u8; len])
                .map_err(|e| CoreError::internal(format!("write {}: {e}", p.display())))?;
            done += size;
            cx.progress.bytes("download", done, Some(total));
            if !self.pace.is_zero() {
                tokio::time::sleep(self.pace).await;
            }
        }
        Ok(DepotResult {
            appid: request.appid,
            buildid: Some(self.buildid),
            installed_depots: vec![depot],
            bytes_downloaded: Bytes(done),
            files: None,
        })
    }
}

/// The Windows Steam client's health as a state machine (§12.2 steps 9–12). `ensure_ready`
/// starts a stopped client; a client that needs the user's one login fails with
/// `NeedsUserAction` unless `show_login`, and with it waits for the (simulated) user, who logs in
/// after `login_delay` when `user_logs_in`, else never (bounded by `login_timeout`). Every
/// transition is emitted as `SteamEvent::ClientState`.
#[derive(Debug)]
pub struct FakeSteamClientHost {
    state: Mutex<SteamClientState>,
    logged_in: Mutex<bool>,
    user_logs_in: bool,
    login_delay: Duration,
    login_timeout: Duration,
    starts: AtomicU32,
}

impl FakeSteamClientHost {
    /// `initial` state; `logged_in` = a Valve login already happened in this prefix.
    pub fn new(initial: SteamClientState, logged_in: bool) -> FakeSteamClientHost {
        FakeSteamClientHost {
            state: Mutex::new(initial),
            logged_in: Mutex::new(logged_in),
            user_logs_in: true,
            login_delay: Duration::from_millis(200),
            login_timeout: Duration::from_secs(60),
            starts: AtomicU32::new(0),
        }
    }

    /// The simulated user never logs in.
    pub fn user_never_logs_in(mut self) -> FakeSteamClientHost {
        self.user_logs_in = false;
        self
    }

    pub fn starts(&self) -> u32 {
        self.starts.load(Ordering::Relaxed)
    }

    pub fn set_state(&self, s: SteamClientState) {
        *lock(&self.state) = s;
    }

    fn go(&self, cx: &JobCx, s: SteamClientState) {
        *lock(&self.state) = s;
        cx.events
            .emit(CoreEvent::Steam(SteamEvent::ClientState { state: s }));
    }
}

#[async_trait]
impl SteamClientHost for FakeSteamClientHost {
    async fn state(&self) -> SteamClientState {
        *lock(&self.state)
    }

    async fn ensure_ready(&self, show_login: bool, cx: &JobCx) -> Result<(), CoreError> {
        cx.check_cancelled()?;
        let mut current = *lock(&self.state);
        loop {
            match current {
                SteamClientState::Ready => return Ok(()),
                SteamClientState::Absent => {
                    return Err(CoreError::not_found(
                        "no Steam prefix yet; provision the client first",
                    ));
                }
                SteamClientState::Broken => {
                    return Err(CoreError::internal("the Steam client is broken; repair it"));
                }
                SteamClientState::Stopped
                | SteamClientState::Updating
                | SteamClientState::Starting => {
                    self.starts.fetch_add(1, Ordering::Relaxed);
                    self.go(cx, SteamClientState::Starting);
                    tokio::select! {
                        () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                        () = tokio::time::sleep(Duration::from_millis(10)) => {}
                    }
                    current = if *lock(&self.logged_in) {
                        SteamClientState::Ready
                    } else {
                        SteamClientState::NeedsLogin
                    };
                    self.go(cx, current);
                }
                SteamClientState::NeedsLogin => {
                    if !show_login {
                        return Err(CoreError::needs_user_action(
                            "Steam needs your one login in Valve's window",
                        ));
                    }
                    let wait = if self.user_logs_in {
                        self.login_delay
                    } else {
                        self.login_timeout
                    };
                    tokio::select! {
                        () = cx.cancel.cancelled() => return Err(CoreError::cancelled()),
                        () = tokio::time::sleep(wait) => {}
                    }
                    if !self.user_logs_in {
                        return Err(CoreError::timeout("nobody logged in to Steam"));
                    }
                    *lock(&self.logged_in) = true;
                    current = SteamClientState::Ready;
                    self.go(cx, current);
                }
            }
        }
    }
}
