//! Steam CM sessions over steamroom (ARCHITECTURE §12.2 steps 3, 4 and 6).
//!
//! [`CmApi`] is what wintomac asks a Connection Manager: PICS app info, depot keys, manifest
//! request codes, CDN servers and `Player.GetOwnedGames`. [`SteamroomCm`] implements it with
//! steamroom's client, logged on either
//! - with our QR sign-in: our own `CMsgClientLogon` (`token_logon_message`; steamroom-client's
//!   logon has no way to set `should_remember_password`), with `access_token` = the
//!   SteamClient-platform refresh token (§12.2 step 2) and `account_name` = the login name Steam
//!   gave at approval, both read from the Keychain at each logon ([`KeychainLogin`]); this is R4,
//!   proven in M2 (WP-2.2 task 3, 12 logons over 33 minutes on one token);
//! - or with steamroom-client's anonymous logon ([`AnonymousLogin`]): public PICS and free depots
//!   (app 1007), proven against Valve by `wtm-it`'s `steam_web_steamroom_*` cases.
//!
//! One logon serves a batch of requests. steamroom's request/response loops read the same
//! socket, so requests are serialized on the connection, and each is bounded by a deadline.
//! steamroom sends no heartbeats, so a connection idle for longer than [`IDLE`] is dropped and the
//! next request logs on again; a transport failure on a reused connection is retried once on a
//! fresh logon. The CM steam-vent would add (`Connection::access`) is the same logon over a second
//! CM stack, so `Player.GetOwnedGames` uses this one (contract-changes "WP-1.8a" item 5).
//!
//! Secrets: the token and the login name stay in `Secret<String>` until
//! `token_logon_message` builds the logon; neither is logged, printed or written anywhere (hard
//! rules 1 and 9). The token is only ever sent on this logon: the HTTP
//! `GenerateAccessTokenForApp` killed it [M M2 sitting 2026-11-04], so nothing renews it.

use super::{login_name_key, off_thread, token_key, web};
use async_trait::async_trait;
use prost::Message as _;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use steamroom::apps::AccessToken;
use steamroom::cdn::CdnServer;
use steamroom::client::msg::ClientMsg;
use steamroom::client::{Encrypted, LoggedIn, PROTOCOL_VERSION, Ready, SteamClient};
use steamroom::connection::{CmServer, Protocol};
use steamroom::depot::{AppId, CellId, DepotId, DepotKey, ManifestId};
use steamroom::enums::EResultError;
use steamroom::error::ConnectionError;
use steamroom::generated::CMsgClientLogon;
use steamroom::messages::EMsg;
use steamroom::transport::tcp::TcpTransport;
use steamroom::transport::websocket::WebSocketTransport;
use steamroom_client::login::{LoginBuilder, LoginError};
use wtm_model::{CoreError, OwnedApp, Secret, SecretStore, SteamId};

/// A logged-on connection unused for this long is dropped before the next request (Steam
/// expects a heartbeat about every 9 s from an idle client [I]; steamroom sends none).
pub const IDLE: Duration = Duration::from_secs(20);
/// One request (PICS, a key, a code, the owned list).
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
/// Server discovery, connect, encryption handshake and logon.
pub const LOGON_DEADLINE: Duration = Duration::from_secs(45);

/// How a CM session logs on.
pub enum CmLogin {
    Anonymous,
    /// Our QR sign-in: the login name and the SteamClient-platform refresh token.
    Token {
        account_name: Secret<String>,
        refresh_token: Secret<String>,
    },
}

/// Where a session's logon comes from (read at every logon, so a re-scan or sign-out applies
/// to the next one).
#[async_trait]
pub trait CmCredentials: Send + Sync {
    async fn login(&self) -> Result<CmLogin, CoreError>;
}

/// Valve's anonymous logon.
#[derive(Debug, Default, Clone, Copy)]
pub struct AnonymousLogin;

#[async_trait]
impl CmCredentials for AnonymousLogin {
    async fn login(&self) -> Result<CmLogin, CoreError> {
        Ok(CmLogin::Anonymous)
    }
}

/// The signed-in account's refresh token and login name from the Keychain (off the async
/// threads: a Keychain dialog may be waiting for the user).
pub struct KeychainLogin {
    secrets: Arc<dyn SecretStore>,
    scope: Option<String>,
    steam_id: SteamId,
}

impl KeychainLogin {
    pub fn new(
        secrets: Arc<dyn SecretStore>,
        scope: Option<String>,
        steam_id: SteamId,
    ) -> KeychainLogin {
        KeychainLogin {
            secrets,
            scope,
            steam_id,
        }
    }
}

#[async_trait]
impl CmCredentials for KeychainLogin {
    async fn login(&self) -> Result<CmLogin, CoreError> {
        let secrets = self.secrets.clone();
        let token = token_key(&self.steam_id, self.scope.as_deref());
        let name = login_name_key(&self.steam_id, self.scope.as_deref());
        let (token, name) =
            off_thread(move || Ok((secrets.get(&token)?, secrets.get(&name)?))).await?;
        let Some(refresh_token) = token else {
            return Err(CoreError::needs_user_action(
                "sign in to Steam first: scan the QR code with the Steam Mobile app",
            ));
        };
        let Some(account_name) = name else {
            return Err(CoreError::needs_user_action(web::RESCAN)
                .with_detail("the sign-in did not record the Steam login name a CM logon needs"));
        };
        Ok(CmLogin::Token {
            account_name,
            refresh_token,
        })
    }
}

/// What wintomac asks a CM.
#[async_trait]
pub trait CmApi: Send + Sync {
    /// The PICS app info buffer of `appid` (text VDF, `"appinfo" { … }`).
    async fn app_info(&self, appid: u32) -> Result<Vec<u8>, CoreError>;
    /// The PICS app info buffers of several apps in one request (M4 WP-4.6: the refresh caches
    /// every owned title's). An app PICS does not answer for is missing from the list. The
    /// default asks [`CmApi::app_info`] once per app.
    async fn app_infos(&self, appids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, CoreError> {
        let mut out = Vec::new();
        for &a in appids {
            match self.app_info(a).await {
                Ok(b) => out.push((a, b)),
                Err(e) if e.kind == wtm_model::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
    /// The depot's decryption key; `None` when the logged-on account has no licence for it.
    async fn depot_key(&self, appid: u32, depot: u32) -> Result<Option<DepotKey>, CoreError>;
    /// The manifest request code the CDN asks for (`ContentServerDirectory`).
    async fn manifest_request_code(
        &self,
        appid: u32,
        depot: u32,
        gid: u64,
        branch: &str,
    ) -> Result<u64, CoreError>;
    /// SteamPipe CDN servers for our cell.
    async fn cdn_servers(&self) -> Result<Vec<CdnServer>, CoreError>;
    /// `Player.GetOwnedGames` for the logged-on account, asked as `owned_request` says: played
    /// free games, the free sub and unvetted apps included. A free game the account has not
    /// played is still left out: Valve documents that rule for `include_played_free_games` [I],
    /// and no flag measured lifts it.
    async fn owned_games(&self, steam_id: &SteamId) -> Result<Vec<OwnedApp>, CoreError>;
}

/// `EResult`s that mean the token or the account is no longer accepted: a re-scan fixes them.
fn needs_rescan(e: &EResultError) -> bool {
    matches!(
        e,
        EResultError::InvalidPassword
            | EResultError::AccessDenied
            | EResultError::Expired
            | EResultError::Revoked
            | EResultError::AccountNotFound
            | EResultError::InvalidSteamID
            | EResultError::NotLoggedOn
            | EResultError::LogonSessionReplaced
    )
}

/// A failed logon as a `CoreError` (never with the account name: steamroom's errors carry only
/// EResults and transport errors).
pub fn login_error(e: LoginError) -> CoreError {
    match e {
        LoginError::LogonFailed(r) if needs_rescan(&r) => {
            CoreError::needs_user_action(web::RESCAN).with_detail(format!("CM logon: {r}"))
        }
        LoginError::LogonFailed(r) => CoreError::network("Steam refused the connection; try again")
            .with_detail(format!("CM logon: {r}")),
        LoginError::NoCmServers => CoreError::network("no Steam server is reachable"),
        other => CoreError::network("cannot connect to Steam").with_detail(other.to_string()),
    }
}

/// The client OS a token logon reports: Windows 11, steamroom's own default.
const CLIENT_OS_WINDOWS_11: u32 = 20;

/// The `CMsgClientLogon` of a refresh-token logon.
///
/// This is not steamroom-client's `with_refresh_token` because that leaves
/// `should_remember_password` false. We keep the field because reference clients set it for token
/// logons: SteamKit's samples pair it with a persistent session, and DepotDownloader's
/// `-remember-password` sets it. It was measured as not being the cause of the refused tokens:
/// an earlier note here blamed its absence, but the cause is one HTTP
/// `GenerateAccessTokenForApp`, which kills a token that has this field set just the same
/// ([`super`], [M M2 sitting 2026-11-04]). This logon as it stands, with no `machine_id`,
/// heartbeats or logoff, passed 12 CM logons over 33 minutes; do not widen it.
fn token_logon_message(account_name: String, refresh_token: String) -> CMsgClientLogon {
    CMsgClientLogon {
        protocol_version: Some(PROTOCOL_VERSION),
        cell_id: Some(0),
        client_os_type: Some(CLIENT_OS_WINDOWS_11),
        account_name: Some(account_name),
        access_token: Some(refresh_token),
        should_remember_password: Some(true),
        ..Default::default()
    }
}

/// Connects to one CM and runs its encryption handshake.
async fn connect(server: &CmServer) -> Result<SteamClient<Encrypted>, LoginError> {
    match server.protocol {
        Protocol::Tcp => {
            let transport = TcpTransport::connect(server).await?;
            let (client, _rx) = SteamClient::connect(transport).await?;
            Ok(client.encrypt().await?)
        }
        Protocol::WebSocket => {
            let transport = WebSocketTransport::connect(server).await?;
            let (client, _rx) = SteamClient::connect_ws(transport).await?;
            Ok(client)
        }
    }
}

/// A client ready to log on: one CM over TCP, else one over WebSocket (steamroom-client's order;
/// its connector is private to its own logons).
async fn ready_client() -> Result<SteamClient<Ready>, LoginError> {
    let servers = CmServer::fetch()
        .await
        .unwrap_or_else(|_| CmServer::defaults());
    let mut last = None;
    for protocol in [Protocol::Tcp, Protocol::WebSocket] {
        let Some(server) = servers.iter().find(|s| s.protocol == protocol) else {
            continue;
        };
        match connect(server).await {
            Ok(client) => return Ok(client.prepare().await?),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or(LoginError::NoCmServers))
}

/// Logs on with the refresh token ([`token_logon_message`]).
async fn token_logon(
    account_name: String,
    refresh_token: String,
) -> Result<SteamClient<LoggedIn>, LoginError> {
    let client = ready_client().await?;
    let body = token_logon_message(account_name, refresh_token).encode_to_vec();
    let mut msg = ClientMsg::with_body(EMsg::CLIENT_LOGON, &body);
    msg.header.steamid = Some(steamroom::types::SteamId::from_parts(1, 1, 1, 0).raw());
    msg.header.client_sessionid = Some(0);
    match client.login(msg).await {
        Ok((client, _resp)) => Ok(client),
        Err(steamroom::Error::Connection(ConnectionError::LogonFailed(eresult))) => {
            Err(LoginError::LogonFailed(eresult))
        }
        Err(e) => Err(LoginError::Transport(e)),
    }
}

/// Whether the connection is unusable after `e` (it is then dropped).
fn is_transport(e: &steamroom::Error) -> bool {
    match e {
        steamroom::Error::Connection(c) => matches!(
            c,
            ConnectionError::Disconnected
                | ConnectionError::Io(_)
                | ConnectionError::BadMagic(_)
                | ConnectionError::PacketTooShort { .. }
                | ConnectionError::EncryptionFailed
                | ConnectionError::UnexpectedEMsg { .. }
        ),
        steamroom::Error::Io(_) | steamroom::Error::Parse(_) => true,
        _ => false,
    }
}

/// A failed request as a `CoreError`.
pub fn request_error(what: &str, e: &steamroom::Error) -> CoreError {
    match e {
        steamroom::Error::Connection(ConnectionError::ServiceMethodFailed(r))
            if needs_rescan(r) =>
        {
            CoreError::needs_user_action(web::RESCAN).with_detail(format!("{what}: {r}"))
        }
        steamroom::Error::ProtobufDecode(_) | steamroom::Error::Manifest(_) => {
            CoreError::integrity(format!("Steam sent a {what} answer jmac cannot read"))
                .with_detail(e.to_string())
        }
        _ => CoreError::network(format!("Steam's {what} request failed; try again"))
            .with_detail(e.to_string()),
    }
}

struct Live {
    client: SteamClient<LoggedIn>,
    last_used: Instant,
}

/// [`CmApi`] over steamroom.
pub struct SteamroomCm {
    creds: Arc<dyn CmCredentials>,
    live: tokio::sync::Mutex<Option<Live>>,
    request_deadline: Duration,
    logon_deadline: Duration,
}

impl SteamroomCm {
    pub fn new(creds: Arc<dyn CmCredentials>) -> SteamroomCm {
        SteamroomCm {
            creds,
            live: tokio::sync::Mutex::new(None),
            request_deadline: REQUEST_DEADLINE,
            logon_deadline: LOGON_DEADLINE,
        }
    }

    /// Valve's anonymous logon.
    pub fn anonymous() -> SteamroomCm {
        SteamroomCm::new(Arc::new(AnonymousLogin))
    }

    async fn logon(&self) -> Result<SteamClient<LoggedIn>, CoreError> {
        let login = self.creds.login().await?;
        let r = match login {
            CmLogin::Anonymous => {
                let login = LoginBuilder::new().anonymous();
                tokio::time::timeout(self.logon_deadline, login.login()).await
            }
            CmLogin::Token {
                account_name,
                refresh_token,
            } => {
                let login = token_logon(
                    account_name.expose().clone(),
                    refresh_token.expose().clone(),
                );
                tokio::time::timeout(self.logon_deadline, login).await
            }
        };
        match r {
            Ok(Ok(c)) => Ok(c),
            Ok(Err(e)) => Err(login_error(e)),
            Err(_) => Err(CoreError::timeout(format!(
                "Steam did not accept a connection within {} s",
                self.logon_deadline.as_secs()
            ))),
        }
    }

    /// Runs `op` on the logged-on connection (logging on first when there is none, or it idled
    /// too long). A transport failure on a reused connection is retried once on a new logon.
    async fn call<T, F, Fut>(&self, what: &str, op: F) -> Result<T, CoreError>
    where
        F: Fn(SteamClient<LoggedIn>) -> Fut,
        Fut: Future<Output = Result<T, steamroom::Error>>,
    {
        let mut live = self.live.lock().await;
        let mut retried = false;
        loop {
            let (client, fresh) = match live.as_ref() {
                Some(l) if l.last_used.elapsed() < IDLE => (l.client.clone(), false),
                _ => {
                    *live = None;
                    let c = self.logon().await?;
                    *live = Some(Live {
                        client: c.clone(),
                        last_used: Instant::now(),
                    });
                    (c, true)
                }
            };
            match tokio::time::timeout(self.request_deadline, op(client)).await {
                Ok(Ok(v)) => {
                    if let Some(l) = live.as_mut() {
                        l.last_used = Instant::now();
                    }
                    return Ok(v);
                }
                Ok(Err(e)) => {
                    if is_transport(&e) {
                        *live = None;
                        if !fresh && !retried {
                            retried = true;
                            tracing::debug!(what, "CM connection lost; logging on again");
                            continue;
                        }
                    }
                    return Err(request_error(what, &e));
                }
                Err(_) => {
                    *live = None;
                    return Err(CoreError::timeout(format!(
                        "Steam did not answer the {what} request within {} s",
                        self.request_deadline.as_secs()
                    )));
                }
            }
        }
    }
}

/// The request of [`CmApi::owned_games`]: the wide one (F6, contract-changes "M3 overnight:
/// free-games"), the same flags the Web provider sends (`library::WebLibrary`).
///
/// - `include_played_free_games`: a free game once Steam has playtime for it.
/// - `include_free_sub`: games in the free sub, left out by default.
/// - `skip_unvetted_apps = false`: apps the store has not vetted, which Steam skips by default.
///
/// On the user's account the narrow request (the first flag only) answered 202 and then 203
/// games, and this one 205 and then 206 on the same logon, a superset both times: three titles
/// more, two of them games in the Windows client's cache [M M3 sitting 2026-11-07/08,
/// `steam library --compare-client`]. A free licence not yet played (Alien Swarm, 630, read right
/// after it was added) was in neither answer [M]; one read cannot tell Valve's documented rule
/// from a lag behind a new licence.
fn owned_request(steam_id: u64) -> steamroom::generated::CPlayerGetOwnedGamesRequest {
    steamroom::generated::CPlayerGetOwnedGamesRequest {
        steamid: Some(steam_id),
        include_appinfo: Some(true),
        include_played_free_games: Some(true),
        include_free_sub: Some(true),
        skip_unvetted_apps: Some(false),
        ..Default::default()
    }
}

/// `Player.GetOwnedGames` games as `OwnedApp`s (unknown names become "App <id>").
pub fn owned_from_proto(
    games: Vec<steamroom::generated::c_player_get_owned_games_response::Game>,
) -> Vec<OwnedApp> {
    let mut v: Vec<OwnedApp> = games
        .into_iter()
        .filter_map(|g| {
            let appid = u32::try_from(g.appid?).ok().filter(|&a| a > 0)?;
            let name = g
                .name
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("App {appid}"));
            Some(OwnedApp {
                appid,
                name,
                playtime_minutes: g
                    .playtime_forever
                    .and_then(|p| u32::try_from(p).ok())
                    .unwrap_or(0),
                last_played: g.rtime_last_played.filter(|&t| t > 0),
            })
        })
        .collect();
    v.sort_by_key(|a| a.appid);
    v.dedup_by_key(|a| a.appid);
    v
}

#[async_trait]
impl CmApi for SteamroomCm {
    async fn app_infos(&self, appids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, CoreError> {
        if appids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<u32> = appids.to_vec();
        let infos = self
            .call("PICS app info", |c| {
                let ids = ids.clone();
                async move {
                    let want: Vec<AppId> = ids.iter().map(|a| AppId(*a)).collect();
                    let tokens = c.pics_get_access_tokens(&want).await?;
                    let tokens: Vec<AccessToken> = ids
                        .iter()
                        .map(|a| {
                            tokens.iter().find(|t| t.app_id.0 == *a).cloned().unwrap_or(
                                AccessToken {
                                    app_id: AppId(*a),
                                    token: 0,
                                },
                            )
                        })
                        .collect();
                    c.pics_get_product_info(&tokens).await
                }
            })
            .await?;
        Ok(infos
            .into_iter()
            .filter_map(|i| {
                let a = i.app_id?.0;
                let b = i.kv_data.filter(|b| !b.is_empty())?;
                ids.contains(&a).then_some((a, b))
            })
            .collect())
    }

    async fn app_info(&self, appid: u32) -> Result<Vec<u8>, CoreError> {
        let infos = self
            .call("PICS app info", |c| async move {
                let tokens = c.pics_get_access_tokens(&[AppId(appid)]).await?;
                let token =
                    tokens
                        .into_iter()
                        .find(|t| t.app_id.0 == appid)
                        .unwrap_or(AccessToken {
                            app_id: AppId(appid),
                            token: 0,
                        });
                c.pics_get_product_info(&[token]).await
            })
            .await?;
        infos
            .into_iter()
            .find(|i| i.app_id.is_none_or(|a| a.0 == appid))
            .and_then(|i| i.kv_data)
            .filter(|b| !b.is_empty())
            .ok_or_else(|| CoreError::not_found(format!("Steam has no app info for app {appid}")))
    }

    async fn depot_key(&self, appid: u32, depot: u32) -> Result<Option<DepotKey>, CoreError> {
        let r = self
            .call("depot key", |c| async move {
                match c
                    .get_depot_decryption_key(DepotId(depot), AppId(appid))
                    .await
                {
                    Ok(k) => Ok(Some(k)),
                    Err(steamroom::Error::Connection(ConnectionError::DepotAccessDenied(_))) => {
                        Ok(None)
                    }
                    Err(e) => Err(e),
                }
            })
            .await?;
        Ok(r)
    }

    async fn manifest_request_code(
        &self,
        appid: u32,
        depot: u32,
        gid: u64,
        branch: &str,
    ) -> Result<u64, CoreError> {
        let code = self
            .call("manifest request code", |c| async move {
                c.get_manifest_request_code(
                    AppId(appid),
                    DepotId(depot),
                    ManifestId(gid),
                    Some(branch),
                    None,
                )
                .await
            })
            .await?;
        code.filter(|&c| c != 0).ok_or_else(|| {
            CoreError::unsupported(format!(
                "Steam gave no manifest request code for depot {depot} of app {appid}"
            ))
        })
    }

    async fn cdn_servers(&self) -> Result<Vec<CdnServer>, CoreError> {
        let servers = self
            .call("CDN server list", |c| async move {
                c.get_cdn_servers(CellId(0), Some(20)).await
            })
            .await?;
        if servers.is_empty() {
            return Err(CoreError::network("Steam listed no download servers"));
        }
        Ok(servers)
    }

    async fn owned_games(&self, steam_id: &SteamId) -> Result<Vec<OwnedApp>, CoreError> {
        let id: u64 = steam_id
            .as_str()
            .parse()
            .map_err(|_| CoreError::internal("a SteamID is not a number"))?;
        let body = owned_request(id).encode_to_vec();
        let resp = self
            .call("owned games", |c| {
                let body = body.clone();
                async move {
                    let r = c
                        .call_service_method("Player.GetOwnedGames#1", &body)
                        .await?;
                    r.decode::<steamroom::generated::CPlayerGetOwnedGamesResponse>()
                        .map_err(steamroom::Error::from)
                }
            })
            .await?;
        Ok(owned_from_proto(resp.games))
    }
}

#[cfg(test)]
mod tests;
