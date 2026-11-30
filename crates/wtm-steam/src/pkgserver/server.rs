//! The in-process HTTP/1.1 package server for `steam.exe -overridepackageurl` (ARCHITECTURE
//! §12.2 step 9.3, CCR-0R.4-1; `tools/m0r/steam-pin/pkgserver.py` is the reference).
//!
//! - Binds `127.0.0.1` on a random port, only while provisioning (§7.1).
//! - HTTP/1.1 with keep-alive and an exact `Content-Length` on every answer: Steam's bootstrapper
//!   fails with `http error 0` against an HTTP/1.0 server [M S03 r4].
//! - `GET` and `HEAD`; a single byte range (`206`, or `416` with `Content-Range: bytes */N`).
//! - `/steam_client_win64` is the catalog's manifest, byte for byte. A package name is served only
//!   through the [`RouteTable`] (content-routed, see [`super::cache`]). **Every other path,
//!   `/steam_client_win32` included, gets a prompt `404` and the connection stays usable**: stage 1
//!   takes that 404 and falls back to `cdn.steamstatic.com/client/` [M WP-0R.4].
//! - Other methods get `405`; a malformed or oversized request head gets `400`/`431` and the
//!   connection is closed. Idle connections close after a timeout.
//! - Each request is one JSON line in the request log (when one is configured) and is counted in
//!   [`ServerStats`] (the user agent `wintomac-preflight` is not counted, as in the reference).
//! - The server stops at its deadline, on [`PackageServer::stop`], or when dropped.

use super::cache::RouteTable;
use super::manifest::MANIFEST_NAME;
use serde::Serialize;
use std::collections::BTreeSet;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use wtm_model::{CancellationToken, CoreError};

/// The user agent of our own preflight request; not counted in the stats.
pub const PREFLIGHT_UA: &str = "wintomac-preflight";
const MAX_HEAD: usize = 16 * 1024;
const MAX_DISCARD_BODY: u64 = 64 * 1024;
const MAX_LOG_RECORDS: usize = 10_000;

/// Server limits.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// The server stops on its own after this long.
    pub deadline: Duration,
    /// An idle keep-alive connection is closed after this long.
    pub idle: Duration,
    pub max_connections: usize,
    /// JSON-lines request log (appended).
    pub log_file: Option<PathBuf>,
}

impl Default for ServeOptions {
    fn default() -> ServeOptions {
        ServeOptions {
            deadline: Duration::from_secs(600),
            idle: Duration::from_secs(30),
            max_connections: 64,
            log_file: None,
        }
    }
}

/// One request, as logged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RequestRecord {
    /// Unix seconds.
    pub ts: u64,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub bytes: u64,
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ua: Option<String>,
}

/// What the server answered (preflight excluded).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerStats {
    pub requests: u32,
    pub served: u32,
    pub not_found: u32,
    pub bytes_served: u64,
    pub manifest_requests: u32,
    /// Distinct package names served with 200/206.
    pub packages_served: BTreeSet<String>,
    /// Distinct paths answered 404 (`/steam_client_win32` on a fresh install).
    pub not_found_paths: BTreeSet<String>,
}

struct LogState {
    file: Option<std::fs::File>,
    records: Vec<RequestRecord>,
}

#[derive(Clone)]
struct RequestLog(Arc<Mutex<LogState>>);

impl RequestLog {
    fn open(path: Option<&Path>) -> Result<RequestLog, CoreError> {
        let file = match path {
            Some(p) => {
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)
                        .map_err(|e| CoreError::internal(format!("mkdir {}: {e}", d.display())))?;
                }
                Some(
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(p)
                        .map_err(|e| CoreError::internal(format!("open {}: {e}", p.display())))?,
                )
            }
            None => None,
        };
        Ok(RequestLog(Arc::new(Mutex::new(LogState {
            file,
            records: Vec::new(),
        }))))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LogState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_event(&self, v: &serde_json::Value) {
        let mut st = self.lock();
        if let Some(f) = st.file.as_mut() {
            let _ = writeln!(f, "{v}");
        }
    }

    fn record(&self, r: RequestRecord) {
        let mut st = self.lock();
        if let Some(f) = st.file.as_mut()
            && let Ok(line) = serde_json::to_string(&r)
        {
            let _ = writeln!(f, "{line}");
        }
        if st.records.len() < MAX_LOG_RECORDS {
            st.records.push(r);
        }
    }

    fn records(&self) -> Vec<RequestRecord> {
        self.lock().records.clone()
    }
}

/// Stats over a list of records (preflight requests ignored).
pub fn stats(records: &[RequestRecord]) -> ServerStats {
    let mut s = ServerStats::default();
    for r in records
        .iter()
        .filter(|r| r.ua.as_deref() != Some(PREFLIGHT_UA))
    {
        s.requests += 1;
        let name = r
            .path
            .split('?')
            .next()
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_owned();
        if name == MANIFEST_NAME {
            s.manifest_requests += 1;
        }
        match r.status {
            200 | 206 => {
                s.served += 1;
                s.bytes_served += r.bytes;
                if name != MANIFEST_NAME {
                    s.packages_served.insert(name);
                }
            }
            404 => {
                s.not_found += 1;
                s.not_found_paths.insert(r.path.clone());
            }
            _ => {}
        }
    }
    s
}

/// A running package server.
pub struct PackageServer {
    addr: SocketAddr,
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
    log: RequestLog,
}

impl std::fmt::Debug for PackageServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageServer")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl PackageServer {
    /// Starts serving `routes`. Refuses a table with missing packages (the client would fall back
    /// to Valve's CDN for them and the pin would be lost).
    pub async fn start(routes: RouteTable, opts: ServeOptions) -> Result<PackageServer, CoreError> {
        if !routes.missing.is_empty() {
            return Err(CoreError::integrity(format!(
                "refusing to serve build {}: no verified file for {}",
                routes.version,
                routes.missing.join(", ")
            )));
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| CoreError::internal(format!("bind 127.0.0.1: {e}")))?;
        let addr = listener
            .local_addr()
            .map_err(|e| CoreError::internal(format!("local_addr: {e}")))?;
        let log = RequestLog::open(opts.log_file.as_deref())?;
        log.write_event(&serde_json::json!({
            "event": "start", "ts": unix_now(), "port": addr.port(), "version": routes.version,
            "routes": routes.files.len() + 1, "deadline_s": opts.deadline.as_secs(),
        }));
        let cancel = CancellationToken::new();
        let task = tokio::spawn(accept_loop(
            listener,
            Arc::new(routes),
            log.clone(),
            cancel.clone(),
            opts,
        ));
        Ok(PackageServer {
            addr,
            cancel,
            task: Some(task),
            log,
        })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// `http://127.0.0.1:<port>/`, the `-overridepackageurl` value.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.addr.port())
    }

    pub fn records(&self) -> Vec<RequestRecord> {
        self.log.records()
    }

    pub fn stats(&self) -> ServerStats {
        stats(&self.log.records())
    }

    /// Fetches the manifest from outside, over HTTP/1.1 with keep-alive, and checks the status,
    /// the protocol and the bytes (as `pin.sh` did with `curl --http1.1` before starting Steam).
    pub async fn preflight(&self, expect: &[u8]) -> Result<(), CoreError> {
        let mut c = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(self.addr))
            .await
            .map_err(|_| CoreError::timeout("package server preflight: connect"))?
            .map_err(|e| CoreError::internal(format!("package server preflight: {e}")))?;
        let req = format!(
            "GET /{MANIFEST_NAME} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUser-Agent: {PREFLIGHT_UA}\r\n\
             Connection: close\r\n\r\n",
            self.addr.port()
        );
        let mut buf = Vec::new();
        let io = async {
            c.write_all(req.as_bytes()).await?;
            c.read_to_end(&mut buf).await
        };
        tokio::time::timeout(Duration::from_secs(10), io)
            .await
            .map_err(|_| CoreError::timeout("package server preflight: read"))?
            .map_err(|e| CoreError::internal(format!("package server preflight: {e}")))?;
        let split = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| CoreError::internal("package server preflight: no header end"))?;
        let head = String::from_utf8_lossy(&buf[..split]);
        let status = head.lines().next().unwrap_or_default();
        if !status.starts_with("HTTP/1.1 200") {
            return Err(CoreError::internal(format!(
                "package server preflight got {status:?}"
            )));
        }
        if &buf[split + 4..] != expect {
            return Err(CoreError::integrity(
                "package server preflight: served a different manifest",
            ));
        }
        Ok(())
    }

    /// Stops accepting, closes every connection, and returns the stats.
    pub async fn stop(mut self) -> ServerStats {
        self.cancel.cancel();
        if let Some(t) = self.task.take() {
            let _ = t.await;
        }
        self.log.write_event(&serde_json::json!({
            "event": "stop", "ts": unix_now(), "reason": "stop",
        }));
        self.stats()
    }
}

impl Drop for PackageServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn accept_loop(
    listener: TcpListener,
    routes: Arc<RouteTable>,
    log: RequestLog,
    cancel: CancellationToken,
    opts: ServeOptions,
) {
    let deadline = tokio::time::sleep(opts.deadline);
    tokio::pin!(deadline);
    let slots = Arc::new(tokio::sync::Semaphore::new(opts.max_connections.max(1)));
    let mut conns = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            () = cancel.cancelled() => break,
            () = &mut deadline => {
                log.write_event(&serde_json::json!({
                    "event": "stop", "ts": unix_now(), "reason": "deadline",
                }));
                break;
            }
            Some(_) = conns.join_next(), if !conns.is_empty() => continue,
            a = listener.accept() => a,
        };
        let Ok((stream, _)) = accepted else {
            continue;
        };
        let Ok(permit) = slots.clone().acquire_owned().await else {
            break;
        };
        let routes = routes.clone();
        let log = log.clone();
        let cancel = cancel.clone();
        let idle = opts.idle;
        conns.spawn(async move {
            let _permit = permit;
            tokio::select! {
                () = cancel.cancelled() => {}
                () = connection(stream, &routes, &log, idle) => {}
            }
        });
    }
    cancel.cancel();
    conns.abort_all();
    while conns.join_next().await.is_some() {}
}

struct Request {
    method: String,
    target: String,
    keep_alive: bool,
    range: Option<String>,
    ua: Option<String>,
    content_length: u64,
    chunked: bool,
}

enum Head {
    Request(Request),
    Eof,
    TooLarge,
    Bad,
}

async fn read_head(rd: &mut tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>) -> Head {
    let mut lines: Vec<String> = Vec::new();
    let mut total = 0usize;
    loop {
        let mut line = Vec::new();
        let mut limited = (&mut *rd).take((MAX_HEAD - total + 1) as u64);
        match limited.read_until(b'\n', &mut line).await {
            Ok(0) => {
                return if lines.is_empty() && total == 0 {
                    Head::Eof
                } else {
                    Head::Bad
                };
            }
            Ok(n) => total += n,
            Err(_) => return Head::Eof,
        }
        if total > MAX_HEAD {
            return Head::TooLarge;
        }
        if !line.ends_with(b"\n") {
            return Head::Bad;
        }
        let text = String::from_utf8_lossy(&line)
            .trim_end_matches(['\r', '\n'])
            .to_owned();
        if text.is_empty() {
            if lines.is_empty() {
                // Tolerate stray CRLFs between requests (RFC 9112 §2.2).
                continue;
            }
            break;
        }
        lines.push(text);
    }
    let mut parts = lines[0].split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Head::Bad;
    };
    let http11 = match version {
        "HTTP/1.1" => true,
        "HTTP/1.0" => false,
        _ => return Head::Bad,
    };
    let mut req = Request {
        method: method.to_owned(),
        target: target.to_owned(),
        keep_alive: http11,
        range: None,
        ua: None,
        content_length: 0,
        chunked: false,
    };
    for h in &lines[1..] {
        let Some((name, value)) = h.split_once(':') else {
            return Head::Bad;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "connection" => {
                let v = value.to_ascii_lowercase();
                if v.split(',').any(|t| t.trim() == "close") {
                    req.keep_alive = false;
                } else if v.split(',').any(|t| t.trim() == "keep-alive") {
                    req.keep_alive = true;
                }
            }
            "range" => req.range = Some(value.to_owned()),
            "user-agent" => req.ua = Some(value.to_owned()),
            "content-length" => match value.parse::<u64>() {
                Ok(n) => req.content_length = n,
                Err(_) => return Head::Bad,
            },
            "transfer-encoding" => req.chunked = true,
            _ => {}
        }
    }
    Head::Request(req)
}

/// The request name: the path of the target, percent-decoded, without the leading `/`.
fn request_name(target: &str) -> Option<String> {
    let path = match target.find("://") {
        Some(i) => {
            let rest = &target[i + 3..];
            &rest[rest.find('/')?..]
        }
        None => target,
    };
    let path = path.split(['?', '#']).next()?;
    let path = path.strip_prefix('/')?;
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `None` = serve everything; `Err(())` = 416.
fn parse_range(header: Option<&str>, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = header?.strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() && b.is_empty() {
        return None;
    }
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 || size == 0 {
            return Some(Err(()));
        }
        return Some(Ok((size.saturating_sub(n), size - 1)));
    }
    let start: u64 = a.parse().ok()?;
    let end: u64 = if b.is_empty() {
        size.saturating_sub(1)
    } else {
        b.parse().ok()?
    };
    if start >= size || end < start {
        return Some(Err(()));
    }
    Some(Ok((start, end.min(size - 1))))
}

async fn connection(stream: TcpStream, routes: &RouteTable, log: &RequestLog, idle: Duration) {
    let _ = stream.set_nodelay(true);
    let (rd, mut wr) = stream.into_split();
    let mut rd = tokio::io::BufReader::new(rd);
    loop {
        let head = match tokio::time::timeout(idle, read_head(&mut rd)).await {
            Ok(h) => h,
            Err(_) => return,
        };
        let req = match head {
            Head::Request(r) => r,
            Head::Eof => return,
            Head::TooLarge => {
                let _ = plain(&mut wr, 431, "request head too large\n", false, &[], true).await;
                linger_close(rd, wr).await;
                return;
            }
            Head::Bad => {
                let _ = plain(&mut wr, 400, "bad request\n", false, &[], true).await;
                linger_close(rd, wr).await;
                return;
            }
        };
        let t0 = Instant::now();
        if req.chunked || req.content_length > MAX_DISCARD_BODY {
            let _ = plain(&mut wr, 400, "no request bodies\n", false, &[], true).await;
            log_req(log, &req, 400, 0, t0);
            linger_close(rd, wr).await;
            return;
        }
        if req.content_length > 0 {
            let mut sink = tokio::io::sink();
            let mut body = (&mut rd).take(req.content_length);
            if tokio::io::copy(&mut body, &mut sink).await.is_err() {
                return;
            }
        }
        let head_only = req.method == "HEAD";
        let keep = req.keep_alive;
        let (status, sent) = if req.method != "GET" && !head_only {
            let r = plain(
                &mut wr,
                405,
                "method not allowed\n",
                head_only,
                &[("Allow", "GET, HEAD".into())],
                !keep,
            )
            .await;
            (405, r.unwrap_or(0))
        } else {
            match serve(&mut wr, routes, &req, head_only, keep).await {
                Ok(x) => x,
                Err(_) => {
                    log_req(log, &req, 499, 0, t0);
                    return;
                }
            }
        };
        log_req(log, &req, status, sent, t0);
        if !keep {
            let _ = wr.shutdown().await;
            return;
        }
    }
}

/// Closes after an error answer without losing it: send FIN, then read and drop what the peer
/// still sends (bounded), so the kernel does not answer unread input with a reset that would
/// discard our response on the peer's side.
async fn linger_close(
    mut rd: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    mut wr: tokio::net::tcp::OwnedWriteHalf,
) {
    let _ = wr.shutdown().await;
    let mut sink = tokio::io::sink();
    let mut limited = (&mut rd).take(1 << 20);
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::io::copy(&mut limited, &mut sink),
    )
    .await;
}

fn log_req(log: &RequestLog, req: &Request, status: u16, bytes: u64, t0: Instant) {
    log.record(RequestRecord {
        ts: unix_now(),
        method: req.method.clone(),
        path: req.target.clone(),
        status,
        bytes,
        ms: u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX),
        range: req.range.clone(),
        ua: req.ua.clone(),
    });
}

/// Serves one GET/HEAD; returns (status, body bytes sent).
async fn serve(
    wr: &mut tokio::net::tcp::OwnedWriteHalf,
    routes: &RouteTable,
    req: &Request,
    head_only: bool,
    keep: bool,
) -> std::io::Result<(u16, u64)> {
    let Some(name) = request_name(&req.target) else {
        let n = plain(wr, 404, "not served here\n", head_only, &[], !keep).await?;
        return Ok((404, n));
    };
    enum Body<'a> {
        Mem(&'a [u8]),
        File(&'a Path),
    }
    let (body, size) = if name == MANIFEST_NAME {
        (
            Body::Mem(routes.manifest.as_slice()),
            routes.manifest.len() as u64,
        )
    } else if let Some(r) = routes.file(&name) {
        // The size is re-read so a file that changed since routing is not served short.
        let size = tokio::fs::metadata(&r.file).await.map(|m| m.len())?;
        (Body::File(&r.file), size)
    } else {
        let n = plain(wr, 404, "not served here\n", head_only, &[], !keep).await?;
        return Ok((404, n));
    };
    let (status, start, len) = match parse_range(req.range.as_deref(), size) {
        None => (200u16, 0u64, size),
        Some(Ok((a, b))) => (206, a, b - a + 1),
        Some(Err(())) => {
            let n = plain(
                wr,
                416,
                "bad range\n",
                head_only,
                &[("Content-Range", format!("bytes */{size}"))],
                !keep,
            )
            .await?;
            return Ok((416, n));
        }
    };
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nServer: wintomac-pkgserver\r\nDate: {}\r\n\
         Content-Type: application/octet-stream\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\n",
        reason(status),
        http_date(SystemTime::now())
    );
    if status == 206 {
        head.push_str(&format!(
            "Content-Range: bytes {start}-{}/{size}\r\n",
            start + len - 1
        ));
    }
    if !keep {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    wr.write_all(head.as_bytes()).await?;
    if head_only {
        wr.flush().await?;
        return Ok((status, 0));
    }
    let sent = match body {
        Body::Mem(b) => {
            let s = usize::try_from(start).unwrap_or(usize::MAX);
            let e = usize::try_from(start + len).unwrap_or(usize::MAX);
            let slice = b.get(s..e).unwrap_or_default();
            wr.write_all(slice).await?;
            slice.len() as u64
        }
        Body::File(p) => {
            let mut f = tokio::fs::File::open(p).await?;
            f.seek(std::io::SeekFrom::Start(start)).await?;
            let mut take = f.take(len);
            tokio::io::copy(&mut take, wr).await?
        }
    };
    wr.flush().await?;
    if sent != len {
        // The file shrank under us: the declared length cannot be met; close.
        return Err(std::io::Error::other("short body"));
    }
    Ok((status, sent))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        416 => "Range Not Satisfiable",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    }
}

/// A small text answer with an exact length; returns the body bytes sent.
async fn plain(
    wr: &mut tokio::net::tcp::OwnedWriteHalf,
    status: u16,
    body: &str,
    head_only: bool,
    extra: &[(&str, String)],
    close: bool,
) -> std::io::Result<u64> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nServer: wintomac-pkgserver\r\nDate: {}\r\n\
         Content-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n",
        reason(status),
        http_date(SystemTime::now()),
        body.len()
    );
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if close {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    wr.write_all(head.as_bytes()).await?;
    let mut n = 0;
    if !head_only {
        wr.write_all(body.as_bytes()).await?;
        n = body.len() as u64;
    }
    wr.flush().await?;
    Ok(n)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// An IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`, RFC 9110 §5.6.7).
pub fn http_date(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mon = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mon <= 2);
    const WD: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MO: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let wd = WD[usize::try_from(days.rem_euclid(7)).unwrap_or(0)];
    let mo = MO[usize::try_from(mon - 1).unwrap_or(0)];
    format!("{wd}, {d:02} {mo} {y} {h:02}:{m:02}:{s:02} GMT")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkgserver_http_date_is_imf_fixdate() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(784_111_777);
        assert_eq!(http_date(t), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(
            http_date(SystemTime::UNIX_EPOCH),
            "Thu, 01 Jan 1970 00:00:00 GMT"
        );
        let leap = SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(http_date(leap), "Tue, 29 Feb 2000 00:00:00 GMT");
    }

    #[test]
    fn pkgserver_request_names_and_ranges() {
        assert_eq!(
            request_name("/steam_client_win64").unwrap(),
            "steam_client_win64"
        );
        assert_eq!(request_name("/a.zip?x=1").unwrap(), "a.zip");
        assert_eq!(request_name("/a%2Ezip").unwrap(), "a.zip");
        assert_eq!(request_name("http://127.0.0.1:5/b").unwrap(), "b");
        assert!(request_name("a").is_none());
        assert!(request_name("/%zz").is_none());
        assert_eq!(parse_range(None, 10), None);
        assert_eq!(parse_range(Some("bytes=2-4"), 10), Some(Ok((2, 4))));
        assert_eq!(parse_range(Some("bytes=2-"), 10), Some(Ok((2, 9))));
        assert_eq!(parse_range(Some("bytes=-3"), 10), Some(Ok((7, 9))));
        assert_eq!(parse_range(Some("bytes=5-100"), 10), Some(Ok((5, 9))));
        assert_eq!(parse_range(Some("bytes=10-"), 10), Some(Err(())));
        assert_eq!(parse_range(Some("bytes=-0"), 10), Some(Err(())));
        assert_eq!(parse_range(Some("bytes=4-2"), 10), Some(Err(())));
        assert_eq!(parse_range(Some("bytes=0-1,3-4"), 10), None);
        assert_eq!(parse_range(Some("items=0-1"), 10), None);
    }
}
