//! The two `SecretStore` backends (ARCHITECTURE §12.1, §23):
//!
//! - [`KeychainStore`]: the Keychain in-process (`wtm_sys::keychain`), for release builds;
//! - [`KeyHelperStore`]: the frozen-source `wtm-keyhelper` subprocess, for dev builds, so a
//!   `cargo build` never triggers a Keychain prompt (the item's ACL trusts the helper's stable
//!   cdhash, never the dev core's).
//!
//! The secret crosses the helper boundary only through a pipe (stdin for `put`, stdout for
//! `get`): never argv, never the environment, never a file (hard rule 9). The helper runs with
//! a cleared environment and a deadline; a Keychain dialog it raises is the user's to answer.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use wtm_model::{CoreError, Secret, SecretKey, SecretStore};

/// What Keychain Access shows for the item (in-process, release builds; `wtm-keyhelper` keeps
/// its own frozen label for the dev items).
pub const ITEM_LABEL: &str = "jmac Steam sign-in";

fn denied() -> CoreError {
    CoreError::needs_user_action(
        "Keychain access to the Steam sign-in was denied; allow it, or sign in again",
    )
}

/// The Keychain, in this process.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeychainStore;

impl KeychainStore {
    pub fn new() -> KeychainStore {
        KeychainStore
    }
}

fn keychain_err(e: wtm_sys::keychain::KeychainError) -> CoreError {
    if e.is_denied() {
        denied().with_detail(e.to_string())
    } else {
        CoreError::internal("the Keychain refused the Steam sign-in item")
            .with_detail(e.to_string())
    }
}

impl SecretStore for KeychainStore {
    fn put(&self, k: &SecretKey, v: &Secret<String>) -> Result<(), CoreError> {
        wtm_sys::keychain::set_generic(&k.service, &k.account, ITEM_LABEL, v.expose().as_bytes())
            .map_err(keychain_err)
    }

    fn get(&self, k: &SecretKey) -> Result<Option<Secret<String>>, CoreError> {
        match wtm_sys::keychain::get_generic(&k.service, &k.account).map_err(keychain_err)? {
            None => Ok(None),
            Some(b) => String::from_utf8(b)
                .map(|s| Some(Secret::new(s)))
                .map_err(|_| CoreError::integrity("the stored Steam sign-in is not text")),
        }
    }

    fn delete(&self, k: &SecretKey) -> Result<(), CoreError> {
        wtm_sys::keychain::delete_generic(&k.service, &k.account)
            .map(|_| ())
            .map_err(keychain_err)
    }
}

/// `wtm-keyhelper`'s exit codes (its `main.rs` documents the protocol).
mod exit {
    pub const OK: i32 = 0;
    pub const NOT_FOUND: i32 = 1;
    pub const DENIED: i32 = 4;
}

/// The Keychain through `wtm-keyhelper`.
#[derive(Debug, Clone)]
pub struct KeyHelperStore {
    exe: PathBuf,
    deadline: Duration,
}

impl KeyHelperStore {
    /// How long one helper call may take. A Keychain dialog the user has to answer counts, so it
    /// is generous; a hang beyond it is killed.
    pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(120);

    pub fn new(exe: impl Into<PathBuf>) -> KeyHelperStore {
        KeyHelperStore {
            exe: exe.into(),
            deadline: Self::DEFAULT_DEADLINE,
        }
    }

    /// `$DEV/bin/wtm-keyhelper`, where `cargo xtask keyhelper` installs it.
    pub fn in_dev_dir(dev: &Path) -> KeyHelperStore {
        KeyHelperStore::new(dev.join("bin").join("wtm-keyhelper"))
    }

    pub fn with_deadline(mut self, d: Duration) -> KeyHelperStore {
        self.deadline = d;
        self
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    /// Runs the helper; returns (exit code, stdout). stderr only ever carries an OSStatus.
    fn run(
        &self,
        verb: &str,
        k: &SecretKey,
        stdin: Option<&[u8]>,
    ) -> Result<(i32, Vec<u8>), CoreError> {
        if !self.exe.is_file() {
            return Err(CoreError::needs_user_action(
                "The Keychain helper is missing from this copy of jmac",
            )
            .with_detail(format!(
                "missing {}; in development, run `cargo xtask keyhelper`",
                self.exe.display()
            )));
        }
        let mut child = Command::new(&self.exe)
            .args([verb, k.service.as_str(), k.account.as_str()])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir("/")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                CoreError::internal("cannot start the Keychain helper").with_detail(e.to_string())
            })?;
        if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // The helper reads at most 64 KiB, far more than a token; a write error surfaces as
            // its exit code.
            let _ = pipe.write_all(data);
        }
        let mut out_pipe = child.stdout.take();
        let mut err_pipe = child.stderr.take();
        let out = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(p) = out_pipe.as_mut() {
                let _ = p.take(1 << 20).read_to_end(&mut b);
            }
            b
        });
        let err = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(p) = err_pipe.as_mut() {
                let _ = p.take(4096).read_to_string(&mut s);
            }
            s
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if start.elapsed() >= self.deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CoreError::timeout(format!(
                        "the Keychain helper did not answer within {} s",
                        self.deadline.as_secs()
                    )));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    let _ = child.kill();
                    return Err(CoreError::internal("cannot wait for the Keychain helper")
                        .with_detail(e.to_string()));
                }
            }
        };
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        let code = status.code().unwrap_or(-1);
        if code == exit::DENIED {
            return Err(denied().with_detail(stderr.trim().to_owned()));
        }
        if code != exit::OK && code != exit::NOT_FOUND {
            return Err(
                CoreError::internal(format!("the Keychain helper failed ({verb})"))
                    .with_detail(format!("exit {code}: {}", stderr.trim())),
            );
        }
        Ok((code, stdout))
    }
}

impl SecretStore for KeyHelperStore {
    fn put(&self, k: &SecretKey, v: &Secret<String>) -> Result<(), CoreError> {
        match self.run("put", k, Some(v.expose().as_bytes()))? {
            (exit::OK, _) => Ok(()),
            (code, _) => Err(
                CoreError::internal("the Keychain helper could not store the item")
                    .with_detail(format!("exit {code}")),
            ),
        }
    }

    fn get(&self, k: &SecretKey) -> Result<Option<Secret<String>>, CoreError> {
        match self.run("get", k, None)? {
            (exit::NOT_FOUND, _) => Ok(None),
            (_, bytes) => String::from_utf8(bytes)
                .map(|s| Some(Secret::new(s)))
                .map_err(|_| CoreError::integrity("the stored Steam sign-in is not text")),
        }
    }

    fn delete(&self, k: &SecretKey) -> Result<(), CoreError> {
        self.run("delete", k, None).map(|_| ())
    }
}
