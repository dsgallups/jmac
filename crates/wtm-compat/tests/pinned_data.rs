//! The compat inputs pinned in `catalog/components.toml`, read from this Mac's `$DEV/downloads`
//! (WP-4.3). Ignored by default (they need the downloads); run them with
//! `cargo nextest run -p wtm-compat --run-ignored only`. Each one fails, never skips, when its
//! input is missing, so a run of the ignored set proves the pins.
//!
//! - the pinned winetricks script carries exactly the payloads `catalog/winetricks.toml` pins for
//!   each verb in `catalog/components.toml` (and its sha256 is the catalog's);
//! - every straight-line fix of the pinned umu-protonfixes checkout converts into a recipe that
//!   lints clean against the real catalog;
//! - AreWeAntiCheatYet's pinned `games.json` builds a valid side-car.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use wtm_compat::protonfixes::{self, Input, Outcome};
use wtm_compat::recipe::SourceFile;
use wtm_compat::{Scope, anticheat, lint, winetricks};
use wtm_model::catalog::Catalog;

fn catalog() -> Catalog {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog");
    let rev = std::fs::read_to_string(dir.join("rev.toml")).expect("rev.toml");
    let rev = rev
        .lines()
        .find_map(|l| l.trim().strip_prefix("rev = "))
        .map(|v| v.trim_matches('"').to_owned())
        .expect("rev = in rev.toml");
    wtm_testkit::fixtures::catalog_from_dir(&dir, &rev).expect("catalog/ parses")
}

fn dev() -> PathBuf {
    std::env::var_os("WINTOMAC_DEV").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join("Library/Application Support/wintomac-dev")
        },
        PathBuf::from,
    )
}

/// The catalog component `id`'s archive sha256 and its first URL's file name.
fn pin(c: &Catalog, id: &str) -> (String, String) {
    let a = c
        .components
        .components
        .iter()
        .find(|a| a.id.as_str() == id)
        .unwrap_or_else(|| panic!("{id} is not in catalog/components.toml"));
    let url = a.archive.urls.first().expect("a URL");
    (
        a.archive.sha256.to_string(),
        url.rsplit('/').next().unwrap_or_default().to_owned(),
    )
}

#[test]
#[ignore = "needs the pinned winetricks under $DEV/downloads"]
fn the_pinned_winetricks_carries_the_allowlisted_payloads() {
    let c = catalog();
    let (sha, _) = pin(&c, winetricks::COMPONENT);
    let path = dev().join("downloads/winetricks-20260125/winetricks");
    let got = wtm_testkit::dev_artifacts::sha256_file(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(got.to_string(), sha, "the script is the catalog's");
    let text = std::fs::read_to_string(&path).expect("read the script");
    let pins: Vec<(String, Vec<(String, String)>)> = c
        .winetricks
        .verbs
        .iter()
        .map(|v| {
            let p = winetricks::catalog_pins(&c, &v.verb).expect("a listed verb");
            assert_eq!(
                p.len(),
                v.payloads.len(),
                "{}: every payload resolves",
                v.verb
            );
            (v.verb.clone(), p)
        })
        .collect();
    assert_eq!(
        pins.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(),
        winetricks::names(),
        "catalog/winetricks.toml lists the allowlist"
    );
    let problems = winetricks::check_script(&text, &pins);
    assert!(problems.is_empty(), "{problems:#?}");
    // The verbs the allowlist leaves out for cabextract really need it in this script.
    for v in winetricks::NEEDS_CABEXTRACT {
        let s = winetricks::script_verb(&text, v).unwrap_or_else(|| panic!("no load_{v}()"));
        assert!(
            s.tools.iter().any(|t| *t == "cabextract" || *t == "7z"),
            "{v}: {:?}",
            s.tools
        );
    }
}

#[test]
#[ignore = "needs the pinned umu-protonfixes checkout under $DEV/downloads"]
fn the_pinned_protonfixes_checkout_converts_and_lints_clean() {
    let c = catalog();
    let dir = dev().join("downloads/umu-protonfixes/gamefixes-steam");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("entry").path())
        .collect();
    files.sort();
    let taken: BTreeSet<String> = wtm_compat::compiled()
        .expect("compiled")
        .recipes()
        .iter()
        .map(|r| r.id.clone())
        .collect();
    let (mut recipes, mut todo, mut empty) = (0, 0, 0);
    let mut ids = taken.clone();
    for f in &files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let Some(appid) = protonfixes::appid_of(name) else {
            continue;
        };
        if f.is_symlink() {
            continue;
        }
        let text = std::fs::read_to_string(f).expect("read");
        let rel = format!("gamefixes-steam/{name}");
        match protonfixes::convert(
            &Input {
                appid,
                rel: &rel,
                text: &text,
                aliases: vec![],
                commit: "28a02c25e4b895131c9ebdeda411ec3646b38151",
            },
            &ids,
        ) {
            Outcome::Recipe(d) => {
                recipes += 1;
                ids.insert(d.id.clone());
                let toml = d.to_toml(1);
                let src = SourceFile::bundled(&format!("steam/{appid}.toml"), &toml);
                let report = lint(&[src], Some(&c), Scope::Part);
                let errors: Vec<_> = report.problems.iter().filter(|p| p.is_error()).collect();
                assert!(errors.is_empty(), "{name}: {errors:#?}\n{toml}");
            }
            Outcome::Todo { .. } => todo += 1,
            Outcome::Empty { .. } => empty += 1,
        }
    }
    // Research 05 found 87 % straight-line; most convert, and the rest are counted.
    assert!(
        recipes >= 100,
        "{recipes} recipes, {todo} todo, {empty} empty"
    );
    assert!(
        recipes + todo + empty >= 250,
        "{recipes} + {todo} + {empty}"
    );
}

#[test]
#[ignore = "needs AreWeAntiCheatYet's pinned games.json under $DEV/downloads"]
fn the_pinned_anticheat_data_builds_a_side_car() {
    let c = catalog();
    let (sha, file) = pin(&c, "component/areweanticheatyet-20261024");
    let path = dev().join("downloads/areweanticheatyet").join(&file);
    let got = wtm_testkit::dev_artifacts::sha256_file(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(got.to_string(), sha);
    let text = std::fs::read_to_string(&path).expect("read");
    let s = anticheat::build(
        &text,
        "202610",
        anticheat::Source {
            component: "component/areweanticheatyet-20261024".into(),
            url: "x".into(),
            sha256: sha,
        },
    )
    .expect("builds");
    assert!(s.apps.len() > 500, "{}", s.apps.len());
    // Rainbow Six Siege (359550) refuses Wine/Proton; Halo MCC (976730) supports it.
    assert_eq!(
        s.get(976_730).map(|a| a.support),
        Some(anticheat::Support::WineProton)
    );
    assert!(s.get(359_550).is_some());
}
