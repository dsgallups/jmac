//! Staleness badges and the displayed rating (ARCHITECTURE §14 "Staleness").
//!
//! A recipe's `[[tested]]` rows are compared with the launch's lane build (the runtime's artifact
//! name), renderer and macOS major ([`crate::tested_row`]). The badge reads "Tested on this
//! build" with a matching row, "Untested on this build" when rows exist for other builds only,
//! and "Untested" with none. A learned failure (the chain advanced away from the renderer, or a
//! session failed under it, WP-4.1) demotes the displayed rating one step, locally: it never
//! changes the recipe and never promotes.

use crate::recipe::Recipe;
use crate::resolve::tested_row;
use wtm_model::{ArtifactId, MacVersion, Rating, RendererId, TestRecord};

/// The badge next to a game's rating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Badge {
    /// A `[[tested]]` row covers this lane build, renderer and macOS major.
    TestedOnThisBuild,
    /// Rows exist, for other builds only.
    UntestedOnThisBuild,
    /// No recipe, or a recipe without rows.
    Untested,
}

impl Badge {
    pub fn key(self) -> &'static str {
        match self {
            Badge::TestedOnThisBuild => "tested-on-this-build",
            Badge::UntestedOnThisBuild => "untested-on-this-build",
            Badge::Untested => "untested",
        }
    }

    /// The UI's text.
    pub fn label(self) -> &'static str {
        match self {
            Badge::TestedOnThisBuild => "Tested on this build",
            Badge::UntestedOnThisBuild => "Untested on this build",
            Badge::Untested => "Untested",
        }
    }
}

/// What the library shows for a game's compatibility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staleness {
    pub badge: Badge,
    /// The rating shown: the matching row's verdict, else the recipe's; demoted by a learned
    /// failure.
    pub rating: Rating,
    /// Whether a learned failure demoted it.
    pub demoted: bool,
    /// The row behind a "Tested on this build" badge.
    pub row: Option<TestRecord>,
    /// The newest row of any build (what "Untested on this build" was last tested on).
    pub latest: Option<TestRecord>,
}

/// One step down the scale; `borked` and `untested` stay.
pub fn demote(r: Rating) -> Rating {
    match r {
        Rating::Platinum => Rating::Gold,
        Rating::Gold => Rating::Silver,
        Rating::Silver => Rating::Bronze,
        Rating::Bronze | Rating::Borked => Rating::Borked,
        Rating::Untested => Rating::Untested,
    }
}

/// The badge and displayed rating of `recipe` (or of a game without one) for this build.
pub fn staleness(
    recipe: Option<&Recipe>,
    runtime: &ArtifactId,
    renderer: &RendererId,
    macos: MacVersion,
    learned_failure: bool,
) -> Staleness {
    let tested = recipe.map_or(&[][..], |r| r.tested.as_slice());
    let latest = tested.iter().max_by(|a, b| a.date.cmp(&b.date)).cloned();
    let row = tested_row(tested, runtime, renderer, macos).cloned();
    let (badge, base) = match (&row, &latest) {
        (Some(r), _) => (Badge::TestedOnThisBuild, r.rating),
        (None, Some(_)) => (
            Badge::UntestedOnThisBuild,
            recipe.map_or(Rating::Untested, |r| r.rating),
        ),
        (None, None) => (
            Badge::Untested,
            recipe.map_or(Rating::Untested, |r| r.rating),
        ),
    };
    let rating = if learned_failure { demote(base) } else { base };
    Staleness {
        badge,
        rating,
        demoted: rating != base,
        row,
        latest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::Overlay;
    use crate::recipe::{Matcher, Sources};

    fn row(date: &str, wine: &str, backend: &str, macos: &str, rating: Rating) -> TestRecord {
        TestRecord {
            date: date.into(),
            wintomac: "0.1.0".into(),
            wine: wine.into(),
            backend: backend.into(),
            macos: macos.into(),
            hw: "M4 Max".into(),
            rating,
            fps_median: None,
            fps_p1_low: None,
        }
    }

    fn recipe(tested: Vec<TestRecord>, rating: Rating) -> Recipe {
        Recipe {
            id: "fallout-shelter".into(),
            title: "Fallout Shelter".into(),
            rev: 2,
            rating,
            file: "recipes/steam/588430.toml".into(),
            matcher: Matcher::default(),
            body: Overlay::default(),
            variants: vec![],
            known_issues: vec![],
            notes: None,
            tested,
            sources: Sources::default(),
            draft: false,
        }
    }

    #[test]
    fn badges_follow_the_build() {
        let rt = ArtifactId::new("runtime/sikarugir-11.0_1").unwrap();
        let dxmt = RendererId::new("dxmt-0.80").unwrap();
        let dxvk = RendererId::new("dxvk-macos-1.10.3").unwrap();
        let mac = MacVersion::new(26, 6, 0);
        let r = recipe(
            vec![
                row(
                    "2026-11-10",
                    "sikarugir-11.0_1",
                    "dxmt-0.80",
                    "26.6",
                    Rating::Gold,
                ),
                row(
                    "2026-11-12",
                    "sikarugir-11.0_1",
                    "dxmt-0.80",
                    "26.1",
                    Rating::Platinum,
                ),
                row(
                    "2026-11-20",
                    "sikarugir-11.0_1",
                    "dxvk-macos-1.10.3",
                    "25.4",
                    Rating::Silver,
                ),
            ],
            Rating::Platinum,
        );
        let s = staleness(Some(&r), &rt, &dxmt, mac, false);
        assert_eq!(s.badge, Badge::TestedOnThisBuild);
        assert_eq!(s.rating, Rating::Platinum, "the latest matching row");
        assert_eq!(
            s.latest.as_ref().map(|t| t.date.as_str()),
            Some("2026-11-20")
        );
        // DXVK was tested on macOS 25 only.
        let s = staleness(Some(&r), &rt, &dxvk, mac, false);
        assert_eq!(s.badge, Badge::UntestedOnThisBuild);
        assert_eq!(s.badge.label(), "Untested on this build");
        assert_eq!(s.rating, Rating::Platinum, "the recipe's rating");
        // A learned failure demotes one step, locally.
        let s = staleness(Some(&r), &rt, &dxmt, mac, true);
        assert_eq!((s.rating, s.demoted), (Rating::Gold, true));
        let none = staleness(None, &rt, &dxmt, mac, true);
        assert_eq!(
            (none.badge, none.rating, none.demoted),
            (Badge::Untested, Rating::Untested, false)
        );
        let untested = recipe(vec![], Rating::Untested);
        assert_eq!(
            staleness(Some(&untested), &rt, &dxmt, mac, false).badge,
            Badge::Untested
        );
    }

    #[test]
    fn demotion_never_promotes() {
        assert_eq!(demote(Rating::Platinum), Rating::Gold);
        assert_eq!(demote(Rating::Bronze), Rating::Borked);
        assert_eq!(demote(Rating::Borked), Rating::Borked);
        assert_eq!(demote(Rating::Untested), Rating::Untested);
    }
}
