//! "Share this result" (ARCHITECTURE §14 "Learned results"; M4 contracts D4, E10): the
//! `[[tested]]` row of a run the user rated, as a recipe snippet the UI copies to the clipboard
//! (`navigator.clipboard.writeText`, no plugin) and `recipe share` prints. Nothing is sent
//! anywhere: the user pastes it into an issue or a pull request.
//!
//! The row names the game's newest ended session: its lane build (the runtime of its
//! `plan.json`), its renderer, this Mac's macOS and chip, this build's version and today's date.
//! The recipe the row belongs to is the one that session applied (its plan's
//! `provenance.recipe_rev`), never one matched afresh: a row says what a run tested. So a run
//! that applied a recipe gets a row for that file; a run that applied none gets a new file (or,
//! for a game whose only recipe is a draft, the file that replaces the draft and keeps its
//! untested settings as comments, `wtm_compat::share`); a recipe that applies now but did not
//! apply to the run is refused (play again).

use super::recipes;
use crate::api::{ShareRunDto, ShareSnippetDto};
use std::path::Path;
use std::time::Duration;
use wtm_compat::GameKey;
use wtm_compat::share::{ShareInput, snippet};
use wtm_model::{CoreError, GameId, LaunchPlan, Rating, TestRecord};

/// What the newest ended session of a game ran on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunFacts {
    /// The lane build (`sikarugir-11.0_1`).
    pub wine: String,
    /// The renderer (`dxmt-0.80`).
    pub backend: String,
    /// The recipe the session applied, `<id>@<rev>` (its plan's `provenance.recipe_rev`).
    pub recipe: Option<String>,
}

/// The facts of `game`'s newest ended session: the runtime from its `plan.json`, the renderer
/// from its outcome (else the plan's chosen one). `None` without a session that says both.
pub(crate) fn last_run(data: &Path, game: &GameId) -> Option<RunFacts> {
    let rec = crate::services::sessions::last_ended(data, game)?;
    let plan: LaunchPlan =
        serde_json::from_slice(&std::fs::read(rec.dir.as_path().join("plan.json")).ok()?).ok()?;
    let renderer = rec
        .outcome
        .clone()
        .or_else(|| wtm_supervisor::journal::read_outcome(&rec.outcome_path()))
        .and_then(|o| o.renderer)
        .or_else(|| plan.chosen_choice().map(|c| c.renderer.clone()))?;
    Some(RunFacts {
        wine: plan.runtime.id.name().to_owned(),
        backend: renderer.to_string(),
        recipe: plan.provenance.recipe_rev.clone(),
    })
}

/// This Mac's chip as the `[[tested]]` rows spell it (`M4 Max`): `machdep.cpu.brand_string`
/// without its `Apple ` prefix.
fn hw() -> Result<String, CoreError> {
    let out = wtm_sys::spawn::run_tool(
        "/usr/sbin/sysctl",
        &["-n", "machdep.cpu.brand_string"],
        Duration::from_secs(5),
    )
    .map_err(|e| CoreError::internal(format!("sysctl: {e}")))?;
    let brand = out.stdout.trim();
    Ok(brand.strip_prefix("Apple ").unwrap_or(brand).to_owned())
}

/// Frames per second from thousandths, rounded.
fn fps(milli: Option<u32>) -> Option<u32> {
    milli.map(|m| (m.saturating_add(500)) / 1000)
}

/// The snippet for one rated run of a game (the pure part of [`share_result`]). `ran_with` is
/// the recipe the run applied (`<id>@<rev>`, its plan's `provenance.recipe_rev`).
pub(crate) fn share_snippet(
    title: &str,
    id: &GameId,
    exe: Option<&str>,
    ran_with: Option<&str>,
    row: TestRecord,
) -> Result<ShareSnippetDto, CoreError> {
    let db = recipes()?;
    let mut key = GameKey::of_id(id);
    if let Some(e) = exe {
        key.exe = GameKey::of_exe(e).exe;
    }
    let (recipe, ran_rev) = match ran_with {
        Some(rr) => {
            let (rid, rev) = rr.rsplit_once('@').unwrap_or((rr, ""));
            let rec = db.recipe(rid).ok_or_else(|| {
                CoreError::invalid_input(format!(
                    "The last run applied recipe `{rid}`, which this build of jmac no longer \
                     has: play the game again, then share that run."
                ))
            })?;
            (Some(rec), rev.parse::<u32>().ok())
        }
        None => {
            if let Some(now) = db.find(&key) {
                return Err(CoreError::invalid_input(format!(
                    "The last run applied no recipe, and {} applies now: play the game again, \
                     then share that run.",
                    now.file
                )));
            }
            (None, None)
        }
    };
    let draft = if recipe.is_none() {
        db.find_draft(&key).and_then(|d| {
            let rel = d.file.strip_prefix("recipes/").unwrap_or(&d.file);
            wtm_compat::compiled_sources()
                .into_iter()
                .find(|f| f.rel == rel)
                .map(|f| (d, f.text))
        })
    } else {
        None
    };
    let s = snippet(&ShareInput {
        title,
        steam_appid: id.steam_appid(),
        exe,
        recipe,
        ran_rev,
        draft: draft.as_ref().map(|(d, t)| (*d, t.as_str())),
        row,
    })
    .map_err(|e| CoreError::invalid_input(e.to_string()))?;
    // A new file must not land on a recipe that exists for another build of the game (a pinned
    // one that did not match this run).
    if s.new_file
        && draft.is_none()
        && let Some(other) = db
            .recipes()
            .iter()
            .chain(db.drafts())
            .find(|r| r.file == s.file)
    {
        return Err(CoreError::invalid_input(format!(
            "{} holds recipe `{}`, which did not apply to this run (it is for another build): add \
             the row by hand.",
            other.file, other.id
        )));
    }
    Ok(ShareSnippetDto {
        file: s.file,
        new_file: s.new_file,
        text: s.text,
    })
}

/// `game_share_result` (D4): the snippet for `run` of `id`, from its newest ended session.
pub(crate) async fn share_result(
    s: &crate::services::Services,
    id: GameId,
    run: ShareRunDto,
) -> Result<ShareSnippetDto, CoreError> {
    if run.rating == Rating::Untested {
        return Err(CoreError::invalid_input(
            "Pick a rating (platinum, gold, silver, bronze or borked).",
        ));
    }
    let detail = crate::services::library::game_get(s, id.clone()).await?;
    let data = s.root.data.clone();
    let game = id.clone();
    let (facts, exe) = tokio::task::spawn_blocking(move || {
        let exe = if game.steam_appid().is_some() {
            None
        } else {
            crate::services::library::launch_exe(&data, &crate::api::PlanTarget::Game(game.clone()))
                .ok()
                .flatten()
                .map(|p| p.display().to_string())
        };
        (last_run(&data, &game), exe)
    })
    .await
    .map_err(|e| CoreError::internal(format!("share task: {e}")))?;
    let Some(facts) = facts else {
        return Err(CoreError::invalid_input(
            "Play the game once first: a shared result names the build and renderer it ran on.",
        ));
    };
    let macos = wtm_sys::procinfo::os_version()
        .map_err(|e| CoreError::internal(format!("macOS version: {e}")))?;
    let hw = tokio::task::spawn_blocking(hw)
        .await
        .map_err(|e| CoreError::internal(format!("share task: {e}")))??;
    let row = TestRecord {
        date: wtm_compat::protondb::date_of(super::hints::now_secs().try_into().unwrap_or(0)),
        wintomac: env!("CARGO_PKG_VERSION").to_owned(),
        wine: facts.wine,
        backend: facts.backend,
        macos: macos.to_string(),
        hw,
        rating: run.rating,
        fps_median: fps(run.fps_median_milli),
        fps_p1_low: fps(run.fps_p1_low_milli),
    };
    share_snippet(
        &detail.summary.title,
        &id,
        exe.as_deref(),
        facts.recipe.as_deref(),
        row,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_compat::recipe::SourceFile;
    use wtm_compat::{Scope, lint};

    fn row(rating: Rating) -> TestRecord {
        TestRecord {
            date: "2026-11-10".into(),
            wintomac: env!("CARGO_PKG_VERSION").into(),
            wine: "sikarugir-11.0_1".into(),
            backend: "dxmt-0.80".into(),
            macos: "26.6".into(),
            hw: "M4 Max".into(),
            rating,
            fps_median: Some(118),
            fps_p1_low: Some(92),
        }
    }

    fn compiled(rel: &str) -> String {
        wtm_compat::compiled_sources()
            .into_iter()
            .find(|f| f.rel == rel)
            .map(|f| f.text)
            .unwrap_or_else(|| panic!("{rel} is not compiled in"))
    }

    /// `<id>@<rev>` of the compiled recipe for Steam title `appid`.
    fn applied(appid: u32) -> String {
        let r = recipes()
            .unwrap()
            .find(&GameKey::of_id(&GameId::steam(appid)))
            .unwrap();
        format!("{}@{}", r.id, r.rev)
    }

    /// Fallout Shelter's run applied its recipe: the row, appended to the compiled file, lints
    /// clean with the real catalog.
    #[test]
    fn a_row_for_a_recipe_appends_and_lints_clean() {
        let s = share_snippet(
            "Fallout Shelter",
            &GameId::steam(588430),
            None,
            Some(&applied(588430)),
            row(Rating::Gold),
        )
        .unwrap();
        assert!(!s.new_file);
        assert_eq!(s.file, "recipes/steam/588430.toml");
        let text = format!("{}\n{}", compiled("steam/588430.toml"), s.text);
        let cat = wtm_catalog::compiled().unwrap();
        let r = lint(
            &[SourceFile::bundled("steam/588430.toml", &text)],
            Some(cat.catalog()),
            Scope::Part,
        );
        assert!(r.problems.iter().all(|p| !p.is_error()), "{:?}", r.problems);
    }

    /// A local game without a recipe gets a new file, matched by its exe. (Not Xonotic: Core added
    /// `recipes/other/xonotic.toml` at the WP-4.4 merge, contract-changes "M4: WP-4.4" R14.)
    #[test]
    fn a_local_game_gets_a_new_recipe() {
        let s = share_snippet(
            "Warsow",
            &GameId::new("local:0f3c").unwrap(),
            Some("/Users/x/Games/warsow/warsow_x64.exe"),
            None,
            row(Rating::Silver),
        )
        .unwrap();
        assert!(s.new_file);
        assert_eq!(s.file, "recipes/other/warsow.toml");
        assert!(s.text.contains("exe = [\"warsow_x64.exe\"]"), "{}", s.text);
        let r = lint(
            &[SourceFile::bundled("other/warsow.toml", &s.text)],
            None,
            Scope::Part,
        );
        assert!(r.problems.is_empty(), "{:?}", r.problems);
    }

    /// A row belongs to the recipe its run applied: a run that applied none is refused for a game
    /// whose recipe applies now, and so is a run whose recipe this build no longer has.
    #[test]
    fn a_row_follows_the_recipe_its_run_applied() {
        let e = share_snippet(
            "Fallout Shelter",
            &GameId::steam(588430),
            None,
            None,
            row(Rating::Gold),
        )
        .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
        assert!(e.message.contains("applies now"), "{e:?}");
        let e = share_snippet(
            "Fallout Shelter",
            &GameId::steam(588430),
            None,
            Some("no-such-recipe@1"),
            row(Rating::Gold),
        )
        .unwrap_err();
        assert!(e.message.contains("no longer"), "{e:?}");
    }

    /// Every imported draft (U4): a rated run (which applied none of it, as drafts never apply)
    /// gives the file that replaces the draft, and that file lints clean against the real catalog
    /// and applies nothing: no setting, variant or flag the run did not test.
    #[test]
    fn every_draft_is_replaced_by_a_file_that_applies_nothing() {
        let db = recipes().unwrap();
        let cat = wtm_catalog::compiled().unwrap();
        assert!(!db.drafts().is_empty());
        for d in db.drafts() {
            let appid = d.matcher.steam_appids[0];
            let s = share_snippet(
                &d.title,
                &GameId::steam(appid),
                None,
                None,
                row(Rating::Silver),
            )
            .unwrap_or_else(|e| panic!("{}: {e:?}", d.file));
            assert!(s.new_file);
            assert_eq!(s.file, d.file);
            let rel = s.file.strip_prefix("recipes/").unwrap();
            let r = lint(
                &[SourceFile::bundled(rel, &s.text)],
                Some(cat.catalog()),
                Scope::Part,
            );
            assert!(
                r.problems.iter().all(|p| !p.is_error()),
                "{}: {:?}\n{}",
                d.file,
                r.problems,
                s.text
            );
            let Some(wtm_compat::recipe::Parsed::Recipe(rec)) = r.parsed.into_iter().next() else {
                panic!("{}: not a recipe", d.file);
            };
            assert!(!rec.draft, "{}", d.file);
            assert!(rec.body.is_empty(), "{}: {:?}", d.file, rec.body);
            assert!(rec.variants.is_empty() && rec.known_issues.is_empty());
            assert_eq!(rec.tested.len(), 1);
            assert_eq!(rec.sources, d.sources, "{}", d.file);
        }
    }

    #[test]
    fn frame_rates_round_from_thousandths() {
        assert_eq!(fps(Some(59_500)), Some(60));
        assert_eq!(fps(Some(59_499)), Some(59));
        assert_eq!(fps(None), None);
    }

    /// D4 on the product core: a game not in the library is `NotFound`; an unrated run is
    /// refused before anything is read.
    #[tokio::test]
    async fn sharing_needs_a_library_game_and_a_rating() {
        let s = crate::services::Services::for_tests(crate::wiring::Seams::default());
        let run = |rating| ShareRunDto {
            rating,
            fps_median_milli: None,
            fps_p1_low_milli: None,
        };
        let e = share_result(&s, GameId::steam(588430), run(Rating::Untested))
            .await
            .unwrap_err();
        assert_eq!(e.kind, wtm_model::ErrorKind::InvalidInput);
        let e = share_result(&s, GameId::steam(588430), run(Rating::Gold))
            .await
            .unwrap_err();
        assert!(!crate::is_not_implemented(&e), "{e:?}");
    }
}
