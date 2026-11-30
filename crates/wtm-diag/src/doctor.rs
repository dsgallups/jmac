//! `wintomac doctor`: the checks of ARCHITECTURE §18, each with a defined next step.
//!
//! | id | What | Fail / warn |
//! |---|---|---|
//! | `macos` | build, version vs the 15.0 floor, `catalog/macos.toml` broken builds of installed runtimes, a canary run on this build and this artifact set (`canary_store`) | fail below the floor or on a broken build; warn if no canary ran on this build, if the installed artifacts changed since the last run (a runtime or renderer update or install), or if that run had unexpected verdicts |
//! | `rosetta` | Rosetta 2 installed, by the hardened probe of [`crate::rosetta`] (an x86_64 slice that runs; the runtime file only when no x86_64 program is left to try) | fail when missing (the message leads to the Install Rosetta flow); warn when the signals cannot tell |
//! | `apfs` | the data root's volume is APFS (§5 rule 7) | fail |
//! | `space` | free space on that volume | fail below the 5 GB reserve (§5), warn below 20 GB |
//! | `screen_lock` | locked or not (attended-lite checks need it unlocked) | never |
//! | `displays` | displays with refresh rates | warn if unreadable |
//! | `artifacts` | the store's installed trees (`wtm_store::Store::installed`): their verify state, and the fast integrity check (each tree's `tree.sha256` is the manifest its receipt names; the full check re-hashes every file, `artifacts verify --all`) | warn on a tree the last verify found broken or that fails the fast check; fail when the store is unreadable |
//! | `locks` | `$DEV/wine.lock`, `$DEV/gui.lock` (non-production): held, free or stale | warn when stale |
//! | `staging` | `staging/` leftovers (`Store::staging_entries`) | warn |
//! | `prefixes` | prefix and template dirs without `wintomac-prefix.toml` | warn |
//! | `leaks` | Wine processes under the roots that no live session claims (`leaks::find`) | warn (`doctor --leaks` then exits 1); fail if the probe fails |
//! | `windowserver` | `Clearing datagram buffer` floods in the last 10 min (`flood`) | warn |
//! | `lanes` | every installed runtime's providers are installed | fail if one is missing; warn with no runtime |
//! | `moltenvk_icd` | the installed MoltenVK ICD JSON exists and its `library_path` resolves | fail |
//! | `steam` | client state and sign-in (the local account record `steam status` reads; never the Keychain, see [`SteamFacts`]) | warn while neither is known |
//! | `sessions` | the last 5 sessions' outcomes (`outcome.json`) | never |
//!
//! Order: lane readiness first (what onboarding needs), then the environment, integrity,
//! processes, Steam and sessions. `--leaks` (the safety rules run it after every manual Wine
//! command) runs only `leaks` and `staging`, which take well under a second. A leak is a warning
//! in the report; `doctor --leaks` exits 1 on it (`docs/design/interfaces/cli.md`), so a plain
//! `doctor` does not fail because another worktree is running Wine right now.
//!
//! The artifact facts (`installed=`, `staging_leftovers=`, the lane and ICD checks) come from the
//! store (§5 rule 3: a tree counts once its receipt is committed), which the core opens for an
//! existing data root ([`Artifacts::from_store`]); a root without a store yet has nothing
//! installed, and `doctor` never creates one there. `doctor --reindex` is the store's
//! `reindex_artifacts` (§5 rule 1), run by the core before the checks.

use crate::canary_store;
use crate::flood;
use crate::leaks::{self, Claims, Leak};
use crate::probe::Probe;
use std::path::{Path, PathBuf};
use wtm_model::catalog::Catalog;
use wtm_model::{ArtifactId, Digest, MacVersion, OutcomeRecord};

/// The free-space reserve every writing job keeps (§5 "Storage").
pub const RESERVE_BYTES: u64 = 5 << 30;
/// Below this, `space` warns.
pub const LOW_SPACE_BYTES: u64 = 20 << 30;
/// How many sessions `sessions` lists (§18).
pub const LAST_SESSIONS: usize = 5;

/// A check's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

/// Every id a check can carry, in [`run`]'s order (`docs/design/interfaces/cli.md` "doctor"; the
/// core appends `data_root_depth`, WP-4.7). The app has copy and an action for each one that can
/// warn or fail (`app/src/lib/doctoractions.ts`; WP-4.5.2, G12).
pub const CHECK_IDS: [&str; 16] = [
    "lanes",
    "moltenvk_icd",
    "macos",
    "rosetta",
    "apfs",
    "space",
    "screen_lock",
    "displays",
    "artifacts",
    "locks",
    "prefixes",
    "leaks",
    "staging",
    "windowserver",
    "steam",
    "sessions",
];

/// One check.
///
/// `message` says what was found in plain words, for the app as well as the CLI; it never names a
/// CLI command (WP-4.5.2, G12). The CLI's next step, when there is one, is `hint`, which only the
/// CLI prints (after the message, as before).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub id: &'static str,
    pub status: Status,
    pub message: String,
    /// The CLI's next step (`run \`wintomac doctor --reindex\``), never shown by the app.
    pub hint: Option<String>,
}

impl Check {
    fn new(id: &'static str, status: Status, message: impl Into<String>) -> Check {
        Check {
            id,
            status,
            message: message.into(),
            hint: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Check {
        self.hint = Some(hint.into());
        self
    }

    /// The text the CLI prints (`check[i].message=`): the message, then the hint.
    pub fn cli_text(&self) -> String {
        match &self.hint {
            Some(h) => format!("{}; {h}", self.message.trim_end_matches('.')),
            None => self.message.clone(),
        }
    }
}

/// What the Steam side knows (filled by the core; never the token).
///
/// §18 asks for "token presence". `doctor` reports sign-in instead: the account record that
/// sign-in writes beside the token and sign-out deletes with it (`steam status`'s `signed_in=`).
/// Reading the token itself is a Keychain read, which can show a dialog (`SteamAuth::has_token`),
/// and `doctor` runs unattended after every Wine command (hard rule 9: agents never answer
/// Keychain prompts), so it never reads the Keychain (`interfaces/wtm-diag.md` "Deviations").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamFacts {
    /// `SteamClientState::key()`, if the client host is wired.
    pub client_state: Option<String>,
    /// Whether an account is signed in (its local record exists), if that could be read.
    pub signed_in: Option<bool>,
}

/// Where to look and what is live.
#[derive(Debug, Clone)]
pub struct Inputs<'a> {
    /// `$DATA`.
    pub data: &'a Path,
    /// What the store says, if this root has one (`None`: nothing installed yet; `Err`: the store
    /// could not be read).
    pub artifacts: Option<Result<Artifacts, String>>,
    /// The log root (sessions live under `<logs>/sessions`).
    pub logs: &'a Path,
    /// Leak roots: the data root, and `$DEV` outside production.
    pub roots: Vec<PathBuf>,
    /// `$DEV` (where the dev locks are), outside production only.
    pub dev: Option<PathBuf>,
    pub catalog: Option<&'a Catalog>,
    /// What live sessions hold.
    pub claims: Claims,
    pub steam: SteamFacts,
    /// `--leaks`: the process checks only.
    pub leaks_only: bool,
    /// The installed artifact set (`wtm_plan::hash::artifact_set_hash` of every installed
    /// receipt, hex), which the last canary run must have covered; `None` without a store.
    pub artifact_set: Option<String>,
}

/// The whole report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub checks: Vec<Check>,
    /// Committed artifacts (`receipt.toml`).
    pub installed: u32,
    pub leaks: Vec<Leak>,
    pub staging_leftovers: u32,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.status != Status::Fail)
    }
}

/// One installed artifact tree, as the store lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledTree {
    pub id: ArtifactId,
    pub dir: PathBuf,
    /// The last `artifacts verify` found damage (`IndexState::Broken`).
    pub broken: bool,
    /// The receipt's `tree.manifest_sha256`, for the fast check ([`fast_check`]; `None` skips it).
    pub manifest_sha256: Option<Digest>,
}

/// The fast integrity check of one tree (§18 "integrity: receipts vs trees", fast half): its
/// `tree.sha256` reads and is the manifest its receipt names. A few milliseconds per tree; the
/// full half re-hashes every file (`wintomac artifacts verify`). `None` when it holds.
pub fn fast_check(t: &InstalledTree) -> Option<String> {
    let want = t.manifest_sha256.as_ref()?;
    match wtm_store::TreeManifest::read(&t.dir) {
        Ok(m) if m.digest() == *want => None,
        Ok(_) => Some(format!(
            "{}: {} is not the manifest its receipt names",
            t.id,
            wtm_store::tree::MANIFEST
        )),
        Err(e) => Some(format!("{}: {e}", t.id)),
    }
}

/// The store's facts `doctor` reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Artifacts {
    /// `Store::installed()`, in its order.
    pub installed: Vec<InstalledTree>,
    /// Each installed receipt's artifact, in the same order (the core hashes them into
    /// [`Inputs::artifact_set`]).
    pub refs: Vec<wtm_model::ArtifactRef>,
    /// `Store::staging_entries()`.
    pub staging: u32,
}

impl Artifacts {
    /// Reads them from an open store (blocking: it reads every receipt and indexes a tree the
    /// database does not know yet, as `Store::installed` does).
    pub fn from_store(store: &wtm_store::Store) -> wtm_store::Result<Artifacts> {
        let all = store.installed()?;
        Ok(Artifacts {
            refs: all.iter().map(|i| i.receipt.artifact.clone()).collect(),
            installed: all
                .into_iter()
                .map(|i| InstalledTree {
                    id: i.receipt.artifact.id.clone(),
                    broken: i.state == wtm_store::IndexState::Broken,
                    manifest_sha256: Some(i.receipt.tree.manifest_sha256),
                    dir: i.dir,
                })
                .collect(),
            staging: store.staging_entries()?,
        })
    }
}

/// The outcomes of the last `n` sessions under `<logs>/sessions/<game>/<ts>/outcome.json`, newest
/// first, with the session's game or program name.
pub fn last_sessions(logs: &Path, n: usize) -> Vec<(String, OutcomeRecord)> {
    let mut found: Vec<(String, String, OutcomeRecord)> = Vec::new();
    for g in std::fs::read_dir(logs.join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let game = g.file_name().to_string_lossy().into_owned();
        for s in std::fs::read_dir(g.path()).into_iter().flatten().flatten() {
            let ts = s.file_name().to_string_lossy().into_owned();
            let Ok(text) = std::fs::read_to_string(s.path().join("outcome.json")) else {
                continue;
            };
            if let Ok(o) = serde_json::from_str::<OutcomeRecord>(&text) {
                found.push((ts, game.clone(), o));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(n).map(|(_, g, o)| (g, o)).collect()
}

fn gib(b: u64) -> String {
    format!("{:.1} GB", b as f64 / f64::from(1u32 << 30))
}

/// Runs the checks (blocking; every probe is bounded).
pub fn run(input: &Inputs<'_>, probe: &dyn Probe) -> Report {
    let mut checks = Vec::new();
    let (trees, staging_leftovers, store_error) = match &input.artifacts {
        Some(Ok(a)) => (a.installed.clone(), a.staging, None),
        Some(Err(e)) => (Vec::new(), 0, Some(e.clone())),
        // No store yet: nothing is installed; `staging/` is what is there (normally nothing).
        None => {
            let n = std::fs::read_dir(input.data.join("staging"))
                .map(|d| d.flatten().count())
                .unwrap_or(0);
            (Vec::new(), u32::try_from(n).unwrap_or(u32::MAX), None)
        }
    };
    let installed = u32::try_from(trees.len()).unwrap_or(u32::MAX);

    // processes
    let mut process_checks = Vec::new();
    let prefix_dirs = leaks::prefix_dirs(input.data);
    let found = leaks::find(probe, &input.roots, &prefix_dirs, &input.claims);
    let leaks = match found {
        Ok(l) => {
            if l.is_empty() {
                process_checks.push(Check::new("leaks", Status::Ok, "no leaked Wine process"));
            } else {
                let list: Vec<String> = l
                    .iter()
                    .map(|x| match &x.prefix {
                        Some(p) => format!("{} {} ({p})", x.process.pid, x.process.command),
                        None => format!("{} {}", x.process.pid, x.process.command),
                    })
                    .collect();
                process_checks.push(
                    Check::new(
                        "leaks",
                        Status::Warn,
                        format!(
                            "{} Wine process(es) no live session accounts for: {}",
                            l.len(),
                            list.join(", ")
                        ),
                    )
                    .hint("stop them with `jmac doctor --kill-leaks`"),
                );
            }
            l
        }
        Err(e) => {
            process_checks.push(Check::new(
                "leaks",
                Status::Fail,
                format!("the process probe failed: {e}"),
            ));
            Vec::new()
        }
    };
    process_checks.push(if staging_leftovers == 0 {
        Check::new("staging", Status::Ok, "no staging leftovers")
    } else {
        Check::new(
            "staging",
            Status::Warn,
            format!("{staging_leftovers} staging/ leftover(s); wiped at the next start"),
        )
    });
    if input.leaks_only {
        return Report {
            checks: process_checks,
            installed,
            leaks,
            staging_leftovers,
        };
    }

    // lane readiness
    checks.extend(lane_checks(input.catalog, &trees));

    // environment
    let build = match probe.macos() {
        Ok(m) => {
            let v: Option<MacVersion> = m.version.parse().ok();
            let broken: Vec<String> = input
                .catalog
                .map(|c| {
                    trees
                        .iter()
                        .map(|t| &t.id)
                        .filter_map(|id| {
                            c.macos
                                .broken(id, &m.build)
                                .map(|b| format!("{id}: {}", b.note))
                        })
                        .collect()
                })
                .unwrap_or_default();
            // `rerun`: the CLI's hint is "run the canaries" (the app's: Run Graphics Check).
            let (status, msg, rerun) = if v.is_some_and(|v| v < MacVersion::FLOOR) {
                (
                    Status::Fail,
                    format!("macOS {} ({}) is below the 15.0 floor", m.version, m.build),
                    false,
                )
            } else if !broken.is_empty() {
                (
                    Status::Fail,
                    format!(
                        "macOS {} ({}) is known broken for {}",
                        m.version,
                        m.build,
                        broken.join("; ")
                    ),
                    false,
                )
            } else {
                match canary_store::last(input.data) {
                    Some(last)
                        if last.macos_build == m.build
                            && input
                                .artifact_set
                                .as_ref()
                                .is_some_and(|set| *set != last.artifact_set) =>
                    {
                        (
                            Status::Warn,
                            format!(
                                "macOS {} ({}); the installed artifacts changed since the last \
                                 canary run (a runtime or renderer update or install)",
                                m.version, m.build
                            ),
                            true,
                        )
                    }
                    Some(last) if last.macos_build == m.build && last.unexpected > 0 => (
                        Status::Warn,
                        format!(
                            "macOS {} ({}); the last canary run on this build had {} unexpected \
                             verdict(s) of {}: see {}",
                            m.version, m.build, last.unexpected, last.total, last.report
                        ),
                        false,
                    ),
                    Some(last) if last.macos_build == m.build => (
                        Status::Ok,
                        format!(
                            "macOS {} ({}); canaries ran on this build and these artifacts \
                             ({} of {} passed, all as expected)",
                            m.version, m.build, last.passed, last.total
                        ),
                        false,
                    ),
                    _ if installed > 0 => (
                        Status::Warn,
                        format!(
                            "macOS {} ({}); no canary run on this build yet",
                            m.version, m.build
                        ),
                        true,
                    ),
                    _ => (
                        Status::Ok,
                        format!("macOS {} ({})", m.version, m.build),
                        false,
                    ),
                }
            };
            let check = Check::new("macos", status, msg);
            checks.push(if rerun {
                check.hint("run `jmac canary`")
            } else {
                check
            });
            Some(m.build)
        }
        Err(e) => {
            checks.push(Check::new(
                "macos",
                Status::Warn,
                format!("unreadable: {e}"),
            ));
            None
        }
    };
    let _ = build;
    // The hardened probe (`crate::rosetta`): a missing Rosetta fails and leads to the install
    // offer; an unreadable state warns.
    let rosetta = probe.rosetta();
    let mut check = Check::new(
        "rosetta",
        match rosetta.state {
            crate::rosetta::State::Installed | crate::rosetta::State::NotNeeded => Status::Ok,
            crate::rosetta::State::Missing => Status::Fail,
            crate::rosetta::State::Unknown => Status::Warn,
        },
        crate::rosetta::check_message(&rosetta),
    );
    check.hint = crate::rosetta::check_hint(&rosetta).map(str::to_owned);
    checks.push(check);
    checks.push(match probe.fs_type(input.data) {
        Ok(fs) if fs == "apfs" => Check::new("apfs", Status::Ok, "the data root is on APFS"),
        Ok(fs) => Check::new(
            "apfs",
            Status::Fail,
            format!("the data root is on {fs}; jmac needs APFS (clones)"),
        ),
        Err(e) => Check::new("apfs", Status::Warn, format!("unreadable: {e}")),
    });
    checks.push(match probe.free_bytes(input.data) {
        Ok(b) if b < RESERVE_BYTES => Check::new(
            "space",
            Status::Fail,
            format!("{} free, below the 5.0 GB reserve", gib(b)),
        ),
        Ok(b) if b < LOW_SPACE_BYTES => {
            Check::new("space", Status::Warn, format!("{} free (low)", gib(b)))
        }
        Ok(b) => Check::new("space", Status::Ok, format!("{} free", gib(b))),
        Err(e) => Check::new("space", Status::Warn, format!("unreadable: {e}")),
    });
    checks.push(match probe.screen_locked() {
        Ok(true) => Check::new(
            "screen_lock",
            Status::Ok,
            "locked (attended-lite checks need an unlocked screen)",
        ),
        Ok(false) => Check::new("screen_lock", Status::Ok, "unlocked"),
        Err(e) => Check::new("screen_lock", Status::Warn, format!("unreadable: {e}")),
    });
    checks.push(match probe.displays() {
        Ok(d) if d.is_empty() => Check::new("displays", Status::Warn, "no display reported"),
        Ok(d) => Check::new(
            "displays",
            Status::Ok,
            d.iter()
                .map(|x| {
                    format!(
                        "{} {}{}",
                        x.name,
                        x.resolution,
                        if x.main { " (main)" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
                .join("; "),
        ),
        Err(e) => Check::new("displays", Status::Warn, format!("unreadable: {e}")),
    });

    // integrity
    let broken: Vec<String> = trees
        .iter()
        .filter(|t| t.broken)
        .map(|t| t.id.to_string())
        .collect();
    let fast: Vec<String> = trees.iter().filter_map(fast_check).collect();
    checks.push(if let Some(e) = &store_error {
        Check::new(
            "artifacts",
            Status::Fail,
            format!("the artifact store is unreadable: {e}"),
        )
        .hint("run `jmac doctor --reindex`")
    } else if !broken.is_empty() {
        Check::new(
            "artifacts",
            Status::Warn,
            format!(
                "{installed} installed; the last verify found damage in {}",
                broken.join(", ")
            ),
        )
        .hint("run `jmac artifacts verify --all`, then reinstall what stays broken")
    } else if !fast.is_empty() {
        Check::new(
            "artifacts",
            Status::Warn,
            format!(
                "{installed} installed; the fast check failed for {}",
                fast.join("; ")
            ),
        )
        .hint("run `jmac artifacts verify --all`, then reinstall what it finds broken")
    } else if input.artifacts.is_none() {
        Check::new("artifacts", Status::Ok, "nothing installed yet")
    } else {
        Check::new(
            "artifacts",
            Status::Ok,
            format!("{installed} installed, none known broken, every tree passes the fast check"),
        )
    });
    if let Some(dev) = &input.dev {
        checks.push(locks_check(dev));
    }
    let mut no_meta = Vec::new();
    for root in ["prefixes", "templates"] {
        for e in std::fs::read_dir(input.data.join(root))
            .into_iter()
            .flatten()
            .flatten()
        {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() && !name.starts_with('.') && !p.join("wintomac-prefix.toml").is_file() {
                no_meta.push(format!("{root}/{name}"));
            }
        }
    }
    checks.push(if no_meta.is_empty() {
        Check::new(
            "prefixes",
            Status::Ok,
            "every prefix and template has its metadata",
        )
    } else {
        Check::new(
            "prefixes",
            Status::Warn,
            format!("without wintomac-prefix.toml: {}", no_meta.join(", ")),
        )
        .hint("run `jmac doctor --reindex`")
    });
    checks.append(&mut process_checks);
    checks.push(match probe.floods(flood::DOCTOR_LOOKBACK) {
        Ok(f) if f.is_empty() => Check::new(
            "windowserver",
            Status::Ok,
            "no Clearing datagram buffer flood in the last 10 min",
        ),
        Ok(f) => Check::new(
            "windowserver",
            Status::Warn,
            f.iter()
                .map(|x| {
                    format!(
                        "flood for cid {}: {} lines from {}",
                        x.cid, x.lines, x.first
                    )
                })
                .collect::<Vec<_>>()
                .join("; "),
        ),
        Err(e) => Check::new("windowserver", Status::Warn, format!("unreadable: {e}")),
    });

    // Steam
    checks.push(match (&input.steam.client_state, input.steam.signed_in) {
        (None, None) => Check::new(
            "steam",
            Status::Warn,
            "neither the Steam client host nor the account record is readable in this build",
        ),
        (state, signed_in) => Check::new(
            "steam",
            Status::Ok,
            format!(
                "client {}; {} (the token is never read here: a Keychain read can show a \
                     dialog)",
                state.as_deref().unwrap_or("host not wired in this build"),
                match signed_in {
                    Some(true) => "signed in",
                    Some(false) => "not signed in",
                    None => "sign-in unknown",
                }
            ),
        ),
    });

    // sessions
    let last = last_sessions(input.logs, LAST_SESSIONS);
    checks.push(if last.is_empty() {
        Check::new("sessions", Status::Ok, "no session yet")
    } else {
        Check::new(
            "sessions",
            Status::Ok,
            last.iter()
                .map(|(g, o)| format!("{g}: {} ({} ms)", o.outcome.key(), o.elapsed_ms.0))
                .collect::<Vec<_>>()
                .join("; "),
        )
    });
    Report {
        checks,
        installed,
        leaks,
        staging_leftovers,
    }
}

fn locks_check(dev: &Path) -> Check {
    use wtm_store::devlock::{LockPath, LockState, SystemHost, inspect};
    let host = SystemHost::new();
    let mut parts = Vec::new();
    let mut stale = false;
    for name in ["wine", "gui"] {
        let Ok(p) = LockPath::new(name, dev.join(format!("{name}.lock"))) else {
            continue;
        };
        match inspect(&p, &host) {
            Ok(LockState::Free) => parts.push(format!("{name}.lock free")),
            Ok(LockState::Held { owner, .. }) => parts.push(format!(
                "{name}.lock held by {}",
                owner
                    .map(|o| o.pid.to_string())
                    .unwrap_or_else(|| "a plain mkdir holder".into())
            )),
            Ok(LockState::Stale { reason, .. }) => {
                stale = true;
                parts.push(format!("{name}.lock stale ({})", reason.as_str()));
            }
            Err(e) => parts.push(format!("{name}.lock unreadable: {e}")),
        }
    }
    if stale {
        Check::new(
            "locks",
            Status::Warn,
            format!("{}: the next holder reclaims it", parts.join(", ")),
        )
        .hint("`cargo xtask locks --clear-stale` clears it now")
    } else {
        Check::new("locks", Status::Ok, parts.join(", "))
    }
}

/// `lanes` and `moltenvk_icd` (§18 "lane readiness").
fn lane_checks(catalog: Option<&Catalog>, trees: &[InstalledTree]) -> Vec<Check> {
    let Some(c) = catalog else {
        return vec![Check::new("lanes", Status::Warn, "no catalog loaded")];
    };
    let installed = |id: &ArtifactId| trees.iter().find(|t| &t.id == id);
    let mut out = Vec::new();
    let runtimes: Vec<_> = c
        .runtime_specs()
        .into_iter()
        .filter(|r| installed(&r.artifact.id).is_some())
        .collect();
    if runtimes.is_empty() {
        out.push(
            Check::new("lanes", Status::Warn, "no runtime installed")
                .hint("run onboarding, or `jmac artifacts import-local`"),
        );
    } else {
        let mut missing = Vec::new();
        let mut ready = Vec::new();
        for r in &runtimes {
            let lost: Vec<String> = r
                .requires
                .iter()
                .filter(|q| installed(&q.artifact).is_none())
                .map(|q| q.artifact.to_string())
                .collect();
            if lost.is_empty() {
                ready.push(r.artifact.id.to_string());
            } else {
                missing.push(format!("{} needs {}", r.artifact.id, lost.join(", ")));
            }
        }
        out.push(if missing.is_empty() {
            Check::new("lanes", Status::Ok, format!("ready: {}", ready.join(", ")))
        } else {
            Check::new("lanes", Status::Fail, missing.join("; "))
                .hint("run `jmac artifacts install <id>`")
        });
    }
    // MoltenVK ICDs of installed Vulkan drivers.
    let mut icds = Vec::new();
    let mut bad = Vec::new();
    if let Ok(specs) = c.renderer_specs() {
        for s in specs {
            let (Some(icd), Some(a)) = (&s.icd, &s.artifact) else {
                continue;
            };
            let Some(t) = installed(&a.id) else { continue };
            let json = t.dir.join(icd.as_str());
            match icd_library(&json) {
                Ok(lib) => icds.push(format!("{} → {}", s.id, lib.display())),
                Err(e) => bad.push(format!("{}: {e}", s.id)),
            }
        }
    }
    out.push(if !bad.is_empty() {
        Check::new("moltenvk_icd", Status::Fail, bad.join("; "))
            .hint("run `jmac artifacts verify --all`")
    } else if icds.is_empty() {
        Check::new("moltenvk_icd", Status::Warn, "no Vulkan driver installed")
    } else {
        Check::new("moltenvk_icd", Status::Ok, icds.join("; "))
    });
    out
}

/// The library an ICD JSON names (`ICD.library_path`, relative to the JSON), if it exists.
pub fn icd_library(json: &Path) -> Result<PathBuf, String> {
    let text = std::fs::read_to_string(json).map_err(|e| format!("{}: {e}", json.display()))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", json.display()))?;
    let lib = v["ICD"]["library_path"]
        .as_str()
        .ok_or_else(|| format!("{}: no ICD.library_path", json.display()))?;
    let p = Path::new(lib);
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        json.parent().unwrap_or(Path::new("/")).join(p)
    };
    if p.exists() {
        Ok(p)
    } else {
        Err(format!("{} does not exist", p.display()))
    }
}

#[cfg(test)]
mod tests;
