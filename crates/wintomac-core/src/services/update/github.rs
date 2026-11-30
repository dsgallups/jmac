//! `UpdateSource::GithubReleases { repo }` (ARCHITECTURE §23 "App release location", §24): the
//! newest release of a GitHub repository, from the public REST API, without a token.
//!
//! - **Request.** `GET {api}/repos/{owner}/{name}/releases?per_page=30` with exactly four headers:
//!   `Host`, `User-Agent: wintomac` (no version), `Accept: application/vnd.github+json` and
//!   `X-GitHub-Api-Version`. No cookie, no token, no query beyond the page size: the request
//!   carries no identifiers (§24). The tests assert the request byte for byte on a local server.
//! - **Transport.** [`Feed`]; the product one is [`CurlFeed`], `/usr/bin/curl` through
//!   `wtm_sys::spawn::run_tool` (bounded, `tool_env`: no proxy or credential variables) with
//!   `-q` first, so no `~/.curlrc` adds anything. It stands in until `wintomac-core` may use
//!   `reqwest` (contract-changes "WP-3.8" item 1).
//! - **Mapping.** Drafts are skipped; `prerelease` is the candidate channel; `tag_name` must be a
//!   semantic version (`v0.2.0`); `html_url` must be an `https://` page (it becomes "Open download
//!   page"); `published_at` gives the `YYYY-MM-DD` date. The newest release of the asked channel
//!   that is newer than the running version wins; nothing newer is `None`.

use super::json::{self, Json};
use super::semver::Version;
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;
use wtm_model::{CoreError, ReleaseChannel, ReleaseInfo, UpdateSource};

/// The public API.
pub(crate) const GITHUB_API: &str = "https://api.github.com";

/// The REST API version header value.
pub(crate) const API_VERSION: &str = "2022-11-28";

/// The `User-Agent` (GitHub requires one; it names no version).
pub(crate) const USER_AGENT: &str = "wintomac";

/// Releases per request: enough to find the newest stable behind a run of candidates.
const PER_PAGE: u32 = 30;

/// The longest notes kept for the "available" sheet.
const MAX_NOTES: usize = 8_000;

/// An HTTP answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) body: String,
}

/// One GET, with the update check's fixed headers.
#[async_trait]
pub(crate) trait Feed: Send + Sync {
    async fn get(&self, url: &str) -> Result<Response, CoreError>;
}

/// `owner/name` with GitHub's characters.
pub(crate) fn valid_repo(repo: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    matches!(repo.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

/// The release list URL.
pub(crate) fn releases_url(api: &str, repo: &str) -> String {
    format!(
        "{}/repos/{repo}/releases?per_page={PER_PAGE}",
        api.trim_end_matches('/')
    )
}

/// The newest release per channel, for a running version.
pub(crate) struct GithubReleases {
    repo: String,
    api: String,
    current: Version,
    feed: Arc<dyn Feed>,
}

impl GithubReleases {
    /// `repo` is `owner/name`; `api` is [`GITHUB_API`] (tests point it at a local server);
    /// `current` is the running version.
    pub(crate) fn new(
        repo: &str,
        api: &str,
        current: &str,
        feed: Arc<dyn Feed>,
    ) -> Result<GithubReleases, CoreError> {
        if !valid_repo(repo) {
            return Err(CoreError::invalid_input(format!(
                "release location {repo:?} is not owner/name"
            )));
        }
        let current = Version::parse(current).ok_or_else(|| {
            CoreError::internal(format!(
                "running version {current:?} is not a semantic version"
            ))
        })?;
        Ok(GithubReleases {
            repo: repo.to_owned(),
            api: api.to_owned(),
            current,
            feed,
        })
    }
}

#[async_trait]
impl UpdateSource for GithubReleases {
    async fn latest(&self, channel: ReleaseChannel) -> Result<Option<ReleaseInfo>, CoreError> {
        let url = releases_url(&self.api, &self.repo);
        let r = self.feed.get(&url).await?;
        match r.status {
            200 => {
                let all = parse_releases(&r.body)?;
                Ok(newest(all, channel, &self.current))
            }
            // The release list is not visible (a private or missing repository): no answer, never
            // "up to date" (WP-4.5.2, G32). A public repository without releases answers 200 `[]`.
            404 => Err(CoreError::not_found(
                "Couldn't check for updates: no published release list was found",
            )
            .with_detail(format!("HTTP 404 from {url}"))),
            403 | 429 => Err(CoreError::network(
                "Couldn't check for updates: GitHub is rate-limiting update checks; try again later",
            )
            .with_detail(format!("HTTP {} from {url}", r.status))),
            s => Err(
                CoreError::network(format!("Couldn't check for updates: HTTP {s}")).with_detail(url),
            ),
        }
    }
}

/// The releases in a `GET /repos/{owner}/{name}/releases` answer, drafts and non-semver tags
/// dropped.
pub(crate) fn parse_releases(body: &str) -> Result<Vec<ReleaseInfo>, CoreError> {
    let doc = json::parse(body)
        .map_err(|e| CoreError::network("the release list is not JSON").with_detail(e))?;
    let list = doc
        .as_array()
        .ok_or_else(|| CoreError::network("the release list is not a JSON array"))?;
    Ok(list.iter().filter_map(release).collect())
}

fn release(r: &Json) -> Option<ReleaseInfo> {
    if r.get("draft").and_then(Json::as_bool).unwrap_or(false) {
        return None;
    }
    let tag = r.get("tag_name")?.as_str()?;
    let version = Version::parse(tag)?;
    let prerelease = r.get("prerelease").and_then(Json::as_bool).unwrap_or(false);
    let url = r.get("html_url")?.as_str()?;
    if !url.starts_with("https://") || url.chars().any(char::is_whitespace) {
        return None;
    }
    let published = r
        .get("published_at")
        .and_then(Json::as_str)
        .and_then(date)?;
    let mut notes = r
        .get("body")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_owned();
    if notes.len() > MAX_NOTES {
        let mut cut = MAX_NOTES;
        while !notes.is_char_boundary(cut) {
            cut -= 1;
        }
        notes.truncate(cut);
        notes.push('…');
    }
    Some(ReleaseInfo {
        version: tag.strip_prefix(['v', 'V']).unwrap_or(tag).to_owned(),
        // A pre-release tag on a release GitHub calls final is still a candidate.
        channel: if prerelease || version.is_prerelease() {
            ReleaseChannel::Candidate
        } else {
            ReleaseChannel::Stable
        },
        url: url.to_owned(),
        notes,
        published,
    })
}

/// `2026-12-01T10:00:00Z` → `2026-12-01`.
fn date(ts: &str) -> Option<String> {
    let d = ts.get(..10)?;
    let b = d.as_bytes();
    let ok = b.iter().enumerate().all(|(i, c)| match i {
        4 | 7 => *c == b'-',
        _ => c.is_ascii_digit(),
    });
    ok.then(|| d.to_owned())
}

/// The newest release of `channel` that is newer than `current`.
pub(crate) fn newest(
    all: Vec<ReleaseInfo>,
    channel: ReleaseChannel,
    current: &Version,
) -> Option<ReleaseInfo> {
    all.into_iter()
        .filter(|r| r.channel == channel)
        .filter_map(|r| Version::parse(&r.version).map(|v| (v, r)))
        .filter(|(v, _)| v > current)
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, r)| r)
}

/// `/usr/bin/curl`.
pub(crate) const CURL: &str = "/usr/bin/curl";

/// The whole request, connection included.
const CURL_MAX_TIME: Duration = Duration::from_secs(20);

/// The process deadline (a little more than `--max-time`).
const CURL_DEADLINE: Duration = Duration::from_secs(30);

/// The largest answer read.
const MAX_BODY: u64 = 4 * 1024 * 1024;

/// The product [`Feed`]: one bounded `curl` run.
pub(crate) struct CurlFeed;

/// Loopback `http://` (the tests' local server); everything else must be `https://`.
fn is_loopback_http(url: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|p| url.starts_with(p))
}

/// `curl`'s arguments for `url`.
pub(crate) fn curl_args(url: &str) -> Result<Vec<String>, CoreError> {
    let proto = if url.starts_with("https://") {
        "=https"
    } else if is_loopback_http(url) {
        "=http"
    } else {
        return Err(CoreError::invalid_input(format!(
            "the update check only uses https: {url}"
        )));
    };
    let s = |v: &str| v.to_owned();
    Ok(vec![
        s("-q"), // first: no ~/.curlrc
        s("--silent"),
        s("--show-error"),
        s("--globoff"),
        s("--proto"),
        s(proto),
        s("--proto-redir"),
        s("=https"),
        s("--location"),
        s("--max-redirs"),
        s("3"),
        s("--connect-timeout"),
        s("10"),
        s("--max-time"),
        CURL_MAX_TIME.as_secs().to_string(),
        s("--max-filesize"),
        MAX_BODY.to_string(),
        s("--user-agent"),
        s(USER_AGENT),
        s("--header"),
        s("Accept: application/vnd.github+json"),
        s("--header"),
        format!("X-GitHub-Api-Version: {API_VERSION}"),
        s("--write-out"),
        s("\n%{http_code}"),
        s("--"),
        s(url),
    ])
}

/// Splits curl's output: the body, then a last line with the status code.
pub(crate) fn split_status(out: &str) -> Option<Response> {
    let (body, code) = out.rsplit_once('\n')?;
    let status = code.trim().parse::<u16>().ok()?;
    Some(Response {
        status,
        body: body.to_owned(),
    })
}

#[async_trait]
impl Feed for CurlFeed {
    async fn get(&self, url: &str) -> Result<Response, CoreError> {
        let args = curl_args(url)?;
        let url = url.to_owned();
        let out = tokio::task::spawn_blocking(move || {
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            wtm_sys::spawn::run_tool(CURL, &argv, CURL_DEADLINE)
        })
        .await
        .map_err(|e| CoreError::internal(format!("the update check's worker failed: {e}")))?;
        match out {
            Ok(c) => split_status(&c.stdout)
                .filter(|r| r.status != 0)
                .ok_or_else(|| {
                    CoreError::network("the update check got no HTTP status").with_detail(url)
                }),
            Err(wtm_sys::spawn::ToolError::TimedOut { .. }) => Err(CoreError::timeout(
                "the update check did not finish in time",
            )),
            Err(e) => Err(
                CoreError::network("the update check could not reach GitHub")
                    .with_detail(e.to_string()),
            ),
        }
    }
}
