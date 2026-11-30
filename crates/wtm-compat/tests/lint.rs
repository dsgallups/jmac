//! `recipe lint`: what it reports across files and against the catalog.

use std::path::Path;
use wtm_compat::{Level, Scope, SourceFile, lint};
use wtm_model::catalog::Catalog;

fn catalog() -> Catalog {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog");
    wtm_testkit::fixtures::catalog_from_dir(&dir, "2026-11-02.2").expect("catalog/ parses")
}

fn recipe(rel: &str, id: &str, rest: &str) -> SourceFile {
    SourceFile::bundled(
        rel,
        &format!(
            "schema = 1\nid = \"{id}\"\ntitle = \"T\"\nlicense = \"CC0-1.0\"\nrev = 1\n{rest}\n"
        ),
    )
}

fn messages(files: &[SourceFile], scope: Scope) -> Vec<(String, Level, String)> {
    lint(files, Some(&catalog()), scope)
        .problems
        .into_iter()
        .map(|p| (p.file, p.level, p.message))
        .collect()
}

fn has(found: &[(String, Level, String)], level: Level, needle: &str) -> bool {
    found
        .iter()
        .any(|(_, l, m)| *l == level && m.contains(needle))
}

#[test]
fn a_root_needs_global_and_the_steam_client() {
    let found = messages(&[], Scope::Root);
    assert!(has(&found, Level::Error, "the Global layer"), "{found:#?}");
    assert!(
        has(&found, Level::Error, "Steam client's recipe"),
        "{found:#?}"
    );
    assert!(messages(&[], Scope::Part).is_empty());
}

#[test]
fn checks_against_the_catalog() {
    let files = [recipe(
        "steam/100.toml",
        "game-a",
        r#"
[match]
steam_appids = [100]
[runtime]
lane = "upstream"
sync = "msync"
pin = "runtime/nowhere-1.0"
[graphics]
d3d11 = ["dxmt-0.8", "moltenvk-1.4.2", "wined3d-gl", "dxvk-3.1.1"]
d3d12 = ["dxmt-0.80"]
d3d9 = ["dxmt-0.80"]
[known_issues]
flags = ["needs-launcher:origin"]
[[variant]]
when = { renderer = "dxvk-9", lane = "x" }
env = { A = "1" }
[[tested]]
date = 2026-10-30
wintomac = "0.1.0"
wine = "wine-9"
backend = "dxvk"
macos = "26.6"
hw = "M4"
rating = "gold"
"#,
    )];
    let found = messages(&files, Scope::Part);
    for (level, needle) in [
        (Level::Error, "`dxmt-0.8` is not a catalog renderer"),
        (Level::Error, "`moltenvk-1.4.2` is a Vulkan driver"),
        (Level::Error, "`wined3d-gl` does not render d3d11"),
        (Level::Warning, "`dxvk-3.1.1` is experimental"),
        (
            Level::Error,
            "graphics.d3d9: `dxmt-0.80` does not render d3d9",
        ),
        (Level::Error, "runtime.pin: `runtime/nowhere-1.0`"),
        (Level::Error, "no runtime on lane `upstream` has msync"),
        (Level::Error, "`needs-launcher:origin` names no launcher"),
        (Level::Error, "variant[0].when.renderer: `dxvk-9`"),
        (
            Level::Error,
            "variant[0].when.lane: no catalog runtime is on lane `x`",
        ),
        (Level::Warning, "tested[0].backend `dxvk`"),
        (Level::Warning, "tested[0].wine `wine-9`"),
    ] {
        assert!(has(&found, level, needle), "{needle}\n{found:#?}");
    }
    // A D3D12 chain may name a D3D11 renderer: it is the engine-switch step (§10.2).
    assert!(
        !found
            .iter()
            .any(|(_, _, m)| m.contains("graphics.d3d12: `dxmt-0.80`")),
        "{found:#?}"
    );
}

/// A `[[tested]]` row keeps the renderer version it ran on: after a bump (`winemetalgl-3.7.0` →
/// 3.9.0) it is history ("Untested on this build"), not a typo. An unknown family, or a family
/// name without a version, still warns.
#[test]
fn a_tested_row_may_name_an_older_version_of_a_catalog_renderer() {
    let row = |backend: &str| {
        format!(
            "[match]\nsteam_appids = [100]\n[[tested]]\ndate = 2026-11-08\nwintomac = \"0.1.0\"\n\
             wine = \"sikarugir-11.0_1\"\nbackend = \"{backend}\"\nmacos = \"26.6\"\nhw = \"M4\"\n\
             rating = \"gold\"\n"
        )
    };
    for (backend, warns) in [
        ("dxmt-0.80", false),
        ("dxmt-0.79", false),
        ("dxvk-macos-1.10.2", false),
        ("dxvk-macos-1.10.2-native", false),
        ("dxmtx-0.80", true),
        ("dxvk", true),
        ("wined3d-gx", true),
    ] {
        let found = messages(&[recipe("steam/100.toml", "a", &row(backend))], Scope::Part);
        assert_eq!(
            has(&found, Level::Warning, "tested[0].backend"),
            warns,
            "{backend}: {found:#?}"
        );
    }
}

#[test]
fn checks_across_files() {
    let files = [
        recipe("steam/100.toml", "dup", "[match]\nsteam_appids = [100]"),
        recipe("other/dup.toml", "dup", "[match]\nsteam_appids = [100]"),
        recipe("other/x1.toml", "x1", "[match]\nexe = [\"game.exe\"]"),
        recipe("other/x2.toml", "x2", "[match]\nexe = [\"GAME.exe\"]"),
        recipe("other/c1.toml", "c1", "[match]\nsteam_client = true"),
        recipe("other/c2.toml", "c2", "[match]\nsteam_client = true"),
    ];
    let found = messages(&files, Scope::Part);
    assert!(
        has(&found, Level::Error, "id `dup` is also used"),
        "{found:#?}"
    );
    assert!(
        has(&found, Level::Error, "`steam:100` is also claimed"),
        "{found:#?}"
    );
    assert!(
        has(&found, Level::Warning, "exe `game.exe` also matches"),
        "{found:#?}"
    );
    assert!(
        has(&found, Level::Error, "a second Steam client recipe"),
        "{found:#?}"
    );
}

#[test]
fn the_steam_client_recipe_follows_the_catalog() {
    let files = [recipe(
        "other/steam-client.toml",
        "steam-client",
        "[match]\nsteam_client = true\n[launch]\nargs = [\"-cef-disable-gpu\"]",
    )];
    let found = messages(&files, Scope::Part);
    assert!(
        has(&found, Level::Warning, "lacks `-no-cef-sandbox`"),
        "{found:#?}"
    );
    assert!(has(&found, Level::Warning, "env.LC_ALL"), "{found:#?}");
}

#[test]
fn problems_are_sorted_and_single_line() {
    let files = [
        recipe("steam/2.toml", "b", "[match]\nsteam_appids = [3]"),
        SourceFile::bundled("steam/1.toml", "schema = 1\nid = \"a\"\n[match\n"),
        SourceFile::bundled("lanes/cx.toml", "schema = 1\n"),
    ];
    let report = lint(&files, None, Scope::Part);
    assert_eq!(report.files, 3);
    assert_eq!(report.errors(), 3, "{:#?}", report.problems);
    let files: Vec<&str> = report.problems.iter().map(|p| p.file.as_str()).collect();
    assert_eq!(
        files,
        [
            "recipes/lanes/cx.toml",
            "recipes/steam/1.toml",
            "recipes/steam/2.toml"
        ]
    );
    assert!(
        report.problems[1].message.starts_with("line 3"),
        "{:#?}",
        report.problems
    );
    assert!(report.problems.iter().all(|p| !p.message.contains('\n')));
}
