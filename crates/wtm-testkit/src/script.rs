//! The fake-Wine script language, shared by the `fake-wine` binary and the in-process
//! [`FakePrefixProcesses`](crate::fakes::FakePrefixProcesses), so one test vocabulary drives both
//! the T1 fake-Wine tier and the pure fakes (ARCHITECTURE §19 T1).
//!
//! A script is a list of steps, written `step;step;…` and passed to a Windows program as
//! `--fake <script>` (so `WineTool::Exe` and `ProcessSpec.program` can carry it unchanged):
//!
//! | Step | Effect |
//! |---|---|
//! | `print:TEXT` / `eprint:TEXT` | one line on stdout / stderr |
//! | `env:KEY` | prints `KEY=<value>` (`KEY=<unset>` when absent) |
//! | `hud:N` | prints `metal-HUD:` lines for N frames (one line per 50 frames, at least one) |
//! | `msync-error` | prints Wine's `err:sync:msync_init` line and exits 1 |
//! | `crash` | prints Wine's page-fault line; exits 5 when `WINEDLLOVERRIDES` disables `winedbg.exe`, otherwise hangs as if WineDbg attached |
//! | `winedbg-hang` | prints the page-fault line and hangs whatever the overrides say |
//! | `sleep:MS` | sleeps |
//! | `hang` | sleeps until killed |
//! | `window` | marks the process as having a window (in-process fakes only; `fake-wine` prints `fake-window`) |
//! | `child:STEP,STEP,…` | starts a detached child process (it carries the prefix's env and runs in `drive_c/windows`) that runs those steps |
//! | `exit:N` | exits with N |
//!
//! Without `exit`, a script that ends exits 0. `\` escapes `;`, `,` and `\` inside TEXT. A child
//! cannot start children of its own.

use std::fmt;
use wtm_model::{DosPath, Program, WineTool};

/// The flag that carries a script in a Windows program's arguments.
pub const SCRIPT_FLAG: &str = "--fake";

/// The Windows program a scripted tool or process runs (any name works; this one is the default).
pub const FAKE_EXE: &str = "C:\\windows\\system32\\fake.exe";

/// The program a scripted child runs.
pub const FAKE_CHILD_EXE: &str = "C:\\windows\\system32\\fakechild.exe";

/// Wine's msync mismatch line when the server runs msync and the client does not [M S01 Q5].
pub const MSYNC_CLIENT_OFF: &str = "err:sync:msync_init Server is running with WINEMSYNC but this process is not, please enable WINEMSYNC or restart wineserver.";
/// Wine's msync mismatch line when the client wants msync and the server does not run it.
pub const MSYNC_SERVER_OFF: &str = "err:sync:msync_init Server is not running with WINEMSYNC, please enable WINEMSYNC or restart wineserver.";
/// The page-fault line Wine prints for a NULL read in a 64-bit process.
pub const PAGE_FAULT: &str = "wine: Unhandled page fault on read access to 0000000000000000 at address 0000000140001010 (thread 0024), starting debugger...";
/// The wineserver's banner when it runs msync.
pub const MSYNC_BANNER: &str = "msync: up and running.";
/// The wineserver's last line when it dies under live clients [M WP-0R.4, CCR-0R.4-2].
pub const SERVER_DIED: &str =
    "Assertion failed: (info->count), function enum_tcp_connections, file sock.c, line 1327.";
/// What orphaned clients of a dead wineserver print, over and over [M WP-0R.4].
pub const SERVER_REGISTER_WAIT: &str =
    "err:sync:server_register_wait Failed to send server register wait: 0x10000003";
/// The exit status of a Wine process that crashed with WineDbg disabled (observed in S02: rc=5).
pub const CRASH_EXIT: i32 = 5;

/// One step of a script.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Step {
    Print(String),
    Eprint(String),
    PrintEnv(String),
    Hud(u32),
    MsyncError,
    Crash,
    WinedbgHang,
    Sleep(u64),
    Hang,
    Window,
    Child(Vec<Step>),
    Exit(i32),
}

/// A script that fails to parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("bad fake-wine script {script:?}: {why}")]
pub struct ScriptError {
    pub script: String,
    pub why: String,
}

/// A parsed script.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Script {
    pub steps: Vec<Step>,
}

impl Script {
    pub fn new() -> Script {
        Script::default()
    }

    fn push(mut self, s: Step) -> Script {
        self.steps.push(s);
        self
    }

    pub fn print(self, text: impl Into<String>) -> Script {
        self.push(Step::Print(text.into()))
    }
    pub fn eprint(self, text: impl Into<String>) -> Script {
        self.push(Step::Eprint(text.into()))
    }
    pub fn env(self, key: impl Into<String>) -> Script {
        self.push(Step::PrintEnv(key.into()))
    }
    pub fn hud(self, frames: u32) -> Script {
        self.push(Step::Hud(frames))
    }
    pub fn msync_error(self) -> Script {
        self.push(Step::MsyncError)
    }
    pub fn crash(self) -> Script {
        self.push(Step::Crash)
    }
    pub fn winedbg_hang(self) -> Script {
        self.push(Step::WinedbgHang)
    }
    pub fn sleep_ms(self, ms: u64) -> Script {
        self.push(Step::Sleep(ms))
    }
    pub fn hang(self) -> Script {
        self.push(Step::Hang)
    }
    pub fn window(self) -> Script {
        self.push(Step::Window)
    }
    pub fn child(self, child: Script) -> Script {
        self.push(Step::Child(child.steps))
    }
    pub fn exit(self, code: i32) -> Script {
        self.push(Step::Exit(code))
    }

    /// `exit:N`.
    pub fn exits_with(code: i32) -> Script {
        Script::new().exit(code)
    }
    /// `hang`.
    pub fn hangs() -> Script {
        Script::new().hang()
    }
    /// `print:TEXT`.
    pub fn prints(text: impl Into<String>) -> Script {
        Script::new().print(text)
    }

    /// `step;step;…`.
    pub fn encode(&self) -> String {
        encode_steps(&self.steps, ';')
    }

    /// Parses `step;step;…`.
    pub fn parse(s: &str) -> Result<Script, ScriptError> {
        let err = |why: String| ScriptError {
            script: s.to_owned(),
            why,
        };
        let mut steps = Vec::new();
        for tok in split_escaped(s, ';') {
            if tok.is_empty() {
                continue;
            }
            steps.push(parse_step(&tok, true).map_err(err)?);
        }
        Ok(Script { steps })
    }

    /// `["--fake", "<script>"]`.
    pub fn to_args(&self) -> Vec<String> {
        vec![SCRIPT_FLAG.to_owned(), self.encode()]
    }

    /// The script in a program's arguments, if there is one.
    pub fn from_args<S: AsRef<str>>(args: &[S]) -> Option<Result<Script, ScriptError>> {
        let i = args.iter().position(|a| a.as_ref() == SCRIPT_FLAG)?;
        Some(match args.get(i + 1) {
            Some(s) => Script::parse(s.as_ref()),
            None => Err(ScriptError {
                script: String::new(),
                why: format!("{SCRIPT_FLAG} needs a script"),
            }),
        })
    }

    /// `WineTool::Exe` that runs this script.
    pub fn tool(&self) -> WineTool {
        WineTool::Exe {
            program: fake_exe(),
            args: self.to_args(),
        }
    }

    /// A `Program` that runs this script.
    pub fn program(&self) -> Program {
        Program {
            exe: fake_exe(),
            args: self.to_args(),
            cwd: None,
        }
    }
}

impl fmt::Display for Script {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.encode())
    }
}

/// [`FAKE_EXE`] as a `DosPath`.
pub fn fake_exe() -> DosPath {
    dos(FAKE_EXE)
}

/// A constant drive-qualified path as a `DosPath`. Infallible for the constants of this module
/// (`tool_and_program_carry_the_script` covers them).
pub(crate) fn dos(constant: &str) -> DosPath {
    match DosPath::new(constant) {
        Ok(p) => p,
        Err(e) => panic!("constant {constant:?} is not a DosPath: {e}"),
    }
}

fn encode_steps(steps: &[Step], sep: char) -> String {
    steps
        .iter()
        .map(|s| encode_step(s, sep))
        .collect::<Vec<_>>()
        .join(&sep.to_string())
}

fn encode_step(s: &Step, sep: char) -> String {
    match s {
        Step::Print(t) => format!("print:{}", escape(t)),
        Step::Eprint(t) => format!("eprint:{}", escape(t)),
        Step::PrintEnv(k) => format!("env:{}", escape(k)),
        Step::Hud(n) => format!("hud:{n}"),
        Step::MsyncError => "msync-error".into(),
        Step::Crash => "crash".into(),
        Step::WinedbgHang => "winedbg-hang".into(),
        Step::Sleep(ms) => format!("sleep:{ms}"),
        Step::Hang => "hang".into(),
        Step::Window => "window".into(),
        Step::Child(steps) => {
            debug_assert_eq!(sep, ';', "children cannot nest");
            format!("child:{}", encode_steps(steps, ','))
        }
        Step::Exit(n) => format!("exit:{n}"),
    }
}

fn escape(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for c in t.chars() {
        if matches!(c, ';' | ',' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Splits on `sep` outside escapes, keeping escapes in the pieces (they are removed later).
fn split_escaped(s: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            cur.push(c);
            if let Some(n) = chars.next() {
                cur.push(n);
            }
        } else if c == sep {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_step(tok: &str, top: bool) -> Result<Step, String> {
    let (name, arg) = match tok.find(':') {
        Some(i) => (&tok[..i], Some(&tok[i + 1..])),
        None => (tok, None),
    };
    let need = |what: &str| arg.ok_or_else(|| format!("`{name}` needs {what}"));
    let num = |what: &str| -> Result<u64, String> {
        let a = need(what)?;
        a.parse::<u64>()
            .map_err(|_| format!("`{name}:{a}`: not a number"))
    };
    Ok(match name {
        "print" => Step::Print(unescape(need("a text")?)),
        "eprint" => Step::Eprint(unescape(need("a text")?)),
        "env" => Step::PrintEnv(unescape(need("a key")?)),
        "hud" => Step::Hud(u32::try_from(num("a frame count")?).map_err(|e| e.to_string())?),
        "msync-error" => Step::MsyncError,
        "crash" => Step::Crash,
        "winedbg-hang" => Step::WinedbgHang,
        "sleep" => Step::Sleep(num("milliseconds")?),
        "hang" => Step::Hang,
        "window" => Step::Window,
        "exit" => {
            let a = need("an exit code")?;
            Step::Exit(
                a.parse::<i32>()
                    .map_err(|_| format!("`exit:{a}`: not a number"))?,
            )
        }
        "child" if !top => return Err("a child cannot start children".into()),
        "child" => {
            let body = need("steps")?;
            let mut steps = Vec::new();
            for t in split_escaped(body, ',') {
                if !t.is_empty() {
                    steps.push(parse_step(&t, false)?);
                }
            }
            Step::Child(steps)
        }
        other => return Err(format!("unknown step `{other}`")),
    })
}

/// Which stream a line goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// Whether `WINEDLLOVERRIDES` disables `winedbg.exe` (`…;winedbg.exe=d;…` or `a,winedbg.exe=d`),
/// which makes a crash exit instead of hanging in WineDbg.
pub fn winedbg_disabled(overrides: Option<&str>) -> bool {
    overrides.is_some_and(|o| {
        o.split(';').any(|entry| {
            let Some((names, mode)) = entry.split_once('=') else {
                return false;
            };
            mode.trim() == "d"
                && names
                    .split(',')
                    .any(|n| n.trim().eq_ignore_ascii_case("winedbg.exe"))
        })
    })
}

/// The `metal-HUD:` lines for `frames` frames, in the shape the Metal HUD logs them through
/// `NSLog` (`<date> <time> wine[<pid>:<tid>] metal-HUD: <frame>,<gpu MB>,<mem>,<ms>,<gpu ms>…`).
pub fn hud_lines(frames: u32, pid: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut frame = 0u32;
    loop {
        frame = (frame + 50).min(frames.max(1));
        out.push(format!(
            "2026-11-01 20:12:20.581 wine[{pid}:{}] metal-HUD: {frame},21.42,457.55,8.33,0.08,8.33,0.08,8.34,0.08",
            pid + 1
        ));
        if frame >= frames {
            return out;
        }
    }
}

/// The last component of a Windows or Unix path.
pub fn file_name(program: &str) -> &str {
    program.rsplit(['\\', '/']).next().unwrap_or(program)
}

/// Most heartbeat lines a scripted `nowindow --seconds N` prints.
const MAX_HEARTBEATS: u64 = 600;

/// Checks `nowindow`'s arguments as `testapps/src/nowindow.c` does: `--quiet`, `--seconds N`,
/// `--interval-ms N`, `--exit N` and `--hidden-window WxH`; the error is the rest of its
/// `FAIL nowindow …` line.
fn nowindow_args<S: AsRef<str>>(args: &[S]) -> Result<(), String> {
    let mut it = args.iter().map(AsRef::as_ref);
    while let Some(a) = it.next() {
        match a {
            "--quiet" => {}
            "--seconds" | "--interval-ms" | "--exit" => {
                it.next().ok_or_else(|| format!("unknown argument {a}"))?;
            }
            "--hidden-window" => {
                let v = it.next().ok_or_else(|| format!("unknown argument {a}"))?;
                window_size(v).ok_or_else(|| format!("bad --hidden-window {v} (want WxH)"))?;
            }
            _ => return Err(format!("unknown argument {a}")),
        }
    }
    Ok(())
}

/// `WxH` with both sides in 1..=16384, as `nowindow --hidden-window` takes it.
fn window_size(v: &str) -> Option<(u32, u32)> {
    let (w, h) = v.split_once(['x', 'X'])?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| (1..=16_384).contains(n));
    Some((side(w)?, side(h)?))
}

/// The script that imitates one of the `testapps/` programs, chosen by file name (`hello64.exe`,
/// `nowindow32.exe`, `crashtest.exe`, `d3d11tri.exe`, …), or `None` for any other program.
///
/// - `hello*`: `PASS hello`.
/// - `nowindow*`: with `--seconds N`, heartbeats every `--interval-ms` (default 1000), then
///   `PASS nowindow` and `--exit N`; without it, it hangs (no window, ever). `--hidden-window WxH`
///   prints `hidden_window=WxH` and changes nothing else: the window is never shown, so there is
///   still no `Window` step (WP-4.2 R11). Like the program, it refuses any other argument, a flag
///   without its value and a bad `WxH` with `FAIL nowindow …` and exit 2.
/// - `crashtest*`: the NULL-dereference crash (`--delay-ms N` first).
/// - `*tri*`: `api=…`, `metal-HUD:` lines for `--frames N` (default 60), then `PASS <api>`.
pub fn known_app<S: AsRef<str>>(program: &str, args: &[S]) -> Option<Script> {
    let name = file_name(program).to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    let arg = |flag: &str| {
        args.iter()
            .position(|a| a.as_ref() == flag)
            .and_then(|i| args.get(i + 1))
            .map(|v| v.as_ref().to_owned())
    };
    let num = |flag: &str| arg(flag).and_then(|v| v.parse::<u64>().ok());
    let has = |flag: &str| args.iter().any(|a| a.as_ref() == flag);
    let bits = if stem.ends_with("32") { 32 } else { 64 };
    if stem.starts_with("hello") {
        return Some(
            Script::new()
                .print("app=hello")
                .print(format!("ptr_bits={bits}"))
                .print("wine_version=fake-wine")
                .print("PASS hello")
                .exit(0),
        );
    }
    if stem.starts_with("nowindow") {
        if let Err(why) = nowindow_args(args) {
            return Some(Script::new().print(format!("FAIL nowindow {why}")).exit(2));
        }
        let seconds = num("--seconds").unwrap_or(0);
        let interval = num("--interval-ms").unwrap_or(1000).max(1);
        let code = arg("--exit")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(0);
        let mut s = Script::new()
            .print("app=nowindow")
            .print(format!("ptr_bits={bits}"))
            .print(format!("seconds={seconds}"));
        if let Some((w, h)) = arg("--hidden-window").as_deref().and_then(window_size) {
            s = s.print(format!("hidden_window={w}x{h}"));
        }
        if seconds == 0 {
            return Some(s.hang());
        }
        let beats = (seconds * 1000).div_ceil(interval).min(MAX_HEARTBEATS);
        for n in 1..=beats {
            s = s.sleep_ms(interval);
            if !has("--quiet") {
                s = s.print(format!("nowindow: alive {n}"));
            }
        }
        return Some(s.print("PASS nowindow").exit(code));
    }
    if stem.starts_with("crashtest") {
        let mut s = Script::new()
            .print("app=crashtest")
            .print(format!("ptr_bits={bits}"));
        if let Some(ms) = num("--delay-ms") {
            s = s.print(format!("delay_ms={ms}")).sleep_ms(ms);
        }
        let how = if has("--write") { "write" } else { "read" };
        return Some(
            s.print(format!("crashtest: dereferencing NULL ({how})"))
                .crash(),
        );
    }
    if stem.contains("tri") {
        let api = [
            ("d3d12", "d3d12"),
            ("d3d11", "d3d11"),
            ("d3d9", "d3d9"),
            ("d3d8", "d3d8"),
            ("gl", "opengl"),
            ("vk", "vulkan"),
        ]
        .iter()
        .find(|(p, _)| stem.starts_with(p))
        .map(|(_, a)| *a)?;
        let frames = u32::try_from(num("--frames").unwrap_or(60)).unwrap_or(u32::MAX);
        return Some(
            Script::new()
                .print(format!("api={api}"))
                .print("adapter=Fake GPU")
                .print(format!("frames={frames}"))
                .hud(frames)
                .print(format!("PASS {api}"))
                .exit(0),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_apps_are_imitated() {
        let hello = known_app::<&str>("C:\\t\\hello32.exe", &[]).unwrap();
        assert!(hello.steps.contains(&Step::Print("ptr_bits=32".into())));
        let nw = known_app(
            "nowindow.exe",
            &["--seconds", "2", "--interval-ms", "500", "--exit", "3"],
        )
        .unwrap();
        assert_eq!(
            nw.steps
                .iter()
                .filter(|s| matches!(s, Step::Sleep(500)))
                .count(),
            4
        );
        assert_eq!(nw.steps.last(), Some(&Step::Exit(3)));
        assert_eq!(
            known_app::<&str>("nowindow.exe", &[]).unwrap().steps.last(),
            Some(&Step::Hang)
        );
        let crash = known_app("crashtest.exe", &["--delay-ms", "10"]).unwrap();
        assert_eq!(crash.steps.last(), Some(&Step::Crash));
        let tri = known_app("D:\\d3d11tri32.exe", &["--frames", "120"]).unwrap();
        assert!(tri.steps.contains(&Step::Hud(120)));
        assert!(tri.steps.contains(&Step::Print("PASS d3d11".into())));
        assert!(known_app::<&str>("Game.exe", &[]).is_none());
        assert_eq!(file_name("C:\\a\\B.exe"), "B.exe");
    }

    /// WP-4.2 R11: `nowindow --hidden-window WxH` creates a window it never shows, so the
    /// imitation prints `hidden_window=WxH` and, without `--seconds`, hangs with no `Window`
    /// step (Q8c-hidden ends `no_window`). Like the real program it refuses an argument it does
    /// not know, or a bad size, with `FAIL nowindow …` and exit 2.
    #[test]
    fn nowindow_hidden_window_hangs_without_a_window() {
        let hidden = known_app("nowindow.exe", &["--hidden-window", "800x600"]).unwrap();
        assert!(
            hidden
                .steps
                .contains(&Step::Print("hidden_window=800x600".into())),
            "{hidden}"
        );
        assert!(!hidden.steps.contains(&Step::Window), "{hidden}");
        assert_eq!(hidden.steps.last(), Some(&Step::Hang), "{hidden}");
        let timed = known_app(
            "C:\\t\\nowindow32.exe",
            &["--hidden-window", "640x480", "--seconds", "1", "--quiet"],
        )
        .unwrap();
        assert!(!timed.steps.contains(&Step::Window), "{timed}");
        assert!(
            timed
                .steps
                .contains(&Step::Print("hidden_window=640x480".into()))
        );
        assert_eq!(timed.steps.last(), Some(&Step::Exit(0)), "{timed}");
        for bad in [
            &["--hidden-window"][..],
            &["--hidden-window", "800"],
            &["--hidden-window", "0x600"],
            &["--hidden-window", "800x600x2"],
            &["--bogus"],
            &["--seconds"],
        ] {
            let s = known_app("nowindow.exe", bad).unwrap();
            assert_eq!(s.steps.last(), Some(&Step::Exit(2)), "{bad:?}: {s}");
            assert!(
                matches!(s.steps.first(), Some(Step::Print(l)) if l.starts_with("FAIL nowindow ")),
                "{bad:?}: {s}"
            );
        }
    }

    #[test]
    fn round_trips() {
        let s = Script::new()
            .print("hello; world, \\ ok")
            .eprint("e")
            .env("WINEPREFIX")
            .hud(120)
            .sleep_ms(20)
            .child(Script::new().print("c,1").hang())
            .crash()
            .winedbg_hang()
            .msync_error()
            .window()
            .exit(-3);
        let enc = s.encode();
        assert_eq!(Script::parse(&enc).unwrap(), s, "{enc}");
        assert_eq!(Script::from_args(&s.to_args()).unwrap().unwrap(), s);
    }

    #[test]
    fn rejects_bad_scripts() {
        for bad in [
            "bogus",
            "exit",
            "exit:x",
            "sleep:-1",
            "child:child:print:x",
            "hud:99999999999",
        ] {
            assert!(Script::parse(bad).is_err(), "{bad}");
        }
        assert!(Script::from_args(&["--fake"]).unwrap().is_err());
        assert!(Script::from_args(&["a", "b"]).is_none());
        assert_eq!(Script::parse("").unwrap(), Script::new());
    }

    #[test]
    fn winedbg_override_detection() {
        assert!(winedbg_disabled(Some(
            "winemenubuilder.exe=d;winedbg.exe=d"
        )));
        assert!(winedbg_disabled(Some("winedbg.exe,winemenubuilder.exe=d")));
        assert!(!winedbg_disabled(Some("winedbg.exe=b")));
        assert!(!winedbg_disabled(Some("d3d11=n,b")));
        assert!(!winedbg_disabled(None));
    }

    #[test]
    fn hud_lines_cover_the_frames() {
        let l = hud_lines(120, 7);
        assert_eq!(l.len(), 3);
        assert!(l[2].contains("metal-HUD: 120,"), "{}", l[2]);
        assert!(l[0].contains("wine[7:8]"));
        assert_eq!(hud_lines(0, 1).len(), 1);
    }

    #[test]
    fn tool_and_program_carry_the_script() {
        let s = Script::exits_with(3);
        match s.tool() {
            WineTool::Exe { program, args } => {
                assert_eq!(program.as_str(), FAKE_EXE);
                assert_eq!(args, ["--fake", "exit:3"]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(s.program().args, ["--fake", "exit:3"]);
    }
}
