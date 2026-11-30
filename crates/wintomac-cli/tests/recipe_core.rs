//! `recipe lint` and `recipe explain` on the product core (WP-1.6), through the CLI's own entry
//! point: the frozen keys of `docs/design/interfaces/cli.md` "recipe", read the way the gates read
//! them (`sed -n 's/^key=//p'`), and the exit codes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

async fn on(data: &Path, args: &[&str]) -> CliOutput {
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(data)));
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    let out = run_args(argv, core, RunOptions::default()).await;
    let problems = out.report.problems();
    assert!(problems.is_empty(), "{problems:?}\n{}", out.stdout);
    out
}

fn value(out: &CliOutput, key: &str) -> Option<String> {
    out.stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

fn count(out: &CliOutput, prefix: &str) -> usize {
    out.stdout.lines().filter(|l| l.starts_with(prefix)).count()
}

fn recipes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes")
}

/// A recipe file's top-level `rating = "…"`: the one before its first table, not a `[[tested]]`
/// row's.
fn top_level_rating(file: &Path) -> String {
    let text = std::fs::read_to_string(file).unwrap();
    text.lines()
        .take_while(|l| !l.trim_start().starts_with('['))
        .find_map(|l| l.strip_prefix("rating = "))
        .map(|v| v.trim().trim_matches('"').to_owned())
        .unwrap_or_else(|| panic!("{} has no top-level rating", file.display()))
}

/// The WP-1.6 accept line `wintomac recipe lint recipes/`, and the bundled set.
#[tokio::test]
async fn recipe_lint_passes_on_the_bundled_and_checked_in_recipes() {
    let data = tempfile::tempdir().unwrap();
    let dir = recipes_dir();
    for args in [
        vec!["recipe", "lint"],
        vec!["recipe", "lint", dir.to_str().unwrap()],
    ] {
        let out = on(data.path(), &args).await;
        assert_eq!(out.code, 0, "{args:?}: {}{}", out.stdout, out.stderr);
        assert_eq!(
            value(&out, "errors").as_deref(),
            Some("0"),
            "{}",
            out.stdout
        );
        assert_eq!(
            value(&out, "warnings").as_deref(),
            Some("0"),
            "{}",
            out.stdout
        );
        let files: usize = value(&out, "files").unwrap().parse().unwrap();
        assert!(files >= 15, "{}", out.stdout);
        assert_eq!(count(&out, "problem["), 0);
    }
    // Linting writes nothing under the data root.
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn recipe_lint_fails_with_one_line_per_problem_key() {
    let data = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let steam = dir.path().join("steam");
    std::fs::create_dir_all(&steam).unwrap();
    let file = steam.join("10.toml");
    std::fs::write(
        &file,
        "schema = 1\nid = \"x\"\ntitle = \"X\"\nlicense = \"CC0-1.0\"\nrev = 1\n[match]\nsteam_appids = [10]\n[runtime]\nsync = \"esync\"\n",
    )
    .unwrap();
    let out = on(data.path(), &["recipe", "lint", steam.to_str().unwrap()]).await;
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "files").as_deref(), Some("1"));
    assert_eq!(value(&out, "errors").as_deref(), Some("1"));
    assert_eq!(
        value(&out, "problem[0].file").as_deref(),
        file.to_str(),
        "{}",
        out.stdout
    );
    assert_eq!(value(&out, "problem[0].level").as_deref(), Some("error"));
    let msg = value(&out, "problem[0].message").unwrap();
    assert!(msg.contains("graphics.d3dmetal.esync_hint"), "{msg}");
    // The JSON form carries the same keys.
    let json = on(
        data.path(),
        &["--json", "recipe", "lint", steam.to_str().unwrap()],
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(json.stdout.trim()).unwrap();
    assert_eq!(v["errors"], 1);
    assert_eq!(v["problem[0].level"], "error");
    // A missing path is not_found.
    let out = on(data.path(), &["recipe", "lint", "/nonexistent/recipes"]).await;
    assert_eq!(out.code, 1);
    assert_eq!(value(&out, "error").as_deref(), Some("not_found"));
}

#[tokio::test]
async fn recipe_explain_names_the_recipe_and_its_layers() {
    let data = tempfile::tempdir().unwrap();
    let out = on(data.path(), &["recipe", "explain", "steam:588430"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "game").as_deref(), Some("steam:588430"));
    assert_eq!(value(&out, "recipe").as_deref(), Some("fallout-shelter"));
    assert_eq!(value(&out, "rev").as_deref(), Some("2"));
    // The recipe's own top-level `rating`, read from its file, so a new `[[tested]]` row needs no
    // edit here.
    assert_eq!(
        value(&out, "rating"),
        Some(top_level_rating(&recipes_dir().join("steam/588430.toml"))),
        "{}",
        out.stdout
    );
    assert_eq!(value(&out, "layer[0]").as_deref(), Some("global"));
    assert_eq!(
        value(&out, "layer[1]").as_deref(),
        Some("recipe:fallout-shelter@2")
    );
    assert_eq!(count(&out, "layer=recipe"), 0);
    assert_eq!(count(&out, "layer["), 2);
    let out = on(data.path(), &["recipe", "explain", "steam:3132990"]).await;
    assert_eq!(value(&out, "flag[0]").as_deref(), Some("drm-denuvo"));
    // No recipe: the optional keys are omitted, the Global layer stays.
    let out = on(data.path(), &["recipe", "explain", "steam:1"]).await;
    assert_eq!(out.code, 0);
    assert_eq!(value(&out, "recipe"), None);
    assert_eq!(value(&out, "rev"), None);
    assert_eq!(value(&out, "rating").as_deref(), Some("untested"));
    assert_eq!(count(&out, "layer["), 1);
}
