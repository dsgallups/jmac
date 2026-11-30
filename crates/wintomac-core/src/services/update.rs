//! The update check (ARCHITECTURE §23 "App release location", §24 "Update check, no
//! self-updater") and where the running app is (§24 "First run of a downloaded copy").
//!
//! Owner: WP-3.8 (Team Export).
//!
//! - **Source.** The injected `UpdateSource` seam when there is one (tests), else the
//!   compiled-in [`RELEASE_LOCATION`]: GitHub Releases on `dsgallups/jmac` (DECISIONS
//!   "Release location", 2026-11-04, and the public repository of 2026-11-27; [`github`]). Unit
//!   tests build with no location, so no test reaches GitHub. A public repository without
//!   releases answers 200 `[]`, which is "nothing newer". A private or missing one answers 404,
//!   which is `NotFound` "Couldn't check for updates" (WP-4.5.2, G32): never "nothing newer",
//!   since the list was not seen.
//! - **"Check now"** is [`update_check`] (`CoreApi::update_check`, CLI `update check`): it asks
//!   the source whatever the throttle and the off switch say, and records the answer.
//! - **The daily check** is [`daily_check`]: nothing when the user switched it off
//!   (`Settings::check_for_updates`), at most one request per 24 h (the answer is cached in
//!   `$DATA/cache/update-check.json`), and a `Notice { code: UpdateAvailable }` on the bus while
//!   a newer release exists. Core calls it once per app start (contract-changes "WP-3.8"
//!   item 3).
//! - **Channels.** A stable build checks the stable channel; a candidate build (`0.3.0-rc.1`)
//!   checks both and shows the newer.
//! - **App location** ([`app_location`]) wraps `wtm_sys::translocation` for `CoreApi`
//!   (contract-changes "WP-3.8" item 2 and "WP-4.5.8"): a translocated copy gets the one note
//!   "Drag jmac to Applications", any other copy nothing. jmac never moves itself.

mod github;
mod json;
mod semver;
#[cfg(test)]
mod tests;

use super::Services;
use crate::api::{AppLocation, MovePromptView, PathRef, ReleaseInfoDto};
use github::{CurlFeed, GITHUB_API, GithubReleases};
use json::Json;
use semver::Version;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use wtm_model::{
    CoreError, CoreEvent, Notice, NoticeCode, NoticeLevel, ReleaseChannel, ReleaseInfo,
    UpdateSource,
};
use wtm_sys::translocation::{self, MovePrompt};

/// Where wintomac releases are published (DECISIONS "Release location", §23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReleaseLocation {
    /// No location: the update check is off and sends nothing.
    None,
    /// The newest release of a GitHub repository (`owner/name`), opened in the browser.
    GithubReleases { repo: &'static str },
}

/// Where releases are published (DECISIONS "Release location", 2026-11-04; the public
/// `dsgallups/jmac` of 2026-11-27, WP-4.5.10).
pub(crate) const SHIPPED_LOCATION: ReleaseLocation = ReleaseLocation::GithubReleases {
    repo: "dsgallups/jmac",
};

/// The compiled-in location: [`SHIPPED_LOCATION`], and none in unit tests, which never go online.
pub(crate) const RELEASE_LOCATION: ReleaseLocation = if cfg!(test) {
    ReleaseLocation::None
} else {
    SHIPPED_LOCATION
};

impl ReleaseLocation {
    /// The key recorded with a cached answer (`none`, `github:owner/name`).
    fn key(self) -> String {
        match self {
            ReleaseLocation::None => "none".into(),
            ReleaseLocation::GithubReleases { repo } => format!("github:{repo}"),
        }
    }

    fn source(self, current: &str) -> Result<Option<Arc<dyn UpdateSource>>, CoreError> {
        Ok(match self {
            ReleaseLocation::None => None,
            ReleaseLocation::GithubReleases { repo } => Some(Arc::new(GithubReleases::new(
                repo,
                GITHUB_API,
                current,
                Arc::new(CurlFeed),
            )?)),
        })
    }
}

/// A source and the key its cached answers are recorded under.
type KeyedSource = (Arc<dyn UpdateSource>, String);

/// The source in use and its key (an injected seam wins).
fn source(s: &Services) -> Result<Option<KeyedSource>, CoreError> {
    if let Some(src) = s.seams.update_source.clone() {
        return Ok(Some((src, "seam".into())));
    }
    Ok(RELEASE_LOCATION
        .source(crate::VERSION)?
        .map(|src| (src, RELEASE_LOCATION.key())))
}

/// The channels a running version checks.
fn channels(current: &Version) -> &'static [ReleaseChannel] {
    if current.is_prerelease() {
        &[ReleaseChannel::Stable, ReleaseChannel::Candidate]
    } else {
        &[ReleaseChannel::Stable]
    }
}

fn running() -> Result<Version, CoreError> {
    Version::parse(crate::VERSION).ok_or_else(|| {
        CoreError::internal(format!(
            "the running version {:?} is not a semantic version",
            crate::VERSION
        ))
    })
}

/// Whether `r` is newer than `current` (a release whose version does not parse is not).
fn is_newer(r: &ReleaseInfo, current: &Version) -> bool {
    Version::parse(&r.version).is_some_and(|v| v > *current)
}

/// The newest release newer than `current` over its channels.
async fn newest(
    src: &dyn UpdateSource,
    current: &Version,
) -> Result<Option<ReleaseInfo>, CoreError> {
    let mut best: Option<(Version, ReleaseInfo)> = None;
    for ch in channels(current) {
        if let Some(r) = src.latest(*ch).await? {
            let Some(v) = Version::parse(&r.version).filter(|v| v > current) else {
                continue;
            };
            if best.as_ref().is_none_or(|(b, _)| v > *b) {
                best = Some((v, r));
            }
        }
    }
    Ok(best.map(|(_, r)| r))
}

/// "Check now": asks the source (no location: `None`, nothing sent) and records the answer.
pub(crate) async fn update_check(s: &Services) -> Result<Option<ReleaseInfoDto>, CoreError> {
    let Some((src, key)) = source(s)? else {
        return Ok(None);
    };
    let latest = newest(&*src, &running()?).await?;
    record(s, &key, wtm_store::fsutil::unix_now(), latest.as_ref());
    Ok(latest)
}

/// The throttle of the daily check.
pub(crate) const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;

/// The check of a running app (`CoreApi::update_check_daily`): [`daily_check`] with Settings' "Check
/// for updates". An offline Mac is not an error anyone needs to see, so a failure is only logged.
pub(crate) async fn daily_at_start(s: &Services) -> Result<(), CoreError> {
    let enabled = super::system::settings_get(s).await?.check_for_updates;
    if let Err(e) = daily_check(s, enabled, wtm_store::fsutil::unix_now()).await {
        tracing::info!(error = %e, "the daily update check did not answer");
    }
    Ok(())
}

/// The daily check at app start: off when `enabled` is false (`Settings::check_for_updates`),
/// at most one request per [`CHECK_INTERVAL_SECS`] (else the cached answer), and an
/// `UpdateAvailable` notice while a newer release exists.
pub(crate) async fn daily_check(
    s: &Services,
    enabled: bool,
    now: i64,
) -> Result<Option<ReleaseInfoDto>, CoreError> {
    if !enabled {
        return Ok(None);
    }
    let Some((src, key)) = source(s)? else {
        return Ok(None);
    };
    let current = running()?;
    let cached = read_state(&state_path(s)).filter(|st| {
        st.source == key && st.checked_at <= now && now - st.checked_at < CHECK_INTERVAL_SECS
    });
    let latest = match cached {
        // Still newer, and on a channel this build checks (the app may have been updated).
        Some(st) => st
            .latest
            .filter(|r| is_newer(r, &current) && channels(&current).contains(&r.channel)),
        None => {
            let l = newest(&*src, &current).await?;
            record(s, &key, now, l.as_ref());
            l
        }
    };
    if let Some(r) = &latest {
        s.bus.emit(CoreEvent::Notice(available_notice(r)));
    }
    Ok(latest)
}

/// "jmac <ver> is available" (§24).
pub(crate) fn available_notice(r: &ReleaseInfo) -> Notice {
    Notice {
        level: NoticeLevel::Info,
        code: NoticeCode::UpdateAvailable,
        message: format!("jmac {} is available", r.version),
    }
}

// ---------------------------------------------------------------------------------------------
// The cached answer: `$DATA/cache/update-check.json`

const STATE_SCHEMA: i64 = 1;

/// What the last check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckState {
    pub(crate) source: String,
    pub(crate) checked_at: i64,
    pub(crate) latest: Option<ReleaseInfo>,
}

pub(crate) fn state_path(s: &Services) -> PathBuf {
    s.root.data.join("cache").join("update-check.json")
}

fn channel_key(c: ReleaseChannel) -> &'static str {
    match c {
        ReleaseChannel::Stable => "stable",
        ReleaseChannel::Candidate => "candidate",
    }
}

pub(crate) fn render_state(st: &CheckState) -> String {
    let latest = match &st.latest {
        None => "null".to_owned(),
        Some(r) => format!(
            "{{\"version\":{},\"channel\":{},\"url\":{},\"notes\":{},\"published\":{}}}",
            json::quote(&r.version),
            json::quote(channel_key(r.channel)),
            json::quote(&r.url),
            json::quote(&r.notes),
            json::quote(&r.published),
        ),
    };
    format!(
        "{{\"schema\":{STATE_SCHEMA},\"source\":{},\"checkedAt\":{},\"latest\":{latest}}}\n",
        json::quote(&st.source),
        st.checked_at
    )
}

/// The cached answer; `None` when missing, unreadable or of another schema (one extra check).
pub(crate) fn read_state(path: &Path) -> Option<CheckState> {
    let text = std::fs::read_to_string(path).ok()?;
    let doc = json::parse(&text).ok()?;
    if doc.get("schema")?.as_i64()? != STATE_SCHEMA {
        return None;
    }
    let latest = match doc.get("latest")? {
        Json::Null => None,
        r => {
            let s = |k: &str| r.get(k).and_then(Json::as_str).map(str::to_owned);
            Some(ReleaseInfo {
                version: s("version")?,
                channel: match s("channel")?.as_str() {
                    "stable" => ReleaseChannel::Stable,
                    "candidate" => ReleaseChannel::Candidate,
                    _ => return None,
                },
                url: s("url")?,
                notes: s("notes")?,
                published: s("published")?,
            })
        }
    };
    Some(CheckState {
        source: doc.get("source")?.as_str()?.to_owned(),
        checked_at: doc.get("checkedAt")?.as_i64()?,
        latest,
    })
}

/// Records the answer (best effort: a check that cannot write its cache still answers).
fn record(s: &Services, key: &str, now: i64, latest: Option<&ReleaseInfo>) {
    let st = CheckState {
        source: key.to_owned(),
        checked_at: now,
        latest: latest.cloned(),
    };
    let path = state_path(s);
    let write = || -> Result<(), wtm_store::StoreError> {
        if let Some(dir) = path.parent() {
            wtm_store::fsutil::ensure_dir(dir)?;
        }
        wtm_store::fsutil::atomic_write(&path, render_state(&st).as_bytes(), 0o644)
    };
    if let Err(e) = write() {
        eprintln!("jmac: update check: cannot write {}: {e}", path.display());
    }
}

// ---------------------------------------------------------------------------------------------
// Where the app is (translocation, §24)

/// The running `.app`.
const APP_BUNDLE: &str = "app-bundle";
/// The copy that macOS translocated, which the user drags in Finder.
const APP_ORIGINAL: &str = "app-original";

/// One of the locations above as IPC names it: raw paths never cross (§16.3).
fn path_ref(id: &str) -> PathRef {
    PathRef(id.to_owned())
}

/// What a prompt's locations are.
fn prompt_path(p: &MovePrompt, id: &str) -> Option<PathBuf> {
    match (p, id) {
        (MovePrompt::DragInFinder { original }, APP_ORIGINAL) => original.clone(),
        _ => None,
    }
}

/// The path behind an `app-…` location, for `reveal`; `None` for any other id, and for one that
/// names nothing now.
pub(crate) fn reveal_path(id: &str) -> Result<Option<PathBuf>, CoreError> {
    if ![APP_BUNDLE, APP_ORIGINAL].contains(&id) {
        return Ok(None);
    }
    let Some(bundle) = translocation::current_bundle() else {
        return Ok(None);
    };
    if id == APP_BUNDLE {
        return Ok(Some(bundle));
    }
    let (_, prompt) = decide_for(&bundle)?;
    Ok(prompt_path(&prompt, id))
}

fn sys_error(e: impl std::fmt::Display) -> CoreError {
    CoreError::internal("cannot tell where jmac runs from").with_detail(e.to_string())
}

/// Whether `bundle` runs translocated, and the prompt for it: none for a copy that is not
/// translocated, the one "Drag jmac to Applications" note for one that is.
fn decide_for(bundle: &Path) -> Result<(bool, MovePrompt), CoreError> {
    use translocation::Translocation;
    let (status, _) = translocation::status(bundle).map_err(sys_error)?;
    let prompt = translocation::move_prompt(&status);
    Ok((matches!(status, Translocation::Translocated { .. }), prompt))
}

/// The prompt for `bundle` (the running `.app`).
pub(crate) fn location_of(bundle: &Path) -> Result<AppLocation, CoreError> {
    let (translocated, prompt) = decide_for(bundle)?;
    Ok(AppLocation {
        bundle: Some(path_ref(APP_BUNDLE)),
        translocated,
        prompt: prompt_view(&prompt),
    })
}

pub(crate) fn prompt_view(p: &MovePrompt) -> MovePromptView {
    match p {
        MovePrompt::None => MovePromptView::None,
        MovePrompt::DragInFinder { original } => MovePromptView::DragInFinder {
            original: original.as_ref().map(|_| path_ref(APP_ORIGINAL)),
        },
    }
}

/// Where the running app is (`bundle: None` outside a bundle: the CLI, tests).
pub(crate) fn app_location() -> Result<AppLocation, CoreError> {
    match translocation::current_bundle() {
        Some(bundle) => location_of(&bundle),
        None => Ok(AppLocation {
            bundle: None,
            translocated: false,
            prompt: MovePromptView::None,
        }),
    }
}
