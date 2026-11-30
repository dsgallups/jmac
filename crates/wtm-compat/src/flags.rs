//! Known-issue flags as the UI shows them (ARCHITECTURE §14 "Known-issue flags", research 05 §3):
//! one list per game from every source, each flag with its severity, label and explanation.
//!
//! - **Sources.** The recipe's `[known_issues] flags`; the scan (`ApiProfile.launcher` →
//!   `needs-launcher:<id>`, `ApiProfile.anticheat` → `anticheat-eac` / `anticheat-battleye`,
//!   `ApiProfile.redists` `unknown:<name>` → `needs-redist:<name>`); and the anti-cheat side-car's
//!   flags (`anticheat::AppEntry::flags`). The first source to name a flag is the one recorded.
//! - **Severity.** `anticheat-kernel` and `needs-launcher:<id>` block (kernel anti-cheat is out of
//!   scope, DECISIONS; third-party launchers are "not supported yet", §14); the flags that lose a
//!   feature warn; the rest inform. The list is ordered by severity, then by flag.
//! - **Launchers** take their badge and explanation from `catalog/launchers.toml`.
//!
//! Flags never change a launch here: the planner reads the ones that do (`needs-avx`,
//! `cutscenes-mf-missing`) from `EffectiveConfig.known_issues`.

use crate::vocab;
use wtm_model::ApiProfile;
use wtm_model::catalog::LauncherEntry;

/// How much a flag matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The game cannot be played here (the Play button explains instead).
    Blocks,
    /// Something does not work, or works worse.
    Warns,
    /// Worth knowing.
    Info,
}

impl Severity {
    pub fn key(self) -> &'static str {
        match self {
            Severity::Blocks => "blocks",
            Severity::Warns => "warns",
            Severity::Info => "info",
        }
    }
}

/// Where a flag came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Recipe,
    Scan,
    /// AreWeAntiCheatYet's side-car.
    AnticheatData,
}

impl Source {
    pub fn key(self) -> &'static str {
        match self {
            Source::Recipe => "recipe",
            Source::Scan => "scan",
            Source::AnticheatData => "anticheat-data",
        }
    }
}

/// One flag, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagView {
    pub flag: String,
    pub severity: Severity,
    /// The badge (`Kernel anti-cheat`, `Needs EA app`).
    pub label: String,
    pub explanation: String,
    pub source: Source,
}

/// The view of one flag; `None` for a flag outside the vocabulary.
pub fn describe(flag: &str, launchers: &[LauncherEntry], source: Source) -> Option<FlagView> {
    let view = |severity, label: &str, explanation: &str| FlagView {
        flag: flag.to_owned(),
        severity,
        label: label.to_owned(),
        explanation: explanation.to_owned(),
        source,
    };
    if let Some(id) = flag.strip_prefix(vocab::NEEDS_LAUNCHER) {
        if !vocab::is_kebab(id) {
            return None;
        }
        return Some(match launchers.iter().find(|l| l.id == id) {
            Some(l) => view(Severity::Blocks, &l.badge, &l.explanation),
            None => view(
                Severity::Blocks,
                &format!("Needs {id}"),
                "This game needs a third-party launcher, which jmac does not support yet.",
            ),
        });
    }
    if let Some(name) = flag.strip_prefix("needs-redist:") {
        // `needs-redist:<name>` (WP-3.5's spelling): lowercase words, digits, `-` and `.`.
        let ok = !name.is_empty()
            && !name.starts_with(['-', '.'])
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
        if !ok {
            return None;
        }
        return Some(view(
            Severity::Warns,
            &format!("Needs: {name}"),
            "The game expects a redistributable its download does not include and jmac \
             cannot install yet.",
        ));
    }
    use Severity::{Blocks, Info, Warns};
    let (s, label, text) = match flag {
        "anticheat-kernel" => (
            Blocks,
            "Kernel anti-cheat",
            "This game's anti-cheat refuses to run under Wine. jmac does not support kernel \
             anti-cheat.",
        ),
        "anticheat-eac" => (
            Warns,
            "Easy Anti-Cheat",
            "Online modes may refuse to start: Easy Anti-Cheat's Proton support is for Linux and \
             does not reach macOS.",
        ),
        "anticheat-battleye" => (
            Warns,
            "BattlEye",
            "Online modes may refuse to start: BattlEye's Proton support is for Linux and does \
             not reach macOS.",
        ),
        "needs-launcher-skip" => (
            Info,
            "Launcher skipped",
            "jmac starts the game directly instead of its launcher.",
        ),
        "launcher-broken" => (
            Warns,
            "Launcher broken",
            "The game's own launcher does not work; settings it holds may be out of reach.",
        ),
        "cutscenes-mf-missing" => (
            Warns,
            "Cutscenes",
            "Cutscenes need Media Foundation; jmac routes the game to a runtime that has it \
             where it can, else they may stay black.",
        ),
        "online-mp-broken" => (
            Warns,
            "Online play broken",
            "Online multiplayer does not work.",
        ),
        "controller-unrecognized" => (Warns, "Controller", "The game may not see your controller."),
        "mouse-capture" => (
            Warns,
            "Mouse capture",
            "The pointer may escape the window or not lock to it.",
        ),
        "alt-tab-crash" => (
            Warns,
            "Switching apps",
            "Switching away (Cmd-Tab) may crash the game.",
        ),
        "shader-stutter" => (
            Info,
            "Shader stutter",
            "Expect hitches while shaders compile; they fade as the cache fills.",
        ),
        "geometry-shader-missing" => (
            Warns,
            "Geometry shaders",
            "Effects that use geometry shaders may be missing on this backend.",
        ),
        "tessellation-missing" => (
            Warns,
            "Tessellation",
            "Tessellated detail may be missing on this backend.",
        ),
        "needs-avx" => (
            Info,
            "AVX",
            "The game needs AVX; jmac asks Rosetta to advertise it.",
        ),
        "32bit-only" => (Info, "32-bit", "A 32-bit game: it runs through WoW64."),
        "drm-denuvo" => (
            Warns,
            "Denuvo",
            "Denuvo may count each prefix or Wine update as a new machine and limit activations.",
        ),
        _ => return None,
    };
    Some(view(s, label, text))
}

/// The flags of one game from every source, deduplicated and ordered (see the module doc).
pub fn collect(
    recipe: &[String],
    scan: Option<&ApiProfile>,
    anticheat_data: &[&str],
    launchers: &[LauncherEntry],
) -> Vec<FlagView> {
    let mut named: Vec<(String, Source)> =
        recipe.iter().map(|f| (f.clone(), Source::Recipe)).collect();
    if let Some(s) = scan {
        if let Some(l) = &s.launcher {
            named.push((format!("{}{l}", vocab::NEEDS_LAUNCHER), Source::Scan));
        }
        for a in &s.anticheat {
            match a.as_str() {
                "eac" | "easy-anti-cheat" => named.push(("anticheat-eac".into(), Source::Scan)),
                "battleye" => named.push(("anticheat-battleye".into(), Source::Scan)),
                _ => {}
            }
        }
        for r in &s.redists {
            if let Some(name) = r.strip_prefix("unknown:") {
                let kebab: String = name
                    .to_ascii_lowercase()
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '.' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect();
                named.push((
                    format!("needs-redist:{}", kebab.trim_matches('-')),
                    Source::Scan,
                ));
            }
        }
    }
    named.extend(
        anticheat_data
            .iter()
            .map(|f| ((*f).to_owned(), Source::AnticheatData)),
    );
    let mut out: Vec<FlagView> = Vec::new();
    for (f, src) in named {
        if out.iter().any(|v| v.flag == f) {
            continue;
        }
        if let Some(v) = describe(&f, launchers, src) {
            out.push(v);
        }
    }
    out.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.flag.cmp(&b.flag))
    });
    out
}

/// The first blocking flag's explanation: why the Play button is replaced.
pub fn blocker(flags: &[FlagView]) -> Option<&FlagView> {
    flags.iter().find(|f| f.severity == Severity::Blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ea() -> Vec<LauncherEntry> {
        vec![LauncherEntry {
            id: "ea-app".into(),
            name: "EA app".into(),
            files: vec![],
            pics_keys: vec![],
            badge: "Needs EA app".into(),
            explanation: "This game needs the EA app, which jmac does not support yet.".into(),
            file_names: vec![],
            not_if_pics_args: vec![],
            installers: vec![],
        }]
    }

    #[test]
    fn every_vocabulary_flag_has_a_view() {
        for f in vocab::ISSUE_FLAGS {
            let v = describe(f, &[], Source::Recipe).unwrap_or_else(|| panic!("{f}"));
            assert!(!v.label.is_empty() && !v.explanation.is_empty(), "{f}");
        }
        assert_eq!(
            describe("anticheat-kernel", &[], Source::Recipe)
                .unwrap()
                .severity,
            Severity::Blocks
        );
        assert!(describe("works-great", &[], Source::Recipe).is_none());
        assert!(describe("needs-launcher:EA", &[], Source::Recipe).is_none());
    }

    #[test]
    fn launchers_take_their_text_from_the_catalog() {
        let v = describe("needs-launcher:ea-app", &ea(), Source::Recipe).unwrap();
        assert_eq!(
            (v.severity, v.label.as_str()),
            (Severity::Blocks, "Needs EA app")
        );
        let unknown = describe("needs-launcher:origin", &ea(), Source::Recipe).unwrap();
        assert_eq!(unknown.label, "Needs origin");
    }

    #[test]
    fn sources_merge_without_duplicates_blockers_first() {
        let scan = ApiProfile {
            launcher: Some("ea-app".into()),
            anticheat: vec!["eac".into()],
            redists: vec!["vcrun2022-x64".into(), "unknown:OpenAL 2.0.7".into()],
            ..ApiProfile::default()
        };
        let flags = collect(
            &["shader-stutter".into(), "anticheat-eac".into()],
            Some(&scan),
            &["anticheat-kernel", "anticheat-eac"],
            &ea(),
        );
        let got: Vec<(&str, Severity, Source)> = flags
            .iter()
            .map(|f| (f.flag.as_str(), f.severity, f.source))
            .collect();
        assert_eq!(
            got,
            [
                ("anticheat-kernel", Severity::Blocks, Source::AnticheatData),
                ("needs-launcher:ea-app", Severity::Blocks, Source::Scan),
                ("anticheat-eac", Severity::Warns, Source::Recipe),
                ("needs-redist:openal-2.0.7", Severity::Warns, Source::Scan),
                ("shader-stutter", Severity::Info, Source::Recipe),
            ]
        );
        assert_eq!(
            blocker(&flags).map(|f| f.flag.as_str()),
            Some("anticheat-kernel")
        );
        assert!(blocker(&collect(&["32bit-only".into()], None, &[], &[])).is_none());
    }
}
