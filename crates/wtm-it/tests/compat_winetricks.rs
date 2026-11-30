//! `compat_winetricks_*`: one allowlisted winetricks verb on real Wine (Sikarugir 11.0_1) in a
//! scratch prefix, through the product's stage (kickoff Q5, MILESTONES WP-4.3 task 7;
//! contract-changes "M4: WP-4.3" §7 Core 3). Written by Core.
//!
//! - **The data root** is `$WINTOMAC_HOME`, which must be set and lie under `$DEV/it/`
//!   (`wtm_it::cli_home` already refuses `$DEV/home` and the production root): the case writes a
//!   template, a prefix and three store artifacts there, and it is kept across runs so the cold
//!   template is built once. The runtime and the onboarding renderers are committed store trees
//!   linked at their canonical roots, as the `e2e_*` cases link them (from `$DEV/it/cache/
//!   testgames`, `$DEV/it/cache/wp12` or `$DEV/home`, only read).
//! - **No download.** The pinned script (`component/winetricks-20260125`) and the verb's two
//!   payloads (`component/wt-vcrun2010-{x86,x64}`) are taken from `$DEV/downloads` (found by
//!   their URL's file name and size), hashed against the catalog, and cloned into the root's
//!   `downloads/<sha256>.archive`, so each install transaction only verifies them. The stage
//!   installs the script and the payloads itself, in this process, after the case's supervisor
//!   was built: the supervisor asks for winetricks at each run (`wiring::winetricks_provider`,
//!   C7; contract-changes "M4: WP-4.3" §7 Core 4), and the case checks that it had none before
//!   the stage (`script_before=absent`). A script an earlier run installed on the kept root is
//!   uninstalled first (before the archives are adopted, since the uninstall also removes the
//!   kept archive). The wrapper is the product's: `wiring::dyld_exec_path` of the test binary,
//!   `target/debug/wtm-dyld-exec` for one in `target/debug/deps` (`$WTM_DYLD_EXEC` overrides it).
//! - **The product path.** The scratch prefix comes from `prefix_create` (the ready template,
//!   built in the root when missing, then a clone). The verb runs through
//!   `Core::winetricks_with_catalog`, which is a launch's prefix step with the harness's catalog:
//!   the prefix lock, its hives' check, the supervisor's attach, WP-4.3's stage (the store's
//!   install transaction for the payloads, their clones in `W_CACHE`, no server serving the
//!   prefix, a snapshot, `WineTool::Winetricks` through `wtm-dyld-exec` under a 900 s deadline,
//!   the re-check) and the record in `AppliedState.winetricks`. The catalog is the compiled one
//!   with `vcrun2010` marked macOS-tested in memory: the compiled catalog kept it untested until
//!   this case first passed (2026-11-09), and marks it tested since; the in-memory mark keeps the
//!   case meaningful if a catalog change ever resets the flag.
//! - **What passes:** the stage returns `{vcrun2010}` (so winetricks exited 0, in time, and the
//!   prefix still looks like one); the prefix's `AppliedState.winetricks` on disk holds it; the
//!   stage took exactly one snapshot (which a served prefix refuses, so no server served it);
//!   `msvcr100.dll`, `msvcp100.dll` and `mfc100.dll` are Microsoft's (a PE without Wine's builtin
//!   stamp) in `system32` (x64) and `syswow64` (x86); both payloads sit in `W_CACHE/vcrun2010/`
//!   with their pinned sha256; winetricks' tool log runs each installer (`vcredist_x86.exe`,
//!   `vcredist_x64.exe`) through the `.wtm-exec/wine` link to `wtm-dyld-exec`, runs every Windows
//!   program it starts through that link, and has no dyld "Library not loaded". Then the
//!   supervisor drains, and the case's `wineserver -k` and leak sweep must be clean. Only then
//!   is `user.reg` read (wineserver writes the hives when it exits): its `DllOverrides` key
//!   holds `msvcr100`, `msvcp100`, `atl100` and `vcomp100` as `native,builtin` (winetricks writes
//!   them as `"*<dll>"`). Last, `wintomac doctor --leaks` on the root (started through
//!   `WineCase::cli_command`, after the case released its locks) must print `leaks=0`.
//! - **Evidence.** The case appends one `key=value` line per fact, as it is known, to
//!   `$WINTOMAC_HOME/logs/q5-vcrun2010-<run id>.txt` (stage ms, snapshots, each DLL before and
//!   after, the installers' wrapper lines, the overrides, `focus=`, the post-run `doctor --leaks`
//!   line), so a failed run keeps what it got to.
//!
//! ```sh
//! DEV="$HOME/Library/Application Support/wintomac-dev"
//! cargo build -p wtm-dyld-exec -p wintomac-cli && cargo xtask testapps
//! WINTOMAC_HOME="$DEV/it/q5-vcrun2010" cargo xtask it -- -E 'test(=compat_winetricks_vcrun2010_scratch)'
//! WINTOMAC_HOME="$DEV/it/q5-vcrun2010" target/debug/wintomac doctor --leaks
//! ```
#![cfg(feature = "wine-it")]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wintomac_core::api::{JobResult, PrefixCreateRequest, PrefixCreateTarget, PrefixTarget};
use wintomac_core::{Core, CoreApi, CoreConfig, DataRoot, Seams};
use wtm_it::{CaseError, CaseOptions, WineCase};
use wtm_model::catalog::{ArtifactEntry, Catalog};
use wtm_model::{ArtifactId, ArtifactKind, ArtifactRef, InstalledPrefix, PrefixId};
use wtm_runtime::ArtifactTrees as _;
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::fixtures;

/// The verb this case settles.
const VERB: &str = "vcrun2010";
/// The scratch prefix's name (`s-vcrun2010-<rt8>`).
const PREFIX_NAME: &str = "vcrun2010";
/// The DLLs the Visual C++ 2010 runtime puts in both system directories.
const DLLS: [&str; 3] = ["msvcr100.dll", "msvcp100.dll", "mfc100.dll"];
/// The DLL overrides winetricks' `load_vcrun2010` sets (`w_override_dlls native,builtin`).
const OVERRIDES: [&str; 4] = ["msvcr100", "msvcp100", "atl100", "vcomp100"];
/// The bound of the post-run `wintomac doctor --leaks` (it takes well under a second).
const DOCTOR_BOUND: Duration = Duration::from_secs(120);
/// Bounds of the product jobs the case waits on: an earlier run's script uninstall, an earlier
/// run's prefix delete, the scratch prefix (a cold template, about 2 min, is built once per root)
/// and the stage (its own deadline is 900 s). Their sum stays under the nextest override of
/// `compat_winetricks_*` (25 min), so the case's own bounds and sweep act first.
const UNINSTALL_BOUND: Duration = Duration::from_secs(60);
const DELETE_BOUND: Duration = Duration::from_secs(60);
const CREATE_BOUND: Duration = Duration::from_secs(360);
const STAGE_BOUND: Duration = Duration::from_secs(930);

fn dev() -> PathBuf {
    wtm_testkit::locks::dev_dir(&wtm_testkit::locks::SystemHost::new()).expect("$DEV")
}

/// The data root: `$WINTOMAC_HOME`, refused unless it lies under `$DEV/it/`.
fn data_root() -> Result<PathBuf, CaseError> {
    let home = wtm_it::cli_home()?;
    let it = dev().join("it");
    let real = |p: &Path| {
        let mut base = p.to_path_buf();
        let mut rest = Vec::new();
        loop {
            if let Ok(r) = std::fs::canonicalize(&base) {
                return rest.iter().rev().fold(r, |acc: PathBuf, n| acc.join(n));
            }
            match (base.file_name().map(|n| n.to_owned()), base.parent()) {
                (Some(n), Some(parent)) => {
                    rest.push(n);
                    base = parent.to_path_buf();
                }
                _ => return p.to_path_buf(),
            }
        }
    };
    if !real(&home).starts_with(real(&it)) || real(&home) == real(&it) {
        return Err(CaseError::Refused(format!(
            "WINTOMAC_HOME={} is not a scratch root under {}",
            home.display(),
            it.display()
        )));
    }
    Ok(home)
}

fn component<'a>(c: &'a Catalog, id: &ArtifactId) -> &'a ArtifactEntry {
    c.components
        .components
        .iter()
        .find(|a| &a.id == id)
        .unwrap_or_else(|| panic!("{id} is not in the catalog"))
}

/// The archive of `a` in `$DEV/downloads` (its URL's file name and size, at most three folders
/// down), with its sha256 checked against the catalog. No download.
fn dev_download(a: &ArtifactEntry) -> PathBuf {
    let name = a.archive.urls[0]
        .split(['?', '#'])
        .next()
        .and_then(|u| u.rsplit('/').next())
        .unwrap_or_default()
        .to_owned();
    let mut found = None;
    let mut dirs = vec![(dev().join("downloads"), 0)];
    while let Some((d, depth)) = dirs.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 3 {
                dirs.push((p, depth + 1));
            } else if e.file_name().to_str() == Some(name.as_str())
                && std::fs::metadata(&p).is_ok_and(|m| m.len() == a.archive.size)
            {
                found = Some(p);
            }
        }
    }
    let p = found.unwrap_or_else(|| {
        panic!(
            "{}: no {name} of {} bytes under \"$DEV/downloads\" (T3 does not download; fetch it \
             from {} once the user has approved it)",
            a.id, a.archive.size, a.archive.urls[0]
        )
    });
    let (sha, _) = wtm_store::tree::sha256_file(&p).unwrap();
    assert_eq!(
        sha,
        a.archive.sha256,
        "{}: {} has another sha256",
        a.id,
        p.display()
    );
    p
}

/// The committed tree of `a` in the first kept store that has it (only read).
fn committed_tree(a: &ArtifactRef) -> Option<PathBuf> {
    let dev = dev();
    [
        dev.join("it/cache/testgames"),
        dev.join("it/cache/wp12"),
        dev.join("home"),
    ]
    .iter()
    .find_map(|data| {
        wtm_runtime::StoreTrees::new(data)
            .root(a)
            .map(|r| r.as_path().to_path_buf())
    })
}

/// Links the onboarding set into `data` at its canonical roots (a tree already there stays).
fn link_onboarding(case: &mut WineCase, data: &Path, catalog: &Catalog) {
    for id in catalog.onboarding_set().iter() {
        let a = catalog.artifact_ref(id).unwrap();
        let at = fixtures::artifact_root(data, &a);
        if at.exists() {
            continue;
        }
        let tree = committed_tree(&a).unwrap_or_else(|| {
            panic!(
                "{id} is in no kept store ($DEV/it/cache/testgames, $DEV/it/cache/wp12, $DEV/home)"
            )
        });
        if a.id.kind() == ArtifactKind::Runtime {
            case.sweep_runtime(&tree);
        }
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if at.symlink_metadata().is_ok() {
            // A dangling link from an earlier run (its store is gone).
            std::fs::remove_file(&at).unwrap();
        }
        std::os::unix::fs::symlink(&tree, &at)
            .unwrap_or_else(|e| panic!("link {} -> {}: {e}", at.display(), tree.display()));
    }
}

/// Whether `p` is a PE for `machine` (0x8664 or 0x014c) without Wine's builtin stamp.
fn native_dll(p: &Path, machine: u16) -> Result<(), String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if b.get(..2) != Some(b"MZ") {
        return Err(format!("{}: not a PE", p.display()));
    }
    if wtm_render::stamp::is_builtin_stamped(&b)
        || b.get(0x40..0x54) == Some(&b"Wine placeholder DLL"[..])
    {
        return Err(format!("{}: Wine's own DLL", p.display()));
    }
    let off = b
        .get(0x3c..0x40)
        .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as usize)
        .unwrap_or(0);
    let m = b
        .get(off..off + 6)
        .filter(|h| &h[..4] == b"PE\0\0")
        .map(|h| u16::from_le_bytes([h[4], h[5]]));
    if m != Some(machine) {
        return Err(format!(
            "{}: machine {m:x?}, expected {machine:#06x}",
            p.display()
        ));
    }
    Ok(())
}

/// The state of the verb's DLLs: `(dir/name, Ok(()) when Microsoft's)`.
fn dll_state(p: &InstalledPrefix) -> Vec<(String, Result<(), String>)> {
    let win = p.pfx.as_path().join("drive_c/windows");
    let mut v = Vec::new();
    for (dir, machine) in [("system32", 0x8664u16), ("syswow64", 0x014c)] {
        for name in DLLS {
            v.push((
                format!("{dir}/{name}"),
                native_dll(&win.join(dir).join(name), machine),
            ));
        }
    }
    v
}

fn load(dir: &Path) -> InstalledPrefix {
    wtm_prefix::layout::load(dir).unwrap_or_else(|e| panic!("{}: {e:?}", dir.display()))
}

/// The `wintomac` CLI the case starts for its post-run `doctor --leaks` (as the canaries find it).
fn cli() -> PathBuf {
    std::env::var_os("WINTOMAC_CLI")
        .map(PathBuf::from)
        .unwrap_or_else(|| wtm_it::repo_root().join("target/debug/wintomac"))
}

/// The values under `[Software\\Wine\\DllOverrides]` in a `user.reg`, by DLL name (winetricks'
/// `"*<dll>"` form and the plain `"<dll>"` form alike).
fn dll_overrides(user_reg: &str) -> BTreeMap<String, String> {
    let mut inside = false;
    let mut m = BTreeMap::new();
    for l in user_reg.lines() {
        if l.starts_with('[') {
            inside = l.starts_with("[Software\\\\Wine\\\\DllOverrides]");
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((k, v)) = l.split_once("\"=\"") {
            let k = k.trim_start_matches('"').trim_start_matches('*');
            m.insert(k.to_owned(), v.trim_end_matches('"').to_owned());
        }
    }
    m
}

/// The case's evidence file in the scratch root's logs: one `key=value` line per fact, appended
/// as it is known (and echoed to stderr), so a run that fails keeps what it got to.
struct Evidence {
    path: PathBuf,
}

impl Evidence {
    fn new(logs: &Path) -> Evidence {
        std::fs::create_dir_all(logs).unwrap();
        let path = logs.join(format!("q5-{VERB}-{}.txt", wtm_it::run_id()));
        std::fs::write(&path, "").unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Evidence { path }
    }

    fn put(&self, key: &str, value: impl std::fmt::Display) {
        let line = format!("{key}={value}\n");
        eprint!("q5: {line}");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&self.path)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .unwrap_or_else(|e| panic!("{}: {e}", self.path.display()));
    }
}

/// A DLL's state for the evidence: `microsoft`, or why it is not.
fn dll_word(s: &Result<(), String>) -> String {
    s.as_ref()
        .map_or_else(|e| format!("not ({e})"), |()| "microsoft".to_owned())
}

#[tokio::test]
async fn compat_winetricks_vcrun2010_scratch() {
    let started = Instant::now();
    // Before any lock: the root and the pinned inputs.
    let data = match data_root() {
        Ok(d) => d,
        Err(e) => panic!("{e}"),
    };
    let compiled = wtm_catalog::compiled().unwrap().catalog().clone();
    let mut catalog = compiled.clone();
    let verb = catalog
        .winetricks
        .verbs
        .iter_mut()
        .find(|v| v.verb == VERB)
        .expect("vcrun2010 is allowlisted in catalog/winetricks.toml");
    verb.macos_tested = true;
    let payloads = verb.payloads.clone();
    assert_eq!(payloads.len(), 2, "{payloads:?}");
    let script_id = ArtifactId::new(wtm_compat::winetricks::COMPONENT).unwrap();
    let inputs: Vec<(ArtifactEntry, PathBuf)> = std::iter::once(&script_id)
        .chain(&payloads)
        .map(|id| {
            let a = component(&catalog, id).clone();
            let p = dev_download(&a);
            (a, p)
        })
        .collect();
    // The product's path (C7): beside cargo's `deps` directory, which holds this test binary.
    let wrapper = std::env::var_os("WTM_DYLD_EXEC").map_or_else(
        || {
            let exe = std::env::current_exe().unwrap();
            wintomac_core::wiring::dyld_exec_path(&exe).expect("the test binary has a directory")
        },
        PathBuf::from,
    );
    assert!(
        wrapper.is_file(),
        "{} is not built (cargo build -p wtm-dyld-exec)",
        wrapper.display()
    );
    let cli = cli();
    assert!(
        cli.is_file(),
        "{} is not built (cargo build -p wintomac-cli)",
        cli.display()
    );

    let mut case = match WineCase::start(
        "compat_winetricks_vcrun2010_scratch",
        CaseOptions {
            keep_dir: true,
            ..CaseOptions::default()
        },
    ) {
        Ok(c) => c,
        Err(CaseError::Skip(why)) => return wtm_it::skipped(&why),
        Err(e) => panic!("{e}"),
    };
    // The root: the onboarding set linked, the pinned archives adopted (no download).
    std::fs::create_dir_all(&data).unwrap();
    let logs = data.join("logs");
    let ev = Evidence::new(&logs);
    eprintln!("q5: evidence={}", ev.path.display());
    ev.put("case", case.name());
    ev.put("data", data.display());
    ev.put("case_dir", case.dir().display());
    ev.put("focus_at_start", case.focus().key());
    link_onboarding(&mut case, &data, &catalog);
    // What the supervisor asks for at each winetricks run (C7): the case's catalog, its wrapper.
    let provider = wintomac_core::wiring::winetricks_provider(
        &DataRoot::custom(data.clone()),
        Box::leak(Box::new(catalog.clone())),
        Some(wrapper.clone()),
    );
    // An earlier run's script goes, so the stage installs it in this process (§7 Core 4).
    if provider().is_some() {
        let core = Core::new(CoreConfig::at(&data));
        let job = core.artifact_uninstall(script_id.clone()).await.unwrap();
        tokio::time::timeout(UNINSTALL_BOUND, core.job_wait(job.job))
            .await
            .expect("the earlier script's uninstall ended in time")
            .unwrap_or_else(|e| panic!("uninstall {script_id}: {e:?}"));
    }
    assert!(
        provider().is_none(),
        "the script is installed before the stage"
    );
    ev.put("script_before", "absent");
    let paths = wtm_store::Paths::custom(&data);
    std::fs::create_dir_all(paths.downloads()).unwrap();
    for (a, src) in &inputs {
        let kept = paths.download_archive(&a.archive.sha256.to_hex());
        if !kept.exists() {
            wtm_sys::clonefile::clone_or_copy(src, &kept).unwrap();
        }
    }

    let rt = fixtures::installed_runtime(&catalog, fixtures::SIKARUGIR, &|r| {
        Some(fixtures::artifact_root(&data, r))
    })
    .unwrap();
    case.sweep_runtime(rt.root.as_path());
    let session = fixtures::current_session().unwrap();
    let lock = match case.lock_policy() {
        LockPolicy::At(p) => DevLockPolicy::At(p),
        _ => DevLockPolicy::FromEnv,
    };
    let sup = Supervisor::new(
        SupervisorConfig::new(session.clone(), &data, &logs, catalog.signatures.clone())
            .with_lock(lock)
            .with_winetricks_provider(provider.clone()),
    );
    let core = Core::new(
        CoreConfig::at(&data).with_seams(
            Seams::new()
                .with_prefix_processes(Arc::new(sup.clone()))
                .with_launch_driver(Arc::new(sup.clone())),
        ),
    );

    // A fresh scratch prefix through the product (an earlier run's goes first, with its
    // snapshots), and an empty W_CACHE for the verb.
    let id = PrefixId::scratch(PREFIX_NAME, &rt.spec.artifact.sha8()).unwrap();
    let dir = wtm_prefix::layout::prefix_dir(&data, &id);
    if wtm_prefix::layout::read_meta(&dir).ok().flatten().is_some() {
        let job = core
            .prefix_delete(PrefixTarget::Prefix(id.clone()), false)
            .await
            .unwrap();
        tokio::time::timeout(DELETE_BOUND, core.job_wait(job.job))
            .await
            .expect("the old prefix's delete ended in time")
            .unwrap_or_else(|e| panic!("prefix delete {id}: {e:?}"));
    }
    let cache = data.join("cache/winetricks").join(VERB);
    let _ = std::fs::remove_dir_all(&cache);
    let job = core
        .prefix_create(PrefixCreateRequest {
            target: PrefixCreateTarget::Scratch(PREFIX_NAME.into()),
            runtime: Some(rt.spec.artifact.id.clone()),
        })
        .await
        .unwrap();
    let done = tokio::time::timeout(CREATE_BOUND, core.job_wait(job.job))
        .await
        .expect("the scratch prefix was created in time")
        .unwrap_or_else(|e| panic!("prefix create: {e:?}"));
    match &done.result {
        JobResult::PrefixCreated(c) => assert_eq!(c.prefix, id, "{done:?}"),
        other => panic!("prefix create: {other:?}"),
    }
    let before = load(&dir);
    case.wine_prefix(&before, &rt, &session);
    assert!(
        before.meta.applied.winetricks.is_empty(),
        "{:?}",
        before.meta.applied
    );
    let snapshots_before = wtm_prefix::snapshot::list(&before).unwrap().len();
    let dlls_before = dll_state(&before);
    ev.put("prefix", &id);
    ev.put("create_ms", done.elapsed.0);
    ev.put("snapshots_before", snapshots_before);
    for (dll, s) in &dlls_before {
        ev.put(&format!("before.{dll}"), dll_word(s));
    }
    assert!(
        dlls_before.iter().any(|(_, s)| s.is_err()),
        "the fresh prefix already has every DLL of the verb: {dlls_before:?}"
    );

    // The verb, through the product's stage.
    let stage_started = Instant::now();
    let ran = tokio::time::timeout(
        STAGE_BOUND,
        core.winetricks_with_catalog(&catalog, &id, &[VERB.to_owned()]),
    )
    .await
    .expect("the stage ended in time")
    .unwrap_or_else(|e| panic!("winetricks {VERB}: {e:?}"));
    let stage_ms = stage_started.elapsed().as_millis();
    // The script the stage installed, as the supervisor got it for the run.
    let tool = provider().expect("the stage installed the script");
    ev.put("script", tool.script.display());
    ev.put("wrapper", tool.wrapper.display());
    // What winetricks runs as `WINE` (an argv0 link to the wrapper, made by the supervisor).
    let exec_wine = tool.links().join(wtm_supervisor::winetricks::LINKED[0]);
    let join = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>().join(",");
    ev.put("stage_ms", stage_ms);
    ev.put("ran", join(&ran));
    assert_eq!(ran, BTreeSet::from([VERB.to_owned()]));

    let after = load(&dir);
    ev.put("applied", join(&after.meta.applied.winetricks));
    assert_eq!(
        after.meta.applied.winetricks,
        BTreeSet::from([VERB.to_owned()]),
        "AppliedState.winetricks records the verb"
    );
    let snapshots = wtm_prefix::snapshot::list(&after).unwrap();
    ev.put("snapshots", snapshots.len());
    assert_eq!(
        snapshots.len(),
        snapshots_before + 1,
        "the stage took one snapshot, with no server serving the prefix: {snapshots:?}"
    );
    let dlls_after = dll_state(&after);
    for (dll, s) in &dlls_after {
        ev.put(&format!("after.{dll}"), dll_word(s));
    }
    ev.put(
        "dlls_native",
        format!(
            "{}/{}",
            dlls_after.iter().filter(|(_, s)| s.is_ok()).count(),
            dlls_after.len()
        ),
    );
    let not: Vec<&(String, Result<(), String>)> =
        dlls_after.iter().filter(|(_, s)| s.is_err()).collect();
    assert!(not.is_empty(), "not installed: {not:?}");
    let mut installers = Vec::new();
    for id in &payloads {
        let a = component(&catalog, id);
        let name = a.archive.urls[0].rsplit('/').next().unwrap();
        let (sha, _) = wtm_store::tree::sha256_file(&cache.join(name))
            .unwrap_or_else(|e| panic!("W_CACHE/{VERB}/{name}: {e:?}"));
        assert_eq!(sha, a.archive.sha256, "W_CACHE/{VERB}/{name}");
        assert!(
            wtm_runtime::StoreTrees::new(&data)
                .root(&a.artifact_ref())
                .is_some(),
            "{} is installed in the store",
            a.id
        );
        installers.push(name.to_owned());
    }
    // winetricks' own log (the supervisor's tool log).
    // `SupervisorConfig::new` puts the host logs under `<logs>/supervisor`; this process's run is
    // `tools/<seq>-<pid>-winetricks-…log` (an earlier run's, of another pid, may sit beside it).
    let tools = logs.join("supervisor/tools");
    let mine = format!("-{}-winetricks", std::process::id());
    let mut tool_logs: Vec<PathBuf> = std::fs::read_dir(&tools)
        .unwrap_or_else(|e| panic!("{}: {e}", tools.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(&mine))
        })
        .collect();
    tool_logs.sort();
    let log = tool_logs
        .last()
        .expect("winetricks wrote its tool log")
        .clone();
    let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
    ev.put("winetricks_log", log.display());
    for l in text
        .lines()
        .filter(|l| l.contains("vcrun2010") || l.contains("Executing"))
    {
        eprintln!("q5:   {l}");
    }
    // The installers ran through the wrapper: winetricks logs each program it starts as
    // `Executing <WINE> <program> …`, and `WINE` is the supervisor's argv0 link to
    // `wtm-dyld-exec` (`.wtm-exec/wine`), not the runtime's `wine`, which SIP would leave
    // without `DYLD_FALLBACK_LIBRARY_PATH` under `/bin/sh`.
    ev.put("exec_wine", exec_wine.display());
    assert_eq!(
        std::fs::read_link(&exec_wine).ok().as_deref(),
        Some(wrapper.as_path()),
        "{} is the supervisor's argv0 link to the wrapper",
        exec_wine.display()
    );
    let via = format!("Executing {} ", exec_wine.display());
    for name in &installers {
        let ran_via = text
            .lines()
            .filter(|l| l.starts_with(&format!("{via}{name}")))
            .count();
        ev.put(&format!("installer.{name}.via_wrapper"), ran_via);
        assert!(
            ran_via >= 1,
            "winetricks did not run {name} through the wrapper (no line `{via}{name} …`): {}",
            log.display()
        );
    }
    let programs: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("Executing ") && !l.starts_with("Executing cd "))
        .filter(|l| l.to_ascii_lowercase().contains(".exe"))
        .collect();
    let past: Vec<&&str> = programs.iter().filter(|l| !l.starts_with(&via)).collect();
    ev.put(
        "programs_via_wrapper",
        format!("{}/{}", programs.len() - past.len(), programs.len()),
    );
    assert!(
        past.is_empty(),
        "winetricks started Windows programs past the wrapper: {past:?} ({})",
        log.display()
    );
    let not_loaded = text.matches("Library not loaded").count();
    ev.put("library_not_loaded", not_loaded);
    assert_eq!(
        not_loaded,
        0,
        "dyld failed under winetricks (the wrapper): {}",
        log.display()
    );

    // The supervisor ends its sessions and servers.
    let drained = sup.drain().await.expect("drain");
    ev.put("drain_clean", drained.is_clean());
    assert!(drained.is_clean(), "{drained:?}");

    // The post-run doctor: built while the case holds its locks (`cli_command` is the only way a
    // case starts the CLI), run once it has released them, so without the holder's `*_LOCK_HELD`
    // re-entrancy claim.
    let mut doctor = case.cli_command(&cli).unwrap_or_else(|e| panic!("{e}"));
    for (k, _) in case.lock_env() {
        if k.ends_with("_LOCK_HELD") {
            doctor.env_remove(k);
        }
    }
    doctor.args(["doctor", "--leaks"]);

    case.sweep_runtime(rt.root.as_path());
    let report = case.finish().expect("no leaked Wine process");
    ev.put("focus", report.focus.key());
    ev.put("sweep_leaks", report.sweep.leaks.len());

    // wineserver writes the hives when it exits, so the overrides winetricks set are on disk only
    // after the case's `wineserver -k` (winetricks writes them as `"*msvcr100"="native,builtin"`).
    let user_reg_path = after.pfx.as_path().join("user.reg");
    let user_reg = std::fs::read_to_string(&user_reg_path)
        .unwrap_or_else(|e| panic!("{}: {e}", user_reg_path.display()));
    let overrides = dll_overrides(&user_reg);
    for dll in OVERRIDES {
        ev.put(
            &format!("override.{dll}"),
            overrides.get(dll).map_or("unset", String::as_str),
        );
    }
    let d = wtm_testkit::proc::run_captured(&mut doctor, DOCTOR_BOUND)
        .unwrap_or_else(|e| panic!("wintomac doctor --leaks: {e}"));
    let leaks = d
        .stdout
        .lines()
        .find(|l| l.starts_with("leaks="))
        .unwrap_or("leaks=<not printed>")
        .to_owned();
    ev.put(
        "doctor_leaks",
        format!(
            "{leaks} exit={}",
            d.status
                .and_then(|s| s.code())
                .map_or("killed".to_owned(), |c| c.to_string())
        ),
    );
    ev.put("case_ms", started.elapsed().as_millis());

    let wrong: Vec<&str> = OVERRIDES
        .into_iter()
        .filter(|dll| overrides.get(*dll).map(String::as_str) != Some("native,builtin"))
        .collect();
    assert!(
        wrong.is_empty(),
        "DllOverrides in {}: {wrong:?} not native,builtin (the key holds {overrides:?})",
        user_reg_path.display()
    );
    assert_eq!(
        leaks, "leaks=0",
        "wintomac doctor --leaks after the case:\n{}\n{}",
        d.stdout, d.stderr
    );
    ev.put("result", "pass");
}
