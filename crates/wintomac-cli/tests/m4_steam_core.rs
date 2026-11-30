//! WP-4.6 on the product core, through the CLI's own entry point (M4 contracts C6, C10, E4–E6,
//! E13, H1, H5): the fixture data root's counts that MILESTONES WP-4.6's accept lines read,
//! `steam install --library`, the refusals of `steam open` and `steam install`, and
//! `steam status`'s `library_folders=`.
//!
//! Owner: WP-4.6 (MILESTONES "M4 Wave 0", the G3 table). The `FakeCore` snapshots of the same
//! commands stay in Core's `commands.rs`.
//!
//! Nothing here starts a download, reads the Keychain or opens an app: every case ends before the
//! install job starts, and these cores are built without the product's `LinuxRunner` seam
//! (`CoreConfig::at`), so a Mac-native or Linux-only `steam open` sees a Mac with no handler and
//! opens nothing (`launched=false`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use wintomac_cli::{CliOutput, RunOptions, run_args};
use wintomac_core::{Core, CoreApi, CoreConfig};

/// `crates/wtm-steam/tests/fixtures/m4-library-root`.
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../wtm-steam/tests/fixtures/m4-library-root")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("mkdir");
    for e in std::fs::read_dir(from).expect("read_dir") {
        let e = e.expect("entry");
        let dest = to.join(e.file_name());
        if e.file_type().expect("type").is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), &dest).expect("copy");
        }
    }
}

/// A copy of the fixture root (the accept lines copy it into `target/scratch` the same way).
fn fixture_root(tmp: &Path) -> PathBuf {
    let data = std::fs::canonicalize(tmp)
        .expect("canonicalize")
        .join("data");
    copy_dir(&fixture(), &data);
    data
}

async fn on(core: &Arc<dyn CoreApi>, args: &[&str]) -> CliOutput {
    let argv = std::iter::once("jmac").chain(args.iter().copied());
    let out = run_args(argv, core.clone(), RunOptions::default()).await;
    let problems = out.report.problems();
    assert!(problems.is_empty(), "{problems:?}\n{}", out.stdout);
    out
}

fn value(out: &CliOutput, key: &str) -> Option<String> {
    out.stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")).map(str::to_owned))
}

/// The accept lines of MILESTONES WP-4.6 (contracts H1), on the product core: 2 Linux-only
/// titles (one whose Mac build is 32-bit only) and 1 that needs a launcher (PICS's
/// `link2ea://` entry); a Ubisoft Connect Services title is not counted.
#[tokio::test]
async fn steam_library_counts_the_fixture_roots_linux_only_and_launcher_titles() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = fixture_root(tmp.path());
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&data)));

    let out = on(
        &core,
        &["steam", "library", "--count", "--filter", "linux-only"],
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "count").as_deref(), Some("2"), "{}", out.stdout);
    let out = on(
        &core,
        &["steam", "library", "--count", "--filter", "needs-launcher"],
    )
    .await;
    assert_eq!(value(&out, "count").as_deref(), Some("1"), "{}", out.stdout);
    let out = on(
        &core,
        &["steam", "library", "--count", "--filter", "mac-native"],
    )
    .await;
    assert_eq!(value(&out, "count").as_deref(), Some("1"), "{}", out.stdout);

    let out = on(&core, &["steam", "library"]).await;
    assert_eq!(value(&out, "count").as_deref(), Some("6"));
    let row = |appid: &str| {
        let i = (0..6)
            .find(|i| value(&out, &format!("app[{i}].appid")).as_deref() == Some(appid))
            .expect("listed");
        (
            value(&out, &format!("app[{i}].class")),
            value(&out, &format!("app[{i}].launcher")),
        )
    };
    assert_eq!(row("3000001"), (Some("linux".into()), None));
    assert_eq!(
        row("3000002"),
        (Some("linux".into()), None),
        "a 32-bit Mac build"
    );
    assert_eq!(
        row("3000003"),
        (Some("windows".into()), Some("ea-app".into()))
    );
    assert_eq!(row("3000005"), (Some("macos".into()), None));
    assert_eq!(
        row("3000006"),
        (Some("windows".into()), None),
        "Ubisoft Connect Services"
    );

    // The app's library tiles and its "Needs launcher" chip say the same for owned titles that
    // are not installed (WP-4.6 request 4, wired by Core at its merge).
    let page = core
        .games_list(wintomac_core::api::GameQuery {
            filters: vec![wintomac_core::api::LibraryFilter::NeedsLauncher],
            ..Default::default()
        })
        .await
        .expect("games_list");
    let ids: Vec<String> = page.games.iter().map(|g| g.id.to_string()).collect();
    assert_eq!(ids, ["steam:3000003"], "{page:?}");
    assert_eq!(page.games[0].launcher.as_deref(), Some("ea-app"));
}

/// `steam install` refuses before any job starts: a Mac-native title whose user chose its Mac
/// build (WP-4.3's stored layer; the message names the line that undoes it), an unknown
/// `--library`, a folder that is not connected. (With no choice a Mac-native title would start a
/// real download here, so that case is not run; with `source = "windows"` it classes Windows.)
#[tokio::test]
async fn steam_install_refusals_come_before_the_job() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = fixture_root(tmp.path());
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&data)));

    let overrides = data.join("games/steam-3000005/overrides.toml");
    std::fs::create_dir_all(overrides.parent().expect("parent")).expect("mkdir");
    let class_of = async |core: &Arc<dyn CoreApi>| {
        let out = on(core, &["steam", "library"]).await;
        (0..6)
            .find(|i| value(&out, &format!("app[{i}].appid")).as_deref() == Some("3000005"))
            .and_then(|i| value(&out, &format!("app[{i}].class")))
    };
    std::fs::write(&overrides, "schema = 1\nsource = \"windows\"\n").expect("write");
    assert_eq!(
        class_of(&core).await.as_deref(),
        Some("windows"),
        "the user's source"
    );
    std::fs::write(&overrides, "schema = 1\nsource = \"macos\"\n").expect("write");
    assert_eq!(class_of(&core).await.as_deref(), Some("macos"));
    let out = on(&core, &["steam", "install", "3000005"]).await;
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "error").as_deref(), Some("conflict"));
    assert!(
        out.stderr.contains("steam open 3000005") && out.stderr.contains("overrides.toml"),
        "{}",
        out.stderr
    );
    assert!(!data.join("steam/installs/3000005.json").exists());
    std::fs::remove_file(&overrides).expect("rm");

    let out = on(&core, &["steam", "install", "3000004", "--library", "lf-9"]).await;
    assert_eq!(
        value(&out, "error").as_deref(),
        Some("not_found"),
        "{}",
        out.stdout
    );

    let ext = std::fs::canonicalize(tmp.path())
        .expect("canonicalize")
        .join("Games");
    std::fs::create_dir_all(&ext).expect("mkdir");
    let out = on(
        &core,
        &["library-folder", "add", ext.to_str().expect("utf-8")],
    )
    .await;
    assert_eq!(
        value(&out, "library_folder").as_deref(),
        Some("lf-2"),
        "{}{}",
        out.stdout,
        out.stderr
    );
    let out = on(&core, &["steam", "status"]).await;
    assert_eq!(value(&out, "library_folders").as_deref(), Some("2"));

    std::fs::remove_dir_all(&ext).expect("rm");
    let out = on(&core, &["steam", "install", "3000004", "--library", "lf-2"]).await;
    assert_eq!(
        value(&out, "error").as_deref(),
        Some("conflict"),
        "{}",
        out.stdout
    );
    assert!(out.stderr.contains("not connected"), "{}", out.stderr);
    assert!(
        !data.join("steam/installs/3000004.json").exists(),
        "no install record before the refusal"
    );
}

/// `steam open` hands off only Mac-native and Linux-only titles: a Windows title is
/// `unsupported` (cli.md E6), a title with no known platform `not_found`; exit 1. On a core
/// without the product's hand-off the handlers are missing and nothing opens: `install-handler`,
/// `launched=false`, exit 1.
#[tokio::test]
async fn steam_open_refuses_titles_that_play_here_or_are_unknown() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = fixture_root(tmp.path());
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&data)));
    let out = on(&core, &["steam", "open", "3000004"]).await;
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "error").as_deref(), Some("unsupported"));
    let out = on(&core, &["steam", "open", "588430"]).await;
    assert_eq!(value(&out, "error").as_deref(), Some("not_found"));
    for (appid, handler) in [("3000001", "steamac"), ("3000005", "native-steam")] {
        let out = on(&core, &["steam", "open", appid]).await;
        assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
        assert_eq!(
            value(&out, "handler").as_deref(),
            Some(handler),
            "{}",
            out.stdout
        );
        assert_eq!(value(&out, "action").as_deref(), Some("install-handler"));
        assert_eq!(value(&out, "launched").as_deref(), Some("false"));
    }
}

/// `steam adopt` needs a sign-in (it reads PICS and starts verifications) and refuses before
/// WP-4.10's `register_in_place` writes `steam/libraries.toml`: exit 4, nothing written.
#[tokio::test]
async fn steam_adopt_without_a_sign_in_writes_nothing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(tmp.path())));
    let out = on(&core, &["steam", "adopt", "/Volumes/Games/SteamLibrary"]).await;
    assert_eq!(out.code, 4, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "error").as_deref(), Some("needs_user_action"));
    assert_eq!(
        std::fs::read_dir(tmp.path()).expect("read_dir").count(),
        0,
        "steam adopt wrote into the data root"
    );
}

/// A fully installed app manifest of `appid` in `steamapps`, with `common/<dir>/Game.exe`.
fn acf(steamapps: &Path, appid: u32, dir: &str) {
    std::fs::create_dir_all(steamapps.join("common").join(dir)).expect("mkdir");
    std::fs::write(steamapps.join("common").join(dir).join("Game.exe"), b"MZ").expect("exe");
    std::fs::write(
        steamapps.join(format!("appmanifest_{appid}.acf")),
        format!(
            "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"Fixture\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"{dir}\"\n\t\"SizeOnDisk\"\t\t\"2\"\n}}\n"
        ),
    )
    .expect("acf");
}

/// Points the fixture's install record of 3000006 at the library folder `folder`.
fn record_in(data: &Path, folder: &str) {
    let p = data.join("steam/installs/3000006.json");
    let mut r: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&p).expect("read")).expect("json");
    r["library"] = serde_json::Value::from(folder);
    std::fs::write(&p, serde_json::to_vec_pretty(&r).expect("json")).expect("write");
}

/// Decision 28 on the command line: with its disk unplugged (an empty directory at the mount
/// point), a title whose only copy is on `lf-2` prints `app_<id>=absent` plus `away_<id>=lf-2`,
/// `game list` says `not_installed`, and `game explain` answers `error=not_found` (not installed
/// here: connect its disk, or install it again). Back, with a copy installed in the default folder
/// meanwhile: `installed` plus `extra_<id>=lf-2`; `steam uninstall <id> --library lf-2
/// --delete-files` removes only that copy and the title stays installed.
#[tokio::test]
async fn steam_status_names_the_unplugged_folder_and_the_extra_copy() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = fixture_root(tmp.path());
    let core: Arc<dyn CoreApi> = Arc::new(Core::new(CoreConfig::at(&data)));
    let ext = std::fs::canonicalize(tmp.path())
        .expect("canonicalize")
        .join("Games");
    std::fs::create_dir_all(&ext).expect("mkdir");
    let out = on(
        &core,
        &["library-folder", "add", ext.to_str().expect("utf-8")],
    )
    .await;
    assert_eq!(value(&out, "library_folder").as_deref(), Some("lf-2"));
    let lf2 = ext.join("SteamLibrary/steamapps");
    acf(&lf2, 3000006, "FixtureUbisoft");
    record_in(&data, "lf-2");
    let out = on(&core, &["steam", "status"]).await;
    assert_eq!(value(&out, "app_3000006").as_deref(), Some("installed"));
    assert_eq!(value(&out, "away_3000006"), None);

    // Unplugged.
    let parked = ext.with_extension("away");
    std::fs::rename(&ext, &parked).expect("rename");
    std::fs::create_dir_all(&ext).expect("mkdir");
    let out = on(&core, &["steam", "status"]).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "app_3000006").as_deref(), Some("absent"));
    assert_eq!(value(&out, "away_3000006").as_deref(), Some("lf-2"));
    assert_eq!(value(&out, "extra_3000006"), None);
    let out = on(&core, &["game", "list"]).await;
    let n: usize = value(&out, "count").expect("count").parse().expect("n");
    let i = (0..n)
        .find(|i| value(&out, &format!("game[{i}].id")).as_deref() == Some("steam:3000006"))
        .expect("listed");
    assert_eq!(
        value(&out, &format!("game[{i}].state")).as_deref(),
        Some("not_installed")
    );
    let out = on(&core, &["game", "explain", "steam:3000006"]).await;
    assert_eq!(value(&out, "error").as_deref(), Some("not_found"));
    assert!(
        out.stderr.contains("connect its disk, or install it again"),
        "{}",
        out.stderr
    );
    assert_eq!(std::fs::read_dir(&ext).expect("read_dir").count(), 0);

    // A copy installed in the default folder meanwhile (the record names it), then back.
    acf(
        &data.join("steam/library/SteamLibrary/steamapps"),
        3000006,
        "FixtureUbisoft",
    );
    record_in(&data, "default");
    std::fs::remove_dir(&ext).expect("rmdir");
    std::fs::rename(&parked, &ext).expect("rename");
    let out = on(&core, &["steam", "status"]).await;
    assert_eq!(value(&out, "app_3000006").as_deref(), Some("installed"));
    assert_eq!(value(&out, "away_3000006"), None);
    assert_eq!(value(&out, "extra_3000006").as_deref(), Some("lf-2"));
    let out = on(
        &core,
        &[
            "steam",
            "uninstall",
            "3000006",
            "--library",
            "lf-2",
            "--delete-files",
        ],
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(value(&out, "app_3000006").as_deref(), Some("installed"));
    assert_eq!(value(&out, "removed_from").as_deref(), Some("lf-2"));
    assert_eq!(value(&out, "library").as_deref(), Some("default"));
    assert_eq!(value(&out, "deleted_files").as_deref(), Some("true"));
    assert!(!lf2.join("appmanifest_3000006.acf").exists());
    assert!(!lf2.join("common/FixtureUbisoft").exists());
    assert!(
        data.join("steam/library/SteamLibrary/steamapps/common/FixtureUbisoft/Game.exe")
            .is_file()
    );
    let out = on(&core, &["steam", "status"]).await;
    assert_eq!(value(&out, "extra_3000006"), None);
    let out = on(
        &core,
        &["steam", "uninstall", "3000006", "--library", "default"],
    )
    .await;
    assert_eq!(
        value(&out, "error").as_deref(),
        Some("conflict"),
        "the copy that plays: {}",
        out.stdout
    );
}
