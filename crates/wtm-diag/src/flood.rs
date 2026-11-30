//! WindowServer flood watch (ARCHITECTURE §7.5 "WindowServer watch", §18 "processes", §22 R8).
//!
//! Before the Mac froze in spike 03, WindowServer logged 138 `Clearing datagram buffer for cid
//! 0x115623 …` lines for one client in under two minutes: a client that stopped draining its event
//! queue [M S03 Q1]. Single lines for assorted clients are normal (a burst of one line per cid
//! shows up every few minutes on an idle Mac). So a **flood** is one cid with at least
//! [`FLOOD_LINES`] lines inside any [`FLOOD_WINDOW`].
//!
//! - [`FloodDetector`] is the pure part: feed it log lines, ask for the floods.
//! - [`recent`] runs `log show --last 10m` (bounded) for `doctor`.
//! - [`FloodWatcher`] runs `log stream` for the life of a canary run; the runner aborts at the
//!   first flood.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Lines for one cid that make a flood.
pub const FLOOD_LINES: usize = 20;
/// The window those lines must fall in.
pub const FLOOD_WINDOW: Duration = Duration::from_secs(60);
/// The predicate both `log show` and `log stream` use.
pub const PREDICATE: &str =
    r#"process == "WindowServer" AND eventMessage CONTAINS "Clearing datagram buffer""#;
/// How far back `doctor` looks (§18).
pub const DOCTOR_LOOKBACK: Duration = Duration::from_secs(600);

/// One sustained flood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flood {
    /// The WindowServer connection id (`0x115623`).
    pub cid: String,
    /// Lines for that cid in the densest window.
    pub lines: usize,
    /// Wall-clock time of the first line of that window (`2026-11-01 19:07:13`).
    pub first: String,
}

/// `2026-11-02 04:30:10.369 E  WindowServer[403:1191] … Clearing datagram buffer for cid 0xaed03. …`
/// → (seconds since the epoch of that day's clock, cid). The date is folded in, so midnight
/// does not break the window.
pub fn parse_line(line: &str) -> Option<(u64, String, String)> {
    let i = line.find("Clearing datagram buffer for cid ")?;
    let rest = &line[i + "Clearing datagram buffer for cid ".len()..];
    let cid: String = rest
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == 'x')
        .collect();
    if cid.is_empty() {
        return None;
    }
    let mut parts = line.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let secs = clock_secs(date, time)?;
    Some((secs, cid, format!("{date} {}", time.split('.').next()?)))
}

/// `YYYY-MM-DD` + `HH:MM:SS[.fff]` → a monotonic second count (days since 2000 × 86400 + time).
fn clock_secs(date: &str, time: &str) -> Option<u64> {
    let d: Vec<u64> = date
        .split('-')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let t = time.split(['.', '+']).next()?;
    let t: Vec<u64> = t
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    if d.len() != 3 || t.len() != 3 {
        return None;
    }
    // Days from a civil date (Howard Hinnant's algorithm), offset so 2000-03-01 is small.
    let (y, m, day) = (d[0], d[1], d[2]);
    let y = if m <= 2 { y.checked_sub(1)? } else { y };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day.checked_sub(1)?;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe;
    Some(days * 86_400 + t[0] * 3600 + t[1] * 60 + t[2])
}

/// Collects `Clearing datagram buffer` lines and finds floods.
#[derive(Debug, Clone, Default)]
pub struct FloodDetector {
    /// cid → (second, wall-clock label) of each line, in arrival order.
    seen: BTreeMap<String, Vec<(u64, String)>>,
}

impl FloodDetector {
    pub fn new() -> FloodDetector {
        FloodDetector::default()
    }

    /// Feeds one log line (anything else is ignored).
    pub fn feed(&mut self, line: &str) {
        if let Some((s, cid, label)) = parse_line(line) {
            self.seen.entry(cid).or_default().push((s, label));
        }
    }

    /// The floods so far, one per cid (its densest window), sorted by cid.
    pub fn floods(&self) -> Vec<Flood> {
        let window = FLOOD_WINDOW.as_secs();
        let mut out = Vec::new();
        for (cid, hits) in &self.seen {
            let mut times = hits.clone();
            times.sort();
            let mut best = (0usize, 0usize);
            let mut lo = 0;
            for hi in 0..times.len() {
                while times[hi].0.saturating_sub(times[lo].0) >= window {
                    lo += 1;
                }
                if hi + 1 - lo > best.0 {
                    best = (hi + 1 - lo, lo);
                }
            }
            if best.0 >= FLOOD_LINES {
                out.push(Flood {
                    cid: cid.clone(),
                    lines: best.0,
                    first: times[best.1].1.clone(),
                });
            }
        }
        out
    }

    /// All lines seen.
    pub fn lines(&self) -> usize {
        self.seen.values().map(Vec::len).sum()
    }
}

/// The floods WindowServer logged in the last `lookback` (`log show`, bounded by `deadline`).
pub fn recent(lookback: Duration, deadline: Duration) -> Result<Vec<Flood>, String> {
    let last = format!("{}s", lookback.as_secs().max(1));
    let out = crate::probe::run_bounded(
        "/usr/bin/log",
        &[
            "show",
            "--last",
            &last,
            "--style",
            "compact",
            "--predicate",
            PREDICATE,
        ],
        deadline,
    )?;
    let mut d = FloodDetector::new();
    for l in out.lines() {
        d.feed(l);
    }
    Ok(d.floods())
}

/// How long one `log stream` of a [`FloodWatcher`] lives (its own `--timeout`); the watcher starts
/// the next one when it ends. This bounds what a `wintomac` killed mid-run (a CLI killed by its
/// caller, a test past its deadline) leaves behind: its last `log stream` ends by itself within
/// this time, with no wrapper process (ARCHITECTURE §19: no perl wrappers in product code).
pub const SEGMENT: Duration = Duration::from_secs(60);
/// The Rust deadline of a segment past its own timeout: the watcher kills its process group then.
pub const SEGMENT_GRACE: Duration = Duration::from_secs(10);
/// A segment that ends sooner than this (`log` failed to start, say) is restarted only after it.
const RESTART_PAUSE: Duration = Duration::from_secs(1);

/// What the watcher's thread and its handle share.
struct Shared {
    detector: Mutex<FloodDetector>,
    stop: std::sync::atomic::AtomicBool,
    /// The live segment's pid (its own process group's id).
    current: Mutex<Option<u32>>,
    /// Segments started so far.
    segments: std::sync::atomic::AtomicU32,
}

/// `log stream` over the predicate for as long as the watcher lives (a canary run), as a chain of
/// [`SEGMENT`]-long streams, each in its own process group under a Rust deadline.
pub struct FloodWatcher {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// `log stream` for one segment.
fn stream_argv(segment: Duration) -> Vec<String> {
    [
        "/usr/bin/log",
        "stream",
        "--style",
        "compact",
        "--timeout",
        &segment.as_secs().max(1).to_string(),
        "--predicate",
        PREDICATE,
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

impl FloodWatcher {
    /// Starts `log stream`. Fails if the first segment cannot be spawned (the run then goes on
    /// unwatched; the caller decides).
    pub fn start() -> Result<FloodWatcher, String> {
        FloodWatcher::watch(stream_argv(SEGMENT), SEGMENT + SEGMENT_GRACE)
    }

    /// Feeds the lines `argv` prints to the detector, restarting `argv` whenever it ends, each run
    /// in its own process group and killed `deadline` after it started ([`FloodWatcher::start`]
    /// with `log stream`; tests with a scripted stream).
    fn watch(argv: Vec<String>, deadline: Duration) -> Result<FloodWatcher, String> {
        let shared = Arc::new(Shared {
            detector: Mutex::new(FloodDetector::new()),
            stop: std::sync::atomic::AtomicBool::new(false),
            current: Mutex::new(None),
            segments: std::sync::atomic::AtomicU32::new(0),
        });
        let first = segment(&argv, &shared)?;
        let sh = shared.clone();
        let thread = std::thread::spawn(move || {
            let mut next = Some(first);
            loop {
                let Some(child) = next.take() else { break };
                let t0 = std::time::Instant::now();
                follow(child, deadline, &sh);
                if sh.stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                if let Some(rest) = RESTART_PAUSE.checked_sub(t0.elapsed()) {
                    std::thread::sleep(rest);
                }
                if sh.stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                next = segment(&argv, &sh).ok();
            }
        });
        Ok(FloodWatcher {
            shared,
            thread: Some(thread),
        })
    }

    /// The first flood seen so far, if any.
    pub fn flooded(&self) -> Option<Flood> {
        self.shared
            .detector
            .lock()
            .ok()
            .and_then(|d| d.floods().into_iter().next())
    }

    /// Stops `log stream` and returns every flood seen.
    pub fn stop(mut self) -> Vec<Flood> {
        self.end();
        self.shared
            .detector
            .lock()
            .map(|d| d.floods())
            .unwrap_or_default()
    }

    /// The live segment's pid (its process group's id), if one runs.
    pub fn pid(&self) -> Option<u32> {
        self.shared.current.lock().ok().and_then(|c| *c)
    }

    /// Segments started so far.
    pub fn segments(&self) -> u32 {
        self.shared
            .segments
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Stops the chain and joins its thread, which sees the stop within its 100 ms poll and kills
    /// the live segment's process group before reaping it (so no reused pid is ever signalled).
    fn end(&mut self) {
        self.shared
            .stop
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FloodWatcher {
    fn drop(&mut self) {
        self.end();
    }
}

/// Spawns one segment in its own process group and records it as the live one.
fn segment(argv: &[String], sh: &Shared) -> Result<Child, String> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| "flood watcher: empty command".to_owned())?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let child = cmd.spawn().map_err(|e| format!("spawn {program}: {e}"))?;
    if let Ok(mut c) = sh.current.lock() {
        *c = Some(child.id());
    }
    sh.segments
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    Ok(child)
}

/// Reads one segment's lines into the detector until it ends, is stopped, or passes `deadline`
/// (then its process group is killed), and reaps it.
fn follow(mut child: Child, deadline: Duration, sh: &Arc<Shared>) {
    let reader = child.stdout.take().map(|stdout| {
        let sh = Arc::clone(sh);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(mut d) = sh.detector.lock() {
                    d.feed(&line);
                }
            }
        })
    });
    let t0 = std::time::Instant::now();
    let pgid = i32::try_from(child.id()).ok();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => {}
        }
        if sh.stop.load(std::sync::atomic::Ordering::Acquire) || t0.elapsed() >= deadline {
            if let Some(g) = pgid {
                let _ = wtm_sys::spawn::killpg(g, wtm_sys::spawn::Signal::Kill);
            }
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Ok(mut c) = sh.current.lock()
        && *c == Some(child.id())
    {
        *c = None;
    }
    if let Some(r) = reader {
        let _ = r.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: &str, cid: &str) -> String {
        format!(
            "2026-11-01 {t} E  WindowServer[403:1191] [com.apple.SkyLight:default] Clearing datagram \
             buffer for cid {cid}. Client state: Data count: 16400 connectionIsUnresponsive: 0 \
             clientMayIgnoreEvents: 1 clientIsSuspended: 1"
        )
    }

    #[test]
    fn flood_parses_compact_log_lines() {
        let (s, cid, label) = parse_line(&line("19:07:13.123", "0x115623")).unwrap();
        assert_eq!(cid, "0x115623");
        assert_eq!(label, "2026-11-01 19:07:13");
        let (s2, ..) = parse_line(&line("19:08:13.000", "0x115623")).unwrap();
        assert_eq!(s2 - s, 60);
        assert!(parse_line("Timestamp Ty Process[PID:TID]").is_none());
        assert!(parse_line("2026-11-01 19:07:13 nothing to see").is_none());
        // Across midnight and a month end.
        let a = clock_secs("2026-10-31", "23:59:59").unwrap();
        let b = clock_secs("2026-11-01", "00:00:01").unwrap();
        assert_eq!(b - a, 2);
    }

    #[test]
    fn flood_needs_one_cid_sustained_within_the_window() {
        // The idle-Mac pattern: one line per cid in a burst. No flood.
        let mut d = FloodDetector::new();
        for i in 0..40 {
            d.feed(&line("04:30:10.369", &format!("0x{:x}", 0xa0000 + i)));
        }
        assert!(d.floods().is_empty());
        assert_eq!(d.lines(), 40);
        // The pre-freeze pattern: 138 lines for one cid in under two minutes.
        let mut d = FloodDetector::new();
        for i in 0..138u32 {
            let s = 13 + i * 111 / 138;
            d.feed(&line(
                &format!("19:{:02}:{:02}.000", 7 + s / 60, s % 60),
                "0x115623",
            ));
        }
        let f = d.floods();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].cid, "0x115623");
        assert!(f[0].lines >= FLOOD_LINES, "{f:?}");
        // FLOOD_LINES - 1 lines spread over the window, then one outside it: no flood.
        let mut d = FloodDetector::new();
        for i in 0..FLOOD_LINES - 1 {
            d.feed(&line(&format!("10:00:{:02}.0", i * 3), "0x1"));
        }
        d.feed(&line("10:01:30.0", "0x1"));
        assert!(d.floods().is_empty());
        d.feed(&line("10:00:59.0", "0x1"));
        assert_eq!(d.floods().len(), 1);
    }

    /// The pids of process group `pgid` (`pgrep -g`).
    fn group(pgid: u32) -> Vec<u32> {
        let ps = Command::new("/usr/bin/pgrep")
            .args(["-g", &pgid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&ps.stdout)
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect()
    }

    fn sh(script: &str) -> Vec<String> {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }

    /// Waits up to 10 s for `f`.
    fn until(what: &str, f: impl Fn() -> bool) {
        let t0 = std::time::Instant::now();
        while !f() {
            assert!(t0.elapsed() < Duration::from_secs(10), "timed out: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The watcher's whole path from its command's stdout to `flooded()` and `stop()`: a scripted
    /// stream of one quiet cid and one flooding cid.
    #[test]
    fn flood_watcher_reports_a_flood_its_stream_shows() {
        let quiet = line("10:00:00.0", "0x1");
        let flood = line("10:00:01.5", "0xaed03");
        let script = format!(
            "echo '{quiet}'; i=0; while [ $i -lt {FLOOD_LINES} ]; do echo '{flood}'; \
             i=$((i+1)); done; exec /bin/sleep 30"
        );
        let w = FloodWatcher::watch(sh(&script), Duration::from_secs(60)).unwrap();
        until("a flood from the stream", || w.flooded().is_some());
        let f = w.flooded().unwrap();
        assert_eq!(f.cid, "0xaed03");
        assert_eq!(f.lines, FLOOD_LINES);
        assert_eq!(f.first, "2026-11-01 10:00:01");
        let pid = w.pid().unwrap();
        assert_eq!(w.segments(), 1);
        assert_eq!(w.stop(), [f], "the quiet cid is no flood");
        assert!(group(pid).is_empty(), "the stream outlived stop()");
    }

    /// The real `log stream` starts in its own process group (no wrapper: the group is `log`
    /// alone) and reports no flood on a quiet second; `stop()` ends the group.
    #[test]
    fn flood_watcher_streams_on_this_mac() {
        let w = FloodWatcher::start().unwrap();
        until("log stream running", || {
            w.pid().is_some_and(|p| !group(p).is_empty())
        });
        let pid = w.pid().unwrap();
        assert_eq!(group(pid), [pid], "log stream runs alone in its group");
        let comm = Command::new("/bin/ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&comm.stdout).trim(), "/usr/bin/log");
        let floods = w.stop();
        // A real flood in this second would be news (R8); print it rather than fail on it.
        if !floods.is_empty() {
            eprintln!("WindowServer is flooding right now: {floods:?}");
        }
        assert!(group(pid).is_empty());
    }

    /// A `wintomac` killed mid-run leaves its `log stream` for at most one segment: each segment
    /// carries `log`'s own `--timeout`, and the real `log stream` ends by it with nobody to stop
    /// it.
    #[test]
    fn flood_log_stream_ends_by_its_own_timeout() {
        let argv = stream_argv(SEGMENT);
        let i = argv.iter().position(|a| a == "--timeout").unwrap();
        assert_eq!(argv[i + 1], SEGMENT.as_secs().to_string());
        assert!(SEGMENT <= Duration::from_secs(60));
        let one = stream_argv(Duration::from_secs(1));
        let mut child = Command::new(&one[0])
            .args(&one[1..])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let t0 = std::time::Instant::now();
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if t0.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("log stream --timeout 1 still ran after 15 s");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A segment that ends is followed by the next (the detector keeps counting across them), and
    /// one that outlives its deadline is killed with its group (the Rust deadline).
    #[test]
    fn flood_watcher_restarts_segments_and_kills_one_past_its_deadline() {
        let flood = line("10:00:01.5", "0xaed03");
        // Each segment prints half a flood and ends: two segments make the flood.
        let half = FLOOD_LINES / 2;
        let script =
            format!("i=0; while [ $i -lt {half} ]; do echo '{flood}'; i=$((i+1)); done; exit 0");
        let w = FloodWatcher::watch(sh(&script), Duration::from_secs(60)).unwrap();
        until("a second segment", || w.segments() >= 2);
        until("the flood across segments", || w.flooded().is_some());
        drop(w);

        let tmp = tempfile::tempdir().unwrap();
        let pids = tmp.path().join("pids");
        let script = format!("echo $$ >> '{}'; exec /bin/sleep 300", pids.display());
        let w = FloodWatcher::watch(sh(&script), Duration::from_millis(500)).unwrap();
        until("a segment killed at its deadline and a new one", || {
            w.segments() >= 2
        });
        let first: i32 = std::fs::read_to_string(&pids)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        until("the first segment gone", || {
            !wtm_sys::procinfo::exists(first)
        });
        let live = w.pid().unwrap();
        let _ = w.stop();
        assert!(group(live).is_empty(), "the live segment outlived stop()");
    }

    #[test]
    fn flood_watcher_stop_ends_its_process_group() {
        let w = FloodWatcher::start().unwrap();
        until("log stream running", || w.pid().is_some());
        let pid = w.pid().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(wtm_sys::procinfo::exists(i32::try_from(pid).unwrap()));
        let _ = w.stop();
        assert!(!wtm_sys::procinfo::exists(i32::try_from(pid).unwrap()));
        assert!(group(pid).is_empty(), "log stream outlived stop()");
    }

    #[test]
    fn flood_recent_runs_on_this_mac() {
        // No assertion on the count: the probe must work and finish in time.
        recent(Duration::from_secs(60), Duration::from_secs(60)).unwrap();
    }
}
