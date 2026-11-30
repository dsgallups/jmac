//! `auth_` and `secret_` tests: the QR flow over a simulated Steam, the reqwest transport over
//! `httpmock`, the JWT and QR helpers, and both `SecretStore` backends' contracts (the
//! `wtm-keyhelper` protocol over a fake helper; the real Keychain is never touched here).

use super::fake_web::{FakeSteamWeb, eresult as er, html_401, jwt};
use super::*;
use std::path::PathBuf;
use std::sync::Arc;
use wtm_model::{ErrorKind, SteamAuth};
use wtm_testkit::contract::{SecretStoreHarness, SteamAuthHarness};
use wtm_testkit::fakes::FakeSecretStore;

const ID: &str = "76561197960287930";

fn account() -> SteamAccountRef {
    SteamAccountRef {
        steam_id: SteamId::new(ID).unwrap(),
    }
}

fn setup(web: FakeSteamWeb) -> (Arc<FakeSteamWeb>, Arc<FakeSecretStore>, WebAuth) {
    let web = Arc::new(web);
    let secrets = Arc::new(FakeSecretStore::new());
    let auth = WebAuth::new(
        web.clone(),
        secrets.clone(),
        Some("1a2b3c4d".into()),
        device_name(Some("Test Mac")),
    );
    (web, secrets, auth)
}

/// The phone approves a new QR session.
async fn approve(auth: &WebAuth) {
    let c = auth.begin_qr().await.unwrap();
    for _ in 0..3 {
        auth.poll(&c).await.unwrap();
    }
    assert!(auth.has_token(&account()).await.unwrap(), "approved");
}

#[tokio::test]
async fn auth_begin_sends_the_steam_client_platform_and_parses_the_challenge() {
    let (web, _, auth) = setup(FakeSteamWeb::new(ID));
    let c = auth.begin_qr().await.unwrap();
    assert!(c.challenge_url.starts_with("https://s.team/q/1/"));
    assert_eq!(c.interval, Millis(5_000));
    assert_eq!(format!("{:?}", c.request_id), wtm_model::REDACTED);
    let req = &web.requests()[0];
    assert_eq!(req.method, Method::Post);
    assert_eq!(req.path, BEGIN_QR);
    assert_eq!(req.get_field("platform_type"), Some("1"));
    assert_eq!(
        req.get_field("device_friendly_name"),
        Some("jmac on Test Mac")
    );
}

#[tokio::test]
async fn auth_qr_probe_reports_the_host_and_never_polls() {
    let (web, secrets, auth) = setup(FakeSteamWeb::new(ID));
    let p = auth.probe().await.unwrap();
    assert_eq!(p.challenge_url_host, "s.team");
    assert_eq!(p.confirmations, vec![4, 3]);
    let reqs = web.requests();
    assert_eq!(reqs.len(), 1, "a probe is one BeginAuthSessionViaQR");
    assert_eq!(reqs[0].path, BEGIN_QR);
    assert!(secrets.is_empty());
}

/// The QR rotates: the poll answers `new_challenge_url` and `new_client_id`, and later polls
/// use the new client id; then approval stores the refresh token under the scoped key.
#[tokio::test]
async fn auth_qr_rotation_follows_the_new_client_id_until_approval() {
    let mut w = FakeSteamWeb::new(ID);
    w.rotate_at = Some(2);
    w.approve_after = 3;
    let (web, secrets, auth) = setup(w);
    let c = auth.begin_qr().await.unwrap();
    assert_eq!(auth.poll(&c).await.unwrap(), AuthPoll::Pending);
    match auth.poll(&c).await.unwrap() {
        AuthPoll::NewChallenge { challenge_url } => {
            assert_eq!(challenge_url, "https://s.team/q/1/rotated-2");
        }
        other => panic!("expected a rotation, got {other:?}"),
    }
    assert_eq!(auth.poll(&c).await.unwrap(), AuthPoll::Pending);
    let polled: Vec<String> = web
        .requests()
        .iter()
        .filter(|r| r.path == POLL)
        .map(|r| r.get_field("client_id").unwrap_or_default().to_owned())
        .collect();
    assert_eq!(polled[0], c.client_id);
    assert_eq!(
        polled[2],
        format!("{}9", c.client_id),
        "the new client id is used"
    );
    match auth.poll(&c).await.unwrap() {
        AuthPoll::Approved {
            account: a,
            refresh_token,
        } => {
            assert_eq!(a, account());
            let key = SecretKey::steam_token(&a.steam_id, Some("1a2b3c4d"));
            assert_eq!(
                secrets.get(&key).unwrap().map(|s| s.into_inner()),
                Some(refresh_token.expose().clone())
            );
            assert_eq!(
                key.service,
                "io.github.dsgallups.wintomac.steam.dev-1a2b3c4d"
            );
        }
        other => panic!("expected approval, got {other:?}"),
    }
    // The session is over: polling again is refused locally.
    assert!(matches!(
        auth.poll(&c).await.unwrap(),
        AuthPoll::Failed { .. }
    ));
    // The access token from the approval is cached: no request at all.
    let n = web.requests().len();
    auth.access_token(&account()).await.unwrap();
    assert_eq!(web.requests().len(), n);
}

#[tokio::test]
async fn auth_declined_or_expired_is_failed_and_ends_the_session() {
    let (web, secrets, auth) = setup(FakeSteamWeb::new(ID));
    let c = auth.begin_qr().await.unwrap();
    web.push(er(9));
    match auth.poll(&c).await.unwrap() {
        AuthPoll::Failed { reason } => {
            assert!(reason.contains("expired or was declined"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    match auth.poll(&c).await.unwrap() {
        AuthPoll::Failed { reason } => assert!(reason.contains("not started here")),
        other => panic!("{other:?}"),
    }
    assert!(secrets.is_empty());
}

#[tokio::test]
async fn auth_transient_errors_are_retryable_network_errors() {
    let (web, _, auth) = setup(FakeSteamWeb::new(ID));
    let c = auth.begin_qr().await.unwrap();
    web.push(er(2));
    let e = auth.poll(&c).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Network);
    assert!(e.kind.is_transient());
    web.push(WebResponse {
        status: 503,
        content_type: Some("text/html".into()),
        eresult: None,
        body: b"<html>busy</html>".to_vec(),
    });
    assert_eq!(auth.poll(&c).await.unwrap_err().kind, ErrorKind::Network);
    // The session survives a transient error.
    assert_eq!(auth.poll(&c).await.unwrap(), AuthPoll::Pending);
}

/// The approval's access token is the only one there is. The same sign-in in a new process has
/// none, sends nothing, and is told nothing about its sign-in, because that is fine.
#[tokio::test]
async fn auth_access_token_comes_only_from_the_approval() {
    let (web, secrets, auth) = setup(FakeSteamWeb::new(ID));
    approve(&auth).await;
    let t = auth.access_token(&account()).await.unwrap();
    assert_eq!(format!("{t:?}"), wtm_model::REDACTED);
    let n = web.requests().len();
    assert_eq!(auth.access_token(&account()).await.unwrap(), t);
    let new_process = WebAuth::new(
        web.clone(),
        secrets.clone(),
        Some("1a2b3c4d".into()),
        "jmac",
    );
    assert!(new_process.has_token(&account()).await.unwrap());
    let e = new_process.access_token(&account()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert!(!e.message.contains("scan"), "{}", e.message);
    // The MILESTONES preamble's and the sitting runbook's token-fix gate greps the CLI for this.
    assert!(
        e.message
            .contains("has no Steam access token in this process"),
        "{}",
        e.message
    );
    assert_eq!(web.requests().len(), n, "no request of any kind");
}

#[tokio::test]
async fn auth_approval_without_an_access_token_caches_none() {
    let mut w = FakeSteamWeb::new(ID);
    w.access_in_poll = false;
    let (web, _, auth) = setup(w);
    approve(&auth).await;
    let n = web.requests().len();
    let e = auth.access_token(&account()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert_eq!(web.requests().len(), n);
}

/// A token near its `exp` is not handed out, and nothing renews it.
#[tokio::test]
async fn auth_access_token_near_its_exp_is_not_renewed() {
    let (web, _, auth) = setup(FakeSteamWeb::new(ID));
    let c = auth.begin_qr().await.unwrap();
    web.push(WebResponse::json(serde_json::json!({"response": {
        "refresh_token": jwt(serde_json::json!({"sub": ID, "aud": ["client"]})),
        "access_token": jwt(serde_json::json!({"sub": ID, "exp": now_unix() + 60})),
    }})));
    assert!(matches!(
        auth.poll(&c).await.unwrap(),
        AuthPoll::Approved { .. }
    ));
    let n = web.requests().len();
    let e = auth.access_token(&account()).await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert_eq!(web.requests().len(), n);
}

/// GetOwnedGames without a valid token answers an HTML page with 401 [M S03 Q3]. Only the CM's
/// refusal asks for a re-scan.
#[test]
fn auth_html_401_is_no_verdict_on_the_sign_in_and_keeps_the_body_out_of_the_error() {
    let e = web::classify(&html_401(), "GetOwnedGames").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    assert_ne!(e.message, web::RESCAN);
    let shown = format!("{e:?} {}", e.detail.as_deref().unwrap_or(""));
    assert!(
        shown.contains("HTTP 401") && shown.contains("text/html"),
        "{shown}"
    );
    assert!(!shown.contains("key="), "{shown}");
    // 403 too; 429 and 5xx are transient; another 4xx is a network error naming the call.
    let mut r = html_401();
    r.status = 403;
    assert_eq!(
        web::classify(&r, "x").unwrap_err().kind,
        ErrorKind::Unsupported
    );
    r.status = 429;
    assert!(web::classify(&r, "x").unwrap_err().kind.is_transient());
    r.status = 502;
    assert!(web::classify(&r, "x").unwrap_err().kind.is_transient());
    r.status = 404;
    assert_eq!(web::classify(&r, "x").unwrap_err().kind, ErrorKind::Network);
    // A 200 web page is not JSON.
    r.status = 200;
    assert_eq!(
        web::classify(&r, "x").unwrap_err().kind,
        ErrorKind::Internal
    );
}

#[test]
fn auth_json_errors_and_eresults_are_classified() {
    let ok = WebResponse::json(serde_json::json!({"response": {"a": 1}}));
    assert!(matches!(web::classify(&ok, "x").unwrap(), Answer::Ok(m) if m.contains_key("a")));
    assert!(matches!(
        web::classify(&er(27), "x").unwrap(),
        Answer::EResult(27)
    ));
    let mut no_resp = WebResponse::json(serde_json::json!({"error": "x"}));
    assert_eq!(
        web::classify(&no_resp, "x").unwrap_err().kind,
        ErrorKind::Internal
    );
    no_resp.body = b"{not json".to_vec();
    assert_eq!(
        web::classify(&no_resp, "x").unwrap_err().kind,
        ErrorKind::Internal
    );
    // A missing x-eresult header is fine (GetOwnedGames does not always send it).
    let mut no_header = ok.clone();
    no_header.eresult = None;
    assert!(matches!(
        web::classify(&no_header, "x").unwrap(),
        Answer::Ok(_)
    ));
}

#[test]
fn auth_requests_and_responses_never_print_secrets() {
    let req = WebRequest::post(POLL)
        .field("client_id", "123")
        .field("request_id", Secret::new("SECRETREQ".into()))
        .field("refresh_token", Secret::new("eyJ.SECRET".into()));
    let shown = format!("{req:?}");
    assert!(!shown.contains("SECRET"), "{shown}");
    assert!(shown.contains("123"));
    // The encoded form carries the values (it is what goes on the wire).
    assert!(req.encoded().contains("refresh_token=eyJ.SECRET"));
    let resp = WebResponse::json(serde_json::json!({"response": {"refresh_token": "eyJ.SECRET"}}));
    assert!(!format!("{resp:?}").contains("SECRET"));
}

#[test]
fn auth_form_encoding_escapes_reserved_characters() {
    let r = WebRequest::post("x")
        .field("device_friendly_name", "jmac on Ann's Mac & co")
        .field("request_id", "ab+/c=");
    assert_eq!(
        r.encoded(),
        "device_friendly_name=jmac%20on%20Ann%27s%20Mac%20%26%20co&request_id=ab%2B%2Fc%3D"
    );
}

#[test]
fn auth_jwt_claims_read_sub_aud_and_exp() {
    let t = jwt(serde_json::json!({"sub": ID, "aud": ["client", "web"], "exp": 1_800_000_000u64}));
    let c = jwt::claims(&t).unwrap();
    assert_eq!(c.sub.as_deref(), Some(ID));
    assert_eq!(c.aud, vec!["client", "web"]);
    assert_eq!(c.exp, Some(1_800_000_000));
    let one = jwt(serde_json::json!({"sub": ID, "aud": "web"}));
    assert_eq!(jwt::claims(&one).unwrap().aud, vec!["web"]);
    for bad in ["", "a.b", "a.b.c.d", "a.!!!.c", "a.e30.c.d"] {
        assert!(jwt::claims(bad).is_none(), "{bad}");
    }
    assert_eq!(jwt::claims("a.e30.c"), Some(jwt::Claims::default()));
}

#[test]
fn auth_qr_svg_draws_the_code_and_round_trips_to_modules() {
    let url = "https://s.team/q/1/1234567890123456789";
    let svg = qr::svg(url).unwrap();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 "));
    assert!(svg.contains("data-wintomac-qr=\"1\""));
    let grid = qr::modules(&svg).unwrap();
    let code =
        qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M).unwrap();
    let w = code.width();
    assert_eq!(grid.len(), w + 2 * qr::QUIET);
    for (i, c) in code.to_colors().iter().enumerate() {
        let (x, y) = (i % w + qr::QUIET, i / w + qr::QUIET);
        assert_eq!(grid[y][x], *c == qrcode::Color::Dark, "module {x},{y}");
    }
    // The quiet zone is light.
    assert!(grid[0].iter().all(|d| !d) && grid.iter().all(|row| !row[0]));
    assert!(qr::modules("<svg/>").is_none());
}

#[test]
fn auth_helpers_name_hosts_devices_accounts_and_scopes() {
    assert_eq!(url_host("https://s.team/q/1/abc"), Some("s.team"));
    assert_eq!(url_host("https://user@s.team:443/x"), Some("s.team"));
    assert_eq!(url_host("http://s.team/x"), None);
    assert_eq!(device_name(Some("  ")), "jmac");
    assert_eq!(device_name(None), "jmac");
    assert_eq!(device_name(Some("Studio")), "jmac on Studio");
    let a = acct8(&SteamId::new(ID).unwrap());
    assert_eq!(a.len(), 8);
    assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(
        !a.contains("7656"),
        "the short id does not show the SteamID"
    );
    let p = std::path::Path::new("/Users/u/Library/Application Support/wintomac-dev/home");
    assert_eq!(keychain_scope(true, p), None);
    let s1 = keychain_scope(false, p).unwrap();
    let s2 = keychain_scope(false, std::path::Path::new("/tmp/it/run1")).unwrap();
    assert_eq!(s1.len(), 8);
    assert_ne!(s1, s2, "each data root has its own Keychain service");
    assert_eq!(keychain_scope(false, p).unwrap(), s1, "stable");
}

#[tokio::test]
async fn auth_persona_is_best_effort() {
    let (web, secrets, auth) = setup(FakeSteamWeb::new(ID));
    assert_eq!(
        auth.persona(&account()).await,
        None,
        "no sign-in, no persona"
    );
    secrets
        .put(
            &auth.key(&account().steam_id),
            &Secret::new(web.known_refresh()),
        )
        .unwrap();
    assert_eq!(
        auth.persona(&account()).await,
        None,
        "a stored sign-in without a cached token"
    );
    assert!(web.requests().is_empty(), "and nothing was sent");
    approve(&auth).await;
    assert_eq!(
        auth.persona(&account()).await.as_deref(),
        Some("Fake Player")
    );
}

#[tokio::test]
async fn auth_forget_deletes_the_token() {
    let (web, secrets, auth) = setup(FakeSteamWeb::new(ID));
    secrets
        .put(
            &auth.key(&account().steam_id),
            &Secret::new(web.known_refresh()),
        )
        .unwrap();
    assert!(auth.has_token(&account()).await.unwrap());
    secrets
        .put(
            &login_name_key(&account().steam_id, Some("1a2b3c4d")),
            &Secret::new("name".into()),
        )
        .unwrap();
    assert_eq!(
        auth.login_name(&account())
            .await
            .unwrap()
            .map(Secret::into_inner)
            .as_deref(),
        Some("name")
    );
    auth.forget(&account()).await.unwrap();
    assert!(!auth.has_token(&account()).await.unwrap());
    assert!(secrets.is_empty(), "token and login name are both gone");
}

// ---- the reqwest transport against a local mock of the Web API --------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_http_begin_is_a_form_post_and_the_eresult_header_is_read() {
    let server = httpmock::MockServer::start_async().await;
    let m = server
        .mock_async(|when, then| {
            when.method(httpmock::Method::POST)
                .path(format!("/{BEGIN_QR}"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body_includes("platform_type=1")
                .body_includes("device_friendly_name=jmac%20on%20Mock");
            then.status(200)
                .header("content-type", "application/json; charset=utf-8")
                .header("x-eresult", "1")
                .body(r#"{"response":{"client_id":"123456789012345678","challenge_url":"https://s.team/q/1/42","request_id":"cmVxdWVzdA==","interval":5,"allowed_confirmations":[{"confirmation_type":4}],"version":1}}"#);
        })
        .await;
    let api = Arc::new(ReqwestApi::new(&server.base_url()).unwrap());
    let auth = WebAuth::new(
        api,
        Arc::new(FakeSecretStore::new()),
        None,
        device_name(Some("Mock")),
    );
    let p = auth.probe().await.unwrap();
    m.assert_async().await;
    assert_eq!(p.challenge_url_host, "s.team");
    assert_eq!(p.interval, Millis(5_000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_http_html_401_from_get_owned_games_is_no_verdict_on_the_sign_in() {
    let server = httpmock::MockServer::start_async().await;
    let m = server
        .mock_async(|when, then| {
            when.method(httpmock::Method::GET)
                .path(format!("/{}", crate::library::OWNED_GAMES))
                .query_param("steamid", ID)
                .query_param("include_appinfo", "1");
            then.status(401)
                .header("content-type", "text/html; charset=UTF-8")
                .body("<html><body><h1>Unauthorized</h1>Please verify your <pre>key=</pre> parameter.</body></html>");
        })
        .await;
    let api = ReqwestApi::new(&server.base_url()).unwrap();
    let req = WebRequest::get(crate::library::OWNED_GAMES)
        .field("access_token", Secret::new("eyJ.invalid.x".into()))
        .field("steamid", ID)
        .field("include_appinfo", "1");
    let resp = api.call(req).await.unwrap();
    m.assert_async().await;
    assert_eq!(resp.status, 401);
    let e = web::classify(&resp, "GetOwnedGames").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_http_transport_errors_never_show_the_url() {
    // Nothing listens on port 9 of localhost.
    let api = ReqwestApi::new("http://127.0.0.1:9/").unwrap();
    let req = WebRequest::get(crate::library::OWNED_GAMES)
        .field("access_token", Secret::new("eyJ.SECRET.x".into()));
    let e = api.call(req).await.unwrap_err();
    assert!(
        matches!(e.kind, ErrorKind::Network | ErrorKind::Timeout),
        "{e:?}"
    );
    let shown = format!("{e:?} {}", e.detail.as_deref().unwrap_or(""));
    assert!(!shown.contains("SECRET"), "{shown}");
}

// ---- contracts ---------------------------------------------------------------------------------

/// `WebAuth` over the simulated Steam, for the `steam_auth` contract.
struct WebAuthHarness {
    auth: Arc<WebAuth>,
}

impl WebAuthHarness {
    fn new() -> WebAuthHarness {
        let web = FakeSteamWeb::new(
            wtm_testkit::contract::harnesses::test_account(0)
                .steam_id
                .as_str(),
        );
        let auth = WebAuth::new(
            Arc::new(web),
            Arc::new(FakeSecretStore::new()),
            None,
            "jmac",
        );
        WebAuthHarness {
            auth: Arc::new(auth),
        }
    }
}

impl SteamAuthHarness for WebAuthHarness {
    fn auth(&self) -> Arc<dyn SteamAuth> {
        self.auth.clone()
    }
    fn approving_account(&self) -> SteamAccountRef {
        wtm_testkit::contract::harnesses::test_account(0)
    }
    fn stranger(&self) -> SteamAccountRef {
        wtm_testkit::contract::harnesses::test_account(1)
    }
}

wtm_testkit::contract_suite!(steam_auth, auth_contract_web, WebAuthHarness::new());

/// A fake `wtm-keyhelper`: the same protocol, items kept as files in a temp dir (fake values
/// only), every argv and environment logged so the tests can check what crossed the boundary.
struct FakeHelper {
    dir: tempfile::TempDir,
}

impl FakeHelper {
    fn new() -> FakeHelper {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("items");
        std::fs::create_dir_all(&store).unwrap();
        let script = format!(
            "#!/bin/sh\nS='{}'\nprintf '%s\\n' \"$*\" >> \"$S/../argv.log\"\nenv >> \"$S/../env.log\"\nf=\"$S/$2--$3\"\ncase \"$1\" in\n  get) [ -f \"$f\" ] || exit 1; cat \"$f\"; exit 0;;\n  put) cat > \"$f\"; exit 0;;\n  delete) [ -f \"$f\" ] || exit 1; rm -f \"$f\"; exit 0;;\nesac\nexit 2\n",
            store.display()
        );
        let exe = dir.path().join("wtm-keyhelper");
        std::fs::write(&exe, script).unwrap();
        make_exec(&exe);
        FakeHelper { dir }
    }

    fn exe(&self) -> PathBuf {
        self.dir.path().join("wtm-keyhelper")
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
}

fn make_exec(p: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct KeyHelperHarness {
    helper: FakeHelper,
}

impl SecretStoreHarness for KeyHelperHarness {
    fn store(&self) -> Arc<dyn SecretStore> {
        Arc::new(KeyHelperStore::new(self.helper.exe()))
    }
}

wtm_testkit::contract_suite!(
    secret_store,
    secret_contract_keyhelper,
    KeyHelperHarness {
        helper: FakeHelper::new()
    }
);

#[test]
fn secret_keyhelper_secret_never_crosses_argv_or_the_environment() {
    let h = FakeHelper::new();
    let s = KeyHelperStore::new(h.exe());
    let k = token_key(&SteamId::new(ID).unwrap(), Some("1a2b3c4d"));
    s.put(&k, &Secret::new("eyJ.TOPSECRET.x".into())).unwrap();
    assert_eq!(
        s.get(&k).unwrap().map(|v| v.into_inner()).as_deref(),
        Some("eyJ.TOPSECRET.x")
    );
    s.delete(&k).unwrap();
    s.delete(&k).unwrap();
    let argv = h.log("argv.log");
    assert!(argv.contains(&format!(
        "put io.github.dsgallups.wintomac.steam.dev-1a2b3c4d {ID}"
    )));
    assert!(!argv.contains("TOPSECRET"), "{argv}");
    let env = h.log("env.log");
    assert!(!env.contains("TOPSECRET"));
    assert!(
        !env.contains("HOME="),
        "the helper gets a cleared environment: {env}"
    );
}

#[test]
fn secret_keyhelper_denial_timeout_and_missing_helper() {
    let dir = tempfile::tempdir().unwrap();
    let k = token_key(&SteamId::new(ID).unwrap(), None);
    // The user clicked Deny: exit 4.
    let deny = dir.path().join("deny");
    std::fs::write(&deny, "#!/bin/sh\necho 'keychain error -128' >&2\nexit 4\n").unwrap();
    make_exec(&deny);
    let e = KeyHelperStore::new(&deny).get(&k).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    // Any other failure is internal, with the OSStatus as detail.
    let fail = dir.path().join("fail");
    std::fs::write(
        &fail,
        "#!/bin/sh\necho 'keychain error -25291' >&2\nexit 3\n",
    )
    .unwrap();
    make_exec(&fail);
    let e = KeyHelperStore::new(&fail)
        .put(&k, &Secret::new("x".into()))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Internal);
    assert!(e.detail.unwrap_or_default().contains("-25291"));
    // A helper that hangs (a dialog nobody answers) is killed at the deadline.
    let hang = dir.path().join("hang");
    std::fs::write(&hang, "#!/bin/sh\nexec sleep 30\n").unwrap();
    make_exec(&hang);
    let t = std::time::Instant::now();
    let e = KeyHelperStore::new(&hang)
        .with_deadline(std::time::Duration::from_millis(300))
        .get(&k)
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Timeout);
    assert!(t.elapsed() < std::time::Duration::from_secs(10));
    // Not built yet.
    let e = KeyHelperStore::in_dev_dir(dir.path()).get(&k).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    assert!(
        e.detail
            .as_deref()
            .is_some_and(|d| d.contains("cargo xtask keyhelper")),
        "{e:?}"
    );
}

/// The in-process backend maps Keychain errors the way the helper does (no Keychain call).
#[test]
fn secret_keychain_store_refuses_bad_keys_without_a_keychain_call() {
    let k = SecretKey {
        service: String::new(),
        account: "1".into(),
    };
    assert_eq!(
        KeychainStore::new().get(&k).unwrap_err().kind,
        ErrorKind::Internal
    );
}

/// WP-4.5.10: the rename to jmac leaves every non-production root's Keychain service byte for
/// byte as it was, and so under the one prefix the frozen-source `wtm-keyhelper` accepts (read
/// from its source here, never edited), while the production service moves to jmac's bundle id.
/// The dev token and its "Always Allow" grant to the helper therefore survive the rename.
#[test]
fn secret_dev_services_stay_under_the_frozen_keyhelpers_prefix() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../wtm-keyhelper/src/main.rs"),
    )
    .unwrap();
    let prefix = src
        .lines()
        .find_map(|l| l.strip_prefix("const SERVICE_PREFIX: &str = \""))
        .and_then(|rest| rest.strip_suffix("\";"))
        .expect("wtm-keyhelper's SERVICE_PREFIX");
    assert_eq!(prefix.as_bytes(), b"io.github.dsgallups.wintomac.");
    let id = account().steam_id;
    let dev = std::path::Path::new("/Users/u/Library/Application Support/wintomac-dev/home");
    let scope = keychain_scope(false, dev).unwrap();
    for key in [
        token_key(&id, Some(&scope)),
        login_name_key(&id, Some(&scope)),
    ] {
        assert!(key.service.starts_with(prefix), "{key:?}");
        assert_eq!(
            key.service.as_bytes(),
            format!("io.github.dsgallups.wintomac.steam.dev-{scope}").as_bytes()
        );
    }
    let prod = token_key(&id, keychain_scope(true, dev).as_deref());
    assert_eq!(prod.service, "io.github.dsgallups.jmac.steam");
    assert!(!prod.service.starts_with(prefix));
}
