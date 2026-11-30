//! The package server and its cache (MILESTONES WP-1.8b task 1; CCR-0R.4-1): content routing by
//! `sha2`/`sha2vz`, refusal of wrong bytes, a prompt `404` on a connection that stays usable,
//! HTTP/1.1 keep-alive with exact lengths, ranges, and pre-fetch from seeds and the CDN.

mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::Duration;
use support::{Build, Http};
use wtm_model::{ErrorKind, JobCx};
use wtm_steam::pkgserver::{
    ClientManifest, HttpFetcher, PackageServer, PkgCache, PrefetchSources, ServeOptions,
};

fn sources(seeds: Vec<std::path::PathBuf>, cdn: Option<String>) -> PrefetchSources {
    PrefetchSources {
        seeds,
        cdn,
        fetcher: Arc::new(HttpFetcher::new().unwrap()),
    }
}

/// A cache filled from a seed, and a server over it.
async fn serving(b: &Build) -> (tempfile::TempDir, PackageServer, ClientManifest) {
    let t = tempfile::tempdir().unwrap();
    b.write_preferred(&t.path().join("seed"));
    let m = b.manifest();
    let cache = PkgCache::new(&t.path().join("pkgcache"), m.version);
    let r = cache
        .prefetch(
            &m,
            &sources(vec![t.path().join("seed")], None),
            &JobCx::detached(),
        )
        .await
        .unwrap();
    // steam_win64's zipvz is the realm package's bytes: one clone serves both names (the
    // manifest lists `steam_win64` before its nested realm packages, so the file takes its name).
    assert_eq!((r.seeded, r.downloaded, r.cached), (3, 0, 1), "{r:?}");
    let routes = cache.routes(&m).unwrap();
    assert!(routes.missing.is_empty());
    assert_eq!(
        routes.aliases,
        [(
            "steam_win64_steamrow.zip.vz.eeee_3000".to_owned(),
            "steam_win64.zip.vz.eeee_3000".to_owned()
        )]
    );
    let s = PackageServer::start(
        routes,
        ServeOptions {
            log_file: Some(t.path().join("server.jsonl")),
            ..ServeOptions::default()
        },
    )
    .await
    .unwrap();
    s.preflight(m.bytes()).await.unwrap();
    (t, s, m)
}

#[tokio::test(flavor = "multi_thread")]
async fn pkgserver_routes_by_content_and_keeps_the_connection_after_a_404() {
    let b = Build::new(4242);
    let (t, s, m) = serving(&b).await;
    let port = s.port();
    let body = tokio::task::spawn_blocking(move || {
        let mut h = Http::connect(port);
        // Stage 1's request: a prompt 404, and the connection stays usable.
        let r = h.request("GET", "/steam_client_win32", &[]).unwrap();
        assert_eq!(r.status, 404);
        assert!(r.header("Connection").is_none());
        let r = h.request("GET", "/steam_client_win64", &[]).unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.header("Content-Type"), Some("application/octet-stream"));
        assert!(r.header("Date").unwrap().ends_with(" GMT"));
        let manifest = r.body;
        // The alias is served from the one verified file.
        let r = h
            .request("GET", "/steam_win64_steamrow.zip.vz.eeee_3000", &[])
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body.len(), 3000);
        // HEAD: the same length, no body.
        let r = h
            .request("HEAD", "/bins_win64.zip.vz.aaaa_4000", &[])
            .unwrap();
        assert_eq!((r.status, r.header("Content-Length")), (200, Some("4000")));
        // Ranges.
        let r = h
            .request(
                "GET",
                "/bins_win64.zip.vz.aaaa_4000",
                &["Range: bytes=10-19"],
            )
            .unwrap();
        assert_eq!(r.status, 206);
        assert_eq!(r.header("Content-Range"), Some("bytes 10-19/4000"));
        assert_eq!(r.body.len(), 10);
        let r = h
            .request(
                "GET",
                "/bins_win64.zip.vz.aaaa_4000",
                &["Range: bytes=9000-"],
            )
            .unwrap();
        assert_eq!(
            (r.status, r.header("Content-Range")),
            (416, Some("bytes */4000"))
        );
        // A name with no verified file of the manifest's digest, a traversal, a query string.
        assert_eq!(
            h.request("GET", "/bins_win64.zip.aaaa", &[])
                .unwrap()
                .status,
            404
        );
        assert_eq!(
            h.request("GET", "/../steam_client_win64", &[])
                .unwrap()
                .status,
            404
        );
        assert_eq!(
            h.request("GET", "/steam_client_win64?x=1", &[])
                .unwrap()
                .status,
            200
        );
        assert_eq!(
            h.request("POST", "/steam_client_win64", &[])
                .unwrap()
                .status,
            405
        );
        // Still the same connection, still answering.
        assert_eq!(
            h.request("GET", "/strings_en_all.zip.cccc", &[])
                .unwrap()
                .status,
            200
        );
        manifest
    })
    .await
    .unwrap();
    assert_eq!(body, m.bytes(), "the manifest is served byte for byte");
    let stats = s.stop().await;
    assert_eq!(stats.not_found, 3, "{stats:?}");
    assert!(stats.not_found_paths.contains("/steam_client_win32"));
    assert_eq!(stats.manifest_requests, 3, "two GETs and the POST");
    assert!(
        stats
            .packages_served
            .contains("steam_win64_steamrow.zip.vz.eeee_3000")
    );
    let log = std::fs::read_to_string(t.path().join("server.jsonl")).unwrap();
    assert!(log.contains("\"event\":\"start\""), "{log}");
    assert!(
        log.contains("\"path\":\"/steam_client_win32\",\"status\":404"),
        "{log}"
    );
    assert!(
        log.contains("wintomac-preflight"),
        "the preflight is logged but not counted"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pkgserver_refuses_wrong_bytes_from_every_source() {
    let b = Build::new(4243);
    let m = b.manifest();
    let t = tempfile::tempdir().unwrap();
    // A seed whose files have the right names but the wrong bytes is never used.
    let seed = t.path().join("seed");
    b.write_preferred(&seed);
    for e in std::fs::read_dir(&seed).unwrap().flatten() {
        std::fs::write(e.path(), b"tampered").unwrap();
    }
    let cache = PkgCache::new(&t.path().join("pkgcache"), m.version);
    let e = cache
        .prefetch(&m, &sources(vec![seed.clone()], None), &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Network, "no source, no download: {e:?}");
    // A "CDN" that serves the wrong bytes under the right names: the download is refused and
    // deleted.
    let evil = Build::new(4243);
    let evil_dir = t.path().join("evil");
    std::fs::create_dir_all(&evil_dir).unwrap();
    for p in &evil.pkgs {
        let (n, _) = p.vz.as_ref().unwrap_or(&p.file);
        std::fs::write(evil_dir.join(n), format!("not {n}")).unwrap();
    }
    let cdn = support_cdn(&evil_dir, &m).await;
    let e = cache
        .prefetch(
            &m,
            &sources(vec![], Some(format!("http://127.0.0.1:{}/", cdn.port()))),
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        e.kind,
        ErrorKind::Network,
        "the fake CDN 404s unverified names: {e:?}"
    );
    cdn.stop().await;
    // Wrong bytes that do arrive are an integrity error, and nothing is left in the cache.
    let raw = raw_cdn(&evil_dir).await;
    let e = cache
        .prefetch(
            &m,
            &sources(vec![], Some(format!("http://127.0.0.1:{}/", raw.0))),
            &JobCx::detached(),
        )
        .await
        .unwrap_err();
    raw.1.abort();
    assert_eq!(e.kind, ErrorKind::Integrity, "{e:?}");
    assert!(e.message.contains("does not match the manifest"), "{e:?}");
    let left: Vec<_> = std::fs::read_dir(cache.dir()).unwrap().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
    // With a package missing the server refuses to start (the client would go to Valve's CDN).
    let routes = cache.routes(&m).unwrap();
    assert_eq!(routes.missing.len(), m.packages.len());
    let e = PackageServer::start(routes, ServeOptions::default())
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Integrity);
}

/// A content-routed server over `dir` for `m` (only verified names are served).
async fn support_cdn(dir: &std::path::Path, m: &ClientManifest) -> PackageServer {
    let cache = PkgCache::new(dir, 0);
    // PkgCache::new(dir, 0) is `<dir>/0`; serve `dir` itself by routing a copy.
    let d0 = cache.dir().to_path_buf();
    std::fs::create_dir_all(&d0).unwrap();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_file() {
            std::fs::copy(e.path(), d0.join(e.file_name())).unwrap();
        }
    }
    let mut routes = cache.routes(m).unwrap();
    routes.missing.clear();
    PackageServer::start(routes, ServeOptions::default())
        .await
        .unwrap()
}

/// A dumb HTTP server that serves any file of `dir` by name (a CDN that does not verify).
async fn raw_cdn(dir: &std::path::Path) -> (u16, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = l.local_addr().unwrap().port();
    let dir = dir.to_path_buf();
    let h = tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            let dir = dir.clone();
            tokio::spawn(async move {
                let (rd, mut wr) = s.into_split();
                let mut rd = tokio::io::BufReader::new(rd);
                let mut first = String::new();
                if rd.read_line(&mut first).await.is_err() {
                    return;
                }
                loop {
                    let mut l = String::new();
                    if rd.read_line(&mut l).await.unwrap_or(0) == 0 || l.trim().is_empty() {
                        break;
                    }
                }
                let name = first
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .trim_start_matches('/');
                let body = std::fs::read(dir.join(name)).unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = wr.write_all(head.as_bytes()).await;
                let _ = wr.write_all(&body).await;
            });
        }
    });
    (port, h)
}

#[tokio::test(flavor = "multi_thread")]
async fn pkgserver_prefetch_downloads_verifies_and_reuses() {
    let b = Build::new(4244);
    let m = b.manifest();
    let t = tempfile::tempdir().unwrap();
    // "Valve's CDN" is another package server holding the real bytes.
    let upstream = t.path().join("upstream");
    b.write_all(&upstream);
    let cdn = support_cdn(&upstream, &m).await;
    let cache = PkgCache::new(&t.path().join("pkgcache"), m.version);
    let src = sources(vec![], Some(format!("http://127.0.0.1:{}/", cdn.port())));
    let r = cache.prefetch(&m, &src, &JobCx::detached()).await.unwrap();
    assert_eq!((r.downloaded, r.seeded, r.cached), (3, 0, 1), "{r:?}");
    assert_eq!(r.bytes_downloaded, 4000 + 1200 + 3000);
    let stats = cdn.stats();
    assert_eq!(
        stats.served, 3,
        "only the preferred (zipvz) variants: {stats:?}"
    );
    // Cached files are read-only, named as the manifest names them.
    for e in std::fs::read_dir(cache.dir()).unwrap().flatten() {
        let mode = e.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o444, "{:?}", e.path());
        assert!(b.bytes_of(&e.file_name().to_string_lossy()).is_some());
    }
    // A second pre-fetch finds everything in the cache and downloads nothing.
    let r = cache.prefetch(&m, &src, &JobCx::detached()).await.unwrap();
    assert_eq!((r.downloaded, r.cached), (0, 4), "{r:?}");
    assert_eq!(cdn.stop().await.served, 3);
    // Cancellation is honoured before any download.
    let cache2 = PkgCache::new(&t.path().join("pkgcache2"), m.version);
    let cx = JobCx::detached();
    cx.cancel.cancel();
    let e = cache2.prefetch(&m, &src, &cx).await.unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pkgserver_http_edge_cases_close_or_answer_promptly() {
    let b = Build::new(4245);
    let (_t, s, _m) = serving(&b).await;
    let port = s.port();
    tokio::task::spawn_blocking(move || {
        // HTTP/1.0 without keep-alive: answered, then closed.
        let mut h = Http::connect(port);
        h.send_raw(b"GET /steam_client_win64 HTTP/1.0\r\n\r\n");
        let r = h.read_response(false).unwrap();
        assert_eq!(r.status, 200);
        assert!(h.closed());
        // `Connection: close` on HTTP/1.1.
        let mut h = Http::connect(port);
        let r = h
            .request("GET", "/steam_client_win32", &["Connection: close"])
            .unwrap();
        assert_eq!((r.status, r.header("Connection")), (404, Some("close")));
        assert!(h.closed());
        // A malformed request line: 400 and close.
        let mut h = Http::connect(port);
        h.send_raw(b"NONSENSE\r\n\r\n");
        assert_eq!(h.read_response(false).unwrap().status, 400);
        assert!(h.closed());
        // An oversized head: 431 and close.
        let mut h = Http::connect(port);
        let big = format!("GET / HTTP/1.1\r\nX-Big: {}\r\n\r\n", "a".repeat(20_000));
        h.send_raw(big.as_bytes());
        assert_eq!(h.read_response(false).unwrap().status, 431);
        // Percent-encoding and pipelined requests.
        let mut h = Http::connect(port);
        h.send_raw(b"GET /strings_en_all%2Ezip.cccc HTTP/1.1\r\n\r\nGET /nope HTTP/1.1\r\n\r\n");
        assert_eq!(h.read_response(false).unwrap().status, 200);
        assert_eq!(h.read_response(false).unwrap().status, 404);
    })
    .await
    .unwrap();
    s.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pkgserver_stops_at_its_deadline() {
    let b = Build::new(4246);
    let t = tempfile::tempdir().unwrap();
    b.write_preferred(&t.path().join("pkgcache/4246"));
    let m = b.manifest();
    let routes = PkgCache::new(&t.path().join("pkgcache"), 4246)
        .routes(&m)
        .unwrap();
    let s = PackageServer::start(
        routes,
        ServeOptions {
            deadline: Duration::from_millis(300),
            ..ServeOptions::default()
        },
    )
    .await
    .unwrap();
    let port = s.port();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let refused = tokio::task::spawn_blocking(move || {
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
    })
    .await
    .unwrap();
    assert!(refused, "the listener is closed after the deadline");
    drop(s);
}

/// The real pinned build from the spike's downloads (`$DEV/downloads/steam-client-pinned`),
/// cloned into a scratch cache: 20 packages, 21 routes, 1 alias, nothing missing (WP-0R.4).
/// Opt-in: `WTM_STEAM_REAL_DEV=1 cargo nextest run -p wtm-steam --run-ignored only`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "reads $DEV/downloads (WTM_STEAM_REAL_DEV=1)"]
async fn pkgserver_real_pinned_build_from_the_dev_seed() {
    assert_eq!(
        std::env::var("WTM_STEAM_REAL_DEV").as_deref(),
        Ok("1"),
        "set WTM_STEAM_REAL_DEV=1"
    );
    let home = std::env::var("HOME").unwrap();
    let seed = std::path::Path::new(&home)
        .join("Library/Application Support/wintomac-dev/downloads/steam-client-pinned/1791918634");
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../catalog/steam-client/1791918634/steam_client_win64.manifest"),
    )
    .unwrap();
    let m = ClientManifest::parse(&text).unwrap();
    let t = tempfile::tempdir_in(seed.parent().unwrap().parent().unwrap()).unwrap();
    let cache = PkgCache::new(t.path(), m.version);
    let r = cache
        .prefetch(&m, &sources(vec![seed], None), &JobCx::detached())
        .await
        .unwrap();
    assert_eq!(r.downloaded, 0);
    let routes = cache.routes(&m).unwrap();
    assert!(routes.missing.is_empty(), "{:?}", routes.missing);
    assert_eq!(routes.files.len() + 1, 21, "21 routes with the manifest");
    assert_eq!(routes.aliases.len(), 1, "{:?}", routes.aliases);
    let s = PackageServer::start(routes, ServeOptions::default())
        .await
        .unwrap();
    s.preflight(m.bytes()).await.unwrap();
    s.stop().await;
}
