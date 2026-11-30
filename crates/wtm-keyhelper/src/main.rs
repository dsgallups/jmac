//! wtm-keyhelper: std-only Keychain helper with a frozen source, so its cdhash and the item ACL stay stable.
//!
//! Owner: Team Steam (WP-1.8a) (docs/MILESTONES.md). Created empty by WP-0.1.
//!
//! FROZEN SOURCE (ARCHITECTURE §12.1 "Keychain access in development"). Every `cargo build`
//! changes the dev core's cdhash, and an ad-hoc binary is trusted by an item's ACL by cdhash, so
//! dev builds reach the Keychain only through this helper. It is rebuilt by
//! `cargo xtask keyhelper` into `$DEV/bin/wtm-keyhelper` only when this crate's source hash
//! changes; the user answers "Always Allow" once per rebuild. Edit it only on purpose.
//!
//! Protocol (`wtm_steam::auth::KeyHelperStore` is the client; the secret never travels in argv,
//! the environment or a file):
//!
//! ```text
//! wtm-keyhelper get    <service> <account>   secret on stdout (raw bytes)  exit 0, or 1 = no item
//! wtm-keyhelper put    <service> <account>   secret on stdin (raw bytes)   exit 0
//! wtm-keyhelper delete <service> <account>                                exit 0, or 1 = no item
//! wtm-keyhelper protocol                     prints "wtm-keyhelper protocol 1"
//! exit 2 = usage or refused input; 3 = Keychain error (OSStatus on stderr); 4 = access denied
//! ```
//!
//! Only services under `io.github.dsgallups.wintomac.` are accepted, so the helper cannot be
//! pointed at anyone else's items.
#![deny(unsafe_code)]

// The single module allowed to use `unsafe` in this crate.
#[allow(unsafe_code)]
mod ffi;

use std::io::{Read, Write};
use std::process::ExitCode;

const PROTOCOL: &str = "wtm-keyhelper protocol 1";
const SERVICE_PREFIX: &str = "io.github.dsgallups.wintomac.";
const LABEL: &str = "wintomac Steam sign-in";
const MAX_SECRET: usize = 64 * 1024;

const EXIT_OK: u8 = 0;
const EXIT_NOT_FOUND: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_KEYCHAIN: u8 = 3;
const EXIT_DENIED: u8 = 4;

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    Get { service: String, account: String },
    Put { service: String, account: String },
    Delete { service: String, account: String },
    Protocol,
}

fn valid_service(s: &str) -> bool {
    s.len() <= 200
        && s.strip_prefix(SERVICE_PREFIX).is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        })
}

fn valid_account(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

fn parse(args: &[String]) -> Result<Cmd, String> {
    match args {
        [p] if p == "protocol" => Ok(Cmd::Protocol),
        [verb, service, account] => {
            if !valid_service(service) {
                return Err(format!(
                    "refused service (must start with {SERVICE_PREFIX})"
                ));
            }
            if !valid_account(account) {
                return Err("refused account".into());
            }
            let (service, account) = (service.clone(), account.clone());
            match verb.as_str() {
                "get" => Ok(Cmd::Get { service, account }),
                "put" => Ok(Cmd::Put { service, account }),
                "delete" => Ok(Cmd::Delete { service, account }),
                _ => Err(format!("unknown command {verb:?}")),
            }
        }
        _ => Err("usage: wtm-keyhelper get|put|delete <service> <account> | protocol".into()),
    }
}

/// `errSecUserCanceled`, `errSecAuthFailed`, `errSecInteractionNotAllowed`.
fn denied(status: i32) -> bool {
    matches!(status, -128 | -25293 | -25308)
}

fn keychain_error(status: i32) -> ExitCode {
    eprintln!("keychain error {status}");
    ExitCode::from(if denied(status) {
        EXIT_DENIED
    } else {
        EXIT_KEYCHAIN
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("wtm-keyhelper: {e}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    match cmd {
        Cmd::Protocol => {
            println!("{PROTOCOL}");
            ExitCode::from(EXIT_OK)
        }
        Cmd::Get { service, account } => match ffi::get(&service, &account) {
            Ok(secret) => {
                let mut out = std::io::stdout().lock();
                if out.write_all(&secret).and_then(|()| out.flush()).is_err() {
                    return ExitCode::from(EXIT_KEYCHAIN);
                }
                ExitCode::from(EXIT_OK)
            }
            Err(ffi::NOT_FOUND) => ExitCode::from(EXIT_NOT_FOUND),
            Err(e) => keychain_error(e),
        },
        Cmd::Put { service, account } => {
            let mut secret = Vec::new();
            let read = std::io::stdin()
                .lock()
                .take(MAX_SECRET as u64 + 1)
                .read_to_end(&mut secret);
            if read.is_err() || secret.is_empty() || secret.len() > MAX_SECRET {
                eprintln!("wtm-keyhelper: the secret on stdin is empty, unreadable or too long");
                return ExitCode::from(EXIT_USAGE);
            }
            match ffi::put(&service, &account, LABEL, &secret) {
                Ok(()) => ExitCode::from(EXIT_OK),
                Err(e) => keychain_error(e),
            }
        }
        Cmd::Delete { service, account } => match ffi::delete(&service, &account) {
            Ok(()) => ExitCode::from(EXIT_OK),
            Err(ffi::NOT_FOUND) => ExitCode::from(EXIT_NOT_FOUND),
            Err(e) => keychain_error(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn secret_keyhelper_parses_the_protocol() {
        let svc = "io.github.dsgallups.wintomac.steam.dev-1a2b3c4d";
        assert_eq!(
            parse(&args(&["get", svc, "76561197960287930"])),
            Ok(Cmd::Get {
                service: svc.into(),
                account: "76561197960287930".into()
            })
        );
        assert!(matches!(
            parse(&args(&["put", svc, "1"])),
            Ok(Cmd::Put { .. })
        ));
        assert!(matches!(
            parse(&args(&["delete", svc, "1"])),
            Ok(Cmd::Delete { .. })
        ));
        assert_eq!(parse(&args(&["protocol"])), Ok(Cmd::Protocol));
    }

    #[test]
    fn secret_keyhelper_refuses_foreign_services_and_odd_accounts() {
        for bad in [
            &["get", "com.apple.account", "1"][..],
            &["get", "io.github.dsgallups.wintomac.", "1"],
            &["get", "io.github.dsgallups.wintomac.steam x", "1"],
            &["get", "io.github.dsgallups.wintomac.steam", ""],
            &["get", "io.github.dsgallups.wintomac.steam", "a/b"],
            &["copy", "io.github.dsgallups.wintomac.steam", "1"],
            &["get"],
            &[],
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn secret_keyhelper_maps_denials() {
        assert!(denied(-128) && denied(-25293) && denied(-25308));
        assert!(!denied(-25300));
    }
}
