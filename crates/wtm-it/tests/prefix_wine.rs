//! WP-1.2 Wine cases (T3, `cargo xtask it -- -E 'test(prefix_)'`): the product template on
//! Sikarugir, a Scoped prefix running hello64/hello32 with fonts, PrefixLink revert, `wineboot -u`
//! over PrefixLink symlinks (the WP-0R.3 regression), and `MigratePrefix` `InPlaceUpgrade`.
//!
//! Every Wine run goes through a `WineCase` (the dev Wine lock, the R27 quiet check, `wineserver
//! -k` and the leak sweep afterwards) and the product's `PrefixProcesses`: WP-1.5's supervisor
//! ([`supervisor`]), sharing the case's Wine lock and drained (clean) before the case ends. The
//! prefixes a case makes are registered with it, and the sweep counts every process of the
//! runtimes it used, so the template build's throwaway build and probe clones are covered too.
//!
//! Runtimes and renderers are **installed store trees** read as the product reads them
//! (`StoreTrees`: `artifacts/<kind>/<name>-<sha8>`, read-only, committed by `receipt.toml`), with
//! `wtm-runtime`'s own facts ([`store_trees`]): the dev data root's store (`$DEV/home`, where
//! `wintomac artifacts import-local "$DEV/downloads"` installs the onboarding set), else this
//! suite's own store under `$DEV/it/cache/wp12/`, into which WP-1.1's install transaction adopts
//! the `$DEV/downloads` archive of any onboarding build the dev root lacks. dappermint is
//! installed on demand (the import only keeps its archive): when neither store has it, the
//! migration case takes its `DevArtifacts` tree (the sha-verified extraction under
//! `$DEV/runtimes`) rather than a 1.3 GB install that the store's 5 GB free-space reserve may
//! refuse. The dev root is read through its receipts only, so this build never migrates that
//! database. The product template is built once under `$DEV/it/cache/wp12/`
//! and cloned per case (APFS clones cost no disk); `prefix_template_build_sik` always builds a
//! fresh one.
#![cfg(feature = "wine-it")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_fetch::{FetchOptions, Fetcher, InstallRequest, InstallSpec, Installer};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::catalog::Catalog;
use wtm_model::*;
use wtm_prefix::create::{CreateRequest, Owner};
use wtm_prefix::probe::ProbeEnv;
use wtm_prefix::template::{Builder, Built};
use wtm_prefix::{OfflineHive, fsops, layout, link, migrate, reconcile};
use wtm_runtime::canary::{self, TestApps};
use wtm_runtime::{ArtifactTrees, FnTrees, StoreTrees};
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::DevArtifacts;
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

const SIK: &str = "runtime/sikarugir-11.0_1";
const DAPPERMINT: &str = "runtime/dappermint-winecx-gptk-4.8.1";

fn catalog() -> Catalog {
    wtm_catalog::compiled().unwrap().catalog().clone()
}

fn dev() -> DevArtifacts {
    DevArtifacts::from_env(catalog()).unwrap()
}

/// The store builds these cases read: the onboarding set (Sikarugir, its Gcenx provider, the
/// canaries' renderers, DXVK-macOS, WineMetalGL, cnc-ddraw).
fn needed() -> Vec<ArtifactId> {
    catalog().onboarding_set()
}

/// On-demand builds that may come from their `DevArtifacts` tree (see the module docs).
const ON_DEMAND: [&str; 1] = [DAPPERMINT];

/// Installed store trees (see the module docs): `$DEV/home`'s, else this suite's own store, where
/// any missing build is installed first through WP-1.1's `Installer` from `$DEV/downloads`.
async fn store_trees(d: &DevArtifacts) -> Arc<dyn ArtifactTrees> {
    let c = catalog();
    let home = StoreTrees::new(d.dev_dir().join("home"));
    let own_data = cache_data(d);
    let own = StoreTrees::new(&own_data);
    let missing: Vec<InstallSpec> = needed()
        .iter()
        .filter(|id| {
            let a = c.artifact_ref(id).unwrap();
            home.root(&a).is_none() && own.root(&a).is_none()
        })
        .map(|id| InstallSpec::from_catalog(&c, id).unwrap())
        .collect();
    if !missing.is_empty() {
        let store = wtm_store::Store::open(wtm_store::Paths::custom(&own_data)).unwrap();
        let inst = Installer::new(
            Arc::new(store),
            Fetcher::new(FetchOptions::default()).unwrap(),
        );
        for spec in &missing {
            let archive = d.archive(spec.id()).unwrap();
            eprintln!("installing {} from {}", spec.id(), archive.display());
            let mut req = InstallRequest::new(spec);
            req.adopt = Some(&archive);
            inst.install(req, &JobCx::detached()).await.unwrap();
        }
    }
    let d = d.clone();
    Arc::new(FnTrees(move |a: &ArtifactRef| {
        home.root(a).or_else(|| own.root(a)).or_else(|| {
            ON_DEMAND
                .contains(&a.id.as_str())
                .then(|| d.tree(&a.id))
                .flatten()
                .and_then(|p| UnixPath::new(p).ok())
        })
    }))
}

/// The committed tree of `id`.
fn tree(t: &dyn ArtifactTrees, id: &str) -> PathBuf {
    let a = catalog()
        .artifact_ref(&ArtifactId::new(id).unwrap())
        .unwrap();
    t.root(&a)
        .unwrap_or_else(|| panic!("{id} is installed"))
        .as_path()
        .to_path_buf()
}

/// The product's runtime facts (`GST_REGISTRY` under `data`) for an installed runtime.
fn runtime(t: &dyn ArtifactTrees, id: &str, data: &Path) -> InstalledRuntime {
    let c = catalog();
    let spec = c
        .runtime_specs()
        .into_iter()
        .find(|s| s.artifact.id.as_str() == id)
        .unwrap();
    let rt = wtm_runtime::installed_runtime(&spec, &c, t, data).unwrap();
    wtm_runtime::facts::ensure_cache_dirs(&rt).unwrap();
    rt
}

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

fn apps() -> TestApps {
    let repo = wtm_it::repo_root();
    TestApps::new(repo.join("testapps/bin"), Some(repo.join("testapps")))
}

fn session() -> UserSession {
    fixtures::current_session().unwrap()
}

/// The shared data root of these cases' cached product templates.
fn cache_data(d: &DevArtifacts) -> PathBuf {
    d.dev_dir().join("it/cache/wp12")
}

/// The product's `PrefixProcesses` for a case: a supervisor over `<case>/sup` (journal) and
/// `<case>/logs`, holding the case's Wine lock (re-entered, as the case is its holder).
fn supervisor(case: &WineCase) -> Supervisor {
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let cfg = SupervisorConfig::new(
        session(),
        &case.dir().join("sup"),
        &case.dir().join("logs"),
        catalog().signatures.clone(),
    )
    .with_lock(lock);
    Supervisor::new(cfg)
}

/// Drains the supervisor (every server it started ends) and asserts nothing was left.
async fn drain(sup: &Supervisor) {
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(report.is_clean(), "{report:?}");
}

fn probe_env<'a>(
    host: &'a dyn PrefixProcesses,
    rt: &'a InstalledRuntime,
    dir: &Path,
) -> ProbeEnv<'a> {
    ProbeEnv {
        host,
        runtime: rt,
        scratch: dir.to_path_buf(),
        logs: dir.join("probe-logs"),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    }
}

/// The product template for `rt` under `data` (built when missing or `rebuild`).
async fn template(
    exec: &dyn PrefixProcesses,
    t: &dyn ArtifactTrees,
    rt: &InstalledRuntime,
    data: &Path,
    rebuild: bool,
) -> Built {
    let s = session();
    let (canaries, skipped) = canary::template_canaries(&catalog(), rt, t, &apps());
    assert!(
        skipped.is_empty(),
        "every template canary can run here: {skipped:?}"
    );
    let b = Builder {
        data,
        runtime: rt,
        env: probe_env(exec, rt, &wtm_runtime::template::templates_dir(data)),
        owner: Owner {
            user: &s.user,
            home: s.home.as_path(),
        },
        canaries,
        skipped,
    };
    wtm_prefix::template::ensure(&b, rebuild).await.unwrap()
}

/// A prefix cloned from the template into `dir`.
fn clone_prefix(
    t: &InstalledPrefix,
    rt: &InstalledRuntime,
    dir: &Path,
    id: &str,
    drives: DrivePolicy,
) -> InstalledPrefix {
    let s = session();
    let req = CreateRequest {
        id: PrefixId::new(id).unwrap(),
        role: PrefixRole::Scratch,
        drives,
        user_dirs: UserDirPolicy::RealDirs,
    };
    let owner = Owner {
        user: &s.user,
        home: s.home.as_path(),
    };
    wtm_prefix::create::from_template(t, rt, &dir.join(id), &req, &owner)
        .unwrap()
        .prefix
}

fn read_text(p: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).replace('\r', "")
}

/// `BuildTemplate` from scratch on Sikarugir: `wineboot -i` with mscoree/mshtml disabled,
/// wine-mono's support package (step 2b, WP-3.3), the profile, all five canaries pass, no Wine
/// process is left (§9.1, WP-1.2 tasks 3 and 9).
#[tokio::test]
async fn prefix_template_build_sik() {
    let d = dev();
    let t = store_trees(&d).await;
    let Some(mut case) = start("prefix_template_build_sik") else {
        return;
    };
    let data = case.dir().join("data");
    let rt = runtime(t.as_ref(), SIK, &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let started = Instant::now();
    let built = template(&exec, t.as_ref(), &rt, &data, true).await;
    let elapsed = started.elapsed();
    eprintln!(
        "template_build_ms={} report={:?}",
        elapsed.as_millis(),
        built.report
    );
    assert!(built.report.ready, "{:#?}", built.canaries);
    assert_eq!(built.report.results.len(), 5);
    for r in &built.canaries {
        assert!(
            r.result.passed,
            "{} failed: {} ({})",
            r.result.canary,
            r.verdict,
            r.log.display()
        );
    }
    let pfx = built.prefix.pfx.as_path();
    let sys = OfflineHive::load(&pfx.join("system.reg")).unwrap();
    // Profile r4 (Wine's crash prompt): Wine's own `Auto=1` in both views, so a crash goes
    // straight to the debugger that `winedbg.exe=d` refuses instead of asking "Do you wish to
    // debug it?"; `wineboot -i`'s `Debugger` value is deleted.
    for key in wtm_prefix::profile::AEDEBUG_KEYS {
        assert_eq!(sys.get(key, "Auto"), Some(RegData::Sz("1".into())), "{key}");
        assert_eq!(sys.get(key, "Debugger"), None, "{key}");
    }
    let user = OfflineHive::load(&pfx.join("user.reg")).unwrap();
    for dll in ["winemenubuilder.exe", "winedbg.exe"] {
        assert_eq!(
            user.get(wtm_prefix::profile::DLL_OVERRIDES, dll),
            Some(RegData::Sz(String::new())),
            "{dll}"
        );
    }
    // §11.4's `Global` native-feel defaults (contract-changes WP-1.3b item 9).
    for (v, want) in [
        ("LeftOptionIsAlt", "y"),
        ("RightOptionIsAlt", "y"),
        ("LeftCommandIsCtrl", "n"),
        ("RightCommandIsCtrl", "n"),
        ("RetinaMode", "n"),
    ] {
        assert_eq!(
            user.get("Software\\Wine\\Mac Driver", v),
            Some(RegData::Sz(want.into())),
            "{v}"
        );
    }
    assert_eq!(
        user.get("Control Panel\\Desktop", "LogPixels"),
        Some(RegData::Dword(96))
    );
    // The runtime is the store's read-only tree.
    assert!(
        rt.root
            .as_path()
            .starts_with(d.dev_dir().join("home/artifacts"))
            || rt
                .root
                .as_path()
                .starts_with(cache_data(&d).join("artifacts"))
    );
    let s = session();
    for dir in wtm_prefix::userdirs::ALL {
        assert_eq!(
            wtm_prefix::userdirs::state(pfx, &s.user, dir),
            wtm_prefix::userdirs::DirState::Real,
            "{dir:?}"
        );
    }
    // mshtml stayed disabled during wineboot -i (no Wine Gecko), and mscoree too, so step 2b
    // (TEMPLATE_REV 3, WP-3.3) installed wine-mono's support package instead: the .NET 4 and XNA
    // setup keys the redistributable checks read (contract-changes "WP-3.4" item 5).
    assert!(
        sys.find_strings("Wine Gecko").is_empty(),
        "Wine Gecko was installed by wineboot -i"
    );
    assert_eq!(
        built.mono,
        wtm_prefix::template::MonoSupport::Installed,
        "{:?}",
        built.phases
    );
    assert_eq!(
        sys.get(wtm_prefix::template::NDP4_FULL_KEY, "Install"),
        Some(RegData::Dword(1))
    );
    assert_eq!(
        sys.get("Software\\Microsoft\\XNA\\Framework\\v4.0", "Installed"),
        Some(RegData::Dword(1))
    );
    eprintln!("template phases: {:?}", built.phases);
    drain(&exec).await;
    case.finish().unwrap();
}

/// A Scoped prefix (no `z:`, `d:` → the test apps) runs hello64 and hello32 by DOS path, and
/// fonts load: Wine's font set initialises with no `err:font`, and every font value in the
/// registry names a file that exists (§9.4, WP-1.2 task 8).
#[tokio::test]
async fn prefix_scoped_hello_and_fonts_sik() {
    let d = dev();
    let store = store_trees(&d).await;
    let Some(mut case) = start("prefix_scoped_hello_and_fonts_sik") else {
        return;
    };
    let data = cache_data(&d);
    let rt = runtime(store.as_ref(), SIK, &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let t = template(&exec, store.as_ref(), &rt, &data, false).await;
    let bin = apps().bin;
    let p = clone_prefix(
        &t.prefix,
        &rt,
        case.dir(),
        "s-scoped-67e29fb3",
        DrivePolicy::Scoped {
            map: vec![DriveMap {
                letter: DriveLetter::D,
                target: UnixPath::new(&bin).unwrap(),
            }],
        },
    );
    case.wine_prefix(&p, &rt, &session());
    let pfx = p.pfx.as_path();
    assert!(std::fs::symlink_metadata(pfx.join("dosdevices/z:")).is_err());
    exec.attach(&p, &rt).await.unwrap();
    let io = SessionIo {
        dir: UnixPath::new(case.dir()).unwrap(),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    };
    let mut extra = EnvSet::new();
    extra
        .set("WINEDEBUG", "err+font,fixme-all", EnvSource::Diagnostics)
        .unwrap();
    for (app, args) in [
        ("hello64.exe", vec![]),
        ("hello32.exe", vec![]),
        // A GDI window: user32 and win32u load the font set.
        (
            "d3d9tri32.exe",
            [
                "--frames",
                "30",
                "--width",
                "320",
                "--height",
                "200",
                "--timeout",
                "30",
            ]
            .map(String::from)
            .to_vec(),
        ),
    ] {
        let log = case.dir().join(format!("{app}.log"));
        let spec = ProcessSpec {
            prefix: p.meta.id.clone(),
            program: Program {
                exe: DosPath::new(format!("D:\\{app}")).unwrap(),
                args,
                cwd: None,
            },
            extra_env: extra.clone(),
            launch_model: LaunchModel::Plain,
            class: ProcClass::Tool,
            qos: Qos::UserInitiated,
            log: UnixPath::new(&log).unwrap(),
            ready: ReadyProbe::LogLine {
                contains: "PASS ".into(),
            },
            ready_deadline: Millis::from_secs(60),
        };
        let r = exec.spawn(spec, &io).await;
        let text = read_text(&log);
        assert!(r.is_ok(), "{app}: {r:?}\n{text}");
        let errs: Vec<&str> = text.lines().filter(|l| l.contains("err:font")).collect();
        assert!(errs.is_empty(), "{app}: {errs:?}");
    }
    exec.stop(&p.meta.id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    // The fonts Wine registered: every one resolves to a file on this Mac.
    let sys = OfflineHive::load(&pfx.join("system.reg")).unwrap();
    let key = "Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";
    let names = sys.value_names(key);
    assert!(names.len() > 20, "{} fonts registered", names.len());
    let mut wine_fonts = 0;
    for n in names {
        let Some(RegData::Sz(v)) = sys.get(key, n) else {
            continue;
        };
        let Some(host) = host_path(&v, pfx) else {
            continue;
        };
        if host.starts_with(rt.root.as_path()) {
            wine_fonts += 1;
            eprintln!("wine font: {n} = {v}");
        }
        assert!(host.exists(), "{n} = {v} ({})", host.display());
    }
    // Wine's font init ran in the Scoped prefix: with no `z:`, it re-registered its own fonts
    // under their NT names (`\??\unix\…`), and every one is a file.
    assert!(wine_fonts > 0, "Wine's own fonts are registered");
    let user = OfflineHive::load(&pfx.join("user.reg")).unwrap();
    assert!(
        !user.find_strings("\\??\\unix\\").is_empty(),
        "win32u re-registered the runtime's fonts without z:"
    );
    drain(&exec).await;
    case.finish().unwrap();
}

/// The host path a registry font path names: `Z:\…`, `\\?\unix\…` and `\??\unix\…` are host
/// paths; `C:\…` is in the prefix.
fn host_path(v: &str, pfx: &Path) -> Option<PathBuf> {
    let unix = |rest: &str| Some(PathBuf::from(rest.replace('\\', "/")));
    // `\\?\unix\…` (Win32) and `\??\unix\…` (NT, what Wine writes for its own fonts when no
    // drive maps them, as in a Scoped prefix [M]).
    for nt in ["\\\\?\\unix", "\\??\\unix"] {
        if let Some(rest) = v.strip_prefix(nt) {
            return unix(rest);
        }
    }
    if let Some(rest) = v.strip_prefix("Z:") {
        return unix(rest);
    }
    if let Some(rest) = v.strip_prefix("C:\\").or_else(|| v.strip_prefix("c:\\")) {
        return Some(pfx.join("drive_c").join(rest.replace('\\', "/")));
    }
    // A bare file name (`coure.fon`) is wine.inf's name mapping, not a file Wine ships.
    None
}

/// A writable APFS clone of a read-only store tree (clones keep modes, §5 rule 10).
fn writable_clone(src: &Path, dst: &Path) -> PathBuf {
    fsops::clone_tree(src, dst).unwrap();
    wtm_sys::clonefile::make_writable(dst, true).unwrap();
    dst.to_path_buf()
}

fn sha_of(p: &Path) -> String {
    link::sha256_file(p).unwrap().to_hex()
}

/// PrefixLink apply then revert leaves Wine's files byte-identical: DXVK-macOS's native DLLs
/// (unstamped) and WineMetalGL's stamped `winemetalgl.dll` (CCR-0.5-2), both from the read-only
/// store, into system32 and syswow64; a writable stamped target is refused (§9.2, WP-1.2 task 6).
#[tokio::test]
async fn prefix_link_revert_byte_identical() {
    let d = dev();
    let store = store_trees(&d).await;
    let Some(mut case) = start("prefix_link_revert_byte_identical") else {
        return;
    };
    let data = cache_data(&d);
    let rt = runtime(store.as_ref(), SIK, &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let t = template(&exec, store.as_ref(), &rt, &data, false).await;
    let mut p = clone_prefix(
        &t.prefix,
        &rt,
        case.dir(),
        "s-links-67e29fb3",
        DrivePolicy::Open,
    );
    // Straight into the read-only store (§5 rule 10), as the planner's links are.
    let dxvk = tree(store.as_ref(), "renderer/dxvk-macos-1.10.3-20230507");
    let wmgl = tree(store.as_ref(), "renderer/winemetalgl-3.9.0");
    let mut links = Vec::new();
    for (arch, dir) in [(Bitness::X64, "x64"), (Bitness::X86, "x32")] {
        for n in ["d3d11", "dxgi", "d3d10core"] {
            links.push(DllLink {
                name: DllName::new(n).unwrap(),
                arch,
                target: UnixPath::new(
                    dxvk.join(format!("dxvk-macOS-async-v1.10.3-20230507/{dir}/{n}.dll")),
                )
                .unwrap(),
                target_sha256: None,
            });
        }
    }
    for (arch, dir) in [
        (Bitness::X64, "x86_64-windows"),
        (Bitness::X86, "i386-windows"),
    ] {
        for n in ["opengl32", "winemetalgl"] {
            links.push(DllLink {
                name: DllName::new(n).unwrap(),
                arch,
                target: UnixPath::new(
                    wmgl.join(format!("winemetalgl-3.9.0-x86_64/module/{dir}/{n}.dll")),
                )
                .unwrap(),
                target_sha256: None,
            });
        }
    }
    let pfx = p.pfx.as_path().to_path_buf();
    let slots: Vec<PathBuf> = links
        .iter()
        .map(|l| link::slot(&pfx, &l.name, l.arch))
        .collect();
    let before: Vec<Option<String>> = slots
        .iter()
        .map(|s| s.is_file().then(|| sha_of(s)))
        .collect();
    assert!(
        before.iter().filter(|b| b.is_some()).count() >= 6,
        "Wine ships d3d11/dxgi/opengl32"
    );
    // A writable copy of the stamped file is refused.
    let wmgl_rw = writable_clone(&wmgl, &case.dir().join("rw-winemetalgl"));
    let stamped_rw = DllLink {
        target: UnixPath::new(
            wmgl_rw.join("winemetalgl-3.9.0-x86_64/module/x86_64-windows/winemetalgl.dll"),
        )
        .unwrap(),
        ..links[6].clone()
    };
    assert!(matches!(
        link::apply(&mut p, &stamped_rw),
        Err(wtm_prefix::PrefixError::InvalidInput(_))
    ));
    let ops: Vec<PrefixOp> = links.iter().cloned().map(PrefixOp::Link).collect();
    let s = session();
    let owner = Owner {
        user: &s.user,
        home: s.home.as_path(),
    };
    reconcile::reconcile(&mut p, &ops, &owner, None)
        .await
        .unwrap();
    for (s, l) in slots.iter().zip(&links) {
        assert_eq!(std::fs::read_link(s).unwrap(), l.target.as_path());
    }
    assert_eq!(
        layout::load(p.dir.as_path())
            .unwrap()
            .meta
            .overlay
            .links
            .len(),
        10
    );
    reconcile::reconcile(&mut p, &[], &owner, None)
        .await
        .unwrap();
    let after: Vec<Option<String>> = slots
        .iter()
        .map(|s| {
            let m = std::fs::symlink_metadata(s).ok()?;
            assert!(
                !m.file_type().is_symlink(),
                "{} is still a link",
                s.display()
            );
            Some(sha_of(s))
        })
        .collect();
    assert_eq!(after, before, "Wine's files are back byte-identical");
    assert!(p.meta.overlay.links.is_empty());
    drain(&exec).await;
    case.finish().unwrap();
}

/// `wineboot -u` over PrefixLink symlinks matches the M0-R verdict (WP-0R.3: `verdict: kept`,
/// `verdict_builtin: kept`): the unstamped cnc-ddraw link and the stamped `winemetalgl.dll` link,
/// both into the read-only store, are still links to unchanged targets afterwards, while
/// `wineboot -u` did run its DLL pass (a deleted control DLL comes back). Reconcile then finds
/// nothing to do (WP-1.2 task 8, CCR-0R.3-2).
#[tokio::test]
async fn prefix_wineboot_u_keeps_links_sik() {
    let d = dev();
    let store = store_trees(&d).await;
    let Some(mut case) = start("prefix_wineboot_u_keeps_links_sik") else {
        return;
    };
    let data = cache_data(&d);
    let rt = runtime(store.as_ref(), SIK, &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let t = template(&exec, store.as_ref(), &rt, &data, false).await;
    let mut p = clone_prefix(
        &t.prefix,
        &rt,
        case.dir(),
        "s-wbu-67e29fb3",
        DrivePolicy::Open,
    );
    let ddraw = tree(store.as_ref(), "renderer/cnc-ddraw-7.1.0.0");
    let wmgl = tree(store.as_ref(), "renderer/winemetalgl-3.9.0");
    let links = [
        DllLink {
            name: DllName::new("ddraw").unwrap(),
            arch: Bitness::X86,
            target: UnixPath::new(ddraw.join("ddraw.dll")).unwrap(),
            target_sha256: None,
        },
        DllLink {
            name: DllName::new("winemetalgl").unwrap(),
            arch: Bitness::X64,
            target: UnixPath::new(
                wmgl.join("winemetalgl-3.9.0-x86_64/module/x86_64-windows/winemetalgl.dll"),
            )
            .unwrap(),
            target_sha256: None,
        },
    ];
    assert!(link::is_wine_stamped(links[1].target.as_path()).unwrap());
    assert!(!link::is_wine_stamped(links[0].target.as_path()).unwrap());
    let ops: Vec<PrefixOp> = links.iter().cloned().map(PrefixOp::Link).collect();
    let s = session();
    let owner = Owner {
        user: &s.user,
        home: s.home.as_path(),
    };
    reconcile::reconcile(&mut p, &ops, &owner, None)
        .await
        .unwrap();
    let shas: Vec<String> = links.iter().map(|l| sha_of(l.target.as_path())).collect();
    // The control: Wine's DLL pass must put a deleted builtin back.
    let control = p.pfx.as_path().join("drive_c/windows/syswow64/ddrawex.dll");
    let control_sha = sha_of(&control);
    std::fs::remove_file(&control).unwrap();
    case.wine_prefix(&p, &rt, &session());
    let h = exec.attach(&p, &rt).await.unwrap();
    let out = exec
        .run_tool(
            &h,
            WineTool::Wineboot(WinebootMode::Update),
            Duration::from_secs(240),
        )
        .await
        .unwrap();
    exec.stop(&p.meta.id, StopTarget::All, StopMode::Kill)
        .await
        .unwrap();
    assert!(!out.timed_out, "{}", read_text(out.log.as_path()));
    assert_eq!(
        sha_of(&control),
        control_sha,
        "wineboot -u ran its DLL pass"
    );
    for (l, sha) in links.iter().zip(&shas) {
        let e = p
            .meta
            .overlay
            .links
            .iter()
            .find(|e| e.name == l.name && e.arch == l.arch)
            .unwrap();
        assert_eq!(
            link::check(p.pfx.as_path(), e),
            link::LinkState::Healthy,
            "verdict kept for {}/{}",
            l.arch.as_str(),
            l.name
        );
        assert_eq!(&sha_of(l.target.as_path()), sha);
    }
    let r = reconcile::reconcile(&mut p, &ops, &owner, None)
        .await
        .unwrap();
    assert!(r.is_noop(), "{r:?}");
    // The M0-R report this regresses.
    let report =
        std::fs::read_to_string(wtm_it::repo_root().join("docs/design/m0r/wineboot-u.md")).unwrap();
    assert!(report.contains("verdict: kept\n") && report.contains("verdict_builtin: kept\n"));
    drain(&exec).await;
    case.finish().unwrap();
}

/// `MigratePrefix` `InPlaceUpgrade` from Sikarugir to dappermint (both CX, both msync; macOS 26
/// only): snapshot, `wineboot -u` under the new runtime, re-applied ops, a hello64 probe, commit
/// (§8.5, WP-1.2 task 7). Then a migration whose probe fails rolls back to the snapshot.
#[tokio::test]
async fn prefix_migrate_in_place_sik() {
    let host = wtm_runtime::host::host_macos().unwrap();
    if host < MacVersion::new(26, 0, 0) {
        wtm_it::skipped("dappermint needs macOS 26");
        return;
    }
    // Installs first (when the dev root lacks a build), outside the case's Wine lock.
    let d = dev();
    let store = store_trees(&d).await;
    let Some(mut case) = start("prefix_migrate_in_place_sik") else {
        return;
    };
    let data = cache_data(&d);
    let rt = runtime(store.as_ref(), SIK, &data);
    let to = runtime(store.as_ref(), DAPPERMINT, &data);
    let exec = supervisor(&case);
    case.sweep_runtime(rt.root.as_path());
    let t = template(&exec, store.as_ref(), &rt, &data, false).await;
    let mut p = clone_prefix(
        &t.prefix,
        &rt,
        case.dir(),
        "s-migrate-67e29fb3",
        DrivePolicy::Open,
    );

    let ddraw = tree(store.as_ref(), "renderer/cnc-ddraw-7.1.0.0");
    let ops = vec![PrefixOp::Link(DllLink {
        name: DllName::new("ddraw").unwrap(),
        arch: Bitness::X86,
        target: UnixPath::new(ddraw.join("ddraw.dll")).unwrap(),
        target_sha256: None,
    })];
    let s = session();
    let owner = Owner {
        user: &s.user,
        home: s.home.as_path(),
    };
    reconcile::reconcile(&mut p, &ops, &owner, None)
        .await
        .unwrap();
    let (probes, _) = canary::template_canaries(&catalog(), &to, store.as_ref(), &apps());
    let hello = probes
        .iter()
        .find(|c| c.id.as_str() == "hello64")
        .unwrap()
        .clone();
    let env = probe_env(&exec, &to, case.dir());
    let m = migrate::in_place(&env, &p, &rt, &owner, Some(&hello))
        .await
        .unwrap();
    eprintln!(
        "migrate_ms={} reconcile={:?}",
        m.elapsed.as_millis(),
        m.reconcile
    );
    assert_eq!(m.prefix.meta.runtime, to.spec.artifact);
    assert_eq!(m.prefix.meta.runtime_path_at_fixup, to.root);
    assert!(m.probe.iter().all(|r| r.result.passed), "{:?}", m.probe);
    let on_disk = layout::load(p.dir.as_path()).unwrap();
    assert_eq!(on_disk.meta.runtime, to.spec.artifact);
    assert_eq!(on_disk.meta.applied.ops, ops);
    let l = &on_disk.meta.overlay.links[0];
    assert_eq!(
        link::check(on_disk.pfx.as_path(), l),
        link::LinkState::Healthy
    );
    assert!(
        wtm_prefix::snapshot::list(&on_disk)
            .unwrap()
            .iter()
            .any(|s| s.id == m.snapshot)
    );
    // Back to Sikarugir with a probe that cannot pass: rolled back, still on dappermint.
    let mut bad = hello.clone();
    bad.args = vec!["--no-such-flag-makes-it-fail".into()];
    bad.pass_line = "PASS never".into();
    bad.deadline = Duration::from_secs(30);
    let env = probe_env(&exec, &rt, case.dir());
    let e = migrate::in_place(&env, &on_disk, &to, &owner, Some(&bad))
        .await
        .unwrap_err();
    eprintln!("expected failure: {e}");
    let after = layout::load(p.dir.as_path()).unwrap();
    assert_eq!(after.meta.runtime, to.spec.artifact, "rolled back");
    drain(&exec).await;
    // `wineserver -k` with the runtime the prefix is bound to now (its meta names it).
    case.wine_prefix(&after, &to, &session());
    case.sweep_runtime(to.root.as_path());
    case.finish().unwrap();
}
