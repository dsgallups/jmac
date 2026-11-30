//! Shim cases on the real Sikarugir runtime, and two on the other runtimes (MILESTONES WP-1.4;
//! ARCHITECTURE §11.2, §7.4, §7.5).
//! Console and windowless programs only: no window, no GPU, no fullscreen.
//!
//! - `shim_writes_valid_bundle` (the WP-1.4 accept gate): `wtm_shim::ensure` on the
//!   `DevArtifacts` Sikarugir tree writes the §11.2 bundle, `codesign --verify` passes (not
//!   `--strict`: the absolute `ntdll.so` link leaves the bundle [M WP-0R.1 §5]), LaunchServices
//!   knows it, a second `ensure` keeps it (same cdhash), the "Steam (Windows)" variant is not a
//!   game, and the pre-warm (`cmd /c exit` through the shim's loader) exits 0.
//! - `shim_process_is_attributed_on_real_wine`: a windowless test app running as the shim, seen
//!   through `wtm-sys` the way the §7.5 sweep and the §7.4 session end read it: the executable in
//!   the bundle, the rewritten Windows argv with no readable env (CC-0R1-3), the runtime's
//!   `ntdll.so` mapped, helpers with their cwd in the prefix, the wineserver in its server
//!   directory, no on-screen window, and `NOTE_EXIT` on the leader.
//! - `shim_window_and_identity_are_seen`: a windowed GDI test app (no GPU, 8 s) running as the
//!   shim is a LaunchServices app under the shim's bundle id, named by the shim's title
//!   (`lsappinfo`'s `LSDisplayName`, and the bundle's display name, which Finder, the Dock and
//!   Cmd+Tab show), and CGWindowList sees its window owned by the shim's pid, visible by the
//!   product's first-window rule (on screen, not transparent; read in-process, no Screen
//!   Recording grant).
//! - `shim_window_and_identity_are_seen_32_bit`: the same with the 32-bit build (`inputtest32`).
//!   Without the runtime's `WINEARCH=wow64` quirk, ntdll re-launches a 32-bit program as
//!   `start.exe /exec` in a child exec'ed from the runtime's own loader, outside the shim (M3
//!   sitting, row 37: Spooky's and Alien Swarm showed "wine"). The case also checks that the
//!   shim's pid runs the program and that nothing runs it, or `start.exe`, elsewhere in the
//!   prefix's process tree. Without the quirk it fails after about 10 s, when the program's 8 s
//!   are up: `start.exe` in the shim's pid waits for its child and exits with the child's code
//!   ("exited … outside it: ["<pid> start.exe [shim:…]", "<pid> inputtest32.exe [rt:…]"] (a
//!   `start.exe /exec` hop …)").
//! - The window cases start the program as the product's launch does, after the new shim's
//!   pre-warm: the first exec of a freshly signed shim waits for syspolicyd's Gatekeeper scan,
//!   which scans one binary at a time (49.6 s and 90 s on 2026-11-09, queued behind another
//!   worktree's new binaries). They also open this test process's own WindowServer connection
//!   before the spawn and poll the window on a thread of their own: this process's first
//!   connection waited 2.7-33 s in loaded runs, for a reason not found, and inside the poll that
//!   wait hid the program's whole 8 s run. Each case prints the prefix's process tree as it
//!   changed (pid, ppid, program, executable).
//! - `shim_window_and_identity_are_seen_32_bit_ups` and `…_32_bit_gptk`: the 32-bit case on Gcenx
//!   wine-devel 11.21 and on winecx-gptk 4.8.1 (skipped where `$DEV` has no tree for them, or
//!   macOS is older than the runtime's `min_macos`). No other case runs a program on those two,
//!   so these are the only check of their `WINEARCH=wow64` quirk.
//!
//! Run (from the repo root, after `cargo xtask testapps`):
//!
//! ```sh
//! cargo nextest run -p wtm-it --features wine-it -E 'test(shim_)'
//! ```
//!
//! Each case takes `$DEV/wine.lock` through `WineCase`, runs `wineserver -k` and the leak sweep
//! afterwards, and fails on any leak. Bundles live under the case's directory with a test-only
//! bundle-id namespace (`…wintomac.it.<slug>`), and are unregistered from LaunchServices before
//! the case ends.
#![cfg(feature = "wine-it")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::{
    ArtifactId, EnvSet, GuardedExec, IconImage, InstalledPrefix, InstalledRuntime, PrefixEnv, Qos,
    UnixPath, UserSession,
};
use wtm_shim::{Change, Prewarm, ShimTarget, ShimWriter};
use wtm_sys::spawn::{self, Signal, SpawnOptions};
use wtm_sys::{codesign, kqueue, lsregister, procinfo, windows};
use wtm_testkit::{DevArtifacts, fixtures, leaks};

/// Test-only bundle ids, so no product `…lib.<slug>` id is ever registered by a test.
const IT_NAMESPACE: &str = "io.github.dsgallups.wintomac.it";

fn start(name: &str) -> Option<WineCase> {
    match WineCase::start(name, CaseOptions::default()) {
        Ok(c) => Some(c),
        Err(CaseError::Skip(why)) => {
            wtm_it::skipped(&why);
            None
        }
        Err(e) => panic!("{e}"),
    }
}

struct Setup {
    rt: InstalledRuntime,
    prefix: InstalledPrefix,
    session: UserSession,
}

/// The winecx-gptk runtime of the fixture catalog (the CX fallback, macOS 26 and later).
const GPTK: &str = "runtime/dappermint-winecx-gptk-4.8.1";

/// The Sikarugir runtime from `$DEV/runtimes` (sha-verified archives), a clone of the cached
/// template under the case dir, both registered with the case for `wineserver -k` and the sweep.
async fn setup(case: &mut WineCase, name: &str) -> Setup {
    match setup_on(case, name, fixtures::SIKARUGIR).await {
        Ok(s) => s,
        Err(why) => panic!("{why}"),
    }
}

/// [`setup`] on `runtime` (a fixture catalog id). `Err` when this Mac cannot run it: no
/// extracted tree or archive under `$DEV`, or a macOS older than the runtime's `min_macos`.
async fn setup_on(case: &mut WineCase, name: &str, runtime: &str) -> Result<Setup, String> {
    let session = fixtures::current_session().unwrap();
    let dev = DevArtifacts::from_env(fixtures::fixture_catalog())
        .unwrap()
        .verify_archives(true)
        .with_lock(case.lock_policy());
    let id: ArtifactId = runtime.parse().unwrap();
    let rt = dev
        .installed_runtime(&id)
        .map_err(|e| format!("{runtime}: {e}"))?;
    let os = procinfo::os_version().unwrap();
    if os < rt.spec.min_macos {
        return Err(format!(
            "{runtime} needs macOS {} (this Mac: {os})",
            rt.spec.min_macos
        ));
    }
    case.sweep_runtime(rt.root.as_path());
    let template = dev.cached_template(&rt).await.unwrap();
    let prefix = dev
        .clone_prefix(&template, &rt, &case.dir().join("prefixes"), name)
        .unwrap();
    case.wine_prefix(&prefix, &rt, &session);
    Ok(Setup {
        rt,
        prefix,
        session,
    })
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The environment a PrefixHost gives every process in the prefix (§11.3, `PrefixEnv`).
fn prefix_env(s: &Setup) -> EnvSet {
    PrefixEnv::new(&s.prefix, &s.rt, &s.rt.requires)
        .unwrap()
        .compose(&s.session, &EnvSet::new())
        .unwrap()
}

/// A 64x64 two-colour icon, so the bundle carries a real game icon.
fn icon() -> IconImage {
    let mut px = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for _x in 0..64u32 {
            px.extend_from_slice(if y < 32 {
                &[220, 60, 40, 255]
            } else {
                &[40, 90, 220, 255]
            });
        }
    }
    IconImage::new(64, 64, px).unwrap()
}

/// Runs a new shim's pre-warm (`cmd /c exit` through the shim's loader with the prefix's env,
/// §11.2) as the product's launch does before it spawns the game (`sessions::prewarm`), bounded by
/// the pre-warm's deadline, and marks the bundle pre-warmed. `on_spawn` sees the process while it
/// runs. Fails on a hang or a non-zero exit; returns how long the pre-warm took.
async fn prewarm(
    case: &mut WineCase,
    s: &Setup,
    writer: &ShimWriter,
    pw: &Prewarm,
    log: &Path,
    on_spawn: impl FnOnce(i32),
) -> Duration {
    let exec = GuardedExec::new(
        pw.shim.executable.clone(),
        pw.argv(),
        prefix_env(s),
        Some(s.prefix.pfx.clone()),
    )
    .unwrap();
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let t0 = Instant::now();
    let mut child = spawn::spawn(&exec, SpawnOptions::tool(Qos::UserInitiated, log)).unwrap();
    case.record_pid(u32::try_from(child.pid()).unwrap());
    on_spawn(child.pid());
    let deadline = pw.deadline;
    let (child, status) = tokio::task::spawn_blocking(move || {
        let st = child.wait_timeout(deadline).unwrap();
        if st.is_none() {
            let _ = child.signal_group(Signal::Kill);
            let _ = child.wait_timeout(Duration::from_secs(5));
        }
        (child, st)
    })
    .await
    .unwrap();
    let took = t0.elapsed();
    let text = std::fs::read_to_string(log).unwrap_or_default();
    eprintln!("prewarm: {status:?} in {took:?} (pid {})", child.pid());
    let status = status.unwrap_or_else(|| panic!("the pre-warm hung past {deadline:?}:\n{text}"));
    assert!(status.success(), "pre-warm exit {status:?}:\n{text}");
    writer.mark_prewarmed(&pw.shim).unwrap();
    took
}

#[tokio::test]
async fn shim_writes_valid_bundle() {
    let Some(mut case) = start("shim_writes_valid_bundle") else {
        return;
    };
    let s = setup(&mut case, "shim").await;
    let writer = ShimWriter::new(case.dir().join("shims")).with_namespace(IT_NAMESPACE);
    let target = ShimTarget::game("shim-it", "wintomac shim IT").unwrap();

    let t0 = Instant::now();
    let e = writer.ensure(&target, &s.rt, Some(&icon())).unwrap();
    eprintln!("ensure (create) took {:?}", t0.elapsed());
    assert_eq!(e.change, Change::Created);
    let bundle = e.shim.bundle.as_path().to_path_buf();
    let rt8 = s.rt.spec.artifact.sha8();
    assert_eq!(bundle, case.dir().join(format!("shims/shim-it-{rt8}.app")));
    assert_eq!(e.shim.bundle_id, format!("{IT_NAMESPACE}.shim-it"));

    // §11.2 shape: the loader IS the executable; ntdll.so links to the runtime's.
    let macos = bundle.join("Contents/MacOS");
    assert_eq!(e.shim.executable.as_path(), macos.join("shim-it"));
    assert_eq!(
        std::fs::read_link(macos.join("ntdll.so")).unwrap(),
        s.rt.ntdll.as_path()
    );
    assert!(bundle.join("Contents/Resources/AppIcon.icns").is_file());
    let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap();
    for key in [
        "<string>public.app-category.games</string>",
        "LSSupportsGameMode",
        "GCSupportsGameMode",
        "<key>CFBundleExecutable</key>",
        "<string>shim-it</string>",
        "<string>wintomac shim IT</string>",
    ] {
        assert!(plist.contains(key), "Info.plist lacks {key}");
    }
    assert!(case.dir().join("shims/.metadata_never_index").is_file());

    // The accept gate: `codesign --verify` passes; `--strict` fails on the absolute link, as R1
    // measured, which is why shims verify non-strictly.
    codesign::verify_with_tool(&bundle, false).unwrap();
    let strict = codesign::verify_with_tool(&bundle, true);
    eprintln!("codesign --verify --strict: {strict:?}");
    assert!(strict.is_err());
    let info = codesign::info(&bundle).unwrap();
    assert!(info.adhoc);
    assert_eq!(info.identifier.as_deref(), Some(e.shim.bundle_id.as_str()));

    // LaunchServices knows the bundle under its id (`lsregister -f` ran).
    assert!(e.registered);
    assert!(
        lsregister::is_registered(&e.shim.bundle_id, &bundle),
        "{:?}",
        lsregister::registered_paths(&e.shim.bundle_id)
    );

    // A second ensure keeps the bundle: same cdhash, no re-registration.
    // It is on the Play path (§7.4, T2 ≤ 0.5 s warm), so it must stay cheap.
    let t0 = Instant::now();
    let again = writer.ensure(&target, &s.rt, Some(&icon())).unwrap();
    let kept_in = t0.elapsed();
    eprintln!("ensure (unchanged) took {kept_in:?}");
    assert!(kept_in < Duration::from_millis(250), "{kept_in:?}");
    assert_eq!(again.change, Change::Unchanged);
    assert_eq!(again.cdhash, e.cdhash);
    assert!(!again.registered);

    // The pre-warm hook: `cmd /c exit` through the shim's loader with the prefix's env (§11.2).
    let pw = again
        .prewarm
        .clone()
        .expect("a new shim is not pre-warmed yet");
    assert_eq!(pw.shim, e.shim);
    let log = case.dir().join("logs/prewarm.log");
    let exe = canonical(e.shim.executable.as_path());
    prewarm(&mut case, &s, &writer, &pw, &log, |pid| {
        // The process is the shim: its executable lies inside the bundle (what gives it its
        // identity, and what the §7.5 sweep attributes it by).
        assert_eq!(canonical(&procinfo::path(pid).unwrap()), exe);
    })
    .await;
    assert!(
        writer
            .ensure(&target, &s.rt, Some(&icon()))
            .unwrap()
            .prewarm
            .is_none()
    );

    // The "Steam (Windows)" variant: same shape, not a game.
    let steam = writer
        .ensure(&ShimTarget::steam_client(), &s.rt, None)
        .unwrap();
    let sb = steam.shim.bundle.as_path().to_path_buf();
    codesign::verify_with_tool(&sb, false).unwrap();
    let sp = std::fs::read_to_string(sb.join("Contents/Info.plist")).unwrap();
    assert!(sp.contains("<string>Steam (Windows)</string>"));
    assert!(!sp.contains("app-category.games") && !sp.contains("LSSupportsGameMode"));
    assert!(lsregister::is_registered(&steam.shim.bundle_id, &sb));

    assert_eq!(writer.verify(&target, &s.rt), Ok(()));
    writer.remove(&bundle).unwrap();
    writer.remove(&sb).unwrap();
    assert!(!lsregister::is_registered(&e.shim.bundle_id, &bundle));
    case.finish().expect("no leaked Wine process");
}

#[tokio::test]
async fn shim_process_is_attributed_on_real_wine() {
    let Some(mut case) = start("shim_process_is_attributed_on_real_wine") else {
        return;
    };
    let app = match wtm_it::testapp("nowindow.exe") {
        Ok(p) => p,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let s = setup(&mut case, "attr").await;
    let apps = s.prefix.pfx.as_path().join("drive_c/testapps");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::copy(&app, apps.join("nowindow.exe")).unwrap();

    let writer = ShimWriter::new(case.dir().join("shims")).with_namespace(IT_NAMESPACE);
    let target = ShimTarget::game("shim-attr", "wintomac shim attribution").unwrap();
    let e = writer.ensure(&target, &s.rt, None).unwrap();

    let log = case.dir().join("logs/nowindow.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let exec = GuardedExec::new(
        e.shim.executable.clone(),
        vec![
            "C:\\testapps\\nowindow.exe".into(),
            "--seconds".into(),
            "60".into(),
            "--interval-ms".into(),
            "200".into(),
        ],
        prefix_env(&s),
        Some(UnixPath::new(&apps).unwrap()),
    )
    .unwrap();
    let mut child = spawn::spawn(&exec, SpawnOptions::game(&log)).unwrap();
    let pid = child.pid();
    case.record_pid(u32::try_from(pid).unwrap());
    assert_eq!(child.pgid(), pid, "a game leads its own process group");
    assert!(procinfo::is_same_process(&child.proc_ref()));

    // Wait (bounded) for the Windows side to run: its heartbeat lines in the log.
    let t0 = Instant::now();
    loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("nowindow: alive") {
            break;
        }
        if let Some(st) = child.try_wait().unwrap() {
            panic!("nowindow exited early ({st:?}):\n{text}");
        }
        assert!(
            t0.elapsed() < Duration::from_secs(90),
            "nowindow never started:\n{text}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // The leader as the sweep and the session end see it.
    let snap = procinfo::snapshot(pid).unwrap();
    eprintln!(
        "leader: path {:?} cwd {:?} argv {:?} env {} entries",
        snap.path,
        snap.cwd,
        snap.args.as_ref().map(|a| &a.argv),
        snap.args.as_ref().map_or(0, |a| a.env.len())
    );
    assert_eq!(
        canonical(snap.path.as_ref().unwrap()),
        canonical(e.shim.executable.as_path()),
        "the executable lies in the shim bundle"
    );
    // Wine rewrote argv to the Windows command line: the class comes from its exe name (§7.4
    // step 9) ...
    assert_eq!(snap.exe_name().to_ascii_lowercase(), "nowindow.exe");
    // ... and WINEPREFIX cannot be read from it (CC-0R1-3).
    let args = snap.args.as_ref().unwrap();
    assert!(
        args.env_var("WINEPREFIX").is_none(),
        "a Wine client's env became readable: {:?}",
        args.env
    );
    // It maps this runtime's ntdll.so ("maps that runtime's ntdll.so", §7.5).
    let ntdll = canonical(s.rt.ntdll.as_path());
    let maps = procinfo::mapped_files(pid).unwrap();
    assert!(
        maps.iter().any(|m| canonical(m) == ntdll),
        "{ntdll:?} not among {} mapped files",
        maps.len()
    );
    // No window: the "first window" probe stays false.
    assert!(!windows::has_visible_window(&[pid]));

    // The helpers have their cwd in the prefix; the wineserver sits in its server directory.
    let pfx = canonical(s.prefix.pfx.as_path());
    let server_dir = leaks::server_dir(s.prefix.pfx.as_path()).unwrap();
    let mine = procinfo::snapshot_user(procinfo::current_uid()).unwrap();
    let helpers: Vec<String> = mine
        .iter()
        .filter(|p| p.info.pid != pid)
        .filter(|p| {
            p.cwd
                .as_ref()
                .is_some_and(|c| canonical(c).starts_with(&pfx))
        })
        .map(|p| p.exe_name().to_owned())
        .collect();
    eprintln!("helpers with cwd in the prefix: {helpers:?}");
    assert!(
        helpers
            .iter()
            .any(|h| h.eq_ignore_ascii_case("services.exe")),
        "{helpers:?}"
    );
    let wineserver = canonical(s.rt.wineserver.as_path());
    let servers: Vec<&procinfo::ProcSnapshot> = mine
        .iter()
        .filter(|p| p.path.as_ref().is_some_and(|x| canonical(x) == wineserver))
        .filter(|p| {
            p.cwd
                .as_ref()
                .is_some_and(|c| canonical(c) == canonical(&server_dir))
        })
        .collect();
    assert_eq!(
        servers.len(),
        1,
        "one wineserver in {}",
        server_dir.display()
    );

    // Stop the leader and see NOTE_EXIT (a non-blocking watch, as re-adoption uses).
    let kq = kqueue::Kqueue::new().unwrap();
    assert!(kq.watch_exit(pid).unwrap());
    child.signal_group(Signal::Kill).unwrap();
    let evs = kq.wait(Some(Duration::from_secs(10))).unwrap();
    assert!(
        evs.iter()
            .any(|ev| matches!(ev, kqueue::Event::ProcExit { pid: p, .. } if *p == pid)),
        "{evs:?}"
    );
    let st = child.wait_timeout(Duration::from_secs(5)).unwrap().unwrap();
    eprintln!("leader ended: {st:?}");

    writer.remove(e.shim.bundle.as_path()).unwrap();
    // `finish` runs `wineserver -k` in the prefix and sweeps it (helpers, server): no leak.
    case.finish().expect("no leaked Wine process");
}

/// A windowed GDI test app (no GPU) running as the shim: LaunchServices names it by the shim's
/// bundle id (the identity R1 measured with `lsappinfo`, read here in-process), and CGWindowList
/// sees its window, owned by the shim's pid, with no Screen Recording grant (§7.4 step 7).
#[tokio::test]
async fn shim_window_and_identity_are_seen() {
    window_and_identity(
        "shim_window_and_identity_are_seen",
        "inputtest.exe",
        fixtures::SIKARUGIR,
    )
    .await;
}

/// The 32-bit build of the same app keeps the shim's identity too: it runs in the shim's own
/// process (the runtime's `WINEARCH=wow64` quirk), not in a `start.exe /exec` child.
#[tokio::test]
async fn shim_window_and_identity_are_seen_32_bit() {
    window_and_identity(
        "shim_window_and_identity_are_seen_32_bit",
        "inputtest32.exe",
        fixtures::SIKARUGIR,
    )
    .await;
}

/// The same 32-bit case on Gcenx wine-devel 11.21 (the upstream lane), the only check of its
/// `WINEARCH=wow64` quirk on real Wine.
#[tokio::test]
async fn shim_window_and_identity_are_seen_32_bit_ups() {
    window_and_identity(
        "shim_window_and_identity_are_seen_32_bit_ups",
        "inputtest32.exe",
        fixtures::GCENX,
    )
    .await;
}

/// The same 32-bit case on winecx-gptk 4.8.1 (the CX fallback, macOS 26 and later), the only
/// check of its `WINEARCH=wow64` quirk on real Wine.
#[tokio::test]
async fn shim_window_and_identity_are_seen_32_bit_gptk() {
    window_and_identity(
        "shim_window_and_identity_are_seen_32_bit_gptk",
        "inputtest32.exe",
        GPTK,
    )
    .await;
}

/// `lsappinfo`'s `LSDisplayName` for `pid` (bounded): the name the process checked in with. The
/// whole record, through `wtm-sys`'s reader (unit-tested on macOS 26's and 27's forms): macOS 27's
/// `info -only name` no longer prints `"LSDisplayName"="…"`.
fn ls_app_name(pid: i32) -> Option<String> {
    wtm_sys::activation::ls_app_info_of_pid(pid, Duration::from_secs(10))?.name
}

/// The name LaunchServices gives the bundle, which Finder, the Dock and Cmd+Tab show:
/// `NSFileManager.displayNameAtPath:` through JXA (bounded), without a trailing `.app`.
fn ls_bundle_name(bundle: &Path) -> String {
    let script = "ObjC.import('Foundation'); function run(argv) { \
                  return ObjC.unwrap($.NSFileManager.defaultManager.displayNameAtPath(argv[0])); }";
    let out = spawn::run_tool(
        "/usr/bin/osascript",
        &["-l", "JavaScript", "-e", script, &bundle.to_string_lossy()],
        Duration::from_secs(30),
    )
    .unwrap();
    let name = out.stdout.trim();
    name.strip_suffix(".app").unwrap_or(name).to_owned()
}

/// One process of a case's Wine tree, as a poll saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TreeProc {
    ppid: i32,
    pgid: i32,
    /// What it runs: argv's `exe_name` (Wine: the Windows program), or `?<kernel name>` while its
    /// argv cannot be read.
    program: String,
    /// Its executable, as `rt:<path>` inside the runtime or `shim:<path>` inside the bundle.
    exe: String,
}

/// What [`window_and_identity`] saw of the case's Wine tree, poll by poll: which process ran
/// what, from which executable and under which parent; when the program's own log reached its
/// milestones; and every process that ran the program, or `start.exe`, outside the shim's pid
/// (a `start.exe /exec` hop). Printed at the end of the case and in its failures, so a failure
/// says which process ran the program instead of what the shim's pid was last read as.
struct TreeWatch {
    t0: Instant,
    pid: i32,
    program: String,
    pfx: PathBuf,
    roots: Vec<(&'static str, PathBuf)>,
    seen: std::collections::BTreeMap<i32, TreeProc>,
    milestones: Vec<&'static str>,
    hops: Vec<String>,
    lines: Vec<String>,
}

impl TreeWatch {
    fn new(t0: Instant, pid: i32, program: &str, s: &Setup, bundle: &Path) -> TreeWatch {
        TreeWatch {
            t0,
            pid,
            program: program.to_owned(),
            pfx: canonical(s.prefix.pfx.as_path()),
            roots: vec![
                ("rt", canonical(s.rt.root.as_path())),
                ("shim", canonical(bundle)),
            ],
            seen: Default::default(),
            milestones: Vec::new(),
            hops: Vec::new(),
            lines: Vec::new(),
        }
    }

    fn note(&mut self, what: impl std::fmt::Display) {
        let t = self.t0.elapsed().as_secs_f64();
        self.lines.push(format!("[{t:7.3}s] {what}"));
    }

    fn short(&self, p: &Path) -> String {
        let p = canonical(p);
        for (tag, root) in &self.roots {
            if let Ok(rest) = p.strip_prefix(root) {
                return format!("{tag}:{}", rest.display());
            }
        }
        p.display().to_string()
    }

    /// The case's Wine tree: the shim's pid and its descendants, and every process of ours whose
    /// executable lies in the runtime or the bundle, or whose cwd lies in the prefix (a Wine child
    /// is re-parented to launchd).
    fn tree(&self) -> std::collections::BTreeMap<i32, TreeProc> {
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        let uid = procinfo::current_uid();
        let infos: Vec<procinfo::ProcInfo> = procinfo::all_pids()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| procinfo::info(p).ok())
            .filter(|i| i.uid == uid && !i.zombie && i.pid != me)
            .collect();
        let mut ours = std::collections::BTreeSet::from([self.pid]);
        loop {
            let before = ours.len();
            for i in &infos {
                if ours.contains(&i.ppid) {
                    ours.insert(i.pid);
                }
            }
            if ours.len() == before {
                break;
            }
        }
        let mut out = std::collections::BTreeMap::new();
        for i in infos {
            let path = procinfo::path(i.pid).ok();
            let in_root = path.as_ref().is_some_and(|p| {
                let p = canonical(p);
                self.roots.iter().any(|(_, r)| p.starts_with(r))
            });
            let in_pfx = procinfo::cwd(i.pid)
                .ok()
                .is_some_and(|c| canonical(&c).starts_with(&self.pfx));
            if !(ours.contains(&i.pid) || in_root || in_pfx) {
                continue;
            }
            let program = match procinfo::args(i.pid) {
                Ok(a) => a
                    .argv
                    .first()
                    .map(|a0| procinfo::exe_name(a0).to_owned())
                    .unwrap_or_default(),
                Err(_) => format!("?{}", i.name),
            };
            let exe = path.map_or_else(|| "?".to_owned(), |p| self.short(&p));
            out.insert(
                i.pid,
                TreeProc {
                    ppid: i.ppid,
                    pgid: i.pgid,
                    program,
                    exe,
                },
            );
        }
        out
    }

    /// One poll: what changed in the tree, any hop, and the program's log milestones.
    fn poll(&mut self, log: &Path) {
        let now = self.tree();
        let gone: Vec<i32> = self
            .seen
            .keys()
            .filter(|p| !now.contains_key(p))
            .copied()
            .collect();
        for p in gone {
            let was = self.seen.remove(&p).map(|t| t.program).unwrap_or_default();
            self.note(format_args!("- {p} {was}"));
        }
        for (p, t) in &now {
            let mark = match self.seen.get(p) {
                None => "+",
                Some(old) if old != t => "~",
                Some(_) => continue,
            };
            let shim = if *p == self.pid {
                " (the shim's pid)"
            } else {
                ""
            };
            let line = format!(
                "{mark} {p} ppid {} pgid {} {} [{}]{shim}",
                t.ppid, t.pgid, t.program, t.exe
            );
            // The program in another process exec'ed outside the bundle (`start.exe /exec`'s
            // child runs the runtime's own loader). A fork child of the shim's pid shows the
            // shim's argv until it execs, so one still on the shim's executable is not a hop.
            let hop = t.program.eq_ignore_ascii_case("start.exe")
                || (*p != self.pid
                    && t.program.eq_ignore_ascii_case(&self.program)
                    && !t.exe.starts_with("shim:"));
            let entry = format!("{p} {} [{}]", t.program, t.exe);
            if hop && !self.hops.contains(&entry) {
                self.hops.push(entry);
            }
            self.note(line);
        }
        self.seen = now;
        let text = std::fs::read_to_string(log).unwrap_or_default();
        for (key, what) in [
            ("program=", "the program printed its first line"),
            (
                "logging for",
                "the program's window is up (its `logging for`)",
            ),
            ("time is up", "the program's 8 s are up"),
        ] {
            if !self.milestones.contains(&key) && text.contains(key) {
                self.milestones.push(key);
                self.note(what);
            }
        }
    }

    fn report(&self, probe: &WindowProbe) -> String {
        let mut all = self.lines.clone();
        all.extend(probe.notes.lock().unwrap().iter().cloned());
        all.sort();
        all.join("\n")
    }
}

/// The shim's first window by the product's rule (`wtm-supervisor`'s `os::windows` and
/// `session_window`: owned by the pid, on screen, not transparent, larger than 1x1), polled every
/// 100 ms on a thread of its own, as the product's window poll runs beside its exit poll (WP-3.2):
/// a slow WindowServer answer delays this fact only, never the LaunchServices and process polls.
/// Answers slower than 300 ms, and each window of the pid that is not visible, are kept for the
/// report: the shim's pid often has an off-screen 500x500 window, which the earlier any-window
/// match took for the program's in 19 of 48 passing runs. A window on a Space that is not shown
/// (another app's full-screen Space, 2026-11-09 05:51-05:56) is not on screen either, for this
/// probe as for the product's.
struct WindowProbe {
    found: std::sync::mpsc::Receiver<(Duration, windows::WindowInfo)>,
    notes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    hidden: std::sync::Arc<std::sync::Mutex<Vec<u32>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl WindowProbe {
    fn start(t0: Instant, pid: i32) -> WindowProbe {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let (tx, found) = std::sync::mpsc::channel();
        let notes = Arc::new(Mutex::new(Vec::new()));
        let hidden = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (notes2, hidden2, stop2) = (notes.clone(), hidden.clone(), stop.clone());
        std::thread::spawn(move || {
            let note = |what: String| {
                let at = t0.elapsed().as_secs_f64();
                notes2.lock().unwrap().push(format!("[{at:7.3}s] {what}"));
            };
            while !stop2.load(Ordering::Relaxed) {
                let c0 = Instant::now();
                let all = windows::all();
                let took = c0.elapsed();
                if took > Duration::from_millis(300) {
                    note(format!("a WindowServer answer took {took:?}"));
                }
                let its: Vec<windows::WindowInfo> =
                    all.into_iter().filter(|w| w.owner_pid == pid).collect();
                if let Some(w) = its.iter().find(|w| w.is_visible()) {
                    let _ = tx.send((t0.elapsed(), w.clone()));
                    return;
                }
                for w in its.iter().filter(|w| w.bounds.area() > 0) {
                    let mut seen = hidden2.lock().unwrap();
                    if !seen.contains(&w.id) {
                        seen.push(w.id);
                        note(format!("a window of the shim's pid, not visible: {w:?}"));
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        WindowProbe {
            found,
            notes,
            hidden,
            stop,
        }
    }

    /// For a failure with no window: whether the shim's pid had windows that were not visible.
    fn none_visible(&self) -> String {
        match self.hidden.lock().unwrap().len() {
            0 => String::new(),
            n => format!(
                " (the shim's pid had {n} window(s), none on screen: the screen may have shown \
                 another Space, such as another app's full-screen one)"
            ),
        }
    }
}

impl Drop for WindowProbe {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How long `wtm-supervisor` polls a session's identity at 250 ms (its `IDENTIFY_FOR`); after
/// that it polls at its 5 s Game Mode interval for the rest of the session. Only reported: a
/// later identity is still the product's.
const SUPERVISOR_FAST_IDENTIFY: Duration = Duration::from_secs(30);

/// A windowed program running as the shim: its pid is the program (no `start.exe /exec` hop, a
/// 32-bit one included), LaunchServices names it by the shim's bundle id and title, and
/// CGWindowList sees its window. The program starts as the product's launch starts a game on a
/// new shim, after the shim's pre-warm. The facts are polled at 100 ms while the program runs
/// (8 s): the process tree and LaunchServices on this task, the window on [`WindowProbe`]'s
/// thread, after [`wtm_it::open_window_server`] has paid this process's own WindowServer
/// connection.
async fn window_and_identity(name: &str, exe: &str, runtime: &str) {
    let Some(mut case) = start(name) else {
        return;
    };
    let app = match wtm_it::testapp(exe) {
        Ok(p) => p,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    let s = match setup_on(&mut case, "win", runtime).await {
        Ok(s) => s,
        // Sikarugir is every game's lane: this Mac must be able to run it.
        Err(why) if runtime == fixtures::SIKARUGIR => panic!("{why}"),
        Err(why) => return wtm_it::skipped(&why),
    };
    eprintln!("runtime {runtime}: {exe}");
    let apps = s.prefix.pfx.as_path().join("drive_c/testapps");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::copy(&app, apps.join(exe)).unwrap();
    let writer = ShimWriter::new(case.dir().join("shims")).with_namespace(IT_NAMESPACE);
    let title = "wintomac shim window";
    let target = ShimTarget::game("shim-window", title).unwrap();
    let e = writer.ensure(&target, &s.rt, Some(&icon())).unwrap();
    let bundle_name = ls_bundle_name(e.shim.bundle.as_path());

    let log = case.dir().join(format!("logs/{exe}.log"));
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let exec = GuardedExec::new(
        e.shim.executable.clone(),
        vec![
            format!("C:\\testapps\\{exe}"),
            "--seconds".into(),
            "8".into(),
            "--width".into(),
            "400".into(),
            "--height".into(),
            "300".into(),
            "--quiet-mouse".into(),
        ],
        prefix_env(&s),
        Some(UnixPath::new(&apps).unwrap()),
    )
    .unwrap();
    eprintln!(
        "WINEARCH in the prefix env: {:?}",
        prefix_env(&s).get("WINEARCH")
    );
    // The product's launch pre-warms a new shim before it spawns the game (`sessions::prewarm`).
    // The new cdhash's first exec waits there for its Gatekeeper scan, which queues behind every
    // other new binary on the Mac (49.6 s here once, behind another worktree's build).
    let pw = e.prewarm.clone().expect("a new shim is not pre-warmed yet");
    let warm_log = case.dir().join("logs/prewarm.log");
    let warm = prewarm(&mut case, &s, &writer, &pw, &warm_log, |_| {}).await;
    let ws = wtm_it::open_window_server(wtm_it::WINDOW_SERVER_BOUND);
    // And its LaunchServices connection (fast: well under 10 ms in every run measured).
    let _ = wtm_sys::activation::is_running_app(i32::try_from(std::process::id()).unwrap());
    eprintln!("this process's WindowServer connection took {ws:?}");
    let t0 = Instant::now();
    let mut child = spawn::spawn(&exec, SpawnOptions::game(&log)).unwrap();
    let pid = child.pid();
    case.record_pid(u32::try_from(pid).unwrap());
    let probe = WindowProbe::start(t0, pid);
    let mut tree = TreeWatch::new(t0, pid, exe, &s, e.shim.bundle.as_path());
    tree.note(format_args!(
        "spawned {pid} (before it: the pre-warm took {warm:?}, this process's WindowServer \
         connection {ws:?})"
    ));

    // Poll at 100 ms (the product polls windows at 1 Hz, identity at 4 Hz) until both facts are
    // seen. What the shim's pid runs is kept with the time it was read.
    let (mut identity, mut app_name, mut identified_at) = (None, None, None);
    let mut window: Option<(Duration, windows::WindowInfo)> = None;
    let mut ran: Option<(String, Duration)> = None;
    while identity.is_none() || window.is_none() {
        let it0 = Instant::now();
        tree.poll(&log);
        if let Some(p) = procinfo::snapshot(pid) {
            ran = Some((p.exe_name().to_owned(), t0.elapsed()));
        }
        let mut named = Duration::ZERO;
        if identity.is_none() && wtm_sys::activation::is_running_app(pid) {
            identity = wtm_sys::activation::bundle_id_of(pid);
            let n0 = Instant::now();
            app_name = ls_app_name(pid);
            named = n0.elapsed();
            identified_at = Some(t0.elapsed());
            tree.note(format_args!("identified: {identity:?}, named {app_name:?}"));
        }
        if window.is_none()
            && let Ok((at, w)) = probe.found.try_recv()
        {
            tree.note(format_args!("the shim's window (seen at {at:?}): {w:?}"));
            window = Some((at, w));
        }
        let took = it0.elapsed().saturating_sub(named);
        if took > Duration::from_millis(300) {
            tree.note(format_args!(
                "slow poll (tree, snapshot, LaunchServices): {took:?}"
            ));
        }
        if let Some(st) = child.try_wait().unwrap() {
            tree.note(format_args!("the shim's pid exited: {st:?}"));
            // Without `WINEARCH=wow64` a 32-bit program ends here, after its 8 s: the shim's pid
            // ran `start.exe /exec`, which waits for the program in its child (bundle-less, so
            // neither the identity nor the window is the shim's) and exits with its code.
            let hint = if tree.hops.is_empty() {
                ""
            } else {
                " (a `start.exe /exec` hop: the runtime's WINEARCH=wow64 quirk is missing or has \
                 no effect)"
            };
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            panic!(
                "{exe} exited ({st:?}) after {:?} before identity {identity:?} and window \
                 {window:?}{}; the shim's pid was last read as {ran:?}; outside it: {:?}{hint}\n\
                 {}\n{text}",
                t0.elapsed(),
                if window.is_none() {
                    probe.none_visible()
                } else {
                    String::new()
                },
                tree.hops,
                tree.report(&probe)
            );
        }
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "identity {identity:?}, window {window:?}{} after 60 s (screen locked: {}); the \
             shim's pid runs {ran:?}\n{}",
            if window.is_none() {
                probe.none_visible()
            } else {
                String::new()
            },
            wtm_sys::screenlock::is_locked(),
            tree.report(&probe)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tree.poll(&log);
    let report = tree.report(&probe);
    eprintln!("{report}");
    // The shim's own process is the program, a 32-bit one included: no `start.exe /exec` hop.
    let leader = procinfo::snapshot(pid).map(|p| p.exe_name().to_owned());
    eprintln!(
        "the shim's pid runs {leader:?}; outside it: {:?}; identified after {identified_at:?} \
         (within the supervisor's {SUPERVISOR_FAST_IDENTIFY:?} at 250 ms: {}), window after {:?}",
        tree.hops,
        identified_at.is_some_and(|t| t <= SUPERVISOR_FAST_IDENTIFY),
        window.as_ref().map(|(at, _)| at)
    );
    assert_eq!(identity.as_deref(), Some(e.shim.bundle_id.as_str()));
    assert_eq!(app_name.as_deref(), Some(title), "LSDisplayName");
    assert_eq!(
        bundle_name, title,
        "the bundle's display name (Finder, Dock, Cmd+Tab)"
    );
    assert!(
        leader
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case(exe)),
        "the shim's pid runs {leader:?}, not {exe}\n{report}"
    );
    assert!(
        tree.hops.is_empty(),
        "ran outside the shim's pid: {:?}\n{report}",
        tree.hops
    );
    drop(probe);
    let (_, w) = window.unwrap();
    assert!(w.bounds.width >= 300 && w.bounds.height >= 200, "{w:?}");
    let locked = wtm_sys::screenlock::is_locked();
    let visible = windows::has_visible_window(&[pid]);
    eprintln!("screen locked: {locked}; visible on screen: {visible}");
    if !locked {
        assert!(visible, "an unlocked screen shows the window on screen");
    }

    // Let it finish on its own (8 s), bounded.
    let st = tokio::task::spawn_blocking(move || {
        let st = child.wait_timeout(Duration::from_secs(60)).unwrap();
        if st.is_none() {
            let _ = child.signal_group(Signal::Kill);
            let _ = child.wait_timeout(Duration::from_secs(5));
        }
        st
    })
    .await
    .unwrap();
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(st.is_some(), "{exe} hung:\n{text}");
    assert!(text.contains("PASS input"), "{text}");
    writer.remove(e.shim.bundle.as_path()).unwrap();
    case.finish().expect("no leaked Wine process");
}
