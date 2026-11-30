//! wtm-steam: Steam auth, library, PICS, downloaders, acf, client host, package server
//! (ARCHITECTURE §12).
//!
//! Owner: Team Steam (WP-1.8a/b) (docs/MILESTONES.md). WP-1.8a owns the web side: `vdf`, `acf`,
//! `auth` (QR sign-in, access tokens, the `SecretStore` backends), `library`, `pics` and
//! `download`. WP-1.8b owns [`client`], [`pkgserver`] and [`health`]: the Windows Steam client in
//! the Steam prefix, the localhost package server that pins its build, and its health read from
//! files (ARCHITECTURE §9.6, §12.2 steps 9–12; interface `docs/design/interfaces/wtm-steam-client.md`).
//!
//! Hard rules that every module here keeps (CLAUDE.md 1 and 9): no password field and no login
//! automation; tokens live only in `Secret<String>` and the Keychain (never a plain file, never a
//! log line, never argv); the user's own Steam files (`config.vdf`, `local.vdf`,
//! `localconfig.vdf`, `userdata/`, token files) are never read.
#![forbid(unsafe_code)]

pub mod acf;
pub mod art;
pub mod auth;
pub mod client;
pub mod cloud;
pub mod download;
pub mod health;
pub mod installs;
pub mod library;
pub mod native;
pub mod pics;
pub mod pkgserver;
pub mod redist;
pub mod vdf;

pub use auth::{acct8, keychain_scope};
