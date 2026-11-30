//! The pinned winetricks the host runs for `WineTool::Winetricks` (ARCHITECTURE §14, M4 contracts
//! C8, C12; WP-4.3 pins the script and pre-fetches the payloads).
//!
//! **No download.** winetricks fetches a missing payload from its own URLs, outside the catalog's
//! pins (hard rule 3). So before the script starts, every file the allowlist pins for each verb
//! must already be in winetricks' cache (`W_CACHE/<verb>/<name>`) with its sha256; a verb that is
//! not on the allowlist is refused. WP-4.3 puts the payloads there through `wtm-fetch`'s verify
//! path.
//!
//! **SIP.** winetricks is a `/bin/sh` script, run as `/bin/sh <script>` ([`SHELL`]: the store's
//! copy has no exec bit), and SIP strips `DYLD_*` when `/bin/sh` starts, so
//! the runtime's `wine` and `wineserver` it runs would miss `DYLD_FALLBACK_LIBRARY_PATH`
//! (contract-changes "WP-1.2" item 6, measured in parked WP-4.3 item 6). The host therefore
//! points `WINE` and `WINESERVER` at argv0 links to `wtm-dyld-exec` (crate `wtm-dyld-exec`, C12)
//! named `wine` and `wineserver` ([`EXEC_LINKS`] under the cache): the wrapper is not SIP
//! protected, copies `WTM_DYLD_FALLBACK_LIBRARY_PATH` into `DYLD_FALLBACK_LIBRARY_PATH` and execs
//! the runtime's binary of its argv0's name from `WTM_WINE_BIN`. `WINE_BIN`/`WINESERVER_BIN` name
//! the real binaries (winetricks' own hook for wrappers, used for its arch probe).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wtm_model::{ArtifactId, CoreError, Digest, PlanError};

/// The directory under [`WinetricksTool::cache`] that holds the argv0 links to the wrapper.
pub const EXEC_LINKS: &str = ".wtm-exec";

/// The names the wrapper is reached by (each a link to it in [`EXEC_LINKS`]).
pub const LINKED: [&str; 2] = ["wine", "wineserver"];

/// What runs the script (`/bin/sh <script> -q <verbs…>`): the store installs a component's files
/// read-only with no exec bit, so the script is never exec'd itself.
pub const SHELL: &str = "/bin/sh";

/// One payload a verb needs, pinned in `catalog/components.toml` (`format = "file"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedFile {
    /// The `components.toml` artifact (named when it is missing, so it can be fetched).
    pub artifact: ArtifactId,
    /// The file name winetricks looks for in `W_CACHE/<verb>/`.
    pub name: String,
    pub sha256: Digest,
}

/// The pinned winetricks, as `SupervisorConfig::winetricks`'s provider yields it at each run (the
/// core's yields one once the winetricks component is installed and the wrapper is there, C7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinetricksTool {
    /// The pinned script (the component's `entry`).
    pub script: PathBuf,
    /// `wtm-dyld-exec`, beside the running binary (it runs in place, C12).
    pub wrapper: PathBuf,
    /// winetricks' cache, `W_CACHE` (`$DATA/cache/winetricks`; never `$HOME/.cache`).
    pub cache: PathBuf,
    /// The allowlist: each verb of `catalog/winetricks.toml` and the files it needs in `cache`.
    pub payloads: BTreeMap<String, Vec<PinnedFile>>,
}

impl WinetricksTool {
    /// Where the payload `f` of `verb` must be: `W_CACHE/<verb>/<name>`.
    pub fn cached(&self, verb: &str, f: &PinnedFile) -> PathBuf {
        self.cache.join(verb).join(&f.name)
    }

    /// The directory of the argv0 links ([`EXEC_LINKS`]).
    pub fn links(&self) -> PathBuf {
        self.cache.join(EXEC_LINKS)
    }

    /// Refuses before anything starts: no verb (`InvalidInput`), a verb off the allowlist
    /// (`Unsupported`), or a pinned payload missing from the cache or with another sha256
    /// (`ArtifactMissing`, which names the artifact to fetch).
    pub fn check(&self, verbs: &[String]) -> Result<(), CoreError> {
        if verbs.is_empty() {
            return Err(CoreError::invalid_input("winetricks: no verb to run"));
        }
        for verb in verbs {
            let files = self.payloads.get(verb).ok_or_else(|| {
                CoreError::unsupported(format!(
                    "winetricks verb {verb} is not on the allowlist (catalog/winetricks.toml)"
                ))
            })?;
            for f in files {
                let p = self.cached(verb, f);
                let ok = matches!(
                    wtm_store::tree::sha256_file(&p),
                    Ok((d, _)) if d == f.sha256
                );
                if !ok {
                    return Err(
                        CoreError::from(PlanError::ArtifactMissing(f.artifact.clone()))
                            .with_detail(format!(
                                "winetricks {verb} needs {} in its cache with sha256 {}",
                                f.name, f.sha256
                            )),
                    );
                }
            }
        }
        Ok(())
    }

    /// Makes (or keeps) the argv0 links `wine` and `wineserver` → the wrapper; returns their
    /// directory.
    pub fn ensure_links(&self) -> Result<PathBuf, CoreError> {
        let dir = self.links();
        let io = |what: &str, p: &Path, e: std::io::Error| {
            CoreError::internal(format!("winetricks: {what} {}: {e}", p.display()))
        };
        std::fs::create_dir_all(&dir).map_err(|e| io("create", &dir, e))?;
        for name in LINKED {
            let link = dir.join(name);
            if std::fs::read_link(&link).is_ok_and(|t| t == self.wrapper) {
                continue;
            }
            match std::fs::remove_file(&link) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io("replace", &link, e)),
            }
            std::os::unix::fs::symlink(&self.wrapper, &link).map_err(|e| io("link", &link, e))?;
        }
        Ok(dir)
    }
}
