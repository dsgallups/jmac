//! The update check against the testkit fakes and a local fake of the GitHub REST API (no test
//! reaches the network), and the app-location service on local bundles.

use super::github::{self, CurlFeed, GithubReleases};
use super::*;
use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use wtm_testkit::contract::{UpdateSourceHarness, update_source};
use wtm_testkit::fakes::{FakeUpdateSource, RecordingSink};

/// Services over a fresh data root (each test its own: the update check writes its cache).
fn services(seams: Seams) -> (tempfile::TempDir, Services) {
    let tmp = tempfile::tempdir().unwrap();
    let bus = EventBus::new();
    let s = Services {
        jobs: JobManager::new(bus.clone()),
        bus,
        root: DataRoot::custom(tmp.path().join("data")),
        seams,
    };
    (tmp, s)
}

fn release(version: &str, channel: ReleaseChannel) -> ReleaseInfo {
    ReleaseInfo {
        version: version.into(),
        channel,
        url: format!("https://github.com/o/r/releases/tag/v{version}"),
        notes: format!("notes for {version}"),
        published: "2026-12-01".into(),
    }
}

/// A fake source that counts requests.
struct Counting {
    inner: FakeUpdateSource,
    calls: AtomicUsize,
}

impl Counting {
    fn new(published: &[(&str, ReleaseChannel)]) -> Arc<Counting> {
        let inner = FakeUpdateSource::new(crate::VERSION);
        for (v, ch) in published {
            inner.publish(release(v, *ch));
        }
        Arc::new(Counting {
            inner,
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl UpdateSource for Counting {
    async fn latest(&self, channel: ReleaseChannel) -> Result<Option<ReleaseInfo>, CoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.latest(channel).await
    }
}

// ---------------------------------------------------------------------------------------------
// A local fake of `GET /repos/{owner}/{name}/releases`

/// One canned answer per connection, every request recorded verbatim.
struct FakeGithub {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    _thread: std::thread::JoinHandle<()>,
}

impl FakeGithub {
    fn start(status: u16, body: &str) -> FakeGithub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let body = body.to_owned();
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    head.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                seen.lock().unwrap().push(head);
                let reason = if status == 200 { "OK" } else { "Error" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                let mut rest = [0u8; 64];
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(50)));
                let _ = reader.read(&mut rest);
            }
        });
        FakeGithub {
            base,
            requests,
            _thread: thread,
        }
    }

    fn source(&self, current: &str) -> GithubReleases {
        GithubReleases::new("o/r", &self.base, current, Arc::new(CurlFeed)).unwrap()
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

/// A release list like GitHub's: newest first, with a draft, a non-semver tag, an `http://`
/// page and a pre-release.
const RELEASES: &str = r###"[
  {"tag_name":"v9.9.9","draft":true,"prerelease":false,"html_url":"https://github.com/o/r/releases/tag/v9.9.9","published_at":null,"body":"draft"},
  {"tag_name":"nightly","draft":false,"prerelease":true,"html_url":"https://github.com/o/r/releases/tag/nightly","published_at":"2026-12-05T00:00:00Z","body":""},
  {"tag_name":"v0.4.0","draft":false,"prerelease":false,"html_url":"http://github.com/o/r/releases/tag/v0.4.0","published_at":"2026-12-04T00:00:00Z","body":""},
  {"tag_name":"v0.3.0-rc.1","draft":false,"prerelease":true,"html_url":"https://github.com/o/r/releases/tag/v0.3.0-rc.1","published_at":"2026-12-03T10:00:00Z","body":"rc"},
  {"tag_name":"v0.2.0","draft":false,"prerelease":false,"html_url":"https://github.com/o/r/releases/tag/v0.2.0","published_at":"2026-12-01T09:30:00Z","body":"## Fixes\r\n- été","assets":[{"name":"wintomac-0.2.0-arm64.zip"}]},
  {"tag_name":"v0.0.9","draft":false,"prerelease":false,"html_url":"https://github.com/o/r/releases/tag/v0.0.9","published_at":"2026-10-01T00:00:00Z","body":"old"}
]"###;

struct GithubHarness {
    server: FakeGithub,
}

impl UpdateSourceHarness for GithubHarness {
    fn source(&self) -> Arc<dyn UpdateSource> {
        Arc::new(self.server.source("0.1.0"))
    }
    fn running_version(&self) -> String {
        "0.1.0".into()
    }
}

// ---------------------------------------------------------------------------------------------

/// The location the product ships with (DECISIONS "Release location").
#[test]
fn update_ships_with_github_releases_on_the_upstream() {
    assert_eq!(SHIPPED_LOCATION.key(), "github:dsgallups/jmac");
    assert!(SHIPPED_LOCATION.source("0.1.0").unwrap().is_some());
}

/// No location, no request, nothing written. Unit tests build this way, so none goes online.
#[tokio::test]
async fn update_check_without_a_release_location_sends_nothing() {
    assert_eq!(RELEASE_LOCATION, ReleaseLocation::None);
    let (tmp, s) = services(Seams::new());
    assert_eq!(update_check(&s).await.unwrap(), None);
    assert_eq!(daily_check(&s, true, 1_000).await.unwrap(), None);
    assert!(
        !tmp.path().join("data").exists(),
        "the check wrote something"
    );
}

/// Naming a location is one line; building its source sends nothing.
#[test]
fn update_release_location_seam_builds_a_github_source() {
    let gh = ReleaseLocation::GithubReleases {
        repo: "dsgallups/jmac",
    };
    assert_eq!(gh.key(), "github:dsgallups/jmac");
    assert!(gh.source("0.1.0").unwrap().is_some());
    assert_eq!(ReleaseLocation::None.key(), "none");
    assert!(ReleaseLocation::None.source("0.1.0").unwrap().is_none());
    let bad = ReleaseLocation::GithubReleases { repo: "not a repo" };
    assert!(bad.source("0.1.0").is_err());
}

// The releases a test means as newer than this build are 9.x: the fake source, like the check,
// compares them with `crate::VERSION` (0.2.0 stopped being newer at the 0.4.0 release).
#[tokio::test]
async fn update_check_now_finds_the_newest_newer_release_and_records_it() {
    let src = Counting::new(&[
        ("0.0.9", ReleaseChannel::Stable),
        ("9.1.0", ReleaseChannel::Stable),
        ("9.2.0-rc.1", ReleaseChannel::Candidate),
    ]);
    let (_tmp, s) = services(Seams::new().with_update_source(src.clone()));
    let got = update_check(&s).await.unwrap().unwrap();
    // A stable build checks the stable channel only.
    assert_eq!(got.version, "9.1.0");
    assert_eq!(src.calls(), 1);
    let st = read_state(&state_path(&s)).unwrap();
    assert_eq!((st.source.as_str(), st.latest), ("seam", Some(got)));
    // "Check now" ignores the throttle.
    update_check(&s).await.unwrap();
    assert_eq!(src.calls(), 2);
}

#[tokio::test]
async fn update_check_up_to_date_is_none_and_errors_pass_through() {
    let src = Counting::new(&[("0.0.9", ReleaseChannel::Stable)]);
    let (_tmp, s) = services(Seams::new().with_update_source(src.clone()));
    assert_eq!(update_check(&s).await.unwrap(), None);
    src.inner.fail_next(CoreError::network("offline"));
    assert_eq!(
        update_check(&s).await.unwrap_err().kind,
        wtm_model::ErrorKind::Network
    );
}

#[test]
fn update_channels_of_a_candidate_build_include_candidates() {
    let rc = Version::parse("0.3.0-rc.1").unwrap();
    assert_eq!(
        channels(&rc),
        [ReleaseChannel::Stable, ReleaseChannel::Candidate]
    );
    assert_eq!(
        channels(&Version::parse("0.3.0").unwrap()),
        [ReleaseChannel::Stable]
    );
}

#[tokio::test]
async fn update_candidate_build_sees_the_newer_of_both_channels() {
    let src = Counting::new(&[
        ("9.1.0", ReleaseChannel::Stable),
        ("9.2.0-rc.1", ReleaseChannel::Candidate),
    ]);
    let current = Version::parse("9.1.0-rc.2").unwrap();
    let got = newest(&*src, &current).await.unwrap().unwrap();
    assert_eq!(got.version, "9.2.0-rc.1");
    assert_eq!(src.calls(), 2);
    let current = Version::parse("9.2.0-rc.1").unwrap();
    assert_eq!(newest(&*src, &current).await.unwrap(), None);
}

#[tokio::test]
async fn update_daily_check_is_off_when_switched_off() {
    let src = Counting::new(&[("0.2.0", ReleaseChannel::Stable)]);
    let (_tmp, s) = services(Seams::new().with_update_source(src.clone()));
    let sink = RecordingSink::new();
    s.bus.add(sink.clone());
    assert_eq!(daily_check(&s, false, 1_000).await.unwrap(), None);
    assert_eq!(src.calls(), 0);
    assert!(sink.is_empty());
    assert!(!state_path(&s).exists());
}

#[tokio::test]
async fn update_daily_check_asks_at_most_daily_and_raises_the_notice() {
    let src = Counting::new(&[("9.1.0", ReleaseChannel::Stable)]);
    let (_tmp, s) = services(Seams::new().with_update_source(src.clone()));
    let sink = RecordingSink::new();
    s.bus.add(sink.clone());
    let t0 = 1_800_000_000;
    let first = daily_check(&s, true, t0).await.unwrap().unwrap();
    assert_eq!(first.version, "9.1.0");
    assert_eq!(src.calls(), 1);
    // Within 24 h: the cached answer, no request.
    let again = daily_check(&s, true, t0 + CHECK_INTERVAL_SECS - 1)
        .await
        .unwrap();
    assert_eq!(again, Some(first.clone()));
    assert_eq!(src.calls(), 1);
    // A day later: one more request.
    daily_check(&s, true, t0 + CHECK_INTERVAL_SECS)
        .await
        .unwrap();
    assert_eq!(src.calls(), 2);
    // A clock that went backwards does not trust the cache.
    daily_check(&s, true, t0 - 10).await.unwrap();
    assert_eq!(src.calls(), 3);
    let notices: Vec<Notice> = sink
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Notice(n) => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 4);
    assert!(
        notices.iter().all(
            |n| n.code == NoticeCode::UpdateAvailable && n.message == "jmac 9.1.0 is available"
        )
    );
}

#[tokio::test]
async fn update_daily_check_ignores_a_cache_of_another_source_and_stale_answers() {
    let src = Counting::new(&[("9.1.0", ReleaseChannel::Stable)]);
    let (_tmp, s) = services(Seams::new().with_update_source(src.clone()));
    let now = 1_800_000_000;
    let path = state_path(&s);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let other = CheckState {
        source: "github:someone/else".into(),
        checked_at: now - 5,
        latest: None,
    };
    std::fs::write(&path, render_state(&other)).unwrap();
    assert!(daily_check(&s, true, now).await.unwrap().is_some());
    assert_eq!(src.calls(), 1);
    // A cached release that is no longer newer (the app was updated) shows nothing.
    let old = CheckState {
        source: "seam".into(),
        checked_at: now,
        latest: Some(release("0.0.5", ReleaseChannel::Stable)),
    };
    std::fs::write(&path, render_state(&old)).unwrap();
    assert_eq!(daily_check(&s, true, now + 1).await.unwrap(), None);
    assert_eq!(src.calls(), 1);
    // A cached candidate (from a candidate build) is not shown to this stable build.
    let rc = CheckState {
        source: "seam".into(),
        checked_at: now,
        latest: Some(release("9.0.0-rc.1", ReleaseChannel::Candidate)),
    };
    std::fs::write(&path, render_state(&rc)).unwrap();
    assert_eq!(daily_check(&s, true, now + 2).await.unwrap(), None);
    assert_eq!(src.calls(), 1);
}

#[test]
fn update_state_round_trips_and_refuses_other_schemas() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("update-check.json");
    for latest in [None, Some(release("0.2.0", ReleaseChannel::Candidate))] {
        let mut st = CheckState {
            source: "github:o/r".into(),
            checked_at: 1_800_000_000,
            latest,
        };
        if let Some(r) = &mut st.latest {
            r.notes = "quote \" backslash \\ newline\n é".into();
        }
        std::fs::write(&path, render_state(&st)).unwrap();
        assert_eq!(read_state(&path), Some(st));
    }
    std::fs::write(&path, "{\"schema\":2}").unwrap();
    assert_eq!(read_state(&path), None);
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(read_state(&path), None);
}

// ---- GithubReleases on the local fake ---------------------------------------------------------

#[tokio::test]
async fn update_github_source_passes_the_update_source_contract() {
    let h = GithubHarness {
        server: FakeGithub::start(200, RELEASES),
    };
    update_source::release_matches_the_channel(&h).await;
    update_source::release_is_newer_than_the_running_version(&h).await;
    update_source::release_page_is_https(&h).await;
    assert!(!h.server.requests().is_empty());
}

#[tokio::test]
async fn update_github_maps_the_release_list() {
    let server = FakeGithub::start(200, RELEASES);
    let src = server.source("0.1.0");
    let stable = src.latest(ReleaseChannel::Stable).await.unwrap().unwrap();
    // The draft, the non-semver tag and the http:// page are skipped.
    assert_eq!(
        stable,
        ReleaseInfo {
            version: "0.2.0".into(),
            channel: ReleaseChannel::Stable,
            url: "https://github.com/o/r/releases/tag/v0.2.0".into(),
            notes: "## Fixes\r\n- été".into(),
            published: "2026-12-01".into(),
        }
    );
    let rc = src
        .latest(ReleaseChannel::Candidate)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (rc.version.as_str(), rc.published.as_str()),
        ("0.3.0-rc.1", "2026-12-03")
    );
    // Running 0.2.0 already: nothing stable is newer.
    let src = server.source("0.2.0");
    assert_eq!(src.latest(ReleaseChannel::Stable).await.unwrap(), None);
}

/// The request carries no identifiers: exactly four headers, a `User-Agent` without a version,
/// no cookie, no token, no query beyond the page size (§24).
#[tokio::test]
async fn update_github_request_carries_no_identifiers() {
    let server = FakeGithub::start(200, "[]");
    let src = server.source("0.1.0");
    assert_eq!(src.latest(ReleaseChannel::Stable).await.unwrap(), None);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let mut lines = reqs[0].split("\r\n").filter(|l| !l.is_empty());
    assert_eq!(
        lines.next(),
        Some("GET /repos/o/r/releases?per_page=30 HTTP/1.1")
    );
    let mut headers: Vec<(String, String)> = lines
        .map(|l| {
            let (k, v) = l.split_once(':').unwrap();
            (k.trim().to_ascii_lowercase(), v.trim().to_owned())
        })
        .collect();
    headers.sort();
    let names: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        names,
        ["accept", "host", "user-agent", "x-github-api-version"],
        "{headers:?}"
    );
    let get = |k: &str| {
        headers
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(get("user-agent"), Some("wintomac"));
    assert_eq!(get("accept"), Some("application/vnd.github+json"));
    assert!(
        !reqs[0].contains(crate::VERSION),
        "the running version leaked: {}",
        reqs[0]
    );
}

/// WP-4.5.2 (G32): a 404 (a private or missing repository) is "couldn't check", never "up to
/// date"; a public repository with no release (200 `[]`) is up to date.
#[tokio::test]
async fn update_github_404_is_could_not_check_and_rate_limits_are_network_errors() {
    let missing = FakeGithub::start(404, "{\"message\":\"Not Found\"}");
    let e = missing
        .source("0.1.0")
        .latest(ReleaseChannel::Stable)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::NotFound, "{e:?}");
    assert!(e.message.starts_with("Couldn't check for updates"), "{e:?}");
    assert!(
        e.detail.as_deref().is_some_and(|d| d.contains("HTTP 404")),
        "{e:?}"
    );
    let empty = FakeGithub::start(200, "[]");
    assert_eq!(
        empty
            .source("0.1.0")
            .latest(ReleaseChannel::Stable)
            .await
            .unwrap(),
        None
    );
    for status in [403, 429] {
        let limited = FakeGithub::start(status, "{\"message\":\"API rate limit exceeded\"}");
        let e = limited
            .source("0.1.0")
            .latest(ReleaseChannel::Stable)
            .await
            .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::Network);
        assert!(e.message.starts_with("Couldn't check for updates"), "{e:?}");
        assert!(e.message.contains("rate-limiting"), "{e:?}");
    }
    let broken = FakeGithub::start(500, "oops");
    let e = broken
        .source("0.1.0")
        .latest(ReleaseChannel::Stable)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Network);
    assert!(e.message.starts_with("Couldn't check for updates"), "{e:?}");
    let garbage = FakeGithub::start(200, "<html>");
    let e = garbage
        .source("0.1.0")
        .latest(ReleaseChannel::Stable)
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Network);
}

#[tokio::test]
async fn update_github_unreachable_is_a_network_error() {
    // Bind and drop: nothing listens on that port any more.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let src = GithubReleases::new(
        "o/r",
        &format!("http://127.0.0.1:{port}"),
        "0.1.0",
        Arc::new(CurlFeed),
    )
    .unwrap();
    let e = src.latest(ReleaseChannel::Stable).await.unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Network, "{e:?}");
}

#[test]
fn update_github_only_speaks_https_except_to_loopback() {
    assert!(github::curl_args("https://api.github.com/repos/o/r/releases").is_ok());
    assert!(github::curl_args("http://127.0.0.1:8080/x").is_ok());
    for bad in [
        "http://api.github.com/x",
        "ftp://x/y",
        "file:///etc/passwd",
        "http://127.0.0.1.evil/x",
    ] {
        assert!(github::curl_args(bad).is_err(), "{bad}");
    }
    let a = github::curl_args("https://api.github.com/x").unwrap();
    assert_eq!(a[0], "-q", "-q must come first to skip ~/.curlrc");
    assert!(a.windows(2).any(|w| w == ["--proto", "=https"]));
    assert!(
        !a.iter()
            .any(|x| x.contains("--cookie") || x.contains("Authorization"))
    );
}

#[test]
fn update_github_repo_names_are_owner_slash_name() {
    for ok in ["dsgallups/jmac", "dsgallups/wintomac", "a-b/c.d_e"] {
        assert!(github::valid_repo(ok), "{ok}");
    }
    for bad in ["", "jmac", "a/b/c", "/x", "x/", "a/..", "a b/c", "a/b?c"] {
        assert!(!github::valid_repo(bad), "{bad}");
    }
    assert!(GithubReleases::new("nope", github::GITHUB_API, "0.1.0", Arc::new(CurlFeed)).is_err());
    assert_eq!(
        github::releases_url("https://api.github.com/", "o/r"),
        "https://api.github.com/repos/o/r/releases?per_page=30"
    );
}

#[test]
fn update_curl_output_splits_into_body_and_status() {
    assert_eq!(
        github::split_status("[1]\n\n200"),
        Some(github::Response {
            status: 200,
            body: "[1]\n".into()
        })
    );
    assert_eq!(github::split_status("no status"), None);
}

// ---- Where the app is ------------------------------------------------------------------------

/// The note never shows for a copy that is not translocated (every local and dev build), and a
/// marker left by 0.4.0's removed self-move (`cache/app-move.json`) is neither read nor written.
#[test]
fn update_app_location_never_prompts_for_a_local_copy() {
    let (tmp, s) = services(Seams::new());
    let app = tmp.path().join("jmac.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    let cache = s.root.data.join("cache");
    let old_marker = cache.join("app-move.json");
    for old in [false, true] {
        if old {
            std::fs::create_dir_all(&cache).unwrap();
            std::fs::write(&old_marker, b"not even JSON").unwrap();
        }
        let loc = location_of(&app).unwrap();
        assert_eq!(loc.bundle, Some(PathRef(APP_BUNDLE.into())));
        assert!(!loc.translocated);
        assert_eq!(loc.prompt, MovePromptView::None);
    }
    assert_eq!(std::fs::read(&old_marker).unwrap(), b"not even JSON");
    // The test binary is not in a bundle: nothing to show.
    let loc = app_location().unwrap();
    assert_eq!(
        (loc.bundle, loc.translocated, loc.prompt),
        (None, false, MovePromptView::None)
    );
}

/// The whole decision as IPC sees it: `none`, or `dragInFinder` with the original's id (or
/// `null` when macOS does not name it). There is no third kind: jmac never moves itself.
#[test]
fn update_app_location_maps_every_prompt() {
    assert_eq!(prompt_view(&MovePrompt::None), MovePromptView::None);
    assert_eq!(
        prompt_view(&MovePrompt::DragInFinder {
            original: Some("/Users/u/Downloads/jmac.app".into())
        }),
        MovePromptView::DragInFinder {
            original: Some(PathRef(APP_ORIGINAL.into()))
        }
    );
    assert_eq!(
        prompt_view(&MovePrompt::DragInFinder { original: None }),
        MovePromptView::DragInFinder { original: None }
    );
    let wire = |p: &MovePrompt| serde_json::to_string(&prompt_view(p)).unwrap();
    assert_eq!(wire(&MovePrompt::None), r#"{"kind":"none"}"#);
    assert_eq!(
        wire(&MovePrompt::DragInFinder {
            original: Some("/x/jmac.app".into())
        }),
        r#"{"kind":"dragInFinder","original":"app-original"}"#
    );
    assert_eq!(
        wire(&MovePrompt::DragInFinder { original: None }),
        r#"{"kind":"dragInFinder","original":null}"#
    );
}

/// What the note hands the UI is an id, and `reveal` finds the path behind it (the "Show in
/// Finder" step of "Drag jmac to Applications", which a raw path could never reach).
#[test]
fn update_a_prompts_locations_are_ids_that_resolve() {
    let original = PathBuf::from("/x/jmac.app");
    let drag = MovePrompt::DragInFinder {
        original: Some(original.clone()),
    };
    let MovePromptView::DragInFinder { original: Some(id) } = prompt_view(&drag) else {
        panic!("a drag with a known original")
    };
    assert!(!id.0.contains('/'), "{id}");
    assert_eq!(prompt_path(&drag, &id.0), Some(original));
    let unknown = MovePrompt::DragInFinder { original: None };
    assert_eq!(prompt_path(&unknown, APP_ORIGINAL), None);
    assert_eq!(prompt_path(&MovePrompt::None, APP_ORIGINAL), None);
    // Outside a bundle (this test binary) no `app-…` id names anything, and the ids of the
    // removed self-move are unknown like any other.
    for id in [APP_BUNDLE, APP_ORIGINAL, "app-destination", "app-moved"] {
        assert_eq!(reveal_path(id).unwrap(), None, "{id}");
    }
}
