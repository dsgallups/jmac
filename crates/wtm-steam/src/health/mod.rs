//! The Windows Steam client's health, read from files (ARCHITECTURE §12.2 step 12): the client's
//! own logs (`bootstrap_log.txt`, `webhelper.txt`, `steamui_login.txt`, `connection_log.txt`),
//! its install markers (`package/steam_client_win64.{installed,manifest}`), the registry
//! (`ActiveProcess\ActiveUser`), and our log of the client's Wine output for the signatures of
//! `catalog/signatures.toml`.
//!
//! Nothing here starts Wine or reads a token: `config.vdf`, `local.vdf`, `loginusers.vdf` and
//! `userdata/` are never opened (§12.1).
//!
//! Owner: WP-1.8b (Team Steam B).

pub mod bootstrap;
pub mod registry;

use std::path::{Path, PathBuf};
use wtm_model::catalog::{LogSource, SignatureClass, SignaturesFile};
use wtm_model::{SignatureId, SteamClientState};

pub use registry::ActiveProcess;

/// `drive_c/Program Files (x86)/Steam`, relative to the `WINEPREFIX`.
pub const STEAM_DIR: &str = "drive_c/Program Files (x86)/Steam";
/// The directory [`wtm_model::STEAM_EXE_DOS`] goes through, relative to the `WINEPREFIX`.
pub const STEAM_ALIAS: &str = "drive_c/Tools/Launcher.exe";
/// Where [`STEAM_ALIAS`] points, relative to its parent: [`STEAM_DIR`].
const STEAM_ALIAS_TARGET: &str = "../Program Files (x86)/Steam";

/// The files of one Steam install, under a `WINEPREFIX`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamFiles {
    pfx: PathBuf,
    dir: PathBuf,
}

/// The lengths of the client's logs at the start of a run, so only this run's lines count (a
/// re-run's `webhelper.txt` already shows an old login window).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Baseline {
    pub bootstrap: u64,
    pub webhelper: u64,
    pub steamui_login: u64,
    pub connection: u64,
}

/// What the logs show for the pin (the three WP-0R.4 gates, ARCHITECTURE §12.2 step 9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinEvidence {
    /// The last `Client version: N` in `steamui_login.txt`.
    pub client_version: Option<u32>,
    /// Lines with `source = '-overridepackageurl'` in `bootstrap_log.txt`.
    pub override_lines: u32,
    /// Lines that fetched `client-update.steamstatic.com/steam_client_win64` (must be 0).
    pub cdn_win64_manifest_fetches: u32,
    pub sessions: u32,
    /// The last session logged `Suppressing Steam update` (`steam.cfg` holds the pin).
    pub last_session_suppressed: bool,
}

impl PinEvidence {
    /// All three gates for `build`.
    pub fn holds(&self, build: u32) -> bool {
        self.client_version == Some(build)
            && self.override_lines > 0
            && self.cdn_win64_manifest_fetches == 0
    }

    /// Which gate failed, for messages.
    pub fn why_not(&self, build: u32) -> Vec<String> {
        let mut v = Vec::new();
        if self.client_version != Some(build) {
            v.push(format!(
                "steamui_login.txt reports client version {} (expected {build})",
                self.client_version
                    .map_or_else(|| "none".to_owned(), |c| c.to_string())
            ));
        }
        if self.override_lines == 0 {
            v.push("bootstrap_log.txt never used -overridepackageurl".to_owned());
        }
        if self.cdn_win64_manifest_fetches > 0 {
            v.push(format!(
                "bootstrap_log.txt fetched the live manifest from Valve {} time(s)",
                self.cdn_win64_manifest_fetches
            ));
        }
        v
    }
}

/// What the client's logs show since a [`Baseline`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunSignals {
    /// Valve's login window is up and no logon was logged after it ([`login_window_waiting`]):
    /// its last visibility line says `DesktopLoginWindow … WasHidden 0`. Whether it waits for
    /// the user is the run's call (`client::run`): a remembered login shows it for about a second.
    pub login_window: bool,
    /// `Client version: N` written by this run.
    pub client_version: Option<u32>,
    /// `SetLoginState: WaitingForCredentials`.
    pub waiting_for_credentials: bool,
    /// The client says a login is on its way behind the login window ([`login_in_progress`]):
    /// its last login step since the window waits for the network, the server or the library.
    pub login_in_progress: bool,
    /// The connection log shows a logged-on session.
    pub logged_on: bool,
    /// A bootstrapper session of this run is still downloading or installing.
    pub updating: bool,
    /// A `steam-client` signature that means the client is broken (`killing unresponsive
    /// browser`), with its id.
    pub broken: Option<SignatureId>,
}

impl SteamFiles {
    pub fn new(pfx: impl Into<PathBuf>) -> SteamFiles {
        let pfx = pfx.into();
        let dir = pfx.join(STEAM_DIR);
        SteamFiles { pfx, dir }
    }

    pub fn pfx(&self) -> &Path {
        &self.pfx
    }

    /// `…/Program Files (x86)/Steam`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn logs(&self) -> PathBuf {
        self.dir.join("logs")
    }

    pub fn log(&self, name: &str) -> PathBuf {
        self.logs().join(name)
    }

    pub fn steam_cfg(&self) -> PathBuf {
        self.dir.join("steam.cfg")
    }

    /// `config/config.vdf`: the client's settings and its login cache, so it is never logged.
    pub fn config_vdf(&self) -> PathBuf {
        self.dir.join("config").join("config.vdf")
    }

    pub fn user_reg(&self) -> PathBuf {
        self.pfx.join("user.reg")
    }

    /// Creates the [`STEAM_ALIAS`] link that [`wtm_model::STEAM_EXE_DOS`] starts through. A correct
    /// link is left alone and a stale link replaced, since that path is ours; a real file or
    /// directory there is an error, never removed.
    pub fn ensure_alias(&self) -> std::io::Result<()> {
        let link = self.pfx.join(STEAM_ALIAS);
        match std::fs::read_link(&link) {
            Ok(t) if t == Path::new(STEAM_ALIAS_TARGET) => return Ok(()),
            Ok(_) => std::fs::remove_file(&link)?,
            Err(_) => {}
        }
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::os::unix::fs::symlink(STEAM_ALIAS_TARGET, &link)
    }

    /// `package/steam_client_win64.installed`: the bootstrap finished an install.
    pub fn installed_marker(&self) -> PathBuf {
        self.dir.join("package/steam_client_win64.installed")
    }

    /// `package/steam_client_win64.manifest`: the manifest of the installed build.
    pub fn installed_manifest(&self) -> PathBuf {
        self.dir.join("package/steam_client_win64.manifest")
    }

    /// `Steam.exe` (as `SteamSetup /S` writes it) or `steam.exe`, if present.
    pub fn exe(&self) -> Option<PathBuf> {
        let rd = std::fs::read_dir(&self.dir).ok()?;
        rd.flatten().map(|e| e.path()).find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("steam.exe"))
                && p.is_file()
        })
    }

    /// `SteamSetup /S` has run.
    pub fn installed(&self) -> bool {
        self.exe().is_some()
    }

    /// The bootstrap completed an install of the win64 client.
    pub fn bootstrapped(&self) -> bool {
        self.installed_marker().is_file()
    }

    /// The installed client build, from `package/steam_client_win64.manifest`.
    pub fn installed_build(&self) -> Option<u32> {
        if !self.bootstrapped() {
            return None;
        }
        let text = read_lossy(&self.installed_manifest())?;
        text.lines().find_map(|l| {
            let mut it = l.split('"').filter(|s| !s.trim().is_empty());
            match (it.next(), it.next()) {
                (Some("version"), Some(v)) => v.trim().parse().ok(),
                _ => None,
            }
        })
    }

    /// Whether Valve's login window waits for the user now, for a client this process did not
    /// start (no [`Baseline`] separates a run's lines): [`login_window_waiting`] and no
    /// [`login_in_progress`], on the last [`LOG_TAIL`] bytes of `webhelper.txt`,
    /// `steamui_login.txt` and `connection_log.txt` ([`read_last`]). Blocking file reads: an
    /// async caller runs it in `spawn_blocking` (`SteamClient::status_of`).
    pub fn login_window_waiting_now(&self) -> bool {
        let log = |n: &str| read_last(&self.log(n), LOG_TAIL);
        let (web, ui) = (log("webhelper.txt"), log("steamui_login.txt"));
        login_window_waiting(&web, &ui, &log("connection_log.txt")) && !login_in_progress(&web, &ui)
    }

    /// `ActiveProcess` as `user.reg` last saved it.
    pub fn saved_active_process(&self) -> ActiveProcess {
        read_lossy(&self.user_reg())
            .map(|t| registry::active_process_from_hive(&t))
            .unwrap_or_default()
    }

    pub fn baseline(&self) -> Baseline {
        let len = |n: &str| std::fs::metadata(self.log(n)).map_or(0, |m| m.len());
        Baseline {
            bootstrap: len("bootstrap_log.txt"),
            webhelper: len("webhelper.txt"),
            steamui_login: len("steamui_login.txt"),
            connection: len("connection_log.txt"),
        }
    }

    /// The pin evidence over the whole logs.
    pub fn evidence(&self) -> PinEvidence {
        let boot = read_lossy(&self.log("bootstrap_log.txt")).unwrap_or_default();
        let ui = read_lossy(&self.log("steamui_login.txt")).unwrap_or_default();
        let sessions = bootstrap::sessions(&boot);
        PinEvidence {
            client_version: client_versions(&ui).last().copied(),
            override_lines: bootstrap::override_lines(&boot),
            cdn_win64_manifest_fetches: bootstrap::cdn_win64_manifest_fetches(&boot),
            sessions: u32::try_from(sessions.len()).unwrap_or(u32::MAX),
            last_session_suppressed: sessions.last().is_some_and(|s| s.suppressed),
        }
    }

    /// The signals in the logs since `base`.
    pub fn signals(&self, base: &Baseline, sigs: &ClientSignatures) -> RunSignals {
        let web = tail(&self.log("webhelper.txt"), base.webhelper);
        let ui = tail(&self.log("steamui_login.txt"), base.steamui_login);
        let boot = tail(&self.log("bootstrap_log.txt"), base.bootstrap);
        let conn = tail(&self.log("connection_log.txt"), base.connection);
        let mut broken = None;
        for (source, text) in [
            (LogSource::SteamWebhelper, &web),
            (LogSource::SteamBootstrap, &boot),
            (LogSource::SteamUiLogin, &ui),
            (LogSource::SteamConnection, &conn),
        ] {
            if broken.is_none() {
                broken = sigs.broken_in(source, text);
            }
        }
        RunSignals {
            login_window: login_window_waiting(&web, &ui, &conn),
            client_version: client_versions(&ui).last().copied(),
            waiting_for_credentials: ui.contains("SetLoginState: WaitingForCredentials"),
            login_in_progress: login_in_progress(&web, &ui),
            logged_on: logged_on(&conn) || ui.lines().any(ui_logon_line),
            updating: bootstrap::sessions(&boot)
                .last()
                .is_some_and(bootstrap::Session::in_progress),
            broken,
        }
    }
}

/// A file's text, decoding invalid UTF-8 leniently (Steam writes stray bytes).
pub fn read_lossy(p: &Path) -> Option<String> {
    std::fs::read(p)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The text a file gained since it was `from` bytes long (all of it if it shrank: rotated).
pub fn tail(p: &Path, from: u64) -> String {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let Ok(mut f) = std::fs::File::open(p) else {
        return String::new();
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let start = if len < from { 0 } else { from };
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut b = Vec::new();
    let _ = f.read_to_end(&mut b);
    String::from_utf8_lossy(&b).into_owned()
}

/// How much of each log's end a state read without a run of its own reads
/// ([`SteamFiles::login_window_waiting_now`]): the login window's last visibility line, the last
/// logon and the login steps since the window are near the end, and `webhelper.txt` alone grows
/// to megabytes over a prefix's life (about 2 MB in the dev prefix on 2026-11-28), which a
/// follow's look every 2 s (`client::follow`) would otherwise read whole.
pub const LOG_TAIL: u64 = 256 * 1024;

/// A file's last `max` bytes as text (all of it when shorter), from the first whole line in
/// them: a line the cut falls inside is left out. Empty when the file cannot be read.
pub fn read_last(p: &Path, max: u64) -> String {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let Ok(mut f) = std::fs::File::open(p) else {
        return String::new();
    };
    let len = f.metadata().map_or(0, |m| m.len());
    // From one byte before the cut, which tells whether the cut falls at a line's start.
    let from = len.saturating_sub(max.saturating_add(1));
    if f.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut b = Vec::new();
    let _ = f.take(max.saturating_add(1)).read_to_end(&mut b);
    if len > max {
        match b.iter().position(|&c| c == b'\n') {
            Some(i) => {
                b.drain(..=i);
            }
            None => b.clear(),
        }
    }
    String::from_utf8_lossy(&b).into_owned()
}

/// Every `Client version: N` in `steamui_login.txt` text, in order.
pub fn client_versions(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| {
            let (_, rest) = l.split_once("Client version: ")?;
            rest.split_whitespace().next()?.parse().ok()
        })
        .collect()
}

/// Valve's login window became visible (`SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0`).
/// Matched on the window id rather than its localised title.
pub fn login_window_shown(webhelper: &str) -> bool {
    webhelper
        .lines()
        .any(|l| l.contains("DesktopLoginWindow") && l.contains("WasHidden 0"))
}

/// The login window's last visibility line (`DesktopLoginWindow … WasHidden <0|1>`), if any.
fn last_login_window_line(webhelper: &str) -> Option<&str> {
    webhelper
        .lines()
        .rev()
        .find(|l| l.contains("DesktopLoginWindow") && l.contains("WasHidden "))
}

/// Whether Valve's login window is up now: its last visibility line says `WasHidden 0`.
pub fn login_window_visible(webhelper: &str) -> bool {
    last_login_window_line(webhelper).is_some_and(|l| l.contains("WasHidden 0"))
}

/// Whether Valve's login window is up with no logon logged after it: its last visibility line
/// says `WasHidden 0`, and neither `connection_log.txt` nor `steamui_login.txt` logged a logon
/// (a logon response that says `OK`, [`logged_on`]; `SetLoginState: Success`) in a later second.
/// A line that only carries the logged-on CM state (`[Logged On, …] LogOff()`, a sign-out's) is
/// no logon. The current client shows the
/// window for about a second while a remembered login logs on and writes no `WasHidden 1` for it
/// afterwards (2026-11-28 in the dev prefix: `WasHidden 0` at 14:32:22, `[Logged On` at
/// 14:32:23, `SetLoginState: Success` at 14:32:24), so a logon after the window says it has gone.
/// A window shown after the last logon (a client that never logged on, or one the user signed out
/// of) still counts, and so does a logon in the same second as the window, since the stamps have a
/// second's resolution. A window line without a stamp counts as up.
///
/// Used on this run's lines (`SteamFiles::signals`) and, for a client this process did not
/// start, on the logs' last [`LOG_TAIL`] bytes ([`SteamFiles::login_window_waiting_now`]).
pub fn login_window_waiting(webhelper: &str, steamui_login: &str, connection_log: &str) -> bool {
    let Some(shown) = last_login_window_line(webhelper).filter(|l| l.contains("WasHidden 0"))
    else {
        return false;
    };
    let Some(at) = line_stamp(shown) else {
        return true;
    };
    let last_logon = |text: &str, is: fn(&str) -> bool| -> Option<String> {
        text.lines()
            .rev()
            .filter(|l| is(l))
            .find_map(line_stamp)
            .map(str::to_owned)
    };
    let later = |s: Option<String>| s.is_some_and(|s| s.as_str() > at);
    !(later(last_logon(connection_log, connection_logon_line))
        || later(last_logon(steamui_login, ui_logon_line)))
}

/// The `SetLoginState:` steps of a login on its way to logged on. A remembered login goes
/// `WaitingForNetwork`, `WaitingForServerResponse`, `WaitingForLibraryReady`, then `Success`
/// (every start in the dev prefix from 2026-11-22 to 2026-11-28), and so does the user's own
/// sign-in once they have entered it.
const LOGIN_STEPS_ON_THE_WAY: [&str; 3] = [
    "WaitingForNetwork",
    "WaitingForServerResponse",
    "WaitingForLibraryReady",
];

/// The step a `steamui_login.txt` line sets (`… SetLoginState: <step> - OK`), if it sets one.
fn login_step(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("SetLoginState: ")?;
    rest.split_whitespace().next()
}

/// Whether a login is on its way behind Valve's login window: the window is up (its last
/// visibility line says `WasHidden 0`) and the last login step `steamui_login.txt` logged in the
/// window's second or later waits for the network, the server or the library
/// (`LOGIN_STEPS_ON_THE_WAY`). A remembered login can take a while there: in the dev prefix, four
/// starts in a row on 2026-11-22 took 21-22 s from the window to `[Logged On`, 20 s of it waiting
/// for the network, and on 2026-11-28 a `-silent` start's window was visible from the
/// `WaitingForNetwork` second on. A client that asks for credentials after the window (signed
/// out, or a remembered login that failed) has `WaitingForCredentials` as its last step, so its
/// login is not on its way. A step logged before the window's second (an earlier client's) does
/// not count; a window line without a stamp takes the last step of all.
pub fn login_in_progress(webhelper: &str, steamui_login: &str) -> bool {
    let Some(shown) = last_login_window_line(webhelper).filter(|l| l.contains("WasHidden 0"))
    else {
        return false;
    };
    let at = line_stamp(shown);
    steamui_login
        .lines()
        .rev()
        .take_while(|l| at.is_none_or(|at| line_stamp(l).is_none_or(|s| s >= at)))
        .find_map(login_step)
        .is_some_and(|s| LOGIN_STEPS_ON_THE_WAY.contains(&s))
}

/// The `[YYYY-MM-DD HH:MM:SS]` stamp a line of Steam's logs starts with (the client's local time):
/// fixed width, so two stamps compare as strings.
pub fn line_stamp(line: &str) -> Option<&str> {
    let s = line.get(..21)?;
    let ok = s.bytes().enumerate().all(|(i, b)| match i {
        0 => b == b'[',
        5 | 8 => b == b'-',
        11 => b == b' ',
        14 | 17 => b == b':',
        20 => b == b']',
        _ => b.is_ascii_digit(),
    });
    ok.then_some(s)
}

/// A `connection_log.txt` line that says a CM logon succeeded: the logon response
/// (`RecvMsgClientLogOnResponse() : … 'OK'`, `LogOnResponse() received OK`) with `OK` as its
/// result. Not the CM state a line starts with: Steam prefixes every line with it, so every line
/// of a logged-on session says `[Logged On, …]`, the `LogOff()` line of each logoff included, and
/// a refused logon answers `'Try another CM'` or `'Failure'` (docs/spikes/03-steam.md).
fn connection_logon_line(l: &str) -> bool {
    l.split_once("LogOnResponse").is_some_and(|(_, rest)| {
        rest.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "OK")
    })
}

/// A `steamui_login.txt` line that says the login finished: `SetLoginState: Success` (the last
/// step of this client build's login, after `WaitingForLibraryReady`) or `SetLoginState: LoggedOn`.
fn ui_logon_line(l: &str) -> bool {
    l.contains("SetLoginState: Success") || l.contains("SetLoginState: LoggedOn")
}

/// `connection_log.txt` shows a CM logon that succeeded (its logon response says `OK`).
pub fn logged_on(connection_log: &str) -> bool {
    connection_log.lines().any(connection_logon_line)
}

/// The catalog's signatures that the client host acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSignatures {
    /// "wineserver died" (§7.6, CCR-0R.4-2): matched in the client's Wine output.
    pub server_died: Vec<(SignatureId, Vec<String>)>,
    /// Class `steam-client` signatures that mean the client is broken, by log.
    pub broken: Vec<(SignatureId, LogSource, Vec<String>)>,
}

/// Ids of the "wineserver died" pair in `catalog/signatures.toml` (CCR-0R.4-2).
pub const SERVER_DIED_IDS: [&str; 2] = ["wineserver-died", "wineserver-died-orphan"];
/// The `steam-client` signatures that mean a broken client (§7.6 "Steam client crash"). The pin
/// fallback (`steam-pin-fallback`) is a provisioning verdict, checked through [`PinEvidence`].
pub const BROKEN_IDS: [&str; 1] = ["steam-webhelper-unresponsive"];

impl ClientSignatures {
    /// From the catalog's `signatures.toml`; falls back to [`ClientSignatures::builtin`] for any
    /// id the catalog lacks.
    pub fn from_catalog(file: &SignaturesFile) -> ClientSignatures {
        let builtin = ClientSignatures::builtin();
        let mut server_died = Vec::new();
        for (id, strings) in builtin.server_died {
            let s = file
                .signatures
                .iter()
                .find(|s| s.id == id && s.class == SignatureClass::Crash)
                .map_or(strings, |s| s.contains.clone());
            server_died.push((id, s));
        }
        let mut broken = Vec::new();
        for (id, source, strings) in builtin.broken {
            let s = file
                .signatures
                .iter()
                .find(|s| s.id == id && s.class == SignatureClass::SteamClient)
                .map_or((source, strings), |s| (s.source, s.contains.clone()));
            broken.push((id, s.0, s.1));
        }
        ClientSignatures {
            server_died,
            broken,
        }
    }

    /// The strings of `catalog/signatures.toml` at M1 (and the fake-Wine strings of the testkit).
    pub fn builtin() -> ClientSignatures {
        let id = |s: &str| SignatureId::new(s).ok();
        let mut server_died = Vec::new();
        if let Some(i) = id(SERVER_DIED_IDS[0]) {
            server_died.push((
                i,
                vec!["Assertion failed: (info->count), function enum_tcp_connections".to_owned()],
            ));
        }
        if let Some(i) = id(SERVER_DIED_IDS[1]) {
            server_died.push((
                i,
                vec![
                    "err:sync:server_register_wait Failed to send server register wait: 0x10000003"
                        .to_owned(),
                ],
            ));
        }
        let mut broken = Vec::new();
        if let Some(i) = id(BROKEN_IDS[0]) {
            broken.push((
                i,
                LogSource::SteamWebhelper,
                vec!["killing unresponsive browser".to_owned()],
            ));
        }
        ClientSignatures {
            server_died,
            broken,
        }
    }

    /// The "wineserver died" signature in a chunk of the client's Wine output, if any.
    pub fn server_died_in(&self, text: &str) -> Option<SignatureId> {
        self.server_died.iter().find_map(|(id, strings)| {
            text.lines()
                .any(|l| strings.iter().any(|s| l.contains(s.as_str())))
                .then(|| id.clone())
        })
    }

    fn broken_in(&self, source: LogSource, text: &str) -> Option<SignatureId> {
        self.broken.iter().find_map(|(id, src, strings)| {
            (*src == source
                && text
                    .lines()
                    .any(|l| strings.iter().any(|s| l.contains(s.as_str()))))
            .then(|| id.clone())
        })
    }
}

/// Reads new complete lines of a growing file (our log of the client's Wine output), so each
/// poll scans only what was appended.
#[derive(Debug, Clone)]
pub struct LineTail {
    path: PathBuf,
    offset: u64,
}

impl LineTail {
    /// Starts at the file's current end.
    pub fn at_end(path: impl Into<PathBuf>) -> LineTail {
        let path = path.into();
        let offset = std::fs::metadata(&path).map_or(0, |m| m.len());
        LineTail { path, offset }
    }

    /// Text appended since the last call, up to the last newline.
    pub fn next_chunk(&mut self) -> String {
        let all = tail(&self.path, self.offset);
        let Some(end) = all.rfind('\n') else {
            return String::new();
        };
        let len = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        if len < self.offset {
            self.offset = 0;
        }
        self.offset += (end + 1) as u64;
        all[..=end].to_owned()
    }
}

/// The client's state from what the files and the process probe say (§12.2 step 12: absent,
/// stopped, starting, needs login, ready, updating, broken).
pub fn derive_state(
    installed: bool,
    running: bool,
    signals: &RunSignals,
    active: ActiveProcess,
    broken: bool,
) -> SteamClientState {
    if !installed {
        return SteamClientState::Absent;
    }
    if !running {
        return if broken {
            SteamClientState::Broken
        } else {
            SteamClientState::Stopped
        };
    }
    if signals.broken.is_some() {
        SteamClientState::Broken
    } else if active.logged_on() {
        SteamClientState::Ready
    } else if signals.login_window {
        SteamClientState::NeedsLogin
    } else if signals.updating {
        SteamClientState::Updating
    } else {
        SteamClientState::Starting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_install(dir: &Path, which: &str) -> SteamFiles {
        let f = SteamFiles::new(dir.join("pfx"));
        std::fs::create_dir_all(f.logs()).unwrap();
        for n in ["bootstrap_log.txt", "steamui_login.txt", "webhelper.txt"] {
            let src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/health/testdata")
                .join(which)
                .join(n);
            if src.exists() {
                std::fs::copy(src, f.log(n)).unwrap();
            }
        }
        f
    }

    #[test]
    fn client_health_pin_evidence_on_the_wp_0r_4_logs() {
        let t = tempfile::tempdir().unwrap();
        let pin = fixture_install(t.path(), "fresh-pin");
        let e = pin.evidence();
        assert_eq!(e.client_version, Some(1_791_918_634));
        assert!(e.holds(1_791_918_634), "{:?}", e.why_not(1_791_918_634));
        assert!(!e.holds(1_792_618_285));
        assert_eq!(e.sessions, 3);
        let t2 = tempfile::tempdir().unwrap();
        let live = fixture_install(t2.path(), "fresh-live");
        let e = live.evidence();
        assert_eq!(e.client_version, Some(1_792_618_285));
        assert!(!e.holds(1_792_618_285));
        let why = e.why_not(1_792_618_285).join("; ");
        assert!(why.contains("never used -overridepackageurl"), "{why}");
        assert!(why.contains("live manifest from Valve"), "{why}");
    }

    #[test]
    fn client_health_signals_count_only_this_runs_lines() {
        let t = tempfile::tempdir().unwrap();
        let f = fixture_install(t.path(), "fresh-pin");
        let sigs = ClientSignatures::builtin();
        let s = f.signals(&Baseline::default(), &sigs);
        assert!(s.login_window);
        assert_eq!(s.client_version, Some(1_791_918_634));
        assert!(!s.updating && s.broken.is_none() && !s.logged_on);
        // A second run: nothing new yet, so the old login window does not count.
        let base = f.baseline();
        let s = f.signals(&base, &sigs);
        assert!(!s.login_window && s.client_version.is_none());
        // Steam appends this run's lines.
        let append = |n: &str, text: &str| {
            use std::io::Write as _;
            let mut o = std::fs::OpenOptions::new()
                .append(true)
                .open(f.log(n))
                .unwrap();
            o.write_all(text.as_bytes()).unwrap();
        };
        append(
            "webhelper.txt",
            "[2026-11-02 10:00:00] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0) 700x440\n",
        );
        append(
            "steamui_login.txt",
            "[2026-11-02 10:00:01] Client version: 1791918634\n[2026-11-02 10:00:01] [ None ] SetLoginState: WaitingForCredentials - OK\n",
        );
        let s = f.signals(&base, &sigs);
        assert!(s.login_window && s.waiting_for_credentials);
        assert_eq!(s.client_version, Some(1_791_918_634));
        // A rotated (shorter) file counts from its start.
        std::fs::write(f.log("webhelper.txt"), "x killing unresponsive browser\n").unwrap();
        let s = f.signals(&base, &sigs);
        assert_eq!(
            s.broken.as_ref().map(SignatureId::as_str),
            Some("steam-webhelper-unresponsive")
        );
    }

    #[test]
    fn client_health_install_markers_and_build() {
        let t = tempfile::tempdir().unwrap();
        let f = SteamFiles::new(t.path().join("pfx"));
        assert!(!f.installed() && !f.bootstrapped() && f.installed_build().is_none());
        std::fs::create_dir_all(f.dir().join("package")).unwrap();
        std::fs::write(f.dir().join("Steam.exe"), b"MZ").unwrap();
        assert!(f.installed());
        assert!(f.exe().unwrap().ends_with("Steam.exe"));
        std::fs::write(
            f.installed_manifest(),
            "\"win64\"\n{\n\t\"version\"\t\t\"1791918634\"\n}\n",
        )
        .unwrap();
        assert!(f.installed_build().is_none(), "no .installed marker yet");
        std::fs::write(f.installed_marker(), b"x").unwrap();
        assert_eq!(f.installed_build(), Some(1_791_918_634));
    }

    #[test]
    fn client_health_state_derivation() {
        let none = RunSignals::default();
        let off = ActiveProcess::default();
        assert_eq!(
            derive_state(false, false, &none, off, false),
            SteamClientState::Absent
        );
        assert_eq!(
            derive_state(true, false, &none, off, false),
            SteamClientState::Stopped
        );
        assert_eq!(
            derive_state(true, false, &none, off, true),
            SteamClientState::Broken
        );
        assert_eq!(
            derive_state(true, true, &none, off, false),
            SteamClientState::Starting
        );
        let login = RunSignals {
            login_window: true,
            ..RunSignals::default()
        };
        assert_eq!(
            derive_state(true, true, &login, off, false),
            SteamClientState::NeedsLogin
        );
        let on = ActiveProcess {
            active_user: Some(42),
            pid: Some(1),
        };
        assert_eq!(
            derive_state(true, true, &login, on, false),
            SteamClientState::Ready
        );
        let upd = RunSignals {
            updating: true,
            ..RunSignals::default()
        };
        assert_eq!(
            derive_state(true, true, &upd, off, false),
            SteamClientState::Updating
        );
        assert_eq!(
            derive_state(true, true, &none, off, false).key(),
            "starting"
        );
        assert_eq!(
            derive_state(true, true, &login, off, false).key(),
            "login_required"
        );
    }

    #[test]
    fn client_health_signatures_follow_the_catalog() {
        let text = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog/signatures.toml"),
        )
        .unwrap();
        let file: SignaturesFile = toml::from_str(&text).unwrap();
        let sigs = ClientSignatures::from_catalog(&file);
        assert_eq!(
            sigs,
            ClientSignatures::builtin(),
            "builtin strings follow the catalog"
        );
        let out =
            "0124:err:sync:server_register_wait Failed to send server register wait: 0x10000003\n";
        assert_eq!(
            sigs.server_died_in(out).as_ref().map(SignatureId::as_str),
            Some("wineserver-died-orphan")
        );
        // The fake wineserver's line (testkit `SERVER_DIED`) matches too.
        assert!(
            sigs.server_died_in(wtm_testkit::script::SERVER_DIED)
                .is_some()
        );
        assert!(sigs.server_died_in("all good\n").is_none());
    }

    #[test]
    fn client_health_login_window_visibility_follows_its_last_line() {
        let shown = "x SP DesktopLoginWindow_uid0-'about:blan': WasHidden 1: (0, 0)\n\
                     x SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0)\n";
        assert!(login_window_visible(shown) && login_window_shown(shown));
        let hidden =
            format!("{shown}x SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 1: (0, 0)\n");
        assert!(!login_window_visible(&hidden));
        assert!(login_window_shown(&hidden), "it was shown in this text");
        assert!(!login_window_visible(""));
    }

    /// The auto-login of 2026-11-28 (the dev prefix's logs, as markers and stamps): the current
    /// client shows its login window for about a second while a remembered login logs on, and
    /// writes no `WasHidden 1` for it afterwards. A logon logged after the window means it has
    /// gone; a window after the last logon, or in its second, still waits.
    #[test]
    fn client_health_a_logon_after_the_login_window_means_it_has_gone() {
        let web = "[2026-11-28 14:32:22] SP DesktopLoginWindow_uid0-'about:blan': WasHidden 1: (0, 0)\n\
                   [2026-11-28 14:32:22] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0)\n";
        let ui_auto = "[2026-11-28 14:32:22] Client version: 1791918634\n\
                       [2026-11-28 14:32:22] [ None ] SetLoginState: WaitingForNetwork - OK\n\
                       [2026-11-28 14:32:24] [ None ] SetLoginState: Success - OK\n";
        let conn_on = "[2026-11-28 14:32:22] [Logged Off, 0, 0] connecting\n\
                       [2026-11-28 14:32:23] [Logged On, 0, 0] [U:1:1234] LogOnResponse() received OK\n";
        assert!(login_window_visible(web), "the last line says shown");
        assert!(login_window_waiting(web, "", ""), "nothing logged on yet");
        // Either log's logon, a second later, says the window has gone.
        assert!(!login_window_waiting(web, "", conn_on));
        assert!(!login_window_waiting(web, ui_auto, ""));
        assert!(!login_window_waiting(web, ui_auto, conn_on));
        // A logon in the window's own second does not count (stamps have a second's resolution).
        let same = "[2026-11-28 14:32:22] [Logged On, 0, 0] LogOnResponse() received OK\n";
        assert!(login_window_waiting(web, "", same));
        // An earlier session's logon, then a window that shows (signed out): it waits.
        let earlier = "[2026-11-28 14:29:54] [Logged On, 0, 0] LogOnResponse() received OK\n";
        let ui_earlier = "[2026-11-28 14:29:54] [ None ] SetLoginState: Success - OK\n\
                          [2026-11-28 14:32:22] [ None ] SetLoginState: WaitingForCredentials - OK\n";
        assert!(login_window_waiting(web, ui_earlier, earlier));
        // A hidden window waits for nobody; a line without a stamp is taken at its word.
        let hidden = format!(
            "{web}[2026-11-28 14:32:30] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 1\n"
        );
        assert!(!login_window_waiting(&hidden, "", ""));
        assert!(login_window_waiting(
            "x SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0\n",
            ui_auto,
            conn_on
        ));
        assert_eq!(line_stamp(web), Some("[2026-11-28 14:32:22]"));
        assert_eq!(line_stamp("[2026-11-28 14:32]"), None);
        assert_eq!(line_stamp("x [2026-11-28 14:32:22]"), None);
    }

    /// The review of fix/m45-steam-autologin, item 1: Steam starts every `connection_log.txt`
    /// line with its CM state, so the `LogOff()` of a sign-out says `[Logged On, …]` too. Only a
    /// logon response that says `OK` is a logon: a window shown before a logoff line still waits,
    /// and so does one before a refused logon or a line of the logged-on session.
    #[test]
    fn client_health_only_a_logon_response_that_says_ok_is_a_logon() {
        let web =
            "[2026-11-28 14:32:22] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0)\n";
        let earlier = "[2026-11-28 14:29:54] [Logged On, 0, 0] RecvMsgClientLogOnResponse() : 'OK' (Cell 32 / Cell 32)\n";
        let logoff = format!("{earlier}[2026-11-28 14:32:25] [Logged On, 0, 0] LogOff()\n");
        assert!(
            login_window_waiting(web, "", &logoff),
            "a logoff is no logon"
        );
        let session = format!("{earlier}[2026-11-28 14:32:30] [Logged On, 0, 0] heartbeat\n");
        assert!(login_window_waiting(web, "", &session));
        let refused = "[2026-11-28 14:32:40] [Logging On, 0, 0] RecvMsgClientLogOnResponse() : 'Try another CM' / 'Failure'\n";
        assert!(login_window_waiting(web, "", refused));
        // The logon response, in either form, a second after the window.
        let ok = "[2026-11-28 14:32:23] [Logging On, 0, 0] RecvMsgClientLogOnResponse() : 'OK' (Cell 32 / Cell 32)\n";
        assert!(!login_window_waiting(web, "", ok));
        let received = "[2026-11-28 14:32:23] [Logged On, 0, 0] LogOnResponse() received OK\n";
        assert!(!login_window_waiting(web, "", received));
        // And `logged_on` reads the same lines.
        assert!(logged_on(ok) && logged_on(received) && logged_on(&logoff));
        assert!(!logged_on(
            "[2026-11-28 14:32:25] [Logged On, 0, 0] LogOff()\n"
        ));
        assert!(!logged_on(refused));
    }

    /// Item 5 of the same review: a state read without a run of its own reads only the logs'
    /// last [`LOG_TAIL`] bytes (`webhelper.txt` is about 2 MB in the dev prefix), from the first
    /// whole line there, and reaches the same verdict as on the whole logs.
    #[test]
    fn client_health_a_state_read_reads_only_the_logs_tails() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("log.txt");
        std::fs::write(&p, "first line\nsecond\nthird\n").unwrap();
        assert_eq!(read_last(&p, 1024), "first line\nsecond\nthird\n");
        // A cut inside a line leaves that line out; a cut at a line's start keeps it.
        assert_eq!(read_last(&p, 10), "third\n");
        assert_eq!(read_last(&p, 13), "second\nthird\n");
        assert_eq!(read_last(&p, 3), "");
        assert_eq!(read_last(&t.path().join("none"), 10), "");

        let f = SteamFiles::new(t.path().join("pfx"));
        std::fs::create_dir_all(f.logs()).unwrap();
        // An old window and logon, then megabytes of other lines, then the window shown again.
        let noise_line = "[2026-11-28 10:00:00] SP noise: a line of the webhelper's own output\n";
        let noise = noise_line.repeat(usize::try_from(2 * LOG_TAIL).unwrap() / noise_line.len());
        let window = "SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0)\n";
        std::fs::write(
            f.log("webhelper.txt"),
            format!(
                "[2026-11-28 09:00:00] {window}{noise}[2026-11-28 14:32:22] {window}{noise_line}"
            ),
        )
        .unwrap();
        std::fs::write(
            f.log("connection_log.txt"),
            "[2026-11-28 09:00:01] [Logged On, 0, 0] LogOnResponse() received OK\n",
        )
        .unwrap();
        assert!(f.login_window_waiting_now(), "signed out after the logon");
        let tail = read_last(&f.log("webhelper.txt"), LOG_TAIL);
        assert!(tail.len() <= usize::try_from(LOG_TAIL).unwrap());
        assert!(!tail.contains("09:00:00"), "the old window is not read");
        // A logon after the window: it has gone.
        std::fs::write(
            f.log("connection_log.txt"),
            "[2026-11-28 14:32:23] [Logged On, 0, 0] LogOnResponse() received OK\n",
        )
        .unwrap();
        assert!(!f.login_window_waiting_now());
        // A remembered login on its way behind it.
        std::fs::write(f.log("connection_log.txt"), "").unwrap();
        std::fs::write(
            f.log("steamui_login.txt"),
            "[2026-11-28 14:32:22] [ None ] SetLoginState: WaitingForNetwork - OK\n",
        )
        .unwrap();
        assert!(!f.login_window_waiting_now());
    }

    /// A run's signals follow the same rule on this run's lines, and `logged_on` reads this client
    /// build's `SetLoginState: Success` too.
    #[test]
    fn client_health_run_signals_drop_a_login_window_a_logon_followed() {
        let t = tempfile::tempdir().unwrap();
        let f = SteamFiles::new(t.path().join("pfx"));
        std::fs::create_dir_all(f.logs()).unwrap();
        let base = f.baseline();
        let sigs = ClientSignatures::builtin();
        std::fs::write(
            f.log("webhelper.txt"),
            "[2026-11-28 14:32:22] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0)\n",
        )
        .unwrap();
        std::fs::write(
            f.log("steamui_login.txt"),
            "[2026-11-28 14:32:22] Client version: 1791918634\n",
        )
        .unwrap();
        let s = f.signals(&base, &sigs);
        assert!(s.login_window && !s.logged_on && !s.waiting_for_credentials);
        assert!(!s.login_in_progress, "no login step yet");
        std::fs::write(
            f.log("steamui_login.txt"),
            "[2026-11-28 14:32:22] Client version: 1791918634\n\
             [2026-11-28 14:32:22] [ None ] SetLoginState: WaitingForNetwork - OK\n",
        )
        .unwrap();
        let s = f.signals(&base, &sigs);
        assert!(
            s.login_window && s.login_in_progress && !s.logged_on,
            "{s:?}"
        );
        std::fs::write(
            f.log("steamui_login.txt"),
            "[2026-11-28 14:32:22] Client version: 1791918634\n\
             [2026-11-28 14:32:24] [ None ] SetLoginState: Success - OK\n",
        )
        .unwrap();
        let s = f.signals(&base, &sigs);
        assert!(!s.login_window && s.logged_on, "{s:?}");
    }

    /// A login on its way behind the window, by `steamui_login.txt`'s steps (the dev prefix's
    /// logs, as markers and stamps: on 2026-11-22 a remembered login waited 20 s for the network
    /// behind the window). The last step in the window's second or later decides; a step from
    /// before the window, credentials, a finished login or no window at all is not a login on its
    /// way.
    #[test]
    fn client_health_a_login_step_after_the_window_means_a_login_on_its_way() {
        let web = "[2026-11-22 21:54:19] SP DesktopLoginWindow_uid0-'about:blan': WasHidden 1: (0, 0)\n\
                   [2026-11-22 21:54:19] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0: (0, 0)\n";
        let step =
            |at: &str, s: &str| format!("[2026-11-22 {at}] [ None ] SetLoginState: {s} - OK\n");
        let network = format!(
            "[2026-11-22 21:54:19] Client version: 1791918634\n{}",
            step("21:54:19", "WaitingForNetwork")
        );
        assert!(login_in_progress(web, &network));
        let server = format!("{network}{}", step("21:54:39", "WaitingForServerResponse"));
        assert!(login_in_progress(web, &server));
        let library = format!("{server}{}", step("21:54:40", "WaitingForLibraryReady"));
        assert!(login_in_progress(web, &library));
        let done = format!("{library}{}", step("21:54:41", "Success"));
        assert!(!login_in_progress(web, &done), "logged on");
        let failed = format!("{server}{}", step("21:54:45", "WaitingForCredentials"));
        assert!(!login_in_progress(web, &failed), "asks for credentials");
        // A step a second after the window counts (2026-11-22 17:27: the window at :32, the
        // network step at :33); one before it is an earlier client's.
        assert!(login_in_progress(
            web,
            &step("21:54:20", "WaitingForNetwork")
        ));
        assert!(!login_in_progress(
            web,
            &step("21:54:18", "WaitingForNetwork")
        ));
        assert!(!login_in_progress(
            web,
            "[2026-11-22 21:54:19] Client version: 1\n"
        ));
        // No window up: nothing waits behind it.
        let hidden = "[2026-11-22 21:54:19] SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 1\n";
        assert!(!login_in_progress(hidden, &network));
        assert!(!login_in_progress("", &network));
        // A window line without a stamp takes the last step of all.
        let bare = "x SP DesktopLoginWindow_uid0-'Sign in to': WasHidden 0\n";
        assert!(login_in_progress(
            bare,
            &step("21:54:18", "WaitingForNetwork")
        ));
        assert!(!login_in_progress(bare, &done));
    }

    #[test]
    fn client_health_alias_reaches_the_install_and_keeps_the_launcher_marker() {
        // The marker is what makes the runtime add `--in-process-gpu`; losing it is a black window.
        assert!(wtm_model::STEAM_EXE_DOS.contains("\\Tools\\Launcher.exe\\"));
        let t = tempfile::tempdir().unwrap();
        let f = SteamFiles::new(t.path());
        std::fs::create_dir_all(f.dir()).unwrap();
        std::fs::write(f.dir().join("steam.exe"), "x").unwrap();
        f.ensure_alias().unwrap();
        f.ensure_alias().unwrap();
        assert!(t.path().join(STEAM_ALIAS).join("steam.exe").is_file());

        let other = tempfile::tempdir().unwrap();
        let g = SteamFiles::new(other.path());
        std::fs::create_dir_all(other.path().join(STEAM_ALIAS)).unwrap();
        assert!(
            g.ensure_alias().is_err(),
            "a real directory is not replaced"
        );

        let stale = tempfile::tempdir().unwrap();
        let h = SteamFiles::new(stale.path());
        let link = stale.path().join(STEAM_ALIAS);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("elsewhere", &link).unwrap();
        h.ensure_alias().unwrap();
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            Path::new(STEAM_ALIAS_TARGET)
        );
    }

    #[test]
    fn client_health_line_tail_reads_only_new_complete_lines() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("client.log");
        std::fs::write(&p, "old\n").unwrap();
        let mut lt = LineTail::at_end(&p);
        assert_eq!(lt.next_chunk(), "");
        use std::io::Write as _;
        let mut o = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        o.write_all(b"a\nb").unwrap();
        assert_eq!(lt.next_chunk(), "a\n");
        o.write_all(b"c\n").unwrap();
        assert_eq!(lt.next_chunk(), "bc\n");
        assert_eq!(lt.next_chunk(), "");
    }
}
