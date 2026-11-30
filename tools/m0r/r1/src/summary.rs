//! `r1 summary`: aggregates every run under `$DEV/m0r/r1/runs/<tag>/` into the R1 answer.
//!
//! Each run directory holds `run.kv` (from `r1 run`, plus `tag`, `mode` and `leaks_after` appended
//! by run.sh) and `gamelog.kv` (from `r1 gamelog` for the shim pid).
//!
//! Verdict rules (MILESTONES WP-0R.1 task 3, ARCHITECTURE §19):
//! - **identity**: every valid run shows the shim's name, bundle ID and pid in LaunchServices and a
//!   gamepolicyd `Found game … labelReason=infoPlist` + `IdentifiedGameGrant` for the shim pid.
//! - **fullscreengrant**: a fullscreen run gave `FullScreenGrant` to the shim pid (`paused` is fine).
//! - **verdict**: FAIL if either failed, PASS if both passed, otherwise PENDING.
//! - Game Mode `on` (A-lite) and the exit linger are recorded, not gated.

use crate::kv::Kv;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct RunRec {
    pub tag: String,
    pub mode: String,
    pub run: Kv,
    pub game: Kv,
}

pub fn load(dir: &Path) -> Result<Vec<RunRec>, String> {
    let mut out = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let p = e.path();
        let Ok(run) = fs::read_to_string(p.join("run.kv")) else {
            continue;
        };
        let run = Kv::parse(&run);
        let game = Kv::parse(&fs::read_to_string(p.join("gamelog.kv")).unwrap_or_default());
        let tag = run
            .get("tag")
            .map(str::to_string)
            .unwrap_or_else(|| e.file_name().to_string_lossy().to_string());
        let mode = run.get("mode").unwrap_or("windowed").to_string();
        out.push(RunRec {
            tag,
            mode,
            run,
            game,
        });
    }
    out.sort_by(|a, b| a.tag.cmp(&b.tag));
    Ok(out)
}

/// Nearest-rank percentile of an unsorted sample.
pub fn percentile(v: &[u64], p: f64) -> Option<u64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_unstable();
    let rank = ((p * s.len() as f64).ceil() as usize).clamp(1, s.len());
    Some(s[rank - 1])
}

pub struct Expect<'a> {
    pub bundle_id: &'a str,
    pub name: &'a str,
}

impl RunRec {
    pub fn valid(&self) -> bool {
        self.run
            .get("verdict_line")
            .is_some_and(|v| v.starts_with("PASS"))
            && self.run.get("deadline_hit") == Some("0")
    }

    pub fn ls_ok(&self, x: &Expect) -> bool {
        let r = &self.run;
        let exec_in_bundle = match (r.get("ls_exec_path"), r.get("ls_bundle_path")) {
            (Some(e), Some(b)) if !b.is_empty() => e.starts_with(&format!("{b}/Contents/MacOS/")),
            _ => false,
        };
        r.get("ls_bundle_id") == Some(x.bundle_id)
            && r.get("ls_name") == Some(x.name)
            && r.is_true("ls_pid_match")
            && exec_in_bundle
    }

    pub fn gp_ok(&self) -> bool {
        self.game.is_true("found_game")
            && self.game.get("label_reason") == Some("infoPlist")
            && self.game.is_true("identified_grant")
    }

    pub fn fs_grant(&self) -> bool {
        self.game.is_true("fullscreen_grant")
    }

    pub fn clean(&self) -> bool {
        self.run.get("leaks_after") == Some("0")
    }

    fn num(&self, k: &str) -> Option<u64> {
        self.run.get_u64(k)
    }
}

fn frac(k: usize, n: usize) -> String {
    format!("{k}/{n}")
}

fn dist<'a>(it: impl Iterator<Item = &'a str>) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for v in it {
        let v = if v.is_empty() { "-" } else { v };
        match counts.iter_mut().find(|(k, _)| k == v) {
            Some(c) => c.1 += 1,
            None => counts.push((v.to_string(), 1)),
        }
    }
    counts
        .iter()
        .map(|(k, c)| format!("{k}:{c}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn stats(kv: &mut Kv, prefix: &str, v: &[u64]) {
    let f = |x: Option<u64>| x.map(|n| n.to_string()).unwrap_or_default();
    kv.set(&format!("{prefix}_n"), v.len().to_string());
    kv.set(&format!("{prefix}_min"), f(v.iter().copied().min()));
    kv.set(&format!("{prefix}_p50"), f(percentile(v, 0.50)));
    kv.set(&format!("{prefix}_p95"), f(percentile(v, 0.95)));
    kv.set(&format!("{prefix}_max"), f(v.iter().copied().max()));
}

pub fn summarize(runs: &[RunRec], x: &Expect) -> Kv {
    let mut kv = Kv::new();
    let w: Vec<&RunRec> = runs.iter().filter(|r| r.mode == "windowed").collect();
    let fs: Vec<&RunRec> = runs
        .iter()
        .filter(|r| r.mode == "fullscreen" || r.mode == "alite")
        .collect();
    let al: Vec<&RunRec> = runs.iter().filter(|r| r.mode == "alite").collect();

    // Windowed: identity, linger, quit timing.
    let n = w.len();
    kv.set("windowed_runs", n.to_string());
    kv.set(
        "windowed_valid",
        frac(w.iter().filter(|r| r.valid()).count(), n),
    );
    kv.set(
        "windowed_ls_identity",
        frac(w.iter().filter(|r| r.ls_ok(x)).count(), n),
    );
    kv.set(
        "windowed_gamepolicyd_infoplist",
        frac(w.iter().filter(|r| r.gp_ok()).count(), n),
    );
    kv.set(
        "windowed_feature_level_11_1",
        frac(
            w.iter()
                .filter(|r| r.run.get("app.feature_level") == Some("11_1"))
                .count(),
            n,
        ),
    );
    kv.set(
        "windowed_clean_after_sweep",
        frac(w.iter().filter(|r| r.clean()).count(), n),
    );
    kv.set(
        "windowed_found_name",
        dist(w.iter().map(|r| r.game.get("found_name").unwrap_or(""))),
    );
    kv.set(
        "windowed_game_mode",
        dist(w.iter().map(|r| r.game.get("game_mode").unwrap_or(""))),
    );
    kv.set(
        "windowed_focus",
        dist(w.iter().map(|r| r.run.get("focus").unwrap_or(""))),
    );
    kv.set(
        "windowed_exit_codes",
        dist(w.iter().map(|r| r.run.get("exit_code").unwrap_or(""))),
    );
    kv.set(
        "windowed_msync_banner",
        frac(
            w.iter().filter(|r| r.run.is_true("msync_banner")).count(),
            n,
        ),
    );
    let linger: Vec<u64> = w.iter().filter_map(|r| r.num("linger_ms")).collect();
    stats(&mut kv, "linger_ms", &linger);
    kv.set(
        "linger_ge_5s",
        frac(linger.iter().filter(|&&l| l >= 5000).count(), linger.len()),
    );
    kv.set(
        "linger_ge_15s",
        frac(linger.iter().filter(|&&l| l >= 15000).count(), linger.len()),
    );
    let seen: Vec<u64> = w.iter().filter_map(|r| r.num("ls_seen_ms")).collect();
    stats(&mut kv, "ls_seen_ms", &seen);
    let gone: Vec<u64> = w
        .iter()
        .filter_map(|r| r.num("ls_gone_after_exit_ms"))
        .collect();
    stats(&mut kv, "ls_gone_after_exit_ms", &gone);
    kv.set(
        "ls_gone_le_1s",
        frac(gone.iter().filter(|&&g| g <= 1000).count(), n),
    );
    let srv: Vec<u64> = w
        .iter()
        .filter_map(|r| r.num("server_gone_after_exit_ms"))
        .collect();
    stats(&mut kv, "server_gone_after_exit_ms", &srv);
    kv.set(
        "server_gone_le_5s",
        frac(srv.iter().filter(|&&g| g <= 5000).count(), n),
    );
    let fps: Vec<u64> = w
        .iter()
        .filter_map(|r| r.run.get("app.fps").and_then(|f| f.parse::<f64>().ok()))
        .map(|f| f.round() as u64)
        .collect();
    stats(&mut kv, "fps", &fps);

    // Fullscreen (unattended) and A-lite runs.
    kv.set("fullscreen_runs", fs.len().to_string());
    kv.set(
        "fullscreen_ls_identity",
        frac(fs.iter().filter(|r| r.ls_ok(x)).count(), fs.len()),
    );
    kv.set(
        "fullscreen_grant_to_shim_pid",
        frac(fs.iter().filter(|r| r.fs_grant()).count(), fs.len()),
    );
    kv.set(
        "fullscreen_game_mode",
        dist(fs.iter().map(|r| r.game.get("game_mode").unwrap_or(""))),
    );
    kv.set("alite_runs", al.len().to_string());
    kv.set(
        "alite_game_mode_on",
        frac(
            al.iter()
                .filter(|r| r.game.get("game_mode") == Some("on"))
                .count(),
            al.len(),
        ),
    );
    kv.set(
        "alite_game_mode_on_after_found_ms",
        al.iter()
            .filter_map(|r| r.game.get("game_mode_on_after_found_ms"))
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(","),
    );
    kv.set(
        "alite_focus",
        dist(al.iter().map(|r| r.run.get("focus").unwrap_or(""))),
    );

    // Verdicts.
    let valid: Vec<&RunRec> = runs.iter().filter(|r| r.valid()).collect();
    kv.set("invalid_runs", (runs.len() - valid.len()).to_string());
    let identity = if valid.is_empty() {
        "PENDING"
    } else if valid.iter().all(|r| r.ls_ok(x) && r.gp_ok()) {
        "PASS"
    } else {
        "FAIL"
    };
    let fs_valid: Vec<&&RunRec> = fs.iter().filter(|r| r.valid()).collect();
    let fsg = if fs_valid.is_empty() {
        "PENDING"
    } else if fs_valid
        .iter()
        .any(|r| r.fs_grant() && r.ls_ok(x) && r.gp_ok())
    {
        "PASS"
    } else {
        "FAIL"
    };
    let gamemode = if al.is_empty() {
        "PENDING"
    } else if al.iter().any(|r| r.game.get("game_mode") == Some("on")) {
        "ON"
    } else {
        "NOT-ON"
    };
    let verdict = match (identity, fsg) {
        ("FAIL", _) | (_, "FAIL") => "FAIL",
        ("PASS", "PASS") => "PASS",
        _ => "PENDING",
    };
    kv.set("identity", identity);
    kv.set("fullscreengrant", fsg);
    kv.set("gamemode", gamemode);
    kv.set("verdict", verdict);
    kv
}

/// Human evidence lines for docs/design/m0r/r1-directshim.md.
pub fn text(kv: &Kv) -> String {
    let g = |k: &str| kv.get(k).unwrap_or("").to_string();
    let mut s = String::new();
    let reason = match g("verdict").as_str() {
        "PASS" => "identity and FullScreenGrant on Sikarugir's loader".to_string(),
        "FAIL" => format!(
            "identity {}, FullScreenGrant {}",
            g("identity"),
            g("fullscreengrant")
        ),
        _ => format!(
            "identity {} (windowed: lsappinfo {}, gamepolicyd infoPlist {}); FullScreenGrant {} until the fullscreen run in an approved window",
            g("identity"),
            g("windowed_ls_identity"),
            g("windowed_gamepolicyd_infoplist"),
            g("fullscreengrant")
        ),
    };
    s.push_str(&format!("verdict: {} ({reason})\n", g("verdict")));
    s.push_str(&format!(
        "identity: {} (lsappinfo name+bundle ID+pid {}; gamepolicyd Found game labelReason=infoPlist {}; valid runs {})\n",
        g("identity"),
        g("windowed_ls_identity"),
        g("windowed_gamepolicyd_infoplist"),
        g("windowed_valid")
    ));
    s.push_str(&format!(
        "fullscreengrant: {} (fullscreen runs {}, FullScreenGrant to the shim pid {}, game mode {})\n",
        g("fullscreengrant"),
        g("fullscreen_runs"),
        g("fullscreen_grant_to_shim_pid"),
        g("fullscreen_game_mode")
    ));
    s.push_str(&format!(
        "gamemode: {} (A-lite runs {}, on {}, on after identification ms [{}], focus {})\n",
        g("gamemode"),
        g("alite_runs"),
        g("alite_game_mode_on"),
        g("alite_game_mode_on_after_found_ms"),
        g("alite_focus")
    ));
    s.push_str(&format!(
        "linger: n={} min={} p50={} p95={} max={} ms; >=5 s {}; >=15 s {}\n",
        g("linger_ms_n"),
        g("linger_ms_min"),
        g("linger_ms_p50"),
        g("linger_ms_p95"),
        g("linger_ms_max"),
        g("linger_ge_5s"),
        g("linger_ge_15s")
    ));
    s.push_str(&format!(
        "quit: Dock entry gone after exit p50={} max={} ms (<=1 s {}); wineserver gone after exit p50={} max={} ms (<=5 s {})\n",
        g("ls_gone_after_exit_ms_p50"),
        g("ls_gone_after_exit_ms_max"),
        g("ls_gone_le_1s"),
        g("server_gone_after_exit_ms_p50"),
        g("server_gone_after_exit_ms_max"),
        g("server_gone_le_5s")
    ));
    s.push_str(&format!(
        "runs: windowed {} (valid {}, D3D11 FL 11_1 {}, clean after sweep {}, exit codes {}, focus {}, game mode {}, fps p50 {})\n",
        g("windowed_runs"),
        g("windowed_valid"),
        g("windowed_feature_level_11_1"),
        g("windowed_clean_after_sweep"),
        g("windowed_exit_codes"),
        g("windowed_focus"),
        g("windowed_game_mode"),
        g("fps_p50")
    ));
    s
}

/// One Markdown table row per run, for the evidence section of the R1 doc.
pub fn table(runs: &[RunRec], x: &Expect) -> String {
    let mut s = String::from(
        "| Run | Mode | Shim pid | Registered (ms) | App | FL | fps | lsappinfo identity | gamepolicyd | Grants (shim pid) | Game Mode | Linger (ms) | Dock gone (ms) | wineserver gone (ms) | focus | Leaks |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for r in runs {
        let g = |k: &str| r.run.get(k).unwrap_or("").to_string();
        let h = |k: &str| r.game.get(k).unwrap_or("").to_string();
        let ident = if r.ls_ok(x) {
            format!("\"{}\", {}", g("ls_name"), g("ls_type"))
        } else {
            format!(
                "MISMATCH \"{}\" {} pid_match={}",
                g("ls_name"),
                g("ls_bundle_id"),
                g("ls_pid_match")
            )
        };
        let gp = if h("found_game") == "1" {
            format!("Found \"{}\" {}", h("found_name"), h("label_reason"))
        } else {
            "not identified".to_string()
        };
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            r.tag,
            r.mode,
            g("shim_pid"),
            g("ls_seen_ms"),
            g("verdict_line"),
            g("app.feature_level"),
            g("app.fps"),
            ident,
            gp,
            h("grants"),
            h("game_mode"),
            g("linger_ms"),
            g("ls_gone_after_exit_ms"),
            g("server_gone_after_exit_ms"),
            g("focus"),
            g("leaks_after"),
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows_show_identity_and_numbers() {
        let mut bad = rec("w02", "windowed", 70, false, "paused");
        bad.run
            .set("ls_bundle_id", "com.codeweavers.CrossOver.wineloader");
        let t = table(&[rec("w01", "windowed", 60, false, "paused"), bad], &x());
        let rows: Vec<&str> = t.lines().collect();
        assert_eq!(rows.len(), 4);
        assert!(
            rows[2].starts_with(
                "| w01 | windowed | 100 | 900 | PASS d3d11 | 11_1 | 120.4 | \"R1 d3d11tri\""
            ),
            "{}",
            rows[2]
        );
        assert!(rows[2].contains("Found \"d3d11tri\" infoPlist"));
        assert!(rows[3].contains("MISMATCH"));
    }

    const BID: &str = "io.github.dsgallups.wintomac.m0r.r1.d3d11tri";
    const NAME: &str = "R1 d3d11tri";

    fn rec(tag: &str, mode: &str, linger: u64, fs_grant: bool, mode_state: &str) -> RunRec {
        let run = Kv::parse(&format!(
            "tag={tag}\nmode={mode}\nshim_pid=100\nverdict_line=PASS d3d11\ndeadline_hit=0\nexit_code=0\n\
             linger_ms={linger}\nls_name={NAME}\nls_bundle_id={BID}\nls_bundle_path=/x/R1.app\n\
             ls_exec_path=/x/R1.app/Contents/MacOS/d3d11tri\nls_pid=100\nls_pid_match=1\nls_seen_ms=900\n\
             ls_gone_after_exit_ms=150\nserver_gone_after_exit_ms=3100\nleaks_after=0\napp.feature_level=11_1\n\
             app.fps=120.4\nfocus=user-active-elsewhere\nmsync_banner=1\n"
        ));
        let game = Kv::parse(&format!(
            "found_game=1\nfound_name=d3d11tri\nlabel_reason=infoPlist\nidentified_grant=1\nfullscreen_grant={}\ngame_mode={mode_state}\ngame_mode_on_after_found_ms={}\n",
            if fs_grant { 1 } else { 0 },
            if mode_state == "on" { "560" } else { "" }
        ));
        RunRec {
            tag: tag.into(),
            mode: mode.into(),
            run,
            game,
        }
    }

    fn x() -> Expect<'static> {
        Expect {
            bundle_id: BID,
            name: NAME,
        }
    }

    #[test]
    fn percentile_nearest_rank() {
        let v: Vec<u64> = (1..=20).collect();
        assert_eq!(percentile(&v, 0.5), Some(10));
        assert_eq!(percentile(&v, 0.95), Some(19));
        assert_eq!(percentile(&v, 1.0), Some(20));
        assert_eq!(percentile(&[7], 0.5), Some(7));
        assert_eq!(percentile(&[], 0.5), None);
    }

    #[test]
    fn windowed_only_is_pending() {
        let runs: Vec<RunRec> = (1..=20)
            .map(|i| rec(&format!("w{i:02}"), "windowed", 40 + i, false, "paused"))
            .collect();
        let kv = summarize(&runs, &x());
        assert_eq!(kv.get("identity"), Some("PASS"));
        assert_eq!(kv.get("fullscreengrant"), Some("PENDING"));
        assert_eq!(kv.get("gamemode"), Some("PENDING"));
        assert_eq!(kv.get("verdict"), Some("PENDING"));
        assert_eq!(kv.get("windowed_ls_identity"), Some("20/20"));
        assert_eq!(kv.get("linger_ms_max"), Some("60"));
        assert_eq!(kv.get("linger_ge_5s"), Some("0/20"));
        assert_eq!(kv.get("ls_gone_le_1s"), Some("20/20"));
        assert_eq!(kv.get("server_gone_le_5s"), Some("20/20"));
        let t = text(&kv);
        assert!(t.starts_with("verdict: PENDING ("), "{t}");
        assert!(t.contains("linger: n=20"));
    }

    #[test]
    fn fullscreen_grant_makes_pass_and_paused_is_accepted() {
        let mut runs: Vec<RunRec> = (1..=3)
            .map(|i| rec(&format!("w{i:02}"), "windowed", 50, false, "paused"))
            .collect();
        runs.push(rec("fs01", "fullscreen", 50, true, "paused"));
        let kv = summarize(&runs, &x());
        assert_eq!(kv.get("fullscreengrant"), Some("PASS"));
        assert_eq!(kv.get("verdict"), Some("PASS"));
        assert!(text(&kv).starts_with("verdict: PASS ("));
    }

    #[test]
    fn fullscreen_without_grant_fails() {
        let runs = vec![
            rec("w01", "windowed", 50, false, "paused"),
            rec("fs01", "fullscreen", 50, false, "paused"),
        ];
        let kv = summarize(&runs, &x());
        assert_eq!(kv.get("fullscreengrant"), Some("FAIL"));
        assert_eq!(kv.get("verdict"), Some("FAIL"));
    }

    #[test]
    fn unbundled_identity_fails() {
        let mut r = rec("w01", "windowed", 50, false, "paused");
        r.run
            .set("ls_bundle_id", "com.codeweavers.CrossOver.wineloader");
        r.run.set("ls_name", "d3d11tri");
        let kv = summarize(&[r], &x());
        assert_eq!(kv.get("identity"), Some("FAIL"));
        assert_eq!(kv.get("verdict"), Some("FAIL"));
    }

    #[test]
    fn not_identified_by_gamepolicyd_fails() {
        let mut r = rec("w01", "windowed", 50, false, "paused");
        r.game.set("found_game", "0");
        let kv = summarize(&[r], &x());
        assert_eq!(kv.get("identity"), Some("FAIL"));
    }

    #[test]
    fn invalid_runs_do_not_decide() {
        let mut r = rec("w01", "windowed", 50, false, "paused");
        r.run.set("verdict_line", "FAIL d3d11 no device");
        r.game.set("found_game", "0");
        let kv = summarize(&[r], &x());
        assert_eq!(kv.get("invalid_runs"), Some("1"));
        assert_eq!(kv.get("identity"), Some("PENDING"));
    }

    #[test]
    fn alite_records_game_mode_on() {
        let runs = vec![
            rec("w01", "windowed", 50, false, "paused"),
            rec("al01", "alite", 50, true, "on"),
        ];
        let kv = summarize(&runs, &x());
        assert_eq!(kv.get("gamemode"), Some("ON"));
        assert_eq!(kv.get("alite_game_mode_on_after_found_ms"), Some("560"));
        assert_eq!(kv.get("verdict"), Some("PASS"));
    }

    #[test]
    fn long_linger_is_counted() {
        let runs = vec![
            rec("w01", "windowed", 15_200, false, "paused"),
            rec("w02", "windowed", 40, false, "paused"),
        ];
        let kv = summarize(&runs, &x());
        assert_eq!(kv.get("linger_ge_5s"), Some("1/2"));
        assert_eq!(kv.get("linger_ge_15s"), Some("1/2"));
        assert_eq!(kv.get("linger_ms_max"), Some("15200"));
    }

    #[test]
    fn load_reads_run_dirs() {
        let d = std::env::temp_dir().join(format!("r1-sum-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for (t, m) in [("w02", "windowed"), ("w01", "windowed")] {
            let r = rec(t, m, 10, false, "paused");
            fs::create_dir_all(d.join(t)).unwrap();
            fs::write(d.join(t).join("run.kv"), r.run.render()).unwrap();
            fs::write(d.join(t).join("gamelog.kv"), r.game.render()).unwrap();
        }
        fs::create_dir_all(d.join("not-a-run")).unwrap();
        let runs = load(&d).unwrap();
        assert_eq!(
            runs.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["w01", "w02"]
        );
        assert!(runs[0].gp_ok());
    }
}
