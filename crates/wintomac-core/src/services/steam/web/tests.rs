//! The Steam web services over the testkit fakes (no network, no Keychain), and the product
//! core's local paths (status, library and sign-out without an account touch neither).

use super::*;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use wtm_testkit::contract::harnesses::test_account;
use wtm_testkit::fakes::{
    FakeLibraryProvider, FakeSecretStore, FakeSteamAuth, FakeSteamDownloader, PollStep,
    RecordingSink,
};

/// PICS for 588430 (a synthetic answer): its own `installdir`, a public build, one Windows depot
/// and a DLC (600000).
const APPINFO_588430: &str = r#""appinfo"
{
	"appid"		"588430"
	"common"
	{
		"name"		"Fallout Shelter"
		"type"		"Game"
		"oslist"		"windows"
	}
	"config"
	{
		"installdir"		"FalloutShelter"
	}
	"depots"
	{
		"588431"
		{
			"config"
			{
				"oslist"		"windows"
			}
			"manifests"
			{
				"public"		"7604377918839582995"
			}
		}
		"588435"
		{
			"dlcappid"		"600000"
			"manifests"
			{
				"public"		"5555"
			}
		}
		"branches"
		{
			"public"
			{
				"buildid"		"20123456"
			}
		}
	}
}
"#;

struct FakePics;

#[async_trait::async_trait]
impl PicsSource for FakePics {
    async fn app_info(
        &self,
        appid: u32,
        _account: Option<&SteamAccountRef>,
    ) -> Result<AppInfo, CoreError> {
        wtm_steam::pics::parse_pics_buffer(appid, APPINFO_588430.as_bytes())
    }
}

/// Gives the injected core of `data` a PICS source (the product's is steamroom).
fn with_pics(data: &Path) {
    lock(&TEST_PICS).insert(data.to_path_buf(), Arc::new(FakePics));
}

struct Env {
    _tmp: tempfile::TempDir,
    s: Services,
    events: Arc<RecordingSink>,
    secrets: Arc<FakeSecretStore>,
    downloader: Arc<FakeSteamDownloader>,
    library: Arc<FakeLibraryProvider>,
}

fn env_with(auth: FakeSteamAuth) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let bus = EventBus::new();
    let events = RecordingSink::new();
    bus.add(events.clone());
    let secrets = Arc::new(FakeSecretStore::new());
    let downloader = Arc::new(FakeSteamDownloader::steamroom());
    let library = Arc::new(FakeLibraryProvider::new().with(
        test_account(0),
        vec![
            OwnedApp {
                appid: 588_430,
                name: "Fallout Shelter".into(),
                playtime_minutes: 12,
                last_played: Some(1_790_000_000),
            },
            OwnedApp {
                appid: 356_670,
                name: "Spooky's Jump Scare Mansion".into(),
                playtime_minutes: 0,
                last_played: None,
            },
        ],
    ));
    let seams = Seams::new()
        .with_steam_auth(Arc::new(auth))
        .with_secrets(secrets.clone())
        .with_library(library.clone())
        .with_downloader(downloader.clone());
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(tmp.path().join("data")),
        seams,
    };
    with_pics(&s.root.data);
    Env {
        _tmp: tmp,
        s,
        events,
        secrets,
        downloader,
        library,
    }
}

fn env() -> Env {
    env_with(FakeSteamAuth::approving(test_account(0)))
}

fn steam_events(e: &Env) -> Vec<SteamEvent> {
    e.events
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            CoreEvent::Steam(x) => Some(x),
            _ => None,
        })
        .collect()
}

async fn signed_in() -> Env {
    let e = env();
    signin_wait(&e.s, Some(30)).await.unwrap();
    e
}

#[tokio::test(start_paused = true)]
async fn steam_status_before_sign_in_is_local_and_names_the_scoped_keychain_service() {
    let e = env();
    let st = status(&e.s).await.unwrap();
    assert!(!st.signed_in);
    assert_eq!(st.client_state, SteamClientState::Absent);
    assert_eq!(st.downloader, DownloaderKind::Steamroom);
    let sha8 = sauth::keychain_scope(false, &e.s.root.data).unwrap();
    assert_eq!(
        st.keychain_service,
        format!("io.github.dsgallups.wintomac.steam.dev-{sha8}")
    );
    assert!(st.apps.is_empty());
    assert!(!e.s.root.data.exists(), "a status creates nothing");
    assert_eq!(keychain_service(None), "io.github.dsgallups.jmac.steam");
}

/// M4.5, 2026-11-28: the UI keeps the client state a status read until an event says otherwise.
/// A read that caught the client at Valve's window (or on its way) is followed: once the client
/// logs on (the user signed in there, or a remembered login finished after the read), one
/// `ClientState { Ready }` reaches the UI and the game page's sign-in card goes. A second read
/// while it follows starts no second follow; a settled read starts none.
#[tokio::test(start_paused = true)]
async fn steam_status_follows_a_client_it_caught_on_its_way_until_it_settles() {
    let mut e = env();
    let host = Arc::new(wtm_testkit::fakes::FakeSteamClientHost::new(
        SteamClientState::NeedsLogin,
        true,
    ));
    e.s.seams = e.s.seams.clone().with_steam_client(host.clone());
    let ready = SteamEvent::ClientState {
        state: SteamClientState::Ready,
    };
    let client_events = |e: &Env| {
        steam_events(e)
            .into_iter()
            .filter(|x| matches!(x, SteamEvent::ClientState { .. }))
            .collect::<Vec<_>>()
    };
    for _ in 0..2 {
        let st = crate::services::steam::steam_status(&e.s).await.unwrap();
        assert_eq!(st.client_state, SteamClientState::NeedsLogin);
    }
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(client_events(&e).is_empty(), "the user is signing in");
    host.set_state(SteamClientState::Ready);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        client_events(&e),
        std::slice::from_ref(&ready),
        "one follow, one event"
    );
    // Ready already: nothing to follow.
    crate::services::steam::steam_status(&e.s).await.unwrap();
    host.set_state(SteamClientState::Stopped);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(client_events(&e), [ready]);
}

/// Whether a status's follow follows the client of `e`'s data root now.
fn following(e: &Env) -> bool {
    lock(&crate::services::steam::FOLLOWING).contains(&e.s.root.data)
}

fn client_states(e: &Env) -> Vec<SteamClientState> {
    steam_events(e)
        .into_iter()
        .filter_map(|x| match x {
            SteamEvent::ClientState { state } => Some(state),
            _ => None,
        })
        .collect()
}

/// The review of fix/m45-steam-autologin, item 3: the follow ends when the app's quit begins (it
/// runs on the root's cancel of its client starts, which the quit cancels at once,
/// `manage::idle_stop`), and one begun after that ends at once, so nothing reports the client
/// while the quit stops it.
#[tokio::test(start_paused = true)]
async fn steam_status_follow_ends_when_the_quit_begins() {
    let mut e = env();
    let host = Arc::new(wtm_testkit::fakes::FakeSteamClientHost::new(
        SteamClientState::NeedsLogin,
        true,
    ));
    e.s.seams = e.s.seams.clone().with_steam_client(host.clone());
    crate::services::steam::steam_status(&e.s).await.unwrap();
    let quit = wtm_model::CancellationToken::new();
    let idle = {
        let (s, quit) = (super::super::manage::owned(&e.s), quit.clone());
        tokio::spawn(async move { super::super::manage::idle_stop(&s, quit).await })
    };
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(following(&e), "following until the quit");
    assert_eq!(e.s.bus.subscriber_count(), 2, "the follow's watch");
    quit.cancel();
    idle.await.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!following(&e), "the follow ended as the quit began");
    assert_eq!(e.s.bus.subscriber_count(), 1, "and its watch went");
    host.set_state(SteamClientState::Ready);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(client_states(&e).is_empty(), "{:?}", steam_events(&e));
    // A read after the quit began: its follow ends at once.
    host.set_state(SteamClientState::Starting);
    crate::services::steam::steam_status(&e.s).await.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!following(&e));
    host.set_state(SteamClientState::Ready);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(client_states(&e).is_empty());
}

/// A client that a Play's start brings ready while a status's follow looks, with files that lag:
/// they say starting from the logon until Wine saves `user.reg`, after the start said ready.
struct Lagging {
    state: std::sync::Mutex<SteamClientState>,
    logon: tokio::sync::Notify,
}

impl Lagging {
    fn set(&self, s: SteamClientState) {
        *self.state.lock().unwrap() = s;
    }
}

#[async_trait::async_trait]
impl wtm_model::SteamClientHost for Lagging {
    async fn state(&self) -> SteamClientState {
        *self.state.lock().unwrap()
    }

    async fn ensure_ready(
        &self,
        _show_login: bool,
        cx: &wtm_model::JobCx,
    ) -> Result<(), CoreError> {
        self.logon.notified().await;
        cx.events.emit(CoreEvent::Steam(SteamEvent::ClientState {
            state: SteamClientState::Ready,
        }));
        Ok(())
    }
}

/// The review of fix/m45-steam-autologin, item 4: a Play's start at the Steam gate that brings the
/// client ready while a status's follow looks has the last word. While the start is in flight the
/// follow says nothing on the way (its files say starting), and once the start said ready the
/// follow ends without saying starting after it, though its files still say so.
#[tokio::test(start_paused = true)]
async fn steam_status_follow_never_says_starting_after_a_play_said_ready() {
    use SteamClientState as S;
    let mut e = env();
    let host = Arc::new(Lagging {
        state: std::sync::Mutex::new(S::NeedsLogin),
        logon: tokio::sync::Notify::new(),
    });
    e.s.seams = e.s.seams.clone().with_steam_client(host.clone());
    let st = crate::services::steam::steam_status(&e.s).await.unwrap();
    assert_eq!(st.client_state, S::NeedsLogin);
    let play = {
        let gate = crate::services::steam::client_host(&e.s);
        let cx = wtm_model::JobCx::new(
            wtm_model::CancellationToken::new(),
            wtm_model::ProgressSink::null(),
            e.s.bus.clone(),
        );
        tokio::spawn(async move { gate.ensure_ready(false, &cx).await })
    };
    // The remembered login logs on behind Valve's window while the Play waits at the gate.
    host.set(S::Starting);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(
        client_states(&e).is_empty(),
        "the start reports its own outcome"
    );
    assert!(following(&e));
    host.logon.notify_one();
    play.await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(client_states(&e), [S::Ready], "ready is the last word");
    assert!(!following(&e), "the follow ended at the start's ready");
    assert_eq!(e.s.bus.subscriber_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn steam_signin_wait_shows_the_qr_follows_rotation_and_records_the_account() {
    let e = env();
    let st = signin_wait(&e.s, Some(30)).await.unwrap();
    assert!(st.signed_in);
    let ev = steam_events(&e);
    let qrs = ev
        .iter()
        .filter(|x| matches!(x, SteamEvent::QrChallenge { .. }))
        .count();
    assert_eq!(qrs, 2, "the first code and the rotated one: {ev:?}");
    assert!(ev.contains(&SteamEvent::QrRotated));
    assert!(matches!(ev.last(), Some(SteamEvent::SignedIn { .. })));
    if let Some(SteamEvent::QrChallenge {
        svg,
        expires_in_s,
        source: None,
    }) = ev.first()
    {
        assert!(svg.contains("data-wintomac-qr"));
        assert_eq!(*expires_in_s, QR_EXPIRES_IN_S);
    }
    let rec = read_account(&Layout::of(&e.s)).unwrap().unwrap();
    assert_eq!(rec.steam_id, test_account(0).steam_id);
    // The record holds no token and no login name.
    let text = std::fs::read_to_string(Layout::of(&e.s).account_file()).unwrap();
    assert!(
        !text.contains("fake-refresh") && !text.contains("token"),
        "{text}"
    );
}

#[tokio::test(start_paused = true)]
async fn steam_signin_declined_or_unscanned_fails_cleanly() {
    let e = env_with(FakeSteamAuth::denying(test_account(0)));
    let err = signin_wait(&e.s, Some(30)).await.unwrap_err();
    assert_eq!(err.kind, ErrorKindView::NeedsUserAction);
    assert!(read_account(&Layout::of(&e.s)).unwrap().is_none());

    let e = env_with(FakeSteamAuth::scripted(
        test_account(0),
        vec![PollStep::Pending; 10_000],
    ));
    let err = signin_wait(&e.s, Some(5)).await.unwrap_err();
    assert_eq!(err.kind, ErrorKindView::Timeout);
}

use wtm_model::ErrorKind as ErrorKindView;

#[tokio::test(start_paused = true)]
async fn steam_signin_begin_polls_in_the_background_and_cancel_stops_it() {
    let e = env();
    let dto = signin_begin(&e.s).await.unwrap();
    assert!(dto.svg.starts_with("<svg"));
    for _ in 0..50 {
        if read_account(&Layout::of(&e.s)).unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(read_account(&Layout::of(&e.s)).unwrap().is_some());

    let e = env_with(FakeSteamAuth::scripted(
        test_account(0),
        vec![PollStep::Pending; 10_000],
    ));
    signin_begin(&e.s).await.unwrap();
    signin_cancel(&e.s);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(read_account(&Layout::of(&e.s)).unwrap().is_none());
    assert!(
        !steam_events(&e).contains(&SteamEvent::NeedsReauth),
        "a cancel is not a failure"
    );
}

/// Row 38 of the M3 sitting: after a QR sign-in in the app the library stayed empty until
/// `steam library --refresh` ran from the CLI. The app's sign-in starts the refresh itself, and
/// the owned list is announced as soon as it is cached (before the store step), then again after
/// it. The CLI's `steam signin` starts nothing (its process ends; its output is frozen).
#[tokio::test(start_paused = true)]
async fn steam_app_signin_fills_the_library_by_itself_and_announces_it_as_it_arrives() {
    use wtm_model::{JobEvent, JobKindTag};
    let started = |e: &Env| {
        e.events.events().into_iter().find_map(|ev| match ev {
            CoreEvent::Job(JobEvent::Started {
                job,
                job_kind: JobKindTag::SteamRefreshLibrary,
                ..
            }) => Some(job),
            _ => None,
        })
    };
    let e = env();
    signin_begin(&e.s).await.unwrap();
    let mut job = None;
    for _ in 0..100 {
        job = started(&e);
        if job.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let job = job.expect("the sign-in started the library refresh");
    let done = e.s.jobs.wait(job).await.unwrap();
    assert_eq!(
        done.result,
        JobResult::SteamLibrary(SteamLibraryResult { count: 2 })
    );
    let lib = library(&e.s, SteamLibraryQuery::default()).await.unwrap();
    assert_eq!(lib.apps.len(), 2, "the owned list is cached");

    let ev = e.events.events();
    let at = |pred: &dyn Fn(&CoreEvent) -> bool| ev.iter().position(pred);
    let signed_in = at(&|x| matches!(x, CoreEvent::Steam(SteamEvent::SignedIn { .. }))).unwrap();
    let refresh = at(&|x| {
        matches!(x, CoreEvent::Job(JobEvent::Started { job_kind, .. })
            if *job_kind == JobKindTag::SteamRefreshLibrary)
    })
    .unwrap();
    let changes: Vec<usize> = ev
        .iter()
        .enumerate()
        .filter(|(_, x)| {
            matches!(x, CoreEvent::Library(LibraryEvent::Changed { ids }) if ids.len() == 2)
        })
        .map(|(i, _)| i)
        .collect();
    let store_step = at(&|x| {
        matches!(x, CoreEvent::Job(JobEvent::Step { job: j, label, .. })
            if *j == job && label == "store")
    })
    .unwrap();
    assert!(signed_in < refresh, "{ev:?}");
    assert_eq!(changes.len(), 2, "{ev:?}");
    assert!(
        refresh < changes[0] && changes[0] < store_step && store_step < changes[1],
        "the owned list first, then the store step's answers: {ev:?}"
    );

    let e = env();
    signin_wait(&e.s, Some(30)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(started(&e), None, "the CLI's sign-in starts no job");
}

#[tokio::test(start_paused = true)]
async fn steam_qr_probe_reports_the_host() {
    let e = env();
    let p = qr_probe(&e.s).await.unwrap();
    assert_eq!(p.challenge_url_host, "s.team");
    assert_eq!(p.expires_in_s, QR_EXPIRES_IN_S);
    assert!(read_account(&Layout::of(&e.s)).unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn steam_library_needs_a_sign_in_then_refreshes_into_the_cache() {
    let e = env();
    assert_eq!(
        library(&e.s, SteamLibraryQuery::default())
            .await
            .unwrap_err()
            .kind,
        ErrorKindView::NeedsUserAction
    );
    assert_eq!(
        library_refresh(&e.s).unwrap_err().kind,
        ErrorKindView::NeedsUserAction
    );
    let e = signed_in().await;
    let job = library_refresh(&e.s).unwrap().job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert_eq!(
        done.result,
        JobResult::SteamLibrary(SteamLibraryResult { count: 2 })
    );
    let lib = library(&e.s, SteamLibraryQuery::default()).await.unwrap();
    assert_eq!(
        lib.apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
        vec![356_670, 588_430]
    );
    assert!(lib.apps.iter().all(|a| a.state == AppInstallState::Absent));
    let st = status(&e.s).await.unwrap();
    assert_eq!(st.apps.len(), 2);
    let only_installed = library(
        &e.s,
        SteamLibraryQuery {
            filter: Some(SteamFilter::Installed),
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    assert!(only_installed.apps.is_empty());
}

/// A signed-in core whose library cache holds the fake's two apps.
async fn cached() -> Env {
    let e = signed_in().await;
    let job = library_refresh(&e.s).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    e
}

async fn cached_ids(e: &Env) -> Vec<u32> {
    library(&e.s, SteamLibraryQuery::default())
        .await
        .unwrap()
        .apps
        .iter()
        .map(|a| a.appid)
        .collect()
}

fn cm_refusal() -> CoreError {
    CoreError::needs_user_action(sauth::web::RESCAN).with_detail("CM logon: AccessDenied")
}

#[tokio::test(start_paused = true)]
async fn steam_refresh_refused_by_the_cm_asks_for_the_rescan_and_keeps_the_cache() {
    let e = cached().await;
    e.library.fail_next(cm_refusal());
    let job = library_refresh(&e.s).unwrap().job;
    let err = e.s.jobs.wait(job).await.unwrap_err();
    assert_eq!(err.kind, ErrorKindView::NeedsUserAction);
    assert_eq!(err.message, sauth::web::RESCAN);
    assert!(steam_events(&e).contains(&SteamEvent::NeedsReauth));
    assert_eq!(cached_ids(&e).await, vec![356_670, 588_430]);
}

/// A denied Keychain dialog has the refusal's kind and a CM that cannot answer has none of it:
/// neither says the sign-in is gone, and neither touches the cached list.
#[tokio::test(start_paused = true)]
async fn steam_refresh_failures_that_are_no_refusal_keep_the_sign_in_and_the_cache() {
    let e = cached().await;
    for err in [
        CoreError::needs_user_action("Keychain access was denied"),
        CoreError::network("no Steam server is reachable"),
    ] {
        e.library.fail_next(err.clone());
        let job = library_refresh(&e.s).unwrap().job;
        assert_eq!(e.s.jobs.wait(job).await.unwrap_err().kind, err.kind);
    }
    assert!(!steam_events(&e).contains(&SteamEvent::NeedsReauth));
    assert_eq!(cached_ids(&e).await, vec![356_670, 588_430]);
}

#[tokio::test(start_paused = true)]
async fn steam_install_refused_by_the_cm_asks_for_the_rescan() {
    let e = cached().await;
    e.downloader.fail_next(cm_refusal());
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    assert_eq!(
        e.s.jobs.wait(job).await.unwrap_err().message,
        sauth::web::RESCAN
    );
    assert!(steam_events(&e).contains(&SteamEvent::NeedsReauth));
}

#[tokio::test(start_paused = true)]
async fn steam_install_writes_the_acf_with_auto_update_on_launch_under_the_app_lock() {
    let e = signed_in().await;
    let job = library_refresh(&e.s).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    let o = InstallOptions {
        downloader: None,
        dlc: Some(DlcSelection::None),
        language: Some("german".into()),
        branch: Some("public".into()),
        library: None,
    };
    let job = install(&e.s, 588_430, o).unwrap().job;
    // The label names the app id for the CLI; the title is the game's name (M4.5 polish item 1).
    let view =
        e.s.jobs
            .snapshot()
            .into_iter()
            .find(|v| v.id == job)
            .unwrap();
    assert_eq!(view.label, "Install Steam app 588430");
    assert_eq!(view.title, "Installing Fallout Shelter");
    let done = e.s.jobs.wait(job).await.unwrap();
    let JobResult::SteamInstall(r) = done.result else {
        panic!("{:?}", done.result)
    };
    assert_eq!(r.appid, 588_430);
    assert_eq!(r.state, AppInstallState::Installed);
    // The steps carry plain words beside their keys.
    let steps: Vec<(String, String)> = e
        .events
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            CoreEvent::Job(wtm_model::JobEvent::Step {
                job: j,
                label,
                title,
                ..
            }) if j == job => Some((label, title)),
            _ => None,
        })
        .collect();
    assert!(
        steps.contains(&("download".to_owned(), "Downloading".to_owned())),
        "{steps:?}"
    );
    assert!(steps.iter().all(|(_, t)| !t.is_empty()), "{steps:?}");
    // An update and a verify of it, as an adopted row of an earlier run would read.
    let data = &e.s.root.data;
    assert_eq!(
        crate::services::jobs::titles::of(data, &JobKind::SteamUpdate(588_430)),
        "Updating Fallout Shelter"
    );
    assert_eq!(
        crate::services::jobs::titles::of(data, &JobKind::SteamVerify(9)),
        "Verifying the files of a Steam game"
    );
    assert_eq!(r.downloader, DownloaderKind::Steamroom);
    assert_eq!(r.downloaded.0, 2048 + 4096 + 512);
    let l = Layout::of(&e.s);
    let m = AppManifest::read_from(&l.steamapps(), 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(m.auto_update_behavior, 1);
    assert_eq!(m.state_flags, 4);
    assert_eq!(m.name, "Fallout Shelter");
    assert_eq!(m.installdir, "FalloutShelter", "PICS's installdir");
    assert_eq!(
        m.buildid, 12_345_678,
        "the downloader's own build wins over PICS's"
    );
    assert_eq!(m.language, "german");
    assert_eq!(m.last_owner, test_account(0).steam_id.as_str());
    assert!(
        l.steamapps()
            .join("common/FalloutShelter/steam_api64.dll")
            .is_file()
    );
    // The request carried the options; `public` is the default branch.
    let req = e.downloader.installs().pop().unwrap();
    assert_eq!(
        (req.language.as_str(), req.branch.as_deref()),
        ("german", None)
    );
    assert!(req.dlc.is_empty());
    assert_eq!(req.platform, Platform::Windows);
    // The lock is released: a second install of the same app may start.
    assert!(AppLock::try_acquire(&e.s.root.data, 588_430).is_ok());
    // Status and library now show it installed.
    let st = status(&e.s).await.unwrap();
    assert!(st.apps.contains(&SteamAppState {
        appid: 588_430,
        state: AppInstallState::Installed,
        away: None,
        extra: Vec::new(),
    }));
    let inst = library(
        &e.s,
        SteamLibraryQuery {
            filter: Some(SteamFilter::Installed),
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(inst.apps.len(), 1);
    assert_eq!(inst.apps[0].platforms, vec![Platform::Windows]);
}

#[tokio::test(start_paused = true)]
async fn steam_install_is_refused_while_the_app_is_locked_and_for_a_missing_downloader() {
    let e = signed_in().await;
    let held = AppLock::try_acquire(&e.s.root.data, 588_430).unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    let err = e.s.jobs.wait(job).await.unwrap_err();
    assert_eq!(err.kind, ErrorKindView::Busy);
    drop(held);
    let o = InstallOptions {
        downloader: Some(DownloaderKind::DepotDownloader),
        ..InstallOptions::default()
    };
    assert_eq!(
        install(&e.s, 588_430, o).unwrap_err().kind,
        ErrorKindView::Unsupported
    );
}

/// Without `--downloader`, an unavailable default falls back to DepotDownloader; an explicit
/// choice never does.
#[tokio::test(start_paused = true)]
async fn steam_default_downloader_falls_back_to_depotdownloader_only_when_not_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let bus = EventBus::new();
    let dd = Arc::new(FakeSteamDownloader::new(
        wtm_steam::download::DepotDownloader::CAPS,
    ));
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(tmp.path().join("data")),
        seams: Seams::new()
            .with_steam_auth(Arc::new(FakeSteamAuth::approving(test_account(0))))
            .with_secrets(Arc::new(FakeSecretStore::new()))
            .with_downloader(dd.clone()),
    };
    signin_wait(&s, Some(30)).await.unwrap();
    let account = test_account(0);
    let (kind, _) = pick_downloader(&s, None, &account).unwrap();
    assert_eq!(kind, DownloaderKind::DepotDownloader);
    assert!(pick_downloader(&s, Some(DownloaderKind::Steamroom), &account).is_err());
    let v = scan_manifest_only(&s, 588_430).await.unwrap();
    assert_eq!(v.drm, DrmKind::Steamworks);
    assert_eq!(dd.installs().len(), 1);
    // Without PICS, DepotDownloader's own choice is every owned DLC: `--dlc all` goes ahead (an
    // empty list), a request that leaves DLC out is refused instead of silently widened.
    assert!(dd.installs()[0].dlc.is_empty());
    let o = InstallOptions {
        dlc: Some(DlcSelection::None),
        ..InstallOptions::default()
    };
    let job = install(&s, 588_430, o).unwrap().job;
    assert_eq!(
        s.jobs.wait(job).await.unwrap_err().kind,
        ErrorKindView::Unsupported
    );
    let job = install(&s, 588_430, InstallOptions::default()).unwrap().job;
    s.jobs.wait(job).await.unwrap();
    let m = AppManifest::read_from(&Layout::of(&s).steamapps(), 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(
        m.installdir, "App 588430",
        "without PICS: the title made safe (none cached here)"
    );
}

/// `--dlc all` resolves to every DLC PICS names (the downloader keeps the owned ones).
#[tokio::test(start_paused = true)]
async fn steam_install_resolves_all_dlc_from_pics() {
    let e = signed_in().await;
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let req = e.downloader.installs().pop().unwrap();
    assert_eq!(req.dlc, vec![600_000]);
    let o = InstallOptions {
        dlc: Some(DlcSelection::Only { ids: vec![7] }),
        ..InstallOptions::default()
    };
    let job = install(&e.s, 588_430, o).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    assert_eq!(e.downloader.installs().pop().unwrap().dlc, vec![7]);
}

#[test]
fn steam_dlc_list_never_widens_a_request_it_cannot_honour() {
    let info = wtm_steam::pics::parse_pics_buffer(588_430, APPINFO_588430.as_bytes()).unwrap();
    let only = DlcSelection::Only { ids: vec![1, 2] };
    let dd = DownloaderKind::DepotDownloader;
    let sr = DownloaderKind::Steamroom;
    for kind in [dd, sr] {
        assert_eq!(
            dlc_list(&DlcSelection::All, Some(&info), kind).unwrap(),
            vec![600_000]
        );
        assert!(
            dlc_list(&DlcSelection::None, Some(&info), kind)
                .unwrap()
                .is_empty()
        );
        assert_eq!(dlc_list(&only, Some(&info), kind).unwrap(), vec![1, 2]);
    }
    assert!(dlc_list(&DlcSelection::All, None, dd).unwrap().is_empty());
    assert!(dlc_list(&DlcSelection::All, None, sr).is_err());
    assert!(dlc_list(&DlcSelection::None, None, dd).is_err());
    assert!(dlc_list(&only, None, dd).is_err());
    assert!(dlc_list(&DlcSelection::None, None, sr).unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn steam_scan_manifest_only_finds_steamworks_and_writes_nothing() {
    let e = signed_in().await;
    let v = scan_manifest_only(&e.s, 588_430).await.unwrap();
    assert_eq!(v.drm, DrmKind::Steamworks);
    assert!(v.manifest_only);
    assert_eq!(v.game, GameId::steam(588_430));
    assert!(!Layout::of(&e.s).steamapps().join("common").exists());
    assert!(e.downloader.installs()[0].manifest_only);
}

#[tokio::test(start_paused = true)]
async fn steam_signout_removes_token_account_and_folder_but_never_game_files() {
    let e = signed_in().await;
    let l = Layout::of(&e.s);
    let id = test_account(0).steam_id;
    let key = sauth::token_key(&id, scope(&e.s).as_deref());
    e.secrets
        .put(&key, &wtm_model::Secret::new("eyJ.x.y".into()))
        .unwrap();
    std::fs::create_dir_all(l.dd_home(&id)).unwrap();
    std::fs::create_dir_all(l.steamapps().join("common/Game")).unwrap();
    // A Steam prefix this core cannot reach (no supervisor): the deletion fails first and the
    // account stays signed in, so a retry finds everything as it was.
    let pfx = e.s.root.data.join("prefixes/steam-local-67e29fb3");
    std::fs::create_dir_all(&pfx).unwrap();
    assert!(signout(&e.s, true).await.is_err());
    assert!(l.account_file().exists() && e.secrets.get(&key).unwrap().is_some());
    std::fs::remove_dir_all(&pfx).unwrap();
    // No Steam prefix: `--delete-client-prefix` has nothing to delete.
    signout(&e.s, true).await.unwrap();
    assert!(e.secrets.get(&key).unwrap().is_none());
    assert!(!l.account_dir(&id).exists());
    assert!(!l.account_file().exists());
    assert!(l.steamapps().join("common/Game").exists());
    assert!(!status(&e.s).await.unwrap().signed_in);
    let ev = steam_events(&e);
    assert_eq!(
        ev.iter().filter(|x| **x == SteamEvent::SignedOut).count(),
        1,
        "{ev:?}"
    );
    assert!(
        !ev.contains(&SteamEvent::ClientState {
            state: SteamClientState::Absent
        }),
        "no prefix was deleted"
    );
    // Signing out twice is fine, and announces nothing.
    signout(&e.s, false).await.unwrap();
    assert_eq!(
        steam_events(&e)
            .iter()
            .filter(|x| **x == SteamEvent::SignedOut)
            .count(),
        1
    );
}

#[test]
fn steam_language_follows_the_locale() {
    for (loc, want) in [
        (Some("de_DE.UTF-8"), "german"),
        (Some("pt_BR.UTF-8"), "brazilian"),
        (Some("pt_PT"), "portuguese"),
        (Some("zh_TW.UTF-8"), "tchinese"),
        (Some("zh_CN.UTF-8"), "schinese"),
        (Some("es_MX"), "latam"),
        (Some("es_ES"), "spanish"),
        (Some("ko_KR.UTF-8"), "koreana"),
        (Some("en_US.UTF-8"), "english"),
        (Some("C"), "english"),
        (None, "english"),
    ] {
        assert_eq!(steam_language(loc), want, "{loc:?}");
    }
}

/// `config/installdir` goes into `steamapps/common/<it>`: what would leave that folder is refused
/// before anything is written, and the name-derived fallback stays what it was.
#[tokio::test(start_paused = true)]
async fn steam_pics_installdir_is_checked_before_the_download() {
    let e = signed_in().await;
    let l = Layout::of(&e.s);
    let rec = read_account(&l).unwrap().unwrap();
    let base = wtm_steam::pics::parse_pics_buffer(588_430, APPINFO_588430.as_bytes()).unwrap();
    let facts = |dir: Option<&str>| {
        let mut info = base.clone();
        info.installdir = dir.map(str::to_owned);
        facts_from(&l, &rec, 588_430, None, Some(info))
    };
    for bad in ["/x", "../../..", "..", ".", "a/b", "a\\b", ""] {
        let e = facts(Some(bad)).err().unwrap();
        assert_eq!(e.kind, ErrorKindView::Integrity, "{bad:?}");
    }
    assert_eq!(
        facts(Some("Fallout Shelter")).unwrap().installdir,
        "Fallout Shelter"
    );
    let name = base.name.clone().unwrap();
    assert_eq!(
        facts(None).unwrap().installdir,
        safe_installdir(&name, 588_430)
    );
}

#[test]
fn steam_safe_installdir_never_escapes() {
    assert_eq!(safe_installdir("Fallout Shelter", 1), "Fallout Shelter");
    assert_eq!(safe_installdir("A/B\\C:D", 1), "A_B_C_D");
    assert_eq!(safe_installdir("..", 7), "7");
    assert_eq!(safe_installdir("  ", 7), "7");
    assert_eq!(safe_installdir("...hidden", 7), "hidden");
    assert_eq!(
        safe_installdir("Spooky's Jump Scare Mansion", 1),
        "Spooky's Jump Scare Mansion"
    );
}

#[test]
fn steam_drm_from_the_file_list() {
    let f = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        drm_of(&f(&["Game_Data/Plugins/x86_64/STEAM_API64.DLL"])),
        DrmKind::Steamworks
    );
    assert_eq!(drm_of(&f(&["steam_api.dll"])), DrmKind::Steamworks);
    assert_eq!(
        drm_of(&f(&["Game.exe", "steam_api64.dll.bak"])),
        DrmKind::None
    );
}

/// The product core (no seam injected) on a scratch root: status, library and sign-out without
/// an account are local, and a refresh asks for a sign-in before any network or Keychain call.
#[tokio::test]
async fn steam_product_core_without_an_account_stays_local() {
    let tmp = tempfile::tempdir().unwrap();
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(tmp.path().join("data")),
        seams: Seams::new(),
    };
    let st = status(&s).await.unwrap();
    assert!(!st.signed_in);
    assert!(st.keychain_service.contains(".steam.dev-"));
    assert_eq!(
        library(&s, SteamLibraryQuery::default())
            .await
            .unwrap_err()
            .kind,
        ErrorKindView::NeedsUserAction
    );
    assert_eq!(
        library_refresh(&s).unwrap_err().kind,
        ErrorKindView::NeedsUserAction
    );
    assert_eq!(
        install(&s, 588_430, InstallOptions::default())
            .unwrap_err()
            .kind,
        ErrorKindView::NeedsUserAction
    );
    signout(&s, false).await.unwrap();
    assert!(!tmp.path().join("data").exists(), "nothing was created");
}

// ---- WP-3.1: install record, update ownership, steps, uninstall, verify, enrichment ----------

fn job_steps(e: &Env, job: wtm_model::JobId) -> Vec<String> {
    e.events
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            CoreEvent::Job(wtm_model::JobEvent::Step { job: j, label, .. }) if j == job => {
                Some(label)
            }
            _ => None,
        })
        .collect()
}

fn env_files(files: Vec<(&str, u64)>) -> Env {
    let mut e = env();
    let d = Arc::new(
        FakeSteamDownloader::steamroom()
            .with_files(files.into_iter().map(|(n, s)| (n.to_owned(), s)).collect()),
    );
    let mut seams = e.s.seams.clone();
    seams.downloaders = vec![d.clone()];
    e.s.seams = seams;
    e.downloader = d;
    e
}

#[tokio::test(start_paused = true)]
async fn steam_install_records_ownership_scan_and_steps_and_updates_through_the_owner() {
    let e = signed_in().await;
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    assert_eq!(
        job_steps(&e, job),
        ["scan", "download", "acf", "settings", "dependencies"]
    );
    // The manifest-only pass ran first, then the download.
    let reqs = e.downloader.installs();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].manifest_only && !reqs[1].manifest_only);
    let r = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(r.downloader, DownloaderKind::Steamroom);
    assert_eq!(r.installdir, "FalloutShelter");
    assert_eq!(r.buildid, 12_345_678);
    assert_eq!(r.dlc, vec![600_000]);
    assert!(r.writing.is_none(), "the write mark is cleared");
    let scan = r.scan.unwrap();
    assert_eq!(scan.drm, "steamworks");
    assert!(scan.needs_steam_client);
    assert_eq!(
        r.deps,
        wtm_steam::installs::DepsState::default(),
        "no redistributables"
    );
    assert!(PicsSummary::read(&e.s.root.data, 588_430).is_some());
    assert!(!super::super::manage::verify_offered(
        &e.s.root.data,
        588_430
    ));
    // `--filter needs-steam-client` knows it from the scan.
    let lib = library(
        &e.s,
        SteamLibraryQuery {
            filter: Some(SteamFilter::NeedsSteamClient),
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        lib.apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
        [588_430]
    );

    // The installer owns updates: another downloader is refused, the default is the owner.
    let o = InstallOptions {
        downloader: Some(DownloaderKind::DepotDownloader),
        ..InstallOptions::default()
    };
    assert_eq!(
        install(&e.s, 588_430, o).unwrap_err().kind,
        ErrorKindView::Conflict
    );
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let kinds: Vec<wtm_model::JobKindTag> = e
        .events
        .events()
        .into_iter()
        .filter_map(|ev| match ev {
            CoreEvent::Job(wtm_model::JobEvent::Started { job_kind, .. }) => Some(job_kind),
            _ => None,
        })
        .collect();
    assert!(
        kinds.contains(&wtm_model::JobKindTag::SteamUpdate),
        "{kinds:?}"
    );
}

/// Runs `steam install` to its end and returns the last real `DepotRequest` and the record.
async fn installed_with(e: &Env, o: InstallOptions) -> (wtm_model::DepotRequest, InstallRecord) {
    let job = install(&e.s, 588_430, o).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    let req = e
        .downloader
        .installs()
        .into_iter()
        .rfind(|r| !r.manifest_only)
        .unwrap();
    let rec = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    (req, rec)
}

/// A first install that stopped before the title was installed is not yet "the title's recorded
/// request", so `install` alone would take the defaults. Resume asks for what the run asked for.
#[tokio::test(start_paused = true)]
async fn an_interrupted_first_install_resumes_on_its_own_request() {
    let e = signed_in().await;
    e.downloader.fail_next(cm_refusal());
    let job = install(
        &e.s,
        588_430,
        InstallOptions {
            dlc: Some(DlcSelection::None),
            language: Some("german".into()),
            branch: Some("beta".into()),
            ..InstallOptions::default()
        },
    )
    .unwrap()
    .job;
    assert!(
        e.s.jobs.wait(job).await.is_err(),
        "stopped at its first step"
    );
    assert!(e.downloader.installs().is_empty(), "nothing was installed");

    let o = resume_options(&e.s.root.data, 588_430);
    assert_eq!(o.downloader, Some(DownloaderKind::Steamroom));
    let (req, rec) = installed_with(&e, o).await;
    assert_eq!(
        (req.branch.as_deref(), req.language.as_str()),
        (Some("beta"), "german")
    );
    assert!(req.dlc.is_empty(), "{req:?}");
    assert!(!rec.dlc_all);
}

/// §12.2 step 11: "Update" is `steam install` with no options, so it repeats the request the
/// title was installed with; only what the caller gives changes it.
#[tokio::test(start_paused = true)]
async fn steam_update_repeats_the_recorded_request_unless_told_otherwise() {
    let e = signed_in().await;
    let (req, rec) = installed_with(
        &e,
        InstallOptions {
            dlc: Some(DlcSelection::None),
            language: Some("german".into()),
            branch: Some("beta".into()),
            ..InstallOptions::default()
        },
    )
    .await;
    assert_eq!(
        (req.branch.as_deref(), req.language.as_str()),
        (Some("beta"), "german")
    );
    assert!(req.dlc.is_empty(), "{req:?}");
    assert!(!rec.dlc_all);

    // The update asks for nothing: the same branch, language and DLC, in the pre-download pass
    // as well, and the record does not move.
    let before = e.downloader.installs().len();
    let (req, after) = installed_with(&e, InstallOptions::default()).await;
    let reqs = e.downloader.installs();
    assert_eq!(reqs.len(), before + 2);
    for r in &reqs[before..] {
        assert_eq!(r.branch.as_deref(), Some("beta"), "{r:?}");
        assert_eq!(r.language, "german", "{r:?}");
        assert!(r.dlc.is_empty(), "{r:?}");
    }
    assert!(!req.manifest_only);
    assert_eq!(
        (&after.branch, &after.language, &after.dlc, after.dlc_all),
        (&rec.branch, &rec.language, &rec.dlc, rec.dlc_all)
    );

    // What the caller gives wins and is recorded: `--branch public` leaves the beta.
    let (req, rec) = installed_with(
        &e,
        InstallOptions {
            dlc: Some(DlcSelection::All),
            language: Some("english".into()),
            branch: Some("public".into()),
            ..InstallOptions::default()
        },
    )
    .await;
    assert_eq!(req.branch, None);
    assert_eq!(req.language, "english");
    assert_eq!(req.dlc, [600_000]);
    assert!(rec.dlc_all);
    assert_eq!(rec.branch, None);

    // "Every DLC" stays that request: it is resolved again, so new DLC comes with an update.
    let mut stale = rec;
    stale.dlc = Vec::new();
    stale.write(&e.s.root.data).unwrap();
    let (req, rec) = installed_with(&e, InstallOptions::default()).await;
    assert_eq!(req.dlc, [600_000]);
    assert_eq!(rec.dlc, [600_000]);
    assert!(rec.dlc_all);

    // A list stays that list.
    let only = DlcSelection::Only { ids: vec![600_001] };
    let (req, _) = installed_with(
        &e,
        InstallOptions {
            dlc: Some(only),
            ..InstallOptions::default()
        },
    )
    .await;
    assert_eq!(req.dlc, [600_001]);
    let (req, rec) = installed_with(&e, InstallOptions::default()).await;
    assert_eq!(req.dlc, [600_001]);
    assert!(!rec.dlc_all);
}

/// A first install has no record to repeat, and a record of a title that is gone is not one.
#[tokio::test(start_paused = true)]
async fn steam_install_of_an_absent_title_takes_the_defaults() {
    let e = signed_in().await;
    let (_, rec) = installed_with(
        &e,
        InstallOptions {
            branch: Some("beta".into()),
            ..InstallOptions::default()
        },
    )
    .await;
    assert_eq!(rec.branch.as_deref(), Some("beta"));
    std::fs::remove_file(
        Layout::of(&e.s)
            .steamapps()
            .join(AppManifest::file_name(588_430)),
    )
    .unwrap();
    let (req, rec) = installed_with(&e, InstallOptions::default()).await;
    assert_eq!(req.branch, None);
    assert_eq!(rec.branch, None);
    assert!(rec.dlc_all, "the default is every owned DLC");
}

#[test]
fn steam_repeat_request_fills_only_what_is_unset() {
    let mut r = InstallRecord::new(
        1,
        DownloaderKind::DepotDownloader,
        "german",
        Some("beta"),
        "G",
        1,
    );
    // DepotDownloader without PICS records no ids for "every DLC", and may still repeat it.
    r.dlc_all = true;
    let o = repeat_request(InstallOptions::default(), &r);
    assert_eq!(o.language.as_deref(), Some("german"));
    assert_eq!(o.branch.as_deref(), Some("beta"));
    assert_eq!(o.dlc, Some(DlcSelection::All));
    assert_eq!(o.downloader, None, "the owner is `install`'s business");
    assert!(dlc_list(&DlcSelection::All, None, DownloaderKind::DepotDownloader).is_ok());
    // A record from before `dlc_all`: exactly what it lists, never wider.
    r.dlc_all = false;
    r.dlc = vec![7];
    let o = repeat_request(InstallOptions::default(), &r);
    assert_eq!(o.dlc, Some(DlcSelection::Only { ids: vec![7] }));
    let asked = InstallOptions {
        dlc: Some(DlcSelection::None),
        language: Some("french".into()),
        branch: Some("public".into()),
        ..InstallOptions::default()
    };
    let o = repeat_request(asked, &r);
    assert_eq!(o.dlc, Some(DlcSelection::None));
    assert_eq!(o.language.as_deref(), Some("french"));
    assert_eq!(o.branch.as_deref(), Some("public"));
}

#[tokio::test(start_paused = true)]
async fn steam_interrupted_install_offers_verify() {
    let e = signed_in().await;
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    // A crash mid-write leaves the mark; with the lock free, Verify files is offered.
    let mut r = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    r.mark_writing("update", 1);
    r.write(&e.s.root.data).unwrap();
    assert!(super::super::manage::verify_offered(
        &e.s.root.data,
        588_430
    ));
}

#[tokio::test(start_paused = true)]
async fn steam_uninstall_keeps_files_unless_asked_and_needs_an_install() {
    let e = signed_in().await;
    assert_eq!(
        super::super::manage::uninstall(&e.s, 588_430, false)
            .unwrap_err()
            .kind,
        ErrorKindView::NotFound
    );
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let l = Layout::of(&e.s);
    let game = l.steamapps().join("common/FalloutShelter/Game.exe");
    assert!(game.is_file());
    let job = super::super::manage::uninstall(&e.s, 588_430, false)
        .unwrap()
        .job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert_eq!(
        done.result,
        JobResult::SteamUninstall(crate::api::SteamUninstallResult {
            appid: 588_430,
            deleted_files: false,
            library: None,
        })
    );
    assert!(game.is_file());
    assert!(
        AppManifest::read_from(&l.steamapps(), 588_430)
            .unwrap()
            .is_none()
    );
    assert!(
        InstallRecord::read(&e.s.root.data, 588_430)
            .unwrap()
            .is_none()
    );
    assert!(!status(&e.s).await.unwrap().apps.contains(&SteamAppState {
        appid: 588_430,
        state: AppInstallState::Installed,
        away: None,
        extra: Vec::new(),
    }));

    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let held = AppLock::try_acquire(&e.s.root.data, 588_430).unwrap();
    let job = super::super::manage::uninstall(&e.s, 588_430, true)
        .unwrap()
        .job;
    assert_eq!(
        e.s.jobs.wait(job).await.unwrap_err().kind,
        ErrorKindView::Busy
    );
    drop(held);
    let job = super::super::manage::uninstall(&e.s, 588_430, true)
        .unwrap()
        .job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert!(matches!(
        done.result,
        JobResult::SteamUninstall(crate::api::SteamUninstallResult {
            deleted_files: true,
            ..
        })
    ));
    assert!(!game.exists());
    assert!(l.steamapps().join("common").is_dir());
}

/// One verify call: app, depots, install folder, branch.
type VerifyCall = (u32, Vec<wtm_model::InstalledDepot>, PathBuf, Option<String>);

struct FakeVerifier(Mutex<Vec<VerifyCall>>);

#[async_trait::async_trait]
impl wtm_steam::download::SteamVerifier for FakeVerifier {
    async fn verify(
        &self,
        appid: u32,
        depots: &[wtm_model::InstalledDepot],
        dest: &Path,
        branch: Option<&str>,
        _cx: &JobCx,
    ) -> Result<wtm_steam::download::VerifyReport, CoreError> {
        self.0.lock().unwrap().push((
            appid,
            depots.to_vec(),
            dest.to_path_buf(),
            branch.map(str::to_owned),
        ));
        // steamroom-client stages what it fetches again inside the game's folder.
        std::fs::create_dir_all(dest.join(".DepotDownloader/staging")).unwrap();
        Ok(wtm_steam::download::VerifyReport {
            depots: 1,
            files: 3,
            bad_chunks: 2,
            refetched: 4096,
        })
    }
}

#[tokio::test(start_paused = true)]
async fn steam_verify_rehashes_the_installed_manifests_under_the_lock() {
    let e = signed_in().await;
    let v = Arc::new(FakeVerifier(Mutex::new(Vec::new())));
    lock(&super::super::manage::TEST_VERIFIER).insert(e.s.root.data.clone(), v.clone());
    assert_eq!(
        super::super::manage::verify(&e.s, 588_430)
            .unwrap_err()
            .kind,
        ErrorKindView::NotFound
    );
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let job = super::super::manage::verify(&e.s, 588_430).unwrap().job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert_eq!(
        done.result,
        JobResult::SteamVerify(crate::api::SteamVerifyResult {
            appid: 588_430,
            bad_chunks: 2,
            refetched: wtm_model::Bytes(4096)
        })
    );
    let calls = v.0.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    let (appid, depots, dest, branch) = &calls[0];
    assert_eq!(*appid, 588_430);
    assert_eq!(
        depots[0].manifest, "7006394857452810532",
        "the acf's manifest"
    );
    assert!(dest.ends_with("steamapps/common/FalloutShelter"));
    assert_eq!(*branch, None);
    assert!(
        !dest.join(".DepotDownloader").exists(),
        "a repair leaves nothing in the game's folder"
    );
    let r = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    assert!(r.writing.is_none());
    let held = AppLock::try_acquire(&e.s.root.data, 588_430).unwrap();
    let job = super::super::manage::verify(&e.s, 588_430).unwrap().job;
    assert_eq!(
        e.s.jobs.wait(job).await.unwrap_err().kind,
        ErrorKindView::Busy
    );
    drop(held);
}

/// A verify that stages part of a file, then waits for its cancel (steamroom's pre-pass and
/// fetches stop at the token).
#[derive(Default)]
struct StallingVerifier {
    entered: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl wtm_steam::download::SteamVerifier for StallingVerifier {
    async fn verify(
        &self,
        _appid: u32,
        _depots: &[wtm_model::InstalledDepot],
        dest: &Path,
        _branch: Option<&str>,
        cx: &JobCx,
    ) -> Result<wtm_steam::download::VerifyReport, CoreError> {
        std::fs::create_dir_all(dest.join(".DepotDownloader/staging")).unwrap();
        std::fs::write(dest.join(".DepotDownloader/staging/Game.exe"), b"MZ half").unwrap();
        self.entered.notify_one();
        cx.cancel.cancelled().await;
        Err(CoreError::cancelled())
    }
}

#[tokio::test(start_paused = true)]
async fn steam_verify_cancelled_ends_cancelled_frees_the_lock_and_offers_verify_again() {
    let e = signed_in().await;
    let v = Arc::new(StallingVerifier::default());
    lock(&super::super::manage::TEST_VERIFIER).insert(e.s.root.data.clone(), v.clone());
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let game = Layout::of(&e.s).steamapps().join("common/FalloutShelter");
    let installed = std::fs::read(game.join("Game.exe")).unwrap();

    let job = super::super::manage::verify(&e.s, 588_430).unwrap().job;
    v.entered.notified().await;
    // While it runs, the lock is held and nothing offers another verify.
    assert!(AppLock::try_acquire(&e.s.root.data, 588_430).is_err());
    assert!(!super::super::manage::verify_offered(
        &e.s.root.data,
        588_430
    ));
    e.s.jobs.cancel(job).unwrap();
    let err = e.s.jobs.wait(job).await.unwrap_err();
    assert!(err.is_cancellation(), "{err:?}");
    assert_eq!(e.s.jobs.state(job), Some(wtm_model::JobState::Cancelled));
    // The lock is free, the write mark stays (an interrupted verify), so the game page offers
    // Verify files again; nothing half-fetched is left in the game's folder.
    drop(AppLock::try_acquire(&e.s.root.data, 588_430).unwrap());
    let r = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(r.writing.map(|w| w.job).as_deref(), Some("verify"));
    assert!(super::super::manage::verify_offered(
        &e.s.root.data,
        588_430
    ));
    assert!(!game.join(".DepotDownloader").exists());
    assert_eq!(std::fs::read(game.join("Game.exe")).unwrap(), installed);
}

#[tokio::test(start_paused = true)]
async fn steam_dependencies_map_the_depots_redistributables_through_the_catalog() {
    let e = env_files(vec![
        ("FalloutShelter.exe", 64),
        ("FalloutShelter_Data/Plugins/x86_64/steam_api64.dll", 8),
        ("_CommonRedist/vcredist/2022/VC_redist.x64.exe", 16),
        ("_CommonRedist/OpenAL/2.0.7/oalinst.exe", 16),
    ]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let root = Layout::of(&e.s).steamapps().join("common/FalloutShelter");
    let c = super::super::manage::candidates_of(&root).unwrap();
    let ids: Vec<Option<&str>> = c.iter().map(|c| c.id.as_deref()).collect();
    assert_eq!(ids, [Some("vcrun2022-x64"), None]);
    // The same ids the pre-download scan found (wtm-pe's first-match rule).
    let r = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    let scan = r.scan.unwrap();
    assert!(
        scan.redists.contains(&"vcrun2022-x64".to_owned()),
        "{scan:?}"
    );
    assert!(
        scan.redists
            .iter()
            .any(|x| x.eq_ignore_ascii_case("unknown:OpenAL/2.0.7/oalinst.exe")),
        "{scan:?}"
    );
    // This core has no supervisor: the stage is recorded as pending, the install succeeded.
    assert!(r.deps.pending.is_some(), "{:?}", r.deps);
    assert!(
        AppManifest::read_from(&Layout::of(&e.s).steamapps(), 588_430)
            .unwrap()
            .is_some()
    );
}

/// A store answering GetItems for 588430 (Windows) and 356670 (Mac and Windows), and art bytes.
struct FakeStore;

#[async_trait::async_trait]
impl wtm_steam::auth::web::WebApi for FakeStore {
    async fn call(
        &self,
        r: wtm_steam::auth::web::WebRequest,
    ) -> Result<wtm_steam::auth::web::WebResponse, CoreError> {
        assert_eq!(r.path, "IStoreBrowseService/GetItems/v1/");
        Ok(wtm_steam::auth::web::WebResponse::json(serde_json::json!({
            "response": { "store_items": [
                { "appid": 588430, "success": 1,
                  "assets": { "library_capsule": "library_600x900.jpg" },
                  "platforms": { "windows": true } },
                { "appid": 356670, "success": 1,
                  "platforms": { "windows": true, "mac": true } }
            ] }
        })))
    }
}

struct FakeArt;

#[async_trait::async_trait]
impl ArtFetcher for FakeArt {
    async fn get(&self, _url: &str) -> Result<Vec<u8>, CoreError> {
        Ok(vec![0xff, 0xd8, 0xff, 0xe0, 0, 1])
    }
}

#[tokio::test(start_paused = true)]
async fn steam_refresh_enriches_platforms_and_the_mac_pick() {
    let e = signed_in().await;
    lock(&TEST_STORE).insert(
        e.s.root.data.clone(),
        (Arc::new(FakeStore), Arc::new(FakeArt)),
    );
    let job = library_refresh(&e.s).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    let store = StoreCache::read(&e.s.root.data);
    assert_eq!(store.items.len(), 2);
    let lib = library(&e.s, SteamLibraryQuery::default()).await.unwrap();
    let spooky = lib.apps.iter().find(|a| a.appid == 356_670).unwrap();
    assert_eq!(spooky.platforms, [Platform::MacOs, Platform::Windows]);
    let mac = library(
        &e.s,
        SteamLibraryQuery {
            filter: Some(SteamFilter::MacNative),
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        mac.apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
        [356_670]
    );
    // The art of the store items lands in the app's layout and is announced.
    let n = refresh_art(
        &ArtCache::of_data(&e.s.root.data),
        store.items.into_values().collect(),
        Arc::new(FakeArt),
        &e.s.bus,
    )
    .await;
    assert!(
        n <= 1,
        "already fetched by the refresh's background task, or now"
    );
    assert!(
        e.s.root
            .data
            .join("cache/art/steam-588430/capsule.jpg")
            .is_file()
    );
    assert!(e.events.events().iter().any(|ev| matches!(
        ev,
        CoreEvent::Library(LibraryEvent::ArtReady { id }) if *id == GameId::steam(588_430)
    )));
}

#[test]
fn steam_manifest_scan_view_reports_launcher_and_catalog_redists_only() {
    let files: Vec<String> = [
        "Game.exe",
        "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
        "_CommonRedist/OpenAL/2.0.7/oalinst.exe",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let v = manifest_scan_view(967_460, &files, None);
    assert_eq!(v.drm, DrmKind::None, "no steam_api: none, as before");
    assert_eq!(v.redists, ["vcrun2022-x64"]);
    assert!(v.manifest_only);
    let pre = pre_scan(&files, None);
    assert!(!pre.needs_steam_client);
    assert_eq!(
        pre.drm, "unknown",
        "SteamStub is not ruled out before the bytes"
    );
}

#[test]
fn steam_native_steam_is_read_only_for_the_production_root_or_a_named_folder() {
    use std::ffi::OsStr;
    let home = Some(OsStr::new("/Users/someone"));
    assert_eq!(
        native_steam_root(DataKind::Production, home, None),
        Some(PathBuf::from(
            "/Users/someone/Library/Application Support/Steam"
        ))
    );
    // A dev or scratch root never looks at the user's Steam, only at a folder named for it.
    for kind in [DataKind::Dev, DataKind::Custom] {
        assert_eq!(native_steam_root(kind, home, None), None);
        assert_eq!(
            native_steam_root(kind, home, Some(OsStr::new("/tmp/fixture/Steam"))),
            Some(PathBuf::from("/tmp/fixture/Steam"))
        );
        assert_eq!(native_steam_root(kind, home, Some(OsStr::new(""))), None);
    }
}

#[tokio::test(start_paused = true)]
async fn steam_library_marks_a_mac_title_native_steam_installed() {
    // The library view over a native Steam fixture (never the user's): a Mac title it has
    // installed is `installed`.
    let e = signed_in().await;
    lock(&TEST_STORE).insert(
        e.s.root.data.clone(),
        (Arc::new(FakeStore), Arc::new(FakeArt)),
    );
    let job = library_refresh(&e.s).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    let native = e.s.root.data.join("../native/Steam");
    let apps = native.join("steamapps");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(
        apps.join("appmanifest_356670.acf"),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"356670\"\n\t\"name\"\t\t\"Spooky\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Spooky\"\n}\n",
    )
    .unwrap();
    let state =
        |lib: &SteamLibraryView| lib.apps.iter().find(|a| a.appid == 356_670).unwrap().state;
    let before = library(&e.s, SteamLibraryQuery::default()).await.unwrap();
    assert_eq!(
        state(&before),
        AppInstallState::Absent,
        "no native Steam looked at"
    );
    lock(&TEST_NATIVE).insert(e.s.root.data.clone(), native.clone());
    let after = library(&e.s, SteamLibraryQuery::default()).await.unwrap();
    assert_eq!(
        state(&after),
        AppInstallState::Installed,
        "plays in native Steam"
    );
    // Fallout Shelter has no Mac build: a native install of it would not count.
    assert_eq!(
        after
            .apps
            .iter()
            .find(|a| a.appid == 588_430)
            .unwrap()
            .state,
        AppInstallState::Absent
    );
}

#[tokio::test(start_paused = true)]
async fn steam_owned_titles_and_the_update_badge_for_the_library() {
    let e = signed_in().await;
    lock(&TEST_STORE).insert(
        e.s.root.data.clone(),
        (Arc::new(FakeStore), Arc::new(FakeArt)),
    );
    assert!(
        super::super::manage::owned_titles(&env().s)
            .await
            .unwrap()
            .is_empty(),
        "nobody signed in: nothing owned"
    );
    let job = library_refresh(&e.s).unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let owned = super::super::manage::owned_titles(&e.s).await.unwrap();
    let by = |id: u32| owned.iter().find(|t| t.appid == id).unwrap().clone();
    assert_eq!(owned.len(), 2);
    assert!(by(588_430).installed && !by(588_430).mac_native);
    assert!(!by(356_670).installed && by(356_670).mac_native);
    // PICS (cached at install) names build 20123456; the downloader installed 12345678.
    let data = &e.s.root.data;
    assert!(super::super::manage::update_available(data, 588_430));
    let mut p = PicsSummary::read(data, 588_430).unwrap();
    p.buildids.insert("public".into(), 12_345_678);
    p.write(data).unwrap();
    assert!(
        !super::super::manage::update_available(data, 588_430),
        "the installed build is PICS's"
    );
    assert!(
        !super::super::manage::update_available(data, 356_670),
        "not installed"
    );
}

// ---- WP-3.1's accept block over the merged library and planner ------------------------------

/// M3 exit criterion 1: the app's library is `steam library`'s. An owned title that is not
/// installed is a tile and has a page, the filters see the owned list's facts, and a title nobody
/// owns stays `NotFound` (contract-changes "WP-3.1" item 2).
#[tokio::test]
async fn steam_the_library_lists_what_the_account_owns() {
    use crate::api::{GameQuery, GameState, LibraryFilter as F};
    use crate::services::library::{game_get, games_list};
    use wtm_steam::installs::WriteMark;

    let mut e = env();
    let depots = Arc::new(Depots(
        [(
            588_430,
            vec![
                ("FalloutShelter.exe", pe(&["d3d11.dll"])),
                ("steam_api64.dll", b"MZ".to_vec()),
            ],
        )]
        .into_iter()
        .collect(),
    ));
    let mut seams = e.s.seams.clone();
    seams.downloaders = vec![depots];
    e.s.seams = seams;
    let data = e.s.root.data.clone();
    lock(&TEST_PICS).insert(data.clone(), Arc::new(AnyPics));
    lock(&TEST_STORE).insert(data.clone(), (Arc::new(FakeStore), Arc::new(FakeArt)));
    let s = &e.s;

    assert_eq!(games_list(s, GameQuery::default()).await.unwrap().total, 0);
    signin_wait(s, Some(30)).await.unwrap();
    s.jobs.wait(library_refresh(s).unwrap().job).await.unwrap();
    let job = install(s, 588_430, InstallOptions::default()).unwrap().job;
    s.jobs.wait(job).await.unwrap();

    let page = games_list(s, GameQuery::default()).await.unwrap();
    let cli = library(s, SteamLibraryQuery::default()).await.unwrap();
    assert_eq!(page.total as usize, cli.apps.len(), "steam library --count");
    let tile = |id: u32| {
        page.games
            .iter()
            .find(|g| g.id == GameId::steam(id))
            .unwrap_or_else(|| panic!("{id}: {page:?}"))
            .clone()
    };
    assert_ne!(tile(588_430).state, GameState::NotInstalled);
    assert!(tile(588_430).needs_steam_client);
    let spooky = tile(356_670);
    assert_eq!(spooky.state, GameState::NotInstalled);
    assert!(spooky.mac_native, "the fake's platforms");
    assert!(!spooky.needs_steam_client);
    assert_eq!(spooky.renderer, None);

    let ids = async |filters: Vec<F>, search: Option<&str>| {
        let q = GameQuery {
            filters,
            search: search.map(str::to_owned),
            ..GameQuery::default()
        };
        let page = games_list(s, q).await.unwrap();
        page.games.into_iter().map(|g| g.id).collect::<Vec<_>>()
    };
    let spooky_id = vec![GameId::steam(356_670)];
    assert_eq!(ids(vec![F::MacNative], None).await, spooky_id);
    assert_eq!(ids(vec![], Some(spooky.title.as_str())).await, spooky_id);
    assert!(
        !ids(vec![F::Installed], None).await.contains(&spooky_id[0]),
        "not installed"
    );
    assert_eq!(ids(vec![F::Steam], None).await.len(), cli.apps.len());

    // The page of an owned title offers Install; it is not an error.
    let d = game_get(s, GameId::steam(356_670)).await.unwrap();
    assert_eq!(d.summary, spooky);
    assert_eq!(d.prefix, None);
    assert_eq!(d.install_dir, None);
    assert!(d.chain.is_empty() && d.builds.is_empty());
    let e2 = game_get(s, GameId::steam(630)).await.unwrap_err();
    assert_eq!(e2.kind, wtm_model::ErrorKind::NotFound);

    // The install record reaches the page: a redistributable it needs, and a job that died.
    let mut r = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    r.deps.needs = vec!["needs-redist:openal-2.0.7".into()];
    r.writing = Some(WriteMark {
        job: "install".into(),
        since: 1,
    });
    r.write(&data).unwrap();
    let d = game_get(s, GameId::steam(588_430)).await.unwrap();
    assert!(
        d.flags
            .iter()
            .any(|f| f.as_str() == "needs-redist:openal-2.0.7"),
        "{:?}",
        d.flags
    );
    assert!(d.verify_offered);
    // PICS names a newer build than the acf: the Update badge.
    let mut p = PicsSummary::read(&data, 588_430).unwrap();
    p.buildids.insert("public".into(), u32::MAX);
    p.write(&data).unwrap();
    let page = games_list(s, GameQuery::default()).await.unwrap();
    assert!(
        page.games
            .iter()
            .any(|g| g.id == GameId::steam(588_430) && g.update_available),
        "{page:?}"
    );
}

/// A minimal x86-64 PE whose `.rdata` names `dlls` (the routing reads real headers).
fn pe(dlls: &[&str]) -> Vec<u8> {
    let mut b = vec![0u8; 0x80];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b.extend_from_slice(b"PE\0\0");
    b.extend_from_slice(&0x8664u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0x6000_0000u32.to_le_bytes());
    b.extend_from_slice(&[0u8; 8]);
    b.extend_from_slice(&240u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 2]);
    b.extend_from_slice(&[0u8; 240]);
    for d in dlls {
        b.push(0);
        b.extend_from_slice(d.as_bytes());
    }
    b.push(0);
    b
}

/// Depots by app id: real bytes, so the library's scan of the installed files decides.
struct Depots(HashMap<u32, Vec<(&'static str, Vec<u8>)>>);

#[async_trait::async_trait]
impl SteamDownloader for Depots {
    fn caps(&self) -> wtm_model::DownloaderCaps {
        FakeSteamDownloader::steamroom().caps()
    }

    async fn install(
        &self,
        request: &DepotRequest,
        _cx: &JobCx,
    ) -> Result<wtm_model::DepotResult, CoreError> {
        let files = &self.0[&request.appid];
        let dest = request.dest.as_path();
        if !request.manifest_only {
            for (rel, bytes) in files {
                let p = dest.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, bytes).unwrap();
            }
        }
        Ok(wtm_model::DepotResult {
            appid: request.appid,
            buildid: Some(20_123_456),
            installed_depots: vec![wtm_model::InstalledDepot {
                depot: request.appid + 1,
                manifest: "7604377918839582995".into(),
                size: wtm_model::Bytes(1024),
            }],
            bytes_downloaded: wtm_model::Bytes(1024),
            files: request
                .manifest_only
                .then(|| files.iter().map(|(n, _)| (*n).to_owned()).collect()),
        })
    }
}

/// Answers for any app with a name and `installdir` of its own.
struct AnyPics;

#[async_trait::async_trait]
impl PicsSource for AnyPics {
    async fn app_info(
        &self,
        appid: u32,
        _account: Option<&SteamAccountRef>,
    ) -> Result<AppInfo, CoreError> {
        let text = format!(
            "\"appinfo\"\n{{\n\"appid\" \"{appid}\"\n\"common\"\n{{\n\"name\" \"Title {appid}\"\n\
             \"type\" \"Game\"\n\"oslist\" \"windows\"\n}}\n\"config\"\n{{\n\
             \"installdir\" \"Title{appid}\"\n}}\n}}\n"
        );
        wtm_steam::pics::parse_pics_buffer(appid, text.as_bytes())
    }
}

/// `steam uninstall` keeps nothing of the title and `steam verify` finds nothing bad.
struct CleanVerifier;

#[async_trait::async_trait]
impl wtm_steam::download::SteamVerifier for CleanVerifier {
    async fn verify(
        &self,
        _appid: u32,
        _depots: &[wtm_model::InstalledDepot],
        _dest: &Path,
        _branch: Option<&str>,
        _cx: &JobCx,
    ) -> Result<wtm_steam::download::VerifyReport, CoreError> {
        Ok(wtm_steam::download::VerifyReport {
            depots: 1,
            files: 2,
            bad_chunks: 0,
            refetched: 0,
        })
    }
}

/// The acceptance block on the real library and planner, with only Steam's own side faked: the
/// library is counted, a Steamworks title routes to the Steam prefix and a DRM-free one to its
/// own, verify finds nothing bad, and a title uninstalled with its files installs again. The CLI
/// runs of the same lines need the user's sign-in (ATTENDED_QUEUE row 30).
#[tokio::test]
async fn steam_accept_block_routes_installs_through_the_merged_library() {
    use crate::api::JobResult as R;
    use crate::services::library::game_explain;

    let mut e = env();
    let depots = Arc::new(Depots(
        [
            (
                967_460,
                vec![
                    ("bin/amd64/redeclipse.exe", pe(&["opengl32.dll"])),
                    ("data/maps.pak", vec![0u8; 8]),
                ],
            ),
            (
                588_430,
                vec![
                    ("FalloutShelter.exe", pe(&["d3d11.dll"])),
                    (
                        "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                        b"MZ".to_vec(),
                    ),
                ],
            ),
        ]
        .into_iter()
        .collect(),
    ));
    let mut seams = e.s.seams.clone();
    seams.downloaders = vec![depots];
    e.s.seams = seams;
    let data = e.s.root.data.clone();
    lock(&TEST_PICS).insert(data.clone(), Arc::new(AnyPics));
    lock(&super::super::manage::TEST_VERIFIER).insert(data.clone(), Arc::new(CleanVerifier));
    // The renderers the planner needs for a chain, as an install leaves them.
    let cat = wtm_catalog::compiled().unwrap().catalog();
    let r = cat
        .artifact_ref(&wtm_model::ArtifactId::new("renderer/dxmt-0.80").unwrap())
        .unwrap();
    std::fs::create_dir_all(wtm_testkit::fixtures::artifact_root(&data, &r)).unwrap();

    signin_wait(&e.s, Some(30)).await.unwrap();
    let job = library_refresh(&e.s).unwrap().job;
    let done = e.s.jobs.wait(job).await.unwrap();
    let R::SteamLibrary(lib) = done.result else {
        panic!("{:?}", done.result)
    };
    assert!(lib.count > 0, "steam library --refresh --count");

    let installed = async |appid: u32| {
        let job = install(&e.s, appid, InstallOptions::default()).unwrap().job;
        e.s.jobs
            .wait(job)
            .await
            .unwrap_or_else(|err| panic!("install {appid}: {err:?}"));
        let x = game_explain(&e.s, GameId::steam(appid)).await.unwrap();
        x.prefix.expect("a planned prefix").to_string()
    };
    let own = installed(967_460).await;
    assert!(own.starts_with("g-"), "DRM-free: {own}");
    let shared = installed(588_430).await;
    assert!(shared.starts_with("steam-"), "Steamworks: {shared}");

    let job = super::super::manage::verify(&e.s, 588_430).unwrap().job;
    let R::SteamVerify(v) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!("verify")
    };
    assert_eq!(v.bad_chunks, 0);

    let files = Layout::of(&e.s).steamapps().join("common/Title967460");
    assert!(files.is_dir());
    let job = super::super::manage::uninstall(&e.s, 967_460, true)
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    assert!(!files.exists(), "--delete-files");
    assert!(
        AppManifest::read_from(&Layout::of(&e.s).steamapps(), 967_460)
            .unwrap()
            .is_none()
    );
    let again = installed(967_460).await;
    assert_eq!(again, own, "the same prefix after a reinstall");
    assert!(files.join("bin/amd64/redeclipse.exe").is_file());

    // Where the client looks (M2 sitting, items 2 and 1): `S:\SteamLibrary`, and nothing lands
    // under library 0, where the alias would append its switch to the game.
    let files = data.join("steam/library/SteamLibrary/steamapps/common/Title967460");
    assert!(files.is_dir(), "{}", files.display());
    assert!(!data.join("steam/library/steamapps").exists());
    let plan = crate::services::library::launch_plan(
        &e.s,
        crate::api::PlanTarget::Game(GameId::steam(588_430)),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert!(
        plan.program
            .exe
            .as_str()
            .starts_with("S:\\SteamLibrary\\steamapps\\common\\"),
        "{}",
        plan.program.exe.as_str()
    );
    assert!(!plan.program.exe.as_str().contains("Launcher.exe"));
}

/// The tree of the M2 sitting, as the user has it: the client's folder, and a hand-made link at
/// the old path. Every reader takes the real folder, and the link stays what it was.
#[tokio::test(start_paused = true)]
async fn steam_the_sittings_hand_made_link_keeps_working() {
    let e = signed_in().await;
    let data = e.s.root.data.clone();
    let real = data.join("steam/library/SteamLibrary/steamapps");
    std::fs::create_dir_all(real.join("common/Game")).unwrap();
    std::fs::write(real.join("common/Game/Game.exe"), b"MZ").unwrap();
    let link = data.join("steam/library/steamapps");
    std::os::unix::fs::symlink("SteamLibrary/steamapps", &link).unwrap();
    AppManifest {
        appid: 356_670,
        name: "Game".into(),
        installdir: "Game".into(),
        state_flags: 4,
        last_updated: 1,
        size_on_disk: 2,
        buildid: 3,
        last_owner: "0".into(),
        auto_update_behavior: 1,
        installed_depots: Vec::new(),
        language: "english".into(),
    }
    .write_to(&real)
    .unwrap();

    let view = library(
        &e.s,
        SteamLibraryQuery {
            filter: Some(SteamFilter::Installed),
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(view.apps.len(), 1);
    assert_eq!(view.apps[0].appid, 356_670);
    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        Path::new("SteamLibrary/steamapps")
    );
}

fn owned_app(appid: u32) -> OwnedApp {
    OwnedApp {
        appid,
        name: format!("Title {appid}"),
        playtime_minutes: 0,
        last_played: None,
    }
}

/// `--compare-client` with no Steam prefix and no CM: what is known, and nothing made up.
#[tokio::test(start_paused = true)]
async fn steam_compare_client_says_what_it_could_not_read() {
    let e = cached().await;
    let view = library(
        &e.s,
        SteamLibraryQuery {
            compare_client: true,
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    let c = view.compare.unwrap();
    assert_eq!(c.ours as usize, cached_ids(&e).await.len());
    assert_eq!((c.wide, c.client), (None, None));
}

#[tokio::test(start_paused = true)]
async fn steam_compare_client_names_the_titles_only_the_wide_list_has() {
    let e = cached().await;
    let ids = cached_ids(&e).await;
    let mut wide: Vec<OwnedApp> = ids.iter().copied().map(owned_app).collect();
    wide.push(owned_app(4_000));
    lock(&TEST_WIDE).insert(e.s.root.data.clone(), wide);
    let view = library(
        &e.s,
        SteamLibraryQuery {
            compare_client: true,
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    let c = view.compare.unwrap();
    assert_eq!(c.wide, Some(c.ours + 1));
    assert_eq!(c.only_wide.len(), 1);
    assert_eq!(c.only_wide[0].appid, 4_000);
    assert_eq!(c.only_wide[0].title, "Title 4000");
    assert!(
        library(&e.s, SteamLibraryQuery::default())
            .await
            .unwrap()
            .compare
            .is_none(),
        "only when asked"
    );
}

/// A live session keeps its title's files: no update, verify or uninstall under a running game.
#[tokio::test(start_paused = true)]
async fn steam_jobs_refuse_a_running_title() {
    use crate::services::steam as svc;
    use wtm_supervisor::journal::SessionJournal as _;

    let e = signed_in().await;
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let journal = crate::services::sessions::journal(&e.s);
    let rec = running_record(&e.s, GameId::steam(588_430));
    journal.put(&rec).unwrap();

    let refused = [
        svc::steam_install(&e.s, 588_430, InstallOptions::default())
            .await
            .unwrap_err(),
        svc::steam_verify(&e.s, 588_430).await.unwrap_err(),
        svc::steam_uninstall(&e.s, 588_430, true).await.unwrap_err(),
    ];
    for err in refused {
        assert_eq!(err.kind, ErrorKindView::Conflict, "{err:?}");
        assert!(err.message.contains("is running"), "{err:?}");
    }
    let steamapps = Layout::of(&e.s).steamapps();
    assert!(steamapps.join("common/FalloutShelter").is_dir());

    // Another title's session changes nothing for this one.
    let mut other = rec;
    other.game = Some(GameId::steam(356_670));
    journal.put(&other).unwrap();
    let job = svc::steam_uninstall(&e.s, 588_430, true).await.unwrap().job;
    e.s.jobs.wait(job).await.unwrap();
    assert!(!steamapps.join("common/FalloutShelter").exists());
}

/// A job looks for a session again under the app lock: one that started after the service's check
/// (or a job resumed under a running game) writes nothing.
#[tokio::test(start_paused = true)]
async fn steam_jobs_refuse_a_session_that_started_after_their_first_check() {
    use wtm_supervisor::journal::SessionJournal as _;

    let e = env_files(vec![("FalloutShelter.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let rec = running_record(&e.s, GameId::steam(588_430));
    crate::services::sessions::journal(&e.s).put(&rec).unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    assert_eq!(
        e.s.jobs.wait(job).await.unwrap_err().kind,
        ErrorKindView::Conflict
    );
    let job = super::super::manage::uninstall(&e.s, 588_430, true)
        .unwrap()
        .job;
    assert_eq!(
        e.s.jobs.wait(job).await.unwrap_err().kind,
        ErrorKindView::Conflict
    );
    let steamapps = Layout::of(&e.s).steamapps();
    assert!(
        steamapps
            .join("common")
            .read_dir()
            .unwrap()
            .next()
            .is_some()
    );
}

/// A dependencies stage that cannot run keeps what the record knew, with its reason.
#[tokio::test(start_paused = true)]
async fn steam_dependencies_keep_the_record_when_the_stage_cannot_run() {
    use wtm_steam::installs::DepsState;

    let e = env_files(vec![
        ("FalloutShelter.exe", 64),
        ("FalloutShelter_Data/Plugins/x86_64/steam_api64.dll", 8),
        ("_CommonRedist/vcredist/2022/VC_redist.x64.exe", 16),
    ]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let data = &e.s.root.data;
    let mut r = InstallRecord::read(data, 588_430).unwrap().unwrap();
    r.deps = DepsState {
        prefix: Some("g-x-67e29fb3".into()),
        needs: vec!["needs-redist:openal-2.0.7".into()],
        retry: vec!["vcrun2022-x64".into()],
        ..DepsState::default()
    };
    r.write(data).unwrap();
    let target = wtm_model::PrefixId::game("x", "67e29fb3").unwrap();
    // No supervisor here: a launch's stage cannot reach a prefix.
    let cx = JobCx::detached();
    let d = super::super::manage::ensure_dependencies(&e.s, 588_430, &target, &cx).await;
    assert_eq!(d.prefix.as_deref(), Some("g-x-67e29fb3"));
    assert_eq!(d.needs, ["needs-redist:openal-2.0.7"]);
    assert_eq!(d.retry, ["vcrun2022-x64"]);
    assert!(d.pending.is_some(), "{d:?}");
    assert_eq!(InstallRecord::read(data, 588_430).unwrap().unwrap().deps, d);
    // A title with nothing left to do takes no Wine and keeps its record.
    let mut r = InstallRecord::read(data, 588_430).unwrap().unwrap();
    r.deps = DepsState::default();
    r.write(data).unwrap();
    let d = super::super::manage::ensure_dependencies(&e.s, 588_430, &target, &cx).await;
    assert_eq!(d, DepsState::default());
}

/// `ensure_dependencies` trusts a finished record only as far as the target prefix agrees: a
/// `prefix reset`, a `steam client rebuild`, a deleted prefix or a move to another prefix loses
/// the depot's installers, and the launch's stage runs again. This core has no supervisor, so a
/// stage that tries shows as `pending`.
#[tokio::test(start_paused = true)]
async fn steam_dependencies_run_again_when_the_prefix_lost_them() {
    use wtm_model::{AppliedState, PrefixRole, SyncMode};
    use wtm_steam::installs::DepsState;
    use wtm_testkit::fixtures;

    let e = env_files(vec![
        ("FalloutShelter.exe", 64),
        ("_CommonRedist/vcredist/2022/VC_redist.x64.exe", 16),
    ]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let data = &e.s.root.data;
    let rt = fixtures::sikarugir(data);
    let target = wtm_model::PrefixId::game("fallout-shelter", &rt.spec.artifact.sha8()).unwrap();
    let dir = wtm_prefix::layout::prefix_dir(data, &target);
    std::fs::create_dir_all(&dir).unwrap();
    let role = PrefixRole::Game {
        game: GameId::steam(588_430),
    };
    let mut meta = fixtures::prefix_meta(target.clone(), role, &rt, SyncMode::Msync);
    meta.applied.redists.insert("vcrun2022-x64".to_owned());
    wtm_prefix::layout::write_meta_at(&dir, &meta).unwrap();
    let done = DepsState {
        prefix: Some(target.to_string()),
        steps: vec!["vcrun2022-x64".into()],
        ..DepsState::default()
    };
    let finished = |d: &DepsState| {
        let mut r = InstallRecord::read(data, 588_430).unwrap().unwrap();
        r.deps = d.clone();
        r.write(data).unwrap();
    };
    let cx = JobCx::detached();
    let ensure = |t: wtm_model::PrefixId| {
        let (s, cx) = (super::super::manage::owned(&e.s), cx.clone());
        async move { super::super::manage::ensure_dependencies(&s, 588_430, &t, &cx).await }
    };

    // The record and the prefix agree: no stage, the record untouched.
    finished(&done);
    assert_eq!(ensure(target.clone()).await, done);

    // Another prefix (a reroute, a new runtime): the stage runs, though this one has the step.
    let other = wtm_model::PrefixId::steam_local(&rt.spec.artifact.sha8()).unwrap();
    assert!(ensure(other).await.pending.is_some());

    // `prefix reset` keeps the id and empties `AppliedState`.
    finished(&done);
    meta.applied = AppliedState::default();
    wtm_prefix::layout::write_meta_at(&dir, &meta).unwrap();
    let d = ensure(target.clone()).await;
    assert!(d.pending.is_some(), "the stage ran again: {d:?}");
    assert_eq!(d.steps, done.steps, "what it owes stays on the record");
    assert_eq!(InstallRecord::read(data, 588_430).unwrap().unwrap().deps, d);

    // `steam client rebuild`, `steam signout --delete-client-prefix`: no prefix at all.
    finished(&done);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(ensure(target.clone()).await.pending.is_some());

    // A title with no record decides on the prefix alone, and gets no record from a launch: it
    // would claim update ownership.
    InstallRecord::remove(data, 588_430).unwrap();
    assert!(ensure(target).await.pending.is_some());
    assert_eq!(InstallRecord::read(data, 588_430).unwrap(), None);
}

/// A journal row of a running session of `game`.
fn running_record(s: &Services, game: GameId) -> wtm_supervisor::journal::SessionRecord {
    use wtm_model::{PrefixRole, SessionKind, SessionState, SyncMode};
    use wtm_supervisor::journal::{Owner, SessionRecord};
    use wtm_testkit::fixtures;

    let rt = fixtures::sikarugir(&s.root.data);
    let id = wtm_model::PrefixId::scratch("t", &rt.spec.artifact.sha8()).unwrap();
    let dir = s.root.data.join("prefixes").join(id.as_str());
    let meta = fixtures::prefix_meta(id.clone(), PrefixRole::Scratch, &rt, SyncMode::Msync);
    SessionRecord {
        schema: SessionRecord::SCHEMA,
        id: wtm_model::SessionId::new("01JC00000000000000000000B1").unwrap(),
        state: SessionState::Running {
            game_mode: wtm_model::GameModeState::NotEligible,
        },
        kind: SessionKind::Game,
        game: Some(game),
        title: "Fallout Shelter".into(),
        exe: "C:\\t.exe".into(),
        prefix: id,
        renderer: None,
        launch_model: wtm_model::LaunchModel::Plain,
        log: fixtures::path(dir.join("wine.log")),
        dir: fixtures::path(&dir),
        leader: None,
        pgid: None,
        wineserver: None,
        owner: Owner {
            pid: 1,
            start_time: 2,
        },
        plan_inputs_hash: wtm_model::Digest([3; 32]),
        started_at_us: 1,
        spawned_at_us: Some(1),
        first_window_at_us: None,
        ended_at_us: None,
        installed_prefix: wtm_model::InstalledPrefix::at(meta, fixtures::path(&dir)),
        runtime: rt,
        outcome: None,
    }
}

/// Red Eclipse 2 ships Steamworks, so its pre-download scan alone says it needs the client, but
/// its recipe (rev 2, `needs_steam_client = false`) runs it without: `--filter needs-steam-client`
/// follows the recipe, as the planner, `game explain` and the library's `GameSummary` do. A title
/// whose recipe agrees with the scan (Fallout Shelter) stays on the list.
#[tokio::test(start_paused = true)]
async fn steam_library_needs_client_filter_follows_a_recipe_over_the_scan() {
    let mut e = env();
    let depots = Arc::new(Depots(
        [
            (
                967_460,
                vec![
                    ("bin/amd64/redeclipse.exe", pe(&["opengl32.dll"])),
                    ("bin/amd64/steam_api64.dll", b"MZ".to_vec()),
                ],
            ),
            (
                588_430,
                vec![
                    ("FalloutShelter.exe", pe(&["d3d11.dll"])),
                    (
                        "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                        b"MZ".to_vec(),
                    ),
                ],
            ),
        ]
        .into_iter()
        .collect(),
    ));
    let mut seams = e.s.seams.clone();
    seams.downloaders = vec![depots];
    e.s.seams = seams;
    lock(&TEST_PICS).insert(e.s.root.data.clone(), Arc::new(AnyPics));
    signin_wait(&e.s, Some(30)).await.unwrap();
    for appid in [967_460, 588_430] {
        let job = install(&e.s, appid, InstallOptions::default()).unwrap().job;
        e.s.jobs
            .wait(job)
            .await
            .unwrap_or_else(|err| panic!("install {appid}: {err:?}"));
        let scan = InstallRecord::read(&e.s.root.data, appid)
            .unwrap()
            .unwrap()
            .scan
            .unwrap();
        assert_eq!(scan.drm, "steamworks", "{appid}");
        assert!(scan.needs_steam_client, "{appid}: the scan's own answer");
    }
    assert_eq!(
        crate::services::compat::recipe_needs_steam_client(&GameId::steam(967_460)),
        Some(false)
    );
    let lib = library(
        &e.s,
        SteamLibraryQuery {
            filter: Some(SteamFilter::NeedsSteamClient),
            ..SteamLibraryQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        lib.apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
        [588_430]
    );
}

// ---- M4 (WP-4.6) -------------------------------------------------------------------------------

/// `steam adopt` (M4 task 6): an existing library's acf titles are adopted as they are, an owned
/// title's folder without an acf gets one from PICS, each gets a record in the new folder, and a
/// verification runs per title; the library then lists them from that folder.
#[tokio::test]
async fn steam_adopt_registers_the_folder_matches_its_titles_and_verifies_them() {
    let e = cached().await;
    let v = Arc::new(FakeVerifier(Mutex::new(Vec::new())));
    lock(&super::super::manage::TEST_VERIFIER).insert(e.s.root.data.clone(), v.clone());
    let ext = std::fs::canonicalize(e._tmp.path()).unwrap().join("Old");
    let steamapps = ext.join("SteamLibrary/steamapps");
    // An acf the user's earlier Steam wrote, and a folder whose acf was lost.
    std::fs::create_dir_all(steamapps.join("common/Spooky")).unwrap();
    std::fs::write(
        steamapps.join("appmanifest_356670.acf"),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"356670\"\n\t\"name\"\t\t\"Spooky's Jump Scare Mansion\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"Spooky\"\n\t\"buildid\"\t\t\"77\"\n\t\"InstalledDepots\"\n\t{\n\t\t\"356671\"\n\t\t{\n\t\t\t\"manifest\"\t\t\"123\"\n\t\t\t\"size\"\t\t\"10\"\n\t\t}\n\t}\n}\n",
    )
    .unwrap();
    std::fs::create_dir_all(steamapps.join("common/fallOutshelter")).unwrap();
    std::fs::create_dir_all(steamapps.join("common/NotOwned")).unwrap();

    let job = super::super::steam_adopt(&e.s, ext.to_str().unwrap().to_owned())
        .await
        .unwrap()
        .job;
    let done = e.s.jobs.wait(job).await.unwrap();
    let JobResult::SteamAdopt(r) = done.result else {
        panic!("{:?}", done.result)
    };
    assert_eq!(r.library_folder, "lf-2");
    assert_eq!(r.apps, [356_670, 588_430]);
    let fs = AppManifest::read_from(&steamapps, 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(fs.installdir, "fallOutshelter", "the folder's own spelling");
    assert_eq!(
        fs.installed_depots[0].manifest, "7604377918839582995",
        "PICS's public depot"
    );
    for appid in [356_670, 588_430] {
        let rec = InstallRecord::read(&e.s.root.data, appid).unwrap().unwrap();
        assert_eq!(rec.library.as_deref(), Some("lf-2"));
        assert_eq!(rec.downloader, DownloaderKind::Steamroom);
    }
    // One verification per title, in the adopted folder (jobs of their own), ended before the
    // adopt job ends (so the CLI does not exit while they run).
    let mut calls: Vec<(u32, PathBuf)> =
        v.0.lock()
            .unwrap()
            .iter()
            .map(|c| (c.0, c.2.clone()))
            .collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            (356_670, steamapps.join("common/Spooky")),
            (588_430, steamapps.join("common/fallOutshelter"))
        ]
    );
    // The library sees both, from the new folder.
    let lib = library(&e.s, SteamLibraryQuery::default()).await.unwrap();
    for appid in [356_670, 588_430] {
        let a = lib.apps.iter().find(|a| a.appid == appid).unwrap();
        assert_eq!(a.state, AppInstallState::Installed, "{appid}");
    }
    assert_eq!(
        super::super::manage::title_steamapps(&e.s.root.data, 588_430),
        steamapps
    );
    // Adopting it again changes nothing and keeps the records.
    let job = super::super::steam_adopt(&e.s, ext.to_str().unwrap().to_owned())
        .await
        .unwrap()
        .job;
    let JobResult::SteamAdopt(again) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(
        (again.library_folder.as_str(), again.apps.len()),
        ("lf-2", 2)
    );
}

/// `steam adopt` keeps what an acf title's Steam installed (review of WP-4.6): its language, its
/// DLC depots' apps and its beta branch become the record's request, so the first update repeats
/// them instead of switching to the Mac's language and dropping the DLC; and a Steam for Mac
/// library's copy (its installed depot is PICS's macOS one) is not adopted at all.
#[tokio::test]
async fn steam_adopt_keeps_the_acfs_language_dlc_and_branch_and_skips_a_mac_build() {
    let e = cached().await;
    let v = Arc::new(FakeVerifier(Mutex::new(Vec::new())));
    lock(&super::super::manage::TEST_VERIFIER).insert(e.s.root.data.clone(), v);
    let ext = std::fs::canonicalize(e._tmp.path()).unwrap().join("Bottle");
    let steamapps = ext.join("SteamLibrary/steamapps");
    std::fs::create_dir_all(steamapps.join("common/FalloutShelter")).unwrap();
    std::fs::write(
        steamapps.join("appmanifest_588430.acf"),
        "\"AppState\"\n{\n\"appid\" \"588430\"\n\"name\" \"Fallout Shelter\"\n\"StateFlags\" \"4\"\n\
         \"installdir\" \"FalloutShelter\"\n\"buildid\" \"5\"\n\"InstalledDepots\"\n{\n\
         \"588431\"\n{\n\"manifest\" \"1\"\n\"size\" \"10\"\n}\n\"588435\"\n{\n\"manifest\" \"2\"\n\
         \"size\" \"3\"\n\"dlcappid\" \"600000\"\n}\n}\n\"UserConfig\"\n{\n\"language\" \"french\"\n\
         \"BetaKey\" \"beta\"\n}\n}\n",
    )
    .unwrap();
    // A Steam for Mac copy: its only installed depot is a macOS one in PICS's cache.
    std::fs::create_dir_all(steamapps.join("common/Spooky")).unwrap();
    std::fs::write(
        steamapps.join("appmanifest_356670.acf"),
        "\"AppState\"\n{\n\"appid\" \"356670\"\n\"name\" \"Spooky\"\n\"StateFlags\" \"4\"\n\
         \"installdir\" \"Spooky\"\n\"InstalledDepots\"\n{\n\"356672\"\n{\n\"manifest\" \"3\"\n\
         \"size\" \"10\"\n}\n}\n}\n",
    )
    .unwrap();
    let mut mac = PicsSummary::of(
        &wtm_steam::pics::parse_pics_buffer(588_430, APPINFO_588430.as_bytes()).unwrap(),
        now_unix(),
    );
    mac.appid = 356_670;
    mac.depots = vec![
        wtm_steam::pics::DepotPlatform {
            depot: 356_671,
            oslist: vec![Platform::Windows],
            osarch: None,
        },
        wtm_steam::pics::DepotPlatform {
            depot: 356_672,
            oslist: vec![Platform::MacOs],
            osarch: None,
        },
    ];
    mac.write(&e.s.root.data).unwrap();

    let job = super::super::steam_adopt(&e.s, ext.to_str().unwrap().to_owned())
        .await
        .unwrap()
        .job;
    let JobResult::SteamAdopt(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.apps, [588_430], "the Mac copy is not adopted");
    assert!(
        InstallRecord::read(&e.s.root.data, 356_670)
            .unwrap()
            .is_none()
    );
    let rec = InstallRecord::read(&e.s.root.data, 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            rec.language.as_str(),
            rec.branch.as_deref(),
            rec.dlc.as_slice(),
            rec.dlc_all
        ),
        ("french", Some("beta"), &[600_000][..], false)
    );
    // The update repeats it.
    let o = repeat_request(InstallOptions::default(), &rec);
    assert_eq!(o.language.as_deref(), Some("french"));
    assert_eq!(o.branch.as_deref(), Some("beta"));
    assert_eq!(o.dlc, Some(DlcSelection::Only { ids: vec![600_000] }));
}

/// An update's routing flip moves saves only out of a game's own prefix into the Steam prefix
/// (M4 task 4; review of WP-4.6): the Steam prefix's whole profile is never copied into a game's.
#[test]
fn steam_update_saves_follow_only_into_the_steam_prefix() {
    let g = wtm_model::PrefixId::game("red-eclipse-2", "0123abcd").unwrap();
    let st = wtm_model::PrefixId::steam_local("0123abcd").unwrap();
    // The flip: the scan's routing changed, and both sides are known.
    assert_eq!(
        routing_flipped(Some((false, g.clone())), Some(true)),
        Some(g.clone())
    );
    assert_eq!(
        routing_flipped(Some((true, st.clone())), Some(false)),
        Some(st.clone())
    );
    assert_eq!(routing_flipped(Some((false, g.clone())), Some(false)), None);
    assert_eq!(routing_flipped(None, Some(true)), None, "a first install");
    assert_eq!(
        routing_flipped(Some((false, g.clone())), None),
        None,
        "no new scan"
    );
    assert!(saves_follow(&g, &st));
    assert!(
        !saves_follow(&st, &g),
        "Steam prefix to a game's: nothing copied"
    );
    assert!(!saves_follow(&g, &g));
    let other = wtm_model::PrefixId::game("other", "0123abcd").unwrap();
    assert!(!saves_follow(&g, &other));
}

/// `steam install --library` into a connected second folder (M4 task 5; review of WP-4.6): the
/// acf and the files land in that folder and nothing in the default one; the record and the result
/// name it; the space check asks that folder's volume; an update without `--library` stays there,
/// and `--library default` for it is refused.
#[tokio::test(start_paused = true)]
async fn steam_install_into_a_second_library_folder_stays_there() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (ext, lf2) = second_folder(&e);
    let space = Arc::new(SpaceSeen::default());
    e.s.jobs.set_space(space.clone());
    let lib = |id: Option<&str>| InstallOptions {
        library: id.map(str::to_owned),
        ..InstallOptions::default()
    };
    // An unknown folder: NotFound, its id in `detail` only.
    let unknown = super::super::steam_install(&e.s, 588_430, lib(Some("lf-9")))
        .await
        .unwrap_err();
    assert_eq!(unknown.kind, ErrorKindView::NotFound, "{unknown:?}");
    assert_eq!(
        unknown.message,
        "there is no such library folder; Settings lists the library folders"
    );
    assert!(
        unknown
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("\"lf-9\"")),
        "{unknown:?}"
    );

    let job = super::super::steam_install(&e.s, 588_430, lib(Some("lf-2")))
        .await
        .unwrap()
        .job;
    let JobResult::SteamInstall(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.library, "lf-2");
    assert!(lf2.join("appmanifest_588430.acf").is_file());
    assert!(lf2.join("common/FalloutShelter/Game.exe").is_file());
    let default = wtm_model::default_steamapps(&data);
    assert!(!default.join("appmanifest_588430.acf").exists());
    assert!(
        !default.join("common").exists(),
        "nothing in the default folder"
    );
    let rec = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    assert_eq!(rec.library.as_deref(), Some("lf-2"));
    let asked = space.paths();
    assert!(!asked.is_empty(), "the space was checked");
    assert!(asked.iter().all(|p| p.starts_with(&ext)), "{asked:?}");

    let job = super::super::steam_install(&e.s, 588_430, lib(None))
        .await
        .unwrap()
        .job;
    let JobResult::SteamInstall(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.library, "lf-2", "an update stays in its folder");
    let last = e.downloader.installs().pop().unwrap();
    assert!(last.dest.as_path().starts_with(&lf2), "{}", last.dest);
    let e2 = super::super::steam_install(&e.s, 588_430, lib(Some("default")))
        .await
        .unwrap_err();
    assert_eq!(e2.kind, ErrorKindView::Conflict);
    // The app labels folders by their location only: the ids are in `detail`.
    assert_eq!(
        e2.message,
        "steam:588430 is already in another library folder; uninstall it first to install it \
         into the folder you picked"
    );
    assert_eq!(
        e2.detail.as_deref(),
        Some("it is in the library folder lf-2, not default")
    );
}

/// The space check on the folder's volume refuses before any of the payload is written: only the
/// manifest-only pass ran, and nothing is in the folder.
#[tokio::test(start_paused = true)]
async fn steam_install_into_a_full_folder_stops_before_the_download() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let (_, lf2) = second_folder(&e);
    e.s.jobs.set_space(Arc::new(SpaceSeen {
        full: true,
        ..SpaceSeen::default()
    }));
    let o = InstallOptions {
        library: Some("lf-2".into()),
        ..InstallOptions::default()
    };
    let job = super::super::steam_install(&e.s, 588_430, o)
        .await
        .unwrap()
        .job;
    let err = e.s.jobs.wait(job).await.unwrap_err();
    assert_eq!(err.kind, ErrorKindView::NoSpace);
    let reqs = e.downloader.installs();
    assert!(reqs.iter().all(|r| r.manifest_only), "{reqs:?}");
    assert!(!lf2.join("common/FalloutShelter").exists());
    assert!(!lf2.join("appmanifest_588430.acf").exists());
}

/// An install into a second folder that stopped before its acf goes on there (review of WP-4.6):
/// Resume, and a plain `steam install` too, write into the recorded folder, not the default one.
#[tokio::test(start_paused = true)]
async fn steam_an_interrupted_install_into_a_second_folder_resumes_there() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (_, lf2) = second_folder(&e);
    e.downloader.fail_next(cm_refusal());
    let o = InstallOptions {
        library: Some("lf-2".into()),
        ..InstallOptions::default()
    };
    let job = super::super::steam_install(&e.s, 588_430, o)
        .await
        .unwrap()
        .job;
    assert!(e.s.jobs.wait(job).await.is_err());
    assert!(!lf2.join("appmanifest_588430.acf").exists());
    assert_eq!(
        resume_options(&data, 588_430).library.as_deref(),
        Some("lf-2")
    );

    let job = super::super::steam_resume_install(&e.s, 588_430)
        .await
        .unwrap()
        .job;
    let JobResult::SteamInstall(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.library, "lf-2");
    let last = e.downloader.installs().pop().unwrap();
    assert!(last.dest.as_path().starts_with(&lf2), "{}", last.dest);
    assert!(lf2.join("appmanifest_588430.acf").is_file());
    assert!(
        !wtm_model::default_steamapps(&data)
            .join("appmanifest_588430.acf")
            .exists()
    );
}

/// The `DriveNotConnected` notices `e` saw.
fn drive_notices(e: &Env) -> usize {
    e.events
        .events()
        .into_iter()
        .filter(|ev| {
            matches!(ev, CoreEvent::Notice(n) if n.code == wtm_model::NoticeCode::DriveNotConnected)
        })
        .count()
}

/// Installs Fallout Shelter into `lf-2` on the German beta branch, then detaches that disk the
/// way an unplugged drive looks on the dev root: its folder moves to `<ext>.away` (marker and
/// all) and an empty directory stays at the mount point. Returns `(ext, lf-2's steamapps)`.
async fn installed_on_a_detached_folder(e: &Env) -> (PathBuf, PathBuf) {
    let (ext, lf2) = second_folder(e);
    let o = InstallOptions {
        library: Some("lf-2".into()),
        language: Some("german".into()),
        branch: Some("beta".into()),
        ..InstallOptions::default()
    };
    let job = super::super::steam_install(&e.s, 588_430, o)
        .await
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    assert!(lf2.join("appmanifest_588430.acf").is_file());
    std::fs::rename(&ext, ext.with_extension("away")).unwrap();
    std::fs::create_dir_all(&ext).unwrap();
    (ext, lf2)
}

/// Decision 28 (as in Steam): a title whose only copy is on a disk that is not connected reads as
/// not installed, and Install puts it in the default folder (or a connected `--library`) with
/// the request its record keeps (branch, language). `--library` naming the folder that is not
/// connected is refused with the notice; uninstall and verify still refuse (they act on the copy
/// on that disk). Nothing is written at the empty mount point and no client library entry is
/// added for it. `steam status` says absent with the folder, then installed.
#[tokio::test(start_paused = true)]
async fn steam_a_title_on_a_disconnected_folder_installs_again_into_the_default_folder() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (ext, _) = installed_on_a_detached_folder(&e).await;
    let st = status(&e.s).await.unwrap();
    let row = st.apps.iter().find(|a| a.appid == 588_430).unwrap();
    assert_eq!(row.state, AppInstallState::Absent);
    assert_eq!(row.away.as_deref(), Some("lf-2"));
    assert!(row.extra.is_empty());

    // Before the second install: uninstall and verify act on the copy on that disk: refused.
    assert_eq!(
        super::super::manage::uninstall(&e.s, 588_430, true)
            .unwrap_err()
            .kind,
        ErrorKindView::Conflict
    );
    let refused = super::super::manage::verify(&e.s, 588_430).unwrap_err();
    assert_eq!(refused.kind, ErrorKindView::Conflict);
    assert_eq!(
        refused.message,
        "This library folder's disk isn't connected. Connect it to verify its files."
    );
    let detail = refused.detail.clone().unwrap_or_default();
    assert!(
        detail.starts_with("steam:588430 is in the library folder lf-2 ("),
        "{detail}"
    );
    assert_eq!(drive_notices(&e), 2);
    let o = InstallOptions {
        library: Some("lf-2".into()),
        ..InstallOptions::default()
    };
    let err = super::super::steam_install(&e.s, 588_430, o)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKindView::Conflict, "{err:?}");
    // Plain words the app shows; the folder's id and root are in the detail (M4.5 polish 3).
    assert_eq!(
        err.message,
        "This library folder's disk isn't connected. Connect it and try again."
    );
    let detail = err.detail.clone().unwrap_or_default();
    assert!(
        detail.starts_with("the library folder lf-2 is not connected ("),
        "{detail}"
    );
    assert_eq!(drive_notices(&e), 3);

    let before = e.downloader.installs().len();
    let job = super::super::steam_install(&e.s, 588_430, InstallOptions::default())
        .await
        .unwrap()
        .job;
    let JobResult::SteamInstall(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.library, "default");
    let reqs = e.downloader.installs();
    assert!(reqs.len() > before, "downloaded again");
    let last = reqs.last().unwrap();
    let default = wtm_model::default_steamapps(&data);
    assert!(last.dest.as_path().starts_with(&default), "{}", last.dest);
    assert_eq!(last.language, "german", "the recorded language");
    assert_eq!(last.branch.as_deref(), Some("beta"), "the recorded branch");
    assert!(default.join("appmanifest_588430.acf").is_file());
    let rec = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    assert_eq!(rec.library.as_deref(), Some("default"));
    assert!(rec.writing.is_none());
    assert_eq!(drive_notices(&e), 3, "the install raised no notice");
    assert_eq!(
        std::fs::read_dir(&ext).unwrap().count(),
        0,
        "nothing written at the mount point"
    );
    assert!(
        super::super::titles::client_library_folders(&data).is_empty(),
        "no client library entry for lf-2"
    );
    let st = status(&e.s).await.unwrap();
    let row = st.apps.iter().find(|a| a.appid == 588_430).unwrap();
    assert_eq!(row.state, AppInstallState::Installed);
    assert_eq!(row.away, None);
}

/// Decision 28: the disk comes back after the second install. The copy installed last (the
/// default folder's) plays and is what updates; the returned copy is untouched and listed as an
/// extra copy (`extra`). Deleting it takes the user's `steam uninstall --library lf-2`: it
/// removes only that folder's acf and files and keeps the record; the copy that plays cannot be
/// removed that way. A plain uninstall with an extra copy left makes the record name that copy,
/// which then plays.
#[tokio::test(start_paused = true)]
async fn steam_on_return_the_copy_installed_last_plays_and_the_other_is_kept() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (ext, lf2) = installed_on_a_detached_folder(&e).await;
    let job = super::super::steam_install(&e.s, 588_430, InstallOptions::default())
        .await
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    // Plugged back in.
    let away = ext.with_extension("away");
    std::fs::remove_dir(&ext).unwrap();
    std::fs::rename(&away, &ext).unwrap();
    let acf2 = std::fs::read(lf2.join("appmanifest_588430.acf")).unwrap();
    let exe2 = std::fs::read(lf2.join("common/FalloutShelter/Game.exe")).unwrap();
    let default = wtm_model::default_steamapps(&data);

    let st = status(&e.s).await.unwrap();
    let row = st.apps.iter().find(|a| a.appid == 588_430).unwrap();
    assert_eq!(row.state, AppInstallState::Installed);
    assert_eq!(row.away, None);
    assert_eq!(row.extra, ["lf-2"]);
    let (f, _) = super::super::titles::find_installed(&data, 588_430).unwrap();
    assert_eq!(f.id, "default", "the copy installed last plays");
    // An update goes to the copy that plays.
    let job = super::super::steam_install(&e.s, 588_430, InstallOptions::default())
        .await
        .unwrap()
        .job;
    let JobResult::SteamInstall(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.library, "default");

    // The copy that plays is not removed by `--library`; an unknown or empty folder is NotFound.
    let refused = super::super::steam_uninstall_copy(&e.s, 588_430, "default".into(), true)
        .await
        .unwrap_err();
    assert_eq!(refused.kind, ErrorKindView::Conflict, "{refused:?}");
    assert_eq!(
        refused.message,
        "this copy of steam:588430 is the one that plays: uninstall the game instead"
    );
    assert!(
        refused
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("steam uninstall 588430")),
        "{refused:?}"
    );
    for (folder, kind) in [("lf-9", ErrorKindView::NotFound)] {
        let err = super::super::steam_uninstall_copy(&e.s, 588_430, folder.into(), true)
            .await
            .unwrap_err();
        assert_eq!(err.kind, kind, "{folder}: {err:?}");
        assert!(!err.message.contains(folder), "{}", err.message);
        assert!(
            err.detail.as_deref().is_some_and(|d| d.contains(folder)),
            "{err:?}"
        );
    }
    assert!(lf2.join("appmanifest_588430.acf").is_file());
    assert_eq!(
        std::fs::read(lf2.join("appmanifest_588430.acf")).unwrap(),
        acf2
    );
    assert_eq!(
        std::fs::read(lf2.join("common/FalloutShelter/Game.exe")).unwrap(),
        exe2,
        "kept byte for byte until the user deletes it"
    );

    // A game holding the title's files: the job is refused.
    let held = AppLock::try_acquire(&data, 588_430).unwrap();
    let job = super::super::steam_uninstall_copy(&e.s, 588_430, "lf-2".into(), true)
        .await
        .unwrap()
        .job;
    assert_eq!(
        e.s.jobs.wait(job).await.unwrap_err().kind,
        ErrorKindView::Busy
    );
    drop(held);
    assert!(lf2.join("common/FalloutShelter").is_dir());

    // The user deletes the extra copy.
    let job = super::super::steam_uninstall_copy(&e.s, 588_430, "lf-2".into(), true)
        .await
        .unwrap()
        .job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert_eq!(
        done.result,
        JobResult::SteamUninstall(crate::api::SteamUninstallResult {
            appid: 588_430,
            deleted_files: true,
            library: Some("default".into()),
        })
    );
    assert!(!lf2.join("appmanifest_588430.acf").exists());
    assert!(!lf2.join("common/FalloutShelter").exists());
    assert!(default.join("common/FalloutShelter/Game.exe").is_file());
    let rec = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    assert_eq!(rec.library.as_deref(), Some("default"), "the record stays");
    let st = status(&e.s).await.unwrap();
    let row = st.apps.iter().find(|a| a.appid == 588_430).unwrap();
    assert_eq!(row.state, AppInstallState::Installed);
    assert!(row.extra.is_empty());
    let err = super::super::steam_uninstall_copy(&e.s, 588_430, "lf-2".into(), true)
        .await
        .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKindView::NotFound,
        "no copy there now: {err:?}"
    );
    assert_eq!(
        err.message,
        "steam:588430 has no copy in this library folder"
    );
    assert_eq!(err.detail.as_deref(), Some("library folder lf-2"));
    // A folder that is not connected: refused before any job, with the notice, nothing written.
    std::fs::rename(&ext, &away).unwrap();
    std::fs::create_dir_all(&ext).unwrap();
    let notices = drive_notices(&e);
    let err = super::super::steam_uninstall_copy(&e.s, 588_430, "lf-2".into(), true)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKindView::Conflict, "{err:?}");
    assert_eq!(
        err.message,
        "This library folder's disk isn't connected. Connect it to delete the copy there."
    );
    assert!(
        err.detail.as_deref().is_some_and(|d| d.contains("lf-2")),
        "{err:?}"
    );
    assert_eq!(drive_notices(&e), notices + 1);
    assert_eq!(std::fs::read_dir(&ext).unwrap().count(), 0);
}

/// Decision 28: a plain uninstall of the copy that plays, with an extra copy in another connected
/// folder, removes only the playing copy; the install record then names the remaining copy, which
/// plays (installed, not orphaned without its record).
#[tokio::test(start_paused = true)]
async fn steam_a_plain_uninstall_with_an_extra_copy_left_repoints_the_record() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (ext, lf2) = installed_on_a_detached_folder(&e).await;
    let job = super::super::steam_install(&e.s, 588_430, InstallOptions::default())
        .await
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    std::fs::remove_dir(&ext).unwrap();
    std::fs::rename(ext.with_extension("away"), &ext).unwrap();
    let default = wtm_model::default_steamapps(&data);
    // The remaining copy's acf names its branch the way Valve's client writes it: the record
    // takes it, and its language, from that acf.
    let acf2 = lf2.join("appmanifest_588430.acf");
    let text = std::fs::read_to_string(&acf2).unwrap();
    let at = text.find("\"UserConfig\"").unwrap();
    let open = at + text[at..].find('{').unwrap() + 1;
    let text = format!(
        "{}\n\"BetaKey\" \"previous\"{}",
        &text[..open],
        &text[open..]
    );
    std::fs::write(&acf2, text).unwrap();
    assert_eq!(
        AppManifest::read_beta_key(&lf2, 588_430).as_deref(),
        Some("previous")
    );
    // The steamroom state of the copy that goes is removed with its files.
    let l = Layout::of(&e.s);
    let state = l.steamroom_state(&read_account(&l).unwrap().unwrap().steam_id);
    let gone = AppManifest::read_from(&default, 588_430).unwrap().unwrap();
    let depot_state: Vec<PathBuf> = gone
        .installed_depots
        .iter()
        .map(|d| state.join("depots").join(format!("{}.json", d.depot)))
        .collect();
    assert!(!depot_state.is_empty());
    for p in &depot_state {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"{}").unwrap();
    }
    let job = super::super::steam_uninstall(&e.s, 588_430, true)
        .await
        .unwrap()
        .job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert!(
        depot_state.iter().all(|p| !p.exists()),
        "the state goes with the files"
    );
    assert_eq!(
        done.result,
        JobResult::SteamUninstall(crate::api::SteamUninstallResult {
            appid: 588_430,
            deleted_files: true,
            library: Some("lf-2".into()),
        })
    );
    assert!(!default.join("appmanifest_588430.acf").exists());
    assert!(!default.join("common/FalloutShelter").exists());
    assert!(lf2.join("common/FalloutShelter/Game.exe").is_file());
    let rec = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    assert_eq!(rec.library.as_deref(), Some("lf-2"));
    assert_eq!(rec.branch.as_deref(), Some("previous"), "the acf's BetaKey");
    assert_eq!(rec.language, "german", "the acf's language");
    assert_eq!(rec.installdir, "FalloutShelter");
    let st = status(&e.s).await.unwrap();
    let row = st.apps.iter().find(|a| a.appid == 588_430).unwrap();
    assert_eq!(row.state, AppInstallState::Installed);
    assert!(row.extra.is_empty());
    let (f, _) = super::super::titles::find_installed(&data, 588_430).unwrap();
    assert_eq!(f.id, "lf-2");
    // The last copy: the record goes with it.
    let job = super::super::steam_uninstall(&e.s, 588_430, true)
        .await
        .unwrap()
        .job;
    let done = e.s.jobs.wait(job).await.unwrap();
    assert!(matches!(
        done.result,
        JobResult::SteamUninstall(crate::api::SteamUninstallResult { library: None, .. })
    ));
    assert!(InstallRecord::read(&data, 588_430).unwrap().is_none());
}

/// Decision 28: an install interrupted on `lf-2` whose disk is then detached: Resume installs
/// into the default folder, as Install does, instead of a refusal that would leave the app with
/// no working button. The partial files on `lf-2` stay.
#[tokio::test(start_paused = true)]
async fn steam_resume_of_an_install_interrupted_on_a_detached_folder_goes_to_the_default_folder() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (ext, _) = second_folder(&e);
    e.downloader.fail_next(cm_refusal());
    let o = InstallOptions {
        library: Some("lf-2".into()),
        ..InstallOptions::default()
    };
    let job = super::super::steam_install(&e.s, 588_430, o)
        .await
        .unwrap()
        .job;
    assert!(e.s.jobs.wait(job).await.is_err());
    std::fs::rename(&ext, ext.with_extension("away")).unwrap();
    std::fs::create_dir_all(&ext).unwrap();
    assert_eq!(resume_options(&data, 588_430).library, None);
    let job = super::super::steam_resume_install(&e.s, 588_430)
        .await
        .unwrap()
        .job;
    let JobResult::SteamInstall(r) = e.s.jobs.wait(job).await.unwrap().result else {
        panic!()
    };
    assert_eq!(r.library, "default");
    assert!(
        wtm_model::default_steamapps(&data)
            .join("appmanifest_588430.acf")
            .is_file()
    );
    assert_eq!(std::fs::read_dir(&ext).unwrap().count(), 0);
}

/// Decision 28: the second install into the default folder, made while `lf-2`'s disk was away,
/// is cut off before its acf; then the disk comes back. lf-2's complete copy plays meanwhile, and
/// Resume (and a plain `steam install`) go on in the default folder instead of being refused or
/// writing to the copy that came back, which stays byte for byte; then the copy installed last
/// plays and lf-2's is the extra copy.
#[tokio::test(start_paused = true)]
async fn steam_a_second_install_cut_off_while_the_disk_was_away_resumes_in_its_own_folder() {
    let e = env_files(vec![("Game.exe", 64)]);
    signin_wait(&e.s, Some(30)).await.unwrap();
    let data = e.s.root.data.clone();
    let (ext, lf2) = installed_on_a_detached_folder(&e).await;
    e.downloader.fail_next(cm_refusal());
    let job = super::super::steam_install(&e.s, 588_430, InstallOptions::default())
        .await
        .unwrap()
        .job;
    assert!(e.s.jobs.wait(job).await.is_err());
    let default = wtm_model::default_steamapps(&data);
    assert!(!default.join("appmanifest_588430.acf").exists());
    // Plugged back in.
    std::fs::remove_dir(&ext).unwrap();
    std::fs::rename(ext.with_extension("away"), &ext).unwrap();
    let acf2 = std::fs::read(lf2.join("appmanifest_588430.acf")).unwrap();
    let exe2 = std::fs::read(lf2.join("common/FalloutShelter/Game.exe")).unwrap();
    assert_eq!(
        super::super::titles::find_installed(&data, 588_430)
            .unwrap()
            .0
            .id,
        "lf-2",
        "the complete copy plays meanwhile"
    );
    assert_eq!(
        super::super::titles::interrupted_folder(&data, 588_430).map(|f| f.id),
        Some("default".into())
    );
    assert_eq!(
        resume_options(&data, 588_430).library.as_deref(),
        Some("default")
    );

    let before = e.downloader.installs().len();
    let job = super::super::steam_resume_install(&e.s, 588_430)
        .await
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();
    let reqs = e.downloader.installs();
    assert!(reqs.len() > before);
    assert!(
        reqs.iter()
            .skip(before)
            .all(|r| r.dest.as_path().starts_with(&default)),
        "only the default folder is written"
    );
    assert!(default.join("appmanifest_588430.acf").is_file());
    assert_eq!(
        std::fs::read(lf2.join("appmanifest_588430.acf")).unwrap(),
        acf2
    );
    assert_eq!(
        std::fs::read(lf2.join("common/FalloutShelter/Game.exe")).unwrap(),
        exe2,
        "the copy that came back is untouched"
    );
    let rec = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    assert_eq!(rec.library.as_deref(), Some("default"));
    assert!(rec.writing.is_none());
    assert_eq!(
        super::super::titles::interrupted_folder(&data, 588_430),
        None
    );
    let st = status(&e.s).await.unwrap();
    let row = st.apps.iter().find(|a| a.appid == 588_430).unwrap();
    assert_eq!(row.state, AppInstallState::Installed);
    assert_eq!(row.extra, ["lf-2"]);
    assert_eq!(
        super::super::titles::find_installed(&data, 588_430)
            .unwrap()
            .0
            .id,
        "default",
        "the copy installed last plays"
    );
}

/// The plan of an installed title starts with PICS's default entry's arguments (K1-1; review of
/// WP-4.6), and the "Copy Steam launch option" text leaves them out: Steam passes them itself.
#[tokio::test]
async fn steam_plans_carry_the_pics_entrys_arguments() {
    let mut e = env();
    let depots = Arc::new(Depots(
        [(
            588_430,
            vec![
                ("FalloutShelter.exe", pe(&["d3d11.dll"])),
                (
                    "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll",
                    b"MZ".to_vec(),
                ),
            ],
        )]
        .into_iter()
        .collect(),
    ));
    let mut seams = e.s.seams.clone();
    seams.downloaders = vec![depots];
    e.s.seams = seams;
    let data = e.s.root.data.clone();
    lock(&TEST_PICS).insert(data.clone(), Arc::new(LaunchPics));
    let cat = wtm_catalog::compiled().unwrap().catalog();
    let r = cat
        .artifact_ref(&wtm_model::ArtifactId::new("renderer/dxmt-0.80").unwrap())
        .unwrap();
    std::fs::create_dir_all(wtm_testkit::fixtures::artifact_root(&data, &r)).unwrap();
    signin_wait(&e.s, Some(30)).await.unwrap();
    let job = install(&e.s, 588_430, InstallOptions::default())
        .unwrap()
        .job;
    e.s.jobs.wait(job).await.unwrap();

    let plan = crate::services::library::launch_plan(
        &e.s,
        crate::api::PlanTarget::Game(GameId::steam(588_430)),
        None,
        Vec::new(),
        None,
        wtm_model::LaunchOptions::default(),
    )
    .await
    .unwrap();
    assert!(
        plan.program.exe.as_str().ends_with("FalloutShelter.exe"),
        "{}",
        plan.program.exe.as_str()
    );
    assert!(
        plan.program
            .args
            .starts_with(&["-screen-fullscreen".to_owned(), "0".to_owned()]),
        "{:?}",
        plan.program.args
    );
    let o = super::super::steam_launch_option(&e.s, GameId::steam(588_430))
        .await
        .unwrap();
    assert!(!o.other_program, "{o:?}");
    let extra: Vec<String> = plan.program.args[2..].to_vec();
    assert_eq!(
        o.text,
        (!extra.is_empty()).then(|| super::super::titles::join_args(&extra)),
        "only what jmac adds after Steam's entry"
    );
}

/// A connected second library folder `lf-2` (`<tmp>/Games`) and its `steamapps`.
fn second_folder(e: &Env) -> (PathBuf, PathBuf) {
    let ext = std::fs::canonicalize(e._tmp.path()).unwrap().join("Games");
    std::fs::create_dir_all(&ext).unwrap();
    let f = wtm_store::libraries::add(
        &wtm_store::Paths::custom(&e.s.root.data),
        &UnixPath::new(&ext).unwrap(),
    )
    .unwrap();
    assert_eq!(f.id, "lf-2");
    let steamapps = super::super::titles::steamapps(&f).unwrap();
    (ext, steamapps)
}

/// A space check that records where it was asked, and refuses every estimate when `full`.
#[derive(Default)]
struct SpaceSeen {
    full: bool,
    asked: Mutex<Vec<PathBuf>>,
}

impl SpaceSeen {
    fn paths(&self) -> Vec<PathBuf> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl wtm_model::SpaceCheck for SpaceSeen {
    async fn preflight_at(
        &self,
        path: &UnixPath,
        estimate: wtm_model::Bytes,
    ) -> Result<(), wtm_model::SpaceShortfall> {
        self.asked
            .lock()
            .unwrap()
            .push(path.as_path().to_path_buf());
        if self.full {
            return Err(wtm_model::SpaceShortfall {
                required: estimate,
                available: wtm_model::Bytes(0),
            });
        }
        Ok(())
    }
}

/// [`AnyPics`] with a default Windows launch entry that has arguments.
struct LaunchPics;

#[async_trait::async_trait]
impl PicsSource for LaunchPics {
    async fn app_info(
        &self,
        appid: u32,
        _account: Option<&SteamAccountRef>,
    ) -> Result<AppInfo, CoreError> {
        let text = format!(
            "\"appinfo\"\n{{\n\"appid\" \"{appid}\"\n\"common\"\n{{\n\"name\" \"Title {appid}\"\n\
             \"type\" \"Game\"\n\"oslist\" \"windows\"\n}}\n\"config\"\n{{\n\
             \"installdir\" \"Title{appid}\"\n\"launch\"\n{{\n\"0\"\n{{\n\
             \"executable\" \"FalloutShelter.exe\"\n\"arguments\" \"-screen-fullscreen 0\"\n\
             \"type\" \"default\"\n\"config\"\n{{\n\"oslist\" \"windows\"\n}}\n}}\n}}\n}}\n}}\n"
        );
        wtm_steam::pics::parse_pics_buffer(appid, text.as_bytes())
    }
}

#[tokio::test]
async fn steam_adopt_needs_a_sign_in_before_it_registers_anything() {
    let e = env();
    let ext = e._tmp.path().join("Old/SteamLibrary/steamapps");
    std::fs::create_dir_all(&ext).unwrap();
    let err =
        super::super::steam_adopt(&e.s, e._tmp.path().join("Old").to_str().unwrap().to_owned())
            .await
            .unwrap_err();
    assert_eq!(err.kind, ErrorKindView::NeedsUserAction);
    assert!(!e.s.root.data.join("steam/libraries.toml").exists());
}

/// The refresh caches PICS for every owned title, not only the installed ones (M4 task 10), and
/// asks again only for a missing, pre-M4 or week-old cache; installed titles are asked one by one
/// every time, as in M3 (review of WP-4.6), and never also in a batch.
#[test]
fn steam_pics_due_covers_owned_titles_and_skips_fresh_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let now = 1_800_000_000;
    let fresh = |appid: u32, schema: u32, at: u64| {
        let mut p = PicsSummary::of(
            &wtm_steam::pics::parse_pics_buffer(588_430, APPINFO_588430.as_bytes()).unwrap(),
            at,
        );
        p.appid = appid;
        p.schema = schema;
        p.write(data).unwrap();
    };
    fresh(1, PicsSummary::SCHEMA, now - 60);
    fresh(2, 1, now - 60);
    fresh(3, PicsSummary::SCHEMA, now - 8 * 24 * 3600);
    let v = |a: &[u32]| a.to_vec();
    assert_eq!(
        pics_due(data, &[1, 2, 3, 4], &[1], now),
        (v(&[1]), v(&[2, 3, 4]))
    );
    assert_eq!(
        pics_due(data, &[1, 2, 3, 4], &[], now),
        (v(&[]), v(&[2, 3, 4]))
    );
    assert_eq!(
        pics_due(data, &[4, 3], &[9, 3, 9], now),
        (v(&[3, 9]), v(&[4])),
        "an installed title that is not owned (yet) is asked too"
    );
}

/// All caches inside the TTL: no batch, and the refresh says so (row 70's S1); one stale: a batch.
/// The wiring of `note_no_batch_due` into `enrich` and the line's text are checked only by the
/// S1 rerun (core captures no logs).
#[test]
fn steam_pics_due_with_every_cache_fresh_asks_no_batch_and_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let now = 1_800_000_000;
    let write = |appid: u32, at: u64| {
        let mut p = PicsSummary::of(
            &wtm_steam::pics::parse_pics_buffer(588_430, APPINFO_588430.as_bytes()).unwrap(),
            at,
        );
        p.appid = appid;
        p.write(data).unwrap();
    };
    write(1, now - 60);
    write(2, now - PICS_TTL_S); // exactly at the TTL: still fresh (`>` in pics_due)
    write(3, now - 6 * 24 * 3600);
    let (one, batched) = pics_due(data, &[1, 2, 3], &[1], now);
    assert_eq!((one, batched.clone()), (vec![1], vec![]));
    assert!(note_no_batch_due(3, 1, &batched));
    write(3, now - PICS_TTL_S - 1);
    let (_, batched) = pics_due(data, &[1, 2, 3], &[1], now);
    assert_eq!(batched, vec![3]);
    assert!(!note_no_batch_due(3, 1, &batched));
    assert!(
        !PICS_NONE_DUE.contains("PICS batch"),
        "the old gate must not match it"
    );
}

/// The DepotDownloader fallback end to end on the testkit's fake binary (M4 task 7): install
/// (manifest-only pass with the QR first run, then the download with the remembered name), the
/// acf and the owner record, an update through the owner, the `--downloader steamroom` refusal,
/// verify, uninstall, and the sign-out that deletes `dd-home`.
#[tokio::test]
async fn steam_depotdownloader_fallback_end_to_end_on_the_fake_binary() {
    use wtm_testkit::fakes::depotdownloader::{FakeDdBuild, FakeDepotDownloader};
    let build = |gid: u64, exe: &[u8]| FakeDdBuild {
        depot: 588_431,
        gid,
        files: vec![
            ("FalloutShelter.exe".into(), exe.to_vec()),
            (
                "FalloutShelter_Data/Plugins/x86_64/steam_api64.dll".into(),
                b"steam api".to_vec(),
            ),
        ],
        depot_config: wtm_steam::download::write_depot_config(&[(588_431, gid)].into()),
    };
    let fake = FakeDepotDownloader::new(&build(7_604_377_918_839_582_995, b"MZ one")).unwrap();

    // A core whose DepotDownloader is the product's, on the fake binary (an injected seam: no
    // steamroom, no network).
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let account = test_account(0);
    let l = Layout {
        data: data.clone(),
        logs: tmp.path().join("logs"),
    };
    let mut cfg = DepotDownloaderConfig::new(
        fake.exe(),
        l.dd_home(&account.steam_id),
        tmp.path().join("logs/steam"),
    );
    cfg.pics = Some(Arc::new(FakePics));
    cfg.account = Some(account.clone());
    // Generous: under a loaded machine the fake's shell script once took over 20 s for its
    // manifest-only pass, and a deadline there only skips the scan (nothing here tests it).
    cfg.deadline = Duration::from_secs(120);
    let qr = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = qr.clone();
    cfg.on_qr = Some(Arc::new(move |line: &str| {
        sink.lock().unwrap().push(line.to_owned())
    }));
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(data.clone()),
        seams: Seams::new()
            .with_steam_auth(Arc::new(FakeSteamAuth::approving(account.clone())))
            .with_secrets(Arc::new(FakeSecretStore::new()))
            .with_library(Arc::new(FakeLibraryProvider::new()))
            .with_downloader(Arc::new(DepotDownloader::new(cfg))),
    };
    with_pics(&s.root.data);
    signin_wait(&s, Some(30)).await.unwrap();
    let dd = InstallOptions {
        downloader: Some(DownloaderKind::DepotDownloader),
        ..InstallOptions::default()
    };

    // Install.
    let job = super::super::steam_install(&s, 588_430, dd.clone())
        .await
        .unwrap()
        .job;
    let done = s.jobs.wait(job).await.unwrap();
    let JobResult::SteamInstall(r) = done.result else {
        panic!("{:?}", done.result)
    };
    assert_eq!(r.downloader, DownloaderKind::DepotDownloader);
    assert_eq!(r.library, "default");
    let steamapps = l.steamapps();
    let m = AppManifest::read_from(&steamapps, 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(m.installed_depots[0].manifest, "7604377918839582995");
    assert_eq!(m.buildid, 20_123_456, "PICS's public build");
    assert!(
        steamapps
            .join("common/FalloutShelter/FalloutShelter.exe")
            .is_file()
    );
    assert!(
        !steamapps
            .join("common/FalloutShelter/.DepotDownloader")
            .exists(),
        "DepotDownloader's state is cleaned up"
    );
    let rec = InstallRecord::read(&data, 588_430).unwrap().unwrap();
    assert_eq!(
        rec.downloader,
        DownloaderKind::DepotDownloader,
        "update ownership"
    );
    assert_eq!(rec.library.as_deref(), Some("default"));
    assert_eq!(
        rec.scan.as_ref().map(|s| s.drm.as_str()),
        Some("steamworks")
    );
    let runs = fake.runs();
    assert!(
        runs[0].contains("-manifest-only") && runs[0].contains("-qr"),
        "{runs:?}"
    );
    assert!(
        runs[1].contains("-username fakeuser") && !runs[1].contains("-qr"),
        "{runs:?}"
    );
    assert!(
        runs.iter().all(|r| r.contains("-depot 588431")),
        "PICS's depot choice: {runs:?}"
    );
    assert!(qr.lock().unwrap().iter().any(|l| l.contains("QR code")));
    assert!(l.dd_home(&account.steam_id).join("username").is_file());

    // `--downloader steamroom` on a DepotDownloader title is refused before anything starts.
    let sr = InstallOptions {
        downloader: Some(DownloaderKind::Steamroom),
        ..InstallOptions::default()
    };
    let e = super::super::steam_install(&s, 588_430, sr)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKindView::Conflict);
    assert!(e.message.contains("depotdownloader"), "{}", e.message);

    // An update: a new manifest through the owner, with no downloader named.
    fake.set_build(&build(8_000_000_000_000_000_001, b"MZ two"))
        .unwrap();
    let job = super::super::steam_install(&s, 588_430, InstallOptions::default())
        .await
        .unwrap()
        .job;
    let done = s.jobs.wait(job).await.unwrap();
    assert!(
        matches!(done.result, JobResult::SteamInstall(_)),
        "{:?}",
        done.result
    );
    let m = AppManifest::read_from(&steamapps, 588_430)
        .unwrap()
        .unwrap();
    assert_eq!(m.installed_depots[0].manifest, "8000000000000000001");
    assert_eq!(
        std::fs::read(steamapps.join("common/FalloutShelter/FalloutShelter.exe")).unwrap(),
        b"MZ two"
    );

    // Verify re-hashes the installed manifest.
    let v = Arc::new(FakeVerifier(Mutex::new(Vec::new())));
    lock(&super::super::manage::TEST_VERIFIER).insert(data.clone(), v.clone());
    let job = super::super::manage::verify(&s, 588_430).unwrap().job;
    s.jobs.wait(job).await.unwrap();
    assert_eq!(v.0.lock().unwrap()[0].1[0].manifest, "8000000000000000001");

    // Uninstall with its files, then the sign-out deletes `dd-home`.
    let job = super::super::manage::uninstall(&s, 588_430, true)
        .unwrap()
        .job;
    s.jobs.wait(job).await.unwrap();
    assert!(!steamapps.join("common/FalloutShelter").exists());
    assert!(InstallRecord::read(&data, 588_430).unwrap().is_none());
    signout(&s, false).await.unwrap();
    assert!(!l.dd_home(&account.steam_id).exists());
}
