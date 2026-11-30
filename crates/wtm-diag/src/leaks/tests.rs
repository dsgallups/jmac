use super::*;
use crate::fake::{FakeProbe, write_prefix};

#[test]
fn selects_live_wine_images_under_the_roots() {
    let lsof = "p10\nn/dev/x/runtimes/sik/lib/wine/x86_64-unix/ntdll.so\nn/usr/lib/dyld\n\
                p11\nn/dev/x/runtimes/sik/bin/wineserver\n\
                p12\nn/Applications/CrossOver.app/lib/wine/ntdll.so\n\
                p13\nn/dev/x/runtimes/sik/bin/wine\n\
                p14\nn/dev/x/runtimes/sik/bin/wineserver\n";
    let ps = "  10 S    wine64-preloader\n 11 Ss  wineserver\n 12 S  Game.exe\n 13 S wine\n 14 Z (wineserver)\n";
    let images = parse_lsof_pn(lsof);
    let live = parse_ps_live(ps);
    assert!(!live.contains_key(&14), "zombies are not alive");
    let got = select(&images, &live, &[PathBuf::from("/dev/x")], 1);
    assert_eq!(
        got.iter().map(|p| p.pid).collect::<Vec<_>>(),
        [10, 11],
        "{got:?}"
    );
    assert_eq!(got[1].command, "wineserver");
    let all = select(&images, &live, &[], 1);
    assert_eq!(all.iter().map(|p| p.pid).collect::<Vec<_>>(), [10, 11, 12]);
    assert!(select(&images, &live, &[], 10).iter().all(|p| p.pid != 10));
    // A system tool that maps a runtime's wineserver (ReportCrash symbolicating its crash) is not
    // a Wine process.
    let lsof = "p20\nn/dev/x/runtimes/sik/bin/wineserver\n\
                p21\nn/dev/x/runtimes/sik/lib/wine/x86_64-unix/ntdll.so\n";
    let ps = " 20 Ss /System/Library/CoreServices/ReportCrash\n 21 S /usr/bin/sample\n";
    let got = select(
        &parse_lsof_pn(lsof),
        &parse_ps_live(ps),
        &[PathBuf::from("/dev/x")],
        1,
    );
    assert!(got.is_empty(), "{got:?}");
    assert!(is_system_tool("/System/Library/CoreServices/ReportCrash"));
    assert!(!is_system_tool(
        "/Users/u/Library/Application Support/jmac/shims/game-67e29fb3.app/Contents/MacOS/game"
    ));
    assert!(!is_system_tool("wineserver"));
}

#[test]
fn leaks_are_attributed_by_cwd_and_server_dir_and_live_sessions_are_excluded() {
    let tmp = tempfile::tempdir().unwrap();
    let data = std::fs::canonicalize(tmp.path()).unwrap();
    let a = data.join("prefixes/g-588430-aaaaaaaa");
    let b = data.join("prefixes/g-1-bbbbbbbb");
    write_prefix(&a, "g-588430-aaaaaaaa");
    write_prefix(&b, "g-1-bbbbbbbb");
    let rt = data.join("artifacts/runtimes/sik");
    let ntdll = rt
        .join("lib/wine/x86_64-unix/ntdll.so")
        .display()
        .to_string();
    let srv = rt.join("bin/wineserver").display().to_string();
    let server_b = server_dir(&b.join("pfx")).unwrap();
    let probe = FakeProbe {
        images: vec![
            (20, ntdll.clone()),
            (21, srv),
            (22, ntdll.clone()),
            (23, ntdll),
        ],
        live: [
            (20, "services.exe"),
            (21, "wineserver"),
            (22, "Game.exe"),
            (23, "x.exe"),
        ]
        .into_iter()
        .map(|(p, c)| (p, c.to_owned()))
        .collect(),
        cwds: vec![
            (20, a.join("pfx/drive_c/windows").display().to_string()),
            (21, server_b.display().to_string()),
            (
                22,
                b.join("pfx/drive_c/windows/system32").display().to_string(),
            ),
            (23, "/Volumes/Games/steamapps/common/X".into()),
        ],
        ..FakeProbe::default()
    };
    let dirs = prefix_dirs(&data);
    assert_eq!(dirs.len(), 2);
    let all = find(&probe, std::slice::from_ref(&data), &dirs, &Claims::none()).unwrap();
    let by_pid: BTreeMap<u32, Option<String>> = all
        .iter()
        .map(|l| (l.process.pid, l.prefix.as_ref().map(|p| p.to_string())))
        .collect();
    assert_eq!(by_pid[&20].as_deref(), Some("g-588430-aaaaaaaa"));
    assert_eq!(by_pid[&21].as_deref(), Some("g-1-bbbbbbbb"), "server dir");
    assert_eq!(by_pid[&22].as_deref(), Some("g-1-bbbbbbbb"));
    assert_eq!(
        by_pid[&23], None,
        "cwd outside every prefix: unattributed, still a leak"
    );
    // A live session on prefix b claims its server and helpers; pid 23 is claimed by pid.
    let claims = Claims {
        prefixes: [PrefixId::new("g-1-bbbbbbbb").unwrap()]
            .into_iter()
            .collect(),
        pids: [23].into_iter().collect(),
        ..Claims::none()
    };
    let left = find(&probe, std::slice::from_ref(&data), &dirs, &claims).unwrap();
    assert_eq!(left.iter().map(|l| l.process.pid).collect::<Vec<_>>(), [20]);
    // A live session's process group claims its members whatever their cwd: pid 23 (a game's
    // child on `d:`) is in the group of the session's leader; pid 20 is in another group.
    let probe = FakeProbe {
        groups: [(20, 20), (21, 21), (22, 22), (23, 22)]
            .into_iter()
            .collect(),
        ..probe
    };
    let claims = Claims {
        pgids: [22].into_iter().collect(),
        ..Claims::none()
    };
    let left = find(&probe, std::slice::from_ref(&data), &dirs, &claims).unwrap();
    assert_eq!(
        left.iter().map(|l| l.process.pid).collect::<Vec<_>>(),
        [20, 21]
    );
    // A live host's claimed directories (its `pfx` and its server directory): a process whose cwd
    // lies under one, or that maps a file under one (a server's client maps its `tmpmap-*`), is
    // claimed, even with no prefix marker to attribute it by (a template being built).
    let mut images = probe.images.clone();
    images.push((20, "/private/tmp/.wine-501/server-1-2/tmpmap-0001".into()));
    let probe = FakeProbe { images, ..probe };
    let claims = Claims {
        dirs: vec![
            PathBuf::from("/private/tmp/.wine-501/server-1-2"),
            data.join("prefixes/g-1-bbbbbbbb/pfx"),
        ],
        ..Claims::none()
    };
    let left = find(&probe, std::slice::from_ref(&data), &dirs, &claims).unwrap();
    // 20 maps the claimed server's file, 22's cwd is under the claimed `pfx`; 21 serves another
    // directory and 23 runs elsewhere.
    assert_eq!(
        left.iter().map(|l| l.process.pid).collect::<Vec<_>>(),
        [21, 23]
    );
    assert_eq!(
        parse_ps_groups(
            "  101   101
  102   101
bad
"
        ),
        [(101, 101), (102, 101)]
            .into_iter()
            .collect::<BTreeMap<_, _>>()
    );
    // Outside the roots nothing counts.
    assert!(
        find(
            &probe,
            &[PathBuf::from("/elsewhere")],
            &dirs,
            &Claims::none()
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn prefix_of_walks_up_to_the_commit_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("it/run/case/prefixes/s-x-12345678");
    write_prefix(&p, "s-x-12345678");
    let (id, dir) = prefix_of(&p.join("pfx/drive_c/windows/system32")).unwrap();
    assert_eq!(id.as_str(), "s-x-12345678");
    assert_eq!(dir, p);
    assert!(prefix_of(tmp.path()).is_none());
}

#[test]
fn probes_run_on_this_mac() {
    // No assertion on the number: another worktree may be running Wine right now.
    wine_processes(&[PathBuf::from("/nonexistent/root")]).unwrap();
}

/// The stand-in "wineserver" of the next test: this test binary, copied, sleeping (a copy of a
/// platform binary such as `/bin/sleep` is killed by the system outside `/bin`).
#[test]
#[ignore = "run only as kill_ends_leaked_processes_without_wines_environment's stand-in"]
fn stand_in_sleeps() {
    if std::env::var_os("WTM_DIAG_STAND_IN").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// `kill` ends a leaked process that maps a runtime's `wineserver` image (a copy of this test
/// binary named `wineserver` under a scratch root stands in for one) and reports nothing left.
#[test]
fn kill_ends_leaked_processes_without_wines_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let bin = root.join("runtimes/sik/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let server = bin.join("wineserver");
    std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
    let mut child = std::process::Command::new(&server)
        .args([
            "--exact",
            "leaks::tests::stand_in_sleeps",
            "--ignored",
            "--test-threads",
            "1",
        ])
        .env("WTM_DIAG_STAND_IN", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let probe = crate::probe::SystemProbe;
    let roots = [root.clone()];
    let t0 = std::time::Instant::now();
    let leaks = loop {
        let l = find(&probe, &roots, &[], &Claims::none()).unwrap();
        if l.iter().any(|x| x.process.pid == pid) {
            break l;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the stand-in never showed up"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let left = kill(&probe, &roots, &leaks, Duration::from_secs(10)).unwrap();
    let _ = child.wait();
    assert!(left.is_empty(), "{left:?}");
    assert!(
        find(&probe, &roots, &[], &Claims::none())
            .unwrap()
            .is_empty()
    );
}
