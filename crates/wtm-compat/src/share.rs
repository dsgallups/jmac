//! "Share this result" (ARCHITECTURE §14 "Learned results"): a recipe snippet with a `[[tested]]`
//! row for a run the user rates, which the UI copies to the clipboard. Nothing is sent anywhere
//! (no telemetry): the user pastes it into an issue or a pull request.
//!
//! For a run that applied a recipe the snippet is the row to append to that file. For a run that
//! applied none, on a game whose only recipe is an imported draft (U4), it is a whole file that
//! replaces the draft: a draft changes nothing, so the run tested none of its settings, and the
//! file records the game without them (the run's rating and row, the draft's settings kept as
//! comments for a run that tests them). For a run on a game without any recipe, a whole new
//! recipe file with the row. Every result lints clean against the catalog (tests).

use crate::recipe::Recipe;
use crate::vocab;
use std::fmt::Write as _;
use wtm_model::{MacVersion, Rating, TestRecord};

/// What is being shared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareInput<'a> {
    pub title: &'a str,
    pub steam_appid: Option<u32>,
    /// The entry exe's file name, for a game without a store id (`vkQuake.exe`).
    pub exe: Option<&'a str>,
    /// The recipe the run applied (its plan's `provenance.recipe_rev`).
    pub recipe: Option<&'a Recipe>,
    /// The `rev` of `recipe` the run applied, when it is not the file's `rev` any more.
    pub ran_rev: Option<u32>,
    /// The draft the game matches (U4) and its file's text, when the run applied no recipe. The
    /// run applied none of the draft's settings (a draft changes nothing).
    pub draft: Option<(&'a Recipe, &'a str)>,
    /// The run: lane build, renderer, macOS, hardware, the user's verdict and the frame stats.
    pub row: TestRecord,
}

/// The snippet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    /// The recipe file it belongs in (`recipes/steam/588430.toml`).
    pub file: String,
    /// A whole new recipe file, or a row to append to an existing one.
    pub new_file: bool,
    pub text: String,
}

/// Why a run cannot be shared.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot share this result: {0}")]
pub struct ShareError(pub String);

/// Builds the snippet.
pub fn snippet(input: &ShareInput<'_>) -> Result<Snippet, ShareError> {
    let r = &input.row;
    let bad = |m: &str| Err(ShareError(m.to_owned()));
    if r.rating == Rating::Untested {
        return bad("pick a rating (platinum, gold, silver, bronze or borked)");
    }
    if !is_date(&r.date) {
        return bad("the date is not YYYY-MM-DD");
    }
    if r.macos.parse::<MacVersion>().is_err() {
        return bad("the macOS version does not parse");
    }
    for (what, v) in [
        ("wintomac", &r.wintomac),
        ("wine", &r.wine),
        ("backend", &r.backend),
        ("hw", &r.hw),
    ] {
        if v.trim().is_empty() || v.contains(['\n', '"', '\\']) {
            return Err(ShareError(format!(
                "the {what} field is empty or not plain text"
            )));
        }
    }
    let mut row = String::new();
    let _ = writeln!(row, "[[tested]]");
    let _ = writeln!(row, "date = {}", r.date);
    let _ = writeln!(row, "wintomac = {}", q(&r.wintomac));
    let _ = writeln!(row, "wine = {}", q(&r.wine));
    let _ = writeln!(row, "backend = {}", q(&r.backend));
    let _ = writeln!(row, "macos = {}", q(&r.macos));
    let _ = writeln!(row, "hw = {}", q(&r.hw));
    let _ = writeln!(row, "rating = {}", q(r.rating.key()));
    if let Some(f) = r.fps_median {
        let _ = writeln!(row, "fps_median = {f}");
    }
    if let Some(f) = r.fps_p1_low {
        let _ = writeln!(row, "fps_p1_low = {f}");
    }
    if let Some(rec) = input.recipe {
        let mut text = format!(
            "# Share this result: append to {} (recipe `{}` rev {}).\n",
            rec.file, rec.id, rec.rev
        );
        if let Some(ran) = input.ran_rev.filter(|r| *r != rec.rev) {
            let _ = writeln!(
                text,
                "# The run applied rev {ran}; the file is at rev {} now.",
                rec.rev
            );
        }
        if rec.rating == Rating::Untested {
            let _ = writeln!(
                text,
                "# Its first run: also set `rating = \"{}\"` at the top.",
                r.rating.key()
            );
        }
        text.push('\n');
        text.push_str(&row);
        return Ok(Snippet {
            file: rec.file.clone(),
            new_file: false,
            text,
        });
    }
    if let Some((d, text)) = input.draft {
        return Ok(Snippet {
            file: d.file.clone(),
            new_file: true,
            text: supersede(text, &d.file, r.rating, &row),
        });
    }
    let title = input.title.trim();
    if title.is_empty() || title.contains(['\n', '\r']) {
        return bad("the game has no title");
    }
    let (file, matcher, slug) = match (input.steam_appid, input.exe) {
        (Some(appid), _) if appid > 0 => (
            format!("recipes/steam/{appid}.toml"),
            format!("steam_appids = [{appid}]"),
            slug(title),
        ),
        (_, Some(exe)) => {
            let name = exe.rsplit(['/', '\\']).next().unwrap_or(exe);
            if !name.to_ascii_lowercase().ends_with(".exe") || name.contains(['"', '\n']) {
                return bad("the entry exe is not an .exe name");
            }
            let s = slug(title);
            (
                format!("recipes/other/{s}.toml"),
                format!("exe = [{}]", q(name)),
                s,
            )
        }
        _ => return bad("a game needs a Steam appid or an entry exe to be matched"),
    };
    if !vocab::is_kebab(&slug) {
        return bad("the title gives no usable recipe id");
    }
    let mut text = String::new();
    let _ = writeln!(
        text,
        "# Share this result: a new recipe, {file} (CC0-1.0). Made by jmac from one run."
    );
    let _ = writeln!(text, "schema = 1");
    let _ = writeln!(text, "id = {}", q(&slug));
    let _ = writeln!(text, "title = {}", q(title));
    let _ = writeln!(text, "license = \"CC0-1.0\"");
    let _ = writeln!(text, "rev = 1");
    let _ = writeln!(text, "rating = {}", q(r.rating.key()));
    let _ = writeln!(text, "\n[match]\n{matcher}\n");
    text.push_str(&row);
    if let Some(appid) = input.steam_appid {
        let _ = writeln!(
            text,
            "\n[sources]\nprotondb = \"https://www.protondb.com/app/{appid}\""
        );
    }
    Ok(Snippet {
        file,
        new_file: true,
        text,
    })
}

/// The importer's header lines that call the file a draft (`protonfixes::Draft::to_toml`).
const DRAFT_HEADER: &str = "# and Proton fixes never ran on macOS, so this is a draft: it changes nothing until a\n\
# run tests it. To promote it, add that run's [[tested]] row and delete `draft = true`\n\
# (recipes/README.md). A re-import replaces this file only while it is a draft.\n";

/// The tables of a draft that stay live in the file that replaces it: who the game is and where
/// the settings came from. Every other table is a setting the run did not apply.
const KEPT_TABLES: [&str; 2] = ["match", "sources"];

/// The file that replaces a draft after a run that applied none of its settings (U4: a draft
/// changes nothing, and nothing the product runs applies one): the draft's identity, `[match]`
/// and `[sources]` (the BSD-2 notice stays: the comments below derive from protonfixes), the
/// run's rating and row, and every setting table commented out, kept for a run that tests it
/// (`recipes/README.md` "Drafts"). It is not a draft, so a re-import never replaces it, and it
/// applies nothing the run did not test.
fn supersede(text: &str, file: &str, rating: Rating, row: &str) -> String {
    let mut out = format!(
        "# Share this result: replaces {file}, an imported draft. The run in the [[tested]] row\n\
         # below applied none of the draft's settings (a draft changes nothing), so this file\n\
         # records the game without them and keeps them as comments for a run that tests them.\n"
    );
    let body = text.replace(
        DRAFT_HEADER,
        "# and Proton fixes never ran on macOS: the settings below stay comments until a run tests\n\
         # them (recipes/README.md \"Drafts\"). A re-import never replaces this file.\n",
    );
    let mut live = true;
    let mut noted = false;
    for line in body.lines() {
        let t = line.trim();
        if let Some(name) = table_name(t) {
            live = KEPT_TABLES.contains(&name);
            if !live && !noted {
                noted = true;
                let _ = writeln!(
                    out,
                    "# Untested on macOS (umu-protonfixes; never applied), kept for a run that tests it:"
                );
            }
        }
        if !live {
            if t.is_empty() {
                out.push('\n');
            } else {
                let _ = writeln!(out, "# {line}");
            }
            continue;
        }
        match t {
            "draft = true" => {}
            l if l.starts_with("rating = ") && !l.contains('#') => {
                let _ = writeln!(out, "rating = {}", q(rating.key()));
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(row);
    out
}

/// The name of the table a TOML header line opens (`[match]`, `[[registry]]`), else `None`.
fn table_name(line: &str) -> Option<&str> {
    let inner = line
        .strip_prefix("[[")
        .and_then(|l| l.strip_suffix("]]"))
        .or_else(|| line.strip_prefix('[').and_then(|l| l.strip_suffix(']')))?;
    let name = inner.trim();
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
    .then_some(name)
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && s.get(5..7)
            .and_then(|m| m.parse::<u8>().ok())
            .is_some_and(|m| (1..=12).contains(&m))
        && s.get(8..)
            .and_then(|d| d.parse::<u8>().ok())
            .is_some_and(|d| (1..=31).contains(&d))
}

fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A kebab id from a title (`Red Eclipse 2` → `red-eclipse-2`).
fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else if c != '\'' && c != '’' {
            dash = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lint::{Scope, lint};
    use crate::recipe::{Parsed, SourceFile, parse_file};

    fn run(rating: Rating) -> TestRecord {
        TestRecord {
            date: "2026-11-10".into(),
            wintomac: "0.1.0".into(),
            wine: "sikarugir-11.0_1".into(),
            backend: "dxmt-0.80".into(),
            macos: "26.6".into(),
            hw: "M4 Max".into(),
            rating,
            fps_median: Some(118),
            fps_p1_low: Some(92),
        }
    }

    fn recipe_of(rel: &str, text: &str) -> crate::Recipe {
        let mut p = Vec::new();
        match parse_file(&SourceFile::bundled(rel, text), &mut p) {
            Some(Parsed::Recipe(r)) => {
                assert!(p.iter().all(|x| !x.is_error()), "{p:?}");
                *r
            }
            other => panic!("{other:?} {p:?}"),
        }
    }

    #[test]
    fn a_new_recipe_for_a_steam_game_lints_clean() {
        let s = snippet(&ShareInput {
            title: "Red Eclipse 2",
            steam_appid: Some(967_460),
            exe: None,
            recipe: None,
            ran_rev: None,
            draft: None,
            row: run(Rating::Gold),
        })
        .unwrap();
        assert!(s.new_file);
        assert_eq!(s.file, "recipes/steam/967460.toml");
        let rel = s.file.strip_prefix("recipes/").unwrap();
        let report = lint(&[SourceFile::bundled(rel, &s.text)], None, Scope::Part);
        assert!(
            report.problems.is_empty(),
            "{:?}\n{}",
            report.problems,
            s.text
        );
        let r = recipe_of(rel, &s.text);
        assert_eq!(r.id, "red-eclipse-2");
        assert_eq!(r.rating, Rating::Gold);
        assert_eq!(r.tested, [run(Rating::Gold)]);
    }

    #[test]
    fn a_local_game_is_matched_by_its_exe() {
        let s = snippet(&ShareInput {
            title: "Xonotic",
            steam_appid: None,
            exe: Some("C:/games/xonotic/xonotic-x86_64.exe"),
            recipe: None,
            ran_rev: None,
            draft: None,
            row: run(Rating::Silver),
        })
        .unwrap();
        assert_eq!(s.file, "recipes/other/xonotic.toml");
        let report = lint(
            &[SourceFile::bundled("other/xonotic.toml", &s.text)],
            None,
            Scope::Part,
        );
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        assert!(s.text.contains("exe = [\"xonotic-x86_64.exe\"]"));
    }

    #[test]
    fn an_existing_recipe_gets_a_row_to_append() {
        let base = "schema = 1\nid = \"fallout-shelter\"\ntitle = \"Fallout Shelter\"\n\
                    license = \"CC0-1.0\"\nrev = 2\nrating = \"untested\"\n\n[match]\n\
                    steam_appids = [588430]\n\n[sources]\nprotondb = \"https://www.protondb.com/app/588430\"\n";
        let rec = recipe_of("steam/588430.toml", base);
        let s = snippet(&ShareInput {
            title: "Fallout Shelter",
            steam_appid: Some(588_430),
            exe: None,
            recipe: Some(&rec),
            ran_rev: None,
            draft: None,
            row: run(Rating::Platinum),
        })
        .unwrap();
        assert!(!s.new_file);
        assert_eq!(s.file, "recipes/steam/588430.toml");
        assert!(s.text.contains("also set `rating = \"platinum\"`"));
        let appended = format!("{base}\n{}", s.text);
        let r = recipe_of("steam/588430.toml", &appended);
        assert_eq!(r.tested, [run(Rating::Platinum)]);
    }

    /// A run that applied no recipe, on a game whose only recipe is a draft (U4): the file that
    /// replaces the draft records the game without the draft's settings (the run tested none of
    /// them), keeps them as comments, and lints clean as a recipe that applies nothing. The
    /// draft's untested verb stays a comment, so the lint's macOS-tested rule never sees it.
    #[test]
    fn a_draft_is_replaced_by_a_run_that_applied_none_of_it() {
        let d = crate::protonfixes::Draft {
            appids: vec![228_260],
            id: "fallen-enchantress-legendary-heroes".into(),
            title: "Fallen Enchantress: Legendary Heroes".into(),
            rel: "gamefixes-steam/228260.py".into(),
            commit: "28a02c25e4b895131c9ebdeda411ec3646b38151".into(),
            dlls: [("sdnxlfonts".to_owned(), "disabled".to_owned())].into(),
            verbs: vec!["vcrun2008".into(), "d3dcompiler_47".into()],
            env: [("WINE_DISABLE_SFN".to_owned(), "1".to_owned())].into(),
            flags: vec!["anticheat-eac".into()],
            ..Default::default()
        };
        let base = d.to_toml(1);
        let rec = recipe_of("steam/228260.toml", &base);
        assert!(rec.draft);
        assert!(!rec.body.is_empty());
        let s = snippet(&ShareInput {
            title: "Fallen Enchantress: Legendary Heroes",
            steam_appid: Some(228_260),
            exe: None,
            recipe: None,
            ran_rev: None,
            draft: Some((&rec, &base)),
            row: run(Rating::Silver),
        })
        .unwrap();
        assert!(s.new_file);
        assert_eq!(s.file, rec.file);
        assert!(!s.text.contains("draft = true"), "{}", s.text);
        assert!(!s.text.contains("this is a draft"), "{}", s.text);
        assert!(s.text.contains("# [dll_overrides]"), "{}", s.text);
        assert!(
            s.text
                .contains("# verbs = [\"vcrun2008\", \"d3dcompiler_47\"]"),
            "{}",
            s.text
        );
        let report = lint(
            &[SourceFile::bundled("steam/228260.toml", &s.text)],
            None,
            Scope::Part,
        );
        assert!(
            report.problems.is_empty(),
            "{:?}\n{}",
            report.problems,
            s.text
        );
        let r = recipe_of("steam/228260.toml", &s.text);
        assert!(!r.draft);
        assert!(r.body.is_empty(), "{:?}", r.body);
        assert!(r.variants.is_empty() && r.known_issues.is_empty());
        assert_eq!(r.rating, Rating::Silver);
        assert_eq!(r.tested, [run(Rating::Silver)]);
        assert_eq!(r.matcher, rec.matcher);
        assert_eq!(
            r.sources, rec.sources,
            "the provenance and BSD-2 notice stay"
        );
    }

    /// A row for a run that applied an older rev of the recipe says so.
    #[test]
    fn a_row_names_the_rev_its_run_applied() {
        let base = "schema = 1\nid = \"fallout-shelter\"\ntitle = \"Fallout Shelter\"\n\
                    license = \"CC0-1.0\"\nrev = 3\nrating = \"gold\"\n\n[match]\n\
                    steam_appids = [588430]\n";
        let rec = recipe_of("steam/588430.toml", base);
        let mut i = ShareInput {
            title: "Fallout Shelter",
            steam_appid: Some(588_430),
            exe: None,
            recipe: Some(&rec),
            ran_rev: Some(2),
            draft: None,
            row: run(Rating::Gold),
        };
        let s = snippet(&i).unwrap();
        assert!(
            s.text.contains("applied rev 2; the file is at rev 3"),
            "{}",
            s.text
        );
        i.ran_rev = Some(3);
        assert!(!snippet(&i).unwrap().text.contains("applied rev"));
    }

    #[test]
    fn a_run_needs_a_verdict_and_plain_fields() {
        let mut i = ShareInput {
            title: "X",
            steam_appid: Some(1),
            exe: None,
            recipe: None,
            ran_rev: None,
            draft: None,
            row: run(Rating::Untested),
        };
        assert!(snippet(&i).unwrap_err().0.contains("pick a rating"));
        i.row = run(Rating::Gold);
        i.row.date = "2026-13-01".into();
        assert!(snippet(&i).is_err());
        i.row = run(Rating::Gold);
        i.row.hw = "M4 \"Max\"".into();
        assert!(snippet(&i).is_err());
        i.row = run(Rating::Gold);
        i.steam_appid = None;
        assert!(snippet(&i).unwrap_err().0.contains("appid or an entry exe"));
    }
}
