use super::*;
use crate::testserver::{Route, TestServer};
use wtm_model::Verification;
use wtm_model::catalog::ArchiveFormat;

fn opts() -> FetchOptions {
    FetchOptions {
        attempts_per_url: 3,
        backoff_base: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(5),
    }
}

fn body() -> Vec<u8> {
    (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect()
}

fn spec(bytes: &[u8], urls: Vec<String>) -> ArchiveSpec {
    ArchiveSpec {
        format: ArchiveFormat::File,
        size: bytes.len() as u64,
        unpacked_size: Some(bytes.len() as u64),
        sha256: wtm_store::tree::sha256_bytes(bytes),
        urls,
        verification: Verification::UpstreamDigest,
        first_seen: None,
    }
}

fn no_progress(_: u64, _: u64) {}

async fn fetch(paths: &Paths, s: &ArchiveSpec) -> Result<Fetched> {
    Fetcher::new(opts())
        .unwrap()
        .fetch(s, paths, &CancellationToken::new(), &no_progress)
        .await
}

#[tokio::test]
async fn a_fresh_download_is_verified_and_kept_as_the_archive() {
    let srv = TestServer::start().unwrap();
    srv.route("/a", Route::file(body(), "v1"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/a")]);
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(f.path, paths.download_archive(&s.sha256.to_hex()));
    assert_eq!(f.bytes, s.size);
    assert_eq!(fs::read(&f.path).unwrap(), body());
    assert!(!paths.download_part(&s.sha256.to_hex()).exists());
    assert!(!paths.download_part_meta(&s.sha256.to_hex()).exists());
    assert_eq!(srv.seen().len(), 1);
    assert_eq!(srv.seen()[0].range, None);
}

#[tokio::test]
async fn a_dropped_connection_resumes_with_range_and_if_range() {
    let srv = TestServer::start().unwrap();
    srv.route("/a", Route::file(body(), "v1").dropping(300_000, 1));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/a")]);
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(fs::read(&f.path).unwrap(), body());
    let seen = srv.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[1].range.as_deref(), Some("bytes=300000-"));
    assert_eq!(seen[1].if_range.as_deref(), Some("\"v1\""));
    assert_eq!(seen[1].status, 206);
    assert_eq!(f.bytes, s.size, "300000 + the rest, nothing twice");
}

#[tokio::test]
async fn a_part_left_by_a_crash_resumes_and_a_changed_resource_restarts() {
    let srv = TestServer::start().unwrap();
    srv.route("/a", Route::file(body(), "v1"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/a")]);
    let hex = s.sha256.to_hex();
    fs::create_dir_all(paths.downloads()).unwrap();
    fs::write(paths.download_part(&hex), &body()[..123_456]).unwrap();
    let meta = |etag: &str| {
        format!(
            r#"{{"url":"{}","etag":"\"{etag}\"","last_modified":null}}"#,
            srv.url("/a")
        )
    };
    fs::write(paths.download_part_meta(&hex), meta("v1")).unwrap();
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(f.bytes, s.size - 123_456, "only the rest was downloaded");
    assert_eq!(srv.seen()[0].range.as_deref(), Some("bytes=123456-"));

    // The server's copy changed (new ETag): If-Range fails, the server sends it all, and the
    // download starts over instead of splicing two versions.
    fs::remove_file(&f.path).unwrap();
    fs::write(paths.download_part(&hex), b"stale bytes of an older upload").unwrap();
    fs::write(paths.download_part_meta(&hex), meta("v0")).unwrap();
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(fs::read(&f.path).unwrap(), body());
    assert_eq!(srv.seen().last().unwrap().status, 200);

    // A part without a validator is never resumed blindly.
    fs::remove_file(&f.path).unwrap();
    fs::write(paths.download_part(&hex), &body()[..10]).unwrap();
    fetch(&paths, &s).await.unwrap();
    assert_eq!(srv.seen().last().unwrap().range, None);
}

#[tokio::test]
async fn mirrors_are_tried_in_order() {
    let srv = TestServer::start().unwrap();
    srv.route("/gone", Route::status(404));
    srv.route("/flaky", Route::status(503));
    let mut wrong = body();
    wrong[7] ^= 0xff;
    srv.route("/wrong", Route::file(wrong, "w"));
    srv.route(
        "/long",
        Route::file([body(), b"extra".to_vec()].concat(), "l"),
    );
    srv.route("/good", Route::file(body(), "g"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let urls = ["/gone", "/flaky", "/wrong", "/long", "/good"]
        .map(|p| srv.url(p))
        .to_vec();
    let s = spec(&body(), urls);
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(f.url, srv.url("/good"));
    let paths_seen: Vec<String> = srv.seen().into_iter().map(|s| s.path).collect();
    assert_eq!(
        paths_seen,
        [
            "/gone", "/flaky", "/flaky", "/flaky", "/wrong", "/long", "/good"
        ],
        "404 moves on at once; 503 is retried with backoff"
    );
    assert_eq!(fs::read(&f.path).unwrap(), body());
}

#[tokio::test]
async fn every_url_failing_is_an_error_naming_each() {
    let srv = TestServer::start().unwrap();
    let mut wrong = body();
    wrong[0] ^= 1;
    srv.route("/wrong", Route::file(wrong, "w"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/wrong"), srv.url("/missing")]);
    match fetch(&paths, &s).await {
        Err(FetchError::AllUrlsFailed(errs)) => {
            assert!(errs[0].contains("sha256"), "{errs:?}");
            assert!(errs[1].contains("404"), "{errs:?}");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !paths.download_part(&s.sha256.to_hex()).exists(),
        "a bad part is deleted"
    );
    assert!(!paths.download_archive(&s.sha256.to_hex()).exists());
}

#[tokio::test]
async fn a_complete_part_answered_416_is_verified_without_downloading() {
    let srv = TestServer::start().unwrap();
    srv.route("/a", Route::file(body(), "v1"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/a")]);
    let hex = s.sha256.to_hex();
    fs::create_dir_all(paths.downloads()).unwrap();
    fs::write(paths.download_part(&hex), body()).unwrap();
    fs::write(
        paths.download_part_meta(&hex),
        r#"{"url":"x","etag":"\"v1\"","last_modified":null}"#,
    )
    .unwrap();
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(f.bytes, 0);
    assert_eq!(srv.seen()[0].status, 416);
}

#[tokio::test]
async fn cancellation_keeps_the_part() {
    let srv = TestServer::start().unwrap();
    srv.route("/a", Route::file(body(), "v1"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/a")]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = Fetcher::new(opts())
        .unwrap()
        .fetch(&s, &paths, &cancel, &no_progress)
        .await;
    assert!(matches!(r, Err(FetchError::Cancelled)), "{r:?}");
    let progress = std::sync::Mutex::new(Vec::new());
    let f = Fetcher::new(opts())
        .unwrap()
        .fetch(&s, &paths, &CancellationToken::new(), &|d, t| {
            progress.lock().unwrap().push((d, t))
        })
        .await
        .unwrap();
    let p = progress.into_inner().unwrap();
    assert_eq!(p.first(), Some(&(0, s.size)));
    assert_eq!(p.last(), Some(&(s.size, s.size)));
    assert!(f.path.exists());
}

#[test]
fn content_range_parsing() {
    assert_eq!(content_range_start(Some("bytes 100-199/200")), Some(100));
    assert_eq!(content_range_start(Some("bytes */200")), None);
    assert_eq!(content_range_start(None), None);
}

// ---- fetch::drop_after_bytes (WP-3.6) ---------------------------------------------------------

#[cfg(feature = "failpoints")]
mod drop_after_bytes {
    use super::*;
    use crate::DROP_AFTER_BYTES;
    use fail::FailScenario;

    #[tokio::test]
    async fn a_configured_count_drops_the_attempt_there_and_the_download_resumes_from_the_part() {
        let scenario = FailScenario::setup();
        let srv = TestServer::start().unwrap();
        srv.route("/a", Route::file(body(), "v1"));
        let t = tempfile::tempdir().unwrap();
        let paths = Paths::custom(t.path());
        let s = spec(&body(), vec![srv.url("/a")]);
        let drops = crate::failpoints::drops_fired();
        fail::cfg(DROP_AFTER_BYTES, "1*return(250000)").unwrap();
        let f = fetch(&paths, &s).await.unwrap();
        fail::remove(DROP_AFTER_BYTES);
        assert_eq!(crate::failpoints::drops_fired() - drops, 1, "it fired once");
        assert_eq!(fs::read(&f.path).unwrap(), body());
        let seen = srv.seen();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(seen[0].range, None);
        assert_eq!(
            seen[1].range.as_deref(),
            Some("bytes=250000-"),
            "exactly 250000 kept"
        );
        assert_eq!(seen[1].if_range.as_deref(), Some("\"v1\""));
        assert_eq!(seen[1].status, 206);
        assert_eq!(f.bytes, s.size, "250000 + the rest, nothing twice");
        scenario.teardown();
    }

    #[tokio::test]
    async fn a_plain_return_or_no_configuration_drops_nothing() {
        let scenario = FailScenario::setup();
        let srv = TestServer::start().unwrap();
        srv.route("/a", Route::file(body(), "v1"));
        for cfg in [Some("return"), None] {
            let t = tempfile::tempdir().unwrap();
            let paths = Paths::custom(t.path());
            let s = spec(&body(), vec![srv.url("/a")]);
            if let Some(c) = cfg {
                fail::cfg(DROP_AFTER_BYTES, c).unwrap();
            }
            let before = srv.seen().len();
            let drops = crate::failpoints::drops_fired();
            let f = fetch(&paths, &s).await.unwrap();
            fail::remove(DROP_AFTER_BYTES);
            assert_eq!(crate::failpoints::drops_fired(), drops, "{cfg:?}");
            assert_eq!(f.bytes, s.size, "{cfg:?}");
            assert_eq!(srv.seen().len(), before + 1, "{cfg:?}: one request");
        }
        scenario.teardown();
    }

    #[tokio::test]
    async fn a_drop_on_every_attempt_keeps_each_attempts_bytes_and_a_later_fetch_resumes() {
        let scenario = FailScenario::setup();
        let srv = TestServer::start().unwrap();
        srv.route("/a", Route::file(body(), "v1"));
        let t = tempfile::tempdir().unwrap();
        let paths = Paths::custom(t.path());
        let s = spec(&body(), vec![srv.url("/a")]);
        fail::cfg(DROP_AFTER_BYTES, "return(100000)").unwrap();
        let r = fetch(&paths, &s).await;
        fail::remove(DROP_AFTER_BYTES);
        match r {
            Err(FetchError::AllUrlsFailed(errors)) => {
                assert_eq!(errors.len(), 3, "{errors:?}");
                assert!(
                    errors.iter().all(|e| e.contains(DROP_AFTER_BYTES)),
                    "{errors:?}"
                );
            }
            other => panic!("expected every attempt to drop, got {other:?}"),
        }
        let part = paths.download_part(&s.sha256.to_hex());
        assert_eq!(
            fs::metadata(&part).unwrap().len(),
            300_000,
            "3 × 100000 kept"
        );
        let f = fetch(&paths, &s).await.unwrap();
        assert_eq!(fs::read(&f.path).unwrap(), body());
        assert_eq!(f.bytes, s.size - 300_000);
        let seen = srv.seen();
        assert_eq!(
            seen.iter().map(|x| x.range.clone()).collect::<Vec<_>>(),
            [
                None,
                Some("bytes=100000-".into()),
                Some("bytes=200000-".into()),
                Some("bytes=300000-".into())
            ]
        );
        scenario.teardown();
    }
}

/// §5 "ENOSPC mid-job" (WP-4.10 task 6): the disk fills while the `.part` is written. The fetch
/// fails as a full disk (the job becomes `Interrupted`, kept for a Resume), the bytes that fit
/// stay in the `.part` with their validator, and once space is back the download resumes after
/// them with `Range`/`If-Range`, nothing fetched twice, and the archive verifies.
#[tokio::test]
async fn enospc_part_write_interrupts_and_resumes() {
    let srv = TestServer::start().unwrap();
    srv.route("/a", Route::file(body(), "v1"));
    let t = tempfile::tempdir().unwrap();
    let paths = Paths::custom(t.path());
    let s = spec(&body(), vec![srv.url("/a")]);
    crate::full_disk::after(&paths.downloads(), 300_000);
    let e = fetch(&paths, &s).await.unwrap_err();
    assert!(e.is_disk_full(), "{e}");
    let ce = wtm_model::CoreError::from(e);
    assert_eq!(ce.kind, wtm_model::ErrorKind::NoSpace);
    assert!(ce.message.contains("resume"), "{}", ce.message);
    let hex = s.sha256.to_hex();
    assert_eq!(
        fs::metadata(paths.download_part(&hex)).unwrap().len(),
        300_000
    );
    assert!(
        paths.download_part_meta(&hex).is_file(),
        "the validator is kept"
    );
    assert!(!paths.download_archive(&hex).exists());
    assert_eq!(srv.seen().len(), 1, "a full disk is not retried");

    crate::full_disk::clear(&paths.downloads());
    let f = fetch(&paths, &s).await.unwrap();
    assert_eq!(fs::read(&f.path).unwrap(), body());
    let seen = srv.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[1].range.as_deref(), Some("bytes=300000-"));
    assert_eq!(seen[1].if_range.as_deref(), Some("\"v1\""));
    assert_eq!(f.bytes, s.size - 300_000, "only the rest");
    assert!(!paths.download_part(&hex).exists());
}
