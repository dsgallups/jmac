//! The stub/CLI compatibility harness (ARCHITECTURE §15.5 "Version skew", §22 R28; WP-3.8 task 4).
//!
//! Every shipped stub is archived as `tests/fixtures/stubs/<ver>/`: its reader (a frozen copy of
//! `src/reader.rs`, which is self-contained for exactly this) and the `launch.toml` files its
//! exporter wrote. This harness compiles each archived reader as a module and runs it against
//! the **current** writer, the code `export-prepare` emits with:
//!
//! 1. for many exec specs, what the archived stub would do with the current CLI's output equals
//!    what the CLI meant (`probe` against the spec), at the version they negotiate;
//! 2. when the CLI no longer emits anything the stub reads, the stub says "Re-export this game in
//!    wintomac" (the version-0 envelope is understood by every archived reader);
//! 3. the current reader still reads every archived `launch.toml` (the app and the CLI read the
//!    bundles of old exports);
//! 4. every archived directory is registered here, so archiving a stub without wiring it fails.
//!
//! The current reader (`src/reader.rs`) runs as one more stub: the one under development.
//! `cargo xtask release` refuses to ship a reader that no archive matches (WP-3.8).
//!
//! **Archiving a stub** (at a release, `cargo xtask release --archive-stub`): copy
//! `src/reader.rs` and `tests/fixtures/current/launch-*.toml` into `tests/fixtures/stubs/<ver>/`,
//! then add one `#[path]` module and one row to [`ARCHIVED`] below.

use proptest::prelude::*;
use std::path::{Path, PathBuf};
use wtm_launchspec::{
    ExecSpec, LaunchMode, LaunchToml, Linked, Skew, Target, cli_emits, emit, negotiate,
    read_launch_toml, render_launch_toml, render_no_spec,
};

#[path = "fixtures/stubs/0.1.0/reader.rs"]
#[allow(dead_code)]
mod stub_0_1_0;

/// `probe(text, reads, bundle, home)` of one stub reader.
type Probe = fn(&str, &[u32], &str, &str) -> Vec<(String, String)>;

/// One archived (or the current) stub.
struct Stub {
    /// The directory under `tests/fixtures/stubs/` (`"current"` for `src/reader.rs`).
    name: &'static str,
    reads: &'static [u32],
    probe: Probe,
}

/// Every archived stub, oldest first.
const ARCHIVED: &[Stub] = &[Stub {
    name: "0.1.0",
    reads: stub_0_1_0::STUB_READS,
    probe: stub_0_1_0::probe,
}];

/// The archived stubs plus the one under development.
fn stubs() -> Vec<&'static Stub> {
    static CURRENT: Stub = Stub {
        name: "current",
        reads: wtm_launchspec::STUB_READS,
        probe: wtm_launchspec::probe,
    };
    ARCHIVED.iter().chain(std::iter::once(&CURRENT)).collect()
}

const BUNDLE: &str = "/Users/u/Applications/wintomac Games/Fallout Shelter.app";
const HOME: &str = "/Users/u";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn kv(k: &str, v: &str) -> (String, String) {
    (k.to_owned(), v.to_owned())
}

/// What a stub must do with `spec` emitted at `version`: the expanded spec, flattened the way
/// every reader's `probe` flattens it. One arm per version the CLI has ever emitted.
fn expected(spec: &ExecSpec, version: u32) -> Vec<(String, String)> {
    let x = |s: &str| wtm_launchspec::expand(s, BUNDLE, HOME);
    match version {
        1 => {
            let mut out = vec![kv("action", "exec"), kv("exe", &x(&spec.exe))];
            for (i, a) in spec.args.iter().enumerate() {
                out.push((format!("arg[{i}]"), x(a)));
            }
            out.push(kv("cwd", &x(&spec.cwd)));
            for (k, v) in &spec.env {
                out.push((format!("env.{k}"), x(v)));
            }
            out.push(kv("launch", spec.launch.key()));
            if let Some(w) = &spec.wineserver {
                out.push(kv("wineserver", &x(w)));
            }
            if let Some(l) = &spec.log_dir {
                out.push(kv("log_dir", &x(l)));
            }
            out
        }
        v => panic!("no expectation for launchspec_version {v}: add an arm when the CLI emits it"),
    }
}

/// What a stub shows when the two sides share no version.
fn expected_skew(skew: Skew) -> Vec<(String, String)> {
    let action = match skew {
        Skew::StubTooOld => "reexport",
        Skew::CliTooOld => "update",
    };
    vec![kv("action", action), kv("message", skew.message())]
}

/// Runs `stub` against the current emitter for `spec`.
fn check(stub: &Stub, spec: &ExecSpec) {
    let out = emit(spec, stub.reads);
    let got = (stub.probe)(&out.text, stub.reads, BUNDLE, HOME);
    let want = match (out.skew, negotiate(stub.reads, cli_emits())) {
        (None, Ok(v)) => {
            assert_eq!(out.version, v, "stub {}", stub.name);
            expected(spec, v)
        }
        (Some(skew), Err(n)) => {
            assert_eq!(skew, n, "stub {}", stub.name);
            expected_skew(skew)
        }
        (skew, n) => panic!(
            "stub {}: emitted {skew:?} but negotiation says {n:?}",
            stub.name
        ),
    };
    assert_eq!(got, want, "stub {} on\n{}", stub.name, out.text);
}

/// A spec like the one `export-prepare` writes for Fallout Shelter (§15.5, Appendix A).
fn fallout_shelter() -> ExecSpec {
    ExecSpec {
        exe: "${BUNDLE}/Contents/MacOS/wine".into(),
        args: vec![r"S:\steamapps\common\Fallout Shelter\FalloutShelter.exe".into()],
        cwd: "/Users/u/Library/Application Support/wintomac/steam/library/steamapps/common/Fallout Shelter".into(),
        env: vec![
            ("HOME".into(), "${HOME}".into()),
            ("PATH".into(), "/rt/bin:/usr/bin:/bin:/usr/sbin:/sbin".into()),
            ("WINEPREFIX".into(), "/Users/u/Library/Application Support/wintomac/prefixes/steam-local-67e29fb3/pfx".into()),
            ("WINEDLLOVERRIDES".into(), "winemenubuilder.exe=d;winedbg.exe=d;d3d11,dxgi=n,b".into()),
            ("WINEMSYNC".into(), "1".into()),
            ("DYLD_FALLBACK_LIBRARY_PATH".into(), "/rt/wine/lib:/usr/lib".into()),
            ("SteamAppId".into(), "588430".into()),
        ],
        launch: LaunchMode::Exec,
        wineserver: Some("/rt/bin/wineserver".into()),
        log_dir: Some("${HOME}/Library/Application Support/wintomac-exports/io.github.dsgallups.wintomac.game.fallout-shelter/logs".into()),
    }
}

fn sample_linked() -> LaunchToml {
    LaunchToml {
        launchspec_version: wtm_launchspec::LAUNCH_TOML_VERSION,
        stub_reads: wtm_launchspec::STUB_READS.to_vec(),
        target: Target::Linked(Linked {
            game_id: "steam:588430".into(),
            cli: "/Users/u/Library/Application Support/wintomac/bin/wintomac-cli".into(),
            data_root: None,
        }),
    }
}

fn sample_frozen() -> LaunchToml {
    let mut spec = fallout_shelter();
    spec.args = vec![r"D:\redeclipse.exe".into(), "-glserr".into()];
    spec.cwd = "${HOME}/Library/Application Support/wintomac-exports/io.github.dsgallups.wintomac.game.red-eclipse-2/prefix/drive_c".into();
    spec.wineserver = Some("${BUNDLE}/Contents/Resources/wine/bin/wineserver".into());
    spec.log_dir = Some("${HOME}/Library/Application Support/wintomac-exports/io.github.dsgallups.wintomac.game.red-eclipse-2/logs".into());
    LaunchToml {
        launchspec_version: wtm_launchspec::LAUNCH_TOML_VERSION,
        stub_reads: wtm_launchspec::STUB_READS.to_vec(),
        target: Target::Frozen(spec),
    }
}

#[test]
fn launchspec_compat_every_archived_stub_is_registered() {
    let mut dirs: Vec<String> = std::fs::read_dir(fixtures().join("stubs"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    let mut registered: Vec<String> = ARCHIVED.iter().map(|s| s.name.to_owned()).collect();
    registered.sort();
    assert_eq!(dirs, registered, "tests/fixtures/stubs/* vs ARCHIVED");
    for s in ARCHIVED {
        let dir = fixtures().join("stubs").join(s.name);
        for f in ["reader.rs", "launch-linked.toml", "launch-frozen.toml"] {
            assert!(dir.join(f).is_file(), "{}/{f} is missing", s.name);
        }
        assert!(!s.reads.is_empty(), "{} reads nothing", s.name);
    }
}

#[test]
fn launchspec_compat_archived_stubs_read_what_the_cli_emits_now() {
    for stub in stubs() {
        check(stub, &fallout_shelter());
        let mut spawn = fallout_shelter();
        spawn.launch = LaunchMode::Spawn;
        spawn.wineserver = None;
        spawn.log_dir = None;
        spawn.args.clear();
        spawn.env.clear();
        check(stub, &spawn);
    }
}

#[test]
fn launchspec_compat_a_stub_below_the_oldest_version_says_reexport() {
    for stub in stubs() {
        let newest = stub.reads.iter().copied().max().unwrap();
        // The CLI after it raised OLDEST_EMITTED past everything this stub reads.
        let skew = negotiate(stub.reads, newest + 1..=newest + 3).unwrap_err();
        assert_eq!(skew, Skew::StubTooOld);
        let got = (stub.probe)(&render_no_spec(skew, stub.reads), stub.reads, BUNDLE, HOME);
        assert_eq!(got, expected_skew(Skew::StubTooOld), "stub {}", stub.name);
        // And a CLI older than the stub.
        let oldest = stub.reads.iter().copied().min().unwrap();
        if oldest > 1 {
            let skew = negotiate(stub.reads, 1..=oldest - 1).unwrap_err();
            let got = (stub.probe)(&render_no_spec(skew, stub.reads), stub.reads, BUNDLE, HOME);
            assert_eq!(got, expected_skew(Skew::CliTooOld), "stub {}", stub.name);
        }
    }
}

#[test]
fn launchspec_compat_the_current_reader_reads_every_archived_launch_toml() {
    for s in ARCHIVED {
        let dir = fixtures().join("stubs").join(s.name);
        for (file, linked) in [("launch-linked.toml", true), ("launch-frozen.toml", false)] {
            let text = std::fs::read_to_string(dir.join(file)).unwrap();
            let l = read_launch_toml(&text).unwrap_or_else(|e| panic!("{}/{file}: {e}", s.name));
            assert_eq!(l.stub_reads, s.reads, "{}/{file}", s.name);
            assert_eq!(
                matches!(l.target, Target::Linked(_)),
                linked,
                "{}/{file}",
                s.name
            );
        }
    }
}

/// The current writer's `launch.toml` files are the golden ones (`WTM_BLESS=1` rewrites them);
/// archiving copies them next to the reader.
#[test]
fn launchspec_compat_the_current_writer_matches_its_golden_launch_files() {
    let dir = fixtures().join("current");
    for (file, l) in [
        ("launch-linked.toml", sample_linked()),
        ("launch-frozen.toml", sample_frozen()),
    ] {
        let text = render_launch_toml(&l);
        let path = dir.join(file);
        if std::env::var_os("WTM_BLESS").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &text).unwrap();
        }
        let golden = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, golden, "{file} (WTM_BLESS=1 rewrites it)");
        assert_eq!(read_launch_toml(&golden).unwrap(), l);
    }
}

/// Every rendered file is real TOML: the `toml` crate reads the same values.
#[test]
fn launchspec_compat_rendered_files_are_toml() {
    let text = render_launch_toml(&sample_frozen());
    let v: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(v["kind"].as_str(), Some("frozen"));
    assert_eq!(
        v["exec"]["env"]["SteamAppId"].as_str(),
        Some("588430"),
        "{text}"
    );
    let e = emit(&fallout_shelter(), wtm_launchspec::STUB_READS);
    let v: toml::Table = toml::from_str(&e.text).unwrap();
    assert_eq!(v["launchspec_version"].as_integer(), Some(1));
    assert_eq!(
        v["exec"]["args"][0].as_str(),
        Some(r"S:\steamapps\common\Fallout Shelter\FalloutShelter.exe")
    );
}

// ---------------------------------------------------------------------------------------------
// Property tests: any well-formed spec survives the current writer and every archived reader.

/// Text with the characters that need escaping (quotes, backslashes, control characters,
/// non-ASCII), never NUL (the stub refuses NUL, §7.3).
fn text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just('"'),
            Just('\\'),
            Just('\n'),
            Just('\t'),
            Just('\u{1}'),
            Just('\u{7f}'),
            Just('é'),
            Just('😀'),
            Just('#'),
            Just('='),
            Just('['),
            Just(' '),
            proptest::char::range('a', 'z'),
        ],
        0..24,
    )
    .prop_map(|cs| cs.into_iter().collect())
}

fn abs_path() -> impl Strategy<Value = String> {
    (
        prop_oneof![Just("/"), Just("${BUNDLE}/"), Just("${HOME}/")],
        text(),
    )
        .prop_map(|(p, t)| format!("{p}{t}"))
}

prop_compose! {
    fn spec()(
        exe in abs_path(),
        args in proptest::collection::vec(text(), 0..5),
        cwd in abs_path(),
        env in proptest::collection::btree_map("[A-Za-z_][A-Za-z0-9_]{0,12}", text(), 0..8),
        spawn in any::<bool>(),
        wineserver in proptest::option::of(abs_path()),
        log_dir in proptest::option::of(abs_path()),
    ) -> ExecSpec {
        ExecSpec {
            // Never under a SIP root, so DYLD_* keys stay allowed.
            exe: if exe.starts_with("/") { format!("/Applications{exe}") } else { exe },
            args,
            cwd,
            env: env.into_iter().collect(),
            launch: if spawn { LaunchMode::Spawn } else { LaunchMode::Exec },
            wineserver,
            log_dir,
        }
    }
}

proptest! {
    #[test]
    fn launchspec_compat_any_spec_reaches_every_stub_intact(s in spec()) {
        for stub in stubs() {
            check(stub, &s);
        }
    }

    #[test]
    fn launchspec_compat_any_emitted_file_is_toml(s in spec()) {
        let e = emit(&s, wtm_launchspec::STUB_READS);
        let v: toml::Table = toml::from_str(&e.text).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(v["exec"]["exe"].as_str(), Some(s.exe.as_str()));
        let env = v["exec"]["env"].as_table().cloned().unwrap_or_default();
        prop_assert_eq!(env.len(), s.env.len());
        for (k, val) in &s.env {
            prop_assert_eq!(env[k].as_str(), Some(val.as_str()));
        }
    }

    #[test]
    fn launchspec_compat_negotiation_is_the_highest_common_version(
        reads in proptest::collection::vec(0u32..8, 0..5),
        lo in 1u32..6,
        span in 0u32..3,
    ) {
        let emits = lo..=lo + span;
        match negotiate(&reads, emits.clone()) {
            Ok(v) => {
                prop_assert!(reads.contains(&v) && emits.contains(&v));
                prop_assert!(reads.iter().all(|r| !emits.contains(r) || *r <= v));
            }
            Err(Skew::CliTooOld) => {
                prop_assert!(reads.iter().all(|r| !emits.contains(r) || *r == 0));
                prop_assert!(reads.iter().any(|r| r > emits.end()));
            }
            Err(Skew::StubTooOld) => {
                prop_assert!(reads.iter().all(|r| !emits.contains(r) || *r == 0));
                prop_assert!(reads.iter().all(|r| r <= emits.end()));
            }
        }
    }
}
