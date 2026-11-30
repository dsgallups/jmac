//! `SteamAuth` contract (ARCHITECTURE §12.2 step 2): QR only, tokens never printed.

use super::assert_kind;
use std::sync::Arc;
use wtm_model::*;

/// What the `steam_auth` cases need.
pub trait SteamAuthHarness {
    fn auth(&self) -> Arc<dyn SteamAuth>;
    /// The account a completed QR flow signs in.
    fn approving_account(&self) -> SteamAccountRef;
    /// An account that never signed in.
    fn stranger(&self) -> SteamAccountRef;
    /// How many polls a QR flow may take before the case gives up.
    fn max_polls(&self) -> usize {
        20
    }
}

pub const CASES: &[&str] = &[
    "qr_challenge_is_well_formed",
    "polling_reaches_approval_without_printing_tokens",
    "access_token_after_approval",
    "access_token_without_approval_is_unsupported",
    "unknown_challenge_never_approves",
];

async fn approve<H: SteamAuthHarness>(h: &H) -> (SteamAccountRef, Secret<String>) {
    let auth = h.auth();
    let c = auth
        .begin_qr()
        .await
        .unwrap_or_else(|e| panic!("begin_qr: {e:?}"));
    for _ in 0..h.max_polls() {
        match auth
            .poll(&c)
            .await
            .unwrap_or_else(|e| panic!("poll: {e:?}"))
        {
            AuthPoll::Pending | AuthPoll::NewChallenge { .. } => continue,
            AuthPoll::Approved {
                account,
                refresh_token,
            } => return (account, refresh_token),
            AuthPoll::Failed { reason } => panic!("the QR flow failed: {reason}"),
        }
    }
    panic!("no approval within {} polls", h.max_polls());
}

/// A challenge has an https URL, a client id, a positive interval and a redacted request id.
pub async fn qr_challenge_is_well_formed<H: SteamAuthHarness>(h: &H) {
    let c = h
        .auth()
        .begin_qr()
        .await
        .unwrap_or_else(|e| panic!("begin_qr: {e:?}"));
    assert!(
        c.challenge_url.starts_with("https://"),
        "{}",
        c.challenge_url
    );
    assert!(!c.client_id.is_empty());
    assert!(c.interval.0 > 0);
    assert_eq!(format!("{:?}", c.request_id), REDACTED);
}

/// Polling reaches `Approved` for the harness account; no `Debug` output shows the token.
pub async fn polling_reaches_approval_without_printing_tokens<H: SteamAuthHarness>(h: &H) {
    let (account, token) = approve(h).await;
    assert_eq!(account, h.approving_account());
    assert!(!token.expose().is_empty());
    let shown = format!(
        "{:?}",
        AuthPoll::Approved {
            account,
            refresh_token: token.clone()
        }
    );
    assert!(!shown.contains(token.expose().as_str()), "{shown}");
}

/// After approval the account gets access tokens, which print as `<redacted>`.
pub async fn access_token_after_approval<H: SteamAuthHarness>(h: &H) {
    let (account, _) = approve(h).await;
    let t = h
        .auth()
        .access_token(&account)
        .await
        .unwrap_or_else(|e| panic!("access_token: {e:?}"));
    assert!(!t.expose().is_empty());
    assert_eq!(format!("{t:?}"), REDACTED);
    assert_eq!(format!("{t}"), REDACTED);
}

/// An access token exists only where an approval left one, so an account without one gets
/// `Unsupported`: never a token, and never `NeedsUserAction`, because a sign-in made in an earlier
/// process is fine. The CM logon is what asks for a missing sign-in.
pub async fn access_token_without_approval_is_unsupported<H: SteamAuthHarness>(h: &H) {
    assert_kind(
        h.auth().access_token(&h.stranger()).await,
        ErrorKind::Unsupported,
    );
}

/// Polling a challenge this implementation never issued never approves.
pub async fn unknown_challenge_never_approves<H: SteamAuthHarness>(h: &H) {
    let forged = QrChallenge {
        challenge_url: "https://s.team/q/1/forged".into(),
        client_id: "999999999".into(),
        request_id: Secret::new("forged".into()),
        interval: Millis(50),
    };
    if let Ok(AuthPoll::Approved { .. }) = h.auth().poll(&forged).await {
        panic!("a forged challenge was approved");
    }
}
