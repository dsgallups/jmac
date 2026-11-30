//! Shared helpers of WP-4.1's self-healing cases (`select_fallback.rs`, `select_cncddraw.rs`;
//! ported from the parked `wp/4.1-self-healing-backends` onto `int/m4`):
//! the product's launch path on Sikarugir 11.0_1 from `$DEV` (`DevArtifacts`), a template clone
//! per case, the real planner (`wtm_plan::plan` over the real `catalog/`), `wtm_prefix::reconcile`
//! for the plan's prefix ops (as the core's composer does before the start), and the supervisor
//! (WP-1.5) to start, watch, classify and stop each attempt, sharing the case's Wine lock.
//!
//! Each attempt is one supervised session; its `OutcomeRecord`, whether a window appeared (the
//! journal's `first_window_at_us`) and its `wine.log` feed `wtm_plan::step` exactly as the launch
//! path does (§10.5).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use wtm_it::{CaseError, WineCase, repo_root};
use wtm_model::catalog::{Catalog, SignaturesFile};
use wtm_model::*;
use wtm_plan::{LoopStep, OutcomeFacts, Seen, SuccessRule};
use wtm_supervisor::journal::SessionJournal;
use wtm_supervisor::{DevLockPolicy, Supervisor, SupervisorConfig};
use wtm_testkit::direct::LockPolicy;
use wtm_testkit::{DevArtifacts, fixtures};

pub const SIKARUGIR: &str = "runtime/sikarugir-11.0_1";

/// How long one attempt may take before the case gives up on it.
pub const ATTEMPT_DEADLINE: Duration = Duration::from_secs(120);

/// The real `catalog/` of this worktree.
pub fn catalog() -> Catalog {
    let dir = repo_root().join("catalog");
    let rev = std::fs::read_to_string(dir.join("rev.toml"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("rev = "))
                .map(|r| r.trim_matches('"').to_owned())
        })
        .unwrap_or_else(|| fixtures::FIXTURE_REV.to_owned());
    fixtures::catalog_from_dir(&dir, &rev).unwrap()
}

pub fn signatures() -> SignaturesFile {
    catalog().signatures
}

/// Sikarugir from `$DEV`, its cached template and the case's session.
pub struct World {
    pub catalog: Catalog,
    pub dev: DevArtifacts,
    pub rt: InstalledRuntime,
    pub template: InstalledPrefix,
    pub session: UserSession,
}

pub async fn world(case: &WineCase) -> World {
    let catalog = catalog();
    let dev = DevArtifacts::from_env(catalog.clone())
        .unwrap_or_else(|e| panic!("DevArtifacts: {e}"))
        .with_lock(case.lock_policy());
    let rt = dev
        .installed_runtime(&ArtifactId::new(SIKARUGIR).unwrap())
        .unwrap_or_else(|e| panic!("Sikarugir from $DEV: {e}"));
    let template = dev
        .cached_template(&rt)
        .await
        .unwrap_or_else(|e| panic!("template: {e:?}"));
    World {
        catalog,
        dev,
        rt,
        template,
        session: fixtures::current_session().unwrap(),
    }
}

impl World {
    /// A fresh clone of the template under the case directory, swept by the case at the end.
    pub fn prefix(&self, case: &mut WineCase, name: &str) -> InstalledPrefix {
        let p = self
            .dev
            .clone_prefix(&self.template, &self.rt, &case.dir().join("prefixes"), name)
            .unwrap_or_else(|e| panic!("clone: {e:?}"));
        case.wine_prefix(&p, &self.rt, &self.session);
        p
    }

    /// A supervisor over `<dir>/data` sharing the case's Wine lock.
    pub fn supervisor(&self, case: &WineCase) -> Supervisor {
        let lock = match case.lock_policy() {
            LockPolicy::At(p) => DevLockPolicy::At(p),
            _ => DevLockPolicy::FromEnv,
        };
        let cfg = SupervisorConfig::new(
            self.session.clone(),
            &case.dir().join("data"),
            &case.dir().join("logs"),
            self.catalog.signatures.clone(),
        )
        .with_lock(lock);
        Supervisor::new(cfg)
    }

    pub fn host(&self) -> HostFacts {
        HostFacts {
            macos: MacVersion::new(26, 0, 0),
            macos_build: String::new(),
            rosetta: true,
            cpu: CpuArch::Arm64,
            displays: vec![],
            session: self.session.clone(),
            signing: SigningIdentity::AdHoc,
        }
    }
}

/// A local game `<dir>/<exe>` rendering `api` at `bitness`, as the library sees it.
pub fn game(dir: &Path, exe: &str, api: GfxApi, bitness: Bitness, drm: DrmKind) -> GameView {
    let scan = ApiProfile {
        apis: [api].into_iter().collect(),
        bitness: Some(bitness),
        drm: Some(drm.clone()),
        ..ApiProfile::default()
    };
    GameView {
        id: GameId::local("5e1ec7ed-0000-4000-8000-0000000004a1").unwrap(),
        slug: wtm_model::slug(exe),
        title: exe.into(),
        install: Some(Installation {
            platform: Platform::Windows,
            root: fixtures::path(dir),
            entry: EntryPoint {
                exe: RelPath::new(exe).unwrap(),
                args: vec![],
                cwd: None,
            },
            fingerprint: BuildFingerprint {
                steam_buildid: None,
                exe_sha256: None,
                pe_stamp: Some(PeStamp {
                    time_date_stamp: 0x4a1_4a1,
                    size_of_image: 0x1000,
                }),
            },
            scan: Some(scan),
        }),
        drm,
        steam_appid: None,
    }
}

/// The plan inputs of a game launch of `game` in `prefix`, with the compiled-in defaults plus
/// `args` at the user layer.
pub fn inputs(
    w: &World,
    game: &GameView,
    prefix: &InstalledPrefix,
    installed: InstalledSet,
    args: &[&str],
) -> PlanInputs {
    let mut config = EffectiveConfig::builtin_defaults();
    config.launch = Effective::new(
        LaunchArgs {
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            ..LaunchArgs::default()
        },
        Layer::User,
        Origin::new("test", "launch.args"),
    );
    PlanInputs {
        kind: SessionKind::Game,
        scan: game.install.as_ref().and_then(|i| i.scan.clone()),
        game: Some(game.clone()),
        config,
        catalog: w.catalog.view().unwrap(),
        installed,
        prefix: Some(prefix.clone()),
        steam: None,
        template_report: None,
        host: w.host(),
        learned: None,
        learned_ran: vec![],
        cursor: FallbackCursor::default(),
        shim: None,
        options: LaunchOptions::default(),
    }
}

/// `cp -c -R` (an APFS clone) of `from` to `to`.
pub fn clone_tree(from: &Path, to: &Path) {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let r = wtm_testkit::proc::run_captured(
        Command::new("/bin/cp")
            .arg("-c")
            .arg("-R")
            .arg(from)
            .arg(to),
        Duration::from_secs(60),
    )
    .unwrap();
    assert!(
        r.success(),
        "cp -c -R {} {}: {}",
        from.display(),
        to.display(),
        r.stderr
    );
}

/// Sets or clears the write bits of every file and directory under `root`.
pub fn set_writable(root: &Path, on: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let Ok(meta) = std::fs::symlink_metadata(root) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let mode = meta.permissions().mode();
    let mode = if on { mode | 0o200 } else { mode & !0o222 };
    if meta.is_dir() {
        if on {
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode));
        }
        if let Ok(rd) = std::fs::read_dir(root) {
            for e in rd.flatten() {
                set_writable(&e.path(), on);
            }
        }
        if !on {
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode));
        }
    } else {
        let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(mode));
    }
}

/// Points `id`'s installed root at a read-only APFS clone of its dev tree under `store` (a
/// committed store tree is read-only, §5 rule 10, and `wtm-prefix` links only from one). Returns
/// the clone, which the case makes writable again before it ends.
pub fn read_only_copy(installed: &mut InstalledSet, id: &str, store: &Path) -> PathBuf {
    let a = installed
        .artifacts
        .iter_mut()
        .find(|a| a.artifact.id.as_str() == id)
        .unwrap_or_else(|| panic!("{id} is not in $DEV"));
    let dst = store.join(a.artifact.id.name());
    clone_tree(a.root.as_path(), &dst);
    set_writable(&dst, false);
    a.root = fixtures::path(&dst);
    dst
}

/// **The injected DXMT failure** (M4 exit criterion 1): `renderer/dxmt-0.80` points at a clone of
/// its dev tree without the unix half, `x86_64-unix/winemetal.so`, so DXMT's builtin
/// `winemetal.dll` cannot reach Metal. Returns the broken tree.
pub fn break_dxmt(installed: &mut InstalledSet, store: &Path) -> PathBuf {
    let a = installed
        .artifacts
        .iter_mut()
        .find(|a| a.artifact.id.as_str() == "renderer/dxmt-0.80")
        .expect("DXMT is in $DEV");
    let dst = store.join("dxmt-0.80-broken");
    clone_tree(a.root.as_path(), &dst);
    let so = dst.join("v0.80/x86_64-unix/winemetal.so");
    std::fs::remove_file(&so).unwrap_or_else(|e| panic!("remove {}: {e}", so.display()));
    a.root = fixtures::path(&dst);
    dst
}

/// Copies the test app `testapps/bin/<app>` (WP-4.4a builds `ddrawtri32.exe` and `drmexit.exe`
/// with the others: `cargo xtask testapps`) into `dir`, where the case's game lives. A missing app
/// is a skip (which fails unless `WTM_IT_ALLOW_SKIP=1`).
pub fn testapp_into(app: &str, dir: &Path) -> Result<PathBuf, CaseError> {
    let src = wtm_it::testapp(app)?;
    std::fs::create_dir_all(dir).unwrap();
    let dst = dir.join(app);
    std::fs::copy(&src, &dst)
        .unwrap_or_else(|e| panic!("copy {} to {}: {e}", src.display(), dst.display()));
    Ok(dst)
}

/// One supervised attempt.
pub struct Run {
    pub plan: LaunchPlan,
    pub outcome: OutcomeRecord,
    /// A window appeared (the journal's `first_window_at_us`).
    pub windowed: bool,
    pub log: String,
}

impl Run {
    pub fn renderer(&self) -> &str {
        self.plan
            .chosen_choice()
            .map_or("-", |c| c.renderer.as_str())
    }

    /// `key=` from the program's output.
    pub fn kv(&self, key: &str) -> Option<&str> {
        self.log
            .lines()
            .find_map(|l| l.trim().strip_prefix(&format!("{key}=")))
    }

    /// What the self-healing loop does after this attempt.
    pub fn step(&self, cursor: &FallbackCursor, sigs: &SignaturesFile) -> LoopStep {
        let facts = OutcomeFacts {
            outcome: &self.outcome.outcome,
            elapsed: self.outcome.elapsed_ms,
            signatures: sigs,
        };
        wtm_plan::step(
            &self.plan,
            cursor,
            &facts,
            &Seen {
                windowed: self.windowed,
                after_window: wtm_plan::after_window(&self.outcome),
            },
            &SuccessRule::default(),
        )
    }
}

struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _event: CoreEvent) {}
}

fn io(dir: &Path, name: &str) -> SessionIo {
    SessionIo {
        dir: fixtures::path(dir.join("sessions").join(name)),
        events: Arc::new(NullSink),
        cancel: CancellationToken::new(),
    }
}

/// The launch path for one attempt: `prefix_ops` reconciled into `prefix` (offline, before the
/// prefix is attached; later attempts must not need a different overlay), then the supervisor
/// starts the plan with no op left (the core's composer, §7.4 step 3), and waits for its outcome.
/// With `stop_after`, a session still running then is stopped as a user stop (`run --timeout`).
#[allow(clippy::too_many_arguments)]
pub async fn attempt(
    case: &mut WineCase,
    w: &World,
    sup: &Supervisor,
    prefix: &mut InstalledPrefix,
    attached: &mut bool,
    mut plan: LaunchPlan,
    name: &str,
    stop_after: Option<Duration>,
) -> Run {
    if !*attached {
        let home = PathBuf::from(w.session.home.as_str());
        let owner = wtm_prefix::create::Owner {
            user: &w.session.user,
            home: &home,
        };
        wtm_prefix::reconcile::reconcile(prefix, &plan.prefix_ops, &owner, None)
            .await
            .unwrap_or_else(|e| panic!("reconcile: {e}"));
        sup.attach(prefix, &w.rt)
            .await
            .unwrap_or_else(|e| panic!("attach: {e:?}"));
        *attached = true;
    } else {
        let wanted: Vec<_> = plan
            .prefix_ops
            .iter()
            .filter(|o| !matches!(o, PrefixOp::Drive { .. }))
            .collect();
        let applied: Vec<_> = prefix
            .meta
            .applied
            .ops
            .iter()
            .filter(|o| !matches!(o, PrefixOp::Drive { .. }))
            .collect();
        assert_eq!(
            wanted, applied,
            "{name}: a later attempt needs another overlay"
        );
    }
    plan.prefix_ops.clear();
    let started = sup
        .start(&plan, &io(case.dir(), name))
        .await
        .unwrap_or_else(|e| panic!("{name}: start: {e:?}"));
    case.record_pid(u32::try_from(started.pid).unwrap());
    let id = sup
        .session_of(started.pid)
        .expect("the session is journaled");
    if let Some(after) = stop_after {
        let waited = tokio::time::timeout(after, sup.wait(&id)).await;
        if waited.is_err() {
            sup.stop_session(&id, StopMode::Graceful)
                .await
                .unwrap_or_else(|e| panic!("{name}: stop: {e:?}"));
        }
    }
    let outcome = tokio::time::timeout(ATTEMPT_DEADLINE, sup.wait(&id))
        .await
        .unwrap_or_else(|_| panic!("{name}: no outcome within {ATTEMPT_DEADLINE:?}"))
        .unwrap_or_else(|e| panic!("{name}: wait: {e:?}"));
    let rec = sup
        .journal()
        .get(&id)
        .unwrap()
        .expect("the session is journaled");
    let log = std::fs::read_to_string(rec.log.as_path()).unwrap_or_default();
    eprintln!(
        "{name}: renderer={} outcome={} exit_code={:?} signature={:?} elapsed_ms={} windowed={}",
        plan.chosen_choice().map_or("-", |c| c.renderer.as_str()),
        outcome.outcome.key(),
        outcome.outcome.exit_code(),
        match &outcome.outcome {
            Outcome::Crash { signature, .. } => signature.as_ref().map(|s| s.to_string()),
            _ => None,
        },
        outcome.elapsed_ms.0,
        rec.first_window_at_us.is_some()
    );
    Run {
        windowed: rec.first_window_at_us.is_some(),
        plan,
        outcome,
        log,
    }
}

/// Drains the supervisor (no leak), then ends the case (`wineserver -k`, the sweep).
pub async fn finish(case: WineCase, sup: &Supervisor, w: &World) {
    let report = sup.drain().await.unwrap_or_else(|e| panic!("drain: {e:?}"));
    assert!(report.is_clean(), "{report:?}");
    let mut case = case;
    case.sweep_runtime(w.rt.root.as_path());
    let r = case.finish().unwrap_or_else(|e| panic!("{e}"));
    eprintln!("case {} finished: focus={}", r.name, r.focus.key());
}
