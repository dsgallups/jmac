//! `bootstrap_log.txt`: the Steam bootstrapper's own log, split into sessions at each
//! `Startup - updater built …` line (a port of `tools/m0r/steam-pin/bootlog.py`).
//!
//! A fresh `SteamSetup.exe /S` install shows the 2024 stage-1 updater, then the stage-2 updater,
//! then the final client [M WP-0R.4]. For each session this records the updater build, the
//! download host list with each host's `source`, the manifests it downloaded, where its package
//! downloads went, failures, and whether it suppressed an update (`steam.cfg`).

use std::collections::BTreeMap;

/// The line that proves a fetch of the live manifest from Valve (the pin fell back): WP-0R.4's
/// third gate counts lines containing it and wants 0.
pub const CDN_WIN64_MANIFEST: &str = "client-update.steamstatic.com/steam_client_win64";
/// The `source` of a host taken from `-overridepackageurl`.
pub const OVERRIDE_SOURCE: &str = "-overridepackageurl";

/// One download host as a session lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub rank: u32,
    /// `http://127.0.0.1:49651`.
    pub host: String,
    /// `/` or `/client/`.
    pub path: String,
    pub weight: u32,
    /// `-overridepackageurl` or `baked in`.
    pub source: String,
}

/// One bootstrapper session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// `May 20 2024 14:26:54`.
    pub updater: String,
    /// `[YYYY-MM-DD HH:MM:SS]` of its first and last line.
    pub start: String,
    pub end: String,
    pub launched_with: Option<String>,
    pub hosts: Vec<Host>,
    pub manifest_urls: Vec<String>,
    /// Versions from `Downloaded new manifest: … version N`.
    pub manifest_versions: Vec<u32>,
    /// `host:port` → pending downloads.
    pub package_hosts: BTreeMap<String, u32>,
    pub failures: Vec<String>,
    pub update_complete: bool,
    /// `Suppressing Steam update` (steam.cfg's `BootStrapperInhibitAll`).
    pub suppressed: bool,
}

impl Session {
    /// The override was this session's first host.
    pub fn used_override(&self) -> bool {
        self.hosts.iter().any(|h| h.source == OVERRIDE_SOURCE)
    }

    /// Still downloading or installing: a manifest was fetched, but no `Update complete` yet.
    pub fn in_progress(&self) -> bool {
        !self.manifest_versions.is_empty() && !self.update_complete
    }
}

/// `[YYYY-MM-DD HH:MM:SS] message` → (timestamp, message).
pub fn split_line(raw: &str) -> Option<(&str, &str)> {
    let t = raw.trim();
    let rest = t.strip_prefix('[')?;
    let (ts, msg) = rest.split_once("] ")?;
    let b = ts.as_bytes();
    let well_formed = b.len() == 19
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b' ',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        });
    well_formed.then_some((ts, msg))
}

fn parse_host(msg: &str) -> Option<Host> {
    // `1. http://127.0.0.1:49651, /, Realm 'steamglobal', weight was 999, source = '-overridepackageurl'`
    let (rank, rest) = msg.split_once(". ")?;
    let rank = rank.parse().ok()?;
    let mut parts = rest.splitn(5, ", ");
    let host = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let _realm = parts.next()?;
    let weight = parts.next()?.strip_prefix("weight was ")?.parse().ok()?;
    let source = parts
        .next()?
        .strip_prefix("source = '")?
        .strip_suffix('\'')?
        .to_owned();
    Some(Host {
        rank,
        host,
        path,
        weight,
        source,
    })
}

fn is_failure(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.starts_with("download failed")
        || m.starts_with("download skipped")
        || m.contains("failed to download")
        || m.contains("http error")
        || m.contains("unable to download")
}

/// Every session in the log text.
pub fn sessions(text: &str) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for raw in text.lines() {
        let Some((ts, msg)) = split_line(raw) else {
            continue;
        };
        if let Some(u) = msg.strip_prefix("Startup - updater built ") {
            out.push(Session {
                updater: u.trim().to_owned(),
                start: ts.to_owned(),
                end: ts.to_owned(),
                ..Session::default()
            });
            continue;
        }
        let Some(cur) = out.last_mut() else {
            continue;
        };
        cur.end = ts.to_owned();
        if let Some(l) = msg.strip_prefix("Startup - Steam Client launched with: ") {
            cur.launched_with = Some(l.to_owned());
        } else if let Some(h) = parse_host(msg) {
            cur.hosts.push(h);
        } else if let Some(u) = msg.strip_prefix("Downloading manifest: ") {
            cur.manifest_urls.push(u.trim().to_owned());
        } else if let Some(rest) = msg.strip_prefix("Downloaded new manifest: ") {
            if let Some(v) = rest
                .split_once(" version ")
                .and_then(|(_, v)| v.split(',').next())
                .and_then(|v| v.trim().parse().ok())
            {
                cur.manifest_versions.push(v);
            }
        } else if let Some(u) = msg.strip_prefix("Add pending download: ") {
            let host = u
                .trim()
                .split_once("://")
                .map(|(_, r)| r.split('/').next().unwrap_or_default().to_owned())
                .unwrap_or_default();
            *cur.package_hosts.entry(host).or_insert(0) += 1;
        } else if msg.starts_with("Update complete") {
            cur.update_complete = true;
        } else if msg.starts_with("Suppressing Steam update") {
            cur.suppressed = true;
        } else if is_failure(msg) {
            cur.failures.push(msg.to_owned());
        }
    }
    out
}

/// Lines of the whole log that fetched the live win64 manifest from Valve (WP-0R.4 gate 3,
/// `grep -c`).
pub fn cdn_win64_manifest_fetches(text: &str) -> u32 {
    u32::try_from(
        text.lines()
            .filter(|l| l.contains(CDN_WIN64_MANIFEST))
            .count(),
    )
    .unwrap_or(u32::MAX)
}

/// Lines of the whole log with `source = '-overridepackageurl'` (WP-0R.4 gate 2, `grep -q`).
pub fn override_lines(text: &str) -> u32 {
    u32::try_from(
        text.lines()
            .filter(|l| l.contains("source = '-overridepackageurl'"))
            .count(),
    )
    .unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRESH_PIN: &str = include_str!("testdata/fresh-pin/bootstrap_log.txt");
    const FRESH_LIVE: &str = include_str!("testdata/fresh-live/bootstrap_log.txt");
    const OVERRIDE_R6: &str = include_str!("testdata/override-r6/bootstrap_log.txt");

    /// The frozen WP-0R.4 attempt 2 answer (`testdata/../EXPECT` of the reference tool).
    #[test]
    fn client_bootstrap_log_matches_the_wp_0r_4_answer() {
        let s = sessions(FRESH_PIN);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].updater, "May 20 2024 14:26:54");
        assert_eq!(
            s[0].hosts
                .iter()
                .map(|h| format!("{}{} ({})", h.host, h.path, h.source))
                .collect::<Vec<_>>(),
            [
                "http://127.0.0.1:49651/ (-overridepackageurl)",
                "https://cdn.steamstatic.com/client/ (baked in)"
            ]
        );
        assert_eq!(
            s[0].manifest_urls,
            [
                "http://127.0.0.1:49651/steam_client_win32",
                "https://cdn.steamstatic.com/client/steam_client_win32"
            ]
        );
        assert_eq!(
            s[0].failures,
            ["Download failed: http error 404 (127.0.0.1:49651/steam_client_win32)"]
        );
        assert_eq!(s[0].manifest_versions, [1_769_731_672]);
        assert_eq!(s[0].package_hosts.get("cdn.steamstatic.com"), Some(&2));
        assert!(s[0].update_complete);
        assert_eq!(s[1].updater, "Jan 29 2026 14:35:32");
        assert_eq!(
            s[1].manifest_urls,
            ["http://127.0.0.1:49651/steam_client_win64"]
        );
        assert_eq!(s[1].manifest_versions, [1_791_918_634]);
        assert_eq!(s[1].package_hosts.get("127.0.0.1:49651"), Some(&2));
        assert_eq!(s[2].updater, "Oct 13 2026 11:45:33");
        assert!(s.iter().all(Session::used_override));
        assert_eq!(cdn_win64_manifest_fetches(FRESH_PIN), 0);
        assert_eq!(override_lines(FRESH_PIN), 3);
    }

    #[test]
    fn client_bootstrap_log_shows_the_live_fallback() {
        // A fresh install without the override fetched the live manifest from Valve.
        assert!(cdn_win64_manifest_fetches(FRESH_LIVE) > 0);
        assert_eq!(override_lines(FRESH_LIVE), 0);
        assert!(sessions(FRESH_LIVE).iter().all(|s| !s.used_override()));
        // r6: an already-bootstrapped install, one session, override first.
        let r6 = sessions(OVERRIDE_R6);
        assert_eq!(r6.len(), 1);
        assert!(r6[0].used_override());
        assert_eq!(r6[0].manifest_versions, [1_791_918_634]);
        assert!(
            r6[0]
                .launched_with
                .as_deref()
                .unwrap_or("")
                .contains("-overridepackageurl")
        );
    }

    #[test]
    fn client_bootstrap_log_tracks_suppression_and_progress() {
        let text = "[2026-11-01 22:27:01] Startup - updater built Oct 13 2026 11:45:33\n\
                    [2026-11-01 22:27:01] Suppressing Steam update (BootStrapperInhibitAll)\n\
                    garbage line\n\
                    [2026-11-01 22:28:00] Startup - updater built Oct 13 2026 11:45:33\n\
                    [2026-11-01 22:28:00] Downloaded new manifest: /steam_client_win64 version 7, installed version 6, existing pending version 0\n";
        let s = sessions(text);
        assert_eq!(s.len(), 2);
        assert!(s[0].suppressed && !s[0].in_progress());
        assert!(s[1].in_progress());
        assert_eq!(s[1].end, "2026-11-01 22:28:00");
        assert!(split_line("[2026-11-01 22:28:00]x").is_none());
        assert!(split_line("[2026-11-0x 22:28:00] x").is_none());
    }
}
