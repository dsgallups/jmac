//! Shared helpers for the package-server and client-host tests: a synthetic client build (small
//! packages and a Valve-shaped manifest), a minimal keep-alive HTTP client, and a fake Steam
//! client that plays Steam's part on fake Wine (T1, ARCHITECTURE §19).
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wtm_model::{Digest, Hive, RegData};
use wtm_steam::pkgserver::ClientManifest;

// ---------------------------------------------------------------------------------------------
// a synthetic client build

pub fn sha(b: &[u8]) -> Digest {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(b);
    Digest(h.finalize().into())
}

/// One synthetic package: its `file` form and an optional `zipvz` form.
pub struct Pkg {
    pub path: &'static str,
    pub file: (String, Vec<u8>),
    pub vz: Option<(String, Vec<u8>)>,
}

/// A synthetic build: three packages plus `steam_win64` whose `zipvz` is the same bytes as its
/// realm package's (the alias of the real manifest).
pub struct Build {
    pub version: u32,
    pub pkgs: Vec<Pkg>,
    pub text: String,
}

impl Build {
    pub fn new(version: u32) -> Build {
        let body = |tag: &str, n: usize| -> Vec<u8> {
            (0..n).map(|i| (i as u8) ^ tag.as_bytes()[0]).collect()
        };
        let realm_vz = body("r", 3000);
        let pkgs = vec![
            Pkg {
                path: "bins_win64",
                file: ("bins_win64.zip.aaaa".into(), body("a", 5000)),
                vz: Some(("bins_win64.zip.vz.aaaa_4000".into(), body("b", 4000))),
            },
            Pkg {
                path: "strings_en_all",
                file: ("strings_en_all.zip.cccc".into(), body("c", 1200)),
                vz: None,
            },
            Pkg {
                path: "steam_win64/steamrow",
                file: ("steam_win64_steamrow.zip.dddd".into(), body("d", 3500)),
                vz: Some((
                    "steam_win64_steamrow.zip.vz.eeee_3000".into(),
                    realm_vz.clone(),
                )),
            },
            Pkg {
                path: "steam_win64",
                file: ("steam_win64.zip.dddd".into(), body("d", 3500)),
                vz: Some(("steam_win64.zip.vz.eeee_3000".into(), realm_vz)),
            },
        ];
        let block = |p: &Pkg, indent: &str| -> String {
            let mut s = format!(
                "{indent}\t\"file\"\t\t\"{}\"\n{indent}\t\"size\"\t\t\"{}\"\n{indent}\t\"sha2\"\t\t\"{}\"\n",
                p.file.0,
                p.file.1.len(),
                sha(&p.file.1)
            );
            if let Some((n, b)) = &p.vz {
                s.push_str(&format!(
                    "{indent}\t\"zipvz\"\t\t\"{n}\"\n{indent}\t\"sha2vz\"\t\t\"{}\"\n",
                    sha(b)
                ));
            }
            s
        };
        let mut text = format!("\"win64\"\n{{\n\t\"version\"\t\t\"{version}\"\n");
        text.push_str(&format!(
            "\t\"bins_win64\"\n\t{{\n{}\t}}\n",
            block(&pkgs[0], "\t")
        ));
        text.push_str(&format!(
            "\t\"strings_en_all\"\n\t{{\n{}\t}}\n",
            block(&pkgs[1], "\t")
        ));
        text.push_str(&format!(
            "\t\"steam_win64\"\n\t{{\n\t\t\"steamrow\"\n\t\t{{\n{}\t\t}}\n{}\t}}\n",
            block(&pkgs[2], "\t\t"),
            block(&pkgs[3], "\t")
        ));
        text.push_str("}\n\"kvsignatures\"\n{\n\t\"win64\"\t\t\"00\"\n}\n");
        Build {
            version,
            pkgs,
            text,
        }
    }

    pub fn manifest(&self) -> ClientManifest {
        ClientManifest::parse(&self.text).unwrap()
    }

    /// Writes the preferred variant of every package into `dir` (what the CDN or a seed holds).
    pub fn write_preferred(&self, dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        for p in &self.pkgs {
            let (n, b) = p.vz.as_ref().unwrap_or(&p.file);
            std::fs::write(dir.join(n), b).unwrap();
        }
    }

    /// Every variant (both forms) of every package into `dir`.
    pub fn write_all(&self, dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        for p in &self.pkgs {
            std::fs::write(dir.join(&p.file.0), &p.file.1).unwrap();
            if let Some((n, b)) = &p.vz {
                std::fs::write(dir.join(n), b).unwrap();
            }
        }
    }

    /// The bytes a request name must return.
    pub fn bytes_of(&self, name: &str) -> Option<&[u8]> {
        self.pkgs.iter().find_map(|p| {
            if p.file.0 == name {
                return Some(p.file.1.as_slice());
            }
            p.vz.as_ref()
                .filter(|(n, _)| n == name)
                .map(|(_, b)| b.as_slice())
        })
    }
}

// ---------------------------------------------------------------------------------------------
// a minimal HTTP/1.1 client (keep-alive, exact Content-Length)

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub struct Http {
    rd: BufReader<TcpStream>,
    wr: TcpStream,
}

impl Http {
    pub fn connect(port: u16) -> Http {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Http {
            rd: BufReader::new(s.try_clone().unwrap()),
            wr: s,
        }
    }

    pub fn send_raw(&mut self, raw: &[u8]) {
        self.wr.write_all(raw).unwrap();
    }

    /// Sends one request and reads its response; `None` when the server closed the connection.
    pub fn request(&mut self, method: &str, path: &str, extra: &[&str]) -> Option<Response> {
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nUser-Agent: Valve/Steam HTTP Client 1.0\r\n"
        );
        for h in extra {
            req.push_str(h);
            req.push_str("\r\n");
        }
        req.push_str("\r\n");
        if self.wr.write_all(req.as_bytes()).is_err() {
            return None;
        }
        self.read_response(method == "HEAD")
    }

    pub fn read_response(&mut self, head_only: bool) -> Option<Response> {
        let mut line = String::new();
        if self.rd.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let status: u16 = line.split_whitespace().nth(1)?.parse().ok()?;
        assert!(line.starts_with("HTTP/1.1 "), "{line}");
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            self.rd.read_line(&mut h).ok()?;
            let h = h.trim_end().to_owned();
            if h.is_empty() {
                break;
            }
            let (k, v) = h.split_once(':')?;
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
        let len: usize = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map(|(_, v)| v.parse().unwrap())
            .expect("every answer has a Content-Length");
        let mut body = vec![0u8; if head_only { 0 } else { len }];
        self.rd.read_exact(&mut body).ok()?;
        Some(Response {
            status,
            headers,
            body,
        })
    }

    /// The server closed the connection (EOF within the timeout).
    pub fn closed(&mut self) -> bool {
        let mut b = [0u8; 1];
        matches!(self.rd.read(&mut b), Ok(0))
    }
}

// ---------------------------------------------------------------------------------------------
// a fake Steam client on fake Wine

/// What the fake user does at the login window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// Valve's login window shows; nobody logs in.
    Window,
    /// A remembered login: the client logs on (`ActiveUser != 0`) without a window.
    LoggedOn,
    /// A remembered login as the current client does it (the dev prefix, 2026-11-28): no
    /// `WaitingForCredentials`, the login window shows, and [`AUTO_LOGIN_DELAY`] later the client
    /// logs on (`ActiveUser != 0`, `[Logged On`, `SetLoginState: Success`, a second later by the
    /// logs' stamps) and never writes the window hidden again.
    Remembered,
    /// A slow remembered login (the dev prefix, 2026-11-22: 21-22 s from the window to
    /// `[Logged On`, 20 s of it waiting for the network): the login window shows with
    /// `WaitingForNetwork`, and [`SLOW_LOGIN_DELAY`] later, longer than the rig's `auto_login`,
    /// the client goes on to the server and the library and logs on as [`Login::Remembered`]
    /// does.
    RememberedSlow,
    /// The login window shows and stays up with no login step after it: the client neither logs
    /// on, nor says a login is on its way, nor says it waits for credentials.
    WindowStays,
    /// Nothing ever shows (a hang).
    Nothing,
}

/// How long after its login window shows a [`Login::Remembered`] client logs on.
pub const AUTO_LOGIN_DELAY: Duration = Duration::from_millis(600);

/// How long after its login window shows a [`Login::RememberedSlow`] client goes on from
/// waiting for the network (and logs on): longer than the rig's `auto_login` (3 s), shorter than
/// its `login_progress` and its start budget.
pub const SLOW_LOGIN_DELAY: Duration = Duration::from_millis(3600);

#[derive(Debug, Clone)]
pub struct FakeSteamOptions {
    /// Use `-overridepackageurl` (false: the bootstrapper falls back to Valve's live build).
    pub honour_override: bool,
    /// Kill the prefix's wineserver at the first `steam.exe` start (the WP-0R.4 crash).
    pub kill_server_first_start: bool,
    /// At the first start, kill the server and every client: a crash that leaves no signature
    /// (`WINEDEBUG=-all` hides the orphans' `err:sync` lines).
    pub kill_all_first_start: bool,
    pub login: Login,
    /// The build a fallback "installs".
    pub live_build: u32,
}

impl Default for FakeSteamOptions {
    fn default() -> FakeSteamOptions {
        FakeSteamOptions {
            honour_override: true,
            kill_server_first_start: false,
            kill_all_first_start: false,
            login: Login::Window,
            live_build: 1_792_618_285,
        }
    }
}

/// Plays Steam's part: watches the prefix's fake-Wine clients and, for each `steam.exe` start,
/// fetches from our package server and writes the logs and markers the real client writes.
pub struct FakeSteam {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    events: Arc<Mutex<Vec<String>>>,
    opts: Arc<Mutex<FakeSteamOptions>>,
}

impl FakeSteam {
    pub fn start(pfx: &Path, opts: FakeSteamOptions) -> FakeSteam {
        let stop = Arc::new(AtomicBool::new(false));
        let events = Arc::new(Mutex::new(Vec::new()));
        let opts = Arc::new(Mutex::new(opts));
        let (s, e, o, p) = (
            stop.clone(),
            events.clone(),
            opts.clone(),
            pfx.to_path_buf(),
        );
        let handle = std::thread::spawn(move || watch(&p, &s, &e, &o));
        FakeSteam {
            stop,
            handle: Some(handle),
            events,
            opts,
        }
    }

    pub fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    pub fn count(&self, prefix: &str) -> usize {
        self.events()
            .iter()
            .filter(|e| e.starts_with(prefix))
            .count()
    }

    pub fn set_login(&self, l: Login) {
        self.opts.lock().unwrap().login = l;
    }
}

impl Drop for FakeSteam {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn ps_args(pid: u32) -> String {
    std::process::Command::new("/bin/ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn steam_dir(pfx: &Path) -> PathBuf {
    pfx.join("drive_c/Program Files (x86)/Steam")
}

fn append(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn now() -> String {
    // The log timestamp format (`[YYYY-MM-DD HH:MM:SS]`); the value does not matter here.
    "[2026-11-02 10:00:00]".into()
}

fn watch(
    pfx: &Path,
    stop: &AtomicBool,
    events: &Mutex<Vec<String>>,
    opts: &Mutex<FakeSteamOptions>,
) {
    let mut seen = BTreeSet::new();
    let mut starts = 0u32;
    let ev = |s: String| events.lock().unwrap().push(s);
    while !stop.load(Ordering::Relaxed) {
        let state = wtm_testkit::fakewine::StateDir::new(pfx);
        let live = state.live_clients();
        // Forget exited pids, so a reused pid is a new client.
        seen.retain(|p| live.iter().any(|(l, _)| l == p));
        for (pid, program) in live {
            // fake-wine writes `clients/<pid>` non-atomically: an empty read is retried.
            if program.is_empty() || !seen.insert(pid) {
                continue;
            }
            let name = program
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.contains("steamsetup") {
                let d = steam_dir(pfx);
                std::fs::create_dir_all(d.join("bin")).unwrap();
                std::fs::create_dir_all(d.join("public")).unwrap();
                std::fs::write(d.join("Steam.exe"), b"MZ fake steam").unwrap();
                std::fs::write(d.join("uninstall.exe"), b"MZ").unwrap();
                ev("setup".into());
            } else if name == "steam.exe" {
                let args = ps_args(pid);
                if args.contains("-shutdown") {
                    ev("shutdown".into());
                    kill_steam(&state);
                    // Steam clears its pid when it quits cleanly.
                    set_active_process(pfx, "pid", 0);
                } else if args.contains("steam://open/main") {
                    ev("show".into());
                    let _ = std::process::Command::new("/bin/kill")
                        .args(["-9", &pid.to_string()])
                        .status();
                } else {
                    starts += 1;
                    let o = opts.lock().unwrap().clone();
                    if o.kill_all_first_start && starts == 1 {
                        kill_steam(&state);
                        if let Some(s) = state.read_server() {
                            let _ = std::process::Command::new("/bin/kill")
                                .args(["-9", &s.pid.to_string()])
                                .status();
                        }
                        ev("killed-all".into());
                    } else if o.kill_server_first_start && starts == 1 {
                        if let Some(s) = state.read_server() {
                            let _ = std::process::Command::new("/bin/kill")
                                .args(["-9", &s.pid.to_string()])
                                .status();
                        }
                        ev("killed-server".into());
                    } else {
                        let silent = args.contains("-silent");
                        ev(format!("start silent={silent}"));
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            emulate(pfx, &args, &o)
                        }));
                        match r {
                            Ok(v) => ev(v),
                            Err(p) => ev(format!(
                                "emulate-panic: {}",
                                p.downcast_ref::<String>()
                                    .cloned()
                                    .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                                    .unwrap_or_default()
                            )),
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// `steam.exe -shutdown`: every Steam process of the prefix exits.
fn kill_steam(state: &wtm_testkit::fakewine::StateDir) {
    for (pid, program) in state.live_clients() {
        if program.to_ascii_lowercase().ends_with("steam.exe") {
            let _ = std::process::Command::new("/bin/kill")
                .args(["-9", &pid.to_string()])
                .status();
        }
    }
}

/// One client start, as the real bootstrapper and client log it (`fresh-pin` fixture shape).
fn emulate(pfx: &Path, args: &str, o: &FakeSteamOptions) -> String {
    let d = steam_dir(pfx);
    let logs = d.join("logs");
    let boot = logs.join("bootstrap_log.txt");
    let ts = now();
    let url = args
        .split_whitespace()
        .skip_while(|a| *a != "-overridepackageurl")
        .nth(1)
        .map(str::to_owned);
    let mut verdict = String::from("no-override");
    match url {
        Some(url) if o.honour_override => {
            let port: u16 = url
                .trim_start_matches("http://127.0.0.1:")
                .trim_end_matches('/')
                .parse()
                .unwrap();
            let mut h = Http::connect(port);
            let w32 = h
                .request("GET", "/steam_client_win32", &[])
                .map(|r| r.status);
            append(
                &boot,
                &format!(
                    "{ts} Startup - updater built May 20 2024 14:26:54\n\
                     {ts} 1. http://127.0.0.1:{port}, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'\n\
                     {ts} 2. https://cdn.steamstatic.com, /client/, Realm 'steamglobal', weight was 1, source = 'baked in'\n\
                     {ts} Downloading manifest: http://127.0.0.1:{port}/steam_client_win32\n\
                     {ts} Download failed: http error {} (127.0.0.1:{port}/steam_client_win32)\n\
                     {ts} Downloading manifest: https://cdn.steamstatic.com/client/steam_client_win32\n\
                     {ts} Downloaded new manifest: /client/steam_client_win32 version 1769731672, installed version 0, existing pending version 0\n\
                     {ts} Update complete, launching Steam...\n\n",
                    w32.unwrap_or(0)
                ),
            );
            // Stage 2 on the same (still usable) connection.
            let m = h
                .request("GET", "/steam_client_win64", &[])
                .expect("manifest");
            assert_eq!(m.status, 200);
            let manifest = ClientManifest::parse(&String::from_utf8_lossy(&m.body)).unwrap();
            let mut served = 0;
            let mut lines = format!(
                "{ts} Startup - updater built Jan 29 2026 14:35:32\n\
                 {ts} 1. http://127.0.0.1:{port}, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'\n\
                 {ts} 2. https://client-update.steamstatic.com, /, Realm 'steamglobal', weight was 1, source = 'baked in'\n\
                 {ts} Downloading manifest: http://127.0.0.1:{port}/steam_client_win64\n\
                 {ts} Downloaded new manifest: /steam_client_win64 version {}, installed version 0, existing pending version 0\n",
                manifest.version
            );
            for p in &manifest.packages {
                let v = p.preferred();
                let r = h
                    .request("GET", &format!("/{}", v.name), &[])
                    .expect("package");
                if r.status == 200 && sha(&r.body) == v.sha256 {
                    served += 1;
                }
                lines.push_str(&format!(
                    "{ts} Add pending download: http://127.0.0.1:{port}/{}\n",
                    v.name
                ));
            }
            lines.push_str(&format!(
                "{ts} Update complete, launching Steam...\n\n\
                 {ts} Startup - updater built Oct 13 2026 11:45:33\n\
                 {ts} 1. http://127.0.0.1:{port}, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'\n"
            ));
            append(&boot, &lines);
            std::fs::create_dir_all(d.join("package")).unwrap();
            std::fs::write(d.join("package/steam_client_win64.manifest"), &m.body).unwrap();
            std::fs::write(d.join("package/steam_client_win64.installed"), b"x").unwrap();
            verdict = format!(
                "override win32={} packages={served}/{}",
                w32.unwrap_or(0),
                manifest.packages.len()
            );
        }
        Some(_) => {
            // The bootstrapper ignores the override and takes Valve's live build.
            append(
                &boot,
                &format!(
                    "{ts} Startup - updater built Jan 29 2026 14:35:32\n\
                     {ts} 1. https://client-update.steamstatic.com, /, Realm 'steamglobal', weight was 1, source = 'baked in'\n\
                     {ts} Downloading manifest: https://client-update.steamstatic.com/steam_client_win64\n\
                     {ts} Downloaded new manifest: /steam_client_win64 version {v}, installed version 0, existing pending version 0\n\
                     {ts} Update complete, launching Steam...\n\n",
                    v = o.live_build
                ),
            );
            std::fs::create_dir_all(d.join("package")).unwrap();
            std::fs::write(
                d.join("package/steam_client_win64.manifest"),
                format!("\"win64\"\n{{\n\t\"version\"\t\t\"{}\"\n}}\n", o.live_build),
            )
            .unwrap();
            std::fs::write(d.join("package/steam_client_win64.installed"), b"x").unwrap();
            verdict = "live-fallback".into();
        }
        None => {
            let cfg = std::fs::read(d.join("steam.cfg")).unwrap_or_default();
            let line = if cfg.starts_with(b"BootStrapperInhibitAll=enable") {
                "Suppressing Steam update (BootStrapperInhibitAll)"
            } else {
                "Checking for update on startup"
            };
            append(
                &boot,
                &format!("{ts} Startup - updater built Oct 13 2026 11:45:33\n{ts} {line}\n\n"),
            );
        }
    }
    let version = std::fs::read_to_string(d.join("package/steam_client_win64.manifest"))
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut it = l.split('"').filter(|s| !s.trim().is_empty());
                match (it.next(), it.next()) {
                    (Some("version"), Some(v)) => Some(v.to_owned()),
                    _ => None,
                }
            })
        })
        .unwrap_or_default();
    std::thread::sleep(Duration::from_millis(100));
    let ui = logs.join("steamui_login.txt");
    let window = format!(
        "{ts} SP DesktopLoginWindow_uid0-'about:blan': WasHidden 1: (0, 0) 700x440\n\
         {ts} SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0) 700x440\n"
    );
    match o.login {
        // A remembered login goes through the network steps, never `WaitingForCredentials`.
        Login::Remembered => append(
            &ui,
            &format!(
                "{ts} Client version: {version}\n\
                 {ts} [ None ] SetLoginState: WaitingForNetwork - OK\n\
                 {ts} [ None ] SetLoginState: WaitingForServerResponse - OK\n"
            ),
        ),
        Login::RememberedSlow => append(
            &ui,
            &format!(
                "{ts} Client version: {version}\n{ts} [ None ] SetLoginState: WaitingForNetwork - OK\n"
            ),
        ),
        Login::WindowStays => append(&ui, &format!("{ts} Client version: {version}\n")),
        _ => append(
            &ui,
            &format!(
                "{ts} Client version: {version}\n{ts} [ None ] SetLoginState: WaitingForCredentials - OK\n"
            ),
        ),
    }
    match o.login {
        Login::Window | Login::WindowStays => append(&logs.join("webhelper.txt"), &window),
        Login::Remembered | Login::RememberedSlow => {
            append(&logs.join("webhelper.txt"), &window);
            let later = if o.login == Login::RememberedSlow {
                std::thread::sleep(SLOW_LOGIN_DELAY);
                append(
                    &ui,
                    "[2026-11-02 10:00:20] [ None ] SetLoginState: WaitingForServerResponse - OK\n",
                );
                "[2026-11-02 10:00:21]"
            } else {
                std::thread::sleep(AUTO_LOGIN_DELAY);
                "[2026-11-02 10:00:01]"
            };
            set_active_user(pfx, 0x0a1b_2c3d);
            append(
                &logs.join("connection_log.txt"),
                &format!("{later} [Logged On, 0, 0] [U:1:1234] LogOnResponse() received OK\n"),
            );
            append(
                &ui,
                &format!(
                    "{later} [ None ] SetLoginState: WaitingForLibraryReady - OK\n\
                     {later} [ None ] SetLoginState: Success - OK\n"
                ),
            );
        }
        Login::LoggedOn => {
            set_active_user(pfx, 0x0a1b_2c3d);
            append(
                &logs.join("connection_log.txt"),
                &format!("{ts} [Logged On, 0, 0] [U:1:1234] LogOnResponse() received OK\n"),
            );
        }
        Login::Nothing => {}
    }
    verdict
}

/// Sets `HKCU\Software\Valve\Steam\ActiveProcess\ActiveUser` in fake Wine's registry.
pub fn set_active_user(pfx: &Path, user: u32) {
    set_active_process(pfx, "ActiveUser", user);
}

/// `HKCU\Software\Valve\Steam\ActiveProcess\ActiveUser` as fake Wine's registry holds it;
/// `None` when the value (or the registry) is not there.
pub fn active_user(pfx: &Path) -> Option<u32> {
    let b = std::fs::read(pfx.join(".fake-wine/registry.json")).ok()?;
    let store: wtm_testkit::registry::RegStore = serde_json::from_slice(&b).ok()?;
    match store.get(
        &wtm_testkit::registry::hive_key(Hive::User, "Software\\Valve\\Steam\\ActiveProcess"),
        "ActiveUser",
    )? {
        RegData::Dword(v) => Some(*v),
        _ => None,
    }
}

/// Sets a dword under `HKCU\Software\Valve\Steam\ActiveProcess` in fake Wine's registry.
pub fn set_active_process(pfx: &Path, name: &str, v: u32) {
    let dir = pfx.join(".fake-wine");
    std::fs::create_dir_all(&dir).unwrap();
    let lock = dir.join("registry.lock");
    let t0 = Instant::now();
    while std::fs::create_dir(&lock).is_err() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = dir.join("registry.json");
    let mut store: wtm_testkit::registry::RegStore = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    store.add(
        &wtm_testkit::registry::hive_key(Hive::User, "Software\\Valve\\Steam\\ActiveProcess"),
        Some(name),
        Some(RegData::Dword(v)),
    );
    std::fs::write(&path, serde_json::to_vec_pretty(&store).unwrap()).unwrap();
    let _ = std::fs::remove_dir(&lock);
}

// ---------------------------------------------------------------------------------------------
// the log lines of a future

/// The events logged while a future runs (`tracing::instrument::WithSubscriber`), as their
/// message and their other fields (` name=value`, in the order they were logged).
#[derive(Clone, Default)]
pub struct Logged(Arc<Mutex<Vec<(String, String)>>>);

impl Logged {
    /// The fields of every line whose message is `message`.
    pub fn lines(&self, message: &str) -> Vec<String> {
        let all = self.0.lock().unwrap();
        all.iter()
            .filter(|(m, _)| m == message)
            .map(|(_, f)| f.trim_start().to_owned())
            .collect()
    }
}

struct Fields<'a>(&'a mut String, &'a mut String);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            *self.0 = format!("{value:?}");
        } else {
            self.1.push_str(&format!(" {}={value:?}", field.name()));
        }
    }
}

impl tracing::Subscriber for Logged {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let (mut m, mut f) = (String::new(), String::new());
        event.record(&mut Fields(&mut m, &mut f));
        self.0.lock().unwrap().push((m, f));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
