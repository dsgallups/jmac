//! `auth_cm_` tests: the CM session's logon sources and error mapping (the logon itself is
//! proven anonymously by `wtm-it`'s `steam_web_steamroom_*` and with our token in M2).

use super::*;
use steamroom::generated::c_player_get_owned_games_response::Game;
use wtm_model::{ErrorKind, SecretKey};
use wtm_testkit::fakes::FakeSecretStore;

const ID: &str = "76561198000000001";

fn sid() -> SteamId {
    SteamId::new(ID).unwrap()
}

/// `should_remember_password` stays because reference clients set it for token logons. It was
/// measured as not being the cause of the refused tokens [M M2 sitting 2026-11-04].
#[test]
fn auth_cm_token_logon_sets_should_remember_password() {
    let m = token_logon_message("name".into(), "eyJ.refresh.token".into());
    assert_eq!(m.should_remember_password, Some(true));
    assert_eq!(m.account_name.as_deref(), Some("name"));
    assert_eq!(m.access_token.as_deref(), Some("eyJ.refresh.token"));
    assert_eq!(m.protocol_version, Some(PROTOCOL_VERSION));
}

#[tokio::test]
async fn auth_cm_keychain_login_needs_the_token_and_the_login_name() {
    let secrets = Arc::new(FakeSecretStore::new());
    let login = KeychainLogin::new(secrets.clone(), Some("1a2b3c4d".into()), sid());
    let Err(e) = login.login().await else {
        panic!("no token")
    };
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    let token: SecretKey = token_key(&sid(), Some("1a2b3c4d"));
    secrets
        .put(&token, &Secret::new("eyJ.refresh.token".into()))
        .unwrap();
    let Err(e) = login.login().await else {
        panic!("no login name")
    };
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    assert_eq!(e.message, web::RESCAN, "an older sign-in needs one re-scan");
    secrets
        .put(
            &login_name_key(&sid(), Some("1a2b3c4d")),
            &Secret::new("someone".into()),
        )
        .unwrap();
    let CmLogin::Token {
        account_name,
        refresh_token,
    } = login.login().await.unwrap()
    else {
        panic!("a token logon")
    };
    assert_eq!(account_name.expose(), "someone");
    assert_eq!(refresh_token.expose(), "eyJ.refresh.token");
    // Another scope's items are never read.
    let other = KeychainLogin::new(secrets, None, sid());
    assert!(other.login().await.is_err());
    assert!(matches!(
        AnonymousLogin.login().await.unwrap(),
        CmLogin::Anonymous
    ));
}

#[test]
fn auth_cm_logon_errors_ask_for_a_rescan_only_when_the_token_is_refused() {
    for r in [
        EResultError::InvalidPassword,
        EResultError::AccessDenied,
        EResultError::Expired,
        EResultError::Revoked,
    ] {
        let e = login_error(LoginError::LogonFailed(r));
        assert_eq!(e.kind, ErrorKind::NeedsUserAction, "{e:?}");
        assert_eq!(e.message, web::RESCAN);
    }
    for r in [
        EResultError::ServiceUnavailable,
        EResultError::Busy,
        EResultError::Unknown(48),
    ] {
        assert_eq!(
            login_error(LoginError::LogonFailed(r)).kind,
            ErrorKind::Network
        );
    }
    assert_eq!(
        login_error(LoginError::NoCmServers).kind,
        ErrorKind::Network
    );
    let e = request_error(
        "owned games",
        &steamroom::Error::Connection(ConnectionError::ServiceMethodFailed(
            EResultError::AccessDenied,
        )),
    );
    assert_eq!(e.kind, ErrorKind::NeedsUserAction);
    let e = request_error(
        "PICS app info",
        &steamroom::Error::Connection(ConnectionError::Disconnected),
    );
    assert_eq!(e.kind, ErrorKind::Network);
    assert!(e.kind.is_transient());
    assert!(is_transport(&steamroom::Error::Connection(
        ConnectionError::Disconnected
    )));
    assert!(!is_transport(&steamroom::Error::Connection(
        ConnectionError::DepotAccessDenied(1)
    )));
}

/// The product's owned list is the wide request (F6, contract-changes "M3 overnight:
/// free-games"): the narrow one left out three of the user's titles the wide one listed
/// [M M3 sitting 2026-11-08]. Nothing else in the request changed: it names the account and no
/// app filter.
#[test]
fn auth_cm_owned_games_ask_for_the_free_sub_and_unvetted_apps() {
    let r = owned_request(76_561_198_000_000_001);
    assert_eq!(r.steamid, Some(76_561_198_000_000_001));
    assert_eq!(r.include_appinfo, Some(true));
    assert_eq!(r.include_played_free_games, Some(true));
    assert_eq!(r.include_free_sub, Some(true));
    assert_eq!(
        r.skip_unvetted_apps,
        Some(false),
        "Steam's default (true) skips them"
    );
    assert!(r.appids_filter.is_empty());
    assert_eq!(r.include_extended_appinfo, None);
    assert_eq!(r.language, None);
}

#[test]
fn auth_cm_owned_games_keep_free_games_and_drop_nonsense() {
    let g = |appid: i32, name: Option<&str>, minutes: Option<i32>, last: Option<u32>| Game {
        appid: Some(appid),
        name: name.map(str::to_owned),
        playtime_forever: minutes,
        rtime_last_played: last,
        ..Default::default()
    };
    let apps = owned_from_proto(vec![
        g(
            588_430,
            Some("Fallout Shelter"),
            Some(12),
            Some(1_790_000_000),
        ),
        g(356_670, None, None, Some(0)),
        g(588_430, Some("dup"), None, None),
        g(-5, Some("negative"), None, None),
        g(0, Some("zero"), None, None),
        Game::default(),
    ]);
    assert_eq!(
        apps,
        vec![
            OwnedApp {
                appid: 356_670,
                name: "App 356670".into(),
                playtime_minutes: 0,
                last_played: None,
            },
            OwnedApp {
                appid: 588_430,
                name: "Fallout Shelter".into(),
                playtime_minutes: 12,
                last_played: Some(1_790_000_000),
            },
        ]
    );
}
