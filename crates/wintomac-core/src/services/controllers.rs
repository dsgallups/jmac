//! Controller services (ARCHITECTURE §11.4 "Controllers", §16.2 `/controllers`): the pads macOS
//! sees next to the pads Wine sees, a live test that streams a pad's input, duplicate warnings, the
//! per-device raw HID knob, and Steam Input off in the Wine Steam client.
//!
//! Owner: WP-4.5 (Team Platform). Ported from the parked `wp/4.5-controllers-input` (863eab8) onto
//! M4 Wave 0's seams (contracts C1, C2, C3, D5, E3).
//!
//! - **[`controllers_list`]**: macOS's pads (`wtm_sys::gamecontroller::list`: `GCController` and
//!   the IORegistry's HID game pads, no device opened, no permission asked) merged with what the
//!   last controller test saw in Wine (`pads::build`): `seen_by_wine`, `duplicate` (SDL + IOHID,
//!   Steam Input) and each pad's raw HID knob. It starts no Wine and writes nothing: Wine's view is
//!   read back from the newest session that [`controllers_test`] marked, so it is as fresh as the
//!   last test.
//! - **[`controllers_test`]**: runs `inputtest.exe --seconds 60 --rumble --quiet-mouse` (the test
//!   app the app ships in `Resources/testapps/bin`, `wtm_diag::canary::testapps_dir`) through the
//!   single composer (`sessions::compose`: shim, plan, prefix, supervisor) in the shared scratch
//!   prefix `s-exe-<rt8>`, with the raw HID knobs in the plan's prefix ops (`ControllerSteps`), and
//!   returns its session at once. One test at a time, across processes (the app and any CLI): a
//!   `flock` claim on `$DATA/locks/controllers-test.lock` covers the start until the session dir
//!   carries its marker, and from then on the marked live session does. Only within
//!   `max_gui_sessions` (`sessions::concurrency`: a running game gives the "Stop X and start Y?"
//!   prompt). A task then tails the session's `wine.log` and hands every pad event to the sink
//!   (`inputtest`'s vocabulary: `xinput-0` `a` 1000, …) until the session ends, and drops the
//!   sink after its last read (the CLI waits for that drop before it prints the events). Stop it
//!   early with `session_stop` (graceful: WM_CLOSE, the program prints its summary and exits 0).
//!   The session dir carries a `controllers-test.json` marker with the knobs it ran with.
//! - **Raw HID** (`knobs`): `$DATA/controllers/settings.json`, one `Hidraw` value per HID model
//!   under winebus' `Devices` key (at `ControlSet001`, the control set Wine keeps).
//!   [`controllers_set_raw_hid`] sets one; [`winebus_ops`] is what every Windows plan carries
//!   (`services::library::launch_attempt`, contracts C1), so every prefix gets the knobs at its
//!   next reconcile, and a pad sees them once that prefix's Wine server restarts.
//! - **Steam Input** (`steam_input`): [`steam_config_edit`] is the client builder's one
//!   `config.vdf` edit (`services::steam`, contracts C3): the switches that turn Steam Input off,
//!   applied by `wtm_steam::client::config::apply` before every Wine Steam client start, with the
//!   client stopped (so a switch the user turns on in the client is off again at its next start).

mod inputtest;
mod knobs;
mod pads;
pub(crate) mod steam_input;
#[cfg(test)]
mod tests;

use super::Services;
use super::sessions::{
    ComposedPlan, LaunchRequest, LaunchSteps, ProductSteps, compose, concurrency, live_gui_sessions,
};
use crate::api::{InputSink, Pad, PlanTarget, SessionIdDto};
use inputtest::{InputTestReader, WineView};
use std::io::{BufRead as _, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wtm_model::{CoreError, PrefixOp, SessionId, async_trait};
use wtm_supervisor::journal::{FileJournal, SessionJournal as _, SessionRecord};
use wtm_sys::gamecontroller::MacPad;

/// The test program (testapps/src/inputtest.c).
pub(crate) const INPUTTEST: &str = "inputtest.exe";
/// How long one test runs unless it is stopped.
pub(crate) const TEST_SECONDS: u32 = 60;
/// The session's own stop (the stop ladder) this long after the program's end.
const TIMEOUT_MARGIN_S: u32 = 30;
/// The marker in a controller test's session dir.
pub(crate) const MARKER: &str = "controllers-test.json";
/// How often the tail reads `wine.log`.
const TAIL_POLL: Duration = Duration::from_millis(100);
/// The `flock` resource a controller test holds from its one-test check until its marker is
/// written (`$DATA/locks/controllers-test.lock`).
pub(crate) const CLAIM: &str = "controllers-test";

/// inputtest's arguments: the run length, rumble on A, no per-move mouse lines.
fn test_args(seconds: u32) -> Vec<String> {
    vec![
        "--seconds".into(),
        seconds.to_string(),
        "--rumble".into(),
        "--quiet-mouse".into(),
    ]
}

/// `inputtest.exe` where the app ships it (or `WINTOMAC_TESTAPPS`, or the repo's
/// `testapps/bin` in development), as an absolute path.
fn inputtest_exe() -> Result<String, CoreError> {
    let p = wtm_diag::canary::testapps_dir().join(INPUTTEST);
    let p = std::fs::canonicalize(&p).map_err(|_| {
        CoreError::not_found("The controller test program is missing from this copy of jmac")
            .with_detail(format!(
                "{} is missing (in development: `cargo xtask testapps`)",
                p.display()
            ))
    })?;
    if !p.is_file() {
        return Err(CoreError::not_found(format!(
            "{} is not a file",
            p.display()
        )));
    }
    p.to_str()
        .map(str::to_owned)
        .ok_or_else(|| CoreError::invalid_input(format!("{} is not UTF-8", p.display())))
}

fn task_err(e: tokio::task::JoinError) -> CoreError {
    CoreError::internal(format!("controllers task failed: {e}"))
}

/// The pads macOS sees now (no device opened, no permission asked).
async fn mac_pads() -> Result<Vec<MacPad>, CoreError> {
    tokio::task::spawn_blocking(wtm_sys::gamecontroller::list)
        .await
        .map_err(task_err)?
        .map_err(|e| CoreError::internal(format!("listing controllers: {e}")))
}

/// The list for `mac`, from what `data` holds: the last test's Wine view and the knobs.
fn list_in(data: &Path, mac: &[MacPad]) -> Result<Vec<Pad>, CoreError> {
    let settings = knobs::load(data)?;
    let view = latest_test(data).map(|(_, v)| v);
    Ok(pads::build(mac, view.as_ref(), &settings))
}

/// The pads macOS sees, with what the last controller test saw in Wine and their knobs.
pub(crate) async fn controllers_list(s: &Services) -> Result<Vec<Pad>, CoreError> {
    let mac = mac_pads().await?;
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || list_in(&data, &mac))
        .await
        .map_err(task_err)?
}

/// Runs `inputtest.exe` in the scratch prefix and streams its pad events to `sink`.
pub(crate) async fn controllers_test(
    s: &Services,
    sink: Arc<dyn InputSink>,
) -> Result<SessionIdDto, CoreError> {
    // Nothing is looked up or written for a test that cannot start.
    s.launch_driver()?;
    s.prefix_processes()?;
    let exe = inputtest_exe()?;
    let data = s.root.data.clone();
    let settings = tokio::task::spawn_blocking(move || knobs::load(&data))
        .await
        .map_err(task_err)??;
    let req = LaunchRequest {
        target: PlanTarget::Exe(exe),
        prefix: None,
        renderer: None,
        diagnostics: false,
        args: test_args(TEST_SECONDS),
        timeout_s: Some(TEST_SECONDS + TIMEOUT_MARGIN_S),
    };
    let steps = ControllerSteps {
        inner: ProductSteps::new(s),
        ops: knobs::winebus_ops(&settings),
    };
    let give_up = Duration::from_secs(u64::from(TEST_SECONDS + TIMEOUT_MARGIN_S) + 60);
    let session = start_test(s, &steps, &req, &settings, sink, give_up).await?;
    Ok(SessionIdDto { session })
}

/// The claim of a starting controller test ([`CLAIM`]): `None` while another one, in this process
/// or another, holds it. `flock` belongs to the open file, so two opens conflict inside one
/// process too, and the kernel drops the claim of a process that dies.
fn claim(data: &Path) -> Result<Option<wtm_store::locks::ResourceLock>, CoreError> {
    let locks = wtm_store::locks::Locks::new(wtm_store::Paths::custom(data).locks());
    Ok(locks.try_acquire(CLAIM, wtm_store::locks::LockMode::Exclusive)?)
}

/// Starts a controller test through `steps`: one at a time, within `max_gui_sessions`
/// (`sessions::concurrency`, the "Stop X and start Y?" prompt), then the composer; marks its
/// session dir and spawns the tail that streams its pad events.
///
/// One at a time across processes: the [`claim`] is held from the check for a running test until
/// the marker is written, the whole time the composer builds the shim and the prefix (minutes on
/// a first run), so a second start in the app or a CLI meanwhile is refused at once
/// ("a controller test is already starting"). After that the marked live session refuses it
/// ([`running_test`]), and `concurrency` sees it as a running GUI session.
async fn start_test<S: LaunchSteps>(
    s: &Services,
    steps: &S,
    req: &LaunchRequest,
    settings: &knobs::ControllerSettings,
    sink: Arc<dyn InputSink>,
    give_up: Duration,
) -> Result<SessionId, CoreError> {
    let data = s.root.data.clone();
    let (claimed, running) = {
        let data = data.clone();
        tokio::task::spawn_blocking(move || -> Result<_, CoreError> {
            let Some(c) = claim(&data)? else {
                return Ok((None, None));
            };
            Ok((Some(c), running_test(&data)))
        })
        .await
        .map_err(task_err)??
    };
    let Some(_claimed) = claimed else {
        return Err(CoreError::conflict("a controller test is already starting"));
    };
    if let Some(r) = running {
        return Err(CoreError::conflict(format!(
            "a controller test is already running (session {})",
            r.id
        )));
    }
    concurrency(s, req).await?;
    let session = compose(steps, req).await?;
    {
        let (data, id, settings) = (data.clone(), session.clone(), settings.clone());
        if let Err(e) = tokio::task::spawn_blocking(move || mark(&data, &id, &settings)).await {
            tracing::warn!(session_id = %session, error = %e, "the controller test marker task failed");
        }
    }
    tokio::spawn(stream(data, session.clone(), sink, give_up));
    Ok(session)
}

/// Sets (or, with `None`, clears) the raw HID knob of the model of `pad` (an id from
/// [`controllers_list`]); the list after the change (M4 contracts D5). `not_found` for a pad the
/// list does not show; `invalid_input` for one without vendor and product ids (a pad only
/// `GCController` lists): the knob is per HID model, so it also applies to every other pad of
/// that model. Every prefix gets it with its next plan's reconcile, and winebus applies it to a
/// pad as the pad appears: once that prefix's Wine server restarts (for a Steam title, the Steam
/// client), or when the pad is plugged in again [I]. A pad a running server already shows keeps
/// its mode until then.
pub(crate) async fn controllers_set_raw_hid(
    s: &Services,
    pad: String,
    raw_hid: Option<bool>,
) -> Result<Vec<Pad>, CoreError> {
    let mac = mac_pads().await?;
    let data = s.root.data.clone();
    tokio::task::spawn_blocking(move || set_raw_hid_in(&data, &mac, &pad, raw_hid))
        .await
        .map_err(task_err)?
}

/// [`controllers_set_raw_hid`] for the macOS pads `mac`: one read-modify-write of
/// `settings.json` at a time in this process (the atomic write keeps it whole across processes).
fn set_raw_hid_in(
    data: &Path,
    mac: &[MacPad],
    pad: &str,
    raw_hid: Option<bool>,
) -> Result<Vec<Pad>, CoreError> {
    static ONE_WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _writer = ONE_WRITER.lock().unwrap_or_else(|p| p.into_inner());
    let mut settings = knobs::load(data)?;
    let view = latest_test(data).map(|(_, v)| v);
    let before = pads::build(mac, view.as_ref(), &settings);
    if !before.iter().any(|p| p.id == pad) {
        return Err(CoreError::not_found(format!(
            "No controller {pad} is connected; connect it and open Controllers again"
        ))
        .with_detail("`jmac controllers list` shows the attached pads"));
    }
    let (v, p) = pads::ids_of(pad).ok_or_else(|| {
        CoreError::invalid_input(format!(
            "{pad} has no vendor and product id; raw HID is set per HID model"
        ))
    })?;
    if settings.set_raw_hid(v, p, raw_hid) {
        knobs::save(data, &settings)?;
    }
    Ok(pads::build(mac, view.as_ref(), &settings))
}

/// The winebus registry ops of the current knobs (`$DATA/controllers/settings.json`), which every
/// Windows plan carries (`services::library::launch_attempt`, M4 contracts C1). They are the
/// whole desired state of winebus' per-device values, so a cleared knob's value is deleted at the
/// prefix's next reconcile.
///
/// A settings file that cannot be read (damaged, or written by a newer build) never stops what
/// plans: a launch, the Steam prefix's AppDefaults floor (`steam::manage::floor_all`, which plans
/// every installed title), the Steam launch option or the update routing check. The plans then
/// carry no knob, a warning names the file (once per distinct error in a process), and the next
/// reconcile of a prefix returns its pads to Wine's own choice. The registry values are derived
/// state and the file is the truth: the list, the setter and the controller test report the file
/// (`integrity` "fix or remove it", or `unsupported`), and the first plan after it is fixed puts
/// the knobs back. Never `Err`; the `Result` is C1's signature.
pub(crate) fn winebus_ops(data: &Path) -> Result<Vec<PrefixOp>, CoreError> {
    match knobs::load(data) {
        Ok(settings) => Ok(knobs::winebus_ops(&settings)),
        Err(e) => {
            warn_unreadable(&e);
            Ok(Vec::new())
        }
    }
}

/// Warns once per distinct error that the plans carry no knob.
fn warn_unreadable(e: &CoreError) {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if last.as_deref() != Some(e.message.as_str()) {
        tracing::warn!(
            kind = ?e.kind,
            error = %e.message,
            "the controller settings cannot be read: plans carry no raw HID knob until the file is fixed"
        );
        *last = Some(e.message.clone());
    }
}

/// The Windows Steam client's `config.vdf` edit (M4 contracts C3): Steam Input off for every
/// controller family ([`steam_input::SteamInputOff`]), so a game sees a pad once, through winebus.
/// The client holds one edit, so a second one is a contract change.
pub(crate) fn steam_config_edit() -> Option<Arc<dyn wtm_steam::client::config::ConfigEdit>> {
    Some(Arc::new(steam_input::SteamInputOff))
}

/// Another composer's steps (the product's) with the raw HID knobs as the plan's winebus device
/// ops: any such op the plan already carries (`launch_attempt` adds the same knobs, C1) is
/// replaced, so the two never double, and the marker's knobs are exactly the plan's. The
/// product's step 3 (`prefix::ensure_for_launch`) reconciles them into the scratch prefix before
/// the start.
struct ControllerSteps<S> {
    inner: S,
    ops: Vec<PrefixOp>,
}

/// Whether an op is one of winebus' per-device values (the knobs own them), at `ControlSet001`
/// or through the `CurrentControlSet` link (an earlier build's spelling).
fn is_winebus_device_op(op: &PrefixOp) -> bool {
    matches!(op, PrefixOp::Registry(r)
        if r.hive == wtm_model::Hive::System && knobs::is_device_key(&r.key))
}

#[async_trait]
impl<S: LaunchSteps<Plan = ComposedPlan>> LaunchSteps for ControllerSteps<S> {
    type Shim = S::Shim;
    type Plan = ComposedPlan;

    async fn ensure_shim(&self, req: &LaunchRequest) -> Result<S::Shim, CoreError> {
        self.inner.ensure_shim(req).await
    }

    async fn plan(&self, req: &LaunchRequest, shim: &S::Shim) -> Result<ComposedPlan, CoreError> {
        let mut c = self.inner.plan(req, shim).await?;
        c.plan.prefix_ops.retain(|op| !is_winebus_device_op(op));
        c.plan.prefix_ops.extend(self.ops.iter().cloned());
        Ok(c)
    }

    async fn start(&self, req: &LaunchRequest, c: &ComposedPlan) -> Result<SessionId, CoreError> {
        self.inner.start(req, c).await
    }
}

/// Writes the marker into the session dir (blocking; best effort: without it the list does not
/// see this run, and once the claim is released only `concurrency` stands between it and a second
/// test, so a failure is a warning).
fn mark(data: &Path, id: &SessionId, settings: &knobs::ControllerSettings) {
    let rec = match FileJournal::at_data_root(data).get(id) {
        Ok(Some(rec)) => rec,
        Ok(None) => {
            tracing::warn!(session_id = %id, "controller test marker not written: the session is not journaled");
            return;
        }
        Err(e) => {
            tracing::warn!(session_id = %id, error = %e, "controller test marker not written: journal unreadable");
            return;
        }
    };
    let path = rec.dir.as_path().join(MARKER);
    let written = serde_json::to_vec_pretty(settings)
        .map_err(|e| e.to_string())
        .and_then(|body| {
            wtm_store::fsutil::atomic_write(&path, &body, 0o644).map_err(|e| e.to_string())
        });
    if let Err(e) = written {
        tracing::warn!(session_id = %id, path = %path.display(), error = %e, "controller test marker not written");
    }
}

/// Whether a session is a controller test (its dir has the marker).
fn is_test(r: &SessionRecord) -> bool {
    r.dir.as_path().join(MARKER).is_file()
}

/// The controller test that runs now, in this process or another one (`sessions`' liveness: the
/// owner or the leader runs, so a record a crash left behind does not block the next test).
fn running_test(data: &Path) -> Option<SessionRecord> {
    live_gui_sessions(&FileJournal::at_data_root(data))
        .into_iter()
        .find(is_test)
}

/// The newest marked controller test and what it saw (also while it runs).
fn latest_test(data: &Path) -> Option<(SessionRecord, WineView)> {
    let rows = FileJournal::at_data_root(data).list().ok()?;
    let rec = rows.into_iter().rev().find(is_test)?;
    let view = read_view(rec.log.as_path());
    Some((rec, view))
}

/// What a test's `wine.log` shows, read line by line (the program's lines only).
fn read_view(log: &Path) -> WineView {
    let Ok(f) = std::fs::File::open(log) else {
        return WineView::default();
    };
    let mut r = InputTestReader::new();
    let mut buf = Vec::new();
    let mut rd = std::io::BufReader::new(f);
    loop {
        buf.clear();
        match rd.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\r', '\n']);
                if super::sessions::is_program_line(line) {
                    r.line(line);
                }
            }
        }
    }
    r.into_view()
}

/// The most one read of the tail takes.
const READ_CHUNK: usize = 1024 * 1024;

/// Bytes of `log` appended since `offset` (at most [`READ_CHUNK`] per call). A log the cap cut back below
/// `offset` resumes at its new end (no line is read twice).
fn read_new(log: &Path, offset: &mut u64) -> Vec<u8> {
    let Ok(mut f) = std::fs::File::open(log) else {
        return Vec::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len < *offset {
        *offset = len;
        return Vec::new();
    }
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(*offset)).is_ok() {
        let _ = f.take(READ_CHUNK as u64).read_to_end(&mut buf);
    }
    *offset += u64::try_from(buf.len()).unwrap_or(0);
    buf
}

/// The complete lines in `pending`, taken out of it.
fn take_lines(pending: &mut Vec<u8>) -> Vec<String> {
    let Some(last) = pending.iter().rposition(|&b| b == b'\n') else {
        return Vec::new();
    };
    let rest = pending.split_off(last + 1);
    let done = std::mem::replace(pending, rest);
    String::from_utf8_lossy(&done)
        .lines()
        .map(|l| l.trim_end_matches('\r').to_owned())
        .collect()
}

/// One poll of the tail (blocking): whether the session is still live, then every byte `log` has
/// gained since `offset`. The liveness is read first, so a poll that finds the session ended has
/// read everything it wrote.
fn poll(data: &Path, id: &SessionId, log: &Path, offset: &mut u64) -> (bool, Vec<u8>) {
    let live = FileJournal::at_data_root(data)
        .get(id)
        .ok()
        .flatten()
        .is_some_and(|r| r.is_live());
    let mut got = Vec::new();
    loop {
        let chunk = read_new(log, offset);
        let more = chunk.len() >= READ_CHUNK;
        got.extend(chunk);
        if !more {
            break;
        }
    }
    (live, got)
}

/// Tails a test's `wine.log` and forwards its pad events until the session ends (then one last
/// read), or `give_up` passes. The file reads run on the blocking pool. The sink is dropped when
/// this returns, after the last event: callers wait for that drop to know the stream is complete.
async fn stream(data: PathBuf, id: SessionId, sink: Arc<dyn InputSink>, give_up: Duration) {
    let log = {
        let (data, id) = (data.clone(), id.clone());
        tokio::task::spawn_blocking(move || {
            FileJournal::at_data_root(&data)
                .get(&id)
                .ok()
                .flatten()
                .map(|rec| rec.log.as_path().to_path_buf())
        })
        .await
    };
    let Ok(Some(log)) = log else {
        tracing::warn!(session_id = %id, "the controller test's log was not found: no events");
        return;
    };
    let t0 = Instant::now();
    let mut reader = InputTestReader::new();
    let mut offset = 0u64;
    let mut pending = Vec::new();
    loop {
        let polled = {
            let (data, id, log) = (data.clone(), id.clone(), log.clone());
            let mut at = offset;
            tokio::task::spawn_blocking(move || {
                let got = poll(&data, &id, &log, &mut at);
                (got, at)
            })
            .await
        };
        let Ok(((live, got), at)) = polled else {
            tracing::warn!(session_id = %id, "the controller test's tail stopped");
            return;
        };
        offset = at;
        pending.extend(got);
        if !live {
            pending.push(b'\n');
        }
        for line in take_lines(&mut pending) {
            if super::sessions::is_program_line(&line) {
                for e in reader.line(&line) {
                    sink.input(e);
                }
            }
        }
        if !live || t0.elapsed() > give_up {
            return;
        }
        tokio::time::sleep(TAIL_POLL).await;
    }
}
