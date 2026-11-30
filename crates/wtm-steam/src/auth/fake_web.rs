//! A scripted Steam Web API for tests: `IAuthenticationService` (QR begin/poll, access tokens)
//! and `IPlayerService/GetOwnedGames`, with Steam's answer shapes [M S03 Q3] and its error forms
//! (HTML 401, `x-eresult`). Test-only; tokens are fake JWTs.

use super::jwt::base64url_encode;
use super::web::{WebApi, WebRequest, WebResponse};
use super::{BEGIN_QR, PLAYER_SUMMARIES, POLL};
use crate::library::OWNED_GAMES;
use async_trait::async_trait;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;
use wtm_model::CoreError;

/// A fake JWT whose payload is `claims`.
pub(crate) fn jwt(claims: serde_json::Value) -> String {
    format!(
        "{}.{}.{}",
        base64url_encode(br#"{"typ":"JWT","alg":"EdDSA"}"#),
        base64url_encode(claims.to_string().as_bytes()),
        base64url_encode(b"signature")
    )
}

pub(crate) fn html_401() -> WebResponse {
    WebResponse {
        status: 401,
        content_type: Some("text/html; charset=UTF-8".into()),
        eresult: None,
        body: b"<html><head><title>Unauthorized</title></head><body><h1>Unauthorized</h1>Access is denied. Retrying will not help. Please verify your <pre>key=</pre> parameter.</body></html>".to_vec(),
    }
}

pub(crate) fn eresult(e: i32) -> WebResponse {
    WebResponse {
        status: 200,
        content_type: Some("application/json; charset=utf-8".into()),
        eresult: Some(e),
        body: br#"{"response":{}}"#.to_vec(),
    }
}

#[derive(Default)]
struct State {
    next_client: u64,
    /// client id (current) → (request id, polls so far, original client id)
    sessions: HashMap<String, (String, u32, String)>,
    access: BTreeSet<String>,
    serial: u32,
}

/// The fake Steam.
pub(crate) struct FakeSteamWeb {
    pub steam_id: String,
    /// Polls answered `{}` before the approval.
    pub approve_after: u32,
    /// At this poll, rotate the QR (`new_challenge_url` + `new_client_id`).
    pub rotate_at: Option<u32>,
    /// Include an access token in the approval.
    pub access_in_poll: bool,
    pub games: serde_json::Value,
    pub requests: Mutex<Vec<WebRequest>>,
    /// Answers returned before the simulation, in order.
    pub script: Mutex<VecDeque<WebResponse>>,
    state: Mutex<State>,
}

impl FakeSteamWeb {
    pub(crate) fn new(steam_id: &str) -> FakeSteamWeb {
        FakeSteamWeb {
            steam_id: steam_id.to_owned(),
            approve_after: 2,
            rotate_at: None,
            access_in_poll: true,
            games: serde_json::json!({
                "game_count": 2,
                "games": [
                    {"appid": 588430, "name": "Fallout Shelter", "playtime_forever": 12, "rtime_last_played": 1790000000},
                    {"appid": 1325200, "name": "Nikoderiko", "playtime_forever": 0, "rtime_last_played": 0}
                ]
            }),
            requests: Mutex::new(Vec::new()),
            script: Mutex::new(VecDeque::new()),
            state: Mutex::new(State::default()),
        }
    }

    pub(crate) fn push(&self, r: WebResponse) {
        self.script
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(r);
    }

    pub(crate) fn requests(&self) -> Vec<WebRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// A refresh token as an earlier sign-in left it in the Keychain.
    pub(crate) fn known_refresh(&self) -> String {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.serial += 1;
        jwt(serde_json::json!({"sub": self.steam_id, "aud": ["client", "web"], "n": st.serial}))
    }

    fn access_token(&self, st: &mut State) -> String {
        st.serial += 1;
        let t = jwt(
            serde_json::json!({"sub": self.steam_id, "aud": ["web"], "exp": 4_000_000_000u64, "n": st.serial}),
        );
        st.access.insert(t.clone());
        t
    }
}

#[async_trait]
impl WebApi for FakeSteamWeb {
    async fn call(&self, r: WebRequest) -> Result<WebResponse, CoreError> {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(r.clone());
        if let Some(s) = self
            .script
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
        {
            return Ok(s);
        }
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let path = r.path.as_str();
        let resp = if path == BEGIN_QR {
            st.next_client += 1;
            let id = format!("1000000000000000{:03}", st.next_client);
            let req = format!("cmVxdWVzdC0{:04}", st.next_client);
            st.sessions.insert(id.clone(), (req.clone(), 0, id.clone()));
            WebResponse::json(serde_json::json!({"response": {
                "client_id": id, "challenge_url": format!("https://s.team/q/1/{}", st.next_client),
                "request_id": req, "interval": 5,
                "allowed_confirmations": [{"confirmation_type": 4}, {"confirmation_type": 3}],
                "version": 1
            }}))
        } else if path == POLL {
            let (Some(cid), Some(rid)) = (r.get_field("client_id"), r.get_field("request_id"))
            else {
                return Ok(eresult(8));
            };
            let Some((req, polls, orig)) = st.sessions.get(cid).cloned() else {
                return Ok(eresult(9));
            };
            if req != rid {
                return Ok(eresult(9));
            }
            let polls = polls + 1;
            st.sessions
                .insert(cid.to_owned(), (req.clone(), polls, orig.clone()));
            if Some(polls) == self.rotate_at {
                let new_id = format!("{cid}9");
                st.sessions.remove(cid);
                st.sessions.insert(new_id.clone(), (req, polls, orig));
                WebResponse::json(serde_json::json!({"response": {
                    "new_challenge_url": format!("https://s.team/q/1/rotated-{polls}"),
                    "new_client_id": new_id
                }}))
            } else if polls > self.approve_after {
                st.sessions.remove(cid);
                st.serial += 1;
                let refresh = jwt(
                    serde_json::json!({"sub": self.steam_id, "aud": ["client", "web"], "n": st.serial}),
                );
                let mut resp = serde_json::json!({
                    "refresh_token": refresh, "account_name": "secret-login-name",
                    "had_remote_interaction": true
                });
                if self.access_in_poll {
                    resp["access_token"] = serde_json::Value::String(self.access_token(&mut st));
                }
                WebResponse::json(serde_json::json!({ "response": resp }))
            } else {
                WebResponse::json(
                    serde_json::json!({"response": {"had_remote_interaction": polls > 1}}),
                )
            }
        } else if path == OWNED_GAMES {
            match r.get_field("access_token") {
                Some(t)
                    if st.access.contains(t)
                        && r.get_field("steamid") == Some(self.steam_id.as_str()) =>
                {
                    WebResponse::json(serde_json::json!({ "response": self.games }))
                }
                _ => html_401(),
            }
        } else if path == PLAYER_SUMMARIES {
            match r.get_field("access_token") {
                Some(t) if st.access.contains(t) => {
                    WebResponse::json(serde_json::json!({"response": {"players": [
                        {"steamid": self.steam_id, "personaname": "Fake Player"}
                    ]}}))
                }
                _ => html_401(),
            }
        } else {
            WebResponse {
                status: 404,
                content_type: Some("text/html".into()),
                eresult: None,
                body: b"<html>Not Found</html>".to_vec(),
            }
        };
        Ok(resp)
    }
}
