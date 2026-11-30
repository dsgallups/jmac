//! The panic hook shared by the app and the CLI: writes `crash/<ts>.log` (ARCHITECTURE §7.6,
//! §7.7, §16.4), keeps the last [`KEEP`], then runs the previous hook (which prints to stderr).
//!
//! Owner: Core (WP-0.3). The report holds the panic message, location, thread and a backtrace;
//! never the environment, tokens or account names.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Crash logs kept (§7.7).
pub const KEEP: usize = 20;

/// Installs the hook. `app` names the binary in the report (`wintomac-cli`, `wintomac-app`).
pub fn install(app: &'static str, crash_dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = payload_text(info.payload());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        let thread = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_owned();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let report = format_report(&Report {
            app,
            version: crate::VERSION,
            thread: &thread,
            message: &message,
            location: location.as_deref(),
            backtrace: &backtrace,
            unix_ms: now_ms(),
        });
        // A panic hook must not panic: a failed write only loses the log.
        if let Ok(path) = write_crash_log(&crash_dir, &report, now_ms()) {
            eprintln!("jmac: crash report written to {}", path.display());
        }
        previous(info);
    }));
}

/// The facts a crash report records.
#[derive(Debug, Clone, Copy)]
pub struct Report<'a> {
    pub app: &'a str,
    pub version: &'a str,
    pub thread: &'a str,
    pub message: &'a str,
    pub location: Option<&'a str>,
    pub backtrace: &'a str,
    pub unix_ms: u64,
}

/// The report text (`key: value` header, then the backtrace).
pub fn format_report(r: &Report<'_>) -> String {
    let mut s = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(s, "jmac crash report");
    let _ = writeln!(s, "app: {}", r.app);
    let _ = writeln!(s, "version: {}", r.version);
    let _ = writeln!(s, "time: {}", utc_stamp(r.unix_ms, true));
    let _ = writeln!(s, "thread: {}", r.thread);
    let _ = writeln!(s, "message: {}", r.message);
    let _ = writeln!(s, "location: {}", r.location.unwrap_or("<unknown>"));
    let _ = writeln!(s, "backtrace:\n{}", r.backtrace);
    s
}

/// Writes `report` to `<dir>/<ts>.log` (a suffix avoids collisions) and prunes to [`KEEP`].
pub fn write_crash_log(dir: &Path, report: &str, unix_ms: u64) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let stamp = utc_stamp(unix_ms, false);
    let mut path = dir.join(format!("{stamp}.log"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stamp}-{n}.log"));
        n += 1;
    }
    fs::write(&path, report)?;
    prune(dir, KEEP)?;
    Ok(path)
}

/// Removes the oldest `*.log` files beyond `keep` (names sort by time).
pub fn prune(dir: &Path, keep: usize) -> io::Result<()> {
    let mut logs: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "log"))
        .collect();
    logs.sort();
    if logs.len() > keep {
        for p in &logs[..logs.len() - keep] {
            fs::remove_file(p)?;
        }
    }
    Ok(())
}

fn payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_owned()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// `20261102T101500.123Z` (file names) or `2026-11-02T10:15:00.123Z` (`human`), UTC.
pub fn utc_stamp(unix_ms: u64, human: bool) -> String {
    let secs = unix_ms / 1000;
    let ms = unix_ms % 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days);
    if human {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
    } else {
        format!("{y:04}{mo:02}{d:02}T{h:02}{m:02}{s:02}.{ms:03}Z")
    }
}

/// Days since 1970-01-01 → (year, month, day), proleptic Gregorian (H. Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    // d is 1..=31 and m is 1..=12 by construction.
    (
        y,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_stamps_are_utc() {
        assert_eq!(utc_stamp(0, true), "1970-01-01T00:00:00.000Z");
        // This Mac's boot time in CCR-0R.3-1 (19:11:27 local, UTC-5) + 78 ms.
        assert_eq!(
            utc_stamp(1_793_578_287_078, true),
            "2026-11-02T00:11:27.078Z"
        );
        assert_eq!(utc_stamp(1_793_578_287_078, false), "20261102T001127.078Z");
        assert_eq!(utc_stamp(951_782_400_000, true), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn crash_log_is_written_unique_and_pruned() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("logs/crash");
        let report = format_report(&Report {
            app: "wintomac-cli",
            version: "0.1.0",
            thread: "main",
            message: "boom",
            location: Some("src/main.rs:1:1"),
            backtrace: "<bt>",
            unix_ms: 1_793_578_287_078,
        });
        assert!(report.contains("message: boom\n"));
        assert!(report.contains("time: 2026-11-02T00:11:27.078Z\n"));
        let a = write_crash_log(&dir, &report, 1_793_578_287_078).unwrap();
        let b = write_crash_log(&dir, &report, 1_793_578_287_078).unwrap();
        assert_eq!(a.file_name().unwrap(), "20261102T001127.078Z.log");
        assert_eq!(b.file_name().unwrap(), "20261102T001127.078Z-1.log");
        for i in 0..30u64 {
            write_crash_log(&dir, "x", 1_000_000 + i * 1000).unwrap();
        }
        let n = fs::read_dir(&dir).unwrap().count();
        assert_eq!(n, KEEP);
    }
}
