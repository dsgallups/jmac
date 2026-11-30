//! gamepolicyd's decisions, parsed from `log stream --style compact` output (docs/spikes/04 §1.1).
//!
//! Lines that matter (compact style; the first 23 characters are the local timestamp):
//! ```text
//! … gamepolicyd[762:703a4] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional("wine"), pid=83775, euid=501, labelReason=infoPlist)
//! … gamepolicyd[762:71211] [com.apple.gamepolicyd:Policy] Acquired assertion: <… target=<GPTarget euid=501 pid=83775 name=wine> attributes=[<FullScreenGrant>]>>
//! … gamepolicyd[762:71211] [com.apple.gamepolicyd:Common] Game mode status is now on.
//! … gamepolicyd[762:701b2] [com.apple.gamepolicyd:Common] Game exited via exit event. Games is now [:]
//! ```

use crate::kv::Kv;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    FoundGame {
        name: String,
        pid: u32,
        reason: String,
    },
    Grant {
        pid: u32,
        grant: String,
    },
    ModeStatus(String),
    GameExited,
}

/// Days since 1970-01-01 for a civil date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-11-01 20:14:38.159` → milliseconds on a local-time axis (only differences are used).
pub fn parse_ts(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 23
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b' '
        || b[13] != b':'
        || b[19] != b'.'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    let ms = ((n(11..13)? * 60 + n(14..16)?) * 60 + n(17..19)?) * 1000 + n(20..23)?;
    Some(days * 86_400_000 + ms)
}

fn digits_after(s: &str, key: &str) -> Option<u32> {
    let i = s.find(key)?;
    s[i + key.len()..]
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|d| d.parse().ok())
}

pub fn parse_line(line: &str) -> Option<(i64, Event)> {
    let t = parse_ts(line)?;
    if let Some(i) = line.find("Found game GameProcess(") {
        let rest = &line[i..];
        let name = match rest.find("Optional(\"") {
            Some(j) => {
                let r = &rest[j + 10..];
                r[..r.find('"')?].to_string()
            }
            None => String::new(),
        };
        let pid = digits_after(rest, "pid=")?;
        let reason = rest
            .find("labelReason=")
            .map(|j| {
                rest[j + 12..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
            })
            .unwrap_or_default();
        return Some((t, Event::FoundGame { name, pid, reason }));
    }
    if line.contains("Acquired assertion:") {
        let tgt = line.find("target=<GPTarget")?;
        let pid = digits_after(&line[tgt..], "pid=")?;
        let a = line.find("attributes=[<")?;
        let grant: String = line[a + 13..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        return Some((t, Event::Grant { pid, grant }));
    }
    if let Some(i) = line.find("Game mode status is now ") {
        let st: String = line[i + 24..]
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect();
        return Some((t, Event::ModeStatus(st)));
    }
    if line.contains("Game exited via exit event") {
        return Some((t, Event::GameExited));
    }
    None
}

pub fn parse(text: &str) -> Vec<(i64, Event)> {
    text.lines().filter_map(parse_line).collect()
}

/// What gamepolicyd decided about one pid (the shim's).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PidReport {
    pub found: bool,
    pub found_name: String,
    pub label_reason: String,
    pub grants: Vec<String>,
    /// The highest Game Mode state seen while the pid was a game: on > paused > off.
    pub game_mode: String,
    pub game_mode_on_after_found_ms: Option<i64>,
    pub fullscreen_grant_after_found_ms: Option<i64>,
    pub game_exited_after_found_ms: Option<i64>,
    /// Other pids gamepolicyd identified in the same capture (helpers, or the user's own games).
    pub other_found: Vec<u32>,
}

impl PidReport {
    pub fn has(&self, grant: &str) -> bool {
        self.grants.iter().any(|g| g == grant)
    }

    pub fn to_kv(&self) -> Kv {
        let mut kv = Kv::new();
        let b = |x: bool| if x { "1" } else { "0" };
        let opt = |x: Option<i64>| x.map(|v| v.to_string()).unwrap_or_default();
        kv.set("found_game", b(self.found));
        kv.set("found_name", &self.found_name);
        kv.set("label_reason", &self.label_reason);
        kv.set("grants", self.grants.join(","));
        kv.set("identified_grant", b(self.has("IdentifiedGameGrant")));
        kv.set("fullscreen_grant", b(self.has("FullScreenGrant")));
        kv.set("frontmost_grant", b(self.has("FrontmostGrant")));
        kv.set("consolemode_grant", b(self.has("ConsoleModeGrant")));
        kv.set("game_mode", &self.game_mode);
        kv.set(
            "game_mode_on_after_found_ms",
            opt(self.game_mode_on_after_found_ms),
        );
        kv.set(
            "fullscreen_grant_after_found_ms",
            opt(self.fullscreen_grant_after_found_ms),
        );
        kv.set(
            "game_exited_after_found_ms",
            opt(self.game_exited_after_found_ms),
        );
        kv.set(
            "other_found_pids",
            self.other_found
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
        kv
    }
}

fn rank(state: &str) -> u8 {
    match state {
        "on" => 3,
        "paused" => 2,
        "off" => 1,
        _ => 0,
    }
}

pub fn report(events: &[(i64, Event)], pid: u32) -> PidReport {
    let mut r = PidReport {
        game_mode: "off".into(),
        ..PidReport::default()
    };
    let mut found_t: Option<i64> = None;
    let mut exited = false;
    for (t, ev) in events {
        match ev {
            Event::FoundGame {
                name,
                pid: p,
                reason,
            } if *p == pid => {
                if found_t.is_none() {
                    found_t = Some(*t);
                    r.found = true;
                    r.found_name = name.clone();
                    r.label_reason = reason.clone();
                }
            }
            Event::FoundGame { pid: p, .. } => {
                if !r.other_found.contains(p) {
                    r.other_found.push(*p);
                }
            }
            Event::Grant { pid: p, grant } if *p == pid => {
                if !r.grants.contains(grant) {
                    r.grants.push(grant.clone());
                }
                if grant == "FullScreenGrant" && r.fullscreen_grant_after_found_ms.is_none() {
                    r.fullscreen_grant_after_found_ms = found_t.map(|f| t - f);
                }
            }
            Event::ModeStatus(st) if found_t.is_some() && !exited => {
                if rank(st) > rank(&r.game_mode) {
                    r.game_mode = st.clone();
                }
                if st == "on" && r.game_mode_on_after_found_ms.is_none() {
                    r.game_mode_on_after_found_ms = found_t.map(|f| t - f);
                }
            }
            Event::GameExited if found_t.is_some() && !exited => {
                exited = true;
                r.game_exited_after_found_ms = found_t.map(|f| t - f);
            }
            _ => {}
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lines from spikes/native-feel/results/fs-m2-LoaderMain.gamelog (the S04 fullscreen M2 run).
    const FS_M2: &str = r#"Filtering the log data using "process == "gamepolicyd""
Timestamp               Ty Process[PID:TID]
2026-11-01 20:14:38.159 Df gamepolicyd[762:703a4] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional("wine"), pid=83775, euid=501, labelReason=infoPlist)
2026-11-01 20:14:38.159 I  gamepolicyd[762:71211] [com.apple.gamepolicyd:Policy] Acquired assertion: <AcquiredAssertion: acquiredDate=2026-11-02 01:14:38 +0000 assertion=<GPAssertion: id=27 target=<GPTarget euid=501 pid=83775 name=wine> attributes=[<IdentifiedGameGrant>]>>
2026-11-01 20:14:38.160 Df gamepolicyd[762:71211] [com.apple.gamepolicyd:Common] Game mode status is now paused.
2026-11-01 20:14:38.474 I  gamepolicyd[762:71210] [com.apple.gamepolicyd:Policy] Acquired assertion: <AcquiredAssertion: acquiredDate=2026-11-02 01:14:38 +0000 assertion=<GPAssertion: id=28 target=<GPTarget euid=501 pid=83775 name=wine> attributes=[<FullScreenGrant>]>>
2026-11-01 20:14:38.716 I  gamepolicyd[762:71211] [com.apple.gamepolicyd:Policy] Acquired assertion: <AcquiredAssertion: acquiredDate=2026-11-02 01:14:38 +0000 assertion=<GPAssertion: id=29 target=<GPTarget euid=501 pid=83775 name=wine> attributes=[<FrontmostGrant>]>>
2026-11-01 20:14:38.716 I  gamepolicyd[762:71211] [com.apple.gamepolicyd:Policy] Acquired assertion: <AcquiredAssertion: acquiredDate=2026-11-02 01:14:38 +0000 assertion=<GPAssertion: id=30 target=<GPTarget euid=501 pid=83775 name=wine> attributes=[<ConsoleModeGrant>]>>
2026-11-01 20:14:38.717 Df gamepolicyd[762:71211] [com.apple.gamepolicyd:Common] Game mode status is now on.
2026-11-01 20:14:41.771 I  gamepolicyd[762:70510] [com.apple.gamepolicyd:Policy] Invalidated assertion: <AcquiredAssertion: acquiredDate=2026-11-02 01:14:38 +0000 assertion=<GPAssertion: id=28 target=<GPTarget euid=501 pid=83775 name=wine> attributes=[<FullScreenGrant>]>>
2026-11-01 20:14:41.772 Df gamepolicyd[762:70510] [com.apple.gamepolicyd:Common] Game mode status is now paused.
2026-11-01 20:14:41.892 I  gamepolicyd[762:701b2] [com.apple.gamepolicyd:Common] Game exited via exit event. Games is now [:]
2026-11-01 20:14:41.892 Df gamepolicyd[762:71210] [com.apple.gamepolicyd:Common] Game mode status is now off.
"#;

    #[test]
    fn timestamps() {
        let a = parse_ts("2026-11-01 20:14:38.159 Df").unwrap();
        let b = parse_ts("2026-11-01 20:14:38.717 Df").unwrap();
        assert_eq!(b - a, 558);
        let midnight = parse_ts("2026-11-02 00:00:00.000").unwrap();
        let before = parse_ts("2026-10-31 23:59:59.999").unwrap();
        assert_eq!(midnight - before, 86_400_001);
        assert_eq!(parse_ts("Timestamp               Ty"), None);
        assert_eq!(parse_ts("short"), None);
    }

    #[test]
    fn fullscreen_m2_run_reaches_game_mode_on() {
        let ev = parse(FS_M2);
        let r = report(&ev, 83775);
        assert!(r.found);
        assert_eq!(r.found_name, "wine");
        assert_eq!(r.label_reason, "infoPlist");
        assert_eq!(
            r.grants,
            [
                "IdentifiedGameGrant",
                "FullScreenGrant",
                "FrontmostGrant",
                "ConsoleModeGrant"
            ]
        );
        assert_eq!(r.game_mode, "on");
        assert_eq!(r.game_mode_on_after_found_ms, Some(558));
        assert_eq!(r.fullscreen_grant_after_found_ms, Some(315));
        assert_eq!(r.game_exited_after_found_ms, Some(3733));
        assert!(r.other_found.is_empty());
        let kv = r.to_kv();
        assert_eq!(kv.get("fullscreen_grant"), Some("1"));
        assert_eq!(kv.get("label_reason"), Some("infoPlist"));
    }

    #[test]
    fn grants_of_other_pids_do_not_count() {
        let ev = parse(FS_M2);
        let r = report(&ev, 1);
        assert!(!r.found);
        assert!(r.grants.is_empty());
        assert_eq!(r.game_mode, "off");
        assert_eq!(r.other_found, vec![83775]);
        assert_eq!(r.to_kv().get("fullscreen_grant"), Some("0"));
    }

    #[test]
    fn windowed_run_is_identified_and_paused() {
        let text = "2026-11-01 20:00:00.100 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Found game GameProcess(Optional(\"d3d11tri\"), pid=500, euid=501, labelReason=infoPlist)\n\
2026-11-01 20:00:00.101 I  gamepolicyd[762:1] [com.apple.gamepolicyd:Policy] Acquired assertion: <AcquiredAssertion: assertion=<GPAssertion: id=1 target=<GPTarget euid=501 pid=500 name=d3d11tri> attributes=[<IdentifiedGameGrant>]>>\n\
2026-11-01 20:00:00.102 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Game mode status is now paused.\n\
2026-11-01 20:00:03.000 I  gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Game exited via exit event. Games is now [:]\n\
2026-11-01 20:00:03.001 Df gamepolicyd[762:1] [com.apple.gamepolicyd:Common] Game mode status is now off.\n";
        let r = report(&parse(text), 500);
        assert!(r.found);
        assert_eq!(r.found_name, "d3d11tri");
        assert!(r.has("IdentifiedGameGrant"));
        assert!(!r.has("FullScreenGrant"));
        assert_eq!(r.game_mode, "paused");
        assert_eq!(r.game_mode_on_after_found_ms, None);
        assert_eq!(r.game_exited_after_found_ms, Some(2900));
    }

    #[test]
    fn games_added_line_is_not_a_found_event() {
        let l = "2026-11-01 18:59:05.049 I  gamepolicyd[818:1] [com.apple.gamepolicyd:Common] \tGames added. Games is now [<type=Application identifier=x AUID=501>: GameProcess(Optional(\"GameCtl\"), pid=90065, euid=501, labelReason=infoPlist)]";
        assert_eq!(parse_line(l), None);
    }
}
