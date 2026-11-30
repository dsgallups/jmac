//! ProtonDB data (ARCHITECTURE §14 "ProtonDB", research 05 §1): the monthly ODbL side-car
//! `compat/protondb-<yyyymm>.json` that `cargo xtask protondb` builds from the
//! `bdefore/protondb-data` dump, and the live summaries endpoint's answer with its cache rules.
//!
//! Both are a **Linux/Proton hint**, never a verdict for macOS and never a change to a launch's
//! configuration. The side-car is a Derivative Database under the ODbL, so it ships as its own
//! attributed file, never mixed into the CC0 recipes.
//!
//! Self-contained (std, serde, serde_json, no other module of this crate): `xtask/src/protondb.rs`
//! compiles this file through `#[path]`, so the builder and the readers are one code.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// The side-car's schema (`"schema": 1`).
pub const SIDECAR_SCHEMA: u32 = 1;
/// The side-car's `kind`.
pub const SIDECAR_KIND: &str = "protondb";
/// How the tiers are computed (`method` in the side-car); a change of method is a new id.
pub const METHOD: &str = "wintomac-protondb-1";
/// The licence of the side-car (a Derivative Database of the ProtonDB reports export).
pub const LICENCE: &str = "ODbL-1.0";
/// The attribution the side-car and every view of it carry.
pub const ATTRIBUTION: &str = "Contains information from the ProtonDB reports export \
(https://www.protondb.com, https://github.com/bdefore/protondb-data), which is made available \
under the Open Database License v1.0 (https://opendatacommons.org/licenses/odbl/1-0/); individual \
contents under the Database Contents License v1.0. Derived by jmac: a Linux/Proton hint, \
never a macOS verdict.";
/// The label the UI shows next to every ProtonDB value.
pub const LABEL: &str = "Linux/Proton hint";

/// The live summaries endpoint (research 05 §1.1). Called only from Rust: its CORS header admits
/// only `https://www.protondb.com`.
pub const SUMMARY_BASE: &str = "https://www.protondb.com/api/v1/reports/summaries/";
/// How long a live answer is used without asking again (§14: a 7-day TTL).
pub const LIVE_TTL_S: u64 = 7 * 24 * 3600;
/// At most one live request per second (§14).
pub const MIN_INTERVAL_MS: u64 = 1000;
/// The live cache entry's schema.
pub const LIVE_SCHEMA: u32 = 1;

/// Reports this recent (before the newest report in the dump) decide the tier when there are at
/// least [`RECENT_MIN`] of them; otherwise every report does.
pub const RECENT_WINDOW_S: i64 = 2 * 365 * 24 * 3600;
pub const RECENT_MIN: u32 = 3;
/// Launch-option tokens kept per app, and how many reports must share one.
pub const LAUNCH_TOP: usize = 5;
pub const LAUNCH_MIN_COUNT: u32 = 2;

/// The ProtonDB tier scale (plus `pending` in the live answer, which is "no tier yet").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Borked,
    Bronze,
    Silver,
    Gold,
    Platinum,
}

impl Tier {
    pub const ALL: [Tier; 5] = [
        Tier::Borked,
        Tier::Bronze,
        Tier::Silver,
        Tier::Gold,
        Tier::Platinum,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Tier::Borked => "borked",
            Tier::Bronze => "bronze",
            Tier::Silver => "silver",
            Tier::Gold => "gold",
            Tier::Platinum => "platinum",
        }
    }

    /// `pending` and unknown spellings are `None` (Heroic reads a missing tier as "API changed?").
    pub fn parse(s: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.key() == s)
    }

    /// 0 (borked) … 4 (platinum).
    pub fn points(self) -> u32 {
        match self {
            Tier::Borked => 0,
            Tier::Bronze => 1,
            Tier::Silver => 2,
            Tier::Gold => 3,
            Tier::Platinum => 4,
        }
    }

    /// The tier of a mean score in milli-points (0..=4000), rounded to the nearest tier.
    pub fn of_score(milli: u32) -> Tier {
        match milli {
            0..500 => Tier::Borked,
            500..1500 => Tier::Bronze,
            1500..2500 => Tier::Silver,
            2500..3500 => Tier::Gold,
            _ => Tier::Platinum,
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

// ------------------------------------------------------------------------------------------------
// The dump

/// A dump value whose type varies between reports: a string, an integer, or anything else
/// (read without building a tree, so a 500 MB dump parses quickly).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Flex {
    #[default]
    Absent,
    Str(String),
    Int(i64),
    Other,
}

impl Flex {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Flex::Str(s) => Some(s),
            _ => None,
        }
    }

    /// `Some(true)` for `"yes"`, `Some(false)` for `"no"`, else `None`.
    pub fn yes_no(&self) -> Option<bool> {
        match self.as_str()? {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }

    /// A positive integer from a number or a decimal string.
    pub fn int(&self) -> Option<i64> {
        match self {
            Flex::Int(n) => Some(*n),
            Flex::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Flex {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Flex, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Flex;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any value")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Flex, E> {
                Ok(Flex::Str(v.to_owned()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Flex, E> {
                Ok(Flex::Str(v))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Flex, E> {
                Ok(Flex::Int(v))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Flex, E> {
                Ok(i64::try_from(v).map_or(Flex::Other, Flex::Int))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Flex, E> {
                Ok(Flex::Other)
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Flex, E> {
                Ok(Flex::Other)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Flex, E> {
                Ok(Flex::Other)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Flex, E> {
                Ok(Flex::Other)
            }
            fn visit_some<D2: serde::Deserializer<'de>>(self, d: D2) -> Result<Flex, D2::Error> {
                Flex::deserialize(d)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<Flex, A::Error> {
                while a.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(Flex::Other)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<Flex, A::Error> {
                while a
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(Flex::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// One report of `reports_piiremoved.json`, as much as the index reads (research 05 §1.2). Every
/// other key is ignored; a value of an unexpected type counts as absent.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Report {
    #[serde(default)]
    pub app: ReportApp,
    #[serde(default)]
    pub responses: Responses,
    /// Unix seconds.
    #[serde(default)]
    pub timestamp: Flex,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ReportApp {
    #[serde(default)]
    pub steam: ReportSteam,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ReportSteam {
    /// A string in most reports, a number in some.
    #[serde(default, rename = "appId")]
    pub app_id: Flex,
}

/// The `responses` keys the tier reads. Values are `"yes"`/`"no"` strings in the dump.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Responses {
    pub verdict: Flex,
    pub verdict_oob: Flex,
    pub installs: Flex,
    pub opens: Flex,
    pub starts_play: Flex,
    pub audio_faults: Flex,
    pub graphical_faults: Flex,
    pub input_faults: Flex,
    pub performance_faults: Flex,
    pub save_game_faults: Flex,
    pub stability_faults: Flex,
    pub windowing_faults: Flex,
    pub significant_bugs: Flex,
    pub is_impacted_by_anti_cheat: Flex,
    pub launch_options: Flex,
}

impl Report {
    /// The Steam appid, from a string or a number; `None` for anything else (or 0).
    pub fn appid(&self) -> Option<u32> {
        let n = u32::try_from(self.app.steam.app_id.int()?).ok()?;
        (n > 0).then_some(n)
    }

    pub fn time(&self) -> Option<i64> {
        self.timestamp.int()
    }

    /// The report's own tier (`METHOD`): a report that does not play (verdict, installs, opens
    /// or starts-play answered "no") is borked; otherwise the faults decide it: none and out of
    /// the box → platinum, none → gold, one → silver, more → bronze. `None` without a verdict.
    pub fn tier(&self) -> Option<Tier> {
        let r = &self.responses;
        let verdict = r.verdict.yes_no()?;
        let plays = verdict
            && [&r.installs, &r.opens, &r.starts_play]
                .iter()
                .all(|v| v.yes_no() != Some(false));
        if !plays {
            return Some(Tier::Borked);
        }
        let faults = [
            &r.audio_faults,
            &r.graphical_faults,
            &r.input_faults,
            &r.performance_faults,
            &r.save_game_faults,
            &r.stability_faults,
            &r.windowing_faults,
            &r.significant_bugs,
        ]
        .iter()
        .filter(|v| v.yes_no() == Some(true))
        .count();
        Some(match faults {
            0 if r.verdict_oob.yes_no() == Some(true) => Tier::Platinum,
            0 => Tier::Gold,
            1 => Tier::Silver,
            _ => Tier::Bronze,
        })
    }
}

/// The launch-option tokens worth a recipe author's look (`-dx11`, `+com_skipIntroVideo`,
/// `DXVK_ASYNC=1`): `%command%`, Linux-only wrappers and variables, and anything that looks like a
/// path or is long are dropped, so no home directory or user name reaches the side-car.
pub fn launch_tokens(options: &str) -> Vec<String> {
    const WRAPPERS: [&str; 10] = [
        "gamemoderun",
        "mangohud",
        "prime-run",
        "gamescope",
        "strangle",
        "taskset",
        "env",
        "nice",
        "obs-gamecapture",
        "--",
    ];
    const LINUX_VARS: [&str; 14] = [
        "__GL_",
        "__NV_",
        "PULSE_",
        "MESA_",
        "RADV_",
        "AMD_",
        "DRI_",
        "LIBGL_",
        "VK_ICD",
        "ENABLE_VKBASALT",
        "MANGOHUD",
        "SDL_VIDEODRIVER",
        "LD_",
        "DXVK_FILTER_DEVICE_NAME",
    ];
    let mut out = Vec::new();
    for t in options.split_whitespace() {
        let t = t.trim_matches(|c| c == '"' || c == '\'');
        if t.is_empty()
            || t.len() > 48
            || t.contains("%command%")
            || t.contains('/')
            || t.contains('\\')
            || t.contains('~')
            || t.contains('$')
            || t.contains('@')
            || WRAPPERS.contains(&t)
            || !t.is_ascii()
            || t.chars().any(char::is_control)
        {
            continue;
        }
        if let Some((k, _)) = t.split_once('=') {
            let is_var = !k.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !k.starts_with(|c: char| c.is_ascii_digit());
            if is_var && LINUX_VARS.iter().any(|p| k.starts_with(p)) {
                continue;
            }
            if is_var || t.starts_with(['-', '+']) {
                out.push(t.to_owned());
            }
            continue;
        }
        if t.starts_with(['-', '+']) && t.len() > 1 {
            out.push(t.to_owned());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// What the index keeps per app while it reads the dump.
#[derive(Debug, Clone, Default)]
struct AppAcc {
    /// (timestamp, tier) of every report with a verdict.
    tiers: Vec<(i64, Tier)>,
    oob_yes: u32,
    oob_answered: u32,
    anticheat_yes: u32,
    anticheat_answered: u32,
    launch: HashMap<String, u32>,
    newest: i64,
}

/// Builds the side-car from the dump's reports, one at a time.
#[derive(Debug, Default)]
pub struct Builder {
    apps: HashMap<u32, AppAcc>,
    reports: u64,
    skipped: u64,
    newest: i64,
}

impl Builder {
    pub fn new() -> Builder {
        Builder::default()
    }

    /// Adds one report; a report without an appid or a verdict is counted as skipped.
    pub fn add(&mut self, r: &Report) {
        let (Some(appid), Some(tier)) = (r.appid(), r.tier()) else {
            self.skipped += 1;
            return;
        };
        let t = r.time().unwrap_or(0);
        self.reports += 1;
        self.newest = self.newest.max(t);
        let a = self.apps.entry(appid).or_default();
        a.tiers.push((t, tier));
        a.newest = a.newest.max(t);
        let resp = &r.responses;
        if let Some(oob) = resp.verdict_oob.yes_no() {
            a.oob_answered += 1;
            a.oob_yes += u32::from(oob);
        }
        if let Some(ac) = resp.is_impacted_by_anti_cheat.yes_no() {
            a.anticheat_answered += 1;
            a.anticheat_yes += u32::from(ac);
        }
        if let Some(opts) = resp.launch_options.as_str() {
            for tok in launch_tokens(opts) {
                *a.launch.entry(tok).or_default() += 1;
            }
        }
    }

    /// The side-car. Deterministic: the same reports in any order give the same bytes.
    pub fn finish(self, snapshot: &str, source: Source) -> Sidecar {
        let cutoff = self.newest.saturating_sub(RECENT_WINDOW_S);
        let mut apps: Vec<AppHint> = self
            .apps
            .into_iter()
            .map(|(appid, a)| {
                let recent: Vec<Tier> = a
                    .tiers
                    .iter()
                    .filter(|(t, _)| *t >= cutoff)
                    .map(|(_, tier)| *tier)
                    .collect();
                let used: Vec<Tier> =
                    if u32::try_from(recent.len()).unwrap_or(u32::MAX) >= RECENT_MIN {
                        recent
                    } else {
                        a.tiers.iter().map(|(_, t)| *t).collect()
                    };
                let n = u64::try_from(used.len()).unwrap_or(u64::MAX).max(1);
                let sum: u64 = used.iter().map(|t| u64::from(t.points()) * 1000).sum();
                let score = u32::try_from((sum + n / 2) / n).unwrap_or(4000).min(4000);
                let mut launch: Vec<(String, u32)> = a
                    .launch
                    .into_iter()
                    .filter(|(_, c)| *c >= LAUNCH_MIN_COUNT)
                    .collect();
                launch.sort_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
                launch.truncate(LAUNCH_TOP);
                AppHint {
                    appid,
                    tier: Tier::of_score(score),
                    reports: u32::try_from(a.tiers.len()).unwrap_or(u32::MAX),
                    used: u32::try_from(used.len()).unwrap_or(u32::MAX),
                    score,
                    oob: milli(a.oob_yes, a.oob_answered),
                    anticheat: milli(a.anticheat_yes, a.anticheat_answered),
                    latest: date_of(a.newest),
                    launch: launch.into_iter().map(|(t, _)| t).collect(),
                }
            })
            .collect();
        apps.sort_by_key(|a| a.appid);
        Sidecar {
            schema: SIDECAR_SCHEMA,
            kind: SIDECAR_KIND.to_owned(),
            snapshot: snapshot.to_owned(),
            method: METHOD.to_owned(),
            licence: LICENCE.to_owned(),
            attribution: ATTRIBUTION.to_owned(),
            label: LABEL.to_owned(),
            source,
            newest_report: date_of(self.newest),
            reports: self.reports,
            skipped: self.skipped,
            apps,
        }
    }
}

/// Streams the dump (`reports_piiremoved.json`, one JSON array of reports) into `b` without
/// holding it in memory.
pub fn read_dump<R: std::io::Read>(reader: R, b: &mut Builder) -> Result<(), SidecarError> {
    use serde::de::DeserializeSeed;
    struct Seq<'a>(&'a mut Builder);
    impl<'de> serde::de::DeserializeSeed<'de> for Seq<'_> {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_seq(self)
        }
    }
    impl<'de> serde::de::Visitor<'de> for Seq<'_> {
        type Value = ();
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of reports")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<(), A::Error> {
            while let Some(r) = a.next_element::<Report>()? {
                self.0.add(&r);
            }
            Ok(())
        }
    }
    let mut de =
        serde_json::Deserializer::from_reader(std::io::BufReader::with_capacity(1 << 20, reader));
    Seq(b)
        .deserialize(&mut de)
        .map_err(|e| SidecarError(format!("the dump: {e}")))?;
    de.end()
        .map_err(|e| SidecarError(format!("the dump: trailing data: {e}")))
}

/// `yes / answered` in milli-units; `None` with no answer.
fn milli(yes: u32, answered: u32) -> Option<u32> {
    (answered > 0).then(|| {
        let v = (u64::from(yes) * 1000 + u64::from(answered) / 2) / u64::from(answered);
        u32::try_from(v).unwrap_or(1000)
    })
}

/// `YYYY-MM-DD` (UTC) of unix seconds; the epoch for anything before it.
pub fn date_of(unix: i64) -> String {
    let days = unix.max(0) / 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Where a side-car's data comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The catalog component pinning the input (`component/protondb-reports-2026-11`).
    pub component: String,
    pub url: String,
    pub sha256: String,
}

/// `compat/protondb-<yyyymm>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub schema: u32,
    pub kind: String,
    /// `yyyymm` of the dump (`202611`).
    pub snapshot: String,
    pub method: String,
    pub licence: String,
    pub attribution: String,
    pub label: String,
    pub source: Source,
    /// The newest report's date.
    pub newest_report: String,
    /// Reports read (with an appid and a verdict) and skipped.
    pub reports: u64,
    pub skipped: u64,
    /// Sorted by appid, one per app.
    pub apps: Vec<AppHint>,
}

/// One app's hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppHint {
    pub appid: u32,
    pub tier: Tier,
    /// Every report with a verdict.
    pub reports: u32,
    /// The reports the tier comes from: those of the last two years before the dump's newest
    /// report when there are at least three, else all of them.
    pub used: u32,
    /// The mean report tier in milli-points (0 = borked … 4000 = platinum).
    pub score: u32,
    /// Share of the reports answering "out of the box" that said yes, in milli-units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oob: Option<u32>,
    /// Share of the reports answering "impacted by anti-cheat" that said yes, in milli-units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anticheat: Option<u32>,
    /// The newest report's date.
    pub latest: String,
    /// The most common launch-option tokens (≤ 5, each in ≥ 2 reports), as recipe seeds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch: Vec<String>,
}

/// Why a side-car text is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarError(pub String);

impl fmt::Display for SidecarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Sidecar {
    /// The canonical text: one app per line, so a monthly update diffs per app.
    pub fn to_text(&self) -> String {
        let mut head = self.clone();
        head.apps.clear();
        let head = serde_json::to_string_pretty(&head).unwrap_or_default();
        // `"apps": []` is the last field: splice the rows in.
        let mut out = head
            .strip_suffix("\n}")
            .and_then(|h| h.strip_suffix("\"apps\": []"))
            .unwrap_or(&head)
            .to_owned();
        out.push_str("\"apps\": [\n");
        for (i, a) in self.apps.iter().enumerate() {
            out.push_str("    ");
            out.push_str(&serde_json::to_string(a).unwrap_or_default());
            if i + 1 < self.apps.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ]\n}\n");
        out
    }

    /// Parses and checks a side-car (`compat/protondb-<yyyymm>.json`).
    pub fn parse(text: &str) -> Result<Sidecar, SidecarError> {
        let s: Sidecar =
            serde_json::from_str(text).map_err(|e| SidecarError(format!("not a side-car: {e}")))?;
        let problems = s.check();
        if problems.is_empty() {
            Ok(s)
        } else {
            Err(SidecarError(problems.join("; ")))
        }
    }

    /// Every rule a side-car keeps (empty = valid).
    pub fn check(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.schema != SIDECAR_SCHEMA {
            p.push(format!("schema {} (want {SIDECAR_SCHEMA})", self.schema));
        }
        if self.kind != SIDECAR_KIND {
            p.push(format!("kind `{}` (want `{SIDECAR_KIND}`)", self.kind));
        }
        if !is_snapshot(&self.snapshot) {
            p.push(format!("snapshot `{}` is not yyyymm", self.snapshot));
        }
        if self.licence != LICENCE || self.attribution.is_empty() {
            p.push("an ODbL side-car carries its licence and attribution".into());
        }
        if self.source.sha256.len() != 64
            || !self.source.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            p.push("source.sha256 is not a sha256".into());
        }
        let mut last = 0;
        let mut total: u64 = 0;
        for a in &self.apps {
            if a.appid <= last {
                p.push(format!("apps are not sorted by appid at {}", a.appid));
                break;
            }
            last = a.appid;
            total += u64::from(a.reports);
            if a.used == 0 || a.used > a.reports {
                p.push(format!(
                    "{}: {} of {} reports used",
                    a.appid, a.used, a.reports
                ));
            }
            if a.score > 4000 || Tier::of_score(a.score) != a.tier {
                p.push(format!(
                    "{}: tier {} does not follow score {}",
                    a.appid, a.tier, a.score
                ));
            }
            if a.oob.is_some_and(|v| v > 1000) || a.anticheat.is_some_and(|v| v > 1000) {
                p.push(format!("{}: a share above 1000 milli", a.appid));
            }
            if a.launch.len() > LAUNCH_TOP {
                p.push(format!("{}: more than {LAUNCH_TOP} launch tokens", a.appid));
            }
        }
        if total != self.reports {
            p.push(format!(
                "the apps hold {total} reports, the header says {}",
                self.reports
            ));
        }
        p
    }

    /// The hints by appid.
    pub fn index(&self) -> BTreeMap<u32, &AppHint> {
        self.apps.iter().map(|a| (a.appid, a)).collect()
    }

    /// The hint for one app (binary search: the apps are sorted).
    pub fn get(&self, appid: u32) -> Option<&AppHint> {
        self.apps
            .binary_search_by_key(&appid, |a| a.appid)
            .ok()
            .and_then(|i| self.apps.get(i))
    }

    /// `protondb-<snapshot>.json`.
    pub fn file_name(&self) -> String {
        file_name(&self.snapshot)
    }
}

/// `protondb-<yyyymm>.json`.
pub fn file_name(snapshot: &str) -> String {
    format!("protondb-{snapshot}.json")
}

/// The snapshot of a side-car file name (`protondb-202611.json` → `202611`).
pub fn snapshot_of_file(name: &str) -> Option<&str> {
    name.strip_prefix("protondb-")?
        .strip_suffix(".json")
        .filter(|s| is_snapshot(s))
}

/// `yyyymm` with a month 01..=12.
pub fn is_snapshot(s: &str) -> bool {
    s.len() == 6
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.get(4..)
            .and_then(|m| m.parse::<u8>().ok())
            .is_some_and(|m| (1..=12).contains(&m))
}

// ------------------------------------------------------------------------------------------------
// The live endpoint

/// The live summary (`GET <SUMMARY_BASE><appid>.json`), for example
/// `{"bestReportedTier":"platinum","confidence":"strong","score":0.77,"tier":"gold","total":2777,
/// "trendingTier":"platinum"}`. Unknown keys are ignored (the API is undocumented).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub best_reported_tier: Option<String>,
    #[serde(default)]
    pub trending_tier: Option<String>,
    #[serde(default)]
    pub confidence: Option<String>,
    /// 0..1 in the answer; kept as sent.
    #[serde(default)]
    pub score: Option<serde_json::Number>,
    #[serde(default)]
    pub total: Option<u64>,
}

impl Summary {
    /// Parses an answer body; one without a tier string is refused (the API changed).
    pub fn parse(body: &str) -> Result<Summary, SidecarError> {
        let s: Summary = serde_json::from_str(body)
            .map_err(|e| SidecarError(format!("not a ProtonDB summary: {e}")))?;
        if s.tier.is_none() {
            return Err(SidecarError(
                "a ProtonDB summary without `tier` (API changed?)".into(),
            ));
        }
        Ok(s)
    }

    /// The tier; `None` for `pending` or an unknown spelling.
    pub fn tier(&self) -> Option<Tier> {
        self.tier.as_deref().and_then(Tier::parse)
    }

    /// The report count.
    pub fn reports(&self) -> u32 {
        self.total
            .map_or(0, |t| u32::try_from(t).unwrap_or(u32::MAX))
    }
}

/// A live answer as cached in `compat/protondb-live/<appid>.json` (ETag cache, §5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveEntry {
    pub schema: u32,
    pub appid: u32,
    /// The answer's `ETag`, sent back as `If-None-Match`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// When the answer was last confirmed (unix seconds): a `200` or a `304`.
    pub checked_at: u64,
    /// `None`: ProtonDB has no summary for the app (a `404`), cached like an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
}

impl LiveEntry {
    /// Within the TTL: used without a request.
    pub fn is_fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.checked_at) < LIVE_TTL_S && now >= self.checked_at
    }

    pub fn to_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_default();
        s.push('\n');
        s
    }

    pub fn parse(text: &str) -> Option<LiveEntry> {
        serde_json::from_str::<LiveEntry>(text)
            .ok()
            .filter(|e| e.schema == LIVE_SCHEMA)
    }
}

/// `<base><appid>.json`.
pub fn summary_url(base: &str, appid: u32) -> String {
    format!("{base}{appid}.json")
}

/// Paces live requests to at most one per [`MIN_INTERVAL_MS`] (pure: the caller passes the clock
/// and sleeps for what [`Pacer::reserve`] answers).
#[derive(Debug, Clone, Default)]
pub struct Pacer {
    next_ms: Option<u64>,
}

impl Pacer {
    pub fn new() -> Pacer {
        Pacer::default()
    }

    /// Reserves the next slot at or after `now_ms` and returns how long to wait for it.
    pub fn reserve(&mut self, now_ms: u64) -> u64 {
        let at = self.next_ms.map_or(now_ms, |n| n.max(now_ms));
        self.next_ms = Some(at + MIN_INTERVAL_MS);
        at - now_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(appid: &str, t: i64, resp: &str) -> Report {
        serde_json::from_str(&format!(
            r#"{{"app":{{"steam":{{"appId":"{appid}"}},"title":"x"}},"timestamp":{t},"responses":{resp}}}"#
        ))
        .unwrap()
    }

    const PLAYS: &str = r#""verdict":"yes","installs":"yes","opens":"yes","startsPlay":"yes""#;

    fn src() -> Source {
        Source {
            component: "component/protondb-reports-2026-11".into(),
            url: "https://example.invalid/r.tar.gz".into(),
            sha256: "1b32ce9a5a2a6568549109b11625fa27bab840060b1623a68c3ee6ab593f4101".into(),
        }
    }

    #[test]
    fn a_report_tiers_by_its_faults() {
        let tier = |extra: &str| report("10", 1, &format!("{{{PLAYS}{extra}}}")).tier();
        assert_eq!(tier(r#","verdictOob":"yes""#), Some(Tier::Platinum));
        assert_eq!(tier(""), Some(Tier::Gold));
        assert_eq!(tier(r#","audioFaults":"no""#), Some(Tier::Gold));
        assert_eq!(
            tier(r#","verdictOob":"yes","inputFaults":"yes""#),
            Some(Tier::Silver)
        );
        assert_eq!(
            tier(r#","stabilityFaults":"yes","significantBugs":"yes""#),
            Some(Tier::Bronze)
        );
        assert_eq!(
            report("10", 1, r#"{"verdict":"no"}"#).tier(),
            Some(Tier::Borked)
        );
        assert_eq!(
            report("10", 1, r#"{"verdict":"yes","startsPlay":"no"}"#).tier(),
            Some(Tier::Borked)
        );
        assert_eq!(report("10", 1, r#"{"installs":"yes"}"#).tier(), None);
        // A value of an unexpected type counts as absent.
        assert_eq!(
            report("10", 1, &format!("{{{PLAYS},\"audioFaults\":7}}")).tier(),
            Some(Tier::Gold)
        );
    }

    #[test]
    fn appids_come_as_strings_or_numbers() {
        let r: Report = serde_json::from_str(r#"{"app":{"steam":{"appId":588430}}}"#).unwrap();
        assert_eq!(r.appid(), Some(588_430));
        assert_eq!(report(" 630 ", 1, "{}").appid(), Some(630));
        assert_eq!(report("0", 1, "{}").appid(), None);
        assert_eq!(report("abc", 1, "{}").appid(), None);
        let r: Report = serde_json::from_str(r#"{"app":{}}"#).unwrap();
        assert_eq!(r.appid(), None);
    }

    #[test]
    fn launch_tokens_drop_paths_wrappers_and_linux_variables() {
        assert_eq!(
            launch_tokens(
                "gamemoderun PULSE_LATENCY_MSEC=90 DXVK_FRAME_RATE=60 %command% -nolauncher \
                 -nosplash SSL_CERT_FILE=/etc/ssl/certs/ca.crt +com_skipIntroVideo 1 \
                 --launcher-skip -nolauncher"
            ),
            [
                "+com_skipIntroVideo",
                "--launcher-skip",
                "-nolauncher",
                "-nosplash",
                "DXVK_FRAME_RATE=60"
            ]
        );
        assert!(launch_tokens("/home/alice/run.sh %command%").is_empty());
        assert!(launch_tokens("~/x -").is_empty());
        assert_eq!(
            launch_tokens("PROTON_USE_WINED3D=1 %command%"),
            ["PROTON_USE_WINED3D=1"]
        );
    }

    #[test]
    fn the_builder_aggregates_per_app_deterministically() {
        let day = 86_400;
        let now = 1_793_589_447; // 2026-11-02
        let reports = vec![
            // App 10: three recent golds and an old borked outside the window.
            report(
                "10",
                now - 10 * day,
                &format!("{{{PLAYS},\"launchOptions\":\"-dx11 %command%\"}}"),
            ),
            report(
                "10",
                now - 20 * day,
                &format!("{{{PLAYS},\"launchOptions\":\"-dx11\"}}"),
            ),
            report(
                "10",
                now,
                &format!("{{{PLAYS},\"verdictOob\":\"no\",\"isImpactedByAntiCheat\":\"no\"}}"),
            ),
            report("10", now - 1000 * day, r#"{"verdict":"no"}"#),
            // App 7: one platinum and one borked, both old: all reports count.
            report(
                "7",
                now - 900 * day,
                &format!("{{{PLAYS},\"verdictOob\":\"yes\"}}"),
            ),
            report(
                "7",
                now - 901 * day,
                r#"{"verdict":"no","isImpactedByAntiCheat":"yes"}"#,
            ),
            // Skipped: no verdict, no appid.
            report("7", now, r#"{"installs":"no"}"#),
            report("", now, r#"{"verdict":"yes"}"#),
        ];
        let build = |rs: &[Report]| {
            let mut b = Builder::new();
            for r in rs {
                b.add(r);
            }
            b.finish("202611", src())
        };
        let s = build(&reports);
        assert_eq!(s.reports, 6);
        assert_eq!(s.skipped, 2);
        assert_eq!(s.newest_report, "2026-11-02");
        assert!(s.check().is_empty(), "{:?}", s.check());
        let a10 = s.get(10).unwrap();
        assert_eq!(
            (a10.tier, a10.reports, a10.used, a10.score),
            (Tier::Gold, 4, 3, 3000)
        );
        assert_eq!(a10.launch, ["-dx11"]);
        assert_eq!(a10.oob, Some(0));
        assert_eq!(a10.anticheat, Some(0));
        let a7 = s.get(7).unwrap();
        assert_eq!((a7.tier, a7.used, a7.score), (Tier::Silver, 2, 2000));
        assert_eq!(a7.anticheat, Some(1000));
        assert!(a7.launch.is_empty());
        assert_eq!(s.apps.iter().map(|a| a.appid).collect::<Vec<_>>(), [7, 10]);
        // Any order, the same bytes; and the text parses back to the same side-car.
        let mut rev = reports.clone();
        rev.reverse();
        let text = s.to_text();
        assert_eq!(build(&rev).to_text(), text);
        assert_eq!(Sidecar::parse(&text).unwrap(), s);
        assert!(text.contains("\n    {\"appid\":7,"), "{text}");
        assert_eq!(s.file_name(), "protondb-202611.json");
        assert_eq!(snapshot_of_file("protondb-202611.json"), Some("202611"));
        assert_eq!(snapshot_of_file("protondb-202613.json"), None);
    }

    #[test]
    fn the_dump_streams() {
        let dump = format!(
            "[{{\"app\":{{\"steam\":{{\"appId\":\"10\"}}}},\"timestamp\":5,\"responses\":{{{PLAYS},\"notes\":{{\"x\":[1,2]}}}},\"systemInfo\":{{}}}},\n {{\"app\":{{\"steam\":{{\"appId\":20}}}},\"timestamp\":\"6\",\"responses\":{{\"verdict\":\"no\",\"launchOptions\":null}}}}]"
        );
        let mut b = Builder::new();
        read_dump(dump.as_bytes(), &mut b).unwrap();
        let s = b.finish("202611", src());
        assert_eq!(s.reports, 2);
        assert_eq!(s.get(20).map(|a| a.tier), Some(Tier::Borked));
        assert_eq!(s.newest_report, "1970-01-01");
        let mut b = Builder::new();
        assert!(read_dump(&b"[{\"app\": 1}]"[..], &mut b).is_err());
        assert!(read_dump(&b"[] []"[..], &mut Builder::new()).is_err());
    }

    #[test]
    fn a_damaged_side_car_is_refused() {
        let mut b = Builder::new();
        b.add(&report("10", 1, &format!("{{{PLAYS}}}")));
        let good = b.finish("202611", src());
        let mut bad = good.clone();
        bad.apps[0].tier = Tier::Platinum;
        assert!(
            Sidecar::parse(&bad.to_text())
                .unwrap_err()
                .0
                .contains("does not follow")
        );
        let mut bad = good.clone();
        bad.reports = 9;
        assert!(Sidecar::parse(&bad.to_text()).is_err());
        let mut bad = good.clone();
        bad.licence = "CC0-1.0".into();
        assert!(Sidecar::parse(&bad.to_text()).is_err());
        assert!(
            Sidecar::parse(
                &good
                    .to_text()
                    .replace("\"schema\": 1", "\"schema\": 1, \"x\": 1")
            )
            .is_err()
        );
    }

    #[test]
    fn scores_round_to_the_nearest_tier() {
        assert_eq!(Tier::of_score(0), Tier::Borked);
        assert_eq!(Tier::of_score(499), Tier::Borked);
        assert_eq!(Tier::of_score(500), Tier::Bronze);
        assert_eq!(Tier::of_score(2499), Tier::Silver);
        assert_eq!(Tier::of_score(3500), Tier::Platinum);
        assert_eq!(Tier::of_score(4000), Tier::Platinum);
        for t in Tier::ALL {
            assert_eq!(Tier::of_score(t.points() * 1000), t);
            assert_eq!(Tier::parse(t.key()), Some(t));
        }
        assert_eq!(Tier::parse("pending"), None);
    }

    #[test]
    fn dates_are_utc_days() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(1_572_299_227), "2019-10-28");
        assert_eq!(date_of(1_793_589_447), "2026-11-02");
        assert_eq!(date_of(951_782_400), "2000-02-29");
        assert_eq!(date_of(-5), "1970-01-01");
    }

    #[test]
    fn the_live_summary_and_its_cache() {
        let s = Summary::parse(
            r#"{"bestReportedTier":"platinum","confidence":"strong","score":0.77,"tier":"gold","total":2777,"trendingTier":"platinum","new":1}"#,
        )
        .unwrap();
        assert_eq!(s.tier(), Some(Tier::Gold));
        assert_eq!(s.reports(), 2777);
        assert_eq!(
            Summary::parse(r#"{"tier":"pending","total":1}"#)
                .unwrap()
                .tier(),
            None
        );
        assert!(
            Summary::parse(r#"{"total":1}"#)
                .unwrap_err()
                .0
                .contains("API changed")
        );
        assert!(Summary::parse("<html>").is_err());
        let e = LiveEntry {
            schema: LIVE_SCHEMA,
            appid: 1_091_500,
            etag: Some("\"abc\"".into()),
            checked_at: 1000,
            summary: Some(s),
        };
        assert!(e.is_fresh(1000));
        assert!(e.is_fresh(1000 + LIVE_TTL_S - 1));
        assert!(!e.is_fresh(1000 + LIVE_TTL_S));
        assert!(!e.is_fresh(999), "a clock that went back re-checks");
        assert_eq!(LiveEntry::parse(&e.to_text()), Some(e));
        assert_eq!(LiveEntry::parse("{}"), None);
        assert_eq!(
            summary_url(SUMMARY_BASE, 588_430),
            "https://www.protondb.com/api/v1/reports/summaries/588430.json"
        );
    }

    #[test]
    fn the_pacer_allows_one_request_per_second() {
        let mut p = Pacer::new();
        assert_eq!(p.reserve(10_000), 0);
        assert_eq!(p.reserve(10_000), 1000);
        assert_eq!(p.reserve(10_500), 1500);
        assert_eq!(p.reserve(20_000), 0);
        assert_eq!(p.reserve(20_999), 1);
    }
}
