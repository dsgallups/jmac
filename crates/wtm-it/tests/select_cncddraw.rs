//! `select_cncddraw`: the DirectDraw row's first step on real Wine (WP-4.1 task 5, ARCHITECTURE
//! §10.2): cnc-ddraw 7.1.0.0 by `PrefixLink` with `ddraw=n,b`. Sikarugir 11.0_1 from `$DEV`, the
//! real planner and catalog, the supervisor's launch path (`select_support`), one case under
//! `$DEV/wine.lock`, then `wineserver -k` and the leak sweep.
//!
//! The planner links cnc-ddraw's 32-bit `ddraw.dll` into the prefix (from a read-only copy of its
//! tree, as a committed store tree is) and `wtm_prefix::reconcile` applies the link; a windowed
//! 2D DirectDraw program (`testapps/bin/ddrawtri32.exe`, WP-4.4a's test app) then
//! reports the `ddraw.dll` that loaded (`ddraw_impl=cnc-ddraw` by cnc-ddraw's own exports, and
//! `+loaddll`: native), cnc-ddraw's windowed mode (`ddraw_windowed=1`, forced by the `ddraw.ini`
//! the case writes: never a display-mode change) and a colour-fill readback. Switching the game
//! to the next step (wined3d-GL) unlinks it again.
//!
//! `cargo xtask it -- -E 'test(=select_cncddraw)'` (needs `cargo xtask testapps` with WP-4.4a's
//! `ddrawtri32.exe`).
#![cfg(feature = "wine-it")]

mod select_support;

use select_support::*;
use wtm_it::{CaseError, CaseOptions, WineCase, skipped};
use wtm_model::*;

/// cnc-ddraw's settings for the case: windowed (no exclusive mode, no display-mode change) and
/// its GDI renderer.
const DDRAW_INI: &str =
    "[ddraw]\nwindowed=true\nfullscreen=false\nrenderer=gdi\nmaxfps=60\nno_compat_warning=true\n";

#[tokio::test]
async fn select_cncddraw() {
    let mut case = match WineCase::start("select_cncddraw", CaseOptions::default()) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let apps = case.dir().join("apps");
    match testapp_into("ddrawtri32.exe", &apps) {
        Ok(_) => {}
        Err(CaseError::Skip(why)) => return skipped(&why),
        Err(e) => panic!("{e}"),
    }
    std::fs::write(apps.join("ddraw.ini"), DDRAW_INI).unwrap();
    let w = world(&case).await;
    let mut installed = w.dev.installed_set();
    let store = case.dir().join("store");
    let tree = read_only_copy(&mut installed, "renderer/cnc-ddraw-7.1.0.0", &store);
    let mut prefix = w.prefix(&mut case, "ddraw");
    // cnc-ddraw reads `.\ddraw.ini`, then the one beside its own DLL (the prefix's syswow64,
    // which a 32-bit process sees as system32): both say windowed.
    for dir in ["drive_c/windows/syswow64", "drive_c/windows/system32"] {
        let d = prefix.pfx.as_path().join(dir);
        if d.is_dir() {
            std::fs::write(d.join("ddraw.ini"), DDRAW_INI).unwrap();
        }
    }
    let sup = w.supervisor(&case);
    let mut attached = false;
    let game = game(
        &apps,
        "ddrawtri32.exe",
        GfxApi::Ddraw,
        Bitness::X86,
        DrmKind::None,
    );
    let mut inputs = inputs(&w, &game, &prefix, installed, &["--frames", "120"]);
    // `+loaddll`: which ddraw.dll Wine loaded.
    inputs.options = LaunchOptions {
        diagnostics: true,
        loaddll: true,
        ..LaunchOptions::default()
    };
    let plan = wtm_plan::plan(&inputs).unwrap();
    let ids: Vec<&str> = plan.chain.iter().map(|c| c.renderer.as_str()).collect();
    assert_eq!(ids, ["cnc-ddraw-7.1.0.0", "wined3d-gl"]);
    assert_eq!(plan.chosen, 0);
    assert!(matches!(
        plan.chain[0].strategy,
        InstallStrategy::PrefixLink { .. }
    ));
    let links: Vec<&DllLink> = plan
        .prefix_ops
        .iter()
        .filter_map(|o| match o {
            PrefixOp::Link(l) => Some(l),
            _ => None,
        })
        .collect();
    assert_eq!(links.len(), 1, "{:?}", plan.prefix_ops);
    assert_eq!(links[0].name.as_str(), "ddraw");
    assert_eq!(links[0].arch, Bitness::X86);
    assert!(
        links[0].target.as_str().starts_with(tree.to_str().unwrap()),
        "{}",
        links[0].target
    );
    assert!(
        plan.env
            .get("WINEDLLOVERRIDES")
            .is_some_and(|o| o.split(';').any(|e| e == "ddraw=n,b")),
        "{:?}",
        plan.env.get("WINEDLLOVERRIDES")
    );

    let a = attempt(
        &mut case,
        &w,
        &sup,
        &mut prefix,
        &mut attached,
        plan.clone(),
        "cncddraw",
        None,
    )
    .await;
    // The link is in place and recorded.
    let link = prefix
        .pfx
        .as_path()
        .join("drive_c/windows/syswow64/ddraw.dll");
    assert!(
        std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()),
        "{} is a link",
        link.display()
    );
    assert!(
        prefix
            .meta
            .overlay
            .links
            .iter()
            .any(|l| l.name.as_str() == "ddraw" && l.arch == Bitness::X86)
    );
    assert_eq!(a.kv("ddraw_impl"), Some("cnc-ddraw"), "{}", a.log);
    assert_eq!(a.kv("ddraw_windowed"), Some("1"), "{}", a.log);
    let native = a.log.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("loaddll") && l.contains("\\ddraw.dll\"") && l.trim_end().ends_with("native")
    });
    assert!(native, "cnc-ddraw's native ddraw.dll loaded:\n{}", a.log);
    assert!(a.log.contains("PASS ddraw"), "{}", a.log);
    assert_eq!(
        a.outcome.outcome,
        Outcome::CleanExit { code: 0 },
        "{}",
        a.log
    );

    // The next step, wined3d-GL (with its R30 GL module), no longer wants the link: the list is
    // the whole desired state, and reconcile reverts the op-made link itself.
    let mut gl = inputs.clone();
    gl.prefix = Some(prefix.clone());
    let gl_tree = read_only_copy(&mut gl.installed, "renderer/winemetalgl-3.9.0", &store);
    gl.cursor.attempts.push(wtm_model::Attempt {
        chosen: 0,
        renderer: RendererId::new("cnc-ddraw-7.1.0.0").unwrap(),
        outcome: Outcome::NoWindow,
    });
    let p2 = wtm_plan::plan(&gl).unwrap();
    assert_eq!(p2.chosen_choice().unwrap().renderer.as_str(), "wined3d-gl");
    assert!(
        !p2.prefix_ops
            .iter()
            .any(|o| matches!(o, PrefixOp::Link(l) if l.name.as_str() == "ddraw")),
        "{:?}",
        p2.prefix_ops
    );
    let home = std::path::PathBuf::from(w.session.home.as_str());
    let owner = wtm_prefix::create::Owner {
        user: &w.session.user,
        home: &home,
    };
    wtm_prefix::reconcile::reconcile(&mut prefix, &p2.prefix_ops, &owner, None)
        .await
        .unwrap_or_else(|e| panic!("reconcile to wined3d-GL: {e}"));
    assert!(
        !prefix
            .meta
            .overlay
            .links
            .iter()
            .any(|l| l.name.as_str() == "ddraw"),
        "{:?}",
        prefix.meta.overlay.links
    );
    let target = std::fs::read_link(&link).ok();
    assert!(
        target.as_deref().is_none_or(|t| !t.starts_with(&tree)),
        "cnc-ddraw is unlinked: {target:?}"
    );

    finish(case, &sup, &w).await;
    set_writable(&tree, true);
    set_writable(&gl_tree, true);
}
