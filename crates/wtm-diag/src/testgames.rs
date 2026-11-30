//! The no-account test games of `catalog/testgames.toml` (ARCHITECTURE §6, §19 T4; WP-3.6): the
//! game directory a `[[game]]` is played from.
//!
//! - **Layout.** A game names its archives in order. The first artifact's tree is the game
//!   directory; every further tree is merged into it, with the archive's single wrapper folder
//!   dropped when its tree has exactly one top-level entry and that entry is a folder
//!   (LibreQuake's `lite/id1/` → `id1/`, godot-benchmarks' `godot-benchmarks-<sha>/project.godot`
//!   → `project.godot`). The store's own files (`receipt.toml`, `tree.sha256`) are left out. Two
//!   trees naming the same path is an error, never an overwrite.
//! - **Where.** `$DATA/library/<game id>/` ([`library_dir`]; §5 "non-Steam DRM-free installs").
//! - **How.** APFS clones of the read-only store trees (`wtm_sys::clonefile`, a copy where the
//!   volume has no clones), made writable (`u+w`) because games write next to themselves (Quake's
//!   `config.cfg`, Godot's `.godot/` import cache and `--save-json`). The directory is built in a
//!   sibling staging folder and renamed into place, with a marker (`.wintomac-testgame.toml`)
//!   naming the artifacts it came from.
//! - **Added files.** A benchmark's `files` (catalog `BenchmarkSpec::files`: small text files,
//!   Godot's 20 s scene of decision 15 (a)) are written into the staging folder after the
//!   archives' trees, so they are there before the bench's `setup` (Godot's import) runs. Each
//!   adds something no archive has: a path listed twice, one an archive's tree already has, or
//!   one under a symlink or a file is refused, and nothing is left behind.
//! - **Reuse.** [`assemble`] keeps a directory whose marker names the same artifacts (sha256
//!   included) and the same added files (path and text), with each added file still there with
//!   its text (one removed or edited by hand builds it again), so what the game wrote there (an
//!   imported Godot project) survives; any other directory at that path is replaced. A game
//!   without added files has the marker it had before they existed.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use wtm_model::catalog::{BenchFile, Catalog, TestGame};
use wtm_model::{ArtifactId, ArtifactRef};

/// The marker file inside an assembled game directory.
pub const MARKER: &str = ".wintomac-testgame.toml";

/// Store files that are not part of an artifact's content.
const STORE_FILES: [&str; 2] = [wtm_store::receipt::RECEIPT, wtm_store::tree::MANIFEST];

/// Why a game directory could not be assembled.
#[derive(Debug, thiserror::Error)]
pub enum TestGameError {
    #[error("{0} is not a test game of catalog/testgames.toml")]
    UnknownGame(String),
    #[error("{0} is not an artifact of catalog/testgames.toml")]
    UnknownArtifact(ArtifactId),
    #[error("{0} is not installed (run `jmac artifacts install {0}`)")]
    NotInstalled(ArtifactId),
    #[error("{artifact} and an earlier artifact both have {path}")]
    Conflict { artifact: ArtifactId, path: String },
    #[error("the game's entry {0} is not in its directory")]
    NoEntry(String),
    /// A benchmark's added file (`files`) that would not add something new.
    #[error("the benchmark's added file {path} {why} (catalog/testgames.toml)")]
    AddedFile { path: String, why: &'static str },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> TestGameError + '_ {
    move |source| TestGameError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The test game `id` of the catalog.
pub fn game<'c>(c: &'c Catalog, id: &str) -> Result<&'c TestGame, TestGameError> {
    c.testgames
        .games
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| TestGameError::UnknownGame(id.to_owned()))
}

/// The pinned artifacts of `game`, in its order.
pub fn artifacts(c: &Catalog, game: &TestGame) -> Result<Vec<ArtifactRef>, TestGameError> {
    game.artifacts
        .iter()
        .map(|id| {
            c.testgames
                .artifacts
                .iter()
                .find(|a| &a.id == id)
                .map(|a| a.artifact_ref())
                .ok_or_else(|| TestGameError::UnknownArtifact(id.clone()))
        })
        .collect()
}

/// `$DATA/library/<game id>/`.
pub fn library_dir(data: &Path, game: &TestGame) -> PathBuf {
    data.join("library").join(&game.id)
}

/// An assembled game directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assembled {
    pub dir: PathBuf,
    /// `dir` joined with the game's `entry`.
    pub exe: PathBuf,
    /// The directory was there already, from the same artifacts.
    pub reused: bool,
}

fn marker_text(refs: &[ArtifactRef], files: &[BenchFile]) -> String {
    let mut s = String::from(
        "# Assembled by wintomac from these artifacts (wtm_diag::testgames); safe to delete.\n",
    );
    for r in refs {
        let _ = writeln!(
            s,
            "[[artifact]]\nid = \"{}\"\nversion = \"{}\"\nsha256 = \"{}\"",
            r.id,
            r.version,
            r.sha256.to_hex()
        );
    }
    for f in files {
        let _ = writeln!(
            s,
            "[[file]]\npath = {}\ntext = {}",
            toml::Value::String(f.path.to_string()),
            toml::Value::String(f.text.clone())
        );
    }
    s
}

/// The files `game`'s benchmark adds to its directory (none without a benchmark).
pub fn added_files(game: &TestGame) -> &[BenchFile] {
    game.benchmark.as_ref().map_or(&[], |b| b.files.as_slice())
}

/// Refuses a path listed twice.
fn check_added(files: &[BenchFile]) -> Result<(), TestGameError> {
    for (i, f) in files.iter().enumerate() {
        if files[..i].iter().any(|g| g.path == f.path) {
            return Err(TestGameError::AddedFile {
                path: f.path.to_string(),
                why: "is listed twice",
            });
        }
    }
    Ok(())
}

/// Writes `f` into `root` (the staging folder, archives' trees already in it): its missing
/// parent folders made, never through a symlink or over anything that is there.
fn write_added(root: &Path, f: &BenchFile) -> Result<(), TestGameError> {
    let refuse = |why| TestGameError::AddedFile {
        path: f.path.to_string(),
        why,
    };
    let parts: Vec<&str> = f.path.as_str().split('/').collect();
    let (name, dirs) = parts.split_last().ok_or_else(|| refuse("is empty"))?;
    let mut at = root.to_path_buf();
    for d in dirs {
        at.push(d);
        match at.symlink_metadata() {
            Ok(m) if m.file_type().is_symlink() => return Err(refuse("is under a symlink")),
            Ok(m) if !m.is_dir() => return Err(refuse("is under a file")),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&at).map_err(io(&at))?;
            }
            Err(e) => return Err(io(&at)(e)),
        }
    }
    at.push(name);
    if at.symlink_metadata().is_ok() {
        return Err(refuse("is already in an archive's tree"));
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&at)
        .and_then(|mut w| std::io::Write::write_all(&mut w, f.text.as_bytes()))
        .map_err(io(&at))
}

/// The entries of one artifact tree that go into the game directory: `(source, name)` pairs,
/// with a single wrapper folder dropped unless `first`.
fn entries(tree: &Path, first: bool) -> Result<Vec<(PathBuf, std::ffi::OsString)>, TestGameError> {
    let mut top: Vec<(PathBuf, std::ffi::OsString)> = std::fs::read_dir(tree)
        .map_err(io(tree))?
        .map(|e| e.map(|e| (e.path(), e.file_name())))
        .collect::<Result<_, _>>()
        .map_err(io(tree))?;
    top.retain(|(_, n)| !STORE_FILES.iter().any(|s| n == *s));
    top.sort_by(|a, b| a.1.cmp(&b.1));
    if !first && top.len() == 1 && top[0].0.is_dir() && !top[0].0.is_symlink() {
        let inner = top[0].0.clone();
        let mut v: Vec<(PathBuf, std::ffi::OsString)> = std::fs::read_dir(&inner)
            .map_err(io(&inner))?
            .map(|e| e.map(|e| (e.path(), e.file_name())))
            .collect::<Result<_, _>>()
            .map_err(io(&inner))?;
        v.sort_by(|a, b| a.1.cmp(&b.1));
        return Ok(v);
    }
    Ok(top)
}

/// Builds (or reuses) `dest` for `game` from the installed trees `tree_of` returns for each of
/// its artifacts (`None`: not installed). See the module docs for the layout.
pub fn assemble(
    c: &Catalog,
    game: &TestGame,
    tree_of: &dyn Fn(&ArtifactRef) -> Option<PathBuf>,
    dest: &Path,
) -> Result<Assembled, TestGameError> {
    let refs = artifacts(c, game)?;
    let files = added_files(game);
    check_added(files)?;
    let marker = marker_text(&refs, files);
    let exe = dest.join(game.entry.as_str());
    // An added file removed or changed by hand builds the directory again, as a changed marker
    // does: the bench would otherwise run a scene that is not there.
    let files_kept = files
        .iter()
        .all(|f| std::fs::read_to_string(dest.join(f.path.as_str())).is_ok_and(|t| t == f.text));
    if std::fs::read_to_string(dest.join(MARKER)).is_ok_and(|m| m == marker)
        && exe.is_file()
        && files_kept
    {
        return Ok(Assembled {
            dir: dest.to_path_buf(),
            exe,
            reused: true,
        });
    }
    let trees: Vec<PathBuf> = refs
        .iter()
        .map(|r| tree_of(r).ok_or_else(|| TestGameError::NotInstalled(r.id.clone())))
        .collect::<Result<_, _>>()?;
    let parent = dest.parent().unwrap_or(dest);
    std::fs::create_dir_all(parent).map_err(io(parent))?;
    let name = dest
        .file_name()
        .map_or_else(|| "game".into(), |n| n.to_string_lossy().into_owned());
    let staging = parent.join(format!(".{name}.staging-{}", std::process::id()));
    remove_tree(&staging)?;
    std::fs::create_dir(&staging).map_err(io(&staging))?;
    let built = (|| {
        for (i, (tree, r)) in trees.iter().zip(&refs).enumerate() {
            for (src, n) in entries(tree, i == 0)? {
                let to = staging.join(&n);
                if to.symlink_metadata().is_ok() {
                    return Err(TestGameError::Conflict {
                        artifact: r.id.clone(),
                        path: n.to_string_lossy().into_owned(),
                    });
                }
                wtm_sys::clonefile::clone_or_copy(&src, &to).map_err(io(&src))?;
            }
        }
        wtm_sys::clonefile::make_writable(&staging, true).map_err(io(&staging))?;
        for f in files {
            write_added(&staging, f)?;
        }
        if !staging.join(game.entry.as_str()).is_file() {
            return Err(TestGameError::NoEntry(game.entry.to_string()));
        }
        std::fs::write(staging.join(MARKER), &marker).map_err(io(&staging))?;
        Ok(())
    })();
    if let Err(e) = built {
        let _ = remove_tree(&staging);
        return Err(e);
    }
    remove_tree(dest)?;
    std::fs::rename(&staging, dest).map_err(io(dest))?;
    Ok(Assembled {
        dir: dest.to_path_buf(),
        exe,
        reused: false,
    })
}

// ---- godot-benchmarks output ---------------------------------------------------------------------

/// The arguments that import a Godot project once before it runs (`--headless`: no GPU, no
/// window; Godot exits when the import is done).
pub const GODOT_IMPORT_ARGS: [&str; 4] = ["--headless", "--import", "--path", "."];

/// The folder a Godot import writes into the project (its presence means "imported").
pub const GODOT_IMPORTED_DIR: &str = ".godot/imported";

/// godot-benchmarks' `basic_cull` at its own 5 s, saved to `benchmark.json`: the windowed e2e
/// cases' scene (§19 windowed budget: 60 fps × 5 s = 300 frames), which no longer follows the
/// suite case's `benchmark.args` (20 s since decision 15 (a)).
pub const GODOT_BASIC_CULL_5S: [&str; 4] = [
    "--",
    "--run-benchmarks",
    "--include-benchmarks=rendering/culling/basic_cull",
    "--save-json=benchmark.json",
];

/// One benchmark of a godot-benchmarks results file (`--save-json`), times in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct GodotBenchmark {
    pub category: String,
    pub name: String,
    pub render_cpu_ms: Option<f64>,
    pub render_gpu_ms: Option<f64>,
    pub time_ms: Option<f64>,
}

impl GodotBenchmark {
    /// Whether the GPU time could be a frame time. It says nothing about drawing: on Wine vkd3d,
    /// where Godot draws nothing, it was 6.1e10–4.8e12 ms in five runs and 0.13–0.21 ms in two.
    /// What tells whether Godot drew is [`godot_refused_draws`].
    pub fn gpu_time_plausible(&self) -> bool {
        self.render_gpu_ms.is_some_and(|g| g > 0.0 && g < 1000.0)
    }
}

/// A godot-benchmarks results file.
#[derive(Debug, Clone, PartialEq)]
pub struct GodotResults {
    /// `engine.version` (`v4.7.2.stable.official`).
    pub engine_version: String,
    pub benchmarks: Vec<GodotBenchmark>,
}

/// Parses a `--save-json` file of godot-benchmarks.
pub fn godot_results(text: &str) -> Result<GodotResults, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let num = |r: &serde_json::Value, k: &str| r.get(k).and_then(serde_json::Value::as_f64);
    let benchmarks = v
        .get("benchmarks")
        .and_then(serde_json::Value::as_array)
        .ok_or("no `benchmarks` array")?
        .iter()
        .map(|b| {
            let s = |k: &str| {
                b.get(k)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            let r = b.get("results").cloned().unwrap_or_default();
            GodotBenchmark {
                category: s("category"),
                name: s("name"),
                render_cpu_ms: num(&r, "render_cpu"),
                render_gpu_ms: num(&r, "render_gpu"),
                time_ms: num(&r, "time"),
            }
        })
        .collect();
    let engine_version = v
        .pointer("/engine/version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(GodotResults {
        engine_version,
        benchmarks,
    })
}

/// The rendering driver Godot reports at start (`Vulkan 1.2.357 - Forward+ - Using Device #0: …`,
/// `D3D12 11_0 - Forward+ - Using Device #0: …`, `OpenGL API … - Compatibility - Using Device:
/// …`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GodotDevice {
    /// `vulkan`, `d3d12` or `opengl3`.
    pub driver: &'static str,
    /// The whole line.
    pub line: String,
}

/// The first rendering-driver line of a Godot log.
pub fn godot_device(log: &str) -> Option<GodotDevice> {
    log.lines().find_map(|l| {
        let l = l.trim();
        let driver = if l.starts_with("Vulkan ") {
            "vulkan"
        } else if l.starts_with("D3D12 ") {
            "d3d12"
        } else if l.starts_with("OpenGL API ") {
            "opengl3"
        } else {
            return None;
        };
        l.contains("Using Device").then(|| GodotDevice {
            driver,
            line: l.to_owned(),
        })
    })
}

/// How many draws Godot's renderer refused because the pipeline they needed does not exist
/// (`No render pipeline was set before attempting to draw.`), by its own log and at any
/// `WINEDEBUG`: 0 on a driver that works. On Wine vkd3d the D3D12 driver fails to create its
/// pipelines (`Create(Graphics|Compute)PipelineState failed`), so the scene draws nothing.
pub fn godot_refused_draws(log: &str) -> usize {
    log.lines()
        .filter(|l| l.contains("No render pipeline was set before attempting to draw"))
        .count()
}

/// Removes `p` (restoring `u+w` first); a missing path is fine.
fn remove_tree(p: &Path) -> Result<(), TestGameError> {
    wtm_store::fsutil::remove_tree(p)
        .map(|_| ())
        .map_err(|e| TestGameError::Io {
            path: p.to_path_buf(),
            source: std::io::Error::other(e.to_string()),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn catalog() -> &'static Catalog {
        wtm_catalog::compiled().unwrap().catalog()
    }

    /// A read-only "store tree" at `root/<name>` with `files` (paths → bytes) plus store files.
    fn tree(root: &Path, name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let t = root.join(name);
        for (p, b) in files {
            let f = t.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b).unwrap();
        }
        std::fs::write(t.join("receipt.toml"), b"schema = 1").unwrap();
        std::fs::write(t.join("tree.sha256"), b"x").unwrap();
        wtm_store::fsutil::make_read_only(&t, true).unwrap();
        t
    }

    #[test]
    fn the_catalog_games_name_their_artifacts_and_an_entry_in_the_first() {
        let c = catalog();
        let ids: Vec<&str> = c.testgames.games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "vkquake-librequake",
                "godot-benchmarks-d3d12",
                "godot-benchmarks-vulkan",
                // WP-4.4 (M4).
                "xonotic",
                "uzdoom-freedoom-vulkan",
                "uzdoom-freedoom-opengl",
                "cavestory",
            ]
        );
        for g in &c.testgames.games {
            let refs = artifacts(c, g).unwrap();
            // A game archive, and its data archive where the game ships none of its own.
            let want = if matches!(g.id.as_str(), "xonotic" | "cavestory") {
                1
            } else {
                2
            };
            assert_eq!(refs.len(), want, "{}", g.id);
            let first = c
                .testgames
                .artifacts
                .iter()
                .find(|a| a.id == refs[0].id)
                .unwrap();
            assert_eq!(first.entry.as_ref(), Some(&g.entry), "{}", g.id);
        }
        assert!(matches!(
            game(c, "nope"),
            Err(TestGameError::UnknownGame(_))
        ));
    }

    /// The `no-account` bench suite (`wintomac bench run --suite no-account`, ATTENDED_QUEUE row
    /// 56) is exactly these games, each with a benchmark. Row 56 stores `bench/baselines/m4.json`
    /// only when no row is invalid, so a game that cannot time its benchmark stays out: UZDoom
    /// does not play Freedoom's vanilla `DEMO1` (contract-changes "M4: WP-4.4" Q10e and §8
    /// finding 1), and the Vulkan UZDoom and D3D12 Godot twins stay out as their comments say.
    /// Both UZDoom games stay in the catalog for their e2e first-window cases.
    #[test]
    fn the_no_account_bench_suite_is_vkquake_godot_on_vulkan_and_xonotic() {
        let c = catalog();
        let suite: Vec<&TestGame> = c
            .testgames
            .games
            .iter()
            .filter(|g| g.suites.iter().any(|s| s == "no-account"))
            .collect();
        assert_eq!(
            suite.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            ["vkquake-librequake", "godot-benchmarks-vulkan", "xonotic"]
        );
        for g in &suite {
            assert!(g.benchmark.is_some(), "{} has no benchmark", g.id);
        }
        for id in ["uzdoom-freedoom-opengl", "uzdoom-freedoom-vulkan"] {
            assert!(game(c, id).unwrap().suites.is_empty(), "{id}");
        }
    }

    #[test]
    fn the_first_tree_is_the_root_and_a_wrapper_folder_is_dropped_from_the_others() {
        let t = tempfile::tempdir().unwrap();
        let c = catalog();
        let g = game(c, "vkquake-librequake").unwrap();
        let refs = artifacts(c, g).unwrap();
        let vk = tree(
            t.path(),
            "vk",
            &[("vkQuake.exe", b"MZ"), ("SDL3.dll", b"MZ")],
        );
        let lq = tree(
            t.path(),
            "lq",
            &[
                ("lite/id1/pak0.pak", b"PACK"),
                ("lite/id1/music/t.ogg", b"o"),
            ],
        );
        let trees = [(refs[0].clone(), vk), (refs[1].clone(), lq)];
        let of = |r: &ArtifactRef| trees.iter().find(|(x, _)| x == r).map(|(_, p)| p.clone());
        let dest = library_dir(&t.path().join("data"), g);
        let a = assemble(c, g, &of, &dest).unwrap();
        assert!(!a.reused);
        assert_eq!(a.exe, dest.join("vkQuake.exe"));
        assert!(dest.join("id1/pak0.pak").is_file());
        assert!(dest.join("id1/music/t.ogg").is_file());
        assert!(!dest.join("lite").exists());
        assert!(!dest.join("receipt.toml").exists() && !dest.join("tree.sha256").exists());
        // Writable: the game writes next to itself.
        let mode = std::fs::metadata(dest.join("id1"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o200, 0);
        std::fs::write(dest.join("id1/config.cfg"), b"bind w +forward").unwrap();
        // The same artifacts again: kept, with what the game wrote.
        let b = assemble(c, g, &of, &dest).unwrap();
        assert!(b.reused);
        assert!(dest.join("id1/config.cfg").is_file());
        // A directory from other bytes is replaced.
        std::fs::write(dest.join(MARKER), b"# other").unwrap();
        let d = assemble(c, g, &of, &dest).unwrap();
        assert!(!d.reused);
        assert!(!dest.join("id1/config.cfg").exists());
        let leftovers: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "no staging left: {leftovers:?}");
    }

    /// What Godot 4.7.2 printed under Sikarugir 11.0 with MoltenVK 1.4.2 (2026-11-03, the WP-3.6
    /// exploration run; trimmed).
    const VULKAN_LOG: &str = "[mvk-info] Created VkInstance for Vulkan version 1.2.357\n\
        Vulkan 1.2.357 - Forward+ - Using Device #0: Apple - Apple M4 Max\n\
        Running benchmark 1 of 1: rendering/culling/basic_cull\n";
    const D3D12_LOG: &str = "D3D12 11_0 - Forward+ - Using Device #0: Apple - Apple M4 Max\n\
        ERROR: Create(Graphics)PipelineState failed with error 0x80004005.\n\
        ERROR: No render pipeline was set before attempting to draw.\n\
        ERROR: No render pipeline was set before attempting to draw.\n";
    const RESULTS: &str = r#"{"benchmarks":[{"category":"Rendering > Culling","name":"Basic Cull","results":{"render_cpu":0.9054,"render_gpu":3.374,"time":1.033}}],"engine":{"version":"v4.7.2.stable.official","version_hash":"ed1daf0b"},"system":{"cpu_architecture":"x86_64","os":"Windows"}}"#;
    const BROKEN: &str = r#"{"benchmarks":[{"category":"Rendering > Culling","name":"Basic Cull","results":{"render_cpu":3.807,"render_gpu":1111000000000.0,"time":1.058}}],"engine":{"version":"v4.7.2.stable.official"}}"#;

    #[test]
    fn godot_output_is_read_back() {
        let r = godot_results(RESULTS).unwrap();
        assert_eq!(r.engine_version, "v4.7.2.stable.official");
        assert_eq!(r.benchmarks.len(), 1);
        let b = &r.benchmarks[0];
        assert_eq!(
            (b.category.as_str(), b.name.as_str()),
            ("Rendering > Culling", "Basic Cull")
        );
        assert_eq!(b.render_gpu_ms, Some(3.374));
        assert!(b.gpu_time_plausible());
        assert!(!godot_results(BROKEN).unwrap().benchmarks[0].gpu_time_plausible());
        assert!(godot_results("{}").is_err() && godot_results("nope").is_err());
        let v = godot_device(VULKAN_LOG).unwrap();
        assert_eq!(v.driver, "vulkan");
        assert!(v.line.ends_with("Apple M4 Max"));
        assert_eq!(godot_device(D3D12_LOG).unwrap().driver, "d3d12");
        assert_eq!(godot_device("Vulkan loader only\n"), None);
        assert_eq!(godot_refused_draws(D3D12_LOG), 2);
        assert_eq!(godot_refused_draws(VULKAN_LOG), 0);
    }

    /// The Godot suite case holds `basic_cull` for 20 s (decision 15 (a)) with one added script
    /// that extends godot-benchmarks' culling scenes, in our own `wintomac/` folder (no archive
    /// has one), and its include glob names that script's `basic_cull` as godot-benchmarks names
    /// a test: `<path under benchmarks/ without .gd>/<method without benchmark_>`. No other game
    /// adds files, and the windowed e2e cases keep the 5 s scene the suite case had.
    #[test]
    fn the_godot_suite_case_adds_its_20_s_scene_in_a_folder_of_its_own() {
        let c = catalog();
        for g in &c.testgames.games {
            let files = added_files(g);
            check_added(files).unwrap();
            for f in files {
                assert!(
                    f.path.as_str().split('/').any(|p| p == "wintomac"),
                    "{}: {} is not in a wintomac/ folder",
                    g.id,
                    f.path
                );
            }
            if g.id != "godot-benchmarks-vulkan" {
                assert!(files.is_empty(), "{}", g.id);
            }
        }
        let g = game(c, "godot-benchmarks-vulkan").unwrap();
        let b = g.benchmark.as_ref().unwrap();
        let [f] = b.files.as_slice() else {
            panic!("{:?}", b.files)
        };
        assert_eq!(f.path.as_str(), "benchmarks/wintomac/basic_cull_20s.gd");
        assert_eq!(
            f.text,
            "extends \"res://benchmarks/rendering/culling.gd\"\n\nfunc _init() -> void:\n\tsuper()\n\tbenchmark_time = 20e6\n"
        );
        let category = f
            .path
            .as_str()
            .strip_prefix("benchmarks/")
            .and_then(|p| p.strip_suffix(".gd"))
            .unwrap();
        let include = format!("--include-benchmarks={category}/basic_cull");
        assert_eq!(
            b.args,
            [
                "--",
                "--run-benchmarks",
                include.as_str(),
                "--save-json=benchmark.json"
            ]
        );
        assert_eq!((b.min_frames, b.timeout_s), (600, 240));
        // The 5 s scene the suite case had, and the D3D12 twin still has.
        let d3d12 = game(c, "godot-benchmarks-d3d12").unwrap();
        assert_eq!(d3d12.benchmark.as_ref().unwrap().args, GODOT_BASIC_CULL_5S);
    }

    /// The Godot game with `files` in place of its benchmark's.
    fn godot_with(files: &[(&str, &str)]) -> TestGame {
        let mut g = game(catalog(), "godot-benchmarks-vulkan").unwrap().clone();
        g.benchmark.as_mut().unwrap().files = files
            .iter()
            .map(|(p, t)| BenchFile {
                path: wtm_model::RelPath::new(*p).unwrap(),
                text: (*t).to_owned(),
            })
            .collect();
        g
    }

    /// Godot's two store trees: the engine, and the project in its wrapper folder.
    fn godot_trees(root: &Path) -> impl Fn(&ArtifactRef) -> Option<PathBuf> + use<> {
        let refs = artifacts(
            catalog(),
            game(catalog(), "godot-benchmarks-vulkan").unwrap(),
        )
        .unwrap();
        let godot = tree(root, "godot", &[("Godot_v4.7.2-stable_win64.exe", b"MZ")]);
        let bench = tree(
            root,
            "bench",
            &[
                ("godot-benchmarks-x/project.godot", b"p"),
                ("godot-benchmarks-x/benchmarks/rendering/culling.gd", b"c"),
            ],
        );
        let r0 = refs[0].clone();
        move |r: &ArtifactRef| {
            Some(if *r == r0 {
                godot.clone()
            } else {
                bench.clone()
            })
        }
    }

    /// A benchmark's added files are in the directory, in folders of their own where needed;
    /// they are part of the marker, so the same files reuse the directory and a changed text
    /// builds it again. A game without added files keeps the marker it had before them.
    #[test]
    fn added_files_are_written_and_part_of_the_marker() {
        let t = tempfile::tempdir().unwrap();
        let c = catalog();
        let of = godot_trees(t.path());
        let script = "benchmarks/wintomac/basic_cull_20s.gd";
        let g = godot_with(&[(script, "extends x\n"), ("wintomac.txt", "a")]);
        let dest = library_dir(&t.path().join("data"), &g);
        let a = assemble(c, &g, &of, &dest).unwrap();
        assert!(!a.reused);
        assert_eq!(
            std::fs::read_to_string(dest.join(script)).unwrap(),
            "extends x\n"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("wintomac.txt")).unwrap(),
            "a"
        );
        assert!(dest.join("benchmarks/rendering/culling.gd").is_file());
        let marker: toml::Value =
            toml::from_str(&std::fs::read_to_string(dest.join(MARKER)).unwrap()).unwrap();
        let listed: Vec<(&str, &str)> = marker["file"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap(), f["text"].as_str().unwrap()))
            .collect();
        assert_eq!(listed, [(script, "extends x\n"), ("wintomac.txt", "a")]);
        // What Godot's import writes there survives a reuse.
        std::fs::write(
            dest.join("benchmarks/wintomac/basic_cull_20s.gd.uid"),
            b"uid",
        )
        .unwrap();
        let b = assemble(c, &g, &of, &dest).unwrap();
        assert!(b.reused);
        assert!(
            dest.join("benchmarks/wintomac/basic_cull_20s.gd.uid")
                .is_file()
        );
        // An added file removed or edited by hand: built again, with the file back.
        for gone in [None, Some("extends z\n")] {
            match gone {
                None => std::fs::remove_file(dest.join(script)).unwrap(),
                Some(t) => std::fs::write(dest.join(script), t).unwrap(),
            }
            let r = assemble(c, &g, &of, &dest).unwrap();
            assert!(!r.reused, "{gone:?}");
            assert_eq!(
                std::fs::read_to_string(dest.join(script)).unwrap(),
                "extends x\n"
            );
        }
        std::fs::write(
            dest.join("benchmarks/wintomac/basic_cull_20s.gd.uid"),
            b"uid",
        )
        .unwrap();
        assert!(assemble(c, &g, &of, &dest).unwrap().reused);
        // Another text: built again, with the new text.
        let g2 = godot_with(&[(script, "extends y\n"), ("wintomac.txt", "a")]);
        let d = assemble(c, &g2, &of, &dest).unwrap();
        assert!(!d.reused);
        assert_eq!(
            std::fs::read_to_string(dest.join(script)).unwrap(),
            "extends y\n"
        );
        assert!(
            !dest
                .join("benchmarks/wintomac/basic_cull_20s.gd.uid")
                .exists()
        );
        // Without the files: built again, and the marker is the one games without files had.
        let none = godot_with(&[]);
        let e = assemble(c, &none, &of, &dest).unwrap();
        assert!(!e.reused);
        assert!(!dest.join(script).exists());
        let marker = std::fs::read_to_string(dest.join(MARKER)).unwrap();
        assert!(!marker.contains("[[file]]"), "{marker}");
        assert_eq!(marker, marker_text(&artifacts(c, &none).unwrap(), &[]));
        assert!(marker.ends_with(&format!(
            "sha256 = \"{}\"\n",
            artifacts(c, &none).unwrap()[1].sha256.to_hex()
        )));
    }

    /// An added file must add something new: a path listed twice, one an archive's tree has,
    /// one under a symlink of a tree or under a file is refused, and nothing is left behind
    /// (no directory, no staging folder, the tree the symlink points into untouched).
    #[test]
    fn an_added_file_that_adds_nothing_new_is_refused_and_leaves_nothing() {
        let t = tempfile::tempdir().unwrap();
        let c = catalog();
        let outside = t.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let refs = artifacts(c, game(c, "godot-benchmarks-vulkan").unwrap()).unwrap();
        let godot = tree(
            t.path(),
            "godot",
            &[("Godot_v4.7.2-stable_win64.exe", b"MZ")],
        );
        let bench = t.path().join("bench");
        std::fs::create_dir_all(bench.join("w/benchmarks")).unwrap();
        std::fs::write(bench.join("w/project.godot"), b"p").unwrap();
        std::os::unix::fs::symlink(&outside, bench.join("w/benchmarks/link")).unwrap();
        wtm_store::fsutil::make_read_only(&bench, true).unwrap();
        let r0 = refs[0].clone();
        let of = move |r: &ArtifactRef| {
            Some(if *r == r0 {
                godot.clone()
            } else {
                bench.clone()
            })
        };
        let data = t.path().join("data");
        for (files, why) in [
            (
                &[("wintomac/a.gd", "1"), ("wintomac/a.gd", "2")][..],
                "is listed twice",
            ),
            (
                &[("project.godot", "x")][..],
                "is already in an archive's tree",
            ),
            (
                &[("benchmarks/link/wintomac.gd", "x")][..],
                "is under a symlink",
            ),
            (&[("project.godot/wintomac.gd", "x")][..], "is under a file"),
        ] {
            let g = godot_with(files);
            let dest = library_dir(&data, &g);
            let e = assemble(c, &g, &of, &dest).unwrap_err();
            assert!(
                matches!(e, TestGameError::AddedFile { why: w, .. } if w == why),
                "{files:?}: {e}"
            );
            assert!(!dest.exists(), "{files:?}");
            let left: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
                .map(|d| d.flatten().map(|e| e.file_name()).collect())
                .unwrap_or_default();
            assert!(left.is_empty(), "{files:?}: {left:?}");
        }
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[test]
    fn a_missing_artifact_a_clash_or_a_missing_entry_is_an_error_and_leaves_nothing() {
        let t = tempfile::tempdir().unwrap();
        let c = catalog();
        let g = game(c, "godot-benchmarks-vulkan").unwrap();
        let refs = artifacts(c, g).unwrap();
        let dest = library_dir(&t.path().join("data"), g);
        let e = assemble(c, g, &|_| None, &dest).unwrap_err();
        assert!(
            matches!(e, TestGameError::NotInstalled(ref id) if *id == refs[0].id),
            "{e}"
        );
        let godot = tree(
            t.path(),
            "godot",
            &[
                ("Godot_v4.7.2-stable_win64.exe", b"MZ"),
                ("project.godot", b"a"),
            ],
        );
        let bench = tree(
            t.path(),
            "bench",
            &[("godot-benchmarks-x/project.godot", b"b")],
        );
        let (g0, b0) = (godot.clone(), bench.clone());
        let r0 = refs[0].clone();
        let of = move |r: &ArtifactRef| Some(if *r == r0 { g0.clone() } else { b0.clone() });
        let e = assemble(c, g, &of, &dest).unwrap_err();
        assert!(matches!(e, TestGameError::Conflict { .. }), "{e}");
        assert!(!dest.exists());
        let noexe = tree(t.path(), "noexe", &[("Godot.exe", b"MZ")]);
        let r0 = refs[0].clone();
        let of = move |r: &ArtifactRef| {
            Some(if *r == r0 {
                noexe.clone()
            } else {
                bench.clone()
            })
        };
        let e = assemble(c, g, &of, &dest).unwrap_err();
        assert!(matches!(e, TestGameError::NoEntry(_)), "{e}");
        assert!(!dest.exists());
        let entries: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .flatten()
            .collect();
        assert!(entries.is_empty(), "no staging left");
    }
}
