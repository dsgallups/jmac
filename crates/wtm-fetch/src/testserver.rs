//! A tiny HTTP/1.1 server for the fetch tests (and the T2 chaos tests in `wtm-it`, which build
//! with `--features failpoints`): byte ranges with `If-Range`, forced statuses, and connections
//! that drop mid-body. Plain std, one thread per connection, loopback only.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

/// How one path answers.
#[derive(Debug, Clone, Default)]
pub struct Route {
    pub body: Vec<u8>,
    pub etag: Option<String>,
    /// Answer every request with this status and no body.
    pub status: Option<u16>,
    /// Honour `Range` (with `If-Range`).
    pub ranges: bool,
    /// Close the connection after this many body bytes, for the next `drop_times` responses.
    pub drop_after: Option<usize>,
    pub drop_times: u32,
}

impl Route {
    /// A file served with ranges and an ETag.
    pub fn file(body: impl Into<Vec<u8>>, etag: &str) -> Route {
        Route {
            body: body.into(),
            etag: Some(format!("\"{etag}\"")),
            ranges: true,
            ..Route::default()
        }
    }

    pub fn status(code: u16) -> Route {
        Route {
            status: Some(code),
            ..Route::default()
        }
    }

    /// Drops the connection after `bytes` body bytes, `times` times.
    pub fn dropping(mut self, bytes: usize, times: u32) -> Route {
        self.drop_after = Some(bytes);
        self.drop_times = times;
        self
    }
}

/// One request the server saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub path: String,
    pub range: Option<String>,
    pub if_range: Option<String>,
    pub status: u16,
}

#[derive(Default)]
struct State {
    routes: HashMap<String, Route>,
    seen: Vec<Seen>,
}

/// The server; stops when dropped.
pub struct TestServer {
    port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn lock(s: &Mutex<State>) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

impl TestServer {
    /// Listens on an ephemeral loopback port.
    pub fn start() -> std::io::Result<TestServer> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !sp.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((conn, _)) => {
                        let st = st.clone();
                        std::thread::spawn(move || {
                            let _ = serve(conn, &st);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => return,
                }
            }
        });
        Ok(TestServer {
            port,
            state,
            stop,
            thread: Some(thread),
        })
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn route(&self, path: &str, r: Route) {
        lock(&self.state).routes.insert(path.to_owned(), r);
    }

    /// Every request so far, in arrival order.
    pub fn seen(&self) -> Vec<Seen> {
        lock(&self.state).seen.clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve(conn: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    conn.set_nonblocking(false)?;
    conn.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let range = headers.get("range").cloned();
    let if_range = headers.get("if-range").cloned();
    let (status, head, body, cut) = {
        let mut st = lock(state);
        let route = st.routes.get(&path).cloned();
        let answer = match route {
            None => (404, String::new(), Vec::new(), None),
            Some(Route {
                status: Some(code), ..
            }) => (code, String::new(), Vec::new(), None),
            Some(r) => {
                let len = r.body.len();
                let mut status = 200;
                let mut start = 0usize;
                let validator_ok = match (&if_range, &r.etag) {
                    (None, _) => true,
                    (Some(v), Some(e)) => v == e,
                    (Some(_), None) => false,
                };
                if r.ranges
                    && validator_ok
                    && let Some(n) = range
                        .as_deref()
                        .and_then(|v| v.strip_prefix("bytes="))
                        .and_then(|v| v.strip_suffix('-'))
                        .and_then(|v| v.parse::<usize>().ok())
                {
                    if n >= len {
                        status = 416;
                        start = len;
                    } else {
                        status = 206;
                        start = n;
                    }
                }
                let mut head = String::new();
                if let Some(e) = &r.etag {
                    head.push_str(&format!("ETag: {e}\r\n"));
                }
                if r.ranges {
                    head.push_str("Accept-Ranges: bytes\r\n");
                }
                if status == 206 {
                    head.push_str(&format!(
                        "Content-Range: bytes {start}-{}/{len}\r\n",
                        len - 1
                    ));
                }
                if status == 416 {
                    head.push_str(&format!("Content-Range: bytes */{len}\r\n"));
                }
                let body = if status == 416 {
                    Vec::new()
                } else {
                    r.body[start..].to_vec()
                };
                let mut cut = None;
                if let Some(n) = r.drop_after
                    && r.drop_times > 0
                    && status != 416
                {
                    cut = Some(n.min(body.len()));
                    if let Some(route) = st.routes.get_mut(&path) {
                        route.drop_times -= 1;
                    }
                }
                (status, head, body, cut)
            }
        };
        st.seen.push(Seen {
            path,
            range,
            if_range,
            status: answer.0,
        });
        answer
    };
    let mut out = conn;
    write!(
        out,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{head}\r\n",
        body.len()
    )?;
    match cut {
        Some(n) => {
            out.write_all(&body[..n])?;
            out.flush()?;
            let _ = out.shutdown(Shutdown::Both);
        }
        None => {
            out.write_all(&body)?;
            out.flush()?;
        }
    }
    Ok(())
}

/// A `.tar.gz` of `(path, mode, bytes)` files, for test archives.
pub fn tar_gz(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (path, mode, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(*mode);
        h.set_cksum();
        if let Err(e) = b.append_data(&mut h, path, *data) {
            panic!("tar fixture {path}: {e}");
        }
    }
    let tar = match b.into_inner() {
        Ok(t) => t,
        Err(e) => panic!("tar fixture: {e}"),
    };
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    if let Err(e) = gz.write_all(&tar) {
        panic!("gzip fixture: {e}");
    }
    match gz.finish() {
        Ok(v) => v,
        Err(e) => panic!("gzip fixture: {e}"),
    }
}
