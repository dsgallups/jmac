//! The dependencies stage: `installscript.vdf`, the catalog mapping, the plan and the runner
//! over a scripted prefix (no Wine).

use super::*;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use wtm_model::{Hive, Millis, UnixPath};

/// A depot's `installscript.vdf` (the layout Steam's redist depots use: DirectX and two VC++
/// runtimes, one of them only under a `[$WIN64]` conditional).
const INSTALLSCRIPT: &str = r#""InstallScript"
{
	"Registry"
	{
		"HKEY_LOCAL_MACHINE\\Software\\Valve\\Steam\\Apps\\588430"
		{
			"string" { "Language" "%LANGUAGE%" }
		}
	}
	"Run Process"
	{
		"DirectX"
		{
			"HasRunKey"		"HKEY_LOCAL_MACHINE\\Software\\Valve\\Steam\\Apps\\CommonRedist\\DirectX\\Jun2010"
			"process 1"		"%INSTALLDIR%\\_CommonRedist\\DirectX\\Jun2010\\DXSETUP.exe"
			"command 1"		"/silent"
			"NoCleanUp"		"1"
		}
		"VCRedist" [$WIN64]
		{
			"HasRunKey"		"HKEY_LOCAL_MACHINE\\Software\\Valve\\Steam\\Apps\\CommonRedist\\vcredist\\2022"
			"process 2"		"%INSTALLDIR%\\_CommonRedist\\vcredist\\2022\\VC_redist.x86.exe"
			"command 2"		"/q /norestart"
			"process 1"		"%INSTALLDIR%\\_CommonRedist\\vcredist\\2022\\VC_redist.x64.exe"
			"command 1"		"/q /norestart"
		}
		"Outside"
		{
			"process 1"		"%WinDir%\\system32\\notepad.exe"
		}
		"OpenAL"
		{
			"process 1"		"%INSTALLDIR%\\Redist\\oalinst.exe"
			"command 1"		"/s"
		}
	}
}
"#;

fn check(key: &str, value: &str, expect: RegExpect) -> RegCheck {
    RegCheck {
        hive: Hive::System,
        key: key.into(),
        value: value.into(),
        expect,
    }
}

fn entry(id: &str, common: &[&str], script: &[&str], allow: bool, key: &str) -> RedistEntry {
    RedistEntry {
        id: id.into(),
        name: format!("{id} (name)"),
        common_redist: common.iter().map(|s| (*s).into()).collect(),
        installscript: script.iter().map(|s| (*s).into()).collect(),
        args: vec!["/quiet".into()],
        done_if: vec![check(
            key,
            "Installed",
            RegExpect::Equals(RegData::Dword(1)),
        )],
        deadline: Millis(300_000),
        allow,
        winetricks: None,
    }
}

/// The catalog's shape for the cases here (the real file is WP-3.4's; the core's test maps the
/// compiled catalog).
fn catalog() -> Vec<RedistEntry> {
    vec![
        entry(
            "vcrun2022-x64",
            &["vcredist/*/vc_redist.x64.exe"],
            &["VC_redist.x64.exe"],
            true,
            "Software\\Wow6432Node\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x64",
        ),
        entry(
            "vcrun2022-x86",
            &["vcredist/*/vc_redist.x86.exe"],
            &["VC_redist.x86.exe"],
            true,
            "Software\\Wow6432Node\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x86",
        ),
        entry(
            "directx-jun2010",
            &["directx/jun2010/dxsetup.exe"],
            &[],
            true,
            "Software\\Wow6432Node\\Valve\\Steam\\Apps\\CommonRedist\\DirectX\\Jun2010",
        ),
        entry(
            "physx-msi",
            &["physx/*/physx*.msi"],
            &[],
            true,
            "Software\\AGEIA Technologies",
        ),
        entry(
            "dotnet48",
            &["dotnet/4.8/ndp48-x86-x64-allos-enu.exe"],
            &[],
            false,
            "Software\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full",
        ),
    ]
}

fn d_root() -> DosPath {
    DosPath::new("D:\\").unwrap()
}

#[test]
fn redist_installscript_reads_run_process_entries_in_order() {
    let s = parse_installscript(INSTALLSCRIPT).unwrap();
    let names: Vec<&str> = s.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["DirectX", "VCRedist", "Outside", "OpenAL"]);
    assert_eq!(
        s[0].processes,
        [(
            "_CommonRedist/DirectX/Jun2010/DXSETUP.exe".to_owned(),
            Some("/silent".to_owned())
        )]
    );
    assert_eq!(
        s[0].has_run_key.as_deref(),
        Some("HKEY_LOCAL_MACHINE\\Software\\Valve\\Steam\\Apps\\CommonRedist\\DirectX\\Jun2010")
    );
    // `process N` order, not file order; the conditional is not evaluated.
    assert_eq!(
        s[1].processes[0].0,
        "_CommonRedist/vcredist/2022/VC_redist.x64.exe"
    );
    assert_eq!(
        s[1].processes[1].0,
        "_CommonRedist/vcredist/2022/VC_redist.x86.exe"
    );
    // Outside the install folder: left out.
    assert!(s[2].processes.is_empty());
    assert!(parse_installscript("\"InstallScript\" {").is_err());
    assert!(
        parse_installscript("\"InstallScript\" { }")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn redist_mapping_follows_the_scan_rules() {
    let files: Vec<String> = [
        "Game.exe",
        "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
        "_CommonRedist/vcredist/2022/VC_redist.x86.exe",
        "_CommonRedist/DirectX/Jun2010/DXSETUP.exe",
        "_CommonRedist/DirectX/Jun2010/Jun2010_d3dx9_43_x64.cab",
        "_CommonRedist/OpenAL/2.0.7/oalinst.exe",
        "_CommonRedist/PhysX/9.13/PhysX-9.13.0604-SystemSoftware-Legacy.msi",
        "_CommonRedist/DotNet/4.8/ndp48-x86-x64-allos-enu.exe",
        "Engine/Extras/Redist/en-us/UE4PrereqSetup_x64.exe",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let scripts = parse_installscript(INSTALLSCRIPT).unwrap();
    let c = candidates(&files, &scripts, &catalog());
    let ids: Vec<Option<&str>> = c.iter().map(|c| c.id.as_deref()).collect();
    // Known first, in catalog order (one per id: the installscript's copy is the same file),
    // then the unknown ones by path; a `.cab` is no installer; files outside `_CommonRedist/`
    // count only when installscript runs them.
    assert_eq!(
        ids,
        [
            Some("vcrun2022-x64"),
            Some("vcrun2022-x86"),
            Some("directx-jun2010"),
            Some("physx-msi"),
            Some("dotnet48"),
            None,
            None
        ]
    );
    assert_eq!(c[5].rel, "_CommonRedist/OpenAL/2.0.7/oalinst.exe");
    assert_eq!(c[6].rel, "Redist/oalinst.exe");
    assert_eq!(c[2].rel, "_CommonRedist/DirectX/Jun2010/DXSETUP.exe");

    let p = plan(&c, &catalog(), &d_root()).unwrap();
    let steps: Vec<(&str, &str, Vec<&str>)> = p
        .steps
        .iter()
        .map(|s| {
            (
                s.id.as_str(),
                s.exe.as_str(),
                s.args.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            (
                "vcrun2022-x64",
                "D:\\_CommonRedist\\vcredist\\2022\\VC_redist.x64.exe",
                vec!["/quiet"]
            ),
            (
                "vcrun2022-x86",
                "D:\\_CommonRedist\\vcredist\\2022\\VC_redist.x86.exe",
                vec!["/quiet"]
            ),
            (
                "directx-jun2010",
                "D:\\_CommonRedist\\DirectX\\Jun2010\\DXSETUP.exe",
                vec!["/quiet"]
            ),
            (
                "physx-msi",
                MSIEXEC,
                vec![
                    "/i",
                    "D:\\_CommonRedist\\PhysX\\9.13\\PhysX-9.13.0604-SystemSoftware-Legacy.msi",
                    "/quiet"
                ]
            ),
        ]
    );
    assert_eq!(p.steps[0].deadline, Millis(300_000));
    assert_eq!(p.steps[0].done_if, catalog()[0].done_if);
    let blocked: Vec<(&str, Option<&str>, usize)> = p
        .blocked
        .iter()
        .map(|b| (b.flag.as_str(), b.id.as_deref(), b.done_if.len()))
        .collect();
    assert_eq!(
        blocked,
        [
            ("needs-redist:dotnet48", Some("dotnet48"), 1),
            ("needs-redist:openal-2.0.7", None, 0),
            ("needs-redist:oalinst", None, 0),
        ]
    );
}

#[test]
fn redist_steam_prefix_root_puts_the_installer_on_the_library_drive() {
    let files = vec!["_CommonRedist/DirectX/Jun2010/DXSETUP.exe".to_owned()];
    let c = candidates(&files, &[], &catalog());
    let root = DosPath::new("S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter").unwrap();
    let p = plan(&c, &catalog(), &root).unwrap();
    assert_eq!(
        p.steps[0].exe.as_str(),
        "S:\\SteamLibrary\\steamapps\\common\\Fallout Shelter\\_CommonRedist\\DirectX\\Jun2010\\DXSETUP.exe"
    );
    assert!(plan(&[], &catalog(), &root).unwrap().is_empty());
}

#[test]
fn redist_needs_flags_fit_the_issue_flag_vocabulary() {
    for (id, rel, want) in [
        (
            None,
            "_CommonRedist/OpenAL/2.0.7/oalinst.exe",
            "needs-redist:openal-2.0.7",
        ),
        (None, "vcredist_x86.exe", "needs-redist:vcredist-x86"),
        (
            None,
            "_CommonRedist/XNA/3.1/xnafx31_redist.msi",
            "needs-redist:xna-3.1",
        ),
        (
            Some("dotnet48"),
            "_CommonRedist/DotNet/x.exe",
            "needs-redist:dotnet48",
        ),
        (None, "_CommonRedist/!!!/x.exe", "needs-redist:unknown"),
    ] {
        assert_eq!(needs_flag(id, rel).unwrap().as_str(), want, "{rel}");
    }
    let long = format!("_CommonRedist/{}/setup.exe", "Very Long Name ".repeat(10));
    let f = needs_flag(None, &long).unwrap();
    assert!(f.as_str().len() <= 64, "{f}");
    assert!(!f.as_str().ends_with('-'), "{f}");
}

#[test]
fn redist_reg_query_output_answers_the_checks() {
    let out = "\r\nHKEY_LOCAL_MACHINE\\Software\\Wow6432Node\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x64\r\n    Installed    REG_DWORD    0x1\r\n    Version    REG_SZ    v14.42.34433.00\r\n    Major Ver    REG_QWORD    0x0\r\n    (Default)    REG_SZ    hello\r\n\r\n";
    let key = "Software\\Wow6432Node\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x64";
    assert!(check_passes(
        &check(key, "Installed", RegExpect::Equals(RegData::Dword(1))),
        out
    ));
    assert!(!check_passes(
        &check(key, "Installed", RegExpect::Equals(RegData::Dword(0))),
        out
    ));
    assert!(check_passes(
        &check(key, "installed", RegExpect::NonZero),
        out
    ));
    assert!(!check_passes(
        &check(key, "Major Ver", RegExpect::NonZero),
        out
    ));
    assert!(check_passes(
        &check(
            key,
            "Version",
            RegExpect::Equals(RegData::Sz("V14.42.34433.00".into()))
        ),
        out
    ));
    assert!(check_passes(&check(key, "Version", RegExpect::Exists), out));
    assert!(check_passes(&check(key, "Missing", RegExpect::Absent), out));
    assert!(!check_passes(
        &check(key, "Missing", RegExpect::Exists),
        out
    ));
    // The default value, and the key itself.
    assert!(check_passes(
        &check(key, "", RegExpect::Equals(RegData::Sz("hello".into()))),
        out
    ));
    assert!(check_passes(&check(key, "", RegExpect::Exists), out));
    assert!(!check_passes(
        &check("Software\\Other", "", RegExpect::Exists),
        out
    ));
    assert!(check_passes(
        &check("Software\\Other", "", RegExpect::Absent),
        out
    ));
    // `reg query` of a missing key prints an error and no value.
    let missing = "reg: Unable to find the specified registry key\r\n";
    assert!(!check_passes(
        &check(key, "Installed", RegExpect::Equals(RegData::Dword(1))),
        missing
    ));
    assert_eq!(
        reg_query_value("    Blob    REG_BINARY    0aff10\n", "Blob"),
        Some(Some(RegData::Binary(vec![0x0a, 0xff, 0x10])))
    );
    assert_eq!(
        reg_query_value("    M    REG_MULTI_SZ    a\\0b\n", "m"),
        Some(Some(RegData::MultiSz(vec!["a".into(), "b".into()])))
    );
    assert_eq!(reg_query_value("    X    REG_NONE    \n", "X"), Some(None));
}

/// A prefix as a registry map plus what installers do to it.
#[derive(Default)]
struct FakeHost {
    reg: Mutex<BTreeMap<(String, String), RegData>>,
    /// What running an installer writes (by step id); a step not listed writes nothing.
    effects: BTreeMap<String, Vec<(String, String, RegData)>>,
    timeouts: BTreeSet<String>,
    failures: BTreeSet<String>,
    ran: Mutex<Vec<String>>,
    snapshots: Mutex<u32>,
    log: Mutex<Vec<String>>,
}

impl FakeHost {
    fn set(&self, key: &str, value: &str, data: RegData) {
        self.reg
            .lock()
            .unwrap()
            .insert((key.to_ascii_lowercase(), value.to_ascii_lowercase()), data);
    }
}

#[async_trait]
impl RedistHost for FakeHost {
    async fn passes(&self, c: &RegCheck, _cx: &JobCx) -> Result<bool, CoreError> {
        let reg = self.reg.lock().unwrap();
        let v = reg.get(&(c.key.to_ascii_lowercase(), c.value.to_ascii_lowercase()));
        Ok(match (&c.expect, v) {
            (RegExpect::Exists, v) => v.is_some(),
            (RegExpect::Absent, v) => v.is_none(),
            (RegExpect::Equals(w), Some(h)) => w == h,
            (RegExpect::Equals(_), None) => false,
            (RegExpect::NonZero, Some(RegData::Dword(n))) => *n != 0,
            (RegExpect::NonZero, _) => false,
        })
    }

    async fn snapshot(&self) -> Result<String, CoreError> {
        let mut n = self.snapshots.lock().unwrap();
        *n += 1;
        self.log.lock().unwrap().push("snapshot".into());
        Ok(format!("snap-{n}"))
    }

    async fn run(&self, step: &RedistStep, _cx: &JobCx) -> Result<ToolOutput, CoreError> {
        self.ran.lock().unwrap().push(step.id.clone());
        self.log.lock().unwrap().push(format!("run {}", step.id));
        if self.failures.contains(&step.id) {
            return Err(CoreError::internal("the installer could not start"));
        }
        for (k, v, d) in self.effects.get(&step.id).cloned().unwrap_or_default() {
            self.set(&k, &v, d);
        }
        Ok(ToolOutput {
            // Sikarugir's loader status says nothing (CCR-0R.2-3): 1 even on success here.
            code: 1,
            log: UnixPath::new("/nonexistent/log").unwrap(),
            elapsed: Millis(10),
            timed_out: self.timeouts.contains(&step.id),
        })
    }
}

fn the_plan() -> RedistPlan {
    let files: Vec<String> = [
        "_CommonRedist/vcredist/2022/VC_redist.x64.exe",
        "_CommonRedist/DirectX/Jun2010/DXSETUP.exe",
        "_CommonRedist/PhysX/9.13/PhysX-9.13.0604-SystemSoftware-Legacy.msi",
        "_CommonRedist/DotNet/4.8/ndp48-x86-x64-allos-enu.exe",
        "_CommonRedist/OpenAL/2.0.7/oalinst.exe",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    plan(&candidates(&files, &[], &catalog()), &catalog(), &d_root()).unwrap()
}

const VC64: &str = "Software\\Wow6432Node\\Microsoft\\VisualStudio\\14.0\\VC\\Runtimes\\x64";
const DX: &str = "Software\\Wow6432Node\\Valve\\Steam\\Apps\\CommonRedist\\DirectX\\Jun2010";
const PHYSX: &str = "Software\\AGEIA Technologies";

#[tokio::test]
async fn redist_steps_skip_what_the_prefix_has_and_record_what_ran() {
    let mut host = FakeHost::default();
    // Wine registers the v14 runtime: that step is skipped. DXSETUP writes its key; PhysX's
    // installer runs but its check still fails (recorded anyway).
    host.effects.insert(
        "directx-jun2010".into(),
        vec![(DX.into(), "Installed".into(), RegData::Dword(1))],
    );
    host.set(VC64, "Installed", RegData::Dword(1));
    let r = run(&the_plan(), &BTreeSet::new(), &host, &JobCx::detached())
        .await
        .unwrap();
    let outcomes: Vec<(&str, &str)> = r
        .steps
        .iter()
        .map(|(id, o)| (id.as_str(), o.key()))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("vcrun2022-x64", "present"),
            ("directx-jun2010", "installed"),
            ("physx-msi", "ran-checks-fail"),
        ]
    );
    assert_eq!(
        *host.log.lock().unwrap(),
        ["snapshot", "run directx-jun2010", "run physx-msi"],
        "one snapshot, before any Wine call"
    );
    assert_eq!(
        r.applied.iter().map(String::as_str).collect::<Vec<_>>(),
        ["directx-jun2010", "physx-msi", "vcrun2022-x64"]
    );
    assert_eq!(r.snapshot.as_deref(), Some("snap-1"));
    // .NET is not allowlisted and its check fails; OpenAL is unknown.
    assert_eq!(
        r.needs.iter().map(IssueFlag::as_str).collect::<Vec<_>>(),
        ["needs-redist:dotnet48", "needs-redist:openal-2.0.7"]
    );
    assert_eq!(r.failed().count(), 0);

    // A second run over the recorded state runs nothing and takes no snapshot.
    let again = run(&the_plan(), &r.applied, &host, &JobCx::detached())
        .await
        .unwrap();
    assert!(again.steps.iter().all(|(_, o)| *o == StepOutcome::Applied));
    assert_eq!(*host.snapshots.lock().unwrap(), 1);
    assert_eq!(host.ran.lock().unwrap().len(), 2);
    assert!(again.snapshot.is_none());
}

#[tokio::test]
async fn redist_timeouts_and_failures_are_not_recorded_and_needs_clear_when_met() {
    let mut host = FakeHost::default();
    host.timeouts.insert("directx-jun2010".into());
    host.failures.insert("physx-msi".into());
    host.set(
        "Software\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full",
        "Installed",
        RegData::Dword(1),
    );
    host.set(PHYSX, "Installed", RegData::Dword(0));
    let r = run(&the_plan(), &BTreeSet::new(), &host, &JobCx::detached())
        .await
        .unwrap();
    let outcomes: Vec<(&str, &str)> = r
        .steps
        .iter()
        .map(|(id, o)| (id.as_str(), o.key()))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("vcrun2022-x64", "ran-checks-fail"),
            ("directx-jun2010", "timed-out"),
            ("physx-msi", "failed"),
        ]
    );
    assert_eq!(
        r.applied.iter().map(String::as_str).collect::<Vec<_>>(),
        ["vcrun2022-x64"]
    );
    assert_eq!(
        r.failed().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["directx-jun2010", "physx-msi"]
    );
    // wine-mono's support package is there: .NET's check passes, so no "Needs: .NET".
    assert_eq!(
        r.needs.iter().map(IssueFlag::as_str).collect::<Vec<_>>(),
        ["needs-redist:openal-2.0.7"]
    );
}

#[tokio::test]
async fn redist_run_stops_when_cancelled() {
    let host = FakeHost::default();
    let cx = JobCx::detached();
    cx.cancel.cancel();
    let e = run(&the_plan(), &BTreeSet::new(), &host, &cx)
        .await
        .unwrap_err();
    assert!(e.is_cancellation());
    assert!(host.ran.lock().unwrap().is_empty());
}

/// A host whose `reg query`s stop answering once `after` of them have.
struct Flaky {
    inner: FakeHost,
    after: AtomicU32,
    /// The failure: cancellation of the stage (`cx.cancel`), or a check that timed out.
    cancel: Option<wtm_model::CancellationToken>,
}

#[async_trait]
impl RedistHost for Flaky {
    async fn passes(&self, c: &RegCheck, cx: &JobCx) -> Result<bool, CoreError> {
        if self.after.load(Ordering::Relaxed) == 0 {
            return Err(match &self.cancel {
                Some(t) => {
                    t.cancel();
                    CoreError::cancelled()
                }
                None => CoreError::timeout("`reg query` did not answer"),
            });
        }
        self.after.fetch_sub(1, Ordering::Relaxed);
        self.inner.passes(c, cx).await
    }
    async fn snapshot(&self) -> Result<String, CoreError> {
        self.inner.snapshot().await
    }
    async fn run(&self, step: &RedistStep, cx: &JobCx) -> Result<ToolOutput, CoreError> {
        self.inner.run(step, cx).await
    }
}

/// A step that ran is recorded whatever stops the stage after it.
#[tokio::test]
async fn redist_a_step_that_ran_is_recorded_when_the_stage_stops_after_it() {
    // A `reg query` that times out after the installer: the step counts as ran, the stage goes
    // on, and the check that cannot answer before a later step ends it.
    let host = Flaky {
        inner: FakeHost::default(),
        // vcrun2022-x64's check before it, then its check after it fails to answer.
        after: AtomicU32::new(1),
        cancel: None,
    };
    let mut r = RedistReport::default();
    let e = run_into(
        &the_plan(),
        &BTreeSet::new(),
        &host,
        &JobCx::detached(),
        &mut r,
    )
    .await
    .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Timeout, "{e:?}");
    assert_eq!(
        r.applied.iter().map(String::as_str).collect::<Vec<_>>(),
        ["vcrun2022-x64"],
        "the installer ran, so it never runs twice"
    );
    assert_eq!(
        r.steps
            .iter()
            .map(|(id, o)| (id.as_str(), o.key()))
            .collect::<Vec<_>>(),
        [("vcrun2022-x64", "ran-checks-fail")]
    );

    // Cancelled while the checks after an installer run: recorded, then the stage stops.
    let cx = JobCx::detached();
    let host = Flaky {
        inner: FakeHost::default(),
        after: AtomicU32::new(1),
        cancel: Some(cx.cancel.clone()),
    };
    let mut r = RedistReport::default();
    let e = run_into(&the_plan(), &BTreeSet::new(), &host, &cx, &mut r)
        .await
        .unwrap_err();
    assert!(e.is_cancellation(), "{e:?}");
    assert_eq!(
        r.applied.iter().map(String::as_str).collect::<Vec<_>>(),
        ["vcrun2022-x64"]
    );
    assert_eq!(*host.inner.ran.lock().unwrap(), ["vcrun2022-x64"]);

    // Stopped before anything ran: the earlier records stay as they were.
    let cx = JobCx::detached();
    cx.cancel.cancel();
    let earlier: BTreeSet<String> = ["physx-msi".to_owned()].into();
    let mut r = RedistReport::default();
    let e = run_into(&the_plan(), &earlier, &FakeHost::default(), &cx, &mut r)
        .await
        .unwrap_err();
    assert!(e.is_cancellation());
    assert_eq!(r.applied, earlier);
}

#[test]
fn redist_only_entries_with_no_check_are_flagged_unseen() {
    let p = the_plan();
    assert_eq!(
        p.needs_unchecked()
            .map(IssueFlag::as_str)
            .collect::<Vec<_>>(),
        ["needs-redist:openal-2.0.7"],
        "not .NET: it is \"Needs\" only once its check fails"
    );
}

/// A host whose prefix is served (the Steam client runs): the snapshot is refused.
struct Busy(FakeHost);

#[async_trait]
impl RedistHost for Busy {
    async fn passes(&self, c: &RegCheck, cx: &JobCx) -> Result<bool, CoreError> {
        self.0.passes(c, cx).await
    }
    async fn snapshot(&self) -> Result<String, CoreError> {
        Err(CoreError::busy(
            "a wineserver serves the prefix; stop it first",
        ))
    }
    async fn run(&self, step: &RedistStep, cx: &JobCx) -> Result<ToolOutput, CoreError> {
        self.0.run(step, cx).await
    }
}

#[tokio::test]
async fn redist_snapshot_first_and_a_prefix_in_use_changes_nothing() {
    let host = Busy(FakeHost::default());
    let e = run(&the_plan(), &BTreeSet::new(), &host, &JobCx::detached())
        .await
        .unwrap_err();
    assert_eq!(e.kind, wtm_model::ErrorKind::Busy);
    assert!(host.0.ran.lock().unwrap().is_empty(), "nothing ran");
    // Everything recorded: no snapshot needed, so a served prefix is fine.
    let all: BTreeSet<String> = the_plan().steps.iter().map(|s| s.id.clone()).collect();
    let r = run(&the_plan(), &all, &host, &JobCx::detached())
        .await
        .unwrap();
    assert!(r.steps.iter().all(|(_, o)| *o == StepOutcome::Applied));
    // Even when every check passes, the snapshot came first (before the `reg query`s).
    let mut present = FakeHost::default();
    present.set(VC64, "Installed", RegData::Dword(1));
    present.set(DX, "Installed", RegData::Dword(1));
    present.set(PHYSX, "Installed", RegData::Dword(1));
    present.effects.clear();
    let r = run(&the_plan(), &BTreeSet::new(), &present, &JobCx::detached())
        .await
        .unwrap();
    assert!(
        r.steps.iter().all(|(_, o)| *o == StepOutcome::Present),
        "{r:?}"
    );
    assert_eq!(*present.log.lock().unwrap(), ["snapshot"]);
}
