//! The Steam web side of the core (ARCHITECTURE §12.1–§12.2): QR sign-in, status, the owned
//! library, installs and the manifest-only scan.
//!
//! Owner: WP-1.8a. State lives in files first (§5 rule 1), none of them a secret:
//! - `$DATA/steam/account.json`: the signed-in SteamID and public persona (no token, no account
//!   name; the refresh token is only in the Keychain, hard rule 9);
//! - `$DATA/steam/accounts/<acct8>/library.json`: the owned-games cache (usable offline; moves
//!   to `state.sqlite` with `0100_steam.sql` once WP-1.1's store lands);
//! - `$DATA/steam/library/SteamLibrary/steamapps/appmanifest_<id>.acf`: what is installed (§12.2
//!   step 7, `wtm_model::steamapps_on`).
//!
//! **Seams.** When a test injects any Steam seam (`steam_auth`, `library`, `secrets`,
//! `downloaders`), only injected seams are used and an empty one fails `not_implemented` (PICS is
//! then absent unless a test sets one). With none injected (the product core) the product parts
//! are built per data root: `WebAuth` over `api.steampowered.com`; the Keychain through
//! `$DEV/bin/wtm-keyhelper` in debug builds (never a Keychain prompt per `cargo build`, §12.1) or
//! in-process in release builds; per signed-in account, one steamroom CM session (logon with our
//! refresh token and login name from the Keychain) behind the steamroom downloader, PICS and the
//! CM library fallback; an anonymous CM session for PICS when the account's is refused; the
//! library chain (Web API, then CM `Player.GetOwnedGames`), whose Web API step answers only in the
//! process that holds the QR approval's access token and sends nothing in any other;
//! DepotDownloader once its component is installed. Installed apps join the cached list in
//! `library`, not in the chain, so a failed refresh never replaces the cache.
//!
//! **PICS** (§12.2 steps 4 and 7) gives an install its `installdir`, `buildid` and depots, and
//! resolves `--dlc all` to the app's DLC (the downloader then installs the owned ones). Without
//! PICS only DepotDownloader can install, with its own depot choice (every owned DLC), so then a
//! request that leaves DLC out is refused rather than silently widened.
//!
//! Nothing here touches the Keychain unless an account is signed in, or the network unless a
//! command needs Steam (`status`, `library` and `signout` without an account are local).

use crate::api::JobResult;
use crate::api::{
    AppInstallState, ComparedApp, DlcSelection, InstallOptions, JobIdDto, OwnedAppView,
    QrChallengeDto, QrProbe, ScanView, SteamAppState, SteamFilter, SteamInstallResult,
    SteamLibraryQuery, SteamLibraryResult, SteamLibraryView, SteamListComparison, SteamStatus,
};
use crate::events::EventBus;
use crate::services::Services;
use crate::wiring::{DataKind, dev_dir_from_env};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;
use wtm_model::{
    CancellationToken, CoreError, CoreEvent, CpuArch, DepotRequest, DownloaderKind, DrmKind,
    GameId, InstalledDepot, JobCx, JobKind, LibraryEvent, LibraryProvider, Millis, OwnedApp,
    Platform, QrChallenge, SecretKey, SecretStore, SteamAccountRef, SteamAuth, SteamClientState,
    SteamDownloader, SteamEvent, SteamId, UnixPath,
};
use wtm_steam::acf::{AcfInput, AppManifest};
use wtm_steam::art::{ArtCache, ArtFetcher};
use wtm_steam::auth::AccountRecord;
use wtm_steam::auth::cm::{CmApi, SteamroomCm};
use wtm_steam::auth::{
    self as sauth, KeyHelperStore, KeychainStore, QR_EXPIRES_IN_S, ReqwestApi, WebAuth,
};
use wtm_steam::cloud::CloudFacts;
use wtm_steam::download::{
    AppLock, DepotDownloader, DepotDownloaderConfig, SteamroomBackend, SteamroomDownloader,
    cleanup_dd_state,
};
use wtm_steam::installs::{InstallRecord, PreScan};
use wtm_steam::library::compare::{compare as compare_lists, read_client_apps};
use wtm_steam::library::store::{Classification, StoreCache, StoreItem, get_items};
use wtm_steam::library::{CmLibrary, LibraryCache, LibraryChain, WebLibrary};
use wtm_steam::native::NativeSteam;
use wtm_steam::pics::{AppInfo, PicsChain, PicsSource, PicsSummary};

/// How long a background sign-in (the app's QR sheet) keeps polling.
const SIGNIN_BACKGROUND: Duration = Duration::from_secs(10 * 60);
/// `steam signin` without `--timeout`.
const SIGNIN_DEFAULT_S: u32 = 300;
/// The persona lookup after a sign-in is best effort.
const PERSONA_DEADLINE: Duration = Duration::from_secs(10);

// ---- layout -------------------------------------------------------------------------------------

/// Where the Steam web side keeps its files under a data root.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    data: PathBuf,
    logs: PathBuf,
}

impl Layout {
    pub(crate) fn of(s: &Services) -> Layout {
        Layout {
            data: s.root.data.clone(),
            logs: s.root.logs.clone(),
        }
    }

    pub(super) fn steam(&self) -> PathBuf {
        self.data.join("steam")
    }

    pub(super) fn account_file(&self) -> PathBuf {
        self.steam().join("account.json")
    }

    pub(super) fn account_dir(&self, id: &SteamId) -> PathBuf {
        self.steam().join("accounts").join(sauth::acct8(id))
    }

    fn library_cache(&self, id: &SteamId) -> PathBuf {
        self.account_dir(id).join("library.json")
    }

    fn dd_home(&self, id: &SteamId) -> PathBuf {
        self.account_dir(id).join("dd-home")
    }

    /// steamroom's state (per-depot file lists for deltas; no secret).
    pub(super) fn steamroom_state(&self, id: &SteamId) -> PathBuf {
        self.account_dir(id).join("steamroom")
    }

    /// The default library's `steamapps`, where the client looks (`wtm_model::steamapps_on`).
    pub(crate) fn steamapps(&self) -> PathBuf {
        wtm_model::default_steamapps(&self.data)
    }

    fn steam_logs(&self) -> PathBuf {
        self.logs.join("steam")
    }
}

pub(super) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn read_account(l: &Layout) -> Result<Option<AccountRecord>, CoreError> {
    AccountRecord::read(&l.account_file())
}

fn read_library(l: &Layout, id: &SteamId) -> Result<Vec<OwnedApp>, CoreError> {
    LibraryCache::read_apps(&l.library_cache(id))
}

/// A Steam title's name under the data root `data`, as the library lists it: the signed-in
/// account's owned list, else the acf of its copy; `None` when neither names it. Local reads
/// only (a job's title, contract-changes "M4.5: polish" item 1).
pub(crate) fn app_name(data: &std::path::Path, appid: u32) -> Option<String> {
    let l = Layout {
        data: data.to_path_buf(),
        logs: PathBuf::new(),
    };
    let owned = read_account(&l)
        .ok()
        .flatten()
        .and_then(|rec| read_library(&l, &rec.steam_id).ok())
        .and_then(|apps| apps.into_iter().find(|a| a.appid == appid))
        .map(|a| a.name);
    owned
        .or_else(|| {
            let steamapps = super::manage::title_steamapps(data, appid);
            AppManifest::read_from(&steamapps, appid)
                .ok()
                .flatten()
                .map(|m| m.name)
        })
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
}

/// [`need_account`] of the services' data root.
pub(super) fn need_account_of(s: &Services) -> Result<AccountRecord, CoreError> {
    need_account(&Layout::of(s))
}

pub(super) fn need_account(l: &Layout) -> Result<AccountRecord, CoreError> {
    read_account(l)?.ok_or_else(|| {
        CoreError::needs_user_action("Sign in to Steam first, on the Steam page")
            .with_detail("`jmac steam signin`")
    })
}

/// Asks the UI for one re-scan when `e` is the CM refusing the sign-in. The message, not the kind:
/// a denied Keychain dialog is `NeedsUserAction` too, and says nothing about the sign-in.
fn ask_rescan_on_refusal(bus: &EventBus, e: &CoreError) {
    if e.message == sauth::web::RESCAN {
        bus.emit(CoreEvent::Steam(SteamEvent::NeedsReauth));
    }
}

// ---- seams and the product parts ----------------------------------------------------------------

/// The Keychain scope of this data root (`None` = production, §12.1).
pub(super) fn scope(s: &Services) -> Option<String> {
    sauth::keychain_scope(s.root.kind == DataKind::Production, &s.root.data)
}

/// `keychain_service=`: the Keychain service of this data root's token.
pub(crate) fn keychain_service(scope: Option<&str>) -> String {
    SecretKey::steam_service(scope)
}

pub(super) fn injected(s: &Services) -> bool {
    let k = &s.seams;
    k.steam_auth.is_some()
        || k.library.is_some()
        || k.secrets.is_some()
        || !k.downloaders.is_empty()
}

/// The product implementations of one data root (built once per process).
pub(super) struct Product {
    web: Arc<WebAuth>,
    /// The Web API transport (GetItems for the store facts).
    api: Arc<ReqwestApi>,
    secrets: Arc<dyn SecretStore>,
    library: Arc<dyn LibraryProvider>,
    steamroom: Arc<Steamroom>,
}

/// One account's CM session and the steamroom backend over it.
#[derive(Clone)]
struct AccountCm {
    cm: Arc<SteamroomCm>,
    backend: Arc<SteamroomBackend>,
}

/// The steamroom parts of a data root: a CM session per signed-in account (built on first use,
/// dropped at sign-out) and one anonymous session for public PICS.
struct Steamroom {
    web: Arc<WebAuth>,
    layout: Layout,
    accounts: Mutex<HashMap<SteamId, AccountCm>>,
    anonymous: Mutex<Option<Arc<SteamroomBackend>>>,
}

impl Steamroom {
    fn account(&self, a: &SteamAccountRef) -> Result<AccountCm, CoreError> {
        if let Some(p) = lock(&self.accounts).get(&a.steam_id) {
            return Ok(p.clone());
        }
        let cm = Arc::new(SteamroomCm::new(Arc::new(self.web.cm_login(a))));
        let backend = Arc::new(
            SteamroomBackend::steam(cm.clone())?
                .with_state_dir(self.layout.steamroom_state(&a.steam_id)),
        );
        let p = AccountCm { cm, backend };
        lock(&self.accounts).insert(a.steam_id.clone(), p.clone());
        Ok(p)
    }

    fn anonymous(&self) -> Result<Arc<SteamroomBackend>, CoreError> {
        let mut g = lock(&self.anonymous);
        if let Some(b) = g.as_ref() {
            return Ok(b.clone());
        }
        let b = Arc::new(SteamroomBackend::steam(Arc::new(SteamroomCm::anonymous()))?);
        *g = Some(b.clone());
        Ok(b)
    }

    /// PICS as the account, then anonymously ("anonymous where possible", §12.2 step 4: public
    /// app info stays reachable when the account's logon is refused, e.g. for DepotDownloader).
    fn pics(&self, a: &SteamAccountRef) -> Result<Arc<dyn PicsSource>, CoreError> {
        Ok(Arc::new(PicsChain::new(vec![
            self.account(a)?.backend,
            self.anonymous()?,
        ])))
    }

    /// Drops the account's session (sign-out).
    fn forget(&self, id: &SteamId) {
        lock(&self.accounts).remove(id);
    }
}

impl Product {
    /// The steamroom backend of `account`'s CM session (downloads, verify, PICS).
    pub(super) fn steamroom_backend(
        &self,
        account: &SteamAccountRef,
    ) -> Result<Arc<SteamroomBackend>, CoreError> {
        Ok(self.steamroom.account(account)?.backend)
    }
}

static PRODUCTS: LazyLock<Mutex<HashMap<PathBuf, Arc<Product>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The Mac's name for "wintomac on <Mac name>" (`scutil --get ComputerName`, bounded by 2 s;
/// `None` on any failure).
fn mac_name() -> Option<String> {
    use std::io::Read as _;
    let mut child = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut out = String::new();
    child
        .stdout
        .take()?
        .take(256)
        .read_to_string(&mut out)
        .ok()?;
    let name = out.trim().to_owned();
    (status.success() && !name.is_empty() && !name.contains('\n')).then_some(name)
}

pub(super) fn product(s: &Services) -> Result<Arc<Product>, CoreError> {
    if let Some(p) = lock(&PRODUCTS).get(&s.root.data) {
        return Ok(p.clone());
    }
    let secrets: Arc<dyn SecretStore> = if cfg!(debug_assertions) {
        let dev = dev_dir_from_env().ok_or_else(|| {
            CoreError::internal("HOME is not set, so the Keychain helper cannot be found")
        })?;
        Arc::new(KeyHelperStore::in_dev_dir(&dev))
    } else {
        Arc::new(KeychainStore::new())
    };
    let api = Arc::new(ReqwestApi::steam()?);
    let web = Arc::new(WebAuth::new(
        api.clone(),
        secrets.clone(),
        scope(s),
        sauth::device_name(mac_name().as_deref()),
    ));
    let steamroom = Arc::new(Steamroom {
        web: web.clone(),
        layout: Layout::of(s),
        accounts: Mutex::new(HashMap::new()),
        anonymous: Mutex::new(None),
    });
    let cm_for = {
        let sr = steamroom.clone();
        Arc::new(
            move |a: &SteamAccountRef| -> Result<Arc<dyn CmApi>, CoreError> {
                Ok(sr.account(a)?.cm)
            },
        )
    };
    // No installed-only fallback: `library_refresh` writes the chain's answer to the cache as the
    // owned list, so one failed CM logon would replace it with the few installed apps and still
    // report a refresh. `library` merges installed apps into its view anyway.
    let library: Arc<dyn LibraryProvider> = Arc::new(LibraryChain::new(
        vec![
            Arc::new(WebLibrary::new(api.clone(), web.clone())),
            Arc::new(CmLibrary::new(cm_for)),
        ],
        None,
    ));
    let p = Arc::new(Product {
        web,
        api: api.clone(),
        secrets,
        library,
        steamroom,
    });
    lock(&PRODUCTS).insert(s.root.data.clone(), p.clone());
    Ok(p)
}

fn auth(s: &Services) -> Result<Arc<dyn SteamAuth>, CoreError> {
    if injected(s) {
        s.steam_auth()
    } else {
        Ok(product(s)?.web.clone())
    }
}

fn secrets(s: &Services) -> Result<Arc<dyn SecretStore>, CoreError> {
    if injected(s) {
        s.secrets()
    } else {
        Ok(product(s)?.secrets.clone())
    }
}

fn library_provider(s: &Services) -> Result<Arc<dyn LibraryProvider>, CoreError> {
    if injected(s) {
        s.library()
    } else {
        Ok(product(s)?.library.clone())
    }
}

/// The product `WebAuth` (persona, local session cancel), if this core uses it.
fn product_web(s: &Services) -> Option<Arc<WebAuth>> {
    (!injected(s))
        .then(|| product(s).ok().map(|p| p.web.clone()))
        .flatten()
}

fn catalog_default_downloader() -> DownloaderKind {
    wtm_catalog::compiled()
        .map(|c| c.catalog().steam.downloader.default)
        .unwrap_or(DownloaderKind::Steamroom)
}

/// `$DATA/artifacts/components/<name>-<sha8>/<entry>` of the DepotDownloader component.
fn depotdownloader_exe(data: &Path) -> Result<PathBuf, CoreError> {
    let cat = wtm_catalog::compiled().map_err(|e| {
        CoreError::internal("the compiled catalog is broken").with_detail(e.to_string())
    })?;
    let id = &cat.catalog().steam.components.depotdownloader;
    let entry = cat
        .catalog()
        .components
        .components
        .iter()
        .find(|c| &c.id == id)
        .ok_or_else(|| CoreError::internal(format!("{id} is not in catalog/components.toml")))?;
    let r = entry.artifact_ref();
    let exe = entry
        .entry
        .as_ref()
        .map(|e| e.as_str().to_owned())
        .unwrap_or_else(|| "DepotDownloader".into());
    Ok(data
        .join("artifacts")
        .join("components")
        .join(format!("{}-{}", r.id.name(), r.sha8()))
        .join(exe))
}

/// The downloader for `kind`, for the signed-in `account`.
fn downloader(
    s: &Services,
    kind: DownloaderKind,
    account: &SteamAccountRef,
) -> Result<Arc<dyn SteamDownloader>, CoreError> {
    if injected(s) {
        return s
            .seams
            .downloaders
            .iter()
            .find(|d| d.caps().kind == kind)
            .cloned()
            .ok_or_else(|| {
                CoreError::unsupported(format!("the {} downloader is not available", kind.key()))
            });
    }
    match kind {
        DownloaderKind::DepotDownloader => {
            let l = Layout::of(s);
            let mut cfg = DepotDownloaderConfig::new(
                depotdownloader_exe(&s.root.data)?,
                l.dd_home(&account.steam_id),
                l.steam_logs(),
            );
            // DepotDownloader's own QR (login (3) of §12.1) is drawn on the CLI's stderr; no
            // other line of its output is (it can carry the account name).
            cfg.on_qr = Some(Arc::new(|line: &str| eprintln!("{line}")));
            // The depot choice from PICS, so `--dlc` is honoured (`-depot <id>…`).
            cfg.pics = pics(s, account);
            cfg.account = Some(account.clone());
            Ok(Arc::new(DepotDownloader::new(cfg)))
        }
        DownloaderKind::Steamroom => {
            let backend = product(s)?.steamroom.account(account)?.backend;
            Ok(Arc::new(SteamroomDownloader::new(backend)))
        }
        DownloaderKind::Client => Err(crate::not_implemented(
            "the Windows client downloader",
            "WP-3.1",
        )),
    }
}

/// The downloader of a request: the one asked for (`--downloader`), else `steam.toml`'s
/// default, else DepotDownloader when the default is not available in this build (the fallback
/// of §12.2 step 6). An explicit choice never falls back.
fn pick_downloader(
    s: &Services,
    asked: Option<DownloaderKind>,
    account: &SteamAccountRef,
) -> Result<(DownloaderKind, Arc<dyn SteamDownloader>), CoreError> {
    if let Some(kind) = asked {
        return Ok((kind, downloader(s, kind, account)?));
    }
    let default = catalog_default_downloader();
    match downloader(s, default, account) {
        Ok(d) => Ok((default, d)),
        Err(e)
            if default != DownloaderKind::DepotDownloader
                && (crate::is_not_implemented(&e)
                    || e.kind == wtm_model::ErrorKind::Unsupported) =>
        {
            downloader(s, DownloaderKind::DepotDownloader, account)
                .map(|d| (DownloaderKind::DepotDownloader, d))
                .map_err(|_| e)
        }
        Err(e) => Err(e),
    }
}

/// A test's PICS source per data root (injected cores have no PICS otherwise).
#[cfg(test)]
pub(crate) static TEST_PICS: LazyLock<Mutex<HashMap<PathBuf, Arc<dyn PicsSource>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// App info for `account`: the product's steamroom PICS (the account's CM session, then the
/// anonymous one); `None` in an injected core.
fn pics(s: &Services, account: &SteamAccountRef) -> Option<Arc<dyn PicsSource>> {
    #[cfg(test)]
    if let Some(p) = lock(&TEST_PICS).get(&s.root.data) {
        return Some(p.clone());
    }
    if injected(s) {
        return None;
    }
    // Building the parts fails only when the download client cannot be set up; installs then
    // go on without PICS.
    product(s)
        .and_then(|p| p.steamroom.pics(account))
        .inspect_err(|e| tracing::warn!(error = %e, "no PICS source; installing without it"))
        .ok()
}

// ---- QR sign-in ----------------------------------------------------------------------------------

fn qr_dto(url: &str) -> Result<QrChallengeDto, CoreError> {
    Ok(QrChallengeDto {
        svg: sauth::qr::svg(url)?,
        expires_in_s: QR_EXPIRES_IN_S,
    })
}

fn emit_qr(bus: &EventBus, dto: &QrChallengeDto) {
    bus.emit(CoreEvent::Steam(SteamEvent::QrChallenge {
        svg: dto.svg.clone(),
        expires_in_s: dto.expires_in_s,
        source: None,
    }));
}

/// The running QR sign-in of each data root: (serial, cancel token).
static SIGNINS: LazyLock<Mutex<HashMap<PathBuf, (u64, CancellationToken)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static SIGNIN_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Ends a running QR sign-in of this data root (nothing is sent to Steam; the code expires).
pub(crate) fn signin_cancel(s: &Services) {
    if let Some((_, t)) = lock(&SIGNINS).remove(&s.root.data) {
        t.cancel();
    }
}

/// Registers a new sign-in (cancelling the previous one): a new QR replaces an old one.
fn register_signin(s: &Services) -> (u64, CancellationToken) {
    signin_cancel(s);
    let id = SIGNIN_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = CancellationToken::new();
    lock(&SIGNINS).insert(s.root.data.clone(), (id, t.clone()));
    (id, t)
}

/// Forgets sign-in `id` if it is still the registered one.
fn unregister_signin(data: &Path, id: u64) {
    let mut m = lock(&SIGNINS);
    if m.get(data).is_some_and(|(i, _)| *i == id) {
        m.remove(data);
    }
}

/// What a sign-in needs after `Services` is gone (the app's background poll).
#[derive(Clone)]
struct SigninCx {
    layout: Layout,
    bus: Arc<EventBus>,
    auth: Arc<dyn SteamAuth>,
    web: Option<Arc<WebAuth>>,
}

/// Polls every `interval` until approval, failure, cancellation or `deadline`. A rotated code is
/// re-rendered and re-emitted. Transient errors are retried until the deadline.
async fn poll_until(
    cx: &SigninCx,
    c: &QrChallenge,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<SteamAccountRef, CoreError> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(CoreError::timeout(
                "nobody scanned the QR code in time; ask for a new code",
            )
            .with_detail("run `jmac steam signin` again"));
        }
        let wait = sauth::interval(c).min(deadline - now);
        tokio::select! {
            _ = cancel.cancelled() => return Err(CoreError::cancelled()),
            _ = tokio::time::sleep(wait) => {}
        }
        match cx.auth.poll(c).await {
            Ok(wtm_model::AuthPoll::Pending) => {}
            Ok(wtm_model::AuthPoll::NewChallenge { challenge_url }) => {
                cx.bus.emit(CoreEvent::Steam(SteamEvent::QrRotated));
                emit_qr(&cx.bus, &qr_dto(&challenge_url)?);
            }
            Ok(wtm_model::AuthPoll::Approved { account, .. }) => return Ok(account),
            Ok(wtm_model::AuthPoll::Failed { reason }) => {
                return Err(CoreError::needs_user_action(format!(
                    "the Steam sign-in did not complete ({reason}); scan a new QR code"
                )));
            }
            // A transient failure (network, Steam busy) is retried at the next interval.
            Err(e) if e.kind.is_transient() => {}
            Err(e) => return Err(e),
        }
    }
}

/// Records the signed-in account (the token is already in the Keychain) and announces it.
async fn finish_signin(cx: &SigninCx, account: &SteamAccountRef) -> Result<(), CoreError> {
    let persona = match &cx.web {
        Some(w) => tokio::time::timeout(PERSONA_DEADLINE, w.persona(account))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    AccountRecord::new(account.steam_id.clone(), persona.clone(), now_unix())
        .write(&cx.layout.account_file())?;
    cx.bus.emit(CoreEvent::Steam(SteamEvent::SignedIn {
        persona: persona.unwrap_or_else(|| "Steam".into()),
    }));
    Ok(())
}

fn signin_cx(s: &Services) -> Result<SigninCx, CoreError> {
    Ok(SigninCx {
        layout: Layout::of(s),
        bus: s.bus.clone(),
        auth: auth(s)?,
        web: product_web(s),
    })
}

/// The app's sign-in: returns the QR code at once and polls in the background (events:
/// `QrChallenge`, `QrRotated`, `SignedIn`, or `SignInFailed` when it fails). A sign-in that lands
/// starts the owned library's refresh ([`refresh_after_signin`]), so the app's library fills
/// without a `steam library --refresh`.
pub(crate) async fn signin_begin(s: &Services) -> Result<QrChallengeDto, CoreError> {
    let cx = signin_cx(s)?;
    let c = cx.auth.begin_qr().await?;
    let dto = qr_dto(&c.challenge_url)?;
    emit_qr(&s.bus, &dto);
    let (id, cancel) = register_signin(s);
    let data = s.root.data.clone();
    // The task outlives this call: it takes the services' parts (all shared handles).
    let after = Services {
        bus: s.bus.clone(),
        jobs: s.jobs.clone(),
        root: s.root.clone(),
        seams: s.seams.clone(),
    };
    tokio::spawn(async move {
        let deadline = Instant::now() + SIGNIN_BACKGROUND;
        let r = match poll_until(&cx, &c, deadline, &cancel).await {
            Ok(account) => finish_signin(&cx, &account).await,
            Err(e) => Err(e),
        };
        unregister_signin(&data, id);
        match r {
            Ok(()) => refresh_after_signin(&after),
            Err(e) if !e.is_cancellation() => {
                cx.bus.emit(CoreEvent::Steam(SteamEvent::SignInFailed {
                    reason: e.message.clone(),
                }));
            }
            Err(_) => {}
        }
    });
    Ok(dto)
}

/// After the app's sign-in: the owned library's first fetch (a `SteamRefreshLibrary` job, as
/// `steam library --refresh`), so a fresh sign-in fills the library by itself (row 38 of the M3
/// sitting: the library stayed empty until a refresh from the CLI). Right after the approval this
/// process holds the access token, so the Web API answers. Only the app's background sign-in
/// does this: `steam signin` (the CLI's, [`signin_wait`]) ends with its process, and its output is
/// frozen. A refresh that cannot start is logged; the user's Library ▸ Refresh asks again.
fn refresh_after_signin(s: &Services) {
    match library_refresh(s) {
        Ok(j) => tracing::info!(job = %j.job, "signed in: refreshing the owned library"),
        Err(e) => tracing::warn!(error = %e, "signed in, but the library refresh did not start"),
    }
}

/// The CLI's `steam signin [--timeout S]`: shows the QR (through `QrChallenge` events) and waits.
pub(crate) async fn signin_wait(
    s: &Services,
    timeout_s: Option<u32>,
) -> Result<SteamStatus, CoreError> {
    let cx = signin_cx(s)?;
    let c = cx.auth.begin_qr().await?;
    emit_qr(&s.bus, &qr_dto(&c.challenge_url)?);
    let (id, cancel) = register_signin(s);
    let secs = u64::from(timeout_s.unwrap_or(SIGNIN_DEFAULT_S).max(1));
    let r = poll_until(&cx, &c, Instant::now() + Duration::from_secs(secs), &cancel).await;
    unregister_signin(&s.root.data, id);
    if let (Err(_), Some(w)) = (&r, &cx.web) {
        w.cancel(&c);
    }
    finish_signin(&cx, &r?).await?;
    status(s).await
}

/// One `BeginAuthSessionViaQR`, never polled or approved (`steam qr-probe`).
pub(crate) async fn qr_probe(s: &Services) -> Result<QrProbe, CoreError> {
    let c = auth(s)?.begin_qr().await?;
    if let Some(w) = product_web(s) {
        w.cancel(&c);
    }
    let host = sauth::url_host(&c.challenge_url)
        .ok_or_else(|| CoreError::internal("Steam's QR challenge is not an https URL"))?;
    Ok(QrProbe {
        challenge_url_host: host.to_owned(),
        expires_in_s: QR_EXPIRES_IN_S,
    })
}

/// Sign-out (§12.2 step 13): both Keychain items, the account's folder (`dd-home`, steamroom
/// state, library cache) and `account.json` (`wtm_steam::auth::signout`); with
/// `delete_client_prefix`, first the Steam prefix (stopped and deleted; refused while a game runs
/// in it). Game files are never touched. Emits `SteamEvent::SignedOut` (and `ClientState
/// { absent }` after a prefix deletion). The user revokes the device on Steam's side
/// (`wtm_steam::auth::signout::REVOKE_HINT`).
pub(crate) async fn signout(s: &Services, delete_client_prefix: bool) -> Result<(), CoreError> {
    signin_cancel(s);
    let l = Layout::of(s);
    // The prefix first: it is the step that can refuse, and the account stays signed in then.
    let prefix_deleted = if delete_client_prefix {
        super::manage::delete_steam_prefix(s).await?
    } else {
        false
    };
    let rec = read_account(&l)?;
    if let Some(rec) = &rec {
        let account = SteamAccountRef {
            steam_id: rec.steam_id.clone(),
        };
        match product_web(s) {
            Some(w) => {
                w.forget(&account).await?;
                if let Ok(p) = product(s) {
                    p.steamroom.forget(&rec.steam_id);
                }
                wtm_steam::auth::signout::remove_account_files(&l.steam(), &rec.steam_id)?;
            }
            None => {
                wtm_steam::auth::signout::sign_out(
                    secrets(s)?,
                    scope(s).as_deref(),
                    &l.steam(),
                    &rec.steam_id,
                )
                .await?;
            }
        }
        s.bus.emit(CoreEvent::Steam(SteamEvent::SignedOut));
    }
    if prefix_deleted {
        s.bus.emit(CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::Absent,
        }));
    }
    Ok(())
}

// ---- status and library -------------------------------------------------------------------------

/// Installed apps by id, from the acf files of every connected library folder (M4 WP-4.6 task
/// 5: `steam/libraries.toml`, the default folder first).
fn installed(l: &Layout) -> BTreeMap<u32, AppManifest> {
    super::titles::installed_everywhere(&l.data)
        .into_iter()
        .map(|(id, (m, _))| (id, m))
        .collect()
}

fn install_state(m: Option<&AppManifest>) -> AppInstallState {
    match m {
        Some(m) if m.is_installed() && m.is_updating() => AppInstallState::Updating,
        Some(m) if m.is_installed() => AppInstallState::Installed,
        _ => AppInstallState::Absent,
    }
}

/// `steam status`: local only (no network, no Keychain read).
pub(crate) async fn status(s: &Services) -> Result<SteamStatus, CoreError> {
    let l = Layout::of(s);
    let rec = read_account(&l)?;
    let all = super::titles::installed_all(&l.data);
    let inst: BTreeMap<u32, &AppManifest> = all
        .iter()
        .filter_map(|(id, v)| v.first().map(|(m, _)| (*id, m)))
        .collect();
    let mut ids: Vec<u32> = inst.keys().copied().collect();
    // A title whose only copy is in a folder that is not connected is listed absent, with
    // that folder (decision 28: `away_<appid>=`).
    let away = super::titles::away_titles(&l.data, &ids);
    ids.extend(away.iter().map(|(a, _)| *a));
    if let Some(r) = &rec {
        ids.extend(read_library(&l, &r.steam_id)?.iter().map(|a| a.appid));
    }
    ids.sort_unstable();
    ids.dedup();
    let client_state = match &s.seams.steam_client {
        Some(c) => c.state().await,
        // The product's client host reads files only (no Wine, no Keychain); nothing to read
        // before a Steam prefix exists.
        None if !injected(s) && super::manage::steam_prefix_on_disk(&s.root.data) => {
            match super::client::build(s, false).await {
                Ok(b) => wtm_model::SteamClientHost::state(&b.client).await,
                Err(e) => {
                    tracing::debug!(error = %e, "no client host for the status");
                    SteamClientState::Absent
                }
            }
        }
        None => SteamClientState::Absent,
    };
    Ok(SteamStatus {
        signed_in: rec.is_some(),
        persona: rec.as_ref().and_then(|r| r.persona.clone()),
        client_state,
        downloader: catalog_default_downloader(),
        keychain_service: keychain_service(scope(s).as_deref()),
        // Every folder of `steam/libraries.toml`, connected or not (contracts E13).
        library_folders: u32::try_from(super::titles::folders(&l.data).len()).unwrap_or(u32::MAX),
        apps: ids
            .into_iter()
            .map(|appid| SteamAppState {
                appid,
                state: install_state(inst.get(&appid).copied()),
                away: away
                    .iter()
                    .find(|(a, _)| *a == appid)
                    .map(|(_, f)| f.id.clone()),
                // The connected folders holding a copy that does not play (decision 28).
                extra: all
                    .get(&appid)
                    .map(|v| v.iter().skip(1).map(|(_, f)| f.id.clone()).collect())
                    .unwrap_or_default(),
            })
            .collect(),
    })
}

/// What the library view knows about one app besides the owned list.
struct AppFacts2 {
    class: Classification,
    needs_steam_client: bool,
    needs_launcher: bool,
}

/// `OwnedAppView.class` (M4 contracts D6, E5): the build wintomac plays, in `Platform`'s spelling;
/// none while no platform is known.
fn class_platform(c: Classification) -> Option<Platform> {
    match c {
        Classification::MacNative => Some(Platform::MacOs),
        Classification::Windows => Some(Platform::Windows),
        Classification::LinuxOnly => Some(Platform::Linux),
        Classification::Unknown => None,
    }
}

fn passes(f: SteamFilter, v: &OwnedAppView, x: &AppFacts2) -> bool {
    match f {
        SteamFilter::Installed => v.state != AppInstallState::Absent,
        SteamFilter::MacNative => x.class == Classification::MacNative,
        SteamFilter::LinuxOnly => x.class == Classification::LinuxOnly,
        // From an install's pre-download scan (§10.1), else PICS's cached launch entry (M4: the
        // refresh caches every owned title's), `titles::launcher_of`.
        SteamFilter::NeedsLauncher => x.needs_launcher,
        SteamFilter::NeedsSteamClient => x.needs_steam_client,
    }
}

/// Native macOS Steam's folder, when this data root may read it (§12.2 step 1): the user's own
/// for the production root; on any other root only a folder named by
/// `WINTOMAC_NATIVE_STEAM_DIR`, so scratch and dev roots never read the user's Steam files.
pub(crate) fn native_steam(s: &Services) -> Option<NativeSteam> {
    #[cfg(test)]
    if let Some(p) = lock(&TEST_NATIVE).get(&s.root.data) {
        return NativeSteam::at(p.clone());
    }
    native_steam_root(
        s.root.kind,
        std::env::var_os("HOME").as_deref(),
        std::env::var_os(NATIVE_STEAM_ENV).as_deref(),
    )
    .and_then(NativeSteam::at)
}

/// [`native_steam`]'s rule, from the data root's kind, `HOME` and [`NATIVE_STEAM_ENV`].
pub(crate) fn native_steam_root(
    kind: DataKind,
    home: Option<&std::ffi::OsStr>,
    named: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if kind == DataKind::Production {
        home.filter(|h| !h.is_empty())
            .map(|h| wtm_steam::native::default_root(Path::new(h)))
    } else {
        named.filter(|v| !v.is_empty()).map(PathBuf::from)
    }
}

/// A test's native Steam fixture per data root.
#[cfg(test)]
pub(crate) static TEST_NATIVE: LazyLock<Mutex<HashMap<PathBuf, PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Names native Steam's folder for a non-production data root (tests, a developer's check).
pub(crate) const NATIVE_STEAM_ENV: &str = "WINTOMAC_NATIVE_STEAM_DIR";

/// `steam library`: the cached owned list plus what is installed in any library folder, with the
/// platforms from the store cache (else PICS, else the depots, else the installed Windows depots)
/// and the Mac > Windows > Linux pick, narrowed by PICS's depots and the per-game source
/// (`titles::classify`, M4 task 3). A Mac title native Steam has installed is `installed` (it
/// plays there, §12.2 step 5). The launcher comes from the install's scan or PICS's launch entry
/// (`titles::launcher_of`, M4 task 10).
pub(crate) async fn library(
    s: &Services,
    q: SteamLibraryQuery,
) -> Result<SteamLibraryView, CoreError> {
    let l = Layout::of(s);
    let rec = need_account(&l)?;
    let inst = installed(&l);
    let store = StoreCache::read(&l.data);
    let native = native_steam(s).map(|n| n.installed()).unwrap_or_default();
    let launchers = super::titles::catalog_launchers();
    let mut by_id: BTreeMap<u32, (OwnedAppView, AppFacts2)> = BTreeMap::new();
    let mut add = |appid: u32, title: String| {
        if by_id.contains_key(&appid) {
            return;
        }
        let m = inst.get(&appid);
        let record = InstallRecord::read(&l.data, appid).ok().flatten();
        let pics = PicsSummary::read(&l.data, appid);
        let (platforms, class) = super::titles::classify(
            &l.data,
            appid,
            store.items.get(&appid),
            pics.as_ref(),
            m.is_some(),
        );
        let mut state = install_state(m);
        if state == AppInstallState::Absent
            && class == Classification::MacNative
            && native.contains_key(&appid)
        {
            state = AppInstallState::Installed;
        }
        let scan = record.as_ref().and_then(|r| r.scan.clone());
        let launcher = super::titles::launcher_of(scan.as_ref(), pics.as_ref(), launchers);
        by_id.entry(appid).or_insert((
            OwnedAppView {
                appid,
                title,
                state,
                platforms,
                class: class_platform(class),
                launcher: launcher.clone(),
            },
            AppFacts2 {
                class,
                // The scan's DRM, unless a recipe sets the key (it wins, as in the planner).
                needs_steam_client: scan.as_ref().is_some_and(|s| {
                    crate::services::compat::recipe_needs_steam_client(&GameId::steam(appid))
                        .unwrap_or(s.needs_steam_client)
                }),
                needs_launcher: launcher.is_some(),
            },
        ));
    };
    for a in read_library(&l, &rec.steam_id)? {
        add(a.appid, a.name);
    }
    for (id, m) in &inst {
        let title = if m.name.is_empty() {
            format!("App {id}")
        } else {
            m.name.clone()
        };
        add(*id, title);
    }
    let compare = if q.compare_client {
        Some(comparison(s, &l, &rec).await?)
    } else {
        None
    };
    Ok(SteamLibraryView {
        apps: by_id
            .into_values()
            .filter(|(v, x)| q.filter.is_none_or(|f| passes(f, v, x)))
            .map(|(v, _)| v)
            .collect(),
        compare,
    })
}

/// A test's CM answer per data root (an injected core has no CM otherwise).
#[cfg(test)]
pub(crate) static TEST_WIDE: LazyLock<Mutex<HashMap<PathBuf, Vec<OwnedApp>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The CM's owned list now (`CmApi::owned_games`, the product's wide request), the
/// `--compare-client` column the CLI keys call `wide`. The account's CM session, so no key.
async fn wide_owned(s: &Services, account: &SteamAccountRef) -> Result<Vec<OwnedApp>, CoreError> {
    #[cfg(test)]
    if let Some(apps) = lock(&TEST_WIDE).get(&s.root.data) {
        return Ok(apps.clone());
    }
    if injected(s) {
        return Err(CoreError::unsupported("no CM session in this core"));
    }
    let cm = product(s)?.steamroom.account(account)?.cm;
    cm.owned_games(&account.steam_id).await
}

fn compared(apps: Vec<(u32, String)>) -> Vec<ComparedApp> {
    apps.into_iter()
        .map(|(appid, title)| ComparedApp {
            appid,
            title,
            kind: None,
        })
        .collect()
}

/// `steam library --compare-client`: our cached list, the CM's answer now and the client's cache.
/// A list that cannot be had is left out, with the reason in the log.
async fn comparison(
    s: &Services,
    l: &Layout,
    rec: &AccountRecord,
) -> Result<SteamListComparison, CoreError> {
    let account = SteamAccountRef {
        steam_id: rec.steam_id.clone(),
    };
    let ours = read_library(l, &rec.steam_id)?;
    let wide = wide_owned(s, &account)
        .await
        .inspect_err(|e| {
            ask_rescan_on_refusal(&s.bus, e);
            tracing::warn!(error = %e, "no CM list to compare with");
        })
        .ok();
    let client = match super::manage::client_steam_dir(s).await {
        Some(dir) => read_client_apps(&dir)
            .inspect_err(|e| tracing::info!(error = %e, "no client list"))
            .ok(),
        None => None,
    };
    let c = compare_lists(&ours, wide.as_deref(), client.as_ref());
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Ok(SteamListComparison {
        ours: count(c.ours),
        wide: c.wide.map(count),
        client: c.client.map(count),
        only_wide: compared(c.only_wide),
        only_client: compared(c.only_client),
        only_ours: c
            .only_ours
            .into_iter()
            .map(|(appid, title, kind)| ComparedApp {
                appid,
                title,
                kind: Some(kind).filter(|k| !k.is_empty()),
            })
            .collect(),
        client_kinds: c
            .client_kinds
            .into_iter()
            .map(|(kind, n)| (kind, count(n)))
            .collect(),
    })
}

/// A test's store API and art fetcher per data root (an injected core has none otherwise).
#[cfg(test)]
pub(crate) static TEST_STORE: LazyLock<Mutex<HashMap<PathBuf, TestStore>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A test's store API and art fetcher.
#[cfg(test)]
pub(crate) type TestStore = (Arc<dyn wtm_steam::auth::web::WebApi>, Arc<dyn ArtFetcher>);

/// What a refresh enriches with (§12.2 step 4): the store's Web API, the art fetcher, PICS.
#[derive(Clone)]
struct Enrich {
    store: Option<Arc<dyn wtm_steam::auth::web::WebApi>>,
    art: Option<Arc<dyn ArtFetcher>>,
    pics: Option<Arc<dyn PicsSource>>,
    account: SteamAccountRef,
}

fn enrich_parts(s: &Services, account: &SteamAccountRef) -> Enrich {
    #[cfg(test)]
    if let Some((api, art)) = lock(&TEST_STORE).get(&s.root.data) {
        return Enrich {
            store: Some(api.clone()),
            art: Some(art.clone()),
            pics: pics(s, account),
            account: account.clone(),
        };
    }
    if injected(s) {
        return Enrich {
            store: None,
            art: None,
            pics: pics(s, account),
            account: account.clone(),
        };
    }
    let p = product(s).ok();
    Enrich {
        store: p
            .as_ref()
            .map(|p| p.api.clone() as Arc<dyn wtm_steam::auth::web::WebApi>),
        art: wtm_steam::art::HttpArtFetcher::new()
            .ok()
            .map(|f| Arc::new(f) as Arc<dyn ArtFetcher>),
        pics: pics(s, account),
        account: account.clone(),
    }
}

/// How long one PICS request of the refresh (a batch of up to `wtm_steam::pics::BATCH` apps)
/// may take.
const PICS_DEADLINE: Duration = Duration::from_secs(30);
/// How long a title's cached PICS facts stand before the refresh asks again when it is not
/// installed (its launch entries and platforms; an installed title is asked every refresh, for
/// the update badge).
const PICS_TTL_S: u64 = 7 * 24 * 3600;
/// The info line of a refresh that asks PICS for no batch (every owned, non-installed title has
/// a current cache inside [`PICS_TTL_S`]), in place of the `PICS batch` lines; row 70's S1 greps
/// it, so keep the text. It deliberately does not contain `PICS batch`.
const PICS_NONE_DUE: &str = "PICS refresh: no batch due";

/// Logs [`PICS_NONE_DUE`] when `batched` is empty; returns whether it did. Its wiring into
/// [`enrich`] and the rendered text are checked only by row 70's S1 rerun (no log capture here).
fn note_no_batch_due(owned: usize, installed: usize, batched: &[u32]) -> bool {
    if !batched.is_empty() {
        return false;
    }
    tracing::info!(
        owned,
        installed,
        ttl_days = PICS_TTL_S / 86_400,
        "{PICS_NONE_DUE}"
    );
    true
}

/// Pictures fetched at once.
const ART_PARALLEL: usize = 8;

/// Which apps the refresh asks PICS about, in id order: every installed one, one by one (the
/// update badge, Cloud facts; as in M3), then, in batches, every other owned one whose cache is
/// missing, from before M4 (schema 1), or older than [`PICS_TTL_S`] (launch entries, launcher
/// markers, depot platforms; M4 task 10).
fn pics_due(data: &Path, owned: &[u32], installed: &[u32], now: u64) -> (Vec<u32>, Vec<u32>) {
    let mut one_by_one = installed.to_vec();
    one_by_one.sort_unstable();
    one_by_one.dedup();
    let mut batched: Vec<u32> = owned
        .iter()
        .copied()
        .filter(|a| one_by_one.binary_search(a).is_err())
        .filter(|a| {
            PicsSummary::read(data, *a)
                .is_none_or(|p| !p.is_current() || now.saturating_sub(p.fetched_at) > PICS_TTL_S)
        })
        .collect();
    batched.sort_unstable();
    batched.dedup();
    (one_by_one, batched)
}

/// The store facts (cached), PICS of the installed and owned apps (batched, cached: the update
/// badge, Cloud facts, launch entries) and, in the background, the art. Best effort: a failure is
/// logged and the owned list stands.
async fn enrich(e: &Enrich, l: &Layout, apps: &[OwnedApp], bus: &Arc<EventBus>) {
    if let Some(api) = &e.store {
        let ids: Vec<u32> = apps.iter().map(|a| a.appid).collect();
        match get_items(api.as_ref(), &ids, "english", "US").await {
            Ok(items) => {
                let mut cache = StoreCache::read(&l.data);
                cache.merge(items.clone(), now_unix());
                if let Err(err) = cache.write(&l.data) {
                    tracing::warn!(error = %err, "the store cache was not written");
                }
                if let Some(f) = &e.art {
                    let cache = ArtCache::of_data(&l.data);
                    let (f, bus) = (f.clone(), bus.clone());
                    tokio::spawn(async move { refresh_art(&cache, items, f, &bus).await });
                }
            }
            Err(err) => tracing::warn!(error = %err, "no store facts this time"),
        }
    }
    if let Some(p) = &e.pics {
        let owned: Vec<u32> = apps.iter().map(|a| a.appid).collect();
        let inst: Vec<u32> = installed(l).into_keys().collect();
        let (one_by_one, batched) = pics_due(&l.data, &owned, &inst, now_unix());
        note_no_batch_due(owned.len(), one_by_one.len(), &batched);
        let keep = |appid: u32, r: Result<AppInfo, CoreError>| match r {
            Ok(info) => {
                let _ = PicsSummary::of(&info, now_unix()).write(&l.data);
                true
            }
            Err(err) if err.is_cancellation() => false,
            Err(err) => {
                tracing::debug!(appid, error = %err, "no PICS for an app");
                true
            }
        };
        // The installed titles one by one, as in M3: their update badge and Cloud facts never
        // wait on a batch.
        for appid in one_by_one {
            match tokio::time::timeout(PICS_DEADLINE, p.app_info(appid, Some(&e.account))).await {
                Ok(r) => {
                    if !keep(appid, r) {
                        return;
                    }
                }
                Err(_) => tracing::debug!(appid, "PICS timed out for an installed app"),
            }
        }
        for chunk in batched.chunks(wtm_steam::pics::BATCH) {
            match tokio::time::timeout(PICS_DEADLINE, p.app_infos(chunk, Some(&e.account))).await {
                Ok(answers) => {
                    for (appid, r) in answers {
                        if !keep(appid, r) {
                            return;
                        }
                    }
                }
                Err(_) => tracing::debug!(apps = chunk.len(), "a PICS batch timed out"),
            }
        }
    }
}

/// Fetches the art of `items` ([`ART_PARALLEL`] at a time) and announces each app whose
/// pictures changed (`LibraryEvent::ArtReady`). Returns how many pictures were fetched.
pub(crate) async fn refresh_art(
    cache: &ArtCache,
    items: Vec<StoreItem>,
    fetcher: Arc<dyn ArtFetcher>,
    bus: &Arc<EventBus>,
) -> u32 {
    let mut set = tokio::task::JoinSet::new();
    let mut fetched = 0;
    let mut queue = items.into_iter();
    loop {
        while set.len() < ART_PARALLEL {
            let Some(item) = queue.next() else { break };
            let (cache, f) = (cache.clone(), fetcher.clone());
            set.spawn(async move { (item.appid, cache.refresh(&item, f.as_ref()).await) });
        }
        let Some(done) = set.join_next().await else {
            break;
        };
        if let Ok((appid, r)) = done
            && r.fetched > 0
        {
            fetched += r.fetched;
            bus.emit(CoreEvent::Library(LibraryEvent::ArtReady {
                id: GameId::steam(appid),
            }));
        }
    }
    fetched
}

/// `steam library --refresh`: job `SteamRefreshLibrary` (§12.2 step 3).
pub(crate) fn library_refresh(s: &Services) -> Result<JobIdDto, CoreError> {
    let l = Layout::of(s);
    let rec = need_account(&l)?;
    let provider = library_provider(s)?;
    let bus = s.bus.clone();
    let enrich_with = enrich_parts(
        s,
        &SteamAccountRef {
            steam_id: rec.steam_id.clone(),
        },
    );
    let services = Arc::new(super::manage::owned(s));
    let job = s.jobs.start(
        &JobKind::SteamRefreshLibrary,
        crate::services::jobs::titles::label(
            &s.root.data,
            &JobKind::SteamRefreshLibrary,
            "Refresh the Steam library",
        ),
        move |cx: JobCx| {
            let (l, rec, provider, bus, enrich_with, services) = (
                l.clone(),
                rec.clone(),
                provider.clone(),
                bus.clone(),
                enrich_with.clone(),
                services.clone(),
            );
            async move {
                cx.check_cancelled()?;
                let account = SteamAccountRef {
                    steam_id: rec.steam_id.clone(),
                };
                cx.progress.step(1, 2, "library");
                let apps = provider
                    .owned(&account)
                    .await
                    .inspect_err(|e| ask_rescan_on_refusal(&bus, e))?;
                LibraryCache::write_apps(&l.library_cache(&rec.steam_id), &apps, now_unix())?;
                let changed = || {
                    bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                        ids: apps.iter().map(|a| GameId::steam(a.appid)).collect(),
                    }));
                };
                // The owned list is in the cache: the library shows it now, while the store
                // step (platforms, art) runs; that step's answers come with the second change.
                changed();
                cx.progress.step(2, 2, "store");
                enrich(&enrich_with, &l, &apps, &bus).await;
                changed();
                // The installed titles, with what PICS now says, join the Steam prefix's
                // AppDefaults floor (C15).
                super::manage::floor_all(&services).await;
                Ok(JobResult::SteamLibrary(SteamLibraryResult {
                    count: u32::try_from(apps.len()).unwrap_or(u32::MAX),
                }))
            }
        },
    );
    Ok(JobIdDto { job })
}

// ---- adopting a library folder ---------------------------------------------------------------

/// The titles of an adopted library `folder` (M4 task 6, `steam adopt`): every acf in its
/// `steamapps` whose installed depots are a Windows build (PICS's depot platforms; a Steam for Mac
/// or Linux library's copy is left out and logged), with the acf's language, DLC and branch as its
/// request; then every `common/<installdir>` without one that PICS's cached `installdir` of an
/// owned title names (case-insensitively), whose acf is written from PICS's public Windows depots
/// (the account's language, no DLC). Each gets an install record in this folder if it has none.
/// A title already installed in another folder is left out. Sorted app ids.
pub(crate) async fn adopt_titles(
    s: &Services,
    folder: &wtm_model::LibraryFolder,
    cx: &JobCx,
) -> Result<Vec<u32>, CoreError> {
    let l = Layout::of(s);
    let rec = need_account(&l)?;
    let account = SteamAccountRef {
        steam_id: rec.steam_id.clone(),
    };
    let steamapps = super::titles::steamapps(folder).ok_or_else(|| {
        CoreError::invalid_input(format!("the library folder {} is unusable", folder.id))
    })?;
    let elsewhere = |appid: u32| {
        super::titles::find_installed(&l.data, appid).is_some_and(|(f, _)| f.id != folder.id)
    };
    let mut adopted = Vec::new();
    let (with_acf, _) = AppManifest::scan(&steamapps);
    let mut dirs_taken: Vec<String> = Vec::new();
    let pics = pics(s, &account);
    for m in with_acf {
        cx.check_cancelled()?;
        dirs_taken.push(m.installdir.to_ascii_lowercase());
        if elsewhere(m.appid) || !wtm_steam::installs::safe_installdir(&m.installdir) {
            continue;
        }
        // A Steam for Mac (or Linux) library's copy is not a Windows build: adopting it would
        // turn its title into a Wine one and an update would write Windows depots over it.
        let installed: Vec<u32> = m.installed_depots.iter().map(|d| d.depot).collect();
        let platforms = match PicsSummary::read(&l.data, m.appid).filter(PicsSummary::is_current) {
            Some(p) => Some(p),
            None => match &pics {
                Some(p) => match p.app_info(m.appid, Some(&account)).await {
                    Ok(info) if info.appid == m.appid => {
                        let summary = PicsSummary::of(&info, now_unix());
                        let _ = summary.write(&l.data);
                        Some(summary)
                    }
                    Ok(_) => None,
                    Err(e) if e.is_cancellation() => return Err(e),
                    Err(_) => None,
                },
                None => None,
            },
        };
        if platforms.is_some_and(|p| {
            wtm_steam::pics::windows_build_installed(&p.depots, &installed) == Some(false)
        }) {
            tracing::warn!(
                appid = m.appid,
                "not adopted: its installed depots are not a Windows build"
            );
            continue;
        }
        adopt_record(
            &l.data,
            m.appid,
            &m.installdir,
            m.buildid,
            folder,
            &AdoptRequest::of_acf(&m, AppManifest::read_beta_key(&steamapps, m.appid)),
        )?;
        adopted.push(m.appid);
    }
    // Folders with no acf: an owned title's PICS `installdir`.
    let common = steamapps.join("common");
    let owned = read_library(&l, &rec.steam_id)?;
    if let (Ok(rd), Some(p)) = (std::fs::read_dir(&common), pics) {
        let names: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| !dirs_taken.contains(&n.to_ascii_lowercase()))
            .collect();
        for app in &owned {
            cx.check_cancelled()?;
            let Some(dir) = PicsSummary::read(&l.data, app.appid)
                .and_then(|p| p.installdir)
                .and_then(|d| names.iter().find(|n| n.eq_ignore_ascii_case(&d)).cloned())
            else {
                continue;
            };
            if elsewhere(app.appid) || adopted.contains(&app.appid) {
                continue;
            }
            let info = match p.app_info(app.appid, Some(&account)).await {
                Ok(i) => i,
                Err(e) if e.is_cancellation() => return Err(e),
                Err(e) => {
                    tracing::warn!(appid = app.appid, error = %e, "no PICS: not adopted");
                    continue;
                }
            };
            let language = default_language();
            let sel = match wtm_steam::pics::select_depots(
                &info,
                Platform::Windows,
                CpuArch::X86_64,
                &language,
                None,
                &[],
            ) {
                Ok(sel) => sel,
                Err(e) => {
                    tracing::warn!(appid = app.appid, error = %e, "no Windows depots: not adopted");
                    continue;
                }
            };
            let result = wtm_model::DepotResult {
                appid: app.appid,
                buildid: info.buildid(None),
                installed_depots: sel
                    .depots
                    .iter()
                    .map(|d| InstalledDepot {
                        depot: d.depot,
                        manifest: d.manifest.clone(),
                        size: wtm_model::Bytes(d.size.unwrap_or(0)),
                    })
                    .collect(),
                bytes_downloaded: wtm_model::Bytes(0),
                files: None,
            };
            let name = info.name.clone().unwrap_or_else(|| app.name.clone());
            let m = AppManifest::from_install(
                &result,
                &AcfInput {
                    name: &name,
                    installdir: &dir,
                    buildid: info.buildid(None).unwrap_or(0),
                    owner: Some(&rec.steam_id),
                    language: &language,
                    now_unix: now_unix(),
                },
            )?;
            m.write_to(&steamapps)?;
            let _ = PicsSummary::of(&info, now_unix()).write(&l.data);
            adopt_record(
                &l.data,
                app.appid,
                &dir,
                m.buildid,
                folder,
                &AdoptRequest {
                    language,
                    branch: None,
                    dlc: Vec::new(),
                },
            )?;
            adopted.push(app.appid);
        }
    }
    adopted.sort_unstable();
    adopted.dedup();
    Ok(adopted)
}

/// What an adopted title's updates repeat (§12.2 step 11): for an acf title, what the acf says
/// was installed (its language, its DLC depots' apps, its beta branch); for a folder whose acf
/// wintomac wrote from PICS, the user's language, the public branch and no DLC.
pub(crate) struct AdoptRequest {
    pub(crate) language: String,
    pub(crate) branch: Option<String>,
    pub(crate) dlc: Vec<u32>,
}

impl AdoptRequest {
    /// From a client's acf and its `BetaKey` (`AppManifest::read_beta_key`).
    pub(crate) fn of_acf(m: &AppManifest, branch: Option<String>) -> AdoptRequest {
        let mut dlc: Vec<u32> = m
            .installed_depots
            .iter()
            .filter_map(|d| d.dlcappid)
            .collect();
        dlc.sort_unstable();
        dlc.dedup();
        AdoptRequest {
            language: if m.language.trim().is_empty() {
                default_language()
            } else {
                m.language.clone()
            },
            branch,
            dlc,
        }
    }
}

/// The install record of an adopted title: kept when it has one (its downloader keeps its
/// updates), else a steamroom record in `folder` with `req` as its request (exactly those DLC,
/// never "every DLC": the user's Steam had installed these), marked as a write so the game page
/// offers Verify until the verification ends.
fn adopt_record(
    data: &Path,
    appid: u32,
    installdir: &str,
    buildid: u32,
    folder: &wtm_model::LibraryFolder,
    req: &AdoptRequest,
) -> Result<(), CoreError> {
    if InstallRecord::read(data, appid).ok().flatten().is_some() {
        return Ok(());
    }
    let now = now_unix();
    let mut r = InstallRecord::new(
        appid,
        DownloaderKind::Steamroom,
        &req.language,
        req.branch.as_deref(),
        installdir,
        now,
    );
    r.buildid = buildid;
    r.library = Some(folder.id.clone());
    r.dlc = req.dlc.clone();
    r.dlc_all = false;
    if let Some(p) = PicsSummary::read(data, appid) {
        r.entry = p
            .launch_entries()
            .first()
            .filter(|e| !e.is_url())
            .map(|e| e.executable.replace('\\', "/"));
    }
    r.mark_writing("adopt", now);
    r.write(data)
}

// ---- installs and the manifest-only scan --------------------------------------------------------

/// Steam's `UserConfig/language` from a POSIX locale (`de_DE.UTF-8` → `german`); `english` when
/// unknown (§12.2 step 6 "default from the macOS locale").
pub(crate) fn steam_language(locale: Option<&str>) -> String {
    let l = locale.unwrap_or("").to_ascii_lowercase();
    let (lang, region) = {
        let base = l.split(['.', '@']).next().unwrap_or("");
        let mut it = base.split(['_', '-']);
        (
            it.next().unwrap_or("").to_owned(),
            it.next().unwrap_or("").to_owned(),
        )
    };
    let s = match (lang.as_str(), region.as_str()) {
        ("de", _) => "german",
        ("fr", _) => "french",
        ("es", "mx" | "419" | "ar" | "co" | "cl" | "pe") => "latam",
        ("es", _) => "spanish",
        ("it", _) => "italian",
        ("ja", _) => "japanese",
        ("ko", _) => "koreana",
        ("zh", "tw" | "hk" | "mo") => "tchinese",
        ("zh", _) => "schinese",
        ("ru", _) => "russian",
        ("pt", "br") => "brazilian",
        ("pt", _) => "portuguese",
        ("pl", _) => "polish",
        ("nl", _) => "dutch",
        ("sv", _) => "swedish",
        ("da", _) => "danish",
        ("fi", _) => "finnish",
        ("nb" | "no", _) => "norwegian",
        ("tr", _) => "turkish",
        ("cs", _) => "czech",
        ("hu", _) => "hungarian",
        ("uk", _) => "ukrainian",
        ("th", _) => "thai",
        _ => "english",
    };
    s.to_owned()
}

fn default_language() -> String {
    let env = |k: &str| {
        std::env::var(k)
            .ok()
            .filter(|v| !v.is_empty() && v != "C" && v != "POSIX")
    };
    steam_language(env("LC_ALL").or_else(|| env("LANG")).as_deref())
}

/// A folder name for `steamapps/common/` when PICS has none: the title, made safe.
pub(crate) fn safe_installdir(name: &str, appid: u32) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.'&()!+,".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s
        .trim()
        .trim_start_matches('.')
        .trim()
        .chars()
        .take(100)
        .collect::<String>();
    if s.is_empty() || s == ".." {
        appid.to_string()
    } else {
        s
    }
}

/// `catalog/redists.toml` ids whose `_CommonRedist/` paths appear in `files`.
fn redists_in(files: &[String]) -> Vec<String> {
    let Ok(cat) = wtm_catalog::compiled() else {
        return vec![];
    };
    let lower: Vec<String> = files.iter().map(|f| f.to_ascii_lowercase()).collect();
    let mut out = Vec::new();
    for r in &cat.catalog().redists.redists {
        let hit = r.common_redist.iter().any(|p| {
            let want = format!("_commonredist/{}", p.to_ascii_lowercase());
            lower
                .iter()
                .any(|f| f == &want || f.ends_with(&format!("/{want}")))
        });
        if hit {
            out.push(r.id.clone());
        }
    }
    out
}

/// `steam_api.dll`/`steam_api64.dll` in the file list means Steamworks (§12.2 step 8). A
/// SteamStub `.bind` section needs the exe itself, so a manifest-only pass cannot see it.
pub(crate) fn drm_of(files: &[String]) -> DrmKind {
    let steamworks = files.iter().any(|f| {
        let base = f.rsplit('/').next().unwrap_or(f).to_ascii_lowercase();
        base == "steam_api.dll" || base == "steam_api64.dll"
    });
    if steamworks {
        DrmKind::Steamworks
    } else {
        DrmKind::None
    }
}

/// `DepotRequest.dlc` for a selection. `--dlc all` is every DLC the app's depots name (the
/// downloader installs the owned ones); it needs PICS, except with DepotDownloader, whose own
/// depot choice is every owned DLC. Without PICS, DepotDownloader cannot leave DLC out, so such a
/// request is refused instead of silently installing all of it.
pub(crate) fn dlc_list(
    sel: &DlcSelection,
    info: Option<&AppInfo>,
    kind: DownloaderKind,
) -> Result<Vec<u32>, CoreError> {
    let dd = kind == DownloaderKind::DepotDownloader;
    match (sel, info) {
        (DlcSelection::All, Some(i)) => {
            let mut v: Vec<u32> = i.depots.iter().filter_map(|d| d.dlcappid).collect();
            v.sort_unstable();
            v.dedup();
            Ok(v)
        }
        (DlcSelection::All, None) if dd => Ok(vec![]),
        (DlcSelection::All, None) => Err(CoreError::unsupported(
            "installing every DLC needs Steam's app info (PICS), which is not available",
        )),
        (DlcSelection::None | DlcSelection::Only { .. }, None) if dd => {
            Err(CoreError::unsupported(
                "DepotDownloader can leave DLC out only with Steam's app info (PICS), which is not available now; use --dlc all or try again",
            ))
        }
        (DlcSelection::None, _) => Ok(vec![]),
        (DlcSelection::Only { ids }, _) => Ok(ids.clone()),
    }
}

/// What an install or scan needs to know about the app before downloading.
struct AppFacts {
    name: String,
    installdir: String,
    buildid: u32,
    info: Option<AppInfo>,
}

async fn app_facts(
    s: &Services,
    l: &Layout,
    rec: &AccountRecord,
    appid: u32,
    branch: Option<&str>,
    kind: DownloaderKind,
) -> Result<AppFacts, CoreError> {
    futures_facts(s, l, rec, appid, branch, kind)
        .resolve()
        .await
}

fn request(
    steamapps: &Path,
    appid: u32,
    f: &AppFacts,
    o: &InstallOptions,
    kind: DownloaderKind,
    manifest_only: bool,
) -> Result<DepotRequest, CoreError> {
    let dest = UnixPath::new(steamapps.join("common").join(&f.installdir))
        .map_err(|e| CoreError::internal(format!("install path: {e}")))?;
    Ok(DepotRequest {
        appid,
        platform: Platform::Windows,
        arch: CpuArch::X86_64,
        dest,
        dlc: dlc_list(
            o.dlc.as_ref().unwrap_or(&DlcSelection::All),
            f.info.as_ref(),
            kind,
        )?,
        language: o.language.clone().unwrap_or_else(default_language),
        branch: o
            .branch
            .clone()
            .filter(|b| !b.eq_ignore_ascii_case("public")),
        manifest_only,
    })
}

/// The steps of an install job (`JobEvent::Step` labels; the post-download ones are from the
/// UI's `PREPARING_STEPS`, CCR-3.5-3).
const INSTALL_STEPS: [&str; 5] = ["scan", "download", "acf", "settings", "dependencies"];

fn step(cx: &JobCx, label: &str) {
    let n = INSTALL_STEPS.iter().position(|s| *s == label).unwrap_or(0);
    cx.progress.step(
        u16::try_from(n + 1).unwrap_or(1),
        u16::try_from(INSTALL_STEPS.len()).unwrap_or(1),
        label,
    );
}

/// The pre-download scan (§10.1) of a manifest-only file list: DRM, launcher, anti-cheat and
/// redistributables, with PICS's launch entry and `osarch`.
pub(crate) fn pre_scan(files: &[String], info: Option<&AppInfo>) -> PreScan {
    let ix = wtm_pe::FileIndex::from_list(files.iter().map(String::as_str));
    let entry = info.and_then(|i| i.launch_for(Platform::Windows).first().copied().cloned());
    let launch = wtm_pe::ManifestLaunch {
        exe: entry.as_ref().map(|e| e.executable.clone()),
        osarch: entry.as_ref().and_then(|e| e.osarch).and_then(|a| match a {
            64 => Some(wtm_model::Bitness::X64),
            32 => Some(wtm_model::Bitness::X86),
            _ => None,
        }),
        markers: entry
            .iter()
            .flat_map(|e| [Some(e.executable.clone()), e.arguments.clone()])
            .flatten()
            .collect(),
    };
    let profile = match wtm_catalog::compiled() {
        Ok(cat) => wtm_pe::scan_manifest(&ix, &launch, &wtm_pe::ScanCatalog::new(cat.catalog())),
        Err(_) => wtm_pe::scan_manifest(
            &ix,
            &launch,
            &wtm_pe::ScanCatalog {
                launchers: &[],
                redists: &[],
            },
        ),
    };
    let drm = profile.drm.clone().unwrap_or(DrmKind::Unknown);
    PreScan {
        needs_steam_client: PreScan::routes_to_steam(&drm),
        drm: drm.key().to_owned(),
        launcher: profile.launcher.clone(),
        anticheat: profile.anticheat.first().cloned(),
        redists: profile.redists.clone(),
    }
}

/// What a resumed install or update asks for: the request its interrupted run recorded before it
/// wrote anything, on the same downloader, into the same library folder (while
/// `steam/libraries.toml` still lists it). The title need not have finished installing, which is
/// the difference from [`repeat_request`] through [`installed_record`].
pub(crate) fn resume_options(data: &Path, appid: u32) -> InstallOptions {
    InstallRecord::read(data, appid)
        .ok()
        .flatten()
        .map_or_else(InstallOptions::default, |r| {
            let mut o = repeat_request(InstallOptions::default(), &r);
            o.downloader = Some(r.downloader);
            // A folder whose disk is not connected is left out (decision 28): Resume then
            // installs into the default folder, as Install does, instead of being refused.
            o.library = super::titles::recorded_folder(data, appid)
                .filter(super::titles::connected)
                .map(|f| f.id);
            o
        })
}

/// What an install of a title whose only copy is away asks for (decision 28): what the caller
/// leaves unset comes from its install record ([`repeat_request`]: branch, language, DLC), so the
/// copy installed again matches the one on the disk that is not connected.
pub(crate) fn repeat_recorded(data: &Path, appid: u32, o: InstallOptions) -> InstallOptions {
    match InstallRecord::read(data, appid).ok().flatten() {
        Some(r) => repeat_request(o, &r),
        None => o,
    }
}

/// `appid`'s install record, when it is installed: its downloader owns the updates and its
/// request is what they repeat (§12.2 step 11).
fn installed_record(l: &Layout, appid: u32) -> Option<InstallRecord> {
    let installed = installed(l)
        .get(&appid)
        .is_some_and(AppManifest::is_installed);
    installed
        .then(|| InstallRecord::read(&l.data, appid).ok().flatten())
        .flatten()
}

/// An update is the install again (§12.2 step 11): what the caller leaves unset comes from the
/// record, so a plain "Update" or `steam install <id>` keeps a title on its branch, language and
/// DLC. A value the caller gives wins and is recorded (`--branch public` leaves a beta).
fn repeat_request(mut o: InstallOptions, r: &InstallRecord) -> InstallOptions {
    o.language.get_or_insert_with(|| r.language.clone());
    o.branch = o.branch.or_else(|| r.branch.clone());
    o.dlc.get_or_insert_with(|| {
        if r.dlc_all {
            DlcSelection::All
        } else {
            DlcSelection::Only { ids: r.dlc.clone() }
        }
    });
    o
}

/// `steam install`: job `SteamInstall` (or `SteamUpdate` for an installed app, §12.2 steps 6–11):
/// under `locks/steamapp-<id>.lock`, the pre-download scan on the manifest-only file list, the
/// download, the acf with `AutoUpdateBehavior = 1`, the install record (update ownership, the
/// request, the scan, PICS's Cloud facts and launch entry), then the dependencies stage. The
/// downloader that installed an app owns its updates: another one is refused (`Conflict`), and an
/// update repeats the recorded request ([`repeat_request`]).
///
/// M4 (WP-4.6 task 5): it writes into `folder` (`<root>/<subdir>/steamapps`), records the folder,
/// and checks the space there first (`JobCx::preflight_at`, the depots' size from the
/// manifest-only pass plus 10 %, or the growth for an update), before any file is written.
#[cfg(test)]
pub(crate) fn install(s: &Services, appid: u32, o: InstallOptions) -> Result<JobIdDto, CoreError> {
    let folder = wtm_model::LibraryFolder::default_of(&s.root.data)
        .map_err(|e| CoreError::internal(format!("the default library folder: {e}")))?;
    install_into(s, appid, o, folder)
}

/// [`install`] into the library folder `folder`.
pub(crate) fn install_into(
    s: &Services,
    appid: u32,
    o: InstallOptions,
    folder: wtm_model::LibraryFolder,
) -> Result<JobIdDto, CoreError> {
    let l = Layout::of(s);
    let steamapps = super::titles::steamapps(&folder).ok_or_else(|| {
        CoreError::invalid_input(format!(
            "the library folder {} names an unusable folder {:?}",
            folder.id, folder.subdir
        ))
    })?;
    let rec = need_account(&l)?;
    let account = SteamAccountRef {
        steam_id: rec.steam_id.clone(),
    };
    let recorded = installed_record(&l, appid);
    let owner = recorded.as_ref().map(|r| r.downloader);
    let o = match &recorded {
        Some(r) => repeat_request(o, r),
        None => o,
    };
    if let (Some(owner), Some(asked)) = (owner, o.downloader)
        && owner != asked
    {
        return Err(CoreError::conflict(format!(
            "app {appid} was installed with {}, which owns its updates; uninstall it first to \
             switch to {}",
            owner.key(),
            asked.key()
        )));
    }
    let (kind, dl) = pick_downloader(s, o.downloader.or(owner), &account)?;
    let facts = futures_facts(s, &l, &rec, appid, o.branch.as_deref(), kind);
    let bus = s.bus.clone();
    let data = s.root.data.clone();
    let services = Arc::new(super::manage::owned(s));
    let (job_kind, label) = if owner.is_some() {
        (
            JobKind::SteamUpdate(appid),
            format!("Update Steam app {appid}"),
        )
    } else {
        (
            JobKind::SteamInstall(appid),
            format!("Install Steam app {appid}"),
        )
    };
    let label = crate::services::jobs::titles::label(&s.root.data, &job_kind, label);
    let job = s.jobs.start(&job_kind, label, move |cx: JobCx| {
        let (rec, dl, bus, data, o, facts, services, steamapps, folder) = (
            rec.clone(),
            dl.clone(),
            bus.clone(),
            data.clone(),
            o.clone(),
            facts.clone(),
            services.clone(),
            steamapps.clone(),
            folder.clone(),
        );
        async move {
            let started = Instant::now();
            cx.check_cancelled()?;
            let _lock = AppLock::try_acquire(&data, appid)?;
            // Again under the lock: a launch holds it until its session is journaled.
            super::manage::refuse_running(&data, appid, "update it").await?;
            let f = facts.resolve().await?;
            let req = request(&steamapps, appid, &f, &o, kind, false)?;
            let now = now_unix();
            let mut record = InstallRecord::read(&data, appid)
                .ok()
                .flatten()
                .filter(|r| r.downloader == kind)
                .unwrap_or_else(|| {
                    InstallRecord::new(
                        appid,
                        kind,
                        &req.language,
                        req.branch.as_deref(),
                        &f.installdir,
                        now,
                    )
                });
            // The request goes in before anything is written, so an interrupted run can repeat
            // it (`resume_options`).
            record.language = req.language.clone();
            record.branch = req.branch.clone();
            record.dlc = req.dlc.clone();
            record.dlc_all = matches!(o.dlc, None | Some(DlcSelection::All));
            record.library = Some(folder.id.clone());
            record.mark_writing(if owner.is_some() { "update" } else { "install" }, now);
            record.write(&data)?;

            // An update remembers the routing it had (§12.2 step 11, M4 task 4): when the new
            // pre-download scan flips `needs_steam_client`, the saves follow the title into its
            // new prefix.
            let routed_before = if owner.is_some() {
                let scan_before = record.scan.as_ref().map(|s| s.needs_steam_client);
                let prefix_before = planned_prefix(&services, appid).await;
                scan_before.zip(prefix_before)
            } else {
                None
            };

            // 1. The pre-download scan (§10.1, §12.2 step 8) on the manifest-only file list.
            step(&cx, "scan");
            if dl.caps().manifest_only {
                let mut manifest = req.clone();
                manifest.manifest_only = true;
                match dl.install(&manifest, &cx).await {
                    Ok(m) => {
                        let scan = pre_scan(m.files.as_deref().unwrap_or_default(), f.info.as_ref());
                        tracing::info!(appid, drm = %scan.drm, launcher = ?scan.launcher, anticheat = ?scan.anticheat, redists = ?scan.redists, "pre-download scan");
                        record.scan = Some(scan);
                        // The space on the folder's volume, before anything is written (§5
                        // "Storage", M4 R6): the depots' size, or what an update adds.
                        let new: u64 = m.installed_depots.iter().map(|d| d.size.0).sum();
                        let old: u64 = AppManifest::read_from(&steamapps, appid)
                            .ok()
                            .flatten()
                            .map_or(0, |a| a.installed_depots.iter().map(|d| d.size).sum());
                        let at = existing_ancestor(&steamapps.join("common"));
                        if let Ok(at) = UnixPath::new(&at) {
                            cx.preflight_at(
                                &at,
                                wtm_store::space::steam_install(wtm_model::Bytes(
                                    new.saturating_sub(old),
                                )),
                            )
                            .await?;
                        }
                    }
                    Err(e) if e.is_cancellation() => return Err(e),
                    // A refused sign-in fails the download too: ask for the scan now.
                    Err(e) if e.message == sauth::web::RESCAN => {
                        ask_rescan_on_refusal(&bus, &e);
                        return Err(e);
                    }
                    Err(e) => tracing::warn!(appid, error = %e, "no pre-download scan"),
                }
            }

            // 2. The download.
            step(&cx, "download");
            let r = dl
                .install(&req, &cx)
                .await
                .inspect_err(|e| ask_rescan_on_refusal(&bus, e))?;
            cx.check_cancelled()?;

            // 3. The app manifest (§12.2 step 7).
            step(&cx, "acf");
            let m = AppManifest::from_install(
                &r,
                &AcfInput {
                    name: &f.name,
                    installdir: &f.installdir,
                    buildid: f.buildid,
                    owner: Some(&rec.steam_id),
                    language: &req.language,
                    now_unix: now_unix(),
                },
            )?;
            m.write_to(&steamapps)?;
            cleanup_dd_state(req.dest.as_path())?;

            // 4. The install record: update ownership, the request, Cloud, the launch entry.
            step(&cx, "settings");
            record.downloader = kind;
            record.buildid = m.buildid;
            record.installdir = f.installdir.clone();
            record.updated_at = now_unix();
            if let Some(info) = &f.info {
                record.cloud = CloudFacts::from_info(info);
                record.entry = info
                    .launch_for(Platform::Windows)
                    .first()
                    .and_then(|e| super::manage::entry_from_pics(req.dest.as_path(), &e.executable));
                let _ = PicsSummary::of(info, now_unix()).write(&data);
            }
            record.writing = None;
            record.write(&data)?;

            // 5. The dependencies stage (§12.2 step 6): best effort, recorded.
            step(&cx, "dependencies");
            let deps =
                super::manage::dependencies(&services, appid, super::manage::Stage::Install, &cx)
                    .await;
            if !deps.needs.is_empty() || deps.pending.is_some() {
                tracing::info!(appid, needs = ?deps.needs, pending = ?deps.pending, "dependencies");
            }
            // After that stage, which makes the title's target prefix when it can.
            if let Some(from) = routing_flipped(
                routed_before,
                record.scan.as_ref().map(|s| s.needs_steam_client),
            ) {
                migrate_after_update(&services, appid, from).await;
            }
            // Its exes join the Steam prefix's AppDefaults floor (C15), whichever prefix the
            // library plans it into: Valve's Play can start it there.
            super::manage::floor_one(&services, appid).await;

            // A stop in that stage ends the job here: a restart of the client takes a live job.
            if cx.check_cancelled().is_err() {
                bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                    ids: vec![GameId::steam(appid)],
                }));
                return Err(CoreError::cancelled());
            }

            // 6. A running client has not seen the acf (§12.2 step 7): show it, or say so.
            let client_restart = super::manage::show_to_client(&services, appid, &f.name, &cx).await;

            bus.emit(CoreEvent::Library(LibraryEvent::Changed {
                ids: vec![GameId::steam(appid)],
            }));
            Ok(JobResult::SteamInstall(SteamInstallResult {
                appid,
                state: AppInstallState::Installed,
                downloader: kind,
                downloaded: r.bytes_downloaded,
                elapsed: Millis(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
                client_restart,
                library: folder.id.clone(),
            }))
        }
    });
    Ok(JobIdDto { job })
}

/// The prefix the library plans `appid` into now, if it plans at all.
async fn planned_prefix(s: &Services, appid: u32) -> Option<wtm_model::PrefixId> {
    crate::services::library::launch_plan(
        s,
        crate::api::PlanTarget::Game(GameId::steam(appid)),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await
    .inspect_err(|e| tracing::debug!(appid, error = %e, "no plan for the routing check"))
    .ok()
    .map(|p| p.prefix)
}

/// The prefix an update moved the title out of (M4 task 4): `before` is the routing the record's
/// scan had and the prefix the title was planned into before the update, `now` the new
/// pre-download scan's `needs_steam_client`. `None` when it did not flip, or either is unknown.
pub(crate) fn routing_flipped(
    before: Option<(bool, wtm_model::PrefixId)>,
    now: Option<bool>,
) -> Option<wtm_model::PrefixId> {
    let (needed, from) = before?;
    (needed != now?).then_some(from)
}

/// Whether an update's routing flip moves the saves from `from` to `to` (M4 task 4; review of
/// WP-4.6): only out of a game's own prefix into the Steam prefix, which is what `MigrateSaves`
/// copies (a game prefix's whole Windows profile, §7.6, `prefix::migrate_saves`). The other way
/// the Steam prefix's profile holds every title's saves and the client's own data, so nothing is
/// copied: the saves stay in the Steam prefix, which stays as it is.
pub(crate) fn saves_follow(from: &wtm_model::PrefixId, to: &wtm_model::PrefixId) -> bool {
    from != to
        && from.kind() == wtm_model::PrefixIdKind::Game
        && to.kind() == wtm_model::PrefixIdKind::Steam
}

/// An update flipped the title's routing (its pre-download scan's `needs_steam_client`, M4 task
/// 4; §12.2 step 11): out of its own prefix into the Steam prefix, its saves follow
/// (`MigrateSaves`, newer files only; the old prefix stays). The other way is logged only
/// ([`saves_follow`]). Best effort: a target that does not exist yet is logged, and the job's own
/// failures are its own.
async fn migrate_after_update(s: &Services, appid: u32, from: wtm_model::PrefixId) {
    let Some(to) = planned_prefix(s, appid).await.filter(|to| *to != from) else {
        return;
    };
    if !saves_follow(&from, &to) {
        tracing::info!(
            appid, %from, %to,
            "an update moved the routing out of the Steam prefix; the saves stay there"
        );
        return;
    }
    match crate::services::prefix::migrate_saves(s, from.clone(), to.clone()).await {
        Ok(j) => {
            tracing::info!(appid, %from, %to, job = %j.job, "an update moved the routing; saves follow")
        }
        Err(e) => {
            tracing::warn!(appid, %from, %to, error = %e, "an update moved the routing; saves stay")
        }
    }
}

/// `path`, or its nearest ancestor that exists (what a space check can ask the volume about
/// before the folder is made).
fn existing_ancestor(path: &Path) -> PathBuf {
    let mut p = path.to_path_buf();
    while !p.exists() {
        match p.parent() {
            Some(parent) if parent != p => p = parent.to_path_buf(),
            _ => break,
        }
    }
    p
}

/// The app facts, resolved inside the job (PICS may need the network).
#[derive(Clone)]
struct FactsFuture {
    layout: Layout,
    rec: AccountRecord,
    appid: u32,
    branch: Option<String>,
    pics: Option<Arc<dyn PicsSource>>,
    /// The downloader the facts are for: DepotDownloader works without PICS (title-derived
    /// folder, acf `buildid 0`), the others need it.
    kind: DownloaderKind,
}

fn futures_facts(
    s: &Services,
    l: &Layout,
    rec: &AccountRecord,
    appid: u32,
    branch: Option<&str>,
    kind: DownloaderKind,
) -> FactsFuture {
    let account = SteamAccountRef {
        steam_id: rec.steam_id.clone(),
    };
    FactsFuture {
        layout: l.clone(),
        rec: rec.clone(),
        appid,
        branch: branch.map(str::to_owned),
        pics: pics(s, &account),
        kind,
    }
}

impl FactsFuture {
    async fn resolve(&self) -> Result<AppFacts, CoreError> {
        let account = SteamAccountRef {
            steam_id: self.rec.steam_id.clone(),
        };
        let info = match &self.pics {
            Some(p) => match p.app_info(self.appid, Some(&account)).await {
                Ok(i) => Some(i),
                // DepotDownloader installs without PICS (its own depot choice; `dlc_list` refuses
                // a request it could not honour).
                Err(e) if self.kind == DownloaderKind::DepotDownloader && !e.is_cancellation() => {
                    None
                }
                Err(e) => return Err(e),
            },
            None => None,
        };
        facts_from(
            &self.layout,
            &self.rec,
            self.appid,
            self.branch.as_deref(),
            info,
        )
    }
}

fn facts_from(
    l: &Layout,
    rec: &AccountRecord,
    appid: u32,
    branch: Option<&str>,
    info: Option<AppInfo>,
) -> Result<AppFacts, CoreError> {
    let cached = read_library(l, &rec.steam_id)?
        .into_iter()
        .find(|a| a.appid == appid)
        .map(|a| a.name);
    let name = info
        .as_ref()
        .and_then(|i| i.name.clone())
        .or(cached)
        .unwrap_or_else(|| format!("App {appid}"));
    // What PICS says lands in `steamapps/common/<installdir>`, so it is checked before anything is
    // written: joined as it comes, an absolute path or `..` would put the depot elsewhere.
    let installdir = match info.as_ref().and_then(|i| i.installdir.clone()) {
        Some(dir) if !wtm_steam::installs::safe_installdir(&dir) => {
            return Err(CoreError::integrity(format!(
                "Steam names the install folder {dir:?} for app {appid}"
            )));
        }
        Some(dir) => dir,
        None => safe_installdir(&name, appid),
    };
    let buildid = info.as_ref().and_then(|i| i.buildid(branch)).unwrap_or(0);
    Ok(AppFacts {
        name,
        installdir,
        buildid,
        info,
    })
}

/// `steam scan <appid> --manifest-only`: the depot file list, read without installing anything
/// (§10.1 pre-download scan): `drm=` from `steam_api*`, `redists=` from `_CommonRedist/`.
pub(crate) async fn scan_manifest_only(s: &Services, appid: u32) -> Result<ScanView, CoreError> {
    let l = Layout::of(s);
    let rec = need_account(&l)?;
    let account = SteamAccountRef {
        steam_id: rec.steam_id.clone(),
    };
    let o = InstallOptions::default();
    let (kind, dl) = pick_downloader(s, None, &account)?;
    let f = app_facts(s, &l, &rec, appid, None, kind).await?;
    let req = request(&l.steamapps(), appid, &f, &o, kind, true)?;
    let r = dl.install(&req, &JobCx::detached()).await?;
    let files = r.files.unwrap_or_default();
    Ok(manifest_scan_view(appid, &files, f.info.as_ref()))
}

/// The `ScanView` of a manifest-only pass: `drm=steamworks` from `steam_api(64).dll` (or the
/// third-party launcher the scan finds), else `none` (a `.bind` section needs the exe); the
/// launcher, anti-cheat, engine and bitness from `wtm_pe::scan_manifest`; `redists=` the catalog
/// ids the depot ships (unknown installers are the dependencies stage's "Needs:").
pub(crate) fn manifest_scan_view(appid: u32, files: &[String], info: Option<&AppInfo>) -> ScanView {
    let ix = wtm_pe::FileIndex::from_list(files.iter().map(String::as_str));
    let launch = wtm_pe::ManifestLaunch {
        exe: info.and_then(|i| {
            i.launch_for(Platform::Windows)
                .first()
                .map(|e| e.executable.clone())
        }),
        ..wtm_pe::ManifestLaunch::default()
    };
    let profile = wtm_catalog::compiled()
        .ok()
        .map(|c| wtm_pe::scan_manifest(&ix, &launch, &wtm_pe::ScanCatalog::new(c.catalog())));
    let drm = match profile.as_ref().and_then(|p| p.drm.clone()) {
        Some(d @ DrmKind::ThirdPartyLauncher(_)) => d,
        _ => drm_of(files),
    };
    let mut redists = redists_in(files);
    if let Some(p) = &profile {
        redists.extend(
            p.redists
                .iter()
                .filter(|r| !r.starts_with("unknown:"))
                .cloned(),
        );
    }
    redists.sort();
    redists.dedup();
    ScanView {
        game: GameId::steam(appid),
        api: profile.as_ref().and_then(|p| p.apis.iter().next().copied()),
        bitness: profile.as_ref().and_then(|p| p.bitness),
        engine: profile.as_ref().and_then(|p| p.engine.clone()),
        drm,
        anticheat: profile.as_ref().and_then(|p| p.anticheat.first().cloned()),
        launcher: profile.as_ref().and_then(|p| p.launcher.clone()),
        redists,
        manifest_only: true,
    }
}

#[cfg(test)]
mod tests;
