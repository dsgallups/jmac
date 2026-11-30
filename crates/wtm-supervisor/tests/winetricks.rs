//! The winetricks arm of `exec_tool` over fake Wine (M4 contracts C8): the script's environment
//! and argv, the no-download guarantee (a verb off the allowlist, or one whose pinned payload is
//! not in the cache with its sha256, never starts the script), and the tool asked for at each run
//! (contract-changes "M4: WP-4.3" §7 Core 4).

mod common;

use common::*;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use wtm_model::*;
use wtm_supervisor::{PinnedFile, WinetricksTool};

const WAIT: Duration = Duration::from_secs(60);
const VERB: &str = "vcrun2019";
const PAYLOAD: &[u8] = b"pretend VC_redist.x64.exe";

/// A stand-in for the pinned script: it records its argv and environment next to itself. Read-only
/// with no exec bit, as the store installs the real one (kickoff Q5's first run failed on a direct
/// exec of it with EACCES), so the supervisor must run it through `/bin/sh`.
fn fake_script(dir: &Path) -> PathBuf {
    let script = dir.join("winetricks");
    let out = dir.join("ran");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}.args'\nenv > '{0}.env'\nexit 0\n",
            out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o444)).unwrap();
    script
}

fn sha256(b: &[u8]) -> Digest {
    wtm_store::tree::sha256_bytes(b)
}

fn tool(dir: &Path, payload_sha: Digest) -> WinetricksTool {
    let mut payloads = BTreeMap::new();
    payloads.insert(
        VERB.to_owned(),
        vec![PinnedFile {
            artifact: ArtifactId::new("component/vcredist-2019-x64").unwrap(),
            name: "VC_redist.x64.exe".into(),
            sha256: payload_sha,
        }],
    );
    WinetricksTool {
        script: fake_script(dir),
        wrapper: dir.join("wtm-dyld-exec"),
        cache: dir.join("cache/winetricks"),
        payloads,
    }
}

fn env_of(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(dir.join("ran.env"))
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

async fn world_with(t: &WinetricksTool) -> World {
    let t = t.clone();
    World::with(fast_timings(), move |c| c.with_winetricks(t)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn winetricks_runs_the_pinned_script_with_the_wrapper_and_the_cache() {
    let tools = tempfile::tempdir().unwrap();
    let t = tool(tools.path(), sha256(PAYLOAD));
    let cached = t.cached(VERB, &t.payloads[VERB][0]);
    std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
    std::fs::write(&cached, PAYLOAD).unwrap();
    let w = world_with(&t).await;
    let h = w.sup.ensure_server(&w.id(), Linger::GAME).await.unwrap();
    let out = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap();
    assert_eq!((out.code, out.timed_out), (0, false), "{out:?}");
    let args = std::fs::read_to_string(tools.path().join("ran.args")).unwrap();
    assert_eq!(args.lines().collect::<Vec<_>>(), ["-q", VERB]);
    let env = env_of(tools.path());
    let links = t.cache.join(wtm_supervisor::winetricks::EXEC_LINKS);
    assert_eq!(env["WINE"], links.join("wine").display().to_string());
    assert_eq!(
        env["WINESERVER"],
        links.join("wineserver").display().to_string()
    );
    for name in wtm_supervisor::winetricks::LINKED {
        assert_eq!(std::fs::read_link(links.join(name)).unwrap(), t.wrapper);
    }
    let bin = w.rt.bin_dir();
    assert_eq!(
        env["WINE_BIN"],
        bin.as_path().join("wine").display().to_string()
    );
    assert_eq!(env["WINESERVER_BIN"], w.rt.wineserver.as_str());
    assert_eq!(env["WTM_WINE_BIN"], bin.as_str());
    assert_eq!(env["W_CACHE"], t.cache.display().to_string());
    assert_eq!(env["WINETRICKS_LATEST_VERSION_CHECK"], "disabled");
    assert!(
        env.contains_key("WINEPREFIX"),
        "the prefix's own environment"
    );
    // SIP strips `DYLD_*` at `/bin/sh`: the prefix's `DYLD_FALLBACK_LIBRARY_PATH` (the
    // runtime's dylib provider, `[[runtime.requires]]`, which `PrefixEnv` appends) reaches the
    // script only as the wrapper's `WTM_DYLD_FALLBACK_LIBRARY_PATH`.
    let provider =
        w.rt.requires
            .0
            .iter()
            .find(|r| r.env == "DYLD_FALLBACK_LIBRARY_PATH")
            .expect("the fixture runtime has a dylib provider");
    assert!(
        !env.contains_key("DYLD_FALLBACK_LIBRARY_PATH"),
        "the script's own environment: {env:?}"
    );
    let moved = &env["WTM_DYLD_FALLBACK_LIBRARY_PATH"];
    assert!(moved.contains(provider.path.as_str()), "{env:?}");
    assert!(moved.split(':').any(|p| p == "/usr/lib"), "{env:?}");
    // A second run keeps the links.
    w.sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap();
    w.sup.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn winetricks_never_starts_without_its_pinned_payloads() {
    let tools = tempfile::tempdir().unwrap();
    let t = tool(tools.path(), sha256(PAYLOAD));
    let w = world_with(&t).await;
    let h = w.sup.ensure_server(&w.id(), Linger::GAME).await.unwrap();
    let ran = || tools.path().join("ran.args").exists();
    // Missing from the cache: `ArtifactMissing`, naming the artifact to fetch.
    let e = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    assert!(e.message.contains("component/vcredist-2019-x64"), "{e:?}");
    assert!(!ran(), "the script started");
    // In the cache with another sha256: the same.
    let cached = t.cached(VERB, &t.payloads[VERB][0]);
    std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
    std::fs::write(&cached, b"something else").unwrap();
    let e = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound, "{e:?}");
    // A verb off the allowlist, and no verb at all.
    let e = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec!["dotnet48".into()]), WAIT)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported, "{e:?}");
    let e = w
        .sup
        .run_tool(&h, WineTool::Winetricks(Vec::new()), WAIT)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidInput, "{e:?}");
    assert!(!ran(), "the script started");
    w.sup.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn winetricks_without_a_pinned_script_is_unsupported() {
    let w = World::new().await;
    let h = w.sup.ensure_server(&w.id(), Linger::GAME).await.unwrap();
    let e = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported, "{e:?}");
    w.sup.shutdown().await.unwrap();
}

/// The supervisor asks for the tool at each run, not when it is built: a provider that has none
/// yet (the core has not installed the script) makes the run `Unsupported` before it takes the
/// lock or starts the prefix's server, and once it has one (the core installed it in the same
/// process) the next run of the same supervisor runs that script.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tool_is_resolved_at_each_run() {
    let tools = tempfile::tempdir().unwrap();
    let t = tool(tools.path(), sha256(PAYLOAD));
    let cached = t.cached(VERB, &t.payloads[VERB][0]);
    std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
    std::fs::write(&cached, PAYLOAD).unwrap();
    let installed = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(AtomicUsize::new(0));
    let provider: wtm_supervisor::WinetricksProvider = {
        let (installed, asked, t) = (installed.clone(), asked.clone(), t.clone());
        Arc::new(move || {
            asked.fetch_add(1, Ordering::SeqCst);
            installed.load(Ordering::SeqCst).then(|| t.clone())
        })
    };
    let w = World::with(fast_timings(), move |c| {
        c.with_winetricks_provider(provider)
    })
    .await;
    assert_eq!(asked.load(Ordering::SeqCst), 0, "asked when built");
    // Attached only: no server serves the prefix yet (the winetricks stage stops it before its
    // snapshot), and a refused run must not start one.
    let h = w.sup.attach(&w.prefix, &w.rt).await.unwrap();
    let e = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported, "{e:?}");
    assert!(
        !tools.path().join("ran.args").exists(),
        "the script started"
    );
    assert_eq!(
        w.sup.server_of(&w.id()),
        None,
        "a refused run started the server"
    );
    assert_eq!(w.sup.live_processes(&w.id()), 0);
    assert!(!w.lock_held(), "a refused run took the Wine lock");
    installed.store(true, Ordering::SeqCst);
    let out = w
        .sup
        .run_tool(&h, WineTool::Winetricks(vec![VERB.into()]), WAIT)
        .await
        .unwrap();
    assert_eq!((out.code, out.timed_out), (0, false), "{out:?}");
    let args = std::fs::read_to_string(tools.path().join("ran.args")).unwrap();
    assert_eq!(args.lines().collect::<Vec<_>>(), ["-q", VERB]);
    assert_eq!(asked.load(Ordering::SeqCst), 2, "asked once per run");
    w.sup.shutdown().await.unwrap();
}
