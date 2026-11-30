//! The release zip's round trip, unattended half (MILESTONES WP-3.8, M3 exit criterion 10;
//! ARCHITECTURE §24 "First run of a downloaded copy"). No Wine, no GPU, no window.
//!
//! - `release_local_zip_roundtrip_is_never_translocated`: an app signed ad hoc and packed the way
//!   `cargo xtask release` packs it (`ditto -c -k --keepParent`), then unpacked into a
//!   `Downloads` folder the way a user's archive tool does, still verifies strictly, carries no
//!   quarantine (nothing here adds one, and agents never do), is not translocated, and gets no
//!   "Drag jmac to Applications" note: local and dev copies never see it.
//!
//! The attended half (a browser download, so the zip *is* quarantined; Gatekeeper's prompt,
//! "Open Anyway", translocation detection, the note and the user's own drag in Finder) is in
//! `docs/design/supervised/m3-release.md` and queued in `docs/ATTENDED_QUEUE.md`.
//!
//! ```sh
//! cargo nextest run -p wtm-it -E 'test(release_)'
//! ```

use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_sys::spawn::{ToolError, run_tool};
use wtm_sys::translocation::{self, MovePrompt, Translocation};

const DEADLINE: Duration = Duration::from_secs(60);

fn s(p: &Path) -> &str {
    p.to_str().expect("UTF-8 test path")
}

/// A minimal app (a copy of `/usr/bin/true`, never launched) signed ad hoc.
fn signed_app(dir: &Path) -> PathBuf {
    let app = dir.join("jmac.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.dsgallups.wintomac.it.release-roundtrip</string>
<key>CFBundleExecutable</key><string>wintomac-app</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>"#,
    )
    .unwrap();
    std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/wintomac-app")).unwrap();
    wtm_sys::codesign::sign_adhoc(&app, None).unwrap();
    app
}

#[test]
fn release_local_zip_roundtrip_is_never_translocated() {
    let tmp = tempfile::tempdir().unwrap();
    let app = signed_app(&tmp.path().join("build"));
    let zip = tmp.path().join("jmac-0.1.0-arm64.zip");
    run_tool(
        "/usr/bin/ditto",
        &["-c", "-k", "--keepParent", s(&app), s(&zip)],
        DEADLINE,
    )
    .unwrap();
    let downloads = tmp.path().join("Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    run_tool(
        "/usr/bin/ditto",
        &["-x", "-k", s(&zip), s(&downloads)],
        DEADLINE,
    )
    .unwrap();
    let copy = downloads.join("jmac.app");

    wtm_sys::codesign::verify(&copy, true).expect("the unpacked copy verifies --strict");
    match run_tool(
        "/usr/bin/xattr",
        &["-p", "com.apple.quarantine", s(&copy)],
        DEADLINE,
    ) {
        Err(ToolError::Failed { .. }) => {}
        other => panic!("the unpacked copy carries a quarantine attribute: {other:?}"),
    }
    let (status, _) = translocation::status(&copy).unwrap();
    assert_eq!(status, Translocation::NotTranslocated);
    assert_eq!(translocation::decide(&copy).unwrap(), MovePrompt::None);
}
