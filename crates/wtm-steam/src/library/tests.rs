//! `library_` tests.

use super::*;
use crate::acf::{AcfInput, AppManifest};
use crate::auth::cm::{CmCredentials, CmLogin, KeychainLogin, login_error};
use crate::auth::fake_web::{FakeSteamWeb, eresult, html_401};
use crate::auth::{WebAuth, WebResponse};
use std::sync::Mutex;
use steamroom::cdn::CdnServer;
use steamroom::depot::DepotKey;
use steamroom::enums::EResultError;
use steamroom_client::login::LoginError;
use wtm_model::{AuthPoll, Bytes, DepotResult, InstalledDepot, SecretStore, SteamAuth, SteamId};
use wtm_testkit::contract::LibraryProviderHarness;
use wtm_testkit::contract::harnesses::test_account;
use wtm_testkit::fakes::FakeSecretStore;

/// The process of a QR sign-in: the refresh token and login name are in the Keychain and the
/// approval's access token is cached.
async fn signed_in(web: FakeSteamWeb) -> (Arc<FakeSteamWeb>, Arc<FakeSecretStore>, Arc<WebAuth>) {
    let web = Arc::new(web);
    let secrets = Arc::new(FakeSecretStore::new());
    let auth = Arc::new(WebAuth::new(web.clone(), secrets.clone(), None, "jmac"));
    let c = auth.begin_qr().await.unwrap();
    for _ in 0..web.approve_after {
        assert_eq!(auth.poll(&c).await.unwrap(), AuthPoll::Pending);
    }
    assert!(matches!(
        auth.poll(&c).await.unwrap(),
        AuthPoll::Approved { .. }
    ));
    (web, secrets, auth)
}

/// The same sign-in in a later process: the Keychain is there, the access token is not.
fn new_process(web: &Arc<FakeSteamWeb>, secrets: &Arc<FakeSecretStore>) -> Arc<WebAuth> {
    Arc::new(WebAuth::new(web.clone(), secrets.clone(), None, "jmac"))
}

fn fake_steam() -> FakeSteamWeb {
    FakeSteamWeb::new(test_account(0).steam_id.as_str())
}

#[tokio::test]
async fn library_web_lists_owned_games_with_free_games_included() {
    let (web, _, auth) = signed_in(fake_steam()).await;
    let lib = WebLibrary::new(web.clone(), auth);
    let apps = lib.owned(&test_account(0)).await.unwrap();
    assert_eq!(
        apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
        vec![588_430, 1_325_200]
    );
    assert_eq!(apps[0].playtime_minutes, 12);
    assert_eq!(apps[0].last_played, Some(1_790_000_000));
    assert_eq!(apps[1].last_played, None, "rtime 0 means never");
    let req = web.requests().pop().unwrap();
    assert_eq!(req.method, crate::auth::Method::Get);
    assert_eq!(req.get_field("include_appinfo"), Some("1"));
    assert_eq!(req.get_field("include_played_free_games"), Some("1"));
    // The CM's flags too (`auth::cm::owned_request`), so the first list after a sign-in (this
    // one) and every later one (the CM's) list the same games.
    assert_eq!(req.get_field("include_free_sub"), Some("1"));
    assert_eq!(req.get_field("skip_unvetted_apps"), Some("0"));
}

/// A live token drew eresult 63 and a dead one eresult 15 [M M2 sitting 2026-11-04]: neither, nor
/// an HTML 401, says anything about the sign-in.
#[tokio::test]
async fn library_web_refusals_never_ask_for_a_rescan() {
    let (web, _, auth) = signed_in(fake_steam()).await;
    let lib = WebLibrary::new(web.clone(), auth);
    for answer in [eresult(63), eresult(15), html_401()] {
        web.push(answer);
        let e = lib.owned(&test_account(0)).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported, "{e:?}");
        assert_ne!(e.message, web::RESCAN);
    }
}

#[test]
fn library_parse_owned_games_handles_strings_duplicates_and_empty_answers() {
    let r = serde_json::json!({
        "game_count": 3,
        "games": [
            {"appid": "10", "name": "CS", "playtime_forever": "5"},
            {"appid": 10, "name": "CS again"},
            {"appid": 20},
            {"name": "no id"},
            "junk"
        ]
    });
    let apps = parse_owned_games(r.as_object().unwrap()).unwrap().unwrap();
    assert_eq!(apps.len(), 2);
    assert_eq!(apps[0].name, "CS");
    assert_eq!(apps[0].playtime_minutes, 5);
    assert_eq!(apps[1].name, "App 20");
    // `game_count: 0` is an empty library; no fields at all is "no answer".
    let zero = serde_json::json!({"game_count": 0});
    assert_eq!(
        parse_owned_games(zero.as_object().unwrap()).unwrap(),
        Some(vec![])
    );
    assert_eq!(parse_owned_games(&serde_json::Map::new()).unwrap(), None);
    let bad = serde_json::json!({"games": 5});
    assert!(parse_owned_games(bad.as_object().unwrap()).is_err());
}

#[tokio::test]
async fn library_web_no_list_is_unsupported_so_the_chain_moves_on() {
    let mut w = fake_steam();
    w.games = serde_json::json!({});
    let (web, _, auth) = signed_in(w).await;
    let lib = WebLibrary::new(web, auth);
    assert_eq!(
        lib.owned(&test_account(0)).await.unwrap_err().kind,
        ErrorKind::Unsupported
    );
}

/// A fake CM session: owned games once its logon (from the Keychain) succeeds, unless `refusal`
/// says otherwise.
struct FakeCm {
    calls: Mutex<u32>,
    apps: Vec<OwnedApp>,
    login: KeychainLogin,
    refusal: Option<CoreError>,
}

#[async_trait]
impl CmApi for FakeCm {
    async fn app_info(&self, _appid: u32) -> Result<Vec<u8>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn depot_key(&self, _appid: u32, _depot: u32) -> Result<Option<DepotKey>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn manifest_request_code(
        &self,
        _appid: u32,
        _depot: u32,
        _gid: u64,
        _branch: &str,
    ) -> Result<u64, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn cdn_servers(&self) -> Result<Vec<CdnServer>, CoreError> {
        Err(CoreError::internal("not in this fake"))
    }
    async fn owned_games(&self, _steam_id: &SteamId) -> Result<Vec<OwnedApp>, CoreError> {
        let CmLogin::Token {
            account_name,
            refresh_token,
        } = self.login.login().await?
        else {
            panic!("a token logon")
        };
        assert!(!refresh_token.expose().is_empty() && !account_name.expose().is_empty());
        *self.calls.lock().unwrap() += 1;
        match &self.refusal {
            Some(e) => Err(e.clone()),
            None => Ok(self.apps.clone()),
        }
    }
}

fn app(appid: u32, name: &str) -> OwnedApp {
    OwnedApp {
        appid,
        name: name.into(),
        playtime_minutes: 0,
        last_played: None,
    }
}

fn fake_cm(auth: &WebAuth, refusal: Option<CoreError>) -> Arc<FakeCm> {
    Arc::new(FakeCm {
        calls: Mutex::new(0),
        apps: vec![app(30, "B"), app(30, "B dup"), app(20, "A")],
        login: auth.cm_login(&test_account(0)),
        refusal,
    })
}

/// The product's order (`wintomac-core`'s `product()`): Web API, then CM. `offline` is `None` there.
fn chain(
    web: &Arc<FakeSteamWeb>,
    auth: &Arc<WebAuth>,
    cm: &Arc<FakeCm>,
    offline: Option<InstalledOnly>,
) -> LibraryChain {
    let cm = cm.clone();
    LibraryChain::new(
        vec![
            Arc::new(WebLibrary::new(web.clone(), auth.clone())),
            Arc::new(CmLibrary::new(Arc::new(move |_: &SteamAccountRef| {
                Ok(cm.clone() as Arc<dyn CmApi>)
            }))),
        ],
        offline,
    )
}

fn html_503() -> WebResponse {
    WebResponse {
        status: 503,
        content_type: Some("text/html".into()),
        eresult: None,
        body: b"<html>down</html>".to_vec(),
    }
}

/// A `steamapps` directory with one installed game.
fn one_installed(tmp: &tempfile::TempDir) -> PathBuf {
    let steamapps = tmp.path().join("steamapps");
    let r = DepotResult {
        appid: 356_670,
        buildid: Some(1),
        installed_depots: vec![InstalledDepot {
            depot: 356_671,
            manifest: "1".into(),
            size: Bytes(1),
        }],
        bytes_downloaded: Bytes(1),
        files: None,
    };
    AppManifest::from_install(
        &r,
        &AcfInput {
            name: "Spooky's Jump Scare Mansion",
            installdir: "Spooky",
            buildid: 1,
            owner: None,
            language: "english",
            now_unix: 1,
        },
    )
    .unwrap()
    .write_to(&steamapps)
    .unwrap();
    steamapps
}

#[tokio::test]
async fn library_chain_falls_back_from_web_to_cm() {
    let (web, secrets, auth) = signed_in(fake_steam()).await;
    let cm = fake_cm(&auth, None);
    let chain = chain(&web, &auth, &cm, None);
    // The Web API is down: the CM answers.
    web.push(html_503());
    let apps = chain.owned(&test_account(0)).await.unwrap();
    assert_eq!(
        apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
        vec![20, 30]
    );
    assert_eq!(*cm.calls.lock().unwrap(), 1);

    // Without a login name the CM logon cannot be made: a re-scan, never the partial list.
    secrets
        .delete(&crate::auth::login_name_key(
            &test_account(0).steam_id,
            None,
        ))
        .unwrap();
    web.push(html_503());
    assert_eq!(
        chain.owned(&test_account(0)).await.unwrap_err().kind,
        ErrorKind::NeedsUserAction
    );
}

/// [M M2 sitting 2026-11-04]: one HTTP `GenerateAccessTokenForApp` on a SteamClient-platform token
/// kills the sign-in for good. This must hold in the process of the QR approval and in any later
/// one, on every path that wants an access token.
#[tokio::test]
async fn library_chain_never_sends_generate_access_token() {
    fn assert_no_token_call(web: &FakeSteamWeb) {
        let paths: Vec<String> = web.requests().into_iter().map(|r| r.path).collect();
        assert!(
            !paths
                .iter()
                .any(|p| p.contains("GenerateAccessTokenForApp")),
            "{paths:?}"
        );
    }
    let account = test_account(0);

    // The process of the approval: the Web provider answers on the cached token.
    let (web, secrets, auth) = signed_in(fake_steam()).await;
    auth.access_token(&account).await.unwrap();
    assert_eq!(auth.persona(&account).await.as_deref(), Some("Fake Player"));
    let cm = fake_cm(&auth, None);
    assert_eq!(
        chain(&web, &auth, &cm, None)
            .owned(&account)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(*cm.calls.lock().unwrap(), 0, "the Web API answered");
    assert_no_token_call(&web);

    // A later process: straight through to the CM, with no HTTP request of any kind.
    let later = new_process(&web, &secrets);
    let sent = web.requests().len();
    let e = later.access_token(&account).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert!(!e.message.contains("scan"), "{}", e.message);
    assert_eq!(later.persona(&account).await, None);
    let cm = fake_cm(&later, None);
    assert_eq!(
        chain(&web, &later, &cm, None)
            .owned(&account)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(*cm.calls.lock().unwrap(), 1);
    assert_no_token_call(&web);
    assert_eq!(web.requests().len(), sent, "a later process sends nothing");
}

/// A CM that cannot answer shows as itself, not as the Web provider's routine "no access token".
#[tokio::test]
async fn library_chain_reports_the_cm_failure_of_a_later_process() {
    let (web, secrets, _) = signed_in(fake_steam()).await;
    let later = new_process(&web, &secrets);
    let down = CoreError::network("no Steam server is reachable");
    let cm = fake_cm(&later, Some(down.clone()));
    let e = chain(&web, &later, &cm, None)
        .owned(&test_account(0))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Network);
    assert_eq!(e.message, down.message);
}

/// A web refusal with the CM down is no reason to ask for a scan: the installed list answers.
#[tokio::test]
async fn library_chain_web_refusal_never_blocks_the_offline_list() {
    let tmp = tempfile::tempdir().unwrap();
    let steamapps = one_installed(&tmp);
    let (web, _, auth) = signed_in(fake_steam()).await;
    let down = CoreError::network("no Steam server is reachable");
    let cm = fake_cm(&auth, Some(down));
    let chain = chain(&web, &auth, &cm, Some(InstalledOnly::new(vec![steamapps])));
    for answer in [eresult(63), eresult(15), html_401()] {
        web.push(answer);
        assert_eq!(
            chain.owned(&test_account(0)).await.unwrap(),
            vec![app(356_670, "Spooky's Jump Scare Mansion")]
        );
    }
}

/// A real CM refusal is the user's to fix, with no access token around and an installed list that
/// must not paper over it.
#[tokio::test]
async fn library_chain_cm_access_denied_needs_a_rescan() {
    let tmp = tempfile::tempdir().unwrap();
    let steamapps = one_installed(&tmp);
    let (web, secrets, _) = signed_in(fake_steam()).await;
    let later = new_process(&web, &secrets);
    let refused = login_error(LoginError::LogonFailed(EResultError::AccessDenied));
    let cm = fake_cm(&later, Some(refused));
    let e = chain(&web, &later, &cm, Some(InstalledOnly::new(vec![steamapps])))
        .owned(&test_account(0))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    assert_eq!(e.message, web::RESCAN);
}

#[tokio::test]
async fn library_chain_offline_list_only_when_nobody_needs_a_sign_in() {
    let tmp = tempfile::tempdir().unwrap();
    let steamapps = one_installed(&tmp);

    // Network down everywhere → the installed list.
    let (web, _, auth) = signed_in(fake_steam()).await;
    web.push(eresult(20));
    let chain_web = LibraryChain::new(
        vec![Arc::new(WebLibrary::new(web.clone(), auth.clone()))],
        Some(InstalledOnly::new(vec![steamapps.clone()])),
    );
    // eresult 20 on GetOwnedGames is transient.
    let apps = chain_web.owned(&test_account(0)).await.unwrap();
    assert_eq!(apps, vec![app(356_670, "Spooky's Jump Scare Mansion")]);

    // Not signed in → the CM logon's NeedsUserAction, never the partial list.
    let (web, secrets, auth) = signed_in(fake_steam()).await;
    let cm = fake_cm(&auth, None);
    secrets
        .delete(&auth.key(&test_account(0).steam_id))
        .unwrap();
    let later = new_process(&web, &secrets);
    let e = chain(&web, &later, &cm, Some(InstalledOnly::new(vec![steamapps])))
        .owned(&test_account(0))
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
}

/// The chain in the product's order: a stranger's "no sign-in" is the CM logon's to say, so the
/// contract runs on the chain rather than on the Web provider alone.
struct WebLibraryHarness {
    lib: Arc<LibraryChain>,
}

impl LibraryProviderHarness for WebLibraryHarness {
    fn provider(&self) -> Arc<dyn LibraryProvider> {
        self.lib.clone()
    }
    fn account(&self) -> SteamAccountRef {
        test_account(0)
    }
    fn stranger(&self) -> SteamAccountRef {
        test_account(1)
    }
}

async fn web_library_harness() -> WebLibraryHarness {
    let (web, _, auth) = signed_in(fake_steam()).await;
    let for_cm = auth.clone();
    let cm_for: CmFor = Arc::new(move |a: &SteamAccountRef| {
        Ok(Arc::new(FakeCm {
            calls: Mutex::new(0),
            apps: vec![app(20, "A")],
            login: for_cm.cm_login(a),
            refusal: None,
        }) as Arc<dyn CmApi>)
    });
    WebLibraryHarness {
        lib: Arc::new(LibraryChain::new(
            vec![
                Arc::new(WebLibrary::new(web, auth)),
                Arc::new(CmLibrary::new(cm_for)),
            ],
            None,
        )),
    }
}

wtm_testkit::contract_suite!(
    library_provider,
    library_contract_web,
    web_library_harness().await
);
