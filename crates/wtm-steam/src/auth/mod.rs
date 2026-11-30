//! QR sign-in, access tokens and the Keychain (ARCHITECTURE §12.1, §12.2 step 2; spike 03 Q3).
//!
//! Our own small module over the Steam Web API's `IAuthenticationService`:
//! 1. `BeginAuthSessionViaQR` (`device_friendly_name = "wintomac on <Mac name>"`,
//!    `platform_type = 1`, SteamClient: the platform whose refresh token logs on to a CM)
//!    → `challenge_url`, rendered as an SVG QR ([`qr`]);
//! 2. `PollAuthSessionStatus` every `interval`, re-rendering on `new_challenge_url` (and
//!    following `new_client_id`);
//! 3. on approval the refresh token goes into the Keychain ([`SecretStore`]) and the SteamID is
//!    the JWT `sub` ([`jwt`]);
//! 4. the access token the approving poll returned is cached in this process only
//!    [M M2 sitting 2026-11-04]. It is the only access token wintomac ever has: a new process has
//!    none, and nothing renews one near its `exp`. [`SteamAuth::access_token`] then answers
//!    `Unsupported`, never `NeedsUserAction`, because the sign-in is fine; the CM logon reads the
//!    refresh token from the Keychain and does not need an access token.
//!
//! Measured: step 1 keyless with `platform_type = 1` [M S03 Q3]. Steps 2–3 with the user's scan:
//! QR approval, a form-encoded `request_id`, eresult 9 for a decline, and an access token in the
//! approving poll's answer [M M2 sitting 2026-11-04]. The poll's EResult for "expired" is still
//! [I].
//!
//! **Never send `GenerateAccessTokenForApp` over HTTP on this token.** It kills the token
//! [M M2 sitting 2026-11-04]: one clean token signed in by QR (`platform_type = 1`) passed 12 CM
//! logons over 33 minutes, one of them a 20-minute session, without the call. One POST with
//! `renewal_type = 1` answered eresult 63, the CM logon in the same process under a second later
//! was refused `AccessDenied`, and every logon after it stays refused. Two earlier tokens died
//! the same way, up to about 2.5 minutes after that call. Public record: steam-session's README
//! says SteamClient-platform tokens are refused on this route unless the call runs on an
//! authenticated CM session (since 2025-04-30). The web's answers therefore never say whether a
//! sign-in is alive; only a CM refusal does ([`cm`]).
//!
//! No password, ever: there is no password field and no credential flow here (hard rule 1).
//!
//! `SecretStore` is synchronous (the Keychain, or the helper subprocess that may wait for the
//! user's answer to a Keychain dialog), so every call from async code goes through
//! [`off_thread`] (`spawn_blocking`).

pub mod account;
pub mod cm;
#[cfg(test)]
pub(crate) mod fake_web;
pub mod jwt;
pub mod qr;
mod secret;
pub mod signout;
pub mod web;

pub use account::AccountRecord;
pub use secret::{ITEM_LABEL, KeyHelperStore, KeychainStore};
pub use web::{Answer, Field, Method, ReqwestApi, STEAM_API, WebApi, WebRequest, WebResponse};

use async_trait::async_trait;
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use web::{eresult, str_field};
use wtm_model::{
    AuthPoll, CoreError, Millis, QrChallenge, Secret, SecretKey, SecretStore, SteamAccountRef,
    SteamAuth, SteamId,
};

/// `IAuthenticationService` paths.
pub const BEGIN_QR: &str = "IAuthenticationService/BeginAuthSessionViaQR/v1/";
pub const POLL: &str = "IAuthenticationService/PollAuthSessionStatus/v1/";
/// `ISteamUser/GetPlayerSummaries` (the public persona name, best effort).
pub const PLAYER_SUMMARIES: &str = "ISteamUser/GetPlayerSummaries/v2/";

/// `k_EAuthTokenPlatformType_SteamClient`.
pub const PLATFORM_STEAM_CLIENT: &str = "1";

/// How long the UI tells the user a QR code stays valid before it may change [I: Steam rotates it
/// through `new_challenge_url`; the period is measured in M2].
pub const QR_EXPIRES_IN_S: u32 = 30;

/// A cached access token is no longer handed out this long before its `exp`.
const ACCESS_TOKEN_MARGIN_S: u64 = 120;

/// Why [`SteamAuth::access_token`] has nothing to give. Not a problem with the sign-in, so it
/// asks nothing of the user. The token-fix gate of the MILESTONES preamble and the sitting
/// runbook greps the built CLI for "has no Steam access token in this process": keep that part
/// byte for byte, or every acceptance run stops with "predates the token fix".
const NO_ACCESS_TOKEN: &str = "jmac has no Steam access token in this process";

/// The first 8 hex digits of sha256(SteamID64): the account's short id in paths
/// (`steam/accounts/<acct8>/`, prefix `steam-<acct8>-<rt8>`), so a path never shows the SteamID.
/// Defined in `wtm-model` ([`SteamId::acct8`]) so crates without `wtm-steam` derive the same id.
pub fn acct8(id: &SteamId) -> String {
    id.acct8()
}

/// The Keychain scope of a data root: `None` for the production root, else the first 8 hex
/// digits of sha256 of the data root's path, so a scratch or dev root never touches the
/// production token (§12.1; `SecretKey::steam_token`).
pub fn keychain_scope(production: bool, data_root: &Path) -> Option<String> {
    if production {
        return None;
    }
    let d = Sha256::digest(data_root.as_os_str().as_encoded_bytes());
    let mut s = hex::encode(d);
    s.truncate(8);
    Some(s)
}

/// The Keychain key of an account's refresh token in a scope.
pub fn token_key(id: &SteamId, scope: Option<&str>) -> SecretKey {
    SecretKey::steam_token(id, scope)
}

/// The Keychain key of an account's Steam login name: the token's service, account
/// `<SteamID64>.login`. A CM logon with the refresh token (steamroom, steam-vent) must name the
/// account, and the poll's approval is the only time Steam tells us; the name is kept only in
/// the Keychain, as a secret (never printed, logged or written to a file).
pub fn login_name_key(id: &SteamId, scope: Option<&str>) -> SecretKey {
    let mut k = SecretKey::steam_token(id, scope);
    k.account = format!("{}.login", id.as_str());
    k
}

/// `device_friendly_name`: "jmac on <Mac name>" (what Steam Mobile's "Authorized devices"
/// lists, §12.2 step 13).
pub fn device_name(mac_name: Option<&str>) -> String {
    match mac_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("jmac on {}", n.chars().take(48).collect::<String>()),
        None => "jmac".to_owned(),
    }
}

/// What a QR probe found (`steam qr-probe`): the challenge's host and the poll interval. The
/// probe begins one session and never polls or approves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrProbeResult {
    pub challenge_url_host: String,
    pub interval: Millis,
    /// `allowed_confirmations` types (4 = approve in the app, 3 = device code).
    pub confirmations: Vec<u32>,
}

/// The host of an `https://` URL (`s.team` for a Steam QR challenge).
pub fn url_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

struct Session {
    /// The current client id (`new_client_id` replaces it).
    client_id: String,
    request_id: Secret<String>,
}

struct CachedToken {
    token: Secret<String>,
    exp: Option<u64>,
}

/// [`SteamAuth`] over the Steam Web API.
pub struct WebAuth {
    api: Arc<dyn WebApi>,
    secrets: Arc<dyn SecretStore>,
    scope: Option<String>,
    device_name: String,
    sessions: Mutex<HashMap<String, Session>>,
    access: Mutex<HashMap<String, CachedToken>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl WebAuth {
    /// `scope` is [`keychain_scope`] of the data root.
    pub fn new(
        api: Arc<dyn WebApi>,
        secrets: Arc<dyn SecretStore>,
        scope: Option<String>,
        device_name: impl Into<String>,
    ) -> WebAuth {
        WebAuth {
            api,
            secrets,
            scope,
            device_name: device_name.into(),
            sessions: Mutex::new(HashMap::new()),
            access: Mutex::new(HashMap::new()),
        }
    }

    pub fn key(&self, id: &SteamId) -> SecretKey {
        token_key(id, self.scope.as_deref())
    }

    /// Whether the Keychain holds a refresh token for `account` (may show a Keychain dialog).
    pub async fn has_token(&self, account: &SteamAccountRef) -> Result<bool, CoreError> {
        let (secrets, key) = (self.secrets.clone(), self.key(&account.steam_id));
        off_thread(move || Ok(secrets.get(&key)?.is_some())).await
    }

    /// Deletes the account's refresh token and login name and forgets its access token
    /// (sign-out, §12.2 step 13).
    pub async fn forget(&self, account: &SteamAccountRef) -> Result<(), CoreError> {
        lock(&self.access).remove(account.steam_id.as_str());
        let secrets = self.secrets.clone();
        let token = self.key(&account.steam_id);
        let name = login_name_key(&account.steam_id, self.scope.as_deref());
        off_thread(move || {
            secrets.delete(&token)?;
            secrets.delete(&name)
        })
        .await
    }

    /// The account's Steam login name, for a CM logon with the refresh token (`None` when the
    /// approval did not carry one). A secret: never print it.
    pub async fn login_name(
        &self,
        account: &SteamAccountRef,
    ) -> Result<Option<Secret<String>>, CoreError> {
        let secrets = self.secrets.clone();
        let key = login_name_key(&account.steam_id, self.scope.as_deref());
        off_thread(move || secrets.get(&key)).await
    }

    /// The CM logon of `account` (its refresh token and login name from the Keychain).
    pub fn cm_login(&self, account: &SteamAccountRef) -> cm::KeychainLogin {
        cm::KeychainLogin::new(
            self.secrets.clone(),
            self.scope.clone(),
            account.steam_id.clone(),
        )
    }

    /// Ends a QR session locally (nothing is sent to Steam; the challenge expires on its own).
    pub fn cancel(&self, c: &QrChallenge) {
        lock(&self.sessions).remove(&c.client_id);
    }

    /// One `BeginAuthSessionViaQR`, never polled: the shape of the answer only (`steam qr-probe`).
    pub async fn probe(&self) -> Result<QrProbeResult, CoreError> {
        let (c, confirmations) = self.begin().await?;
        let host = url_host(&c.challenge_url)
            .ok_or_else(|| CoreError::internal("Steam's QR challenge is not an https URL"))?
            .to_owned();
        Ok(QrProbeResult {
            challenge_url_host: host,
            interval: c.interval,
            confirmations,
        })
    }

    async fn begin(&self) -> Result<(QrChallenge, Vec<u32>), CoreError> {
        let req = WebRequest::post(BEGIN_QR)
            .field("device_friendly_name", self.device_name.as_str())
            .field("platform_type", PLATFORM_STEAM_CLIENT);
        let resp = self.api.call(req).await?;
        let r = match web::classify(&resp, "BeginAuthSessionViaQR")? {
            Answer::Ok(r) => r,
            Answer::EResult(e) if eresult::is_transient(e) => {
                return Err(
                    CoreError::network("Steam could not start a sign-in; try again")
                        .with_detail(format!("eresult {e}")),
                );
            }
            Answer::EResult(e) => {
                return Err(CoreError::internal("Steam refused to start a QR sign-in")
                    .with_detail(format!("eresult {e}")));
            }
        };
        let missing = |k: &str| {
            CoreError::internal("Steam's QR challenge is incomplete").with_detail(format!("no {k}"))
        };
        let challenge_url =
            str_field(&r, "challenge_url").ok_or_else(|| missing("challenge_url"))?;
        let client_id = str_field(&r, "client_id").ok_or_else(|| missing("client_id"))?;
        let request_id = str_field(&r, "request_id").ok_or_else(|| missing("request_id"))?;
        // `interval` is in seconds and may be fractional; clamp to a sane polling period.
        let interval_ms = match r.get("interval") {
            Some(serde_json::Value::Number(n)) => n.as_f64().map_or(5_000, |s| (s * 1000.0) as u64),
            _ => 5_000,
        }
        .clamp(1_000, 30_000);
        let confirmations = r
            .get("allowed_confirmations")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.get("confirmation_type").and_then(|t| t.as_u64()))
                    .filter_map(|t| u32::try_from(t).ok())
                    .collect()
            })
            .unwrap_or_default();
        let request_id = Secret::new(request_id);
        lock(&self.sessions).insert(
            client_id.clone(),
            Session {
                client_id: client_id.clone(),
                request_id: request_id.clone(),
            },
        );
        Ok((
            QrChallenge {
                challenge_url,
                client_id,
                request_id,
                interval: Millis(interval_ms),
            },
            confirmations,
        ))
    }

    fn cache_access(&self, steam_id: &str, token: Secret<String>) {
        let exp = jwt::claims(token.expose()).and_then(|c| c.exp);
        lock(&self.access).insert(steam_id.to_owned(), CachedToken { token, exp });
    }

    /// The public persona name of `account` (best effort: `None` if Steam does not say).
    pub async fn persona(&self, account: &SteamAccountRef) -> Option<String> {
        let token = self.access_token(account).await.ok()?;
        let req = WebRequest::get(PLAYER_SUMMARIES)
            .field("access_token", token)
            .field("steamids", account.steam_id.as_str());
        let resp = self.api.call(req).await.ok()?;
        let Ok(Answer::Ok(r)) = web::classify(&resp, "GetPlayerSummaries") else {
            return None;
        };
        let players = r.get("players")?.as_array()?;
        let p = players.iter().find(|p| {
            p.get("steamid").and_then(|s| s.as_str()) == Some(account.steam_id.as_str())
        })?;
        let name = p.get("personaname")?.as_str()?.trim();
        (!name.is_empty() && !name.contains('\n')).then(|| name.chars().take(64).collect())
    }
}

#[async_trait]
impl SteamAuth for WebAuth {
    async fn begin_qr(&self) -> Result<QrChallenge, CoreError> {
        Ok(self.begin().await?.0)
    }

    async fn poll(&self, c: &QrChallenge) -> Result<AuthPoll, CoreError> {
        let (client_id, request_id) = {
            let s = lock(&self.sessions);
            match s.get(&c.client_id) {
                Some(sess) if sess.request_id.expose() == c.request_id.expose() => {
                    (sess.client_id.clone(), sess.request_id.clone())
                }
                _ => {
                    return Ok(AuthPoll::Failed {
                        reason: "this sign-in was not started here".into(),
                    });
                }
            }
        };
        let req = WebRequest::post(POLL)
            .field("client_id", client_id)
            .field("request_id", request_id);
        let resp = self.api.call(req).await?;
        let r = match web::classify(&resp, "PollAuthSessionStatus")? {
            Answer::Ok(r) => r,
            Answer::EResult(e) if eresult::is_transient(e) => {
                return Err(
                    CoreError::network("Steam could not check the sign-in; retrying")
                        .with_detail(format!("eresult {e}")),
                );
            }
            Answer::EResult(e) => {
                self.cancel(c);
                let reason = match e {
                    eresult::FILE_NOT_FOUND | eresult::EXPIRED => {
                        "the QR code expired or was declined on the phone"
                    }
                    eresult::ACCESS_DENIED => "the sign-in was declined",
                    _ => "Steam ended the sign-in",
                };
                return Ok(AuthPoll::Failed {
                    reason: format!("{reason} (eresult {e})"),
                });
            }
        };
        if let Some(new_id) = str_field(&r, "new_client_id")
            && let Some(sess) = lock(&self.sessions).get_mut(&c.client_id)
        {
            sess.client_id = new_id;
        }
        if let Some(refresh) = str_field(&r, "refresh_token") {
            let refresh = Secret::new(refresh);
            let access = str_field(&r, "access_token").map(Secret::new);
            let sub = jwt::claims(refresh.expose())
                .and_then(|c| c.sub)
                .or_else(|| access.as_ref().and_then(|a| jwt::claims(a.expose())?.sub));
            let steam_id = sub
                .and_then(|s| SteamId::new(s).ok())
                .ok_or_else(|| CoreError::internal("Steam's sign-in token names no account"))?;
            let secrets = self.secrets.clone();
            let token_key = self.key(&steam_id);
            let name_key = login_name_key(&steam_id, self.scope.as_deref());
            let name = str_field(&r, "account_name").map(Secret::new);
            let stored = refresh.clone();
            off_thread(move || {
                secrets.put(&token_key, &stored)?;
                match name {
                    Some(n) => secrets.put(&name_key, &n),
                    None => Ok(()),
                }
            })
            .await?;
            if let Some(a) = access {
                self.cache_access(steam_id.as_str(), a);
            }
            self.cancel(c);
            return Ok(AuthPoll::Approved {
                account: SteamAccountRef { steam_id },
                refresh_token: refresh,
            });
        }
        if let Some(url) = str_field(&r, "new_challenge_url") {
            return Ok(AuthPoll::NewChallenge { challenge_url: url });
        }
        Ok(AuthPoll::Pending)
    }

    /// The access token cached at approval; see the module docs for why nothing else may fill
    /// the cache.
    async fn access_token(&self, account: &SteamAccountRef) -> Result<Secret<String>, CoreError> {
        match lock(&self.access).get(account.steam_id.as_str()) {
            Some(t)
                if t.exp
                    .is_none_or(|exp| exp > now_unix() + ACCESS_TOKEN_MARGIN_S) =>
            {
                Ok(t.token.clone())
            }
            _ => Err(CoreError::unsupported(NO_ACCESS_TOKEN)),
        }
    }
}

/// Runs a blocking `SecretStore` call (or any blocking closure) on tokio's blocking pool, so a
/// Keychain dialog or the helper's deadline never holds an async worker thread.
pub async fn off_thread<T, F>(f: F) -> Result<T, CoreError>
where
    F: FnOnce() -> Result<T, CoreError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        CoreError::internal("a Keychain call did not complete").with_detail(e.to_string())
    })?
}

/// A poll interval as a `Duration`.
pub fn interval(c: &QrChallenge) -> std::time::Duration {
    std::time::Duration::from_millis(c.interval.0.max(1))
}

#[cfg(test)]
mod tests;
