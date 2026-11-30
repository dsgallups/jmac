use super::*;

fn lines(s: &str) -> Vec<String> {
    s.lines().map(str::to_owned).collect()
}

fn graphics(app: &str, args: &[&str]) -> Case {
    Case {
        id: "t".into(),
        kind: CaseKind::Graphics {
            api: GfxApi::D3d9,
            bitness: Bitness::X64,
            renderer: RendererId::new("wined3d-gl").unwrap(),
            vulkan_driver: None,
            chain_step: Some(1),
        },
        status: Status::New,
        app: app.into(),
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        mode: Mode::Windowed,
        expect: Expect::Pass,
        timeout_s: 60,
        measure: vec!["fps".into()],
        requires_env: Vec::new(),
        note: None,
    }
}

const PASS_RB: &str = "program=d3d9tri.exe\r\n\
readback_first=center=0x555555 corner=0x141428 expect_center~0x555555 expect_corner=0x141428 ok\r\n\
readback_last=center=0x545655 corner=0x14142c expect_center~0x555555 expect_corner=0x14142c ok\r\n\
readback_checks=2\r\n\
fps=2104.7\r\n\
PASS d3d9\r\n";

#[test]
fn canary_verdict_is_the_apps_line_plus_its_readback() {
    let c = graphics("d3d9tri.exe", &["--frames", "60"]);
    let j = judge(&c, &lines(PASS_RB));
    assert!(j.passed, "{j:?}");
    assert_eq!(j.reason, "PASS d3d9");
    assert_eq!(j.readback.checks, Some(2));
    assert_eq!(j.readback.ok, ["first", "last"]);
    assert_eq!(j.fps_milli(), Some(2_104_700));

    // A PASS from an app built before CCR-0R.2-2 (no readback) does not count.
    let j = judge(&c, &lines("fps=120.0\nPASS d3d9\n"));
    assert!(!j.passed);
    assert!(j.reason.contains("readback"), "{}", j.reason);
    // A mismatch line fails even if the app (wrongly) printed PASS.
    let mism = PASS_RB.replace(
        "expect_corner=0x14142c ok",
        "expect_corner=0x14142c MISMATCH",
    );
    let j = judge(&c, &lines(&mism));
    assert!(!j.passed);
    assert!(j.reason.contains("last"), "{}", j.reason);
    // The app's own FAIL line is the reason.
    let j = judge(
        &c,
        &lines("readback_checks=2\nFAIL d3d9 back-buffer readback mismatch in 2 of 2 checks\n"),
    );
    assert!(!j.passed);
    assert_eq!(
        j.reason,
        "d3d9 back-buffer readback mismatch in 2 of 2 checks"
    );
    // No verdict line at all (crash, killed, an installer dialog instead of the app).
    let j = judge(&c, &lines("program=d3d9tri.exe\n"));
    assert!(!j.passed);
    assert!(j.reason.starts_with("no PASS/FAIL line"));
    // The wrong program's verdict.
    let j = judge(&c, &lines(&PASS_RB.replace("PASS d3d9", "PASS d3d11")));
    assert!(!j.passed);
    // --no-readback cases are judged on the line alone.
    let nr = graphics("d3d9tri.exe", &["--no-readback"]);
    assert!(judge(&nr, &lines("PASS d3d9\n")).passed);
    // d3d9rb (d3d9tri's readback variant, the risk cases' pixel checks) needs its readback too,
    // like every graphics app: a bare PASS or a mismatch fails.
    for app in ["d3d9rb.exe", "d3d9rb32.exe"] {
        let rb = graphics(app, &["--frames", "60", "--vs"]);
        assert!(rb.needs_readback(), "{app}");
        assert!(judge(&rb, &lines(PASS_RB)).passed, "{app}");
        let j = judge(&rb, &lines("fps=120.0\nPASS d3d9\n"));
        assert!(!j.passed && j.reason.contains("readback"), "{app}: {j:?}");
        let j = judge(&rb, &lines(&mism));
        assert!(!j.passed && j.reason.contains("mismatch"), "{app}: {j:?}");
    }
    // Every graphics case of the matrix needs it.
    let m = Matrix::embedded().unwrap();
    for c in m
        .cases
        .iter()
        .filter(|c| matches!(c.kind, CaseKind::Graphics { .. }))
    {
        assert!(c.needs_readback(), "{}", c.id);
    }
}

#[test]
fn canary_program_cases_need_no_readback_and_keep_measured_keys() {
    let c = Case {
        kind: CaseKind::Program { renderer: None },
        app: "mfplay.exe".into(),
        ..graphics("mfplay.exe", &[])
    };
    assert!(!c.needs_readback());
    let out = "reader_create_ms=1111\nsession_topology_ms=7\nreader_verdict=PASS\nPASS mf\n";
    let j = judge(&c, &lines(out));
    assert!(j.passed);
    assert_eq!(j.key("reader_create_ms"), Some("1111"));
    let j = judge(
        &c,
        &lines("FAIL mf reader: MFCreateSourceReaderFromURL failed hr=0xc00d36bb\n"),
    );
    assert!(!j.passed);
    assert!(j.reason.contains("0xc00d36bb"));
    // The loader's exit status never enters the verdict: only lines do (CCR-0R.2-3).
    assert_eq!(verdict_word("nethello.exe"), Some("net"));
    assert_eq!(verdict_word("d3d8tri32.exe"), Some("d3d8"));
    assert_eq!(verdict_word("d3d9rb32.exe"), Some("d3d9"));
    assert_eq!(verdict_word("ddrawtri32.exe"), Some("ddraw"));
    assert_eq!(verdict_word("unknown.exe"), None);
}

#[test]
fn canary_expectations_match_like_the_t3_gate() {
    assert!(Expect::Pass.matches(true) && !Expect::Pass.matches(false));
    assert!(Expect::Fail.matches(false));
    assert!(!Expect::Fail.matches(true), "an unexpected PASS fails too");
    assert!(Expect::Unknown.matches(true) && Expect::Unknown.matches(false));
}

#[test]
fn canary_a_launch_on_another_renderer_does_not_count() {
    let c = graphics("d3d9tri.exe", &[]);
    assert_eq!(wrong_renderer(&c, Some("wined3d-gl")), None);
    let why = wrong_renderer(&c, Some("wined3d-vk")).unwrap();
    assert!(
        why.contains("ran on wined3d-vk, not on its renderer wined3d-gl"),
        "{why}"
    );
    assert!(wrong_renderer(&c, None).unwrap().contains("no renderer"));
    // A case that forces no renderer takes the planner's choice.
    let p = Case {
        kind: CaseKind::Program { renderer: None },
        ..graphics("nethello.exe", &[])
    };
    assert_eq!(wrong_renderer(&p, Some("wined3d-gl")), None);
    assert_eq!(wrong_renderer(&p, None), None);
}

#[test]
fn canary_program_lines_drop_wine_and_driver_noise() {
    let log = "0024:err:module:import_dll Library x not found\n\
               wine: Unhandled page fault\n\
               [mvk-info] MoltenVK version 1.4.2\n\
               2026-11-01 20:12:20.581 wine[123:456] metal-HUD: fps\n\
               adapter=Apple M4 Max\r\n\
               \n\
               PASS vulkan\r\n";
    assert_eq!(program_lines(log), ["adapter=Apple M4 Max", "PASS vulkan"]);
}

#[test]
fn canary_parse_milli() {
    assert_eq!(parse_milli("120.5"), Some(120_500));
    assert_eq!(parse_milli("2104"), Some(2_104_000));
    assert_eq!(parse_milli("0.0004"), Some(0));
    assert_eq!(parse_milli("x"), None);
}

const EXP: &str = r#"
schema = 1
runtime = "runtime/sikarugir-11.0_1"
source = "x"
selection = "y"
[summary]
spike_rows = 1
[[case]]
id = "sik-d3d9-wined3d"
status = "planned"
api = "d3d9"
bitness = "x64"
renderer = "wined3d-gl"
chain_step = 1
app = "d3d9tri.exe"
args = ["--frames", "300"]
mode = "windowed"
expect = "pass"
some_future_field = "ignored"
[[case]]
id = "sik-d3d9-wined3d-again"
status = "planned"
api = "d3d9"
bitness = "x64"
renderer = "wined3d-gl"
app = "d3d9tri.exe"
args = ["--frames", "300", "--ff"]
mode = "windowed"
expect = "pass"
[[case]]
id = "sik-d3d9-wined3dvk"
status = "planned"
api = "d3d9"
bitness = "x64"
renderer = "wined3d-vk"
vulkan_driver = "moltenvk-1.4.2"
app = "d3d9tri.exe"
args = ["--frames", "300"]
mode = "windowed"
expect = "fail"
[[case]]
id = "sik-d3d11-wined3d"
status = "not-planned"
api = "d3d11"
bitness = "x64"
renderer = "wined3d-gl"
app = "d3d11tri.exe"
args = ["--frames", "30"]
mode = "windowed"
expect = "fail"
[[case]]
id = "fs-sik-d3d11-dxmt"
status = "planned"
api = "d3d11"
bitness = "x64"
renderer = "dxmt-0.80"
app = "d3d11tri.exe"
args = ["--fullscreen", "--frames", "240"]
mode = "fullscreen"
expect = "pass"
"#;

const RISK_T: &str = r#"
schema = 1
runtime = "runtime/sikarugir-11.0_1"
[[graphics]]
id = "ignored-here"
[[program]]
id = "risk-sik-mf-mp4"
app = "mfplay.exe"
args = ["--clip", "clip.mp4"]
expect = "pass"
timeout_s = 90
measure = ["reader_create_ms"]
requires_env = ["GST_REGISTRY"]
"#;

#[test]
fn canary_matrix_parses_both_files_and_selects() {
    let m = Matrix::parse(EXP, RISK_T).unwrap();
    assert_eq!(m.runtime.as_str(), "runtime/sikarugir-11.0_1");
    assert_eq!(m.cases.len(), 6);
    let mf = m.case("risk-sik-mf-mp4").unwrap();
    assert_eq!(mf.timeout_s, 90);
    assert!(matches!(mf.kind, CaseKind::Program { .. }));
    assert_eq!(mf.requires_env, ["GST_REGISTRY"]);
    assert!(m.case("sik-d3d9-wined3d").unwrap().requires_env.is_empty());
    // The app enforces it in the environment it really got: the case passes the flag.
    assert_eq!(
        mf.args,
        ["--clip", "clip.mp4", "--require-env", "GST_REGISTRY"]
    );
    // The app's refusal is a FAIL that says the case did not run, and why.
    let j = judge(
        mf,
        &lines(
            "program=mfplay.exe\nFAIL mf not run: GST_REGISTRY is not set in this process's \
             environment (GStreamer would write its registry under $HOME/.cache; CCR-0R.2-1 \
             item 3)\n",
        ),
    );
    assert!(!j.passed && !mf.expect.matches(j.passed));
    let why = j.not_run().unwrap();
    assert!(why.starts_with("GST_REGISTRY is not set"), "{why}");
    // A runner's own not-run, and ordinary failures and passes.
    assert_eq!(not_launched("owner WP-1.2").not_run(), Some("owner WP-1.2"));
    let j = judge(
        mf,
        &lines("FAIL mf reader: MFCreateSourceReaderFromURL failed\n"),
    );
    assert_eq!(j.not_run(), None);
    assert_eq!(judge(mf, &lines("PASS mf\n")).not_run(), None);
    // Only an app that takes --require-env may have requires_env.
    let e = Matrix::parse(
        EXP,
        &RISK_T.replace("app = \"mfplay.exe\"", "app = \"nethello.exe\""),
    )
    .unwrap_err();
    assert!(e.to_string().contains("--require-env"), "{e}");
    assert_eq!(
        m.case("sik-d3d9-wined3d").unwrap().timeout_s,
        graphics_timeout(300)
    );

    // --matrix: every runnable windowed case (not-planned and fullscreen rows excluded).
    let full = m.select(&Selection {
        full: true,
        ..Selection::default()
    });
    let ids: Vec<&str> = full.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "sik-d3d9-wined3d",
            "sik-d3d9-wined3d-again",
            "sik-d3d9-wined3dvk",
            "risk-sik-mf-mp4"
        ]
    );
    // --fullscreen picks the fullscreen rows only.
    let fs = m.select(&Selection {
        full: true,
        fullscreen: true,
        ..Selection::default()
    });
    assert_eq!(fs.len(), 1);
    // --renderer narrows (a Vulkan driver id matches too).
    let vk = m.select(&Selection {
        full: true,
        renderer: Some(RendererId::new("moltenvk-1.4.2").unwrap()),
        ..Selection::default()
    });
    assert_eq!(vk.len(), 1);
    // Another runtime selects nothing.
    let other = m.select(&Selection {
        full: true,
        runtime: Some("runtime/gcenx-wine-devel-11.21".parse().unwrap()),
        ..Selection::default()
    });
    assert!(other.is_empty());
    // The validation set: one expected-PASS case per (API, bitness, renderer, driver), 60 frames,
    // 320x180.
    let v = m.select(&Selection::default());
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].id, "sik-d3d9-wined3d");
    assert_eq!(
        v[0].args,
        ["--frames", "60", "--width", "320", "--height", "180"]
    );
}

#[test]
fn canary_matrix_refuses_bad_input() {
    assert!(Matrix::parse("nope", RISK_T).is_err());
    let other_rt = RISK_T.replace("sikarugir-11.0_1", "gcenx-wine-devel-11.21");
    assert!(Matrix::parse(EXP, &other_rt).is_err());
    let dup = format!(
        "{RISK_T}\n[[program]]\nid = \"risk-sik-mf-mp4\"\napp = \"x.exe\"\nexpect = \"pass\"\ntimeout_s = 1\n"
    );
    assert!(Matrix::parse(EXP, &dup).is_err());
    let bad_expect = RISK_T.replace("expect = \"pass\"", "expect = \"maybe\"");
    assert!(Matrix::parse(EXP, &bad_expect).is_err());
    let bad_env = RISK_T.replace("[\"GST_REGISTRY\"]", "[\"GST REGISTRY\"]");
    assert!(Matrix::parse(EXP, &bad_env).is_err());
}

#[test]
fn canary_embedded_matrix_covers_the_risk_cases() {
    let m = Matrix::embedded().unwrap();
    assert_eq!(m.runtime.as_str(), "runtime/sikarugir-11.0_1");
    for id in ["risk-sik-mf-mp4", "risk-sik-mf-wmv", "risk-sik-net-hello"] {
        assert!(m.case(id).is_some(), "{id}");
    }
    // R7 runs only with GStreamer's registry under the data root (CCR-0R.2-1 item 3), which
    // mfplay checks itself.
    for c in &m.cases {
        let gst = c.app.starts_with("mfplay");
        assert_eq!(
            c.requires_env.iter().any(|k| k == "GST_REGISTRY"),
            gst,
            "{}",
            c.id
        );
        assert_eq!(
            c.args
                .windows(2)
                .any(|w| w[0] == "--require-env" && w[1] == "GST_REGISTRY"),
            gst,
            "{}",
            c.id
        );
    }
    // Every runnable graphics case names a test app that has a verdict word.
    for c in m.cases.iter().filter(|c| c.runnable()) {
        assert!(c.verdict_word().is_some(), "{}: {}", c.id, c.app);
    }
    assert!(testapps_dir().ends_with("testapps/bin"));
}
