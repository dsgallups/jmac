//! Secrets (ARCHITECTURE §3.3 "Logging", §17 "Credentials").
//!
//! `Secret<T>` prints `<redacted>` from `Debug` and `Display`, and deliberately implements neither
//! `Serialize` nor `Deserialize`: a token can reach a file, a log line or an IPC message only
//! through an explicit [`Secret::expose`] at the one place that needs the value (the Keychain
//! write, the HTTP header). Tokens never touch a plain file (CLAUDE.md hard rule 9).

use std::fmt;

/// What a secret is replaced with wherever it would be printed or serialised (`Secret<T>`, a
/// secret `EnvEntry`).
pub const REDACTED: &str = "<redacted>";

/// A value that must never be logged, printed or persisted in plain form.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub fn new(value: T) -> Secret<T> {
        Secret(value)
    }

    /// The one way to read the value. Call it only where the value leaves the process for its
    /// intended destination, never to log or format it.
    pub fn expose(&self) -> &T {
        &self.0
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Secret<T> {
        Secret(value)
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl<T> fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

/// A Keychain item address: service + account (§12.1). The production service is
/// `io.github.dsgallups.jmac.steam` (it follows the app's bundle id, WP-4.5.10); non-production
/// data roots use `io.github.dsgallups.wintomac.steam.dev-<sha8 of $DATA>` so scratch roots never
/// touch the dev token. The dev services keep the name from before the rename to jmac on purpose:
/// the dev token and its Keychain grant to the frozen-source `wtm-keyhelper` (which accepts only
/// services under `io.github.dsgallups.wintomac.`) survive it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SecretKey {
    pub service: String,
    pub account: String,
}

impl SecretKey {
    /// The production Keychain service for the Steam refresh token.
    pub const STEAM_SERVICE: &'static str = "io.github.dsgallups.jmac.steam";

    /// What a non-production data root's service starts with, before `.dev-<sha8>`: the name
    /// from before the rename to jmac, pinned so the dev token survives it ([`SecretKey`]). Spelled
    /// in parts so that no search-and-replace of the bundle id can move it by accident.
    pub const DEV_STEAM_SERVICE_BASE: &'static str =
        concat!("io.github.dsgallups.", "wintomac", ".steam");

    /// The Keychain service of a data root: [`SecretKey::STEAM_SERVICE`] for the production root
    /// (`scope` `None`), `<DEV_STEAM_SERVICE_BASE>.dev-<scope>` for any other.
    pub fn steam_service(scope: Option<&str>) -> String {
        match scope {
            None => Self::STEAM_SERVICE.to_owned(),
            Some(sha8) => format!("{}.dev-{sha8}", Self::DEV_STEAM_SERVICE_BASE),
        }
    }

    /// The Steam token key for `steam_id`. `data_root_sha8` is `None` for the production data
    /// root and the first 8 hex digits of the data root path's sha256 otherwise.
    pub fn steam_token(steam_id: &crate::SteamId, data_root_sha8: Option<&str>) -> SecretKey {
        let service = Self::steam_service(data_root_sha8);
        SecretKey {
            service,
            account: steam_id.as_str().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_print() {
        let s = Secret::new("eyJhbGciOi.refresh.token".to_owned());
        assert_eq!(format!("{s:?}"), "<redacted>");
        assert_eq!(format!("{s}"), "<redacted>");
        assert_eq!(format!("{:?}", Some(&s)), "Some(<redacted>)");
        assert_eq!(s.expose(), "eyJhbGciOi.refresh.token");
    }

    #[test]
    fn keychain_services() {
        let id = crate::SteamId::new("76561197960287930").unwrap();
        assert_eq!(
            SecretKey::steam_token(&id, None).service,
            "io.github.dsgallups.jmac.steam"
        );
        assert_eq!(
            SecretKey::steam_token(&id, Some("1a2b3c4d")).service,
            "io.github.dsgallups.wintomac.steam.dev-1a2b3c4d"
        );
    }

    /// WP-4.5.10: the rename to jmac moves the production service only. A non-production root's
    /// service is byte for byte what it was before the rename (so the dev token, and its grant to
    /// `wtm-keyhelper`, survive), and it stays under the one prefix `wtm-keyhelper` accepts.
    #[test]
    fn the_dev_keychain_service_is_byte_identical_to_before_the_rename() {
        let id = crate::SteamId::new("76561197960287930").unwrap();
        for sha8 in ["1a2b3c4d", "00000000", "ffffffff"] {
            let before = [
                b"io.github.dsgallups.wintomac.steam.dev-".as_slice(),
                sha8.as_bytes(),
            ]
            .concat();
            assert_eq!(
                SecretKey::steam_token(&id, Some(sha8)).service.as_bytes(),
                &before[..]
            );
            assert_eq!(SecretKey::steam_service(Some(sha8)).as_bytes(), &before[..]);
            assert!(
                SecretKey::steam_service(Some(sha8)).starts_with("io.github.dsgallups.wintomac.")
            );
        }
        assert_eq!(
            SecretKey::DEV_STEAM_SERVICE_BASE.as_bytes(),
            b"io.github.dsgallups.wintomac.steam"
        );
        assert_ne!(SecretKey::STEAM_SERVICE, SecretKey::DEV_STEAM_SERVICE_BASE);
    }
}
