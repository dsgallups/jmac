//! Anti-cheat data (ARCHITECTURE §14 "Anti-cheat data", R23): the side-car
//! `compat/anticheat-<yyyymm>.json` that `cargo xtask protondb` builds from AreWeAntiCheatYet's
//! `games.json`. Its licence was checked first (`docs/design/licences.md`): the repository is
//! MIT-licensed, `games.json` included, so the derived file may be redistributed with the MIT
//! notice, which the side-car carries.
//!
//! Each Steam title gets one of three labels: "kernel anti-cheat: not supported" (the anti-cheat
//! refuses Wine/Proton: AWACY `Broken` or `Denied`), "anti-cheat with Wine/Proton support"
//! (`Supported` or `Running`), or "unknown" (`Planned`, anything else, or not listed). Like the
//! ProtonDB side-car it is a hint: it never changes a launch's configuration; the recipe flags
//! (`anticheat-kernel`, …) stay the switch that blocks.
//!
//! Self-contained (std, serde, serde_json): `xtask/src/protondb.rs` compiles this file through
//! `#[path]`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const SIDECAR_SCHEMA: u32 = 1;
pub const SIDECAR_KIND: &str = "anticheat";
pub const LICENCE: &str = "MIT";
/// AreWeAntiCheatYet's licence notice (MIT requires it in every copy of a substantial portion).
pub const NOTICE: &str = "Data from Are We Anti-Cheat Yet? (https://areweanticheatyet.com, \
https://github.com/AreWeAntiCheatYet/AreWeAntiCheatYet). MIT License. Copyright (c) 2021 \
Starz0r, Curve. Permission is hereby granted, free of charge, to any person obtaining a copy of \
this software and associated documentation files (the \"Software\"), to deal in the Software \
without restriction, including without limitation the rights to use, copy, modify, merge, \
publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to \
whom the Software is furnished to do so, subject to the following conditions: The above \
copyright notice and this permission notice shall be included in all copies or substantial \
portions of the Software. THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, \
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR \
A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE \
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR \
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS \
IN THE SOFTWARE.";

/// AWACY's status of a game on Linux (`games.json` `status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Supported,
    Running,
    Planned,
    Broken,
    Denied,
}

impl Status {
    pub fn parse(s: &str) -> Option<Status> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "supported" => Status::Supported,
            "running" => Status::Running,
            "planned" => Status::Planned,
            "broken" => Status::Broken,
            "denied" => Status::Denied,
            _ => return None,
        })
    }

    /// How restrictive it is: two entries for one appid keep the more restrictive status.
    fn severity(self) -> u8 {
        match self {
            Status::Supported => 0,
            Status::Running => 1,
            Status::Planned => 2,
            Status::Broken => 3,
            Status::Denied => 4,
        }
    }

    pub fn support(self) -> Support {
        match self {
            Status::Supported | Status::Running => Support::WineProton,
            Status::Broken | Status::Denied => Support::NotSupported,
            Status::Planned => Support::Unknown,
        }
    }
}

/// The three labels of §14.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Support {
    /// "kernel anti-cheat: not supported".
    NotSupported,
    /// "anti-cheat with Wine/Proton support".
    WineProton,
    /// "unknown".
    Unknown,
}

impl Support {
    pub fn key(self) -> &'static str {
        match self {
            Support::NotSupported => "not-supported",
            Support::WineProton => "wine-proton",
            Support::Unknown => "unknown",
        }
    }

    /// The UI's label.
    pub fn label(self) -> &'static str {
        match self {
            Support::NotSupported => "kernel anti-cheat: not supported",
            Support::WineProton => "anti-cheat with Wine/Proton support",
            Support::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Support {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// An anti-cheat's id: its name lowercased in kebab case (`Easy Anti-Cheat` → `easy-anti-cheat`).
pub fn anticheat_id(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            dash = true;
        }
    }
    out
}

/// The research 05 issue flags an entry implies: `anticheat-kernel` when the anti-cheat refuses
/// Wine/Proton, `anticheat-eac` / `anticheat-battleye` for those two.
pub fn flags(support: Support, anticheats: &[String]) -> Vec<&'static str> {
    let mut f = Vec::new();
    if support == Support::NotSupported {
        f.push("anticheat-kernel");
    }
    if anticheats.iter().any(|a| a == "easy-anti-cheat") {
        f.push("anticheat-eac");
    }
    if anticheats.iter().any(|a| a == "battleye") {
        f.push("anticheat-battleye");
    }
    f
}

/// One `games.json` entry, as much as the side-car reads.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub anticheats: Vec<String>,
    #[serde(default)]
    pub store_ids: StoreIds,
    #[serde(default)]
    pub native: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct StoreIds {
    #[serde(default)]
    pub steam: Option<serde_json::Value>,
}

impl Game {
    pub fn steam_appid(&self) -> Option<u32> {
        let n = match self.store_ids.steam.as_ref()? {
            serde_json::Value::String(s) => s.trim().parse::<u32>().ok()?,
            serde_json::Value::Number(n) => u32::try_from(n.as_u64()?).ok()?,
            _ => return None,
        };
        (n > 0).then_some(n)
    }
}

/// `compat/anticheat-<yyyymm>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub schema: u32,
    pub kind: String,
    /// `yyyymm` of the pinned `games.json` commit.
    pub snapshot: String,
    pub licence: String,
    pub notice: String,
    pub source: Source,
    /// Entries read, and those without a Steam appid or a known status.
    pub entries: u32,
    pub skipped: u32,
    /// Sorted by appid, one per app.
    pub apps: Vec<AppEntry>,
}

/// Where the data comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub component: String,
    pub url: String,
    pub sha256: String,
}

/// One Steam title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppEntry {
    pub appid: u32,
    pub status: Status,
    pub support: Support,
    /// Anti-cheat ids (`easy-anti-cheat`, `battleye`), sorted.
    pub anticheats: Vec<String>,
}

impl AppEntry {
    pub fn flags(&self) -> Vec<&'static str> {
        flags(self.support, &self.anticheats)
    }
}

/// Why a side-car or an input is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Builds the side-car from `games.json`'s text. Two entries for one appid keep the more
/// restrictive status and every anti-cheat either names.
pub fn build(games_json: &str, snapshot: &str, source: Source) -> Result<Sidecar, Error> {
    let games: Vec<Game> = serde_json::from_str(games_json)
        .map_err(|e| Error(format!("games.json is not a list of games: {e}")))?;
    let mut by_app: BTreeMap<u32, (Status, BTreeSet<String>)> = BTreeMap::new();
    let mut skipped = 0u32;
    for g in &games {
        let (Some(appid), Some(status)) = (g.steam_appid(), Status::parse(&g.status)) else {
            skipped += 1;
            continue;
        };
        let ids: BTreeSet<String> = g
            .anticheats
            .iter()
            .map(|a| anticheat_id(a))
            .filter(|a| !a.is_empty())
            .collect();
        by_app
            .entry(appid)
            .and_modify(|(s, a)| {
                if status.severity() > s.severity() {
                    *s = status;
                }
                a.extend(ids.iter().cloned());
            })
            .or_insert((status, ids));
    }
    let apps = by_app
        .into_iter()
        .map(|(appid, (status, anticheats))| AppEntry {
            appid,
            status,
            support: status.support(),
            anticheats: anticheats.into_iter().collect(),
        })
        .collect();
    let s = Sidecar {
        schema: SIDECAR_SCHEMA,
        kind: SIDECAR_KIND.to_owned(),
        snapshot: snapshot.to_owned(),
        licence: LICENCE.to_owned(),
        notice: NOTICE.to_owned(),
        source,
        entries: u32::try_from(games.len()).unwrap_or(u32::MAX),
        skipped,
        apps,
    };
    let p = s.check();
    if p.is_empty() {
        Ok(s)
    } else {
        Err(Error(p.join("; ")))
    }
}

impl Sidecar {
    /// One app per line.
    pub fn to_text(&self) -> String {
        let mut head = self.clone();
        head.apps.clear();
        let head = serde_json::to_string_pretty(&head).unwrap_or_default();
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

    pub fn parse(text: &str) -> Result<Sidecar, Error> {
        let s: Sidecar = serde_json::from_str(text)
            .map_err(|e| Error(format!("not an anti-cheat side-car: {e}")))?;
        let p = s.check();
        if p.is_empty() {
            Ok(s)
        } else {
            Err(Error(p.join("; ")))
        }
    }

    pub fn check(&self) -> Vec<String> {
        let mut p = Vec::new();
        if self.schema != SIDECAR_SCHEMA || self.kind != SIDECAR_KIND {
            p.push(format!("schema {} kind `{}`", self.schema, self.kind));
        }
        if self.licence != LICENCE || self.notice != NOTICE {
            p.push("the side-car carries AreWeAntiCheatYet's MIT notice".into());
        }
        if self.snapshot.len() != 6 || !self.snapshot.bytes().all(|b| b.is_ascii_digit()) {
            p.push(format!("snapshot `{}` is not yyyymm", self.snapshot));
        }
        let mut last = 0;
        for a in &self.apps {
            if a.appid <= last {
                p.push(format!("apps are not sorted by appid at {}", a.appid));
                break;
            }
            last = a.appid;
            if a.support != a.status.support() {
                p.push(format!("{}: support does not follow status", a.appid));
            }
        }
        p
    }

    pub fn get(&self, appid: u32) -> Option<&AppEntry> {
        self.apps
            .binary_search_by_key(&appid, |a| a.appid)
            .ok()
            .and_then(|i| self.apps.get(i))
    }

    pub fn file_name(&self) -> String {
        file_name(&self.snapshot)
    }
}

/// `anticheat-<yyyymm>.json`.
pub fn file_name(snapshot: &str) -> String {
    format!("anticheat-{snapshot}.json")
}

/// The snapshot of a side-car file name.
pub fn snapshot_of_file(name: &str) -> Option<&str> {
    name.strip_prefix("anticheat-")?
        .strip_suffix(".json")
        .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src() -> Source {
        Source {
            component: "component/areweanticheatyet-20261024".into(),
            url: "https://example.invalid/games.json".into(),
            sha256: "0efecbb16b75f1c447039292d13099d07616b2e14ac3c9a3a987cffd2dbdf70f".into(),
        }
    }

    const GAMES: &str = r#"[
      {"name":"Halo MCC","status":"Supported","anticheats":["Easy Anti-Cheat"],"storeIds":{"steam":"976730"},"native":false,"notes":[["x","y"]]},
      {"name":"Valorant","status":"Denied","anticheats":["Vanguard"],"storeIds":{},"native":false},
      {"name":"Siege","status":"Running","anticheats":["BattlEye"],"storeIds":{"steam":"359550","epic":"x"}},
      {"name":"Siege (dup)","status":"Broken","anticheats":["Easy Anti-Cheat"],"storeIds":{"steam":"359550"}},
      {"name":"Planned one","status":"Planned","anticheats":[],"storeIds":{"steam":12}},
      {"name":"Odd","status":"Sideways","anticheats":[],"storeIds":{"steam":"5"}}
    ]"#;

    #[test]
    fn games_map_to_the_three_labels() {
        let s = build(GAMES, "202610", src()).unwrap();
        assert_eq!(s.entries, 6);
        assert_eq!(s.skipped, 2, "no Steam id; unknown status");
        assert_eq!(
            s.apps.iter().map(|a| a.appid).collect::<Vec<_>>(),
            [12, 359_550, 976_730]
        );
        let halo = s.get(976_730).unwrap();
        assert_eq!(halo.support, Support::WineProton);
        assert_eq!(halo.anticheats, ["easy-anti-cheat"]);
        assert_eq!(halo.flags(), ["anticheat-eac"]);
        // Two entries: the more restrictive status and both anti-cheats.
        let siege = s.get(359_550).unwrap();
        assert_eq!(siege.status, Status::Broken);
        assert_eq!(siege.support.label(), "kernel anti-cheat: not supported");
        assert_eq!(siege.anticheats, ["battleye", "easy-anti-cheat"]);
        assert_eq!(
            siege.flags(),
            ["anticheat-kernel", "anticheat-eac", "anticheat-battleye"]
        );
        assert_eq!(s.get(12).unwrap().support, Support::Unknown);
        assert!(s.get(5).is_none());
        let text = s.to_text();
        assert_eq!(Sidecar::parse(&text).unwrap(), s);
        assert!(text.contains("Copyright (c) 2021"));
        assert_eq!(s.file_name(), "anticheat-202610.json");
        assert_eq!(snapshot_of_file("anticheat-202610.json"), Some("202610"));
    }

    #[test]
    fn a_side_car_keeps_the_notice() {
        let mut s = build(GAMES, "202610", src()).unwrap();
        s.notice = "MIT".into();
        assert!(Sidecar::parse(&s.to_text()).is_err());
        assert!(build("{}", "202610", src()).is_err());
    }

    #[test]
    fn ids_are_kebab() {
        assert_eq!(anticheat_id("Easy Anti-Cheat"), "easy-anti-cheat");
        assert_eq!(anticheat_id("BattlEye"), "battleye");
        assert_eq!(
            anticheat_id("4game Guard / Frost Security"),
            "4game-guard-frost-security"
        );
        assert_eq!(
            anticheat_id("GuardingPearSoftware's Anti Cheat Pro"),
            "guardingpearsoftware-s-anti-cheat-pro"
        );
        assert_eq!(anticheat_id(" -- "), "");
    }
}
